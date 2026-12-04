use crate::icons::{UiIcon, ui_icon};
use crate::image_fast::{
    ImageProbeKey, LocalImageState, fast_local_img, resolve_cached_local_image, spawn_image_probes,
};
use crate::math_render::math_serif_font;
use crate::mermaid::{
    MermaidCacheState, MermaidRenderJob, lookup_cached_mermaid, spawn_mermaid_renders,
};
use crate::syntax::{HighlightJob, SyntaxEngine, spawn_highlight_jobs};
use crate::theme_ext::RgbaExt;
use gpui::{
    AnyElement, App, Context, Font, FontStyle, FontWeight, Hsla, InteractiveElement,
    InteractiveText, IntoElement, SharedString, StrikethroughStyle, StyledText, TextAlign, TextRun,
    TextSystem, UnderlineStyle, div, prelude::*, px,
};
use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use zeroview_core::{HtmlAlign, HtmlNode, ProjectedLine, Selection, parse_html_nodes};
use zeroview_theme::Theme;

/// 链接点击回调：由编辑器注入，统一处理锚点/相对路径/外链跳转。
pub type LinkClickHandler = std::rc::Rc<dyn Fn(&str, &mut App)>;

/// 若 `s` 开头为大小写不敏感的 `<br>` / `<br/>` / `<br />`（允许 `br` 与 `/`、`>` 间存在空白），
/// 返回该标签占用的字节长度。
fn match_br_tag(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.len() < 4 || bytes[0] != b'<' {
        return None;
    }
    if !bytes[1].eq_ignore_ascii_case(&b'b') || !bytes[2].eq_ignore_ascii_case(&b'r') {
        return None;
    }
    let mut i = 3;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'/' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
    }
    if i < bytes.len() && bytes[i] == b'>' {
        Some(i + 1)
    } else {
        None
    }
}

/// 查找与位置 `open_end` 处长为 `ticks` 的开反引号相匹配的闭合反引号结束偏移。
/// 按 CommonMark 规范，仅当后续出现恰好 `ticks` 个连续反引号时才视为闭合。
fn find_closing_code_span(bytes: &[u8], open_end: usize, ticks: usize) -> Option<usize> {
    let mut i = open_end;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            if i - start == ticks {
                return Some(i);
            }
        } else {
            i += 1;
        }
    }
    None
}

