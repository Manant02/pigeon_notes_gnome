//! Gives the text its looks: puts the tags on the blocks that changed and says what is to be drawn
//! where. Blocks that stay the same keep their tags, so typing stays quick in long notes.

use super::table::TableView;
use super::tags::{Ghost, Para, Tags};
use super::tex::{self, Typeset};
use super::{COLUMN, LiveView, SIDE_MARGIN, highlight};
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, pango};
use pigeon_core::live::{self, Piece};
use pigeon_core::markdown::BlockKind;
use pigeon_core::markdown::render::Marker;
use pigeon_core::markdown::shape::{Line, Role, Shape, Style, shape, touches};
use std::rc::Rc;

/// The space between two blocks.
const SPACE: i32 = 12;
/// How far a quote indents: its bar and the space after it.
pub const QUOTE: i32 = 17;
/// Room for a bullet or number, and how far a nested list goes in.
const MARK: i32 = 26;
const NEST: i32 = 24;
const CODE_PAD: i32 = 10;
const CODE_SIDE: i32 = 12;

/// What a block looked like when its tags were put on.
#[derive(Clone, PartialEq, Eq)]
pub struct Key {
    source: String,
    separator: Option<String>,
    first: bool,
    last: bool,
    /// The parts whose syntax shows because the cursor is at them.
    open: Vec<bool>,
    /// The cursor is in the block.
    inside: bool,
    epoch: u32,
}

/// Something drawn at a place in the text. Offsets are characters from the start of the block.
pub enum Decor {
    /// The card behind code, from one line to another. `top`: the space above the first line that
    /// isn't the card's; `bottom`: how far it goes past the last one.
    Card {
        from: i32,
        to: i32,
        left: i32,
        top: i32,
        bottom: i32,
    },
    /// The language in the corner of the card.
    Language {
        at: i32,
        top: i32,
        name: String,
    },
    Bar {
        from: i32,
        to: i32,
        left: i32,
        color: &'static str,
        top: i32,
        bottom: i32,
    },
    Mark {
        at: i32,
        marker: Marker,
        depth: u8,
        left: i32,
        task: Option<usize>,
    },
    Rule {
        at: i32,
        top: i32,
    },
    /// The name of an alert, in place of its `[!NOTE]`.
    Title {
        at: i32,
        left: i32,
        name: &'static str,
    },
    /// Pictures under a line, one below the other. `below`: where they start, from its lower edge.
    Pictures {
        at: i32,
        left: i32,
        items: Vec<(gdk::Texture, f32, f32)>,
        below: i32,
    },
    /// A formula in running text.
    Inline {
        at: i32,
        set: Rc<Typeset>,
    },
    /// A formula on lines of its own. `below`: where its room starts, from the lower edge of the
    /// line at `at`.
    Display {
        at: i32,
        set: Rc<Typeset>,
        below: i32,
        zoom: f32,
    },
    /// The level of the heading the cursor is in, in the margin.
    Level {
        at: i32,
        level: u8,
    },
}

/// The room around a line.
#[derive(Clone, Copy, Default)]
struct Around {
    /// Above it, for what is below the line before.
    top: i32,
    /// What it needs below, all in all and only the padding of the card it ends.
    room: i32,
    pad: i32,
    /// How much of that room is part of the line itself, not of the next.
    own: i32,
}

/// A block on screen.
pub struct Placed {
    /// Where it starts, in bytes and characters of the text.
    pub start: usize,
    pub start_char: i32,
    /// Its length in characters, with the line break and blank line below it.
    pub chars: i32,
    pub key: Key,
    pub kind: BlockKind,
    pub shape: Rc<Shape>,
    pub decor: Vec<Decor>,
    pub table: Option<Rc<TableView>>,
    /// Room above its first line that the block before asked for, and room it asks for itself.
    ///
    /// Space below a line is always given to the next line, as space above it: GTK takes a point
    /// below a line's text for the end of the line *with* its hidden characters, counts them as
    /// visible ones, gets into the lines after it and aborts. So only the last line of the note,
    /// after which there is nothing to get into, may have space below.
    pub room_above: i32,
    pub room_below: i32,
}

