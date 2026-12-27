//! Open / Save As / Export dialogs through `w11ui::filechooser`: the desktop's own dialog over
//! xdg-desktop-portal (any desktop), or w11ui's dialog inside the app when there is no portal.

use std::path::{Path, PathBuf};

use w11ui::filechooser::{self, FileChooser, Outcome, WindowRef};
use w11ui::filedialog::Filter;

pub enum Kind {
    Open,
    /// Save As for tab `id`; then close it when `close` is set.
    SaveAs {
        id: String,
        close: bool,
    },
    /// Export tab `id` as HTML.
    Export(String),
    /// Export tab `id` as PDF.
    ExportPdf(String),
}

pub struct Pending {
    pub kind: Kind,
    inner: filechooser::Pending,
}

impl Pending {
    /// Call every frame. `Some(paths)` when the dialog closed (empty = cancelled).
    pub fn poll(&mut self, ctx: &egui::Context) -> Option<Vec<PathBuf>> {
        Some(match self.inner.poll(ctx)? {
            Outcome::Accepted(s) => s.paths,
            Outcome::Cancelled => vec![],
        })
    }
}

fn filters(kind: &Kind) -> Vec<Filter> {
    let all = Filter::globs(tr!("dlg.filter_all"), &["*"]);
    match kind {
        Kind::Export(_) => vec![
            Filter::globs(tr!("dlg.filter_html"), &["*.html", "*.htm"]),
            all,
        ],
        Kind::ExportPdf(_) => vec![Filter::globs(tr!("dlg.filter_pdf"), &["*.pdf"]), all],
        _ => vec![
            Filter::globs(
                tr!("dlg.filter_md"),
                &["*.md", "*.markdown", "*.mdown", "*.mkd"],
            ),
            Filter::globs(tr!("dlg.filter_txt"), &["*.txt"]),
            all,
        ],
    }
}

/// `start`: folder for Open, full path otherwise. `window`: the app's window, so the dialog
/// opens as its child.
pub fn spawn(
    ctx: &egui::Context,
    kind: Kind,
    start: &Path,
    title: &str,
    window: Option<WindowRef>,
) -> Pending {
    let fc = match kind {
        Kind::Open => FileChooser::open().multiple(true).directory(start),
        _ => FileChooser::save().path(start),
    };
    let fc = fc
        .title(title)
        .filters(filters(&kind))
        .remember("wmarkdown");
    Pending {
        kind,
        inner: fc.spawn(ctx, window),
    }
}
