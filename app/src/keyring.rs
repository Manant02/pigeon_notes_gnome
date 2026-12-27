//! The app password for Nextcloud, kept in the desktop's keyring (the Secret Service that GNOME
//! Keyring and KWallet offer over D-Bus). Everything here waits for answers, possibly for the user
//! to unlock the keyring, so it is called from threads of its own.

use gtk::gio;
use gtk::glib;
use gtk::glib::variant::{ObjectPath, ToVariant, Variant};
use std::collections::HashMap;
use std::time::Duration;

const SERVICE: &str = "org.freedesktop.secrets";
const ROOT: &str = "/org/freedesktop/secrets";
/// Where the user keeps passwords by default.
const DEFAULT: &str = "/org/freedesktop/secrets/aliases/default";

struct Bus(gio::DBusConnection);

fn attributes(server: &str, login: &str) -> HashMap<String, String> {
    [("app", "pigeon-notes"), ("server", server), ("login", login)].map(|(k, v)| (k.into(), v.into())).into()
}

fn path(v: &Variant) -> Result<ObjectPath, glib::Error> {
    v.get().ok_or_else(|| glib::Error::new(gio::IOErrorEnum::InvalidData, "unexpected answer from the keyring"))
}

impl Bus {
    fn open() -> Result<Bus, glib::Error> {
        gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).map(Bus)
    }

    /// Calls a method of the keyring; `of` is `Interface.Method`.
    fn call(&self, object: &str, of: &str, arguments: Variant) -> Result<Variant, glib::Error> {
        let (interface, method) = of.rsplit_once('.').unwrap();
        self.0.call_sync(
            Some(SERVICE),
            object,
            &format!("org.freedesktop.Secret.{interface}"),
            method,
            Some(&arguments),
            None,
            gio::DBusCallFlags::NONE,
            30_000,
            gio::Cancellable::NONE,
        )
    }

    fn session(&self) -> Result<ObjectPath, glib::Error> {
        let opened = self.call(ROOT, "Service.OpenSession", ("plain", "".to_variant()).to_variant())?;
        path(&opened.child_value(1))
    }

    /// Shows the keyring's own dialog, if it wants one, and waits until `done` or the user has had
    /// time enough.
    fn prompt(&self, prompt: &ObjectPath, done: impl Fn() -> bool) -> Result<(), glib::Error> {
        if prompt.as_str() == "/" {
            return Ok(());
        }
        self.call(prompt.as_str(), "Prompt.Prompt", ("",).to_variant())?;
        for _ in 0..240 {
            if done() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err(glib::Error::new(gio::IOErrorEnum::TimedOut, "the keyring stayed locked"))
    }

    fn unlock(&self, objects: &[ObjectPath], done: impl Fn() -> bool) -> Result<(), glib::Error> {
        let answer = self.call(ROOT, "Service.Unlock", (objects.to_vec(),).to_variant())?;
        self.prompt(&path(&answer.child_value(1))?, done)
    }

    /// The matching items: those that can be read, and those in a locked keyring.
    fn search(&self, server: &str, login: &str) -> Result<(Vec<ObjectPath>, Vec<ObjectPath>), glib::Error> {
        let found = self.call(ROOT, "Service.SearchItems", (attributes(server, login),).to_variant())?;
        Ok(found.get().unwrap_or_default())
    }
}

pub fn store(server: &str, login: &str, password: &str) -> Result<(), String> {
    let run = || -> Result<(), glib::Error> {
        let bus = Bus::open()?;
        let locked = || {
            let arguments = ("org.freedesktop.Secret.Collection", "Locked").to_variant();
            let get = ("org.freedesktop.DBus.Properties", "Get");
            let (flags, none) = (gio::DBusCallFlags::NONE, gio::Cancellable::NONE);
            let v = bus.0.call_sync(Some(SERVICE), DEFAULT, get.0, get.1, Some(&arguments), None, flags, 30_000, none);
            v.map(|v| v.child_value(0).as_variant().and_then(|v| v.get::<bool>()) != Some(false))
        };
        if locked()? {
            let default = ObjectPath::try_from(DEFAULT).unwrap();
            bus.unlock(&[default], || locked().is_ok_and(|l| !l))?;
        }
        let session = bus.session()?;
        let properties: HashMap<&str, Variant> = [
            ("org.freedesktop.Secret.Item.Label", format!("Pigeon Notes: {login}").to_variant()),
            ("org.freedesktop.Secret.Item.Attributes", attributes(server, login).to_variant()),
        ]
        .into();
        let secret = (session, Vec::<u8>::new(), password.as_bytes().to_vec(), "text/plain");
        let made = bus.call(DEFAULT, "Collection.CreateItem", (properties, secret, true).to_variant())?;
        bus.prompt(&path(&made.child_value(1))?, || bus.search(server, login).is_ok_and(|f| !f.0.is_empty()))
    };
    run().map_err(|e| e.message().to_string())
}

/// The password stored for an account; `None` when there is none.
pub fn load(server: &str, login: &str) -> Result<Option<String>, String> {
    let run = || -> Result<Option<String>, glib::Error> {
        let bus = Bus::open()?;
        let (mut open, locked) = bus.search(server, login)?;
        if open.is_empty() && !locked.is_empty() {
            bus.unlock(&locked, || bus.search(server, login).is_ok_and(|f| !f.0.is_empty()))?;
            open = bus.search(server, login)?.0;
        }
        let Some(item) = open.first() else { return Ok(None) };
        let answer = bus.call(item.as_str(), "Item.GetSecret", (bus.session()?,).to_variant())?;
        let bytes: Option<Vec<u8>> = answer.child_value(0).child_value(2).get();
        Ok(bytes.and_then(|b| String::from_utf8(b).ok()))
    };
    run().map_err(|e| e.message().to_string())
}

pub fn forget(server: &str, login: &str) {
    if let Ok(bus) = Bus::open()
        && let Ok((open, locked)) = bus.search(server, login)
    {
        for item in open.iter().chain(&locked) {
            let _ = bus.call(item.as_str(), "Item.Delete", ().to_variant());
        }
    }
}