impl Placed {
    /// The length of its source, without what separates it from the next block.
    pub fn key_len(&self) -> usize {
        self.key.source.len()
    }
}

impl LiveView {
    /// Refreshes the looks before the next frame, once for any number of calls.
    pub(super) fn queue_refresh(&self) {
        if self.imp().refresh_queued.replace(true) {
            return;
        }
        let v = self.downgrade();
        glib::idle_add_local_full(glib::Priority::DEFAULT, move || {
            if let Some(v) = v.upgrade() {
                v.imp().refresh_queued.set(false);
                // While the mouse button is down, text that moves would change what is selected.
                if !v.imp().pressed.get() {
                    v.refresh();
                }
            }
            glib::ControlFlow::Break
        });
    }

    /// Makes the tags anew, for the colours of the present style.
    pub(super) fn new_tags(&self) {
        let accent = self.named_color("accent_color");
        if let Some(old) = self.imp().tags.take() {
            old.remove();
        }
        let tags = Tags::new(&self.buffer().tag_table(), &self.color(), &accent);
        *self.imp().tags.borrow_mut() = Some(Rc::new(tags));
        self.imp().epoch.set(self.imp().epoch.get() + 1);
        self.refresh();
    }

    #[allow(deprecated)] // the only way to read a named colour before libadwaita 1.6
    pub(super) fn named_color(&self, name: &str) -> gdk::RGBA {
        self.style_context().lookup_color(name).unwrap_or(gdk::RGBA::new(0.21, 0.52, 0.89, 1.0))
    }

    /// Centres the column of text in the view.
    pub(super) fn fit_width(&self) {
        let side = ((self.width() - COLUMN) / 2).max(SIDE_MARGIN);
        if self.left_margin() != side || self.imp().tags.borrow().is_none() {
            self.set_left_margin(side);
            self.set_right_margin(side);
        }
        // Pictures, formulas and tables may have to shrink or can grow.
        self.imp().epoch.set(self.imp().epoch.get() + 1);
        self.refresh();
        if self.has_focus() {
            self.scroll_mark_onscreen(&self.buffer().get_insert());
        }
    }

    /// The width of the column of text.
    pub(super) fn column(&self) -> i32 {
        (self.width() - self.left_margin() - self.right_margin()).max(50)
    }

    /// The size of the text in pixels, and how far it reaches above and below its line.
    pub(super) fn text_size(&self) -> (f32, f32, f32) {
        let context = self.pango_context();
        let m = context.metrics(None, None);
        let px = |v: i32| v as f32 / pango::SCALE as f32;
        let size = context.font_description().map_or(14.7, |f| {
            let s = px(f.size());
            if f.is_size_absolute() { s } else { s * 96.0 / 72.0 }
        });
        (size, px(m.ascent()), px(m.descent()))
    }

