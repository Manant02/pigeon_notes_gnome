//! Undo and redo for the open note, as text edits: it spans everything that changes the text,
//! whether typed, done by a command or in a table cell. Quick typing undoes in groups.

use crate::live::Edit;
use std::collections::VecDeque;

/// Keystrokes closer together than this (ms) undo as one step.
const GROUP_MS: u64 = 1_000;
const LIMIT: usize = 500;

struct Step {
    /// From the older text to the newer one, and back.
    redo: Edit,
    undo: Edit,
}

/// Keystrokes that are still being added to one step: the text and selection from before them.
struct Group {
    text: String,
    selection: (usize, usize),
    last: u64,
}

#[derive(Default)]
pub struct History {
    done: VecDeque<Step>,
    undone: Vec<Step>,
    typing: Option<Group>,
}

impl History {
    pub fn clear(&mut self) {
        *self = History::default();
    }

    /// Ends the group being typed: moving the cursor starts a new step.
    pub fn close_group(&mut self) {
        self.typing = None;
    }

    /// Records the change from `old` to `new`, with the selections before and after it. `typed`: a
    /// keystroke, which joins the ones right before it.
    pub fn record(&mut self, old: (&str, (usize, usize)), new: (&str, (usize, usize)), typed: bool, now: u64) {
        if old.0 == new.0 {
            return;
        }
        self.undone.clear();
        let group = self.typing.take().filter(|g| typed && now.saturating_sub(g.last) < GROUP_MS);
        let (text, selection) = match group {
            Some(g) => {
                self.done.pop_back();
                (g.text, g.selection)
            }
            None => (old.0.to_string(), old.1),
        };
        // A word at a time: a space ends the group it is typed in.
        let word_ended = Edit::between(old.0, new.0, new.1).text.ends_with(char::is_whitespace);
        if text != new.0 {
            let redo = Edit::between(&text, new.0, new.1);
            let undo = Edit {
                start: redo.start,
                end: redo.start + redo.text.len(),
                text: text[redo.start..redo.end].to_string(),
                selection,
            };
            self.done.push_back(Step { redo, undo });
            if self.done.len() > LIMIT {
                self.done.pop_front();
            }
            self.typing = (typed && !word_ended).then_some(Group { text, selection, last: now });
        }
    }

    /// The edit that takes the last step back, which is then what [`History::redo`] does again.
    pub fn undo(&mut self) -> Option<Edit> {
        self.typing = None;
        let step = self.done.pop_back()?;
        let edit = step.undo.clone();
        self.undone.push(step);
        Some(edit)
    }

    pub fn redo(&mut self) -> Option<Edit> {
        self.typing = None;
        let step = self.undone.pop()?;
        let edit = step.redo.clone();
        self.done.push_back(step);
        Some(edit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Text {
        text: String,
        at: usize,
        history: History,
        now: u64,
    }

    impl Text {
        fn new(text: &str) -> Text {
            Text { text: text.into(), at: text.len(), history: History::default(), now: 0 }
        }

        fn set(&mut self, new: &str, at: usize, typed: bool) {
            self.now += 100;
            self.history.record((&self.text, (self.at, self.at)), (new, (at, at)), typed, self.now);
            (self.text, self.at) = (new.into(), at);
        }

        fn typed(&mut self, s: &str) {
            for c in s.chars() {
                let new = format!("{}{c}{}", &self.text[..self.at], &self.text[self.at..]);
                self.set(&new, self.at + c.len_utf8(), true);
            }
        }

        fn backspace(&mut self) {
            let n = self.text[..self.at].chars().next_back().unwrap().len_utf8();
            let new = format!("{}{}", &self.text[..self.at - n], &self.text[self.at..]);
            self.set(&new, self.at - n, true);
        }

        fn undo(&mut self) -> &str {
            if let Some(e) = self.history.undo() {
                self.text = e.apply(&self.text);
                self.at = e.selection.0;
            }
            &self.text
        }

        fn redo(&mut self) -> &str {
            if let Some(e) = self.history.redo() {
                self.text = e.apply(&self.text);
                self.at = e.selection.0;
            }
            &self.text
        }
    }

    #[test]
    fn typing_undoes_word_by_word() {
        let mut t = Text::new("");
        t.typed("héllo wörld");
        assert_eq!(t.undo(), "héllo ");
        assert_eq!(t.undo(), "");
        assert_eq!(t.redo(), "héllo ");
        assert_eq!(t.redo(), "héllo wörld");
        assert_eq!(t.at, t.text.len());
        assert_eq!(t.redo(), "héllo wörld");
    }

    #[test]
    fn a_pause_a_move_or_a_command_starts_a_new_step() {
        let mut t = Text::new("");
        t.typed("ab");
        t.now += 5000;
        t.typed("c");
        t.history.close_group();
        t.typed("d");
        t.set("**abcd**", 8, false);
        assert_eq!(t.undo(), "abcd");
        assert_eq!(t.undo(), "abc");
        assert_eq!(t.undo(), "ab");
        assert_eq!(t.undo(), "");
        t.redo();
        t.typed("x");
        assert_eq!(t.redo(), "abx", "a new change ends what could be redone");
    }

    #[test]
    fn deleting_groups_too() {
        let mut t = Text::new("some words");
        for _ in 0..5 {
            t.backspace();
        }
        assert_eq!(t.text, "some ");
        assert_eq!(t.undo(), "some words");
        assert_eq!(t.redo(), "some ");
        let mut t = Text::new("a");
        t.typed("bcd");
        t.backspace();
        t.typed("e");
        assert_eq!(t.text, "abce");
        assert_eq!(t.undo(), "a");
        assert_eq!(t.redo(), "abce");
    }
}
