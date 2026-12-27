//! Colours for the code in code blocks, from GtkSourceView's language definitions. The code is
//! highlighted in a buffer that is never shown, and the colours are copied to the note.

use super::tags::CodeStyle;
use gtk::prelude::*;
use sourceview5::prelude::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Styled ranges of a piece of code, in characters.
pub type Colors = Rc<Vec<(i32, i32, CodeStyle)>>;

type Key = (String, String, bool);

thread_local! {
    static CACHE: RefCell<HashMap<Key, Colors>> = RefCell::default();
}

/// The language called `name` in a fence: by its id, or one of the names people use for it.
pub fn language(name: &str) -> Option<sourceview5::Language> {
    let name = name.to_lowercase();
    let id = match name.as_str() {
        "" => return None,
        "bash" | "shell" | "zsh" | "console" => "sh",
        "py" => "python3",
        "python" => "python3",
        "rs" => "rust",
        "ts" => "typescript",
        "javascript" | "node" => "js",
        "c++" | "cxx" => "cpp",
        "cs" | "c#" => "c-sharp",
        "kt" => "kotlin",
        "yml" => "yaml",
        "md" => "markdown",
        "tex" => "latex",
        "patch" => "diff",
        "golang" => "go",
        "rb" => "ruby",
        "docker" => "dockerfile",
        "make" => "makefile",
        other => other,
    };
    let languages = sourceview5::LanguageManager::default();
    languages.language(id).or_else(|| languages.language(&name))
}

/// The scheme for the light or dark style of the desktop.
pub fn scheme() -> Option<sourceview5::StyleScheme> {
    let dark = adw::StyleManager::default().is_dark();
    sourceview5::StyleSchemeManager::default().scheme(if dark { "Adwaita-dark" } else { "Adwaita" })
}

pub fn colors(code: &str, language_name: &str) -> Colors {
    let key = (code.to_string(), language_name.to_string(), adw::StyleManager::default().is_dark());
    if let Some(found) = CACHE.with_borrow(|c| c.get(&key).cloned()) {
        return found;
    }
    let result = Rc::new(language(language_name).map(|l| compute(code, &l)).unwrap_or_default());
    CACHE.with_borrow_mut(|c| {
        if c.len() > 500 {
            c.clear();
        }
        c.insert(key, result.clone());
    });
    result
}

fn compute(code: &str, language: &sourceview5::Language) -> Vec<(i32, i32, CodeStyle)> {
    let buffer = sourceview5::Buffer::with_language(language);
    buffer.set_style_scheme(scheme().as_ref());
    buffer.set_text(code);
    buffer.ensure_highlight(&buffer.start_iter(), &buffer.end_iter());
    let mut out = Vec::new();
    let mut from = buffer.start_iter();
    while !from.is_end() {
        let mut to = from;
        to.forward_to_tag_toggle(None::<&gtk::TextTag>);
        let mut style = CodeStyle::default();
        for tag in from.tags() {
            if tag.is_foreground_set() {
                style.color = tag.foreground_rgba().map(|c| c.to_string());
            }
            style.bold |= tag.is_weight_set() && tag.weight() >= 600;
            style.italic |= tag.is_style_set() && tag.style() != gtk::pango::Style::Normal;
        }
        if style != CodeStyle::default() {
            out.push((from.offset(), to.offset(), style));
        }
        from = to;
    }
    out
}
