//! What a block looks like while it stays editable: which characters of its source are Markdown
//! syntax to hide, how the rest is styled, and what is drawn in place of the hidden parts (bullets,
//! checkboxes, pictures, formulas). The live editor shows the source itself, so nothing is ever
//! converted back: hiding is all that separates what is seen from what is saved.
//!
//! Offsets are byte offsets into the block's source. Syntax around words (`**`, links, `$`) has an
//! owner and shows while the cursor touches it, like the Android app's `InlineStyler`; syntax at the
//! start of a line (`#`, `-`, `>`) and code fences stay hidden and are changed with commands.

use super::blocks::{self, Block, BlockKind};
use super::render::{Marker, alert_name};
use pulldown_cmark::{CodeBlockKind, Event, LinkType, Parser, Tag, TagEnd};
use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Style {
    Bold,
    Italic,
    Strike,
    Underline,
    Code,
    Highlight,
    Superscript,
    Subscript,
    Link,
    /// The source of a formula, shown while the cursor is in it.
    Math,
    Heading(u8),
    /// The text of a task that is done.
    Done,
    /// Syntax and raw HTML: shown, but fainter than text.
    Dim,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub start: usize,
    pub end: usize,
    pub style: Style,
}

/// Characters that are not shown, unless the cursor or selection touches `owner`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hidden {
    pub start: usize,
    pub end: usize,
    /// `None`: hidden wherever the cursor is.
    pub owner: Option<(usize, usize)>,
}

impl Hidden {
    /// Whether it is hidden with the selection (or cursor) at `selection`, `None` when that is in another block.
    pub fn applies(&self, selection: Option<(usize, usize)>) -> bool {
        match (self.owner, selection) {
            (Some(owner), Some(s)) => !touches(owner, s),
            _ => true,
        }
    }
}

/// Whether the selection `s` overlaps `range` or sits right at one of its ends.
pub fn touches(range: (usize, usize), s: (usize, usize)) -> bool {
    s.0 <= range.1 && s.1 >= range.0
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub start: usize,
    pub end: usize,
    /// A URL, a relative path, or `wiki:Name`.
    pub target: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub start: usize,
    pub end: usize,
    pub alt: String,
    pub src: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Formula {
    pub start: usize,
    pub end: usize,
    pub latex: String,
    /// Centred on lines of its own (`$$…$$`), not in running text.
    pub display: bool,
}

/// What a line of the source is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Text,
    /// A blank line inside a block, shown as the space between two list items.
    Gap,
    /// The `[!NOTE]` line of an alert.
    AlertTitle(&'static str),
    /// A line that is all syntax and never shown: a code fence, the `$$` of a formula.
    Fence,
    Code,
    /// The source of a display formula.
    Math,
    Table,
    Rule,
    /// Shown as written: front matter and HTML.
    Raw,
}

/// The bullet, number or checkbox drawn before a list item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemMark {
    pub marker: Marker,
    /// Of a task: where its `[ ]` is.
    pub task: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub start: usize,
    /// Without the newline.
    pub end: usize,
    /// Where the text starts, after any hidden syntax: the first place the cursor may be.
    pub content: usize,
    pub role: Role,
    pub quotes: u8,
    /// How many list items the line is nested in; 0 outside lists.
    pub depth: u8,
    pub mark: Option<ItemMark>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    pub lines: Vec<Line>,
    pub styles: Vec<Run>,
    pub hidden: Vec<Hidden>,
    pub links: Vec<Link>,
    pub pictures: Vec<Picture>,
    pub formulas: Vec<Formula>,
    pub alert: Option<&'static str>,
    /// The language of a fenced code block, `Some("")` when none is given.
    pub language: Option<String>,
}

impl Shape {
    /// The line holding `offset`.
    pub fn line_at(&self, offset: usize) -> Option<&Line> {
        self.lines.iter().rev().find(|l| l.start <= offset)
    }

    fn hide(&mut self, start: usize, end: usize, owner: Option<(usize, usize)>) {
        if end > start {
            self.hidden.push(Hidden { start, end, owner });
        }
    }

    fn style(&mut self, start: usize, end: usize, style: Style) {
        if end > start {
            self.styles.push(Run { start, end, style });
        }
    }
}

