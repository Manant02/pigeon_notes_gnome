//! A table in the live editor: a grid of cells to type in, lying over the room its source leaves.
//! Every change goes straight into the note's text, as Markdown with its columns lined up.

use super::LiveView;
use super::keys::inline_of;
use super::paint::after_frame;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib, pango};
use pigeon_core::commands;
use pigeon_core::live::{self, Edit};
use pigeon_core::markdown::render::Align;
use pigeon_core::markdown::shape::{self, Style};
use pigeon_core::markdown::table::{self, Table};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// Above anything that can be scrolled to: where tables are that aren't in view.
const AWAY: i32 = -100_000;

pub struct TableView {
    /// What lies over the text: the grid and its menu button.
    pub widget: gtk::Box,
    scroll: gtk::ScrolledWindow,
    grid: gtk::Grid,
    table: RefCell<Table>,
    source: RefCell<String>,
    cells: RefCell<Vec<Vec<gtk::Text>>>,
    view: glib::WeakRef<LiveView>,
    /// Set while the app fills the cells.
    filling: Cell<bool>,
    place: Cell<(i32, i32)>,
    reserved: Cell<i32>,
    /// The cell that was typed in last, for the menu.
    current: Cell<(usize, usize)>,
}

impl TableView {
    pub fn new(view: &LiveView, source: &str) -> Option<Rc<TableView>> {
        let table = Table::parse(source)?;
        let grid = gtk::Grid::new();
        grid.add_css_class("md-table");
        let scroll = gtk::ScrolledWindow::builder()
            .child(&grid)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .propagate_natural_width(true)
            .build();
        let menu = gio::Menu::new();
        let rows = gio::Menu::new();
        rows.append(Some("Add Row Above"), Some("table.row-above"));
        rows.append(Some("Add Row Below"), Some("table.row-below"));
        rows.append(Some("Remove Row"), Some("table.remove-row"));
        menu.append_section(None, &rows);
        let columns = gio::Menu::new();
        columns.append(Some("Add Column Before"), Some("table.column-before"));
        columns.append(Some("Add Column After"), Some("table.column-after"));
        columns.append(Some("Remove Column"), Some("table.remove-column"));
        menu.append_section(None, &columns);
        let align = gio::Menu::new();
        align.append(Some("Align Left"), Some("table.left"));
        align.append(Some("Align Centre"), Some("table.centre"));
        align.append(Some("Align Right"), Some("table.right"));
        menu.append_section(None, &align);
        let whole = gio::Menu::new();
        whole.append(Some("Remove Table"), Some("table.remove"));
        menu.append_section(None, &whole);
        let button = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .menu_model(&menu)
            .tooltip_text("Table")
            .valign(gtk::Align::Start)
            .focus_on_click(false)
            .build();
        button.add_css_class("flat");
        button.add_css_class("table-menu");
        let widget = view.take_frame();
        widget.append(&scroll);
        widget.append(&button);

        let t = Rc::new(TableView {
            widget,
            scroll,
            grid,
            table: RefCell::new(table),
            source: RefCell::new(source.to_string()),
            cells: RefCell::default(),
            view: view.downgrade(),
            filling: Cell::new(false),
            place: Cell::new((0, AWAY)),
            reserved: Cell::new(0),
            current: Cell::new((0, 0)),
        });
        let group = gio::SimpleActionGroup::new();
        for name in [
            "row-above",
            "row-below",
            "remove-row",
            "column-before",
            "column-after",
            "remove-column",
            "left",
            "centre",
            "right",
            "remove",
        ] {
            let action = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(&t);
            action.connect_activate(move |_, _| {
                if let Some(t) = weak.upgrade() {
                    t.act(name);
                }
            });
            group.add_action(&action);
        }
        t.widget.insert_action_group("table", Some(&group));
        t.fill(&menu);
        Some(t)
    }

    pub fn source(&self) -> String {
        self.source.borrow().clone()
    }

    /// Sizes the table for a column of text and returns its height.
    pub fn fit(&self, column: i32) -> i32 {
        let menu = 36;
        let (_, natural, _, _) = self.grid.measure(gtk::Orientation::Horizontal, -1);
        self.scroll.set_size_request(natural.min(column - menu).max(60), -1);
        self.widget.measure(gtk::Orientation::Vertical, -1).0
    }

    /// Remembers how much room was left for the table.
    pub fn reserve(&self, height: i32) {
        self.reserved.set(height);
    }

