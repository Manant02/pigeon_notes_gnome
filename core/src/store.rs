//! Changes to the notes folder: saving, creating, renaming, moving and deleting notes and folders,
//! carrying each note's `Name.assets/` folder along. A port of the file side of the Android app's
//! `NotesRepository`. The Nextcloud desktop client picks every change up and syncs it.

use crate::note_text;
use crate::paths::{self, encode_link};
use chrono::NaiveDateTime;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

/// How a file or folder is removed. The app moves things to the desktop's trash, so a deletion
/// can be undone even after the Nextcloud client has synced it; tests delete outright.
pub type Remover = fn(&Path) -> io::Result<()>;

/// Deletes for good.
pub fn remove_for_good(path: &Path) -> io::Result<()> {
    if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) }
}

/// The notes folder, for changing it.
#[derive(Clone)]
pub struct Store {
    pub root: PathBuf,
    remove: Remover,
}

/// What stopped a folder from being deleted.
#[derive(Debug, PartialEq, Eq)]
pub enum FolderDeletion {
    Deleted,
    /// `remaining` are the files still in the folder, relative to it.
    NotEmpty {
        remaining: Vec<String>,
    },
}

impl Store {
    pub fn new(root: impl Into<PathBuf>, remove: Remover) -> Store {
        Store { root: root.into(), remove }
    }

    /// Removes a file or folder and nothing else.
    pub(crate) fn remove(&self, path: &str) -> io::Result<()> {
        (self.remove)(&self.file(path))
    }

    pub fn file(&self, path: &str) -> PathBuf {
        if path.is_empty() { self.root.clone() } else { self.root.join(path) }
    }

    pub fn exists(&self, path: &str) -> bool {
        self.file(path).exists()
    }

    pub fn read(&self, path: &str) -> io::Result<String> {
        fs::read(self.file(path)).map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    /// Writes the note. The text goes to a temporary file first, which is then renamed over the
    /// note, so a crash never leaves half a note behind. The temporary name ends in `~`, which the
    /// Nextcloud client ignores. No-op when the text is unchanged.
    pub fn save(&self, path: &str, text: &str) -> io::Result<()> {
        let file = self.file(path);
        if fs::read(&file).is_ok_and(|b| b == text.as_bytes()) {
            return Ok(());
        }
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = file.with_file_name(format!(".{}.pigeon~", paths::name(path)));
        fs::write(&tmp, text)?;
        fs::rename(&tmp, &file)
    }

    /// Creates a note in `folder` with a unique name and returns its path. With a `title` that
    /// names the file; otherwise the name follows the H1 of `initial_text` (see
    /// [`note_text::new_stem`]): a `note-yyMMdd-HHmm_Title` name, or just the title under `Pages/`.
    pub fn create(
        &self,
        folder: &str,
        title: Option<&str>,
        initial_text: &str,
        now: NaiveDateTime,
    ) -> io::Result<String> {
        fs::create_dir_all(self.file(folder))?;
        let stem = match title {
            Some(t) => note_text::sanitize_file_name(t),
            None => note_text::new_stem(folder, note_text::heading(initial_text).as_deref(), now),
        };
        let path = self.unique_path(folder, &stem, ".md");
        // create_new: never overwrite a file that appeared in the meantime.
        use std::io::Write;
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.file(&path))?
            .write_all(initial_text.as_bytes())?;
        Ok(path)
    }

    /// Gives a note the file name its H1 asks for ([`note_text::name_for_title`]), carrying its
    /// assets along. `fresh` marks a note created in this editing session. Returns the new path,
    /// or `None` when the name stays.
    pub fn rename_to_title(&self, path: &str, fresh: bool) -> io::Result<Option<String>> {
        if !self.exists(path) {
            return Ok(None);
        }
        let Some(stem) = note_text::name_for_title(path, &self.read(path)?, fresh) else { return Ok(None) };
        let moved = self.move_note(path, None, Some(&stem))?;
        Ok((moved != path).then_some(moved))
    }

