//! A document (one tab): the Markdown text, its file, how it is shown.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde::{Deserialize, Serialize};

use crate::md::Parsed;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Mode {
    /// Rendered Markdown only.
    #[default]
    View,
    /// Source only.
    Edit,
    /// Source on the left, preview on the right.
    Split,
}

impl Mode {
    pub fn shows_editor(self) -> bool {
        self != Mode::View
    }
    pub fn shows_preview(self) -> bool {
        self != Mode::Edit
    }
}

pub struct Doc {
    pub id: String,
    pub path: Option<PathBuf>,
    /// Text with `\n` line endings.
    pub text: String,
    /// The file had `\r\n` line endings / a UTF-8 BOM: written back the same way.
    pub crlf: bool,
    pub bom: bool,
    pub modified: bool,
    /// Hash of the text as it is on disk (or empty, for a new document).
    saved_hash: u64,
    /// Bumped on every change of `text`.
    pub generation: u64,
    /// "Untitled N".
    pub untitled: usize,
    pub mode: Mode,
    /// The outline panel, the status bar and the zoom (percent), for this tab only (a new tab
    /// starts as they were last set).
    pub outline: bool,
    pub status_bar: bool,
    pub zoom: u32,
    pub disk_mtime: Option<(u64, u32)>,
    /// Changed by another program while it had unsaved changes here.
    pub conflict: bool,
    /// Gone from disk.
    pub missing: bool,
    parsed: Option<(u64, Rc<Parsed>)>,
    /// Cursor of the editor (char indices: primary, secondary).
    pub cursor: (usize, usize),
    /// Scroll offsets as last shown.
    pub preview_off: f32,
    pub editor_off: f32,
    /// Scroll to set on the next frame.
    pub preview_goto: Option<f32>,
    /// Heading picked in the outline, and the preview offset the jump landed on: it stays the
    /// outline's current row until the preview scrolls away (a heading near the end cannot come
    /// to the top, so the offset alone would still point at one above it).
    pub outline_pick: Option<(usize, Option<f32>)>,
    pub editor_goto: Option<f32>,
    /// Byte offset of each line, for the minimap (`line_starts` counts chars).
    pub mm_starts: (u64, Vec<usize>),
    pub mm_drag: w11ui::minimap::Drag,
    /// Top of each top-level block in the preview, content coordinates: (source line, y).
    pub anchors: Vec<(usize, f32)>,
    /// Height of the preview content and of its view.
    pub preview_size: (f32, f32),
    /// Heights of the preview's top-level blocks, and what they were measured for.
    pub heights: std::collections::HashMap<u64, f32>,
    pub heights_key: u64,
    /// Content y of each heading in the preview.
    pub heading_y: Vec<f32>,
    /// Jump to this heading once the preview is laid out (`file.md#anchor`).
    pub pending_anchor: Option<String>,
    /// The start page is shown while this tab is empty and untouched.
    pub welcome: bool,
    /// Char index of the start of every line (for the editor), with the generation it is for.
    line_starts: (u64, Vec<usize>),
    /// When `text` last changed: a large text is parsed again (preview, outline, counts)
    /// only once typing has paused.
    pub last_edit: Option<std::time::Instant>,
    /// Large text: the lines of it in the editor, and our own undo (the editor's is lost each
    /// time the window moves).
    pub win: Option<crate::editor::Win>,
    pub undo: Vec<crate::editor::Edit>,
    pub redo: Vec<crate::editor::Edit>,
}

/// Texts longer than this are edited through a window of lines, and their preview, outline
/// and counts follow only once typing pauses.
pub const LARGE: usize = 128 * 1024;
/// Pause in typing after which a large text is parsed again.
pub const SETTLE: std::time::Duration = std::time::Duration::from_millis(1500);

/// Write to a temp file, then rename over the target.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let res = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        // keep the permissions of the file we replace
        if let Ok(m) = std::fs::metadata(path) {
            let _ = std::fs::set_permissions(&tmp, m.permissions());
        }
        // a symlink stays a symlink: write to where it points
        let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        std::fs::rename(&tmp, &target)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "{:x}{:05x}{:x}{:x}",
        t.as_secs(),
        t.subsec_micros(),
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

/// Modification time of a file as (seconds, nanoseconds) since the epoch.
pub fn mtime(p: &Path) -> Option<(u64, u32)> {
    let t = std::fs::metadata(p).and_then(|m| m.modified()).ok()?;
    let d = t.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((d.as_secs(), d.subsec_nanos()))
}

