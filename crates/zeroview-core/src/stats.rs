use crate::buffer::TextBuffer;
use ropey::Rope;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentStats {
    pub words: usize,
    pub chars_with_spaces: usize,
    pub chars_no_spaces: usize,
    pub lines: usize,
    pub paragraphs: usize,
    pub reading_minutes: usize,
}

/// Computes Typora-compatible word & character counts (each CJK ideograph counts as 1 word,
/// contiguous ASCII/Latin alphanumeric sequences count as 1 word).
pub fn compute_stats(text: &str) -> DocumentStats {
    let mut words = 0usize;
    let mut chars_with_spaces = 0usize;
    let mut chars_no_spaces = 0usize;
    let mut in_ascii_word = false;

    for ch in text.chars() {
        if ch != '\r' && ch != '\n' {
            chars_with_spaces += 1;
            if !ch.is_whitespace() {
                chars_no_spaces += 1;
            }
        }

        if is_cjk(ch) {
            if in_ascii_word {
                words += 1;
                in_ascii_word = false;
            }
            words += 1;
        } else if ch.is_alphanumeric() || ch == '_' || ch == '\'' || ch == '-' {
            in_ascii_word = true;
        } else if in_ascii_word {
            words += 1;
            in_ascii_word = false;
        }
    }
    if in_ascii_word {
        words += 1;
    }

    let lines = if text.is_empty() {
        0
    } else {
        text.lines().count().max(1)
    };
    let paragraphs = text
        .split("\n\n")
        .filter(|segment| !segment.trim().is_empty())
        .count();
    let reading_minutes = if words == 0 { 0 } else { words.div_ceil(220) };

    DocumentStats {
        words,
        chars_with_spaces,
        chars_no_spaces,
        lines,
        paragraphs,
        reading_minutes,
    }
}

/// 直接基于不可变 `Rope` 快照统计字数/行数/段落数，既可用于主线程 [`compute_stats_buffer`]，
/// 也可安全传给后台计算线程执行而不构造整串副本。
pub fn compute_stats_rope(rope: &Rope) -> DocumentStats {
    let mut words = 0usize;
    let mut chars_with_spaces = 0usize;
    let mut chars_no_spaces = 0usize;
    let mut in_ascii_word = false;
    let mut line_nonblank = false;
    let mut prev_line_blank = true;
    let mut paragraphs = 0usize;

    for chunk in rope.chunks() {
        for ch in chunk.chars() {
            if ch == '\n' {
                finish_line(&mut words, &mut in_ascii_word);
                if line_nonblank {
                    if prev_line_blank {
                        paragraphs += 1;
                    }
                    prev_line_blank = false;
                } else {
                    prev_line_blank = true;
                }
                line_nonblank = false;
                continue;
            }
            if ch != '\r' {
                chars_with_spaces += 1;
                if !ch.is_whitespace() {
                    chars_no_spaces += 1;
                    line_nonblank = true;
                }
            }
            if is_cjk(ch) {
                if in_ascii_word {
                    words += 1;
                    in_ascii_word = false;
                }
                words += 1;
            } else if ch.is_alphanumeric() || ch == '_' || ch == '\'' || ch == '-' {
                in_ascii_word = true;
            } else if in_ascii_word {
                words += 1;
                in_ascii_word = false;
            }
        }
    }
    finish_line(&mut words, &mut in_ascii_word);
    if line_nonblank && prev_line_blank {
        paragraphs += 1;
    }

    let len_chars = rope.len_chars();
    let lines = if len_chars == 0 {
        0
    } else {
        let count = rope.len_lines();
        let ends_with_newline = rope.char(len_chars - 1) == '\n';
        if ends_with_newline {
            count.saturating_sub(1).max(1)
        } else {
            count.max(1)
        }
    };
    let reading_minutes = if words == 0 { 0 } else { words.div_ceil(220) };

    DocumentStats {
        words,
        chars_with_spaces,
        chars_no_spaces,
        lines,
        paragraphs,
        reading_minutes,
    }
}

/// Same counters as [`compute_stats`], but scans the Rope in place so counting a
/// multi-megabyte document does not require materializing a String copy.
pub fn compute_stats_buffer(buffer: &TextBuffer) -> DocumentStats {
    compute_stats_rope(buffer.rope())
}

#[inline]
fn finish_line(words: &mut usize, in_ascii_word: &mut bool) {
    if *in_ascii_word {
        *words += 1;
        *in_ascii_word = false;
    }
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF
            | 0x3400..=0x4DBF
            | 0x20000..=0x2A6DF
            | 0x2A700..=0x2B73F
            | 0x2B740..=0x2B81F
            | 0x2B820..=0x2CEAF
            | 0xF900..=0xFAFF
            | 0x3040..=0x30FF
            | 0xAC00..=0xD7AF
    )
}
