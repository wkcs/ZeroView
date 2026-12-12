//! 围栏代码块、行号列虚拟化、语言标签选择器与 Mermaid 交互卡片渲染。

use super::super::live_line::{LiveLineElement, LiveLineSpec};
use super::super::state::RenderPendingJobs;
use super::super::{
    EditorEvent, MarkdownEditor, compute_code_gutter_width, compute_inner_row_window,
    link_modifier_held,
};
use super::BlockRenderCtx;
use crate::icons::{UiIcon, ui_icon};
use crate::io_pool::run_compute;
use crate::mermaid::{MermaidCacheState, RASTER_SCALE, lookup_cached_mermaid, render_mermaid};
use crate::mermaid_window::{PreviewColors, open as open_mermaid_window};
use crate::syntax::SyntaxEngine;
use crate::theme_ext::RgbaExt;
use gpui::{
    ClipboardItem, Context, CursorStyle, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    Pixels, Point, ScrollDelta, ScrollWheelEvent, SharedString, Timer, Window, div, prelude::*, px,
    relative,
};
use std::ops::Range;
use std::time::Duration;

/// 单个围栏代码块超过该行数时启用块内可视区虚拟化，仅渲染视口附近行。
const CODE_BLOCK_VIRTUAL_THRESHOLD: usize = 120;
/// 单个围栏代码块超过该行数时跳过全块语法高亮，避免数万行日志块撑爆计算池与缓存。
const MAX_HIGHLIGHT_BLOCK_LINES: usize = 2000;
/// Mermaid 交互卡片允许的最小与最大缩放倍数。
const MERMAID_MIN_ZOOM: f32 = 0.3;
const MERMAID_MAX_ZOOM: f32 = 4.0;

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

impl MermaidView {
    /// 将 Mermaid 缩放倍数夹逼至 `[0.3, 4.0]` 安全区间。
    pub(in crate::editor_view) fn clamp_zoom(zoom: f32) -> f32 {
        zoom.clamp(MERMAID_MIN_ZOOM, MERMAID_MAX_ZOOM)
    }

    /// 返回夹逼后的实时缩放倍数。
    pub(in crate::editor_view) fn clamped_zoom(&self) -> f32 {
        Self::clamp_zoom(self.zoom)
    }

    /// 返回夹逼后的已提交栅格化缩放倍数。
    pub(in crate::editor_view) fn clamped_committed_zoom(&self) -> f32 {
        Self::clamp_zoom(self.committed_zoom)
    }
}

/// 拖动 Mermaid 图表的起点：指针起点 + 当时的平移量。
#[derive(Clone, Copy, Debug)]
pub(in crate::editor_view) struct MermaidPan {
    pub(in crate::editor_view) block_ix: usize,
    pub(in crate::editor_view) origin: Point<Pixels>,
    pub(in crate::editor_view) start: (f32, f32),
}

impl MermaidPan {
    /// 判断当前平移拖拽状态是否属于指定代码块。
    pub(in crate::editor_view) fn is_for_block(&self, block_ix: usize) -> bool {
        self.block_ix == block_ix
    }
}

/// Mermaid 滚轮停止后后台重栅格化任务参数包。
struct MermaidSharpenReq {
    block_ix: usize,
    epoch: u64,
    source: String,
    dark: bool,
    max_width: f32,
    zoom: f32,
}

impl MarkdownEditor {
    /// 渲染围栏代码块（含语言标签选择器、行号列虚拟化与 Mermaid 交互卡片/独立窗口）。
    pub(super) fn render_code_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        lang: Option<&str>,
        code_range: &Range<usize>,
        closed: bool,
        pending: &mut RenderPendingJobs,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let block_ix = ctx.block_ix;
        let block = ctx.block;
        let base_sz = ctx.base_sz;
        let mono_font = &ctx.mono_font;
        let text_primary = ctx.text_primary;

        let start_line = block.line_range.start;
        let end_line = block.line_range.end;
        let inner_start = start_line + 1;
        let inner_end = if closed && end_line > inner_start {
            end_line - 1
        } else {
            end_line
        };

        let doc_cursor_line = self.doc.cursor_line();
        let show_fences = self.active_source_block == Some(block_ix)
            || (ctx.is_active
                && (doc_cursor_line == start_line
                    || (closed && end_line > inner_start && doc_cursor_line == end_line - 1)));