/// How `block` looks.
pub fn shape(block: &Block) -> Shape {
    let src = block.source.as_str();
    let mut shape = Shape::default();
    match block.kind {
        BlockKind::Empty => plain_lines(src, Role::Text, &mut shape),
        BlockKind::FrontMatter | BlockKind::Html => {
            plain_lines(src, Role::Raw, &mut shape);
            shape.style(0, src.len(), Style::Dim);
        }
        BlockKind::Table => plain_lines(src, Role::Table, &mut shape),
        BlockKind::Hr => {
            plain_lines(src, Role::Rule, &mut shape);
            shape.style(0, src.len(), Style::Dim);
        }
        BlockKind::Math => math_block(src, &mut shape),
        // The first line of a code block that is still being typed (see `live::pieces`).
        BlockKind::Paragraph if blocks::unclosed_fence(src).is_some() => plain_lines(src, Role::Text, &mut shape),
        _ => markdown(src, &mut shape),
    }
    shape
}

/// The shape of a table cell: inline Markdown only, whatever the text starts with.
pub fn cell(src: &str) -> Shape {
    let mut shape = Shape::default();
    plain_lines(src, Role::Text, &mut shape);
    // A zero-width guard would shift offsets; the parser only sees the text as one paragraph when
    // it can't start a block, so block-level events are simply ignored here.
    let mut w = Inline::new(src);
    for (event, range) in Parser::new_ext(src, blocks::options()).into_offset_iter() {
        w.event(&event, range, &mut shape);
    }
    w.finish(&mut shape);
    shape
}

fn line_ranges(src: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut start = 0;
    src.split('\n').map(move |l| {
        let r = (start, start + l.len());
        start += l.len() + 1;
        r
    })
}

fn plain_lines(src: &str, role: Role, shape: &mut Shape) {
    shape.lines = line_ranges(src)
        .map(|(start, end)| Line { start, end, content: start, role, quotes: 0, depth: 0, mark: None })
        .collect();
}

fn math_block(src: &str, shape: &mut Shape) {
    plain_lines(src, Role::Math, shape);
    let last = shape.lines.len() - 1;
    // With nothing between the `$$` lines there is no place for the cursor, so they stay visible.
    if last >= 2 {
        for i in [0, last] {
            let l = &mut shape.lines[i];
            if src[l.start..l.end].trim() == "$$" {
                l.role = Role::Fence;
            }
        }
    }
    let latex = src.trim().trim_start_matches("$$").trim_end_matches("$$").trim().to_string();
    shape.formulas.push(Formula { start: 0, end: src.len(), latex, display: true });
}

/// A quote or list item the lines of a block may be inside of.
struct Container {
    start: usize,
    end: usize,
    item: Option<Item>,
}

struct Item {
    mark: ItemMark,
    /// Where its text starts on its first line.
    content: usize,
    /// How far its other lines are indented.
    width: usize,
}

struct CodeRange {
    start: usize,
    end: usize,
    fenced: bool,
}

static ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:[-+*]|\d{1,9}[.)])([ \t]+|$)").unwrap());
static QUOTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[ \t]{0,3}>[ \t]?").unwrap());
static ATX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#{1,6}[ \t]+").unwrap());
static ATX_CLOSE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t]+#+[ \t]*$").unwrap());
static FENCE_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[ \t]*(`{3,}|~{3,})[ \t]*$").unwrap());

/// A list item with nothing in it yet.
static EMPTY_ITEM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^[ \t>]*(?:[-+*]|\d{1,9}[.)])[ \t]+(?:\[[ xX]\][ \t]+)?$").unwrap());

/// `src` with a letter in every empty list item, and where they were put (offsets in the result).
/// Without one Markdown reads `- ` below a line of text as the underline of a heading and an empty
/// `- [ ]` as brackets, so a list would change its looks while its next item is being typed.
fn fill_empty_items(src: &str) -> (String, Vec<usize>) {
    let mut filled = String::with_capacity(src.len() + 4);
    let mut at = Vec::new();
    let mut last = 0;
    for m in EMPTY_ITEM.find_iter(src) {
        filled.push_str(&src[last..m.end()]);
        at.push(filled.len());
        filled.push('x');
        last = m.end();
    }
    filled.push_str(&src[last..]);
    (filled, at)
}

fn markdown(src: &str, shape: &mut Shape) {
    let (filled, letters) = fill_empty_items(src);
    let original = |offset: usize| offset - letters.iter().filter(|&&l| l < offset).count();
    let mut containers: Vec<Container> = Vec::new();
    let mut codes: Vec<CodeRange> = Vec::new();
    let mut headings: Vec<(usize, usize, u8)> = Vec::new();
    let mut raw: Vec<(usize, usize)> = Vec::new();
    let mut counters: Vec<Option<u64>> = Vec::new();
    let mut w = Inline::new(src);
    for (event, range) in Parser::new_ext(&filled, blocks::options()).into_offset_iter() {
        let range = original(range.start)..original(range.end);
        match &event {
            Event::Start(Tag::BlockQuote(kind)) => {
                if let (Some(kind), None) = (kind, shape.alert) {
                    shape.alert = Some(alert_name(*kind));
                }
                containers.push(Container { start: range.start, end: range.end, item: None });
            }
            Event::Start(Tag::List(first)) => counters.push(*first),
            Event::End(TagEnd::List(_)) => {
                counters.pop();
            }
            Event::Start(Tag::Item) => {
                let marker = match counters.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        Marker::Number(*n - 1)
                    }
                    _ => Marker::Bullet,
                };
                let indent = src[range.start..range.end].len() - src[range.start..range.end].trim_start().len();
                let start = range.start + indent;
                let width = ITEM.find(line_from(src, start)).map_or(0, |m| m.len());
                containers.push(Container {
                    start,
                    end: range.end,
                    item: Some(Item { mark: ItemMark { marker, task: None }, content: start + width, width }),
                });
            }
            Event::TaskListMarker(done) => {
                let at = src[range.clone()].find('[').map_or(range.start, |i| range.start + i);
                let item = containers.iter_mut().rev().filter_map(|c| c.item.as_mut()).find(|i| i.content <= at);
                if let Some(item) = item {
                    item.mark = ItemMark { marker: Marker::Task(*done), task: Some(at) };
                    let after = line_from(src, at + 3);
                    item.content = at + 3 + (after.len() - after.trim_start_matches([' ', '\t']).len());
                }
                w.protect(at, at + 3);
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let fenced = matches!(kind, CodeBlockKind::Fenced(_));
                if let CodeBlockKind::Fenced(info) = kind
                    && shape.language.is_none()
                {
                    shape.language = Some(info.split_whitespace().next().unwrap_or("").to_string());
                }
                // Up to the end of its last line of text: the range of an open fence runs on.
                let end = range.start + src[range.clone()].trim_end_matches('\n').len();
                codes.push(CodeRange { start: range.start, end, fenced });
                w.protect(range.start, range.end);
            }
            Event::Start(Tag::Heading { level, .. }) => headings.push((range.start, range.end, *level as u8)),
            Event::Start(Tag::Table(_)) | Event::Start(Tag::HtmlBlock) => raw.push((range.start, range.end)),
            _ => {}
        }
        w.event(&event, range, shape);
    }

    containers.sort_by_key(|c| (c.start, std::cmp::Reverse(c.end)));
    for (ls, le) in line_ranges(src) {
        let line = line_of(src, ls, le, &containers, &codes, &headings, &raw, shape);
        shape.lines.push(line);
    }
    reveal_empty_code(src, &codes, shape);
    w.finish(shape);
}

fn line_from(src: &str, at: usize) -> &str {
    let rest = src.get(at..).unwrap_or("");
    &rest[..rest.find('\n').unwrap_or(rest.len())]
}

#[allow(clippy::too_many_arguments)]
fn line_of(
    src: &str,
    ls: usize,
    le: usize,
    containers: &[Container],
    codes: &[CodeRange],
    headings: &[(usize, usize, u8)],
    raw: &[(usize, usize)],
    shape: &mut Shape,
) -> Line {
    let mut line = Line { start: ls, end: le, content: ls, role: Role::Text, quotes: 0, depth: 0, mark: None };
    let mut p = ls;
    let mut done = false;
    for c in containers.iter().filter(|c| c.start <= le && c.end > ls) {
        match &c.item {
            None => {
                line.quotes += 1;
                if let Some(m) = QUOTE.find(&src[p..le]) {
                    p += m.end();
                }
            }
            Some(item) if c.start >= ls => {
                // A lone `-` is still being typed: a list only once a space follows it.
                if item.width == 0 || !src[c.start..item.content.min(le)].ends_with([' ', '\t']) {
                    continue;
                }
                line.depth += 1;
                p = item.content.min(le);
                line.mark = Some(item.mark);
                done = item.mark.marker == Marker::Task(true);
            }
            Some(item) => {
                line.depth += 1;
                let spaces = src[p..le].len() - src[p..le].trim_start_matches([' ', '\t']).len();
                let tab = src[p..le].starts_with('\t');
                p += if tab { 1 } else { spaces.min(item.width.max(1)) };
                done |= item.mark.marker == Marker::Task(true);
            }
        }
    }
    if let Some(code) = codes.iter().find(|c| c.start <= le && c.end >= ls && c.start < c.end) {
        let first = code.start >= ls;
        let closing = !first && code.fenced && code.end <= le && FENCE_LINE.is_match(&src[p..le]);
        line.role = if code.fenced && (first || closing) { Role::Fence } else { Role::Code };
        if !code.fenced {
            let spaces = src[p..le].len() - src[p..le].trim_start_matches(' ').len();
            p += if src[p..le].starts_with('\t') { 1 } else { spaces.min(4) };
        }
        line.content = p;
        shape.hide(ls, p, None);
        return line;
    }
    if raw.iter().any(|r| r.0 <= le && r.1 > ls) {
        line.role = Role::Raw;
        line.content = p;
        shape.hide(ls, p, None);
        shape.style(p, le, Style::Dim);
        return line;
    }
    if (line.depth > 0 || line.quotes > 0) && line.mark.is_none() {
        p += src[p..le].len() - src[p..le].trim_start_matches([' ', '\t']).len();
    }
    if line.quotes == 0 && line.mark.is_none() && src[p..le].trim().is_empty() {
        line.role = Role::Gap;
        line.content = le;
        return line;
    }
    if let Some(&(hs, he, level)) = headings.iter().find(|h| h.0 <= le && h.1 > ls) {
        let he = he.min(src.len());
        if hs >= ls {
            match ATX.find(&src[p..le]) {
                Some(m) => {
                    p += m.end();
                    if let Some(close) = ATX_CLOSE.find(&src[p..le]) {
                        shape.hide(p + close.start(), p + close.end(), Some((ls, le)));
                    }
                    shape.style(p, le, Style::Heading(level));
                }
                None if src[p..le].starts_with('#') => {} // `#` with nothing after it yet
                None => {
                    // Text underlined with `===` or `---`.
                    let text = src[hs..he].trim_end();
                    if let Some(newline) = text.rfind('\n') {
                        shape.style(hs, hs + newline, Style::Heading(level));
                        shape.hide(hs + newline, hs + text.len(), Some((hs, hs + text.len())));
                        shape.style(hs + newline + 1, hs + text.len(), Style::Dim);
                    }
                }
            }
        }
    }
    if let (Some(kind), 0) = (shape.alert, ls) {
        line.role = Role::AlertTitle(kind);
        shape.hide(p, le, Some((ls, le)));
        shape.style(p, le, Style::Dim);
    }
    if done {
        shape.style(p, le, Style::Done);
    }
    line.content = p;
    shape.hide(ls, p, None);
    line
}

