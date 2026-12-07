//! 数学块、HTML 块、图片块、行内图片预览带以及图片路径与 URL/Slug 辅助纯函数。

use super::super::live_line::LiveLineSpec;
use super::super::state::RenderPendingJobs;
use super::super::{
    MarkdownEditor, buffer_line_has_inline_image_hint_with_prefix,
    clamp_offset_out_of_hidden_prefix, line_has_inline_image_hint,
};
use super::BlockRenderCtx;
use crate::html_render::{
    DimHint, HtmlRenderer, ImgStyleHints, ShieldsBadgeFallback, compute_html_img_display_size,
    parse_img_style_hints, parse_shields_badge_fallback, render_shields_badge_pill,
};
use crate::icons::{UiIcon, ui_icon};
use crate::image_fast::{
    LocalImageState, RemoteOrDataImageState, fast_local_img, resolve_cached_local_image,
    resolve_cached_remote_or_data_image, retry_remote_image,
};
use crate::math_render::MathElement;
use crate::theme_ext::RgbaExt;
use gpui::{Context, ElementId, IntoElement, MouseButton, Window, div, prelude::*, px};
use std::ops::Range;
use std::path::Path;
use zeroview_core::{HtmlNode, InlineSpanKind, parse_html_nodes, parse_inline_spans};
use zeroview_export::{ImageSourceKind, classify_image_source};

/// 正文行内图片预览带单图最大显示高度（px），超出时同步等比缩宽防止变形。
const MAX_INLINE_STRIP_IMG_HEIGHT: f32 = 240.0;

/// 单行内提取出的行内图片描述（兼容 Markdown `![alt](url)`、嵌套徽章与 HTML `<img ...>`）。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::editor_view) struct InlineImageSpec {
    pub(in crate::editor_view) full_range: Range<usize>,
    pub(in crate::editor_view) url: String,
    pub(in crate::editor_view) alt: String,
    pub(in crate::editor_view) style_hints: ImgStyleHints,
}

impl MarkdownEditor {
    /// 从单行正文（可选跳过隐藏块前缀 `prefix_len`）提取行内图片列表；
    /// 超过 `INLINE_PARSE_MAX_BYTES` 或无图片特征时零堆分配快速返回。
    pub(super) fn extract_line_inline_images(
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
    pub(super) fn render_inline_image_strip(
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
        self.table.clear_editing();
        self.table.clear_drag();
        self.mermaid.clear_interaction();
        self.active_source_block = None;
        window.focus(&self.focus_handle);
        let safe_offset = clamp_offset_out_of_hidden_prefix(&self.doc, jump_offset);
        self.finish_cursor_move(safe_offset, false, true, cx);
    }

    /// 渲染 `$$ ... $$` 数学公式块（激活时展开源码与实时公式预览，非激活时居中渲染公式）。
    pub(super) fn render_math_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        content_range: &Range<usize>,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let block_ix = ctx.block_ix;
        let base_sz = ctx.base_sz;
        let text_primary = ctx.text_primary;
        let expr = self.doc.buffer.slice_string(content_range.clone());
        let trimmed_expr = expr.trim().to_string();

        if ctx.is_active {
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
            for li in ctx.block.line_range.clone() {
                box_el = box_el.child(self.make_live_line(
                    LiveLineSpec::raw(li, ctx.mono_font.clone(), base_sz * 0.9, text_primary),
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
                            text_font: ctx.body_font.clone(),
                            mono_font: ctx.mono_font.clone(),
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
                        text_font: ctx.body_font.clone(),
                        mono_font: ctx.mono_font.clone(),
                        display_mode: true,
                    }
                    .into_any_element()
                })
                .into_any_element()
        }
    }

