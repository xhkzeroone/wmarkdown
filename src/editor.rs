//! The source editor: a plain egui `TextEdit` with light Markdown colouring.

use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
use egui::{Color32, Event, FontId, Id, Key, Modifiers, Rect, TextEdit, Ui, Visuals, vec2};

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
/// link targets. `fence`: the text starts inside a fenced code block of that marker.
pub fn layout(text: &str, font: &FontId, c: &Colors, wrap: f32, fence: Option<&'static str>) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap;
    let f = |color: Color32| TextFormat {
        font_id: font.clone(),
        color,
        ..Default::default()
    };
    let mut fence: Option<&str> = fence;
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
    /// Where the lines sit in the editor's content (from lines to scroll offsets and back).
    pub geo: Geo,
    pub offset: f32,
    pub content_h: f32,
    pub view_h: f32,
    pub rect: Rect,
}

pub struct Req {
    pub set_cursor: Option<(usize, usize)>,
    pub focus: bool,
    pub scroll_to_cursor: bool,
    /// Select all: a large text goes into the editor whole for it.
    pub select_all: bool,
}

// ---------------------------------------------------------------------------------------------
// Large texts: a window of lines

/// Lines in the window.
const WIN_LINES: usize = 800;

/// The part of a large text in the editor: the editor lays out (and hashes, each frame) only
/// these lines; room for the others is left above and below.
pub struct Win {
    /// `Doc::generation` the window is in sync with.
    pub synced: u64,
    /// First line (0-based) and the line the window's end sits on.
    pub start_line: usize,
    pub end_line: usize,
    pub start_byte: usize,
    pub end_byte: usize,
    pub start_char: usize,
    /// Chars in `text`.
    pub chars: usize,
    pub total_lines: usize,
    pub text: String,
    /// Height of a line (measured once from a window's layout, then kept: the room left above
    /// the window must not change under the view), and of the window's text.
    pub row_h: f32,
    pub measured: bool,
    pub height: f32,
    /// The window holds the whole text (Select all).
    pub all: bool,
    /// Just built: the editor's undo history belongs to the old text and must go.
    pub fresh: bool,
    /// Scrolled away, the window no longer holds the cursor: it stays where it is in the text;
    /// the next key brings it (and the view) back.
    pub parked: bool,
    /// Frames to wait after a jump before following the view again (the scroll is settling).
    pub settle: u8,
    /// The window starts inside a fenced code block of this marker.
    pub fence: Option<&'static str>,
}

/// Is the end of `text` inside a fenced code block (and of which marker)? Only the fence
/// markers at line starts are looked at.
fn fence_at_end(text: &str) -> Option<&'static str> {
    let b = text.as_bytes();
    let mut marks: Vec<(usize, &'static str)> = vec![];
    for m in ["```", "~~~"] {
        for p in memchr::memmem::find_iter(b, m.as_bytes()) {
            let ls = memchr::memrchr(b'\n', &b[..p]).map_or(0, |i| i + 1);
            if b[ls..p].iter().all(|c| *c == b' ' || *c == b'\t') {
                marks.push((p, m));
            }
        }
    }
    marks.sort_unstable();
    let mut fence = None;
    for (_, m) in marks {
        fence = match fence {
            None => Some(m),
            Some(f) if f == m => None,
            f => f,
        };
    }
    fence
}

/// Byte offset where line `line` (0-based) starts.
fn line_start(text: &str, line: usize) -> usize {
    if line == 0 {
        return 0;
    }
    memchr::memchr_iter(b'\n', text.as_bytes())
        .nth(line - 1)
        .map_or(text.len(), |i| i + 1)
}

fn count_lines(text: &str) -> usize {
    memchr::memchr_iter(b'\n', text.as_bytes()).count() + 1
}

/// 0-based line of char index `c`.
pub fn line_of_char(text: &str, c: usize) -> usize {
    let b = crate::doc::byte_of(text, c);
    memchr::memchr_iter(b'\n', &text.as_bytes()[..b]).count()
}

