use regex::{Regex, RegexBuilder};
use ropey::Rope;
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

    // 高频场景快路径：纯字面量且大小写敏感、非全词匹配时直接用字节子串匹配，避免编译 Regex。
    if !options.use_regex && options.case_sensitive && !options.whole_word {
        return Ok(text
            .match_indices(&options.query)
            .map(|(start, s)| FindMatch {
                range: start..(start + s.len()),
            })
            .collect());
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

/// 面向后台计算线程的 Rope 全文查找：主线程只需 O(1) 克隆 `Rope` 即可脱手计算。
pub fn find_matches_rope(rope: &Rope, options: &FindOptions) -> Result<Vec<FindMatch>, String> {
    if options.query.is_empty() {
        return Ok(Vec::new());
    }
    let text = rope.to_string();
    find_matches(&text, options)
}

/// 查找 `cursor_byte` 之后的首个匹配项（O(log N) 二分，越界回绕到第 0 项）。
pub fn next_match_index(matches: &[FindMatch], cursor_byte: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let pos = matches.partition_point(|m| m.range.start < cursor_byte);
    Some(if pos < matches.len() { pos } else { 0 })
}

/// 查找严格位于 `cursor_byte` 之前的最后一个匹配项（O(log N) 二分，无则回绕到末项）。
pub fn prev_match_index(matches: &[FindMatch], cursor_byte: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let pos = matches.partition_point(|m| m.range.start < cursor_byte);
    Some(if pos > 0 { pos - 1 } else { matches.len() - 1 })
}
