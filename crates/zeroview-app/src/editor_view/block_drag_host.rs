//! 正文内容块左槽拖拽宿主、悬停预览、门禁纯函数、自动滚动与幽灵浮层渲染。

use super::{DocumentChangeMeta, EditorEvent, MarkdownEditor, clamp_offset_out_of_hidden_prefix};
use crate::block_drag::{
    BLOCK_DRAG_ACTIVATE_DISTANCE, BlockDrag, BlockGapAnim, BlockSettle, VisibleDropItemGeometry,
    block_handle_layout, build_block_grip_dots, compute_block_drag_autoscroll_delta,
    extract_block_drag_summary, hit_test_editor_block_drop, render_block_drag_ghost,
    should_commit_block_drag,
};
use crate::theme_ext::RgbaExt;
use gpui::{
    Context, CursorStyle, MouseButton, MouseDownEvent, Pixels, Point, SharedString, Window, div,
    point, prelude::*, px,
};
use std::ops::Range;
use zeroview_core::{
    BlockKind, MarkdownBlock, ViewMode, build_editor_drop_items, editor_drag_unit_at_block,
    preview_editor_block_move, resolve_editor_drag_source,
};

/// 计算当前块拖动会话应保持高亮/可见的唯一左槽手柄下标（优先保留实际按下的手柄下标）。
pub(in crate::editor_view) fn resolve_active_block_drag_handle_ix(
    source_start: Option<usize>,
    grabbed_ix: Option<usize>,
) -> Option<usize> {
    source_start.map(|start| grabbed_ix.unwrap_or(start))
}

/// 块左侧 `⋮⋮` 手柄挂载门禁参数包。
#[derive(Clone, Copy)]
pub(in crate::editor_view) struct BlockHandleGate {
    pub(in crate::editor_view) view_mode: ViewMode,
    pub(in crate::editor_view) is_loading_full: bool,
    pub(in crate::editor_view) has_table_drag: bool,
    pub(in crate::editor_view) has_scrollbar_drag: bool,
    pub(in crate::editor_view) is_selecting: bool,
    pub(in crate::editor_view) has_active_table_source: bool,
    pub(in crate::editor_view) mermaid_pan_active: bool,
    pub(in crate::editor_view) active_source_block: Option<usize>,
    pub(in crate::editor_view) active_drag_head: Option<usize>,
}

