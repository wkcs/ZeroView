//! 编辑器虚拟滚动引擎、块高度估算、模式切换锚点、Scroll Spy、打字机居中与垂直滚动条渲染。

use super::live_line::wrapped_lines_position_for_index;
use super::table::{table_cell_fraction, table_row_line_index};
use super::{
    EditorEvent, MarkdownEditor, buffer_line_has_inline_image_hint,
    buffer_line_has_inline_image_hint_with_prefix, clamp_collapsed_cursor_after_mode_switch,
};
use crate::table_scroll::TableHScrollStore;
use crate::theme_ext::RgbaExt;
use gpui::{
    Bounds, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, Pixels,
    ScrollHandle, TextAlign, WeakEntity, Window, WrappedLine, div, point, prelude::*, px,
};
use smallvec::SmallVec;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use zeroview_core::{
    BlockEditDelta, BlockKind, EMBEDDED_MEDIA_LINE_MAX_BYTES, INLINE_PARSE_MAX_BYTES,
    MarkdownBlock, ProjectedLine, TextBuffer, ViewMode, VirtualHeightIndex,
};

#[derive(Clone)]
pub struct LineLayoutRecord {
    pub line_index: usize,
    pub buffer_range: Range<usize>,
    pub projected: ProjectedLine,
    pub bounds: Bounds<Pixels>,
    pub line_height: Pixels,
    pub wrapped_lines: SmallVec<[WrappedLine; 1]>,
    pub text_align: TextAlign,
    /// `true` 表示该记录对应图片/数学/分割线/Frontmatter/HTML 等原子视觉块，按块边界整体命中。
    pub atomic_block: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingScroll {
    TopOfBlock(usize),
    EnsureBlockVisible(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::editor_view) enum ModeSwitchAnchor {
    Top,
    Bottom,
    CursorLine {
        line_idx: usize,
        block_ix: usize,
        rel_y: f32,
        frac_in_block: f32,
    },
    ViewportTop {
        block_ix: usize,
        frac_in_block: f32,
        top_line_idx: Option<(usize, f32)>,
    },
}

/// 计算将未滚动坐标 `target_unscrolled_y` 对齐到 `vp_top + rel_y` 所需的负向 `offset.y`（已钳位）。
pub(in crate::editor_view) fn resolve_anchor_scroll_offset(
    target_unscrolled_y: f32,
    vp_top: f32,
    rel_y: f32,
    max_scroll: f32,
) -> f32 {
    let desired_scrolled = (target_unscrolled_y - vp_top - rel_y).clamp(0.0, max_scroll.max(0.0));
    -desired_scrolled
}

/// 根据视口高度与行高计算编辑器动态上下留白 `(top_pad, bottom_pad)`。
/// 打字机模式开启时按视口半高留白，确保文档首行与末行均可平稳滚动到视口垂直中线；
/// 首次布局尚未知视口高度（`<= 40px`）时安全回退默认留白。
pub(crate) fn compute_typewriter_padding(
    viewport_height: f32,
    line_height: f32,
    enabled: bool,
) -> (f32, f32) {
    if !enabled {
        return (32.0, 140.0);
    }
    if viewport_height > 40.0 {
        let top = (viewport_height * 0.5 - line_height * 0.5).max(80.0);
        let bottom = top + 40.0;
        (top, bottom)
    } else {
        (260.0, 340.0)
    }
}

/// 计算打字机模式下将当前视觉行 `(line_top, line_bot)`（屏幕坐标）居中至视口中线所需的滚动偏移。
/// 带 `1.5px` 死区防微抖，并将目标偏移钳位在 `[-max_scroll.max(0.0), 0.0]` 内。
pub(crate) fn compute_typewriter_scroll_offset(
    cur_offset_y: f32,
    line_top: f32,
    line_bot: f32,
    vp_top: f32,
    vp_h: f32,
    max_scroll: f32,
) -> Option<f32> {
    if vp_h <= 1.0 {
        return None;
    }
    let cursor_mid = (line_top + line_bot) * 0.5;
    let vp_mid = vp_top + vp_h * 0.5;
    let delta = vp_mid - cursor_mid;
    if delta.abs() <= 1.5 {
        return None;
    }
    let next_y = (cur_offset_y + delta).clamp(-max_scroll.max(0.0), 0.0);
    if (next_y - cur_offset_y).abs() > 0.5 {
        Some(next_y)
    } else {
        None
    }
}

/// 计算空行恒定像素高度（固定 `1.0x` 行高，下限 `16px`），
/// 保证估算高度与渲染高度完全一致，消除光标经过空行时的垂直跳变。
pub(crate) fn blank_line_height_px(base_font_size: f32, line_height_mult: f32) -> f32 {
    (base_font_size * line_height_mult).max(16.0)
}

/// 判断 `PendingScroll::EnsureBlockVisible` 在构建虚拟滚动窗口前是否需要跨屏预滚动，
/// 并返回预滚动后的目标 `scrolled`（非负滚动量）。
///
/// - 目标块已完全落在当前视口内（或超高块已部分覆盖视口）时返回 `None`，保留常规同屏微调逻辑；
/// - 目标块落在当前视口外时，在构建 `(win_first, win_last)` 前提前推进滚动偏移，
///   确保目标块首帧即被挂载，防止旧窗口触发 `snap_viewport_to_blocks` 将视口拉回原处：
///   - 打字机模式开启时预居中至 `(block_top + block_h * 0.5 - vp_h * 0.5)`；
///   - 未开启打字机模式时预滚至 `block_top`；均钳位到 `[0.0, max_scroll.max(0.0)]`。
pub(crate) fn compute_ensure_visible_prescroll(
    scrolled: f32,
    vp_h: f32,
    block_top: f32,
    block_h: f32,
    max_scroll: f32,
    typewriter_mode: bool,
) -> Option<f32> {
    if vp_h <= 1.0 {
        return None;
    }
    let h = block_h.max(0.0);
    let block_bot = block_top + h;
    let vp_bot = scrolled + vp_h;
    let fully_visible = block_top >= scrolled - 1.0 && block_bot <= vp_bot + 1.0;
    let tall_block_partially_visible =
        h > vp_h - 16.0 && block_bot > scrolled + 1.0 && block_top < vp_bot - 1.0;
    if fully_visible || tall_block_partially_visible {
        return None;
    }
    let raw_target = if typewriter_mode {
        block_top + h * 0.5 - vp_h * 0.5
    } else {
        block_top
    };
    let target = raw_target.clamp(0.0, max_scroll.max(0.0));
    if (target - scrolled).abs() > 0.5 {
        Some(target)
    } else {
        None
    }
}

/// 结合视口顶部标题与光标所在标题计算 Scroll Spy 大纲焦点：
/// 已滚到底部且光标落在更靠后标题时保留光标标题，否则跟随视口顶部标题。
pub(in crate::editor_view) fn resolve_scroll_spy_outline_idx(
    top_idx: Option<usize>,
    cursor_idx: Option<usize>,
    at_bottom: bool,
) -> Option<usize> {
    if at_bottom {
        match (top_idx, cursor_idx) {
            (Some(t), Some(c)) => Some(t.max(c)),
            (None, c) => c,
            (t, None) => t,
        }
    } else {
        top_idx
    }
}

pub(in crate::editor_view) fn block_fraction_for_line(
    block: &MarkdownBlock,
    line_idx: usize,
) -> f32 {
    if let BlockKind::Table { model, .. } = &block.kind {
        let total_visual = (model.rows.len() + 1).max(1);
        let visual_ix = if line_idx <= block.line_range.start + 1 {
            0
        } else {
            (line_idx - (block.line_range.start + 2) + 1).min(model.rows.len())
        };
        return (visual_ix as f32 / total_visual as f32).clamp(0.0, 1.0);
    }
    let len = block.line_range.len().max(1);
    ((line_idx.saturating_sub(block.line_range.start)) as f32 / len as f32).clamp(0.0, 1.0)
}

#[derive(Clone, Copy, Debug)]
pub(in crate::editor_view) struct ScrollbarDrag {
    pub(in crate::editor_view) grab_offset_in_thumb: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::editor_view) struct ScrollbarGeometry {
    pub(in crate::editor_view) view_h: f32,
    pub(in crate::editor_view) max_scroll: f32,
    pub(in crate::editor_view) offset_y: f32,
    pub(in crate::editor_view) track_pad_y: f32,
    pub(in crate::editor_view) track_h: f32,
    pub(in crate::editor_view) thumb_top: f32,
    pub(in crate::editor_view) thumb_h: f32,
    pub(in crate::editor_view) thumb_travel: f32,
}

impl ScrollbarGeometry {
    /// 计算可滚动视口的滚动条滑块尺寸与垂直偏移参数。
    pub(in crate::editor_view) fn compute(
        view_h: f32,
        max_scroll: f32,
        offset_y: f32,
    ) -> Option<Self> {
        if view_h <= 1.0 || max_scroll <= 1.0 {
            return None;
        }
        let track_pad_y = 6.0_f32;
        let track_h = (view_h - track_pad_y * 2.0).max(1.0);
        let total_h = view_h + max_scroll;
        let thumb_h = ((view_h / total_h) * track_h).clamp(28.0_f32.min(track_h), track_h);
        let thumb_travel = (track_h - thumb_h).max(0.0);
        let scrolled = (-offset_y).clamp(0.0, max_scroll);
        let ratio = (scrolled / max_scroll).clamp(0.0, 1.0);
        let thumb_top = ratio * thumb_travel;
        Some(Self {
            view_h,
            max_scroll,
            offset_y,
            track_pad_y,
            track_h,
            thumb_top,
            thumb_h,
            thumb_travel,
        })
    }

    pub(in crate::editor_view) fn from_scroll_handle(handle: &ScrollHandle) -> Option<Self> {
        Self::compute(
            f32::from(handle.bounds().size.height),
            f32::from(handle.max_offset().height),
            f32::from(handle.offset().y),
        )
    }

    pub(in crate::editor_view) fn snapshot(&self) -> (f32, f32, f32) {
        let scrolled = (-self.offset_y).clamp(0.0, self.max_scroll);
        (self.view_h, self.max_scroll, -scrolled)
    }

    pub(in crate::editor_view) fn snapshot_of(handle: &ScrollHandle) -> (f32, f32, f32) {
        Self::from_scroll_handle(handle)
            .map(|g| g.snapshot())
            .unwrap_or((0.0, 0.0, 0.0))
    }

    pub(in crate::editor_view) fn contains_thumb_y(&self, local_y: f32) -> bool {
        local_y >= self.thumb_top && local_y <= self.thumb_top + self.thumb_h
    }

    pub(in crate::editor_view) fn scroll_offset_for_pointer_y(
        &self,
        local_y: f32,
        grab_offset: f32,
    ) -> f32 {
        if self.thumb_travel <= 0.0 || self.max_scroll <= 0.0 {
            return 0.0;
        }
        let new_thumb_top = (local_y - grab_offset).clamp(0.0, self.thumb_travel);
        let ratio = (new_thumb_top / self.thumb_travel).clamp(0.0, 1.0);
        -(ratio * self.max_scroll)
    }
}

/// 块的粗略“身份”：类型 + 行数 + 字节长度。
/// 内容未变时可直接沿用上一帧的高度，避免编辑时全量重估。
pub(in crate::editor_view) type BlockSig = (u8, u32, u32);

pub(in crate::editor_view) fn block_sig(block: &MarkdownBlock) -> BlockSig {
    let kind = match &block.kind {
        BlockKind::Frontmatter { .. } => 0,
        BlockKind::Heading { .. } => 1,
        BlockKind::Paragraph { .. } => 2,
        BlockKind::BlankLine => 3,
        BlockKind::Blockquote { .. } => 4,
        BlockKind::Callout { .. } => 13,
        BlockKind::ListItem { .. } => 5,
        BlockKind::CodeBlock { .. } => 6,
        BlockKind::MathBlock { .. } => 7,
        BlockKind::Table { .. } => 8,
        BlockKind::ThematicBreak => 9,
        BlockKind::Toc => 14,
        BlockKind::ImageBlock { .. } => 10,
        BlockKind::HtmlBlock { .. } => 11,
        BlockKind::LinkDef { .. } => 12,
        BlockKind::FootnoteDef { .. } => 15,
    };
    (
        kind,
        block.line_range.len() as u32,
        block.range.len().min(u32::MAX as usize) as u32,
    )
}

/// 计算代码块左侧行号列宽度（像素）：按总行数位数自适应，至少保留 2 位宽度与 34px 下限。
pub fn compute_code_gutter_width(total_lines: usize, mono_char_w: f32) -> f32 {
    let digits = total_lines.max(1).to_string().len().max(2);
    let char_w = if mono_char_w.is_finite() && mono_char_w > 0.0 {
        mono_char_w
    } else {
        0.0
    };
    (digits as f32 * char_w + 18.0).max(34.0)
}

/// 估算块高度所需的版面参数。
#[derive(Clone, Copy)]
pub(in crate::editor_view) struct HeightEstimateCtx {
    pub(in crate::editor_view) content_w: f32,
    pub(in crate::editor_view) base_sz: f32,
    pub(in crate::editor_view) line_height_mult: f32,
    pub(in crate::editor_view) line_h: f32,
    pub(in crate::editor_view) source_mode: bool,
    pub(in crate::editor_view) show_line_numbers_in_code: bool,
}

/// 保守估算一个块的高度（像素）。仅用于未上屏块占位，上屏后会以实测值修正。
pub(in crate::editor_view) fn estimate_block_height(
    block: &MarkdownBlock,
    buffer: Option<&TextBuffer>,
    ctx: HeightEstimateCtx,
) -> f32 {
    let line_count = block.line_range.len().max(1);
    let lines = line_count as f32;
    let lh = ctx.line_h.max(1.0);
    if ctx.source_mode {
        return (lines * lh * 0.92).max(lh * 0.92);
    }
    let body_cpr = (ctx.content_w / (ctx.base_sz * 0.52)).max(8.0);
    let mono_char_w = ctx.base_sz * 0.60;
    // 按平均每行字节数估算换行行数（UTF-8 下 ASCII≈1 列/字节，CJK≈2/3 列/字节）。
    let rows = |bytes: usize, count: usize, cpr: f32| -> f32 {
        let count = count.max(1) as f32;
        let avg_cols = (bytes as f32 / count) * 0.72;
        (avg_cols / cpr).ceil().max(1.0) * count
    };
    let has_inline_img = |prefix_len: usize| -> bool {
        let body_len = block.range.len().saturating_sub(prefix_len);
        (4..=EMBEDDED_MEDIA_LINE_MAX_BYTES).contains(&body_len)
            && buffer.is_some_and(|buf| {
                if prefix_len == 0 {
                    buffer_line_has_inline_image_hint(buf, block.line_range.start)
                } else {
                    buffer_line_has_inline_image_hint_with_prefix(
                        buf,
                        block.line_range.start,
                        prefix_len,
                    )
                }
            })
    };
    let text_bytes_for_rows = |prefix_len: usize, inline_img: bool| -> usize {
        if inline_img && block.range.len() > INLINE_PARSE_MAX_BYTES {
            // 超长内嵌 Base64/SVG 图片在实时预览下会折叠为紧凑芯片，避免按 200KB 原文误估上万像素高度。
            prefix_len.saturating_add(160).min(block.range.len())
        } else {
            block.range.len()
        }
    };
    match &block.kind {
        // 空行始终保持恒定 1.0x 行高，与渲染严格同步，消除光标经过时的垂直硬跳。
        BlockKind::BlankLine => blank_line_height_px(ctx.base_sz, ctx.line_height_mult),
        BlockKind::Heading { level, .. } => {
            let scale = match level {
                1 => 2.00,
                2 => 1.50,
                3 => 1.25,
                4 => 1.08,
                5 => 1.00,
                _ => 0.94,
            };
            lh * scale + if *level <= 2 { 26.0 } else { 20.0 }
        }
        BlockKind::Paragraph { .. } => {
            let inline_img = has_inline_img(0);
            let eff_bytes = text_bytes_for_rows(0, inline_img);
            rows(eff_bytes, line_count, body_cpr) * lh + 6.0 + if inline_img { 120.0 } else { 0.0 }
        }
        BlockKind::Blockquote { marker_range, .. } => {
            let prefix_len = marker_range.len();
            let inline_img = has_inline_img(prefix_len);
            let eff_bytes = text_bytes_for_rows(prefix_len, inline_img);
            rows(eff_bytes, line_count, body_cpr) * lh + 8.0 + if inline_img { 120.0 } else { 0.0 }
        }
        BlockKind::Callout { .. } => rows(block.range.len(), line_count, body_cpr) * lh + 32.0,
        BlockKind::ListItem { content_range, .. } => {
            let prefix_len = content_range.start.saturating_sub(block.range.start);
            let inline_img = has_inline_img(prefix_len);
            let eff_bytes = text_bytes_for_rows(prefix_len, inline_img);
            (rows(eff_bytes, line_count, body_cpr) * lh + 4.0).max(lh + 4.0)
                + if inline_img { 120.0 } else { 0.0 }
        }
        BlockKind::CodeBlock { closed, .. } => {
            let inner = if *closed {
                line_count.saturating_sub(2).max(1)
            } else {
                line_count.saturating_sub(1).max(1)
            };
            let code_w = if ctx.show_line_numbers_in_code {
                (ctx.content_w - compute_code_gutter_width(inner, mono_char_w)).max(80.0)
            } else {
                ctx.content_w
            };
            let mono_cpr = (code_w / mono_char_w).max(8.0);
            rows(block.range.len(), inner, mono_cpr) * lh * 0.92 + 84.0
        }
        BlockKind::MathBlock { .. } => lines * lh * 1.35 + 48.0,
        BlockKind::Table { model, .. } => (model.rows.len() + 1) as f32 * 34.0 + 20.0,
        BlockKind::ThematicBreak => 26.0,
        BlockKind::Toc => 120.0,
        BlockKind::ImageBlock { .. } => 220.0,
        BlockKind::LinkDef { .. } => 40.0,
        BlockKind::FootnoteDef { .. } => {
            rows(block.range.len(), line_count, body_cpr) * lh * 0.9 + 14.0
        }
        BlockKind::HtmlBlock { raw } => {
            // `<details>` 默认折叠渲染，高度只取决于摘要行，与内部正文长度无关。
            // 若按行数估算，内嵌大段 JSON 的折叠块会被严重高估，导致虚拟窗口与真实布局
            // 脱节（滚动后出现整屏空白）。展开后的真实高度由 observe_height 修正。
            let details = raw.matches("<details").count();
            if details > 0 {
                let cards = details as f32;
                return cards * (lh.max(20.0) + 34.0);
            }
            // 内嵌 Base64/SVG 的 HTML 媒体块不能按原始字节数估算文本换行高度，否则 200KB Base64 会高估数万像素。
            if raw.len() > 2048 && html_raw_has_embedded_media(raw) {
                let media_count = count_html_media_tags(raw).clamp(1, 6);
                return media_count as f32 * 220.0 + 24.0;
            }
            rows(raw.len(), line_count, body_cpr) * lh + 16.0
        }
        BlockKind::Frontmatter { .. } => {
            if line_count > 1 {
                lines * lh * 0.85 + 28.0
            } else {
                36.0
            }
        }
    }
}

fn contains_ascii_ci(haystack: &str, needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.as_bytes().windows(needle.len()).any(|w| {
        w.iter()
            .zip(needle.iter())
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
    })
}

fn html_raw_has_embedded_media(raw: &str) -> bool {
    contains_ascii_ci(raw, b"data:") || contains_ascii_ci(raw, b"<svg")
}

fn count_html_media_tags(raw: &str) -> usize {
    let bytes = raw.as_bytes();
    let mut count = 0usize;
    let mut i = 0usize;
    while i + 4 <= bytes.len() {
        if bytes[i] == b'<' {
            let rest = &bytes[i + 1..];
            let matched = ["img", "svg", "object", "embed", "video", "audio"]
                .iter()
                .any(|tag| {
                    let tb = tag.as_bytes();
                    rest.len() > tb.len()
                        && rest[..tb.len()]
                            .iter()
                            .zip(tb.iter())
                            .all(|(a, b)| a.eq_ignore_ascii_case(b))
                        && (rest[tb.len()].is_ascii_whitespace()
                            || matches!(rest[tb.len()], b'>' | b'/'))
                });
            if matched {
                count += 1;
            }
        }
        i += 1;
    }
    count
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::editor_view) struct VirtualKey {
    pub(in crate::editor_view) font_bits: u32,
    pub(in crate::editor_view) line_h_bits: u32,
    pub(in crate::editor_view) width_q: u32,
    pub(in crate::editor_view) source_mode: bool,
    pub(in crate::editor_view) show_line_numbers_in_code: bool,
}

/// 大文档的纵向虚拟化模型：只渲染视口附近的块，未上屏的块用估算高度占位。
/// 底层借助 `VirtualHeightIndex`（树状数组）将单点高度修正和视口查找控制在 O(log N)，
/// 并按 `(VirtualKey, doc_revision, last_block_edit)` 在滚动帧 O(1) 跳过扫描、
/// 在普通单块编辑帧 O(log N) 局部更新估算高度。
#[derive(Default)]
pub(in crate::editor_view) struct VirtualScrollModel {
    key: Option<VirtualKey>,
    doc_revision: u64,
    measured: Vec<bool>,
    sigs: Vec<BlockSig>,
    index: VirtualHeightIndex,
}

impl VirtualScrollModel {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::editor_view) fn ensure(
        &mut self,
        key: VirtualKey,
        doc_revision: u64,
        last_block_edit: Option<BlockEditDelta>,
        blocks: &[MarkdownBlock],
        buffer: &TextBuffer,
        ctx: HeightEstimateCtx,
        top_pad: f32,
    ) {
        if self.key == Some(key)
            && self.doc_revision == doc_revision
            && self.sigs.len() == blocks.len()
        {
            self.index.set_top_pad(top_pad);
            return;
        }

        // 高频编辑快路径：单次增量编辑且块数量未增减时，仅 O(log N) 修正受影响的局部 1~3 个块
        if self.key == Some(key)
            && self.sigs.len() == blocks.len()
            && self.doc_revision.wrapping_add(1) == doc_revision
            && let Some(delta) = last_block_edit
            && delta.revision == doc_revision
            && delta.old_len == delta.new_len
            && delta.start_block + delta.new_len <= blocks.len()
        {
            for i in delta.start_block..(delta.start_block + delta.new_len) {
                let sig = block_sig(&blocks[i]);
                if self.sigs[i] != sig {
                    self.sigs[i] = sig;
                    self.measured[i] = false;
                    let est = estimate_block_height(&blocks[i], Some(buffer), ctx);
                    self.index.set_height(i, est);
                }
            }
            self.index.set_top_pad(top_pad);
            self.doc_revision = doc_revision;
            return;
        }

        let same_shape = self.key == Some(key) && self.sigs.len() == blocks.len();
        let needs_rebuild = !same_shape
            || blocks
                .iter()
                .enumerate()
                .any(|(i, b)| self.sigs[i] != block_sig(b));

        if needs_rebuild {
            let carry = self.key == Some(key) && self.sigs.len() == blocks.len();
            let prev_sigs = std::mem::take(&mut self.sigs);
            let prev_measured = std::mem::take(&mut self.measured);
            let mut heights = Vec::with_capacity(blocks.len());
            self.measured = Vec::with_capacity(blocks.len());
            self.sigs = Vec::with_capacity(blocks.len());
            for (i, block) in blocks.iter().enumerate() {
                let sig = block_sig(block);
                let keep = carry && prev_sigs.get(i) == Some(&sig);
                heights.push(if keep {
                    self.index.height_of(i)
                } else {
                    estimate_block_height(block, Some(buffer), ctx)
                });
                self.measured.push(keep && prev_measured[i]);
                self.sigs.push(sig);
            }
            self.index.rebuild(heights, top_pad);
            self.key = Some(key);
        } else {
            self.index.set_top_pad(top_pad);
        }
        self.doc_revision = doc_revision;
    }

    #[inline]
    pub(in crate::editor_view) fn len(&self) -> usize {
        self.index.len()
    }

    #[inline]
    pub(in crate::editor_view) fn content_height(&self) -> f32 {
        self.index.content_height()
    }

    #[inline]
    pub(in crate::editor_view) fn top_of(&self, block_ix: usize) -> f32 {
        self.index.top_of(block_ix)
    }

    #[inline]
    pub(in crate::editor_view) fn height_of(&self, block_ix: usize) -> f32 {
        self.index.height_of(block_ix)
    }

    /// 返回与 `[win_top, win_bottom]` 相交的块区间（O(log N)）。
    #[inline]
    pub(in crate::editor_view) fn block_window(
        &self,
        win_top: f32,
        win_bottom: f32,
    ) -> (usize, usize) {
        self.index.block_window(win_top, win_bottom)
    }

    /// 用实际布局高度 O(log N) 单点修正估算值，返回是否发生变化。
    pub(in crate::editor_view) fn observe_height(&mut self, block_ix: usize, height: f32) -> bool {
        if block_ix >= self.index.len() {
            return false;
        }
        let height = height.max(1.0);
        if self.measured[block_ix] && (self.index.height_of(block_ix) - height).abs() <= 0.5 {
            return false;
        }
        self.index.set_height(block_ix, height);
        self.measured[block_ix] = true;
        true
    }
}

/// 仅覆盖当前渲染窗口 `[start, start + slots.len())` 的块索引到子元素下标映射，
/// 避免超大文档每帧为数万个块分配/清零整张映射表。
#[derive(Default)]
pub(in crate::editor_view) struct WindowBlockMap {
    start: usize,
    slots: Vec<usize>,
}

impl WindowBlockMap {
    pub(in crate::editor_view) fn reset(&mut self, start: usize, len: usize) {
        self.start = start;
        self.slots.clear();
        self.slots.resize(len, usize::MAX);
    }