    /// Moves a note to `new_parent` (`""` = root, `None` = keep) and/or gives it `new_title`
    /// (`None` = keep), carrying its assets folder along and rewriting the links inside. Returns
    /// the new path.
    pub fn move_note(&self, path: &str, new_parent: Option<&str>, new_title: Option<&str>) -> io::Result<String> {
        let parent = new_parent.unwrap_or(paths::parent(path));
        let clean = match new_title {
            Some(t) => note_text::sanitize_file_name(t),
            None => note_text::title(path).to_string(),
        };
        if parent == paths::parent(path) && clean == note_text::title(path) {
            return Ok(path.to_string());
        }
        fs::create_dir_all(self.file(parent))?;
        let new_path = self.unique_path(parent, &clean, ".md");

        let old_assets = paths::asset_dir(path);
        let new_assets = paths::asset_dir(&new_path);
        let original = self.read(path)?;
        let mut text = original.clone();
        // Another note in the folder (typically a conflict copy) may share the assets: then they stay put.
        if self.file(&old_assets).is_dir()
            && !self.referenced_by_other_notes(&old_assets, path)
            && !self.exists(&new_assets)
        {
            let old_prefix = asset_link_prefix(&old_assets);
            let new_prefix = asset_link_prefix(&new_assets);
            text = replace_path_starts(&text, &encode_link(&old_prefix), &encode_link(&new_prefix));
            text = replace_path_starts(&text, &old_prefix, &new_prefix);
            fs::rename(self.file(&old_assets), self.file(&new_assets))?;
        }
        if text != original {
            self.save(path, &text)?;
        }
        fs::rename(self.file(path), self.file(&new_path))?;
        Ok(new_path)
    }

    /// Deletes a note. Assets folders the note used (its own and any other `*.assets` in the same
    /// folder it links to) go with it, unless another note in that folder still references them.
    pub fn delete(&self, path: &str) -> io::Result<()> {
        let text = self.read(path).unwrap_or_default();
        (self.remove)(&self.file(path))?;
        let dir = paths::parent(path);
        let mut candidates = vec![paths::asset_dir(path)];
        candidates.extend(self.asset_dirs_in(dir).into_iter().filter(|a| references(&text, a)));
        candidates.dedup();
        for assets in candidates {
            if self.file(&assets).is_dir() && !self.referenced_by_other_notes(&assets, path) {
                (self.remove)(&self.file(&assets))?;
            }
        }
        Ok(())
    }

    /// Removes a note this app has just created and nobody changed: there is nothing in it worth
    /// keeping, so it doesn't go to the trash.
    pub fn discard_new(&self, path: &str) -> io::Result<()> {
        fs::remove_file(self.file(path))
    }

    /// Creates a page folder (`parent` = `Pages`), a folder inside one, or a tag (`parent` =
    /// `Tags`) and returns its path, or `None` if the name is taken.
    pub fn create_folder(&self, parent: &str, name: &str) -> io::Result<Option<String>> {
        let clean = note_text::sanitize_file_name(name);
        if clean.ends_with(".assets") || clean.starts_with('.') {
            return Ok(None);
        }
        let path = paths::join(parent, &clean);
        if self.exists(&path) {
            return Ok(None);
        }
        fs::create_dir_all(self.file(&path))?;
        Ok(Some(path))
    }

    /// Renames a folder, carrying everything inside it. Returns the new path (the old one when the
    /// name is taken or unchanged).
    pub fn rename_folder(&self, path: &str, new_name: &str) -> io::Result<String> {
        let clean = note_text::sanitize_file_name(new_name);
        if clean == paths::name(path) || clean.starts_with('.') {
            return Ok(path.to_string());
        }
        let new_path = paths::join(paths::parent(path), &clean);
        if self.exists(&new_path) {
            return Ok(path.to_string());
        }
        fs::rename(self.file(path), self.file(&new_path))?;
        Ok(new_path)
    }

    /// Deletes a page folder or tag, but only when it holds nothing at all: notes, images and any
    /// other file count (dot-files too), so nothing is ever removed unnoticed.
    pub fn delete_folder(&self, path: &str) -> io::Result<FolderDeletion> {
        let mut remaining = Vec::new();
        files_under(&self.file(path), "", &mut remaining)?;
        remaining.sort();
        if !remaining.is_empty() {
            return Ok(FolderDeletion::NotEmpty { remaining });
        }
        (self.remove)(&self.file(path))?;
        Ok(FolderDeletion::Deleted)
    }

