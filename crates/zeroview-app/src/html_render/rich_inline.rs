//! HTML 富行内混排状态机（文本、`<img>` 与 `<sub>`/`<sup>`）及行内样式辅助。

use super::HtmlRenderer;
use super::media_table::{
    extract_css_background_image_url, normalize_html_whitespace, parse_img_style_hints,
};
use crate::math_render::math_serif_font;
use crate::theme_ext::RgbaExt;
use gpui::{
    AnyElement, Font, FontStyle, FontWeight, Hsla, InteractiveElement, InteractiveText,
    IntoElement, MouseButton, SharedString, StrikethroughStyle, StyledText, TextAlign, TextRun,
    UnderlineStyle, div, prelude::*, px,
};
use std::ops::Range;
use zeroview_core::{HtmlAlign, HtmlNode, LineProjectionOpts, ProjectedLine, Selection};

impl<'a> HtmlRenderer<'a> {
    pub(super) fn flush_inline(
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
                        if matches!(tag.as_str(), "img" | "svg" | "object" | "embed") {
                            self.flush_text();
                            let content_w = self.renderer.content_w;
                            let link_href = st.url.as_ref().filter(|u| !u.is_empty()).cloned();
                            let has_active_link =
                                link_href.is_some() && self.renderer.on_link.is_some();
                            let rendered = match tag.as_str() {
                                "img" => self.renderer.render_img_element(
                                    node,
                                    content_w,
                                    self.inline_img_mode,
                                    has_active_link,
                                ),
                                "svg" => self.renderer.render_inline_svg_element(
                                    node,
                                    content_w,
                                    self.inline_img_mode,
                                    has_active_link,
                                ),
                                _ => self.renderer.render_embedded_media_node(
                                    node,
                                    content_w,
                                    self.inline_img_mode,
                                    has_active_link,
                                ),
                            };
                            if let Some(mut img_el) = rendered {
                                if let Some(href_owned) = link_href
                                    && let Some(on_link) = self.renderer.on_link.clone()
                                {
                                    let el_id = self.renderer.next_id();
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
                        if tag == "span"
                            && children.is_empty()
                            && let Some(style) = node.attr("style")
                            && let Some(bg_url) = extract_css_background_image_url(style)
                            && let HtmlNode::Element { attrs, .. } = node
                        {
                            self.flush_text();
                            let content_w = self.renderer.content_w;
                            let hints = parse_img_style_hints(attrs);
                            let title = node
                                .attr("aria-label")
                                .or_else(|| node.attr("title"))
                                .unwrap_or("");
                            if let Some(mut img_el) = self.renderer.render_image_from_src(
                                &bg_url,
                                title,
                                &hints,
                                content_w,
                                self.inline_img_mode,
                                false,
                            ) {
                                if self.inline_img_mode {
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
pub(super) enum ScriptKind {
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

pub(super) enum RichInlineItem {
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
pub(super) fn trim_rich_row_whitespace(row_items: &mut Vec<RichInlineItem>) {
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

/// 递归检测行内节点树是否包含 `<img>`/`<svg>`/`<object>`/`<embed>`/带背景图的空 `<span>`、`<sub>` 或 `<sup>`，仅命中时升级为富行内混排容器。
pub(super) fn nodes_need_rich_inline_flow(nodes: &[&HtmlNode]) -> bool {
    fn has_rich_node(node: &HtmlNode) -> bool {
        match node {
            HtmlNode::Element { tag, children, .. } => {
                matches!(
                    tag.as_str(),
                    "img" | "svg" | "object" | "embed" | "sub" | "sup"
                ) || (tag == "span"
                    && children.is_empty()
                    && node
                        .attr("style")
                        .and_then(extract_css_background_image_url)
                        .is_some())
                    || children.iter().any(has_rich_node)
            }
            HtmlNode::Text(_) | HtmlNode::Comment => false,
        }
    }
    nodes.iter().any(|n| has_rich_node(n))
}

/// 识别「单一独立图片/SVG/媒体」节点组（仅含 1 个媒体节点，或仅含 1 个 `<a>` 内嵌 1 个媒体节点，其余为空白/注释），
/// 返回其自身声明的对齐方式（穿透单层 `<a>` 优先读取内部节点的 `align`，未设时回退 `<a>` 的 `align`）。
pub(super) fn inspect_standalone_img(nodes: &[&HtmlNode]) -> Option<HtmlAlign> {
    let mut found: Option<HtmlAlign> = None;
    for node in nodes {
        match node {
            HtmlNode::Comment => {}
            HtmlNode::Text(t) if t.trim().is_empty() => {}
            HtmlNode::Element { tag, .. }
                if matches!(tag.as_str(), "img" | "svg" | "object" | "embed") =>
            {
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
                        HtmlNode::Element { tag: ctag, .. }
                            if matches!(ctag.as_str(), "img" | "svg" | "object" | "embed") =>
                        {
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
pub(super) fn trim_text_segment_edges(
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

pub(super) fn is_rendered_as_block(tag: &str) -> bool {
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
            | "video"
            | "audio"
            | "hr"
            | "dl"
    )
}
