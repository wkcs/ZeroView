//! HTML 与内嵌 Markdown 块级渲染器门面及核心调度。

mod badges;
mod inline_markup;
mod media_table;

pub(crate) use badges::{
    ShieldsBadgeFallback, parse_shields_badge_fallback, render_shields_badge_pill,
};
pub use inline_markup::render_inline_markup_text;
pub(crate) use inline_markup::split_table_cell_br_lines;
pub(crate) use media_table::{
    DimHint, ImgStyleHints, compute_html_img_display_size, parse_img_style_hints,
};

use badges::{
    BadgeLink, is_hr_line, looks_like_markdown_block_or_badge, open_badge_target,
    parse_atx_heading, parse_badge_links_line, parse_list_line, parse_shields_badge,
};
#[cfg(test)]
use inline_markup::build_inline_markup_runs;
#[cfg(test)]
use media_table::clamp_html_img_render_size;
use media_table::normalize_html_whitespace;

use crate::icons::{UiIcon, ui_icon};
use crate::image_fast::{
    ImageProbeKey, LocalImageState, RemoteImageRequest, RemoteOrDataImageState, fast_local_img,
    resolve_cached_local_image, resolve_cached_remote_or_data_image, spawn_image_probes,
};
use crate::math_render::math_serif_font;
use crate::mermaid::{
    MermaidCacheState, MermaidRenderJob, lookup_cached_mermaid, spawn_mermaid_renders,
};
use crate::syntax::{HighlightJob, SyntaxEngine, spawn_highlight_jobs};
use crate::theme_ext::RgbaExt;
use gpui::{
    AnyElement, App, Context, Font, FontStyle, FontWeight, Hsla, InteractiveElement,
    InteractiveText, IntoElement, MouseButton, SharedString, StrikethroughStyle, StyledText,
    TextAlign, TextRun, TextSystem, UnderlineStyle, div, prelude::*, px,
};
use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use zeroview_core::{HtmlAlign, HtmlNode, LineProjectionOpts, ProjectedLine, Selection};
use zeroview_export::{ImageSourceKind, classify_image_source};
use zeroview_theme::Theme;

/// 链接点击回调：由编辑器注入，统一处理锚点/相对路径/外链跳转。
pub type LinkClickHandler = std::rc::Rc<dyn Fn(&str, &mut App)>;

/// HTML `<details>` 折叠状态切换回调。
type DetailsToggleHandler = std::rc::Rc<dyn Fn(u64, &mut App) + 'static>;
/// 宿主视图重绘回调（供远程图片加载失败卡片「重试」按钮使用）。
type NotifyHandler = std::rc::Rc<dyn Fn(&mut App) + 'static>;

pub struct HtmlRenderer<'a> {
    theme: &'a Theme,
    body_font: Font,
    italic_body_font: Font,
    mono_font: Font,
    text_system: Arc<TextSystem>,
    base_sz: f32,
    line_height_mult: f32,
    /// 正文可用宽度（列宽，单位 px）。百分比宽度图片、表格列宽都要按它换算。
    content_w: f32,
    doc_path: Option<&'a Path>,
    block_ix: usize,
    seq: usize,
    detail_seq: usize,
    toggled_details: &'a HashSet<u64>,
    on_toggle_details: DetailsToggleHandler,
    /// 触发宿主视图重绘（供远程图片失败卡片「重试」按钮使用）。
    on_notify: NotifyHandler,
    /// 仅在按住跳转修饰键时由编辑器注入，未注入时链接不可点击。
    on_link: Option<LinkClickHandler>,
    pending_probes: Vec<ImageProbeKey>,
    /// 收集到的远程/`data:` 图片加载请求，由调用方汇总在帧尾单批派发。
    pending_remote_images: &'a mut Vec<RemoteImageRequest>,
    pending_highlights: Vec<HighlightJob>,
    pending_mermaid: Vec<MermaidRenderJob>,
}

