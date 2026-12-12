//! 宽表自定义横向滚动条几何计算、超长表格吸底定位、滚动句柄注册表与统一视觉渲染原语。
//!
//! 位于应用基础原语层（`Infra`），同时服务于 GFM 表格（`editor_view/table.rs`）与 HTML 表格（`html_render/media_table.rs`），
//! 严格保持单向依赖边界。

use crate::theme_ext::RgbaExt;
use gpui::{
    AnyElement, App, BoxShadow, ElementId, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ScrollHandle, SharedString, Window, div, hsla, point, prelude::*, px,
};
use std::collections::HashMap;
use zeroview_theme::Theme;

/// 表格横向滚动条轨道高度（px），与编辑器右侧 14px 垂直滚动条保持一致视觉节奏。
pub(crate) const TABLE_HSCROLL_BAR_HEIGHT: f32 = 14.0;
/// 超长表格在编辑器视口内至少露出该高度（px）时才展示吸底悬浮横条，避免刚露出一条边就被横条遮挡。
pub(crate) const TABLE_STICKY_MIN_VISIBLE_HEIGHT: f32 = 48.0;
/// 右侧编辑器垂直滚动条占位宽（px），吸底横条右缘需为其留白避免重叠。
const EDITOR_VERTICAL_SCROLLBAR_WIDTH: f32 = 14.0;
/// 吸底横条允许渲染的最小宽度（px），极窄视口下避免渲染挤压变形的滑块。
const MIN_STICKY_BAR_WIDTH: f32 = 40.0;
/// 滚动句柄表防无限增长阈值（超大文档长期编辑/切块后回收非本帧句柄）。
const MAX_CACHED_TABLE_HANDLES: usize = 256;

/// 唯一标识文档中的一张可横向滚动表格（GFM 表格或 HTML 块内第 `N` 张宽表）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TableScrollKey {
    Gfm(usize),
    Html(usize, usize),
}

impl TableScrollKey {
    /// 生成不冲突的 GPUI 元素 ID 整数键。
    pub(crate) fn element_id_key(self) -> usize {
        match self {
            Self::Gfm(block_ix) => block_ix << 1,
            Self::Html(block_ix, table_seq) => (((block_ix << 12) ^ table_seq) << 1) | 1,
        }
    }
}

/// 宽表横向滚动条滑块尺寸与水平偏移几何参数（与垂直 `ScrollbarGeometry` 对称）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct HorizontalScrollbarGeometry {
    pub view_w: f32,
    pub max_scroll: f32,
    pub offset_x: f32,
    pub track_pad_x: f32,
    pub track_w: f32,
    pub thumb_left: f32,
    pub thumb_w: f32,
    pub thumb_travel: f32,
}

impl HorizontalScrollbarGeometry {
    /// 按视口宽度、最大横向可滚距离和当前 `offset.x` 计算滑块几何；无需横向滚动时返回 `None`。
    pub(crate) fn compute(view_w: f32, max_scroll: f32, offset_x: f32) -> Option<Self> {
        if !view_w.is_finite()
            || !max_scroll.is_finite()
            || !offset_x.is_finite()
            || view_w <= 1.0
            || max_scroll <= 1.0
        {
            return None;
        }
        let track_pad_x = 6.0_f32;
        let track_w = (view_w - track_pad_x * 2.0).max(1.0);
        let total_w = view_w + max_scroll;
        let thumb_w = ((view_w / total_w) * track_w).clamp(32.0_f32.min(track_w), track_w);
        let thumb_travel = (track_w - thumb_w).max(0.0);
        let scrolled = (-offset_x).clamp(0.0, max_scroll);
        let ratio = (scrolled / max_scroll).clamp(0.0, 1.0);
        let thumb_left = ratio * thumb_travel;
        Some(Self {
            view_w,
            max_scroll,
            offset_x,
            track_pad_x,
            track_w,
            thumb_left,
            thumb_w,
            thumb_travel,
        })
    }

