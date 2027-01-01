//! 数学块、HTML 块、图片块、行内图片预览带以及图片路径与 URL/Slug 辅助纯函数。

use super::super::live_line::LiveLineSpec;
use super::super::state::RenderPendingJobs;
use super::super::viewport::LineLayoutRecord;
use super::super::{
    EditorEvent, MarkdownEditor, buffer_line_has_inline_image_hint_with_prefix,
    clamp_offset_out_of_hidden_prefix, line_has_inline_image_hint,
};
use super::BlockRenderCtx;
use crate::design_tokens::{icon, popover_shadow, radius, surface_hover, text_size};
use crate::html_render::{
    DimHint, HtmlRenderer, HtmlSelectionContext, HtmlTableHScrollContext, HtmlTextLayoutReport,
    ImagePopOutHandler, ImgStyleHints, ShieldsBadgeFallback, compute_html_img_display_size,
    parse_img_style_hints, parse_shields_badge_fallback, render_shields_badge_pill,
};
use crate::icons::{UiIcon, ui_icon};
use crate::image_fast::{
    LocalImageState, PreviewImageSource, RemoteOrDataImageState, fast_local_img,
    format_approx_bytes, is_raw_svg_markup, resolve_cached_inline_svg, resolve_cached_local_image,
    resolve_cached_remote_or_data_image, retry_remote_image, summarize_data_uri,
};
use crate::image_upload::{
    ImageUploadConfig, upload_all_local_images_in_markdown, upload_local_images,
};
use crate::image_window::{ImagePreviewColors, ImagePreviewRequest, open as open_image_window};
use crate::math_render::MathElement;
use crate::theme_ext::{RgbaExt, ScrollAxisExt};
use gpui::{
    Context, ElementId, IntoElement, MouseButton, RenderImage, SharedString, Window, div,
    prelude::*, px,
};
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zeroview_core::{
    CoalesceKind, HtmlNode, InlineSpanKind, extract_image_zoom_percent, parse_html_nodes,
    parse_inline_spans_with_refs, rewrite_image_zoom_markdown,
};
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
    /// 打开独立图片预览窗口（支持滚轮缩放、拖拽平移与矢量 SVG 高清重栅格化）。
    pub(in crate::editor_view) fn open_image_preview_window(
        &self,
        source: PreviewImageSource,
        title: String,
        initial_image: Option<Arc<RenderImage>>,
        initial_size: Option<(f32, f32)>,
        cx: &mut Context<Self>,
    ) {
        let req = ImagePreviewRequest {
            source,
            title,
            initial_image,
            initial_size,
            colors: ImagePreviewColors::from_theme(&self.theme),
        };
        if open_image_window(req, cx).is_err() {
            cx.emit(EditorEvent::Notify("无法打开图片预览窗口".into()));
        }
    }

    /// 供 HTML 块渲染器复用的图片弹出独立窗口回调。
    pub(in crate::editor_view) fn image_popout_handler(
        &self,
        cx: &Context<Self>,
    ) -> ImagePopOutHandler {
        let entity = cx.entity().downgrade();
        std::rc::Rc::new(move |source, title, initial_image, initial_size, app| {
            if let Some(ed) = entity.upgrade() {
                ed.update(app, |this, cx| {
                    this.open_image_preview_window(source, title, initial_image, initial_size, cx);
                });
            }
        })
    }

    /// 将独立图片块（Markdown `![alt](url)` 或单张 HTML `<img ...>`）快捷缩放为目标百分比（单步可撤销）。
    pub(in crate::editor_view) fn set_image_block_zoom(
        &mut self,
        block_range: Range<usize>,
        zoom_percent: u16,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full || block_range.end > self.doc.buffer.len_bytes() {
            return;
        }
        let raw = self.doc.buffer.slice_string(block_range.clone());
        let Some(rewritten) = rewrite_image_zoom_markdown(&raw, Some(zoom_percent)) else {
            return;
        };
        if rewritten == raw {
            return;
        }
        self.commit_active_composition(false, cx);
        let rev_before = self.doc.edit_revision;
        self.doc
            .replace_range(block_range, &rewritten, CoalesceKind::None);
        if self.doc.edit_revision != rev_before {
            cx.emit(EditorEvent::Notify(format!(
                "图片缩放已设为 {zoom_percent}%"
            )));
            self.emit_changed(cx);
        }
    }

    /// 异步上传单张本地图片并就地替换文档中的对应 URL 区间（编辑版本号变化时安全跳过防覆盖）。
    pub(in crate::editor_view) fn upload_single_local_image_at(
        &mut self,
        url_range: Range<usize>,
        local_path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full {
            return;
        }
        let cfg = ImageUploadConfig::from_app_config(&self.config);
        if !cfg.is_configured() {
            cx.emit(EditorEvent::Notify(
                "请先在「偏好设置」中配置图床上传方式".into(),
            ));
            return;
        }
        let expected_rev = self.doc.edit_revision;
        cx.emit(EditorEvent::Notify("正在上传图片至图床…".into()));
        cx.spawn(async move |this, cx| {
            let res =
                crate::io_pool::run_blocking_io(move || upload_local_images(&[local_path], &cfg))
                    .await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(mut urls) if !urls.is_empty() => {
                    let remote_url = urls.remove(0);
                    if this.doc.edit_revision != expected_rev
                        || url_range.end > this.doc.buffer.len_bytes()
                    {
                        cx.emit(EditorEvent::Notify(
                            "图片已上传，但文档期间发生编辑，未自动替换".into(),
                        ));
                        return;
                    }
                    this.doc
                        .replace_range(url_range, &remote_url, CoalesceKind::None);
                    cx.emit(EditorEvent::Notify("图片已上传至图床".into()));
                    this.emit_changed(cx);
                }
                Ok(_) => {
                    cx.emit(EditorEvent::Notify("图床未返回有效图片 URL".into()));
                }
                Err(err) => {
                    cx.emit(EditorEvent::Notify(format!("图片上传失败：{err}")));
                }
            });
        })
        .detach();
    }

    /// 批量上传当前文档内所有本地图片（自动去重），完成后单步可撤销写回文档。
    pub fn upload_all_local_images(&mut self, cx: &mut Context<Self>) {
        if self.doc.is_loading_full {
            cx.emit(EditorEvent::Notify("文档加载中，请稍候再试".into()));
            return;
        }
        let cfg = ImageUploadConfig::from_app_config(&self.config);
        if !cfg.is_configured() {
            cx.emit(EditorEvent::Notify(
                "请先在「偏好设置」中配置图床上传（PicGo/PicList 或自定义 CLI）".into(),
            ));
            return;
        }
        let markdown = self.doc.buffer.text();
        let doc_path = self.doc.path.clone();
        let expected_rev = self.doc.edit_revision;
        cx.emit(EditorEvent::Notify("正在扫描并上传本地图片至图床…".into()));

        cx.spawn(async move |this, cx| {
            let res = crate::io_pool::run_blocking_io(move || {
                upload_all_local_images_in_markdown(&markdown, doc_path.as_deref(), &cfg)
            })
            .await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(outcome) => {
                    if outcome.replaced_refs == 0 {
                        let msg = if outcome.skipped_missing > 0 {
                            format!(
                                "未找到可上传的本地图片（跳过 {} 处缺失文件）",
                                outcome.skipped_missing
                            )
                        } else {
                            "当前文档没有待上传的本地图片".to_string()
                        };
                        cx.emit(EditorEvent::Notify(msg));
                        return;
                    }
                    if this.doc.edit_revision != expected_rev {
                        cx.emit(EditorEvent::Notify(
                            "上传已完成，但文档期间已被修改，已取消自动覆写以防丢改动".into(),
                        ));
                        return;
                    }
                    let full_len = this.doc.buffer.len_bytes();
                    this.doc.replace_range(
                        0..full_len,
                        &outcome.updated_markdown,
                        CoalesceKind::None,
                    );
                    let mut msg = format!(
                        "已上传 {} 张本地图片（替换 {} 处引用）",
                        outcome.uploaded_count, outcome.replaced_refs
                    );
                    if outcome.skipped_missing > 0 {
                        msg.push_str(&format!("，跳过 {} 处缺失文件", outcome.skipped_missing));
                    }
                    cx.emit(EditorEvent::Notify(msg));
                    this.emit_changed(cx);
                }
                Err(err) => {
                    cx.emit(EditorEvent::Notify(format!("批量上传图床失败：{err}")));
                }
            });
        })
        .detach();
    }

    /// 构造独立图片/单图 HTML 的悬浮快捷缩放按钮条（`25% / 50% / 75% / 100%`）。
    fn render_image_zoom_presets(
        &self,
        id_prefix: &'static str,
        id_ix: usize,
        block_range: Range<usize>,
        active_zoom: Option<u16>,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let pill_fg = self.theme.colors.text_secondary.gpui();
        let accent = self.theme.colors.accent.gpui();
        let accent_soft = self.theme.colors.accent_soft.gpui();
        let pill_hover = surface_hover(&self.theme);
        let mut row = div().flex().flex_row().items_center().gap(px(2.0));
        for pct in [25u16, 50, 75, 100] {
            let is_active = active_zoom.unwrap_or(100) == pct;
            let r = block_range.clone();
            let btn_id = ElementId::Name(format!("{id_prefix}-zm-{id_ix}-{pct}").into());
            row = row.child(
                div()
                    .id(btn_id)
                    .px(px(6.0))
                    .h(px(24.0))
                    .rounded(px(radius::KEYCAP))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(text_size::MICRO))
                    .text_color(if is_active { accent } else { pill_fg })
                    .when(is_active, |d| d.bg(accent_soft))
                    .cursor_pointer()
                    .hover(move |s| s.bg(pill_hover).text_color(accent))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.set_image_block_zoom(r.clone(), pct, cx);
                    }))
                    .child(format!("{pct}%")),
            );
        }
        row.into_any_element()
    }

    /// 为独立图片块或行内缩略图构造右上角悬浮操作条（可选快捷缩放 + 可选图床上传 + 弹出独立窗口 + 可选跳转源码）。
    #[allow(clippy::too_many_arguments)]
    fn render_image_hover_toolbar(
        &self,
        id_prefix: &'static str,
        id_ix: usize,
        group_name: SharedString,
        source: PreviewImageSource,
        title: String,
        initial_image: Option<Arc<RenderImage>>,
        initial_size: Option<(f32, f32)>,
        jump_offset: Option<usize>,
        zoom_range: Option<Range<usize>>,
        upload_local: Option<(Range<usize>, PathBuf)>,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let pill_bg = self.theme.colors.popup_bg.with_alpha(240).gpui();
        let pill_border = self.theme.colors.border.gpui();
        let pill_fg = self.theme.colors.text_secondary.gpui();
        let pill_hover = surface_hover(&self.theme);

        let pop_id = ElementId::Name(format!("{id_prefix}-pop-{id_ix}").into());
        let src_id = ElementId::Name(format!("{id_prefix}-src-{id_ix}").into());
        let up_id = ElementId::Name(format!("{id_prefix}-up-{id_ix}").into());
        let upload_ready = ImageUploadConfig::from_app_config(&self.config).is_configured();

        div()
            .absolute()
            .top(px(8.0))
            .right(px(8.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .p(px(4.0))
            .rounded(px(radius::BUTTON))
            .bg(pill_bg)
            .border_1()
            .border_color(pill_border)
            .shadow(popover_shadow(&self.theme))
            .opacity(0.0)
            .group_hover(group_name, |s| s.opacity(1.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when_some(zoom_range, |d, zr| {
                d.child(self.render_image_zoom_presets(id_prefix, id_ix, zr, Some(100), cx))
                    .child(
                        div().w(px(1.0)).h(px(12.0)).mx(px(2.0)).bg(self
                            .theme
                            .colors
                            .border_subtle
                            .gpui()),
                    )
            })
            .when_some(
                upload_local.filter(|_| upload_ready),
                |d, (url_range, local_path)| {
                    d.child(
                        div()
                            .id(up_id)
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(px(radius::KEYCAP))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(pill_hover))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.upload_single_local_image_at(
                                    url_range.clone(),
                                    local_path.clone(),
                                    cx,
                                );
                            }))
                            .child(ui_icon(UiIcon::Cloud, icon::MD, pill_fg)),
                    )
                },
            )
            .child(
                div()
                    .id(pop_id)
                    .w(px(24.0))
                    .h(px(24.0))
                    .rounded(px(radius::KEYCAP))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(pill_hover))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_image_preview_window(
                            source.clone(),
                            title.clone(),
                            initial_image.clone(),
                            initial_size,
                            cx,
                        );
                    }))
                    .child(ui_icon(UiIcon::PopOut, icon::MD, pill_fg)),
            )
            .when_some(jump_offset, |d, offset| {
                d.child(
                    div()
                        .id(src_id)
                        .w(px(24.0))
                        .h(px(24.0))
                        .rounded(px(radius::KEYCAP))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(pill_hover))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus_image_source_at(offset, window, cx);
                        }))
                        .child(ui_icon(UiIcon::SourceCode, icon::MD, pill_fg)),
                )
            })
            .into_any_element()
    }

    /// 从单行正文（可选跳过隐藏块前缀 `prefix_len`）提取行内图片列表；
    /// 自动解析文档级引用式图片定义、大体积 Base64 图片及内联 `<svg>`/`<object>`/`<embed>`。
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
        let link_defs = (!self.doc.link_defs.is_empty()).then_some(&self.doc.link_defs);
        if line_text.is_char_boundary(rel) {
            extract_inline_images_from_line_with_refs(
                &line_text[rel..],
                line_start + rel,
                link_defs,
            )
        } else {
            extract_inline_images_from_line_with_refs(&line_text, line_start, link_defs)
        }
    }

    /// 渲染可编辑正文块（段落/列表项/引用）下方的行内图片并排预览带。
    /// 支持本地图、远程 `http(s)://`、`data:` Base64 图、内联 `<svg>` 及 `shields.io` 胶囊；
    /// 点击已就绪预览图打开独立缩放/拖动窗口，`Ctrl/Cmd + 点击` 或点击悬浮「源码」按钮聚焦回图片源码。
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

            struct ReadyInlinePreview {
                source: PreviewImageSource,
                title: String,
                initial_image: Option<Arc<RenderImage>>,
                initial_size: Option<(f32, f32)>,
                display_size: (f32, f32),
            }
            let mut ready_preview: Option<ReadyInlinePreview> = None;

            let inner: gpui::AnyElement = if is_raw_svg_markup(&spec.url) {
                match resolve_cached_inline_svg(&spec.url, &mut pending.remote_images) {
                    RemoteOrDataImageState::Ready(render_img, sz) => {
                        let (w, h) = compute_inline_strip_img_size(
                            (sz.width, sz.height),
                            &spec.style_hints,
                            safe_max_w,
                        );
                        let title = if spec.alt.is_empty() {
                            "SVG 矢量图".to_string()
                        } else {
                            spec.alt.clone()
                        };
                        ready_preview = Some(ReadyInlinePreview {
                            source: PreviewImageSource::InlineSvg(Arc::from(spec.url.as_str())),
                            title,
                            initial_image: Some(render_img.clone()),
                            initial_size: Some((sz.width, sz.height)),
                            display_size: (w, h),
                        });
                        gpui::img(render_img)
                            .id(ElementId::Name(
                                format!("zv-inline-svg-{block_ix}-{img_ix}").into(),
                            ))
                            .w(px(w))
                            .h(px(h))
                            .rounded(px(4.0))
                            .into_any_element()
                    }
                    RemoteOrDataImageState::Loading => make_chip("正在渲染 SVG…".to_string()),
                    RemoteOrDataImageState::Failed(reason) => {
                        make_chip(format!("SVG 渲染失败：{reason}"))
                    }
                }
            } else {
                match classify_image_source(&spec.url) {
                    ImageSourceKind::Local => {
                        match resolve_cached_local_image(
                            self.doc.path.as_deref(),
                            &spec.url,
                            &mut pending.probes,
                        ) {
                            LocalImageState::Ready { path, size } => {
                                let title = if !spec.alt.is_empty() {
                                    spec.alt.clone()
                                } else {
                                    path.file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or(&spec.url)
                                        .to_string()
                                };
                                let init_sz = size
                                    .filter(|(w, h)| *w > 0 && *h > 0)
                                    .map(|(w, h)| (w as f32, h as f32));
                                if let Some((iw, ih)) = size.filter(|(w, h)| *w > 0 && *h > 0) {
                                    let (w, h) = compute_inline_strip_img_size(
                                        (iw as f32, ih as f32),
                                        &spec.style_hints,
                                        safe_max_w,
                                    );
                                    ready_preview = Some(ReadyInlinePreview {
                                        source: PreviewImageSource::LocalPath(path.clone()),
                                        title,
                                        initial_image: None,
                                        initial_size: init_sz,
                                        display_size: (w, h),
                                    });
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
                                    let mut img_el = fast_local_img(path.clone()).rounded(px(4.0));
                                    let est_sz =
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
                                                (w, h)
                                            }
                                            (Some(wd), None) => {
                                                let w =
                                                    (resolve_dim(wd) * zoom).clamp(1.0, eff_max_w);
                                                img_el = img_el
                                                    .w(px(w))
                                                    .max_h(px(MAX_INLINE_STRIP_IMG_HEIGHT));
                                                (w, w * 0.65)
                                            }
                                            (None, Some(hd)) => {
                                                let h = (resolve_dim(hd) * zoom)
                                                    .clamp(1.0, MAX_INLINE_STRIP_IMG_HEIGHT);
                                                img_el = img_el.h(px(h)).max_w(px(eff_max_w));
                                                (h * 1.4, h)
                                            }
                                            (None, None) => {
                                                img_el = img_el
                                                    .max_w(px(eff_max_w))
                                                    .max_h(px(MAX_INLINE_STRIP_IMG_HEIGHT));
                                                (eff_max_w.min(180.0), 120.0)
                                            }
                                        };
                                    ready_preview = Some(ReadyInlinePreview {
                                        source: PreviewImageSource::LocalPath(path),
                                        title,
                                        initial_image: None,
                                        initial_size: None,
                                        display_size: est_sz,
                                    });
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
                    source_kind
                    @ (ImageSourceKind::RemoteHttp(_) | ImageSourceKind::DataUri(_)) => {
                        let remote_http_url = match &source_kind {
                            ImageSourceKind::RemoteHttp(u) => Some(u.as_str()),
                            _ => None,
                        };
                        match resolve_cached_remote_or_data_image(
                            &spec.url,
                            &mut pending.remote_images,
                        ) {
                            RemoteOrDataImageState::Ready(render_img, sz) => {
                                let (w, h) = compute_inline_strip_img_size(
                                    (sz.width, sz.height),
                                    &spec.style_hints,
                                    safe_max_w,
                                );
                                let preview_src = match &source_kind {
                                    ImageSourceKind::RemoteHttp(u) => {
                                        PreviewImageSource::RemoteHttp(Arc::from(u.as_str()))
                                    }
                                    ImageSourceKind::DataUri(_) => {
                                        PreviewImageSource::DataUri(Arc::from(spec.url.as_str()))
                                    }
                                    ImageSourceKind::Local => unreachable!(),
                                };
                                let title = if !spec.alt.is_empty() {
                                    spec.alt.clone()
                                } else if let Some(u) = remote_http_url {
                                    u.to_string()
                                } else {
                                    summarize_data_uri(&spec.url)
                                        .map(|s| format!("Base64 {}", s.format_label))
                                        .unwrap_or_else(|| "Base64 图片".to_string())
                                };
                                ready_preview = Some(ReadyInlinePreview {
                                    source: preview_src,
                                    title,
                                    initial_image: Some(render_img.clone()),
                                    initial_size: Some((sz.width, sz.height)),
                                    display_size: (w, h),
                                });
                                gpui::img(render_img)
                                    .id(ElementId::Name(
                                        format!("zv-inline-img-{block_ix}-{img_ix}").into(),
                                    ))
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
                                                .hover(|s| {
                                                    s.bg(self.theme.colors.accent_soft.gpui())
                                                })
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
                }
            };

            if let Some(preview) = ready_preview {
                let group_name: SharedString = format!("inline-img-grp-{block_ix}-{img_ix}").into();
                let show_toolbar = preview.display_size.0 >= 28.0 && preview.display_size.1 >= 24.0;
                let toolbar_jump = (preview.display_size.0 >= 62.0).then_some(jump_offset);
                let toolbar = show_toolbar.then(|| {
                    self.render_image_hover_toolbar(
                        "inline-strip",
                        (block_ix << 8) ^ img_ix,
                        group_name.clone(),
                        preview.source,
                        preview.title,
                        preview.initial_image,
                        preview.initial_size,
                        toolbar_jump,
                        None,
                        None,
                        cx,
                    )
                });
                strip = strip.child(
                    div()
                        .id(item_id)
                        .group(group_name)
                        .relative()
                        .max_w_full()
                        .min_w_0()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                            if this.should_ignore_block_click(ev) {
                                return;
                            }
                            this.focus_image_source_at(jump_offset, window, cx);
                        }))
                        .child(inner)
                        .when_some(toolbar, |d, tb| d.child(tb)),
                );
            } else {
                strip = strip.child(
                    div()
                        .id(item_id)
                        .max_w_full()
                        .min_w_0()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                            if this.should_ignore_block_click(ev) {
                                return;
                            }
                            this.focus_image_source_at(jump_offset, window, cx);
                        }))
                        .child(inner),
                );
            }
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
                        .restrict_scroll_to_axis()
                        .flex()
                        .flex_row()
                        .items_center()
                        .child(div().mx_auto().flex_shrink_0().child(MathElement {
                            expr: trimmed_expr,
                            font_size: base_sz * 1.18,
                            color: text_primary,
                            text_font: ctx.body_font.clone(),
                            mono_font: ctx.mono_font.clone(),
                            display_mode: true,
                        })),
                );
            }
            box_el.into_any_element()
        } else {
            let jump_offset = content_range.start;
            let block_range = ctx.block.range.clone();
            let line_idx = ctx.block.line_range.start;
            div()
                .id(("math-block", block_ix))
                .relative()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .my_2()
                .py_3()
                .px_4()
                .rounded(px(6.0))
                .hover(|s| s.bg(self.theme.colors.code_bg.gpui()))
                .overflow_x_scroll()
                .restrict_scroll_to_axis()
                .flex()
                .flex_row()
                .items_center()
                .cursor_pointer()
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    if this.should_ignore_block_click(ev) {
                        return;
                    }
                    window.focus(&this.focus_handle);
                    this.doc.set_cursor(jump_offset, false);
                    cx.notify();
                }))
                .child(if trimmed_expr.is_empty() {
                    div()
                        .mx_auto()
                        .text_center()
                        .text_size(px(base_sz * 1.0))
                        .text_color(self.theme.colors.text_muted.gpui())
                        .child("$$ ... $$")
                        .into_any_element()
                } else {
                    div()
                        .mx_auto()
                        .flex_shrink_0()
                        .child(MathElement {
                            expr: trimmed_expr,
                            font_size: base_sz * 1.24,
                            color: text_primary,
                            text_font: ctx.body_font.clone(),
                            mono_font: ctx.mono_font.clone(),
                            display_mode: true,
                        })
                        .into_any_element()
                })
                .child(self.block_selection_probe(line_idx, block_range, 6.0, true))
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
                                    icon::SM,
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

        let html_start_line = ctx.block.line_range.start;
        let html_block_range = ctx.block.range.clone();
        let html_sel = self.doc.selection.range();
        let html_records = self.cache.line_records.clone();
        let selection_ctx = HtmlSelectionContext {
            raw_source: std::rc::Rc::<str>::from(raw),
            block_start_byte: html_block_range.start,
            selection_range: html_sel.clone(),
            selection_bg: self.theme.colors.selection_bg.gpui(),
            on_layout: std::rc::Rc::new(move |report: HtmlTextLayoutReport| {
                html_records.borrow_mut().push(LineLayoutRecord {
                    line_index: html_start_line,
                    buffer_range: report.projected.buffer_range.clone(),
                    projected: report.projected,
                    bounds: report.bounds,
                    line_height: report.line_height,
                    wrapped_lines: report.wrapped_lines,
                    text_align: report.text_align,
                    atomic_block: false,
                });
            }),
        };

        let weak_ed = cx.entity().downgrade();
        let table_hscroll_ctx = HtmlTableHScrollContext {
            store: self.table.hscroll.clone(),
            active_drag_key: self.table.hscroll_drag.map(|d| d.key),
            on_mouse_down: std::rc::Rc::new(move |key, pointer_x, track_left, track_w, app| {
                if let Some(ed) = weak_ed.upgrade() {
                    ed.update(app, |this, cx| {
                        this.begin_table_hscroll_drag(key, pointer_x, track_left, track_w, cx);
                    });
                }
            }),
        };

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
            Some(self.image_popout_handler(cx)),
            Some(selection_ctx),
            Some(table_hscroll_ctx),
        );
        let html_has_text = html_nodes.iter().any(|n| !n.plain_text().trim().is_empty());
        let start_byte = ctx.block.range.start;
        let single_html_img_zoomable = rewrite_image_zoom_markdown(raw, Some(50)).is_some();
        let active_html_img_zoom = if single_html_img_zoomable {
            extract_image_zoom_percent(raw)
        } else {
            None
        };
        let html_zoom_range = single_html_img_zoomable.then(|| ctx.block.range.clone());
        div()
            .group("html-block")
            .relative()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(rendered)
            .child(self.block_selection_probe(
                html_start_line,
                html_block_range,
                6.0,
                !html_has_text,
            ))
            .child(
                div()
                    .absolute()
                    .top(px(2.0))
                    .right(px(2.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .p(px(2.0))
                    .rounded(px(5.0))
                    .bg(self.theme.colors.popup_bg.with_alpha(232).gpui())
                    .border_1()
                    .border_color(self.theme.colors.border_subtle.gpui())
                    .opacity(0.0)
                    .group_hover("html-block", |s| s.opacity(1.0))
                    .when_some(html_zoom_range, |d, zr| {
                        d.child(self.render_image_zoom_presets(
                            "html-img",
                            block_ix,
                            zr,
                            active_html_img_zoom,
                            cx,
                        ))
                        .child(
                            div().w(px(1.0)).h(px(12.0)).mx(px(2.0)).bg(self
                                .theme
                                .colors
                                .border_subtle
                                .gpui()),
                        )
                    })
                    .child(
                        div()
                            .id(("html-edit", block_ix))
                            .px_1p5()
                            .py(px(1.0))
                            .rounded(px(3.0))
                            .text_xs()
                            .text_color(self.theme.colors.text_muted.gpui())
                            .hover(|s| {
                                s.bg(self.theme.colors.accent_soft.gpui())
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

    /// 渲染 Markdown 引用式链接/图片定义块（`[id]: data:image/...` 或 `[id]: https://...`）。
    /// 非编辑态折叠为紧凑资源摘要条（图片资源附微缩略图与一键独立窗口预览按钮），避免 Base64 占满屏幕。
    pub(super) fn render_link_def_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        display_label: &str,
        url: &str,
        title: Option<&str>,
        pending: &mut RenderPendingJobs,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let block_ix = ctx.block_ix;
        let is_editing = ctx.is_active || self.active_source_block == Some(block_ix);

        if is_editing {
            let mut box_el = div()
                .w_full()
                .min_w_0()
                .my_1p5()
                .p_2p5()
                .rounded(px(6.0))
                .bg(self.theme.colors.code_bg.gpui())
                .border_1()
                .border_color(self.theme.colors.border.gpui())
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .text_xs()
                        .text_color(self.theme.colors.text_muted.gpui())
                        .child(format!("引用定义 [{display_label}]"))
                        .child(
                            div()
                                .id(("link-def-done", block_ix))
                                .px_2()
                                .py(px(1.0))
                                .rounded(px(3.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(self.theme.colors.border_subtle.gpui()))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.active_source_block = None;
                                    cx.notify();
                                }))
                                .child("收起"),
                        ),
                );
            for li in ctx.block.line_range.clone() {
                box_el = box_el.child(self.make_live_line(
                    LiveLineSpec::raw(
                        li,
                        ctx.mono_font.clone(),
                        ctx.base_sz * 0.86,
                        self.theme.colors.link.gpui(),
                    ),
                    cx,
                ));
            }
            // 若该引用定义为图片，编辑态下方顺带展示缩略预览并通过悬浮图标弹出独立窗口
            if let Some((thumb_el, pop_src, pop_title, pop_img, pop_sz)) = self
                .resolve_link_def_image_preview(block_ix, display_label, url, 220.0, 140.0, pending)
            {
                let group_name: SharedString = format!("link-def-edit-img-{block_ix}").into();
                box_el = box_el.child(
                    div().flex().flex_row().mt_1().child(
                        div()
                            .id(("link-def-edit-preview", block_ix))
                            .group(group_name.clone())
                            .relative()
                            .flex()
                            .flex_shrink_0()
                            .child(thumb_el)
                            .child(self.render_image_hover_toolbar(
                                "link-def-edit",
                                block_ix,
                                group_name,
                                pop_src,
                                pop_title,
                                pop_img,
                                pop_sz,
                                None,
                                None,
                                None,
                                cx,
                            )),
                    ),
                );
            }
            return box_el.into_any_element();
        }

        let start_byte = ctx.block.range.start;
        let data_summary = summarize_data_uri(url);
        let preview_info = if data_summary.as_ref().is_none_or(|s| s.is_image) {
            self.resolve_link_def_image_preview(block_ix, display_label, url, 32.0, 22.0, pending)
        } else {
            None
        };

        let summary_text = if let Some(ref sum) = data_summary {
            let enc = if sum.is_base64 { "Base64 " } else { "" };
            let mut s = format!(
                "{enc}{} · {}",
                sum.format_label,
                format_approx_bytes(sum.approx_bytes)
            );
            if let Some(t) = title.filter(|t| !t.trim().is_empty()) {
                s.push_str(&format!(" · {}", t.trim()));
            }
            s
        } else {
            let mut short = String::new();
            for (idx, ch) in url.trim().chars().enumerate() {
                if idx >= 64 {
                    short.push('…');
                    break;
                }
                short.push(ch);
            }
            if let Some(t) = title.filter(|t| !t.trim().is_empty()) {
                format!("{short} — {}", t.trim())
            } else {
                short
            }
        };

        let (thumb_el, pop_btn) = match preview_info {
            Some((thumb, pop_src, pop_title, pop_img, pop_sz)) => {
                let fg = self.theme.colors.text_secondary.gpui();
                let hover_bg = self.theme.colors.accent_soft.gpui();
                let btn = div()
                    .id(("link-def-popout", block_ix))
                    .flex_shrink_0()
                    .w(px(24.0))
                    .h(px(24.0))
                    .rounded(px(radius::CONTROL))
                    .border_1()
                    .border_color(self.theme.colors.border.gpui())
                    .bg(self.theme.colors.editor_bg.gpui())
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_image_preview_window(
                            pop_src.clone(),
                            pop_title.clone(),
                            pop_img.clone(),
                            pop_sz,
                            cx,
                        );
                    }))
                    .child(ui_icon(UiIcon::PopOut, icon::SM, fg))
                    .into_any_element();
                (Some(thumb), Some(btn))
            }
            None => (None, None),
        };

        let link_def_range = ctx.block.range.clone();
        let link_def_line = ctx.block.line_range.start;
        div()
            .id(("link-def", block_ix))
            .relative()
            .w_full()
            .min_w_0()
            .my_1()
            .px_2p5()
            .py(px(5.0))
            .rounded(px(6.0))
            .bg(self.theme.colors.code_bg.gpui())
            .border_1()
            .border_color(self.theme.colors.border_subtle.gpui())
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .hover(|s| s.border_color(self.theme.colors.border.gpui()))
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                if this.should_ignore_block_click(ev) {
                    return;
                }
                window.focus(&this.focus_handle);
                this.active_source_block = Some(block_ix);
                this.doc.set_cursor(start_byte, false);
                cx.notify();
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(self.theme.colors.code_inline_bg.gpui())
                    .font(ctx.mono_font.clone())
                    .text_xs()
                    .text_color(self.theme.colors.link.gpui())
                    .child(format!("[{display_label}]")),
            )
            .when_some(thumb_el, |d, thumb| d.child(thumb))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(self.theme.colors.text_muted.gpui())
                    .child(summary_text),
            )
            .when_some(pop_btn, |d, btn| d.child(btn))
            .child(self.block_selection_probe(link_def_line, link_def_range, 6.0, true))
            .into_any_element()
    }

    #[allow(clippy::type_complexity)]
    fn resolve_link_def_image_preview(
        &self,
        block_ix: usize,
        display_label: &str,
        url: &str,
        max_w: f32,
        max_h: f32,
        pending: &mut RenderPendingJobs,
    ) -> Option<(
        gpui::AnyElement,
        PreviewImageSource,
        String,
        Option<Arc<RenderImage>>,
        Option<(f32, f32)>,
    )> {
        let trimmed = url.trim();
        let title = display_label.to_string();
        if is_raw_svg_markup(trimmed) {
            if let RemoteOrDataImageState::Ready(img, sz) =
                resolve_cached_inline_svg(trimmed, &mut pending.remote_images)
            {
                let (w, h) = fitted_image_box_f32((sz.width, sz.height), max_w, max_h)
                    .unwrap_or((max_w.min(32.0), max_h.min(22.0)));
                return Some((
                    gpui::img(img.clone())
                        .id(("zv-ref-svg-thumb", block_ix))
                        .w(px(w))
                        .h(px(h))
                        .rounded(px(3.0))
                        .into_any_element(),
                    PreviewImageSource::InlineSvg(Arc::from(trimmed)),
                    title,
                    Some(img),
                    Some((sz.width, sz.height)),
                ));
            }
            return None;
        }
        match classify_image_source(trimmed) {
            ImageSourceKind::DataUri(_) => {
                if !summarize_data_uri(trimmed).is_some_and(|s| s.is_image) {
                    return None;
                }
                if let RemoteOrDataImageState::Ready(img, sz) =
                    resolve_cached_remote_or_data_image(trimmed, &mut pending.remote_images)
                {
                    let (w, h) = fitted_image_box_f32((sz.width, sz.height), max_w, max_h)
                        .unwrap_or((max_w.min(32.0), max_h.min(22.0)));
                    return Some((
                        gpui::img(img.clone())
                            .id(("zv-ref-data-thumb", block_ix))
                            .w(px(w))
                            .h(px(h))
                            .rounded(px(3.0))
                            .into_any_element(),
                        PreviewImageSource::DataUri(Arc::from(trimmed)),
                        title,
                        Some(img),
                        Some((sz.width, sz.height)),
                    ));
                }
                None
            }
            ImageSourceKind::Local => {
                let lower = trimmed.to_ascii_lowercase();
                let looks_img = [
                    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".bmp", ".ico",
                ]
                .iter()
                .any(|ext| lower.ends_with(ext));
                if !looks_img {
                    return None;
                }
                if let LocalImageState::Ready { path, size } = resolve_cached_local_image(
                    self.doc.path.as_deref(),
                    trimmed,
                    &mut pending.probes,
                ) {
                    let (iw, ih) = fitted_image_box(size, max_w, max_h);
                    let mut el = fast_local_img(path.clone()).rounded(px(3.0));
                    if let (Some(w), Some(h)) = (iw, ih) {
                        el = el.w(px(w)).h(px(h));
                    } else {
                        el = el.max_w(px(max_w)).max_h(px(max_h));
                    }
                    let init_sz = size
                        .filter(|(w, h)| *w > 0 && *h > 0)
                        .map(|(w, h)| (w as f32, h as f32));
                    return Some((
                        el.into_any_element(),
                        PreviewImageSource::LocalPath(path),
                        title,
                        None,
                        init_sz,
                    ));
                }
                None
            }
            ImageSourceKind::RemoteHttp(ref http_url) => {
                let path_part = http_url
                    .split('#')
                    .next()
                    .unwrap_or(http_url)
                    .split('?')
                    .next()
                    .unwrap_or(http_url)
                    .to_ascii_lowercase();
                let looks_img = [
                    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".bmp", ".avif",
                ]
                .iter()
                .any(|ext| path_part.ends_with(ext));
                if !looks_img {
                    return None;
                }
                if let RemoteOrDataImageState::Ready(img, sz) =
                    resolve_cached_remote_or_data_image(trimmed, &mut pending.remote_images)
                {
                    let (w, h) = fitted_image_box_f32((sz.width, sz.height), max_w, max_h)
                        .unwrap_or((max_w.min(32.0), max_h.min(22.0)));
                    return Some((
                        gpui::img(img.clone())
                            .id(("zv-ref-http-thumb", block_ix))
                            .w(px(w))
                            .h(px(h))
                            .rounded(px(3.0))
                            .into_any_element(),
                        PreviewImageSource::RemoteHttp(Arc::from(http_url.as_str())),
                        title,
                        Some(img),
                        Some((sz.width, sz.height)),
                    ));
                }
                None
            }
        }
    }

    /// 渲染独立图片块（支持本地路径、远程 `http(s)://`、`data:` Base64、内联 `<svg>` 及独立窗口缩放预览）。
    pub(super) fn render_image_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        alt: &str,
        url: &str,
        pending: &mut RenderPendingJobs,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        if is_raw_svg_markup(url) {
            return self.render_remote_image_block(ctx, alt, url, None, pending, cx);
        }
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

    /// 渲染本地图片块（处理就绪、加载中、缺失、编辑预览与独立窗口弹出）。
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
                let mut img_el = fast_local_img(local_path.clone()).rounded_md();
                if let Some(w) = img_w {
                    img_el = img_el.w(px(w));
                }
                if let Some(h) = img_h {
                    img_el = img_el.h(px(h));
                }
                let title = if !alt.trim().is_empty() {
                    alt.trim().to_string()
                } else {
                    local_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(url)
                        .to_string()
                };
                let init_sz = size
                    .filter(|(w, h)| *w > 0 && *h > 0)
                    .map(|(w, h)| (w as f32, h as f32));
                let pop_src = PreviewImageSource::LocalPath(local_path);
                let group_name: SharedString = format!("img-local-edit-{block_ix}").into();
                col = col.child(
                    div().flex().flex_row().child(
                        div()
                            .id(("img-local-edit-preview", block_ix))
                            .group(group_name.clone())
                            .relative()
                            .flex()
                            .flex_shrink_0()
                            .p_2()
                            .rounded_md()
                            .bg(self.theme.colors.code_bg.gpui())
                            .child(img_el)
                            .child(self.render_image_hover_toolbar(
                                "img-local-edit",
                                block_ix,
                                group_name,
                                pop_src,
                                title,
                                None,
                                init_sz,
                                None,
                                None,
                                None,
                                cx,
                            )),
                    ),
                );
            }
            return col.into_any_element();
        }

        let jump_offset = ctx.block.range.start;
        let block_range = ctx.block.range.clone();
        match local_state {
            LocalImageState::Ready {
                path: local_path,
                size,
            } => {
                let caption = alt.to_string();
                let title = if !alt.trim().is_empty() {
                    alt.trim().to_string()
                } else {
                    local_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(url)
                        .to_string()
                };
                let init_sz = size
                    .filter(|(w, h)| *w > 0 && *h > 0)
                    .map(|(w, h)| (w as f32, h as f32));
                let pop_src = PreviewImageSource::LocalPath(local_path.clone());
                // 图片按真实可用宽度适配，窗口收窄时不会溢出。
                let max_w = ctx.max_content_w - 4.0;
                let (img_w, img_h) = fitted_image_box(size, max_w, 460.0);
                let upload_local = match &ctx.block.kind {
                    zeroview_core::BlockKind::ImageBlock { url_range, .. } => {
                        Some((url_range.clone(), local_path.clone()))
                    }
                    _ => None,
                };
                let mut img_el = fast_local_img(local_path).rounded(px(6.0));
                if let Some(w) = img_w {
                    img_el = img_el.w(px(w));
                } else {
                    img_el = img_el.max_w(px(max_w));
                }
                if let Some(h) = img_h {
                    img_el = img_el.h(px(h));
                } else {
                    img_el = img_el.max_h(px(460.0));
                }
                let group_name: SharedString = format!("img-local-grp-{block_ix}").into();
                let zoom_range =
                    matches!(ctx.block.kind, zeroview_core::BlockKind::ImageBlock { .. })
                        .then(|| block_range.clone());
                div()
                    .id(("img-block", block_ix))
                    .relative()
                    .w_full()
                    .min_w_0()
                    .my_3()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id(("img-block-frame", block_ix))
                            .group(group_name.clone())
                            .relative()
                            .flex()
                            .flex_shrink_0()
                            .cursor_pointer()
                            .on_click(cx.listener(
                                move |this, ev: &gpui::ClickEvent, window, cx| {
                                    if this.should_ignore_block_click(ev) {
                                        return;
                                    }
                                    this.focus_image_source_at(jump_offset, window, cx);
                                },
                            ))
                            .child(img_el)
                            .child(self.render_image_hover_toolbar(
                                "img-local",
                                block_ix,
                                group_name,
                                pop_src,
                                title,
                                None,
                                init_sz,
                                Some(jump_offset),
                                zoom_range,
                                upload_local,
                                cx,
                            )),
                    )
                    .when(!caption.is_empty(), |d| {
                        d.child(
                            div()
                                .id(("img-block-caption", block_ix))
                                .text_xs()
                                .text_color(self.theme.colors.text_muted.gpui())
                                .cursor_pointer()
                                .on_click(cx.listener(
                                    move |this, ev: &gpui::ClickEvent, window, cx| {
                                        if this.should_ignore_block_click(ev) {
                                            return;
                                        }
                                        this.focus_image_source_at(jump_offset, window, cx);
                                    },
                                ))
                                .child(caption),
                        )
                    })
                    .child(self.block_selection_probe(line_idx, block_range, 6.0, true))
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
                    .relative()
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
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                        if this.should_ignore_block_click(ev) {
                            return;
                        }
                        this.focus_image_source_at(jump_offset, window, cx);
                    }))
                    .child(caption)
                    .child(self.block_selection_probe(line_idx, block_range, 6.0, true))
                    .into_any_element()
            }
            LocalImageState::Missing => div().into_any_element(),
        }
    }

    /// 渲染远程 `http(s)://`、`data:` Base64 或内联 `<svg>` 图片块（支持独立窗口弹出与矢量高清缩放）。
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
        let is_inline_svg = is_raw_svg_markup(url);
        let remote_state = if is_inline_svg {
            resolve_cached_inline_svg(url, &mut pending.remote_images)
        } else {
            resolve_cached_remote_or_data_image(url, &mut pending.remote_images)
        };
        let preview_source = if is_inline_svg {
            PreviewImageSource::InlineSvg(Arc::from(url))
        } else if let Some(http_url) = remote_http_url {
            PreviewImageSource::RemoteHttp(Arc::from(http_url))
        } else {
            PreviewImageSource::DataUri(Arc::from(url))
        };
        let preview_title = if !alt.trim().is_empty() {
            alt.trim().to_string()
        } else if is_inline_svg {
            "SVG 矢量图".to_string()
        } else if let Some(http_url) = remote_http_url {
            http_url.to_string()
        } else {
            summarize_data_uri(url)
                .map(|s| format!("Base64 {}", s.format_label))
                .unwrap_or_else(|| "Base64 图片".to_string())
        };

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
                let mut img_el = gpui::img(render_img.clone())
                    .id(("zv-remote-edit-img", block_ix))
                    .rounded_md();
                if let Some((w, h)) =
                    fitted_image_box_f32((sz.width, sz.height), preview_max_w, 220.0)
                {
                    img_el = img_el.w(px(w)).h(px(h));
                } else {
                    img_el = img_el.max_w(px(preview_max_w)).max_h(px(220.0));
                }
                let init_sz = Some((sz.width, sz.height));
                let group_name: SharedString = format!("img-remote-edit-{block_ix}").into();
                col = col.child(
                    div().flex().flex_row().child(
                        div()
                            .id(("img-remote-edit-preview", block_ix))
                            .group(group_name.clone())
                            .relative()
                            .flex()
                            .flex_shrink_0()
                            .p_2()
                            .rounded_md()
                            .bg(self.theme.colors.code_bg.gpui())
                            .child(img_el)
                            .child(self.render_image_hover_toolbar(
                                "img-remote-edit",
                                block_ix,
                                group_name,
                                preview_source,
                                preview_title,
                                Some(render_img),
                                init_sz,
                                None,
                                None,
                                None,
                                cx,
                            )),
                    ),
                );
            }
            return col.into_any_element();
        }

        let jump_offset = ctx.block.range.start;
        let block_range = ctx.block.range.clone();
        match remote_state {
            RemoteOrDataImageState::Ready(render_img, sz) => {
                let caption = alt.to_string();
                let max_w = (ctx.max_content_w - 4.0).max(80.0);
                let mut img_el = gpui::img(render_img.clone())
                    .id(("zv-remote-block-img", block_ix))
                    .rounded(px(6.0));
                if let Some((w, h)) = fitted_image_box_f32((sz.width, sz.height), max_w, 460.0) {
                    img_el = img_el.w(px(w)).h(px(h));
                } else {
                    img_el = img_el.max_w(px(max_w)).max_h(px(460.0));
                }
                let init_sz = Some((sz.width, sz.height));
                let group_name: SharedString = format!("img-remote-grp-{block_ix}").into();
                let zoom_range =
                    matches!(ctx.block.kind, zeroview_core::BlockKind::ImageBlock { .. })
                        .then(|| block_range.clone());
                div()
                    .id(("img-block-remote", block_ix))
                    .relative()
                    .w_full()
                    .min_w_0()
                    .my_3()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id(("img-block-remote-frame", block_ix))
                            .group(group_name.clone())
                            .relative()
                            .flex()
                            .flex_shrink_0()
                            .cursor_pointer()
                            .on_click(cx.listener(
                                move |this, ev: &gpui::ClickEvent, window, cx| {
                                    if this.should_ignore_block_click(ev) {
                                        return;
                                    }
                                    this.focus_image_source_at(jump_offset, window, cx);
                                },
                            ))
                            .child(img_el)
                            .child(self.render_image_hover_toolbar(
                                "img-remote",
                                block_ix,
                                group_name,
                                preview_source,
                                preview_title,
                                Some(render_img),
                                init_sz,
                                Some(jump_offset),
                                zoom_range,
                                None,
                                cx,
                            )),
                    )
                    .when(!caption.is_empty(), |d| {
                        d.child(
                            div()
                                .id(("img-block-remote-caption", block_ix))
                                .text_xs()
                                .text_color(self.theme.colors.text_muted.gpui())
                                .cursor_pointer()
                                .on_click(cx.listener(
                                    move |this, ev: &gpui::ClickEvent, window, cx| {
                                        if this.should_ignore_block_click(ev) {
                                            return;
                                        }
                                        this.focus_image_source_at(jump_offset, window, cx);
                                    },
                                ))
                                .child(caption),
                        )
                    })
                    .child(self.block_selection_probe(line_idx, block_range, 6.0, true))
                    .into_any_element()
            }
            RemoteOrDataImageState::Loading => {
                if let Some(badge) =
                    remote_http_url.and_then(|u| parse_shields_badge_fallback(u, alt))
                {
                    return self.render_image_block_shields_pill(
                        ("img-block-shields-loading", block_ix),
                        line_idx,
                        block_range,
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
                    .relative()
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
                            .on_click(cx.listener(
                                move |this, ev: &gpui::ClickEvent, window, cx| {
                                    if this.should_ignore_block_click(ev) {
                                        return;
                                    }
                                    this.focus_image_source_at(jump_offset, window, cx);
                                },
                            ))
                            .child(label),
                    )
                    .child(self.block_selection_probe(line_idx, block_range, 6.0, true))
                    .into_any_element()
            }
            RemoteOrDataImageState::Failed(reason) => {
                if let Some(badge) =
                    remote_http_url.and_then(|u| parse_shields_badge_fallback(u, alt))
                {
                    return self.render_image_block_shields_pill(
                        ("img-block-shields-fallback", block_ix),
                        line_idx,
                        block_range,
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
                    .relative()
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
                            .on_click(cx.listener(
                                move |this, ev: &gpui::ClickEvent, window, cx| {
                                    if this.should_ignore_block_click(ev) {
                                        return;
                                    }
                                    this.focus_image_source_at(jump_offset, window, cx);
                                },
                            ))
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
                    .child(self.block_selection_probe(line_idx, block_range, 6.0, true))
                    .into_any_element()
            }
        }
    }

    /// 渲染 `shields.io` 徽章在加载过渡或离线降级时的可点击原生胶囊。
    #[allow(clippy::too_many_arguments)]
    fn render_image_block_shields_pill(
        &self,
        id: (&'static str, usize),
        line_idx: usize,
        block_range: Range<usize>,
        jump_offset: usize,
        badge: &ShieldsBadgeFallback,
        base_sz: f32,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        div()
            .id(id)
            .relative()
            .w_full()
            .min_w_0()
            .my_2()
            .flex()
            .flex_col()
            .items_center()
            .cursor_pointer()
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                if this.should_ignore_block_click(ev) {
                    return;
                }
                this.focus_image_source_at(jump_offset, window, cx);
            }))
            .child(render_shields_badge_pill(badge, &self.theme, base_sz))
            .child(self.block_selection_probe(line_idx, block_range, 6.0, true))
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

