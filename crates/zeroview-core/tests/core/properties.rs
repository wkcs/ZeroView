//! 基于 proptest 的核心不变量属性测试：Markdown 解析、统计、查找替换与增量编辑。
//!
//! 目标是以随机但可复现的输入持续验证：
//! - 解析结果不 panic、区间合法且行覆盖连续无重叠；
//! - 统计/HTML/数学/Emoji 等管线对任意输入保持健壮；
//! - 增量重解析始终与全量 `parse_blocks` 一致；
//! - 查找与替换返回有效、有序、互不重叠的区间。

use proptest::prelude::*;
use zeroview_core::*;

fn structured_token() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("# 标题".to_string()),
        Just("## Heading".to_string()),
        Just("**bold**".to_string()),
        Just("_italic_".to_string()),
        Just("~~strike~~".to_string()),
        Just("`code`".to_string()),
        Just("```rust\nfn main() {}\n```".to_string()),
        Just("~~~".to_string()),
        Just("> quote".to_string()),
        Just("> [!NOTE]\n> callout".to_string()),
        Just("- [ ] task".to_string()),
        Just("- [x] done".to_string()),
        Just("1. ordered".to_string()),
        Just("| a | b |\n| --- | :---: |\n| 1 | 2 |".to_string()),
        Just("$$\nx^2 + y_1\n$$".to_string()),
        Just("$a+b$".to_string()),
        Just("[link](https://example.com/a_b)".to_string()),
        Just("[ref]: https://example.com".to_string()),
        Just("[^1]: footnote".to_string()),
        Just("![alt](img.png)".to_string()),
        Just("---".to_string()),
        Just("***".to_string()),
        Just("<div align=\"center\">hi</div>".to_string()),
        Just("<sub>s</sub><sup>2</sup>".to_string()),
        Just(":rocket:".to_string()),
        Just("[TOC]".to_string()),
        Just("    indented".to_string()),
        Just("\r\n".to_string()),
    ]
}

/// 混合随机 Unicode 字符与 Markdown 片段的高覆盖率文本策略。
fn markdown_text() -> impl Strategy<Value = String> {
    let token = prop_oneof![
        5 => structured_token(),
        2 => Just("\n".to_string()),
        1 => any::<char>().prop_map(|c| c.to_string()),
    ];
    prop::collection::vec(token, 0..36).prop_map(|parts| parts.concat())
}

fn query_token() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("a".to_string()),
        Just("aa".to_string()),
        Just("ab".to_string()),
        Just("中".to_string()),
        Just("**".to_string()),
        Just("a_b".to_string()),
        Just("A".to_string()),
        Just("😀".to_string()),
        Just(" x ".to_string()),
    ]
}

fn replacement_token() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just("Z".to_string()),
        Just("$1".to_string()),
        Just("$$".to_string()),
        Just("中".to_string()),
        Just("-".to_string()),
    ]
}

fn regex_pattern() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("a+".to_string()),
        Just("[a-z]+".to_string()),
        Just("\\d+".to_string()),
        Just("(?i)ab".to_string()),
        Just("(a)(b)?".to_string()),
        Just("a|b".to_string()),
        Just("中+".to_string()),
        Just("\\*\\*".to_string()),
    ]
}

fn snap_boundary(text: &str, pos: usize) -> usize {
    let mut p = pos.min(text.len());
    while p < text.len() && !text.is_char_boundary(p) {
        p += 1;
    }
    p
}

fn assert_blocks_invariants(text: &str, buffer: &TextBuffer, blocks: &[MarkdownBlock]) {
    let total_lines = buffer.len_lines();
    let mut prev_line_end = 0usize;
    let mut prev_range_end = 0usize;
    for (ix, block) in blocks.iter().enumerate() {
        assert_eq!(block.id, ix, "block id must be sequential for {text:?}");
        assert!(
            block.range.start <= block.range.end && block.range.end <= text.len(),
            "block range out of bounds: {block:?} for {text:?}"
        );
        assert!(
            text.is_char_boundary(block.range.start) && text.is_char_boundary(block.range.end),
            "block range not on char boundary: {block:?} for {text:?}"
        );
        assert!(
            block.range.start >= prev_range_end,
            "block ranges overlap or go backwards: {block:?} after end {prev_range_end} for {text:?}"
        );
        assert!(
            block.line_range.start < block.line_range.end && block.line_range.end <= total_lines,
            "block line range invalid: {block:?} (total_lines={total_lines}) for {text:?}"
        );
        assert_eq!(
            block.line_range.start, prev_line_end,
            "block line ranges must cover every line contiguously for {text:?}"
        );
        let line_start = buffer.line_byte_range(block.line_range.start).start;
        let line_end = buffer.line_full_byte_range(block.line_range.end - 1).end;
        assert!(
            block.range.start >= line_start && block.range.end <= line_end,
            "block byte range escapes its lines: {block:?} vs {line_start}..{line_end} for {text:?}"
        );
        prev_line_end = block.line_range.end;
        prev_range_end = block.range.end;
    }
    if !blocks.is_empty() {
        assert_eq!(
            prev_line_end, total_lines,
            "blocks must cover all {total_lines} lines for {text:?}"
        );
    }
}