    /// 直接从 GPUI `ScrollHandle` 读取实测宽度、横向可滚范围和偏移并构造几何。
    pub(crate) fn from_scroll_handle(handle: &ScrollHandle) -> Option<Self> {
        Self::compute(
            f32::from(handle.bounds().size.width),
            f32::from(handle.max_offset().width),
            f32::from(handle.offset().x),
        )
    }

    /// 窄视口下若吸底横条显示宽度与原表宽度不同，按指定轨道宽重新换算滑块比例。
    pub(crate) fn for_track_width(&self, track_view_w: f32) -> Option<Self> {
        if (track_view_w - self.view_w).abs() <= 0.5 {
            return Some(*self);
        }
        if !track_view_w.is_finite() || track_view_w <= 1.0 || self.max_scroll <= 1.0 {
            return None;
        }
        let track_pad_x = 6.0_f32;
        let track_w = (track_view_w - track_pad_x * 2.0).max(1.0);
        let total_w = self.view_w + self.max_scroll;
        let thumb_w = ((self.view_w / total_w) * track_w).clamp(32.0_f32.min(track_w), track_w);
        let thumb_travel = (track_w - thumb_w).max(0.0);
        let scrolled = (-self.offset_x).clamp(0.0, self.max_scroll);
        let ratio = (scrolled / self.max_scroll).clamp(0.0, 1.0);
        let thumb_left = ratio * thumb_travel;
        Some(Self {
            view_w: track_view_w,
            max_scroll: self.max_scroll,
            offset_x: self.offset_x,
            track_pad_x,
            track_w,
            thumb_left,
            thumb_w,
            thumb_travel,
        })
    }

    pub(crate) fn contains_thumb_x(&self, local_x: f32) -> bool {
        local_x >= self.thumb_left && local_x <= self.thumb_left + self.thumb_w
    }

    /// 将相对轨道内容左缘的局部 X 与抓手偏移映射为目标 `scroll_offset.x`（`[-max_scroll, 0]`）。
    pub(crate) fn scroll_offset_for_pointer_x(&self, local_x: f32, grab_offset: f32) -> f32 {
        if self.thumb_travel <= 0.0 || self.max_scroll <= 0.0 {
            return 0.0;
        }
        let new_thumb_left = (local_x - grab_offset).clamp(0.0, self.thumb_travel);
        let ratio = (new_thumb_left / self.thumb_travel).clamp(0.0, 1.0);
        -(ratio * self.max_scroll)
    }
}

/// 超长宽表吸底悬浮横向滚动条的定位结果（相对编辑器根节点左上角）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct StickyTableBarPlacement {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    /// 窗口坐标系下滚动条左边缘，用于鼠标点击/拖拽换算轨道局部 X。
    pub screen_left: f32,
}

impl StickyTableBarPlacement {
    /// 计算宽表是否需要在视口底部显示吸底悬浮横条：
    /// - 若表格自身底部内联横条已完整进入视口（`table_top + table_h + bar_h <= vp_bottom + 0.5`），返回 `None` 避免重复；
    /// - 若表格已滚出视口底部下方且在视口内可见高度达到 `TABLE_STICKY_MIN_VISIBLE_HEIGHT`，返回与表格水平对齐的吸底位置。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compute(
        vp_left: f32,
        vp_top: f32,
        vp_w: f32,
        vp_h: f32,
        table_left: f32,
        table_top: f32,
        table_w: f32,
        table_h: f32,
        has_vertical_scrollbar: bool,
    ) -> Option<Self> {
        if ![
            vp_left, vp_top, vp_w, vp_h, table_left, table_top, table_w, table_h,
        ]
        .into_iter()
        .all(f32::is_finite)
        {
            return None;
        }
        if vp_w <= MIN_STICKY_BAR_WIDTH
            || vp_h <= TABLE_STICKY_MIN_VISIBLE_HEIGHT
            || table_w <= 1.0
            || table_h <= 1.0
        {
            return None;
        }
        let vp_bottom = vp_top + vp_h;
        let table_bottom_with_bar = table_top + table_h + TABLE_HSCROLL_BAR_HEIGHT;
        if table_bottom_with_bar <= vp_bottom + 0.5 {
            return None;
        }
        let visible_top = table_top.max(vp_top);
        let visible_h = vp_bottom - visible_top;
        if visible_h < TABLE_STICKY_MIN_VISIBLE_HEIGHT {
            return None;
        }
        let right_limit = if has_vertical_scrollbar {
            (vp_w - EDITOR_VERTICAL_SCROLLBAR_WIDTH).max(0.0)
        } else {
            vp_w
        };
        let rel_left = (table_left - vp_left).clamp(0.0, right_limit);
        let rel_right = (table_left + table_w - vp_left).clamp(rel_left, right_limit);
        let width = rel_right - rel_left;
        if width < MIN_STICKY_BAR_WIDTH {
            return None;
        }
        Some(Self {
            left: rel_left,
            top: (vp_h - TABLE_HSCROLL_BAR_HEIGHT).max(0.0),
            width,
            height: TABLE_HSCROLL_BAR_HEIGHT,
            screen_left: vp_left + rel_left,
        })
    }
}

