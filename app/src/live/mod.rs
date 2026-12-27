//! The live editor: the whole note is one text that can be edited anywhere, shown the way it is
//! meant to look. The buffer holds the note's Markdown as it is on disk; the syntax in it is hidden
//! by text tags (and shows while the cursor is at it), and what stands for it (bullets, checkboxes,
//! pictures, formulas) is drawn into room left free for it. As nothing is ever converted, there is
//! nothing to convert back and nothing to lose on the way.
//!
//! What a block looks like comes from `pigeon_core::markdown::shape`, what keys do from
//! `pigeon_core::live` and what menus do from `pigeon_core::commands`.

mod clipboard;
mod highlight;
mod keys;
mod look;
mod paint;
mod table;
mod tags;
mod tex;

pub use highlight::scheme;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib, graphene};
use pigeon_core::history::History;
use pigeon_core::live::{self, Edit};
use pigeon_core::markdown::shape::Shape;
use pigeon_core::store::Store;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use tags::Tags;

/// The widest a line of text gets, in pixels.
const COLUMN: i32 = 760;
const SIDE_MARGIN: i32 = 24;

/// Called with a link that was followed, or something to tell the user.
pub type OnText = Rc<dyn Fn(&str)>;

/// A picture file as it was when it was read: when it changed, and the picture if it is one.
type Loaded = (Option<std::time::SystemTime>, Option<gdk::Texture>);

/// What a click in the text does besides placing the cursor.
#[derive(Clone, Debug)]
enum Spot {
    /// The checkbox whose `[ ]` is at this offset.
    Task(usize),
    /// The language of the code block at this offset.
    Language(usize),
}

/// Offsets of a text by line: the buffer counts characters, the Markdown code bytes.
#[derive(Default)]
struct Lines {
    bytes: Vec<usize>,
    chars: Vec<i32>,
}

impl Lines {
    fn of(text: &str) -> Lines {
        let mut l = Lines { bytes: vec![0], chars: vec![0] };
        let (mut byte, mut char) = (0, 0);
        for line in text.split_inclusive('\n') {
            byte += line.len();
            char += line.chars().count() as i32;
            if line.ends_with('\n') {
                l.bytes.push(byte);
                l.chars.push(char);
            }
        }
        l
    }

    fn to_char(&self, text: &str, byte: usize) -> i32 {
        let byte = byte.min(text.len());
        let line = self.bytes.partition_point(|b| *b <= byte) - 1;
        self.chars[line] + text[self.bytes[line]..byte].chars().count() as i32
    }

    fn to_byte(&self, text: &str, char: i32) -> usize {
        let line = self.chars.partition_point(|c| *c <= char) - 1;
        let from = self.bytes[line];
        let rest = (char - self.chars[line]) as usize;
        text[from..].char_indices().nth(rest).map_or(text.len(), |(i, _)| from + i)
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct LiveView {
        pub(super) text: RefCell<Rc<str>>,
        pub(super) lines: RefCell<Lines>,
        /// The selection (start, end) when the text last came to rest, in bytes.
        pub(super) selection: Cell<(usize, usize)>,
        pub(super) history: RefCell<History>,
        pub(super) tags: RefCell<Option<Rc<Tags>>>,
        pub(super) placed: RefCell<Vec<look::Placed>>,
        pub(super) shapes: RefCell<HashMap<String, Rc<Shape>>>,
        /// Characters changed since the tags were last put right.
        pub(super) dirty: Cell<Option<(i32, i32)>>,
        /// Counts what changes the looks of everything: the width, the colours.
        pub(super) epoch: Cell<u32>,
        /// Set while the app changes the buffer, so that isn't taken for typing.
        pub(super) busy: Cell<bool>,
        /// The change being made is a command, not a keystroke.
        pub(super) command: Cell<bool>,
        /// The input method is composing a character: keys are for it.
        pub(super) composing: Cell<bool>,
        pub(super) pressed: Cell<bool>,
        pub(super) refresh_queued: Cell<bool>,
        pub(super) spots: RefCell<Vec<(graphene::Rect, Spot)>>,
        pub(super) pictures: RefCell<HashMap<PathBuf, Loaded>>,
        pub(super) note: RefCell<Option<(Store, String)>>,
        pub(super) on_link: OnceCell<OnText>,
        pub(super) on_changed: OnceCell<Rc<dyn Fn()>>,
        pub(super) on_message: OnceCell<OnText>,
        pub(super) width: Cell<i32>,
        /// The looks changed since the last frame. `flip` changes with every such frame, see
        /// `paint_below`.
        pub(super) repaint: Cell<bool>,
        /// The text or its looks changed, and GTK may not have measured the lines again yet.
        pub(super) unmeasured: Cell<bool>,
        pub(super) flip: Cell<bool>,
        /// Frames of tables that are gone, for the next ones.
        pub(super) frames: RefCell<Vec<gtk::Box>>,
        /// What a search found, and which of it is the current match.
        pub(super) found: RefCell<Vec<(usize, usize)>>,
        pub(super) found_current: Cell<Option<usize>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LiveView {
        const NAME: &'static str = "PigeonLiveView";
        type Type = super::LiveView;
        type ParentType = gtk::TextView;
    }

    impl ObjectImpl for LiveView {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().setup();
        }
    }

    impl WidgetImpl for LiveView {
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            if width != self.width.get() {
                self.width.set(width);
                let view = self.obj().clone();
                // Not while sizes are being given out: the margins change them.
                glib::idle_add_local_full(glib::Priority::DEFAULT, move || {
                    view.fit_width();
                    glib::ControlFlow::Break
                });
            }
        }
    }

