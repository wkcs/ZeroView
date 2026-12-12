//! Mermaid 图表的独立预览窗口。
//!
//! 卡片头部的「弹出」按钮把图表连同源码交给新窗口：窗口尺寸按图表自然大小
//! 留边，滚轮缩放、按住拖动平移；放大停下后按最终倍数重栅格化，避免发糊。

use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    App, Bounds, Context, CursorStyle, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    Point, Render, ScrollDelta, ScrollWheelEvent, Timer, TitlebarOptions, Window, WindowBounds,
    WindowOptions, div, px, size,
};

use crate::mermaid::{MermaidImage, RASTER_SCALE, render_mermaid};

/// 预览窗口用到的主题色。
#[derive(Clone, Copy)]
pub struct PreviewColors {
    pub bg: Hsla,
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
}

impl Render for MermaidPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let img_w = (self.image.width * self.zoom).max(24.0);
        let img_h = (self.image.height * self.zoom).max(24.0);
        let dragging = self.drag.is_some();
        div()
            .id("mermaid-preview")
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(self.colors.bg)
            .cursor(if dragging {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    // 双击回到 1:1 并居中；若当前位图密度与 1.0 不一致则同步触发重栅格化，避免缩小后复位发糊。
                    if event.click_count >= 2 {
                        this.zoom = 1.0;
                        this.pan = (0.0, 0.0);
                        this.drag = None;
                        this.epoch = this.epoch.wrapping_add(1);
                        this.schedule_sharpen(cx);
                        cx.notify();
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
            // 松手时指针已离开窗口也要复位，否则光标会一直停在“抓住”。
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
                // 与编辑器里一致：向上滚放大、向下滚缩小；重栅格化交给防抖。
                this.zoom = (this.zoom * (1.0 + delta * 0.0015)).clamp(0.2, 8.0);
                this.epoch = this.epoch.wrapping_add(1);
                this.schedule_sharpen(cx);
                cx.notify();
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
    let window_w = (initial.width + 96.0).clamp(420.0, 1400.0);
    let window_h = (initial.height + 96.0).clamp(320.0, 1000.0);
    let bounds = Bounds::centered(None, size(px(window_w), px(window_h)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Mermaid 预览".into()),
                appears_transparent: false,
                ..Default::default()
            }),
            ..Default::default()
        },
        move |_window, cx| {
            cx.new(move |_| MermaidPreview {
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
            })
        },
    )?;
    Ok(())
}
