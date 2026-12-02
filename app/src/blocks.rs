//! A note's blocks as GTK widgets, for reading. Each block becomes one widget, so the editor can
//! later swap a single block for a raw Markdown field.

use crate::markup::{escape, markup};
use gtk::prelude::*;
use pigeon_core::markdown::Block;
use pigeon_core::markdown::render::{self, Align, Marker, Rendered, Span};
use pigeon_core::store::Store;
use sourceview5::prelude::*;
use std::rc::Rc;

/// What a rendered note needs from the window.
pub struct Context {
    pub store: Store,
    pub note_path: String,
    /// A link was clicked: its target as written in the note.
    pub on_link: Rc<dyn Fn(&str)>,
    /// A task's checkbox was toggled: the block's index and the task's offset in its source.
    pub on_task: Rc<dyn Fn(usize, usize)>,
}

pub fn widget(block: &Block, index: usize, ctx: &Context) -> gtk::Widget {
    match render::render(block) {
        Rendered::Heading { level, spans } => {
            let l = text_label(&spans, ctx);
            l.add_css_class(match level {
                1 => "title-1",
                2 => "title-2",
                3 => "title-3",
                _ => "title-4",
            });
            l.add_css_class("heading-block");
            l.upcast()
        }
        Rendered::Paragraph(spans) => paragraph(&spans, ctx),
        Rendered::List(items) => {
            let list = gtk::Box::new(gtk::Orientation::Vertical, 4);
            for item in items {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                row.set_margin_start(24 * item.depth as i32);
                match item.marker {
                    Marker::Task(done) => {
                        let check = gtk::CheckButton::new();
                        check.set_active(done);
                        check.set_valign(gtk::Align::Start);
                        if let Some(offset) = item.task_offset {
                            let on_task = ctx.on_task.clone();
                            check.connect_toggled(move |_| on_task(index, offset));
                        } else {
                            check.set_sensitive(false);
                        }
                        row.append(&check);
                    }
                    Marker::Bullet => row.append(&marker_label(if item.depth % 2 == 0 { "•" } else { "◦" })),
                    Marker::Number(n) => row.append(&marker_label(&format!("{n}."))),
                }
                let content = text_label(&item.spans, ctx);
                content.set_hexpand(true);
                if matches!(item.marker, Marker::Task(true)) {
                    content.add_css_class("dim-label");
                }
                row.append(&content);
                list.append(&row);
            }
            list.upcast()
        }
        Rendered::Code { language, text } => code(&text, language.as_deref()),
        Rendered::Quote { alert, paragraphs } => {
            let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
            b.add_css_class("quote");
            if let Some(kind) = alert {
                b.add_css_class(&format!("alert-{}", kind.to_lowercase()));
                let title = gtk::Label::new(Some(kind));
                title.set_xalign(0.0);
                title.add_css_class("heading");
                title.add_css_class("alert-title");
                b.append(&title);
            }
            for p in paragraphs {
                b.append(&paragraph(&p, ctx));
            }
            b.upcast()
        }
        Rendered::Table { aligns, header, rows } => {
            let grid = gtk::Grid::new();
            grid.add_css_class("md-table");
            grid.set_halign(gtk::Align::Start);
            let cell = |spans: &[Span], col: usize, row: i32, head: bool| {
                let l = text_label(spans, ctx);
                // Wrapping cells would ask for a tall natural height; wide tables scroll sideways instead.
                l.set_wrap(false);
                l.set_xalign(match aligns.get(col) {
                    Some(Align::Center) => 0.5,
                    Some(Align::Right) => 1.0,
                    _ => 0.0,
                });
                l.add_css_class(if head { "md-th" } else { "md-td" });
                if row % 2 == 0 && !head {
                    l.add_css_class("md-even");
                }
                grid.attach(&l, col as i32, row, 1, 1);
            };
            for (c, h) in header.iter().enumerate() {
                cell(h, c, 0, true);
            }
            for (r, row) in rows.iter().enumerate() {
                for (c, s) in row.iter().enumerate() {
                    cell(s, c, r as i32 + 1, false);
                }
            }
            let scroll = gtk::ScrolledWindow::builder()
                .child(&grid)
                .vscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .vexpand(false)
                .build();
            scroll.upcast()
        }
        Rendered::Rule => {
            let s = gtk::Separator::new(gtk::Orientation::Horizontal);
            s.set_margin_top(8);
            s.set_margin_bottom(8);
            s.upcast()
        }
        Rendered::Image { alt, src } => image(&alt, &src, ctx),
        Rendered::Math(latex) => {
            // TODO: typeset LaTeX. Until then the formula is shown as written.
            let l = plain_label(&latex);
            l.add_css_class("math-block");
            l.set_xalign(0.5);
            l.upcast()
        }
        Rendered::Raw(source) => {
            let l = plain_label(&source);
            l.add_css_class("monospace");
            l.add_css_class("dim-label");
            l.upcast()
        }
        Rendered::Empty => {
            let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
            b.set_size_request(-1, 8);
            b.upcast()
        }
    }
}

