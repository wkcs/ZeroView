//! 图片的独立预览窗口（支持本地图片、远程图片、Base64/`data:` 图片与内联 `<svg>`）。
//!
//! 交互体验对齐 Mermaid 独立窗口并面向高分辨率图片增强：
//! - 滚轮以鼠标指针为锚点平滑缩放（10%–1600%）；
//! - 左键按住自由拖动画布平移；
//! - 双击画布在「适配窗口 / 100% 原始像素」间快速切换并居中；
//! - 底部居中悬浮工具条提供缩放、100%、适配复位与格式/尺寸信息；
//! - 快捷键 `+`/`-`/`0`/`1`/`Esc` 快速控制；
//! - 矢量 SVG 缩放停止 180ms 后后台按目标倍率重新栅格化，放大始终保持锐利。

use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    App, Bounds, Context, CursorStyle, FocusHandle, Focusable, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, Render, RenderImage, ScrollDelta,
    ScrollWheelEvent, Timer, TitlebarOptions, Window, WindowBounds, WindowOptions, div, px, size,
};
use zeroview_theme::Theme;

use crate::design_tokens::{accent_on_color, icon, radius, surface_hover};
use crate::icons::{UiIcon, ui_icon};
use crate::image_fast::{PreviewImageSource, load_preview_image_blocking};
use crate::theme_ext::RgbaExt;
use gpui::{BoxShadow, FontWeight, hsla, point};

/// 独立预览窗口允许的缩放范围（10% ~ 1600%）。
pub const MIN_PREVIEW_ZOOM: f32 = 0.1;
pub const MAX_PREVIEW_ZOOM: f32 = 16.0;
/// 矢量 SVG 1:1 展示时的基础栅格化倍率（与 Mermaid 保持一致的 2x Retina 锐度）。
const SVG_BASE_RASTER_DENSITY: f32 = 2.0;

/// 独立图片预览窗口使用的主题配色。
#[derive(Clone, Copy)]
pub struct ImagePreviewColors {
    pub bg: Hsla,
    pub toolbar_bg: Hsla,
    pub toolbar_border: Hsla,
    pub fg: Hsla,
    pub fg_muted: Hsla,
    pub hover_bg: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub danger: Hsla,
    pub is_dark: bool,
}

impl ImagePreviewColors {
    pub fn from_theme(theme: &Theme) -> Self {
        Self {
            bg: theme.colors.editor_bg.gpui(),
            toolbar_bg: theme.colors.popup_bg.with_alpha(244).gpui(),
            toolbar_border: theme.colors.border.gpui(),
            fg: theme.colors.text_primary.gpui(),
            fg_muted: theme.colors.text_muted.gpui(),
            hover_bg: surface_hover(theme),
            accent: theme.colors.accent.gpui(),
            on_accent: accent_on_color(theme.colors.accent),
            danger: theme.colors.danger.gpui(),
            is_dark: theme.is_dark,
        }
    }

    fn shadow(self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: hsla(0.0, 0.0, 0.0, if self.is_dark { 0.42 } else { 0.10 }),
            offset: point(px(0.0), px(8.0)),
            blur_radius: px(24.0),
            spread_radius: px(0.0),
        }]
    }
}

/// 打开独立图片预览窗口所需的初始请求载荷。
#[derive(Clone)]
pub struct ImagePreviewRequest {
    pub source: PreviewImageSource,
    pub title: String,
    /// 若编辑器缓存中已有可展示的图像纹理，首帧立即可见，避免闪烁。
    pub initial_image: Option<Arc<RenderImage>>,
    /// 已知的自然逻辑尺寸 `(width, height)`，用于计算初始窗口大小与适配比例。
    pub initial_size: Option<(f32, f32)>,
    pub colors: ImagePreviewColors,
}

/// 将任意缩放值钳制到合法区间，防御 NaN / Inf。
pub fn clamp_preview_zoom(zoom: f32) -> f32 {
    if !zoom.is_finite() || zoom <= 0.0 {
        return 1.0;
    }
    zoom.clamp(MIN_PREVIEW_ZOOM, MAX_PREVIEW_ZOOM)
}

