//! HTML 与内嵌 Markdown 块级渲染器门面及核心调度。

mod badges;
mod blocks;
mod inline_markup;
mod media_table;
mod rich_inline;

pub(crate) use badges::{
    ShieldsBadgeFallback, parse_shields_badge_fallback, render_shields_badge_pill,
};
pub use inline_markup::render_inline_markup_text_with_refs;
pub(crate) use inline_markup::split_table_cell_br_lines;
pub(crate) use media_table::{
    DimHint, ImgStyleHints, compute_html_img_display_size, parse_img_style_hints,
};
use rich_inline::is_rendered_as_block;

use crate::image_fast::{
    ImageProbeKey, PreviewImageSource, RemoteImageRequest, spawn_image_probes,
};
use crate::mermaid::{MermaidRenderJob, spawn_mermaid_renders};
use crate::syntax::{HighlightJob, spawn_highlight_jobs};
use gpui::{AnyElement, App, Context, Font, RenderImage, div, prelude::*, px};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use zeroview_core::{HtmlAlign, HtmlNode};
use zeroview_theme::Theme;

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
    toggled_details: &'a HashSet<u64>,
    on_toggle_details: DetailsToggleHandler,
    /// 触发宿主视图重绘（供远程图片失败卡片「重试」按钮使用）。
    on_notify: NotifyHandler,
    /// 仅在按住跳转修饰键时由编辑器注入，未注入时链接不可点击。
    on_link: Option<LinkClickHandler>,
    /// 图片独立预览窗口回调（供 `<img>`、`<svg>`、`<picture>`、`<object>`、`<embed>` 与背景图复用）。
    on_image_popout: Option<ImagePopOutHandler>,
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
            on_image_popout,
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
}

#[cfg(test)]
mod tests;