/// 判断指定块下标是否允许挂载左槽 `⋮⋮` 手柄（仅在实时预览、非加载、无冲突交互且为语义块首块时允许）。
pub(in crate::editor_view) fn block_drag_handle_allowed(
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
pub(in crate::editor_view) fn resolve_block_tap_selection_range(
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
pub(in crate::editor_view) fn visible_gap_slots_at(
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
pub(in crate::editor_view) fn collect_visible_drop_items_bounds(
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
pub(in crate::editor_view) struct BlockRowDecoration<'a> {
    pub(in crate::editor_view) row_group: Option<SharedString>,
    pub(in crate::editor_view) left_handle: Option<gpui::AnyElement>,
    pub(in crate::editor_view) hover_preview: bool,
    pub(in crate::editor_view) drag_source: bool,
    pub(in crate::editor_view) settle_glow: f32,
    pub(in crate::editor_view) colors: &'a zeroview_theme::ThemeColors,
}

/// 将单个块居中包裹在全宽 flex 行容器内，先解析正文栏宽再测量软换行高度，避免 flex-column 高度偏小。
///
/// 水平留白 `.px(px(48.0))` 设在最外层全宽行容器（而非 `editor-scroll`）上，确保行级 `GroupHitboxes`
/// 覆盖整行 `[0, vp_w]`（包含左侧 `48px` 槽区、`Hx` 徽标与 `8px` 过渡间隙），在任意窗宽下悬停不闪烁；
/// 栏宽用显式像素而不靠 `max-width`：GPUI/Taffy 在“宽度受限 + 内容很高”时测量阶段与排布阶段会给出
/// 不一致的高度，展开后表现为块下方多出一大片空白。
pub(in crate::editor_view) fn wrap_scroll_block(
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

impl MarkdownEditor {
    // --- 正文内容块左槽拖动重排生命周期 ---

    /// 是否有任何正文块拖动/落位高亮/悬停状态处于非空态（供互斥收口判断是否需要重绘）。
    pub(in crate::editor_view) fn has_any_block_drag_state(&self) -> bool {
        self.block_drag.has_any_state()
    }

    /// 清理正文块左侧手柄悬停与预览范围状态。
    pub(in crate::editor_view) fn clear_block_hover_state(&mut self) {
        self.block_drag.clear_hover();
    }

    /// 清理活跃拖动态与悬停状态，保留已提交后的 `block_settle` 缓出动画。
    pub(in crate::editor_view) fn clear_active_block_drag_fields(&mut self) {
        self.block_drag.clear_active();
    }

    /// 彻底清理正文块拖动、落位缓出高亮及悬停状态，返回是否实际清除了任意状态（供切标签页、重载、切模式、大纲拖动、Undo/Redo 调用）。
    pub fn clear_block_drag_state(&mut self) -> bool {
        let had_state = self.block_drag.has_any_state();
        self.block_drag.clear_all();
        had_state
    }

    /// 仅当当前正文块拖动与最新文档状态（`doc_id` / `edit_revision` / 加载态 / 视图模式）不一致时清理活跃拖动字段，
    /// 保留激活阶段提交 IME 后的有效拖动及已提交后的 `block_settle` 缓出高亮。
    pub fn clear_stale_block_drag(&mut self) -> bool {
        let is_stale = self.block_drag.drag.as_ref().is_some_and(|d| {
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
        self.block_drag.drag.as_ref().is_some_and(|d| {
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
    pub(in crate::editor_view) fn active_block_drag_handle_ix(&self) -> Option<usize> {
        resolve_active_block_drag_handle_ix(
            self.block_drag
                .drag
                .as_ref()
                .map(|d| d.source.block_range.start),
            self.block_drag.grabbed_ix,
        )
    }

    /// 滚轮滚动时清理失效的手柄悬停预览，并在激活拖动期按新视口刷新落点与空槽状态。
    pub(in crate::editor_view) fn handle_block_drag_on_scroll_wheel(
        &mut self,
        pointer: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.block_drag.is_dragging() {
            self.links.last_mouse_pos = Some(pointer);
            if let Some(drag) = self.block_drag.drag.as_mut() {
                drag.pointer = pointer;
            }
            self.recompute_block_drag_target(Some(window), cx);
            self.block_drag.did_autoscroll = true;
            self.schedule_block_drag_frames(window, cx);
            cx.notify();
            return;
        }
        if self.block_drag.drag.is_none()
            && (self.block_drag.hovered_unit_head.is_some()
                || self.block_drag.hovered_grip_head.is_some()
                || self.block_drag.hovered_grip_range.is_some())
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
        if self.block_drag.drag.is_some() {
            return;
        }
        if self.block_drag.hovered_unit_head.is_none()
            && self.block_drag.hovered_grip_head.is_none()
            && self.block_drag.hovered_grip_range.is_none()
        {
            return;
        }
        if !self.viewport.scroll_handle.bounds().contains(&pointer) {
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
        let drag = self.block_drag.drag.as_ref()?;
        Some(render_block_drag_ghost(
            drag,
            self.block_drag.in_cancel_zone,
            window.viewport_size(),
            &self.theme.colors,
        ))
    }

    /// 根据当前视口内各块实际屏幕纵坐标反查指针所在的语义块首块下标。
    pub(in crate::editor_view) fn drag_unit_head_at_point(
        &self,
        pos: Point<Pixels>,
    ) -> Option<usize> {
        let vp = self.viewport.scroll_handle.bounds();
        if f32::from(vp.size.height) <= 1.0 || !vp.contains(&pos) {
            return None;
        }
        let offset_y = f32::from(self.viewport.scroll_handle.offset().y);
        let py = f32::from(pos.y);
        let window_range = self.viewport.last_block_to_child.borrow().block_range();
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
        if self.block_drag.drag.is_some()
            || self.doc.view_mode != ViewMode::LivePreview
            || self.doc.is_loading_full
            || self.table.drag.is_some()
            || self.viewport.scrollbar_drag.is_some()
            || self.is_selecting()
            || self.table.active_source.is_some()
            || self.mermaid.pan.is_some()
        {
            return;
        }
        if hovered {
            self.block_drag.hovered_grip_head = Some(block_ix);
            let next_range = resolve_editor_drag_source(
                &self.doc.buffer,
                &self.doc.blocks,
                block_ix,
                &self.doc.selection,
            )
            .map(|s| s.block_range);
            if self.block_drag.hovered_grip_range != next_range {
                self.block_drag.hovered_grip_range = next_range;
                cx.notify();
            }
        } else if self.block_drag.hovered_grip_head == Some(block_ix) {
            self.block_drag.hovered_grip_head = None;
            if self.block_drag.hovered_grip_range.take().is_some() {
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
            || self.table.drag.is_some()
            || self.viewport.scrollbar_drag.is_some()
            || self.is_selecting()
            || self.table.active_source.is_some()
            || self.mermaid.pan.is_some()
        {
            return;
        }
        let Some((source, drop_items, summary)) = self.build_block_drag_payload(block_ix) else {
            return;
        };

        self.block_drag.settle = None;
        self.block_drag.did_autoscroll = false;
        self.block_drag.in_cancel_zone = false;
        self.block_drag.grabbed_ix = Some(block_ix);
        self.block_drag.hovered_unit_head = Some(block_ix);
        self.block_drag.drag = Some(BlockDrag {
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
            self.block_drag.drag.as_ref().map(|d| {
                (
                    d.doc_id,
                    d.edit_revision,
                    self.block_drag
                        .grabbed_ix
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
        self.table.clear_editing();
        self.table.clear_drag();
        self.active_source_block = None;
        self.mermaid.clear_interaction();
        self.selection_drag.finish();
        self.links.clear_press();
        self.links.click_consumed = false;
        self.viewport.scrollbar_drag = None;
        self.clear_block_hover_state();

        if was_composing {
            self.marked_range = self.doc.composition_range();
            cx.emit(EditorEvent::DocumentChanged(
                DocumentChangeMeta::from_document(&self.doc),
            ));
        }

        let Some((source, drop_items, summary)) = self.build_block_drag_payload(lead_block_ix)
        else {
            self.clear_active_block_drag_fields();
            return false;
        };

        window.focus(&self.focus_handle);
        if let Some(drag) = self.block_drag.drag.as_mut() {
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
        let Some((drag_doc_id, drag_rev, pointer, src_line_range)) = self
            .block_drag
            .drag
            .as_ref()
            .filter(|d| d.activated)
            .map(|d| {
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

        let vp = self.viewport.scroll_handle.bounds();
        let offset_y = f32::from(self.viewport.scroll_handle.offset().y);
        let win_range = self.viewport.last_block_to_child.borrow().block_range();
        let visible_items = {
            let drag = self.block_drag.drag.as_ref().expect("drag checked above");
            collect_visible_drop_items_bounds(&drag.drop_items, win_range, offset_y, |b| {
                self.bounds_for_block(b)
                    .map(|rect| (f32::from(rect.top()), f32::from(rect.bottom())))
            })
        };
        let rendered_gap = self.block_drag.rendered_gap_anim.borrow().clone();
        let hit = {
            let drag = self.block_drag.drag.as_ref().expect("drag checked above");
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

        self.block_drag.in_cancel_zone = hit.in_cancel_zone;
        let next_anchor = hit.target.map(|t| t.gap_before_block);
        let need_anim = if let Some(drag) = self.block_drag.drag.as_mut() {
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
        let Some(drag) = self.block_drag.drag.as_ref().filter(|d| d.activated) else {
            return 0.0;
        };
        let vp = self.viewport.scroll_handle.bounds();
        let max_scroll_y = f32::from(self.viewport.scroll_handle.max_offset().height).max(0.0);
        let scroll_offset_y = f32::from(self.viewport.scroll_handle.offset().y);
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
        if self.block_drag.frame_pending {
            return;
        }
        self.block_drag.frame_pending = true;
        cx.on_next_frame(window, |this, window, cx| {
            this.block_drag.frame_pending = false;
            if this.block_drag.drag.is_none() && this.block_drag.settle.is_none() {
                return;
            }
            let mut alive = false;

            // 1. 边缘自动滚动 + 落点重算（包含滚动停驻后的首帧补测）
            let delta = this.current_block_drag_autoscroll_delta();
            if delta.abs() >= 0.01 {
                this.set_pending_typewriter_center(false);
                let cur = this.viewport.scroll_handle.offset();
                let max_y = f32::from(this.viewport.scroll_handle.max_offset().height).max(0.0);
                let next_y = (f32::from(cur.y) + delta).clamp(-max_y, 0.0);
                this.viewport
                    .scroll_handle
                    .set_offset(point(cur.x, px(next_y)));
                this.recompute_block_drag_target(None, cx);
                this.block_drag.did_autoscroll = true;
                alive = true;
            } else if this.block_drag.did_autoscroll {
                this.block_drag.did_autoscroll = false;
                this.recompute_block_drag_target(None, cx);
            }

            // 2. 双空槽总高守恒步进
            if let Some(drag) = this.block_drag.drag.as_mut()
                && drag.activated
                && drag.gap_anim.step()
            {
                alive = true;
            }

            // 3. 松手落位块缓出高亮衰减
            if let Some(mut settle) = this.block_drag.settle {
                if settle.step() {
                    this.block_drag.settle = Some(settle);
                    alive = true;
                } else {
                    this.block_drag.settle = None;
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
        let Some(drag) = self.block_drag.drag.as_mut() else {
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
        if self.block_drag.is_dragging() {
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
        if self.block_drag.drag.is_none() {
            return;
        }
        if let Some(drag) = self.block_drag.drag.as_mut().filter(|d| d.activated) {
            drag.pointer = pointer;
            self.recompute_block_drag_target(None, cx);
        }
        let grabbed_ix = self.block_drag.grabbed_ix;
        let Some(drag) = self.block_drag.drag.take() else {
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
                self.table.active_cell = None;
                self.active_source_block = None;
                self.table.active_source = None;
                self.mermaid.active = None;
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
            self.block_drag.settle = Some(BlockSettle {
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
        if self.block_drag.drag.is_none() {
            return false;
        }
        self.clear_active_block_drag_fields();
        cx.notify();
        true
    }

    /// 构造内容块左侧 `48px` 槽区 `⋮⋮` 拖动手柄元素。
    pub(in crate::editor_view) fn render_block_drag_handle(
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
        let is_hovered_grip = self.block_drag.hovered_grip_head == Some(block_ix);
        let always_visible = is_dragging_this
            || is_hovered_grip
            || self.block_drag.hovered_unit_head == Some(block_ix);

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
                    // Shift+点击放行给编辑区做选区扩展，不劫持为块拖动。
                    if ev.modifiers.shift {
                        return;
                    }
                    cx.stop_propagation();
                    this.begin_block_drag(block_ix, ev.position, window, cx);
                }),
            )
            .child(build_block_grip_dots(dot_color))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let win_last = 6usize; // 未到达文档末尾（< doc.blocks.len()）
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
}
