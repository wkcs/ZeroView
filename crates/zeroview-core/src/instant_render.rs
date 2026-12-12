use crate::buffer::Selection;
use crate::html::parse_tag_attrs;
use crate::markdown::{
    InlineSpan, InlineSpanKind, parse_inline_spans_with_refs, strip_html_self_closing_slash,
};
use crate::math::format_inline_math_unicode;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub code: bool,
    pub highlight: bool,
    pub math: bool,
    pub subscript: bool,
    pub superscript: bool,
    pub inline_image: bool,
    pub is_marker: bool,
    /// 该 Run 的展示文本是否为非原样截取的替换内容（如折叠态行内公式、`<br>`、Unicode 上下标、空 alt 图片占位芯片），切分时必须保持整体。
    pub is_replaced: bool,
    pub link_url: Option<String>,
    /// 当折叠态行内公式 `$...$` 需要二维盒模型排版（分式/根号/重音/矩阵/复杂上下标等）时保存原始 LaTeX 表达式。
    pub math_latex: Option<String>,
}

/// 尝试将纯文本整体映射为 Unicode 标准上标字符；空串或含任一不可映射字符时返回 `None`。
///
/// 覆盖范围：`0`–`9`、`+ - = ( )`、小写 `a`–`z`（除 Unicode 无标准码位的 `q` 共 25 个）、
/// 大写 `A B D E G H I J K L M N O P R T U V W`。
pub fn try_to_unicode_superscript(text: &str) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len() * 3);
    for ch in text.chars() {
        let mapped = match ch {
            '0' => '\u{2070}',
            '1' => '\u{00B9}',
            '2' => '\u{00B2}',
            '3' => '\u{00B3}',
            '4' => '\u{2074}',
            '5' => '\u{2075}',
            '6' => '\u{2076}',
            '7' => '\u{2077}',
            '8' => '\u{2078}',
            '9' => '\u{2079}',
            '+' => '\u{207A}',
            '-' | '−' => '\u{207B}',
            '=' => '\u{207C}',
            '(' => '\u{207D}',
            ')' => '\u{207E}',
            'a' => '\u{1D43}',
            'b' => '\u{1D47}',
            'c' => '\u{1D9C}',
            'd' => '\u{1D48}',
            'e' => '\u{1D49}',
            'f' => '\u{1DA0}',
            'g' => '\u{1D4D}',
            'h' => '\u{02B0}',
            'i' => '\u{2071}',
            'j' => '\u{02B2}',
            'k' => '\u{1D4F}',
            'l' => '\u{02E1}',
            'm' => '\u{1D50}',
            'n' => '\u{207F}',
            'o' => '\u{1D52}',
            'p' => '\u{1D56}',
            'r' => '\u{02B3}',
            's' => '\u{02E2}',
            't' => '\u{1D57}',
            'u' => '\u{1D58}',
            'v' => '\u{1D5B}',
            'w' => '\u{02B7}',
            'x' => '\u{02E3}',
            'y' => '\u{02B8}',
            'z' => '\u{1DBB}',
            'A' => '\u{1D2C}',
            'B' => '\u{1D2E}',
            'D' => '\u{1D30}',
            'E' => '\u{1D31}',
            'G' => '\u{1D33}',
            'H' => '\u{1D34}',
            'I' => '\u{1D35}',
            'J' => '\u{1D36}',
            'K' => '\u{1D37}',
            'L' => '\u{1D38}',
            'M' => '\u{1D39}',
            'N' => '\u{1D3A}',
            'O' => '\u{1D3C}',
            'P' => '\u{1D3E}',
            'R' => '\u{1D3F}',
            'T' => '\u{1D40}',
            'U' => '\u{1D41}',
            'V' => '\u{2C7D}',
            'W' => '\u{1D42}',
            _ => return None,
        };
        out.push(mapped);
    }
    Some(out)
}

/// 尝试将纯文本整体映射为 Unicode 标准下标字符；空串或含任一不可映射字符时返回 `None`。
///
/// 覆盖范围：`0`–`9`、`+ - = ( )`、小写 `a e h i j k l m n o p r s t u v x`。
pub fn try_to_unicode_subscript(text: &str) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len() * 3);
    for ch in text.chars() {
        let mapped = match ch {
            '0' => '\u{2080}',
            '1' => '\u{2081}',
            '2' => '\u{2082}',
            '3' => '\u{2083}',
            '4' => '\u{2084}',
            '5' => '\u{2085}',
            '6' => '\u{2086}',
            '7' => '\u{2087}',
            '8' => '\u{2088}',
            '9' => '\u{2089}',
            '+' => '\u{208A}',
            '-' | '−' => '\u{208B}',
            '=' => '\u{208C}',
            '(' => '\u{208D}',
            ')' => '\u{208E}',
            'a' => '\u{2090}',
            'e' => '\u{2091}',
            'h' => '\u{2095}',
            'i' => '\u{1D62}',
            'j' => '\u{2C7C}',
            'k' => '\u{2096}',
            'l' => '\u{2097}',
            'm' => '\u{2098}',
            'n' => '\u{2099}',
            'o' => '\u{2092}',
            'p' => '\u{209A}',
            'r' => '\u{1D63}',
            's' => '\u{209B}',
            't' => '\u{209C}',
            'u' => '\u{1D64}',
            'v' => '\u{1D65}',
            'x' => '\u{2093}',
            _ => return None,
        };
        out.push(mapped);
    }
    Some(out)
}

