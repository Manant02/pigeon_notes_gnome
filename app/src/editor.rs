//! The block-hybrid editor, like the Android app's: the note is shown rendered, block by block, and
//! the block that is clicked turns into its raw Markdown for editing. Enter, Backspace, the arrow
//! keys and undo work across blocks; what they do to the note is decided by
//! `pigeon_core::editor::Document`, a port of the Android app's document model.
//!
//! The Markdown is kept verbatim: only the block being edited changes, so notes stay as written
//! for the phone, Obsidian and Zettlr.

use crate::blocks::{self, Context};
use gtk::{gdk, glib, pango};
use pigeon_core::editor::{self as doc, Document, EnterAction};
use pigeon_core::markdown::blocks::{Block, BlockKind};
use pigeon_core::store::Store;
use sourceview5::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

/// The note being shown and edited.
pub struct Editor {
    /// The scrolled column of blocks: what the window shows.
    pub widget: gtk::ScrolledWindow,
    column: gtk::Box,
    doc: RefCell<Document>,
    note: RefCell<Option<(Store, String)>>,
    /// The widget of each block on screen, in order; the field for the block being edited.
    widgets: RefCell<Vec<gtk::Widget>>,
    /// Rendered blocks by id, with the source they show, reused while they don't change.
    cache: RefCell<HashMap<u64, (String, gtk::Widget)>>,
    /// The field of the block being edited.
    field: RefCell<Option<sourceview5::View>>,
    /// Set while the app itself changes the field, so that isn't taken for typing.
    updating: Cell<bool>,
    /// Set when a click opened a link, so the same click doesn't also open the block.
    link_clicked: Cell<bool>,
    on_link: Rc<dyn Fn(&str)>,
    /// Called after every change of the text, to save it.
    on_changed: Rc<dyn Fn()>,
}

impl Editor {
    pub fn new(on_link: Rc<dyn Fn(&str)>, on_changed: Rc<dyn Fn()>) -> Rc<Editor> {
        let column = gtk::Box::new(gtk::Orientation::Vertical, 12);
        column.add_css_class("note");
        column.set_valign(gtk::Align::Start);
        let clamp = adw::Clamp::builder().maximum_size(760).tightening_threshold(600).child(&column).build();
        let widget = gtk::ScrolledWindow::builder()
            .child(&clamp)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        let editor = Rc::new(Editor {
            widget,
            column,
            doc: RefCell::new(Document::new("")),
            note: RefCell::default(),
            widgets: RefCell::default(),
            cache: RefCell::default(),
            field: RefCell::default(),
            updating: Cell::new(false),
            link_clicked: Cell::new(false),
            on_link,
            on_changed,
        });
        // A click below the last block starts a new line at the end of the note.
        let click = gtk::GestureClick::new();
        let e = Rc::downgrade(&editor);
        click.connect_released(move |g, _, _, y| {
            let Some(e) = e.upgrade() else { return };
            let below = e.column.last_child().is_none_or(|last| {
                let bottom = last.compute_bounds(&e.widget).map_or(0.0, |b| b.y() + b.height());
                y as f32 > bottom
            });
            if below && e.note.borrow().is_some() {
                g.set_state(gtk::EventSequenceState::Claimed);
                e.edit(|d| d.activate_at_end());
            }
        });
        editor.widget.add_controller(click);
        editor
    }

    // ---- what the window asks for -----------------------------------------------------------

    /// Shows a note, from the top.
    pub fn load(self: &Rc<Self>, store: Store, path: &str, text: &str) {
        *self.note.borrow_mut() = Some((store, path.to_string()));
        self.cache.borrow_mut().clear();
        self.doc.borrow_mut().load(text);
        self.rebuild();
        self.widget.vadjustment().set_value(0.0);
    }

    /// Shows a newer version of the open note from disk, keeping the block being edited (by
    /// position) and the scroll position.
    pub fn reload(self: &Rc<Self>, text: &str) {
        self.sync_field();
        let active = self.doc.borrow().active().map(|a| (a.index, a.cursor(), a.at_end));
        let mut d = self.doc.borrow_mut();
        d.load(text);
        match active {
            Some((_, _, true)) => d.activate_at_end(),
            Some((index, cursor, false)) => {
                if let Some(id) = d.blocks().get(index).map(|b| b.id) {
                    d.activate(id, cursor);
                }
            }
            None => {}
        }
        drop(d);
        self.rebuild();
    }

