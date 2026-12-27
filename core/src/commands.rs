//! Formatting commands of the live editor (bold, headings, lists, …): like the rules in
//! [`crate::live`], functions from the text and the selection to an [`Edit`].

use crate::live::{Edit, Piece, piece_at, pieces};
use crate::markdown::BlockKind;
use crate::markdown::render::Marker;
use crate::markdown::shape::{Line, Role, Shape, Style, shape};

/// Everywhere `query` is in `text`, whatever its case unless `exact`.
pub fn find_all(text: &str, query: &str, exact: bool) -> Vec<(usize, usize)> {
    if query.is_empty() {
        return Vec::new();
    }
    let pattern = regex::RegexBuilder::new(&regex::escape(query)).case_insensitive(!exact).build();
    pattern.map(|p| p.find_iter(text).map(|m| (m.start(), m.end())).collect()).unwrap_or_default()
}

/// A style put around words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inline {
    Bold,
    Italic,
    Strike,
    Underline,
    Code,
    Highlight,
    Math,
}

impl Inline {
    fn marks(self) -> (&'static str, &'static str) {
        match self {
            Inline::Bold => ("**", "**"),
            Inline::Italic => ("*", "*"),
            Inline::Strike => ("~~", "~~"),
            Inline::Underline => ("<u>", "</u>"),
            Inline::Code => ("`", "`"),
            Inline::Highlight => ("==", "=="),
            Inline::Math => ("$", "$"),
        }
    }