    #[inline]
    pub(in crate::editor_view) fn set(&mut self, block_ix: usize, child_ix: usize) {
        if let Some(rel) = block_ix.checked_sub(self.start)
            && let Some(slot) = self.slots.get_mut(rel)
        {
            *slot = child_ix;
        }
    }

    #[inline]
    pub(in crate::editor_view) fn get(&self, block_ix: usize) -> Option<usize> {
        let rel = block_ix.checked_sub(self.start)?;
        self.slots.get(rel).copied().filter(|&v| v != usize::MAX)
    }

    #[inline]
    pub(in crate::editor_view) fn block_range(&self) -> Range<usize> {
        self.start..(self.start + self.slots.len())
    }
}

/// 本帧已上屏块的实际内容与视口的关系（屏幕坐标）。
#[derive(Clone, Copy, Default)]
pub(in crate::editor_view) struct WindowCoverage {
    /// 实际内容顶部 - 视口顶部；>0 表示视口上方出现空白。
    pub(in crate::editor_view) top_slack: f32,
    /// 视口底部 - 实际内容底部；>0 表示视口下方出现空白。
    pub(in crate::editor_view) bot_slack: f32,
    /// 内容整体在视口之外（完全看不到任何内容）。
    pub(in crate::editor_view) outside: bool,
    /// 是否拿到了有效的实测几何。
    pub(in crate::editor_view) valid: bool,
}

/// 校验本帧已上屏块的实际内容是否盖住视口。
///
/// 高度模型只能估算未上屏的块，当实测高度与估算差得多时窗口会与真实布局脱节，
/// 靠这两个松弛量在下一帧拉宽预取区或直接贴回内容。
pub(in crate::editor_view) fn window_coverage(
    sb: &ScrollHandle,
    block_to_child: &WindowBlockMap,
    window: (usize, usize),
) -> WindowCoverage {
    let vp = sb.bounds();
    if f32::from(vp.size.height) <= 1.0 {
        return WindowCoverage::default();
    }
    let vp_top = f32::from(vp.top());
    let vp_bot = vp_top + f32::from(vp.size.height);
    let offset_y = f32::from(sb.offset().y);
    let child_count = sb.children_count();
    let mut min_top = f32::MAX;
    let mut max_bot = f32::MIN;
    let mut prev_child = usize::MAX;
    for block_ix in window.0..window.1 {
        let Some(child_ix) = block_to_child.get(block_ix) else {
            continue;
        };
        if child_ix >= child_count || child_ix == prev_child {
            continue;
        }
        prev_child = child_ix;
        let Some(item_b) = sb.bounds_for_item(child_ix) else {
            continue;
        };
        min_top = min_top.min(f32::from(item_b.top()));
        max_bot = max_bot.max(f32::from(item_b.bottom()));
    }
    if min_top == f32::MAX {
        return WindowCoverage::default();
    }
    let top_screen = min_top + offset_y;
    let bot_screen = max_bot + offset_y;
    WindowCoverage {
        top_slack: top_screen - vp_top,
        bot_slack: vp_bot - bot_screen,
        outside: top_screen > vp_bot || bot_screen < vp_top,
        valid: true,
    }
}

/// 已上屏内容整体落在视口之外（整屏空白）时，把最近的块贴回视口顶部。
pub(in crate::editor_view) fn snap_viewport_to_blocks(
    sb: &ScrollHandle,
    block_to_child: &WindowBlockMap,
    window: (usize, usize),
) -> bool {
    let vp = sb.bounds();
    if f32::from(vp.size.height) <= 1.0 {
        return false;
    }
    let vp_top = f32::from(vp.top());
    let vp_bot = vp_top + f32::from(vp.size.height);
    let offset = sb.offset();
    let offset_y = f32::from(offset.y);
    let child_count = sb.children_count();
    let mut prev_child = usize::MAX;
    let mut last_top: Option<f32> = None;
    for block_ix in window.0..window.1 {
        let Some(child_ix) = block_to_child.get(block_ix) else {
            continue;
        };
        if child_ix >= child_count || child_ix == prev_child {
            continue;
        }
        prev_child = child_ix;
        let Some(item_b) = sb.bounds_for_item(child_ix) else {
            continue;
        };
        let top_screen = f32::from(item_b.top()) + offset_y;
        let bot_screen = f32::from(item_b.bottom()) + offset_y;
        last_top = Some(top_screen);
        // 第一个与视口相交或位于视口下方的块
        if bot_screen > vp_top + 2.0 {
            sb.set_offset(point(offset.x, offset.y + px(vp_top - top_screen)));
            return true;
        }
    }
    // 全部在视口上方：把最后一个块的顶部贴到视口底部附近
    let cur = sb.offset();
    if let Some(top_screen) = last_top {
        sb.set_offset(point(cur.x, cur.y + px(vp_bot - top_screen - 24.0)));
        return true;
    }
    false
}

/// 用本帧实际布局高度修正虚拟滚动高度模型。
/// 只修正当前视口及其下方的块，避免视口上方高度变化引起画面跳动。
///
/// 注意：`ScrollHandle::bounds_for_item` 返回的是**内容坐标**（未叠加滚动偏移）。
pub(in crate::editor_view) fn measure_blocks(
    sb: &ScrollHandle,
    block_to_child: &WindowBlockMap,
    model: &Rc<RefCell<VirtualScrollModel>>,
    window: (usize, usize),
) -> bool {
    let vp = sb.bounds();
    if f32::from(vp.size.height) <= 1.0 {
        return false;
    }
    let vp_top = f32::from(vp.top());
    let offset_y = f32::from(sb.offset().y);
    let child_count = sb.children_count();
    let mut model = model.borrow_mut();
    let mut changed = false;
    let mut prev_child = usize::MAX;
    for block_ix in window.0..window.1 {
        let Some(child_ix) = block_to_child.get(block_ix) else {
            continue;
        };
        if child_ix >= child_count || child_ix == prev_child {
            continue;
        }
        prev_child = child_ix;
        let Some(item_b) = sb.bounds_for_item(child_ix) else {
            continue;
        };
        // 视口上方（可能是预取区）的块不参与修正
        if f32::from(item_b.top()) + offset_y < vp_top - 2.0 {
            continue;
        }
        if model.observe_height(block_ix, f32::from(item_b.size.height)) {
            changed = true;
        }
    }
    changed
}

/// 在子元素 prepaint 之后按锚点同步 `scroll_handle` 偏移，保证 Source <-> LivePreview 切换精确落位。
pub(in crate::editor_view) fn apply_pending_mode_anchor(
    anchor: ModeSwitchAnchor,
    sb: &ScrollHandle,
    line_records: &[LineLayoutRecord],
    block_to_child: &WindowBlockMap,
) -> bool {
    let vp = sb.bounds();
    let vp_top = f32::from(vp.top());
    let max_scroll = f32::from(sb.max_offset().height);
    let cur_off = sb.offset();
    let cur_y = f32::from(cur_off.y);

    let block_unscrolled_y = |block_ix: usize, frac: f32| -> Option<f32> {
        let child_ix = block_to_child.get(block_ix)?;
        let item_b = sb.bounds_for_item(child_ix)?;
        Some(f32::from(item_b.top()) + frac * f32::from(item_b.size.height))
    };

    let desired_y = match anchor {
        ModeSwitchAnchor::Top => 0.0,
        ModeSwitchAnchor::Bottom => -max_scroll.max(0.0),
        ModeSwitchAnchor::CursorLine {
            line_idx,
            block_ix,
            rel_y,
            frac_in_block,
        } => {
            if let Some(rec) = line_records.iter().find(|r| r.line_index == line_idx) {
                let unscrolled_top = f32::from(rec.bounds.top()) - cur_y;
                resolve_anchor_scroll_offset(unscrolled_top, vp_top, rel_y, max_scroll)
            } else if let Some(unscrolled_top) = block_unscrolled_y(block_ix, frac_in_block) {
                resolve_anchor_scroll_offset(unscrolled_top, vp_top, rel_y, max_scroll)
            } else {
                cur_y
            }
        }
        ModeSwitchAnchor::ViewportTop {
            block_ix,
            frac_in_block,
            top_line_idx,
        } => {
            let line_unscrolled = top_line_idx.and_then(|(line_idx, frac_in_line)| {
                line_records
                    .iter()
                    .find(|r| r.line_index == line_idx)
                    .map(|rec| {
                        f32::from(rec.bounds.top()) - cur_y
                            + frac_in_line * f32::from(rec.bounds.size.height)
                    })
            });
            if let Some(unscrolled_top) =
                line_unscrolled.or_else(|| block_unscrolled_y(block_ix, frac_in_block))
            {
                resolve_anchor_scroll_offset(unscrolled_top, vp_top, 0.0, max_scroll)
            } else {
                cur_y
            }
        }
    };

    sb.set_offset(point(cur_off.x, px(desired_y)));
    (desired_y - cur_y).abs() > 0.5
}

/// 单帧虚拟视口计算结果（可视块区间、上下占位高度及跨屏预滚动标记）。
pub(in crate::editor_view) struct PreparedViewportFrame {
    pub(in crate::editor_view) win_first: usize,
    pub(in crate::editor_view) win_last: usize,
    pub(in crate::editor_view) top_spacer_h: f32,
    pub(in crate::editor_view) bottom_spacer_h: f32,
    pub(in crate::editor_view) prescrolled_ensure_visible: bool,
}

/// 帧末 `on_children_prepainted` 回调中执行的模式锚点恢复、实测修正、打字机居中与覆盖度校准上下文。
pub(in crate::editor_view) struct ViewportPrepaintSync {
    scroll_handle: ScrollHandle,
    rendered_scroll_metrics: Rc<Cell<(f32, f32, f32)>>,
    pending_mode_anchor: Rc<Cell<Option<ModeSwitchAnchor>>>,
    typewriter_enabled: bool,
    pending_typewriter_center: Rc<Cell<bool>>,
    typewriter_mount_retries: Rc<Cell<u8>>,
    last_scroll_spy_y: Rc<Cell<f32>>,
    cur_line: usize,
    cur_byte: usize,
    cur_block_ix: Option<usize>,
    line_records: Rc<RefCell<Vec<LineLayoutRecord>>>,
    block_to_child: Rc<RefCell<WindowBlockMap>>,
    vlayout: Rc<RefCell<VirtualScrollModel>>,
    vscroll_cover: Rc<Cell<(f32, f32)>>,
    window_range: (usize, usize),
    blocks_total: usize,
    observe_heights: bool,
    ensure_visible_jumped_out: bool,
    table_hscroll: Rc<RefCell<TableHScrollStore>>,
    editor: WeakEntity<MarkdownEditor>,
}

impl ViewportPrepaintSync {
    /// 在所有子块完成布局并拿到真实几何后执行：模式锚点校准、高度观测修正、打字机居中与窗口覆盖补偿。
    pub(in crate::editor_view) fn run(&self, window: &mut Window) {
        let anchor_moved = self.pending_mode_anchor.take().is_some_and(|anchor| {
            let records = self.line_records.borrow();
            let btc = self.block_to_child.borrow();
            apply_pending_mode_anchor(anchor, &self.scroll_handle, &records, &btc)
        });
        let heights_changed = if self.observe_heights {
            let btc = self.block_to_child.borrow();
            measure_blocks(&self.scroll_handle, &btc, &self.vlayout, self.window_range)
        } else {
            false
        };
        // 帧末布局就绪后执行打字机精准像素居中（优先取软换行后的视觉行边界，未命中行记录时回退块边界）。
        let (typewriter_moved, awaiting_typewriter_mount) =
            if !anchor_moved && self.typewriter_enabled && self.pending_typewriter_center.get() {
                let offset = self.scroll_handle.offset();
                let offset_y = f32::from(offset.y);
                let target_band: Option<(f32, f32)> = {
                    let records = self.line_records.borrow();
                    records
                        .iter()
                        .find(|r| r.line_index == self.cur_line)
                        .map(|rec| {
                            let disp = rec.projected.buffer_to_display(self.cur_byte);
                            if let Some(pt) = wrapped_lines_position_for_index(
                                &rec.wrapped_lines,
                                disp,
                                rec.line_height,
                            ) {
                                let top = f32::from(rec.bounds.top() + pt.y);
                                return (top, top + f32::from(rec.line_height));
                            }
                            (f32::from(rec.bounds.top()), f32::from(rec.bounds.bottom()))
                        })
                }
                .or_else(|| {
                    // `bounds_for_item` 返回未叠加滚动偏移的窗口坐标（已含 `vp.top()`），叠加 `offset_y` 即为屏幕坐标。
                    let block_ix = self.cur_block_ix?;
                    let child_ix = self.block_to_child.borrow().get(block_ix)?;
                    let item_b = self.scroll_handle.bounds_for_item(child_ix)?;
                    Some((
                        f32::from(item_b.top()) + offset_y,
                        f32::from(item_b.bottom()) + offset_y,
                    ))
                });

                if let Some((line_top, line_bot)) = target_band {
                    self.pending_typewriter_center.set(false);
                    self.typewriter_mount_retries.set(0);
                    let vp = self.scroll_handle.bounds();
                    let max_scroll = f32::from(self.scroll_handle.max_offset().height);
                    if let Some(next_y) = compute_typewriter_scroll_offset(
                        offset_y,
                        line_top,
                        line_bot,
                        f32::from(vp.top()),
                        f32::from(vp.size.height),
                        max_scroll,
                    ) {
                        self.scroll_handle.set_offset(point(offset.x, px(next_y)));
                        self.last_scroll_spy_y.set((-next_y).max(0.0));
                        (true, false)
                    } else {
                        (false, false)
                    }
                } else {
                    // 若目标块已在本帧渲染窗口内仍无几何（或无有效块 / 超过重试上限），清空标志防止死循环；
                    // 若超大文档跨屏跳转首帧块尚未挂载，则保留标志待下一帧挂载完毕再居中。
                    let block_in_window = match self.cur_block_ix {
                        Some(ix) if ix < self.blocks_total => {
                            ix >= self.window_range.0 && ix < self.window_range.1
                        }
                        _ => true,
                    };
                    let retries = self.typewriter_mount_retries.get();
                    if block_in_window || retries >= 2 {
                        self.pending_typewriter_center.set(false);
                        self.typewriter_mount_retries.set(0);
                        (false, false)
                    } else {
                        self.typewriter_mount_retries.set(retries + 1);
                        (false, true)
                    }
                }
            } else {
                (false, false)
            };
        // 实测几何校验：预取区不够就下一帧拉宽，完全跑出视口则直接贴回。
        let cov = if self.observe_heights {
            let btc = self.block_to_child.borrow();
            window_coverage(&self.scroll_handle, &btc, self.window_range)
        } else {
            WindowCoverage::default()
        };
        let vp_h = f32::from(self.scroll_handle.bounds().size.height);
        let mut cover = self.vscroll_cover.get();
        let cover_before = cover;
        if vp_h > 1.0 && cov.valid {
            let step = vp_h * 0.5;
            let cap = vp_h * 8.0;
            // 一次补齐缺口；只有富余较多时才回落，避免来回震荡。
            if cov.top_slack > 1.0 && self.window_range.0 > 0 {
                cover.0 = (cover.0 + cov.top_slack.max(step)).min(cap);
            } else if cov.top_slack < -(step * 2.0) {
                cover.0 = (cover.0 * 0.5 - 100.0).max(0.0);
            }
            if cov.bot_slack > 1.0 && self.window_range.1 < self.blocks_total {
                cover.1 = (cover.1 + cov.bot_slack.max(step)).min(cap);
            } else if cov.bot_slack < -(step * 2.0) {
                cover.1 = (cover.1 * 0.5 - 100.0).max(0.0);
            }
        }
        let cover_changed =
            (cover.0 - cover_before.0).abs() > 0.5 || (cover.1 - cover_before.1).abs() > 0.5;
        if cover_changed {
            self.vscroll_cover.set(cover);
        }
        // 等待目标块跨屏挂载或本帧 EnsureBlockVisible 刚跳出旧窗口时，禁止把视口拉回旧窗口。
        let snapped =
            if cov.outside && !awaiting_typewriter_mount && !self.ensure_visible_jumped_out {
                let btc = self.block_to_child.borrow();
                snap_viewport_to_blocks(&self.scroll_handle, &btc, self.window_range)
            } else {
                false
            };
        let new_metrics = ScrollbarGeometry::snapshot_of(&self.scroll_handle);
        let prev = self.rendered_scroll_metrics.get();
        let table_hscroll_changed = self
            .table_hscroll
            .borrow_mut()
            .sync_after_prepaint(f32::from(self.scroll_handle.offset().y));
        let changed = anchor_moved
            || heights_changed
            || typewriter_moved
            || awaiting_typewriter_mount
            || self.ensure_visible_jumped_out
            || cover_changed
            || snapped
            || table_hscroll_changed
            || (new_metrics.0 - prev.0).abs() > 0.5
            || (new_metrics.1 - prev.1).abs() > 0.5
            || (new_metrics.2 - prev.2).abs() > 0.5;
        if changed {
            let weak = self.editor.clone();
            window.on_next_frame(move |_, cx| {
                if let Some(ed) = weak.upgrade() {
                    ed.update(cx, |_, cx| cx.notify());
                }
            });
        }
    }
}

impl MarkdownEditor {
    /// 按当前光标位置同步视口大纲焦点及记录的滚动基线，避免光标移动后误被视口反推覆盖。
    pub(in crate::editor_view) fn sync_viewport_outline_with_cursor(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        let next_idx = self.doc.active_outline();
        if next_idx != self.viewport.active_outline_idx {
            self.viewport.active_outline_idx = next_idx;
            cx.emit(EditorEvent::OutlineFocusChanged(next_idx));
        }
        self.viewport
            .last_scroll_spy_y
            .set((-f32::from(self.viewport.scroll_handle.offset().y)).max(0.0));
    }

