//! Tabs of each window, kept between runs, and tabs handed from one window to another.
//!
//! Every window writes its tabs to `$XDG_DATA_HOME/wmarkdown/session/<id>.json` and holds
//! `<id>.lock` (flock) while it runs. A window that starts normally takes over the sessions
//! whose lock is free (windows closed or crashed): their tabs come back. Unsaved text is kept
//! too, so a crash loses nothing; a window closed with "Don't save" writes only the files.
//!
//! A tab dragged to another window, or torn off into a new one, travels as a JSON file in
//! `$XDG_RUNTIME_DIR/wmarkdown/tabs/`.

use std::fs;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::doc::{Doc, Mode, new_id, write_atomic};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct TabRec {
    pub path: Option<PathBuf>,
    pub mode: Mode,
    #[serde(default)]
    pub preview_off: f32,
    #[serde(default)]
    pub editor_off: f32,
    #[serde(default)]
    pub cursor: [usize; 2],
    /// Text that is not on disk (untitled or unsaved).
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub untitled: usize,
    #[serde(default)]
    pub crlf: bool,
    #[serde(default)]
    pub bom: bool,
}

#[derive(Serialize, Deserialize, Default, Debug)]
pub struct SessionFile {
    pub active: usize,
    pub tabs: Vec<TabRec>,
}

/// Record of a tab. `keep_changes`: include unsaved text.
pub fn record(d: &Doc, keep_changes: bool) -> Option<TabRec> {
    let text = (keep_changes && (d.modified || (d.path.is_none() && !d.text.is_empty())))
        .then(|| d.text.clone());
    if d.path.is_none() && text.is_none() {
        return None;
    }
    Some(TabRec {
        path: d.path.clone(),
        mode: d.mode,
        preview_off: d.preview_off,
        editor_off: d.editor_off,
        cursor: [d.cursor.0, d.cursor.1],
        text,
        untitled: d.untitled,
        crlf: d.crlf,
        bom: d.bom,
    })
}

/// Rebuild a tab. `None` if its file is gone and there is no text of its own.
pub fn restore(r: &TabRec) -> Option<Doc> {
    let mut d = match (&r.text, &r.path) {
        (Some(text), path) => {
            let mut d = match path {
                Some(p) => Doc::open(p, r.mode).unwrap_or_else(|_| {
                    let mut d = Doc::empty(0);
                    d.path = Some(p.clone());
                    d.missing = true;
                    d
                }),
                None => Doc::empty(r.untitled.max(1)),
            };
            if d.text != *text {
                d.text = text.clone();
                d.edited();
            }
            d.crlf = r.crlf;
            d.bom = r.bom;
            d
        }
        (None, Some(p)) => Doc::open(p, r.mode).ok()?,
        (None, None) => return None,
    };
    d.mode = r.mode;
    d.untitled = if d.path.is_none() {
        r.untitled.max(1)
    } else {
        0
    };
    let n = d.text.chars().count();
    d.cursor = (r.cursor[0].min(n), r.cursor[1].min(n));
    d.preview_off = r.preview_off;
    d.editor_off = r.editor_off;
    d.preview_goto = Some(r.preview_off);
    d.editor_goto = Some(r.editor_off);
    Some(d)
}

// ---------------------------------------------------------------------------------------------

struct Lock {
    file: fs::File,
}

impl Lock {
    fn try_take(path: &Path) -> Option<Lock> {
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
            .ok()?;
        // SAFETY: plain flock on an fd we own.
        let r = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        (r == 0).then_some(Lock { file })
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: as above.
        unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
    }
}

fn base_dir() -> PathBuf {
    w11ui::xdg::data_home().join(crate::APP_ID).join("session")
}

pub struct Session {
    json: PathBuf,
    lock_path: PathBuf,
    _lock: Lock,
    /// Sessions taken over at start-up: deleted once ours is written.
    adopted: Vec<(PathBuf, PathBuf, Lock)>,
}