    impl TextViewImpl for LiveView {
        fn snapshot_layer(&self, layer: gtk::TextViewLayer, snapshot: gtk::Snapshot) {
            if layer == gtk::TextViewLayer::BelowText {
                self.obj().paint_below(&snapshot);
            }
        }

        fn backspace(&self) {
            if !self.obj().delete_key(-1) {
                self.parent_backspace();
            }
        }

        fn delete_from_cursor(&self, kind: gtk::DeleteType, count: i32) {
            if !(kind == gtk::DeleteType::Chars || self.obj().at_line_start() && count < 0)
                || !self.obj().delete_key(count.signum())
            {
                self.parent_delete_from_cursor(kind, count);
            }
        }

        fn move_cursor(&self, step: gtk::MovementStep, count: i32, extend: bool) {
            self.obj().move_and_rest(step, count, extend, &|| self.parent_move_cursor(step, count, extend));
        }

        fn copy_clipboard(&self) {
            self.obj().copy();
        }

        fn cut_clipboard(&self) {
            if self.obj().copy() {
                self.obj().delete_key(-1);
            }
        }

        fn paste_clipboard(&self) {
            self.obj().paste(false);
        }
    }
}

glib::wrapper! {
    pub struct LiveView(ObjectSubclass<imp::LiveView>)
        @extends gtk::TextView, gtk::Widget,
        @implements gtk::Accessible, gtk::AccessibleText, gtk::Buildable, gtk::ConstraintTarget, gtk::Scrollable;
}

impl LiveView {
    /// `on_link`: a link was followed. `on_changed`: the text changed. `on_message`: something to
    /// tell the user.
    pub fn new(on_link: OnText, on_changed: Rc<dyn Fn()>, on_message: OnText) -> LiveView {
        let view: LiveView = glib::Object::new();
        let _ = view.imp().on_link.set(on_link);
        let _ = view.imp().on_changed.set(on_changed);
        let _ = view.imp().on_message.set(on_message);
        view
    }

