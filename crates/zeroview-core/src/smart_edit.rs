use crate::buffer::{CoalesceKind, Selection};
use crate::document::{Document, ViewMode};
use crate::markdown::{
    BlockKind, MarkdownBlock, parse_atx_heading, parse_blockquote_prefix, parse_callout_header,
    parse_fence_open, parse_footnote_def_prefix,
};
use crate::outline::strip_inline_markdown;
use std::ops::Range;

/// 围栏自动闭合时向前扫描的最大行数上限。
const FENCE_LOOKAHEAD_LINES: usize = 64;

/// `Shift+Enter` 列表对齐续行的最大前导空格数上限。
const SOFT_BREAK_MAX_LIST_ALIGN: usize = 16;

/// 根据是否处于代码块上下文返回字符对应的 `(左配对符, 右配对符)`。
fn matching_pair(ch: char, in_code_block: bool) -> Option<(char, char)> {
    match ch {
        '(' => Some(('(', ')')),
        '[' => Some(('[', ']')),
        '{' => Some(('{', '}')),
        '"' => Some(('"', '"')),
        '`' => Some(('`', '`')),
        '*' if !in_code_block => Some(('*', '*')),
        '_' if !in_code_block => Some(('_', '_')),
        '~' if !in_code_block => Some(('~', '~')),
        '$' if !in_code_block => Some(('$', '$')),
        _ => None,
    }
}

/// 判断字符是否属于当前上下文允许跳过（skip-over）的闭合符或对称符。
fn is_closing_char(ch: char, in_code_block: bool) -> bool {
    match ch {
        ')' | ']' | '}' | '"' | '`' => true,
        '*' | '_' | '~' | '$' => !in_code_block,
        _ => false,
    }
}

/// 判断字符是否满足双标记升级（`*|*` -> `**|**` 等）的左侧开头边界条件。
fn is_opening_boundary(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(c) if c.is_whitespace() => true,
        Some('(' | '[' | '{' | '<' | '>' | '（' | '【' | '《' | '“') => true,
        _ => false,
    }
}

/// 判断光标右侧字符是否允许触发空选区自动配对。
fn is_auto_pair_right_ok(next: Option<char>) -> bool {
    match next {
        None => true,
        Some(c) if c.is_whitespace() => true,
        Some(
            ')' | ']' | '}' | ',' | '.' | ';' | ':' | '!' | '?' | '，' | '。' | '、' | '；' | '：'
            | '）' | '】' | '》',
        ) => true,
        _ => false,
    }
}

/// 判断光标前文本末尾是否紧邻奇数个连续转义反斜杠 `\`。
fn has_odd_leading_backslashes(prefix: &str) -> bool {
    prefix.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1
}

/// 判断当前是否正在行首敲击第三个及以上的反引号以开启代码围栏（`0..=3` 空格 + `>= 2` 个 `` ` ``）。
fn is_opening_backtick_fence_prefix(line_prefix: &str, line_suffix: &str) -> bool {
    if !line_suffix.trim().is_empty() {
        return false;
    }
    let bytes = line_prefix.as_bytes();
    let mut leading_spaces = 0usize;
    while leading_spaces < bytes.len() && bytes[leading_spaces] == b' ' {
        leading_spaces += 1;
    }
    if leading_spaces > 3 {
        return false;
    }
    let rest = &line_prefix[leading_spaces..];
    rest.len() >= 2 && rest.bytes().all(|b| b == b'`')
}

/// 按行号二分查找覆盖该行的块。
fn block_for_line(doc: &Document, line_idx: usize) -> Option<&MarkdownBlock> {
    let ix = doc.blocks.partition_point(|b| b.line_range.end <= line_idx);
    doc.blocks
        .get(ix)
        .filter(|b| line_idx >= b.line_range.start)
}

/// 判断当前光标所在块是否为代码块。
fn is_in_code_block(doc: &Document) -> bool {
    matches!(
        doc.active_block_index().and_then(|ix| doc.blocks.get(ix)),
        Some(b) if matches!(b.kind, BlockKind::CodeBlock { .. })
    )
}

/// 从 `line_start` 开始的前导缩进 `leading_ws` 中定位一级缩进（1 个 `\t` 或 2 个空格）的删除字节区间。
fn find_one_indent_removal_range(leading_ws: &str, line_start: usize) -> Option<Range<usize>> {
    if leading_ws.starts_with('\t') {
        Some(line_start..(line_start + 1))
    } else if leading_ws.starts_with("  ") {
        Some(line_start..(line_start + 2))
    } else {
        leading_ws
            .rfind('\t')
            .map(|tab_pos| (line_start + tab_pos)..(line_start + tab_pos + 1))
    }
}

/// 计算单行反缩进时在行首需要移除的字节长度（1 个 `\t` 或最多 2 个空格）。
fn outdent_remove_len(line_text: &str) -> usize {
    if line_text.starts_with("  ") {
        2
    } else if line_text.starts_with('\t') || line_text.starts_with(' ') {
        1
    } else {
        0
    }
}

/// 围栏类型：反引号围栏、波浪线围栏或数学公式块 `$$`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpeningFenceKind {
    Backtick(usize),
    Tilde(usize),
    Dollar,
}

/// 解析出的开围栏结构信息。
struct OpeningFence<'a> {
    indent: &'a str,
    fence: &'a str,
    kind: OpeningFenceKind,
}

/// 尝试将单行解析为开围栏（允许 `0..=3` 个前导空格）：```` ```<lang> ````、`~~~<lang>` 或 `$$`。
fn try_parse_opening_fence(line: &str) -> Option<OpeningFence<'_>> {
    let bytes = line.as_bytes();
    let mut indent_len = 0usize;
    while indent_len < bytes.len() && bytes[indent_len] == b' ' {
        indent_len += 1;
    }
    if indent_len > 3 {
        return None;
    }
    let indent = &line[..indent_len];
    let rest = &line[indent_len..];

    if rest.starts_with("```") {
        let count = rest.bytes().take_while(|&b| b == b'`').count();
        let lang_part = &rest[count..];
        if lang_part.contains('`') {
            return None;
        }
        return Some(OpeningFence {
            indent,
            fence: &rest[..count],
            kind: OpeningFenceKind::Backtick(count),
        });
    }

    if rest.starts_with("~~~") {
        let count = rest.bytes().take_while(|&b| b == b'~').count();
        return Some(OpeningFence {
            indent,
            fence: &rest[..count],
            kind: OpeningFenceKind::Tilde(count),
        });
    }

    if rest.trim_end() == "$$" {
        return Some(OpeningFence {
            indent,
            fence: "$$",
            kind: OpeningFenceKind::Dollar,
        });
    }

    None
}

/// 判断给定行是否为匹配 `(fence_char, min_len)` 的闭合围栏行。
fn is_fence_close_line(line: &str, fence_char: char, min_len: usize) -> bool {
    let bytes = line.as_bytes();
    let mut leading = 0usize;
    while leading < bytes.len() && bytes[leading] == b' ' {
        leading += 1;
    }
    if leading > 3 {
        return false;
    }
    let rest = &line[leading..];
    let count = rest.chars().take_while(|&c| c == fence_char).count();
    count >= min_len && rest[count * fence_char.len_utf8()..].trim().is_empty()
}

/// 向前扫描最多 64 行（至文档尾），通过同字符围栏配对跟踪判断是否已存在未被后续围栏消解的孤立闭合围栏。
fn has_unmatched_closing_fence(
    doc: &Document,
    from_line_idx: usize,
    kind: OpeningFenceKind,
) -> bool {
    let total = doc.buffer.len_lines();
    let end = (from_line_idx + 1 + FENCE_LOOKAHEAD_LINES).min(total);
    match kind {
        OpeningFenceKind::Backtick(min_len) | OpeningFenceKind::Tilde(min_len) => {
            let fence_char = match kind {
                OpeningFenceKind::Backtick(_) => '`',
                OpeningFenceKind::Tilde(_) => '~',
                OpeningFenceKind::Dollar => unreachable!(),
            };
            // 记录当前尚未闭合的内部围栏 `(长度, 是否为裸围栏)`：
            // 完整裸代码块（一对裸围栏）会相互消解；只有残余可匹配 `min_len` 的孤立裸围栏才视为已有闭合。
            let mut open_inner: Option<(usize, bool)> = None;
            for scan in (from_line_idx + 1)..end {
                let candidate = doc.buffer.line_text(scan);
                let Some((fc, len, _, lang)) = parse_fence_open(&candidate) else {
                    continue;
                };
                if fc != fence_char {
                    continue;
                }
                match open_inner {
                    None => {
                        open_inner = Some((len, lang.is_none()));
                    }
                    Some((open_len, is_bare)) => {
                        if lang.is_none() && len >= open_len {
                            open_inner = None;
                        } else if is_bare
                            && open_len >= min_len
                            && lang.is_some()
                            && len >= open_len
                        {
                            // 先前未闭合的裸围栏在遇到同级别带语言新开围栏前仍孤立存在，判定为当前开围栏的闭合。
                            return true;
                        }
                    }
                }
            }
            matches!(open_inner, Some((open_len, true)) if open_len >= min_len)
        }
        OpeningFenceKind::Dollar => {
            // 统计后续 `$$` 独立围栏行数量：奇数个说明存在尚未配对的孤立闭合围栏。
            let mut count = 0usize;
            for scan in (from_line_idx + 1)..end {
                let candidate = doc.buffer.line_text(scan);
                if candidate.trim() == "$$" {
                    count += 1;
                }
            }
            count % 2 == 1
        }
    }
}

/// 提取 `line_text` 在光标列 `col_bytes` 以内的前导空白（空格或 Tab）。
fn leading_ws_before_caret(line_text: &str, col_bytes: usize) -> &str {
    let bytes = line_text.as_bytes();
    let limit = col_bytes.min(bytes.len());
    let mut ws_len = 0usize;
    while ws_len < limit && matches!(bytes[ws_len], b' ' | b'\t') {
        ws_len += 1;
    }
    &line_text[..ws_len]
}

/// 判断给定行是否为已闭合代码块的结束围栏行。
fn is_code_block_close_line(block: &MarkdownBlock, line_idx: usize) -> bool {
    matches!(
        block.kind,
        BlockKind::CodeBlock {
            fence_end_range: Some(_),
            ..
        }
    ) && line_idx + 1 == block.line_range.end
        && line_idx > block.line_range.start
}

