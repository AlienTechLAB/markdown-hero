//! Finds and replaces text, with the options that VS Code has.

use regex::{Captures, Regex, RegexBuilder};
use std::ops::Range;

/// More matches than this are not counted or highlighted.
pub const MAX_MATCHES: usize = 10_000;

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub match_case: bool,
    pub whole_word: bool,
    pub is_regex: bool,
}

/// Which match to go to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// None: only highlight the matches.
    Stay,
    /// The first one from the current place on.
    Here,
    Next,
    Previous,
}

/// The number of matches, and the index of the current one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Found {
    pub count: usize,
    pub current: Option<usize>,
}

pub struct Query {
    text: String,
    options: Options,
    regex: Regex,
}

impl Query {
    /// Fails with a message if the regular expression is not valid.
    ///
    /// `is_rendered` is for text with line breaks that are not in the
    /// document, which then count as spaces.
    pub fn new(text: &str, options: Options, is_rendered: bool) -> Result<Self, String> {
        let mut pattern = if options.is_regex {
            text.to_owned()
        } else if is_rendered {
            with_any_space(text, regex::escape)
        } else {
            regex::escape(text)
        };
        if options.whole_word {
            pattern = format!(r"\b{{start-half}}(?:{pattern})\b{{end-half}}");
        }
        let regex = RegexBuilder::new(&pattern)
            .case_insensitive(!options.match_case)
            .multi_line(true)
            .build()
            .map_err(|error| {
                // The last line has the reason, below a drawing of the place.
                let error = error.to_string();
                let reason = error.lines().last().unwrap_or_default();
                reason.trim_start_matches("error: ").to_owned()
            })?;
        Ok(Self {
            text: text.to_owned(),
            options,
            regex,
        })
    }

    /// The same query for JavaScript, as a pattern and flags. Spaces match any
    /// white space there.
    pub fn script(&self) -> (String, &'static str) {
        let escape = |text: &str| {
            let mut escaped = String::new();
            for c in text.chars() {
                if r"^$\.*+?()[]{}|/".contains(c) {
                    escaped.push('\\');
                }
                escaped.push(c);
            }
            escaped
        };
        let mut pattern = if self.options.is_regex {
            self.text.clone()
        } else {
            with_any_space(&self.text, escape)
        };
        if self.options.whole_word {
            pattern = format!(r"(?<![\p{{L}}\p{{N}}_])(?:{pattern})(?![\p{{L}}\p{{N}}_])");
        }
        (pattern, if self.options.match_case { "gm" } else { "gim" })
    }

    /// The matches, as ranges of characters.
    pub fn find(&self, text: &str) -> Vec<Range<usize>> {
        let mut count = characters(text);
        self.regex
            .find_iter(text)
            .filter(|found| !found.is_empty())
            .take(MAX_MATCHES)
            .map(|found| count(found.start())..count(found.end()))
            .collect()
    }

    /// The replacements for all matches, with their ranges of characters.
    pub fn replacements(
        &self,
        text: &str,
        replacement: &str,
        preserve_case: bool,
    ) -> Vec<(Range<usize>, String)> {
        let mut count = characters(text);
        self.regex
            .captures_iter(text)
            .filter(|captures| !captures[0].is_empty())
            .map(|captures| {
                let found = captures.get_match();
                let mut new = if self.options.is_regex {
                    expand(replacement, &captures)
                } else {
                    replacement.to_owned()
                };
                if preserve_case {
                    new = with_case_of(found.as_str(), &new);
                }
                (count(found.start())..count(found.end()), new)
            })
            .collect()
    }
}

/// Converts byte positions, which have to be in order, to character positions.
fn characters(text: &str) -> impl FnMut(usize) -> usize {
    let (mut bytes, mut count) = (0, 0);
    move |position| {
        count += text[bytes..position].chars().count();
        bytes = position;
        count
    }
}

fn with_any_space(text: &str, escape: impl Fn(&str) -> String) -> String {
    let mut pattern = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(char::is_whitespace) {
        pattern += &escape(&rest[..start]);
        pattern += r"\s+";
        rest = rest[start..].trim_start();
    }
    pattern + &escape(rest)
}

/// Fills in `$1`, `$&` and the like, as VS Code does.
fn expand(replacement: &str, captures: &Captures) -> String {
    let mut new = String::new();
    let mut rest = replacement;
    while let Some(start) = rest.find(['$', '\\']) {
        new += &rest[..start];
        let special = &rest[start..];
        let digits = special[1..]
            .bytes()
            .take(2)
            .take_while(u8::is_ascii_digit)
            .count();
        // `$12` is group 1 and a 2 if there are not that many groups.
        let group = (1..=digits)
            .rev()
            .filter_map(|length| Some((length, special[1..=length].parse::<usize>().ok()?)))
            .find(|&(_, group)| group < captures.len());
        let (length, text) = match (special.as_bytes()[0], special.as_bytes().get(1)) {
            (b'$', Some(b'$')) => (2, "$"),
            (b'$', Some(b'&')) => (2, &captures[0]),
            (b'\\', Some(b'n')) => (2, "\n"),
            (b'\\', Some(b't')) => (2, "\t"),
            (b'\\', Some(b'\\')) => (2, "\\"),
            (b'$', _) if group.is_some() => {
                let (length, group) = group.unwrap_or_default();
                let text = captures.get(group).map_or("", |found| found.as_str());
                (length + 1, text)
            }
            _ => (1, &special[..1]),
        };
        new += text;
        rest = &special[length..];
    }
    new + rest
}

