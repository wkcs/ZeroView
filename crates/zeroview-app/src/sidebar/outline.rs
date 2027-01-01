//! 侧边栏「大纲」页签：标题树构建、筛选高亮与整行拖动重排几何纯函数及渲染。

use crate::app_state::ZeroViewApp;
use crate::design_tokens::{chrome, icon, radius, surface_hover};
use crate::icons::{UiIcon, ui_icon};
use crate::panels::build_highlighted_styled_text;
use crate::theme_ext::RgbaExt;
use crate::ui_scale;
use gpui::{
    AnyElement, Context, CursorStyle, Div, FontWeight, Hsla, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, SharedString, div, prelude::*, px, uniform_list,
};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use zeroview_core::{
    OutlineDropPosition, OutlineItem, filter_outline_indices, is_outline_item_draggable,
};

/// 侧边栏大纲树在未过滤状态下的可视行索引条目。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VisibleOutlineRow {
    pub outline_index: usize,
    pub is_collapsed: bool,
    pub show_toggle: bool,
}

/// 侧边栏大纲单行基础高度（经 `ui_scale::metric` 缩放后与 `uniform_list` 行高严格一致，对齐全站 28px 导航行高）。
pub(crate) const OUTLINE_ROW_BASE_HEIGHT: f32 = chrome::SIDEBAR_ROW_H;
/// 侧边栏大纲外层上下留白（放置在 `uniform_list` 外层容器上，避免 GPUI 0.2.2 双重叠加内边距）。
pub(super) const OUTLINE_LIST_PAD_Y: f32 = 8.0;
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
        let hover_bg = surface_hover(&self.theme);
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
                .rounded(px(radius::KEYCAP));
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
                    .px_2()
                    .py(px(1.0))
                    .child(
                        div()
                            .id((id_prefix, ix))
                            .group(row_group)
                            .relative()
                            .w_full()
                            .h_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .pr_2()
                            .rounded(px(radius::CONTROL))
                            .when(!any_drag_active, |d| d.cursor_pointer())
                            .text_xs()
                            .when(drop_inside_level.is_some(), |d| {
                                d.bg(accent_soft).border_1().border_color(accent)
                            })
                            .when(drop_inside_level.is_none() && active, |d| {
                                d.bg(accent_soft.opacity(0.55))
                            })
                            .when(
                                drop_inside_level.is_none() && !active && settle_glow > 0.01,
                                |d| d.bg(accent_soft.opacity(0.55 * settle_glow)),
                            )
                            .font_weight(if is_direct && (active || level == 1) {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .when(active && drop_inside_level.is_none(), |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top(px(4.0))
                                        .bottom(px(4.0))
                                        .w(px(2.0))
                                        .rounded_full()
                                        .bg(accent),
                                )
                            })
                            .text_color(if active || drop_inside_level.is_some() {
                                accent
                            } else if is_direct {
                                text_secondary
                            } else {
                                text_muted
                            })
                            .when(!any_drag_active && !active, |d| {
                                d.hover(move |s| s.bg(hover_bg).text_color(text_primary))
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

    pub(super) fn render_sidebar_outline_tab(&self, cx: &Context<Self>) -> AnyElement {
        let c = &self.theme.colors;
        let filter_raw = self
            .sidebar
            .outline_filter_input
            .read(cx)
            .text()
            .to_string();
        let filter_trimmed = filter_raw.trim().to_string();
        let is_filtering = !filter_trimmed.is_empty();

        let hover_bg = surface_hover(&self.theme);
        let toolbar = div()
            .w_full()
            .px_1()
            .pb(px(6.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(ui_scale::metric(24.0))
                    .px_2()
                    .rounded(px(radius::CONTROL))
                    .bg(c.editor_bg.gpui())
                    .border_1()
                    .border_color(c.border.gpui())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(ui_icon(UiIcon::Search, icon::SM, c.text_muted.gpui()))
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
                                .w(ui_scale::metric(16.0))
                                .h(ui_scale::metric(16.0))
                                .flex_shrink_0()
                                .rounded(px(radius::KEYCAP))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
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
                                .child(ui_icon(UiIcon::Close, icon::SM, c.text_muted.gpui())),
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
                                                    icon::SM,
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
}
