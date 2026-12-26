//! Editing a Markdown document as it looks, rather than as text.
//!
//! The web view does the editing, and formatted.js turns the result back into
//! Markdown. To leave the file alone as far as possible, only blocks that have
//! changed are replaced, such as a paragraph or a list. Blocks that would not
//! come back the same are locked.

use crate::render::{self, escape};
use comrak::nodes::{ListDelimType, NodeValue};
use comrak::{Arena, Options, format_html, parse_document};
use std::cell::Cell;
use std::fmt::Write;
use std::ops::Range;

const READ: &str = include_str!("formatted.js");

thread_local! {
    static LAST_ID: Cell<u32> = const { Cell::new(0) };
}

/// A part of the document at the top level.
struct Block {
    /// The first line and the one after the last.
    lines: (usize, usize),
    html: String,
    /// Attributes for formatted.js.
    attributes: String,
    /// Whether it cannot be edited here in any case.
    is_locked: bool,
}

pub struct Document {
    /// Tells its page from those of other documents, which may still be there.
    id: u32,
    lines: Vec<String>,
    blocks: Vec<Block>,
}

fn options() -> Options<'static> {
    let mut options = render::options();
    // The links inside headings would be in the way.
    options.extension.header_id_prefix = None;
    options
}

fn parse(text: &str) -> Vec<Block> {
    let arena = Arena::new();
    let options = options();
    let root = parse_document(&arena, text, &options);
    let mut blocks = Vec::new();
    for node in root.children() {
        let data = node.data.borrow();
        let position = data.sourcepos;
        let mut attributes = String::new();
        let mut is_locked = false;
        let mut html = String::new();
        match &data.value {
            NodeValue::FrontMatter(_) => continue,
            // This may be incomplete, and would then affect what follows.
            NodeValue::HtmlBlock(block) => {
                is_locked = true;
                html = format!("<pre>{}</pre>", escape(&block.literal));
            }
            NodeValue::FootnoteDefinition(_) | NodeValue::Alert(_) => is_locked = true,
            NodeValue::List(list) => {
                let bullet = char::from(list.bullet_char);
                if matches!(bullet, '-' | '*' | '+') {
                    let _ = write!(attributes, " data-bullet=\"{bullet}\"");
                }
                if list.delimiter == ListDelimType::Paren {
                    attributes += " data-delimiter=\")\"";
                }
            }
            NodeValue::CodeBlock(block) => {
                let info = escape(&block.info).replace('"', "&quot;");
                let _ = write!(attributes, " data-info=\"{info}\"");
            }
            _ => {}
        }
        drop(data);
        if html.is_empty() {
            // Writing to a string does not fail.
            let _ = format_html(node, &options, &mut html);
        }
        blocks.push(Block {
            lines: (position.start.line.saturating_sub(1), position.end.line),
            html,
            attributes,
            is_locked,
        });
    }
    // Footnotes come last, wherever they are in the text.
    blocks.sort_by_key(|block| block.lines.0);
    blocks
}

impl Document {
    /// Returns `None` if it is not clear which lines belong to which block.
    pub fn new(text: &str) -> Option<Self> {
        let lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        let mut blocks = parse(text);
        let mut end = 0;
        for block in &mut blocks {
            let (first, last) = &mut block.lines;
            while *last > *first
                && lines
                    .get(*last - 1)
                    .is_some_and(|line| line.trim().is_empty())
            {
                *last -= 1;
            }
            if *first < end || *last <= *first || *last > lines.len() {
                return None;
            }
            end = *last;
        }
        let id = LAST_ID.get() + 1;
        LAST_ID.set(id);
        Some(Self { id, lines, blocks })
    }

    pub fn id(&self) -> u32 {
        self.id
    }

    /// A script that makes the page editable and returns everything.
    pub fn start_script(&self) -> String {
        format!("{READ}(true, '{}')", self.id)
    }

    /// A script that returns what has changed.
    pub fn read_script(&self) -> String {
        format!("{READ}(false, '{}')", self.id)
    }

