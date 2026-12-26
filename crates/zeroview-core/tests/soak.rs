//! 长跑压力测试（soak）：把高对抗语料与确定性变异结合，反复贯穿核心解析、编辑与查找替换管线。
//!
//! 默认被 `#[ignore]` 跳过，避免拖慢常规测试；通过环境变量控制运行规模：
//! - `ZEROVIEW_SOAK_SECONDS`：按运行时长（秒）循环，达到后退出（设置后忽略 `ZEROVIEW_SOAK_ITERS`）；
//! - `ZEROVIEW_SOAK_ITERS`：按迭代次数运行（未设置时长时生效，默认 32）；
//! - `ZEROVIEW_SOAK_SEED`：确定性随机种子（默认固定值，保证失败可复现）。
//!
//! 本地短时冒烟示例：
//! `ZEROVIEW_SOAK_ITERS=4 cargo test -p zeroview-core --test soak -- --ignored --nocapture`

use std::time::{Duration, Instant};
use zeroview_core::*;

const DEFAULT_SEED: u64 = 0x5EED_0F2E_2026;
const MAX_MUTATED_BYTES: usize = 512 * 1024;

const EDIT_SNIPPETS: &[&str] = &[
    "",
    "x",
    "\n",
    "\r\n",
    "# 新标题\n",
    "**bold**",
    "`code`",
    "- [ ] task\n",
    "> quote\n",
    "| a | b |\n| --- | --- |\n| 1 | 2 |\n",
    "$$\nx^2\n$$\n",
    "```rust\nfn main() {}\n```\n",
    "[link](https://example.com)",
    ":rocket:",
    "<div align=\"center\">x</div>",
    "中文段落😀",
];

const INSERT_TOKENS: &[&str] = &[
    "# ",
    "## ",
    "**",
    "*",
    "_",
    "~~",
    "`",
    "```",
    "~~~",
    "> ",
    "- [ ] ",
    "- [x] ",
    "1. ",
    "| ",
    "---",
    "$$",
    "$",
    "[",
    "](",
    ")",
    "![",
    "<div>",
    "</div>",
    "<svg>",
    "</svg>",
    "\\",
    "\r\n",
    "\n",
    "\r",
    "\t",
    "\u{0B}",
    ":rocket:",
    "中文",
    "😀",
    "\u{200D}\u{0338}",
];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
}

fn env_parse_u64(name: &str) -> Option<u64> {
    std::env::var(name)
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
}

fn snap(text: &str, raw: usize) -> usize {
    clamp_char_boundary(text, raw.min(text.len()))
}

/// 在任意字符边界上对输入做确定性变异（插入 Markdown 片段、删改片段、翻转换行）。
fn mutate(base: &str, rng: &mut Rng) -> String {
    let mut text = base.to_string();
    let ops = 1 + rng.below(6);
    for _ in 0..ops {
        if text.len() > MAX_MUTATED_BYTES {
            break;
        }
        match rng.below(5) {
            0 => {
                let pos = snap(&text, rng.below(text.len() + 1));
                let token = INSERT_TOKENS[rng.below(INSERT_TOKENS.len())];
                text.insert_str(pos, token);
            }
            1 => {
                if text.is_empty() {
                    continue;
                }
                let (start, end) = random_range(&text, rng);
                text.replace_range(start..end, "");
            }
            2 => {
                if text.is_empty() {
                    continue;
                }
                let (start, end) = random_range(&text, rng);
                let slice = text[start..end].to_string();
                let insert_at = snap(&text, rng.below(text.len() + 1));
                text.insert_str(insert_at, &slice);
            }
            3 => {
                if text.is_empty() {
                    continue;
                }
                let (start, end) = random_range(&text, rng);
                let ch = char::from_u32(rng.below(0x11_0000) as u32).unwrap_or('?');
                let mut buf = [0u8; 4];
                text.replace_range(start..end, ch.encode_utf8(&mut buf));
            }
            _ => {
                text = text.replace("\r\n", "\n");
                if rng.below(2) == 0 {
                    text = text.replace('\n', "\r\n");
                }
            }
        }
    }
    text
}

fn random_range(text: &str, rng: &mut Rng) -> (usize, usize) {
    let a = snap(text, rng.below(text.len() + 1));
    let b = snap(text, rng.below(text.len() + 1));
    if a <= b { (a, b) } else { (b, a) }
}