/// 计算把 `(natural_w, natural_h)` 完整放入 `(viewport_w, viewport_h)` 时的适配缩放倍率（最大不超过 1.0）。
pub fn compute_fit_zoom(natural_w: f32, natural_h: f32, viewport_w: f32, viewport_h: f32) -> f32 {
    if !(natural_w.is_finite()
        && natural_h.is_finite()
        && natural_w > 0.0
        && natural_h > 0.0
        && viewport_w.is_finite()
        && viewport_h.is_finite())
    {
        return 1.0;
    }
    let avail_w = (viewport_w - 72.0).max(120.0);
    let avail_h = (viewport_h - 116.0).max(120.0);
    let scale = (avail_w / natural_w).min(avail_h / natural_h).min(1.0);
    clamp_preview_zoom(scale)
}

/// 根据已知自然尺寸推导初始窗口尺寸 `(window_w, window_h, initial_zoom)`。
pub fn compute_initial_window_and_zoom(natural: Option<(f32, f32)>) -> (f32, f32, f32) {
    let Some((nw, nh)) = natural else {
        return (840.0, 620.0, 1.0);
    };
    if !(nw.is_finite() && nh.is_finite() && nw > 0.0 && nh > 0.0) {
        return (840.0, 620.0, 1.0);
    }
    let win_w = (nw + 96.0).clamp(480.0, 1400.0);
    let win_h = (nh + 128.0).clamp(360.0, 960.0);
    let initial_zoom = compute_fit_zoom(nw, nh, win_w, win_h);
    (win_w, win_h, initial_zoom)
}

/// 计算以鼠标位置 `cursor` 为锚点从 `old_zoom` 缩放到 `new_zoom` 后的新平移量，
/// 保证缩放前后光标下方的图像点停留在同一屏幕坐标。
pub fn compute_cursor_anchored_pan(
    pan: (f32, f32),
    old_zoom: f32,
    new_zoom: f32,
    cursor: (f32, f32),
    viewport: (f32, f32),
) -> (f32, f32) {
    if !(old_zoom.is_finite()
        && new_zoom.is_finite()
        && old_zoom > 0.0
        && new_zoom > 0.0
        && viewport.0 > 0.0
        && viewport.1 > 0.0)
    {
        return pan;
    }
    let ratio = new_zoom / old_zoom;
    let dx = cursor.0 - viewport.0 * 0.5;
    let dy = cursor.1 - viewport.1 * 0.5;
    (dx - (dx - pan.0) * ratio, dy - (dy - pan.1) * ratio)
}

fn format_window_title(raw_title: &str) -> String {
    let trimmed = raw_title.trim();
    if trimmed.is_empty() {
        return "图片预览".to_string();
    }
    let mut short = String::new();
    let mut count = 0usize;
    for ch in trimmed.chars() {
        if ch == '\n' || ch == '\r' {
            continue;
        }
        if count >= 48 {
            short.push('…');
            break;
        }
        short.push(ch);
        count += 1;
    }
    if short.is_empty() {
        "图片预览".to_string()
    } else {
        format!("图片预览 — {short}")
    }
}

fn source_badge_label(source: &PreviewImageSource) -> &'static str {
    match source {
        PreviewImageSource::LocalPath(_) => "本地",
        PreviewImageSource::DataUri(_) => "Base64",
        PreviewImageSource::InlineSvg(_) => "内联 SVG",
        PreviewImageSource::RemoteHttp(_) => "网络",
    }
}

fn source_prefers_blocking_io(source: &PreviewImageSource) -> bool {
    matches!(
        source,
        PreviewImageSource::LocalPath(_) | PreviewImageSource::RemoteHttp(_)
    )
}

/// 独立窗口中可自由缩放和拖动的图片预览视图。
pub struct ImagePreview {
    source: PreviewImageSource,
    image: Option<Arc<RenderImage>>,
    natural_size: (f32, f32),
    has_known_size: bool,
    is_vector: bool,
    format_label: String,
    loading: bool,
    error: Option<String>,
    zoom: f32,
    /// 当前位图已按该缩放倍率栅格化（仅对矢量 SVG 触发防抖重栅格化）。
    committed_zoom: f32,
    /// 缩放代号：每次缩放递增，迟到的异步栅格化结果据此丢弃。
    epoch: u64,
    pan: (f32, f32),
    drag: Option<(Point<Pixels>, (f32, f32))>,
    /// 记录用户是否已手动缩放或拖动，避免后台高清图就绪后覆盖用户视口。
    user_interacted: bool,
    initial_viewport: (f32, f32),
    colors: ImagePreviewColors,
    focus_handle: FocusHandle,
}

