//! Syncing with Nextcloud directly, for computers without the desktop client: signing in, the
//! preferences, and when to sync. The sync itself is `pigeon_core::sync`; it runs in a thread and
//! only touches files, which the window picks up like any other change to the notes folder.

use crate::keyring;
use crate::settings::Settings;
use crate::window::Window;
use adw::prelude::*;
use gtk::{gio, glib};
use pigeon_core::note_text;
use pigeon_core::sync::dav::{self, Account, Client, Credentials, SignIn};
use pigeon_core::sync::{Report, sync};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How the sync is doing.
#[derive(Clone, Debug, Default, PartialEq)]
enum Status {
    #[default]
    Never,
    Busy(String),
    Done(String),
    /// Went through, except for these files.
    Problems(Vec<(String, String)>),
    Offline,
    Failed(String),
}

impl Status {
    /// For the sidebar's title.
    fn short(&self) -> String {
        match self {
            Status::Never => String::new(),
            Status::Busy(_) => "Syncing…".into(),
            Status::Done(at) => format!("Synced at {at}"),
            Status::Problems(p) => {
                format!("{} not synced", if p.len() == 1 { "1 file".into() } else { format!("{} files", p.len()) })
            }
            Status::Offline => "Offline".into(),
            Status::Failed(_) => "Not synced".into(),
        }
    }

    fn long(&self) -> String {
        match self {
            Status::Never => "Not synced yet".into(),
            Status::Busy(what) => what.clone(),
            Status::Problems(p) => {
                p.iter().take(5).map(|(f, why)| format!("{f}: {why}")).collect::<Vec<_>>().join("\n")
            }
            Status::Offline => "The server can't be reached. It is tried again every few minutes.".into(),
            Status::Failed(why) => why.clone(),
            other => other.short(),
        }
    }
}

type OnStatus = Box<dyn Fn(&Status)>;

/// The window's side of the sync.
#[derive(Default)]
pub(crate) struct Nextcloud {
    account: RefCell<Option<Account>>,
    password: RefCell<Option<String>>,
    status: RefCell<Status>,
    /// The preferences, while they are open.
    on_status: RefCell<Option<OnStatus>>,
    running: Cell<bool>,
    /// Asked for while one was running.
    again: Cell<bool>,
    timer: RefCell<Option<glib::SourceId>>,
    last: Cell<Option<Instant>>,
    /// The window is hidden and goes once the last sync is done.
    closing: Cell<bool>,
}

/// Outside the notes folder, or it would sync itself.
fn state_file() -> PathBuf {
    glib::user_data_dir().join("pigeon-notes").join("sync.json")
}

/// The folder that the Nextcloud desktop client syncs `dir` with, if it does: two programs syncing
/// the same files would get in each other's way.
fn client_folder(dir: &Path) -> Option<PathBuf> {
    let database = |name: &str| (name.starts_with(".sync_") || name.starts_with("._sync_")) && name.ends_with(".db");
    dir.ancestors()
        .find(|d| {
            std::fs::read_dir(d)
                .is_ok_and(|mut e| e.any(|e| e.is_ok_and(|e| e.file_name().to_str().is_some_and(database))))
        })
        .map(Path::to_path_buf)
}

/// Where the notes go on a computer that has none yet.
fn new_notes_dir() -> PathBuf {
    let free = |d: &PathBuf| std::fs::read_dir(d).map_or(!d.exists(), |mut e| e.next().is_none());
    let home = glib::home_dir();
    let names = ["Notes", "Pigeon Notes"].map(|n| home.join(n));
    names.iter().find(|d| free(d)).unwrap_or(&names[1]).clone()
}

/// Runs `work` in a thread and `then` with its result back here.
fn in_background<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, then: impl FnOnce(T) + 'static) {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || tx.send_blocking(work()));
    glib::spawn_future_local(async move {
        if let Ok(result) = rx.recv().await {
            then(result);
        }
    });
}