/// 计算逻辑行在当前视图模式下的可见正文起始字节偏移：
/// `LivePreview` 下对 `Heading` / `ListItem` / `Blockquote` 返回 `content_range.start`，其余返回 `line_start`。
pub fn visible_line_content_start(doc: &Document, line_idx: usize) -> usize {
    let line_range = doc.buffer.line_byte_range(line_idx);
    if doc.view_mode != ViewMode::LivePreview {
        return line_range.start;
    }
    match block_for_line(doc, line_idx) {
        Some(block) => match &block.kind {
            BlockKind::Heading { content_range, .. }
            | BlockKind::ListItem { content_range, .. }
            | BlockKind::Blockquote { content_range, .. } => {
                content_range.start.clamp(line_range.start, line_range.end)
            }
            BlockKind::Callout { .. } if line_idx > block.line_range.start => {
                let line_text = doc.buffer.line_text(line_idx);
                let prefix_len = parse_blockquote_prefix(&line_text)
                    .map(|(_, len)| len)
                    .unwrap_or(0);
                (line_range.start + prefix_len).clamp(line_range.start, line_range.end)
            }
            BlockKind::FootnoteDef { content_range, .. } if line_idx == block.line_range.start => {
                content_range.start.clamp(line_range.start, line_range.end)
            }
            _ => line_range.start,
        },
        None => line_range.start,
    }
}

/// 剥离单行中的有序/无序/任务列表前缀，返回正文切片。
fn strip_list_prefix(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() && (bytes[idx] == b' ' || bytes[idx] == b'\t') {
        idx += 1;
    }
    let rest = &line[idx..];
    let marker_len = if rest.starts_with("- ") || rest.starts_with("* ") || rest.starts_with("+ ") {
        2usize
    } else {
        let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 || digits > 9 {
            return None;
        }
        let after_digits = &rest[digits..];
        if !after_digits.starts_with(". ") && !after_digits.starts_with(") ") {
            return None;
        }
        digits + 2
    };

    let marker_end = idx + marker_len;
    let after_marker = &line[marker_end..];
    let content_start = if after_marker.starts_with("[ ] ")
        || after_marker.starts_with("[x] ")
        || after_marker.starts_with("[X] ")
    {
        marker_end + 4
    } else if after_marker == "[ ]" || after_marker == "[x]" || after_marker == "[X]" {
        marker_end + 3
    } else {
        marker_end
    };
    Some(&line[content_start..])
}

/// 剥离 ATX 标题末尾仅由空白分隔的闭合 `#` 装饰符（保留如 `C#` 中的 `#`）。
fn strip_optional_closing_hashes(s: &str) -> &str {
    let trimmed = s.trim_end();
    let without_hashes = trimmed.trim_end_matches('#');
    if without_hashes.len() == trimmed.len() {
        return s;
    }
    if without_hashes.is_empty() || without_hashes.ends_with(char::is_whitespace) {
        without_hashes.trim_end()
    } else {
        s
    }
}

/// 剥离非代码块单行的块级前缀（多级引用、ATX 标题、有序/无序/任务列表）。
fn strip_block_prefixes(line: &str) -> &str {
    let mut cur = line;
    if let Some((_, marker_len)) = parse_blockquote_prefix(cur) {
        cur = &cur[marker_len..];
    }
    if let Some((_, marker_len)) = parse_atx_heading(cur) {
        return strip_optional_closing_hashes(&cur[marker_len..]);
    }
    if let Some(after_list) = strip_list_prefix(cur) {
        return after_list;
    }
    cur
}

/// 判断单行是否为 GFM 表格对齐分隔行（如 `|---|:---:|---:|`）。
fn is_gfm_table_separator_line(line: &str) -> bool {
    let Some(cells) = crate::table_edit::split_table_row(line) else {
        return false;
    };
    !cells.is_empty()
        && cells.iter().all(|c| {
            let t = c.trim();
            !t.is_empty() && t.chars().all(|ch| ch == '-' || ch == ':') && t.contains('-')
        })
}

/// 判断标签名是否为常见 HTML 标签，用于纯文本剥离时精准移除 HTML 标记而保留 `Vec<String>` 等代码泛型。
fn is_known_html_tag_name(tag: &str) -> bool {
    crate::html::is_block_html_tag(tag)
        || matches!(
            tag,
            "a" | "abbr"
                | "b"
                | "bdi"
                | "bdo"
                | "big"
                | "cite"
                | "code"
                | "data"
                | "del"
                | "dfn"
                | "em"
                | "font"
                | "i"
                | "input"
                | "ins"
                | "kbd"
                | "label"
                | "mark"
                | "q"
                | "rb"
                | "rp"
                | "rt"
                | "ruby"
                | "s"
                | "samp"
                | "small"
                | "source"
                | "span"
                | "strike"
                | "strong"
                | "sub"
                | "sup"
                | "time"
                | "tt"
                | "u"
                | "var"
                | "wbr"
        )
}

/// 剥离单行文本中的 HTML 注释与已知 HTML 标签，并解码 HTML 实体（保留非 HTML 尖括号如 `Vec<String>` 与行内反引号）。
fn strip_known_html_tags_and_entities(input: &str, br_replacement: &str) -> (String, bool) {
    if !input.contains('<') && !input.contains('&') {
        return (input.to_string(), false);
    }
    let mut out = String::with_capacity(input.len());
    let mut stripped_any_tag = false;
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut in_code_ticks = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let tick_len = i - start;
            if in_code_ticks == 0 {
                in_code_ticks = tick_len;
            } else if in_code_ticks == tick_len {
                in_code_ticks = 0;
            }
            out.push_str(&input[start..i]);
            continue;
        }
        if in_code_ticks == 0 && bytes[i] == b'<' {
            if input[i..].starts_with("<!--") {
                stripped_any_tag = true;
                if let Some(rel) = input[i + 4..].find("-->") {
                    i += 4 + rel + 3;
                } else {
                    break;
                }
                continue;
            }
            if let Some((tag, is_closing)) = crate::html::peek_html_tag_name(&input[i..])
                && is_known_html_tag_name(&tag)
                && let Some(close_rel) = crate::html::find_tag_close(&input[i..])
            {
                stripped_any_tag = true;
                let after = i + close_rel + 1;
                if tag == "br" {
                    out.push_str(br_replacement);
                } else if is_closing && matches!(tag.as_str(), "td" | "th") {
                    // 若同行后面紧跟下一个 `<td>`/`<th>`，插入制表符保持表格列分隔。
                    let rest = input[after..].trim_start();
                    if rest.starts_with("<td")
                        || rest.starts_with("<TD")
                        || rest.starts_with("<th")
                        || rest.starts_with("<TH")
                    {
                        out.push('\t');
                    }
                }
                i = after;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    let decoded = if out.contains('&') {
        crate::html::decode_html_entities(&out)
    } else {
        out
    };
    (decoded, stripped_any_tag)
}

/// 将 Markdown 文本剥离为纯文本：
/// - 跳过围栏行并原样保留代码块内容；
/// - 跳过 GFM 表格对齐分隔行并将表格行转为 `\t` 分隔的干净制表文本；
/// - 去除块级前缀、行内格式标记、常见 HTML 标签及实体编码。
pub fn strip_markdown_to_plain_text(md: &str) -> String {
    if md.is_empty() {
        return String::new();
    }
    let raw_lines: Vec<&str> = md
        .split('\n')
        .map(|raw| raw.strip_suffix('\r').unwrap_or(raw))
        .collect();
    let sep_flags: Vec<bool> = raw_lines
        .iter()
        .map(|l| is_gfm_table_separator_line(l))
        .collect();

    let mut out_lines = Vec::new();
    let mut active_fence: Option<(char, usize)> = None;

    for (idx, &line) in raw_lines.iter().enumerate() {
        if let Some((fence_char, min_len)) = active_fence {
            if is_fence_close_line(line, fence_char, min_len) {
                active_fence = None;
            } else {
                out_lines.push(line.to_string());
            }
            continue;
        }

        if let Some((fence_char, fence_len, _, _)) = parse_fence_open(line) {
            active_fence = Some((fence_char, fence_len));
            continue;
        }

        // GFM 表格分隔行直接跳过；表头/数据行转为 `\t` 分隔的纯文本单元格。
        if sep_flags[idx] {
            continue;
        }
        let trimmed = line.trim();
        let near_table_sep =
            (idx > 0 && sep_flags[idx - 1]) || (idx + 1 < sep_flags.len() && sep_flags[idx + 1]);
        let looks_like_table_row =
            (trimmed.starts_with('|') && trimmed.ends_with('|') && trimmed.len() >= 2)
                || (near_table_sep && trimmed.contains('|'));
        if looks_like_table_row && let Some(cells) = crate::table_edit::split_table_row(line) {
            let plain_cells: Vec<String> = cells
                .into_iter()
                .map(|c| {
                    let unescaped = c.replace("\\|", "|");
                    let (no_html, _) = strip_known_html_tags_and_entities(&unescaped, " ");
                    strip_inline_markdown(&no_html).trim().to_string()
                })
                .collect();
            out_lines.push(plain_cells.join("\t"));
            continue;
        }

        // `[TOC]` 占位符行在纯文本中直接忽略
        if trimmed.eq_ignore_ascii_case("[toc]") {
            continue;
        }
        // Callout 首行 `> [!NOTE] 自定义标题` 转为可读标题文本
        if let Some((1, q_len)) = parse_blockquote_prefix(line)
            && let Some((kind, custom_title, _)) = parse_callout_header(&line[q_len..])
        {
            let title = custom_title.unwrap_or_else(|| kind.default_title().to_string());
            out_lines.push(strip_inline_markdown(&title));
            continue;
        }
        // 脚注定义行 `[^1]: 正文` 转为 `[1] 正文`
        if let Some(fn_def) = parse_footnote_def_prefix(line, 0) {
            let body = strip_inline_markdown(&line[fn_def.content_start..]);
            if body.is_empty() {
                out_lines.push(format!("[{}]", fn_def.display_label));
            } else {
                out_lines.push(format!("[{}] {body}", fn_def.display_label));
            }
            continue;
        }

        let stripped_block = strip_block_prefixes(line);
        if stripped_block.trim().is_empty() {
            out_lines.push(String::new());
            continue;
        }

        let (no_html, stripped_html) = strip_known_html_tags_and_entities(stripped_block, "\n");
        let plain_line = strip_inline_markdown(&no_html);
        // 仅由 HTML 包装标签（如 `<div align="center">` / `</div>`）组成的行剥离后直接忽略，避免插入多余空行。
        if stripped_html && plain_line.trim().is_empty() {
            continue;
        }
        let cleaned = if stripped_html && stripped_block.trim_start().starts_with('<') {
            plain_line.trim_start().to_string()
        } else {
            plain_line
        };
        out_lines.push(cleaned);
    }

    out_lines.join("\n")
}

/// 从单行 Markdown 图片或 HTML `<img>` 中提取当前生效的百分比缩放值（如 `style="zoom:50%"` → `Some(50)`）。
pub fn extract_image_zoom_percent(raw: &str) -> Option<u16> {
    let lower = raw.to_ascii_lowercase();
    let pos = lower.find("zoom")?;
    let after = lower[pos + 4..].trim_start();
    let after = after.strip_prefix(':')?.trim_start();
    let digits: String = after
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let val: f32 = digits.parse().ok()?;
    let rest = after[digits.len()..].trim_start();
    let pct = if rest.starts_with('%') {
        val.round()
    } else if val > 0.0 && val <= 4.0 {
        (val * 100.0).round()
    } else {
        return None;
    };
    Some(pct.clamp(10.0, 400.0) as u16)
}

fn escape_html_attr_value(val: &str) -> String {
    val.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// 将独立图片行（Markdown `![alt](url)` 或单张 HTML `<img ...>`）改写为指定缩放百分比 `zoom_percent`：
/// - `Some(pct)`（非 `100`）：转为或更新为 Typora 兼容的 `<img src="..." alt="..." style="zoom:{pct}%;" />`；
/// - `None` 或 `Some(100)`：移除 `zoom`，若仅剩 `src`/`alt` 则还原为干净的 `![alt](url)`。
pub fn rewrite_image_zoom_markdown(raw: &str, zoom_percent: Option<u16>) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lead_len = raw.len() - raw.trim_start().len();
    let lead = &raw[..lead_len];
    let target_zoom = zoom_percent.filter(|&p| p != 100).map(|p| p.clamp(10, 400));

    // 1. 独立 Markdown 图片 `![alt](url)`
    if trimmed.starts_with("![") {
        let spans = crate::markdown::parse_inline_spans(trimmed, 0);
        if spans.len() == 1
            && spans[0].kind == crate::markdown::InlineSpanKind::Image
            && spans[0].full_range == (0..trimmed.len())
            && let Some(url) = &spans[0].url
        {
            let pct = target_zoom?;
            let alt = &trimmed[spans[0].content_range.clone()];
            let src_esc = escape_html_attr_value(url);
            let out = if alt.is_empty() {
                format!("{lead}<img src=\"{src_esc}\" style=\"zoom:{pct}%;\" />")
            } else {
                let alt_esc = escape_html_attr_value(alt);
                format!("{lead}<img src=\"{src_esc}\" alt=\"{alt_esc}\" style=\"zoom:{pct}%;\" />")
            };
            return Some(out);
        }
        return None;
    }

    // 2. 单张 HTML `<img ...>` 标签
    if trimmed
        .as_bytes()
        .get(..4)
        .is_some_and(|b| b.eq_ignore_ascii_case(b"<img"))
        && let Some(close_rel) = crate::html::find_tag_close(trimmed)
        && close_rel + 1 == trimmed.len()
    {
        let inner = trimmed[4..close_rel].trim().trim_end_matches('/').trim();
        let attrs = crate::html::parse_tag_attrs(inner);
        let src = attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("src"))
            .map(|(_, v)| v.clone())?;
        let alt = attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("alt"))
            .map(|(_, v)| v.clone())
            .unwrap_or_default();

        // 过滤并更新 `style` 属性中的 `zoom` 声明，保留其余 CSS 属性与其他 HTML 属性
        let mut other_attrs: Vec<(String, String)> = Vec::new();
        let mut other_styles: Vec<String> = Vec::new();
        for (k, v) in attrs {
            if k.eq_ignore_ascii_case("src") || k.eq_ignore_ascii_case("alt") {
                continue;
            }
            if k.eq_ignore_ascii_case("style") {
                for decl in v.split(';') {
                    let d = decl.trim();
                    if d.is_empty() {
                        continue;
                    }
                    let prop = d.split(':').next().unwrap_or("").trim();
                    if !prop.eq_ignore_ascii_case("zoom") {
                        other_styles.push(d.to_string());
                    }
                }
            } else {
                other_attrs.push((k, v));
            }
        }

        if let Some(pct) = target_zoom {
            other_styles.push(format!("zoom:{pct}%"));
        } else if other_attrs.is_empty() && other_styles.is_empty() && !src.contains('\n') {
            // 还原为 100% 且无多余属性时恢复最清爽的 Markdown 图片语法
            let dest = if src.chars().any(char::is_whitespace) {
                format!("<{src}>")
            } else {
                src
            };
            return Some(format!("{lead}![{alt}]({dest})"));
        }

        let mut tag = format!("{lead}<img src=\"{}\"", escape_html_attr_value(&src));
        if !alt.is_empty() {
            tag.push_str(&format!(" alt=\"{}\"", escape_html_attr_value(&alt)));
        }
        for (k, v) in other_attrs {
            tag.push_str(&format!(" {k}=\"{}\"", escape_html_attr_value(&v)));
        }
        if !other_styles.is_empty() {
            let joined = other_styles.join("; ");
            tag.push_str(&format!(" style=\"{};\"", escape_html_attr_value(&joined)));
        }
        tag.push_str(" />");
        return (tag != raw).then_some(tag);
    }

    None
}

