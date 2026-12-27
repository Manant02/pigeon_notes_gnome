//! The block-hybrid editor's document: the note as a list of blocks, at most one of them "active"
//! (edited as raw Markdown). A port of the Android app's `DocumentModel` and `EnterKey`, with their
//! tests, so both editors change a note the same way.
//!
//! The blocks hold the note's lines verbatim, so a note only changes where it is edited. Enter,
//! Backspace and the rest are operations on the block list; the helpers that insert and remove lines
//! keep blank lines meaning what they show (see [`Document::insert_empty`]). Each edit is then
//! adopted: joined to text and read back by the parser, so the blocks on screen are always exactly
//! what the text means to any other Markdown app, and the cursor is placed by line and column,
//! which joining and parsing never move.
//!
//! Offsets are byte offsets into a block's source (always on a character boundary).

use crate::markdown::blocks::{self as md, Block, BlockKind};
use crate::markdown::render;
use regex::Regex;
use std::collections::VecDeque;
use std::sync::LazyLock;

/// Keystrokes closer together than this (ms) undo as one step.
pub const TYPING_GROUP_MS: u64 = 1_000;
pub const HISTORY_LIMIT: usize = 200;

/// The block being edited: block `index` of [`Document::blocks`], or with `at_end` the new line at
/// the end of the note (`index == blocks.len()`), which only becomes a block once something is
/// typed on it. The text of an [`BlockKind::Empty`] block starts empty, whatever whitespace its line
/// holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Active {
    pub index: usize,
    pub id: u64,
    pub kind: BlockKind,
    pub level: u8,
    pub text: String,
    /// The selection, start ≤ end; a cursor when they are equal.
    pub selection: (usize, usize),
    pub at_end: bool,
}

impl Active {
    pub fn cursor(&self) -> usize {
        self.selection.1
    }
}

/// Where the cursor goes after an edit: a line and column (bytes) of the note, or the new line at
/// the end.
#[derive(Clone, Copy, Debug)]
enum Cursor {
    At(usize, usize),
    End,
}

/// The note being edited. See the module documentation.
pub struct Document {
    blocks: Vec<Block>,
    active: Option<Active>,
    /// Whether the note's last line ends with a newline; an edited note always does.
    final_newline: bool,
    /// The text as loaded: [`Document::current_text`] returns it unchanged until something is edited.
    loaded: String,
    next_id: u64,
    undo: VecDeque<String>,
    redo: Vec<String>,
    /// The text as of the last recorded change; what the next change pushes onto the undo stack.
    last_text: String,
    last_typed_at: u64,
    typing: bool,
    /// Set by every change of the text; the window takes it to schedule a save.
    changed: bool,
    clock: Box<dyn Fn() -> u64>,
}

impl Document {
    pub fn new(text: &str) -> Self {
        Self::with_clock(text, Box::new(now_ms))
    }

    pub fn with_clock(text: &str, clock: Box<dyn Fn() -> u64>) -> Self {
        let mut d = Document {
            blocks: Vec::new(),
            active: None,
            final_newline: true,
            loaded: String::new(),
            next_id: 1,
            undo: VecDeque::new(),
            redo: Vec::new(),
            last_text: String::new(),
            last_typed_at: 0,
            typing: false,
            changed: false,
            clock,
        };
        d.load(text);
        d
    }

    /// A document of blocks already read, for one edit of a text whose lines all have a block (see `live.rs`).
    pub fn from_blocks(blocks: Vec<Block>) -> Self {
        let mut d = Document::new("");
        d.blocks = d.with_ids(blocks, &[]);
        d
    }

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    pub fn active(&self) -> Option<&Active> {
        self.active.as_ref()
    }

    /// The note text, without what is being typed in the active block.
    pub fn doc(&self) -> String {
        md::join(&self.blocks, self.final_newline)
    }

