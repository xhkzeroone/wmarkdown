//! Markdown -> a small tree of blocks and inline spans, made for drawing with egui.
//!
//! Parsed by pulldown-cmark with the GitHub extensions (tables, task lists, strikethrough,
//! footnotes, alerts, math, front matter). Raw HTML keeps what can be shown without a browser:
//! text, links, images, line breaks, bold/italic/code/strike/sup/sub and `align="center"`.

use std::collections::HashMap;

use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub sup: bool,
    pub sub: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Span {
    Text {
        text: String,
        style: Style,
        link: Option<String>,
    },
    /// Hard line break.
    Break,
    Image {
        url: String,
        alt: String,
        title: String,
        link: Option<String>,
        /// `width="…"` of an HTML `<img>`, in pixels.
        width: Option<f32>,
    },
    /// `[^label]`, shown as its number.
    FootRef { label: String, num: usize },
}

pub type Inline = Vec<Span>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alert {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

#[derive(Debug)]
pub struct Block {
    pub kind: Kind,
    /// 0-based source line where the block starts.
    pub line: usize,
}

#[derive(Debug)]
pub enum Kind {
    Heading {
        level: u8,
        text: Inline,
        /// Index in [`Parsed::headings`].
        index: usize,
    },
    Para(Inline),
    Code {
        lang: String,
        text: String,
    },
    Math(String),
    Quote {
        alert: Option<Alert>,
        blocks: Vec<Block>,
    },
    List {
        start: Option<u64>,
        items: Vec<Item>,
    },
    Table {
        align: Vec<Align>,
        head: Vec<Inline>,
        rows: Vec<Vec<Inline>>,
    },
    Rule,
    /// What could be kept of an HTML block.
    Html {
        inline: Inline,
        center: bool,
    },
}

#[derive(Debug)]
pub struct Item {
    /// Task list item: checked, and the byte range of its `[ ]` / `[x]` in the source.
    pub task: Option<(bool, std::ops::Range<usize>)>,
    pub blocks: Vec<Block>,
}

#[derive(Debug)]
pub struct Footnote {
    pub label: String,
    pub num: usize,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone)]
pub struct Heading {
    pub level: u8,
    pub text: String,
    /// GitHub-style anchor (`#my-heading`).
    pub anchor: String,
    pub line: usize,
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub blocks: Vec<Block>,
    pub headings: Vec<Heading>,
    /// In the order of their numbers.
    pub footnotes: Vec<Footnote>,
    /// Hash of the source of each top-level block: its preview height is kept by it, so an
    /// edit lays out again only the blocks it changed.
    pub hashes: Vec<u64>,
}

impl Parsed {
    pub fn heading_by_anchor(&self, anchor: &str) -> Option<usize> {
        let a = anchor.to_lowercase();
        self.headings.iter().position(|h| h.anchor == a)
    }
}

pub fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
        | Options::ENABLE_MATH
        | Options::ENABLE_HEADING_ATTRIBUTES
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Options::ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS
}

/// Plain text of inline spans (for the outline, anchors, search).
pub fn plain(inl: &Inline) -> String {
    let mut s = String::new();
    for sp in inl {
        match sp {
            Span::Text { text, .. } => s.push_str(text),
            Span::Break => s.push(' '),
            Span::Image { alt, .. } => s.push_str(alt),
            Span::FootRef { num, .. } => s.push_str(&num.to_string()),
        }
    }
    s
}