/// 尝试将折叠选区右侧或自身紧邻的闭合符做跳过或双标记升级处理。
fn try_skip_or_upgrade_closing(
    doc: &mut Document,
    ch: char,
    in_code_block: bool,
    pos: usize,
    line_start: usize,
    prev_char: Option<char>,
    next_char: Option<char>,
) -> bool {
    if next_char != Some(ch) || !is_closing_char(ch, in_code_block) {
        return false;
    }

    // 针对 `*` / `~` / `$`：若处于空对标记 `*|*` / `~|~` / `$|$` 且左标记前满足开头边界，则升级为双标记。
    if matches!(ch, '*' | '~' | '$') && prev_char == Some(ch) {
        let left_mark_start = pos.saturating_sub(ch.len_utf8());
        let before_left = if left_mark_start > line_start {
            doc.buffer
                .slice_string(line_start..left_mark_start)
                .chars()
                .next_back()
        } else {
            None
        };
        if before_left != Some(ch) && is_opening_boundary(before_left) {
            let mut pair = String::with_capacity(ch.len_utf8() * 2);
            pair.push(ch);
            pair.push(ch);
            doc.replace_range_with_selection(
                pos..pos,
                &pair,
                Selection::collapsed(pos + ch.len_utf8()),
            );
            return true;
        }
    }

    // 其余情况一律跳过右侧闭合符。
    doc.set_cursor(pos + ch.len_utf8(), false);
    true
}

/// `Document::smart_enter` 的无头核心实现：围栏闭合、代码块缩进继承、嵌套列表/多级引用续行与逐级退出。
pub(crate) fn smart_enter_impl(doc: &mut Document) {
    if doc.is_loading_full {
        return;
    }
    if doc.is_composing() {
        doc.commit_current_preedit();
    }
    if !doc.selection.is_collapsed() {
        doc.insert_text("\n");
        return;
    }

    let head = doc.selection.head;
    let line_idx = doc.cursor_line();
    let line_range = doc.buffer.line_byte_range(line_idx);
    let line_text = doc.buffer.line_text(line_idx);
    let active_block = doc
        .active_block_index()
        .and_then(|ix| doc.blocks.get(ix))
        .cloned();

    // 1. 围栏自动闭合（仅在非块内部行、且光标位于行尾或右侧仅剩空白时触发）
    let allow_fence_check = match active_block.as_ref().map(|b| (&b.kind, b.line_range.start)) {
        Some((BlockKind::CodeBlock { .. } | BlockKind::MathBlock { .. }, start_line)) => {
            line_idx == start_line
        }
        Some((BlockKind::Frontmatter { .. } | BlockKind::HtmlBlock { .. }, _)) => false,
        _ => true,
    };
    if allow_fence_check && head >= line_range.start && head <= line_range.end {
        let suffix = &line_text[(head - line_range.start)..];
        if suffix.trim().is_empty()
            && let Some(opening) = try_parse_opening_fence(&line_text)
            && !has_unmatched_closing_fence(doc, line_idx, opening.kind)
        {
            let snippet = format!("\n{}\n{}{}", opening.indent, opening.indent, opening.fence);
            let caret = head + 1 + opening.indent.len();
            doc.replace_range_with_selection(
                head..line_range.end,
                &snippet,
                Selection::collapsed(caret),
            );
            return;
        }
    }

    if let Some(block) = active_block {
        match block.kind {
            // 2. 代码块内容行回车继承前导空白（截断到光标列以内）
            BlockKind::CodeBlock { .. } => {
                let is_open_line = line_idx == block.line_range.start;
                if !is_open_line && !is_code_block_close_line(&block, line_idx) {
                    let col_bytes = head.saturating_sub(line_range.start);
                    let ws = leading_ws_before_caret(&line_text, col_bytes);
                    let insert = format!("\n{ws}");
                    doc.replace_range(head..head, &insert, CoalesceKind::None);
                    return;
                }
            }
            // 3. 嵌套列表与任务列表续行及空项逐级退出
            BlockKind::ListItem {
                ordered,
                number,
                task,
                marker_range,
                content_range,
                ..
            } if head >= content_range.start => {
                let content = doc.buffer.slice_string(content_range.clone());
                let suffix = if head <= line_range.end {
                    &line_text[(head - line_range.start)..]
                } else {
                    ""
                };
                let leading_len = marker_range
                    .start
                    .saturating_sub(line_range.start)
                    .min(line_text.len());
                let leading_ws = &line_text[..leading_len];

                if content.trim().is_empty() && suffix.trim().is_empty() {
                    if let Some(remove_range) =
                        find_one_indent_removal_range(leading_ws, line_range.start)
                    {
                        let next_caret = line_range.end.saturating_sub(remove_range.len());
                        doc.replace_range_with_selection(
                            remove_range,
                            "",
                            Selection::collapsed(next_caret),
                        );
                    } else {
                        doc.replace_range(line_range, "", CoalesceKind::None);
                    }
                    return;
                }

                let next_prefix = if ordered {
                    let next_num = number.unwrap_or(1) + 1;
                    let marker_slice = doc.buffer.slice_string(marker_range);
                    let sep = if marker_slice.trim_end().ends_with(')') {
                        ')'
                    } else {
                        '.'
                    };
                    if task.is_some() {
                        format!("\n{leading_ws}{next_num}{sep} [ ] ")
                    } else {
                        format!("\n{leading_ws}{next_num}{sep} ")
                    }
                } else if task.is_some() {
                    let bullet = line_text[leading_len..].chars().next().unwrap_or('-');
                    format!("\n{leading_ws}{bullet} [ ] ")
                } else {
                    let bullet = line_text[leading_len..].chars().next().unwrap_or('-');
                    format!("\n{leading_ws}{bullet} ")
                };
                doc.replace_range(head..head, &next_prefix, CoalesceKind::None);
                return;
            }
            // 4. 多级引用与 Callout 续行（修复 `> > ` 空格分隔）及空引用逐级退出
            BlockKind::Callout { .. } => {
                if let Some((depth, prefix_len)) = parse_blockquote_prefix(&line_text) {
                    let content_start = line_range.start + prefix_len;
                    if head >= content_start {
                        let is_header = line_idx == block.line_range.start;
                        let body = &line_text[prefix_len..];
                        let suffix = if head <= line_range.end {
                            &line_text[(head - line_range.start)..]
                        } else {
                            ""
                        };
                        if !is_header && body.trim().is_empty() && suffix.trim().is_empty() {
                            if depth > 1 {
                                let reduced = "> ".repeat(depth as usize - 1);
                                let next_caret = line_range.start + reduced.len();
                                doc.replace_range_with_selection(
                                    line_range,
                                    &reduced,
                                    Selection::collapsed(next_caret),
                                );
                            } else {
                                doc.replace_range(line_range, "", CoalesceKind::None);
                            }
                            return;
                        }
                        let prefix = format!("\n{}", "> ".repeat(depth as usize));
                        doc.replace_range(head..head, &prefix, CoalesceKind::None);
                        return;
                    }
                }
            }
            BlockKind::Blockquote {
                depth,
                content_range,
                ..
            } if head >= content_range.start => {
                let content = doc.buffer.slice_string(content_range);
                let suffix = if head <= line_range.end {
                    &line_text[(head - line_range.start)..]
                } else {
                    ""
                };
                if content.trim().is_empty() && suffix.trim().is_empty() {
                    if depth > 1 {
                        let reduced = "> ".repeat(depth as usize - 1);
                        let next_caret = line_range.start + reduced.len();
                        doc.replace_range_with_selection(
                            line_range,
                            &reduced,
                            Selection::collapsed(next_caret),
                        );
                    } else {
                        doc.replace_range(line_range, "", CoalesceKind::None);
                    }
                    return;
                }
                let prefix = format!("\n{}", "> ".repeat(depth as usize));
                doc.replace_range(head..head, &prefix, CoalesceKind::None);
                return;
            }
            _ => {}
        }
    }

    doc.insert_text("\n");
}

