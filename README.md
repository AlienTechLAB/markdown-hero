<div align="center">

<img src="local.MarkdownHero.svg" width="112" alt="">

# Markdown Hero

Read, edit and print Markdown on Linux, in one small desktop app.

</div>

![A document in Page View, with page thumbnails on the left](docs/page-view.png)

Markdown Hero shows a document as the pages you would print. You can edit those
documents directly, without seeing any Markdown, or switch to the raw text.

## Features

**Reading**

- Page View with thumbnails, or one continuous page
- Tables, task lists, footnotes, alerts and strikethrough, as on GitHub
- Links between documents, with Back and Forward
- Zoom from 50% to 500%, and printing
- Dark and light themes, or the same as your desktop, in the View menu
- Diagrams from draw.io, on their own and as pictures in documents, without
  draw.io installed
- Also opens JPEG, PNG and SVG pictures, and text files with syntax highlighting

**Editing**

- Edit the formatted document, with a toolbar for headings, lists, links and more
- Edit the raw Markdown in a code editor
- Only the blocks you change are rewritten; the rest of the file stays as it was
- Keep several changed files open, marked in red, and save them all at once
- Get a notice when another program changes the open file or its pictures

**Finding things**

- A file tree of the folder you opened
- Double-click a file or folder to rename it
- Right-click a file or folder to open the folder it is in, or to copy its path
- A status bar with the current page, and the path of the file under the pointer
- Find and replace with match case, whole word and regular expressions
- Search across all files in the folder

![Editing the formatted document, in a dark theme](docs/editing.png)

## Install

There are no ready-made downloads in this repository, so build the package
yourself. This works on Debian 13 and should work on other recent distributions
based on Debian.

1. Install [Rust](https://rustup.rs) 1.89 or newer. The version in Debian 13 is
   too old.
2. Install the libraries:

   ```sh
   sudo apt install build-essential pkg-config libgtk-3-dev \
     libwebkit2gtk-4.1-0 libgtksourceview-4-0 libpoppler-glib8t64
   ```

   On releases before Debian 13 and Ubuntu 24.04, the last package is called
   `libpoppler-glib8`.

3. In the project folder, build the package and install it:

   ```sh
   ./build.sh
   sudo apt install ./markdown-hero_*.deb
   ```

To uninstall it, run `sudo apt remove markdown-hero`.

## Use

Start Markdown Hero from the applications menu, or open files and folders from a
terminal:

```sh
markdown-hero notes.md
markdown-hero ~/Documents
```

| Shortcut                       | Action                             |
| ------------------------------ | ---------------------------------- |
| `Ctrl+O` / `Ctrl+Shift+O`      | Open a file / a folder             |
| `Ctrl+E`                       | Edit the formatted document        |
| `Ctrl+Shift+E`                 | Edit the raw Markdown              |
| `Ctrl+S` / `Ctrl+Shift+S`      | Save / save all                    |
| `Ctrl+Z` / `Ctrl+Shift+Z`      | Undo / redo                        |
| `Ctrl+F` / `Ctrl+H`            | Find / replace                     |
| `Ctrl+Shift+F`                 | Search in the folder               |
| `F9`                           | Turn Page View on or off           |
| `Ctrl+B`                       | Side panel, or bold while editing  |
| `Alt+Left` / `Alt+Right`       | Back / forward                     |
| `Ctrl+R` or `F5`               | Reload                             |
| `Ctrl+P`                       | Print                              |

## Good to know

- Unsaved changes are kept in memory only, so save before you shut down.
- Footnotes, alerts and HTML blocks are locked while you edit the formatted
  document. Edit them in the raw Markdown.
- Scripts in documents never run.
- Text files can be up to 5 MB.
- In draw.io diagrams, pictures from the web, formulas and icon sets that draw.io
  keeps as separate pictures, such as Azure's, are missing. A document shows the
  first page of a diagram.

## Development

```sh
cargo run -- README.md
cargo test
```

The app is written in Rust with GTK 3. It uses
[comrak](https://github.com/kivikakk/comrak) to read Markdown, WebKitGTK to lay
it out, Poppler to draw the pages and GtkSourceView for the code editor.

`cargo test` skips the tests that open windows. They need a display; run them
one at a time, for example `cargo test follows_links -- --ignored`.

## License

[MIT](LICENSE)

The draw.io viewer in [vendor/drawio](vendor/drawio) has its own license, the
Apache License 2.0, with extra terms for its icons and shapes.
