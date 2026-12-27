//! What a block looks like when it is not being edited: a toolkit-neutral description (styled text
//! runs, list items, table cells) that the GTK app turns into widgets. Kept here so it can be tested.

use super::blocks::{self, Block, BlockKind};
use pulldown_cmark::{BlockQuoteKind, CodeBlockKind, Event, LinkType, Parser, Tag, TagEnd};
use regex::Regex;
use std::sync::LazyLock;

/// A bare web address in running text (GitHub-flavoured "autolinks"), without trailing punctuation.
static BARE_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?:https?://|www\.)[^\s<>]*[^\s<>.,:;!?"')\]*_~]"#).unwrap());

/// A run of text with one style.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    /// Inline `$…$` math; `text` is the formula.
    pub math: bool,
    pub superscript: bool,
    /// The link target: a URL, a relative path, or (for `[[wiki links]]`) a note name.
    pub link: Option<String>,
    /// An inline image: `text` is its alt text, this its source.
    pub image: Option<String>,
}

impl Span {
    /// Whether `other` looks the same, whatever its text.
    pub fn same_style(&self, other: &Span) -> bool {
        Span { text: String::new(), ..self.clone() } == Span { text: String::new(), ..other.clone() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker {
    Bullet,
    Number(u64),
    /// A task; `true` when done.
    Task(bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListItem {
    /// 0 for a top-level item.
    pub depth: usize,
    pub marker: Marker,
    pub spans: Vec<Span>,
    /// For a task: the byte offset of its `[ ]` / `[x]` in the block source, so it can be toggled.
    pub task_offset: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rendered {
    Heading {
        level: u8,
        spans: Vec<Span>,
    },
    Paragraph(Vec<Span>),
    List(Vec<ListItem>),
    Code {
        language: Option<String>,
        text: String,
    },
    /// A block quote, or a GitHub alert (`> [!NOTE]`) when `alert` is set; one span list per paragraph.
    Quote {
        alert: Option<&'static str>,
        paragraphs: Vec<Vec<Span>>,
    },
    Table {
        aligns: Vec<Align>,
        header: Vec<Vec<Span>>,
        rows: Vec<Vec<Vec<Span>>>,
    },
    Rule,
    Image {
        alt: String,
        src: String,
    },
    Math(String),
    /// Shown as source: front matter and raw HTML.
    Raw(String),
    Empty,
}

/// How `block` looks rendered.
pub fn render(block: &Block) -> Rendered {
    let src = block.source.as_str();
    match block.kind {
        BlockKind::Empty => Rendered::Empty,
        BlockKind::FrontMatter | BlockKind::Html => Rendered::Raw(src.to_string()),
        BlockKind::Hr => Rendered::Rule,
        BlockKind::Math => {
            Rendered::Math(src.trim().trim_start_matches("$$").trim_end_matches("$$").trim().to_string())
        }
        _ => render_markdown(block),
    }
}

fn render_markdown(block: &Block) -> Rendered {
    let src = block.source.as_str();
    let mut r = Reader::default();
    for (event, range) in Parser::new_ext(src, blocks::options()).into_offset_iter() {
        r.event(event, range, src);
    }
    r.finish(block)
}

/// Collects spans while walking the parser's events for one block.
#[derive(Default)]
struct Reader {
    spans: Vec<Span>,
    bold: u32,
    italic: u32,
    strike: u32,
    superscript: u32,
    links: Vec<String>,
    image: Option<(String, String)>,
    heading: Option<u8>,
    code: Option<(Option<String>, String)>,
    // Lists: one counter per open list (None for bullets), and the items read so far.
    lists: Vec<Option<u64>>,
    items: Vec<ListItem>,
    // Quotes and alerts.
    quote: Option<Option<&'static str>>,
    paragraphs: Vec<Vec<Span>>,
    // Tables.
    aligns: Vec<pulldown_cmark::Alignment>,
    in_head: bool,
    cells: Vec<Vec<Span>>,
    header: Vec<Vec<Span>>,
    rows: Vec<Vec<Vec<Span>>>,
    is_table: bool,
}

impl Reader {
    fn push(&mut self, text: &str, code: bool, math: bool) {
        if text.is_empty() {
            return;
        }
        if let Some((_, alt)) = &mut self.image {
            alt.push_str(text);
            return;
        }
        let span = Span {
            text: text.to_string(),
            bold: self.bold > 0,
            italic: self.italic > 0,
            strike: self.strike > 0,
            code,
            math,
            superscript: self.superscript > 0,
            link: self.links.last().cloned(),
            image: None,
        };
        // Merge with the previous run when the style is the same.
        if let Some(last) = self.spans.last_mut()
            && !code
            && !math
            && last.same_style(&span)
        {
            last.text.push_str(text);
            return;
        }
        self.spans.push(span);
    }

    /// Pushes text, turning bare web addresses into links.
    fn push_linkified(&mut self, text: &str) {
        let mut last = 0;
        for m in BARE_URL.find_iter(text) {
            self.push(&text[last..m.start()], false, false);
            let url =
                if m.as_str().starts_with("www.") { format!("https://{}", m.as_str()) } else { m.as_str().to_string() };
            self.links.push(url);
            self.push(m.as_str(), false, false);
            self.links.pop();
            last = m.end();
        }
        self.push(&text[last..], false, false);
    }

    fn take(&mut self) -> Vec<Span> {
        let mut spans = std::mem::take(&mut self.spans);
        // Lines inside a block end in breaks; trailing ones would show as blank lines.
        while spans.last().is_some_and(|s| s.text.trim().is_empty() && s.image.is_none()) {
            spans.pop();
        }
        if let Some(last) = spans.last_mut()
            && last.image.is_none()
            && !last.code
        {
            let trimmed = last.text.trim_end().to_string();
            last.text = trimmed;
        }
        spans
    }

    fn event(&mut self, event: Event, range: std::ops::Range<usize>, src: &str) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => self.heading = Some(level as u8),
                Tag::Strong => self.bold += 1,
                Tag::Emphasis => self.italic += 1,
                Tag::Strikethrough => self.strike += 1,
                Tag::Superscript => self.superscript += 1,
                Tag::Link { link_type, dest_url, .. } => {
                    let target = if matches!(link_type, LinkType::WikiLink { .. }) {
                        format!("wiki:{dest_url}")
                    } else {
                        dest_url.to_string()
                    };
                    self.links.push(target);
                }
                Tag::Image { dest_url, .. } => self.image = Some((dest_url.to_string(), String::new())),
                Tag::CodeBlock(kind) => {
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => {
                            info.split_whitespace().next().map(str::to_string).filter(|s| !s.is_empty())
                        }
                        CodeBlockKind::Indented => None,
                    };
                    self.code = Some((lang, String::new()));
                }
                Tag::List(start) => {
                    self.flush_item();
                    self.lists.push(start);
                }
                Tag::Item => {
                    self.flush_item();
                    let depth = self.lists.len().saturating_sub(1);
                    let marker = match self.lists.last_mut() {
                        Some(Some(n)) => {
                            let m = Marker::Number(*n);
                            *n += 1;
                            m
                        }
                        _ => Marker::Bullet,
                    };
                    self.items.push(ListItem { depth, marker, spans: Vec::new(), task_offset: None });
                }
                Tag::BlockQuote(kind) => {
                    if self.quote.is_none() {
                        self.quote = Some(kind.map(alert_name));
                    }
                }
                Tag::Table(aligns) => {
                    self.is_table = true;
                    self.aligns = aligns;
                }
                Tag::TableHead => self.in_head = true,
                Tag::Paragraph
                    // A second paragraph in a list item or quote starts on a new line.
                    if !self.spans.is_empty() => {
                        self.push("\n", false, false);
                    }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
                TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
                TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
                TagEnd::Superscript => self.superscript = self.superscript.saturating_sub(1),
                TagEnd::Link => {
                    self.links.pop();
                }
                TagEnd::Image => {
                    if let Some((src, alt)) = self.image.take() {
                        self.spans.push(Span {
                            text: alt,
                            image: Some(src),
                            link: self.links.last().cloned(),
                            ..Default::default()
                        });
                    }
                }
                TagEnd::List(_) => {
                    self.flush_item();
                    self.lists.pop();
                }
                TagEnd::Item => self.flush_item(),
                TagEnd::Paragraph if self.quote.is_some() && self.lists.is_empty() => {
                    let p = self.take();
                    self.paragraphs.push(p);
                }
                TagEnd::TableCell => {
                    let c = self.take();
                    self.cells.push(c);
                }
                TagEnd::TableHead => {
                    self.in_head = false;
                    self.header = std::mem::take(&mut self.cells);
                }
                TagEnd::TableRow => {
                    let row = std::mem::take(&mut self.cells);
                    self.rows.push(row);
                }
                _ => {}
            },
            Event::Text(t) => {
                if let Some((_, code)) = &mut self.code {
                    code.push_str(&t);
                } else if self.links.is_empty() && self.image.is_none() {
                    self.push_linkified(&t);
                } else {
                    self.push(&t, false, false);
                }
            }
            Event::Code(t) => self.push(&t, true, false),
            Event::InlineMath(t) => self.push(&t, false, true),
            Event::DisplayMath(t) => self.push(&t, false, true),
            Event::SoftBreak | Event::HardBreak => self.push("\n", false, false),
            Event::Html(t) | Event::InlineHtml(t) => self.push(&t, false, false),
            Event::FootnoteReference(name) => {
                self.superscript += 1;
                self.push(&format!("[{name}]"), false, false);
                self.superscript -= 1;
            }
            Event::TaskListMarker(done) => {
                if let Some(item) = self.items.last_mut() {
                    item.marker = Marker::Task(done);
                    item.task_offset = src[range.clone()].find('[').map(|i| range.start + i);
                }
            }
            Event::Rule => {}
        }
    }

    /// Moves the spans read so far into the current list item.
    fn flush_item(&mut self) {
        if self.lists.is_empty() {
            return;
        }
        let spans = self.take();
        if let Some(item) = self.items.last_mut() {
            item.spans.extend(spans);
        }
    }

    fn finish(mut self, block: &Block) -> Rendered {
        if let Some((language, text)) = self.code.take() {
            return Rendered::Code { language, text: text.strip_suffix('\n').unwrap_or(&text).to_string() };
        }
        if !self.items.is_empty() {
            return Rendered::List(self.items);
        }
        if self.is_table {
            let aligns = self
                .aligns
                .iter()
                .map(|a| match a {
                    pulldown_cmark::Alignment::None => Align::None,
                    pulldown_cmark::Alignment::Left => Align::Left,
                    pulldown_cmark::Alignment::Center => Align::Center,
                    pulldown_cmark::Alignment::Right => Align::Right,
                })
                .collect();
            return Rendered::Table { aligns, header: self.header, rows: self.rows };
        }
        if let Some(alert) = self.quote {
            let rest = self.take();
            let mut paragraphs = self.paragraphs;
            if !rest.is_empty() {
                paragraphs.push(rest);
            }
            return Rendered::Quote { alert, paragraphs };
        }
        let spans = self.take();
        if let Some(level) = self.heading {
            return Rendered::Heading { level, spans };
        }
        if block.kind == BlockKind::Image
            && let [Span { image: Some(src), text, .. }] = spans.as_slice()
        {
            return Rendered::Image { alt: text.clone(), src: src.clone() };
        }
        Rendered::Paragraph(spans)
    }
}

pub(super) fn alert_name(kind: BlockQuoteKind) -> &'static str {
    match kind {
        BlockQuoteKind::Note => "Note",
        BlockQuoteKind::Tip => "Tip",
        BlockQuoteKind::Important => "Important",
        BlockQuoteKind::Warning => "Warning",
        BlockQuoteKind::Caution => "Caution",
    }
}

/// `source` with the task at `offset` (see [`ListItem::task_offset`]) checked or unchecked.
pub fn toggle_task(source: &str, offset: usize) -> Option<String> {
    let mark = source.get(offset..offset + 3)?;
    let replacement = match mark {
        "[ ]" => "[x]",
        "[x]" | "[X]" => "[ ]",
        _ => return None,
    };
    Some(format!("{}{}{}", &source[..offset], replacement, &source[offset + 3..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::blocks::parse;

    fn one(doc: &str) -> Rendered {
        render(&parse(doc)[0])
    }

    fn text(spans: &[Span]) -> String {
        spans.iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn inline_styles() {
        let Rendered::Paragraph(spans) = one("say **hi** *there* `code` ~~no~~ [link](http://x) $E=mc^2$\n") else {
            panic!()
        };
        assert_eq!(text(&spans), "say hi there code no link E=mc^2");
        assert!(spans.iter().any(|s| s.bold && s.text == "hi"));
        assert!(spans.iter().any(|s| s.italic && s.text == "there"));
        assert!(spans.iter().any(|s| s.code && s.text == "code"));
        assert!(spans.iter().any(|s| s.strike && s.text == "no"));
        assert!(spans.iter().any(|s| s.link.as_deref() == Some("http://x") && s.text == "link"));
        assert!(spans.iter().any(|s| s.math && s.text == "E=mc^2"));
    }

    #[test]
    fn headings_and_line_breaks() {
        assert_eq!(
            one("## Hello *world*\n"),
            Rendered::Heading {
                level: 2,
                spans: vec![
                    Span { text: "Hello ".into(), ..Default::default() },
                    Span { text: "world".into(), italic: true, ..Default::default() },
                ],
            }
        );
        let Rendered::Paragraph(spans) = one("one\ntwo\n") else { panic!() };
        assert_eq!(text(&spans), "one\ntwo");
    }

    #[test]
    fn lists_with_tasks_and_nesting() {
        let src = "- one\n- [x] two\n  - nested\n3. num\n";
        let blocks = parse(src);
        let Rendered::List(items) = render(&blocks[0]) else { panic!() };
        let summary: Vec<_> = items.iter().map(|i| (i.depth, i.marker, text(&i.spans))).collect();
        assert_eq!(
            summary,
            vec![
                (0, Marker::Bullet, "one".to_string()),
                (0, Marker::Task(true), "two".to_string()),
                (1, Marker::Bullet, "nested".to_string()),
            ]
        );
        let task = items[1].task_offset.unwrap();
        let toggled = toggle_task(&blocks[0].source, task).unwrap();
        assert!(toggled.starts_with("- one\n- [ ] two"), "{toggled}");
        let Rendered::List(numbered) = render(&parse("3. a\n4. b\n")[0]) else { panic!() };
        assert_eq!(numbered.iter().map(|i| i.marker).collect::<Vec<_>>(), vec![Marker::Number(3), Marker::Number(4)]);
    }

    #[test]
    fn code_quotes_alerts_tables_images() {
        assert_eq!(
            one("```rust\nlet a = 1;\n```\n"),
            Rendered::Code { language: Some("rust".into()), text: "let a = 1;".into() }
        );
        let Rendered::Quote { alert: None, paragraphs } = one("> quoted\n> more\n") else { panic!() };
        assert_eq!(text(&paragraphs[0]), "quoted\nmore");
        let Rendered::Quote { alert: Some("Warning"), paragraphs } = one("> [!WARNING]\n> careful\n") else { panic!() };
        assert_eq!(text(&paragraphs[0]), "careful");
        let Rendered::Table { header, rows, aligns } = one("| a | b |\n|:--|--:|\n| 1 | **2** |\n") else { panic!() };
        assert_eq!(header.iter().map(|c| text(c)).collect::<Vec<_>>(), vec!["a", "b"]);
        assert_eq!(rows[0].iter().map(|c| text(c)).collect::<Vec<_>>(), vec!["1", "2"]);
        assert_eq!(aligns, vec![Align::Left, Align::Right]);
        assert_eq!(
            one("![a cat](My%20note.assets/cat.png)\n"),
            Rendered::Image { alt: "a cat".into(), src: "My%20note.assets/cat.png".into() }
        );
        assert_eq!(one("$$\nx^2\n$$\n"), Rendered::Math("x^2".into()));
    }

    #[test]
    fn bare_web_addresses_become_links() {
        let Rendered::Paragraph(spans) = one("see https://example.com/a_b. And www.x.org, or [t](https://y.z)\n")
        else {
            panic!()
        };
        let links: Vec<_> =
            spans.iter().filter_map(|s| s.link.as_ref().map(|l| (s.text.as_str(), l.as_str()))).collect();
        assert_eq!(
            links,
            vec![
                ("https://example.com/a_b", "https://example.com/a_b"),
                ("www.x.org", "https://www.x.org"),
                ("t", "https://y.z")
            ]
        );
        assert_eq!(text(&spans), "see https://example.com/a_b. And www.x.org, or t");
    }

    #[test]
    fn wiki_links_are_marked() {
        let Rendered::Paragraph(spans) = one("see [[Other note]]\n") else { panic!() };
        assert!(spans.iter().any(|s| s.link.as_deref() == Some("wiki:Other note")), "{spans:?}");
    }
}