impl Document {
    /// 智能单字符输入：处理非空选区包裹、闭合符跳过、双标记升级及自动配对。
    /// 返回 `true` 表示事件已消费；返回 `false` 时由调用方回退普通 `insert_text`。
    pub fn try_smart_type_char(&mut self, ch: char) -> bool {
        if self.is_loading_full || self.is_composing() {
            return false;
        }
        let in_code_block = is_in_code_block(self);

        // 1. 非空选区包裹（右括号不触发包裹）
        if !self.selection.is_collapsed() {
            let Some((open, close)) = matching_pair(ch, in_code_block) else {
                return false;
            };
            let range = self.selection.range();
            let selected = self.buffer.slice_string(range.clone());
            let mut wrapped =
                String::with_capacity(open.len_utf8() + selected.len() + close.len_utf8());
            wrapped.push(open);
            wrapped.push_str(&selected);
            wrapped.push(close);
            let new_start = range.start + open.len_utf8();
            let new_end = new_start + selected.len();
            self.replace_range_with_selection(range, &wrapped, Selection::new(new_start, new_end));
            return true;
        }

        let pos = self.selection.head;
        let line_idx = self.cursor_line();
        let line_range = self.buffer.line_byte_range(line_idx);
        let pos_clamped = pos.clamp(line_range.start, line_range.end);
        let line_prefix = self.buffer.slice_string(line_range.start..pos_clamped);
        let line_suffix = self.buffer.slice_string(pos_clamped..line_range.end);
        let prev_char = line_prefix.chars().next_back();
        let next_char = line_suffix.chars().next();

        // 2. 奇数反斜杠转义态既不跳过闭合符也不自动配对
        if has_odd_leading_backslashes(&line_prefix) {
            return false;
        }

        // 3. 闭合符跳过与双标记升级
        if try_skip_or_upgrade_closing(
            self,
            ch,
            in_code_block,
            pos_clamped,
            line_range.start,
            prev_char,
            next_char,
        ) {
            return true;
        }

        // 4. 空选区自动配对前置守卫
        let Some((open, close)) = matching_pair(ch, in_code_block) else {
            return false;
        };
        if !is_auto_pair_right_ok(next_char) {
            return false;
        }
        if open == close && prev_char.is_some_and(|c| c.is_ascii_alphanumeric()) {
            return false;
        }
        if ch == '`' && is_opening_backtick_fence_prefix(&line_prefix, &line_suffix) {
            return false;
        }

        let mut pair = String::with_capacity(open.len_utf8() + close.len_utf8());
        pair.push(open);
        pair.push(close);
        self.replace_range_with_selection(
            pos_clamped..pos_clamped,
            &pair,
            Selection::collapsed(pos_clamped + open.len_utf8()),
        );
        true
    }

    /// 折叠选区、非 IME 组合态下删除左右紧邻的成对符号。
    pub(crate) fn try_smart_backspace_pair(&mut self) -> bool {
        if self.is_loading_full || self.is_composing() || !self.selection.is_collapsed() {
            return false;
        }
        let pos = self.selection.head;
        let line_idx = self.cursor_line();
        let line_range = self.buffer.line_byte_range(line_idx);
        if pos <= line_range.start || pos >= line_range.end {
            return false;
        }
        let left_str = self.buffer.slice_string(line_range.start..pos);
        let right_str = self.buffer.slice_string(pos..line_range.end);
        let Some(left_ch) = left_str.chars().next_back() else {
            return false;
        };
        let Some(right_ch) = right_str.chars().next() else {
            return false;
        };
        let in_code_block = is_in_code_block(self);
        if matching_pair(left_ch, in_code_block) == Some((left_ch, right_ch)) {
            let del_start = pos - left_ch.len_utf8();
            let del_end = pos + right_ch.len_utf8();
            self.replace_range_with_selection(
                del_start..del_end,
                "",
                Selection::collapsed(del_start),
            );
            true
        } else {
            false
        }
    }

    /// `ViewMode::LivePreview` 下在隐藏前缀末端按退格：剥离任务复选框、列表/引用逐级降层或清除块前缀。
    pub(crate) fn try_smart_backspace_prefix(&mut self) -> bool {
        if self.view_mode != ViewMode::LivePreview
            || self.is_loading_full
            || self.is_composing()
            || !self.selection.is_collapsed()
        {
            return false;
        }
        let head = self.selection.head;
        let line_idx = self.cursor_line();
        let line_range = self.buffer.line_byte_range(line_idx);
        let line_start = line_range.start;
        let Some(block) = block_for_line(self, line_idx).cloned() else {
            return false;
        };

        match block.kind {
            BlockKind::Heading { content_range, .. }
                if head == content_range.start && line_start < content_range.start =>
            {
                self.replace_range_with_selection(
                    line_start..content_range.start,
                    "",
                    Selection::collapsed(line_start),
                );
                true
            }
            BlockKind::Callout { .. } if line_idx > block.line_range.start => {
                let line_text = self.buffer.line_text(line_idx);
                if let Some((depth, prefix_len)) = parse_blockquote_prefix(&line_text) {
                    let content_start = line_start + prefix_len;
                    if head == content_start && line_start < content_start {
                        if depth > 1 {
                            let reduced = "> ".repeat(depth as usize - 1);
                            let next_caret = line_start + reduced.len();
                            self.replace_range_with_selection(
                                line_start..content_start,
                                &reduced,
                                Selection::collapsed(next_caret),
                            );
                        } else {
                            self.replace_range_with_selection(
                                line_start..content_start,
                                "",
                                Selection::collapsed(line_start),
                            );
                        }
                        return true;
                    }
                }
                false
            }
            BlockKind::Blockquote {
                depth,
                content_range,
                ..
            } if head == content_range.start && line_start < content_range.start => {
                if depth > 1 {
                    let reduced = "> ".repeat(depth as usize - 1);
                    let next_caret = line_start + reduced.len();
                    self.replace_range_with_selection(
                        line_start..content_range.start,
                        &reduced,
                        Selection::collapsed(next_caret),
                    );
                } else {
                    self.replace_range_with_selection(
                        line_start..content_range.start,
                        "",
                        Selection::collapsed(line_start),
                    );
                }
                true
            }
            BlockKind::ListItem {
                checkbox_range,
                marker_range,
                content_range,
                ..
            } if head == content_range.start && line_start < content_range.start => {
                // 1. 任务列表优先剥离 `[ ] ` / `[x] ` 退化为普通列表项
                if checkbox_range.is_some() {
                    let next_caret = marker_range.end;
                    self.replace_range_with_selection(
                        marker_range.end..content_range.start,
                        "",
                        Selection::collapsed(next_caret),
                    );
                    return true;
                }
                // 2. 缩进列表项减少一级缩进
                let line_text = self.buffer.line_text(line_idx);
                let leading_len = marker_range
                    .start
                    .saturating_sub(line_start)
                    .min(line_text.len());
                let leading_ws = &line_text[..leading_len];
                if let Some(remove_range) = find_one_indent_removal_range(leading_ws, line_start) {
                    let removed_len = remove_range.len();
                    let next_caret = content_range.start.saturating_sub(removed_len);
                    self.replace_range_with_selection(
                        remove_range,
                        "",
                        Selection::collapsed(next_caret),
                    );
                    return true;
                }
                // 3. 顶层普通列表项剥离标记退回普通段落
                self.replace_range_with_selection(
                    line_start..content_range.start,
                    "",
                    Selection::collapsed(line_start),
                );
                true
            }
            _ => false,
        }
    }

