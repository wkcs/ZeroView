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
use crate::theme_ext::RgbaExt;
use gpui::{
    Context, Font, FontWeight, Hsla, IntoElement, MouseButton, SharedString, Window, div, point,
    prelude::*, px,
};
use zeroview_core::{
    BlockKind, MarkdownBlock, TableAlign, TableModel, ViewMode, parse_standalone_ref_image,
};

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
            BlockKind::Blockquote { marker_range, .. } => {
                self.render_blockquote_block(&ctx, marker_range.len(), pending, cx)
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
            } => self.render_code_block(&ctx, lang.as_deref(), code_range, *closed, pending, cx),
            BlockKind::MathBlock { content_range, .. } => {
                self.render_math_block(&ctx, content_range, cx)
            }
            BlockKind::Table { model, .. } => self.render_table_block(&ctx, model, pending, cx),
            BlockKind::HtmlBlock { raw } => self.render_html_block(&ctx, raw, pending, cx),
            BlockKind::ThematicBreak => self.render_thematic_break_block(&ctx, cx),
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
        let inline_imgs = self.extract_line_inline_images(line_idx, 0);
        let strip_el = (!inline_imgs.is_empty()).then(|| {
            self.render_inline_image_strip(
                ctx.block_ix,
                &inline_imgs,
                (ctx.max_content_w - 4.0).max(80.0),
                pending,
                cx,
            )
        });
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .py(px(2.0))
            .mb(px(2.0))
            .child(
                self.make_live_line(
                    LiveLineSpec::plain(
                        line_idx,
                        ctx.body_font.clone(),
                        ctx.base_sz,
                        ctx.text_primary,
                    )
                    .with_placeholder(placeholder),
                    cx,
                ),
            )
            .when_some(strip_el, |d, strip| d.child(strip))
            .into_any_element()
    }

    /// 渲染引用块及跳过 `>` 前缀后的行内图片预览带。
    fn render_blockquote_block(
        &self,
        ctx: &BlockRenderCtx<'_>,
        prefix_len: usize,
        pending: &mut RenderPendingJobs,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let line_idx = ctx.block.line_range.start;
        let inline_imgs = self.extract_line_inline_images(line_idx, prefix_len);
        let strip_el = (!inline_imgs.is_empty()).then(|| {
            self.render_inline_image_strip(
                ctx.block_ix,
                &inline_imgs,
                (ctx.max_content_w - 28.0).max(80.0),
                pending,
                cx,
            )
        });
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .my(px(4.0))
            .pl_4()
            .pr_2()
            .py(px(2.0))
            .border_l_4()
            .border_color(self.theme.colors.quote_border.gpui())
            .child(
                self.make_live_line(
                    LiveLineSpec::plain(
                        line_idx,
                        ctx.body_font.clone(),
                        ctx.base_sz,
                        self.theme.colors.quote_text.gpui(),
                    )
                    .with_hidden_prefix(prefix_len),
                    cx,
                ),
            )
            .when_some(strip_el, |d, strip| d.child(strip))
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
