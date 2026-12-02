//! The lines of a folder shown as a tree: sub-folders (which may be expanded in place), notes, and
//! the placeholder of an expanded folder that holds nothing. A port of the Android app's `FolderTree`.

use crate::library::Note;
use crate::paths;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeItem {
    Folder {
        path: String,
        /// 0 is the folder on screen.
        depth: usize,
        expanded: bool,
        /// Notes and sub-folders directly inside.
        note_count: usize,
        folder_count: usize,
    },
    Note {
        note: Note,
        /// The file name without `.md`; while searching, the path below the folder on screen.
        file_name: String,
        depth: usize,
    },
    Empty {
        parent: String,
        depth: usize,
    },
}

impl TreeItem {
    pub fn depth(&self) -> usize {
        match self {
            TreeItem::Folder { depth, .. } | TreeItem::Note { depth, .. } | TreeItem::Empty { depth, .. } => *depth,
        }
    }
}

/// The contents of `root`: sub-folders first (by name), then notes as given (newest first).
/// Folders in `expanded` show their own contents right below them, one level deeper. `notes` and
/// `folders` may hold the whole notes tree; only what is under `root` is used.
pub fn build(root: &str, notes: &[Note], folders: &[String], expanded: &HashSet<String>) -> Vec<TreeItem> {
    let mut notes_by_parent: HashMap<&str, Vec<&Note>> = HashMap::new();
    for n in notes {
        notes_by_parent.entry(n.parent()).or_default().push(n);
    }
    let mut folders_by_parent: HashMap<&str, Vec<&String>> = HashMap::new();
    for f in folders {
        folders_by_parent.entry(paths::parent(f)).or_default().push(f);
    }
    let mut out = Vec::new();
    walk(root, 0, &notes_by_parent, &folders_by_parent, expanded, &mut out);
    out
}

fn walk(
    dir: &str,
    depth: usize,
    notes: &HashMap<&str, Vec<&Note>>,
    folders: &HashMap<&str, Vec<&String>>,
    expanded: &HashSet<String>,
    out: &mut Vec<TreeItem>,
) {
    let mut subs: Vec<&String> = folders.get(dir).cloned().unwrap_or_default();
    subs.sort_by_key(|s| paths::name(s).to_lowercase());
    let here = notes.get(dir).cloned().unwrap_or_default();
    if depth > 0 && subs.is_empty() && here.is_empty() {
        out.push(TreeItem::Empty { parent: dir.to_string(), depth });
    }
    for sub in subs {
        let open = expanded.contains(sub.as_str());
        out.push(TreeItem::Folder {
            path: sub.clone(),
            depth,
            expanded: open,
            note_count: notes.get(sub.as_str()).map_or(0, Vec::len),
            folder_count: folders.get(sub.as_str()).map_or(0, Vec::len),
        });
        if open {
            walk(sub, depth + 1, notes, folders, expanded, out);
        }
    }
    for note in here {
        out.push(TreeItem::Note { note: note.clone(), file_name: note.file_name().to_string(), depth });
    }
}

/// Whether `note` matches a search for `query` (case-insensitive) in its title, preview or `name`.
pub fn matches(note: &Note, name: &str, query: &str) -> bool {
    let q = query.to_lowercase();
    note.title.to_lowercase().contains(&q)
        || note.preview.to_lowercase().contains(&q)
        || name.to_lowercase().contains(&q)
}

/// Notes anywhere below `root` matching `query`, as a flat list. Each one's file name carries its
/// path below `root`, so the folder it is in shows.
pub fn search(root: &str, notes: &[Note], query: &str) -> Vec<TreeItem> {
    let prefix = format!("{root}/");
    notes
        .iter()
        .filter_map(|n| {
            let rel = n.path.strip_prefix(&prefix)?;
            let rel = rel.strip_suffix(".md").or_else(|| rel.strip_suffix(".MD")).unwrap_or(rel);
            matches(n, rel, query).then(|| TreeItem::Note { note: n.clone(), file_name: rel.to_string(), depth: 0 })
        })
        .collect()
}

