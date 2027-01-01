//! GFM 表格数据结构、布局探针、单元格编辑/导航、行列增删、拖拽排序与双视图渲染。

use super::blocks::media::{
    InlineImageSpec, compute_inline_strip_img_size, extract_inline_images_from_line_with_refs,
};
use super::live_line::LiveLineSpec;
use super::state::RenderPendingJobs;
use super::{
    DocumentChangeMeta, EditorEvent, MarkdownEditor, compute_inner_row_window,
    line_has_inline_image_hint,
};
use crate::design_tokens::{icon, radius};
use crate::html_render::{render_inline_markup_text_with_refs, split_table_cell_br_lines};
use crate::icons::{UiIcon, ui_icon};
use crate::image_fast::{
    LocalImageState, PreviewImageSource, RemoteOrDataImageState, fast_local_img, is_raw_svg_markup,
    resolve_cached_inline_svg, resolve_cached_local_image, resolve_cached_remote_or_data_image,
    summarize_data_uri,
};
use crate::table_scroll::{
    HScrollbarVisual, HorizontalScrollbarGeometry, StickyTableBarPlacement, TableHScrollDrag,
    TableScrollKey, render_table_hscrollbar_strip,
};
use crate::theme_ext::{RgbaExt, ScrollAxisExt};
use gpui::{
    App, Bounds, BoxShadow, ClickEvent, Context, CursorStyle, Element, ElementId, Font, FontWeight,
    GlobalElementId, Hsla, InspectorElementId, InteractiveElement, IntoElement, LayoutId,
    MouseButton, MouseDownEvent, Pixels, Point, RenderImage, SharedString, Style, TextAlign,
    Window, div, hsla, point, prelude::*, px, relative,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use unicode_width::UnicodeWidthStr;
use zeroview_core::{
    BlockKind, Document, HtmlAlign, InlineSpanKind, MarkdownBlock, Selection, TableAlign,
    TableModel, ViewMode, parse_inline_spans, split_table_row_ranges,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActiveTableCell {
    pub block_ix: usize,
    pub is_header: bool,
    pub row_ix: usize,
    pub col_ix: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActiveTableSource {
    pub start_line: usize,
    pub end_line: usize,
    pub known_total_lines: usize,
}

/// 表格拖动的方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableDragAxis {
    Row,
    Col,
}

/// 正在拖动的表格行/列：`from` 是原下标，`target` 是松手后的最终下标。
#[derive(Clone, Debug)]
pub struct TableDrag {
    pub block_ix: usize,
    pub axis: TableDragAxis,
    pub from: usize,
    pub target: usize,
    /// 按下时的指针位置。
    pub(in crate::editor_view) press: Point<Pixels>,
    /// 最近一次指针位置。
    pub(in crate::editor_view) pointer: Point<Pixels>,
    /// 被拖行高（行）/ 被拖列宽（列）。
    pub(in crate::editor_view) extent: f32,
    /// 拖动开始时各槽位的位置与厚度快照（行：top/height，列：left/width）。
    pub(in crate::editor_view) slots: Vec<(f32, f32)>,
    /// 被拖元素换到末尾后的自然槽位（行：top，列：left）。
    pub(in crate::editor_view) end_slot: f32,
    /// 其余行/列的让位位移，逐帧缓动到目标值。
    pub(in crate::editor_view) shifts: Vec<f32>,
}

impl TableDrag {
    /// 被拖元素当前的视觉偏移（相对它换到末尾后的自然槽位）。
    pub(in crate::editor_view) fn drag_offset(&self) -> f32 {
        let Some(&(start, _)) = self.slots.get(self.from) else {
            return 0.0;
        };
        let (table_start, table_end) = match self.slots.first().zip(self.slots.last()) {
            Some((&(first, _), &(last, last_thick))) => (first, last + last_thick),
            None => return 0.0,
        };
        // 指针位移限制在表格首尾之间，避免幽灵元素飞出去。
        let mut delta = match self.axis {
            TableDragAxis::Row => f32::from(self.pointer.y) - f32::from(self.press.y),
            TableDragAxis::Col => f32::from(self.pointer.x) - f32::from(self.press.x),
        };
        let lo = table_start - start;
        // 量到的布局异常时（上下界反了）clamp 会 panic，保底夹一下。
        let hi = (table_end - start - self.extent).max(lo);
        delta = delta.clamp(lo, hi);
        (start + delta) - self.end_slot
    }
}

/// 松手后的过渡：让被拖行/列从指针位置滑回目标槽位，不要一下子跳过去。
#[derive(Clone, Copy, Debug)]
pub(in crate::editor_view) struct TableSettle {
    pub(in crate::editor_view) block_ix: usize,
    pub(in crate::editor_view) axis: TableDragAxis,
    /// 松手后的最终下标（取消拖动时就是原下标）。
    pub(in crate::editor_view) ix: usize,
    /// 相对最终槽位的剩余位移，逐帧衰减到 0。
    pub(in crate::editor_view) offset: f32,
}

/// 表格行/列的实测布局（窗口坐标，上一帧由探针写入）。
#[derive(Clone, Debug, Default)]
pub(in crate::editor_view) struct TableLayoutInfo {
    row_tops: Vec<f32>,
    row_heights: Vec<f32>,
    col_lefts: Vec<f32>,
    col_widths: Vec<f32>,
}

impl TableLayoutInfo {
    /// 行槽位（top, height）：相邻行的 top 差就是含分隔线的整行高度。
    fn row_slots(&self, count: usize) -> Vec<(f32, f32)> {
        (0..count.min(self.row_tops.len()))
            .map(|i| {
                let top = self.row_tops[i];
                let height = if i + 1 < self.row_tops.len() && i + 1 < count {
                    self.row_tops[i + 1] - top
                } else {
                    self.row_heights[i]
                };
                (top, height.max(1.0))
            })
            .collect()
    }

    /// 列槽位（left, width）：单元格内容区两侧还有内边距与分隔线，
    /// 用相邻探针之间的空隙补回来，得到整列占位。
    fn col_slots(&self, count: usize) -> Vec<(f32, f32)> {
        let n = count.min(self.col_lefts.len());
        let mut half_gap = 12.0_f32;
        if let (Some(&l0), Some(&w0), Some(&l1)) = (
            self.col_lefts.first(),
            self.col_widths.first(),
            self.col_lefts.get(1),
        ) {
            let gap = l1 - (l0 + w0);
            if gap > 0.0 {
                half_gap = gap / 2.0;
            }
        }
        (0..n)
            .map(|i| {
                (
                    self.col_lefts[i] - half_gap,
                    (self.col_widths[i] + half_gap * 2.0).max(1.0),
                )
            })
            .collect()
    }
}

/// 探针种类：记录行/列的实测位置。
#[derive(Clone, Copy, Debug)]
pub(in crate::editor_view) enum ProbeKind {
    Row,
    Col,
}

/// 零尺寸探针元素：在 prepaint 时把自身布局位置写进 `TableLayoutInfo`，
/// 供表格拖动计算行高、列宽与落点（GPUI 没有可直接查询子元素 bounds 的 API）。
pub(in crate::editor_view) struct SlotProbe {
    store: Rc<RefCell<HashMap<usize, TableLayoutInfo>>>,
    block_ix: usize,
    kind: ProbeKind,
    ix: usize,
}

impl Element for SlotProbe {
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
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        match self.kind {
            // 行探针只占 0 宽，靠 flex 交叉轴拉伸拿到整行高度。
            ProbeKind::Row => style.size.width = px(0.0).into(),
            // 列探针只占 0 高，靠拉伸拿到单元格内容宽度。
            ProbeKind::Col => style.size.height = px(0.0).into(),
        }
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
        let mut store = self.store.borrow_mut();
        let info = store.entry(self.block_ix).or_default();
        match self.kind {
            ProbeKind::Row => {
                if info.row_tops.len() <= self.ix {
                    info.row_tops.resize(self.ix + 1, 0.0);
                    info.row_heights.resize(self.ix + 1, 0.0);
                }
                info.row_tops[self.ix] = f32::from(bounds.origin.y);
                info.row_heights[self.ix] = f32::from(bounds.size.height);
            }
            ProbeKind::Col => {
                if info.col_lefts.len() <= self.ix {
                    info.col_lefts.resize(self.ix + 1, 0.0);
                    info.col_widths.resize(self.ix + 1, 0.0);
                }
                info.col_lefts[self.ix] = f32::from(bounds.origin.x);
                info.col_widths[self.ix] = f32::from(bounds.size.width);
            }
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}

impl IntoElement for SlotProbe {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

/// 提取表格单元格 Markdown 文本中的第一个可点击超链接地址：
/// 逐段按 `<br>` 拆分后复用 `parse_inline_spans`，仅匹配 `InlineSpanKind::Link` 且 `url` 非空的项，
/// 避免误把图片 `![alt](pic.png)` 判为链接，并自动跳过行内代码同时支持 `[![](badge.png)](url)` 与 `[](url)`。
pub(in crate::editor_view) fn first_link_in_markdown_cell(raw: &str) -> Option<String> {
    if raw.trim().is_empty() {
        return None;
    }
    for seg in split_table_cell_br_lines(raw) {
        for span in parse_inline_spans(seg, 0) {
            if span.kind == InlineSpanKind::Link
                && let Some(url) = span.url
            {
                let trimmed = url.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

/// 无头文档级表格操作：在指定单元格上方或下方插入空行（拒绝在表头上方插行）。
pub(in crate::editor_view) fn doc_table_insert_row_relative(
    doc: &mut Document,
    cell: ActiveTableCell,
    below: bool,
) -> bool {
    if doc.is_loading_full || (cell.is_header && !below) {
        return false;
    }
    let Some(BlockKind::Table { mut model, .. }) =
        doc.blocks.get(cell.block_ix).map(|b| b.kind.clone())
    else {
        return false;
    };
    let idx = if cell.is_header {
        0
    } else if below {
        (cell.row_ix + 1).min(model.rows.len())
    } else {
        cell.row_ix.min(model.rows.len())
    };
    model.insert_row(idx);
    doc.update_table_block(cell.block_ix, &model)
}

/// 无头文档级表格操作：删除指定数据行（拒绝删除表头或越界行）。
pub(in crate::editor_view) fn doc_table_delete_row_at(
    doc: &mut Document,
    cell: ActiveTableCell,
) -> bool {
    if doc.is_loading_full || cell.is_header {
        return false;
    }
    let Some(BlockKind::Table { mut model, .. }) =
        doc.blocks.get(cell.block_ix).map(|b| b.kind.clone())
    else {
        return false;
    };
    if cell.row_ix >= model.rows.len() {
        return false;
    }
    model.remove_row(cell.row_ix);
    doc.update_table_block(cell.block_ix, &model)
}

/// 无头文档级表格操作：在指定单元格左侧或右侧插入空列。
pub(in crate::editor_view) fn doc_table_insert_col_relative(
    doc: &mut Document,
    cell: ActiveTableCell,
    right: bool,
) -> bool {
    if doc.is_loading_full {
        return false;
    }
    let Some(BlockKind::Table { mut model, .. }) =
        doc.blocks.get(cell.block_ix).map(|b| b.kind.clone())
    else {
        return false;
    };
    let cols = model.col_count();
    if cols == 0 {
        return false;
    }
    let idx = if right {
        (cell.col_ix + 1).min(cols)
    } else {
        cell.col_ix.min(cols)
    };
    model.insert_col(idx);
    doc.update_table_block(cell.block_ix, &model)
}

/// 无头文档级表格操作：删除指定列（单列表格或越界列直接拒绝，防止破坏 Markdown 表格结构）。
pub(in crate::editor_view) fn doc_table_delete_col_at(
    doc: &mut Document,
    cell: ActiveTableCell,
) -> bool {
    if doc.is_loading_full {
        return false;
    }
    let Some(BlockKind::Table { mut model, .. }) =
        doc.blocks.get(cell.block_ix).map(|b| b.kind.clone())
    else {
        return false;
    };
    let cols = model.col_count();
    if cols <= 1 || cell.col_ix >= cols {
        return false;
    }
    model.remove_col(cell.col_ix);
    doc.update_table_block(cell.block_ix, &model)
}

pub(in crate::editor_view) fn table_row_line_index(
    block: &MarkdownBlock,
    cell: ActiveTableCell,
) -> usize {
    if cell.is_header {
        block.line_range.start
    } else {
        (block.line_range.start + 2 + cell.row_ix).min(block.line_range.end.saturating_sub(1))
    }
}

pub(in crate::editor_view) fn table_cell_fraction(
    block: &MarkdownBlock,
    cell: ActiveTableCell,
) -> f32 {
    let total_visual = match &block.kind {
        BlockKind::Table { model, .. } => (model.rows.len() + 1).max(1),
        _ => block.line_range.len().max(1),
    };
    let visual_ix = if cell.is_header { 0 } else { cell.row_ix + 1 };
    (visual_ix as f32 / total_visual as f32).clamp(0.0, 1.0)
}

/// 单个 Markdown 表格超过该数据行数时启用块内行虚拟化与列宽抽样估算。
const TABLE_VIRTUAL_ROW_THRESHOLD: usize = 80;
const TABLE_WIDTH_SAMPLE_ROWS: usize = 64;

/// 将 Markdown 表格单元格文本转换为编辑框多行文本：
/// 复用行内代码跨度跳过逻辑，仅将行内代码外的 `<br>` / `<br/>` / `<br />`（大小写不敏感）还原为 `\n`，
/// 并按反斜杠奇偶对称反转义竖线（仅 `|` 前有奇数个连续 `\` 时去掉最后 1 个 `\`）。
pub(in crate::editor_view) fn table_cell_markdown_to_edit_text(md: &str) -> String {
    let joined = split_table_cell_br_lines(md).join("\n");
    let mut out = String::with_capacity(joined.len());
    let mut backslashes = 0usize;
    for ch in joined.chars() {
        match ch {
            '\\' => {
                out.push('\\');
                backslashes += 1;
            }
            '|' => {
                if !backslashes.is_multiple_of(2) {
                    out.pop();
                }
                out.push('|');
                backslashes = 0;
            }
            other => {
                out.push(other);
                backslashes = 0;
            }
        }
    }
    out
}

/// 将单元格原始 Markdown 内的字节偏移 `md_byte` 映射为 `table_cell_markdown_to_edit_text`
/// 对应编辑字符串中的字节偏移（精确处理行内代码外 `<br>` → `\n` 与 `\|` → `|` 反转义）。
pub(in crate::editor_view) fn map_cell_markdown_offset_to_edit_offset(
    md: &str,
    md_byte: usize,
) -> usize {
    let mut target = md_byte.min(md.len());
    while target > 0 && !md.is_char_boundary(target) {
        target -= 1;
    }
    let segments = split_table_cell_br_lines(md);
    let base_ptr = md.as_ptr() as usize;
    let mut edit_len = 0usize;

    let unescaped_prefix_len = |seg: &str, limit_bytes: usize| -> usize {
        let mut out_len = 0usize;
        let mut backslashes = 0usize;
        for (i, ch) in seg.char_indices() {
            if i >= limit_bytes {
                break;
            }
            match ch {
                '\\' => {
                    out_len += 1;
                    backslashes += 1;
                }
                '|' => {
                    if !backslashes.is_multiple_of(2) {
                        out_len = out_len.saturating_sub(1);
                    }
                    out_len += 1;
                    backslashes = 0;
                }
                other => {
                    out_len += other.len_utf8();
                    backslashes = 0;
                }
            }
        }
        out_len
    };

    for (seg_ix, seg) in segments.iter().enumerate() {
        let seg_start = seg.as_ptr() as usize - base_ptr;
        let seg_end = seg_start + seg.len();
        if seg_ix > 0 {
            if target < seg_start {
                return edit_len;
            }
            edit_len += 1; // '\n'
            if target == seg_start {
                return edit_len;
            }
        }
        if target <= seg_end {
            let rel = target.saturating_sub(seg_start);
            return edit_len + unescaped_prefix_len(seg, rel);
        }
        edit_len += unescaped_prefix_len(seg, seg.len());
    }
    edit_len
}

/// 当非空选区完全落在可视化 GFM 表格内部（未覆盖整张表）且跨越了 `|` 分隔符或行边界时，
/// 仅清空被选中的单元格文本切片而保留所有竖线分隔符与 `|---|---|` 对齐行（单步可撤销）；
/// 返回 `true` 表示已执行安全清格，返回 `false` 表示应交由常规文本删除路径处理。
pub(in crate::editor_view) fn try_clear_table_selection_safely(doc: &mut Document) -> bool {
    if doc.view_mode != ViewMode::LivePreview || doc.selection.is_collapsed() {
        return false;
    }
    let sel = doc
        .buffer
        .clamp_range_to_char_boundary(doc.selection.range());
    if sel.is_empty() {
        return false;
    }
    let Some(block_ix) = doc.blocks.iter().position(|b| {
        matches!(b.kind, BlockKind::Table { .. })
            && sel.start >= b.range.start
            && sel.end <= b.range.end
    }) else {
        return false;
    };
    let block = doc.blocks[block_ix].clone();
    // 选中整张表时交给常规删除以删除整张表格。
    if sel.start <= block.range.start && sel.end >= block.range.end {
        return false;
    }
    let selected_slice = doc.buffer.slice_string(sel.clone());
    if !selected_slice.contains('|') && !selected_slice.contains('\n') {
        return false;
    }

    let sep_line = block.line_range.start + 1;
    let mut clear_ranges: Vec<Range<usize>> = Vec::new();
    for li in block.line_range.clone() {
        if li == sep_line || li >= doc.buffer.len_lines() {
            continue;
        }
        let line_start = doc.buffer.line_byte_range(li).start;
        let line_text = doc.buffer.line_text(li);
        let Some(cell_ranges) = split_table_row_ranges(&line_text, line_start) else {
            continue;
        };
        for cr in cell_ranges {
            let s = cr.start.max(sel.start);
            let e = cr.end.min(sel.end);
            if s < e {
                clear_ranges.push(s..e);
            }
        }
    }
    if clear_ranges.is_empty() {
        // 选区仅落在分隔行/管道符上：折叠光标且不破坏表格结构。
        doc.set_cursor(sel.start, false);
        return true;
    }

    let raw_block = doc.buffer.slice_string(block.range.clone());
    let base = block.range.start;
    let mut rebuilt = String::with_capacity(raw_block.len());
    let mut cursor = 0usize;
    let first_caret = clear_ranges[0].start;
    for r in &clear_ranges {
        let rel_s = r.start.saturating_sub(base).min(raw_block.len());
        let rel_e = r.end.saturating_sub(base).min(raw_block.len());
        if rel_s > cursor {
            rebuilt.push_str(&raw_block[cursor..rel_s]);
        }
        cursor = cursor.max(rel_e);
    }
    if cursor < raw_block.len() {
        rebuilt.push_str(&raw_block[cursor..]);
    }
    doc.replace_range_with_selection(
        block.range.clone(),
        &rebuilt,
        Selection::collapsed(first_caret),
    );
    true
}

/// 若给定字节偏移 `offset` 位于实时预览下的某张可视化 GFM 表格内，定位其对应的 `(block_ix, ActiveTableCell)`。
pub(in crate::editor_view) fn locate_table_cell_at_byte(
    doc: &Document,
    offset: usize,
) -> Option<(usize, ActiveTableCell)> {
    let clamped = doc.buffer.clamp_byte_to_char_boundary(offset);
    let block_ix = doc.blocks.iter().position(|b| {
        matches!(b.kind, BlockKind::Table { .. })
            && clamped >= b.range.start
            && clamped <= b.range.end
    })?;
    let block = &doc.blocks[block_ix];
    let BlockKind::Table { model, .. } = &block.kind else {
        return None;
    };
    let line_idx = doc.buffer.byte_to_line(clamped);
    let start_line = block.line_range.start;
    let (is_header, row_ix, target_line) = if line_idx <= start_line + 1 {
        (true, 0, start_line)
    } else {
        let r = (line_idx - start_line - 2).min(model.rows.len().saturating_sub(1));
        (false, r, start_line + 2 + r)
    };
    let line_start = doc.buffer.line_byte_range(target_line).start;
    let line_text = doc.buffer.line_text(target_line);
    let col_ix = split_table_row_ranges(&line_text, line_start)
        .and_then(|ranges| {
            ranges
                .iter()
                .enumerate()
                .min_by_key(|(_, r)| {
                    if clamped < r.start {
                        r.start - clamped
                    } else {
                        clamped.saturating_sub(r.end)
                    }
                })
                .map(|(ix, _)| ix)
        })
        .unwrap_or(0)
        .min(model.col_count().saturating_sub(1));

    Some((
        block_ix,
        ActiveTableCell {
            block_ix,
            is_header,
            row_ix,
            col_ix,
        },
    ))
}

/// 将表格单元格多行编辑文本序列化回 Markdown 单元格语法：
/// 将 `\r\n` / `\r` / `\n` 统一序列化为 `<br>`，并将未转义的 `|` 转义为 `\|`（避免对已有 `\|` 二次转义）。
pub(in crate::editor_view) fn table_cell_edit_text_to_markdown(edit: &str) -> String {
    let mut out = String::with_capacity(edit.len());
    let mut chars = edit.chars().peekable();
    let mut backslashes = 0usize;
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str("<br>");
                backslashes = 0;
            }
            '\n' => {
                out.push_str("<br>");
                backslashes = 0;
            }
            '\\' => {
                out.push('\\');
                backslashes += 1;
            }
            '|' => {
                if backslashes.is_multiple_of(2) {
                    out.push('\\');
                }
                out.push('|');
                backslashes = 0;
            }
            other => {
                out.push(other);
                backslashes = 0;
            }
        }
    }
    out
}

/// 将核心层表格列对齐映射为行内 HTML 排版对齐枚举。
fn table_align_to_html(align: TableAlign) -> HtmlAlign {
    match align {
        TableAlign::Center => HtmlAlign::Center,
        TableAlign::Right => HtmlAlign::Right,
        TableAlign::Left => HtmlAlign::Left,
        TableAlign::None => HtmlAlign::Default,
    }
}

impl MarkdownEditor {
    pub(in crate::editor_view) fn commit_active_table_cell(
        &mut self,
        new_text: &str,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full {
            return;
        }
        let Some(cell) = self.table.active_cell else {
            return;
        };
        let Some(block) = self.doc.blocks.get(cell.block_ix).cloned() else {
            return;
        };
        if let BlockKind::Table { mut model, .. } = block.kind {
            let sanitized = table_cell_edit_text_to_markdown(new_text);
            if cell.is_header {
                if let Some(slot) = model.headers.get_mut(cell.col_ix) {
                    *slot = sanitized;
                }
            } else if let Some(row) = model.rows.get_mut(cell.row_ix)
                && let Some(slot) = row.get_mut(cell.col_ix)
            {
                *slot = sanitized;
            }
            if self.doc.update_table_block(cell.block_ix, &model) {
                cx.emit(EditorEvent::DocumentChanged(
                    DocumentChangeMeta::from_document(&self.doc),
                ));
                cx.notify();
            }
        }
    }

    pub(in crate::editor_view) fn focus_table_cell_at(
        &mut self,
        cell: ActiveTableCell,
        click_pos: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full {
            return;
        }
        let Some(block) = self.doc.blocks.get(cell.block_ix).cloned() else {
            return;
        };
        if let BlockKind::Table { ref model, .. } = block.kind {
            let text = if cell.is_header {
                model.headers.get(cell.col_ix).cloned().unwrap_or_default()
            } else {
                model
                    .rows
                    .get(cell.row_ix)
                    .and_then(|r| r.get(cell.col_ix))
                    .cloned()
                    .unwrap_or_default()
            };
            let edit_text = table_cell_markdown_to_edit_text(&text);
            let target_cursor = click_pos.and_then(|pos| {
                let line_idx = table_row_line_index(&block, cell);
                if line_idx >= self.doc.buffer.len_lines() {
                    return None;
                }
                let line_start = self.doc.buffer.line_byte_range(line_idx).start;
                let line_text = self.doc.buffer.line_text(line_idx);
                let cell_range = split_table_row_ranges(&line_text, line_start)?
                    .get(cell.col_ix)?
                    .clone();
                let hit = self.hit_test(pos).clamp(cell_range.start, cell_range.end);
                let raw_cell = self.doc.buffer.slice_string(cell_range.clone());
                let rel_md = hit.saturating_sub(cell_range.start).min(raw_cell.len());
                Some(map_cell_markdown_offset_to_edit_offset(&raw_cell, rel_md))
            });
            self.table.active_cell = Some(cell);
            self.doc.set_cursor(block.range.start, false);
            self.table.cell_input.update(cx, |i, cx| {
                if let Some(cursor) = target_cursor {
                    i.set_text_with_cursor(edit_text, cursor, cx);
                } else {
                    i.set_text(edit_text, cx);
                }
            });
            window.focus(&self.table.cell_input.read(cx).focus_handle);
            cx.notify();
        }
    }

    fn focus_table_cell(
        &mut self,
        cell: ActiveTableCell,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_table_cell_at(cell, None, window, cx);
    }

    pub(in crate::editor_view) fn advance_table_cell_row(&mut self, cx: &mut Context<Self>) {
        if self.doc.is_loading_full {
            return;
        }
        let Some(mut cell) = self.table.active_cell else {
            return;
        };
        let Some(block) = self.doc.blocks.get(cell.block_ix).cloned() else {
            return;
        };
        if let BlockKind::Table { mut model, .. } = block.kind {
            let mut inserted_row = false;
            if cell.is_header {
                if model.rows.is_empty() {
                    model.insert_row(0);
                    if !self.doc.update_table_block(cell.block_ix, &model) {
                        return;
                    }
                    inserted_row = true;
                }
                cell.is_header = false;
                cell.row_ix = 0;
            } else if cell.row_ix + 1 < model.rows.len() {
                cell.row_ix += 1;
            } else {
                model.insert_row(model.rows.len());
                if !self.doc.update_table_block(cell.block_ix, &model) {
                    return;
                }
                inserted_row = true;
                cell.row_ix = model.rows.len().saturating_sub(1);
            }
            let text = model
                .rows
                .get(cell.row_ix)
                .and_then(|r| r.get(cell.col_ix))
                .cloned()
                .unwrap_or_default();
            self.table.active_cell = Some(cell);
            self.table.cell_input.update(cx, |i, cx| {
                i.set_text(table_cell_markdown_to_edit_text(&text), cx)
            });
            if inserted_row {
                cx.emit(EditorEvent::DocumentChanged(
                    DocumentChangeMeta::from_document(&self.doc),
                ));
            }
            cx.notify();
        }
    }

    /// 将 Excel / TSV 多行多列数据从当前聚焦的表格单元格起向右下自动铺开写入（不足行列自动扩展、单步可撤销）。
    pub(in crate::editor_view) fn paste_tsv_into_active_table_cell(
        &mut self,
        raw_tsv: &str,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full {
            return;
        }
        let Some(cell) = self.table.active_cell else {
            return;
        };
        let Some(grid) = zeroview_core::parse_tsv_grid_for_cell(raw_tsv) else {
            return;
        };
        let Some(block) = self.doc.blocks.get(cell.block_ix).cloned() else {
            return;
        };
        if let BlockKind::Table { mut model, .. } = block.kind {
            let (rows_w, cols_w) =
                model.paste_grid_at(cell.is_header, cell.row_ix, cell.col_ix, &grid);
            if rows_w == 0 || cols_w == 0 {
                return;
            }
            if !self.doc.update_table_block(cell.block_ix, &model) {
                return;
            }
            let top_left = grid
                .first()
                .and_then(|r| r.first())
                .cloned()
                .unwrap_or_default();
            self.table.cell_input.update(cx, |i, cx| {
                i.set_text(table_cell_markdown_to_edit_text(&top_left), cx);
            });
            cx.emit(EditorEvent::Notify(format!(
                "已粘贴 {rows_w}×{cols_w} 表格数据"
            )));
            self.emit_changed(cx);
        }
    }

    pub(in crate::editor_view) fn move_table_cell_tab(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full {
            return;
        }
        let Some(cell) = self.table.active_cell else {
            return;
        };
        let Some(block) = self.doc.blocks.get(cell.block_ix).cloned() else {
            return;
        };
        if let BlockKind::Table { mut model, .. } = block.kind {
            let cols = model.col_count().max(1);
            let total_rows = 1 + model.rows.len();
            let cur_row = if cell.is_header { 0 } else { cell.row_ix + 1 };
            let flat = cur_row * cols + cell.col_ix;
            let total_cells = total_rows * cols;
            let next_flat = if forward {
                if flat + 1 < total_cells {
                    flat + 1
                } else {
                    model.insert_row(model.rows.len());
                    if !self.doc.update_table_block(cell.block_ix, &model) {
                        return;
                    }
                    cx.emit(EditorEvent::DocumentChanged(
                        DocumentChangeMeta::from_document(&self.doc),
                    ));
                    flat + 1
                }
            } else {
                flat.saturating_sub(1)
            };
            let nr = next_flat / cols;
            let nc = next_flat % cols;
            let next_cell = ActiveTableCell {
                block_ix: cell.block_ix,
                is_header: nr == 0,
                row_ix: nr.saturating_sub(1),
                col_ix: nc,
            };
            self.focus_table_cell(next_cell, window, cx);
        }
    }

    /// 结构变更后将主文档光标稳在目标表格块内，避免表格上方工具栏闪烁消失。
    fn keep_cursor_in_table_block(&mut self, block_ix: usize) {
        if let Some(range) = self.doc.blocks.get(block_ix).map(|b| b.range.clone())
            && !range.contains(&self.doc.cursor_byte())
        {
            self.doc.set_cursor(range.start, false);
        }
    }

    /// 在指定表格单元格上方或下方插入一行（表头上方无法插入数据行，直接忽略）。
    pub fn table_insert_row_relative(
        &mut self,
        cell: ActiveTableCell,
        below: bool,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full || (cell.is_header && !below) {
            return;
        }
        self.table.active_cell = None;
        if doc_table_insert_row_relative(&mut self.doc, cell, below) {
            self.keep_cursor_in_table_block(cell.block_ix);
            self.emit_table_changed(cx);
        }
    }

    /// 删除指定表格数据行（拒绝删除表头或越界行）。
    pub fn table_delete_row_at(&mut self, cell: ActiveTableCell, cx: &mut Context<Self>) {
        if self.doc.is_loading_full || cell.is_header {
            return;
        }
        self.table.active_cell = None;
        if doc_table_delete_row_at(&mut self.doc, cell) {
            self.keep_cursor_in_table_block(cell.block_ix);
            self.emit_table_changed(cx);
        }
    }

    /// 在指定表格单元格左侧或右侧插入一列。
    pub fn table_insert_col_relative(
        &mut self,
        cell: ActiveTableCell,
        right: bool,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full {
            return;
        }
        self.table.active_cell = None;
        if doc_table_insert_col_relative(&mut self.doc, cell, right) {
            self.keep_cursor_in_table_block(cell.block_ix);
            self.emit_table_changed(cx);
        }
    }

    /// 删除指定表格列（仅剩 1 列时拒绝删除）。
    pub fn table_delete_col_at(&mut self, cell: ActiveTableCell, cx: &mut Context<Self>) {
        if self.doc.is_loading_full {
            return;
        }
        self.table.active_cell = None;
        if doc_table_delete_col_at(&mut self.doc, cell) {
            self.keep_cursor_in_table_block(cell.block_ix);
            self.emit_table_changed(cx);
        }
    }

    pub(in crate::editor_view) fn sync_active_table_source_lines(&mut self) {
        let Some(src) = &mut self.table.active_source else {
            return;
        };
        let cur_total = self.doc.buffer.len_lines().max(1);
        let delta = cur_total as isize - src.known_total_lines as isize;
        if delta != 0 {
            let cur_line = self.doc.cursor_line();
            if cur_line < src.start_line {
                src.start_line = (src.start_line as isize + delta).max(0) as usize;
                src.end_line =
                    (src.end_line as isize + delta).max(src.start_line as isize + 1) as usize;
            } else {
                src.end_line = (src.end_line as isize + delta)
                    .clamp(src.start_line as isize + 1, cur_total as isize)
                    as usize;
            }
            src.known_total_lines = cur_total;
        }
        if src.start_line >= cur_total {
            self.table.active_source = None;
        }
    }

    /// 表格结构调整（加/删行列、拖动排序）只通知变化，不跟着光标滚页面，
    /// 否则点一下加号整屏就会跳。
    fn emit_table_changed(&mut self, cx: &mut Context<Self>) {
        self.emit_document_changed(false, cx);
    }

    pub(in crate::editor_view) fn edit_table_model(
        &mut self,
        block_ix: usize,
        mutate: impl FnOnce(&mut TableModel),
    ) {
        let Some(BlockKind::Table { mut model, .. }) =
            self.doc.blocks.get(block_ix).map(|b| b.kind.clone())
        else {
            return;
        };
        mutate(&mut model);
        self.doc.update_table_block(block_ix, &model);
    }

    pub(in crate::editor_view) fn table_btn(
        &self,
        id_prefix: &'static str,
        block_ix: usize,
        label: &'static str,
        cx: &Context<Self>,
        action: impl Fn(&mut Self, usize) + 'static,
    ) -> impl IntoElement {
        let hover_bg = crate::design_tokens::surface_hover(&self.theme);
        div()
            .id((id_prefix, block_ix))
            .h(px(24.0))
            .px_2()
            .rounded(px(crate::design_tokens::radius::CONTROL))
            .border_1()
            .border_color(self.theme.colors.border.gpui())
            .bg(self.theme.colors.editor_bg.gpui())
            .flex()
            .items_center()
            .text_color(self.theme.colors.text_secondary.gpui())
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                action(this, block_ix);
                // 结构变化后光标可能被挤到表格外面，工具栏会跟着消失、整页抽一下；
                // 固定把光标留在表格块内。
                if let Some(range) = this.doc.blocks.get(block_ix).map(|b| b.range.clone())
                    && !range.contains(&this.doc.cursor_byte())
                {
                    this.doc.set_cursor(range.start, false);
                }
                this.emit_table_changed(cx);
            }))
            .child(label)
    }

    /// 开始拖动某行/某列：快照各槽位位置与厚度，之后的落点全用指针坐标推算。
    fn begin_table_drag(
        &mut self,
        block_ix: usize,
        axis: TableDragAxis,
        ix: usize,
        press: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let had_block_state = self.has_any_block_drag_state();
        self.clear_block_drag_state();
        let Some(block) = self.doc.blocks.get(block_ix) else {
            if had_block_state {
                cx.notify();
            }
            return;
        };
        let BlockKind::Table { model, .. } = &block.kind else {
            if had_block_state {
                cx.notify();
            }
            return;
        };
        let info = self
            .table
            .layout
            .borrow()
            .get(&block_ix)
            .cloned()
            .unwrap_or_default();
        let (slots, count) = match axis {
            TableDragAxis::Row => (info.row_slots(model.rows.len()), model.rows.len()),
            TableDragAxis::Col => (info.col_slots(model.col_count()), model.col_count()),
        };
        if count < 2 || ix >= slots.len() || slots.len() < count {
            if had_block_state {
                cx.notify();
            }
            return;
        }
        let extent = slots[ix].1;
        let end_slot = slots
            .last()
            .map(|&(last, thick)| last + thick - extent)
            .unwrap_or(0.0);
        self.table.drag = Some(TableDrag {
            block_ix,
            axis,
            from: ix,
            target: ix,
            press,
            pointer: press,
            extent,
            slots,
            end_slot,
            // 被拖元素一移走，后面的行/列会自然上移，先补回去保持画面不动。
            shifts: (0..count)
                .map(|i| if i > ix { extent } else { 0.0 })
                .collect(),
        });
        cx.notify();
    }

    /// 松手完成行/列重排，写回 Markdown 源码。
    pub(in crate::editor_view) fn finish_table_drag(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.table.drag.take() else {
            return;
        };
        // 拖完后的 mouse-up 会被当成点击，不要让单元格进入编辑。
        self.table.suppress_cell_click = true;
        // 幽灵当前停在指针处，松手后逐帧滑到目标槽位，避免一下子跳过去。
        let ghost = drag.end_slot + drag.drag_offset();
        // 落点槽位在重排后的实际位置：往后拖时被拖元素排在原落点元素之后，
        // 要加上那个元素的厚度；往前拖时它直接顶到原槽位。行高/列宽不等时
        // 必须算准，否则清掉滑回过渡的那一帧还会再跳一下。
        let settled = match drag.slots.get(drag.target).map(|s| (s.0, s.1)) {
            Some((top, thick)) if drag.from < drag.target => top + thick - drag.extent,
            Some((top, _)) => top,
            None => ghost,
        };
        self.table.settle = Some(TableSettle {
            block_ix: drag.block_ix,
            axis: drag.axis,
            ix: drag.target,
            offset: ghost - settled,
        });
        self.schedule_table_frames(window, cx);
        if drag.from != drag.target
            && let Some(block) = self.doc.blocks.get(drag.block_ix).cloned()
            && let BlockKind::Table { model, .. } = block.kind
        {
            let mut model = model;
            match drag.axis {
                TableDragAxis::Row => model.move_row(drag.from, drag.target),
                TableDragAxis::Col => model.move_col(drag.from, drag.target),
            }
            if self.doc.update_table_block(drag.block_ix, &model) {
                self.table.active_cell = None;
                self.emit_table_changed(cx);
            }
        }
        cx.notify();
    }

    /// 指针位置对应的落点：被拖元素的中线落在哪个槽位里就排到第几位。
    pub(in crate::editor_view) fn table_drag_target_at(
        drag: &TableDrag,
        pointer: Point<Pixels>,
    ) -> usize {
        let n = drag.slots.len();
        let Some(&(start, _)) = drag.slots.get(drag.from) else {
            return drag.from;
        };
        if n < 2 {
            return drag.from;
        }
        let (cursor, press) = match drag.axis {
            TableDragAxis::Row => (f32::from(pointer.y), f32::from(drag.press.y)),
            TableDragAxis::Col => (f32::from(pointer.x), f32::from(drag.press.x)),
        };
        // 用被拖元素的中线而不是指针：列很宽时指针贴着左沿，直接比较会拖不动。
        let center = start + drag.extent * 0.5 + (cursor - press);
        let mut target = 0;
        for (ix, &(pos, _)) in drag.slots.iter().enumerate().skip(1) {
            if center > pos {
                target = ix;
            }
        }
        target.min(n - 1)
    }

    /// 其他行/列让位后的目标位移（相对它们在被拖元素换到末尾后的自然位置）。
    /// 让位后的画面要和松手后的最终排版一致，这样松手不会跳一下。
    pub(in crate::editor_view) fn table_drag_goal(drag: &TableDrag, ix: usize) -> f32 {
        let (from, target, extent) = (drag.from, drag.target, drag.extent);
        if ix == from {
            0.0
        } else if ix > from {
            // 被拖元素移走后它们自然上移，落在落点之后的还要补回来。
            if ix > target { extent } else { 0.0 }
        } else if ix >= target {
            // 落点之前的行/列整体后移，把落点腾出来。
            extent
        } else {
            0.0
        }
    }

    /// 某个行/列的视觉位移：被拖的那个跟着指针，其余的让位位移。
    fn table_drag_offset(drag: &TableDrag, ix: usize) -> f32 {
        if ix == drag.from {
            drag.drag_offset()
        } else {
            drag.shifts.get(ix).copied().unwrap_or(0.0)
        }
    }

    /// 登记下一帧：推进让位缓动与松手滑回，直到动画全部结束。
    pub(in crate::editor_view) fn schedule_table_frames(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.table.frame_pending {
            return;
        }
        self.table.frame_pending = true;
        cx.on_next_frame(window, |this, window, cx| {
            this.table.frame_pending = false;
            let mut alive = false;
            if let Some(drag) = this.table.drag.as_mut() {
                for ix in 0..drag.shifts.len() {
                    let goal = Self::table_drag_goal(drag, ix);
                    let cur = drag.shifts[ix];
                    let next = cur + (goal - cur) * 0.35;
                    if (goal - next).abs() < 0.4 {
                        drag.shifts[ix] = goal;
                    } else {
                        drag.shifts[ix] = next;
                        alive = true;
                    }
                }
            }
            if this.advance_table_settle() {
                alive = true;
            }
            cx.notify();
            if alive {
                this.schedule_table_frames(window, cx);
            }
        });
    }

    /// 推进松手后的滑回过渡，返回是否还需要继续刷新。
    fn advance_table_settle(&mut self) -> bool {
        let Some(settle) = self.table.settle.as_mut() else {
            return false;
        };
        settle.offset *= 0.62;
        if settle.offset.abs() < 0.5 {
            self.table.settle = None;
            return false;
        }
        true
    }

    /// 表格行/列的布局探针：把实测位置写回 `table_layout`，供拖动计算落点。
    fn table_slot_probe(&self, block_ix: usize, kind: ProbeKind, ix: usize) -> gpui::AnyElement {
        SlotProbe {
            store: Rc::clone(&self.table.layout),
            block_ix,
            kind,
            ix,
        }
        .into_any_element()
    }

    /// 行拖动把手：绝对定位叠在表格左边框之外（不占布局），高度随行高。
    fn table_row_grip(
        &self,
        block_ix: usize,
        row_ix: usize,
        group: SharedString,
        dragging: bool,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let accent = self.theme.colors.accent.gpui();
        let fg = self.theme.colors.editor_bg.gpui();
        let muted = self.theme.colors.text_muted.gpui();
        let dot_color = if dragging { fg } else { muted };
        let mut dots = div().flex().flex_col().gap(px(2.0)).items_center();
        for _ in 0..3 {
            dots = dots.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(2.0))
                    .child(div().w(px(2.0)).h(px(2.0)).rounded(px(1.0)).bg(dot_color))
                    .child(div().w(px(2.0)).h(px(2.0)).rounded(px(1.0)).bg(dot_color)),
            );
        }
        let mut grip = div()
            .id(("tbl-row-grip", (block_ix << 16) ^ row_ix))
            .absolute()
            .left(px(-17.0))
            .top(px(1.0))
            .bottom(px(0.0))
            .w(px(16.0))
            .flex()
            .items_center()
            .justify_center()
            // 整条都是热区：指针移到六个点上就变手，按下变成抓取。
            .cursor(if dragging {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .when(!dragging, |d| {
                d.opacity(0.0)
                    .hover(|s| s.opacity(1.0))
                    .group_hover(group, |s| s.opacity(1.0))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.table.suppress_cell_click = true;
                    this.begin_table_drag(block_ix, TableDragAxis::Row, row_ix, event.position, cx);
                }),
            );
        if dragging {
            // 拖动中把把手拉成一条竖条，明确当前拖的是这一行。
            grip = grip.child(
                div()
                    .absolute()
                    .top(px(2.0))
                    .bottom(px(2.0))
                    .left(px(3.0))
                    .right(px(3.0))
                    .rounded(px(5.0))
                    .bg(accent),
            );
        }
        grip.child(dots).into_any_element()
    }

    /// 列拖动把手：绝对定位叠在表格上边框之外（不占布局），宽度随列宽。
    fn table_col_grip(
        &self,
        block_ix: usize,
        col_ix: usize,
        group: SharedString,
        dragging: bool,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let accent = self.theme.colors.accent.gpui();
        let fg = self.theme.colors.editor_bg.gpui();
        let muted = self.theme.colors.text_muted.gpui();
        let dot_color = if dragging { fg } else { muted };
        // 横排六个点：两行三列。
        let mut dots = div().flex().flex_col().gap(px(2.0)).items_center();
        for _ in 0..2 {
            dots = dots.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(2.0))
                    .items_center()
                    .child(div().w(px(2.0)).h(px(2.0)).rounded(px(1.0)).bg(dot_color))
                    .child(div().w(px(2.0)).h(px(2.0)).rounded(px(1.0)).bg(dot_color))
                    .child(div().w(px(2.0)).h(px(2.0)).rounded(px(1.0)).bg(dot_color)),
            );
        }
        let mut grip = div()
            .id(("tbl-col-grip", (block_ix << 16) ^ col_ix))
            .absolute()
            .left(px(0.0))
            .right(px(0.0))
            // 盖在表头上边框之上（表格外），高度 10px。
            .top(px(-10.0))
            .h(px(10.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor(if dragging {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .when(!dragging, |d| {
                d.opacity(0.0)
                    .hover(|s| s.opacity(1.0))
                    .group_hover(group, |s| s.opacity(1.0))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.table.suppress_cell_click = true;
                    this.begin_table_drag(block_ix, TableDragAxis::Col, col_ix, event.position, cx);
                }),
            );
        if dragging {
            // 拖动中把把手拉成一条横条，横跨整列。
            grip = grip.child(
                div()
                    .absolute()
                    .top(px(1.0))
                    .bottom(px(1.0))
                    .left(px(6.0))
                    .right(px(6.0))
                    .rounded(px(4.0))
                    .bg(accent),
            );
        }
        grip.child(dots).into_any_element()
    }

    pub(in crate::editor_view) fn render_visual_table(
        &self,
        block_ix: usize,
        model: &TableModel,
        base_sz: f32,
        pending: &mut RenderPendingJobs,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let border = self.theme.colors.border.gpui();
        let accent = self.theme.colors.accent.gpui();
        let editor_bg = self.theme.colors.editor_bg.gpui();
        let header_bg = self.theme.colors.table_header_bg.gpui();
        let stripe_bg = self.theme.colors.table_stripe_bg.gpui();
        let text_primary = self.theme.colors.text_primary.gpui();
        let body_font = self.body_font();
        let mono_font = self.mono_font();
        let italic_body_font = self.cache.italic_body_font.clone();
        // 只有按住跳转修饰键时，单元格内的链接才可点击（否则保持普通文本）。
        let on_link = self.link_click_handler(cx);
        let cols = model.col_count().max(1);
        let total_rows = model.rows.len();

        // 拖动与松手滑回的共享状态。
        let drag = self.table.drag.as_ref().filter(|d| d.block_ix == block_ix);
        let settle = self.table.settle.filter(|s| s.block_ix == block_ix);

        // 超巨型表格（>80 行且非拖拽状态）启用块内可视行虚拟化，避免单表数百行一次性构造数千单元格元素。
        let est_row_h = (base_sz * 0.92 * 1.45 + 16.0).max(32.0);
        let virtualize_rows =
            total_rows > TABLE_VIRTUAL_ROW_THRESHOLD && drag.is_none() && settle.is_none();
        let (row_vis_start, row_vis_end) = if virtualize_rows {
            let scrolled = (-f32::from(self.viewport.scroll_handle.offset().y)).max(0.0);
            let vp_h = f32::from(self.viewport.scroll_handle.bounds().size.height);
            let block_top = self.viewport.vlayout.borrow().top_of(block_ix);
            let pin_row = self
                .table
                .active_cell
                .filter(|c| c.block_ix == block_ix && !c.is_header)
                .map(|c| c.row_ix);
            compute_inner_row_window(
                total_rows, block_top, est_row_h, est_row_h, scrolled, vp_h, 16, pin_row,
            )
        } else {
            (0, total_rows)
        };

        // 列宽估算：小表扫全表，超巨型表只抽样前 64 行 + 当前视口行；对内嵌大体积 Base64/SVG 单元格避免整串扫描。
        let mut col_widths = Vec::with_capacity(cols);
        for col_ix in 0..cols {
            let hdr_chars = model
                .headers
                .get(col_ix)
                .map(|s| safe_table_cell_display_width(s) + 2)
                .unwrap_or(4);
            let mut max_w_chars = hdr_chars;
            if virtualize_rows {
                for row in model.rows.iter().take(TABLE_WIDTH_SAMPLE_ROWS) {
                    if let Some(c) = row.get(col_ix) {
                        max_w_chars = max_w_chars.max(safe_table_cell_display_width(c));
                    }
                }
                for row in &model.rows
                    [row_vis_start.max(TABLE_WIDTH_SAMPLE_ROWS).min(total_rows)..row_vis_end]
                {
                    if let Some(c) = row.get(col_ix) {
                        max_w_chars = max_w_chars.max(safe_table_cell_display_width(c));
                    }
                }
            } else {
                for row in &model.rows {
                    if let Some(c) = row.get(col_ix) {
                        max_w_chars = max_w_chars.max(safe_table_cell_display_width(c));
                    }
                }
            }
            let est =
                (max_w_chars.clamp(4, 52) as f32 * (base_sz * 0.65) + 36.0).clamp(84.0, 340.0);
            col_widths.push(est);
        }
        let total_est: f32 = col_widths.iter().sum::<f32>().max(1.0);
        let max_w =
            self.effective_content_width(self.config.content_max_width.clamp(560.0, 1400.0));
        let use_horizontal_scroll = should_use_horizontal_table_scroll(cols, total_est, max_w);
        let grid_w = total_est.max(max_w);

        fn size_table_cell<E: Styled>(
            cell: E,
            col_w: f32,
            total_w: f32,
            horizontal_scroll: bool,
        ) -> E {
            if horizontal_scroll {
                cell.w(px(col_w)).flex_shrink_0()
            } else {
                cell.w(relative(col_w / total_w)).min_w(px(48.0))
            }
        }

        let mut table_grid = div()
            .when(use_horizontal_scroll, |d| {
                d.w(px(grid_w)).min_w(px(grid_w)).flex_shrink_0()
            })
            .when(!use_horizontal_scroll, |d| d.w_full().min_w_0())
            .flex()
            .flex_col();

        let settle_offset = |axis: TableDragAxis, ix: usize| -> f32 {
            settle
                .filter(|s| s.axis == axis && s.ix == ix)
                .map(|s| s.offset)
                .unwrap_or(0.0)
        };
        let row_offsets: Vec<f32> = if virtualize_rows {
            Vec::new()
        } else {
            (0..model.rows.len())
                .map(|ix| {
                    drag.filter(|d| d.axis == TableDragAxis::Row)
                        .map(|d| Self::table_drag_offset(d, ix))
                        .unwrap_or(0.0)
                        + settle_offset(TableDragAxis::Row, ix)
                })
                .collect()
        };
        let col_offsets: Vec<f32> = (0..cols)
            .map(|ix| {
                drag.filter(|d| d.axis == TableDragAxis::Col)
                    .map(|d| Self::table_drag_offset(d, ix))
                    .unwrap_or(0.0)
                    + settle_offset(TableDragAxis::Col, ix)
            })
            .collect();
        let dragged_row = drag
            .filter(|d| d.axis == TableDragAxis::Row)
            .map(|d| d.from);
        let dragged_col = drag
            .filter(|d| d.axis == TableDragAxis::Col)
            .map(|d| d.from);
        let accent_soft = self.theme.colors.accent_soft.gpui();
        let drag_shadow = vec![BoxShadow {
            color: hsla(0.0, 0.0, 0.0, 0.18),
            offset: point(px(0.0), px(5.0)),
            blur_radius: px(18.0),
            spread_radius: px(0.0),
        }];

        let table_start_line = self.doc.blocks.get(block_ix).map(|b| b.line_range.start);
        let header_cell_ranges: Vec<Range<usize>> = table_start_line
            .filter(|&li| li < self.doc.buffer.len_lines())
            .and_then(|li| {
                let line_start = self.doc.buffer.line_byte_range(li).start;
                let line_text = self.doc.buffer.line_text(li);
                split_table_row_ranges(&line_text, line_start)
            })
            .unwrap_or_default();

        // 表头行
        let mut header_row = div()
            .w_full()
            .min_w_0()
            .relative()
            .flex()
            .flex_row()
            .bg(header_bg)
            .border_b_1()
            .border_color(border);
        let mut header_cells: Vec<gpui::AnyElement> = Vec::with_capacity(cols);
        let mut floating_header: Option<gpui::AnyElement> = None;
        for (col_ix, h) in model.headers.iter().enumerate() {
            let align = model
                .alignments
                .get(col_ix)
                .copied()
                .unwrap_or(TableAlign::None);
            let html_align = table_align_to_html(align);
            let cell_id = ActiveTableCell {
                block_ix,
                is_header: true,
                row_ix: 0,
                col_ix,
            };
            let is_editing = self.table.active_cell == Some(cell_id);
            let mut hdr_font = body_font.clone();
            hdr_font.weight = FontWeight::SEMIBOLD;

            let cell_source = table_start_line.zip(header_cell_ranges.get(col_ix).cloned());
            let cell_body: gpui::AnyElement = if is_editing {
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .px_1p5()
                    .py(px(2.0))
                    .rounded(px(3.0))
                    .border_1()
                    .border_color(accent)
                    .bg(editor_bg)
                    .overflow_hidden()
                    .font(hdr_font)
                    .text_size(px(base_sz * 0.92))
                    .line_height(px(base_sz * 0.92 * 1.45))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(self.table.cell_input.clone())
                    .into_any_element()
            } else {
                let hdr_italic = self.italic_for_font(&hdr_font, cx);
                self.render_table_cell_rich_content(
                    ("tbl-hdr", (block_ix << 10) ^ col_ix),
                    h,
                    cell_source,
                    hdr_font,
                    hdr_italic,
                    mono_font.clone(),
                    base_sz * 0.92,
                    text_primary,
                    html_align,
                    (col_widths[col_ix] - 24.0).max(60.0),
                    on_link.clone(),
                    pending,
                    cx,
                )
            };

            let dragging_col = dragged_col == Some(col_ix);
            let col_shift = col_offsets.get(col_ix).copied().unwrap_or(0.0);
            let last_col = col_ix + 1 == model.headers.len();
            let cell_group: SharedString = format!("tbl-hdr-{block_ix}-{col_ix}").into();

            let mut cell_box = div()
                .id(("tbl-hdr-cell", (block_ix << 10) ^ col_ix))
                .group(cell_group.clone())
                .relative()
                .flex()
                .flex_col()
                .px_3()
                .py_2()
                // 不能在这里裁剪：列把手叠在本单元格上方（表格边框之外），会被切掉。
                // 文本超长由内层包裹层裁剪。
                .when(col_ix > 0, |d| {
                    d.border_l_1()
                        .border_color(if dragging_col { accent } else { border })
                })
                .when(last_col && dragging_col, |d| {
                    d.border_r_1().border_color(accent)
                })
                .when(dragging_col, |d| {
                    d.bg(accent_soft)
                        .shadow(drag_shadow.clone())
                        .cursor(CursorStyle::ClosedHand)
                })
                .when(col_shift.abs() > 0.02, |d| d.left(px(col_shift)))
                .when(!dragging_col, |d| {
                    d.cursor_text().hover(|s| s.bg(accent_soft.opacity(0.35)))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, _| {
                        // 不再阻断左键冒泡：允许直接起拖跨格/跨块选中，短按单击仍在 on_click 进入编辑。
                        this.table.suppress_cell_click = false;
                        this.links.click_consumed = false;
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        window.focus(&this.focus_handle);
                        this.open_context_menu_at(event.position, Some(cell_id), cx);
                    }),
                )
                .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                    if this.links.click_consumed
                        || this.links.pending_click.is_some()
                        || this.table.suppress_cell_click
                        || this.should_ignore_block_click(ev)
                    {
                        this.links.click_consumed = false;
                        this.table.suppress_cell_click = false;
                        return;
                    }
                    this.focus_table_cell_at(cell_id, Some(ev.position()), window, cx);
                }))
                .child(div().w_full().min_w_0().overflow_hidden().child(cell_body))
                .child(self.table_slot_probe(block_ix, ProbeKind::Col, col_ix));
            // 列把手叠在表格上边框之外，不占布局空间。
            cell_box =
                cell_box.child(self.table_col_grip(block_ix, col_ix, cell_group, dragging_col, cx));
            // 被拖的列换到最后渲染，否则会被右侧单元格盖住。
            let cell_el = size_table_cell(
                cell_box,
                col_widths[col_ix],
                total_est,
                use_horizontal_scroll,
            )
            .into_any_element();
            if dragging_col {
                floating_header = Some(cell_el);
            } else {
                header_cells.push(cell_el);
            }
        }
        for cell in header_cells {
            header_row = header_row.child(cell);
        }
        if let Some(cell) = floating_header {
            header_row = header_row.child(cell);
        }
        table_grid = table_grid.child(header_row);

        // Body rows：被拖的行换到末尾渲染（叠在其他行之上），超巨型表仅渲染可视行区间。
        if virtualize_rows && row_vis_start > 0 {
            table_grid = table_grid.child(
                div()
                    .w_full()
                    .h(px(row_vis_start as f32 * est_row_h))
                    .flex_shrink_0(),
            );
        }
        let mut body_rows: Vec<gpui::AnyElement> =
            Vec::with_capacity(row_vis_end.saturating_sub(row_vis_start));
        let mut floating_row: Option<gpui::AnyElement> = None;
        for row_ix in row_vis_start..row_vis_end {
            let row = &model.rows[row_ix];
            let body_line_idx = table_start_line
                .map(|s| s + 2 + row_ix)
                .filter(|&li| li < self.doc.buffer.len_lines());
            let row_cell_ranges: Vec<Range<usize>> = body_line_idx
                .and_then(|li| {
                    let line_start = self.doc.buffer.line_byte_range(li).start;
                    let line_text = self.doc.buffer.line_text(li);
                    split_table_row_ranges(&line_text, line_start)
                })
                .unwrap_or_default();
            let row_group: SharedString = format!("tbl-row-{block_ix}-{row_ix}").into();
            let dragging_this = dragged_row == Some(row_ix);
            let row_shift = row_offsets.get(row_ix).copied().unwrap_or(0.0);
            // 行把手叠在表格左边框之外，不占布局空间。
            let mut r = div()
                .id(("tbl-row", (block_ix << 16) ^ (row_ix << 2)))
                .group(row_group.clone())
                .relative()
                .w_full()
                .min_w_0()
                .flex()
                .flex_row()
                .when(row_ix % 2 == 1 && !dragging_this, |d| d.bg(stripe_bg))
                // 分隔线一直保留：少一根底边行高就少 1px，幽灵会比快照厚度矮一点。
                .when(row_ix + 1 < model.rows.len(), |d| {
                    d.border_b_1().border_color(border)
                })
                // 选中样式只画在覆盖层上，直接给行加 border 会改变行高，
                // 让幽灵和落点的厚度对不上，松手时会跳一下。
                .when(dragging_this, |d| {
                    d.bg(accent_soft)
                        .rounded(px(5.0))
                        .shadow(drag_shadow.clone())
                        .cursor(CursorStyle::ClosedHand)
                })
                .when(row_shift.abs() > 0.02, |d| d.top(px(row_shift)));
            let mut cells: Vec<gpui::AnyElement> = Vec::with_capacity(cols + 1);
            let mut floating_cell: Option<gpui::AnyElement> = None;
            for (col_ix, &col_w) in col_widths.iter().enumerate() {
                let cell = row.get(col_ix).cloned().unwrap_or_default();
                let align = model
                    .alignments
                    .get(col_ix)
                    .copied()
                    .unwrap_or(TableAlign::None);
                let html_align = table_align_to_html(align);
                let cell_id = ActiveTableCell {
                    block_ix,
                    is_header: false,
                    row_ix,
                    col_ix,
                };
                let is_editing = self.table.active_cell == Some(cell_id);
                let unique_ix = (block_ix << 16) ^ ((row_ix + 1) << 6) ^ col_ix;

                let cell_source = body_line_idx.zip(row_cell_ranges.get(col_ix).cloned());
                let cell_body: gpui::AnyElement = if is_editing {
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .px_1p5()
                        .py(px(2.0))
                        .rounded(px(3.0))
                        .border_1()
                        .border_color(accent)
                        .bg(editor_bg)
                        .overflow_hidden()
                        .font(body_font.clone())
                        .text_size(px(base_sz * 0.92))
                        .line_height(px(base_sz * 0.92 * 1.45))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(self.table.cell_input.clone())
                        .into_any_element()
                } else {
                    self.render_table_cell_rich_content(
                        ("tbl-cell", unique_ix),
                        &cell,
                        cell_source,
                        body_font.clone(),
                        italic_body_font.clone(),
                        mono_font.clone(),
                        base_sz * 0.92,
                        text_primary,
                        html_align,
                        (col_w - 24.0).max(60.0),
                        on_link.clone(),
                        pending,
                        cx,
                    )
                };

                let dragging_col = dragged_col == Some(col_ix);
                let col_shift = col_offsets.get(col_ix).copied().unwrap_or(0.0);
                let last_col = col_ix + 1 == cols;
                let cell_group: SharedString =
                    format!("tbl-cell-{block_ix}-{row_ix}-{col_ix}").into();

                let mut cell_box = div()
                    .id(("tbl-cell-box", unique_ix))
                    .group(cell_group)
                    .relative()
                    .flex()
                    .flex_col()
                    .px_3()
                    .py_2()
                    .overflow_hidden()
                    .when(col_ix > 0, |d| {
                        d.border_l_1()
                            .border_color(if dragging_col { accent } else { border })
                    })
                    .when(last_col && dragging_col, |d| {
                        d.border_r_1().border_color(accent)
                    })
                    .when(dragging_col, |d| {
                        d.bg(accent_soft).cursor(CursorStyle::ClosedHand)
                    })
                    .when(col_shift.abs() > 0.02, |d| d.left(px(col_shift)))
                    .when(!dragging_col, |d| {
                        d.cursor_text().hover(|s| s.bg(accent_soft.opacity(0.28)))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| {
                            // 放行左键冒泡，允许在单元格内或跨单元格自由拖选，单击仍进入单元格编辑。
                            this.table.suppress_cell_click = false;
                            this.links.click_consumed = false;
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            window.focus(&this.focus_handle);
                            this.open_context_menu_at(event.position, Some(cell_id), cx);
                        }),
                    )
                    // 单元格编辑放到 click：链接点击或拖选会先消费掉本次点击，不再误弹输入框。
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        if this.links.click_consumed
                            || this.links.pending_click.is_some()
                            || this.table.suppress_cell_click
                            || this.should_ignore_block_click(ev)
                        {
                            this.links.click_consumed = false;
                            this.table.suppress_cell_click = false;
                            return;
                        }
                        this.focus_table_cell_at(cell_id, Some(ev.position()), window, cx);
                    }))
                    .child(cell_body);
                cell_box = size_table_cell(cell_box, col_w, total_est, use_horizontal_scroll);
                if dragging_col {
                    floating_cell = Some(cell_box.into_any_element());
                } else {
                    cells.push(cell_box.into_any_element());
                }
            }
            for cell in cells {
                r = r.child(cell);
            }
            if let Some(cell) = floating_cell {
                r = r.child(cell);
            }
            // 探针最后画，才能盖在单元格上面不被遮挡（零宽，不影响布局）。
            r = r.child(self.table_slot_probe(block_ix, ProbeKind::Row, row_ix));
            if dragging_this {
                r = r.child(
                    div()
                        .absolute()
                        .top(px(0.0))
                        .bottom(px(0.0))
                        .left(px(0.0))
                        .right(px(0.0))
                        .rounded(px(5.0))
                        .border_1()
                        .border_color(accent),
                );
            }
            r = r.child(self.table_row_grip(block_ix, row_ix, row_group, dragging_this, cx));
            if dragging_this {
                floating_row = Some(r.into_any_element());
            } else {
                body_rows.push(r.into_any_element());
            }
        }
        for row in body_rows {
            table_grid = table_grid.child(row);
        }
        if virtualize_rows && row_vis_end < total_rows {
            table_grid = table_grid.child(
                div()
                    .w_full()
                    .h(px((total_rows - row_vis_end) as f32 * est_row_h))
                    .flex_shrink_0(),
            );
        }
        if let Some(row) = floating_row {
            table_grid = table_grid.child(row);
        }

        // 容器画外框但不做纵向裁剪：行/列把手要叠到框外去。
        // 只有超宽表格横向滚动时才裁剪（仅裁 x 轴，所以上方把手仍然可见），并绑定持久 ScrollHandle 与底部横条。
        let hscroll_key = TableScrollKey::Gfm(block_ix);
        let hscroll_handle = use_horizontal_scroll.then(|| {
            self.table
                .hscroll
                .borrow_mut()
                .register_and_get_handle(hscroll_key)
        });
        let hscroll_geom = hscroll_handle
            .as_ref()
            .and_then(HorizontalScrollbarGeometry::from_scroll_handle);

        let table_box = div()
            .id(("table-scroll", block_ix))
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .border_1()
            .border_color(border)
            .when_some(hscroll_handle.as_ref(), |d, handle| {
                d.overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(handle)
            })
            .when(drag.is_some(), |d| d.cursor(CursorStyle::ClosedHand))
            .child(table_grid);

        if let (Some(handle), Some(geom)) = (hscroll_handle, hscroll_geom) {
            let dragging_bar = self
                .table
                .hscroll_drag
                .is_some_and(|d| d.key == hscroll_key);
            let track_screen_left = f32::from(handle.bounds().left());
            let track_view_w = f32::from(handle.bounds().size.width);
            let inline_bar = render_table_hscrollbar_strip(
                HScrollbarVisual {
                    id_prefix: "tbl-hsb-inline",
                    key: hscroll_key,
                    geom,
                    dragging: dragging_bar,
                    sticky: false,
                    rounded_bottom: false,
                    theme: &self.theme,
                },
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.begin_table_hscroll_drag(
                        hscroll_key,
                        ev.position.x,
                        track_screen_left,
                        track_view_w,
                        cx,
                    );
                }),
            );
            div()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .child(table_box)
                .child(inline_bar)
                .into_any_element()
        } else {
            table_box.into_any_element()
        }
    }

    /// 按下宽表横向滚动条轨道或滑块：立即定位或锁定抓手偏移，并开启拖拽会话。
    pub(in crate::editor_view) fn begin_table_hscroll_drag(
        &mut self,
        key: TableScrollKey,
        pointer_x: Pixels,
        track_screen_left: f32,
        track_view_w: f32,
        cx: &mut Context<Self>,
    ) {
        self.clear_block_drag_state();
        let Some(handle) = self.table.hscroll.borrow().get_handle(key) else {
            return;
        };
        let Some(base_geom) = HorizontalScrollbarGeometry::from_scroll_handle(&handle) else {
            return;
        };
        let Some(geom) = base_geom.for_track_width(track_view_w) else {
            return;
        };
        let local_x = f32::from(pointer_x) - track_screen_left - geom.track_pad_x;
        let grab_offset = if geom.contains_thumb_x(local_x) {
            local_x - geom.thumb_left
        } else {
            geom.thumb_w * 0.5
        };
        let new_x = geom.scroll_offset_for_pointer_x(local_x, grab_offset);
        let cur_y = handle.offset().y;
        handle.set_offset(point(px(new_x), cur_y));
        self.table.hscroll_drag = Some(TableHScrollDrag {
            key,
            grab_offset_in_thumb: grab_offset,
            track_screen_left,
            track_view_w,
        });
        cx.notify();
    }

    /// 拖拽宽表横向滚动条滑块期间同步更新对应表格的水平滚动偏移。
    pub fn handle_table_hscroll_drag_move(
        &mut self,
        pointer_x: Pixels,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(drag) = self.table.hscroll_drag else {
            return false;
        };
        let Some(handle) = self.table.hscroll.borrow().get_handle(drag.key) else {
            return true;
        };
        if let Some(base_geom) = HorizontalScrollbarGeometry::from_scroll_handle(&handle)
            && let Some(geom) = base_geom.for_track_width(drag.track_view_w)
        {
            let local_x = f32::from(pointer_x) - drag.track_screen_left - geom.track_pad_x;
            let new_x = geom.scroll_offset_for_pointer_x(local_x, drag.grab_offset_in_thumb);
            let cur_y = handle.offset().y;
            handle.set_offset(point(px(new_x), cur_y));
            cx.notify();
        }
        true
    }

    /// 结束当前宽表横向滚动条滑块拖拽会话。
    pub fn end_table_hscroll_drag(&mut self, cx: &mut Context<Self>) {
        if self.table.hscroll_drag.take().is_some() {
            cx.notify();
        }
    }

    /// 渲染超长宽表的视口吸底悬浮横向滚动条：
    /// 当宽表底端滚出编辑器视口下方且视口内仍有足够可见表格区域时，在可见表格底部边缘悬浮展示横条，
    /// 滚回表格底端时无缝交还给表格自身底部内联横条。
    pub(in crate::editor_view) fn render_sticky_table_scrollbar(
        &self,
        hide_for_drag: bool,
        has_vertical_scrollbar: bool,
        cx: &Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if hide_for_drag {
            return None;
        }
        let vp = self.viewport.scroll_handle.bounds();
        let vp_left = f32::from(vp.origin.x);
        let vp_top = f32::from(vp.origin.y);
        let vp_w = f32::from(vp.size.width);
        let vp_h = f32::from(vp.size.height);
        let cur_editor_y = f32::from(self.viewport.scroll_handle.offset().y);

        let store = self.table.hscroll.borrow();
        for &key in store.rendered_keys() {
            let Some(handle) = store.get_handle(key) else {
                continue;
            };
            let Some(base_geom) = HorizontalScrollbarGeometry::from_scroll_handle(&handle) else {
                continue;
            };
            let b = handle.bounds();
            let live_dy = store.live_editor_dy(key, cur_editor_y);
            let Some(placement) = StickyTableBarPlacement::compute(
                vp_left,
                vp_top,
                vp_w,
                vp_h,
                f32::from(b.origin.x),
                f32::from(b.origin.y) + live_dy,
                f32::from(b.size.width),
                f32::from(b.size.height),
                has_vertical_scrollbar,
            ) else {
                continue;
            };
            let Some(bar_geom) = base_geom.for_track_width(placement.width) else {
                continue;
            };
            let dragging = self.table.hscroll_drag.is_some_and(|d| d.key == key);
            let screen_left = placement.screen_left;
            let bar_w = placement.width;
            let bar = render_table_hscrollbar_strip(
                HScrollbarVisual {
                    id_prefix: "tbl-hsb-sticky",
                    key,
                    geom: bar_geom,
                    dragging,
                    sticky: true,
                    rounded_bottom: false,
                    theme: &self.theme,
                },
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.begin_table_hscroll_drag(key, ev.position.x, screen_left, bar_w, cx);
                }),
            );
            return Some(
                div()
                    .absolute()
                    .left(px(placement.left))
                    .top(px(placement.top))
                    .w(px(placement.width))
                    .h(px(placement.height))
                    .child(bar)
                    .into_any_element(),
            );
        }
        None
    }

    pub(in crate::editor_view) fn render_table_source_card(
        &self,
        start_line: usize,
        end_line: usize,
        base_sz: f32,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let mono_font = self.mono_font();
        let text_primary = self.theme.colors.text_primary.gpui();
        let clamped_end = end_line.min(self.doc.buffer.len_lines());
        if start_line >= clamped_end {
            return div().into_any_element();
        }
        let line_count = clamped_end - start_line;
        let make_back_btn = |id_name: &'static str| {
            div()
                .id((id_name, start_line))
                .px_2()
                .py(px(2.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(self.theme.colors.accent.gpui())
                .bg(self.theme.colors.accent_soft.gpui())
                .text_color(self.theme.colors.accent.gpui())
                .font_weight(FontWeight::MEDIUM)
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .hover(|s| s.opacity(0.85))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.table.active_source = None;
                    this.active_source_block = None;
                    window.focus(&this.focus_handle);
                    cx.notify();
                }))
                .child(ui_icon(
                    UiIcon::ArrowLeft,
                    icon::SM,
                    self.theme.colors.accent.gpui(),
                ))
                .child("表格视图")
        };

        let mut container = div()
            .w_full()
            .min_w_0()
            .my_2()
            .p_3()
            .rounded(px(radius::BUTTON))
            .bg(self.theme.colors.code_bg.gpui())
            .border_1()
            .border_color(self.theme.colors.border.gpui())
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .id(("tbl-src-hdr", start_line))
                    .w_full()
                    .min_w_0()
                    .pb_1p5()
                    .border_b_1()
                    .border_color(self.theme.colors.border_subtle.gpui())
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(self.theme.colors.text_muted.gpui())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child("表格源码 · 点击任意行可直接编辑")
                    .child(make_back_btn("tbl-visual")),
            );

        for li in start_line..clamped_end {
            container = container.child(self.make_live_line(
                LiveLineSpec::raw(li, mono_font.clone(), base_sz * 0.88, text_primary),
                cx,
            ));
        }
        if line_count >= 8 {
            container = container.child(
                div()
                    .w_full()
                    .min_w_0()
                    .pt_1p5()
                    .border_t_1()
                    .border_color(self.theme.colors.border_subtle.gpui())
                    .flex()
                    .flex_row()
                    .justify_end()
                    .text_xs()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(make_back_btn("tbl-visual-btm")),
            );
        }
        container.into_any_element()
    }

    /// 渲染 GFM 表格单元格内容：支持文本、引用链接/图片、本地/远程/Base64 图片与内联 `<svg>`，
    /// 并允许直接点击单元格内的渲染图像弹出独立缩放/拖动预览窗口（不影响单元格文本点击编辑）。
    #[allow(clippy::too_many_arguments)]
    fn render_table_cell_rich_content(
        &self,
        id_base: (&'static str, usize),
        raw: &str,
        cell_source: Option<(usize, Range<usize>)>,
        font: Font,
        italic_font: Font,
        mono_font: Font,
        font_size: f32,
        text_color: Hsla,
        align: HtmlAlign,
        cell_max_w: f32,
        on_link: Option<crate::html_render::LinkClickHandler>,
        pending: &mut RenderPendingJobs,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let text_align = match align {
            HtmlAlign::Center => TextAlign::Center,
            HtmlAlign::Right => TextAlign::Right,
            HtmlAlign::Default | HtmlAlign::Left => TextAlign::Left,
        };
        let link_defs = (!self.doc.link_defs.is_empty()).then_some(&self.doc.link_defs);
        let mut cell_images: Vec<InlineImageSpec> = Vec::new();
        let mut has_non_image_text = false;
        let segments = split_table_cell_br_lines(raw);
        for seg in &segments {
            if line_has_inline_image_hint(seg) {
                let found = extract_inline_images_from_line_with_refs(seg, 0, link_defs);
                if !found.is_empty() {
                    if !segment_is_only_images(seg, &found) {
                        has_non_image_text = true;
                    }
                    cell_images.extend(found);
                    continue;
                }
            }
            if !seg.trim().is_empty() {
                has_non_image_text = true;
            }
        }

        if cell_images.is_empty() {
            if let Some((line_idx, range)) = cell_source {
                return self
                    .make_live_cell_line(
                        line_idx,
                        range,
                        font,
                        italic_font,
                        font_size,
                        1.45,
                        text_color,
                        text_align,
                        cx,
                    )
                    .into_any_element();
            }
            return render_inline_markup_text_with_refs(
                id_base,
                raw,
                font,
                italic_font,
                mono_font,
                font_size,
                1.45,
                text_color,
                &self.theme,
                align,
                on_link,
                link_defs,
            );
        }

        let mut img_row = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .when(align == HtmlAlign::Center, |d| d.justify_center())
            .when(align == HtmlAlign::Right, |d| d.justify_end());

        let max_img_h = 160.0f32;
        let max_img_w = cell_max_w.max(60.0);
        let pop_bg = self.theme.colors.popup_bg.with_alpha(230).gpui();
        let pop_border = self.theme.colors.border.gpui();
        let pop_fg = self.theme.colors.text_primary.gpui();
        let pop_hover = self.theme.colors.accent_soft.gpui();

        for (img_ix, spec) in cell_images.iter().enumerate() {
            let thumb_id =
                ElementId::Name(format!("{}-img-{}-{}", id_base.0, id_base.1, img_ix).into());
            let group_name: SharedString =
                format!("{}-img-grp-{}-{}", id_base.0, id_base.1, img_ix).into();

            enum CellImgReady {
                Ready {
                    el: gpui::AnyElement,
                    source: PreviewImageSource,
                    title: String,
                    initial_image: Option<Arc<RenderImage>>,
                    initial_size: Option<(f32, f32)>,
                    display_size: (f32, f32),
                },
                Chip(String),
            }

            let state = if is_raw_svg_markup(&spec.url) {
                match resolve_cached_inline_svg(&spec.url, &mut pending.remote_images) {
                    RemoteOrDataImageState::Ready(img, sz) => {
                        let (mut w, mut h) = compute_inline_strip_img_size(
                            (sz.width, sz.height),
                            &spec.style_hints,
                            max_img_w,
                        );
                        if h > max_img_h {
                            let s = max_img_h / h;
                            h = max_img_h;
                            w = (w * s).max(1.0);
                        }
                        CellImgReady::Ready {
                            el: gpui::img(img.clone())
                                .id(ElementId::Name(
                                    format!("{}-img-tex-{}-{}", id_base.0, id_base.1, img_ix)
                                        .into(),
                                ))
                                .w(px(w))
                                .h(px(h))
                                .rounded(px(4.0))
                                .into_any_element(),
                            source: PreviewImageSource::InlineSvg(Arc::from(spec.url.as_str())),
                            title: if spec.alt.is_empty() {
                                "SVG 矢量图".to_string()
                            } else {
                                spec.alt.clone()
                            },
                            initial_image: Some(img),
                            initial_size: Some((sz.width, sz.height)),
                            display_size: (w, h),
                        }
                    }
                    RemoteOrDataImageState::Loading => CellImgReady::Chip("加载中…".to_string()),
                    RemoteOrDataImageState::Failed(_) => CellImgReady::Chip("SVG 失败".to_string()),
                }
            } else {
                match zeroview_export::classify_image_source(&spec.url) {
                    zeroview_export::ImageSourceKind::Local => {
                        match resolve_cached_local_image(
                            self.doc.path.as_deref(),
                            &spec.url,
                            &mut pending.probes,
                        ) {
                            LocalImageState::Ready { path, size } => {
                                let title = if !spec.alt.is_empty() {
                                    spec.alt.clone()
                                } else {
                                    path.file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or(&spec.url)
                                        .to_string()
                                };
                                let init_sz = size
                                    .filter(|(w, h)| *w > 0 && *h > 0)
                                    .map(|(w, h)| (w as f32, h as f32));
                                let (el, disp) = if let Some((iw, ih)) = init_sz {
                                    let (mut w, mut h) = compute_inline_strip_img_size(
                                        (iw, ih),
                                        &spec.style_hints,
                                        max_img_w,
                                    );
                                    if h > max_img_h {
                                        let s = max_img_h / h;
                                        h = max_img_h;
                                        w = (w * s).max(1.0);
                                    }
                                    (
                                        fast_local_img(path.clone())
                                            .w(px(w))
                                            .h(px(h))
                                            .rounded(px(4.0))
                                            .into_any_element(),
                                        (w, h),
                                    )
                                } else {
                                    (
                                        fast_local_img(path.clone())
                                            .max_w(px(max_img_w))
                                            .max_h(px(max_img_h))
                                            .rounded(px(4.0))
                                            .into_any_element(),
                                        (max_img_w.min(120.0), 80.0),
                                    )
                                };
                                CellImgReady::Ready {
                                    el,
                                    source: PreviewImageSource::LocalPath(path),
                                    title,
                                    initial_image: None,
                                    initial_size: init_sz,
                                    display_size: disp,
                                }
                            }
                            LocalImageState::Loading => CellImgReady::Chip("加载中…".to_string()),
                            LocalImageState::Missing => {
                                CellImgReady::Chip(if spec.alt.is_empty() {
                                    "图片缺失".to_string()
                                } else {
                                    format!("图片缺失：{}", spec.alt)
                                })
                            }
                        }
                    }
                    kind @ (zeroview_export::ImageSourceKind::RemoteHttp(_)
                    | zeroview_export::ImageSourceKind::DataUri(_)) => {
                        match resolve_cached_remote_or_data_image(
                            &spec.url,
                            &mut pending.remote_images,
                        ) {
                            RemoteOrDataImageState::Ready(img, sz) => {
                                let (mut w, mut h) = compute_inline_strip_img_size(
                                    (sz.width, sz.height),
                                    &spec.style_hints,
                                    max_img_w,
                                );
                                if h > max_img_h {
                                    let s = max_img_h / h;
                                    h = max_img_h;
                                    w = (w * s).max(1.0);
                                }
                                let source = match &kind {
                                    zeroview_export::ImageSourceKind::RemoteHttp(u) => {
                                        PreviewImageSource::RemoteHttp(Arc::from(u.as_str()))
                                    }
                                    zeroview_export::ImageSourceKind::DataUri(_) => {
                                        PreviewImageSource::DataUri(Arc::from(spec.url.as_str()))
                                    }
                                    zeroview_export::ImageSourceKind::Local => unreachable!(),
                                };
                                let title = if !spec.alt.is_empty() {
                                    spec.alt.clone()
                                } else {
                                    summarize_data_uri(&spec.url)
                                        .map(|s| format!("Base64 {}", s.format_label))
                                        .unwrap_or_else(|| "图片".to_string())
                                };
                                CellImgReady::Ready {
                                    el: gpui::img(img.clone())
                                        .id(ElementId::Name(
                                            format!(
                                                "{}-img-tex-{}-{}",
                                                id_base.0, id_base.1, img_ix
                                            )
                                            .into(),
                                        ))
                                        .w(px(w))
                                        .h(px(h))
                                        .rounded(px(4.0))
                                        .into_any_element(),
                                    source,
                                    title,
                                    initial_image: Some(img),
                                    initial_size: Some((sz.width, sz.height)),
                                    display_size: (w, h),
                                }
                            }
                            RemoteOrDataImageState::Loading => {
                                CellImgReady::Chip("加载中…".to_string())
                            }
                            RemoteOrDataImageState::Failed(_) => {
                                CellImgReady::Chip("加载失败".to_string())
                            }
                        }
                    }
                }
            };

            match state {
                CellImgReady::Ready {
                    el,
                    source,
                    title,
                    initial_image,
                    initial_size,
                    display_size,
                } => {
                    let show_pop = display_size.0 >= 28.0 && display_size.1 >= 24.0;
                    let pop_btn_id = ElementId::Name(
                        format!("{}-img-pop-{}-{}", id_base.0, id_base.1, img_ix).into(),
                    );
                    img_row = img_row.child(
                        div()
                            .id(thumb_id)
                            .group(group_name.clone())
                            .relative()
                            .flex()
                            .flex_shrink_0()
                            .child(el)
                            .when(show_pop, |d| {
                                d.child(
                                    div()
                                        .id(pop_btn_id)
                                        .absolute()
                                        .top(px(4.0))
                                        .right(px(4.0))
                                        .w(px(22.0))
                                        .h(px(20.0))
                                        .rounded(px(4.0))
                                        .bg(pop_bg)
                                        .border_1()
                                        .border_color(pop_border)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .opacity(0.0)
                                        .group_hover(group_name, |s| s.opacity(1.0))
                                        .hover(move |s| s.bg(pop_hover))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.table.suppress_cell_click = true;
                                            }),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.table.suppress_cell_click = true;
                                            this.open_image_preview_window(
                                                source.clone(),
                                                title.clone(),
                                                initial_image.clone(),
                                                initial_size,
                                                cx,
                                            );
                                        }))
                                        .child(ui_icon(UiIcon::PopOut, 12.0, pop_fg)),
                                )
                            }),
                    );
                }
                CellImgReady::Chip(label) => {
                    img_row = img_row.child(
                        div()
                            .px_1p5()
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(self.theme.colors.code_bg.gpui())
                            .border_1()
                            .border_color(self.theme.colors.border_subtle.gpui())
                            .text_xs()
                            .text_color(self.theme.colors.text_muted.gpui())
                            .child(label),
                    );
                }
            }
        }

        if !has_non_image_text {
            if let Some((line_idx, range)) = cell_source {
                return img_row
                    .relative()
                    .child(self.block_selection_probe(line_idx, range, 4.0, true))
                    .into_any_element();
            }
            return img_row.into_any_element();
        }

        let text_el = if let Some((line_idx, range)) = cell_source {
            self.make_live_cell_line(
                line_idx,
                range,
                font,
                italic_font,
                font_size,
                1.45,
                text_color,
                text_align,
                cx,
            )
            .into_any_element()
        } else {
            render_inline_markup_text_with_refs(
                id_base,
                raw,
                font,
                italic_font,
                mono_font,
                font_size,
                1.45,
                text_color,
                &self.theme,
                align,
                on_link,
                link_defs,
            )
        };
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(text_el)
            .child(img_row)
            .into_any_element()
    }
}

