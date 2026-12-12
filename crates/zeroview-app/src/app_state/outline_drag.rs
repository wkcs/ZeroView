//! 侧边栏宽度夹紧/开合动画、大纲拖动状态机、幽灵浮层渲染与全窗口鼠标路由。

use super::ZeroViewApp;
use super::state::{OutlineDrag, OutlineDropTarget, OutlineSettle};
use crate::actions::ToggleSidebar;
use crate::theme_ext::RgbaExt;
use gpui::{
    BoxShadow, Context, MouseMoveEvent, MouseUpEvent, Pixels, Point, Window, deferred, div, hsla,
    point, prelude::*, px,
};
use std::collections::HashMap;
use std::time::Instant;
use zeroview_core::{
    OutlineDropPosition, is_outline_item_draggable, outline_subtree_end,
    preview_outline_section_move,
};
use zeroview_workspace::SidebarTab;

/// 落盘前校验大纲拖动会话是否仍与当前文档、修订号及交互模式一致。
pub(crate) fn should_commit_outline_drag(
    drag_doc_id: u64,
    drag_edit_revision: u64,
    active_doc_id: u64,
    active_edit_revision: u64,
    is_loading_full: bool,
    is_filtering: bool,
) -> bool {
    !is_loading_full
        && !is_filtering
        && drag_doc_id == active_doc_id
        && drag_edit_revision == active_edit_revision
}

impl ZeroViewApp {
    pub fn sidebar_width_clamped(&self, window: &Window) -> f32 {
        let max_w = (f32::from(window.viewport_size().width) * 0.48).clamp(320.0, 640.0);
        self.config.sidebar_width.clamp(160.0, max_w)
    }

    /// 取消当前大纲拖动会话。
    pub(crate) fn cancel_outline_drag(&mut self, cx: &mut Context<Self>) {
        let had =
            self.sidebar.outline_drag.drag.is_some() || self.sidebar.outline_drag.settle.is_some();
        self.sidebar.outline_drag.clear_active();
        if had {
            cx.notify();
        }
    }

    /// 在大纲任意可拖动行按下左键时记录抓取起点（移动超过阈值后才切入拖动挤压态，轻点仍正常跳转）。
    pub(crate) fn begin_outline_drag(
        &mut self,
        src_outline_idx: usize,
        src_vis_row: usize,
        press: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.sidebar.outline_drag.suppress_click = false;
        self.sidebar.outline_drag.settle = None;
        if self.config.sidebar_tab != SidebarTab::Outline
            || !self
                .sidebar
                .outline_filter_input
                .read(cx)
                .text()
                .trim()
                .is_empty()
        {
            return;
        }
        let Some(ed) = self.active_editor() else {
            return;
        };
        if ed.read(cx).has_active_block_drag() {
            return;
        }

        let (list_bounds, scroll_offset) = {
            let state = self.sidebar.outline_scroll.0.borrow();
            (state.base_handle.bounds(), state.base_handle.offset())
        };
        let row_h = f32::from(crate::ui_scale::metric(
            crate::sidebar::OUTLINE_ROW_BASE_HEIGHT,
        ));
        let row_top = f32::from(list_bounds.top())
            + f32::from(scroll_offset.y)
            + (src_vis_row as f32) * row_h;
        let grab_offset_y = (f32::from(press.y) - row_top).clamp(0.0, row_h);

        let drag = {
            let ed_ref = ed.read(cx);
            let doc = &ed_ref.doc;
            if doc.is_loading_full
                || !is_outline_item_draggable(&doc.blocks, &doc.outline, src_outline_idx)
            {
                return;
            }
            let item = &doc.outline[src_outline_idx];
            let subtree_end = outline_subtree_end(&doc.outline, src_outline_idx);
            OutlineDrag {
                doc_id: doc.id,
                edit_revision: doc.edit_revision,
                src_outline_idx,
                src_subtree_end_idx: subtree_end,
                src_level: item.level,
                title: item.title.clone(),
                child_count: subtree_end.saturating_sub(src_outline_idx + 1),
                press,
                grab_offset_y,
                pointer: press,
                activated: false,
                drag_rows: Vec::new(),
                src_drag_row: src_vis_row,
                gap_slot: src_vis_row,
                target: None,
                row_shifts: HashMap::new(),
            }
        };
        self.sidebar.outline_drag.drag = Some(drag);
    }