    /// 登记下一帧的滚动偏移检查，确保轻滚或惯性滚动末帧也能实时刷新 Scroll Spy。
    pub(in crate::editor_view) fn schedule_scroll_spy_check(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.viewport.scroll_spy_frame_pending.get() {
            return;
        }
        self.viewport.scroll_spy_frame_pending.set(true);
        cx.on_next_frame(window, |this, _window, cx| {
            this.viewport.scroll_spy_frame_pending.set(false);
            let scrolled = (-f32::from(this.viewport.scroll_handle.offset().y)).max(0.0);
            if (scrolled - this.viewport.last_scroll_spy_y.get()).abs() > 1.0 {
                cx.notify();
            }
        });
    }

    /// 统一设置或清空打字机居中待执行标记，并同步重置跨帧挂载重试计数。
    pub(in crate::editor_view) fn set_pending_typewriter_center(&self, pending: bool) {
        self.viewport.set_pending_typewriter_center(pending);
    }

    /// 请求在下一帧布局完成后将当前光标所在视觉行居中（仅打字机模式开启时生效）。
    pub fn request_typewriter_center(&mut self, cx: &mut Context<Self>) {
        if !self.config.typewriter_mode {
            return;
        }
        self.set_pending_typewriter_center(true);
        self.scroll_to_cursor();
        cx.notify();
    }

