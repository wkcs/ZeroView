//! 行内 Markdown/HTML 标记文本解析、`<br>` 拆分与单行/多行单元渲染。

use super::LinkClickHandler;
use super::selectable_text::{HtmlSelectionContext, build_selectable_html_element};
use crate::math_render::math_serif_font;
use crate::theme_ext::RgbaExt;
use gpui::{
    AnyElement, Font, FontFeatures, FontStyle, FontWeight, Hsla, InteractiveText, IntoElement,
    SharedString, StrikethroughStyle, StyledText, TextAlign, TextRun, UnderlineStyle, div,
    prelude::*, px,
};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use zeroview_core::{HtmlAlign, LineProjectionOpts, ProjectedLine, Selection};
use zeroview_theme::Theme;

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

/// 将单行 `ProjectedLine` 转换为 GPUI `TextRun` 列表及可点击链接范围：
/// - Unicode 缺字降级上下标附加 OpenType `sups`/`subs` 特性，并在无更高优先级文字色时采用柔和主题色；
/// - 行内图片芯片复用链接色与浅底色（低于高亮与行内代码背景优先级）。
pub(super) fn build_inline_markup_runs(
    projected: &ProjectedLine,
    font: &Font,
    italic_font: &Font,
    mono_font: &Font,
    text_color: Hsla,
    theme: &Theme,
) -> (Vec<TextRun>, Vec<Range<usize>>, Vec<String>) {
    let mut runs = Vec::with_capacity(projected.runs.len().max(1));
    let mut clickable_ranges = Vec::new();
    let mut urls = Vec::new();
    let link_col = theme.colors.link.gpui();
    let subsup_col = theme.colors.quote_text.gpui();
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
        // Unicode 缺字降级态（如中文 `<sup>注</sup>`、`<sub>说明</sub>`、含 `q`）：
        // 附加 OpenType `sups`/`subs` 特性（保留既有其他 features）并辅以柔和主题色区分。
        let is_degraded_subsup =
            (st.subscript || st.superscript) && !st.is_replaced && !st.is_marker;
        if is_degraded_subsup {
            let tag = if st.superscript { "sups" } else { "subs" };
            let mut feats = (*f.features.0).clone();
            if let Some((_, val)) = feats.iter_mut().find(|(t, _)| t == tag) {
                *val = 1;
            } else {
                feats.push((tag.to_string(), 1));
            }
            f.features = FontFeatures(Arc::new(feats));
        }
        let color = if st.link_url.is_some() || st.inline_image {
            link_col
        } else if is_degraded_subsup && !st.code {
            subsup_col
        } else {
            text_color
        };
        // 背景优先级：行内高亮 > 行内代码 > 行内图片芯片
        let bg = if st.highlight {
            Some(hl_bg)
        } else if st.code {
            Some(inline_bg)
        } else if st.inline_image && !st.is_marker {
            Some(inline_bg.opacity(0.75))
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

    (runs, clickable_ranges, urls)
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
    link_defs: Option<&HashMap<String, String>>,
    selection: Option<(&HtmlSelectionContext, &mut usize)>,
) -> AnyElement {
    let projected = ProjectedLine::project_with_refs(
        raw,
        0,
        &Selection::collapsed(0),
        LineProjectionOpts {
            hide_prefix_when_inactive: true,
            ..Default::default()
        },
        link_defs,
    );
    if projected.display_text.is_empty() {
        return div()
            .w_full()
            .min_w_0()
            .min_h(px(font_size * line_height_mult))
            .into_any_element();
    }

    let (mut runs, clickable_ranges, urls) = build_inline_markup_runs(
        &projected,
        &font,
        &italic_font,
        &mono_font,
        text_color,
        theme,
    );

    let text_str = projected.display_text;
    if runs.is_empty() {
        runs.push(TextRun {
            len: text_str.len(),
            font: font.clone(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    let line_h_px = font_size * line_height_mult;
    let inner: AnyElement = if let Some((sel_ctx, source_cursor)) = selection {
        let text_align = match align {
            HtmlAlign::Center => TextAlign::Center,
            HtmlAlign::Right => TextAlign::Right,
            HtmlAlign::Default | HtmlAlign::Left => TextAlign::Left,
        };
        build_selectable_html_element(
            text_str,
            runs,
            clickable_ranges,
            urls,
            font_size,
            line_h_px,
            text_align,
            false,
            sel_ctx,
            source_cursor,
        )
    } else {
        let text: SharedString = text_str.into();
        let styled = StyledText::new(text).with_runs(runs);
        match on_link {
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
        }
    };

    div()
        .w_full()
        .min_w_0()
        .font(font)
        .text_size(px(font_size))
        .line_height(px(line_h_px))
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

/// 渲染支持可选 HTML 选区上下文的单行或 `<br>` 多行 Markdown 行内片段。
#[allow(clippy::too_many_arguments)]
pub(super) fn render_inline_markup_text_selectable(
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
    selection_ctx: Option<&HtmlSelectionContext>,
    source_cursor: &mut usize,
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
            None,
            selection_ctx.map(|ctx| (ctx, &mut *source_cursor)),
        );
    }
    const MULTILINE_SUB_ID_BIT: usize = 1usize << (usize::BITS - 1);
    let mut children = Vec::with_capacity(lines.len());
    for (sub_ix, segment) in lines.into_iter().enumerate() {
        let mixed = id_base.1.wrapping_mul(0x9E37_79B9).wrapping_add(sub_ix);
        let sub_id = (
            id_base.0,
            MULTILINE_SUB_ID_BIT | (mixed & !MULTILINE_SUB_ID_BIT),
        );
        children.push(render_single_inline_markup_line(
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
            None,
            selection_ctx.map(|ctx| (ctx, &mut *source_cursor)),
        ));
    }
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .children(children)
        .into_any_element()
}

/// 渲染支持 Markdown 引用式链接/图片定义表的单行或多行 `<br>` 行内片段。
#[allow(clippy::too_many_arguments)]
pub fn render_inline_markup_text_with_refs(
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
    link_defs: Option<&HashMap<String, String>>,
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
            link_defs,
            None,
        );
    }

    // 置最高位以彻底隔离多行子行 ID 与单行单元格 ID 空间，防止 InteractiveText 碰撞
    const MULTILINE_SUB_ID_BIT: usize = 1usize << (usize::BITS - 1);
    let children: Vec<AnyElement> = lines
        .into_iter()
        .enumerate()
        .map(|(sub_ix, segment)| {
            let mixed = id_base.1.wrapping_mul(0x9E37_79B9).wrapping_add(sub_ix);
            let sub_id = (
                id_base.0,
                MULTILINE_SUB_ID_BIT | (mixed & !MULTILINE_SUB_ID_BIT),
            );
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
                link_defs,
                None,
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
