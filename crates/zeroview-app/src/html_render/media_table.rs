//! HTML 块中图片（本地/远程/`data:`）尺寸样式解析与渲染、HTML 表格排版及文本空白归一化辅助。

use super::{
    HtmlRenderer, is_rendered_as_block, parse_shields_badge_fallback, render_shields_badge_pill,
};
use crate::image_fast::{
    LocalImageState, RemoteOrDataImageState, fast_local_img, resolve_cached_local_image,
    resolve_cached_remote_or_data_image, retry_remote_image,
};
use crate::theme_ext::RgbaExt;
use gpui::{
    AnyElement, FontWeight, InteractiveElement, IntoElement, MouseButton, div, prelude::*, px,
};
use std::path::Path;
use zeroview_core::{HtmlAlign, HtmlNode};
use zeroview_export::{ImageSourceKind, classify_image_source};

impl<'a> HtmlRenderer<'a> {
    /// 渲染单个 HTML `<img>` 节点（供独立块级图片与行内混排复用），统一支持本地、远程 `http(s)://` 与 `data:` 图片。
    pub(super) fn render_img_element(
        &mut self,
        node: &HtmlNode,
        max_w: f32,
        inline: bool,
    ) -> Option<AnyElement> {
        let HtmlNode::Element { attrs, .. } = node else {
            return None;
        };
        let src = node.attr("src")?.trim();
        if src.is_empty() {
            return None;
        }
        let alt = node.attr("alt").unwrap_or("").trim().to_string();
        let hints = parse_img_style_hints(attrs);
        let safe_max_w = max_w.max(80.0);
        let radius = if inline { 3.0 } else { 6.0 };

        let element = match classify_image_source(src) {
            ImageSourceKind::Local => {
                match resolve_cached_local_image(self.doc_path, src, &mut self.pending_probes) {
                    LocalImageState::Ready { path, size } => {
                        self.render_local_image(&path, size, &hints, safe_max_w, radius)
                    }
                    LocalImageState::Loading => self.render_img_loading_card(&alt),
                    LocalImageState::Missing => {
                        let label = if alt.is_empty() {
                            format!("[图片: {src}]")
                        } else {
                            format!("[图片: {alt} ({src})]")
                        };
                        div()
                            .max_w_full()
                            .min_w_0()
                            .px_2p5()
                            .py_1()
                            .rounded(px(4.0))
                            .bg(self.theme.colors.code_bg.gpui())
                            .border_1()
                            .border_color(self.theme.colors.border_subtle.gpui())
                            .text_xs()
                            .text_color(self.theme.colors.text_muted.gpui())
                            .child(label)
                            .into_any_element()
                    }
                }
            }
            ImageSourceKind::RemoteHttp(ref url) => {
                match resolve_cached_remote_or_data_image(src, self.pending_remote_images) {
                    RemoteOrDataImageState::Ready(render_img, sz) => {
                        let (w, h) = compute_html_img_display_size(
                            (sz.width, sz.height),
                            &hints,
                            safe_max_w,
                        );
                        let (w, h) = clamp_html_img_render_size(w, h);
                        gpui::img(render_img)
                            .w(px(w))
                            .h(px(h))
                            .rounded(px(radius))
                            .into_any_element()
                    }
                    RemoteOrDataImageState::Loading => {
                        if let Some(badge) = parse_shields_badge_fallback(url, &alt) {
                            render_shields_badge_pill(&badge, self.theme, self.base_sz)
                        } else {
                            self.render_img_loading_card(&alt)
                        }
                    }
                    RemoteOrDataImageState::Failed(err) => {
                        if let Some(badge) = parse_shields_badge_fallback(url, &alt) {
                            render_shields_badge_pill(&badge, self.theme, self.base_sz)
                        } else {
                            self.render_remote_img_error_card(src, &alt, &err)
                        }
                    }
                }
            }
            ImageSourceKind::DataUri(_) => {
                match resolve_cached_remote_or_data_image(src, self.pending_remote_images) {
                    RemoteOrDataImageState::Ready(render_img, sz) => {
                        let (w, h) = compute_html_img_display_size(
                            (sz.width, sz.height),
                            &hints,
                            safe_max_w,
                        );
                        let (w, h) = clamp_html_img_render_size(w, h);
                        gpui::img(render_img)
                            .w(px(w))
                            .h(px(h))
                            .rounded(px(radius))
                            .into_any_element()
                    }
                    RemoteOrDataImageState::Loading => self.render_img_loading_card(&alt),
                    RemoteOrDataImageState::Failed(err) => {
                        self.render_remote_img_error_card(src, &alt, &err)
                    }
                }
            }
        };

        Some(element)
    }

