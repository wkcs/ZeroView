//! 编辑器顶层画布装配（`impl Render`）、可视块内行窗计算与行内图片特征快速扫描。

use super::MarkdownEditor;
use super::block_drag_host::{
    BlockHandleGate, block_drag_handle_allowed, visible_gap_slots_at, wrap_scroll_block,
};
use super::blocks::BlockRowDecoration;
use super::state::RenderPendingJobs;
use super::viewport::PendingScroll;
use crate::block_drag::{BlockGapAnim, render_block_drag_gap_slot};
use crate::image_fast::{spawn_image_probes, spawn_remote_image_loads};
use crate::mermaid::spawn_mermaid_renders;
use crate::syntax::spawn_highlight_jobs;
use crate::theme_ext::{RgbaExt, ScrollAxisExt};
use gpui::{
    Context, CursorStyle, ExternalPaths, Focusable, InteractiveElement, IntoElement, MouseButton,
    ScrollWheelEvent, SharedString, Timer, Window, div, prelude::*, px,
};
use std::time::Duration;
use zeroview_core::{
    BlockKind, EMBEDDED_MEDIA_LINE_MAX_BYTES, INLINE_PARSE_MAX_BYTES, TextBuffer, ViewMode,
};

fn match_html_tag_prefix(bytes: &[u8], i: usize, tag: &[u8], at_line_end: bool) -> bool {
    let end = i + 1 + tag.len();
    if end > bytes.len() {
        return false;
    }
    for (k, &expected) in tag.iter().enumerate() {
        if !bytes[i + 1 + k].eq_ignore_ascii_case(&expected) {
            return false;
        }
    }
    match bytes.get(end) {
        Some(b) if b.is_ascii_whitespace() || matches!(b, b'/' | b'>') => true,
        None if at_line_end => true,
        _ => false,
    }
}

fn bytes_contain_ascii_ci(bytes: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || bytes.len() < needle.len() {
        return false;
    }
    bytes.windows(needle.len()).any(|w| {
        w.iter()
            .zip(needle.iter())
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
    })
}

/// 在字节切片内探测是否含 Markdown 图片 `![` 或 HTML `<img`/`<svg`/`<object`/`<embed` 标签（大小写不敏感）。
/// `at_line_end` 控制末尾恰好为完整标签名时是否视为命中（避免跨 chunk 拆分 `<img` + `x` 误判）。
fn bytes_have_inline_image_hint(bytes: &[u8], at_line_end: bool) -> bool {
    if bytes.len() < 2 {
        return false;
    }
    for i in 0..bytes.len() - 1 {
        if bytes[i] == b'!' && bytes[i + 1] == b'[' {
            return true;
        }
        if bytes[i] == b'<'
            && (match_html_tag_prefix(bytes, i, b"img", at_line_end)
                || match_html_tag_prefix(bytes, i, b"svg", at_line_end)
                || match_html_tag_prefix(bytes, i, b"object", at_line_end)
                || match_html_tag_prefix(bytes, i, b"embed", at_line_end))
        {
            return true;
        }
    }
    false
}

/// 超出 `INLINE_PARSE_MAX_BYTES` 的长行仅在包含 `data:` 或内联 `<svg` 时放行，
/// 与 `zeroview_core::parse_inline_spans_with_refs` 的超长行快速路径保持 1:1 对齐。
fn bytes_have_embedded_media_marker(bytes: &[u8], at_line_end: bool) -> bool {
    if bytes_contain_ascii_ci(bytes, b"data:") {
        return true;
    }
    for i in 0..bytes.len() {
        if bytes[i] == b'<' && match_html_tag_prefix(bytes, i, b"svg", at_line_end) {
            return true;
        }
    }
    false
}

/// 快速探测单行文本是否包含 Markdown 图片 `![` 或 HTML `<img`/`<svg`/`<object`/`<embed` 标签（大小写不敏感）。
pub(in crate::editor_view) fn line_has_inline_image_hint(line: &str) -> bool {
    let bytes = line.as_bytes();
    if !(4..=EMBEDDED_MEDIA_LINE_MAX_BYTES).contains(&bytes.len()) {
        return false;
    }
    if bytes.len() > INLINE_PARSE_MAX_BYTES && !bytes_have_embedded_media_marker(bytes, true) {
        return false;
    }
    bytes_have_inline_image_hint(bytes, true)
}