    /// Whether the text changed since the last call.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Loads a fresh document (opening a note, or a newer version from disk); history starts over.
    pub fn load(&mut self, text: &str) {
        self.active = None;
        self.loaded = text.to_string();
        self.read(text);
        self.undo.clear();
        self.redo.clear();
        self.last_text = self.current_text();
        self.typing = false;
    }

    /// Replaces the whole document, e.g. when leaving the Markdown source editor.
    pub fn set_doc(&mut self, text: &str) {
        self.active = None;
        self.read(text);
        self.record_change();
    }

    fn read(&mut self, text: &str) {
        self.final_newline = text.is_empty() || text.ends_with('\n');
        let previous = std::mem::take(&mut self.blocks);
        self.blocks = self.with_ids(md::parse(text), &previous);
    }

    /// The note text including what is typed in the active block. Until something is edited this
    /// is exactly the text as loaded; an edited note is saved without blank lines at its end.
    pub fn current_text(&self) -> String {
        let folded = self.active.as_ref().and_then(|a| self.folded_peek(a));
        let text = md::join(folded.as_deref().unwrap_or(&self.blocks), self.final_newline);
        if text == self.loaded {
            return text;
        }
        let mut lines = md::lines(&text);
        while lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.pop();
        }
        if lines.is_empty() { String::new() } else { lines.join("\n") + "\n" }
    }

    // ---- the active block's text, as the window's text field changes it ----------------------

    /// What the active block's field holds now. Call [`Document::on_typed`] after typing.
    pub fn set_active_text(&mut self, text: &str, selection: (usize, usize)) {
        if let Some(a) = self.active.as_mut() {
            a.text = text.to_string();
            a.selection = (floor(text, selection.0.min(selection.1)), floor(text, selection.0.max(selection.1)));
        }
    }

    /// Moves the cursor or selection of the active block, without changing its text.
    pub fn set_active_selection(&mut self, selection: (usize, usize)) {
        if let Some(a) = self.active.as_mut() {
            let t = &a.text;
            a.selection = (floor(t, selection.0.min(selection.1)), floor(t, selection.0.max(selection.1)));
        }
    }

    // ---- undo / redo ------------------------------------------------------------------------

    /// Called on every keystroke in the active block, so typing becomes undoable in groups.
    pub fn on_typed(&mut self) {
        self.record(true);
        self.changed = true;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Records an undo step and marks the text changed.
    fn record_change(&mut self) {
        self.record(false);
        self.changed = true;
    }

    fn record(&mut self, typed_now: bool) {
        let text = self.current_text();
        if text == self.last_text {
            return;
        }
        let now = (self.clock)();
        let continues = typed_now && self.typing && now.saturating_sub(self.last_typed_at) < TYPING_GROUP_MS;
        if !continues {
            self.undo.push_back(std::mem::take(&mut self.last_text));
            while self.undo.len() > HISTORY_LIMIT {
                self.undo.pop_front();
            }
            self.redo.clear();
        }
        self.last_text = text;
        self.typing = typed_now;
        self.last_typed_at = now;
    }

    pub fn undo(&mut self) {
        let Some(target) = self.undo.pop_back() else { return };
        self.redo.push(self.current_text());
        self.restore(target);
    }

    pub fn redo(&mut self) {
        let Some(target) = self.redo.pop() else { return };
        self.undo.push_back(self.current_text());
        self.restore(target);
    }

    /// Puts `text` in place and the cursor where it first differs from what was there.
    fn restore(&mut self, text: String) {
        let current = self.current_text();
        let common: usize =
            current.chars().zip(text.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
        let at = common.min(text.trim_end_matches('\n').len());
        self.active = None;
        self.read(&text);
        self.typing = false;
        self.changed = true;
        let line = text[..at].matches('\n').count();
        let column = at - text[..at].rfind('\n').map_or(0, |p| p + 1);
        self.last_text = text;
        self.place_cursor(Cursor::At(line, column));
    }

    // ---- activation -------------------------------------------------------------------------

    /// Makes block `id` editable with the cursor at `offset` within its source.
    pub fn activate(&mut self, id: u64, offset: usize) {
        if self.active.as_ref().is_some_and(|a| !a.at_end && a.id == id) {
            return;
        }
        self.commit();
        if let Some(index) = self.blocks.iter().position(|b| b.id == id) {
            self.activate_existing(index, offset);
        }
    }

    fn activate_existing(&mut self, index: usize, offset: usize) {
        let b = &self.blocks[index];
        let text = if b.kind == BlockKind::Empty { String::new() } else { b.source.clone() };
        let o = floor(&text, offset);
        self.active =
            Some(Active { index, id: b.id, kind: b.kind, level: b.level, text, selection: (o, o), at_end: false });
    }

    /// A click below the last block: the cursor goes to a new line at the end of the note.
    pub fn activate_at_end(&mut self) {
        if self.active.as_ref().is_some_and(|a| a.at_end) {
            return;
        }
        self.commit();
        self.open_end();
    }

    /// Makes the note's first block editable with the text of its `# Title` selected, so typing
    /// replaces it (a new note's placeholder title). False, and nothing changes, when the note
    /// doesn't start with a one-line level-1 heading.
    pub fn select_title(&mut self) -> bool {
        self.commit();
        let Some(index) = self.blocks.iter().position(|b| b.kind != BlockKind::Empty) else { return false };
        let b = &self.blocks[index];
        if b.kind != BlockKind::Heading || b.level != 1 {
            return false;
        }
        let Some(title) = ATX_TITLE.captures(&b.source).and_then(|c| c.get(1)) else { return false };
        self.active = Some(Active {
            index,
            id: b.id,
            kind: b.kind,
            level: b.level,
            text: b.source.clone(),
            selection: (title.start(), title.end()),
            at_end: false,
        });
        true
    }

    fn open_end(&mut self) {
        let id = self.new_id();
        self.active = Some(Active {
            index: self.blocks.len(),
            id,
            kind: BlockKind::Paragraph,
            level: 0,
            text: String::new(),
            selection: (0, 0),
            at_end: true,
        });
    }

    /// Writes the active block back into the document and leaves edit mode.
    pub fn commit(&mut self) {
        let Some(a) = self.active.clone() else { return };
        match self.folded(&a) {
            None => self.active = None,
            Some(edited) => self.adopt(edited, None),
        }
    }

    /// The blocks with the active block's text written in, or `None` when that changes nothing.
    fn folded(&mut self, a: &Active) -> Option<Vec<Block>> {
        let text = a.text.as_str();
        let mut list = self.blocks.clone();
        if a.at_end || a.kind == BlockKind::Empty {
            // Nothing typed (or only spaces): the empty line stays as it was.
            if is_blank(text) {
                return None;
            }
            let (at, separator) = self.take_slot(&mut list, a);
            list.insert(at, written(text, separator, a.id));
        } else if text == list[a.index].source {
            return None;
        } else if is_blank(text) {
            // A block emptied out leaves one empty line behind.
            self.replace_with_empty(&mut list, a.index);
        } else {
            list[a.index].source = close_fence(text);
        }
        Some(list)
    }

    /// [`Document::folded`] without taking ids, for reading the current text.
    fn folded_peek(&self, a: &Active) -> Option<Vec<Block>> {
        let mut copy = Document {
            blocks: self.blocks.clone(),
            active: None,
            final_newline: self.final_newline,
            loaded: String::new(),
            next_id: self.next_id,
            undo: VecDeque::new(),
            redo: Vec::new(),
            last_text: String::new(),
            last_typed_at: 0,
            typing: false,
            changed: false,
            clock: Box::new(|| 0),
        };
        copy.folded(a)
    }

    // ---- Enter ------------------------------------------------------------------------------

    /// Enter in a paragraph, heading, image or empty line. At the start of the block an empty line
    /// opens above and the cursor stays on the text (Typora); at the end an empty line opens
    /// directly below; in the middle the text after the cursor becomes a new block. A line opening
    /// a code fence gets its closing fence, with the cursor on the line between them.
    pub fn split_active(&mut self, cursor: usize) {
        let Some(a) = self.active.clone() else { return };
        let text = a.text.as_str();
        let at = floor(text, cursor);
        let before = text[..at].trim_end();
        let after = text[at..].trim_start();
        let mut list = self.blocks.clone();

        if is_blank(text) {
            // Enter on an empty line adds another one and moves down to it. (A block whose text was
            // deleted is an empty line by now.)
            let target = if a.at_end {
                let n = list.len();
                self.insert_empty(&mut list, n);
                Cursor::End
            } else if a.kind == BlockKind::Empty {
                let i = self.insert_empty(&mut list, a.index + 1);
                cursor_at(&list, i, 0)
            } else {
                let r = self.replace_with_empty(&mut list, a.index);
                let i = self.insert_empty(&mut list, r + 1);
                cursor_at(&list, i, 0)
            };
            self.adopt(list, Some(target));
            return;
        }

        let (i, separator) = self.take_slot(&mut list, &a);
        let fence = if after.is_empty() { md::unclosed_fence(before) } else { None };
        let target = if let Some(fence) = fence {
            list.insert(i, written(&format!("{before}\n\n{fence}"), separator, a.id));
            cursor_at(&list, i, before.len() + 1)
        } else if before.is_empty() {
            list.insert(i, written(after, separator, a.id));
            let j = self.insert_empty(&mut list, i);
            cursor_at(&list, j + 1, 0)
        } else if after.is_empty() {
            list.insert(i, written(before, separator, a.id));
            self.open_line_below(&mut list, i)
        } else {
            let id = self.new_id();
            list.insert(i, written(before, Some(String::new()), a.id));
            list.insert(i + 1, written(after, separator, id));
            cursor_at(&list, i + 1, 0)
        };
        self.adopt(list, Some(target));
    }

    /// Enter after the closing fence of a code block (or the `$$` of a formula): the block stays as
    /// it is and the cursor goes to a new line below it.
    pub fn exit_active(&mut self) {
        let Some(a) = self.active.clone() else { return };
        if a.at_end || a.kind == BlockKind::Empty || is_blank(&a.text) {
            self.split_active(a.text.len());
            return;
        }
        let mut list = self.blocks.clone();
        if a.text != list[a.index].source {
            list[a.index].source = close_fence(&a.text);
        }
        let target = self.open_line_below(&mut list, a.index);
        self.adopt(list, Some(target));
    }

    /// Enter on an empty list item (the line `line_start..line_end` of the text): drop the bullet
    /// and leave the list there.
    pub fn leave_list_active(&mut self, line_start: usize, line_end: usize) {
        let Some(a) = self.active.clone() else { return };
        if a.at_end || a.kind == BlockKind::Empty {
            return;
        }
        let text = a.text.as_str();
        let kept = text[..floor(text, line_start)].trim_end();
        let rest = text[floor(text, line_end)..].trim_start_matches('\n');
        let mut list = self.blocks.clone();
        let i = a.index;
        let separator = list[i].separator.clone();
        let target = if kept.is_empty() && rest.is_empty() {
            // The list was a single empty item: it turns into an empty line.
            let r = self.replace_with_empty(&mut list, i);
            cursor_at(&list, r, 0)
        } else if kept.is_empty() {
            // The first item was empty: an empty line above the rest of the list.
            list[i].source = rest.to_string();
            let j = self.insert_empty(&mut list, i);
            cursor_at(&list, j, 0)
        } else {
            // Otherwise the list ends with the item above, and an empty line opens below it.
            list[i].source = kept.to_string();
            list[i].separator = if rest.is_empty() { separator.clone() } else { Some(String::new()) };
            if !rest.is_empty() {
                let mut tail = list[i].clone();
                tail.source = rest.to_string();
                tail.separator = separator;
                tail.id = self.new_id();
                list.insert(i + 1, tail);
            }
            self.open_line_below(&mut list, i)
        };
        self.adopt(list, Some(target));
    }

    // ---- Backspace --------------------------------------------------------------------------

    /// Backspace in an empty active line removes that line and puts the cursor on the line directly
    /// above, which may itself be another blank line, not the nearest text.
    pub fn delete_empty_active(&mut self) {
        let Some(a) = self.active.clone() else { return };
        if a.text.is_empty() {
            self.remove_line(&a);
        }
    }

    fn remove_line(&mut self, a: &Active) {
        let mut list = self.blocks.clone();
        if a.at_end {
            // The new line at the end sits below any empty lines there: eat one and stay at the end.
            if list.last().is_some_and(|b| b.kind == BlockKind::Empty) {
                list.pop();
                self.adopt(list, Some(Cursor::End));
            } else if let Some(last) = list.last() {
                let len = last.source.len();
                self.activate_existing(list.len() - 1, len);
            }
            return;
        }
        self.remove_block(&mut list, a.index);
        let target = if a.index > 0 {
            let len = list[a.index - 1].source.len();
            cursor_at(&list, a.index - 1, len)
        } else if !list.is_empty() {
            cursor_at(&list, 0, 0)
        } else {
            Cursor::End
        };
        self.adopt(list, Some(target));
    }

    /// Backspace at the very start of the active block. An empty line is removed
    /// ([`Document::delete_empty_active`]); otherwise the block joins the one above: a blank line
    /// above disappears, text-like blocks (paragraph, heading, list, quote) take the text in, and
    /// anything else (formula, code, image, table, rule) just receives the cursor at its end.
    pub fn join_with_previous(&mut self) {
        let Some(a) = self.active.clone() else { return };
        let empty_line = a.at_end || a.kind == BlockKind::Empty;
        if a.text.is_empty() || (empty_line && is_blank(&a.text)) {
            self.remove_line(&a);
            return;
        }
        if a.index == 0 {
            return;
        }
        let mut list = self.blocks.clone();
        let i = if empty_line {
            // Text typed on an empty line is a block in the making: write it in, then join that.
            let (at, separator) = self.take_slot(&mut list, &a);
            list.insert(at, written(&a.text, separator, a.id));
            at
        } else {
            if a.text != list[a.index].source {
                list[a.index].source = close_fence(&a.text);
            }
            a.index
        };
        let current = list[i].clone();
        let prev = list[i - 1].clone();
        let target = match prev.kind {
            BlockKind::Empty => {
                list.remove(i - 1);
                cursor_at(&list, i - 1, 0)
            }
            BlockKind::Paragraph | BlockKind::Heading | BlockKind::List | BlockKind::Quote | BlockKind::Alert => {
                list[i - 1].source = prev.source.clone() + &current.source;
                list[i - 1].separator = current.separator;
                list.remove(i);
                cursor_at(&list, i - 1, prev.source.len())
            }
            _ => cursor_at(&list, i - 1, prev.source.len()),
        };
        self.adopt(list, Some(target));
    }

    // ---- other edits ------------------------------------------------------------------------

    /// Flips a `[ ]`/`[x]` in block `id` at `offset` without opening the block for editing.
    pub fn toggle_checkbox(&mut self, id: u64, offset: usize) {
        self.commit();
        let Some(i) = self.blocks.iter().position(|b| b.id == id) else { return };
        let Some(source) = render::toggle_task(&self.blocks[i].source, offset) else { return };
        let mut list = self.blocks.clone();
        list[i].source = source;
        self.adopt(list, None);
    }

    /// Inserts Markdown at the cursor of the active block, or as a new block at the end.
    pub fn insert_at_cursor(&mut self, markdown: &str) {
        if let Some(a) = self.active.as_mut() {
            let (s, e) = a.selection;
            a.text.replace_range(s..e, markdown);
            let at = s + markdown.len();
            a.selection = (at, at);
            self.record_change();
        } else {
            let mut list = self.blocks.clone();
            let n = list.len();
            separate_before(&mut list, n);
            let id = self.new_id();
            list.push(written(markdown, None, id));
            self.adopt(list, None);
        }
    }

    // ---- applying an edit -------------------------------------------------------------------

    /// Makes `edited` the document. It is joined to text and read back by the parser, so the
    /// blocks are always exactly what the text means (a fence left open, a paragraph that runs on,
    /// ...); then the cursor goes to `cursor`, if given, and the change is recorded.
    fn adopt(&mut self, edited: Vec<Block>, cursor: Option<Cursor>) {
        self.active = None;
        self.final_newline = true;
        self.blocks = self.with_ids(md::parse(&md::join(&edited, true)), &edited);
        if let Some(c) = cursor {
            self.place_cursor(c);
        }
        self.record_change();
    }

    /// Activates the block holding `cursor`. A separator is not a line of its own on screen, so a
    /// cursor on one goes to the end of its block; past the last line it is the new line at the end.
    fn place_cursor(&mut self, cursor: Cursor) {
        if let Cursor::At(target, column) = cursor {
            let mut line = 0;
            for i in 0..self.blocks.len() {
                let source = &self.blocks[i].source;
                let lines: Vec<&str> = source.split('\n').collect();
                let k = target - line;
                if k < lines.len() {
                    let offset: usize =
                        lines[..k].iter().map(|l| l.len() + 1).sum::<usize>() + column.min(lines[k].len());
                    self.activate_existing(i, offset);
                    return;
                }
                line += lines.len();
                if self.blocks[i].separator.is_some() {
                    if target == line {
                        let len = source.len();
                        self.activate_existing(i, len);
                        return;
                    }
                    line += 1;
                }
            }
        }
        self.open_end();
    }

    /// Gives the blocks read back from the parser the ids of the blocks they come from, so the
    /// window keeps its widgets (and loaded pictures) across edits: unchanged blocks at the start
    /// and the end keep theirs, the changed ones in between take over the old ids in order.
    fn with_ids(&mut self, parsed: Vec<Block>, previous: &[Block]) -> Vec<Block> {
        let mut head = 0;
        while head < parsed.len() && head < previous.len() && parsed[head].same_as(&previous[head]) {
            head += 1;
        }
        let mut tail = 0;
        while tail < parsed.len() - head
            && tail < previous.len() - head
            && parsed[parsed.len() - 1 - tail].same_as(&previous[previous.len() - 1 - tail])
        {
            tail += 1;
        }
        let n = parsed.len();
        parsed
            .into_iter()
            .enumerate()
            .map(|(i, mut b)| {
                let old = if i < head {
                    previous.get(i)
                } else if i >= n - tail {
                    previous.get(previous.len() - (n - i))
                } else if i < previous.len() - tail {
                    previous.get(i)
                } else {
                    None
                };
                b.id = match old.map(|o| o.id) {
                    Some(id) if id != 0 => id,
                    _ => self.new_id(),
                };
                b
            })
            .collect()
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id - 1
    }

    // ---- list operations that keep blank lines meaningful -----------------------------------
    // One blank line after a block only separates it from what follows (Block::separator); an
    // empty line shows when there is a blank line beyond that. Blocks can also follow each other
    // with no blank line between (a heading right above its text). These operations keep that
    // consistent, so an edit shows exactly the empty lines it means to.

    /// Inserts an empty line at `index` and returns `index`.
    fn insert_empty(&mut self, list: &mut Vec<Block>, index: usize) -> usize {
        // Right below a block without a separator the new line would just become that separator.
        separate_before(list, index);
        let mut b = Block::new(BlockKind::Empty, "");
        b.id = self.new_id();
        list.insert(index, b);
        index
    }

    /// Removes block `index`. A block right above it takes over its separator, so the blocks around
    /// it stay apart.
    fn remove_block(&mut self, list: &mut Vec<Block>, index: usize) {
        let removed = list.remove(index);
        if removed.kind == BlockKind::Empty || index == list.len() || index == 0 {
            return;
        }
        let prev = &mut list[index - 1];
        if prev.kind != BlockKind::Empty && prev.separator.is_none() {
            prev.separator = Some(removed.separator.unwrap_or_default());
        }
    }

    /// Replaces block `index` with one empty line; returns `index`.
    fn replace_with_empty(&mut self, list: &mut Vec<Block>, index: usize) -> usize {
        self.remove_block(list, index);
        self.insert_empty(list, index)
    }

    /// Takes the active block out of the list so text can be written in its place, and returns
    /// where that text goes and the separator its last block gets: a block keeps its own. Text
    /// typed on an empty line gets a blank line after it, so the lines below stay where they are;
    /// text typed at the end goes after a blank line.
    fn take_slot(&mut self, list: &mut Vec<Block>, a: &Active) -> (usize, Option<String>) {
        if a.at_end {
            let n = list.len();
            separate_before(list, n);
            (n, None)
        } else if a.kind == BlockKind::Empty {
            list.remove(a.index);
            (a.index, Some(String::new()))
        } else {
            (a.index, list.remove(a.index).separator)
        }
    }

    /// Opens an empty line directly below block `index` of `list`; below the last block, the new
    /// line at the end.
    fn open_line_below(&mut self, list: &mut Vec<Block>, index: usize) -> Cursor {
        if index + 1 == list.len() {
            Cursor::End
        } else {
            let i = self.insert_empty(list, index + 1);
            cursor_at(list, i, 0)
        }
    }
}

/// Gives the block before `index` a separator if it has none, so what follows it starts after a
/// blank line.
fn separate_before(list: &mut [Block], index: usize) {
    if index == 0 {
        return;
    }
    let prev = &mut list[index - 1];
    if prev.kind != BlockKind::Empty && prev.separator.is_none() {
        prev.separator = Some(String::new());
    }
}

/// The cursor at `offset` in the source of block `index` of `list`.
fn cursor_at(list: &[Block], index: usize, offset: usize) -> Cursor {
    let source = &list[index].source;
    let o = floor(source, offset);
    let first_line: usize = list[..index].iter().map(Block::line_count).sum();
    let before = &source[..o];
    Cursor::At(first_line + before.matches('\n').count(), o - before.rfind('\n').map_or(0, |p| p + 1))
}

/// New text for the list; the parser decides what kind of block it is when the edit is adopted.
fn written(source: &str, separator: Option<String>, id: u64) -> Block {
    Block { kind: BlockKind::Paragraph, source: close_fence(source), level: 0, separator, id }
}

/// `text` with a code fence it leaves open closed, so it cannot swallow the blocks below it.
fn close_fence(text: &str) -> String {
    match md::unclosed_fence(text) {
        Some(fence) => format!("{}\n{}", text.trim_end_matches('\n'), fence),
        None => text.to_string(),
    }
}

fn is_blank(text: &str) -> bool {
    text.trim().is_empty()
}

/// `offset` within `text`, moved back to a character boundary.
pub fn floor(text: &str, offset: usize) -> usize {
    let mut o = offset.min(text.len());
    while !text.is_char_boundary(o) {
        o -= 1;
    }
    o
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// `# Title`: group 1 is the title text, without the spaces around it.
static ATX_TITLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#[ \t]+(\S(?:.*\S)?)[ \t]*$").unwrap());

// ---- Enter ----------------------------------------------------------------------------------

/// What Enter does in the active block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnterAction {
    /// Split the block at the cursor ([`Document::split_active`]).
    Split,
    /// Enter on an empty list item, the line `start..end`: leave the list
    /// ([`Document::leave_list_active`]).
    LeaveList(usize, usize),
    /// A newline followed by this prefix, continuing a list item or a quote.
    Continue(String),
    /// Continue below the block, which stays as it is ([`Document::exit_active`]).
    Exit,
    /// Just a newline inside the block.
    Newline,
}

static LIST_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\s*)([-*+]|\d+[.)])\s+(\[[ xX]\]\s+)?(.*)$").unwrap());