fn is_cjk_ref(ch: char) -> bool {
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

/// 与 `compute_stats_rope` 语义一致、独立按字符扫描的参考模型（行数遵循 Rope 的 Unicode 换行规则）。
fn ref_rope_stats(text: &str, rope: &Rope) -> DocumentStats {
    let mut words = 0usize;
    let mut chars_with_spaces = 0usize;
    let mut chars_no_spaces = 0usize;
    let mut in_ascii_word = false;
    let mut line_nonblank = false;
    let mut prev_line_blank = true;
    let mut paragraphs = 0usize;

    for ch in text.chars() {
        if ch == '\n' {
            if in_ascii_word {
                words += 1;
                in_ascii_word = false;
            }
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
        if is_cjk_ref(ch) {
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
    if line_nonblank && prev_line_blank {
        paragraphs += 1;
    }

    let lines = if text.is_empty() {
        0
    } else {
        let count = rope.len_lines();
        if text.ends_with('\n') {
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

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn parse_blocks_stays_in_bounds_and_covers_every_line(text in markdown_text()) {
        let buffer = TextBuffer::from_text(&text);
        let blocks = parse_blocks(&buffer);
        assert_blocks_invariants(&text, &buffer, &blocks);
    }

    #[test]
    fn parse_inline_spans_keeps_all_subranges_valid(text in markdown_text()) {
        let spans = parse_inline_spans(&text, 0);
        for span in &spans {
            prop_assert!(
                span.full_range.start <= span.full_range.end && span.full_range.end <= text.len(),
                "inline span full range out of bounds: {:?}", span
            );
            prop_assert!(
                text.is_char_boundary(span.full_range.start)
                    && text.is_char_boundary(span.full_range.end),
                "inline span full range not on char boundary: {:?}", span
            );
            for (name, range) in [
                ("open_marker", &span.open_marker),
                ("content_range", &span.content_range),
                ("close_marker", &span.close_marker),
            ] {
                prop_assert!(range.start <= range.end, "{name} reversed: {:?}", span);
                prop_assert!(
                    range.start >= span.full_range.start && range.end <= span.full_range.end,
                    "{name} escapes full_range: {:?}", span
                );
                prop_assert!(
                    text.is_char_boundary(range.start) && text.is_char_boundary(range.end),
                    "{name} not on char boundary: {:?}", span
                );
            }
        }
    }

    #[test]
    fn document_stats_follow_model_and_invariants(text in markdown_text()) {
        let stats = compute_stats(&text);
        prop_assert!(stats.chars_no_spaces <= stats.chars_with_spaces);
        prop_assert!(stats.words <= stats.chars_no_spaces);
        prop_assert_eq!(
            stats.reading_minutes,
            if stats.words == 0 { 0 } else { stats.words.div_ceil(220) }
        );
        if text.chars().any(|c| !c.is_whitespace()) {
            prop_assert!(stats.paragraphs >= 1);
        }

        let rope = Rope::from_str(&text);
        let rope_stats = compute_stats_rope(&rope);
        prop_assert_eq!(rope_stats, ref_rope_stats(&text, &rope));
        let doc = Document::new(1, &text, None);
        prop_assert_eq!(doc.stats, rope_stats);
    }

    #[test]
    fn incremental_edit_matches_full_reparse_and_outline(
        text in markdown_text(),
        insert in markdown_text(),
        a_pct in any::<u8>(),
        b_pct in any::<u8>(),
    ) {
        let mut doc = Document::new(1, &text, None);
        let a = snap_boundary(&text, text.len() * a_pct as usize / 255);
        let b = snap_boundary(&text, text.len() * b_pct as usize / 255);
        let (start, end) = if a <= b { (a, b) } else { (b, a) };

        // Document 会在编辑入口把 CRLF 规范化为 LF（循环直至无残留 CRLF），模型必须保持一致。
        let mut normalized_insert = insert.replace("\r\n", "\n");
        while normalized_insert.contains("\r\n") {
            normalized_insert = normalized_insert.replace("\r\n", "\n");
        }
        let mut expected = String::with_capacity(text.len() + normalized_insert.len());
        expected.push_str(&text[..start]);
        expected.push_str(&normalized_insert);
        expected.push_str(&text[end..]);

        doc.replace_range(start..end, &normalized_insert, CoalesceKind::None);
        prop_assert_eq!(doc.buffer.text(), expected);
        prop_assert_eq!(doc.blocks.clone(), parse_blocks(&doc.buffer));
        prop_assert_eq!(doc.outline.clone(), extract_outline(&doc.blocks));
        // 统计默认按节流窗口更新；小文档强制刷新后必须与全量统计一致。
        if doc.stats_are_stale() {
            prop_assert!(doc.buffer.len_bytes() < STATS_ASYNC_THRESHOLD_BYTES);
            doc.refresh_stats_if_due(true);
        }
        prop_assert_eq!(doc.stats, compute_stats_rope(doc.buffer.rope()));
    }

    #[test]
    fn literal_find_and_replace_respect_range_invariants(
        text in markdown_text(),
        query in query_token(),
        case_sensitive in any::<bool>(),
        whole_word in any::<bool>(),
        replacement in replacement_token(),
    ) {
        let opts = FindOptions {
            query: query.clone(),
            case_sensitive,
            whole_word,
            use_regex: false,
        };
        let matches = find_matches(&text, &opts).unwrap();
        let mut prev_end = 0usize;
        for m in &matches {
            prop_assert!(m.range.start < m.range.end, "empty match range");
            prop_assert!(m.range.start >= prev_end, "matches overlap or unsorted");
            prop_assert!(m.range.end <= text.len());
            prop_assert!(text.is_char_boundary(m.range.start));
            prop_assert!(text.is_char_boundary(m.range.end));
            prev_end = m.range.end;
        }
        if case_sensitive && !whole_word {
            prop_assert_eq!(matches.len(), text.match_indices(&query).count());
            for m in &matches {
                prop_assert_eq!(&text[m.range.clone()], query.as_str());
            }
        }

        let rope = Rope::from_str(&text);
        prop_assert_eq!(find_matches_rope(&rope, &opts).unwrap(), matches.clone());

        match replace_all_with_options(&text, &opts, &replacement).unwrap() {
            None => prop_assert!(matches.is_empty()),
            Some((count, replaced)) => {
                prop_assert_eq!(count, matches.len());
                prop_assert_eq!(&replaced, &replace_all_in_text(&text, &matches, &replacement));
                if case_sensitive && !whole_word && !replacement.contains(&query) {
                    prop_assert!(
                        !replaced.contains(&query),
                        "all occurrences must be replaced"
                    );
                }
            }
        }
    }

    #[test]
    fn regex_find_and_replace_stays_consistent(
        text in markdown_text(),
        query in regex_pattern(),
        whole_word in any::<bool>(),
        replacement in replacement_token(),
    ) {
        let opts = FindOptions {
            query,
            case_sensitive: true,
            whole_word,
            use_regex: true,
        };
        prop_assert!(validate_find_options(&opts).is_ok());
        let matches = find_matches(&text, &opts).unwrap();
        let mut prev_end = 0usize;
        for m in &matches {
            prop_assert!(m.range.start < m.range.end);
            prop_assert!(m.range.start >= prev_end);
            prop_assert!(m.range.end <= text.len());
            prop_assert!(text.is_char_boundary(m.range.start));
            prop_assert!(text.is_char_boundary(m.range.end));
            prev_end = m.range.end;
        }
        let rope = Rope::from_str(&text);
        prop_assert_eq!(find_matches_rope(&rope, &opts).unwrap(), matches.clone());
        match replace_all_with_options(&text, &opts, &replacement).unwrap() {
            None => prop_assert!(matches.is_empty()),
            Some((count, replaced)) => {
                prop_assert_eq!(count, matches.len());
                prop_assert!(replaced.len() <= text.len() + matches.len() * replacement.len() + 64);
            }
        }
    }

    #[test]
    fn clamp_and_utf16_helpers_are_safe(
        text in markdown_text(),
        raw_idx in 0usize..8192usize,
        utf16_units in 0usize..2048usize,
    ) {
        let clamped = clamp_char_boundary(&text, raw_idx);
        prop_assert!(clamped <= raw_idx.min(text.len()));
        prop_assert!(clamped <= text.len());
        prop_assert!(text.is_char_boundary(clamped));
        prop_assert_eq!(clamp_char_boundary(&text, clamped), clamped);

        let byte = utf16_offset_in_str(&text, utf16_units);
        prop_assert!(byte <= text.len());
        prop_assert!(text.is_char_boundary(byte));
        let total_units: usize = text.chars().map(char::len_utf16).sum();
        if utf16_units >= total_units {
            prop_assert_eq!(byte, text.len());
        }
    }

    #[test]
    fn parsing_pipelines_are_robust_on_arbitrary_input(text in markdown_text()) {
        let buffer = TextBuffer::from_text(&text);
        let blocks = parse_blocks(&buffer);
        let _ = extract_outline(&blocks);
        let _ = parse_inline_spans(&text, 0);
        let _ = parse_html_nodes(&text);
        let _ = html_to_markdown(&text);
        let _ = strip_markdown_to_plain_text(&text);
        let _ = expand_emoji_shortcodes_in_text(&text);

        let math = parse_latex_math(&text);
        let _ = render_math_to_html(&math, false);
        let _ = render_math_to_html(&math, true);
        let _ = format_inline_math_unicode(&text);

        let prefix: String = text.chars().take(4).collect();
        let fuzzy = fuzzy_match_subsequence(&prefix, &text).expect("prefix is a subsequence");
        prop_assert_eq!(fuzzy.matched_char_indices.len(), prefix.chars().count());
        prop_assert!(
            fuzzy.matched_char_indices.windows(2).all(|w| w[0] < w[1]),
            "fuzzy indices must be strictly increasing"
        );
        let target_chars = text.chars().count();
        for idx in &fuzzy.matched_char_indices {
            prop_assert!(*idx < target_chars);
        }
    }
}
