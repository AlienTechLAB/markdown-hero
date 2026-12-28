//! Turns Markdown into a complete HTML page.

use crate::diagram;
use crate::links::{self, Links};
use comrak::{Options, markdown_to_html};
use std::path::Path;

const CSS: &str = include_str!("style.css");

/// Renders GitHub-flavoured Markdown as a page.
///
/// Raw HTML is kept because many READMEs rely on it. The page's content
/// security policy, plus the web view removing all scripts, keeps it inert.
///
/// Also returns the links, to find them on the printed pages.
pub fn document(markdown: &str) -> (String, Links) {
    let (html, links) = links::mark(&markdown_to_html(markdown, &options()));
    (page(&html), links)
}

/// The kind of Markdown that the viewer understands.
pub fn options() -> Options<'static> {
    let mut options = Options::default();
    options.extension.table = true;
    options.extension.strikethrough = true;
    options.extension.autolink = true;
    options.extension.tasklist = true;
    options.extension.footnotes = true;
    options.extension.alerts = true;
    options.extension.header_id_prefix = Some(String::new());
    options.extension.front_matter_delimiter = Some("---".into());
    options.render.r#unsafe = true;
    options
}

/// A page to edit, see formatted.rs. It looks like a sheet of paper.
pub fn editable(html: &str, id: u32) -> String {
    let body = format!("<body class=\"sheet\" data-document=\"{id}\">");
    page(html).replacen("<body>", &body, 1)
}

/// A page holding a text file, given as HTML.
pub fn source(html: &str) -> String {
    // HTML ignores the line break after <pre>, but would also ignore the first
    // one of the text if there were none.
    page(&format!("<div class=\"source\"><pre>\n{html}</pre></div>"))
}

pub fn image(data: &[u8], media_type: &str) -> String {
    let data = gtk::glib::base64_encode(data);
    page(&format!(
        "<div class=\"image\"><img src=\"data:{media_type};base64,{data}\"></div>"
    ))
}

/// A page with all pages of a draw.io file.
pub fn diagram(path: &Path, data: &[u8]) -> String {
    page(&format!(
        "<div class=\"image\">{}</div>",
        diagram::body(path, data)
    ))
}

/// A page holding just a centred heading and a line of text.
pub fn message(heading: &str, text: &str) -> String {
    page(&format!(
        "<div class=\"message\"><h1>{}</h1><p>{}</p></div>",
        escape(heading),
        escape(text)
    ))
}

fn page(body: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
         img-src file: data: http: https: drawio:; style-src 'unsafe-inline'\">\
         <style>{CSS}</style></head><body>{body}</body></html>"
    )
}

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_github_extensions() {
        let (html, _) = document("| a |\n|---|\n| b |\n\n- [x] done\n\n~~old~~");
        assert!(html.contains("<table>"));
        assert!(html.contains("type=\"checkbox\""));
        assert!(html.contains("<del>old</del>"));
    }

    #[test]
    fn headings_can_be_linked_to() {
        let (html, links) = document("## Getting Started");
        assert!(html.contains("id=\"getting-started\""));
        assert!(links.target("getting-started").is_some());
    }

    #[test]
    fn front_matter_is_hidden() {
        assert!(
            !document("---\ntitle: secret\n---\n\n# Hi")
                .0
                .contains("secret")
        );
    }

    #[test]
    fn images_are_embedded() {
        assert!(image(b"<svg/>", "image/svg+xml").contains("data:image/svg+xml;base64,PHN2Zy8+"));
    }

    #[test]
    fn messages_are_escaped() {
        assert!(message("x", "<b>").contains("&lt;b&gt;"));
    }
}
