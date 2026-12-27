//! Syntax colours of code blocks (syntect, pure-Rust regex engine).
//!
//! The syntax and theme sets are loaded on a thread at start-up; until they are ready, code is
//! shown plain. Highlighted layouts are cached by (language, code, theme, font size).

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::OnceLock;

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId};
use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;

pub struct Sets {
    pub syntaxes: SyntaxSet,
    pub light: Theme,
    pub dark: Theme,
}

static SETS: OnceLock<Sets> = OnceLock::new();

fn load() -> Sets {
    let syntaxes = SyntaxSet::load_defaults_newlines();
    let mut themes = ThemeSet::load_defaults().themes;
    let light = themes.remove("InspiredGitHub").unwrap_or_default();
    let dark = themes.remove("base16-ocean.dark").unwrap_or_default();
    Sets {
        syntaxes,
        light,
        dark,
    }
}

/// Load the sets in the background; repaint when they are ready.
pub fn warm_up(ctx: &egui::Context) {
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        SETS.get_or_init(load);
        ctx.request_repaint();
    });
}

/// The sets, loading them now if needed (HTML export).
pub fn sets() -> &'static Sets {
    SETS.get_or_init(load)
}

/// Names people write after ``` that syntect knows under another token.
fn alias(lang: &str) -> &str {
    match lang {
        "sh" | "bash" | "shell" | "zsh" | "fish" | "console" | "shellsession" | "ksh" => "sh",
        "js" | "javascript" | "jsx" | "mjs" | "cjs" | "ts" | "typescript" | "tsx" | "json5" => "js",
        "py" | "python" | "python3" => "py",
        "rs" | "rust" => "rs",
        "c++" | "cpp" | "cxx" | "hpp" => "cpp",
        "cs" | "csharp" | "c#" => "cs",
        "yml" | "yaml" => "yaml",
        "html" | "xhtml" | "vue" | "svelte" => "html",
        "xml" | "svg" | "plist" => "xml",
        "md" | "markdown" => "md",
        "golang" | "go" => "go",
        "rb" | "ruby" => "rb",
        "kt" | "kotlin" => "java",
        "diff" | "patch" => "diff",
        "make" | "makefile" => "makefile",
        "tex" | "latex" => "tex",
        "objc" | "objective-c" => "m",
        "pl" | "perl" => "pl",
        other => other,
    }
}

pub fn syntax<'a>(ss: &'a SyntaxSet, lang: &str) -> Option<&'a SyntaxReference> {
    let l = lang.trim().to_ascii_lowercase();
    if l.is_empty() {
        return None;
    }
    let a = alias(&l);
    ss.find_syntax_by_token(a)
        .or_else(|| ss.find_syntax_by_extension(a))
        .or_else(|| ss.find_syntax_by_name(lang))
}

fn color(c: syntect::highlighting::Color) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}

thread_local! {
    static CACHE: RefCell<HashMap<u64, LayoutJob>> = RefCell::new(HashMap::new());
}

/// Layout of a code block: coloured when the language is known.
pub fn job(lang: &str, code: &str, font: &FontId, dark: bool, plain: Color32) -> LayoutJob {
    let ready = SETS.get();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (
        lang,
        code,
        dark,
        font.size.to_bits(),
        ready.is_some(),
        plain,
    )
        .hash(&mut h);
    let key = h.finish();
    if let Some(j) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return j;
    }
    let j = build(ready, lang, code, font, dark, plain);
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 400 {
            c.clear();
        }
        c.insert(key, j.clone());
    });
    j
}

fn build(
    sets: Option<&Sets>,
    lang: &str,
    code: &str,
    font: &FontId,
    dark: bool,
    plain: Color32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let fmt = |c: Color32, italics: bool| TextFormat {
        font_id: font.clone(),
        color: c,
        italics,
        ..Default::default()
    };
    let found = sets.and_then(|s| syntax(&s.syntaxes, lang).map(|syn| (s, syn)));
    let Some((s, syn)) = found else {
        job.append(code, 0.0, fmt(plain, false));
        return job;
    };
    let theme = if dark { &s.dark } else { &s.light };
    let mut hl = HighlightLines::new(syn, theme);
    for line in LinesWithEndings::from(code) {
        match hl.highlight_line(line, &s.syntaxes) {
            Ok(parts) => {
                for (st, text) in parts {
                    job.append(
                        text,
                        0.0,
                        fmt(
                            color(st.foreground),
                            st.font_style.contains(FontStyle::ITALIC),
                        ),
                    );
                }
            }
            Err(_) => job.append(line, 0.0, fmt(plain, false)),
        }
    }
    job
}