    pub fn scroll_to_cursor(&mut self) {
        if let Some(block_ix) = self.doc.active_block_index() {
            self.viewport.pending_scroll = Some(PendingScroll::EnsureBlockVisible(block_ix));
        }
        if self.config.typewriter_mode {
            self.set_pending_typewriter_center(true);
        }
    }

    pub(in crate::editor_view) fn bounds_for_block(
        &self,
        block_ix: usize,
    ) -> Option<Bounds<Pixels>> {
        let child_ix = self.viewport.last_block_to_child.borrow().get(block_ix)?;
        self.viewport.scroll_handle.bounds_for_item(child_ix)
    }

    fn height_estimate_ctx(&self, content_w: f32, base_sz: f32) -> HeightEstimateCtx {
        HeightEstimateCtx {
            content_w,
            base_sz,
            line_height_mult: self.config.line_height,
            line_h: base_sz * self.config.line_height,
            source_mode: self.doc.view_mode == ViewMode::Source,
            show_line_numbers_in_code: self.config.show_line_numbers_in_code,
        }
    }

    /// 重建/同步虚拟滚动高度模型（仅在版面参数或文档修订变化时才检查）。
    pub(in crate::editor_view) fn sync_virtual_layout(
        &self,
        content_w: f32,
        base_sz: f32,
        top_pad: f32,
    ) {
        let ctx = self.height_estimate_ctx(content_w, base_sz);
        let key = VirtualKey {
            font_bits: base_sz.to_bits(),
            line_h_bits: ctx.line_h.to_bits(),
            width_q: (content_w * 4.0).round() as u32,
            source_mode: ctx.source_mode,
            show_line_numbers_in_code: ctx.show_line_numbers_in_code,
        };
        self.viewport.vlayout.borrow_mut().ensure(
            key,
            self.doc.edit_revision,
            self.doc.last_block_edit,
            &self.doc.blocks,
            &self.doc.buffer,
            ctx,
            top_pad,
        );
    }