/// First and last line of a window centred on `center` in a text of `total` lines.
fn lines_of(total: usize, center: usize, all: bool) -> (usize, usize) {
    let last = total - 1;
    if all {
        return (0, last);
    }
    let mut start = center.saturating_sub(WIN_LINES / 2).min(last);
    let end = (start + WIN_LINES).min(last);
    if end - start < WIN_LINES {
        start = end.saturating_sub(WIN_LINES);
    }
    (start, end)
}

impl Win {
    /// Window centred on `center` (0-based line). `all` = the whole text.
    pub fn place(d: &Doc, center: usize, all: bool, row_h: f32) -> Win {
        let total = count_lines(&d.text);
        let (start_line, end_line) = lines_of(total, center, all);
        let start_byte = line_start(&d.text, start_line);
        let start_char = crate::doc::char_of(&d.text, start_byte);
        Self::build(d, total, start_line, end_line, start_byte, start_char, row_h, all)
    }

    /// Like [`Win::place`], found from this window (text not changed since): only the text
    /// between the two windows is walked.
    pub fn moved(&self, d: &Doc, center: usize, all: bool) -> Win {
        if self.synced != d.generation {
            let mut w = Self::place(d, center, all, self.row_h);
            w.measured = self.measured;
            return w;
        }
        let total = self.total_lines;
        let (start_line, end_line) = lines_of(total, center, all);
        let b = d.text.as_bytes();
        let count = crate::doc::count_chars_bytes;
        let (start_byte, start_char) = if start_line >= self.start_line {
            let sb = self.start_byte
                + line_start(&d.text[self.start_byte..], start_line - self.start_line);
            (sb, self.start_char + count(&b[self.start_byte..sb]))
        } else {
            let k = self.start_line - start_line;
            let sb = memchr::memrchr_iter(b'\n', &b[..self.start_byte])
                .nth(k)
                .map_or(0, |i| i + 1);
            (sb, self.start_char - count(&b[sb..self.start_byte]))
        };
        let mut w = Self::build(d, total, start_line, end_line, start_byte, start_char, self.row_h, all);
        w.measured = self.measured;
        w
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        d: &Doc,
        total: usize,
        start_line: usize,
        end_line: usize,
        start_byte: usize,
        start_char: usize,
        row_h: f32,
        all: bool,
    ) -> Win {
        let end_byte = if end_line + 1 >= total {
            d.text.len()
        } else {
            start_byte + line_start(&d.text[start_byte..], end_line - start_line)
        };
        let text = d.text[start_byte..end_byte].to_string();
        Win {
            synced: d.generation,
            start_line,
            end_line,
            start_byte,
            end_byte,
            start_char,
            chars: crate::doc::count_chars_bytes(text.as_bytes()),
            total_lines: total,
            text,
            row_h,
            measured: false,
            height: (end_line - start_line + 1) as f32 * row_h,
            all,
            fresh: true,
            parked: false,
            settle: 0,
            fence: fence_at_end(&d.text[..start_byte]),
        }
    }

    pub fn contains_char(&self, c: usize) -> bool {
        c >= self.start_char && c <= self.start_char + self.chars
    }

    fn local(&self, c: usize) -> usize {
        c.saturating_sub(self.start_char).min(self.chars)
    }

    /// Line to move the window to for content y `y`, when `y` is outside it.
    fn line_outside(&self, y: f32) -> Option<usize> {
        let top = self.start_line as f32 * self.row_h;
        let rh = self.row_h.max(1.0);
        if y < top && self.start_line > 0 {
            Some((y / rh) as usize)
        } else if y > top + self.height && self.end_line + 1 < self.total_lines {
            Some(self.end_line + ((y - top - self.height) / rh) as usize)
        } else {
            None
        }
    }

    /// The editor changed `text`: put it back into the document (and into our undo).
    fn commit(&mut self, d: &mut Doc, time: f64) {
        let old = d.text[self.start_byte..self.end_byte].to_string();
        record_edit(d, self.start_byte, &old, &self.text, time);
        d.text.replace_range(self.start_byte..self.end_byte, &self.text);
        let new_nl = memchr::memchr_iter(b'\n', self.text.as_bytes()).count();
        let old_nl = self.end_line - self.start_line;
        self.total_lines = self.total_lines + new_nl - old_nl;
        self.end_line = self.start_line + new_nl;
        self.end_byte = self.start_byte + self.text.len();
        self.chars = crate::doc::count_chars_bytes(self.text.as_bytes());
        d.edited();
        self.synced = d.generation;
    }

