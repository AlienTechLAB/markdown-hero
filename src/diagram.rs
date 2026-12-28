//! Shows draw.io diagrams as pictures, without needing draw.io.
//!
//! Pages refer to them by addresses such as `drawio:///folder/file.drawio`. When
//! the web view asks for one, draw.io's own viewer, which is built in, turns the
//! file into SVG. It runs in a hidden web view that has no access to the network
//! or to files.

use crate::links;
use crate::render::escape;
use crate::webkit::{self, WebView};
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

pub const SCHEME: &str = "drawio";
/// How long drawing may take. Something must be wrong after that.
const LIMIT: Duration = Duration::from_secs(20);

/// Keeps the viewer from looking for diagrams in its page.
const BEFORE: &str = "window.onDrawioViewerLoad = () => {};\n";
const VIEWER: &str = include_str!("../vendor/drawio/viewer-static.min.js");
const STENCILS: &str = include_str!("../vendor/drawio/stencils.min.js");
const DRAW: &str = include_str!("diagram.js");
const PAGE: &str = "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
    <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
    img-src data:; style-src 'unsafe-inline'\"></head><body></body></html>";

/// Shown instead of a file that is not a diagram.
const PROBLEM: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"360\" height=\"60\">\
    <rect width=\"360\" height=\"60\" fill=\"#ffffff\" stroke=\"#a0a7b0\"/>\
    <text x=\"180\" y=\"35\" text-anchor=\"middle\" font-family=\"sans-serif\" \
    font-size=\"14\" fill=\"#59636e\">This diagram cannot be shown.</text></svg>";

type Done = Box<dyn FnOnce(Option<String>)>;

struct Painter {
    web: Rc<WebView>,
    is_ready: Cell<bool>,
    /// Scripts to run once it is ready.
    waiting: RefCell<Vec<(String, Done)>>,
}

thread_local! {
    /// Shared by all windows, and started for the first diagram. It is not
    /// dropped at exit, when GTK is already gone.
    static PAINTER: RefCell<ManuallyDrop<Option<Rc<Painter>>>> =
        const { RefCell::new(ManuallyDrop::new(None)) };
}

/// The address of one page of a diagram.
pub fn address(path: &Path, page: usize) -> String {
    let uri = gio::File::for_path(path).uri();
    let place = uri.strip_prefix("file").unwrap_or(&uri);
    format!("{SCHEME}{place}?page={page}")
}

/// Makes the pictures in a page that are diagrams use such addresses.
pub fn link(html: &str, base_uri: &str) -> String {
    links::replace_pictures(html, |source| {
        let path = links::local_path(source, base_uri)?;
        crate::files::is_diagram(&path).then(|| address(&path, 0))
    })
}

/// The names of the pages in a file.
pub fn page_names(data: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(data);
    let tags = text.split("<diagram").skip(1);
    let tags = tags.filter(|tag| tag.starts_with([' ', '\t', '\r', '\n', '>', '/']));
    tags.map(|tag| links::attribute(tag, "name").unwrap_or_default())
        .collect()
}

/// Answers the web view with the picture at `address`, or `None` if there is no
/// such file.
pub fn load(address: &str, done: impl FnOnce(Option<String>) + 'static) {
    let (place, page) = address.split_once("?page=").unwrap_or((address, "0"));
    let place = place.strip_prefix(SCHEME).unwrap_or(place);
    let path = gio::File::for_uri(&format!("file{place}")).path();
    let Some(data) = path.and_then(|path| std::fs::read(path).ok()) else {
        done(None);
        return;
    };
    let page: usize = page.parse().unwrap_or(0);
    let xml = webkit::quote(&String::from_utf8_lossy(&data));
    draw(&format!("drawDiagram({xml}, {page})"), move |svg| {
        let svg = svg.filter(|svg| !svg.is_empty());
        done(Some(svg.unwrap_or_else(|| PROBLEM.into())));
    });
}

/// Runs a script in the hidden web view.
fn draw(script: &str, done: impl FnOnce(Option<String>) + 'static) {
    // Whatever comes first answers: the result or the time limit.
    let done = Rc::new(Cell::new(Some(done)));
    let late = done.clone();
    glib::timeout_add_local_once(LIMIT, move || {
        if let Some(done) = late.take() {
            forget_painter();
            done(None);
        }
    });
    painter().run(
        script,
        Box::new(move |svg| {
            if let Some(done) = done.take() {
                // The script itself always returns a text.
                if svg.is_none() {
                    forget_painter();
                }
                done(svg);
            }
        }),
    );
}

/// The next diagram gets a new one.
fn forget_painter() {
    let old = PAINTER.with_borrow_mut(|painter| painter.take());
    drop(old);
}

fn painter() -> Rc<Painter> {
    if let Some(painter) = PAINTER.with_borrow(|painter| (**painter).clone()) {
        return painter;
    }
    let painter = Rc::new(Painter {
        web: WebView::new(),
        is_ready: Cell::new(false),
        waiting: RefCell::default(),
    });
    let weak = Rc::downgrade(&painter);
    painter.web.connect_loaded(move || {
        let Some(painter) = weak.upgrade() else {
            return;
        };
        // The answer does not matter: without the viewer, drawing fails too.
        let viewer = [BEFORE, VIEWER, "\n;", STENCILS, "\n;", DRAW, "\n;0"].concat();
        painter.web.read_shared(&viewer, |_| ());
        painter.is_ready.set(true);
        for (script, done) in painter.waiting.take() {
            painter.run(&script, done);
        }
    });
    painter.web.load_html(PAGE, "about:blank", None);
    PAINTER.with_borrow_mut(|current| **current = Some(painter.clone()));
    painter
}

impl Painter {
    fn run(&self, script: &str, done: Done) {
        if self.is_ready.get() {
            self.web.read_shared(script, done);
        } else {
            self.waiting.borrow_mut().push((script.to_owned(), done));
        }
    }
}

/// The body of a page with all pages of a diagram below each other.
pub fn body(path: &Path, data: &[u8]) -> String {
    let names = page_names(data);
    let mut html = String::new();
    for page in 0..names.len().max(1) {
        if names.len() > 1 {
            html += &format!("<h2>{}</h2>", escape(&names[page]));
        }
        let address = links::escape(&address(path, page));
        html += &format!("<p><img src=\"{address}\"></p>");
    }
    html
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_pages() {
        let file = b"<mxfile><diagram id=\"a\" name=\"One &amp; more\">x</diagram>\
            <diagram name=\"Two\"/><diagrams/></mxfile>";
        assert_eq!(page_names(file), ["One & more", "Two"]);
        assert!(page_names(b"<mxGraphModel/>").is_empty());
        let body = body(Path::new("/a b/c.drawio"), file);
        assert!(body.contains("<h2>One &amp; more</h2>"));
        assert!(body.contains("src=\"drawio:///a%20b/c.drawio?page=1\""));
    }

    #[test]
    fn links_only_diagrams() {
        let html = "<p><img src=\"a%20b.drawio\" alt=\"x\"> <img src=\"c.svg\">\
            <img src=\"https://example.org/d.drawio\"><!-- <img src=\"e.dio\"> --></p>";
        let linked = link(html, "file:///f/test.md");
        let new = "<img src=\"drawio:///f/a%20b.drawio?page=0\" \
            data-src=\"a%20b.drawio\" src=\"a%20b.drawio\" alt=\"x\">";
        assert_eq!(
            linked,
            html.replacen("<img src=\"a%20b.drawio\" alt=\"x\">", new, 1)
        );
    }
}
