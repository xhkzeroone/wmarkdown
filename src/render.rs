//! Drawing the parsed Markdown with egui: GitHub-like typography, selectable text, links,
//! images, tables, code with syntax colours, footnotes, search hits.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::text::{CCursor, LayoutJob, LayoutSection, TextFormat};
use egui::text_selection::LabelSelectionState;
use egui::{
    Align, Color32, CornerRadius, FontFamily, FontId, Galley, Id, Pos2, Rect, Response, Sense,
    Stroke, Ui, Vec2, Visuals, pos2, vec2,
};
use w11ui::icons::{self, Icon};

use crate::md::{self, Alert, Block, Inline, Kind, Parsed, Span};

/// Link to a footnote (`FOOT` + label) and back to where it is referenced (`BACK` + label).
pub const FOOT: &str = "\u{1}fn:";
pub const BACK: &str = "\u{1}back:";

pub struct Theme {
    pub dark: bool,
    pub text: Color32,
    pub strong: Color32,
    pub weak: Color32,
    pub link: Color32,
    pub code_bg: Color32,
    pub border: Color32,
    pub head_bg: Color32,
    pub stripe: Color32,
    pub hit: Color32,
    pub hit_current: Color32,
    /// Body text size in points (zoom included).
    pub size: f32,
    pub scale: f32,
}

impl Theme {
    pub fn new(v: &Visuals, size: f32, scale: f32) -> Self {
        let dark = v.dark_mode;
        Theme {
            dark,
            // body text a little brighter than egui's default label grey
            text: v.text_color().lerp_to_gamma(v.strong_text_color(), 0.55),
            strong: v.strong_text_color(),
            weak: v.weak_text_color(),
            link: v.hyperlink_color,
            code_bg: if dark {
                Color32::from_rgb(0x2B, 0x2D, 0x31)
            } else {
                Color32::from_rgb(0xF3, 0xF4, 0xF6)
            },
            border: if dark {
                Color32::from_rgb(0x45, 0x48, 0x4D)
            } else {
                Color32::from_rgb(0xD5, 0xD9, 0xDE)
            },
            head_bg: if dark {
                Color32::from_rgb(0x2E, 0x30, 0x35)
            } else {
                Color32::from_rgb(0xF0, 0xF2, 0xF5)
            },
            stripe: if dark {
                Color32::from_white_alpha(6)
            } else {
                Color32::from_black_alpha(6)
            },
            hit: Color32::from_rgba_unmultiplied(0xF2, 0xC9, 0x4C, if dark { 90 } else { 130 }),
            hit_current: Color32::from_rgba_unmultiplied(
                0xFF,
                0x8C,
                0x1A,
                if dark { 200 } else { 190 },
            ),
            size,
            scale,
        }
    }

    fn mono(&self, size: f32) -> FontId {
        FontId::monospace(size * 0.88)
    }
}

/// What the preview reports back to the window.
#[derive(Default)]
pub struct Out {
    pub link_clicked: Option<String>,
    pub hover_link: Option<String>,
    pub hover_image: Option<PathBuf>,
    /// Content y of each heading (index of [`Parsed::headings`]).
    pub heading_y: Vec<f32>,
    pub footnote_y: HashMap<String, f32>,
    pub footref_y: HashMap<String, f32>,
    /// (source line, content y) of each top-level block.
    pub anchors: Vec<(usize, f32)>,
    /// Height of each top-level block (for drawing only what is on screen next time); NaN =
    /// only estimated.
    pub heights: Vec<f32>,
    /// Blocks above the view were measured this frame and are not as high as estimated: the
    /// scroll offset must move by this much for the view to stay on the same content.
    pub shift: f32,
    pub matches: usize,
    pub current_match_y: Option<f32>,
    /// A task list checkbox was clicked: byte range of its marker in the source.
    pub task_toggle: Option<Range<usize>>,
}

pub struct Renderer<'a> {
    pub th: &'a Theme,
    pub base_dir: Option<&'a Path>,
    /// Search text, lower case.
    pub query: Option<&'a str>,
    pub current: usize,
    pub out: Out,
    /// Screen y of the content's origin.
    pub top: f32,
    /// Heights of the top-level blocks from the last frame, if still valid (NaN = not known).
    pub cached: Option<&'a [f32]>,
    /// Far off screen, a block of unknown height gets an estimated one (large documents: not
    /// every block is laid out on opening).
    pub estimate: bool,
    fg: Color32,
    id: Id,
    n: u64,
}

fn resolve_path(base: Option<&Path>, url: &str) -> Option<PathBuf> {
    if url.contains("://") && !url.starts_with("file://") {
        return None;
    }
    if url.starts_with("data:") || url.starts_with("mailto:") {
        return None;
    }
    let u = url.strip_prefix("file://").unwrap_or(url);
    let u = u.split(['#', '?']).next().unwrap_or(u);
    let u = percent_decode(u);
    let p = Path::new(&u);
    if p.is_absolute() {
        Some(p.to_path_buf())
    } else {
        base.map(|b| b.join(p))
    }
}

pub fn percent_decode(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Resolve a link of the document: `Some(path)` for a local file.
pub fn link_path(base: Option<&Path>, url: &str) -> Option<PathBuf> {
    resolve_path(base, url)
}

/// Case-insensitive search: byte ranges of `needle` (already lower case) in `hay`.
pub fn find_ci(hay: &str, needle: &str) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return vec![];
    }
    let mut low = String::with_capacity(hay.len());
    // byte offset in `hay` of each byte of `low`
    let mut map = Vec::with_capacity(hay.len() + 1);
    for (i, c) in hay.char_indices() {
        for l in c.to_lowercase() {
            let before = low.len();
            low.push(l);
            for _ in before..low.len() {
                map.push(i);
            }
        }
    }
    map.push(hay.len());
    let mut out = vec![];
    let mut from = 0;
    while let Some(p) = low[from..].find(needle) {
        let s = from + p;
        let e = s + needle.len();
        let (bs, be) = (map[s], map[e.min(map.len() - 1)]);
        if be > bs {
            out.push(bs..be);
        }
        from = e.max(s + 1);
        while from < low.len() && !low.is_char_boundary(from) {
            from += 1;
        }
    }
    out
}