impl<'a> HtmlRenderer<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn render_block_nodes<V: 'static>(
        nodes: &[HtmlNode],
        theme: &'a Theme,
        body_font: Font,
        mono_font: Font,
        base_sz: f32,
        line_height_mult: f32,
        content_w: f32,
        doc_path: Option<&'a Path>,
        block_ix: usize,
        toggled_details: &'a HashSet<u64>,
        pending_remote_images: &'a mut Vec<RemoteImageRequest>,
        cx: &Context<V>,
        on_toggle: impl Fn(&mut V, u64) + 'static,
        on_link: Option<LinkClickHandler>,
    ) -> AnyElement {
        let entity = cx.entity().downgrade();
        let entity_notify = entity.clone();
        let toggle_rc: DetailsToggleHandler = std::rc::Rc::new(move |key, app| {
            if let Some(e) = entity.upgrade() {
                e.update(app, |view, cx| {
                    on_toggle(view, key);
                    cx.notify();
                });
            }
        });
        let notify_rc: NotifyHandler = std::rc::Rc::new(move |app| {
            if let Some(e) = entity_notify.upgrade() {
                e.update(app, |_, cx| cx.notify());
            }
        });
        let text_system = cx.text_system().clone();
        let italic_body_font = crate::fonts::italic_font(&text_system, &body_font);
        let mut renderer = Self {
            theme,
            body_font,
            italic_body_font,
            mono_font,
            text_system,
            base_sz,
            line_height_mult,
            content_w: content_w.max(160.0),
            doc_path,
            block_ix,
            seq: 0,
            detail_seq: 0,
            toggled_details,
            on_toggle_details: toggle_rc,
            on_notify: notify_rc,
            on_link,
            pending_probes: Vec::new(),
            pending_remote_images,
            pending_highlights: Vec::new(),
            pending_mermaid: Vec::new(),
        };
        let rendered = renderer.render_children(nodes, HtmlAlign::Default);
        spawn_image_probes(renderer.pending_probes, cx);
        spawn_highlight_jobs(renderer.pending_highlights, cx);
        spawn_mermaid_renders(renderer.pending_mermaid, cx);
        if rendered.is_empty() {
            // Comment-only or script/style-only HTML block renders cleanly collapsed
            div().h(px(2.0)).w_full().into_any_element()
        } else {
            div()
                .w_full()
                .min_w_0()
                .my_1p5()
                .flex()
                .flex_col()
                .gap_1p5()
                .children(rendered)
                .into_any_element()
        }
    }

    fn next_id(&mut self) -> usize {
        self.seq += 1;
        (self.block_ix << 12) ^ self.seq
    }

    /// 由给定字体推导斜体字体（原字族没有斜体字面时自动换成带斜体的字族），优先复用已缓存斜体正文字体。
    fn italic_of(&self, font: &Font) -> Font {
        if font.family == self.body_font.family {
            let mut f = self.italic_body_font.clone();
            f.weight = font.weight;
            return f;
        }
        crate::fonts::italic_font(&self.text_system, font)
    }

    fn render_children(
        &mut self,
        nodes: &[HtmlNode],
        inherited_align: HtmlAlign,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let mut inline_buf: Vec<HtmlNode> = Vec::new();

        let flush_buf = |this: &mut Self, buf: &mut Vec<HtmlNode>, out: &mut Vec<AnyElement>| {
            if !buf.is_empty() {
                let refs: Vec<&HtmlNode> = buf.iter().collect();
                if let Some(el) = this.flush_inline(
                    &refs,
                    inherited_align,
                    this.base_sz,
                    FontWeight::NORMAL,
                    this.theme.colors.text_primary.gpui(),
                ) {
                    out.push(el);
                }
                buf.clear();
            }
        };

        for node in nodes {
            match node {
                HtmlNode::Comment => {}
                HtmlNode::Element { tag, .. } if is_rendered_as_block(tag) => {
                    flush_buf(self, &mut inline_buf, &mut out);
                    if let Some(el) = self.render_block_node(node, inherited_align) {
                        out.push(el);
                    }
                }
                HtmlNode::Text(raw) => {
                    self.push_text_with_markdown(raw, &mut inline_buf, &mut out, inherited_align);
                }
                other => {
                    inline_buf.push(other.clone());
                }
            }
        }

        flush_buf(self, &mut inline_buf, &mut out);
        out
    }

    fn push_text_with_markdown(
        &mut self,
        raw: &str,
        inline_buf: &mut Vec<HtmlNode>,
        out: &mut Vec<AnyElement>,
        align: HtmlAlign,
    ) {
        if !raw.contains('\n') && !looks_like_markdown_block_or_badge(raw.trim()) {
            inline_buf.push(HtmlNode::Text(raw.to_string()));
            return;
        }

        let flush_buf = |this: &mut Self, buf: &mut Vec<HtmlNode>, out: &mut Vec<AnyElement>| {
            if !buf.is_empty() {
                let refs: Vec<&HtmlNode> = buf.iter().collect();
                if let Some(el) = this.flush_inline(
                    &refs,
                    align,
                    this.base_sz,
                    FontWeight::NORMAL,
                    this.theme.colors.text_primary.gpui(),
                ) {
                    out.push(el);
                }
                buf.clear();
            }
        };

        let mut badge_group: Vec<BadgeLink> = Vec::new();
        let flush_badges =
            |this: &mut Self, badges: &mut Vec<BadgeLink>, out: &mut Vec<AnyElement>| {
                if !badges.is_empty() {
                    if let Some(row) = this.render_badge_row(badges, align) {
                        out.push(row);
                    }
                    badges.clear();
                }
            };

        let mut in_fence: Option<(String, Vec<String>)> = None;

        for line in raw.lines() {
            let trimmed = line.trim();

            if let Some((lang, mut code_lines)) = in_fence.take() {
                if trimmed.starts_with("```") {
                    out.push(self.render_code_card(
                        (!lang.is_empty()).then_some(lang.as_str()),
                        &code_lines,
                    ));
                } else {
                    code_lines.push(line.to_string());
                    in_fence = Some((lang, code_lines));
                }
                continue;
            }

            if let Some(fence_rest) = trimmed.strip_prefix("```") {
                flush_badges(self, &mut badge_group, out);
                flush_buf(self, inline_buf, out);
                let lang = fence_rest
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_string();
                in_fence = Some((lang, Vec::new()));
                continue;
            }

            if trimmed.is_empty() {
                flush_badges(self, &mut badge_group, out);
                flush_buf(self, inline_buf, out);
                continue;
            }

            if let Some(badges) = parse_badge_links_line(trimmed) {
                flush_buf(self, inline_buf, out);
                badge_group.extend(badges);
                continue;
            }

            flush_badges(self, &mut badge_group, out);

            if is_hr_line(trimmed) {
                flush_buf(self, inline_buf, out);
                out.push(
                    div()
                        .w_full()
                        .py_3()
                        .child(
                            div()
                                .w_full()
                                .h(px(2.0))
                                .bg(self.theme.colors.border_subtle.gpui()),
                        )
                        .into_any_element(),
                );
                continue;
            }

            if let Some((level, content)) = parse_atx_heading(trimmed) {
                flush_buf(self, inline_buf, out);
                out.push(self.render_markdown_heading(level, content, align));
                continue;
            }

            if let Some(quote_body) = trimmed.strip_prefix('>').map(str::trim_start) {
                flush_buf(self, inline_buf, out);
                let el_id = self.next_id();
                let body = render_inline_markup_text(
                    ("html-md-quote", el_id),
                    quote_body,
                    self.body_font.clone(),
                    self.italic_of(&self.body_font),
                    self.mono_font.clone(),
                    self.base_sz,
                    self.line_height_mult,
                    self.theme.colors.quote_text.gpui(),
                    self.theme,
                    align,
                    self.on_link.clone(),
                );
                out.push(
                    div()
                        .w_full()
                        .min_w_0()
                        .my_1()
                        .pl_4()
                        .pr_2()
                        .py_1()
                        .border_l_4()
                        .border_color(self.theme.colors.quote_border.gpui())
                        .child(body)
                        .into_any_element(),
                );
                continue;
            }

            if let Some((marker, item_body)) = parse_list_line(trimmed) {
                flush_buf(self, inline_buf, out);
                let el_id = self.next_id();
                let body = render_inline_markup_text(
                    ("html-md-li", el_id),
                    item_body,
                    self.body_font.clone(),
                    self.italic_of(&self.body_font),
                    self.mono_font.clone(),
                    self.base_sz,
                    self.line_height_mult,
                    self.theme.colors.text_primary.gpui(),
                    self.theme,
                    HtmlAlign::Default,
                    self.on_link.clone(),
                );
                out.push(
                    div()
                        .w_full()
                        .min_w_0()
                        .pl_4()
                        .py(px(1.5))
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap_1p5()
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(self.base_sz))
                                .line_height(px(self.base_sz * self.line_height_mult))
                                .text_color(self.theme.colors.text_muted.gpui())
                                .child(marker),
                        )
                        .child(div().flex_1().min_w_0().child(body))
                        .into_any_element(),
                );
                continue;
            }

            inline_buf.push(HtmlNode::Text(format!("{line}\n")));
        }

        if let Some((lang, code_lines)) = in_fence.take() {
            out.push(
                self.render_code_card((!lang.is_empty()).then_some(lang.as_str()), &code_lines),
            );
        }

        flush_badges(self, &mut badge_group, out);
        flush_buf(self, inline_buf, out);
    }

    fn render_code_card(&mut self, lang: Option<&str>, code_lines: &[String]) -> AnyElement {
        // ```mermaid 围栏直接渲染成图表（只读取缓存，未命中则交给后台线程计算）
        if lang.is_some_and(|l| l.trim().eq_ignore_ascii_case("mermaid")) {
            let source = code_lines.join("\n");
            let max_w = (self.content_w - 48.0).max(160.0);
            match lookup_cached_mermaid(
                &source,
                self.theme.is_dark,
                max_w,
                crate::mermaid::RASTER_SCALE,
            ) {
                MermaidCacheState::Hit(diagram) => {
                    return div()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .my_2()
                        .py_3()
                        .rounded(px(6.0))
                        .bg(self.theme.colors.code_bg.gpui())
                        .border_1()
                        .border_color(self.theme.colors.border_subtle.gpui())
                        .overflow_hidden()
                        .flex()
                        .justify_center()
                        .child(
                            gpui::img(diagram.image.clone())
                                .w(px(diagram.width))
                                .h(px(diagram.height)),
                        )
                        .into_any_element();
                }
                MermaidCacheState::Pending(job) => {
                    self.pending_mermaid.push(job);
                    return div()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .my_2()
                        .py_4()
                        .rounded(px(6.0))
                        .bg(self.theme.colors.code_bg.gpui())
                        .border_1()
                        .border_color(self.theme.colors.border_subtle.gpui())
                        .flex()
                        .justify_center()
                        .items_center()
                        .text_xs()
                        .text_color(self.theme.colors.text_muted.gpui())
                        .child("正在渲染 Mermaid 图表...")
                        .into_any_element();
                }
                MermaidCacheState::Failed => {}
            }
        }
        let code_refs: Vec<&str> = code_lines.iter().map(|s| s.as_str()).collect();
        let highlights = match SyntaxEngine::global().lookup_or_highlight_fast(
            lang,
            &code_refs,
            &self.theme.colors.syntax_theme,
        ) {
            Ok(hl) => Some(hl),
            Err(job) => {
                self.pending_highlights.push(*job);
                None
            }
        };
        let text_primary = self.theme.colors.text_primary.gpui();
        let mono = self.mono_font.clone();
        let font_sz = self.base_sz * 0.88;
        let line_h = self.base_sz * 1.45;
        let scroll_id = self.next_id();

        let rendered_lines: Vec<AnyElement> = code_lines
            .iter()
            .enumerate()
            .map(|(idx, line)| {
                let text = if line.is_empty() { " " } else { line.as_str() };
                let mut runs = Vec::new();
                if let Some(hl) = highlights.as_ref().and_then(|h| h.get(idx)) {
                    let mut cursor = 0usize;
                    for (r, col) in hl {
                        let s = r.start.min(text.len());
                        let e = r.end.min(text.len());
                        if s > cursor {
                            runs.push(TextRun {
                                len: s - cursor,
                                font: mono.clone(),
                                color: text_primary,
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            });
                        }
                        if e > s {
                            runs.push(TextRun {
                                len: e - s,
                                font: mono.clone(),
                                color: *col,
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            });
                            cursor = e;
                        }
                    }
                    if cursor < text.len() {
                        runs.push(TextRun {
                            len: text.len() - cursor,
                            font: mono.clone(),
                            color: text_primary,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        });
                    }
                }
                if runs.is_empty() {
                    runs.push(TextRun {
                        len: text.len(),
                        font: mono.clone(),
                        color: text_primary,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    });
                }
                div()
                    .w_full()
                    .min_w_0()
                    .font(mono.clone())
                    .text_size(px(font_sz))
                    .line_height(px(line_h))
                    .text_color(text_primary)
                    .child(StyledText::new(SharedString::from(text.to_string())).with_runs(runs))
                    .into_any_element()
            })
            .collect();

        let mut card = div()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .my_2()
            .rounded(px(6.0))
            .bg(self.theme.colors.code_bg.gpui())
            .border_1()
            .border_color(self.theme.colors.border_subtle.gpui())
            .overflow_hidden()
            .flex()
            .flex_col();

        if let Some(l) = lang.filter(|s| !s.is_empty()) {
            card = card.child(
                div()
                    .w_full()
                    .px_3p5()
                    .py_1p5()
                    .border_b_1()
                    .border_color(self.theme.colors.border_subtle.gpui())
                    .text_xs()
                    .text_color(self.theme.colors.text_muted.gpui())
                    .child(l.to_string()),
            );
        }

        card.child(
            div()
                .id(("html-code-scroll", scroll_id))
                .w_full()
                .min_w_0()
                .px_4()
                .py_3()
                .overflow_hidden()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .children(rendered_lines),
        )
        .into_any_element()
    }

    fn render_markdown_heading(
        &mut self,
        level: u8,
        content: &str,
        align: HtmlAlign,
    ) -> AnyElement {
        let scale = match level {
            1 => 2.00,
            2 => 1.50,
            3 => 1.25,
            4 => 1.08,
            5 => 1.00,
            _ => 0.94,
        };
        let show_border = level <= 2;
        let color = if level == 6 {
            self.theme.colors.quote_text.gpui()
        } else {
            self.theme.colors.text_primary.gpui()
        };
        let mut h_font = self.body_font.clone();
        h_font.weight = FontWeight::BOLD;
        let el_id = self.next_id();
        let inner = render_inline_markup_text(
            ("html-md-h", el_id),
            content,
            h_font.clone(),
            self.italic_of(&h_font),
            self.mono_font.clone(),
            self.base_sz * scale,
            self.line_height_mult,
            color,
            self.theme,
            align,
            self.on_link.clone(),
        );
        div()
            .w_full()
            .min_w_0()
            .pt(px(if level == 1 {
                18.0
            } else if level == 2 {
                14.0
            } else {
                10.0
            }))
            .pb(px(if show_border { 6.0 } else { 2.0 }))
            .mb(px(6.0))
            .when(show_border, |d| {
                d.border_b_1()
                    .border_color(self.theme.colors.border_subtle.gpui())
            })
            .child(inner)
            .into_any_element()
    }

    fn render_badge_row(&mut self, badges: &[BadgeLink], align: HtmlAlign) -> Option<AnyElement> {
        if badges.is_empty() {
            return None;
        }
        let mut row = div()
            .w_full()
            .min_w_0()
            .my_1()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            .when(align == HtmlAlign::Center, |d| d.justify_center())
            .when(align == HtmlAlign::Right, |d| d.justify_end());

        for b in badges {
            let el_id = self.next_id();
            let href = b.href.clone();
            let doc_dir = self
                .doc_path
                .and_then(|p| p.parent())
                .map(Path::to_path_buf);

            let rendered_img: Option<AnyElement> = match classify_image_source(&b.img_url) {
                ImageSourceKind::Local => match resolve_cached_local_image(
                    self.doc_path,
                    &b.img_url,
                    &mut self.pending_probes,
                ) {
                    LocalImageState::Ready {
                        path: local_path,
                        size,
                    } => {
                        let badge_h = 20.0f32;
                        let badge_w = size
                            .and_then(|(w, h)| (h > 0).then(|| badge_h * w as f32 / h as f32))
                            .filter(|w| *w > 1.0);
                        let mut badge_img =
                            fast_local_img(local_path).h(px(badge_h)).rounded(px(3.0));
                        if let Some(w) = badge_w {
                            badge_img = badge_img.w(px(w.min(self.content_w)));
                        }
                        Some(badge_img.into_any_element())
                    }
                    LocalImageState::Loading | LocalImageState::Missing => None,
                },
                ImageSourceKind::RemoteHttp(_) | ImageSourceKind::DataUri(_) => {
                    match resolve_cached_remote_or_data_image(
                        &b.img_url,
                        self.pending_remote_images,
                    ) {
                        RemoteOrDataImageState::Ready(render_img, sz) => {
                            let (iw, ih) = if sz.width.is_finite()
                                && sz.height.is_finite()
                                && sz.width > 0.0
                                && sz.height > 0.0
                            {
                                (sz.width, sz.height)
                            } else {
                                (90.0, 20.0)
                            };
                            let mut h = ih.min(28.0);
                            let mut w = iw * (h / ih);
                            let max_w = self.content_w.max(80.0);
                            if w > max_w {
                                h *= max_w / w;
                                w = max_w;
                            }
                            Some(
                                gpui::img(render_img)
                                    .w(px(w.max(1.0)))
                                    .h(px(h.max(1.0)))
                                    .rounded(px(3.0))
                                    .into_any_element(),
                            )
                        }
                        RemoteOrDataImageState::Loading | RemoteOrDataImageState::Failed(_) => None,
                    }
                }
            };

            if let Some(badge_img) = rendered_img {
                row = row.child(
                    div()
                        .id(("html-badge-img", el_id))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.88))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| {
                            open_badge_target(&href, doc_dir.as_deref(), cx);
                        })
                        .child(badge_img),
                );
            } else {
                let (label_part, msg_part, badge_color) = parse_shields_badge(&b.img_url, &b.alt);
                let fallback = ShieldsBadgeFallback {
                    label: label_part,
                    message: msg_part,
                    color: badge_color,
                };
                row = row.child(
                    div()
                        .id(("html-badge", el_id))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.85))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| {
                            open_badge_target(&href, doc_dir.as_deref(), cx);
                        })
                        .child(render_shields_badge_pill(
                            &fallback,
                            self.theme,
                            self.base_sz,
                        )),
                );
            }
        }
        Some(row.into_any_element())
    }

    fn render_block_node(
        &mut self,
        node: &HtmlNode,
        inherited_align: HtmlAlign,
    ) -> Option<AnyElement> {
        let HtmlNode::Element { tag, children, .. } = node else {
            return None;
        };
        let align = match node.align() {
            HtmlAlign::Default => inherited_align,
            other => other,
        };

        match tag.as_str() {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level: u8 = tag[1..].parse().unwrap_or(2);
                let scale = match level {
                    1 => 2.00,
                    2 => 1.50,
                    3 => 1.25,
                    4 => 1.08,
                    5 => 1.00,
                    _ => 0.94,
                };
                let show_border = level <= 2;
                let color = if level == 6 {
                    self.theme.colors.quote_text.gpui()
                } else {
                    self.theme.colors.text_primary.gpui()
                };
                let refs: Vec<&HtmlNode> = children.iter().collect();
                let inner =
                    self.flush_inline(&refs, align, self.base_sz * scale, FontWeight::BOLD, color)?;
                Some(
                    div()
                        .w_full()
                        .min_w_0()
                        .pt(px(if level == 1 {
                            18.0
                        } else if level == 2 {
                            14.0
                        } else {
                            10.0
                        }))
                        .pb(px(if show_border { 6.0 } else { 2.0 }))
                        .mb(px(6.0))
                        .when(show_border, |d| {
                            d.border_b_1()
                                .border_color(self.theme.colors.border_subtle.gpui())
                        })
                        .child(inner)
                        .into_any_element(),
                )
            }
            "p" => {
                let els = self.render_children(children, align);
                if els.is_empty() {
                    return None;
                }
                Some(
                    div()
                        .w_full()
                        .min_w_0()
                        .py(px(2.0))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(els)
                        .into_any_element(),
                )
            }
            "div" | "center" | "section" | "article" | "header" | "footer" | "main" | "figure"
            | "figcaption" | "address" | "dl" | "dt" | "dd" => {
                let els = self.render_children(children, align);
                if els.is_empty() {
                    return None;
                }
                let is_caption = tag == "figcaption";
                Some(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .when(align == HtmlAlign::Center, |d| d.items_center())
                        .when(align == HtmlAlign::Right, |d| d.items_end())
                        .when(is_caption, |d| {
                            d.text_xs().text_color(self.theme.colors.text_muted.gpui())
                        })
                        .children(els)
                        .into_any_element(),
                )
            }
            "br" => Some(div().h(px(self.base_sz * 0.65)).w_full().into_any_element()),
            "hr" => Some(
                div()
                    .w_full()
                    .py_3()
                    .child(
                        div()
                            .w_full()
                            .h(px(2.0))
                            .bg(self.theme.colors.border_subtle.gpui()),
                    )
                    .into_any_element(),
            ),
            "blockquote" => {
                let els = self.render_children(children, align);
                Some(
                    div()
                        .w_full()
                        .min_w_0()
                        .my_1()
                        .pl_4()
                        .pr_2()
                        .py_1()
                        .border_l_4()
                        .border_color(self.theme.colors.quote_border.gpui())
                        .text_color(self.theme.colors.quote_text.gpui())
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(els)
                        .into_any_element(),
                )
            }
            "pre" => {
                let raw_code = node.plain_text();
                let trimmed = raw_code.trim_matches('\n');
                let lines: Vec<String> = trimmed.lines().map(str::to_string).collect();
                Some(self.render_code_card(None, &lines))
            }
            "ul" | "ol" => {
                let ordered = tag == "ol";
                let mut rows = Vec::new();
                let mut num = 1usize;
                for child in children {
                    if let HtmlNode::Element {
                        tag: ctag,
                        children: li_children,
                        ..
                    } = child
                        && ctag == "li"
                    {
                        let body = self.render_children(li_children, align);
                        let marker = if ordered {
                            format!("{num}.")
                        } else {
                            "•".to_string()
                        };
                        num += 1;
                        rows.push(
                            div()
                                .w_full()
                                .min_w_0()
                                .pl_2()
                                .flex()
                                .flex_row()
                                .items_start()
                                .gap_2()
                                .child(
                                    div()
                                        .min_w(px(18.0))
                                        .text_size(px(self.base_sz))
                                        .text_color(self.theme.colors.text_secondary.gpui())
                                        .child(marker),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .children(body),
                                )
                                .into_any_element(),
                        );
                    }
                }
                Some(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(rows)
                        .into_any_element(),
                )
            }
            "details" => {
                self.detail_seq += 1;
                let detail_key = ((self.block_ix as u64) << 16) | (self.detail_seq as u64);
                let default_open = node.attr("open").is_some();
                let is_open = default_open ^ self.toggled_details.contains(&detail_key);

                let mut summary_nodes: Option<Vec<HtmlNode>> = None;
                let mut body_nodes: Vec<HtmlNode> = Vec::new();
                for child in children {
                    if summary_nodes.is_none()
                        && let HtmlNode::Element {
                            tag: ctag,
                            children: sc,
                            ..
                        } = child
                        && ctag == "summary"
                    {
                        summary_nodes = Some(sc.clone());
                        continue;
                    }
                    body_nodes.push(child.clone());
                }

                let summary_title = summary_nodes
                    .as_ref()
                    .map(|sn| {
                        let txt: String = sn.iter().map(HtmlNode::plain_text).collect();
                        let t = txt.trim().to_string();
                        if t.is_empty() {
                            "Details".to_string()
                        } else {
                            t
                        }
                    })
                    .unwrap_or_else(|| "Details".to_string());

                let body_els = if is_open {
                    self.render_children(&body_nodes, align)
                } else {
                    Vec::new()
                };

                let toggle_cb = self.on_toggle_details.clone();
                let id_num = self.next_id();
                Some(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .my_2()
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(self.theme.colors.border.gpui())
                        .bg(self.theme.colors.code_bg.gpui())
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id(("html-details", id_num))
                                .w_full()
                                .px_3()
                                .py_2()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .cursor_pointer()
                                .hover(|s| s.bg(self.theme.colors.border_subtle.gpui()))
                                .on_click(move |_, _, cx| {
                                    toggle_cb(detail_key, cx);
                                })
                                .child(ui_icon(
                                    if is_open {
                                        UiIcon::ChevronDown
                                    } else {
                                        UiIcon::ChevronRight
                                    },
                                    12.0,
                                    self.theme.colors.text_muted.gpui(),
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(self.base_sz * 0.95))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(self.theme.colors.text_primary.gpui())
                                        .child(summary_title),
                                ),
                        )
                        .when(is_open && !body_els.is_empty(), |d| {
                            d.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .px_3p5()
                                    .py_2p5()
                                    .border_t_1()
                                    .border_color(self.theme.colors.border_subtle.gpui())
                                    .bg(self.theme.colors.editor_bg.gpui())
                                    .flex()
                                    .flex_col()
                                    .gap_1p5()
                                    .children(body_els),
                            )
                        })
                        .into_any_element(),
                )
            }
            "picture" => {
                let filtered: Vec<HtmlNode> = children
                    .iter()
                    .filter(|c| !matches!(c, HtmlNode::Element { tag, .. } if tag == "source"))
                    .cloned()
                    .collect();
                let els = self.render_children(&filtered, align);
                if els.is_empty() {
                    None
                } else {
                    Some(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .when(align == HtmlAlign::Center, |d| d.items_center())
                            .when(align == HtmlAlign::Right, |d| d.items_end())
                            .gap_1()
                            .children(els)
                            .into_any_element(),
                    )
                }
            }
            "source" => None,
            "table" => self.render_html_table(node, align),
            _ => {
                let els = self.render_children(children, align);
                if els.is_empty() {
                    None
                } else {
                    Some(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(els)
                            .into_any_element(),
                    )
                }
            }
        }
    }

    fn flush_inline(
        &mut self,
        nodes: &[&HtmlNode],
        align: HtmlAlign,
        font_size: f32,
        base_weight: FontWeight,
        base_color: Hsla,
    ) -> Option<AnyElement> {
        if nodes_need_rich_inline_flow(nodes) {
            return self.flush_rich_inline(nodes, align, font_size, base_weight, base_color);
        }

        let mut text = String::new();
        let mut runs: Vec<TextRun> = Vec::new();
        let mut clickable_ranges: Vec<Range<usize>> = Vec::new();
        let mut urls: Vec<String> = Vec::new();

        let link_col = self.theme.colors.link.gpui();
        let code_bg = self.theme.colors.code_inline_bg.gpui();
        let hl_bg = self.theme.colors.highlight_bg.gpui();
        let body_font = self.body_font.clone();
        let italic_font = self.italic_of(&body_font);
        let mono_font = self.mono_font.clone();

        #[allow(clippy::too_many_arguments)]
        fn walk(
            node: &HtmlNode,
            st: &InlineStyleState,
            text: &mut String,
            runs: &mut Vec<TextRun>,
            clickable: &mut Vec<Range<usize>>,
            urls: &mut Vec<String>,
            body_font: &Font,
            italic_font: &Font,
            mono_font: &Font,
            base_weight: FontWeight,
            base_color: Hsla,
            link_col: Hsla,
            code_bg: Hsla,
            hl_bg: Hsla,
        ) {
            match node {
                HtmlNode::Comment => {}
                HtmlNode::Text(t) => {
                    let trim_leading = text.is_empty() || text.ends_with([' ', '\n']);
                    append_styled_html_text(
                        t,
                        trim_leading,
                        st,
                        text,
                        runs,
                        clickable,
                        urls,
                        body_font,
                        italic_font,
                        mono_font,
                        base_weight,
                        base_color,
                        link_col,
                        code_bg,
                        hl_bg,
                    );
                }
                HtmlNode::Element { tag, children, .. } => {
                    if tag == "br" {
                        text.push('\n');
                        runs.push(TextRun {
                            len: 1,
                            font: body_font.clone(),
                            color: base_color,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        });
                        return;
                    }
                    let next = st.with_tag(tag, node);
                    for child in children {
                        walk(
                            child,
                            &next,
                            text,
                            runs,
                            clickable,
                            urls,
                            body_font,
                            italic_font,
                            mono_font,
                            base_weight,
                            base_color,
                            link_col,
                            code_bg,
                            hl_bg,
                        );
                    }
                }
            }
        }

        let init = InlineStyleState::default();
        for node in nodes {
            walk(
                node,
                &init,
                &mut text,
                &mut runs,
                &mut clickable_ranges,
                &mut urls,
                &body_font,
                &italic_font,
                &mono_font,
                base_weight,
                base_color,
                link_col,
                code_bg,
                hl_bg,
            );
        }

        trim_text_segment_edges(
            &mut text,
            &mut runs,
            &mut clickable_ranges,
            &mut urls,
            false,
            true,
        );
        if text.trim().is_empty() {
            return None;
        }

        let shared_text: SharedString = text.into();
        let styled = StyledText::new(shared_text).with_runs(runs);
        let el_id = self.next_id();
        let inner: AnyElement = match self.on_link.clone() {
            Some(on_link) if !clickable_ranges.is_empty() => {
                InteractiveText::new(("html-inline", el_id), styled)
                    .on_click(clickable_ranges, move |ix, _, cx| {
                        if let Some(url) = urls.get(ix)
                            && !url.is_empty()
                        {
                            on_link(url, cx);
                        }
                    })
                    .on_hover(|_, _, window, _| window.refresh())
                    .into_any_element()
            }
            _ => styled.into_any_element(),
        };

        Some(
            div()
                .w_full()
                .min_w_0()
                .font(self.body_font.clone())
                .text_size(px(font_size))
                .line_height(px(font_size * self.line_height_mult))
                .font_weight(base_weight)
                .text_color(base_color)
                .when(align == HtmlAlign::Center, |d| {
                    d.text_align(TextAlign::Center)
                })
                .when(align == HtmlAlign::Right, |d| {
                    d.text_align(TextAlign::Right)
                })
                .child(inner)
                .into_any_element(),
        )
    }

    /// 富行内混排渲染：当行内节点包含 `<img>`（含 `<a><img></a>`）或 `<sub>`/`<sup>` 时，
    /// 按 `<br>` 分行，每行使用 `flex_row().flex_wrap().items_center()` 交替排布文本、真图片与真缩小上下标。
    fn flush_rich_inline(
        &mut self,
        nodes: &[&HtmlNode],
        align: HtmlAlign,
        font_size: f32,
        base_weight: FontWeight,
        base_color: Hsla,
    ) -> Option<AnyElement> {
        let standalone_img_align = inspect_standalone_img(nodes);
        let is_standalone_img = standalone_img_align.is_some();
        let effective_align = if align == HtmlAlign::Default {
            standalone_img_align.unwrap_or(HtmlAlign::Default)
        } else {
            align
        };

        let link_col = self.theme.colors.link.gpui();
        let code_bg = self.theme.colors.code_inline_bg.gpui();
        let hl_bg = self.theme.colors.highlight_bg.gpui();
        let body_font = self.body_font.clone();
        let italic_font = self.italic_of(&body_font);
        let mono_font = self.mono_font.clone();

        struct RichCollector<'r, 'a> {
            renderer: &'r mut HtmlRenderer<'a>,
            body_font: Font,
            italic_font: Font,
            mono_font: Font,
            base_weight: FontWeight,
            base_color: Hsla,
            link_col: Hsla,
            code_bg: Hsla,
            hl_bg: Hsla,
            inline_img_mode: bool,
            rows: Vec<Vec<RichInlineItem>>,
            cur_row: Vec<RichInlineItem>,
            text_buf: String,
            runs_buf: Vec<TextRun>,
            clickable_buf: Vec<Range<usize>>,
            urls_buf: Vec<String>,
            active_script: ScriptKind,
            prev_ends_ws: bool,
        }

        impl<'r, 'a> RichCollector<'r, 'a> {
            fn flush_text(&mut self) {
                if self.text_buf.is_empty() {
                    return;
                }
                let text = std::mem::take(&mut self.text_buf);
                let runs = std::mem::take(&mut self.runs_buf);
                let clickable_ranges = std::mem::take(&mut self.clickable_buf);
                let urls = std::mem::take(&mut self.urls_buf);
                self.cur_row.push(RichInlineItem::TextSegment {
                    text,
                    runs,
                    clickable_ranges,
                    urls,
                    script: self.active_script,
                });
            }

            fn walk(&mut self, node: &HtmlNode, st: &InlineStyleState) {
                match node {
                    HtmlNode::Comment => {}
                    HtmlNode::Text(t) => {
                        if self.active_script != st.script {
                            self.flush_text();
                            self.active_script = st.script;
                        }
                        let before_len = self.text_buf.len();
                        let trim_leading =
                            self.prev_ends_ws || self.text_buf.ends_with([' ', '\n']);
                        append_styled_html_text(
                            t,
                            trim_leading,
                            st,
                            &mut self.text_buf,
                            &mut self.runs_buf,
                            &mut self.clickable_buf,
                            &mut self.urls_buf,
                            &self.body_font,
                            &self.italic_font,
                            &self.mono_font,
                            self.base_weight,
                            self.base_color,
                            self.link_col,
                            self.code_bg,
                            self.hl_bg,
                        );
                        if self.text_buf.len() > before_len {
                            self.prev_ends_ws = self.text_buf.ends_with([' ', '\n']);
                        }
                    }
                    HtmlNode::Element { tag, children, .. } => {
                        if tag == "br" {
                            self.flush_text();
                            let row = std::mem::take(&mut self.cur_row);
                            self.rows.push(row);
                            self.active_script = ScriptKind::Normal;
                            self.prev_ends_ws = true;
                            return;
                        }
                        if tag == "img" {
                            self.flush_text();
                            let content_w = self.renderer.content_w;
                            if let Some(mut img_el) = self.renderer.render_img_element(
                                node,
                                content_w,
                                self.inline_img_mode,
                            ) {
                                if let Some(href) = st.url.as_ref().filter(|u| !u.is_empty())
                                    && let Some(on_link) = self.renderer.on_link.clone()
                                {
                                    let el_id = self.renderer.next_id();
                                    let href_owned = href.clone();
                                    img_el = div()
                                        .id(("html-inline-img-link", el_id))
                                        .when(self.inline_img_mode, |d| d.mx(px(2.0)))
                                        .cursor_pointer()
                                        .hover(|s| s.opacity(0.88))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            on_link(&href_owned, cx);
                                        })
                                        .child(img_el)
                                        .into_any_element();
                                } else if self.inline_img_mode {
                                    // 行内图片自带轻量水平边距，避免整行 gap_x 拉裂同行 `H<sub>2</sub>O` 字符间距。
                                    img_el = div().mx(px(2.0)).child(img_el).into_any_element();
                                }
                                self.cur_row.push(RichInlineItem::Image(img_el));
                                self.prev_ends_ws = false;
                            }
                            return;
                        }
                        let next = st.with_tag(tag, node);
                        for child in children {
                            self.walk(child, &next);
                        }
                    }
                }
            }
        }

        let mut collector = RichCollector {
            renderer: self,
            body_font,
            italic_font,
            mono_font,
            base_weight,
            base_color,
            link_col,
            code_bg,
            hl_bg,
            inline_img_mode: !is_standalone_img,
            rows: Vec::new(),
            cur_row: Vec::new(),
            text_buf: String::new(),
            runs_buf: Vec::new(),
            clickable_buf: Vec::new(),
            urls_buf: Vec::new(),
            active_script: ScriptKind::Normal,
            prev_ends_ws: true,
        };
        let init = InlineStyleState::default();
        for node in nodes {
            collector.walk(node, &init);
        }
        collector.flush_text();
        if !collector.cur_row.is_empty() || collector.rows.is_empty() {
            let tail = std::mem::take(&mut collector.cur_row);
            collector.rows.push(tail);
        }
        let rows = collector.rows;

        let multi_row = rows.len() > 1;
        let mut rendered_rows: Vec<AnyElement> = Vec::with_capacity(rows.len());
        let mut has_any_visible = false;

        for mut row_items in rows {
            trim_rich_row_whitespace(&mut row_items);

            let mut children: Vec<AnyElement> = Vec::with_capacity(row_items.len());
            for item in row_items {
                match item {
                    RichInlineItem::Image(el) => {
                        has_any_visible = true;
                        children.push(el);
                    }
                    RichInlineItem::TextSegment {
                        text,
                        runs,
                        clickable_ranges,
                        urls,
                        script,
                    } => {
                        if text.is_empty() {
                            continue;
                        }
                        has_any_visible = true;
                        let shared_text: SharedString = text.into();
                        let styled = StyledText::new(shared_text).with_runs(runs);
                        let el_id = self.next_id();
                        let inner: AnyElement = match self.on_link.clone() {
                            Some(on_link) if !clickable_ranges.is_empty() => {
                                InteractiveText::new(("html-rich-inline", el_id), styled)
                                    .on_click(clickable_ranges, move |ix, _, cx| {
                                        if let Some(url) = urls.get(ix)
                                            && !url.is_empty()
                                        {
                                            on_link(url, cx);
                                        }
                                    })
                                    .on_hover(|_, _, window, _| window.refresh())
                                    .into_any_element()
                            }
                            _ => styled.into_any_element(),
                        };

                        let (seg_sz, seg_lh, top_pad, bottom_pad) = match script {
                            ScriptKind::Normal => {
                                (font_size, font_size * self.line_height_mult, 0.0f32, 0.0f32)
                            }
                            ScriptKind::Sub => {
                                let sz = (font_size * 0.78).max(9.0);
                                (sz, sz * self.line_height_mult, 3.0, 0.0)
                            }
                            ScriptKind::Sup => {
                                let sz = (font_size * 0.78).max(9.0);
                                (sz, sz * self.line_height_mult, 0.0, 4.0)
                            }
                        };

                        children.push(
                            div()
                                .min_w_0()
                                .max_w_full()
                                .font(self.body_font.clone())
                                .text_size(px(seg_sz))
                                .line_height(px(seg_lh))
                                .font_weight(base_weight)
                                .text_color(base_color)
                                .when(effective_align == HtmlAlign::Center, |d| {
                                    d.text_align(TextAlign::Center)
                                })
                                .when(effective_align == HtmlAlign::Right, |d| {
                                    d.text_align(TextAlign::Right)
                                })
                                .when(top_pad > 0.0, |d| d.pt(px(top_pad)))
                                .when(bottom_pad > 0.0, |d| d.pb(px(bottom_pad)))
                                .child(inner)
                                .into_any_element(),
                        );
                    }
                }
            }

            if children.is_empty() {
                if multi_row {
                    rendered_rows.push(
                        div()
                            .w_full()
                            .h(px(font_size * self.line_height_mult * 0.65))
                            .into_any_element(),
                    );
                }
                continue;
            }

            rendered_rows.push(
                div()
                    .w_full()
                    .min_w_0()
                    .when(is_standalone_img, |d| d.my_2())
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_y(px(2.0))
                    .when(effective_align == HtmlAlign::Center, |d| d.justify_center())
                    .when(effective_align == HtmlAlign::Right, |d| d.justify_end())
                    .children(children)
                    .into_any_element(),
            );
        }

        if !has_any_visible {
            return None;
        }
        if rendered_rows.len() == 1 {
            rendered_rows.pop()
        } else {
            Some(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(rendered_rows)
                    .into_any_element(),
            )
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ScriptKind {
    #[default]
    Normal,
    Sub,
    Sup,
}

#[derive(Clone, Default)]
struct InlineStyleState {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
    mark: bool,
    url: Option<String>,
    script: ScriptKind,
}

impl InlineStyleState {
    fn with_tag(&self, tag: &str, node: &HtmlNode) -> Self {
        let mut next = self.clone();
        match tag {
            "b" | "strong" => next.bold = true,
            "i" | "em" => next.italic = true,
            "u" | "ins" => next.underline = true,
            "s" | "del" | "strike" => next.strike = true,
            "code" | "kbd" | "samp" => next.code = true,
            "mark" => next.mark = true,
            "sub" => next.script = ScriptKind::Sub,
            "sup" => next.script = ScriptKind::Sup,
            "a" => {
                if let Some(href) = node.attr("href") {
                    next.url = Some(href.to_string());
                }
            }
            _ => {}
        }
        next
    }
}

enum RichInlineItem {
    TextSegment {
        text: String,
        runs: Vec<TextRun>,
        clickable_ranges: Vec<Range<usize>>,
        urls: Vec<String>,
        script: ScriptKind,
    },
    Image(AnyElement),
}

/// 裁剪富行内混排单行中的多余空白：
/// - 始终裁掉整行最左端前导空白与最右端尾随空白；
/// - 仅在文本段紧邻 `Image` 的那一侧裁掉空白（由图片自身 `mx(2px)` 提供间距），
///   完整保留相邻文本段及 `<sub>`/`<sup>` 之间的正常空格与紧贴关系（如 `<img ...> H<sub>2</sub>O`）。
fn trim_rich_row_whitespace(row_items: &mut Vec<RichInlineItem>) {
    // 1. 裁剪行首与行尾空白，并移除因此变空的文本段。
    while let Some(first) = row_items.first_mut() {
        match first {
            RichInlineItem::TextSegment {
                text,
                runs,
                clickable_ranges,
                urls,
                ..
            } => {
                trim_text_segment_edges(text, runs, clickable_ranges, urls, true, false);
                if text.is_empty() {
                    row_items.remove(0);
                    continue;
                }
                break;
            }
            RichInlineItem::Image(_) => break,
        }
    }
    while let Some(last) = row_items.last_mut() {
        match last {
            RichInlineItem::TextSegment {
                text,
                runs,
                clickable_ranges,
                urls,
                ..
            } => {
                trim_text_segment_edges(text, runs, clickable_ranges, urls, false, true);
                if text.is_empty() {
                    row_items.pop();
                    continue;
                }
                break;
            }
            RichInlineItem::Image(_) => break,
        }
    }

    // 2. 仅在邻接图片的边缘裁掉空白（迭代直到不再移除纯空白节点，以正确处理 `<img/><ws><img/>`）。
    loop {
        let len = row_items.len();
        let mut removed_any = false;
        let is_img: Vec<bool> = row_items
            .iter()
            .map(|it| matches!(it, RichInlineItem::Image(_)))
            .collect();
        for idx in 0..len {
            let left_img = idx > 0 && is_img[idx - 1];
            let right_img = idx + 1 < len && is_img[idx + 1];
            if !left_img && !right_img {
                continue;
            }
            if let RichInlineItem::TextSegment {
                text,
                runs,
                clickable_ranges,
                urls,
                ..
            } = &mut row_items[idx]
            {
                trim_text_segment_edges(text, runs, clickable_ranges, urls, left_img, right_img);
                if text.is_empty() {
                    removed_any = true;
                }
            }
        }
        if removed_any {
            row_items.retain(|it| match it {
                RichInlineItem::TextSegment { text, .. } => !text.is_empty(),
                RichInlineItem::Image(_) => true,
            });
        } else {
            break;
        }
    }
}

/// 递归检测行内节点树是否包含 `<img>`、`<sub>` 或 `<sup>`，仅命中时升级为富行内混排容器。
fn nodes_need_rich_inline_flow(nodes: &[&HtmlNode]) -> bool {
    fn has_rich_node(node: &HtmlNode) -> bool {
        match node {
            HtmlNode::Element { tag, children, .. } => {
                matches!(tag.as_str(), "img" | "sub" | "sup") || children.iter().any(has_rich_node)
            }
            HtmlNode::Text(_) | HtmlNode::Comment => false,
        }
    }
    nodes.iter().any(|n| has_rich_node(n))
}

/// 识别「单一独立图片」节点组（仅含 1 个 `<img>`，或仅含 1 个 `<a>` 内嵌 1 个 `<img>`，其余为空白/注释），
/// 返回其自身声明的对齐方式（穿透单层 `<a>` 优先读取内部 `<img>` 的 `align`，未设时回退 `<a>` 的 `align`）。
fn inspect_standalone_img(nodes: &[&HtmlNode]) -> Option<HtmlAlign> {
    let mut found: Option<HtmlAlign> = None;
    for node in nodes {
        match node {
            HtmlNode::Comment => {}
            HtmlNode::Text(t) if t.trim().is_empty() => {}
            HtmlNode::Element { tag, .. } if tag == "img" => {
                if found.is_some() {
                    return None;
                }
                found = Some(node.align());
            }
            HtmlNode::Element { tag, children, .. } if tag == "a" => {
                if found.is_some() {
                    return None;
                }
                let child_refs: Vec<&HtmlNode> = children.iter().collect();
                let mut inner_img_align: Option<HtmlAlign> = None;
                for c in child_refs {
                    match c {
                        HtmlNode::Comment => {}
                        HtmlNode::Text(t) if t.trim().is_empty() => {}
                        HtmlNode::Element { tag: ctag, .. } if ctag == "img" => {
                            if inner_img_align.is_some() {
                                return None;
                            }
                            inner_img_align = Some(c.align());
                        }
                        _ => return None,
                    }
                }
                let img_align = inner_img_align?;
                let effective = match img_align {
                    HtmlAlign::Default => node.align(),
                    other => other,
                };
                found = Some(effective);
            }
            _ => return None,
        }
    }
    found
}

/// 将一段 HTML 文本节点解析（支持内嵌 Markdown 粗体/斜体/代码/公式/链接）并追加到 `text`/`runs`。
#[allow(clippy::too_many_arguments)]
fn append_styled_html_text(
    raw: &str,
    trim_leading: bool,
    st: &InlineStyleState,
    text: &mut String,
    runs: &mut Vec<TextRun>,
    clickable: &mut Vec<Range<usize>>,
    urls: &mut Vec<String>,
    body_font: &Font,
    italic_font: &Font,
    mono_font: &Font,
    base_weight: FontWeight,
    base_color: Hsla,
    link_col: Hsla,
    code_bg: Hsla,
    hl_bg: Hsla,
) {
    let normalized = normalize_html_whitespace(raw, trim_leading);
    if normalized.is_empty() {
        return;
    }
    if st.code {
        let start = text.len();
        text.push_str(&normalized);
        let end = text.len();
        let mut f = mono_font.clone();
        f.weight = if st.bold {
            FontWeight::BOLD
        } else {
            base_weight
        };
        if st.italic {
            f.style = FontStyle::Italic;
        }
        runs.push(TextRun {
            len: end - start,
            font: f,
            color: if st.url.is_some() {
                link_col
            } else {
                base_color
            },
            background_color: Some(code_bg),
            underline: None,
            strikethrough: None,
        });
        if let Some(u) = &st.url {
            clickable.push(start..end);
            urls.push(u.clone());
        }
        return;
    }

    // 渲染 HTML 文本中的 Markdown 行内语法（`**bold**`, `*italic*`, `` `code` ``, `[link](url)`）。
    let projected = ProjectedLine::project_with_options(
        &normalized,
        0,
        &Selection::collapsed(0),
        LineProjectionOpts {
            hide_prefix_when_inactive: true,
            ..Default::default()
        },
    );
    for prun in &projected.runs {
        let seg = &projected.display_text[prun.display_range.clone()];
        if seg.is_empty() {
            continue;
        }
        let start = text.len();
        text.push_str(seg);
        let end = text.len();
        let ms = &prun.style;
        let is_bold = st.bold || ms.bold;
        let is_italic = st.italic || ms.italic;
        let effective_url = st.url.clone().or_else(|| ms.link_url.clone());

        let mut f = if ms.code {
            mono_font.clone()
        } else if ms.math {
            let mut mf = math_serif_font();
            mf.style = FontStyle::Italic;
            mf
        } else {
            body_font.clone()
        };
        f.weight = if is_bold {
            FontWeight::BOLD
        } else {
            base_weight
        };
        if is_italic && !ms.code && !ms.math {
            f = italic_font.clone();
            f.weight = if is_bold {
                FontWeight::BOLD
            } else {
                base_weight
            };
        } else if is_italic {
            f.style = FontStyle::Italic;
        }
        let color = if effective_url.is_some() {
            link_col
        } else {
            base_color
        };
        let bg = if st.mark || ms.highlight {
            Some(hl_bg)
        } else if ms.code {
            Some(code_bg)
        } else {
            None
        };
        let underline = if effective_url.is_some() {
            Some(UnderlineStyle {
                thickness: px(1.0),
                color: Some(link_col),
                wavy: false,
            })
        } else if st.underline || ms.underline {
            Some(UnderlineStyle {
                thickness: px(1.0),
                color: Some(color),
                wavy: false,
            })
        } else {
            None
        };
        let strikethrough = if st.strike || ms.strikethrough {
            Some(StrikethroughStyle {
                thickness: px(1.2),
                color: None,
            })
        } else {
            None
        };
        if let Some(u) = effective_url {
            clickable.push(start..end);
            urls.push(u);
        }
        runs.push(TextRun {
            len: end - start,
            font: f,
            color,
            background_color: bg,
            underline,
            strikethrough,
        });
    }
}

/// 裁剪文本段首尾 ASCII 空白，并同步精确收缩 `runs` 与平移/截断 `clickable_ranges` 及 `urls`。
fn trim_text_segment_edges(
    text: &mut String,
    runs: &mut Vec<TextRun>,
    clickable: &mut Vec<Range<usize>>,
    urls: &mut Vec<String>,
    trim_start: bool,
    trim_end: bool,
) {
    if trim_end {
        while text.ends_with([' ', '\n', '\t']) && !runs.is_empty() {
            text.pop();
            let last = runs.last_mut().unwrap();
            if last.len > 1 {
                last.len -= 1;
            } else {
                runs.pop();
            }
        }
    }
    if trim_start {
        let lead = text
            .as_bytes()
            .iter()
            .take_while(|&&b| matches!(b, b' ' | b'\n' | b'\t'))
            .count();
        if lead > 0 {
            text.drain(..lead);
            let mut rem = lead;
            let mut drop_runs = 0usize;
            for run in runs.iter_mut() {
                if rem == 0 {
                    break;
                }
                if run.len <= rem {
                    rem -= run.len;
                    drop_runs += 1;
                } else {
                    run.len -= rem;
                    rem = 0;
                }
            }
            if drop_runs > 0 {
                runs.drain(..drop_runs);
            }
            for r in clickable.iter_mut() {
                r.start = r.start.saturating_sub(lead);
                r.end = r.end.saturating_sub(lead);
            }
        }
    }
    let max_len = text.len();
    let mut kept_ranges = Vec::with_capacity(clickable.len());
    let mut kept_urls = Vec::with_capacity(urls.len());
    for (r, u) in clickable.drain(..).zip(urls.drain(..)) {
        let s = r.start.min(max_len);
        let e = r.end.min(max_len);
        if e > s {
            kept_ranges.push(s..e);
            kept_urls.push(u);
        }
    }
    *clickable = kept_ranges;
    *urls = kept_urls;
}

fn is_rendered_as_block(tag: &str) -> bool {
    matches!(
        tag,
        "h1" | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "p"
            | "div"
            | "center"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "main"
            | "figure"
            | "figcaption"
            | "address"
            | "blockquote"
            | "pre"
            | "ul"
            | "ol"
            | "details"
            | "table"
            | "picture"
            | "source"
            | "hr"
            | "dl"
    )
}

#[cfg(test)]
mod tests {
    use super::split_table_cell_br_lines;

    #[test]
    fn split_table_cell_br_lines_splits_case_insensitively_and_preserves_inline_code() {
        assert_eq!(
            split_table_cell_br_lines("第一行<br>第二行<BR />第三行<br/>第四行<Br  /  >第五行"),
            vec!["第一行", "第二行", "第三行", "第四行", "第五行"]
        );
        assert_eq!(
            split_table_cell_br_lines("代码 `<br>` 不拆<br>下一行"),
            vec!["代码 `<br>` 不拆", "下一行"]
        );
        assert_eq!(
            split_table_cell_br_lines("多反引号 ``a `<br>` b``<br>c"),
            vec!["多反引号 ``a `<br>` b``", "c"]
        );
        assert_eq!(split_table_cell_br_lines("单行文本"), vec!["单行文本"]);
        assert_eq!(split_table_cell_br_lines(""), vec![""]);
    }

    #[test]
    fn split_table_cell_br_lines_handles_trailing_empty_unclosed_backtick_and_non_br_tags() {
        // 尾随/前导/连续 <br> 保留空行片段
        assert_eq!(
            split_table_cell_br_lines("末尾换行<br>"),
            vec!["末尾换行", ""]
        );
        assert_eq!(split_table_cell_br_lines("<br>首行空"), vec!["", "首行空"]);
        assert_eq!(split_table_cell_br_lines("a<br><br>b"), vec!["a", "", "b"]);
        // 未闭合反引号视为普通文本，不应吞掉后续 <br>
        assert_eq!(
            split_table_cell_br_lines("未闭合 `foo<br>bar"),
            vec!["未闭合 `foo", "bar"]
        );
        // 转义反引号不开启行内代码跨度
        assert_eq!(
            split_table_cell_br_lines("\\`a<br>b\\`"),
            vec!["\\`a", "b\\`"]
        );
        // 非 <br> 标签不被误拆
        assert_eq!(
            split_table_cell_br_lines("保留 <break>、<brand> 与 <br class=\"x\"> 文本"),
            vec!["保留 <break>、<brand> 与 <br class=\"x\"> 文本"]
        );
    }

    #[test]
    fn split_table_cell_br_lines_handles_trailing_backslash_before_br_and_escaped_backslash_before_code()
     {
        // 行末反斜杠（如 Windows 路径）紧邻 <br> 必须正常拆行，不得误将 \< 视为转义
        assert_eq!(
            split_table_cell_br_lines("C:\\Users\\<br>docs"),
            vec!["C:\\Users\\", "docs"]
        );
        // 双反斜杠转义自身后紧跟反引号应正常开启代码跨度，保护其中的 <br>
        assert_eq!(split_table_cell_br_lines("\\\\`<br>`"), vec!["\\\\`<br>`"]);
        // 双反斜杠后的代码跨度结束后再遇 <br> 应正常拆分
        assert_eq!(
            split_table_cell_br_lines("\\\\`<br>`<br>after"),
            vec!["\\\\`<br>`", "after"]
        );
    }

    #[test]
    fn html_img_zoom_and_height_only_proportional_scaling_work_accurately() {
        use super::{
            DimHint, ImgStyleHints, compute_html_img_display_size, parse_img_style_hints,
            parse_shields_badge_fallback,
        };

        let attrs_zoom = vec![(
            "style".to_string(),
            "zoom: 50%; max-width: 600px;".to_string(),
        )];
        let hints = parse_img_style_hints(&attrs_zoom);
        assert!((hints.zoom.unwrap() - 0.5).abs() < 0.001);
        assert_eq!(hints.max_width, Some(DimHint::Px(600.0)));

        // 仅 zoom: 50%
        let (w, h) = compute_html_img_display_size((800.0, 400.0), &hints, 1000.0);
        assert!((w - 400.0).abs() < 0.5);
        assert!((h - 200.0).abs() < 0.5);

        // 仅指定 height（修复原拉伸变形 Bug）
        let attrs_h = vec![("height".to_string(), "100".to_string())];
        let hints_h = parse_img_style_hints(&attrs_h);
        let (w2, h2) = compute_html_img_display_size((800.0, 400.0), &hints_h, 1000.0);
        assert!((w2 - 200.0).abs() < 0.5);
        assert!((h2 - 100.0).abs() < 0.5);

        // zoom 小数形式 + 超出容器宽度等比收缩
        let attrs_dec = vec![("style".to_string(), "zoom: 1.5".to_string())];
        let hints_dec = parse_img_style_hints(&attrs_dec);
        let (w3, h3) = compute_html_img_display_size((800.0, 400.0), &hints_dec, 600.0);
        assert!((w3 - 600.0).abs() < 0.5);
        assert!((h3 - 300.0).abs() < 0.5);

        // 非法 / 非正 / NaN zoom 忽略；超界 zoom 钳位至 0.05..=4.0
        for bad in [
            "zoom: 0",
            "zoom: -50%",
            "zoom: NaN",
            "zoom: inf",
            "zoom: normal",
        ] {
            let attrs = vec![("style".to_string(), bad.to_string())];
            assert_eq!(
                parse_img_style_hints(&attrs).zoom,
                None,
                "非法 zoom 声明 `{bad}` 应被忽略"
            );
        }
        let attrs_min = vec![("style".to_string(), "zoom: 1%".to_string())];
        assert!((parse_img_style_hints(&attrs_min).zoom.unwrap() - 0.05).abs() < 0.0001);
        let attrs_max = vec![("style".to_string(), "zoom: 12.5".to_string())];
        assert!((parse_img_style_hints(&attrs_max).zoom.unwrap() - 4.0).abs() < 0.0001);

        // 同时指定 width 与 height 直接采用（不强行按原图比例）
        let attrs_both = vec![
            ("width".to_string(), "300".to_string()),
            ("height".to_string(), "120".to_string()),
        ];
        let hints_both = parse_img_style_hints(&attrs_both);
        let (wb, hb) = compute_html_img_display_size((800.0, 400.0), &hints_both, 1000.0);
        assert!((wb - 300.0).abs() < 0.5);
        assert!((hb - 120.0).abs() < 0.5);

        // 百分比 width: 50% 按容器宽度折算，再按原图比例推高
        let attrs_pct = vec![("style".to_string(), "width: 50%".to_string())];
        let hints_pct = parse_img_style_hints(&attrs_pct);
        let (wp, hp) = compute_html_img_display_size((800.0, 400.0), &hints_pct, 1000.0);
        assert!((wp - 500.0).abs() < 0.5);
        assert!((hp - 250.0).abs() < 0.5);

        // max-width 低于容器宽度时按 max-width 收缩
        let hints_mw = ImgStyleHints {
            width: Some(DimHint::Px(900.0)),
            height: None,
            zoom: None,
            max_width: Some(DimHint::Px(450.0)),
        };
        let (wm, hm) = compute_html_img_display_size((900.0, 300.0), &hints_mw, 1000.0);
        assert!((wm - 450.0).abs() < 0.5);
        assert!((hm - 150.0).abs() < 0.5);

        // 非法固有尺寸 (0, 0) / 负值 / NaN 应安全回退不产出 NaN 或 0
        for bad_sz in [(0.0, 0.0), (-10.0, 20.0), (f32::NAN, 100.0)] {
            let (wf, hf) = compute_html_img_display_size(bad_sz, &ImgStyleHints::default(), 800.0);
            assert!(wf.is_finite() && wf > 0.0);
            assert!(hf.is_finite() && hf > 0.0);
        }

        // shields.io 徽章降级识别：命中 shields.io，绝不误判普通外链图片
        let badge = parse_shields_badge_fallback(
            "https://img.shields.io/badge/Rust-1.85-orange",
            "Rust 版本",
        )
        .expect("shields.io 徽章应命中离线降级解析");
        assert_eq!(badge.label, "Rust");
        assert_eq!(badge.message.as_deref(), Some("1.85"));
        assert!(badge.color.is_some());

        let dyn_badge =
            parse_shields_badge_fallback("https://img.shields.io/github/stars/foo/bar", "Stars")
                .expect("img.shields.io 动态徽章应命中离线降级");
        assert_eq!(dyn_badge.label, "Stars");

        assert!(
            parse_shields_badge_fallback("https://example.com/photo.png", "照片").is_none(),
            "普通外链图片不应误判为 shields.io 徽章"
        );
        assert!(
            parse_shields_badge_fallback("https://evil-shields.io/badge/a-b-red", "伪造").is_none(),
            "非 shields.io 域名后缀不应误判"
        );
        // 多字节 UTF-8 中文路径绝不因字节切分 panic，且返回 None
        for utf8_path in ["中文图片地址.png", "中文.png", "图", "图片/测试.svg"] {
            assert!(
                parse_shields_badge_fallback(utf8_path, "alt").is_none(),
                "非 ASCII 路径 `{utf8_path}` 不应 panic 且应返回 None"
            );
        }
    }

    #[test]
    fn html_img_style_hints_and_rich_inline_helpers_handle_edge_cases() {
        use super::{
            DimHint, RichInlineItem, ScriptKind, clamp_html_img_render_size,
            compute_html_img_display_size, inspect_standalone_img, nodes_need_rich_inline_flow,
            parse_img_style_hints, trim_rich_row_whitespace, trim_text_segment_edges,
        };
        use gpui::{IntoElement, TextRun, div, font};
        use zeroview_core::{HtmlAlign, parse_html_nodes};

        // inline style 优先级高于 HTML width/height 属性，兼容 !important 与大小写混合
        let attrs = vec![
            ("WIDTH".to_string(), "400".to_string()),
            ("HEIGHT".to_string(), "200".to_string()),
            (
                "Style".to_string(),
                "width: 240px !important; ZOOM: 60% !important; max-width: 80%".to_string(),
            ),
        ];
        let hints = parse_img_style_hints(&attrs);
        assert_eq!(hints.width, Some(DimHint::Px(240.0)));
        assert_eq!(hints.height, Some(DimHint::Px(200.0)));
        assert!((hints.zoom.unwrap() - 0.6).abs() < 0.001);
        assert_eq!(hints.max_width, Some(DimHint::Percent(80.0)));

        // style="height: auto" / "width: auto" 显式清空 HTML 属性回退，防止响应式图片拉伸变形
        let attrs_h_auto = vec![
            ("width".to_string(), "800".to_string()),
            ("height".to_string(), "400".to_string()),
            (
                "style".to_string(),
                "width: 300px; height: auto;".to_string(),
            ),
        ];
        let hints_h_auto = parse_img_style_hints(&attrs_h_auto);
        assert_eq!(hints_h_auto.width, Some(DimHint::Px(300.0)));
        assert_eq!(hints_h_auto.height, None);
        let (wa, ha) = compute_html_img_display_size((800.0, 400.0), &hints_h_auto, 1000.0);
        assert!((wa - 300.0).abs() < 0.5);
        assert!((ha - 150.0).abs() < 0.5);

        let attrs_w_auto = vec![
            ("width".to_string(), "800".to_string()),
            ("height".to_string(), "400".to_string()),
            (
                "style".to_string(),
                "width: auto !important; height: 100px;".to_string(),
            ),
        ];
        let hints_w_auto = parse_img_style_hints(&attrs_w_auto);
        assert_eq!(hints_w_auto.width, None);
        assert_eq!(hints_w_auto.height, Some(DimHint::Px(100.0)));
        let (wb, hb) = compute_html_img_display_size((800.0, 400.0), &hints_w_auto, 1000.0);
        assert!((wb - 200.0).abs() < 0.5);
        assert!((hb - 100.0).abs() < 0.5);

        // 超长竖图按 2400px 高度上限等比同步缩宽，绝不压扁变形
        let (cw, ch) = clamp_html_img_render_size(600.0, 4800.0);
        assert!((cw - 300.0).abs() < 0.5);
        assert!((ch - 2400.0).abs() < 0.5);

        // 检测富行内流触发条件：仅含普通标签保持纯文本快路径，含 img / a>img / sub / sup 触发富混排
        let plain = parse_html_nodes("<b>粗体</b> <a href=\"https://a.test\">链接</a>");
        let plain_refs: Vec<_> = plain.iter().collect();
        assert!(!nodes_need_rich_inline_flow(&plain_refs));

        for html in [
            "文字 <img src=\"a.png\" /> 文字",
            "<a href=\"https://a.test\"><img src=\"b.png\"></a>",
            "H<sub>2</sub>O",
            "x<sup>2</sup>",
        ] {
            let nodes = parse_html_nodes(html);
            let refs: Vec<_> = nodes.iter().collect();
            assert!(
                nodes_need_rich_inline_flow(&refs),
                "HTML `{html}` 应触发富行内混排路径"
            );
        }

        // 单张独立 <img> 与单层 <a><img align="..."></a> 均识别为独立图片且穿透对齐
        let single_center = parse_html_nodes("  <img src=\"logo.png\" align=\"center\" />  ");
        let sc_refs: Vec<_> = single_center.iter().collect();
        assert_eq!(inspect_standalone_img(&sc_refs), Some(HtmlAlign::Center));

        let linked_single = parse_html_nodes(
            "  <a href=\"https://example.com\"><img src=\"logo.png\" align=\"right\" /></a>  ",
        );
        let ls_refs: Vec<_> = linked_single.iter().collect();
        assert_eq!(inspect_standalone_img(&ls_refs), Some(HtmlAlign::Right));

        let multi_imgs = parse_html_nodes("<img src=\"a.png\" /><img src=\"b.png\" />");
        let mi_refs: Vec<_> = multi_imgs.iter().collect();
        assert_eq!(inspect_standalone_img(&mi_refs), None);

        let mixed = parse_html_nodes("说明 <img src=\"a.png\" />");
        let mx_refs: Vec<_> = mixed.iter().collect();
        assert_eq!(inspect_standalone_img(&mx_refs), None);

        // trim_text_segment_edges 精确维护 runs 总长 == text.len() 与 clickable 偏移同步
        let mut text = "  hello world  ".to_string();
        let mk_run = |len: usize| TextRun {
            len,
            font: font("sans-serif"),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let mut runs = vec![mk_run(2), mk_run(5), mk_run(1), mk_run(5), mk_run(2)];
        let mut clickable = vec![2..7, 8..13];
        let mut urls = vec!["https://a.test".to_string(), "https://b.test".to_string()];
        trim_text_segment_edges(&mut text, &mut runs, &mut clickable, &mut urls, true, true);
        assert_eq!(text, "hello world");
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), text.len());
        assert_eq!(clickable, vec![0..5, 6..11]);
        assert_eq!(urls.len(), 2);

        // trim_rich_row_whitespace：`<img/> H<sub>2</sub>O` 仅裁邻接图片侧空格，保留段间空格与上下标紧贴
        let mk_seg = |s: &str, script: ScriptKind| RichInlineItem::TextSegment {
            text: s.to_string(),
            runs: vec![mk_run(s.len())],
            clickable_ranges: Vec::new(),
            urls: Vec::new(),
            script,
        };
        let mut row = vec![
            RichInlineItem::Image(div().into_any_element()),
            mk_seg(" Hello ", ScriptKind::Normal),
            mk_seg("2", ScriptKind::Sub),
            mk_seg("O ", ScriptKind::Normal),
        ];
        trim_rich_row_whitespace(&mut row);
        let texts: Vec<&str> = row
            .iter()
            .filter_map(|it| match it {
                RichInlineItem::TextSegment { text, .. } => Some(text.as_str()),
                RichInlineItem::Image(_) => None,
            })
            .collect();
        assert_eq!(texts, vec!["Hello ", "2", "O"]);
    }

    #[test]
    fn inline_markup_runs_sync_degraded_subsup_and_inline_image_chip() {
        use super::build_inline_markup_runs;
        use crate::theme_ext::RgbaExt;
        use gpui::font;
        use zeroview_core::{LineProjectionOpts, ProjectedLine, Selection};

        let theme = zeroview_theme::builtin_themes()
            .into_iter()
            .next()
            .expect("至少应存在一个内置主题");
        let base_font = font("sans-serif");
        let italic_font = font("sans-serif");
        let mono_font = font("monospace");
        let text_color = theme.colors.text_primary.gpui();
        let link_col = theme.colors.link.gpui();
        let subsup_col = theme.colors.quote_text.gpui();
        let inline_bg = theme.colors.code_inline_bg.gpui();
        let hl_bg = theme.colors.highlight_bg.gpui();

        let project = |raw: &str| {
            ProjectedLine::project_with_options(
                raw,
                0,
                &Selection::collapsed(0),
                LineProjectionOpts {
                    hide_prefix_when_inactive: true,
                    ..Default::default()
                },
            )
        };

        // 1. 降级上下标附加 sups/subs OpenType 特性并使用柔和主题色，可替换数字上下标不受影响
        let p_subsup = project("x<sup>2</sup> 词<sup>注</sup> 词<sub>说明</sub>");
        let (runs_subsup, _, _) = build_inline_markup_runs(
            &p_subsup,
            &base_font,
            &italic_font,
            &mono_font,
            text_color,
            &theme,
        );
        let sup_degraded = runs_subsup
            .iter()
            .find(|r| {
                r.font
                    .features
                    .0
                    .iter()
                    .any(|(t, v)| t == "sups" && *v == 1)
            })
            .expect("中文降级上标应附加 OpenType sups 特性");
        assert_eq!(sup_degraded.color, subsup_col);

        let sub_degraded = runs_subsup
            .iter()
            .find(|r| {
                r.font
                    .features
                    .0
                    .iter()
                    .any(|(t, v)| t == "subs" && *v == 1)
            })
            .expect("中文降级下标应附加 OpenType subs 特性");
        assert_eq!(sub_degraded.color, subsup_col);

        let replaced_count = runs_subsup
            .iter()
            .filter(|r| {
                r.font
                    .features
                    .0
                    .iter()
                    .any(|(t, _)| t == "sups" || t == "subs")
            })
            .count();
        assert_eq!(
            replaced_count, 2,
            "已 Unicode 替换的 `2` 不应再附加 sups/subs"
        );

        // 2. 链接内降级上标：保留链接色优先，同时仍附加 sups 特性
        let p_link_sup = project("[<sup>注</sup>](https://example.com)");
        let (runs_link_sup, clickable, urls) = build_inline_markup_runs(
            &p_link_sup,
            &base_font,
            &italic_font,
            &mono_font,
            text_color,
            &theme,
        );
        assert_eq!(clickable.len(), 1);
        assert_eq!(urls, vec!["https://example.com".to_string()]);
        let link_sup_run = runs_link_sup
            .iter()
            .find(|r| {
                r.font
                    .features
                    .0
                    .iter()
                    .any(|(t, v)| t == "sups" && *v == 1)
            })
            .expect("链接内降级上标应保留 sups 特性");
        assert_eq!(link_sup_run.color, link_col);

        // 3. 行内图片芯片：附加浅底色与链接色；外层高亮仍优先于图片芯片底色
        let p_img = project("前缀 ![徽章](badge.png) ==![高亮图](hl.png)==");
        let (runs_img, _, _) = build_inline_markup_runs(
            &p_img,
            &base_font,
            &italic_font,
            &mono_font,
            text_color,
            &theme,
        );
        assert!(
            runs_img.iter().any(|r| {
                r.color == link_col && r.background_color == Some(inline_bg.opacity(0.75))
            }),
            "行内图片芯片应带链接色和 0.75 不透明度的浅底色"
        );
        assert!(
            runs_img
                .iter()
                .any(|r| r.color == link_col && r.background_color == Some(hl_bg)),
            "高亮包裹行内图片芯片时高亮底色应优先于图片芯片底色"
        );
    }
}