    /// Puts the tags right after the text or the cursor changed.
    pub(super) fn refresh(&self) {
        let imp = self.imp();
        let Some(tags) = imp.tags.borrow().clone() else { return };
        let text = self.text();
        let selection = self.selection();
        let focused = self.has_focus();
        let pieces = live::pieces(&text, Some(self.cursor()));

        // What each block is to look like now.
        let mut wanted: Vec<Placed> = Vec::new();
        {
            let lines = imp.lines.borrow();
            let mut shapes = imp.shapes.borrow_mut();
            let mut used = std::collections::HashMap::new();
            for (i, p) in pieces.iter().enumerate() {
                let end = pieces.get(i + 1).map_or(text.len(), |n| n.start);
                let id = format!("{:?}{}", p.block.kind, p.block.source);
                let s = used
                    .entry(id.clone())
                    .or_insert_with(|| shapes.remove(&id).unwrap_or_else(|| Rc::new(shape(&p.block))))
                    .clone();
                let key = self.key(p, &s, focused.then_some(selection), i == 0, i + 1 == pieces.len());
                let (a, b) = (lines.to_char(&text, p.start), lines.to_char(&text, end));
                wanted.push(Placed {
                    start: p.start,
                    start_char: a,
                    chars: b - a,
                    key,
                    kind: p.block.kind,
                    shape: s,
                    decor: Vec::new(),
                    table: None,
                    room_above: 0,
                    room_below: 0,
                });
            }
            *shapes = used;
        }

        // The blocks before and after the change that stay as they are.
        let (dirty_lo, dirty_hi) = imp.dirty.take().unwrap_or((i32::MAX, i32::MIN));
        let mut old = std::mem::take(&mut *imp.placed.borrow_mut());
        let same = |o: &Placed, w: &Placed| o.key == w.key && o.kind == w.kind;
        let head = old
            .iter()
            .zip(&wanted)
            .take_while(|(o, w)| same(o, w) && (w.start_char + w.chars <= dirty_lo || dirty_hi == i32::MIN))
            .count();
        let tail = old[head..]
            .iter()
            .rev()
            .zip(wanted[head..].iter().rev())
            .take_while(|(o, w)| same(o, w) && w.start_char >= dirty_hi)
            .count();
        let kept_below = old.split_off(old.len() - tail);
        let gone = old.split_off(head);
        let mut placed = old;
        let mut tables: Vec<Rc<TableView>> = gone.iter().filter_map(|p| p.table.clone()).collect();
        drop(gone);

        let changed_until = wanted.len() - tail;
        let ends: Vec<usize> = wanted.iter().skip(1).map(|w| w.start).chain([text.len()]).collect();
        let mut room = placed.last().map_or(0, |p| p.room_below);
        for (i, mut p) in wanted.drain(head..changed_until).enumerate() {
            let (start, end) = (p.start, ends[head + i]);
            p.room_above = room;
            if p.kind == BlockKind::Table {
                let i = tables.iter().position(|t| t.source() == p.key.source);
                p.table = i.map(|i| tables.remove(i)).or_else(|| TableView::new(self, &p.key.source));
            }
            self.tag(&mut p, &text[start..end], &tags);
            self.tag_found(&tags, start, end);
            room = p.room_below;
            placed.push(p);
        }
        for (i, (mut p, w)) in kept_below.into_iter().zip(&wanted[head..]).enumerate() {
            (p.start, p.start_char) = (w.start, w.start_char);
            if p.room_above != room {
                let (start, end) = (p.start, ends[changed_until + i]);
                p.room_above = room;
                self.tag(&mut p, &text[start..end], &tags);
                self.tag_found(&tags, start, end);
            }
            room = p.room_below;
            placed.push(p);
        }
        *imp.placed.borrow_mut() = placed;
        for t in tables {
            self.give_back_frame(&t.widget);
        }
        imp.spots.borrow_mut().clear();
        imp.repaint.set(true);
        imp.unmeasured.set(true);
        self.queue_draw();
    }

    fn key(&self, p: &Piece, shape: &Shape, selection: Option<(usize, usize)>, first: bool, last: bool) -> Key {
        let end = p.start + p.block.source.len();
        let local = selection
            .filter(|s| touches((p.start, end), *s))
            .map(|s| (s.0.saturating_sub(p.start), s.1.min(end) - p.start));
        let near = |range: (usize, usize)| local.is_some_and(|s| touches(range, s));
        let mut open: Vec<bool> = shape.hidden.iter().map(|h| !h.applies(local)).collect();
        open.extend(shape.pictures.iter().map(|x| near((x.start, x.end))));
        open.extend(shape.formulas.iter().map(|x| near((x.start, x.end))));
        Key {
            source: p.block.source.clone(),
            separator: p.block.separator.clone(),
            first,
            last,
            open,
            inside: local.is_some(),
            epoch: self.imp().epoch.get(),
        }
    }

