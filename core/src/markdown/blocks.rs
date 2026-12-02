//! Splits a note into whole-line blocks, and joins them back. A port of the Android app's
//! `BlockParser`: the editor shows each block rendered and edits one at a time as raw Markdown, so
//! every line of the note must belong to exactly one block and joining them must give back the
//! note exactly.

use pulldown_cmark::{Event, Options, Parser, Tag};
use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlockKind {
    Paragraph,
    Heading,
    List,
    Code,
    Quote,
    Table,
    Hr,
    Html,
    FrontMatter,
    Image,
    Math,
    Alert,
    /// A visible blank line: one that is not the [`Block::separator`] right after a block. Blank
    /// lines before the first block are all visible.
    Empty,
}

/// A top-level unit of a note: a run of whole lines that the Markdown parser reads as one block,
/// or ([`BlockKind::Empty`]) one blank line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub kind: BlockKind,
    /// The block's lines, verbatim, joined by `\n`. For [`BlockKind::Empty`] the blank line itself.
    pub source: String,
    /// Heading level for [`BlockKind::Heading`], else 0.
    pub level: u8,
    /// The blank line right after a block that separates it from what follows, or `None` when the
    /// next line follows directly (a heading right above its text). It belongs to the block, so it
    /// is not shown as an empty line of its own.
    pub separator: Option<String>,
    /// Which block of the open note this is, so the editor can keep its widget while other blocks
    /// change (see `editor::Document`). 0 (none) from the parser.
    pub id: u64,
}

impl Block {
    pub fn new(kind: BlockKind, source: impl Into<String>) -> Self {
        Block { kind, source: source.into(), level: 0, separator: None, id: 0 }
    }

    /// The same block, whatever its id.
    pub fn same_as(&self, other: &Block) -> bool {
        self.kind == other.kind
            && self.source == other.source
            && self.level == other.level
            && self.separator == other.separator
    }

    /// How many lines of the note the block takes up, its separator included.
    pub fn line_count(&self) -> usize {
        self.source.matches('\n').count() + 1 + usize::from(self.separator.is_some())
    }
}

/// The parser options used everywhere: GitHub-flavoured Markdown plus `$` math and wiki links.
pub fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_MATH
        | Options::ENABLE_GFM
        | Options::ENABLE_WIKILINKS
}

/// The blocks of `doc`. A block always consists of whole lines (indentation and trailing spaces
/// included); one blank line after a block is its separator, and every further blank line is an
/// [`BlockKind::Empty`] block. `join(&parse(doc), doc.ends_with('\n')) == doc` for every text.
pub fn parse(doc: &str) -> Vec<Block> {
    let lines = lines(doc);
    let ranges = line_ranges(doc, &lines);
    let mut out = Vec::new();
    let (mut i, mut r) = (0usize, 0usize);
    while i < lines.len() {
        let range = ranges.get(r);
        match range {
            Some(range) if range.first <= i => {
                let mut next = range.last + 1;
                let separator = lines
                    .get(next)
                    .filter(|l| l.trim().is_empty() && ranges.get(r + 1).map(|n| n.first) != Some(next))
                    .map(|l| l.to_string());
                if separator.is_some() {
                    next += 1;
                }
                out.push(Block {
                    kind: range.kind,
                    source: lines[range.first..=range.last].join("\n"),
                    level: range.level,
                    separator,
                    id: 0,
                });
                i = next;
                r += 1;
            }
            _ => {
                out.push(Block::new(BlockKind::Empty, lines[i]));
                i += 1;
            }
        }
    }
    out
}

/// The note text of `blocks`, the inverse of [`parse`]. `final_newline`: whether the last line ends with a newline.
pub fn join(blocks: &[Block], final_newline: bool) -> String {
    if blocks.is_empty() {
        return String::new();
    }
    let mut parts: Vec<&str> = Vec::new();
    for b in blocks {
        parts.push(&b.source);
        if let Some(s) = &b.separator {
            parts.push(s);
        }
    }
    let mut s = parts.join("\n");
    if final_newline {
        s.push('\n');
    }
    s
}

/// The lines of `doc`, without their newlines; a final newline does not start another line.
pub fn lines(doc: &str) -> Vec<&str> {
    if doc.is_empty() {
        return Vec::new();
    }
    doc.strip_suffix('\n').unwrap_or(doc).split('\n').collect()
}

struct LineRange {
    first: usize,
    last: usize,
    kind: BlockKind,
    level: u8,
}