    /// 渲染原生 HTML 块（支持在渲染视图与 HTML 源码编辑态间切换，并缓存 AST 解析结果）。
    pub(super) fn render_html_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        raw: &str,
        pending: &mut RenderPendingJobs,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let block_ix = ctx.block_ix;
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
            for li in ctx.block.line_range.clone() {
                container = container.child(self.make_live_line(
                    LiveLineSpec::raw(
                        li,
                        ctx.mono_font.clone(),
                        ctx.base_sz * 0.88,
                        ctx.text_primary,
                    ),
                    cx,
                ));
            }
            return container.into_any_element();
        }

        let html_nodes = self.cached_html_nodes(raw);
        let only_comments = html_nodes.iter().all(|n| matches!(n, HtmlNode::Comment));
        if only_comments {
            return div().w_full().h(px(2.0)).into_any_element();
        }

        let rendered = HtmlRenderer::render_block_nodes(
            &html_nodes,
            &self.theme,
            ctx.body_font.clone(),
            ctx.mono_font.clone(),
            ctx.base_sz,
            self.config.line_height,
            ctx.max_content_w,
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
        let start_byte = ctx.block.range.start;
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
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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

    /// 渲染独立图片块（支持本地路径与远程/`data:` 图片、编辑预览、`shields.io` 降级与失败重试）。
    pub(super) fn render_image_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        alt: &str,
        url: &str,
        pending: &mut RenderPendingJobs,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        match classify_image_source(url) {
            ImageSourceKind::Local => self.render_local_image_block(ctx, alt, url, pending, cx),
            ImageSourceKind::RemoteHttp(remote_url) => self.render_remote_image_block(
                ctx,
                alt,
                url,
                Some(remote_url.as_str()),
                pending,
                cx,
            ),
            ImageSourceKind::DataUri(_) => {
                self.render_remote_image_block(ctx, alt, url, None, pending, cx)
            }
        }
    }

    /// 渲染本地图片块（处理就绪、加载中、缺失与光标激活编辑态）。
    fn render_local_image_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        alt: &str,
        url: &str,
        pending: &mut RenderPendingJobs,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let is_editing = ctx.is_active || self.active_source_block == Some(ctx.block_ix);
        let block_ix = ctx.block_ix;
        let line_idx = ctx.block.line_range.start;
        let base_sz = ctx.base_sz;
        let local_state =
            resolve_cached_local_image(self.doc.path.as_deref(), url, &mut pending.probes);

        if is_editing || matches!(local_state, LocalImageState::Missing) {
            let mut col = div().w_full().min_w_0().my_1().flex().flex_col().gap_1();
            col = col.child(self.make_live_line(
                LiveLineSpec::raw(
                    line_idx,
                    ctx.mono_font.clone(),
                    base_sz * 0.9,
                    self.theme.colors.link.gpui(),
                ),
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
            return col.into_any_element();
        }

        let jump_offset = ctx.block.range.start;
        match local_state {
            LocalImageState::Ready {
                path: local_path,
                size,
            } => {
                let caption = alt.to_string();
                // 图片按真实可用宽度适配，窗口收窄时不会溢出。
                let max_w = ctx.max_content_w - 4.0;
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
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus_image_source_at(jump_offset, window, cx);
                    }))
                    .child(caption)
                    .into_any_element()
            }
            LocalImageState::Missing => div().into_any_element(),
        }
    }

    /// 渲染远程 `http(s)://` 或 `data:` 图片块。
    fn render_remote_image_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        alt: &str,
        url: &str,
        remote_http_url: Option<&str>,
        pending: &mut RenderPendingJobs,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let is_editing = ctx.is_active || self.active_source_block == Some(ctx.block_ix);
        let block_ix = ctx.block_ix;
        let line_idx = ctx.block.line_range.start;
        let base_sz = ctx.base_sz;
        let remote_state = resolve_cached_remote_or_data_image(url, &mut pending.remote_images);

        if is_editing {
            let mut col = div().w_full().min_w_0().my_1().flex().flex_col().gap_1();
            col = col.child(self.make_live_line(
                LiveLineSpec::raw(
                    line_idx,
                    ctx.mono_font.clone(),
                    base_sz * 0.9,
                    self.theme.colors.link.gpui(),
                ),
                cx,
            ));
            if let RemoteOrDataImageState::Ready(render_img, sz) = remote_state {
                let preview_max_w = (base_sz * 26.0).max(80.0);
                let mut img_el = gpui::img(render_img).rounded_md();
                if let Some((w, h)) =
                    fitted_image_box_f32((sz.width, sz.height), preview_max_w, 220.0)
                {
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
            return col.into_any_element();
        }

        let jump_offset = ctx.block.range.start;
        match remote_state {
            RemoteOrDataImageState::Ready(render_img, sz) => {
                let caption = alt.to_string();
                let max_w = (ctx.max_content_w - 4.0).max(80.0);
                let mut img_el = gpui::img(render_img).rounded(px(6.0));
                if let Some((w, h)) = fitted_image_box_f32((sz.width, sz.height), max_w, 460.0) {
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
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
                if let Some(badge) =
                    remote_http_url.and_then(|u| parse_shields_badge_fallback(u, alt))
                {
                    return self.render_image_block_shields_pill(
                        ("img-block-shields-loading", block_ix),
                        jump_offset,
                        &badge,
                        base_sz,
                        cx,
                    );
                }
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
                            .border_color(self.theme.colors.border_subtle.gpui())
                            .text_xs()
                            .text_color(self.theme.colors.text_muted.gpui())
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.focus_image_source_at(jump_offset, window, cx);
                            }))
                            .child(label),
                    )
                    .into_any_element()
            }
            RemoteOrDataImageState::Failed(reason) => {
                if let Some(badge) =
                    remote_http_url.and_then(|u| parse_shields_badge_fallback(u, alt))
                {
                    return self.render_image_block_shields_pill(
                        ("img-block-shields-fallback", block_ix),
                        jump_offset,
                        &badge,
                        base_sz,
                        cx,
                    );
                }
                let retry_url = url.to_string();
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
                            .border_color(self.theme.colors.border_subtle.gpui())
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .text_xs()
                            .text_color(self.theme.colors.text_muted.gpui())
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.focus_image_source_at(jump_offset, window, cx);
                            }))
                            .child(headline)
                            .child(
                                div()
                                    .id(("img-block-retry", block_ix))
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded(px(4.0))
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
                            .child(
                                div()
                                    .id(("img-block-edit-src", block_ix))
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .border_1()
                                    .border_color(self.theme.colors.border.gpui())
                                    .bg(self.theme.colors.editor_bg.gpui())
                                    .text_color(self.theme.colors.text_secondary.gpui())
                                    .cursor_pointer()
                                    .hover(|s| s.bg(self.theme.colors.accent_soft.gpui()))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.focus_image_source_at(jump_offset, window, cx);
                                    }))
                                    .child("编辑源码"),
                            ),
                    )
                    .into_any_element()
            }
        }
    }

    /// 渲染 `shields.io` 徽章在加载过渡或离线降级时的可点击原生胶囊。
    fn render_image_block_shields_pill(
        &self,
        id: (&'static str, usize),
        jump_offset: usize,
        badge: &ShieldsBadgeFallback,
        base_sz: f32,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        div()
            .id(id)
            .w_full()
            .min_w_0()
            .my_2()
            .flex()
            .flex_col()
            .items_center()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus_image_source_at(jump_offset, window, cx);
            }))
            .child(render_shields_badge_pill(badge, &self.theme, base_sz))
            .into_any_element()
    }
}

