//! The open note in the live editor (`live/`), with the bar to find and replace text in it, and
//! what the window needs to load it and save it.

use crate::live::LiveView;
use gtk::prelude::*;
use gtk::{gdk, glib};
use pigeon_core::commands::find_all;
use pigeon_core::live::{Edit, pieces};
use pigeon_core::markdown::Block;
use pigeon_core::note_text;
use pigeon_core::store::Store;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub struct Editor {
    /// The find bar and the note below it: what the window shows.
    pub widget: gtk::Box,
    view: LiveView,
    /// The note as it was loaded, to give back unless it is changed.
    loaded: RefCell<String>,
    /// The view couldn't take the text as it is: it is shown, but never saved.
    read_only: Cell<bool>,
    find_bar: gtk::Revealer,
    find_entry: gtk::SearchEntry,
    replace_entry: gtk::Entry,
    replace_row: gtk::Box,
    count: gtk::Label,
    exact: gtk::ToggleButton,
    found: RefCell<Vec<(usize, usize)>>,
    current: Cell<usize>,
}

/// The text the view shows for a note: without its final newline, and with plain line breaks.
fn shown(text: &str) -> String {
    let text = if dos(text) { text.replace("\r\n", "\n") } else { text.to_string() };
    text.strip_suffix('\n').map(str::to_string).unwrap_or(text)
}

/// Whether every line ends the way Windows programs end them.
fn dos(text: &str) -> bool {
    text.contains("\r\n") && text.matches('\n').count() == text.matches("\r\n").count()
}

/// What to save for the view's text: the note as it was if nothing changed, else the text with one
/// newline at its end and the line endings the note had.
fn to_save(view: &str, loaded: &str) -> String {
    if view == shown(loaded) {
        return loaded.to_string();
    }
    let text = format!("{}\n", view.trim_end_matches('\n'));
    if dos(loaded) { text.replace('\n', "\r\n") } else { text }
}