/// A paragraph: its text, with block-level pictures for the images in it.
fn paragraph(spans: &[Span], ctx: &Context) -> gtk::Widget {
    if !spans.iter().any(|s| s.image.is_some()) {
        return text_label(spans, ctx).upcast();
    }
    let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let mut run: Vec<Span> = Vec::new();
    for s in spans {
        if let Some(src) = &s.image {
            if run.iter().any(|r| !r.text.trim().is_empty()) {
                b.append(&text_label(&run, ctx));
            }
            run.clear();
            b.append(&image(&s.text, src, ctx));
        } else {
            run.push(s.clone());
        }
    }
    if run.iter().any(|r| !r.text.trim().is_empty()) {
        b.append(&text_label(&run, ctx));
    }
    b.upcast()
}

fn text_label(spans: &[Span], ctx: &Context) -> gtk::Label {
    let l = gtk::Label::new(None);
    l.set_markup(&markup(spans));
    setup_label(&l);
    let on_link = ctx.on_link.clone();
    l.connect_activate_link(move |_, uri| {
        on_link(uri);
        gtk::glib::Propagation::Stop
    });
    l
}

fn plain_label(text: &str) -> gtk::Label {
    let l = gtk::Label::new(None);
    l.set_markup(&escape(text));
    setup_label(&l);
    l
}

fn setup_label(l: &gtk::Label) {
    l.set_xalign(0.0);
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.set_selectable(true);
    // A selectable label grabs focus and selects all its text when the note opens otherwise.
    l.set_focus_on_click(false);
    l.set_can_focus(false);
}

fn marker_label(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_valign(gtk::Align::Start);
    l.set_width_chars(2);
    l.set_xalign(1.0);
    l.add_css_class("dim-label");
    l
}

/// The picture a link in the note at `note_path` points to, if it's a file that can be loaded.
pub fn texture(store: &Store, note_path: &str, src: &str) -> Option<gtk::gdk::Texture> {
    let path = store.resolve_link(note_path, src).filter(|p| p.is_file())?;
    gtk::gdk::Texture::from_filename(path).ok()
}

/// The links of the pictures a block shows: a picture block, or the pictures in a paragraph.
pub fn image_sources(block: &Block) -> Vec<String> {
    match render::render(block) {
        Rendered::Image { src, .. } => vec![src],
        Rendered::Paragraph(spans) => spans.into_iter().filter_map(|s| s.image).collect(),
        _ => Vec::new(),
    }
}

fn image(alt: &str, src: &str, ctx: &Context) -> gtk::Widget {
    match ctx.store.resolve_link(&ctx.note_path, src).filter(|p| p.is_file()) {
        Some(path) => {
            let Ok(texture) = gtk::gdk::Texture::from_filename(&path) else {
                let broken = Span {
                    text: format!("🖼 {} (can't be shown)", if alt.is_empty() { src } else { alt }),
                    link: Some(src.to_string()),
                    ..Default::default()
                };
                return text_label(&[broken], ctx).upcast();
            };
            let pic = gtk::Picture::for_paintable(&texture);
            pic.set_alternative_text(Some(alt));
            pic.set_tooltip_text(Some(alt).filter(|a| !a.is_empty()));
            pic.set_can_shrink(true);
            pic.set_content_fit(gtk::ContentFit::Contain);
            // Never wider than the picture itself (no blurry upscaling), narrower when the column
            // is; the height follows from the aspect ratio.
            let clamp = adw::Clamp::builder()
                .maximum_size(texture.width())
                .tightening_threshold(texture.width())
                .halign(gtk::Align::Start)
                .child(&pic)
                .build();
            clamp.upcast()
        }
        None => {
            let missing = Span {
                text: format!("🖼 {}", if alt.is_empty() { src } else { alt }),
                link: Some(src.to_string()),
                ..Default::default()
            };
            text_label(&[missing], ctx).upcast()
        }
    }
}

fn code(text: &str, language: Option<&str>) -> gtk::Widget {
    let buffer = sourceview5::Buffer::new(None);
    buffer.set_text(text);
    if let Some(lang) = language.and_then(|id| sourceview5::LanguageManager::default().language(&id.to_lowercase())) {
        buffer.set_language(Some(&lang));
    }
    buffer.set_highlight_syntax(true);
    apply_scheme(&buffer);
    let view = sourceview5::View::with_buffer(&buffer);
    view.set_editable(false);
    view.set_monospace(true);
    view.set_wrap_mode(gtk::WrapMode::WordChar);
    view.set_cursor_visible(false);
    view.set_top_margin(10);
    view.set_bottom_margin(10);
    view.set_left_margin(12);
    view.set_right_margin(12);
    view.add_css_class("code-block");
    view.upcast()
}

/// The light or dark source scheme, following the desktop's style.
pub fn apply_scheme(buffer: &sourceview5::Buffer) {
    let dark = adw::StyleManager::default().is_dark();
    let scheme = sourceview5::StyleSchemeManager::default().scheme(if dark { "Adwaita-dark" } else { "Adwaita" });
    buffer.set_style_scheme(scheme.as_ref());
}