    /// Stores `bytes` as an asset of the note at `note_path` and returns the relative link to put
    /// in the Markdown, e.g. `My%20note.assets/photo.jpg`. The folder is created on first use only.
    pub fn insert_asset(&self, note_path: &str, bytes: &[u8], suggested_name: &str) -> io::Result<String> {
        let dir = paths::asset_dir(note_path);
        fs::create_dir_all(self.file(&dir))?;
        let clean = note_text::sanitize_file_name(suggested_name);
        let (stem, ext) = match clean.rfind('.') {
            Some(dot) if dot > 0 => (&clean[..dot], &clean[dot..]),
            _ => (clean.as_str(), ""),
        };
        let asset = self.unique_path(&dir, stem, ext);
        fs::write(self.file(&asset), bytes)?;
        let rel = asset.strip_prefix(&format!("{}/", paths::parent(note_path))).unwrap_or(&asset);
        Ok(encode_link(rel))
    }

    /// Resolves a relative Markdown link (e.g. `../img/x.png`) against the note's folder. `None`
    /// for web links and for anything outside the notes folder.
    pub fn resolve_link(&self, note_path: &str, link: &str) -> Option<PathBuf> {
        if link.contains("://") || link.starts_with("data:") || link.starts_with("mailto:") {
            return None;
        }
        let link = link.split(['#', '?']).next().unwrap_or("");
        let decoded = paths::decode_link(link);
        let mut out: Vec<String> =
            paths::parent(note_path).split('/').filter(|s| !s.is_empty()).map(str::to_string).collect();
        for c in Path::new(&decoded).components() {
            match c {
                Component::Normal(s) => out.push(s.to_string_lossy().into_owned()),
                Component::ParentDir => {
                    out.pop()?;
                }
                Component::CurDir => {}
                _ => return None, // absolute paths
            }
        }
        Some(self.file(&out.join("/")))
    }

    /// `*.assets` folders that exist in `dir`.
    fn asset_dirs_in(&self, dir: &str) -> Vec<String> {
        let Ok(entries) = fs::read_dir(self.file(dir)) else { return Vec::new() };
        entries
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.ends_with(".assets"))
            .map(|n| paths::join(dir, &n))
            .collect()
    }

    /// True if any note in the folder of `asset_dir`, other than `except`, links into it.
    fn referenced_by_other_notes(&self, asset_dir: &str, except: &str) -> bool {
        let dir = paths::parent(asset_dir);
        let Ok(entries) = fs::read_dir(self.file(dir)) else { return false };
        entries.flatten().any(|e| {
            let Ok(name) = e.file_name().into_string() else { return false };
            let rel = paths::join(dir, &name);
            e.path().is_file()
                && paths::is_note(&name)
                && rel != except
                && references(&fs::read_to_string(e.path()).unwrap_or_default(), asset_dir)
        })
    }

    pub(crate) fn unique_path(&self, dir: &str, stem: &str, ext: &str) -> String {
        let mut candidate = paths::join(dir, &format!("{stem}{ext}"));
        let mut n = 2;
        while self.exists(&candidate) {
            candidate = paths::join(dir, &format!("{stem} {n}{ext}"));
            n += 1;
        }
        candidate
    }
}

fn asset_link_prefix(asset_dir: &str) -> String {
    format!("{}/", paths::name(asset_dir))
}

/// True if `text` links into the folder at `asset_dir`, i.e. contains `Name.assets/` (raw or
/// percent-encoded) as the start of a relative path; `../Name.assets/` or `MyName.assets/` do not count.
fn references(text: &str, asset_dir: &str) -> bool {
    let prefix = asset_link_prefix(asset_dir);
    let encoded = encode_link(&prefix);
    for needle in [prefix.as_str(), encoded.as_str()] {
        let mut from = 0;
        while let Some(i) = text[from..].find(needle).map(|i| i + from) {
            if starts_path(text, i) {
                return true;
            }
            from = i + 1;
        }
    }
    false
}

/// `text` with every `old` that starts a relative path (see [`references`]) replaced by `new`.
fn replace_path_starts(text: &str, old: &str, new: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (i, _) in text.match_indices(old) {
        if i >= last && starts_path(text, i) {
            out.push_str(&text[last..i]);
            out.push_str(new);
            last = i + old.len();
        }
    }
    out.push_str(&text[last..]);
    out
}

fn starts_path(text: &str, at: usize) -> bool {
    if at == 0 {
        return true;
    }
    let before = &text.as_bytes()[..at];
    let prev = before[at - 1];
    if prev == b'/' {
        return at >= 2 && before[at - 2] == b'.' && (at < 3 || before[at - 3] != b'.');
    }
    let c = text[..at].chars().next_back().unwrap();
    !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '%'))
}