        // ```mermaid 围栏：非源码状态下只从缓存读取图表，未命中时派发到后台计算池。
        let is_mermaid = lang.is_some_and(|l| l.trim().eq_ignore_ascii_case("mermaid"));
        // 图表可用的内容宽度，缩放时位图密度按它来算。
        let mermaid_max_w = (ctx.max_content_w - 48.0).max(160.0);
        let mut mermaid_pending = false;
        let mut mermaid_error: Option<std::sync::Arc<str>> = None;
        let (mermaid, mermaid_view, committed_mermaid_zoom) = if is_mermaid && !show_fences {
            let source = self.doc.buffer.slice_string(code_range.clone());
            let view = self
                .mermaid
                .views
                .get(&block_ix)
                .copied()
                .unwrap_or_default();
            // 位图密度跟着「已提交」的缩放走：滚轮期间只拉伸不重栅格化，停下后才追一次。
            let committed = view.clamped_committed_zoom();
            let diagram = match lookup_cached_mermaid(
                &source,
                self.theme.is_dark,
                mermaid_max_w,
                RASTER_SCALE * committed,
            ) {
                MermaidCacheState::Hit(diagram) => Some(diagram),
                MermaidCacheState::Pending(job) => {
                    pending.mermaid.push(job);
                    mermaid_pending = true;
                    None
                }
                MermaidCacheState::Failed(reason) => {
                    if !reason.is_empty() {
                        mermaid_error = Some(reason);
                    }
                    None
                }
            };
            (diagram, view, committed)
        } else {
            (None, MermaidView::default(), 1.0)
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
                lang,
                &code_refs,
                &self.theme.colors.syntax_theme,
            ) {
                Ok(hl) => Some(hl),
                Err(job) => {
                    pending.highlights.push(*job);
                    None
                }
            }
        } else {
            None
        };

        let copy_range = code_range.clone();
        let current_lang = lang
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
                                let committed = committed_mermaid_zoom;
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
                                        let colors = PreviewColors {
                                            bg: this.theme.colors.editor_bg.gpui(),
                                        };
                                        if open_mermaid_window(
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
                                            cx.emit(EditorEvent::Notify("无法打开预览窗口".into()));
                                        }
                                    },
                                ))
                                .child(self.card_tool_button(
                                    ("mermaid-reset", block_ix),
                                    UiIcon::Reset,
                                    cx,
                                    move |this, _, cx| {
                                        let source =
                                            this.doc.buffer.slice_string(range_reset.clone());
                                        this.queue_mermaid_zoom(
                                            block_ix, 1.0, cx, source, max_width,
                                        );
                                        let view = this.mermaid.views.entry(block_ix).or_default();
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
                                            .mermaid
                                            .views
                                            .get(&block_ix)
                                            .map(|v| v.zoom)
                                            .unwrap_or(1.0);
                                        let source =
                                            this.doc.buffer.slice_string(range_zoom_out.clone());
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
                                            .mermaid
                                            .views
                                            .get(&block_ix)
                                            .map(|v| v.zoom)
                                            .unwrap_or(1.0);
                                        let source =
                                            this.doc.buffer.slice_string(range_zoom_in.clone());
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
                                    cx.write_to_clipboard(ClipboardItem::new_string(code_to_copy));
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
            let view = mermaid_view;
            let zoom = view.clamped_zoom();
            let img_w = (diagram.width * zoom).max(24.0);
            let img_h = (diagram.height * zoom).max(24.0);
            // 视口高度固定为图表自然高度：缩放时卡片边框不跟着动。
            let viewport_h = diagram.height.max(80.0);
            // 点中图表后滚轮才接管，点其他区域立即交还页面。
            let active = self.mermaid.active == Some(block_ix);
            let panning = self.mermaid.pan.is_some_and(|p| p.is_for_block(block_ix));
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
                        // Shift+点击放行给主编辑器扩选，不劫持为 Mermaid 图表平移。
                        if event.modifiers.shift {
                            return;
                        }
                        cx.stop_propagation();
                        this.clear_block_hover_state();
                        // Cmd/Ctrl + 点击：回到围栏源码编辑。
                        if link_modifier_held(&event.modifiers) {
                            window.focus(&this.focus_handle);
                            this.doc.set_cursor(src_start, false);
                            this.active_source_block = Some(block_ix);
                            this.mermaid.active = None;
                            cx.notify();
                            return;
                        }
                        // 点中图表：滚轮从这里开始作用在图表上。
                        this.mermaid.active = Some(block_ix);
                        let view = this
                            .mermaid
                            .views
                            .get(&block_ix)
                            .copied()
                            .unwrap_or_default();
                        this.mermaid.pan = Some(MermaidPan {
                            block_ix,
                            origin: event.position,
                            start: (view.pan_x, view.pan_y),
                        });
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                    let Some(pan) = this.mermaid.pan else {
                        return;
                    };
                    if !pan.is_for_block(block_ix) {
                        return;
                    }
                    let dx = f32::from(event.position.x - pan.origin.x);
                    let dy = f32::from(event.position.y - pan.origin.y);
                    let view = this.mermaid.views.entry(block_ix).or_default();
                    view.pan_x = pan.start.0 + dx;
                    view.pan_y = pan.start.1 + dy;
                    cx.notify();
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if this.mermaid.pan.is_some_and(|p| p.is_for_block(block_ix)) {
                            this.mermaid.pan = None;
                            cx.notify();
                        }
                    }),
                )
                // 只有点中图表后滚轮才缩放它，否则继续滚动文档。
                .when(active, |d| {
                    let zoom_range = code_range.clone();
                    d.on_scroll_wheel(cx.listener(move |this, event: &ScrollWheelEvent, _, cx| {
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
                            .mermaid
                            .views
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
                    }))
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
                                .child(gpui::img(diagram.image.clone()).w(px(img_w)).h(px(img_h))),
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
                })
                .child(self.block_selection_probe(start_line, block.range.clone(), 4.0, true));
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
                    .relative()
                    .w_full()
                    .py_5()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(self.theme.colors.text_muted.gpui())
                    .child("正在渲染 Mermaid 图表...")
                    .child(self.block_selection_probe(start_line, block.range.clone(), 4.0, true)),
            );
        } else if show_fences {
            body = body.child(wrap_code_line(
                None,
                self.make_live_line(
                    LiveLineSpec::raw(
                        start_line,
                        mono_font.clone(),
                        base_sz * 0.86,
                        self.theme.colors.syntax_marker.gpui(),
                    ),
                    cx,
                ),
            ));
        }

        if mermaid.is_none() && !mermaid_pending {
            if let Some(ref reason) = mermaid_error {
                body = body.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .mb_2()
                        .px_2p5()
                        .py_1p5()
                        .rounded(px(4.0))
                        .bg(self.theme.colors.danger.gpui_alpha(22))
                        .border_1()
                        .border_color(self.theme.colors.danger.gpui_alpha(84))
                        .text_xs()
                        .text_color(self.theme.colors.danger.gpui())
                        .child(format!("Mermaid 渲染失败：{reason}")),
                );
            }
            if inner_start >= inner_end && !show_fences {
                let placeholder = Some(SharedString::from(" "));
                body = body.child(wrap_code_line(
                    None,
                    self.make_live_line(
                        LiveLineSpec::raw(start_line, mono_font.clone(), code_sz, text_primary)
                            .with_placeholder(placeholder),
                        cx,
                    ),
                ));
            } else if inner_line_count > CODE_BLOCK_VIRTUAL_THRESHOLD {
                // 超巨型围栏代码块块内虚拟化：按视口裁剪仅构建可见行元素，上下以精确高度占位。
                let code_row_h = (code_sz * self.config.line_height + 1.0).max(16.0);
                let scrolled = (-f32::from(self.viewport.scroll_handle.offset().y)).max(0.0);
                let vp_h = f32::from(self.viewport.scroll_handle.bounds().size.height);
                let block_top = self.viewport.vlayout.borrow().top_of(block_ix);
                let pin_rel = (doc_cursor_line >= inner_start && doc_cursor_line < inner_end)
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
                        self.make_live_line(
                            LiveLineSpec::raw(li, mono_font.clone(), code_sz, text_primary)
                                .with_code_hl(hl),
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
                        self.make_live_line(
                            LiveLineSpec::raw(li, mono_font.clone(), code_sz, text_primary)
                                .with_code_hl(hl),
                            cx,
                        ),
                    ));
                }
            }
        }

        if show_fences && closed && end_line > inner_start {
            body = body.child(wrap_code_line(
                None,
                self.make_live_line(
                    LiveLineSpec::raw(
                        end_line - 1,
                        mono_font.clone(),
                        base_sz * 0.86,
                        self.theme.colors.syntax_marker.gpui(),
                    ),
                    cx,
                ),
            ));
        }

        card = card.child(body);
        card.into_any_element()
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
        let view = self.mermaid.views.entry(block_ix).or_default();
        view.zoom = MermaidView::clamp_zoom(zoom);
        view.render_epoch = view.render_epoch.wrapping_add(1);
        let epoch = view.render_epoch;
        let clamped_zoom = view.zoom;
        Self::schedule_mermaid_sharpen(
            cx,
            MermaidSharpenReq {
                block_ix,
                epoch,
                source,
                dark: self.theme.is_dark,
                max_width,
                zoom: clamped_zoom,
            },
        );
        cx.notify();
    }

    /// 滚轮停下（180ms 无新事件）后，按最终倍数重栅格化一次。
    ///
    /// 滚轮期间只对已有位图做拉伸；停手后的重算丢到后台线程，算完写进 mermaid 的
    /// 位图缓存，主线程下一帧直接命中——resvg 不会阻塞渲染，缩放不会一卡一卡。
    /// 代钩保证只有最后一次缩放会触发重算。
    fn schedule_mermaid_sharpen(cx: &Context<Self>, req: MermaidSharpenReq) {
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_millis(180)).await;
            let still_wanted = this
                .update(cx, |this, _| {
                    this.mermaid
                        .views
                        .get(&req.block_ix)
                        .is_some_and(|v| v.render_epoch == req.epoch)
                })
                .unwrap_or(false);
            if !still_wanted {
                return;
            }
            // 后台栅格化：切换到专用 CPU 计算池预热 mermaid 缓存，不占用 UI 调度器。
            let source = req.source;
            let dark = req.dark;
            let max_width = req.max_width;
            let zoom = req.zoom;
            let rendered =
                run_compute(move || render_mermaid(&source, dark, max_width, RASTER_SCALE * zoom))
                    .await;
            if rendered.is_none() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                let Some(view) = this.mermaid.views.get_mut(&req.block_ix) else {
                    return;
                };
                if view.render_epoch != req.epoch {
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
}