/// GitHub's heading anchors: lower case, punctuation dropped, spaces become `-`.
pub fn slug(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                Some(c)
            } else if c == ' ' {
                Some('-')
            } else {
                None
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------

enum Container {
    Root,
    Quote(Option<Alert>, usize),
    List(Option<u64>, Vec<Item>, usize),
    Item(Option<(bool, std::ops::Range<usize>)>),
    Footnote(String),
}

struct Frame {
    c: Container,
    blocks: Vec<Block>,
}

enum Target {
    Para,
    Heading(u8, Option<String>),
    Cell,
    /// Text straight in a list item (tight list).
    Implicit,
    Html,
}

struct InlineCtx {
    spans: Inline,
    line: usize,
    target: Target,
}

struct Table {
    align: Vec<Align>,
    head: Vec<Inline>,
    rows: Vec<Vec<Inline>>,
    row: Vec<Inline>,
    line: usize,
}

#[derive(Default)]
struct Counts {
    bold: u32,
    italic: u32,
    strike: u32,
    code: u32,
    sup: u32,
    sub: u32,
}

impl Counts {
    fn style(&self) -> Style {
        Style {
            bold: self.bold > 0,
            italic: self.italic > 0,
            strike: self.strike > 0,
            code: self.code > 0,
            sup: self.sup > 0,
            sub: self.sub > 0,
        }
    }
}

struct Builder {
    line_starts: Vec<usize>,
    frames: Vec<Frame>,
    inl: Option<InlineCtx>,
    counts: Counts,
    links: Vec<String>,
    /// (url, title, alt, link) of the image being read.
    image: Option<(String, String, String, Option<String>)>,
    code: Option<(String, String, usize)>,
    html: Option<(String, usize)>,
    table: Option<Table>,
    foot_nums: HashMap<String, usize>,
    footnotes: Vec<(String, Vec<Block>)>,
    headings: Vec<Heading>,
    slugs: HashMap<String, usize>,
}

impl Builder {
    fn line(&self, off: usize) -> usize {
        self.line_starts
            .partition_point(|&s| s <= off)
            .saturating_sub(1)
    }

    fn push_block(&mut self, b: Block) {
        if let Some(f) = self.frames.last_mut() {
            f.blocks.push(b);
        }
    }

    fn begin_inline(&mut self, target: Target, off: usize) {
        self.flush_implicit();
        let line = self.line(off);
        self.inl = Some(InlineCtx {
            spans: vec![],
            line,
            target,
        });
    }

    /// Close an implicit paragraph (text of a tight list item) before a block starts.
    fn flush_implicit(&mut self) {
        if matches!(self.inl.as_ref().map(|i| &i.target), Some(Target::Implicit)) {
            let i = self.inl.take().unwrap();
            if !i.spans.is_empty() {
                self.push_block(Block {
                    kind: Kind::Para(i.spans),
                    line: i.line,
                });
            }
        }
    }

    fn ensure_inline(&mut self, off: usize) {
        if self.inl.is_none() {
            self.begin_inline(Target::Implicit, off);
        }
    }

    fn push_text(&mut self, t: &str, off: usize) {
        if t.is_empty() {
            return;
        }
        if let Some((_, _, alt, _)) = &mut self.image {
            alt.push_str(t);
            return;
        }
        self.ensure_inline(off);
        let style = self.counts.style();
        let link = self.links.last().cloned();
        let spans = &mut self.inl.as_mut().unwrap().spans;
        if let Some(Span::Text {
            text,
            style: s,
            link: l,
        }) = spans.last_mut()
        {
            if *s == style && *l == link {
                text.push_str(t);
                return;
            }
        }
        spans.push(Span::Text {
            text: t.to_string(),
            style,
            link,
        });
    }

    fn push_span(&mut self, s: Span, off: usize) {
        self.ensure_inline(off);
        self.inl.as_mut().unwrap().spans.push(s);
    }

    fn heading(&mut self, level: u8, id: Option<String>, spans: Inline, line: usize) {
        let text = plain(&spans).trim().to_string();
        let base = id.unwrap_or_else(|| slug(&text));
        let n = self.slugs.entry(base.clone()).or_insert(0);
        let anchor = if *n == 0 {
            base.clone()
        } else {
            format!("{base}-{n}")
        };
        *n += 1;
        let index = self.headings.len();
        self.headings.push(Heading {
            level,
            text,
            anchor,
            line,
        });
        self.push_block(Block {
            kind: Kind::Heading {
                level,
                text: spans,
                index,
            },
            line,
        });
    }

    fn end_inline(&mut self) {
        let Some(i) = self.inl.take() else { return };
        match i.target {
            Target::Para | Target::Implicit => {
                if !i.spans.is_empty() {
                    self.push_block(Block {
                        kind: Kind::Para(i.spans),
                        line: i.line,
                    })
                }
            }
            Target::Heading(level, id) => self.heading(level, id, i.spans, i.line),
            Target::Cell => {
                if let Some(t) = &mut self.table {
                    t.row.push(i.spans);
                }
            }
            Target::Html => {}
        }
    }

    fn html_tokens(&mut self, s: &str, off: usize, block: bool) {
        for tok in html::tokens(s) {
            match tok {
                html::Tok::Text(t) => {
                    let t = if block { collapse_ws(&t) } else { t };
                    let t = html::unescape(&t);
                    self.push_text(&t, off);
                }
                html::Tok::Open(name, attrs, self_closing) => match name.as_str() {
                    "br" => self.push_span(Span::Break, off),
                    "img" => {
                        let get = |k: &str| {
                            attrs
                                .iter()
                                .find(|(a, _)| a == k)
                                .map(|(_, v)| html::unescape(v))
                                .unwrap_or_default()
                        };
                        let link = self.links.last().cloned();
                        let url = get("src");
                        if !url.is_empty() {
                            self.push_span(
                                Span::Image {
                                    url,
                                    alt: get("alt"),
                                    title: get("title"),
                                    link,
                                    width: get("width").trim_end_matches("px").parse().ok(),
                                },
                                off,
                            );
                        }
                    }
                    "a" if !self_closing => {
                        let href = attrs
                            .iter()
                            .find(|(a, _)| a == "href")
                            .map(|(_, v)| html::unescape(v))
                            .unwrap_or_default();
                        self.links.push(href);
                    }
                    "b" | "strong" => self.counts.bold += 1,
                    "i" | "em" => self.counts.italic += 1,
                    "s" | "del" | "strike" => self.counts.strike += 1,
                    "code" | "kbd" | "tt" => self.counts.code += 1,
                    "sup" => self.counts.sup += 1,
                    "sub" => self.counts.sub += 1,
                    "p" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
                        if block =>
                    {
                        let has = self
                            .inl
                            .as_ref()
                            .is_some_and(|i| !plain(&i.spans).trim().is_empty());
                        if has {
                            self.push_span(Span::Break, off);
                        }
                    }
                    _ => {}
                },
                html::Tok::Close(name) => {
                    let dec = |c: &mut u32| *c = c.saturating_sub(1);
                    match name.as_str() {
                        "a" => {
                            self.links.pop();
                        }
                        "b" | "strong" => dec(&mut self.counts.bold),
                        "i" | "em" => dec(&mut self.counts.italic),
                        "s" | "del" | "strike" => dec(&mut self.counts.strike),
                        "code" | "kbd" | "tt" => dec(&mut self.counts.code),
                        "sup" => dec(&mut self.counts.sup),
                        "sub" => dec(&mut self.counts.sub),
                        _ => {}
                    }
                }
            }
        }
    }

    fn event(&mut self, ev: Event<'_>, range: std::ops::Range<usize>) {
        let off = range.start;
        // inside a code block / math / raw HTML block: only its text
        if let Some((_, text, _)) = &mut self.code {
            match ev {
                Event::Text(t) => text.push_str(&t),
                Event::End(TagEnd::CodeBlock) | Event::End(TagEnd::MetadataBlock(_)) => {
                    let (lang, mut text, line) = self.code.take().unwrap();
                    if text.ends_with('\n') {
                        text.pop();
                    }
                    self.push_block(Block {
                        kind: Kind::Code { lang, text },
                        line,
                    });
                }
                _ => {}
            }
            return;
        }
        if let Some((s, _)) = &mut self.html {
            match ev {
                Event::Html(t) | Event::Text(t) => s.push_str(&t),
                Event::End(TagEnd::HtmlBlock) => {
                    let (s, line) = self.html.take().unwrap();
                    let center = s.contains("align=\"center\"") || s.contains("align=center");
                    self.inl = Some(InlineCtx {
                        spans: vec![],
                        line,
                        target: Target::Html,
                    });
                    let saved = std::mem::take(&mut self.counts);
                    let links = self.links.len();
                    self.html_tokens(&s, off, true);
                    self.counts = saved;
                    self.links.truncate(links);
                    let mut spans = self.inl.take().map(|i| i.spans).unwrap_or_default();
                    trim_spans(&mut spans);
                    if !spans.is_empty() {
                        self.push_block(Block {
                            kind: Kind::Html {
                                inline: spans,
                                center,
                            },
                            line,
                        });
                    }
                }
                _ => {}
            }
            return;
        }
        match ev {
            Event::Start(tag) => self.start(tag, range),
            Event::End(tag) => self.end(tag),
            Event::Text(t) => self.push_text(&t, off),
            Event::Code(t) => {
                self.counts.code += 1;
                self.push_text(&t, off);
                self.counts.code -= 1;
            }
            Event::InlineMath(t) => {
                self.counts.code += 1;
                self.push_text(&t, off);
                self.counts.code -= 1;
            }
            Event::DisplayMath(t) => {
                // a formula on its own: shown as a block
                let alone = self.inl.as_ref().is_none_or(|i| i.spans.is_empty());
                if alone {
                    let line = self.line(off);
                    self.flush_implicit();
                    let pending = self.inl.take();
                    self.push_block(Block {
                        kind: Kind::Math(t.trim().to_string()),
                        line,
                    });
                    self.inl = pending;
                } else {
                    self.counts.code += 1;
                    self.push_text(&t, off);
                    self.counts.code -= 1;
                }
            }
            Event::Html(t) | Event::InlineHtml(t) => {
                if self.image.is_none() {
                    self.html_tokens(&t, off, false);
                }
            }
            Event::FootnoteReference(label) => {
                let next = self.foot_nums.len() + 1;
                let num = *self.foot_nums.entry(label.to_string()).or_insert(next);
                self.push_span(
                    Span::FootRef {
                        label: label.to_string(),
                        num,
                    },
                    off,
                );
            }
            Event::SoftBreak => self.push_text(" ", off),
            Event::HardBreak => self.push_span(Span::Break, off),
            Event::Rule => {
                self.flush_implicit();
                let line = self.line(off);
                self.push_block(Block {
                    kind: Kind::Rule,
                    line,
                });
            }
            Event::TaskListMarker(checked) => {
                if let Some(Frame {
                    c: Container::Item(task),
                    ..
                }) = self.frames.last_mut()
                {
                    *task = Some((checked, range));
                }
            }
        }
    }

    fn start(&mut self, tag: Tag<'_>, range: std::ops::Range<usize>) {
        let off = range.start;
        match tag {
            Tag::Paragraph => self.begin_inline(Target::Para, off),
            Tag::Heading { level, id, .. } => {
                let l = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                };
                self.begin_inline(Target::Heading(l, id.map(|s| s.to_string())), off)
            }
            Tag::BlockQuote(kind) => {
                self.flush_implicit();
                let alert = kind.map(|k| match k {
                    BlockQuoteKind::Note => Alert::Note,
                    BlockQuoteKind::Tip => Alert::Tip,
                    BlockQuoteKind::Important => Alert::Important,
                    BlockQuoteKind::Warning => Alert::Warning,
                    BlockQuoteKind::Caution => Alert::Caution,
                });
                let line = self.line(off);
                self.frames.push(Frame {
                    c: Container::Quote(alert, line),
                    blocks: vec![],
                });
            }
            Tag::CodeBlock(kind) => {
                self.flush_implicit();
                let lang = match kind {
                    CodeBlockKind::Fenced(l) => {
                        l.split([',', ' ', '{']).next().unwrap_or("").to_string()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                let line = self.line(off);
                self.code = Some((lang, String::new(), line));
            }
            Tag::MetadataBlock(_) => {
                let line = self.line(off);
                self.code = Some(("yaml".into(), String::new(), line));
            }
            Tag::HtmlBlock => {
                self.flush_implicit();
                let line = self.line(off);
                self.html = Some((String::new(), line));
            }
            Tag::List(start) => {
                self.flush_implicit();
                let line = self.line(off);
                self.frames.push(Frame {
                    c: Container::List(start, vec![], line),
                    blocks: vec![],
                });
            }
            Tag::Item => {
                self.flush_implicit();
                self.frames.push(Frame {
                    c: Container::Item(None),
                    blocks: vec![],
                });
            }
            Tag::FootnoteDefinition(label) => {
                self.flush_implicit();
                self.frames.push(Frame {
                    c: Container::Footnote(label.to_string()),
                    blocks: vec![],
                });
            }
            Tag::Table(al) => {
                self.flush_implicit();
                let line = self.line(off);
                self.table = Some(Table {
                    align: al
                        .iter()
                        .map(|a| match a {
                            Alignment::None => Align::None,
                            Alignment::Left => Align::Left,
                            Alignment::Center => Align::Center,
                            Alignment::Right => Align::Right,
                        })
                        .collect(),
                    head: vec![],
                    rows: vec![],
                    row: vec![],
                    line,
                });
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(t) = &mut self.table {
                    t.row.clear();
                }
            }
            Tag::TableCell => self.begin_inline(Target::Cell, off),
            Tag::Emphasis => self.counts.italic += 1,
            Tag::Strong => self.counts.bold += 1,
            Tag::Strikethrough => self.counts.strike += 1,
            Tag::Superscript => self.counts.sup += 1,
            Tag::Subscript => self.counts.sub += 1,
            Tag::Link { dest_url, .. } => self.links.push(dest_url.to_string()),
            Tag::Image {
                dest_url, title, ..
            } => {
                let link = self.links.last().cloned();
                self.image = Some((dest_url.to_string(), title.to_string(), String::new(), link));
            }
            Tag::DefinitionList | Tag::DefinitionListTitle | Tag::DefinitionListDefinition => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::TableCell => self.end_inline(),
            TagEnd::BlockQuote(_) => {
                self.flush_implicit();
                if let Some(Frame {
                    c: Container::Quote(alert, line),
                    blocks,
                }) = self.frames.pop()
                {
                    self.push_block(Block {
                        kind: Kind::Quote { alert, blocks },
                        line,
                    });
                }
            }
            TagEnd::List(_) => {
                self.flush_implicit();
                if let Some(Frame {
                    c: Container::List(start, items, line),
                    ..
                }) = self.frames.pop()
                {
                    self.push_block(Block {
                        kind: Kind::List { start, items },
                        line,
                    });
                }
            }
            TagEnd::Item => {
                self.flush_implicit();
                if let Some(Frame {
                    c: Container::Item(task),
                    blocks,
                }) = self.frames.pop()
                {
                    if let Some(Frame {
                        c: Container::List(_, items, _),
                        ..
                    }) = self.frames.last_mut()
                    {
                        items.push(Item { task, blocks });
                    }
                }
            }
            TagEnd::FootnoteDefinition => {
                self.flush_implicit();
                if let Some(Frame {
                    c: Container::Footnote(label),
                    blocks,
                }) = self.frames.pop()
                {
                    self.footnotes.push((label, blocks));
                }
            }
            TagEnd::TableHead => {
                if let Some(t) = &mut self.table {
                    t.head = std::mem::take(&mut t.row);
                }
            }
            TagEnd::TableRow => {
                if let Some(t) = &mut self.table {
                    let r = std::mem::take(&mut t.row);
                    t.rows.push(r);
                }
            }
            TagEnd::Table => {
                if let Some(t) = self.table.take() {
                    self.push_block(Block {
                        kind: Kind::Table {
                            align: t.align,
                            head: t.head,
                            rows: t.rows,
                        },
                        line: t.line,
                    });
                }
            }
            TagEnd::Emphasis => self.counts.italic = self.counts.italic.saturating_sub(1),
            TagEnd::Strong => self.counts.bold = self.counts.bold.saturating_sub(1),
            TagEnd::Strikethrough => self.counts.strike = self.counts.strike.saturating_sub(1),
            TagEnd::Superscript => self.counts.sup = self.counts.sup.saturating_sub(1),
            TagEnd::Subscript => self.counts.sub = self.counts.sub.saturating_sub(1),
            TagEnd::Link => {
                self.links.pop();
            }
            TagEnd::Image => {
                if let Some((url, title, alt, link)) = self.image.take() {
                    self.push_span(
                        Span::Image {
                            url,
                            alt,
                            title,
                            link,
                            width: None,
                        },
                        0,
                    );
                }
            }
            _ => {}
        }
    }
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut ws = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !ws {
                out.push(' ');
            }
            ws = true;
        } else {
            out.push(c);
            ws = false;
        }
    }
    out
}