impl Window {
    /// Starts syncing if an account is set up.
    pub(crate) fn start_nextcloud(self: &Rc<Self>) {
        let w = self.clone();
        self.sync_banner.connect_button_clicked(move |_| {
            w.sync_banner.set_revealed(false);
            w.show_preferences();
        });
        let w = Rc::downgrade(self);
        glib::timeout_add_seconds_local(5 * 60, move || match w.upgrade() {
            Some(w) => {
                w.request_sync(0);
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        // Coming back to the window: what was written elsewhere should be here.
        let w = Rc::downgrade(self);
        self.window.connect_is_active_notify(move |window| {
            if let Some(w) = w.upgrade().filter(|_| window.is_active())
                && w.cloud.last.get().is_some_and(|t| t.elapsed() > Duration::from_secs(60))
            {
                w.request_sync(0);
            }
        });
        if let Some(account) = Settings::load().account {
            self.use_account(account);
        }
    }

    /// Gets the password from the keyring and syncs.
    fn use_account(self: &Rc<Self>, account: Account) {
        *self.cloud.account.borrow_mut() = Some(account.clone());
        self.set_status(Status::Never);
        let w = self.clone();
        in_background(
            move || keyring::load(&account.server, &account.login),
            move |password| match password {
                Ok(Some(password)) => {
                    *w.cloud.password.borrow_mut() = Some(password);
                    w.request_sync(0);
                }
                Ok(None) => w.sync_failed("The keyring has no password for Nextcloud. Sign in again."),
                Err(e) => w.sync_failed(&format!("The keyring can't be read: {e}")),
            },
        );
    }

    fn set_status(&self, status: Status) {
        self.sidebar_title.set_subtitle(&if self.cloud.account.borrow().is_some() {
            status.short()
        } else {
            String::new()
        });
        if let Some(f) = &*self.cloud.on_status.borrow() {
            f(&status);
        }
        *self.cloud.status.borrow_mut() = status;
    }

    /// Something only the user can help with.
    fn sync_failed(&self, why: &str) {
        self.set_status(Status::Failed(why.to_string()));
        self.sync_banner.set_title("The notes are not being synced");
        self.sync_banner.set_button_label(Some("Details"));
        self.sync_banner.set_revealed(true);
    }

    /// Syncs in a moment. Several requests in that time make one sync.
    pub(crate) fn request_sync(self: &Rc<Self>, seconds: u32) {
        if self.cloud.password.borrow().is_none() || self.cloud.account.borrow().is_none() {
            return;
        }
        if let Some(id) = self.cloud.timer.borrow_mut().take() {
            id.remove();
        }
        let w = self.clone();
        let id = glib::timeout_add_seconds_local_once(seconds, move || {
            w.cloud.timer.borrow_mut().take();
            w.run_sync(false);
        });
        *self.cloud.timer.borrow_mut() = Some(id);
    }

    /// `anyway`: the user agreed to deleting most of the notes.
    fn run_sync(self: &Rc<Self>, anyway: bool) {
        let (account, password) = (self.cloud.account.borrow().clone(), self.cloud.password.borrow().clone());
        let (Some(account), Some(password), Some(store)) = (account, password, self.store()) else { return };
        if client_folder(&store.root).is_some() {
            self.sync_failed(
                "The Nextcloud desktop client already syncs this folder. Sign out here, or choose another folder.",
            );
            return;
        }
        if self.cloud.running.replace(true) {
            self.cloud.again.set(true);
            return;
        }
        self.set_status(Status::Busy("Looking for changes…".into()));
        let (tx, rx) = async_channel::unbounded::<String>();
        let w = self.clone();
        glib::spawn_future_local(async move {
            while let Ok(what) = rx.recv().await {
                if w.cloud.running.get() {
                    w.set_status(Status::Busy(what));
                }
            }
        });
        let w = self.clone();
        let used = account.clone();
        in_background(
            move || {
                let say = |what: &str| {
                    let _ = tx.send_blocking(what.to_string());
                };
                sync(&Client::new(&account, &password), &account, &store, &state_file(), anyway, &say)
            },
            move |result| {
                w.cloud.running.set(false);
                w.cloud.last.set(Some(Instant::now()));
                // Signed out meanwhile.
                if w.cloud.account.borrow().as_ref() == Some(&used) {
                    w.sync_done(result);
                }
                if w.cloud.closing.get() {
                    w.finish_closing();
                } else if w.cloud.again.take() {
                    w.request_sync(1);
                }
            },
        );
    }

    fn sync_done(self: &Rc<Self>, result: dav::Result<Report>) {
        match result {
            Ok(report) => {
                self.sync_banner.set_revealed(false);
                for copy in &report.conflicts {
                    let title = note_text::title(copy);
                    self.toast(&format!("A note changed here and elsewhere. Your version is kept as “{title}”"));
                }
                self.set_status(if report.problems.is_empty() {
                    Status::Done(chrono::Local::now().format("%H:%M").to_string())
                } else {
                    Status::Problems(report.problems)
                });
            }
            Err(dav::Error::Offline(e)) => {
                eprintln!("sync: {e}");
                self.set_status(Status::Offline);
            }
            Err(e) if matches!(e.code(), 429 | 500..) => self.set_status(Status::Failed(e.to_string())),
            Err(dav::Error::Unsure(why)) => {
                self.sync_failed(&why);
                self.ask_whether_to_go_on(&why);
            }
            Err(e) => self.sync_failed(&e.to_string()),
        }
    }

    fn ask_whether_to_go_on(self: &Rc<Self>, why: &str) {
        if self.cloud.closing.get() || self.window.visible_dialog().is_some() {
            return; // it is asked again at the next sync
        }
        let dialog = adw::AlertDialog::new(
            Some("Delete Most of the Notes?"),
            Some(&format!("{why}\n\nIf you didn't delete them, one of the two folders may be the wrong one.")),
        );
        dialog.add_responses(&[("cancel", "Don't Sync"), ("sync", "Delete and Sync")]);
        dialog.set_response_appearance("sync", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let w = self.clone();
        dialog.connect_response(Some("sync"), move |_, _| w.run_sync(true));
        dialog.present(Some(&self.window));
    }

    /// Whether the window may go. If there is an account it is hidden first and goes after a last
    /// sync, so that what was just written gets to the server.
    pub(crate) fn may_close(self: &Rc<Self>) -> bool {
        if self.cloud.password.borrow().is_none()
            || self.cloud.closing.get()
            || *self.cloud.status.borrow() == Status::Offline
        {
            return true;
        }
        self.cloud.closing.set(true);
        self.window.set_visible(false);
        self.run_sync(false);
        let w = self.clone();
        glib::timeout_add_seconds_local_once(20, move || w.finish_closing());
        false
    }

    fn finish_closing(self: &Rc<Self>) {
        // Opened again meanwhile: then it stays.
        if self.cloud.closing.replace(false) && !self.window.is_visible() {
            self.window.destroy();
        }
    }

    // ---- preferences --------------------------------------------------------------------------

    pub(crate) fn show_preferences(self: &Rc<Self>) {
        let dialog = adw::PreferencesDialog::new();
        let page = adw::PreferencesPage::new();
        dialog.add(&page);

        let folder = adw::PreferencesGroup::builder().title("Notes Folder").build();
        let dir = self.store().map(|s| s.root);
        let row = adw::ActionRow::builder()
            .title("On This Computer")
            .subtitle(dir.as_ref().map_or("None yet".into(), |d| d.display().to_string()))
            .subtitle_selectable(true)
            .build();
        let choose = gtk::Button::builder().label("Choose…").valign(gtk::Align::Center).build();
        let (w, d) = (self.clone(), dialog.clone());
        choose.connect_clicked(move |_| {
            d.close();
            w.choose_folder();
        });
        row.add_suffix(&choose);
        folder.add(&row);
        page.add(&folder);

        let group = adw::PreferencesGroup::builder().title("Nextcloud").build();
        page.add(&group);
        let account = self.cloud.account.borrow().clone();
        match (account, dir.as_deref().and_then(client_folder)) {
            (Some(account), _) => self.account_rows(&dialog, &group, &account),
            (None, Some(folder)) => group.set_description(Some(&format!(
                "The Nextcloud desktop client already syncs this folder (with {}). There is nothing to set up.",
                folder.display()
            ))),
            (None, None) => self.sign_in_rows(&dialog, &group),
        }
        let w = Rc::downgrade(self);
        dialog.connect_closed(move |_| {
            if let Some(w) = w.upgrade() {
                w.cloud.on_status.borrow_mut().take();
            }
        });
        dialog.present(Some(&self.window));
    }

    fn account_rows(
        self: &Rc<Self>,
        dialog: &adw::PreferencesDialog,
        group: &adw::PreferencesGroup,
        account: &Account,
    ) {
        let who = adw::ActionRow::builder().title(&account.login).use_markup(false).build();
        who.set_subtitle(&format!("{}, folder “{}”", account.server, account.folder));
        let sign_out = gtk::Button::builder().label("Sign Out").valign(gtk::Align::Center).build();
        let (w, d) = (self.clone(), dialog.clone());
        sign_out.connect_clicked(move |_| {
            d.close();
            w.sign_out();
            w.toast("Signed out. The notes stay on this computer and on the server");
        });
        who.add_suffix(&sign_out);
        group.add(&who);

        let state = adw::ActionRow::builder().title("Sync").use_markup(false).build();
        let now = gtk::Button::builder().label("Sync Now").valign(gtk::Align::Center).build();
        let w = self.clone();
        now.connect_clicked(move |_| {
            if w.cloud.password.borrow().is_none() {
                let account = w.cloud.account.borrow().clone();
                if let Some(account) = account {
                    w.use_account(account);
                }
            }
            w.run_sync(false);
        });
        state.add_suffix(&now);
        group.add(&state);
        let show = move |s: &Status| {
            state.set_subtitle(&s.long());
            now.set_sensitive(!matches!(s, Status::Busy(_)));
        };
        show(&self.cloud.status.borrow());
        *self.cloud.on_status.borrow_mut() = Some(Box::new(show));
    }

    fn sign_in_rows(self: &Rc<Self>, dialog: &adw::PreferencesDialog, group: &adw::PreferencesGroup) {
        group.set_description(Some(
            "For computers without the Nextcloud desktop client: Pigeon Notes can sync the folder itself. You sign in with the browser; the app never sees your password.",
        ));
        let server = adw::EntryRow::builder().title("Server Address").input_purpose(gtk::InputPurpose::Url).build();
        let folder = adw::EntryRow::builder().title("Notes Folder on the Server").text("Notes").build();
        let row = adw::ActionRow::builder().title("Sign in with the browser").use_markup(false).build();
        let button = gtk::Button::builder().label("Sign In…").valign(gtk::Align::Center).sensitive(false).build();
        button.add_css_class("suggested-action");
        row.add_suffix(&button);
        group.add(&server);
        group.add(&folder);
        group.add(&row);
        let check = {
            let (server, folder, button) = (server.clone(), folder.clone(), button.clone());
            move || {
                let folder_named = !folder.text().trim().trim_matches('/').is_empty();
                button.set_sensitive(!server.text().trim().is_empty() && folder_named);
            }
        };
        let c = check.clone();
        server.connect_changed(move |_| c());
        folder.connect_changed(move |_| check());

        // Set when the dialog closes: nobody is waiting any more.
        let given_up = Arc::new(AtomicBool::new(false));
        let g = given_up.clone();
        dialog.connect_closed(move |_| g.store(true, Ordering::Relaxed));
        let (w, dialog) = (self.clone(), dialog.clone());
        button.connect_clicked(move |button| {
            let typed = dav::server_address(&server.text());
            let on_server = folder.text().trim().trim_matches('/').to_string();
            for widget in [server.upcast_ref::<gtk::Widget>(), folder.upcast_ref(), button.upcast_ref()] {
                widget.set_sensitive(false);
            }
            row.set_subtitle("Asking the server…");
            let failed = {
                let (server, folder, button, row) = (server.clone(), folder.clone(), button.clone(), row.clone());
                Rc::new(move |why: &str| {
                    row.set_subtitle(why);
                    for widget in [server.upcast_ref::<gtk::Widget>(), folder.upcast_ref(), button.upcast_ref()] {
                        widget.set_sensitive(true);
                    }
                })
            };
            let (w, dialog, row, given_up) = (w.clone(), dialog.clone(), row.clone(), given_up.clone());
            in_background(
                move || SignIn::start(&typed),
                move |started| match started {
                    Err(e) => failed(&e.to_string()),
                    Ok(sign_in) => {
                        row.set_subtitle("Waiting for you to sign in there…");
                        let launcher = gtk::UriLauncher::new(&sign_in.url);
                        launcher.launch(Some(&w.window), gio::Cancellable::NONE, |_| {});
                        in_background(
                            move || wait_for(&sign_in, on_server, &given_up),
                            move |result| match result {
                                Ok(Some((account, password))) => {
                                    dialog.close();
                                    w.signed_in(account, password);
                                }
                                Ok(None) => {}
                                Err(why) => failed(&why),
                            },
                        );
                    }
                },
            );
        });
    }

    fn signed_in(self: &Rc<Self>, account: Account, password: String) {
        let mut settings = Settings::load();
        settings.account = Some(account.clone());
        if self.store().is_none() {
            let dir = new_notes_dir();
            if let Err(e) = std::fs::create_dir_all(&dir) {
                self.toast(&format!("Couldn't create {}: {e}", dir.display()));
                return;
            }
            settings.notes_dir = Some(dir.clone());
            self.set_notes_dir(dir);
        }
        settings.save();
        self.sync_banner.set_revealed(false);
        *self.cloud.account.borrow_mut() = Some(account.clone());
        *self.cloud.password.borrow_mut() = Some(password.clone());
        self.toast(&format!("Signed in as {}", account.login));
        self.request_sync(0);
        let w = self.clone();
        in_background(
            move || keyring::store(&account.server, &account.login, &password),
            move |stored| {
                if let Err(e) = stored {
                    w.toast(&format!(
                        "The keyring didn't take the password, so you'll have to sign in again next time: {e}"
                    ));
                }
            },
        );
    }

    fn sign_out(self: &Rc<Self>) {
        let account = self.cloud.account.borrow_mut().take();
        let password = self.cloud.password.borrow_mut().take();
        let mut settings = Settings::load();
        settings.account = None;
        settings.save();
        self.sync_banner.set_revealed(false);
        self.set_status(Status::Never);
        if let Some(account) = account {
            in_background(
                move || {
                    keyring::forget(&account.server, &account.login);
                    if let Some(password) = password {
                        let _ = Client::new(&account, &password).drop_password();
                    }
                },
                |_| {},
            );
        }
    }
}

/// Waits until the user is done in the browser, at most as long as the server does. `None`: they
/// closed the dialog.
fn wait_for(sign_in: &SignIn, folder: String, given_up: &AtomicBool) -> Result<Option<(Account, String)>, String> {
    let start = Instant::now();
    let mut last = String::from("nobody signed in");
    while start.elapsed() < Duration::from_secs(15 * 60) {
        std::thread::sleep(Duration::from_secs(2));
        if given_up.load(Ordering::Relaxed) {
            return Ok(None);
        }
        match sign_in.poll() {
            Ok(Some(Credentials { server, login, password })) => {
                let mut account = Account { server, login, user: String::new(), folder };
                account.user = Client::new(&account, &password).user_id().map_err(|e| e.to_string())?;
                return Ok(Some((account, password)));
            }
            Ok(None) => {}
            // The network may be gone for a moment.
            Err(e) => last = e.to_string(),
        }
    }
    Err(format!("It took too long: {last}"))
}
