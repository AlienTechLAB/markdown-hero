//! Finds links and their targets on printed pages.
//!
//! WebKit's PDFs have no links. Instead, each link and each element with an ID
//! is printed in a slightly different colour, which tells where it ended up.

use crate::render;
use gtk::prelude::*;
use gtk::{gio, glib};
use std::collections::HashMap;
use std::path::PathBuf;

/// How many links or targets can be told apart. Beyond this, the colours would
/// get to those of ordinary links and text.
const MAX: usize = 2800;
// The colours count up from these, using the lower half of each channel.
const LINK: [u8; 3] = [0x00, 0x50, 0xc0];
const TARGET: [u8; 3] = [0x10, 0x20, 0x20];

/// The links and targets of a document.
#[derive(Default)]
pub struct Links {
    /// Link destinations as written in the document.
    links: Vec<String>,
    /// The colours of the elements by ID.
    targets: HashMap<String, [u8; 3]>,
}

impl Links {
    /// The destination of the link with this colour.
    pub fn link(&self, color: [u8; 3]) -> Option<&str> {
        self.links.get(index(LINK, color)?).map(String::as_str)
    }

    #[cfg(test)]
    pub fn all(&self) -> &[String] {
        &self.links
    }

    pub fn target(&self, id: &str) -> Option<[u8; 3]> {
        self.targets.get(id).copied()
    }
}

fn color(base: [u8; 3], index: usize) -> [u8; 3] {
    [
        base[0] | (index >> 8 & 0xf) as u8,
        base[1] | (index >> 4 & 0xf) as u8,
        base[2] | (index & 0xf) as u8,
    ]
}

fn index(base: [u8; 3], color: [u8; 3]) -> Option<usize> {
    let mut index = 0;
    for (base, value) in base.into_iter().zip(color) {
        if value & 0xf0 != base {
            return None;
        }
        index = index << 4 | usize::from(value & 0xf);
    }
    Some(index)
}

/// Marks the links and targets in HTML with their print colours, which the
/// style sheet applies.
pub fn mark(html: &str) -> (String, Links) {
    let mut marked = String::with_capacity(html.len() * 5 / 4);
    let mut links = Links::default();
    let mut rest = html;
    let mut last = ' ';
    while let Some(start) = rest.find('<') {
        marked += &rest[..start];
        last = rest[..start].chars().next_back().unwrap_or(last);
        rest = &rest[start..];
        // A lone < is just text.
        let is_tag = |c: char| c.is_ascii_alphabetic() || c == '/' || c == '!';
        let length = if rest[1..].starts_with(is_tag) {
            tag_length(rest)
        } else {
            1
        };
        let (tag, after) = rest.split_at(length);
        rest = after;

        let name_end = tag[1..]
            .find(|c: char| !c.is_ascii_alphanumeric())
            .map_or(tag.len(), |end| end + 1);
        let name = &tag[1..name_end];
        let id = attribute(tag, "id").filter(|_| !name.is_empty());
        // Headings contain an empty link to themselves.
        let href = attribute(tag, "href")
            .filter(|_| name.eq_ignore_ascii_case("a") && !after.starts_with("</a>"));
        let color = if let Some(href) = href.filter(|_| links.links.len() < MAX) {
            links.links.push(href);
            Some(color(LINK, links.links.len() - 1))
        } else if id.is_some() && links.targets.len() < MAX {
            Some(color(TARGET, links.targets.len()))
        } else {
            None
        };
        let Some(color) = color else {
            marked += tag;
            continue;
        };
        if let Some(id) = id {
            links.targets.entry(id).or_insert(color);
        }
        let [r, g, b] = color;
        marked += &tag[..name_end];
        // Poppler only knows the colour of whole words, so links that follow
        // something like a bracket are moved up or down by a hair, which makes
        // them words of their own. Neighbours go in opposite directions.
        let nudge = match links.links.len() % 2 {
            _ if last.is_whitespace() => "",
            0 => ";--nudge:1",
            _ => ";--nudge:-1",
        };
        marked += &format!(" style=\"--mark:#{r:02x}{g:02x}{b:02x}{nudge}\"");
        marked += &tag[name_end..];
    }
    marked += rest;
    (marked, links)
}

/// The addresses of all pictures in HTML.
pub fn pictures(html: &str) -> Vec<String> {
    let mut addresses = Vec::new();
    replace_pictures(html, |address| {
        addresses.push(address.to_owned());
        None
    });
    addresses
}

