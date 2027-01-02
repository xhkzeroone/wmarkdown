//! The source editor: a plain egui `TextEdit` with light Markdown colouring.

use std::sync::Arc;

use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
use egui::{Color32, FontId, Galley, Id, Pos2, Rect, TextEdit, Ui, Visuals, vec2};

use crate::doc::Doc;

pub struct Colors {
    pub text: Color32,
    pub heading: Color32,
    pub marker: Color32,
    pub code: Color32,
    pub weak: Color32,
    pub link: Color32,
}

impl Colors {
    pub fn new(v: &Visuals) -> Self {
        let accent = w11ui::style::accent(v);
        Colors {
            text: v.text_color(),
            heading: accent,
            marker: accent.gamma_multiply(0.85),
            code: if v.dark_mode {
                Color32::from_rgb(0xCE, 0x91, 0x78)
            } else {
                Color32::from_rgb(0xA3, 0x41, 0x15)
            },
            weak: v.weak_text_color(),
            link: v.hyperlink_color,
        }
    }
}

fn is_fence(line: &str) -> Option<&str> {
    let t = line.trim_start();
    if t.starts_with("```") {
        Some("```")
    } else if t.starts_with("~~~") {
        Some("~~~")
    } else {
        None
    }
}

/// Colour Markdown source line by line: headings, quotes, list markers, fenced and inline code,
/// link targets.
pub fn layout(text: &str, font: &FontId, c: &Colors, wrap: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap;
    let f = |color: Color32| TextFormat {
        font_id: font.clone(),
        color,
        ..Default::default()
    };
    let mut fence: Option<&str> = None;
    for line in text.split_inclusive('\n') {
        if let Some(fc) = fence {
            job.append(line, 0.0, f(c.code));
            if line.trim_start().starts_with(fc) {
                fence = None;
            }
            continue;
        }
        if let Some(fc) = is_fence(line) {
            fence = Some(fc);
            job.append(line, 0.0, f(c.code));
            continue;
        }
        let t = line.trim_start();
        let indent = line.len() - t.len();
        if t.starts_with('#') && t.trim_start_matches('#').starts_with([' ', '\n']) || t == "#" {
            job.append(line, 0.0, f(c.heading));
            continue;
        }
        let trimmed = t.trim_end();
        if trimmed.len() >= 3
            && (trimmed.chars().all(|ch| ch == '-' || ch == ' ')
                || trimmed.chars().all(|ch| ch == '*' || ch == ' ')
                || trimmed.chars().all(|ch| ch == '_' || ch == ' '))
            && trimmed.chars().filter(|ch| *ch != ' ').count() >= 3
        {
            job.append(line, 0.0, f(c.marker));
            continue;
        }
        // leading markers: quote ">", list "-", "*", "+", "1.", task "[ ]"
        let mut rest = line;
        if indent > 0 {
            job.append(&line[..indent], 0.0, f(c.text));
            rest = &line[indent..];
        }
        let mut quote = false;
        while let Some(r) = rest.strip_prefix('>') {
            job.append(">", 0.0, f(c.marker));
            rest = r;
            quote = true;
            let sp = rest.len() - rest.trim_start_matches(' ').len();
            if sp > 0 {
                job.append(&rest[..sp], 0.0, f(c.text));
                rest = &rest[sp..];
            }
        }
        let marker_len =
            if rest.starts_with("- ") || rest.starts_with("* ") || rest.starts_with("+ ") {
                2
            } else {
                let d = rest.bytes().take_while(u8::is_ascii_digit).count();
                if d > 0 && d < 10 && (rest[d..].starts_with(". ") || rest[d..].starts_with(") ")) {
                    d + 2
                } else {
                    0
                }
            };
        if marker_len > 0 {
            job.append(&rest[..marker_len], 0.0, f(c.marker));
            rest = &rest[marker_len..];
            for task in ["[ ] ", "[x] ", "[X] "] {
                if let Some(r) = rest.strip_prefix(task) {
                    job.append(task, 0.0, f(c.marker));
                    rest = r;
                    break;
                }
            }
        }
        inline(&mut job, rest, &f, c, if quote { c.weak } else { c.text });
    }
    if text.is_empty() {
        job.append("", 0.0, f(c.text));
    }
    job
}