fn hash(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// Is this a file the app opens as Markdown (by name)?
pub fn is_markdown(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "md" | "markdown" | "mdown" | "mkd" | "mkdn" | "mdwn" | "mdx" | "txt"
        )
    })
}

struct Decoded {
    text: String,
    crlf: bool,
    bom: bool,
}

fn decode(bytes: &[u8]) -> Decoded {
    let (bytes, bom) = match bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        Some(rest) => (rest, true),
        None => (bytes, false),
    };
    let text = String::from_utf8_lossy(bytes);
    let crlf = text.contains("\r\n");
    let text = if crlf {
        text.replace("\r\n", "\n")
    } else {
        text.into_owned()
    };
    Decoded { text, crlf, bom }
}

impl Doc {
    pub fn empty(untitled: usize) -> Self {
        let s = crate::settings::Settings::load();
        Doc {
            id: new_id(),
            path: None,
            text: String::new(),
            crlf: false,
            bom: false,
            modified: false,
            saved_hash: hash(""),
            generation: 1,
            untitled,
            mode: Mode::Split,
            outline: s.outline,
            status_bar: s.status_bar,
            zoom: s.zoom,
            disk_mtime: None,
            conflict: false,
            missing: false,
            parsed: None,
            cursor: (0, 0),
            preview_off: 0.0,
            editor_off: 0.0,
            preview_goto: None,
            outline_pick: None,
            editor_goto: None,
            mm_starts: (u64::MAX, vec![]),
            mm_drag: Default::default(),
            anchors: vec![],
            preview_size: (0.0, 0.0),
            heights: Default::default(),
            heights_key: 0,
            heading_y: vec![],
            pending_anchor: None,
            welcome: false,
            line_starts: (0, vec![]),
            last_edit: None,
            win: None,
            undo: vec![],
            redo: vec![],
        }
    }

    pub fn open(path: &Path, mode: Mode) -> std::io::Result<Self> {
        let bytes = std::fs::read(path)?;
        let d = decode(&bytes);
        let mut doc = Doc::empty(0);
        doc.path = Some(path.to_path_buf());
        doc.saved_hash = hash(&d.text);
        doc.text = d.text;
        doc.crlf = d.crlf;
        doc.bom = d.bom;
        doc.mode = mode;
        doc.disk_mtime = mtime(path);
        Ok(doc)
    }

    /// Read the file again (changed by another program). Scroll positions stay.
    pub fn reload(&mut self) -> std::io::Result<()> {
        let Some(p) = self.path.clone() else {
            return Ok(());
        };
        let bytes = std::fs::read(&p)?;
        let d = decode(&bytes);
        self.saved_hash = hash(&d.text);
        if self.text != d.text {
            self.text = d.text;
            self.generation += 1;
            let n = self.text.chars().count();
            self.cursor = (self.cursor.0.min(n), self.cursor.1.min(n));
        }
        self.crlf = d.crlf;
        self.bom = d.bom;
        self.modified = false;
        self.conflict = false;
        self.missing = false;
        self.disk_mtime = mtime(&p);
        Ok(())
    }

    pub fn save_to(&mut self, path: &Path) -> std::io::Result<()> {
        let mut out = String::with_capacity(self.text.len() + 3);
        if self.bom {
            out.push('\u{feff}');
        }
        if self.crlf {
            out.push_str(&self.text.replace('\n', "\r\n"));
        } else {
            out.push_str(&self.text);
        }
        write_atomic(path, out.as_bytes())?;
        self.path = Some(path.to_path_buf());
        self.saved_hash = hash(&self.text);
        self.modified = false;
        self.conflict = false;
        self.missing = false;
        self.disk_mtime = mtime(path);
        Ok(())
    }

    /// Call after `text` was changed.
    pub fn edited(&mut self) {
        self.generation += 1;
        self.last_edit = Some(std::time::Instant::now());
        self.modified = hash(&self.text) != self.saved_hash;
    }

    /// A new, empty, untouched tab (replaced when a file is opened).
    pub fn is_pristine(&self) -> bool {
        self.path.is_none() && self.text.is_empty()
    }

