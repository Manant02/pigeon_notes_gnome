//! What keys do in the live editor, where the whole note is one text with its Markdown syntax
//! hidden: Enter, Backspace, Delete, Tab and deleting a selection. Everything here takes the text
//! and the cursor and returns an [`Edit`], so it can be tested without a window.
//!
//! How blocks split, join and leave empty lines is decided by [`crate::editor::Document`], which
//! the Android app shares. This module adds what follows from the syntax being hidden: at the start
//! of a heading, list item or quote, Backspace takes that away first, and deleting across a code
//! block never leaves half a fence behind to swallow the rest of the note.
//!
//! The text is the note without its final newline, so every line is a line on screen.

use crate::editor::{Document, EnterAction, enter_action, floor};
use crate::markdown::blocks::{self as md, Block, BlockKind};
use crate::markdown::render::Marker;
use crate::markdown::shape::{Line, Role, Shape, shape};
use crate::markdown::table;

/// Replace `start..end` with `text`, then select `selection` (offsets in the new text).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub selection: (usize, usize),
}

impl Edit {
    pub fn replace(start: usize, end: usize, text: impl Into<String>, cursor: usize) -> Edit {
        Edit { start, end, text: text.into(), selection: (cursor, cursor) }
    }

    /// Changes nothing but the cursor.
    pub fn cursor(at: usize) -> Edit {
        Edit::replace(at, at, "", at)
    }

    /// The smallest edit from `old` to `new`.
    pub fn between(old: &str, new: &str, selection: (usize, usize)) -> Edit {
        let start: usize = old.chars().zip(new.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
        let tail: usize = old[start..]
            .chars()
            .rev()
            .zip(new[start..].chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        Edit { start, end: old.len() - tail, text: new[start..new.len() - tail].to_string(), selection }
    }

    pub fn apply(&self, text: &str) -> String {
        format!("{}{}{}", &text[..self.start], self.text, &text[self.end..])
    }
}

/// A block of the text and where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub start: usize,
    pub block: Block,
}

impl Piece {
    /// Without the newline and the separator after it.
    pub fn end(&self) -> usize {
        self.start + self.block.source.len()
    }
}

/// The blocks of `text`, every line in one. A code fence or `$$` being typed at `cursor` is still
/// ordinary text: read as Markdown it would swallow everything below it until it is closed.
pub fn pieces(text: &str, cursor: Option<usize>) -> Vec<Piece> {
    let blocks = md::parse(&format!("{text}\n"));
    let out = place(blocks, 0);
    let Some(cursor) = cursor else { return out };
    let Some(open) = out.iter().find(|p| p.start <= cursor && cursor <= p.end()).filter(|p| being_opened(p, cursor))
    else {
        return out;
    };
    let line_end = open.start + open.block.source.find('\n').unwrap_or(open.block.source.len());
    let mut parts = Vec::new();
    if open.start > 0 {
        parts.extend(place(md::parse(&text[..open.start]), 0));
    }
    let mut line = Block::new(BlockKind::Paragraph, &text[open.start..line_end]);
    let below = text.get(line_end + 1..);
    // A blank line below it separates, as below any paragraph.
    let mut rest = line_end + 1;
    if let Some(next) = below.map(|b| &b[..b.find('\n').unwrap_or(b.len())])
        && next.trim().is_empty()
    {
        line.separator = Some(next.to_string());
        rest += next.len() + 1;
    }
    parts.push(Piece { start: open.start, block: line });
    if let Some(rest_text) = text.get(rest..) {
        parts.extend(place(md::parse(&format!("{rest_text}\n")), rest));
    }
    parts
}

/// Whether `p` is a code block or formula whose first line has the cursor and nothing that says it is finished.
fn being_opened(p: &Piece, cursor: usize) -> bool {
    let source = &p.block.source;
    let first = &source[..source.find('\n').unwrap_or(source.len())];
    if cursor > p.start + first.len() {
        return false;
    }
    match p.block.kind {
        BlockKind::Code => md::unclosed_fence(source).is_some(),
        BlockKind::Math => first.trim() == "$$",
        _ => false,
    }
}

fn place(blocks: Vec<Block>, from: usize) -> Vec<Piece> {
    let mut start = from;
    blocks
        .into_iter()
        .map(|block| {
            let at = start;
            start += block.source.len() + 1 + block.separator.as_ref().map_or(0, |s| s.len() + 1);
            Piece { start: at, block }
        })
        .collect()
}

/// The block holding `at`; the end of the separator line below a block counts as the block.
pub fn piece_at(pieces: &[Piece], at: usize) -> Option<usize> {
    pieces.iter().rposition(|p| p.start <= at)
}

/// Where the cursor is: its block, the block's shape and the line, all in offsets of the text.
struct At {
    index: usize,
    start: usize,
    shape: Shape,
    line: usize,
}

impl At {
    fn find(pieces: &[Piece], at: usize) -> Option<At> {
        let index = piece_at(pieces, at)?;
        let p = &pieces[index];
        if at > p.end() {
            return None; // on the separator
        }
        let shape = shape(&p.block);
        let line = shape.lines.iter().rposition(|l| l.start <= at - p.start)?;
        Some(At { index, start: p.start, shape, line })
    }