    /// 1-based line and column of char `c` (when the window holds it).
    pub fn line_col(&self, c: usize) -> Option<(usize, usize)> {
        if self.parked || !self.contains_char(c) {
            return None;
        }
        let b = crate::doc::byte_of(&self.text, self.local(c));
        let before = &self.text.as_bytes()[..b];
        let ls = memchr::memrchr(b'\n', before).map_or(0, |i| i + 1);
        let line = memchr::memchr_iter(b'\n', before).count();
        Some((self.start_line + line + 1, crate::doc::count_chars_bytes(&before[ls..]) + 1))
    }

    /// Text around the cursor for the input method (from the window: cheap).
    pub fn surrounding(&self, cursor: (usize, usize)) -> w11ui::textinput::Surrounding {
        w11ui::textinput::Surrounding::new(&self.text, self.local(cursor.0), self.local(cursor.1))
    }
}

/// One step of our own undo (large texts).
pub struct Edit {
    pub at: usize,
    pub old: String,
    pub new: String,
    pub cursor_before: (usize, usize),
    pub time: f64,
}

const MAX_UNDO: usize = 1000;

/// Smallest change turning `old` into `new` (both start at byte `base` of the text).
fn record_edit(d: &mut Doc, base: usize, old: &str, new: &str, time: f64) {
    let (ob, nb) = (old.as_bytes(), new.as_bytes());
    let mut p = ob.iter().zip(nb).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(p) || !new.is_char_boundary(p) {
        p -= 1;
    }
    let max_s = ob.len().min(nb.len()) - p;
    let mut s = ob
        .iter()
        .rev()
        .zip(nb.iter().rev())
        .take(max_s)
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(ob.len() - s) || !new.is_char_boundary(nb.len() - s) {
        s -= 1;
    }
    let e = Edit {
        at: base + p,
        old: old[p..ob.len() - s].to_string(),
        new: new[p..nb.len() - s].to_string(),
        cursor_before: d.cursor,
        time,
    };
    if e.old.is_empty() && e.new.is_empty() {
        return;
    }
    d.redo.clear();
    // typing: one undo step per word-ish burst, like other editors
    if let Some(last) = d.undo.last_mut() {
        let typing = e.old.is_empty()
            && last.old.is_empty()
            && last.at + last.new.len() == e.at
            && !e.new.contains('\n')
            && !last.new.ends_with(' ');
        if typing && time - last.time < 1.0 {
            last.new.push_str(&e.new);
            last.time = time;
            return;
        }
    }
    d.undo.push(e);
    if d.undo.len() > MAX_UNDO {
        d.undo.remove(0);
    }
}

/// Undo (or redo) one step. Returns the cursor to show.
pub fn undo(d: &mut Doc, redo: bool) -> Option<(usize, usize)> {
    let e = if redo { d.redo.pop()? } else { d.undo.pop()? };
    let cursor = if redo {
        d.text.replace_range(e.at..e.at + e.old.len(), &e.new);
        let c = crate::doc::char_of(&d.text, e.at + e.new.len());
        (c, c)
    } else {
        d.text.replace_range(e.at..e.at + e.new.len(), &e.old);
        e.cursor_before
    };
    d.edited();
    if redo {
        d.undo.push(e)
    } else {
        d.redo.push(e)
    }
    Some(cursor)
}

/// Where each line of the text sits in the editor's content: the first row of each line laid
/// out, and an estimate for the others (a large text lays out only a window of lines).
#[derive(Clone, Default)]
pub struct Geo {
    /// (y in the content, line) of the first row of each line laid out, in order.
    pub rows: Vec<(f32, usize)>,
    /// Height of a line outside `rows`.
    pub row_h: f32,
    /// Lines in the text.
    pub total: usize,
}

impl Geo {
    pub fn line_to_y(&self, line: f32) -> f32 {
        let (Some(&(_, l0)), Some(&(y1, l1))) = (self.rows.first(), self.rows.last()) else {
            return line * self.row_h;
        };
        if line <= l0 as f32 {
            return line * self.row_h;
        }
        if line >= l1 as f32 {
            return y1 + (line - l1 as f32) * self.row_h;
        }
        let i = self.rows.partition_point(|&(_, l)| (l as f32) <= line) - 1;
        let (ya, la) = self.rows[i];
        let yb = self.rows.get(i + 1).map_or(ya + self.row_h, |r| r.0);
        ya + (line - la as f32) * (yb - ya)
    }

