use crate::actions::{ShortcutHint, ToggleSidebar, shortcut_label};
use crate::app_state::{SidebarDragEntry, SidebarInlineEdit, ZeroViewApp};
use crate::icons::{UiIcon, sidebar_collapse_icon, ui_icon};
use crate::panels::build_highlighted_styled_text;
use crate::theme_ext::RgbaExt;
use crate::ui_scale;
use gpui::{
    AnyElement, Context, CursorStyle, Div, FontWeight, Hsla, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, SharedString, Stateful, Window, div, prelude::*, px, uniform_list,
};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use zeroview_core::{
    FindOptions, OutlineDropPosition, OutlineItem, filter_outline_indices,
    is_outline_item_draggable,
};
use zeroview_workspace::{SidebarTab, WorkspaceSearchOutcome, can_move_entry};

/// 侧栏底部快捷操作按钮点击回调类型。
type SidebarFooterClickHandler = Box<
    dyn Fn(&mut ZeroViewApp, &gpui::ClickEvent, &mut Window, &mut Context<ZeroViewApp>) + 'static,
>;

/// 侧边栏大纲树在未过滤状态下的可视行索引条目。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VisibleOutlineRow {
    pub outline_index: usize,
    pub is_collapsed: bool,
    pub show_toggle: bool,
}

/// 侧边栏大纲单行基础高度（经 `ui_scale::metric` 缩放后与 `uniform_list` 行高严格一致）。
pub(crate) const OUTLINE_ROW_BASE_HEIGHT: f32 = 25.0;
/// 侧边栏大纲外层上下留白（放置在 `uniform_list` 外层容器上，避免 GPUI 0.2.2 双重叠加内边距）。
pub(crate) const OUTLINE_LIST_PAD_Y: f32 = 8.0;
/// 整行抓取启动拖动的最小指针移动距离（px）：小于该阈值视为轻点跳转，达到后切入拖动挤压态。
pub(crate) const OUTLINE_DRAG_ACTIVATE_DISTANCE: f32 = 4.0;

/// 大纲拖动中每个可视槽位渲染的内容：要么是让位后的真实行，要么是腾出的落位空槽。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OutlineDragSlot {
    Row(VisibleOutlineRow),
    Gap,
}

/// 拖动启动时将源章节自身展开的可见子标题临时收拢进悬浮条，返回折叠后的拖动行快照与源行下标。
pub(crate) fn fold_dragged_subtree_rows(
    visible_rows: &[VisibleOutlineRow],
    src_outline_idx: usize,
    src_subtree_end_idx: usize,
) -> (Vec<VisibleOutlineRow>, Option<usize>) {
    let mut folded = Vec::with_capacity(visible_rows.len());
    let mut src_drag_row = None;
    for &row in visible_rows {
        if row.outline_index == src_outline_idx {
            src_drag_row = Some(folded.len());
            folded.push(row);
        } else if row.outline_index > src_outline_idx && row.outline_index < src_subtree_end_idx {
            continue;
        } else {
            folded.push(row);
        }
    }
    (folded, src_drag_row)
}

/// 计算指定投放目标在重排槽位表中的空槽下标（`0..drag_rows.len()`）。
pub(crate) fn compute_outline_gap_slot(
    drag_rows: &[VisibleOutlineRow],
    outline: &[OutlineItem],
    src_drag_row: usize,
    target_drag_row: usize,
    position: OutlineDropPosition,
) -> usize {
    if drag_rows.is_empty() {
        return 0;
    }
    let raw_insert = match position {
        OutlineDropPosition::Before(_) => target_drag_row.min(drag_rows.len()),
        OutlineDropPosition::After(_) | OutlineDropPosition::Inside(_) => {
            let target_level = drag_rows
                .get(target_drag_row)
                .and_then(|r| outline.get(r.outline_index))
                .map(|item| item.level)
                .unwrap_or(1);
            let mut end = (target_drag_row + 1).min(drag_rows.len());
            while let Some(row) = drag_rows.get(end) {
                let lvl = outline
                    .get(row.outline_index)
                    .map(|item| item.level)
                    .unwrap_or(1);
                if lvl <= target_level {
                    break;
                }
                end += 1;
            }
            end
        }
    };
    let slot = if raw_insert <= src_drag_row {
        raw_insert
    } else {
        raw_insert.saturating_sub(1)
    };
    slot.min(drag_rows.len().saturating_sub(1))
}

/// 根据源行下标与目标空槽位，构建重排后的可视化槽位序列（其余行平滑让位，空槽精确落在目标处）。
pub(crate) fn build_outline_drag_slots(
    drag_rows: &[VisibleOutlineRow],
    src_drag_row: usize,
    gap_slot: usize,
) -> Vec<OutlineDragSlot> {
    let mut slots = Vec::with_capacity(drag_rows.len());
    for (ix, &row) in drag_rows.iter().enumerate() {
        if ix != src_drag_row {
            slots.push(OutlineDragSlot::Row(row));
        }
    }
    let insert_at = gap_slot.min(slots.len());
    slots.insert(insert_at, OutlineDragSlot::Gap);
    slots
}

/// 当槽位顺序变化（或起拖收拢子项）时，按“旧视觉位置 - 新自然槽位”更新每行的瞬时补偿偏移，
/// 配合逐帧衰减实现与表格行拖动一致的丝滑挤压让位且绝不跳变。
pub(crate) fn update_outline_row_shifts_for_transition(
    old_slots: &[OutlineDragSlot],
    new_slots: &[OutlineDragSlot],
    row_height: f32,
    shifts: &mut HashMap<usize, f32>,
) {
    if row_height <= 0.0 {
        shifts.clear();
        return;
    }
    let mut old_visual_y: HashMap<usize, f32> = HashMap::with_capacity(old_slots.len());
    for (old_ix, slot) in old_slots.iter().enumerate() {
        if let OutlineDragSlot::Row(row) = slot {
            let cur_shift = shifts.get(&row.outline_index).copied().unwrap_or(0.0);
            old_visual_y.insert(row.outline_index, (old_ix as f32) * row_height + cur_shift);
        }
    }
    let mut next_shifts: HashMap<usize, f32> = HashMap::new();
    for (new_ix, slot) in new_slots.iter().enumerate() {
        if let OutlineDragSlot::Row(row) = slot
            && let Some(&prev_y) = old_visual_y.get(&row.outline_index)
        {
            let delta = prev_y - (new_ix as f32) * row_height;
            if delta.abs() >= 0.4 {
                next_shifts.insert(row.outline_index, delta);
            }
        }
    }
    *shifts = next_shifts;
}

/// 推进一帧让位缓动（系数 `0.65`，对应 `TableDrag` 的 `0.35` 指数趋近速度），返回是否仍需续帧。
pub(crate) fn advance_outline_shifts(shifts: &mut HashMap<usize, f32>) -> bool {
    shifts.retain(|_, off| {
        *off *= 0.65;
        off.abs() >= 0.4
    });
    !shifts.is_empty()
}

/// 大纲单行内的三段纵向命中区。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OutlineRowHitZone {
    Before,
    Inside,
    After,
}

/// 纯函数：根据指针坐标、大纲视口几何与滚动偏移，计算命中的可见行及三段投放区。
#[allow(clippy::too_many_arguments)]
pub(crate) fn hit_test_outline_drop_zone(
    pointer_x: f32,
    pointer_y: f32,
    list_left: f32,
    list_right: f32,
    list_top: f32,
    list_bottom: f32,
    scroll_offset_y: f32,
    pad_top: f32,
    row_height: f32,
    visible_row_count: usize,
    row_level_at: impl Fn(usize) -> u8,
) -> Option<(usize, OutlineRowHitZone)> {
    if visible_row_count == 0
        || row_height <= 0.0
        || list_right <= list_left
        || list_bottom <= list_top
    {
        return None;
    }
    // 允许适度左右/上下晃动容差，超出范围视为取消区域。
    if pointer_x < list_left - 24.0 || pointer_x > list_right + 48.0 {
        return None;
    }
    if pointer_y < list_top - 40.0 || pointer_y > list_bottom + 40.0 {
        return None;
    }

    let content_y = (pointer_y - list_top) - scroll_offset_y - pad_top;
    if content_y < 0.0 {
        return Some((0, OutlineRowHitZone::Before));
    }
    let total_height = row_height * (visible_row_count as f32);
    if content_y >= total_height {
        return Some((visible_row_count - 1, OutlineRowHitZone::After));
    }

    let row_ix = ((content_y / row_height).floor() as usize).min(visible_row_count - 1);
    let frac = ((content_y - (row_ix as f32) * row_height) / row_height).clamp(0.0, 1.0);
    let zone = if row_level_at(row_ix) >= 6 {
        // H6 在 Markdown 中无法继续嵌套子标题，仅保留上下二分排序。
        if frac < 0.5 {
            OutlineRowHitZone::Before
        } else {
            OutlineRowHitZone::After
        }
    } else if frac < 0.28 {
        OutlineRowHitZone::Before
    } else if frac <= 0.72 {
        OutlineRowHitZone::Inside
    } else {
        OutlineRowHitZone::After
    };
    Some((row_ix, zone))
}

/// 纯函数：计算大纲拖动靠近视口顶/底边缘时的单帧垂直滚动增量（GPUI 滚动偏移向上为正、向下为负）。
pub(crate) fn compute_outline_autoscroll_delta(
    pointer_y: f32,
    list_top: f32,
    list_bottom: f32,
    scroll_offset_y: f32,
    max_scroll_y: f32,
) -> f32 {
    const EDGE_ZONE: f32 = 28.0;
    const MIN_SPEED: f32 = 3.0;
    const MAX_SPEED: f32 = 12.0;

    if max_scroll_y <= 0.5 || list_bottom <= list_top {
        return 0.0;
    }
    // 与 `hit_test_outline_drop_zone` 的纵向取消区保持一致：指针进入上方工具栏或下方状态栏时立即停滚。
    if pointer_y < list_top - 40.0 || pointer_y > list_bottom + 40.0 {
        return 0.0;
    }
    if pointer_y < list_top + EDGE_ZONE && scroll_offset_y < -0.5 {
        let ratio = ((list_top + EDGE_ZONE - pointer_y) / EDGE_ZONE).clamp(0.0, 1.0);
        MIN_SPEED + (MAX_SPEED - MIN_SPEED) * ratio
    } else if pointer_y > list_bottom - EDGE_ZONE && scroll_offset_y > -max_scroll_y + 0.5 {
        let ratio = ((pointer_y - (list_bottom - EDGE_ZONE)) / EDGE_ZONE).clamp(0.0, 1.0);
        -(MIN_SPEED + (MAX_SPEED - MIN_SPEED) * ratio)
    } else {
        0.0
    }
}

/// 侧边栏「搜索」页签虚拟列表的轻量行描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GlobalSearchRow {
    FileHeader { file_ix: usize, collapsed: bool },
    MatchLine { file_ix: usize, hit_ix: usize },
}

/// 根据折叠集合构建未过滤大纲的可视行列表。
pub(crate) fn build_visible_outline_rows(
    outline: &[OutlineItem],
    collapsed: &HashSet<usize>,
) -> Vec<VisibleOutlineRow> {
    let mut rows = Vec::with_capacity(outline.len());
    let mut stack: Vec<(u8, bool)> = Vec::with_capacity(8);
    for (ix, item) in outline.iter().enumerate() {
        while stack.last().is_some_and(|(lvl, _)| *lvl >= item.level) {
            stack.pop();
        }
        let hidden = stack.iter().any(|(_, is_collapsed)| *is_collapsed);
        let is_collapsed = collapsed.contains(&item.byte_offset);
        if !hidden {
            let show_toggle = outline
                .get(ix + 1)
                .is_some_and(|next| next.level > item.level);
            rows.push(VisibleOutlineRow {
                outline_index: ix,
                is_collapsed,
                show_toggle,
            });
        }
        stack.push((item.level, is_collapsed));
    }
    rows
}

