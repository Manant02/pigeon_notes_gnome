//! Syncing the notes folder with Nextcloud directly, for computers without the desktop client.
//!
//! What a file is compared with is the state both sides last agreed on: its ETag on the server and
//! its content here. The server is asked folder by folder, and only for folders whose ETag changed,
//! since Nextcloud changes a folder's ETag along with anything in it. The rules are those of the
//! Android app's `SyncEngine`; but there every change goes through the app and is written down,
//! while here any program may change the folder, so what changed is found by looking.
//!
//! Nothing that isn't on both sides is ever lost: what changed on both sides is kept twice, what
//! was deleted on the server goes to the trash here, what changed on one side wins over its
//! deletion on the other, and a sync that would delete most of the notes stops and asks.

pub mod dav;
mod decision;
#[cfg(test)]
mod tests;

use crate::page_prefs;
use crate::paths;
use crate::store::{Store, remove_for_good};
use dav::{Account, Client, Entry, Error, Result};
use decision::{Action, Local, decide};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

/// A file or folder as both sides last agreed on it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Known {
    #[serde(default)]
    dir: bool,
    /// On a folder a promise that everything in it is in sync; so `None` until it is.
    etag: Option<String>,
    /// While this is the same, so is the content.
    #[serde(default)]
    stamp: Stamp,
    #[serde(default)]
    hash: String,
}

/// What tells whether a file changed without reading it. Times in nanoseconds since 1970.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    modified: i64,
    /// When anything about the file changed, its name included: another file with the same date and
    /// size may be renamed to this name. 0: not known, so the file has to be read.
    changed: i64,
    size: u64,
}

impl Stamp {
    fn of(file: &Path) -> io::Result<Stamp> {
        use std::os::unix::fs::MetadataExt;
        let m = fs::symlink_metadata(file)?;
        let time = |secs: i64, nanos: i64| secs * 1_000_000_000 + nanos;
        Ok(Stamp { modified: time(m.mtime(), m.mtime_nsec()), changed: time(m.ctime(), m.ctime_nsec()), size: m.len() })
    }

    /// To be compared with later. A file that was changed just now may change again without its
    /// times showing it, as clocks tick coarsely.
    fn to_keep(self) -> Stamp {
        let now = std::time::SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as i64);
        if (now - self.changed).abs() > 1_000_000_000 { self } else { Stamp { changed: 0, ..self } }
    }

    fn seconds(self) -> i64 {
        self.modified / 1_000_000_000
    }
}

/// What was last agreed, kept in a file outside the notes folder. It only holds for one folder
/// here and one there.
#[derive(Default, Serialize, Deserialize)]
struct State {
    account: Account,
    root: PathBuf,
    files: BTreeMap<String, Known>,
}

/// What a sync did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub downloaded: usize,
    pub uploaded: usize,
    pub deleted: usize,
    /// The copies made of notes that changed on both sides.
    pub conflicts: Vec<String>,
    /// Files that could not be synced, and why. They are tried again the next time.
    pub problems: Vec<(String, String)>,
}

/// A file or folder found here.
#[derive(Clone, Debug)]
struct Seen {
    dir: bool,
    stamp: Stamp,
    hash: String,
    state: Local,
}

/// Dot-files belong to other programs, `~` ends the names of temporary files and backups.
fn skipped(name: &str) -> bool {
    name.starts_with('.') || name.ends_with('~')
}

fn hash_of(bytes: &[u8]) -> String {
    crate::update::sha256_hex(bytes)
}

fn conflict_name(path: &str, now: chrono::NaiveDateTime) -> String {
    let (dir, name) = (paths::parent(path), paths::name(path));
    let dot = name.rfind('.').filter(|i| *i > 0).unwrap_or(name.len());
    paths::join(dir, &format!("{} (conflict {}){}", &name[..dot], now.format("%Y-%m-%d %H-%M"), &name[dot..]))
}

struct Pass<'a> {
    client: &'a Client,
    store: &'a Store,
    state_file: &'a Path,
    say: &'a dyn Fn(&str),
    state: State,
    here: BTreeMap<String, Seen>,
    there: HashMap<String, Entry>,
    /// Folders on the server whose content was asked for.
    walked: HashSet<String>,
    /// Folders with something in them that is not in sync.
    failed: HashSet<String>,
    report: Report,
    unsaved: usize,
}

