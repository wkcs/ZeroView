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
    let reading_minutes = if words == 0 {
        0
    } else {
        words.div_ceil(220)
    };

    DocumentStats {
        words,
        chars_with_spaces,
        chars_no_spaces,
        lines,
        paragraphs,
        reading_minutes,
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