/// Inline code in backticks, and the `(target)` of links.
fn inline(
    job: &mut LayoutJob,
    s: &str,
    f: &dyn Fn(Color32) -> TextFormat,
    c: &Colors,
    base: Color32,
) {
    let mut rest = s;
    while !rest.is_empty() {
        let tick = rest.find('`');
        let link = rest.find("](");
        match (tick, link) {
            (Some(t), l) if l.is_none_or(|l| t < l) => {
                job.append(&rest[..t], 0.0, f(base));
                let after = &rest[t..];
                let n = after.bytes().take_while(|b| *b == b'`').count();
                let ticks = &after[..n];
                match after[n..].find(ticks) {
                    Some(e) => {
                        let end = n + e + n;
                        job.append(&after[..end], 0.0, f(c.code));
                        rest = &after[end..];
                    }
                    None => {
                        job.append(after, 0.0, f(c.code));
                        rest = "";
                    }
                }
            }
            (_, Some(l)) => {
                job.append(&rest[..l + 1], 0.0, f(base));
                let after = &rest[l + 1..];
                let end = after.find(')').map_or(after.len(), |e| e + 1);
                job.append(&after[..end], 0.0, f(c.link));
                rest = &after[end..];
            }
            _ => {
                job.append(rest, 0.0, f(base));
                rest = "";
            }
        }
    }
}

pub struct EdOut {
    pub focused: bool,
    pub changed: bool,
    pub galley: Option<Arc<Galley>>,
    /// Screen position of the galley.
    pub galley_pos: Pos2,
    pub offset: f32,
    pub content_h: f32,
    pub view_h: f32,
    pub rect: Rect,
    pub out: Option<egui::text_edit::TextEditOutput>,
}

pub struct Req {
    pub set_cursor: Option<(usize, usize)>,
    pub focus: bool,
    pub scroll_to_cursor: bool,
}

pub fn show(
    ui: &mut Ui,
    d: &mut Doc,
    font: &FontId,
    colors: &Colors,
    req: Req,
    ti: Option<&w11ui::textinput::TextInput>,
    minimap: bool,
) -> EdOut {
    let id = Id::unique(("editor", d.id.as_str()));
    let ctx = ui.ctx().clone();
    if let Some((p, s)) = req.set_cursor {
        let mut state = TextEdit::load_state(&ctx, id).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange {
            primary: CCursor::new(p),
            secondary: CCursor::new(s),
            h_pos: None,
        }));
        state.store(&ctx, id);
        d.cursor = (p, s);
    }
    if req.focus {
        ctx.memory_mut(|m| m.request_focus(id));
    }
    let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
        let job = layout(buf.as_str(), font, colors, wrap_width);
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt(("edscroll", d.id.as_str()))
        .auto_shrink(false);
    if let Some(y) = d.editor_goto.take() {
        scroll = scroll.vertical_scroll_offset(y.max(0.0));
    }
    let mut res = EdOut {
        focused: false,
        changed: false,
        galley: None,
        galley_pos: Pos2::ZERO,
        offset: 0.0,
        content_h: 0.0,
        view_h: 0.0,
        rect: Rect::NOTHING,
        out: None,
    };
    let sout = scroll.show(ui, |ui| {
        let mut size = ui.available_size();
        // the text wraps before the minimap
        let minimap = minimap && size.x > w11ui::minimap::RESERVE + 200.0;
        if minimap {
            size.x -= w11ui::minimap::RESERVE;
        }
        let out = TextEdit::multiline(&mut d.text)
            .id(id)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .font(font.clone())
            .desired_width(if minimap { size.x } else { f32::INFINITY })
            .min_size(size)
            .lock_focus(true)
            .layouter(&mut layouter)
            .show(ui);
        if let Some(r) = out.cursor_range {
            d.cursor = (r.primary.index.0, r.secondary.index.0);
            if req.scroll_to_cursor {
                let c = out
                    .galley
                    .pos_from_cursor(r.primary)
                    .translate(out.galley_pos.to_vec2());
                ui.scroll_to_rect(c.expand2(vec2(40.0, 40.0)), Some(egui::Align::Center));
            }
        }
        res.changed = out.response.changed();
        res.focused = out.response.has_focus();
        if res.focused {
            if let Some(t) = ti {
                t.paint_preedit(ui, &out);
            }
        }
        res.galley = Some(out.galley.clone());
        res.galley_pos = out.galley_pos;
        res.rect = ui.clip_rect();
        res.out = Some(out);
    });
    if res.changed {
        d.edited();
    }
    res.offset = sout.state.clamped_offset().y;
    res.content_h = sout.content_size.y;
    res.view_h = sout.inner_rect.height();
    d.editor_off = res.offset;
    if minimap
        && sout.inner_rect.width() > w11ui::minimap::RESERVE + 200.0
        && let Some(g) = res.galley.clone()
    {
        minimap_show(ui, d, &g, colors, sout.inner_rect, res.offset);
    }
    res
}

