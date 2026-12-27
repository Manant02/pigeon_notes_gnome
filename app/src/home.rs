//! The Home tab: every note at a glance, like the start screen on the phone. Quick notes on the
//! left; on the right the pages as tiles and below them the tagged notes behind a row of filters.

use crate::tiles::{self, Flow, Tiles, add_tile, note_tile, page_tile};
use adw::prelude::*;
use gtk::{gdk, glib};
use pigeon_core::folder_tree;
use pigeon_core::library::{Note, Page, Structure};
use pigeon_core::page_prefs::PagePrefs;
use pigeon_core::paths;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// What the user did on the Home tab.
pub enum Event {
    Open(String),
    OpenFolder(String),
    NoteMenu(String, gtk::Widget, f64, f64),
    PageMenu(String, gtk::Widget, f64, f64),
    TagMenu(String, gtk::Widget, f64, f64),
    NewPage,
    NewTag,
    /// A page was dragged before another, or to the end.
    PlacePage(String, Option<String>),
    /// A note was dropped on a tag; `None`: on Untagged.
    TagNote(String, Option<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Filter {
    All,
    Untagged,
    Tag(String),
}

pub struct Home {
    /// The tab with its header bar.
    pub widget: adw::ToolbarView,
    stack: gtk::Stack,
    left_scroll: gtk::ScrolledWindow,
    right_scroll: gtk::ScrolledWindow,
    narrow_scroll: gtk::ScrolledWindow,
    left: gtk::Box,
    right: gtk::Box,
    quick: Tiles,
    quick_empty: gtk::Label,
    pages: Tiles,
    pills: Flow,
    tagged: Tiles,
    tagged_empty: gtk::Label,
    results: Tiles,
    search_bar: gtk::SearchBar,
    search: gtk::SearchEntry,
    filter: RefCell<Filter>,
    shown: RefCell<(Structure, PagePrefs)>,
    notes: RefCell<Vec<Note>>,
    narrow: Cell<bool>,
    on_event: Rc<dyn Fn(Event)>,
}

fn title(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    l.add_css_class("heading");
    l
}

fn dim(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    l.set_wrap(true);
    l.add_css_class("dim-label");
    l
}

fn scroll() -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build()
}

/// Calls `f` with where the widget was right-clicked (or long-pressed).
pub fn on_menu(widget: &impl IsA<gtk::Widget>, f: impl Fn(gtk::Widget, f64, f64) + 'static) {
    let f = Rc::new(f);
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
    let g = f.clone();
    click.connect_pressed(move |c, _, x, y| {
        c.set_state(gtk::EventSequenceState::Claimed);
        g(c.widget().unwrap(), x, y);
    });
    widget.add_controller(click);
    let press = gtk::GestureLongPress::builder().touch_only(true).build();
    press.connect_pressed(move |c, x, y| {
        c.set_state(gtk::EventSequenceState::Claimed);
        f(c.widget().unwrap(), x, y);
    });
    widget.add_controller(press);
}

/// Lets a widget be dragged as `kind:path`.
pub fn draggable(widget: &impl IsA<gtk::Widget>, kind: &str, path: &str) {
    let drag = gtk::DragSource::builder().actions(gdk::DragAction::MOVE).build();
    drag.set_content(Some(&gdk::ContentProvider::for_value(&format!("{kind}:{path}").to_value())));
    drag.connect_drag_begin(|d, _| {
        if let Some(w) = d.widget() {
            d.set_icon(Some(&gtk::WidgetPaintable::new(Some(&w))), 0, 0);
        }
    });
    widget.add_controller(drag);
}

/// Calls `f` with the path of what is dropped on the widget, if it is of the given kind.
pub fn droppable(widget: &impl IsA<gtk::Widget>, kind: &'static str, f: impl Fn(String) + 'static) {
    let drop = gtk::DropTarget::new(glib::Type::STRING, gdk::DragAction::MOVE);
    drop.connect_drop(move |_, value, _, _| {
        let text = value.get::<String>().unwrap_or_default();
        let Some(path) = text.strip_prefix(kind).and_then(|p| p.strip_prefix(':')) else { return false };
        let path = path.to_string();
        // What was dragged may be gone once this is done: let the drag end first.
        f(path);
        true
    });
    widget.add_controller(drop);
}

impl Home {
    pub fn new(on_event: Rc<dyn Fn(Event)>) -> Rc<Home> {
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&adw::WindowTitle::new("Home", "")));
        let new = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("New Quick Note")
            .action_name("win.new-note")
            .build();
        header.pack_start(&new);
        let search_button =
            gtk::ToggleButton::builder().icon_name("system-search-symbolic").tooltip_text("Search All Notes").build();
        header.pack_end(&search_button);
        let search = gtk::SearchEntry::builder().hexpand(true).placeholder_text("Search all notes").build();
        let search_clamp = adw::Clamp::builder().maximum_size(500).child(&search).build();
        let search_bar = gtk::SearchBar::builder().child(&search_clamp).build();
        show_at_once(&search_bar);
        search_bar.connect_entry(&search);
        search_bar.bind_property("search-mode-enabled", &search_button, "active").bidirectional().sync_create().build();

