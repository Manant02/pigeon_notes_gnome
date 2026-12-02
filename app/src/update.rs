//! Keeping the installed app up to date: see `pigeon_core::update`. Network and disk work runs on
//! a worker thread; the window only hears the outcome.

use pigeon_core::update::{self, Update};
use std::path::PathBuf;
use std::time::Duration;

/// This build's number (the commit count); 0 for a build that couldn't tell.
pub fn build() -> u32 {
    env!("PIGEON_BUILD").parse().unwrap_or(0)
}

pub fn version() -> String {
    version_of(build())
}

pub fn version_of(build: u32) -> String {
    format!("0.1.{build}")
}

static RESTART_INTO: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Asks `main` to start `binary` once the app has quit.
pub fn restart_into(binary: PathBuf) {
    *RESTART_INTO.lock().unwrap() = Some(binary);
}

/// The binary to start after quitting, if a restart was asked for.
pub fn take_restart() -> Option<PathBuf> {
    RESTART_INTO.lock().unwrap().take()
}

/// Where the app is installed (`~/.local`), or `None` when it runs from somewhere else, such as a
/// developer's `target/` folder: such a copy is never replaced. `PIGEON_UPDATE_PREFIX` overrides
/// it, for trying updates out.
pub fn prefix() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("PIGEON_UPDATE_PREFIX") {
        return Some(PathBuf::from(p));
    }
    let prefix = gtk::glib::home_dir().join(".local");
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    (exe == prefix.join("bin/pigeon-notes").canonicalize().ok()? && build() > 0).then_some(prefix)
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .user_agent("pigeon-notes")
        .build()
        .into()
}

/// The newest build above `current`, or `None` when this one is the newest.
pub fn check(current: u32) -> Result<Option<Update>, String> {
    let url = std::env::var("PIGEON_RELEASES_URL").unwrap_or_else(|_| update::RELEASES_URL.to_string());
    let json = agent()
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    update::choose(&json, current).map_err(|e| e.to_string())
}

/// Downloads `u`, checks it against GitHub's checksum and installs it into `prefix`.
pub fn download_and_install(u: &Update, prefix: &std::path::Path) -> Result<PathBuf, String> {
    let bytes = agent()
        .get(&u.url)
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .with_config()
        .limit(200 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    if update::sha256_hex(&bytes) != u.sha256 {
        return Err("the download is damaged (checksum mismatch)".into());
    }
    update::install(&bytes, prefix).map_err(|e| e.to_string())
}