    /// Out of sight, as its place in the text is not in view: that may have moved since, and the
    /// table must not show up where it was before. One being edited stays.
    pub fn put_away(&self, view: &LiveView) {
        if !self.has_focus() {
            self.put(view, 0, AWAY);
        }
    }

    fn put(&self, view: &LiveView, x: i32, y: i32) {
        if self.place.replace((x, y)) != (x, y) {
            let (view, widget) = (view.downgrade(), self.widget.clone());
            after_frame(move || {
                if let Some(view) = view.upgrade()
                    && widget.parent().is_some()
                {
                    view.move_overlay(&widget, x, y);
                }
            });
        }
    }

    /// Puts the table where its place in the text is now.
    pub fn move_to(&self, view: &LiveView, x: i32, y: i32) {
        self.put(view, x, y);
        // Its size is only certain once it is on screen.
        let height = self.fit(view.column());
        if height != self.reserved.get() {
            self.reserved.set(height);
            let view = view.downgrade();
            after_frame(move || {
                if let Some(view) = view.upgrade() {
                    view.imp().epoch.set(view.imp().epoch.get() + 1);
                    view.refresh();
                }
            });
        }
    }

    /// Makes the cells for the table as it is now.
    fn fill(self: &Rc<Self>, menu: &gio::Menu) {
        self.filling.set(true);
        while let Some(child) = self.grid.first_child() {
            self.grid.remove(&child);
        }
        let table = self.table.borrow().clone();
        let mut cells = Vec::new();
        for (r, row) in table.rows.iter().enumerate() {
            let mut line = Vec::new();
            for (c, content) in row.iter().enumerate() {
                let cell = self.cell(r, c, content, table.aligns[c]);
                cell.set_extra_menu(Some(menu));
                self.grid.attach(&cell, c as i32, r as i32, 1, 1);
                line.push(cell);
            }
            cells.push(line);
        }
        *self.cells.borrow_mut() = cells;
        self.filling.set(false);
    }

