//! Searches all text files in a folder, in the background.

use crate::find::{MAX_MATCHES, Query};
use crate::{MAX_TEXT_SIZE, files, source};
use ignore::WalkBuilder;
use ignore::overrides::{Override, OverrideBuilder};
use std::collections::HashMap;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};

/// How many letters around a match to compare to recognise it elsewhere.
const CONTEXT: usize = 20;
/// The length of the text to show around a match, in characters.
const SHOWN_BEFORE: usize = 24;
const SHOWN_AFTER: usize = 160;

/// A match in a file.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// The place in the text, in characters.
    pub range: Range<usize>,
    /// The position among all matches in the file, as a fraction.
    pub position: f64,
    /// Letters before and after it on the same line.
    pub context: (String, String),
    pub line: usize,
    /// The line, split at the match.
    pub shown: [String; 3],
}

#[derive(Debug)]
pub struct FileHits {
    pub path: PathBuf,
    pub hits: Vec<Hit>,
}

#[derive(Debug)]
pub enum Message {
    File(FileHits),
    /// Whether there were too many matches to look any further.
    Done {
        is_cut_off: bool,
    },
}

/// Which files to search.
pub struct Scope {
    root: PathBuf,
    include: Override,
    exclude: Override,
    /// The texts of files with unsaved changes.
    unsaved: HashMap<PathBuf, String>,
}

impl Scope {
    /// `include` and `exclude` are lists of patterns like `*.md, docs`. Fails
    /// with a message if one is not valid.
    pub fn new(
        root: &Path,
        include: &str,
        exclude: &str,
        unsaved: HashMap<PathBuf, String>,
    ) -> Result<Self, String> {
        // Patterns to include would bring back hidden and ignored files if the
        // search itself knew about them.
        let globs = |patterns: &str, prefix: &str| {
            let mut globs = OverrideBuilder::new(root);
            for pattern in patterns.split(',') {
                let pattern = pattern.trim().trim_end_matches('/');
                if pattern.is_empty() {
                    continue;
                }
                // Like in VS Code, a pattern matches files and folders at any
                // depth, unless it starts with `./`.
                let pattern = match pattern.strip_prefix("./") {
                    Some(pattern) => format!("/{pattern}"),
                    None => format!("**/{}", pattern.trim_start_matches('/')),
                };
                for glob in [
                    format!("{prefix}{pattern}"),
                    format!("{prefix}{pattern}/**"),
                ] {
                    globs.add(&glob).map_err(|error| error.to_string())?;
                }
            }
            globs.build().map_err(|error| error.to_string())
        };
        Ok(Self {
            root: root.to_owned(),
            include: globs(include, "")?,
            exclude: globs(exclude, "!")?,
            unsaved,
        })
    }
}

/// A running search, which stops when this is dropped.
pub struct Search {
    pub messages: Receiver<Message>,
    is_cancelled: Arc<AtomicBool>,
}

impl Drop for Search {
    fn drop(&mut self) {
        self.is_cancelled.store(true, Ordering::Relaxed);
    }
}

pub fn start(query: Query, scope: Scope) -> Search {
    let (sender, messages) = channel();
    let is_cancelled = Arc::new(AtomicBool::new(false));
    let stop = is_cancelled.clone();
    std::thread::spawn(move || {
        let mut left = MAX_MATCHES;
        // Like the file tree, this leaves out hidden files. It also leaves out
        // what Git ignores.
        let walk = WalkBuilder::new(&scope.root)
            .overrides(scope.exclude)
            .sort_by_file_name(|a, b| a.cmp(b))
            .build();
        for entry in walk {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            // Folders that cannot be read are left out.
            let Ok(entry) = entry else { continue };
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                continue;
            }
            let path = entry.into_path();
            if !scope.include.is_empty() && !scope.include.matched(&path, false).is_whitelist() {
                continue;
            }
            let unsaved = scope.unsaved.get(&path).cloned();
            let text = unsaved.or_else(|| read(&path));
            let Some(text) = text else { continue };
            let mut hits = hits(&query, &text, files::is_markdown(&path));
            hits.truncate(left);
            left -= hits.len();
            if !hits.is_empty() && sender.send(Message::File(FileHits { path, hits })).is_err() {
                return;
            }
            if left == 0 {
                break;
            }
        }
        // Nobody may be listening any more.
        let _ = sender.send(Message::Done {
            is_cut_off: left == 0,
        });
    });
    Search {
        messages,
        is_cancelled,
    }
}