/// Syncs once. `state_file`: where to keep what was agreed. `say` is told what is going on.
/// `anyway`: also when that deletes most of the notes on one side.
pub fn sync(
    client: &Client,
    account: &Account,
    store: &Store,
    state_file: &Path,
    anyway: bool,
    say: &dyn Fn(&str),
) -> Result<Report> {
    if !store.root.is_dir() {
        return Err(Error::Stopped(format!("The notes folder {} is missing", store.root.display())));
    }
    let state = match fs::read(state_file) {
        Ok(bytes) => serde_json::from_slice::<State>(&bytes).ok(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    // Without a state everything is new on both sides, and what is the same is simply taken over.
    let state = state.filter(|s| s.account == *account && s.root == store.root).unwrap_or_else(|| State {
        account: account.clone(),
        root: store.root.clone(),
        files: BTreeMap::new(),
    });
    let mut pass = Pass {
        client,
        store,
        state_file,
        say,
        state,
        here: BTreeMap::new(),
        there: HashMap::new(),
        walked: HashSet::new(),
        failed: HashSet::new(),
        report: Report::default(),
        unsaved: 0,
    };
    let result = pass.run(anyway);
    // A first sync that got nowhere must not replace what was agreed with another server.
    if result.is_ok() || !pass.state.files.is_empty() {
        let saved = pass.save();
        result.and(saved)?;
    } else {
        result?;
    }
    Ok(pass.report)
}

impl Pass<'_> {
    fn run(&mut self, anyway: bool) -> Result<()> {
        (self.say)("Looking for changes…");
        self.scan("")?;
        for (path, known) in &self.state.files {
            if !self.here.contains_key(path) {
                let gone = Seen { dir: known.dir, stamp: known.stamp, hash: known.hash.clone(), state: Local::Deleted };
                self.here.insert(path.clone(), gone);
            }
        }
        match self.walk("") {
            // The first time the folder may not exist yet.
            Err(e) if e.code() == 404 && !self.walked.contains("") && self.state.files.is_empty() => {
                self.make_root()?;
                self.walk("")?;
            }
            Err(e) if e.code() == 404 && !self.walked.contains("") => {
                let folder = &self.state.account.folder;
                return Err(Error::Stopped(format!("The folder “{folder}” is no longer on the server")));
            }
            other => other?,
        }
        let moved = self.moved();
        if !anyway {
            self.check_losses()?;
        }

        self.new_dirs()?;
        for (path, from) in moved {
            self.attempt(&path, |s| s.move_there(&path, &from))?;
        }
        let paths: BTreeSet<String> = self
            .here
            .iter()
            .filter(|(_, s)| !s.dir)
            .map(|(p, _)| p.clone())
            .chain(self.there.values().filter(|e| !e.is_dir).map(|e| e.path.clone()))
            .collect();
        let mut gone = Vec::new();
        for path in paths {
            match self.decide(&path) {
                Some(Action::None) => {}
                // Last, when what was moved on the server has arrived at its new place.
                Some(Action::DeleteLocal) => gone.push(path),
                Some(action) => self.attempt(&path, |s| s.act(&path, action))?,
                None => {
                    let why = "is a file on one side and a folder on the other".to_string();
                    self.report.problems.push((path.clone(), why));
                    self.mark_failed(&path);
                }
            }
        }
        for path in gone {
            self.attempt(&path, |s| s.delete_here(&path))?;
        }
        self.old_dirs()?;

        // Only now, when everything in them is in sync.
        for dir in &self.walked {
            if !self.failed.contains(dir)
                && let Some(known) = self.state.files.get_mut(dir)
                && let Some(entry) = self.there.get(dir)
            {
                known.etag = entry.etag.clone();
            }
        }
        Ok(())
    }

    // ---- what is where ------------------------------------------------------------------------

    /// Finds what is in a folder here, and how it differs from what was agreed.
    fn scan(&mut self, dir: &str) -> Result<()> {
        for entry in fs::read_dir(self.store.file(dir))? {
            let entry = entry?;
            // Links lead out of the notes folder, and other systems have no such names.
            let (kind, name) = (entry.file_type()?, entry.file_name());
            let Some(name) = name.to_str().filter(|n| !skipped(n) && !kind.is_symlink()) else { continue };
            let path = paths::join(dir, name);
            let known = self.state.files.get(&path);
            // What was a file and is now a folder, or the other way round, is something new.
            if known.is_some_and(|k| k.dir != kind.is_dir()) {
                self.state.files.remove(&path);
            }
            let known = self.state.files.get(&path);
            if kind.is_dir() {
                let state = if known.is_some() { Local::Clean } else { Local::New };
                self.here.insert(path.clone(), Seen { dir: true, stamp: Stamp::default(), hash: String::new(), state });
                self.scan(&path)?;
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let stamp = Stamp::of(&entry.path())?;
            let (hash, state) = match known {
                Some(k) if k.stamp == stamp => (k.hash.clone(), Local::Clean),
                _ => {
                    let hash = hash_of(&fs::read(entry.path())?);
                    let state = match known {
                        Some(k) if k.hash == hash => Local::Clean,
                        Some(_) => Local::Modified,
                        None => Local::New,
                    };
                    (hash, state)
                }
            };
            if state == Local::Clean
                && let Some(known) = self.state.files.get_mut(&path)
            {
                known.stamp = stamp.to_keep();
            }
            self.here.insert(path, Seen { dir: false, stamp, hash, state });
        }
        Ok(())
    }

    /// Asks for a folder on the server, and for those in it that changed.
    fn walk(&mut self, dir: &str) -> Result<()> {
        let entries = self.client.list(dir, true)?;
        self.walked.insert(dir.to_string());
        let mut deeper = Vec::new();
        for e in entries {
            if e.path != dir && skipped(paths::name(&e.path)) {
                continue;
            }
            if e.is_dir && e.path != dir {
                let known = self.state.files.get(&e.path);
                if e.etag.is_none() || known.is_none_or(|k| k.etag != e.etag) {
                    deeper.push(e.path.clone());
                }
            }
            self.there.insert(e.path.clone(), e);
        }
        deeper.iter().try_for_each(|d| self.walk(d))
    }

    /// The ETag of a file on the server, `None` when it isn't there. What is in a folder that
    /// wasn't asked for is as it was.
    fn etag_there(&self, path: &str) -> Option<String> {
        let mut at = path;
        loop {
            let parent = paths::parent(at);
            if self.walked.contains(parent) {
                let entry = self.there.get(at).filter(|e| at != path || !e.is_dir)?;
                return if at == path {
                    Some(entry.etag.clone().unwrap_or_default())
                } else {
                    self.state.files.get(path).and_then(|k| k.etag.clone())
                };
            }
            at = parent;
        }
    }

    /// Whether a folder is on the server.
    fn dir_there(&self, dir: &str) -> bool {
        let mut at = dir;
        while !at.is_empty() {
            if self.walked.contains(paths::parent(at)) {
                let there = self.there.get(at).is_some_and(|e| e.is_dir);
                // Inside one that is as it was, only what was there before is there.
                return there && (at == dir || self.state.files.get(dir).is_some_and(|k| k.dir));
            }
            at = paths::parent(at);
        }
        true
    }

    fn decide(&self, path: &str) -> Option<Action> {
        let seen = self.here.get(path);
        if seen.is_some_and(|s| s.dir && s.state != Local::Deleted) {
            return None;
        }
        let base = self.state.files.get(path).and_then(|k| k.etag.as_deref());
        Some(decide(seen.map(|s| s.state), base, self.etag_there(path).as_deref(), None))
    }

    /// New files that are files deleted elsewhere in the folder, by their content: these were
    /// moved, and can be moved on the server too when nothing happened to them there.
    fn moved(&self) -> Vec<(String, String)> {
        let mut gone: HashMap<&str, Vec<&String>> = HashMap::new();
        for (path, s) in &self.here {
            let known = self.state.files.get(path).and_then(|k| k.etag.as_deref());
            if s.state == Local::Deleted && !s.dir && s.stamp.size > 0 && self.etag_there(path).as_deref() == known {
                gone.entry(&s.hash).or_default().push(path);
            }
        }
        let mut out = Vec::new();
        for (path, s) in &self.here {
            if s.state != Local::New || s.dir || self.etag_there(path).is_some() {
                continue;
            }
            if let Some(from) = gone.get_mut(s.hash.as_str()).filter(|f| !f.is_empty()) {
                let same_name = from.iter().position(|f| paths::name(f) == paths::name(path));
                out.push((path.clone(), from.remove(same_name.unwrap_or(0)).clone()));
            }
        }
        out
    }

    /// Stops when most of the notes would be deleted on one side: then it is more likely that one
    /// of the folders is not the right one than that someone tidied up.
    fn check_losses(&self) -> Result<()> {
        let files = || self.here.iter().filter(|(p, s)| !s.dir && self.state.files.contains_key(*p));
        let total = files().count();
        let too_many = |gone: usize, new: usize| {
            let gone = gone.saturating_sub(new);
            gone >= 3 && gone * 2 > total
        };
        let gone_here = files().filter(|(p, s)| s.state == Local::Deleted && self.etag_there(p).is_some()).count();
        let new_here = self.here.values().filter(|s| !s.dir && s.state == Local::New).count();
        if too_many(gone_here, new_here) {
            return Err(Error::Unsure(format!(
                "{gone_here} of {total} files are no longer in the notes folder on this computer. Syncing deletes them on the server too."
            )));
        }
        let gone_there = files().filter(|(p, s)| s.state == Local::Clean && self.etag_there(p).is_none()).count();
        let new_there = self.there.values().filter(|e| !e.is_dir && !self.here.contains_key(&e.path)).count();
        if too_many(gone_there, new_there) {
            return Err(Error::Unsure(format!(
                "{gone_there} of {total} files are no longer in the notes folder on the server. Syncing moves them to the trash here too."
            )));
        }
        Ok(())
    }

    // ---- folders ------------------------------------------------------------------------------

    fn make_root(&mut self) -> Result<()> {
        let mut folder = String::new();
        for part in self.state.account.folder.trim_matches('/').split('/') {
            folder = paths::join(&folder, part);
            self.client.at(&folder).make_dir("")?;
        }
        Ok(())
    }

    fn know_dir(&mut self, dir: &str) {
        let known = Known { dir: true, etag: None, stamp: Stamp::default(), hash: String::new() };
        self.state.files.entry(dir.to_string()).or_insert(known);
    }

    /// Creates the folders that are new on one side on the other, outer ones first.
    fn new_dirs(&mut self) -> Result<()> {
        let mut dirs: BTreeSet<String> = self.here.iter().filter(|(_, s)| s.dir).map(|(p, _)| p.clone()).collect();
        dirs.extend(self.there.values().filter(|e| e.is_dir && !e.path.is_empty()).map(|e| e.path.clone()));
        for dir in dirs {
            let state = self.here.get(&dir).filter(|s| s.dir).map(|s| s.state);
            let file_there = self.there.get(&dir).is_some_and(|e| !e.is_dir);
            match (state, self.dir_there(&dir)) {
                (Some(Local::New), false) if !file_there => self.attempt(&dir, |s| s.make_dir_there(&dir))?,
                (Some(Local::New | Local::Clean), true) => self.know_dir(&dir),
                (None, true) if !self.here.contains_key(&dir) => self.attempt(&dir, |s| {
                    fs::create_dir_all(s.store.file(&dir))?;
                    s.know_dir(&dir);
                    Ok(())
                })?,
                (Some(Local::Deleted), false) => {
                    self.state.files.remove(&dir);
                }
                _ => {} // the rest is for `old_dirs`, once the files are done
            }
        }
        Ok(())
    }

    /// Makes sure a folder is on the server, with those around it.
    fn make_dir_there(&mut self, dir: &str) -> Result<()> {
        if self.dir_there(dir) {
            return Ok(());
        }
        self.make_dir_there(paths::parent(dir))?;
        self.client.make_dir(dir)?;
        self.know_dir(dir);
        if let Some(known) = self.state.files.get_mut(dir) {
            known.etag = None;
        }
        self.there.insert(dir.to_string(), Entry { path: dir.to_string(), is_dir: true, etag: None, modified: 0 });
        self.walked.insert(dir.to_string());
        Ok(())
    }

    /// Removes the folders that were removed on one side on the other, inner ones first and only
    /// when they are empty: something in them may be new.
    fn old_dirs(&mut self) -> Result<()> {
        let dirs: Vec<(String, Local)> = self
            .here
            .iter()
            .rev()
            .filter(|(p, s)| s.dir && self.state.files.contains_key(*p))
            .map(|(p, s)| (p.clone(), s.state))
            .collect();
        for (dir, state) in dirs {
            match (state, self.dir_there(&dir)) {
                (Local::Clean, false) => {
                    // Fails when there is something in it; then it is new for the next sync.
                    let _ = fs::remove_dir(self.store.file(&dir));
                    self.state.files.remove(&dir);
                }
                // A file that came back may have brought the folder back.
                (Local::Deleted, true) if !self.store.file(&dir).is_dir() => {
                    self.attempt(&dir, |s| s.delete_dir_there(&dir))?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn delete_dir_there(&mut self, dir: &str) -> Result<()> {
        match self.client.list(dir, true) {
            Ok(entries) if entries.len() > 1 => {
                // Something new is in it. The next sync brings it.
                fs::create_dir_all(self.store.file(dir))?;
                if let Some(known) = self.state.files.get_mut(dir) {
                    known.etag = None;
                }
                self.mark_failed(dir);
                self.failed.insert(dir.to_string());
                return Ok(());
            }
            Ok(_) => self.client.delete(dir, true, None)?,
            Err(e) if e.code() == 404 => {}
            Err(e) => return Err(e),
        }
        self.state.files.remove(dir);
        self.there.remove(dir);
        Ok(())
    }

    // ---- files --------------------------------------------------------------------------------

    /// Does something for one path. What only concerns that path doesn't stop the sync.
    fn attempt(&mut self, path: &str, f: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        match f(self) {
            Ok(()) => {}
            Err(e @ (Error::Offline(_) | Error::Stopped(_) | Error::Unsure(_))) => return Err(e),
            // Signed out, too many requests, maintenance.
            Err(e) if matches!(e.code(), 401 | 429 | 503) => return Err(e),
            Err(e) => {
                self.report.problems.push((path.to_string(), e.to_string()));
                self.mark_failed(path);
            }
        }
        self.unsaved += 1;
        if self.unsaved >= 25 { self.save() } else { Ok(()) }
    }

    /// The folders around a path are not in sync: the next pass must look into them again.
    fn mark_failed(&mut self, path: &str) {
        let mut dir = path;
        while !dir.is_empty() {
            dir = paths::parent(dir);
            self.failed.insert(dir.to_string());
        }
    }

    fn act(&mut self, path: &str, action: Action) -> Result<()> {
        match action {
            Action::None | Action::DeleteLocal | Action::MoveRemote { .. } => Ok(()),
            Action::Download | Action::KeepRemote => {
                (self.say)(&format!("Downloading {}", paths::name(path)));
                let (bytes, etag) = self.client.download(path)?;
                self.write_here(path, &bytes, etag)?;
                self.report.downloaded += 1;
                Ok(())
            }
            Action::Forget => {
                self.state.files.remove(path);
                Ok(())
            }
            Action::Upload { if_match, if_none_match } => self.upload(path, if_match.as_deref(), if_none_match),
            Action::Conflict => self.conflict(path),
            Action::DeleteRemote { if_match } => {
                match self.client.delete(path, false, if_match.as_deref()) {
                    Ok(()) => {
                        self.state.files.remove(path);
                        self.report.deleted += 1;
                        Ok(())
                    }
                    // Changed just now.
                    Err(e) if e.code() == 412 => self.act(path, Action::KeepRemote),
                    Err(e) => Err(e),
                }
            }
        }
    }

    fn know(&mut self, path: &str, etag: Option<String>, stamp: Stamp, hash: String) {
        self.state.files.insert(path.to_string(), Known { dir: false, etag, stamp: stamp.to_keep(), hash });
    }

    /// Fails when the file is no longer as this pass found it: someone is just writing it.
    fn check_untouched(&self, path: &str) -> Result<()> {
        let now = Stamp::of(&self.store.file(path)).ok();
        let then = self.here.get(path).filter(|s| s.state != Local::Deleted).map(|s| s.stamp);
        if now == then { Ok(()) } else { Err(io::Error::other("changed during the sync").into()) }
    }

    /// Puts the server's version in place, with its date, in one step.
    fn write_here(&mut self, path: &str, bytes: &[u8], etag: Option<String>) -> Result<()> {
        let etag = etag.or_else(|| self.there.get(path).and_then(|e| e.etag.clone()));
        let file = self.store.file(path);
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = file.with_file_name(format!(".{}.pigeon~", paths::name(path)));
        fs::write(&tmp, bytes)?;
        if let Some(e) = self.there.get(path).filter(|e| e.modified > 0) {
            let when = UNIX_EPOCH + Duration::from_secs(e.modified as u64);
            let _ = fs::File::options().write(true).open(&tmp).and_then(|f| f.set_modified(when));
        }
        if let Err(e) = self.check_untouched(path) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        fs::rename(&tmp, &file)?;
        self.know(path, etag, Stamp::of(&file)?, hash_of(bytes));
        // The folders it is in may have been removed here meanwhile.
        let mut dir = paths::parent(path);
        while !dir.is_empty() {
            self.know_dir(dir);
            dir = paths::parent(dir);
        }
        Ok(())
    }

    fn upload(&mut self, path: &str, if_match: Option<&str>, if_none_match: bool) -> Result<()> {
        (self.say)(&format!("Uploading {}", paths::name(path)));
        let file = self.store.file(path);
        // Before reading: what is written while this goes on is then a change for the next sync.
        let stamp = match Stamp::of(&file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.mark_failed(path);
                return Ok(());
            }
            other => other?,
        };
        let bytes = fs::read(&file)?;
        self.make_dir_there(paths::parent(path))?;
        match self.client.upload(path, &bytes, stamp.seconds(), if_match, if_none_match) {
            Ok(etag) => {
                let etag = if etag.is_some() { etag } else { self.client.etag(path)? };
                self.know(path, etag, stamp, hash_of(&bytes));
                self.report.uploaded += 1;
                Ok(())
            }
            Err(e) if e.code() == 412 => self.conflict(path),
            Err(e) => Err(e),
        }
    }

    /// Changed on both sides: the server's version gets the name, the one here a new name, and
    /// both end up on both sides.
    fn conflict(&mut self, path: &str) -> Result<()> {
        let (theirs, etag) = self.client.download(path)?;
        let file = self.store.file(path);
        let stamp = Stamp::of(&file)?;
        let ours = fs::read(&file)?;
        if ours == theirs {
            self.know(path, etag, stamp, hash_of(&ours));
            return Ok(());
        }
        // Colours and order of the pages: a copy would be of no use, so the newer ones count.
        if path == page_prefs::FILE {
            let ours_is_newer = self.there.get(path).is_none_or(|e| e.modified < stamp.seconds());
            if ours_is_newer && etag.is_some() {
                return self.upload(path, etag.as_deref(), false);
            }
            return self.write_here(path, &theirs, etag);
        }
        let name = conflict_name(path, chrono::Local::now().naive_local());
        let (stem, ext) = name.split_at(name.rfind('.').filter(|i| name[*i..].len() < 10).unwrap_or(name.len()));
        let copy = self.store.unique_path(paths::parent(path), paths::name(stem), ext);
        fs::rename(&file, self.store.file(&copy))?;
        self.here.remove(path);
        self.state.files.remove(path);
        self.report.conflicts.push(copy.clone());
        self.write_here(path, &theirs, etag)?;
        self.upload(&copy, None, true)
    }

    fn move_there(&mut self, path: &str, from: &str) -> Result<()> {
        self.make_dir_there(paths::parent(path))?;
        match self.client.move_file(from, path) {
            Ok(()) => {}
            // The usual way then: this one is new, the other one deleted.
            Err(e) if matches!(e.code(), 403 | 404 | 409 | 412) => return Ok(()),
            Err(e) => return Err(e),
        }
        self.there.remove(from);
        self.state.files.remove(from);
        self.here.remove(from);
        let etag = self.client.etag(path)?;
        let entry = Entry { path: path.to_string(), is_dir: false, etag: etag.clone(), modified: 0 };
        self.there.insert(path.to_string(), entry);
        if let Some(s) = self.here.get_mut(path) {
            s.state = Local::Clean;
            let (stamp, hash) = (s.stamp, s.hash.clone());
            self.know(path, etag, stamp, hash);
        }
        Ok(())
    }

    fn delete_here(&mut self, path: &str) -> Result<()> {
        self.check_untouched(path)?;
        let file = self.store.file(path);
        let hash = &self.here[path].hash;
        // Moved on the server: it is here again under its new name, no need for it in the trash.
        let elsewhere =
            self.state.files.iter().any(|(p, k)| p != path && !k.dir && k.hash == *hash && self.store.exists(p));
        if elsewhere {
            remove_for_good(&file)?
        } else {
            self.store.remove(path)?
        }
        self.state.files.remove(path);
        self.report.deleted += 1;
        Ok(())
    }

    fn save(&mut self) -> Result<()> {
        self.unsaved = 0;
        if let Some(dir) = self.state_file.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = self.state_file.with_extension("tmp");
        fs::write(&tmp, serde_json::to_vec(&self.state).map_err(io::Error::other)?)?;
        fs::rename(&tmp, self.state_file)?;
        Ok(())
    }
}