/// 在当前展开的大纲可视行中查找指定原始标题下标对应的行号。
pub(crate) fn visible_outline_row_for_index(
    rows: &[VisibleOutlineRow],
    target_idx: usize,
) -> Option<usize> {
    rows.iter().position(|r| r.outline_index == target_idx)
}

/// 将工作区全文检索结果按文件折叠状态扁平化为虚拟列表行描述。
pub(crate) fn flatten_global_search_rows(
    outcome: &WorkspaceSearchOutcome,
    collapsed: &HashSet<PathBuf>,
) -> Vec<GlobalSearchRow> {
    let mut rows = Vec::with_capacity(outcome.files.len() + outcome.total_matches);
    for (file_ix, file_res) in outcome.files.iter().enumerate() {
        let is_collapsed = collapsed.contains(&file_res.path);
        rows.push(GlobalSearchRow::FileHeader {
            file_ix,
            collapsed: is_collapsed,
        });
        if !is_collapsed {
            for hit_ix in 0..file_res.matches.len() {
                rows.push(GlobalSearchRow::MatchLine { file_ix, hit_ix });
            }
        }
    }
    rows
}

/// 将预览文本中的 UTF-8 字节高亮区间转换为字符下标集合，供 `build_highlighted_styled_text` 复用。
pub(crate) fn char_indices_for_byte_range(text: &str, byte_range: Range<usize>) -> Vec<usize> {
    let start = byte_range.start.min(text.len());
    let end = byte_range.end.min(text.len());
    if start >= end || text.is_empty() {
        return Vec::new();
    }
    text.char_indices()
        .enumerate()
        .filter_map(|(char_ix, (byte_ix, ch))| {
            let char_end = byte_ix + ch.len_utf8();
            (char_end > start && byte_ix < end).then_some(char_ix)
        })
        .collect()
}

/// 格式化全局搜索状态摘要文案（含截断与超大文件跳过提示）。
pub(crate) fn format_global_search_status(outcome: &WorkspaceSearchOutcome) -> String {
    let base = if outcome.files.is_empty() {
        format!("已扫描 {} 个文件，未找到匹配结果", outcome.scanned_files)
    } else {
        format!(
            "{} 个文件 · {} 处命中",
            outcome.files.len(),
            outcome.total_matches
        )
    };
    match (outcome.truncated, outcome.skipped_large_files > 0) {
        (true, true) => format!(
            "{base}（结果已达上限截断，已跳过 {} 个超大文件）",
            outcome.skipped_large_files
        ),
        (true, false) => format!("{base}（结果已达上限截断）"),
        (false, true) => format!(
            "{base}（已跳过 {} 个超大文件）",
            outcome.skipped_large_files
        ),
        (false, false) => base,
    }
}

/// 将相对路径拆分为 `(文件名, 可选父级目录)`。
fn split_rel_path_name_and_dir(rel_path: &str) -> (&str, Option<&str>) {
    let p = Path::new(rel_path);
    let name = p
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(rel_path);
    let dir = p
        .parent()
        .and_then(|d| d.to_str())
        .filter(|s| !s.is_empty());
    (name, dir)
}

/// 侧边栏文件树虚拟列表的轻量行描述，避免对未上屏节点构造 GPUI 元素或克隆路径。
#[derive(Clone, Copy)]
enum SidebarFileRow {
    InlineEdit {
        depth: usize,
        is_dir: bool,
        id: &'static str,
    },
    Node(usize),
}

struct DragEntryPreview {
    name: String,
    is_dir: bool,
    bg: Hsla,
    border: Hsla,
    fg: Hsla,
    accent: Hsla,
}

impl gpui::Render for DragEntryPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2p5()
            .py_1()
            .rounded(px(5.0))
            .bg(self.bg)
            .border_1()
            .border_color(self.border)
            .shadow_md()
            .flex()
            .flex_row()
            .items_center()
            .gap_1p5()
            .text_xs()
            .text_color(self.fg)
            .child(ui_icon(
                if self.is_dir {
                    UiIcon::Folder
                } else {
                    UiIcon::FileText
                },
                13.0,
                self.accent,
            ))
            .child(self.name.clone())
    }
}

/// 未过滤大纲单行的拖动交互与视觉反馈状态。
#[derive(Clone, Copy, Debug)]
struct OutlineRowDragState {
    /// 当前行在未过滤可见行表中的行号（供整行按下计算抓点纵向偏移）。
    vis_row_ix: usize,
    draggable: bool,
    any_drag_active: bool,
    /// 挤压让位或松手滑入的垂直视觉位移（px）。
    shift_y: f32,
    /// 松手滑入过渡期间的柔和背景高光强度（`0.0..=1.0`）。
    settle_glow: f32,
    /// 本行作为 `Inside` 目标父级时展示的目标子级级别（`1..=6`）。
    drop_inside_level: Option<u8>,
}

/// 构造大纲行左侧 2×3 六点提示图标（与表格行拖动手柄视觉一致）。
fn build_outline_grip_dots(dot_color: Hsla) -> Div {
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
    dots
}

/// 渲染挤压让位后腾出的落位空槽（按目标新层级缩进对齐，清晰指示松手后的精确落点）。
#[allow(clippy::too_many_arguments)]
fn render_outline_drag_gap_slot(
    row_h: gpui::Pixels,
    src_level: u8,
    target: Option<crate::app_state::OutlineDropTarget>,
    accent: Hsla,
    accent_soft: Hsla,
    border: Hsla,
    border_subtle: Hsla,
    text_muted: Hsla,
) -> AnyElement {
    let (display_level, is_active_target, label) = match target {
        Some(t) => {
            let text = match t.position {
                OutlineDropPosition::Inside(_) => format!("放入子级 · H{}", t.new_root_level),
                OutlineDropPosition::Before(_) | OutlineDropPosition::After(_) => {
                    format!("落在此处 · H{}", t.new_root_level)
                }
            };
            (t.new_root_level, true, Some(text))
        }
        None => (src_level, false, None),
    };
    let indent_left = 14.0 + (display_level.saturating_sub(1) as f32) * 12.0 + 2.0;

    div()
        .w_full()
        .h(row_h)
        .px_1p5()
        .py(px(1.5))
        .flex()
        .flex_row()
        .items_center()
        .child(div().w(px(indent_left)).flex_shrink_0())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .rounded(px(4.0))
                .bg(if is_active_target {
                    accent_soft.opacity(0.75)
                } else {
                    border_subtle.opacity(0.45)
                })
                .border_1()
                .border_color(if is_active_target {
                    accent.opacity(0.65)
                } else {
                    border.opacity(0.6)
                })
                .flex()
                .flex_row()
                .items_center()
                .gap_1p5()
                .px_1p5()
                .when(is_active_target, |d| {
                    d.child(div().w(px(3.0)).h(px(12.0)).rounded_full().bg(accent))
                })
                .when_some(label, |d, text| {
                    d.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(accent)
                            .child(text),
                    )
                })
                .when(!is_active_target, |d| {
                    d.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(text_muted)
                            .child("原位置"),
                    )
                }),
        )
        .into_any_element()
}

impl ZeroViewApp {
    pub fn render_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let width = self.sidebar_width_clamped(window);

        let files_active = self.config.sidebar_tab == SidebarTab::Files;
        let files_fg = if files_active {
            c.text_primary.gpui()
        } else {
            c.text_muted.gpui()
        };
        let outline_active = self.config.sidebar_tab == SidebarTab::Outline;
        let outline_fg = if outline_active {
            c.text_primary.gpui()
        } else {
            c.text_muted.gpui()
        };
        let search_active = self.config.sidebar_tab == SidebarTab::Search;
        let search_fg = if search_active {
            c.text_primary.gpui()
        } else {
            c.text_muted.gpui()
        };

        // 三等分顶栏页签：文件 / 大纲 / 搜索 + 右侧收起按钮
        let header = div()
            .w_full()
            .h(ui_scale::metric(36.0))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .border_b_1()
            .border_color(c.border_subtle.gpui())
            .child(
                div()
                    .id("sb-tab-files")
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(if files_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .when(files_active, |d| {
                        d.border_b_2().border_color(c.text_primary.gpui())
                    })
                    .text_color(files_fg)
                    .child(ui_icon(UiIcon::Folder, 12.5, files_fg))
                    .child("文件")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_outline_drag(cx);
                        this.config.sidebar_tab = SidebarTab::Files;
                        this.schedule_config_save(cx);
                        this.sync_watcher_targets(cx);
                        this.request_workspace_refresh_async(cx);
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("sb-tab-outline")
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(if outline_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .when(outline_active, |d| {
                        d.border_b_2().border_color(c.text_primary.gpui())
                    })
                    .text_color(outline_fg)
                    .child(ui_icon(UiIcon::Outline, 12.5, outline_fg))
                    .child("大纲")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.config.sidebar_tab = SidebarTab::Outline;
                        this.schedule_config_save(cx);
                        this.sync_watcher_targets(cx);
                        this.scroll_outline_to_active(cx);
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("sb-tab-search")
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(if search_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .when(search_active, |d| {
                        d.border_b_2().border_color(c.text_primary.gpui())
                    })
                    .text_color(search_fg)
                    .child(ui_icon(UiIcon::Search, 12.5, search_fg))
                    .child("搜索")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.cancel_outline_drag(cx);
                        this.config.sidebar_tab = SidebarTab::Search;
                        this.schedule_config_save(cx);
                        this.sync_watcher_targets(cx);
                        this.global_search
                            .input
                            .update(cx, |inp, cx| inp.select_all_text(cx));
                        window.focus(&this.global_search.input.read(cx).focus_handle);
                        if !this.global_search.input.read(cx).text().is_empty() {
                            this.trigger_global_search(true, cx);
                        }
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("sb-collapse")
                    .w(px(28.0))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(c.text_muted.gpui())
                    .hover(|s| {
                        s.bg(c.border_subtle.gpui())
                            .text_color(c.text_primary.gpui())
                    })
                    .tooltip(self.build_tooltip(format!(
                        "收起侧边栏 ({})",
                        shortcut_label(ShortcutHint::ToggleSidebar)
                    )))
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.toggle_sidebar(&ToggleSidebar, w, cx);
                    }))
                    .child(sidebar_collapse_icon(c.text_secondary.gpui())),
            );