impl Focusable for ImagePreview {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ImagePreview {
    fn new(
        req: ImagePreviewRequest,
        initial_viewport: (f32, f32),
        initial_zoom: f32,
        cx: &mut Context<Self>,
    ) -> Self {
        let (natural_size, has_known_size) = match req.initial_size {
            Some((w, h)) if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 => ((w, h), true),
            _ => ((480.0, 320.0), false),
        };
        let is_vector = matches!(req.source, PreviewImageSource::InlineSvg(_));
        let view = Self {
            source: req.source,
            image: req.initial_image,
            natural_size,
            has_known_size,
            is_vector,
            format_label: String::new(),
            loading: true,
            error: None,
            zoom: clamp_preview_zoom(initial_zoom),
            committed_zoom: clamp_preview_zoom(initial_zoom),
            epoch: 0,
            pan: (0.0, 0.0),
            drag: None,
            user_interacted: false,
            initial_viewport,
            colors: req.colors,
            focus_handle: cx.focus_handle(),
        };
        view.spawn_initial_load(cx);
        view
    }

    /// 后台加载原始高清光栅图（最高 4096px）或矢量 SVG 初始栅格化结果。
    fn spawn_initial_load(&self, cx: &mut Context<Self>) {
        let source = self.source.clone();
        let target_zoom = self.zoom;
        let density = (SVG_BASE_RASTER_DENSITY * target_zoom).clamp(0.5, 16.0);
        let use_blocking_io = source_prefers_blocking_io(&source);
        cx.spawn(async move |this, cx| {
            let result = if use_blocking_io {
                crate::io_pool::run_blocking_io(move || {
                    load_preview_image_blocking(&source, density)
                })
                .await
            } else {
                crate::io_pool::run_compute(move || load_preview_image_blocking(&source, density))
                    .await
            };
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(loaded) => {
                        let nw = loaded.natural_size.width.max(1.0);
                        let nh = loaded.natural_size.height.max(1.0);
                        let was_unknown = !this.has_known_size;
                        this.image = Some(loaded.image);
                        this.natural_size = (nw, nh);
                        this.has_known_size = true;
                        this.is_vector = loaded.is_vector;
                        this.format_label = loaded.format_label;
                        this.committed_zoom = target_zoom;
                        this.error = None;
                        if was_unknown && !this.user_interacted {
                            this.zoom = compute_fit_zoom(
                                nw,
                                nh,
                                this.initial_viewport.0,
                                this.initial_viewport.1,
                            );
                            this.pan = (0.0, 0.0);
                            if this.is_vector && (this.committed_zoom - this.zoom).abs() > 0.05 {
                                this.epoch = this.epoch.wrapping_add(1);
                                this.schedule_svg_sharpen(cx);
                            }
                        }
                    }
                    Err(err) => {
                        if this.image.is_none() {
                            this.error = Some(err);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 矢量 SVG 缩放停止 180ms 后，按最终倍率在后台重栅格化以保持边缘锐利。
    fn schedule_svg_sharpen(&self, cx: &mut Context<Self>) {
        if !self.is_vector {
            return;
        }
        let epoch = self.epoch;
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_millis(180)).await;
            let job = this
                .update(cx, |this, _| {
                    if this.epoch != epoch || !this.is_vector {
                        return None;
                    }
                    let target = clamp_preview_zoom(this.zoom);
                    if (this.committed_zoom - target).abs() < 0.04 {
                        return None;
                    }
                    Some((this.source.clone(), target))
                })
                .ok()
                .flatten();
            let Some((source, target)) = job else {
                return;
            };
            let density = (SVG_BASE_RASTER_DENSITY * target).clamp(0.5, 16.0);
            let use_blocking_io = source_prefers_blocking_io(&source);
            let rendered = if use_blocking_io {
                crate::io_pool::run_blocking_io(move || {
                    load_preview_image_blocking(&source, density)
                })
                .await
            } else {
                crate::io_pool::run_compute(move || load_preview_image_blocking(&source, density))
                    .await
            };
            let Ok(loaded) = rendered else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }
                this.image = Some(loaded.image);
                this.committed_zoom = target;
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_zoom_anchored(
        &mut self,
        next_zoom: f32,
        cursor: (f32, f32),
        viewport: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        let clamped = clamp_preview_zoom(next_zoom);
        if (clamped - self.zoom).abs() < 0.0005 {
            return;
        }
        self.pan = compute_cursor_anchored_pan(self.pan, self.zoom, clamped, cursor, viewport);
        self.zoom = clamped;
        self.user_interacted = true;
        self.epoch = self.epoch.wrapping_add(1);
        self.schedule_svg_sharpen(cx);
        cx.notify();
    }

    fn zoom_by_factor_centered(
        &mut self,
        factor: f32,
        viewport: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        let center = (viewport.0 * 0.5, viewport.1 * 0.5);
        self.apply_zoom_anchored(self.zoom * factor, center, viewport, cx);
    }

    fn reset_to_fit(&mut self, viewport: (f32, f32), cx: &mut Context<Self>) {
        let fit = compute_fit_zoom(
            self.natural_size.0,
            self.natural_size.1,
            viewport.0,
            viewport.1,
        );
        self.zoom = fit;
        self.pan = (0.0, 0.0);
        self.drag = None;
        self.user_interacted = true;
        self.epoch = self.epoch.wrapping_add(1);
        self.schedule_svg_sharpen(cx);
        cx.notify();
    }

    fn reset_to_actual_size(&mut self, cx: &mut Context<Self>) {
        self.zoom = 1.0;
        self.pan = (0.0, 0.0);
        self.drag = None;
        self.user_interacted = true;
        self.epoch = self.epoch.wrapping_add(1);
        self.schedule_svg_sharpen(cx);
        cx.notify();
    }

    fn handle_double_click(&mut self, viewport: (f32, f32), cx: &mut Context<Self>) {
        let fit = compute_fit_zoom(
            self.natural_size.0,
            self.natural_size.1,
            viewport.0,
            viewport.1,
        );
        let is_panned = self.pan.0.abs() > 2.0 || self.pan.1.abs() > 2.0;
        let is_at_fit = (self.zoom - fit).abs() < 0.03;
        if is_panned || !is_at_fit {
            self.reset_to_fit(viewport, cx);
        } else if fit < 0.97 {
            self.reset_to_actual_size(cx);
        } else {
            self.zoom = 2.0;
            self.pan = (0.0, 0.0);
            self.drag = None;
            self.user_interacted = true;
            self.epoch = self.epoch.wrapping_add(1);
            self.schedule_svg_sharpen(cx);
            cx.notify();
        }
    }

    fn info_label(&self) -> String {
        let source_tag = source_badge_label(&self.source);
        let mut parts = Vec::with_capacity(3);
        if !self.format_label.is_empty() {
            parts.push(self.format_label.clone());
        }
        if self.has_known_size {
            parts.push(format!(
                "{}×{}",
                self.natural_size.0.round() as u32,
                self.natural_size.1.round() as u32
            ));
        }
        parts.push(source_tag.to_string());
        parts.join(" · ")
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = self.colors;
        let zoom_pct = format!("{}%", (self.zoom * 100.0).round() as i32);
        let info = self.info_label();

        div()
            .id("img-preview-toolbar")
            .flex()
            .items_center()
            .gap(px(4.0))
            .p(px(6.0))
            .rounded(px(radius::POPOVER))
            .bg(colors.toolbar_bg)
            .border_1()
            .border_color(colors.toolbar_border)
            .shadow(colors.shadow())
            .cursor(CursorStyle::Arrow)
            // 阻止工具条区域上的鼠标与滚轮事件冒泡到画布，避免误触拖动或缩放。
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("img-preview-zoom-out")
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(radius::CONTROL))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(colors.hover_bg))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let vp = window.viewport_size();
                        this.zoom_by_factor_centered(
                            1.0 / 1.25,
                            (f32::from(vp.width), f32::from(vp.height)),
                            cx,
                        );
                    }))
                    .child(ui_icon(UiIcon::ZoomOut, icon::MD, colors.fg)),
            )
            .child(
                div()
                    .id("img-preview-zoom-100")
                    .h(px(28.0))
                    .min_w(px(48.0))
                    .px(px(6.0))
                    .rounded(px(radius::CONTROL))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(colors.fg)
                    .hover(move |s| s.bg(colors.hover_bg))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reset_to_actual_size(cx);
                    }))
                    .child(zoom_pct),
            )
            .child(
                div()
                    .id("img-preview-zoom-in")
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(radius::CONTROL))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(colors.hover_bg))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let vp = window.viewport_size();
                        this.zoom_by_factor_centered(
                            1.25,
                            (f32::from(vp.width), f32::from(vp.height)),
                            cx,
                        );
                    }))
                    .child(ui_icon(UiIcon::ZoomIn, icon::MD, colors.fg)),
            )
            .child(
                div()
                    .w(px(1.0))
                    .h(px(16.0))
                    .mx(px(4.0))
                    .bg(colors.toolbar_border),
            )
            .child(
                div()
                    .id("img-preview-fit")
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(radius::CONTROL))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .text_xs()
                    .text_color(colors.fg)
                    .hover(move |s| s.bg(colors.hover_bg))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let vp = window.viewport_size();
                        this.reset_to_fit((f32::from(vp.width), f32::from(vp.height)), cx);
                    }))
                    .child(ui_icon(UiIcon::Reset, icon::MD, colors.fg))
                    .child("适配"),
            )
            .child(
                div()
                    .w(px(1.0))
                    .h(px(16.0))
                    .mx(px(4.0))
                    .bg(colors.toolbar_border),
            )
            .child(
                div()
                    .px(px(8.0))
                    .text_xs()
                    .text_color(colors.fg_muted)
                    .child(info),
            )
    }
}

