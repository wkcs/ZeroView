//! Mermaid 图表的独立预览窗口。
//!
//! 交互与视觉体系对齐 `ImagePreview` 独立窗口：
//! - 滚轮缩放、左键拖动画布平移、双击复位 100%；
//! - 底部居中悬浮控制条提供缩小、缩放比（点击回 100%）、放大与适配复位；
//! - 快捷键 `+`/`-`/`0`/`1`/`Esc` 快速控制；
//! - 缩放停手 180ms 后后台按目标倍数重栅格化，始终保持矢量锐度。

use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    App, Bounds, BoxShadow, Context, CursorStyle, FocusHandle, Focusable, FontWeight, Hsla,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Render, ScrollDelta,
    ScrollWheelEvent, Timer, TitlebarOptions, Window, WindowBounds, WindowOptions, div, hsla,
    point, px, size,
};
use zeroview_theme::Theme;

use crate::design_tokens::{icon, radius, surface_hover};
use crate::icons::{UiIcon, ui_icon};
use crate::mermaid::{MermaidImage, RASTER_SCALE, render_mermaid};
use crate::theme_ext::RgbaExt;

/// 预览窗口用到的主题配色（与 `ImagePreviewColors` 同源）。
#[derive(Clone, Copy)]
pub struct PreviewColors {
    pub bg: Hsla,
    pub toolbar_bg: Hsla,
    pub toolbar_border: Hsla,
    pub fg: Hsla,
    pub fg_muted: Hsla,
    pub hover_bg: Hsla,
    pub is_dark: bool,
}

impl PreviewColors {
    pub fn from_theme(theme: &Theme) -> Self {
        Self {
            bg: theme.colors.editor_bg.gpui(),
            toolbar_bg: theme.colors.popup_bg.with_alpha(244).gpui(),
            toolbar_border: theme.colors.border.gpui(),
            fg: theme.colors.text_primary.gpui(),
            fg_muted: theme.colors.text_muted.gpui(),
            hover_bg: surface_hover(theme),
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

/// 独立窗口里展示的一张图表。
pub struct MermaidPreview {
    source: String,
    dark: bool,
    /// 重新栅格化时按这个可用宽度排版。
    max_width: f32,
    image: Arc<MermaidImage>,
    zoom: f32,
    /// 位图已按这个倍数栅格化；滚轮期间只拉伸显示，停下后才追上 zoom。
    committed_zoom: f32,
    /// 缩放代钩：每次滚轮递增，迟到的重栅格化据此丢弃自己。
    epoch: u64,
    pan: (f32, f32),
    drag: Option<(Point<Pixels>, (f32, f32))>,
    colors: PreviewColors,
    focus_handle: FocusHandle,
}

impl Focusable for MermaidPreview {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl MermaidPreview {
    /// 滚轮停下（180ms 无新事件）后，在后台线程按最终倍数重栅格化一次。
    /// 代钩保证只有最后一次缩放会落地，期间的 resvg 不会阻塞窗口渲染。
    fn schedule_sharpen(&self, cx: &mut Context<Self>) {
        let epoch = self.epoch;
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_millis(180)).await;
            let job = this
                .update(cx, |this, _| {
                    if this.epoch != epoch {
                        return None;
                    }
                    let target = this.zoom.clamp(0.2, 8.0);
                    if (this.committed_zoom - target).abs() < 0.02 {
                        return None;
                    }
                    Some((this.source.clone(), this.dark, this.max_width, target))
                })
                .ok()
                .flatten();
            let Some((source, dark, max_width, target)) = job else {
                return;
            };
            let rendered = crate::io_pool::run_compute(move || {
                render_mermaid(&source, dark, max_width, RASTER_SCALE * target)
            })
            .await;
            let Some(image) = rendered else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }
                this.image = image;
                this.committed_zoom = target;
                cx.notify();
            });
        })
        .detach();
    }

    fn set_zoom(&mut self, next: f32, cx: &mut Context<Self>) {
        self.zoom = next.clamp(0.2, 8.0);
        self.epoch = self.epoch.wrapping_add(1);
        self.schedule_sharpen(cx);
        cx.notify();
    }

    fn reset_view(&mut self, cx: &mut Context<Self>) {
        self.zoom = 1.0;
        self.pan = (0.0, 0.0);
        self.drag = None;
        self.epoch = self.epoch.wrapping_add(1);
        self.schedule_sharpen(cx);
        cx.notify();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = self.colors;
        let zoom_pct = format!("{}%", (self.zoom * 100.0).round() as i32);

        div()
            .id("mermaid-preview-toolbar")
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
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("mermaid-preview-zoom-out")
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(radius::CONTROL))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(colors.hover_bg))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_zoom(this.zoom / 1.25, cx);
                    }))
                    .child(ui_icon(UiIcon::ZoomOut, icon::MD, colors.fg)),
            )
            .child(
                div()
                    .id("mermaid-preview-zoom-100")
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
                        this.reset_view(cx);
                    }))
                    .child(zoom_pct),
            )
            .child(
                div()
                    .id("mermaid-preview-zoom-in")
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(radius::CONTROL))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(colors.hover_bg))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_zoom(this.zoom * 1.25, cx);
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
                    .id("mermaid-preview-reset")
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
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reset_view(cx);
                    }))
                    .child(ui_icon(UiIcon::Reset, icon::MD, colors.fg))
                    .child("复位"),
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
                    .child("Mermaid 矢量图"),
            )
    }
}

