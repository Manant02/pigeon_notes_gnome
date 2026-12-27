//! Reading the notes folder: every note with its title and preview, and the three tiers the app
//! shows (quick notes, pages, tagged notes). Unlike the Android app there is no sync bookkeeping:
//! the folder is kept in sync by the Nextcloud desktop client, so the files on disk are the truth.

use crate::note_text;
use crate::paths::{self, ARCHIVE_DIR, PAGES_DIR, TAGS_DIR};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;
use std::time::UNIX_EPOCH;

/// A note in the list index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// Relative to the notes folder, `/`-separated.
    pub path: String,
    pub title: String,
    pub preview: String,
    /// Milliseconds since the epoch.
    pub modified: i64,
    pub size: u64,
}

impl Note {
    pub fn new(path: &str, text: &str, modified: i64) -> Note {
        let (title, preview) = note_text::index(path, text);
        Note { path: path.to_string(), title, preview, modified, size: text.len() as u64 }
    }

    pub fn parent(&self) -> &str {
        paths::parent(&self.path)
    }

    /// The file name without `.md`.
    pub fn file_name(&self) -> &str {
        note_text::title(&self.path)
    }
}

/// A long-term page: one Markdown file directly in `Pages/`, or a folder of notes there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Page {
    /// Shown by its H1 like any note.
    Single(Note),
    /// `notes`: every note in the folder and its sub-folders, newest first.
    Folder { path: String, notes: Vec<Note> },
}

impl Page {
    pub fn path(&self) -> &str {
        match self {
            Page::Single(n) => &n.path,
            Page::Folder { path, .. } => path,
        }
    }

    pub fn name(&self) -> String {
        match self {
            Page::Single(n) if !n.title.is_empty() => n.title.clone(),
            _ => note_text::title(self.path()).to_string(),
        }
    }
}

/// The notes folder as read from disk.
#[derive(Clone, Debug, Default)]
pub struct Library {
    /// Every note, newest first.
    pub notes: Vec<Note>,
    /// Every folder except `*.assets` folders and what is inside them, sorted.
    pub folders: Vec<String>,
}

/// The three tiers of the notes tree. Anything else in the tree is left alone and not shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Structure {
    /// Short-term notes in the root, newest first.
    pub quick: Vec<Note>,
    pub pages: Vec<Page>,
    /// Tag names (sub-folders of `Tags/`).
    pub tags: Vec<String>,
    /// Every note under `Tags/`, tagged or not, newest first.
    pub tagged: Vec<Note>,
    /// Archived notes, newest first.
    pub archived: Vec<Note>,
}

impl Library {
    /// Reads the folder at `root`. Notes whose size and modification time match an entry of
    /// `previous` are not read again. Dot-files and dot-folders (`.obsidian/`) are skipped.
    pub fn scan(root: &Path, previous: Option<&Library>) -> io::Result<Library> {
        let known: HashMap<&str, &Note> =
            previous.map(|p| p.notes.iter().map(|n| (n.path.as_str(), n)).collect()).unwrap_or_default();
        let mut lib = Library::default();
        walk(root, "", false, &known, &mut lib)?;
        lib.notes.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.path.cmp(&b.path)));
        lib.folders.sort();
        Ok(lib)
    }

    pub fn note(&self, path: &str) -> Option<&Note> {
        self.notes.iter().find(|n| n.path == path)
    }

    pub fn structure(&self) -> Structure {
        let notes = &self.notes;
        let parent_is = |n: &&Note, p: &str| n.parent() == p;
        let mut pages: Vec<Page> =
            notes.iter().filter(|n| parent_is(n, PAGES_DIR)).cloned().map(Page::Single).collect();
        for dir in self.folders.iter().filter(|d| paths::parent(d) == PAGES_DIR) {
            let prefix = format!("{dir}/");
            let inside = notes.iter().filter(|n| n.path.starts_with(&prefix)).cloned().collect();
            pages.push(Page::Folder { path: dir.clone(), notes: inside });
        }
        pages.sort_by_key(|p| p.name().to_lowercase());
        let mut tags: Vec<String> =
            self.folders.iter().filter(|d| paths::parent(d) == TAGS_DIR).map(|d| paths::name(d).to_string()).collect();
        tags.sort_by_key(|t| t.to_lowercase());
        Structure {
            quick: notes.iter().filter(|n| n.parent().is_empty()).cloned().collect(),
            pages,
            tags,
            tagged: notes
                .iter()
                .filter(|n| n.parent() == TAGS_DIR || paths::parent(n.parent()) == TAGS_DIR)
                .cloned()
                .collect(),
            archived: notes.iter().filter(|n| n.parent() == ARCHIVE_DIR).cloned().collect(),
        }
    }

    /// Every folder under `Pages/`, nested ones included, relative to it (`Recipes`,
    /// `Recipes/Asian`), sorted so that each folder comes right before its sub-folders.
    pub fn page_folders(&self) -> Vec<String> {
        let mut out: Vec<String> =
            self.folders.iter().filter_map(|f| f.strip_prefix("Pages/")).map(str::to_string).collect();
        out.sort_by_key(|f| f.to_lowercase().replace('/', "\0"));
        out
    }
}

