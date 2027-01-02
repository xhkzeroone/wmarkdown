//! User preferences and the recent files list, shared by all windows.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::doc::Mode;

/// How many files "Recent files" keeps.
pub const MAX_RECENT: usize = 15;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Zoom in percent (preview and editor).
    pub zoom: u32,
    /// Base size of the preview text, in points at 100 %.
    pub text_size: f32,
    /// Size of the editor font at 100 %.
    pub editor_size: f32,
    pub outline: bool,
    pub status_bar: bool,
    /// The minimap beside the editor's scroll bar.
    pub minimap: bool,
    /// Mode of a file when it is opened.
    pub open_mode: Mode,
    /// Language code; empty = from the environment.
    pub language: String,
    pub recent: Vec<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            zoom: 100,
            text_size: 15.0,
            editor_size: 13.5,
            outline: true,
            status_bar: true,
            minimap: false,
            open_mode: Mode::View,
            language: String::new(),
            recent: vec![],
        }
    }
}

fn path() -> PathBuf {
    w11ui::xdg::config_home()
        .join(crate::APP_ID)
        .join("settings.json")
}

impl Settings {
    pub fn load() -> Self {
        std::fs::read(path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let p = path();
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = crate::doc::write_atomic(&p, s.as_bytes());
        }
    }

    /// Add a file to the top of the recent list. The list on disk is read first, so files
    /// opened in other windows are kept.
    pub fn add_recent(&mut self, p: &Path) {
        self.recent = Settings::load().recent;
        self.recent.retain(|x| x != p);
        self.recent.insert(0, p.to_path_buf());
        self.recent.truncate(MAX_RECENT);
        self.save();
        // the Start screen tile shows the documents opened lately
        crate::tile::publish_soon();
    }

    pub fn clear_recent(&mut self) {
        self.recent.clear();
        self.save();
    }

    /// Current recent list from disk (other windows may have changed it).
    pub fn refresh_recent(&mut self) {
        self.recent = Settings::load().recent;
    }
}

pub const ZOOM_STEPS: [u32; 15] = [
    30, 50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300, 400,
];

pub fn zoom_step(z: u32, up: bool) -> u32 {
    if up {
        ZOOM_STEPS.iter().copied().find(|&s| s > z).unwrap_or(400)
    } else {
        ZOOM_STEPS
            .iter()
            .rev()
            .copied()
            .find(|&s| s < z)
            .unwrap_or(30)
    }
}

pub fn init_language(s: &Settings) {
    let codes: Vec<&str> = w11ui::i18n::LANGUAGES.iter().map(|(c, _)| *c).collect();
    let lang = if codes.contains(&s.language.as_str()) {
        s.language.clone()
    } else {
        w11ui::i18n::detect(&codes)
    };
    w11ui::i18n::set(&lang);
}
