//! Tiles for notes and pages, and the widget that packs them into columns.

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use pigeon_core::library::{Note, Page};
use pigeon_core::page_prefs::Accent;
use pigeon_core::paths;

const GAP: i32 = 10;

mod imp {
    use super::*;
    use std::cell::Cell;

    /// Columns of equal width; every tile goes to the shortest one, so tiles of different heights
    /// leave no gaps. Tiles of one height come out as a grid.
    #[derive(Default)]
    pub struct Tiles {
        pub min_width: Cell<i32>,
        /// The height of every tile; 0: each as tall as what is in it.
        pub height: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Tiles {
        const NAME: &'static str = "PigeonTiles";
        type Type = super::Tiles;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Tiles {
        fn dispose(&self) {
            self.obj().clear();
        }
    }

    impl WidgetImpl for Tiles {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let min = self.min_width.get();
            if orientation == gtk::Orientation::Horizontal {
                return (min, min * 3 + 2 * GAP, -1, -1);
            }
            let width = if for_size < 0 { min } else { for_size };
            let height = self.layout(width, |_, _, _, _, _| {});
            (height, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            self.layout(width, |child, x, y, w, h| {
                child.size_allocate(&gtk::Allocation::new(x, y, w, h), -1);
            });
        }
    }

    impl Tiles {
        /// Gives every tile its place in `width` and returns the height of it all.
        fn layout(&self, width: i32, place: impl Fn(&gtk::Widget, i32, i32, i32, i32)) -> i32 {
            let columns = ((width + GAP) / (self.min_width.get() + GAP)).max(1);
            let tile = ((width - GAP * (columns - 1)) / columns).max(1);
            let mut heights = vec![0; columns as usize];
            for child in super::children(&*self.obj()) {
                let (column, y) = heights.iter().copied().enumerate().min_by_key(|(i, h)| (*h, *i)).unwrap();
                let h = match self.height.get() {
                    0 => child.measure(gtk::Orientation::Vertical, tile).1,
                    h => h.max(child.measure(gtk::Orientation::Vertical, tile).0),
                };
                place(&child, column as i32 * (tile + GAP), y, tile, h);
                heights[column] = y + h + GAP;
            }
            (heights.into_iter().max().unwrap_or(0) - GAP).max(0)
        }
    }
}

mod flow {
    use super::*;

    /// Widgets side by side, on as many lines as they need.
    #[derive(Default)]
    pub struct Flow;

    #[glib::object_subclass]
    impl ObjectSubclass for Flow {
        const NAME: &'static str = "PigeonFlow";
        type Type = super::Flow;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Flow {
        fn dispose(&self) {
            self.obj().clear();
        }
    }

    impl WidgetImpl for Flow {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Horizontal {
                let least = super::children(&*self.obj()).map(|c| c.measure(orientation, -1).0).max().unwrap_or(0);
                return (least, least.max(400), -1, -1);
            }
            let height = self.layout(if for_size < 0 { 400 } else { for_size }, |_, _, _, _, _| {});
            (height, height, -1, -1)
        }

        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            self.layout(width, |child, x, y, w, h| {
                child.size_allocate(&gtk::Allocation::new(x, y, w, h), -1);
            });
        }
    }