    fn cell(self: &Rc<Self>, r: usize, c: usize, content: &str, align: Align) -> gtk::Text {
        let cell = gtk::Text::new();
        cell.set_text(content);
        cell.set_enable_undo(false);
        cell.set_propagate_text_width(true);
        cell.set_width_chars(4);
        cell.set_hexpand(true);
        cell.set_alignment(match align {
            Align::Center => 0.5,
            Align::Right => 1.0,
            _ => 0.0,
        });
        cell.add_css_class(if r == 0 { "md-th" } else { "md-td" });
        if r > 0 && r % 2 == 0 {
            cell.add_css_class("md-even");
        }
        self.style(&cell);
        let weak = Rc::downgrade(self);
        cell.connect_changed(move |cell| {
            if let Some(t) = weak.upgrade() {
                t.typed(r, c, cell);
            }
        });
        cell.connect_cursor_position_notify(glib::clone!(
            #[weak(rename_to = t)]
            self,
            move |cell| t.style(cell)
        ));
        let weak = Rc::downgrade(self);
        cell.connect_has_focus_notify(move |cell| {
            if let Some(t) = weak.upgrade() {
                if cell.has_focus() {
                    t.widget.add_css_class("active");
                } else {
                    t.widget.remove_css_class("active");
                }
                if cell.has_focus() {
                    t.current.set((r, c));
                    t.mark_place(r, c);
                }
                t.style(cell);
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak: Weak<TableView> = Rc::downgrade(self);
        let owner = cell.downgrade();
        keys.connect_key_pressed(move |_, key, _, state| {
            let (Some(t), Some(cell)) = (weak.upgrade(), owner.upgrade()) else { return glib::Propagation::Proceed };
            if t.key(r, c, &cell, key, state) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
        cell.add_controller(keys);
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (weak, owner) = (Rc::downgrade(self), cell.downgrade());
        click.connect_pressed(move |g, _, _, _| {
            let (Some(t), Some(cell)) = (weak.upgrade(), owner.upgrade()) else { return };
            if !g.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                return;
            }
            // The only link in the cell, or the one at the cursor.
            let text = cell.text().to_string();
            let links = shape::cell(&text).links;
            let at = byte_of(&text, cell.position());
            let link = links.iter().find(|l| l.start <= at && at <= l.end).or(links.first());
            if let (Some(link), Some(view)) = (link, t.view.upgrade()) {
                g.set_state(gtk::EventSequenceState::Claimed);
                if let Some(f) = view.imp().on_link.get() {
                    f(&link.target);
                }
            }
        });
        cell.add_controller(click);
        cell
    }

    /// Shows the Markdown in a cell the way it is meant, its syntax only around the cursor.
    fn style(&self, cell: &gtk::Text) {
        let text = cell.text().to_string();
        let shape = shape::cell(&text);
        let selection = cell.has_focus().then(|| {
            let (a, b) = cell.selection_bounds().unwrap_or((cell.position(), cell.position()));
            (byte_of(&text, a), byte_of(&text, b))
        });
        let attrs = pango::AttrList::new();
        let add = |start: usize, end: usize, mut a: pango::Attribute| {
            a.set_start_index(start as u32);
            a.set_end_index(end as u32);
            attrs.insert(a);
        };
        let color = |c: &gdk::RGBA, back: bool| {
            let part = |v: f32| (v * 65535.0) as u16;
            let (r, g, b) = (part(c.red()), part(c.green()), part(c.blue()));
            if back { pango::AttrColor::new_background(r, g, b) } else { pango::AttrColor::new_foreground(r, g, b) }
        };
        let gray = gdk::RGBA::new(0.5, 0.5, 0.5, 1.0);
        for s in &shape.styles {
            let put = |a: pango::Attribute| add(s.start, s.end, a);
            match s.style {
                Style::Bold => put(pango::AttrInt::new_weight(pango::Weight::Bold).upcast()),
                Style::Italic => put(pango::AttrInt::new_style(pango::Style::Italic).upcast()),
                Style::Strike => put(pango::AttrInt::new_strikethrough(true).upcast()),
                Style::Underline => put(pango::AttrInt::new_underline(pango::Underline::Single).upcast()),
                Style::Code | Style::Math => {
                    put(pango::AttrString::new_family("monospace").upcast());
                    put(color(&gray, true).upcast());
                    put(pango::AttrInt::new_background_alpha(11_800).upcast());
                }
                Style::Highlight => {
                    put(color(&gdk::RGBA::new(0.96, 0.83, 0.18, 1.0), true).upcast());
                    put(pango::AttrInt::new_background_alpha(29_000).upcast());
                }
                Style::Link => {
                    let accent = self.view.upgrade().map_or(gray, |v| v.named_color("accent_color"));
                    put(color(&accent, false).upcast());
                    put(pango::AttrInt::new_underline(pango::Underline::Single).upcast());
                }
                Style::Superscript => {
                    put(pango::AttrFloat::new_scale(0.8).upcast());
                    put(pango::AttrInt::new_rise(5 * pango::SCALE).upcast());
                }
                Style::Subscript => {
                    put(pango::AttrFloat::new_scale(0.8).upcast());
                    put(pango::AttrInt::new_rise(-3 * pango::SCALE).upcast());
                }
                Style::Dim => put(color(&gray, false).upcast()),
                Style::Heading(_) | Style::Done => {}
            }
        }
        for h in &shape.hidden {
            if h.applies(selection) {
                add(h.start, h.end, pango::AttrSize::new(1).upcast());
                add(h.start, h.end, pango::AttrInt::new_foreground_alpha(1).upcast());
            } else {
                add(h.start, h.end, color(&gray, false).upcast());
            }
        }
        cell.set_attributes(Some(&attrs));
    }

    // ---- editing ----------------------------------------------------------------------------

    fn typed(&self, r: usize, c: usize, cell: &gtk::Text) {
        if self.filling.get() {
            return;
        }
        // A cell is one line: line breaks in it are written as tags.
        self.table.borrow_mut().rows[r][c] = cell.text().replace('\n', "<br>");
        self.style(cell);
        self.write(r, c, false);
    }

    /// Writes the table into the note, the cursor in the given cell.
    fn write(&self, r: usize, c: usize, command: bool) {
        let Some(view) = self.view.upgrade() else { return };
        let new = self.table.borrow().source();
        let Some((start, old)) = self.found(&view) else { return };
        *self.source.borrow_mut() = new.clone();
        let at = start + table::cell_end(&new, r, c);
        view.apply_as(&Edit::replace(start, start + old, new, at), command);
    }

    /// Where the table is in the text, and how long its source is.
    fn found(&self, view: &LiveView) -> Option<(usize, usize)> {
        let placed = view.imp().placed.borrow();
        let p = placed.iter().find(|p| p.table.as_ref().is_some_and(|t| std::ptr::eq(&**t, self)))?;
        Some((p.start, self.source.borrow().len()))
    }

    /// The note's cursor follows the cell being edited, so undo and commands know where it was.
    fn mark_place(&self, r: usize, c: usize) {
        let Some(view) = self.view.upgrade() else { return };
        if let Some((start, _)) = self.found(&view) {
            let at = start + table::cell_end(&self.source.borrow(), r, c);
            view.select(at, at);
        }
    }

    pub fn focus(&self, r: usize, c: usize, at_end: bool) {
        let cells = self.cells.borrow();
        let row = &cells[r.min(cells.len() - 1)];
        let cell = row[c.min(row.len() - 1)].clone();
        drop(cells);
        cell.grab_focus_without_selecting();
        cell.set_position(if at_end { -1 } else { 0 });
        // Into view, for a table that is wider than the text.
        if let Some(b) = cell.compute_bounds(&self.grid) {
            let adj = self.scroll.hadjustment();
            adj.clamp_page(b.x() as f64, (b.x() + b.width()) as f64);
        }
    }

    pub fn has_focus(&self) -> bool {
        self.cells.borrow().iter().flatten().any(|c| c.has_focus())
    }

    /// Changes the table as a whole: the note then shows a new grid, which takes the focus.
    fn change(&self, r: usize, c: usize, f: impl FnOnce(&mut Table)) {
        let mut table = self.table.borrow().clone();
        f(&mut table);
        let Some(view) = self.view.upgrade() else { return };
        let Some((start, old)) = self.found(&view) else { return };
        let new = table.source();
        let at = start + table::cell_end(&new, r.min(table.rows.len() - 1), c.min(table.columns() - 1));
        view.apply(&Edit::replace(start, start + old, new, at));
        view.focus_table_at_cursor();
    }

    fn act(&self, name: &str) {
        let (r, c) = self.current.get();
        match name {
            "row-above" => self.change(r.max(1), c, |t| t.insert_row(r)),
            "row-below" => self.change(r + 1, c, |t| t.insert_row(r + 1)),
            "remove-row" => self.change(r.saturating_sub(1), c, |t| t.remove_row(r)),
            "column-before" => self.change(r, c, |t| t.insert_column(c)),
            "column-after" => self.change(r, c + 1, |t| t.insert_column(c + 1)),
            "remove-column" => self.change(r, c.saturating_sub(1), |t| t.remove_column(c)),
            "left" => self.change(r, c, |t| t.aligns[c] = Align::Left),
            "centre" => self.change(r, c, |t| t.aligns[c] = Align::Center),
            "right" => self.change(r, c, |t| t.aligns[c] = Align::Right),
            _ => self.remove(),
        }
    }

    /// Takes the table out of the note.
    fn remove(&self) {
        let Some(view) = self.view.upgrade() else { return };
        let Some((start, len)) = self.found(&view) else { return };
        view.grab_focus();
        view.apply(&Edit::replace(start, start + len, "", start));
    }

    /// A formatting command for the cell with the cursor. False: not one for cells.
    pub fn command(&self, name: &str) -> bool {
        let (r, c) = self.current.get();
        let Some(cell) = self.cells.borrow().get(r).and_then(|row| row.get(c)).cloned() else { return false };
        let text = cell.text().to_string();
        let (a, b) = cell.selection_bounds().unwrap_or((cell.position(), cell.position()));
        let selection = (byte_of(&text, a), byte_of(&text, b));
        let edit = match (inline_of(name), name) {
            (Some(inline), _) => commands::toggle_inline(&text, selection, inline),
            (_, "clear") => commands::clear_format(&text, selection),
            (_, "link") => commands::link(&text, selection, ""),
            _ => return false,
        };
        let new = edit.apply(&text);
        cell.set_text(&new);
        let chars = |byte: usize| new[..byte].chars().count() as i32;
        cell.select_region(chars(edit.selection.0), chars(edit.selection.1));
        true
    }

    fn key(self: &Rc<Self>, r: usize, c: usize, cell: &gtk::Text, key: gdk::Key, state: gdk::ModifierType) -> bool {
        let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
        let Some(view) = self.view.upgrade() else { return false };
        let (rows, columns) = (self.table.borrow().rows.len(), self.table.borrow().columns());
        let at = cell.position();
        let length = cell.text_length() as i32;
        let selected = cell.selection_bounds().is_some_and(|(a, b)| a != b);
        match key {
            gdk::Key::Tab | gdk::Key::ISO_Left_Tab if !ctrl => {
                if shift || key == gdk::Key::ISO_Left_Tab {
                    match (r, c) {
                        (0, 0) => self.leave(&view, true),
                        (_, 0) => self.focus(r - 1, columns - 1, true),
                        _ => self.focus(r, c - 1, true),
                    }
                } else if c + 1 < columns {
                    self.focus(r, c + 1, true);
                } else if r + 1 < rows {
                    self.focus(r + 1, 0, true);
                } else {
                    self.change(rows, 0, |t| t.insert_row(rows));
                }
            }
            gdk::Key::Return | gdk::Key::KP_Enter if ctrl => self.change(r + 1, 0, |t| t.insert_row(r + 1)),
            gdk::Key::BackSpace if ctrl && shift => self.act("remove-row"),
            gdk::Key::BackSpace if at == 0 && !selected && !ctrl => {
                // Out of a table with nothing in it: it goes.
                if self.table.borrow().rows.iter().flatten().all(|c| c.trim().is_empty()) {
                    self.remove();
                } else if c > 0 {
                    self.focus(r, c - 1, true);
                } else if r > 0 {
                    self.focus(r - 1, columns - 1, true);
                } else {
                    self.leave(&view, true);
                }
            }
            gdk::Key::Up if r > 0 => self.focus(r - 1, c, true),
            gdk::Key::Up => self.leave(&view, true),
            gdk::Key::Down | gdk::Key::Return | gdk::Key::KP_Enter if r + 1 < rows => self.focus(r + 1, c, true),
            gdk::Key::Down | gdk::Key::Return | gdk::Key::KP_Enter => self.leave(&view, false),
            gdk::Key::Left if at == 0 && !shift && !ctrl && !selected => match (r, c) {
                (0, 0) => self.leave(&view, true),
                (_, 0) => self.focus(r - 1, columns - 1, true),
                _ => self.focus(r, c - 1, true),
            },
            gdk::Key::Right if at == length && !shift && !ctrl && !selected => {
                if c + 1 < columns {
                    self.focus(r, c + 1, false);
                } else if r + 1 < rows {
                    self.focus(r + 1, 0, false);
                } else {
                    self.leave(&view, false);
                }
            }
            _ => return view.shortcut(key, state),
        }
        true
    }

    /// Moves the cursor out of the table, above or below it.
    fn leave(&self, view: &LiveView, up: bool) {
        let Some((start, len)) = self.found(view) else { return };
        let text = view.text();
        let end = start + len;
        view.grab_focus();
        if up {
            if start == 0 {
                // Nothing above: make room.
                view.apply(&Edit::replace(0, 0, "\n\n", 0));
                return;
            }
            let at = live::rest_place(&text, start - 1, false, true);
            view.select(at, at);
        } else if text[end..].trim().is_empty() {
            view.apply(&live::leave_block(&text, end));
        } else {
            let at = live::rest_place(&text, end + 1, false, false);
            view.select(at, at);
        }
        view.scroll_mark_onscreen(&view.buffer().get_insert());
    }
}

impl LiveView {
    /// An empty frame lying over the text. GTK doesn't let go of a widget once it was added there
    /// (`remove` does nothing), so frames are hidden and used again.
    fn take_frame(&self) -> gtk::Box {
        if let Some(frame) = self.imp().frames.borrow_mut().pop() {
            self.move_overlay(&frame, 0, AWAY);
            frame.set_visible(true);
            return frame;
        }
        let frame = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        frame.add_css_class("table-frame");
        self.add_overlay(&frame, 0, AWAY);
        frame
    }

    pub(super) fn give_back_frame(&self, frame: &gtk::Box) {
        while let Some(child) = frame.first_child() {
            frame.remove(&child);
        }
        frame.set_visible(false);
        frame.remove_css_class("active");
        self.imp().frames.borrow_mut().push(frame.clone());
    }

    /// The table with the cursor in one of its cells.
    pub(super) fn focused_table(&self) -> Option<Rc<TableView>> {
        self.imp().placed.borrow().iter().filter_map(|p| p.table.clone()).find(|t| t.has_focus())
    }

    /// When the note's cursor is in a table's source, moves on to the cell there.
    pub(super) fn focus_table_at_cursor(&self) -> bool {
        let (a, b) = self.selection();
        if a != b {
            return false;
        }
        let found = {
            let placed = self.imp().placed.borrow();
            placed
                .iter()
                .find(|p| p.start <= a && a <= p.start + p.key_len())
                .and_then(|p| p.table.clone().map(|t| (t, a - p.start)))
        };
        let Some((table, at)) = found else { return false };
        let (r, c) = table::cell_at(&table.source(), at);
        table.focus(r, c, true);
        true
    }
}

fn byte_of(text: &str, chars: i32) -> usize {
    text.char_indices().nth(chars.max(0) as usize).map_or(text.len(), |(i, _)| i)
}