/// 使用 8 字节栈上尾窗对分片字节流执行零堆分配扫描，精确处理跨 chunk 边界的 `![`、`<img`、`<svg`、`<object`、`<embed` 与 `data:`。
pub(in crate::editor_view) fn chunks_have_inline_image_hint<'a, I>(
    chunks: I,
    line_len: usize,
    prefix_len: usize,
) -> bool
where
    I: IntoIterator<Item = &'a [u8]>,
{
    let body_len = line_len.saturating_sub(prefix_len);
    if !(4..=EMBEDDED_MEDIA_LINE_MAX_BYTES).contains(&body_len) {
        return false;
    }
    let require_embedded_marker = body_len > INLINE_PARSE_MAX_BYTES;
    let mut has_tag_hint = false;
    let mut has_embedded_marker = !require_embedded_marker;

    let mut consumed = 0usize;
    let mut skip = prefix_len;
    let mut tail = [0u8; 8];
    let mut tail_len = 0usize;

    for raw in chunks {
        let rem = line_len.saturating_sub(consumed);
        if rem == 0 {
            break;
        }
        let mut c = &raw[..raw.len().min(rem)];
        consumed += c.len();
        let is_last = consumed == line_len;
        if skip > 0 {
            if skip >= c.len() {
                skip -= c.len();
                continue;
            }
            c = &c[skip..];
            skip = 0;
        }
        if c.is_empty() {
            continue;
        }
        if tail_len > 0 {
            let take_head = c.len().min(8);
            let mut bridge = [0u8; 16];
            bridge[..tail_len].copy_from_slice(&tail[..tail_len]);
            bridge[tail_len..tail_len + take_head].copy_from_slice(&c[..take_head]);
            let bridge_slice = &bridge[..tail_len + take_head];
            let bridge_at_end = is_last && take_head == c.len();
            if !has_tag_hint && bytes_have_inline_image_hint(bridge_slice, bridge_at_end) {
                has_tag_hint = true;
            }
            if !has_embedded_marker && bytes_have_embedded_media_marker(bridge_slice, bridge_at_end)
            {
                has_embedded_marker = true;
            }
            if has_tag_hint && has_embedded_marker {
                return true;
            }
        }
        if !has_tag_hint && bytes_have_inline_image_hint(c, is_last) {
            has_tag_hint = true;
        }
        if !has_embedded_marker && bytes_have_embedded_media_marker(c, is_last) {
            has_embedded_marker = true;
        }
        if has_tag_hint && has_embedded_marker {
            return true;
        }
        if c.len() >= 8 {
            tail.copy_from_slice(&c[c.len() - 8..]);
            tail_len = 8;
        } else {
            let keep = tail_len.min(8 - c.len());
            if keep > 0 {
                tail.copy_within(tail_len - keep..tail_len, 0);
            }
            tail[keep..keep + c.len()].copy_from_slice(c);
            tail_len = keep + c.len();
        }
    }
    false
}

/// 零堆分配检测缓冲指定行（可选跳过块前缀 `prefix_len`）是否含行内图片特征：
/// 与 `zeroview_core::parse_inline_spans_with_refs` 对齐：普通超长行 O(1) 剪枝，含 `data:` 或 `<svg` 的内嵌媒体行放行至 `EMBEDDED_MEDIA_LINE_MAX_BYTES`。
pub(in crate::editor_view) fn buffer_line_has_inline_image_hint_with_prefix(
    buffer: &TextBuffer,
    line_idx: usize,
    prefix_len: usize,
) -> bool {
    if line_idx >= buffer.len_lines() {
        return false;
    }
    let line_len = buffer.line_len_bytes(line_idx);
    let body_len = line_len.saturating_sub(prefix_len);
    if !(4..=EMBEDDED_MEDIA_LINE_MAX_BYTES).contains(&body_len) {
        return false;
    }
    let slice = buffer.rope().line(line_idx);
    if let Some(s) = slice.as_str() {
        let end = line_len.min(s.len());
        let start = prefix_len.min(end);
        let scan = if s.is_char_boundary(start) {
            &s[start..end]
        } else {
            &s[..end]
        };
        let bytes = scan.as_bytes();
        if bytes.len() > INLINE_PARSE_MAX_BYTES && !bytes_have_embedded_media_marker(bytes, true) {
            return false;
        }
        bytes_have_inline_image_hint(bytes, true)
    } else {
        chunks_have_inline_image_hint(slice.chunks().map(str::as_bytes), line_len, prefix_len)
    }
}