    /// `Shift+Enter` 结构化软换行：列表按正文列宽对齐续行，引用保持深度，代码块继承缩进，段落输出 `"  \n"`。
    pub fn smart_soft_break(&mut self) {
        if self.is_loading_full {
            return;
        }
        if self.is_composing() {
            self.commit_current_preedit();
        }
        let range = self.selection.range();
        let line_idx = self.buffer.byte_to_line(range.start);
        let line_range = self.buffer.line_byte_range(line_idx);
        let block = block_for_line(self, line_idx).cloned();

        let is_close_fence = block
            .as_ref()
            .is_some_and(|b| is_code_block_close_line(b, line_idx));
        let break_text = match block.map(|b| b.kind) {
            Some(BlockKind::ListItem { content_range, .. })
                if range.start >= content_range.start =>
            {
                let align_spaces = content_range
                    .start
                    .saturating_sub(line_range.start)
                    .min(SOFT_BREAK_MAX_LIST_ALIGN);
                format!("\n{}", " ".repeat(align_spaces))
            }
            Some(BlockKind::Callout { .. }) => {
                let line_text = self.buffer.line_text(line_idx);
                let depth = parse_blockquote_prefix(&line_text)
                    .map(|(d, _)| d)
                    .unwrap_or(1);
                format!("\n{}", "> ".repeat(depth as usize))
            }
            Some(BlockKind::Blockquote {
                depth,
                content_range,
                ..
            }) if range.start >= content_range.start => {
                format!("\n{}", "> ".repeat(depth as usize))
            }
            Some(BlockKind::CodeBlock { .. }) if !is_close_fence => {
                let line_text = self.buffer.line_text(line_idx);
                let col_bytes = range.start.saturating_sub(line_range.start);
                let ws = leading_ws_before_caret(&line_text, col_bytes);
                format!("\n{ws}")
            }
            _ => "  \n".to_string(),
        };

        self.replace_range(range, &break_text, CoalesceKind::None);
    }

    /// `Tab` 缩进：跨行选区对覆盖的非空行行首批量加 `"  "`；单行列表项行首加 `"  "`；其余插 `"  "`。
    pub fn indent_selection(&mut self) {
        if self.is_loading_full {
            return;
        }
        if self.is_composing() {
            self.commit_current_preedit();
        }

        let anchor = self.selection.anchor;
        let head = self.selection.head;
        let range = self.selection.range();
        let start_line = self.buffer.byte_to_line(range.start);
        let orig_end_line = self.buffer.byte_to_line(range.end);
        let is_multiline = !self.selection.is_collapsed() && orig_end_line > start_line;

        if !is_multiline {
            if matches!(
                self.active_block_index().and_then(|ix| self.blocks.get(ix)),
                Some(b) if matches!(b.kind, BlockKind::ListItem { .. })
            ) {
                let line_start = self.buffer.line_byte_range(start_line).start;
                self.replace_range_with_selection(
                    line_start..line_start,
                    "  ",
                    Selection::new(anchor + 2, head + 2),
                );
            } else {
                self.insert_text("  ");
            }
            return;
        }

        let mut end_line = orig_end_line;
        if range.end > range.start
            && end_line > start_line
            && range.end == self.buffer.line_to_byte(end_line)
        {
            end_line -= 1;
        }

        let span_start = self.buffer.line_byte_range(start_line).start;
        let span_end = self.buffer.line_byte_range(end_line).end;
        let anchor_line = self.buffer.byte_to_line(anchor);
        let head_line = self.buffer.byte_to_line(head);

        let mut replacement =
            String::with_capacity((span_end - span_start) + (end_line - start_line + 1) * 2);
        let mut cumulative_added = 0usize;
        let mut next_anchor = anchor;
        let mut next_head = head;

        for line_idx in start_line..=end_line {
            if line_idx > start_line {
                replacement.push('\n');
            }
            let (line_range, line_text) = self.buffer.line_info(line_idx);
            let added = if line_text.trim().is_empty() {
                0
            } else {
                replacement.push_str("  ");
                2
            };
            replacement.push_str(&line_text);

            if anchor_line == line_idx {
                let delta = cumulative_added + if anchor > line_range.start { added } else { 0 };
                next_anchor = anchor + delta;
            }
            if head_line == line_idx {
                let delta = cumulative_added + if head > line_range.start { added } else { 0 };
                next_head = head + delta;
            }
            cumulative_added += added;
        }

        if cumulative_added == 0 {
            return;
        }
        if anchor_line > end_line {
            next_anchor = anchor + cumulative_added;
        }
        if head_line > end_line {
            next_head = head + cumulative_added;
        }

        self.replace_range_with_selection(
            span_start..span_end,
            &replacement,
            Selection::new(next_anchor, next_head),
        );
    }

    /// `Shift+Tab` 反缩进：移除单行或跨行选区覆盖行行首的 `"\t"` 或最多 2 个 `" "`，并将选区钳位至新行首之后。
    pub fn outdent_selection(&mut self) {
        if self.is_loading_full {
            return;
        }
        if self.is_composing() {
            self.commit_current_preedit();
        }

        let anchor = self.selection.anchor;
        let head = self.selection.head;
        let range = self.selection.range();
        let start_line = self.buffer.byte_to_line(range.start);
        let orig_end_line = self.buffer.byte_to_line(range.end);
        let is_multiline = !self.selection.is_collapsed() && orig_end_line > start_line;

        if !is_multiline {
            let (line_range, line_text) = self.buffer.line_info(start_line);
            let remove_len = outdent_remove_len(&line_text);
            if remove_len == 0 {
                return;
            }
            let new_anchor = anchor.saturating_sub(remove_len).max(line_range.start);
            let new_head = head.saturating_sub(remove_len).max(line_range.start);
            self.replace_range_with_selection(
                line_range.start..(line_range.start + remove_len),
                "",
                Selection::new(new_anchor, new_head),
            );
            return;
        }

        let mut end_line = orig_end_line;
        if range.end > range.start
            && end_line > start_line
            && range.end == self.buffer.line_to_byte(end_line)
        {
            end_line -= 1;
        }

        let span_start = self.buffer.line_byte_range(start_line).start;
        let span_end = self.buffer.line_byte_range(end_line).end;
        let anchor_line = self.buffer.byte_to_line(anchor);
        let head_line = self.buffer.byte_to_line(head);

        let mut replacement = String::with_capacity(span_end - span_start);
        let mut cumulative_removed = 0usize;
        let mut next_anchor = anchor;
        let mut next_head = head;

        for line_idx in start_line..=end_line {
            if line_idx > start_line {
                replacement.push('\n');
            }
            let (line_range, line_text) = self.buffer.line_info(line_idx);
            let remove_len = outdent_remove_len(&line_text);
            replacement.push_str(&line_text[remove_len..]);

            let new_line_start = line_range.start.saturating_sub(cumulative_removed);
            if anchor_line == line_idx {
                next_anchor = anchor
                    .saturating_sub(cumulative_removed)
                    .saturating_sub(remove_len)
                    .max(new_line_start);
            }
            if head_line == line_idx {
                next_head = head
                    .saturating_sub(cumulative_removed)
                    .saturating_sub(remove_len)
                    .max(new_line_start);
            }
            cumulative_removed += remove_len;
        }

        if cumulative_removed == 0 {
            return;
        }
        if anchor_line > end_line {
            next_anchor = anchor - cumulative_removed;
        }
        if head_line > end_line {
            next_head = head - cumulative_removed;
        }

        self.replace_range_with_selection(
            span_start..span_end,
            &replacement,
            Selection::new(next_anchor, next_head),
        );
    }

    /// `Home` 键智能跳转偏移：返回当前行可见正文起始位置（`LivePreview` 下避让隐藏前缀）。
    pub fn smart_home_offset(&self) -> usize {
        visible_line_content_start(self, self.cursor_line())
    }

    /// `LivePreview` 下若字节偏移落入所在行隐藏前缀区间内，则向上钳位到该行的可见正文起点。
    fn clamp_out_of_hidden_prefix(&self, offset: usize) -> usize {
        if self.view_mode != ViewMode::LivePreview {
            return offset;
        }
        let line_idx = self.buffer.byte_to_line(offset);
        offset.max(visible_line_content_start(self, line_idx))
    }

    /// `Left` 键智能移动目标偏移：`LivePreview` 下自动跨越隐藏块前缀。
    pub fn smart_move_left_offset(&self, extend: bool) -> usize {
        if !extend && !self.selection.is_collapsed() {
            return self.clamp_out_of_hidden_prefix(self.selection.range().start);
        }
        let head = self.selection.head;
        let cur_line = self.cursor_line();
        let line_start = self.buffer.line_byte_range(cur_line).start;
        let content_start = visible_line_content_start(self, cur_line);

        if self.view_mode == ViewMode::LivePreview && head <= content_start {
            return if cur_line > 0 {
                self.buffer.line_byte_range(cur_line - 1).end
            } else {
                content_start
            };
        }

        let prev = self.buffer.prev_grapheme(head);
        if self.view_mode == ViewMode::LivePreview && prev >= line_start && prev < content_start {
            return if head > content_start {
                content_start
            } else if cur_line > 0 {
                self.buffer.line_byte_range(cur_line - 1).end
            } else {
                content_start
            };
        }
        prev
    }

    /// `Right` 键智能移动目标偏移：`LivePreview` 下从行尾或前缀内部向右移动直接跳过隐藏前缀。
    pub fn smart_move_right_offset(&self, extend: bool) -> usize {
        if !extend && !self.selection.is_collapsed() {
            return self.clamp_out_of_hidden_prefix(self.selection.range().end);
        }
        let head = self.selection.head;
        let cur_line = self.cursor_line();
        let cur_content_start = visible_line_content_start(self, cur_line);
        if self.view_mode == ViewMode::LivePreview && head < cur_content_start {
            return cur_content_start;
        }

        let next = self.buffer.next_grapheme(head);
        if self.view_mode == ViewMode::LivePreview {
            let next_line = self.buffer.byte_to_line(next);
            let next_line_start = self.buffer.line_byte_range(next_line).start;
            let next_content_start = visible_line_content_start(self, next_line);
            if next >= next_line_start && next < next_content_start {
                return next_content_start;
            }
        }
        next
    }