/// Give a background to a byte range of a layout job (sections are split as needed).
fn paint_range(job: &mut LayoutJob, r: Range<usize>, bg: Color32) {
    use egui::text::ByteIndex;
    let mut out: Vec<LayoutSection> = Vec::with_capacity(job.sections.len() + 2);
    for s in job.sections.drain(..) {
        let (bs, be) = (s.byte_range.start.0, s.byte_range.end.0);
        if be <= r.start || bs >= r.end {
            out.push(s);
            continue;
        }
        let a = bs.max(r.start);
        let b = be.min(r.end);
        if bs < a {
            out.push(LayoutSection {
                leading_space: s.leading_space,
                wrap_indent: s.wrap_indent,
                byte_range: ByteIndex(bs)..ByteIndex(a),
                format: s.format.clone(),
            });
        }
        let mut f = s.format.clone();
        f.background = bg;
        out.push(LayoutSection {
            leading_space: if bs < a { 0.0 } else { s.leading_space },
            wrap_indent: s.wrap_indent,
            byte_range: ByteIndex(a)..ByteIndex(b),
            format: f,
        });
        if b < be {
            out.push(LayoutSection {
                leading_space: 0.0,
                wrap_indent: s.wrap_indent,
                byte_range: ByteIndex(b)..ByteIndex(be),
                format: s.format,
            });
        }
    }
    job.sections = out;
}

/// A laid-out piece of text and where its links are (char ranges).
struct Text {
    job: LayoutJob,
    links: Vec<(Range<usize>, String)>,
    foot_refs: Vec<String>,
}

fn alert_info(a: Alert, dark: bool) -> (Color32, String, char) {
    let c = |l: (u8, u8, u8), d: (u8, u8, u8)| {
        let (r, g, b) = if dark { d } else { l };
        Color32::from_rgb(r, g, b)
    };
    match a {
        Alert::Note => (c((9, 105, 218), (68, 147, 248)), tr!("alert.note"), 'i'),
        Alert::Tip => (c((26, 127, 55), (63, 185, 80)), tr!("alert.tip"), '✓'),
        Alert::Important => (
            c((130, 80, 223), (171, 125, 248)),
            tr!("alert.important"),
            '!',
        ),
        Alert::Warning => (c((154, 103, 0), (210, 153, 34)), tr!("alert.warning"), '!'),
        Alert::Caution => (c((209, 36, 47), (248, 81, 73)), tr!("alert.caution"), '!'),
    }
}

/// Temp flag in the context's data: the pointer was over a diagram in the last frame, so
/// Ctrl + wheel zooms that diagram, not the page.
pub const DIAGRAM_HOVER: &str = "wmd.diagram_hover";

impl<'a> Renderer<'a> {
    pub fn new(th: &'a Theme, base_dir: Option<&'a Path>, id: Id) -> Self {
        Renderer {
            th,
            base_dir,
            query: None,
            current: 0,
            out: Out::default(),
            top: 0.0,
            cached: None,
            estimate: false,
            fg: th.text,
            id,
            n: 0,
        }
    }

    fn next_id(&mut self) -> Id {
        self.n += 1;
        self.id.with(self.n)
    }

    fn y(&self, ui: &Ui) -> f32 {
        ui.cursor().min.y - self.top
    }

    // -----------------------------------------------------------------------------------------
    // Inline text

    fn format(&self, size: f32, color: Color32, bold: bool, st: md::Style) -> TextFormat {
        let mut size = size;
        if st.sup || st.sub {
            size *= 0.75;
        }
        let family = if st.code {
            FontFamily::Monospace
        } else if st.bold || bold {
            w11ui::style::bold()
        } else {
            FontFamily::Proportional
        };
        let font_id = if st.code {
            self.th.mono(size)
        } else {
            FontId::new(size, family)
        };
        TextFormat {
            font_id,
            color,
            italics: st.italic,
            strikethrough: if st.strike {
                Stroke::new(1.0, color)
            } else {
                Stroke::NONE
            },
            background: if st.code {
                self.th.code_bg
            } else {
                Color32::TRANSPARENT
            },
            background_corner_radius: CornerRadius::same(3),
            valign: if st.sup { Align::TOP } else { Align::BOTTOM },
            line_height: Some(size * 1.5),
            ..Default::default()
        }
    }

    fn text(&self, spans: &Inline, size: f32, color: Color32, bold: bool) -> Text {
        let mut job = LayoutJob::default();
        let mut links = vec![];
        let mut foot_refs = vec![];
        let mut chars = 0usize;
        let mut add = |job: &mut LayoutJob, s: &str, f: TextFormat, link: Option<&str>| {
            let n = s.chars().count();
            if let Some(l) = link {
                links.push((chars..chars + n, l.to_string()));
            }
            chars += n;
            job.append(s, 0.0, f);
        };
        for sp in spans {
            match sp {
                Span::Text { text, style, link } => {
                    let c = if link.is_some() { self.th.link } else { color };
                    let f = self.format(size, c, bold, *style);
                    add(&mut job, text, f, link.as_deref());
                }
                Span::Break => add(
                    &mut job,
                    "\n",
                    self.format(size, color, bold, md::Style::default()),
                    None,
                ),
                Span::Image { url, alt, link, .. } => {
                    let st = md::Style {
                        italic: true,
                        ..Default::default()
                    };
                    let f = self.format(size, self.th.link, bold, st);
                    let label = if alt.is_empty() {
                        tr!("preview.image")
                    } else {
                        alt.clone()
                    };
                    add(
                        &mut job,
                        &format!("[{label}]"),
                        f,
                        Some(link.as_deref().unwrap_or(url)),
                    );
                }
                Span::FootRef { label, num } => {
                    let st = md::Style {
                        sup: true,
                        ..Default::default()
                    };
                    let f = self.format(size, self.th.link, bold, st);
                    add(
                        &mut job,
                        &format!("[{num}]"),
                        f,
                        Some(&format!("{FOOT}{label}")),
                    );
                    foot_refs.push(label.clone());
                }
            }
        }
        Text {
            job,
            links,
            foot_refs,
        }
    }

