//! The window: tabs in the title bar, view / edit / split, outline, find, dialogs.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::{
    Align, Color32, Event, FontId, Id, Key, KeyboardShortcut, Modifiers, Pos2, Rect,
    RichText, Sense, Ui, vec2,
};
use w11ui::dnd::{Dnd, DndEvent};
use w11ui::icons::{self, Icon};
use w11ui::instance::Instance;
use w11ui::tabdrag::{Outcome, TabDrag};
use w11ui::tabs::{TabEvent, TabIcon};
use w11ui::textinput::TextInput;
use w11ui::{GlobalMenu, ctxmenu};

use crate::Start;
use crate::dialogs;
use crate::doc::{self, Doc, Mode, byte_of, char_of};
use crate::editor;
use crate::menu::{self, Action, Entry, MenuState};
use crate::render::{self, Renderer};
use crate::session::{self, Session, SessionFile};
use crate::settings::{self, Settings};

const TAB_MIME: &str = "application/x-wmarkdown-tab";

#[derive(Default)]
struct FindBox {
    open: bool,
    query: String,
    focus: bool,
    /// Current hit in the preview.
    current: usize,
    /// Hits found by the last frame.
    matches: usize,
    /// Scroll the preview to the current hit once it is drawn.
    reveal: bool,
    not_found: bool,
}

#[derive(Clone, PartialEq)]
enum Prompt {
    /// Unsaved tab (by id) is being closed.
    Tab(String),
    /// The window is being closed with unsaved tabs.
    Window,
}

#[derive(Clone, Copy, PartialEq)]
enum Driver {
    None,
    Editor,
    Preview,
}

enum CtxKind {
    Preview {
        link: Option<String>,
        image: Option<PathBuf>,
    },
    Editor,
}

struct CtxMenu {
    pos: Pos2,
    kind: CtxKind,
    /// Opened this frame (the click that opened it is not a click outside).
    fresh: bool,
}

pub struct App {
    settings: Settings,
    docs: Vec<Doc>,
    active: usize,
    session: Option<Session>,
    session_dirty: bool,
    session_gen: u64,
    last_session_save: Instant,
    /// Tab file to delete once our session holds its tab (`--take`).
    taken: Option<PathBuf>,
    instance: Option<Instance>,
    menu: Option<GlobalMenu<Action>>,
    dnd: Option<Dnd>,
    tabdrag: TabDrag,
    /// File holding the copy of the tab being dragged: (tab id, file).
    export: Option<(String, PathBuf)>,
    ti: Option<TextInput>,
    first_frame: bool,
    inject: Vec<Event>,
    pending: Vec<Action>,
    find: FindBox,
    file_dlg: Option<dialogs::Pending>,
    /// Main window, for opening file dialogs as its child.
    window: Option<w11ui::filechooser::WindowRef>,
    prompt: Option<Prompt>,
    /// "Save all" while closing the window: continue with the next untitled tab.
    saving_for_close: bool,
    /// The window may close now.
    closing: bool,
    /// Unsaved changes were dropped ("Don't save"): not kept in the session either.
    discard_changes: bool,
    error: Option<String>,
    about: bool,
    toast: Option<(String, Instant)>,
    last_check: Instant,
    last_title: String,
    zoom_acc: f32,
    set_cursor: Option<(usize, usize)>,
    focus_editor: bool,
    scroll_to_cursor: bool,
    /// Select all was asked for (a large text goes into the editor whole).
    select_all: bool,
    editor_focused: bool,
    driver: Driver,
    last_ed_off: f32,
    last_pv_off: f32,
    /// Where the editor's lines sit (from lines to scroll offsets and back).
    ed_geo: Option<editor::Geo>,
    editor_rect: Rect,
    preview_rect: Rect,
    content_rect: Rect,
    hover_link: Option<String>,
    footnote_y: std::collections::HashMap<String, f32>,
    footref_y: std::collections::HashMap<String, f32>,
    ctx_menu: Option<CtxMenu>,
    pending_link: Option<String>,
    recent_checked: Instant,
    stats: (String, u64, usize),
    /// a PDF being printed: its file, the result
    pdf_job: Option<(PathBuf, std::sync::mpsc::Receiver<Result<(), String>>)>,
}

fn cmd() -> Modifiers {
    Modifiers::COMMAND
}

fn key_event(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// `/home/me/x/y.md` -> `~/x/y.md`.
fn tilde(p: &Path) -> String {
    let h = home();
    match p.strip_prefix(&h) {
        Ok(r) if h != Path::new("/") => format!("~/{}", r.display()),
        _ => p.display().to_string(),
    }
}

fn spawn_detached(cmd: &str, arg: &std::ffi::OsStr) {
    use std::os::unix::process::CommandExt;
    // the app that opens raises its window (activation token), also when it only adds a tab
    if cmd == "xdg-open" {
        let _ = w11ui::xdg::open_detached(arg);
        return;
    }
    let _ = std::process::Command::new(cmd)
        .arg(arg)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn();
}

fn spawn_self(args: &[&std::ffi::OsStr]) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe()?;
    std::process::Command::new(exe)
        .args(args)
        .process_group(0)
        .spawn()
        .map(|_| ())
}

/// Content y in the preview for a (fractional) source line, from the block anchors.
fn line_to_y(anchors: &[(usize, f32)], line: f32, end: (usize, f32)) -> f32 {
    if anchors.is_empty() {
        return 0.0;
    }
    let i = anchors.partition_point(|a| a.0 as f32 <= line);
    if i == 0 {
        return 0.0;
    }
    let (l0, y0) = anchors[i - 1];
    let (l1, y1) = anchors.get(i).copied().unwrap_or(end);
    if l1 <= l0 {
        return y0;
    }
    y0 + (y1 - y0) * ((line - l0 as f32) / (l1 - l0) as f32).clamp(0.0, 1.0)
}