    /// `Option+Left` / `Ctrl+Left` 智能按词左移目标偏移：
    /// `LivePreview` 下避让隐藏块前缀，已在可见正文起点时跨越前缀进入上一行行尾（首行则停在可见起点）；
    /// `Source` 模式下保持原生 `prev_word` 行为。
    pub fn smart_move_word_left_offset(&self, extend: bool) -> usize {
        let _ = extend;
        let head = self.selection.head;
        if self.view_mode != ViewMode::LivePreview {
            return self.buffer.prev_word(head);
        }
        let cur_line = self.cursor_line();
        let content_start = visible_line_content_start(self, cur_line);

        if head <= content_start {
            return if cur_line > 0 {
                self.clamp_out_of_hidden_prefix(self.buffer.line_byte_range(cur_line - 1).end)
            } else {
                content_start
            };
        }

        let prev = self.buffer.prev_word(head);
        let prev_line = self.buffer.byte_to_line(prev);
        let prev_line_start = self.buffer.line_byte_range(prev_line).start;
        let prev_content_start = visible_line_content_start(self, prev_line);
        if prev >= prev_line_start && prev < prev_content_start {
            if prev_line == cur_line && head > content_start {
                return content_start;
            }
            return if prev_line > 0 {
                self.clamp_out_of_hidden_prefix(self.buffer.line_byte_range(prev_line - 1).end)
            } else {
                prev_content_start
            };
        }
        prev
    }

    /// `Option+Right` / `Ctrl+Right` 智能按词右移目标偏移：
    /// `LivePreview` 下若当前位于隐藏前缀内则先归位到可见起点，跨越换行或落入隐藏前缀时自动跳至目标行可见起点；
    /// `Source` 模式下保持原生 `next_word` 行为。
    pub fn smart_move_word_right_offset(&self, extend: bool) -> usize {
        let _ = extend;
        let head = self.selection.head;
        if self.view_mode != ViewMode::LivePreview {
            return self.buffer.next_word(head);
        }
        let cur_line = self.cursor_line();
        let cur_content_start = visible_line_content_start(self, cur_line);
        if head < cur_content_start {
            return cur_content_start;
        }

        let next = self.buffer.next_word(head);
        let next_line = self.buffer.byte_to_line(next);
        let next_line_start = self.buffer.line_byte_range(next_line).start;
        let next_content_start = visible_line_content_start(self, next_line);
        if next >= next_line_start && next < next_content_start {
            return next_content_start;
        }
        next
    }