/// 拆分 Markdown 链接目标为 `(路径部分, 可选 #锚点)`：
/// 支持尖括号 `<path with space.md#sec>`、`?query` 剥离与 `%XX` 解码。
pub(in crate::editor_view) fn parse_link_path_and_anchor(
    raw_target: &str,
) -> (String, Option<String>) {
    let trimmed = raw_target
        .trim()
        .strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or(raw_target.trim())
        .trim();
    let (before_hash, raw_anchor) = match trimmed.split_once('#') {
        Some((p, a)) => (p, Some(a)),
        None => (trimmed, None),
    };
    let path_without_query = before_hash.split('?').next().unwrap_or(before_hash).trim();
    let decoded_path = percent_decode(path_without_query);
    let anchor = raw_anchor.and_then(|a| {
        let decoded = percent_decode(a);
        let clean = decoded.trim().trim_start_matches('#').trim();
        (!clean.is_empty()).then(|| clean.to_string())
    });
    (decoded_path, anchor)
}

/// 解析 `file://` URL 为本地路径与可选 `#锚点`（兼容 `file:///C:/...` Windows 盘符与 `file://localhost/...`）。
pub(in crate::editor_view) fn parse_file_url_to_path_and_anchor(
    target: &str,
) -> Option<(PathBuf, Option<String>)> {
    let trimmed = target.trim();
    if !trimmed
        .as_bytes()
        .get(..7)
        .is_some_and(|b| b.eq_ignore_ascii_case(b"file://"))
    {
        return None;
    }
    let rest = &trimmed[7..];
    let (raw_path, anchor) = parse_link_path_and_anchor(rest);
    let mut path_str = raw_path.as_str();
    if let Some(after_local) = path_str
        .strip_prefix("localhost/")
        .or_else(|| path_str.strip_prefix("LOCALHOST/"))
    {
        path_str = after_local;
        if !path_str.starts_with('/')
            && !(path_str.len() >= 2
                && path_str.as_bytes()[0].is_ascii_alphabetic()
                && path_str.as_bytes()[1] == b':')
        {
            return Some((
                normalize_path_lexical(Path::new(&format!("/{path_str}"))),
                anchor,
            ));
        }
    }
    // Windows 下 `file:///C:/a/b.md` 去掉 `file://` 后形如 `/C:/a/b.md`，需剥离前导 `/`
    let bytes = path_str.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        path_str = &path_str[1..];
    }
    if path_str.is_empty() {
        return None;
    }
    Some((normalize_path_lexical(Path::new(path_str)), anchor))
}

