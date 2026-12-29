//! Mermaid diagrams (```` ```mermaid ```` blocks: erDiagram, flowchart, sequenceDiagram, class,
//! state, gantt, pie…), drawn by merman (pure Rust, no browser or Node) to SVG with the text as
//! outlines, so resvg draws it without needing the fonts. Rendered on a worker thread and kept
//! by (source, dark): the first diagram loads the system fonts (about half a second).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone)]
pub enum Diagram {
    /// Being drawn.
    Pending,
    /// The SVG, its `bytes://` uri for egui, and its natural size in points.
    Ready {
        uri: String,
        svg: Arc<[u8]>,
        size: egui::Vec2,
    },
    /// The source has an error (or this kind of diagram is not supported).
    Failed(String),
}

fn cache() -> &'static Mutex<HashMap<u64, Diagram>> {
    static C: OnceLock<Mutex<HashMap<u64, Diagram>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

fn key(src: &str, dark: bool) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    src.hash(&mut h);
    dark.hash(&mut h);
    h.finish()
}

/// The diagram for `src`, drawing it in the background the first time (`ctx` repaints when done).
pub fn get(src: &str, dark: bool, ctx: &egui::Context) -> Diagram {
    let k = key(src, dark);
    let mut c = cache().lock().unwrap();
    if let Some(d) = c.get(&k) {
        return d.clone();
    }
    // a document edited live makes many sources: keep the cache small
    if c.len() > 200 {
        c.clear();
    }
    c.insert(k, Diagram::Pending);
    drop(c);
    let (src, ctx) = (src.to_string(), ctx.clone());
    std::thread::spawn(move || {
        let d = match svg(&src, dark) {
            Ok(svg) => {
                let size = natural_size(&svg);
                Diagram::Ready {
                    uri: format!("bytes://mermaid-{k:016x}.svg"),
                    svg: Arc::from(svg.into_bytes()),
                    size,
                }
            }
            Err(e) => Diagram::Failed(e),
        };
        cache().lock().unwrap().insert(k, d);
        ctx.request_repaint();
    });
    Diagram::Pending
}

/// SVG of a Mermaid source (blocking). `dark`: Mermaid's dark theme, unless the source sets its
/// own with an `%%{init: …}%%` directive.
pub fn svg(src: &str, dark: bool) -> Result<String, String> {
    let src = src.trim();
    let themed;
    let src = if dark && !src.starts_with("%%{") {
        themed = format!("%%{{init: {{\"theme\": \"dark\"}}}}%%\n{src}");
        themed.as_str()
    } else {
        src
    };
    merman::Renderer::new()
        .render_outlined_svg(src)
        .map(|o| strip_background(o.svg()))
        .map_err(|e| e.to_string())
}

/// merman paints the theme's background as a rect over the whole picture, first thing after
/// `<svg …>`: drop it, so the diagram sits on the page's own block colour.
fn strip_background(svg: &str) -> String {
    let Some(open) = svg.find('>') else {
        return svg.to_string();
    };
    let rest = &svg[open + 1..];
    if rest.starts_with("<rect width=") {
        if let Some(end) = rest.find("/>") {
            if !rest[..end].contains(" x=") && !rest[..end].contains(" y=") {
                return format!("{}{}", &svg[..=open], &rest[end + 2..]);
            }
        }
    }
    svg.to_string()
}

/// width × height of the `<svg>` element (its viewBox when they are missing or relative).
fn natural_size(svg: &str) -> egui::Vec2 {
    let head = &svg[..svg.find('>').unwrap_or(svg.len())];
    let attr = |name: &str| -> Option<&str> {
        let i = head.find(&format!(" {name}=\""))? + name.len() + 3;
        Some(&head[i..i + head[i..].find('"')?])
    };
    let num = |v: &str| v.trim_end_matches("px").trim().parse::<f32>().ok();
    if let (Some(w), Some(h)) = (attr("width").and_then(num), attr("height").and_then(num)) {
        return egui::vec2(w, h);
    }
    let vb: Vec<f32> = attr("viewBox")
        .unwrap_or("")
        .split(|c: char| c == ' ' || c == ',')
        .filter_map(|v| v.parse().ok())
        .collect();
    if vb.len() == 4 {
        egui::vec2(vb[2], vb[3])
    } else {
        egui::vec2(400.0, 300.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn er_diagram_renders_to_svg_with_a_size() {
        let s = svg(
            "erDiagram\n  CUSTOMER ||--o{ ORDER : places\n  CUSTOMER { int id PK }",
            false,
        )
        .unwrap();
        assert!(s.starts_with("<svg") || s.contains("<svg"));
        let sz = natural_size(&s);
        assert!(sz.x > 50.0 && sz.y > 50.0, "{sz:?}");
        let head = &s[s.find('>').unwrap() + 1..];
        assert!(
            !head.starts_with("<rect width="),
            "background rect left: {}",
            &head[..60]
        );
    }

    #[test]
    fn bad_source_is_an_error() {
        assert!(svg("erDiagram\n  CUSTOMER ||--o{", false).is_err());
    }
}
