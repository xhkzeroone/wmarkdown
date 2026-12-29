//! Export a document as a standalone HTML page (GitHub-like style, coloured code), or as PDF
//! by printing that page with a Chromium-based browser in headless mode (or wkhtmltopdf,
//! WeasyPrint).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use pulldown_cmark::{CodeBlockKind, CowStr, Event, Parser, Tag, TagEnd};
use syntect::easy::HighlightLines;
use syntect::html::{IncludeBackground, styled_line_to_highlighted_html};
use syntect::util::LinesWithEndings;

const CSS: &str = r#"
:root { color-scheme: light dark; }
body { margin: 0; background: #fff; color: #1f2328;
  font: 16px/1.6 "Segoe UI", "Noto Sans", -apple-system, sans-serif; }
main { max-width: 900px; margin: 0 auto; padding: 32px 40px 64px; }
h1, h2 { border-bottom: 1px solid #d5d9de; padding-bottom: .3em; }
h1, h2, h3, h4, h5, h6 { margin: 1.4em 0 .6em; line-height: 1.25; }
a { color: #005fb8; text-decoration: none; } a:hover { text-decoration: underline; }
code { font: .88em ui-monospace, "JetBrains Mono", "Noto Sans Mono", monospace;
  background: #f3f4f6; border-radius: 4px; padding: .15em .35em; }
pre { background: #f3f4f6; border-radius: 6px; padding: 14px 16px; overflow: auto; line-height: 1.45; }
figure.mermaid { margin: 0 0 16px; text-align: center; overflow-x: auto; }
figure.mermaid svg { max-width: 100%; height: auto; }
pre code { background: none; padding: 0; font-size: .88em; }
blockquote { margin: 0 0 1em; padding: 0 1em; color: #59636e; border-left: 4px solid #d5d9de; }
table { border-collapse: collapse; margin: 0 0 1em; display: block; overflow: auto; }
th, td { border: 1px solid #d5d9de; padding: 6px 13px; }
th { background: #f0f2f5; } tr:nth-child(2n) td { background: #f8f9fa; }
img { max-width: 100%; } hr { border: 0; height: 3px; background: #d5d9de; }
li:has(> input[type=checkbox]), li:has(> p > input[type=checkbox]) { list-style: none; }
input[type=checkbox] { margin: 0 .4em 0 -1.3em; }
.markdown-alert { padding: .4em 1em; border-left: 4px solid; margin-bottom: 1em; }
.markdown-alert-note { border-color: #0969da; } .markdown-alert-tip { border-color: #1a7f37; }
.markdown-alert-important { border-color: #8250df; } .markdown-alert-warning { border-color: #9a6700; }
.markdown-alert-caution { border-color: #d1242f; }
.markdown-alert::before { display: block; font-weight: 600; margin-bottom: .2em; }
.markdown-alert-note::before { color: #0969da; } .markdown-alert-tip::before { color: #1a7f37; }
.markdown-alert-important::before { color: #8250df; } .markdown-alert-warning::before { color: #9a6700; }
.markdown-alert-caution::before { color: #d1242f; }
.footnote-definition { font-size: .875em; color: #59636e; display: flex; gap: .4em; }
.footnote-definition:first-of-type { border-top: 1px solid #d5d9de; margin-top: 2em; padding-top: 1em; }
.footnote-definition p { margin: 0; }
@media print {
  main { max-width: none; padding: 0; }
  pre { white-space: pre-wrap; overflow-wrap: anywhere; }
  pre, table, img, blockquote { break-inside: avoid; }
  h1, h2, h3, h4 { break-after: avoid; }
  table { display: table; }
}
@media screen and (prefers-color-scheme: dark) {
  body { background: #1e1f22; color: #e6e7ea; }
  h1, h2, th, td, blockquote, hr { border-color: #45484d; } hr { background: #45484d; }
  a { color: #4cc2ff; } code { background: #2b2d31; } th { background: #2e3035; }
  /* code blocks keep the light colours of their syntax theme */
  pre { color: #1f2328; }
  tr:nth-child(2n) td { background: #25272b; } blockquote, .footnote-definition { color: #9da3ad; }
}
"#;

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The whole page. `base`: the folder that relative links and images are resolved against
/// (for a page that is not saved next to the document).
pub fn html(title: &str, text: &str, base: Option<&Path>) -> String {
    let sets = crate::highlight::sets();
    let mut events = vec![];
    let mut code: Option<(String, String)> = None;
    for ev in Parser::new_ext(text, crate::md::options()) {
        match (&mut code, ev) {
            (None, Event::Start(Tag::CodeBlock(kind))) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(l) => {
                        l.split([',', ' ']).next().unwrap_or("").to_string()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                code = Some((lang, String::new()));
            }
            (Some((_, buf)), Event::Text(t)) => buf.push_str(&t),
            (Some(_), Event::End(TagEnd::CodeBlock)) => {
                let (lang, buf) = code.take().unwrap();
                // a ```mermaid block: the diagram itself (light theme, like the page); on an error
                // its source
                let diagram = lang
                    .eq_ignore_ascii_case("mermaid")
                    .then(|| crate::diagram::svg(&buf, false).ok())
                    .flatten();
                let html = match diagram {
                    Some(svg) => format!("<figure class=\"mermaid\">{svg}</figure>\n"),
                    None => code_html(sets, &lang, &buf),
                };
                events.push(Event::Html(CowStr::from(html)));
            }
            (Some(_), _) => {}
            (None, ev) => events.push(ev),
        }
    }
    let mut body = String::new();
    pulldown_cmark::html::push_html(&mut body, events.into_iter());
    let paper = paper();
    let titles: String = [
        ("note", tr!("alert.note")),
        ("tip", tr!("alert.tip")),
        ("important", tr!("alert.important")),
        ("warning", tr!("alert.warning")),
        ("caution", tr!("alert.caution")),
    ]
    .iter()
    .map(|(k, t)| {
        format!(
            ".markdown-alert-{k}::before {{ content: \"{}\"; }}\n",
            t.replace('"', "")
        )
    })
    .collect();
    let extra = format!("<style>@page {{ size: {paper}; margin: 16mm 14mm; }}\n{titles}</style>\n");
    let base = match base {
        Some(b) => format!("<base href=\"{}/\">\n", escape(&file_url(b))),
        None => String::new(),
    };
    format!(
        "<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{}</title>\n{base}<style>{CSS}</style>\n{extra}\n</head>\n<body>\n<main>\n{body}</main>\n</body>\n</html>\n",
        escape(title)
    )
}

fn code_html(sets: &crate::highlight::Sets, lang: &str, code: &str) -> String {
    let class = if lang.is_empty() {
        String::new()
    } else {
        format!(" class=\"language-{}\"", escape(lang))
    };
    let Some(syn) = crate::highlight::syntax(&sets.syntaxes, lang) else {
        return format!("<pre><code{class}>{}</code></pre>\n", escape(code));
    };
    let mut hl = HighlightLines::new(syn, &sets.light);
    let mut out = format!("<pre><code{class}>");
    for line in LinesWithEndings::from(code) {
        match hl
            .highlight_line(line, &sets.syntaxes)
            .ok()
            .and_then(|r| styled_line_to_highlighted_html(&r, IncludeBackground::No).ok())
        {
            Some(h) => out.push_str(&h),
            None => out.push_str(&escape(line)),
        }
    }
    out.push_str("</code></pre>\n");
    out
}

/// Letter in the US and Canada (and a few more), A4 elsewhere: as the locale says.
fn paper() -> &'static str {
    let loc = ["LC_PAPER", "LC_ALL", "LANG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    let region = loc
        .split(['.', '@'])
        .next()
        .unwrap_or("")
        .rsplit('_')
        .next()
        .unwrap_or("");
    if ["US", "CA", "MX", "PH", "CL", "CO", "VE"].contains(&region) {
        "letter"
    } else {
        "A4"
    }
}

/// `file://` URL of an absolute path, percent-encoded.
fn file_url(p: &Path) -> String {
    let mut out = String::from("file://");
    for b in p.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Browsers that can print a page to PDF without a window (`--headless --print-to-pdf`).
const CHROMIUMS: &[&str] = &[
    "chromium",
    "chromium-browser",
    "google-chrome-stable",
    "google-chrome",
    "microsoft-edge-stable",
    "microsoft-edge",
    "brave",
    "brave-browser",
    "vivaldi-stable",
    "opera",
];

fn on_path(cmd: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file()))
}

/// Whether any PDF printer is installed.
pub fn pdf_available() -> bool {
    CHROMIUMS
        .iter()
        .chain(&["wkhtmltopdf", "weasyprint"])
        .any(|c| on_path(c))
}

/// Run `c` for at most `limit`; true when it exits with success.
fn run(mut c: Command, limit: Duration) -> bool {
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let Ok(mut child) = c.spawn() else {
        return false;
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return st.success(),
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// Write `text` as a PDF at `out`. Blocks (seconds): call it on a thread.
pub fn pdf(title: &str, text: &str, base: Option<&Path>, out: &Path) -> Result<(), String> {
    let dir = w11ui::instance::dir(crate::APP_ID).join(format!("pdf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let page = dir.join("page.html");
    std::fs::write(&page, html(title, text, base)).map_err(|e| e.to_string())?;
    // write next to the target first, so a failed run never leaves half a file
    let tmp: PathBuf = out.with_extension("pdf.part");
    let _ = std::fs::remove_file(&tmp);
    let limit = Duration::from_secs(90);
    let mut ok = false;
    for b in CHROMIUMS.iter().filter(|c| on_path(c)) {
        let mut c = Command::new(b);
        c.args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-extensions",
            "--no-pdf-header-footer",
            "--hide-scrollbars",
        ])
        // own profile: never talks to a browser the user has open
        .arg(format!("--user-data-dir={}", dir.join("profile").display()))
        .arg(format!("--print-to-pdf={}", tmp.display()))
        .arg(file_url(&page));
        if run(c, limit) && tmp.is_file() {
            ok = true;
            break;
        }
    }
    if !ok && on_path("wkhtmltopdf") {
        let mut c = Command::new("wkhtmltopdf");
        c.args([
            "--quiet",
            "--enable-local-file-access",
            "--encoding",
            "utf-8",
        ])
        .arg(&page)
        .arg(&tmp);
        ok = run(c, limit) && tmp.is_file();
    }
    if !ok && on_path("weasyprint") {
        let mut c = Command::new("weasyprint");
        c.arg(&page).arg(&tmp);
        ok = run(c, limit) && tmp.is_file();
    }
    let _ = std::fs::remove_dir_all(&dir);
    if !ok {
        let _ = std::fs::remove_file(&tmp);
        return Err(tr!("err.pdf_tool"));
    }
    std::fs::rename(&tmp, out).map_err(|e| e.to_string())
}