/// 纯词法路径规整：消除 `.` 与 `..` 段并统一平台分隔符，不触碰磁盘 I/O。
///
/// 避免 `../other.md` 与已打开的 `other.md` 因路径字符串不一致而重复打开同一标签页。
pub(crate) fn normalize_path_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    out
}

/// 尝试将候选路径解析为存在的本地文档文件（依次检查原路径、自动补全 `.md/.markdown/.mdown` 以及目录下 `README.md/index.md`）。
fn resolve_existing_doc_candidate(candidate: PathBuf) -> Option<PathBuf> {
    let norm = normalize_path_lexical(&candidate);
    if norm.is_file() {
        return Some(norm);
    }
    if norm.extension().is_none() || !norm.exists() {
        for ext in ["md", "markdown", "mdown"] {
            let mut os = norm.as_os_str().to_os_string();
            os.push(".");
            os.push(ext);
            let with_ext = PathBuf::from(os);
            if with_ext.is_file() {
                return Some(with_ext);
            }
        }
    }
    if norm.is_dir() {
        for index_name in ["README.md", "readme.md", "index.md"] {
            let inside = norm.join(index_name);
            if inside.is_file() {
                return Some(inside);
            }
        }
    }
    None
}

/// 按当前文档目录与工作区根目录解析相对/根相对本地链接目标（仅在后台 I/O 池调用）。
pub(crate) fn resolve_relative_doc_target(
    doc_path: Option<&Path>,
    workspace_root: Option<&Path>,
    raw_path: &str,
) -> Option<PathBuf> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 1. 以单个 `/` 开头的仓库根相对路径（如 `/docs/guide.md`）：优先相对工作区根目录解析
    if let Some(rel_from_root) = trimmed.strip_prefix('/')
        && !rel_from_root.starts_with('/')
    {
        if let Some(ws) = workspace_root
            && let Some(found) = resolve_existing_doc_candidate(ws.join(rel_from_root))
        {
            return Some(found);
        }
        // Unix 绝对路径兜底
        let abs = Path::new(trimmed);
        if abs.is_absolute()
            && let Some(found) = resolve_existing_doc_candidate(abs.to_path_buf())
        {
            return Some(found);
        }
        return None;
    }

    // 2. 显式绝对路径（如 Windows `C:\docs\a.md` 或 UNC）
    let as_path = Path::new(trimmed);
    if as_path.is_absolute() {
        return resolve_existing_doc_candidate(as_path.to_path_buf());
    }

    // 3. 相对当前文档所在目录解析
    if let Some(base_dir) = doc_path.and_then(Path::parent)
        && let Some(found) = resolve_existing_doc_candidate(base_dir.join(trimmed))
    {
        return Some(found);
    }

    // 4. 回退相对工作区根目录解析（兼容未保存文档或仓库根相对写法）
    if let Some(ws) = workspace_root
        && let Some(found) = resolve_existing_doc_candidate(ws.join(trimmed))
    {
        return Some(found);
    }

    None
}

