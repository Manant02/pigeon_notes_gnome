//! The folder layout of the notes folder, shared with the Android app:
//! quick notes in the root, long-term pages in [`PAGES_DIR`], tagged notes in [`TAGS_DIR`].

/// Long-term pages: a single `.md` file, or a folder of notes (which may hold folders of its own).
pub const PAGES_DIR: &str = "Pages";
/// Tagged notes: directly in here = untagged, `Tags/<Tag>/` = tagged with `<Tag>`.
pub const TAGS_DIR: &str = "Tags";
/// Archived notes, flat. Kept but not shown.
pub const ARCHIVE_DIR: &str = "_archive";

/// The folder `path` is in (`""` for the root).
pub fn parent(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..i])
}

/// The last component of `path`.
pub fn name(path: &str) -> &str {
    path.rfind('/').map_or(path, |i| &path[i + 1..])
}

/// `dir` joined with `name`, where `dir` may be the root (`""`).
pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") }
}

/// Whether a path is a note: a Markdown file.
pub fn is_note(path: &str) -> bool {
    path.to_lowercase().ends_with(".md")
}

/// The tag of a note under [`TAGS_DIR`]: `None` when it sits directly in the folder (untagged) or elsewhere.
pub fn tag_of(path: &str) -> Option<&str> {
    if !path.contains('/') {
        return None;
    }
    parent(path).strip_prefix("Tags/")
}

/// The page folder a note is in (the innermost one, e.g. `Pages/Recipes/Asian`), or `None`.
pub fn page_folder_of(path: &str) -> Option<&str> {
    if !path.contains('/') {
        return None;
    }
    let p = parent(path);
    p.starts_with("Pages/").then_some(p)
}

/// The assets folder of a note: `Name.assets` next to `Name.md`.
pub fn asset_dir(note_path: &str) -> String {
    format!("{}.assets", note_path.strip_suffix(".md").unwrap_or(note_path))
}

/// Percent-encodes the characters that would break a CommonMark link destination.
pub fn encode_link(rel_path: &str) -> String {
    let mut out = String::with_capacity(rel_path.len() + 8);
    for c in rel_path.chars() {
        match c {
            '%' => out.push_str("%25"),
            ' ' => out.push_str("%20"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3F"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            _ => out.push(c),
        }
    }
    out
}

/// Undoes percent-encoding in a link (`%20` → space). Invalid sequences are kept as they are.
pub fn decode_link(link: &str) -> String {
    let bytes = link.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| link.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_and_page_folders() {
        assert_eq!(tag_of("Tags/coolsite.md"), None);
        assert_eq!(tag_of("Tags/Tech/releasedates.md"), Some("Tech"));
        assert_eq!(page_folder_of("Pages/Recipes/Orange Chicken.md"), Some("Pages/Recipes"));
        assert_eq!(page_folder_of("Pages/Recipes/Asian/Thai/Pad Thai.md"), Some("Pages/Recipes/Asian/Thai"));
        assert_eq!(page_folder_of("Pages/Ideas.md"), None);
    }

    #[test]
    fn links_round_trip() {
        assert_eq!(encode_link("My note.assets/a (1).png"), "My%20note.assets/a%20%281%29.png");
        assert_eq!(decode_link("My%20note.assets/a%20%281%29.png"), "My note.assets/a (1).png");
        assert_eq!(decode_link("100%"), "100%");
        assert_eq!(decode_link("%zz"), "%zz");
    }
}