    /// Closes the note.
    pub fn clear(&self) {
        *self.note.borrow_mut() = None;
        self.doc.borrow_mut().load("");
        self.field.borrow_mut().take();
        self.cache.borrow_mut().clear();
        self.widgets.borrow_mut().clear();
        while let Some(child) = self.column.first_child() {
            self.column.remove(&child);
        }
    }

    /// The note's text, with what is being typed.
    pub fn text(&self) -> String {
        self.sync_field();
        self.doc.borrow().current_text()
    }

    /// Replaces the whole text (coming back from the Markdown source editor); undoable.
    pub fn set_text(self: &Rc<Self>, text: &str) {
        if self.text() == text {
            self.finish();
            return;
        }
        self.edit(|d| d.set_doc(text));
    }

    /// Stops editing the block being edited.
    pub fn finish(self: &Rc<Self>) {
        if self.doc.borrow().active().is_some() {
            self.edit(Document::commit);
        }
    }

    /// Opens a new note's title for typing, selected. False when it has no `# Title`.
    pub fn select_title(self: &Rc<Self>) -> bool {
        let selected = self.doc.borrow_mut().select_title();
        if selected {
            self.rebuild();
        }
        selected
    }

    pub fn undo(self: &Rc<Self>) {
        self.edit(Document::undo);
    }

    pub fn redo(self: &Rc<Self>) {
        self.edit(Document::redo);
    }

    /// The blocks of the note, for the table of contents.
    pub fn blocks(&self) -> Vec<Block> {
        self.doc.borrow().blocks().to_vec()
    }

    pub fn scroll_to_block(&self, index: usize) {
        let widgets = self.widgets.borrow();
        let Some(widget) = widgets.get(index) else { return };
        if let Some(bounds) = widget.compute_bounds(&self.column) {
            self.widget.vadjustment().set_value((bounds.y() as f64 - 12.0).max(0.0));
        }
    }

    // ---- editing ----------------------------------------------------------------------------

    /// Applies an edit to the document, then shows the result and saves it.
    fn edit(self: &Rc<Self>, f: impl FnOnce(&mut Document)) {
        self.sync_field();
        f(&mut self.doc.borrow_mut());
        self.rebuild();
        self.report();
    }

    /// Tells the window if the text changed.
    fn report(&self) {
        if self.doc.borrow_mut().take_changed() {
            (self.on_changed)();
        }
    }