impl Editor {
    pub fn new(on_link: Rc<dyn Fn(&str)>, on_changed: Rc<dyn Fn()>, on_message: Rc<dyn Fn(&str)>) -> Rc<Editor> {
        let icon = |name: &str, tip: &str| {
            let b = gtk::Button::builder().icon_name(name).tooltip_text(tip).focus_on_click(false).build();
            b.add_css_class("flat");
            b
        };
        let find_entry = gtk::SearchEntry::builder().placeholder_text("Find in note").hexpand(true).build();
        let count = gtk::Label::new(None);
        count.add_css_class("dim-label");
        count.add_css_class("caption");
        let exact = gtk::ToggleButton::builder().label("Aa").tooltip_text("Match Case").focus_on_click(false).build();
        exact.add_css_class("flat");
        let previous = icon("go-up-symbolic", "Previous Match");
        let next = icon("go-down-symbolic", "Next Match");
        let close = icon("window-close-symbolic", "Close");
        let find_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        find_row.append(&find_entry);
        find_row.append(&count);
        for w in [exact.upcast_ref::<gtk::Widget>(), previous.upcast_ref(), next.upcast_ref(), close.upcast_ref()] {
            find_row.append(w);
        }
        let replace_entry = gtk::Entry::builder().placeholder_text("Replace with").hexpand(true).build();
        let replace_one = gtk::Button::builder().label("Replace").focus_on_click(false).build();
        let replace_all = gtk::Button::builder().label("Replace All").focus_on_click(false).build();
        let replace_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        for w in [replace_entry.upcast_ref::<gtk::Widget>(), replace_one.upcast_ref(), replace_all.upcast_ref()] {
            replace_row.append(w);
        }
        let bar = gtk::Box::new(gtk::Orientation::Vertical, 6);
        bar.add_css_class("find-bar");
        bar.append(&find_row);
        bar.append(&replace_row);
        let clamp = adw::Clamp::builder().maximum_size(760).child(&bar).build();
        let find_bar = gtk::Revealer::builder().child(&clamp).build();

        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let editor = Rc::new_cyclic(|weak: &std::rc::Weak<Editor>| {
            let weak = weak.clone();
            let changed: Rc<dyn Fn()> = Rc::new(move || {
                if let Some(e) = weak.upgrade()
                    && e.find_bar.reveals_child()
                {
                    e.search(false);
                }
                on_changed();
            });
            Editor {
                widget: widget.clone(),
                view: LiveView::new(on_link, changed, on_message),
                loaded: RefCell::default(),
                read_only: Cell::new(false),
                find_bar: find_bar.clone(),
                find_entry,
                replace_entry,
                replace_row,
                count,
                exact,
                found: RefCell::default(),
                current: Cell::new(0),
            }
        });
        let scroll = gtk::ScrolledWindow::builder()
            .child(&editor.view)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        widget.append(&find_bar);
        widget.append(&scroll);

        let on = |f: fn(&Editor)| {
            let e = Rc::downgrade(&editor);
            move || {
                if let Some(e) = e.upgrade() {
                    f(&e);
                }
            }
        };
        let f = on(|e| e.search(true));
        editor.find_entry.connect_search_changed(move |_| f());
        let f = on(|e| e.search(true));
        editor.exact.connect_toggled(move |_| f());
        let f = on(|e| e.go(1));
        editor.find_entry.connect_activate(move |_| f());
        let f = on(|e| e.go(1));
        editor.find_entry.connect_next_match(move |_| f());
        let f = on(|e| e.go(-1));
        editor.find_entry.connect_previous_match(move |_| f());
        let f = on(|e| e.go(-1));
        previous.connect_clicked(move |_| f());
        let f = on(|e| e.go(1));
        next.connect_clicked(move |_| f());
        let f = on(Editor::close_find);
        close.connect_clicked(move |_| f());
        let f = on(Editor::replace_one);
        replace_one.connect_clicked(move |_| f());
        let f = on(Editor::replace_one);
        editor.replace_entry.connect_activate(move |_| f());
        let f = on(Editor::replace_all);
        replace_all.connect_clicked(move |_| f());
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let e = Rc::downgrade(&editor);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(e) = e.upgrade() else { return glib::Propagation::Proceed };
            match key {
                gdk::Key::Escape => e.close_find(),
                gdk::Key::Return if state.contains(gdk::ModifierType::SHIFT_MASK) => e.go(-1),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        bar.add_controller(keys);
        editor
    }

    // ---- what the window asks for -----------------------------------------------------------

    /// Shows a note, from the top.
    pub fn load(&self, store: Store, path: &str, text: &str) {
        self.close_find();
        *self.loaded.borrow_mut() = text.to_string();
        let exact = self.view.load(store, path, &shown(text));
        // Never so far, but a note must not come out of the editor as something else than went in.
        self.read_only.set(!exact);
        self.view.set_editable(exact);
        if let Some(scroll) = self.view.vadjustment() {
            scroll.set_value(0.0);
        }
    }

    /// Shows a newer version of the open note from disk, keeping the cursor and the scroll position.
    pub fn reload(&self, text: &str) {
        *self.loaded.borrow_mut() = text.to_string();
        self.view.reload(&shown(text));
    }

    /// Closes the note.
    pub fn clear(&self) {
        self.close_find();
        self.loaded.borrow_mut().clear();
        self.view.clear();
    }

    /// The note's text as it is to be saved.
    pub fn text(&self) -> String {
        let loaded = self.loaded.borrow();
        if self.read_only.get() { loaded.clone() } else { to_save(&self.view.text(), &loaded) }
    }

    /// Replaces the whole text (coming back from the Markdown source editor); undoable.
    pub fn set_text(&self, text: &str) {
        let (old, new) = (self.view.text(), shown(text));
        *self.loaded.borrow_mut() = text.to_string();
        if *old != *new {
            let edit = Edit::between(&old, &new, (0, 0));
            let at = edit.start + edit.text.len();
            self.view.apply(&Edit { selection: (at, at), ..edit });
        }
    }

    pub fn finish(&self) {
        self.close_find();
    }

    /// Selects a new note's title, so typing names it. False when it has none.
    pub fn select_title(&self) -> bool {
        self.view.grab_focus();
        let text = self.view.text();
        let end = 2 + note_text::NEW_NOTE_TITLE.len();
        if !text.starts_with(&format!("# {}", note_text::NEW_NOTE_TITLE)) {
            return false;
        }
        self.view.select(2, end);
        true
    }

    /// Puts the cursor in the note, at its end if asked to.
    pub fn focus(&self, at_end: bool) {
        self.view.grab_focus();
        if at_end {
            let end = self.view.text().len();
            self.view.select(end, end);
        }
    }

    /// Whether the cursor is in the note (or its find bar).
    pub fn is_active(&self) -> bool {
        let focus = self.widget.root().and_then(|r| r.focus());
        focus.is_some_and(|f| f.is_ancestor(&self.widget))
    }

    /// Runs a formatting command from the menu.
    pub fn command(&self, name: &str) {
        self.view.command(name);
    }

    /// The blocks of the note, for the table of contents.
    pub fn blocks(&self) -> Vec<Block> {
        pieces(&self.view.text(), None).into_iter().map(|p| p.block).collect()
    }

    pub fn scroll_to_block(&self, index: usize) {
        if let Some(p) = pieces(&self.view.text(), None).get(index) {
            self.view.scroll_to_top(p.start);
        }
    }

    // ---- find and replace -------------------------------------------------------------------

    /// Opens the find bar, with what is selected filled in.
    pub fn find(&self, replace: bool) {
        self.replace_row.set_visible(replace);
        let (a, b) = self.view.selection();
        let selected = self.view.text()[a..b].to_string();
        self.find_bar.set_reveal_child(true);
        if !selected.is_empty() && !selected.contains('\n') {
            self.find_entry.set_text(&selected);
        }
        self.find_entry.grab_focus();
        self.find_entry.select_region(0, -1);
        self.search(true);
    }

    fn close_find(&self) {
        if !self.find_bar.reveals_child() {
            return;
        }
        let had_focus = self.is_active();
        self.find_bar.set_reveal_child(false);
        self.view.set_found(Vec::new(), None);
        self.found.borrow_mut().clear();
        if had_focus {
            self.view.grab_focus();
        }
    }

    /// Looks for the text in the entry; `show`: goes to the first match from the cursor on.
    fn search(&self, show: bool) {
        let found = find_all(&self.view.text(), &self.find_entry.text(), self.exact.is_active());
        let from = self.view.selection().0;
        let nearest = found.iter().position(|m| m.0 >= from).unwrap_or(0);
        *self.found.borrow_mut() = found;
        self.current.set(nearest);
        self.show_matches(show);
    }

    fn show_matches(&self, scroll: bool) {
        let found = self.found.borrow().clone();
        let current = self.current.get();
        self.count.set_text(&match (found.len(), self.find_entry.text().is_empty()) {
            (_, true) => String::new(),
            (0, _) => "Nothing found".into(),
            (n, _) => format!("{} of {n}", current + 1),
        });
        self.view.set_found(found.clone(), Some(current));
        if let Some((a, b)) = found.get(current).filter(|_| scroll) {
            self.view.show_range(*a, *b);
        }
    }

    fn go(&self, by: isize) {
        let n = self.found.borrow().len() as isize;
        if n > 0 {
            self.current.set((self.current.get() as isize + by).rem_euclid(n) as usize);
            self.show_matches(true);
        }
    }

    fn replace_one(&self) {
        let Some((a, b)) = self.found.borrow().get(self.current.get()).copied() else { return };
        let with = self.replace_entry.text().to_string();
        let end = a + with.len();
        self.view.apply(&Edit::replace(a, b, with, end));
        self.search(true);
    }

    fn replace_all(&self) {
        let found = self.found.borrow().clone();
        let (Some(first), Some(last)) = (found.first(), found.last()) else { return };
        let text = self.view.text();
        let with = self.replace_entry.text().to_string();
        let mut out = String::new();
        let mut at = first.0;
        for (a, b) in &found {
            out.push_str(&text[at..*a]);
            out.push_str(&with);
            at = *b;
        }
        let end = first.0 + out.len();
        self.view.apply(&Edit::replace(first.0, last.1, out, end));
        self.count.set_text(&format!("{} replaced", found.len()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_comes_back_as_it_was() {
        for text in ["", "\n", "a", "a\n", "a\n\n\n", "a\r\nb\r\n", "a\r\nb\n", "# T\n\n\n\nx  \n \n"] {
            assert_eq!(to_save(&shown(text), text), text, "{text:?}");
        }
    }

    #[test]
    fn a_changed_note_ends_in_one_newline() {
        assert_eq!(to_save("a\nb\n\n", "a\n"), "a\nb\n");
        assert_eq!(to_save("a\nc", "a\r\nb\r\n"), "a\r\nc\r\n");
    }
}
