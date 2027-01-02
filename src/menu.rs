//! Actions and the menus (in-window menu bar and Plasma global menu share the same list).

use w11ui::MenuItem as M;

use crate::doc::Mode;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    NewTab,
    /// The start page (open, new, recent files) in a new tab: "+" and Ctrl+T
    StartTab,
    NewWindow,
    Open,
    OpenRecent(usize),
    ClearRecent,
    Save,
    SaveAs,
    ExportHtml,
    ExportPdf,
    Reload,
    OpenFolder,
    CopyPath,
    CloseTab,
    CloseWindow,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Find,
    FindNext,
    FindPrev,
    Bold,
    Italic,
    InlineCode,
    Link,
    SetMode(Mode),
    ToggleMode,
    ToggleOutline,
    ToggleMinimap,
    ToggleStatusBar,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    SetLanguage(usize),
    About,
    NextTab,
    PrevTab,
}

pub struct MenuState {
    pub mode: Mode,
    pub outline: bool,
    pub status_bar: bool,
    pub minimap: bool,
    pub has_path: bool,
    pub recent: Vec<String>,
    pub lang: String,
}

/// One entry of the menus.
pub enum Entry {
    Item {
        label: String,
        action: Action,
        keys: &'static [&'static str],
        enabled: bool,
        icon: &'static str,
        check: Option<bool>,
    },
    Sub {
        label: String,
        children: Vec<Entry>,
    },
    Sep,
}

fn item(label: String, action: Action, keys: &'static [&'static str], icon: &'static str) -> Entry {
    Entry::Item {
        label,
        action,
        keys,
        enabled: true,
        icon,
        check: None,
    }
}

impl Entry {
    fn enabled(mut self, e: bool) -> Self {
        if let Entry::Item { enabled, .. } = &mut self {
            *enabled = e;
        }
        self
    }
    fn checked(mut self, c: bool) -> Self {
        if let Entry::Item { check, .. } = &mut self {
            *check = Some(c);
        }
        self
    }
}