    pub fn y_to_line(&self, y: f32) -> f32 {
        let rh = self.row_h.max(1.0);
        let (Some(&(y0, l0)), Some(&(y1, l1))) = (self.rows.first(), self.rows.last()) else {
            return y / rh;
        };
        if y <= y0 {
            return (y / rh).min(l0 as f32);
        }
        if y >= y1 {
            return l1 as f32 + (y - y1) / rh;
        }
        let i = self.rows.partition_point(|&(ry, _)| ry <= y) - 1;
        let (ya, la) = self.rows[i];
        let yb = self.rows.get(i + 1).map_or(ya + self.row_h, |r| r.0);
        la as f32 + (y - ya) / (yb - ya).max(1.0)
    }
}

fn typing_in(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        i.events.iter().any(|e| {
            matches!(
                e,
                Event::Text(_) | Event::Paste(_) | Event::Cut | Event::Copy | Event::Key { pressed: true, .. }
            ) || matches!(
                // the input method also sends an empty preedit when the window's text is
                // replaced: that is not typing
                e,
                Event::Ime(egui::ImeEvent::Commit(t) | egui::ImeEvent::Preedit { text: t, .. })
                    if !t.is_empty()
            )
        })
    })
}

fn store_cursor(ctx: &egui::Context, id: Id, c: Option<(usize, usize)>, clear_undo: bool) {
    let mut st = TextEdit::load_state(ctx, id).unwrap_or_default();
    st.cursor.set_char_range(c.map(|(p, s)| CCursorRange {
        primary: CCursor::new(p),
        secondary: CCursor::new(s),
        h_pos: None,
    }));
    if clear_undo {
        st.clear_undoer();
    }
    st.store(ctx, id);
}