    /// 块的内容顶部坐标（未上屏时回退到高度模型的 O(log N) 查询）。
    fn block_content_top(&self, block_ix: usize) -> Option<f32> {
        if let Some(child_ix) = self.viewport.last_block_to_child.borrow().get(block_ix)
            && let Some(item_b) = self.viewport.scroll_handle.bounds_for_item(child_ix)
        {
            return Some(f32::from(item_b.top()));
        }
        let vlayout = self.viewport.vlayout.borrow();
        if block_ix < vlayout.len() {
            Some(vlayout.top_of(block_ix))
        } else {
            None
        }
    }

    /// 正文实际可用宽度：窗口比「阅读栏宽」窄时按视口收窄（减去滚动区左右内边距）。
    /// 百分比宽度图片必须按这个值换算，否则窄窗口下会横向溢出。
    pub(in crate::editor_view) fn effective_content_width(&self, max_w: f32) -> f32 {
        const SCROLL_PAD_X: f32 = 96.0;
        let vp_w = f32::from(self.viewport.scroll_handle.bounds().size.width);
        if vp_w > SCROLL_PAD_X + 160.0 {
            max_w.min(vp_w - SCROLL_PAD_X)
        } else {
            max_w
        }
    }

    fn block_height(&self, block_ix: usize) -> f32 {
        if let Some(child_ix) = self.viewport.last_block_to_child.borrow().get(block_ix)
            && let Some(item_b) = self.viewport.scroll_handle.bounds_for_item(child_ix)
        {
            return f32::from(item_b.size.height);
        }
        self.viewport.vlayout.borrow().height_of(block_ix)
    }