    /// 指针移动超过拖动阈值时正式激活拖动：收口编辑器临时态、收拢源子树子项并启动让位缓动。
    fn activate_outline_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((src_outline_idx, drag_doc_id)) = self
            .sidebar
            .outline_drag
            .drag
            .as_ref()
            .filter(|d| !d.activated)
            .map(|d| (d.src_outline_idx, d.doc_id))
        else {
            return self
                .sidebar
                .outline_drag
                .drag
                .as_ref()
                .is_some_and(|d| d.activated);
        };
        if self.config.sidebar_tab != SidebarTab::Outline
            || !self
                .sidebar
                .outline_filter_input
                .read(cx)
                .text()
                .trim()
                .is_empty()
        {
            self.sidebar.outline_drag.drag = None;
            return false;
        }
        self.dismiss_active_popover(cx);
        let Some(ed) = self.active_editor() else {
            self.sidebar.outline_drag.drag = None;
            return false;
        };
        ed.update(cx, |e, cx| e.prepare_for_outline_drag(cx));

        let row_h = f32::from(crate::ui_scale::metric(
            crate::sidebar::OUTLINE_ROW_BASE_HEIGHT,
        ));
        let activated_data = {
            let ed_ref = ed.read(cx);
            let doc = &ed_ref.doc;
            if doc.id != drag_doc_id
                || doc.is_loading_full
                || !is_outline_item_draggable(&doc.blocks, &doc.outline, src_outline_idx)
            {
                None
            } else {
                let item = &doc.outline[src_outline_idx];
                let subtree_end = outline_subtree_end(&doc.outline, src_outline_idx);
                let visible_rows = crate::sidebar::build_visible_outline_rows(
                    &doc.outline,
                    &doc.outline_collapsed,
                );
                let (drag_rows, src_drag_row) = crate::sidebar::fold_dragged_subtree_rows(
                    &visible_rows,
                    src_outline_idx,
                    subtree_end,
                );
                src_drag_row.map(|src_row| {
                    // 源章节有展开子项时，为下方顺移上来的行注入初始位移，避免收拢瞬间跳变。
                    let pre_slots: Vec<crate::sidebar::OutlineDragSlot> = visible_rows
                        .iter()
                        .copied()
                        .map(crate::sidebar::OutlineDragSlot::Row)
                        .collect();
                    let init_slots =
                        crate::sidebar::build_outline_drag_slots(&drag_rows, src_row, src_row);
                    let mut shifts = HashMap::new();
                    crate::sidebar::update_outline_row_shifts_for_transition(
                        &pre_slots,
                        &init_slots,
                        row_h,
                        &mut shifts,
                    );
                    (
                        doc.edit_revision,
                        subtree_end,
                        item.level,
                        item.title.clone(),
                        subtree_end.saturating_sub(src_outline_idx + 1),
                        drag_rows,
                        src_row,
                        shifts,
                    )
                })
            }
        };

        let Some((rev, subtree_end, level, title, child_count, drag_rows, src_row, shifts)) =
            activated_data
        else {
            self.sidebar.outline_drag.drag = None;
            return false;
        };