impl Render for MermaidPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let img_w = (self.image.width * self.zoom).max(24.0);
        let img_h = (self.image.height * self.zoom).max(24.0);
        let dragging = self.drag.is_some();
        div()
            .id("mermaid-preview")
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(self.colors.bg)
            .cursor(if dragging {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        cx.stop_propagation();
                        window.remove_window();
                    }
                    "+" | "=" => {
                        cx.stop_propagation();
                        this.set_zoom(this.zoom * 1.25, cx);
                    }
                    "-" | "_" => {
                        cx.stop_propagation();
                        this.set_zoom(this.zoom / 1.25, cx);
                    }
                    "0" | "1" => {
                        cx.stop_propagation();
                        this.reset_view(cx);
                    }
                    _ => {}
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle);
                    if event.click_count >= 2 {
                        this.reset_view(cx);
                        return;
                    }
                    this.drag = Some((event.position, this.pan));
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
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| {
                cx.stop_propagation();
                let delta = match event.delta {
                    ScrollDelta::Pixels(p) => f32::from(p.y),
                    ScrollDelta::Lines(p) => p.y * 24.0,
                };
                if delta.abs() < 0.01 {
                    return;
                }
                this.set_zoom(this.zoom * (1.0 + delta * 0.0015), cx);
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
                    .child(
                        div()
                            .relative()
                            .left(px(self.pan.0))
                            .top(px(self.pan.1))
                            .child(
                                gpui::img(self.image.image.clone())
                                    .w(px(img_w))
                                    .h(px(img_h)),
                            ),
                    ),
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

/// 打开一个独立窗口展示图表；尺寸按图表自然大小并留出边距。
///
/// `committed_zoom` 是位图当前的栅格化倍数，窗口用它决定重栅格化的起点。
pub fn open(
    source: String,
    initial: Arc<MermaidImage>,
    dark: bool,
    max_width: f32,
    committed_zoom: f32,
    colors: PreviewColors,
    cx: &mut App,
) -> anyhow::Result<()> {
    let window_w = (initial.width + 96.0).clamp(480.0, 1400.0);
    let window_h = (initial.height + 128.0).clamp(360.0, 1000.0);
    let bounds = Bounds::centered(None, size(px(window_w), px(window_h)), cx);
    let handle = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Mermaid 预览".into()),
                appears_transparent: false,
                ..Default::default()
            }),
            ..Default::default()
        },
        move |window, cx| {
            window.set_rem_size(crate::ui_scale::rem_size());
            cx.new(move |cx| MermaidPreview {
                source,
                dark,
                max_width,
                image: initial,
                zoom: 1.0,
                committed_zoom: committed_zoom.clamp(0.2, 8.0),
                epoch: 0,
                pan: (0.0, 0.0),
                drag: None,
                colors,
                focus_handle: cx.focus_handle(),
            })
        },
    )?;
    let _ = handle.update(cx, |view, window, cx| {
        window.focus(&view.focus_handle(cx));
    });
    Ok(())
}