/// Gives pictures the address that `replace` returns for their old one, if any.
/// The old one is kept in `data-src`.
pub fn replace_pictures(html: &str, mut replace: impl FnMut(&str) -> Option<String>) -> String {
    let mut result = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        result += &rest[..start];
        rest = &rest[start..];
        let is_picture = rest.get(..5).is_some_and(|tag| {
            tag.as_bytes()[..4].eq_ignore_ascii_case(b"<img") && !tag.ends_with('>')
        });
        let length = if is_picture || rest.starts_with("<!--") {
            tag_length(rest)
        } else {
            1
        };
        let mut tag = &rest[..length];
        if is_picture
            && let Some(old) = attribute(tag, "src")
            && let Some(new) = replace(&old)
        {
            // Only the first one of two equal attributes counts.
            let (new, old) = (escape(&new), escape(&old));
            result += &format!("<img src=\"{new}\" data-src=\"{old}\"");
            tag = &tag[4..];
        }
        result += tag;
        rest = &rest[length..];
    }
    result + rest
}

/// The file that an address in a page leads to.
pub fn local_path(address: &str, base_uri: &str) -> Option<PathBuf> {
    let flags = glib::UriFlags::PARSE_RELAXED;
    let uri = glib::Uri::resolve_relative(Some(base_uri), address, flags).ok()?;
    let uri = uri.split(['?', '#']).next()?;
    uri.starts_with("file:")
        .then(|| gio::File::for_uri(uri).path())?
}

/// Escapes the value of an attribute.
pub fn escape(text: &str) -> String {
    render::escape(text).replace('"', "&quot;")
}

/// The length of the tag or comment at the start of `html`.
fn tag_length(html: &str) -> usize {
    if html.starts_with("<!--") {
        return html.find("-->").map_or(html.len(), |end| end + 3);
    }
    let mut quote = None;
    for (position, c) in html.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '>' => return position + 1,
            None if c == '"' || c == '\'' => quote = Some(c),
            None => {}
        }
    }
    html.len()
}

/// The value of an attribute that is in quotes.
pub fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut rest = tag;
    while let Some(equals) = rest.find('=') {
        let found = rest[..equals]
            .split_ascii_whitespace()
            .next_back()
            .unwrap_or_default()
            .eq_ignore_ascii_case(name);
        let value = rest[equals + 1..].trim_ascii_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (value, after) = value[1..].split_once(quote)?;
        if found {
            return Some(unescape(value));
        }
        rest = after;
    }
    None
}

fn unescape(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_found() {
        let html = "<p>1 < 2 <img src=\"a.png\" alt=\"x > y\" /><IMG alt='' src='b&amp;c.svg'>\
                    <!-- <img src=\"no.png\"> --><image src=\"no.png\"> &lt;img src=\"no.png\"&gt; <i";
        assert_eq!(pictures(html), ["a.png", "b&c.svg"]);
    }

    #[test]
    fn pictures_are_found_next_to_letters_of_several_bytes() {
        let html = "<p>Środowisko</p><p>Łódź <img src=\"a.png\"></p>";
        assert_eq!(pictures(html), ["a.png"]);
    }

    #[test]
    fn links_and_targets_can_be_found_by_colour() {
        let html = "<h2 id=\"top\">Top<a href=\"#top\" class=\"anchor\"></a></h2>\
                    <!-- <a href=\"no\">x</a> --><p title=\"a > b\">1 < 2 \
                    <a href=\"a.md?x=1&amp;y#z\" id='back'>żółw</a></p>";
        let (marked, links) = mark(html);
        assert_eq!(links.links, ["a.md?x=1&y#z"]);
        assert_eq!(links.link([0x00, 0x50, 0xc0]), Some("a.md?x=1&y#z"));
        assert_eq!(links.link([0x00, 0x50, 0xc1]), None);
        assert_eq!(links.link([0x1f, 0x23, 0x28]), None);
        assert_eq!(links.target("top"), Some([0x10, 0x20, 0x20]));
        assert_eq!(links.target("back"), Some([0x00, 0x50, 0xc0]));
        let unmarked = marked
            .replace(" style=\"--mark:#102020\"", "")
            .replace(" style=\"--mark:#0050c0\"", "");
        assert_eq!(unmarked, html);
    }

    #[test]
    fn links_are_kept_apart_from_what_comes_before() {
        let is_nudged = |html| mark(html).0.contains("--nudge");
        assert!(is_nudged("<p>See (<b><a href=\"x\">x</a></b>)</p>"));
        assert!(!is_nudged("<p>See <b><a href=\"x\">x</a></b></p>"));
    }

    #[test]
    fn colours_count_up_and_stay_clear_of_the_usual_ones() {
        assert_eq!(index(LINK, color(LINK, 2799)), Some(2799));
        assert!(index(LINK, [0x0a, 0x5f, 0xc4]).unwrap() >= MAX);
        assert!(index(TARGET, [0x1f, 0x23, 0x28]).unwrap() >= MAX);
        let (_, links) = mark(&"<a href=\"x\">x</a>".repeat(MAX + 5));
        assert_eq!(links.links.len(), MAX);
    }
}