/// 零拷贝检测缓冲指定行是否含行内图片特征。
pub(in crate::editor_view) fn buffer_line_has_inline_image_hint(
    buffer: &TextBuffer,
    line_idx: usize,
) -> bool {
    buffer_line_has_inline_image_hint_with_prefix(buffer, line_idx, 0)
}

/// 推算单个超巨型块（代码块/表格）内部位于当前视口附近的可见行区间 `[start, end)`。
#[allow(clippy::too_many_arguments)]
pub(in crate::editor_view) fn compute_inner_row_window(
    total_rows: usize,
    block_top: f32,
    header_offset: f32,
    est_row_h: f32,
    scrolled: f32,
    vp_h: f32,
    overscan_rows: usize,
    pin_row: Option<usize>,
) -> (usize, usize) {
    if total_rows == 0 {
        return (0, 0);
    }
    let row_h = est_row_h.max(12.0);
    let content_top = block_top + header_offset;
    let vis_top = (scrolled - content_top).max(0.0);
    let vis_bot = (scrolled + vp_h.max(600.0) - content_top).max(row_h);
    let mut start = ((vis_top / row_h).floor() as usize).saturating_sub(overscan_rows);
    let mut end = ((vis_bot / row_h).ceil() as usize + overscan_rows + 1).min(total_rows);
    if start >= total_rows {
        start = total_rows.saturating_sub(overscan_rows.max(20));
        end = total_rows;
    } else if end <= start {
        end = (start + overscan_rows.max(20)).min(total_rows);
    }
    if let Some(pin) = pin_row
        && pin < total_rows
    {
        if pin < start && start - pin <= 64 {
            start = pin.saturating_sub(8);
        } else if pin >= end && pin - end <= 64 {
            end = (pin + 9).min(total_rows);
        }
    }
    (start, end)
}