    fn setup(&self) {
        self.add_css_class("live");
        self.set_wrap_mode(gtk::WrapMode::WordChar);
        self.set_top_margin(32);
        self.set_bottom_margin(120);
        let buffer = self.buffer();
        // Undo also has to know what happens in tables, so the history is kept here.
        buffer.set_enable_undo(false);

        let v = self.downgrade();
        buffer.connect_insert_text(move |_, at, text| {
            if let Some(v) = v.upgrade() {
                v.imp().unmeasured.set(true);
                let (p, n) = (at.offset(), text.chars().count() as i32);
                v.imp().dirty.set(Some(match v.imp().dirty.get() {
                    Some((lo, hi)) => (lo.min(p), if p <= hi { hi + n } else { p + n }),
                    None => (p, p + n),
                }));
            }
        });
        let v = self.downgrade();
        buffer.connect_delete_range(move |_, a, b| {
            if let Some(v) = v.upgrade() {
                v.imp().unmeasured.set(true);
                let (a, b) = (a.offset().min(b.offset()), a.offset().max(b.offset()));
                let (lo, hi) = v.imp().dirty.get().unwrap_or((a, a));
                v.imp().dirty.set(Some((lo.min(a), hi.max(b) - (b - a))));
            }
        });
        let v = self.downgrade();
        buffer.connect_end_user_action(move |_| {
            if let Some(v) = v.upgrade()
                && !v.imp().busy.get()
            {
                v.settle();
            }
        });
        let v = self.downgrade();
        buffer.connect_mark_set(move |b, _, mark| {
            let Some(v) = v.upgrade() else { return };
            let ours = *mark == b.get_insert() || *mark == b.selection_bound();
            if ours && !v.imp().busy.get() && v.imp().dirty.get().is_none() {
                let selection = v.read_selection();
                if selection != v.imp().selection.replace(selection) {
                    v.imp().history.borrow_mut().close_group();
                    v.queue_refresh();
                }
            }
        });
        self.connect_has_focus_notify(|v| v.queue_refresh());
        self.connect_preedit_changed(|v, text| v.imp().composing.set(!text.is_empty()));

        let v = self.downgrade();
        adw::StyleManager::default().connect_dark_notify(move |_| {
            // Once the new style's colours are in place.
            let v = v.clone();
            glib::idle_add_local_once(move || {
                if let Some(v) = v.upgrade() {
                    v.new_tags();
                }
            });
        });
        self.connect_map(|v| {
            // Colours and sizes are only known once the view is in a window.
            if v.imp().tags.borrow().is_none() {
                v.new_tags();
            }
        });
        self.setup_keys();
        self.setup_clicks();
        self.setup_drops();
    }

    // ---- what the window asks for -----------------------------------------------------------

    /// Shows a note from the top. False when the view can't hold its text exactly as it is.
    pub fn load(&self, store: Store, path: &str, text: &str) -> bool {
        *self.imp().note.borrow_mut() = Some((store, path.to_string()));
        self.imp().pictures.borrow_mut().clear();
        self.imp().history.borrow_mut().clear();
        self.replace_all(text, 0);
        let at = live::rest_place(&self.text(), 0, false, false);
        self.select(at, at);
        *self.text() == *text
    }

    /// Shows a newer version of the note, the cursor staying where it was in the text.
    pub fn reload(&self, text: &str) {
        let old = self.text();
        let edit = Edit::between(&old, text, (0, 0));
        let shift = |at: usize| {
            if at <= edit.start {
                at
            } else if at >= edit.end {
                at - (edit.end - edit.start) + edit.text.len()
            } else {
                edit.start
            }
        };
        let (a, b) = self.selection();
        let edit = Edit { selection: (shift(a), shift(b)), ..edit };
        self.imp().busy.set(true);
        self.change_buffer(&edit);
        self.imp().busy.set(false);
        // An undo past this point would take back what someone else wrote.
        self.imp().history.borrow_mut().clear();
        self.read_buffer();
        self.refresh();
    }

    pub fn clear(&self) {
        *self.imp().note.borrow_mut() = None;
        self.imp().history.borrow_mut().clear();
        self.imp().pictures.borrow_mut().clear();
        self.replace_all("", 0);
        self.imp().shapes.borrow_mut().clear();
    }

    pub fn text(&self) -> Rc<str> {
        self.imp().text.borrow().clone()
    }

    /// The selection as (start, end), in bytes of the text.
    pub fn selection(&self) -> (usize, usize) {
        self.imp().selection.get()
    }

    /// Where the cursor is: one of the ends of the selection.
    pub fn cursor(&self) -> usize {
        self.byte_at(&self.buffer().iter_at_mark(&self.buffer().get_insert()))
    }

    pub fn select(&self, start: usize, end: usize) {
        let buffer = self.buffer();
        buffer.select_range(&self.iter_at(end), &self.iter_at(start));
    }