/// The minimap at the right of the editor: the lines in the editor's colors, click / drag to
/// scroll.
fn minimap_show(ui: &mut Ui, d: &mut Doc, g: &Arc<Galley>, colors: &Colors, inner: Rect, off: f32) {
    let (first, last) = {
        let cs = d.line_starts();
        (line_at(g, cs, off), line_at(g, cs, off + inner.height()))
    };
    if d.mm_starts.0 != d.generation {
        d.mm_starts = (d.generation, w11ui::minimap::line_starts(&d.text));
    }
    let starts = &d.mm_starts.1;
    let secs = &g.job.sections;
    // the colors of the laid out text that fall in line i
    let line_colors = |i: usize, t: &str, out: &mut Vec<(std::ops::Range<usize>, Color32)>| {
        let Some(&ls) = starts.get(i) else { return };
        let le = ls + t.len();
        let mut k = secs.partition_point(|s| s.byte_range.end.0 <= ls);
        while let Some(s) = secs.get(k) {
            let (a, b) = (s.byte_range.start.0, s.byte_range.end.0);
            if a >= le {
                break;
            }
            let c = s.format.color;
            if c != colors.text {
                out.push((a.max(ls) - ls..b.min(le) - ls, c));
            }
            k += 1;
        }
    };
    let src = w11ui::minimap::TextLines {
        text: &d.text,
        starts,
        first: 0,
        total: starts.len(),
        colors: Some(&line_colors),
        blocks: None,
    };
    let view = w11ui::minimap::View { first, count: last - first };
    let bg = ui.visuals().panel_fill;
    let go = w11ui::minimap::show(
        ui,
        w11ui::minimap::rect_in(inner),
        &src,
        &view,
        &mut d.mm_drag,
        colors.text,
        bg,
    );
    if let Some(l) = go {
        let y = line_y(g, d.line_starts(), l);
        d.editor_goto = Some(y);
        ui.ctx().request_repaint();
    }
}

/// y of the start of `line` in the editor's galley (content coordinates).
pub fn line_y(galley: &Galley, line_starts: &[usize], line: f32) -> f32 {
    let l = (line.floor() as usize).min(line_starts.len().saturating_sub(1));
    let y0 = galley.pos_from_cursor(CCursor::new(line_starts[l])).min.y;
    let frac = line - l as f32;
    if frac > 0.0 && l + 1 < line_starts.len() {
        let y1 = galley
            .pos_from_cursor(CCursor::new(line_starts[l + 1]))
            .min
            .y;
        y0 + (y1 - y0) * frac
    } else {
        y0
    }
}

/// Source line (fractional) at content y of the editor's galley.
pub fn line_at(galley: &Galley, line_starts: &[usize], y: f32) -> f32 {
    let c = galley.cursor_from_pos(vec2(0.0, y.max(0.0))).index.0;
    let l = line_starts.partition_point(|&s| s <= c).saturating_sub(1);
    let y0 = galley.pos_from_cursor(CCursor::new(line_starts[l])).min.y;
    let y1 = if l + 1 < line_starts.len() {
        galley
            .pos_from_cursor(CCursor::new(line_starts[l + 1]))
            .min
            .y
    } else {
        galley.rect.max.y
    };
    let frac = if y1 > y0 {
        ((y - y0) / (y1 - y0)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    l as f32 + frac
}