/// 从行内 HTML `<img ...>` / `<svg ...>` / `<object ...>` / `<embed ...>` 标签源码中提取可读标签文案。
pub(crate) fn extract_html_img_alt(tag_raw: &str) -> Option<String> {
    let trimmed = tag_raw.trim();
    if trimmed
        .as_bytes()
        .get(..4)
        .is_some_and(|b| b.eq_ignore_ascii_case(b"<svg"))
    {
        let open_end = crate::html::find_tag_close(trimmed)?;
        let after_name = trimmed.get(4..open_end)?;
        let attr_slice = strip_html_self_closing_slash(after_name);
        let attrs = parse_tag_attrs(attr_slice);
        return attrs
            .into_iter()
            .find(|(k, _)| k == "aria-label" || k == "title")
            .map(|(_, v)| v.trim().to_string())
            .filter(|s| !s.is_empty());
    }
    let inner = trimmed.strip_prefix('<')?.strip_suffix('>')?;
    let name_len = inner
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
        .count();
    let after_name = inner.get(name_len..)?;
    let attr_slice = strip_html_self_closing_slash(after_name);
    let attrs = parse_tag_attrs(attr_slice);
    attrs
        .into_iter()
        .find(|(k, _)| k == "alt" || k == "title" || k == "aria-label")
        .map(|(_, v)| v.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 单段缓冲区字节区间到展示文本的统一替换项（行内公式、`<br>`、图片占位芯片、Unicode 上下标）。
struct TextReplacement {
    range: Range<usize>,
    display: String,
    math: bool,
    math_latex: Option<String>,
    subscript: bool,
    superscript: bool,
    inline_image: bool,
    link_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyledRun {
    pub display_range: Range<usize>,
    pub buffer_range: Range<usize>,
    pub style: InlineStyle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffsetSegment {
    pub display_range: Range<usize>,
    pub buffer_range: Range<usize>,
    /// 该段是否为替换型原子片段（如折叠态公式、`<br>`、Unicode 上下标、空 alt 图片占位芯片）。
    pub is_replaced: bool,
}

/// 单行送入文本整形引擎的最大展示字节数（16KB）。
/// 超出该上限的压缩超长单行（如单行 JSON/Base64）自动按字符边界做光标邻域窗口裁剪渲染，
/// 既保留底层完整缓冲区无损读写与编辑映射，又彻底避免 CoreText/DirectWrite 排版卡死。
pub const DISPLAY_LINE_MAX_BYTES: usize = 16 * 1024;

/// 单行即时渲染投影选项。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LineProjectionOpts {
    /// 行首块级前缀标记的字节长度（如 `## `、`> `、`- `），`0` 表示无块前缀。
    pub prefix_marker_len: usize,
    /// 非激活状态下是否隐藏行首块级前缀标记。
    pub hide_prefix_when_inactive: bool,
    /// 是否处于纯源码模式（为 `true` 时保留并着色所有块级与行内 Markdown 标记）。
    pub source_mode: bool,
    /// 行内语法解析起始的相对字节偏移，用于跳过行首围栏/前缀避免误解析。
    pub inline_parse_start_rel: usize,
    /// 光标或选区落在当前行时，是否显露行首块级前缀标记。
    pub reveal_prefix_on_cursor: bool,
    /// 光标或选区触及行内语法跨度时，是否显露其起止语法标记。
    pub reveal_inline_on_cursor: bool,
}

#[derive(Debug, Clone)]
pub struct ProjectedLine {
    pub buffer_range: Range<usize>,
    pub display_text: String,
    pub runs: Vec<StyledRun>,
    pub segments: Vec<OffsetSegment>,
    pub markers_revealed: bool,
    /// 当前行是否触发了超长单行保护裁剪（底层 Rope 内容完全无损）。
    pub is_long_line_clipped: bool,
}

impl ProjectedLine {
    /// 构造供图片/数学/分割线/Frontmatter/HTML 等原子视觉块使用的空展示文本投影，
    /// 保留完整 `buffer_range` 以便拖选跨块命中与高亮。
    pub fn empty_atomic(buffer_range: Range<usize>) -> Self {
        Self {
            buffer_range,
            display_text: String::new(),
            runs: Vec::new(),
            segments: Vec::new(),
            markers_revealed: false,
            is_long_line_clipped: false,
        }
    }

    /// Projects a single source line into its Typora Instant Rendering display string,
    /// styled runs, and lossless `Display <-> Buffer` offset segments.
    pub fn project(
        line_text: &str,
        line_start_byte: usize,
        prefix_marker_len: usize,
        hide_prefix_when_inactive: bool,
        selection: &Selection,
        source_mode: bool,
        inline_parse_start_rel: usize,
    ) -> Self {
        Self::project_with_options(
            line_text,
            line_start_byte,
            selection,
            LineProjectionOpts {
                prefix_marker_len,
                hide_prefix_when_inactive,
                source_mode,
                inline_parse_start_rel,
                reveal_prefix_on_cursor: true,
                reveal_inline_on_cursor: true,
            },
        )
    }

    /// 按显式 [`LineProjectionOpts`] 将单行源码投影为即时渲染展示行与无损偏移映射。
    pub fn project_with_options(
        line_text: &str,
        line_start_byte: usize,
        selection: &Selection,
        opts: LineProjectionOpts,
    ) -> Self {
        Self::project_with_refs(line_text, line_start_byte, selection, opts, None)
    }

    /// 按显式 [`LineProjectionOpts`] 与可选文档级引用定义表 `link_defs` 投影单行源码。
    ///
    /// 对包含超长 Base64 `data:` 图片或 `<svg>` 的单行（超过 `DISPLAY_LINE_MAX_BYTES`）：
    /// 非源码模式下只要折叠超大内嵌媒体后的展示文本回到 `DISPLAY_LINE_MAX_BYTES` 以内，
    /// 就保留清爽的行内投影与图片芯片；光标进入展开或源码模式超限时仍自动回落安全窗口裁剪。
    pub fn project_with_refs(
        line_text: &str,
        line_start_byte: usize,
        selection: &Selection,
        opts: LineProjectionOpts,
        link_defs: Option<&HashMap<String, String>>,
    ) -> Self {
        Self::project_with_context(line_text, line_start_byte, selection, opts, link_defs, None)
    }

    /// 按显式 [`LineProjectionOpts`]、可选文档级引用定义表 `link_defs` 与可选脚注序号映射表 `footnote_ordinals` 投影单行源码。
    pub fn project_with_context(
        line_text: &str,
        line_start_byte: usize,
        selection: &Selection,
        opts: LineProjectionOpts,
        link_defs: Option<&HashMap<String, String>>,
        footnote_ordinals: Option<&HashMap<String, usize>>,
    ) -> Self {
        let LineProjectionOpts {
            prefix_marker_len,
            hide_prefix_when_inactive,
            source_mode,
            inline_parse_start_rel,
            reveal_prefix_on_cursor,
            reveal_inline_on_cursor,
        } = opts;
        let line_end_byte = line_start_byte + line_text.len();
        let buffer_range = line_start_byte..line_end_byte;
        let sel_range = selection.range();

        let is_overlong = line_text.len() > DISPLAY_LINE_MAX_BYTES;
        // 源码模式下超长单行直接走安全窗口裁剪；实时预览下先探测是否含可折叠的内嵌 Base64/SVG 图片。
        if is_overlong && source_mode {
            return Self::project_long_line_window(line_text, line_start_byte, selection);
        }

        let cursor_on_line = selection_touches_range(
            &sel_range,
            selection.is_collapsed(),
            &(line_start_byte..line_end_byte),
        );

        let parse_rel = inline_parse_start_rel.min(line_text.len());
        let mut spans = if parse_rel <= line_text.len() {
            parse_inline_spans_with_refs(
                &line_text[parse_rel..],
                line_start_byte + parse_rel,
                link_defs,
            )
        } else {
            Vec::new()
        };
        // 仅当文档中确实存在对应脚注定义时才将 `[^label]` 视为脚注引用，
        // 防止正文里的正则字符类（如 `[^0-9]`、`[^a-z]`）被误劫持为可点上标脚注。
        spans.retain(|s| {
            s.kind != InlineSpanKind::FootnoteRef
                || footnote_ordinals
                    .and_then(|m| s.url.as_deref().and_then(|l| m.get(l)))
                    .is_some()
        });

        if is_overlong && spans.is_empty() {
            return Self::project_long_line_window(line_text, line_start_byte, selection);
        }

        let mut hidden_ranges: Vec<Range<usize>> = Vec::new();
        let mut marker_ranges: Vec<Range<usize>> = Vec::new();
        let mut replacements: Vec<TextReplacement> = Vec::new();
        let mut any_revealed = source_mode;

        // Block prefix marker (e.g. `## `, `- `, `> `)
        if prefix_marker_len > 0 && prefix_marker_len <= line_text.len() {
            let prefix_range = line_start_byte..(line_start_byte + prefix_marker_len);
            let show_prefix = source_mode
                || !hide_prefix_when_inactive
                || (reveal_prefix_on_cursor && cursor_on_line);
            if !show_prefix {
                hidden_ranges.push(prefix_range);
            } else {
                if !source_mode && cursor_on_line && reveal_prefix_on_cursor {
                    any_revealed = true;
                }
                marker_ranges.push(prefix_range);
            }
        }

        // 行内跨度投影（`**粗体**`、`[链接](url)`、`<br>`、`<img ...>`、`~下标~`/`^上标^`、`<sub>`/`<sup>` 等）
        for (span_idx, span) in spans.iter().enumerate() {
            let span_active = source_mode
                || (reveal_inline_on_cursor
                    && selection_reveals_inline_span(selection, &span.full_range));
            if span_active {
                if !source_mode {
                    any_revealed = true;
                }
                if !span.open_marker.is_empty() {
                    marker_ranges.push(span.open_marker.clone());
                }
                if !span.close_marker.is_empty() {
                    marker_ranges.push(span.close_marker.clone());
                }
                continue;
            }

            match span.kind {
                InlineSpanKind::LineBreak => {
                    // 未触碰光标时将 `<br>` 原位替换为真实换行符 `\n`
                    replacements.push(TextReplacement {
                        range: span.full_range.clone(),
                        display: "\n".to_string(),
                        math: false,
                        math_latex: None,
                        subscript: false,
                        superscript: false,
                        inline_image: false,
                        link_url: None,
                    });
                }
                InlineSpanKind::Image => {
                    if span.content_range.is_empty() {
                        // 空 alt 的 Markdown 图 `![](url)` 或 HTML `<img ...>` 替换为紧凑占位芯片
                        let rs = span.full_range.start.saturating_sub(line_start_byte);
                        let re = span.full_range.end.saturating_sub(line_start_byte);
                        let label = if rs < re && re <= line_text.len() {
                            let raw_tag = &line_text[rs..re];
                            if raw_tag.starts_with('<') {
                                let is_svg_tag = raw_tag
                                    .as_bytes()
                                    .get(..4)
                                    .is_some_and(|b| b.eq_ignore_ascii_case(b"<svg"));
                                match extract_html_img_alt(raw_tag) {
                                    Some(alt) => format!("[{alt}]"),
                                    None if is_svg_tag => "[SVG]".to_string(),
                                    None => "[图片]".to_string(),
                                }
                            } else {
                                "[图片]".to_string()
                            }
                        } else {
                            "[图片]".to_string()
                        };
                        replacements.push(TextReplacement {
                            range: span.full_range.clone(),
                            display: label,
                            math: false,
                            math_latex: None,
                            subscript: false,
                            superscript: false,
                            inline_image: true,
                            link_url: None,
                        });
                    } else {
                        // 非空 alt 的 Markdown 图 `![alt](url)` 隐藏标记、保留 alt 并标记 `inline_image`
                        if !span.open_marker.is_empty() {
                            hidden_ranges.push(span.open_marker.clone());
                        }
                        if !span.close_marker.is_empty() {
                            hidden_ranges.push(span.close_marker.clone());
                        }
                    }
                }
                InlineSpanKind::InlineMath => {
                    if !span.open_marker.is_empty() {
                        hidden_ranges.push(span.open_marker.clone());
                    }
                    if !span.close_marker.is_empty() {
                        hidden_ranges.push(span.close_marker.clone());
                    }
                    let rs = span.content_range.start.saturating_sub(line_start_byte);
                    let re = span.content_range.end.saturating_sub(line_start_byte);
                    if rs <= re && re <= line_text.len() {
                        let raw_latex = &line_text[rs..re];
                        let formatted = format_inline_math_unicode(raw_latex);
                        let needs_box = crate::math::math_needs_box_layout(raw_latex);
                        let display = if !formatted.is_empty() {
                            formatted
                        } else if needs_box {
                            raw_latex.trim().to_string()
                        } else {
                            String::new()
                        };
                        if !display.is_empty() {
                            replacements.push(TextReplacement {
                                range: span.content_range.clone(),
                                display,
                                math: true,
                                math_latex: needs_box.then(|| raw_latex.trim().to_string()),
                                subscript: false,
                                superscript: false,
                                inline_image: false,
                                link_url: None,
                            });
                        }
                    }
                }
                InlineSpanKind::Subscript | InlineSpanKind::Superscript => {
                    if !span.open_marker.is_empty() {
                        hidden_ranges.push(span.open_marker.clone());
                    }
                    if !span.close_marker.is_empty() {
                        hidden_ranges.push(span.close_marker.clone());
                    }
                    // 仅当内部无嵌套子 span 且全串可映射为 Unicode 上下标时执行替换；
                    // 否则保留完整原文并保持 `is_replaced = false`，交由渲染层启用 OpenType/样式降级。
                    if !has_nested_span(&spans, span_idx) {
                        let rs = span.content_range.start.saturating_sub(line_start_byte);
                        let re = span.content_range.end.saturating_sub(line_start_byte);
                        if rs < re && re <= line_text.len() {
                            let content_str = &line_text[rs..re];
                            let mapped = if span.kind == InlineSpanKind::Subscript {
                                try_to_unicode_subscript(content_str)
                            } else {
                                try_to_unicode_superscript(content_str)
                            };
                            if let Some(unicode) = mapped {
                                replacements.push(TextReplacement {
                                    range: span.content_range.clone(),
                                    display: unicode,
                                    math: false,
                                    math_latex: None,
                                    subscript: span.kind == InlineSpanKind::Subscript,
                                    superscript: span.kind == InlineSpanKind::Superscript,
                                    inline_image: false,
                                    link_url: None,
                                });
                            }
                        }
                    }
                }
                InlineSpanKind::FootnoteRef => {
                    let norm_label = span.url.as_deref().unwrap_or("");
                    let rs = span.content_range.start.saturating_sub(line_start_byte);
                    let re = span.content_range.end.saturating_sub(line_start_byte);
                    let raw_label = if rs < re && re <= line_text.len() {
                        &line_text[rs..re]
                    } else {
                        norm_label
                    };
                    let display = if let Some(ord) =
                        footnote_ordinals.and_then(|m| m.get(norm_label).copied())
                    {
                        let key = format!("({ord})");
                        try_to_unicode_superscript(&key).unwrap_or_else(|| format!("[{ord}]"))
                    } else {
                        let key = format!("({raw_label})");
                        try_to_unicode_superscript(&key)
                            .unwrap_or_else(|| format!("[^{raw_label}]"))
                    };
                    replacements.push(TextReplacement {
                        range: span.full_range.clone(),
                        display,
                        math: false,
                        math_latex: None,
                        subscript: false,
                        superscript: true,
                        inline_image: false,
                        link_url: Some(format!("zeroview-footnote:{norm_label}")),
                    });
                }
                InlineSpanKind::Emoji => {
                    if let Some(emoji) = &span.url {
                        replacements.push(TextReplacement {
                            range: span.full_range.clone(),
                            display: emoji.clone(),
                            math: false,
                            math_latex: None,
                            subscript: false,
                            superscript: false,
                            inline_image: false,
                            link_url: None,
                        });
                    }
                }
                _ => {
                    if !span.open_marker.is_empty() {
                        hidden_ranges.push(span.open_marker.clone());
                    }
                    if !span.close_marker.is_empty() {
                        hidden_ranges.push(span.close_marker.clone());
                    }
                }
            }
        }

        // 高频纯文本快路径：无行内语法、无隐藏前缀、无语法标记且无替换项时，直接单段单 run 返回。
        if spans.is_empty()
            && hidden_ranges.is_empty()
            && marker_ranges.is_empty()
            && replacements.is_empty()
        {
            if line_text.is_empty() {
                return Self {
                    buffer_range,
                    display_text: String::new(),
                    runs: Vec::new(),
                    segments: Vec::new(),
                    markers_revealed: any_revealed,
                    is_long_line_clipped: false,
                };
            }
            let len = line_text.len();
            return Self {
                buffer_range: buffer_range.clone(),
                display_text: line_text.to_string(),
                runs: vec![StyledRun {
                    display_range: 0..len,
                    buffer_range: buffer_range.clone(),
                    style: InlineStyle::default(),
                }],
                segments: vec![OffsetSegment {
                    display_range: 0..len,
                    buffer_range,
                    is_replaced: false,
                }],
                markers_revealed: any_revealed,
                is_long_line_clipped: false,
            };
        }

        hidden_ranges = merge_ranges(hidden_ranges);

        // 规整替换区间：过滤越界、与隐藏区间相交以及相互重叠的项，确保按起始偏移严格递增且互不重叠。
        replacements.retain(|r| {
            r.range.start < r.range.end
                && r.range.start >= line_start_byte
                && r.range.end <= line_end_byte
                && !hidden_ranges
                    .iter()
                    .any(|h| r.range.start < h.end && r.range.end > h.start)
        });
        replacements.sort_by_key(|r| (r.range.start, Reverse(r.range.end)));
        let mut clean_replacements: Vec<TextReplacement> = Vec::with_capacity(replacements.len());
        let mut last_rep_end = line_start_byte;
        for rep in replacements {
            if rep.range.start >= last_rep_end {
                last_rep_end = rep.range.end;
                clean_replacements.push(rep);
            }
        }

        // 从整行区间中剔除 `hidden_ranges` 得到可见的原始缓冲区区间序列
        let mut visible_buf_intervals = Vec::new();
        let mut cursor = line_start_byte;
        for h in &hidden_ranges {
            let hs = h.start.clamp(line_start_byte, line_end_byte);
            let he = h.end.clamp(line_start_byte, line_end_byte);
            if cursor < hs {
                visible_buf_intervals.push(cursor..hs);
            }
            cursor = cursor.max(he);
        }
        if cursor < line_end_byte {
            visible_buf_intervals.push(cursor..line_end_byte);
        }

        let mut display_text =
            String::with_capacity(line_text.len().min(DISPLAY_LINE_MAX_BYTES + 256));
        let mut segments =
            Vec::with_capacity(visible_buf_intervals.len() + clean_replacements.len());
        let mut runs = Vec::new();
        let mut rep_idx = 0usize;

        // 超长行若在投影展开后可见字符仍超过 DISPLAY_LINE_MAX_BYTES（例如光标移入超大 Base64 内部展开了源码），
        // 立刻退回安全窗口裁剪，确保绝不向排版引擎送入超长单行。
        if is_overlong {
            let estimated_visible: usize = visible_buf_intervals
                .iter()
                .map(|iv| iv.end.saturating_sub(iv.start))
                .sum::<usize>()
                .saturating_sub(
                    clean_replacements
                        .iter()
                        .map(|r| r.range.end.saturating_sub(r.range.start))
                        .sum::<usize>(),
                )
                .saturating_add(
                    clean_replacements
                        .iter()
                        .map(|r| r.display.len())
                        .sum::<usize>(),
                );
            if estimated_visible > DISPLAY_LINE_MAX_BYTES {
                return Self::project_long_line_window(line_text, line_start_byte, selection);
            }
        }

        for interval in visible_buf_intervals {
            while rep_idx < clean_replacements.len()
                && clean_replacements[rep_idx].range.end <= interval.start
            {
                rep_idx += 1;
            }
            let mut seg_cursor = interval.start;

            while rep_idx < clean_replacements.len()
                && clean_replacements[rep_idx].range.start < interval.end
            {
                let rep = &clean_replacements[rep_idx];
                if rep.range.start > seg_cursor {
                    emit_plain_interval(
                        seg_cursor..rep.range.start,
                        line_text,
                        line_start_byte,
                        &marker_ranges,
                        &spans,
                        &mut display_text,
                        &mut segments,
                        &mut runs,
                    );
                }
                let disp_start = display_text.len();
                display_text.push_str(&rep.display);
                let disp_end = display_text.len();
                segments.push(OffsetSegment {
                    display_range: disp_start..disp_end,
                    buffer_range: rep.range.clone(),
                    is_replaced: true,
                });
                let mut style = compute_style_for_slice(rep.range.clone(), &marker_ranges, &spans);
                style.is_replaced = true;
                if rep.math {
                    style.math = true;
                }
                if let Some(latex) = &rep.math_latex {
                    style.math_latex = Some(latex.clone());
                }
                if rep.subscript {
                    style.subscript = true;
                }
                if rep.superscript {
                    style.superscript = true;
                }
                if rep.inline_image {
                    style.inline_image = true;
                }
                // 外层 `Link`（如 `<a href><img></a>`、`[![](img)](url)`）的链接目标优先级高于内层图片 URL。
                if style.link_url.is_none()
                    && let Some(url) = &rep.link_url
                {
                    style.link_url = Some(url.clone());
                }
                runs.push(StyledRun {
                    display_range: disp_start..disp_end,
                    buffer_range: rep.range.clone(),
                    style,
                });
                seg_cursor = rep.range.end;
                rep_idx += 1;
            }

            if seg_cursor < interval.end {
                emit_plain_interval(
                    seg_cursor..interval.end,
                    line_text,
                    line_start_byte,
                    &marker_ranges,
                    &spans,
                    &mut display_text,
                    &mut segments,
                    &mut runs,
                );
            }
        }

        if display_text.len() > DISPLAY_LINE_MAX_BYTES {
            return Self::project_long_line_window(line_text, line_start_byte, selection);
        }

        Self {
            buffer_range,
            display_text,
            runs,
            segments,
            markers_revealed: any_revealed,
            is_long_line_clipped: false,
        }
    }

    /// 超长单行安全窗口投影：光标在本行时围绕光标居中开窗，否则截取行首，并在两端附加省略提示。
    fn project_long_line_window(
        line_text: &str,
        line_start_byte: usize,
        selection: &Selection,
    ) -> Self {
        let total = line_text.len();
        let line_end_byte = line_start_byte + total;
        let buffer_range = line_start_byte..line_end_byte;
        let half = DISPLAY_LINE_MAX_BYTES / 2;

        let raw_start = if selection.head >= line_start_byte && selection.head <= line_end_byte {
            let rel = selection.head - line_start_byte;
            rel.saturating_sub(half)
                .min(total.saturating_sub(DISPLAY_LINE_MAX_BYTES))
        } else {
            0
        };
        let mut win_start = raw_start.min(total);
        while win_start < total && !line_text.is_char_boundary(win_start) {
            win_start += 1;
        }
        let mut win_end = (win_start + DISPLAY_LINE_MAX_BYTES).min(total);
        while win_end > win_start && !line_text.is_char_boundary(win_end) {
            win_end -= 1;
        }

        let leading_clipped = win_start > 0;
        let trailing_clipped = win_end < total;
        let slice = &line_text[win_start..win_end];
        let mut display_text = String::with_capacity(slice.len() + 64);
        let mut runs = Vec::with_capacity(3);
        let mut segments = Vec::with_capacity(1);

        if leading_clipped {
            let prefix = "… ";
            let p_start = display_text.len();
            display_text.push_str(prefix);
            let p_end = display_text.len();
            runs.push(StyledRun {
                display_range: p_start..p_end,
                buffer_range: (line_start_byte + win_start)..(line_start_byte + win_start),
                style: InlineStyle {
                    is_marker: true,
                    ..InlineStyle::default()
                },
            });
        }

        let body_disp_start = display_text.len();
        display_text.push_str(slice);
        let body_disp_end = display_text.len();
        let body_buf_range = (line_start_byte + win_start)..(line_start_byte + win_end);
        segments.push(OffsetSegment {
            display_range: body_disp_start..body_disp_end,
            buffer_range: body_buf_range.clone(),
            is_replaced: false,
        });
        runs.push(StyledRun {
            display_range: body_disp_start..body_disp_end,
            buffer_range: body_buf_range,
            style: InlineStyle::default(),
        });

        if trailing_clipped {
            let hidden_kb = ((total - win_end) as f64 / 1024.0).max(0.1);
            let suffix = format!(" … [行过长，已折叠剩余 {hidden_kb:.1} KB]");
            let s_start = display_text.len();
            display_text.push_str(&suffix);
            let s_end = display_text.len();
            runs.push(StyledRun {
                display_range: s_start..s_end,
                buffer_range: (line_start_byte + win_end)..(line_start_byte + win_end),
                style: InlineStyle {
                    is_marker: true,
                    ..InlineStyle::default()
                },
            });
        }

        Self {
            buffer_range,
            display_text,
            runs,
            segments,
            markers_revealed: true,
            is_long_line_clipped: true,
        }
    }

    /// Maps an absolute buffer byte offset (on this line) to a display byte offset in `display_text`.
    pub fn buffer_to_display(&self, buf_byte: usize) -> usize {
        if buf_byte <= self.buffer_range.start {
            return 0;
        }
        if buf_byte >= self.buffer_range.end {
            return self.display_text.len();
        }
        for seg in &self.segments {
            if buf_byte < seg.buffer_range.start {
                return seg.display_range.start;
            }
            if buf_byte <= seg.buffer_range.end {
                if !seg.is_replaced && seg.display_range.len() == seg.buffer_range.len() {
                    let off = buf_byte - seg.buffer_range.start;
                    return seg.display_range.start + off;
                }
                // 替换型原子段（含等长替换如 `"![](a.g)"` -> `"[图片]"`、`"$a_1中\\pi$"` -> `"a₁中π"`）：
                // 端点精准对齐，内部回落段首，确保返回偏移恒为合法 UTF-8 字符边界且全局单调非递减。
                return if buf_byte == seg.buffer_range.end {
                    seg.display_range.end
                } else {
                    seg.display_range.start
                };
            }
        }
        self.display_text.len()
    }

    /// Maps a display byte offset in `display_text` back to the exact buffer byte offset.
    pub fn display_to_buffer(&self, disp_byte: usize) -> usize {
        if self.segments.is_empty() || disp_byte >= self.display_text.len() {
            return self.buffer_range.end;
        }
        for seg in &self.segments {
            if disp_byte < seg.display_range.end {
                if !seg.is_replaced && seg.display_range.len() == seg.buffer_range.len() {
                    let offset = disp_byte.saturating_sub(seg.display_range.start);
                    return (seg.buffer_range.start + offset).min(seg.buffer_range.end);
                }
                // 替换型原子段（含等长替换）任意位置点击均落回该替换段起点，既保证 UTF-8 边界安全又可立即触碰展开原文。
                return seg.buffer_range.start;
            }
        }
        self.buffer_range.end
    }

    /// Returns the URL if the display offset falls inside a Link run.
    pub fn link_at_display_offset(&self, disp_byte: usize) -> Option<&str> {
        for run in &self.runs {
            if disp_byte >= run.display_range.start
                && disp_byte <= run.display_range.end
                && let Some(url) = &run.style.link_url
            {
                return Some(url.as_str());
            }
        }
        None
    }

    /// 用新的展示占位文本（如与二维行内公式等宽的不间断空格串）原位替换若干互不重叠的 `display_range`，
    /// 并同步重算所有 `StyledRun` 与 `OffsetSegment` 的 `display_range`，保持 `buffer_range` 与双向映射严格单调一致。
    ///
    /// 返回与入参一一对应的替换后新 `display_range` 列表。
    pub fn replace_display_ranges(
        &mut self,
        replacements: &[(Range<usize>, String)],
    ) -> Vec<Range<usize>> {
        if replacements.is_empty() {
            return Vec::new();
        }
        let mut valid: Vec<(usize, Range<usize>, &str)> = replacements
            .iter()
            .enumerate()
            .filter(|(_, (r, _))| {
                r.start <= r.end
                    && r.end <= self.display_text.len()
                    && self.display_text.is_char_boundary(r.start)
                    && self.display_text.is_char_boundary(r.end)
            })
            .map(|(i, (r, s))| (i, r.clone(), s.as_str()))
            .collect();
        valid.sort_by_key(|(_, r, _)| r.start);

        let mut new_text = String::with_capacity(self.display_text.len() + 32);
        // 记录 `(old_range, new_range)` 映射表，严格按 old_range.start 升序互不重叠
        let mut mapped: Vec<(usize, Range<usize>, Range<usize>)> = Vec::with_capacity(valid.len());
        let mut cursor = 0usize;
        for (orig_idx, old_r, rep_s) in valid {
            if old_r.start < cursor {
                continue;
            }
            new_text.push_str(&self.display_text[cursor..old_r.start]);
            let new_start = new_text.len();
            new_text.push_str(rep_s);
            let new_end = new_text.len();
            mapped.push((orig_idx, old_r.clone(), new_start..new_end));
            cursor = old_r.end;
        }
        new_text.push_str(&self.display_text[cursor..]);
        self.display_text = new_text;

        let remap_range = |r: Range<usize>| -> Range<usize> {
            let mut delta: isize = 0;
            for (_, old_r, new_r) in &mapped {
                if r == *old_r {
                    return new_r.clone();
                }
                let old_len = old_r.len() as isize;
                let new_len = new_r.len() as isize;
                if r.start <= old_r.start {
                    let ns = (r.start as isize + delta).max(0) as usize;
                    // 计算 r.end
                    let mut end_delta = delta;
                    for (_, o2, n2) in &mapped {
                        if o2.start < old_r.start {
                            continue;
                        }
                        if r.end <= o2.start {
                            break;
                        }
                        if r.end >= o2.end {
                            end_delta += n2.len() as isize - o2.len() as isize;
                        } else {
                            // 落在被替换区间内部：对齐新区间末端保证单调
                            return ns..n2.end;
                        }
                    }
                    let ne = (r.end as isize + end_delta).max(ns as isize) as usize;
                    return ns..ne;
                }
                if r.start < old_r.end {
                    let ns = new_r.start;
                    let ne = if r.end <= old_r.end {
                        new_r.end
                    } else {
                        let mut end_delta = delta + (new_len - old_len);
                        for (_, o2, n2) in &mapped {
                            if o2.start <= old_r.start {
                                continue;
                            }
                            if r.end <= o2.start {
                                break;
                            }
                            if r.end >= o2.end {
                                end_delta += n2.len() as isize - o2.len() as isize;
                            } else {
                                return ns..n2.end;
                            }
                        }
                        (r.end as isize + end_delta).max(new_r.end as isize) as usize
                    };
                    return ns..ne;
                }
                delta += new_len - old_len;
            }
            let ns = (r.start as isize + delta).max(0) as usize;
            let ne = (r.end as isize + delta).max(ns as isize) as usize;
            ns..ne
        };

        for seg in &mut self.segments {
            seg.display_range = remap_range(seg.display_range.clone());
        }
        for run in &mut self.runs {
            run.display_range = remap_range(run.display_range.clone());
        }

        let mut out = vec![0..0; replacements.len()];
        for (orig_idx, _, new_r) in mapped {
            out[orig_idx] = new_r;
        }
        out
    }
}

fn selection_touches_range(sel: &Range<usize>, collapsed: bool, target: &Range<usize>) -> bool {
    if collapsed {
        sel.start >= target.start && sel.start <= target.end
    } else {
        sel.start < target.end && sel.end > target.start
    }
}

/// 判断选区是否应展开某个行内语法跨度（Typora 风格）：
/// - 折叠光标落入或贴边命中该跨度时展开；
/// - 非空拖选仅保留锚点 `anchor` 严格位于跨度内部（或整段选区完全落在该跨度内）的跨度展开，
///   扫过后续其他粗体/链接/公式时不连锁展开。
fn selection_reveals_inline_span(selection: &Selection, target: &Range<usize>) -> bool {
    if selection.is_collapsed() {
        return selection.head >= target.start && selection.head <= target.end;
    }
    let sel = selection.range();
    (selection.anchor > target.start && selection.anchor < target.end)
        || (sel.start >= target.start && sel.end <= target.end)
}

/// 将 HTML 块渲染出的一段可见文本 `display_text` 按顺序映射回 `raw_html` 中的真实缓冲字节区间，
/// 自动跳过 `<...>` 标签与 `<!--...-->` 注释、对齐 HTML 实体（如 `&amp;`）与折叠空白，
/// 产出满足单调性与 UTF-8 边界安全的 [`ProjectedLine`]。
pub fn map_html_display_to_projected_line(
    raw_html: &str,
    html_start_byte: usize,
    search_cursor: &mut usize,
    display_text: &str,
) -> ProjectedLine {
    let raw_len = raw_html.len();
    let mut cursor = (*search_cursor).min(raw_len);
    while cursor < raw_len && !raw_html.is_char_boundary(cursor) {
        cursor += 1;
    }
    if display_text.is_empty() {
        let pos = html_start_byte + cursor;
        return ProjectedLine::empty_atomic(pos..pos);
    }

    let mut segments: Vec<OffsetSegment> = Vec::new();
    let mut first_buf_start: Option<usize> = None;
    let mut last_buf_end = html_start_byte + cursor;

    let push_seg = |segments: &mut Vec<OffsetSegment>,
                    disp_range: Range<usize>,
                    buf_range: Range<usize>,
                    is_replaced: bool| {
        if !is_replaced
            && disp_range.len() == buf_range.len()
            && let Some(last) = segments.last_mut()
            && !last.is_replaced
            && last.display_range.end == disp_range.start
            && last.buffer_range.end == buf_range.start
        {
            last.display_range.end = disp_range.end;
            last.buffer_range.end = buf_range.end;
            return;
        }
        segments.push(OffsetSegment {
            display_range: disp_range,
            buffer_range: buf_range,
            is_replaced,
        });
    };

    // 跳过 HTML 注释与普通标签（不消费 `<br>` 如果 caller 正在匹配 `\n`）。
    let skip_tags_and_comments = |mut pos: usize, stop_at_br: bool| -> usize {
        let bytes = raw_html.as_bytes();
        loop {
            if pos >= raw_len || bytes[pos] != b'<' {
                break;
            }
            if raw_html[pos..].starts_with("<!--") {
                if let Some(rel) = raw_html[pos + 4..].find("-->") {
                    pos += 4 + rel + 3;
                    continue;
                }
                return raw_len;
            }
            if stop_at_br && is_html_br_tag_at(raw_html, pos).is_some() {
                break;
            }
            if let Some(rel) = crate::html::find_tag_close(&raw_html[pos..]) {
                pos += rel + 1;
            } else {
                break;
            }
        }
        pos
    };

    let try_match_at = |pos: usize, ch: char| -> Option<(usize, usize, bool)> {
        if pos >= raw_len {
            return None;
        }
        if ch == '\n' {
            if let Some(br_end) = is_html_br_tag_at(raw_html, pos) {
                return Some((pos, br_end, true));
            }
            if raw_html.as_bytes()[pos] == b'\r' {
                let end = if raw_html.as_bytes().get(pos + 1) == Some(&b'\n') {
                    pos + 2
                } else {
                    pos + 1
                };
                return Some((pos, end, end - pos != 1));
            }
            if raw_html.as_bytes()[pos] == b'\n' {
                return Some((pos, pos + 1, false));
            }
            return None;
        }
        if ch == ' ' {
            let b = raw_html.as_bytes()[pos];
            if b.is_ascii_whitespace() {
                let mut end = pos + 1;
                while end < raw_len && raw_html.as_bytes()[end].is_ascii_whitespace() {
                    end += 1;
                }
                return Some((pos, end, end - pos != 1 || b != b' '));
            }
        }
        if raw_html.as_bytes()[pos] == b'&'
            && let Some(semi_rel) = raw_html[pos + 1..].find(';')
            && semi_rel <= 12
        {
            let entity_end = pos + 2 + semi_rel;
            let decoded = crate::html::decode_html_entities(&raw_html[pos..entity_end]);
            let mut chars = decoded.chars();
            if chars.next() == Some(ch) && chars.next().is_none() {
                return Some((pos, entity_end, true));
            }
        }
        if raw_html[pos..].starts_with(ch) {
            return Some((pos, pos + ch.len_utf8(), false));
        }
        None
    };

    const MAX_LOOKAHEAD: usize = 4096;
    let mut raw_idx = skip_tags_and_comments(cursor, false);
    for (disp_i, ch) in display_text.char_indices() {
        let disp_end = disp_i + ch.len_utf8();
        raw_idx = skip_tags_and_comments(raw_idx, ch == '\n');

        let matched = if let Some(m) = try_match_at(raw_idx, ch) {
            Some(m)
        } else {
            // 有界前瞻：跳过行内 Markdown 语法符（如 `**`、`` ` ``、`[...](url)`）或空白对齐。
            let limit = (raw_idx + MAX_LOOKAHEAD).min(raw_len);
            let mut scan = raw_idx;
            let mut found = None;
            while scan < limit {
                scan = skip_tags_and_comments(scan, ch == '\n');
                if scan >= limit {
                    break;
                }
                if let Some(m) = try_match_at(scan, ch) {
                    found = Some(m);
                    break;
                }
                let step = raw_html[scan..]
                    .chars()
                    .next()
                    .map(char::len_utf8)
                    .unwrap_or(1);
                scan += step;
            }
            found
        };

        if let Some((src_s, src_e, is_replaced)) = matched {
            let bs = html_start_byte + src_s;
            let be = html_start_byte + src_e;
            if first_buf_start.is_none() {
                first_buf_start = Some(bs);
            }
            last_buf_end = be;
            raw_idx = src_e;
            push_seg(&mut segments, disp_i..disp_end, bs..be, is_replaced);
        } else {
            // 找不到原文对应（如合成字符）时锚定在当前缓冲位置，保证映射严格单调且不越界。
            let anchor = last_buf_end;
            if first_buf_start.is_none() {
                first_buf_start = Some(anchor);
            }
            push_seg(&mut segments, disp_i..disp_end, anchor..anchor, true);
        }
    }

    *search_cursor = raw_idx.min(raw_len);
    let buf_start = first_buf_start.unwrap_or(html_start_byte + cursor);
    let buf_end = last_buf_end.max(buf_start);

    ProjectedLine {
        buffer_range: buf_start..buf_end,
        display_text: display_text.to_string(),
        runs: Vec::new(),
        segments,
        markers_revealed: false,
        is_long_line_clipped: false,
    }
}

fn is_html_br_tag_at(raw: &str, pos: usize) -> Option<usize> {
    let slice = &raw[pos..];
    let bytes = slice.as_bytes();
    if bytes.len() < 4 || bytes[0] != b'<' {
        return None;
    }
    if !(bytes[1].eq_ignore_ascii_case(&b'b') && bytes[2].eq_ignore_ascii_case(&b'r')) {
        return None;
    }
    if !matches!(bytes[3], b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n') {
        return None;
    }
    crate::html::find_tag_close(slice).map(|rel| pos + rel + 1)
}

fn merge_ranges(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.retain(|r| r.start < r.end);
    if ranges.is_empty() {
        return ranges;
    }
    ranges.sort_by_key(|r| (r.start, r.end));
    let mut merged = Vec::with_capacity(ranges.len());
    let mut cur = ranges[0].clone();
    for r in ranges.into_iter().skip(1) {
        if r.start <= cur.end {
            cur.end = cur.end.max(r.end);
        } else {
            merged.push(cur);
            cur = r;
        }
    }
    merged.push(cur);
    merged
}

/// 判断 `spans[idx]` 的 `content_range` 内部是否包含其他嵌套子 span。
fn has_nested_span(spans: &[InlineSpan], idx: usize) -> bool {
    let content = &spans[idx].content_range;
    if content.is_empty() {
        return false;
    }
    spans.iter().enumerate().any(|(other_idx, other)| {
        other_idx != idx
            && other.full_range.start >= content.start
            && other.full_range.end <= content.end
    })
}

/// 将一段未经替换的原始缓冲区切片按样式边界切分并追加至投影结果。
#[allow(clippy::too_many_arguments)]
fn emit_plain_interval(
    interval: Range<usize>,
    line_text: &str,
    line_start_byte: usize,
    marker_ranges: &[Range<usize>],
    spans: &[InlineSpan],
    display_text: &mut String,
    segments: &mut Vec<OffsetSegment>,
    runs: &mut Vec<StyledRun>,
) {
    if interval.start >= interval.end {
        return;
    }
    let disp_start = display_text.len();
    let rel_start = interval.start - line_start_byte;
    let rel_end = interval.end - line_start_byte;
    display_text.push_str(&line_text[rel_start..rel_end]);
    let disp_end = display_text.len();

    segments.push(OffsetSegment {
        display_range: disp_start..disp_end,
        buffer_range: interval.clone(),
        is_replaced: false,
    });

    let mut cuts = vec![interval.start, interval.end];
    for mr in marker_ranges {
        if mr.start > interval.start && mr.start < interval.end {
            cuts.push(mr.start);
        }
        if mr.end > interval.start && mr.end < interval.end {
            cuts.push(mr.end);
        }
    }
    for sp in spans {
        if sp.content_range.start > interval.start && sp.content_range.start < interval.end {
            cuts.push(sp.content_range.start);
        }
        if sp.content_range.end > interval.start && sp.content_range.end < interval.end {
            cuts.push(sp.content_range.end);
        }
    }
    cuts.sort_unstable();
    cuts.dedup();

    for win in cuts.windows(2) {
        let b_start = win[0];
        let b_end = win[1];
        if b_start >= b_end {
            continue;
        }
        let d_start = disp_start + (b_start - interval.start);
        let d_end = disp_start + (b_end - interval.start);
        let style = compute_style_for_slice(b_start..b_end, marker_ranges, spans);
        runs.push(StyledRun {
            display_range: d_start..d_end,
            buffer_range: b_start..b_end,
            style,
        });
    }
}

fn compute_style_for_slice(
    slice: Range<usize>,
    marker_ranges: &[Range<usize>],
    spans: &[InlineSpan],
) -> InlineStyle {
    let mut style = InlineStyle::default();
    for mr in marker_ranges {
        if slice.start >= mr.start && slice.end <= mr.end {
            style.is_marker = true;
            break;
        }
    }
    for sp in spans {
        if slice.start >= sp.content_range.start && slice.end <= sp.content_range.end {
            match sp.kind {
                InlineSpanKind::Bold => style.bold = true,
                InlineSpanKind::Italic => style.italic = true,
                InlineSpanKind::BoldItalic => {
                    style.bold = true;
                    style.italic = true;
                }
                InlineSpanKind::Underline => style.underline = true,
                InlineSpanKind::Strikethrough => style.strikethrough = true,
                InlineSpanKind::Highlight => style.highlight = true,
                InlineSpanKind::InlineCode => style.code = true,
                InlineSpanKind::InlineMath => style.math = true,
                InlineSpanKind::LineBreak => {}
                InlineSpanKind::Subscript => style.subscript = true,
                InlineSpanKind::Superscript => style.superscript = true,
                InlineSpanKind::HtmlHidden => {}
                InlineSpanKind::Link => {
                    if let Some(url) = &sp.url {
                        style.link_url = Some(url.clone());
                    }
                }
                InlineSpanKind::Image => {
                    style.inline_image = true;
                }
                InlineSpanKind::FootnoteRef => {
                    style.superscript = true;
                    if let Some(label) = &sp.url {
                        style.link_url = Some(format!("zeroview-footnote:{label}"));
                    }
                }
                InlineSpanKind::Emoji => {}
            }
        }
    }
    style
}

/// 按给定的缓冲字节覆盖区间集合（如 IME 组合区间或搜索命中区间）精确细分 `StyledRun`。
/// 仅对非替换型且 `display_range.len() == buffer_range.len()` 的 1:1 映射 Run 做切分；
/// 对替换型 Run（如折叠态行内公式 Unicode 替换，含等长替换如 `a^2` -> `a²`）及长度变化 Run 保持整体不变。
pub fn split_styled_runs(runs: &[StyledRun], overlay_ranges: &[Range<usize>]) -> Vec<StyledRun> {
    if overlay_ranges.is_empty() || runs.is_empty() {
        return runs.to_vec();
    }
    let mut out = Vec::with_capacity(runs.len() + overlay_ranges.len() * 2);
    let mut cuts: Vec<usize> = Vec::new();
    for run in runs {
        let buf_len = run.buffer_range.len();
        let disp_len = run.display_range.len();
        if run.style.is_replaced || buf_len == 0 || disp_len == 0 || buf_len != disp_len {
            out.push(run.clone());
            continue;
        }
        cuts.clear();
        cuts.push(run.buffer_range.start);
        cuts.push(run.buffer_range.end);
        for ov in overlay_ranges {
            if ov.is_empty() {
                continue;
            }
            if ov.start > run.buffer_range.start && ov.start < run.buffer_range.end {
                cuts.push(ov.start);
            }
            if ov.end > run.buffer_range.start && ov.end < run.buffer_range.end {
                cuts.push(ov.end);
            }
        }
        if cuts.len() == 2 {
            out.push(run.clone());
            continue;
        }
        cuts.sort_unstable();
        cuts.dedup();
        for win in cuts.windows(2) {
            let b_start = win[0];
            let b_end = win[1];
            if b_start >= b_end {
                continue;
            }
            let d_start = run.display_range.start + (b_start - run.buffer_range.start);
            let d_end = run.display_range.start + (b_end - run.buffer_range.start);
            out.push(StyledRun {
                display_range: d_start..d_end,
                buffer_range: b_start..b_end,
                style: run.style.clone(),
            });
        }
    }
    out
}
