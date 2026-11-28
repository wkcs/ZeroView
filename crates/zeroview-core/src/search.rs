use regex::{Regex, RegexBuilder};
use std::ops::Range;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FindOptions {
    pub query: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub use_regex: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindMatch {
    pub range: Range<usize>,
}

pub fn find_matches(text: &str, options: &FindOptions) -> Result<Vec<FindMatch>, String> {
    if options.query.is_empty() {
        return Ok(Vec::new());
    }

    let pattern = if options.use_regex {
        if options.whole_word {
            format!(r"\b(?:{})\b", options.query)
        } else {
            options.query.clone()
        }
    } else {
        let escaped = regex::escape(&options.query);
        if options.whole_word {
            format!(r"\b{escaped}\b")
        } else {
            escaped
        }
    };

    let regex: Regex = RegexBuilder::new(&pattern)
        .case_insensitive(!options.case_sensitive)
        .multi_line(true)
        .build()
        .map_err(|err| err.to_string())?;

    Ok(regex
        .find_iter(text)
        .filter(|m| m.start() < m.end())
        .map(|m| FindMatch {
            range: m.start()..m.end(),
        })
        .collect())
}

pub fn next_match_index(matches: &[FindMatch], cursor_byte: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    matches
        .iter()
        .position(|m| m.range.start >= cursor_byte)
        .or(Some(0))
}

pub fn prev_match_index(matches: &[FindMatch], cursor_byte: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    matches
        .iter()
        .rposition(|m| m.range.start < cursor_byte)
        .or_else(|| Some(matches.len() - 1))
}