    /// Selects a range and scrolls to it, as for a match of a search.
    pub fn show_range(&self, start: usize, end: usize) {
        self.select(start, end);
        self.refresh();
        self.scroll_to_mark(&self.buffer().get_insert(), 0.15, false, 0.0, 0.0);
    }

    /// Marks what a search found.
    pub fn set_found(&self, found: Vec<(usize, usize)>, current: Option<usize>) {
        let Some(tags) = self.imp().tags.borrow().clone() else { return };
        let buffer = self.buffer();
        let (a, b) = buffer.bounds();
        buffer.remove_tag(&tags.found, &a, &b);
        buffer.remove_tag(&tags.found_current, &a, &b);
        self.imp().found.replace(found);
        self.imp().found_current.set(current);
        self.tag_found(&tags, 0, usize::MAX);
    }

    fn tag_found(&self, tags: &Tags, from: usize, to: usize) {
        for (i, (a, b)) in self.imp().found.borrow().iter().enumerate().filter(|(_, m)| m.0 < to && m.1 > from) {
            let current = self.imp().found_current.get() == Some(i);
            let tag = if current { &tags.found_current } else { &tags.found };
            self.buffer().apply_tag(tag, &self.iter_at(*a), &self.iter_at(*b));
        }
    }

    /// Scrolls until `at` is at the top.
    pub fn scroll_to_top(&self, at: usize) {
        let at = live::rest_place(&self.text(), at, false, false);
        self.select(at, at);
        self.refresh();
        let mark = self.buffer().get_insert();
        self.scroll_to_mark(&mark, 0.0, true, 0.0, 0.03);
        self.grab_focus();
    }

    /// Changes the text; undone as one step.
    pub fn apply(&self, edit: &Edit) {
        self.apply_as(edit, true);
    }

    fn apply_as(&self, edit: &Edit, command: bool) {
        let text = self.text();
        let smallest = Edit::between(&text, &edit.apply(&text), edit.selection);
        let buffer = self.buffer();
        self.imp().command.set(command);
        buffer.begin_user_action();
        self.change_buffer(&smallest);
        buffer.end_user_action();
        self.imp().command.set(false);
        self.scroll_mark_onscreen(&buffer.get_insert());
    }

    pub fn undo(&self) {
        let edit = self.imp().history.borrow_mut().undo();
        self.step(edit);
    }

    pub fn redo(&self) {
        let edit = self.imp().history.borrow_mut().redo();
        self.step(edit);
    }

    fn step(&self, edit: Option<Edit>) {
        let Some(edit) = edit else { return };
        self.imp().busy.set(true);
        self.change_buffer(&edit);
        self.imp().busy.set(false);
        self.read_buffer();
        self.refresh();
        self.scroll_mark_onscreen(&self.buffer().get_insert());
        if !self.focus_table_at_cursor() {
            self.grab_focus();
        }
        self.report();
    }

    // ---- text and offsets -------------------------------------------------------------------

    fn iter_at(&self, byte: usize) -> gtk::TextIter {
        let text = self.text();
        self.buffer().iter_at_offset(self.imp().lines.borrow().to_char(&text, byte))
    }

    fn byte_at(&self, iter: &gtk::TextIter) -> usize {
        self.imp().lines.borrow().to_byte(&self.text(), iter.offset())
    }

    /// Has GTK measure the lines in view, when it hasn't since the last change. With the heights
    /// they had before it may take a point for one below a line's text, and abort: see
    /// `Placed::room_below`. It does so by itself before the next frame, but a pointer event may
    /// come first.
    fn measure(&self) {
        if self.imp().unmeasured.take()
            && let Some(scroll) = self.vadjustment()
        {
            // The one public way to have it done at once; nothing scrolls.
            scroll.emit_by_name::<()>("value-changed", &[]);
        }
    }

    fn read_selection(&self) -> (usize, usize) {
        let buffer = self.buffer();
        let a = self.byte_at(&buffer.iter_at_mark(&buffer.get_insert()));
        let b = self.byte_at(&buffer.iter_at_mark(&buffer.selection_bound()));
        (a.min(b), a.max(b))
    }