    fn style(self) -> Style {
        match self {
            Inline::Bold => Style::Bold,
            Inline::Italic => Style::Italic,
            Inline::Strike => Style::Strike,
            Inline::Underline => Style::Underline,
            Inline::Code => Style::Code,
            Inline::Highlight => Style::Highlight,
            Inline::Math => Style::Math,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKind {
    Bullet,
    Number,
    Task,
}

/// A part of the selection on one line, in offsets of the text.
struct Segment {
    start: usize,
    end: usize,
}

/// The selected text, line by line, without line syntax and the spaces at its ends. Code is left out.
fn segments(text: &str, ps: &[Piece], selection: (usize, usize)) -> Vec<Segment> {
    let mut out = Vec::new();
    for p in ps.iter().filter(|p| p.start < selection.1 && p.end() > selection.0) {
        for l in shape(&p.block).lines.iter().filter(|l| l.role == Role::Text) {
            let (mut s, mut e) = ((p.start + l.content).max(selection.0), (p.start + l.end).min(selection.1));
            if s >= e {
                continue;
            }
            let t = &text[s..e];
            s += t.len() - t.trim_start().len();
            e = s + text[s..e].trim_end().len();
            if s < e {
                out.push(Segment { start: s, end: e });
            }
        }
    }
    out
}

/// The word at `at`, if there is one.
fn word_at(text: &str, at: usize) -> Option<(usize, usize)> {
    let word = |c: &char| c.is_alphanumeric();
    let start = at - text[..at].chars().rev().take_while(word).map(char::len_utf8).sum::<usize>();
    let end = at + text[at..].chars().take_while(word).map(char::len_utf8).sum::<usize>();
    (start < end).then_some((start, end))
}

/// The syntax around the styled run that holds `start..end`: the ranges before and after its text.
type Marks = ((usize, usize), (usize, usize));

fn marks_around(ps: &[Piece], style: Style, start: usize, end: usize) -> Option<Marks> {
    let p = &ps[piece_at(ps, start)?];
    let s = shape(&p.block);
    if style == Style::Math {
        let f = s.formulas.iter().find(|f| !f.display && p.start + f.start <= start && end <= p.start + f.end)?;
        let n = p.block.source[f.start..].chars().take_while(|c| *c == '$').count();
        let (a, b) = (p.start + f.start, p.start + f.end);
        return Some(((a, a + n), (b - n, b)));
    }
    let run = s
        .styles
        .iter()
        .find(|r| r.style == style && p.start + r.start <= start && end <= p.start + r.end)
        // The cursor right outside the marks counts as outside.
        .filter(|r| p.start + r.start <= start)?;
    let open = s.hidden.iter().find(|h| h.end == run.start && h.owner.is_some())?;
    let close = s.hidden.iter().find(|h| h.start == run.end && h.owner == open.owner)?;
    Some(((p.start + open.start, p.start + open.end), (p.start + close.start, p.start + close.end)))
}

/// Puts `inline` on the selection (or the word at the cursor), or takes it off when it is there.
pub fn toggle_inline(text: &str, selection: (usize, usize), inline: Inline) -> Edit {
    let ps = pieces(text, Some(selection.0));
    let (open, close) = inline.marks();
    let cursor = selection.0 == selection.1;
    let range = if cursor { word_at(text, selection.0).unwrap_or(selection) } else { selection };
    if range.0 == range.1 {
        if let Some((o, c)) = marks_around(&ps, inline.style(), range.0, range.1) {
            let new = format!("{}{}{}", &text[..o.0], &text[o.1..c.0], &text[c.1..]);
            let at = selection.0 - (o.1 - o.0);
            return Edit::between(text, &new, (at, at));
        }
        // Empty marks right around the cursor (just put there) are taken away again.
        if text[..range.0].ends_with(open) && text[range.0..].starts_with(close) {
            return Edit::replace(range.0 - open.len(), range.0 + close.len(), "", range.0 - open.len());
        }
        return Edit::replace(range.0, range.0, format!("{open}{close}"), range.0 + open.len());
    }
    let parts = segments(text, &ps, range);
    if parts.is_empty() {
        return Edit { start: selection.0, end: selection.0, text: String::new(), selection };
    }
    let around: Vec<Option<Marks>> = parts.iter().map(|s| marks_around(&ps, inline.style(), s.start, s.end)).collect();
    let mut changes: Vec<(usize, usize, &str)> = Vec::new();
    if around.iter().all(Option::is_some) {
        for (o, c) in around.into_iter().flatten() {
            changes.push((o.0, o.1, ""));
            changes.push((c.0, c.1, ""));
        }
        changes.dedup();
    } else {
        for (s, _) in parts.iter().zip(&around).filter(|(_, a)| a.is_none()) {
            changes.push((s.start, s.start, open));
            changes.push((s.end, s.end, close));
        }
    }
    rewrite(text, &changes, selection)
}

/// Applies replacements that don't overlap, in order, and moves the selection along. Text added
/// right at the selection's start goes before it, right at its end (or a new line) after it.
fn rewrite(text: &str, changes: &[(usize, usize, &str)], selection: (usize, usize)) -> Edit {
    let mut new = String::with_capacity(text.len() + 16);
    let mut last = 0;
    for &(s, e, t) in changes {
        new.push_str(&text[last..s]);
        new.push_str(t);
        last = e;
    }
    new.push_str(&text[last..]);
    let shift = |p: usize, at_end: bool| {
        let mut q = p as isize;
        for &(s, e, t) in changes {
            if e < p || (e == p && (s < e || !(at_end || t.starts_with('\n')))) {
                q += t.len() as isize - (e - s) as isize;
            } else if s < p {
                q -= (p - s) as isize;
            }
        }
        q.max(0) as usize
    };
    let (a, b) = (shift(selection.0, false), shift(selection.1, selection.0 != selection.1));
    Edit::between(text, &new, (a.min(b), b.max(a)))
}

/// Takes the syntax of all inline styles in the selection away.
pub fn clear_format(text: &str, selection: (usize, usize)) -> Edit {
    let range = if selection.0 == selection.1 { word_at(text, selection.0).unwrap_or(selection) } else { selection };
    let ps = pieces(text, None);
    let mut changes: Vec<(usize, usize, &str)> = Vec::new();
    for p in &ps {
        for h in &shape(&p.block).hidden {
            let Some(owner) = h.owner else { continue };
            let touched = p.start + owner.0 < range.1.max(range.0 + 1) && p.start + owner.1 > range.0;
            if touched && !matches!(p.block.kind, BlockKind::Alert) {
                changes.push((p.start + h.start, p.start + h.end, ""));
            }
        }
    }
    changes.sort();
    changes.dedup();
    rewrite(text, &changes, selection)
}

/// Turns the selection (or the word at the cursor) into a link to `url`, the cursor where the
/// address goes when there is none yet.
pub fn link(text: &str, selection: (usize, usize), url: &str) -> Edit {
    let (a, b) = if selection.0 == selection.1 { word_at(text, selection.0).unwrap_or(selection) } else { selection };
    let label = &text[a..b];
    let new = format!("[{label}]({url})");
    let cursor = if label.is_empty() {
        a + 1
    } else if url.is_empty() {
        a + label.len() + 3
    } else {
        a + new.len()
    };
    Edit::replace(a, b, new, cursor)
}

/// The lines of text the selection touches, with their block and shape.
fn selected_lines(ps: &[Piece], selection: (usize, usize)) -> Vec<(&Piece, Shape, Vec<Line>)> {
    ps.iter()
        .filter(|p| p.start <= selection.1 && p.end() >= selection.0)
        .map(|p| {
            let s = shape(&p.block);
            let lines = s
                .lines
                .iter()
                .filter(|l| p.start + l.start <= selection.1 && p.start + l.end >= selection.0)
                .cloned()
                .collect();
            (p, s, lines)
        })
        .collect()
}

/// Makes the selected paragraphs headings of `level`, or plain paragraphs with 0.
pub fn set_heading(text: &str, selection: (usize, usize), level: u8) -> Edit {
    let ps = pieces(text, Some(selection.0));
    let mark = if level == 0 { String::new() } else { format!("{} ", "#".repeat(level.min(6) as usize)) };
    let mut changes: Vec<(usize, usize, &str)> = Vec::new();
    for (p, s, lines) in selected_lines(&ps, selection) {
        match p.block.kind {
            BlockKind::Heading => {
                let first = &s.lines[0];
                changes.push((p.start, p.start + first.content, &mark));
                // The underline of the other kind of heading.
                if s.lines.len() > 1 && first.content == first.start {
                    changes.push((p.start + s.lines[s.lines.len() - 2].end, p.end(), ""));
                }
            }
            BlockKind::Paragraph | BlockKind::Image | BlockKind::Empty => {
                changes.extend(lines.iter().map(|l| (p.start + l.start, p.start + l.start, mark.as_str())));
            }
            _ => {}
        }
    }
    rewrite(text, &changes, selection)
}

/// The heading level at `at`; 0 for anything else.
pub fn heading_at(text: &str, at: usize) -> u8 {
    let ps = pieces(text, Some(at));
    piece_at(&ps, at).map_or(0, |i| if ps[i].block.kind == BlockKind::Heading { ps[i].block.level } else { 0 })
}

/// One level up (`delta` −1, a bigger heading) or down; a paragraph becomes the smallest heading.
pub fn shift_heading(text: &str, selection: (usize, usize), delta: i8) -> Edit {
    let level = match (heading_at(text, selection.0), delta < 0) {
        (0, true) => 6,
        (0, false) => 0,
        (1, true) => 1,
        (n, true) => n - 1,
        (6, false) => 0,
        (n, false) => n + 1,
    };
    set_heading(text, selection, level)
}

/// Makes the selected paragraphs items of a list, or paragraphs again when they already are.
pub fn toggle_list(text: &str, selection: (usize, usize), kind: ListKind) -> Edit {
    let ps = pieces(text, Some(selection.0));
    let touched = selected_lines(&ps, selection);
    let is_kind = |l: &Line| match l.mark.map(|m| m.marker) {
        Some(Marker::Bullet) => kind == ListKind::Bullet,
        Some(Marker::Number(_)) => kind == ListKind::Number,
        Some(Marker::Task(_)) => kind == ListKind::Task,
        None => false,
    };
    let usable = |p: &Piece, l: &&Line| {
        use BlockKind::*;
        l.role == Role::Text && matches!(p.block.kind, Paragraph | Heading | List | Quote | Alert | Empty | Image)
    };
    let all = |f: &dyn Fn(&Line) -> bool| {
        let mut lines = touched.iter().flat_map(|(p, _, ls)| ls.iter().filter(|l| usable(p, l))).peekable();
        lines.peek().is_some() && lines.all(f)
    };
    let off = all(&|l| is_kind(l));
    let several = touched.iter().map(|(_, _, ls)| ls.len()).sum::<usize>() > 1;
    let mut owned: Vec<(usize, usize, String)> = Vec::new();
    let mut number = 1;
    for (p, s, lines) in &touched {
        for l in lines.iter().filter(|l| usable(p, l)) {
            if several && l.content == l.end && l.mark.is_none() {
                continue; // an empty line between the paragraphs
            }
            let prefix = &text[p.start + l.start..p.start + l.content];
            // The item's own marker (or a heading's marks), after quotes and indentation.
            let keep = prefix.len() - prefix.trim_start_matches([' ', '\t', '>']).len();
            let (start, end) = (p.start + l.start + keep, p.start + l.content);
            if off {
                // An item becomes a paragraph only when blank lines separate it from its neighbours.
                let first = l.start == 0;
                let last = l.end == p.block.source.len();
                let next_blank = s.lines.iter().find(|n| n.start > l.end).is_some_and(|n| n.role == Role::Gap);
                let start = if first { start } else { p.start + l.start };
                owned.push((start, end, String::new()));
                if !last && !next_blank {
                    owned.push((p.start + l.end, p.start + l.end, "\n".into()));
                }
                continue;
            }
            if l.mark.is_none() && l.depth > 0 {
                continue; // a further line of an item
            }
            let mark = match kind {
                ListKind::Bullet => "- ".to_string(),
                ListKind::Task => "- [ ] ".to_string(),
                ListKind::Number => {
                    number += 1;
                    format!("{}. ", number - 1)
                }
            };
            owned.push((start, end, mark));
        }
        // What is left of the list above the first item taken out needs a blank line below it.
        if off
            && let Some(first) = lines.first().filter(|l| l.start > 0)
            && p.block.kind == BlockKind::List
        {
            let at = p.start + first.start;
            let previous_is_gap =
                s.lines.iter().rev().find(|n| n.end < first.start).is_some_and(|n| n.role == Role::Gap);
            if !previous_is_gap {
                owned.push((at - 1, at - 1, "\n".into()));
            }
        }
    }
    owned.sort_by_key(|c| (c.0, c.1));
    let changes: Vec<(usize, usize, &str)> = owned.iter().map(|(a, b, t)| (*a, *b, t.as_str())).collect();
    rewrite(text, &changes, selection)
}

/// Puts the selected blocks in a quote, or takes them out of one.
pub fn toggle_quote(text: &str, selection: (usize, usize)) -> Edit {
    let ps = pieces(text, Some(selection.0));
    let touched: Vec<&Piece> = ps.iter().filter(|p| p.start <= selection.1 && p.end() >= selection.0).collect();
    let (Some(first), Some(last)) = (touched.first(), touched.last()) else {
        return Edit::replace(0, 0, "> ", 2);
    };
    let off = touched.iter().all(|p| matches!(p.block.kind, BlockKind::Quote | BlockKind::Alert | BlockKind::Empty))
        && touched.iter().any(|p| p.block.kind != BlockKind::Empty);
    let mut changes: Vec<(usize, usize, &str)> = Vec::new();
    let mut at = first.start;
    for l in text[first.start..last.end()].split('\n') {
        if off {
            let lead = l.len() - l.trim_start().len();
            if l[lead..].starts_with('>') {
                let n = if l[lead + 1..].starts_with(' ') { 2 } else { 1 };
                changes.push((at, at + lead + n, ""));
            }
        } else {
            changes.push((at, at, if l.trim().is_empty() && touched.len() > 1 { ">" } else { "> " }));
        }
        at += l.len() + 1;
    }
    rewrite(text, &changes, selection)
}

/// A block of its own at the cursor: in place of an empty line, else below the block there.
/// `cursor` is where in `block` the cursor goes.
pub fn insert_block(text: &str, at: usize, block: &str, cursor: usize) -> Edit {
    let ps = pieces(text, None);
    let Some(i) = piece_at(&ps, at) else {
        let gap = if text.is_empty() { "" } else { "\n\n" };
        return Edit::replace(text.len(), text.len(), format!("{gap}{block}"), text.len() + gap.len() + cursor);
    };
    let p = &ps[i];
    let blank = |i: Option<&Piece>| i.is_none_or(|n| n.block.kind == BlockKind::Empty);
    let below = if ps.len() == i + 1 { "" } else { "\n" };
    if p.block.kind == BlockKind::Empty {
        let above_open = i > 0 && ps[i - 1].block.kind != BlockKind::Empty && ps[i - 1].block.separator.is_none();
        let above = if above_open { "\n" } else { "" };
        let below = if blank(ps.get(i + 1)) { "" } else { below };
        return Edit::replace(p.start, p.end(), format!("{above}{block}{below}"), p.start + above.len() + cursor);
    }
    let start = p.end();
    Edit::replace(
        start,
        start,
        format!("\n\n{block}{}", if p.block.separator.is_none() { below } else { "" }),
        start + 2 + cursor,
    )
}

/// A code block at the cursor, or around the selected lines.
pub fn code_block(text: &str, selection: (usize, usize)) -> Edit {
    if selection.0 == selection.1 {
        return insert_block(text, selection.0, "```\n\n```", 4);
    }
    let ps = pieces(text, None);
    let (Some(a), Some(b)) = (piece_at(&ps, selection.0), piece_at(&ps, selection.1)) else {
        return insert_block(text, selection.0, "```\n\n```", 4);
    };
    let (start, end) = (ps[a].start, ps[b].end());
    let inside = &text[start..end];
    let longest = inside.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    let cursor = start + fence.len() + 1 + inside.len();
    Edit::replace(start, end, format!("{fence}\n{inside}\n{fence}"), cursor)
}

/// Sets the language of the code block at `at`.
pub fn set_language(text: &str, at: usize, language: &str) -> Option<Edit> {
    let ps = pieces(text, None);
    let p = &ps[piece_at(&ps, at)?];
    if p.block.kind != BlockKind::Code {
        return None;
    }
    let first = &p.block.source[..p.block.source.find('\n').unwrap_or(p.block.source.len())];
    let fence = first.trim_start();
    let ticks = fence.chars().next().map_or(0, |c| fence.chars().take_while(|x| *x == c).count());
    let start = p.start + (first.len() - fence.len()) + ticks;
    // Only the language: anything after it on the line stays.
    let info = &text[start..p.start + first.len()];
    let word = info.split_whitespace().next().unwrap_or("");
    let end = start + (info.len() - info.trim_start().len()) + word.len();
    let clean: String = language.trim().chars().filter(|c| !c.is_whitespace() && *c != '`').collect();
    let shift = clean.len() as isize - (end - start) as isize;
    let cursor = if at >= end { (at as isize + shift) as usize } else { at.min(start) };
    Some(Edit::replace(start, end, clean, cursor))
}

#[cfg(test)]
mod tests;