/// Inverse of [`line_to_y`].
fn y_to_line(anchors: &[(usize, f32)], y: f32, end: (usize, f32)) -> f32 {
    if anchors.is_empty() {
        return 0.0;
    }
    let i = anchors.partition_point(|a| a.1 <= y);
    if i == 0 {
        return 0.0;
    }
    let (l0, y0) = anchors[i - 1];
    let (l1, y1) = anchors.get(i).copied().unwrap_or(end);
    if y1 <= y0 {
        return l0 as f32;
    }
    l0 as f32 + (l1 - l0) as f32 * ((y - y0) / (y1 - y0)).clamp(0.0, 1.0)
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        settings: Settings,
        files: Vec<PathBuf>,
        start: Start,
    ) -> Self {
        let ctx = &cc.egui_ctx;
        w11ui::style::install(ctx, &w11ui::style::Options::default());
        // Ctrl+= / Ctrl+- / Ctrl+0 zoom the document, not the whole window
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        crate::highlight::warm_up(ctx);
        let menu = match GlobalMenu::start(ctx) {
            Ok(m) => Some(m),
            Err(e) => {
                eprintln!("DBusMenu: {e}");
                None
            }
        };
        let (session, found) = match Session::start(matches!(start, Start::Restore)) {
            Ok((s, f)) => (Some(s), f),
            Err(e) => {
                eprintln!("session: {e}");
                (None, SessionFile::default())
            }
        };
        let instance = match Instance::listen(crate::APP_ID, ctx) {
            Ok(i) => Some(i),
            Err(e) => {
                eprintln!("instance: {e}");
                None
            }
        };
        let mut app = App {
            settings,
            docs: vec![],
            active: 0,
            session,
            session_dirty: true,
            session_gen: 0,
            last_session_save: Instant::now(),
            taken: None,
            instance,
            menu,
            dnd: None,
            tabdrag: TabDrag::new(TAB_MIME),
            export: None,
            ti: None,
            first_frame: true,
            inject: vec![],
            pending: vec![],
            find: FindBox::default(),
            file_dlg: None,
            window: None,
            prompt: None,
            saving_for_close: false,
            closing: false,
            discard_changes: false,
            error: None,
            about: false,
            toast: None,
            last_check: Instant::now(),
            last_title: String::new(),
            zoom_acc: 1.0,
            set_cursor: None,
            focus_editor: false,
            scroll_to_cursor: false,
            select_all: false,
            editor_focused: false,
            driver: Driver::None,
            last_ed_off: -1.0,
            last_pv_off: -1.0,
            ed_geo: None,
            editor_rect: Rect::NOTHING,
            preview_rect: Rect::NOTHING,
            content_rect: Rect::NOTHING,
            hover_link: None,
            footnote_y: Default::default(),
            footref_y: Default::default(),
            ctx_menu: None,
            pending_link: None,
            recent_checked: Instant::now(),
            stats: (String::new(), 0, 0),
            pdf_job: None,
        };
        // tabs of the last session (same file twice: one tab)
        for r in &found.tabs {
            if let Some(d) = session::restore(r) {
                if d.path.is_some() && !d.modified && app.docs.iter().any(|x| x.path == d.path) {
                    continue;
                }
                app.docs.push(d);
            }
        }
        app.active = found.active.min(app.docs.len().saturating_sub(1));
        if let Start::Take(p) = &start {
            if let Some(d) = session::take_tab(p) {
                app.docs.push(d);
                app.active = app.docs.len() - 1;
            }
            app.taken = Some(p.clone());
        }
        for f in &files {
            app.open_path(f);
        }
        if app.docs.is_empty() {
            let mut d = Doc::empty(1);
            d.welcome = true;
            d.mode = Mode::View;
            app.docs.push(d);
            app.active = 0;
        }
        // adopted sessions are deleted once ours holds their tabs
        app.save_session();
        if let Some(p) = app.taken.take() {
            session::discard(&p);
        }
        app
    }

    fn doc(&mut self) -> &mut Doc {
        &mut self.docs[self.active]
    }

    // -----------------------------------------------------------------------------------------
    // Session

    fn session_file(&self, keep_changes: bool) -> SessionFile {
        let mut f = SessionFile::default();
        for (i, d) in self.docs.iter().enumerate() {
            if let Some(r) = session::record(d, keep_changes) {
                if i == self.active {
                    f.active = f.tabs.len();
                }
                f.tabs.push(r);
            }
        }
        f
    }

    fn save_session(&mut self) {
        let f = self.session_file(!self.discard_changes);
        if let Some(s) = &mut self.session {
            s.save(&f);
        }
        self.session_dirty = false;
        self.session_gen = self.docs.iter().map(|d| d.generation).sum();
        self.last_session_save = Instant::now();
    }

    /// The window goes: remember its tabs (or nothing, if there is nothing to remember).
    fn shutdown(&mut self) {
        let f = self.session_file(!self.discard_changes);
        if let Some(s) = &mut self.session {
            if f.tabs.is_empty() {
                s.remove();
            } else {
                s.save(&f);
            }
        }
        if let Some((_, p)) = self.export.take() {
            session::discard(&p);
        }
    }

    // -----------------------------------------------------------------------------------------
    // Tabs and files

    fn activate(&mut self, i: usize) {
        if i < self.docs.len() {
            if i != self.active {
                self.find.current = 0;
            }
            self.active = i;
            self.session_dirty = true;
            self.last_ed_off = -1.0;
            self.last_pv_off = -1.0;
            self.driver = Driver::None;
            self.ed_geo = None;
            let d = &self.docs[i];
            if d.mode.shows_editor() {
                self.set_cursor = Some(d.cursor);
                self.focus_editor = true;
            }
        }
    }

    fn next_untitled(&self) -> usize {
        self.docs
            .iter()
            .filter(|d| d.path.is_none())
            .map(|d| d.untitled)
            .max()
            .unwrap_or(0)
            + 1
    }

    /// "+" and Ctrl+T: the start page (open, new, recent files) in a new tab, last, every
    /// time. Opening a file or "New" there takes that tab.
    fn start_tab(&mut self) {
        let mut d = Doc::empty(self.next_untitled());
        d.welcome = true;
        d.mode = Mode::View;
        self.docs.push(d);
        let n = self.docs.len() - 1;
        self.activate(n);
    }

    /// Ctrl+N: an empty document at once.
    fn new_tab(&mut self) {
        let d = Doc::empty(self.next_untitled());
        // an untouched start page is replaced
        if self.docs[self.active].is_pristine() && self.docs[self.active].welcome {
            self.docs[self.active] = d;
            let a = self.active;
            self.activate(a);
        } else {
            self.docs.push(d);
            let n = self.docs.len() - 1;
            self.activate(n);
        }
        self.focus_editor = true;
    }

    fn open_path(&mut self, path: &Path) {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(i) = self
            .docs
            .iter()
            .position(|d| d.path.as_deref() == Some(path.as_path()))
        {
            self.activate(i);
            return;
        }
        if path.is_dir() {
            self.error = Some(tr!("err.is_dir", p = tilde(&path)));
            return;
        }
        match Doc::open(&path, self.settings.open_mode) {
            Ok(d) => {
                if self.docs.get(self.active).is_some_and(|d| d.is_pristine()) {
                    self.docs[self.active] = d;
                    let a = self.active;
                    self.activate(a);
                } else {
                    self.docs.push(d);
                    let n = self.docs.len() - 1;
                    self.activate(n);
                }
                self.settings.add_recent(&path);
            }
            Err(e) => self.error = Some(tr!("err.open", p = tilde(&path), e = e)),
        }
    }

    /// Close a tab; asks first when it has unsaved changes (unless `force`).
    fn close_tab(&mut self, ctx: &egui::Context, i: usize, force: bool) {
        if i >= self.docs.len() {
            return;
        }
        if !force && self.docs[i].modified {
            self.activate(i);
            self.prompt = Some(Prompt::Tab(self.docs[i].id.clone()));
            return;
        }
        self.docs.remove(i);
        if self.docs.is_empty() {
            // last tab: the window goes, like the other apps
            self.closing = true;
            self.shutdown();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            self.docs.push(Doc::empty(1));
            self.active = 0;
            return;
        }
        let a = if self.active > i || (self.active == i && self.active >= self.docs.len()) {
            self.active.saturating_sub(1)
        } else {
            self.active
        };
        self.active = usize::MAX;
        self.activate(a.min(self.docs.len() - 1));
        self.save_session();
    }

    fn remove_tab_quietly(&mut self, ctx: &egui::Context, i: usize) {
        self.docs.remove(i);
        if self.docs.is_empty() {
            self.closing = true;
            self.shutdown();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            self.docs.push(Doc::empty(1));
            self.active = 0;
            return;
        }
        let a = if self.active > i || (self.active == i && self.active >= self.docs.len()) {
            self.active.saturating_sub(1)
        } else {
            self.active
        };
        self.active = usize::MAX;
        self.activate(a.min(self.docs.len() - 1));
        self.save_session();
    }

    /// Tab dragged out to nowhere: a new window of its own.
    fn tear_off(&mut self, ctx: &egui::Context, i: usize, file: Option<PathBuf>) {
        if i >= self.docs.len() || self.docs.len() < 2 {
            if let Some(f) = file {
                session::discard(&f);
            }
            return;
        }
        let file = match file.map_or_else(|| session::export_tab(&self.docs[i]), Ok) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("tear off: {e}");
                return;
            }
        };
        if let Err(e) = spawn_self(&[crate::TAKE_ARG.as_ref(), file.as_os_str()]) {
            eprintln!("tear off: {e}");
            session::discard(&file);
            return;
        }
        self.remove_tab_quietly(ctx, i);
    }

    /// What to do after a step of dragging a tab (see `w11ui::tabdrag`).
    fn tab_outcome(&mut self, ctx: &egui::Context, o: Outcome) {
        let find = |docs: &[Doc], id: &str| docs.iter().position(|d| d.id == id);
        match o {
            Outcome::Received { at, payload } => {
                let file = PathBuf::from(payload);
                let Some(d) = session::take_tab(&file) else {
                    return;
                };
                if self.docs.len() == 1 && self.docs[0].is_pristine() {
                    self.docs.clear();
                }
                // the same file open here, unchanged: the incoming tab replaces it
                let mut at = at.min(self.docs.len());
                if let Some(p) = &d.path {
                    if let Some(j) = self
                        .docs
                        .iter()
                        .position(|x| x.path.as_ref() == Some(p) && !x.modified)
                    {
                        self.docs.remove(j);
                        if j < at {
                            at -= 1;
                        }
                    }
                }
                self.docs.insert(at, d);
                self.active = usize::MAX;
                self.activate(at);
                self.save_session();
                session::discard(&file);
            }
            Outcome::Reorder { id, to } => {
                if let Some(from) = find(&self.docs, &id) {
                    let to = w11ui::tabdrag::reorder_target(from, to, self.docs.len());
                    let d = self.docs.remove(from);
                    self.docs.insert(to, d);
                    self.active = usize::MAX;
                    self.activate(to);
                }
                if let Some((x, f)) = self.export.take() {
                    if x == id {
                        session::discard(&f);
                    }
                }
            }
            // another window has the tab now (with its unsaved text)
            Outcome::Gone { id } => {
                self.export = None;
                if let Some(i) = find(&self.docs, &id) {
                    self.remove_tab_quietly(ctx, i);
                }
            }
            Outcome::Detach { id, payload } => {
                self.export = None;
                if let Some(i) = find(&self.docs, &id) {
                    self.tear_off(ctx, i, payload.map(PathBuf::from));
                } else if let Some(p) = payload {
                    session::discard(Path::new(&p));
                }
            }
        }
    }

    /// Save tab `i`; `false` if it needs a file name first (the dialog is opened).
    fn save(&mut self, ctx: &egui::Context, i: usize, close_after: bool) -> bool {
        let Some(p) = self.docs[i].path.clone() else {
            self.save_as(ctx, i, close_after);
            return false;
        };
        match self.docs[i].save_to(&p) {
            Ok(()) => {
                self.settings.add_recent(&p);
                self.session_dirty = true;
                true
            }
            Err(e) => {
                self.error = Some(tr!("err.save", p = tilde(&p), e = e));
                false
            }
        }
    }

    fn save_as(&mut self, ctx: &egui::Context, i: usize, close: bool) {
        if self.file_dlg.is_some() {
            return;
        }
        let d = &self.docs[i];
        let start = match &d.path {
            Some(p) => p.clone(),
            None => {
                let dir = home().join("Documents");
                let dir = if dir.is_dir() { dir } else { home() };
                dir.join(format!("{}.md", d.title()))
            }
        };
        self.file_dlg = Some(dialogs::spawn(
            ctx,
            dialogs::Kind::SaveAs {
                id: d.id.clone(),
                close,
            },
            &start,
            &tr!("act.save_as"),
            self.window,
        ));
    }

    fn export_html(&mut self, ctx: &egui::Context) {
        if self.file_dlg.is_some() {
            return;
        }
        let d = &self.docs[self.active];
        let start = match &d.path {
            Some(p) => p.with_extension("html"),
            None => home().join(format!("{}.html", d.title())),
        };
        self.file_dlg = Some(dialogs::spawn(
            ctx,
            dialogs::Kind::Export(d.id.clone()),
            &start,
            &tr!("act.export_html"),
            self.window,
        ));
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        if self.file_dlg.is_some() {
            return;
        }
        let start = self.docs[self.active].base_dir().unwrap_or_else(home);
        self.file_dlg = Some(dialogs::spawn(
            ctx,
            dialogs::Kind::Open,
            &start,
            &tr!("act.open"),
            self.window,
        ));
    }

    fn poll_file_dialog(&mut self, ctx: &egui::Context) {
        let Some(p) = &mut self.file_dlg else { return };
        let Some(paths) = p.poll(ctx) else { return };
        let p = self.file_dlg.take().unwrap();
        match p.kind {
            dialogs::Kind::Open => {
                for f in paths {
                    self.open_path(&f);
                }
            }
            dialogs::Kind::SaveAs { id, close } => {
                let i = self.docs.iter().position(|d| d.id == id);
                match (paths.first(), i) {
                    (Some(f), Some(i)) => {
                        let f = if f.extension().is_none() {
                            f.with_extension("md")
                        } else {
                            f.clone()
                        };
                        match self.docs[i].save_to(&f) {
                            Ok(()) => {
                                self.settings.add_recent(&f);
                                self.session_dirty = true;
                                if close {
                                    self.close_tab(ctx, i, true);
                                }
                                if self.saving_for_close {
                                    self.continue_close(ctx);
                                }
                            }
                            Err(e) => {
                                self.saving_for_close = false;
                                self.error = Some(tr!("err.save", p = tilde(&f), e = e));
                            }
                        }
                    }
                    // cancelled: the window stays
                    _ => self.saving_for_close = false,
                }
            }
            dialogs::Kind::Export(id) => {
                if let (Some(f), Some(d)) = (paths.first(), self.docs.iter().find(|d| d.id == id)) {
                    let page = crate::export::html(&d.title(), &d.text, None);
                    match doc::write_atomic(f, page.as_bytes()) {
                        Ok(()) => {
                            self.toast = Some((tr!("toast.exported", p = tilde(f)), Instant::now()))
                        }
                        Err(e) => self.error = Some(tr!("err.save", p = tilde(f), e = e)),
                    }
                }
            }
            dialogs::Kind::ExportPdf(id) => {
                if let (Some(f), Some(d)) = (paths.first(), self.docs.iter().find(|d| d.id == id)) {
                    let f = if f.extension().is_none() {
                        f.with_extension("pdf")
                    } else {
                        f.clone()
                    };
                    let (title, text, base) = (d.title(), d.text.clone(), d.base_dir());
                    let (tx, rx) = std::sync::mpsc::channel();
                    let c = ctx.clone();
                    let out = f.clone();
                    std::thread::spawn(move || {
                        let _ = tx.send(crate::export::pdf(&title, &text, base.as_deref(), &out));
                        c.request_repaint();
                    });
                    self.pdf_job = Some((f.clone(), rx));
                    self.toast = Some((tr!("toast.exporting_pdf"), Instant::now()));
                }
            }
        }
    }

    /// The PDF printed on a thread: say where it went.
    fn poll_pdf(&mut self) {
        let Some((f, rx)) = &self.pdf_job else { return };
        let Ok(r) = rx.try_recv() else { return };
        let f = f.clone();
        self.pdf_job = None;
        match r {
            Ok(()) => self.toast = Some((tr!("toast.exported", p = tilde(&f)), Instant::now())),
            Err(e) => self.error = Some(tr!("err.save", p = tilde(&f), e = e)),
        }
    }

    fn export_pdf(&mut self, ctx: &egui::Context) {
        if self.file_dlg.is_some() || self.pdf_job.is_some() {
            return;
        }
        if !crate::export::pdf_available() {
            self.error = Some(tr!("err.pdf_tool"));
            return;
        }
        let d = &self.docs[self.active];
        let start = match &d.path {
            Some(p) => p.with_extension("pdf"),
            None => home().join(format!("{}.pdf", d.title())),
        };
        self.file_dlg = Some(dialogs::spawn(
            ctx,
            dialogs::Kind::ExportPdf(d.id.clone()),
            &start,
            &tr!("act.export_pdf"),
            self.window,
        ));
    }

    /// Closing the window after "Save": save what has a file, ask names for the rest.
    fn continue_close(&mut self, ctx: &egui::Context) {
        for i in 0..self.docs.len() {
            if self.docs[i].modified && self.docs[i].path.is_some() && !self.save(ctx, i, false) {
                self.saving_for_close = false;
                return;
            }
        }
        if let Some(i) = self.docs.iter().position(|d| d.modified) {
            self.saving_for_close = true;
            self.activate(i);
            self.save_as(ctx, i, false);
            return;
        }
        self.saving_for_close = false;
        self.closing = true;
        self.shutdown();
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Follow a link of the preview.
    fn follow_link(&mut self, link: &str) {
        if let Some(label) = link.strip_prefix(render::FOOT) {
            if let Some(y) = self.footnote_y.get(label) {
                self.doc().preview_goto = Some((y - 40.0).max(0.0));
            }
            return;
        }
        if let Some(label) = link.strip_prefix(render::BACK) {
            if let Some(y) = self.footref_y.get(label) {
                self.doc().preview_goto = Some((y - 120.0).max(0.0));
            }
            return;
        }
        if let Some(anchor) = link.strip_prefix('#') {
            self.goto_anchor(&render::percent_decode(anchor));
            return;
        }
        let lower = link.to_ascii_lowercase();
        let is_url = lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("mailto:")
            || lower.starts_with("ftp://")
            || lower.starts_with("tel:");
        if is_url {
            spawn_detached("xdg-open", link.as_ref());
            return;
        }
        let base = self.docs[self.active].base_dir();
        let (file, anchor) = match link.split_once('#') {
            Some((f, a)) => (f, Some(a.to_string())),
            None => (link, None),
        };
        match render::link_path(base.as_deref(), file) {
            Some(p) if p.exists() => {
                if doc::is_markdown(&p) && p.is_file() {
                    self.open_path(&p);
                    if let Some(a) = anchor {
                        self.doc().pending_anchor = Some(render::percent_decode(&a));
                    }
                } else {
                    spawn_detached("xdg-open", p.as_os_str());
                }
            }
            Some(p) => self.error = Some(tr!("err.link_missing", p = tilde(&p))),
            None => spawn_detached("xdg-open", link.as_ref()),
        }
    }

    fn goto_anchor(&mut self, anchor: &str) {
        let d = &mut self.docs[self.active];
        let parsed = d.parsed();
        if let Some(i) = parsed.heading_by_anchor(anchor) {
            self.goto_heading(i);
        }
    }

    /// Outline click / `#anchor`: bring a heading to the top of the preview and the editor.
    fn goto_heading(&mut self, i: usize) {
        let mode = self.docs[self.active].mode;
        let d = &mut self.docs[self.active];
        let parsed = d.parsed();
        let Some(h) = parsed.headings.get(i) else {
            return;
        };
        if mode.shows_preview() {
            if let Some(y) = d.heading_y.get(i) {
                d.preview_goto = Some((y - 12.0).max(0.0));
                d.outline_pick = Some((i, None));
            }
        }
        if mode.shows_editor() {
            let line = h.line;
            let c = d.line_starts().get(line).copied().unwrap_or(0);
            if let Some(g) = &self.ed_geo {
                let y = g.line_to_y(line as f32);
                d.editor_goto = Some((y - 8.0).max(0.0));
            }
            self.set_cursor = Some((c, c));
            self.focus_editor = mode == Mode::Edit;
        }
        // neither side follows the other for this jump
        self.driver = Driver::None;
        self.last_ed_off = -1.0;
        self.last_pv_off = -1.0;
    }

    fn set_mode(&mut self, m: Mode) {
        let d = &mut self.docs[self.active];
        if d.mode == m {
            return;
        }
        d.welcome = false;
        let was = d.mode;
        d.mode = m;
        // keep the place: the side that was shown leads
        if was.shows_preview() && !was.shows_editor() && m.shows_editor() {
            self.driver = Driver::Preview;
            self.last_pv_off = -1.0;
        } else {
            self.driver = Driver::Editor;
            self.last_ed_off = -1.0;
        }
        if m.shows_editor() {
            self.focus_editor = true;
            let c = d.cursor;
            self.set_cursor = Some(c);
        }
        self.session_dirty = true;
    }

    /// Wrap the editor's selection in Markdown markers (Bold, Italic, Code, Link).
    fn wrap_selection(&mut self, pre: &str, post: &str, placeholder: &str) {
        let d = &mut self.docs[self.active];
        if !d.mode.shows_editor() {
            return;
        }
        let (a, b) = (d.cursor.0.min(d.cursor.1), d.cursor.0.max(d.cursor.1));
        let (ba, bb) = (byte_of(&d.text, a), byte_of(&d.text, b));
        let sel = d.text[ba..bb].to_string();
        let inner = if sel.is_empty() {
            placeholder
        } else {
            sel.as_str()
        };
        let new = format!("{pre}{inner}{post}");
        d.text.replace_range(ba..bb, &new);
        d.edited();
        let start = a + pre.chars().count();
        let end = start + inner.chars().count();
        self.set_cursor = Some((end, start));
        self.focus_editor = true;
    }

    fn insert_link(&mut self) {
        let d = &mut self.docs[self.active];
        if !d.mode.shows_editor() {
            return;
        }
        let (a, b) = (d.cursor.0.min(d.cursor.1), d.cursor.0.max(d.cursor.1));
        let (ba, bb) = (byte_of(&d.text, a), byte_of(&d.text, b));
        let sel = d.text[ba..bb].to_string();
        let label = if sel.is_empty() {
            tr!("edit.link_text")
        } else {
            sel
        };
        let new = format!("[{label}](https://)");
        d.text.replace_range(ba..bb, &new);
        d.edited();
        // the URL is selected, ready to be typed over
        let s = a + label.chars().count() + 3;
        self.set_cursor = Some((s + "https://".len(), s));
        self.focus_editor = true;
    }

    fn toggle_task(&mut self, r: std::ops::Range<usize>) {
        let d = &mut self.docs[self.active];
        let Some(src) = d.text.get(r.clone()) else {
            return;
        };
        let Some(open) = src.find('[') else { return };
        let at = r.start + open + 1;
        let new = match d.text.get(at..at + 1) {
            Some(" ") => "x",
            Some("x") | Some("X") => " ",
            _ => return,
        };
        d.text.replace_range(at..at + 1, new);
        d.edited();
    }

    /// Zoom of this tab; kept as the zoom of the tabs opened next.
    fn set_zoom(&mut self, z: u32) {
        let z = z.clamp(30, 400);
        self.docs[self.active].zoom = z;
        self.settings.zoom = z;
        self.settings.save();
    }

    // -----------------------------------------------------------------------------------------
    // Find

    fn open_find(&mut self) {
        self.find.open = true;
        self.find.focus = true;
        let d = &self.docs[self.active];
        if d.mode.shows_editor() {
            let (a, b) = (d.cursor.0.min(d.cursor.1), d.cursor.0.max(d.cursor.1));
            let (ba, bb) = (byte_of(&d.text, a), byte_of(&d.text, b));
            let t = &d.text[ba..bb];
            if !t.is_empty() && t.len() < 200 && !t.contains('\n') {
                self.find.query = t.to_string();
            }
        }
    }

    /// Does find go through the source (selection in the editor) or the preview?
    fn find_in_editor(&self) -> bool {
        self.docs[self.active].mode.shows_editor()
    }

    fn find_step(&mut self, forward: bool) {
        if self.find.query.is_empty() {
            self.open_find();
            return;
        }
        if self.find_in_editor() {
            let q = self.find.query.to_lowercase();
            let d = &mut self.docs[self.active];
            let hits = render::find_ci(&d.text, &q);
            if hits.is_empty() {
                self.find.not_found = true;
                return;
            }
            self.find.not_found = false;
            let (a, b) = (d.cursor.0.min(d.cursor.1), d.cursor.0.max(d.cursor.1));
            let (ba, bb) = (byte_of(&d.text, a), byte_of(&d.text, b));
            let r = if forward {
                hits.iter()
                    .find(|h| h.start >= bb && !(h.start == ba && h.end == bb))
                    .or(hits.first())
            } else {
                hits.iter().rev().find(|h| h.end <= ba).or(hits.last())
            }
            .cloned()
            .unwrap();
            let s = char_of(&d.text, r.start);
            let e = s + d.text[r.clone()].chars().count();
            self.set_cursor = Some((e, s));
            self.scroll_to_cursor = true;
            self.driver = Driver::Editor;
        } else {
            let n = self.find.matches;
            if n == 0 {
                self.find.not_found = true;
                return;
            }
            self.find.not_found = false;
            self.find.current = if forward {
                (self.find.current + 1) % n
            } else {
                (self.find.current + n - 1) % n
            };
            self.find.reveal = true;
        }
    }

    // -----------------------------------------------------------------------------------------
    // Actions

    fn run(&mut self, ctx: &egui::Context, a: Action) {
        use Action::*;
        let ed = self.docs[self.active].mode.shows_editor();
        match a {
            NewTab => self.new_tab(),
            StartTab => self.start_tab(),
            NewWindow => {
                let _ = spawn_self(&[crate::NEW_WINDOW_ARG.as_ref()]);
            }
            Open => self.open_dialog(ctx),
            OpenRecent(i) => {
                if let Some(p) = self.settings.recent.get(i).cloned() {
                    self.open_path(&p);
                }
            }
            ClearRecent => self.settings.clear_recent(),
            Save => {
                let i = self.active;
                self.save(ctx, i, false);
            }
            SaveAs => {
                let i = self.active;
                self.save_as(ctx, i, false);
            }
            ExportHtml => self.export_html(ctx),
            ExportPdf => self.export_pdf(ctx),
            Reload => {
                let d = self.doc();
                if let Err(e) = d.reload() {
                    let p = d.path.clone().unwrap_or_default();
                    self.error = Some(tr!("err.open", p = tilde(&p), e = e));
                }
            }
            OpenFolder => {
                if let Some(dir) = self.docs[self.active].base_dir() {
                    spawn_detached("xdg-open", dir.as_os_str());
                }
            }
            CopyPath => {
                if let Some(p) = &self.docs[self.active].path {
                    ctx.copy_text(p.display().to_string());
                }
            }
            CloseTab => {
                let i = self.active;
                self.close_tab(ctx, i, false);
            }
            CloseWindow => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Undo | Redo | Cut | Paste | SelectAll if !ed => {}
            Undo => {
                self.focus_editor = true;
                self.inject.push(key_event(Key::Z, cmd()));
            }
            Redo => {
                self.focus_editor = true;
                self.inject.push(key_event(Key::Y, cmd()));
            }
            Cut => {
                self.focus_editor = true;
                self.inject.push(Event::Cut);
            }
            Copy => {
                if ed {
                    self.focus_editor = true;
                }
                self.inject.push(Event::Copy);
            }
            Paste => {
                self.focus_editor = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            SelectAll => {
                let n = doc::count_chars_bytes(self.docs[self.active].text.as_bytes());
                self.set_cursor = Some((n, 0));
                self.select_all = true;
                self.focus_editor = true;
            }
            Find => self.open_find(),
            FindNext => self.find_step(true),
            FindPrev => self.find_step(false),
            Bold => self.wrap_selection("**", "**", &tr!("edit.bold_text")),
            Italic => self.wrap_selection("*", "*", &tr!("edit.italic_text")),
            InlineCode => self.wrap_selection("`", "`", "code"),
            Link => self.insert_link(),
            SetMode(m) => self.set_mode(m),
            ToggleMode => {
                let m = if self.docs[self.active].mode == Mode::View {
                    Mode::Split
                } else {
                    Mode::View
                };
                self.set_mode(m);
            }
            // this tab only; the choice is kept for the tabs opened next
            ToggleOutline => {
                let d = &mut self.docs[self.active];
                d.outline = !d.outline;
                self.settings.outline = d.outline;
                self.settings.save();
            }
            ToggleStatusBar => {
                let d = &mut self.docs[self.active];
                d.status_bar = !d.status_bar;
                self.settings.status_bar = d.status_bar;
                self.settings.save();
            }
            ToggleMinimap => {
                self.settings.minimap = !self.settings.minimap;
                self.settings.save();
            }
            ZoomIn => self.set_zoom(settings::zoom_step(self.docs[self.active].zoom, true)),
            ZoomOut => self.set_zoom(settings::zoom_step(self.docs[self.active].zoom, false)),
            ZoomReset => self.set_zoom(100),
            SetLanguage(i) => {
                if let Some((code, _)) = w11ui::i18n::LANGUAGES.get(i) {
                    w11ui::i18n::set(code);
                    self.settings.language = code.to_string();
                    self.settings.save();
                }
            }
            About => self.about = true,
            NextTab => {
                let n = self.docs.len();
                let a = (self.active + 1) % n;
                self.activate(a);
            }
            PrevTab => {
                let n = self.docs.len();
                let a = (self.active + n - 1) % n;
                self.activate(a);
            }
        }
        ctx.request_repaint();
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        use Action::*;
        let c = cmd();
        let cs = Modifiers::COMMAND | Modifiers::SHIFT;
        let ed = self.docs[self.active].mode.shows_editor();
        // the more specific ones first: Ctrl+N would also match Ctrl+Shift+N
        let mut list: Vec<(Modifiers, Key, Action)> = vec![
            (cs, Key::N, NewWindow),
            (cs, Key::S, SaveAs),
            (cs, Key::E, ExportHtml),
            (cs, Key::P, ExportPdf),
            (cs, Key::W, CloseWindow),
            (cs, Key::O, ToggleOutline),
            (cs, Key::Tab, PrevTab),
            (Modifiers::SHIFT, Key::F3, FindPrev),
            (c, Key::N, NewTab),
            (c, Key::T, StartTab),
            (c, Key::O, Open),
            (c, Key::S, Save),
            (c, Key::W, CloseTab),
            (c, Key::F, Find),
            (c, Key::E, ToggleMode),
            (c, Key::Num1, SetMode(Mode::View)),
            (c, Key::Num2, SetMode(Mode::Edit)),
            (c, Key::Num3, SetMode(Mode::Split)),
            (c, Key::Plus, ZoomIn),
            (c, Key::Equals, ZoomIn),
            (c, Key::Minus, ZoomOut),
            (c, Key::Num0, ZoomReset),
            (c, Key::Tab, NextTab),
            (c, Key::PageDown, NextTab),
            (c, Key::PageUp, PrevTab),
            (Modifiers::NONE, Key::F3, FindNext),
            (Modifiers::NONE, Key::F5, Reload),
        ];
        if ed {
            list.splice(
                0..0,
                [
                    (cs, Key::C, InlineCode),
                    (c, Key::B, Bold),
                    (c, Key::I, Italic),
                    (c, Key::K, Link),
                ],
            );
        }
        let mut out = vec![];
        ctx.input_mut(|i| {
            for (m, k, a) in &list {
                if i.consume_shortcut(&KeyboardShortcut::new(*m, *k)) {
                    out.push(*a);
                }
            }
        });
        // Ctrl + mouse wheel
        // over a diagram it zooms the diagram (render.rs)
        let over_diagram = ctx.data_mut(|d| {
            d.remove_temp::<bool>(Id::unique(render::DIAGRAM_HOVER))
                .unwrap_or(false)
        });
        let z = ctx.input(|i| {
            if i.modifiers.command && !over_diagram {
                i.zoom_delta()
            } else {
                1.0
            }
        });
        if z != 1.0 {
            self.zoom_acc *= z;
            if self.zoom_acc > 1.08 {
                out.push(ZoomIn);
                self.zoom_acc = 1.0;
            } else if self.zoom_acc < 1.0 / 1.08 {
                out.push(ZoomOut);
                self.zoom_acc = 1.0;
            }
        }
        self.pending.extend(out);
    }

    fn menu_state(&self) -> MenuState {
        let d = &self.docs[self.active];
        MenuState {
            mode: d.mode,
            outline: d.outline,
            status_bar: d.status_bar,
            minimap: self.settings.minimap,
            has_path: d.path.is_some(),
            recent: self.settings.recent.iter().map(|p| tilde(p)).collect(),
            lang: w11ui::i18n::current(),
        }
    }

    /// Files changed by other programs: reload the unchanged tabs, flag the others.
    fn check_files(&mut self, ctx: &egui::Context) {
        if self.last_check.elapsed() < Duration::from_millis(800) {
            return;
        }
        self.last_check = Instant::now();
        for d in &mut self.docs {
            let Some(p) = d.path.clone() else { continue };
            let now = doc::mtime(&p);
            if now == d.disk_mtime {
                continue;
            }
            match now {
                None => d.missing = true,
                Some(_) if d.modified => {
                    d.conflict = true;
                    d.missing = false;
                    d.disk_mtime = now;
                }
                Some(_) => {
                    if d.reload().is_err() {
                        d.missing = true;
                    }
                }
            }
            ctx.request_repaint();
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Frame

impl eframe::App for App {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(d) = &mut self.dnd {
            d.fix_input(raw);
        }
        if let Some(t) = &mut self.ti {
            t.inject(raw);
        }
        raw.events.append(&mut self.inject);
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        if let Some(w) = self.docs.get(self.active).and_then(|d| d.wait()) {
            ui.ctx().request_repaint_after(w + Duration::from_millis(20));
        }
        let ctx = ui.ctx().clone();
        if self.first_frame {
            self.first_frame = false;
            match Dnd::new(frame, &ctx) {
                Ok(d) => self.dnd = Some(d),
                Err(e) => eprintln!("{e}"),
            }
            match TextInput::new(frame, &ctx) {
                Ok(t) => self.ti = Some(t),
                Err(e) => eprintln!("{e} (using winit's input method support)"),
            }
        }
        if let Some(m) = &mut self.menu {
            m.attach(frame);
            self.pending.extend(m.poll());
        }
        w11ui::sysconf::poll(&ctx);

        // files from a later `wmd FILE…`
        let mut raise = false;
        if let Some(inst) = &mut self.instance {
            inst.set_focused(ctx.input(|i| i.focused));
            // open one of these again: it comes to this window
            inst.set_open(self.docs.iter().filter_map(|d| d.path.as_deref()));
            for args in inst.poll_raise(&ctx, frame) {
                raise = true;
                for a in args {
                    self.open_path(Path::new(&a));
                }
            }
        }
        if raise {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
        }

        // closing (title bar button, Alt+F4, Ctrl+Shift+W, logout)
        if ctx.input(|i| i.viewport().close_requested()) && !self.closing {
            if self.docs.iter().any(|d| d.modified) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.prompt = Some(Prompt::Window);
            } else {
                self.closing = true;
                self.shutdown();
            }
        }

        let modal = self.prompt.is_some() || self.error.is_some() || self.about;
        if !modal {
            self.shortcuts(&ctx);
        }
        self.handle_drops(&ctx);
        self.window = w11ui::filechooser::WindowRef::from_frame(frame);
        self.poll_file_dialog(&ctx);
        self.poll_pdf();
        for a in std::mem::take(&mut self.pending) {
            self.run(&ctx, a);
        }
        self.active = self.active.min(self.docs.len() - 1);
        self.check_files(&ctx);
        ctx.request_repaint_after(Duration::from_millis(1000));

        let mut out: Vec<Action> = vec![];
        self.title_bar(ui);
        let menus = menu::build(&self.menu_state());
        self.tool_bar(ui, &menus, &mut out);
        if self.docs[self.active].status_bar {
            self.status_bar(ui);
        }
        let show_outline = self.docs[self.active].outline && !self.docs[self.active].welcome;
        if show_outline {
            self.outline(ui);
        }
        let r = egui::CentralPanel::default()
            .frame(
                egui::Frame::new().fill(
                    ui.visuals()
                        .extreme_bg_color
                        .lerp_to_gamma(ui.visuals().panel_fill, 0.35),
                ),
            )
            .show(ui, |ui| self.content(ui));
        self.content_rect = r.response.rect;
        self.find_box(&ctx);
        self.context_menu(&ctx);
        self.dialogs(&ctx);
        self.pending.extend(out);

        if let Some(m) = &mut self.menu {
            m.set(menu::global(&menus));
        }

        // session: on structure changes, and every few seconds while text changes
        let total_gen: u64 = self.docs.iter().map(|d| d.generation).sum();
        if !self.closing
            && (self.session_dirty
                || (total_gen != self.session_gen
                    && self.last_session_save.elapsed() > Duration::from_secs(5)))
        {
            self.save_session();
        }
        if total_gen != self.session_gen {
            ctx.request_repaint_after(Duration::from_secs(5));
        }

        // input method: what is around the cursor (after every TextEdit)
        if let Some(t) = &mut self.ti {
            let s = self.editor_focused.then(|| {
                let d = &self.docs[self.active];
                match d.win.as_ref().filter(|w| w.synced == d.generation && !w.parked) {
                    Some(w) => w.surrounding(d.cursor),
                    None => d.surrounding(),
                }
            });
            t.update(&ctx, s, self.editor_focused);
        }

        w11ui::chrome::window_frame(ui);
        let title = tr!("app.title", name = self.docs[self.active].title());
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }
        if !self.pending.is_empty() || !self.inject.is_empty() {
            ctx.request_repaint();
        }
    }
}

impl App {
    fn handle_drops(&mut self, ctx: &egui::Context) {
        let mut paths: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        let events = match &mut self.dnd {
            Some(d) => {
                self.tabdrag.accept(ctx, d);
                d.poll()
            }
            None => vec![],
        };
        for ev in events {
            match self.tabdrag.event(ctx, ev) {
                Ok(Some(o)) => self.tab_outcome(ctx, o),
                Ok(None) => {}
                Err(DndEvent::Drop { paths: p, .. }) => paths.extend(p),
                Err(_) => {}
            }
        }
        let docs = &self.docs;
        let mut made = None;
        let out = self.tabdrag.tick(ctx, self.dnd.as_mut(), |id| {
            let d = docs.iter().find(|d| d.id == id)?;
            match session::export_tab(d) {
                Ok(f) => {
                    let s = f.to_string_lossy().into_owned();
                    made = Some((id.to_owned(), f));
                    Some(s)
                }
                Err(e) => {
                    eprintln!("tab drag: {e}");
                    None
                }
            }
        });
        if made.is_some() {
            self.export = made;
        }
        if let Some(o) = out {
            self.tab_outcome(ctx, o);
        }
        for p in paths {
            if p.is_file() {
                self.open_path(&p);
            }
        }
    }

    fn title_bar(&mut self, ui: &mut Ui) {
        let titles: Vec<(String, Option<String>, bool)> = self
            .docs
            .iter()
            .map(|d| {
                (
                    if d.welcome && d.is_pristine() {
                        tr!("tab.start")
                    } else {
                        d.title()
                    },
                    d.path.as_ref().map(|p| tilde(p)),
                    d.modified,
                )
            })
            .collect();
        let strip = w11ui::chrome::title_bar(ui, "titlebar", |ui| {
            let tabs: Vec<w11ui::tabs::Tab<'_>> = titles
                .iter()
                .map(|(t, tip, m)| w11ui::tabs::Tab {
                    title: t,
                    tooltip: tip.as_deref(),
                    icon: TabIcon::File(icons::FileKind::Document, "md".into()),
                    modified: *m,
                })
                .collect();
            w11ui::tabs::tab_strip_ex(ui, &tabs, self.active, 80.0, self.tabdrag.drop_x())
        });
        let ctx = ui.ctx().clone();
        self.tabdrag.after_strip(&ctx, &strip, self.dnd.is_some());
        for ev in strip.events {
            match ev {
                TabEvent::Select(i) => {
                    if i != self.active {
                        self.activate(i);
                    }
                }
                TabEvent::Close(i) => self.close_tab(&ctx, i, false),
                TabEvent::New => self.start_tab(),
                TabEvent::Move(from, to) => {
                    if from < self.docs.len() && to < self.docs.len() {
                        let d = self.docs.remove(from);
                        self.docs.insert(to, d);
                        self.active = to;
                        self.session_dirty = true;
                    }
                }
                TabEvent::DragOut(i) => {
                    if let Some(id) = self.docs.get(i).map(|d| d.id.clone()) {
                        if let Some(o) = self.tabdrag.begin(&ctx, self.dnd.as_ref(), id) {
                            self.tab_outcome(&ctx, o);
                        }
                    }
                }
            }
        }
    }

    /// Menu bar (unless Plasma's Global Menu shows it) and, on the right, view mode and outline.
    fn tool_bar(&mut self, ui: &mut Ui, menus: &[(String, Vec<Entry>)], out: &mut Vec<Action>) {
        let global = self.menu.as_ref().is_some_and(|m| m.is_shown());
        let mode = self.docs[self.active].mode;
        let welcome = self.docs[self.active].welcome;
        let outline = self.docs[self.active].outline;
        // Toolbar: 36 high, 12 at both ends (no sidebar beside it). The right side is drawn
        // first, right to left; the menu bar gets what is left, so it can never run under it.
        egui::Panel::top("toolbar")
            .exact_size(w11ui::tokens::TOOLBAR_H)
            .frame(
                egui::Frame::new()
                    .fill(ui.visuals().panel_fill)
                    .inner_margin(w11ui::tokens::margin_bar_single()),
            )
            .show_separator_line(true)
            .show(ui, |ui| {
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    // on the start page the commands stay where they are, dimmed (like Photos)
                    ui.add_enabled_ui(!welcome, |ui| {
                        ui.spacing_mut().item_spacing.x = w11ui::tokens::SPACE_2;
                        let r = icons::button(
                            ui,
                            Icon::ViewTree,
                            &tr!("act.outline"),
                            outline && !welcome,
                        );
                        if r.clicked() {
                            out.push(Action::ToggleOutline);
                        }
                        // 1 × 16 between the groups, 6 each side
                        ui.add_space(4.0);
                        w11ui::tokens::vsep(ui);
                        ui.add_space(4.0);
                        // segmented control: View | Edit | Split (drawn right to left)
                        for (m, label, keys) in [
                            (Mode::Split, tr!("mode.split"), "Ctrl+3"),
                            (Mode::Edit, tr!("mode.edit"), "Ctrl+2"),
                            (Mode::View, tr!("mode.view"), "Ctrl+1"),
                        ] {
                            if segment(ui, m, !welcome && mode == m)
                                .on_hover_text(format!("{label} ({keys})"))
                                .clicked()
                            {
                                out.push(Action::SetMode(m));
                            }
                        }
                    });
                    ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = w11ui::tokens::SPACE_8;
                        if !global {
                            egui::MenuBar::new().ui(ui, |ui| {
                                for (label, entries) in menus {
                                    ui.menu_button(label.replace('_', ""), |ui| {
                                        ctxmenu::begin(ui);
                                        entries_ui(ui, entries, out);
                                    });
                                }
                            });
                        }
                    });
                });
            });
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let zoom = self.docs[self.active].zoom;
        let d = &mut self.docs[self.active];
        // (a large text: counted again once typing pauses)
        if self.stats.0 != d.id || (self.stats.1 != d.generation && d.settled()) {
            let words = d
                .text
                .split_whitespace()
                .filter(|w| w.chars().any(char::is_alphanumeric))
                .count();
            self.stats = (d.id.clone(), d.generation, words);
        }
        let words = self.stats.2;
        let line_col = d.mode.shows_editor().then(|| {
            let c = d.cursor.0;
            // a large text: from the editor's window (the whole text is not walked per key)
            if let Some(lc) = d.win.as_ref().filter(|w| w.synced == d.generation).and_then(|w| w.line_col(c)) {
                return lc;
            }
            let line = d.line_of_char(c);
            let start = d.line_starts()[line];
            (line + 1, c - start + 1)
        });
        let left = if let Some((t, at)) = &self.toast {
            if at.elapsed() < Duration::from_secs(4) {
                Some(t.clone())
            } else {
                None
            }
        } else {
            None
        };
        let left = left.or_else(|| {
            self.hover_link.as_ref().map(|l| {
                if l.starts_with(render::FOOT) || l.starts_with(render::BACK) {
                    tr!("status.footnote")
                } else {
                    l.clone()
                }
            })
        });
        let left = left.or_else(|| d.path.as_ref().map(|p| tilde(p)));
        let missing = d.missing;
        // StatusBar: 30 high, 12 in, small text, groups 12 apart with a 1 × 16 line
        w11ui::chrome::status_bar(ui, "status", |ui| {
            ui.spacing_mut().item_spacing.x = w11ui::tokens::SPACE_12;
            let small = |s: String| RichText::new(s).size(w11ui::tokens::TEXT_SMALL);
            if missing {
                let warn = w11ui::tokens::colors(ui.visuals()).warning;
                ui.label(small(tr!("status.missing")).color(warn));
            }
            if let Some(l) = left {
                ui.add(egui::Label::new(small(l)).truncate());
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let r = ui
                    .add(egui::Label::new(small(format!("{zoom}%"))).sense(Sense::click()))
                    .on_hover_text(tr!("act.zoom_reset"));
                if r.clicked() {
                    self.pending.push(Action::ZoomReset);
                }
                w11ui::tokens::vsep(ui);
                ui.label(small(tr!("status.words", n = words)));
                if let Some((l, c)) = line_col {
                    w11ui::tokens::vsep(ui);
                    ui.label(small(tr!("status.ln_col", l = l, c = c)));
                }
            });
        });
    }

    fn outline(&mut self, ui: &mut Ui) {
        let d = &mut self.docs[self.active];
        let parsed = d.parsed();
        let mode = d.mode;
        // the heading the reader is in
        let current = if mode.shows_preview() {
            // the heading just picked, until the preview leaves where the jump put it
            if let Some((i, at)) = d.outline_pick {
                match at {
                    None if d.preview_goto.is_none() => d.outline_pick = Some((i, Some(d.preview_off))),
                    Some(o) if (d.preview_off - o).abs() > 1.0 => d.outline_pick = None,
                    _ => {}
                }
            }
            let top = d.preview_off + 24.0;
            d.outline_pick
                .map(|p| p.0)
                .or_else(|| d.heading_y.iter().rposition(|y| *y <= top))
        } else {
            let line = d.line_of_char(d.cursor.0);
            parsed.headings.iter().rposition(|h| h.line <= line)
        };
        let mut go = None;
        egui::Panel::left("outline")
            .resizable(true)
            .default_size(230.0)
            .size_range(150.0..=480.0)
            .frame(
                egui::Frame::new()
                    .fill(ui.visuals().panel_fill)
                    .inner_margin(w11ui::tokens::margin_sidebar()),
            )
            .show(ui, |ui| {
                let ui = &mut w11ui::chrome::contained(ui); // chỉ người dùng đổi cỡ panel
                // the sidebar's section title starts where the rows' text does: 12 in
                ui.horizontal(|ui| {
                    ui.add_space(w11ui::tokens::SPACE_12);
                    ui.label(
                        RichText::new(tr!("outline.title"))
                            .strong()
                            .size(w11ui::tokens::TEXT_BODY),
                    );
                });
                ui.add_space(w11ui::tokens::SPACE_4);
                if parsed.headings.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(w11ui::tokens::SPACE_12);
                        ui.label(
                            RichText::new(tr!("outline.empty"))
                                .color(w11ui::tokens::colors(ui.visuals()).text_secondary)
                                .size(w11ui::tokens::TEXT_SMALL),
                        );
                    });
                    return;
                }
                let min = parsed.headings.iter().map(|h| h.level).min().unwrap_or(1);
                egui::ScrollArea::vertical()
                    .id_salt("outline_scroll")
                    .auto_shrink(false)
                    // only the rows on screen (a large file has thousands of headings)
                    .show_rows(ui, w11ui::tokens::ROW_H, parsed.headings.len(), |ui, range| {
                        for i in range {
                            let h = &parsed.headings[i];
                            // navigation rows (ListRow 28, radius 6): the reader's heading is
                            // subtle_selected with the 3 × 16 pill; each level 16 further in
                            let indent = (h.level - min) as f32 * w11ui::tokens::INDENT_TREE;
                            let sel = current == Some(i);
                            let w = ui.available_width();
                            let (rect, resp) = ui
                                .allocate_exact_size(vec2(w, w11ui::tokens::ROW_H), Sense::click());
                            if let Some(f) = icons::subtle_fill(ui, &resp, sel) {
                                ui.painter().rect_filled(rect, w11ui::tokens::RADIUS_MD, f);
                            }
                            if sel {
                                w11ui::tokens::paint_selection_pill(ui, rect);
                            }
                            let v = ui.visuals();
                            let font = if h.level <= min {
                                FontId::new(w11ui::tokens::TEXT_BODY, w11ui::style::bold())
                            } else {
                                FontId::proportional(w11ui::tokens::TEXT_BODY)
                            };
                            let color = if sel {
                                v.strong_text_color()
                            } else {
                                v.text_color()
                            };
                            let tr = Rect::from_min_max(
                                egui::pos2(
                                    rect.min.x + w11ui::tokens::SPACE_12 + indent,
                                    rect.min.y,
                                ),
                                egui::pos2(rect.max.x - w11ui::tokens::SPACE_8, rect.max.y),
                            );
                            let g = ui.painter().layout_no_wrap(h.text.clone(), font, color);
                            let gy = rect.center().y - g.size().y / 2.0;
                            ui.painter().with_clip_rect(tr).galley(
                                egui::pos2(tr.min.x, gy),
                                g.clone(),
                                color,
                            );
                            let resp = if g.size().x > tr.width() {
                                resp.on_hover_text(&h.text)
                            } else {
                                resp
                            };
                            if resp.clicked() {
                                go = Some(i);
                            }
                        }
                    });
            });
        if let Some(i) = go {
            self.goto_heading(i);
        }
    }

    fn content(&mut self, ui: &mut Ui) {
        self.conflict_banner(ui);
        let d = &self.docs[self.active];
        if d.welcome && d.is_pristine() {
            self.welcome(ui);
            return;
        }
        self.hover_link = None;
        match d.mode {
            Mode::View => {
                self.editor_focused = false;
                self.preview(ui, Driver::None);
            }
            Mode::Edit => self.editor(ui, false),
            Mode::Split => {
                let w = ui.available_width();
                egui::Panel::left("split_editor")
                    .resizable(true)
                    .default_size(w / 2.0)
                    .size_range((w * 0.2).max(200.0)..=(w * 0.8).max(220.0))
                    .frame(egui::Frame::new())
                    .show(ui, |ui| {
                        w11ui::chrome::contain(ui, |ui| self.editor(ui, true))
                    });
                self.preview(ui, Driver::Preview);
            }
        }
    }

    fn conflict_banner(&mut self, ui: &mut Ui) {
        let d = &mut self.docs[self.active];
        if !d.conflict {
            return;
        }
        let mut choice = None;
        let warn = w11ui::tokens::colors(ui.visuals()).warning;
        w11ui::tokens::infobar_frame(ui.visuals(), warn, false).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(tr!("conflict.text", name = d.title()));
                if ui
                    .add(w11ui::button::standard(tr!("conflict.reload")))
                    .clicked()
                {
                    choice = Some(true);
                }
                if ui
                    .add(w11ui::button::standard(tr!("conflict.keep")))
                    .clicked()
                {
                    choice = Some(false);
                }
            });
        });
        match choice {
            Some(true) => {
                if let Err(e) = d.reload() {
                    self.error = Some(e.to_string());
                }
            }
            Some(false) => d.conflict = false,
            None => {}
        }
    }

    fn welcome(&mut self, ui: &mut Ui) {
        if self.recent_checked.elapsed() > Duration::from_secs(2) {
            self.recent_checked = Instant::now();
            self.settings.refresh_recent();
        }
        let recent = self.settings.recent.clone();
        let mut open: Option<PathBuf> = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(48.0);
                    ui.add(
                        egui::Image::new(egui::include_image!("../assets/wmarkdown.svg"))
                            .fit_to_exact_size(vec2(
                                w11ui::tokens::ICON_HERO,
                                w11ui::tokens::ICON_HERO,
                            )),
                    );
                    ui.add_space(w11ui::tokens::SPACE_12);
                    ui.label(
                        RichText::new(tr!("app.name"))
                            .size(w11ui::tokens::TEXT_DISPLAY)
                            .strong(),
                    );
                    ui.label(
                        RichText::new(tr!("welcome.tagline")).color(ui.visuals().weak_text_color()),
                    );
                    ui.add_space(w11ui::tokens::SPACE_24);
                    ui.horizontal(|ui| {
                        // the main action first (Accent), 8 apart, both 170 wide
                        ui.spacing_mut().item_spacing.x = w11ui::tokens::SPACE_8;
                        let w = 2.0 * 170.0 + ui.spacing().item_spacing.x;
                        ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                        if ui
                            .add(w11ui::button::accent(tr!("welcome.open")).min_width(170.0))
                            .clicked()
                        {
                            self.pending.push(Action::Open);
                        }
                        if ui
                            .add(w11ui::button::standard(tr!("welcome.new")).min_width(170.0))
                            .clicked()
                        {
                            let d = &mut self.docs[self.active];
                            d.welcome = false;
                            d.mode = Mode::Split;
                            self.focus_editor = true;
                        }
                    });
                    ui.add_space(w11ui::tokens::SPACE_32);
                    let w = ui.available_width().min(560.0);
                    ui.allocate_ui(vec2(w, 0.0), |ui| {
                        ui.set_width(w);
                        ui.label(RichText::new(tr!("welcome.recent")).strong());
                        ui.add_space(4.0);
                        if recent.is_empty() {
                            ui.label(
                                RichText::new(tr!("welcome.no_recent"))
                                    .color(ui.visuals().weak_text_color()),
                            );
                        }
                        for p in &recent {
                            let name = p
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            let dir = p.parent().map(tilde).unwrap_or_default();
                            let (rect, resp) =
                                ui.allocate_exact_size(vec2(w, 42.0), Sense::click());
                            if let Some(f) = icons::subtle_fill(ui, &resp, false) {
                                ui.painter().rect_filled(rect, w11ui::tokens::RADIUS_MD, f);
                            }
                            let v = ui.visuals();
                            // icon 24, 12 in; the two lines 12 after it
                            let ir = Rect::from_min_size(
                                egui::pos2(
                                    rect.min.x + w11ui::tokens::SPACE_12,
                                    rect.center().y - 12.0,
                                ),
                                vec2(w11ui::tokens::ICON_LG, w11ui::tokens::ICON_LG),
                            );
                            icons::file(ui, ir, icons::FileKind::Document, "md");
                            let exists = p.exists();
                            let c = if exists {
                                v.text_color()
                            } else {
                                v.weak_text_color()
                            };
                            ui.painter().text(
                                egui::pos2(ir.max.x + 12.0, rect.min.y + 6.0),
                                egui::Align2::LEFT_TOP,
                                name,
                                FontId::proportional(w11ui::tokens::TEXT_BODY),
                                c,
                            );
                            ui.painter().text(
                                egui::pos2(ir.max.x + 12.0, rect.max.y - 6.0),
                                egui::Align2::LEFT_BOTTOM,
                                dir,
                                FontId::proportional(w11ui::tokens::TEXT_SMALL),
                                w11ui::tokens::colors(v).text_secondary,
                            );
                            if resp.clicked() {
                                open = Some(p.clone());
                            }
                        }
                    });
                });
            });
        if let Some(p) = open {
            self.open_path(&p);
        }
    }

    fn editor(&mut self, ui: &mut Ui, split: bool) {
        let scale = self.docs[self.active].zoom as f32 / 100.0;
        let font = FontId::monospace(self.settings.editor_size * scale);
        let colors = editor::Colors::new(ui.visuals());
        let req = editor::Req {
            set_cursor: self.set_cursor.take(),
            focus: std::mem::take(&mut self.focus_editor)
                && self.prompt.is_none()
                && !(self.find.open && self.find.focus),
            scroll_to_cursor: std::mem::take(&mut self.scroll_to_cursor),
            select_all: std::mem::take(&mut self.select_all),
        };
        // the user scrolls or types here: the preview follows
        let hovered = ui.rect_contains_pointer(self.editor_rect);
        let scrolling = ctx_scrolling(ui.ctx());
        if split && hovered && scrolling {
            self.driver = Driver::Editor;
        }
        let minimap = self.settings.minimap;
        let d = &mut self.docs[self.active];
        let r = egui::Frame::new()
            // pane inset 12 (the scrollbar keeps the right edge)
            .inner_margin(egui::Margin {
                left: w11ui::tokens::INSET_PANE,
                right: 2,
                top: w11ui::tokens::INSET_PANE,
                bottom: 0,
            })
            .fill(ui.visuals().panel_fill)
            .show(ui, |ui| {
                editor::show(ui, d, &font, &colors, req, self.ti.as_ref(), minimap)
            })
            .inner;
        self.editor_focused = r.focused;
        self.editor_rect = r.rect;
        if r.changed {
            self.driver = Driver::Editor;
        }
        if ui.input(|i| i.pointer.secondary_clicked())
            && ui.rect_contains_pointer(r.rect)
            && self.ctx_menu.is_none()
        {
            if let Some(p) = ui.input(|i| i.pointer.interact_pos()) {
                self.ctx_menu = Some(CtxMenu {
                    pos: p,
                    kind: CtxKind::Editor,
                    fresh: true,
                });
            }
        }
        {
            let g = &r.geo;
            // keyboard moves of the cursor scroll the editor: the preview follows too
            if r.focused
                && ui.input(|i| {
                    i.events
                        .iter()
                        .any(|e| matches!(e, Event::Key { pressed: true, .. }))
                })
            {
                self.driver = Driver::Editor;
            }
            if split && self.driver == Driver::Editor && (r.offset - self.last_ed_off).abs() > 0.5 {
                let max = (r.content_h - r.view_h).max(0.0);
                let end = (g.total, d.preview_size.0);
                let y = if r.offset >= max - 1.0 && max > 0.0 {
                    f32::MAX
                } else {
                    let line = g.y_to_line(r.offset);
                    line_to_y(&d.anchors, line, end)
                };
                let pmax = (d.preview_size.0 - d.preview_size.1).max(0.0);
                d.preview_goto = Some(y.min(pmax));
            }
            self.ed_geo = Some(r.geo.clone());
        }
        self.last_ed_off = r.offset;
    }

    fn preview(&mut self, ui: &mut Ui, follow: Driver) {
        let scale = self.docs[self.active].zoom as f32 / 100.0;
        let th = render::Theme::new(ui.visuals(), self.settings.text_size * scale, scale);
        let hovered = ui.rect_contains_pointer(self.preview_rect);
        if follow == Driver::Preview && hovered && ctx_scrolling(ui.ctx()) {
            self.driver = Driver::Preview;
        }
        let q =
            (self.find.open && !self.find.query.is_empty()).then(|| self.find.query.to_lowercase());
        let current = if self.find_in_editor() {
            usize::MAX
        } else {
            self.find.current
        };
        let id = self.docs[self.active].id.clone();
        let d = &mut self.docs[self.active];
        let parsed = d.parsed();
        let base = d.base_dir();
        let avail_w = ui.available_width();
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (avail_w.to_bits(), th.size.to_bits(), th.dark).hash(&mut h);
            h.finish()
        };
        // heights by what each block is made of: an edit lays out again only what it changed
        let cached = (d.heights_key == key && q.is_none()).then(|| {
            parsed
                .hashes
                .iter()
                .map(|h| d.heights.get(h).copied().unwrap_or(f32::NAN))
                .collect::<Vec<f32>>()
        });
        let large = d.text.len() > crate::doc::LARGE;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(("preview", id.as_str()))
            .auto_shrink(false);
        if let Some(y) = d.preview_goto.take() {
            scroll = scroll.vertical_scroll_offset(y.max(0.0));
        }
        let max_w = 920.0 * scale.max(1.0);
        let sout = scroll.show(ui, |ui| {
            let avail = ui.available_width();
            let w = (avail - 64.0).min(max_w).max(120.0);
            let left = ((avail - w) / 2.0).max(16.0);
            let mut out = render::Out::default();
            ui.add_space(22.0);
            ui.horizontal_top(|ui| {
                ui.add_space(left);
                ui.vertical(|ui| {
                    ui.set_width(w);
                    let top = ui.min_rect().min.y - 22.0;
                    let mut r =
                        Renderer::new(&th, base.as_deref(), Id::unique(("md", id.as_str())));
                    r.top = top;
                    r.query = q.as_deref();
                    r.current = current;
                    r.cached = cached.as_deref();
                    r.estimate = large && q.is_none();
                    r.document(ui, &parsed);
                    out = r.out;
                });
            });
            ui.add_space(60.0);
            out
        });
        let out = sout.inner;
        d.anchors = out.anchors;
        d.heights = parsed
            .hashes
            .iter()
            .zip(&out.heights)
            .filter(|(_, h)| h.is_finite())
            .map(|(k, h)| (*k, *h))
            .collect();
        d.heights_key = key;
        let shift = out.shift;
        d.heading_y = out.heading_y;
        d.preview_off = sout.state.clamped_offset().y;
        if shift.abs() > 0.5 && d.preview_goto.is_none() {
            d.preview_goto = Some(d.preview_off + shift);
            self.last_pv_off = d.preview_off + shift;
        }
        d.preview_size = (sout.content_size.y, sout.inner_rect.height());
        self.preview_rect = sout.inner_rect;
        self.footnote_y = out.footnote_y;
        self.footref_y = out.footref_y;
        if self.find.open {
            self.find.matches = out.matches;
            if self.find.current >= out.matches.max(1) {
                self.find.current = 0;
            }
            if self.find.reveal {
                if let Some(y) = out.current_match_y {
                    d.preview_goto = Some((y - sout.inner_rect.height() / 3.0).max(0.0));
                    self.find.reveal = false;
                }
            }
        }
        if let Some(a) = d.pending_anchor.take() {
            let parsed = d.parsed();
            if let Some(y) = parsed
                .heading_by_anchor(&a)
                .and_then(|i| d.heading_y.get(i))
            {
                d.preview_goto = Some((y - 12.0).max(0.0));
            }
        }
        // the preview leads: the editor follows
        if follow == Driver::Preview
            && self.driver == Driver::Preview
            && (d.preview_off - self.last_pv_off).abs() > 0.5
        {
            if let Some(g) = &self.ed_geo {
                let max = (d.preview_size.0 - d.preview_size.1).max(0.0);
                let bottom = g.line_to_y(g.total as f32);
                let y = if d.preview_off >= max - 1.0 && max > 0.0 {
                    bottom
                } else {
                    let end = (g.total, d.preview_size.0);
                    let line = y_to_line(&d.anchors, d.preview_off, end);
                    g.line_to_y(line)
                };
                d.editor_goto = Some(y.min(bottom));
            }
        }
        self.last_pv_off = d.preview_off;
        self.hover_link = out.hover_link.clone();
        if let Some(l) = out.link_clicked {
            self.follow_link(&l);
        }
        if let Some(r) = out.task_toggle {
            self.toggle_task(r);
        }
        if ui.input(|i| i.pointer.secondary_clicked())
            && ui.rect_contains_pointer(sout.inner_rect)
            && self.ctx_menu.is_none()
        {
            if let Some(p) = ui.input(|i| i.pointer.interact_pos()) {
                self.ctx_menu = Some(CtxMenu {
                    pos: p,
                    kind: CtxKind::Preview {
                        link: out.hover_link,
                        image: out.hover_image,
                    },
                    fresh: true,
                });
            }
        }
    }

    fn find_box(&mut self, ctx: &egui::Context) {
        if !self.find.open {
            return;
        }
        let mut act: Vec<Action> = vec![];
        let mut close = false;
        let in_editor = self.find_in_editor();
        let count = if self.find.query.is_empty() {
            None
        } else if in_editor {
            let q = self.find.query.to_lowercase();
            Some((
                None,
                render::find_ci(&self.docs[self.active].text, &q).len(),
            ))
        } else {
            Some((Some(self.find.current), self.find.matches))
        };
        // w11ui's FindBox: the floating box at the top right of the content, count at the end
        // of the field
        let (label, none) = match count {
            None => (String::new(), false),
            Some((_, 0)) => (tr!("find.none"), true),
            Some((Some(c), n)) => (format!("{}/{}", c + 1, n), false),
            Some((None, n)) => (tr!("find.count", n = n), false),
        };
        let fb = &mut self.find;
        let before = fb.query.clone();
        let mut b =
            w11ui::findbox::FindBox::new(Id::unique("find_box"), &mut fb.query, &mut fb.focus)
                .hint(tr!("find.hint"));
        // "not found" is the line under the box; the count stays in the field
        b = if none {
            b.message(label, true)
        } else {
            b.count(label, false)
        };
        let r = b.show(ctx, self.content_rect);
        if fb.query != before {
            fb.not_found = false;
            fb.current = 0;
            fb.reveal = true;
        }
        if r.next {
            act.push(Action::FindNext);
        }
        if r.prev {
            act.push(Action::FindPrev);
        }
        close |= r.close;
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            close = true;
        }
        if close {
            self.find.open = false;
            self.find.not_found = false;
            if self.find_in_editor() {
                self.focus_editor = true;
            }
        }
        self.pending.extend(act);
    }

    fn context_menu(&mut self, ctx: &egui::Context) {
        let Some(m) = &mut self.ctx_menu else { return };
        let fresh = std::mem::take(&mut m.fresh);
        let pos = m.pos;
        let mut act: Vec<Action> = vec![];
        let mut chosen = false;
        let kind = &m.kind;
        let resp = egui::Area::new(Id::unique("wmd_ctxmenu"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .constrain(true)
            .show(ctx, |ui| {
                // the shared menu frame: justified rows, as every popup menu in w11ui apps
                ctxmenu::panel(ui, |ui| match kind {
                    CtxKind::Preview { link, image } => {
                        if let Some(l) = link.as_ref().filter(|l| !l.starts_with('\u{1}')) {
                            if ctxmenu::item(ui, Some(Icon::Open), &tr!("ctx.open_link"), "", true)
                                .clicked()
                            {
                                self.pending_link = Some(l.clone());
                                chosen = true;
                            }
                            if ctxmenu::item(ui, Some(Icon::Link), &tr!("ctx.copy_link"), "", true)
                                .clicked()
                            {
                                ctx.copy_text(l.clone());
                                chosen = true;
                            }
                            ctxmenu::separator(ui);
                        }
                        if let Some(p) = image {
                            if ctxmenu::item(
                                ui,
                                Some(Icon::Pictures),
                                &tr!("ctx.open_image"),
                                "",
                                true,
                            )
                            .clicked()
                            {
                                spawn_detached("xdg-open", p.as_os_str());
                                chosen = true;
                            }
                            if ctxmenu::item(
                                ui,
                                Some(Icon::Copy),
                                &tr!("ctx.copy_image_path"),
                                "",
                                true,
                            )
                            .clicked()
                            {
                                ctx.copy_text(p.display().to_string());
                                chosen = true;
                            }
                            ctxmenu::separator(ui);
                        }
                        if ctxmenu::item(ui, Some(Icon::Copy), &tr!("act.copy"), "Ctrl+C", true)
                            .clicked()
                        {
                            act.push(Action::Copy);
                            chosen = true;
                        }
                        if ctxmenu::item(ui, Some(Icon::Search), &tr!("act.find"), "Ctrl+F", true)
                            .clicked()
                        {
                            act.push(Action::Find);
                            chosen = true;
                        }
                        ctxmenu::separator(ui);
                        if ctxmenu::item(
                            ui,
                            Some(Icon::Rename),
                            &tr!("ctx.edit_source"),
                            "Ctrl+E",
                            true,
                        )
                        .clicked()
                        {
                            act.push(Action::SetMode(Mode::Split));
                            chosen = true;
                        }
                        if ctxmenu::item(ui, Some(Icon::Refresh), &tr!("act.reload"), "F5", true)
                            .clicked()
                        {
                            act.push(Action::Reload);
                            chosen = true;
                        }
                        if ctxmenu::item(
                            ui,
                            Some(Icon::Export),
                            &tr!("act.export_html"),
                            "Ctrl+Shift+E",
                            true,
                        )
                        .clicked()
                        {
                            act.push(Action::ExportHtml);
                            chosen = true;
                        }
                        if ctxmenu::item(
                            ui,
                            Some(Icon::Export),
                            &tr!("act.export_pdf"),
                            "Ctrl+Shift+P",
                            true,
                        )
                        .clicked()
                        {
                            act.push(Action::ExportPdf);
                            chosen = true;
                        }
                    }
                    CtxKind::Editor => {
                        for (icon, label, keys, a) in [
                            (None, tr!("act.undo"), "Ctrl+Z", Action::Undo),
                            (None, tr!("act.redo"), "Ctrl+Y", Action::Redo),
                        ] {
                            if ctxmenu::item(ui, icon, &label, keys, true).clicked() {
                                act.push(a);
                                chosen = true;
                            }
                        }
                        ctxmenu::separator(ui);
                        for (icon, label, keys, a) in [
                            (Some(Icon::Cut), tr!("act.cut"), "Ctrl+X", Action::Cut),
                            (Some(Icon::Copy), tr!("act.copy"), "Ctrl+C", Action::Copy),
                            (Some(Icon::Paste), tr!("act.paste"), "Ctrl+V", Action::Paste),
                            (None, tr!("act.select_all"), "Ctrl+A", Action::SelectAll),
                        ] {
                            if ctxmenu::item(ui, icon, &label, keys, true).clicked() {
                                act.push(a);
                                chosen = true;
                            }
                        }
                        ctxmenu::separator(ui);
                        for (label, keys, a) in [
                            (tr!("act.bold"), "Ctrl+B", Action::Bold),
                            (tr!("act.italic"), "Ctrl+I", Action::Italic),
                            (tr!("act.inline_code"), "Ctrl+Shift+C", Action::InlineCode),
                            (tr!("act.link"), "Ctrl+K", Action::Link),
                        ] {
                            if ctxmenu::item(ui, None, &label, keys, true).clicked() {
                                act.push(a);
                                chosen = true;
                            }
                        }
                    }
                });
            })
            .response;
        let outside = ctx.input(|i| {
            (i.pointer.any_pressed())
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !resp.rect.contains(p))
        });
        let esc = ctx.input(|i| i.key_pressed(Key::Escape));
        if chosen || esc || (outside && !fresh) {
            self.ctx_menu = None;
        }
        self.pending.extend(act);
        if let Some(l) = self.pending_link.take() {
            self.follow_link(&l);
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if self.about {
            let open = w11ui::chrome::dialog_window(
                ctx,
                "about",
                &tr!("about.title"),
                [420.0, 300.0],
                |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(10.0);
                        ui.add(
                            egui::Image::new(egui::include_image!("../assets/wmarkdown.svg"))
                                .fit_to_exact_size(vec2(
                                    w11ui::tokens::ICON_HERO,
                                    w11ui::tokens::ICON_HERO,
                                )),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(tr!("app.name"))
                                .size(w11ui::tokens::TEXT_TITLE)
                                .strong(),
                        );
                        ui.label(tr!("about.version", v = env!("CARGO_PKG_VERSION")));
                        ui.add_space(6.0);
                        ui.label(tr!("about.desc"));
                        ui.add_space(6.0);
                        ui.hyperlink_to(
                            "github.com/xhkzeroone/wmarkdown",
                            env!("CARGO_PKG_REPOSITORY"),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(tr!("about.license"))
                                .small()
                                .color(ui.visuals().weak_text_color()),
                        );
                    });
                },
            );
            if !open {
                self.about = false;
            }
        }
        if let Some(e) = self.error.clone() {
            let mut ok = false;
            let open = w11ui::chrome::dialog_window(
                ctx,
                "error",
                &tr!("app.name"),
                [440.0, 160.0],
                |ui| {
                    // Dialog: status icon 32 on the left, the text, OK at the bottom right
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = w11ui::tokens::SPACE_12;
                        let (r, _) = ui.allocate_exact_size(
                            vec2(w11ui::tokens::ICON_XL, w11ui::tokens::ICON_XL),
                            Sense::hover(),
                        );
                        let danger = w11ui::tokens::colors(ui.visuals()).danger;
                        icons::paint(ui.painter(), r, Icon::Info, danger);
                        ui.add(egui::Label::new(e.as_str()).wrap());
                    });
                    ui.with_layout(egui::Layout::bottom_up(Align::Max), |ui| {
                        if ui
                            .add(w11ui::button::accent(tr!("dlg.ok")).dialog())
                            .clicked()
                            || ui.input(|i| i.key_pressed(Key::Enter))
                        {
                            ok = true;
                        }
                    });
                },
            );
            if ok || !open {
                self.error = None;
            }
        }
        if let Some(p) = self.prompt.clone() {
            let names: Vec<String> = match &p {
                Prompt::Tab(id) => self
                    .docs
                    .iter()
                    .filter(|d| &d.id == id)
                    .map(|d| d.title())
                    .collect(),
                Prompt::Window => self
                    .docs
                    .iter()
                    .filter(|d| d.modified)
                    .map(|d| d.title())
                    .collect(),
            };
            if names.is_empty() {
                self.prompt = None;
                return;
            }
            let text = if names.len() == 1 {
                tr!("unsaved.one", name = names[0])
            } else {
                let mut list: Vec<String> =
                    names.iter().take(6).map(|n| format!("• {n}")).collect();
                if names.len() > 6 {
                    list.push("…".into());
                }
                format!(
                    "{}\n{}",
                    tr!("unsaved.many", n = names.len()),
                    list.join("\n")
                )
            };
            // 16 + title + 4 + text + 16 + buttons 30 + 16, one more line per listed name
            let h =
                160.0 + 18.0 * names.len().min(7) as f32 * if names.len() > 1 { 1.0 } else { 0.0 };
            let mut answer: Option<u8> = None; // 0 save, 1 don't save, 2 cancel
            let open =
                w11ui::chrome::dialog_window(ctx, "unsaved", &tr!("app.name"), [460.0, h], |ui| {
                    // Dialog: the question in subtitle 15 bold, 4 to the text; the buttons at
                    // the bottom right, 8 apart: Save (Accent) first, Cancel last
                    ui.label(
                        RichText::new(tr!("unsaved.title"))
                            .size(w11ui::tokens::TEXT_SUBTITLE)
                            .strong(),
                    );
                    ui.add_space(w11ui::tokens::SPACE_4);
                    ui.label(&text);
                    ui.with_layout(egui::Layout::bottom_up(Align::Max), |ui| {
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = w11ui::tokens::SPACE_8;
                            if ui
                                .add(w11ui::button::standard(tr!("unsaved.cancel")).dialog())
                                .clicked()
                            {
                                answer = Some(2);
                            }
                            if ui
                                .add(w11ui::button::standard(tr!("unsaved.dont_save")).dialog())
                                .clicked()
                            {
                                answer = Some(1);
                            }
                            let b = w11ui::button::accent(tr!("unsaved.save")).dialog();
                            if ui.add(b).clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                                answer = Some(0);
                            }
                        });
                    });
                });
            if !open {
                answer = Some(2);
            }
            if let Some(a) = answer {
                self.prompt = None;
                match (p, a) {
                    (Prompt::Tab(id), 0) => {
                        if let Some(i) = self.docs.iter().position(|d| d.id == id) {
                            if self.save(ctx, i, true) {
                                self.close_tab(ctx, i, true);
                            }
                        }
                    }
                    (Prompt::Tab(id), 1) => {
                        if let Some(i) = self.docs.iter().position(|d| d.id == id) {
                            self.close_tab(ctx, i, true);
                        }
                    }
                    (Prompt::Window, 0) => self.continue_close(ctx),
                    (Prompt::Window, 1) => {
                        self.discard_changes = true;
                        self.closing = true;
                        self.shutdown();
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Is the user scrolling (wheel / touchpad) this frame?
fn ctx_scrolling(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.smooth_scroll_delta.y != 0.0) || ctx.dragged_id().is_some()
}

/// Icon of a view mode, two tones (**Icon**, two tones): an eye (View, the iris is the accent),
/// a pencil (Edit, the tip), two panes (Split, the lines of text). `tone` None: one colour.
fn paint_mode(p: &egui::Painter, r: Rect, m: Mode, c: Color32, tone: Option<bool>) {
    let w = w11ui::tokens::icon_stroke(r.width());
    let s = egui::Stroke::new(w, c);
    let blue = tone.map_or(c, w11ui::icons::tone_blue);
    let sb = egui::Stroke::new(w, blue);
    let tint = |x: Color32| x.gamma_multiply(if tone == Some(true) { 0.22 } else { 0.16 });
    let at = |x: f32, y: f32| egui::pos2(r.min.x + x * r.width(), r.min.y + y * r.height());
    match m {
        Mode::View => match tone {
            Some(dark) => icons::paint_color(p, r, Icon::Eye, c, dark),
            None => icons::paint(p, r, Icon::Eye, c),
        },
        Mode::Edit => {
            // pencil, tip at the bottom left
            let body = vec![
                at(0.26, 0.58),
                at(0.66, 0.18),
                at(0.82, 0.34),
                at(0.42, 0.74),
            ];
            p.add(egui::Shape::line(body, s));
            let tip = vec![at(0.26, 0.58), at(0.1, 0.9), at(0.42, 0.74)];
            if tone.is_some() {
                p.add(egui::Shape::convex_polygon(
                    tip.clone(),
                    tint(blue),
                    egui::Stroke::NONE,
                ));
            }
            p.add(egui::Shape::closed_line(tip, sb));
            p.line_segment([at(0.56, 0.28), at(0.72, 0.44)], s);
        }
        Mode::Split => {
            p.rect_stroke(
                Rect::from_min_max(at(0.06, 0.16), at(0.94, 0.84)),
                r.width() * 0.08,
                s,
                egui::StrokeKind::Middle,
            );
            p.line_segment([at(0.5, 0.16), at(0.5, 0.84)], s);
            // lines of text in a document icon: × 0.8 of the stroke
            let text = egui::Stroke::new(w * 0.8, blue);
            for y in [0.36, 0.5, 0.64] {
                p.line_segment([at(0.17, y), at(0.39, y)], text);
                p.line_segment([at(0.61, y), at(0.83, y)], text);
            }
        }
    }
}

/// One cell of the View / Edit / Split control (SegmentedControl): 34 × 30, 2 apart, icon
/// only (the name in the tooltip). The chosen one: `accent_tint` and a 3 px accent line at
/// the bottom, 8 in at each side; the others Subtle.
fn segment(ui: &mut Ui, m: Mode, on: bool) -> egui::Response {
    use w11ui::tokens as tk;
    let (rect, resp) = ui.allocate_exact_size(vec2(34.0, tk::CONTROL_H), Sense::click());
    let c = tk::colors(ui.visuals());
    // selected segment: subtle_selected like every toggled button (fexplorer's view buttons)
    if let Some(f) = icons::subtle_fill(ui, &resp, on) {
        ui.painter().rect_filled(rect, tk::RADIUS_MD, f);
    }
    if resp.has_focus() {
        tk::paint_focus(ui, rect, tk::RADIUS_MD);
    }
    let fg = if on { c.text_strong } else { c.text_primary };
    paint_mode(
        ui.painter(),
        Rect::from_center_size(rect.center(), vec2(tk::ICON_MD, tk::ICON_MD)),
        m,
        fg,
        Some(ui.visuals().dark_mode),
    );
    resp
}

fn entry_icon(a: Action) -> Option<Icon> {
    Some(match a {
        Action::NewTab => Icon::NewTab,
        Action::Open => Icon::Open,
        Action::Cut => Icon::Cut,
        Action::Copy => Icon::Copy,
        Action::Paste => Icon::Paste,
        Action::Find => Icon::Search,
        Action::Reload => Icon::Refresh,
        Action::CloseTab => Icon::Close,
        Action::About => Icon::Info,
        Action::CopyPath => Icon::Link,
        Action::ExportHtml | Action::ExportPdf => Icon::Export,
        _ => return None,
    })
}

fn entries_ui(ui: &mut Ui, entries: &[Entry], out: &mut Vec<Action>) {
    for e in entries {
        match e {
            Entry::Sep => ctxmenu::separator(ui),
            Entry::Sub { label, children } => {
                ctxmenu::submenu(ui, None, label, |ui| entries_ui(ui, children, out));
            }
            Entry::Item {
                label,
                action,
                keys,
                enabled,
                check,
                ..
            } => {
                let icon = match check {
                    Some(true) => Some(Icon::Check),
                    Some(false) => None,
                    None => entry_icon(*action),
                };
                if ctxmenu::item(ui, icon, label, &menu::keys_text(keys), *enabled).clicked() {
                    out.push(*action);
                    ui.close();
                }
            }
        }
    }
}