    /// Takes over the buffer's text and selection.
    fn read_buffer(&self) {
        let buffer = self.buffer();
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), true);
        *self.imp().lines.borrow_mut() = Lines::of(&text);
        *self.imp().text.borrow_mut() = Rc::from(text.as_str());
        self.imp().selection.set(self.read_selection());
    }

    /// Makes `edit` in the buffer, nothing more.
    fn change_buffer(&self, edit: &Edit) {
        let buffer = self.buffer();
        let (mut a, mut b) = (self.iter_at(edit.start), self.iter_at(edit.end));
        if edit.end > edit.start {
            buffer.delete(&mut a, &mut b);
        }
        if !edit.text.is_empty() {
            buffer.insert(&mut a, &edit.text);
        }
        let new = edit.apply(&self.text());
        let lines = Lines::of(&new);
        let (s, e) = edit.selection;
        let start = buffer.iter_at_offset(lines.to_char(&new, s));
        let end = buffer.iter_at_offset(lines.to_char(&new, e));
        buffer.select_range(&end, &start);
    }

    fn replace_all(&self, text: &str, cursor: usize) {
        self.imp().busy.set(true);
        let buffer = self.buffer();
        buffer.set_text(text);
        buffer.place_cursor(&buffer.iter_at_offset(cursor as i32));
        self.imp().busy.set(false);
        self.read_buffer();
        self.refresh();
    }

    /// After a change by the user: completes it, records it for undo and shows the result.
    fn settle(&self) {
        let Some((dirty_start, _)) = self.imp().dirty.get() else { return };
        let old = self.text();
        let before = self.imp().selection.get();
        let was_blank = {
            let at = self.imp().lines.borrow().to_byte(&old, dirty_start.min(old.chars().count() as i32));
            line_at(&old, at).trim().is_empty()
        };
        let typed = !self.imp().command.get();
        self.read_buffer();
        let (text, cursor) = (self.text(), self.cursor());
        if typed
            && was_blank
            && text.len() > old.len()
            && !line_at(&text, cursor).trim().is_empty()
            && let Some(edit) = live::separate_below(&text, cursor)
        {
            self.imp().busy.set(true);
            self.change_buffer(&edit);
            self.imp().busy.set(false);
            self.read_buffer();
        }
        let now = (glib::monotonic_time() / 1000) as u64;
        self.imp().history.borrow_mut().record((&old, before), (&self.text(), self.selection()), typed, now);
        self.refresh();
        if *old != *self.text() {
            self.report();
        }
    }

    fn report(&self) {
        if let Some(f) = self.imp().on_changed.get() {
            f();
        }
    }

    fn message(&self, text: &str) {
        if let Some(f) = self.imp().on_message.get() {
            f(text);
        }
    }

    fn note(&self) -> Option<(Store, String)> {
        self.imp().note.borrow().clone()
    }

    /// Follows the link at `at`, if there is one.
    fn follow(&self, at: usize) -> bool {
        let Some(target) = self.link_at(at) else { return false };
        if let Some(f) = self.imp().on_link.get() {
            f(&target);
        }
        true
    }

    fn link_at(&self, at: usize) -> Option<String> {
        let placed = self.imp().placed.borrow();
        let p = &placed[placed.partition_point(|p| p.start <= at).checked_sub(1)?];
        let local = at - p.start;
        let link = p.shape.links.iter().find(|l| l.start <= local && local < l.end).map(|l| l.target.clone());
        link.or_else(|| p.shape.pictures.iter().find(|i| i.start <= local && local < i.end).map(|i| i.src.clone()))
    }

    /// The menu with everything that can be done to the text.
    pub fn menu() -> gio::Menu {
        keys::menu()
    }
}

/// The line of `text` that `at` is on.
fn line_at(text: &str, at: usize) -> &str {
    let at = at.min(text.len());
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    &text[start..text[at..].find('\n').map_or(text.len(), |i| at + i)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_convert_both_ways() {
        let text = "é\n\nab→c\n";
        let lines = Lines::of(text);
        for (chars, (byte, _)) in text.char_indices().enumerate() {
            assert_eq!(lines.to_char(text, byte), chars as i32);
            assert_eq!(lines.to_byte(text, chars as i32), byte);
        }
        assert_eq!(lines.to_byte(text, 99), text.len());
        assert_eq!(line_at("a\nbc\nd", 3), "bc");
        assert_eq!(line_at("a\n", 2), "");
    }
}