fn files_under(dir: &Path, rel: &str, out: &mut Vec<String>) -> io::Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        let r = paths::join(rel, &name);
        if e.file_type()?.is_dir() {
            files_under(&e.path(), &r, out)?;
        } else {
            out.push(r);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::TempDir;
    use crate::library::{Library, Page};
    use chrono::NaiveDate;

    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 10, 8).unwrap().and_hms_opt(13, 28, 0).unwrap()
    }

    fn store(d: &TempDir) -> Store {
        Store::new(&d.0, remove_for_good)
    }

    #[test]
    fn a_quick_note_is_named_after_the_moment_and_tagging_moves_it() {
        let d = TempDir::new();
        let s = store(&d);
        let path = s.create("", None, "Remember this\n", now()).unwrap();
        assert_eq!(path, "note-261008-1328.md");
        assert!(note_text::is_quick_note_name(&path));
        assert_eq!(s.create("", None, "", now()).unwrap(), "note-261008-1328 2.md", "same minute gets a suffix");

        let tagged = s.move_note(&path, Some("Tags/Ideas"), None).unwrap();
        assert_eq!(tagged, "Tags/Ideas/note-261008-1328.md");
        assert_eq!(paths::tag_of(&tagged), Some("Ideas"));
        let paged = s.move_note(&tagged, Some("Pages"), None).unwrap();
        assert_eq!(paged, "Pages/note-261008-1328.md");
        assert_eq!(d.text(&paged).as_deref(), Some("Remember this\n"));
        assert!(!d.exists(&tagged));
        let lib = Library::scan(&d.0, None).unwrap();
        assert!(matches!(lib.structure().pages.as_slice(), [Page::Single(_)]));
    }

    #[test]
    fn new_notes_are_named_after_their_h1_and_follow_it_when_renamed() {
        let d = TempDir::new();
        let s = store(&d);
        let quick = s.create("", None, note_text::NEW_NOTE_TEXT, now()).unwrap();
        assert_eq!(quick, "note-261008-1328_New-Note.md");
        s.save(&quick, "# Groceries\n\nmilk\n").unwrap();
        let renamed = s.rename_to_title(&quick, false).unwrap();
        assert_eq!(renamed.as_deref(), Some("note-261008-1328_Groceries.md"));
        assert_eq!(s.rename_to_title(renamed.as_deref().unwrap(), false).unwrap(), None, "already fits");
        assert_eq!(d.text("note-261008-1328_Groceries.md").as_deref(), Some("# Groceries\n\nmilk\n"));

        let page = s.create("Pages/Recipes", None, note_text::NEW_NOTE_TEXT, now()).unwrap();
        assert_eq!(page, "Pages/Recipes/New-Note.md");
        s.save(&page, "# Lasagne al forno\n").unwrap();
        assert_eq!(s.rename_to_title(&page, false).unwrap(), None, "notes in page folders keep their name");
        assert_eq!(s.rename_to_title(&page, true).unwrap().as_deref(), Some("Pages/Recipes/Lasagne-al-forno.md"));
    }

    #[test]
    fn renaming_to_the_title_carries_the_assets() {
        let d = TempDir::new();
        d.put("note-261008-1328.md", "Old note\n\n![p](note-261008-1328.assets/p.png)\n");
        d.put("note-261008-1328.assets/p.png", "img");
        let s = store(&d);
        s.save("note-261008-1328.md", "# Trip\n\n![p](note-261008-1328.assets/p.png)\n").unwrap();
        assert_eq!(
            s.rename_to_title("note-261008-1328.md", false).unwrap().as_deref(),
            Some("note-261008-1328_Trip.md")
        );
        assert_eq!(
            d.text("note-261008-1328_Trip.md").as_deref(),
            Some("# Trip\n\n![p](note-261008-1328_Trip.assets/p.png)\n")
        );
        assert_eq!(d.text("note-261008-1328_Trip.assets/p.png").as_deref(), Some("img"));
        assert!(!d.exists("note-261008-1328.md"));
        assert!(!d.exists("note-261008-1328.assets"));
    }

    #[test]
    fn shared_assets_stay_where_another_note_needs_them() {
        let d = TempDir::new();
        d.put("A.md", "![p](A.assets/p.png)\n");
        d.put("A (conflict 2026-10-08 13-30).md", "![p](A.assets/p.png) older\n");
        d.put("A.assets/p.png", "img");
        let s = store(&d);
        assert_eq!(s.move_note("A.md", None, Some("B")).unwrap(), "B.md");
        assert_eq!(d.text("B.md").as_deref(), Some("![p](A.assets/p.png)\n"), "links still point at the shared folder");
        assert!(d.exists("A.assets/p.png"));
        s.delete("B.md").unwrap();
        assert!(d.exists("A.assets/p.png"), "the conflict copy still links into it");
        s.delete("A (conflict 2026-10-08 13-30).md").unwrap();
        assert!(!d.exists("A.assets"), "the last note using it takes it along");
    }

    #[test]
    fn encoded_links_move_too_and_lookalike_folders_are_left_alone() {
        let d = TempDir::new();
        d.put("My note.md", "![a](My%20note.assets/a.png) ![b](NotMy note.assets/b.png)\n");
        d.put("My note.assets/a.png", "a");
        let s = store(&d);
        let moved = s.move_note("My note.md", None, Some("Other")).unwrap();
        assert_eq!(moved, "Other.md");
        assert_eq!(d.text("Other.md").as_deref(), Some("![a](Other.assets/a.png) ![b](NotMy note.assets/b.png)\n"));
        assert!(!references("![x](../A.assets/x.png)", "A.assets"));
        assert!(references("![x](./A.assets/x.png)", "A.assets"));
        assert!(!references("![x](MyA.assets/x.png)", "A.assets"));
    }

    #[test]
    fn an_empty_folder_can_be_deleted_a_non_empty_one_is_kept() {
        let d = TempDir::new();
        d.put("Tags/Keep/Note.md", "hi");
        d.put("Tags/Keep/scan.pdf", "%PDF");
        let s = store(&d);
        assert_eq!(s.create_folder("Tags", "Temp").unwrap().as_deref(), Some("Tags/Temp"));
        assert_eq!(s.create_folder("Tags", "Temp").unwrap(), None, "duplicate folder names are refused");
        assert_eq!(s.delete_folder("Tags/Temp").unwrap(), FolderDeletion::Deleted);
        assert!(!d.exists("Tags/Temp"));
        assert_eq!(
            s.delete_folder("Tags/Keep").unwrap(),
            FolderDeletion::NotEmpty { remaining: vec!["Note.md".into(), "scan.pdf".into()] }
        );
        assert!(d.exists("Tags/Keep/scan.pdf"));
    }

    #[test]
    fn renaming_a_page_folder_moves_its_notes_and_assets() {
        let d = TempDir::new();
        d.put("Pages/Old/Note.md", "![p](Note.assets/p.png)");
        d.put("Pages/Old/Note.assets/p.png", "PNG");
        let s = store(&d);
        assert_eq!(s.rename_folder("Pages/Old", "New").unwrap(), "Pages/New");
        assert_eq!(d.text("Pages/New/Note.md").as_deref(), Some("![p](Note.assets/p.png)"));
        assert!(d.exists("Pages/New/Note.assets/p.png"));
        assert!(!d.exists("Pages/Old"));
    }

    #[test]
    fn assets_and_links() {
        let d = TempDir::new();
        d.put("Pages/Trip/Day one.md", "x");
        let s = store(&d);
        let link = s.insert_asset("Pages/Trip/Day one.md", b"jpg", "photo.jpg").unwrap();
        assert_eq!(link, "Day%20one.assets/photo.jpg");
        assert_eq!(
            s.insert_asset("Pages/Trip/Day one.md", b"jpg", "photo.jpg").unwrap(),
            "Day%20one.assets/photo%202.jpg"
        );
        assert_eq!(
            s.resolve_link("Pages/Trip/Day one.md", &link),
            Some(d.0.join("Pages/Trip/Day one.assets/photo.jpg"))
        );
        assert_eq!(s.resolve_link("Pages/Trip/Day one.md", "../../img/x.png"), Some(d.0.join("img/x.png")));
        assert_eq!(s.resolve_link("a.md", "../outside.png"), None);
        assert_eq!(s.resolve_link("a.md", "https://example.com/x.png"), None);
    }

    #[test]
    fn saving_replaces_the_file_and_leaves_no_temporary_file() {
        let d = TempDir::new();
        d.put("a.md", "old");
        let s = store(&d);
        s.save("a.md", "new").unwrap();
        assert_eq!(d.text("a.md").as_deref(), Some("new"));
        assert_eq!(fs::read_dir(&d.0).unwrap().count(), 1);
    }
}