fn walk(root: &Path, rel: &str, in_assets: bool, known: &HashMap<&str, &Note>, lib: &mut Library) -> io::Result<()> {
    let dir = if rel.is_empty() { root.to_path_buf() } else { root.join(rel) };
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else { continue };
        if name.starts_with('.') {
            continue;
        }
        let path = paths::join(rel, &name);
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue, // vanished while we looked
        };
        if meta.is_dir() {
            let assets = in_assets || name.ends_with(".assets");
            if !assets {
                lib.folders.push(path.clone());
            }
            walk(root, &path, assets, known, lib)?;
        } else if !in_assets && paths::is_note(&name) {
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as i64);
            let size = meta.len();
            if let Some(n) = known.get(path.as_str()).filter(|n| n.modified == modified && n.size == size) {
                lib.notes.push((*n).clone());
                continue;
            }
            let text = fs::read(entry.path()).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            let mut note = Note::new(&path, &text, modified);
            note.size = size;
            lib.notes.push(note);
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A fresh, empty directory for a test, removed when dropped.
    pub struct TempDir(pub PathBuf);

    impl TempDir {
        pub fn new() -> TempDir {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "pigeon-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }

        pub fn put(&self, path: &str, text: &str) {
            let p = self.0.join(path);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        }

        pub fn mkdir(&self, path: &str) {
            fs::create_dir_all(self.0.join(path)).unwrap();
        }

        pub fn text(&self, path: &str) -> Option<String> {
            fs::read_to_string(self.0.join(path)).ok()
        }

        pub fn exists(&self, path: &str) -> bool {
            self.0.join(path).exists()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_structure_splits_quick_notes_pages_and_tags() {
        let d = TempDir::new();
        d.put("note-260920-1814.md", "# Buy milk\nand eggs");
        d.put("Pages/Ideas.md", "single page");
        d.put("Pages/Recipes/Orange Chicken.md", "yum");
        d.put("Pages/Recipes/Orange Chicken.assets/p.png", "PNG");
        d.put("Tags/coolsite.md", "untagged");
        d.put("Tags/Tech/releasedates.md", "tagged");
        d.put("_archive/Old.md", "archived");
        d.put("img/shared.png", "PNG");
        d.put(".obsidian/workspace.md", "skipped");
        d.put("Pages/.ztr-directory", "skipped");
        d.mkdir("Tags/Empty");

        let lib = Library::scan(&d.0, None).unwrap();
        let s = lib.structure();
        assert_eq!(s.quick.iter().map(|n| n.path.as_str()).collect::<Vec<_>>(), vec!["note-260920-1814.md"]);
        assert_eq!(s.quick[0].title, "Buy milk", "quick notes are titled by their first H1");
        assert_eq!(s.quick[0].preview, "and eggs");
        assert_eq!(s.pages.iter().map(Page::name).collect::<Vec<_>>(), vec!["Ideas", "Recipes"]);
        assert!(matches!(s.pages[0], Page::Single(_)));
        let Page::Folder { notes, .. } = &s.pages[1] else { panic!() };
        assert_eq!(notes.iter().map(|n| n.title.as_str()).collect::<Vec<_>>(), vec!["Orange Chicken"]);
        assert_eq!(lib.page_folders(), vec!["Recipes"]);
        assert_eq!(s.tags, vec!["Empty", "Tech"]);
        let mut tagged: Vec<_> = s.tagged.iter().map(|n| n.path.as_str()).collect();
        tagged.sort();
        assert_eq!(tagged, vec!["Tags/Tech/releasedates.md", "Tags/coolsite.md"]);
        assert!(lib.notes.iter().all(|n| !n.path.contains(".obsidian")), "dot-folders are skipped");
        assert!(lib.folders.iter().all(|f| !f.contains(".assets")), "assets folders are no folders");
    }

    #[test]
    fn page_folders_can_hold_folders() {
        let d = TempDir::new();
        d.put("Pages/Recipes/Pasta.md", "# Pasta\n");
        d.put("Pages/Recipes/Asian/Curry.md", "# Curry\n");
        d.put("Pages/Recipes/Asian/Curry.assets/p.png", "PNG");
        d.put("Pages/Recipes/Asian/Thai/Pad Thai.md", "# Pad Thai\n");
        d.mkdir("Pages/Recipes/Asian/Japanese");
        let lib = Library::scan(&d.0, None).unwrap();
        let s = lib.structure();
        assert_eq!(
            s.pages.iter().map(Page::name).collect::<Vec<_>>(),
            vec!["Recipes"],
            "only the top folder is a page"
        );
        let Page::Folder { notes, .. } = &s.pages[0] else { panic!() };
        let mut titles: Vec<_> = notes.iter().map(|n| n.title.as_str()).collect();
        titles.sort();
        assert_eq!(titles, vec!["Curry", "Pad Thai", "Pasta"], "a page folder's notes include its sub-folders'");
        assert_eq!(
            lib.page_folders(),
            vec!["Recipes", "Recipes/Asian", "Recipes/Asian/Japanese", "Recipes/Asian/Thai"]
        );
    }

    #[test]
    fn unchanged_notes_are_not_read_again() {
        let d = TempDir::new();
        d.put("a.md", "# A\n");
        let first = Library::scan(&d.0, None).unwrap();
        let mut fake = first.clone();
        fake.notes[0].title = "cached".into();
        assert_eq!(Library::scan(&d.0, Some(&fake)).unwrap().notes[0].title, "cached");
        d.put("a.md", "# Changed title\n");
        assert_eq!(Library::scan(&d.0, Some(&fake)).unwrap().notes[0].title, "Changed title");
    }
}
