//! Native Open / Save As dialogs (kdialog on KDE, zenity elsewhere), run on a thread.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};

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
    rx: Receiver<Vec<PathBuf>>,
}

impl Pending {
    /// `Some(paths)` when the dialog closed (empty = cancelled).
    pub fn poll(&self) -> Option<Vec<PathBuf>> {
        match self.rx.try_recv() {
            Ok(v) => Some(v),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(vec![]),
            Err(_) => None,
        }
    }
}

fn has(cmd: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file()))
}

fn filter_kde(kind: &Kind) -> String {
    if matches!(kind, Kind::Export(_)) {
        format!(
            "*.html *.htm|{}\n*|{}",
            tr!("dlg.filter_html"),
            tr!("dlg.filter_all")
        )
    } else if matches!(kind, Kind::ExportPdf(_)) {
        format!(
            "*.pdf|{}\n*|{}",
            tr!("dlg.filter_pdf"),
            tr!("dlg.filter_all")
        )
    } else {
        format!(
            "*.md *.markdown *.mdown *.mkd|{}\n*.txt|{}\n*|{}",
            tr!("dlg.filter_md"),
            tr!("dlg.filter_txt"),
            tr!("dlg.filter_all")
        )
    }
}

pub fn spawn(ctx: &egui::Context, kind: Kind, start: &Path, title: &str) -> Pending {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    let start = start.to_path_buf();
    let title = title.to_string();
    let save = !matches!(kind, Kind::Open);
    let filter = filter_kde(&kind);
    std::thread::spawn(move || {
        let out = if has("kdialog") {
            let mut c = Command::new("kdialog");
            c.arg("--title").arg(&title);
            if save {
                c.arg("--getsavefilename").arg(&start).arg(&filter);
            } else {
                c.args(["--multiple", "--separate-output", "--getopenfilename"])
                    .arg(&start)
                    .arg(&filter);
            }
            c.output()
        } else {
            let mut c = Command::new("zenity");
            c.args(["--file-selection", "--title"])
                .arg(&title)
                .arg("--filename")
                .arg(&start);
            if save {
                c.args(["--save", "--confirm-overwrite"]);
            } else {
                c.args(["--multiple", "--separator=\n"]);
            }
            c.output()
        };
        let paths = match out {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| !l.is_empty())
                .map(PathBuf::from)
                .collect(),
            _ => vec![],
        };
        let _ = tx.send(paths);
        ctx.request_repaint();
    });
    Pending { kind, rx }
}