/// The breadcrumb for `path`: each folder from the top down with its full path, e.g.
/// `Pages/A/B` → (Pages, Pages), (A, Pages/A), (B, Pages/A/B).
pub fn crumbs(path: &str) -> Vec<(String, String)> {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    (0..parts.len()).map(|i| (parts[i].to_string(), parts[..=i].join("/"))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(path: &str, title: &str, modified: i64) -> Note {
        Note { path: path.into(), title: title.into(), preview: String::new(), modified, size: 0 }
    }

    fn data() -> (Vec<Note>, Vec<String>) {
        // Newest first, as the library hands them out.
        let notes = vec![
            note("Pages/Job/Latest.md", "Continued search", 5),
            note("Pages/Job/Apps/Lab A.md", "Lab A", 4),
            note("Pages/Job/Older.md", "Older", 3),
            note("Pages/Job/Apps/Done/Old lab.md", "Old lab", 2),
            note("Pages/Other/X.md", "X", 1),
        ];
        let folders = [
            "Pages",
            "Pages/Job",
            "Pages/Job/Apps",
            "Pages/Job/Apps/Done",
            "Pages/Job/archive",
            "Pages/Job/Empty",
            "Pages/Other",
        ]
        .map(String::from)
        .to_vec();
        (notes, folders)
    }

    fn describe(items: &[TreeItem]) -> Vec<String> {
        items
            .iter()
            .map(|it| {
                "  ".repeat(it.depth())
                    + &match it {
                        TreeItem::Folder { path, expanded, note_count, folder_count, .. } => format!(
                            "{}{} ({folder_count}/{note_count})",
                            if *expanded { "v " } else { "> " },
                            paths::name(path)
                        ),
                        TreeItem::Note { note, file_name, .. } => format!("{} [{file_name}]", note.title),
                        TreeItem::Empty { .. } => "(empty)".into(),
                    }
            })
            .collect()
    }

    fn set(items: &[&str]) -> HashSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn folders_come_first_by_name_then_notes_newest_first() {
        let (notes, folders) = data();
        assert_eq!(
            describe(&build("Pages/Job", &notes, &folders, &set(&[]))),
            vec!["> Apps (1/1)", "> archive (0/0)", "> Empty (0/0)", "Continued search [Latest]", "Older [Older]"]
        );
    }

    #[test]
    fn expanded_folders_show_their_contents_in_place_one_level_deeper() {
        let (notes, folders) = data();
        assert_eq!(
            describe(&build(
                "Pages/Job",
                &notes,
                &folders,
                &set(&["Pages/Job/Apps", "Pages/Job/Apps/Done", "Pages/Job/Empty"])
            )),
            vec![
                "v Apps (1/1)",
                "  v Done (0/1)",
                "    Old lab [Old lab]",
                "  Lab A [Lab A]",
                "> archive (0/0)",
                "v Empty (0/0)",
                "  (empty)",
                "Continued search [Latest]",
                "Older [Older]",
            ]
        );
    }

    #[test]
    fn a_closed_folder_hides_even_its_open_sub_folders() {
        let (notes, folders) = data();
        assert_eq!(
            describe(&build("Pages/Job", &notes, &folders, &set(&["Pages/Job/Apps/Done"]))),
            vec!["> Apps (1/1)", "> archive (0/0)", "> Empty (0/0)", "Continued search [Latest]", "Older [Older]"]
        );
    }

    #[test]
    fn search_covers_the_whole_folder_and_shows_where_each_match_is() {
        let (notes, _) = data();
        assert_eq!(
            describe(&search("Pages/Job", &notes, "lab")),
            vec!["Lab A [Apps/Lab A]", "Old lab [Apps/Done/Old lab]"]
        );
        assert_eq!(
            describe(&search("Pages/Job", &notes, "latest")),
            vec!["Continued search [Latest]"],
            "file names match too"
        );
    }

    #[test]
    fn the_breadcrumb_names_every_folder_from_the_top() {
        let c = crumbs("Pages/Job/Apps");
        let expected: Vec<(String, String)> = [("Pages", "Pages"), ("Job", "Pages/Job"), ("Apps", "Pages/Job/Apps")]
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        assert_eq!(c, expected);
    }
}