    fn render_img_loading_card(&self, alt: &str) -> AnyElement {
        let label = if alt.is_empty() {
            "正在加载图片…".to_string()
        } else {
            format!("正在加载图片：{alt}…")
        };
        div()
            .max_w_full()
            .min_w_0()
            .px_2p5()
            .py_1()
            .rounded(px(4.0))
            .bg(self.theme.colors.code_bg.gpui())
            .border_1()
            .border_color(self.theme.colors.border_subtle.gpui())
            .text_xs()
            .text_color(self.theme.colors.text_muted.gpui())
            .child(label)
            .into_any_element()
    }

    fn render_remote_img_error_card(&mut self, src: &str, alt: &str, err: &str) -> AnyElement {
        let retry_id = self.next_id();
        let retry_src = src.to_string();
        let on_notify = self.on_notify.clone();
        let summary = if alt.is_empty() {
            format!("图片加载失败：{err}")
        } else {
            format!("{alt} 加载失败：{err}")
        };
        div()
            .max_w_full()
            .min_w_0()
            .px_2p5()
            .py_1()
            .rounded(px(4.0))
            .bg(self.theme.colors.code_bg.gpui())
            .border_1()
            .border_color(self.theme.colors.border_subtle.gpui())
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(self.theme.colors.text_muted.gpui())
            .child(div().min_w_0().max_w_full().child(summary))
            .child(
                div()
                    .id(("html-img-retry", retry_id))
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
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        retry_remote_image(&retry_src);
                        on_notify(cx);
                    })
                    .child("重试"),
            )
            .into_any_element()
    }

    /// 按原始宽高比与 `ImgStyleHints` 算出显式宽高再渲染本地图片。
    /// 只给 max_w 时 GPUI 会按自然尺寸占位高度，横向缩放后便留下大片空白。
    fn render_local_image(
        &self,
        path: &Path,
        intrinsic: Option<(u32, u32)>,
        hints: &ImgStyleHints,
        max_w: f32,
        radius: f32,
    ) -> AnyElement {
        let safe_max_w = max_w.max(80.0);
        if let Some((iw, ih)) = intrinsic.filter(|(w, h)| *w > 0 && *h > 0) {
            let (w, h) = compute_html_img_display_size((iw as f32, ih as f32), hints, safe_max_w);
            let (w, h) = clamp_html_img_render_size(w, h);
            return fast_local_img(path.to_path_buf())
                .w(px(w))
                .h(px(h))
                .rounded(px(radius))
                .into_any_element();
        }

        // 无法读取头尺寸（例如本地 SVG）时按声明属性合理约束单边或双边，避免强行拉变形。
        let zoom = hints
            .zoom
            .filter(|z| z.is_finite() && *z > 0.0)
            .map(|z| z.clamp(0.05, 4.0))
            .unwrap_or(1.0);
        let eff_max_w = hints
            .max_width
            .map(|d| resolve_dim_hint(d, safe_max_w).min(safe_max_w))
            .unwrap_or(safe_max_w)
            .max(1.0);

        let mut img_el = fast_local_img(path.to_path_buf()).rounded(px(radius));
        match (hints.width, hints.height) {
            (Some(wd), Some(hd)) => {
                let mut w = resolve_dim_hint(wd, safe_max_w) * zoom;
                let mut h = resolve_dim_hint(hd, safe_max_w) * zoom;
                if w > eff_max_w {
                    let scale = eff_max_w / w;
                    w = eff_max_w;
                    h *= scale;
                }
                let (w, h) = clamp_html_img_render_size(w, h);
                img_el = img_el.w(px(w)).h(px(h));
            }
            (Some(wd), None) => {
                let w = (resolve_dim_hint(wd, safe_max_w) * zoom).clamp(1.0, eff_max_w);
                img_el = img_el.w(px(w));
            }
            (None, Some(hd)) => {
                let h = (resolve_dim_hint(hd, safe_max_w) * zoom)
                    .clamp(1.0, MAX_HTML_IMG_RENDER_HEIGHT);
                img_el = img_el.h(px(h)).max_w(px(eff_max_w));
            }
            (None, None) => {
                img_el = img_el.max_w(px((safe_max_w * zoom).clamp(1.0, eff_max_w)));
            }
        }
        img_el.into_any_element()
    }

    pub(super) fn render_html_table(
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
                            && (ctag == "th" || ctag == "td")
                        {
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
            for (col_ix, col_w) in col_widths.iter_mut().enumerate() {
                if let Some(cell) = row.get(col_ix) {
                    let w = html_nodes_char_len(cell.nodes) + if cell.is_header { 2 } else { 0 };
                    let est =
                        (w.clamp(4, 52) as f32 * (self.base_sz * 0.64) + 34.0).clamp(84.0, 340.0);
                    if est > *col_w {
                        *col_w = est;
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
                        // `<sub>` 节点本身会在 `flush_inline` 缩至 `0.78x`，此处不重复缩以免二次变小。
                        let has_sub = c
                            .nodes
                            .iter()
                            .any(|n| matches!(n, HtmlNode::Element { tag, .. } if tag == "sub"));
                        let caption_sz = if has_sub {
                            self.base_sz
                        } else {
                            self.base_sz * 0.82
                        };
                        let refs: Vec<&HtmlNode> = c.nodes.iter().collect();
                        self.flush_inline(
                            &refs,
                            cell_align,
                            caption_sz,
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
}

/// HTML 尺寸属性：`320`、`320px`、`100%`、`90%` 都常见于 README 图片/表格。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DimHint {
    Px(f32),
    Percent(f32),
}

/// HTML `<img>` 尺寸与缩放样式提示（供只读 HTML 块与正文行内图片预览带复用）。
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ImgStyleHints {
    pub width: Option<DimHint>,
    pub height: Option<DimHint>,
    pub zoom: Option<f32>,
    pub max_width: Option<DimHint>,
}

/// 剥离 CSS 声明值末尾可选的 `!important` 标记（大小写不敏感）。
fn strip_css_important(val: &str) -> &str {
    let trimmed = val.trim();
    const SUFFIX: &str = "!important";
    if trimmed.len() >= SUFFIX.len()
        && trimmed.is_char_boundary(trimmed.len() - SUFFIX.len())
        && trimmed[trimmed.len() - SUFFIX.len()..].eq_ignore_ascii_case(SUFFIX)
    {
        trimmed[..trimmed.len() - SUFFIX.len()].trim()
    } else {
        trimmed
    }
}

fn parse_dim_hint(val: &str) -> Option<DimHint> {
    let trimmed = strip_css_important(val);
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        return None;
    }
    if let Some(pct) = trimmed.strip_suffix('%') {
        return pct
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| DimHint::Percent(v.clamp(1.0, 400.0)));
    }
    let numeric = trimmed
        .trim_end_matches(|c: char| c.is_ascii_alphabetic())
        .trim();
    numeric
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 1.0)
        .map(DimHint::Px)
}

/// 解析 CSS `zoom` 属性（支持 `50%` 百分比与 `0.67` 小数，忽略非法/非正/NaN，合法值钳位到 `0.05..=4.0`）。
fn parse_zoom_hint(val: &str) -> Option<f32> {
    let trimmed = strip_css_important(val);
    if trimmed.is_empty() {
        return None;
    }
    let factor = if let Some(pct) = trimmed.strip_suffix('%') {
        let v = pct.trim().parse::<f32>().ok()?;
        if !v.is_finite() || v <= 0.0 {
            return None;
        }
        v / 100.0
    } else {
        let v = trimmed.parse::<f32>().ok()?;
        if !v.is_finite() || v <= 0.0 {
            return None;
        }
        v
    };
    Some(factor.clamp(0.05, 4.0))
}

fn resolve_dim_hint(dim: DimHint, basis: f32) -> f32 {
    match dim {
        DimHint::Px(v) => v,
        DimHint::Percent(p) => basis * p / 100.0,
    }
}

/// 从 HTML `<img>` 属性列表中解析 `width`、`height`、`zoom` 与 `max-width` 样式提示。
/// 内联 `style` 中的同名尺寸声明优先级高于 HTML 属性；显式声明 `width: auto` / `height: auto`
/// 会清空对应的 HTML `width`/`height` 属性回退，避免响应式图片被拉伸变形。
pub(crate) fn parse_img_style_hints(attrs: &[(String, String)]) -> ImgStyleHints {
    let mut attr_w: Option<DimHint> = None;
    let mut attr_h: Option<DimHint> = None;
    let mut style_w: Option<Option<DimHint>> = None;
    let mut style_h: Option<Option<DimHint>> = None;
    let mut zoom: Option<f32> = None;
    let mut max_width: Option<DimHint> = None;

    for (name, val) in attrs {
        if name.eq_ignore_ascii_case("width") {
            if let Some(d) = parse_dim_hint(val) {
                attr_w = Some(d);
            }
        } else if name.eq_ignore_ascii_case("height") {
            if let Some(d) = parse_dim_hint(val) {
                attr_h = Some(d);
            }
        } else if name.eq_ignore_ascii_case("style") {
            for decl in val.split(';') {
                let Some((prop, prop_val)) = decl.split_once(':') else {
                    continue;
                };
                let prop = prop.trim();
                if prop.eq_ignore_ascii_case("width") {
                    if strip_css_important(prop_val).eq_ignore_ascii_case("auto") {
                        style_w = Some(None);
                    } else if let Some(d) = parse_dim_hint(prop_val) {
                        style_w = Some(Some(d));
                    }
                } else if prop.eq_ignore_ascii_case("height") {
                    if strip_css_important(prop_val).eq_ignore_ascii_case("auto") {
                        style_h = Some(None);
                    } else if let Some(d) = parse_dim_hint(prop_val) {
                        style_h = Some(Some(d));
                    }
                } else if prop.eq_ignore_ascii_case("zoom") {
                    if let Some(z) = parse_zoom_hint(prop_val) {
                        zoom = Some(z);
                    }
                } else if prop.eq_ignore_ascii_case("max-width")
                    && let Some(d) = parse_dim_hint(prop_val)
                {
                    max_width = Some(d);
                }
            }
        }
    }

    ImgStyleHints {
        width: style_w.unwrap_or(attr_w),
        height: style_h.unwrap_or(attr_h),
        zoom,
        max_width,
    }
}

/// HTML 图片单图渲染最大高度（px），超限时等比同步缩宽防止长图被压扁变形。
const MAX_HTML_IMG_RENDER_HEIGHT: f32 = 2400.0;

/// 超长竖图等比截断至 `MAX_HTML_IMG_RENDER_HEIGHT`，同步缩放宽度保持宽高比不失真。
pub(super) fn clamp_html_img_render_size(w: f32, h: f32) -> (f32, f32) {
    if h.is_finite() && h > MAX_HTML_IMG_RENDER_HEIGHT {
        let scale = MAX_HTML_IMG_RENDER_HEIGHT / h;
        ((w * scale).max(1.0), MAX_HTML_IMG_RENDER_HEIGHT)
    } else {
        (w.max(1.0), h.max(1.0))
    }
}

/// 按原图固有尺寸、`ImgStyleHints`（`width`/`height`/`zoom`/`max-width`）与容器可用宽度计算最终显示尺寸。
///
/// - 同时指定 `width` 与 `height` 时直接采用；
/// - 仅指定 `width` 或仅指定 `height` 时均按原图宽高比推算另一边（杜绝拉伸变形）；
/// - 再应用 `zoom` 缩放，最后按 `min(max_width, container_max_w)` 等比收缩不溢出容器。
pub(crate) fn compute_html_img_display_size(
    intrinsic: (f32, f32),
    hints: &ImgStyleHints,
    container_max_w: f32,
) -> (f32, f32) {
    let safe_max_w = if container_max_w.is_finite() && container_max_w > 1.0 {
        container_max_w
    } else {
        160.0
    };
    let (iw, ih) = if intrinsic.0.is_finite()
        && intrinsic.1.is_finite()
        && intrinsic.0 > 0.0
        && intrinsic.1 > 0.0
    {
        intrinsic
    } else {
        (120.0, 24.0)
    };

    let (mut w, mut h) = match (hints.width, hints.height) {
        (Some(wd), Some(hd)) => (
            resolve_dim_hint(wd, safe_max_w),
            resolve_dim_hint(hd, safe_max_w),
        ),
        (Some(wd), None) => {
            let w = resolve_dim_hint(wd, safe_max_w);
            (w, w * (ih / iw))
        }
        (None, Some(hd)) => {
            let h = resolve_dim_hint(hd, safe_max_w);
            (h * (iw / ih), h)
        }
        (None, None) => (iw, ih),
    };

    if let Some(zoom) = hints.zoom.filter(|z| z.is_finite() && *z > 0.0) {
        let z = zoom.clamp(0.05, 4.0);
        w *= z;
        h *= z;
    }

    let eff_max_w = hints
        .max_width
        .map(|d| resolve_dim_hint(d, safe_max_w).min(safe_max_w))
        .unwrap_or(safe_max_w)
        .max(1.0);
    if w > eff_max_w {
        let scale = eff_max_w / w;
        w = eff_max_w;
        h *= scale;
    }

    (w.max(1.0), h.max(1.0))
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

pub(super) fn normalize_html_whitespace(raw: &str, trim_leading: bool) -> String {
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