/// Shortcut text as shown in the in-window menu ("Ctrl+Shift+S").
pub fn keys_text(keys: &[&str]) -> String {
    keys.iter()
        .map(|k| match *k {
            "Control" => "Ctrl".to_string(),
            "=" => "+".to_string(),
            k if k.len() == 1 => k.to_uppercase(),
            k => k.to_string(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

pub fn build(st: &MenuState) -> Vec<(String, Vec<Entry>)> {
    use Action::*;
    let mut recent: Vec<Entry> = st
        .recent
        .iter()
        .enumerate()
        .map(|(i, l)| item(l.clone(), OpenRecent(i), &[], ""))
        .collect();
    if recent.is_empty() {
        recent.push(item(tr!("act.no_recent"), ClearRecent, &[], "").enabled(false));
    } else {
        recent.push(Entry::Sep);
        recent.push(item(
            tr!("act.clear_recent"),
            ClearRecent,
            &[],
            "edit-clear-history",
        ));
    }
    let file = vec![
        item(tr!("act.new_tab"), NewTab, &["Control", "n"], "tab-new"),
        item(
            tr!("act.new_window"),
            NewWindow,
            &["Control", "Shift", "n"],
            "window-new",
        ),
        item(tr!("act.open"), Open, &["Control", "o"], "document-open"),
        Entry::Sub {
            label: tr!("act.recent"),
            children: recent,
        },
        Entry::Sep,
        item(tr!("act.save"), Save, &["Control", "s"], "document-save"),
        item(
            tr!("act.save_as"),
            SaveAs,
            &["Control", "Shift", "s"],
            "document-save-as",
        ),
        item(
            tr!("act.export_html"),
            ExportHtml,
            &["Control", "Shift", "e"],
            "document-export",
        ),
        item(
            tr!("act.export_pdf"),
            ExportPdf,
            &["Control", "Shift", "p"],
            "application-pdf",
        ),
        Entry::Sep,
        item(tr!("act.reload"), Reload, &["F5"], "view-refresh").enabled(st.has_path),
        item(
            tr!("act.open_folder"),
            OpenFolder,
            &[],
            "document-open-folder",
        )
        .enabled(st.has_path),
        item(tr!("act.copy_path"), CopyPath, &[], "edit-copy-path").enabled(st.has_path),
        Entry::Sep,
        item(
            tr!("act.close_tab"),
            CloseTab,
            &["Control", "w"],
            "tab-close",
        ),
        item(
            tr!("act.close_window"),
            CloseWindow,
            &["Control", "Shift", "w"],
            "window-close",
        ),
    ];
    let ed = st.mode.shows_editor();
    let edit = vec![
        item(tr!("act.undo"), Undo, &["Control", "z"], "edit-undo").enabled(ed),
        item(tr!("act.redo"), Redo, &["Control", "y"], "edit-redo").enabled(ed),
        Entry::Sep,
        item(tr!("act.cut"), Cut, &["Control", "x"], "edit-cut").enabled(ed),
        item(tr!("act.copy"), Copy, &["Control", "c"], "edit-copy"),
        item(tr!("act.paste"), Paste, &["Control", "v"], "edit-paste").enabled(ed),
        item(
            tr!("act.select_all"),
            SelectAll,
            &["Control", "a"],
            "edit-select-all",
        )
        .enabled(ed),
        Entry::Sep,
        item(tr!("act.find"), Find, &["Control", "f"], "edit-find"),
        item(tr!("act.find_next"), FindNext, &["F3"], "go-down-search"),
        item(
            tr!("act.find_prev"),
            FindPrev,
            &["Shift", "F3"],
            "go-up-search",
        ),
        Entry::Sep,
        Entry::Sub {
            label: tr!("act.format"),
            children: vec![
                item(tr!("act.bold"), Bold, &["Control", "b"], "format-text-bold").enabled(ed),
                item(
                    tr!("act.italic"),
                    Italic,
                    &["Control", "i"],
                    "format-text-italic",
                )
                .enabled(ed),
                item(
                    tr!("act.inline_code"),
                    InlineCode,
                    &["Control", "Shift", "c"],
                    "format-text-code",
                )
                .enabled(ed),
                item(tr!("act.link"), Link, &["Control", "k"], "insert-link").enabled(ed),
            ],
        },
    ];
    let langs: Vec<Entry> = w11ui::i18n::LANGUAGES
        .iter()
        .enumerate()
        .map(|(i, (code, name))| {
            item((*name).into(), SetLanguage(i), &[], "").checked(st.lang == *code)
        })
        .collect();
    let view = vec![
        item(
            tr!("mode.view"),
            SetMode(Mode::View),
            &["Control", "1"],
            "view-preview",
        )
        .checked(st.mode == Mode::View),
        item(
            tr!("mode.edit"),
            SetMode(Mode::Edit),
            &["Control", "2"],
            "document-edit",
        )
        .checked(st.mode == Mode::Edit),
        item(
            tr!("mode.split"),
            SetMode(Mode::Split),
            &["Control", "3"],
            "view-split-left-right",
        )
        .checked(st.mode == Mode::Split),
        item(tr!("act.toggle_mode"), ToggleMode, &["Control", "e"], ""),
        Entry::Sep,
        item(
            tr!("act.outline"),
            ToggleOutline,
            &["Control", "Shift", "o"],
            "",
        )
        .checked(st.outline),
        item(tr!("act.minimap"), ToggleMinimap, &[], "")
            .checked(st.minimap)
            .enabled(st.mode != Mode::View),
        item(tr!("act.status_bar"), ToggleStatusBar, &[], "").checked(st.status_bar),
        Entry::Sep,
        Entry::Sub {
            label: tr!("act.zoom"),
            children: vec![
                item(tr!("act.zoom_in"), ZoomIn, &["Control", "="], "zoom-in"),
                item(tr!("act.zoom_out"), ZoomOut, &["Control", "-"], "zoom-out"),
                item(
                    tr!("act.zoom_reset"),
                    ZoomReset,
                    &["Control", "0"],
                    "zoom-original",
                ),
            ],
        },
        Entry::Sep,
        Entry::Sub {
            label: tr!("menu.language"),
            children: langs,
        },
    ];
    let help = vec![item(tr!("act.about"), About, &[], "help-about")];
    vec![
        (tr!("menu.file"), file),
        (tr!("menu.edit"), edit),
        (tr!("menu.view"), view),
        (tr!("menu.help"), help),
    ]
}

/// Same menus for the Plasma global menu.
pub fn global(menus: &[(String, Vec<Entry>)]) -> Vec<M<Action>> {
    fn conv(e: &Entry) -> M<Action> {
        match e {
            Entry::Sep => M::separator(),
            Entry::Sub { label, children } => {
                M::submenu(label.clone(), children.iter().map(conv).collect())
            }
            Entry::Item {
                label,
                action,
                keys,
                enabled,
                icon,
                check,
            } => {
                let mut m = M::action(label.clone(), *action).enabled(*enabled);
                if !keys.is_empty() {
                    m = m.shortcut(keys);
                }
                if !icon.is_empty() {
                    m = m.icon(icon);
                }
                if let Some(c) = check {
                    m = m.checked(*c);
                }
                m
            }
        }
    }
    menus
        .iter()
        .map(|(l, items)| M::submenu(l.clone(), items.iter().map(conv).collect()))
        .collect()
}
