//! 编辑器单行排版元素、`LiveLineSpec`、行内高亮分段与行级排版 FIFO 缓存。

use super::MarkdownEditor;
use super::viewport::LineLayoutRecord;
use crate::math_render::{LaidOutInlineMath, layout_inline_math, math_serif_font};
use crate::theme_ext::RgbaExt;
use gpui::{
    App, AvailableSpace, BorderStyle, Bounds, Context, Element, ElementId, ElementInputHandler,
    Entity, Font, FontFeatures, FontStyle, FontWeight, GlobalElementId, Hsla, InspectorElementId,
    IntoElement, LayoutId, PaintQuad, Pixels, Point, Position, SharedString, StrikethroughStyle,
    Style, TextAlign, TextRun, UnderlineStyle, Window, WrappedLine, fill, point, px, relative,
    size,
};
use smallvec::SmallVec;
use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use zeroview_core::{InlineStyle, LineProjectionOpts, ProjectedLine, ViewMode};

/// 定容 FIFO 缓存：达到上限时仅按插入顺序淘汰最旧条目，
/// 彻底消除 `HashMap::clear()` 整表清空造成的视口内全行重新排版掉帧。
pub(in crate::editor_view) struct FifoMap<K, V> {
    map: HashMap<K, V>,
    order: VecDeque<K>,
    limit: usize,
}

impl<K: Eq + Hash + Clone, V> FifoMap<K, V> {
    pub(in crate::editor_view) fn new(limit: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            limit: limit.max(1),
        }
    }

    #[inline]
    pub(in crate::editor_view) fn get(&self, key: &K) -> Option<&V> {
        self.map.get(key)
    }

    pub(in crate::editor_view) fn insert(&mut self, key: K, value: V) {
        if !self.map.contains_key(&key) {
            while self.map.len() >= self.limit {
                let Some(old) = self.order.pop_front() else {
                    self.map.clear();
                    break;
                };
                self.map.remove(&old);
            }
            self.order.push_back(key.clone());
        }
        self.map.insert(key, value);
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(in crate::editor_view) struct LiveShapeKey {
    text_hash: u64,
    text_len: usize,
    runs_sig: u64,
    runs_len: usize,
    font_size_bits: u32,
    line_height_bits: u32,
    wrap_width_q: Option<u32>,
}

pub(in crate::editor_view) struct CachedShapedLine {
    text: SharedString,
    runs_sig: u64,
    wrap_width: Option<Pixels>,
    lines: SmallVec<[WrappedLine; 1]>,
    size: gpui::Size<Pixels>,
}

#[inline]
fn hash_hsla(c: Hsla, h: &mut DefaultHasher) {
    c.h.to_bits().hash(h);
    c.s.to_bits().hash(h);
    c.l.to_bits().hash(h);
    c.a.to_bits().hash(h);
}

/// 代码块单行在叠加查找命中后的背景层级类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor_view) enum CodeFindHighlight {
    None,
    Match,
    Active,
}

/// 代码块单行经语法高亮、查找命中与 IME 组合切分后的归一化渲染片段。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::editor_view) struct CodeLineRun {
    pub(in crate::editor_view) range: Range<usize>,
    pub(in crate::editor_view) color: Hsla,
    pub(in crate::editor_view) find_kind: CodeFindHighlight,
    pub(in crate::editor_view) is_marked: bool,
}

