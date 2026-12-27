//! Settings kept on this computer, in `~/.config/pigeon-notes/settings.json`.

use pigeon_core::sync::dav::Account;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Default, Serialize, Deserialize)]
pub struct Settings {
    /// The local copy of the notes folder, kept in sync by the Nextcloud desktop client or by the
    /// app itself.
    pub notes_dir: Option<PathBuf>,
    /// The account the app syncs the folder with; its password is in the keyring.
    #[serde(default)]
    pub account: Option<Account>,
}

fn file() -> PathBuf {
    gtk::glib::user_config_dir().join("pigeon-notes").join("settings.json")
}

impl Settings {
    pub fn load() -> Settings {
        std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let path = file();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }

    /// Where the notes probably are when nothing is set yet: the Nextcloud client's default folder.
    pub fn guess_notes_dir() -> Option<PathBuf> {
        let home = gtk::glib::home_dir();
        ["Nextcloud/Notes", "Nextcloud/notes"].iter().map(|p| home.join(p)).find(|p| p.is_dir())
    }
}