impl Render for ImagePreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dragging = self.drag.is_some();
        let colors = self.colors;
        let img_w = (self.natural_size.0 * self.zoom).max(16.0);
        let img_h = (self.natural_size.1 * self.zoom).max(16.0);

        let canvas_content = if let Some(image) = self.image.clone() {
            div()
                .relative()
                .left(px(self.pan.0))
                .top(px(self.pan.1))
                // 绑定稳定元素 ID，确保独立预览窗口中的多帧 GIF / WebP / APNG 持续推进动画帧。
                .child(
                    gpui::img(image)
                        .id("zv-preview-img")
                        .w(px(img_w))
                        .h(px(img_h)),
                )
                .into_any_element()
        } else if let Some(err) = self.error.clone() {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(10.0))
                .px(px(20.0))
                .py(px(14.0))
                .rounded(px(10.0))
                .bg(colors.toolbar_bg)
                .border_1()
                .border_color(colors.danger)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .text_sm()
                        .text_color(colors.danger)
                        .child(format!("图片加载失败：{err}")),
                )
                .child(
                    div()
                        .id("img-preview-retry")
                        .h(px(28.0))
                        .px(px(12.0))
                        .rounded(px(radius::CONTROL))
                        .bg(colors.accent)
                        .flex()
                        .items_center()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(colors.on_accent)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.loading = true;
                            this.error = None;
                            this.spawn_initial_load(cx);
                            cx.notify();
                        }))
                        .child("重试"),
                )
                .into_any_element()
        } else {
            div()
                .px(px(16.0))
                .py(px(10.0))
                .rounded(px(8.0))
                .bg(colors.toolbar_bg)
                .border_1()
                .border_color(colors.toolbar_border)
                .text_sm()
                .text_color(colors.fg_muted)
                .child(if self.loading {
                    "正在加载高清图片…"
                } else {
                    "暂无可预览图像"
                })
                .into_any_element()
        };

        div()
            .id("image-preview-window")
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(colors.bg)
            .cursor(if dragging {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let vp = window.viewport_size();
                let viewport = (f32::from(vp.width), f32::from(vp.height));
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        cx.stop_propagation();
                        window.remove_window();
                    }
                    "+" | "=" => {
                        cx.stop_propagation();
                        this.zoom_by_factor_centered(1.25, viewport, cx);
                    }
                    "-" | "_" => {
                        cx.stop_propagation();
                        this.zoom_by_factor_centered(1.0 / 1.25, viewport, cx);
                    }
                    "0" => {
                        cx.stop_propagation();
                        this.reset_to_fit(viewport, cx);
                    }
                    "1" => {
                        cx.stop_propagation();
                        this.reset_to_actual_size(cx);
                    }
                    _ => {}
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle);
                    if event.click_count >= 2 {
                        let vp = window.viewport_size();
                        this.handle_double_click((f32::from(vp.width), f32::from(vp.height)), cx);
                        return;
                    }
                    this.drag = Some((event.position, this.pan));
                    this.user_interacted = true;
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let Some((origin, start)) = this.drag else {
                    return;
                };
                this.pan = (
                    start.0 + f32::from(event.position.x - origin.x),
                    start.1 + f32::from(event.position.y - origin.y),
                );
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, window, cx| {
                cx.stop_propagation();
                let delta = match event.delta {
                    ScrollDelta::Pixels(p) => f32::from(p.y),
                    ScrollDelta::Lines(p) => p.y * 24.0,
                };
                if delta.abs() < 0.01 {
                    return;
                }
                let vp = window.viewport_size();
                let factor = (1.0 + delta * 0.0018).clamp(0.5, 2.0);
                this.apply_zoom_anchored(
                    this.zoom * factor,
                    (f32::from(event.position.x), f32::from(event.position.y)),
                    (f32::from(vp.width), f32::from(vp.height)),
                    cx,
                );
            }))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .w_full()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(canvas_content),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(16.0))
                    .flex()
                    .justify_center()
                    .child(self.render_toolbar(cx)),
            )
    }
}