        let has_shifts = !shifts.is_empty();
        if let Some(drag) = self.sidebar.outline_drag.drag.as_mut() {
            drag.edit_revision = rev;
            drag.src_subtree_end_idx = subtree_end;
            drag.src_level = level;
            drag.title = title;
            drag.child_count = child_count;
            drag.drag_rows = drag_rows;
            drag.src_drag_row = src_row;
            drag.gap_slot = src_row;
            drag.row_shifts = shifts;
            drag.activated = true;
        }
        if has_shifts {
            self.schedule_outline_drag_frames(window, cx);
        }
        true
    }

    /// 根据当前悬浮条中线与 `drag_rows` 原始快照槽位重算投放目标，并在空槽位变化时触发挤压缓动。
    fn recompute_outline_drag_target(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some((
            drag_doc_id,
            drag_rev,
            src_outline_idx,
            src_drag_row,
            old_gap_slot,
            grab_offset_y,
            pointer,
            drag_rows,
        )) = self
            .sidebar
            .outline_drag
            .drag
            .as_ref()
            .filter(|d| d.activated)
            .map(|d| {
                (
                    d.doc_id,
                    d.edit_revision,
                    d.src_outline_idx,
                    d.src_drag_row,
                    d.gap_slot,
                    d.grab_offset_y,
                    d.pointer,
                    d.drag_rows.clone(),
                )
            })
        else {
            return;
        };
        let is_filtering = !self
            .sidebar
            .outline_filter_input
            .read(cx)
            .text()
            .trim()
            .is_empty();
        let Some(ed) = self.active_editor() else {
            self.sidebar.outline_drag.drag = None;
            return;
        };
        let ed_ref = ed.read(cx);
        let doc = &ed_ref.doc;
        if self.config.sidebar_tab != SidebarTab::Outline
            || !should_commit_outline_drag(
                drag_doc_id,
                drag_rev,
                doc.id,
                doc.edit_revision,
                doc.is_loading_full,
                is_filtering,
            )
        {
            self.sidebar.outline_drag.drag = None;
            return;
        }

        let (list_bounds, scroll_offset) = {
            let state = self.sidebar.outline_scroll.0.borrow();
            (state.base_handle.bounds(), state.base_handle.offset())
        };
        let row_h = f32::from(crate::ui_scale::metric(
            crate::sidebar::OUTLINE_ROW_BASE_HEIGHT,
        ));
        // 与表格拖动一致：用被拖悬浮条的中线判定命中槽位，抓在行边沿时也能顺畅越界挤压。
        let lifted_center_y = f32::from(pointer.y) - grab_offset_y + row_h * 0.5;
        let hit = crate::sidebar::hit_test_outline_drop_zone(
            f32::from(pointer.x),
            lifted_center_y,
            f32::from(list_bounds.left()),
            f32::from(list_bounds.right()),
            f32::from(list_bounds.top()),
            f32::from(list_bounds.bottom()),
            f32::from(scroll_offset.y),
            0.0,
            row_h,
            drag_rows.len(),
            |row_ix| {
                drag_rows
                    .get(row_ix)
                    .and_then(|r| doc.outline.get(r.outline_index))
                    .map(|item| item.level)
                    .unwrap_or(1)
            },
        );

        let next_target = hit.and_then(|(target_drag_row, zone)| {
            let target_outline_idx = drag_rows.get(target_drag_row)?.outline_index;
            let position = match zone {
                crate::sidebar::OutlineRowHitZone::Before => {
                    OutlineDropPosition::Before(target_outline_idx)
                }
                crate::sidebar::OutlineRowHitZone::Inside => {
                    OutlineDropPosition::Inside(target_outline_idx)
                }
                crate::sidebar::OutlineRowHitZone::After => {
                    OutlineDropPosition::After(target_outline_idx)
                }
            };
            let preview = preview_outline_section_move(
                &doc.buffer,
                &doc.blocks,
                &doc.outline,
                src_outline_idx,
                position,
            )?;
            let gap_slot = crate::sidebar::compute_outline_gap_slot(
                &drag_rows,
                &doc.outline,
                src_drag_row,
                target_drag_row,
                position,
            );
            Some(OutlineDropTarget {
                target_outline_idx,
                gap_slot,
                position,
                new_root_level: preview.new_root_level,
            })
        });

        let next_gap_slot = next_target.map_or(src_drag_row, |t| t.gap_slot);
        let mut need_frame = false;
        if let Some(drag) = self.sidebar.outline_drag.drag.as_mut() {
            if next_gap_slot != old_gap_slot {
                let old_slots = crate::sidebar::build_outline_drag_slots(
                    &drag.drag_rows,
                    drag.src_drag_row,
                    old_gap_slot,
                );
                let new_slots = crate::sidebar::build_outline_drag_slots(
                    &drag.drag_rows,
                    drag.src_drag_row,
                    next_gap_slot,
                );
                crate::sidebar::update_outline_row_shifts_for_transition(
                    &old_slots,
                    &new_slots,
                    row_h,
                    &mut drag.row_shifts,
                );
                drag.gap_slot = next_gap_slot;
                need_frame = !drag.row_shifts.is_empty();
            }
            drag.target = next_target;
        }
        if need_frame && let Some(win) = window {
            self.schedule_outline_drag_frames(win, cx);
        }
    }

    /// 计算当前大纲拖动的边缘自动滚动单帧增量（未激活、不在水平容差内或处于取消区时返回 `0.0`）。
    fn current_outline_drag_autoscroll_delta(&self) -> f32 {
        let Some(drag) = self
            .sidebar
            .outline_drag
            .drag
            .as_ref()
            .filter(|d| d.activated)
        else {
            return 0.0;
        };
        let (list_bounds, scroll_offset, max_offset) = {
            let state = self.sidebar.outline_scroll.0.borrow();
            (
                state.base_handle.bounds(),
                state.base_handle.offset(),
                state.base_handle.max_offset(),
            )
        };
        let px_x = f32::from(drag.pointer.x);
        if px_x < f32::from(list_bounds.left()) - 24.0
            || px_x > f32::from(list_bounds.right()) + 48.0
        {
            return 0.0;
        }
        crate::sidebar::compute_outline_autoscroll_delta(
            f32::from(drag.pointer.y),
            f32::from(list_bounds.top()),
            f32::from(list_bounds.bottom()),
            f32::from(scroll_offset.y),
            f32::from(max_offset.height),
        )
    }

    /// 计算当前激活拖动悬浮条在窗口坐标系中的纵坐标（与渲染位置严格一致，供松手滑入动画使用）。
    fn current_outline_ghost_y(&self, drag: &OutlineDrag, row_h: f32) -> f32 {
        let list_bounds = self.sidebar.outline_scroll.0.borrow().base_handle.bounds();
        let raw_y = f32::from(drag.pointer.y) - drag.grab_offset_y;
        let lo = f32::from(list_bounds.top()) - 2.0;
        let hi = (f32::from(list_bounds.bottom()) - row_h + 2.0).max(lo);
        raw_y.clamp(lo, hi)
    }

    /// 统一帧动画循环：同时推进大纲边缘自动滚动、其余行挤压让位缓动与松手滑入过渡。
    fn schedule_outline_drag_frames(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar.outline_drag.frame_pending {
            return;
        }
        self.sidebar.outline_drag.frame_pending = true;
        cx.on_next_frame(window, |this, window, cx| {
            this.sidebar.outline_drag.frame_pending = false;
            let mut alive = false;

            // 1. 边缘自动滚动
            let delta = this.current_outline_drag_autoscroll_delta();
            if delta.abs() >= 0.01 {
                {
                    let state = this.sidebar.outline_scroll.0.borrow();
                    let cur = state.base_handle.offset();
                    let max_y = f32::from(state.base_handle.max_offset().height).max(0.0);
                    let next_y = (f32::from(cur.y) + delta).clamp(-max_y, 0.0);
                    state.base_handle.set_offset(point(cur.x, px(next_y)));
                }
                this.recompute_outline_drag_target(None, cx);
                if this.current_outline_drag_autoscroll_delta().abs() >= 0.01 {
                    alive = true;
                }
            }

            // 2. 其余让位行的挤压缓动
            if let Some(drag) = this.sidebar.outline_drag.drag.as_mut()
                && drag.activated
                && crate::sidebar::advance_outline_shifts(&mut drag.row_shifts)
            {
                alive = true;
            }

            // 3. 松手后的滑入过渡
            if let Some(settle) = this.sidebar.outline_drag.settle.as_mut() {
                settle.offset *= 0.62;
                if settle.offset.abs() < 0.5 {
                    this.sidebar.outline_drag.settle = None;
                } else {
                    alive = true;
                }
            }

            cx.notify();
            if alive {
                this.schedule_outline_drag_frames(window, cx);
            }
        });
    }

    /// 鼠标松手结束大纲拖动：未达激活阈值按普通点击处理；激活态校验通过则提交原子搬移并启动滑入动画。
    fn finish_outline_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.sidebar.outline_drag.drag.take() else {
            return;
        };
        if !drag.activated {
            return;
        }
        self.sidebar.outline_drag.suppress_click = true;

        let row_h = f32::from(crate::ui_scale::metric(
            crate::sidebar::OUTLINE_ROW_BASE_HEIGHT,
        ));
        let ghost_y = self.current_outline_ghost_y(&drag, row_h);
        let (list_bounds, scroll_offset) = {
            let state = self.sidebar.outline_scroll.0.borrow();
            (state.base_handle.bounds(), state.base_handle.offset())
        };
        let is_filtering = !self
            .sidebar
            .outline_filter_input
            .read(cx)
            .text()
            .trim()
            .is_empty();
        let mut committed = false;

        if let (Some(target), Some(ed)) = (drag.target, self.active_editor()) {
            let can_commit = {
                let doc = &ed.read(cx).doc;
                self.config.sidebar_tab == SidebarTab::Outline
                    && should_commit_outline_drag(
                        drag.doc_id,
                        drag.edit_revision,
                        doc.id,
                        doc.edit_revision,
                        doc.is_loading_full,
                        is_filtering,
                    )
            };
            if can_commit {
                let outcome = ed.update(cx, |e, cx| {
                    e.move_outline_section(drag.src_outline_idx, target.position, cx)
                });
                if let Some(outcome) = outcome {
                    committed = true;
                    let landed_vis_row = {
                        let doc = &ed.read(cx).doc;
                        let rows = crate::sidebar::build_visible_outline_rows(
                            &doc.outline,
                            &doc.outline_collapsed,
                        );
                        crate::sidebar::visible_outline_row_for_index(
                            &rows,
                            outcome.new_outline_idx,
                        )
                    };
                    if let Some(vis_row) = landed_vis_row {
                        let landed_y = f32::from(list_bounds.top())
                            + f32::from(scroll_offset.y)
                            + (vis_row as f32) * row_h;
                        let in_view = landed_y >= f32::from(list_bounds.top()) - 2.0
                            && landed_y + row_h <= f32::from(list_bounds.bottom()) + 2.0;
                        if in_view {
                            let delta = (ghost_y - landed_y).clamp(-160.0, 160.0);
                            if delta.abs() >= 1.0 {
                                self.sidebar.outline_drag.settle = Some(OutlineSettle {
                                    doc_id: drag.doc_id,
                                    outline_idx: outcome.new_outline_idx,
                                    offset: delta,
                                });
                                self.schedule_outline_drag_frames(window, cx);
                            }
                        } else {
                            self.scroll_outline_to_active(cx);
                        }
                    } else {
                        self.scroll_outline_to_active(cx);
                    }
                    self.focus_active_editor(window, cx);
                }
            }
        }

        if !committed {
            // 取消拖动时也从悬浮条位置平滑滑回原槽位，保持与表格拖动一致的物理手感。
            let home_y = f32::from(list_bounds.top())
                + f32::from(scroll_offset.y)
                + (drag.src_drag_row as f32) * row_h;
            let delta = (ghost_y - home_y).clamp(-160.0, 160.0);
            if delta.abs() >= 1.0 {
                self.sidebar.outline_drag.settle = Some(OutlineSettle {
                    doc_id: drag.doc_id,
                    outline_idx: drag.src_outline_idx,
                    offset: delta,
                });
                self.schedule_outline_drag_frames(window, cx);
            }
        }
        cx.notify();
    }

    /// 渲染贴合大纲列宽、类表格悬浮样式的大纲拖动实体条（顶层绝对定位，不拦截鼠标事件）。
    pub(super) fn render_outline_drag_ghost(
        &self,
        drag: &OutlineDrag,
        window: &Window,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let vp = window.viewport_size();
        let row_h = f32::from(crate::ui_scale::metric(
            crate::sidebar::OUTLINE_ROW_BASE_HEIGHT,
        ));
        let list_bounds = self.sidebar.outline_scroll.0.borrow().base_handle.bounds();
        let list_left = f32::from(list_bounds.left());
        let list_right = f32::from(list_bounds.right());
        let list_top = f32::from(list_bounds.top());
        let list_bottom = f32::from(list_bounds.bottom());
        let px_x = f32::from(drag.pointer.x);
        let lifted_center_y = f32::from(drag.pointer.y) - drag.grab_offset_y + row_h * 0.5;
        let in_cancel_zone = px_x < list_left - 24.0
            || px_x > list_right + 48.0
            || lifted_center_y < list_top - 40.0
            || lifted_center_y > list_bottom + 40.0;

        let bar_w = (f32::from(list_bounds.size.width) - 12.0).clamp(150.0, 420.0);
        let (gx, gy) = if in_cancel_zone {
            let max_x = (f32::from(vp.width) - bar_w - 8.0).max(8.0);
            let max_y = (f32::from(vp.height) - row_h - 8.0).max(8.0);
            (
                (px_x - bar_w * 0.35).clamp(8.0, max_x),
                (f32::from(drag.pointer.y) - drag.grab_offset_y).clamp(8.0, max_y),
            )
        } else {
            (list_left + 6.0, self.current_outline_ghost_y(drag, row_h))
        };

        let display_level = drag
            .target
            .map(|t| t.new_root_level)
            .unwrap_or(drag.src_level);
        let indent = px((display_level.saturating_sub(1) as f32) * 12.0 + 2.0);
        let drag_shadow = vec![BoxShadow {
            color: hsla(0.0, 0.0, 0.0, 0.18),
            offset: point(px(0.0), px(5.0)),
            blur_radius: px(16.0),
            spread_radius: px(0.0),
        }];

        let (badge_text, badge_bg, badge_fg, badge_border) = if in_cancel_zone {
            (
                "松手取消".to_string(),
                c.border_subtle.gpui(),
                c.text_muted.gpui(),
                c.border.gpui(),
            )
        } else {
            match drag.target {
                Some(t) if matches!(t.position, OutlineDropPosition::Inside(_)) => (
                    format!("子级 → H{}", t.new_root_level),
                    c.accent.gpui(),
                    c.editor_bg.gpui(),
                    c.accent.gpui(),
                ),
                Some(t) if t.new_root_level != drag.src_level => (
                    format!("H{} → H{}", drag.src_level, t.new_root_level),
                    c.accent.gpui(),
                    c.editor_bg.gpui(),
                    c.accent.gpui(),
                ),
                Some(t) => (
                    format!("H{}", t.new_root_level),
                    c.accent_soft.gpui(),
                    c.accent.gpui(),
                    c.accent.gpui(),
                ),
                None => (
                    format!("原位 · H{}", drag.src_level),
                    c.border_subtle.gpui(),
                    c.text_muted.gpui(),
                    c.border.gpui(),
                ),
            }
        };

        deferred(
            div()
                .absolute()
                .left(px(gx))
                .top(px(gy))
                .w(px(bar_w))
                .h(px(row_h))
                .pr_1p5()
                .rounded(px(5.0))
                .bg(c.popup_bg.gpui())
                .border_1()
                .border_color(if in_cancel_zone {
                    c.border.gpui()
                } else {
                    c.accent.gpui()
                })
                .when(in_cancel_zone, |d| d.opacity(0.76))
                .shadow(drag_shadow)
                .flex()
                .flex_row()
                .items_center()
                .text_xs()
                .text_color(c.text_primary.gpui())
                .child(
                    div()
                        .w(px(14.0))
                        .h_full()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .w(px(3.0))
                                .h(px(14.0))
                                .rounded_full()
                                .bg(if in_cancel_zone {
                                    c.text_muted.gpui()
                                } else {
                                    c.accent.gpui()
                                }),
                        ),
                )
                .child(div().w(indent).flex_shrink_0())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(drag.title.clone()),
                )
                .when(drag.child_count > 0, |d| {
                    d.child(
                        div()
                            .flex_shrink_0()
                            .ml_1()
                            .px_1()
                            .rounded(px(3.0))
                            .bg(c.border_subtle.gpui())
                            .text_color(c.text_muted.gpui())
                            .child(format!("+{} 节", drag.child_count)),
                    )
                })
                .child(
                    div()
                        .flex_shrink_0()
                        .ml_1()
                        .px_1()
                        .rounded(px(3.0))
                        .bg(badge_bg)
                        .border_1()
                        .border_color(badge_border)
                        .text_color(badge_fg)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(badge_text),
                ),
        )
        .with_priority(2)
    }

    pub(super) fn on_app_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar.is_resizing {
            let max_w = (f32::from(window.viewport_size().width) * 0.48).clamp(320.0, 640.0);
            let delta = f32::from(event.position.x - self.sidebar.resize_start_x);
            self.config.sidebar_width = (self.sidebar.resize_start_w + delta).clamp(160.0, max_w);
            cx.notify();
            return;
        }
        if self.sidebar.outline_drag.drag.is_some() {
            let need_activate = self.sidebar.outline_drag.drag.as_ref().is_some_and(|d| {
                if d.activated {
                    false
                } else {
                    let dx = f32::from(event.position.x - d.press.x);
                    let dy = f32::from(event.position.y - d.press.y);
                    (dx * dx + dy * dy).sqrt() >= crate::sidebar::OUTLINE_DRAG_ACTIVATE_DISTANCE
                }
            });
            if let Some(drag) = self.sidebar.outline_drag.drag.as_mut() {
                drag.pointer = event.position;
            }
            if need_activate && !self.activate_outline_drag(window, cx) {
                cx.notify();
                return;
            }
            if self
                .sidebar
                .outline_drag
                .drag
                .as_ref()
                .is_some_and(|d| d.activated)
            {
                self.recompute_outline_drag_target(Some(window), cx);
                if self.current_outline_drag_autoscroll_delta().abs() >= 0.01 {
                    self.schedule_outline_drag_frames(window, cx);
                }
                cx.notify();
            }
            return;
        }
        if let Some(ed) = self.active_editor() {
            let block_drag_handled = ed.update(cx, |e, cx| {
                e.handle_block_drag_move(event.position, window, cx)
            });
            if block_drag_handled {
                return;
            }
            let selection_handled = ed.update(cx, |e, cx| {
                e.handle_selection_drag_move(event.position, window, cx)
            });
            if selection_handled {
                return;
            }
            ed.update(cx, |e, cx| {
                e.clear_block_hover_if_outside(event.position, cx);
                let _ = e.handle_scrollbar_drag_move(event.position.y, cx);
                let _ = e.handle_table_hscroll_drag_move(event.position.x, cx);
            });
        }
    }

    pub(super) fn on_app_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar.is_resizing {
            self.sidebar.is_resizing = false;
            self.schedule_config_save(cx);
            cx.notify();
        }
        if self.sidebar.outline_drag.drag.is_some() {
            if let Some(drag) = self.sidebar.outline_drag.drag.as_mut()
                && drag.activated
                && drag.target.is_some()
            {
                drag.pointer = event.position;
                self.recompute_outline_drag_target(None, cx);
            }
            self.finish_outline_drag(window, cx);
        }
        if let Some(ed) = self.active_editor() {
            ed.update(cx, |e, cx| {
                e.finish_block_drag(event.position, window, cx);
                e.finish_selection_drag(cx);
                e.end_scrollbar_drag(cx);
                e.end_table_hscroll_drag(cx);
            });
        }
    }

    fn current_sidebar_progress(&self) -> f32 {
        let Some(started) = self.sidebar.anim_started_at else {
            return self.sidebar.anim_target;
        };
        let duration_secs = 0.22_f32;
        let t = (started.elapsed().as_secs_f32() / duration_secs).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        self.sidebar.anim_start + (self.sidebar.anim_target - self.sidebar.anim_start) * eased
    }

    pub(super) fn set_sidebar_open(&mut self, open: bool) {
        if !open {
            self.sidebar.outline_drag.clear_active();
        }
        let cur = self.current_sidebar_progress();
        self.sidebar.open = open;
        self.config.show_sidebar = open;
        self.sidebar.anim_start = cur;
        self.sidebar.anim_progress = cur;
        self.sidebar.anim_target = if open { 1.0 } else { 0.0 };
        if (self.sidebar.anim_target - cur).abs() > 0.001 {
            self.sidebar.anim_started_at = Some(Instant::now());
        } else {
            self.sidebar.anim_progress = self.sidebar.anim_target;
            self.sidebar.anim_started_at = None;
        }
    }

    pub(super) fn step_sidebar_animation(&mut self, window: &Window) -> f32 {
        if let Some(started) = self.sidebar.anim_started_at {
            let duration_secs = 0.22_f32;
            let raw_t = (started.elapsed().as_secs_f32() / duration_secs).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - raw_t).powi(3);
            let val = self.sidebar.anim_start
                + (self.sidebar.anim_target - self.sidebar.anim_start) * eased;
            self.sidebar.anim_progress = val;
            if raw_t < 1.0 {
                window.request_animation_frame();
            } else {
                self.sidebar.anim_progress = self.sidebar.anim_target;
                self.sidebar.anim_started_at = None;
            }
            self.sidebar.anim_progress
        } else {
            self.sidebar.anim_target
        }
    }

    pub fn toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        let next_open = !self.sidebar.open;
        self.set_sidebar_open(next_open);
        self.schedule_config_save(cx);
        self.sync_watcher_targets(cx);
        if next_open {
            match self.config.sidebar_tab {
                SidebarTab::Files => self.request_workspace_refresh_async(cx),
                SidebarTab::Outline => self.scroll_outline_to_active(cx),
                SidebarTab::Search => {}
            }
        }
        cx.notify();
    }
}