    #[cfg(test)]
    pub fn blocks(&self) -> impl Iterator<Item = &str> {
        self.blocks.iter().map(|block| block.html.as_str())
    }

    /// The page to edit.
    pub fn html(&self) -> String {
        let mut html = String::new();
        for (index, block) in self.blocks.iter().enumerate() {
            let attributes = &block.attributes;
            let content = block.html.trim_end();
            let _ = write!(
                html,
                "<div data-block=\"{index}\"{attributes}>{content}</div>"
            );
        }
        if self.blocks.is_empty() {
            html += "<p><br></p>";
        }
        render::editable(&html, self.id)
    }

    /// Compares what came back from the page before any change. Returns the
    /// blocks that have to be locked.
    pub fn locked(&self, records: &str) -> Vec<usize> {
        let mut is_faithful = vec![false; self.blocks.len()];
        for (index, _, text) in read(records) {
            if let Some(index) = index
                && let Some(block) = self.blocks.get(index)
            {
                is_faithful[index] = !block.is_locked && is_same(&block.html, text);
            }
        }
        let blocks = is_faithful.iter().enumerate();
        blocks
            .filter(|(_, is_faithful)| !**is_faithful)
            .map(|(index, _)| index)
            .collect()
    }

    /// The lines before a block, such as empty ones, front matter and the
    /// addresses of links. The last gap is after all blocks.
    fn gap(&self, index: usize) -> &[String] {
        let start = index
            .checked_sub(1)
            .map_or(0, |before| self.blocks[before].lines.1);
        let end = self
            .blocks
            .get(index)
            .map_or(self.lines.len(), |block| block.lines.0);
        &self.lines[start..end]
    }

    /// Adds the gaps of blocks that are gone, unless they are empty.
    fn keep<'a>(&'a self, lines: &mut Vec<&'a str>, gaps: Range<usize>) {
        for gap in gaps.map(|index| self.gap(index)) {
            if gap.iter().any(|line| !line.trim().is_empty()) {
                separate(lines);
                lines.extend(gap.iter().map(String::as_str));
            }
        }
    }

    /// Puts the document together from what came back from the page.
    pub fn assemble(&self, records: &str) -> String {
        let mut lines: Vec<&str> = Vec::new();
        let mut next_gap = 0;
        let mut was_changed = false;
        for (index, is_same, text) in read(records) {
            let is_changed = !is_same;
            match index.filter(|index| *index >= next_gap && *index < self.blocks.len()) {
                Some(index) => {
                    if index == next_gap {
                        let gap = self.gap(index);
                        lines.extend(gap.iter().map(String::as_str));
                        if gap.is_empty() && (is_changed || was_changed) {
                            separate(&mut lines);
                        }
                    } else {
                        self.keep(&mut lines, next_gap..index + 1);
                        separate(&mut lines);
                    }
                    next_gap = index + 1;
                }
                None => separate(&mut lines),
            }
            match index
                .and_then(|index| self.blocks.get(index))
                .filter(|_| is_same)
            {
                Some(block) => {
                    let (first, last) = block.lines;
                    lines.extend(self.lines[first..last].iter().map(String::as_str));
                }
                None => lines.extend(text.split('\n')),
            }
            was_changed = is_changed;
        }
        let last = self.blocks.len();
        if next_gap == last {
            lines.extend(self.gap(last).iter().map(String::as_str));
        } else {
            self.keep(&mut lines, next_gap..last + 1);
        }
        // End with a line break, unless the file did not.
        if lines.last().is_some_and(|line| !line.is_empty())
            && self.lines.last().is_some_and(String::is_empty)
        {
            lines.push("");
        }
        lines.join("\n")
    }
}

/// Ends with an empty line, unless this is the start.
fn separate(lines: &mut Vec<&str>) {
    if lines.last().is_some_and(|line| !line.trim().is_empty()) {
        lines.push("");
    }
}

