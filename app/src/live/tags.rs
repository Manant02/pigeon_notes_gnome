//! The text tags that give the Markdown its looks: fonts, colours, indentation and spacing.

use gtk::{gdk, pango};
use pigeon_core::markdown::shape::Style;
use std::cell::RefCell;
use std::collections::HashMap;

/// The layout of a line. Sizes in pixels, on top of the view's own margins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Para {
    pub left: i32,
    pub right: i32,
    pub above: i32,
    pub below: i32,
    /// Only a space between two blocks: the line itself takes next to no height.
    pub thin: bool,
    pub mono: bool,
    /// Further lines of a wrapped line of code don't line up with the first.
    pub hang: i32,
}

/// A character that is there but not seen, keeping room for what is drawn in its place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Ghost {
    /// Room to its right, in pixels.
    pub width: i32,
    /// Font size and rise in Pango units; 0: as the text around it.
    pub size: i32,
    pub rise: i32,
}

/// How the highlighter shows a piece of code.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CodeStyle {
    pub color: Option<String>,
    pub bold: bool,
    pub italic: bool,
}

pub struct Tags {
    table: gtk::TextTagTable,
    pub hidden: gtk::TextTag,
    pub dim: gtk::TextTag,
    styles: HashMap<Style, gtk::TextTag>,
    para: RefCell<HashMap<Para, gtk::TextTag>>,
    ghosts: RefCell<HashMap<Ghost, gtk::TextTag>>,
    code: RefCell<HashMap<CodeStyle, gtk::TextTag>>,
    pub found: gtk::TextTag,
    pub found_current: gtk::TextTag,
}

/// Not quite transparent: Pango takes an alpha of 0 for "not set" and draws black.
fn unseen() -> gdk::RGBA {
    gdk::RGBA::new(0.5, 0.5, 0.5, 0.004)
}

fn faded(c: &gdk::RGBA, alpha: f32) -> gdk::RGBA {
    gdk::RGBA::new(c.red(), c.green(), c.blue(), c.alpha() * alpha)
}

impl Tags {
    pub fn new(table: &gtk::TextTagTable, text: &gdk::RGBA, accent: &gdk::RGBA) -> Tags {
        let add = |b: gtk::builders::TextTagBuilder| {
            let t = b.build();
            table.add(&t);
            t
        };
        let new = gtk::TextTag::builder;
        let mut styles = HashMap::new();
        for (level, (scale, weight)) in
            [(1.81, 800), (1.36, 800), (1.36, 700), (1.18, 700), (1.18, 700), (1.18, 700)].into_iter().enumerate()
        {
            styles.insert(Style::Heading(level as u8 + 1), add(new().scale(scale).weight(weight)));
        }
        styles.insert(Style::Done, add(new().foreground_rgba(&faded(text, 0.55))));
        styles.insert(Style::Bold, add(new().weight(700)));
        styles.insert(Style::Italic, add(new().style(pango::Style::Italic)));
        styles.insert(Style::Strike, add(new().strikethrough(true)));
        styles.insert(Style::Link, add(new().foreground_rgba(accent).underline(pango::Underline::Single)));
        styles.insert(Style::Underline, add(new().underline(pango::Underline::Single)));
        let gray = gdk::RGBA::new(0.5, 0.5, 0.5, 0.18);
        styles.insert(Style::Code, add(new().family("monospace").background_rgba(&gray)));
        let yellow = gdk::RGBA::new(0.96, 0.83, 0.18, 0.45);
        styles.insert(Style::Highlight, add(new().background_rgba(&yellow)));
        styles.insert(Style::Superscript, add(new().scale(0.8).rise(5 * pango::SCALE)));
        styles.insert(Style::Subscript, add(new().scale(0.8).rise(-3 * pango::SCALE)));
        styles.insert(Style::Math, add(new().family("monospace")));
        let dim = add(new().foreground_rgba(&faded(text, 0.45)));
        styles.insert(Style::Dim, dim.clone());
        Tags {
            table: table.clone(),
            hidden: add(new().invisible(true)),
            dim,
            styles,
            para: RefCell::default(),
            ghosts: RefCell::default(),
            code: RefCell::default(),
            found: add(new().background_rgba(&gdk::RGBA::new(0.96, 0.83, 0.18, 0.4))),
            found_current: add(new().background_rgba(&gdk::RGBA::new(1.0, 0.47, 0.0, 0.6))),
        }
    }

    /// Takes the tags out of the buffer again, before others for another colour scheme.
    pub fn remove(&self) {
        let mut all: Vec<gtk::TextTag> =
            vec![self.hidden.clone(), self.dim.clone(), self.found.clone(), self.found_current.clone()];
        all.extend(self.styles.iter().filter(|(s, _)| **s != Style::Dim).map(|(_, t)| t.clone()));
        all.extend(self.para.borrow().values().cloned());
        all.extend(self.ghosts.borrow().values().cloned());
        all.extend(self.code.borrow().values().cloned());
        for t in all {
            self.table.remove(&t);
        }
    }

    pub fn style(&self, style: Style) -> &gtk::TextTag {
        &self.styles[&style]
    }

    pub fn para(&self, p: Para) -> gtk::TextTag {
        let make = || {
            let mut b = gtk::TextTag::builder()
                .accumulative_margin(true)
                .left_margin(p.left)
                .right_margin(p.right)
                .pixels_above_lines(p.above)
                .pixels_below_lines(p.below);
            if p.thin {
                b = b.size(pango::SCALE);
            }
            if p.mono {
                b = b.family("monospace");
            }
            if p.hang != 0 {
                b = b.indent(-p.hang);
            }
            let t = b.build();
            self.table.add(&t);
            t
        };
        self.para.borrow_mut().entry(p).or_insert_with(make).clone()
    }

    pub fn ghost(&self, g: Ghost) -> gtk::TextTag {
        let make = || {
            let mut b = gtk::TextTag::builder().foreground_rgba(&unseen()).letter_spacing(g.width * pango::SCALE);
            if g.size > 0 {
                b = b.size(g.size).rise(g.rise);
            }
            let t = b.build();
            self.table.add(&t);
            t
        };
        self.ghosts.borrow_mut().entry(g).or_insert_with(make).clone()
    }

    pub fn code(&self, c: &CodeStyle) -> gtk::TextTag {
        if let Some(t) = self.code.borrow().get(c) {
            return t.clone();
        }
        let mut b = gtk::TextTag::builder();
        if let Some(color) = &c.color {
            b = b.foreground(color.as_str());
        }
        if c.bold {
            b = b.weight(700);
        }
        if c.italic {
            b = b.style(pango::Style::Italic);
        }
        let t = b.build();
        self.table.add(&t);
        self.code.borrow_mut().insert(c.clone(), t.clone());
        t
    }
}