pub fn show(
    ui: &mut Ui,
    d: &mut Doc,
    font: &FontId,
    colors: &Colors,
    mut req: Req,
    ti: Option<&w11ui::textinput::TextInput>,
    minimap: bool,
) -> EdOut {
    let id = Id::unique(("editor", d.id.as_str()));
    let ctx = ui.ctx().clone();
    let row_h = ui.fonts_mut(|f| f.row_height(font));
    let large = d.text.len() > crate::doc::LARGE;
    let mut set_local: Option<(usize, usize)> = None;
    let mut clear_undo = false;
    let mine = req.focus || ctx.memory(|m| m.has_focus(id));
    if large && mine {
        // our own undo / redo (the editor's is lost each time the window moves)
        let (u, r) = ctx.input_mut(|i| {
            let r = i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                || i.consume_key(Modifiers::COMMAND, Key::Y);
            (i.consume_key(Modifiers::COMMAND, Key::Z), r)
        });
        // Select all: the whole text, not just the window
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::A)) {
            let n = crate::doc::count_chars_bytes(d.text.as_bytes());
            req.set_cursor = Some((n, 0));
            req.select_all = true;
        }
        if (u || r)
            && let Some(c) = undo(d, r)
        {
            d.cursor = c;
            req.set_cursor = Some(c);
            req.scroll_to_cursor = true;
        }
    }
    if large {
        if !d.win.as_ref().is_some_and(|w| w.synced == d.generation) {
            // just opened, or changed outside the editor (formatting, reload…)
            let line = match d.editor_goto {
                Some(y) if d.win.is_none() => (y / row_h) as usize + 20,
                _ => {
                    req.scroll_to_cursor |= d.win.is_some();
                    line_of_char(&d.text, d.cursor.0)
                }
            };
            let old = d.win.as_ref().map(|w| (w.row_h, w.measured));
            let mut nw = Win::place(d, line, false, old.map_or(row_h, |o| o.0));
            nw.measured = old.is_some_and(|o| o.1);
            d.win = Some(nw);
            req.set_cursor = req.set_cursor.or(Some(d.cursor));
        }
        let w = d.win.as_ref().unwrap();
        // a jump of the view (outline, preview, minimap) far from the window: move it there
        if let Some(line) = d.editor_goto.and_then(|y| w.line_outside(y)) {
            let nw = w.moved(d, line, false);
            let w = d.win.insert(nw);
            if !(w.contains_char(d.cursor.0) && w.contains_char(d.cursor.1)) {
                w.parked = true;
            }
            w.settle = 2;
            clear_undo = true;
            let (c, p) = (d.cursor, w.parked);
            set_local = (!p).then(|| (w.local(c.0), w.local(c.1)));
            if p {
                store_cursor(&ctx, id, None, true);
            }
        }
        let w = d.win.as_ref().unwrap();
        // typing while the cursor is outside the window: back to the cursor first
        if w.parked && ctx.memory(|m| m.has_focus(id)) && typing_in(&ctx) {
            req.set_cursor = req.set_cursor.or(Some(d.cursor));
            req.scroll_to_cursor = true;
        }
        if let Some((p, s)) = req.set_cursor {
            d.cursor = (p, s);
            d.win.as_mut().unwrap().parked = false;
            let w = d.win.as_ref().unwrap();
            if req.select_all {
                let nw = w.moved(d, 0, true);
                d.win = Some(nw);
            } else if !w.contains_char(p) || (w.all && p == s) {
                let line = line_of_char(&d.text, p);
                let nw = w.moved(d, line, false);
                d.win = Some(nw);
            }
            let w = d.win.as_mut().unwrap();
            set_local = Some((w.local(p), w.local(s)));
        }
        let w = d.win.as_mut().unwrap();
        if std::mem::take(&mut w.fresh) {
            clear_undo = true;
        }
    } else {
        d.win = None;
        if let Some(c) = req.set_cursor {
            set_local = Some(c);
            d.cursor = c;
        }
    }
    if set_local.is_some() || clear_undo {
        if let Some(c) = set_local {
            store_cursor(&ctx, id, Some(c), clear_undo);
        } else {
            let mut st = TextEdit::load_state(&ctx, id).unwrap_or_default();
            st.clear_undoer();
            st.store(&ctx, id);
        }
    }
    if req.focus {
        ctx.memory_mut(|m| m.request_focus(id));
    }
    let fence0 = d.win.as_ref().and_then(|w| w.fence);
    let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
        let job = layout(buf.as_str(), font, colors, wrap_width, fence0);
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt(("edscroll", d.id.as_str()))
        .auto_shrink(false);
    let mut scroll_to = req.scroll_to_cursor;
    if let Some(y) = d.editor_goto.take() {
        scroll = scroll.vertical_scroll_offset(y.max(0.0));
        scroll_to = false;
    }
    let mut res = EdOut {
        focused: false,
        changed: false,
        geo: Geo { rows: vec![], row_h, total: 0 },
        offset: 0.0,
        content_h: 0.0,
        view_h: 0.0,
        rect: Rect::NOTHING,
    };
    let mut rewindow: Option<usize> = None;
    let mut sections: (usize, Vec<(std::ops::Range<usize>, Color32)>) = (0, vec![]);
    let sout = scroll.show(ui, |ui| {
        if large {
            ui.spacing_mut().item_spacing.y = 0.0;
        }
        let content_top = ui.cursor().min.y;
        if let Some(w) = d.win.as_ref() {
            ui.add_space(w.start_line as f32 * w.row_h);
        }
        let base_line = d.win.as_ref().map_or(0, |w| w.start_line);
        let mut size = ui.available_size();
        // the text wraps before the minimap
        let minimap = minimap && size.x > w11ui::minimap::RESERVE + 200.0;
        if minimap {
            size.x -= w11ui::minimap::RESERVE;
        }
        let min = if large { vec2(size.x, 0.0) } else { size };
        let buf: &mut String = match d.win.as_mut() {
            Some(w) => &mut w.text,
            None => &mut d.text,
        };
        let out = TextEdit::multiline(buf)
            .id(id)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .font(font.clone())
            .desired_width(if minimap { size.x } else { f32::INFINITY })
            .min_size(min)
            .lock_focus(true)
            .layouter(&mut layouter)
            .show(ui);
        res.changed = out.response.changed();
        if res.changed {
            let time = ui.input(|i| i.time);
            match d.win.take() {
                Some(mut w) => {
                    w.commit(d, time);
                    d.win = Some(w);
                }
                None => d.edited(),
            }
        }
        // a parked cursor only moves when the user clicks into the text
        let parked = match d.win.as_mut() {
            Some(w) if w.parked => {
                if out.response.clicked() || out.response.drag_started() || res.changed {
                    w.parked = false;
                }
                w.parked
            }
            _ => false,
        };
        if let Some(r) = out.cursor_range.filter(|_| !parked) {
            let off = d.win.as_ref().map_or(0, |w| w.start_char);
            d.cursor = (off + r.primary.index.0, off + r.secondary.index.0);
            if scroll_to {
                let c = out
                    .galley
                    .pos_from_cursor(r.primary)
                    .translate(out.galley_pos.to_vec2())
                    .expand2(vec2(40.0, 40.0));
                if let Some(w) = d.win.as_mut() {
                    // large text: jump, do not glide through the whole of it
                    ui.scroll_to_rect_animation(
                        c,
                        Some(egui::Align::Center),
                        egui::style::ScrollAnimation::none(),
                    );
                    w.settle = 2;
                } else {
                    ui.scroll_to_rect(c, Some(egui::Align::Center));
                }
            }
        }
        // where each line sits
        let (mut line, mut starts) = (base_line, true);
        let top = out.galley_pos.y - content_top;
        for row in &out.galley.rows {
            if starts {
                res.geo.rows.push((top + row.pos.y, line));
            }
            starts = row.ends_with_newline;
            if starts {
                line += 1;
            }
        }
        res.geo.total = d.win.as_ref().map_or(line + 1, |w| w.total_lines);
        if minimap {
            // the editor's colors, for the minimap (byte ranges of the text laid out)
            sections.0 = d.win.as_ref().map_or(0, |w| w.start_byte);
            sections.1 = out
                .galley
                .job
                .sections
                .iter()
                .filter(|s| s.format.color != colors.text)
                .map(|s| (s.byte_range.start.0..s.byte_range.end.0, s.format.color))
                .collect();
        }
        res.focused = out.response.has_focus();
        if res.focused {
            if let Some(t) = ti {
                t.paint_preedit(ui, &out);
            }
        }
        if let Some(w) = d.win.as_mut() {
            if !w.measured {
                let lines = (w.end_line - w.start_line + 1) as f32;
                w.row_h = (out.galley.size().y / lines).max(1.0);
                w.measured = true;
            }
            w.height = out.galley.size().y;
            res.geo.row_h = w.row_h;
            let below = w.total_lines.saturating_sub(w.end_line + 1);
            ui.add_space(below as f32 * w.row_h);
            // keep the window around what is on screen, and around the cursor
            let top = w.start_line as f32 * w.row_h;
            let bottom = top + w.height;
            let view = ui.clip_rect();
            let (vt, vb) = (
                view.min.y - out.galley_pos.y + top,
                view.max.y - out.galley_pos.y + top,
            );
            let margin = 40.0 * w.row_h;
            if scroll_to || w.settle > 0 {
                // (not while a jump is still scrolling there)
                w.settle = w.settle.saturating_sub(1);
            } else if (vt < top + margin && w.start_line > 0)
                || (vb > bottom - margin && w.end_line + 1 < w.total_lines)
            {
                let center = (vt + vb) / 2.0;
                let line = if center < top {
                    center / w.row_h
                } else if center > bottom {
                    w.end_line as f32 + (center - bottom) / w.row_h
                } else {
                    w.start_line as f32 + (center - top) / w.row_h
                };
                rewindow = Some(line.max(0.0) as usize);
            } else if res.focused && !w.all && !w.parked {
                let local = out.cursor_range.map_or(0, |r| r.primary.index.0);
                let lline = line_of_char(&w.text, local);
                let near = 60;
                if (lline < near && w.start_line > 0)
                    || (w.end_line - w.start_line).saturating_sub(lline) < near
                        && w.end_line + 1 < w.total_lines
                {
                    rewindow = Some(w.start_line + lline);
                }
            }
            if w.all && d.cursor.0 == d.cursor.1 {
                rewindow = Some(w.start_line + line_of_char(&w.text, w.local(d.cursor.0)));
            }
        }
        res.rect = ui.clip_rect();
    });
    if let (Some(line), Some(w)) = (rewindow, d.win.as_ref()) {
        let mut nw = w.moved(d, line, false);
        nw.fresh = false;
        // keep the cursor where it was in the text
        if nw.contains_char(d.cursor.0) && nw.contains_char(d.cursor.1) {
            let c = (nw.local(d.cursor.0), nw.local(d.cursor.1));
            store_cursor(&ctx, id, Some(c), true);
        } else {
            nw.parked = true;
            store_cursor(&ctx, id, None, true);
        }
        d.win = Some(nw);
        ctx.request_repaint();
    }
    res.offset = sout.state.clamped_offset().y;
    res.content_h = sout.content_size.y;
    res.view_h = sout.inner_rect.height();
    d.editor_off = res.offset;
    if minimap && sout.inner_rect.width() > w11ui::minimap::RESERVE + 200.0 {
        minimap_show(ui, d, &res.geo, &sections, colors, sout.inner_rect, res.offset);
    }
    res
}

