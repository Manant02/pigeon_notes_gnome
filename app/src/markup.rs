//! Styled text runs as Pango markup, for `gtk::Label`.

use pigeon_core::markdown::render::Span;

/// Pango markup for `spans`. Links become `<a href>` (handled by the label's `activate-link`);
/// inline images show as their alt text with a picture mark (block images are shown as pictures).
pub fn markup(spans: &[Span]) -> String {
    let mut out = String::new();
    for s in spans {
        let mut open = String::new();
        let mut close = String::new();
        let mut wrap = |o: String, c: &str| {
            open.push_str(&o);
            close.insert_str(0, c);
        };
        if let Some(link) = &s.link {
            wrap(format!("<a href=\"{}\">", escape(link)), "</a>");
        }
        if s.bold {
            wrap("<b>".into(), "</b>");
        }
        if s.italic {
            wrap("<i>".into(), "</i>");
        }
        if s.strike {
            wrap("<s>".into(), "</s>");
        }
        if s.superscript {
            wrap("<sup>".into(), "</sup>");
        }
        if s.code {
            wrap("<span font_family=\"monospace\" bgcolor=\"#808080\" bgalpha=\"18%\">".into(), "</span>");
        }
        if s.math {
            wrap("<span font_family=\"serif\" style=\"italic\">".into(), "</span>");
        }
        let text = if s.image.is_some() { format!("🖼 {}", s.text) } else { s.text.clone() };
        out.push_str(&open);
        out.push_str(&escape(&text));
        out.push_str(&close);
    }
    out
}

/// Escapes text for Pango markup.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_nest_and_text_is_escaped() {
        let spans = vec![
            Span { text: "a < b & ".into(), ..Default::default() },
            Span {
                text: "bold link".into(),
                bold: true,
                link: Some("http://x?a=1&b=\"2\"".into()),
                ..Default::default()
            },
        ];
        assert_eq!(markup(&spans), "a &lt; b &amp; <a href=\"http://x?a=1&amp;b=&quot;2&quot;\"><b>bold link</b></a>");
    }
}