    impl Flow {
        fn layout(&self, width: i32, place: impl Fn(&gtk::Widget, i32, i32, i32, i32)) -> i32 {
            let gap = 8;
            let (mut x, mut y, mut line) = (0, 0, 0);
            for child in super::children(&*self.obj()) {
                let w = child.measure(gtk::Orientation::Horizontal, -1).1.min(width);
                let h = child.measure(gtk::Orientation::Vertical, w).1;
                if x > 0 && x + w > width {
                    (x, y, line) = (0, y + line + gap, 0);
                }
                place(&child, x, y, w, h);
                x += w + gap;
                line = line.max(h);
            }
            y + line
        }
    }
}

fn children(widget: &impl IsA<gtk::Widget>) -> impl Iterator<Item = gtk::Widget> {
    std::iter::successors(widget.first_child(), |c| c.next_sibling())
}

glib::wrapper! {
    pub struct Flow(ObjectSubclass<flow::Flow>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Flow {
    pub fn new() -> Flow {
        glib::Object::new()
    }

    pub fn clear(&self) {
        while let Some(child) = self.first_child() {
            child.unparent();
        }
    }

    pub fn add(&self, child: &impl IsA<gtk::Widget>) {
        child.set_parent(self);
    }
}

glib::wrapper! {
    pub struct Tiles(ObjectSubclass<imp::Tiles>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Tiles {
    /// Tiles at least `min_width` wide, all `height` high (0: as high as they need to be).
    pub fn new(min_width: i32, height: i32) -> Tiles {
        let t: Tiles = glib::Object::new();
        t.imp().min_width.set(min_width);
        t.imp().height.set(height);
        t
    }

    pub fn clear(&self) {
        while let Some(child) = self.first_child() {
            child.unparent();
        }
    }

    pub fn add(&self, tile: &impl IsA<gtk::Widget>) {
        tile.set_parent(self);
    }
}

fn label(text: &str, classes: &[&str], lines: i32) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    l.set_wrap(lines != 1);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.set_lines(lines);
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    for c in classes {
        l.add_css_class(c);
    }
    l
}

fn tile(content: &gtk::Box) -> gtk::Button {
    content.set_valign(gtk::Align::Start);
    let b = gtk::Button::builder().child(content).build();
    b.add_css_class("tile");
    b
}

/// A note as on the phone's home screen: title, the start of its text, when it changed and its tag.
pub fn note_tile(note: &Note) -> gtk::Button {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.append(&label(if note.title.is_empty() { note.file_name() } else { &note.title }, &["heading"], 2));
    if !note.preview.is_empty() {
        content.append(&label(&note.preview, &["dim-label", "tile-text"], 8));
    }
    let foot = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let time = label(&crate::window::format_time(note.modified), &["dim-label", "caption"], 1);
    time.set_hexpand(true);
    foot.append(&time);
    if let Some(tag) = paths::tag_of(&note.path) {
        foot.append(&label(tag, &["accent", "caption"], 1));
    }
    content.append(&foot);
    tile(&content)
}

/// The CSS classes of an accent: for text and icons, and for the background of a tile.
pub fn accent_class(accent: Accent) -> String {
    format!("accent-{}", accent.label().to_lowercase())
}

/// A page: a single one with its text, a folder with its latest notes.
pub fn page_tile(page: &Page, accent: Accent) -> gtk::Button {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    if let Page::Folder { .. } = page {
        let icon = gtk::Image::from_icon_name("folder-symbolic");
        icon.add_css_class(&accent_class(accent));
        icon.set_valign(gtk::Align::Start);
        head.append(&icon);
    }
    head.append(&label(&page.name(), &["heading", &accent_class(accent)], 2));
    content.append(&head);
    match page {
        Page::Folder { notes, .. } => {
            let recent = gtk::Box::new(gtk::Orientation::Vertical, 1);
            for n in notes.iter().take(3) {
                recent.append(&label(&format!("· {}", n.title), &["dim-label", "tile-text"], 1));
            }
            if notes.len() > 3 {
                recent.append(&label(&format!("+{} more", notes.len() - 3), &["dim-label", "caption"], 1));
            }
            content.append(&recent);
        }
        Page::Single(n) if !n.preview.is_empty() => {
            content.append(&label(&n.preview, &["dim-label", "tile-text"], 4));
        }
        _ => {}
    }
    let t = tile(&content);
    t.add_css_class(&format!("tile-{}", accent.label().to_lowercase()));
    t.set_overflow(gtk::Overflow::Hidden);
    t
}

/// The tile that adds another page.
pub fn add_tile() -> gtk::Button {
    let b = gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text("New Page").build();
    b.add_css_class("tile");
    b.add_css_class("tile-add");
    b
}

/// The colours of the accents in the light or the dark style.
pub fn accent_css(dark: bool) -> String {
    let mut css = String::new();
    for a in Accent::ALL {
        let name = a.label().to_lowercase();
        let color = a.tones().map_or("@accent_color", |(l, d)| if dark { d } else { l });
        css.push_str(&format!(".accent-{name} {{ color: {color}; }}\n.swatch-{name} {{ background: {color}; }}\n"));
        if a != Accent::Default {
            css.push_str(&format!(
                ".tile.tile-{name} {{ background-color: alpha({color}, 0.14); }}\n\
                 .tile.tile-{name}:hover {{ background-color: alpha({color}, 0.2); }}\n"
            ));
        }
    }
    css
}

/// Before `container` is emptied to be filled anew: takes the keyboard focus off its children and
/// says which one had it. GTK would leave the focus on a widget that is gone, and the window's
/// shortcuts would do nothing until something else is clicked.
pub fn take_focus(container: &impl IsA<gtk::Widget>) -> Option<usize> {
    let window = container.root().and_downcast::<gtk::Window>()?;
    let focus = gtk::prelude::GtkWindowExt::focus(&window)?;
    let index = children(container).position(|c| c == focus || focus.is_ancestor(&c))?;
    gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
    Some(index)
}

/// Gives the focus back to the child in that place, or to the last one.
pub fn give_focus(container: &impl IsA<gtk::Widget>, index: Option<usize>) {
    if let Some(index) = index
        && let Some(child) = children(container).take(index + 1).last()
    {
        child.grab_focus();
    }
}
