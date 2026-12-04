use crate::buffer::Selection;
use crate::markdown::{InlineSpan, InlineSpanKind, parse_inline_spans};
use crate::math::format_inline_math_unicode;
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
    pub subsup: bool,
    pub is_marker: bool,
    /// 该 Run 的展示文本是否为非原样截取的替换内容（如折叠态行内公式 Unicode 替换），切分时必须保持整体。
    pub is_replaced: bool,
    pub link_url: Option<String>,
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
}

/// 单行送入文本整形引擎的最大展示字节数（16KB）。
/// 超出该上限的压缩超长单行（如单行 JSON/Base64）自动按字符边界做光标邻域窗口裁剪渲染，
/// 既保留底层完整缓冲区无损读写与编辑映射，又彻底避免 CoreText/DirectWrite 排版卡死。
pub const DISPLAY_LINE_MAX_BYTES: usize = 16 * 1024;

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
        Self::project_with_mode(
            line_text,
            line_start_byte,
            prefix_marker_len,
            hide_prefix_when_inactive,
            selection,
            source_mode,
            inline_parse_start_rel,
            true,
        )
    }

    pub fn project_with_mode(
        line_text: &str,
        line_start_byte: usize,
        prefix_marker_len: usize,
        hide_prefix_when_inactive: bool,
        selection: &Selection,
        source_mode: bool,
        inline_parse_start_rel: usize,
        reveal_on_cursor: bool,
    ) -> Self {
        Self::project_live(
            line_text,
            line_start_byte,
            prefix_marker_len,
            hide_prefix_when_inactive,
            selection,
            source_mode,
            inline_parse_start_rel,
            reveal_on_cursor,
            reveal_on_cursor,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn project_live(
        line_text: &str,
        line_start_byte: usize,
        prefix_marker_len: usize,
        hide_prefix_when_inactive: bool,
        selection: &Selection,
        source_mode: bool,
        inline_parse_start_rel: usize,
        reveal_prefix_on_cursor: bool,
        reveal_inline_on_cursor: bool,
    ) -> Self {
        let line_end_byte = line_start_byte + line_text.len();
        let buffer_range = line_start_byte..line_end_byte;
        let sel_range = selection.range();

        // 超长单行保护（>16KB）：仅截取光标周围（或行首）安全 UTF-8 字符窗口送去排版整形，
        // 避免超长单行压缩 JSON/Base64 引发文本整形卡死或超大纹理内存爆炸。
        if line_text.len() > DISPLAY_LINE_MAX_BYTES {
            return Self::project_long_line_window(line_text, line_start_byte, selection);
        }

        let cursor_on_line = selection_touches_range(
            &sel_range,
            selection.is_collapsed(),
            &(line_start_byte..line_end_byte),
        );

        let parse_rel = inline_parse_start_rel.min(line_text.len());
        let spans = if parse_rel <= line_text.len() {
            parse_inline_spans(&line_text[parse_rel..], line_start_byte + parse_rel)
        } else {
            Vec::new()
        };

        let mut hidden_ranges: Vec<Range<usize>> = Vec::new();
        let mut marker_ranges: Vec<Range<usize>> = Vec::new();
        let mut math_replacements: Vec<(Range<usize>, String)> = Vec::new();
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

        // Inline spans (`**bold**`, `[link](url)`, `` `code` ``, inline HTML tags, etc.)
        for span in &spans {
            let span_active = source_mode
                || (reveal_inline_on_cursor
                    && selection_touches_range(
                        &sel_range,
                        selection.is_collapsed(),
                        &span.full_range,
                    ));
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
            } else {
                if !span.open_marker.is_empty() {
                    hidden_ranges.push(span.open_marker.clone());
                }
                if !span.close_marker.is_empty() {
                    hidden_ranges.push(span.close_marker.clone());
                }
                if span.kind == InlineSpanKind::InlineMath {
                    let rs = span.content_range.start.saturating_sub(line_start_byte);
                    let re = span.content_range.end.saturating_sub(line_start_byte);
                    if rs <= re && re <= line_text.len() {
                        let formatted = format_inline_math_unicode(&line_text[rs..re]);
                        if !formatted.is_empty() {
                            math_replacements.push((span.content_range.clone(), formatted));
                        }
                    }
                }
            }
        }

        // 高频纯文本快路径：无行内语法、无隐藏前缀且无语法标记时，直接单段单 run 返回。
        if spans.is_empty() && hidden_ranges.is_empty() && marker_ranges.is_empty() {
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
                }],
                markers_revealed: any_revealed,
                is_long_line_clipped: false,
            };
        }

        hidden_ranges = merge_ranges(hidden_ranges);

        // Build visible buffer intervals from `line_start_byte..line_end_byte` minus `hidden_ranges`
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

        let mut display_text = String::with_capacity(line_text.len());
        let mut segments = Vec::with_capacity(visible_buf_intervals.len());
        let mut runs = Vec::new();

        for interval in visible_buf_intervals {
            if let Some((_, pretty_math)) = math_replacements.iter().find(|(mr, _)| *mr == interval)
            {
                let disp_start = display_text.len();
                display_text.push_str(pretty_math);
                let disp_end = display_text.len();
                segments.push(OffsetSegment {
                    display_range: disp_start..disp_end,
                    buffer_range: interval.clone(),
                });
                runs.push(StyledRun {
                    display_range: disp_start..disp_end,
                    buffer_range: interval,
                    style: InlineStyle {
                        math: true,
                        is_replaced: true,
                        ..InlineStyle::default()
                    },
                });
                continue;
            }

            let disp_start = display_text.len();
            let rel_start = interval.start - line_start_byte;
            let rel_end = interval.end - line_start_byte;
            display_text.push_str(&line_text[rel_start..rel_end]);
            let disp_end = display_text.len();

            segments.push(OffsetSegment {
                display_range: disp_start..disp_end,
                buffer_range: interval.clone(),
            });

            // Collect boundary points inside `interval` for style splits
            let mut cuts = vec![interval.start, interval.end];
            for mr in &marker_ranges {
                if mr.start > interval.start && mr.start < interval.end {
                    cuts.push(mr.start);
                }
                if mr.end > interval.start && mr.end < interval.end {
                    cuts.push(mr.end);
                }
            }
            for sp in &spans {
                if sp.content_range.start > interval.start && sp.content_range.start < interval.end
                {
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
                let style = compute_style_for_slice(b_start..b_end, &marker_ranges, &spans);
                runs.push(StyledRun {
                    display_range: d_start..d_end,
                    buffer_range: b_start..b_end,
                    style,
                });
            }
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
                let off = (buf_byte - seg.buffer_range.start).min(seg.display_range.len());
                return seg.display_range.start + off;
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
                let offset = disp_byte.saturating_sub(seg.display_range.start);
                return (seg.buffer_range.start + offset).min(seg.buffer_range.end);
            }
        }
        self.buffer_range.end
    }

    /// Returns the URL if the display offset falls inside a Link run.
    pub fn link_at_display_offset(&self, disp_byte: usize) -> Option<&str> {
        for run in &self.runs {
            if disp_byte >= run.display_range.start && disp_byte <= run.display_range.end {
                if let Some(url) = &run.style.link_url {
                    return Some(url.as_str());
                }
            }
        }
        None
    }
}

fn selection_touches_range(sel: &Range<usize>, collapsed: bool, target: &Range<usize>) -> bool {
    if collapsed {
        sel.start >= target.start && sel.start <= target.end
    } else {
        sel.start < target.end && sel.end > target.start
    }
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
                InlineSpanKind::SubSup => style.subsup = true,
                InlineSpanKind::HtmlHidden => {}
                InlineSpanKind::Link | InlineSpanKind::Image => {
                    if let Some(url) = &sp.url {
                        style.link_url = Some(url.clone());
                    }
                }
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