    /// Puts the tags on one block and works out what is drawn in it. `text`: the block's source and
    /// the line break and blank line below it.
    fn tag(&self, p: &mut Placed, text: &str, tags: &Tags) {
        let buffer = self.buffer();
        let base = p.start_char;
        let char_of = |byte: usize| text[..byte.min(text.len())].chars().count() as i32;
        let iter = |byte: usize| buffer.iter_at_offset(base + char_of(byte));
        let apply = |tag: &gtk::TextTag, start: usize, end: usize| {
            if end > start {
                buffer.apply_tag(tag, &iter(start), &iter(end));
            }
        };
        buffer.remove_all_tags(&iter(0), &buffer.iter_at_offset(base + p.chars));

        let shape = p.shape.clone();
        let source = p.key.source.as_str();
        let end = source.len();
        // The space below: the blank line when there is one, else some room above the next block.
        // `room`: what the block's last line needs below it.
        let separated = p.key.separator.is_some();
        let at_end = p.key.last && !separated;
        let finish = |room: i32| -> i32 {
            if separated {
                let gap = Para { thin: true, above: SPACE - 2, ..Default::default() };
                let first = text[end + 1..].find('\n').map_or(text.len(), |n| end + 1 + n + 1);
                apply(&tags.para(Para { above: gap.above + room, ..gap }), end + 1, first);
                apply(&tags.para(gap), first, text.len());
            }
            if separated || at_end { 0 } else { room + SPACE }
        };
        let above = p.room_above;

        let pictures_at = shape.hidden.len();
        let formulas_at = pictures_at + shape.pictures.len();
        let color = self.color();
        let (size, _, _) = self.text_size();
        let hide = |a: usize, b: usize| apply(&tags.hidden, a, b);
        let thin_ghost = tags.ghost(Ghost { width: 0, size: pango::SCALE, rise: 0 });
        // One character stays, unseen, so that its line is still a line; the rest is hidden.
        let replace_all = |from: usize, to: usize| {
            let first = source[from..].chars().next().map_or(0, char::len_utf8);
            apply(&thin_ghost, from, from + first);
            hide(from + first, to);
            // Of several lines the last one's break goes too, or that would be a line of its own.
            if from == 0 && to == end && source.contains('\n') {
                hide(to, to + 1);
            }
        };
        let mut decor = Vec::new();

        // Whole blocks that something else stands for.
        match p.kind {
            BlockKind::Table if p.table.is_some() => {
                let height = p.table.as_ref().unwrap().fit(self.column());
                let para = Para { thin: true, above: above + height, ..Default::default() };
                apply(&tags.para(para), 0, end + 1);
                replace_all(0, end);
                p.table.as_ref().unwrap().reserve(height);
                p.decor = decor;
                p.room_below = finish(0);
                return;
            }
            BlockKind::Hr if !p.key.inside => {
                let below = if at_end { 8 } else { 0 };
                let para = Para { thin: true, above: above + 8, below, ..Default::default() };
                apply(&tags.para(para), 0, end + 1);
                replace_all(0, end);
                p.decor = vec![Decor::Rule { at: 0, top: above }];
                p.room_below = finish(8);
                return;
            }
            BlockKind::Math if !p.key.inside => {
                let latex = &shape.formulas[0].latex;
                if let Some(set) = tex::typeset(latex, true, size, &color) {
                    let zoom = (self.column() as f32 / set.width).min(1.0);
                    let room = (set.height() * zoom).ceil() as i32 + 12;
                    let para = Para { thin: true, above: above + room, ..Default::default() };
                    apply(&tags.para(para), 0, end + 1);
                    // The place the cursor goes to when it comes by.
                    let at = shape.lines.iter().find(|l| l.role != Role::Fence && l.end > l.content);
                    let at = at.map_or(0, |l| l.content);
                    hide(0, at);
                    replace_all(at, end);
                    hide(end, end + usize::from(source[at..].contains('\n')));
                    p.decor = vec![Decor::Display { at: char_of(at), set, below: -room, zoom }];
                    p.room_below = finish(0);
                    return;
                }
            }
            _ => {}
        }

        // Lines: indentation, spacing and what belongs to whole lines.
        let last_shown = shape.lines.iter().rposition(|l| l.role != Role::Fence).unwrap_or(0);
        let first_shown = shape.lines.iter().position(|l| l.role != Role::Fence).unwrap_or(0);
        let boxed = |r: Role| matches!(r, Role::Code | Role::Math);
        // What the line before needs below it.
        let mut room = above;
        let mut around = vec![Around::default(); shape.lines.len()];
        let mut paras = vec![Para::default(); shape.lines.len()];
        for (i, l) in shape.lines.iter().enumerate() {
            let line_end = (l.end + 1).min(text.len());
            if l.role == Role::Fence {
                hide(l.start, line_end);
                continue;
            }
            let mut para = Para { left: left_of(l), ..Default::default() };
            if l.role == Role::Gap {
                // Between list items: half the space that is between blocks.
                para.thin = true;
                para.above = 4 + std::mem::take(&mut room);
                para.left = 0;
                apply(&tags.para(para), l.start, line_end);
                continue;
            }
            around[i].top = room;
            para.above = std::mem::take(&mut room);
            if i > first_shown && l.mark.is_some() {
                para.above += 4;
            }
            if shape.styles.iter().any(|s| matches!(s.style, Style::Heading(_)) && s.start == l.content) && !p.key.first
            {
                para.above += 10;
            }
            if boxed(l.role) {
                para.mono = true;
                para.left += CODE_SIDE;
                para.right = CODE_SIDE;
                if i == 0 || !boxed(shape.lines[i - 1].role) {
                    para.above += CODE_PAD;
                }
                if shape.lines.get(i + 1).is_none_or(|n| !boxed(n.role)) {
                    around[i].pad = CODE_PAD;
                }
            }
            if l.role == Role::Raw {
                para.mono = true;
            }
            room = around[i].pad;
            // Only the note's last line has the room below itself.
            let own = at_end && i == last_shown;

            // Pictures go below the line that links them.
            let mut items = Vec::new();
            for (n, pic) in shape.pictures.iter().enumerate().filter(|(_, x)| x.start >= l.start && x.start <= l.end) {
                let Some(texture) = self.picture(&pic.src) else { continue };
                let room = (self.column() - para.left).max(40) as f32;
                let (w, h) = (texture.width().max(1) as f32, texture.height().max(1) as f32);
                let zoom = (room / w).min(1.0);
                items.push((texture, w * zoom, (h * zoom).max(1.0)));
                if !p.key.open[pictures_at + n] {
                    replace_all(pic.start, pic.end);
                }
            }
            let mut pictures = None;
            if !items.is_empty() {
                room += items.iter().map(|i| i.2.ceil() as i32 + 6).sum::<i32>();
                pictures = Some(items);
            }
            // The finished formula stays in view below its source while that is edited.
            let mut formula = None;
            if p.kind == BlockKind::Math
                && i == last_shown
                && let Some(set) = tex::typeset(&shape.formulas[0].latex, true, size, &color)
            {
                let zoom = (self.column() as f32 / set.width).min(1.0);
                room += (set.height() * zoom).ceil() as i32 + 12;
                formula = Some((set, zoom));
            }
            around[i].room = room;
            if own {
                para.below = room;
                around[i].own = room;
            }
            let at = char_of(l.start);
            if let Some(items) = pictures {
                decor.push(Decor::Pictures { at, left: para.left, items, below: -around[i].own });
            }
            if let Some((set, zoom)) = formula {
                decor.push(Decor::Display { at, set, below: around[i].pad - around[i].own, zoom });
            }
            paras[i] = para;
            apply(&tags.para(para), l.start, line_end);

            if let Some(mark) = l.mark {
                let left = para.left;
                let at = char_of(l.content.min(l.end));
                decor.push(Decor::Mark { at, marker: mark.marker, depth: l.depth, left, task: mark.task });
            }
        }
        let room_below = finish(room);
        self.cards(p, &shape, &char_of, &around, &mut decor);

        // Words: styles first, then what hides.
        for s in &shape.styles {
            // A formula's source looks like code only while it shows.
            if s.style == Style::Math && p.kind == BlockKind::Math {
                continue;
            }
            let mut to = s.end;
            // The line break too, so an empty heading is as tall as one with text in it.
            if matches!(s.style, Style::Heading(_)) && text[to..].starts_with('\n') {
                to += 1;
            }
            apply(tags.style(s.style), s.start, to);
        }
        for (n, h) in shape.hidden.iter().enumerate() {
            if !p.key.open[n] {
                hide(h.start, h.end);
            } else {
                apply(&tags.dim, h.start, h.end);
            }
        }
        for l in &shape.lines {
            if let Role::AlertTitle(name) = l.role {
                let title = shape.hidden.iter().position(|h| h.start == l.content && h.end == l.end);
                if title.is_some_and(|n| !p.key.open[n]) {
                    buffer.remove_tag(&tags.hidden, &iter(l.content), &iter(l.content + 1));
                    apply(&tags.ghost(Ghost::default()), l.content, l.content + 1);
                    decor.push(Decor::Title { at: char_of(l.content), left: left_of(l), name });
                }
            }
            if let Some(Style::Heading(level)) = shape
                .styles
                .iter()
                .find(|s| s.start == l.content && matches!(s.style, Style::Heading(_)))
                .map(|s| s.style)
                && p.key.inside
            {
                decor.push(Decor::Level { at: char_of(l.content), level });
            }
        }
        for (n, f) in shape.formulas.iter().enumerate().filter(|(_, f)| !f.display) {
            if p.key.open[formulas_at + n] {
                continue;
            }
            let heading = shape.styles.iter().find_map(|s| match s.style {
                Style::Heading(l) if s.start <= f.start && s.end >= f.end => {
                    Some([1.81, 1.36, 1.36, 1.18][l.min(4) as usize - 1])
                }
                _ => None,
            });
            let Some(set) = tex::typeset(&f.latex, false, size * heading.unwrap_or(1.0), &color) else { continue };
            let (ghost_size, rise) = self.font_for(set.ascent, set.descent);
            // The dollar sign itself takes some of the room.
            let sign = self.dollar_width(if ghost_size > 0 {
                ghost_size
            } else {
                (size * heading.unwrap_or(1.0) * 0.75) as i32 * pango::SCALE
            });
            let ghost = Ghost { width: set.width.ceil() as i32 - 3 - sign, size: ghost_size, rise };
            buffer.remove_all_tags(&iter(f.start), &iter(f.start + 1));
            // The line's own layout again, which went with the other tags.
            if let Some(i) = shape.lines.iter().position(|l| l.start == f.start) {
                apply(&tags.para(paras[i]), f.start, f.start + 1);
            }
            apply(&tags.ghost(ghost), f.start, f.start + 1);
            hide(f.start + 1, f.end);
            decor.push(Decor::Inline { at: char_of(f.start), set });
        }
        self.color_code(p, &shape, source, tags, &char_of);
        p.decor = decor;
        p.room_below = room_below;
    }

