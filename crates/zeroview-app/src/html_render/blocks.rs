//! HTML 块级容器、内嵌 Markdown 块级语法、代码块/Mermaid 卡片与徽章行渲染。

use super::badges::{
    BadgeLink, ShieldsBadgeFallback, is_hr_line, looks_like_markdown_block_or_badge,
    open_badge_target, parse_atx_heading, parse_badge_links_line, parse_list_line,
    parse_shields_badge, render_shields_badge_pill,
};
use super::inline_markup::render_inline_markup_text_selectable;
use super::media_table::{
    ImgStyleHints, extract_css_background_image_url, extract_picture_source_url,
    parse_img_style_hints,
};
use super::rich_inline::is_rendered_as_block;
use super::{HtmlRenderer, click_moved_past_drag_threshold};
use crate::icons::{UiIcon, ui_icon};
use crate::image_fast::{
    LocalImageState, RemoteOrDataImageState, fast_local_img, resolve_cached_local_image,
    resolve_cached_remote_or_data_image,
};
use crate::mermaid::{MermaidCacheState, lookup_cached_mermaid};
use crate::syntax::SyntaxEngine;
use crate::theme_ext::RgbaExt;
use gpui::{
    AnyElement, ClickEvent, FontWeight, InteractiveElement, IntoElement, TextRun, div, prelude::*,
    px,
};
use std::path::Path;
use zeroview_core::{HtmlAlign, HtmlNode};
use zeroview_export::{ImageSourceKind, classify_image_source};

impl<'a> HtmlRenderer<'a> {
    pub(super) fn render_children(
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
                let body_font = self.body_font.clone();
                let italic_font = self.italic_of(&body_font);
                let mono_font = self.mono_font.clone();
                let on_link = self.on_link.clone();
                let sel_ctx = self.selection_ctx.clone();
                let body = render_inline_markup_text_selectable(
                    ("html-md-quote", el_id),
                    quote_body,
                    body_font,
                    italic_font,
                    mono_font,
                    self.base_sz,
                    self.line_height_mult,
                    self.theme.colors.quote_text.gpui(),
                    self.theme,
                    align,
                    on_link,
                    sel_ctx.as_ref(),
                    &mut self.source_cursor,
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
                let body_font = self.body_font.clone();
                let italic_font = self.italic_of(&body_font);
                let mono_font = self.mono_font.clone();
                let on_link = self.on_link.clone();
                let sel_ctx = self.selection_ctx.clone();
                let body = render_inline_markup_text_selectable(
                    ("html-md-li", el_id),
                    item_body,
                    body_font,
                    italic_font,
                    mono_font,
                    self.base_sz,
                    self.line_height_mult,
                    self.theme.colors.text_primary.gpui(),
                    self.theme,
                    HtmlAlign::Default,
                    on_link,
                    sel_ctx.as_ref(),
                    &mut self.source_cursor,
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
        let mut mermaid_error: Option<std::sync::Arc<str>> = None;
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
                MermaidCacheState::Failed(reason) => {
                    if !reason.is_empty() {
                        mermaid_error = Some(reason);
                    }
                }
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

        let mut rendered_lines: Vec<AnyElement> = Vec::with_capacity(code_lines.len());
        for (idx, line) in code_lines.iter().enumerate() {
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
            let code_line_id = self.next_id();
            let line_el = self.render_text_element(
                ("html-code-line", code_line_id),
                text.to_string(),
                runs,
                Vec::new(),
                Vec::new(),
                font_sz,
                line_h,
                HtmlAlign::Default,
                false,
            );
            rendered_lines.push(
                div()
                    .w_full()
                    .min_w_0()
                    .font(mono.clone())
                    .text_size(px(font_sz))
                    .line_height(px(line_h))
                    .text_color(text_primary)
                    .child(line_el)
                    .into_any_element(),
            );
        }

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

        if let Some(reason) = mermaid_error {
            card = card.child(
                div()
                    .w_full()
                    .min_w_0()
                    .px_3()
                    .py_1p5()
                    .bg(self.theme.colors.danger.gpui_alpha(22))
                    .border_b_1()
                    .border_color(self.theme.colors.danger.gpui_alpha(84))
                    .text_xs()
                    .text_color(self.theme.colors.danger.gpui())
                    .child(format!("Mermaid 渲染失败：{reason}")),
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
        let italic_font = self.italic_of(&h_font);
        let mono_font = self.mono_font.clone();
        let on_link = self.on_link.clone();
        let sel_ctx = self.selection_ctx.clone();
        let inner = render_inline_markup_text_selectable(
            ("html-md-h", el_id),
            content,
            h_font,
            italic_font,
            mono_font,
            self.base_sz * scale,
            self.line_height_mult,
            color,
            self.theme,
            align,
            on_link,
            sel_ctx.as_ref(),
            &mut self.source_cursor,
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
                                    .id(("zv-html-badge-tex", el_id))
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
                        .on_click(move |ev: &ClickEvent, _, cx| {
                            if click_moved_past_drag_threshold(ev) {
                                return;
                            }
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
                        .on_click(move |ev: &ClickEvent, _, cx| {
                            if click_moved_past_drag_threshold(ev) {
                                return;
                            }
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
                let mut els = self.render_children(children, align);
                if els.is_empty()
                    && let Some(style) = node.attr("style")
                    && let Some(bg_url) = extract_css_background_image_url(style)
                    && let HtmlNode::Element { attrs, .. } = node
                {
                    let hints = parse_img_style_hints(attrs);
                    let title = node
                        .attr("aria-label")
                        .or_else(|| node.attr("title"))
                        .unwrap_or("");
                    if let Some(bg_el) = self.render_image_from_src(
                        &bg_url,
                        title,
                        &hints,
                        self.content_w,
                        false,
                        false,
                    ) {
                        els.push(bg_el);
                    }
                }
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
                                .on_click(move |ev: &ClickEvent, _, cx| {
                                    if click_moved_past_drag_threshold(ev) {
                                        return;
                                    }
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
                let img_child = children
                    .iter()
                    .find(|c| matches!(c, HtmlNode::Element { tag, .. } if tag == "img"));
                let (alt, hints) = match img_child {
                    Some(HtmlNode::Element { attrs, .. }) => (
                        img_child
                            .and_then(|n| n.attr("alt"))
                            .unwrap_or("")
                            .to_string(),
                        parse_img_style_hints(attrs),
                    ),
                    _ => (String::new(), ImgStyleHints::default()),
                };
                let chosen = extract_picture_source_url(children, self.theme.is_dark);
                let el = chosen.and_then(|src| {
                    self.render_image_from_src(&src, &alt, &hints, self.content_w, false, false)
                });
                let els: Vec<AnyElement> = match el {
                    Some(img_el) => vec![img_el],
                    None => {
                        let filtered: Vec<HtmlNode> = children
                            .iter()
                            .filter(
                                |c| !matches!(c, HtmlNode::Element { tag, .. } if tag == "source"),
                            )
                            .cloned()
                            .collect();
                        self.render_children(&filtered, align)
                    }
                };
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
            "video" | "audio" => {
                let media_el =
                    self.render_embedded_media_node(node, self.content_w, false, false)?;
                Some(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .when(align == HtmlAlign::Center, |d| d.items_center())
                        .when(align == HtmlAlign::Right, |d| d.items_end())
                        .child(media_el)
                        .into_any_element(),
                )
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
}