/// 正在进行的宽表横向滚动条滑块拖拽会话。
#[derive(Clone, Copy, Debug)]
pub(crate) struct TableHScrollDrag {
    pub key: TableScrollKey,
    pub grab_offset_in_thumb: f32,
    pub track_screen_left: f32,
    pub track_view_w: f32,
}

/// 单张宽表滚动容器的几何与滚动快照，用于帧末 prepaint 后判断是否需触发补绘。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TableHScrollSnapshot {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub max_scroll: f32,
    pub offset_x: f32,
}

impl TableHScrollSnapshot {
    pub(crate) fn from_handle(handle: &ScrollHandle, live_dy: f32) -> Self {
        let b = handle.bounds();
        let max_scroll = f32::from(handle.max_offset().width).max(0.0);
        let raw_x = f32::from(handle.offset().x);
        let clamped_x = -(-raw_x).clamp(0.0, max_scroll);
        Self {
            left: f32::from(b.origin.x),
            top: f32::from(b.origin.y) + live_dy,
            width: f32::from(b.size.width),
            height: f32::from(b.size.height),
            max_scroll,
            offset_x: clamped_x,
        }
    }

    pub(crate) fn differs_from(&self, other: &Self) -> bool {
        (self.left - other.left).abs() > 0.5
            || (self.top - other.top).abs() > 0.5
            || (self.width - other.width).abs() > 0.5
            || (self.height - other.height).abs() > 0.5
            || (self.max_scroll - other.max_scroll).abs() > 0.5
            || (self.offset_x - other.offset_x).abs() > 0.5
    }
}

/// 单张宽表持久化条目：持有 `ScrollHandle` 以及该表最近一次完成 prepaint 实测时的编辑器 `offset.y`。
struct TableHScrollEntry {
    handle: ScrollHandle,
    measured_editor_y: f32,
}

/// 文档级宽表横向滚动句柄注册表与帧同步快照存储（由 `TableState` 持有）。
#[derive(Default)]
pub(crate) struct TableHScrollStore {
    entries: HashMap<TableScrollKey, TableHScrollEntry>,
    /// 本帧实际渲染过的宽表键列表（每帧 `render` 开始时清空）。
    rendered_keys: Vec<TableScrollKey>,
    /// 本帧渲染结束前记录的各宽表度量快照，供帧末 `prepaint` 后比对。
    rendered_snapshots: Vec<(TableScrollKey, TableHScrollSnapshot)>,
}

impl TableHScrollStore {
    /// 每帧 `render` 开始时清空本帧渲染键表，并在超阈值时回收历史句柄。
    pub(crate) fn begin_frame(&mut self) {
        if self.entries.len() > MAX_CACHED_TABLE_HANDLES {
            let keep = self.rendered_keys.clone();
            self.entries.retain(|k, _| keep.contains(k));
        }
        self.rendered_keys.clear();
    }

