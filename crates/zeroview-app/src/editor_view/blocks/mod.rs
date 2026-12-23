//! 编辑器块级渲染派发层：定义帧不可变上下文 `BlockRenderCtx` 并按 `BlockKind` 分发到各专责模块。

pub(in crate::editor_view) mod code;
pub(in crate::editor_view) mod media;

pub(in crate::editor_view) use super::block_drag_host::BlockRowDecoration;
pub(in crate::editor_view) use code::MermaidPan;
pub use code::MermaidView;

use super::MarkdownEditor;
use super::blank_line_height_px;
use super::live_line::LiveLineSpec;
use super::state::RenderPendingJobs;
use super::table::ActiveTableSource;
use crate::icons::{UiIcon, ui_icon};
use crate::math_render::MathElement;
use crate::theme_ext::{RgbaExt, ScrollAxisExt};
use gpui::{
    Context, Font, FontWeight, Hsla, IntoElement, MouseButton, SharedString, Window, div, point,
    prelude::*, px,
};
use zeroview_core::{
    BlockKind, CalloutKind, InlineSpanKind, MarkdownBlock, TableAlign, TableModel, ViewMode,
    expand_emoji_shortcodes_in_text, is_thematic_break, parse_atx_heading, parse_blockquote_prefix,
    parse_inline_spans, parse_list_item_prefix, parse_standalone_ref_image,
};
use zeroview_theme::RgbaColor;

/// 单个 Markdown 块渲染帧的不可变共享上下文。
pub(in crate::editor_view) struct BlockRenderCtx<'a> {
    pub block_ix: usize,
    pub block: &'a MarkdownBlock,
    pub is_active: bool,
    pub base_sz: f32,
    pub max_content_w: f32,
    pub body_font: Font,
    pub mono_font: Font,
    pub text_primary: Hsla,
    pub is_empty_doc: bool,
}

/// 列表项块渲染所需的轻量解构参数。
struct ListItemRenderSpec {
    ordered: bool,
    number: Option<u64>,
    indent: usize,
    task: Option<bool>,
    content_start: usize,
}

impl MarkdownEditor {
    /// 按当前视图模式与 `BlockKind` 编译期派发块渲染，并在实时预览非激活块上施加专注模式淡化。
    pub(in crate::editor_view) fn render_block(
        &self,
        block_ix: usize,
        block: &MarkdownBlock,
        active_block_ix: Option<usize>,
        pending: &mut RenderPendingJobs,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let is_active = active_block_ix == Some(block_ix);
        let source_mode = self.doc.view_mode == ViewMode::Source;
        let base_sz = self.base_font_size();
        let body_font = self.body_font();
        let mono_font = self.mono_font();
        let text_primary = self.theme.colors.text_primary.gpui();
        let is_empty_doc = self.doc.buffer.is_empty();

        // 源码模式下每行均使用等宽字体直接渲染可见语法标记
        if source_mode {
            return self.render_source_mode_block(
                block,
                base_sz,
                &mono_font,
                text_primary,
                is_empty_doc,
                cx,
            );
        }

        let sel_range = self.doc.selection.range();
        let block_in_selection = !sel_range.is_empty()
            && sel_range.start < block.range.end
            && sel_range.end > block.range.start;
        let dim_opacity = if self.config.focus_mode && !is_active && !block_in_selection {
            0.28
        } else {
            1.0
        };
        let max_content_w =
            self.effective_content_width(self.config.content_max_width.clamp(560.0, 1400.0));
        let ctx = BlockRenderCtx {
            block_ix,
            block,
            is_active,
            base_sz,
            max_content_w,
            body_font,
            mono_font,
            text_primary,
            is_empty_doc,
        };

        let el = match &block.kind {
            BlockKind::BlankLine => self.render_blank_line_block(&ctx, cx),
            BlockKind::Frontmatter { .. } => self.render_frontmatter_block(&ctx, cx),
            BlockKind::Heading {
                level,
                marker_range,
                ..
            } => self.render_heading_block(&ctx, *level, marker_range.len(), cx),
            BlockKind::Paragraph { .. } => self.render_paragraph_block(&ctx, pending, cx),
            BlockKind::Blockquote {
                depth,
                marker_range,
                ..
            } => self.render_blockquote_block(&ctx, *depth, marker_range.len(), pending, cx),
            BlockKind::Callout { kind, title, .. } => {
                self.render_callout_block(&ctx, *kind, title.as_deref(), pending, cx)
            }
            BlockKind::ListItem {
                ordered,
                number,
                indent,
                task,
                content_range,
                ..
            } => self.render_list_item_block(
                &ctx,
                ListItemRenderSpec {
                    ordered: *ordered,
                    number: *number,
                    indent: *indent,
                    task: *task,
                    content_start: content_range.start,
                },
                pending,
                cx,
            ),
            BlockKind::CodeBlock {
                lang,
                code_range,
                closed,
                ..
            } => {
                let code_el =
                    self.render_code_block(&ctx, lang.as_deref(), code_range, *closed, pending, cx);
                let list_indent = self.list_continuation_indent_px(ctx.block_ix).0;
                if list_indent > 0.0 {
                    div()
                        .w_full()
                        .min_w_0()
                        .pl(px(list_indent))
                        .child(code_el)
                        .into_any_element()
                } else {
                    code_el
                }
            }
            BlockKind::MathBlock { content_range, .. } => {
                self.render_math_block(&ctx, content_range, cx)
            }
            BlockKind::Table { model, .. } => self.render_table_block(&ctx, model, pending, cx),
            BlockKind::HtmlBlock { raw } => self.render_html_block(&ctx, raw, pending, cx),
            BlockKind::ThematicBreak => self.render_thematic_break_block(&ctx, cx),
            BlockKind::Toc => self.render_toc_block(&ctx, cx),
            BlockKind::ImageBlock { alt, url, .. } => {
                self.render_image_block(&ctx, alt, url, pending, cx)
            }
            BlockKind::LinkDef {
                display_label,
                url,
                title,
                ..
            } => {
                self.render_link_def_block(&ctx, display_label, url, title.as_deref(), pending, cx)
            }
            BlockKind::FootnoteDef {
                label,
                display_label,
                content_range,
                ..
            } => {
                self.render_footnote_def_block(&ctx, label, display_label, content_range.start, cx)
            }
        };

        let _ = window;
        if dim_opacity < 1.0 {
            div()
                .w_full()
                .min_w_0()
                .opacity(dim_opacity)
                .child(el)
                .into_any_element()
        } else {
            el
        }
    }

