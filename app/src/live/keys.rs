//! Keys, clicks and commands of the live editor.

use super::{LiveView, Spot};
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib};
use pigeon_core::commands::{self, Inline, ListKind};
use pigeon_core::live;
use pigeon_core::markdown::BlockKind;
use pigeon_core::markdown::shape::Role;
use pigeon_core::markdown::table::Table;
use std::time::Duration;

/// Every command: its name, what the menu calls it and its keys.
const COMMANDS: &[(&str, &str, &str)] = &[
    ("h1", "Heading 1", "<Control>1"),
    ("h2", "Heading 2", "<Control>2"),
    ("h3", "Heading 3", "<Control>3"),
    ("h4", "Heading 4", "<Control>4"),
    ("h5", "Heading 5", "<Control>5"),
    ("h6", "Heading 6", "<Control>6"),
    ("h0", "Paragraph", "<Control>0"),
    ("bigger", "Larger Heading", "<Control>equal"),
    ("smaller", "Smaller Heading", "<Control>minus"),
    ("bullets", "Bulleted List", "<Control><Shift>bracketright"),
    ("numbers", "Numbered List", "<Control><Shift>bracketleft"),
    ("tasks", "Task List", "<Control><Shift>x"),
    ("quote", "Quote", "<Control><Shift>q"),
    ("code-block", "Code Block", "<Control><Shift>k"),
    ("math-block", "Formula Block", "<Control><Shift>m"),
    ("table", "Table", "<Control>t"),
    ("rule", "Horizontal Line", ""),
    ("bold", "Bold", "<Control>b"),
    ("italic", "Italic", "<Control>i"),
    ("underline", "Underline", "<Control>u"),
    ("strike", "Strikethrough", "<Alt><Shift>5"),
    ("code", "Code", "<Control><Shift>grave"),
    ("highlight", "Highlight", "<Control><Shift>h"),
    ("math", "Formula", ""),
    ("clear", "Clear Formatting", "<Control>backslash"),
    ("link", "Link", "<Control>k"),
    ("image", "Picture…", "<Control><Shift>i"),
];

fn section(names: &[&str]) -> gio::Menu {
    let menu = gio::Menu::new();
    for name in names {
        let Some((_, label, accel)) = COMMANDS.iter().find(|c| c.0 == *name) else { continue };
        let item = gio::MenuItem::new(Some(label), Some(&format!("win.format::{name}")));
        if !accel.is_empty() {
            item.set_attribute_value("accel", Some(&accel.to_variant()));
        }
        menu.append_item(&item);
    }
    menu
}

pub fn menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let paragraph = gio::Menu::new();
    paragraph.append_section(None, &section(&["h1", "h2", "h3", "h4", "h5", "h6", "h0"]));
    paragraph.append_section(None, &section(&["bigger", "smaller"]));
    paragraph.append_section(None, &section(&["bullets", "numbers", "tasks", "quote"]));
    menu.append_submenu(Some("Paragraph"), &paragraph);
    let format = gio::Menu::new();
    format.append_section(None, &section(&["bold", "italic", "underline", "strike", "highlight", "code", "math"]));
    format.append_section(None, &section(&["clear"]));
    menu.append_submenu(Some("Format"), &format);
    menu.append_submenu(Some("Insert"), &section(&["link", "image", "table", "code-block", "math-block", "rule"]));
    menu
}