/// A code block with nothing between its fences has no line for the cursor: its fences stay visible.
fn reveal_empty_code(src: &str, codes: &[CodeRange], shape: &mut Shape) {
    for c in codes.iter().filter(|c| c.fenced) {
        let inside = |l: &Line| l.start <= c.end && l.end >= c.start;
        if !shape.lines.iter().any(|l| inside(l) && l.role == Role::Code) {
            for l in shape.lines.iter_mut().filter(|l| inside(l)) {
                l.role = Role::Raw;
            }
            let end = c.end.min(src.len());
            shape.style(c.start, end, Style::Dim);
        }
    }
}

// ---- inline syntax --------------------------------------------------------------------------

static HIGHLIGHT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"==([^=\n]+)==").unwrap());
static SUPERSCRIPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\^([^\s^]+)\^").unwrap());
static SUBSCRIPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"~([^\s~]+)~").unwrap());
static ESCAPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\[!-/:-@\[-`{-~]").unwrap());
static BARE_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?:https?://|www\.)[^\s<>]*[^\s<>.,:;!?"')\]*_~]"#).unwrap());
static HTML_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^<(/?)([a-zA-Z]+)\s*>$").unwrap());

/// An open inline element: its kind, range, and how far its content reaches.
struct Open {
    kind: OpenKind,
    start: usize,
    end: usize,
    content: Option<(usize, usize)>,
}

enum OpenKind {
    Styled(Style),
    Link(String),
    Image(String, String),
    Other,
}

/// Collects the inline syntax of a block while walking the parser's events.
struct Inline<'a> {
    src: &'a str,
    stack: Vec<Open>,
    /// Where `==`, `\` and web addresses are plain text: code, formulas, link targets, HTML.
    protected: Vec<(usize, usize)>,
    /// Open HTML tags: name and range.
    html: Vec<(String, usize, usize)>,
}

impl<'a> Inline<'a> {
    fn new(src: &'a str) -> Self {
        Inline { src, stack: Vec::new(), protected: Vec::new(), html: Vec::new() }
    }

    fn protect(&mut self, start: usize, end: usize) {
        self.protected.push((start, end));
    }

    fn is_protected(&self, start: usize, end: usize) -> bool {
        self.protected.iter().any(|&(s, e)| start < e && end > s)
    }

    fn event(&mut self, event: &Event, range: std::ops::Range<usize>, shape: &mut Shape) {
        if !matches!(event, Event::End(_))
            && let Some(parent) = self.stack.last_mut()
        {
            let c = parent.content.get_or_insert((range.start, range.end));
            c.0 = c.0.min(range.start);
            c.1 = c.1.max(range.end);
        }
        let in_image = self.stack.iter().any(|o| matches!(o.kind, OpenKind::Image(..)));
        match event {
            Event::Start(tag) => {
                let kind = match tag {
                    Tag::Strong => OpenKind::Styled(Style::Bold),
                    Tag::Emphasis => OpenKind::Styled(Style::Italic),
                    Tag::Strikethrough => OpenKind::Styled(Style::Strike),
                    Tag::Link { link_type, dest_url, .. } => OpenKind::Link(match link_type {
                        LinkType::WikiLink { .. } => format!("wiki:{dest_url}"),
                        LinkType::Email => format!("mailto:{dest_url}"),
                        _ => dest_url.to_string(),
                    }),
                    Tag::Image { dest_url, .. } => OpenKind::Image(dest_url.to_string(), String::new()),
                    _ => OpenKind::Other,
                };
                self.stack.push(Open { kind, start: range.start, end: range.end, content: None });
            }
            Event::End(_) => {
                if let Some(open) = self.stack.pop() {
                    self.close(open, shape);
                }
            }
            Event::Text(t) => {
                for open in self.stack.iter_mut().rev() {
                    if let OpenKind::Image(_, alt) = &mut open.kind {
                        alt.push_str(t);
                        break;
                    }
                }
            }
            _ if in_image => {}
            Event::Code(_) => {
                let text = &self.src[range.clone()];
                let ticks = text.len() - text.trim_start_matches('`').len();
                let owner = Some((range.start, range.end));
                shape.hide(range.start, range.start + ticks, owner);
                shape.hide(range.end - ticks, range.end, owner);
                shape.style(range.start + ticks, range.end - ticks, Style::Code);
                self.protect(range.start, range.end);
            }
            Event::InlineMath(t) | Event::DisplayMath(t) => {
                shape.formulas.push(Formula {
                    start: range.start,
                    end: range.end,
                    latex: t.trim().to_string(),
                    display: false,
                });
                shape.style(range.start, range.end, Style::Math);
                self.protect(range.start, range.end);
            }
            Event::InlineHtml(t) => self.html_tag(t, range, shape),
            Event::FootnoteReference(_) => shape.style(range.start, range.end, Style::Superscript),
            _ => {}
        }
    }

    fn close(&mut self, open: Open, shape: &mut Shape) {
        let Open { kind, start, end, content } = open;
        let owner = Some((start, end));
        match kind {
            OpenKind::Other => {}
            OpenKind::Image(src, alt) => {
                self.protect(start, end);
                shape.style(start, end, Style::Dim);
                shape.pictures.push(Picture { start, end, alt, src });
            }
            OpenKind::Styled(style) => {
                let Some((s, e)) = content else { return };
                // One tilde around a single word is a subscript, two strike the text out.
                let one_tilde = style == Style::Strike && s - start == 1;
                let style =
                    if one_tilde && !self.src[s..e].contains(char::is_whitespace) { Style::Subscript } else { style };
                shape.hide(start, s, owner);
                shape.hide(e, end, owner);
                shape.style(s, e, style);
            }
            OpenKind::Link(target) => {
                self.protect(start, end);
                if let Some((s, e)) = content {
                    shape.hide(start, s, owner);
                    shape.hide(e, end, owner);
                    shape.style(s, e, Style::Link);
                }
                shape.links.push(Link { start, end, target });
            }
        }
    }

    /// `<u>…</u>` and the like style what is between them; any other tag is shown as written.
    fn html_tag(&mut self, tag: &str, range: std::ops::Range<usize>, shape: &mut Shape) {
        self.protect(range.start, range.end);
        let Some(m) = HTML_TAG.captures(tag) else {
            shape.style(range.start, range.end, Style::Dim);
            return;
        };
        let name = m[2].to_lowercase();
        let style = match name.as_str() {
            "u" | "ins" => Style::Underline,
            "b" | "strong" => Style::Bold,
            "i" | "em" => Style::Italic,
            "s" | "del" => Style::Strike,
            "mark" => Style::Highlight,
            "sup" => Style::Superscript,
            "sub" => Style::Subscript,
            "kbd" | "code" => Style::Code,
            _ => {
                shape.style(range.start, range.end, Style::Dim);
                return;
            }
        };
        if m[1].is_empty() {
            self.html.push((name, range.start, range.end));
        } else if let Some(i) = self.html.iter().rposition(|h| h.0 == name) {
            let (_, start, end) = self.html.remove(i);
            let owner = Some((start, range.end));
            shape.hide(start, end, owner);
            shape.hide(range.start, range.end, owner);
            shape.style(end, range.start, style);
        }
    }

    /// The syntax the parser doesn't know, looked for in what is left as plain text.
    fn finish(mut self, shape: &mut Shape) {
        for (_, start, end) in std::mem::take(&mut self.html) {
            shape.style(start, end, Style::Dim); // never closed
        }
        for (pattern, style, mark) in [
            (&HIGHLIGHT, Style::Highlight, 2),
            (&SUPERSCRIPT, Style::Superscript, 1),
            (&SUBSCRIPT, Style::Subscript, 1),
        ] {
            for m in pattern.find_iter(self.src) {
                let (s, e) = (m.start(), m.end());
                let tilde = |at: Option<usize>| at.and_then(|i| self.src.as_bytes().get(i)) == Some(&b'~');
                if style == Style::Subscript && (tilde(s.checked_sub(1)) || tilde(Some(e))) {
                    continue; // part of ~~strike~~
                }
                // Real syntax may claim part of it already.
                if self.is_protected(s, e) || shape.hidden.iter().any(|h| h.start < e && h.end > s) {
                    continue;
                }
                let owner = Some((s, e));
                shape.hide(s, s + mark, owner);
                shape.hide(e - mark, e, owner);
                shape.style(s + mark, e - mark, style);
            }
        }
        for m in ESCAPE.find_iter(self.src) {
            if !self.is_protected(m.start(), m.end()) {
                shape.hide(m.start(), m.start() + 1, Some((m.start(), m.end())));
            }
        }
        for m in BARE_URL.find_iter(self.src) {
            if !self.is_protected(m.start(), m.end()) {
                let url = m.as_str();
                let target = if url.starts_with("www.") { format!("https://{url}") } else { url.to_string() };
                shape.style(m.start(), m.end(), Style::Link);
                shape.links.push(Link { start: m.start(), end: m.end(), target });
            }
        }
        shape.hidden.sort_by_key(|h| (h.start, h.end));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::blocks::parse;

    /// What is seen of `src`, its first block, with the cursor at `cursor`.
    fn seen(src: &str, cursor: Option<usize>) -> String {
        let block = &parse(src)[0];
        visible(&block.source, &shape(block), cursor.map(|c| (c, c)))
    }

    fn visible(src: &str, shape: &Shape, selection: Option<(usize, usize)>) -> String {
        src.char_indices()
            .filter(|(i, _)| !shape.hidden.iter().any(|h| h.start <= *i && *i < h.end && h.applies(selection)))
            .map(|(_, c)| c)
            .collect()
    }

    fn styled(src: &str, style: Style) -> Vec<String> {
        let block = &parse(src)[0];
        let s = shape(block);
        s.styles.iter().filter(|r| r.style == style).map(|r| block.source[r.start..r.end].to_string()).collect()
    }

    #[test]
    fn syntax_shows_only_where_the_cursor_is() {
        let src = "say **hi** and *there* now";
        assert_eq!(seen(src, None), "say hi and there now");
        assert_eq!(seen(src, Some(0)), "say hi and there now");
        assert_eq!(seen(src, Some(7)), "say **hi** and there now");
        assert_eq!(seen(src, Some(10)), "say **hi** and there now", "right behind it too");
        assert_eq!(seen(src, Some(17)), "say hi and *there* now");
        assert_eq!(styled(src, Style::Bold), vec!["hi"]);
        assert_eq!(styled(src, Style::Italic), vec!["there"]);
    }

    #[test]
    fn nested_and_extended_styles() {
        assert_eq!(seen("***both*** ~~no~~ `co*de` ==mark== H~2~O x^2^", None), "both no co*de mark H2O x2");
        assert_eq!(styled("**a *b* c**", Style::Bold), vec!["a *b* c"]);
        assert_eq!(styled("H~2~O", Style::Subscript), vec!["2"]);
        assert_eq!(styled("a <u>b</u> c", Style::Underline), vec!["b"]);
        assert_eq!(seen("a <u>b</u> c", None), "a b c");
        assert_eq!(seen(r"2 \* 3 `\*`", None), r"2 * 3 \*");
    }

    #[test]
    fn links_hide_their_target() {
        let src = "a [link](http://x.y) b";
        assert_eq!(seen(src, None), "a link b");
        assert_eq!(seen(src, Some(4)), src);
        let s = shape(&parse("[t](a%20b.md) [[Wiki|shown]] <http://q.r> www.z.com.")[0]);
        let targets: Vec<_> = s.links.iter().map(|l| l.target.as_str()).collect();
        assert_eq!(targets, vec!["a%20b.md", "wiki:Wiki", "http://q.r", "https://www.z.com"]);
        assert_eq!(seen("see [[Other note]]", None), "see Other note");
        assert_eq!(seen("see [[Other|shown]]", None), "see shown");
    }

    #[test]
    fn headings_never_show_their_marks() {
        for cursor in [None, Some(5)] {
            assert_eq!(seen("## Title", cursor), "Title");
        }
        assert_eq!(styled("## Title", Style::Heading(2)), vec!["Title"]);
        assert_eq!(seen("#", Some(1)), "#", "not a heading until there is a space");
        assert_eq!(seen("Title\n===", None), "Title");
        assert_eq!(seen("Title\n===", Some(2)), "Title\n===");
        assert_eq!(seen("# Title #", None), "Title");
    }

    #[test]
    fn list_lines_know_their_marker_and_depth() {
        let block = &parse("- one\n- [x] two\n  - nested\n  more\n\n3. num")[0];
        let s = shape(block);
        assert_eq!(visible(&block.source, &s, None), "one\ntwo\nnested\nmore");
        let lines: Vec<_> = s.lines.iter().map(|l| (l.depth, l.mark.map(|m| m.marker))).collect();
        assert_eq!(
            lines,
            vec![(1, Some(Marker::Bullet)), (1, Some(Marker::Task(true))), (2, Some(Marker::Bullet)), (2, None),]
        );
        assert_eq!(s.lines[1].mark.unwrap().task, Some(8));
        assert_eq!(&block.source[s.lines[1].content..s.lines[1].end], "two");
        assert_eq!(styled("- [x] two", Style::Done), vec!["two"]);
        let numbered = shape(&parse("3. a\n3. b")[0]);
        let marks: Vec<_> = numbered.lines.iter().map(|l| l.mark.unwrap().marker).collect();
        assert_eq!(marks, vec![Marker::Number(3), Marker::Number(4)]);
        assert_eq!(seen("-", Some(1)), "-", "not a list until there is a space");
    }

    #[test]
    fn an_empty_item_is_one_already() {
        for src in ["- a\n  - ", "- a\n- [ ] ", "1. a\n2. ", "> - a\n> - "] {
            let s = shape(&parse(src)[0]);
            let last = s.lines.last().unwrap();
            assert!(last.mark.is_some(), "{src:?}");
            assert_eq!((last.content, last.end), (src.len(), src.len()), "{src:?}");
            assert!(s.styles.iter().all(|r| !matches!(r.style, Style::Heading(_))), "{src:?}");
        }
    }

    #[test]
    fn loose_lists_have_gaps_and_empty_items_text() {
        let s = shape(&parse("- a\n\n- b\n- ")[0]);
        assert_eq!(
            s.lines.iter().map(|l| l.role).collect::<Vec<_>>(),
            vec![Role::Text, Role::Gap, Role::Text, Role::Text]
        );
        assert_eq!(s.lines[3].content, s.lines[3].end);
    }

    #[test]
    fn quotes_and_alerts() {
        assert_eq!(seen("> a\n> > b\n> c", None), "a\nb\nc");
        let s = shape(&parse("> a\n> > b")[0]);
        assert_eq!(s.lines.iter().map(|l| l.quotes).collect::<Vec<_>>(), vec![1, 2]);
        let block = &parse("> [!WARNING]\n> careful")[0];
        let s = shape(block);
        assert_eq!(s.lines[0].role, Role::AlertTitle("Warning"));
        assert_eq!(visible(&block.source, &s, None), "\ncareful");
        assert_eq!(visible(&block.source, &s, Some((8, 8))), "[!WARNING]\ncareful");
        assert_eq!(seen("> - in quote", None), "in quote");
        assert_eq!(seen("- item\n  > quoted", None), "item\nquoted");
    }

    #[test]
    fn code_blocks_hide_their_fences() {
        let s = shape(&parse("```rust\nlet a = *b;\n\n# no\n```")[0]);
        assert_eq!(s.language.as_deref(), Some("rust"));
        use Role::*;
        assert_eq!(s.lines.iter().map(|l| l.role).collect::<Vec<_>>(), vec![Fence, Code, Code, Code, Fence]);
        assert!(s.styles.is_empty() && s.hidden.is_empty(), "code is shown as it is");
        let open = shape(&parse("```\ncode")[0]);
        assert_eq!(open.lines.iter().map(|l| l.role).collect::<Vec<_>>(), vec![Fence, Code]);
        let empty = shape(&parse("```\n```")[0]);
        assert_eq!(empty.lines.iter().map(|l| l.role).collect::<Vec<_>>(), vec![Raw, Raw]);
        let nested = &parse("- a\n  ```\n  x\n  ```")[0];
        let s = shape(nested);
        assert_eq!(s.lines.iter().map(|l| l.role).collect::<Vec<_>>(), vec![Text, Fence, Code, Fence]);
        assert_eq!(&nested.source[s.lines[2].content..s.lines[2].end], "x");
    }

    #[test]
    fn pictures_and_formulas() {
        let s = shape(&parse("a ![al*t*](b%20c.png) and $x^2$")[0]);
        assert_eq!(s.pictures, vec![Picture { start: 2, end: 21, alt: "alt".into(), src: "b%20c.png".into() }]);
        assert_eq!(s.formulas.len(), 1);
        assert_eq!((s.formulas[0].latex.as_str(), s.formulas[0].display), ("x^2", false));
        let m = shape(&parse("$$\na+b\n$$")[0]);
        assert_eq!(m.lines.iter().map(|l| l.role).collect::<Vec<_>>(), vec![Role::Fence, Role::Math, Role::Fence]);
        assert_eq!(m.formulas[0].latex, "a+b");
    }

    #[test]
    fn hidden_parts_are_never_inside_a_character() {
        for src in [
            "**ü** *🐦* [é](ö.md) ==ß== \\*",
            "- [ ] täsk\n  wéiter",
            "> ü\n> > 🐦",
            "# Ünï #",
            "| ä |\n|---|\n| ö |",
            "<u>ü</u> $ü$ `é`",
            "1. a\n\n   b\n\n\tc\n",
            "- - a\n- * b\n  + c",
            "Ü\n---",
            "    indented ü\n    x",
        ] {
            for block in parse(src) {
                let s = shape(&block);
                for h in &s.hidden {
                    assert!(block.source.get(h.start..h.end).is_some(), "{src:?} {h:?}");
                }
                for r in &s.styles {
                    assert!(block.source.get(r.start..r.end).is_some(), "{src:?} {r:?}");
                }
                assert_eq!(s.lines.len(), block.source.split('\n').count(), "{src:?}");
                for l in &s.lines {
                    assert!(l.start <= l.content && l.content <= l.end, "{src:?} {l:?}");
                }
            }
        }
    }
}
