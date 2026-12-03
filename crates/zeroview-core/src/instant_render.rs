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

#[derive(Debug, Clone)]
pub struct ProjectedLine {
    pub buffer_range: Range<usize>,
    pub display_text: String,
    pub runs: Vec<StyledRun>,
    pub segments: Vec<OffsetSegment>,
    pub markers_revealed: bool,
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