/// What Enter pressed at `at` in `text` (the block's source) does: paragraphs and headings split
/// into a new block; list items continue the list (or leave it when the item is empty); quotes
/// continue the quote; code keeps plain newlines, except after the closing fence (or a formula's
/// closing `$$`), where Enter continues below the block.
pub fn enter_action(kind: BlockKind, text: &str, at: usize) -> EnterAction {
    let at = floor(text, at);
    match kind {
        BlockKind::Paragraph | BlockKind::Heading | BlockKind::Image | BlockKind::Empty => EnterAction::Split,
        BlockKind::List => {
            let line_start = text[..at].rfind('\n').map_or(0, |p| p + 1);
            let Some(m) = LIST_LINE.captures(&text[line_start..at]) else { return EnterAction::Newline };
            let (indent, bullet, checkbox, content) = (&m[1], &m[2], m.get(3).is_some(), &m[4]);
            if is_blank(content) {
                return EnterAction::LeaveList(line_start, at);
            }
            let (number, mark) = bullet.split_at(bullet.len() - 1);
            let next = match number.parse::<u64>() {
                Ok(n) => format!("{}{mark}", n + 1),
                Err(_) => bullet.to_string(),
            };
            EnterAction::Continue(format!("{indent}{next} {}", if checkbox { "[ ] " } else { "" }))
        }
        BlockKind::Quote | BlockKind::Alert => EnterAction::Continue("> ".into()),
        BlockKind::Code | BlockKind::Math => {
            if at == text.len() && (kind == BlockKind::Math || md::is_closed_fence(text)) {
                EnterAction::Exit
            } else {
                EnterAction::Newline
            }
        }
        _ => EnterAction::Newline,
    }
}

