//! HTML 与内嵌 Markdown 块级渲染器门面及核心调度。

mod badges;
mod blocks;
mod inline_markup;
mod media_table;
mod rich_inline;
mod selectable_text;

pub(crate) use badges::{
    ShieldsBadgeFallback, parse_shields_badge_fallback, render_shields_badge_pill,
};
pub use inline_markup::render_inline_markup_text_with_refs;
pub(crate) use inline_markup::split_table_cell_br_lines;
pub(crate) use media_table::{
    DimHint, ImgStyleHints, compute_html_img_display_size, parse_img_style_hints,
};
use rich_inline::is_rendered_as_block;
use selectable_text::build_selectable_html_element;
pub use selectable_text::{HtmlSelectionContext, HtmlTextLayoutReport};

use crate::image_fast::{
    ImageProbeKey, PreviewImageSource, RemoteImageRequest, spawn_image_probes,
};
use crate::mermaid::{MermaidRenderJob, spawn_mermaid_renders};
use crate::syntax::{HighlightJob, spawn_highlight_jobs};
use gpui::{
    AnyElement, App, ClickEvent, Context, Font, InteractiveText, RenderImage, SharedString,
    StyledText, TextAlign, TextRun, div, prelude::*, px,
};
use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use zeroview_core::{HtmlAlign, HtmlNode};
use zeroview_theme::Theme;

/// 判断 HTML 内部点击事件是否因拖动超过 4px 而应让位于文本拖选。
pub(super) fn click_moved_past_drag_threshold(ev: &ClickEvent) -> bool {
    match ev {
        ClickEvent::Mouse(m) => {
            let dx = f32::from(m.up.position.x - m.down.position.x);
            let dy = f32::from(m.up.position.y - m.down.position.y);
            dx * dx + dy * dy > 16.0
        }
        ClickEvent::Keyboard(_) => false,
    }
}

/// 链接点击回调：由编辑器注入，统一处理锚点/相对路径/外链跳转。
pub type LinkClickHandler = std::rc::Rc<dyn Fn(&str, &mut App)>;

/// 图片弹出独立预览窗口回调：由编辑器注入，统一为 HTML 块中图片与内联 SVG 提供缩放/拖动独立窗口。
pub type ImagePopOutHandler = std::rc::Rc<
    dyn Fn(PreviewImageSource, String, Option<Arc<RenderImage>>, Option<(f32, f32)>, &mut App),
>;

/// HTML `<details>` 折叠状态切换回调。
type DetailsToggleHandler = std::rc::Rc<dyn Fn(u64, &mut App) + 'static>;
/// 宿主视图重绘回调（供远程图片加载失败卡片「重试」按钮使用）。
type NotifyHandler = std::rc::Rc<dyn Fn(&mut App) + 'static>;
/// HTML 宽表横向滚动条按下拖拽回调（传入表键、鼠标窗口 X、轨道左缘与轨道宽）。
type HtmlTableHScrollDownHandler = std::rc::Rc<
    dyn Fn(crate::table_scroll::TableScrollKey, gpui::Pixels, f32, f32, &mut App) + 'static,
>;

/// HTML 宽表横向滚动条宿主上下文（向编辑器共享持久句柄并转发横条拖拽事件）。
pub(crate) struct HtmlTableHScrollContext {
    pub store: std::rc::Rc<std::cell::RefCell<crate::table_scroll::TableHScrollStore>>,
    pub active_drag_key: Option<crate::table_scroll::TableScrollKey>,
    pub on_mouse_down: HtmlTableHScrollDownHandler,
}

pub struct HtmlRenderer<'a> {
    theme: &'a Theme,
    body_font: Font,
    italic_body_font: Font,
    mono_font: Font,
    text_system: Arc<gpui::TextSystem>,
    base_sz: f32,
    line_height_mult: f32,
    /// 正文可用宽度（列宽，单位 px）。百分比宽度图片、表格列宽都要按它换算。
    content_w: f32,
    doc_path: Option<&'a Path>,
    block_ix: usize,
    seq: usize,
    detail_seq: usize,
    table_seq: usize,
    toggled_details: &'a HashSet<u64>,
    on_toggle_details: DetailsToggleHandler,
    /// 触发宿主视图重绘（供远程图片失败卡片「重试」按钮使用）。
    on_notify: NotifyHandler,
    /// 仅在按住跳转修饰键时由编辑器注入，未注入时链接不可点击。
    on_link: Option<LinkClickHandler>,
    /// 图片独立预览窗口回调（供 `<img>`、`<svg>`、`<picture>`、`<object>`、`<embed>` 与背景图复用）。
    on_image_popout: Option<ImagePopOutHandler>,
    /// 宿主注入的 HTML 块选区上下文（`Some` 时渲染可选中文本并上报布局记录）。
    selection_ctx: Option<HtmlSelectionContext>,
    /// 宿主注入的 HTML 宽表横向滚动上下文（与 GFM 宽表共用内联 + 吸底滚动条机制）。
    table_hscroll: Option<HtmlTableHScrollContext>,
    /// 在 `selection_ctx.raw_source` 中按顺序追踪文本映射游标。
    source_cursor: usize,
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
        on_image_popout: Option<ImagePopOutHandler>,
        selection_ctx: Option<HtmlSelectionContext>,
        table_hscroll: Option<HtmlTableHScrollContext>,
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
            table_seq: 0,
            toggled_details,
            on_toggle_details: toggle_rc,
            on_notify: notify_rc,
            on_link,
            on_image_popout,
            selection_ctx,
            table_hscroll,
            source_cursor: 0,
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

    /// 构造支持主文档连续拖选的 HTML 文本元素；若未注入选区上下文则回退 `StyledText`/`InteractiveText`。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_text_element(
        &mut self,
        id: (&'static str, usize),
        text: String,
        runs: Vec<TextRun>,
        clickable_ranges: Vec<Range<usize>>,
        urls: Vec<String>,
        font_size: f32,
        line_height_px: f32,
        align: HtmlAlign,
        allow_shrink_width: bool,
    ) -> AnyElement {
        if let Some(sel_ctx) = self.selection_ctx.clone() {
            let text_align = match align {
                HtmlAlign::Center => TextAlign::Center,
                HtmlAlign::Right => TextAlign::Right,
                HtmlAlign::Default | HtmlAlign::Left => TextAlign::Left,
            };
            return build_selectable_html_element(
                text,
                runs,
                clickable_ranges,
                urls,
                font_size,
                line_height_px,
                text_align,
                allow_shrink_width,
                &sel_ctx,
                &mut self.source_cursor,
            );
        }

        let shared_text: SharedString = text.into();
        let styled = StyledText::new(shared_text).with_runs(runs);
        match self.on_link.clone() {
            Some(on_link) if !clickable_ranges.is_empty() => InteractiveText::new(id, styled)
                .on_click(clickable_ranges, move |ix, _, cx| {
                    if let Some(url) = urls.get(ix)
                        && !url.is_empty()
                    {
                        on_link(url, cx);
                    }
                })
                .on_hover(|_, _, window, _| window.refresh())
                .into_any_element(),
            _ => styled.into_any_element(),
        }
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
}

#[cfg(test)]
mod tests;
