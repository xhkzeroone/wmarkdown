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
    pub heights: Vec<f32>,
    pub heights_key: u64,
    /// Content y of each heading in the preview.
    pub heading_y: Vec<f32>,
    /// Jump to this heading once the preview is laid out (`file.md#anchor`).
    pub pending_anchor: Option<String>,
    /// The start page is shown while this tab is empty and untouched.
    pub welcome: bool,
    /// Char index of the start of every line (for the editor), with the generation it is for.
    line_starts: (u64, Vec<usize>),
}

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
            heights: vec![],
            heights_key: 0,
            heading_y: vec![],
            pending_anchor: None,
            welcome: false,
            line_starts: (0, vec![]),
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
            _ => {
                let p = Rc::new(crate::md::parse(&self.text));
                self.parsed = Some((self.generation, p.clone()));
                p
            }
        }
    }

    /// Char index where each line starts.
    pub fn line_starts(&mut self) -> &[usize] {
        if self.line_starts.0 != self.generation {
            let mut v = vec![0];
            for (i, c) in self.text.chars().enumerate() {
                if c == '\n' {
                    v.push(i + 1);
                }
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

/// Byte offset of char index `c` in `s`.
pub fn byte_of(s: &str, c: usize) -> usize {
    s.char_indices().nth(c).map_or(s.len(), |(b, _)| b)
}

/// Char index of byte offset `b` in `s`.
pub fn char_of(s: &str, b: usize) -> usize {
    s[..b.min(s.len())].chars().count()
}