/// Drop leading / trailing blanks and breaks of an HTML block.
fn trim_spans(spans: &mut Inline) {
    let blank = |s: &Span| match s {
        Span::Break => true,
        Span::Text { text, .. } => text.trim().is_empty(),
        _ => false,
    };
    while spans.first().is_some_and(blank) {
        spans.remove(0);
    }
    while spans.last().is_some_and(blank) {
        spans.pop();
    }
    if let Some(Span::Text { text, .. }) = spans.first_mut() {
        *text = text.trim_start().to_string();
    }
    if let Some(Span::Text { text, .. }) = spans.last_mut() {
        *text = text.trim_end().to_string();
    }
}

pub fn parse(text: &str) -> Parsed {
    let mut line_starts = vec![0];
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            line_starts.push(i + 1);
        }
    }
    let mut b = Builder {
        line_starts,
        frames: vec![Frame {
            c: Container::Root,
            blocks: vec![],
        }],
        inl: None,
        counts: Counts::default(),
        links: vec![],
        image: None,
        code: None,
        html: None,
        table: None,
        foot_nums: HashMap::new(),
        footnotes: vec![],
        headings: vec![],
        slugs: HashMap::new(),
    };
    for (ev, range) in Parser::new_ext(text, options()).into_offset_iter() {
        b.event(ev, range);
    }
    b.flush_implicit();
    b.end_inline();
    // unbalanced input should not happen, but keep whatever is left
    while b.frames.len() > 1 {
        let f = b.frames.pop().unwrap();
        b.frames[0].blocks.extend(f.blocks);
    }
    let mut blocks = b.frames.pop().map(|f| f.blocks).unwrap_or_default();
    if let Some((lang, text, line)) = b.code.take() {
        blocks.push(Block {
            kind: Kind::Code { lang, text },
            line,
        });
    }
    // footnotes: numbered in the order they are first referenced; unreferenced ones last
    let mut nums = b.foot_nums;
    let mut footnotes: Vec<Footnote> = b
        .footnotes
        .into_iter()
        .map(|(label, blocks)| {
            let next = nums.len() + 1;
            let num = *nums.entry(label.clone()).or_insert(next);
            Footnote { label, num, blocks }
        })
        .collect();
    footnotes.sort_by_key(|f| f.num);
    // what each top-level block was made from: its lines up to the next block
    let ls = &b.line_starts;
    let at = |l: usize| ls.get(l).copied().unwrap_or(text.len()).min(text.len());
    let hashes = (0..blocks.len())
        .map(|i| {
            let a = at(blocks[i].line);
            let e = blocks.get(i + 1).map_or(text.len(), |n| at(n.line)).max(a);
            let mut h = std::collections::hash_map::DefaultHasher::new();
            std::hash::Hash::hash(&text.as_bytes()[a..e], &mut h);
            std::hash::Hasher::finish(&h)
        })
        .collect();
    Parsed {
        blocks,
        headings: b.headings,
        footnotes,
        hashes,
    }
}

