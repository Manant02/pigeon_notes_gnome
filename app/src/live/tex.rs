//! Typesets LaTeX formulas as pictures, in the colour and size of the text around them.

use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// How much larger than the text formulas are set: their font looks small next to the interface's.
const SCALE: f32 = 1.12;
/// Pixels per point of the pictures, so they stay sharp on high-density displays.
const DENSITY: f32 = 3.0;

/// A typeset formula; sizes in pixels.
pub struct Typeset {
    pub texture: gdk::Texture,
    pub width: f32,
    /// Above and below the line the text stands on.
    pub ascent: f32,
    pub descent: f32,
}

impl Typeset {
    pub fn height(&self) -> f32 {
        self.ascent + self.descent
    }
}

type Key = (String, bool, u32, [u8; 4]);

thread_local! {
    static CACHE: RefCell<HashMap<Key, Option<Rc<Typeset>>>> = RefCell::default();
}

/// The formula set in `color` for text of `size` pixels; `None` when it isn't valid LaTeX.
pub fn typeset(latex: &str, display: bool, size: f32, color: &gdk::RGBA) -> Option<Rc<Typeset>> {
    let byte = |c: f32| (c * 255.0).round() as u8;
    let rgba = [byte(color.red()), byte(color.green()), byte(color.blue()), byte(color.alpha())];
    let key = (latex.to_string(), display, (size * 8.0) as u32, rgba);
    if let Some(found) = CACHE.with_borrow(|c| c.get(&key).cloned()) {
        return found;
    }
    // The typesetter is young: a formula it stumbles over must not take the open note with it.
    let result = std::panic::catch_unwind(|| render(latex, display, size, color)).ok().flatten().map(Rc::new);
    CACHE.with_borrow_mut(|c| {
        // Every state of a formula being typed ends up here.
        if c.len() > 1000 {
            c.clear();
        }
        c.insert(key, result.clone());
    });
    result
}

fn render(latex: &str, display: bool, size: f32, color: &gdk::RGBA) -> Option<Typeset> {
    if latex.trim().is_empty() {
        return None;
    }
    let nodes = ratex_parser::parser::parse(latex).ok()?;
    let ink = ratex_types::Color { r: color.red(), g: color.green(), b: color.blue(), a: color.alpha() };
    let mut options = ratex_layout::LayoutOptions::default().with_color(ink);
    if !display {
        options = options.with_style(ratex_types::MathStyle::Text);
    }
    let list = ratex_layout::to_display_list(&ratex_layout::layout(&nodes, &options));
    let em = size * SCALE;
    // Letters reach a little over the edges of their boxes.
    let padding = 2.0;
    let png = ratex_render::render_to_png(
        &list,
        &ratex_render::RenderOptions {
            font_size: em,
            padding,
            device_pixel_ratio: DENSITY,
            background_color: ratex_types::Color { r: 0.0, g: 0.0, b: 0.0, a: 0.0 },
            ..Default::default()
        },
    )
    .ok()?;
    let texture = gdk::Texture::from_bytes(&glib::Bytes::from_owned(png)).ok()?;
    let height = texture.height() as f32 / DENSITY;
    let descent = list.depth as f32 * em + padding;
    Some(Typeset { width: texture.width() as f32 / DENSITY, ascent: height - descent, descent, texture })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formulas_are_set_and_mistakes_are_not() {
        let black = gdk::RGBA::BLACK;
        let small = typeset("x", false, 16.0, &black).unwrap();
        let tall = typeset("\\frac{\\frac{a}{b}}{c}", true, 16.0, &black).unwrap();
        assert!(tall.height() > small.height() * 2.0);
        assert!(small.width > 5.0 && small.width < 30.0, "{}", small.width);
        assert!(typeset("\\frac{", true, 16.0, &black).is_none());
        assert!(typeset("  ", true, 16.0, &black).is_none());
    }
}
