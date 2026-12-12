//! HTML 块内可选中文本元素及宿主布局回调协议（单向依赖 `zeroview_core`，不反向依赖 `editor_view`）。

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, PaintQuad, Pixels, Style, TextAlign, TextRun,
    Window, WrappedLine, fill, point, px, relative, size,
};
use smallvec::SmallVec;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use zeroview_core::{InlineStyle, ProjectedLine, StyledRun};

/// HTML 块内已排版文本片段的几何与源码投影快照，交由宿主编辑器注册到统一命中列表。
pub struct HtmlTextLayoutReport {
    pub projected: ProjectedLine,
    pub bounds: Bounds<Pixels>,
    pub line_height: Pixels,
    pub wrapped_lines: SmallVec<[WrappedLine; 1]>,
    pub text_align: TextAlign,
}

/// 宿主注入给 `HtmlRenderer` 的选区上下文，使 HTML 块文本能无缝参与主文档连续拖选与高亮。
#[derive(Clone)]
pub struct HtmlSelectionContext {
    pub raw_source: Rc<str>,
    pub block_start_byte: usize,
    pub selection_range: Range<usize>,
    pub selection_bg: Hsla,
    pub on_layout: Rc<dyn Fn(HtmlTextLayoutReport)>,
}

/// 为 HTML 文本投影附加可点击链接区间，使主编辑器的严格链接点击与拖选逻辑对 HTML 链接同样生效。
pub(super) fn attach_link_runs(
    projected: &mut ProjectedLine,
    clickable_ranges: &[Range<usize>],
    urls: &[String],
) {
    for (range, url) in clickable_ranges.iter().zip(urls.iter()) {
        if range.is_empty() || url.trim().is_empty() {
            continue;
        }
        let buf_s = projected.display_to_buffer(range.start);
        let buf_e = projected.display_to_buffer(range.end).max(buf_s);
        projected.runs.push(StyledRun {
            display_range: range.clone(),
            buffer_range: buf_s..buf_e,
            style: InlineStyle {
                link_url: Some(url.clone()),
                ..Default::default()
            },
        });
    }
}

/// 支持真实字形选区高亮与向宿主上报几何记录的 HTML 文本元素。
pub(super) struct SelectableHtmlText {
    pub text: gpui::SharedString,
    pub runs: Vec<TextRun>,
    pub projected: ProjectedLine,
    pub selection_range: Range<usize>,
    pub selection_bg: Hsla,
    pub font_size: Pixels,
    pub line_height: Pixels,
    pub text_align: TextAlign,
    /// `true` 时按实际排版宽度收缩（用于与行内图片/上下标同行的 flex-row 片段）；
    /// `false` 时铺满容器宽度以支持居中/右对齐。
    pub allow_shrink_width: bool,
    pub on_layout: Rc<dyn Fn(HtmlTextLayoutReport)>,
}

#[derive(Default)]
pub(super) struct SharedShaped {
    lines: SmallVec<[WrappedLine; 1]>,
    wrap_width: Option<Pixels>,
}

pub(super) struct SelectableHtmlPrepaint {
    wrapped_lines: SmallVec<[WrappedLine; 1]>,
    selection_quads: Vec<PaintQuad>,
}

impl IntoElement for SelectableHtmlText {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for SelectableHtmlText {
    type RequestLayoutState = Rc<RefCell<SharedShaped>>;
    type PrepaintState = SelectableHtmlPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        if !self.allow_shrink_width {
            style.size.width = relative(1.0).into();
        }
        let shared = Rc::new(RefCell::new(SharedShaped::default()));
        let shared_clone = shared.clone();
        let text = self.text.clone();
        let runs = self.runs.clone();
        let font_size = self.font_size;
        let line_height = self.line_height;
        let allow_shrink = self.allow_shrink_width;