    pub fn title(&self) -> String {
        match &self.path {
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.display().to_string()),
            None if self.untitled > 1 => tr!("doc.untitled_n", n = self.untitled),
            None => tr!("doc.untitled"),
        }
    }

    /// Folder that relative links and images are resolved against.
    pub fn base_dir(&self) -> Option<PathBuf> {
        self.path
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf))
    }

    /// Parsed Markdown, cached until the text changes.
    pub fn parsed(&mut self) -> Rc<Parsed> {
        match &self.parsed {
            Some((g, p)) if *g == self.generation => p.clone(),
            // a large text while it is being typed: the last parse, until typing pauses
            Some((_, p)) if !self.settled() => p.clone(),
            _ => {
                let p = Rc::new(crate::md::parse(&self.text));
                self.parsed = Some((self.generation, p.clone()));
                p
            }
        }
    }

    /// Not typing in a large text: what follows the text (preview, outline, counts, minimap)
    /// can be brought up to date. Else the time left until it can.
    pub fn settled(&self) -> bool {
        self.wait().is_none()
    }

    pub fn wait(&self) -> Option<std::time::Duration> {
        if self.text.len() <= LARGE {
            return None;
        }
        let e = self.last_edit?.elapsed();
        (e < SETTLE).then(|| SETTLE - e)
    }

    /// Char index where each line starts.
    pub fn line_starts(&mut self) -> &[usize] {
        if self.line_starts.0 != self.generation {
            let b = self.text.as_bytes();
            let mut v = vec![0];
            let (mut at, mut chars) = (0, 0);
            for nl in memchr::memchr_iter(b'\n', b) {
                chars += count_chars_bytes(&b[at..=nl]);
                at = nl + 1;
                v.push(chars);
            }
            self.line_starts = (self.generation, v);
        }
        &self.line_starts.1
    }

    /// 0-based line of a char index.
    pub fn line_of_char(&mut self, c: usize) -> usize {
        let ls = self.line_starts();
        ls.partition_point(|&s| s <= c).saturating_sub(1)
    }

    pub fn surrounding(&self) -> w11ui::textinput::Surrounding {
        w11ui::textinput::Surrounding::new(&self.text, self.cursor.0, self.cursor.1)
    }
}

/// Chars in `b` (UTF-8), 8 bytes at a time.
pub fn count_chars_bytes(b: &[u8]) -> usize {
    // a continuation byte is 10xxxxxx (bit 7 set, bit 6 clear)
    const HI: u64 = 0x8080_8080_8080_8080;
    let mut chunks = b.chunks_exact(8);
    let mut cont = 0usize;
    for c in &mut chunks {
        let w = u64::from_le_bytes(c.try_into().unwrap());
        cont += (w & !(w << 1) & HI).count_ones() as usize;
    }
    cont += chunks.remainder().iter().filter(|&&x| x & 0xC0 == 0x80).count();
    b.len() - cont
}

/// Byte offset of char index `c` in `s`.
pub fn byte_of(s: &str, c: usize) -> usize {
    const BLOCK: usize = 4096;
    let b = s.as_bytes();
    let (mut at, mut left) = (0, c);
    while at + BLOCK <= b.len() {
        let n = count_chars_bytes(&b[at..at + BLOCK]);
        if n > left {
            break;
        }
        left -= n;
        at += BLOCK;
    }
    // the block may start inside a character counted in the block before: step back to its
    // start, which then comes first again
    if !s.is_char_boundary(at) {
        while !s.is_char_boundary(at) {
            at -= 1;
        }
        left += 1;
    }
    s[at..].char_indices().nth(left).map_or(s.len(), |(i, _)| at + i)
}

/// Char index of byte offset `b` in `s`.
pub fn char_of(s: &str, b: usize) -> usize {
    count_chars_bytes(&s.as_bytes()[..b.min(s.len())])
}

#[cfg(test)]
mod count_tests {
    use super::*;

    #[test]
    fn byte_of_and_char_of_match_the_slow_way() {
        let s: String = (0..3000).map(|i| format!("dòng {i} {}\n", "é😀".repeat(i % 7))).collect();
        for c in (0..s.chars().count() + 3).step_by(97) {
            assert_eq!(byte_of(&s, c), s.char_indices().nth(c).map_or(s.len(), |(b, _)| b), "{c}");
        }
        for (b, _) in s.char_indices().step_by(89) {
            assert_eq!(char_of(&s, b), s[..b].chars().count());
        }
        let mut d = Doc::empty(1);
        d.text = s.clone();
        let slow: Vec<usize> = std::iter::once(0)
            .chain(s.chars().enumerate().filter(|(_, c)| *c == '\n').map(|(i, _)| i + 1))
            .collect();
        assert_eq!(d.line_starts(), &slow[..]);
    }
}