/// 将代码块单行的语法高亮区间、查找命中区间与可选 IME 组合区间（均为展示坐标 `0..text_len`）
/// 归一化为不重叠、无缝覆盖 `0..text_len` 的 `CodeLineRun` 列表。
pub(in crate::editor_view) fn split_code_line_highlight_runs(
    text_len: usize,
    highlights: &[(Range<usize>, Hsla)],
    base_color: Hsla,
    find_disp_ranges: &[Range<usize>],
    active_find_disp: Option<Range<usize>>,
    marked_display_range: Option<Range<usize>>,
) -> Vec<CodeLineRun> {
    if text_len == 0 {
        return Vec::new();
    }
    let mut colored: Vec<(Range<usize>, Hsla)> = Vec::with_capacity(highlights.len() + 2);
    let mut cursor = 0usize;
    for (range, color) in highlights {
        let s = range.start.clamp(cursor, text_len);
        let e = range.end.clamp(s, text_len);
        if s > cursor {
            colored.push((cursor..s, base_color));
        }
        if e > s {
            colored.push((s..e, *color));
            cursor = e;
        }
    }
    if cursor < text_len {
        colored.push((cursor..text_len, base_color));
    }

    let active_r = active_find_disp.and_then(|r| {
        let s = r.start.min(text_len);
        let e = r.end.min(text_len);
        (s < e).then_some(s..e)
    });
    let marked_r = marked_display_range.and_then(|r| {
        let s = r.start.min(text_len);
        let e = r.end.min(text_len);
        (s < e).then_some(s..e)
    });
    let has_find_overlay = find_disp_ranges
        .iter()
        .any(|r| r.start.min(text_len) < r.end.min(text_len));

    if !has_find_overlay && active_r.is_none() && marked_r.is_none() {
        return colored
            .into_iter()
            .map(|(range, color)| CodeLineRun {
                range,
                color,
                find_kind: CodeFindHighlight::None,
                is_marked: false,
            })
            .collect();
    }

    let mut out = Vec::with_capacity(colored.len() + 4);
    for (seg, color) in colored {
        let mut cuts: SmallVec<[usize; 8]> = SmallVec::new();
        cuts.push(seg.start);
        cuts.push(seg.end);
        for fr in find_disp_ranges {
            let fs = fr.start.min(text_len);
            let fe = fr.end.min(text_len);
            if fs < fe {
                if fs > seg.start && fs < seg.end {
                    cuts.push(fs);
                }
                if fe > seg.start && fe < seg.end {
                    cuts.push(fe);
                }
            }
        }
        if let Some(ar) = &active_r {
            if ar.start > seg.start && ar.start < seg.end {
                cuts.push(ar.start);
            }
            if ar.end > seg.start && ar.end < seg.end {
                cuts.push(ar.end);
            }
        }
        if let Some(mr) = &marked_r {
            if mr.start > seg.start && mr.start < seg.end {
                cuts.push(mr.start);
            }
            if mr.end > seg.start && mr.end < seg.end {
                cuts.push(mr.end);
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        for win in cuts.windows(2) {
            let s = win[0];
            let e = win[1];
            if s >= e {
                continue;
            }
            // 优先级：当前激活命中 > 普通命中 > 无查找高亮
            let find_kind = if active_r
                .as_ref()
                .is_some_and(|ar| s >= ar.start && e <= ar.end)
            {
                CodeFindHighlight::Active
            } else if find_disp_ranges.iter().any(|fr| {
                let fs = fr.start.min(text_len);
                let fe = fr.end.min(text_len);
                fs < fe && s >= fs && e <= fe
            }) {
                CodeFindHighlight::Match
            } else {
                CodeFindHighlight::None
            };
            let is_marked = marked_r
                .as_ref()
                .is_some_and(|mr| s >= mr.start && e <= mr.end);
            out.push(CodeLineRun {
                range: s..e,
                color,
                find_kind,
                is_marked,
            });
        }
    }
    out
}

/// 将字符串内的字节偏移向下对齐到合法 UTF-8 字符边界。
#[inline]
fn floor_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// 将行内缓冲字节偏移钳位到当前 `ProjectedLine` 1:1 映射切片的合法 UTF-8 字符边界。
fn clamp_buf_offset_in_projected(projected: &ProjectedLine, buf_off: usize) -> usize {
    let b = buf_off.clamp(projected.buffer_range.start, projected.buffer_range.end);
    for run in &projected.runs {
        let buf_len = run.buffer_range.len();
        let disp_len = run.display_range.len();
        if run.style.is_replaced || buf_len == 0 || disp_len == 0 || buf_len != disp_len {
            continue;
        }
        if b > run.buffer_range.start && b < run.buffer_range.end {
            let mut cur = b;
            while cur > run.buffer_range.start {
                let d = run.display_range.start + (cur - run.buffer_range.start);
                if projected.display_text.is_char_boundary(d) {
                    return cur;
                }
                cur -= 1;
            }
            return run.buffer_range.start;
        }
    }
    b
}

/// 将缓冲覆盖区间裁剪并对齐到当前行合法 UTF-8 字符边界。
fn clamp_projected_buf_range(projected: &ProjectedLine, r: &Range<usize>) -> Option<Range<usize>> {
    if r.start < projected.buffer_range.end && r.end > projected.buffer_range.start {
        let s = clamp_buf_offset_in_projected(projected, r.start.max(projected.buffer_range.start));
        let e = clamp_buf_offset_in_projected(projected, r.end.min(projected.buffer_range.end));
        (s < e).then_some(s..e)
    } else {
        None
    }
}

/// 将全局缓冲字节区间按当前行的投影映射转换为行内展示字节区间，并兜底对齐到合法 UTF-8 边界。
pub(in crate::editor_view) fn map_buf_range_to_display(
    projected: &ProjectedLine,
    r: &Range<usize>,
) -> Option<Range<usize>> {
    let clamped = clamp_projected_buf_range(projected, r)?;
    let d_start = floor_char_boundary(
        &projected.display_text,
        projected.buffer_to_display(clamped.start),
    );
    let d_end = floor_char_boundary(
        &projected.display_text,
        projected.buffer_to_display(clamped.end),
    );
    (d_start < d_end).then_some(d_start..d_end)
}

/// 将展示文本中的全局字节索引映射到多段 `WrappedLine`（段间由 1 字节 `'\n'` 隔开）：
/// `segs` 每项为 `(seg_byte_len, seg_height)`，返回 `(seg_ix, local_idx, y_offset)`。
pub(in crate::editor_view) fn locate_wrapped_segment(
    segs: &[(usize, f32)],
    disp_idx: usize,
) -> (usize, usize, f32) {
    if segs.is_empty() {
        return (0, 0, 0.0);
    }
    let mut seg_start = 0usize;
    let mut y_acc = 0.0f32;
    let mut last_y = 0.0f32;
    for (seg_ix, &(seg_len, seg_h)) in segs.iter().enumerate() {
        let seg_end = seg_start + seg_len;
        if disp_idx <= seg_end {
            return (seg_ix, disp_idx - seg_start, y_acc);
        }
        last_y = y_acc;
        y_acc += seg_h;
        // 段间间隔 1 字节的 `'\n'`
        seg_start = seg_end + 1;
    }
    let last_ix = segs.len() - 1;
    (last_ix, segs[last_ix].0, last_y)
}

/// 按局部 Y 坐标在多段 `WrappedLine` 中定位命中的分段，返回 `(seg_ix, seg_start_byte, y_offset)`。
/// `strict == true` 时越界（`< 0` 或 `>= total_height`）返回 `None`；`strict == false` 时钳位到首/末段。
pub(in crate::editor_view) fn hit_wrapped_segment_by_y(
    segs: &[(usize, f32)],
    local_y: f32,
    strict: bool,
) -> Option<(usize, usize, f32)> {
    if segs.is_empty() || !local_y.is_finite() {
        return None;
    }
    if local_y < 0.0 {
        return if strict { None } else { Some((0, 0, 0.0)) };
    }
    let mut seg_start = 0usize;
    let mut y_acc = 0.0f32;
    let mut last_seg_start = 0usize;
    let mut last_y = 0.0f32;
    for (seg_ix, &(seg_len, seg_h)) in segs.iter().enumerate() {
        let y_end = y_acc + seg_h;
        if local_y < y_end {
            return Some((seg_ix, seg_start, y_acc));
        }
        last_seg_start = seg_start;
        last_y = y_acc;
        y_acc = y_end;
        seg_start += seg_len + 1;
    }
    if strict {
        None
    } else {
        Some((segs.len() - 1, last_seg_start, last_y))
    }
}

/// 将跨 `<br>` 多分段的全局视觉行号映射回 `(seg_ix, seg_start_byte, row_in_seg)`。
/// `segs` 每项为 `(seg_byte_len, seg_visual_rows)`。
pub(in crate::editor_view) fn locate_visual_row_segment(
    segs: &[(usize, usize)],
    visual_row: usize,
) -> Option<(usize, usize, usize)> {
    let mut seg_start = 0usize;
    let mut row_acc = 0usize;
    for (seg_ix, &(seg_len, seg_rows)) in segs.iter().enumerate() {
        let rows = seg_rows.max(1);
        if visual_row < row_acc + rows {
            return Some((seg_ix, seg_start, visual_row - row_acc));
        }
        row_acc += rows;
        seg_start += seg_len + 1;
    }
    None
}

/// 提取多段 `WrappedLine` 的 `(字节长度, 段像素高度)` 元数据列表（栈上优先，零堆分配）。
pub(in crate::editor_view) fn wrapped_segment_metrics(
    wrapped: &[WrappedLine],
    lh: Pixels,
) -> SmallVec<[(usize, f32); 4]> {
    let mut out = SmallVec::with_capacity(wrapped.len());
    for wl in wrapped {
        out.push((wl.len(), f32::from(wl.size(lh).height)));
    }
    out
}

/// 计算多段 `WrappedLine` 垂直堆叠后的总高度（至少保持 1 行高度）。
pub(in crate::editor_view) fn wrapped_lines_total_height(
    wrapped: &[WrappedLine],
    lh: Pixels,
) -> Pixels {
    let mut total_h = px(0.0);
    for wl in wrapped {
        total_h += wl.size(lh).height;
    }
    total_h.max(lh)
}

/// 统计多段 `WrappedLine` 展开后的总视觉行数（各段内软折行数累加）。
pub(in crate::editor_view) fn wrapped_lines_visual_row_count(wrapped: &[WrappedLine]) -> usize {
    wrapped.iter().map(|wl| wl.wrap_boundaries.len() + 1).sum()
}

/// 将投影展示文本中的全局字节偏移映射到多段 `WrappedLine` 布局下的局部像素坐标。
pub(in crate::editor_view) fn wrapped_lines_position_for_index(
    wrapped: &[WrappedLine],
    disp_idx: usize,
    lh: Pixels,
) -> Option<Point<Pixels>> {
    if wrapped.is_empty() {
        return None;
    }
    let segs = wrapped_segment_metrics(wrapped, lh);
    let (seg_ix, local_idx, y_offset) = locate_wrapped_segment(&segs, disp_idx);
    let wl = wrapped.get(seg_ix)?;
    let local_pos = wl.position_for_index(local_idx, lh).unwrap_or_default();
    Some(point(local_pos.x, px(y_offset) + local_pos.y))
}

/// 计算 `WrappedLine` 第 `row_ix` 个折行在给定对齐方式与容器宽度下的 `(水平起点偏移, 该折行实际字形宽度)`，
/// 与 GPUI `paint_line` 中的 `aligned_origin_x` 严格一致。
pub(crate) fn wrapped_line_row_metrics(
    wl: &WrappedLine,
    row_ix: usize,
    align: TextAlign,
    align_width: Pixels,
) -> (Pixels, Pixels) {
    let layout = &wl.unwrapped_layout;
    let row_start_x = if row_ix == 0 {
        px(0.0)
    } else if let Some(wb) = wl.wrap_boundaries.get(row_ix - 1) {
        layout
            .runs
            .get(wb.run_ix)
            .and_then(|r| r.glyphs.get(wb.glyph_ix))
            .map(|g| g.position.x)
            .unwrap_or(px(0.0))
    } else {
        layout.width
    };
    let row_end_x = if let Some(wb) = wl.wrap_boundaries.get(row_ix) {
        layout
            .runs
            .get(wb.run_ix)
            .and_then(|r| r.glyphs.get(wb.glyph_ix))
            .map(|g| g.position.x)
            .unwrap_or(layout.width)
    } else {
        layout.width
    };
    let line_width = (row_end_x - row_start_x).max(px(0.0));
    let x_offset = match align {
        TextAlign::Left => px(0.0),
        TextAlign::Center => ((align_width - line_width) * 0.5).max(px(0.0)),
        TextAlign::Right => (align_width - line_width).max(px(0.0)),
    };
    (x_offset, line_width)
}

/// 计算对齐感知下某段不间断展位区间（如行内二维数学公式 NBSP 占位串）在多段 `WrappedLine` 中的
/// `(local_x, local_row_top_y, slot_width)`，自动处理折行边界与左/中/右对齐。
fn wrapped_lines_span_box_aligned(
    wrapped: &[WrappedLine],
    disp_range: Range<usize>,
    lh: Pixels,
    text_align: TextAlign,
    align_width: Pixels,
) -> Option<(Pixels, Pixels, Pixels)> {
    if wrapped.is_empty() || disp_range.start >= disp_range.end {
        return None;
    }
    let segs = wrapped_segment_metrics(wrapped, lh);
    let (seg_ix, local_s, seg_y) = locate_wrapped_segment(&segs, disp_range.start);
    let wl = wrapped.get(seg_ix)?;
    let local_e = (local_s + disp_range.len()).min(wl.len());
    let p_start = wl.position_for_index(local_s, lh)?;
    let p_end = wl.position_for_index(local_e, lh).unwrap_or(p_start);
    let (raw_x, row_y, slot_w) = if (p_end.y - p_start.y).abs() > px(1.0) {
        (px(0.0), p_end.y, p_end.x.max(px(0.0)))
    } else {
        (p_start.x, p_start.y, (p_end.x - p_start.x).max(px(0.0)))
    };
    let row_ix = (f32::from(row_y) / f32::from(lh).max(1.0)).round().max(0.0) as usize;
    let x_off = wrapped_line_row_x_offset(wl, row_ix, text_align, align_width);
    Some((raw_x + x_off, px(seg_y) + row_y, slot_w))
}

/// 计算 `WrappedLine` 第 `row_ix` 个折行在给定对齐方式与容器宽度下的水平起点偏移。
pub(crate) fn wrapped_line_row_x_offset(
    wl: &WrappedLine,
    row_ix: usize,
    align: TextAlign,
    align_width: Pixels,
) -> Pixels {
    if align == TextAlign::Left {
        return px(0.0);
    }
    wrapped_line_row_metrics(wl, row_ix, align, align_width).0
}

/// 对齐感知版多段 `WrappedLine` 像素命中：支持表格居中/右对齐列及 HTML 居中标题的精准字形定位。
pub(crate) fn wrapped_lines_index_for_position_aligned(
    wrapped: &[WrappedLine],
    local: Point<Pixels>,
    lh: Pixels,
    text_align: TextAlign,
    align_width: Pixels,
    strict: bool,
) -> Option<usize> {
    if wrapped.is_empty() {
        return None;
    }
    if strict && text_align == TextAlign::Left && f32::from(local.x) < 0.0 {
        return None;
    }
    let segs = wrapped_segment_metrics(wrapped, lh);
    let (seg_ix, seg_start, y_offset) =
        hit_wrapped_segment_by_y(&segs, f32::from(local.y), strict)?;
    let wl = wrapped.get(seg_ix)?;
    let lh_f = f32::from(lh).max(1.0);
    if strict {
        let seg_h = segs[seg_ix].1;
        let seg_local_y = (f32::from(local.y) - y_offset).clamp(0.0, (seg_h - 0.01).max(0.0));
        let row_ix = (seg_local_y / lh_f).floor().max(0.0) as usize;
        let adj_x = local.x - wrapped_line_row_x_offset(wl, row_ix, text_align, align_width);
        if f32::from(adj_x) < 0.0 {
            return None;
        }
        let seg_local = point(adj_x, px(seg_local_y));
        let in_seg = wl.index_for_position(seg_local, lh).ok()?;
        Some(seg_start + in_seg.min(wl.len()))
    } else {
        let seg_h = segs[seg_ix].1;
        let seg_local_y = (f32::from(local.y) - y_offset).clamp(0.0, (seg_h - 0.5).max(0.0));
        let row_ix = (seg_local_y / lh_f).floor().max(0.0) as usize;
        let adj_x = local.x - wrapped_line_row_x_offset(wl, row_ix, text_align, align_width);
        let seg_local = point(adj_x.max(px(0.0)), px(seg_local_y));
        let in_seg = match wl.closest_index_for_position(seg_local, lh) {
            Ok(i) | Err(i) => i.min(wl.len()),
        };
        Some(seg_start + in_seg)
    }
}

/// 将全局视觉行号与水平坐标 `local_x` 映射到多段 `WrappedLine` 对应的全局展示字节偏移。
pub(in crate::editor_view) fn wrapped_lines_index_for_visual_row(
    wrapped: &[WrappedLine],
    visual_row: usize,
    local_x: Pixels,
    lh: Pixels,
) -> Option<usize> {
    if wrapped.is_empty() {
        return None;
    }
    let mut row_segs: SmallVec<[(usize, usize); 4]> = SmallVec::with_capacity(wrapped.len());
    for wl in wrapped {
        row_segs.push((wl.len(), wl.wrap_boundaries.len() + 1));
    }
    let (seg_ix, seg_start, row_in_seg) = locate_visual_row_segment(&row_segs, visual_row)?;
    let wl = wrapped.get(seg_ix)?;
    let lh_f = f32::from(lh).max(1.0);
    let local_y = px(lh_f * (row_in_seg as f32 + 0.5));
    let in_seg = match wl.closest_index_for_position(point(local_x.max(px(0.0)), local_y), lh) {
        Ok(i) | Err(i) => i.min(wl.len()),
    };
    Some(seg_start + in_seg)
}

/// 为多段 `WrappedLine` 构建选区高亮矩形列表（支持左/中/右对齐与软折多行）。
pub(crate) fn wrapped_lines_selection_quads_aligned(
    wrapped: &[WrappedLine],
    sel: Range<usize>,
    extends_past_eol: bool,
    bounds: Bounds<Pixels>,
    lh: Pixels,
    text_align: TextAlign,
    bg: Hsla,
) -> Vec<PaintQuad> {
    let mut quads = Vec::new();
    if wrapped.is_empty() {
        if extends_past_eol {
            quads.push(fill(Bounds::new(bounds.origin, size(px(10.0), lh)), bg));
        }
        return quads;
    }

    let (sel_start, sel_end) = (sel.start.min(sel.end), sel.start.max(sel.end));
    let mut seg_start = 0usize;
    let mut y_acc = px(0.0);
    let seg_count = wrapped.len();
    let lh_f = f32::from(lh).max(1.0);
    for (seg_ix, wl) in wrapped.iter().enumerate() {
        let seg_len = wl.len();
        let seg_end = seg_start + seg_len;
        let seg_h = wl.size(lh).height;
        let is_last = seg_ix + 1 == seg_count;
        let includes_trailing_break =
            (!is_last && sel_end > seg_end) || (is_last && extends_past_eol);

        if sel_start <= seg_end && sel_end >= seg_start {
            let loc_s = sel_start.saturating_sub(seg_start).min(seg_len);
            let loc_e = sel_end.saturating_sub(seg_start).min(seg_len);
            if loc_s < loc_e || includes_trailing_break {
                let seg_top = bounds.top() + y_acc;
                let p1 = wl.position_for_index(loc_s, lh).unwrap_or_default();
                let p2 = wl.position_for_index(loc_e, lh).unwrap_or(p1);
                let row1 = (f32::from(p1.y) / lh_f).round().max(0.0) as usize;
                let row2 = (f32::from(p2.y) / lh_f).round().max(0.0) as usize;
                let (off1, w1) = wrapped_line_row_metrics(wl, row1, text_align, bounds.size.width);
                const NEWLINE_CAP: Pixels = px(8.0);
                if f32::from(p1.y - p2.y).abs() < 1.0 {
                    let min_w = if seg_len == 0 { px(10.0) } else { px(4.0) };
                    let left_x = bounds.left() + off1 + p1.x;
                    let raw_end_x = bounds.left() + off1 + p2.x;
                    // 跨行选区紧贴当前行实际字形右缘 + 8px 换行尾帽（与 Typora 一致），不再把右侧大片空白涂蓝。
                    let right_x = if includes_trailing_break {
                        if seg_len == 0 {
                            (left_x + min_w).min(bounds.right().max(left_x + px(4.0)))
                        } else {
                            (raw_end_x + NEWLINE_CAP)
                                .min(bounds.right())
                                .max(left_x + min_w)
                        }
                    } else {
                        raw_end_x.max(left_x + min_w)
                    };
                    quads.push(fill(
                        Bounds::from_corners(
                            point(left_x, seg_top + p1.y),
                            point(right_x, seg_top + p1.y + lh),
                        ),
                        bg,
                    ));
                } else {
                    // 段内软折多行选区：每行紧贴该折行的真实字形宽度，末行带可选 8px 换行尾帽。
                    let first_left = bounds.left() + off1 + p1.x;
                    let first_right = (bounds.left() + off1 + w1)
                        .min(bounds.right())
                        .max(first_left + px(4.0));
                    quads.push(fill(
                        Bounds::from_corners(
                            point(first_left, seg_top + p1.y),
                            point(first_right, seg_top + p1.y + lh),
                        ),
                        bg,
                    ));
                    let mut row = row1 + 1;
                    let mut y = p1.y + lh;
                    while y + px(1.0) < p2.y {
                        let (off_mid, w_mid) =
                            wrapped_line_row_metrics(wl, row, text_align, bounds.size.width);
                        let mid_left = bounds.left() + off_mid;
                        let mid_right = (mid_left + w_mid)
                            .min(bounds.right())
                            .max(mid_left + px(4.0));
                        quads.push(fill(
                            Bounds::from_corners(
                                point(mid_left, seg_top + y),
                                point(mid_right, seg_top + y + lh),
                            ),
                            bg,
                        ));
                        row += 1;
                        y += lh;
                    }
                    let (off2, _) =
                        wrapped_line_row_metrics(wl, row2, text_align, bounds.size.width);
                    let last_left = bounds.left() + off2;
                    let last_right = if includes_trailing_break {
                        (last_left + p2.x + NEWLINE_CAP)
                            .min(bounds.right())
                            .max(last_left + px(4.0))
                    } else {
                        last_left + p2.x
                    };
                    if last_right > last_left {
                        quads.push(fill(
                            Bounds::from_corners(
                                point(last_left, seg_top + p2.y),
                                point(last_right, seg_top + p2.y + lh),
                            ),
                            bg,
                        ));
                    }
                }
            }
        }

        y_acc += seg_h;
        seg_start = seg_end + 1;
    }

    quads
}

/// 普通行 `TextRun` 构建所需的字体与四层配色参数。
pub(in crate::editor_view) struct LiveLineRunStyle<'a> {
    pub(in crate::editor_view) font: &'a Font,
    pub(in crate::editor_view) italic_font: &'a Font,
    pub(in crate::editor_view) mono_font: &'a Font,
    pub(in crate::editor_view) base_color: Hsla,
    pub(in crate::editor_view) marker_color: Hsla,
    pub(in crate::editor_view) link_color: Hsla,
    pub(in crate::editor_view) subsup_color: Hsla,
    pub(in crate::editor_view) inline_code_bg: Hsla,
    pub(in crate::editor_view) highlight_bg: Hsla,
    pub(in crate::editor_view) caret_color: Hsla,
    pub(in crate::editor_view) find_highlight_bg: Hsla,
    pub(in crate::editor_view) active_find_highlight_bg: Hsla,
}

/// 将实时预览投影行按查找命中、当前激活查找与 IME 组合区间精确切分为 `TextRun`。
pub(in crate::editor_view) fn build_projected_line_runs(
    projected: &ProjectedLine,
    find_highlights: &[Range<usize>],
    active_find_range: Option<&Range<usize>>,
    marked_range: Option<&Range<usize>>,
    style: &LiveLineRunStyle<'_>,
) -> Vec<TextRun> {
    let text_len = projected.display_text.len();
    if text_len == 0 {
        return Vec::new();
    }
    let clamped_marked = marked_range.and_then(|mr| clamp_projected_buf_range(projected, mr));
    let clamped_active = active_find_range.and_then(|ar| clamp_projected_buf_range(projected, ar));
    let mut clamped_finds: SmallVec<[Range<usize>; 8]> = SmallVec::new();
    for fr in find_highlights {
        if let Some(cr) = clamp_projected_buf_range(projected, fr) {
            clamped_finds.push(cr);
        }
    }

    // 无任何查找命中且当前行无 IME 组合区间时直接复用原生切片，零堆分配。
    let split_runs_owned: Vec<zeroview_core::StyledRun>;
    let split_runs: &[zeroview_core::StyledRun] =
        if clamped_finds.is_empty() && clamped_active.is_none() && clamped_marked.is_none() {
            &projected.runs
        } else {
            let mut overlays: SmallVec<[Range<usize>; 8]> =
                SmallVec::with_capacity(clamped_finds.len() + 2);
            overlays.extend(clamped_finds.iter().cloned());
            if let Some(ar) = &clamped_active {
                overlays.push(ar.clone());
            }
            if let Some(mr) = &clamped_marked {
                overlays.push(mr.clone());
            }
            split_runs_owned = zeroview_core::split_styled_runs(&projected.runs, &overlays);
            &split_runs_owned
        };

    let mut runs = Vec::with_capacity(split_runs.len().max(1));
    for prun in split_runs {
        let len = prun.display_range.len();
        if len == 0 {
            continue;
        }
        let st: &InlineStyle = &prun.style;
        let mut font = if st.code {
            style.mono_font.clone()
        } else if st.math && st.math_latex.is_none() {
            let mut mf = math_serif_font();
            mf.style = FontStyle::Italic;
            mf
        } else {
            style.font.clone()
        };
        if st.bold && st.math_latex.is_none() {
            font.weight = FontWeight::BOLD;
        }
        if st.italic && !st.code && !st.math {
            font = style.italic_font.clone();
            if st.bold {
                font.weight = FontWeight::BOLD;
            }
        } else if st.italic && st.math_latex.is_none() {
            font.style = FontStyle::Italic;
        }
        // Unicode 缺字降级态（如中文 `<sup>注</sup>`、`<sub>说明</sub>`、含 `q`）：
        // 附加 OpenType `sups`/`subs` 特性（保留既有其他 features）并辅以柔和主题色区分。
        let is_degraded_subsup =
            (st.subscript || st.superscript) && !st.is_replaced && !st.is_marker;
        if is_degraded_subsup {
            let tag = if st.superscript { "sups" } else { "subs" };
            let mut feats = (*font.features.0).clone();
            if let Some((_, val)) = feats.iter_mut().find(|(t, _)| t == tag) {
                *val = 1;
            } else {
                feats.push((tag.to_string(), 1));
            }
            font.features = FontFeatures(Arc::new(feats));
        }
        let color = if st.is_marker {
            style.marker_color
        } else if st.link_url.is_some() || st.inline_image {
            style.link_color
        } else if is_degraded_subsup {
            style.subsup_color
        } else {
            style.base_color
        };
        let non_empty_buf = !prun.buffer_range.is_empty();
        // 普通 1:1 子 Run 已按边界切分，使用严格包含判定；折叠替换型 Run（如行内公式）未切分，放宽为区间相交。
        let matches_run = |r: &Range<usize>| -> bool {
            if st.is_replaced {
                prun.buffer_range.start < r.end && prun.buffer_range.end > r.start
            } else {
                prun.buffer_range.start >= r.start && prun.buffer_range.end <= r.end
            }
        };
        // 背景优先级：当前激活查找 > 普通查找 > 行内高亮 > 行内代码 > 行内图片芯片
        let is_active_find = non_empty_buf && clamped_active.as_ref().is_some_and(&matches_run);
        let has_find = non_empty_buf && clamped_finds.iter().any(&matches_run);
        let bg = if is_active_find {
            Some(style.active_find_highlight_bg)
        } else if has_find {
            Some(style.find_highlight_bg)
        } else if st.highlight {
            Some(style.highlight_bg)
        } else if st.code {
            Some(style.inline_code_bg)
        } else if st.inline_image && !st.is_marker {
            Some(style.inline_code_bg.opacity(0.75))
        } else {
            None
        };
        let is_marked = non_empty_buf
            && clamped_marked.as_ref().is_some_and(|mr| {
                prun.buffer_range.start >= mr.start && prun.buffer_range.end <= mr.end
            });
        let is_footnote_link = st
            .link_url
            .as_deref()
            .is_some_and(|u| u.starts_with("zeroview-footnote:"));
        let underline = if is_marked {
            Some(UnderlineStyle {
                thickness: px(1.5),
                color: Some(style.caret_color),
                wavy: false,
            })
        } else if st.link_url.is_some() && !is_footnote_link {
            Some(UnderlineStyle {
                thickness: px(1.0),
                color: Some(style.link_color),
                wavy: false,
            })
        } else if st.underline {
            Some(UnderlineStyle {
                thickness: px(1.0),
                color: Some(color),
                wavy: false,
            })
        } else {
            None
        };
        let strikethrough = if st.strikethrough {
            Some(StrikethroughStyle {
                thickness: px(1.2),
                color: None,
            })
        } else {
            None
        };
        runs.push(TextRun {
            len,
            font,
            color,
            background_color: bg,
            underline,
            strikethrough,
        });
    }

    if runs.is_empty() {
        runs.push(TextRun {
            len: text_len,
            font: style.font.clone(),
            color: style.base_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    runs
}

pub(in crate::editor_view) fn runs_signature(runs: &[TextRun]) -> u64 {
    let mut h = DefaultHasher::new();
    runs.len().hash(&mut h);
    for r in runs {
        r.len.hash(&mut h);
        r.font.family.as_ref().hash(&mut h);
        r.font.weight.0.to_bits().hash(&mut h);
        (r.font.style as u8).hash(&mut h);
        r.font.features.0.len().hash(&mut h);
        for (tag, value) in r.font.features.0.iter() {
            tag.hash(&mut h);
            value.hash(&mut h);
        }
        hash_hsla(r.color, &mut h);
        match r.background_color {
            Some(bg) => {
                1u8.hash(&mut h);
                hash_hsla(bg, &mut h);
            }
            None => 0u8.hash(&mut h),
        }
        match &r.underline {
            Some(u) => {
                1u8.hash(&mut h);
                f32::from(u.thickness).to_bits().hash(&mut h);
                if let Some(c) = u.color {
                    1u8.hash(&mut h);
                    hash_hsla(c, &mut h);
                } else {
                    0u8.hash(&mut h);
                }
            }
            None => 0u8.hash(&mut h),
        }
        r.strikethrough.is_some().hash(&mut h);
    }
    h.finish()
}

/// 构造单行排版元素 `LiveLineElement` 的参数规格，收口原有 11~13 参数的构造器重入问题。
pub(super) struct LiveLineSpec {
    pub line_index: usize,
    pub prefix_len: usize,
    pub hide_prefix: bool,
    pub inline_parse_rel: usize,
    pub font: Font,
    pub font_size: f32,
    pub base_color: Hsla,
    pub code_hl: Option<Vec<(Range<usize>, Hsla)>>,
    pub placeholder: Option<SharedString>,
    pub reveal_prefix_on_cursor: bool,
    pub reveal_inline_on_cursor: bool,
    pub force_source: bool,
}

impl LiveLineSpec {
    /// 构造默认实时预览正文行规格：关闭 `force_source` 与 `hide_prefix`，开启光标处展开行内标记。
    pub(super) fn plain(line_index: usize, font: Font, font_size: f32, base_color: Hsla) -> Self {
        Self {
            line_index,
            prefix_len: 0,
            hide_prefix: false,
            inline_parse_rel: 0,
            font,
            font_size,
            base_color,
            code_hl: None,
            placeholder: None,
            reveal_prefix_on_cursor: false,
            reveal_inline_on_cursor: true,
            force_source: false,
        }
    }

    /// 构造强制按原始源码文本排版的行规格（用于代码块、Frontmatter、Math/HTML/图片源码态与表格源码卡）。
    pub(super) fn raw(line_index: usize, font: Font, font_size: f32, base_color: Hsla) -> Self {
        Self {
            reveal_inline_on_cursor: false,
            force_source: true,
            ..Self::plain(line_index, font, font_size, base_color)
        }
    }

    /// 配置块级隐藏语法前缀（如标题 `# `、引用 `> `、列表 `- `），并从前缀之后开始解析行内格式。
    pub(super) fn with_hidden_prefix(mut self, prefix_len: usize) -> Self {
        self.prefix_len = prefix_len;
        self.hide_prefix = true;
        self.inline_parse_rel = prefix_len;
        self
    }

    /// 附加代码块单行语法高亮着色区间。
    pub(super) fn with_code_hl(mut self, code_hl: Option<Vec<(Range<usize>, Hsla)>>) -> Self {
        self.code_hl = code_hl;
        self
    }

    /// 附加空行占位提示文本。
    pub(super) fn with_placeholder(mut self, placeholder: Option<SharedString>) -> Self {
        self.placeholder = placeholder;
        self
    }
}

#[derive(Default)]
struct LiveLineShared {
    lines: SmallVec<[WrappedLine; 1]>,
    wrap_width: Option<Pixels>,
}

pub(in crate::editor_view) struct LiveLineElement {
    editor: Entity<MarkdownEditor>,
    line_index: usize,
    projected: ProjectedLine,
    selection_range: Range<usize>,
    marked_range: Option<Range<usize>>,
    caret_offset: usize,
    is_caret_line: bool,
    text_align: TextAlign,
    font_size: Pixels,
    pub(in crate::editor_view) line_height: Pixels,
    font: Font,
    /// 斜体显示的替代字体（原字族缺少斜体字面时换成带斜体的字族）。
    italic_font: Font,
    mono_font: Font,
    base_color: Hsla,
    marker_color: Hsla,
    link_color: Hsla,
    subsup_color: Hsla,
    inline_code_bg: Hsla,
    highlight_bg: Hsla,
    selection_bg: Hsla,
    caret_color: Hsla,
    muted_color: Hsla,
    find_highlight_bg: Hsla,
    active_find_highlight_bg: Hsla,
    code_syntax_highlights: Option<Vec<(Range<usize>, Hsla)>>,
    find_highlights: Vec<Range<usize>>,
    active_find_range: Option<Range<usize>>,
    placeholder: Option<SharedString>,
    records: Rc<RefCell<Vec<LineLayoutRecord>>>,
    shape_cache: Rc<RefCell<FifoMap<LiveShapeKey, CachedShapedLine>>>,
}

struct InlineMathBoxEntry {
    display_range: Range<usize>,
    math_box: LaidOutInlineMath,
}

struct PlacedInlineMath {
    x: Pixels,
    baseline_y: Pixels,
    math_box: LaidOutInlineMath,
}

pub(in crate::editor_view) struct LiveLineLayoutState {
    shared: Rc<RefCell<LiveLineShared>>,
    is_placeholder: bool,
    inline_math_boxes: Vec<InlineMathBoxEntry>,
    baseline_in_row: Pixels,
}

pub(in crate::editor_view) struct LiveLinePrepaintState {
    wrapped_lines: SmallVec<[WrappedLine; 1]>,
    selection_quads: Vec<PaintQuad>,
    caret_quad: Option<PaintQuad>,
    placed_inline_math: Vec<PlacedInlineMath>,
}

impl IntoElement for LiveLineElement {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl LiveLineElement {
    fn build_runs(&self, text: &str) -> Vec<TextRun> {
        if text.is_empty() {
            return Vec::new();
        }
        if let Some(hl) = &self.code_syntax_highlights {
            let marked_disp = self
                .marked_range
                .as_ref()
                .and_then(|mr| map_buf_range_to_display(&self.projected, mr));
            let active_find_disp = self
                .active_find_range
                .as_ref()
                .and_then(|ar| map_buf_range_to_display(&self.projected, ar));
            let mut find_disp: SmallVec<[Range<usize>; 8]> = SmallVec::new();
            for fr in &self.find_highlights {
                if let Some(dr) = map_buf_range_to_display(&self.projected, fr) {
                    find_disp.push(dr);
                }
            }
            let segments = split_code_line_highlight_runs(
                text.len(),
                hl,
                self.base_color,
                &find_disp,
                active_find_disp,
                marked_disp,
            );
            let mut runs = Vec::with_capacity(segments.len());
            for seg in segments {
                let bg = match seg.find_kind {
                    CodeFindHighlight::Active => Some(self.active_find_highlight_bg),
                    CodeFindHighlight::Match => Some(self.find_highlight_bg),
                    CodeFindHighlight::None => None,
                };
                runs.push(TextRun {
                    len: seg.range.len(),
                    font: self.mono_font.clone(),
                    color: seg.color,
                    background_color: bg,
                    underline: seg.is_marked.then(|| UnderlineStyle {
                        thickness: px(1.5),
                        color: Some(self.caret_color),
                        wavy: false,
                    }),
                    strikethrough: None,
                });
            }
            return runs;
        }

        let style = LiveLineRunStyle {
            font: &self.font,
            italic_font: &self.italic_font,
            mono_font: &self.mono_font,
            base_color: self.base_color,
            marker_color: self.marker_color,
            link_color: self.link_color,
            subsup_color: self.subsup_color,
            inline_code_bg: self.inline_code_bg,
            highlight_bg: self.highlight_bg,
            caret_color: self.caret_color,
            find_highlight_bg: self.find_highlight_bg,
            active_find_highlight_bg: self.active_find_highlight_bg,
        };
        build_projected_line_runs(
            &self.projected,
            &self.find_highlights,
            self.active_find_range.as_ref(),
            self.marked_range.as_ref(),
            &style,
        )
    }
}

impl Element for LiveLineElement {
    type RequestLayoutState = LiveLineLayoutState;
    type PrepaintState = LiveLinePrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.min_size.width = relative(0.).into();

        // 若本行存在需要二维盒模型排版的折叠态行内公式 `$...$`，先用 `math_render::layout_inline_math`
        // 精确度量各公式尺寸，并以等宽不间断空格 `\u{00A0}` 占位替换 `projected` 展示文本，
        // 保证折行不撕裂公式、选区高亮与光标命中与公式盒像素级对齐。
        let mut inline_math_boxes = Vec::new();
        let mut baseline_in_row = self.line_height * 0.5 + self.font_size * 0.30;
        let has_inline_math = self.code_syntax_highlights.is_none()
            && self
                .projected
                .runs
                .iter()
                .any(|r| r.style.math_latex.is_some());
        if has_inline_math {
            let ref_run = TextRun {
                len: "\u{00A0}".len(),
                font: self.font.clone(),
                color: self.base_color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let ref_line = window.text_system().shape_line(
                SharedString::from("\u{00A0}"),
                self.font_size,
                &[ref_run],
                None,
            );
            let nbsp_w = f32::from(ref_line.width)
                .max(f32::from(self.font_size) * 0.25)
                .max(2.0);
            let ref_ascent = if f32::from(ref_line.ascent) > 1.0 {
                ref_line.ascent
            } else {
                self.font_size * 0.80
            };
            let ref_descent = if f32::from(ref_line.descent) > 0.5 {
                ref_line.descent
            } else {
                self.font_size * 0.22
            };

            let mut math_items: Vec<(Range<usize>, String)> = Vec::new();
            for run in &self.projected.runs {
                if let Some(latex) = &run.style.math_latex
                    && !run.display_range.is_empty()
                {
                    math_items.push((run.display_range.clone(), latex.clone()));
                }
            }

            if !math_items.is_empty() {
                let math_fs = (f32::from(self.font_size) * 0.96).max(10.0);
                let mut laid_boxes = Vec::with_capacity(math_items.len());
                let mut replacements = Vec::with_capacity(math_items.len());
                let mut max_ascent = ref_ascent;
                let mut max_descent = ref_descent;

                for (old_range, latex) in math_items {
                    let mb = layout_inline_math(
                        &latex,
                        math_fs,
                        None,
                        self.base_color,
                        &self.font,
                        &self.mono_font,
                        window,
                    );
                    let slot_w = f32::from(mb.width()) + 6.0;
                    let nbsp_count = (slot_w / nbsp_w).ceil().clamp(1.0, 240.0) as usize;
                    max_ascent = max_ascent.max(mb.ascent());
                    max_descent = max_descent.max(mb.descent());
                    replacements.push((old_range, "\u{00A0}".repeat(nbsp_count)));
                    laid_boxes.push(mb);
                }

                let new_ranges = self.projected.replace_display_ranges(&replacements);
                for (new_r, math_box) in new_ranges.into_iter().zip(laid_boxes) {
                    inline_math_boxes.push(InlineMathBoxEntry {
                        display_range: new_r,
                        math_box,
                    });
                }

                // 按公式上下伸展高度按需温和抬高本行 `line_height`，保证分式/根号上下不裁切且与正文基线对齐。
                let text_box_h = ref_ascent + ref_descent;
                let need_top = (max_ascent + px(2.5) - ref_ascent).max(px(0.0)) * 2.0 + text_box_h;
                let need_bot =
                    (max_descent + px(2.5) - ref_descent).max(px(0.0)) * 2.0 + text_box_h;
                let max_lh = self.line_height * 2.6;
                self.line_height = self.line_height.max(need_top).max(need_bot).min(max_lh);
                baseline_in_row = (self.line_height - text_box_h) * 0.5 + ref_ascent;
            }
        }

        let (text, runs, is_placeholder) = if self.projected.display_text.is_empty() {
            if let Some(ph) = &self.placeholder {
                (
                    ph.clone(),
                    vec![TextRun {
                        len: ph.len(),
                        font: self.font.clone(),
                        color: self.muted_color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }],
                    true,
                )
            } else {
                (SharedString::from(""), Vec::new(), false)
            }
        } else {
            let t = SharedString::from(self.projected.display_text.clone());
            let r = self.build_runs(&self.projected.display_text);
            (t, r, false)
        };

        let line_height = self.line_height;
        let font_size = self.font_size;
        let shared = Rc::new(RefCell::new(LiveLineShared::default()));
        let shared_clone = shared.clone();
        let shape_cache = self.shape_cache.clone();
        let runs_sig = runs_signature(&runs);
        let mut text_hasher = DefaultHasher::new();
        text.as_ref().hash(&mut text_hasher);
        let text_hash = text_hasher.finish();

        let layout_id = window.request_measured_layout(
            style,
            move |known_dims, available, window, _| {
                // 跳过 Taffy 的零宽或 min-content 探测布局，避免在 1px 宽度下触发无意义的文本整形
                if known_dims.width.is_some_and(|w| w <= px(2.0))
                    || (known_dims.width.is_none()
                        && (available.width == AvailableSpace::MinContent
                            || matches!(available.width, AvailableSpace::Definite(w) if w <= px(2.0))))
                {
                    return size(px(1.0), line_height);
                }

                let wrap_width = known_dims
                    .width
                    .or(match available.width {
                        AvailableSpace::Definite(w) => Some(w),
                        _ => None,
                    })
                    .map(|w| w.max(px(1.0)));

                if text.is_empty() {
                    return size(wrap_width.unwrap_or(px(1.0)), line_height);
                }

                let wrap_width_q = wrap_width.map(|w| (f32::from(w) * 4.0).round() as u32);
                let cache_key = LiveShapeKey {
                    text_hash,
                    text_len: text.len(),
                    runs_sig,
                    runs_len: runs.len(),
                    font_size_bits: f32::from(font_size).to_bits(),
                    line_height_bits: f32::from(line_height).to_bits(),
                    wrap_width_q,
                };

                {
                    let cache = shape_cache.borrow();
                    if let Some(entry) = cache.get(&cache_key) {
                        let width_ok = match (entry.wrap_width, wrap_width) {
                            (Some(a), Some(b)) => (f32::from(a) - f32::from(b)).abs() <= 0.5,
                            (None, None) => true,
                            _ => false,
                        };
                        if width_ok
                            && entry.runs_sig == runs_sig
                            && entry.text.as_ref() == text.as_ref()
                        {
                            let mut guard = shared_clone.borrow_mut();
                            guard.lines = entry.lines.clone();
                            guard.wrap_width = wrap_width;
                            return entry.size;
                        }
                    }
                }

                let wrapped = window
                    .text_system()
                    .shape_text(text.clone(), font_size, &runs, wrap_width, None)
                    .unwrap_or_default();
                let final_h = wrapped_lines_total_height(&wrapped, line_height);
                let out_w = wrap_width.unwrap_or_else(|| {
                    wrapped
                        .iter()
                        .map(|wl| wl.size(line_height).width)
                        .fold(px(1.0), |acc, w| acc.max(w))
                });
                let out_sz = size(out_w, final_h);
                {
                    let mut cache = shape_cache.borrow_mut();
                    // 虚拟滚动下每帧只需为视口内的行做 shaping，FIFO 淘汰保证视口热行不被误清。
                    cache.insert(
                        cache_key,
                        CachedShapedLine {
                            text: text.clone(),
                            runs_sig,
                            wrap_width,
                            lines: wrapped.clone(),
                            size: out_sz,
                        },
                    );
                }
                {
                    let mut guard = shared_clone.borrow_mut();
                    guard.lines = wrapped;
                    guard.wrap_width = wrap_width;
                }
                out_sz
            },
        );

        (
            layout_id,
            LiveLineLayoutState {
                shared,
                is_placeholder,
                inline_math_boxes,
                baseline_in_row,
            },
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout_state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let target_w = bounds.size.width.max(px(1.0));
        let (mut wrapped_lines, cached_wrap_w) = {
            let mut guard = layout_state.shared.borrow_mut();
            (std::mem::take(&mut guard.lines), guard.wrap_width)
        };
        let width_matches =
            cached_wrap_w.is_some_and(|w| (f32::from(w) - f32::from(target_w)).abs() <= 0.5);
        if wrapped_lines.is_empty() || !width_matches {
            if layout_state.is_placeholder {
                if let Some(ph) = &self.placeholder {
                    let runs = vec![TextRun {
                        len: ph.len(),
                        font: self.font.clone(),
                        color: self.muted_color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }];
                    wrapped_lines = window
                        .text_system()
                        .shape_text(ph.clone(), self.font_size, &runs, Some(target_w), None)
                        .unwrap_or_default();
                }
            } else if !self.projected.display_text.is_empty() {
                let t = SharedString::from(self.projected.display_text.clone());
                let r = self.build_runs(&self.projected.display_text);
                wrapped_lines = window
                    .text_system()
                    .shape_text(t, self.font_size, &r, Some(target_w), None)
                    .unwrap_or_default();
            }
        }
        let focus_handle = self.editor.read(cx).focus_handle.clone();
        let is_focused = focus_handle.is_focused(window);

        self.records.borrow_mut().push(LineLayoutRecord {
            line_index: self.line_index,
            buffer_range: self.projected.buffer_range.clone(),
            projected: self.projected.clone(),
            bounds,
            line_height: self.line_height,
            wrapped_lines: wrapped_lines.clone(),
            text_align: self.text_align,
            atomic_block: false,
        });

        let mut selection_quads = Vec::new();
        let line_buf = &self.projected.buffer_range;
        if !self.selection_range.is_empty()
            && self.selection_range.start <= line_buf.end
            && self.selection_range.end >= line_buf.start
        {
            let sel_s = self.selection_range.start.max(line_buf.start);
            let sel_e = self.selection_range.end.min(line_buf.end);
            let ds = self.projected.buffer_to_display(sel_s);
            let de = self.projected.buffer_to_display(sel_e);
            let extends_past_eol = self.selection_range.end > line_buf.end;
            selection_quads = wrapped_lines_selection_quads_aligned(
                &wrapped_lines,
                ds..de,
                extends_past_eol,
                bounds,
                self.line_height,
                self.text_align,
                self.selection_bg,
            );
        }

        let caret_quad = if self.is_caret_line && is_focused && self.selection_range.is_empty() {
            let disp = self.projected.buffer_to_display(self.caret_offset);
            let pos = if !layout_state.is_placeholder {
                wrapped_lines_position_for_index(&wrapped_lines, disp, self.line_height)
                    .unwrap_or_default()
            } else {
                Point::default()
            };
            Some(fill(
                Bounds::new(
                    point(bounds.left() + pos.x, bounds.top() + pos.y + px(2.0)),
                    size(px(2.0), (self.line_height - px(4.0)).max(px(12.0))),
                ),
                self.caret_color,
            ))
        } else {
            None
        };

        let mut placed_inline_math = Vec::with_capacity(layout_state.inline_math_boxes.len());
        if !layout_state.inline_math_boxes.is_empty() && !layout_state.is_placeholder {
            let align_width = bounds.size.width;
            for entry in layout_state.inline_math_boxes.drain(..) {
                if let Some((local_x, local_row_y, slot_w)) = wrapped_lines_span_box_aligned(
                    &wrapped_lines,
                    entry.display_range,
                    self.line_height,
                    self.text_align,
                    align_width,
                ) {
                    let center_pad = ((slot_w - entry.math_box.width()) * 0.5).max(px(0.0));
                    placed_inline_math.push(PlacedInlineMath {
                        x: bounds.left() + local_x + center_pad,
                        baseline_y: bounds.top() + local_row_y + layout_state.baseline_in_row,
                        math_box: entry.math_box,
                    });
                }
            }
        }

        LiveLinePrepaintState {
            wrapped_lines,
            selection_quads,
            caret_quad,
            placed_inline_math,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.is_caret_line {
            let focus_handle = self.editor.read(cx).focus_handle.clone();
            window.handle_input(
                &focus_handle,
                ElementInputHandler::new(bounds, self.editor.clone()),
                cx,
            );
        }

        let mut origin = bounds.origin;
        for wl in &prepaint.wrapped_lines {
            let _ = wl.paint_background(
                origin,
                self.line_height,
                self.text_align,
                Some(bounds),
                window,
                cx,
            );
            origin.y += wl.size(self.line_height).height;
        }

        // 选区半透明底色叠在行内代码/高亮背景之上、字形之下，避免选区被行内背景完全遮住。
        for quad in prepaint.selection_quads.drain(..) {
            window.paint_quad(quad);
        }

        let mut origin = bounds.origin;
        for wl in &prepaint.wrapped_lines {
            let _ = wl.paint(
                origin,
                self.line_height,
                self.text_align,
                Some(bounds),
                window,
                cx,
            );
            origin.y += wl.size(self.line_height).height;
        }

        // 在正文与选区高亮之上绘制嵌入式二维行内公式，使选区半透明底色自然透出。
        for placed in &prepaint.placed_inline_math {
            placed
                .math_box
                .paint(placed.x, placed.baseline_y, window, cx);
        }

        if let Some(caret) = prepaint.caret_quad.take() {
            window.paint_quad(caret);
        }
    }
}

impl MarkdownEditor {
    /// 基于 `LiveLineSpec` 构造单行排版元素，统一注入选区、IME 组合、查找高亮与行排版缓存。
    pub(in crate::editor_view) fn make_live_line(
        &self,
        spec: LiveLineSpec,
        cx: &Context<Self>,
    ) -> LiveLineElement {
        let line_range = self.doc.buffer.line_byte_range(spec.line_index);
        let line_text = self.doc.buffer.line_text(spec.line_index);
        let source_mode = spec.force_source || self.doc.view_mode == ViewMode::Source;
        let projected = ProjectedLine::project_with_context(
            &line_text,
            line_range.start,
            &self.doc.selection,
            LineProjectionOpts {
                prefix_marker_len: spec.prefix_len,
                hide_prefix_when_inactive: spec.hide_prefix,
                source_mode,
                inline_parse_start_rel: spec.inline_parse_rel,
                reveal_prefix_on_cursor: spec.reveal_prefix_on_cursor,
                reveal_inline_on_cursor: spec.reveal_inline_on_cursor,
            },
            (!self.doc.link_defs.is_empty()).then_some(&self.doc.link_defs),
            (!self.doc.footnote_ordinals.is_empty()).then_some(&self.doc.footnote_ordinals),
        );
        let caret_offset = self.doc.cursor_byte();
        let is_caret_line = self.doc.cursor_line() == spec.line_index;
        // 异步查找 60ms 窗口期内 `find_matches` 可能暂时滞后于最新编辑，必须钳位到合法 UTF-8 字符边界。
        let clamp_match_to_line = |range: &Range<usize>| -> Option<Range<usize>> {
            let s = self
                .doc
                .buffer
                .clamp_byte_to_char_boundary(range.start.max(line_range.start));
            let e = self
                .doc
                .buffer
                .clamp_byte_to_char_boundary(range.end.min(line_range.end));
            (s < e).then_some(s..e)
        };
        let find_highlights = if self.find.matches().is_empty() {
            Vec::new()
        } else {
            let matches = self.find.matches();
            let start_ix = matches.partition_point(|m| m.range.end <= line_range.start);
            let mut hits = Vec::new();
            for m in &matches[start_ix..] {
                if m.range.start >= line_range.end {
                    break;
                }
                if let Some(clamped) = clamp_match_to_line(&m.range) {
                    hits.push(clamped);
                }
            }
            hits
        };
        let active_find_range = self
            .find
            .active_idx()
            .and_then(|i| self.find.matches().get(i))
            .and_then(|m| clamp_match_to_line(&m.range));
        let italic_font = self.italic_for_font(&spec.font, cx);

        LiveLineElement {
            editor: cx.entity(),
            line_index: spec.line_index,
            projected,
            selection_range: self.doc.selection.range(),
            marked_range: self.marked_range.clone(),
            caret_offset,
            is_caret_line,
            text_align: TextAlign::Left,
            font_size: px(spec.font_size),
            line_height: px(spec.font_size * self.config.line_height),
            italic_font,
            font: spec.font,
            mono_font: self.mono_font(),
            base_color: spec.base_color,
            marker_color: self.theme.colors.syntax_marker.gpui(),
            link_color: self.theme.colors.link.gpui(),
            subsup_color: self.theme.colors.quote_text.gpui(),
            inline_code_bg: self.theme.colors.code_inline_bg.gpui(),
            highlight_bg: self.theme.colors.highlight_bg.gpui(),
            selection_bg: self.theme.colors.selection_bg.gpui(),
            caret_color: self.theme.colors.accent.gpui(),
            muted_color: self.theme.colors.text_muted.gpui(),
            find_highlight_bg: self.theme.colors.highlight_bg.gpui(),
            active_find_highlight_bg: self.theme.colors.accent.gpui().opacity(0.36),
            code_syntax_highlights: spec.code_hl,
            find_highlights,
            active_find_range,
            placeholder: spec.placeholder,
            records: self.cache.line_records.clone(),
            shape_cache: self.cache.live_shape_cache.clone(),
        }
    }

    /// 构造表格单元格专用的 `LiveLineElement`：按单元格源码字节切片投影渲染并注册二维布局记录，
    /// 支持跨单元格、跨块无缝拖选、精确查找高亮与居中/右对齐选区贴合。
    #[allow(clippy::too_many_arguments)]
    pub(in crate::editor_view) fn make_live_cell_line(
        &self,
        line_index: usize,
        cell_range: Range<usize>,
        font: Font,
        italic_font: Font,
        font_size: f32,
        line_height_mult: f32,
        base_color: Hsla,
        text_align: TextAlign,
        cx: &Context<Self>,
    ) -> LiveLineElement {
        let clamped_s = self
            .doc
            .buffer
            .clamp_byte_to_char_boundary(cell_range.start);
        let clamped_e = self
            .doc
            .buffer
            .clamp_byte_to_char_boundary(cell_range.end.max(clamped_s));
        let slice_range = clamped_s..clamped_e;
        let cell_text = self.doc.buffer.slice_string(slice_range.clone());
        let projected = ProjectedLine::project_with_context(
            &cell_text,
            slice_range.start,
            &self.doc.selection,
            LineProjectionOpts {
                prefix_marker_len: 0,
                hide_prefix_when_inactive: false,
                source_mode: false,
                inline_parse_start_rel: 0,
                reveal_prefix_on_cursor: false,
                reveal_inline_on_cursor: false,
            },
            (!self.doc.link_defs.is_empty()).then_some(&self.doc.link_defs),
            (!self.doc.footnote_ordinals.is_empty()).then_some(&self.doc.footnote_ordinals),
        );
        let clamp_match_to_cell = |range: &Range<usize>| -> Option<Range<usize>> {
            let s = self
                .doc
                .buffer
                .clamp_byte_to_char_boundary(range.start.max(slice_range.start));
            let e = self
                .doc
                .buffer
                .clamp_byte_to_char_boundary(range.end.min(slice_range.end));
            (s < e).then_some(s..e)
        };
        let find_highlights = if self.find.matches().is_empty() || slice_range.is_empty() {
            Vec::new()
        } else {
            let matches = self.find.matches();
            let start_ix = matches.partition_point(|m| m.range.end <= slice_range.start);
            let mut hits = Vec::new();
            for m in &matches[start_ix..] {
                if m.range.start >= slice_range.end {
                    break;
                }
                if let Some(clamped) = clamp_match_to_cell(&m.range) {
                    hits.push(clamped);
                }
            }
            hits
        };
        let active_find_range = self
            .find
            .active_idx()
            .and_then(|i| self.find.matches().get(i))
            .and_then(|m| clamp_match_to_cell(&m.range));

        LiveLineElement {
            editor: cx.entity(),
            line_index,
            projected,
            selection_range: self.doc.selection.range(),
            marked_range: None,
            caret_offset: 0,
            is_caret_line: false,
            text_align,
            font_size: px(font_size),
            line_height: px(font_size * line_height_mult),
            italic_font,
            font,
            mono_font: self.mono_font(),
            base_color,
            marker_color: self.theme.colors.syntax_marker.gpui(),
            link_color: self.theme.colors.link.gpui(),
            subsup_color: self.theme.colors.quote_text.gpui(),
            inline_code_bg: self.theme.colors.code_inline_bg.gpui(),
            highlight_bg: self.theme.colors.highlight_bg.gpui(),
            selection_bg: self.theme.colors.selection_bg.gpui(),
            caret_color: self.theme.colors.accent.gpui(),
            muted_color: self.theme.colors.text_muted.gpui(),
            find_highlight_bg: self.theme.colors.highlight_bg.gpui(),
            active_find_highlight_bg: self.theme.colors.accent.gpui().opacity(0.36),
            code_syntax_highlights: None,
            find_highlights,
            active_find_range,
            placeholder: None,
            records: self.cache.line_records.clone(),
            shape_cache: self.cache.live_shape_cache.clone(),
        }
    }

    /// 构造零布局占位的原子块选区探针（覆盖父级 `relative()` 容器）：
    /// - prepaint 阶段把块的屏幕边界与缓冲区间注册为 `atomic_block` 命中记录，使跨图片/数学/分割线/Frontmatter/HTML 拖选无缝衔接；
    /// - 当选区覆盖该块时，在块内容之上叠加半透明选区底色与柔和描边，提供清晰视觉选中反馈。
    pub(in crate::editor_view) fn block_selection_probe(
        &self,
        line_index: usize,
        buffer_range: Range<usize>,
        corner_radius: f32,
        paint_overlay_when_selected: bool,
    ) -> BlockSelectionProbe {
        let sel = self.doc.selection.range();
        let selected = paint_overlay_when_selected
            && !sel.is_empty()
            && !buffer_range.is_empty()
            && sel.start < buffer_range.end
            && sel.end > buffer_range.start;
        BlockSelectionProbe {
            line_index,
            buffer_range,
            selected,
            selection_bg: self.theme.colors.selection_bg.gpui(),
            accent_border: self.theme.colors.accent.gpui().opacity(0.6),
            corner_radius: px(corner_radius),
            records: self.cache.line_records.clone(),
        }
    }
}

/// 原子视觉块的零布局选区探针与半透明选中覆盖层。
pub(in crate::editor_view) struct BlockSelectionProbe {
    line_index: usize,
    buffer_range: Range<usize>,
    selected: bool,
    selection_bg: Hsla,
    accent_border: Hsla,
    corner_radius: Pixels,
    records: Rc<RefCell<Vec<LineLayoutRecord>>>,
}

impl IntoElement for BlockSelectionProbe {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for BlockSelectionProbe {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style {
            position: Position::Absolute,
            ..Default::default()
        };
        style.inset.top = px(0.0).into();
        style.inset.bottom = px(0.0).into();
        style.inset.left = px(0.0).into();
        style.inset.right = px(0.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Window,
        _: &mut App,
    ) -> Self::PrepaintState {
        if f32::from(bounds.size.width) > 0.5 && f32::from(bounds.size.height) > 0.5 {
            self.records.borrow_mut().push(LineLayoutRecord {
                line_index: self.line_index,
                buffer_range: self.buffer_range.clone(),
                projected: ProjectedLine::empty_atomic(self.buffer_range.clone()),
                bounds,
                line_height: bounds.size.height.max(px(16.0)),
                wrapped_lines: SmallVec::new(),
                text_align: TextAlign::Left,
                atomic_block: true,
            });
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        _: &mut App,
    ) {
        if self.selected
            && f32::from(bounds.size.width) > 0.5
            && f32::from(bounds.size.height) > 0.5
        {
            window.paint_quad(gpui::quad(
                bounds,
                self.corner_radius,
                self.selection_bg,
                px(1.5),
                self.accent_border,
                BorderStyle::Solid,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LiveLineSpec;

    #[test]
    fn live_line_spec_plain_defaults_match_live_preview_contract() {
        let spec = LiveLineSpec::plain(3, gpui::font("PingFang SC"), 16.0, gpui::black());
        assert_eq!(spec.line_index, 3);
        assert_eq!(spec.prefix_len, 0);
        assert!(!spec.hide_prefix);
        assert_eq!(spec.inline_parse_rel, 0);
        assert!(!spec.reveal_prefix_on_cursor);
        assert!(spec.reveal_inline_on_cursor);
        assert!(!spec.force_source);
        assert!(spec.code_hl.is_none());
        assert!(spec.placeholder.is_none());
    }

    #[test]
    fn live_line_spec_raw_and_chained_modifiers_override_fields() {
        let hl = vec![(0..3, gpui::red())];
        let spec = LiveLineSpec::raw(5, gpui::font("Menlo"), 14.0, gpui::white())
            .with_code_hl(Some(hl.clone()))
            .with_placeholder(Some("空代码块".into()));
        assert_eq!(spec.line_index, 5);
        assert!(spec.force_source);
        assert!(!spec.reveal_inline_on_cursor);
        assert!(!spec.hide_prefix);
        assert_eq!(spec.code_hl, Some(hl));
        assert_eq!(spec.placeholder, Some(gpui::SharedString::from("空代码块")));

        let prefixed = LiveLineSpec::plain(2, gpui::font("PingFang SC"), 18.0, gpui::black())
            .with_hidden_prefix(3);
        assert_eq!(prefixed.prefix_len, 3);
        assert!(prefixed.hide_prefix);
        assert_eq!(prefixed.inline_parse_rel, 3);
        assert!(!prefixed.force_source);
        assert!(prefixed.reveal_inline_on_cursor);
    }
}