fn build_corpus() -> Vec<(&'static str, String)> {
    let mut corpus: Vec<(&'static str, String)> = Vec::new();
    corpus.push((
        "basic",
        "# 标题\n\n**bold** *italic* ~~strike~~ `code`\n\n- [ ] task\n- [x] done\n1. ordered\n\n> quote\n> [!NOTE]\n> callout\n\n| a | b |\n| --- | :---: |\n| 1 | 2 |\n\n$$\nx^2 + \\frac{1}{y_1}\n$$\n\n[link](https://example.com)\n[ref]: https://example.com\n[^1]: footnote\n".to_string(),
    ));
    corpus.push(("deep_blockquote", format!("{}deep", "> ".repeat(300))));
    corpus.push((
        "deep_list",
        (0..400)
            .map(|i| format!("{}- item {i}\n", "  ".repeat(i % 32)))
            .collect::<String>(),
    ));
    corpus.push((
        "nested_emphasis",
        format!("{}x{}", "*".repeat(1200), "*".repeat(1200)),
    ));
    corpus.push(("long_line", format!("{}**tail**", "a".repeat(120_000))));
    corpus.push((
        "long_line_syntax",
        format!("{}`code`{}", "x ".repeat(40_000), "[link](u)".repeat(500)),
    ));
    corpus.push(("table", {
        let mut s = String::from("| a | b | c | d |\n| --- | :---: | ---: | --- |\n");
        for i in 0..600 {
            s.push_str(&format!("| {i} | **b{i}** | `c{i}` | [l](u) |\n"));
        }
        s
    }));
    corpus.push((
        "code_fence",
        format!("```rust\n{}```\n", "let x = 1; // ```\n".repeat(2000)),
    ));
    corpus.push(("unclosed_fence", format!("```\n{}", "line\n".repeat(3000))));
    corpus.push((
        "backticks",
        format!("{}x{}", "`".repeat(5000), "`".repeat(5000)),
    ));
    corpus.push((
        "deep_math",
        format!("{}x{}", "\\frac{".repeat(300), "}{1}".repeat(300)),
    ));
    corpus.push((
        "scripts_math",
        format!("{}x{}", "^{".repeat(300), "}".repeat(300)),
    ));
    corpus.push((
        "deep_html",
        format!("{}x{}", "<div>".repeat(1500), "</div>".repeat(1500)),
    ));
    corpus.push((
        "svg_line",
        format!(
            "<svg viewBox=\"0 0 10 10\">{}</svg>",
            "<rect width=\"1\" height=\"1\"/>".repeat(800)
        ),
    ));
    corpus.push((
        "data_uri",
        format!("![img](data:image/png;base64,{})", "A".repeat(20_000)),
    ));
    corpus.push(("emoji", ":rocket::smile::+1:".repeat(1000)));
    corpus.push((
        "crlf",
        "line one\r\nline two\r\n\r\n# heading\r\n```\r\ncode\r\n```\r\n".repeat(300),
    ));
    corpus.push((
        "unicode_mixed",
        "中文段落 with 😀 emoji and \u{0B} vertical tab\u{0C} form feed\r\n\u{2028}line sep\u{2029}para"
            .repeat(200),
    ));
    corpus.push(("link_dense", "[a](b)![c](d)[^1][]".repeat(3000)));
    corpus.push((
        "html_markdown_mix",
        "<b>*mix*</b> **<i>x</i>** `a` <sub>2</sub>\n".repeat(1500),
    ));
    corpus
}

fn assert_blocks_invariants(
    text: &str,
    buffer: &TextBuffer,
    blocks: &[MarkdownBlock],
    iteration: u64,
) {
    let total_lines = buffer.len_lines();
    let mut prev_line_end = 0usize;
    let mut prev_range_end = 0usize;
    for (ix, block) in blocks.iter().enumerate() {
        assert_eq!(
            block.id, ix,
            "soak iteration {iteration}: block id must be sequential"
        );
        assert!(
            block.range.start <= block.range.end && block.range.end <= text.len(),
            "soak iteration {iteration}: block range out of bounds"
        );
        assert!(
            text.is_char_boundary(block.range.start) && text.is_char_boundary(block.range.end),
            "soak iteration {iteration}: block range not on char boundary"
        );
        assert!(
            block.range.start >= prev_range_end,
            "soak iteration {iteration}: block ranges overlap or go backwards"
        );
        assert!(
            block.line_range.start < block.line_range.end && block.line_range.end <= total_lines,
            "soak iteration {iteration}: block line range invalid"
        );
        assert_eq!(
            block.line_range.start, prev_line_end,
            "soak iteration {iteration}: block line ranges must cover every line contiguously"
        );
        prev_line_end = block.line_range.end;
        prev_range_end = block.range.end;
    }
    if !blocks.is_empty() {
        assert_eq!(
            prev_line_end, total_lines,
            "soak iteration {iteration}: blocks must cover all {total_lines} lines"
        );
    }
}

fn check_inline_spans(text: &str, spans: &[InlineSpan], iteration: u64) {
    for span in spans {
        assert!(
            span.full_range.start <= span.full_range.end && span.full_range.end <= text.len(),
            "soak iteration {iteration}: inline span out of bounds"
        );
        assert!(
            text.is_char_boundary(span.full_range.start)
                && text.is_char_boundary(span.full_range.end),
            "soak iteration {iteration}: inline span not on char boundary"
        );
        for range in [&span.open_marker, &span.content_range, &span.close_marker] {
            assert!(
                range.start <= range.end,
                "soak iteration {iteration}: inline subrange reversed"
            );
            assert!(
                range.start >= span.full_range.start && range.end <= span.full_range.end,
                "soak iteration {iteration}: inline subrange escapes full range"
            );
            assert!(
                text.is_char_boundary(range.start) && text.is_char_boundary(range.end),
                "soak iteration {iteration}: inline subrange not on char boundary"
            );
        }
    }
}

fn check_matches(text: &str, matches: &[FindMatch], iteration: u64) {
    let mut prev_end = 0usize;
    for m in matches {
        assert!(
            m.range.start < m.range.end,
            "soak iteration {iteration}: empty match range"
        );
        assert!(
            m.range.start >= prev_end,
            "soak iteration {iteration}: matches overlap or unsorted"
        );
        assert!(
            m.range.end <= text.len(),
            "soak iteration {iteration}: match out of bounds"
        );
        assert!(
            text.is_char_boundary(m.range.start) && text.is_char_boundary(m.range.end),
            "soak iteration {iteration}: match not on char boundary"
        );
        prev_end = m.range.end;
    }
}

fn exercise(input: &str, rng: &mut Rng, iteration: u64) {
    // 1. 块解析与大纲
    let buffer = TextBuffer::from_text(input);
    let blocks = parse_blocks(&buffer);
    assert_blocks_invariants(input, &buffer, &blocks, iteration);
    let outline = extract_outline(&blocks);
    assert!(outline.len() <= blocks.len());

    // 2. 行内解析（整段 + 前若干块切片）
    check_inline_spans(input, &parse_inline_spans(input, 0), iteration);
    for block in blocks.iter().take(16) {
        let slice = &input[block.range.clone()];
        for span in parse_inline_spans(slice, block.range.start) {
            assert!(
                span.full_range.start >= block.range.start
                    && span.full_range.end <= block.range.end,
                "soak iteration {iteration}: block slice span escapes block range"
            );
        }
    }

    // 3. 字数统计
    let stats = compute_stats(input);
    assert!(stats.chars_no_spaces <= stats.chars_with_spaces);
    assert!(stats.words <= stats.chars_no_spaces);
    assert_eq!(
        stats.reading_minutes,
        if stats.words == 0 {
            0
        } else {
            stats.words.div_ceil(220)
        }
    );
    let rope = Rope::from_str(input);
    let rope_stats = compute_stats_rope(&rope);
    assert!(rope_stats.chars_no_spaces <= rope_stats.chars_with_spaces);

    // 4. HTML / 纯文本 / Emoji
    let nodes = parse_html_nodes(input);
    let _ = is_semantic_rich_html(&nodes);
    let _ = html_to_markdown(input);
    let _ = html_to_markdown_if_rich(input);
    let _ = strip_markdown_to_plain_text(input);
    let _ = expand_emoji_shortcodes_in_text(input);
    let _ = detect_paste_url(input);

    // 5. 数学渲染
    let math_node = parse_latex_math(input);
    let _ = render_math_to_html(&math_node, false);
    let _ = render_math_to_html(&math_node, true);
    let _ = math_needs_box_layout(input);
    let _ = format_inline_math_unicode(input);

    // 6. 查找与替换
    for query in ["a", "**", "中", "\n", "```"] {
        let opts = FindOptions {
            query: query.to_string(),
            case_sensitive: false,
            whole_word: false,
            use_regex: false,
        };
        let matches = find_matches(input, &opts).expect("literal find should not fail");
        check_matches(input, &matches, iteration);
        let rope_matches =
            find_matches_rope(&rope, &opts).expect("rope literal find should not fail");
        assert_eq!(
            rope_matches, matches,
            "soak iteration {iteration}: rope find diverges from str find"
        );
        if let Some((count, replaced)) =
            replace_all_with_options(input, &opts, "[x]").expect("literal replace should not fail")
        {
            assert_eq!(count, matches.len());
            assert_eq!(replaced, replace_all_in_text(input, &matches, "[x]"));
        }
    }

    // 7. 模糊匹配
    let prefix: String = input.chars().take(6).collect();
    let fuzzy = fuzzy_match_subsequence(&prefix, input).expect("prefix is a subsequence");
    assert_eq!(fuzzy.matched_char_indices.len(), prefix.chars().count());
    assert!(fuzzy.matched_char_indices.windows(2).all(|w| w[0] < w[1]));
    let target_chars = input.chars().count();
    for idx in &fuzzy.matched_char_indices {
        assert!(*idx < target_chars);
    }

    // 8. 文档增量编辑与全量重解析一致性
    let mut doc = Document::new(1, input, None);
    assert_eq!(
        doc.blocks, blocks,
        "soak iteration {iteration}: initial blocks diverged"
    );
    assert_eq!(
        doc.outline, outline,
        "soak iteration {iteration}: initial outline diverged"
    );
    let mut expected = input.to_string();
    let edits = 1 + rng.below(4);
    for step in 0..edits {
        let len = expected.len();
        let (start_raw, end_raw) = if len == 0 {
            (0, 0)
        } else {
            let a = rng.below(len + 1);
            let b = rng.below(len + 1);
            if a <= b { (a, b) } else { (b, a) }
        };
        let start = clamp_char_boundary(&expected, start_raw);
        let end = clamp_char_boundary(&expected, end_raw).max(start);
        let raw_insert = EDIT_SNIPPETS[rng.below(EDIT_SNIPPETS.len())];
        // 与 `Document::replace_range` 的 CRLF 规范化保持一致（循环消除嵌套 CRLF）。
        let insert = if raw_insert.contains("\r\n") {
            let mut text = raw_insert.replace("\r\n", "\n");
            while text.contains("\r\n") {
                text = text.replace("\r\n", "\n");
            }
            text
        } else {
            raw_insert.to_string()
        };
        let mut next = String::with_capacity(expected.len() + insert.len());
        next.push_str(&expected[..start]);
        next.push_str(&insert);
        next.push_str(&expected[end..]);

        doc.replace_range(start..end, &insert, CoalesceKind::None);
        expected = next;

        assert_eq!(
            doc.buffer.text(),
            expected,
            "soak iteration {iteration} edit {step}: buffer diverged"
        );
        let full_blocks = parse_blocks(&doc.buffer);
        assert_eq!(
            doc.blocks, full_blocks,
            "soak iteration {iteration} edit {step}: incremental blocks diverged"
        );
        assert_eq!(
            doc.outline,
            extract_outline(&doc.blocks),
            "soak iteration {iteration} edit {step}: outline diverged"
        );
    }
    // 统计按节流窗口刷新；仅小文档能同步刷新，大文档走异步统计路径。
    if doc.buffer.len_bytes() < STATS_ASYNC_THRESHOLD_BYTES {
        doc.refresh_stats_if_due(true);
        assert_eq!(
            doc.stats,
            compute_stats_rope(doc.buffer.rope()),
            "soak iteration {iteration}: document stats diverged"
        );
    }
}

#[test]
#[ignore = "long-running soak stress test; run with --ignored to enable"]
fn soak_core_pipelines_under_adversarial_corpus() {
    let seconds = env_parse_u64("ZEROVIEW_SOAK_SECONDS");
    let iters = env_parse_u64("ZEROVIEW_SOAK_ITERS").unwrap_or(if seconds.is_some() {
        u64::MAX
    } else {
        32
    });
    let seed = env_parse_u64("ZEROVIEW_SOAK_SEED").unwrap_or(DEFAULT_SEED);
    let corpus = build_corpus();
    let mut rng = Rng(seed | 1);
    let started = Instant::now();

    let mut iteration = 0u64;
    loop {
        if let Some(limit) = seconds
            && iteration > 0
            && started.elapsed() >= Duration::from_secs(limit)
        {
            break;
        }
        if iteration >= iters {
            break;
        }
        let (name, base) = &corpus[(iteration as usize) % corpus.len()];
        let input = if iteration.is_multiple_of(3) {
            base.clone()
        } else {
            mutate(base, &mut rng)
        };
        exercise(&input, &mut rng, iteration);
        if iteration.is_multiple_of(8) {
            println!(
                "[soak] iteration {iteration} corpus={name} len={} elapsed={:.2}s",
                input.len(),
                started.elapsed().as_secs_f64()
            );
        }
        iteration += 1;
    }

    println!(
        "[soak] finished {iteration} iterations in {:.2}s (seed=0x{seed:x})",
        started.elapsed().as_secs_f64()
    );
    assert!(iteration > 0, "soak must run at least one iteration");
}
