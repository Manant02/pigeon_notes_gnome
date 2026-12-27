//! Draws what stands for the hidden syntax, under the text.

use super::look::Decor;
use super::{LiveView, Spot, highlight};
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk, pango};
use pigeon_core::markdown::render::Marker;

fn alpha(c: &gdk::RGBA, a: f32) -> gdk::RGBA {
    gdk::RGBA::new(c.red(), c.green(), c.blue(), c.alpha() * a)
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> graphene::Rect {
    graphene::Rect::new(x, y, w.max(0.0), h.max(0.0))
}

impl LiveView {
    pub(super) fn paint_below(&self, snapshot: &gtk::Snapshot) {
        let view = self.visible_rect();
        let buffer = self.buffer();
        let (first, _) = self.line_at_y(view.y());
        let top_char = first.offset();
        let text = self.color();
        let left_edge = self.left_margin() as f32;
        let column = self.column() as f32;
        // GTK only repaints what it sees change, and misses the topmost pixels of letters that move:
        // they stay behind as specks. Something that comes and goes over the whole view helps.
        if self.imp().repaint.take() {
            self.imp().flip.set(!self.imp().flip.get());
        }
        if self.imp().flip.get() {
            let all = rect(view.x() as f32, view.y() as f32, view.width() as f32, view.height() as f32);
            snapshot.append_color(&gdk::RGBA::new(0.5, 0.5, 0.5, 0.005), &all);
        }
        let mut spots = Vec::new();
        let placed = self.imp().placed.borrow();
        let from = placed.partition_point(|p| p.start_char <= top_char).saturating_sub(1);
        let mut in_view = from..placed.len();
        for (i, p) in placed.iter().enumerate().skip(from) {
            let iter = |at: i32| buffer.iter_at_offset(p.start_char + at);
            let lines = |at: i32| {
                let (y, h) = self.line_yrange(&iter(at));
                (y as f32, h as f32)
            };
            let top = lines(0).0;
            if top > (view.y() + view.height()) as f32 {
                in_view.end = i;
                break;
            }
            if let Some(t) = &p.table {
                t.move_to(self, left_edge as i32, top as i32 + p.room_above);
            }
            // Where the character at `at` is. Not `iter_location`: that counts hidden characters too.
            let place = |at: i32| {
                let r = self.cursor_locations(Some(&iter(at))).0;
                (r.x() as f32, r.y() as f32, r.height() as f32)
            };
            for d in &p.decor {
                match d {
                    Decor::Card { from, to, left, top, bottom } => {
                        let y = lines(*from).0 + *top as f32;
                        let (last, h) = lines(*to);
                        let x = left_edge + *left as f32;
                        let area = rect(x, y, column - *left as f32, last + h + *bottom as f32 - y);
                        let color = highlight::scheme()
                            .and_then(|s| s.style("text"))
                            .and_then(|s| s.background())
                            .and_then(|b| gdk::RGBA::parse(b.as_str()).ok())
                            .unwrap_or(alpha(&text, 0.05));
                        snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(area, 8.0));
                        snapshot.append_color(&color, &area);
                        snapshot.pop();
                    }
                    Decor::Language { at, top, name } => {
                        let shown = if name.is_empty() { "Language…" } else { name };
                        let layout = self.small_text(shown);
                        let (w, h) = layout.pixel_size();
                        let y = lines(*at).0 + *top as f32 + 4.0;
                        let x = left_edge + column - w as f32 - 10.0;
                        self.put(snapshot, &layout, x, y, &alpha(&text, 0.5));
                        let area = rect(x - 6.0, y - 4.0, w as f32 + 12.0, h as f32 + 8.0);
                        spots.push((area, Spot::Language(p.start)));
                    }
                    Decor::Bar { from, to, left, color, top, bottom } => {
                        let y = lines(*from).0 + *top as f32;
                        let (last, h) = lines(*to);
                        let area = rect(left_edge + *left as f32, y, 3.0, last + h + *bottom as f32 - y);
                        snapshot.append_color(&self.alert_color(color).unwrap_or(alpha(&text, 0.25)), &area);
                    }
                    Decor::Title { at, left, name } => {
                        let (_, y, _) = place(*at);
                        let x = left_edge + *left as f32;
                        let layout = self.create_pango_layout(Some(name));
                        let attrs = pango::AttrList::new();
                        attrs.insert(pango::AttrInt::new_weight(pango::Weight::Bold));
                        layout.set_attributes(Some(&attrs));
                        let color = p.shape.alert.map(alert_name).and_then(|c| self.alert_color(c)).unwrap_or(text);
                        self.put(snapshot, &layout, x, y, &color);
                    }
                    Decor::Mark { at, marker, depth, left, task } => {
                        let (_, y, h) = place(*at);
                        let end = left_edge + *left as f32 - 8.0;
                        match marker {
                            Marker::Task(done) => {
                                let area = rect(end - 16.0, y + (h - 16.0) / 2.0, 16.0, 16.0);
                                self.checkbox(snapshot, &area, *done);
                                if let Some(task) = task {
                                    spots.push((area.inset_r(-4.0, -4.0), Spot::Task(p.start + task)));
                                }
                            }
                            marker => {
                                let mark = match marker {
                                    Marker::Number(n) => format!("{n}."),
                                    _ if depth % 2 == 1 => "•".into(),
                                    _ => "◦".into(),
                                };
                                let layout = self.create_pango_layout(Some(&mark));
                                let (w, mark_height) = layout.pixel_size();
                                let y = y + (h - mark_height as f32) / 2.0;
                                self.put(snapshot, &layout, end - w as f32, y, &alpha(&text, 0.55));
                            }
                        }
                    }
                    Decor::Rule { at, top } => {
                        let area = rect(left_edge, lines(*at).0 + *top as f32 + 8.0, column, 1.0);
                        snapshot.append_color(&alpha(&text, 0.15), &area);
                    }
                    Decor::Pictures { at, left, items, below } => {
                        let (y, h) = lines(*at);
                        let mut y = y + h + *below as f32 + 3.0;
                        for (texture, w, h) in items {
                            let area = rect(left_edge + *left as f32, y, *w, *h);
                            snapshot.append_scaled_texture(texture, gsk::ScalingFilter::Trilinear, &area);
                            y += h.ceil() + 6.0;
                        }
                    }
                    Decor::Inline { at, set } => {
                        let (x, y, h) = place(*at);
                        // The tallest thing on the line decides where its text stands.
                        let (_, up, down) = self.text_size();
                        let on_line = p.decor.iter().filter_map(|d| match d {
                            Decor::Inline { at, set } if (place(*at).1 - y).abs() < 1.0 => Some(set.ascent),
                            _ => None,
                        });
                        let ascent = on_line.fold(up, f32::max);
                        let baseline = if h > up + down + 1.5 { y + ascent } else { y + up };
                        let area = rect(x - 1.5, (baseline - set.ascent).round(), set.width, set.height());
                        snapshot.append_scaled_texture(&set.texture, gsk::ScalingFilter::Trilinear, &area);
                    }
                    Decor::Display { at, set, below, zoom } => {
                        let (y, h) = lines(*at);
                        let (w, height) = (set.width * zoom, set.height() * zoom);
                        let area = rect(left_edge + (column - w) / 2.0, y + h + *below as f32 + 6.0, w, height);
                        snapshot.append_scaled_texture(&set.texture, gsk::ScalingFilter::Trilinear, &area);
                    }
                    Decor::Level { at, level } => {
                        if left_edge < 24.0 {
                            continue;
                        }
                        let (_, y, h) = place(*at);
                        let layout = self.small_text(&format!("H{level}"));
                        let (w, height) = layout.pixel_size();
                        let y = y + (h - height as f32) / 2.0;
                        self.put(snapshot, &layout, left_edge - w as f32 - 6.0, y, &alpha(&text, 0.35));
                    }
                }
            }
        }
        for (_, p) in placed.iter().enumerate().filter(|(i, _)| !in_view.contains(i)) {
            if let Some(t) = &p.table {
                t.put_away(self);
            }
        }
        *self.imp().spots.borrow_mut() = spots;
    }

    fn small_text(&self, text: &str) -> pango::Layout {
        let layout = self.create_pango_layout(Some(text));
        let attrs = pango::AttrList::new();
        attrs.insert(pango::AttrFloat::new_scale(0.82));
        layout.set_attributes(Some(&attrs));
        layout
    }

    fn put(&self, snapshot: &gtk::Snapshot, layout: &pango::Layout, x: f32, y: f32, color: &gdk::RGBA) {
        snapshot.save();
        snapshot.translate(&graphene::Point::new(x.round(), y.round()));
        snapshot.append_layout(layout, color);
        snapshot.restore();
    }

    fn alert_color(&self, name: &str) -> Option<gdk::RGBA> {
        match name {
            "" => None,
            "important" => gdk::RGBA::parse("#9141ac").ok(),
            n => Some(self.named_color(n)),
        }
    }

    fn checkbox(&self, snapshot: &gtk::Snapshot, area: &graphene::Rect, done: bool) {
        let shape = gsk::RoundedRect::from_rect(*area, 5.0);
        if !done {
            let color = alpha(&self.color(), 0.35);
            snapshot.append_border(&shape, &[1.5; 4], &[color; 4]);
            return;
        }
        snapshot.push_rounded_clip(&shape);
        snapshot.append_color(&self.named_color("accent_bg_color"), area);
        snapshot.pop();
        let path = gsk::PathBuilder::new();
        path.move_to(area.x() + 4.2, area.y() + 8.4);
        path.line_to(area.x() + 7.0, area.y() + 11.2);
        path.line_to(area.x() + 12.0, area.y() + 5.2);
        let stroke = gsk::Stroke::new(2.0);
        stroke.set_line_cap(gsk::LineCap::Round);
        stroke.set_line_join(gsk::LineJoin::Round);
        snapshot.append_stroke(&path.to_path(), &stroke, &self.named_color("accent_fg_color"));
    }

    /// What is at a point of the widget.
    pub(super) fn spot_at(&self, x: f64, y: f64) -> Option<(graphene::Rect, Spot)> {
        let (bx, by) = self.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        let point = graphene::Point::new(bx as f32, by as f32);
        self.imp().spots.borrow().iter().find(|(r, _)| r.contains_point(&point)).cloned()
    }

    /// The offset of the character at a point of the widget, when there is one right there.
    pub(super) fn text_at(&self, x: f64, y: f64) -> Option<usize> {
        self.measure();
        let (bx, by) = self.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        let iter = self.iter_at_location(bx, by)?;
        Some(self.byte_at(&iter))
    }
}

fn alert_name(kind: &str) -> &'static str {
    match kind {
        "Note" => "accent_color",
        "Tip" => "success_color",
        "Important" => "important",
        "Warning" => "warning_color",
        _ => "error_color",
    }
}

/// Runs `f` once the present frame is done: sizes and places can't change while drawing.
pub fn after_frame(f: impl FnOnce() + 'static) {
    glib::idle_add_local_full(glib::Priority::HIGH_IDLE, {
        let mut f = Some(f);
        move || {
            if let Some(f) = f.take() {
                f();
            }
            glib::ControlFlow::Break
        }
    });
}
