//! Export a document as a standalone HTML page (GitHub-like style, coloured code).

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
pre code { background: none; padding: 0; font-size: .88em; }
blockquote { margin: 0 0 1em; padding: 0 1em; color: #59636e; border-left: 4px solid #d5d9de; }
table { border-collapse: collapse; margin: 0 0 1em; display: block; overflow: auto; }
th, td { border: 1px solid #d5d9de; padding: 6px 13px; }
th { background: #f0f2f5; } tr:nth-child(2n) td { background: #f8f9fa; }
img { max-width: 100%; } hr { border: 0; height: 3px; background: #d5d9de; }
ul.contains-task-list, li.task-list-item { list-style: none; }
input[type=checkbox] { margin: 0 .4em 0 -1.3em; }
.markdown-alert { padding: .4em 1em; border-left: 4px solid; margin-bottom: 1em; }
.markdown-alert-note { border-color: #0969da; } .markdown-alert-tip { border-color: #1a7f37; }
.markdown-alert-important { border-color: #8250df; } .markdown-alert-warning { border-color: #9a6700; }
.markdown-alert-caution { border-color: #d1242f; }
.footnote-definition { font-size: .875em; color: #59636e; }
@media (prefers-color-scheme: dark) {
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

/// The whole page.
pub fn html(title: &str, text: &str) -> String {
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
                events.push(Event::Html(CowStr::from(code_html(sets, &lang, &buf))));
            }
            (Some(_), _) => {}
            (None, ev) => events.push(ev),
        }
    }
    let mut body = String::new();
    pulldown_cmark::html::push_html(&mut body, events.into_iter());
    format!(
        "<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{}</title>\n<style>{CSS}</style>\n</head>\n<body>\n<main>\n{body}</main>\n</body>\n</html>\n",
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