        let quick = Tiles::new(200, 0);
        let quick_empty = dim("No quick notes. Press + to write one.");
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
        panel.add_css_class("quick-panel");
        panel.append(&quick);
        panel.append(&quick_empty);
        let left = gtk::Box::new(gtk::Orientation::Vertical, 10);
        left.append(&title("Quick Notes"));
        left.append(&panel);

        let pages = Tiles::new(160, 128);
        let pills = Flow::new();
        let tagged = Tiles::new(230, 0);
        let tagged_empty = dim("");
        let right = gtk::Box::new(gtk::Orientation::Vertical, 10);
        right.append(&title("Pages"));
        right.append(&pages);
        let tags_title = title("Tags");
        tags_title.set_margin_top(14);
        right.append(&tags_title);
        right.append(&pills);
        right.append(&tagged);
        right.append(&tagged_empty);
        for b in [&left, &right] {
            b.add_css_class("home-column");
        }

        let (left_scroll, right_scroll, narrow_scroll) = (scroll(), scroll(), scroll());
        left_scroll.set_child(Some(&left));
        left_scroll.set_size_request(290, -1);
        right_scroll.set_child(Some(&right));
        right_scroll.set_hexpand(true);
        let wide = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        wide.append(&left_scroll);
        wide.append(&right_scroll);

        let results = Tiles::new(230, 0);
        results.add_css_class("home-column");
        let results_scroll = scroll();
        results_scroll.set_child(Some(&results));
        let nothing = adw::StatusPage::builder().icon_name("system-search-symbolic").title("Nothing Found").build();
        let stack = gtk::Stack::new();
        stack.add_named(&wide, Some("wide"));
        stack.add_named(&narrow_scroll, Some("narrow"));
        stack.add_named(&results_scroll, Some("results"));
        stack.add_named(&nothing, Some("nothing"));
        let widget = adw::ToolbarView::new();
        widget.add_top_bar(&header);
        widget.add_top_bar(&search_bar);
        widget.set_content(Some(&stack));