/// The command a key press asks for.
fn command_for(key: gdk::Key, state: gdk::ModifierType) -> Option<&'static str> {
    let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
    let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
    let alt = state.contains(gdk::ModifierType::ALT_MASK);
    use gdk::Key as K;
    Some(match (ctrl, shift, alt) {
        (true, false, false) => match key {
            K::b => "bold",
            K::i => "italic",
            K::u => "underline",
            K::k => "link",
            K::t => "table",
            K::backslash => "clear",
            K::equal | K::plus => "bigger",
            K::minus => "smaller",
            K::_0 | K::KP_0 => "h0",
            K::_1 | K::KP_1 => "h1",
            K::_2 | K::KP_2 => "h2",
            K::_3 | K::KP_3 => "h3",
            K::_4 | K::KP_4 => "h4",
            K::_5 | K::KP_5 => "h5",
            K::_6 | K::KP_6 => "h6",
            _ => return None,
        },
        (true, true, false) => match key {
            K::K | K::k => "code-block",
            K::M | K::m => "math-block",
            K::Q | K::q => "quote",
            K::X | K::x => "tasks",
            K::H | K::h => "highlight",
            K::I | K::i => "image",
            K::bracketright | K::braceright => "bullets",
            K::bracketleft | K::braceleft => "numbers",
            K::grave | K::asciitilde | K::dead_grave | K::dead_tilde => "code",
            _ => return None,
        },
        (false, true, true) if matches!(key, K::_5 | K::percent) => "strike",
        _ => return None,
    })
}

/// The inline style a command puts on words.
pub fn inline_of(command: &str) -> Option<Inline> {
    Some(match command {
        "bold" => Inline::Bold,
        "italic" => Inline::Italic,
        "underline" => Inline::Underline,
        "strike" => Inline::Strike,
        "code" => Inline::Code,
        "highlight" => Inline::Highlight,
        "math" => Inline::Math,
        _ => return None,
    })
}