        let layout_id =
            window.request_measured_layout(style, move |known_dims, available, window, _| {
                if known_dims.width.is_some_and(|w| w <= px(2.0))
                    || (known_dims.width.is_none()
                        && matches!(available.width, AvailableSpace::Definite(w) if w <= px(2.0)))
                {
                    return size(px(1.0), line_height);
                }

                let wrap_width = known_dims
                    .width
                    .or(match available.width {
                        AvailableSpace::Definite(w) => Some(w),
                        _ => None,
                    })
                    .map(|w| w.max(px(1.0)));

                if text.is_empty() {
                    return size(
                        if allow_shrink {
                            px(1.0)
                        } else {
                            wrap_width.unwrap_or(px(1.0))
                        },
                        line_height,
                    );
                }

                let wrapped = window
                    .text_system()
                    .shape_text(text.clone(), font_size, &runs, wrap_width, None)
                    .unwrap_or_default();
                let mut total_h = px(0.0);
                let mut max_w = px(1.0);
                for wl in &wrapped {
                    let s = wl.size(line_height);
                    total_h += s.height;
                    if s.width > max_w {
                        max_w = s.width;
                    }
                }
                if total_h <= px(0.5) {
                    total_h = line_height;
                }
                let out_w = if allow_shrink {
                    match wrap_width {
                        Some(w) => max_w.min(w).max(px(1.0)),
                        None => max_w,
                    }
                } else {
                    wrap_width.unwrap_or(max_w)
                };
                {
                    let mut guard = shared_clone.borrow_mut();
                    guard.lines = wrapped;
                    guard.wrap_width = wrap_width;
                }
                size(out_w, total_h)
            });
        (layout_id, shared)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        shared: &mut Self::RequestLayoutState,
        window: &mut Window,
        _: &mut App,
    ) -> Self::PrepaintState {
        let target_w = bounds.size.width.max(px(1.0));
        let (mut wrapped_lines, cached_w) = {
            let mut guard = shared.borrow_mut();
            (std::mem::take(&mut guard.lines), guard.wrap_width)
        };
        let width_matches =
            cached_w.is_some_and(|w| (f32::from(w) - f32::from(target_w)).abs() <= 1.0);
        if (wrapped_lines.is_empty() || (!self.allow_shrink_width && !width_matches))
            && !self.text.is_empty()
        {
            wrapped_lines = window
                .text_system()
                .shape_text(
                    self.text.clone(),
                    self.font_size,
                    &self.runs,
                    Some(target_w),
                    None,
                )
                .unwrap_or_default();
        }

        if f32::from(bounds.size.width) > 0.5 && f32::from(bounds.size.height) > 0.5 {
            (self.on_layout)(HtmlTextLayoutReport {
                projected: self.projected.clone(),
                bounds,
                line_height: self.line_height,
                wrapped_lines: wrapped_lines.clone(),
                text_align: self.text_align,
            });
        }

        let mut selection_quads = Vec::new();
        let buf = &self.projected.buffer_range;
        if !self.selection_range.is_empty()
            && self.selection_range.start <= buf.end
            && self.selection_range.end >= buf.start
        {
            let sel_s = self.selection_range.start.max(buf.start);
            let sel_e = self.selection_range.end.min(buf.end);
            let ds = self.projected.buffer_to_display(sel_s);
            let de = self.projected.buffer_to_display(sel_e);
            let extends_past_eol = self.selection_range.end > buf.end;
            selection_quads = html_wrapped_selection_quads(
                &wrapped_lines,
                ds..de,
                extends_past_eol,
                bounds,
                self.line_height,
                self.text_align,
                self.selection_bg,
            );
        }

        SelectableHtmlPrepaint {
            wrapped_lines,
            selection_quads,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut origin = bounds.origin;
        for wl in &prepaint.wrapped_lines {
            let _ = wl.paint_background(
                origin,
                self.line_height,
                self.text_align,
                Some(bounds),
                window,
                cx,
            );
            origin.y += wl.size(self.line_height).height;
        }
        for quad in prepaint.selection_quads.drain(..) {
            window.paint_quad(quad);
        }
        let mut origin = bounds.origin;
        for wl in &prepaint.wrapped_lines {
            let _ = wl.paint(
                origin,
                self.line_height,
                self.text_align,
                Some(bounds),
                window,
                cx,
            );
            origin.y += wl.size(self.line_height).height;
        }
    }
}

fn row_align_metrics(
    wl: &WrappedLine,
    row_ix: usize,
    align: TextAlign,
    align_width: Pixels,
) -> (Pixels, Pixels) {
    let layout = &wl.unwrapped_layout;
    let row_start_x = if row_ix == 0 {
        px(0.0)
    } else if let Some(wb) = wl.wrap_boundaries.get(row_ix - 1) {
        layout
            .runs
            .get(wb.run_ix)
            .and_then(|r| r.glyphs.get(wb.glyph_ix))
            .map(|g| g.position.x)
            .unwrap_or(px(0.0))
    } else {
        layout.width
    };
    let row_end_x = if let Some(wb) = wl.wrap_boundaries.get(row_ix) {
        layout
            .runs
            .get(wb.run_ix)
            .and_then(|r| r.glyphs.get(wb.glyph_ix))
            .map(|g| g.position.x)
            .unwrap_or(layout.width)
    } else {
        layout.width
    };
    let line_width = (row_end_x - row_start_x).max(px(0.0));
    let x_offset = match align {
        TextAlign::Left => px(0.0),
        TextAlign::Center => ((align_width - line_width) * 0.5).max(px(0.0)),
        TextAlign::Right => (align_width - line_width).max(px(0.0)),
    };
    (x_offset, line_width)
}

fn html_wrapped_selection_quads(
    wrapped: &[WrappedLine],
    sel: Range<usize>,
    extends_past_eol: bool,
    bounds: Bounds<Pixels>,
    lh: Pixels,
    text_align: TextAlign,
    bg: Hsla,
) -> Vec<PaintQuad> {
    let mut quads = Vec::new();
    if wrapped.is_empty() {
        return quads;
    }
    const NEWLINE_CAP: Pixels = px(8.0);
    let (sel_start, sel_end) = (sel.start.min(sel.end), sel.start.max(sel.end));
    let mut seg_start = 0usize;
    let mut y_acc = px(0.0);
    let seg_count = wrapped.len();
    let lh_f = f32::from(lh).max(1.0);
    for (seg_ix, wl) in wrapped.iter().enumerate() {
        let seg_len = wl.len();
        let seg_end = seg_start + seg_len;
        let seg_h = wl.size(lh).height;
        let is_last = seg_ix + 1 == seg_count;
        let includes_trailing = (!is_last && sel_end > seg_end) || (is_last && extends_past_eol);

        if sel_start <= seg_end && sel_end >= seg_start {
            let loc_s = sel_start.saturating_sub(seg_start).min(seg_len);
            let loc_e = sel_end.saturating_sub(seg_start).min(seg_len);
            if loc_s < loc_e || (includes_trailing && sel_start < seg_end) {
                let seg_top = bounds.top() + y_acc;
                let p1 = wl.position_for_index(loc_s, lh).unwrap_or_default();
                let p2 = wl.position_for_index(loc_e, lh).unwrap_or(p1);
                let row1 = (f32::from(p1.y) / lh_f).round().max(0.0) as usize;
                let row2 = (f32::from(p2.y) / lh_f).round().max(0.0) as usize;
                let (off1, w1) = row_align_metrics(wl, row1, text_align, bounds.size.width);
                if f32::from(p1.y - p2.y).abs() < 1.0 {
                    let left_x = bounds.left() + off1 + p1.x;
                    let raw_end_x = bounds.left() + off1 + p2.x;
                    let right_x = if includes_trailing {
                        (raw_end_x + NEWLINE_CAP)
                            .min(bounds.right())
                            .max(left_x + px(4.0))
                    } else {
                        raw_end_x.max(left_x + px(4.0))
                    };
                    quads.push(fill(
                        Bounds::from_corners(
                            point(left_x, seg_top + p1.y),
                            point(right_x, seg_top + p1.y + lh),
                        ),
                        bg,
                    ));
                } else {
                    let first_left = bounds.left() + off1 + p1.x;
                    let first_right = (bounds.left() + off1 + w1)
                        .min(bounds.right())
                        .max(first_left + px(4.0));
                    quads.push(fill(
                        Bounds::from_corners(
                            point(first_left, seg_top + p1.y),
                            point(first_right, seg_top + p1.y + lh),
                        ),
                        bg,
                    ));
                    let mut row = row1 + 1;
                    let mut y = p1.y + lh;
                    while y + px(1.0) < p2.y {
                        let (off_mid, w_mid) =
                            row_align_metrics(wl, row, text_align, bounds.size.width);
                        let mid_left = bounds.left() + off_mid;
                        let mid_right = (mid_left + w_mid)
                            .min(bounds.right())
                            .max(mid_left + px(4.0));
                        quads.push(fill(
                            Bounds::from_corners(
                                point(mid_left, seg_top + y),
                                point(mid_right, seg_top + y + lh),
                            ),
                            bg,
                        ));
                        row += 1;
                        y += lh;
                    }
                    let (off2, _) = row_align_metrics(wl, row2, text_align, bounds.size.width);
                    let last_left = bounds.left() + off2;
                    let last_right = if includes_trailing {
                        (last_left + p2.x + NEWLINE_CAP)
                            .min(bounds.right())
                            .max(last_left + px(4.0))
                    } else {
                        last_left + p2.x
                    };
                    if last_right > last_left {
                        quads.push(fill(
                            Bounds::from_corners(
                                point(last_left, seg_top + p2.y),
                                point(last_right, seg_top + p2.y + lh),
                            ),
                            bg,
                        ));
                    }
                }
            }
        }
        y_acc += seg_h;
        seg_start = seg_end + 1;
    }
    quads
}

/// 辅助构造可选中 HTML 文本元素（供 `HtmlRenderer` 各文本出口复用）。
#[allow(clippy::too_many_arguments)]
pub(super) fn build_selectable_html_element(
    text: String,
    runs: Vec<TextRun>,
    clickable_ranges: Vec<Range<usize>>,
    urls: Vec<String>,
    font_size: f32,
    line_height_px: f32,
    text_align: TextAlign,
    allow_shrink_width: bool,
    sel_ctx: &HtmlSelectionContext,
    source_cursor: &mut usize,
) -> AnyElement {
    let mut projected = zeroview_core::map_html_display_to_projected_line(
        &sel_ctx.raw_source,
        sel_ctx.block_start_byte,
        source_cursor,
        &text,
    );
    attach_link_runs(&mut projected, &clickable_ranges, &urls);
    SelectableHtmlText {
        text: gpui::SharedString::from(text),
        runs,
        projected,
        selection_range: sel_ctx.selection_range.clone(),
        selection_bg: sel_ctx.selection_bg,
        font_size: px(font_size),
        line_height: px(line_height_px),
        text_align,
        allow_shrink_width,
        on_layout: Rc::clone(&sel_ctx.on_layout),
    }
    .into_any_element()
}