/// 是否带 URL 协议头（http/https/mailto 等），这类链接直接交给系统打开。
pub(in crate::editor_view) fn has_url_scheme(target: &str) -> bool {
    const SCHEMES: &[&str] = &[
        "http://", "https://", "mailto:", "tel:", "ftp://", "ftps://", "ssh://", "irc://", "news:",
    ];
    let lower = target.to_ascii_lowercase();
    SCHEMES.iter().any(|s| lower.starts_with(s))
}

/// 标题转锚点 slug：小写、空格转连字符、去掉标点（保留 CJK 字母）。
pub(in crate::editor_view) fn heading_slug(text: &str) -> String {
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
pub(in crate::editor_view) fn loose_slug(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            out.extend(ch.to_lowercase());
        }
    }
    out
}

/// 解码 URL 中的 %XX 转义（锚点、file:// 路径都可能带转义）。
pub(in crate::editor_view) fn percent_decode(input: &str) -> String {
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

/// 按图片浮点原始宽高比适配到 `max_w` × `max_h` 的容器（供本地与远程/`data:` 图片复用，纯计算无 I/O）。
pub(in crate::editor_view) fn fitted_image_box_f32(
    intrinsic: (f32, f32),
    max_w: f32,
    max_h: f32,
) -> Option<(f32, f32)> {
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

/// 从单行文本提取全部行内图片（覆盖 Markdown `![alt](url)`、徽章链接 `[![alt](img)](link)`、
/// HTML 自闭合 `<img ... />` 与 HTML5 无斜杠 `<img ...>`），并解析 HTML 尺寸/缩放提示。
pub(in crate::editor_view) fn extract_inline_images_from_line(
    line_text: &str,
    line_start: usize,
) -> Vec<InlineImageSpec> {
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
pub(in crate::editor_view) fn compute_inline_strip_img_size(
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
pub(in crate::editor_view) fn expand_image_save_folder(
    folder: &str,
    doc_path: Option<&Path>,
) -> String {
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