/// A very small HTML tokenizer: enough for the HTML found in README files.
pub mod html {
    pub enum Tok {
        Text(String),
        /// name (lower case), attributes, self-closing
        Open(String, Vec<(String, String)>, bool),
        Close(String),
    }

    pub fn tokens(s: &str) -> Vec<Tok> {
        let mut out = vec![];
        let mut rest = s;
        while !rest.is_empty() {
            if let Some(r) = rest.strip_prefix("<!--") {
                rest = r.find("-->").map_or("", |i| &r[i + 3..]);
                continue;
            }
            if rest.starts_with('<') {
                if let Some(end) = rest.find('>') {
                    let inner = &rest[1..end];
                    rest = &rest[end + 1..];
                    if let Some(name) = inner.strip_prefix('/') {
                        out.push(Tok::Close(name.trim().to_ascii_lowercase()));
                    } else if !inner.starts_with('!') && !inner.starts_with('?') {
                        let self_closing = inner.ends_with('/');
                        let inner = inner.trim_end_matches('/');
                        let name_end = inner
                            .find(|c: char| c.is_whitespace())
                            .unwrap_or(inner.len());
                        let name = inner[..name_end].to_ascii_lowercase();
                        out.push(Tok::Open(name, attrs(&inner[name_end..]), self_closing));
                    }
                    continue;
                }
            }
            let next = rest[1..].find('<').map_or(rest.len(), |i| i + 1);
            out.push(Tok::Text(rest[..next].to_string()));
            rest = &rest[next..];
        }
        out
    }