/// 按行内代码跨度外的 `<br>` / `<br/>` / `<br />`（大小写不敏感）拆分表格单元格内容。
/// 若无任何可拆 `<br>` 返回 `vec![raw]`；若尾部为 `<br>` 则末尾包含 `""` 以展示尾随空行。
pub(crate) fn split_table_cell_br_lines(raw: &str) -> Vec<&str> {
    let bytes = raw.as_bytes();
    let mut lines = Vec::new();
    let mut seg_start = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        match bytes[i] {
            // 仅跳过行内代码外的 `\\` 与 `` \` ``，避免行末 `\`（如 `C:\Users\<br>docs`）误吞后续 `<br>`
            b'\\' => {
                if i + 1 < bytes.len() && matches!(bytes[i + 1], b'\\' | b'`') {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            b'`' => {
                let tick_start = i;
                while i < bytes.len() && bytes[i] == b'`' {
                    i += 1;
                }
                let ticks = i - tick_start;
                if let Some(close_end) = find_closing_code_span(bytes, i, ticks) {
                    i = close_end;
                }
            }
            b'<' => {
                if let Some(tag_len) = match_br_tag(&raw[i..]) {
                    lines.push(&raw[seg_start..i]);
                    i += tag_len;
                    seg_start = i;
                } else {
                    i += 1;
                }
            }
            _ => {
                i += raw[i..].chars().next().map_or(1, char::len_utf8);
            }
        }
    }

    lines.push(&raw[seg_start..]);
    lines
}

/// 渲染单行 Markdown/HTML 行内片段，供 `render_inline_markup_text` 单行直通与多行 `<br>` 子行复用。
#[allow(clippy::too_many_arguments)]
fn render_single_inline_markup_line(
    id_base: (&'static str, usize),
    raw: &str,
    font: Font,
    italic_font: Font,
    mono_font: Font,
    font_size: f32,
    line_height_mult: f32,
    text_color: Hsla,
    theme: &Theme,
    align: HtmlAlign,
    on_link: Option<LinkClickHandler>,
) -> AnyElement {
    let projected = ProjectedLine::project_with_mode(
        raw,
        0,
        0,
        true,
        &Selection::collapsed(0),
        false,
        0,
        false,
    );
    if projected.display_text.is_empty() {
        return div()
            .w_full()
            .min_w_0()
            .min_h(px(font_size * line_height_mult))
            .into_any_element();
    }

    let mut runs = Vec::with_capacity(projected.runs.len().max(1));
    let mut clickable_ranges = Vec::new();
    let mut urls = Vec::new();
    let link_col = theme.colors.link.gpui();
    let inline_bg = theme.colors.code_inline_bg.gpui();
    let hl_bg = theme.colors.highlight_bg.gpui();

    for prun in &projected.runs {
        let len = prun.display_range.len();
        if len == 0 {
            continue;
        }
        let st = &prun.style;
        let mut f = if st.code {
            mono_font.clone()
        } else if st.math {
            let mut mf = math_serif_font();
            mf.style = FontStyle::Italic;
            mf
        } else {
            font.clone()
        };
        if st.italic && !st.code && !st.math {
            f = italic_font.clone();
        } else if st.italic {
            f.style = FontStyle::Italic;
        }
        if st.bold {
            f.weight = FontWeight::BOLD;
        }
        let color = if st.link_url.is_some() {
            link_col
        } else {
            text_color
        };
        let bg = if st.highlight {
            Some(hl_bg)
        } else if st.code {
            Some(inline_bg)
        } else {
            None
        };
        let underline = if st.link_url.is_some() {
            Some(UnderlineStyle {
                thickness: px(1.0),
                color: Some(link_col),
                wavy: false,
            })
        } else if st.underline {
            Some(UnderlineStyle {
                thickness: px(1.0),
                color: Some(color),
                wavy: false,
            })
        } else {
            None
        };
        let strikethrough = if st.strikethrough {
            Some(StrikethroughStyle {
                thickness: px(1.2),
                color: None,
            })
        } else {
            None
        };
        if let Some(u) = &st.link_url {
            clickable_ranges.push(prun.display_range.clone());
            urls.push(u.clone());
        }
        runs.push(TextRun {
            len,
            font: f,
            color,
            background_color: bg,
            underline,
            strikethrough,
        });
    }

    let text: SharedString = projected.display_text.into();
    if runs.is_empty() {
        runs.push(TextRun {
            len: text.len(),
            font: font.clone(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    let styled = StyledText::new(text).with_runs(runs);
    let inner: AnyElement = match on_link {
        Some(on_link) if !clickable_ranges.is_empty() => InteractiveText::new(id_base, styled)
            .on_click(clickable_ranges, move |ix, _, cx| {
                if let Some(u) = urls.get(ix)
                    && !u.is_empty()
                {
                    on_link(u, cx);
                }
            })
            // 悬停字符变化时重绘，链接上的手型光标才能及时出现/消失。
            .on_hover(|_, _, window, _| window.refresh())
            .into_any_element(),
        _ => styled.into_any_element(),
    };

    div()
        .w_full()
        .min_w_0()
        .font(font)
        .text_size(px(font_size))
        .line_height(px(font_size * line_height_mult))
        .text_color(text_color)
        .when(align == HtmlAlign::Center, |d| {
            d.text_align(TextAlign::Center)
        })
        .when(align == HtmlAlign::Right, |d| {
            d.text_align(TextAlign::Right)
        })
        .child(inner)
        .into_any_element()
}

/// 渲染单行或包含 `<br>` 多行的表格单元格 / Markdown 行内片段。
/// 无 `<br>` 时保持既有单行直通零额外开销；拆分出多行时垂直堆叠并隔离各子行元素 ID。
#[allow(clippy::too_many_arguments)]
pub fn render_inline_markup_text(
    id_base: (&'static str, usize),
    raw: &str,
    font: Font,
    italic_font: Font,
    mono_font: Font,
    font_size: f32,
    line_height_mult: f32,
    text_color: Hsla,
    theme: &Theme,
    align: HtmlAlign,
    on_link: Option<LinkClickHandler>,
) -> AnyElement {
    let lines = split_table_cell_br_lines(raw);
    if lines.len() <= 1 {
        return render_single_inline_markup_line(
            id_base,
            lines.first().copied().unwrap_or(raw),
            font,
            italic_font,
            mono_font,
            font_size,
            line_height_mult,
            text_color,
            theme,
            align,
            on_link,
        );
    }

    // 置最高位以彻底隔离多行子行 ID 与单行单元格 ID 空间，防止 InteractiveText 碰撞
    const MULTILINE_SUB_ID_BIT: usize = 1usize << (usize::BITS - 1);
    let children: Vec<AnyElement> = lines
        .into_iter()
        .enumerate()
        .map(|(sub_ix, segment)| {
            let mixed = id_base.1.wrapping_mul(0x9E37_79B9).wrapping_add(sub_ix);
            let sub_id = (id_base.0, MULTILINE_SUB_ID_BIT | (mixed & !MULTILINE_SUB_ID_BIT));
            render_single_inline_markup_line(
                sub_id,
                segment,
                font.clone(),
                italic_font.clone(),
                mono_font.clone(),
                font_size,
                line_height_mult,
                text_color,
                theme,
                align,
                on_link.clone(),
            )
        })
        .collect();

    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .children(children)
        .into_any_element()
}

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
    on_toggle_details: std::rc::Rc<dyn Fn(u64, &mut App) + 'static>,
    /// 仅在按住跳转修饰键时由编辑器注入，未注入时链接不可点击。
    on_link: Option<LinkClickHandler>,
    pending_probes: Vec<ImageProbeKey>,
    pending_highlights: Vec<HighlightJob>,
    pending_mermaid: Vec<MermaidRenderJob>,
}

impl<'a> HtmlRenderer<'a> {
    #[allow(dead_code)]
    pub fn render_block<V: 'static>(
        raw: &str,
        theme: &'a Theme,
        body_font: Font,
        mono_font: Font,
        base_sz: f32,
        line_height_mult: f32,
        content_w: f32,
        doc_path: Option<&'a Path>,
        block_ix: usize,
        toggled_details: &'a HashSet<u64>,
        cx: &Context<V>,
        on_toggle: impl Fn(&mut V, u64) + 'static,
        on_link: Option<LinkClickHandler>,
    ) -> AnyElement {
        let nodes = parse_html_nodes(raw);
        Self::render_block_nodes(
            &nodes,
            theme,
            body_font,
            mono_font,
            base_sz,
            line_height_mult,
            content_w,
            doc_path,
            block_ix,
            toggled_details,
            cx,
            on_toggle,
            on_link,
        )
    }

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
        cx: &Context<V>,
        on_toggle: impl Fn(&mut V, u64) + 'static,
        on_link: Option<LinkClickHandler>,
    ) -> AnyElement {
        let entity = cx.entity().downgrade();
        let toggle_rc: std::rc::Rc<dyn Fn(u64, &mut App)> = std::rc::Rc::new(move |key, app| {
            if let Some(e) = entity.upgrade() {
                let _ = e.update(app, |view, cx| {
                    on_toggle(view, key);
                    cx.notify();
                });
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
            on_link,
            pending_probes: Vec::new(),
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
                self.pending_highlights.push(job);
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
            let local_state =
                resolve_cached_local_image(self.doc_path, &b.img_url, &mut self.pending_probes);

            if let LocalImageState::Ready {
                path: local_path,
                size,
            } = local_state
            {
                let doc_dir = self
                    .doc_path
                    .and_then(|p| p.parent())
                    .map(Path::to_path_buf);
                let badge_h = 20.0f32;
                let badge_w = size
                    .and_then(|(w, h)| (h > 0).then(|| badge_h * w as f32 / h as f32))
                    .filter(|w| *w > 1.0);
                let mut badge_img = fast_local_img(local_path).h(px(badge_h)).rounded(px(3.0));
                if let Some(w) = badge_w {
                    badge_img = badge_img.w(px(w));
                }
                row = row.child(
                    div()
                        .id(("html-badge-img", el_id))
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            open_badge_target(&href, doc_dir.as_deref(), cx);
                        })
                        .child(badge_img),
                );
            } else {
                let (label_part, msg_part, badge_color) = parse_shields_badge(&b.img_url, &b.alt);
                // shields.io `flat` 风格：左侧深灰标签 + 右侧彩色值，无圆点、无描边。
                let value_bg = badge_color.unwrap_or(0x2F81F7);
                let doc_dir = self
                    .doc_path
                    .and_then(|p| p.parent())
                    .map(Path::to_path_buf);
                let badge_sz = px((self.base_sz * 0.68).clamp(10.0, 13.0));
                let mut pill = div()
                    .id(("html-badge", el_id))
                    .h(px(20.0))
                    .rounded(px(3.0))
                    // shields.io 用无衬线字体，跟随博客主题的衬线体会显得发胖。
                    .font_family(self.theme.sans_font.clone())
                    .overflow_hidden()
                    .flex()
                    .flex_row()
                    .items_center()
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.85))
                    .on_click(move |_, _, cx| {
                        open_badge_target(&href, doc_dir.as_deref(), cx);
                    })
                    .child(
                        div()
                            .h_full()
                            .px(px(6.0))
                            .flex()
                            .items_center()
                            .bg(gpui::rgb(0x555555))
                            .text_size(badge_sz)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(gpui::white())
                            .child(label_part),
                    );
                if let Some(msg) = msg_part {
                    let fg = badge_value_text_color(value_bg);
                    pill = pill.child(
                        div()
                            .h_full()
                            .px(px(6.0))
                            .flex()
                            .items_center()
                            .bg(gpui::rgb(value_bg))
                            .text_size(badge_sz)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(gpui::rgb(fg))
                            .child(msg),
                    );
                }
                row = row.child(pill);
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
                    {
                        if ctag == "li" {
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
                    if summary_nodes.is_none() {
                        if let HtmlNode::Element {
                            tag: ctag,
                            children: sc,
                            ..
                        } = child
                        {
                            if ctag == "summary" {
                                summary_nodes = Some(sc.clone());
                                continue;
                            }
                        }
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
            "img" => self.render_html_img(node, align),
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

    fn render_html_img(&mut self, node: &HtmlNode, align: HtmlAlign) -> Option<AnyElement> {
        let src = node.attr("src")?.trim();
        let alt = node.attr("alt").unwrap_or("").trim().to_string();
        let req_w = node
            .attr("width")
            .and_then(parse_dim_hint)
            .or_else(|| style_dim_hint(node, "width"));
        let req_h = node
            .attr("height")
            .and_then(parse_dim_hint)
            .or_else(|| style_dim_hint(node, "height"));
        let img_align = match node.align() {
            HtmlAlign::Default => align,
            other => other,
        };

        let local_state = resolve_cached_local_image(self.doc_path, src, &mut self.pending_probes);
        let content = match local_state {
            LocalImageState::Ready { path, size } => {
                self.render_local_image(&path, size, req_w, req_h)
            }
            LocalImageState::Loading => {
                let label = if alt.is_empty() {
                    format!("加载图片中: {src}")
                } else {
                    format!("加载图片中: {alt}")
                };
                div()
                    .px_3()
                    .py_1p5()
                    .rounded(px(4.0))
                    .bg(self.theme.colors.code_bg.gpui())
                    .border_1()
                    .border_color(self.theme.colors.border_subtle.gpui())
                    .text_xs()
                    .text_color(self.theme.colors.text_muted.gpui())
                    .child(label)
                    .into_any_element()
            }
            LocalImageState::Missing if src.starts_with("http://") || src.starts_with("https://") => {
                let (label, msg, dot) =
                    parse_shields_badge(src, if alt.is_empty() { "image" } else { &alt });
                let dot_rgba = dot.unwrap_or(0x4A90D9);
                div()
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(self.theme.colors.border_subtle.gpui())
                    .bg(self.theme.colors.code_bg.gpui())
                    .px_2p5()
                    .py_1()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .w(px(7.0))
                            .h(px(7.0))
                            .rounded(px(4.0))
                            .bg(gpui::rgb(dot_rgba)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(self.theme.colors.text_secondary.gpui())
                            .child(if let Some(m) = msg {
                                format!("{label}: {m}")
                            } else {
                                label
                            }),
                    )
                    .into_any_element()
            }
            LocalImageState::Missing => {
                let label = if alt.is_empty() {
                    format!("[图片: {src}]")
                } else {
                    format!("[图片: {alt} ({src})]")
                };
                div()
                    .px_3()
                    .py_1p5()
                    .rounded(px(4.0))
                    .bg(self.theme.colors.code_bg.gpui())
                    .border_1()
                    .border_color(self.theme.colors.border_subtle.gpui())
                    .text_xs()
                    .text_color(self.theme.colors.text_muted.gpui())
                    .child(label)
                    .into_any_element()
            }
        };

        Some(
            div()
                .w_full()
                .min_w_0()
                .my_2()
                .flex()
                .flex_col()
                .when(img_align == HtmlAlign::Center, |d| d.items_center())
                .when(img_align == HtmlAlign::Right, |d| d.items_end())
                .child(content)
                .into_any_element(),
        )
    }

    /// 按原始宽高比算出显式宽高再上传图片。
    /// 只给 max_w 时 GPUI 会按自然尺寸占位高度，横向缩放后便留下大片空白。
    fn render_local_image(
        &self,
        path: &Path,
        intrinsic: Option<(u32, u32)>,
        req_w: Option<DimHint>,
        req_h: Option<DimHint>,
    ) -> AnyElement {
        let max_w = self.content_w.max(160.0);
        let width = match req_w {
            Some(DimHint::Px(v)) => v,
            Some(DimHint::Percent(p)) => max_w * p / 100.0,
            None => intrinsic.map(|(w, _)| w as f32).unwrap_or(max_w).min(max_w),
        };
        let width = width.clamp(16.0, max_w);
        let height = match req_h {
            Some(DimHint::Px(v)) => Some(v),
            Some(DimHint::Percent(p)) => Some(width * p / 100.0),
            None => intrinsic.and_then(|(iw, ih)| (iw > 0).then(|| width * ih as f32 / iw as f32)),
        };

        let mut img_el = fast_local_img(path.to_path_buf())
            .w(px(width))
            .rounded(px(6.0));
        if let Some(h) = height.filter(|h| *h > 0.0) {
            img_el = img_el.h(px(h.min(2400.0)));
        }
        img_el.into_any_element()
    }

    fn render_html_table(
        &mut self,
        table_node: &HtmlNode,
        inherited_align: HtmlAlign,
    ) -> Option<AnyElement> {
        struct CellData<'a> {
            is_header: bool,
            align: HtmlAlign,
            /// `<td width="50%">` / `style="width:50%"` 声明的列宽。
            width: Option<DimHint>,
            nodes: &'a [HtmlNode],
        }
        let mut rows: Vec<Vec<CellData<'_>>> = Vec::new();

        fn collect_rows<'a>(node: &'a HtmlNode, in_thead: bool, out: &mut Vec<Vec<CellData<'a>>>) {
            let HtmlNode::Element { tag, children, .. } = node else {
                return;
            };
            match tag.as_str() {
                "thead" => {
                    for c in children {
                        collect_rows(c, true, out);
                    }
                }
                "tbody" | "tfoot" => {
                    for c in children {
                        collect_rows(c, false, out);
                    }
                }
                "tr" => {
                    let mut cells = Vec::new();
                    for c in children {
                        if let HtmlNode::Element {
                            tag: ctag,
                            children: cc,
                            ..
                        } = c
                        {
                            if ctag == "th" || ctag == "td" {
                                cells.push(CellData {
                                    is_header: in_thead || ctag == "th",
                                    align: c.align(),
                                    width: c
                                        .attr("width")
                                        .and_then(parse_dim_hint)
                                        .or_else(|| style_dim_hint(c, "width")),
                                    nodes: cc.as_slice(),
                                });
                            }
                        }
                    }
                    if !cells.is_empty() {
                        out.push(cells);
                    }
                }
                _ => {
                    for c in children {
                        collect_rows(c, in_thead, out);
                    }
                }
            }
        }

        if let HtmlNode::Element { children, .. } = table_node {
            for c in children {
                collect_rows(c, false, &mut rows);
            }
        }
        if rows.is_empty() {
            return None;
        }

        let max_cols = rows.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
        let border = self.theme.colors.border.gpui();
        let header_bg = self.theme.colors.table_header_bg.gpui();
        let stripe_bg = self.theme.colors.table_stripe_bg.gpui();
        let text_primary = self.theme.colors.text_primary.gpui();

        fn html_nodes_char_len(nodes: &[HtmlNode]) -> usize {
            nodes
                .iter()
                .map(|n| match n {
                    HtmlNode::Text(s) => s
                        .chars()
                        .map(|c| if c.is_ascii() { 1 } else { 2 })
                        .sum::<usize>(),
                    HtmlNode::Element { children, .. } => html_nodes_char_len(children),
                    HtmlNode::Comment => 0,
                })
                .sum()
        }

        let mut col_widths = vec![84.0f32; max_cols];
        // `<td width="50%">` 这类显式列宽优先：图片网格（README 截图墙）全靠它排版。
        let mut col_fracs = vec![0.0f32; max_cols];
        let mut has_frac = false;
        for row in &rows {
            for (col_ix, cell) in row.iter().enumerate().take(max_cols) {
                if col_fracs[col_ix] > 0.0 {
                    continue;
                }
                match cell.width {
                    Some(DimHint::Percent(p)) => {
                        col_fracs[col_ix] = (p / 100.0).clamp(0.02, 1.0);
                        has_frac = true;
                    }
                    Some(DimHint::Px(p)) => {
                        col_fracs[col_ix] = (p / self.content_w.max(1.0)).clamp(0.02, 1.0);
                        has_frac = true;
                    }
                    None => {}
                }
            }
        }
        if has_frac {
            let specified: f32 = col_fracs.iter().sum();
            let unspecified = col_fracs.iter().filter(|f| **f <= 0.0).count();
            let remaining = (1.0 - specified).max(0.0);
            let per_rest = if unspecified > 0 {
                remaining / unspecified as f32
            } else {
                0.0
            };
            for frac in &mut col_fracs {
                if *frac <= 0.0 {
                    *frac = per_rest.max(1.0 / max_cols as f32);
                }
            }
        }
        for row in &rows {
            for col_ix in 0..max_cols {
                if let Some(cell) = row.get(col_ix) {
                    let w = html_nodes_char_len(cell.nodes) + if cell.is_header { 2 } else { 0 };
                    let est =
                        (w.clamp(4, 52) as f32 * (self.base_sz * 0.64) + 34.0).clamp(84.0, 340.0);
                    if est > col_widths[col_ix] {
                        col_widths[col_ix] = est;
                    }
                }
            }
        }
        let total_est: f32 = col_widths.iter().sum::<f32>().max(1.0);
        let wide_table = max_cols >= 7;

        let mut table_box = div()
            .w_full()
            .when(wide_table, |d| d.min_w(px(total_est)))
            .min_w_0()
            .flex()
            .flex_col();
        let mut row_idx = 0usize;
        for row in rows {
            let row_is_header = row.iter().all(|c| c.is_header);
            let mut row_div = div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_row()
                .when(row_is_header, |d| d.bg(header_bg))
                .when(!row_is_header && row_idx % 2 == 1, |d| d.bg(stripe_bg))
                .border_b_1()
                .border_color(border);
            if !row_is_header {
                row_idx += 1;
            }
            for col_ix in 0..max_cols {
                let cell = row.get(col_ix);
                let cell_align = cell
                    .map(|c| c.align)
                    .filter(|&a| a != HtmlAlign::Default)
                    .unwrap_or(inherited_align);
                let is_hdr = cell.is_some_and(|c| c.is_header);
                let weight = if is_hdr {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                };
                let frac = if has_frac {
                    col_fracs[col_ix]
                } else {
                    col_widths[col_ix] / total_est
                };
                // 单元格内的百分比图片要按列宽换算，而不是整页列宽。
                let saved_w = self.content_w;
                self.content_w = (saved_w * frac - 24.0).max(80.0);
                let cell_el = if let Some(c) = cell {
                    let has_block = c.nodes.iter().any(
                        |n| matches!(n, HtmlNode::Element { tag, .. } if is_rendered_as_block(tag)),
                    );
                    if has_block {
                        let rendered_cell = self.render_children(c.nodes, cell_align);
                        if rendered_cell.is_empty() {
                            div().child(" ").into_any_element()
                        } else {
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .when(cell_align == HtmlAlign::Center, |d| d.items_center())
                                .when(cell_align == HtmlAlign::Right, |d| d.items_end())
                                .children(rendered_cell)
                                .into_any_element()
                        }
                    } else if cell_is_caption(c.nodes) {
                        // `<sub>` / `<small>` 图注：小号灰字，贴近 GitHub / Zed 的图注排版。
                        let refs: Vec<&HtmlNode> = c.nodes.iter().collect();
                        self.flush_inline(
                            &refs,
                            cell_align,
                            self.base_sz * 0.82,
                            FontWeight::NORMAL,
                            self.theme.colors.text_muted.gpui(),
                        )
                        .unwrap_or_else(|| div().child(" ").into_any_element())
                    } else {
                        let refs: Vec<&HtmlNode> = c.nodes.iter().collect();
                        self.flush_inline(
                            &refs,
                            cell_align,
                            self.base_sz * 0.92,
                            weight,
                            text_primary,
                        )
                        .unwrap_or_else(|| div().child(" ").into_any_element())
                    }
                } else {
                    div().child(" ").into_any_element()
                };
                self.content_w = saved_w;
                let cell_box = div()
                    .px_3()
                    .py_2()
                    .overflow_hidden()
                    .when(col_ix > 0, |d| d.border_l_1().border_color(border))
                    .child(cell_el);
                let cell_box = if wide_table {
                    cell_box.w(px(col_widths[col_ix])).flex_shrink_0()
                } else {
                    cell_box.w(gpui::relative(frac)).min_w(px(48.0))
                };
                row_div = row_div.child(cell_box);
            }
            table_box = table_box.child(row_div);
        }

        let scroll_id = self.next_id();
        Some(
            div()
                .id(("html-table-scroll", scroll_id))
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .my_3()
                .rounded(px(4.0))
                .border_1()
                .border_color(border)
                .when(wide_table, |d| d.overflow_x_scroll())
                .when(!wide_table, |d| d.overflow_hidden())
                .child(table_box)
                .into_any_element(),
        )
    }

    fn flush_inline(
        &mut self,
        nodes: &[&HtmlNode],
        align: HtmlAlign,
        font_size: f32,
        base_weight: FontWeight,
        base_color: Hsla,
    ) -> Option<AnyElement> {
        #[derive(Clone)]
        struct StyleState {
            bold: bool,
            italic: bool,
            underline: bool,
            strike: bool,
            code: bool,
            mark: bool,
            url: Option<String>,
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

        fn walk(
            node: &HtmlNode,
            st: &StyleState,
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
                    // Collapse source newlines inside HTML paragraphs cleanly like HTML browsers
                    let normalized = normalize_html_whitespace(
                        t,
                        text.is_empty() || text.ends_with([' ', '\n']),
                    );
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

                    // Render inline Markdown spans (`**bold**`, `*italic*`, `` `code` ``, `[link](url)`) inside HTML text
                    let projected = ProjectedLine::project_with_mode(
                        &normalized,
                        0,
                        0,
                        true,
                        &Selection::collapsed(0),
                        false,
                        0,
                        false,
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
                HtmlNode::Element { tag, children, .. } => {
                    if tag == "br" {
                        let start = text.len();
                        text.push('\n');
                        runs.push(TextRun {
                            len: 1,
                            font: body_font.clone(),
                            color: base_color,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        });
                        let _ = start;
                        return;
                    }
                    if tag == "img" {
                        let alt = node
                            .attr("alt")
                            .or_else(|| node.attr("src"))
                            .unwrap_or("image");
                        let chip = format!("[{alt}]");
                        let start = text.len();
                        text.push_str(&chip);
                        runs.push(TextRun {
                            len: text.len() - start,
                            font: body_font.clone(),
                            color: link_col,
                            background_color: Some(code_bg),
                            underline: None,
                            strikethrough: None,
                        });
                        return;
                    }
                    let mut next = st.clone();
                    match tag.as_str() {
                        "b" | "strong" => next.bold = true,
                        "i" | "em" => next.italic = true,
                        "u" | "ins" => next.underline = true,
                        "s" | "del" | "strike" => next.strike = true,
                        "code" | "kbd" | "samp" => next.code = true,
                        "mark" => next.mark = true,
                        "a" => {
                            if let Some(href) = node.attr("href") {
                                next.url = Some(href.to_string());
                            }
                        }
                        _ => {}
                    }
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

        let init = StyleState {
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            code: false,
            mark: false,
            url: None,
        };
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

        // Trim trailing whitespace-only runs
        while text.ends_with([' ', '\n']) && !runs.is_empty() {
            text.pop();
            let last = runs.last_mut().unwrap();
            if last.len > 1 {
                last.len -= 1;
            } else {
                runs.pop();
            }
        }
        if text.trim().is_empty() {
            return None;
        }

        for r in &mut clickable_ranges {
            r.start = r.start.min(text.len());
            r.end = r.end.min(text.len());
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
            | "img"
            | "hr"
            | "dl"
    )
}

#[derive(Clone, Debug)]
struct BadgeLink {
    alt: String,
    img_url: String,
    href: String,
}

fn looks_like_markdown_block_or_badge(trimmed: &str) -> bool {
    parse_atx_heading(trimmed).is_some()
        || is_hr_line(trimmed)
        || parse_badge_links_line(trimmed).is_some()
        || trimmed.starts_with('>')
        || parse_list_line(trimmed).is_some()
}

fn parse_atx_heading(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &trimmed[hashes..];
        if rest.starts_with(' ') || rest.starts_with('\t') {
            return Some((hashes as u8, rest.trim()));
        }
    }
    None
}

fn is_hr_line(trimmed: &str) -> bool {
    let no_ws: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if no_ws.len() < 3 {
        return false;
    }
    let first = no_ws.chars().next().unwrap();
    matches!(first, '-' | '*' | '_') && no_ws.chars().all(|c| c == first)
}

fn parse_list_line(trimmed: &str) -> Option<(String, &str)> {
    for prefix in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let body = rest.trim_start();
            if let Some(task_rest) = body.strip_prefix("[ ] ") {
                return Some(("☐".to_string(), task_rest));
            }
            if let Some(task_rest) = body
                .strip_prefix("[x] ")
                .or_else(|| body.strip_prefix("[X] "))
            {
                return Some(("☑".to_string(), task_rest));
            }
            return Some(("•".to_string(), body));
        }
    }
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && digits <= 4 {
        let rest = &trimmed[digits..];
        if let Some(body) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some((format!("{}.", &trimmed[..digits]), body.trim_start()));
        }
    }
    None
}

fn parse_badge_links_line(trimmed: &str) -> Option<Vec<BadgeLink>> {
    if !trimmed.starts_with("[![") {
        return None;
    }
    let mut badges = Vec::new();
    let mut rest = trimmed;
    while !rest.is_empty() {
        rest = rest.trim_start();
        if !rest.starts_with("[![") {
            return None;
        }
        let after_img_open = &rest[3..];
        let alt_end = find_matching_bracket(after_img_open)?;
        let alt = after_img_open[..alt_end].trim().to_string();
        let after_alt = &after_img_open[alt_end + 1..];
        if !after_alt.starts_with('(') {
            return None;
        }
        let img_paren_end = find_matching_paren(&after_alt[1..])?;
        let img_url = after_alt[1..1 + img_paren_end].trim().to_string();
        let after_img = &after_alt[1 + img_paren_end + 1..];
        if !after_img.starts_with("](") {
            return None;
        }
        let href_start = &after_img[2..];
        let href_paren_end = find_matching_paren(href_start)?;
        let href = href_start[..href_paren_end].trim().to_string();
        badges.push(BadgeLink { alt, img_url, href });
        rest = &href_start[href_paren_end + 1..];
    }
    (!badges.is_empty()).then_some(badges)
}

fn find_matching_bracket(s: &str) -> Option<usize> {
    let mut depth = 1usize;
    let mut i = 0usize;
    while i < s.len() {
        let ch = s[i..].chars().next()?;
        if ch == '\\' && i + 1 < s.len() {
            let nl = s[i + 1..].chars().next().map(|c| c.len_utf8()).unwrap_or(0);
            i += 1 + nl;
            continue;
        }
        if ch == '[' {
            depth += 1;
        } else if ch == ']' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += ch.len_utf8();
    }
    None
}

fn find_matching_paren(s: &str) -> Option<usize> {
    let mut depth = 1usize;
    let mut i = 0usize;
    while i < s.len() {
        let ch = s[i..].chars().next()?;
        if ch == '\\' && i + 1 < s.len() {
            let nl = s[i + 1..].chars().next().map(|c| c.len_utf8()).unwrap_or(0);
            i += 1 + nl;
            continue;
        }
        if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += ch.len_utf8();
    }
    None
}

fn parse_shields_badge(img_url: &str, alt: &str) -> (String, Option<String>, Option<u32>) {
    if let Some(pos) = img_url.find("/badge/") {
        let after = &img_url[pos + 7..];
        let path_part = after.split('?').next().unwrap_or(after);
        let path_part = path_part
            .strip_suffix(".svg")
            .or_else(|| path_part.strip_suffix(".png"))
            .unwrap_or(path_part);
        // Shields syntax uses single `-` separator and `--` for literal `-`
        let segs = split_shields_segments(path_part);
        if segs.len() >= 3 {
            let color = parse_hex_color(segs.last().unwrap());
            let label = decode_shields_text(segs[0]);
            let msg = decode_shields_text(&segs[1..segs.len() - 1].join("-"));
            return (
                if label.is_empty() {
                    alt.to_string()
                } else {
                    label
                },
                (!msg.is_empty()).then_some(msg),
                color,
            );
        } else if segs.len() == 2 {
            let color = parse_hex_color(segs[1]);
            let label = decode_shields_text(segs[0]);
            return (
                if label.is_empty() {
                    alt.to_string()
                } else {
                    label
                },
                None,
                color,
            );
        }
    }
    (
        if alt.is_empty() {
            "badge".to_string()
        } else {
            alt.to_string()
        },
        None,
        None,
    )
}

fn split_shields_segments(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let bytes = input.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'-' {
            if bytes.get(i + 1) == Some(&b'-') {
                i += 2;
                continue;
            }
            parts.push(&input[start..i]);
            i += 1;
            start = i;
            continue;
        }
        i += 1;
    }
    parts.push(&input[start..]);
    parts
}

fn decode_shields_text(raw: &str) -> String {
    let unescaped = raw
        .replace("--", "-")
        .replace("__", "\x00")
        .replace('_', " ")
        .replace('\x00', "_");
    percent_decode_simple(&unescaped)
}

fn percent_decode_simple(raw: &str) -> String {
    let mut bytes = Vec::with_capacity(raw.len());
    let src = raw.as_bytes();
    let mut i = 0usize;
    while i < src.len() {
        if src[i] == b'%' && i + 2 < src.len() {
            if let Ok(hex) = std::str::from_utf8(&src[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    bytes.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        bytes.push(src[i]);
        i += 1;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn parse_hex_color(s: &str) -> Option<u32> {
    let hex = s.trim().trim_start_matches('#');
    if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        u32::from_str_radix(hex, 16).ok()
    } else if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut expanded = String::with_capacity(6);
        for c in hex.chars() {
            expanded.push(c);
            expanded.push(c);
        }
        u32::from_str_radix(&expanded, 16).ok()
    } else {
        None
    }
}

/// shields.io 按背景亮度自动选黑/白字，保持徽章在亮色与暗色主题下都可读。
fn badge_value_text_color(bg: u32) -> u32 {
    let r = ((bg >> 16) & 0xFF) as f32;
    let g = ((bg >> 8) & 0xFF) as f32;
    let b = (bg & 0xFF) as f32;
    let luminance = 0.299 * r + 0.587 * g + 0.114 * b;
    if luminance > 165.0 {
        0x1F2328
    } else {
        0xFFFFFF
    }
}

fn open_badge_target(href: &str, doc_dir: Option<&Path>, cx: &mut App) {
    if href.is_empty() {
        return;
    }
    if href.starts_with("http://") || href.starts_with("https://") || href.starts_with("mailto:") {
        cx.open_url(href);
        return;
    }
    if let Some(dir) = doc_dir {
        let candidate = dir.join(href.trim_start_matches("./"));
        let href_owned = href.to_string();
        cx.spawn(async move |cx| {
            let opened = crate::io_pool::run_blocking_io(move || {
                if candidate.exists() {
                    let _ = open_path_with_default(&candidate);
                    true
                } else {
                    false
                }
            })
            .await;
            if !opened {
                let _ = cx.update(|app| app.open_url(&href_owned));
            }
        })
        .detach();
        return;
    }
    cx.open_url(href);
}

#[cfg(target_os = "windows")]
fn open_path_with_default(path: &Path) -> std::io::Result<()> {
    std::process::Command::new("cmd")
        .args(["/C", "start", "", &path.to_string_lossy()])
        .spawn()
        .map(|_| ())
}

#[cfg(target_os = "macos")]
fn open_path_with_default(path: &Path) -> std::io::Result<()> {
    std::process::Command::new("open")
        .arg(path)
        .spawn()
        .map(|_| ())
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
fn open_path_with_default(path: &Path) -> std::io::Result<()> {
    std::process::Command::new("xdg-open")
        .arg(path)
        .spawn()
        .map(|_| ())
}

/// HTML 尺寸属性：`320`、`320px`、`100%`、`90%` 都常见于 README 图片/表格。
#[derive(Clone, Copy, Debug)]
enum DimHint {
    Px(f32),
    Percent(f32),
}

fn parse_dim_hint(val: &str) -> Option<DimHint> {
    let trimmed = val.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        return None;
    }
    if let Some(pct) = trimmed.strip_suffix('%') {
        return pct
            .trim()
            .parse::<f32>()
            .ok()
            .map(|v| DimHint::Percent(v.clamp(1.0, 400.0)));
    }
    let numeric = trimmed
        .trim_end_matches(|c: char| c.is_ascii_alphabetic())
        .trim();
    numeric
        .parse::<f32>()
        .ok()
        .filter(|v| *v > 1.0)
        .map(DimHint::Px)
}

/// 单元格是否只是图注（`<sub>` / `<small>` 包裹的说明文字）。
fn cell_is_caption(nodes: &[HtmlNode]) -> bool {
    let mut has_caption = false;
    for node in nodes {
        match node {
            HtmlNode::Element { tag, .. } if tag == "sub" || tag == "small" => {
                has_caption = true;
            }
            HtmlNode::Element { .. } => return false,
            _ => {}
        }
    }
    has_caption
}

/// 从 `style="width: 90%"` 中取宽度/高度声明（inline style 在 README 中很常见）。
fn style_dim_hint(node: &HtmlNode, prop: &str) -> Option<DimHint> {
    let style = node.attr("style")?;
    for decl in style.split(';') {
        let Some((name, val)) = decl.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case(prop) {
            return parse_dim_hint(val);
        }
    }
    None
}

fn normalize_html_whitespace(raw: &str, trim_leading: bool) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = trim_leading;
    for ch in raw.chars() {
        if ch.is_ascii_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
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
        assert_eq!(split_table_cell_br_lines("末尾换行<br>"), vec!["末尾换行", ""]);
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
    fn split_table_cell_br_lines_handles_trailing_backslash_before_br_and_escaped_backslash_before_code() {
        // 行末反斜杠（如 Windows 路径）紧邻 <br> 必须正常拆行，不得误将 \< 视为转义
        assert_eq!(
            split_table_cell_br_lines("C:\\Users\\<br>docs"),
            vec!["C:\\Users\\", "docs"]
        );
        // 双反斜杠转义自身后紧跟反引号应正常开启代码跨度，保护其中的 <br>
        assert_eq!(
            split_table_cell_br_lines("\\\\`<br>`"),
            vec!["\\\\`<br>`"]
        );
        // 双反斜杠后的代码跨度结束后再遇 <br> 应正常拆分
        assert_eq!(
            split_table_cell_br_lines("\\\\`<br>`<br>after"),
            vec!["\\\\`<br>`", "after"]
        );
    }
}