/// Splits what formatted.js returned into block numbers, whether they are the
/// same, and their text.
fn read(records: &str) -> impl Iterator<Item = (Option<usize>, bool, &str)> {
    records.split('\u{1e}').filter_map(|record| {
        let mut fields = record.splitn(3, '\u{1f}');
        let index = fields.next()?.parse().ok();
        Some((index, fields.next()? == "same", fields.next()?))
    })
}

/// Whether a Markdown text still looks the same as a block.
fn is_same(html: &str, text: &str) -> bool {
    // Footnotes only work if there is a definition, and are numbered.
    let mut text = text.to_owned();
    let mut names = Vec::new();
    for part in text.split("[^").skip(1) {
        names.extend(part.split(']').next().map(str::to_owned));
    }
    for name in names {
        let _ = write!(text, "\n\n[^{name}]: x");
    }
    let new: String = parse(&text)
        .iter()
        .filter(|block| !block.html.starts_with("<section class=\"footnotes\""))
        .map(|block| without_footnote_numbers(&block.html))
        .collect();
    new.trim_end() == without_footnote_numbers(html).trim_end()
}

fn without_footnote_numbers(html: &str) -> String {
    let mut result = String::new();
    let mut rest = html;
    while let Some(start) = rest.find("<sup class=\"footnote-ref\">") {
        result += &rest[..start];
        rest = &rest[start..];
        let end = rest.find("</sup>").unwrap_or(rest.len());
        let name = rest[..end]
            .split("href=\"")
            .nth(1)
            .and_then(|name| name.split('"').next());
        result += name.unwrap_or_default();
        rest = &rest[end..];
    }
    result + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "---\ntitle: x\n---\n\n# One\ntext [a]\n\n\n- x\n- y\n\n[a]: b.md\n\nEnd\n";

    /// Records as formatted.js returns them, from numbers or texts.
    fn assemble(records: &[(&str, Option<&str>)]) -> String {
        let records: Vec<String> = records
            .iter()
            .map(|(index, text)| match text {
                Some(text) => format!("{index}\u{1f}new\u{1f}{text}"),
                None => format!("{index}\u{1f}same\u{1f}"),
            })
            .collect();
        Document::new(TEXT)
            .unwrap()
            .assemble(&records.join("\u{1e}"))
    }

    #[test]
    fn keeps_what_has_not_changed() {
        let all = [("0", None), ("1", None), ("2", None), ("3", None)];
        assert_eq!(assemble(&all), TEXT);
        let mut changed = all;
        changed[2].1 = Some("- x\n- z");
        assert_eq!(assemble(&changed), TEXT.replace("- y", "- z"));
        // Blocks without an empty line in between get one.
        changed[0].1 = Some("One");
        let expected = TEXT.replace("- y", "- z").replace("# One\n", "One\n\n");
        assert_eq!(assemble(&changed), expected);
        // New and removed blocks.
        let records = [("0", None), ("", Some("new")), ("3", None)];
        let expected = "---\ntitle: x\n---\n\n# One\n\nnew\n\n\n[a]: b.md\n\nEnd\n";
        let result = assemble(&records);
        assert_eq!(
            result.replace("\n\n\n", "\n\n"),
            expected.replace("\n\n\n", "\n\n")
        );
        let result = assemble(&all[..2]);
        assert!(
            result.contains("text [a]\n\n") && result.contains("[a]: b.md"),
            "{result}"
        );
        assert!(
            !result.contains("End") && result.ends_with('\n'),
            "{result}"
        );
    }

    #[test]
    fn recognises_the_same_text() {
        let html = |text: &str| parse(text)[0].html.clone();
        assert!(is_same(&html("*a* __b__"), "*a* **b**"));
        assert!(!is_same(&html("*a*"), "a"));
        assert!(is_same(&html("a[^n] b\n\n[^n]: note"), "a[^n] b"));
        assert!(!is_same(&html("a[^n] b\n\n[^n]: note"), "a b"));
    }
}