        let body: gpui::AnyElement = match self.config.sidebar_tab {
            SidebarTab::Files => {
                // 重命名目标不在工作区内时（例如只单独打开了一个文件），
                // 在侧栏顶部单独渲染一个内联编辑行，避免为它强行打开所在文件夹。
                let external_rename_is_dir = match &self.sidebar.inline_edit {
                    Some(SidebarInlineEdit::Rename { target, is_dir })
                        if self
                            .workspace
                            .tree
                            .root
                            .as_ref()
                            .is_none_or(|r| !target.starts_with(r)) =>
                    {
                        Some(*is_dir)
                    }
                    _ => None,
                };
                if self.workspace.tree.root.is_none() {
                    div()
                        .flex_1()
                        .p_5()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_2p5()
                        .when_some(external_rename_is_dir, |d, is_dir| {
                            d.child(self.render_sidebar_inline_row(
                                0,
                                is_dir,
                                "sb-inline-external",
                                cx,
                            ))
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(c.text_muted.gpui())
                                .child("尚未打开文件夹"),
                        )
                        .child(
                            div()
                                .id("sb-empty-open-folder")
                                .w_full()
                                .py_1p5()
                                .rounded(px(4.0))
                                .bg(c.editor_bg.gpui())
                                .border_1()
                                .border_color(c.border.gpui())
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap_1p5()
                                .text_xs()
                                .text_color(c.text_primary.gpui())
                                .cursor_pointer()
                                .hover(|s| s.border_color(c.accent.gpui()))
                                .child(ui_icon(UiIcon::FolderOpen, 13.5, c.text_primary.gpui()))
                                .child("打开文件夹...")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.prompt_open_folder(window, cx);
                                })),
                        )
                        .child(
                            div()
                                .id("sb-empty-open-file")
                                .w_full()
                                .py_1p5()
                                .rounded(px(4.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap_1p5()
                                .text_xs()
                                .text_color(c.text_secondary.gpui())
                                .cursor_pointer()
                                .hover(|s| s.bg(c.border_subtle.gpui()))
                                .child(ui_icon(UiIcon::FileOpen, 13.5, c.text_secondary.gpui()))
                                .child("打开 Markdown 文件...")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.prompt_open_file(window, cx);
                                })),
                        )
                        .into_any_element()
                } else {
                    let root_path = self.workspace.tree.root.clone();
                    let folder_name = root_path
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .and_then(|s| s.to_str())
                        .unwrap_or("Workspace")
                        .to_string();

                    // 只构造轻量行描述符；真正的 GPUI 元素由 uniform_list 仅针对可视区按需生成。
                    let nodes_len = self.workspace.tree.visible_nodes.len();
                    let mut rows: Vec<SidebarFileRow> = Vec::with_capacity(nodes_len + 2);
                    if let Some(is_dir) = external_rename_is_dir {
                        rows.push(SidebarFileRow::InlineEdit {
                            depth: 0,
                            is_dir,
                            id: "sb-inline-external",
                        });
                    }
                    if let (Some(root), Some(inline)) =
                        (root_path.as_ref(), self.sidebar.inline_edit.as_ref())
                    {
                        match inline {
                            SidebarInlineEdit::CreateFile { parent_dir } if parent_dir == root => {
                                rows.push(SidebarFileRow::InlineEdit {
                                    depth: 0,
                                    is_dir: false,
                                    id: "sb-inline-root",
                                });
                            }
                            SidebarInlineEdit::CreateFolder { parent_dir }
                                if parent_dir == root =>
                            {
                                rows.push(SidebarFileRow::InlineEdit {
                                    depth: 0,
                                    is_dir: true,
                                    id: "sb-inline-root",
                                });
                            }
                            _ => {}
                        }
                    }

                    for (ix, node) in self.workspace.tree.visible_nodes.iter().enumerate() {
                        let is_renaming = matches!(
                            &self.sidebar.inline_edit,
                            Some(SidebarInlineEdit::Rename { target, .. }) if target == &node.path
                        );
                        if is_renaming {
                            rows.push(SidebarFileRow::InlineEdit {
                                depth: node.depth,
                                is_dir: node.is_dir,
                                id: "sb-inline-rename",
                            });
                            continue;
                        }
                        rows.push(SidebarFileRow::Node(ix));
                        if node.is_dir {
                            match &self.sidebar.inline_edit {
                                Some(SidebarInlineEdit::CreateFile { parent_dir })
                                    if parent_dir == &node.path =>
                                {
                                    rows.push(SidebarFileRow::InlineEdit {
                                        depth: node.depth + 1,
                                        is_dir: false,
                                        id: "sb-inline-sub",
                                    });
                                }
                                Some(SidebarInlineEdit::CreateFolder { parent_dir })
                                    if parent_dir == &node.path =>
                                {
                                    rows.push(SidebarFileRow::InlineEdit {
                                        depth: node.depth + 1,
                                        is_dir: true,
                                        id: "sb-inline-sub",
                                    });
                                }
                                _ => {}
                            }
                        }
                    }

                    let row_count = rows.len();
                    let active_path = self
                        .active_editor()
                        .and_then(|ed| ed.read(cx).doc.path.clone());
                    let file_list = uniform_list(
                        "sb-files-list",
                        row_count,
                        cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                            let c = &this.theme.colors;
                            let drag_bg = c.popup_bg.gpui();
                            let drag_border = c.accent.gpui();
                            let drag_fg = c.text_primary.gpui();
                            let drag_accent = c.accent.gpui();
                            let accent_soft = c.accent_soft.gpui();
                            let row_h = ui_scale::metric(26.0);
                            let mut items: Vec<AnyElement> =
                                Vec::with_capacity(range.end.saturating_sub(range.start));

                            for row_ix in range {
                                let Some(row_kind) = rows.get(row_ix).copied() else {
                                    continue;
                                };
                                match row_kind {
                                    SidebarFileRow::InlineEdit { depth, is_dir, id } => {
                                        items.push(
                                            div()
                                                .w_full()
                                                .h(row_h)
                                                .px_1()
                                                .flex()
                                                .items_center()
                                                .child(this.render_sidebar_inline_row(
                                                    depth, is_dir, id, cx,
                                                ))
                                                .into_any_element(),
                                        );
                                    }
                                    SidebarFileRow::Node(ix) => {
                                        let Some(node) = this.workspace.tree.visible_nodes.get(ix)
                                        else {
                                            continue;
                                        };
                                        let is_dir = node.is_dir;
                                        let selected = active_path.as_ref() == Some(&node.path);
                                        let is_selected_dir = is_dir
                                            && this.sidebar.selected_tree_dir.as_ref()
                                                == Some(&node.path);
                                        let is_hovered = this.sidebar.hovered_tree_path.as_ref()
                                            == Some(&node.path);
                                        let indent = px((node.depth as f32) * 14.0 + 10.0);
                                        let path_click = node.path.clone();
                                        let path_hover = node.path.clone();
                                        let path_ctx = node.path.clone();
                                        let path_drag = node.path.clone();
                                        let name_drag = node.name.clone();
                                        let path_drop_check = node.path.clone();
                                        let path_drop_exec = node.path.clone();
                                        let cloud_offline = node.is_cloud_offline;
                                        let icon_col = if selected || is_selected_dir {
                                            c.accent.gpui()
                                        } else {
                                            c.text_muted.gpui()
                                        };

                                        let mut row = div()
                                            .id(("sb-node", ix))
                                            .w_full()
                                            .h_full()
                                            .pl(indent)
                                            .pr_1p5()
                                            .rounded(px(4.0))
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap_1p5()
                                            .text_xs()
                                            .cursor_pointer()
                                            .bg(if selected {
                                                c.border_subtle.gpui()
                                            } else if is_selected_dir {
                                                c.accent_soft.gpui().opacity(0.45)
                                            } else {
                                                gpui::transparent_black()
                                            })
                                            .when(selected || is_selected_dir, |d| {
                                                d.font_weight(FontWeight::MEDIUM)
                                            })
                                            .text_color(if selected || is_selected_dir {
                                                c.text_primary.gpui()
                                            } else if cloud_offline {
                                                c.text_muted.gpui()
                                            } else {
                                                c.text_secondary.gpui()
                                            })
                                            .hover(|s| s.bg(c.border_subtle.gpui()))
                                            .on_hover(cx.listener(
                                                move |this, hovered: &bool, _, cx| {
                                                    if *hovered {
                                                        if this.sidebar.hovered_tree_path.as_ref()
                                                            != Some(&path_hover)
                                                        {
                                                            this.sidebar.hovered_tree_path =
                                                                Some(path_hover.clone());
                                                            cx.notify();
                                                        }
                                                    } else if this
                                                        .sidebar
                                                        .hovered_tree_path
                                                        .as_ref()
                                                        == Some(&path_hover)
                                                    {
                                                        this.sidebar.hovered_tree_path = None;
                                                        cx.notify();
                                                    }
                                                },
                                            ))
                                            .on_mouse_down(
                                                MouseButton::Right,
                                                cx.listener(
                                                    move |this, ev: &MouseDownEvent, _, cx| {
                                                        cx.stop_propagation();
                                                        this.open_tree_context_menu(
                                                            path_ctx.clone(),
                                                            is_dir,
                                                            false,
                                                            ev.position,
                                                            cx,
                                                        );
                                                    },
                                                ),
                                            )
                                            .on_drag(
                                                SidebarDragEntry {
                                                    path: path_drag,
                                                    name: name_drag,
                                                    is_dir,
                                                },
                                                move |drag, _, _, cx| {
                                                    let name = drag.name.clone();
                                                    let is_dir = drag.is_dir;
                                                    cx.new(|_| DragEntryPreview {
                                                        name,
                                                        is_dir,
                                                        bg: drag_bg,
                                                        border: drag_border,
                                                        fg: drag_fg,
                                                        accent: drag_accent,
                                                    })
                                                },
                                            )
                                            .when(is_dir, |d| {
                                                d.can_drop(move |val, _, _| {
                                                    val.downcast_ref::<SidebarDragEntry>()
                                                        .is_some_and(|e| {
                                                            can_move_entry(
                                                                &e.path,
                                                                e.is_dir,
                                                                &path_drop_check,
                                                            )
                                                        })
                                                })
                                                .drag_over::<SidebarDragEntry>(move |s, _, _, _| {
                                                    s.bg(accent_soft)
                                                        .border_1()
                                                        .border_color(drag_border)
                                                })
                                                .on_drop::<SidebarDragEntry>(cx.listener(
                                                    move |this, drag: &SidebarDragEntry, _, cx| {
                                                        cx.stop_propagation();
                                                        this.move_workspace_entry(
                                                            drag.path.clone(),
                                                            drag.is_dir,
                                                            path_drop_exec.clone(),
                                                            cx,
                                                        );
                                                    },
                                                ))
                                            })
                                            .when(!is_dir, |d| {
                                                // 文件行不是有效的投放目标：吞掉拖放事件，
                                                // 避免冒泡到列表容器被当成“移动到根目录”。
                                                d.can_drop(|val, _, _| {
                                                    val.downcast_ref::<SidebarDragEntry>().is_some()
                                                })
                                                .on_drop::<SidebarDragEntry>(|_, _, cx| {
                                                    cx.stop_propagation();
                                                })
                                            })
                                            .when(is_dir, |d| {
                                                d.child(ui_icon(
                                                    if node.expanded {
                                                        UiIcon::ChevronDown
                                                    } else {
                                                        UiIcon::ChevronRight
                                                    },
                                                    11.0,
                                                    c.text_muted.gpui(),
                                                ))
                                                .child(ui_icon(
                                                    if node.expanded {
                                                        UiIcon::FolderOpen
                                                    } else {
                                                        UiIcon::Folder
                                                    },
                                                    13.0,
                                                    icon_col,
                                                ))
                                            })
                                            .when(!is_dir, |d| {
                                                d.child(div().w(px(11.0)).flex_shrink_0()).child(
                                                    ui_icon(UiIcon::FileText, 13.0, icon_col),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .child(node.name.clone()),
                                            )
                                            .when(cloud_offline && !is_dir && !is_hovered, |d| {
                                                d.child(ui_icon(
                                                    UiIcon::Cloud,
                                                    12.5,
                                                    c.text_muted.gpui(),
                                                ))
                                            });

                                        if is_hovered {
                                            let path_new = node.path.clone();
                                            let path_rename = node.path.clone();
                                            let path_del = node.path.clone();
                                            let actions = div()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(2.0))
                                                .flex_shrink_0()
                                                .when(is_dir, |d| {
                                                    d.child(this.tree_row_action_btn(
                                                        ("sb-act-new", ix),
                                                        "在此文件夹内新建文档",
                                                        UiIcon::FilePlus,
                                                        false,
                                                        cx,
                                                        move |this, window, cx| {
                                                            this.start_create_doc_in_dir(
                                                                path_new.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                                })
                                                .child(this.tree_row_action_btn(
                                                    ("sb-act-ren", ix),
                                                    if is_dir {
                                                        "重命名文件夹"
                                                    } else {
                                                        "重命名文档"
                                                    },
                                                    UiIcon::Edit,
                                                    false,
                                                    cx,
                                                    move |this, window, cx| {
                                                        this.start_rename_entry(
                                                            path_rename.clone(),
                                                            is_dir,
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                ))
                                                .child(this.tree_row_action_btn(
                                                    ("sb-act-del", ix),
                                                    if is_dir {
                                                        "删除文件夹..."
                                                    } else {
                                                        "删除文档..."
                                                    },
                                                    UiIcon::Trash,
                                                    true,
                                                    cx,
                                                    move |this, _, cx| {
                                                        this.request_delete_entry(
                                                            path_del.clone(),
                                                            is_dir,
                                                            cx,
                                                        );
                                                    },
                                                ));
                                            row = row.child(actions);
                                        }

                                        row = row.on_click(cx.listener(
                                            move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                if is_dir {
                                                    this.toggle_workspace_dir(&path_click, cx);
                                                } else {
                                                    if let Some(parent) = path_click.parent() {
                                                        this.sidebar.selected_tree_dir =
                                                            Some(parent.to_path_buf());
                                                    }
                                                    this.open_path(path_click.clone(), window, cx);
                                                }
                                            },
                                        ));

                                        items.push(
                                            div()
                                                .w_full()
                                                .h(row_h)
                                                .px_1()
                                                .py(px(0.5))
                                                .child(row)
                                                .into_any_element(),
                                        );
                                    }
                                }
                            }
                            items
                        }),
                    )
                    .flex_1()
                    .h_full()
                    .py_1p5()
                    .track_scroll(self.sidebar.files_scroll.clone());

                    let root_ctx = root_path.clone();
                    let root_scroll_click = root_path.clone();
                    let root_scroll_drop_check = root_path.clone();
                    let root_scroll_drop_exec = root_path.clone();
                    let target_dir_name = self
                        .workspace_create_target_dir(cx)
                        .and_then(|p| {
                            p.file_name()
                                .and_then(|n| n.to_str())
                                .map(|s| s.to_string())
                        })
                        .unwrap_or_else(|| folder_name.clone());

                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id("sb-files-scroll")
                                .flex_1()
                                .min_h_0()
                                .flex()
                                .flex_col()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.sidebar.selected_tree_dir = root_scroll_click.clone();
                                    cx.notify();
                                }))
                                .can_drop(move |val, _, _| {
                                    root_scroll_drop_check.as_ref().is_some_and(|root| {
                                        val.downcast_ref::<SidebarDragEntry>().is_some_and(|e| {
                                            can_move_entry(&e.path, e.is_dir, root)
                                        })
                                    })
                                })
                                .on_drop::<SidebarDragEntry>(cx.listener(
                                    move |this, drag: &SidebarDragEntry, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(root) = root_scroll_drop_exec.clone() {
                                            this.move_workspace_entry(
                                                drag.path.clone(),
                                                drag.is_dir,
                                                root,
                                                cx,
                                            );
                                        }
                                    },
                                ))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        if let Some(root) = root_ctx.clone() {
                                            cx.stop_propagation();
                                            this.open_tree_context_menu(
                                                root,
                                                true,
                                                true,
                                                ev.position,
                                                cx,
                                            );
                                        }
                                    }),
                                )
                                .child(file_list),
                        )
                        .child({
                            let footer_icon_btn = |id: &'static str,
                                                   tooltip_text: String,
                                                   icon: UiIcon,
                                                   on_click: SidebarFooterClickHandler| {
                                div()
                                    .id(id)
                                    .group(id)
                                    .w(ui_scale::metric(24.0))
                                    .h(ui_scale::metric(22.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c.border_subtle.gpui()))
                                    .tooltip(self.build_tooltip(tooltip_text))
                                    .child(
                                        ui_icon(icon, 13.5, c.text_secondary.gpui())
                                            .group_hover(id, |s| {
                                                s.text_color(c.text_primary.gpui())
                                            }),
                                    )
                                    .on_click(cx.listener(move |this, ev, window, cx| {
                                        on_click(this, ev, window, cx);
                                    }))
                            };
                            let root_footer_ctx = root_path.clone();
                            let root_footer_click = root_path.clone();
                            let root_footer_drop_check = root_path.clone();
                            let root_footer_drop_exec = root_path.clone();
                            let footer_accent = c.accent.gpui();
                            let footer_accent_soft = c.accent_soft.gpui();

                            div()
                                .h(ui_scale::metric(32.0))
                                .px_2p5()
                                .border_t_1()
                                .border_color(c.border_subtle.gpui())
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .text_xs()
                                .text_color(c.text_muted.gpui())
                                .child(
                                    div()
                                        .id("sb-ft-root-label")
                                        .flex_1()
                                        .min_w_0()
                                        .px_1()
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_1p5()
                                        .cursor_pointer()
                                        .tooltip(self.build_tooltip(format!(
                                            "选中根目录“{folder_name}”（可拖放文件至此）"
                                        )))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.sidebar.selected_tree_dir =
                                                root_footer_click.clone();
                                            cx.notify();
                                        }))
                                        .can_drop(move |val, _, _| {
                                            root_footer_drop_check.as_ref().is_some_and(|root| {
                                                val.downcast_ref::<SidebarDragEntry>().is_some_and(
                                                    |e| can_move_entry(&e.path, e.is_dir, root),
                                                )
                                            })
                                        })
                                        .drag_over::<SidebarDragEntry>(move |s, _, _, _| {
                                            s.bg(footer_accent_soft).text_color(footer_accent)
                                        })
                                        .on_drop::<SidebarDragEntry>(cx.listener(
                                            move |this, drag: &SidebarDragEntry, _, cx| {
                                                cx.stop_propagation();
                                                if let Some(root) = root_footer_drop_exec.clone() {
                                                    this.move_workspace_entry(
                                                        drag.path.clone(),
                                                        drag.is_dir,
                                                        root,
                                                        cx,
                                                    );
                                                }
                                            },
                                        ))
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                                if let Some(root) = root_footer_ctx.clone() {
                                                    cx.stop_propagation();
                                                    this.open_tree_context_menu(
                                                        root,
                                                        true,
                                                        true,
                                                        ev.position,
                                                        cx,
                                                    );
                                                }
                                            }),
                                        )
                                        .child(ui_icon(
                                            UiIcon::FolderOpen,
                                            13.0,
                                            c.text_muted.gpui(),
                                        ))
                                        .child(div().flex_1().truncate().child(folder_name)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_1()
                                        .flex_shrink_0()
                                        .child(footer_icon_btn(
                                            "sb-ft-new",
                                            format!("在“{target_dir_name}”中新建文档"),
                                            UiIcon::FilePlus,
                                            Box::new(|this, _, window, cx| {
                                                if let Some(dir) =
                                                    this.workspace_create_target_dir(cx)
                                                {
                                                    this.start_create_doc_in_dir(dir, window, cx);
                                                }
                                            }),
                                        ))
                                        .child(footer_icon_btn(
                                            "sb-ft-new-folder",
                                            format!("在“{target_dir_name}”中新建文件夹"),
                                            UiIcon::FolderPlus,
                                            Box::new(|this, _, window, cx| {
                                                if let Some(dir) =
                                                    this.workspace_create_target_dir(cx)
                                                {
                                                    this.start_create_folder_in_dir(
                                                        dir, window, cx,
                                                    );
                                                }
                                            }),
                                        ))
                                        .child(footer_icon_btn(
                                            "sb-ft-file",
                                            format!(
                                                "打开单篇 Markdown 文档 ({})",
                                                shortcut_label(ShortcutHint::OpenFile)
                                            ),
                                            UiIcon::FileOpen,
                                            Box::new(|this, _, window, cx| {
                                                this.prompt_open_file(window, cx);
                                            }),
                                        ))
                                        .child(footer_icon_btn(
                                            "sb-ft-folder",
                                            format!(
                                                "打开工作区文件夹 ({})",
                                                shortcut_label(ShortcutHint::OpenFolder)
                                            ),
                                            UiIcon::FolderOpen,
                                            Box::new(|this, _, window, cx| {
                                                this.prompt_open_folder(window, cx);
                                            }),
                                        )),
                                )
                        })
                        .into_any_element()
                }
            }
            SidebarTab::Outline => self.render_sidebar_outline_tab(cx),
            SidebarTab::Search => self.render_sidebar_search_tab(cx),
        };

        div()
            .w(px(width))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(c.sidebar_bg.gpui())
            .child(header)
            .child(body)
    }

    fn sidebar_toolbar_btn(
        &self,
        id: &'static str,
        tip: &'static str,
        icon: UiIcon,
        cx: &Context<Self>,
        handler: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let c = &self.theme.colors;
        div()
            .id(id)
            .w(ui_scale::metric(22.0))
            .h(ui_scale::metric(22.0))
            .flex_shrink_0()
            .rounded(px(4.0))
            .border_1()
            .border_color(c.border.gpui())
            .bg(c.editor_bg.gpui())
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(c.border_subtle.gpui()))
            .tooltip(self.build_tooltip(tip))
            .on_click(cx.listener(move |this, _, _, cx| handler(this, cx)))
            .child(ui_icon(icon, 11.5, c.text_secondary.gpui()))
    }

    fn sidebar_flag_btn(
        &self,
        id: &'static str,
        label: &'static str,
        tip: &'static str,
        active: bool,
        cx: &Context<Self>,
        mutate: impl Fn(&mut FindOptions) + 'static,
    ) -> Stateful<Div> {
        let c = &self.theme.colors;
        div()
            .id(id)
            .px_1p5()
            .py(px(2.0))
            .rounded(px(4.0))
            .text_xs()
            .bg(if active {
                c.accent_soft.gpui()
            } else {
                c.editor_bg.gpui()
            })
            .text_color(if active {
                c.accent.gpui()
            } else {
                c.text_muted.gpui()
            })
            .border_1()
            .border_color(if active {
                c.accent.gpui()
            } else {
                c.border.gpui()
            })
            .cursor_pointer()
            .tooltip(self.build_tooltip(tip))
            .on_click(cx.listener(move |this, _, _, cx| {
                mutate(&mut this.global_search.options);
                this.trigger_global_search(true, cx);
            }))
            .child(label)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_outline_row(
        &self,
        id_prefix: &'static str,
        ix: usize,
        level: u8,
        byte_offset: usize,
        active: bool,
        is_direct: bool,
        left_slot: AnyElement,
        title_el: AnyElement,
        drag_state: Option<OutlineRowDragState>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let c = &self.theme.colors;
        let row_h = ui_scale::metric(OUTLINE_ROW_BASE_HEIGHT);
        let accent = c.accent.gpui();
        let accent_soft = c.accent_soft.gpui();
        let text_primary = c.text_primary.gpui();
        let text_secondary = c.text_secondary.gpui();
        let text_muted = c.text_muted.gpui();
        let border_subtle = c.border_subtle.gpui();
        let row_group = SharedString::from(format!("{id_prefix}-{ix}"));
        let indent = if drag_state.is_some() {
            px((level.saturating_sub(1) as f32) * 12.0 + 2.0)
        } else {
            px((level.saturating_sub(1) as f32) * 12.0 + 6.0)
        };

        let grip_slot: Option<AnyElement> = drag_state.map(|ds| {
            let show_grip = ds.draggable && !ds.any_drag_active;
            let mut slot = div()
                .w(px(14.0))
                .h_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(3.0));
            if show_grip {
                slot = slot
                    .cursor(CursorStyle::OpenHand)
                    .opacity(0.0)
                    .group_hover(row_group.clone(), |s| s.opacity(0.85))
                    .child(build_outline_grip_dots(text_muted));
            }
            slot.into_any_element()
        });

        let any_drag_active = drag_state.is_some_and(|ds| ds.any_drag_active);
        let can_grab_row = drag_state.is_some_and(|ds| ds.draggable && !ds.any_drag_active);
        let grab_vis_row = drag_state.map(|ds| ds.vis_row_ix).unwrap_or(0);
        let shift_y = drag_state.map(|ds| ds.shift_y).unwrap_or(0.0);
        let settle_glow = drag_state.map(|ds| ds.settle_glow).unwrap_or(0.0);
        let drop_inside_level = drag_state.and_then(|ds| ds.drop_inside_level);

        div()
            .w_full()
            .h(row_h)
            .child(
                div()
                    .relative()
                    .when(shift_y.abs() >= 0.05, |d| d.top(px(shift_y)))
                    .w_full()
                    .h(row_h)
                    .px_1p5()
                    .py(px(0.5))
                    .child(
                        div()
                            .id((id_prefix, ix))
                            .group(row_group)
                            .w_full()
                            .h_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .pr_2()
                            .rounded(px(4.0))
                            .when(!any_drag_active, |d| d.cursor_pointer())
                            .text_xs()
                            .when(drop_inside_level.is_some(), |d| {
                                d.bg(accent_soft).border_1().border_color(accent)
                            })
                            .when(drop_inside_level.is_none() && settle_glow > 0.01, |d| {
                                d.bg(accent_soft.opacity(0.55 * settle_glow))
                            })
                            .font_weight(if is_direct && (active || level == 1) {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .when(active && drop_inside_level.is_none(), |d| {
                                d.border_l_2().border_color(accent)
                            })
                            .text_color(if active || drop_inside_level.is_some() {
                                accent
                            } else if is_direct {
                                text_secondary
                            } else {
                                text_muted
                            })
                            .when(!any_drag_active, |d| {
                                d.hover(move |s| s.bg(border_subtle).text_color(text_primary))
                            })
                            .when(can_grab_row, |d| {
                                d.on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.begin_outline_drag(ix, grab_vis_row, ev.position, cx);
                                    }),
                                )
                            })
                            .children(grip_slot)
                            .child(div().w(indent).flex_shrink_0())
                            .child(left_slot)
                            .child(div().flex_1().min_w_0().truncate().child(title_el))
                            .when_some(drop_inside_level, |d, new_lvl| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .ml_1()
                                        .px_1()
                                        .rounded(px(3.0))
                                        .bg(accent)
                                        .text_color(c.editor_bg.gpui())
                                        .text_xs()
                                        .child(format!("子级 → H{new_lvl}")),
                                )
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.sidebar.outline_drag.suppress_click {
                                    this.sidebar.outline_drag.suppress_click = false;
                                    return;
                                }
                                if this
                                    .sidebar
                                    .outline_drag
                                    .drag
                                    .as_ref()
                                    .is_some_and(|d| d.activated)
                                {
                                    return;
                                }
                                if let Some(ed) = this.active_editor() {
                                    ed.update(cx, |e, cx| e.jump_to_byte(byte_offset, cx));
                                    this.focus_active_editor(window, cx);
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_sidebar_outline_tab(&self, cx: &Context<Self>) -> AnyElement {
        let c = &self.theme.colors;
        let filter_raw = self
            .sidebar
            .outline_filter_input
            .read(cx)
            .text()
            .to_string();
        let filter_trimmed = filter_raw.trim().to_string();
        let is_filtering = !filter_trimmed.is_empty();

        let toolbar = div()
            .w_full()
            .px_2()
            .py_1p5()
            .border_b_1()
            .border_color(c.border_subtle.gpui())
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(ui_scale::metric(22.0))
                    .px_1p5()
                    .rounded(px(4.0))
                    .bg(c.editor_bg.gpui())
                    .border_1()
                    .border_color(c.border.gpui())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(ui_icon(UiIcon::Search, 11.5, c.text_muted.gpui()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.sidebar.outline_filter_input.clone()),
                    )
                    .when(!filter_raw.is_empty(), |d| {
                        d.child(
                            div()
                                .id("sb-outline-filter-clear")
                                .w(ui_scale::metric(14.0))
                                .h(ui_scale::metric(14.0))
                                .flex_shrink_0()
                                .rounded(px(3.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.bg(c.border_subtle.gpui()))
                                .tooltip(self.build_tooltip("清空筛选"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sidebar
                                        .outline_filter_input
                                        .update(cx, |inp, cx| inp.set_text("", cx));
                                    this.sidebar
                                        .outline_scroll
                                        .scroll_to_item(0, gpui::ScrollStrategy::Top);
                                    this.scroll_outline_to_active(cx);
                                    cx.notify();
                                }))
                                .child(ui_icon(UiIcon::Close, 10.0, c.text_muted.gpui())),
                        )
                    }),
            )
            .child(self.sidebar_toolbar_btn(
                "sb-outline-expand-all",
                "全部展开",
                UiIcon::ChevronDown,
                cx,
                |this, cx| {
                    if let Some(ed) = this.active_editor() {
                        ed.update(cx, |e, cx| {
                            e.doc.expand_all_outline();
                            cx.notify();
                        });
                        cx.notify();
                    }
                },
            ))
            .child(self.sidebar_toolbar_btn(
                "sb-outline-collapse-all",
                "全部折叠",
                UiIcon::ChevronRight,
                cx,
                |this, cx| {
                    if let Some(ed) = this.active_editor() {
                        ed.update(cx, |e, cx| {
                            e.doc.collapse_all_outline();
                            cx.notify();
                        });
                        cx.notify();
                    }
                },
            ));

        let (has_outline, active_outline_idx, normal_rows, filter_rows) = if let Some(ed_handle) =
            self.active_editor()
        {
            let ed = ed_handle.read(cx);
            let active_idx = ed
                .viewport_active_outline_idx()
                .or_else(|| ed.doc.active_outline());
            if is_filtering {
                let frows = filter_outline_indices(&ed.doc.outline, &filter_trimmed);
                (!ed.doc.outline.is_empty(), active_idx, Vec::new(), frows)
            } else {
                let vrows = build_visible_outline_rows(&ed.doc.outline, &ed.doc.outline_collapsed);
                (!ed.doc.outline.is_empty(), active_idx, vrows, Vec::new())
            }
        } else {
            (false, None, Vec::new(), Vec::new())
        };

        let list_body: AnyElement = if !has_outline {
            div()
                .flex_1()
                .p_5()
                .text_xs()
                .text_color(c.text_muted.gpui())
                .child("当前文档暂无标题")
                .into_any_element()
        } else if is_filtering && filter_rows.is_empty() {
            div()
                .flex_1()
                .p_5()
                .text_xs()
                .text_color(c.text_muted.gpui())
                .child("未找到匹配的标题")
                .into_any_element()
        } else if is_filtering {
            let row_count = filter_rows.len();
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .py(px(OUTLINE_LIST_PAD_Y))
                .child(
                    uniform_list(
                        "sb-outline-scroll",
                        row_count,
                        cx.processor(move |this, range: Range<usize>, window, cx| {
                            let Some(ed_handle) = this.active_editor() else {
                                return Vec::new();
                            };
                            let c = &this.theme.colors;
                            let base_font = window.text_style().font();
                            let accent = c.accent.gpui();
                            let text_secondary = c.text_secondary.gpui();

                            let slice: Vec<(usize, bool, Vec<usize>, u8, usize, String)> = {
                                let ed = ed_handle.read(cx);
                                range
                                    .filter_map(|row_ix| {
                                        let row = filter_rows.get(row_ix)?;
                                        let item = ed.doc.outline.get(row.outline_index)?;
                                        Some((
                                            row.outline_index,
                                            row.is_direct_match,
                                            row.matched_char_indices.clone(),
                                            item.level,
                                            item.byte_offset,
                                            item.title.clone(),
                                        ))
                                    })
                                    .collect()
                            };

                            slice
                                .into_iter()
                                .map(
                                    |(ix, is_direct, matched_chars, level, byte_offset, title)| {
                                        let active = active_outline_idx == Some(ix);
                                        let title_el: AnyElement = if is_direct {
                                            let base_col =
                                                if active { accent } else { text_secondary };
                                            let base_weight = if active || level == 1 {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            };
                                            build_highlighted_styled_text(
                                                &title,
                                                &matched_chars,
                                                &base_font,
                                                base_col,
                                                base_weight,
                                                accent,
                                            )
                                            .into_any_element()
                                        } else {
                                            // 直接传递文本元素以继承外层 `.flex_1().min_w_0().truncate()` 单行省略号约束。
                                            SharedString::from(title).into_any_element()
                                        };
                                        let left_slot = div()
                                            .w(px(14.0))
                                            .h(px(14.0))
                                            .flex_shrink_0()
                                            .into_any_element();
                                        this.render_outline_row(
                                            "sb-outline-filter-item",
                                            ix,
                                            level,
                                            byte_offset,
                                            active,
                                            is_direct,
                                            left_slot,
                                            title_el,
                                            None,
                                            cx,
                                        )
                                    },
                                )
                                .collect()
                        }),
                    )
                    .flex_1()
                    .h_full()
                    .track_scroll(self.sidebar.outline_scroll.clone()),
                )
                .into_any_element()
        } else {
            let active_doc_id = self.active_editor().map(|ed| ed.read(cx).doc.id);
            // 激活拖动时按重排槽位表渲染（源子树收拢进悬浮条，其余行平滑挤压让位，空槽精确落在落点处）。
            let active_drag_slots: Option<Vec<OutlineDragSlot>> = self
                .sidebar
                .outline_drag
                .drag
                .as_ref()
                .filter(|d| d.activated && active_doc_id == Some(d.doc_id))
                .map(|d| build_outline_drag_slots(&d.drag_rows, d.src_drag_row, d.gap_slot));
            let row_count = active_drag_slots
                .as_ref()
                .map(|slots| slots.len())
                .unwrap_or(normal_rows.len());

            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .py(px(OUTLINE_LIST_PAD_Y))
                .child(
                    uniform_list(
                        "sb-outline-scroll",
                        row_count,
                        cx.processor(move |this, range: Range<usize>, _window, cx| {
                            let Some(ed_handle) = this.active_editor() else {
                                return Vec::new();
                            };
                            let c = &this.theme.colors;
                            let row_h = ui_scale::metric(OUTLINE_ROW_BASE_HEIGHT);
                            let accent = c.accent.gpui();
                            let accent_soft = c.accent_soft.gpui();
                            let border = c.border.gpui();
                            let text_muted = c.text_muted.gpui();
                            let border_subtle = c.border_subtle.gpui();

                            /// 未过滤大纲可视窗口内单个槽位的渲染快照，尽早释放编辑器读借用。
                            enum VisibleOutlineSlotItem {
                                Gap {
                                    src_level: u8,
                                    target: Option<crate::app_state::OutlineDropTarget>,
                                },
                                Row {
                                    vis_row_ix: usize,
                                    ix: usize,
                                    draggable: bool,
                                    is_collapsed: bool,
                                    show_toggle: bool,
                                    level: u8,
                                    byte_offset: usize,
                                    title: String,
                                    any_drag_active: bool,
                                    shift_y: f32,
                                    settle_glow: f32,
                                    drop_inside_level: Option<u8>,
                                },
                            }

                            let visible_slice: Vec<VisibleOutlineSlotItem> = {
                                let ed = ed_handle.read(cx);
                                let doc_id = ed.doc.id;
                                let allow_drag = !ed.doc.is_loading_full;
                                if let Some(slots) = active_drag_slots.as_ref()
                                    && let Some(drag) = this
                                        .sidebar
                                        .outline_drag
                                        .drag
                                        .as_ref()
                                        .filter(|d| d.activated && d.doc_id == doc_id)
                                {
                                    let inside_target =
                                        drag.target.and_then(|t| match t.position {
                                            OutlineDropPosition::Inside(_) => {
                                                Some((t.target_outline_idx, t.new_root_level))
                                            }
                                            _ => None,
                                        });
                                    range
                                        .filter_map(|slot_ix| {
                                            match slots.get(slot_ix).copied()? {
                                                OutlineDragSlot::Gap => {
                                                    Some(VisibleOutlineSlotItem::Gap {
                                                        src_level: drag.src_level,
                                                        target: drag.target,
                                                    })
                                                }
                                                OutlineDragSlot::Row(row) => {
                                                    let item =
                                                        ed.doc.outline.get(row.outline_index)?;
                                                    let shift_y = drag
                                                        .row_shifts
                                                        .get(&row.outline_index)
                                                        .copied()
                                                        .unwrap_or(0.0);
                                                    let drop_inside_level = inside_target
                                                        .filter(|(t_ix, _)| {
                                                            *t_ix == row.outline_index
                                                        })
                                                        .map(|(_, lvl)| lvl);
                                                    Some(VisibleOutlineSlotItem::Row {
                                                        vis_row_ix: slot_ix,
                                                        ix: row.outline_index,
                                                        draggable: false,
                                                        is_collapsed: row.is_collapsed,
                                                        show_toggle: row.show_toggle,
                                                        level: item.level,
                                                        byte_offset: item.byte_offset,
                                                        title: item.title.clone(),
                                                        any_drag_active: true,
                                                        shift_y,
                                                        settle_glow: 0.0,
                                                        drop_inside_level,
                                                    })
                                                }
                                            }
                                        })
                                        .collect()
                                } else {
                                    let settle = this
                                        .sidebar
                                        .outline_drag
                                        .settle
                                        .filter(|s| s.doc_id == doc_id);
                                    range
                                        .filter_map(|row_ix| {
                                            let row = normal_rows.get(row_ix)?;
                                            let item = ed.doc.outline.get(row.outline_index)?;
                                            let draggable = allow_drag
                                                && is_outline_item_draggable(
                                                    &ed.doc.blocks,
                                                    &ed.doc.outline,
                                                    row.outline_index,
                                                );
                                            let shift_y = settle
                                                .filter(|s| s.outline_idx == row.outline_index)
                                                .map(|s| s.offset)
                                                .unwrap_or(0.0);
                                            let settle_glow =
                                                (shift_y.abs() / 36.0).clamp(0.0, 1.0);
                                            Some(VisibleOutlineSlotItem::Row {
                                                vis_row_ix: row_ix,
                                                ix: row.outline_index,
                                                draggable,
                                                is_collapsed: row.is_collapsed,
                                                show_toggle: row.show_toggle,
                                                level: item.level,
                                                byte_offset: item.byte_offset,
                                                title: item.title.clone(),
                                                any_drag_active: false,
                                                shift_y,
                                                settle_glow,
                                                drop_inside_level: None,
                                            })
                                        })
                                        .collect()
                                }
                            };

                            visible_slice
                                .into_iter()
                                .map(|slot_item| match slot_item {
                                    VisibleOutlineSlotItem::Gap { src_level, target } => {
                                        render_outline_drag_gap_slot(
                                            row_h,
                                            src_level,
                                            target,
                                            accent,
                                            accent_soft,
                                            border,
                                            border_subtle,
                                            text_muted,
                                        )
                                    }
                                    VisibleOutlineSlotItem::Row {
                                        vis_row_ix,
                                        ix,
                                        draggable,
                                        is_collapsed,
                                        show_toggle,
                                        level,
                                        byte_offset,
                                        title,
                                        any_drag_active,
                                        shift_y,
                                        settle_glow,
                                        drop_inside_level,
                                    } => {
                                        let active = active_outline_idx == Some(ix);
                                        let drag_state = OutlineRowDragState {
                                            vis_row_ix,
                                            draggable,
                                            any_drag_active,
                                            shift_y,
                                            settle_glow,
                                            drop_inside_level,
                                        };
                                        let left_slot = div()
                                            .id(("sb-outline-toggle", ix))
                                            .w(px(14.0))
                                            .h(px(14.0))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(3.0))
                                            .when(show_toggle && !any_drag_active, |d| {
                                                d.cursor_pointer()
                                                    .hover(move |s| s.bg(border_subtle))
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        // 折叠箭头阻断整行抓取，确保点击箭头仅展开/折叠。
                                                        cx.stop_propagation();
                                                    })
                                            })
                                            .child(if show_toggle {
                                                ui_icon(
                                                    if is_collapsed {
                                                        UiIcon::ChevronRight
                                                    } else {
                                                        UiIcon::ChevronDown
                                                    },
                                                    11.0,
                                                    text_muted,
                                                )
                                                .into_any_element()
                                            } else {
                                                div().into_any_element()
                                            })
                                            .when(show_toggle, |d| {
                                                d.on_click(cx.listener(move |this, _, _, cx| {
                                                    if this
                                                        .sidebar
                                                        .outline_drag
                                                        .drag
                                                        .as_ref()
                                                        .is_some_and(|d| d.activated)
                                                    {
                                                        return;
                                                    }
                                                    cx.stop_propagation();
                                                    if let Some(ed) = this.active_editor() {
                                                        ed.update(cx, |e, cx| {
                                                            e.toggle_outline_collapsed(byte_offset);
                                                            cx.notify();
                                                        });
                                                        cx.notify();
                                                    }
                                                }))
                                            })
                                            .into_any_element();
                                        // 直接传递文本元素以继承外层 `.flex_1().min_w_0().truncate()` 单行省略号约束。
                                        let title_el = SharedString::from(title).into_any_element();
                                        this.render_outline_row(
                                            "sb-outline-item",
                                            ix,
                                            level,
                                            byte_offset,
                                            active,
                                            true,
                                            left_slot,
                                            title_el,
                                            Some(drag_state),
                                            cx,
                                        )
                                    }
                                })
                                .collect()
                        }),
                    )
                    .flex_1()
                    .h_full()
                    .track_scroll(self.sidebar.outline_scroll.clone()),
                )
                .into_any_element()
        };

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(list_body)
            .into_any_element()
    }

    fn render_sidebar_search_tab(&self, cx: &Context<Self>) -> AnyElement {
        let c = &self.theme.colors;
        let query_empty = self.global_search.input.read(cx).text().is_empty();
        let has_error = self.global_search.error.is_some();

        let status_el: Option<AnyElement> = if let Some(err) = &self.global_search.error {
            Some(
                div()
                    .id("sb-search-error")
                    .w_full()
                    .truncate()
                    .text_xs()
                    .text_color(c.danger.gpui())
                    .tooltip(self.build_tooltip(err.clone()))
                    .child(err.clone())
                    .into_any_element(),
            )
        } else if self.global_search.in_flight {
            Some(
                div()
                    .w_full()
                    .truncate()
                    .text_xs()
                    .text_color(c.text_muted.gpui())
                    .child("正在搜索…")
                    .into_any_element(),
            )
        } else if let Some(outcome) = &self.global_search.outcome {
            let summary = format_global_search_status(outcome);
            Some(
                div()
                    .id("sb-search-status")
                    .w_full()
                    .truncate()
                    .text_xs()
                    .text_color(c.text_muted.gpui())
                    .tooltip(self.build_tooltip(summary.clone()))
                    .child(summary)
                    .into_any_element(),
            )
        } else {
            None
        };

        let header_controls = div()
            .w_full()
            .px_2()
            .py_2()
            .border_b_1()
            .border_color(c.border_subtle.gpui())
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .w_full()
                    .px_1p5()
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .bg(c.editor_bg.gpui())
                    .border_1()
                    .border_color(if has_error {
                        c.danger.gpui()
                    } else {
                        c.border.gpui()
                    })
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(ui_icon(UiIcon::Search, 12.0, c.text_muted.gpui()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.global_search.input.clone()),
                    )
                    .when(!query_empty, |d| {
                        d.child(
                            div()
                                .id("sb-search-clear")
                                .w(ui_scale::metric(14.0))
                                .h(ui_scale::metric(14.0))
                                .flex_shrink_0()
                                .rounded(px(3.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.bg(c.border_subtle.gpui()))
                                .tooltip(self.build_tooltip("清空搜索"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.global_search
                                        .input
                                        .update(cx, |inp, cx| inp.set_text("", cx));
                                    this.trigger_global_search(true, cx);
                                }))
                                .child(ui_icon(UiIcon::Close, 10.0, c.text_muted.gpui())),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(self.sidebar_flag_btn(
                        "sb-search-case",
                        "Aa",
                        "区分大小写",
                        self.global_search.options.case_sensitive,
                        cx,
                        |o| o.case_sensitive = !o.case_sensitive,
                    ))
                    .child(self.sidebar_flag_btn(
                        "sb-search-word",
                        "\\b",
                        "全词匹配",
                        self.global_search.options.whole_word,
                        cx,
                        |o| o.whole_word = !o.whole_word,
                    ))
                    .child(self.sidebar_flag_btn(
                        "sb-search-regex",
                        ".*",
                        "使用正则表达式",
                        self.global_search.options.use_regex,
                        cx,
                        |o| o.use_regex = !o.use_regex,
                    )),
            )
            .children(status_el);

        let rows = self
            .global_search
            .outcome
            .as_ref()
            .map(|o| flatten_global_search_rows(o, &self.global_search.collapsed_files))
            .unwrap_or_default();

        let results_body: AnyElement = if query_empty && self.global_search.error.is_none() {
            let hint = if self.workspace.tree.root.is_some() {
                "输入关键字搜索工作区 Markdown 文档"
            } else {
                "输入关键字搜索已打开文档（或打开文件夹检索整个工作区）"
            };
            div()
                .flex_1()
                .p_4()
                .text_xs()
                .text_color(c.text_muted.gpui())
                .child(hint)
                .into_any_element()
        } else if rows.is_empty()
            && !self.global_search.in_flight
            && self.global_search.error.is_none()
        {
            div()
                .flex_1()
                .p_4()
                .text_xs()
                .text_color(c.text_muted.gpui())
                .child("未找到匹配内容")
                .into_any_element()
        } else if rows.is_empty() {
            div().flex_1().into_any_element()
        } else {
            let row_count = rows.len();
            uniform_list(
                "sb-search-scroll",
                row_count,
                cx.processor(move |this, range: Range<usize>, window, cx| {
                    let Some(outcome) = this.global_search.outcome.as_ref() else {
                        return Vec::new();
                    };
                    let c = &this.theme.colors;
                    let base_font = window.text_style().font();
                    let row_h = ui_scale::metric(25.0);
                    let accent = c.accent.gpui();
                    let text_primary = c.text_primary.gpui();
                    let text_secondary = c.text_secondary.gpui();
                    let text_muted = c.text_muted.gpui();
                    let border_subtle = c.border_subtle.gpui();

                    let mut items: Vec<AnyElement> =
                        Vec::with_capacity(range.end.saturating_sub(range.start));
                    for row_ix in range {
                        let Some(row) = rows.get(row_ix).copied() else {
                            continue;
                        };
                        match row {
                            GlobalSearchRow::FileHeader { file_ix, collapsed } => {
                                let Some(file_res) = outcome.files.get(file_ix) else {
                                    continue;
                                };
                                let file_path = file_res.path.clone();
                                let rel_path_tip = file_res.rel_path.clone();
                                let (name_str, dir_opt) =
                                    split_rel_path_name_and_dir(&file_res.rel_path);
                                let file_name = name_str.to_string();
                                let rel_dir = dir_opt.map(str::to_string);
                                let has_dir = rel_dir.is_some();
                                let count_label = file_res.total_in_file.to_string();

                                items.push(
                                    div()
                                        .w_full()
                                        .h(row_h)
                                        .px_1()
                                        .py(px(0.5))
                                        .child(
                                            div()
                                                .id(("sb-search-file", file_ix))
                                                .w_full()
                                                .h_full()
                                                .px_1p5()
                                                .rounded(px(4.0))
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap_1()
                                                .text_xs()
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(border_subtle))
                                                .tooltip(this.build_tooltip(rel_path_tip))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    if !this
                                                        .global_search
                                                        .collapsed_files
                                                        .remove(&file_path)
                                                    {
                                                        this.global_search
                                                            .collapsed_files
                                                            .insert(file_path.clone());
                                                    }
                                                    cx.notify();
                                                }))
                                                .child(ui_icon(
                                                    if collapsed {
                                                        UiIcon::ChevronRight
                                                    } else {
                                                        UiIcon::ChevronDown
                                                    },
                                                    11.0,
                                                    text_muted,
                                                ))
                                                .child(ui_icon(UiIcon::FileText, 12.5, accent))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_row()
                                                        .items_baseline()
                                                        .gap_1()
                                                        .overflow_hidden()
                                                        .child(
                                                            div()
                                                                .when(has_dir, |d| {
                                                                    d.max_w(px(132.0))
                                                                })
                                                                .flex_shrink_0()
                                                                .truncate()
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(text_primary)
                                                                .child(file_name),
                                                        )
                                                        .when_some(rel_dir, |d, dir| {
                                                            d.child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .truncate()
                                                                    .text_color(text_muted)
                                                                    .child(dir),
                                                            )
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .px_1p5()
                                                        .py(px(0.5))
                                                        .rounded_full()
                                                        .bg(border_subtle)
                                                        .text_xs()
                                                        .text_color(text_secondary)
                                                        .child(count_label),
                                                ),
                                        )
                                        .into_any_element(),
                                );
                            }
                            GlobalSearchRow::MatchLine { file_ix, hit_ix } => {
                                let Some(file_res) = outcome.files.get(file_ix) else {
                                    continue;
                                };
                                let Some(hit) = file_res.matches.get(hit_ix) else {
                                    continue;
                                };
                                let hit_path = file_res.path.clone();
                                let hit_range = hit.byte_range.clone();
                                let line_label = hit.line_number.to_string();
                                let matched_chars = char_indices_for_byte_range(
                                    &hit.preview_text,
                                    hit.highlight_range.clone(),
                                );
                                let snippet_el = build_highlighted_styled_text(
                                    &hit.preview_text,
                                    &matched_chars,
                                    &base_font,
                                    text_secondary,
                                    FontWeight::NORMAL,
                                    accent,
                                );

                                items.push(
                                    div()
                                        .w_full()
                                        .h(row_h)
                                        .px_1()
                                        .py(px(0.5))
                                        .child(
                                            div()
                                                .id(("sb-search-hit", row_ix))
                                                .w_full()
                                                .h_full()
                                                .pl(px(22.0))
                                                .pr_1p5()
                                                .rounded(px(4.0))
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap_1p5()
                                                .text_xs()
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(border_subtle))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        cx.stop_propagation();
                                                        this.jump_to_global_search_hit(
                                                            hit_path.clone(),
                                                            hit_range.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                ))
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .min_w(px(22.0))
                                                        .text_right()
                                                        .text_color(text_muted)
                                                        .child(line_label),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .child(snippet_el),
                                                ),
                                        )
                                        .into_any_element(),
                                );
                            }
                        }
                    }
                    items
                }),
            )
            .flex_1()
            .h_full()
            .py_1p5()
            .track_scroll(self.global_search.scroll.clone())
            .into_any_element()
        };

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header_controls)
            .child(results_body)
            .into_any_element()
    }

    fn tree_row_action_btn(
        &self,
        id: (&'static str, usize),
        tooltip_text: &'static str,
        icon: UiIcon,
        danger: bool,
        cx: &Context<Self>,
        handler: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let base_fg = c.text_muted.gpui();
        let hover_fg = if danger {
            c.danger.gpui()
        } else {
            c.text_primary.gpui()
        };
        let grp = gpui::SharedString::from(format!("{}-{}", id.0, id.1));
        div()
            .id(id)
            .group(grp.clone())
            .w(px(19.0))
            .h(px(19.0))
            .rounded(px(3.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(c.popup_bg.gpui()))
            .tooltip(self.build_tooltip(tooltip_text))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                handler(this, window, cx);
            }))
            .child(ui_icon(icon, 11.5, base_fg).group_hover(grp, move |s| s.text_color(hover_fg)))
    }

    fn render_sidebar_inline_row(
        &self,
        depth: usize,
        is_dir: bool,
        id: &'static str,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let indent = px((depth as f32) * 14.0 + 10.0);
        let inline_bounds_ref = self.sidebar.inline_bounds.clone();
        div()
            .w_full()
            .on_children_prepainted(move |bounds, _, _| {
                inline_bounds_ref.set(bounds.first().copied());
            })
            .child(
                div()
                    .id(id)
                    .w_full()
                    .pl(indent)
                    .pr_1p5()
                    .py(px(3.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1p5()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(is_dir, |d| {
                        d.child(div().w(px(11.0)).flex_shrink_0()).child(ui_icon(
                            UiIcon::Folder,
                            13.0,
                            c.accent.gpui(),
                        ))
                    })
                    .when(!is_dir, |d| {
                        d.child(div().w(px(11.0)).flex_shrink_0()).child(ui_icon(
                            UiIcon::FileText,
                            13.0,
                            c.accent.gpui(),
                        ))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_1p5()
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(c.editor_bg.gpui())
                            .border_1()
                            .border_color(c.accent.gpui())
                            .child(self.sidebar.inline_input.clone()),
                    )
                    .child(
                        div()
                            .id("sb-inline-ok")
                            .w(ui_scale::metric(18.0))
                            .h(ui_scale::metric(18.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(c.accent_soft.gpui()))
                            .tooltip(self.build_tooltip("确认 (Enter)"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.commit_sidebar_inline_edit_with_window(Some(window), cx);
                            }))
                            .child(ui_icon(UiIcon::Check, 11.5, c.accent.gpui())),
                    )
                    .child(
                        div()
                            .id("sb-inline-cancel")
                            .w(ui_scale::metric(18.0))
                            .h(ui_scale::metric(18.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(c.border_subtle.gpui()))
                            .tooltip(self.build_tooltip("取消 (Esc)"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.cancel_sidebar_inline_edit(Some(window), cx);
                            }))
                            .child(ui_icon(UiIcon::Close, 10.5, c.text_muted.gpui())),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::PathBuf;
    use zeroview_core::OutlineItem;
    use zeroview_workspace::{SearchLineHit, WorkspaceSearchFileResult, WorkspaceSearchOutcome};

    #[test]
    fn flatten_global_search_rows_respects_collapsed_files() {
        let p1 = PathBuf::from("/ws/a.md");
        let p2 = PathBuf::from("/ws/b.md");
        let outcome = WorkspaceSearchOutcome {
            files: vec![
                WorkspaceSearchFileResult {
                    path: p1.clone(),
                    rel_path: "a.md".into(),
                    matches: vec![SearchLineHit {
                        line_number: 3,
                        byte_range: 10..15,
                        preview_text: "hello world".into(),
                        highlight_range: 0..5,
                    }],
                    total_in_file: 1,
                },
                WorkspaceSearchFileResult {
                    path: p2.clone(),
                    rel_path: "b.md".into(),
                    matches: vec![SearchLineHit {
                        line_number: 7,
                        byte_range: 20..25,
                        preview_text: "hello again".into(),
                        highlight_range: 0..5,
                    }],
                    total_in_file: 1,
                },
            ],
            total_matches: 2,
            scanned_files: 2,
            skipped_large_files: 0,
            truncated: false,
            cancelled: false,
        };
        let mut collapsed = HashSet::new();
        collapsed.insert(p1.clone());
        let rows = flatten_global_search_rows(&outcome, &collapsed);
        // 文件 a 折叠（仅 1 行文件头），文件 b 展开（1 行文件头 + 1 行命中）
        assert_eq!(rows.len(), 3);
        assert!(matches!(
            rows[0],
            GlobalSearchRow::FileHeader {
                file_ix: 0,
                collapsed: true
            }
        ));
        assert!(matches!(
            rows[1],
            GlobalSearchRow::FileHeader {
                file_ix: 1,
                collapsed: false
            }
        ));
        assert!(matches!(
            rows[2],
            GlobalSearchRow::MatchLine {
                file_ix: 1,
                hit_ix: 0
            }
        ));
    }

    #[test]
    fn visible_outline_row_for_index_accounts_for_collapsed_headings() {
        let outline = vec![
            OutlineItem {
                block_index: 0,
                level: 1,
                title: "第一章".into(),
                byte_offset: 0,
                line: 0,
            },
            OutlineItem {
                block_index: 1,
                level: 2,
                title: "1.1 小节".into(),
                byte_offset: 20,
                line: 2,
            },
            OutlineItem {
                block_index: 2,
                level: 1,
                title: "第二章".into(),
                byte_offset: 50,
                line: 4,
            },
        ];
        let mut collapsed = HashSet::new();
        let expanded_rows = build_visible_outline_rows(&outline, &collapsed);
        assert_eq!(expanded_rows.len(), 3);
        assert_eq!(visible_outline_row_for_index(&expanded_rows, 2), Some(2));

        collapsed.insert(0);
        let collapsed_rows = build_visible_outline_rows(&outline, &collapsed);
        assert_eq!(collapsed_rows.len(), 2);
        assert!(collapsed_rows[0].is_collapsed);
        assert!(collapsed_rows[0].show_toggle);
        // 1.1 小节被父级折叠隐藏，不应返回可视行号；第二章顺移至第 1 行
        assert_eq!(visible_outline_row_for_index(&collapsed_rows, 1), None);
        assert_eq!(visible_outline_row_for_index(&collapsed_rows, 2), Some(1));
    }

    #[test]
    fn char_indices_for_byte_range_handles_multibyte_utf8() {
        let text = "…测试hello世界";
        // "…" (3 bytes, char 0), "测" (3 bytes, char 1), "试" (3 bytes, char 2),
        // "hello" (5 bytes, chars 3..8)
        let start = "…测试".len();
        let end = start + "hello".len();
        assert_eq!(
            char_indices_for_byte_range(text, start..end),
            vec![3, 4, 5, 6, 7]
        );
        // 空区间或越界字节区间安全处理
        assert!(char_indices_for_byte_range(text, 5..5).is_empty());
        assert_eq!(char_indices_for_byte_range("中文", 0..999), vec![0, 1]);
    }

    #[test]
    fn format_global_search_status_reports_counts_and_limits() {
        let empty = WorkspaceSearchOutcome {
            scanned_files: 12,
            ..Default::default()
        };
        assert!(format_global_search_status(&empty).contains("未找到匹配"));

        let limited = WorkspaceSearchOutcome {
            files: vec![WorkspaceSearchFileResult {
                path: PathBuf::from("/ws/a.md"),
                rel_path: "a.md".into(),
                matches: Vec::new(),
                total_in_file: 3,
            }],
            total_matches: 3,
            scanned_files: 5,
            skipped_large_files: 2,
            truncated: true,
            cancelled: false,
        };
        let status = format_global_search_status(&limited);
        assert!(status.contains("1 个文件"));
        assert!(status.contains("3 处命中"));
        assert!(status.contains("2 个超大文件"));
        assert!(status.contains("上限") || status.contains("截断"));
    }

    #[test]
    fn split_rel_path_name_and_dir_handles_nested_and_root_files() {
        assert_eq!(
            split_rel_path_name_and_dir("README.md"),
            ("README.md", None)
        );
        assert_eq!(
            split_rel_path_name_and_dir("docs/guide/intro.md"),
            ("intro.md", Some("docs/guide"))
        );
    }

    #[test]
    fn hit_test_outline_drop_zone_splits_three_zones_clamps_h6_and_checks_bounds() {
        let levels = [1u8, 2, 6];
        let level_at = |ix: usize| levels[ix];
        // list_x: 0..240, list_y: 100..300, row_h = 25.0, pad_top = 0.0, scroll_y = 0.0
        // 第 0 行 (H1, y: 100..125)：上 28% (<107) -> Before，中 44% (107..118) -> Inside，下 28% (>118) -> After
        assert_eq!(
            hit_test_outline_drop_zone(
                60.0, 103.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
            ),
            Some((0, OutlineRowHitZone::Before))
        );
        assert_eq!(
            hit_test_outline_drop_zone(
                60.0, 112.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
            ),
            Some((0, OutlineRowHitZone::Inside))
        );
        assert_eq!(
            hit_test_outline_drop_zone(
                60.0, 122.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
            ),
            Some((0, OutlineRowHitZone::After))
        );

        // 第 2 行 (H6, y: 150..175)：二分无 Inside
        assert_eq!(
            hit_test_outline_drop_zone(
                60.0, 160.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
            ),
            Some((2, OutlineRowHitZone::Before))
        );
        assert_eq!(
            hit_test_outline_drop_zone(
                60.0, 164.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
            ),
            Some((2, OutlineRowHitZone::After))
        );

        // 末尾空白区 (y = 220) 吸附至最后一行 After；顶部容差负偏移 (y = 90) 吸附至第 0 行 Before
        assert_eq!(
            hit_test_outline_drop_zone(
                60.0, 220.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
            ),
            Some((2, OutlineRowHitZone::After))
        );
        assert_eq!(
            hit_test_outline_drop_zone(
                60.0, 90.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
            ),
            Some((0, OutlineRowHitZone::Before))
        );

        // 向下滚动 25px (scroll_offset_y = -25.0) 后，y = 112 应命中第 1 行 (H2) 的 Inside
        assert_eq!(
            hit_test_outline_drop_zone(
                60.0, 112.0, 0.0, 240.0, 100.0, 300.0, -25.0, 0.0, 25.0, 3, level_at
            ),
            Some((1, OutlineRowHitZone::Inside))
        );

        // 超出水平容差 (x < list_left - 24 或 x > list_right + 48) 或垂直容差 (y < list_top - 40 或 y > list_bottom + 40) -> 返回 None（松手取消）
        assert_eq!(
            hit_test_outline_drop_zone(
                -25.0, 112.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
            ),
            None
        );
        assert_eq!(
            hit_test_outline_drop_zone(
                300.0, 112.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
            ),
            None
        );
        assert_eq!(
            hit_test_outline_drop_zone(
                60.0, 59.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
            ),
            None
        );
        assert_eq!(
            hit_test_outline_drop_zone(
                60.0, 350.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at
            ),
            None
        );

        // 空大纲列表 (visible_row_count == 0) 始终返回 None
        assert_eq!(
            hit_test_outline_drop_zone(
                60.0, 112.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 0, level_at
            ),
            None
        );

        // 精确比例边界（0.28 / 0.72 / H6 0.5）
        assert_eq!(
            hit_test_outline_drop_zone(
                60.0,
                100.0 + 25.0 * 0.28,
                0.0,
                240.0,
                100.0,
                300.0,
                0.0,
                0.0,
                25.0,
                3,
                level_at
            ),
            Some((0, OutlineRowHitZone::Inside))
        );
        assert_eq!(
            hit_test_outline_drop_zone(
                60.0,
                100.0 + 25.0 * 0.72,
                0.0,
                240.0,
                100.0,
                300.0,
                0.0,
                0.0,
                25.0,
                3,
                level_at
            ),
            Some((0, OutlineRowHitZone::Inside))
        );
        assert_eq!(
            hit_test_outline_drop_zone(
                60.0,
                150.0 + 25.0 * 0.5,
                0.0,
                240.0,
                100.0,
                300.0,
                0.0,
                0.0,
                25.0,
                3,
                level_at
            ),
            Some((2, OutlineRowHitZone::After))
        );

        // 非零外层上留白 pad_top = OUTLINE_LIST_PAD_Y (8.0)
        assert_eq!(
            hit_test_outline_drop_zone(
                60.0,
                107.0,
                0.0,
                240.0,
                100.0,
                300.0,
                0.0,
                OUTLINE_LIST_PAD_Y,
                25.0,
                3,
                level_at,
            ),
            Some((0, OutlineRowHitZone::Before))
        );
        assert_eq!(
            hit_test_outline_drop_zone(
                60.0,
                120.0,
                0.0,
                240.0,
                100.0,
                300.0,
                0.0,
                OUTLINE_LIST_PAD_Y,
                25.0,
                3,
                level_at,
            ),
            Some((0, OutlineRowHitZone::Inside))
        );
    }

    #[test]
    fn compute_outline_autoscroll_delta_scales_near_edges_and_stops_at_limits() {
        // list_y: 100..400, max_scroll_y = 200.0, 当前滚动位置 scroll_offset_y = -50.0
        // 顶部热区内 (y = 105) -> 正值（向 0 方向回滚）
        let up = compute_outline_autoscroll_delta(105.0, 100.0, 400.0, -50.0, 200.0);
        assert!(up > 3.0 && up <= 12.0);
        // 底部热区内 (y = 395) -> 负值（向 -max_scroll_y 方向下滚）
        let down = compute_outline_autoscroll_delta(395.0, 100.0, 400.0, -50.0, 200.0);
        assert!((-12.0..-3.0).contains(&down));
        // 中间静默区 -> 0.0
        assert_eq!(
            compute_outline_autoscroll_delta(250.0, 100.0, 400.0, -50.0, 200.0),
            0.0
        );
        // 已滚到顶 (scroll_offset_y = 0.0) 或已滚到底 (-200.0) -> 停止滚动
        assert_eq!(
            compute_outline_autoscroll_delta(102.0, 100.0, 400.0, 0.0, 200.0),
            0.0
        );
        assert_eq!(
            compute_outline_autoscroll_delta(398.0, 100.0, 400.0, -200.0, 200.0),
            0.0
        );
        // 垂直容差边沿以内（list_top - 40..list_top 与 list_bottom..list_bottom + 40）仍按极限速度滚动
        assert_eq!(
            compute_outline_autoscroll_delta(70.0, 100.0, 400.0, -50.0, 200.0),
            12.0
        );
        assert_eq!(
            compute_outline_autoscroll_delta(430.0, 100.0, 400.0, -50.0, 200.0),
            -12.0
        );
        // 越出纵向取消区（< list_top - 40.0 或 > list_bottom + 40.0）必须停止滚动
        assert_eq!(
            compute_outline_autoscroll_delta(59.0, 100.0, 400.0, -50.0, 200.0),
            0.0
        );
        assert_eq!(
            compute_outline_autoscroll_delta(441.0, 100.0, 400.0, -50.0, 200.0),
            0.0
        );
    }

    #[test]
    fn outline_drag_slots_fold_subtree_compute_gap_and_ease_shifts_smoothly() {
        let outline = vec![
            OutlineItem {
                block_index: 0,
                level: 1,
                title: "A".into(),
                byte_offset: 0,
                line: 0,
            },
            OutlineItem {
                block_index: 1,
                level: 2,
                title: "A1".into(),
                byte_offset: 10,
                line: 2,
            },
            OutlineItem {
                block_index: 2,
                level: 2,
                title: "A2".into(),
                byte_offset: 20,
                line: 4,
            },
            OutlineItem {
                block_index: 3,
                level: 1,
                title: "B".into(),
                byte_offset: 30,
                line: 6,
            },
            OutlineItem {
                block_index: 4,
                level: 2,
                title: "B1".into(),
                byte_offset: 40,
                line: 8,
            },
            OutlineItem {
                block_index: 5,
                level: 1,
                title: "C".into(),
                byte_offset: 50,
                line: 10,
            },
        ];
        let visible = build_visible_outline_rows(&outline, &HashSet::new());
        assert_eq!(visible.len(), 6);

        // 1. 抓取 # A (outline 0..3)：自动收拢自身子项 A1/A2，剩余拖动列表为 [A, B, B1, C]
        let (drag_rows, src_row) = fold_dragged_subtree_rows(&visible, 0, 3);
        assert_eq!(src_row, Some(0));
        let ids: Vec<usize> = drag_rows.iter().map(|r| r.outline_index).collect();
        assert_eq!(ids, vec![0, 3, 4, 5]);

        // 2. 将 A (src_drag_row=0) 拖入 B (target_drag_row=1) 内部：空槽开在 B1 之后的 slot 2（B→0, B1→1, Gap→2, C→3）
        let gap_inside_b =
            compute_outline_gap_slot(&drag_rows, &outline, 0, 1, OutlineDropPosition::Inside(3));
        assert_eq!(gap_inside_b, 2);
        let slots_inside_b = build_outline_drag_slots(&drag_rows, 0, gap_inside_b);
        assert_eq!(
            slots_inside_b
                .iter()
                .map(|s| match s {
                    OutlineDragSlot::Row(r) => Some(r.outline_index),
                    OutlineDragSlot::Gap => None,
                })
                .collect::<Vec<_>>(),
            vec![Some(3), Some(4), None, Some(5)]
        );

        // 3. 将 A1 (src_drag_row=1) 拖入祖先 # A (target_drag_row=0) 内部：A2 上滑到 slot 1，空槽开在 slot 2
        let (drag_rows_a1, src_a1) = fold_dragged_subtree_rows(&visible, 1, 2);
        assert_eq!(src_a1, Some(1));
        let gap_a1_in_a = compute_outline_gap_slot(
            &drag_rows_a1,
            &outline,
            1,
            0,
            OutlineDropPosition::Inside(0),
        );
        assert_eq!(gap_a1_in_a, 2);

        // 4. 槽位切换过渡：由初始 [Gap(0), B(1), B1(2), C(3)] 切换到 [B(0), B1(1), Gap(2), C(3)]，
        // B 与 B1 瞬间获得 +25.0px 视觉补偿（原地不跳），随后逐帧缓动归零
        let initial_slots = build_outline_drag_slots(&drag_rows, 0, 0);
        let mut shifts = std::collections::HashMap::new();
        update_outline_row_shifts_for_transition(
            &initial_slots,
            &slots_inside_b,
            25.0,
            &mut shifts,
        );
        assert_eq!(shifts.get(&3).copied(), Some(25.0));
        assert_eq!(shifts.get(&4).copied(), Some(25.0));
        assert!(!shifts.contains_key(&5));

        // 推进缓动直到归零
        let mut steps = 0;
        while advance_outline_shifts(&mut shifts) {
            steps += 1;
            assert!(steps < 60, "缓动应在有限帧内收敛");
        }
        assert!(steps >= 5);
        assert!(shifts.is_empty());
    }
}
