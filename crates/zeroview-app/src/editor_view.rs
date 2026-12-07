use crate::actions::*;
use crate::block_drag::{
    BLOCK_DRAG_ACTIVATE_DISTANCE, BlockDrag, BlockGapAnim, BlockSettle, VisibleDropItemGeometry,
    block_handle_layout, build_block_grip_dots, compute_block_drag_autoscroll_delta,
    extract_block_drag_summary, hit_test_editor_block_drop, render_block_drag_gap_slot,
    render_block_drag_ghost, should_commit_block_drag,
};
use crate::html_render::{
    DimHint, HtmlRenderer, ImgStyleHints, LinkClickHandler, compute_html_img_display_size,
    parse_img_style_hints, parse_shields_badge_fallback, render_inline_markup_text,
    render_shields_badge_pill, split_table_cell_br_lines,
};
use crate::icons::{UiIcon, ui_icon};
use crate::image_fast::{
    ImageProbeKey, LocalImageState, RemoteImageRequest, RemoteOrDataImageState, fast_local_img,
    resolve_cached_local_image, resolve_cached_remote_or_data_image, retry_remote_image,
    spawn_image_probes, spawn_remote_image_loads,
};
use crate::math_render::{MathElement, math_serif_font};
use crate::mermaid::{
    MermaidCacheState, MermaidRenderJob, lookup_cached_mermaid, spawn_mermaid_renders,
};
use crate::syntax::{HighlightJob, SyntaxEngine, spawn_highlight_jobs};
use crate::text_input::{SimpleInputEvent, SimpleTextInput};
use crate::theme_ext::RgbaExt;
use gpui::{
    App, AvailableSpace, Bounds, BoxShadow, ClipboardEntry, ClipboardItem, Context, CursorStyle,
    Element, ElementId, ElementInputHandler, Entity, EntityInputHandler, EventEmitter,
    ExternalPaths, FocusHandle, Focusable, Font, FontFeatures, FontStyle, FontWeight,
    GlobalElementId, Hsla, InspectorElementId, InteractiveElement, IntoElement, LayoutId,
    Modifiers, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PaintQuad, Pixels, Point, ScrollDelta, ScrollHandle, ScrollWheelEvent, SharedString,
    StrikethroughStyle, Style, Subscription, TextAlign, TextRun, Timer, UTF16Selection,
    UnderlineStyle, Window, WrappedLine, div, fill, hsla, point, prelude::*, px, relative, size,
};
use smallvec::SmallVec;
use std::cell::{Cell, RefCell};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use unicode_width::UnicodeWidthStr;
use zeroview_core::{
    BlockEditDelta, BlockKind, CoalesceKind, DiskProbeResult, DiskStamp, Document, FindMatch,
    HtmlAlign, HtmlNode, INLINE_PARSE_MAX_BYTES, InlineSpanKind, InlineStyle, LineProjectionOpts,
    MarkdownBlock, OutlineDropPosition, OutlineMoveOutcome, ParsedDiskSnapshot, ProjectedLine,
    ReloadOutcome, TableAlign, TableModel, TextBuffer, ViewMode, VirtualHeightIndex,
    build_editor_drop_items, editor_drag_unit_at_block, html_to_markdown_if_rich, parse_html_nodes,
    parse_inline_spans, preview_editor_block_move, resolve_editor_drag_source,
    strip_markdown_to_plain_text, visible_line_content_start,
};
use zeroview_export::{
    ImageSourceKind, classify_image_source, format_image_ref, import_image_file, is_image_path,
    markdown_to_html_fragment, resolve_image_path, save_rgba_png,
};
use zeroview_theme::Theme;
use zeroview_workspace::AppConfig;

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
    press: Point<Pixels>,
    /// 最近一次指针位置。
    pointer: Point<Pixels>,
    /// 被拖行高（行）/ 被拖列宽（列）。
    extent: f32,
    /// 拖动开始时各槽位的位置与厚度快照（行：top/height，列：left/width）。
    slots: Vec<(f32, f32)>,
    /// 被拖元素换到末尾后的自然槽位（行：top，列：left）。
    end_slot: f32,
    /// 其余行/列的让位位移，逐帧缓动到目标值。
    shifts: Vec<f32>,
}

impl TableDrag {
    /// 被拖元素当前的视觉偏移（相对它换到末尾后的自然槽位）。
    fn drag_offset(&self) -> f32 {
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
struct TableSettle {
    block_ix: usize,
    axis: TableDragAxis,
    /// 松手后的最终下标（取消拖动时就是原下标）。
    ix: usize,
    /// 相对最终槽位的剩余位移，逐帧衰减到 0。
    offset: f32,
}

/// 表格行/列的实测布局（窗口坐标，上一帧由探针写入）。
#[derive(Clone, Debug, Default)]
struct TableLayoutInfo {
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
enum ProbeKind {
    Row,
    Col,
}

/// 零尺寸探针元素：在 prepaint 时把自身布局位置写进 `TableLayoutInfo`，
/// 供表格拖动计算行高、列宽与落点（GPUI 没有可直接查询子元素 bounds 的 API）。
struct SlotProbe {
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

/// Mermaid 图表的查看状态：缩放倍数与平移偏移。
#[derive(Clone, Copy, Debug)]
pub struct MermaidView {
    pub zoom: f32,
    /// 位图已按这个倍数栅格化；滚轮期间只拉伸显示，停下后才追上 zoom。
    pub committed_zoom: f32,
    /// 缩放代钩：每次滚轮递增，迟到的重栅格化据此丢弃自己。
    pub render_epoch: u64,
    pub pan_x: f32,
    pub pan_y: f32,
}

impl Default for MermaidView {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            committed_zoom: 1.0,
            render_epoch: 0,
            pan_x: 0.0,
            pan_y: 0.0,
        }
    }
}

/// 拖动 Mermaid 图表的起点：指针起点 + 当时的平移量。
#[derive(Clone, Copy, Debug)]
struct MermaidPan {
    block_ix: usize,
    origin: Point<Pixels>,
    start: (f32, f32),
}

/// 编辑器画布右键上下文菜单请求快照。
#[derive(Clone, Debug, PartialEq)]
pub struct EditorContextMenuRequest {
    pub position: Point<Pixels>,
    pub has_selection: bool,
    pub in_code_block: bool,
    pub is_read_only: bool,
    pub is_paragraph: bool,
    pub link_url: Option<String>,
    pub table_cell: Option<ActiveTableCell>,
    pub table_col_count: usize,
    pub heading_level: Option<u8>,
    pub in_blockquote: bool,
    pub in_list: bool,
}

/// 请求在代码块卡片头语言按钮位置弹出顶层可搜索语言选择器。
#[derive(Clone, Debug, PartialEq)]
pub struct CodeLangPickerRequest {
    pub doc_id: u64,
    pub edit_revision: u64,
    pub block_index: usize,
    pub current_lang: String,
    pub position: Point<Pixels>,
}

/// 请求在标题左侧 `Hx` 徽标处弹出顶层标题级别选择器。
#[derive(Clone, Debug, PartialEq)]
pub struct HeadingLevelPickerRequest {
    pub doc_id: u64,
    pub edit_revision: u64,
    pub line_idx: usize,
    pub current_level: u8,
    pub position: Point<Pixels>,
}

#[derive(Clone, Debug)]
pub enum EditorEvent {
    DocumentChanged,
    OpenExternalFile(PathBuf),
    Notify(String),
    /// 编辑器视口或光标对应的大纲标题索引变更（`None` 表示位于首个标题之前或文档无大纲）。
    OutlineFocusChanged(Option<usize>),
    /// 请求在编辑器画布指定窗口坐标弹出动态右键上下文菜单。
    OpenContextMenu(EditorContextMenuRequest),
    /// 请求在代码块卡片头语言按钮处弹出顶层语言下拉选择器。
    OpenCodeLangPicker(CodeLangPickerRequest),
    /// 请求在标题左侧 `Hx` 徽标处弹出顶层标题级别选择器。
    OpenHeadingLevelPicker(HeadingLevelPickerRequest),
}

impl EventEmitter<EditorEvent> for MarkdownEditor {}

#[derive(Clone)]
pub struct LineLayoutRecord {
    pub line_index: usize,
    pub buffer_range: Range<usize>,
    pub projected: ProjectedLine,
    pub bounds: Bounds<Pixels>,
    pub line_height: Pixels,
    pub wrapped_lines: SmallVec<[WrappedLine; 1]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingScroll {
    TopOfBlock(usize),
    EnsureBlockVisible(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ModeSwitchAnchor {
    Top,
    Bottom,
    CursorLine {
        line_idx: usize,
        block_ix: usize,
        rel_y: f32,
        frac_in_block: f32,
    },
    ViewportTop {
        block_ix: usize,
        frac_in_block: f32,
        top_line_idx: Option<(usize, f32)>,
    },
}

/// 将字节偏移钳位至合法 UTF-8 字符边界，并在 `LivePreview` 下避让标题/列表/引用的隐藏前缀区间
/// `[line_start..content_start)`，防止光标落入 `# ` / `- ` / `> ` 内部造成“隐身”或输入错位；
/// `ViewMode::Source` 下 `visible_line_content_start` 返回 `line_start`，保持原位不变。
pub(crate) fn clamp_offset_out_of_hidden_prefix(doc: &Document, offset: usize) -> usize {
    let clamped = doc.buffer.clamp_byte_to_char_boundary(offset);
    let line_idx = doc.buffer.byte_to_line(clamped);
    let content_start = visible_line_content_start(doc, line_idx);
    clamped.max(content_start)
}

/// 切换视图模式后，若已回到 `LivePreview` 且当前选区处于折叠态，则将光标钳位出隐藏前缀，
/// 避免在源码模式下光标位于 `#` / `-` / `>` 前切回实时预览后隐身。
fn clamp_collapsed_cursor_after_mode_switch(doc: &mut Document) {
    if doc.view_mode == ViewMode::LivePreview && doc.selection.is_collapsed() {
        let cur = doc.cursor_byte();
        let safe = clamp_offset_out_of_hidden_prefix(doc, cur);
        if safe != cur {
            doc.set_cursor(safe, false);
        }
    }
}

/// 在 `ProjectedLine` 样式段中严格查找覆盖 `disp` 的非空链接目标（过滤空目标或纯空白 URL）。
fn strict_link_at_display_offset(projected: &ProjectedLine, disp: usize) -> Option<String> {
    for run in &projected.runs {
        if disp >= run.display_range.start && disp < run.display_range.end {
            return run.style.link_url.clone().filter(|u| !u.trim().is_empty());
        }
    }
    None
}

/// 计算画布非表格区域右键后的目标光标偏移：
/// - 若当前已有非空选区且命中点位于选区范围内（含边界），返回 `None` 保留原选区；
/// - 否则返回新光标偏移（`LivePreview` 下若落入隐藏前缀则归位至 `visible_line_content_start`）。
fn resolve_right_click_cursor_target(doc: &Document, hit_offset: usize) -> Option<usize> {
    let clamped = doc.buffer.clamp_byte_to_char_boundary(hit_offset);
    let cur_range = doc
        .buffer
        .clamp_range_to_char_boundary(doc.selection.range());
    if !cur_range.is_empty() && clamped >= cur_range.start && clamped <= cur_range.end {
        return None;
    }
    Some(clamp_offset_out_of_hidden_prefix(doc, clamped))
}

/// 将文档块类型映射为右键菜单所需的块元数据 `(heading_level, in_blockquote, in_list, is_paragraph)`。
/// 仅当当前块为普通段落或空行时将 `is_paragraph` 置为 `true`，避免在数学块/HTML 块/Frontmatter/图片块上误勾「正文」。
fn classify_block_for_context_menu(kind: &BlockKind) -> (Option<u8>, bool, bool, bool) {
    match kind {
        BlockKind::Heading { level, .. } => (Some(*level), false, false, false),
        BlockKind::Blockquote { .. } => (None, true, false, false),
        BlockKind::ListItem { .. } => (None, false, true, false),
        BlockKind::Paragraph { .. } | BlockKind::BlankLine => (None, false, false, true),
        _ => (None, false, false, false),
    }
}

/// 提取表格单元格 Markdown 文本中的第一个可点击超链接地址：
/// 逐段按 `<br>` 拆分后复用 `parse_inline_spans`，仅匹配 `InlineSpanKind::Link` 且 `url` 非空的项，
/// 避免误把图片 `![alt](pic.png)` 判为链接，并自动跳过行内代码同时支持 `[![](badge.png)](url)` 与 `[](url)`。
fn first_link_in_markdown_cell(raw: &str) -> Option<String> {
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
fn doc_table_insert_row_relative(doc: &mut Document, cell: ActiveTableCell, below: bool) -> bool {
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
fn doc_table_delete_row_at(doc: &mut Document, cell: ActiveTableCell) -> bool {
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
fn doc_table_insert_col_relative(doc: &mut Document, cell: ActiveTableCell, right: bool) -> bool {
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
fn doc_table_delete_col_at(doc: &mut Document, cell: ActiveTableCell) -> bool {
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

/// Computes the clamped negative `offset.y` placing `target_unscrolled_y` at `vp_top + rel_y`.
fn resolve_anchor_scroll_offset(
    target_unscrolled_y: f32,
    vp_top: f32,
    rel_y: f32,
    max_scroll: f32,
) -> f32 {
    let desired_scrolled = (target_unscrolled_y - vp_top - rel_y).clamp(0.0, max_scroll.max(0.0));
    -desired_scrolled
}

/// 根据视口高度与行高计算编辑器动态上下留白 `(top_pad, bottom_pad)`。
/// 打字机模式开启时按视口半高留白，确保文档首行与末行均可平稳滚动到视口垂直中线；
/// 首次布局尚未知视口高度（`<= 40px`）时安全回退默认留白。
pub(crate) fn compute_typewriter_padding(
    viewport_height: f32,
    line_height: f32,
    enabled: bool,
) -> (f32, f32) {
    if !enabled {
        return (32.0, 140.0);
    }
    if viewport_height > 40.0 {
        let top = (viewport_height * 0.5 - line_height * 0.5).max(80.0);
        let bottom = top + 40.0;
        (top, bottom)
    } else {
        (260.0, 340.0)
    }
}

/// 计算打字机模式下将当前视觉行 `(line_top, line_bot)`（屏幕坐标）居中至视口中线所需的滚动偏移。
/// 带 `1.5px` 死区防微抖，并将目标偏移钳位在 `[-max_scroll.max(0.0), 0.0]` 内。
pub(crate) fn compute_typewriter_scroll_offset(
    cur_offset_y: f32,
    line_top: f32,
    line_bot: f32,
    vp_top: f32,
    vp_h: f32,
    max_scroll: f32,
) -> Option<f32> {
    if vp_h <= 1.0 {
        return None;
    }
    let cursor_mid = (line_top + line_bot) * 0.5;
    let vp_mid = vp_top + vp_h * 0.5;
    let delta = vp_mid - cursor_mid;
    if delta.abs() <= 1.5 {
        return None;
    }
    let next_y = (cur_offset_y + delta).clamp(-max_scroll.max(0.0), 0.0);
    if (next_y - cur_offset_y).abs() > 0.5 {
        Some(next_y)
    } else {
        None
    }
}

/// 计算空行恒定像素高度（固定 `1.0x` 行高，下限 `16px`），
/// 保证估算高度与渲染高度完全一致，消除光标经过空行时的垂直跳变。
pub(crate) fn blank_line_height_px(base_font_size: f32, line_height_mult: f32) -> f32 {
    (base_font_size * line_height_mult).max(16.0)
}

/// 判断 `PendingScroll::EnsureBlockVisible` 在构建虚拟滚动窗口前是否需要跨屏预滚动，
/// 并返回预滚动后的目标 `scrolled`（非负滚动量）。
///
/// - 目标块已完全落在当前视口内（或超高块已部分覆盖视口）时返回 `None`，保留常规同屏微调逻辑；
/// - 目标块落在当前视口外时，在构建 `(win_first, win_last)` 前提前推进滚动偏移，
///   确保目标块首帧即被挂载，防止旧窗口触发 `snap_viewport_to_blocks` 将视口拉回原处：
///   - 打字机模式开启时预居中至 `(block_top + block_h * 0.5 - vp_h * 0.5)`；
///   - 未开启打字机模式时预滚至 `block_top`；均钳位到 `[0.0, max_scroll.max(0.0)]`。
pub(crate) fn compute_ensure_visible_prescroll(
    scrolled: f32,
    vp_h: f32,
    block_top: f32,
    block_h: f32,
    max_scroll: f32,
    typewriter_mode: bool,
) -> Option<f32> {
    if vp_h <= 1.0 {
        return None;
    }
    let h = block_h.max(0.0);
    let block_bot = block_top + h;
    let vp_bot = scrolled + vp_h;
    let fully_visible = block_top >= scrolled - 1.0 && block_bot <= vp_bot + 1.0;
    let tall_block_partially_visible =
        h > vp_h - 16.0 && block_bot > scrolled + 1.0 && block_top < vp_bot - 1.0;
    if fully_visible || tall_block_partially_visible {
        return None;
    }
    let raw_target = if typewriter_mode {
        block_top + h * 0.5 - vp_h * 0.5
    } else {
        block_top
    };
    let target = raw_target.clamp(0.0, max_scroll.max(0.0));
    if (target - scrolled).abs() > 0.5 {
        Some(target)
    } else {
        None
    }
}

/// 查找跳转落点所在块的自动展开策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockRevealTarget {
    SourceBlock(usize),
    TableSource { start_line: usize, end_line: usize },
    None,
}

/// 根据行号在有序块列表中二分定位应切换为源码展示的块目标。
fn resolve_block_reveal_target(blocks: &[MarkdownBlock], line: usize) -> BlockRevealTarget {
    let ix = blocks.partition_point(|b| b.line_range.end <= line);
    let Some(block) = blocks.get(ix).filter(|b| line >= b.line_range.start) else {
        return BlockRevealTarget::None;
    };
    match &block.kind {
        BlockKind::Frontmatter { .. } | BlockKind::HtmlBlock { .. } => {
            BlockRevealTarget::SourceBlock(ix)
        }
        BlockKind::CodeBlock { lang, .. }
            if lang
                .as_deref()
                .is_some_and(|l| l.trim().eq_ignore_ascii_case("mermaid")) =>
        {
            BlockRevealTarget::SourceBlock(ix)
        }
        BlockKind::Table { .. } => BlockRevealTarget::TableSource {
            start_line: block.line_range.start,
            end_line: block.line_range.end,
        },
        _ => BlockRevealTarget::None,
    }
}

/// 结合视口顶部标题与光标所在标题计算 Scroll Spy 大纲焦点：
/// 已滚到底部且光标落在更靠后标题时保留光标标题，否则跟随视口顶部标题。
fn resolve_scroll_spy_outline_idx(
    top_idx: Option<usize>,
    cursor_idx: Option<usize>,
    at_bottom: bool,
) -> Option<usize> {
    if at_bottom {
        match (top_idx, cursor_idx) {
            (Some(t), Some(c)) => Some(t.max(c)),
            (None, c) => c,
            (t, None) => t,
        }
    } else {
        top_idx
    }
}

fn table_row_line_index(block: &MarkdownBlock, cell: ActiveTableCell) -> usize {
    if cell.is_header {
        block.line_range.start
    } else {
        (block.line_range.start + 2 + cell.row_ix).min(block.line_range.end.saturating_sub(1))
    }
}

fn table_cell_fraction(block: &MarkdownBlock, cell: ActiveTableCell) -> f32 {
    let total_visual = match &block.kind {
        BlockKind::Table { model, .. } => (model.rows.len() + 1).max(1),
        _ => block.line_range.len().max(1),
    };
    let visual_ix = if cell.is_header { 0 } else { cell.row_ix + 1 };
    (visual_ix as f32 / total_visual as f32).clamp(0.0, 1.0)
}

fn block_fraction_for_line(block: &MarkdownBlock, line_idx: usize) -> f32 {
    if let BlockKind::Table { model, .. } = &block.kind {
        let total_visual = (model.rows.len() + 1).max(1);
        let visual_ix = if line_idx <= block.line_range.start + 1 {
            0
        } else {
            (line_idx - (block.line_range.start + 2) + 1).min(model.rows.len())
        };
        return (visual_ix as f32 / total_visual as f32).clamp(0.0, 1.0);
    }
    let len = block.line_range.len().max(1);
    ((line_idx.saturating_sub(block.line_range.start)) as f32 / len as f32).clamp(0.0, 1.0)
}

#[derive(Clone, Copy, Debug)]
struct ScrollbarDrag {
    grab_offset_in_thumb: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ScrollbarGeometry {
    view_h: f32,
    max_scroll: f32,
    offset_y: f32,
    track_pad_y: f32,
    track_h: f32,
    thumb_top: f32,
    thumb_h: f32,
    thumb_travel: f32,
}

impl ScrollbarGeometry {
    /// Computes thumb size and vertical offset metrics for a scrollable viewport.
    fn compute(view_h: f32, max_scroll: f32, offset_y: f32) -> Option<Self> {
        if view_h <= 1.0 || max_scroll <= 1.0 {
            return None;
        }
        let track_pad_y = 6.0_f32;
        let track_h = (view_h - track_pad_y * 2.0).max(1.0);
        let total_h = view_h + max_scroll;
        let thumb_h = ((view_h / total_h) * track_h).clamp(28.0_f32.min(track_h), track_h);
        let thumb_travel = (track_h - thumb_h).max(0.0);
        let scrolled = (-offset_y).clamp(0.0, max_scroll);
        let ratio = (scrolled / max_scroll).clamp(0.0, 1.0);
        let thumb_top = ratio * thumb_travel;
        Some(Self {
            view_h,
            max_scroll,
            offset_y,
            track_pad_y,
            track_h,
            thumb_top,
            thumb_h,
            thumb_travel,
        })
    }

    fn from_scroll_handle(handle: &ScrollHandle) -> Option<Self> {
        Self::compute(
            f32::from(handle.bounds().size.height),
            f32::from(handle.max_offset().height),
            f32::from(handle.offset().y),
        )
    }

    fn snapshot(&self) -> (f32, f32, f32) {
        let scrolled = (-self.offset_y).clamp(0.0, self.max_scroll);
        (self.view_h, self.max_scroll, -scrolled)
    }

    fn snapshot_of(handle: &ScrollHandle) -> (f32, f32, f32) {
        Self::from_scroll_handle(handle)
            .map(|g| g.snapshot())
            .unwrap_or((0.0, 0.0, 0.0))
    }

    fn contains_thumb_y(&self, local_y: f32) -> bool {
        local_y >= self.thumb_top && local_y <= self.thumb_top + self.thumb_h
    }

    fn scroll_offset_for_pointer_y(&self, local_y: f32, grab_offset: f32) -> f32 {
        if self.thumb_travel <= 0.0 || self.max_scroll <= 0.0 {
            return 0.0;
        }
        let new_thumb_top = (local_y - grab_offset).clamp(0.0, self.thumb_travel);
        let ratio = (new_thumb_top / self.thumb_travel).clamp(0.0, 1.0);
        -(ratio * self.max_scroll)
    }
}

/// 块的粗略“身份”：类型 + 行数 + 字节长度。
/// 内容未变时可直接沿用上一帧的高度，避免编辑时全量重估。
type BlockSig = (u8, u32, u32);

/// 用户自选字族：把平台惯用字族放进 fallback 列表，
/// 避免选中只有拉丁字形的字体后中文变成豆腐块。
/// 若平台无需显式 fallback（如 macOS 依赖 CoreText 原生级联表），则保持 `fallbacks = None`。
fn user_font(family: &str, fallbacks: &[&str]) -> gpui::Font {
    let mut font = gpui::font(family.to_string());
    if fallbacks.is_empty() {
        return font;
    }
    let mut families = vec![family.to_string()];
    families.extend(
        fallbacks
            .iter()
            .filter(|name| !name.eq_ignore_ascii_case(family))
            .map(|name| (*name).to_string()),
    );
    font.fallbacks = Some(gpui::FontFallbacks::from_fonts(families));
    font
}

fn platform_body_fallbacks() -> &'static [&'static str] {
    #[cfg(target_os = "windows")]
    const FAMILIES: &[&str] = &["Microsoft YaHei UI", "Segoe UI", "Arial"];
    // macOS 下 CoreText 原生级联表已包含 PingFang.ttc 并能按字重自动匹配（如 Semibold）；
    // 显式写入 "PingFang SC" 会被 gpui 0.2.2 的 CTFontDescriptorCreateWithNameAndSize 解析到
    // 字形编号表（GID）不兼容的 PingFangUI.ttc，并与已缓存的 PingFang.ttc 发生 PostScript 名冲突导致中文乱码。
    #[cfg(target_os = "macos")]
    const FAMILIES: &[&str] = &[];
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    const FAMILIES: &[&str] = &["Noto Sans CJK SC", "DejaVu Sans"];
    FAMILIES
}

fn platform_mono_fallbacks() -> &'static [&'static str] {
    #[cfg(target_os = "windows")]
    const FAMILIES: &[&str] = &["Consolas", "Cascadia Mono"];
    // macOS 下同样保留 CoreText 原生级联表，避免覆盖系统回退链与字重匹配。
    #[cfg(target_os = "macos")]
    const FAMILIES: &[&str] = &[];
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    const FAMILIES: &[&str] = &["DejaVu Sans Mono", "Noto Sans Mono"];
    FAMILIES
}

fn resolve_body_font(theme: &Theme, config: &AppConfig) -> Font {
    // 用户在偏好设置里选了字族时直接用它，主题的 sans_font 只作为默认值。
    if let Some(family) = config.body_font.as_deref().filter(|f| !f.is_empty()) {
        return user_font(family, platform_body_fallbacks());
    }
    #[cfg(target_os = "windows")]
    let family = theme.sans_font.clone();
    #[cfg(target_os = "macos")]
    let family = if theme.sans_font == "Microsoft YaHei UI" {
        "PingFang SC".to_string()
    } else {
        theme.sans_font.clone()
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let family = if theme.sans_font == "Microsoft YaHei UI" {
        "Noto Sans CJK SC".to_string()
    } else {
        theme.sans_font.clone()
    };
    gpui::font(family)
}

fn resolve_mono_font(theme: &Theme, config: &AppConfig) -> Font {
    if let Some(family) = config.code_font.as_deref().filter(|f| !f.is_empty()) {
        return user_font(family, platform_mono_fallbacks());
    }
    #[cfg(target_os = "windows")]
    let family = theme.mono_font.clone();
    #[cfg(target_os = "macos")]
    let family = if theme.mono_font == "Consolas" {
        "Menlo".to_string()
    } else {
        theme.mono_font.clone()
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let family = if theme.mono_font == "Consolas" {
        "monospace".to_string()
    } else {
        theme.mono_font.clone()
    };
    gpui::font(family)
}

fn block_sig(block: &MarkdownBlock) -> BlockSig {
    let kind = match &block.kind {
        BlockKind::Frontmatter { .. } => 0,
        BlockKind::Heading { .. } => 1,
        BlockKind::Paragraph { .. } => 2,
        BlockKind::BlankLine => 3,
        BlockKind::Blockquote { .. } => 4,
        BlockKind::ListItem { .. } => 5,
        BlockKind::CodeBlock { .. } => 6,
        BlockKind::MathBlock { .. } => 7,
        BlockKind::Table { .. } => 8,
        BlockKind::ThematicBreak => 9,
        BlockKind::ImageBlock { .. } => 10,
        BlockKind::HtmlBlock { .. } => 11,
    };
    (
        kind,
        block.line_range.len() as u32,
        block.range.len().min(u32::MAX as usize) as u32,
    )
}

/// 计算代码块左侧行号列宽度（像素）：按总行数位数自适应，至少保留 2 位宽度与 34px 下限。
pub fn compute_code_gutter_width(total_lines: usize, mono_char_w: f32) -> f32 {
    let digits = total_lines.max(1).to_string().len().max(2);
    let char_w = if mono_char_w.is_finite() && mono_char_w > 0.0 {
        mono_char_w
    } else {
        0.0
    };
    (digits as f32 * char_w + 18.0).max(34.0)
}

/// 估算块高度所需的版面参数。
#[derive(Clone, Copy)]
struct HeightEstimateCtx {
    content_w: f32,
    base_sz: f32,
    line_height_mult: f32,
    line_h: f32,
    source_mode: bool,
    show_line_numbers_in_code: bool,
}

/// 在字节切片内探测是否含 Markdown 图片 `![` 或 HTML `<img` 标签（大小写不敏感）。
/// `at_line_end` 控制末尾恰好为 4 字节 `<img` 时是否视为命中（避免跨 chunk 拆分 `<img` + `x` 误判）。
fn bytes_have_inline_image_hint(bytes: &[u8], at_line_end: bool) -> bool {
    if bytes.len() < 2 {
        return false;
    }
    for i in 0..bytes.len() - 1 {
        if bytes[i] == b'!' && bytes[i + 1] == b'[' {
            return true;
        }
        if bytes[i] == b'<'
            && i + 4 <= bytes.len()
            && bytes[i + 1].eq_ignore_ascii_case(&b'i')
            && bytes[i + 2].eq_ignore_ascii_case(&b'm')
            && bytes[i + 3].eq_ignore_ascii_case(&b'g')
        {
            match bytes.get(i + 4) {
                Some(b) if b.is_ascii_whitespace() || matches!(b, b'/' | b'>') => return true,
                None if at_line_end => return true,
                _ => {}
            }
        }
    }
    false
}

/// 快速探测单行文本是否包含 Markdown 图片 `![` 或 HTML `<img` 标签（大小写不敏感）。
fn line_has_inline_image_hint(line: &str) -> bool {
    let bytes = line.as_bytes();
    if !(4..=INLINE_PARSE_MAX_BYTES).contains(&bytes.len()) {
        return false;
    }
    bytes_have_inline_image_hint(bytes, true)
}

/// 使用 4 字节栈上尾窗对分片字节流执行零堆分配扫描，精确处理跨 chunk 边界的 `![` 与 `<img` 标签。
fn chunks_have_inline_image_hint<'a, I>(chunks: I, line_len: usize, prefix_len: usize) -> bool
where
    I: IntoIterator<Item = &'a [u8]>,
{
    let body_len = line_len.saturating_sub(prefix_len);
    if !(4..=INLINE_PARSE_MAX_BYTES).contains(&body_len) {
        return false;
    }
    let mut consumed = 0usize;
    let mut skip = prefix_len;
    let mut tail = [0u8; 4];
    let mut tail_len = 0usize;

    for raw in chunks {
        let rem = line_len.saturating_sub(consumed);
        if rem == 0 {
            break;
        }
        let mut c = &raw[..raw.len().min(rem)];
        consumed += c.len();
        let is_last = consumed == line_len;
        if skip > 0 {
            if skip >= c.len() {
                skip -= c.len();
                continue;
            }
            c = &c[skip..];
            skip = 0;
        }
        if c.is_empty() {
            continue;
        }
        if tail_len > 0 {
            let take_head = c.len().min(4);
            let mut bridge = [0u8; 8];
            bridge[..tail_len].copy_from_slice(&tail[..tail_len]);
            bridge[tail_len..tail_len + take_head].copy_from_slice(&c[..take_head]);
            let bridge_at_end = is_last && take_head == c.len();
            if bytes_have_inline_image_hint(&bridge[..tail_len + take_head], bridge_at_end) {
                return true;
            }
        }
        if bytes_have_inline_image_hint(c, is_last) {
            return true;
        }
        if c.len() >= 4 {
            tail.copy_from_slice(&c[c.len() - 4..]);
            tail_len = 4;
        } else {
            let keep = tail_len.min(4 - c.len());
            if keep > 0 {
                tail.copy_within(tail_len - keep..tail_len, 0);
            }
            tail[keep..keep + c.len()].copy_from_slice(c);
            tail_len = keep + c.len();
        }
    }
    false
}

/// 零堆分配检测缓冲指定行（可选跳过块前缀 `prefix_len`）是否含行内图片特征：
/// 与 `zeroview_core::parse_inline_spans` 对齐，行正文超过 `INLINE_PARSE_MAX_BYTES` 时 O(1) 剪枝返回 `false`。
fn buffer_line_has_inline_image_hint_with_prefix(
    buffer: &TextBuffer,
    line_idx: usize,
    prefix_len: usize,
) -> bool {
    if line_idx >= buffer.len_lines() {
        return false;
    }
    let line_len = buffer.line_len_bytes(line_idx);
    let body_len = line_len.saturating_sub(prefix_len);
    if !(4..=INLINE_PARSE_MAX_BYTES).contains(&body_len) {
        return false;
    }
    let slice = buffer.rope().line(line_idx);
    if let Some(s) = slice.as_str() {
        let end = line_len.min(s.len());
        let start = prefix_len.min(end);
        let scan = if s.is_char_boundary(start) {
            &s[start..end]
        } else {
            &s[..end]
        };
        bytes_have_inline_image_hint(scan.as_bytes(), true)
    } else {
        chunks_have_inline_image_hint(slice.chunks().map(str::as_bytes), line_len, prefix_len)
    }
}

/// 零拷贝检测缓冲指定行是否含行内图片特征，超过 `INLINE_PARSE_MAX_BYTES` 时 O(1) 剪枝。
fn buffer_line_has_inline_image_hint(buffer: &TextBuffer, line_idx: usize) -> bool {
    buffer_line_has_inline_image_hint_with_prefix(buffer, line_idx, 0)
}

/// 保守估算一个块的高度（像素）。仅用于未上屏块占位，上屏后会以实测值修正。
fn estimate_block_height(
    block: &MarkdownBlock,
    buffer: Option<&TextBuffer>,
    ctx: HeightEstimateCtx,
) -> f32 {
    let line_count = block.line_range.len().max(1);
    let lines = line_count as f32;
    let lh = ctx.line_h.max(1.0);
    if ctx.source_mode {
        return (lines * lh * 0.92).max(lh * 0.92);
    }
    let body_cpr = (ctx.content_w / (ctx.base_sz * 0.52)).max(8.0);
    let mono_char_w = ctx.base_sz * 0.60;
    // 按平均每行字节数估算换行行数（UTF-8 下 ASCII≈1 列/字节，CJK≈2/3 列/字节）。
    let rows = |bytes: usize, count: usize, cpr: f32| -> f32 {
        let count = count.max(1) as f32;
        let avg_cols = (bytes as f32 / count) * 0.72;
        (avg_cols / cpr).ceil().max(1.0) * count
    };
    let inline_img_extra = |prefix_len: usize| -> f32 {
        let body_len = block.range.len().saturating_sub(prefix_len);
        if (4..=INLINE_PARSE_MAX_BYTES).contains(&body_len)
            && buffer.is_some_and(|buf| {
                if prefix_len == 0 {
                    buffer_line_has_inline_image_hint(buf, block.line_range.start)
                } else {
                    buffer_line_has_inline_image_hint_with_prefix(
                        buf,
                        block.line_range.start,
                        prefix_len,
                    )
                }
            })
        {
            120.0
        } else {
            0.0
        }
    };
    match &block.kind {
        // 空行始终保持恒定 1.0x 行高，与渲染严格同步，消除光标经过时的垂直硬跳。
        BlockKind::BlankLine => blank_line_height_px(ctx.base_sz, ctx.line_height_mult),
        BlockKind::Heading { level, .. } => {
            let scale = match level {
                1 => 2.00,
                2 => 1.50,
                3 => 1.25,
                4 => 1.08,
                5 => 1.00,
                _ => 0.94,
            };
            lh * scale + if *level <= 2 { 26.0 } else { 20.0 }
        }
        BlockKind::Paragraph { .. } => {
            rows(block.range.len(), line_count, body_cpr) * lh + 6.0 + inline_img_extra(0)
        }
        BlockKind::Blockquote { marker_range, .. } => {
            rows(block.range.len(), line_count, body_cpr) * lh
                + 14.0
                + inline_img_extra(marker_range.len())
        }
        BlockKind::ListItem { content_range, .. } => {
            let prefix_len = content_range.start.saturating_sub(block.range.start);
            (rows(block.range.len(), line_count, body_cpr) * lh + 4.0).max(lh + 4.0)
                + inline_img_extra(prefix_len)
        }
        BlockKind::CodeBlock { closed, .. } => {
            let inner = if *closed {
                line_count.saturating_sub(2).max(1)
            } else {
                line_count.saturating_sub(1).max(1)
            };
            let code_w = if ctx.show_line_numbers_in_code {
                (ctx.content_w - compute_code_gutter_width(inner, mono_char_w)).max(80.0)
            } else {
                ctx.content_w
            };
            let mono_cpr = (code_w / mono_char_w).max(8.0);
            rows(block.range.len(), inner, mono_cpr) * lh * 0.92 + 84.0
        }
        BlockKind::MathBlock { .. } => lines * lh * 1.35 + 48.0,
        BlockKind::Table { model, .. } => (model.rows.len() + 1) as f32 * 34.0 + 20.0,
        BlockKind::ThematicBreak => 26.0,
        BlockKind::ImageBlock { .. } => 220.0,
        BlockKind::HtmlBlock { raw } => {
            // `<details>` 默认折叠渲染，高度只取决于摘要行，与内部正文长度无关。
            // 若按行数估算，内嵌大段 JSON 的折叠块会被严重高估，导致虚拟窗口与真实布局
            // 脱节（滚动后出现整屏空白）。展开后的真实高度由 observe_height 修正。
            let details = raw.matches("<details").count();
            if details > 0 {
                let cards = details as f32;
                return cards * (lh.max(20.0) + 34.0);
            }
            rows(raw.len(), line_count, body_cpr) * lh + 16.0
        }
        BlockKind::Frontmatter { .. } => {
            if line_count > 1 {
                lines * lh * 0.85 + 28.0
            } else {
                36.0
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct VirtualKey {
    font_bits: u32,
    line_h_bits: u32,
    width_q: u32,
    source_mode: bool,
    show_line_numbers_in_code: bool,
}

/// 定容 FIFO 缓存：达到上限时仅按插入顺序淘汰最旧条目，
/// 彻底消除 `HashMap::clear()` 整表清空造成的视口内全行重新排版掉帧。
struct FifoMap<K, V> {
    map: HashMap<K, V>,
    order: VecDeque<K>,
    limit: usize,
}

impl<K: Eq + Hash + Clone, V> FifoMap<K, V> {
    fn new(limit: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            limit: limit.max(1),
        }
    }

    #[inline]
    fn get(&self, key: &K) -> Option<&V> {
        self.map.get(key)
    }

    fn insert(&mut self, key: K, value: V) {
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

/// 大文档的纵向虚拟化模型：只渲染视口附近的块，未上屏的块用估算高度占位。
/// 底层借助 `VirtualHeightIndex`（树状数组）将单点高度修正和视口查找控制在 O(log N)，
/// 并按 `(VirtualKey, doc_revision, last_block_edit)` 在滚动帧 O(1) 跳过扫描、
/// 在普通单块编辑帧 O(log N) 局部更新估算高度。
#[derive(Default)]
struct VirtualScrollModel {
    key: Option<VirtualKey>,
    doc_revision: u64,
    measured: Vec<bool>,
    sigs: Vec<BlockSig>,
    index: VirtualHeightIndex,
}

impl VirtualScrollModel {
    #[allow(clippy::too_many_arguments)]
    fn ensure(
        &mut self,
        key: VirtualKey,
        doc_revision: u64,
        last_block_edit: Option<BlockEditDelta>,
        blocks: &[MarkdownBlock],
        buffer: &TextBuffer,
        ctx: HeightEstimateCtx,
        top_pad: f32,
    ) {
        if self.key == Some(key)
            && self.doc_revision == doc_revision
            && self.sigs.len() == blocks.len()
        {
            self.index.set_top_pad(top_pad);
            return;
        }

        // 高频编辑快路径：单次增量编辑且块数量未增减时，仅 O(log N) 修正受影响的局部 1~3 个块
        if self.key == Some(key)
            && self.sigs.len() == blocks.len()
            && self.doc_revision.wrapping_add(1) == doc_revision
            && let Some(delta) = last_block_edit
            && delta.revision == doc_revision
            && delta.old_len == delta.new_len
            && delta.start_block + delta.new_len <= blocks.len()
        {
            for i in delta.start_block..(delta.start_block + delta.new_len) {
                let sig = block_sig(&blocks[i]);
                if self.sigs[i] != sig {
                    self.sigs[i] = sig;
                    self.measured[i] = false;
                    let est = estimate_block_height(&blocks[i], Some(buffer), ctx);
                    self.index.set_height(i, est);
                }
            }
            self.index.set_top_pad(top_pad);
            self.doc_revision = doc_revision;
            return;
        }

        let same_shape = self.key == Some(key) && self.sigs.len() == blocks.len();
        let needs_rebuild = !same_shape
            || blocks
                .iter()
                .enumerate()
                .any(|(i, b)| self.sigs[i] != block_sig(b));

        if needs_rebuild {
            let carry = self.key == Some(key) && self.sigs.len() == blocks.len();
            let prev_sigs = std::mem::take(&mut self.sigs);
            let prev_measured = std::mem::take(&mut self.measured);
            let mut heights = Vec::with_capacity(blocks.len());
            self.measured = Vec::with_capacity(blocks.len());
            self.sigs = Vec::with_capacity(blocks.len());
            for (i, block) in blocks.iter().enumerate() {
                let sig = block_sig(block);
                let keep = carry && prev_sigs.get(i) == Some(&sig);
                heights.push(if keep {
                    self.index.height_of(i)
                } else {
                    estimate_block_height(block, Some(buffer), ctx)
                });
                self.measured.push(keep && prev_measured[i]);
                self.sigs.push(sig);
            }
            self.index.rebuild(heights, top_pad);
            self.key = Some(key);
        } else {
            self.index.set_top_pad(top_pad);
        }
        self.doc_revision = doc_revision;
    }

    #[inline]
    fn len(&self) -> usize {
        self.index.len()
    }

    #[inline]
    fn content_height(&self) -> f32 {
        self.index.content_height()
    }

    #[inline]
    fn top_of(&self, block_ix: usize) -> f32 {
        self.index.top_of(block_ix)
    }

    #[inline]
    fn height_of(&self, block_ix: usize) -> f32 {
        self.index.height_of(block_ix)
    }

    /// 返回与 `[win_top, win_bottom]` 相交的块区间（O(log N)）。
    #[inline]
    fn block_window(&self, win_top: f32, win_bottom: f32) -> (usize, usize) {
        self.index.block_window(win_top, win_bottom)
    }

    /// 用实际布局高度 O(log N) 单点修正估算值，返回是否发生变化。
    fn observe_height(&mut self, block_ix: usize, height: f32) -> bool {
        if block_ix >= self.index.len() {
            return false;
        }
        let height = height.max(1.0);
        if self.measured[block_ix] && (self.index.height_of(block_ix) - height).abs() <= 0.5 {
            return false;
        }
        self.index.set_height(block_ix, height);
        self.measured[block_ix] = true;
        true
    }
}

/// 仅覆盖当前渲染窗口 `[start, start + slots.len())` 的块索引到子元素下标映射，
/// 避免超大文档每帧为数万个块分配/清零整张映射表。
#[derive(Default)]
struct WindowBlockMap {
    start: usize,
    slots: Vec<usize>,
}

impl WindowBlockMap {
    fn reset(&mut self, start: usize, len: usize) {
        self.start = start;
        self.slots.clear();
        self.slots.resize(len, usize::MAX);
    }

    #[inline]
    fn set(&mut self, block_ix: usize, child_ix: usize) {
        if let Some(rel) = block_ix.checked_sub(self.start)
            && let Some(slot) = self.slots.get_mut(rel)
        {
            *slot = child_ix;
        }
    }

    #[inline]
    fn get(&self, block_ix: usize) -> Option<usize> {
        let rel = block_ix.checked_sub(self.start)?;
        self.slots.get(rel).copied().filter(|&v| v != usize::MAX)
    }

    #[inline]
    fn block_range(&self) -> Range<usize> {
        self.start..(self.start + self.slots.len())
    }
}

/// 渲染一帧期间收集到的后台异步任务，在帧尾统一去重派发。
#[derive(Default)]
struct RenderPendingJobs {
    probes: Vec<ImageProbeKey>,
    remote_images: Vec<RemoteImageRequest>,
    highlights: Vec<HighlightJob>,
    mermaid: Vec<MermaidRenderJob>,
}

/// 单个围栏代码块超过该行数时启用块内可视区虚拟化，仅渲染视口附近行。
const CODE_BLOCK_VIRTUAL_THRESHOLD: usize = 120;
/// 单个围栏代码块超过该行数时跳过全块语法高亮，避免数万行日志块撑爆计算池与缓存。
const MAX_HIGHLIGHT_BLOCK_LINES: usize = 2000;
/// 单个 Markdown 表格超过该数据行数时启用块内行虚拟化与列宽抽样估算。
const TABLE_VIRTUAL_ROW_THRESHOLD: usize = 80;
const TABLE_WIDTH_SAMPLE_ROWS: usize = 64;

/// 推算单个超巨型块（代码块/表格）内部位于当前视口附近的可见行区间 `[start, end)`。
#[allow(clippy::too_many_arguments)]
fn compute_inner_row_window(
    total_rows: usize,
    block_top: f32,
    header_offset: f32,
    est_row_h: f32,
    scrolled: f32,
    vp_h: f32,
    overscan_rows: usize,
    pin_row: Option<usize>,
) -> (usize, usize) {
    if total_rows == 0 {
        return (0, 0);
    }
    let row_h = est_row_h.max(12.0);
    let content_top = block_top + header_offset;
    let vis_top = (scrolled - content_top).max(0.0);
    let vis_bot = (scrolled + vp_h.max(600.0) - content_top).max(row_h);
    let mut start = ((vis_top / row_h).floor() as usize).saturating_sub(overscan_rows);
    let mut end = ((vis_bot / row_h).ceil() as usize + overscan_rows + 1).min(total_rows);
    if start >= total_rows {
        start = total_rows.saturating_sub(overscan_rows.max(20));
        end = total_rows;
    } else if end <= start {
        end = (start + overscan_rows.max(20)).min(total_rows);
    }
    if let Some(pin) = pin_row
        && pin < total_rows
    {
        if pin < start && start - pin <= 64 {
            start = pin.saturating_sub(8);
        } else if pin >= end && pin - end <= 64 {
            end = (pin + 9).min(total_rows);
        }
    }
    (start, end)
}

/// 链接跳转修饰键：macOS 只用 Cmd（platform），其他平台只用 Ctrl。
fn link_modifier_held(modifiers: &Modifiers) -> bool {
    #[cfg(target_os = "macos")]
    {
        modifiers.platform
    }
    #[cfg(not(target_os = "macos"))]
    {
        modifiers.control
    }
}

pub struct MarkdownEditor {
    pub doc: Document,
    pub focus_handle: FocusHandle,
    pub scroll_handle: ScrollHandle,
    pub theme: Theme,
    pub config: AppConfig,
    pub marked_range: Option<Range<usize>>,
    pub is_selecting: bool,
    pub preferred_x: Option<Pixels>,
    /// 最近一次鼠标位置，修饰键变化时用它重新判定链接悬停。
    last_mouse_pos: Option<Point<Pixels>>,
    /// 是否悬停在可跳转链接上（决定手型光标；不再要求按住修饰键）。
    link_cursor_active: bool,
    /// 编辑修饰键（macOS Cmd / 其他平台 Ctrl）是否按住：按住时链接改为编辑内容。
    link_modifier_down: bool,
    /// 普通点击落在链接上时先挂起，松开且未拖选才跳转。
    pending_link_click: Option<String>,
    /// 按下链接时的指针位置与命中偏移，用于区分“点一下”和“拖动拉选”。
    link_press: Option<(Point<Pixels>, usize)>,
    /// 本次点击已被链接消费，单元格不再进入编辑。
    link_click_consumed: bool,
    pub line_records: Rc<RefCell<Vec<LineLayoutRecord>>>,
    pub find_matches: Vec<FindMatch>,
    pub active_find_idx: Option<usize>,
    pub zoom_scale: f32,
    pub active_table_cell: Option<ActiveTableCell>,
    /// 表格行/列的拖动排序状态。
    pub table_drag: Option<TableDrag>,
    /// 表格行/列的实测布局（探针写入，供拖动计算行高、列宽与落点）。
    table_layout: Rc<RefCell<HashMap<usize, TableLayoutInfo>>>,
    /// 松手后被拖行/列滑回槽位的过渡。
    table_settle: Option<TableSettle>,
    /// 已登记下一帧动画回调，避免重复排队。
    table_frame_pending: bool,
    /// 拖动刚结束，抑制随后的单元格点击进入编辑。
    suppress_cell_click: bool,
    /// Mermaid 图表按块保存的缩放/平移状态。
    pub mermaid_views: HashMap<usize, MermaidView>,
    /// 当前接管滚轮的图表：点中图表后滚轮缩放它，点击其他区域后交还页面。
    mermaid_active: Option<usize>,
    mermaid_pan: Option<MermaidPan>,
    pub table_cell_input: Entity<SimpleTextInput>,
    pub active_source_block: Option<usize>,
    pub active_table_source: Option<ActiveTableSource>,
    /// 当前正打开顶层标题级别选择器的标题行索引（用于保持对应 `Hx` 徽标常显与主题高亮）。
    pub heading_picker_line: Option<usize>,
    pub toggled_html_details: HashSet<u64>,
    pending_scroll: Option<PendingScroll>,
    pending_mode_anchor: Rc<Cell<Option<ModeSwitchAnchor>>>,
    last_block_to_child: Rc<RefCell<WindowBlockMap>>,
    scrollbar_drag: Option<ScrollbarDrag>,
    /// 正在进行中的正文块拖动会话（按下即创建，移动 >= 4px 后激活）。
    block_drag: Option<BlockDrag>,
    /// 松手提交后新落位块区间的缓出高亮。
    block_settle: Option<BlockSettle>,
    /// 已排期正文块拖动/自动滚动/落位缓出动画的下一帧回调，避免重复排帧。
    block_drag_frame_pending: bool,
    /// 上一帧自动滚动是否移动了滚动偏移，用于在触底/触顶后补测一次可视块落点。
    block_drag_did_autoscroll: bool,
    /// 当前活跃拖动指针是否处于编辑区外取消容差区（驱动悬浮条「松手取消」徽标）。
    block_drag_in_cancel_zone: bool,
    /// 按下手柄时的原始块下标（用于 `< 4px` 轻点时精准选中该语义单元）。
    block_drag_grabbed_ix: Option<usize>,
    /// 当前指针所在的多行语义单元首块下标（用于多行段落/引用悬停保活不闪烁）。
    hovered_drag_unit_head: Option<usize>,
    /// 当前正悬停的左槽 `⋮⋮` 手柄所属块下标。
    hovered_grip_head: Option<usize>,
    /// 悬停左槽 `⋮⋮` 手柄时展示的预期搬移范围提示（整块或跨块选区）。
    hovered_grip_range: Option<Range<usize>>,
    /// 上一帧实际渲染并完成 prepaint 的双空槽高度快照，供命中计算扣除偏移防抖。
    rendered_block_gap_anim: Rc<RefCell<BlockGapAnim>>,
    rendered_scroll_metrics: Rc<Cell<(f32, f32, f32)>>,
    html_ast_cache: RefCell<FifoMap<u64, (String, Rc<Vec<HtmlNode>>)>>,
    live_shape_cache: Rc<RefCell<FifoMap<LiveShapeKey, CachedShapedLine>>>,
    vlayout: Rc<RefCell<VirtualScrollModel>>,
    /// 窗口覆盖不足时追加到预取区的补偿高度（顶, 底），实测后会回落。
    vscroll_cover: Rc<Cell<(f32, f32)>>,
    /// 正在后台计算字数统计的文档编辑版本号，避免同一修订被重复派发。
    stats_in_flight_rev: Option<u64>,
    /// 缓存当前主题与配置解析出的正文字体、斜体正文字体与等宽字体，避免每行加锁解析。
    cached_body_font: Font,
    cached_italic_body_font: Font,
    cached_mono_font: Font,
    /// 当前视口（含文档末尾光标修正）对应的大纲标题索引。
    pub viewport_active_outline_idx: Option<usize>,
    /// 上次执行 Scroll Spy 判定时的垂直滚动偏移，用于防抖跳过静止帧（共享给帧末布局回调）。
    last_scroll_spy_y: Rc<Cell<f32>>,
    /// 打字机模式待在帧末布局就绪后居中当前光标视觉行的标记。
    pending_typewriter_center: Rc<Cell<bool>>,
    /// 超大文档等待目标块挂载的重试计数上限守卫，防止极端情况下持续空转。
    typewriter_mount_retries: Rc<Cell<u8>>,
    /// 是否已登记下一帧的滚动偏移检查，防止滚轮惯性事件堆积调度。
    scroll_spy_frame_pending: Cell<bool>,
    _sub: Subscription,
}

impl MarkdownEditor {
    pub fn new(doc: Document, theme: Theme, config: AppConfig, cx: &mut Context<Self>) -> Self {
        let table_cell_input = cx.new(|cx| {
            let mut inp = SimpleTextInput::new("", cx);
            inp.set_multiline_wrap(true);
            inp.set_allow_newlines(true);
            inp.apply_theme(&theme);
            inp
        });
        let sub = cx.subscribe(&table_cell_input, |this, _, event, cx| match event {
            SimpleInputEvent::Changed(new_text) => {
                this.commit_active_table_cell(new_text, cx);
            }
            SimpleInputEvent::Submitted(_) => {
                this.advance_table_cell_row(cx);
            }
            _ => {}
        });
        let cached_body_font = resolve_body_font(&theme, &config);
        let cached_italic_body_font =
            crate::fonts::italic_font(&cx.text_system(), &cached_body_font);
        let cached_mono_font = resolve_mono_font(&theme, &config);
        let initial_outline = doc.active_outline();
        Self {
            doc,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            theme,
            config,
            marked_range: None,
            is_selecting: false,
            preferred_x: None,
            last_mouse_pos: None,
            link_cursor_active: false,
            link_modifier_down: false,
            pending_link_click: None,
            link_press: None,
            link_click_consumed: false,
            line_records: Rc::new(RefCell::new(Vec::new())),
            find_matches: Vec::new(),
            active_find_idx: None,
            zoom_scale: 1.0,
            active_table_cell: None,
            table_drag: None,
            table_layout: Rc::new(RefCell::new(HashMap::new())),
            table_settle: None,
            table_frame_pending: false,
            suppress_cell_click: false,
            mermaid_views: HashMap::new(),
            mermaid_active: None,
            mermaid_pan: None,
            table_cell_input,
            active_source_block: None,
            active_table_source: None,
            heading_picker_line: None,
            toggled_html_details: HashSet::new(),
            pending_scroll: None,
            pending_mode_anchor: Rc::new(Cell::new(None)),
            last_block_to_child: Rc::new(RefCell::new(WindowBlockMap::default())),
            scrollbar_drag: None,
            block_drag: None,
            block_settle: None,
            block_drag_frame_pending: false,
            block_drag_did_autoscroll: false,
            block_drag_in_cancel_zone: false,
            block_drag_grabbed_ix: None,
            hovered_drag_unit_head: None,
            hovered_grip_head: None,
            hovered_grip_range: None,
            rendered_block_gap_anim: Rc::new(RefCell::new(BlockGapAnim::default())),
            rendered_scroll_metrics: Rc::new(Cell::new((0.0, 0.0, 0.0))),
            html_ast_cache: RefCell::new(FifoMap::new(1024)),
            live_shape_cache: Rc::new(RefCell::new(FifoMap::new(16384))),
            vlayout: Rc::new(RefCell::new(VirtualScrollModel::default())),
            vscroll_cover: Rc::new(Cell::new((0.0, 0.0))),
            stats_in_flight_rev: None,
            cached_body_font,
            cached_italic_body_font,
            cached_mono_font,
            viewport_active_outline_idx: initial_outline,
            last_scroll_spy_y: Rc::new(Cell::new(0.0)),
            pending_typewriter_center: Rc::new(Cell::new(false)),
            typewriter_mount_retries: Rc::new(Cell::new(0)),
            scroll_spy_frame_pending: Cell::new(false),
            _sub: sub,
        }
    }

    fn cached_html_nodes(&self, raw: &str) -> Rc<Vec<HtmlNode>> {
        let mut hasher = DefaultHasher::new();
        raw.hash(&mut hasher);
        let key = hasher.finish();
        if let Some((cached_raw, nodes)) = self.html_ast_cache.borrow().get(&key) {
            if cached_raw == raw {
                return Rc::clone(nodes);
            }
        }
        let nodes = Rc::new(parse_html_nodes(raw));
        let mut cache = self.html_ast_cache.borrow_mut();
        cache.insert(key, (raw.to_string(), Rc::clone(&nodes)));
        nodes
    }

    pub fn apply_theme(&mut self, theme: Theme, config: AppConfig, cx: &mut Context<Self>) {
        self.theme = theme.clone();
        self.config = config;
        if !self.config.typewriter_mode {
            self.set_pending_typewriter_center(false);
        }
        self.cached_body_font = resolve_body_font(&self.theme, &self.config);
        self.cached_italic_body_font =
            crate::fonts::italic_font(&cx.text_system(), &self.cached_body_font);
        self.cached_mono_font = resolve_mono_font(&self.theme, &self.config);
        self.table_cell_input
            .update(cx, |i, _| i.apply_theme(&theme));
    }

    /// 全量重载磁盘内容后清理临时编辑态与缓存，并按最新块结构重建虚拟高度索引与滚动边界。
    pub fn reset_layout_after_reload(&mut self) {
        self.active_table_cell = None;
        self.active_table_source = None;
        self.active_source_block = None;
        self.marked_range = self.doc.composition_range();
        self.is_selecting = false;
        self.preferred_x = None;
        self.table_drag = None;
        self.table_settle = None;
        self.clear_block_drag_state();
        self.table_layout.borrow_mut().clear();
        self.mermaid_views.clear();
        self.mermaid_active = None;
        self.mermaid_pan = None;
        self.pending_scroll = None;
        self.pending_mode_anchor.set(None);
        self.set_pending_typewriter_center(false);
        self.vscroll_cover.set((0.0, 0.0));
        self.last_block_to_child.borrow_mut().reset(0, 0);
        self.line_records.borrow_mut().clear();
        self.find_matches.clear();
        self.active_find_idx = None;
        self.doc.outline_collapsed.clear();
        self.pending_link_click = None;
        self.link_press = None;
        self.link_click_consumed = false;
        self.link_cursor_active = false;
        self.stats_in_flight_rev = None;

        // 重置并按最新块结构重建虚拟高度索引，避免残留旧版实测高度导致空白或错位。
        *self.vlayout.borrow_mut() = VirtualScrollModel::default();
        let base_sz = self.base_font_size();
        let max_w = self.config.content_max_width.clamp(560.0, 1400.0);
        let top_pad = self.editor_top_pad();
        let estimate_w = self.effective_content_width(max_w);
        self.sync_virtual_layout(estimate_w, base_sz, top_pad);

        // 若新版本比原文档更短，将滚动偏移夹紧到重建后的有效高度范围内。
        let cur_off = self.scroll_handle.offset();
        let scrolled = (-f32::from(cur_off.y)).max(0.0);
        let vp_h = f32::from(self.scroll_handle.bounds().size.height);
        let model_h = self.vlayout.borrow().content_height();
        let (_, bottom_pad) = self.typewriter_padding();
        let max_scroll = if vp_h > 1.0 {
            (model_h + bottom_pad - vp_h).max(0.0)
        } else {
            model_h
        };
        if scrolled > max_scroll {
            self.scroll_handle
                .set_offset(point(cur_off.x, px(-max_scroll)));
        }
        self.viewport_active_outline_idx = self.doc.active_outline();
        self.last_scroll_spy_y
            .set((-f32::from(self.scroll_handle.offset().y)).max(0.0));
        self.scroll_spy_frame_pending.set(false);
    }

    /// 根据重载结果复位临时编辑态并请求重绘。
    fn handle_reload_outcome(
        &mut self,
        outcome: ReloadOutcome,
        cx: &mut Context<Self>,
    ) -> ReloadOutcome {
        match outcome {
            ReloadOutcome::Reloaded => {
                self.reset_layout_after_reload();
                cx.notify();
            }
            ReloadOutcome::Missing | ReloadOutcome::Restored => {
                cx.notify();
            }
            ReloadOutcome::NoFile | ReloadOutcome::Unchanged | ReloadOutcome::Conflict => {}
        }
        outcome
    }

    /// 磁盘文件被外部修改或删改后同步内容与磁盘状态；内容重载时一并复位临时编辑态。
    /// 同步由外层监听与巡检驱动，这里不 emit 事件，避免在宿主自身更新中重入回调。
    #[allow(dead_code)]
    pub fn reload_from_disk(&mut self, cx: &mut Context<Self>) -> ReloadOutcome {
        let outcome = self.doc.reload_if_changed();
        self.handle_reload_outcome(outcome, cx)
    }

    /// 应用后台 I/O 线程探测到的磁盘变更结果（零主线程 I/O）。
    pub fn apply_disk_probe(
        &mut self,
        probe: DiskProbeResult,
        cx: &mut Context<Self>,
    ) -> ReloadOutcome {
        // 仅在磁盘文件确实发生变更时先提交未落盘的 IME 预编辑，
        // 避免定期 Unchanged 探针打断正在输入的输入法组合态。
        let committed_preedit = if matches!(probe, DiskProbeResult::Changed { .. }) {
            self.commit_active_composition(false, cx)
        } else {
            false
        };
        let outcome = self.doc.apply_disk_probe(probe);
        let res = self.handle_reload_outcome(outcome, cx);
        if committed_preedit
            && !matches!(
                res,
                ReloadOutcome::Reloaded | ReloadOutcome::Missing | ReloadOutcome::Restored
            )
        {
            cx.notify();
        }
        res
    }

    /// 应用大文件两阶段打开后台解析完成的完整快照（O(1) 切换并复位临时编辑态）。
    pub fn finish_staged_load(
        &mut self,
        stamp: Option<DiskStamp>,
        snapshot: ParsedDiskSnapshot,
        cx: &mut Context<Self>,
    ) {
        self.doc.finish_staged_load(stamp, snapshot);
        let _ = self.handle_reload_outcome(ReloadOutcome::Reloaded, cx);
    }

    fn commit_active_table_cell(&mut self, new_text: &str, cx: &mut Context<Self>) {
        if self.doc.is_loading_full {
            return;
        }
        let Some(cell) = self.active_table_cell else {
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
            } else if let Some(row) = model.rows.get_mut(cell.row_ix) {
                if let Some(slot) = row.get_mut(cell.col_ix) {
                    *slot = sanitized;
                }
            }
            if self.doc.update_table_block(cell.block_ix, &model) {
                cx.emit(EditorEvent::DocumentChanged);
                cx.notify();
            }
        }
    }

    fn focus_table_cell(
        &mut self,
        cell: ActiveTableCell,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full {
            return;
        }
        let Some(block) = self.doc.blocks.get(cell.block_ix).cloned() else {
            return;
        };
        if let BlockKind::Table { model, .. } = block.kind {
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
            self.active_table_cell = Some(cell);
            self.doc.set_cursor(block.range.start, false);
            self.table_cell_input.update(cx, |i, cx| {
                i.set_text(table_cell_markdown_to_edit_text(&text), cx);
            });
            window.focus(&self.table_cell_input.read(cx).focus_handle);
            cx.notify();
        }
    }

    fn advance_table_cell_row(&mut self, cx: &mut Context<Self>) {
        if self.doc.is_loading_full {
            return;
        }
        let Some(mut cell) = self.active_table_cell else {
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
            self.active_table_cell = Some(cell);
            self.table_cell_input.update(cx, |i, cx| {
                i.set_text(table_cell_markdown_to_edit_text(&text), cx)
            });
            if inserted_row {
                cx.emit(EditorEvent::DocumentChanged);
            }
            cx.notify();
        }
    }

    fn move_table_cell_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.doc.is_loading_full {
            return;
        }
        let Some(cell) = self.active_table_cell else {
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
                    cx.emit(EditorEvent::DocumentChanged);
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

    /// 按当前光标位置同步视口大纲焦点及记录的滚动基线，避免光标移动后误被视口反推覆盖。
    fn sync_viewport_outline_with_cursor(&mut self, cx: &mut Context<Self>) {
        let next_idx = self.doc.active_outline();
        if next_idx != self.viewport_active_outline_idx {
            self.viewport_active_outline_idx = next_idx;
            cx.emit(EditorEvent::OutlineFocusChanged(next_idx));
        }
        self.last_scroll_spy_y
            .set((-f32::from(self.scroll_handle.offset().y)).max(0.0));
    }

    /// 登记下一帧的滚动偏移检查，确保轻滚或惯性滚动末帧也能实时刷新 Scroll Spy。
    fn schedule_scroll_spy_check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scroll_spy_frame_pending.get() {
            return;
        }
        self.scroll_spy_frame_pending.set(true);
        cx.on_next_frame(window, |this, _window, cx| {
            this.scroll_spy_frame_pending.set(false);
            let scrolled = (-f32::from(this.scroll_handle.offset().y)).max(0.0);
            if (scrolled - this.last_scroll_spy_y.get()).abs() > 1.0 {
                cx.notify();
            }
        });
    }

    pub fn jump_to_byte(&mut self, byte_offset: usize, cx: &mut Context<Self>) {
        self.active_table_cell = None;
        self.active_table_source = None;
        self.active_source_block = None;
        self.set_pending_typewriter_center(false);
        let safe_offset = clamp_offset_out_of_hidden_prefix(&self.doc, byte_offset);
        self.doc.set_cursor(safe_offset, false);
        let target_block = self.doc.active_block_index().unwrap_or(0);
        self.pending_scroll = Some(PendingScroll::TopOfBlock(target_block));
        self.sync_viewport_outline_with_cursor(cx);
        cx.notify();
    }

    /// 查找跳转落入可折叠或可视化块（Frontmatter、HTML、Mermaid、表格）时自动切换至源码展开态。
    pub fn reveal_block_for_offset(&mut self, offset: usize) {
        let clamped = self.doc.buffer.clamp_byte_to_char_boundary(offset);
        let line = self.doc.buffer.byte_to_line(clamped);
        self.active_table_cell = None;
        self.active_table_source = None;
        self.active_source_block = None;
        match resolve_block_reveal_target(&self.doc.blocks, line) {
            BlockRevealTarget::SourceBlock(block_ix) => {
                self.active_source_block = Some(block_ix);
            }
            BlockRevealTarget::TableSource {
                start_line,
                end_line,
            } => {
                self.active_table_source = Some(ActiveTableSource {
                    start_line,
                    end_line,
                    known_total_lines: self.doc.buffer.len_lines(),
                });
            }
            BlockRevealTarget::None => {}
        }
    }

    /// 跳转到指定缓冲区间：安全钳位至字符边界、提交 IME 组合、设置选区、展开宿主块并滚动入视口。
    pub fn jump_to_match_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.commit_active_composition(true, cx);
        let s = self
            .doc
            .buffer
            .clamp_byte_to_char_boundary(range.start.min(range.end));
        let e = self
            .doc
            .buffer
            .clamp_byte_to_char_boundary(range.start.max(range.end));
        self.preferred_x = None;
        self.doc.selection = zeroview_core::Selection::new(s, e);
        self.doc.selection_reversed = false;
        self.reveal_block_for_offset(s);
        self.sync_viewport_outline_with_cursor(cx);
        self.scroll_to_cursor();
        cx.notify();
    }

    /// 切换某个标题的大纲折叠状态，返回切换后的状态。
    pub fn toggle_outline_collapsed(&mut self, byte_offset: usize) -> bool {
        self.doc.toggle_outline_collapsed(byte_offset)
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
        self.active_table_cell = None;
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
        self.active_table_cell = None;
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
        self.active_table_cell = None;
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
        self.active_table_cell = None;
        if doc_table_delete_col_at(&mut self.doc, cell) {
            self.keep_cursor_in_table_block(cell.block_ix);
            self.emit_table_changed(cx);
        }
    }

    /// 从右键上下文菜单打开链接（复用统一的 `#anchor`/本地相对文件/外部 URL 处理逻辑）。
    pub fn open_context_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.activate_link(url, cx);
        // 右键菜单没有紧随的表格单元格 click 事件，必须复位消费标记以免吞掉下一次左键单击。
        self.link_click_consumed = false;
        window.focus(&self.focus_handle);
    }

    /// 激活链接：文档内锚点、外部 URL、相对路径文件各自处理。
    pub fn activate_link(&mut self, url: &str, cx: &mut Context<Self>) {
        let target = url.trim();
        if target.is_empty() {
            return;
        }
        // 链接点击已消费本次点击：单元格/文本不再进入编辑。
        self.link_click_consumed = true;
        self.active_table_cell = None;
        if let Some(anchor) = target.strip_prefix('#') {
            self.jump_to_anchor(anchor, cx);
            return;
        }
        if let Some(rest) = target.strip_prefix("file://") {
            let path = PathBuf::from(percent_decode(rest));
            let fallback_url = target.to_string();
            cx.spawn(async move |this, cx| {
                let exists =
                    crate::io_pool::run_blocking_io(move || path.exists().then_some(path)).await;
                let _ = this.update(cx, |_, cx| {
                    if let Some(existing) = exists {
                        cx.emit(EditorEvent::OpenExternalFile(existing));
                    } else {
                        cx.open_url(&fallback_url);
                    }
                });
            })
            .detach();
            return;
        }
        if has_url_scheme(target) {
            cx.open_url(target);
            return;
        }
        // 相对/绝对路径：去掉 `#锚点` 后放后台 I/O 池相对当前文档目录解析，避免网络盘卡主线程。
        let path_part = target.split('#').next().unwrap_or(target);
        if !path_part.is_empty() {
            let doc_path = self.doc.path.clone();
            let path_part_owned = path_part.to_string();
            let fallback_url = target.to_string();
            cx.spawn(async move |this, cx| {
                let resolved = crate::io_pool::run_blocking_io(move || {
                    resolve_image_path(doc_path.as_deref(), &path_part_owned).filter(|p| p.exists())
                })
                .await;
                let _ = this.update(cx, |_, cx| {
                    if let Some(existing) = resolved {
                        cx.emit(EditorEvent::OpenExternalFile(existing));
                    } else {
                        cx.open_url(&fallback_url);
                    }
                });
            })
            .detach();
            return;
        }
        cx.open_url(target);
    }

    /// 按标题锚点跳到当前文档对应标题；找不到返回 false。
    fn jump_to_anchor(&mut self, anchor: &str, cx: &mut Context<Self>) -> bool {
        let anchor = percent_decode(anchor);
        let anchor = anchor.trim();
        if anchor.is_empty() {
            return false;
        }
        let wanted = heading_slug(anchor);
        let loose = loose_slug(anchor);
        let found = self.doc.outline.iter().find(|item| {
            heading_slug(&item.title) == wanted
                || item.title.eq_ignore_ascii_case(anchor)
                || (!loose.is_empty() && loose_slug(&item.title) == loose)
        });
        let Some(item) = found else {
            return false;
        };
        let byte_offset = item.byte_offset;
        self.jump_to_byte(byte_offset, cx);
        true
    }

    /// 统一设置或清空打字机居中待执行标记，并同步重置跨帧挂载重试计数。
    fn set_pending_typewriter_center(&self, pending: bool) {
        self.pending_typewriter_center.set(pending);
        self.typewriter_mount_retries.set(0);
    }

    /// 请求在下一帧布局完成后将当前光标所在视觉行居中（仅打字机模式开启时生效）。
    pub fn request_typewriter_center(&mut self, cx: &mut Context<Self>) {
        if !self.config.typewriter_mode {
            return;
        }
        self.set_pending_typewriter_center(true);
        self.scroll_to_cursor();
        cx.notify();
    }

    pub fn scroll_to_cursor(&mut self) {
        if let Some(block_ix) = self.doc.active_block_index() {
            self.pending_scroll = Some(PendingScroll::EnsureBlockVisible(block_ix));
        }
        if self.config.typewriter_mode {
            self.set_pending_typewriter_center(true);
        }
    }

    fn bounds_for_block(&self, block_ix: usize) -> Option<Bounds<Pixels>> {
        let child_ix = self.last_block_to_child.borrow().get(block_ix)?;
        self.scroll_handle.bounds_for_item(child_ix)
    }

    fn height_estimate_ctx(&self, content_w: f32, base_sz: f32) -> HeightEstimateCtx {
        HeightEstimateCtx {
            content_w,
            base_sz,
            line_height_mult: self.config.line_height,
            line_h: base_sz * self.config.line_height,
            source_mode: self.doc.view_mode == ViewMode::Source,
            show_line_numbers_in_code: self.config.show_line_numbers_in_code,
        }
    }

    /// 重建/同步虚拟滚动高度模型（仅在版面参数或文档修订变化时才检查）。
    fn sync_virtual_layout(&self, content_w: f32, base_sz: f32, top_pad: f32) {
        let ctx = self.height_estimate_ctx(content_w, base_sz);
        let key = VirtualKey {
            font_bits: base_sz.to_bits(),
            line_h_bits: ctx.line_h.to_bits(),
            width_q: (content_w * 4.0).round() as u32,
            source_mode: ctx.source_mode,
            show_line_numbers_in_code: ctx.show_line_numbers_in_code,
        };
        self.vlayout.borrow_mut().ensure(
            key,
            self.doc.edit_revision,
            self.doc.last_block_edit,
            &self.doc.blocks,
            &self.doc.buffer,
            ctx,
            top_pad,
        );
    }

    /// 块的内容顶部坐标（未上屏时回退到高度模型的 O(log N) 查询）。
    fn block_content_top(&self, block_ix: usize) -> Option<f32> {
        if let Some(child_ix) = self.last_block_to_child.borrow().get(block_ix)
            && let Some(item_b) = self.scroll_handle.bounds_for_item(child_ix)
        {
            return Some(f32::from(item_b.top()));
        }
        let vlayout = self.vlayout.borrow();
        if block_ix < vlayout.len() {
            Some(vlayout.top_of(block_ix))
        } else {
            None
        }
    }

    /// 正文实际可用宽度：窗口比「阅读栏宽」窄时按视口收窄（减去滚动区左右内边距）。
    /// 百分比宽度图片必须按这个值换算，否则窄窗口下会横向溢出。
    fn effective_content_width(&self, max_w: f32) -> f32 {
        const SCROLL_PAD_X: f32 = 96.0;
        let vp_w = f32::from(self.scroll_handle.bounds().size.width);
        if vp_w > SCROLL_PAD_X + 160.0 {
            max_w.min(vp_w - SCROLL_PAD_X)
        } else {
            max_w
        }
    }

    fn block_height(&self, block_ix: usize) -> f32 {
        if let Some(child_ix) = self.last_block_to_child.borrow().get(block_ix)
            && let Some(item_b) = self.scroll_handle.bounds_for_item(child_ix)
        {
            return f32::from(item_b.size.height);
        }
        self.vlayout.borrow().height_of(block_ix)
    }

    fn scroll_block_to_top(&self, block_ix: usize) {
        let Some(top) = self.block_content_top(block_ix) else {
            return;
        };
        let cur = self.scroll_handle.offset();
        let target_y = top.max(0.0);
        self.scroll_handle.set_offset(point(cur.x, px(-target_y)));
        self.last_scroll_spy_y.set(target_y);
    }

    /// Snapshots the visible viewport anchor (preferring the on-screen cursor line,
    /// otherwise the topmost visible block/line) so toggling Source <-> LivePreview
    /// lands at the matching document position.
    fn capture_mode_switch_anchor(&self) -> Option<ModeSwitchAnchor> {
        let vp = self.scroll_handle.bounds();
        let vp_h = f32::from(vp.size.height);
        if vp_h <= 1.0 {
            return None;
        }
        let vp_top = f32::from(vp.top());
        let vp_bot = vp_top + vp_h;
        let max_scroll = f32::from(self.scroll_handle.max_offset().height);
        let offset_y = f32::from(self.scroll_handle.offset().y);
        let scrolled = (-offset_y).clamp(0.0, max_scroll);
        let max_rel_y = (vp_h - 24.0).max(0.0);

        if let Some(cell) = self.active_table_cell {
            if let Some(block) = self.doc.blocks.get(cell.block_ix) {
                let line_idx = table_row_line_index(block, cell);
                let frac_in_block = table_cell_fraction(block, cell);
                if let Some(item_b) = self.bounds_for_block(cell.block_ix) {
                    let est_y = f32::from(item_b.top())
                        + offset_y
                        + frac_in_block * f32::from(item_b.size.height);
                    if est_y >= vp_top - 8.0 && est_y <= vp_bot + 8.0 {
                        return Some(ModeSwitchAnchor::CursorLine {
                            line_idx,
                            block_ix: cell.block_ix,
                            rel_y: (est_y - vp_top).clamp(0.0, max_rel_y),
                            frac_in_block,
                        });
                    }
                }
            }
        } else if let Some((line_top, line_bot)) = self.current_cursor_line_band() {
            let t = f32::from(line_top);
            let b = f32::from(line_bot);
            if b >= vp_top && t <= vp_bot {
                let line_idx = self.doc.cursor_line();
                let block_ix = self.doc.active_block_index().unwrap_or(0);
                let frac_in_block = self
                    .doc
                    .blocks
                    .get(block_ix)
                    .map(|blk| block_fraction_for_line(blk, line_idx))
                    .unwrap_or(0.0);
                return Some(ModeSwitchAnchor::CursorLine {
                    line_idx,
                    block_ix,
                    rel_y: (t - vp_top).clamp(0.0, max_rel_y),
                    frac_in_block,
                });
            }
        } else if let Some(block_ix) = self.doc.active_block_index() {
            if let (Some(block), Some(item_b)) = (
                self.doc.blocks.get(block_ix),
                self.bounds_for_block(block_ix),
            ) {
                let screen_top = f32::from(item_b.top()) + offset_y;
                let screen_bot = f32::from(item_b.bottom()) + offset_y;
                if screen_bot >= vp_top && screen_top <= vp_bot {
                    let line_idx = self.doc.cursor_line();
                    let frac_in_block = block_fraction_for_line(block, line_idx);
                    let est_y = screen_top + frac_in_block * f32::from(item_b.size.height);
                    if est_y >= vp_top - 8.0 && est_y <= vp_bot + 8.0 {
                        return Some(ModeSwitchAnchor::CursorLine {
                            line_idx,
                            block_ix,
                            rel_y: (est_y - vp_top).clamp(0.0, max_rel_y),
                            frac_in_block,
                        });
                    }
                }
            }
        }

        if scrolled <= 1.0 {
            return Some(ModeSwitchAnchor::Top);
        }
        if max_scroll > 1.0 && scrolled >= max_scroll - 2.0 {
            return Some(ModeSwitchAnchor::Bottom);
        }

        let records = self.line_records.borrow();
        let window_range = self.last_block_to_child.borrow().block_range();
        for block_ix in window_range {
            let Some(block) = self.doc.blocks.get(block_ix) else {
                break;
            };
            let Some(item_b) = self.bounds_for_block(block_ix) else {
                continue;
            };
            let screen_top = f32::from(item_b.top()) + offset_y;
            let screen_bot = f32::from(item_b.bottom()) + offset_y;
            if screen_bot > vp_top + 2.0 {
                let item_h = f32::from(item_b.size.height).max(1.0);
                let frac_in_block = ((vp_top - screen_top) / item_h).clamp(0.0, 1.0);
                let top_line_idx = records
                    .iter()
                    .find(|r| {
                        r.line_index >= block.line_range.start
                            && r.line_index < block.line_range.end
                            && f32::from(r.bounds.bottom()) > vp_top + 2.0
                    })
                    .map(|r| {
                        let lh = f32::from(r.bounds.size.height).max(1.0);
                        let fl = ((vp_top - f32::from(r.bounds.top())) / lh).clamp(0.0, 1.0);
                        (r.line_index, fl)
                    });
                return Some(ModeSwitchAnchor::ViewportTop {
                    block_ix,
                    frac_in_block,
                    top_line_idx,
                });
            }
        }

        Some(ModeSwitchAnchor::Bottom)
    }

    pub fn toggle_view_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let anchor = self.capture_mode_switch_anchor();
        if let Some(cell) = self.active_table_cell.take() {
            if let Some(block) = self.doc.blocks.get(cell.block_ix) {
                let target_line = table_row_line_index(block, cell);
                let line_start = self.doc.buffer.line_byte_range(target_line).start;
                self.doc.set_cursor(line_start, false);
            }
            window.focus(&self.focus_handle);
        }
        self.active_table_source = None;
        self.active_source_block = None;
        self.clear_block_drag_state();
        self.doc.toggle_view_mode();
        clamp_collapsed_cursor_after_mode_switch(&mut self.doc);
        self.pending_scroll = None;
        self.set_pending_typewriter_center(false);
        self.pending_mode_anchor.set(anchor);
        cx.notify();
    }

    fn scrollbar_geometry(&self) -> Option<ScrollbarGeometry> {
        ScrollbarGeometry::from_scroll_handle(&self.scroll_handle)
    }

    pub fn handle_scrollbar_drag_move(
        &mut self,
        pointer_y: Pixels,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(drag) = self.scrollbar_drag else {
            return false;
        };
        if let Some(geom) = self.scrollbar_geometry() {
            self.apply_scrollbar_drag(pointer_y, &geom, drag.grab_offset_in_thumb);
            cx.notify();
        }
        true
    }

    pub fn end_scrollbar_drag(&mut self, cx: &mut Context<Self>) {
        if self.scrollbar_drag.take().is_some() {
            cx.notify();
        }
    }

    fn scrollbar_local_y(&self, pointer_y: Pixels, geom: &ScrollbarGeometry) -> f32 {
        let vp_top = self.scroll_handle.bounds().top();
        f32::from(pointer_y - vp_top) - geom.track_pad_y
    }

    fn apply_scrollbar_drag(&self, pointer_y: Pixels, geom: &ScrollbarGeometry, grab_offset: f32) {
        // 手动拖拽滚动条属于自由浏览，清空待执行的打字机居中标记避免画面回弹。
        self.set_pending_typewriter_center(false);
        let local_y = self.scrollbar_local_y(pointer_y, geom);
        let new_y = geom.scroll_offset_for_pointer_y(local_y, grab_offset);
        let cur_x = self.scroll_handle.offset().x;
        self.scroll_handle.set_offset(point(cur_x, px(new_y)));
    }

    fn current_cursor_line_band(&self) -> Option<(Pixels, Pixels)> {
        let cur_line = self.doc.cursor_line();
        let records = self.line_records.borrow();
        let rec = records.iter().find(|r| r.line_index == cur_line)?;
        let disp = rec.projected.buffer_to_display(self.doc.cursor_byte());
        if let Some(pt) =
            wrapped_lines_position_for_index(&rec.wrapped_lines, disp, rec.line_height)
        {
            let top = rec.bounds.top() + pt.y;
            return Some((top, top + rec.line_height));
        }
        Some((rec.bounds.top(), rec.bounds.bottom()))
    }

    fn ensure_block_or_cursor_visible(
        &self,
        block_ix: usize,
        prev_cursor_band: Option<(Pixels, Pixels)>,
    ) {
        let vp = self.scroll_handle.bounds();
        let vp_h = f32::from(vp.size.height);
        let offset = self.scroll_handle.offset();
        let offset_y = f32::from(offset.y);
        let Some(content_top) = self.block_content_top(block_ix) else {
            return;
        };
        let block_h = self.block_height(block_ix);
        let screen_top = content_top + offset_y;
        let screen_bottom = screen_top + block_h;

        if vp_h > 1.0 && block_h > vp_h - 16.0 {
            if let Some((line_top, line_bot)) = prev_cursor_band {
                let margin = px(18.0);
                if line_top < vp.top() + margin {
                    let delta = (vp.top() + margin) - line_top;
                    let next_y = offset.y + delta;
                    self.scroll_handle.set_offset(point(offset.x, next_y));
                    self.last_scroll_spy_y.set((-f32::from(next_y)).max(0.0));
                } else if line_bot > vp.bottom() - margin {
                    let delta = (vp.bottom() - margin) - line_bot;
                    let next_y = offset.y + delta;
                    self.scroll_handle.set_offset(point(offset.x, next_y));
                    self.last_scroll_spy_y.set((-f32::from(next_y)).max(0.0));
                }
                return;
            }
            // 大块（如大型代码块/长行）已部分可见时不要硬拉回顶部
            if screen_bottom > f32::from(vp.top()) && screen_top < f32::from(vp.bottom()) {
                return;
            }
        }

        if screen_top < f32::from(vp.top()) - 1.0 || screen_bottom > f32::from(vp.bottom()) + 1.0 {
            let target_y = content_top.max(0.0);
            self.scroll_handle
                .set_offset(point(offset.x, px(-target_y)));
            self.last_scroll_spy_y.set(target_y);
        }
    }

    fn base_font_size(&self) -> f32 {
        (self.config.font_size * self.zoom_scale).clamp(11.0, 32.0)
    }

    /// 计算当前视口下的动态上下留白 `(top_pad, bottom_pad)`（与 `VirtualHeightIndex` 共用同一份 `base_font_size()`）。
    fn typewriter_padding(&self) -> (f32, f32) {
        compute_typewriter_padding(
            f32::from(self.scroll_handle.bounds().size.height),
            self.base_font_size() * self.config.line_height,
            self.config.typewriter_mode,
        )
    }

    /// 返回当前编辑器的顶部留白像素值。
    fn editor_top_pad(&self) -> f32 {
        self.typewriter_padding().0
    }

    fn body_font(&self) -> Font {
        self.cached_body_font.clone()
    }

    fn mono_font(&self) -> Font {
        self.cached_mono_font.clone()
    }

    fn italic_for_font(&self, font: &Font, cx: &Context<Self>) -> Font {
        if font.family == self.cached_body_font.family
            && font.weight == self.cached_body_font.weight
        {
            self.cached_italic_body_font.clone()
        } else {
            crate::fonts::italic_font(&cx.text_system(), font)
        }
    }

    fn sync_active_table_source_lines(&mut self) {
        let Some(src) = &mut self.active_table_source else {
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
            self.active_table_source = None;
        }
    }

    fn emit_changed(&mut self, cx: &mut Context<Self>) {
        self.emit_document_changed(true, cx);
    }

    /// 表格结构调整（加/删行列、拖动排序）只通知变化，不跟着光标滚页面，
    /// 否则点一下加号整屏就会跳。
    fn emit_table_changed(&mut self, cx: &mut Context<Self>) {
        self.emit_document_changed(false, cx);
    }

    fn emit_document_changed(&mut self, follow_cursor: bool, cx: &mut Context<Self>) {
        // 任何文档编辑都与底层缓冲的组合态严格同步，避免残留过期下划线区间。
        self.marked_range = self.doc.composition_range();
        // 文档发生结构或内容变更时立即收口激活态拖动与悬停预览，保留已提交后的 `block_settle`。
        self.clear_active_block_drag_fields();
        self.sync_active_table_source_lines();
        self.preferred_x = None;
        cx.emit(EditorEvent::DocumentChanged);
        self.sync_viewport_outline_with_cursor(cx);
        if follow_cursor {
            self.scroll_to_cursor();
        }
        cx.notify();
    }

    /// 若当前存在活跃的 IME 预编辑，先提交当前预编辑并清除组合区间标记。
    /// 返回此前是否处于组合态；`emit_event` 为 `true` 时在提交后广播 `DocumentChanged`。
    fn commit_active_composition(&mut self, emit_event: bool, cx: &mut Context<Self>) -> bool {
        let was_composing = self.doc.is_composing();
        if was_composing {
            self.doc.commit_current_preedit();
            self.marked_range = self.doc.composition_range();
            if emit_event {
                cx.emit(EditorEvent::DocumentChanged);
            }
        } else {
            self.marked_range = None;
        }
        was_composing
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        let r = self.doc.buffer.range_from_utf16(range_utf16);
        r.start.min(r.end)..r.start.max(r.end)
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.doc.buffer.range_to_utf16(range)
    }

    fn hit_test(&self, pos: Point<Pixels>) -> usize {
        let records = self.line_records.borrow();
        hit_test_in_records(&self.doc, &records, pos)
    }

    /// 严格判断窗口坐标 `pos` 是否直接命中某行布局内真实链接字形范围：
    /// 不回退 `hit_test(pos)` 兜底，也不吸附行右侧或文档底部空白区域。
    fn link_at_point_strict(&self, pos: Point<Pixels>) -> Option<String> {
        let records = self.line_records.borrow();
        for rec in records.iter() {
            if !rec.bounds.contains(&pos) {
                continue;
            }
            let local = pos - rec.bounds.origin;
            let disp =
                wrapped_lines_index_for_position(&rec.wrapped_lines, local, rec.line_height, true)?;
            return strict_link_at_display_offset(&rec.projected, disp);
        }
        None
    }

    fn link_at_point(&self, pos: Point<Pixels>) -> Option<String> {
        let hit = {
            let records = self.line_records.borrow();
            let mut hit = None;
            for rec in records.iter() {
                if !rec.bounds.contains(&pos) {
                    continue;
                }
                let local = pos - rec.bounds.origin;
                let Some(disp) = wrapped_lines_index_for_position(
                    &rec.wrapped_lines,
                    local,
                    rec.line_height,
                    false,
                ) else {
                    continue;
                };
                hit = rec
                    .projected
                    .link_at_display_offset(disp)
                    .map(|url| url.to_string());
                break;
            }
            hit
        };
        if hit.is_some() {
            return hit;
        }
        // 兜底：用缓冲区偏移再确认一次（行内 shaping 命中可能正好落在链接边界外）
        self.link_at_buffer(self.hit_test(pos))
    }

    fn link_at_buffer(&self, offset: usize) -> Option<String> {
        let line_idx = self.doc.buffer.byte_to_line(offset);
        let records = self.line_records.borrow();
        let rec = records.iter().find(|r| r.line_index == line_idx)?;
        let disp = rec.projected.buffer_to_display(offset);
        rec.projected
            .link_at_display_offset(disp)
            .map(|url| url.to_string())
    }

    fn caret_screen_x(&self, buffer_offset: usize) -> Pixels {
        let records = self.line_records.borrow();
        let line_idx = self.doc.buffer.byte_to_line(buffer_offset);
        if let Some(rec) = records.iter().find(|r| r.line_index == line_idx) {
            let disp = rec.projected.buffer_to_display(buffer_offset);
            if let Some(pt) =
                wrapped_lines_position_for_index(&rec.wrapped_lines, disp, rec.line_height)
            {
                return rec.bounds.left() + pt.x;
            }
            return rec.bounds.left();
        }
        px(120.0)
    }

    /// 根据当前滚动视口高度与正文字号估算翻页动作跨越的行数（最少 10 行）。
    fn page_line_step(&self) -> isize {
        let vp_h = f32::from(self.scroll_handle.bounds().size.height);
        let line_h = self.base_font_size() * self.config.line_height;
        compute_page_line_step(vp_h, line_h)
    }

    fn move_vertical(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        self.commit_active_composition(true, cx);
        let cur_byte = self.doc.cursor_byte();
        let target_x = if let Some(x) = self.preferred_x {
            x
        } else {
            let x = self.caret_screen_x(cur_byte);
            self.preferred_x = Some(x);
            x
        };

        let cur_line = self.doc.cursor_line();

        // 优先尝试在当前逻辑行（含 `<br>` 多分段与段内软换行）内部按视觉行偏移平滑移动。
        if delta != 0 {
            let within_line_offset = {
                let records = self.line_records.borrow();
                records
                    .iter()
                    .find(|r| r.line_index == cur_line)
                    .and_then(|rec| {
                        let total_rows = wrapped_lines_visual_row_count(&rec.wrapped_lines);
                        if total_rows <= 1 {
                            return None;
                        }
                        let lh = f32::from(rec.line_height).max(1.0);
                        let disp = rec.projected.buffer_to_display(cur_byte);
                        let segs = wrapped_segment_metrics(&rec.wrapped_lines, rec.line_height);
                        let (seg_ix, local_idx, _y_off) = locate_wrapped_segment(&segs, disp);
                        let wl = rec.wrapped_lines.get(seg_ix)?;
                        let rows_before: usize = rec.wrapped_lines[..seg_ix]
                            .iter()
                            .map(|w| w.wrap_boundaries.len() + 1)
                            .sum();
                        let seg_pos = wl
                            .position_for_index(local_idx, rec.line_height)
                            .unwrap_or_default();
                        let row_in_seg =
                            (((f32::from(seg_pos.y) + lh * 0.25) / lh).floor().max(0.0) as usize)
                                .min(wl.wrap_boundaries.len());
                        let cur_row = (rows_before + row_in_seg).min(total_rows - 1);
                        let target_row_isize = cur_row as isize + delta;
                        if target_row_isize < 0 || target_row_isize >= total_rows as isize {
                            return None;
                        }
                        let mut next_row = target_row_isize as usize;
                        let local_x = (target_x - rec.bounds.left()).max(px(0.0));
                        let mut next_disp = wrapped_lines_index_for_visual_row(
                            &rec.wrapped_lines,
                            next_row,
                            local_x,
                            rec.line_height,
                        )?;
                        // 规避 GPUI 软换行边界索引归属上一行末尾导致的原地踏步
                        if (delta > 0 && next_disp <= disp) || (delta < 0 && next_disp >= disp) {
                            if delta > 0 && next_row + 1 < total_rows {
                                next_row += 1;
                            } else if delta < 0
                                && let Some(prev) = next_row.checked_sub(1)
                            {
                                next_row = prev;
                            } else {
                                return None;
                            }
                            next_disp = wrapped_lines_index_for_visual_row(
                                &rec.wrapped_lines,
                                next_row,
                                local_x,
                                rec.line_height,
                            )?;
                        }
                        Some(rec.projected.display_to_buffer(next_disp))
                    })
            };
            if let Some(offset) = within_line_offset {
                self.finish_cursor_move(offset, extend, false, cx);
                return;
            }
        }

        let next_line = if delta < 0 {
            cur_line.saturating_sub(delta.unsigned_abs())
        } else {
            (cur_line + delta as usize).min(self.doc.buffer.len_lines().saturating_sub(1))
        };

        let target_offset = {
            let records = self.line_records.borrow();
            if let Some(rec) = records.iter().find(|r| r.line_index == next_line) {
                if !rec.wrapped_lines.is_empty() {
                    let total_rows = wrapped_lines_visual_row_count(&rec.wrapped_lines);
                    let entry_row =
                        visual_row_entry_for_line_move(cur_line, next_line, delta, total_rows);
                    let local_x = (target_x - rec.bounds.left()).max(px(0.0));
                    let disp = wrapped_lines_index_for_visual_row(
                        &rec.wrapped_lines,
                        entry_row,
                        local_x,
                        rec.line_height,
                    )
                    .unwrap_or(0);
                    rec.projected.display_to_buffer(disp)
                } else {
                    clamp_offset_out_of_hidden_prefix(&self.doc, rec.buffer_range.start)
                }
            } else {
                let raw = self.doc.buffer.line_byte_range(next_line).start;
                clamp_offset_out_of_hidden_prefix(&self.doc, raw)
            }
        };

        self.finish_cursor_move(target_offset, extend, false, cx);
    }

    fn finish_cursor_move(
        &mut self,
        offset: usize,
        extend: bool,
        clear_preferred_x: bool,
        cx: &mut Context<Self>,
    ) {
        if clear_preferred_x {
            self.preferred_x = None;
        }
        self.doc.set_cursor(offset, extend);
        self.sync_viewport_outline_with_cursor(cx);
        self.scroll_to_cursor();
        cx.notify();
    }

    // --- Action handlers ---

    fn on_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let target = self.doc.smart_move_left_offset(false);
        self.finish_cursor_move(target, false, true, cx);
    }

    fn on_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let target = self.doc.smart_move_right_offset(false);
        self.finish_cursor_move(target, false, true, cx);
    }

    fn on_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.move_vertical(-1, false, cx);
    }

    fn on_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.move_vertical(1, false, cx);
    }

    fn on_select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let prev = self.doc.smart_move_left_offset(true);
        self.finish_cursor_move(prev, true, true, cx);
    }

    fn on_select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let next = self.doc.smart_move_right_offset(true);
        self.finish_cursor_move(next, true, true, cx);
    }

    fn on_select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.move_vertical(-1, true, cx);
    }

    fn on_select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.move_vertical(1, true, cx);
    }

    fn on_home(&mut self, _: &MoveHome, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let start = self.doc.smart_home_offset();
        self.finish_cursor_move(start, false, true, cx);
    }

    fn on_end(&mut self, _: &MoveEnd, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let end = self.doc.buffer.line_byte_range(self.doc.cursor_line()).end;
        self.finish_cursor_move(end, false, true, cx);
    }

    fn on_select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let start = self.doc.smart_home_offset();
        self.finish_cursor_move(start, true, true, cx);
    }

    fn on_select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let end = self.doc.buffer.line_byte_range(self.doc.cursor_line()).end;
        self.finish_cursor_move(end, true, true, cx);
    }

    fn on_word_left(&mut self, _: &MoveWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let prev = self.doc.smart_move_word_left_offset(false);
        self.finish_cursor_move(prev, false, true, cx);
    }

    fn on_word_right(&mut self, _: &MoveWordRight, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let next = self.doc.smart_move_word_right_offset(false);
        self.finish_cursor_move(next, false, true, cx);
    }

    fn on_select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let prev = self.doc.smart_move_word_left_offset(true);
        self.finish_cursor_move(prev, true, true, cx);
    }

    fn on_select_word_right(
        &mut self,
        _: &SelectWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let next = self.doc.smart_move_word_right_offset(true);
        self.finish_cursor_move(next, true, true, cx);
    }

    fn on_doc_start(&mut self, _: &MoveDocumentStart, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let start = clamp_offset_out_of_hidden_prefix(&self.doc, 0);
        self.finish_cursor_move(start, false, true, cx);
    }

    fn on_doc_end(&mut self, _: &MoveDocumentEnd, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let end = self.doc.buffer.len_bytes();
        self.finish_cursor_move(end, false, true, cx);
    }

    fn on_select_doc_start(
        &mut self,
        _: &SelectDocumentStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let start = clamp_offset_out_of_hidden_prefix(&self.doc, 0);
        self.finish_cursor_move(start, true, true, cx);
    }

    fn on_select_doc_end(&mut self, _: &SelectDocumentEnd, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        self.commit_active_composition(true, cx);
        let end = self.doc.buffer.len_bytes();
        self.finish_cursor_move(end, true, true, cx);
    }

    fn on_page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        let step = self.page_line_step();
        self.move_vertical(-step, false, cx);
    }

    fn on_page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        let step = self.page_line_step();
        self.move_vertical(step, false, cx);
    }

    fn on_select_page_up(&mut self, _: &SelectPageUp, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        let step = self.page_line_step();
        self.move_vertical(-step, true, cx);
    }

    fn on_select_page_down(&mut self, _: &SelectPageDown, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            return;
        }
        let step = self.page_line_step();
        self.move_vertical(step, true, cx);
    }

    fn on_select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_active_composition(true, cx);
        self.doc.select_all();
        cx.notify();
    }

    fn on_backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() || self.doc.is_loading_full {
            return;
        }
        self.doc.backspace();
        self.emit_changed(cx);
    }

    fn on_delete(&mut self, _: &DeleteForward, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() || self.doc.is_loading_full {
            return;
        }
        self.doc.delete_forward();
        self.emit_changed(cx);
    }

    fn on_delete_word_backward(
        &mut self,
        _: &DeleteWordBackward,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_table_cell.is_some() || self.doc.is_loading_full {
            return;
        }
        self.doc.delete_word_backward();
        self.marked_range = self.doc.composition_range();
        self.emit_changed(cx);
    }

    fn on_delete_to_line_start(
        &mut self,
        _: &DeleteToLineStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_table_cell.is_some() {
            return;
        }
        let was_composing = self.commit_active_composition(false, cx);
        let rev_before = self.doc.edit_revision;
        self.doc.smart_delete_to_line_start();
        if self.doc.edit_revision != rev_before || was_composing {
            self.emit_changed(cx);
        }
    }

    fn on_enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() || self.doc.is_loading_full {
            return;
        }
        self.doc.smart_enter();
        self.emit_changed(cx);
    }

    fn on_soft_break(&mut self, _: &InsertSoftBreak, _: &mut Window, cx: &mut Context<Self>) {
        // 表格单元格激活时由 table_cell_input 的 MultilineInput 处理 Shift+Enter，避免误改主文档。
        if self.active_table_cell.is_some() {
            return;
        }
        let was_composing = self.commit_active_composition(false, cx);
        let rev_before = self.doc.edit_revision;
        self.doc.smart_soft_break();
        if self.doc.edit_revision != rev_before || was_composing {
            self.emit_changed(cx);
        }
    }

    fn on_tab(&mut self, _: &Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            self.move_table_cell_tab(true, window, cx);
            return;
        }
        let was_composing = self.commit_active_composition(false, cx);
        let rev_before = self.doc.edit_revision;
        self.doc.indent_selection();
        if self.doc.edit_revision != rev_before || was_composing {
            self.emit_changed(cx);
        }
    }

    fn on_shift_tab(&mut self, _: &ShiftTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() {
            self.move_table_cell_tab(false, window, cx);
            return;
        }
        let was_composing = self.commit_active_composition(false, cx);
        let rev_before = self.doc.edit_revision;
        self.doc.outdent_selection();
        if self.doc.edit_revision != rev_before || was_composing {
            self.emit_changed(cx);
        }
    }

    fn on_undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        let exited_table_cell = self.active_table_cell.take().is_some();
        let had_block_drag = self.has_any_block_drag_state();
        self.clear_block_drag_state();
        if exited_table_cell {
            window.focus(&self.focus_handle);
        }
        let was_composing = self.commit_active_composition(false, cx);
        if self.doc.undo() || was_composing {
            self.emit_changed(cx);
        } else if exited_table_cell || had_block_drag {
            cx.notify();
        }
    }

    fn on_redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        let exited_table_cell = self.active_table_cell.take().is_some();
        let had_block_drag = self.has_any_block_drag_state();
        self.clear_block_drag_state();
        if exited_table_cell {
            window.focus(&self.focus_handle);
        }
        let was_composing = self.commit_active_composition(false, cx);
        if self.doc.redo() || was_composing {
            self.emit_changed(cx);
        } else if exited_table_cell || had_block_drag {
            cx.notify();
        }
    }

    /// 判断当前主文档光标（或选区起点）是否处于代码块内。
    fn is_cursor_in_code_block(&self) -> bool {
        is_selection_in_code_block(&self.doc)
    }

    /// 读取当前主文档选区内的原始 Markdown 文本；选区为空或处于表格单元格编辑态时返回 `None`。
    fn selected_markdown_text(&self) -> Option<String> {
        if self.active_table_cell.is_some() {
            return None;
        }
        let range = self
            .doc
            .buffer
            .clamp_range_to_char_boundary(self.doc.selection.range());
        if range.is_empty() {
            None
        } else {
            Some(self.doc.buffer.slice_string(range))
        }
    }

    fn on_copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(selected) = self.selected_markdown_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(selected));
        }
    }

    fn on_copy_plain(&mut self, _: &CopyAsPlainText, _: &mut Window, cx: &mut Context<Self>) {
        let Some(selected) = self.selected_markdown_text() else {
            return;
        };
        let plain = strip_markdown_to_plain_text(&selected);
        cx.write_to_clipboard(ClipboardItem::new_string(plain));
        cx.emit(EditorEvent::Notify("已复制为纯文本".into()));
    }

    fn on_copy_html(&mut self, _: &CopyAsHtml, _: &mut Window, cx: &mut Context<Self>) {
        let Some(selected) = self.selected_markdown_text() else {
            return;
        };
        let fragment = markdown_to_html_fragment(&selected, &self.theme.colors.syntax_theme);
        let plain = strip_markdown_to_plain_text(&selected);
        match with_system_clipboard(|cb| cb.set_html(fragment.as_str(), Some(plain.as_str()))) {
            Some(Ok(())) => {
                cx.emit(EditorEvent::Notify("已复制为 HTML".into()));
            }
            _ => {
                cx.write_to_clipboard(ClipboardItem::new_string(fragment));
                cx.emit(EditorEvent::Notify(
                    "已复制 HTML 源码（系统富文本剪贴板不可用）".into(),
                ));
            }
        }
    }

    fn on_cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() || self.doc.is_loading_full {
            return;
        }
        let was_composing = self.commit_active_composition(false, cx);
        let rev_before = self.doc.edit_revision;
        let range = self
            .doc
            .buffer
            .clamp_range_to_char_boundary(self.doc.selection.range());
        if !range.is_empty() {
            let selected = self.doc.buffer.slice_string(range.clone());
            cx.write_to_clipboard(ClipboardItem::new_string(selected));
            self.doc.replace_range(range, "", CoalesceKind::None);
        }
        if self.doc.edit_revision != rev_before || was_composing {
            self.emit_changed(cx);
        }
    }

    fn on_paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() || self.doc.is_loading_full {
            return;
        }
        let was_composing = self.commit_active_composition(false, cx);
        let rev_before = self.doc.edit_revision;

        // 1. 提取纯文本（优先 GPUI 剪贴板，缺失时回退共享系统剪贴板）
        // 在 Linux X11 / Windows 下 GPUI 仅返回单一剪贴板条目（X11 甚至图片优先于文本），
        // 先探测系统纯文本再决定是否走纯图片落盘，避免图文混合粘贴被图片分支误截胡。
        let gpui_item = cx.read_from_clipboard();
        let gpui_plain = gpui_item
            .as_ref()
            .and_then(|item| item.text())
            .filter(|s| !s.is_empty());
        let plain = gpui_plain.or_else(|| {
            with_system_clipboard(arboard::Clipboard::get_text)
                .and_then(Result::ok)
                .filter(|s| !s.is_empty())
        });

        // 2. 纯文本为空且 GPUI 剪贴板包含图片时，沿用既有异步 PNG 落盘并插入图片流程
        if plain.is_none()
            && let Some(item) = gpui_item.as_ref()
        {
            for entry in item.entries() {
                if let ClipboardEntry::Image(gpui_img) = entry {
                    if was_composing {
                        self.emit_changed(cx);
                    }
                    let raw_bytes = gpui_img.bytes.clone();
                    let doc_path = self.doc.path.clone();
                    let folder = expand_image_save_folder(
                        &self.config.image_save_folder,
                        doc_path.as_deref(),
                    );
                    cx.spawn(async move |this, cx| {
                        let saved = crate::io_pool::run_blocking_io(move || {
                            let decoded = image::load_from_memory(&raw_bytes).ok()?;
                            let rgba = decoded.to_rgba8();
                            let (w, h) = rgba.dimensions();
                            save_rgba_png(doc_path.as_deref(), &folder, w, h, rgba.as_raw())
                                .ok()
                                .map(|(_, md_ref)| md_ref)
                        })
                        .await;
                        if let Some(md_ref) = saved {
                            let _ = this.update(cx, |this, cx| {
                                let rev = this.doc.edit_revision;
                                this.doc.insert_text(&md_ref);
                                if this.doc.edit_revision != rev {
                                    cx.emit(EditorEvent::Notify(format!("图片已保存：{md_ref}")));
                                    this.emit_changed(cx);
                                }
                            });
                        }
                    })
                    .detach();
                    return;
                }
            }
        }

        let in_code_block = self.is_cursor_in_code_block();

        // 3. 正文区选字贴 URL 自动成链（优先于 HTML→Markdown 富文本转换）
        if !in_code_block
            && let Some(raw_plain) = plain.as_deref()
            && self.doc.try_paste_url_on_selection(raw_plain)
        {
            if self.doc.edit_revision != rev_before || was_composing {
                self.emit_changed(cx);
            }
            return;
        }

        // 4. 正文区尝试读取 HTML 并执行智能粘贴路由，代码块内或无语义 HTML 自动退回纯文本
        let html = if in_code_block {
            None
        } else {
            with_system_clipboard(|cb| cb.get().html())
                .and_then(Result::ok)
                .filter(|s| !s.is_empty())
        };

        if let Some(text) =
            resolve_smart_paste_text(in_code_block, plain.as_deref(), html.as_deref())
            && !text.is_empty()
        {
            self.doc.insert_text(&text);
            if self.doc.edit_revision != rev_before || was_composing {
                self.emit_changed(cx);
            }
            return;
        }

        // 5. 纯截图兜底：通过共享系统剪贴板读取原生 RGBA 图片，后台编码写盘
        if let Some(img_data) =
            with_system_clipboard(arboard::Clipboard::get_image).and_then(Result::ok)
        {
            if was_composing {
                self.emit_changed(cx);
            }
            let w = img_data.width as u32;
            let h = img_data.height as u32;
            let rgba_bytes = img_data.bytes.into_owned();
            let doc_path = self.doc.path.clone();
            let folder =
                expand_image_save_folder(&self.config.image_save_folder, doc_path.as_deref());
            cx.spawn(async move |this, cx| {
                let saved = crate::io_pool::run_blocking_io(move || {
                    save_rgba_png(doc_path.as_deref(), &folder, w, h, &rgba_bytes)
                        .ok()
                        .map(|(_, md_ref)| md_ref)
                })
                .await;
                if let Some(md_ref) = saved {
                    let _ = this.update(cx, |this, cx| {
                        let rev = this.doc.edit_revision;
                        this.doc.insert_text(&md_ref);
                        if this.doc.edit_revision != rev {
                            cx.emit(EditorEvent::Notify(format!("截图已保存：{md_ref}")));
                            this.emit_changed(cx);
                        }
                    });
                }
            })
            .detach();
            return;
        }

        if was_composing {
            self.emit_changed(cx);
        }
    }

    fn on_paste_plain(&mut self, _: &PasteAsPlainText, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_table_cell.is_some() || self.doc.is_loading_full {
            return;
        }
        let was_composing = self.commit_active_composition(false, cx);
        let rev_before = self.doc.edit_revision;

        // 仅读取纯文本（GPUI 优先，回退系统剪贴板），跳过 HTML 转换与选字贴 URL 成链
        let plain = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                with_system_clipboard(arboard::Clipboard::get_text)
                    .and_then(Result::ok)
                    .filter(|s| !s.is_empty())
            });

        if let Some(text) = plain {
            self.doc.insert_text(&text);
        }

        if self.doc.edit_revision != rev_before || was_composing {
            self.emit_changed(cx);
        }
    }

    // --- Typora Formatting Actions ---

    /// 在主文档可编辑状态下执行格式化或块级插入操作：
    /// 拦截表格单元格编辑态与大文件只读阶段，先提交未完成 IME，仅在实际修改或提交预编辑时广播变更。
    fn apply_main_doc_edit(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Document)) {
        if self.active_table_cell.is_some() || self.doc.is_loading_full {
            return;
        }
        let was_composing = self.commit_active_composition(false, cx);
        let rev_before = self.doc.edit_revision;
        edit(&mut self.doc);
        if self.doc.edit_revision != rev_before || was_composing {
            self.emit_changed(cx);
        }
    }

    fn on_bold(&mut self, _: &FormatBold, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_inline_wrap("**"));
    }

    fn on_italic(&mut self, _: &FormatItalic, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_inline_wrap("*"));
    }

    fn on_inline_code(&mut self, _: &FormatInlineCode, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_inline_wrap("`"));
    }

    fn on_strike(&mut self, _: &FormatStrikethrough, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_inline_wrap("~~"));
    }

    fn on_highlight(&mut self, _: &FormatHighlight, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_inline_wrap("=="));
    }

    fn on_insert_link(&mut self, _: &InsertLink, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, Document::insert_link);
    }

    fn on_heading_1(&mut self, _: &Heading1, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.set_heading(1));
    }
    fn on_heading_2(&mut self, _: &Heading2, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.set_heading(2));
    }
    fn on_heading_3(&mut self, _: &Heading3, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.set_heading(3));
    }
    fn on_heading_4(&mut self, _: &Heading4, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.set_heading(4));
    }
    fn on_heading_5(&mut self, _: &Heading5, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.set_heading(5));
    }
    fn on_heading_6(&mut self, _: &Heading6, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.set_heading(6));
    }
    fn on_paragraph(&mut self, _: &Paragraph, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.set_heading(0));
    }
    fn on_blockquote(&mut self, _: &ToggleBlockquote, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_line_prefix("> "));
    }
    fn on_bullet_list(&mut self, _: &ToggleBulletList, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_line_prefix("- "));
    }
    fn on_ordered_list(&mut self, _: &ToggleOrderedList, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_line_prefix("1. "));
    }
    fn on_task_list(&mut self, _: &ToggleTaskList, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.toggle_line_prefix("- [ ] "));
    }
    fn on_code_block(&mut self, _: &InsertCodeBlock, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.insert_code_block("rust"));
    }
    fn on_math_block(&mut self, _: &InsertMathBlock, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, Document::insert_math_block);
    }
    fn on_insert_table(&mut self, _: &InsertTable, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, |doc| doc.insert_table(3, 2));
    }
    fn on_insert_hr(&mut self, _: &InsertHr, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_main_doc_edit(cx, Document::insert_hr);
    }

    fn on_char_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    /// 捕获指定窗口坐标处的编辑器上下文并发射 `EditorEvent::OpenContextMenu`。
    fn open_context_menu_at(
        &mut self,
        pos: Point<Pixels>,
        table_cell: Option<ActiveTableCell>,
        cx: &mut Context<Self>,
    ) {
        self.commit_active_composition(true, cx);
        self.is_selecting = false;
        self.table_drag = None;
        self.link_press = None;
        self.pending_link_click = None;
        self.preferred_x = None;
        self.mermaid_active = None;
        self.mermaid_pan = None;

        let is_read_only = self.doc.is_loading_full;

        if let Some(cell) = table_cell
            && let Some(block) = self.doc.blocks.get(cell.block_ix).cloned()
            && let BlockKind::Table { model, .. } = block.kind
        {
            // 退出表格单元格内联输入框并清理其他块的源码展开态，
            // 避免右键菜单出现“看起来启用但静默无反应”的剪贴板陷阱，并将光标稳在表格块内。
            self.active_table_cell = None;
            if self.active_source_block != Some(cell.block_ix) {
                self.active_source_block = None;
            }
            if let Some(src) = self.active_table_source
                && (src.start_line != block.line_range.start
                    || src.end_line != block.line_range.end)
            {
                self.active_table_source = None;
            }
            self.doc.set_cursor(block.range.start, false);

            let cell_raw = if cell.is_header {
                model.headers.get(cell.col_ix).map(String::as_str)
            } else {
                model
                    .rows
                    .get(cell.row_ix)
                    .and_then(|r| r.get(cell.col_ix))
                    .map(String::as_str)
            }
            .unwrap_or("");
            let link_url = first_link_in_markdown_cell(cell_raw);
            let req = EditorContextMenuRequest {
                position: pos,
                has_selection: false,
                in_code_block: false,
                is_read_only,
                is_paragraph: false,
                link_url,
                table_cell: Some(cell),
                table_col_count: model.col_count(),
                heading_level: None,
                in_blockquote: false,
                in_list: false,
            };
            cx.emit(EditorEvent::OpenContextMenu(req));
            cx.notify();
            return;
        }

        // 主画布非表格右键：退出可能残留的表格单元格聚焦并定位光标（若落在既有选区内则保留选区）。
        self.active_table_cell = None;
        let hit_offset = self.hit_test(pos);
        if let Some(target_off) = resolve_right_click_cursor_target(&self.doc, hit_offset) {
            let click_line = self.doc.buffer.byte_to_line(target_off);
            if let Some(src) = self.active_table_source
                && (click_line < src.start_line || click_line >= src.end_line)
            {
                self.active_table_source = None;
            }
            if let Some(sb_ix) = self.active_source_block {
                let keep = self
                    .doc
                    .blocks
                    .get(sb_ix)
                    .is_some_and(|b| target_off >= b.range.start && target_off <= b.range.end);
                if !keep {
                    self.active_source_block = None;
                }
            }
            self.doc.set_cursor(target_off, false);
        }

        let has_selection = !self.doc.selection.is_collapsed();
        let in_code_block = self.is_cursor_in_code_block();
        let link_url = self.link_at_point_strict(pos);
        let (heading_level, in_blockquote, in_list, is_paragraph) = self
            .doc
            .active_block_index()
            .and_then(|ix| self.doc.blocks.get(ix))
            .map(|b| classify_block_for_context_menu(&b.kind))
            .unwrap_or((None, false, false, false));

        let req = EditorContextMenuRequest {
            position: pos,
            has_selection,
            in_code_block,
            is_read_only,
            is_paragraph,
            link_url,
            table_cell: None,
            table_col_count: 0,
            heading_level,
            in_blockquote,
            in_list,
        };
        cx.emit(EditorEvent::OpenContextMenu(req));
        cx.notify();
    }

    fn on_right_click(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.cancel_block_drag(cx) {
            cx.stop_propagation();
            return;
        }
        self.clear_block_drag_state();
        window.focus(&self.focus_handle);
        self.open_context_menu_at(event.position, None, cx);
    }

    /// 触发指定围栏代码块的顶层语言下拉选择器（大文件只读加载态下忽略）。
    fn open_code_lang_picker(
        &mut self,
        block_index: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full {
            return;
        }
        let was_composing = self.commit_active_composition(true, cx);
        let had_table_cell = self.active_table_cell.take().is_some();
        let had_mermaid_active = self.mermaid_active.take().is_some();
        let had_mermaid_pan = self.mermaid_pan.take().is_some();
        let had_mermaid = had_mermaid_active || had_mermaid_pan;
        self.is_selecting = false;
        self.table_drag = None;
        self.link_press = None;
        self.pending_link_click = None;
        // 核对目标块仍是代码块并读取最新语言，避免陈旧索引或非代码块误弹。
        let Some(BlockKind::CodeBlock { lang, .. }) =
            self.doc.blocks.get(block_index).map(|b| &b.kind)
        else {
            if was_composing || had_table_cell || had_mermaid {
                cx.notify();
            }
            return;
        };
        let effective_lang = lang
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("")
            .to_string();
        cx.emit(EditorEvent::OpenCodeLangPicker(CodeLangPickerRequest {
            doc_id: self.doc.id,
            edit_revision: self.doc.edit_revision,
            block_index,
            current_lang: effective_lang,
            position,
        }));
        if was_composing || had_table_cell || had_mermaid {
            cx.notify();
        }
    }

    /// 原位更新指定围栏代码块的语言标识（供顶层语言下拉选择器调用）。
    pub fn set_code_block_language(
        &mut self,
        block_index: usize,
        new_lang: &str,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full {
            return;
        }
        let had_table_cell = self.active_table_cell.take().is_some();
        let was_composing = self.commit_active_composition(false, cx);
        let changed = self.doc.set_code_block_language(block_index, new_lang);
        if changed {
            // 同步清除该块 Mermaid 视图态，既取消在途 180ms 清晰化重栅格化，也避免切回时残留旧缩放/平移。
            self.mermaid_views.remove(&block_index);
            if self.mermaid_active == Some(block_index) {
                self.mermaid_active = None;
            }
            if self.mermaid_pan.is_some_and(|p| p.block_ix == block_index) {
                self.mermaid_pan = None;
            }
        }
        if changed || was_composing {
            // 仅通知文档变更与重绘，不强行滚动回旧光标位置，避免长文档异位改语言时视口跳离当前代码块。
            self.emit_document_changed(false, cx);
        } else if had_table_cell {
            cx.notify();
        }
    }

    /// 在标题 `Hx` 徽标点击处请求打开顶层标题级别选择器（先提交 IME 并清理表格/Mermaid 活跃态）。
    fn open_heading_level_picker(
        &mut self,
        line_idx: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full || self.doc.view_mode != ViewMode::LivePreview {
            return;
        }
        let was_composing = self.commit_active_composition(true, cx);
        let had_table_cell = self.active_table_cell.take().is_some();
        let had_mermaid_active = self.mermaid_active.take().is_some();
        let had_mermaid_pan = self.mermaid_pan.take().is_some();
        let had_mermaid = had_mermaid_active || had_mermaid_pan;
        self.is_selecting = false;
        self.table_drag = None;
        self.link_press = None;
        self.pending_link_click = None;

        let Some(current_level) = self.doc.blocks.iter().find_map(|block| {
            if block.line_range.start == line_idx
                && block.line_range.end == line_idx + 1
                && let BlockKind::Heading { level, .. } = block.kind
            {
                return Some(level);
            }
            None
        }) else {
            if was_composing || had_table_cell || had_mermaid {
                cx.notify();
            }
            return;
        };

        cx.emit(EditorEvent::OpenHeadingLevelPicker(
            HeadingLevelPickerRequest {
                doc_id: self.doc.id,
                edit_revision: self.doc.edit_revision,
                line_idx,
                current_level,
                position,
            },
        ));
        if was_composing || had_table_cell || had_mermaid {
            cx.notify();
        }
    }

    /// 原位更新指定标题行的级别（供顶层标题级别选择器调用，不强行滚动视口回旧光标）。
    pub fn set_heading_at_line(&mut self, line_idx: usize, level: u8, cx: &mut Context<Self>) {
        if self.doc.is_loading_full {
            return;
        }
        let had_table_cell = self.active_table_cell.take().is_some();
        let was_composing = self.commit_active_composition(false, cx);
        let changed = self.doc.set_heading_at_line(line_idx, level);
        if changed || was_composing {
            // 不强制将视口跳回旧光标，确保悬停修改远端标题时页面保持稳定。
            self.emit_document_changed(false, cx);
        } else if had_table_cell {
            cx.notify();
        }
    }

    /// 开始大纲拖动前收口编辑器内临时交互态并提交活跃 IME 预编辑，防止偏移漂移。
    pub fn prepare_for_outline_drag(&mut self, cx: &mut Context<Self>) {
        let was_composing = self.commit_active_composition(false, cx);
        let had_transient = self.active_table_cell.take().is_some()
            || self.table_drag.take().is_some()
            || self.active_source_block.take().is_some()
            || self.active_table_source.take().is_some()
            || self.mermaid_active.take().is_some()
            || self.mermaid_pan.take().is_some()
            || self.is_selecting
            || self.link_press.take().is_some()
            || self.pending_link_click.take().is_some()
            || self.has_any_block_drag_state();
        self.clear_block_drag_state();
        self.is_selecting = false;
        if was_composing {
            self.emit_document_changed(false, cx);
        } else if had_transient {
            cx.notify();
        }
    }

    /// 执行大纲章节原子搬移，同步刷新文档变更事件并将光标与视口定位至搬移后的标题。
    pub fn move_outline_section(
        &mut self,
        src_idx: usize,
        drop: OutlineDropPosition,
        cx: &mut Context<Self>,
    ) -> Option<OutlineMoveOutcome> {
        if self.doc.is_loading_full {
            return None;
        }
        self.prepare_for_outline_drag(cx);
        let outcome = self.doc.move_outline_section(src_idx, drop)?;
        self.emit_document_changed(false, cx);
        self.jump_to_byte(outcome.new_heading_byte_offset, cx);
        Some(outcome)
    }

    // --- Mouse Handlers ---

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_block_drag_state();
        self.commit_active_composition(true, cx);
        self.active_table_cell = None;
        self.table_drag = None;
        self.link_click_consumed = false;
        // 点到图表以外：把滚轮还给页面滚动。
        self.mermaid_active = None;
        window.focus(&self.focus_handle);
        self.preferred_x = None;
        let offset = self.hit_test(event.position);
        self.pending_link_click = if link_modifier_held(&event.modifiers) {
            None
        } else {
            self.link_at_point(event.position)
        };
        if self.pending_link_click.is_some() {
            // 点链接不挪光标（避免把所在块切成编辑态）；拖动时才转为选区。
            self.link_press = Some((event.position, offset));
            self.is_selecting = false;
            cx.notify();
            return;
        }
        self.link_press = None;
        let click_line = self.doc.buffer.byte_to_line(offset);
        if let Some(src) = self.active_table_source {
            if click_line < src.start_line || click_line >= src.end_line {
                self.active_table_source = None;
            }
        }
        if let Some(sb_ix) = self.active_source_block {
            let keep = self
                .doc
                .blocks
                .get(sb_ix)
                .is_some_and(|b| offset >= b.range.start && offset <= b.range.end);
            if !keep {
                self.active_source_block = None;
            }
        }
        // 双击选词（含合并 `_` 标识符），三击选中当前逻辑行/段；均关闭拖选避免微动缩回选区。
        if event.click_count == 2 {
            let r = self.doc.buffer.word_range_at(offset);
            self.doc.selection = zeroview_core::Selection::new(r.start, r.end);
            self.doc.selection_reversed = false;
            self.is_selecting = false;
            cx.notify();
            return;
        }
        if event.click_count >= 3 {
            let r = self.doc.buffer.line_select_range(offset);
            self.doc.selection = zeroview_core::Selection::new(r.start, r.end);
            self.doc.selection_reversed = false;
            self.is_selecting = false;
            cx.notify();
            return;
        }
        self.is_selecting = true;
        self.doc.set_cursor(offset, event.modifiers.shift);
        cx.notify();
    }

    /// 悬停在链接上时光标自动切换为手型；按住编辑修饰键时恢复文本光标。
    /// 修饰键状态同时用于表格/HTML 内链接的可点击区域开关。
    fn refresh_link_cursor(
        &mut self,
        position: Option<Point<Pixels>>,
        modifiers: &Modifiers,
        cx: &mut Context<Self>,
    ) {
        let modifier_down = link_modifier_held(modifiers);
        let active =
            !modifier_down && position.is_some_and(|pos| self.link_at_point(pos).is_some());
        if modifier_down != self.link_modifier_down || active != self.link_cursor_active {
            self.link_modifier_down = modifier_down;
            self.link_cursor_active = active;
            cx.notify();
        }
    }

    /// 构造链接跳转回调：表格与 HTML 预览里的链接统一走 `activate_link`。
    /// 未按住编辑修饰键时链接可直接点击，按住时交给单元格/文本自己处理。
    fn link_click_handler(&self, cx: &Context<Self>) -> Option<LinkClickHandler> {
        if self.link_modifier_down {
            return None;
        }
        let weak = cx.entity().downgrade();
        Some(std::rc::Rc::new(move |url: &str, app: &mut App| {
            if let Some(entity) = weak.upgrade() {
                let _ = entity.update(app, |this, cx| this.activate_link(url, cx));
            }
        }))
    }

    fn on_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = self.last_mouse_pos;
        self.refresh_link_cursor(position, &event.modifiers, cx);
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.last_mouse_pos = Some(event.position);
        if self.handle_block_drag_move(event.position, window, cx) {
            cx.stop_propagation();
            return;
        }
        self.refresh_link_cursor(Some(event.position), &event.modifiers, cx);
        // 被拖的表格行/列跟着指针走。
        if let Some(drag) = self.table_drag.as_mut() {
            drag.pointer = event.position;
            drag.target = Self::table_drag_target_at(drag, event.position);
        }
        if self.table_drag.is_some() {
            self.schedule_table_frames(window, cx);
        }
        // 点住链接后开始拖动：放弃跳转，改为从链接处拉选。
        if let Some((start, offset)) = self.link_press {
            let dx = f32::from(event.position.x - start.x);
            let dy = f32::from(event.position.y - start.y);
            if dx * dx + dy * dy > 16.0 {
                self.link_press = None;
                self.pending_link_click = None;
                self.is_selecting = true;
                self.doc.set_cursor(offset, false);
                self.doc.set_cursor(self.hit_test(event.position), true);
                cx.notify();
            }
        }
        // 表格/HTML 里的链接由 InteractiveText 在重绘时判定悬停，
        // 移动鼠标时主动重绘，手型光标才能跟上指针。
        if self.pending_link_click.is_some()
            || self.table_drag.is_some()
            || self.mermaid_pan.is_some()
        {
            cx.notify();
        }
        if self.handle_scrollbar_drag_move(event.position.y, cx) {
            if self.hovered_drag_unit_head.take().is_some() {
                cx.notify();
            }
            return;
        }
        if self.is_selecting {
            if self.hovered_drag_unit_head.take().is_some() {
                cx.notify();
            }
            let offset = self.hit_test(event.position);
            self.doc.set_cursor(offset, true);
            cx.notify();
            return;
        }
        // 非拖动/框选态下轻量更新当前悬停语义块首行，确保多行段落/引用手柄不闪烁。
        let next_head = if self.doc.view_mode == ViewMode::LivePreview
            && !self.doc.is_loading_full
            && self.table_drag.is_none()
            && self.active_table_source.is_none()
            && self.mermaid_pan.is_none()
        {
            self.drag_unit_head_at_point(event.position)
        } else {
            None
        };
        if next_head != self.hovered_drag_unit_head {
            self.hovered_drag_unit_head = next_head;
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.block_drag.is_some() {
            self.finish_block_drag(event.position, window, cx);
            return;
        }
        let was_selecting = self.is_selecting;
        let pending_link = self.pending_link_click.take();
        self.link_press = None;
        self.is_selecting = false;
        self.finish_table_drag(window, cx);
        self.mermaid_pan = None;
        self.end_scrollbar_drag(cx);
        // 点一下就松开、没有拖选出选区，才把它当作链接跳转。
        if let Some(url) = pending_link
            && self.doc.selection.is_collapsed()
        {
            self.activate_link(&url, cx);
            return;
        }
        // 打字机模式下仅在正文普通左键单击（非拖选、非链接点击、非表格单元格编辑）松手后居中，
        // 避免鼠标按下瞬间跳动导致拖选错位。
        if self.config.typewriter_mode
            && was_selecting
            && self.doc.selection.is_collapsed()
            && !self.link_click_consumed
            && self.active_table_cell.is_none()
        {
            self.set_pending_typewriter_center(true);
            cx.notify();
        }
    }

    /// 指针在窗口外松开：中止链接跳转与所有拖动，不做跳转。
    fn on_mouse_up_out(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_link_click = None;
        self.link_press = None;
        self.is_selecting = false;
        self.table_drag = None;
        self.mermaid_pan = None;
        self.end_scrollbar_drag(cx);
        if self.block_drag.is_some() {
            // 若指针只是微移到编辑区边缘（如标签栏 48px 容差内），交由 finish_block_drag 按当前落点语义决定提交或取消。
            self.finish_block_drag(event.position, window, cx);
            return;
        }
        self.clear_block_drag_state();
        cx.notify();
    }

    fn on_drop_paths(&mut self, paths: &ExternalPaths, _: &mut Window, cx: &mut Context<Self>) {
        let mut image_paths = Vec::new();
        for p in paths.paths() {
            if is_image_path(p) {
                image_paths.push(p.clone());
            } else {
                cx.emit(EditorEvent::OpenExternalFile(p.clone()));
            }
        }
        // 大文件后台加载期间仍允许拖入打开其他文档，但禁止向只读缓冲插入图片。
        if image_paths.is_empty() || self.doc.is_loading_full {
            return;
        }
        let doc_path = self.doc.path.clone();
        if !self.config.copy_image_on_drop {
            let (refs, snippet) =
                build_direct_drop_image_snippet(&image_paths, doc_path.as_deref());
            if refs.is_empty() {
                return;
            }
            let was_composing = self.commit_active_composition(false, cx);
            let rev_before = self.doc.edit_revision;
            self.doc.insert_text(&snippet);
            let msg = if refs.len() == 1 {
                "已插入图片引用".to_string()
            } else {
                format!("已插入 {} 张图片引用", refs.len())
            };
            cx.emit(EditorEvent::Notify(msg));
            if self.doc.edit_revision != rev_before || was_composing {
                self.emit_changed(cx);
            }
            return;
        }

        let folder = expand_image_save_folder(&self.config.image_save_folder, doc_path.as_deref());
        cx.spawn(async move |this, cx| {
            let imported = crate::io_pool::run_blocking_io(move || {
                let mut refs = Vec::new();
                for p in image_paths {
                    if let Ok((_saved, md_ref)) =
                        import_image_file(&p, doc_path.as_deref(), &folder)
                    {
                        refs.push(md_ref);
                    }
                }
                refs
            })
            .await;
            if imported.is_empty() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                if this.doc.is_loading_full {
                    return;
                }
                let was_composing = this.commit_active_composition(false, cx);
                let rev_before = this.doc.edit_revision;
                let mut snippet = String::new();
                for md_ref in &imported {
                    snippet.push_str(md_ref);
                    snippet.push('\n');
                }
                this.doc.insert_text(&snippet);
                let msg = if imported.len() == 1 {
                    format!("已插入图片：{}", imported[0])
                } else {
                    format!("已插入 {} 张图片", imported.len())
                };
                cx.emit(EditorEvent::Notify(msg));
                if this.doc.edit_revision != rev_before || was_composing {
                    this.emit_changed(cx);
                }
            });
        })
        .detach();
    }

    // --- Rendering helpers ---

    #[allow(clippy::too_many_arguments)]
    fn make_live_line(
        &self,
        line_index: usize,
        prefix_len: usize,
        hide_prefix: bool,
        inline_parse_rel: usize,
        font: Font,
        font_size: f32,
        base_color: Hsla,
        code_hl: Option<Vec<(Range<usize>, Hsla)>>,
        placeholder: Option<SharedString>,
        cx: &Context<Self>,
    ) -> LiveLineElement {
        self.make_live_line_opts(
            line_index,
            prefix_len,
            hide_prefix,
            inline_parse_rel,
            font,
            font_size,
            base_color,
            code_hl,
            placeholder,
            false,
            true,
            false,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn make_raw_line(
        &self,
        line_index: usize,
        font: Font,
        font_size: f32,
        base_color: Hsla,
        code_hl: Option<Vec<(Range<usize>, Hsla)>>,
        placeholder: Option<SharedString>,
        cx: &Context<Self>,
    ) -> LiveLineElement {
        self.make_live_line_opts(
            line_index,
            0,
            false,
            0,
            font,
            font_size,
            base_color,
            code_hl,
            placeholder,
            false,
            false,
            true,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn make_live_line_opts(
        &self,
        line_index: usize,
        prefix_len: usize,
        hide_prefix: bool,
        inline_parse_rel: usize,
        font: Font,
        font_size: f32,
        base_color: Hsla,
        code_hl: Option<Vec<(Range<usize>, Hsla)>>,
        placeholder: Option<SharedString>,
        reveal_prefix_on_cursor: bool,
        reveal_inline_on_cursor: bool,
        force_source: bool,
        cx: &Context<Self>,
    ) -> LiveLineElement {
        let line_range = self.doc.buffer.line_byte_range(line_index);
        let line_text = self.doc.buffer.line_text(line_index);
        let source_mode = force_source || self.doc.view_mode == ViewMode::Source;
        let projected = ProjectedLine::project_with_options(
            &line_text,
            line_range.start,
            &self.doc.selection,
            LineProjectionOpts {
                prefix_marker_len: prefix_len,
                hide_prefix_when_inactive: hide_prefix,
                source_mode,
                inline_parse_start_rel: inline_parse_rel,
                reveal_prefix_on_cursor,
                reveal_inline_on_cursor,
            },
        );
        let caret_offset = self.doc.cursor_byte();
        let is_caret_line = self.doc.cursor_line() == line_index;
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
        let find_highlights = if self.find_matches.is_empty() {
            Vec::new()
        } else {
            let start_ix = self
                .find_matches
                .partition_point(|m| m.range.end <= line_range.start);
            let mut hits = Vec::new();
            for m in &self.find_matches[start_ix..] {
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
            .active_find_idx
            .and_then(|i| self.find_matches.get(i))
            .and_then(|m| clamp_match_to_line(&m.range));
        let italic_font = self.italic_for_font(&font, cx);

        LiveLineElement {
            editor: cx.entity(),
            line_index,
            projected,
            selection_range: self.doc.selection.range(),
            marked_range: self.marked_range.clone(),
            caret_offset,
            is_caret_line,
            font_size: px(font_size),
            line_height: px(font_size * self.config.line_height),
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
            code_syntax_highlights: code_hl,
            find_highlights,
            active_find_range,
            placeholder,
            records: self.line_records.clone(),
            shape_cache: self.live_shape_cache.clone(),
        }
    }

    /// 从单行正文（可选跳过隐藏块前缀 `prefix_len`）提取行内图片列表；
    /// 超过 `INLINE_PARSE_MAX_BYTES` 或无图片特征时零堆分配快速返回。
    fn extract_line_inline_images(
        &self,
        line_idx: usize,
        prefix_len: usize,
    ) -> Vec<InlineImageSpec> {
        if !buffer_line_has_inline_image_hint_with_prefix(&self.doc.buffer, line_idx, prefix_len) {
            return Vec::new();
        }
        let line_start = self.doc.buffer.line_byte_range(line_idx).start;
        let line_text = self.doc.buffer.line_text(line_idx);
        let rel = prefix_len.min(line_text.len());
        if line_text.is_char_boundary(rel) {
            extract_inline_images_from_line(&line_text[rel..], line_start + rel)
        } else {
            extract_inline_images_from_line(&line_text, line_start)
        }
    }

    /// 渲染可编辑正文块（段落/列表项/引用）下方的行内图片并排预览带。
    /// 支持本地图、远程 `http(s)://` 与 `data:` 图以及 `shields.io` 胶囊过渡/降级；
    /// 点击任意预览图将光标跳转至该图片源码起点并聚焦编辑器展开源码。
    fn render_inline_image_strip(
        &self,
        block_ix: usize,
        specs: &[InlineImageSpec],
        max_w: f32,
        pending: &mut RenderPendingJobs,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let base_sz = self.base_font_size();
        let safe_max_w = max_w.max(80.0);
        let mut strip = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_end()
            .gap(px(8.0))
            .mt(px(4.0));

        for (img_ix, spec) in specs.iter().enumerate() {
            let jump_offset = spec.full_range.start;
            let item_id = ElementId::Name(format!("inline-img-{block_ix}-{img_ix}").into());
            let make_chip = |label: String| -> gpui::AnyElement {
                div()
                    .max_w_full()
                    .min_w_0()
                    .px_2()
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(self.theme.colors.code_bg.gpui())
                    .border_1()
                    .border_color(self.theme.colors.border_subtle.gpui())
                    .text_xs()
                    .text_color(self.theme.colors.text_muted.gpui())
                    .child(label)
                    .into_any_element()
            };

            let inner: gpui::AnyElement = match classify_image_source(&spec.url) {
                ImageSourceKind::Local => {
                    match resolve_cached_local_image(
                        self.doc.path.as_deref(),
                        &spec.url,
                        &mut pending.probes,
                    ) {
                        LocalImageState::Ready { path, size } => {
                            if let Some((iw, ih)) = size.filter(|(w, h)| *w > 0 && *h > 0) {
                                let (w, h) = compute_inline_strip_img_size(
                                    (iw as f32, ih as f32),
                                    &spec.style_hints,
                                    safe_max_w,
                                );
                                fast_local_img(path)
                                    .w(px(w))
                                    .h(px(h))
                                    .rounded(px(4.0))
                                    .into_any_element()
                            } else {
                                // 无栅格头尺寸（例如本地 SVG）时按样式提示与高度上限安全约束
                                let zoom = spec
                                    .style_hints
                                    .zoom
                                    .filter(|z| z.is_finite() && *z > 0.0)
                                    .map(|z| z.clamp(0.05, 4.0))
                                    .unwrap_or(1.0);
                                let resolve_dim = |d: DimHint| match d {
                                    DimHint::Px(v) => v,
                                    DimHint::Percent(p) => safe_max_w * p / 100.0,
                                };
                                let eff_max_w = spec
                                    .style_hints
                                    .max_width
                                    .map(|d| resolve_dim(d).min(safe_max_w))
                                    .unwrap_or(safe_max_w)
                                    .max(1.0);
                                let mut img_el = fast_local_img(path).rounded(px(4.0));
                                match (spec.style_hints.width, spec.style_hints.height) {
                                    (Some(wd), Some(hd)) => {
                                        let mut w = resolve_dim(wd) * zoom;
                                        let mut h = resolve_dim(hd) * zoom;
                                        if w > eff_max_w {
                                            let s = eff_max_w / w;
                                            w = eff_max_w;
                                            h *= s;
                                        }
                                        if h > MAX_INLINE_STRIP_IMG_HEIGHT {
                                            let s = MAX_INLINE_STRIP_IMG_HEIGHT / h;
                                            h = MAX_INLINE_STRIP_IMG_HEIGHT;
                                            w *= s;
                                        }
                                        img_el = img_el.w(px(w.max(1.0))).h(px(h.max(1.0)));
                                    }
                                    (Some(wd), None) => {
                                        let w = (resolve_dim(wd) * zoom).clamp(1.0, eff_max_w);
                                        img_el =
                                            img_el.w(px(w)).max_h(px(MAX_INLINE_STRIP_IMG_HEIGHT));
                                    }
                                    (None, Some(hd)) => {
                                        let h = (resolve_dim(hd) * zoom)
                                            .clamp(1.0, MAX_INLINE_STRIP_IMG_HEIGHT);
                                        img_el = img_el.h(px(h)).max_w(px(eff_max_w));
                                    }
                                    (None, None) => {
                                        img_el = img_el
                                            .max_w(px(eff_max_w))
                                            .max_h(px(MAX_INLINE_STRIP_IMG_HEIGHT));
                                    }
                                }
                                img_el.into_any_element()
                            }
                        }
                        LocalImageState::Loading => make_chip("加载中…".to_string()),
                        LocalImageState::Missing => {
                            let label = if spec.alt.is_empty() {
                                "图片缺失".to_string()
                            } else {
                                format!("图片缺失：{}", spec.alt)
                            };
                            make_chip(label)
                        }
                    }
                }
                source_kind @ (ImageSourceKind::RemoteHttp(_) | ImageSourceKind::DataUri(_)) => {
                    let remote_http_url = match &source_kind {
                        ImageSourceKind::RemoteHttp(u) => Some(u.as_str()),
                        _ => None,
                    };
                    match resolve_cached_remote_or_data_image(&spec.url, &mut pending.remote_images)
                    {
                        RemoteOrDataImageState::Ready(render_img, sz) => {
                            let (w, h) = compute_inline_strip_img_size(
                                (sz.width, sz.height),
                                &spec.style_hints,
                                safe_max_w,
                            );
                            gpui::img(render_img)
                                .w(px(w))
                                .h(px(h))
                                .rounded(px(4.0))
                                .into_any_element()
                        }
                        RemoteOrDataImageState::Loading => {
                            if let Some(badge) = remote_http_url
                                .and_then(|u| parse_shields_badge_fallback(u, &spec.alt))
                            {
                                render_shields_badge_pill(&badge, &self.theme, base_sz)
                            } else {
                                make_chip("加载中…".to_string())
                            }
                        }
                        RemoteOrDataImageState::Failed(reason) => {
                            if let Some(badge) = remote_http_url
                                .and_then(|u| parse_shields_badge_fallback(u, &spec.alt))
                            {
                                render_shields_badge_pill(&badge, &self.theme, base_sz)
                            } else {
                                let retry_url = spec.url.clone();
                                let retry_id = ElementId::Name(
                                    format!("inline-img-retry-{block_ix}-{img_ix}").into(),
                                );
                                let label = if spec.alt.is_empty() {
                                    format!("加载失败：{reason}")
                                } else {
                                    format!("{} 加载失败：{reason}", spec.alt)
                                };
                                div()
                                    .max_w_full()
                                    .min_w_0()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(self.theme.colors.code_bg.gpui())
                                    .border_1()
                                    .border_color(self.theme.colors.border_subtle.gpui())
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1p5()
                                    .text_xs()
                                    .text_color(self.theme.colors.text_muted.gpui())
                                    .child(div().min_w_0().max_w_full().child(label))
                                    .child(
                                        div()
                                            .id(retry_id)
                                            .flex_shrink_0()
                                            .px_1p5()
                                            .py(px(1.0))
                                            .rounded(px(3.0))
                                            .border_1()
                                            .border_color(self.theme.colors.border.gpui())
                                            .bg(self.theme.colors.editor_bg.gpui())
                                            .text_color(self.theme.colors.text_secondary.gpui())
                                            .cursor_pointer()
                                            .hover(|s| s.bg(self.theme.colors.accent_soft.gpui()))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |_this, _, _, cx| {
                                                cx.stop_propagation();
                                                retry_remote_image(&retry_url);
                                                cx.notify();
                                            }))
                                            .child("重试"),
                                    )
                                    .into_any_element()
                            }
                        }
                    }
                }
            };

            strip = strip.child(
                div()
                    .id(item_id)
                    .max_w_full()
                    .min_w_0()
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus_image_source_at(jump_offset, window, cx);
                    }))
                    .child(inner),
            );
        }

        strip.into_any_element()
    }

    /// 点击行内图片预览带或独立图片块后，统一提交活跃 IME 组合态、清理表格/Mermaid/源码块等
    /// 临时交互态，并将焦点与光标安全落回目标图片源码位置。
    fn focus_image_source_at(
        &mut self,
        jump_offset: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        self.commit_active_composition(true, cx);
        // 退出表格/Mermaid/源码块等临时活跃态，避免残留状态拦截主编辑器按键或滚轮。
        self.active_table_cell = None;
        self.table_drag = None;
        self.mermaid_active = None;
        self.mermaid_pan = None;
        self.active_source_block = None;
        self.active_table_source = None;
        window.focus(&self.focus_handle);
        let safe_offset = clamp_offset_out_of_hidden_prefix(&self.doc, jump_offset);
        self.finish_cursor_move(safe_offset, false, true, cx);
    }

    fn render_block(
        &self,
        block_ix: usize,
        block: &MarkdownBlock,
        active_block_ix: Option<usize>,
        pending: &mut RenderPendingJobs,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let is_active = active_block_ix == Some(block_ix);
        let source_mode = self.doc.view_mode == ViewMode::Source;
        let base_sz = self.base_font_size();
        let body_font = self.body_font();
        let mono_font = self.mono_font();
        let text_primary = self.theme.colors.text_primary.gpui();
        let is_empty_doc = self.doc.buffer.is_empty();

        let dim_opacity = if self.config.focus_mode && !source_mode && !is_active {
            0.28
        } else {
            1.0
        };

        // In Source Mode: every line in the block renders cleanly in monospace with visible syntax markers
        if source_mode {
            let mut container = div().flex().flex_col().w_full();
            for line_idx in block.line_range.clone() {
                let placeholder = if is_empty_doc && line_idx == 0 {
                    Some(SharedString::from("Start writing Markdown..."))
                } else {
                    None
                };
                container = container.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .when(self.doc.cursor_line() == line_idx, |d| {
                            d.bg(self.theme.colors.active_line_bg.gpui())
                        })
                        .child(self.make_live_line(
                            line_idx,
                            0,
                            false,
                            0,
                            mono_font.clone(),
                            base_sz * 0.92,
                            text_primary,
                            None,
                            placeholder,
                            cx,
                        )),
                );
            }
            return container.into_any_element();
        }

        let el = match &block.kind {
            BlockKind::BlankLine => {
                let line_idx = block.line_range.start;
                // 空行统一采用恒定 1.0x 行高（不再区分光标是否在当前行），
                // 与高度估算严格一致，彻底消除光标经过空行时的垂直跳变。
                let row_h = blank_line_height_px(base_sz, self.config.line_height);
                let mut line = self.make_live_line(
                    line_idx,
                    0,
                    false,
                    0,
                    body_font,
                    base_sz,
                    text_primary,
                    None,
                    None,
                    cx,
                );
                line.line_height = px(row_h);
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(line)
                    .into_any_element()
            }

            BlockKind::Frontmatter { .. } => {
                if self.active_source_block == Some(block_ix) {
                    let mut box_el = div()
                        .w_full()
                        .min_w_0()
                        .my_2()
                        .p_3()
                        .rounded_md()
                        .bg(self.theme.colors.code_bg.gpui())
                        .border_1()
                        .border_color(self.theme.colors.border.gpui())
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .text_xs()
                                .text_color(self.theme.colors.text_muted.gpui())
                                .child("YAML Frontmatter")
                                .child(
                                    div()
                                        .id(("fm-done", block_ix))
                                        .px_2()
                                        .py(px(1.0))
                                        .rounded(px(3.0))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(self.theme.colors.border_subtle.gpui()))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.active_source_block = None;
                                            cx.notify();
                                        }))
                                        .child("收起"),
                                ),
                        );
                    for line_idx in block.line_range.clone() {
                        box_el = box_el.child(self.make_raw_line(
                            line_idx,
                            mono_font.clone(),
                            base_sz * 0.85,
                            self.theme.colors.text_secondary.gpui(),
                            None,
                            None,
                            cx,
                        ));
                    }
                    box_el.into_any_element()
                } else {
                    let first_byte = block.range.start;
                    div()
                        .id(("frontmatter", block_ix))
                        .w_full()
                        .min_w_0()
                        .my_2()
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .bg(self.theme.colors.code_bg.gpui())
                        .border_1()
                        .border_color(self.theme.colors.border_subtle.gpui())
                        .text_xs()
                        .text_color(self.theme.colors.text_muted.gpui())
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus_handle);
                            this.active_source_block = Some(block_ix);
                            this.doc.set_cursor(first_byte, false);
                            cx.notify();
                        }))
                        .child("YAML Frontmatter (点击编辑)")
                        .into_any_element()
                }
            }

            BlockKind::Heading {
                level,
                marker_range,
                ..
            } => {
                let line_idx = block.line_range.start;
                let scale = match level {
                    1 => 2.00,
                    2 => 1.50,
                    3 => 1.25,
                    4 => 1.08,
                    5 => 1.00,
                    _ => 0.94,
                };
                let mut heading_font = body_font;
                heading_font.weight = FontWeight::BOLD;
                let prefix_len = marker_range.len();
                let show_border = *level <= 2;
                let top_pad_px = if *level == 1 {
                    18.0
                } else if *level == 2 {
                    14.0
                } else {
                    10.0
                };
                let is_live_preview = self.doc.view_mode == ViewMode::LivePreview;
                let is_cursor_line = self.doc.cursor_line() == line_idx;
                let is_picker_open = self.heading_picker_line == Some(line_idx);
                let always_visible = is_cursor_line || is_picker_open;
                let badge_interactive = !self.doc.is_loading_full;
                let row_group = SharedString::from(format!("heading-row-{line_idx}"));
                // 左侧外挂 H1–H6 徽标垂直居中对齐标题首行，不占正文宽度、不触发水平位移。
                let badge_top = top_pad_px
                    + ((base_sz * scale * self.config.line_height) - 18.0).max(0.0) * 0.5;
                let badge_text_color = if is_picker_open {
                    self.theme.colors.accent.gpui()
                } else {
                    self.theme.colors.syntax_marker.gpui()
                };
                let badge_bg_color = if is_picker_open {
                    self.theme.colors.accent_soft.gpui()
                } else {
                    self.theme.colors.code_inline_bg.gpui().opacity(0.65)
                };
                let badge_hover_bg = self.theme.colors.accent_soft.gpui();
                let badge_hover_fg = self.theme.colors.accent.gpui();
                let badge_border = if is_picker_open {
                    self.theme.colors.accent.gpui()
                } else {
                    self.theme.colors.border_subtle.gpui().opacity(0.0)
                };

                div()
                    .relative()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .pt(px(top_pad_px))
                    .pb(px(if show_border { 4.0 } else { 2.0 }))
                    .mb(px(6.0))
                    .when(show_border, |d| {
                        d.border_b_1()
                            .border_color(self.theme.colors.border_subtle.gpui())
                    })
                    .when(is_live_preview, |d| {
                        d.child(
                            div()
                                .id(("heading-badge", line_idx))
                                .absolute()
                                .left(px(-30.0))
                                .top(px(badge_top))
                                .w(px(24.0))
                                .h(px(18.0))
                                .rounded(px(4.0))
                                .bg(badge_bg_color)
                                .border_1()
                                .border_color(badge_border)
                                .flex()
                                .items_center()
                                .justify_center()
                                .font(mono_font)
                                .text_size(px(10.5))
                                .text_color(badge_text_color)
                                .when(!always_visible, |b| {
                                    b.opacity(0.0)
                                        .group_hover(row_group.clone(), |s| s.opacity(1.0))
                                })
                                .when(badge_interactive, |b| {
                                    b.cursor_pointer()
                                        .hover(move |s| {
                                            s.opacity(1.0)
                                                .bg(badge_hover_bg)
                                                .text_color(badge_hover_fg)
                                                .border_color(badge_hover_fg.opacity(0.45))
                                        })
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(
                                            move |this, ev: &gpui::ClickEvent, _window, cx| {
                                                let anchor = point(
                                                    ev.position().x,
                                                    ev.position().y + px(8.0),
                                                );
                                                this.open_heading_level_picker(
                                                    line_idx, anchor, cx,
                                                );
                                            },
                                        ))
                                })
                                .child(format!("H{level}")),
                        )
                    })
                    .child(self.make_live_line_opts(
                        line_idx,
                        prefix_len,
                        true,
                        prefix_len,
                        heading_font,
                        base_sz * scale,
                        if *level == 6 {
                            self.theme.colors.quote_text.gpui()
                        } else {
                            text_primary
                        },
                        None,
                        None,
                        false,
                        true,
                        false,
                        cx,
                    ))
                    .into_any_element()
            }

            BlockKind::Paragraph { .. } => {
                let line_idx = block.line_range.start;
                let placeholder = if is_empty_doc && line_idx == 0 {
                    Some(SharedString::from("开始书写 Markdown..."))
                } else {
                    None
                };
                let inline_imgs = self.extract_line_inline_images(line_idx, 0);
                let strip_el = (!inline_imgs.is_empty()).then(|| {
                    let content_w = self.effective_content_width(
                        self.config.content_max_width.clamp(560.0, 1400.0),
                    );
                    self.render_inline_image_strip(
                        block_ix,
                        &inline_imgs,
                        (content_w - 4.0).max(80.0),
                        pending,
                        cx,
                    )
                });
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .py(px(2.0))
                    .mb(px(2.0))
                    .child(self.make_live_line(
                        line_idx,
                        0,
                        false,
                        0,
                        body_font,
                        base_sz,
                        text_primary,
                        None,
                        placeholder,
                        cx,
                    ))
                    .when_some(strip_el, |d, strip| d.child(strip))
                    .into_any_element()
            }

            BlockKind::Blockquote { marker_range, .. } => {
                let line_idx = block.line_range.start;
                let prefix_len = marker_range.len();
                let inline_imgs = self.extract_line_inline_images(line_idx, prefix_len);
                let strip_el = (!inline_imgs.is_empty()).then(|| {
                    let content_w = self.effective_content_width(
                        self.config.content_max_width.clamp(560.0, 1400.0),
                    );
                    self.render_inline_image_strip(
                        block_ix,
                        &inline_imgs,
                        (content_w - 28.0).max(80.0),
                        pending,
                        cx,
                    )
                });
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .my(px(4.0))
                    .pl_4()
                    .pr_2()
                    .py(px(2.0))
                    .border_l_4()
                    .border_color(self.theme.colors.quote_border.gpui())
                    .child(self.make_live_line(
                        line_idx,
                        prefix_len,
                        true,
                        prefix_len,
                        body_font,
                        base_sz,
                        self.theme.colors.quote_text.gpui(),
                        None,
                        None,
                        cx,
                    ))
                    .when_some(strip_el, |d, strip| d.child(strip))
                    .into_any_element()
            }

            BlockKind::ListItem {
                ordered,
                number,
                indent,
                task,
                marker_range,
                content_range,
                ..
            } => {
                let line_idx = block.line_range.start;
                let line_start = self.doc.buffer.line_byte_range(line_idx).start;
                let prefix_len = content_range.start.saturating_sub(line_start);
                let indent_px = (*indent as f32) * 22.0;
                let checked = *task == Some(true);
                let text_col = if checked {
                    self.theme.colors.text_muted.gpui()
                } else {
                    text_primary
                };

                let marker_widget: gpui::AnyElement = if let Some(is_checked) = task {
                    let accent = self.theme.colors.accent.gpui();
                    let border = self.theme.colors.border.gpui();
                    div()
                        .id(("task-cb", block_ix))
                        .w(px(14.0))
                        .h(px(14.0))
                        .mt(px(5.0))
                        .mr(px(8.0))
                        .rounded(px(3.0))
                        .border_1()
                        .border_color(if *is_checked { accent } else { border })
                        .when(*is_checked, |d| d.bg(accent))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.doc.toggle_task_block(block_ix) {
                                this.emit_changed(cx);
                            }
                        }))
                        .when(*is_checked, |d| {
                            d.child(ui_icon(UiIcon::Check, 10.5, gpui::white()))
                        })
                        .into_any_element()
                } else if *ordered {
                    div()
                        .min_w(px(22.0))
                        .pr_1()
                        .pt(px(1.0))
                        .text_size(px(base_sz))
                        .text_color(self.theme.colors.text_secondary.gpui())
                        .child(format!("{}.", number.unwrap_or(1)))
                        .into_any_element()
                } else {
                    let _ = marker_range;
                    div()
                        .w(px(18.0))
                        .pt(px(1.0))
                        .text_size(px(base_sz))
                        .text_color(self.theme.colors.text_secondary.gpui())
                        .child(if *indent % 2 == 0 { "•" } else { "◦" })
                        .into_any_element()
                };

                let inline_imgs = self.extract_line_inline_images(line_idx, prefix_len);
                let strip_el = (!inline_imgs.is_empty()).then(|| {
                    let content_w = self.effective_content_width(
                        self.config.content_max_width.clamp(560.0, 1400.0),
                    );
                    self.render_inline_image_strip(
                        block_ix,
                        &inline_imgs,
                        (content_w - indent_px - 28.0).max(80.0),
                        pending,
                        cx,
                    )
                });

                div()
                    .w_full()
                    .min_w_0()
                    .pl(px(indent_px + 4.0))
                    .py(px(2.0))
                    .flex()
                    .flex_row()
                    .items_start()
                    .child(marker_widget)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(self.make_live_line(
                                line_idx, prefix_len, true, prefix_len, body_font, base_sz,
                                text_col, None, None, cx,
                            ))
                            .when_some(strip_el, |d, strip| d.child(strip)),
                    )
                    .into_any_element()
            }

            BlockKind::CodeBlock {
                lang,
                code_range,
                closed,
                ..
            } => {
                let start_line = block.line_range.start;
                let end_line = block.line_range.end;
                let inner_start = start_line + 1;
                let inner_end = if *closed && end_line > inner_start {
                    end_line - 1
                } else {
                    end_line
                };

                let doc_cursor_line = self.doc.cursor_line();
                let show_fences = self.active_source_block == Some(block_ix)
                    || doc_cursor_line == start_line
                    || (*closed && end_line > inner_start && doc_cursor_line == end_line - 1);

                // ```mermaid 围栏：非源码状态下只从缓存读取图表，未命中时派发到后台计算池。
                let is_mermaid = lang
                    .as_deref()
                    .is_some_and(|l| l.trim().eq_ignore_ascii_case("mermaid"));
                // 图表可用的内容宽度，缩放时位图密度按它来算。
                let mermaid_max_w = (self
                    .effective_content_width(self.config.content_max_width.clamp(560.0, 1400.0))
                    - 48.0)
                    .max(160.0);
                let mut mermaid_pending = false;
                let mermaid = if is_mermaid && !show_fences {
                    let source = self.doc.buffer.slice_string(code_range.clone());
                    // 位图密度跟着「已提交」的缩放走：滚轮期间只拉伸不重栅格化，停下后才追一次。
                    let committed = self
                        .mermaid_views
                        .get(&block_ix)
                        .map(|v| v.committed_zoom.clamp(0.3, 4.0))
                        .unwrap_or(1.0);
                    match lookup_cached_mermaid(
                        &source,
                        self.theme.is_dark,
                        mermaid_max_w,
                        crate::mermaid::RASTER_SCALE * committed,
                    ) {
                        MermaidCacheState::Hit(diagram) => Some(diagram),
                        MermaidCacheState::Pending(job) => {
                            pending.mermaid.push(job);
                            mermaid_pending = true;
                            None
                        }
                        MermaidCacheState::Failed => None,
                    }
                } else {
                    None
                };

                // 图表已命中或正在后台渲染图表时，不必再浪费算力高亮其底层 mermaid 源码；
                // 超过 MAX_HIGHLIGHT_BLOCK_LINES 的超巨型日志代码块同样跳过高亮保护计算池。
                let inner_line_count = inner_end.saturating_sub(inner_start);
                let highlights = if mermaid.is_none()
                    && !mermaid_pending
                    && inner_line_count <= MAX_HIGHLIGHT_BLOCK_LINES
                {
                    let code_lines: Vec<String> = (inner_start..inner_end)
                        .map(|li| self.doc.buffer.line_text(li))
                        .collect();
                    let code_refs: Vec<&str> = code_lines.iter().map(|s| s.as_str()).collect();
                    match SyntaxEngine::global().lookup_or_highlight_fast(
                        lang.as_deref(),
                        &code_refs,
                        &self.theme.colors.syntax_theme,
                    ) {
                        Ok(hl) => Some(hl),
                        Err(job) => {
                            pending.highlights.push(job);
                            None
                        }
                    }
                } else {
                    None
                };

                let copy_range = code_range.clone();
                let current_lang = lang
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("")
                    .to_string();
                let lang_display = if current_lang.is_empty() {
                    "纯文本".to_string()
                } else {
                    current_lang
                };
                let lang_hover_bg = self.theme.colors.border_subtle.gpui();
                let chevron_color = self.theme.colors.syntax_marker.gpui();
                let lang_control = if self.doc.is_loading_full {
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .truncate()
                        .px(px(6.0))
                        .py(px(2.0))
                        .text_color(self.theme.colors.syntax_marker.gpui())
                        .child(lang_display)
                        .into_any_element()
                } else {
                    div()
                        .id(("code-lang-btn", block_ix))
                        .min_w_0()
                        .overflow_hidden()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(lang_hover_bg))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(
                            cx.listener(move |this, ev: &gpui::ClickEvent, _window, cx| {
                                cx.stop_propagation();
                                this.open_code_lang_picker(block_ix, ev.position(), cx);
                            }),
                        )
                        .child(div().min_w_0().truncate().child(lang_display))
                        .child(div().flex_shrink_0().text_color(chevron_color).child(" ▾"))
                        .into_any_element()
                };

                let mut card = div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .my_3()
                    .rounded(px(6.0))
                    .bg(self.theme.colors.code_bg.gpui())
                    .border_1()
                    .border_color(self.theme.colors.border_subtle.gpui())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .px_3p5()
                            .py_1p5()
                            .border_b_1()
                            .border_color(self.theme.colors.border_subtle.gpui())
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .text_xs()
                            .text_color(self.theme.colors.text_muted.gpui())
                            .child(lang_control)
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    // 图表渲染控制放在默认按钮左侧，用竖线隔开。
                                    .when(mermaid.is_some(), |d| {
                                        let diagram = mermaid.clone();
                                        let range_pop = code_range.clone();
                                        let range_reset = code_range.clone();
                                        let range_zoom_out = code_range.clone();
                                        let range_zoom_in = code_range.clone();
                                        let max_width = mermaid_max_w;
                                        let committed = self
                                            .mermaid_views
                                            .get(&block_ix)
                                            .map(|v| v.committed_zoom.clamp(0.3, 4.0))
                                            .unwrap_or(1.0);
                                        d.child(self.card_tool_button(
                                            ("mermaid-pop-out", block_ix),
                                            UiIcon::PopOut,
                                            cx,
                                            move |this, _, cx| {
                                                let Some(diagram) = diagram.as_ref() else {
                                                    return;
                                                };
                                                let source =
                                                    this.doc.buffer.slice_string(range_pop.clone());
                                                let colors = crate::mermaid_window::PreviewColors {
                                                    bg: this.theme.colors.editor_bg.gpui(),
                                                };
                                                if crate::mermaid_window::open(
                                                    source,
                                                    diagram.clone(),
                                                    this.theme.is_dark,
                                                    max_width,
                                                    committed,
                                                    colors,
                                                    cx,
                                                )
                                                .is_err()
                                                {
                                                    cx.emit(EditorEvent::Notify(
                                                        "无法打开预览窗口".into(),
                                                    ));
                                                }
                                            },
                                        ))
                                        .child(self.card_tool_button(
                                            ("mermaid-reset", block_ix),
                                            UiIcon::Reset,
                                            cx,
                                            move |this, _, cx| {
                                                let source = this
                                                    .doc
                                                    .buffer
                                                    .slice_string(range_reset.clone());
                                                this.queue_mermaid_zoom(
                                                    block_ix, 1.0, cx, source, max_width,
                                                );
                                                let view =
                                                    this.mermaid_views.entry(block_ix).or_default();
                                                view.pan_x = 0.0;
                                                view.pan_y = 0.0;
                                                cx.notify();
                                            },
                                        ))
                                        .child(self.card_tool_button(
                                            ("mermaid-zoom-out", block_ix),
                                            UiIcon::ZoomOut,
                                            cx,
                                            move |this, _, cx| {
                                                let current = this
                                                    .mermaid_views
                                                    .get(&block_ix)
                                                    .map(|v| v.zoom)
                                                    .unwrap_or(1.0);
                                                let source = this
                                                    .doc
                                                    .buffer
                                                    .slice_string(range_zoom_out.clone());
                                                this.queue_mermaid_zoom(
                                                    block_ix,
                                                    current / 1.25,
                                                    cx,
                                                    source,
                                                    max_width,
                                                );
                                            },
                                        ))
                                        .child(self.card_tool_button(
                                            ("mermaid-zoom-in", block_ix),
                                            UiIcon::ZoomIn,
                                            cx,
                                            move |this, _, cx| {
                                                let current = this
                                                    .mermaid_views
                                                    .get(&block_ix)
                                                    .map(|v| v.zoom)
                                                    .unwrap_or(1.0);
                                                let source = this
                                                    .doc
                                                    .buffer
                                                    .slice_string(range_zoom_in.clone());
                                                this.queue_mermaid_zoom(
                                                    block_ix,
                                                    current * 1.25,
                                                    cx,
                                                    source,
                                                    max_width,
                                                );
                                            },
                                        ))
                                        .child(
                                            div().w(px(1.0)).h(px(12.0)).mx(px(2.0)).bg(self
                                                .theme
                                                .colors
                                                .border_subtle
                                                .gpui()),
                                        )
                                    })
                                    .child(self.card_tool_button_tinted(
                                        ("toggle-code-fence", block_ix),
                                        UiIcon::SourceCode,
                                        show_fences,
                                        cx,
                                        move |this, _, cx| {
                                            this.active_source_block =
                                                if show_fences { None } else { Some(block_ix) };
                                            cx.notify();
                                        },
                                    ))
                                    .child(self.card_tool_button(
                                        ("copy-code", block_ix),
                                        UiIcon::Copy,
                                        cx,
                                        move |this, _, cx| {
                                            let code_to_copy =
                                                this.doc.buffer.slice_string(copy_range.clone());
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                code_to_copy,
                                            ));
                                            cx.emit(EditorEvent::Notify("已复制代码".into()));
                                        },
                                    )),
                            ),
                    );

                let mut body = div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap(px(1.0));

                if let Some(diagram) = &mermaid {
                    // 图表默认按版面宽度显示；缩放/平移状态按块保存，滚动、重绘后不丢。
                    let view = self
                        .mermaid_views
                        .get(&block_ix)
                        .copied()
                        .unwrap_or_default();
                    let zoom = view.zoom.clamp(0.3, 4.0);
                    let img_w = (diagram.width * zoom).max(24.0);
                    let img_h = (diagram.height * zoom).max(24.0);
                    // 视口高度固定为图表自然高度：缩放时卡片边框不跟着动。
                    let viewport_h = diagram.height.max(80.0);
                    // 点中图表后滚轮才接管，点其他区域立即交还页面。
                    let active = self.mermaid_active == Some(block_ix);
                    let panning = self.mermaid_pan.is_some_and(|p| p.block_ix == block_ix);
                    let accent = self.theme.colors.accent.gpui();
                    let src_start = block.range.start;
                    let zone = div()
                        .id(("mermaid-zone", block_ix))
                        .relative()
                        .w_full()
                        .min_w_0()
                        .h(px(viewport_h))
                        .rounded(px(4.0))
                        .overflow_hidden()
                        .cursor(if panning {
                            CursorStyle::ClosedHand
                        } else {
                            CursorStyle::OpenHand
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.clear_block_hover_state();
                                // Cmd/Ctrl + 点击：回到围栏源码编辑。
                                if link_modifier_held(&event.modifiers) {
                                    window.focus(&this.focus_handle);
                                    this.doc.set_cursor(src_start, false);
                                    this.active_source_block = Some(block_ix);
                                    this.mermaid_active = None;
                                    cx.notify();
                                    return;
                                }
                                // 点中图表：滚轮从这里开始作用在图表上。
                                this.mermaid_active = Some(block_ix);
                                let view = this
                                    .mermaid_views
                                    .get(&block_ix)
                                    .copied()
                                    .unwrap_or_default();
                                this.mermaid_pan = Some(MermaidPan {
                                    block_ix,
                                    origin: event.position,
                                    start: (view.pan_x, view.pan_y),
                                });
                                cx.notify();
                            }),
                        )
                        .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                            let Some(pan) = this.mermaid_pan else {
                                return;
                            };
                            if pan.block_ix != block_ix {
                                return;
                            }
                            let dx = f32::from(event.position.x - pan.origin.x);
                            let dy = f32::from(event.position.y - pan.origin.y);
                            let view = this.mermaid_views.entry(block_ix).or_default();
                            view.pan_x = pan.start.0 + dx;
                            view.pan_y = pan.start.1 + dy;
                            cx.notify();
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                if this.mermaid_pan.is_some_and(|p| p.block_ix == block_ix) {
                                    this.mermaid_pan = None;
                                    cx.notify();
                                }
                            }),
                        )
                        // 只有点中图表后滚轮才缩放它，否则继续滚动文档。
                        .when(active, |d| {
                            let zoom_range = code_range.clone();
                            d.on_scroll_wheel(cx.listener(
                                move |this, event: &ScrollWheelEvent, _, cx| {
                                    cx.stop_propagation();
                                    let delta = match event.delta {
                                        ScrollDelta::Pixels(p) => f32::from(p.y),
                                        ScrollDelta::Lines(p) => p.y * 24.0,
                                    };
                                    if delta.abs() < 0.01 {
                                        return;
                                    }
                                    // 向上滚放大、向下滚缩小；重栅格化交给防抖，滚的时候只拉伸。
                                    let current = this
                                        .mermaid_views
                                        .get(&block_ix)
                                        .map(|v| v.zoom)
                                        .unwrap_or(1.0);
                                    let source = this.doc.buffer.slice_string(zoom_range.clone());
                                    this.queue_mermaid_zoom(
                                        block_ix,
                                        current * (1.0 + delta * 0.0015),
                                        cx,
                                        source,
                                        mermaid_max_w,
                                    );
                                },
                            ))
                        })
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .w_full()
                                .h(px(viewport_h))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    div()
                                        .relative()
                                        .left(px(view.pan_x))
                                        .top(px(view.pan_y))
                                        .child(
                                            gpui::img(diagram.image.clone())
                                                .w(px(img_w))
                                                .h(px(img_h)),
                                        ),
                                ),
                        )
                        .when(active, |d| {
                            // 激活态只画一圈描边：绝对定位不参与布局，不会挤动图表。
                            d.child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top_0()
                                    .right_0()
                                    .bottom_0()
                                    .rounded(px(4.0))
                                    .border_1()
                                    .border_color(accent),
                            )
                        });
                    body = body.child(zone);
                }

                let show_line_numbers = self.config.show_line_numbers_in_code;
                let code_sz = base_sz * 0.90;
                // 左侧行号字号为 code_sz * 0.9，将相对行高放大为 line_height / 0.9，使像素行高与右侧代码首行精确对齐。
                let code_lh = self.config.line_height / 0.9;
                let gutter_w = compute_code_gutter_width(inner_line_count.max(1), base_sz * 0.60);
                let gutter_color = self.theme.colors.syntax_marker.gpui();
                let wrap_code_line = |line_num: Option<usize>, live_line: LiveLineElement| {
                    if !show_line_numbers {
                        return live_line.into_any_element();
                    }
                    let gutter = if let Some(num) = line_num {
                        div()
                            .w(px(gutter_w))
                            .flex_shrink_0()
                            .pr(px(12.0))
                            .text_right()
                            .whitespace_nowrap()
                            .font(mono_font.clone())
                            .text_size(px(code_sz * 0.9))
                            .line_height(relative(code_lh))
                            .text_color(gutter_color)
                            .child(format!("{num}"))
                    } else {
                        // 开/闭围栏行与空代码块占位：左侧保留同宽空白占位，不计入代码行号。
                        div().w(px(gutter_w)).flex_shrink_0()
                    };
                    div()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_start()
                        .child(gutter)
                        .child(div().flex_1().min_w_0().child(live_line))
                        .into_any_element()
                };

                if mermaid.is_some() {
                    // 图表已渲染：不再铺逐行源码（语言/围栏与复制按钮保留在卡片头）
                } else if mermaid_pending {
                    body = body.child(
                        div()
                            .w_full()
                            .py_5()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(self.theme.colors.text_muted.gpui())
                            .child("正在渲染 Mermaid 图表..."),
                    );
                } else if show_fences {
                    body = body.child(wrap_code_line(
                        None,
                        self.make_raw_line(
                            start_line,
                            mono_font.clone(),
                            base_sz * 0.86,
                            self.theme.colors.syntax_marker.gpui(),
                            None,
                            None,
                            cx,
                        ),
                    ));
                }

                if mermaid.is_none() && !mermaid_pending {
                    if inner_start >= inner_end && !show_fences {
                        let placeholder = Some(SharedString::from(" "));
                        body = body.child(wrap_code_line(
                            None,
                            self.make_raw_line(
                                start_line,
                                mono_font.clone(),
                                code_sz,
                                text_primary,
                                None,
                                placeholder,
                                cx,
                            ),
                        ));
                    } else if inner_line_count > CODE_BLOCK_VIRTUAL_THRESHOLD {
                        // 超巨型围栏代码块块内虚拟化：按视口裁剪仅构建可见行元素，上下以精确高度占位。
                        let code_row_h = (code_sz * self.config.line_height + 1.0).max(16.0);
                        let scrolled = (-f32::from(self.scroll_handle.offset().y)).max(0.0);
                        let vp_h = f32::from(self.scroll_handle.bounds().size.height);
                        let block_top = self.vlayout.borrow().top_of(block_ix);
                        let pin_rel = (doc_cursor_line >= inner_start
                            && doc_cursor_line < inner_end)
                            .then(|| doc_cursor_line - inner_start);
                        let (vis_start, vis_end) = compute_inner_row_window(
                            inner_line_count,
                            block_top,
                            44.0,
                            code_row_h,
                            scrolled,
                            vp_h,
                            24,
                            pin_rel,
                        );
                        if vis_start > 0 {
                            body = body.child(
                                div()
                                    .w_full()
                                    .h(px(vis_start as f32 * code_row_h))
                                    .flex_shrink_0(),
                            );
                        }
                        for offset in vis_start..vis_end {
                            let li = inner_start + offset;
                            let hl = highlights.as_ref().and_then(|h| h.get(offset)).cloned();
                            body = body.child(wrap_code_line(
                                Some(offset + 1),
                                self.make_raw_line(
                                    li,
                                    mono_font.clone(),
                                    code_sz,
                                    text_primary,
                                    hl,
                                    None,
                                    cx,
                                ),
                            ));
                        }
                        let tail_lines = inner_line_count.saturating_sub(vis_end);
                        if tail_lines > 0 {
                            body = body.child(
                                div()
                                    .w_full()
                                    .h(px(tail_lines as f32 * code_row_h))
                                    .flex_shrink_0(),
                            );
                        }
                    } else {
                        for (offset, li) in (inner_start..inner_end).enumerate() {
                            let hl = highlights.as_ref().and_then(|h| h.get(offset)).cloned();
                            body = body.child(wrap_code_line(
                                Some(offset + 1),
                                self.make_raw_line(
                                    li,
                                    mono_font.clone(),
                                    code_sz,
                                    text_primary,
                                    hl,
                                    None,
                                    cx,
                                ),
                            ));
                        }
                    }
                }

                if show_fences && *closed && end_line > inner_start {
                    body = body.child(wrap_code_line(
                        None,
                        self.make_raw_line(
                            end_line - 1,
                            mono_font.clone(),
                            base_sz * 0.86,
                            self.theme.colors.syntax_marker.gpui(),
                            None,
                            None,
                            cx,
                        ),
                    ));
                }

                card = card.child(body);
                card.into_any_element()
            }

            BlockKind::MathBlock { content_range, .. } => {
                let expr = self.doc.buffer.slice_string(content_range.clone());
                let trimmed_expr = expr.trim().to_string();
                if is_active {
                    let mut box_el = div()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .my_2()
                        .p_3()
                        .rounded(px(6.0))
                        .bg(self.theme.colors.code_bg.gpui())
                        .border_1()
                        .border_color(self.theme.colors.border.gpui())
                        .flex()
                        .flex_col()
                        .gap_1();
                    for li in block.line_range.clone() {
                        box_el = box_el.child(self.make_raw_line(
                            li,
                            mono_font.clone(),
                            base_sz * 0.9,
                            text_primary,
                            None,
                            None,
                            cx,
                        ));
                    }
                    if !trimmed_expr.is_empty() {
                        box_el = box_el.child(
                            div()
                                .id(("math-live-preview", block_ix))
                                .w_full()
                                .min_w_0()
                                .mt_2()
                                .pt_3()
                                .border_t_1()
                                .border_color(self.theme.colors.border_subtle.gpui())
                                .overflow_x_scroll()
                                .flex()
                                .flex_row()
                                .justify_center()
                                .items_center()
                                .child(MathElement {
                                    expr: trimmed_expr,
                                    font_size: base_sz * 1.18,
                                    color: text_primary,
                                    text_font: body_font.clone(),
                                    mono_font: mono_font.clone(),
                                    display_mode: true,
                                }),
                        );
                    }
                    box_el.into_any_element()
                } else {
                    let jump_offset = content_range.start;
                    div()
                        .id(("math-block", block_ix))
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .my_2()
                        .py_3()
                        .px_4()
                        .rounded(px(6.0))
                        .hover(|s| s.bg(self.theme.colors.code_bg.gpui()))
                        .overflow_x_scroll()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus_handle);
                            this.doc.set_cursor(jump_offset, false);
                            cx.notify();
                        }))
                        .child(if trimmed_expr.is_empty() {
                            div()
                                .text_center()
                                .text_size(px(base_sz * 1.0))
                                .text_color(self.theme.colors.text_muted.gpui())
                                .child("$$ ... $$")
                                .into_any_element()
                        } else {
                            MathElement {
                                expr: trimmed_expr,
                                font_size: base_sz * 1.24,
                                color: text_primary,
                                text_font: body_font.clone(),
                                mono_font: mono_font.clone(),
                                display_mode: true,
                            }
                            .into_any_element()
                        })
                        .into_any_element()
                }
            }

            BlockKind::Table { model, .. } => {
                if self.active_source_block == Some(block_ix) {
                    self.render_table_source_card(
                        block.line_range.start,
                        block.line_range.end,
                        base_sz,
                        cx,
                    )
                } else {
                    let show_toolbar = is_active
                        || self
                            .active_table_cell
                            .is_some_and(|c| c.block_ix == block_ix);
                    let active_col = self
                        .active_table_cell
                        .filter(|c| c.block_ix == block_ix)
                        .map(|c| c.col_ix)
                        .unwrap_or(0);
                    let active_row = self
                        .active_table_cell
                        .filter(|c| c.block_ix == block_ix && !c.is_header)
                        .map(|c| c.row_ix);

                    let table_start = block.range.start;
                    let table_lines = block.line_range.clone();
                    let total_lines = self.doc.buffer.len_lines();

                    div()
                        .w_full()
                        .min_w_0()
                        .my_3()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .when(show_toolbar, |d| {
                            d.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(5.0))
                                    .bg(self.theme.colors.code_bg.gpui())
                                    .border_1()
                                    .border_color(self.theme.colors.border_subtle.gpui())
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap_1()
                                    .text_xs()
                                    .text_color(self.theme.colors.text_muted.gpui())
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_1()
                                            .child(self.table_btn(
                                                "tbl-add-row",
                                                block_ix,
                                                "+ 行",
                                                cx,
                                                move |this, bx| {
                                                    this.edit_table_model(bx, |m| {
                                                        let insert_at = active_row
                                                            .map(|r| r + 1)
                                                            .unwrap_or(m.rows.len());
                                                        m.insert_row(insert_at);
                                                    });
                                                },
                                            ))
                                            .child(self.table_btn(
                                                "tbl-del-row",
                                                block_ix,
                                                "- 行",
                                                cx,
                                                move |this, bx| {
                                                    this.edit_table_model(bx, |m| {
                                                        let del_ix =
                                                            active_row.unwrap_or_else(|| {
                                                                m.rows.len().saturating_sub(1)
                                                            });
                                                        m.remove_row(del_ix);
                                                    });
                                                    this.active_table_cell = None;
                                                },
                                            ))
                                            .child(self.table_btn(
                                                "tbl-add-col",
                                                block_ix,
                                                "+ 列",
                                                cx,
                                                move |this, bx| {
                                                    this.edit_table_model(bx, |m| {
                                                        m.insert_col(
                                                            (active_col + 1).min(m.col_count()),
                                                        );
                                                    });
                                                },
                                            ))
                                            .child(self.table_btn(
                                                "tbl-del-col",
                                                block_ix,
                                                "- 列",
                                                cx,
                                                move |this, bx| {
                                                    this.edit_table_model(bx, |m| {
                                                        m.remove_col(active_col);
                                                    });
                                                    this.active_table_cell = None;
                                                },
                                            ))
                                            .child(self.table_btn(
                                                "tbl-al-l",
                                                block_ix,
                                                "左",
                                                cx,
                                                move |this, bx| {
                                                    this.edit_table_model(bx, |m| {
                                                        m.set_alignment(
                                                            active_col,
                                                            TableAlign::Left,
                                                        );
                                                    });
                                                },
                                            ))
                                            .child(self.table_btn(
                                                "tbl-al-c",
                                                block_ix,
                                                "中",
                                                cx,
                                                move |this, bx| {
                                                    this.edit_table_model(bx, |m| {
                                                        m.set_alignment(
                                                            active_col,
                                                            TableAlign::Center,
                                                        );
                                                    });
                                                },
                                            ))
                                            .child(self.table_btn(
                                                "tbl-al-r",
                                                block_ix,
                                                "右",
                                                cx,
                                                move |this, bx| {
                                                    this.edit_table_model(bx, |m| {
                                                        m.set_alignment(
                                                            active_col,
                                                            TableAlign::Right,
                                                        );
                                                    });
                                                },
                                            ))
                                            .child(self.table_btn(
                                                "tbl-fmt",
                                                block_ix,
                                                "对齐整理",
                                                cx,
                                                move |this, bx| {
                                                    this.edit_table_model(bx, |_| {});
                                                },
                                            )),
                                    )
                                    .child(
                                        div()
                                            .id(("tbl-src", block_ix))
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(4.0))
                                            .border_1()
                                            .border_color(self.theme.colors.border.gpui())
                                            .bg(self.theme.colors.editor_bg.gpui())
                                            .cursor_pointer()
                                            .hover(|s| s.bg(self.theme.colors.accent_soft.gpui()))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.active_table_cell = None;
                                                this.active_source_block = None;
                                                this.active_table_source =
                                                    Some(ActiveTableSource {
                                                        start_line: table_lines.start,
                                                        end_line: table_lines.end,
                                                        known_total_lines: total_lines,
                                                    });
                                                let cur_line = this.doc.cursor_line();
                                                if cur_line < table_lines.start
                                                    || cur_line >= table_lines.end
                                                {
                                                    this.doc.set_cursor(table_start, false);
                                                }
                                                window.focus(&this.focus_handle);
                                                cx.notify();
                                            }))
                                            .child("源码"),
                                    ),
                            )
                        })
                        .child(self.render_visual_table(
                            block_ix,
                            block.range.start,
                            model,
                            base_sz,
                            cx,
                        ))
                        .into_any_element()
                }
            }

            BlockKind::HtmlBlock { raw } => {
                if self.active_source_block == Some(block_ix) {
                    let mut container = div()
                        .w_full()
                        .min_w_0()
                        .my_2()
                        .p_3()
                        .rounded(px(6.0))
                        .bg(self.theme.colors.code_bg.gpui())
                        .border_1()
                        .border_color(self.theme.colors.border.gpui())
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .text_xs()
                                .text_color(self.theme.colors.text_muted.gpui())
                                .child("HTML 源码")
                                .child(
                                    div()
                                        .id(("html-render", block_ix))
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(self.theme.colors.border.gpui())
                                        .bg(self.theme.colors.editor_bg.gpui())
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_1()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(self.theme.colors.accent_soft.gpui()))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.active_source_block = None;
                                            cx.notify();
                                        }))
                                        .child(ui_icon(
                                            UiIcon::ArrowLeft,
                                            11.5,
                                            self.theme.colors.text_muted.gpui(),
                                        ))
                                        .child("渲染视图"),
                                ),
                        );
                    for li in block.line_range.clone() {
                        container = container.child(self.make_raw_line(
                            li,
                            mono_font.clone(),
                            base_sz * 0.88,
                            text_primary,
                            None,
                            None,
                            cx,
                        ));
                    }
                    container.into_any_element()
                } else {
                    let html_nodes = self.cached_html_nodes(raw);
                    let only_comments = html_nodes.iter().all(|n| matches!(n, HtmlNode::Comment));
                    if only_comments {
                        div().w_full().h(px(2.0)).into_any_element()
                    } else {
                        let content_w = self.effective_content_width(
                            self.config.content_max_width.clamp(560.0, 1400.0),
                        );
                        let rendered = HtmlRenderer::render_block_nodes(
                            &html_nodes,
                            &self.theme,
                            body_font.clone(),
                            mono_font.clone(),
                            base_sz,
                            self.config.line_height,
                            content_w,
                            self.doc.path.as_deref(),
                            block_ix,
                            &self.toggled_html_details,
                            &mut pending.remote_images,
                            cx,
                            |this, key| {
                                if !this.toggled_html_details.insert(key) {
                                    this.toggled_html_details.remove(&key);
                                }
                            },
                            self.link_click_handler(cx),
                        );
                        let start_byte = block.range.start;
                        div()
                            .group("html-block")
                            .relative()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(rendered)
                            .child(
                                div().absolute().top(px(2.0)).right(px(2.0)).child(
                                    div()
                                        .id(("html-edit", block_ix))
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded(px(3.0))
                                        .bg(self.theme.colors.code_bg.gpui())
                                        .border_1()
                                        .border_color(self.theme.colors.border_subtle.gpui())
                                        .text_xs()
                                        .text_color(self.theme.colors.text_muted.gpui())
                                        .opacity(0.0)
                                        .group_hover("html-block", |s| {
                                            s.opacity(1.0)
                                                .text_color(self.theme.colors.text_primary.gpui())
                                        })
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            window.focus(&this.focus_handle);
                                            this.doc.set_cursor(start_byte, false);
                                            this.active_source_block = Some(block_ix);
                                            cx.notify();
                                        }))
                                        .child("HTML"),
                                ),
                            )
                            .into_any_element()
                    }
                }
            }

            BlockKind::ThematicBreak => {
                if is_active {
                    let line_idx = block.line_range.start;
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .py_1()
                        .child(self.make_raw_line(
                            line_idx,
                            mono_font,
                            base_sz,
                            self.theme.colors.syntax_marker.gpui(),
                            None,
                            None,
                            cx,
                        ))
                        .into_any_element()
                } else {
                    let jump_offset = block.range.start;
                    div()
                        .id(("hr", block_ix))
                        .w_full()
                        .py_4()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus_handle);
                            this.doc.set_cursor(jump_offset, false);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .w_full()
                                .h(px(2.0))
                                .bg(self.theme.colors.border_subtle.gpui()),
                        )
                        .into_any_element()
                }
            }

            BlockKind::ImageBlock { alt, url, .. } => {
                let line_idx = block.line_range.start;
                let is_editing = is_active || self.active_source_block == Some(block_ix);

                match classify_image_source(url) {
                    ImageSourceKind::Local => {
                        let local_state = resolve_cached_local_image(
                            self.doc.path.as_deref(),
                            url,
                            &mut pending.probes,
                        );

                        if is_editing || matches!(local_state, LocalImageState::Missing) {
                            let mut col = div().w_full().min_w_0().my_1().flex().flex_col().gap_1();
                            col = col.child(self.make_raw_line(
                                line_idx,
                                mono_font,
                                base_sz * 0.9,
                                self.theme.colors.link.gpui(),
                                None,
                                None,
                                cx,
                            ));
                            if let LocalImageState::Ready {
                                path: local_path,
                                size,
                            } = local_state
                            {
                                let (img_w, img_h) = fitted_image_box(size, base_sz * 26.0, 220.0);
                                let mut img_el = fast_local_img(local_path).rounded_md();
                                if let Some(w) = img_w {
                                    img_el = img_el.w(px(w));
                                }
                                if let Some(h) = img_h {
                                    img_el = img_el.h(px(h));
                                }
                                col = col.child(
                                    div()
                                        .p_2()
                                        .rounded_md()
                                        .bg(self.theme.colors.code_bg.gpui())
                                        .child(img_el),
                                );
                            }
                            col.into_any_element()
                        } else {
                            match local_state {
                                LocalImageState::Ready {
                                    path: local_path,
                                    size,
                                } => {
                                    let jump_offset = block.range.start;
                                    let caption = alt.clone();
                                    // 图片按真实可用宽度适配，窗口收窄时不会溢出。
                                    let content_w = self.effective_content_width(
                                        self.config.content_max_width.clamp(560.0, 1400.0),
                                    );
                                    let max_w = content_w - 4.0;
                                    let (img_w, img_h) = fitted_image_box(size, max_w, 460.0);
                                    let mut img_el = fast_local_img(local_path).rounded(px(6.0));
                                    if let Some(w) = img_w {
                                        img_el = img_el.w(px(w));
                                    }
                                    if let Some(h) = img_h {
                                        img_el = img_el.h(px(h));
                                    }
                                    div()
                                        .id(("img-block", block_ix))
                                        .w_full()
                                        .min_w_0()
                                        .my_3()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .gap_1()
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.focus_image_source_at(jump_offset, window, cx);
                                        }))
                                        .child(img_el)
                                        .when(!caption.is_empty(), |d| {
                                            d.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(self.theme.colors.text_muted.gpui())
                                                    .child(caption),
                                            )
                                        })
                                        .into_any_element()
                                }
                                LocalImageState::Loading => {
                                    let jump_offset = block.range.start;
                                    let caption = if alt.is_empty() {
                                        "正在加载图片…".to_string()
                                    } else {
                                        format!("正在加载图片：{alt}…")
                                    };
                                    div()
                                        .id(("img-block-loading", block_ix))
                                        .w_full()
                                        .min_w_0()
                                        .my_3()
                                        .py_4()
                                        .px_3()
                                        .rounded(px(6.0))
                                        .bg(self.theme.colors.code_bg.gpui())
                                        .border_1()
                                        .border_color(self.theme.colors.border_subtle.gpui())
                                        .flex()
                                        .justify_center()
                                        .text_xs()
                                        .text_color(self.theme.colors.text_muted.gpui())
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.focus_image_source_at(jump_offset, window, cx);
                                        }))
                                        .child(caption)
                                        .into_any_element()
                                }
                                LocalImageState::Missing => div().into_any_element(),
                            }
                        }
                    }
                    source_kind
                    @ (ImageSourceKind::RemoteHttp(_) | ImageSourceKind::DataUri(_)) => {
                        let remote_state =
                            resolve_cached_remote_or_data_image(url, &mut pending.remote_images);
                        let remote_http_url = match &source_kind {
                            ImageSourceKind::RemoteHttp(u) => Some(u.as_str()),
                            _ => None,
                        };

                        if is_editing {
                            let mut col = div().w_full().min_w_0().my_1().flex().flex_col().gap_1();
                            col = col.child(self.make_raw_line(
                                line_idx,
                                mono_font,
                                base_sz * 0.9,
                                self.theme.colors.link.gpui(),
                                None,
                                None,
                                cx,
                            ));
                            if let RemoteOrDataImageState::Ready(render_img, sz) = remote_state {
                                let preview_max_w = (base_sz * 26.0).max(80.0);
                                let mut img_el = gpui::img(render_img).rounded_md();
                                if let Some((w, h)) = fitted_image_box_f32(
                                    (sz.width, sz.height),
                                    preview_max_w,
                                    220.0,
                                ) {
                                    img_el = img_el.w(px(w)).h(px(h));
                                } else {
                                    img_el = img_el.max_w(px(preview_max_w)).max_h(px(220.0));
                                }
                                col = col.child(
                                    div()
                                        .p_2()
                                        .rounded_md()
                                        .bg(self.theme.colors.code_bg.gpui())
                                        .child(img_el),
                                );
                            }
                            col.into_any_element()
                        } else {
                            let jump_offset = block.range.start;
                            match remote_state {
                                RemoteOrDataImageState::Ready(render_img, sz) => {
                                    let caption = alt.clone();
                                    let content_w = self.effective_content_width(
                                        self.config.content_max_width.clamp(560.0, 1400.0),
                                    );
                                    let max_w = (content_w - 4.0).max(80.0);
                                    let mut img_el = gpui::img(render_img).rounded(px(6.0));
                                    if let Some((w, h)) =
                                        fitted_image_box_f32((sz.width, sz.height), max_w, 460.0)
                                    {
                                        img_el = img_el.w(px(w)).h(px(h));
                                    } else {
                                        img_el = img_el.max_w(px(max_w)).max_h(px(460.0));
                                    }
                                    div()
                                        .id(("img-block-remote", block_ix))
                                        .w_full()
                                        .min_w_0()
                                        .my_3()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .gap_1()
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.focus_image_source_at(jump_offset, window, cx);
                                        }))
                                        .child(img_el)
                                        .when(!caption.is_empty(), |d| {
                                            d.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(self.theme.colors.text_muted.gpui())
                                                    .child(caption),
                                            )
                                        })
                                        .into_any_element()
                                }
                                RemoteOrDataImageState::Loading => {
                                    if let Some(badge) = remote_http_url
                                        .and_then(|u| parse_shields_badge_fallback(u, alt))
                                    {
                                        div()
                                            .id(("img-block-shields-loading", block_ix))
                                            .w_full()
                                            .min_w_0()
                                            .my_2()
                                            .flex()
                                            .flex_col()
                                            .items_center()
                                            .cursor_pointer()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.focus_image_source_at(jump_offset, window, cx);
                                            }))
                                            .child(render_shields_badge_pill(
                                                &badge,
                                                &self.theme,
                                                base_sz,
                                            ))
                                            .into_any_element()
                                    } else {
                                        let label = if alt.is_empty() {
                                            "正在加载图片…".to_string()
                                        } else {
                                            format!("正在加载图片：{alt}…")
                                        };
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .my_3()
                                            .flex()
                                            .justify_center()
                                            .child(
                                                div()
                                                    .id(("img-block-remote-loading", block_ix))
                                                    .px_4()
                                                    .py_2p5()
                                                    .rounded(px(6.0))
                                                    .bg(self.theme.colors.code_bg.gpui())
                                                    .border_1()
                                                    .border_color(
                                                        self.theme.colors.border_subtle.gpui(),
                                                    )
                                                    .text_xs()
                                                    .text_color(self.theme.colors.text_muted.gpui())
                                                    .cursor_pointer()
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation()
                                                    })
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.focus_image_source_at(
                                                                jump_offset,
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                                    .child(label),
                                            )
                                            .into_any_element()
                                    }
                                }
                                RemoteOrDataImageState::Failed(reason) => {
                                    if let Some(badge) = remote_http_url
                                        .and_then(|u| parse_shields_badge_fallback(u, alt))
                                    {
                                        div()
                                            .id(("img-block-shields-fallback", block_ix))
                                            .w_full()
                                            .min_w_0()
                                            .my_2()
                                            .flex()
                                            .flex_col()
                                            .items_center()
                                            .cursor_pointer()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.focus_image_source_at(jump_offset, window, cx);
                                            }))
                                            .child(render_shields_badge_pill(
                                                &badge,
                                                &self.theme,
                                                base_sz,
                                            ))
                                            .into_any_element()
                                    } else {
                                        let retry_url = url.clone();
                                        let headline = if alt.is_empty() {
                                            format!("图片加载失败：{reason}")
                                        } else {
                                            format!("{alt} 加载失败：{reason}")
                                        };
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .my_3()
                                            .flex()
                                            .justify_center()
                                            .child(
                                                div()
                                                    .id(("img-block-failed", block_ix))
                                                    .max_w_full()
                                                    .min_w_0()
                                                    .px_3p5()
                                                    .py_2()
                                                    .rounded(px(6.0))
                                                    .bg(self.theme.colors.code_bg.gpui())
                                                    .border_1()
                                                    .border_color(
                                                        self.theme.colors.border_subtle.gpui(),
                                                    )
                                                    .flex()
                                                    .flex_row()
                                                    .flex_wrap()
                                                    .items_center()
                                                    .justify_center()
                                                    .gap_2()
                                                    .text_xs()
                                                    .text_color(self.theme.colors.text_muted.gpui())
                                                    .cursor_pointer()
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation()
                                                    })
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.focus_image_source_at(
                                                                jump_offset,
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                                    .child(headline)
                                                    .child(
                                                        div()
                                                            .id(("img-block-retry", block_ix))
                                                            .px_2()
                                                            .py(px(2.0))
                                                            .rounded(px(4.0))
                                                            .border_1()
                                                            .border_color(
                                                                self.theme.colors.border.gpui(),
                                                            )
                                                            .bg(self.theme.colors.editor_bg.gpui())
                                                            .text_color(
                                                                self.theme
                                                                    .colors
                                                                    .text_secondary
                                                                    .gpui(),
                                                            )
                                                            .cursor_pointer()
                                                            .hover(|s| {
                                                                s.bg(self
                                                                    .theme
                                                                    .colors
                                                                    .accent_soft
                                                                    .gpui())
                                                            })
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                |_, _, cx| cx.stop_propagation(),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |_this, _, _, cx| {
                                                                    cx.stop_propagation();
                                                                    retry_remote_image(&retry_url);
                                                                    cx.notify();
                                                                },
                                                            ))
                                                            .child("重试"),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(("img-block-edit-src", block_ix))
                                                            .px_2()
                                                            .py(px(2.0))
                                                            .rounded(px(4.0))
                                                            .border_1()
                                                            .border_color(
                                                                self.theme.colors.border.gpui(),
                                                            )
                                                            .bg(self.theme.colors.editor_bg.gpui())
                                                            .text_color(
                                                                self.theme
                                                                    .colors
                                                                    .text_secondary
                                                                    .gpui(),
                                                            )
                                                            .cursor_pointer()
                                                            .hover(|s| {
                                                                s.bg(self
                                                                    .theme
                                                                    .colors
                                                                    .accent_soft
                                                                    .gpui())
                                                            })
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                |_, _, cx| cx.stop_propagation(),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.focus_image_source_at(
                                                                        jump_offset,
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child("编辑源码"),
                                                    ),
                                            )
                                            .into_any_element()
                                    }
                                }
                            }
                        }
                    }
                }
            }
        };

        let _ = window;
        if dim_opacity < 1.0 {
            div()
                .w_full()
                .min_w_0()
                .opacity(dim_opacity)
                .child(el)
                .into_any_element()
        } else {
            el
        }
    }

    fn edit_table_model(&mut self, block_ix: usize, mutate: impl FnOnce(&mut TableModel)) {
        let Some(BlockKind::Table { mut model, .. }) =
            self.doc.blocks.get(block_ix).map(|b| b.kind.clone())
        else {
            return;
        };
        mutate(&mut model);
        self.doc.update_table_block(block_ix, &model);
    }

    fn table_btn(
        &self,
        id_prefix: &'static str,
        block_ix: usize,
        label: &'static str,
        cx: &Context<Self>,
        action: impl Fn(&mut Self, usize) + 'static,
    ) -> impl IntoElement {
        div()
            .id((id_prefix, block_ix))
            .px_2()
            .py(px(2.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(self.theme.colors.border.gpui())
            .bg(self.theme.colors.editor_bg.gpui())
            .cursor_pointer()
            .hover(|s| s.bg(self.theme.colors.accent_soft.gpui()))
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
            .table_layout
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
        self.table_drag = Some(TableDrag {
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
    fn finish_table_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.table_drag.take() else {
            return;
        };
        // 拖完后的 mouse-up 会被当成点击，不要让单元格进入编辑。
        self.suppress_cell_click = true;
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
        self.table_settle = Some(TableSettle {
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
                self.active_table_cell = None;
                self.emit_table_changed(cx);
            }
        }
        cx.notify();
    }

    /// 指针位置对应的落点：被拖元素的中线落在哪个槽位里就排到第几位。
    fn table_drag_target_at(drag: &TableDrag, pointer: Point<Pixels>) -> usize {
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
    fn table_drag_goal(drag: &TableDrag, ix: usize) -> f32 {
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
    fn schedule_table_frames(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.table_frame_pending {
            return;
        }
        self.table_frame_pending = true;
        cx.on_next_frame(window, |this, window, cx| {
            this.table_frame_pending = false;
            let mut alive = false;
            if let Some(drag) = this.table_drag.as_mut() {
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
        let Some(settle) = self.table_settle.as_mut() else {
            return false;
        };
        settle.offset *= 0.62;
        if settle.offset.abs() < 0.5 {
            self.table_settle = None;
            return false;
        }
        true
    }

    /// 表格行/列的布局探针：把实测位置写回 `table_layout`，供拖动计算落点。
    fn table_slot_probe(&self, block_ix: usize, kind: ProbeKind, ix: usize) -> gpui::AnyElement {
        SlotProbe {
            store: Rc::clone(&self.table_layout),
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
                    this.suppress_cell_click = true;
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
                    this.suppress_cell_click = true;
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

    /// 卡片头右侧的图标按钮：源码/复制等默认按钮与图表渲染控制共用。
    /// 平时无底色，悬停才给一层浅底。
    fn card_tool_button(
        &self,
        id: (&'static str, usize),
        icon: UiIcon,
        cx: &Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        self.card_tool_button_tinted(id, icon, false, cx, action)
    }

    /// 带选中态的图标按钮：选中时图标用强调色，提示当前处于该模式。
    fn card_tool_button_tinted(
        &self,
        id: (&'static str, usize),
        icon: UiIcon,
        selected: bool,
        cx: &Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let fg = if selected {
            self.theme.colors.accent.gpui()
        } else {
            self.theme.colors.text_muted.gpui()
        };
        let hover_bg = self.theme.colors.border_subtle.gpui();
        div()
            .id(id)
            .px(px(4.0))
            .py(px(3.0))
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| action(this, window, cx)))
            .child(ui_icon(icon, 13.0, fg))
    }

    /// 改缩放并排队后台重栅格化：滚轮与卡片头按钮共用，主线程不跑 resvg。
    fn queue_mermaid_zoom(
        &mut self,
        block_ix: usize,
        zoom: f32,
        cx: &mut Context<Self>,
        source: String,
        max_width: f32,
    ) {
        let view = self.mermaid_views.entry(block_ix).or_default();
        view.zoom = zoom.clamp(0.3, 4.0);
        view.render_epoch = view.render_epoch.wrapping_add(1);
        let epoch = view.render_epoch;
        let zoom = view.zoom;
        Self::schedule_mermaid_sharpen(
            cx,
            block_ix,
            epoch,
            source,
            self.theme.is_dark,
            max_width,
            zoom,
        );
        cx.notify();
    }

    /// 滚轮停下（180ms 无新事件）后，按最终倍数重栅格化一次。
    ///
    /// 滚轮期间只对已有位图做拉伸；停手后的重算丢到后台线程，算完写进 mermaid 的
    /// 位图缓存，主线程下一帧直接命中——resvg 不会阻塞渲染，缩放不会一卡一卡。
    /// 代钩保证只有最后一次缩放会触发重算。
    #[allow(clippy::too_many_arguments)]
    fn schedule_mermaid_sharpen(
        cx: &Context<Self>,
        block_ix: usize,
        epoch: u64,
        source: String,
        dark: bool,
        max_width: f32,
        zoom: f32,
    ) {
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_millis(180)).await;
            let still_wanted = this
                .update(cx, |this, _| {
                    this.mermaid_views
                        .get(&block_ix)
                        .is_some_and(|v| v.render_epoch == epoch)
                })
                .unwrap_or(false);
            if !still_wanted {
                return;
            }
            // 后台栅格化：切换到专用 CPU 计算池预热 mermaid 缓存，不占用 UI 调度器。
            let rendered = crate::io_pool::run_compute(move || {
                crate::mermaid::render_mermaid(
                    &source,
                    dark,
                    max_width,
                    crate::mermaid::RASTER_SCALE * zoom,
                )
            })
            .await;
            if rendered.is_none() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                let Some(view) = this.mermaid_views.get_mut(&block_ix) else {
                    return;
                };
                if view.render_epoch != epoch {
                    return;
                }
                if (view.committed_zoom - zoom).abs() < 0.01 {
                    return;
                }
                view.committed_zoom = zoom;
                cx.notify();
            });
        })
        .detach();
    }

    fn render_visual_table(
        &self,
        block_ix: usize,
        start_byte: usize,
        model: &TableModel,
        base_sz: f32,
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
        let italic_body_font = self.cached_italic_body_font.clone();
        // 只有按住跳转修饰键时，单元格内的链接才可点击（否则保持普通文本）。
        let on_link = self.link_click_handler(cx);
        let cols = model.col_count().max(1);
        let total_rows = model.rows.len();

        // 拖动与松手滑回的共享状态。
        let drag = self.table_drag.as_ref().filter(|d| d.block_ix == block_ix);
        let settle = self.table_settle.filter(|s| s.block_ix == block_ix);

        // 超巨型表格（>80 行且非拖拽状态）启用块内可视行虚拟化，避免单表数百行一次性构造数千单元格元素。
        let est_row_h = (base_sz * 0.92 * 1.45 + 16.0).max(32.0);
        let virtualize_rows =
            total_rows > TABLE_VIRTUAL_ROW_THRESHOLD && drag.is_none() && settle.is_none();
        let (row_vis_start, row_vis_end) = if virtualize_rows {
            let scrolled = (-f32::from(self.scroll_handle.offset().y)).max(0.0);
            let vp_h = f32::from(self.scroll_handle.bounds().size.height);
            let block_top = self.vlayout.borrow().top_of(block_ix);
            let pin_row = self
                .active_table_cell
                .filter(|c| c.block_ix == block_ix && !c.is_header)
                .map(|c| c.row_ix);
            compute_inner_row_window(
                total_rows, block_top, est_row_h, est_row_h, scrolled, vp_h, 16, pin_row,
            )
        } else {
            (0, total_rows)
        };

        // 列宽估算：小表扫全表，超巨型表只抽样前 64 行 + 当前视口行，将 O(全表) 压到 O(1)。
        let mut col_widths = Vec::with_capacity(cols);
        for col_ix in 0..cols {
            let hdr_chars = model
                .headers
                .get(col_ix)
                .map(|s| s.width() + 2)
                .unwrap_or(4);
            let mut max_w_chars = hdr_chars;
            if virtualize_rows {
                for row in model.rows.iter().take(TABLE_WIDTH_SAMPLE_ROWS) {
                    if let Some(c) = row.get(col_ix) {
                        max_w_chars = max_w_chars.max(c.width());
                    }
                }
                for row in &model.rows
                    [row_vis_start.max(TABLE_WIDTH_SAMPLE_ROWS).min(total_rows)..row_vis_end]
                {
                    if let Some(c) = row.get(col_ix) {
                        max_w_chars = max_w_chars.max(c.width());
                    }
                }
            } else {
                for row in &model.rows {
                    if let Some(c) = row.get(col_ix) {
                        max_w_chars = max_w_chars.max(c.width());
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
        let use_horizontal_scroll = cols >= 7 && (cols as f32 * 84.0) > max_w;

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
            .w_full()
            .when(use_horizontal_scroll, |d| d.min_w(px(total_est)))
            .min_w_0()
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

        // Header row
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
            let html_align = match align {
                TableAlign::Center => HtmlAlign::Center,
                TableAlign::Right => HtmlAlign::Right,
                TableAlign::Left => HtmlAlign::Left,
                TableAlign::None => HtmlAlign::Default,
            };
            let cell_id = ActiveTableCell {
                block_ix,
                is_header: true,
                row_ix: 0,
                col_ix,
            };
            let is_editing = self.active_table_cell == Some(cell_id);
            let mut hdr_font = body_font.clone();
            hdr_font.weight = FontWeight::SEMIBOLD;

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
                    .child(self.table_cell_input.clone())
                    .into_any_element()
            } else {
                render_inline_markup_text(
                    ("tbl-hdr", (block_ix << 10) ^ col_ix),
                    h,
                    hdr_font.clone(),
                    self.italic_for_font(&hdr_font, cx),
                    mono_font.clone(),
                    base_sz * 0.92,
                    1.45,
                    text_primary,
                    &self.theme,
                    html_align,
                    on_link.clone(),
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
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        let _ = start_byte;
                        this.suppress_cell_click = false;
                        this.link_click_consumed = false;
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
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.link_click_consumed || this.suppress_cell_click {
                        this.link_click_consumed = false;
                        this.suppress_cell_click = false;
                        return;
                    }
                    this.focus_table_cell(cell_id, window, cx);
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
            for col_ix in 0..cols {
                let cell = row.get(col_ix).cloned().unwrap_or_default();
                let align = model
                    .alignments
                    .get(col_ix)
                    .copied()
                    .unwrap_or(TableAlign::None);
                let html_align = match align {
                    TableAlign::Center => HtmlAlign::Center,
                    TableAlign::Right => HtmlAlign::Right,
                    TableAlign::Left => HtmlAlign::Left,
                    TableAlign::None => HtmlAlign::Default,
                };
                let cell_id = ActiveTableCell {
                    block_ix,
                    is_header: false,
                    row_ix,
                    col_ix,
                };
                let is_editing = self.active_table_cell == Some(cell_id);
                let unique_ix = (block_ix << 16) ^ ((row_ix + 1) << 6) ^ col_ix;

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
                        .child(self.table_cell_input.clone())
                        .into_any_element()
                } else {
                    render_inline_markup_text(
                        ("tbl-cell", unique_ix),
                        &cell,
                        body_font.clone(),
                        italic_body_font.clone(),
                        mono_font.clone(),
                        base_sz * 0.92,
                        1.45,
                        text_primary,
                        &self.theme,
                        html_align,
                        on_link.clone(),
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
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.suppress_cell_click = false;
                            this.link_click_consumed = false;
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
                    // 单元格编辑放到 click：链接点击会先消费掉这次点击，不再进入编辑。
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.link_click_consumed || this.suppress_cell_click {
                            this.link_click_consumed = false;
                            this.suppress_cell_click = false;
                            return;
                        }
                        this.focus_table_cell(cell_id, window, cx);
                    }))
                    .child(cell_body);
                cell_box = size_table_cell(
                    cell_box,
                    col_widths[col_ix],
                    total_est,
                    use_horizontal_scroll,
                );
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
        // 只有超宽表格横向滚动时才裁剪（仅裁 x 轴，所以上方把手仍然可见）。
        div()
            .id(("table-scroll", block_ix))
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .border_1()
            .border_color(border)
            .when(use_horizontal_scroll, |d| d.overflow_x_scroll())
            .when(drag.is_some(), |d| d.cursor(CursorStyle::ClosedHand))
            .child(table_grid)
            .into_any_element()
    }
}

/// 根据当前已渲染的行布局记录命中坐标 `pos` 对应的缓冲区字节偏移，
/// 并统一经 `clamp_offset_out_of_hidden_prefix` 钳位以防落入打字机顶部留白或空标题/列表/引用隐藏前缀。
fn hit_test_in_records(doc: &Document, records: &[LineLayoutRecord], pos: Point<Pixels>) -> usize {
    let raw = if records.is_empty() {
        doc.cursor_byte()
    } else if pos.y < records[0].bounds.top() {
        records[0].buffer_range.start
    } else if let Some(rec) = records
        .iter()
        .find(|rec| pos.y >= rec.bounds.top() && pos.y <= rec.bounds.bottom())
    {
        index_in_record(doc, rec, pos)
    } else {
        // Fallback to nearest vertical record
        let mut best: Option<&LineLayoutRecord> = None;
        let mut best_dist = f32::MAX;
        for rec in records.iter() {
            let cy = (rec.bounds.top() + rec.bounds.bottom()) / 2.0;
            let dist = f32::from(pos.y - cy).abs();
            if dist < best_dist {
                best_dist = dist;
                best = Some(rec);
            }
        }
        if let Some(rec) = best {
            index_in_record(doc, rec, pos)
        } else {
            doc.buffer.len_bytes()
        }
    };
    clamp_offset_out_of_hidden_prefix(doc, raw)
}

fn index_in_record(doc: &Document, rec: &LineLayoutRecord, pos: Point<Pixels>) -> usize {
    let local = pos - rec.bounds.origin;
    let raw = if let Some(disp) =
        wrapped_lines_index_for_position(&rec.wrapped_lines, local, rec.line_height, false)
    {
        rec.projected.display_to_buffer(disp)
    } else {
        rec.buffer_range.start
    };
    clamp_offset_out_of_hidden_prefix(doc, raw)
}

/// 是否带 URL 协议头（http/https/mailto 等），这类链接直接交给系统打开。
fn has_url_scheme(target: &str) -> bool {
    const SCHEMES: &[&str] = &[
        "http://", "https://", "mailto:", "tel:", "ftp://", "ftps://", "ssh://", "irc://", "news:",
    ];
    let lower = target.to_ascii_lowercase();
    SCHEMES.iter().any(|s| lower.starts_with(s))
}

/// 标题转锚点 slug：小写、空格转连字符、去掉标点（保留 CJK 字母）。
fn heading_slug(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            out.extend(ch.to_lowercase());
        } else if ch == ' ' {
            out.push('-');
        } else if ch == '-' || ch == '_' {
            out.push(ch);
        }
    }
    out
}

/// 只保留字母/数字（含 CJK）的宽松锚点形式，用来兼容标点和空格差异。
fn loose_slug(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            out.extend(ch.to_lowercase());
        }
    }
    out
}

/// 解码 URL 中的 %XX 转义（锚点、file:// 路径都可能带转义）。
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Focusable for MarkdownEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for MarkdownEditor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.doc.buffer.slice_string(range))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.doc.selection.range()),
            reversed: self.doc.selection_reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let was_composing = self.doc.is_composing();
        self.doc.commit_current_preedit();
        self.marked_range = self.doc.composition_range();
        if was_composing {
            self.emit_changed(cx);
        } else {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full {
            return;
        }
        // 仅在非 IME 组合态且未指定显式替换范围的单字符输入时尝试自动配对/包裹/跳过。
        if let Some(ch) =
            should_trigger_smart_type(self.doc.is_composing(), range_utf16.is_none(), new_text)
        {
            let rev_before = self.doc.edit_revision;
            if self.doc.try_smart_type_char(ch) {
                if self.doc.edit_revision != rev_before {
                    self.emit_changed(cx);
                } else {
                    // 闭合符跳过未修改缓冲，仅同步光标状态，避免多余广播 DocumentChanged。
                    self.preferred_x = None;
                    self.sync_viewport_outline_with_cursor(cx);
                    self.scroll_to_cursor();
                    cx.notify();
                }
                return;
            }
        }
        let range = range_utf16.as_ref().map(|r| self.range_from_utf16(r));
        let target_empty = range
            .as_ref()
            .map_or_else(|| self.doc.selection.is_collapsed(), |r| r.is_empty());
        let coalesce = if target_empty
            && !self.doc.is_composing()
            && new_text.chars().count() == 1
            && !new_text.contains(['\n', '\r'])
        {
            CoalesceKind::InsertWord
        } else {
            CoalesceKind::None
        };
        self.doc.commit_composition(range, new_text, coalesce);
        self.marked_range = self.doc.composition_range();
        self.emit_changed(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full {
            return;
        }
        let range = range_utf16.as_ref().map(|r| self.range_from_utf16(r));
        self.marked_range = self.doc.update_composition(range, new_text);
        if let (Some(marked), Some(sel_u16)) = (&self.marked_range, new_selected_range_utf16) {
            let (s, e, reversed) =
                resolve_editor_ime_selection(marked.start, marked.end, new_text, sel_u16);
            let s = self.doc.buffer.clamp_byte_to_char_boundary(s);
            let e = self.doc.buffer.clamp_byte_to_char_boundary(e);
            self.doc.selection = zeroview_core::Selection::new(s, e);
            self.doc.selection_reversed = reversed;
        }
        self.emit_changed(cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let line_idx = self.doc.buffer.byte_to_line(range.start);
        let records = self.line_records.borrow();
        let rec = records.iter().find(|r| r.line_index == line_idx)?;
        let disp_start = rec.projected.buffer_to_display(range.start);
        let disp_end = rec.projected.buffer_to_display(range.end);
        if rec.wrapped_lines.is_empty() {
            return Some(Bounds::new(
                rec.bounds.origin,
                size(px(2.0), rec.line_height),
            ));
        }
        let p1 = wrapped_lines_position_for_index(&rec.wrapped_lines, disp_start, rec.line_height)
            .unwrap_or_default();
        let p2 = wrapped_lines_position_for_index(&rec.wrapped_lines, disp_end, rec.line_height)
            .unwrap_or(p1);
        let _ = bounds;
        Some(Bounds::from_corners(
            rec.bounds.origin + p1,
            rec.bounds.origin + point(p2.x + px(2.0), p2.y + rec.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        pt: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let buf = self.hit_test(pt);
        Some(self.doc.buffer.byte_to_utf16(buf))
    }
}

impl MarkdownEditor {
    fn render_table_source_card(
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
                    this.active_table_source = None;
                    this.active_source_block = None;
                    window.focus(&this.focus_handle);
                    cx.notify();
                }))
                .child(ui_icon(
                    UiIcon::ArrowLeft,
                    11.5,
                    self.theme.colors.accent.gpui(),
                ))
                .child("表格视图")
        };

        let mut container = div()
            .w_full()
            .min_w_0()
            .my_2()
            .p_3()
            .rounded(px(6.0))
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
            container = container.child(self.make_raw_line(
                li,
                mono_font.clone(),
                base_sz * 0.88,
                text_primary,
                None,
                None,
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

    // --- 正文内容块左槽拖动重排生命周期 ---

    /// 是否有任何正文块拖动/落位高亮/悬停状态处于非空态（供互斥收口判断是否需要重绘）。
    fn has_any_block_drag_state(&self) -> bool {
        self.block_drag.is_some()
            || self.block_settle.is_some()
            || self.hovered_drag_unit_head.is_some()
            || self.hovered_grip_head.is_some()
            || self.hovered_grip_range.is_some()
    }

    /// 清理正文块左侧手柄悬停与预览范围状态。
    fn clear_block_hover_state(&mut self) {
        self.hovered_drag_unit_head = None;
        self.hovered_grip_head = None;
        self.hovered_grip_range = None;
    }

    /// 清理活跃拖动态与悬停状态，保留已提交后的 `block_settle` 缓出动画。
    fn clear_active_block_drag_fields(&mut self) {
        self.block_drag = None;
        self.block_drag_did_autoscroll = false;
        self.block_drag_in_cancel_zone = false;
        self.block_drag_grabbed_ix = None;
        self.clear_block_hover_state();
        *self.rendered_block_gap_anim.borrow_mut() = BlockGapAnim::default();
    }

    /// 彻底清理正文块拖动、落位缓出高亮及悬停状态，返回是否实际清除了任意状态（供切标签页、重载、切模式、大纲拖动、Undo/Redo 调用）。
    pub fn clear_block_drag_state(&mut self) -> bool {
        let had_state = self.has_any_block_drag_state();
        self.clear_active_block_drag_fields();
        self.block_settle = None;
        had_state
    }

    /// 仅当当前正文块拖动与最新文档状态（`doc_id` / `edit_revision` / 加载态 / 视图模式）不一致时清理活跃拖动字段，
    /// 保留激活阶段提交 IME 后的有效拖动及已提交后的 `block_settle` 缓出高亮。
    pub fn clear_stale_block_drag(&mut self) -> bool {
        let is_stale = self.block_drag.as_ref().is_some_and(|d| {
            !should_commit_block_drag(
                d.doc_id,
                d.edit_revision,
                self.doc.id,
                self.doc.edit_revision,
                self.doc.is_loading_full,
                self.doc.view_mode,
            )
        });
        if is_stale {
            self.clear_active_block_drag_fields();
            true
        } else {
            false
        }
    }

    /// 是否存在已跨过激活阈值、正在拖动中的正文内容块（同时校验会话未过期）。
    pub(crate) fn has_active_block_drag(&self) -> bool {
        self.block_drag.as_ref().is_some_and(|d| {
            d.activated
                && should_commit_block_drag(
                    d.doc_id,
                    d.edit_revision,
                    self.doc.id,
                    self.doc.edit_revision,
                    self.doc.is_loading_full,
                    self.doc.view_mode,
                )
        })
    }

    /// 返回当前正文块拖动会话实际抓握的手柄块下标（跨块选区从非首块手柄起拖时保持该手柄可见）。
    fn active_block_drag_handle_ix(&self) -> Option<usize> {
        resolve_active_block_drag_handle_ix(
            self.block_drag.as_ref().map(|d| d.source.block_range.start),
            self.block_drag_grabbed_ix,
        )
    }

    /// 滚轮滚动时清理失效的手柄悬停预览，并在激活拖动期按新视口刷新落点与空槽状态。
    fn handle_block_drag_on_scroll_wheel(
        &mut self,
        pointer: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.block_drag.as_ref().is_some_and(|d| d.activated) {
            self.last_mouse_pos = Some(pointer);
            if let Some(drag) = self.block_drag.as_mut() {
                drag.pointer = pointer;
            }
            self.recompute_block_drag_target(Some(window), cx);
            self.block_drag_did_autoscroll = true;
            self.schedule_block_drag_frames(window, cx);
            cx.notify();
            return;
        }
        if self.block_drag.is_none()
            && (self.hovered_drag_unit_head.is_some()
                || self.hovered_grip_head.is_some()
                || self.hovered_grip_range.is_some())
        {
            self.clear_block_hover_state();
            cx.notify();
        }
    }

    /// 当光标移出编辑器视口外（例如进入侧边栏或标题栏）且无活跃拖动时，清理残留悬停高亮。
    pub(crate) fn clear_block_hover_if_outside(
        &mut self,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.block_drag.is_some() {
            return;
        }
        if self.hovered_drag_unit_head.is_none()
            && self.hovered_grip_head.is_none()
            && self.hovered_grip_range.is_none()
        {
            return;
        }
        if !self.scroll_handle.bounds().contains(&pointer) {
            self.clear_block_hover_state();
            cx.notify();
        }
    }

    /// 在应用最顶层渲染跟随鼠标的块拖动悬浮预览条（窗口坐标系）。
    pub(crate) fn render_block_drag_ghost_overlay(
        &self,
        window: &Window,
    ) -> Option<gpui::AnyElement> {
        if !self.has_active_block_drag() {
            return None;
        }
        let drag = self.block_drag.as_ref()?;
        Some(render_block_drag_ghost(
            drag,
            self.block_drag_in_cancel_zone,
            window.viewport_size(),
            &self.theme.colors,
        ))
    }

    /// 根据当前视口内各块实际屏幕纵坐标反查指针所在的语义块首块下标。
    fn drag_unit_head_at_point(&self, pos: Point<Pixels>) -> Option<usize> {
        let vp = self.scroll_handle.bounds();
        if f32::from(vp.size.height) <= 1.0 || !vp.contains(&pos) {
            return None;
        }
        let offset_y = f32::from(self.scroll_handle.offset().y);
        let py = f32::from(pos.y);
        let window_range = self.last_block_to_child.borrow().block_range();
        for block_ix in window_range {
            let Some(item_b) = self.bounds_for_block(block_ix) else {
                continue;
            };
            let top = f32::from(item_b.top()) + offset_y;
            let bottom = f32::from(item_b.bottom()) + offset_y;
            if py >= top && py <= bottom {
                return editor_drag_unit_at_block(&self.doc.blocks, block_ix)
                    .map(|u| u.block_range.start);
            }
        }
        None
    }

    /// 悬停在左槽 `⋮⋮` 手柄上时，刷新将要搬移的完整语义块/选区范围高亮预览。
    fn handle_block_grip_hover(&mut self, block_ix: usize, hovered: bool, cx: &mut Context<Self>) {
        if self.block_drag.is_some()
            || self.doc.view_mode != ViewMode::LivePreview
            || self.doc.is_loading_full
            || self.table_drag.is_some()
            || self.scrollbar_drag.is_some()
            || self.is_selecting
            || self.active_table_source.is_some()
            || self.mermaid_pan.is_some()
        {
            return;
        }
        if hovered {
            self.hovered_grip_head = Some(block_ix);
            let next_range = resolve_editor_drag_source(
                &self.doc.buffer,
                &self.doc.blocks,
                block_ix,
                &self.doc.selection,
            )
            .map(|s| s.block_range);
            if self.hovered_grip_range != next_range {
                self.hovered_grip_range = next_range;
                cx.notify();
            }
        } else if self.hovered_grip_head == Some(block_ix) {
            self.hovered_grip_head = None;
            if self.hovered_grip_range.take().is_some() {
                cx.notify();
            }
        }
    }

    /// 为指定起始块构建拖动源、非重叠投放单元快照与悬浮摘要。
    fn build_block_drag_payload(
        &self,
        block_ix: usize,
    ) -> Option<(
        zeroview_core::EditorDragSource,
        Vec<zeroview_core::EditorDropItem>,
        String,
    )> {
        let source = resolve_editor_drag_source(
            &self.doc.buffer,
            &self.doc.blocks,
            block_ix,
            &self.doc.selection,
        )?;
        let max_list_split_indent = source.single_list_indent.unwrap_or(0);
        let drop_items = build_editor_drop_items(&self.doc.blocks, max_list_split_indent);
        let summary = self
            .doc
            .blocks
            .get(source.block_range.start)
            .map(|b| extract_block_drag_summary(&self.doc.buffer, b))
            .unwrap_or_default();
        Some((source, drop_items, summary))
    }

    /// 在左槽 `⋮⋮` 手柄按下左键时记录抓取起点（移动达到 4px 后再正式进入拖动挤压态）。
    fn begin_block_drag(
        &mut self,
        block_ix: usize,
        press: Point<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc.view_mode != ViewMode::LivePreview
            || self.doc.is_loading_full
            || self.table_drag.is_some()
            || self.scrollbar_drag.is_some()
            || self.is_selecting
            || self.active_table_source.is_some()
            || self.mermaid_pan.is_some()
        {
            return;
        }
        let Some((source, drop_items, summary)) = self.build_block_drag_payload(block_ix) else {
            return;
        };

        self.block_settle = None;
        self.block_drag_did_autoscroll = false;
        self.block_drag_in_cancel_zone = false;
        self.block_drag_grabbed_ix = Some(block_ix);
        self.hovered_drag_unit_head = Some(block_ix);
        self.block_drag = Some(BlockDrag {
            doc_id: self.doc.id,
            edit_revision: self.doc.edit_revision,
            source,
            drop_items,
            summary,
            press,
            pointer: press,
            activated: false,
            target: None,
            gap_anim: BlockGapAnim::default(),
        });
        cx.notify();
    }

    /// 指针移出激活阈值后正式进入拖动：提交 IME 预编辑、收口临时态并采样修订快照。
    fn activate_block_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((drag_doc_id, drag_rev, lead_block_ix, already_activated)) =
            self.block_drag.as_ref().map(|d| {
                (
                    d.doc_id,
                    d.edit_revision,
                    self.block_drag_grabbed_ix
                        .unwrap_or(d.source.block_range.start),
                    d.activated,
                )
            })
        else {
            return false;
        };
        if already_activated {
            return true;
        }
        if !should_commit_block_drag(
            drag_doc_id,
            drag_rev,
            self.doc.id,
            self.doc.edit_revision,
            self.doc.is_loading_full,
            self.doc.view_mode,
        ) {
            self.clear_active_block_drag_fields();
            return false;
        }

        let was_composing = self.commit_active_composition(false, cx);
        self.active_table_cell = None;
        self.table_drag = None;
        self.table_settle = None;
        self.active_source_block = None;
        self.active_table_source = None;
        self.mermaid_active = None;
        self.mermaid_pan = None;
        self.is_selecting = false;
        self.link_press = None;
        self.pending_link_click = None;
        self.link_click_consumed = false;
        self.scrollbar_drag = None;
        self.clear_block_hover_state();

        if was_composing {
            self.marked_range = self.doc.composition_range();
            cx.emit(EditorEvent::DocumentChanged);
        }

        let Some((source, drop_items, summary)) = self.build_block_drag_payload(lead_block_ix)
        else {
            self.clear_active_block_drag_fields();
            return false;
        };

        window.focus(&self.focus_handle);
        if let Some(drag) = self.block_drag.as_mut() {
            drag.edit_revision = self.doc.edit_revision;
            drag.source = source;
            drag.drop_items = drop_items;
            drag.summary = summary;
            drag.activated = true;
        }
        true
    }

    /// 扣除已渲染双空槽高度后执行去抖命中测试，同步目标落点与双空槽动画目标。
    fn recompute_block_drag_target(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let Some((drag_doc_id, drag_rev, pointer, src_line_range)) =
            self.block_drag.as_ref().filter(|d| d.activated).map(|d| {
                (
                    d.doc_id,
                    d.edit_revision,
                    d.pointer,
                    d.source.line_range.clone(),
                )
            })
        else {
            return;
        };
        if !should_commit_block_drag(
            drag_doc_id,
            drag_rev,
            self.doc.id,
            self.doc.edit_revision,
            self.doc.is_loading_full,
            self.doc.view_mode,
        ) {
            self.clear_active_block_drag_fields();
            return;
        }

        let vp = self.scroll_handle.bounds();
        let offset_y = f32::from(self.scroll_handle.offset().y);
        let win_range = self.last_block_to_child.borrow().block_range();
        let visible_items = {
            let drag = self.block_drag.as_ref().expect("drag checked above");
            collect_visible_drop_items_bounds(&drag.drop_items, win_range, offset_y, |b| {
                self.bounds_for_block(b)
                    .map(|rect| (f32::from(rect.top()), f32::from(rect.bottom())))
            })
        };
        let rendered_gap = self.rendered_block_gap_anim.borrow().clone();
        let hit = {
            let drag = self.block_drag.as_ref().expect("drag checked above");
            hit_test_editor_block_drop(
                f32::from(pointer.x),
                f32::from(pointer.y),
                f32::from(vp.left()),
                f32::from(vp.right()),
                f32::from(vp.top()),
                f32::from(vp.bottom()),
                &visible_items,
                &drag.drop_items,
                &rendered_gap,
                &self.doc.buffer,
                |ins| {
                    preview_editor_block_move(
                        &self.doc.buffer,
                        &self.doc.blocks,
                        src_line_range.clone(),
                        ins,
                    )
                },
            )
        };

        self.block_drag_in_cancel_zone = hit.in_cancel_zone;
        let next_anchor = hit.target.map(|t| t.gap_before_block);
        let need_anim = if let Some(drag) = self.block_drag.as_mut() {
            drag.target = hit.target;
            drag.gap_anim.set_target(next_anchor)
        } else {
            false
        };
        if need_anim && let Some(win) = window {
            self.schedule_block_drag_frames(win, cx);
        }
    }

    /// 计算当前块拖动处于编辑区顶/底热区时的单帧垂直自动滚动增量。
    fn current_block_drag_autoscroll_delta(&self) -> f32 {
        let Some(drag) = self.block_drag.as_ref().filter(|d| d.activated) else {
            return 0.0;
        };
        let vp = self.scroll_handle.bounds();
        let max_scroll_y = f32::from(self.scroll_handle.max_offset().height).max(0.0);
        let scroll_offset_y = f32::from(self.scroll_handle.offset().y);
        compute_block_drag_autoscroll_delta(
            f32::from(drag.pointer.x),
            f32::from(drag.pointer.y),
            f32::from(vp.left()),
            f32::from(vp.right()),
            f32::from(vp.top()),
            f32::from(vp.bottom()),
            scroll_offset_y,
            max_scroll_y,
        )
    }

    /// 统一帧动画循环：推进边缘自动滚动 + 落点重算、双空槽总高守恒步进与落位高亮衰减。
    fn schedule_block_drag_frames(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.block_drag_frame_pending {
            return;
        }
        self.block_drag_frame_pending = true;
        cx.on_next_frame(window, |this, window, cx| {
            this.block_drag_frame_pending = false;
            if this.block_drag.is_none() && this.block_settle.is_none() {
                return;
            }
            let mut alive = false;

            // 1. 边缘自动滚动 + 落点重算（包含滚动停驻后的首帧补测）
            let delta = this.current_block_drag_autoscroll_delta();
            if delta.abs() >= 0.01 {
                this.set_pending_typewriter_center(false);
                let cur = this.scroll_handle.offset();
                let max_y = f32::from(this.scroll_handle.max_offset().height).max(0.0);
                let next_y = (f32::from(cur.y) + delta).clamp(-max_y, 0.0);
                this.scroll_handle.set_offset(point(cur.x, px(next_y)));
                this.recompute_block_drag_target(None, cx);
                this.block_drag_did_autoscroll = true;
                alive = true;
            } else if this.block_drag_did_autoscroll {
                this.block_drag_did_autoscroll = false;
                this.recompute_block_drag_target(None, cx);
            }

            // 2. 双空槽总高守恒步进
            if let Some(drag) = this.block_drag.as_mut()
                && drag.activated
                && drag.gap_anim.step()
            {
                alive = true;
            }

            // 3. 松手落位块缓出高亮衰减
            if let Some(mut settle) = this.block_settle {
                if settle.step() {
                    this.block_settle = Some(settle);
                    alive = true;
                } else {
                    this.block_settle = None;
                }
            }

            cx.notify();
            if alive {
                this.schedule_block_drag_frames(window, cx);
            }
        });
    }

    /// 响应全窗口/编辑器内鼠标移动：处理 4px 激活、落点重算与自动滚动排帧。
    pub fn handle_block_drag_move(
        &mut self,
        pointer: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(drag) = self.block_drag.as_mut() else {
            return false;
        };
        let need_activate = if drag.activated {
            false
        } else {
            let dx = f32::from(pointer.x - drag.press.x);
            let dy = f32::from(pointer.y - drag.press.y);
            (dx * dx + dy * dy).sqrt() >= BLOCK_DRAG_ACTIVATE_DISTANCE
        };
        drag.pointer = pointer;
        if need_activate && !self.activate_block_drag(window, cx) {
            cx.notify();
            return true;
        }
        if self.block_drag.as_ref().is_some_and(|d| d.activated) {
            self.recompute_block_drag_target(Some(window), cx);
            if self.current_block_drag_autoscroll_delta().abs() >= 0.01 {
                self.schedule_block_drag_frames(window, cx);
            }
            cx.notify();
        }
        true
    }

    /// 鼠标左键松开结束正文块拖动：轻点选块或校验并原子提交搬移。
    pub fn finish_block_drag(
        &mut self,
        pointer: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.block_drag.is_none() {
            return;
        }
        if let Some(drag) = self.block_drag.as_mut().filter(|d| d.activated) {
            drag.pointer = pointer;
            self.recompute_block_drag_target(None, cx);
        }
        let grabbed_ix = self.block_drag_grabbed_ix;
        let Some(drag) = self.block_drag.take() else {
            self.clear_active_block_drag_fields();
            cx.notify();
            return;
        };
        self.clear_active_block_drag_fields();

        if !drag.activated {
            let can_select = should_commit_block_drag(
                drag.doc_id,
                drag.edit_revision,
                self.doc.id,
                self.doc.edit_revision,
                self.doc.is_loading_full,
                self.doc.view_mode,
            );
            if can_select {
                let was_composing = self.commit_active_composition(false, cx);
                self.active_table_cell = None;
                self.active_source_block = None;
                self.active_table_source = None;
                self.mermaid_active = None;
                window.focus(&self.focus_handle);
                let tap_ix = grabbed_ix.unwrap_or(drag.source.block_range.start);
                if let Some(range) = resolve_block_tap_selection_range(&self.doc.blocks, tap_ix) {
                    self.doc.selection = zeroview_core::Selection::new(range.start, range.end);
                    self.doc.selection_reversed = false;
                }
                if was_composing {
                    self.emit_document_changed(false, cx);
                } else {
                    self.preferred_x = None;
                    self.sync_viewport_outline_with_cursor(cx);
                    cx.notify();
                }
            } else {
                cx.notify();
            }
            return;
        }

        if !should_commit_block_drag(
            drag.doc_id,
            drag.edit_revision,
            self.doc.id,
            self.doc.edit_revision,
            self.doc.is_loading_full,
            self.doc.view_mode,
        ) {
            cx.notify();
            return;
        }

        // 提交前同步落盘可能存在的活跃 IME 预编辑；若无预编辑则零修改不额外通知。
        let was_composing = self.commit_active_composition(false, cx);
        let mut committed = false;
        if let Some(target) = drag.target
            && let Some(outcome) = self.doc.move_editor_block_range(
                drag.source.line_range.clone(),
                target.insert_line,
                drag.source.from_selection,
            )
        {
            committed = true;
            if !drag.source.from_selection && self.doc.selection.is_collapsed() {
                let safe = clamp_offset_out_of_hidden_prefix(&self.doc, self.doc.cursor_byte());
                if safe != self.doc.cursor_byte() {
                    self.doc.set_cursor(safe, false);
                }
            }
            self.set_pending_typewriter_center(false);
            self.block_settle = Some(BlockSettle {
                doc_id: self.doc.id,
                block_start: outcome.new_block_start,
                block_end: outcome.new_block_end,
                glow: 1.0,
            });
            self.emit_document_changed(false, cx);
            window.focus(&self.focus_handle);
            self.schedule_block_drag_frames(window, cx);
        }

        if !committed {
            if was_composing {
                self.emit_document_changed(false, cx);
            } else {
                cx.notify();
            }
        }
    }

    /// 按 Esc 或右键取消当前进行中的正文块拖动并恢复原状。
    pub fn cancel_block_drag(&mut self, cx: &mut Context<Self>) -> bool {
        if self.block_drag.is_none() {
            return false;
        }
        self.clear_active_block_drag_fields();
        cx.notify();
        true
    }

    /// 构造内容块左侧 `48px` 槽区 `⋮⋮` 拖动手柄元素。
    fn render_block_drag_handle(
        &self,
        block_ix: usize,
        block: &MarkdownBlock,
        base_sz: f32,
        row_group: Option<&SharedString>,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let layout = block_handle_layout(block, base_sz, self.config.line_height);
        let active_handle_ix = self.active_block_drag_handle_ix();
        let is_dragging_this = active_handle_ix == Some(block_ix);
        let is_activated_this = self.has_active_block_drag() && active_handle_ix == Some(block_ix);
        let is_hovered_grip = self.hovered_grip_head == Some(block_ix);
        let always_visible =
            is_dragging_this || is_hovered_grip || self.hovered_drag_unit_head == Some(block_ix);

        let accent = self.theme.colors.accent.gpui();
        let accent_soft = self.theme.colors.accent_soft.gpui();
        let muted = self.theme.colors.text_muted.gpui();
        let dot_color = if is_activated_this {
            self.theme.colors.editor_bg.gpui()
        } else if is_hovered_grip || is_dragging_this {
            accent
        } else {
            muted
        };
        let grip_hover_bg = accent_soft.opacity(0.85);

        div()
            .id(("block-drag-grip", block_ix))
            .absolute()
            .left(px(layout.left))
            .top(px(layout.top))
            .w(px(layout.width))
            .h(px(layout.height))
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor(if is_activated_this {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .when(is_activated_this, |d| d.bg(accent))
            .when(
                !is_activated_this && (is_hovered_grip || is_dragging_this),
                |d| d.bg(grip_hover_bg),
            )
            .when(!always_visible, |d| {
                d.opacity(0.0)
                    .hover(move |s| s.opacity(1.0).bg(grip_hover_bg))
                    .when_some(row_group.cloned(), |d, grp| {
                        d.group_hover(grp, |s| s.opacity(1.0))
                    })
            })
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.handle_block_grip_hover(block_ix, *hovered, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.begin_block_drag(block_ix, ev.position, window, cx);
                }),
            )
            .child(build_block_grip_dots(dot_color))
            .into_any_element()
    }

    fn render_vertical_scrollbar(&self, cx: &Context<Self>) -> Option<gpui::AnyElement> {
        let geom = self.scrollbar_geometry()?;
        let dragging = self.scrollbar_drag.is_some();
        let muted = self.theme.colors.text_muted.gpui();
        let accent = self.theme.colors.accent.gpui();
        let track_bg = self.theme.colors.border_subtle.gpui().opacity(0.35);
        let thumb_color = if dragging {
            accent.opacity(0.85)
        } else {
            muted.opacity(0.45)
        };
        let thumb_hover_color = accent.opacity(0.78);

        Some(
            div()
                .id("editor-scrollbar")
                .group("ed-sb")
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(px(14.0))
                .cursor_default()
                .when(dragging, |d| d.bg(track_bg))
                .hover(move |s| s.bg(track_bg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.clear_block_drag_state();
                        if let Some(g) = this.scrollbar_geometry() {
                            let local_y = this.scrollbar_local_y(ev.position.y, &g);
                            let grab_offset = if g.contains_thumb_y(local_y) {
                                local_y - g.thumb_top
                            } else {
                                g.thumb_h * 0.5
                            };
                            this.apply_scrollbar_drag(ev.position.y, &g, grab_offset);
                            this.scrollbar_drag = Some(ScrollbarDrag {
                                grab_offset_in_thumb: grab_offset,
                            });
                            cx.notify();
                        }
                    }),
                )
                .child(
                    div()
                        .id("editor-scrollbar-thumb")
                        .absolute()
                        .top(px(geom.track_pad_y + geom.thumb_top))
                        .right(px(3.0))
                        .w(px(if dragging { 7.0 } else { 5.0 }))
                        .h(px(geom.thumb_h))
                        .rounded(px(4.0))
                        .bg(thumb_color)
                        .group_hover("ed-sb", move |s| s.w(px(7.0)).bg(thumb_hover_color)),
                )
                .into_any_element(),
        )
    }
}

/// 本帧已上屏块的实际内容与视口的关系（屏幕坐标）。
#[derive(Clone, Copy, Default)]
struct WindowCoverage {
    /// 实际内容顶部 - 视口顶部；>0 表示视口上方出现空白。
    top_slack: f32,
    /// 视口底部 - 实际内容底部；>0 表示视口下方出现空白。
    bot_slack: f32,
    /// 内容整体在视口之外（完全看不到任何内容）。
    outside: bool,
    /// 是否拿到了有效的实测几何。
    valid: bool,
}

/// 校验本帧已上屏块的实际内容是否盖住视口。
///
/// 高度模型只能估算未上屏的块，当实测高度与估算差得多时窗口会与真实布局脱节，
/// 靠这两个松弛量在下一帧拉宽预取区或直接贴回内容。
fn window_coverage(
    sb: &ScrollHandle,
    block_to_child: &WindowBlockMap,
    window: (usize, usize),
) -> WindowCoverage {
    let vp = sb.bounds();
    if f32::from(vp.size.height) <= 1.0 {
        return WindowCoverage::default();
    }
    let vp_top = f32::from(vp.top());
    let vp_bot = vp_top + f32::from(vp.size.height);
    let offset_y = f32::from(sb.offset().y);
    let child_count = sb.children_count();
    let mut min_top = f32::MAX;
    let mut max_bot = f32::MIN;
    let mut prev_child = usize::MAX;
    for block_ix in window.0..window.1 {
        let Some(child_ix) = block_to_child.get(block_ix) else {
            continue;
        };
        if child_ix >= child_count || child_ix == prev_child {
            continue;
        }
        prev_child = child_ix;
        let Some(item_b) = sb.bounds_for_item(child_ix) else {
            continue;
        };
        min_top = min_top.min(f32::from(item_b.top()));
        max_bot = max_bot.max(f32::from(item_b.bottom()));
    }
    if min_top == f32::MAX {
        return WindowCoverage::default();
    }
    let top_screen = min_top + offset_y;
    let bot_screen = max_bot + offset_y;
    WindowCoverage {
        top_slack: top_screen - vp_top,
        bot_slack: vp_bot - bot_screen,
        outside: top_screen > vp_bot || bot_screen < vp_top,
        valid: true,
    }
}

/// 已上屏内容整体落在视口之外（整屏空白）时，把最近的块贴回视口顶部。
fn snap_viewport_to_blocks(
    sb: &ScrollHandle,
    block_to_child: &WindowBlockMap,
    window: (usize, usize),
) -> bool {
    let vp = sb.bounds();
    if f32::from(vp.size.height) <= 1.0 {
        return false;
    }
    let vp_top = f32::from(vp.top());
    let vp_bot = vp_top + f32::from(vp.size.height);
    let offset = sb.offset();
    let offset_y = f32::from(offset.y);
    let child_count = sb.children_count();
    let mut prev_child = usize::MAX;
    let mut last_top: Option<f32> = None;
    for block_ix in window.0..window.1 {
        let Some(child_ix) = block_to_child.get(block_ix) else {
            continue;
        };
        if child_ix >= child_count || child_ix == prev_child {
            continue;
        }
        prev_child = child_ix;
        let Some(item_b) = sb.bounds_for_item(child_ix) else {
            continue;
        };
        let top_screen = f32::from(item_b.top()) + offset_y;
        let bot_screen = f32::from(item_b.bottom()) + offset_y;
        last_top = Some(top_screen);
        // 第一个与视口相交或位于视口下方的块
        if bot_screen > vp_top + 2.0 {
            sb.set_offset(point(offset.x, offset.y + px(vp_top - top_screen)));
            return true;
        }
    }
    // 全部在视口上方：把最后一个块的顶部贴到视口底部附近
    let cur = sb.offset();
    if let Some(top_screen) = last_top {
        sb.set_offset(point(cur.x, cur.y + px(vp_bot - top_screen - 24.0)));
        return true;
    }
    false
}

/// 用本帧实际布局高度修正虚拟滚动高度模型。
/// 只修正当前视口及其下方的块，避免视口上方高度变化引起画面跳动。
///
/// 注意：`ScrollHandle::bounds_for_item` 返回的是**内容坐标**（未叠加滚动偏移）。
fn measure_blocks(
    sb: &ScrollHandle,
    block_to_child: &WindowBlockMap,
    model: &Rc<RefCell<VirtualScrollModel>>,
    window: (usize, usize),
) -> bool {
    let vp = sb.bounds();
    if f32::from(vp.size.height) <= 1.0 {
        return false;
    }
    let vp_top = f32::from(vp.top());
    let offset_y = f32::from(sb.offset().y);
    let child_count = sb.children_count();
    let mut model = model.borrow_mut();
    let mut changed = false;
    let mut prev_child = usize::MAX;
    for block_ix in window.0..window.1 {
        let Some(child_ix) = block_to_child.get(block_ix) else {
            continue;
        };
        if child_ix >= child_count || child_ix == prev_child {
            continue;
        }
        prev_child = child_ix;
        let Some(item_b) = sb.bounds_for_item(child_ix) else {
            continue;
        };
        // 视口上方（可能是预取区）的块不参与修正
        if f32::from(item_b.top()) + offset_y < vp_top - 2.0 {
            continue;
        }
        if model.observe_height(block_ix, f32::from(item_b.size.height)) {
            changed = true;
        }
    }
    changed
}

/// Adjusts `scroll_handle` after layout prepaint so toggling between Source and
/// Live Preview mode lands at the exact matching line/block position.
fn apply_pending_mode_anchor(
    anchor: ModeSwitchAnchor,
    sb: &ScrollHandle,
    line_records: &[LineLayoutRecord],
    block_to_child: &WindowBlockMap,
) -> bool {
    let vp = sb.bounds();
    let vp_top = f32::from(vp.top());
    let max_scroll = f32::from(sb.max_offset().height);
    let cur_off = sb.offset();
    let cur_y = f32::from(cur_off.y);

    let block_unscrolled_y = |block_ix: usize, frac: f32| -> Option<f32> {
        let child_ix = block_to_child.get(block_ix)?;
        let item_b = sb.bounds_for_item(child_ix)?;
        Some(f32::from(item_b.top()) + frac * f32::from(item_b.size.height))
    };

    let desired_y = match anchor {
        ModeSwitchAnchor::Top => 0.0,
        ModeSwitchAnchor::Bottom => -max_scroll.max(0.0),
        ModeSwitchAnchor::CursorLine {
            line_idx,
            block_ix,
            rel_y,
            frac_in_block,
        } => {
            if let Some(rec) = line_records.iter().find(|r| r.line_index == line_idx) {
                let unscrolled_top = f32::from(rec.bounds.top()) - cur_y;
                resolve_anchor_scroll_offset(unscrolled_top, vp_top, rel_y, max_scroll)
            } else if let Some(unscrolled_top) = block_unscrolled_y(block_ix, frac_in_block) {
                resolve_anchor_scroll_offset(unscrolled_top, vp_top, rel_y, max_scroll)
            } else {
                cur_y
            }
        }
        ModeSwitchAnchor::ViewportTop {
            block_ix,
            frac_in_block,
            top_line_idx,
        } => {
            let line_unscrolled = top_line_idx.and_then(|(line_idx, frac_in_line)| {
                line_records
                    .iter()
                    .find(|r| r.line_index == line_idx)
                    .map(|rec| {
                        f32::from(rec.bounds.top()) - cur_y
                            + frac_in_line * f32::from(rec.bounds.size.height)
                    })
            });
            if let Some(unscrolled_top) =
                line_unscrolled.or_else(|| block_unscrolled_y(block_ix, frac_in_block))
            {
                resolve_anchor_scroll_offset(unscrolled_top, vp_top, 0.0, max_scroll)
            } else {
                cur_y
            }
        }
    };

    sb.set_offset(point(cur_off.x, px(desired_y)));
    (desired_y - cur_y).abs() > 0.5
}

/// 当 `copy_image_on_drop == false` 时，直接按拖入的本地图片路径构造 Markdown 图片引用片段（不复制任何文件）。
fn build_direct_drop_image_snippet(
    image_paths: &[PathBuf],
    doc_path: Option<&Path>,
) -> (Vec<String>, String) {
    let mut refs = Vec::with_capacity(image_paths.len());
    let mut snippet = String::new();
    for path in image_paths {
        let alt = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("image");
        let md_ref = format_image_ref(path, doc_path, alt);
        snippet.push_str(&md_ref);
        snippet.push('\n');
        refs.push(md_ref);
    }
    (refs, snippet)
}

/// 按图片浮点原始宽高比适配到 `max_w` × `max_h` 的容器（供本地与远程/`data:` 图片复用，纯计算无 I/O）。
fn fitted_image_box_f32(intrinsic: (f32, f32), max_w: f32, max_h: f32) -> Option<(f32, f32)> {
    let (iw, ih) = intrinsic;
    if !iw.is_finite() || !ih.is_finite() || iw <= 0.0 || ih <= 0.0 {
        return None;
    }
    let safe_max_w = max_w.max(80.0);
    let safe_max_h = max_h.max(40.0);
    let mut w = iw.min(safe_max_w);
    let mut h = w * ih / iw;
    if h > safe_max_h {
        h = safe_max_h;
        w = h * iw / ih;
    }
    Some((w.max(1.0), h.max(1.0)))
}

/// 按图片原始宽高比适配到 `max_w` × `max_h` 的容器，返回显式宽高（纯计算，无磁盘 I/O）。
/// 只给上限时 GPUI 会按自然尺寸占位高度，缩放后出现大片留白。
fn fitted_image_box(
    intrinsic: Option<(u32, u32)>,
    max_w: f32,
    max_h: f32,
) -> (Option<f32>, Option<f32>) {
    let Some((iw, ih)) = intrinsic else {
        return (None, None);
    };
    match fitted_image_box_f32((iw as f32, ih as f32), max_w, max_h) {
        Some((w, h)) => (Some(w), Some(h)),
        None => (None, None),
    }
}

/// 计算当前块拖动会话应保持高亮/可见的唯一左槽手柄下标（优先保留实际按下的手柄下标）。
fn resolve_active_block_drag_handle_ix(
    source_start: Option<usize>,
    grabbed_ix: Option<usize>,
) -> Option<usize> {
    source_start.map(|start| grabbed_ix.unwrap_or(start))
}

/// 块左侧 `⋮⋮` 手柄挂载门禁参数包。
#[derive(Clone, Copy)]
struct BlockHandleGate {
    view_mode: ViewMode,
    is_loading_full: bool,
    has_table_drag: bool,
    has_scrollbar_drag: bool,
    is_selecting: bool,
    has_active_table_source: bool,
    mermaid_pan_active: bool,
    active_source_block: Option<usize>,
    active_drag_head: Option<usize>,
}

/// 判断指定块下标是否允许挂载左槽 `⋮⋮` 手柄（仅在实时预览、非加载、无冲突交互且为语义块首块时允许）。
fn block_drag_handle_allowed(
    blocks: &[MarkdownBlock],
    block_ix: usize,
    gate: BlockHandleGate,
) -> bool {
    if gate.view_mode != ViewMode::LivePreview
        || gate.is_loading_full
        || gate.has_table_drag
        || gate.has_scrollbar_drag
        || gate.is_selecting
        || gate.has_active_table_source
        || gate.mermaid_pan_active
    {
        return false;
    }
    if let Some(head) = gate.active_drag_head
        && head != block_ix
    {
        return false;
    }
    let Some(block) = blocks.get(block_ix) else {
        return false;
    };
    if matches!(block.kind, BlockKind::Table { .. }) && gate.active_source_block == Some(block_ix) {
        return false;
    }
    editor_drag_unit_at_block(blocks, block_ix).is_some_and(|u| u.block_range.start == block_ix)
}

/// 计算轻点左槽手柄（移动未达激活阈值）时应选中的完整语义块字节区间。
fn resolve_block_tap_selection_range(
    blocks: &[MarkdownBlock],
    grabbed_ix: usize,
) -> Option<Range<usize>> {
    let unit = editor_drag_unit_at_block(blocks, grabbed_ix)?;
    let start = blocks.get(unit.block_range.start)?.range.start;
    let end = blocks.get(unit.block_range.end.checked_sub(1)?)?.range.end;
    Some(start..end.max(start))
}

/// 查询并记录渲染窗口锚点 `anchor_ix` 处实际推入布局的 `(closing_h, opening_h)`（仅高度 `> 0.1` 的可见槽位），
/// 保证 `rendered_block_gap_anim` 与真实渲染到 `scroll_children` 中的空槽严格一致。
fn visible_gap_slots_at(
    frame_gap_anim: &BlockGapAnim,
    anchor_ix: usize,
    pushed_gap_anim: &mut BlockGapAnim,
) -> (Option<f32>, Option<f32>) {
    let (closing_h, opening_h) = frame_gap_anim.slots_at(anchor_ix);
    let closing = closing_h.filter(|&h| h > 0.1);
    let opening = opening_h.filter(|&h| h > 0.1);
    if let Some(ch) = closing {
        pushed_gap_anim.closing = Some((anchor_ix, ch));
    }
    if let Some(oh) = opening {
        pushed_gap_anim.opening = Some((anchor_ix, oh));
    }
    (closing, opening)
}

/// 按渲染窗口 `win_range` 在 O(log N + K) 内收集可视投放单元的屏幕纵坐标快照。
fn collect_visible_drop_items_bounds(
    drop_items: &[zeroview_core::EditorDropItem],
    win_range: Range<usize>,
    offset_y: f32,
    block_y_band: impl Fn(usize) -> Option<(f32, f32)>,
) -> Vec<VisibleDropItemGeometry> {
    if drop_items.is_empty() || win_range.start >= win_range.end {
        return Vec::new();
    }
    let first_item = drop_items.partition_point(|it| it.block_range.end <= win_range.start);
    let mut out = Vec::with_capacity(
        win_range
            .len()
            .min(drop_items.len().saturating_sub(first_item)),
    );
    for (item_ix, item) in drop_items.iter().enumerate().skip(first_item) {
        if item.block_range.start >= win_range.end {
            break;
        }
        let lo = item.block_range.start.max(win_range.start);
        let hi = item.block_range.end.min(win_range.end);
        let mut min_top = f32::MAX;
        let mut max_bot = f32::MIN;
        for b in lo..hi {
            if let Some((top, bottom)) = block_y_band(b) {
                min_top = min_top.min(top + offset_y);
                max_bot = max_bot.max(bottom + offset_y);
            }
        }
        if min_top <= max_bot {
            out.push(VisibleDropItemGeometry {
                item_ix,
                block_start: item.block_range.start,
                screen_top: min_top,
                screen_bottom: max_bot,
            });
        }
    }
    out
}

/// 渲染窗口内单个块的左槽句柄、悬停范围预览、拖动淡化及松手高亮装饰参数。
struct BlockRowDecoration<'a> {
    row_group: Option<SharedString>,
    left_handle: Option<gpui::AnyElement>,
    hover_preview: bool,
    drag_source: bool,
    settle_glow: f32,
    colors: &'a zeroview_theme::ThemeColors,
}

/// 将单个块居中包裹在全宽 flex 行容器内，先解析正文栏宽再测量软换行高度，避免 flex-column 高度偏小。
///
/// 水平留白 `.px(px(48.0))` 设在最外层全宽行容器（而非 `editor-scroll`）上，确保行级 `GroupHitboxes`
/// 覆盖整行 `[0, vp_w]`（包含左侧 `48px` 槽区、`Hx` 徽标与 `8px` 过渡间隙），在任意窗宽下悬停不闪烁；
/// 栏宽用显式像素而不靠 `max-width`：GPUI/Taffy 在“宽度受限 + 内容很高”时测量阶段与排布阶段会给出
/// 不一致的高度，展开后表现为块下方多出一大片空白。
fn wrap_scroll_block(
    max_w: f32,
    deco: BlockRowDecoration<'_>,
    content: gpui::AnyElement,
) -> gpui::AnyElement {
    let accent = deco.colors.accent.gpui();
    let accent_soft = deco.colors.accent_soft.gpui();
    let accent_bar_overlay = |bg_alpha: f32, border_alpha: f32, bar_alpha: f32| {
        div()
            .absolute()
            .left(px(-5.0))
            .right(px(-4.0))
            .top_0()
            .bottom_0()
            .rounded(px(4.0))
            .bg(accent_soft.opacity(bg_alpha))
            .when(border_alpha > 0.0, |d| {
                d.border_1().border_color(accent.opacity(border_alpha))
            })
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(2.0))
                    .bottom(px(2.0))
                    .w(px(2.5))
                    .rounded_full()
                    .bg(accent.opacity(bar_alpha)),
            )
            .into_any_element()
    };
    let overlay = if deco.drag_source {
        Some(
            div()
                .absolute()
                .left(px(-4.0))
                .right(px(-4.0))
                .top_0()
                .bottom_0()
                .rounded(px(4.0))
                .bg(accent_soft.opacity(0.22))
                .border_1()
                .border_color(accent.opacity(0.38))
                .into_any_element(),
        )
    } else if deco.hover_preview {
        Some(accent_bar_overlay(0.30, 0.0, 0.85))
    } else if deco.settle_glow > 0.0 {
        let g = deco.settle_glow.clamp(0.0, 1.0);
        Some(accent_bar_overlay(0.48 * g, 0.40 * g, 0.85 * g))
    } else {
        None
    };

    let body = if deco.drag_source {
        div()
            .w_full()
            .min_w_0()
            .opacity(0.35)
            .child(content)
            .into_any_element()
    } else {
        content
    };

    div()
        .w_full()
        .px(px(48.0))
        .flex_shrink_0()
        .flex()
        .flex_row()
        .justify_center()
        .when_some(deco.row_group, |d, grp| d.group(grp))
        .child(
            div()
                .relative()
                .w(px(max_w.max(160.0)))
                .flex_shrink_0()
                .min_w_0()
                .flex()
                .flex_col()
                .children(overlay)
                .child(body)
                .when_some(deco.left_handle, |d, handle| d.child(handle)),
        )
        .into_any_element()
}

impl Render for MarkdownEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prev_cursor_band = if matches!(
            self.pending_scroll,
            Some(PendingScroll::EnsureBlockVisible(_))
        ) {
            self.current_cursor_line_band()
        } else {
            None
        };
        self.line_records.borrow_mut().clear();

        // 字数统计按文档体积分层策略刷新：
        // - 小文档（<128KB）直接节流同步计算；
        // - 大文档（>=128KB）拷贝 O(1) Rope 快照到后台计算池异步统计，零输入卡顿。
        if self.doc.stats_are_stale() {
            if self.doc.should_compute_stats_async() {
                if let Some((rev, rope)) = self.doc.prepare_async_stats()
                    && self.stats_in_flight_rev != Some(rev)
                {
                    self.stats_in_flight_rev = Some(rev);
                    cx.spawn(async move |this, cx| {
                        Timer::after(Duration::from_millis(120)).await;
                        let still_latest = this
                            .read_with(cx, |this, _| this.doc.edit_revision == rev)
                            .unwrap_or(false);
                        if !still_latest {
                            let _ = this.update(cx, |this, cx| {
                                if this.stats_in_flight_rev == Some(rev) {
                                    this.stats_in_flight_rev = None;
                                }
                                if this.doc.stats_are_stale() {
                                    cx.notify();
                                }
                            });
                            return;
                        }
                        let stats = crate::io_pool::run_compute(move || {
                            zeroview_core::compute_stats_rope(&rope)
                        })
                        .await;
                        let _ = this.update(cx, |this, cx| {
                            if this.stats_in_flight_rev == Some(rev) {
                                this.stats_in_flight_rev = None;
                            }
                            let applied = this.doc.apply_async_stats(rev, stats);
                            if applied || this.doc.stats_are_stale() {
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
            } else {
                self.doc.refresh_stats_if_due(false);
                if self.doc.stats_are_stale() {
                    cx.on_next_frame(window, |this, _window, cx| {
                        if this.doc.stats_are_stale() {
                            cx.notify();
                        }
                    });
                }
            }
        }

        let active_block = self.doc.active_block_index();
        let base_sz = self.base_font_size();
        let max_w = self.config.content_max_width.clamp(560.0, 1400.0);
        let (top_pad_px, bottom_pad_px) = self.typewriter_padding();
        let typewriter_pad = px(top_pad_px);
        let bottom_pad = px(bottom_pad_px);

        // 虚拟滚动：只构建视口（加预取缓冲区）内的块，其余用占位高度撑开滚动条。
        let estimate_w = self.effective_content_width(max_w);
        self.sync_virtual_layout(estimate_w, base_sz, f32::from(typewriter_pad));
        let vp = self.scroll_handle.bounds();
        let real_vp_h = f32::from(vp.size.height);
        let vp_h = if real_vp_h > 1.0 { real_vp_h } else { 1200.0 };
        let cur_off = self.scroll_handle.offset();
        let mut scrolled = (-f32::from(cur_off.y)).max(0.0);
        // 高度模型是滚动位置的唯一依据：实测内容可能比模型更高，使 gpui 允许的偏移越过模型范围，
        // 此时窗口会整屏落到已渲染内容之外（空白）。按模型截断并写回，让两者始终一致。
        //
        // 例外：视口顶部仍落在模型内容之内时，窗口已覆盖到文档末尾（底部 spacer 为 0），
        // 所有块都已按实测高度渲染，无需截断。若一律截到模型末尾，模型略小于实测的累积误差
        // 会让最后几个块永远滚不到（表现为末尾内容缺失）。
        if real_vp_h > 1.0 {
            let model_h = self.vlayout.borrow().content_height();
            let model_max = (model_h + f32::from(bottom_pad) - vp_h).max(0.0);
            if scrolled > model_max + 1.0 && scrolled > model_h {
                scrolled = model_max;
                self.scroll_handle
                    .set_offset(point(cur_off.x, px(-model_max)));
            }
        }
        // 预取区：基础值 + 实测几何不足时自适应加大的补偿量（见窗口覆盖校验）。
        // 大纲/跳转与跨屏光标追踪请求先按高度模型的估算值把滚动位置推到目标块，
        // 保证目标块本帧立刻进入渲染窗口，避免 `window_range` 滞后而被误拉回旧窗口。
        let mut prescrolled_ensure_visible = false;
        match self.pending_scroll {
            Some(PendingScroll::TopOfBlock(block_ix)) if block_ix < self.doc.blocks.len() => {
                let target = self.vlayout.borrow().top_of(block_ix).max(0.0);
                if (target - scrolled).abs() > 0.5 {
                    self.scroll_handle.set_offset(point(cur_off.x, px(-target)));
                    scrolled = target;
                    self.last_scroll_spy_y.set(target);
                }
            }
            Some(PendingScroll::EnsureBlockVisible(block_ix))
                if block_ix < self.doc.blocks.len() =>
            {
                let (block_top, block_h, model_max) = {
                    let model = self.vlayout.borrow();
                    let top = model.top_of(block_ix);
                    let h = model.height_of(block_ix);
                    let max_s = (model.content_height() + f32::from(bottom_pad) - vp_h).max(0.0);
                    (top, h, max_s)
                };
                if let Some(target) = compute_ensure_visible_prescroll(
                    scrolled,
                    vp_h,
                    block_top,
                    block_h,
                    model_max,
                    self.config.typewriter_mode,
                ) {
                    self.scroll_handle.set_offset(point(cur_off.x, px(-target)));
                    scrolled = target;
                    self.last_scroll_spy_y.set(target);
                    prescrolled_ensure_visible = true;
                }
            }
            _ => {}
        }
        // Scroll Spy：滚动偏移变化超过 1px 时根据视口顶部 24px 处所在块推算大纲焦点
        if (scrolled - self.last_scroll_spy_y.get()).abs() > 1.0 {
            self.last_scroll_spy_y.set(scrolled);
            let probe_y = scrolled + 24.0;
            let top_block_ix = self.vlayout.borrow().block_window(probe_y, probe_y).0;
            let top_idx = self.doc.blocks.get(top_block_ix).and_then(|block| {
                zeroview_core::active_outline_index(&self.doc.outline, block.range.start)
            });
            let gpui_max = f32::from(self.scroll_handle.max_offset().height);
            let model_max =
                (self.vlayout.borrow().content_height() + f32::from(bottom_pad) - vp_h).max(0.0);
            let effective_max = if gpui_max > 1.0 { gpui_max } else { model_max };
            let at_bottom = effective_max > 1.0 && scrolled >= effective_max - 2.0;
            let next_idx =
                resolve_scroll_spy_outline_idx(top_idx, self.doc.active_outline(), at_bottom);
            if next_idx != self.viewport_active_outline_idx {
                self.viewport_active_outline_idx = next_idx;
                cx.emit(EditorEvent::OutlineFocusChanged(next_idx));
            }
        }
        let cover = self.vscroll_cover.get();
        let base_overscan = (vp_h * 0.75).max(360.0);
        let overscan_top = base_overscan + cover.0;
        let overscan_bottom = base_overscan + cover.1;
        let (win_first, win_last) = self.vlayout.borrow().block_window(
            (scrolled - overscan_top).max(0.0),
            scrolled + vp_h + overscan_bottom,
        );
        let (top_spacer_h, bottom_spacer_h) = {
            let model = self.vlayout.borrow();
            let top = model.top_of(win_first);
            let bottom = (model.content_height() - model.top_of(win_last)).max(0.0);
            (top, bottom)
        };
        let mut scroll_children: Vec<gpui::AnyElement> =
            Vec::with_capacity(win_last.saturating_sub(win_first) + 2);
        if top_spacer_h > 0.5 {
            scroll_children.push(
                div()
                    .w_full()
                    .h(px(top_spacer_h))
                    .flex_shrink_0()
                    .into_any_element(),
            );
        }

        {
            let mut btc = self.last_block_to_child.borrow_mut();
            btc.reset(win_first, win_last.saturating_sub(win_first));
        }
        // 若文档已被查找替换等绕过 emit_document_changed 的路径改写或切换模式/加载态，渲染前先清理过期拖动，绝不按旧块下标绘制。
        self.clear_stale_block_drag();
        let block_drag_active = self.block_drag.as_ref().is_some_and(|d| d.activated);
        let frame_gap_anim = if block_drag_active {
            self.block_drag
                .as_ref()
                .map(|d| d.gap_anim.clone())
                .unwrap_or_default()
        } else {
            BlockGapAnim::default()
        };
        let drag_source_range = self
            .block_drag
            .as_ref()
            .filter(|d| d.activated)
            .map(|d| d.source.block_range.clone());
        let handle_gate = BlockHandleGate {
            view_mode: self.doc.view_mode,
            is_loading_full: self.doc.is_loading_full,
            has_table_drag: self.table_drag.is_some(),
            has_scrollbar_drag: self.scrollbar_drag.is_some(),
            is_selecting: self.is_selecting,
            has_active_table_source: self.active_table_source.is_some(),
            mermaid_pan_active: self.mermaid_pan.is_some(),
            active_source_block: self.active_source_block,
            active_drag_head: self.active_block_drag_handle_ix(),
        };
        let mut pushed_gap_anim = BlockGapAnim::default();
        let push_gap_slots_at = |anchor_ix: usize,
                                 children: &mut Vec<gpui::AnyElement>,
                                 pushed: &mut BlockGapAnim| {
            if !block_drag_active {
                return;
            }
            let (closing_h, opening_h) = visible_gap_slots_at(&frame_gap_anim, anchor_ix, pushed);
            if let Some(ch) = closing_h {
                children.push(render_block_drag_gap_slot(
                    estimate_w,
                    ch,
                    false,
                    &self.theme.colors,
                ));
            }
            if let Some(oh) = opening_h {
                children.push(render_block_drag_gap_slot(
                    estimate_w,
                    oh,
                    true,
                    &self.theme.colors,
                ));
            }
        };

        let mut table_card_child_ix: Option<usize> = None;
        let mut pending = RenderPendingJobs::default();
        for ix in win_first..win_last {
            let Some(block) = self.doc.blocks.get(ix) else {
                break;
            };
            if let Some(src) = self.active_table_source {
                if block.line_range.end > src.start_line && block.line_range.start < src.end_line {
                    let child_ix = *table_card_child_ix.get_or_insert_with(|| {
                        let c_ix = scroll_children.len();
                        let card = self.render_table_source_card(
                            src.start_line,
                            src.end_line,
                            base_sz,
                            cx,
                        );
                        scroll_children.push(wrap_scroll_block(
                            estimate_w,
                            BlockRowDecoration {
                                row_group: None,
                                left_handle: None,
                                hover_preview: false,
                                drag_source: false,
                                settle_glow: 0.0,
                                colors: &self.theme.colors,
                            },
                            card,
                        ));
                        c_ix
                    });
                    self.last_block_to_child.borrow_mut().set(ix, child_ix);
                    continue;
                }
            }
            push_gap_slots_at(ix, &mut scroll_children, &mut pushed_gap_anim);
            self.last_block_to_child
                .borrow_mut()
                .set(ix, scroll_children.len());
            let row_group = (self.doc.view_mode == ViewMode::LivePreview).then(|| {
                if matches!(block.kind, BlockKind::Heading { .. }) {
                    SharedString::from(format!("heading-row-{}", block.line_range.start))
                } else {
                    SharedString::from(format!("block-row-{ix}"))
                }
            });
            let left_handle = block_drag_handle_allowed(&self.doc.blocks, ix, handle_gate)
                .then(|| self.render_block_drag_handle(ix, block, base_sz, row_group.as_ref(), cx));
            let is_drag_source = drag_source_range.as_ref().is_some_and(|r| r.contains(&ix));
            let is_hover_preview = !is_drag_source
                && !block_drag_active
                && self
                    .hovered_grip_range
                    .as_ref()
                    .is_some_and(|r| r.contains(&ix));
            let settle_glow = self
                .block_settle
                .filter(|s| s.doc_id == self.doc.id && ix >= s.block_start && ix < s.block_end)
                .map(|s| s.glow)
                .unwrap_or(0.0);
            let block_el = self.render_block(ix, block, active_block, &mut pending, window, cx);
            scroll_children.push(wrap_scroll_block(
                estimate_w,
                BlockRowDecoration {
                    row_group,
                    left_handle,
                    hover_preview: is_hover_preview,
                    drag_source: is_drag_source,
                    settle_glow,
                    colors: &self.theme.colors,
                },
                block_el,
            ));
        }
        if win_last == self.doc.blocks.len() {
            push_gap_slots_at(
                self.doc.blocks.len(),
                &mut scroll_children,
                &mut pushed_gap_anim,
            );
        }
        spawn_image_probes(pending.probes, cx);
        if !pending.remote_images.is_empty() {
            spawn_remote_image_loads(pending.remote_images, cx);
        }
        spawn_highlight_jobs(pending.highlights, cx);
        spawn_mermaid_renders(pending.mermaid, cx);
        {
            // 未上屏块的高度占位 + 底部留白
            let tail = bottom_spacer_h + f32::from(bottom_pad);
            scroll_children.push(
                div()
                    .w_full()
                    .h(px(tail))
                    .flex_shrink_0()
                    .into_any_element(),
            );
        }

        let mut ensure_visible_jumped_out = false;
        if let Some(pending) = self.pending_scroll.take() {
            match pending {
                PendingScroll::TopOfBlock(block_ix) => {
                    // 用本帧的真实布局几何贴顶（scroll_to_top_of_item 在 prepaint 阶段生效），
                    // 上一帧的 bounds/高度估算会让跳转落点偏移。
                    match self.last_block_to_child.borrow().get(block_ix) {
                        Some(child_ix) => {
                            self.scroll_handle.scroll_to_top_of_item(child_ix);
                        }
                        None => self.scroll_block_to_top(block_ix),
                    }
                }
                PendingScroll::EnsureBlockVisible(block_ix) => {
                    // 若前面已按高度模型跨屏预滚动，避免用上一帧残留的 `bounds_for_item` 覆盖新偏移。
                    if !prescrolled_ensure_visible {
                        let before_y = f32::from(self.scroll_handle.offset().y);
                        self.ensure_block_or_cursor_visible(block_ix, prev_cursor_band);
                        let after_y = f32::from(self.scroll_handle.offset().y);
                        if (after_y - before_y).abs() > 0.5
                            && self.last_block_to_child.borrow().get(block_ix).is_none()
                        {
                            ensure_visible_jumped_out = true;
                        }
                    }
                }
            }
        } else if let Some(anchor) = self.pending_mode_anchor.get() {
            match anchor {
                ModeSwitchAnchor::Top => {
                    self.pending_mode_anchor.set(None);
                    let cur_x = self.scroll_handle.offset().x;
                    self.scroll_handle.set_offset(point(cur_x, px(0.0)));
                }
                ModeSwitchAnchor::Bottom => {
                    self.pending_mode_anchor.set(None);
                    self.scroll_handle.scroll_to_bottom();
                }
                ModeSwitchAnchor::ViewportTop { block_ix, .. } => {
                    self.scroll_block_to_top(block_ix);
                }
                ModeSwitchAnchor::CursorLine { block_ix, .. } => {
                    self.ensure_block_or_cursor_visible(block_ix, None);
                }
            }
        }

        let cur_metrics = ScrollbarGeometry::snapshot_of(&self.scroll_handle);
        self.rendered_scroll_metrics.set(cur_metrics);

        let sb_for_sync = self.scroll_handle.clone();
        let metrics_ref = self.rendered_scroll_metrics.clone();
        let mode_anchor_ref = self.pending_mode_anchor.clone();
        let typewriter_enabled = self.config.typewriter_mode;
        let pending_typewriter_center_ref = self.pending_typewriter_center.clone();
        let typewriter_mount_retries_ref = self.typewriter_mount_retries.clone();
        let last_scroll_spy_y_ref = self.last_scroll_spy_y.clone();
        let cur_line = self.doc.cursor_line();
        let cur_byte = self.doc.cursor_byte();
        let cur_block_ix = active_block;
        let line_records_ref = self.line_records.clone();
        let block_to_child_ref = self.last_block_to_child.clone();
        let vlayout_ref = self.vlayout.clone();
        let vscroll_cover_ref = self.vscroll_cover.clone();
        let window_range = (win_first, win_last);
        let blocks_total = self.doc.blocks.len();
        let observe_heights = self.active_table_source.is_none() && !block_drag_active;
        let rendered_gap_anim_ref = self.rendered_block_gap_anim.clone();
        let self_entity = cx.entity().downgrade();
        let scrollbar_el = self.render_vertical_scrollbar(cx);

        let loading_banner = if self.doc.is_loading_full {
            let size_mb = self
                .doc
                .loading_total_bytes
                .map(|b| format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)))
                .unwrap_or_else(|| "大文件".to_string());
            Some(
                div()
                    .absolute()
                    .top(px(10.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px_3p5()
                            .py_1p5()
                            .rounded(px(999.0))
                            .bg(self.theme.colors.popup_bg.gpui())
                            .border_1()
                            .border_color(self.theme.colors.accent.gpui())
                            .shadow_md()
                            .text_xs()
                            .text_color(self.theme.colors.text_primary.gpui())
                            .child(format!(
                                "首屏极速预览中（文件共 {size_mb}），正在后台加载全文并构建完整索引..."
                            )),
                    ),
            )
        } else {
            None
        };

        div()
            .id("editor-root")
            .key_context("Editor")
            .track_focus(&self.focus_handle(cx))
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .relative()
            .bg(self.theme.colors.editor_bg.gpui())
            .cursor(if block_drag_active {
                CursorStyle::ClosedHand
            } else if self.link_cursor_active {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            })
            .on_action(cx.listener(Self::on_left))
            .on_action(cx.listener(Self::on_right))
            .on_action(cx.listener(Self::on_up))
            .on_action(cx.listener(Self::on_down))
            .on_action(cx.listener(Self::on_select_left))
            .on_action(cx.listener(Self::on_select_right))
            .on_action(cx.listener(Self::on_select_up))
            .on_action(cx.listener(Self::on_select_down))
            .on_action(cx.listener(Self::on_home))
            .on_action(cx.listener(Self::on_end))
            .on_action(cx.listener(Self::on_select_home))
            .on_action(cx.listener(Self::on_select_end))
            .on_action(cx.listener(Self::on_word_left))
            .on_action(cx.listener(Self::on_word_right))
            .on_action(cx.listener(Self::on_select_word_left))
            .on_action(cx.listener(Self::on_select_word_right))
            .on_action(cx.listener(Self::on_doc_start))
            .on_action(cx.listener(Self::on_doc_end))
            .on_action(cx.listener(Self::on_select_doc_start))
            .on_action(cx.listener(Self::on_select_doc_end))
            .on_action(cx.listener(Self::on_page_up))
            .on_action(cx.listener(Self::on_page_down))
            .on_action(cx.listener(Self::on_select_page_up))
            .on_action(cx.listener(Self::on_select_page_down))
            .on_action(cx.listener(Self::on_select_all))
            .on_action(cx.listener(Self::on_backspace))
            .on_action(cx.listener(Self::on_delete))
            .on_action(cx.listener(Self::on_delete_word_backward))
            .on_action(cx.listener(Self::on_delete_to_line_start))
            .on_action(cx.listener(Self::on_enter))
            .on_action(cx.listener(Self::on_soft_break))
            .on_action(cx.listener(Self::on_tab))
            .on_action(cx.listener(Self::on_shift_tab))
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_redo))
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_copy_plain))
            .on_action(cx.listener(Self::on_copy_html))
            .on_action(cx.listener(Self::on_cut))
            .on_action(cx.listener(Self::on_paste))
            .on_action(cx.listener(Self::on_paste_plain))
            .on_action(cx.listener(Self::on_bold))
            .on_action(cx.listener(Self::on_italic))
            .on_action(cx.listener(Self::on_inline_code))
            .on_action(cx.listener(Self::on_strike))
            .on_action(cx.listener(Self::on_highlight))
            .on_action(cx.listener(Self::on_insert_link))
            .on_action(cx.listener(Self::on_heading_1))
            .on_action(cx.listener(Self::on_heading_2))
            .on_action(cx.listener(Self::on_heading_3))
            .on_action(cx.listener(Self::on_heading_4))
            .on_action(cx.listener(Self::on_heading_5))
            .on_action(cx.listener(Self::on_heading_6))
            .on_action(cx.listener(Self::on_paragraph))
            .on_action(cx.listener(Self::on_blockquote))
            .on_action(cx.listener(Self::on_bullet_list))
            .on_action(cx.listener(Self::on_ordered_list))
            .on_action(cx.listener(Self::on_task_list))
            .on_action(cx.listener(Self::on_code_block))
            .on_action(cx.listener(Self::on_math_block))
            .on_action(cx.listener(Self::on_insert_table))
            .on_action(cx.listener(Self::on_insert_hr))
            .on_action(cx.listener(Self::on_char_palette))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_click))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up_out))
            .on_drop::<ExternalPaths>(cx.listener(Self::on_drop_paths))
            .child(
                div()
                    .on_children_prepainted(move |_, window, _| {
                        *rendered_gap_anim_ref.borrow_mut() = pushed_gap_anim.clone();
                        let anchor_moved = mode_anchor_ref.take().is_some_and(|anchor| {
                            let records = line_records_ref.borrow();
                            let btc = block_to_child_ref.borrow();
                            apply_pending_mode_anchor(anchor, &sb_for_sync, &records, &btc)
                        });
                        let heights_changed = if observe_heights {
                            let btc = block_to_child_ref.borrow();
                            measure_blocks(&sb_for_sync, &btc, &vlayout_ref, window_range)
                        } else {
                            false
                        };
                        // 帧末布局就绪后执行打字机精准像素居中（优先取软换行后的视觉行边界，未命中行记录时回退块边界）。
                        let (typewriter_moved, awaiting_typewriter_mount) = if !anchor_moved
                            && typewriter_enabled
                            && pending_typewriter_center_ref.get()
                        {
                            let offset = sb_for_sync.offset();
                            let offset_y = f32::from(offset.y);
                            let target_band: Option<(f32, f32)> = {
                                let records = line_records_ref.borrow();
                                records
                                    .iter()
                                    .find(|r| r.line_index == cur_line)
                                    .map(|rec| {
                                        let disp = rec.projected.buffer_to_display(cur_byte);
                                        if let Some(pt) = wrapped_lines_position_for_index(
                                            &rec.wrapped_lines,
                                            disp,
                                            rec.line_height,
                                        ) {
                                            let top = f32::from(rec.bounds.top() + pt.y);
                                            return (top, top + f32::from(rec.line_height));
                                        }
                                        (
                                            f32::from(rec.bounds.top()),
                                            f32::from(rec.bounds.bottom()),
                                        )
                                    })
                            }
                            .or_else(|| {
                                // `bounds_for_item` 返回未叠加滚动偏移的窗口坐标（已含 `vp.top()`），叠加 `offset_y` 即为屏幕坐标。
                                let block_ix = cur_block_ix?;
                                let child_ix = block_to_child_ref.borrow().get(block_ix)?;
                                let item_b = sb_for_sync.bounds_for_item(child_ix)?;
                                Some((
                                    f32::from(item_b.top()) + offset_y,
                                    f32::from(item_b.bottom()) + offset_y,
                                ))
                            });

                            if let Some((line_top, line_bot)) = target_band {
                                pending_typewriter_center_ref.set(false);
                                typewriter_mount_retries_ref.set(0);
                                let vp = sb_for_sync.bounds();
                                let max_scroll = f32::from(sb_for_sync.max_offset().height);
                                if let Some(next_y) = compute_typewriter_scroll_offset(
                                    offset_y,
                                    line_top,
                                    line_bot,
                                    f32::from(vp.top()),
                                    f32::from(vp.size.height),
                                    max_scroll,
                                ) {
                                    sb_for_sync.set_offset(point(offset.x, px(next_y)));
                                    last_scroll_spy_y_ref.set((-next_y).max(0.0));
                                    (true, false)
                                } else {
                                    (false, false)
                                }
                            } else {
                                // 若目标块已在本帧渲染窗口内仍无几何（或无有效块 / 超过重试上限），清空标志防止死循环；
                                // 若超大文档跨屏跳转首帧块尚未挂载，则保留标志待下一帧挂载完毕再居中。
                                let block_in_window = match cur_block_ix {
                                    Some(ix) if ix < blocks_total => {
                                        ix >= window_range.0 && ix < window_range.1
                                    }
                                    _ => true,
                                };
                                let retries = typewriter_mount_retries_ref.get();
                                if block_in_window || retries >= 2 {
                                    pending_typewriter_center_ref.set(false);
                                    typewriter_mount_retries_ref.set(0);
                                    (false, false)
                                } else {
                                    typewriter_mount_retries_ref.set(retries + 1);
                                    (false, true)
                                }
                            }
                        } else {
                            (false, false)
                        };
                        // 实测几何校验：预取区不够就下一帧拉宽，完全跑出视口则直接贴回。
                        let cov = if observe_heights {
                            let btc = block_to_child_ref.borrow();
                            window_coverage(&sb_for_sync, &btc, window_range)
                        } else {
                            WindowCoverage::default()
                        };
                        let vp_h = f32::from(sb_for_sync.bounds().size.height);
                        let mut cover = vscroll_cover_ref.get();
                        let cover_before = cover;
                        if vp_h > 1.0 && cov.valid {
                            let step = vp_h * 0.5;
                            let cap = vp_h * 8.0;
                            // 一次补齐缺口；只有富余较多时才回落，避免来回震荡。
                            if cov.top_slack > 1.0 && window_range.0 > 0 {
                                cover.0 = (cover.0 + cov.top_slack.max(step)).min(cap);
                            } else if cov.top_slack < -(step * 2.0) {
                                cover.0 = (cover.0 * 0.5 - 100.0).max(0.0);
                            }
                            if cov.bot_slack > 1.0 && window_range.1 < blocks_total {
                                cover.1 = (cover.1 + cov.bot_slack.max(step)).min(cap);
                            } else if cov.bot_slack < -(step * 2.0) {
                                cover.1 = (cover.1 * 0.5 - 100.0).max(0.0);
                            }
                        }
                        let cover_changed = (cover.0 - cover_before.0).abs() > 0.5
                            || (cover.1 - cover_before.1).abs() > 0.5;
                        if cover_changed {
                            vscroll_cover_ref.set(cover);
                        }
                        // 等待目标块跨屏挂载或本帧 EnsureBlockVisible 刚跳出旧窗口时，禁止把视口拉回旧窗口。
                        let snapped = if cov.outside
                            && !awaiting_typewriter_mount
                            && !ensure_visible_jumped_out
                        {
                            let btc = block_to_child_ref.borrow();
                            snap_viewport_to_blocks(&sb_for_sync, &btc, window_range)
                        } else {
                            false
                        };
                        let new_metrics = ScrollbarGeometry::snapshot_of(&sb_for_sync);
                        let prev = metrics_ref.get();
                        let changed = anchor_moved
                            || heights_changed
                            || typewriter_moved
                            || awaiting_typewriter_mount
                            || ensure_visible_jumped_out
                            || cover_changed
                            || snapped
                            || (new_metrics.0 - prev.0).abs() > 0.5
                            || (new_metrics.1 - prev.1).abs() > 0.5
                            || (new_metrics.2 - prev.2).abs() > 0.5;
                        if changed {
                            let weak = self_entity.clone();
                            window.on_next_frame(move |_, cx| {
                                if let Some(ed) = weak.upgrade() {
                                    let _ = ed.update(cx, |_, cx| cx.notify());
                                }
                            });
                        }
                    })
                    .id("editor-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .overflow_x_hidden()
                    .track_scroll(&self.scroll_handle)
                    .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, window, cx| {
                        // 滚轮自由阅读时立即取消待执行的打字机居中，确保画面绝不回弹。
                        this.set_pending_typewriter_center(false);
                        this.schedule_scroll_spy_check(window, cx);
                        this.handle_block_drag_on_scroll_wheel(event.position, window, cx);
                    }))
                    // 水平 `48px` 内边距下沉至 `wrap_scroll_block` 外层全宽行，保证整行悬停分组命中盒覆盖左侧 `Hx` 槽区。
                    .flex()
                    .flex_col()
                    .children(scroll_children),
            )
            .children(scrollbar_el)
            .children(loading_banner)
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct LiveShapeKey {
    text_hash: u64,
    text_len: usize,
    runs_sig: u64,
    runs_len: usize,
    font_size_bits: u32,
    line_height_bits: u32,
    wrap_width_q: Option<u32>,
}

struct CachedShapedLine {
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

/// 根据相对 `new_text` 的 UTF-16 选区计算组合区间内的绝对缓冲选区端点与方向标记。
fn resolve_editor_ime_selection(
    marked_start: usize,
    marked_end: usize,
    new_text: &str,
    sel_u16: Range<usize>,
) -> (usize, usize, bool) {
    let rel_start = zeroview_core::utf16_offset_in_str(new_text, sel_u16.start);
    let rel_end = zeroview_core::utf16_offset_in_str(new_text, sel_u16.end);
    let s = (marked_start + rel_start).min(marked_end);
    let e = (marked_start + rel_end).min(marked_end);
    (s, e, e < s)
}

/// 仅在非 IME 组合态、未显式指定 UTF-16 替换范围且输入为单个 Unicode 字符时允许触发自动配对。
fn should_trigger_smart_type(
    is_composing: bool,
    range_utf16_is_none: bool,
    new_text: &str,
) -> Option<char> {
    if is_composing || !range_utf16_is_none {
        return None;
    }
    let mut chars = new_text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    Some(ch)
}

/// 进程级可复用系统剪贴板句柄。
///
/// 按需懒初始化并长期保活，避免频繁开关剪贴板会话，同时在 Linux X11/Wayland 下维持富文本剪贴板所有权。
static SHARED_CLIPBOARD: OnceLock<Mutex<Option<arboard::Clipboard>>> = OnceLock::new();

/// 判断系统剪贴板错误是否属于连接/句柄级故障（需要丢弃并重建句柄）。
///
/// 对 `ContentNotAvailable` / `ConversionFailure` / `ClipboardOccupied` 保留现有句柄，
/// 避免破坏 Linux X11 下已持有的剪贴板所有权。
fn should_reset_clipboard_on_error(err: &arboard::Error) -> bool {
    matches!(
        err,
        arboard::Error::ClipboardNotSupported | arboard::Error::Unknown { .. }
    )
}

/// 通过共享 `arboard::Clipboard` 执行剪贴板操作；锁中毒恢复或遇到连接级错误时主动重置句柄，初始化失败返回 `None` 平滑降级。
fn with_system_clipboard<R>(
    f: impl FnOnce(&mut arboard::Clipboard) -> Result<R, arboard::Error>,
) -> Option<Result<R, arboard::Error>> {
    let mutex = SHARED_CLIPBOARD.get_or_init(|| Mutex::new(None));
    let mut guard = match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => {
            let mut recovered = poisoned.into_inner();
            *recovered = None;
            recovered
        }
    };
    if guard.is_none() {
        *guard = arboard::Clipboard::new().ok();
    }
    let res = {
        let cb = guard.as_mut()?;
        f(cb)
    };
    if let Err(ref err) = res
        && should_reset_clipboard_on_error(err)
    {
        *guard = None;
    }
    Some(res)
}

/// 根据光标是否位于代码块内以及剪贴板纯文本/HTML 内容，决策智能粘贴应插入的最终文本。
///
/// - 代码块内（`in_code_block == true`）：禁用 HTML→Markdown 转换，仅保留非空纯文本；
/// - 正文区（`in_code_block == false`）：优先尝试将语义富文本 HTML 转为 Markdown，
///   若 HTML 不存在、无语义（如 IDE 扁平着色纯代码 HTML）或转换结果为空，则回退非空纯文本。
fn resolve_smart_paste_text(
    in_code_block: bool,
    plain: Option<&str>,
    html: Option<&str>,
) -> Option<String> {
    let plain = plain.filter(|s| !s.is_empty());
    if !in_code_block
        && let Some(md) = html
            .filter(|s| !s.is_empty())
            .and_then(html_to_markdown_if_rich)
        && !md.is_empty()
    {
        return Some(md);
    }
    plain.map(ToOwned::to_owned)
}

/// 判断文档当前光标或非空选区两端是否落入代码块内。
///
/// - 折叠选区检查 `selection.head` 所在行；
/// - 非空选区先钳位至字符边界，同时检查选区起点 `range.start` 与最后一个被选中字节 `range.end.saturating_sub(1).max(range.start)`
///   所在行，确保正反向跨区拖选对称且不误伤代码块前一行末尾换行边界。
fn is_selection_in_code_block(doc: &Document) -> bool {
    let line_is_code_block = |line: usize| -> bool {
        let ix = doc.blocks.partition_point(|b| b.line_range.end <= line);
        matches!(
            doc.blocks.get(ix),
            Some(b) if line >= b.line_range.start && matches!(b.kind, BlockKind::CodeBlock { .. })
        )
    };

    if doc.selection.is_collapsed() {
        let line = doc.buffer.byte_to_line(doc.selection.head);
        return line_is_code_block(line);
    }

    let range = doc
        .buffer
        .clamp_range_to_char_boundary(doc.selection.range());
    if range.is_empty() {
        let line = doc.buffer.byte_to_line(range.start);
        return line_is_code_block(line);
    }
    let start_line = doc.buffer.byte_to_line(range.start);
    let end_line = doc
        .buffer
        .byte_to_line(range.end.saturating_sub(1).max(range.start));
    line_is_code_block(start_line) || line_is_code_block(end_line)
}

/// 根据滚动视口高度与正文字号行高计算翻页导航跨越的行数（下限 10 行）。
fn compute_page_line_step(viewport_height: f32, line_height: f32) -> isize {
    if viewport_height <= 0.0 {
        return 10;
    }
    let lh = line_height.max(1.0);
    ((viewport_height / lh).floor() as isize).max(10)
}

/// 计算跨逻辑行上下导航落入目标逻辑行时应选中的视觉行索引，避免在首末行原地反向跳转。
fn visual_row_entry_for_line_move(
    cur_line: usize,
    next_line: usize,
    delta: isize,
    total_rows: usize,
) -> usize {
    let last_row = total_rows.saturating_sub(1);
    if next_line == cur_line {
        if delta < 0 { 0 } else { last_row }
    } else if delta < 0 {
        last_row
    } else {
        0
    }
}

/// 代码块单行在叠加查找命中后的背景层级类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CodeFindHighlight {
    None,
    Match,
    Active,
}

/// 代码块单行经语法高亮、查找命中与 IME 组合切分后的归一化渲染片段。
#[derive(Clone, Debug, PartialEq)]
struct CodeLineRun {
    range: Range<usize>,
    color: Hsla,
    find_kind: CodeFindHighlight,
    is_marked: bool,
}

/// 将代码块单行的语法高亮区间、查找命中区间与可选 IME 组合区间（均为展示坐标 `0..text_len`）
/// 归一化为不重叠、无缝覆盖 `0..text_len` 的 `CodeLineRun` 列表。
fn split_code_line_highlight_runs(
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
fn map_buf_range_to_display(projected: &ProjectedLine, r: &Range<usize>) -> Option<Range<usize>> {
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

/// 正文行内图片预览带单图最大显示高度（px），超出时同步等比缩宽防止变形。
const MAX_INLINE_STRIP_IMG_HEIGHT: f32 = 240.0;

/// 单行内提取出的行内图片描述（兼容 Markdown `![alt](url)`、嵌套徽章与 HTML `<img ...>`）。
#[derive(Clone, Debug, PartialEq)]
struct InlineImageSpec {
    full_range: Range<usize>,
    url: String,
    alt: String,
    style_hints: ImgStyleHints,
}

/// 从单行文本提取全部行内图片（覆盖 Markdown `![alt](url)`、徽章链接 `[![alt](img)](link)`、
/// HTML 自闭合 `<img ... />` 与 HTML5 无斜杠 `<img ...>`），并解析 HTML 尺寸/缩放提示。
fn extract_inline_images_from_line(line_text: &str, line_start: usize) -> Vec<InlineImageSpec> {
    if !line_has_inline_image_hint(line_text) {
        return Vec::new();
    }
    let spans = parse_inline_spans(line_text, line_start);
    let mut specs = Vec::new();
    for span in spans {
        if span.kind != InlineSpanKind::Image {
            continue;
        }
        let Some(raw_url) = span.url else {
            continue;
        };
        let url = raw_url.trim().to_string();
        if url.is_empty() {
            continue;
        }
        let rel_start = span.full_range.start.saturating_sub(line_start);
        let rel_end = span.full_range.end.saturating_sub(line_start);
        let raw_slice = if rel_start < rel_end
            && rel_end <= line_text.len()
            && line_text.is_char_boundary(rel_start)
            && line_text.is_char_boundary(rel_end)
        {
            &line_text[rel_start..rel_end]
        } else {
            ""
        };
        let (alt, style_hints) = if raw_slice.starts_with('<') {
            let nodes = parse_html_nodes(raw_slice);
            if let Some(HtmlNode::Element { attrs, .. }) = nodes.iter().find(
                |n| matches!(n, HtmlNode::Element { tag, .. } if tag.eq_ignore_ascii_case("img")),
            ) {
                let alt = attrs
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("alt"))
                    .map(|(_, v)| v.trim().to_string())
                    .unwrap_or_default();
                let hints = parse_img_style_hints(attrs);
                (alt, hints)
            } else {
                (String::new(), ImgStyleHints::default())
            }
        } else {
            let cs = span.content_range.start.saturating_sub(line_start);
            let ce = span.content_range.end.saturating_sub(line_start);
            let alt = if cs <= ce
                && ce <= line_text.len()
                && line_text.is_char_boundary(cs)
                && line_text.is_char_boundary(ce)
            {
                line_text[cs..ce].trim().to_string()
            } else {
                String::new()
            };
            (alt, ImgStyleHints::default())
        };
        specs.push(InlineImageSpec {
            full_range: span.full_range,
            url,
            alt,
            style_hints,
        });
    }
    specs
}

/// 计算正文行内图片预览带中单图的最终显示尺寸：
/// 先复用 `compute_html_img_display_size` 解析 `width`/`height`/`zoom`/`max-width`，
/// 再对高度超出 `240px` 的竖图按比例同步缩宽，防止拉伸变形。
fn compute_inline_strip_img_size(
    intrinsic: (f32, f32),
    hints: &ImgStyleHints,
    max_w: f32,
) -> (f32, f32) {
    let (mut w, mut h) = compute_html_img_display_size(intrinsic, hints, max_w.max(40.0));
    if h.is_finite() && h > MAX_INLINE_STRIP_IMG_HEIGHT {
        let scale = MAX_INLINE_STRIP_IMG_HEIGHT / h;
        h = MAX_INLINE_STRIP_IMG_HEIGHT;
        w = (w * scale).max(1.0);
    }
    (w.max(1.0), h.max(1.0))
}

/// 将展示文本中的全局字节索引映射到多段 `WrappedLine`（段间由 1 字节 `'\n'` 隔开）：
/// `segs` 每项为 `(seg_byte_len, seg_height)`，返回 `(seg_ix, local_idx, y_offset)`。
fn locate_wrapped_segment(segs: &[(usize, f32)], disp_idx: usize) -> (usize, usize, f32) {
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
fn hit_wrapped_segment_by_y(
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
fn locate_visual_row_segment(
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
fn wrapped_segment_metrics(wrapped: &[WrappedLine], lh: Pixels) -> SmallVec<[(usize, f32); 4]> {
    let mut out = SmallVec::with_capacity(wrapped.len());
    for wl in wrapped {
        out.push((wl.len(), f32::from(wl.size(lh).height)));
    }
    out
}

/// 计算多段 `WrappedLine` 垂直堆叠后的总高度（至少保持 1 行高度）。
fn wrapped_lines_total_height(wrapped: &[WrappedLine], lh: Pixels) -> Pixels {
    let mut total_h = px(0.0);
    for wl in wrapped {
        total_h += wl.size(lh).height;
    }
    total_h.max(lh)
}

/// 统计多段 `WrappedLine` 展开后的总视觉行数（各段内软折行数累加）。
fn wrapped_lines_visual_row_count(wrapped: &[WrappedLine]) -> usize {
    wrapped.iter().map(|wl| wl.wrap_boundaries.len() + 1).sum()
}

/// 将投影展示文本中的全局字节偏移映射到多段 `WrappedLine` 布局下的局部像素坐标。
fn wrapped_lines_position_for_index(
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

/// 将多段 `WrappedLine` 布局下的局部像素坐标命中转换为展示文本的全局字节偏移。
/// `strict == true` 时严格要求命中某段真实字形区间；`strict == false` 时越界钳位至首/末段。
fn wrapped_lines_index_for_position(
    wrapped: &[WrappedLine],
    local: Point<Pixels>,
    lh: Pixels,
    strict: bool,
) -> Option<usize> {
    if wrapped.is_empty() {
        return None;
    }
    if strict && f32::from(local.x) < 0.0 {
        return None;
    }
    let segs = wrapped_segment_metrics(wrapped, lh);
    let (seg_ix, seg_start, y_offset) =
        hit_wrapped_segment_by_y(&segs, f32::from(local.y), strict)?;
    let wl = wrapped.get(seg_ix)?;
    if strict {
        let seg_h = segs[seg_ix].1;
        let seg_local_y = (f32::from(local.y) - y_offset).clamp(0.0, (seg_h - 0.01).max(0.0));
        let seg_local = point(local.x, px(seg_local_y));
        let in_seg = wl.index_for_position(seg_local, lh).ok()?;
        Some(seg_start + in_seg.min(wl.len()))
    } else {
        let seg_h = segs[seg_ix].1;
        let seg_local_y = (f32::from(local.y) - y_offset).clamp(0.0, (seg_h - 0.5).max(0.0));
        let seg_local = point(local.x.max(px(0.0)), px(seg_local_y));
        let in_seg = match wl.closest_index_for_position(seg_local, lh) {
            Ok(i) | Err(i) => i.min(wl.len()),
        };
        Some(seg_start + in_seg)
    }
}

/// 将全局视觉行号与水平坐标 `local_x` 映射到多段 `WrappedLine` 对应的全局展示字节偏移。
fn wrapped_lines_index_for_visual_row(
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

/// 为多段 `WrappedLine` 构建选区高亮矩形列表：
/// 逐段与 `sel` 求交集，支持单段内软折多行；当跨段选中包含段尾 `'\n'` 或跨逻辑行延展时画至段右缘，
/// 空段被选中时提供合理最小宽度反馈。
fn wrapped_lines_selection_quads(
    wrapped: &[WrappedLine],
    sel: Range<usize>,
    extends_past_eol: bool,
    bounds: Bounds<Pixels>,
    lh: Pixels,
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
                if f32::from(p1.y - p2.y).abs() < 1.0 {
                    let min_w = if seg_len == 0 { px(10.0) } else { px(4.0) };
                    let right_x = if includes_trailing_break {
                        bounds.right().max(bounds.left() + p1.x + min_w)
                    } else {
                        (bounds.left() + p2.x).max(bounds.left() + p1.x + min_w)
                    };
                    quads.push(fill(
                        Bounds::from_corners(
                            point(bounds.left() + p1.x, seg_top + p1.y),
                            point(right_x, seg_top + p1.y + lh),
                        ),
                        bg,
                    ));
                } else {
                    // 段内软折多行选区
                    quads.push(fill(
                        Bounds::from_corners(
                            point(bounds.left() + p1.x, seg_top + p1.y),
                            point(bounds.right(), seg_top + p1.y + lh),
                        ),
                        bg,
                    ));
                    let mut y = p1.y + lh;
                    while y + px(1.0) < p2.y {
                        quads.push(fill(
                            Bounds::from_corners(
                                point(bounds.left(), seg_top + y),
                                point(bounds.right(), seg_top + y + lh),
                            ),
                            bg,
                        ));
                        y += lh;
                    }
                    let last_right = if includes_trailing_break {
                        bounds.right()
                    } else {
                        bounds.left() + p2.x
                    };
                    if last_right > bounds.left() {
                        quads.push(fill(
                            Bounds::from_corners(
                                point(bounds.left(), seg_top + p2.y),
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
struct LiveLineRunStyle<'a> {
    font: &'a Font,
    italic_font: &'a Font,
    mono_font: &'a Font,
    base_color: Hsla,
    marker_color: Hsla,
    link_color: Hsla,
    subsup_color: Hsla,
    inline_code_bg: Hsla,
    highlight_bg: Hsla,
    caret_color: Hsla,
    find_highlight_bg: Hsla,
    active_find_highlight_bg: Hsla,
}

/// 将实时预览投影行按查找命中、当前激活查找与 IME 组合区间精确切分为 `TextRun`。
fn build_projected_line_runs(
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
        } else if st.math {
            let mut mf = math_serif_font();
            mf.style = FontStyle::Italic;
            mf
        } else {
            style.font.clone()
        };
        if st.bold {
            font.weight = FontWeight::BOLD;
        }
        if st.italic && !st.code && !st.math {
            font = style.italic_font.clone();
            if st.bold {
                font.weight = FontWeight::BOLD;
            }
        } else if st.italic {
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
        let underline = if is_marked {
            Some(UnderlineStyle {
                thickness: px(1.5),
                color: Some(style.caret_color),
                wavy: false,
            })
        } else if st.link_url.is_some() {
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

fn runs_signature(runs: &[TextRun]) -> u64 {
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

#[derive(Default)]
struct LiveLineShared {
    lines: SmallVec<[WrappedLine; 1]>,
    wrap_width: Option<Pixels>,
}

struct LiveLineElement {
    editor: Entity<MarkdownEditor>,
    line_index: usize,
    projected: ProjectedLine,
    selection_range: Range<usize>,
    marked_range: Option<Range<usize>>,
    caret_offset: usize,
    is_caret_line: bool,
    font_size: Pixels,
    line_height: Pixels,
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

struct LiveLineLayoutState {
    shared: Rc<RefCell<LiveLineShared>>,
    is_placeholder: bool,
}

struct LiveLinePrepaintState {
    wrapped_lines: SmallVec<[WrappedLine; 1]>,
    selection_quads: Vec<PaintQuad>,
    caret_quad: Option<PaintQuad>,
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
                // Skip Taffy zero-width / min-content probes without shaping at 1px width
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
                        if width_ok && entry.runs_sig == runs_sig && entry.text.as_ref() == text.as_ref() {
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
            selection_quads = wrapped_lines_selection_quads(
                &wrapped_lines,
                ds..de,
                extends_past_eol,
                bounds,
                self.line_height,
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

        LiveLinePrepaintState {
            wrapped_lines,
            selection_quads,
            caret_quad,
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

        for quad in prepaint.selection_quads.drain(..) {
            window.paint_quad(quad);
        }

        let mut origin = bounds.origin;
        for wl in &prepaint.wrapped_lines {
            let _ = wl.paint_background(
                origin,
                self.line_height,
                TextAlign::Left,
                Some(bounds),
                window,
                cx,
            );
            let _ = wl.paint(
                origin,
                self.line_height,
                TextAlign::Left,
                Some(bounds),
                window,
                cx,
            );
            origin.y += wl.size(self.line_height).height;
        }

        if let Some(caret) = prepaint.caret_quad.take() {
            window.paint_quad(caret);
        }
    }
}

/// 将 Markdown 表格单元格文本转换为编辑框多行文本：
/// 复用行内代码跨度跳过逻辑，仅将行内代码外的 `<br>` / `<br/>` / `<br />`（大小写不敏感）还原为 `\n`，
/// 并按反斜杠奇偶对称反转义竖线（仅 `|` 前有奇数个连续 `\` 时去掉最后 1 个 `\`）。
pub(crate) fn table_cell_markdown_to_edit_text(md: &str) -> String {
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

/// 将表格单元格多行编辑文本序列化回 Markdown 单元格语法：
/// 将 `\r\n` / `\r` / `\n` 统一序列化为 `<br>`，并将未转义的 `|` 转义为 `\|`（避免对已有 `\|` 二次转义）。
pub(crate) fn table_cell_edit_text_to_markdown(edit: &str) -> String {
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

/// 从文档路径安全提取 `${filename}` 模板主干名。
///
/// 当文档未保存、纯扩展名点文件（如 `.md`）、全点主干（如 `..md` / `...md`）或清洗非法字符后为空时，
/// 统一回退为 `"untitled"`。
fn safe_doc_filename_stem(doc_path: Option<&Path>) -> String {
    let Some(path) = doc_path else {
        return "untitled".to_string();
    };
    let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
        return "untitled".to_string();
    };
    // 例如 `/docs/.md`：无独立扩展名且文件名以 `.` 开头，不作为有效主干。
    if path.extension().is_none() && file_name.starts_with('.') {
        return "untitled".to_string();
    }
    let Some(raw_stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return "untitled".to_string();
    };
    let cleaned: String = raw_stem
        .chars()
        .filter(|&c| c != '/' && c != '\\' && c != '\0' && !c.is_control())
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty()
        || cleaned.trim_start_matches('.').is_empty()
        || cleaned.chars().all(|c| c == '.' || c.is_whitespace())
    {
        "untitled".to_string()
    } else {
        cleaned.to_string()
    }
}

/// 对展开后的图片保存目录执行跨平台安全相对路径校验。
///
/// - 拒绝绝对路径、前导 `/` 或 `\`、Windows 盘符前缀（如 `C:`）、NUL 与控制字符；
/// - 拒绝任意路径段为 `..` 的路径穿越；
/// - 放行合法相对子路径以及表示文档同目录的 `.` / `./`（统一归为 `.`）；
/// - 非法输入返回 `None`，由调用方回退默认 `"./assets"`。
fn sanitize_relative_image_folder(candidate: &str) -> Option<String> {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().any(|c| c == '\0' || c.is_control()) {
        return None;
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return None;
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }
    if Path::new(trimmed).is_absolute() {
        return None;
    }

    let mut has_normal_segment = false;
    let mut has_dot_segment = false;
    for seg in trimmed.split(['/', '\\']) {
        if seg.is_empty() {
            continue;
        }
        if seg == ".." || seg.trim() == ".." {
            return None;
        }
        if seg == "." {
            has_dot_segment = true;
        } else {
            has_normal_segment = true;
        }
    }

    if has_normal_segment {
        Some(trimmed.to_string())
    } else if has_dot_segment {
        Some(".".to_string())
    } else {
        None
    }
}

/// 展开图片保存目录配置中的 `${filename}` 模板占位符（替换为当前文档不带扩展名的安全主干名），
/// 并对所有结果强制执行相对路径防逃逸/防穿越校验；任何不合法配置统一安全回退 `"./assets"`。
fn expand_image_save_folder(folder: &str, doc_path: Option<&Path>) -> String {
    let trimmed = folder.trim();
    if trimmed.is_empty() {
        return "./assets".to_string();
    }
    let expanded = if trimmed.contains("${filename}") {
        let stem = safe_doc_filename_stem(doc_path);
        trimmed.replace("${filename}", &stem)
    } else {
        trimmed.to_string()
    };
    sanitize_relative_image_folder(&expanded).unwrap_or_else(|| "./assets".to_string())
}

#[cfg(test)]
mod tests {
    use super::{
        ActiveTableCell, BlockGapAnim, BlockHandleGate, MarkdownEditor, ScrollbarGeometry,
        TableDrag, TableDragAxis, block_drag_handle_allowed, block_fraction_for_line,
        clamp_offset_out_of_hidden_prefix, collect_visible_drop_items_bounds,
        expand_image_save_folder, has_url_scheme, heading_slug, hit_test_editor_block_drop,
        link_modifier_held, loose_slug, percent_decode, point, px,
        resolve_active_block_drag_handle_ix, resolve_anchor_scroll_offset,
        resolve_block_tap_selection_range, resolve_body_font, resolve_mono_font,
        table_cell_fraction, table_row_line_index, user_font, visible_gap_slots_at,
    };
    use crate::block_drag::VisibleDropItemGeometry;
    use gpui::Modifiers;
    use zeroview_core::{BlockKind, MarkdownBlock, TableModel};
    use zeroview_theme::find_theme;
    use zeroview_workspace::AppConfig;

    #[test]
    fn link_modifier_is_platform_specific() {
        let command = Modifiers {
            platform: true,
            ..Default::default()
        };
        let control = Modifiers {
            control: true,
            ..Default::default()
        };
        #[cfg(target_os = "macos")]
        {
            assert!(link_modifier_held(&command));
            assert!(!link_modifier_held(&control));
        }
        #[cfg(not(target_os = "macos"))]
        {
            assert!(!link_modifier_held(&command));
            assert!(link_modifier_held(&control));
        }
    }

    #[test]
    fn heading_slug_matches_github_anchor_style() {
        assert_eq!(heading_slug("Hello World"), "hello-world");
        assert_eq!(heading_slug("中文 标题"), "中文-标题");
        assert_eq!(heading_slug("API: v2 (beta)"), "api-v2-beta");
        assert_eq!(heading_slug("snake_case-name"), "snake_case-name");
    }

    #[test]
    fn loose_slug_ignores_punctuation_and_spacing() {
        assert_eq!(loose_slug("一、概述"), "一概述");
        assert_eq!(loose_slug("1. 安装 Guide"), "1安装guide");
        assert_eq!(heading_slug("1. 安装 Guide"), "1-安装-guide");
    }

    #[test]
    fn percent_decode_handles_utf8_escapes() {
        assert_eq!(percent_decode("%E4%B8%AD%E6%96%87"), "中文");
        assert_eq!(percent_decode("plain"), "plain");
        assert_eq!(percent_decode("50%zz"), "50%zz");
    }

    #[test]
    fn url_scheme_detection_only_matches_external_links() {
        assert!(has_url_scheme("https://example.com/a#b"));
        assert!(has_url_scheme("mailto:a@b.c"));
        assert!(!has_url_scheme("#local-anchor"));
        assert!(!has_url_scheme("./notes/other.md"));
    }

    #[test]
    fn scrollbar_hidden_when_content_fits_viewport() {
        assert!(ScrollbarGeometry::compute(744.0, 0.0, 0.0).is_none());
        assert!(ScrollbarGeometry::compute(744.0, 0.5, 0.0).is_none());
        assert!(ScrollbarGeometry::compute(0.0, 500.0, 0.0).is_none());
    }

    #[test]
    fn scrollbar_maps_top_bottom_and_drag_accurately() {
        let top = ScrollbarGeometry::compute(800.0, 1600.0, 0.0).expect("scrollable");
        assert!((top.thumb_top - 0.0).abs() < 1e-4);
        assert!(top.thumb_h >= 28.0 && top.thumb_h < top.track_h);

        let bot = ScrollbarGeometry::compute(800.0, 1600.0, -1600.0).expect("scrollable");
        assert!((bot.thumb_top - bot.thumb_travel).abs() < 1e-4);

        let mid_y = top.scroll_offset_for_pointer_y(top.thumb_travel * 0.5, 0.0);
        assert!((mid_y - (-800.0)).abs() < 1e-3);

        let bottom_y = top.scroll_offset_for_pointer_y(top.track_h, top.thumb_h * 0.5);
        assert!((bottom_y - (-1600.0)).abs() < 1e-3);
    }

    #[test]
    fn mode_switch_anchor_scroll_offset_clamps_cleanly() {
        // Placing unscrolled item at y=1200 to viewport top=32 + rel_y=200 => scroll 968px down (-968).
        let off = resolve_anchor_scroll_offset(1200.0, 32.0, 200.0, 1500.0);
        assert!((off - (-968.0)).abs() < 1e-4);

        // Above document top clamps cleanly to 0.
        let top = resolve_anchor_scroll_offset(100.0, 32.0, 200.0, 1500.0);
        assert!((top - 0.0).abs() < 1e-4);

        // Past max_scroll clamps cleanly to -max_scroll.
        let bot = resolve_anchor_scroll_offset(2000.0, 32.0, 100.0, 1500.0);
        assert!((bot - (-1500.0)).abs() < 1e-4);
    }

    #[test]
    fn mode_switch_table_mapping_matches_source_lines_and_visual_rows() {
        let block = MarkdownBlock {
            id: 0,
            range: 0..200,
            line_range: 34..40, // header=34, sep=35, rows=36..39 (4 data rows)
            kind: BlockKind::Table {
                model: TableModel {
                    headers: vec!["A".into(), "B".into()],
                    alignments: vec![],
                    rows: vec![
                        vec!["1".into(), "a".into()],
                        vec!["2".into(), "b".into()],
                        vec!["3".into(), "c".into()],
                        vec!["4".into(), "d".into()],
                    ],
                },
                alignments: vec![],
            },
        };
        let hdr = ActiveTableCell {
            block_ix: 5,
            is_header: true,
            row_ix: 0,
            col_ix: 0,
        };
        assert_eq!(table_row_line_index(&block, hdr), 34);
        assert!((table_cell_fraction(&block, hdr) - 0.0).abs() < 1e-4);

        let row2 = ActiveTableCell {
            block_ix: 5,
            is_header: false,
            row_ix: 2,
            col_ix: 1,
        };
        assert_eq!(table_row_line_index(&block, row2), 38);
        assert!((table_cell_fraction(&block, row2) - 0.6).abs() < 1e-4);
        assert!((block_fraction_for_line(&block, 38) - 0.6).abs() < 1e-4);
    }

    /// 构造一份行方向拖动的槽位快照：`press` 落在第 `from` 行的中线上。
    fn row_drag(heights: &[f32], from: usize, target: usize) -> (TableDrag, Vec<f32>) {
        let top0 = 100.0_f32;
        let mut tops = Vec::with_capacity(heights.len());
        let mut acc = top0;
        for h in heights {
            tops.push(acc);
            acc += *h;
        }
        let slots: Vec<(f32, f32)> = tops.iter().copied().zip(heights.iter().copied()).collect();
        let extent = slots[from].1;
        let last = slots[slots.len() - 1];
        let press = point(px(0.0), px(tops[from] + extent * 0.5));
        let drag = TableDrag {
            block_ix: 0,
            axis: TableDragAxis::Row,
            from,
            target,
            press,
            pointer: press,
            extent,
            end_slot: last.0 + last.1 - extent,
            slots,
            shifts: vec![0.0; heights.len()],
        };
        (drag, tops)
    }

    #[test]
    fn table_drag_ghost_starts_on_grabbed_slot_and_follows_pointer() {
        let heights = [40.0_f32, 40.0, 40.0];
        let (drag, tops) = row_drag(&heights, 0, 0);
        // 按下瞬间幽灵必须正好压在被抓的那一行上。
        assert!((drag.end_slot + drag.drag_offset() - tops[0]).abs() < 0.01);
        let mut moved = drag.clone();
        moved.pointer = point(px(0.0), px(tops[0] + 20.0 + 25.0));
        assert!((moved.end_slot + moved.drag_offset() - (tops[0] + 25.0)).abs() < 0.01);
        // 拖出表格后位移被夹在表格首尾之间。
        moved.pointer = point(px(0.0), px(tops[0] + 500.0));
        let max_top = tops[2];
        assert!((moved.end_slot + moved.drag_offset() - max_top).abs() < 0.01);
    }

    #[test]
    fn table_drag_target_follows_element_center() {
        let heights = [40.0_f32, 40.0, 40.0];
        let (drag, tops) = row_drag(&heights, 1, 1);
        let at = |y: f32| MarkdownEditor::table_drag_target_at(&drag, point(px(0.0), px(y)));
        let mid = tops[1] + 20.0;
        assert_eq!(at(mid), 1);
        // 往下拖过半行才越过下一个槽位。
        assert_eq!(at(mid + 19.0), 1);
        assert_eq!(at(mid + 21.0), 2);
        // 往上同理。
        assert_eq!(at(mid - 19.0), 1);
        assert_eq!(at(mid - 21.0), 0);
    }

    #[test]
    fn table_drag_other_slots_land_where_the_drop_will_leave_them() {
        // 行高不等：让位结果必须和松手后的真实排版完全一致，否则松手会跳一下。
        let heights = [40.0_f32, 80.0, 30.0, 55.0];
        let top0 = 100.0_f32;
        for from in 0..heights.len() {
            for target in 0..heights.len() {
                let (drag, tops) = row_drag(&heights, from, target);
                let mut order: Vec<usize> = (0..heights.len()).collect();
                let moved_row = order.remove(from);
                order.insert(target, moved_row);
                let mut final_tops = vec![0.0_f32; heights.len()];
                let mut acc = top0;
                for &ix in &order {
                    final_tops[ix] = acc;
                    acc += heights[ix];
                }
                for ix in 0..heights.len() {
                    if ix == from {
                        continue;
                    }
                    // 被拖元素移走后自己先自然上移 extent，再叠加让位位移。
                    let natural = tops[ix] - if ix > from { drag.extent } else { 0.0 };
                    let visual = natural + MarkdownEditor::table_drag_goal(&drag, ix);
                    assert!(
                        (visual - final_tops[ix]).abs() < 0.01,
                        "行 {ix} 让位后在 {visual}，松手后应到 {}（from={from} target={target}）",
                        final_tops[ix]
                    );
                }
                // 滑回过渡的目标位置也必须是被拖行的最终位置。
                let settled = match drag.slots.get(target) {
                    Some(&(top, thick)) if from < target => top + thick - drag.extent,
                    Some(&(top, _)) => top,
                    None => 0.0,
                };
                assert!(
                    (settled - final_tops[from]).abs() < 0.01,
                    "被拖行滑回 {settled}，松手后应到 {}（from={from} target={target}）",
                    final_tops[from]
                );
            }
        }
    }

    #[test]
    fn inner_row_window_virtualizes_huge_code_block_and_table_accurately() {
        use super::compute_inner_row_window;
        // 3000 行巨型代码块：块顶 y=100、头高 28px、行高 20px、滚动到 y=2000、视口高 800px、上下缓冲 10 行
        let (start, end) =
            compute_inner_row_window(3000, 100.0, 28.0, 20.0, 2000.0, 800.0, 10, None);
        assert!(start > 70 && end < 160);
        assert!(end - start <= 70, "块内虚拟化每帧渲染行数应严格有界");

        // 当光标停留在第 140 行时，该行必须被强制纳入窗口
        let (s2, e2) =
            compute_inner_row_window(3000, 100.0, 28.0, 20.0, 2000.0, 800.0, 10, Some(140));
        assert!(s2 <= 140 && 140 < e2);

        // 视口远超表格末尾时仍安全夹逼在合法范围
        let (s3, e3) = compute_inner_row_window(500, 0.0, 36.0, 32.0, 99999.0, 800.0, 12, None);
        assert!(s3 <= e3 && e3 <= 500);
    }

    #[test]
    fn code_line_highlight_runs_split_only_underlines_ime_marked_substring() {
        use super::{CodeFindHighlight, CodeLineRun, split_code_line_highlight_runs};
        use gpui::rgba;

        let base = rgba(0x24292FFF).into();
        let kw = rgba(0xCF222EFF).into();
        let ident = rgba(0x0550AEFF).into();
        // 模拟代码行 `let foo中文bar = 1;`（长度 18）：`let` 0..3，`foo中文bar` 4..14
        let highlights = vec![(0..3, kw), (4..14, ident)];
        let run = |range, color, is_marked| CodeLineRun {
            range,
            color,
            find_kind: CodeFindHighlight::None,
            is_marked,
        };

        // 组合区间仅覆盖 `中文`（6..12），跨入高亮标识符内部
        let runs = split_code_line_highlight_runs(18, &highlights, base, &[], None, Some(6..12));
        assert_eq!(
            runs,
            vec![
                run(0..3, kw, false),
                run(3..4, base, false),
                run(4..6, ident, false),
                run(6..12, ident, true),
                run(12..14, ident, false),
                run(14..18, base, false),
            ]
        );

        // 组合区间横跨普通间隔与高亮段（2..8）时分别切分且均仅命中组合区
        let cross = split_code_line_highlight_runs(18, &highlights, base, &[], None, Some(2..8));
        assert_eq!(
            cross,
            vec![
                run(0..2, kw, false),
                run(2..3, kw, true),
                run(3..4, base, true),
                run(4..8, ident, true),
                run(8..14, ident, false),
                run(14..18, base, false),
            ]
        );

        // 无语法高亮且存在组合区间时，仅组合区间带下划线，绝不整行下划线
        let plain = split_code_line_highlight_runs(10, &[], base, &[], None, Some(3..7));
        assert_eq!(
            plain,
            vec![
                run(0..3, base, false),
                run(3..7, base, true),
                run(7..10, base, false),
            ]
        );

        // 空组合区间或 None 不触发下划线
        let none_runs =
            split_code_line_highlight_runs(10, &[(0..4, kw)], base, &[], None, Some(5..5));
        assert_eq!(
            none_runs,
            vec![run(0..4, kw, false), run(4..10, base, false)]
        );
    }

    #[test]
    fn editor_ime_selection_helper_handles_utf16_surrogates_and_reversed_clamping() {
        use super::resolve_editor_ime_selection;

        let new_text = "你😀好"; // 1 + 2 + 1 UTF-16 码元；3 + 4 + 3 = 10 UTF-8 字节
        let marked_start = 12;
        let marked_end = marked_start + new_text.len();

        let (s, e, rev) = resolve_editor_ime_selection(marked_start, marked_end, new_text, 1..3);
        assert!(!rev);
        assert_eq!((s, e), (marked_start + 3, marked_start + 7));

        // 越界与反向选区均被安全钳位到组合区末尾并正确标记 reversed
        let (s2, e2, rev2) = resolve_editor_ime_selection(
            marked_start,
            marked_end,
            new_text,
            std::ops::Range { start: 99, end: 1 },
        );
        assert!(rev2);
        assert_eq!((s2, e2), (marked_end, marked_start + 3));
    }

    #[test]
    fn page_line_step_and_visual_row_entry_respect_bounds() {
        use super::{compute_page_line_step, visual_row_entry_for_line_move};

        assert_eq!(compute_page_line_step(0.0, 24.0), 10);
        assert_eq!(compute_page_line_step(120.0, 24.0), 10);
        assert_eq!(compute_page_line_step(800.0, 25.0), 32);

        // 跨入上一逻辑行落在末条视觉行；跨入下一逻辑行落在首条视觉行
        assert_eq!(visual_row_entry_for_line_move(3, 2, -1, 4), 3);
        assert_eq!(visual_row_entry_for_line_move(2, 3, 1, 4), 0);
        // 首行继续向上停在首视觉行；末行继续向下停在末视觉行，避免原地反转跳转
        assert_eq!(visual_row_entry_for_line_move(0, 0, -1, 4), 0);
        assert_eq!(visual_row_entry_for_line_move(5, 5, 1, 4), 3);
    }

    #[test]
    fn code_line_runs_layer_syntax_find_active_find_and_ime_underline() {
        use super::{CodeFindHighlight, split_code_line_highlight_runs};

        let base = gpui::hsla(0.0, 0.0, 0.9, 1.0);
        let kw = gpui::hsla(0.6, 0.8, 0.6, 1.0);
        // "let foo_bar = 1;" (16 bytes): "let" (0..3) 为关键字
        // 普通查找命中 4..7 ("foo")，当前激活查找命中 8..11 ("bar")，IME 组合 6..9 ("o_b")
        let runs = split_code_line_highlight_runs(
            16,
            &[(0..3, kw)],
            base,
            &[4..7, 8..11],
            Some(8..11),
            Some(6..9),
        );
        assert_eq!(runs.iter().map(|r| r.range.len()).sum::<usize>(), 16);
        assert!(runs.iter().any(|r| {
            r.range == (4..6) && r.find_kind == CodeFindHighlight::Match && !r.is_marked
        }));
        assert!(runs.iter().any(|r| {
            r.range == (6..7) && r.find_kind == CodeFindHighlight::Match && r.is_marked
        }));
        assert!(runs.iter().any(|r| {
            r.range == (8..9) && r.find_kind == CodeFindHighlight::Active && r.is_marked
        }));
        assert!(runs.iter().any(|r| {
            r.range == (9..11) && r.find_kind == CodeFindHighlight::Active && !r.is_marked
        }));
    }

    #[test]
    fn scroll_spy_keeps_bottom_heading_when_cursor_is_further_at_doc_bottom() {
        use super::resolve_scroll_spy_outline_idx;

        // 顶部块在第 1 个标题（idx=0），但已滚到底部且光标在第 2 个标题（idx=1）时保留 idx=1
        assert_eq!(
            resolve_scroll_spy_outline_idx(Some(0), Some(1), true),
            Some(1)
        );
        // 未滚到底部时纯滚轮浏览优先跟随视口顶部标题
        assert_eq!(
            resolve_scroll_spy_outline_idx(Some(0), Some(1), false),
            Some(0)
        );
        // 已滚到底部且视口顶部标题本身更靠后时，不被上方旧光标拉回
        assert_eq!(
            resolve_scroll_spy_outline_idx(Some(2), Some(0), true),
            Some(2)
        );
        // 未滚到底部且视口滚到首个标题之前时返回 None
        assert_eq!(resolve_scroll_spy_outline_idx(None, Some(1), false), None);
    }

    #[test]
    fn normal_line_runs_layer_active_find_over_find_highlight_and_inline_code() {
        use super::{LiveLineRunStyle, build_projected_line_runs};
        use zeroview_core::{LineProjectionOpts, ProjectedLine, Selection};

        // 构造包含普通文本、行内高亮 `==mark==`、行内代码 `` `code` `` 的行，光标在 0 保持折叠
        let line = "ab ==mark== `code` xy";
        let sel = Selection::collapsed(0);
        let projected = ProjectedLine::project_with_options(
            line,
            0,
            &sel,
            LineProjectionOpts {
                reveal_prefix_on_cursor: true,
                reveal_inline_on_cursor: true,
                ..Default::default()
            },
        );
        // 展示文本为 "ab mark code xy"（去掉了 `==` 与 `` ` ``）
        // "ab " -> 0..3; "mark" -> 5..9; " " -> 11..12; "code" -> 13..17; " xy" -> 18..21
        let active_bg = gpui::hsla(0.1, 0.9, 0.5, 0.36);
        let find_bg = gpui::hsla(0.15, 0.8, 0.6, 0.25);
        let hl_bg = gpui::hsla(0.2, 0.7, 0.7, 0.2);
        let code_bg = gpui::hsla(0.0, 0.0, 0.2, 1.0);
        let style_font = gpui::font("Inter");
        let style_mono = gpui::font("Menlo");
        let style = LiveLineRunStyle {
            font: &style_font,
            italic_font: &style_font,
            mono_font: &style_mono,
            base_color: gpui::hsla(0.0, 0.0, 0.9, 1.0),
            marker_color: gpui::hsla(0.0, 0.0, 0.5, 1.0),
            link_color: gpui::hsla(0.6, 0.8, 0.6, 1.0),
            subsup_color: gpui::hsla(0.0, 0.0, 0.65, 1.0),
            inline_code_bg: code_bg,
            highlight_bg: hl_bg,
            caret_color: gpui::hsla(0.6, 0.9, 0.5, 1.0),
            find_highlight_bg: find_bg,
            active_find_highlight_bg: active_bg,
        };

        // 普通命中覆盖 "ma" (5..7)，激活命中覆盖 "od" (14..16)，IME 组合覆盖 "ar" (6..8)
        let runs = build_projected_line_runs(
            &projected,
            &[5..7, 14..16],
            Some(&(14..16)),
            Some(&(6..8)),
            &style,
        );
        let total_len: usize = runs.iter().map(|r| r.len).sum();
        assert_eq!(total_len, projected.display_text.len());

        // 查找每段展示偏移对应的背景与下划线：
        // "m" (disp 3..4): 普通命中 > 行内高亮
        // "a" (disp 4..5): 普通命中 + IME 下划线
        // "r" (disp 5..6): 行内高亮 + IME 下划线
        // "k" (disp 6..7): 行内高亮
        // "c" (disp 8..9): 行内代码
        // "od" (disp 9..11): 激活命中 > 行内代码
        // "e" (disp 11..12): 行内代码
        let find_at = |pos: usize| -> &gpui::TextRun {
            let mut off = 0usize;
            for r in &runs {
                if pos >= off && pos < off + r.len {
                    return r;
                }
                off += r.len;
            }
            panic!("missing run at {pos}");
        };
        assert_eq!(find_at(3).background_color, Some(find_bg));
        assert!(find_at(3).underline.is_none());
        assert_eq!(find_at(4).background_color, Some(find_bg));
        assert!(find_at(4).underline.is_some());
        assert_eq!(find_at(5).background_color, Some(hl_bg));
        assert!(find_at(5).underline.is_some());
        assert_eq!(find_at(6).background_color, Some(hl_bg));
        assert!(find_at(6).underline.is_none());
        assert_eq!(find_at(8).background_color, Some(code_bg));
        assert_eq!(find_at(9).background_color, Some(active_bg));
        assert_eq!(find_at(11).background_color, Some(code_bg));
    }

    #[test]
    fn reveal_block_target_expands_frontmatter_html_mermaid_and_table() {
        use super::{BlockRevealTarget, resolve_block_reveal_target};
        use zeroview_core::Document;

        let md = concat!(
            "---\n",
            "title: demo\n",
            "---\n",
            "normal paragraph\n",
            "\n",
            "<div>\n",
            "hello html\n",
            "</div>\n",
            "\n",
            "```mermaid\n",
            "graph TD;\n",
            "  A-->B;\n",
            "```\n",
            "\n",
            "```rust\n",
            "let x = 1;\n",
            "```\n",
            "\n",
            "| A | B |\n",
            "| - | - |\n",
            "| 1 | 2 |\n",
        );
        let doc = Document::new(1, md, None);
        let line_of = |needle: &str| {
            let off = md.find(needle).expect("needle exists");
            doc.buffer.byte_to_line(off)
        };

        assert!(matches!(
            resolve_block_reveal_target(&doc.blocks, line_of("title: demo")),
            BlockRevealTarget::SourceBlock(0)
        ));
        assert_eq!(
            resolve_block_reveal_target(&doc.blocks, line_of("normal paragraph")),
            BlockRevealTarget::None
        );
        assert!(matches!(
            resolve_block_reveal_target(&doc.blocks, line_of("hello html")),
            BlockRevealTarget::SourceBlock(_)
        ));
        assert!(matches!(
            resolve_block_reveal_target(&doc.blocks, line_of("A-->B")),
            BlockRevealTarget::SourceBlock(_)
        ));
        assert_eq!(
            resolve_block_reveal_target(&doc.blocks, line_of("let x = 1;")),
            BlockRevealTarget::None
        );
        assert!(matches!(
            resolve_block_reveal_target(&doc.blocks, line_of("| 1 | 2 |")),
            BlockRevealTarget::TableSource { .. }
        ));
    }

    #[test]
    fn stale_multibyte_find_highlights_clamp_to_valid_utf8_boundaries() {
        use super::{
            LiveLineRunStyle, build_projected_line_runs, map_buf_range_to_display,
            split_code_line_highlight_runs,
        };
        use zeroview_core::{LineProjectionOpts, ProjectedLine, Selection};

        // 每个中文字符 3 字节："标题"(0..6) "中文"(6..12) "测试"(12..18)
        let line = "标题中文测试";
        let sel = Selection::collapsed(0);
        let projected = ProjectedLine::project_with_options(
            line,
            100,
            &sel,
            LineProjectionOpts {
                reveal_prefix_on_cursor: true,
                reveal_inline_on_cursor: true,
                ..Default::default()
            },
        );
        let style_font = gpui::font("Inter");
        let style_mono = gpui::font("Menlo");
        let find_bg = gpui::hsla(0.15, 0.8, 0.6, 0.25);
        let active_bg = gpui::hsla(0.1, 0.9, 0.5, 0.36);
        let style = LiveLineRunStyle {
            font: &style_font,
            italic_font: &style_font,
            mono_font: &style_mono,
            base_color: gpui::hsla(0.0, 0.0, 0.9, 1.0),
            marker_color: gpui::hsla(0.0, 0.0, 0.5, 1.0),
            link_color: gpui::hsla(0.6, 0.8, 0.6, 1.0),
            subsup_color: gpui::hsla(0.0, 0.0, 0.65, 1.0),
            inline_code_bg: gpui::hsla(0.0, 0.0, 0.2, 1.0),
            highlight_bg: gpui::hsla(0.2, 0.7, 0.7, 0.2),
            caret_color: gpui::hsla(0.6, 0.9, 0.5, 1.0),
            find_highlight_bg: find_bg,
            active_find_highlight_bg: active_bg,
        };

        // 模拟大文档 60ms 异步查找窗口期内传入落在多字节字符中间的过期偏移
        let stale_finds = vec![101..107, 108..110, 113..120];
        let stale_active = 107..113;
        let runs = build_projected_line_runs(
            &projected,
            &stale_finds,
            Some(&stale_active),
            Some(&(104..111)),
            &style,
        );
        let total_len: usize = runs.iter().map(|r| r.len).sum();
        assert_eq!(total_len, projected.display_text.len());
        let mut off = 0usize;
        for r in &runs {
            assert!(
                projected.display_text.is_char_boundary(off),
                "run start {off} is not char boundary"
            );
            assert!(
                projected.display_text.is_char_boundary(off + r.len),
                "run end {} is not char boundary",
                off + r.len
            );
            let _ = &projected.display_text[off..off + r.len];
            off += r.len;
        }

        // 代码行映射同样必须对落入多字节字符内部的偏移做安全边界兜底
        let code_line = "// 中文注释";
        let code_proj = ProjectedLine::project_with_options(
            code_line,
            50,
            &sel,
            LineProjectionOpts {
                source_mode: true,
                ..Default::default()
            },
        );
        let mapped_find = map_buf_range_to_display(&code_proj, &(54..61)).expect("non-empty");
        assert!(code_proj.display_text.is_char_boundary(mapped_find.start));
        assert!(code_proj.display_text.is_char_boundary(mapped_find.end));
        let code_runs = split_code_line_highlight_runs(
            code_proj.display_text.len(),
            &[],
            gpui::hsla(0.0, 0.0, 0.9, 1.0),
            &[mapped_find],
            None,
            None,
        );
        assert_eq!(
            code_runs.iter().map(|r| r.range.len()).sum::<usize>(),
            code_proj.display_text.len()
        );
        for cr in &code_runs {
            assert!(code_proj.display_text.is_char_boundary(cr.range.start));
            assert!(code_proj.display_text.is_char_boundary(cr.range.end));
        }
    }

    #[test]
    fn collapsed_replaced_math_run_highlights_on_partial_find_match() {
        use super::{LiveLineRunStyle, build_projected_line_runs};
        use zeroview_core::{LineProjectionOpts, ProjectedLine, Selection};

        // 光标在 0，`$a^2$` (2..7, 内容 3..6) 处于折叠替换态 `a²` (`is_replaced == true`)
        let line = "x $a^2$ y";
        let sel = Selection::collapsed(0);
        let projected = ProjectedLine::project_with_options(
            line,
            0,
            &sel,
            LineProjectionOpts {
                reveal_prefix_on_cursor: true,
                reveal_inline_on_cursor: true,
                ..Default::default()
            },
        );
        let style_font = gpui::font("Inter");
        let style_mono = gpui::font("Menlo");
        let find_bg = gpui::hsla(0.15, 0.8, 0.6, 0.25);
        let active_bg = gpui::hsla(0.1, 0.9, 0.5, 0.36);
        let style = LiveLineRunStyle {
            font: &style_font,
            italic_font: &style_font,
            mono_font: &style_mono,
            base_color: gpui::hsla(0.0, 0.0, 0.9, 1.0),
            marker_color: gpui::hsla(0.0, 0.0, 0.5, 1.0),
            link_color: gpui::hsla(0.6, 0.8, 0.6, 1.0),
            subsup_color: gpui::hsla(0.0, 0.0, 0.65, 1.0),
            inline_code_bg: gpui::hsla(0.0, 0.0, 0.2, 1.0),
            highlight_bg: gpui::hsla(0.2, 0.7, 0.7, 0.2),
            caret_color: gpui::hsla(0.6, 0.9, 0.5, 1.0),
            find_highlight_bg: find_bg,
            active_find_highlight_bg: active_bg,
        };

        // 非激活查找命中公式内部 `a^` (3..5)，与 `3..6` 相交但不完全覆盖
        let runs = build_projected_line_runs(
            &projected,
            std::slice::from_ref(&(3..5)),
            None,
            None,
            &style,
        );
        let math_run = runs
            .iter()
            .find(|r| r.background_color == Some(find_bg))
            .expect("collapsed replaced math run should highlight on intersecting find match");
        assert_eq!(math_run.len, "a²".len());
    }

    #[test]
    fn table_cell_br_newline_roundtrip_preserves_code_and_pipes() {
        use super::{table_cell_edit_text_to_markdown, table_cell_markdown_to_edit_text};

        let md = "第一行<br>a\\|b<br />`c<br>d`";
        let edit = table_cell_markdown_to_edit_text(md);
        assert_eq!(edit, "第一行\na|b\n`c<br>d`");
        let back = table_cell_edit_text_to_markdown(&edit);
        assert_eq!(back, "第一行<br>a\\|b<br>`c<br>d`");
    }

    #[test]
    fn table_cell_edit_text_to_markdown_avoids_double_escaping_and_normalizes_crlf() {
        use super::{table_cell_edit_text_to_markdown, table_cell_markdown_to_edit_text};

        // 已有 \| 不得二次转义为 \\|
        assert_eq!(table_cell_edit_text_to_markdown("a\\|b"), "a\\|b");
        // 未转义 | 转义为 \|，连续偶数反斜杠后的 | 也应转义并可往返
        assert_eq!(table_cell_edit_text_to_markdown("a|b"), "a\\|b");
        let escaped_double = table_cell_edit_text_to_markdown("a\\\\|b");
        assert_eq!(escaped_double, "a\\\\\\|b");
        assert_eq!(table_cell_markdown_to_edit_text(&escaped_double), "a\\\\|b");

        // \r\n、\r、\n 统一序列化为 <br>，保留尾随空行
        assert_eq!(
            table_cell_edit_text_to_markdown("行1\r\n行2\r行3\n"),
            "行1<br>行2<br>行3<br>"
        );
        assert_eq!(
            table_cell_markdown_to_edit_text("行1<BR>行2<br/>行3<br />"),
            "行1\n行2\n行3\n"
        );
    }

    #[test]
    fn table_cell_backslash_parity_and_trailing_backslash_br_roundtrip() {
        use super::{table_cell_edit_text_to_markdown, table_cell_markdown_to_edit_text};

        // 反斜杠奇偶反转义对称性：仅奇数个反斜杠后的 | 去掉 1 个转义反斜杠
        assert_eq!(table_cell_markdown_to_edit_text("a\\|b"), "a|b");
        assert_eq!(table_cell_markdown_to_edit_text("a\\\\|b"), "a\\\\|b");
        assert_eq!(table_cell_markdown_to_edit_text("a\\\\\\|b"), "a\\\\|b");

        // 行内代码中的转义竖线往返保持不破列
        assert_eq!(table_cell_markdown_to_edit_text("`a\\|b`"), "`a|b`");
        assert_eq!(table_cell_edit_text_to_markdown("`a|b`"), "`a\\|b`");

        // 行末反斜杠 + 换行往返不丢失反斜杠也不吞掉 <br>
        let win_md = "C:\\Users\\<br>docs";
        let win_edit = table_cell_markdown_to_edit_text(win_md);
        assert_eq!(win_edit, "C:\\Users\\\ndocs");
        assert_eq!(table_cell_edit_text_to_markdown(&win_edit), win_md);
    }

    #[test]
    fn smart_type_guard_blocks_composing_and_explicit_utf16_ranges() {
        use super::should_trigger_smart_type;

        // 普通单字符与中文单字在非组合态且未显式指定 UTF-16 范围时放行
        assert_eq!(should_trigger_smart_type(false, true, "("), Some('('));
        assert_eq!(should_trigger_smart_type(false, true, "中"), Some('中'));
        // IME 组合态禁止触发自动配对
        assert_eq!(should_trigger_smart_type(true, true, "("), None);
        assert_eq!(should_trigger_smart_type(true, true, "中"), None);
        // 显式指定 range_utf16 替换时禁止触发自动配对
        assert_eq!(should_trigger_smart_type(false, false, "("), None);
        // 多字符上屏/粘贴与空串禁止触发自动配对
        assert_eq!(should_trigger_smart_type(false, true, "ab"), None);
        assert_eq!(should_trigger_smart_type(false, true, "中文"), None);
        assert_eq!(should_trigger_smart_type(false, true, ""), None);
    }

    #[test]
    fn smart_paste_router_respects_code_block_rich_html_and_plain_fallback() {
        use super::resolve_smart_paste_text;

        let rich = "<p>Hello <strong>World</strong></p>";
        let ide = "<div style=\"color:#d4d4d4;font-family:Menlo, monospace;\"><div><span style=\"color:#569cd6;\">let</span> x = 1;</div></div>";

        // 正文区遇到富文本 HTML -> 转为 Markdown
        assert_eq!(
            resolve_smart_paste_text(false, Some("Hello World"), Some(rich)).as_deref(),
            Some("Hello **World**")
        );
        // 代码块内始终保持纯文本
        assert_eq!(
            resolve_smart_paste_text(true, Some("Hello World"), Some(rich)).as_deref(),
            Some("Hello World")
        );
        // IDE 无语义着色 HTML -> 退回纯文本
        assert_eq!(
            resolve_smart_paste_text(false, Some("let x = 1;"), Some(ide)).as_deref(),
            Some("let x = 1;")
        );
        // 无 HTML -> 直接贴纯文本（含纯空格缩进不被错误裁剪）
        assert_eq!(
            resolve_smart_paste_text(false, Some("纯文本"), None).as_deref(),
            Some("纯文本")
        );
        assert_eq!(
            resolve_smart_paste_text(false, Some("    "), None).as_deref(),
            Some("    ")
        );
        // 仅 HTML 无纯文本（None 或空串）-> 正文区转 Markdown，代码块内不强转返回 None
        assert_eq!(
            resolve_smart_paste_text(false, None, Some(rich)).as_deref(),
            Some("Hello **World**")
        );
        assert_eq!(
            resolve_smart_paste_text(false, Some(""), Some(rich)).as_deref(),
            Some("Hello **World**")
        );
        assert_eq!(resolve_smart_paste_text(true, None, Some(rich)), None);
        // 两者均为空或空串 -> 返回 None
        assert_eq!(resolve_smart_paste_text(false, None, None), None);
        assert_eq!(resolve_smart_paste_text(false, Some(""), Some("")), None);
        assert_eq!(resolve_smart_paste_text(true, Some(""), None), None);
    }

    #[test]
    fn selection_in_code_block_checks_active_and_range_start() {
        use super::is_selection_in_code_block;
        use zeroview_core::{Document, Selection};

        let text = "顶部段落\n```rust\nlet x = 1;\n```\n底部段落";
        let mut doc = Document::new(1, text, None);
        let fence_start = text.find("```rust").unwrap();
        let code_pos = text.find("let x").unwrap();
        let tail_pos = text.find("底部").unwrap();

        // 顶部普通段落 -> false
        doc.set_cursor(0, false);
        assert!(!is_selection_in_code_block(&doc));

        // 代码块内部折叠光标 -> true
        doc.set_cursor(code_pos, false);
        assert!(is_selection_in_code_block(&doc));

        // 选区从代码块起点正向拖到正文（head 在正文，range.start 在代码块）-> true
        doc.selection = Selection {
            anchor: code_pos,
            head: tail_pos + "底部".len(),
        };
        assert!(is_selection_in_code_block(&doc));

        // 选区从正文反向拖到代码块（head 在代码块）-> true
        doc.selection = Selection {
            anchor: tail_pos + "底部".len(),
            head: code_pos,
        };
        assert!(is_selection_in_code_block(&doc));

        // 选区从代码块反向拖到顶部普通段落（head 在 0，range.end 落在代码块内）-> true
        doc.selection = Selection {
            anchor: code_pos,
            head: 0,
        };
        assert!(is_selection_in_code_block(&doc));

        // 选区从顶部普通段落正向拖到代码块内部 -> true
        doc.selection = Selection {
            anchor: 0,
            head: code_pos + 3,
        };
        assert!(is_selection_in_code_block(&doc));

        // 仅选中代码块前一行及末尾换行符、光标停在开围栏行首 -> 不误判为代码块内
        doc.selection = Selection {
            anchor: 0,
            head: fence_start,
        };
        assert!(!is_selection_in_code_block(&doc));
        doc.selection = Selection {
            anchor: fence_start - 1,
            head: fence_start,
        };
        assert!(!is_selection_in_code_block(&doc));
        doc.selection = Selection {
            anchor: fence_start,
            head: 0,
        };
        assert!(!is_selection_in_code_block(&doc));

        // 选区完全在底部普通段落 -> false
        doc.selection = Selection {
            anchor: tail_pos,
            head: tail_pos + "底部".len(),
        };
        assert!(!is_selection_in_code_block(&doc));
    }

    #[test]
    fn clipboard_error_reset_policy_distinguishes_fatal_and_transient_errors() {
        use super::should_reset_clipboard_on_error;

        // 连接级/未知错误必须重置句柄，防止永久持有坏连接
        assert!(should_reset_clipboard_on_error(
            &arboard::Error::ClipboardNotSupported
        ));
        assert!(should_reset_clipboard_on_error(&arboard::Error::Unknown {
            description: "x11 disconnected".into(),
        }));

        // 常规无匹配格式、转换失败或瞬态占用必须保留句柄以保活剪贴板所有权
        assert!(!should_reset_clipboard_on_error(
            &arboard::Error::ContentNotAvailable
        ));
        assert!(!should_reset_clipboard_on_error(
            &arboard::Error::ConversionFailure
        ));
        assert!(!should_reset_clipboard_on_error(
            &arboard::Error::ClipboardOccupied
        ));
    }

    #[test]
    fn table_context_operations_guard_header_and_single_col_and_update_markdown() {
        use super::{
            ActiveTableCell, doc_table_delete_col_at, doc_table_delete_row_at,
            doc_table_insert_col_relative, doc_table_insert_row_relative,
        };
        use zeroview_core::{BlockKind, Document};

        let md = "| A | B |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |";
        let mut doc = Document::new(1, md, None);
        let table_ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, BlockKind::Table { .. }))
            .expect("应解析出表格块");

        let header_c0 = ActiveTableCell {
            block_ix: table_ix,
            is_header: true,
            row_ix: 0,
            col_ix: 0,
        };
        let row0_c0 = ActiveTableCell {
            block_ix: table_ix,
            is_header: false,
            row_ix: 0,
            col_ix: 0,
        };

        // 1. 表头上方拒绝插行、表头拒绝删行
        let before = doc.buffer.text();
        assert!(!doc_table_insert_row_relative(&mut doc, header_c0, false));
        assert!(!doc_table_delete_row_at(&mut doc, header_c0));
        assert_eq!(doc.buffer.text(), before);

        // 2. 表头下方插行 -> 插在第 0 数据行之前
        assert!(doc_table_insert_row_relative(&mut doc, header_c0, true));
        let BlockKind::Table { model, .. } = &doc.blocks[table_ix].kind else {
            panic!("仍应为表格块");
        };
        assert_eq!(model.rows.len(), 3);
        assert_eq!(model.rows[0], vec!["", ""]);
        assert_eq!(model.rows[1], vec!["1", "2"]);
        assert_eq!(model.rows[2], vec!["3", "4"]);

        // 3. 数据行上下插行与删除数据行
        let row1_c0 = ActiveTableCell {
            block_ix: table_ix,
            is_header: false,
            row_ix: 1,
            col_ix: 0,
        };
        assert!(doc_table_insert_row_relative(&mut doc, row1_c0, true));
        let BlockKind::Table { model, .. } = &doc.blocks[table_ix].kind else {
            panic!("仍应为表格块");
        };
        assert_eq!(model.rows.len(), 4);
        assert_eq!(model.rows[2], vec!["", ""]);
        assert_eq!(model.rows[3], vec!["3", "4"]);

        // 删除刚才插入的第 0 行空行
        assert!(doc_table_delete_row_at(&mut doc, row0_c0));
        let BlockKind::Table { model, .. } = &doc.blocks[table_ix].kind else {
            panic!("仍应为表格块");
        };
        assert_eq!(model.rows.len(), 3);
        assert_eq!(model.rows[0], vec!["1", "2"]);

        // 4. 左侧/右侧插列与删列，且仅剩 1 列时拒绝删列
        assert!(doc_table_insert_col_relative(&mut doc, header_c0, false));
        let BlockKind::Table { model, .. } = &doc.blocks[table_ix].kind else {
            panic!("仍应为表格块");
        };
        assert_eq!(model.col_count(), 3);
        assert_eq!(model.headers[1], "A");

        let header_c1 = ActiveTableCell {
            block_ix: table_ix,
            is_header: true,
            row_ix: 0,
            col_ix: 1,
        };
        assert!(doc_table_insert_col_relative(&mut doc, header_c1, true));
        let BlockKind::Table { model, .. } = &doc.blocks[table_ix].kind else {
            panic!("仍应为表格块");
        };
        assert_eq!(model.col_count(), 4);
        assert_eq!(model.headers[1], "A");
        assert_eq!(model.headers[3], "B");

        // 连续删列直至仅剩 1 列，再删必须拒绝
        assert!(doc_table_delete_col_at(&mut doc, header_c0));
        assert!(doc_table_delete_col_at(&mut doc, header_c0));
        assert!(doc_table_delete_col_at(&mut doc, header_c0));
        let BlockKind::Table { model, .. } = &doc.blocks[table_ix].kind else {
            panic!("仍应为表格块");
        };
        assert_eq!(model.col_count(), 1);
        assert!(!doc_table_delete_col_at(&mut doc, header_c0));

        // 5. 大文件首屏只读加载态期间拒绝全部写操作
        doc.is_loading_full = true;
        assert!(!doc_table_insert_row_relative(&mut doc, header_c0, true));
        assert!(!doc_table_insert_col_relative(&mut doc, header_c0, true));
        assert!(!doc_table_delete_row_at(&mut doc, row0_c0));
        assert!(!doc_table_delete_col_at(&mut doc, header_c0));
    }

    #[test]
    fn right_click_cursor_preserves_selection_and_clamps_hidden_prefix() {
        use super::resolve_right_click_cursor_target;
        use zeroview_core::{Document, Selection, ViewMode};

        let mut doc = Document::new(1, "## 标题内容\n普通段落文本", None);
        let para_start = doc.buffer.text().find("普通").unwrap();
        let para_end = para_start + "普通段落".len();
        doc.selection = Selection::new(para_start, para_end);

        // 右键命中既有选区内部（含起止边界）应保留原选区
        assert_eq!(resolve_right_click_cursor_target(&doc, para_start), None);
        assert_eq!(
            resolve_right_click_cursor_target(&doc, para_start + "普通".len()),
            None
        );
        assert_eq!(resolve_right_click_cursor_target(&doc, para_end), None);

        // LivePreview 下右键命中标题隐藏前缀 "## " 内部时应归位至正文起点
        let heading_content_start = "## ".len();
        assert_eq!(
            resolve_right_click_cursor_target(&doc, 0),
            Some(heading_content_start)
        );
        assert_eq!(
            resolve_right_click_cursor_target(&doc, 2),
            Some(heading_content_start)
        );

        // Source 模式下不跳过前缀
        doc.view_mode = ViewMode::Source;
        assert_eq!(resolve_right_click_cursor_target(&doc, 0), Some(0));
    }

    #[test]
    fn first_link_in_markdown_cell_extracts_links_across_br_and_ignores_inline_code() {
        use super::first_link_in_markdown_cell;

        assert_eq!(
            first_link_in_markdown_cell("查看 [官网](https://zeroview.dev) 详情").as_deref(),
            Some("https://zeroview.dev")
        );
        assert_eq!(
            first_link_in_markdown_cell("首行无链<br>次行 [文档](https://docs.rs)").as_deref(),
            Some("https://docs.rs")
        );
        assert_eq!(
            first_link_in_markdown_cell("行内代码 `[假链接](https://nope.test)`"),
            None
        );
        // 图片不能被误判为超链接，且不得遮蔽后续真实超链接
        assert_eq!(first_link_in_markdown_cell("![示例图](pic.png)"), None);
        assert_eq!(
            first_link_in_markdown_cell("![icon](icon.png) [官网](https://zeroview.dev)")
                .as_deref(),
            Some("https://zeroview.dev")
        );
        // 图片徽章链接与空标签链接应正确提取外层 URL
        assert_eq!(
            first_link_in_markdown_cell("[![](badge.png)](https://example.com)").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            first_link_in_markdown_cell("[](https://example.com)").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(first_link_in_markdown_cell("纯文本单元格"), None);
    }

    #[test]
    fn context_menu_block_classification_marks_paragraph_only_for_paragraph_and_blank_line() {
        use super::classify_block_for_context_menu;
        use zeroview_core::Document;

        let md = "---\ntitle: demo\n---\n\n正文段落\n\n## 二级标题\n\n> 引用\n\n- 列表\n\n$$\nx^2\n$$\n\n<div>html</div>\n\n![img](a.png)\n\n---";
        let doc = Document::new(1, md, None);
        for block in &doc.blocks {
            let (heading, quote, list, is_para) = classify_block_for_context_menu(&block.kind);
            match &block.kind {
                zeroview_core::BlockKind::Paragraph { .. }
                | zeroview_core::BlockKind::BlankLine => {
                    assert!(is_para);
                    assert_eq!(heading, None);
                    assert!(!quote && !list);
                }
                zeroview_core::BlockKind::Heading { level, .. } => {
                    assert!(!is_para);
                    assert_eq!(heading, Some(*level));
                }
                zeroview_core::BlockKind::Blockquote { .. } => {
                    assert!(!is_para);
                    assert!(quote);
                }
                zeroview_core::BlockKind::ListItem { .. } => {
                    assert!(!is_para);
                    assert!(list);
                }
                _ => {
                    // Frontmatter / MathBlock / HtmlBlock / ImageBlock / ThematicBreak 等不得误判为正文
                    assert!(!is_para, "特殊块 {:?} 不应被标为正文", block.kind);
                    assert_eq!(heading, None);
                    assert!(!quote && !list);
                }
            }
        }
    }

    #[test]
    fn typewriter_padding_and_center_scroll_math_are_accurate() {
        use super::{compute_typewriter_padding, compute_typewriter_scroll_offset};

        // 关闭打字机模式返回默认留白
        assert_eq!(
            compute_typewriter_padding(800.0, 26.0, false),
            (32.0, 140.0)
        );
        // 开启打字机模式按视口半高动态留白
        let (top, bot) = compute_typewriter_padding(800.0, 26.0, true);
        assert!((top - 387.0).abs() < 0.5);
        assert!((bot - 427.0).abs() < 0.5);
        // 矮视口留白下限钳位（top >= 80, bot = top + 40）
        assert_eq!(compute_typewriter_padding(120.0, 26.0, true), (80.0, 120.0));
        // 未知或极小视口尺寸（<= 40px）安全回退
        assert_eq!(compute_typewriter_padding(0.0, 26.0, true), (260.0, 340.0));
        assert_eq!(compute_typewriter_padding(40.0, 26.0, true), (260.0, 340.0));

        // 光标在视口偏下（line=600..626, vp=0..800 -> vp_mid=400, cursor_mid=613 -> delta=-213）
        let next = compute_typewriter_scroll_offset(-100.0, 600.0, 626.0, 0.0, 800.0, 2000.0);
        assert_eq!(next, Some(-313.0));
        // 非零视口顶部偏移同样精准对齐中线（vp=50..850 -> vp_mid=450, cursor_mid=250 -> delta=+200）
        let shifted = compute_typewriter_scroll_offset(-400.0, 237.0, 263.0, 50.0, 800.0, 2000.0);
        assert_eq!(shifted, Some(-200.0));
        // 1.5px 死区内不重复微抖（delta = 0 与 delta = 1.5）
        assert_eq!(
            compute_typewriter_scroll_offset(-100.0, 387.0, 413.0, 0.0, 800.0, 2000.0),
            None
        );
        assert_eq!(
            compute_typewriter_scroll_offset(-100.0, 385.5, 411.5, 0.0, 800.0, 2000.0),
            None
        );
        // 超过滚动上界钳位到 0.0；已在 0.0 时不再重复返回
        let clamped_top = compute_typewriter_scroll_offset(-50.0, 100.0, 126.0, 0.0, 800.0, 2000.0);
        assert_eq!(clamped_top, Some(0.0));
        assert_eq!(
            compute_typewriter_scroll_offset(0.0, 100.0, 126.0, 0.0, 800.0, 2000.0),
            None
        );
        // 超过滚动下界钳位到 -max_scroll；已在底界不再重复返回
        let clamped_bot =
            compute_typewriter_scroll_offset(-1900.0, 600.0, 626.0, 0.0, 800.0, 2000.0);
        assert_eq!(clamped_bot, Some(-2000.0));
        assert_eq!(
            compute_typewriter_scroll_offset(-2000.0, 600.0, 626.0, 0.0, 800.0, 2000.0),
            None
        );
        // max_scroll <= 0 时安全钳位至 0.0，且视口高度 <= 1.0 直接返回 None
        assert_eq!(
            compute_typewriter_scroll_offset(0.0, 600.0, 626.0, 0.0, 800.0, 0.0),
            None
        );
        assert_eq!(
            compute_typewriter_scroll_offset(-12.0, 600.0, 626.0, 0.0, 800.0, -10.0),
            Some(0.0)
        );
        assert_eq!(
            compute_typewriter_scroll_offset(-100.0, 600.0, 626.0, 0.0, 1.0, 2000.0),
            None
        );
    }

    #[test]
    fn blank_line_height_matches_full_line_height_without_jump() {
        use super::{HeightEstimateCtx, blank_line_height_px, estimate_block_height};

        assert!((blank_line_height_px(16.0, 1.6) - 25.6).abs() < 0.01);
        assert!((blank_line_height_px(10.0, 1.2) - 16.0).abs() < 0.01);

        // 估算高度与空行恒定渲染高度严格一致，不随光标进入/离开而跳变
        let blank = MarkdownBlock {
            id: 0,
            range: 0..0,
            line_range: 0..1,
            kind: BlockKind::BlankLine,
        };
        let ctx = HeightEstimateCtx {
            content_w: 760.0,
            base_sz: 16.0,
            line_height_mult: 1.6,
            line_h: 16.0 * 1.6,
            source_mode: false,
            show_line_numbers_in_code: true,
        };
        assert!(
            (estimate_block_height(&blank, None, ctx) - blank_line_height_px(16.0, 1.6)).abs()
                < 1e-4
        );
    }

    #[test]
    fn ensure_visible_prescroll_skips_in_view_and_targets_center_or_top_when_offscreen() {
        use super::compute_ensure_visible_prescroll;

        // 块已完全在当前视口 [1000, 1800] 内：常规模式与打字机模式均不触发跨屏预滚动
        assert_eq!(
            compute_ensure_visible_prescroll(1000.0, 800.0, 1200.0, 40.0, 5000.0, false),
            None
        );
        assert_eq!(
            compute_ensure_visible_prescroll(1000.0, 800.0, 1200.0, 40.0, 5000.0, true),
            None
        );

        // 超高块已部分覆盖视口时不硬拉回块顶
        assert_eq!(
            compute_ensure_visible_prescroll(1000.0, 800.0, 600.0, 1500.0, 5000.0, false),
            None
        );

        // 跨屏跳回上方离屏块（block=100..140, scrolled=3000）：常规模式预滚至 block_top
        assert_eq!(
            compute_ensure_visible_prescroll(3000.0, 800.0, 100.0, 40.0, 5000.0, false),
            Some(100.0)
        );
        // 跨屏跳往下方离屏块（block=4200..4240, scrolled=1000）：
        // 常规模式预滚至 block_top=4200；打字机模式直接预居中至 4200 + 20 - 400 = 3820
        assert_eq!(
            compute_ensure_visible_prescroll(1000.0, 800.0, 4200.0, 40.0, 5000.0, false),
            Some(4200.0)
        );
        assert_eq!(
            compute_ensure_visible_prescroll(1000.0, 800.0, 4200.0, 40.0, 5000.0, true),
            Some(3820.0)
        );

        // 上下界钳位：靠文档顶部打字机预居中不小于 0，靠文档底部不超过 max_scroll
        assert_eq!(
            compute_ensure_visible_prescroll(2000.0, 800.0, 50.0, 40.0, 5000.0, true),
            Some(0.0)
        );
        assert_eq!(
            compute_ensure_visible_prescroll(0.0, 800.0, 5200.0, 40.0, 5000.0, false),
            Some(5000.0)
        );
        // 无效视口高度直接返回 None
        assert_eq!(
            compute_ensure_visible_prescroll(1000.0, 0.0, 4200.0, 40.0, 5000.0, true),
            None
        );
    }

    #[test]
    fn hidden_prefix_clamp_protects_heading_list_quote_and_preserves_source_mode() {
        use super::clamp_offset_out_of_hidden_prefix;
        use zeroview_core::{Document, ViewMode};

        let md = "## 二级标题\n- 列表项\n> 引用正文\n普通段落";
        let mut doc = Document::new(1, md, None);
        let heading_content = "## ".len();
        let list_line_start = doc.buffer.line_byte_range(1).start;
        let list_content = list_line_start + "- ".len();
        let quote_line_start = doc.buffer.line_byte_range(2).start;
        let quote_content = quote_line_start + "> ".len();
        let para_line_start = doc.buffer.line_byte_range(3).start;

        // LivePreview 下：文档首 / 大纲跳转 / 跨行落入标题、列表、引用隐藏前缀时均自动避让到可见正文起点
        assert_eq!(clamp_offset_out_of_hidden_prefix(&doc, 0), heading_content);
        assert_eq!(clamp_offset_out_of_hidden_prefix(&doc, 2), heading_content);
        assert_eq!(
            clamp_offset_out_of_hidden_prefix(&doc, heading_content + "二".len()),
            heading_content + "二".len()
        );
        assert_eq!(
            clamp_offset_out_of_hidden_prefix(&doc, list_line_start),
            list_content
        );
        assert_eq!(
            clamp_offset_out_of_hidden_prefix(&doc, quote_line_start),
            quote_content
        );
        assert_eq!(
            clamp_offset_out_of_hidden_prefix(&doc, para_line_start),
            para_line_start
        );

        // Source 模式下必须保留原始偏移（包括 0 与各语法前缀首字节）
        doc.view_mode = ViewMode::Source;
        assert_eq!(clamp_offset_out_of_hidden_prefix(&doc, 0), 0);
        assert_eq!(
            clamp_offset_out_of_hidden_prefix(&doc, list_line_start),
            list_line_start
        );
        assert_eq!(
            clamp_offset_out_of_hidden_prefix(&doc, quote_line_start),
            quote_line_start
        );
    }

    #[test]
    fn hit_test_and_mode_switch_clamp_top_padding_and_empty_prefix_lines() {
        use super::{
            LineLayoutRecord, clamp_collapsed_cursor_after_mode_switch, hit_test_in_records,
            index_in_record,
        };
        use gpui::{Bounds, point, px, size};
        use smallvec::SmallVec;
        use zeroview_core::{Document, ProjectedLine, Selection, ViewMode};

        // 首行为空标题，后续为空列表与空引用（wrapped_lines 均为空）
        let md = "## \n- \n> ";
        let mut doc = Document::new(1, md, None);
        let r0 = doc.buffer.line_byte_range(0);
        let r1 = doc.buffer.line_byte_range(1);
        let r2 = doc.buffer.line_byte_range(2);
        let make_empty_record =
            |line_index: usize, range: std::ops::Range<usize>, y: f32| LineLayoutRecord {
                line_index,
                buffer_range: range.clone(),
                projected: ProjectedLine::project(
                    "",
                    range.start,
                    0,
                    false,
                    &Selection::collapsed(range.end),
                    false,
                    0,
                ),
                bounds: Bounds::new(point(px(40.0), px(y)), size(px(600.0), px(28.0))),
                line_height: px(28.0),
                wrapped_lines: SmallVec::new(),
            };
        let records = vec![
            make_empty_record(0, r0.clone(), 380.0),
            make_empty_record(1, r1.clone(), 412.0),
            make_empty_record(2, r2.clone(), 444.0),
        ];

        // 1. LivePreview 下点击打字机顶部留白（y < records[0].top）应落至首行 `## ` 后的 content_start
        assert_eq!(
            hit_test_in_records(&doc, &records, point(px(100.0), px(20.0))),
            r0.end
        );
        // 2. 点击空标题 `## ` / 空列表 `- ` / 空引用 `> ` 均落至各自 content_start 而非 line_start
        assert_eq!(
            index_in_record(&doc, &records[0], point(px(50.0), px(390.0))),
            r0.end
        );
        assert_eq!(
            index_in_record(&doc, &records[1], point(px(50.0), px(420.0))),
            r1.end
        );
        assert_eq!(
            index_in_record(&doc, &records[2], point(px(50.0), px(450.0))),
            r2.end
        );

        // 3. Source 模式下点击顶部留白与空标题行保留原生 line_start
        doc.view_mode = ViewMode::Source;
        assert_eq!(
            hit_test_in_records(&doc, &records, point(px(100.0), px(20.0))),
            0
        );
        assert_eq!(
            index_in_record(&doc, &records[1], point(px(50.0), px(420.0))),
            r1.start
        );

        // 4. 从 Source 模式光标停在 `#` 前切回 LivePreview：折叠选区自动归位，非空选区保留原选区
        let mut switch_doc = Document::new(2, "# 标题\n正文", None);
        switch_doc.view_mode = ViewMode::Source;
        switch_doc.set_cursor(0, false);
        switch_doc.toggle_view_mode();
        clamp_collapsed_cursor_after_mode_switch(&mut switch_doc);
        assert_eq!(switch_doc.cursor_byte(), "# ".len());

        switch_doc.view_mode = ViewMode::Source;
        switch_doc.selection = Selection::new(0, 4);
        switch_doc.toggle_view_mode();
        clamp_collapsed_cursor_after_mode_switch(&mut switch_doc);
        assert_eq!(switch_doc.selection, Selection::new(0, 4));
    }

    #[test]
    fn strict_link_at_display_offset_filters_empty_and_whitespace_targets() {
        use super::strict_link_at_display_offset;
        use zeroview_core::{ProjectedLine, Selection};

        // 空目标 `[文本]()` 与空白目标 `[文本](   )` 必须被过滤返回 None
        for line in ["前缀 [文本]() 后缀", "前缀 [文本](   ) 后缀"] {
            let proj =
                ProjectedLine::project(line, 0, 0, false, &Selection::collapsed(0), false, 0);
            let label_start = proj.display_text.find("文本").unwrap();
            assert_eq!(
                strict_link_at_display_offset(&proj, label_start),
                None,
                "空链接目标 {line:?} 不应暴露有效 link_url"
            );
        }

        // 合法链接精确命中链接文字内部返回 URL，紧邻右侧边界外返回 None
        let valid = "前缀 [官网](https://zeroview.dev) 后缀";
        let proj = ProjectedLine::project(valid, 0, 0, false, &Selection::collapsed(0), false, 0);
        let start = proj.display_text.find("官网").unwrap();
        let end = start + "官网".len();
        assert_eq!(
            strict_link_at_display_offset(&proj, start).as_deref(),
            Some("https://zeroview.dev")
        );
        assert_eq!(strict_link_at_display_offset(&proj, end), None);
        assert_eq!(strict_link_at_display_offset(&proj, 0), None);
    }

    #[test]
    fn copy_image_on_drop_false_builds_direct_refs_without_copying_files() {
        use super::build_direct_drop_image_snippet;

        let root =
            std::env::temp_dir().join(format!("zv_drop_no_copy_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let doc_dir = root.join("docs");
        let assets_dir = doc_dir.join("assets");
        let doc_path = doc_dir.join("note.md");
        let src_dir = root.join("pics");
        std::fs::create_dir_all(&doc_dir).unwrap();
        std::fs::create_dir_all(&src_dir).unwrap();

        let img1 = src_dir.join("my chart.png");
        let img2 = doc_dir.join("banner[v1].png");
        std::fs::write(&img1, b"fake-png-1").unwrap();
        std::fs::write(&img2, b"fake-png-2").unwrap();

        let (refs, snippet) =
            build_direct_drop_image_snippet(&[img1.clone(), img2.clone()], Some(&doc_path));

        // 绝不创建 assets 复制目录，也不移动或复制源文件
        assert!(
            !assets_dir.exists(),
            "copy_image_on_drop=false 不应创建 assets 目录"
        );
        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0], "![my chart](<../pics/my chart.png>)");
        assert_eq!(refs[1], "![banner\\[v1\\]](banner[v1].png)");
        assert_eq!(
            snippet,
            "![my chart](<../pics/my chart.png>)\n![banner\\[v1\\]](banner[v1].png)\n"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn fitted_image_box_f32_scales_wide_tall_and_rejects_invalid_sizes() {
        use super::fitted_image_box_f32;

        // 宽图按 max_w 缩放
        let (w1, h1) = fitted_image_box_f32((1600.0, 800.0), 800.0, 460.0).unwrap();
        assert!((w1 - 800.0).abs() < 0.5);
        assert!((h1 - 400.0).abs() < 0.5);

        // 竖图触及 max_h 后再等比缩宽
        let (w2, h2) = fitted_image_box_f32((400.0, 1200.0), 800.0, 460.0).unwrap();
        assert!((h2 - 460.0).abs() < 0.5);
        assert!((w2 - 460.0 / 3.0).abs() < 0.5);

        // 零/负/NaN 固有尺寸返回 None
        assert_eq!(fitted_image_box_f32((0.0, 100.0), 800.0, 460.0), None);
        assert_eq!(fitted_image_box_f32((-10.0, 100.0), 800.0, 460.0), None);
        assert_eq!(fitted_image_box_f32((f32::NAN, 100.0), 800.0, 460.0), None);
    }

    #[test]
    fn multi_segment_display_offset_mapping_handles_br_newlines_accurately() {
        use super::{hit_wrapped_segment_by_y, locate_visual_row_segment, locate_wrapped_segment};

        // 模拟 "第一行\n\n第三行" 三段（字节长度 9, 0, 9，段高 24, 24, 48，其中第 3 段软折两行）
        let segs = [(9usize, 24.0f32), (0, 24.0), (9, 48.0)];
        assert_eq!(locate_wrapped_segment(&segs, 0), (0, 0, 0.0));
        assert_eq!(locate_wrapped_segment(&segs, 9), (0, 9, 0.0));
        // 索引 10 位于第 2 段（空行）
        assert_eq!(locate_wrapped_segment(&segs, 10), (1, 0, 24.0));
        // 索引 11..=20 位于第 3 段
        assert_eq!(locate_wrapped_segment(&segs, 11), (2, 0, 48.0));
        assert_eq!(locate_wrapped_segment(&segs, 20), (2, 9, 48.0));
        // 越界偏移安全钳位至末段末尾
        assert_eq!(locate_wrapped_segment(&segs, 99), (2, 9, 48.0));
        assert_eq!(locate_wrapped_segment(&[], 5), (0, 0, 0.0));

        // Y 坐标命中测试（含非严格钳位与严格越界拒绝）
        assert_eq!(
            hit_wrapped_segment_by_y(&segs, 10.0, false),
            Some((0, 0, 0.0))
        );
        assert_eq!(
            hit_wrapped_segment_by_y(&segs, 30.0, false),
            Some((1, 10, 24.0))
        );
        assert_eq!(
            hit_wrapped_segment_by_y(&segs, 70.0, false),
            Some((2, 11, 48.0))
        );
        assert_eq!(
            hit_wrapped_segment_by_y(&segs, -5.0, false),
            Some((0, 0, 0.0))
        );
        assert_eq!(
            hit_wrapped_segment_by_y(&segs, 120.0, false),
            Some((2, 11, 48.0))
        );
        assert_eq!(hit_wrapped_segment_by_y(&segs, -5.0, true), None);
        assert_eq!(hit_wrapped_segment_by_y(&segs, 96.0, true), None);
        assert_eq!(hit_wrapped_segment_by_y(&segs, 120.0, true), None);
        assert_eq!(hit_wrapped_segment_by_y(&[], 10.0, false), None);

        // 跨 `<br>` 分段视觉行步进映射：第 0 段折 2 行、第 1 段空行 1 行、第 2 段折 2 行
        let row_segs = [(12usize, 2usize), (0, 1), (9, 2)];
        assert_eq!(locate_visual_row_segment(&row_segs, 0), Some((0, 0, 0)));
        assert_eq!(locate_visual_row_segment(&row_segs, 1), Some((0, 0, 1)));
        assert_eq!(locate_visual_row_segment(&row_segs, 2), Some((1, 13, 0)));
        assert_eq!(locate_visual_row_segment(&row_segs, 3), Some((2, 14, 0)));
        assert_eq!(locate_visual_row_segment(&row_segs, 4), Some((2, 14, 1)));
        assert_eq!(locate_visual_row_segment(&row_segs, 5), None);
    }

    #[test]
    fn runs_signature_distinguishes_font_features_and_extracts_inline_images() {
        use super::{
            HeightEstimateCtx, LiveLineRunStyle, build_projected_line_runs,
            compute_inline_strip_img_size, estimate_block_height, extract_inline_images_from_line,
            runs_signature,
        };
        use crate::html_render::ImgStyleHints;
        use gpui::{Font, FontFeatures, TextRun};
        use std::sync::Arc;
        use zeroview_core::{Document, LineProjectionOpts, ProjectedLine, Selection};

        // 1. runs_signature 必须对 FontFeatures 敏感，避免上下标 OpenType 特性串缓存
        let f1 = gpui::font("Inter");
        let mut f2 = gpui::font("Inter");
        f2.features = FontFeatures(Arc::new(vec![("sups".to_string(), 1)]));
        let mut f3 = gpui::font("Inter");
        f3.features = FontFeatures(Arc::new(vec![("subs".to_string(), 1)]));
        let mk = |font: Font| {
            vec![TextRun {
                len: 3,
                font,
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            }]
        };
        let r1 = mk(f1);
        let r2 = mk(f2);
        let r3 = mk(f3);
        assert_ne!(runs_signature(&r1), runs_signature(&r2));
        assert_ne!(runs_signature(&r2), runs_signature(&r3));

        // 2. 降级态上下标（中文）附加 OpenType sups/subs 与柔和主题色；Unicode 替换态与行内图芯片样式正确
        let body_font = gpui::font("Inter");
        let mono_font = gpui::font("Menlo");
        let subsup_col = gpui::hsla(0.0, 0.0, 0.65, 1.0);
        let link_col = gpui::hsla(0.6, 0.8, 0.6, 1.0);
        let code_bg = gpui::hsla(0.0, 0.0, 0.2, 1.0);
        let style = LiveLineRunStyle {
            font: &body_font,
            italic_font: &body_font,
            mono_font: &mono_font,
            base_color: gpui::hsla(0.0, 0.0, 0.9, 1.0),
            marker_color: gpui::hsla(0.0, 0.0, 0.5, 1.0),
            link_color: link_col,
            subsup_color: subsup_col,
            inline_code_bg: code_bg,
            highlight_bg: gpui::hsla(0.2, 0.7, 0.7, 0.2),
            caret_color: gpui::hsla(0.6, 0.9, 0.5, 1.0),
            find_highlight_bg: gpui::hsla(0.15, 0.8, 0.6, 0.25),
            active_find_highlight_bg: gpui::hsla(0.1, 0.9, 0.5, 0.36),
        };
        let rich = "前 <sup>注</sup> <sub>明</sub> H~2~O ![标](a.png)";
        let proj = ProjectedLine::project_with_options(
            rich,
            0,
            &Selection::collapsed(0),
            LineProjectionOpts {
                reveal_prefix_on_cursor: true,
                reveal_inline_on_cursor: true,
                ..Default::default()
            },
        );
        let rich_runs = build_projected_line_runs(&proj, &[], None, None, &style);
        let find_run_for = |needle: &str| -> &TextRun {
            let start = proj.display_text.find(needle).expect("needle in display");
            let mut off = 0usize;
            for r in &rich_runs {
                if start >= off && start < off + r.len {
                    return r;
                }
                off += r.len;
            }
            panic!("run not found for {needle}");
        };
        let sup_run = find_run_for("注");
        assert!(
            sup_run
                .font
                .features
                .0
                .iter()
                .any(|(tag, v)| tag == "sups" && *v == 1)
        );
        assert_eq!(sup_run.color, subsup_col);

        let sub_run = find_run_for("明");
        assert!(
            sub_run
                .font
                .features
                .0
                .iter()
                .any(|(tag, v)| tag == "subs" && *v == 1)
        );
        assert_eq!(sub_run.color, subsup_col);

        // `~2~` 已被 Unicode 替换为 `₂`（is_replaced = true），不叠加多余 subs 特性
        let unicode_sub_run = find_run_for("₂");
        assert!(unicode_sub_run.font.features.0.is_empty());

        let img_run = find_run_for("标");
        assert_eq!(img_run.color, link_col);
        assert_eq!(img_run.background_color, Some(code_bg.opacity(0.75)));

        // 3. 行内图片提取：覆盖 Markdown 行内图、嵌套徽章链接、自闭合 HTML <img /> 与 HTML5 无斜杠 <img>
        let line = concat!(
            "看 ![徽章](https://a.test/b.svg) 与 ",
            "[![Build](https://img.shields.io/badge/build-pass-green)](https://ci.test) 与 ",
            "<img src=\"pic.png\" alt=\"图\" style=\"zoom: 50%\" /> 与 ",
            "<img src=\"banner.jpg\" alt=\"横幅\" width=\"320\">"
        );
        let specs = extract_inline_images_from_line(line, 100);
        assert_eq!(specs.len(), 4);

        assert_eq!(specs[0].url, "https://a.test/b.svg");
        assert_eq!(specs[0].alt, "徽章");
        assert_eq!(
            &line[specs[0].full_range.start - 100..specs[0].full_range.end - 100],
            "![徽章](https://a.test/b.svg)"
        );

        assert_eq!(
            specs[1].url,
            "https://img.shields.io/badge/build-pass-green"
        );
        assert_eq!(specs[1].alt, "Build");
        assert_eq!(
            &line[specs[1].full_range.start - 100..specs[1].full_range.end - 100],
            "![Build](https://img.shields.io/badge/build-pass-green)"
        );

        assert_eq!(specs[2].url, "pic.png");
        assert_eq!(specs[2].alt, "图");
        assert!((specs[2].style_hints.zoom.unwrap() - 0.5).abs() < 0.001);

        assert_eq!(specs[3].url, "banner.jpg");
        assert_eq!(specs[3].alt, "横幅");
        assert!(specs[3].style_hints.width.is_some());

        // 行内代码中的图片语法与空 URL 必须被过滤
        assert!(
            extract_inline_images_from_line("`![代码](a.png)` `<img src=\"b.png\">`", 0).is_empty()
        );
        assert!(
            extract_inline_images_from_line("![空]() <img src=\"   \" alt=\"空\">", 0).is_empty()
        );

        // 4. 预览带单图高度超 240px 时必须等比同步缩宽防变形
        let (w, h) =
            compute_inline_strip_img_size((600.0, 1200.0), &ImgStyleHints::default(), 800.0);
        assert!((h - 240.0).abs() < 0.5);
        assert!((w - 120.0).abs() < 0.5);

        // 5. estimate_block_height 在 LivePreview 下为含行内图片的段落追加预估预览带高度，Source 模式不追加
        let doc_img = Document::new(1, "前文 ![图](a.png) 后文", None);
        let doc_plain = Document::new(2, "前文 普通文字后文", None);
        let live_ctx = HeightEstimateCtx {
            content_w: 760.0,
            base_sz: 16.0,
            line_height_mult: 1.6,
            line_h: 25.6,
            source_mode: false,
            show_line_numbers_in_code: true,
        };
        let src_ctx = HeightEstimateCtx {
            source_mode: true,
            ..live_ctx
        };
        let h_img = estimate_block_height(&doc_img.blocks[0], Some(&doc_img.buffer), live_ctx);
        let h_plain =
            estimate_block_height(&doc_plain.blocks[0], Some(&doc_plain.buffer), live_ctx);
        assert!(h_img >= h_plain + 100.0);
        assert!(
            (estimate_block_height(&doc_img.blocks[0], Some(&doc_img.buffer), src_ctx)
                - estimate_block_height(&doc_plain.blocks[0], Some(&doc_plain.buffer), src_ctx))
            .abs()
                < 0.01
        );
    }

    #[test]
    fn oversized_line_prunes_inline_image_hint_and_chunk_boundary_scan_is_exact() {
        use super::{
            HeightEstimateCtx, buffer_line_has_inline_image_hint, chunks_have_inline_image_hint,
            estimate_block_height,
        };
        use zeroview_core::{Document, INLINE_PARSE_MAX_BYTES};

        // 1. 超过 INLINE_PARSE_MAX_BYTES 的压缩长行即使包含 `![a](b.png)` 也必须 O(1) 剪枝，不误加 120px 预估高
        let long_with_img = format!("![a](b.png) {}", "x".repeat(INLINE_PARSE_MAX_BYTES + 32));
        let long_plain = format!("plain_text! {}", "x".repeat(INLINE_PARSE_MAX_BYTES + 32));
        let doc_long_img = Document::new(10, &long_with_img, None);
        let doc_long_plain = Document::new(11, &long_plain, None);
        assert!(
            !buffer_line_has_inline_image_hint(&doc_long_img.buffer, 0),
            "超过 INLINE_PARSE_MAX_BYTES 的超长行必须剪枝返回 false"
        );
        let ctx = HeightEstimateCtx {
            content_w: 760.0,
            base_sz: 16.0,
            line_height_mult: 1.6,
            line_h: 25.6,
            source_mode: false,
            show_line_numbers_in_code: true,
        };
        let h_long_img =
            estimate_block_height(&doc_long_img.blocks[0], Some(&doc_long_img.buffer), ctx);
        let h_long_plain =
            estimate_block_height(&doc_long_plain.blocks[0], Some(&doc_long_plain.buffer), ctx);
        assert!(
            (h_long_img - h_long_plain).abs() < 0.01,
            "超长行不应因行内图片特征误加 120px（实际 {h_long_img} vs {h_long_plain}）"
        );

        // 2. 跨 chunk 边界（含 1 字节碎片）零拷贝扫描精确命中 `![` 与 `<img` 且不误判 `<imgx`
        let md_chunks: [&[u8]; 3] = [b"hello !", b"[alt](", b"a.png)"];
        let md_len: usize = md_chunks.iter().map(|c| c.len()).sum();
        assert!(chunks_have_inline_image_hint(md_chunks, md_len, 0));

        let html_chunks: [&[u8]; 4] = [b"pre <i", b"m", b"g", b" src=\"a.png\">"];
        let html_len: usize = html_chunks.iter().map(|c| c.len()).sum();
        assert!(chunks_have_inline_image_hint(html_chunks, html_len, 0));

        let false_tag: [&[u8]; 2] = [b"pre <img", b"x src=\"a.png\">"];
        let false_len: usize = false_tag.iter().map(|c| c.len()).sum();
        assert!(!chunks_have_inline_image_hint(false_tag, false_len, 0));

        // 3. 恰好在 prefix_len 之前的图片标记会被跳过，正文内的正常命中
        let prefixed: [&[u8]; 2] = [b"> ", b"![ok](x.png)"];
        let pref_len: usize = prefixed.iter().map(|c| c.len()).sum();
        assert!(chunks_have_inline_image_hint(prefixed, pref_len, 2));
    }

    #[test]
    fn code_gutter_width_scales_with_line_digits_and_has_min_floor() {
        use super::{
            HeightEstimateCtx, VirtualKey, VirtualScrollModel, compute_code_gutter_width,
            estimate_block_height,
        };
        use zeroview_core::Document;

        // 1. 1/2/3/4 位行数宽度验证与 34px 最小下限
        let w_zero = compute_code_gutter_width(0, 8.0);
        let w_one_digit = compute_code_gutter_width(5, 8.0);
        let w_two_digits = compute_code_gutter_width(99, 8.0);
        let w_three_digits = compute_code_gutter_width(150, 8.0);
        let w_four_digits = compute_code_gutter_width(1200, 8.0);
        assert!(w_zero >= 34.0);
        assert!((w_one_digit - 34.0).abs() < 1e-4);
        assert!((w_two_digits - w_one_digit).abs() < 1e-4);
        assert!(w_three_digits > w_two_digits);
        assert!(w_four_digits > w_three_digits);
        // 极小等宽字宽下仍受 34px 最小下限保护
        assert!((compute_code_gutter_width(5, 4.0) - 34.0).abs() < 1e-4);

        // 2. 开启/关闭 show_line_numbers_in_code 时，宽代码行因扣除行号列宽度触发额外折行估算
        let wide_code = format!("```rust\n{}\n```\n", "a".repeat(60));
        let doc = Document::new(1, &wide_code, None);
        let ctx_no_ln = HeightEstimateCtx {
            content_w: 500.0,
            base_sz: 16.0,
            line_height_mult: 1.6,
            line_h: 25.6,
            source_mode: false,
            show_line_numbers_in_code: false,
        };
        let ctx_with_ln = HeightEstimateCtx {
            show_line_numbers_in_code: true,
            ..ctx_no_ln
        };
        let h_no_ln = estimate_block_height(&doc.blocks[0], Some(&doc.buffer), ctx_no_ln);
        let h_with_ln = estimate_block_height(&doc.blocks[0], Some(&doc.buffer), ctx_with_ln);
        assert!(
            h_with_ln > h_no_ln,
            "开启行号扣除行号列宽度后，临界宽代码行应估算更高（with_ln={h_with_ln}, no_ln={h_no_ln}）"
        );

        // 3. VirtualScrollModel::ensure 在切换 show_line_numbers_in_code 时必须使旧高度缓存失效并重算
        let mut vmodel = VirtualScrollModel::default();
        let key_no_ln = VirtualKey {
            font_bits: ctx_no_ln.base_sz.to_bits(),
            line_h_bits: ctx_no_ln.line_h.to_bits(),
            width_q: (ctx_no_ln.content_w * 4.0).round() as u32,
            source_mode: false,
            show_line_numbers_in_code: false,
        };
        let key_with_ln = VirtualKey {
            show_line_numbers_in_code: true,
            ..key_no_ln
        };
        vmodel.ensure(
            key_no_ln,
            doc.edit_revision,
            doc.last_block_edit,
            &doc.blocks,
            &doc.buffer,
            ctx_no_ln,
            0.0,
        );
        let cached_no_ln = vmodel.height_of(0);
        assert!((cached_no_ln - h_no_ln).abs() < 0.01);

        vmodel.ensure(
            key_with_ln,
            doc.edit_revision,
            doc.last_block_edit,
            &doc.blocks,
            &doc.buffer,
            ctx_with_ln,
            0.0,
        );
        let cached_with_ln = vmodel.height_of(0);
        assert!(
            (cached_with_ln - h_with_ln).abs() < 0.01 && cached_with_ln > cached_no_ln,
            "切换代码块行号开关后虚拟滚动模型必须重算高度（cached_with_ln={cached_with_ln}, cached_no_ln={cached_no_ln}）"
        );
    }

    #[test]
    fn expand_image_save_folder_resolves_filename_template_and_fallbacks() {
        use std::path::Path;
        // 合法模板与相对路径
        assert_eq!(
            expand_image_save_folder("${filename}.assets", Some(Path::new("/docs/my-note.md"))),
            "my-note.assets"
        );
        assert_eq!(
            expand_image_save_folder(
                "./${filename}.assets",
                Some(Path::new("/docs/中文 笔记.md"))
            ),
            "./中文 笔记.assets"
        );
        assert_eq!(
            expand_image_save_folder("./images/sub", Some(Path::new("/docs/a.md"))),
            "./images/sub"
        );
        assert_eq!(
            expand_image_save_folder(".", Some(Path::new("/docs/a.md"))),
            "."
        );
        assert_eq!(
            expand_image_save_folder("./", Some(Path::new("/docs/a.md"))),
            "."
        );
        assert_eq!(
            expand_image_save_folder("${filename}.assets", None),
            "untitled.assets"
        );
        assert_eq!(
            expand_image_save_folder("   ", Some(Path::new("/docs/a.md"))),
            "./assets"
        );

        // 纯扩展名点文件与全点主干 -> 回退 untitled
        assert_eq!(
            expand_image_save_folder("${filename}.assets", Some(Path::new("/docs/.md"))),
            "untitled.assets"
        );
        assert_eq!(
            expand_image_save_folder("${filename}.assets", Some(Path::new("/docs/...md"))),
            "untitled.assets"
        );
        assert_eq!(
            expand_image_save_folder("${filename}.assets", Some(Path::new("/docs/..md"))),
            "untitled.assets"
        );

        // 根路径逃逸、路径穿越、Windows 盘符、纯斜杠与控制字符 -> 统一安全回退 "./assets"
        for unsafe_dir in [
            "/${filename}.assets",
            "/.assets",
            "/assets",
            "../outside",
            "a/../../b",
            "..\\outside",
            "C:\\assets",
            "///",
            "assets/\0evil",
            "assets\nnewline",
        ] {
            assert_eq!(
                expand_image_save_folder(unsafe_dir, Some(Path::new("/docs/a.md"))),
                "./assets",
                "非法图片保存目录 `{unsafe_dir}` 应被拦截并回退 ./assets"
            );
        }
    }

    #[test]
    fn block_drag_handle_gate_respects_mode_loading_and_unit_head() {
        let src = "\
---
title: test
---

# 标题一

第一行
第二行

- 父项
  - 子项

| A | B |
| --- | --- |
| 1 | 2 |
";
        let doc = zeroview_core::Document::new(1, src, None);
        let base_gate = BlockHandleGate {
            view_mode: zeroview_core::ViewMode::LivePreview,
            is_loading_full: false,
            has_table_drag: false,
            has_scrollbar_drag: false,
            is_selecting: false,
            has_active_table_source: false,
            mermaid_pan_active: false,
            active_source_block: None,
            active_drag_head: None,
        };

        // 0: Frontmatter, 1: BlankLine -> 禁止挂载
        assert!(!block_drag_handle_allowed(&doc.blocks, 0, base_gate));
        assert!(!block_drag_handle_allowed(&doc.blocks, 1, base_gate));

        // 2: Heading -> 允许
        assert!(block_drag_handle_allowed(&doc.blocks, 2, base_gate));
        // 4: 多行段落首块允许；5: 段落次行禁止挂载独立手柄
        assert!(block_drag_handle_allowed(&doc.blocks, 4, base_gate));
        assert!(!block_drag_handle_allowed(&doc.blocks, 5, base_gate));

        // 嵌套列表父项与子项均在各自首块允许
        let list_parent_ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, BlockKind::ListItem { indent: 0, .. }))
            .unwrap();
        let list_child_ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, BlockKind::ListItem { indent: 1, .. }))
            .unwrap();
        assert!(block_drag_handle_allowed(
            &doc.blocks,
            list_parent_ix,
            base_gate
        ));
        assert!(block_drag_handle_allowed(
            &doc.blocks,
            list_child_ix,
            base_gate
        ));

        // 源码模式 / 加载态 / 表格或滚动条拖动 / 框选 / 表格源码卡均禁止
        assert!(!block_drag_handle_allowed(
            &doc.blocks,
            2,
            BlockHandleGate {
                view_mode: zeroview_core::ViewMode::Source,
                ..base_gate
            }
        ));
        assert!(!block_drag_handle_allowed(
            &doc.blocks,
            2,
            BlockHandleGate {
                is_loading_full: true,
                ..base_gate
            }
        ));
        assert!(!block_drag_handle_allowed(
            &doc.blocks,
            2,
            BlockHandleGate {
                has_table_drag: true,
                ..base_gate
            }
        ));
        assert!(!block_drag_handle_allowed(
            &doc.blocks,
            2,
            BlockHandleGate {
                has_scrollbar_drag: true,
                ..base_gate
            }
        ));
        assert!(!block_drag_handle_allowed(
            &doc.blocks,
            2,
            BlockHandleGate {
                is_selecting: true,
                ..base_gate
            }
        ));
        assert!(!block_drag_handle_allowed(
            &doc.blocks,
            2,
            BlockHandleGate {
                has_active_table_source: true,
                ..base_gate
            }
        ));
        assert!(!block_drag_handle_allowed(
            &doc.blocks,
            2,
            BlockHandleGate {
                mermaid_pan_active: true,
                ..base_gate
            }
        ));

        // 处于表格源码卡时该表格本身禁止挂载
        let table_ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, BlockKind::Table { .. }))
            .unwrap();
        assert!(block_drag_handle_allowed(&doc.blocks, table_ix, base_gate));
        assert!(!block_drag_handle_allowed(
            &doc.blocks,
            table_ix,
            BlockHandleGate {
                active_source_block: Some(table_ix),
                ..base_gate
            }
        ));

        // 拖动进行中仅保留源首块手柄
        assert!(block_drag_handle_allowed(
            &doc.blocks,
            4,
            BlockHandleGate {
                active_drag_head: Some(4),
                ..base_gate
            }
        ));
        assert!(!block_drag_handle_allowed(
            &doc.blocks,
            2,
            BlockHandleGate {
                active_drag_head: Some(4),
                ..base_gate
            }
        ));
    }

    #[test]
    fn resolve_block_tap_selection_covers_full_semantic_unit_without_trailing_newline() {
        let src = "# 标题\n\n第一行\n第二行\n\n- 父项\n  - 子项\n";
        let doc = zeroview_core::Document::new(1, src, None);

        // 轻点多行段落首块 -> 选中两行完整字节区间（不含末尾 `\n`）
        let para_ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, BlockKind::Paragraph { .. }))
            .unwrap();
        let para_range = resolve_block_tap_selection_range(&doc.blocks, para_ix).unwrap();
        assert_eq!(doc.buffer.slice_string(para_range), "第一行\n第二行");

        // 轻点嵌套列表父项 -> 选中整棵子树
        let list_ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, BlockKind::ListItem { indent: 0, .. }))
            .unwrap();
        let list_range = resolve_block_tap_selection_range(&doc.blocks, list_ix).unwrap();
        assert_eq!(doc.buffer.slice_string(list_range), "- 父项\n  - 子项");

        // 空行无对应选区
        assert!(resolve_block_tap_selection_range(&doc.blocks, 1).is_none());
    }

    #[test]
    fn collect_visible_drop_items_bounds_merges_multiblock_units_and_handles_window_clipping() {
        let src = "第一行\n第二行\n\n- 父项\n  - 子项\n\n尾段\n";
        let doc = zeroview_core::Document::new(1, src, None);
        let drop_items = zeroview_core::build_editor_drop_items(&doc.blocks, 0);
        assert_eq!(drop_items.len(), 3);

        // 模拟每个块的未滚动内容纵坐标（每块 30px 高，间隔 0）
        let geom = collect_visible_drop_items_bounds(&drop_items, 1..6, -15.0, |b| {
            let top = (b as f32) * 30.0 + 100.0;
            Some((top, top + 30.0))
        });

        // item 0 (blocks 0..2) 被 win_range.start = 1 截断半截，保留 block 1 的可见区间，且 block_start 保持 0
        assert_eq!(geom.len(), 2);
        assert_eq!(geom[0].item_ix, 0);
        assert_eq!(geom[0].block_start, 0);
        assert!((geom[0].screen_top - 115.0).abs() < 1e-4);
        assert!((geom[0].screen_bottom - 145.0).abs() < 1e-4);

        // item 1 (blocks 3..5) 完整落在窗口内，合并为 60px 高
        assert_eq!(geom[1].item_ix, 1);
        assert_eq!(geom[1].block_start, 3);
        assert!((geom[1].screen_top - 175.0).abs() < 1e-4);
        assert!((geom[1].screen_bottom - 235.0).abs() < 1e-4);
    }

    #[test]
    fn single_block_move_cursor_clamps_out_of_hidden_prefix_in_live_preview() {
        let src = "正文段落\n\n## 目标标题\n";
        let mut doc = zeroview_core::Document::new(1, src, None);
        assert_eq!(doc.view_mode, zeroview_core::ViewMode::LivePreview);

        let outcome = doc
            .move_editor_block_range(2..3, 0, false)
            .expect("标题上移至首行应成功");
        assert_eq!(outcome.new_start_byte, 0);
        let safe = clamp_offset_out_of_hidden_prefix(&doc, doc.cursor_byte());
        assert_eq!(safe, "## ".len());
        assert_eq!(
            doc.buffer.slice_string(safe..outcome.new_end_byte),
            "目标标题"
        );
    }

    #[test]
    fn cross_block_selection_from_non_lead_handle_keeps_grabbed_handle_visible() {
        let src = "第一段\n\n第二段\n\n第三段\n";
        let doc = zeroview_core::Document::new(1, src, None);
        // 选中跨三段的区间，并从末尾第三段（block 4）手柄起拖
        let end_byte = doc.buffer.len_bytes();
        let sel = zeroview_core::Selection::new(0, end_byte);
        let source = zeroview_core::resolve_editor_drag_source(&doc.buffer, &doc.blocks, 4, &sel)
            .expect("跨块选区应解析成功");
        assert_eq!(source.block_range, 0..5);

        let active_head =
            resolve_active_block_drag_handle_ix(Some(source.block_range.start), Some(4));
        assert_eq!(active_head, Some(4));
        assert_eq!(
            resolve_active_block_drag_handle_ix(Some(source.block_range.start), None),
            Some(0)
        );
        assert_eq!(resolve_active_block_drag_handle_ix(None, Some(4)), None);

        let gate = BlockHandleGate {
            view_mode: zeroview_core::ViewMode::LivePreview,
            is_loading_full: false,
            has_table_drag: false,
            has_scrollbar_drag: false,
            is_selecting: false,
            has_active_table_source: false,
            mermaid_pan_active: false,
            active_source_block: None,
            active_drag_head: active_head,
        };
        assert!(block_drag_handle_allowed(&doc.blocks, 4, gate));
        assert!(!block_drag_handle_allowed(&doc.blocks, 0, gate));
        assert!(!block_drag_handle_allowed(&doc.blocks, 2, gate));
    }

    #[test]
    fn visible_gap_slots_only_records_rendered_slots_in_window_for_debias() {
        let src = "段落零\n\n段落一\n\n段落二\n\n段落三\n";
        let doc = zeroview_core::Document::new(1, src, None);
        let drop_items = zeroview_core::build_editor_drop_items(&doc.blocks, 0);
        assert_eq!(drop_items.len(), 4);

        // 模拟：closing 在窗口上方（anchor 0 < win_first = 2）未渲染；opening 在窗口内（anchor 4）已渲染 14px
        let frame_gap_anim = BlockGapAnim {
            closing: Some((drop_items[0].block_range.start, 20.0)),
            opening: Some((drop_items[2].block_range.start, 14.0)),
        };
        let win_first = 2usize;
        let win_last = 6usize; // < doc.blocks.len()
        let mut pushed_gap_anim = BlockGapAnim::default();
        for ix in win_first..win_last {
            let _ = visible_gap_slots_at(&frame_gap_anim, ix, &mut pushed_gap_anim);
        }
        if win_last == doc.blocks.len() {
            let _ = visible_gap_slots_at(&frame_gap_anim, doc.blocks.len(), &mut pushed_gap_anim);
        }

        // 未进入渲染窗口的 closing 不得被记录，仅记录实际推入的 opening
        assert_eq!(pushed_gap_anim.closing, None);
        assert_eq!(
            pushed_gap_anim.opening,
            Some((drop_items[2].block_range.start, 14.0))
        );
        assert_eq!(
            pushed_gap_anim.height_before(drop_items[1].block_range.start),
            0.0
        );
        assert_eq!(
            pushed_gap_anim.height_before(drop_items[2].block_range.start),
            14.0
        );

        // 屏幕坐标仅叠加实际推入的 opening (14px)，未推入的 closing (20px) 不产生偏移
        // 基准坐标：item 1 (100..150), item 2 (160..210) -> item 2 实际屏上在 174..224
        let vis_geom = [
            VisibleDropItemGeometry {
                item_ix: 1,
                block_start: drop_items[1].block_range.start,
                screen_top: 100.0,
                screen_bottom: 150.0,
            },
            VisibleDropItemGeometry {
                item_ix: 2,
                block_start: drop_items[2].block_range.start,
                screen_top: 174.0,
                screen_bottom: 224.0,
            },
        ];
        // 指针在 115.0（位于 item 1 上半部 100..125 -> 应命中 Before(1)）；
        // 若错误使用未过滤的 frame_gap_anim，会多扣未渲染的 20px closing 槽（把 item 1 误判成 80..130, mid=105），导致错判为 After(1)=Before(2)！
        let is_valid_from_last = |ins: usize| {
            zeroview_core::preview_editor_block_move(
                &doc.buffer,
                &doc.blocks,
                drop_items[3].line_range.clone(),
                ins,
            )
        };
        let hit_item1_top = hit_test_editor_block_drop(
            300.0,
            115.0,
            100.0,
            700.0,
            50.0,
            500.0,
            &vis_geom,
            &drop_items,
            &pushed_gap_anim,
            &doc.buffer,
            is_valid_from_last,
        );
        assert_eq!(
            hit_item1_top.target,
            Some(zeroview_core::EditorBlockDropTarget {
                insert_line: drop_items[1].line_range.start,
                gap_before_block: drop_items[1].block_range.start,
            })
        );
        // 指针在 180.0（位于 item 2 真实 174..224 的上半部 -> Before(2)）
        let hit_item2_top = hit_test_editor_block_drop(
            300.0,
            180.0,
            100.0,
            700.0,
            50.0,
            500.0,
            &vis_geom,
            &drop_items,
            &pushed_gap_anim,
            &doc.buffer,
            is_valid_from_last,
        );
        assert_eq!(
            hit_item2_top.target,
            Some(zeroview_core::EditorBlockDropTarget {
                insert_line: drop_items[2].line_range.start,
                gap_before_block: drop_items[2].block_range.start,
            })
        );

        // 高度 <= 0.1 的微小残影与未覆盖文末时的 blocks.len() 锚点均不应记录
        let sub_pixel_anim = BlockGapAnim {
            closing: Some((2, 0.08)),
            opening: Some((doc.blocks.len(), 34.0)),
        };
        let mut pushed_sub = BlockGapAnim::default();
        for ix in win_first..win_last {
            let _ = visible_gap_slots_at(&sub_pixel_anim, ix, &mut pushed_sub);
        }
        assert_eq!(pushed_sub, BlockGapAnim::default());

        // 当 win_last == doc.blocks.len() 时，文末锚点应被正常记录
        let _ = visible_gap_slots_at(&sub_pixel_anim, doc.blocks.len(), &mut pushed_sub);
        assert_eq!(pushed_sub.closing, None);
        assert_eq!(pushed_sub.opening, Some((doc.blocks.len(), 34.0)));
    }

    #[test]
    fn user_font_with_empty_fallbacks_keeps_fallbacks_none() {
        let font = user_font("FiraCode Nerd Font", &[]);
        assert_eq!(font.family.as_ref(), "FiraCode Nerd Font");
        assert!(
            font.fallbacks.is_none(),
            "空 fallback 列表不应构造自定义 FontFallbacks 覆盖平台原生级联表"
        );
    }

    #[test]
    fn user_font_with_non_empty_fallbacks_deduplicates_primary_family() {
        let font = user_font("Segoe UI", &["Microsoft YaHei UI", "segoe ui", "Arial"]);
        let list = font
            .fallbacks
            .as_ref()
            .expect("非空 fallback 列表应写入 FontFallbacks")
            .fallback_list();
        assert_eq!(list, &["Segoe UI", "Microsoft YaHei UI", "Arial"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_user_body_and_mono_fonts_do_not_override_native_cascade() {
        let theme = find_theme("github", None);
        for family in ["FiraCode Nerd Font", "Menlo", "Georgia", "PingFang SC"] {
            let mut cfg = AppConfig::default();
            cfg.body_font = Some(family.to_string());
            cfg.code_font = Some(family.to_string());

            let body_font = resolve_body_font(&theme, &cfg);
            assert_eq!(body_font.family.as_ref(), family);
            assert!(
                body_font.fallbacks.is_none(),
                "macOS 自选正文字体 `{family}` 不应挂自定义 FontFallbacks（会触发 PingFangUI.ttc GID 错配）"
            );

            let mono_font = resolve_mono_font(&theme, &cfg);
            assert_eq!(mono_font.family.as_ref(), family);
            assert!(
                mono_font.fallbacks.is_none(),
                "macOS 自选代码字体 `{family}` 不应挂自定义 FontFallbacks"
            );
        }
    }
}