    fn line(&self) -> &Line {
        &self.shape.lines[self.line]
    }

    fn content(&self) -> usize {
        self.start + self.line().content
    }
}

// ---- Enter ----------------------------------------------------------------------------------

/// Enter: a new paragraph, list item or line of code.
pub fn enter(text: &str, selection: (usize, usize)) -> Edit {
    if selection.0 != selection.1 {
        let deleted = delete_selection(text, selection);
        let rest = deleted.apply(text);
        let then = enter(&rest, deleted.selection);
        return Edit::between(text, &then.apply(&rest), then.selection);
    }
    let at = selection.0;
    let ps = pieces(text, Some(at));
    let Some(here) = At::find(&ps, at) else { return insert(text, at, "\n") };
    let block = &ps[here.index].block;
    let line = here.line();
    let source = &text[here.start + line.start..here.start + line.end];
    match line.role {
        Role::Code | Role::Math | Role::Raw => {
            let before = &text[here.start + line.start..at];
            let indent = &before[..before.len() - before.trim_start_matches([' ', '\t']).len()];
            return insert(text, at, &format!("\n{indent}"));
        }
        Role::Table | Role::Rule | Role::Fence => return leave_block(text, at),
        _ => {}
    }
    if block.kind == BlockKind::Paragraph && at == here.start + block.source.len() {
        if source.trim() == "$$" {
            return replace_block(&ps, here.index, "$$\n\n$$", 3);
        }
        if let Some((table, cursor)) = table::from_typed_header(&block.source) {
            return replace_block(&ps, here.index, &table, cursor);
        }
    }
    if line.mark.is_some() || line.quotes > 0 || (line.depth > 0 && block.kind == BlockKind::List) {
        return enter_in_container(text, &ps, &here, at);
    }
    through_document(&ps, at, text, |d| {
        let a = d.active().expect("a block was activated");
        let (kind, at, source) = (a.kind, a.cursor(), a.text.clone());
        match enter_action(kind, &source, at) {
            EnterAction::Exit => d.exit_active(),
            _ => d.split_active(at),
        }
    })
}

/// Enter in a list item or quote: another one, or out of it when this one is empty.
fn enter_in_container(text: &str, ps: &[Piece], here: &At, at: usize) -> Edit {
    let line = here.line();
    let (start, content, end) = (here.start + line.start, here.content(), here.start + line.end);
    let at = at.max(content);
    let prefix = &text[start..content];
    let title = matches!(line.role, Role::AlertTitle(_));
    if text[content..end].trim().is_empty() && !title {
        if line.mark.is_some() && line.depth > 1 {
            return outdent(text, (at, at)).unwrap_or_else(|| Edit::cursor(at));
        }
        return leave_container(text, ps, here);
    }
    let next = next_prefix(prefix, line);
    if at == content && line.mark.is_some() {
        // At the start of an item's text the empty item goes above and the cursor stays on the text.
        let added = format!("\n{next}");
        let cursor = content + added.len();
        return Edit::replace(content, content, added, cursor);
    }
    insert(text, at, &format!("\n{next}"))
}

/// What the line after one starting with `prefix` starts with: the next number, an open task, the same quotes.
fn next_prefix(prefix: &str, line: &Line) -> String {
    let Some(mark) = line.mark else { return prefix.to_string() };
    let body = match mark.task {
        Some(_) => &prefix[..prefix.rfind('[').unwrap_or(prefix.len())],
        None => prefix,
    };
    let bullet = body.trim_end();
    let spaces = &body[bullet.len()..];
    let digits = bullet.trim_end_matches(['.', ')']);
    let number = digits.len() - digits.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let bullet = match digits[digits.len() - number..].parse::<u64>() {
        Ok(n) if bullet.len() > digits.len() => {
            format!("{}{}{}", &digits[..digits.len() - number], n + 1, &bullet[digits.len()..])
        }
        _ => bullet.to_string(),
    };
    format!("{bullet}{}{}", if spaces.is_empty() { " " } else { spaces }, if mark.task.is_some() { "[ ] " } else { "" })
}

/// The line at the cursor becomes a paragraph of its own (or an empty line), between what is left of
/// the list or quote above and below it.
fn leave_container(text: &str, ps: &[Piece], here: &At) -> Edit {
    let p = &ps[here.index];
    let line = here.line();
    let source = &p.block.source;
    let above = source[..line.start].trim_end();
    let own = &source[line.content..line.end];
    let below = source[line.end..].trim_start_matches('\n');
    let mut blocks: Vec<Block> = ps.iter().map(|p| p.block.clone()).collect();
    let separator = blocks[here.index].separator.clone();
    let mut parts: Vec<Block> = Vec::new();
    let part = |s: &str| {
        let mut b = Block::new(BlockKind::Paragraph, s);
        b.separator = Some(String::new());
        b
    };
    if !above.is_empty() {
        parts.push(part(above));
    }
    let own_index = parts.len();
    if own.trim().is_empty() {
        parts.push(Block::new(BlockKind::Empty, ""));
    } else {
        parts.push(part(own));
    }
    if !below.is_empty() {
        parts.push(part(below));
    }
    let empty_last = parts.last().unwrap().kind == BlockKind::Empty;
    if !empty_last {
        parts.last_mut().unwrap().separator = separator;
    }
    let index = here.index + own_index;
    blocks.splice(here.index..=here.index, parts);
    let cursor = place(blocks.clone(), 0)[index].start;
    Edit::between(text, &md::join(&blocks, false), (cursor, cursor))
}

/// Shift+Enter: a new line in the same paragraph, list item or quote.
pub fn soft_break(text: &str, selection: (usize, usize)) -> Edit {
    let deleted = delete_selection(text, selection);
    let rest = if selection.0 == selection.1 { text.to_string() } else { deleted.apply(text) };
    let at = if selection.0 == selection.1 { selection.0 } else { deleted.selection.0 };
    let ps = pieces(&rest, Some(at));
    let then = match At::find(&ps, at) {
        // A heading is a single line, and a table row or formula has no use for one.
        Some(here) if ps[here.index].block.kind == BlockKind::Heading => enter(&rest, (at, at)),
        _ => insert(&rest, at, &format!("\n{}", continuation(&rest, at))),
    };
    Edit::between(text, &then.apply(&rest), then.selection)
}

/// What a further line of the paragraph at `at` starts with: its quotes, and spaces where a list item's marker is.
pub fn continuation(text: &str, at: usize) -> String {
    let ps = pieces(text, Some(at));
    let Some(here) = At::find(&ps, at) else { return String::new() };
    let line = here.line();
    if line.role == Role::Raw || line.depth == 0 && line.quotes == 0 {
        return String::new();
    }
    let prefix = &text[here.start + line.start..here.content()];
    let prefix = match line.mark.and_then(|m| m.task) {
        Some(task) => &prefix[..(task - line.start).min(prefix.len())],
        None => prefix,
    };
    prefix.chars().map(|c| if c == '>' || c == '\t' { c } else { ' ' }).collect()
}

/// Ctrl+Enter: a new line below the block at the cursor, whatever it is.
pub fn leave_block(text: &str, at: usize) -> Edit {
    let ps = pieces(text, Some(at));
    let Some(index) = piece_at(&ps, at) else { return insert(text, text.len(), "\n") };
    let end = ps[index].end();
    through_document(&ps, end.min(text.len()), text, Document::exit_active)
}

fn insert(text: &str, at: usize, added: &str) -> Edit {
    let at = floor(text, at);
    Edit::replace(at, at, added, at + added.len())
}

fn replace_block(ps: &[Piece], index: usize, new: &str, cursor: usize) -> Edit {
    let p = &ps[index];
    let mut added = new.to_string();
    // Whatever follows needs a blank line in between, or it would be read as part of the block.
    if p.block.separator.is_none() && index + 1 < ps.len() {
        added.push('\n');
    }
    Edit::replace(p.start, p.end(), added, p.start + cursor)
}

/// Runs one of the shared document's edits with the cursor at `at`, and reads the text back.
fn through_document(ps: &[Piece], at: usize, text: &str, f: impl FnOnce(&mut Document)) -> Edit {
    let Some(index) = piece_at(ps, at) else { return Edit::cursor(at) };
    let mut d = Document::from_blocks(ps.iter().map(|p| p.block.clone()).collect());
    let id = d.blocks()[index].id;
    d.activate(id, at - ps[index].start);
    f(&mut d);
    let mut new = md::join(d.blocks(), false);
    let cursor = match d.active() {
        Some(a) if !a.at_end => place(d.blocks().to_vec(), 0)[a.index].start + a.cursor(),
        Some(_) => {
            // The new line at the end only exists in the document's mind: write it out.
            match d.blocks().last() {
                None => {}
                Some(b) if b.kind == BlockKind::Empty || b.separator.is_some() => new.push('\n'),
                Some(_) => new.push_str("\n\n"),
            }
            new.len()
        }
        None => at.min(new.len()),
    };
    Edit::between(text, &new, (cursor, cursor))
}

// ---- Backspace and Delete -------------------------------------------------------------------

/// Backspace without a selection. `None`: just delete the character before the cursor.
pub fn backspace(text: &str, at: usize) -> Option<Edit> {
    let ps = pieces(text, Some(at));
    let here = At::find(&ps, at)?;
    let line = here.line();
    let (start, content) = (here.start + line.start, here.content());
    if at > content {
        return empty_pair(text, at);
    }
    let block = &ps[here.index].block;
    let previous_end = || here.start + here.shape.lines[here.line - 1].end;
    match line.role {
        Role::Code | Role::Math => {
            let first = here.line == 0 || here.shape.lines[here.line - 1].role == Role::Fence;
            if !first {
                return (content > start).then(|| Edit::replace(previous_end(), at, "", previous_end()));
            }
            let inside = here.shape.lines.iter().filter(|l| l.role == line.role);
            let empty = inside.clone().count() == 1 && line.content == line.end;
            // An empty code block goes away; one with text in it stays apart from what is above.
            return Some(if empty && matches!(block.kind, BlockKind::Code | BlockKind::Math) {
                through_document(&ps, here.start, text, |d| {
                    d.set_active_text("", (0, 0));
                    d.commit();
                    let id = d.blocks()[here.index.min(d.blocks().len() - 1)].id;
                    d.activate(id, 0);
                })
            } else {
                Edit::cursor(at)
            });
        }
        Role::Table | Role::Fence => return Some(Edit::cursor(at)),
        Role::Raw if here.line > 0 => return None,
        _ => {}
    }
    if line.mark.is_some() {
        if line.depth > 1 {
            return Some(outdent(text, (at, at)).unwrap_or_else(|| leave_container(text, &ps, &here)));
        }
        return Some(leave_container(text, &ps, &here));
    }
    if here.line > 0 && matches!(here.shape.lines[here.line - 1].role, Role::AlertTitle(_)) {
        // Joining the title line would break it; an alert without one is a plain quote.
        let title = here.start + here.shape.lines[here.line - 1].start;
        return Some(Edit::replace(title, start, "", title + (content - start)));
    }
    if line.quotes > 0 && here.line == 0 {
        return Some(leave_container(text, &ps, &here));
    }
    if here.line > 0 {
        return (content > start).then(|| Edit::replace(previous_end(), at, "", previous_end()));
    }
    if block.kind == BlockKind::Heading && content > start {
        return Some(Edit::replace(start, content, "", start));
    }
    if here.index == 0 && block.kind != BlockKind::Empty {
        return Some(Edit::cursor(at));
    }
    let joined = through_document(&ps, at, text, Document::join_with_previous);
    let new = joined.apply(text);
    let cursor = joined.selection.0;
    // Back from the new line at the end: the blank line that separated it goes too.
    if block.kind == BlockKind::Empty && here.index + 1 == ps.len() && new[cursor..] == *"\n" {
        return Some(Edit::between(text, &new[..cursor], (cursor, cursor)));
    }
    Some(joined)
}

/// Backspace between the two halves of an empty pair (`(|)`) takes both.
fn empty_pair(text: &str, at: usize) -> Option<Edit> {
    let before = text[..at].chars().next_back()?;
    let after = text[at..].chars().next()?;
    let paired = PAIRS.iter().any(|&(o, c)| o == before && c == after);
    paired.then(|| Edit::replace(at - before.len_utf8(), at + after.len_utf8(), "", at - before.len_utf8()))
}

/// Delete without a selection. `None`: just delete the character after the cursor.
pub fn delete_forward(text: &str, at: usize) -> Option<Edit> {
    let ps = pieces(text, Some(at));
    let here = At::find(&ps, at)?;
    let line = here.line();
    if at < here.start + line.end {
        return None;
    }
    let block = &ps[here.index].block;
    // Inside the block: the next line comes up, without the syntax it starts with.
    if let Some(next) = here.shape.lines[here.line + 1..].iter().find(|l| l.role != Role::Gap) {
        return Some(match (line.role, next.role) {
            (_, Role::Fence) | (Role::Fence | Role::Table | Role::Rule, _) => Edit::cursor(at),
            (Role::AlertTitle(_), _) => Edit::cursor(at),
            _ => Edit::replace(at, here.start + next.content, "", at),
        });
    }
    let next = ps.get(here.index + 1)?;
    if block.kind == BlockKind::Empty {
        return Some(Edit::replace(ps[here.index].start, next.start, "", ps[here.index].start));
    }
    if next.block.kind == BlockKind::Empty {
        let end = next.end() + 1;
        // The empty line may be the last one of the note.
        return Some(if end > text.len() {
            Edit::replace(at, text.len(), "", at)
        } else {
            Edit::replace(next.start, end, "", at)
        });
    }
    let text_like = |k: BlockKind| {
        use BlockKind::*;
        matches!(k, Paragraph | Heading | List | Quote | Alert | Image)
    };
    if !text_like(block.kind) || !text_like(next.block.kind) {
        return Some(Edit::cursor(at));
    }
    let first = shape(&next.block);
    Some(Edit::replace(at, next.start + first.lines[0].content, "", at))
}

/// Deletes the selection. A code block or formula cut in half keeps both its fences, or loses both.
pub fn delete_selection(text: &str, selection: (usize, usize)) -> Edit {
    let (a, b) = (floor(text, selection.0.min(selection.1)), floor(text, selection.0.max(selection.1)));
    let ps = pieces(text, None);
    let mut added = String::new();
    let mut cursor = a;
    let (first, last) = (piece_at(&ps, a), piece_at(&ps, b));
    if first != last {
        // Cut off inside a fenced block: close it again.
        if let Some(p) = first.map(|i| &ps[i])
            && let Some((open, close)) = fences(&p.block)
            && a > p.start + open.len()
            && a < p.end()
        {
            added = format!("\n{close}");
            let rest_of_line = &text[b..b + text[b..].find('\n').unwrap_or(text.len() - b)];
            added.push_str(if rest_of_line.is_empty() { "" } else { "\n\n" });
        }
        // Starting again inside one: open it again.
        if let Some(p) = last.map(|i| &ps[i])
            && let Some((open, close)) = fences(&p.block)
            && b > p.start
        {
            let close_start = p.end() - close.len();
            if b > p.start + open.len() && b < close_start {
                let line_start = text[..a].rfind('\n').map_or(0, |i| i + 1);
                if added.is_empty() && !text[line_start..a].trim().is_empty() {
                    added.push_str("\n\n");
                }
                added.push_str(open);
                added.push('\n');
            } else if b < p.end() {
                // Only the closing fence was left.
                return Edit::replace(a, p.end(), added.trim_end_matches('\n').to_string(), cursor);
            }
        }
    }
    cursor = cursor.min(a);
    Edit::replace(a, b, added, cursor)
}

/// The first and last lines of a block that has fences around it.
fn fences(block: &Block) -> Option<(&str, &str)> {
    let source = block.source.as_str();
    let (first, last) = (source.find('\n')?, source.rfind('\n')?);
    let (open, close) = (&source[..first], &source[last + 1..]);
    let fenced = match block.kind {
        BlockKind::Code => md::is_closed_fence(source),
        BlockKind::Math => open.trim() == "$$" && close.trim() == "$$",
        _ => false,
    };
    fenced.then_some((open, close))
}

// ---- typing ---------------------------------------------------------------------------------

/// Characters that come in pairs: typed over a selection they go around it.
pub const PAIRS: [(char, char); 5] = [('(', ')'), ('[', ']'), ('{', '}'), ('"', '"'), ('`', '`')];
/// Like [`PAIRS`], but only around a selection: typed alone they are often meant alone.
const WRAPS: [char; 6] = ['*', '_', '~', '=', '$', '\''];

/// What typing `c` does beyond inserting it: around a selection, or with its other half.
pub fn typed(text: &str, selection: (usize, usize), c: char) -> Option<Edit> {
    let (a, b) = selection;
    let ps = pieces(text, Some(a));
    let role = At::find(&ps, a).map(|h| h.line().role);
    let code = matches!(role, Some(Role::Code | Role::Raw | Role::Math));
    let pair = PAIRS.iter().find(|p| p.0 == c).copied();
    if a != b {
        let (open, close) = pair.or_else(|| WRAPS.contains(&c).then_some((c, c)))?;
        let inside = &text[a..b];
        if (code && pair.is_none()) || inside.contains('\n') {
            return None;
        }
        let start = a + open.len_utf8();
        return Some(Edit {
            start: a,
            end: b,
            text: format!("{open}{inside}{close}"),
            selection: (start, start + inside.len()),
        });
    }
    let next = text[a..].chars().next();
    let before = text[..a].chars().next_back();
    // Typing the closing half that is already there steps over it.
    if next == Some(c) && PAIRS.iter().any(|p| p.1 == c) && !(c == '`' && before == Some('`')) {
        return Some(Edit::cursor(a + c.len_utf8()));
    }
    let (open, close) = pair?;
    let room = next.is_none_or(|n| n.is_whitespace() || PAIRS.iter().any(|p| p.1 == n) || ".,;:!?".contains(n));
    let line_start = text[..a].rfind('\n').map_or(0, |i| i + 1);
    let symmetric_after_word = open == close && before.is_some_and(|b| b.is_alphanumeric() || b == open || b == '\\');
    // Three backticks at the start of a line open a code block.
    if !room || symmetric_after_word || (c == '`' && text[line_start..a].trim().is_empty()) {
        return None;
    }
    // `- [ ]` is typed whole.
    if c == '[' && text[line_start..a].trim_end().ends_with(['-', '*', '+']) {
        return None;
    }
    Some(Edit {
        start: a,
        end: a,
        text: format!("{open}{close}"),
        selection: (a + open.len_utf8(), a + open.len_utf8()),
    })
}

/// After text was typed on what was an empty line: a blank line below it, so that it doesn't run on
/// into the paragraph there.
pub fn separate_below(text: &str, at: usize) -> Option<Edit> {
    let ps = pieces(text, Some(at));
    // In code and formulas a line below is just the next line.
    if !matches!(ps[piece_at(&ps, at)?].block.kind, BlockKind::Paragraph | BlockKind::Heading) {
        return None;
    }
    let end = at + text[at..].find('\n')?;
    let next = &text[end + 1..];
    let next = &next[..next.find('\n').unwrap_or(next.len())];
    (!next.trim().is_empty()).then(|| Edit::replace(end, end, "\n", at))
}

// ---- Tab ------------------------------------------------------------------------------------

/// The list items the selection touches, as `(block, line)`; items inside a selected one are left out.
fn selected_items(ps: &[Piece], selection: (usize, usize)) -> Vec<(usize, Shape, Vec<usize>)> {
    let mut out = Vec::new();
    for (i, p) in ps.iter().enumerate().filter(|(_, p)| p.start <= selection.1 && p.end() >= selection.0) {
        let s = shape(&p.block);
        let mut lines: Vec<usize> = Vec::new();
        let mut covered = 0;
        for n in 0..s.lines.len() {
            let l = &s.lines[n];
            if n < covered || p.start + l.start > selection.1 || p.start + l.end < selection.0 {
                continue;
            }
            let Some(item) = (0..=n).rev().find(|&k| s.lines[k].mark.is_some()).filter(|_| l.depth > 0) else {
                continue;
            };
            if lines.last() != Some(&item) {
                lines.push(item);
            }
            covered = item_end(&s, item);
        }
        if !lines.is_empty() {
            out.push((i, s, lines));
        }
    }
    out
}

/// The line after the item starting at `line`, the items inside it included.
fn item_end(s: &Shape, line: usize) -> usize {
    let depth = s.lines[line].depth;
    (line + 1..s.lines.len())
        .find(|&n| {
            let l = &s.lines[n];
            l.role != Role::Gap && (l.depth < depth || (l.depth == depth && l.mark.is_some()))
        })
        .unwrap_or(s.lines.len())
}

/// Where the indentation of a line goes: after its quote marks.
fn indent_at(source: &str, line: &Line) -> usize {
    let text = &source[line.start..line.end];
    let mut at = 0;
    for _ in 0..line.quotes {
        let Some(i) = text[at..].find('>') else { break };
        at += i + 1;
        if text[at..].starts_with(' ') {
            at += 1;
        }
    }
    line.start + at
}

/// Tab in a list: the selected items move into the item above them. `None` when there is none.
pub fn indent(text: &str, selection: (usize, usize)) -> Option<Edit> {
    let ps = pieces(text, Some(selection.0));
    let mut inserts: Vec<(usize, usize)> = Vec::new();
    for (i, s, items) in selected_items(&ps, selection) {
        let source = &ps[i].block.source;
        let mut moved: Vec<usize> = Vec::new();
        for item in items {
            let depth = s.lines[item].depth;
            let above = (0..item).rev().filter(|n| s.lines[*n].mark.is_some()).find(|&n| s.lines[n].depth <= depth);
            let Some(above) = above.filter(|&n| s.lines[n].depth == depth) else { continue };
            // Below an item that moves along, the new parent is that item's.
            let parent = &s.lines[above];
            let width =
                if moved.contains(&above) { inserts.last().map_or(2, |x| x.1) } else { marker_width(source, parent) };
            for l in s.lines[item..item_end(&s, item)].iter().filter(|l| l.role != Role::Gap) {
                inserts.push((ps[i].start + indent_at(source, l), width));
            }
            moved.push(item);
        }
    }
    if inserts.is_empty() {
        return None;
    }
    let mut new = String::with_capacity(text.len() + inserts.len() * 2);
    let mut last = 0;
    for &(at, width) in &inserts {
        new.push_str(&text[last..at]);
        new.push_str(&" ".repeat(width));
        last = at;
    }
    new.push_str(&text[last..]);
    let shift = |p: usize| p + inserts.iter().filter(|x| x.0 <= p).map(|x| x.1).sum::<usize>();
    Some(Edit::between(text, &new, (shift(selection.0), shift(selection.1))))
}

/// How far the text inside an item is indented: the width of `- ` or `12. `.
fn marker_width(source: &str, line: &Line) -> usize {
    let at = indent_at(source, line);
    let text = &source[at..line.end];
    let bullet = text.trim_start_matches(' ');
    let mark = bullet.find([' ', '\t']).unwrap_or(1);
    mark + 1
}

/// Shift+Tab in a list: the selected items move out of the item they are in. `None` at the top level.
pub fn outdent(text: &str, selection: (usize, usize)) -> Option<Edit> {
    let ps = pieces(text, Some(selection.0));
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    for (i, s, items) in selected_items(&ps, selection) {
        let source = &ps[i].block.source;
        for item in items {
            let depth = s.lines[item].depth;
            let Some(parent) = (0..item).rev().find(|&n| s.lines[n].mark.is_some() && s.lines[n].depth < depth) else {
                continue;
            };
            let spaces = |l: &Line| {
                let at = indent_at(source, l);
                let t = &source[at..l.end];
                (at, t.len() - t.trim_start_matches([' ', '\t']).len())
            };
            let (_, own) = spaces(&s.lines[item]);
            let (_, outer) = spaces(&s.lines[parent]);
            let cut = own.saturating_sub(outer);
            for l in s.lines[item..item_end(&s, item)].iter().filter(|l| l.role != Role::Gap) {
                let (at, n) = spaces(l);
                cuts.push((ps[i].start + at, cut.min(n)));
            }
        }
    }
    cuts.retain(|c| c.1 > 0);
    if cuts.is_empty() {
        return None;
    }
    let mut new = String::with_capacity(text.len());
    let mut last = 0;
    for &(at, n) in &cuts {
        new.push_str(&text[last..at]);
        last = at + n;
    }
    new.push_str(&text[last..]);
    let shift = |p: usize| p - cuts.iter().map(|&(at, n)| p.saturating_sub(at).min(n)).sum::<usize>();
    Some(Edit::between(text, &new, (shift(selection.0), shift(selection.1))))
}

/// Whether the line at `at` is a list item's or belongs to one: Tab indents there.
pub fn in_list(text: &str, at: usize) -> bool {
    let ps = pieces(text, Some(at));
    At::find(&ps, at).is_some_and(|h| h.line().depth > 0 && h.line().role == Role::Text)
}

/// The nearest place to `at` where the cursor may be: not in the hidden syntax at the start of a
/// line, nor on a line that isn't shown. `left`: it is moving to the left, so from the start of a
/// line's text it goes on to the line above; `up`: it came from below.
pub fn rest_place(text: &str, at: usize, left: bool, up: bool) -> usize {
    let ps = pieces(text, Some(at));
    let Some(index) = piece_at(&ps, at) else { return at };
    // Every line the cursor may be on: where its text starts and ends.
    let mut places: Vec<(usize, usize)> = Vec::new();
    let near = index.saturating_sub(2)..(index + 3).min(ps.len());
    for p in &ps[near] {
        let shown = |l: &&Line| !matches!(l.role, Role::Fence | Role::Gap);
        places.extend(shape(&p.block).lines.iter().filter(shown).map(|l| (p.start + l.content, p.start + l.end)));
    }
    let above = places.iter().rev().find(|p| p.1 < at).copied();
    let below = places.iter().find(|p| p.0 > at).copied();
    let on = |p: &&(usize, usize)| p.0 <= at && at <= p.1;
    if places.iter().any(|p| on(&p)) {
        return at;
    }
    let line_start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let line_end = at + text[at..].find('\n').unwrap_or(text.len() - at);
    let own = below.filter(|p| p.0 <= line_end && p.0 >= line_start);
    match (own, above, below) {
        (Some(own), Some(above), _) if left => above.1.min(own.0),
        (Some(own), _, _) => own.0,
        (_, Some(above), _) if left || up => above.1,
        (_, _, Some(below)) => below.0,
        (_, Some(above), _) => above.1,
        _ => at,
    }
}

/// Flips the task whose `[ ]` is at `at`.
pub fn toggle_task(text: &str, at: usize) -> Option<Edit> {
    let done = match text.get(at..at + 3)? {
        "[ ]" => "x",
        "[x]" | "[X]" => " ",
        _ => return None,
    };
    Some(Edit::replace(at + 1, at + 2, done, at))
}

/// Whether a marker is a task's.
pub fn is_task(line: &Line) -> bool {
    line.mark.is_some_and(|m| matches!(m.marker, Marker::Task(_)))
}

#[cfg(test)]
mod tests;
