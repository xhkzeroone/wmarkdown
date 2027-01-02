# wmarkdown

Windows 11 style Markdown viewer and editor for Linux (KDE Plasma 6 on Wayland first), built on
[`w11ui`](https://github.com/xhkzeroone/w11ui) + egui, with
[`pulldown-cmark`](https://crates.io/crates/pulldown-cmark) for parsing and
[`syntect`](https://crates.io/crates/syntect) for code highlighting. Every file is a tab in the
title bar, like the other w11ui apps. The binary is `wmd`.

- **Big documents stay instant**: a 1.8 MB file with 6 000 headings opens in 0.12 s, and a key
  typed in it takes 6–8 ms even with the preview beside it (it was 440 ms): typing comes first,
  the preview and the outline catch up when you pause. See [Large files](#large-files).
- **Split** editing with the preview scrolled along, an outline to jump through headings, a
  **minimap** beside the editor (View › Minimap), export to HTML and PDF.

![A Markdown file with an outline, an image and a table](docs/screenshots/main.png)

| Split: source and preview, scrolled together | Find |
| --- | --- |
| ![Split mode](docs/screenshots/split.png) | ![Find](docs/screenshots/find.png) |
| **Code, tables, footnotes** | **Vietnamese interface** |
| ![Code blocks and a table](docs/screenshots/code.png) | ![Vietnamese](docs/screenshots/vietnamese.png) |

```sh
git clone --recursive https://github.com/xhkzeroone/wmarkdown.git   # w11ui is a submodule
cd wmarkdown
cargo run --release -- README.md
./install.sh                     # install for this user (~/.local/bin/wmd, menu entry, icon)
```

In an existing clone, `git submodule update --init` fetches `w11ui/`.

Command line: `wmd [FILE…]`. When a window is already open, the files open in it as new tabs
(in the window used last). That window is brought to the front; when it cannot be (on Wayland, started without an activation token, e.g. from a terminal), a new window opens instead. `wmd --new-window` always opens a new window.

`install.sh` adds wmarkdown to the *Open With* list of Markdown files (`text/markdown`) but does
not make it the default app. To make it the default:

```sh
xdg-mime default wmarkdown.desktop text/markdown
```

## Features
- **View**, **Edit** and **Split** modes (the eye, pencil and two-pane buttons at the top right,
  or Ctrl+1/2/3). In Split the editor is on the left and the preview on the right, scrolled
  together, and the divider can be dragged.
- The preview draws headings, paragraphs, **bold** / *italic* / ~~strike~~ / `code`,
  sub- and superscript, nested lists, task lists (click a box to tick it in the file), quotes,
  GitHub alerts (`> [!NOTE]`, `[!TIP]`, `[!WARNING]` …), rules, tables with alignment,
  footnotes with back links, images (paths relative to the file's folder, PNG / JPEG / GIF /
  SVG / WebP) and simple inline HTML (`<img>`, `<br>`, `<b>`, `<sub>`, `align="center"`).
  The text can be selected and copied.
- Code blocks are highlighted for the language of the fence, with a copy button.
- Links open with the system (`xdg-open`); a link to another `.md` file opens it in a tab,
  `#anchors` jump to the heading.
- Outline in a sidebar, built from the headings; click to jump. The heading in view is marked.
- Find (Ctrl+F, F3, Shift+F3) in the preview and the editor, all matches highlighted.
- Zoom (Ctrl + / Ctrl − / Ctrl+0, or Ctrl+wheel).
- Save, Save As. Keeps the file's line endings (LF or CRLF) and BOM.
- Export to HTML (one page with highlighted code and a light/dark stylesheet) or to PDF (A4, or
  Letter where the locale uses it). PDF export prints that page with a Chromium-based browser
  without opening a window (Chromium, Google Chrome, Microsoft Edge, Brave, Vivaldi; its own
  temporary profile, so an open browser is not touched), or with `wkhtmltopdf` or
  `weasyprint`; one of them must be installed.
- A file changed outside the app reloads by itself; if it has unsaved changes too, a bar asks
  which one to keep.
- Closing a tab or the window with unsaved changes asks first (Save, Don't save, Cancel).
- Tabs: drag to reorder, drag a tab out of the strip for a new window, or onto another
  wmarkdown window to move it there. Drop files onto the window to open them.
- Each window remembers its tabs (also unsaved text) for the next start, and there is a list of
  recent files.
- Input methods (fcitx5, ibus) through text-input-v3, preedit drawn at the cursor.
- Plasma Global Menu (File, Edit, View, Help) when the Global Menu applet or the decoration
  button is used.
- KDE accent color, light and dark theme following the system. English and Vietnamese.

## Large files
Long documents (changelogs, generated docs, books in one file) open at once and typing in them
stays instant; the rest of the window catches up when you pause:

- **The editor lays out only what is on screen.** Files over 128 KB are edited through a window
  of about 800 lines around the view (room left for the rest, moved as you scroll), with its own
  undo history; Ctrl+A still selects the whole file.
- **Typing comes first.** While you type, the preview, outline, word count and minimap keep what
  they showed and follow 1.5 s after typing pauses.
- **The preview lays out only what changed.** Block heights are kept by what each block is made
  of, so after an edit only the changed blocks are laid out again; blocks far off screen that were
  never shown get an estimated height instead of being laid out on opening.
- The outline draws only the headings on screen, even with thousands of them.

Measured here with a 1.8 MB file (96 000 lines, 6 000 headings):

| | Before | Now |
|---|---|---|
| Open (first frame) | 0.5–1.4 s | 0.12 s |
| One key typed (Edit / Split) | 85 / 440 ms | 6–8 ms |

## Live tile

On the [wdock](https://github.com/xhkzeroone/wdock) Start screen: the last three documents
opened or saved, each its first heading (or file name) and first lines of text without the
Markdown marks (code, tables, HTML and front matter left out). `wmd --tile` writes it; the dock
runs it every half hour (`X-W11-Tile`), a window writes it when a document is opened or saved.

## Shortcuts

| Keys | Action |
| --- | --- |
| Ctrl+N / Ctrl+Shift+N | New tab / new window |
| Ctrl+O | Open |
| Ctrl+S / Ctrl+Shift+S | Save / Save As |
| Ctrl+Shift+E / Ctrl+Shift+P | Export to HTML / PDF |
| F5 | Reload from disk |
| Ctrl+W / Ctrl+Shift+W | Close tab / close window |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Ctrl+1 / Ctrl+2 / Ctrl+3 | View / Edit / Split |
| Ctrl+E | Switch between View and Edit |
| Ctrl+Shift+O | Show or hide the outline |
| Ctrl+F, F3, Shift+F3 | Find, next, previous |
| Ctrl+B / Ctrl+I / Ctrl+Shift+C / Ctrl+K | Bold / italic / inline code / link (in the editor) |
| Ctrl+= / Ctrl+- / Ctrl+0 | Zoom in / out / reset |

## Files
- Settings: `~/.config/wmarkdown/settings.json`
- Sessions (open tabs per window): `~/.local/share/wmarkdown/session/`

## License
GPL-3.0-or-later