// ---- clicking into a rendered block ---------------------------------------------------------

/// Where in `source` the character at `index` (bytes) of `shown`, a piece of the block's rendered
/// text (one label: a paragraph, a list item, a table cell), is. The rendered text is the source
/// without its Markdown syntax, so its words appear in the source in the same order: they are
/// matched where they fit most tightly (preferring whole lines, so a list item isn't found inside
/// an earlier one), and the click is followed into the matching word.
pub fn locate(source: &str, shown: &str, index: usize) -> usize {
    let words: Vec<(usize, &str)> = WORD.find_iter(shown).map(|m| (m.start(), m.as_str())).collect();
    let Some(&(_, first)) = words.first() else { return source.len() };
    let mut best: Option<((bool, usize), Vec<usize>)> = None;
    for (start, _) in source.match_indices(first) {
        let mut hits = Vec::with_capacity(words.len());
        let mut pos = start;
        for (_, w) in &words {
            let Some(at) = source[pos..].find(w) else { break };
            hits.push(pos + at);
            pos += at + w.len();
        }
        if hits.len() < words.len() {
            continue;
        }
        let line_start = source[..start].rfind('\n').map_or(0, |p| p + 1);
        let line_end = source[pos..].find('\n').map_or(source.len(), |p| pos + p);
        let whole_lines = !WORD.is_match(&source[line_start..start]) && !WORD.is_match(&source[pos..line_end]);
        let key = (!whole_lines, pos - start);
        if best.as_ref().is_none_or(|(k, _)| key < *k) {
            best = Some((key, hits));
        }
    }
    let Some((_, hits)) = best else { return source.len() };
    for (k, &(start, w)) in words.iter().enumerate() {
        if index < start {
            // A click before a word (on a space or a bullet): after the word before it.
            return if k == 0 { hits[0] } else { hits[k - 1] + words[k - 1].1.len() };
        }
        if index < start + w.len() {
            return hits[k] + floor(w, index - start);
        }
    }
    let (k, w) = (hits.len() - 1, words[words.len() - 1].1);
    hits[k] + w.len()
}

static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]+").unwrap());

#[cfg(test)]
mod tests;