impl LiveView {
    /// Undo, redo and the formatting keys. They work in the cells of tables too.
    pub(super) fn shortcut(&self, key: gdk::Key, state: gdk::ModifierType) -> bool {
        let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK) && !state.contains(gdk::ModifierType::ALT_MASK);
        let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
        match key {
            gdk::Key::z | gdk::Key::Z if ctrl && !shift => self.undo(),
            gdk::Key::z | gdk::Key::Z if ctrl => self.redo(),
            gdk::Key::y if ctrl => self.redo(),
            _ => match command_for(key, state) {
                Some(c) => self.command(c),
                None => return false,
            },
        }
        true
    }

    /// Does what a menu item or shortcut is named after.
    pub fn command(&self, name: &str) {
        let table = self.focused_table();
        if let Some(t) = &table {
            if t.command(name) {
                return;
            }
            // Anything else goes to where the table is.
            self.grab_focus();
        }
        let text = self.text();
        let selection = self.selection();
        let at = selection.0;
        let edit = match name {
            "clear" => commands::clear_format(&text, selection),
            "bigger" => commands::shift_heading(&text, selection, -1),
            "smaller" => commands::shift_heading(&text, selection, 1),
            "bullets" => commands::toggle_list(&text, selection, ListKind::Bullet),
            "numbers" => commands::toggle_list(&text, selection, ListKind::Number),
            "tasks" => commands::toggle_list(&text, selection, ListKind::Task),
            "quote" => commands::toggle_quote(&text, selection),
            "code-block" => commands::code_block(&text, selection),
            "math-block" => commands::insert_block(&text, at, "$$\n\n$$", 3),
            "rule" => {
                let edit = commands::insert_block(&text, at, "---", 3);
                live::Edit::between(&text, &edit.apply(&text), edit.selection)
            }
            "table" => commands::insert_block(&text, at, &Table::new(3, 2).source(), 2),
            "link" => {
                self.link_command();
                return;
            }
            "image" => {
                self.choose_picture();
                return;
            }
            n => match (inline_of(n), n.strip_prefix('h').and_then(|l| l.parse().ok())) {
                (Some(inline), _) => commands::toggle_inline(&text, selection, inline),
                (_, Some(level)) if level <= 6 => {
                    // The same heading again: back to a paragraph.
                    let level = if commands::heading_at(&text, at) == level { 0 } else { level };
                    commands::set_heading(&text, selection, level)
                }
                _ => return,
            },
        };
        self.apply(&edit);
        if name == "rule" {
            // On below the line, not on it.
            self.apply(&live::leave_block(&self.text(), self.cursor()));
        }
        if !self.focus_table_at_cursor() {
            self.grab_focus();
        }
    }

    /// A link around the selection, to the address in the clipboard if there is one.
    fn link_command(&self) {
        let v = self.downgrade();
        glib::spawn_future_local(async move {
            let Some(view) = v.upgrade() else { return };
            let read = view.clipboard().read_text_future();
            let copied = glib::future_with_timeout(Duration::from_millis(500), read).await;
            let copied = copied.ok().and_then(Result::ok).flatten().map(|t| t.trim().to_string()).unwrap_or_default();
            let address = (copied.starts_with("http://") || copied.starts_with("https://"))
                && !copied.contains(char::is_whitespace);
            view.apply(&commands::link(&view.text(), view.selection(), if address { &copied } else { "" }));
            view.grab_focus();
        });
    }

    pub(super) fn setup_keys(&self) {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let v = self.downgrade();
        keys.connect_key_pressed(move |_, key, _, state| match v.upgrade() {
            // Keys in a table's cells pass through here too.
            Some(v) if v.has_focus() && !v.imp().composing.get() && v.press(key, state) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        self.add_controller(keys);
    }

    fn press(&self, key: gdk::Key, state: gdk::ModifierType) -> bool {
        if self.shortcut(key, state) {
            return true;
        }
        let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
        let alt = state.intersects(gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK);
        let text = self.text();
        let selection = self.selection();
        match key {
            gdk::Key::V | gdk::Key::v if ctrl && shift => self.paste(true),
            gdk::Key::Return | gdk::Key::KP_Enter if !alt => {
                let edit = match (ctrl, shift) {
                    (true, _) => live::leave_block(&text, selection.1),
                    (_, true) => live::soft_break(&text, selection),
                    _ => live::enter(&text, selection),
                };
                self.apply(&edit);
                self.focus_table_at_cursor();
            }
            gdk::Key::Tab | gdk::Key::KP_Tab | gdk::Key::ISO_Left_Tab if !ctrl && !alt => self.tab(shift),
            _ => {
                let Some(c) = key.to_unicode().filter(|c| !c.is_control() && !ctrl && !alt) else { return false };
                if let Some(edit) = live::typed(&text, selection, c) {
                    self.apply_as(&edit, selection.0 != selection.1);
                    return true;
                }
                if text[selection.0..selection.1].contains('\n') {
                    self.apply(&live::delete_selection(&text, selection));
                }
                return false;
            }
        }
        true
    }

    fn tab(&self, back: bool) {
        let text = self.text();
        let selection = self.selection();
        if live::in_list(&text, selection.0) {
            let edit = if back { live::outdent(&text, selection) } else { live::indent(&text, selection) };
            if let Some(edit) = edit {
                self.apply(&edit);
            }
            return;
        }
        // Spaces before a paragraph would turn it into code: only where the text is code already.
        if self.role_at(selection.0) != Some(Role::Code) {
            return;
        }
        let line = text[..selection.0].rfind('\n').map_or(0, |i| i + 1);
        let edit = if back {
            let spaces = text[line..].bytes().take(4).take_while(|b| *b == b' ').count();
            live::Edit::replace(line, line + spaces, "", selection.0.saturating_sub(spaces).max(line))
        } else {
            live::Edit::replace(selection.0, selection.1, "    ", selection.0 + 4)
        };
        self.apply(&edit);
    }

    fn role_at(&self, at: usize) -> Option<Role> {
        let placed = self.imp().placed.borrow();
        let p = &placed[placed.partition_point(|p| p.start <= at).checked_sub(1)?];
        p.shape.line_at(at - p.start).map(|l| l.role)
    }

    /// Whether the cursor is where the text of its line starts, after any hidden syntax.
    pub(super) fn at_line_start(&self) -> bool {
        let at = self.cursor();
        let placed = self.imp().placed.borrow();
        let Some(p) = placed.partition_point(|p| p.start <= at).checked_sub(1).map(|i| &placed[i]) else { return true };
        p.shape.line_at(at - p.start).is_some_and(|l| l.content >= at - p.start)
    }

    /// Backspace (−1) or Delete (1). False when the view should just delete one character itself.
    pub(super) fn delete_key(&self, direction: i32) -> bool {
        let text = self.text();
        let selection = self.selection();
        let edit = if selection.0 != selection.1 {
            Some(live::delete_selection(&text, selection))
        } else if direction < 0 {
            live::backspace(&text, selection.0)
        } else {
            live::delete_forward(&text, selection.0)
        };
        let Some(edit) = edit else { return false };
        self.apply_as(&edit, selection.0 != selection.1);
        self.focus_table_at_cursor();
        true
    }

    /// Moves the cursor with `step` and on from places where it has no business: hidden syntax,
    /// the space between two blocks.
    pub(super) fn move_and_rest(&self, kind: gtk::MovementStep, count: i32, extend: bool, step: &dyn Fn()) {
        let before = self.cursor();
        step();
        if extend {
            return;
        }
        let text = self.text();
        let back = count < 0;
        let vertical = matches!(kind, gtk::MovementStep::DisplayLines | gtk::MovementStep::Pages);
        // Home stays on its line; the left arrow goes on to the line above.
        let by_letters = matches!(
            kind,
            gtk::MovementStep::LogicalPositions | gtk::MovementStep::VisualPositions | gtk::MovementStep::Words
        );
        for _ in 0..4 {
            let at = self.cursor();
            let rest = live::rest_place(&text, at, back && by_letters, back && vertical);
            if rest == at {
                break;
            }
            let other_line = text[rest.min(at)..rest.max(at)].contains('\n');
            if vertical && other_line && kind == gtk::MovementStep::DisplayLines {
                // On by another line, which keeps the column the cursor is in.
                step();
                if self.cursor() != at {
                    continue;
                }
            }
            self.select(rest, rest);
            break;
        }
        // Down from the last line of code: out of it.
        if vertical && !back && self.cursor() == before && self.ends_in_box() {
            self.apply(&live::leave_block(&text, before));
        }
        self.focus_table_at_cursor();
    }

    /// Whether the note ends in a block that has no place to type below it.
    fn ends_in_box(&self) -> bool {
        self.imp().placed.borrow().last().is_some_and(|p| {
            matches!(
                p.kind,
                BlockKind::Code
                    | BlockKind::Math
                    | BlockKind::Table
                    | BlockKind::Hr
                    | BlockKind::Html
                    | BlockKind::FrontMatter
            )
        })
    }

    // ---- the mouse --------------------------------------------------------------------------

    pub(super) fn setup_clicks(&self) {
        // Which button is down, whoever ends up handling it.
        let buttons = gtk::EventControllerLegacy::new();
        buttons.set_propagation_phase(gtk::PropagationPhase::Capture);
        let v = self.downgrade();
        buttons.connect_event(move |_, event| {
            if let Some(v) = v.upgrade() {
                v.measure();
                match event.event_type() {
                    gdk::EventType::ButtonPress => v.imp().pressed.set(true),
                    gdk::EventType::ButtonRelease | gdk::EventType::TouchEnd => {
                        v.imp().pressed.set(false);
                        let v = v.downgrade();
                        // After the view itself has handled it.
                        glib::idle_add_local_full(glib::Priority::DEFAULT, move || {
                            if let Some(v) = v.upgrade() {
                                v.clicked();
                            }
                            glib::ControlFlow::Break
                        });
                    }
                    _ => {}
                }
            }
            glib::Propagation::Proceed
        });
        self.add_controller(buttons);

        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let v = self.downgrade();
        click.connect_pressed(move |g, _, x, y| {
            let Some(v) = v.upgrade() else { return };
            // Not for clicks in a table, which is a child of the view.
            let mut at = v.pick(x, y, gtk::PickFlags::DEFAULT);
            while let Some(w) = at.filter(|w| *w != v) {
                if w.has_css_class("table-frame") {
                    return;
                }
                at = w.parent();
            }
            if let Some((area, spot)) = v.spot_at(x, y) {
                g.set_state(gtk::EventSequenceState::Claimed);
                match spot {
                    Spot::Task(at) => {
                        if let Some(edit) = live::toggle_task(&v.text(), at) {
                            // The cursor stays: ticking a task off isn't editing it.
                            let (a, b) = v.selection();
                            v.apply(&live::Edit { selection: (a, b), ..edit });
                        }
                    }
                    Spot::Language(at) => v.ask_language(at, &area),
                }
                return;
            }
            if g.current_event_state().contains(gdk::ModifierType::CONTROL_MASK)
                && let Some(at) = v.text_at(x, y)
                && v.link_at(at).is_some()
            {
                g.set_state(gtk::EventSequenceState::Claimed);
                v.imp().pressed.set(false);
                v.follow(at);
                return;
            }
            // Below the last block: on from there.
            let (_, by) = v.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
            let (top, height) = v.line_yrange(&v.buffer().end_iter());
            if by > top + height && v.ends_in_box() && v.note().is_some() {
                g.set_state(gtk::EventSequenceState::Claimed);
                v.grab_focus();
                v.apply(&live::leave_block(&v.text(), v.text().len()));
            }
        });
        self.add_controller(click);

        let motion = gtk::EventControllerMotion::new();
        let v = self.downgrade();
        motion.connect_motion(move |m, x, y| {
            let Some(v) = v.upgrade() else { return };
            let ctrl = m.current_event_state().contains(gdk::ModifierType::CONTROL_MASK);
            let hand = v.spot_at(x, y).is_some() || ctrl && v.text_at(x, y).is_some_and(|at| v.link_at(at).is_some());
            v.set_cursor_from_name(Some(if hand { "pointer" } else { "text" }));
        });
        self.add_controller(motion);

        self.set_has_tooltip(true);
        self.connect_query_tooltip(|v, x, y, keyboard, tooltip| {
            let target = (!keyboard).then(|| v.text_at(x as f64, y as f64)).flatten().and_then(|at| v.link_at(at));
            let Some(target) = target else { return false };
            tooltip.set_text(Some(&format!("{}\nCtrl+Click to open", target.trim_start_matches("wiki:"))));
            true
        });
        self.set_extra_menu(Some(&menu()));
    }

    /// After a click: the cursor goes to the nearest place it may be, and the syntax there shows.
    fn clicked(&self) {
        let (a, b) = self.selection();
        if a == b && self.has_focus() {
            let rest = live::rest_place(&self.text(), a, false, false);
            if rest != a {
                self.select(rest, rest);
            }
            self.focus_table_at_cursor();
        }
        self.refresh();
    }

    /// Asks for the language of the code block at `at`.
    fn ask_language(&self, at: usize, area: &gtk::graphene::Rect) {
        let (x, y) = self.buffer_to_window_coords(gtk::TextWindowType::Widget, area.x() as i32, area.y() as i32);
        let current = {
            let placed = self.imp().placed.borrow();
            placed.iter().find(|p| p.start == at).and_then(|p| p.shape.language.clone()).unwrap_or_default()
        };
        let entry = gtk::Entry::builder().text(&current).placeholder_text("Language, like python").build();
        let popover = gtk::Popover::builder().child(&entry).build();
        popover.set_parent(self);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x, y, area.width() as i32, area.height() as i32)));
        let (v, p) = (self.clone(), popover.clone());
        entry.connect_activate(move |e| {
            if let Some(edit) = commands::set_language(&v.text(), at, e.text().trim()) {
                v.apply(&edit);
            }
            p.popdown();
        });
        let v = self.downgrade();
        popover.connect_closed(move |p| {
            let (p, v) = (p.clone(), v.clone());
            glib::idle_add_local_once(move || {
                p.unparent();
                if let Some(v) = v.upgrade() {
                    v.grab_focus();
                }
            });
        });
        popover.popup();
        entry.grab_focus();
    }
}
