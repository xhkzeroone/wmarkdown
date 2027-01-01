//! The live tile on the dock's Start screen (`w11ui::tile`, rules:
//! `w11ui/docs/design/6-tiles.md`): the documents opened or saved lately (up to three), each its
//! first heading (or file name) and its first lines of text, with the Markdown marks taken off.
//! Written when a document is opened or saved (`Settings::add_recent`) and by `wmd --tile`, which
//! the dock runs every half hour (`X-W11-Tile`).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use w11ui::tile::{Frame, Template, Tile};

pub const DESKTOP_ID: &str = "wmarkdown";
/// Documents in the tile, lines of text per document, characters kept of a line.
const DOCS: usize = 3;
const LINES: usize = 4;
const LINE_CHARS: usize = 80;
const READ_MAX: usize = 64 << 10;

/// A line of Markdown as plain text: no heading / list / quote marks, no emphasis or code
/// marks, links and images as their text.
pub fn plain(line: &str) -> String {
    let mut l = line.trim();
    l = l.trim_start_matches('#').trim_start();
    while let Some(r) = l.strip_prefix('>') {
        l = r.trim_start();
    }
    for m in ["- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "+ "] {
        if let Some(r) = l.strip_prefix(m) {
            l = r;
            break;
        }
    }
    // "1. " / "12) "
    let digits = l.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && (l[digits..].starts_with(". ") || l[digits..].starts_with(") ")) {
        l = &l[digits + 2..];
    }
    let mut out = String::with_capacity(l.len());
    let mut chars = l.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' | '_' | '`' | '~' => {}
            '!' if chars.peek() == Some(&'[') => {}
            '[' => {}
            // "](url)": drop the address
            ']' if chars.peek() == Some(&'(') => {
                for c in chars.by_ref() {
                    if c == ')' {
                        break;
                    }
                }
            }
            ']' => {}
            c => out.push(c),
        }
    }
    out.trim().to_string()
}

fn cut(s: &str) -> String {
    let mut o: String = s.chars().take(LINE_CHARS).collect();
    if s.chars().count() > LINE_CHARS {
        o.push('…');
    }
    o
}

/// (title, lines) of a document: the first heading as the title, else none; then the first
/// lines of text (headings after the first included; code, tables, HTML and front matter left out).
pub fn summary(text: &str) -> (Option<String>, Vec<String>) {
    let mut title = None;
    let mut lines = vec![];
    let mut in_code = false;
    let mut in_front = false;
    for (i, raw) in text.lines().enumerate() {
        let t = raw.trim();
        if i == 0 && t == "---" {
            in_front = true;
            continue;
        }
        if in_front {
            if t == "---" || t == "..." {
                in_front = false;
            }
            continue;
        }
        if t.starts_with("```") || t.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if in_code || t.is_empty() || t.starts_with('<') || t.starts_with('|') || t.chars().all(|c| "-=*_ |:".contains(c)) {
            continue;
        }
        let p = plain(t);
        if p.is_empty() {
            continue;
        }
        if title.is_none() && lines.is_empty() && t.starts_with('#') {
            title = Some(cut(&p));
            continue;
        }
        lines.push(cut(&p));
        if lines.len() == LINES {
            break;
        }
    }
    (title, lines)
}

fn read_start(p: &Path) -> Option<String> {
    use std::io::Read;
    let mut buf = vec![0; READ_MAX];
    let n = std::fs::File::open(p).ok()?.read(&mut buf).ok()?;
    buf.truncate(n);
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Writes the tile (or clears it when no document was opened yet).
pub fn publish() {
    let recent = crate::settings::Settings::load().recent;
    let mut frames = vec![];
    for p in recent.iter().filter(|p| p.is_file()) {
        if frames.len() == DOCS {
            break;
        }
        let Some(text) = read_start(p) else { continue };
        let (heading, lines) = summary(&text);
        let name = p
            .file_name()
            .map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
        if heading.is_none() && lines.is_empty() {
            continue;
        }
        frames.push(Frame {
            template: Template::Text,
            title: heading.unwrap_or(name),
            lines,
            ..Default::default()
        });
    }
    let r = if frames.is_empty() {
        w11ui::tile::clear(DESKTOP_ID)
    } else {
        w11ui::tile::publish(DESKTOP_ID, &Tile { frames, ..Default::default() })
    };
    if let Err(e) = r {
        eprintln!("wmd: tile: {e}");
    }
}

static BUSY: AtomicBool = AtomicBool::new(false);

/// [`publish`] on a worker thread; at most one at a time.
pub fn publish_soon() {
    if BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(|| {
        publish();
        BUSY.store(false, Ordering::Release);
    });
}

/// `wmd --tile`: write the tile, exit.
pub fn run() -> i32 {
    let s = crate::settings::Settings::load();
    crate::settings::init_language(&s);
    publish();
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_of_markdown() {
        assert_eq!(plain("## A **bold** `x`"), "A bold x");
        assert_eq!(plain("- see [the site](https://a.b) now"), "see the site now");
        assert_eq!(plain("> 1. ![pic](p.png) text"), "pic text");
    }

    #[test]
    fn summary_takes_first_heading() {
        let t = "---\ntitle: x\n---\n# Plan\n\nFirst *line*.\n```\ncode\n```\n| a | b |\n|---|---|\n- item\n";
        let (h, l) = summary(t);
        assert_eq!(h.as_deref(), Some("Plan"));
        assert_eq!(l, vec!["First line.", "item"]);
    }
}