    /// Copies the field's text and selection into the document.
    fn sync_field(&self) {
        let Some(view) = self.field.borrow().clone() else { return };
        let buffer = view.buffer();
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), true).to_string();
        let (a, b) = buffer.selection_bounds().map_or_else(
            || {
                let c = buffer.iter_at_mark(&buffer.get_insert()).offset();
                (c, c)
            },
            |(s, e)| (s.offset(), e.offset()),
        );
        let selection = (byte_of(&text, a), byte_of(&text, b));
        let mut d = self.doc.borrow_mut();
        let Some(active) = d.active() else { return };
        if active.text != text {
            d.set_active_text(&text, selection);
            d.on_typed();
        } else {
            d.set_active_selection(selection);
        }
    }

    // ---- showing the blocks -----------------------------------------------------------------

    /// Puts the blocks on screen: rendered ones from the cache when unchanged, and the field for
    /// the block being edited.
    fn rebuild(self: &Rc<Self>) {
        let scroll = self.widget.vadjustment().value();
        let d = self.doc.borrow();
        let active = d.active().cloned();
        while let Some(child) = self.column.first_child() {
            self.column.remove(&child);
        }
        let mut old = std::mem::take(&mut *self.cache.borrow_mut());
        let mut cache = HashMap::new();
        let mut widgets = Vec::new();
        let mut field = None;
        for (i, block) in d.blocks().iter().enumerate() {
            let widget = if active.as_ref().is_some_and(|a| !a.at_end && a.index == i) {
                let view = self.field_for(active.as_ref().unwrap());
                field = Some(view.clone());
                frame_field(&view, block.kind)
            } else {
                let widget = match old.remove(&block.id) {
                    Some((source, w)) if source == block.source => w,
                    _ => self.rendered(block),
                };
                cache.insert(block.id, (block.source.clone(), widget.clone()));
                widget
            };
            self.column.append(&widget);
            widgets.push(widget);
        }
        if let Some(a) = active.as_ref().filter(|a| a.at_end) {
            let view = self.field_for(a);
            field = Some(view.clone());
            let w = frame_field(&view, BlockKind::Paragraph);
            self.column.append(&w);
            widgets.push(w);
        }
        drop(d);
        *self.cache.borrow_mut() = cache;
        *self.widgets.borrow_mut() = widgets;
        *self.field.borrow_mut() = field.clone();
        // Rebuilding briefly empties the column; stay where the reader was.
        let adj = self.widget.vadjustment();
        adj.set_value(scroll);
        let e = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            adj.set_value(scroll);
            if let (Some(e), Some(view)) = (e.upgrade(), field) {
                view.grab_focus();
                e.reveal(&view);
            }
        });
    }

    /// Scrolls just enough for `widget` to be in view.
    fn reveal(&self, widget: &impl IsA<gtk::Widget>) {
        let Some(bounds) = widget.compute_bounds(&self.column) else { return };
        let adj = self.widget.vadjustment();
        let (top, bottom) = (bounds.y() as f64, (bounds.y() + bounds.height()) as f64);
        if top < adj.value() {
            adj.set_value((top - 24.0).max(0.0));
        } else if bottom > adj.value() + adj.page_size() {
            adj.set_value(bottom - adj.page_size() + 48.0);
        }
    }

    /// A rendered block that opens for editing where it is clicked.
    fn rendered(self: &Rc<Self>, block: &Block) -> gtk::Widget {
        let Some((store, note_path)) = self.note.borrow().clone() else { return gtk::Box::default().upcast() };
        let e = Rc::downgrade(self);
        let on_link: Rc<dyn Fn(&str)> = Rc::new(move |uri: &str| {
            if let Some(e) = e.upgrade() {
                e.link_clicked.set(true);
                (e.on_link)(uri);
            }
        });
        let e = Rc::downgrade(self);
        let on_task: Rc<dyn Fn(usize, usize)> = Rc::new(move |id, offset| {
            let e = e.clone();
            // The checkbox that called this is replaced while rebuilding: do it afterwards.
            glib::idle_add_local_once(move || {
                if let Some(e) = e.upgrade() {
                    e.edit(|d| d.toggle_checkbox(id as u64, offset));
                }
            });
        });
        let ctx = Context { store, note_path, on_link, on_task };
        let content = blocks::widget(block, &ctx);
        let wrapper = gtk::Box::new(gtk::Orientation::Vertical, 0);
        wrapper.append(&content);
        wrapper.set_cursor_from_name(Some("text"));
        let click = gtk::GestureClick::new();
        // A click on a link sets the flag before this click's release is looked at; one that
        // never reaches the release (the label took it) must not swallow the next click.
        let e = Rc::downgrade(self);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(e) = e.upgrade() {
                e.link_clicked.set(false);
            }
        });
        let (e, id) = (Rc::downgrade(self), block.id);
        click.connect_released(move |g, _, x, y| {
            let Some(e) = e.upgrade() else { return };
            g.set_state(gtk::EventSequenceState::Claimed);
            let wrapper = g.widget().unwrap();
            let offset = click_offset(&wrapper, x, y);
            let e2 = e.clone();
            // After the label has had the click: if it opened a link, the block stays closed.
            glib::idle_add_local_once(move || {
                if e2.link_clicked.replace(false) {
                    return;
                }
                let source = e2.doc.borrow().blocks().iter().find(|b| b.id == id).map(|b| b.source.clone());
                let Some(source) = source else { return };
                let at = match &offset {
                    Some((shown, index)) => doc::locate(&source, shown, *index),
                    None => source.len(),
                };
                e2.edit(|d| d.activate(id, at));
            });
        });
        wrapper.add_controller(click);
        wrapper.upcast()
    }

    /// The field for the block being edited: its Markdown, with the cursor where the document says.
    fn field_for(self: &Rc<Self>, active: &doc::Active) -> sourceview5::View {
        let buffer = sourceview5::Buffer::new(None);
        if let Some(md) = sourceview5::LanguageManager::default().language("markdown") {
            buffer.set_language(Some(&md));
        }
        blocks::apply_scheme(&buffer);
        // The document keeps the history, across blocks.
        buffer.set_enable_undo(false);
        self.updating.set(true);
        buffer.set_text(&active.text);
        let (s, e) = active.selection;
        let start = buffer.iter_at_offset(char_of(&active.text, s) as i32);
        let end = buffer.iter_at_offset(char_of(&active.text, e) as i32);
        buffer.select_range(&end, &start);
        self.updating.set(false);

        let view = sourceview5::View::with_buffer(&buffer);
        view.set_wrap_mode(gtk::WrapMode::WordChar);
        view.set_accepts_tab(false);
        view.add_css_class("block-field");
        blocks::measure_when_shown(&view);
        let code = matches!(
            active.kind,
            BlockKind::Code | BlockKind::Math | BlockKind::Table | BlockKind::FrontMatter | BlockKind::Html
        );
        view.set_monospace(code);
        if active.kind == BlockKind::Heading {
            view.add_css_class(match active.level {
                1 => "title-1",
                2 => "title-2",
                3 => "title-3",
                _ => "title-4",
            });
        }

        let e = Rc::downgrade(self);
        buffer.connect_changed(move |_| {
            let Some(e) = e.upgrade() else { return };
            if !e.updating.get() {
                e.sync_field();
                e.report();
            }
        });

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let e = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(e) = e.upgrade() else { return glib::Propagation::Proceed };
            e.key(key, state)
        });
        view.add_controller(keys);
        view
    }

    /// A key pressed in the field. What isn't handled here is typing, which the field does.
    fn key(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) -> glib::Propagation {
        let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
        let alt = state.contains(gdk::ModifierType::ALT_MASK);
        self.sync_field();
        let Some(a) = self.doc.borrow().active().cloned() else { return glib::Propagation::Proceed };
        let collapsed = a.selection.0 == a.selection.1;
        let stop = glib::Propagation::Stop;
        match key {
            gdk::Key::z | gdk::Key::Z if ctrl && !shift => self.undo(),
            gdk::Key::z | gdk::Key::Z | gdk::Key::y if ctrl => self.redo(),
            gdk::Key::Return | gdk::Key::KP_Enter if !ctrl && !shift && !alt => {
                let kind = if a.at_end { BlockKind::Paragraph } else { a.kind };
                let at = a.selection.0;
                if !collapsed {
                    // Enter over a selection replaces it, as in any text field, then acts.
                    self.replace_selection("");
                    return self.key(key, state);
                }
                match doc::enter_action(kind, &a.text, at) {
                    EnterAction::Split => self.edit(|d| d.split_active(at)),
                    EnterAction::LeaveList(s, e) => self.edit(|d| d.leave_list_active(s, e)),
                    EnterAction::Exit => self.edit(Document::exit_active),
                    EnterAction::Continue(prefix) => self.replace_selection(&format!("\n{prefix}")),
                    EnterAction::Newline => self.replace_selection("\n"),
                }
            }
            gdk::Key::BackSpace if collapsed && a.selection.0 == 0 && !ctrl => self.edit(Document::join_with_previous),
            gdk::Key::Escape => self.finish(),
            // Up on the first line goes to the end of the block above, Down on the last line to
            // the start of the block below (or a new line after the last one).
            gdk::Key::Up if !shift && a.index > 0 && self.at_edge(false) => {
                let prev = self.doc.borrow().blocks().get(a.index - 1).map(|b| (b.id, b.source.len()));
                match prev {
                    Some((id, len)) => self.edit(|d| d.activate(id, len)),
                    None => return glib::Propagation::Proceed,
                }
            }
            gdk::Key::Down if !shift && self.at_edge(true) => {
                if a.at_end {
                    return glib::Propagation::Proceed;
                }
                let next = self.doc.borrow().blocks().get(a.index + 1).map(|b| b.id);
                match next {
                    Some(id) => self.edit(|d| d.activate(id, 0)),
                    None => self.edit(Document::activate_at_end),
                }
            }
            _ => return glib::Propagation::Proceed,
        }
        stop
    }

    /// Whether the cursor is on the field's first (`down` false) or last display line.
    fn at_edge(&self, down: bool) -> bool {
        let Some(view) = self.field.borrow().clone() else { return false };
        let buffer = view.buffer();
        let mut iter = buffer.iter_at_mark(&buffer.get_insert());
        if down {
            !view.forward_display_line(&mut iter) || iter.is_end()
        } else {
            !view.backward_display_line(&mut iter)
        }
    }

    /// Types `text` over the field's selection.
    fn replace_selection(&self, text: &str) {
        let Some(view) = self.field.borrow().clone() else { return };
        let buffer = view.buffer();
        buffer.delete_selection(true, true);
        buffer.insert_at_cursor(text);
        let mark = buffer.get_insert();
        view.scroll_mark_onscreen(&mark);
    }
}

