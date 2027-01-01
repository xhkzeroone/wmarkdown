rust_i18n::i18n!("locales", fallback = "en");

/// Translate by key, returns `String` (`rust_i18n::t!` returns `Cow`).
macro_rules! tr {
    ($($t:tt)*) => { rust_i18n::t!($($t)*).into_owned() };
}

mod app;
mod diagram;
mod dialogs;
mod doc;
mod editor;
mod export;
mod highlight;
mod md;
mod menu;
mod render;
mod session;
mod settings;
mod tile;

/// Name of the runtime folder, config folder, app id and window class.
pub const APP_ID: &str = "wmarkdown";
/// Started by "New window": no restored tabs, never hands files to another window.
pub const NEW_WINDOW_ARG: &str = "--new-window";
/// `--take <file>`: open with the tab torn off another window (see `session::export_tab`).
pub const TAKE_ARG: &str = "--take";

pub enum Start {
    /// Restore the tabs of the last session, then open the files.
    Restore,
    /// Nothing restored.
    Fresh,
    /// A tab handed over by another window.
    Take(std::path::PathBuf),
}

fn main() -> eframe::Result {
    let mut files = vec![];
    let mut start = Start::Restore;
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        if a == NEW_WINDOW_ARG {
            start = Start::Fresh;
        } else if a == TAKE_ARG {
            start = args.next().map_or(Start::Fresh, |d| Start::Take(d.into()));
        } else if a == "--help" || a == "-h" {
            println!("Usage: wmd [--new-window] [FILE…] | --tile");
            return Ok(());
        } else if a == "--tile" {
            // the live tile of the wdock Start screen (X-W11-Tile): write it, exit
            std::process::exit(tile::run());
        } else if a == "--version" {
            println!("wmd {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        } else if let Some(s) = a.to_str().and_then(|s| s.strip_prefix("file://")) {
            files.push(std::path::PathBuf::from(percent_decode(s)));
        } else {
            let p = std::path::PathBuf::from(a);
            files.push(std::path::absolute(&p).unwrap_or(p));
        }
    }
    // Files and a window already open: they become tabs there, like Notepad
    if matches!(start, Start::Restore) && !files.is_empty() {
        let list: Vec<String> = files
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        if w11ui::instance::forward(APP_ID, &list) {
            return Ok(());
        }
    }
    let settings = settings::Settings::load();
    settings::init_language(&settings);
    let opts = w11ui::chrome::native_options("Markdown", APP_ID, [1100.0, 760.0]);
    eframe::run_native(
        APP_ID,
        opts,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, settings, files, start)))),
    )
}

fn percent_decode(s: &str) -> String {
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
