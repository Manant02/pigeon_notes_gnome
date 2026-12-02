//! The table of contents of a note: its headings, as plain text without the Markdown around them.

use super::blocks::{Block, BlockKind};
use regex::Regex;
use std::sync::LazyLock;

/// One heading of a note. `index` is the heading's position in the block list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TocEntry {
    pub index: usize,
    pub level: u8,
    pub text: String,
}

pub fn of(blocks: &[Block]) -> Vec<TocEntry> {
    blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| b.kind == BlockKind::Heading)
        .map(|(i, b)| TocEntry { index: i, level: b.level.max(1), text: heading_text(&b.source) })
        .collect()
}

static ATX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#{1,6}(\s+|$)").unwrap());
static ATX_CLOSE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+#+\s*$|^#+\s*$").unwrap());
static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"!?\[([^\]]*)\]\([^)]*\)").unwrap());
static WIKI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[([^\]|]*\|)?([^\]]*)\]\]").unwrap());
static PAIRED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\*\*|__|~~|==|`)").unwrap());

/// `## Title ##` → `Title`; a setext heading (text over `===` or `---`) → its text lines.
pub fn heading_text(source: &str) -> String {
    let lines: Vec<&str> = source.split('\n').collect();
    let raw = if ATX.is_match(lines[0]) {
        let t = ATX.replace(lines[0].trim(), "");
        ATX_CLOSE.replace(&t, "").to_string()
    } else {
        lines[..lines.len().saturating_sub(1)].iter().map(|l| l.trim()).collect::<Vec<_>>().join(" ")
    };
    let s = LINK.replace_all(&raw, "$1");
    let s = WIKI.replace_all(&s, "$2");
    let s = PAIRED.replace_all(&s, "");
    strip_single_emphasis(&s).trim().to_string()
}

/// Drops single `*` / `_` that open or close emphasis, keeping those inside words (`snake_case`).
fn strip_single_emphasis(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric() || *c == '_' || *c == '*');
    let space = |c: Option<&char>| c.is_none_or(|c| c.is_whitespace());
    let mut out = String::with_capacity(s.len());
    for (i, &c) in chars.iter().enumerate() {
        if c == '*' || c == '_' {
            let prev = if i > 0 { chars.get(i - 1) } else { None };
            let next = chars.get(i + 1);
            let opens = !word(prev) && !space(next);
            let closes = !space(prev) && !word(next);
            if opens || closes {
                continue;
            }
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::blocks::parse;

    #[test]
    fn lists_the_headings_with_their_level_and_block_index() {
        let doc = "# Title\n\nIntro\n\n## First *part*\n\n- a\n\n### Deep ###\n\nSetext\n======\n\nOther\n---\n";
        let toc = of(&parse(doc));
        assert_eq!(
            toc.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(),
            vec!["Title", "First part", "Deep", "Setext", "Other"]
        );
        assert_eq!(toc.iter().map(|e| e.level).collect::<Vec<_>>(), vec![1, 2, 3, 1, 2]);
        assert_eq!(toc.iter().map(|e| e.index).collect::<Vec<_>>(), vec![0, 2, 4, 5, 6]);
    }

    #[test]
    fn heading_text_drops_inline_markup() {
        assert_eq!(heading_text("## A [link](http://x) and `code`"), "A link and code");
        assert_eq!(heading_text("# snake_case stays"), "snake_case stays");
        assert_eq!(heading_text("# **Bold**"), "Bold");
        assert_eq!(heading_text("#"), "");
    }

    #[test]
    fn no_headings_no_entries() {
        assert!(of(&parse("Just text\n\n- and a list\n")).is_empty());
    }
}