    /// Search hits of a job get a background; returns (hit index, char start) of each.
    fn mark(&mut self, job: &mut LayoutJob) -> Vec<(usize, usize)> {
        let Some(q) = self.query else { return vec![] };
        let ranges = find_ci(&job.text, q);
        let mut hits = vec![];
        for r in ranges {
            let idx = self.out.matches;
            self.out.matches += 1;
            let bg = if idx == self.current {
                self.th.hit_current
            } else {
                self.th.hit
            };
            hits.push((idx, job.text[..r.start].chars().count()));
            paint_range(job, r, bg);
        }
        hits
    }

    /// Paint a galley with selection, link hover / click, search hits.
    fn show_galley(
        &mut self,
        ui: &Ui,
        resp: &Response,
        galley: Arc<Galley>,
        pos: Pos2,
        links: &[(Range<usize>, String)],
        hits: &[(usize, usize)],
    ) {
        for (idx, c) in hits {
            if *idx == self.current {
                let r = galley.pos_from_cursor(CCursor::new(*c));
                self.out.current_match_y = Some(pos.y + r.min.y - self.top);
            }
        }
        if !links.is_empty() {
            if let Some(p) = resp.hover_pos() {
                let rel = p - pos;
                let cur = galley.cursor_from_pos(rel);
                // the char under the pointer: left or right of the nearest cursor position
                let at = galley.pos_from_cursor(cur);
                let ch = if rel.x < at.min.x {
                    cur.index.0.saturating_sub(1)
                } else {
                    cur.index.0
                };
                let a = galley.pos_from_cursor(CCursor::new(ch));
                let b = galley.pos_from_cursor(CCursor::new(ch + 1));
                let inside = rel.y >= a.min.y
                    && rel.y <= a.max.y
                    && rel.x >= a.min.x - 1.0
                    && (rel.x <= b.max.x + 1.0 || b.min.y > a.min.y);
                if inside {
                    if let Some((_, l)) = links.iter().find(|(r, _)| r.contains(&ch)) {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        self.out.hover_link = Some(l.clone());
                        if resp.clicked() {
                            self.out.link_clicked = Some(l.clone());
                        }
                    }
                }
            }
        }
        LabelSelectionState::label_text_selection(ui, resp, pos, galley, self.fg, Stroke::NONE);
    }

    /// A wrapped paragraph-like block of inline text, the full width of `ui`.
    fn para(&mut self, ui: &mut Ui, spans: &Inline, size: f32, bold: bool, halign: Align) {
        let mut t = self.text(spans, size, self.fg, bold);
        if t.job.text.is_empty() {
            return;
        }
        for l in &t.foot_refs {
            let y = self.y(ui);
            self.out.footref_y.entry(l.clone()).or_insert(y);
        }
        t.job.wrap.max_width = ui.available_width();
        t.job.halign = halign;
        let hits = self.mark(&mut t.job);
        let galley = ui.fonts_mut(|f| f.layout_job(t.job));
        let w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(
            vec2(w, galley.size().y),
            Sense::click_and_drag() - Sense::FOCUSABLE,
        );
        let pos = match halign {
            Align::Center => rect.center_top(),
            Align::RIGHT => rect.right_top(),
            _ => rect.left_top(),
        };
        if ui.is_rect_visible(rect) || !hits.is_empty() {
            self.show_galley(ui, &resp, galley, pos, &t.links, &hits);
        }
    }

    // -----------------------------------------------------------------------------------------
    // Blocks

    /// Whole document: blocks, then footnotes.
    pub fn document(&mut self, ui: &mut Ui, p: &Parsed) {
        self.out.heading_y = vec![0.0; p.headings.len()];
        let clip = ui.clip_rect();
        let margin = 600.0;
        for (i, b) in p.blocks.iter().enumerate() {
            let y = self.y(ui);
            self.out.anchors.push((b.line, y));
            let top = ui.cursor().min.y;
            let far = |h: f32| top + h < clip.min.y - margin || top > clip.max.y + margin;
            let known = self.cached.and_then(|c| c.get(i)).copied().filter(|h| h.is_finite());
            // far off screen, height known (or, in a large document, estimated from its lines):
            // just leave its room
            let est = match known {
                Some(h) => h,
                None if self.estimate => {
                    let lines = p.blocks.get(i + 1).map_or(4, |n| n.line.saturating_sub(b.line));
                    lines.max(1) as f32 * self.th.size * 1.5
                }
                None => f32::NAN,
            };
            if est.is_finite() && far(est) {
                if let Kind::Heading { index, .. } = &b.kind {
                    self.out.heading_y[*index] = y;
                }
                ui.add_space(est);
                self.out.heights.push(known.unwrap_or(f32::NAN));
                continue;
            }
            self.block(ui, b, 0, i == 0);
            let h = ui.cursor().min.y - top;
            self.out.heights.push(h);
            if known.is_none() && est.is_finite() && top < clip.min.y {
                self.out.shift += h - est;
            }
        }
        if !p.footnotes.is_empty() {
            ui.add_space(self.th.size);
            self.rule(ui);
            let size = self.th.size * 0.875;
            for f in &p.footnotes {
                let y = self.y(ui);
                self.out.footnote_y.insert(f.label.clone(), y);
                ui.horizontal_top(|ui| {
                    let label = format!("{}.", f.num);
                    let g = ui.fonts_mut(|fo| {
                        fo.layout_no_wrap(label, FontId::proportional(size), self.th.weak)
                    });
                    let (r, _) =
                        ui.allocate_exact_size(vec2(size * 2.0, size * 1.5), Sense::hover());
                    ui.painter().galley(
                        pos2(r.max.x - g.size().x - 6.0, r.min.y + 1.0),
                        g,
                        self.th.weak,
                    );
                    ui.vertical(|ui| {
                        let n = f.blocks.len();
                        for (i, b) in f.blocks.iter().enumerate() {
                            if i + 1 == n {
                                // "back to the text" link after the last paragraph
                                if let Kind::Para(spans) = &b.kind {
                                    let mut s = spans.clone();
                                    s.push(Span::Text {
                                        text: " ↩".into(),
                                        style: md::Style::default(),
                                        link: Some(format!("{BACK}{}", f.label)),
                                    });
                                    self.para(ui, &s, size, false, Align::LEFT);
                                    continue;
                                }
                            }
                            self.block_sized(ui, b, 1, true, size);
                        }
                    });
                });
                ui.add_space(size * 0.4);
            }
        }
    }

