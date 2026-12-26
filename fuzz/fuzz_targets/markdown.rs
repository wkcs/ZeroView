#![no_main]

use libfuzzer_sys::fuzz_target;
use zeroview_core::*;

const MAX_FUZZ_INPUT: usize = 256 * 1024;

fuzz_target!(|data: &[u8]| {
    let data = &data[..data.len().min(MAX_FUZZ_INPUT)];
    let text = String::from_utf8_lossy(data);

    let buffer = TextBuffer::from_text(&text);
    let blocks = parse_blocks(&buffer);
    let total_lines = buffer.len_lines();

    // 块区间与行覆盖不变量：连续、无重叠、落在字符边界内。
    let mut prev_line_end = 0usize;
    let mut prev_range_end = 0usize;
    for (ix, block) in blocks.iter().enumerate() {
        assert_eq!(block.id, ix, "block id must be sequential");
        assert!(block.range.start <= block.range.end && block.range.end <= text.len());
        assert!(text.is_char_boundary(block.range.start));
        assert!(text.is_char_boundary(block.range.end));
        assert!(
            block.range.start >= prev_range_end,
            "block byte ranges must not overlap"
        );
        assert!(
            block.line_range.start < block.line_range.end && block.line_range.end <= total_lines,
            "block line range out of bounds"
        );
        assert_eq!(
            block.line_range.start, prev_line_end,
            "block line ranges must cover every line contiguously"
        );
        prev_line_end = block.line_range.end;
        prev_range_end = block.range.end;
    }
    if !blocks.is_empty() {
        assert_eq!(prev_line_end, total_lines);
    }

    let _ = extract_outline(&blocks);

    // 行内语法跨度必须落在字符边界内。
    let spans = parse_inline_spans(&text, 0);
    for span in &spans {
        assert!(span.full_range.start <= span.full_range.end);
        assert!(span.full_range.end <= text.len());
        assert!(text.is_char_boundary(span.full_range.start));
        assert!(text.is_char_boundary(span.full_range.end));
        for range in [&span.open_marker, &span.content_range, &span.close_marker] {
            assert!(range.start <= range.end);
            assert!(range.start >= span.full_range.start);
            assert!(range.end <= span.full_range.end);
            assert!(text.is_char_boundary(range.start));
            assert!(text.is_char_boundary(range.end));
        }
    }

    // 对前若干块正文切片做带基偏移的行内解析。
    for block in blocks.iter().take(32) {
        let slice = &text[block.range.clone()];
        for span in parse_inline_spans(slice, block.range.start) {
            assert!(span.full_range.start >= block.range.start);
            assert!(span.full_range.end <= block.range.end);
        }
    }

    // 统计与查找替换管线同样不应 panic。
    let rope = Rope::from_str(&text);
    let _ = compute_stats(&text);
    let _ = compute_stats_rope(&rope);
    let opts = FindOptions {
        query: "a".to_string(),
        case_sensitive: false,
        whole_word: false,
        use_regex: false,
    };
    let _ = find_matches(&text, &opts);
    let _ = find_matches_rope(&rope, &opts);
    let _ = replace_all_with_options(&text, &opts, "b");
    let _ = strip_markdown_to_plain_text(&text);
});