/// 折叠连续连字符并去除首尾连字符的标题 slug（与 `zeroview-export` `[TOC]` 锚点规则一致）。
fn collapsed_heading_slug(text: &str) -> String {
    let mut slug = String::with_capacity(text.len());
    let mut prev_dash = false;
    for ch in text.trim().chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                slug.push(lc);
            }
            prev_dash = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '_') && !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    slug
}

/// 提取标题末尾的显式自定义锚点 `{#custom-id}`（若有），返回 `(剥离后缀后的标题, 自定义 id)`。
fn split_explicit_heading_id(title: &str) -> (&str, Option<&str>) {
    let trimmed = title.trim_end();
    if let Some(open) = trimmed.rfind("{#")
        && trimmed.ends_with('}')
    {
        let id = trimmed[open + 2..trimmed.len() - 1].trim();
        if !id.is_empty() && !id.chars().any(char::is_whitespace) {
            return (trimmed[..open].trim_end(), Some(id));
        }
    }
    (title, None)
}

/// 在大纲列表中精准查找 `#heading` 锚点对应的字节偏移：
///
/// 1. 优先匹配显式 `{#custom-id}`；
/// 2. 精确匹配 GitHub / Typora / `[TOC]` 重复标题去重后缀（`#overview`、`#overview-1`、`#overview-2`），
///    自动剥离标题内联 Markdown 格式与 Emoji 短码；
/// 3. 回退大小写不敏感原文本匹配与 `loose_slug` 宽松标点/空格匹配。
pub(in crate::editor_view) fn find_outline_byte_for_anchor(
    outline: &[zeroview_core::OutlineItem],
    raw_anchor: &str,
) -> Option<usize> {
    let decoded = percent_decode(raw_anchor);
    let anchor = decoded.trim().trim_start_matches('#').trim();
    if anchor.is_empty() {
        return None;
    }

    let wanted_gh = heading_slug(anchor);
    let wanted_collapsed = collapsed_heading_slug(anchor);
    let wanted_loose = loose_slug(anchor);

    let mut gh_counts: HashMap<String, usize> = HashMap::new();
    let mut collapsed_counts: HashMap<String, usize> = HashMap::new();
    let mut loose_fallback: Option<usize> = None;

    for item in outline {
        let (title_body, explicit_id) = split_explicit_heading_id(&item.title);
        if let Some(cid) = explicit_id
            && cid.eq_ignore_ascii_case(anchor)
        {
            return Some(item.byte_offset);
        }

        let plain_title = zeroview_core::strip_markdown_to_plain_text(title_body);
        let expanded_title = zeroview_core::expand_emoji_shortcodes_in_text(&plain_title);
        let clean = expanded_title.trim();

        let gh_base = heading_slug(clean);
        let gh_idx = {
            let c = gh_counts.entry(gh_base.clone()).or_insert(0);
            let idx = *c;
            *c += 1;
            idx
        };
        let gh_dedup = if gh_idx == 0 {
            gh_base.clone()
        } else {
            format!("{gh_base}-{gh_idx}")
        };

        let col_base = collapsed_heading_slug(clean);
        let col_idx = {
            let c = collapsed_counts.entry(col_base.clone()).or_insert(0);
            let idx = *c;
            *c += 1;
            idx
        };
        let col_dedup = if col_idx == 0 {
            col_base.clone()
        } else {
            format!("{col_base}-{col_idx}")
        };

        if (!wanted_gh.is_empty() && gh_dedup == wanted_gh)
            || (!wanted_collapsed.is_empty() && col_dedup == wanted_collapsed)
            || title_body.trim().eq_ignore_ascii_case(anchor)
            || clean.eq_ignore_ascii_case(anchor)
        {
            return Some(item.byte_offset);
        }

        if loose_fallback.is_none()
            && !wanted_loose.is_empty()
            && (loose_slug(title_body) == wanted_loose || loose_slug(clean) == wanted_loose)
        {
            loose_fallback = Some(item.byte_offset);
        }
    }

    loose_fallback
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

/// 从单行文本提取全部行内图片（覆盖 Markdown `![alt](url)`、引用式图片 `![alt][id]`、
/// 徽章链接 `[![alt](img)](link)`、HTML `<img ...>`、内联 `<svg>`、`<object>` 与 `<embed>`），并解析尺寸/缩放提示。
#[cfg(test)]
pub(in crate::editor_view) fn extract_inline_images_from_line(
    line_text: &str,
    line_start: usize,
) -> Vec<InlineImageSpec> {
    extract_inline_images_from_line_with_refs(line_text, line_start, None)
}

/// 带文档级引用定义表 `link_defs` 的单行行内图片提取器。
pub(in crate::editor_view) fn extract_inline_images_from_line_with_refs(
    line_text: &str,
    line_start: usize,
    link_defs: Option<&HashMap<String, String>>,
) -> Vec<InlineImageSpec> {
    if !line_has_inline_image_hint(line_text) {
        return Vec::new();
    }
    let spans = parse_inline_spans_with_refs(line_text, line_start, link_defs);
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
            if let Some(HtmlNode::Element { tag, attrs, .. }) = nodes.iter().find(|n| {
                matches!(
                    n,
                    HtmlNode::Element { tag, .. }
                        if tag.eq_ignore_ascii_case("img")
                            || tag.eq_ignore_ascii_case("svg")
                            || tag.eq_ignore_ascii_case("object")
                            || tag.eq_ignore_ascii_case("embed")
                )
            }) {
                let alt = attrs
                    .iter()
                    .find(|(k, _)| {
                        k.eq_ignore_ascii_case("alt")
                            || k.eq_ignore_ascii_case("aria-label")
                            || k.eq_ignore_ascii_case("title")
                    })
                    .map(|(_, v)| v.trim().to_string())
                    .unwrap_or_else(|| {
                        if tag.eq_ignore_ascii_case("svg") {
                            "SVG".to_string()
                        } else {
                            String::new()
                        }
                    });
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