    /// `Cmd+Backspace` 智能删至行首：`LivePreview` 下先删正文至可见起点，已在起点时调用退格降级/剥离前缀。
    pub fn smart_delete_to_line_start(&mut self) {
        if self.is_loading_full {
            return;
        }
        self.commit_current_preedit();
        let range = self.selection.range();
        if !range.is_empty() {
            self.replace_range(range, "", CoalesceKind::None);
            return;
        }
        let head = self.selection.head;
        let cur_line = self.cursor_line();
        let line_start = self.buffer.line_byte_range(cur_line).start;
        let content_start = visible_line_content_start(self, cur_line);

        if self.view_mode == ViewMode::LivePreview {
            if head > content_start {
                self.replace_range(content_start..head, "", CoalesceKind::None);
            } else if head == content_start && content_start > line_start {
                self.backspace();
            } else if head > line_start {
                self.replace_range(line_start..head, "", CoalesceKind::None);
            }
        } else if head > line_start {
            self.replace_range(line_start..head, "", CoalesceKind::None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_pair_supports_all_delimiters_utf8_boundaries_and_single_undo() {
        // 括号、引号、Markdown 行内标记全配对 + 中文右侧合法标点触发 + 单步 Undo
        for (open, close) in [
            ('(', ')'),
            ('[', ']'),
            ('{', '}'),
            ('"', '"'),
            ('`', '`'),
            ('*', '*'),
            ('_', '_'),
            ('~', '~'),
            ('$', '$'),
        ] {
            let mut doc = Document::new(1, "你好，世界", None);
            doc.set_cursor("你好".len(), false); // 右侧是中文逗号 '，'
            assert!(doc.try_smart_type_char(open), "字符 {open} 应触发自动配对");
            let expected = format!("你好{open}{close}，世界");
            assert_eq!(doc.buffer.text(), expected);
            assert_eq!(doc.cursor_byte(), "你好".len() + open.len_utf8());
            assert!(doc.undo());
            assert_eq!(doc.buffer.text(), "你好，世界");
            assert_eq!(doc.cursor_byte(), "你好".len());
        }

        // 双标记升级边界：中文左引号/括号/大于号内支持升级，正文右侧不升级，且单步 Undo 可还原
        let mut doc = Document::new(2, "“**”", None);
        let mid = "“*".len();
        doc.set_cursor(mid, false);
        assert!(doc.try_smart_type_char('*'));
        assert_eq!(doc.buffer.text(), "“****”");
        assert_eq!(doc.cursor_byte(), "“**".len());
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), "“**”");

        let mut tilde = Document::new(3, "(~~)", None);
        tilde.set_cursor(2, false);
        assert!(tilde.try_smart_type_char('~'));
        assert_eq!(tilde.buffer.text(), "(~~~~)");
        assert_eq!(tilde.cursor_byte(), 3);

        let mut dollar = Document::new(4, "> $$", None);
        dollar.set_cursor(3, false);
        assert!(dollar.try_smart_type_char('$'));
        assert_eq!(dollar.buffer.text(), "> $$$$");
        assert_eq!(dollar.cursor_byte(), 4);

        // **中文*|* 必须跳过而不是误升
        let mut cjk_close = Document::new(5, "**中文**", None);
        let pos = "**中文*".len();
        cjk_close.set_cursor(pos, false);
        assert!(cjk_close.try_smart_type_char('*'));
        assert_eq!(cjk_close.buffer.text(), "**中文**");
        assert_eq!(cjk_close.cursor_byte(), cjk_close.buffer.len_bytes());
    }

    #[test]
    fn auto_pair_guards_escapes_alnum_right_context_selection_and_ime() {
        // 奇数转义保护，偶数转义不拦截
        let mut doc = Document::new(1, "\\\\", None);
        doc.set_cursor(2, false);
        assert!(doc.try_smart_type_char('('));
        assert_eq!(doc.buffer.text(), "\\\\()");

        let mut doc_odd = Document::new(2, "\\\\\\", None);
        doc_odd.set_cursor(3, false);
        assert!(!doc_odd.try_smart_type_char('('));

        // 左侧数字/字母时对称符不配对，但开括号可配对
        let mut alnum = Document::new(3, "2", None);
        alnum.set_cursor(1, false);
        assert!(!alnum.try_smart_type_char('*'));
        assert!(!alnum.try_smart_type_char('$'));
        assert!(alnum.try_smart_type_char('('));
        assert_eq!(alnum.buffer.text(), "2()");

        // 右侧紧邻普通字母时不触发自动配对
        let mut mid = Document::new(4, "abc", None);
        mid.set_cursor(1, false);
        assert!(!mid.try_smart_type_char('('));

        // 非空选区按右括号不包裹，按左括号包裹中文并支持单步撤销
        let mut sel = Document::new(5, "前置中文后置", None);
        let start = "前置".len();
        let end = "前置中文".len();
        sel.selection = Selection::new(start, end);
        assert!(!sel.try_smart_type_char(')'));
        assert!(sel.try_smart_type_char('['));
        assert_eq!(sel.buffer.text(), "前置[中文]后置");
        assert_eq!(sel.selection.range(), (start + 1)..(end + 1));
        assert!(sel.undo());
        assert_eq!(sel.buffer.text(), "前置中文后置");
        assert_eq!(sel.selection.range(), start..end);

        // 连续输入 3 个反引号开启围栏时不产生第 4 个反引号
        let mut fence_typing = Document::new(6, "", None);
        assert!(fence_typing.try_smart_type_char('`'));
        assert!(fence_typing.try_smart_type_char('`'));
        assert_eq!(fence_typing.buffer.text(), "``");
        assert_eq!(fence_typing.cursor_byte(), 2);
        assert!(!fence_typing.try_smart_type_char('`'));
        fence_typing.insert_text("`rust");
        fence_typing.smart_enter();
        assert_eq!(fence_typing.buffer.text(), "```rust\n\n```");

        // IME 组合态严格不触发自动配对与成对退格
        let mut ime = Document::new(7, "()", None);
        ime.set_cursor(1, false);
        ime.update_composition(None, "a");
        assert!(!ime.try_smart_type_char('('));
        assert!(!ime.try_smart_backspace_pair());
    }

    #[test]
    fn backspace_pairs_respect_code_block_and_step_out_variants() {
        // 代码块内允许删除 `(|)` 但不把 `*|*` 当作配对删除
        let mut code = Document::new(1, "```rs\n*\n```", None);
        code.set_cursor(7, false);
        code.insert_text("*");
        assert_eq!(code.buffer.text(), "```rs\n**\n```");
        code.set_cursor(7, false);
        code.backspace();
        assert_eq!(code.buffer.text(), "```rs\n*\n```");

        // Tab 缩进与大写 [X] 任务列表退格降级
        let mut task = Document::new(2, "\t1. [X] 检查中文", None);
        let content_pos = "\t1. [X] ".len();
        task.set_cursor(content_pos, false);
        task.backspace();
        assert_eq!(task.buffer.text(), "\t1. 检查中文");
        task.backspace();
        assert_eq!(task.buffer.text(), "1. 检查中文");
        task.backspace();
        assert_eq!(task.buffer.text(), "检查中文");

        // LivePreview 标题在 content_range.start 退格剥离前缀
        let mut h = Document::new(3, "### 标题", None);
        h.set_cursor(4, false);
        h.backspace();
        assert_eq!(h.buffer.text(), "标题");

        // Source 模式下不会一次剥离整个前缀
        let mut src = Document::new(4, "## 标题", None);
        src.view_mode = ViewMode::Source;
        src.set_cursor(3, false);
        src.backspace();
        assert_eq!(src.buffer.text(), "##标题");
    }

    #[test]
    fn smart_enter_handles_tilde_indented_fences_and_nested_lists() {
        // 波浪线带缩进围栏闭合（右侧仅剩空白时同样触发并清理尾随空白）
        let mut tilde = Document::new(1, "  ~~~python  ", None);
        tilde.set_cursor(11, false);
        tilde.smart_enter();
        assert_eq!(tilde.buffer.text(), "  ~~~python\n  \n  ~~~");
        assert_eq!(tilde.cursor_byte(), "  ~~~python\n  ".len());
        assert!(tilde.undo());
        assert_eq!(tilde.buffer.text(), "  ~~~python  ");

        // 下方已有另一个独立带语言代码块时仍能正确闭合当前新开围栏
        let mut above_other = Document::new(2, "```rust\n\n```py\nx = 1\n```", None);
        above_other.set_cursor(7, false);
        above_other.smart_enter();
        assert_eq!(
            above_other.buffer.text(),
            "```rust\n\n```\n\n```py\nx = 1\n```"
        );

        // 代码块闭合围栏行按回车开启普通新行，不把闭合围栏当作新开围栏
        let mut close_line = Document::new(3, "```rust\nlet a = 1;\n```", None);
        close_line.set_cursor(close_line.buffer.len_bytes(), false);
        close_line.smart_enter();
        assert_eq!(close_line.buffer.text(), "```rust\nlet a = 1;\n```\n");

        // 嵌套奇空格列表保留原始缩进且空项逐级退出
        let mut list = Document::new(4, "   * 中文", None);
        list.set_cursor(list.buffer.len_bytes(), false);
        list.smart_enter();
        assert_eq!(list.buffer.text(), "   * 中文\n   * ");
        list.smart_enter();
        assert_eq!(list.buffer.text(), "   * 中文\n * ");
        list.smart_enter();
        assert_eq!(list.buffer.text(), "   * 中文\n");

        // 有序 `)` 分隔符递增
        let mut ord = Document::new(5, "  1) 第一项", None);
        ord.set_cursor(ord.buffer.len_bytes(), false);
        ord.smart_enter();
        assert_eq!(ord.buffer.text(), "  1) 第一项\n  2) ");
    }

    #[test]
    fn indent_outdent_and_navigation_preserve_utf8_trailing_empty_line_and_undo() {
        // 尾行空选区（end 恰好落在下一行行首）不计入缩进
        let mut doc = Document::new(1, "第一行\n第二行\n第三行", None);
        let line1_start = doc.buffer.line_to_byte(1);
        doc.selection = Selection::new(0, line1_start); // 仅选中 "第一行\n"
        doc.indent_selection();
        assert_eq!(doc.buffer.text(), "  第一行\n第二行\n第三行");
        assert_eq!(doc.selection.range(), 0..(line1_start + 2));
        doc.outdent_selection();
        assert_eq!(doc.buffer.text(), "第一行\n第二行\n第三行");

        // 逆向多行选区缩进/反缩进 + 单步撤销
        let mut rev = Document::new(2, "甲\n乙", None);
        let end = rev.buffer.len_bytes();
        rev.selection = Selection::new(end, 0);
        rev.indent_selection();
        assert_eq!(rev.buffer.text(), "  甲\n  乙");
        assert!(rev.undo());
        assert_eq!(rev.buffer.text(), "甲\n乙");
        assert_eq!(rev.selection, Selection::new(end, 0));

        // 单行列表 Tab / Shift+Tab
        let mut li = Document::new(3, "- 列表", None);
        li.set_cursor(2, false);
        li.indent_selection();
        assert_eq!(li.buffer.text(), "  - 列表");
        assert_eq!(li.cursor_byte(), 4);
        li.outdent_selection();
        assert_eq!(li.buffer.text(), "- 列表");
        assert_eq!(li.cursor_byte(), 2);

        // Shift+Enter 在列表、引用、代码块与普通段落下的表现
        let mut q = Document::new(4, "> > 引用", None);
        q.set_cursor(q.buffer.len_bytes(), false);
        q.smart_soft_break();
        assert_eq!(q.buffer.text(), "> > 引用\n> > ");

        let mut code = Document::new(5, "```ts\n    const a = 1;\n```", None);
        let pos = code.buffer.text().find("const").unwrap() + 5;
        code.set_cursor(pos, false);
        code.smart_soft_break();
        assert_eq!(code.buffer.text(), "```ts\n    const\n     a = 1;\n```");

        // 隐藏前缀避让：第 0 行防出界、扩展选区跨行避让、Source 模式不跳过、smart_delete_to_line_start
        let mut nav = Document::new(6, "## 标题\n- [ ] 待办", None);
        assert_eq!(visible_line_content_start(&nav, 0), 3);
        assert_eq!(visible_line_content_start(&nav, 1), 16); // "## 标题\n- [ ] ".len()
        nav.set_cursor(3, false);
        assert_eq!(nav.smart_move_left_offset(false), 3);
        nav.set_cursor(1, false); // 假设落入隐藏前缀内部
        assert_eq!(nav.smart_move_right_offset(false), 3);
        // 扩展选区从第 1 行正文起点向左应跳到第 0 行行尾
        nav.set_cursor(16, false);
        assert_eq!(nav.smart_move_left_offset(true), 9);

        // smart_delete_to_line_start 逐级清空正文与前缀
        nav.set_cursor(nav.buffer.len_bytes(), false);
        nav.smart_delete_to_line_start();
        assert_eq!(nav.buffer.text(), "## 标题\n- [ ] ");
        assert_eq!(nav.cursor_byte(), 16);
        nav.smart_delete_to_line_start();
        assert_eq!(nav.buffer.text(), "## 标题\n- ");
        nav.smart_delete_to_line_start();
        assert_eq!(nav.buffer.text(), "## 标题\n");

        // Source 模式下可见起始就是行首
        nav.view_mode = ViewMode::Source;
        assert_eq!(visible_line_content_start(&nav, 0), 0);
    }

    #[test]
    fn strip_markdown_to_plain_text_preserves_code_blocks_and_strips_syntax() {
        let md = "\
# **主标题**
> > - [X] 引用内的 *任务* 与 `行内代码`
1. 第一项 ~~删除~~ ==高亮==

```rust
# 这不是标题
let mul = a * b;
let s = `keep_backticks`;
```
~~~bash
> 不是引用
~~~";
        let plain = strip_markdown_to_plain_text(md);
        assert_eq!(
            plain,
            "主标题\n引用内的 任务 与 行内代码\n第一项 删除 高亮\n\n# 这不是标题\nlet mul = a * b;\nlet s = `keep_backticks`;\n> 不是引用"
        );
        assert_eq!(
            strip_markdown_to_plain_text("## 标题 ##\n## C#"),
            "标题\nC#"
        );

        // GFM 表格转为 TSV，自动跳过分隔行并清理行内样式与 `<br>`
        let table_md = "| **指标** | 数值 |\n|:---|---:|\n| 平均质量 | `70.8%`<br>+30pp |";
        assert_eq!(
            strip_markdown_to_plain_text(table_md),
            "指标\t数值\n平均质量\t70.8% +30pp"
        );

        // HTML 块剥离包装标签与注释、解码实体，同时保留非 HTML 泛型 `Vec<String>`
        let html_md = "<div align=\"center\">\n  <!-- note -->\n  <h1>ZeroView</h1>\n  <p>Fast &amp; <b>中文</b><br/>Vec<String></p>\n</div>";
        assert_eq!(
            strip_markdown_to_plain_text(html_md),
            "ZeroView\nFast & 中文\nVec<String>"
        );
    }

    #[test]
    fn smart_edit_covers_additional_edge_cases_and_clamp_bounds() {
        // 1. 代码块内行首缩进中间回车，缩进截断到光标列以内
        let mut code = Document::new(1, "```rs\n    let x = 1;\n```", None);
        code.set_cursor(8, false); // "```rs\n  " 后，仅有 2 个空格在光标前
        code.smart_enter();
        assert_eq!(code.buffer.text(), "```rs\n  \n    let x = 1;\n```");

        // 2. 已有闭合 $$ 数学块不重复插入闭合围栏
        let mut math = Document::new(2, "$$\na+b\n$$", None);
        math.set_cursor(2, false);
        math.smart_enter();
        assert_eq!(math.buffer.text(), "$$\n\na+b\n$$");

        // 3. Shift+Enter 列表对齐空格受上限 16 钳位，且非空选区单步替换并撤销
        let mut deep_list = Document::new(3, "              - [ ] deep", None);
        deep_list.set_cursor(deep_list.buffer.len_bytes(), false);
        deep_list.smart_soft_break();
        let expected_align = " ".repeat(16);
        assert_eq!(
            deep_list.buffer.text(),
            format!("              - [ ] deep\n{expected_align}")
        );

        let mut sel_break = Document::new(4, "hello world", None);
        sel_break.selection = Selection::new(5, 11);
        sel_break.smart_soft_break();
        assert_eq!(sel_break.buffer.text(), "hello  \n");
        assert!(sel_break.undo());
        assert_eq!(sel_break.buffer.text(), "hello world");

        // 4. 非空选区未按 extend 时 Left/Right 分别落回选区起点/终点
        let mut sel_nav = Document::new(5, "## 标题", None);
        sel_nav.selection = Selection::new(3, 9);
        assert_eq!(sel_nav.smart_move_left_offset(false), 3);
        assert_eq!(sel_nav.smart_move_right_offset(false), 9);

        // 5. 列表内选区中单行 Tab 保持选区并整体右移
        let mut li_sel = Document::new(6, "- hello", None);
        li_sel.selection = Selection::new(2, 7);
        li_sel.indent_selection();
        assert_eq!(li_sel.buffer.text(), "  - hello");
        assert_eq!(li_sel.selection, Selection::new(4, 9));

        // 6. 混合空白前导缩进 `" \t- item"` 退格也能移除一级 Tab 缩进
        let mut tab_mix = Document::new(7, " \t- item", None);
        tab_mix.set_cursor(4, false);
        tab_mix.backspace();
        assert_eq!(tab_mix.buffer.text(), " - item");
        assert_eq!(tab_mix.cursor_byte(), 3);
    }

    #[test]
    fn fence_auto_close_handles_bare_blocks_and_isolated_closing_fence_correctly() {
        // 1. 下方已有成对的无语言独立代码块时，上方新开围栏仍应正确自动闭合
        let mut with_bare_block = Document::new(1, "```rust\n\n```\nplain code\n```", None);
        with_bare_block.set_cursor(7, false);
        with_bare_block.smart_enter();
        assert_eq!(
            with_bare_block.buffer.text(),
            "```rust\n\n```\n\n```\nplain code\n```"
        );

        // 2. 下方确有单个孤立闭合围栏时，不重复插入闭合行
        let mut with_isolated = Document::new(2, "```rust\nlet a = 1;\n```", None);
        with_isolated.set_cursor(7, false);
        with_isolated.smart_enter();
        assert_eq!(with_isolated.buffer.text(), "```rust\n\nlet a = 1;\n```");

        // 3. 上方已有孤立闭合围栏且下方另有完整带语言代码块时，不重复插入闭合行
        let mut isolated_plus_block =
            Document::new(3, "```rust\nlet a = 1;\n```\n\n```py\nx = 1\n```", None);
        isolated_plus_block.set_cursor(7, false);
        isolated_plus_block.smart_enter();
        assert_eq!(
            isolated_plus_block.buffer.text(),
            "```rust\n\nlet a = 1;\n```\n\n```py\nx = 1\n```"
        );

        // 4. 下方已有带缩进无语言波浪线完整代码块时，仍应正确自动闭合
        let mut tilde_bare = Document::new(4, "~~~bash\n\n~~~\necho hi\n~~~", None);
        tilde_bare.set_cursor(7, false);
        tilde_bare.smart_enter();
        assert_eq!(
            tilde_bare.buffer.text(),
            "~~~bash\n\n~~~\n\n~~~\necho hi\n~~~"
        );

        // 5. 代码块闭合围栏行按 Shift+Enter 排除代码缩进，按普通硬换行处理
        let mut close_soft = Document::new(5, "  ```rust\n    code\n  ```", None);
        close_soft.set_cursor(close_soft.buffer.len_bytes(), false);
        close_soft.smart_soft_break();
        assert_eq!(close_soft.buffer.text(), "  ```rust\n    code\n  ```  \n");
    }

    #[test]
    fn escaped_closing_delimiter_inserts_literal_instead_of_skipping() {
        // 1. `"\|"` 按 `"`（奇数个反斜杠）应返回 false，不跳过闭合引号
        let mut quote = Document::new(1, "\"\\\"", None);
        quote.set_cursor(2, false);
        assert!(!quote.try_smart_type_char('"'));
        quote.insert_text("\"");
        assert_eq!(quote.buffer.text(), "\"\\\"\"");

        // 2. `(\|)` 按 `)` 应返回 false
        let mut paren = Document::new(2, "(\\)", None);
        paren.set_cursor(2, false);
        assert!(!paren.try_smart_type_char(')'));
        paren.insert_text(")");
        assert_eq!(paren.buffer.text(), "(\\))");

        // 3. `*\|*` 按 `*` 应返回 false，既不升级也不跳过
        let mut star = Document::new(3, "*\\*", None);
        star.set_cursor(2, false);
        assert!(!star.try_smart_type_char('*'));
        star.insert_text("*");
        assert_eq!(star.buffer.text(), "*\\**");

        // 4. `"\\|"`（偶数个反斜杠）应正常跳过右引号
        let mut even_quote = Document::new(4, "\"\\\\\"", None);
        even_quote.set_cursor(3, false);
        assert!(even_quote.try_smart_type_char('"'));
        assert_eq!(even_quote.buffer.text(), "\"\\\\\"");
        assert_eq!(even_quote.cursor_byte(), 4);
    }

    #[test]
    fn non_empty_selection_move_clamps_out_of_hidden_prefix() {
        // 全选后按 Left 在 LivePreview 下应停在标题可见起点，不能隐身到 `## ` 内部
        let mut doc = Document::new(1, "## 标题\n正文", None);
        doc.select_all();
        assert_eq!(doc.smart_move_left_offset(false), 3);

        // 选区结束落在下一行隐藏前缀内时，按 Right 应跳过隐藏前缀落到正文起点
        let mut doc2 = Document::new(2, "top\n## 标题", None);
        doc2.selection = Selection::new(0, 5); // 覆盖 "top\n#"
        assert_eq!(doc2.smart_move_right_offset(false), 7);

        // Source 模式下不跳过隐藏前缀
        doc.view_mode = ViewMode::Source;
        doc.select_all();
        assert_eq!(doc.smart_move_left_offset(false), 0);
    }

    #[test]
    fn smart_word_navigation_skips_hidden_prefixes_and_preserves_source_mode() {
        // 1. `top\n## 标题`：正反向按词移动与 extend = true/false 均不得落入 `## ` 内部
        let mut doc = Document::new(1, "top\n## 标题", None);
        let top_end = "top".len(); // 3
        let heading_content = "top\n## ".len(); // 7
        let after_first_char = "top\n## 标".len(); // 10
        let doc_end = doc.buffer.len_bytes(); // 13

        // 正向从第 0 行行尾跨越换行直接落至第 1 行可见起点，不进入 `## `
        doc.set_cursor(top_end, false);
        assert_eq!(doc.smart_move_word_right_offset(false), heading_content);
        assert_eq!(doc.smart_move_word_right_offset(true), heading_content);
        // 若光标意外处于隐藏前缀内，向右按词先归位到可见起点
        doc.set_cursor(top_end + 2, false);
        assert_eq!(doc.smart_move_word_right_offset(false), heading_content);
        assert_eq!(doc.smart_move_word_right_offset(true), heading_content);

        // 反向从行尾逐词回退，至可见起点后再左移直接跨过隐藏前缀进入上一行行尾
        doc.set_cursor(doc_end, false);
        assert_eq!(doc.smart_move_word_left_offset(false), after_first_char);
        doc.set_cursor(after_first_char, false);
        assert_eq!(doc.smart_move_word_left_offset(false), heading_content);
        doc.set_cursor(heading_content, false);
        assert_eq!(doc.smart_move_word_left_offset(false), top_end);
        assert_eq!(doc.smart_move_word_left_offset(true), top_end);

        // 2. 正文前存在额外空格时（如 `top\n-   item`），从空格处向左按词应先停在可见起点而非回退到 `-`
        let mut padded = Document::new(2, "top\n-   item", None);
        let list_content = "top\n- ".len();
        padded.set_cursor("top\n-   ".len(), false);
        assert_eq!(padded.smart_move_word_left_offset(false), list_content);
        assert_eq!(padded.smart_move_word_left_offset(true), list_content);
        padded.set_cursor(list_content, false);
        assert_eq!(padded.smart_move_word_left_offset(false), "top".len());

        // 3. 首行空标题 `## ` 与 `## 空标题`：绝不向左越入 `## ` 内部
        let mut empty_heading = Document::new(3, "## ", None);
        empty_heading.set_cursor(3, false);
        assert_eq!(empty_heading.smart_move_word_left_offset(false), 3);
        assert_eq!(empty_heading.smart_move_word_left_offset(true), 3);
        assert_eq!(empty_heading.smart_move_word_right_offset(false), 3);
        empty_heading.set_cursor(1, false);
        assert_eq!(empty_heading.smart_move_word_left_offset(false), 3);
        assert_eq!(empty_heading.smart_move_word_right_offset(false), 3);

        let mut heading_only = Document::new(4, "## 空标题", None);
        let h_start = "## ".len();
        heading_only.set_cursor(h_start, false);
        assert_eq!(heading_only.smart_move_word_left_offset(false), h_start);
        assert_eq!(heading_only.smart_move_word_left_offset(true), h_start);

        // 4. `top\n## ` 非首行空标题：正反向跨越隐藏前缀对称落点
        let mut empty_second = Document::new(5, "top\n## ", None);
        empty_second.set_cursor(3, false);
        assert_eq!(empty_second.smart_move_word_right_offset(false), 7);
        empty_second.set_cursor(7, false);
        assert_eq!(empty_second.smart_move_word_left_offset(false), 3);

        // 5. `ViewMode::Source` 完整保留原生 `prev_word` / `next_word` 行为
        doc.view_mode = ViewMode::Source;
        doc.set_cursor(heading_content, false);
        assert_eq!(
            doc.smart_move_word_left_offset(false),
            doc.buffer.prev_word(heading_content)
        );
        assert_eq!(
            doc.smart_move_word_left_offset(true),
            doc.buffer.prev_word(heading_content)
        );
        doc.set_cursor(top_end, false);
        assert_eq!(
            doc.smart_move_word_right_offset(false),
            doc.buffer.next_word(top_end)
        );
        assert_eq!(
            doc.smart_move_word_right_offset(true),
            doc.buffer.next_word(top_end)
        );
    }

    #[test]
    fn image_zoom_rewrite_roundtrips_markdown_and_preserves_extra_attrs() {
        // 1. 纯 Markdown 图片 -> 50% 缩放 -> 75% 缩放 -> 100% 干净还原回 Markdown
        let md = "![示例图](assets/pic.png)";
        assert_eq!(extract_image_zoom_percent(md), None);

        let z50 = rewrite_image_zoom_markdown(md, Some(50)).expect("50% zoom");
        assert_eq!(
            z50,
            "<img src=\"assets/pic.png\" alt=\"示例图\" style=\"zoom:50%;\" />"
        );
        assert_eq!(extract_image_zoom_percent(&z50), Some(50));

        let z75 = rewrite_image_zoom_markdown(&z50, Some(75)).expect("75% zoom");
        assert_eq!(
            z75,
            "<img src=\"assets/pic.png\" alt=\"示例图\" style=\"zoom:75%;\" />"
        );
        assert_eq!(extract_image_zoom_percent(&z75), Some(75));

        let back = rewrite_image_zoom_markdown(&z75, Some(100)).expect("revert to 100%");
        assert_eq!(back, md);
        // 已是 100% 纯 Markdown 时不再产生多余变更
        assert_eq!(rewrite_image_zoom_markdown(md, Some(100)), None);

        // 2. 含额外 HTML 属性与 CSS 声明时，还原 100% 应仅去掉 zoom 而保留其他属性
        let styled = "<img src=\"a.png\" alt=\"logo\" width=\"320\" style=\"border-radius: 6px; zoom: 25%;\" />";
        assert_eq!(extract_image_zoom_percent(styled), Some(25));
        let reset = rewrite_image_zoom_markdown(styled, Some(100)).expect("keep extra attrs");
        assert_eq!(
            reset,
            "<img src=\"a.png\" alt=\"logo\" width=\"320\" style=\"border-radius: 6px;\" />"
        );
        assert_eq!(extract_image_zoom_percent(&reset), None);

        // 3. 含空格的路径使用尖括号包裹，防止破坏 Markdown 图片链接语法
        let spaced = "![chart](<my dir/pic 1.png>)";
        let spaced_50 = rewrite_image_zoom_markdown(spaced, Some(50)).expect("spaced 50%");
        assert_eq!(
            spaced_50,
            "<img src=\"my dir/pic 1.png\" alt=\"chart\" style=\"zoom:50%;\" />"
        );
        assert_eq!(
            rewrite_image_zoom_markdown(&spaced_50, Some(100)).as_deref(),
            Some(spaced)
        );
    }
}