impl Render for MarkdownEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prev_cursor_band = if matches!(
            self.viewport.pending_scroll,
            Some(PendingScroll::EnsureBlockVisible(_))
        ) {
            self.current_cursor_line_band()
        } else {
            None
        };
        self.cache.line_records.borrow_mut().clear();

        // 字数统计按文档体积分层策略刷新：
        // - 小文档（<128KB）直接节流同步计算；
        // - 大文档（>=128KB）拷贝 O(1) Rope 快照到后台计算池异步统计，零输入卡顿。
        if self.doc.stats_are_stale() {
            if self.doc.should_compute_stats_async() {
                if let Some((rev, rope)) = self.doc.prepare_async_stats()
                    && self.stats_in_flight_rev != Some(rev)
                {
                    self.stats_in_flight_rev = Some(rev);
                    cx.spawn(async move |this, cx| {
                        Timer::after(Duration::from_millis(120)).await;
                        let still_latest = this
                            .read_with(cx, |this, _| this.doc.edit_revision == rev)
                            .unwrap_or(false);
                        if !still_latest {
                            let _ = this.update(cx, |this, cx| {
                                if this.stats_in_flight_rev == Some(rev) {
                                    this.stats_in_flight_rev = None;
                                }
                                if this.doc.stats_are_stale() {
                                    cx.notify();
                                }
                            });
                            return;
                        }
                        let stats = crate::io_pool::run_compute(move || {
                            zeroview_core::compute_stats_rope(&rope)
                        })
                        .await;
                        let _ = this.update(cx, |this, cx| {
                            if this.stats_in_flight_rev == Some(rev) {
                                this.stats_in_flight_rev = None;
                            }
                            let applied = this.doc.apply_async_stats(rev, stats);
                            if applied || this.doc.stats_are_stale() {
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
            } else {
                self.doc.refresh_stats_if_due(false);
                if self.doc.stats_are_stale() {
                    cx.on_next_frame(window, |this, _window, cx| {
                        if this.doc.stats_are_stale() {
                            cx.notify();
                        }
                    });
                }
            }
        }

        let active_block = self.effective_active_block();
        let base_sz = self.base_font_size();
        let max_w = self.config.content_max_width.clamp(560.0, 1400.0);
        let (top_pad_px, bottom_pad_px) = self.typewriter_padding();
        let bottom_pad = px(bottom_pad_px);

        // 虚拟滚动：只构建视口（加预取缓冲区）内的块，其余用占位高度撑开滚动条。
        let estimate_w = self.effective_content_width(max_w);
        let frame = self.prepare_viewport_frame(estimate_w, base_sz, top_pad_px, bottom_pad_px, cx);
        let win_first = frame.win_first;
        let win_last = frame.win_last;
        let top_spacer_h = frame.top_spacer_h;
        let bottom_spacer_h = frame.bottom_spacer_h;
        let prescrolled_ensure_visible = frame.prescrolled_ensure_visible;
        let mut scroll_children: Vec<gpui::AnyElement> =
            Vec::with_capacity(win_last.saturating_sub(win_first) + 2);
        if top_spacer_h > 0.5 {
            scroll_children.push(
                div()
                    .w_full()
                    .h(px(top_spacer_h))
                    .flex_shrink_0()
                    .into_any_element(),
            );
        }

        {
            let mut btc = self.viewport.last_block_to_child.borrow_mut();
            btc.reset(win_first, win_last.saturating_sub(win_first));
        }
        self.table.hscroll.borrow_mut().begin_frame();
        // 若文档已被查找替换等绕过 emit_document_changed 的路径改写或切换模式/加载态，渲染前先清理过期拖动，绝不按旧块下标绘制。
        self.clear_stale_block_drag();
        let block_drag_active = self.block_drag.is_dragging();
        let frame_gap_anim = if block_drag_active {
            self.block_drag
                .drag
                .as_ref()
                .map(|d| d.gap_anim.clone())
                .unwrap_or_default()
        } else {
            BlockGapAnim::default()
        };
        let drag_source_range = self
            .block_drag
            .drag
            .as_ref()
            .filter(|d| d.activated)
            .map(|d| d.source.block_range.clone());
        let handle_gate = BlockHandleGate {
            view_mode: self.doc.view_mode,
            is_loading_full: self.doc.is_loading_full,
            has_table_drag: self.table.drag.is_some(),
            has_scrollbar_drag: self.viewport.scrollbar_drag.is_some()
                || self.table.hscroll_drag.is_some(),
            is_selecting: self.is_selecting(),
            has_active_table_source: self.table.active_source.is_some(),
            mermaid_pan_active: self.mermaid.pan.is_some(),
            active_source_block: self.active_source_block,
            active_drag_head: self.active_block_drag_handle_ix(),
        };
        let mut pushed_gap_anim = BlockGapAnim::default();
        let push_gap_slots_at = |anchor_ix: usize,
                                 children: &mut Vec<gpui::AnyElement>,
                                 pushed: &mut BlockGapAnim| {
            if !block_drag_active {
                return;
            }
            let (closing_h, opening_h) = visible_gap_slots_at(&frame_gap_anim, anchor_ix, pushed);
            if let Some(ch) = closing_h {
                children.push(render_block_drag_gap_slot(
                    estimate_w,
                    ch,
                    false,
                    &self.theme.colors,
                ));
            }
            if let Some(oh) = opening_h {
                children.push(render_block_drag_gap_slot(
                    estimate_w,
                    oh,
                    true,
                    &self.theme.colors,
                ));
            }
        };

        let mut table_card_child_ix: Option<usize> = None;
        let mut pending = RenderPendingJobs::default();
        for ix in win_first..win_last {
            let Some(block) = self.doc.blocks.get(ix) else {
                break;
            };
            if let Some(src) = self.table.active_source
                && block.line_range.end > src.start_line
                && block.line_range.start < src.end_line
            {
                let child_ix = *table_card_child_ix.get_or_insert_with(|| {
                    let c_ix = scroll_children.len();
                    let card =
                        self.render_table_source_card(src.start_line, src.end_line, base_sz, cx);
                    scroll_children.push(wrap_scroll_block(
                        estimate_w,
                        BlockRowDecoration {
                            row_group: None,
                            left_handle: None,
                            hover_preview: false,
                            drag_source: false,
                            settle_glow: 0.0,
                            colors: &self.theme.colors,
                        },
                        card,
                    ));
                    c_ix
                });
                self.viewport
                    .last_block_to_child
                    .borrow_mut()
                    .set(ix, child_ix);
                continue;
            }
            push_gap_slots_at(ix, &mut scroll_children, &mut pushed_gap_anim);
            self.viewport
                .last_block_to_child
                .borrow_mut()
                .set(ix, scroll_children.len());
            let row_group = (self.doc.view_mode == ViewMode::LivePreview).then(|| {
                if matches!(block.kind, BlockKind::Heading { .. }) {
                    SharedString::from(format!("heading-row-{}", block.line_range.start))
                } else {
                    SharedString::from(format!("block-row-{ix}"))
                }
            });
            let left_handle = block_drag_handle_allowed(&self.doc.blocks, ix, handle_gate)
                .then(|| self.render_block_drag_handle(ix, block, base_sz, row_group.as_ref(), cx));
            let is_drag_source = drag_source_range.as_ref().is_some_and(|r| r.contains(&ix));
            let is_hover_preview = !is_drag_source
                && !block_drag_active
                && self
                    .block_drag
                    .hovered_grip_range
                    .as_ref()
                    .is_some_and(|r| r.contains(&ix));
            let settle_glow = self
                .block_drag
                .settle
                .filter(|s| s.doc_id == self.doc.id && ix >= s.block_start && ix < s.block_end)
                .map(|s| s.glow)
                .unwrap_or(0.0);
            let block_el = self.render_block(ix, block, active_block, &mut pending, window, cx);
            scroll_children.push(wrap_scroll_block(
                estimate_w,
                BlockRowDecoration {
                    row_group,
                    left_handle,
                    hover_preview: is_hover_preview,
                    drag_source: is_drag_source,
                    settle_glow,
                    colors: &self.theme.colors,
                },
                block_el,
            ));
        }
        if win_last == self.doc.blocks.len() {
            push_gap_slots_at(
                self.doc.blocks.len(),
                &mut scroll_children,
                &mut pushed_gap_anim,
            );
        }
        spawn_image_probes(pending.probes, cx);
        if !pending.remote_images.is_empty() {
            spawn_remote_image_loads(pending.remote_images, cx);
        }
        spawn_highlight_jobs(pending.highlights, cx);
        spawn_mermaid_renders(pending.mermaid, cx);
        {
            // 未上屏块的高度占位 + 底部留白
            let tail = bottom_spacer_h + f32::from(bottom_pad);
            scroll_children.push(
                div()
                    .w_full()
                    .h(px(tail))
                    .flex_shrink_0()
                    .into_any_element(),
            );
        }

        let ensure_visible_jumped_out =
            self.finish_pending_scroll_or_anchor(prescrolled_ensure_visible, prev_cursor_band);

        let observe_heights = self.table.active_source.is_none() && !block_drag_active;
        let prepaint_sync = self.prepare_viewport_prepaint_sync(
            (win_first, win_last),
            active_block,
            observe_heights,
            ensure_visible_jumped_out,
            cx,
        );
        let rendered_gap_anim_ref = self.block_drag.rendered_gap_anim.clone();
        let scrollbar_el = self.render_vertical_scrollbar(cx);
        let sticky_table_scrollbar_el = self.render_sticky_table_scrollbar(
            block_drag_active || self.table.drag.is_some(),
            scrollbar_el.is_some(),
            cx,
        );

        let loading_banner = if self.doc.is_loading_full {
            let size_mb = self
                .doc
                .loading_total_bytes
                .map(|b| format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)))
                .unwrap_or_else(|| "大文件".to_string());
            Some(
                div()
                    .absolute()
                    .top(px(12.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px(px(12.0))
                            .py(px(8.0))
                            .rounded(px(crate::design_tokens::radius::BUTTON))
                            .bg(self.theme.colors.popup_bg.gpui())
                            .border_1()
                            .border_color(self.theme.colors.border.gpui())
                            .shadow(crate::design_tokens::popover_shadow(&self.theme))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .text_xs()
                            .text_color(self.theme.colors.text_primary.gpui())
                            .child(
                                div()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(self.theme.colors.accent.gpui()),
                            )
                            .child(format!(
                                "首屏预览中（共 {size_mb}），正在后台加载全文与索引…"
                            )),
                    ),
            )
        } else {
            None
        };

        div()
            .id("editor-root")
            .key_context("Editor")
            .track_focus(&self.focus_handle(cx))
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .relative()
            .bg(self.theme.colors.editor_bg.gpui())
            .cursor(if block_drag_active {
                CursorStyle::ClosedHand
            } else if self.links.cursor_active {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            })
            .on_action(cx.listener(Self::on_left))
            .on_action(cx.listener(Self::on_right))
            .on_action(cx.listener(Self::on_up))
            .on_action(cx.listener(Self::on_down))
            .on_action(cx.listener(Self::on_select_left))
            .on_action(cx.listener(Self::on_select_right))
            .on_action(cx.listener(Self::on_select_up))
            .on_action(cx.listener(Self::on_select_down))
            .on_action(cx.listener(Self::on_home))
            .on_action(cx.listener(Self::on_end))
            .on_action(cx.listener(Self::on_select_home))
            .on_action(cx.listener(Self::on_select_end))
            .on_action(cx.listener(Self::on_word_left))
            .on_action(cx.listener(Self::on_word_right))
            .on_action(cx.listener(Self::on_select_word_left))
            .on_action(cx.listener(Self::on_select_word_right))
            .on_action(cx.listener(Self::on_doc_start))
            .on_action(cx.listener(Self::on_doc_end))
            .on_action(cx.listener(Self::on_select_doc_start))
            .on_action(cx.listener(Self::on_select_doc_end))
            .on_action(cx.listener(Self::on_page_up))
            .on_action(cx.listener(Self::on_page_down))
            .on_action(cx.listener(Self::on_select_page_up))
            .on_action(cx.listener(Self::on_select_page_down))
            .on_action(cx.listener(Self::on_select_all))
            .on_action(cx.listener(Self::on_backspace))
            .on_action(cx.listener(Self::on_delete))
            .on_action(cx.listener(Self::on_delete_word_backward))
            .on_action(cx.listener(Self::on_delete_to_line_start))
            .on_action(cx.listener(Self::on_enter))
            .on_action(cx.listener(Self::on_soft_break))
            .on_action(cx.listener(Self::on_tab))
            .on_action(cx.listener(Self::on_shift_tab))
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_redo))
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_copy_plain))
            .on_action(cx.listener(Self::on_copy_html))
            .on_action(cx.listener(Self::on_cut))
            .on_action(cx.listener(Self::on_paste))
            .on_action(cx.listener(Self::on_paste_plain))
            .on_action(cx.listener(Self::on_bold))
            .on_action(cx.listener(Self::on_italic))
            .on_action(cx.listener(Self::on_inline_code))
            .on_action(cx.listener(Self::on_strike))
            .on_action(cx.listener(Self::on_highlight))
            .on_action(cx.listener(Self::on_insert_link))
            .on_action(cx.listener(Self::on_heading_1))
            .on_action(cx.listener(Self::on_heading_2))
            .on_action(cx.listener(Self::on_heading_3))
            .on_action(cx.listener(Self::on_heading_4))
            .on_action(cx.listener(Self::on_heading_5))
            .on_action(cx.listener(Self::on_heading_6))
            .on_action(cx.listener(Self::on_paragraph))
            .on_action(cx.listener(Self::on_blockquote))
            .on_action(cx.listener(Self::on_bullet_list))
            .on_action(cx.listener(Self::on_ordered_list))
            .on_action(cx.listener(Self::on_task_list))
            .on_action(cx.listener(Self::on_code_block))
            .on_action(cx.listener(Self::on_math_block))
            .on_action(cx.listener(Self::on_insert_table))
            .on_action(cx.listener(Self::on_insert_hr))
            .on_action(cx.listener(Self::on_char_palette))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_click))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up_out))
            .on_drop::<ExternalPaths>(cx.listener(Self::on_drop_paths))
            .child(
                div()
                    .on_children_prepainted(move |_, window, _| {
                        *rendered_gap_anim_ref.borrow_mut() = pushed_gap_anim.clone();
                        prepaint_sync.run(window);
                    })
                    .id("editor-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .overflow_x_hidden()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.viewport.scroll_handle)
                    .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, window, cx| {
                        // 滚轮自由阅读时立即取消待执行的打字机居中，确保画面绝不回弹。
                        this.set_pending_typewriter_center(false);
                        this.schedule_scroll_spy_check(window, cx);
                        this.handle_block_drag_on_scroll_wheel(event.position, window, cx);
                        this.handle_selection_drag_on_scroll_wheel(event.position, window, cx);
                    }))
                    // 水平 `48px` 内边距下沉至 `wrap_scroll_block` 外层全宽行，保证整行悬停分组命中盒覆盖左侧 `Hx` 槽区。
                    .flex()
                    .flex_col()
                    .children(scroll_children),
            )
            .children(sticky_table_scrollbar_el)
            .children(scrollbar_el)
            .children(loading_banner)
    }
}