/// The lines `[first, last]` each block of `doc` covers. Top-level Markdown blocks never share a
/// line; should two ranges overlap anyway they are merged, and a non-blank line no block claims
/// becomes a paragraph, so no text can end up hidden in an "empty" line.
fn line_ranges(doc: &str, lines: &[&str]) -> Vec<LineRange> {
    if lines.is_empty() {
        return Vec::new();
    }
    let mut line_starts = vec![0usize; lines.len()];
    for k in 1..lines.len() {
        line_starts[k] = line_starts[k - 1] + lines[k - 1].len() + 1;
    }
    let line_of = |offset: usize| match line_starts.binary_search(&offset) {
        Ok(i) => i,
        Err(i) => i - 1,
    };

    let mut claimed: Vec<LineRange> = Vec::new();
    for raw in raw_blocks(doc) {
        let first = line_of(raw.start);
        let last = line_of(raw.start.max(raw.end.saturating_sub(1))).max(first);
        match claimed.last_mut() {
            Some(prev) if first <= prev.last => prev.last = prev.last.max(last),
            _ => claimed.push(LineRange { first, last, kind: raw.kind, level: raw.level }),
        }
    }

    let mut out = Vec::new();
    let mut i = 0;
    let unclaimed_up_to = |end: usize, i: &mut usize, out: &mut Vec<LineRange>| {
        while *i < end {
            if lines[*i].trim().is_empty() {
                *i += 1;
                continue;
            }
            let start = *i;
            while *i + 1 < end && !lines[*i + 1].trim().is_empty() {
                *i += 1;
            }
            out.push(LineRange { first: start, last: *i, kind: BlockKind::Paragraph, level: 0 });
            *i += 1;
        }
    };
    for range in claimed {
        unclaimed_up_to(range.first, &mut i, &mut out);
        i = range.last + 1;
        out.push(range);
    }
    unclaimed_up_to(lines.len(), &mut i, &mut out);
    out
}

struct Raw {
    kind: BlockKind,
    start: usize,
    end: usize,
    level: u8,
}

/// Front matter and the Markdown blocks in document order, as byte ranges.
fn raw_blocks(doc: &str) -> Vec<Raw> {
    let mut out = Vec::new();
    let mut content_start = 0;
    if let Some(end) = front_matter_end(doc) {
        out.push(Raw { kind: BlockKind::FrontMatter, start: 0, end, level: 0 });
        content_start = end;
    }
    // Display math (`$$` on a line of its own up to the next line ending in `$$`, blank lines
    // allowed inside) is cut out first: the Markdown parser would split it into paragraphs.
    let mut segment_start = content_start;
    for (start, end) in math_blocks(doc, content_start) {
        parse_segment(doc, segment_start, start, &mut out);
        out.push(Raw { kind: BlockKind::Math, start, end, level: 0 });
        segment_start = end;
    }
    parse_segment(doc, segment_start, doc.len(), &mut out);
    out
}

fn parse_segment(doc: &str, from: usize, to: usize, out: &mut Vec<Raw>) {
    if from >= to {
        return;
    }
    let text = &doc[from..to];
    let mut depth = 0usize;
    // The top-level block being read: its kind, level, range and (for paragraphs) whether it held
    // anything besides a single image.
    let mut current: Option<(BlockKind, u8, std::ops::Range<usize>)> = None;
    let mut images = 0usize;
    let mut other_inline = false;
    let mut push = |kind: BlockKind, level: u8, range: std::ops::Range<usize>| {
        let mut end = range.end;
        while end > range.start && text.as_bytes()[end - 1].is_ascii_whitespace() {
            end -= 1;
        }
        if end > range.start {
            out.push(Raw { kind, start: from + range.start, end: from + end, level });
        }
    };
    for (event, range) in Parser::new_ext(text, options()).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    let (kind, level) = match &tag {
                        Tag::Heading { level, .. } => (BlockKind::Heading, *level as u8),
                        Tag::List(_) => (BlockKind::List, 0),
                        Tag::CodeBlock(_) => (BlockKind::Code, 0),
                        Tag::BlockQuote(Some(_)) => (BlockKind::Alert, 0),
                        Tag::BlockQuote(None) => (BlockKind::Quote, 0),
                        Tag::HtmlBlock => (BlockKind::Html, 0),
                        Tag::Table(_) => (BlockKind::Table, 0),
                        _ => (BlockKind::Paragraph, 0),
                    };
                    current = Some((kind, level, range));
                    images = 0;
                    other_inline = false;
                } else if depth == 1 && matches!(tag, Tag::Image { .. }) {
                    images += 1;
                } else if depth == 1 {
                    other_inline = true;
                }
                depth += 1;
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                if depth == 0
                    && let Some((mut kind, level, range)) = current.take()
                {
                    if kind == BlockKind::Paragraph && images == 1 && !other_inline {
                        kind = BlockKind::Image;
                    }
                    push(kind, level, range);
                }
            }
            Event::Rule if depth == 0 => push(BlockKind::Hr, 0, range),
            Event::Html(_) | Event::DisplayMath(_) if depth == 0 => push(BlockKind::Paragraph, 0, range),
            Event::Text(t) if depth == 1 => {
                if !t.trim().is_empty() {
                    other_inline = true;
                }
            }
            Event::SoftBreak | Event::HardBreak => {}
            _ if depth == 1 => other_inline = true,
            _ => {}
        }
    }
}

static FENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(`{3,}|~{3,})").unwrap());

/// `[start, end)` byte ranges of `$$` display-math blocks starting at a line of their own, end
/// excluding the newline. Inside a fenced code block, `$$` is just text.
pub fn math_blocks(doc: &str, from: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = from;
    let mut fence: Option<String> = None;
    while i < doc.len() {
        let line_end = doc[i..].find('\n').map_or(doc.len(), |e| i + e);
        let trimmed = doc[i..line_end].trim();
        let fence_here = FENCE.find(trimmed).map(|m| m.as_str().to_string());
        if let Some(open) = &fence {
            if let Some(f) = &fence_here
                && f.as_bytes()[0] == open.as_bytes()[0]
                && f.len() >= open.len()
            {
                fence = None;
            }
        } else if fence_here.is_some() {
            fence = fence_here;
        } else if trimmed.starts_with("$$") {
            if trimmed.len() >= 4 && trimmed.ends_with("$$") {
                out.push((i, line_end));
            } else if let Some(close) = closing_math_line(doc, line_end + 1) {
                out.push((i, close));
                i = close + 1;
                continue;
            }
        }
        i = line_end + 1;
    }
    out
}

/// End offset of the first line at or after `from` whose text ends with `$$`.
fn closing_math_line(doc: &str, from: usize) -> Option<usize> {
    let mut i = from;
    while i < doc.len() {
        let line_end = doc[i..].find('\n').map_or(doc.len(), |e| i + e);
        if doc[i..line_end].trim_end().ends_with("$$") {
            return Some(line_end);
        }
        i = line_end + 1;
    }
    None
}

/// The fence that would close a ```` ``` ```` / `~~~` code block left open at the end of `text`, or
/// `None` when every fence is closed. An unclosed fence swallows everything below it, so the editor
/// closes one before writing it back.
pub fn unclosed_fence(text: &str) -> Option<String> {
    let mut open: Option<String> = None;
    for line in text.split('\n') {
        let t = line.trim();
        let Some(f) = FENCE.find(t).map(|m| m.as_str()) else { continue };
        match &open {
            None => {
                // A backtick fence's info string cannot contain backticks: "```x```" is inline code.
                if f.starts_with('`') && t[f.len()..].contains('`') {
                    continue;
                }
                open = Some(f.to_string());
            }
            Some(o) => {
                let c = o.chars().next().unwrap();
                if f.starts_with(c) && f.len() >= o.len() && t.chars().all(|x| x == c) {
                    open = None;
                }
            }
        }
    }
    open
}

/// Whether `source` is a fenced code block with its closing fence on the last line.
pub fn is_closed_fence(source: &str) -> bool {
    FENCE.is_match(source.trim_start()) && source.trim_end().contains('\n') && unclosed_fence(source).is_none()
}

/// End offset (past the closing line's newline) of a YAML front matter block, if the doc starts with one.
pub fn front_matter_end(doc: &str) -> Option<usize> {
    if !doc.starts_with("---\n") && !doc.starts_with("---\r\n") {
        return None;
    }
    let mut i = doc.find('\n')? + 1;
    while i < doc.len() {
        let line_end = doc[i..].find('\n').map_or(doc.len(), |e| i + e);
        let line = doc[i..line_end].trim_end_matches('\r');
        if line == "---" || line == "..." {
            return Some((line_end + 1).min(doc.len()));
        }
        i = line_end + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::BlockKind::*;
    use super::*;

    fn kinds(doc: &str) -> Vec<BlockKind> {
        parse(doc).iter().map(|b| b.kind).collect()
    }

    #[test]
    fn blocks_cover_the_document_line_for_line() {
        let doc = "# Title\n\nSome *text* here.\n\n- a\n- b\n\n```kt\nval x = 1\n```\n\n![img](a.png)\n";
        let blocks = parse(doc);
        assert_eq!(kinds(doc), vec![Heading, Paragraph, List, Code, Image]);
        assert_eq!(join(&blocks, true), doc);
        // One blank line between blocks is the separator of the block above, not an empty line.
        let seps: Vec<_> = blocks.iter().map(|b| b.separator.clone()).collect();
        assert_eq!(seps, vec![Some("".into()), Some("".into()), Some("".into()), Some("".into()), None]);
        assert_eq!(blocks[0].level, 1);
        assert_eq!(blocks[2].source, "- a\n- b");
        assert_eq!(blocks[3].source, "```kt\nval x = 1\n```");
    }

    #[test]
    fn front_matter_is_one_block() {
        let blocks = parse("---\ntitle: x\ntags: [a]\n---\nBody\n");
        assert_eq!(blocks[0].kind, FrontMatter);
        assert_eq!(blocks[0].source, "---\ntitle: x\ntags: [a]\n---");
        assert_eq!(blocks[1].kind, Paragraph);
        assert_eq!(blocks[1].source, "Body");
    }

    #[test]
    fn unclosed_fences_are_found() {
        assert_eq!(unclosed_fence("```").as_deref(), Some("```"));
        assert_eq!(unclosed_fence("text\n~~~~ js\ncode").as_deref(), Some("~~~~"));
        assert_eq!(unclosed_fence("```kt\ncode\n```"), None);
        assert_eq!(unclosed_fence("````\n```\n").as_deref(), Some("````"));
        assert_eq!(unclosed_fence("inline ```x``` code"), None);
        assert_eq!(unclosed_fence("```x```"), None);
        assert!(is_closed_fence("```\ncode\n```"));
        assert!(!is_closed_fence("```\ncode"));
        assert!(!is_closed_fence("```"));
    }

    #[test]
    fn extra_blank_lines_become_editable_empty_blocks() {
        let blocks = parse("One\n\n\n\nTwo\n");
        assert_eq!(blocks.iter().map(|b| b.kind).collect::<Vec<_>>(), vec![Paragraph, Empty, Empty, Paragraph]);
        assert_eq!(blocks[0].separator.as_deref(), Some(""));
        assert_eq!(kinds("One\n\nTwo\n"), vec![Paragraph, Paragraph]);
        assert_eq!(kinds("\nOne\n"), vec![Empty, Paragraph]);
    }

    #[test]
    fn display_math_on_its_own_lines_is_one_block() {
        let doc = "Intro\n\n$$\n\n\\frac{d}{dt} H = -ih\n\n$$\n\nAfter\n\n```\n$$\nnot math\n$$\n```\n";
        let blocks = parse(doc);
        assert_eq!(kinds(doc), vec![Paragraph, Math, Paragraph, Code]);
        assert_eq!(blocks[1].source, "$$\n\n\\frac{d}{dt} H = -ih\n\n$$");
        assert_eq!(blocks[2].source, "After");
        // An unclosed $$ stays ordinary text.
        assert!(!kinds("$$\nx\n\ntext\n").contains(&Math));
    }

    #[test]
    fn blocks_are_whole_lines_kept_verbatim() {
        let doc = "# Title\nText right below  \n  indented\n\t\n\n> quote\n";
        let blocks = parse(doc);
        assert_eq!(kinds(doc), vec![Heading, Paragraph, Empty, Quote]);
        assert_eq!(blocks[0].separator, None, "the heading's text follows directly");
        assert_eq!(blocks[1].source, "Text right below  \n  indented");
        assert_eq!(blocks[1].separator.as_deref(), Some("\t"), "a whitespace-only line is kept as it is");
        assert_eq!(join(&blocks, true), doc);
    }

    #[test]
    fn join_gives_back_any_text() {
        for doc in [
            "",
            "\n",
            "\n\n",
            "One",
            "One\n",
            "One\n\n\n",
            "  \nOne\n   \n",
            "A\r\n\r\nB\r\n",
            "---\nk: v\n---\nBody",
            "```\nopen fence\n\n\nrest",
            "- a\n\n\n- b\n",
            "$$\nx\n$$\n$$\ny\n$$",
            "<!--\ncomment\n\n-->\nafter\n",
            "| a |\n|---|\n| 1 |\ntext\n",
            "[ref]: http://x\n\ntext[^1]\n\n[^1]: note\n",
            "> [!NOTE]\n> hi\n",
            "Ünïcödé 🐦\n\n- [ ] täsk\n",
        ] {
            let blocks = parse(doc);
            assert_eq!(join(&blocks, doc.is_empty() || doc.ends_with('\n')), doc, "{doc:?}");
            // Only blank lines are ever empty blocks: no text can hide in one.
            assert!(blocks.iter().filter(|b| b.kind == Empty).all(|b| b.source.trim().is_empty()), "{doc:?}");
        }
    }

    #[test]
    fn more_kinds() {
        assert_eq!(kinds("> [!NOTE]\n> hi\n"), vec![Alert]);
        assert_eq!(kinds("| a |\n|---|\n| 1 |\n"), vec![Table]);
        assert_eq!(kinds("---\n"), vec![Hr]);
        assert_eq!(kinds("text\n\n***\n"), vec![Paragraph, Hr]);
        assert_eq!(kinds("![a](b.png) and text\n"), vec![Paragraph]);
        assert_eq!(kinds("<div>\nx\n</div>\n"), vec![Html]);
    }
}