/// 打开独立图片预览窗口，按图片自然尺寸自动居中排布并设置合适的初始缩放倍率。
pub fn open(req: ImagePreviewRequest, cx: &mut App) -> anyhow::Result<()> {
    let (window_w, window_h, initial_zoom) = compute_initial_window_and_zoom(req.initial_size);
    let bounds = Bounds::centered(None, size(px(window_w), px(window_h)), cx);
    let title = format_window_title(&req.title);
    let handle = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                appears_transparent: false,
                ..Default::default()
            }),
            ..Default::default()
        },
        move |window, cx| {
            window.set_rem_size(crate::ui_scale::rem_size());
            cx.new(move |cx| ImagePreview::new(req, (window_w, window_h), initial_zoom, cx))
        },
    )?;
    let _ = handle.update(cx, |view, window, cx| {
        window.focus(&view.focus_handle(cx));
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_preview_zoom_guards_bounds_and_non_finite() {
        assert_eq!(clamp_preview_zoom(0.01), MIN_PREVIEW_ZOOM);
        assert_eq!(clamp_preview_zoom(99.0), MAX_PREVIEW_ZOOM);
        assert_eq!(clamp_preview_zoom(f32::NAN), 1.0);
        assert_eq!(clamp_preview_zoom(f32::INFINITY), 1.0);
        assert_eq!(clamp_preview_zoom(-2.0), 1.0);
        assert!((clamp_preview_zoom(2.5) - 2.5).abs() < 1e-6);
    }

    #[test]
    fn compute_fit_zoom_shrinks_large_images_without_upscaling_small_ones() {
        // 小图不应被放大超过 100%
        assert!((compute_fit_zoom(200.0, 150.0, 800.0, 600.0) - 1.0).abs() < 1e-5);
        // 超宽图按宽度适配
        let fit = compute_fit_zoom(2000.0, 500.0, 1072.0, 600.0);
        assert!((fit - 0.5).abs() < 1e-4, "expected 0.5, got {fit}");
    }

    #[test]
    fn compute_initial_window_and_zoom_handles_known_and_unknown_sizes() {
        let (w, h, z) = compute_initial_window_and_zoom(None);
        assert_eq!((w, h, z), (840.0, 620.0, 1.0));

        // 4K 截图打开时窗口钳制在 1400×960 且初始缩放自动适配
        let (w, h, z) = compute_initial_window_and_zoom(Some((3840.0, 2160.0)));
        assert_eq!((w, h), (1400.0, 960.0));
        assert!((MIN_PREVIEW_ZOOM..0.5).contains(&z));

        // 中等小图保持 100% 原始像素
        let (w, h, z) = compute_initial_window_and_zoom(Some((600.0, 400.0)));
        assert_eq!((w, h), (696.0, 528.0));
        assert!((z - 1.0).abs() < 1e-5);
    }

    #[test]
    fn compute_cursor_anchored_pan_keeps_point_under_cursor_stationary() {
        let viewport = (1000.0, 800.0);
        let cursor = (600.0, 500.0); // 相对视口中心 (+100, +100)
        let pan0 = (0.0, 0.0);
        let pan1 = compute_cursor_anchored_pan(pan0, 1.0, 2.0, cursor, viewport);
        // 放大 2 倍后，原 (+100, +100) 处的图像点相对新图像中心位于 (+200, +200)，
        // 需将图像中心平移 (-100, -100) 才能继续对齐光标处 (+100, +100)。
        assert!((pan1.0 - (-100.0)).abs() < 1e-4);
        assert!((pan1.1 - (-100.0)).abs() < 1e-4);

        // 缩放回 1.0 倍应精确回到原点
        let pan2 = compute_cursor_anchored_pan(pan1, 2.0, 1.0, cursor, viewport);
        assert!(pan2.0.abs() < 1e-4);
        assert!(pan2.1.abs() < 1e-4);
    }

    #[test]
    fn format_window_title_strips_newlines_and_truncates() {
        assert_eq!(format_window_title("  "), "图片预览");
        assert_eq!(
            format_window_title("架构图\n第二行"),
            "图片预览 — 架构图第二行"
        );
        let long = "a".repeat(80);
        let titled = format_window_title(&long);
        assert!(titled.starts_with("图片预览 — "));
        assert!(titled.ends_with('…'));
    }
}