/// The minimap at the right of the editor: the lines in the editor's colors, click / drag to
/// scroll. While a large text is being typed, its line starts are those from before.
fn minimap_show(
    ui: &mut Ui,
    d: &mut Doc,
    geo: &Geo,
    sections: &(usize, Vec<(std::ops::Range<usize>, Color32)>),
    colors: &Colors,
    inner: Rect,
    off: f32,
) {
    let first = geo.y_to_line(off);
    let last = geo.y_to_line(off + inner.height());
    if d.mm_starts.0 != d.generation && (d.settled() || d.mm_starts.1.is_empty()) {
        d.mm_starts = (d.generation, w11ui::minimap::line_starts(&d.text));
    }
    let starts = &d.mm_starts.1;
    let (base, secs) = (sections.0, &sections.1);
    // the colors of the laid out text that fall in line i
    let line_colors = |i: usize, t: &str, out: &mut Vec<(std::ops::Range<usize>, Color32)>| {
        let Some(&ls) = starts.get(i) else { return };
        let Some(ls) = ls.checked_sub(base) else { return };
        let le = ls + t.len();
        let mut k = secs.partition_point(|s| s.0.end <= ls);
        while let Some((r, c)) = secs.get(k) {
            if r.start >= le {
                break;
            }
            out.push((r.start.max(ls) - ls..r.end.min(le) - ls, *c));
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
        d.editor_goto = Some(geo.line_to_y(l));
        ui.ctx().request_repaint();
    }
}


#[cfg(test)]
mod win_tests {
    use super::*;

    fn key(w: &Win) -> (usize, usize, usize, usize, usize, usize, usize, String, Option<&'static str>) {
        (w.start_line, w.end_line, w.start_byte, w.end_byte, w.start_char, w.chars, w.total_lines, w.text.clone(), w.fence)
    }

    /// A window moved from another is the same as one placed from scratch.
    #[test]
    fn moved_is_placed() {
        let mut d = Doc::empty(1);
        d.text = (0..5000)
            .map(|i| if i % 9 == 0 { "```\n".to_string() } else { format!("dòng {i} {}\n", "é😀".repeat(i % 7)) })
            .collect();
        for (from, to) in [(0, 3000), (3000, 100), (2500, 2600), (2600, 2500), (100, 4999), (4999, 0)] {
            let a = Win::place(&d, from, false, 16.0);
            let m = a.moved(&d, to, false);
            assert_eq!(key(&m), key(&Win::place(&d, to, false, 16.0)), "{from} -> {to}");
        }
        let a = Win::place(&d, 2000, false, 16.0);
        assert_eq!(key(&a.moved(&d, 0, true)), key(&Win::place(&d, 0, true, 16.0)));
    }

    #[test]
    fn fences() {
        assert_eq!(fence_at_end("a\n```rust\nx\n"), Some("```"));
        assert_eq!(fence_at_end("```\nx\n```\n"), None);
        assert_eq!(fence_at_end("  ~~~\n```\n"), Some("~~~"));
        assert_eq!(fence_at_end("a ``` b\n"), None);
    }
}
