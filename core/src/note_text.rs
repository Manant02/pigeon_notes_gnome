//! Deriving list metadata and file names from a note's path and text. A port of the Android app's
//! `NoteText`; both apps must name files the same way, since they work on the same folder.

use crate::markdown::blocks::{self, BlockKind};
use crate::paths::{self, PAGES_DIR};
use chrono::NaiveDateTime;
use regex::Regex;
use std::sync::LazyLock;

/// The title a new note starts with, selected in the editor so typing replaces it.
pub const NEW_NOTE_TITLE: &str = "New Note";
/// The whole text of a new note: a note still exactly like this when the editor closes is dropped.
pub const NEW_NOTE_TEXT: &str = "# New Note\n";

const SLUG_MAX: usize = 50;
const STAMP: &str = "%y%m%d-%H%M";

/// `note-yyMMdd-HHmm`, an optional `_Title` (a [`slug`], so no spaces) and a uniqueness suffix.
static STAMPED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^note-(\d{6}-\d{4})(?:_([^ ]*))?( \d+)?$").unwrap());
static UNIQUE_SUFFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" \d+$").unwrap());
static CLOSING_HASHES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+#+$").unwrap());
static APOSTROPHES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"['’]").unwrap());
static NON_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\p{L}\p{M}\p{N}]+").unwrap());
static EMPHASIS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[*_`~]+").unwrap());
static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]]*)\]\([^)]*\)").unwrap());
static BULLET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*([-*+]|\d+[.)])\s+").unwrap());
static TASK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[[ xX]\]\s*").unwrap());
/// The first line of a GitHub alert (`> [!NOTE]`), which says nothing about the note.
static ALERT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^>\s*\[![A-Za-z]+\]\s*$").unwrap());
static UNSAFE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"[/\\:*?"<>|\p{Cc}]"#).unwrap());

/// The file name without `.md`.
pub fn title(path: &str) -> &str {
    let name = paths::name(path);
    name.strip_suffix(".md").or_else(|| name.strip_suffix(".MD")).unwrap_or(name)
}

/// Quick notes get a generated `note-yyMMdd-HHmm[_Title]` name.
pub fn is_quick_note_name(path: &str) -> bool {
    STAMPED.is_match(title(path))
}

/// The list index for a note: its display title and a preview. The title is the note's first H1;
/// without one, a `note-yyMMdd-HHmm_Title` file shows its title part, a bare `note-yyMMdd-HHmm`
/// file its first line (or, when empty, the moment it was made) and any other file its name.
pub fn index(path: &str, text: &str) -> (String, String) {
    if let Some(h) = heading(text) {
        return (clean(&h, 80), preview(text));
    }
    let stem = title(path);
    let Some(stamped) = STAMPED.captures(stem) else { return (stem.to_string(), preview(text)) };
    if let Some(slug) = stamped.get(2).map(|m| m.as_str()).filter(|s| !s.is_empty()) {
        return (slug.replace('-', " "), preview(text));
    }
    let lines = content_lines(text);
    let Some(pos) = lines.iter().position(|l| !l.is_empty() && !l.starts_with("![") && l != "---") else {
        return (stamp_title(&stamped[1]), String::new());
    };
    let title = clean(lines[pos].trim_start_matches(['#', ' ']), 80);
    let rest = lines[pos + 1..].join("\n");
    (title, preview(&rest))
}

/// First meaningful line: skips front matter, headings, blank lines and image-only lines.
pub fn preview(text: &str) -> String {
    preview_max(text, 140)
}

pub fn preview_max(text: &str, max_chars: usize) -> String {
    content_lines(text)
        .iter()
        .find(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("![") && *l != "---" && !ALERT.is_match(l))
        .map(|l| clean(l, max_chars))
        .unwrap_or_default()
}

/// The text of the note's first level-1 heading (`# Title` or `Title` underlined with `===`),
/// markup removed; `None` if it has none. Headings in front matter or code blocks don't count.
pub fn heading(text: &str) -> Option<String> {
    let block = blocks::parse(text).into_iter().find(|b| b.kind == BlockKind::Heading && b.level == 1)?;
    let lines: Vec<&str> = block.source.split('\n').map(str::trim).collect();
    let raw = if lines[0].starts_with('#') {
        CLOSING_HASHES.replace(lines[0].trim_start_matches('#').trim(), "").to_string()
    } else {
        lines[..lines.len() - 1].join(" ") // setext: the underline is the last line
    };
    let h = inline(&raw).trim().to_string();
    (!h.is_empty()).then_some(h)
}

/// `title` as a file name part: runs of spaces and punctuation become one dash, apostrophes go,
/// letters (umlauts included), digits and case stay. At most 50 characters, cut at a dash where
/// possible. Empty when nothing usable is left.
pub fn slug(title: &str) -> String {
    let s = APOSTROPHES.replace_all(title, "");
    let s = NON_WORD.replace_all(&s, "-");
    let s: Vec<char> = s.trim_matches('-').chars().collect();
    if s.len() <= SLUG_MAX {
        return s.into_iter().collect();
    }
    // A dash right after the limit keeps the last word whole.
    let dash = s[..=SLUG_MAX].iter().rposition(|&c| c == '-');
    let cut = match dash {
        Some(d) if d >= SLUG_MAX / 2 => d,
        _ => SLUG_MAX,
    };
    s[..cut].iter().collect::<String>().trim_end_matches('-').to_string()
}

/// The file stem for a new note in `folder` titled `title`: see [`name_for_title`].
pub fn new_stem(folder: &str, title: Option<&str>, now: NaiveDateTime) -> String {
    let slug = title.map(slug).unwrap_or_default();
    if is_page_folder(folder) {
        return if slug.is_empty() { "Untitled".into() } else { slug };
    }
    let stamp = format!("note-{}", now.format(STAMP));
    if slug.is_empty() { stamp } else { format!("{stamp}_{slug}") }
}

/// The file stem the note's H1 asks for, or `None` when the name already fits (or must stay).
/// A `note-yyMMdd-HHmm` name keeps its stamp and carries the title after an underscore, wherever
/// the note is, except inside a page folder. Standalone pages directly in `Pages/` are named by
/// the title alone. Everything else, conflict copies and notes without an H1 keep their name.
/// Names that only differ in spaces versus dashes, punctuation or a ` 2` suffix count as fitting,
/// so desktop-made names aren't touched.
///
/// Notes inside a page folder (`Pages/<Folder>/…`, at any depth) always keep their name: those
/// folders are curated by hand and their file names are part of that. The one exception is a note
/// the app has just created there (`fresh`), whose placeholder name is replaced by its title once.
pub fn name_for_title(path: &str, text: &str, fresh: bool) -> Option<String> {
    let heading = heading(text)?;
    let stem = title(path);
    if stem.contains("(conflict ") {
        return None;
    }
    let slug = slug(&heading);
    let folder = paths::parent(path);
    let in_page_folder = is_in_page_folder(folder);
    if in_page_folder && !fresh {
        return None;
    }
    if let Some(stamped) = STAMPED.captures(stem).filter(|_| !in_page_folder) {
        if stamped.get(2).map_or("", |m| m.as_str()) == slug {
            return None;
        }
        let base = format!("note-{}", &stamped[1]);
        return Some(if slug.is_empty() { base } else { format!("{base}_{slug}") });
    }
    if !is_page_folder(folder) || slug.is_empty() {
        return None;
    }
    let current = self::slug(&UNIQUE_SUFFIX.replace(stem, ""));
    (current != slug).then_some(slug)
}

/// True for a folder inside `Pages/` (a page folder or one nested in it), not `Pages/` itself.
pub fn is_in_page_folder(folder: &str) -> bool {
    folder.starts_with("Pages/")
}

fn is_page_folder(folder: &str) -> bool {
    folder == PAGES_DIR || is_in_page_folder(folder)
}

/// `261008-1328` as "Thu 08.10.26, 13:28".
fn stamp_title(stamp: &str) -> String {
    NaiveDateTime::parse_from_str(stamp, STAMP)
        .map(|t| t.format("%a %d.%m.%y, %H:%M").to_string())
        .unwrap_or_else(|_| format!("note-{stamp}"))
}

/// The trimmed lines of `text`, front matter skipped.
fn content_lines(text: &str) -> Vec<String> {
    let mut body = text;
    if text.starts_with("---")
        && let Some(end) = text[3..].find("\n---").map(|e| e + 3)
    {
        body = &text[(end + 4).min(text.len())..];
    }
    let mut lines: Vec<String> = body.split('\n').map(|l| l.trim().to_string()).collect();
    if body.ends_with('\n') {
        lines.pop();
    }
    lines
}

/// Emphasis markers and link targets removed.
fn inline(text: &str) -> String {
    let s = EMPHASIS.replace_all(text, "");
    LINK.replace_all(&s, "$1").to_string()
}

fn clean(line: &str, max_chars: usize) -> String {
    let s = inline(line);
    let s = BULLET.replace(&s, "");
    let s = TASK.replace(&s, "");
    let s = s.strip_prefix("> ").unwrap_or(&s).trim().to_string();
    if s.chars().count() > max_chars { s.chars().take(max_chars - 1).collect::<String>() + "…" } else { s }
}

/// File names must be safe for Nextcloud, Android and every desktop: keeps Unicode, drops path
/// separators and control characters.
pub fn sanitize_file_name(raw: &str) -> String {
    let s = UNSAFE.replace_all(raw, " ");
    let s: String = s.trim().trim_end_matches('.').chars().take(120).collect();
    if s.is_empty() { "Untitled".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn at() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 10, 8).unwrap().and_hms_opt(13, 28, 0).unwrap()
    }

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.to_string(), b.to_string())
    }

    #[test]
    fn the_first_h1_is_the_heading_wherever_it_is() {
        assert_eq!(heading("# Shopping\n\n- milk\n").as_deref(), Some("Shopping"));
        assert_eq!(heading("Intro text\n\n## Sub\n\n# Later\n").as_deref(), Some("Later"));
        assert_eq!(heading("# Closed ##\n").as_deref(), Some("Closed"));
        assert_eq!(heading("# C#\n").as_deref(), Some("C#"));
        assert_eq!(heading("Setext title\n===\n\nbody\n").as_deref(), Some("Setext title"));
        assert_eq!(heading("# **Big** [plan](http://x)\n").as_deref(), Some("Big plan"));
        assert_eq!(heading("---\ntitle: x\n---\n# Real\n").as_deref(), Some("Real"));
    }

    #[test]
    fn headings_in_code_lower_levels_and_empty_headings_dont_count() {
        assert_eq!(heading("```bash\n# a comment\n```\n"), None);
        assert_eq!(heading("## Only a section\n"), None);
        assert_eq!(heading("#\n"), None);
        assert_eq!(heading("#hashtag\n"), None);
        assert_eq!(heading(""), None);
    }

    #[test]
    fn slugs_turn_spaces_and_punctuation_into_single_dashes() {
        assert_eq!(slug("New Note"), "New-Note");
        assert_eq!(slug("Einkauf: Migros & Coop?"), "Einkauf-Migros-Coop");
        assert_eq!(slug("  Grüezi   Zürich  "), "Grüezi-Zürich");
        assert_eq!(slug("Don’t panic!"), "Dont-panic");
        assert_eq!(slug("a / b"), "a-b");
        assert_eq!(slug("?!"), "");
        let long = slug("This title is much too long to fit into a sensible file name at all");
        assert_eq!(long, "This-title-is-much-too-long-to-fit-into-a-sensible");
    }

    #[test]
    fn new_notes_are_named_after_their_title() {
        assert_eq!(new_stem("", Some("New Note"), at()), "note-261008-1328_New-Note");
        assert_eq!(new_stem("Tags/Work", Some("New Note"), at()), "note-261008-1328_New-Note");
        assert_eq!(new_stem("", None, at()), "note-261008-1328");
        assert_eq!(new_stem("Pages/Recipes", Some("New Note"), at()), "New-Note");
        assert_eq!(new_stem("Pages", Some("?"), at()), "Untitled");
    }

    #[test]
    fn the_h1_titles_every_note_the_file_name_only_without_one() {
        assert_eq!(index("note-261008-1328_New-Note.md", "# Groceries\n\nmilk\n"), pair("Groceries", "milk"));
        assert_eq!(index("Pages/Recipes/Pasta.md", "# Lasagne\n").0, "Lasagne");
        assert_eq!(index("Pages/Recipes/Pasta.md", "boil water\n"), pair("Pasta", "boil water"));
        // A stamped name's title part, dashes read as spaces.
        assert_eq!(index("Tags/note-261008-1328_Einkauf-Migros.md", "milk\n"), pair("Einkauf Migros", "milk"));
        // Old quick notes keep showing their first line.
        assert_eq!(index("note-261008-1328.md", "Remember\nthis\n"), pair("Remember", "this"));
        // Nothing to go by: the moment it was made.
        assert_eq!(index("note-261008-1328.md", ""), pair("Thu 08.10.26, 13:28", ""));
        assert_eq!(index("_archive/note-261008-1328 2.md", "\n").0, "Thu 08.10.26, 13:28");
    }

    #[test]
    fn stamped_names_keep_the_stamp_and_follow_the_h1_anywhere() {
        let n = |p: &str, t: &str| name_for_title(p, t, false);
        assert_eq!(n("note-261008-1328_New-Note.md", "# Groceries\n").as_deref(), Some("note-261008-1328_Groceries"));
        assert_eq!(n("note-261008-1328.md", "# Groceries\n").as_deref(), Some("note-261008-1328_Groceries"));
        assert_eq!(n("Tags/Work/note-261008-1328.md", "# Groceries\n").as_deref(), Some("note-261008-1328_Groceries"));
        assert_eq!(n("_archive/note-261008-1328_X.md", "# Groceries\n").as_deref(), Some("note-261008-1328_Groceries"));
        assert_eq!(n("note-261008-1328_Old.md", "# ?\n").as_deref(), Some("note-261008-1328"));
        assert!(is_quick_note_name("note-261008-1328_Groceries 2.md"));
    }

    #[test]
    fn names_that_already_fit_or_must_stay_are_kept() {
        let n = |p: &str, t: &str| name_for_title(p, t, false);
        assert_eq!(n("note-261008-1328_Groceries.md", "# Groceries\n"), None);
        assert_eq!(
            n("note-261008-1328_Groceries 2.md", "# Groceries\n"),
            None,
            "a uniqueness suffix is no reason to rename"
        );
        assert_eq!(n("note-261008-1328_Groceries.md", "Groceries\n"), None, "no H1, no rename");
        assert_eq!(n("note-261008-1328_A (conflict 2026-10-08 13-30).md", "# B\n"), None);
        assert_eq!(n("Ideas.md", "# Plans\n"), None, "only stamped names follow the H1 outside Pages");
        assert_eq!(n("Tags/Work/Meeting.md", "# Standup\n"), None);
        assert_eq!(n("Pages/My Recipe.md", "# My Recipe\n"), None, "spaces count as dashes");
        assert_eq!(n("Pages/Recipes/Lasagne 2.md", "# Lasagne\n"), None);
        assert!(!is_quick_note_name("Pages/Recipes/Lasagne.md"));
    }

    #[test]
    fn standalone_pages_are_named_by_the_h1_alone() {
        let n = |p: &str, t: &str| name_for_title(p, t, false);
        assert_eq!(n("Pages/Books.md", "# Reading list\n").as_deref(), Some("Reading-list"));
        assert_eq!(n("Pages/note-261008-1328.md", "# Ideas\n").as_deref(), Some("note-261008-1328_Ideas"));
        assert_eq!(n("Pages/Books.md", "# ?\n"), None, "an empty slug keeps the name");
    }

    #[test]
    fn notes_inside_page_folders_keep_their_name_at_any_depth() {
        let n = |p: &str, t: &str| name_for_title(p, t, false);
        assert_eq!(n("Pages/Recipes/Lasagne.md", "# Lasagne al forno\n"), None);
        assert_eq!(n("Pages/Recipes/Asian/Curry.md", "# Green curry\n"), None);
        assert_eq!(n("Pages/Job search/note-261008-1328.md", "# Call Ting\n"), None, "not even a stamped name");
        assert_eq!(n("Pages/Recipes/New-Note.md", "# Lasagne\n"), None);
    }

    #[test]
    fn a_note_just_created_in_a_page_folder_is_named_after_its_h1_once() {
        assert_eq!(name_for_title("Pages/Recipes/New-Note.md", "# Lasagne\n", true).as_deref(), Some("Lasagne"));
        assert_eq!(name_for_title("Pages/Recipes/Asian/New-Note.md", "# Curry\n", true).as_deref(), Some("Curry"));
        assert_eq!(name_for_title("Pages/Recipes/New-Note.md", "# New Note\n", true), None);
    }

    #[test]
    fn preview_strips_markup_bullets_and_task_markers() {
        assert_eq!(
            preview("## Feature requests\n\n- [ ] Latex Rendering, like Typora\n"),
            "Latex Rendering, like Typora"
        );
        assert_eq!(preview("# eInk Tablet\n\nBoox Note mini C?\n"), "Boox Note mini C?");
        assert_eq!(preview("- [a link](http://x) here\n"), "a link here");
        assert_eq!(preview("> quoted\n"), "quoted");
        assert_eq!(
            preview("# Title\n\n> [!TIP]\n> Start small.\n"),
            "Start small.",
            "an alert's marker line is skipped"
        );
    }

    #[test]
    fn file_names_are_sanitized() {
        assert_eq!(sanitize_file_name("a/b: c?"), "a b  c");
        assert_eq!(sanitize_file_name("..."), "Untitled");
        assert_eq!(sanitize_file_name("Grüezi."), "Grüezi");
    }
}
