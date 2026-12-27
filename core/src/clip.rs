//! What the clipboard carries besides Markdown: HTML, so that text copied from a note keeps its
//! looks in a mail or a word processor, and text copied from a web page keeps them in a note.

use crate::markdown::blocks;
use pulldown_cmark::{Event, Options, Parser, html};

/// Markdown as HTML.
pub fn to_html(markdown: &str) -> String {
    let options = blocks::options() | Options::ENABLE_GFM;
    let events = Parser::new_ext(markdown, options).map(|e| match e {
        Event::SoftBreak => Event::HardBreak, // as the editor shows it: every line stays a line
        e => e,
    });
    let mut out = String::new();
    html::push_html(&mut out, events);
    out
}

/// HTML from another program as Markdown. `None` when there is nothing in it but plain text, whose
/// own version is then better: it keeps line breaks and spaces.
pub fn from_html(html: &str) -> Option<String> {
    let formatted = ["<b", "<i", "<a ", "<h", "<ul", "<ol", "<table", "<code", "<pre", "<strong", "<em", "<blockquote"];
    // `<html>`, `<head>` and `<body>` say nothing about formatting.
    let lower = html.to_lowercase().replace("<html", "").replace("<head", "").replace("<body", "").replace("<br", "");
    if !formatted.iter().any(|t| lower.contains(t)) {
        return None;
    }
    let converter = htmd::HtmlToMarkdown::builder()
        .skip_tags(vec!["script", "style", "head", "meta", "title", "noscript"])
        .options(htmd::options::Options {
            bullet_list_marker: htmd::options::BulletListMarker::Dash,
            ul_bullet_spacing: 1,
            ol_number_spacing: 1,
            ..Default::default()
        })
        .build();
    let markdown = converter.convert(html).ok()?;
    let markdown = markdown.trim();
    (!markdown.is_empty()).then(|| markdown.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_text_keeps_its_looks() {
        let html = to_html("**a** b\nc\n\n- [x] done");
        assert!(html.contains("<strong>a</strong> b<br />\nc"), "{html}");
        assert!(html.contains("<li>"), "{html}");
    }

    #[test]
    fn web_pages_become_markdown() {
        let html = "<html><body><h2>Title</h2><p>Some <b>bold</b> <a href=\"https://x.org\">link</a></p>\
                    <ul><li>one</li><li>two</li></ul><script>no()</script></body></html>";
        let md = from_html(html).unwrap();
        assert_eq!(md, "## Title\n\nSome **bold** [link](https://x.org)\n\n- one\n- two");
        assert_eq!(from_html("<html><body><p>plain</p></body></html>"), None);
        assert_eq!(from_html("<b></b>"), None);
    }
}