/// The field framed like the block it edits.
fn frame_field(view: &sourceview5::View, kind: BlockKind) -> gtk::Widget {
    let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
    frame.add_css_class("block-editing");
    if matches!(kind, BlockKind::Quote | BlockKind::Alert) {
        frame.add_css_class("quote");
    }
    frame.append(view);
    frame.upcast()
}

/// Where a click at (`x`, `y`) in a block landed: the text of the label under it and the byte
/// index of the clicked character in that text. `None` off text (a picture, code, a rule).
fn click_offset(wrapper: &gtk::Widget, x: f64, y: f64) -> Option<(String, usize)> {
    // Code is a text view that doesn't take clicks itself (see blocks.rs): find the character there.
    if let Some(view) = wrapper.first_child().and_then(|c| c.downcast::<gtk::TextView>().ok()) {
        let point = wrapper.compute_point(&view, &gtk::graphene::Point::new(x as f32, y as f32))?;
        let (bx, by) = view.window_to_buffer_coords(gtk::TextWindowType::Widget, point.x() as i32, point.y() as i32);
        let iter = view.iter_at_location(bx, by)?;
        let buffer = view.buffer();
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), true).to_string();
        return Some((text.clone(), byte_of(&text, iter.offset())));
    }
    let mut picked = wrapper.pick(x, y, gtk::PickFlags::DEFAULT);
    let label = loop {
        let w = picked?;
        if let Ok(label) = w.clone().downcast::<gtk::Label>() {
            break label;
        }
        if &w == wrapper {
            return None;
        }
        picked = w.parent();
    };
    let point = wrapper.compute_point(&label, &gtk::graphene::Point::new(x as f32, y as f32))?;
    let layout = label.layout();
    let (ox, oy) = label.layout_offsets();
    let px = ((point.x() as f64 - ox as f64) * pango::SCALE as f64) as i32;
    let py = ((point.y() as f64 - oy as f64) * pango::SCALE as f64) as i32;
    let (_, index, trailing) = layout.xy_to_index(px, py);
    let text = layout.text().to_string();
    let mut index = (index.max(0) as usize).min(text.len());
    // A click on the right half of a character puts the cursor after it.
    for _ in 0..trailing {
        index += text[index..].chars().next().map_or(0, char::len_utf8);
    }
    Some((text, index))
}

/// The byte offset of character `chars` of `text`.
fn byte_of(text: &str, chars: i32) -> usize {
    text.char_indices().nth(chars.max(0) as usize).map_or(text.len(), |(b, _)| b)
}

/// The character offset of byte `bytes` of `text`.
fn char_of(text: &str, bytes: usize) -> usize {
    text[..doc::floor(text, bytes)].chars().count()
}