    /// The size and rise of a font that reaches as far up and down as a formula, so that its line
    /// makes room for it. Nothing to do for one that fits the line anyway.
    fn font_for(&self, ascent: f32, descent: f32) -> (i32, i32) {
        let (size, up, down) = self.text_size();
        if ascent <= up + 1.0 && descent <= down + 1.0 {
            return (0, 0);
        }
        let em = (ascent.max(up) + descent.max(down)) / ((up + down) / size);
        let rise = ascent.max(up) - em * up / size;
        let points = em * 72.0 / 96.0;
        ((points * pango::SCALE as f32) as i32, (rise * pango::SCALE as f32) as i32)
    }

    /// The width of a `$` at a font size (in Pango units).
    fn dollar_width(&self, size: i32) -> i32 {
        let layout = self.create_pango_layout(Some("$"));
        let attrs = pango::AttrList::new();
        attrs.insert(pango::AttrSize::new(size));
        layout.set_attributes(Some(&attrs));
        layout.pixel_size().0
    }

    /// The cards behind code and the bars beside quotes.
    fn cards(
        &self,
        p: &Placed,
        shape: &Shape,
        char_of: &dyn Fn(usize) -> i32,
        around: &[Around],
        out: &mut Vec<Decor>,
    ) {
        let lines = &shape.lines;
        let mut i = 0;
        while i < lines.len() {
            if !matches!(lines[i].role, Role::Code | Role::Math) {
                i += 1;
                continue;
            }
            let from = i;
            while i + 1 < lines.len() && matches!(lines[i + 1].role, Role::Code | Role::Math) {
                i += 1;
            }
            let top = around[from].top;
            out.push(Decor::Card {
                from: char_of(lines[from].start),
                to: char_of(lines[i].start),
                left: left_of(&lines[from]),
                top,
                // A formula shown below its source isn't on the card.
                bottom: around[i].pad - around[i].own,
            });
            let name = shape.language.clone().unwrap_or_default();
            if lines[from].role == Role::Code && shape.language.is_some() && (p.key.inside || !name.is_empty()) {
                out.push(Decor::Language { at: char_of(lines[from].start), top, name });
            }
            i += 1;
        }
        let color = match shape.alert {
            Some("Note") => "accent_color",
            Some("Tip") => "success_color",
            Some("Important") => "important",
            Some("Warning") => "warning_color",
            Some("Caution") => "error_color",
            _ => "",
        };
        for level in 1..=lines.iter().map(|l| l.quotes).max().unwrap_or(0) {
            let shown = |l: &Line| l.quotes >= level;
            let mut i = 0;
            while i < lines.len() {
                if !shown(&lines[i]) {
                    i += 1;
                    continue;
                }
                let from = i;
                while i + 1 < lines.len() && shown(&lines[i + 1]) {
                    i += 1;
                }
                // The lines of a fence in it don't show.
                let mut seen = (from..=i).filter(|n| lines[*n].role != Role::Fence);
                if let Some(first) = seen.next() {
                    let last = seen.next_back().unwrap_or(first);
                    out.push(Decor::Bar {
                        from: char_of(lines[first].start),
                        to: char_of(lines[last].start),
                        left: (level as i32 - 1) * QUOTE,
                        color,
                        top: around[first].top,
                        bottom: around[last].room - around[last].own,
                    });
                }
                i += 1;
            }
        }
    }