    /// 文档重载后清空全部宽表滚动句柄与缓存快照。
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.rendered_keys.clear();
        self.rendered_snapshots.clear();
    }

    /// 注册本帧渲染到的宽表并返回其持久化 `ScrollHandle`。
    pub(crate) fn register_and_get_handle(&mut self, key: TableScrollKey) -> ScrollHandle {
        if !self.rendered_keys.contains(&key) {
            self.rendered_keys.push(key);
        }
        self.entries
            .entry(key)
            .or_insert_with(|| TableHScrollEntry {
                handle: ScrollHandle::new(),
                measured_editor_y: 0.0,
            })
            .handle
            .clone()
    }

    /// 查询指定宽表的 `ScrollHandle`（用于拖拽移动与吸底横条渲染）。
    pub(crate) fn get_handle(&self, key: TableScrollKey) -> Option<ScrollHandle> {
        self.entries.get(&key).map(|e| e.handle.clone())
    }

    /// 本帧已渲染的所有宽表键（按文档出现顺序）。
    pub(crate) fn rendered_keys(&self) -> &[TableScrollKey] {
        &self.rendered_keys
    }

    /// 计算指定宽表相对其上次 prepaint 实测的编辑器实时纵向滚动增量，
    /// 即使经历虚拟滚动卸载再重挂载，也能同帧无延迟跟随而不受其他块影响。
    pub(crate) fn live_editor_dy(&self, key: TableScrollKey, current_editor_y: f32) -> f32 {
        self.entries
            .get(&key)
            .map(|e| current_editor_y - e.measured_editor_y)
            .unwrap_or(0.0)
    }

    /// 在 `prepare_viewport_prepaint_sync` 阶段记录本帧渲染后的快照。
    pub(crate) fn record_rendered_snapshots(&mut self, current_editor_y: f32) {
        self.rendered_snapshots.clear();
        for &key in &self.rendered_keys {
            if let Some(entry) = self.entries.get(&key) {
                let live_dy = current_editor_y - entry.measured_editor_y;
                self.rendered_snapshots.push((
                    key,
                    TableHScrollSnapshot::from_handle(&entry.handle, live_dy),
                ));
            }
        }
    }

    /// 在 `on_children_prepainted` 完成后仅回写本帧已渲染表的实测基线，并检测是否有任一宽表度量发生变化。
    pub(crate) fn sync_after_prepaint(&mut self, editor_y_after_prepaint: f32) -> bool {
        let mut changed = false;
        for &(key, prev) in &self.rendered_snapshots {
            if let Some(entry) = self.entries.get_mut(&key) {
                entry.measured_editor_y = editor_y_after_prepaint;
                let now = TableHScrollSnapshot::from_handle(&entry.handle, 0.0);
                if now.differs_from(&prev) {
                    changed = true;
                }
            }
        }
        changed
    }
}

/// 横向滚动条视觉渲染参数。
pub(crate) struct HScrollbarVisual<'a> {
    pub id_prefix: &'static str,
    pub key: TableScrollKey,
    pub geom: HorizontalScrollbarGeometry,
    pub dragging: bool,
    pub sticky: bool,
    pub rounded_bottom: bool,
    pub theme: &'a Theme,
}