    fn blocks(&mut self, ui: &mut Ui, blocks: &[Block], depth: usize, in_list: bool) {
        for (i, b) in blocks.iter().enumerate() {
            if in_list {
                self.block_sized(ui, b, depth, i == 0, self.th.size);
            } else {
                self.block(ui, b, depth, i == 0);
            }
        }
    }

    fn block(&mut self, ui: &mut Ui, b: &Block, depth: usize, first: bool) {
        let size = self.th.size;
        self.block_impl(ui, b, depth, first, size, false);
    }

    /// Blocks inside a list item / footnote: tighter spacing.
    fn block_sized(&mut self, ui: &mut Ui, b: &Block, depth: usize, first: bool, size: f32) {
        self.block_impl(ui, b, depth, first, size, true);
    }

    fn block_impl(
        &mut self,
        ui: &mut Ui,
        b: &Block,
        depth: usize,
        first: bool,
        size: f32,
        tight: bool,
    ) {
        let gap = if tight { size * 0.35 } else { size * 0.9 };
        match &b.kind {
            Kind::Heading { level, text, index } => {
                let f = [2.0, 1.5, 1.25, 1.05, 0.95, 0.88][(*level as usize - 1).min(5)];
                if !first {
                    ui.add_space(size * if *level <= 2 { 0.9 } else { 0.6 });
                }
                if let Some(y) = self.out.heading_y.get_mut(*index) {
                    *y = ui.cursor().min.y - self.top;
                }
                let fg = self.fg;
                if *level == 6 {
                    self.fg = self.th.weak;
                } else {
                    self.fg = self.th.strong;
                }
                self.para(ui, text, size * f, true, Align::LEFT);
                self.fg = fg;
                if *level <= 2 {
                    ui.add_space(size * 0.3);
                    let r = ui.available_rect_before_wrap();
                    ui.painter()
                        .hline(r.x_range(), r.min.y, Stroke::new(1.0, self.th.border));
                    ui.add_space(1.0);
                }
                ui.add_space(size * 0.6);
            }
            Kind::Para(spans) => {
                if spans.iter().all(|s| match s {
                    Span::Image { .. } | Span::Break => true,
                    Span::Text { text, .. } => text.trim().is_empty(),
                    _ => false,
                }) {
                    self.images(ui, spans, Align::LEFT);
                } else {
                    self.para(ui, spans, size, false, Align::LEFT);
                }
                ui.add_space(gap);
            }
            Kind::Html { inline, center } => {
                let al = if *center { Align::Center } else { Align::LEFT };
                let (imgs, rest): (Vec<&Span>, Vec<&Span>) =
                    inline.iter().partition(|s| matches!(s, Span::Image { .. }));
                if !imgs.is_empty() {
                    let v: Inline = imgs.into_iter().cloned().collect();
                    self.images(ui, &v, al);
                }
                let mut rest: Inline = rest.into_iter().cloned().collect();
                while matches!(rest.first(), Some(Span::Break)) {
                    rest.remove(0);
                }
                if !md::plain(&rest).trim().is_empty() {
                    self.para(ui, &rest, size, false, al);
                }
                ui.add_space(gap);
            }
            Kind::Code { lang, text } if lang.eq_ignore_ascii_case("mermaid") => {
                self.mermaid(ui, text, size);
                ui.add_space(gap);
            }
            Kind::Code { lang, text } => {
                self.code(ui, lang, text, size);
                ui.add_space(gap);
            }
            Kind::Math(text) => {
                self.code(ui, "", text, size);
                ui.add_space(gap);
            }
            Kind::Rule => {
                ui.add_space(size * 0.5);
                self.rule(ui);
                ui.add_space(size * 0.8);
            }
            Kind::Quote { alert, blocks } => {
                // the gap after its last block is the gap after the quote
                self.quote(ui, *alert, blocks, depth, size);
            }
            Kind::List { start, items } => {
                self.list(ui, *start, items, depth, size);
                if !tight {
                    ui.add_space(gap * 0.6);
                }
            }
            Kind::Table { align, head, rows } => {
                self.table(ui, align, head, rows, size);
                ui.add_space(gap);
            }
        }
    }