/// Gives a replacement the kind of capitals that the old text has.
fn with_case_of(old: &str, new: &str) -> String {
    let (upper, lower) = (old.to_uppercase(), old.to_lowercase());
    if upper == lower {
        return new.to_owned();
    }
    if old == upper {
        return new.to_uppercase();
    }
    if old == lower {
        return new.to_lowercase();
    }
    let mut rest = new.chars();
    let is_upper = old.chars().next().is_some_and(char::is_uppercase);
    match rest.next() {
        Some(first) if is_upper => first.to_uppercase().chain(rest).collect(),
        Some(first) => first.to_lowercase().chain(rest).collect(),
        None => String::new(),
    }
}

/// Picks one of the matches. `at` is the current match, or else an empty range
/// at the current place.
pub fn pick(matches: &[Range<usize>], step: Step, at: &Range<usize>) -> Option<usize> {
    let last = matches.len().checked_sub(1)?;
    match step {
        Step::Stay => matches.iter().position(|found| found == at),
        Step::Here => Some(
            matches
                .iter()
                .position(|m| m.start >= at.start)
                .unwrap_or(0),
        ),
        Step::Next => Some(matches.iter().position(|m| m.start >= at.end).unwrap_or(0)),
        Step::Previous => {
            let before = matches.iter().rposition(|m| m.end <= at.start);
            Some(before.unwrap_or(last))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Options from the letters c, w and r.
    fn query(text: &str, options: &str) -> Query {
        let options = Options {
            match_case: options.contains('c'),
            whole_word: options.contains('w'),
            is_regex: options.contains('r'),
        };
        Query::new(text, options, false).unwrap()
    }

    #[test]
    fn follows_the_options() {
        let text = "Cat cat żółw concat c.t cat_x";
        let count = |pattern, options| query(pattern, options).find(text).len();
        assert_eq!(count("cat", ""), 4);
        assert_eq!(count("cat", "c"), 3);
        assert_eq!(count("cat", "w"), 2);
        assert_eq!(count("cat", "cw"), 1);
        assert_eq!(count("c.t", ""), 1);
        assert_eq!(count("c.t", "r"), 5);
        assert_eq!(count("^c", "r"), 1);
        assert_eq!(count("ŻÓŁW", "w"), 1);
        assert_eq!(count("x*", "r"), 1);
        // Characters rather than bytes.
        assert_eq!(query("concat", "").find(text)[0], 13..19);
    }

    #[test]
    fn explains_invalid_expressions() {
        let options = Options {
            is_regex: true,
            ..Options::default()
        };
        let error = Query::new("a(b", options, false).err().unwrap();
        assert_eq!(error, "unclosed group");
    }

    #[test]
    fn spaces_match_line_breaks_in_rendered_text() {
        let text = "one\ntwo  three";
        for (words, count) in [("one two three", 1), ("onetwo", 0)] {
            let query = Query::new(words, Options::default(), true).unwrap();
            assert_eq!(query.find(text).len(), count);
        }
        assert_eq!(query("one two", "").find(text).len(), 0);
        assert_eq!(query("a.b c", "").script(), (r"a\.b\s+c".into(), "gim"));
    }

    #[test]
    fn replaces() {
        let replace = |pattern, options, text: &str, new, preserve| {
            let mut result: Vec<char> = text.chars().collect();
            let replacements = query(pattern, options).replacements(text, new, preserve);
            for (range, new) in replacements.into_iter().rev() {
                result.splice(range, new.chars());
            }
            result.into_iter().collect::<String>()
        };
        assert_eq!(replace("a", "", "żaba", "$1", false), "ż$1b$1");
        let swapped = replace(
            r"(\w+) (\w+)",
            "r",
            "one two",
            r"$2\t$1 $& $$ $12 $9",
            false,
        );
        assert_eq!(swapped, "two\tone one two $ one2 $9");
        let text = "foo Foo FOO fOo 1";
        assert_eq!(replace("foo", "", text, "bar", true), "bar Bar BAR bar 1");
        assert_eq!(replace("foo", "c", text, "", true), " Foo FOO fOo 1");
    }

    #[test]
    fn steps_around() {
        let matches = [2..4, 6..8, 10..12];
        let pick = |step, at| pick(&matches, step, &at);
        assert_eq!(pick(Step::Here, 3..3), Some(1));
        assert_eq!(pick(Step::Here, 6..8), Some(1));
        assert_eq!(pick(Step::Next, 6..8), Some(2));
        assert_eq!(pick(Step::Next, 10..12), Some(0));
        assert_eq!(pick(Step::Previous, 6..8), Some(0));
        assert_eq!(pick(Step::Previous, 2..4), Some(2));
        assert_eq!(pick(Step::Stay, 6..8), Some(1));
        assert_eq!(pick(Step::Stay, 6..7), None);
        assert_eq!(super::pick(&[], Step::Next, &(0..0)), None);
    }
}