    fn attrs(s: &str) -> Vec<(String, String)> {
        let mut out = vec![];
        let mut rest = s.trim_start();
        while !rest.is_empty() {
            let key_end = rest
                .find(|c: char| c == '=' || c.is_whitespace())
                .unwrap_or(rest.len());
            let key = rest[..key_end].to_ascii_lowercase();
            rest = rest[key_end..].trim_start();
            let mut val = String::new();
            if let Some(r) = rest.strip_prefix('=') {
                let r = r.trim_start();
                if let Some(q) = r.chars().next().filter(|c| *c == '"' || *c == '\'') {
                    let body = &r[1..];
                    let end = body.find(q).unwrap_or(body.len());
                    val = body[..end].to_string();
                    rest = body.get(end + 1..).unwrap_or("");
                } else {
                    let end = r.find(char::is_whitespace).unwrap_or(r.len());
                    val = r[..end].to_string();
                    rest = &r[end..];
                }
            }
            if !key.is_empty() {
                out.push((key, val));
            } else if !rest.is_empty() {
                // skip a stray character
                let mut c = rest.chars();
                c.next();
                rest = c.as_str();
            }
            rest = rest.trim_start();
        }
        out
    }

    pub fn unescape(s: &str) -> String {
        if !s.contains('&') {
            return s.to_string();
        }
        let mut out = String::with_capacity(s.len());
        let mut rest = s;
        while let Some(i) = rest.find('&') {
            out.push_str(&rest[..i]);
            rest = &rest[i..];
            let end = rest.find(';').filter(|&e| e <= 10);
            let Some(end) = end else {
                out.push('&');
                rest = &rest[1..];
                continue;
            };
            let ent = &rest[1..end];
            let ch = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                "copy" => Some('©'),
                "reg" => Some('®'),
                "mdash" => Some('—'),
                "ndash" => Some('–'),
                "hellip" => Some('…'),
                _ => ent
                    .strip_prefix("#x")
                    .or_else(|| ent.strip_prefix("#X"))
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
                    .and_then(char::from_u32),
            };
            match ch {
                Some(c) => {
                    out.push(c);
                    rest = &rest[end + 1..];
                }
                None => {
                    out.push('&');
                    rest = &rest[1..];
                }
            }
        }
        out.push_str(rest);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_and_lines() {
        let p = parse(
            "# Tiêu đề\n\nĐoạn **đậm** và [link](a.md).\n\n- [x] xong\n- chưa\n  - lồng\n\n| a | b |\n|---|:-:|\n| 1 | 2 |\n\n```rust\nfn main() {}\n```\n\nCó chú thích[^1].\n\n[^1]: Đây.\n",
        );
        assert_eq!(p.headings.len(), 1);
        assert_eq!(p.headings[0].anchor, "tiêu-đề");
        let lines: Vec<usize> = p.blocks.iter().map(|b| b.line).collect();
        assert_eq!(lines, vec![0, 2, 4, 8, 12, 16]);
        match &p.blocks[2].kind {
            Kind::List { items, .. } => {
                assert_eq!(items.len(), 2);
                assert!(matches!(items[0].task, Some((true, _))));
                assert!(matches!(
                    items[1].blocks.last().unwrap().kind,
                    Kind::List { .. }
                ));
            }
            k => panic!("{k:?}"),
        }
        assert!(matches!(&p.blocks[3].kind, Kind::Table { rows, .. } if rows.len() == 1));
        assert!(matches!(&p.blocks[4].kind, Kind::Code { lang, .. } if lang == "rust"));
        assert_eq!(p.footnotes.len(), 1);
        assert_eq!(p.footnotes[0].num, 1);
    }

    #[test]
    fn html_block() {
        let p = parse(
            "<p align=\"center\">\n  <img src=\"logo.png\" alt=\"Logo\" width=\"100\">\n  <br>\n  <b>Hello</b> &amp; bye\n</p>\n",
        );
        match &p.blocks[0].kind {
            Kind::Html { inline, center } => {
                assert!(*center);
                assert!(matches!(&inline[0], Span::Image { url, .. } if url == "logo.png"));
                assert!(plain(inline).contains("Hello & bye"));
            }
            k => panic!("{k:?}"),
        }
    }

    #[test]
    fn duplicate_anchors() {
        let p = parse("## A b\n\n## A b\n");
        assert_eq!(p.headings[1].anchor, "a-b-1");
    }
}