    fn rule(&mut self, ui: &mut Ui) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 3.0), Sense::hover());
        ui.painter()
            .rect_filled(r.shrink2(vec2(0.0, 0.5)), 1.0, self.th.border);
    }

    fn images(&mut self, ui: &mut Ui, spans: &Inline, align: Align) {
        let layout = egui::Layout::left_to_right(Align::Min)
            .with_main_wrap(true)
            .with_main_align(align);
        let w = ui.available_width();
        ui.allocate_ui_with_layout(vec2(w, 0.0), layout, |ui| {
            ui.set_width(w);
            for s in spans {
                if let Span::Image {
                    url,
                    alt,
                    title,
                    link,
                    width,
                } = s
                {
                    self.image(ui, url, alt, title, link.as_deref(), *width);
                }
            }
        });
    }

    fn image(
        &mut self,
        ui: &mut Ui,
        url: &str,
        alt: &str,
        title: &str,
        link: Option<&str>,
        width: Option<f32>,
    ) {
        let path = resolve_path(self.base_dir, url);
        let tip = if !title.is_empty() { title } else { alt };
        let resp = match &path {
            Some(p) if p.is_file() => {
                let uri = format!("file://{}", p.display());
                let max_w = ui.available_width();
                let mut img = egui::Image::new(uri)
                    .fit_to_original_size(self.th.scale)
                    .max_width(max_w)
                    .corner_radius(4)
                    .sense(Sense::click());
                if let Some(w) = width {
                    img = img.max_width((w * self.th.scale).min(max_w));
                }
                ui.add(img)
            }
            _ => {
                // not found, or on the web: a small placeholder that opens it
                let label = if alt.is_empty() { url } else { alt };
                let text = if path.is_some() {
                    tr!("preview.image_missing", name = label)
                } else {
                    tr!("preview.image_web", name = label)
                };
                egui::Frame::new()
                    .stroke(Stroke::new(1.0, self.th.border))
                    .corner_radius(4)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(text)
                                .color(self.th.weak)
                                .size(self.th.size * 0.85),
                        );
                    })
                    .response
                    .interact(Sense::click())
            }
        };
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            if let Some(l) = link {
                self.out.hover_link = Some(l.to_string());
            } else {
                self.out.hover_link = Some(url.to_string());
                self.out.hover_image = path.clone();
            }
        }
        let resp = if tip.is_empty() {
            resp
        } else {
            resp.on_hover_text(tip)
        };
        if resp.clicked() {
            self.out.link_clicked = Some(link.unwrap_or(url).to_string());
        }
    }

    /// A ```mermaid block: the diagram, scaled with the zoom and shrunk to the width; while it is
    /// drawn a short placeholder, and on an error the source with the error under it. Each diagram
    /// has its own zoom over that fitted size (−, the percentage that resets it, + at the top right
    /// while the pointer is over it, or Ctrl + wheel over it, around the pointer); bigger than
    /// its box (the page's width, up to 480 high) it is moved by dragging it with the hand.
    fn mermaid(&mut self, ui: &mut Ui, text: &str, size: f32) {
        match crate::diagram::get(text, self.th.dark, ui.ctx()) {
            crate::diagram::Diagram::Ready {
                uri,
                svg,
                size: nat,
            } => {
                let id = self.next_id();
                let zid = id.with("zoom");
                // zoom step n: 1.1^n over the fitted size (steps, so each size is drawn once)
                let n: i32 = ui.data(|d| d.get_temp(zid)).unwrap_or(0);
                let z = 1.1f32.powi(n);
                let mut view = Rect::NOTHING;
                let mut offset = Vec2::ZERO;
                let mut content = Vec2::ZERO;
                let frame = egui::Frame::new()
                    .fill(self.th.code_bg)
                    .corner_radius(6)
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        let w = ui.available_width();
                        ui.set_width(w);
                        let k = (self.th.scale).min(w / nat.x.max(1.0));
                        let sz = (nat * k * z).round();
                        let fit_h = (nat.y * k).round();
                        // the wheel keeps scrolling the page; the hand (or the bars) moves it
                        let mut area = egui::ScrollArea::both()
                            .id_salt(id)
                            .auto_shrink([false, true])
                            .max_height(fit_h.max(480.0 * self.th.scale))
                            .scroll_source(egui::scroll_area::ScrollSource::SCROLL_BAR);
                        if let Some(o) = ui.data_mut(|d| d.remove_temp::<Vec2>(id.with("to"))) {
                            area = area.scroll_offset(o);
                        }
                        let o = area.show(ui, |ui| {
                            let pad = ((w - sz.x) / 2.0).max(0.0);
                            ui.horizontal(|ui| {
                                ui.add_space(pad);
                                ui.add(
                                    egui::Image::from_bytes(uri, egui::load::Bytes::Shared(svg))
                                        .fit_to_exact_size(sz),
                                );
                            });
                        });
                        view = o.inner_rect;
                        offset = o.state.clamped_offset();
                        content = o.content_size;
                    });
                let r = frame.response.rect;
                let hover = ui.rect_contains_pointer(r);
                if hover {
                    // the app leaves Ctrl + wheel to the diagram (it is read before the page)
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(Id::unique(DIAGRAM_HOVER), true));
                }
                // drag with the hand when there is more than the box shows
                let pannable = content.x > view.width() + 0.5 || content.y > view.height() + 0.5;
                let mut to = None;
                if pannable {
                    let pan = ui.interact(view, id.with("pan"), Sense::drag());
                    if pan.dragged() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                        let d = pan.drag_delta();
                        if d != Vec2::ZERO {
                            to = Some(offset - d);
                        }
                    } else if pan.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                    }
                }
                let mut step = 0;
                if hover {
                    let zd = ui.input(|i| {
                        if i.modifiers.command {
                            i.zoom_delta()
                        } else {
                            1.0
                        }
                    });
                    if zd != 1.0 {
                        let acc_id = id.with("acc");
                        let acc: f32 = ui.data(|d| d.get_temp(acc_id)).unwrap_or(1.0) * zd;
                        if acc > 1.08 {
                            step = 1;
                        } else if acc < 1.0 / 1.08 {
                            step = -1;
                        }
                        ui.data_mut(|d| d.insert_temp(acc_id, if step == 0 { acc } else { 1.0 }));
                    }
                }
                // copy the source, like a code block (no language label: the zoom sits there)
                self.copy_overlay(ui, r, id, "", text);
                let mut target = None;
                if hover {
                    let bw = w11ui::tokens::ICON_BUTTON_W;
                    let h = w11ui::tokens::CONTROL_H;
                    let right = r.max.x - 6.0 - bw - 4.0;
                    let pct = format!("{}%", (z * 100.0).round() as i32);
                    let pw = 52.0;
                    let plus = Rect::from_min_size(pos2(right - bw, r.min.y + 6.0), vec2(bw, h));
                    let mid =
                        Rect::from_min_size(pos2(plus.min.x - pw, r.min.y + 6.0), vec2(pw, h));
                    let minus =
                        Rect::from_min_size(pos2(mid.min.x - bw, r.min.y + 6.0), vec2(bw, h));
                    let all = minus.union(plus);
                    ui.painter().rect(
                        all,
                        w11ui::tokens::RADIUS_MD,
                        ui.visuals().panel_fill,
                        Stroke::new(1.0, self.th.border),
                        egui::StrokeKind::Inside,
                    );
                    if self
                        .overlay_button(ui, minus, id.with("zout"), Err(Icon::Minimize), n > -15)
                        .on_hover_text(tr!("preview.diagram_zoom_out"))
                        .clicked()
                    {
                        step = -1;
                        target = Some(view.center());
                    }
                    if self
                        .overlay_button(ui, mid, id.with("zfit"), Ok(&pct), n != 0)
                        .on_hover_text(tr!("preview.diagram_zoom_fit"))
                        .clicked()
                    {
                        step = -n;
                    }
                    if self
                        .overlay_button(ui, plus, id.with("zin"), Err(Icon::Plus), n < 25)
                        .on_hover_text(tr!("preview.diagram_zoom_in"))
                        .clicked()
                    {
                        step = 1;
                        target = Some(view.center());
                    }
                }
                let n2 = (n + step).clamp(-15, 25);
                if n2 != n {
                    ui.data_mut(|d| d.insert_temp(zid, n2));
                    // keep the point under the pointer (or the middle, for the buttons) in place
                    let p = target
                        .or_else(|| ui.ctx().pointer_hover_pos())
                        .unwrap_or(view.center())
                        .clamp(view.min, view.max)
                        - view.min;
                    let ratio = 1.1f32.powi(n2 - n);
                    to = Some((offset + p) * ratio - p);
                }
                if let Some(o) = to {
                    ui.data_mut(|d| d.insert_temp(id.with("to"), o.max(Vec2::ZERO)));
                    ui.ctx().request_repaint();
                }
            }
            crate::diagram::Diagram::Pending => {
                egui::Frame::new()
                    .fill(self.th.code_bg)
                    .corner_radius(6)
                    .inner_margin(egui::Margin::symmetric(14, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            egui::RichText::new(tr!("preview.diagram_drawing"))
                                .size(size * 0.9)
                                .color(self.th.weak),
                        );
                    });
            }
            crate::diagram::Diagram::Failed(e) => {
                self.code(ui, "", text, size);
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(tr!("preview.diagram_error", e = e))
                        .size(size * 0.85)
                        .color(w11ui::tokens::colors(ui.visuals()).danger),
                );
            }
        }
    }

    /// A flat button in a block's overlay: an icon (`Err`) or a short text (`Ok`); dimmed and
    /// inert when not `enabled`.
    fn overlay_button(
        &self,
        ui: &mut Ui,
        r: Rect,
        id: Id,
        what: Result<&str, Icon>,
        enabled: bool,
    ) -> egui::Response {
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let resp = ui.interact(r, id, sense);
        if enabled && resp.hovered() {
            ui.painter().rect_filled(
                r.shrink(2.0),
                w11ui::tokens::RADIUS_MD,
                w11ui::tokens::colors(ui.visuals()).subtle_hover,
            );
        }
        let c = if enabled { self.th.text } else { self.th.weak };
        match what {
            Err(icon) => {
                let ic = Rect::from_center_size(
                    r.center(),
                    vec2(w11ui::tokens::ICON_MD, w11ui::tokens::ICON_MD),
                );
                icons::paint_color(ui.painter(), ic, icon, c, ui.visuals().dark_mode);
            }
            Ok(t) => {
                ui.painter().text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    t,
                    FontId::proportional(w11ui::tokens::TEXT_CAPTION),
                    c,
                );
            }
        }
        resp
    }

    fn code(&mut self, ui: &mut Ui, lang: &str, text: &str, size: f32) {
        let font = self.th.mono(size);
        let id = self.next_id();
        let frame = egui::Frame::new()
            .fill(self.th.code_bg)
            .corner_radius(6)
            .inner_margin(egui::Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let mut job = crate::highlight::job(lang, text, &font, self.th.dark, self.th.text);
                job.wrap.max_width = f32::INFINITY;
                for s in &mut job.sections {
                    s.format.line_height = Some(font.size * 1.45);
                }
                let hits = self.mark(&mut job);
                egui::ScrollArea::horizontal()
                    .id_salt(id)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let galley = ui.fonts_mut(|f| f.layout_job(job));
                        let (rect, resp) = ui.allocate_exact_size(
                            galley.size(),
                            Sense::click_and_drag() - Sense::FOCUSABLE,
                        );
                        self.show_galley(ui, &resp, galley, rect.min, &[], &hits);
                    });
            });
        self.copy_overlay(ui, frame.response.rect, id, lang, text);
    }

    /// The copy button (and the language) at the top right of a block (`r`), while the pointer
    /// is over it: code blocks and diagrams.
    fn copy_overlay(&mut self, ui: &mut Ui, r: Rect, id: Id, lang: &str, text: &str) {
        let hover = ui.rect_contains_pointer(r);
        let copied_id = id.with("copied");
        let copied_at: Option<f64> = ui.data(|d| d.get_temp(copied_id));
        let now = ui.input(|i| i.time);
        let copied = copied_at.is_some_and(|t| now - t < 1.5);
        if hover || copied {
            // IconButton 32 × 30, 6 in from the block's corner
            let br = Rect::from_min_size(
                pos2(r.max.x - 6.0 - w11ui::tokens::ICON_BUTTON_W, r.min.y + 6.0),
                vec2(w11ui::tokens::ICON_BUTTON_W, w11ui::tokens::CONTROL_H),
            );
            let resp = ui.interact(br, id.with("copy"), Sense::click());
            let fill = if resp.hovered() {
                w11ui::tokens::colors(ui.visuals()).subtle_hover
            } else {
                ui.visuals().panel_fill
            };
            ui.painter().rect(
                br,
                w11ui::tokens::RADIUS_MD,
                fill,
                Stroke::new(1.0, self.th.border),
                egui::StrokeKind::Inside,
            );
            let ic = Rect::from_center_size(
                br.center(),
                vec2(w11ui::tokens::ICON_MD, w11ui::tokens::ICON_MD),
            );
            icons::paint_color(
                ui.painter(),
                ic,
                if copied { Icon::Check } else { Icon::Copy },
                self.th.text,
                ui.visuals().dark_mode,
            );
            let resp = resp.on_hover_text(tr!("preview.copy_code"));
            if resp.clicked() {
                ui.ctx().copy_text(text.to_string());
                ui.data_mut(|d| d.insert_temp(copied_id, now));
            }
            if copied {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(300));
            }
            if !lang.is_empty() {
                let g = ui.fonts_mut(|f| {
                    f.layout_no_wrap(
                        lang.to_string(),
                        FontId::proportional(w11ui::tokens::TEXT_CAPTION),
                        self.th.weak,
                    )
                });
                ui.painter().galley(
                    pos2(
                        br.min.x - g.size().x - 8.0,
                        br.center().y - g.size().y / 2.0,
                    ),
                    g,
                    self.th.weak,
                );
            }
        }
    }

    fn quote(
        &mut self,
        ui: &mut Ui,
        alert: Option<Alert>,
        blocks: &[Block],
        depth: usize,
        size: f32,
    ) {
        let info = alert.map(|a| alert_info(a, self.th.dark));
        let bar = info.as_ref().map_or(self.th.border, |i| i.0);
        let fg = self.fg;
        if alert.is_none() {
            self.fg = self.th.weak;
        }
        let resp = egui::Frame::new()
            .inner_margin(egui::Margin {
                left: (size * 1.1) as i8,
                right: 0,
                top: 2,
                bottom: 0,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some((c, title, sym)) = &info {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(size, size * 1.4), Sense::hover());
                        let cr = Rect::from_center_size(r.center(), vec2(size * 0.95, size * 0.95));
                        if *sym == '✓' {
                            ui.painter().circle_stroke(
                                cr.center(),
                                cr.width() / 2.0,
                                Stroke::new(w11ui::tokens::icon_stroke(cr.width()), *c),
                            );
                            icons::paint(
                                ui.painter(),
                                cr.shrink(cr.width() * 0.22),
                                Icon::Check,
                                *c,
                            );
                        } else {
                            ui.painter().circle_stroke(
                                cr.center(),
                                cr.width() / 2.0,
                                Stroke::new(w11ui::tokens::icon_stroke(cr.width()), *c),
                            );
                            ui.painter().text(
                                cr.center(),
                                egui::Align2::CENTER_CENTER,
                                sym.to_string(),
                                FontId::new(size * 0.7, w11ui::style::bold()),
                                *c,
                            );
                        }
                        ui.label(
                            egui::RichText::new(title)
                                .color(*c)
                                .font(FontId::new(size, w11ui::style::bold())),
                        );
                    });
                    ui.add_space(size * 0.3);
                }
                for (i, b) in blocks.iter().enumerate() {
                    self.block_impl(ui, b, depth + 1, i == 0, size, false);
                }
            })
            .response;
        self.fg = fg;
        // the quote's bar, without the gap after its last block
        let mut r = resp.rect;
        r.max.y -= size * 0.9;
        r.max.y = r.max.y.max(r.min.y + size);
        let bar_r = Rect::from_min_max(r.min, pos2(r.min.x + 3.5, r.max.y));
        ui.painter().rect_filled(bar_r, 2.0, bar);
    }

    fn list(
        &mut self,
        ui: &mut Ui,
        start: Option<u64>,
        items: &[md::Item],
        depth: usize,
        size: f32,
    ) {
        let row_h = size * 1.5;
        let marker_w = match start {
            Some(s) => {
                let last = s + items.len() as u64;
                let g = ui.fonts_mut(|f| {
                    f.layout_no_wrap(format!("{last}."), FontId::proportional(size), self.th.text)
                });
                (g.size().x + size * 0.6).max(size * 1.6)
            }
            None => size * 1.6,
        };
        for (i, item) in items.iter().enumerate() {
            ui.horizontal_top(|ui| {
                let (mr, mresp) = ui.allocate_exact_size(vec2(marker_w, row_h), Sense::click());
                let cy = mr.center().y;
                let p = ui.painter();
                if let Some((checked, range)) = &item.task {
                    // a task's box is the design's Checkbox (16, radius 4, accent when done)
                    let b =
                        Rect::from_center_size(pos2(mr.max.x - size * 0.75, cy), vec2(16.0, 16.0));
                    let hot = mresp.hovered();
                    w11ui::check::paint_box(ui, &mresp, b.min, Some(*checked));
                    if hot {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if mresp.on_hover_text(tr!("preview.toggle_task")).clicked() {
                        self.out.task_toggle = Some(range.clone());
                    }
                } else if let Some(s) = start {
                    let g = ui.fonts_mut(|f| {
                        f.layout_no_wrap(
                            format!("{}.", s + i as u64),
                            FontId::proportional(size),
                            self.fg,
                        )
                    });
                    ui.painter().galley(
                        pos2(mr.max.x - g.size().x - size * 0.45, cy - g.size().y / 2.0),
                        g,
                        self.fg,
                    );
                } else {
                    let c = pos2(mr.max.x - size * 0.75, cy);
                    let r = size * 0.18;
                    match depth % 3 {
                        0 => {
                            p.circle_filled(c, r, self.fg);
                        }
                        1 => {
                            p.circle_stroke(c, r, Stroke::new(1.2, self.fg));
                        }
                        _ => {
                            p.rect_filled(
                                Rect::from_center_size(c, vec2(r * 1.8, r * 1.8)),
                                0.0,
                                self.fg,
                            );
                        }
                    }
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let fg = self.fg;
                    if matches!(item.task, Some((true, _))) {
                        self.fg = self.th.weak;
                    }
                    self.blocks(ui, &item.blocks, depth + 1, true);
                    self.fg = fg;
                });
            });
        }
    }

    fn table(
        &mut self,
        ui: &mut Ui,
        align: &[md::Align],
        head: &[Inline],
        rows: &[Vec<Inline>],
        size: f32,
    ) {
        let ncol = head
            .len()
            .max(rows.iter().map(|r| r.len()).max().unwrap_or(0));
        if ncol == 0 {
            return;
        }
        let pad = vec2(size * 0.8, size * 0.45);
        let empty: Inline = vec![];
        let cell = |r: &[Inline], c: usize| -> Inline { r.get(c).unwrap_or(&empty).clone() };
        // texts of all cells; row 0 = header
        let mut texts: Vec<Vec<Text>> = vec![];
        texts.push(
            (0..ncol)
                .map(|c| self.text(&cell(head, c), size, self.th.strong, true))
                .collect(),
        );
        for r in rows {
            texts.push(
                (0..ncol)
                    .map(|c| self.text(&cell(r, c), size, self.fg, false))
                    .collect(),
            );
        }
        // natural (unwrapped) width of each column
        let mut nat = vec![0.0f32; ncol];
        for row in &texts {
            for (c, t) in row.iter().enumerate() {
                let mut j = t.job.clone();
                j.wrap.max_width = f32::INFINITY;
                let w = ui.fonts_mut(|f| f.layout_job(j)).size().x;
                nat[c] = nat[c].max(w + 2.0 * pad.x);
            }
        }
        let avail = ui.available_width();
        let total: f32 = nat.iter().sum();
        let widths: Vec<f32> = if total <= avail {
            nat.clone()
        } else {
            let min: Vec<f32> = nat.iter().map(|w| w.min(size * 7.0)).collect();
            let smin: f32 = min.iter().sum();
            let k = ((avail - smin) / (total - smin)).clamp(0.0, 1.0);
            nat.iter().zip(&min).map(|(n, m)| m + (n - m) * k).collect()
        };
        let table_w: f32 = widths.iter().sum();
        // lay out every cell at its column width
        let mut galleys: Vec<
            Vec<(
                Arc<Galley>,
                Vec<(Range<usize>, String)>,
                Vec<(usize, usize)>,
            )>,
        > = vec![];
        let mut heights = vec![];
        for row in texts {
            let mut gs = vec![];
            let mut h = 0.0f32;
            for (c, mut t) in row.into_iter().enumerate() {
                t.job.wrap.max_width = widths[c] - 2.0 * pad.x;
                t.job.halign = match align.get(c) {
                    Some(md::Align::Center) => Align::Center,
                    Some(md::Align::Right) => Align::RIGHT,
                    _ => Align::LEFT,
                };
                let hits = self.mark(&mut t.job);
                let g = ui.fonts_mut(|f| f.layout_job(t.job));
                h = h.max(g.size().y);
                gs.push((g, t.links, hits));
            }
            heights.push(h.max(size * 1.2) + 2.0 * pad.y);
            galleys.push(gs);
        }
        let total_h: f32 = heights.iter().sum();
        let id = self.next_id();
        let draw = |this: &mut Self, ui: &mut Ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(table_w, total_h), Sense::hover());
            let p = ui.painter().clone();
            let stroke = Stroke::new(1.0, this.th.border);
            let mut y = rect.min.y;
            for (ri, gs) in galleys.into_iter().enumerate() {
                let h = heights[ri];
                let row_r = Rect::from_min_size(pos2(rect.min.x, y), vec2(table_w, h));
                if ri == 0 {
                    p.rect_filled(
                        row_r,
                        CornerRadius {
                            nw: 6,
                            ne: 6,
                            sw: 0,
                            se: 0,
                        },
                        this.th.head_bg,
                    );
                } else if ri % 2 == 0 {
                    p.rect_filled(row_r, 0.0, this.th.stripe);
                }
                if ri > 0 {
                    p.hline(row_r.x_range(), y, stroke);
                }
                let mut x = rect.min.x;
                for (c, (g, links, hits)) in gs.into_iter().enumerate() {
                    let w = widths[c];
                    let cr = Rect::from_min_size(pos2(x, y), vec2(w, h));
                    let inner = cr.shrink2(pad);
                    let pos = match g.job.halign {
                        Align::Center => inner.center_top(),
                        Align::RIGHT => inner.right_top(),
                        _ => inner.left_top(),
                    };
                    let resp = ui.interact(
                        cr,
                        id.with((ri, c)),
                        Sense::click_and_drag() - Sense::FOCUSABLE,
                    );
                    let fg = this.fg;
                    if ri == 0 {
                        this.fg = this.th.strong;
                    }
                    if ui.is_rect_visible(cr) || !hits.is_empty() {
                        this.show_galley(ui, &resp, g, pos, &links, &hits);
                    }
                    this.fg = fg;
                    if c > 0 {
                        p.vline(x, row_r.y_range(), stroke);
                    }
                    x += w;
                }
                y += h;
            }
            p.rect_stroke(rect, 6.0, stroke, egui::StrokeKind::Inside);
        };
        if table_w > avail + 1.0 {
            egui::ScrollArea::horizontal()
                .id_salt(id.with("scroll"))
                .auto_shrink([false, true])
                .show(ui, |ui| draw(self, ui));
        } else {
            draw(self, ui);
        }
    }
}