/// The text of a file, as the editor shows it, if it is one.
fn read(path: &Path) -> Option<String> {
    if files::image_type(path).is_some() {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_TEXT_SIZE as u64 {
        return None;
    }
    // The start is enough to recognise most other files.
    let mut bytes = Vec::new();
    file.by_ref().take(8192).read_to_end(&mut bytes).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    file.read_to_end(&mut bytes).ok()?;
    match source::decode(&bytes) {
        Some((text, _)) => Some(text),
        None if bytes.contains(&0) => None,
        None => Some(String::from_utf8_lossy(&bytes).into_owned()),
    }
}

fn hits(query: &Query, text: &str, is_markdown: bool) -> Vec<Hit> {
    let matches = query.find(text);
    if matches.is_empty() {
        return Vec::new();
    }
    let count = matches.len() as f64;
    let mut hits = Vec::new();
    // Follow the text along with the matches, which are in order.
    let (mut line, mut line_start, mut line_byte) = (1, 0, 0);
    let (mut position, mut byte) = (0, 0);
    for (index, range) in matches.into_iter().enumerate() {
        let mut end_byte = byte;
        for c in text[byte..].chars() {
            if position == range.end {
                break;
            }
            if position == range.start {
                byte = end_byte;
            }
            position += 1;
            end_byte += c.len_utf8();
            if c == '\n' && position <= range.start {
                (line, line_start, line_byte) = (line + 1, position, end_byte);
            }
        }
        debug_assert!(line_start <= range.start);
        let before = &text[line_byte..byte];
        let found = &text[byte..end_byte];
        let after = text[end_byte..].split('\n').next().unwrap_or_default();
        hits.push(Hit {
            position: index as f64 / count,
            context: context(before, after, is_markdown),
            line,
            shown: shown(before, found, after),
            range: range.clone(),
        });
        // Go on right after the match. Lines that it spans count as well.
        for (offset, _) in found.match_indices('\n') {
            line += 1;
            line_byte = byte + offset + 1;
            line_start = range.start + found[..=offset].chars().count();
        }
        byte = end_byte;
    }
    hits
}

fn shown(before: &str, found: &str, after: &str) -> [String; 3] {
    let before = before.trim_start();
    let skipped = before.chars().count().saturating_sub(SHOWN_BEFORE);
    let mut start: String = before.chars().skip(skipped).collect();
    if skipped > 0 {
        start.insert(0, '…');
    }
    let first_line = found.split('\n').next().unwrap_or_default();
    [
        start,
        first_line.chars().take(SHOWN_AFTER).collect(),
        after.chars().take(SHOWN_AFTER).collect(),
    ]
}

/// The letters next to a match. Markup is left out, as the preview does not
/// show it.
fn context(before: &str, after: &str, is_markdown: bool) -> (String, String) {
    let letters = |text: &str| {
        let mut letters = String::new();
        let mut rest = text;
        while is_markdown && let Some(start) = rest.find("](") {
            letters += &rest[..start];
            rest = &rest[start + 2..];
            rest = rest.find(')').map_or(rest, |end| &rest[end + 1..]);
        }
        letters += rest;
        letters.retain(char::is_alphanumeric);
        letters.to_lowercase()
    };
    let before = letters(before);
    let skipped = before.chars().count().saturating_sub(CONTEXT);
    (
        before.chars().skip(skipped).collect(),
        letters(after).chars().take(CONTEXT).collect(),
    )
}

/// Finds a match again in the text of the preview, among other matches there.
/// Returns `None` if it does not seem to be there, like the address of a link.
///
/// The web view has a script that does the same.
pub fn nearest(text: &str, matches: &[Range<usize>], hit: &Hit) -> Option<usize> {
    let characters: Vec<char> = text.chars().collect();
    let (before, after) = &hit.context;
    let score = |range: &Range<usize>| {
        let letters = |c: &&char| c.is_alphanumeric();
        let lower = |c: &char| c.to_lowercase();
        let left = characters[..range.start].iter().rev().filter(letters);
        let left = left.flat_map(lower).zip(before.chars().rev());
        let right = characters[range.end..].iter().filter(letters);
        let right = right.flat_map(lower).zip(after.chars());
        left.take_while(|(a, b)| a == b).count() + right.take_while(|(a, b)| a == b).count()
    };
    let scores: Vec<usize> = matches.iter().map(score).collect();
    let best = *scores.iter().max()?;
    if best < hit.required_score() {
        return None;
    }
    // Equal lines are told apart by their order.
    let expected = hit.position * matches.len() as f64;
    let distance = |index: usize| (index as f64 - expected).abs();
    (0..matches.len())
        .filter(|&index| scores[index] == best)
        .min_by(|&a, &b| distance(a).total_cmp(&distance(b)))
}

impl Hit {
    /// How many letters have to be the same at least.
    pub fn required_score(&self) -> usize {
        let (before, after) = &self.context;
        (before.chars().count() + after.chars().count()).min(3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::Options;

    fn query(text: &str) -> Query {
        Query::new(text, Options::default(), false).unwrap()
    }

    #[test]
    fn describes_matches() {
        let text = "żaba\n  one apple [pie](apple.md) x\n\nApple\n";
        let hits = hits(&query("apple"), text, true);
        let places: Vec<_> = hits
            .iter()
            .map(|hit| (hit.line, hit.range.clone()))
            .collect();
        assert_eq!(places, [(2, 11..16), (2, 23..28), (4, 36..41)]);
        assert_eq!(hits[0].shown, ["one ", "apple", " [pie](apple.md) x"]);
        assert_eq!(hits[0].context, ("one".into(), "piex".into()));
        // The preview has the first and the last.
        let preview = "żaba\none apple pie x\nApple\n";
        let matches = query("apple").find(preview);
        let found = hits.iter().map(|hit| nearest(preview, &matches, hit));
        assert_eq!(found.collect::<Vec<_>>(), [Some(0), None, Some(1)]);
    }

    #[test]
    fn follows_matches_across_lines() {
        let options = Options {
            is_regex: true,
            ..Options::default()
        };
        let query = Query::new(r"a\nb|c", options, false).unwrap();
        let hits = hits(&query, "x a\nb c\nc", false);
        let lines: Vec<_> = hits.iter().map(|hit| hit.line).collect();
        assert_eq!(lines, [1, 2, 3]);
        assert_eq!(hits[1].shown, ["b ", "c", ""]);
    }

    #[test]
    fn tells_equal_lines_apart() {
        let text = "Some text.\n".repeat(10);
        let query = query("text");
        let matches = query.find(&text);
        for (index, hit) in hits(&query, &text, false).iter().enumerate() {
            assert_eq!(nearest(&text, &matches, hit), Some(index));
        }
    }

    #[test]
    fn searches_the_right_files() {
        let root = std::env::temp_dir().join(format!("find-files-{}", std::process::id()));
        for folder in ["docs/api", ".git", "target"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        for (name, text) in [
            ("a.md", "word word"),
            ("b.txt", "Word\r\nword"),
            ("none.md", "nothing"),
            ("docs/c.md", "word"),
            ("docs/api/d.md", "word"),
            (".hidden.md", "word"),
            ("target/e.md", "word"),
            (".gitignore", "target\n"),
            ("binary", "word\0"),
            ("pic.svg", "word"),
        ] {
            std::fs::write(root.join(name), text).unwrap();
        }
        let find = |include, exclude, unsaved: Option<_>| {
            let scope = Scope::new(&root, include, exclude, HashMap::from_iter(unsaved)).unwrap();
            let search = start(query("word"), scope);
            let mut found = Vec::new();
            for message in search.messages.iter() {
                if let Message::File(file) = message {
                    let path = file.path.strip_prefix(&root).unwrap();
                    found.push(format!("{} {}", path.display(), file.hits.len()));
                }
            }
            found.join(", ")
        };
        let all = "a.md 2, b.txt 2, docs/api/d.md 1, docs/c.md 1";
        assert_eq!(find("", "", None), all);
        assert_eq!(
            find("*.md", "", None),
            "a.md 2, docs/api/d.md 1, docs/c.md 1"
        );
        assert_eq!(find("docs", "", None), "docs/api/d.md 1, docs/c.md 1");
        assert_eq!(find("./docs/*.md, *.txt", "", None), "b.txt 2, docs/c.md 1");
        assert_eq!(find("", "api/, *.txt", None), "a.md 2, docs/c.md 1");
        let unsaved = Some((root.join("none.md"), "word".to_owned()));
        assert_eq!(find("none.md", "", unsaved), "none.md 1");
        assert!(Scope::new(&root, "a{b", "", HashMap::new()).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