    fn scroll_block_to_top(&self, block_ix: usize) {
        let Some(top) = self.block_content_top(block_ix) else {
            return;
        };
        let cur = self.viewport.scroll_handle.offset();
        let target_y = top.max(0.0);
        self.viewport
            .scroll_handle
            .set_offset(point(cur.x, px(-target_y)));
        self.viewport.last_scroll_spy_y.set(target_y);
    }

    /// 捕获当前可见视口锚点（优先在屏光标行，否则视口顶部可见块/行），
    /// 以便切换 Source <-> LivePreview 时精确保持阅读位置。
    fn capture_mode_switch_anchor(&self) -> Option<ModeSwitchAnchor> {
        let vp = self.viewport.scroll_handle.bounds();
        let vp_h = f32::from(vp.size.height);
        if vp_h <= 1.0 {
            return None;
        }
        let vp_top = f32::from(vp.top());
        let vp_bot = vp_top + vp_h;
        let max_scroll = f32::from(self.viewport.scroll_handle.max_offset().height);
        let offset_y = f32::from(self.viewport.scroll_handle.offset().y);
        let scrolled = (-offset_y).clamp(0.0, max_scroll);
        let max_rel_y = (vp_h - 24.0).max(0.0);

        if let Some(cell) = self.table.active_cell {
            if let Some(block) = self.doc.blocks.get(cell.block_ix) {
                let line_idx = table_row_line_index(block, cell);
                let frac_in_block = table_cell_fraction(block, cell);
                if let Some(item_b) = self.bounds_for_block(cell.block_ix) {
                    let est_y = f32::from(item_b.top())
                        + offset_y
                        + frac_in_block * f32::from(item_b.size.height);
                    if est_y >= vp_top - 8.0 && est_y <= vp_bot + 8.0 {
                        return Some(ModeSwitchAnchor::CursorLine {
                            line_idx,
                            block_ix: cell.block_ix,
                            rel_y: (est_y - vp_top).clamp(0.0, max_rel_y),
                            frac_in_block,
                        });
                    }
                }
            }
        } else if let Some((line_top, line_bot)) = self.current_cursor_line_band() {
            let t = f32::from(line_top);
            let b = f32::from(line_bot);
            if b >= vp_top && t <= vp_bot {
                let line_idx = self.doc.cursor_line();
                let block_ix = self.doc.active_block_index().unwrap_or(0);
                let frac_in_block = self
                    .doc
                    .blocks
                    .get(block_ix)
                    .map(|blk| block_fraction_for_line(blk, line_idx))
                    .unwrap_or(0.0);
                return Some(ModeSwitchAnchor::CursorLine {
                    line_idx,
                    block_ix,
                    rel_y: (t - vp_top).clamp(0.0, max_rel_y),
                    frac_in_block,
                });
            }
        } else if let Some(block_ix) = self.doc.active_block_index()
            && let (Some(block), Some(item_b)) = (
                self.doc.blocks.get(block_ix),
                self.bounds_for_block(block_ix),
            )
        {
            let screen_top = f32::from(item_b.top()) + offset_y;
            let screen_bot = f32::from(item_b.bottom()) + offset_y;
            if screen_bot >= vp_top && screen_top <= vp_bot {
                let line_idx = self.doc.cursor_line();
                let frac_in_block = block_fraction_for_line(block, line_idx);
                let est_y = screen_top + frac_in_block * f32::from(item_b.size.height);
                if est_y >= vp_top - 8.0 && est_y <= vp_bot + 8.0 {
                    return Some(ModeSwitchAnchor::CursorLine {
                        line_idx,
                        block_ix,
                        rel_y: (est_y - vp_top).clamp(0.0, max_rel_y),
                        frac_in_block,
                    });
                }
            }
        }

        if scrolled <= 1.0 {
            return Some(ModeSwitchAnchor::Top);
        }
        if max_scroll > 1.0 && scrolled >= max_scroll - 2.0 {
            return Some(ModeSwitchAnchor::Bottom);
        }

        let records = self.cache.line_records.borrow();
        let window_range = self.viewport.last_block_to_child.borrow().block_range();
        for block_ix in window_range {
            let Some(block) = self.doc.blocks.get(block_ix) else {
                break;
            };
            let Some(item_b) = self.bounds_for_block(block_ix) else {
                continue;
            };
            let screen_top = f32::from(item_b.top()) + offset_y;
            let screen_bot = f32::from(item_b.bottom()) + offset_y;
            if screen_bot > vp_top + 2.0 {
                let item_h = f32::from(item_b.size.height).max(1.0);
                let frac_in_block = ((vp_top - screen_top) / item_h).clamp(0.0, 1.0);
                let top_line_idx = records
                    .iter()
                    .find(|r| {
                        r.line_index >= block.line_range.start
                            && r.line_index < block.line_range.end
                            && f32::from(r.bounds.bottom()) > vp_top + 2.0
                    })
                    .map(|r| {
                        let lh = f32::from(r.bounds.size.height).max(1.0);
                        let fl = ((vp_top - f32::from(r.bounds.top())) / lh).clamp(0.0, 1.0);
                        (r.line_index, fl)
                    });
                return Some(ModeSwitchAnchor::ViewportTop {
                    block_ix,
                    frac_in_block,
                    top_line_idx,
                });
            }
        }

        Some(ModeSwitchAnchor::Bottom)
    }