    /// 源码模式下的块逐行等宽渲染。
    fn render_source_mode_block(
        &self,
        block: &MarkdownBlock,
        base_sz: f32,
        mono_font: &Font,
        text_primary: Hsla,
        is_empty_doc: bool,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let mut container = div().flex().flex_col().w_full();
        for line_idx in block.line_range.clone() {
            let placeholder = if is_empty_doc && line_idx == 0 {
                Some(SharedString::from("Start writing Markdown..."))
            } else {
                None
            };
            container = container.child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .when(self.doc.cursor_line() == line_idx, |d| {
                        d.bg(self.theme.colors.active_line_bg.gpui())
                    })
                    .child(
                        self.make_live_line(
                            LiveLineSpec::plain(
                                line_idx,
                                mono_font.clone(),
                                base_sz * 0.92,
                                text_primary,
                            )
                            .with_placeholder(placeholder),
                            cx,
                        ),
                    ),
            );
        }
        container.into_any_element()
    }

    /// 渲染空行块（恒定 1.0x 行高，避免光标移动引起垂直跳变）。
    fn render_blank_line_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let line_idx = ctx.block.line_range.start;
        // 空行统一采用恒定 1.0x 行高（不再区分光标是否在当前行），
        // 与高度估算严格一致，彻底消除光标经过空行时的垂直跳变。
        let row_h = blank_line_height_px(ctx.base_sz, self.config.line_height);
        let mut line = self.make_live_line(
            LiveLineSpec::plain(
                line_idx,
                ctx.body_font.clone(),
                ctx.base_sz,
                ctx.text_primary,
            ),
            cx,
        );
        line.line_height = px(row_h);
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(line)
            .into_any_element()
    }

    /// 渲染 YAML Frontmatter 块（折叠占位条或可编辑源码卡片）。
    fn render_frontmatter_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let block_ix = ctx.block_ix;
        if self.active_source_block == Some(block_ix) {
            let mut box_el = div()
                .w_full()
                .min_w_0()
                .my_2()
                .p_3()
                .rounded_md()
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
                        .child("YAML Frontmatter")
                        .child(
                            div()
                                .id(("fm-done", block_ix))
                                .px_2()
                                .py(px(1.0))
                                .rounded(px(3.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(self.theme.colors.border_subtle.gpui()))
                                .on_mouse_down(MouseButton::Left, |ev, _, cx| {
                                    // Shift+点击放行给编辑区做选区扩展。
                                    if !ev.modifiers.shift {
                                        cx.stop_propagation();
                                    }
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.active_source_block = None;
                                    cx.notify();
                                }))
                                .child("收起"),
                        ),
                );
            for line_idx in ctx.block.line_range.clone() {
                box_el = box_el.child(self.make_live_line(
                    LiveLineSpec::raw(
                        line_idx,
                        ctx.mono_font.clone(),
                        ctx.base_sz * 0.85,
                        self.theme.colors.text_secondary.gpui(),
                    ),
                    cx,
                ));
            }
            box_el.into_any_element()
        } else {
            let first_byte = ctx.block.range.start;
            let block_range = ctx.block.range.clone();
            let line_idx = ctx.block.line_range.start;
            div()
                .id(("frontmatter", block_ix))
                .relative()
                .w_full()
                .min_w_0()
                .my_2()
                .px_3()
                .py_1()
                .rounded_md()
                .bg(self.theme.colors.code_bg.gpui())
                .border_1()
                .border_color(self.theme.colors.border_subtle.gpui())
                .text_xs()
                .text_color(self.theme.colors.text_muted.gpui())
                .cursor_pointer()
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    if this.should_ignore_block_click(ev) {
                        return;
                    }
                    window.focus(&this.focus_handle);
                    this.active_source_block = Some(block_ix);
                    this.doc.set_cursor(first_byte, false);
                    cx.notify();
                }))
                .child("YAML Frontmatter (点击编辑)")
                .child(self.block_selection_probe(line_idx, block_range, 6.0, true))
                .into_any_element()
        }
    }

    /// 渲染 H1–H6 标题块及左侧外挂 `Hx` 级别徽标选择器触发器。
    fn render_heading_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        level: u8,
        prefix_len: usize,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let line_idx = ctx.block.line_range.start;
        let base_sz = ctx.base_sz;
        let scale = match level {
            1 => 2.00,
            2 => 1.50,
            3 => 1.25,
            4 => 1.08,
            5 => 1.00,
            _ => 0.94,
        };
        let mut heading_font = ctx.body_font.clone();
        heading_font.weight = FontWeight::BOLD;
        let show_border = level <= 2;
        let top_pad_px = if level == 1 {
            18.0
        } else if level == 2 {
            14.0
        } else {
            10.0
        };
        let is_live_preview = self.doc.view_mode == ViewMode::LivePreview;
        let is_cursor_line = self.doc.cursor_line() == line_idx;
        let is_picker_open = self.heading_picker_line == Some(line_idx);
        let always_visible = is_cursor_line || is_picker_open;
        let badge_interactive = !self.doc.is_loading_full;
        let row_group = SharedString::from(format!("heading-row-{line_idx}"));
        // 左侧外挂 H1–H6 徽标垂直居中对齐标题首行，不占正文宽度、不触发水平位移。
        let badge_top =
            top_pad_px + ((base_sz * scale * self.config.line_height) - 18.0).max(0.0) * 0.5;
        let badge_text_color = if is_picker_open {
            self.theme.colors.accent.gpui()
        } else {
            self.theme.colors.syntax_marker.gpui()
        };
        let badge_bg_color = if is_picker_open {
            self.theme.colors.accent_soft.gpui()
        } else {
            self.theme.colors.code_inline_bg.gpui().opacity(0.65)
        };
        let badge_hover_bg = self.theme.colors.accent_soft.gpui();
        let badge_hover_fg = self.theme.colors.accent.gpui();
        let badge_border = if is_picker_open {
            self.theme.colors.accent.gpui()
        } else {
            self.theme.colors.border_subtle.gpui().opacity(0.0)
        };

        div()
            .relative()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .pt(px(top_pad_px))
            .pb(px(if show_border { 4.0 } else { 2.0 }))
            .mb(px(6.0))
            .when(show_border, |d| {
                d.border_b_1()
                    .border_color(self.theme.colors.border_subtle.gpui())
            })
            .when(is_live_preview, |d| {
                d.child(
                    div()
                        .id(("heading-badge", line_idx))
                        .absolute()
                        .left(px(-30.0))
                        .top(px(badge_top))
                        .w(px(24.0))
                        .h(px(18.0))
                        .rounded(px(4.0))
                        .bg(badge_bg_color)
                        .border_1()
                        .border_color(badge_border)
                        .flex()
                        .items_center()
                        .justify_center()
                        .font(ctx.mono_font.clone())
                        .text_size(px(10.5))
                        .text_color(badge_text_color)
                        .when(!always_visible, |b| {
                            b.opacity(0.0)
                                .group_hover(row_group.clone(), |s| s.opacity(1.0))
                        })
                        .when(badge_interactive, |b| {
                            b.cursor_pointer()
                                .hover(move |s| {
                                    s.opacity(1.0)
                                        .bg(badge_hover_bg)
                                        .text_color(badge_hover_fg)
                                        .border_color(badge_hover_fg.opacity(0.45))
                                })
                                .on_mouse_down(MouseButton::Left, |ev, _, cx| {
                                    // Shift+点击放行给编辑区做选区扩展。
                                    if !ev.modifiers.shift {
                                        cx.stop_propagation();
                                    }
                                })
                                .on_click(cx.listener(
                                    move |this, ev: &gpui::ClickEvent, _window, cx| {
                                        if ev.modifiers().shift
                                            || this.should_ignore_block_click(ev)
                                        {
                                            return;
                                        }
                                        let anchor =
                                            point(ev.position().x, ev.position().y + px(8.0));
                                        this.open_heading_level_picker(line_idx, anchor, cx);
                                    },
                                ))
                        })
                        .child(format!("H{level}")),
                )
            })
            .child(
                self.make_live_line(
                    LiveLineSpec::plain(
                        line_idx,
                        heading_font,
                        base_sz * scale,
                        if level == 6 {
                            self.theme.colors.quote_text.gpui()
                        } else {
                            ctx.text_primary
                        },
                    )
                    .with_hidden_prefix(prefix_len),
                    cx,
                ),
            )
            .when_some(
                self.render_active_inline_math_preview(line_idx, prefix_len, ctx),
                |d, preview| d.child(preview),
            )
            .into_any_element()
    }

    /// 渲染普通正文段落块及下方可选的行内图片并排预览带。
    /// 若独占整行为引用式图片（`![alt][ref]` / `![ref][]` / `![ref]`）且非编辑态，直接提升为独立图片块渲染。
    fn render_paragraph_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        pending: &mut RenderPendingJobs,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let line_idx = ctx.block.line_range.start;
        if !ctx.is_active
            && self.active_source_block != Some(ctx.block_ix)
            && !self.doc.link_defs.is_empty()
            && ctx.block.line_range.len() == 1
        {
            let line_text = self.doc.buffer.line_text(line_idx);
            if let Some((alt, ref_label)) = parse_standalone_ref_image(&line_text)
                && let Some(resolved_url) = self.doc.resolve_ref_url(&ref_label)
            {
                return self.render_image_block(ctx, &alt, resolved_url, pending, cx);
            }
        }
        let placeholder = if ctx.is_empty_doc && line_idx == 0 {
            Some(SharedString::from("开始书写 Markdown..."))
        } else {
            None
        };
        let (list_indent_px, hidden_indent_bytes) = self.list_continuation_indent_px(ctx.block_ix);
        let inline_imgs = self.extract_line_inline_images(line_idx, hidden_indent_bytes);
        let strip_el = (!inline_imgs.is_empty()).then(|| {
            self.render_inline_image_strip(
                ctx.block_ix,
                &inline_imgs,
                (ctx.max_content_w - list_indent_px - 4.0).max(80.0),
                pending,
                cx,
            )
        });
        let mut line_spec = LiveLineSpec::plain(
            line_idx,
            ctx.body_font.clone(),
            ctx.base_sz,
            ctx.text_primary,
        )
        .with_placeholder(placeholder);
        if hidden_indent_bytes > 0 {
            line_spec = line_spec.with_hidden_prefix(hidden_indent_bytes);
        }
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .when(list_indent_px > 0.0, |d| d.pl(px(list_indent_px)))
            .py(px(2.0))
            .mb(px(2.0))
            .child(self.make_live_line(line_spec, cx))
            .when_some(
                self.render_active_inline_math_preview(line_idx, hidden_indent_bytes, ctx),
                |d, preview| d.child(preview),
            )
            .when_some(strip_el, |d, strip| d.child(strip))
            .into_any_element()
    }

    /// 当实时预览下折叠光标正位于某行内公式 `$...$` 内部时，在当前行下方展示紧凑的实时排版预览条（对标 Typora）。
    fn render_active_inline_math_preview(
        &self,
        line_idx: usize,
        parse_start_rel: usize,
        ctx: &BlockRenderCtx<'_>,
    ) -> Option<gpui::AnyElement> {
        if self.doc.view_mode != ViewMode::LivePreview
            || !self.doc.selection.is_collapsed()
            || self.doc.cursor_line() != line_idx
        {
            return None;
        }
        let line_text = self.doc.buffer.line_text(line_idx);
        if !line_text.as_bytes().contains(&b'$') {
            return None;
        }
        let line_start = self.doc.buffer.line_byte_range(line_idx).start;
        let rel = zeroview_core::clamp_char_boundary(&line_text, parse_start_rel);
        let caret = self.doc.cursor_byte();
        let spans = parse_inline_spans(&line_text[rel..], line_start + rel);
        let active_span = spans.into_iter().find(|sp| {
            sp.kind == InlineSpanKind::InlineMath
                && caret >= sp.full_range.start
                && caret <= sp.full_range.end
        })?;
        let rs = active_span.content_range.start.saturating_sub(line_start);
        let re = active_span.content_range.end.saturating_sub(line_start);
        if rs >= re
            || re > line_text.len()
            || !line_text.is_char_boundary(rs)
            || !line_text.is_char_boundary(re)
        {
            return None;
        }
        let expr = line_text[rs..re].trim();
        if expr.is_empty() {
            return None;
        }
        Some(
            div()
                .mt_1()
                .mb_1()
                .px_3()
                .py_1p5()
                .rounded(px(5.0))
                .bg(self.theme.colors.code_bg.gpui().opacity(0.88))
                .border_1()
                .border_color(self.theme.colors.border_subtle.gpui())
                .flex()
                .flex_row()
                .items_center()
                .gap_2p5()
                .min_w_0()
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(self.theme.colors.text_muted.gpui())
                        .child("LaTeX"),
                )
                .child(
                    div()
                        .id(("inline-math-preview", line_idx))
                        .flex_1()
                        .min_w_0()
                        .overflow_x_scroll()
                        .restrict_scroll_to_axis()
                        .flex()
                        .flex_row()
                        .items_center()
                        .child(div().flex_shrink_0().child(MathElement {
                            expr: expr.to_string(),
                            font_size: (ctx.base_sz * 1.04).max(12.0),
                            color: ctx.text_primary,
                            text_font: ctx.body_font.clone(),
                            mono_font: ctx.mono_font.clone(),
                            display_mode: false,
                        })),
                )
                .into_any_element(),
        )
    }

    /// 检测位于列表项下方的缩进续段或缩进围栏代码块，返回 `(视觉左缩进像素, 需隐藏的前导空白字节数)`。
    fn list_continuation_indent_px(&self, block_ix: usize) -> (f32, usize) {
        let Some(block) = self.doc.blocks.get(block_ix) else {
            return (0.0, 0);
        };
        let line_text = self.doc.buffer.line_text(block.line_range.start);
        let mut spaces = 0usize;
        let mut byte_len = 0usize;
        for ch in line_text.chars() {
            match ch {
                ' ' => {
                    spaces += 1;
                    byte_len += 1;
                }
                '\t' => {
                    spaces += 4;
                    byte_len += 1;
                }
                _ => break,
            }
        }
        if spaces < 2 {
            return (0.0, 0);
        }
        // 向前跨过最多 1 个空行或同缩进续块检查是否存在归属的 `ListItem`
        let mut probe = block_ix;
        let mut blanks = 0usize;
        let mut steps = 0usize;
        while probe > 0 && steps < 8 {
            probe -= 1;
            steps += 1;
            match &self.doc.blocks[probe].kind {
                BlockKind::BlankLine => {
                    blanks += 1;
                    if blanks > 1 {
                        break;
                    }
                }
                BlockKind::ListItem { .. } => {
                    let level = (spaces / 2).clamp(1, 6);
                    return (level as f32 * 22.0 + 4.0, byte_len);
                }
                BlockKind::Paragraph { .. } | BlockKind::CodeBlock { .. } => {
                    let prev_text = self
                        .doc
                        .buffer
                        .line_text(self.doc.blocks[probe].line_range.start);
                    if !prev_text.starts_with("  ") && !prev_text.starts_with('\t') {
                        break;
                    }
                }
                _ => break,
            }
        }
        (0.0, 0)
    }

    /// 渲染引用块或 Callout 内部单行：自动识别内嵌标题（`> ## `）、内嵌列表/任务项（`> - `）与内嵌分割线（`> ---`），
    /// 同时保持底层 `LiveLineElement` 无损字节映射与实时编辑/拖选。
    #[allow(clippy::too_many_arguments)]
    fn render_quoted_inner_line(
        &self,
        ctx: &BlockRenderCtx<'_>,
        line_idx: usize,
        prefix_len: usize,
        text_color: Hsla,
        max_w: f32,
        pending: &mut RenderPendingJobs,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let line_text = self.doc.buffer.line_text(line_idx);
        let safe_prefix = zeroview_core::clamp_char_boundary(&line_text, prefix_len);
        let inner = &line_text[safe_prefix..];
        let inner_trimmed = inner.trim();

        // 1. 引用内分割线 `> ---`
        if !inner_trimmed.is_empty()
            && is_thematic_break(inner_trimmed)
            && !(ctx.is_active
                && self.doc.cursor_line() == line_idx
                && self.doc.selection.is_collapsed())
        {
            let line_range = self.doc.buffer.line_byte_range(line_idx);
            let jump_offset = line_range.start + safe_prefix;
            return div()
                .id(("quote-hr", line_idx))
                .relative()
                .w_full()
                .py_2()
                .cursor_pointer()
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    if this.should_ignore_block_click(ev) {
                        return;
                    }
                    window.focus(&this.focus_handle);
                    this.doc.set_cursor(jump_offset, false);
                    cx.notify();
                }))
                .child(
                    div()
                        .w_full()
                        .h(px(1.5))
                        .bg(self.theme.colors.border_subtle.gpui()),
                )
                .child(self.block_selection_probe(line_idx, line_range, 3.0, true))
                .into_any_element();
        }

        // 2. 引用内标题 `> ## 子标题`
        if inner.trim_start().starts_with('#')
            && let Some((level, h_marker)) = parse_atx_heading(inner)
        {
            let scale = match level {
                1 => 1.55,
                2 => 1.32,
                3 => 1.16,
                4 => 1.06,
                _ => 1.00,
            };
            let mut h_font = ctx.body_font.clone();
            h_font.weight = FontWeight::BOLD;
            return div()
                .w_full()
                .min_w_0()
                .pt(px(3.0))
                .pb(px(1.0))
                .child(
                    self.make_live_line(
                        LiveLineSpec::plain(
                            line_idx,
                            h_font,
                            ctx.base_sz * scale,
                            ctx.text_primary,
                        )
                        .with_hidden_prefix(safe_prefix + h_marker),
                        cx,
                    ),
                )
                .into_any_element();
        }

        // 3. 引用内列表/任务项 `> - 条目` / `> 1. 条目` / `> - [x] 已完成`
        if let Some(parsed) = parse_list_item_prefix(inner) {
            let total_prefix = safe_prefix + parsed.content_start;
            let indent_px = (parsed.indent as f32) * 18.0;
            let checked = parsed.task == Some(true);
            let item_color = if checked {
                self.theme.colors.text_muted.gpui()
            } else {
                text_color
            };
            let marker: gpui::AnyElement = if let Some(is_checked) = parsed.task {
                let accent = self.theme.colors.accent.gpui();
                let border = self.theme.colors.border.gpui();
                div()
                    .w(px(13.0))
                    .h(px(13.0))
                    .mt(px(5.0))
                    .mr(px(7.0))
                    .rounded(px(3.0))
                    .border_1()
                    .border_color(if is_checked { accent } else { border })
                    .when(is_checked, |d| d.bg(accent))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(is_checked, |d| {
                        d.child(ui_icon(UiIcon::Check, 9.5, gpui::white()))
                    })
                    .into_any_element()
            } else if parsed.ordered {
                div()
                    .min_w(px(20.0))
                    .pr_1()
                    .pt(px(1.0))
                    .text_size(px(ctx.base_sz))
                    .text_color(self.theme.colors.text_secondary.gpui())
                    .child(format!("{}.", parsed.number.unwrap_or(1)))
                    .into_any_element()
            } else {
                div()
                    .w(px(16.0))
                    .pt(px(1.0))
                    .text_size(px(ctx.base_sz))
                    .text_color(self.theme.colors.text_secondary.gpui())
                    .child(if parsed.indent.is_multiple_of(2) {
                        "•"
                    } else {
                        "◦"
                    })
                    .into_any_element()
            };
            let inline_imgs = self.extract_line_inline_images(line_idx, total_prefix);
            let strip_el = (!inline_imgs.is_empty()).then(|| {
                self.render_inline_image_strip(
                    ctx.block_ix,
                    &inline_imgs,
                    (max_w - indent_px - 24.0).max(80.0),
                    pending,
                    cx,
                )
            });
            return div()
                .w_full()
                .min_w_0()
                .pl(px(indent_px))
                .flex()
                .flex_row()
                .items_start()
                .child(marker)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            self.make_live_line(
                                LiveLineSpec::plain(
                                    line_idx,
                                    ctx.body_font.clone(),
                                    ctx.base_sz,
                                    item_color,
                                )
                                .with_hidden_prefix(total_prefix),
                                cx,
                            ),
                        )
                        .when_some(strip_el, |d, strip| d.child(strip)),
                )
                .into_any_element();
        }

        // 4. 常规引用正文行
        let inline_imgs = self.extract_line_inline_images(line_idx, safe_prefix);
        let strip_el = (!inline_imgs.is_empty()).then(|| {
            self.render_inline_image_strip(ctx.block_ix, &inline_imgs, max_w, pending, cx)
        });
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                self.make_live_line(
                    LiveLineSpec::plain(line_idx, ctx.body_font.clone(), ctx.base_sz, text_color)
                        .with_hidden_prefix(safe_prefix),
                    cx,
                ),
            )
            .when_some(
                self.render_active_inline_math_preview(line_idx, safe_prefix, ctx),
                |d, preview| d.child(preview),
            )
            .when_some(strip_el, |d, strip| d.child(strip))
            .into_any_element()
    }

    /// 渲染连续无缝引用块（合并相邻 `Blockquote` 间隙、绘制多级 `>>` 嵌套竖线，并支持内嵌标题/列表/分割线）。
    fn render_blockquote_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        depth: u8,
        prefix_len: usize,
        pending: &mut RenderPendingJobs,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let line_idx = ctx.block.line_range.start;
        let prev_is_quote = ctx.block_ix > 0
            && matches!(
                self.doc.blocks.get(ctx.block_ix - 1).map(|b| &b.kind),
                Some(BlockKind::Blockquote { .. })
            );
        let next_is_quote = matches!(
            self.doc.blocks.get(ctx.block_ix + 1).map(|b| &b.kind),
            Some(BlockKind::Blockquote { .. })
        );
        let levels = depth.clamp(1, 5) as usize;
        let border_col = self.theme.colors.quote_border.gpui();
        let tint_alpha = if self.theme.is_dark { 0.08 } else { 0.045 };
        let inner_max_w =
            (ctx.max_content_w - 28.0 - (levels.saturating_sub(1) as f32) * 14.0).max(80.0);

        let mut content = self.render_quoted_inner_line(
            ctx,
            line_idx,
            prefix_len,
            self.theme.colors.quote_text.gpui(),
            inner_max_w,
            pending,
            cx,
        );
        // 多级嵌套引用（`>>` / `>>>`）：逐层套上柔和的次级左竖线，直观区分引用深度。
        for lvl in (1..levels).rev() {
            let rail_alpha = (0.78 - (lvl as f32) * 0.12).max(0.35);
            content = div()
                .w_full()
                .min_w_0()
                .pl_3()
                .border_l_2()
                .border_color(border_col.opacity(rail_alpha))
                .child(content)
                .into_any_element();
        }

        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .mt(px(if prev_is_quote { 0.0 } else { 4.0 }))
            .mb(px(if next_is_quote { 0.0 } else { 4.0 }))
            .pt(px(if prev_is_quote { 1.5 } else { 5.0 }))
            .pb(px(if next_is_quote { 1.5 } else { 5.0 }))
            .pl_4()
            .pr_3()
            .bg(border_col.opacity(tint_alpha))
            .when(!prev_is_quote, |d| d.rounded_t(px(4.0)))
            .when(!next_is_quote, |d| d.rounded_b(px(4.0)))
            .border_l_4()
            .border_color(border_col)
            .child(content)
            .into_any_element()
    }

    /// 返回 GitHub Alert / Callout 的语义图标与主题自适应强调色。
    fn callout_visual(&self, kind: CalloutKind) -> (UiIcon, Hsla) {
        let dark = self.theme.is_dark;
        let hex = match kind {
            CalloutKind::Note => {
                if dark {
                    0x58A6FF
                } else {
                    0x0969DA
                }
            }
            CalloutKind::Tip => {
                if dark {
                    0x3FB950
                } else {
                    0x1A7F37
                }
            }
            CalloutKind::Important => {
                if dark {
                    0xA371F7
                } else {
                    0x8250DF
                }
            }
            CalloutKind::Warning => {
                if dark {
                    0xD29922
                } else {
                    0x9A6700
                }
            }
            CalloutKind::Caution => {
                if dark {
                    0xF85149
                } else {
                    0xCF222E
                }
            }
        };
        let icon = match kind {
            CalloutKind::Note => UiIcon::Info,
            CalloutKind::Tip => UiIcon::Tip,
            CalloutKind::Important => UiIcon::Important,
            CalloutKind::Warning => UiIcon::Warning,
            CalloutKind::Caution => UiIcon::Caution,
        };
        (icon, RgbaColor::hex(hex).gpui())
    }

    /// 渲染 GitHub Alert / Callout 语义卡片（标题行点哪改哪 + 零盲区选区探针，正文每行全实时编辑与拖选）。
    fn render_callout_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        kind: CalloutKind,
        custom_title: Option<&str>,
        pending: &mut RenderPendingJobs,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let (icon, accent) = self.callout_visual(kind);
        let dark = self.theme.is_dark;
        let first_line = ctx.block.line_range.start;
        let header_editing = ctx.is_active
            && self.doc.cursor_line() == first_line
            && self.doc.selection.is_collapsed();

        let mut header_font = ctx.body_font.clone();
        header_font.weight = FontWeight::SEMIBOLD;

        let header_el: gpui::AnyElement = if header_editing {
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(ui_icon(icon, 15.0, accent))
                .child(div().flex_1().min_w_0().child(self.make_live_line(
                    LiveLineSpec::plain(first_line, header_font, ctx.base_sz * 0.95, accent),
                    cx,
                )))
                .into_any_element()
        } else {
            let first_line_range = self.doc.buffer.line_byte_range(first_line);
            let jump_offset = first_line_range.end;
            let raw_title = custom_title.unwrap_or_else(|| kind.default_title());
            let title_text = expand_emoji_shortcodes_in_text(raw_title).into_owned();
            div()
                .id(("callout-hdr", ctx.block_ix))
                .relative()
                .w_full()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    if this.should_ignore_block_click(ev) {
                        return;
                    }
                    window.focus(&this.focus_handle);
                    this.doc.set_cursor(jump_offset, false);
                    cx.notify();
                }))
                .child(ui_icon(icon, 15.0, accent))
                .child(
                    div()
                        .font(header_font)
                        .text_size(px(ctx.base_sz * 0.96))
                        .text_color(accent)
                        .child(title_text),
                )
                .child(self.block_selection_probe(first_line, first_line_range, 4.0, true))
                .into_any_element()
        };

        let mut card = div()
            .relative()
            .w_full()
            .min_w_0()
            .my_2()
            .pl(px(18.0))
            .pr_4()
            .py_2p5()
            .rounded(px(6.0))
            .overflow_hidden()
            .bg(accent.opacity(if dark { 0.11 } else { 0.06 }))
            .border_1()
            .border_color(accent.opacity(if dark { 0.28 } else { 0.20 }))
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(4.0))
                    .bg(accent),
            )
            .child(header_el);

        let body_max_w = (ctx.max_content_w - 36.0).max(80.0);
        for li in (first_line + 1)..ctx.block.line_range.end {
            let line_text = self.doc.buffer.line_text(li);
            let prefix_len = parse_blockquote_prefix(&line_text)
                .map(|(_, len)| len)
                .unwrap_or(0);
            card = card.child(self.render_quoted_inner_line(
                ctx,
                li,
                prefix_len,
                ctx.text_primary,
                body_max_w,
                pending,
                cx,
            ));
        }

        card.into_any_element()
    }

    /// 渲染文内 `[TOC]` 自动目录卡片（激活态可原地编辑 `[TOC]`，非激活态展示可点击缩进目录并挂接选区探针）。
    fn render_toc_block(&self, ctx: &BlockRenderCtx<'_>, cx: &Context<Self>) -> gpui::AnyElement {
        let line_idx = ctx.block.line_range.start;
        if (ctx.is_active && self.doc.selection.is_collapsed())
            || self.active_source_block == Some(ctx.block_ix)
        {
            return div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .py_1()
                .child(self.make_live_line(
                    LiveLineSpec::raw(
                        line_idx,
                        ctx.mono_font.clone(),
                        ctx.base_sz,
                        self.theme.colors.syntax_marker.gpui(),
                    ),
                    cx,
                ))
                .into_any_element();
        }

        let block_range = ctx.block.range.clone();
        let edit_offset = block_range.start;
        let hover_bg = self.theme.colors.accent_soft.gpui();
        let text_primary = ctx.text_primary;
        let text_muted = self.theme.colors.text_muted.gpui();
        let accent = self.theme.colors.accent.gpui();
        let min_level = self
            .doc
            .outline
            .iter()
            .map(|item| item.level)
            .min()
            .unwrap_or(1);

        let mut card = div()
            .id(("toc-card", ctx.block_ix))
            .relative()
            .w_full()
            .min_w_0()
            .my_2()
            .px_4()
            .py_3()
            .rounded_md()
            .bg(self.theme.colors.code_bg.gpui().opacity(0.65))
            .border_1()
            .border_color(self.theme.colors.border_subtle.gpui())
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .pb_1()
                    .mb_1()
                    .border_b_1()
                    .border_color(self.theme.colors.border_subtle.gpui())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text_muted)
                            .child(ui_icon(UiIcon::Outline, 13.0, text_muted))
                            .child("目录"),
                    )
                    .child(
                        div()
                            .id(("toc-edit", ctx.block_ix))
                            .px_1p5()
                            .py(px(1.0))
                            .rounded(px(3.0))
                            .text_xs()
                            .text_color(text_muted)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg).text_color(accent))
                            .on_mouse_down(MouseButton::Left, |ev, _, cx| {
                                if !ev.modifiers.shift {
                                    cx.stop_propagation();
                                }
                            })
                            .on_click(cx.listener(
                                move |this, ev: &gpui::ClickEvent, window, cx| {
                                    if ev.modifiers().shift || this.should_ignore_block_click(ev) {
                                        return;
                                    }
                                    window.focus(&this.focus_handle);
                                    this.doc.set_cursor(edit_offset, false);
                                    cx.notify();
                                },
                            ))
                            .child("编辑"),
                    ),
            );

        if self.doc.outline.is_empty() {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(text_muted)
                    .py_1()
                    .child("（文档暂无标题）"),
            );
        } else {
            const MAX_TOC_ITEMS: usize = 200;
            for (idx, item) in self.doc.outline.iter().take(MAX_TOC_ITEMS).enumerate() {
                let indent = (item.level.saturating_sub(min_level) as f32) * 14.0;
                let target_byte = item.byte_offset;
                let title = item.title.clone();
                card = card.child(
                    div()
                        .id(("toc-item", ctx.block_ix * 1024 + idx))
                        .w_full()
                        .min_w_0()
                        .pl(px(indent + 4.0))
                        .pr_2()
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .text_size(px((ctx.base_sz * 0.90).max(12.5)))
                        .text_color(if item.level == min_level {
                            text_primary
                        } else {
                            self.theme.colors.text_secondary.gpui()
                        })
                        .truncate()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg).text_color(accent))
                        .on_mouse_down(MouseButton::Left, |ev, _, cx| {
                            if !ev.modifiers.shift {
                                cx.stop_propagation();
                            }
                        })
                        .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                            if ev.modifiers().shift || this.should_ignore_block_click(ev) {
                                return;
                            }
                            window.focus(&this.focus_handle);
                            this.jump_to_byte(target_byte, cx);
                        }))
                        .child(title),
                );
            }
            if self.doc.outline.len() > MAX_TOC_ITEMS {
                card = card.child(div().text_xs().text_color(text_muted).pt_1().child(format!(
                    "… 其余 {} 个标题请使用左侧大纲查看",
                    self.doc.outline.len() - MAX_TOC_ITEMS
                )));
            }
        }

        card.child(self.block_selection_probe(line_idx, block_range, 6.0, true))
            .into_any_element()
    }

    /// 渲染 Markdown 脚注定义块（带序标徽章、原位实时编辑及 `↩` 跳转回正文按钮）。
    fn render_footnote_def_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        label: &str,
        display_label: &str,
        content_start: usize,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let block_ix = ctx.block_ix;
        let first_line = ctx.block.line_range.start;
        let prev_is_footnote = block_ix > 0
            && matches!(
                self.doc.blocks.get(block_ix - 1).map(|b| &b.kind),
                Some(BlockKind::FootnoteDef { .. })
            );
        let line_start = self.doc.buffer.line_byte_range(first_line).start;
        let prefix_len = content_start.saturating_sub(line_start);
        let badge_text = self
            .doc
            .footnote_ordinals
            .get(label)
            .map(|n| n.to_string())
            .unwrap_or_else(|| display_label.to_string());
        let label_owned = label.to_string();
        let accent = self.theme.colors.accent.gpui();
        let accent_soft = self.theme.colors.accent_soft.gpui();
        let text_secondary = self.theme.colors.text_secondary.gpui();
        let text_muted = self.theme.colors.text_muted.gpui();
        let fn_font_sz = (ctx.base_sz * 0.90).max(12.5);

        let mut lines_col = div().flex_1().min_w_0().flex().flex_col().child(
            self.make_live_line(
                LiveLineSpec::plain(
                    first_line,
                    ctx.body_font.clone(),
                    fn_font_sz,
                    text_secondary,
                )
                .with_hidden_prefix(prefix_len),
                cx,
            ),
        );
        for li in (first_line + 1)..ctx.block.line_range.end {
            let lt = self.doc.buffer.line_text(li);
            let cont_indent = lt.bytes().take_while(|&b| b == b' ' || b == b'\t').count();
            lines_col = lines_col.child(
                self.make_live_line(
                    LiveLineSpec::plain(li, ctx.body_font.clone(), fn_font_sz, text_secondary)
                        .with_hidden_prefix(cont_indent),
                    cx,
                ),
            );
        }

        div()
            .w_full()
            .min_w_0()
            .when(!prev_is_footnote, |d| {
                d.mt_3()
                    .pt_2p5()
                    .border_t_1()
                    .border_color(self.theme.colors.border_subtle.gpui())
            })
            .py(px(2.5))
            .flex()
            .flex_row()
            .items_start()
            .gap_2()
            .child(
                div()
                    .min_w(px(24.0))
                    .mt(px(3.0))
                    .px_1p5()
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(accent_soft)
                    .text_size(px((ctx.base_sz * 0.76).max(11.0)))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(badge_text),
            )
            .child(lines_col)
            .child(
                div()
                    .id(("fn-back", block_ix))
                    .mt(px(2.0))
                    .px_1p5()
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .text_size(px(12.0))
                    .text_color(text_muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(accent_soft).text_color(accent))
                    .on_mouse_down(MouseButton::Left, |ev, _, cx| {
                        if !ev.modifiers.shift {
                            cx.stop_propagation();
                        }
                    })
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                        if ev.modifiers().shift || this.should_ignore_block_click(ev) {
                            return;
                        }
                        window.focus(&this.focus_handle);
                        this.jump_back_to_footnote_ref(&label_owned, cx);
                    }))
                    .child("↩"),
            )
            .into_any_element()
    }

    /// 渲染无序/有序/任务复选框列表项块。
    fn render_list_item_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        item: ListItemRenderSpec,
        pending: &mut RenderPendingJobs,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let block_ix = ctx.block_ix;
        let line_idx = ctx.block.line_range.start;
        let line_start = self.doc.buffer.line_byte_range(line_idx).start;
        let prefix_len = item.content_start.saturating_sub(line_start);
        let indent_px = (item.indent as f32) * 22.0;
        let checked = item.task == Some(true);
        let text_col = if checked {
            self.theme.colors.text_muted.gpui()
        } else {
            ctx.text_primary
        };

        let marker_widget: gpui::AnyElement = if let Some(is_checked) = item.task {
            let accent = self.theme.colors.accent.gpui();
            let border = self.theme.colors.border.gpui();
            div()
                .id(("task-cb", block_ix))
                .w(px(14.0))
                .h(px(14.0))
                .mt(px(5.0))
                .mr(px(8.0))
                .rounded(px(3.0))
                .border_1()
                .border_color(if is_checked { accent } else { border })
                .when(is_checked, |d| d.bg(accent))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                    if this.should_ignore_block_click(ev) {
                        return;
                    }
                    if this.doc.toggle_task_block(block_ix) {
                        this.emit_changed(cx);
                    }
                }))
                .when(is_checked, |d| {
                    d.child(ui_icon(UiIcon::Check, 10.5, gpui::white()))
                })
                .into_any_element()
        } else if item.ordered {
            div()
                .min_w(px(22.0))
                .pr_1()
                .pt(px(1.0))
                .text_size(px(ctx.base_sz))
                .text_color(self.theme.colors.text_secondary.gpui())
                .child(format!("{}.", item.number.unwrap_or(1)))
                .into_any_element()
        } else {
            div()
                .w(px(18.0))
                .pt(px(1.0))
                .text_size(px(ctx.base_sz))
                .text_color(self.theme.colors.text_secondary.gpui())
                .child(if item.indent.is_multiple_of(2) {
                    "•"
                } else {
                    "◦"
                })
                .into_any_element()
        };

        let inline_imgs = self.extract_line_inline_images(line_idx, prefix_len);
        let strip_el = (!inline_imgs.is_empty()).then(|| {
            self.render_inline_image_strip(
                block_ix,
                &inline_imgs,
                (ctx.max_content_w - indent_px - 28.0).max(80.0),
                pending,
                cx,
            )
        });

        div()
            .w_full()
            .min_w_0()
            .pl(px(indent_px + 4.0))
            .py(px(2.0))
            .flex()
            .flex_row()
            .items_start()
            .child(marker_widget)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        self.make_live_line(
                            LiveLineSpec::plain(
                                line_idx,
                                ctx.body_font.clone(),
                                ctx.base_sz,
                                text_col,
                            )
                            .with_hidden_prefix(prefix_len),
                            cx,
                        ),
                    )
                    .when_some(
                        self.render_active_inline_math_preview(line_idx, prefix_len, ctx),
                        |d, preview| d.child(preview),
                    )
                    .when_some(strip_el, |d, strip| d.child(strip)),
            )
            .into_any_element()
    }

    /// 渲染表格块（派发至 `table.rs` 的源码卡片或工具栏 + 可视化表格）。
    fn render_table_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        model: &TableModel,
        pending: &mut RenderPendingJobs,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let block_ix = ctx.block_ix;
        if self.active_source_block == Some(block_ix) {
            return self.render_table_source_card(
                ctx.block.line_range.start,
                ctx.block.line_range.end,
                ctx.base_sz,
                cx,
            );
        }

        let show_toolbar = self
            .table
            .active_cell
            .is_some_and(|c| c.block_ix == block_ix)
            || (ctx.is_active && self.doc.selection.is_collapsed());
        let active_col = self
            .table
            .active_cell
            .filter(|c| c.block_ix == block_ix)
            .map(|c| c.col_ix)
            .unwrap_or(0);
        let active_row = self
            .table
            .active_cell
            .filter(|c| c.block_ix == block_ix && !c.is_header)
            .map(|c| c.row_ix);

        let table_start = ctx.block.range.start;
        let table_lines = ctx.block.line_range.clone();
        let total_lines = self.doc.buffer.len_lines();

        div()
            .w_full()
            .min_w_0()
            .my_3()
            .flex()
            .flex_col()
            .gap_1p5()
            .when(show_toolbar, |d| {
                d.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .px_2()
                        .py_1()
                        .rounded(px(5.0))
                        .bg(self.theme.colors.code_bg.gpui())
                        .border_1()
                        .border_color(self.theme.colors.border_subtle.gpui())
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .text_xs()
                        .text_color(self.theme.colors.text_muted.gpui())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap_1()
                                .child(self.table_btn(
                                    "tbl-add-row",
                                    block_ix,
                                    "+ 行",
                                    cx,
                                    move |this, bx| {
                                        this.edit_table_model(bx, |m| {
                                            let insert_at =
                                                active_row.map(|r| r + 1).unwrap_or(m.rows.len());
                                            m.insert_row(insert_at);
                                        });
                                    },
                                ))
                                .child(self.table_btn(
                                    "tbl-del-row",
                                    block_ix,
                                    "- 行",
                                    cx,
                                    move |this, bx| {
                                        this.edit_table_model(bx, |m| {
                                            let del_ix = active_row
                                                .unwrap_or_else(|| m.rows.len().saturating_sub(1));
                                            m.remove_row(del_ix);
                                        });
                                        this.table.active_cell = None;
                                    },
                                ))
                                .child(self.table_btn(
                                    "tbl-add-col",
                                    block_ix,
                                    "+ 列",
                                    cx,
                                    move |this, bx| {
                                        this.edit_table_model(bx, |m| {
                                            m.insert_col((active_col + 1).min(m.col_count()));
                                        });
                                    },
                                ))
                                .child(self.table_btn(
                                    "tbl-del-col",
                                    block_ix,
                                    "- 列",
                                    cx,
                                    move |this, bx| {
                                        this.edit_table_model(bx, |m| {
                                            m.remove_col(active_col);
                                        });
                                        this.table.active_cell = None;
                                    },
                                ))
                                .child(self.table_btn(
                                    "tbl-al-l",
                                    block_ix,
                                    "左",
                                    cx,
                                    move |this, bx| {
                                        this.edit_table_model(bx, |m| {
                                            m.set_alignment(active_col, TableAlign::Left);
                                        });
                                    },
                                ))
                                .child(self.table_btn(
                                    "tbl-al-c",
                                    block_ix,
                                    "中",
                                    cx,
                                    move |this, bx| {
                                        this.edit_table_model(bx, |m| {
                                            m.set_alignment(active_col, TableAlign::Center);
                                        });
                                    },
                                ))
                                .child(self.table_btn(
                                    "tbl-al-r",
                                    block_ix,
                                    "右",
                                    cx,
                                    move |this, bx| {
                                        this.edit_table_model(bx, |m| {
                                            m.set_alignment(active_col, TableAlign::Right);
                                        });
                                    },
                                ))
                                .child(self.table_btn(
                                    "tbl-fmt",
                                    block_ix,
                                    "对齐整理",
                                    cx,
                                    move |this, bx| {
                                        this.edit_table_model(bx, |_| {});
                                    },
                                )),
                        )
                        .child(
                            div()
                                .id(("tbl-src", block_ix))
                                .px_2()
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(self.theme.colors.border.gpui())
                                .bg(self.theme.colors.editor_bg.gpui())
                                .cursor_pointer()
                                .hover(|s| s.bg(self.theme.colors.accent_soft.gpui()))
                                .on_mouse_down(MouseButton::Left, |ev, _, cx| {
                                    // Shift+点击放行给编辑区做选区扩展。
                                    if !ev.modifiers.shift {
                                        cx.stop_propagation();
                                    }
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.table.active_cell = None;
                                    this.active_source_block = None;
                                    this.table.active_source = Some(ActiveTableSource {
                                        start_line: table_lines.start,
                                        end_line: table_lines.end,
                                        known_total_lines: total_lines,
                                    });
                                    let cur_line = this.doc.cursor_line();
                                    if cur_line < table_lines.start || cur_line >= table_lines.end {
                                        this.doc.set_cursor(table_start, false);
                                    }
                                    window.focus(&this.focus_handle);
                                    cx.notify();
                                }))
                                .child("源码"),
                        ),
                )
            })
            .child(self.render_visual_table(block_ix, model, ctx.base_sz, pending, cx))
            .into_any_element()
    }

    /// 渲染水平分割线块（激活态显示 `---` 源码行，非激活态显示居中细线）。
    fn render_thematic_break_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        if ctx.is_active {
            let line_idx = ctx.block.line_range.start;
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .py_1()
                .child(self.make_live_line(
                    LiveLineSpec::raw(
                        line_idx,
                        ctx.mono_font.clone(),
                        ctx.base_sz,
                        self.theme.colors.syntax_marker.gpui(),
                    ),
                    cx,
                ))
                .into_any_element()
        } else {
            let jump_offset = ctx.block.range.start;
            let block_range = ctx.block.range.clone();
            let line_idx = ctx.block.line_range.start;
            div()
                .id(("hr", ctx.block_ix))
                .relative()
                .w_full()
                .py_4()
                .cursor_pointer()
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    if this.should_ignore_block_click(ev) {
                        return;
                    }
                    window.focus(&this.focus_handle);
                    this.doc.set_cursor(jump_offset, false);
                    cx.notify();
                }))
                .child(
                    div()
                        .w_full()
                        .h(px(2.0))
                        .bg(self.theme.colors.border_subtle.gpui()),
                )
                .child(self.block_selection_probe(line_idx, block_range, 4.0, true))
                .into_any_element()
        }
    }
}