/// 判断 GFM 表格是否应启用横向滚动：
/// - 当每列按最小可读宽（84px）仍超出容器宽时必定启用；
/// - 当列数达到 6 列及以上、估算总宽超出容器宽且均分列宽低于 152px 时启用，避免 6–10 列宽表被压成极窄竖条。
pub(in crate::editor_view) fn should_use_horizontal_table_scroll(
    cols: usize,
    total_est: f32,
    max_w: f32,
) -> bool {
    if cols <= 1 || !total_est.is_finite() || !max_w.is_finite() || max_w <= 0.0 {
        return false;
    }
    if (cols as f32 * 84.0) > max_w {
        return true;
    }
    cols >= 6 && total_est > max_w && (max_w / cols as f32) < 152.0
}

/// 估算表格单元格视觉宽度，防止包含大体积 Base64/`<svg>` 图片的单元格触发整串 Unicode 宽度扫描并撑爆列宽；
/// 同时按 `<br>` 分行取最长行并剥离链接 URL 等隐藏标记，避免链接列或换行单元格虚胖。
pub(in crate::editor_view) fn safe_table_cell_display_width(cell: &str) -> usize {
    if cell.len() > 256 && line_has_inline_image_hint(cell) {
        return 24;
    }
    if cell.len() > 2048 {
        return 52;
    }
    if !cell
        .as_bytes()
        .iter()
        .any(|&b| matches!(b, b'<' | b'[' | b'*' | b'_' | b'`' | b'~' | b'='))
    {
        return cell.width();
    }
    split_table_cell_br_lines(cell)
        .into_iter()
        .map(|seg| zeroview_core::strip_inline_markdown(seg.trim()).width())
        .max()
        .unwrap_or(0)
}

fn segment_is_only_images(seg: &str, specs: &[InlineImageSpec]) -> bool {
    let mut cursor = 0usize;
    for spec in specs {
        let s = spec.full_range.start.min(seg.len());
        let e = spec.full_range.end.min(seg.len());
        if s > cursor
            && seg.is_char_boundary(cursor)
            && seg.is_char_boundary(s)
            && !seg[cursor..s].trim().is_empty()
        {
            return false;
        }
        cursor = cursor.max(e);
    }
    !(cursor < seg.len() && seg.is_char_boundary(cursor) && !seg[cursor..].trim().is_empty())
}