    pub fn toggle_view_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let anchor = self.capture_mode_switch_anchor();
        if let Some(cell) = self.table.active_cell.take() {
            if let Some(block) = self.doc.blocks.get(cell.block_ix) {
                let target_line = table_row_line_index(block, cell);
                let line_start = self.doc.buffer.line_byte_range(target_line).start;
                self.doc.set_cursor(line_start, false);
            }
            window.focus(&self.focus_handle);
        }
        self.table.active_source = None;
        self.table.hscroll_drag = None;
        self.active_source_block = None;
        self.clear_block_drag_state();
        self.doc.toggle_view_mode();
        clamp_collapsed_cursor_after_mode_switch(&mut self.doc);
        self.viewport.pending_scroll = None;
        self.set_pending_typewriter_center(false);
        self.viewport.pending_mode_anchor.set(anchor);
        cx.notify();
    }

    fn scrollbar_geometry(&self) -> Option<ScrollbarGeometry> {
        ScrollbarGeometry::from_scroll_handle(&self.viewport.scroll_handle)
    }

    pub fn handle_scrollbar_drag_move(
        &mut self,
        pointer_y: Pixels,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(drag) = self.viewport.scrollbar_drag else {
            return false;
        };
        if let Some(geom) = self.scrollbar_geometry() {
            self.apply_scrollbar_drag(pointer_y, &geom, drag.grab_offset_in_thumb);
            cx.notify();
        }
        true
    }

    pub fn end_scrollbar_drag(&mut self, cx: &mut Context<Self>) {
        if self.viewport.scrollbar_drag.take().is_some() {
            cx.notify();
        }
    }

    fn scrollbar_local_y(&self, pointer_y: Pixels, geom: &ScrollbarGeometry) -> f32 {
        let vp_top = self.viewport.scroll_handle.bounds().top();
        f32::from(pointer_y - vp_top) - geom.track_pad_y
    }

    fn apply_scrollbar_drag(&self, pointer_y: Pixels, geom: &ScrollbarGeometry, grab_offset: f32) {
        // 手动拖拽滚动条属于自由浏览，清空待执行的打字机居中标记避免画面回弹。
        self.set_pending_typewriter_center(false);
        let local_y = self.scrollbar_local_y(pointer_y, geom);
        let new_y = geom.scroll_offset_for_pointer_y(local_y, grab_offset);
        let cur_x = self.viewport.scroll_handle.offset().x;
        self.viewport
            .scroll_handle
            .set_offset(point(cur_x, px(new_y)));
    }

    pub(in crate::editor_view) fn current_cursor_line_band(&self) -> Option<(Pixels, Pixels)> {
        let cur_line = self.doc.cursor_line();
        let records = self.cache.line_records.borrow();
        let rec = records.iter().find(|r| r.line_index == cur_line)?;
        let disp = rec.projected.buffer_to_display(self.doc.cursor_byte());
        if let Some(pt) =
            wrapped_lines_position_for_index(&rec.wrapped_lines, disp, rec.line_height)
        {
            let top = rec.bounds.top() + pt.y;
            return Some((top, top + rec.line_height));
        }
        Some((rec.bounds.top(), rec.bounds.bottom()))
    }

    fn ensure_block_or_cursor_visible(
        &self,
        block_ix: usize,
        prev_cursor_band: Option<(Pixels, Pixels)>,
    ) {
        let vp = self.viewport.scroll_handle.bounds();
        let vp_h = f32::from(vp.size.height);
        let offset = self.viewport.scroll_handle.offset();
        let offset_y = f32::from(offset.y);
        let Some(content_top) = self.block_content_top(block_ix) else {
            return;
        };
        let block_h = self.block_height(block_ix);
        let screen_top = content_top + offset_y;
        let screen_bottom = screen_top + block_h;

        if vp_h > 1.0 && block_h > vp_h - 16.0 {
            if let Some((line_top, line_bot)) = prev_cursor_band {
                let margin = px(18.0);
                if line_top < vp.top() + margin {
                    let delta = (vp.top() + margin) - line_top;
                    let next_y = offset.y + delta;
                    self.viewport
                        .scroll_handle
                        .set_offset(point(offset.x, next_y));
                    self.viewport
                        .last_scroll_spy_y
                        .set((-f32::from(next_y)).max(0.0));
                } else if line_bot > vp.bottom() - margin {
                    let delta = (vp.bottom() - margin) - line_bot;
                    let next_y = offset.y + delta;
                    self.viewport
                        .scroll_handle
                        .set_offset(point(offset.x, next_y));
                    self.viewport
                        .last_scroll_spy_y
                        .set((-f32::from(next_y)).max(0.0));
                }
                return;
            }
            // 大块（如大型代码块/长行）已部分可见时不要硬拉回顶部
            if screen_bottom > f32::from(vp.top()) && screen_top < f32::from(vp.bottom()) {
                return;
            }
        }

        if screen_top < f32::from(vp.top()) - 1.0 || screen_bottom > f32::from(vp.bottom()) + 1.0 {
            let target_y = content_top.max(0.0);
            self.viewport
                .scroll_handle
                .set_offset(point(offset.x, px(-target_y)));
            self.viewport.last_scroll_spy_y.set(target_y);
        }
    }

    /// 计算当前视口下的动态上下留白 `(top_pad, bottom_pad)`（与 `VirtualHeightIndex` 共用同一份 `base_font_size()`）。
    pub(in crate::editor_view) fn typewriter_padding(&self) -> (f32, f32) {
        compute_typewriter_padding(
            f32::from(self.viewport.scroll_handle.bounds().size.height),
            self.base_font_size() * self.config.line_height,
            self.config.typewriter_mode,
        )
    }

    /// 返回当前编辑器的顶部留白像素值。
    pub(in crate::editor_view) fn editor_top_pad(&self) -> f32 {
        self.typewriter_padding().0
    }

    /// 同步本帧虚拟高度索引、执行跨屏预滚动与 Scroll Spy 更新，并计算渲染窗口与前后占位高度。
    pub(in crate::editor_view) fn prepare_viewport_frame(
        &mut self,
        estimate_w: f32,
        base_sz: f32,
        top_pad_px: f32,
        bottom_pad_px: f32,
        cx: &mut Context<Self>,
    ) -> PreparedViewportFrame {
        self.sync_virtual_layout(estimate_w, base_sz, top_pad_px);
        let vp = self.viewport.scroll_handle.bounds();
        let real_vp_h = f32::from(vp.size.height);
        let vp_h = if real_vp_h > 1.0 { real_vp_h } else { 1200.0 };
        let cur_off = self.viewport.scroll_handle.offset();
        let mut scrolled = (-f32::from(cur_off.y)).max(0.0);
        // 高度模型是滚动位置的唯一依据：实测内容可能比模型更高，使 gpui 允许的偏移越过模型范围，
        // 此时窗口会整屏落到已渲染内容之外（空白）。按模型截断并写回，让两者始终一致。
        //
        // 例外：视口顶部仍落在模型内容之内时，窗口已覆盖到文档末尾（底部 spacer 为 0），
        // 所有块都已按实测高度渲染，无需截断。若一律截到模型末尾，模型略小于实测的累积误差
        // 会让最后几个块永远滚不到（表现为末尾内容缺失）。
        if real_vp_h > 1.0 {
            let model_h = self.viewport.vlayout.borrow().content_height();
            let model_max = (model_h + bottom_pad_px - vp_h).max(0.0);
            if scrolled > model_max + 1.0 && scrolled > model_h {
                scrolled = model_max;
                self.viewport
                    .scroll_handle
                    .set_offset(point(cur_off.x, px(-model_max)));
            }
        }
        // 大纲/跳转与跨屏光标追踪请求先按高度模型的估算值把滚动位置推到目标块，
        // 保证目标块本帧立刻进入渲染窗口，避免 `window_range` 滞后而被误拉回旧窗口。
        let mut prescrolled_ensure_visible = false;
        match self.viewport.pending_scroll {
            Some(PendingScroll::TopOfBlock(block_ix)) if block_ix < self.doc.blocks.len() => {
                let target = self.viewport.vlayout.borrow().top_of(block_ix).max(0.0);
                if (target - scrolled).abs() > 0.5 {
                    self.viewport
                        .scroll_handle
                        .set_offset(point(cur_off.x, px(-target)));
                    scrolled = target;
                    self.viewport.last_scroll_spy_y.set(target);
                }
            }
            Some(PendingScroll::EnsureBlockVisible(block_ix))
                if block_ix < self.doc.blocks.len() =>
            {
                let (block_top, block_h, model_max) = {
                    let model = self.viewport.vlayout.borrow();
                    let top = model.top_of(block_ix);
                    let h = model.height_of(block_ix);
                    let max_s = (model.content_height() + bottom_pad_px - vp_h).max(0.0);
                    (top, h, max_s)
                };
                if let Some(target) = compute_ensure_visible_prescroll(
                    scrolled,
                    vp_h,
                    block_top,
                    block_h,
                    model_max,
                    self.config.typewriter_mode,
                ) {
                    self.viewport
                        .scroll_handle
                        .set_offset(point(cur_off.x, px(-target)));
                    scrolled = target;
                    self.viewport.last_scroll_spy_y.set(target);
                    prescrolled_ensure_visible = true;
                }
            }
            _ => {}
        }
        self.update_scroll_spy(scrolled, vp_h, bottom_pad_px, cx);

        let cover = self.viewport.vscroll_cover.get();
        let base_overscan = (vp_h * 0.75).max(360.0);
        let overscan_top = base_overscan + cover.0;
        let overscan_bottom = base_overscan + cover.1;
        let (win_first, win_last) = self.viewport.vlayout.borrow().block_window(
            (scrolled - overscan_top).max(0.0),
            scrolled + vp_h + overscan_bottom,
        );
        let (top_spacer_h, bottom_spacer_h) = {
            let model = self.viewport.vlayout.borrow();
            let top = model.top_of(win_first);
            let bottom = (model.content_height() - model.top_of(win_last)).max(0.0);
            (top, bottom)
        };
        PreparedViewportFrame {
            win_first,
            win_last,
            top_spacer_h,
            bottom_spacer_h,
            prescrolled_ensure_visible,
        }
    }