impl Session {
    /// This window's session; with `adopt`, also the tabs of the sessions no window holds.
    pub fn start(adopt: bool) -> std::io::Result<(Session, SessionFile)> {
        let base = base_dir();
        fs::create_dir_all(&base)?;
        let mut found = SessionFile::default();
        let mut adopted = vec![];
        if adopt {
            let mut files: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(&base)?
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "json"))
                .map(|p| {
                    (
                        fs::metadata(&p)
                            .and_then(|m| m.modified())
                            .unwrap_or(std::time::UNIX_EPOCH),
                        p,
                    )
                })
                .collect();
            // oldest first: the window closed last ends up last, its active tab active
            files.sort();
            for (_, json) in files {
                let lock_path = json.with_extension("lock");
                let Some(lock) = Lock::try_take(&lock_path) else {
                    continue;
                };
                if let Some(f) = fs::read(&json)
                    .ok()
                    .and_then(|b| serde_json::from_slice::<SessionFile>(&b).ok())
                {
                    if !f.tabs.is_empty() {
                        found.active = found.tabs.len() + f.active.min(f.tabs.len() - 1);
                    }
                    found.tabs.extend(f.tabs);
                }
                adopted.push((json, lock_path, lock));
            }
        }
        let id = new_id();
        let json = base.join(format!("{id}.json"));
        let lock_path = base.join(format!("{id}.lock"));
        let lock = Lock::try_take(&lock_path)
            .ok_or_else(|| std::io::Error::other("cannot lock the session"))?;
        Ok((
            Session {
                json,
                lock_path,
                _lock: lock,
                adopted,
            },
            found,
        ))
    }

    pub fn save(&mut self, f: &SessionFile) {
        if let Ok(s) = serde_json::to_string_pretty(f) {
            if let Err(e) = write_atomic(&self.json, s.as_bytes()) {
                eprintln!("session: {e}");
                return;
            }
        }
        for (json, lock_path, lock) in self.adopted.drain(..) {
            let _ = fs::remove_file(json);
            let _ = fs::remove_file(lock_path);
            drop(lock);
        }
    }

    /// Nothing to remember (a window torn off and emptied, …).
    pub fn remove(&mut self) {
        let _ = fs::remove_file(&self.json);
        let _ = fs::remove_file(&self.lock_path);
    }
}

// ---------------------------------------------------------------------------------------------
// Tabs moving between windows

fn tabs_dir() -> PathBuf {
    w11ui::instance::dir(crate::APP_ID).join("tabs")
}

/// Write a tab (with its unsaved text) for another window to take.
pub fn export_tab(d: &Doc) -> std::io::Result<PathBuf> {
    let dir = tabs_dir();
    fs::create_dir_all(&dir)?;
    let mut rec = record(d, true).unwrap_or(TabRec {
        path: None,
        mode: d.mode,
        preview_off: 0.0,
        editor_off: 0.0,
        cursor: [0, 0],
        text: Some(String::new()),
        untitled: d.untitled,
        crlf: false,
        bom: false,
    });
    if rec.path.is_none() && rec.text.is_none() {
        rec.text = Some(String::new());
    }
    let p = dir.join(format!("{}.json", new_id()));
    write_atomic(&p, serde_json::to_string(&rec)?.as_bytes())?;
    Ok(p)
}

fn ours(p: &Path) -> bool {
    p.parent() == Some(tabs_dir().as_path())
}

/// Read a tab written by [`export_tab`] (the file stays until [`discard`]).
pub fn take_tab(p: &Path) -> Option<Doc> {
    if !ours(p) {
        return None;
    }
    let rec: TabRec = serde_json::from_slice(&fs::read(p).ok()?).ok()?;
    let mut d = restore(&rec)?;
    if d.path.is_none() && d.text.is_empty() {
        d.modified = false;
    }
    Some(d)
}

pub fn discard(p: &Path) {
    if ours(p) {
        let _ = fs::remove_file(p);
    }
}