/// 渲染宽表底部横向滚动条（复用于表格底部内联横条与超长表格视口吸底悬浮横条）。
///
/// 不设置 `.occlude()`，保证鼠标悬停横条时普通纵向滚轮和 `Shift+滚轮` 仍可自然穿透到对应滚动容器。
pub(crate) fn render_table_hscrollbar_strip(
    vis: HScrollbarVisual<'_>,
    on_mouse_down: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let id_key = vis.key.element_id_key();
    let group_name: SharedString = format!("{}-grp-{}", vis.id_prefix, id_key).into();
    let border = vis.theme.colors.border.gpui();
    let muted = vis.theme.colors.text_muted.gpui();
    let accent = vis.theme.colors.accent.gpui();
    let editor_bg = vis.theme.colors.editor_bg.gpui();
    let header_bg = vis.theme.colors.table_header_bg.gpui();
    let subtle_track = vis.theme.colors.border_subtle.gpui().opacity(0.42);

    let idle_track_bg = if vis.sticky {
        editor_bg.opacity(0.96)
    } else {
        header_bg.opacity(0.35)
    };
    let active_track_bg = if vis.sticky {
        header_bg.opacity(0.96)
    } else {
        subtle_track
    };
    let thumb_color = if vis.dragging {
        accent.opacity(0.85)
    } else {
        muted.opacity(0.50)
    };
    let thumb_hover_color = accent.opacity(0.78);
    let sticky_shadow = vec![BoxShadow {
        color: hsla(0.0, 0.0, 0.0, 0.14),
        offset: point(px(0.0), px(-2.0)),
        blur_radius: px(8.0),
        spread_radius: px(0.0),
    }];

    div()
        .id((vis.id_prefix, id_key))
        .group(group_name.clone())
        .relative()
        .w_full()
        .h(px(TABLE_HSCROLL_BAR_HEIGHT))
        .flex_shrink_0()
        .cursor_default()
        .bg(if vis.dragging {
            active_track_bg
        } else {
            idle_track_bg
        })
        .when(vis.sticky, |d| {
            d.border_t_1()
                .border_l_1()
                .border_r_1()
                .border_color(border)
                .shadow(sticky_shadow)
        })
        .when(!vis.sticky, |d| {
            d.border_l_1()
                .border_r_1()
                .border_b_1()
                .border_color(border)
                .when(vis.rounded_bottom, |d| d.rounded_b(px(4.0)))
        })
        .hover(move |s| s.bg(active_track_bg))
        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            on_mouse_down(ev, window, cx);
        })
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .id(ElementId::Name(
                    format!("{}-thumb-{id_key}", vis.id_prefix).into(),
                ))
                .absolute()
                .left(px(vis.geom.track_pad_x + vis.geom.thumb_left))
                .top(px(if vis.dragging { 3.0 } else { 4.0 }))
                .w(px(vis.geom.thumb_w))
                .h(px(if vis.dragging { 7.0 } else { 5.0 }))
                .rounded(px(4.0))
                .bg(thumb_color)
                .group_hover(group_name, move |s| {
                    s.top(px(3.0)).h(px(7.0)).bg(thumb_hover_color)
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizontal_scrollbar_geometry_handles_bounds_ratio_and_pointer_mapping() {
        assert_eq!(HorizontalScrollbarGeometry::compute(800.0, 0.0, 0.0), None);
        assert_eq!(HorizontalScrollbarGeometry::compute(800.0, 0.8, 0.0), None);
        assert_eq!(
            HorizontalScrollbarGeometry::compute(f32::NAN, 400.0, 0.0),
            None
        );

        let left = HorizontalScrollbarGeometry::compute(800.0, 400.0, 0.0).unwrap();
        assert!((left.thumb_left - 0.0).abs() < 0.01);
        assert!(left.thumb_w > 32.0 && left.thumb_w < left.track_w);
        assert!(left.contains_thumb_x(10.0));
        assert!(!left.contains_thumb_x(left.thumb_w + 10.0));

        let mid = HorizontalScrollbarGeometry::compute(800.0, 400.0, -200.0).unwrap();
        assert!((mid.thumb_left - mid.thumb_travel * 0.5).abs() < 0.01);

        let right = HorizontalScrollbarGeometry::compute(800.0, 400.0, -999.0).unwrap();
        assert!((right.thumb_left - right.thumb_travel).abs() < 0.01);

        // 拖拽到起点、中点、终点时精确映射回 [-max_scroll, 0]
        assert!((left.scroll_offset_for_pointer_x(0.0, 0.0) - 0.0).abs() < 0.01);
        assert!(
            (left.scroll_offset_for_pointer_x(left.thumb_travel * 0.5, 0.0) - (-200.0)).abs()
                < 0.01
        );
        assert!((left.scroll_offset_for_pointer_x(left.track_w, 0.0) - (-400.0)).abs() < 0.01);

        // 窄视口缩放轨道宽度时保持滚动比例一致
        let narrowed = mid.for_track_width(400.0).unwrap();
        assert!((narrowed.thumb_left - narrowed.thumb_travel * 0.5).abs() < 0.01);
    }

    #[test]
    fn sticky_table_bar_placement_shows_only_when_tall_table_bottom_is_below_viewport() {
        // 视口: left=200, top=40, w=900, h=700 (vp_bottom=740)
        // 1. 短宽表完全在视口内 (table_top=100, table_h=300 => bottom+14=414 <= 740) -> 不显示吸底横条
        assert_eq!(
            StickyTableBarPlacement::compute(
                200.0, 40.0, 900.0, 700.0, 260.0, 100.0, 780.0, 300.0, true
            ),
            None
        );

        // 2. 超长表格顶部在视口内、底部超出视口 (table_top=120, table_h=1600 => bottom+14=1734 > 740) -> 吸底显示
        let placed = StickyTableBarPlacement::compute(
            200.0, 40.0, 900.0, 700.0, 260.0, 120.0, 780.0, 1600.0, true,
        )
        .unwrap();
        assert!((placed.left - 60.0).abs() < 0.01);
        assert!((placed.top - (700.0 - TABLE_HSCROLL_BAR_HEIGHT)).abs() < 0.01);
        assert!((placed.width - 780.0).abs() < 0.01);
        assert!((placed.screen_left - 260.0).abs() < 0.01);

        // 3. 滚到超长表格中部（顶在视口之上、底在视口之下）-> 仍吸底显示
        let mid_tall = StickyTableBarPlacement::compute(
            200.0, 40.0, 900.0, 700.0, 260.0, -500.0, 780.0, 1600.0, true,
        );
        assert!(mid_tall.is_some());

        // 4. 滚到超长表格底端进入视口 (table_top=-900, table_h=1600 => bottom+14=714 <= 740) -> 交还给内联横条
        assert_eq!(
            StickyTableBarPlacement::compute(
                200.0, 40.0, 900.0, 700.0, 260.0, -900.0, 780.0, 1600.0, true
            ),
            None
        );

        // 5. 表格刚从底部露出一小条 (< 48px) -> 不遮挡表头，暂不显示吸底横条
        assert_eq!(
            StickyTableBarPlacement::compute(
                200.0, 40.0, 900.0, 700.0, 260.0, 710.0, 780.0, 800.0, true
            ),
            None
        );

        // 6. 极窄视口下吸底横条右缘自动退让右侧 14px 垂直滚动条
        let clamped = StickyTableBarPlacement::compute(
            0.0, 0.0, 300.0, 600.0, 10.0, 50.0, 300.0, 1200.0, true,
        )
        .unwrap();
        assert!((clamped.left - 10.0).abs() < 0.01);
        assert!((clamped.left + clamped.width - 286.0).abs() < 0.01);
    }

    #[test]
    fn table_scroll_keys_produce_distinct_element_ids() {
        assert_ne!(
            TableScrollKey::Gfm(0).element_id_key(),
            TableScrollKey::Html(0, 0).element_id_key()
        );
        assert_ne!(
            TableScrollKey::Html(2, 0).element_id_key(),
            TableScrollKey::Html(2, 1).element_id_key()
        );
    }

    #[test]
    fn table_hscroll_store_tracks_per_table_measured_editor_y_across_virtual_eviction() {
        let mut store = TableHScrollStore::default();
        let t1 = TableScrollKey::Gfm(3);
        let t2 = TableScrollKey::Html(9, 0);

        // 帧 1：t1 上屏并在 editor_y = -1000 完成实测
        store.begin_frame();
        let _ = store.register_and_get_handle(t1);
        store.record_rendered_snapshots(-1000.0);
        let _ = store.sync_after_prepaint(-1000.0);
        assert!((store.live_editor_dy(t1, -1000.0) - 0.0).abs() < 0.01);

        // 帧 2：视口滚到 -5000，t1 离屏卸载，仅 t2 渲染并实测
        store.begin_frame();
        let _ = store.register_and_get_handle(t2);
        store.record_rendered_snapshots(-5000.0);
        let _ = store.sync_after_prepaint(-5000.0);

        // 帧 3：回滚到 -1200，t1 重挂载前其基线仍是 -1000，因此 live_dy 为 -200 而非 +3800
        assert!((store.live_editor_dy(t1, -1200.0) - (-200.0)).abs() < 0.01);
        assert!((store.live_editor_dy(t2, -5200.0) - (-200.0)).abs() < 0.01);
    }
}