    /// Scroll Spy：滚动偏移变化超过 1px 时根据视口顶部 24px 处所在块推算大纲焦点。
    fn update_scroll_spy(
        &mut self,
        scrolled: f32,
        vp_h: f32,
        bottom_pad_px: f32,
        cx: &mut Context<Self>,
    ) {
        if (scrolled - self.viewport.last_scroll_spy_y.get()).abs() <= 1.0 {
            return;
        }
        self.viewport.last_scroll_spy_y.set(scrolled);
        let probe_y = scrolled + 24.0;
        let top_block_ix = self
            .viewport
            .vlayout
            .borrow()
            .block_window(probe_y, probe_y)
            .0;
        let top_idx = self.doc.blocks.get(top_block_ix).and_then(|block| {
            zeroview_core::active_outline_index(&self.doc.outline, block.range.start)
        });
        let gpui_max = f32::from(self.viewport.scroll_handle.max_offset().height);
        let model_max =
            (self.viewport.vlayout.borrow().content_height() + bottom_pad_px - vp_h).max(0.0);
        let effective_max = if gpui_max > 1.0 { gpui_max } else { model_max };
        let at_bottom = effective_max > 1.0 && scrolled >= effective_max - 2.0;
        let next_idx =
            resolve_scroll_spy_outline_idx(top_idx, self.doc.active_outline(), at_bottom);
        if next_idx != self.viewport.active_outline_idx {
            self.viewport.active_outline_idx = next_idx;
            cx.emit(EditorEvent::OutlineFocusChanged(next_idx));
        }
    }

    /// 在窗口子元素挂载完成后消费 `pending_scroll` 或初步执行模式切换锚点，
    /// 返回 `EnsureBlockVisible` 是否触发了跳出旧窗口的跨屏滚动。
    pub(in crate::editor_view) fn finish_pending_scroll_or_anchor(
        &mut self,
        prescrolled_ensure_visible: bool,
        prev_cursor_band: Option<(Pixels, Pixels)>,
    ) -> bool {
        let mut ensure_visible_jumped_out = false;
        if let Some(pending) = self.viewport.pending_scroll.take() {
            match pending {
                PendingScroll::TopOfBlock(block_ix) => {
                    // 用本帧的真实布局几何贴顶（scroll_to_top_of_item 在 prepaint 阶段生效），
                    // 上一帧的 bounds/高度估算会让跳转落点偏移。
                    match self.viewport.last_block_to_child.borrow().get(block_ix) {
                        Some(child_ix) => {
                            self.viewport.scroll_handle.scroll_to_top_of_item(child_ix);
                        }
                        None => self.scroll_block_to_top(block_ix),
                    }
                }
                PendingScroll::EnsureBlockVisible(block_ix) => {
                    // 若前面已按高度模型跨屏预滚动，避免用上一帧残留的 `bounds_for_item` 覆盖新偏移。
                    if !prescrolled_ensure_visible {
                        let before_y = f32::from(self.viewport.scroll_handle.offset().y);
                        self.ensure_block_or_cursor_visible(block_ix, prev_cursor_band);
                        let after_y = f32::from(self.viewport.scroll_handle.offset().y);
                        if (after_y - before_y).abs() > 0.5
                            && self
                                .viewport
                                .last_block_to_child
                                .borrow()
                                .get(block_ix)
                                .is_none()
                        {
                            ensure_visible_jumped_out = true;
                        }
                    }
                }
            }
        } else if let Some(anchor) = self.viewport.pending_mode_anchor.get() {
            match anchor {
                ModeSwitchAnchor::Top => {
                    self.viewport.pending_mode_anchor.set(None);
                    let cur_x = self.viewport.scroll_handle.offset().x;
                    self.viewport
                        .scroll_handle
                        .set_offset(point(cur_x, px(0.0)));
                }
                ModeSwitchAnchor::Bottom => {
                    self.viewport.pending_mode_anchor.set(None);
                    self.viewport.scroll_handle.scroll_to_bottom();
                }
                ModeSwitchAnchor::ViewportTop { block_ix, .. } => {
                    self.scroll_block_to_top(block_ix);
                }
                ModeSwitchAnchor::CursorLine { block_ix, .. } => {
                    self.ensure_block_or_cursor_visible(block_ix, None);
                }
            }
        }
        ensure_visible_jumped_out
    }

    /// 采集当前滚动度量并组装供帧末 `on_children_prepainted` 使用的视口同步上下文。
    pub(in crate::editor_view) fn prepare_viewport_prepaint_sync(
        &self,
        window_range: (usize, usize),
        cur_block_ix: Option<usize>,
        observe_heights: bool,
        ensure_visible_jumped_out: bool,
        cx: &Context<Self>,
    ) -> ViewportPrepaintSync {
        let cur_metrics = ScrollbarGeometry::snapshot_of(&self.viewport.scroll_handle);
        self.viewport.rendered_scroll_metrics.set(cur_metrics);
        self.table
            .hscroll
            .borrow_mut()
            .record_rendered_snapshots(f32::from(self.viewport.scroll_handle.offset().y));
        ViewportPrepaintSync {
            scroll_handle: self.viewport.scroll_handle.clone(),
            rendered_scroll_metrics: self.viewport.rendered_scroll_metrics.clone(),
            pending_mode_anchor: self.viewport.pending_mode_anchor.clone(),
            typewriter_enabled: self.config.typewriter_mode,
            pending_typewriter_center: self.viewport.pending_typewriter_center.clone(),
            typewriter_mount_retries: self.viewport.typewriter_mount_retries.clone(),
            last_scroll_spy_y: self.viewport.last_scroll_spy_y.clone(),
            cur_line: self.doc.cursor_line(),
            cur_byte: self.doc.cursor_byte(),
            cur_block_ix,
            line_records: self.cache.line_records.clone(),
            block_to_child: self.viewport.last_block_to_child.clone(),
            vlayout: self.viewport.vlayout.clone(),
            vscroll_cover: self.viewport.vscroll_cover.clone(),
            window_range,
            blocks_total: self.doc.blocks.len(),
            observe_heights,
            ensure_visible_jumped_out,
            table_hscroll: self.table.hscroll.clone(),
            editor: cx.entity().downgrade(),
        }
    }

    /// 渲染编辑器右侧自绘垂直滚动条（支持轨道点击跳转与滑块拖拽）。
    pub(in crate::editor_view) fn render_vertical_scrollbar(
        &self,
        cx: &Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let geom = self.scrollbar_geometry()?;
        let dragging = self.viewport.scrollbar_drag.is_some();
        let muted = self.theme.colors.text_muted.gpui();
        let accent = self.theme.colors.accent.gpui();
        let track_bg = self.theme.colors.border_subtle.gpui().opacity(0.35);
        let thumb_color = if dragging {
            accent.opacity(0.85)
        } else {
            muted.opacity(0.45)
        };
        let thumb_hover_color = accent.opacity(0.78);

        Some(
            div()
                .id("editor-scrollbar")
                .group("ed-sb")
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(px(14.0))
                .cursor_default()
                .when(dragging, |d| d.bg(track_bg))
                .hover(move |s| s.bg(track_bg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.clear_block_drag_state();
                        if let Some(g) = this.scrollbar_geometry() {
                            let local_y = this.scrollbar_local_y(ev.position.y, &g);
                            let grab_offset = if g.contains_thumb_y(local_y) {
                                local_y - g.thumb_top
                            } else {
                                g.thumb_h * 0.5
                            };
                            this.apply_scrollbar_drag(ev.position.y, &g, grab_offset);
                            this.viewport.scrollbar_drag = Some(ScrollbarDrag {
                                grab_offset_in_thumb: grab_offset,
                            });
                            cx.notify();
                        }
                    }),
                )
                .child(
                    div()
                        .id("editor-scrollbar-thumb")
                        .absolute()
                        .top(px(geom.track_pad_y + geom.thumb_top))
                        .right(px(3.0))
                        .w(px(if dragging { 7.0 } else { 5.0 }))
                        .h(px(geom.thumb_h))
                        .rounded(px(4.0))
                        .bg(thumb_color)
                        .group_hover("ed-sb", move |s| s.w(px(7.0)).bg(thumb_hover_color)),
                )
                .into_any_element(),
        )
    }
}