        let home = Rc::new(Home {
            widget,
            stack,
            left_scroll,
            right_scroll,
            narrow_scroll,
            left,
            right,
            quick,
            quick_empty,
            pages,
            pills,
            tagged,
            tagged_empty,
            results,
            search_bar,
            search,
            filter: RefCell::new(Filter::All),
            shown: RefCell::default(),
            notes: RefCell::default(),
            narrow: Cell::new(false),
            on_event,
        });
        let h = Rc::downgrade(&home);
        home.search.connect_search_changed(move |_| {
            if let Some(h) = h.upgrade() {
                h.show_results();
            }
        });
        let h = Rc::downgrade(&home);
        home.search_bar.connect_search_mode_enabled_notify(move |bar| {
            if let Some(h) = h.upgrade().filter(|_| !bar.is_search_mode()) {
                h.search.set_text("");
                h.show_results();
            }
        });
        home
    }

    pub fn start_search(&self) {
        self.search_bar.set_search_mode(true);
        self.search.grab_focus();
    }

    /// One column instead of two, for a narrow window.
    pub fn set_narrow(self: &Rc<Self>, narrow: bool) {
        if self.narrow.replace(narrow) == narrow {
            return;
        }
        for s in [&self.left_scroll, &self.right_scroll, &self.narrow_scroll] {
            s.set_child(None::<&gtk::Widget>);
        }
        // In one column they are in a box of their own.
        if let Some(both) = self.left.parent().and_downcast::<gtk::Box>() {
            both.remove(&self.left);
            both.remove(&self.right);
        }
        if narrow {
            let both = gtk::Box::new(gtk::Orientation::Vertical, 0);
            both.add_css_class("home-stacked");
            both.append(&self.left);
            both.append(&self.right);
            self.narrow_scroll.set_child(Some(&both));
        } else {
            self.left_scroll.set_child(Some(&self.left));
            self.right_scroll.set_child(Some(&self.right));
        }
        self.show_results();
    }

    /// Shows the notes as they are now.
    pub fn update(self: &Rc<Self>, structure: Structure, prefs: PagePrefs, notes: Vec<Note>) {
        *self.notes.borrow_mut() = notes;
        if *self.shown.borrow() == (structure.clone(), prefs.clone()) && self.pages.first_child().is_some() {
            return;
        }
        // A filter for a tag that is gone would show nothing.
        let gone = matches!(&*self.filter.borrow(), Filter::Tag(t) if !structure.tags.contains(t));
        if gone {
            *self.filter.borrow_mut() = Filter::All;
        }
        *self.shown.borrow_mut() = (structure, prefs);
        self.fill();
        self.show_results();
    }

    fn send(self: &Rc<Self>, event: Event) {
        (self.on_event)(event);
    }

    /// A tile for a note, which opens it and has its menu.
    fn note(self: &Rc<Self>, note: &Note) -> gtk::Button {
        let tile = note_tile(note);
        let (h, path) = (self.clone(), note.path.clone());
        tile.connect_clicked(move |_| h.send(Event::Open(path.clone())));
        let (h, path) = (self.clone(), note.path.clone());
        on_menu(&tile, move |w, x, y| h.send(Event::NoteMenu(path.clone(), w, x, y)));
        draggable(&tile, "note", &note.path);
        tile
    }

    fn fill(self: &Rc<Self>) {
        let (s, prefs) = self.shown.borrow().clone();
        let focused = [&self.quick, &self.pages].map(tiles::take_focus);
        self.quick.clear();
        for n in &s.quick {
            self.quick.add(&self.note(n));
        }
        self.quick.set_visible(!s.quick.is_empty());
        self.quick_empty.set_visible(s.quick.is_empty());

        self.pages.clear();
        for page in &s.pages {
            let path = page.path().to_string();
            let tile = page_tile(page, prefs.accent(&path));
            let folder = matches!(page, Page::Folder { .. });
            let (h, p) = (self.clone(), path.clone());
            tile.connect_clicked(move |_| {
                h.send(if folder { Event::OpenFolder(p.clone()) } else { Event::Open(p.clone()) })
            });
            let (h, p) = (self.clone(), path.clone());
            on_menu(&tile, move |w, x, y| h.send(Event::PageMenu(p.clone(), w, x, y)));
            draggable(&tile, "page", &path);
            let (h, p) = (self.clone(), path.clone());
            droppable(&tile, "page", move |dragged| h.send(Event::PlacePage(dragged, Some(p.clone()))));
            self.pages.add(&tile);
        }
        let add = add_tile();
        let h = self.clone();
        add.connect_clicked(move |_| h.send(Event::NewPage));
        let h = self.clone();
        droppable(&add, "page", move |dragged| h.send(Event::PlacePage(dragged, None)));
        self.pages.add(&add);
        for (t, focused) in [&self.quick, &self.pages].into_iter().zip(focused) {
            tiles::give_focus(t, focused);
        }
        self.fill_tagged();
    }

    /// The filters and the notes they let through.
    fn fill_tagged(self: &Rc<Self>) {
        let s = self.shown.borrow().0.clone();
        let filter = self.filter.borrow().clone();
        let focused = (tiles::take_focus(&self.pills), tiles::take_focus(&self.tagged));
        self.pills.clear();
        let pill = |label: &str, value: Filter| {
            let b = gtk::ToggleButton::with_label(label);
            b.add_css_class("tag-pill");
            b.set_active(filter == value);
            let (h, v) = (self.clone(), value.clone());
            b.connect_clicked(move |_| {
                // The active one again: everything.
                let same = *h.filter.borrow() == v;
                *h.filter.borrow_mut() = if same { Filter::All } else { v.clone() };
                h.fill_tagged();
            });
            let h = self.clone();
            let tag = match value {
                Filter::Tag(t) => Some(t),
                _ => None,
            };
            droppable(&b, "note", move |path| h.send(Event::TagNote(path, tag.clone())));
            self.pills.add(&b);
            b
        };
        pill("Untagged", Filter::Untagged);
        for tag in &s.tags {
            let b = pill(tag, Filter::Tag(tag.clone()));
            let (h, t) = (self.clone(), tag.clone());
            on_menu(&b, move |w, x, y| h.send(Event::TagMenu(t.clone(), w, x, y)));
        }
        let add = gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text("New Tag").build();
        add.add_css_class("tag-pill");
        let h = self.clone();
        add.connect_clicked(move |_| h.send(Event::NewTag));
        self.pills.add(&add);

        self.tagged.clear();
        let shown = s.tagged.iter().filter(|n| match &filter {
            Filter::All => true,
            Filter::Untagged => paths::tag_of(&n.path).is_none(),
            Filter::Tag(t) => paths::tag_of(&n.path) == Some(t),
        });
        let mut any = false;
        for n in shown {
            self.tagged.add(&self.note(n));
            any = true;
        }
        self.tagged.set_visible(any);
        tiles::give_focus(&self.pills, focused.0);
        tiles::give_focus(&self.tagged, focused.1);
        self.tagged_empty.set_visible(!any);
        self.tagged_empty.set_text(&match &filter {
            Filter::All => "No tagged notes yet. Right-click a quick note to tag it.".to_string(),
            Filter::Untagged => "No untagged notes.".into(),
            Filter::Tag(t) => format!("Nothing tagged “{t}” yet."),
        });
    }

    /// The tab itself, or the notes that match the search.
    fn show_results(self: &Rc<Self>) {
        tiles::take_focus(&self.results);
        self.results.clear();
        let query = self.search.text().trim().to_string();
        if query.is_empty() {
            self.stack.set_visible_child_name(if self.narrow.get() { "narrow" } else { "wide" });
            return;
        }
        let notes = self.notes.borrow().clone();
        for n in notes.iter().filter(|n| folder_tree::matches(n, n.file_name(), &query)).take(200) {
            self.results.add(&self.note(n));
        }
        let any = self.results.first_child().is_some();
        self.stack.set_visible_child_name(if any { "results" } else { "nothing" });
    }
}

/// Has a search bar appear without sliding in: GTK's repainting leaves specks behind where the
/// text under it moves.
fn show_at_once(bar: &gtk::SearchBar) {
    if let Some(revealer) = bar.first_child().and_downcast::<gtk::Revealer>() {
        revealer.set_transition_type(gtk::RevealerTransitionType::None);
    }
    // Without a slide it would keep its place while it is closed.
    bar.bind_property("search-mode-enabled", bar, "visible").sync_create().build();
}