    /// Copies the highlighter's colours onto the code of a block.
    fn color_code(&self, p: &Placed, shape: &Shape, source: &str, tags: &Tags, char_of: &dyn Fn(usize) -> i32) {
        let Some(language) = shape.language.as_ref().filter(|l| !l.is_empty()) else { return };
        let buffer = self.buffer();
        let lines: Vec<&Line> = shape.lines.iter().filter(|l| l.role == Role::Code).collect();
        // Without the indentation of a list or quote around it.
        let code: Vec<&str> = lines.iter().map(|l| &source[l.content..l.end]).collect();
        let colors = highlight::colors(&code.join("\n"), language);
        let mut at = 0;
        let mut starts = Vec::new();
        for (l, c) in lines.iter().zip(&code) {
            let n = c.chars().count() as i32;
            starts.push((at, at + n, p.start_char + char_of(l.content)));
            at += n + 1;
        }
        for (from, to, style) in colors.iter() {
            let tag = tags.code(style);
            for (a, b, place) in &starts {
                let (s, e) = ((*from).max(*a), (*to).min(*b));
                if s < e {
                    buffer.apply_tag(
                        &tag,
                        &buffer.iter_at_offset(place + s - a),
                        &buffer.iter_at_offset(place + e - a),
                    );
                }
            }
        }
    }

    /// The picture `src` links to, if it is in the notes folder and can be shown.
    fn picture(&self, src: &str) -> Option<gdk::Texture> {
        let (store, note) = self.note()?;
        let path = store.resolve_link(&note, src)?;
        let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let mut cache = self.imp().pictures.borrow_mut();
        match cache.get(&path) {
            Some((m, t)) if *m == modified => t.clone(),
            _ => {
                let texture = modified.and_then(|_| gdk::Texture::from_filename(&path).ok());
                cache.insert(path, (modified, texture.clone()));
                texture
            }
        }
    }
}

/// How far the text of a line is indented.
fn left_of(l: &Line) -> i32 {
    let list = if l.depth > 0 { MARK + NEST * (l.depth as i32 - 1) } else { 0 };
    l.quotes as i32 * QUOTE + list
}
