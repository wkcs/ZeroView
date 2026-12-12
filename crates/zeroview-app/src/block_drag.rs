use crate::theme_ext::RgbaExt;
use gpui::{
    AnyElement, BoxShadow, Div, FontWeight, Hsla, Pixels, Point, Size, deferred, div, hsla, point,
    prelude::*, px,
};
use zeroview_core::{
    BlockKind, EditorBlockDropTarget, EditorDragKind, EditorDragSource, EditorDropItem,
    MarkdownBlock, TextBuffer, ViewMode, normalize_editor_drop_target,
};
use zeroview_theme::ThemeColors;

/// 触发正文内容块拖动的最小指针移动距离（px）：低于该阈值视为轻点选块。
pub(crate) const BLOCK_DRAG_ACTIVATE_DISTANCE: f32 = 4.0;
/// 正文拖动落位空槽完全撑开时的目标高度（px）。
pub(crate) const BLOCK_DROP_SLOT_HEIGHT: f32 = 34.0;
/// 编辑器视口顶/底自动滚动热区厚度（px）。
pub(crate) const BLOCK_DRAG_AUTOSCROLL_EDGE: f32 = 44.0;

/// 指针超出编辑区视口该容差（px）后进入取消区并停止自动滚动。
const BLOCK_DRAG_CANCEL_TOLERANCE: f32 = 48.0;
/// 悬浮预览条摘要最大字符数（按 Unicode 标量值计数，安全截断避免切裂 UTF-8）。
const BLOCK_DRAG_SUMMARY_MAX_CHARS: usize = 28;
/// 单次从 Rope 提取摘要的字节上限，避免超长段落触发大内存拷贝。
const BLOCK_DRAG_SUMMARY_SLICE_MAX_BYTES: usize = 512;

/// 双空槽总高守恒动画状态，使切换落点时两落点之间的内容平滑平移、总高度零抖动。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BlockGapAnim {
    /// 正在撑开的当前落点空槽 `(gap_before_block, current_height_px)`。
    pub opening: Option<(usize, f32)>,
    /// 正在收拢的旧落点空槽 `(gap_before_block, current_height_px)`。
    pub closing: Option<(usize, f32)>,
}

impl BlockGapAnim {
    /// 切换目标落点锚点（`None` 表示进入取消区或原位无变化），返回是否需要排下一帧动画。
    pub(crate) fn set_target(&mut self, next_anchor: Option<usize>) -> bool {
        if self.opening.map(|(a, _)| a) == next_anchor {
            return false;
        }
        match (self.opening, next_anchor) {
            (Some((old_a, old_h)), Some(new_a)) => {
                let clamped_old = old_h.clamp(0.0, BLOCK_DROP_SLOT_HEIGHT);
                if let Some((c_a, c_h)) = self.closing
                    && c_a == new_a
                {
                    // 目标恰在正在收拢的旧槽上，直接对调避免重新归零导致视觉跳变。
                    let swapped_open = c_h.clamp(0.0, BLOCK_DROP_SLOT_HEIGHT);
                    self.opening = Some((new_a, swapped_open));
                    self.closing = Some((
                        old_a,
                        (BLOCK_DROP_SLOT_HEIGHT - swapped_open).clamp(0.0, BLOCK_DROP_SLOT_HEIGHT),
                    ));
                } else {
                    self.closing = Some((old_a, clamped_old));
                    self.opening = Some((
                        new_a,
                        (BLOCK_DROP_SLOT_HEIGHT - clamped_old).clamp(0.0, BLOCK_DROP_SLOT_HEIGHT),
                    ));
                }
                true
            }
            (None, Some(new_a)) => {
                if let Some((c_a, c_h)) = self.closing {
                    let clamped_c = c_h.clamp(0.0, BLOCK_DROP_SLOT_HEIGHT);
                    if c_a == new_a {
                        self.opening = Some((new_a, clamped_c));
                        self.closing = None;
                    } else {
                        self.closing = Some((c_a, clamped_c));
                        self.opening = Some((
                            new_a,
                            (BLOCK_DROP_SLOT_HEIGHT - clamped_c).clamp(0.0, BLOCK_DROP_SLOT_HEIGHT),
                        ));
                    }
                } else {
                    self.opening = Some((new_a, 0.0));
                }
                true
            }
            (Some((old_a, old_h)), None) => {
                self.closing = Some((old_a, old_h.clamp(0.0, BLOCK_DROP_SLOT_HEIGHT)));
                self.opening = None;
                true
            }
            (None, None) => false,
        }
    }

    /// 推进一帧双空槽动画，保持 `opening_h + closing_h == BLOCK_DROP_SLOT_HEIGHT`，返回是否仍需续帧。
    pub(crate) fn step(&mut self) -> bool {
        const DECAY: f32 = 0.65;
        const SNAP_EPS: f32 = 0.5;
        match (self.opening, self.closing) {
            (Some((oa, _)), Some((ca, ch))) => {
                let next_ch = ch * DECAY;
                if next_ch < SNAP_EPS {
                    self.closing = None;
                    self.opening = Some((oa, BLOCK_DROP_SLOT_HEIGHT));
                    false
                } else {
                    let clamped_ch = next_ch.clamp(0.0, BLOCK_DROP_SLOT_HEIGHT);
                    let next_oh =
                        (BLOCK_DROP_SLOT_HEIGHT - clamped_ch).clamp(0.0, BLOCK_DROP_SLOT_HEIGHT);
                    self.closing = Some((ca, clamped_ch));
                    self.opening = Some((oa, next_oh));
                    true
                }
            }
            (Some((oa, oh)), None) => {
                let rem = (BLOCK_DROP_SLOT_HEIGHT - oh).max(0.0) * DECAY;
                if rem < SNAP_EPS {
                    self.opening = Some((oa, BLOCK_DROP_SLOT_HEIGHT));
                    false
                } else {
                    self.opening = Some((
                        oa,
                        (BLOCK_DROP_SLOT_HEIGHT - rem).clamp(0.0, BLOCK_DROP_SLOT_HEIGHT),
                    ));
                    true
                }
            }
            (None, Some((ca, ch))) => {
                let next_ch = ch * DECAY;
                if next_ch < SNAP_EPS {
                    self.closing = None;
                    false
                } else {
                    self.closing = Some((ca, next_ch));
                    true
                }
            }
            (None, None) => false,
        }
    }

    /// 计算块 `block_ix` 之前所有活跃空槽累加高度（px），用于还原去抖基准坐标。
    pub(crate) fn height_before(&self, block_ix: usize) -> f32 {
        let mut total = 0.0;
        if let Some((a, h)) = self.opening
            && a <= block_ix
        {
            total += h;
        }
        if let Some((a, h)) = self.closing
            && a <= block_ix
        {
            total += h;
        }
        total
    }

    /// 返回挂载在锚点 `anchor_ix` 处的 `(closing_h, opening_h)`。
    pub(crate) fn slots_at(&self, anchor_ix: usize) -> (Option<f32>, Option<f32>) {
        let closing_h = self
            .closing
            .and_then(|(a, h)| (a == anchor_ix).then_some(h));
        let opening_h = self
            .opening
            .and_then(|(a, h)| (a == anchor_ix).then_some(h));
        (closing_h, opening_h)
    }
}

/// 正在进行中的正文内容块拖动会话。
#[derive(Clone, Debug)]
pub(crate) struct BlockDrag {
    pub doc_id: u64,
    pub edit_revision: u64,
    pub source: EditorDragSource,
    /// 用于去抖命中与渲染锚定的非重叠投放单元快照。
    pub drop_items: Vec<EditorDropItem>,
    /// 悬浮条展示的首行精简摘要。
    pub summary: String,
    pub press: Point<Pixels>,
    pub pointer: Point<Pixels>,
    pub activated: bool,
    pub target: Option<EditorBlockDropTarget>,
    pub gap_anim: BlockGapAnim,
}

/// 松手提交后的新落位块区间淡出高亮状态。
#[derive(Clone, Copy, Debug)]
pub(crate) struct BlockSettle {
    pub doc_id: u64,
    pub block_start: usize,
    pub block_end: usize,
    /// 高亮不透明度强度 `1.0 -> 0.0`（每帧乘以 `0.78`，低于 `0.03` 自动清理）。
    pub glow: f32,
}

impl BlockSettle {
    /// 推进一帧高亮缓出衰减，低于阈值 `0.03` 时返回 `false` 供调用方清理。
    pub(crate) fn step(&mut self) -> bool {
        self.glow *= 0.78;
        self.glow >= 0.03
    }
}

/// 可视窗口内单个投放单元的屏幕纵坐标快照。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct VisibleDropItemGeometry {
    pub item_ix: usize,
    pub block_start: usize,
    pub screen_top: f32,
    pub screen_bottom: f32,
}

/// 正文拖动命中测试结果：区分「取消区」与「视口内原位无变化」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BlockDropHit {
    pub target: Option<EditorBlockDropTarget>,
    pub in_cancel_zone: bool,
}

/// 内容块左侧 `48px` 槽区六点拖动手柄的相对定位与尺寸（px）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BlockHandleLayout {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

/// 落盘提交前校验拖动会话是否仍与当前文档、修订号及编辑模式匹配。
pub(crate) fn should_commit_block_drag(
    drag_doc_id: u64,
    drag_revision: u64,
    cur_doc_id: u64,
    cur_revision: u64,
    is_loading_full: bool,
    view_mode: ViewMode,
) -> bool {
    drag_doc_id == cur_doc_id
        && drag_revision == cur_revision
        && !is_loading_full
        && view_mode == ViewMode::LivePreview
}

/// 去抖基准命中纯函数：先扣除活跃双空槽偏移还原基准坐标，再用中线判定 Before/After 并规范化校验。
#[allow(clippy::too_many_arguments)]
pub(crate) fn hit_test_editor_block_drop(
    pointer_x: f32,
    pointer_y: f32,
    vp_left: f32,
    vp_right: f32,
    vp_top: f32,
    vp_bottom: f32,
    visible_items: &[VisibleDropItemGeometry],
    drop_items: &[EditorDropItem],
    gap_anim: &BlockGapAnim,
    buffer: &TextBuffer,
    is_valid: impl Fn(usize) -> bool,
) -> BlockDropHit {
    if ![pointer_x, pointer_y, vp_left, vp_right, vp_top, vp_bottom]
        .into_iter()
        .all(f32::is_finite)
        || vp_right <= vp_left
        || vp_bottom <= vp_top
    {
        return BlockDropHit {
            target: None,
            in_cancel_zone: true,
        };
    }

    if pointer_x < vp_left - BLOCK_DRAG_CANCEL_TOLERANCE
        || pointer_x > vp_right + BLOCK_DRAG_CANCEL_TOLERANCE
        || pointer_y < vp_top - BLOCK_DRAG_CANCEL_TOLERANCE
        || pointer_y > vp_bottom + BLOCK_DRAG_CANCEL_TOLERANCE
    {
        return BlockDropHit {
            target: None,
            in_cancel_zone: true,
        };
    }

    if visible_items.is_empty() || drop_items.is_empty() {
        return BlockDropHit {
            target: None,
            in_cancel_zone: false,
        };
    }

    let mut chosen: Option<(usize, bool)> = None;
    for (idx, vis) in visible_items.iter().enumerate() {
        let shift = gap_anim.height_before(vis.block_start);
        let base_top = vis.screen_top - shift;
        let base_bottom = vis.screen_bottom - shift;
        if idx == 0 && pointer_y < base_top {
            chosen = Some((vis.item_ix, false));
            break;
        }
        if pointer_y <= base_bottom {
            let mid = (base_top + base_bottom) * 0.5;
            chosen = Some((vis.item_ix, pointer_y >= mid));
            break;
        }
    }

    let (item_ix, after) =
        chosen.unwrap_or_else(|| (visible_items[visible_items.len() - 1].item_ix, true));
    let target = normalize_editor_drop_target(buffer, drop_items, item_ix, after)
        .filter(|t| is_valid(t.insert_line));

    BlockDropHit {
        target,
        in_cancel_zone: false,
    }
}

/// 计算正文块拖动接近视口顶/底热区时的单帧垂直自动滚动增量（向上为正、向下为负）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_block_drag_autoscroll_delta(
    pointer_x: f32,
    pointer_y: f32,
    vp_left: f32,
    vp_right: f32,
    vp_top: f32,
    vp_bottom: f32,
    scroll_offset_y: f32,
    max_scroll_y: f32,
) -> f32 {
    const MIN_SPEED: f32 = 4.0;
    const MAX_SPEED: f32 = 18.0;

    if ![
        pointer_x,
        pointer_y,
        vp_left,
        vp_right,
        vp_top,
        vp_bottom,
        scroll_offset_y,
        max_scroll_y,
    ]
    .into_iter()
    .all(f32::is_finite)
        || max_scroll_y <= 0.5
        || vp_right <= vp_left
        || vp_bottom <= vp_top
    {
        return 0.0;
    }

    if pointer_x < vp_left - BLOCK_DRAG_CANCEL_TOLERANCE
        || pointer_x > vp_right + BLOCK_DRAG_CANCEL_TOLERANCE
        || pointer_y < vp_top - BLOCK_DRAG_CANCEL_TOLERANCE
        || pointer_y > vp_bottom + BLOCK_DRAG_CANCEL_TOLERANCE
    {
        return 0.0;
    }

    let mid_y = (vp_top + vp_bottom) * 0.5;
    if pointer_y < vp_top + BLOCK_DRAG_AUTOSCROLL_EDGE && pointer_y < mid_y {
        if scroll_offset_y >= -0.5 {
            return 0.0;
        }
        let ratio = ((vp_top + BLOCK_DRAG_AUTOSCROLL_EDGE - pointer_y)
            / BLOCK_DRAG_AUTOSCROLL_EDGE)
            .clamp(0.0, 1.0);
        let speed = MIN_SPEED + (MAX_SPEED - MIN_SPEED) * ratio;
        speed.min(-scroll_offset_y)
    } else if pointer_y > vp_bottom - BLOCK_DRAG_AUTOSCROLL_EDGE && pointer_y >= mid_y {
        if scroll_offset_y <= -max_scroll_y + 0.5 {
            return 0.0;
        }
        let ratio = ((pointer_y - (vp_bottom - BLOCK_DRAG_AUTOSCROLL_EDGE))
            / BLOCK_DRAG_AUTOSCROLL_EDGE)
            .clamp(0.0, 1.0);
        let speed = -(MIN_SPEED + (MAX_SPEED - MIN_SPEED) * ratio);
        speed.max(-max_scroll_y - scroll_offset_y)
    } else {
        0.0
    }
}

/// 返回正文拖动悬浮条显示的类型徽标文案。
pub(crate) fn editor_drag_kind_label(kind: EditorDragKind) -> String {
    match kind {
        EditorDragKind::Heading(level) => format!("H{level}"),
        EditorDragKind::Paragraph => "段落".to_string(),
        EditorDragKind::Blockquote => "引用".to_string(),
        EditorDragKind::ListItem => "列表".to_string(),
        EditorDragKind::CodeBlock => "代码".to_string(),
        EditorDragKind::MathBlock => "公式".to_string(),
        EditorDragKind::Table => "表格".to_string(),
        EditorDragKind::ThematicBreak => "分割线".to_string(),
        EditorDragKind::ImageBlock => "图片".to_string(),
        EditorDragKind::HtmlBlock => "HTML".to_string(),
    }
}

/// 从 `TextBuffer` 安全截取首段受限长度文本，避免超大行导致多余拷贝。
fn slice_summary_prefix(buffer: &TextBuffer, range: &std::ops::Range<usize>) -> String {
    let end = range.end.min(
        range
            .start
            .saturating_add(BLOCK_DRAG_SUMMARY_SLICE_MAX_BYTES),
    );
    if range.start >= end {
        String::new()
    } else {
        buffer.slice_string(range.start..end)
    }
}

/// 剥离首行残余的 Markdown 装饰前缀（如 `#`、`>`、`- `、`* `、`+ `、`1. `、`[ ] `）。
fn strip_leading_markdown_markers(raw: &str) -> &str {
    let mut s = raw.trim_start();
    loop {
        if let Some(after_hash) = s.strip_prefix('#') {
            let trimmed_hashes = after_hash.trim_start_matches('#');
            if trimmed_hashes.is_empty() || trimmed_hashes.starts_with(char::is_whitespace) {
                s = trimmed_hashes.trim_start();
                continue;
            }
        }
        if let Some(after_quote) = s.strip_prefix('>') {
            s = after_quote.trim_start();
            continue;
        }
        if let Some(rest) = s
            .strip_prefix("- ")
            .or_else(|| s.strip_prefix("* "))
            .or_else(|| s.strip_prefix("+ "))
        {
            s = rest.trim_start();
            continue;
        }
        if let Some(rest) = s.strip_prefix('-')
            && (rest.is_empty() || rest.starts_with(char::is_whitespace))
        {
            s = rest.trim_start();
            continue;
        }
        if let Some(rest) = s
            .strip_prefix("[ ] ")
            .or_else(|| s.strip_prefix("[x] "))
            .or_else(|| s.strip_prefix("[X] "))
        {
            s = rest.trim_start();
            continue;
        }
        // 剥离有序列表前缀 `1. ` / `1) `
        let digit_len = s.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digit_len > 0 {
            let after_digits = &s[digit_len..];
            if let Some(rest) = after_digits
                .strip_prefix(". ")
                .or_else(|| after_digits.strip_prefix(") "))
            {
                s = rest.trim_start();
                continue;
            }
        }
        break;
    }
    s
}

/// 按 UTF-8 字符安全截断至最多 `max_chars` 个字符（超出时末位附带 `…`）。
fn truncate_summary_chars(raw: &str, max_chars: usize) -> String {
    let first_line = raw.lines().next().unwrap_or("").trim();
    if first_line.is_empty() || max_chars == 0 {
        return String::new();
    }
    let mut cut_at_minus_one = 0usize;
    for (count, (byte_ix, _)) in first_line.char_indices().enumerate() {
        if count == max_chars.saturating_sub(1) {
            cut_at_minus_one = byte_ix;
        }
        if count == max_chars {
            let mut out = first_line[..cut_at_minus_one].to_string();
            out.push('…');
            return out;
        }
    }
    first_line.to_string()
}

/// 提取内容块用于拖动悬浮条展示的首行摘要（去掉首行 Markdown 装饰符并安全截断至 28 字符）。
pub(crate) fn extract_block_drag_summary(buffer: &TextBuffer, block: &MarkdownBlock) -> String {
    match &block.kind {
        BlockKind::Heading { text, .. } => truncate_summary_chars(
            strip_leading_markdown_markers(text),
            BLOCK_DRAG_SUMMARY_MAX_CHARS,
        ),
        BlockKind::Paragraph { content_range } => {
            let raw = slice_summary_prefix(buffer, content_range);
            truncate_summary_chars(&raw, BLOCK_DRAG_SUMMARY_MAX_CHARS)
        }
        BlockKind::Blockquote { content_range, .. } | BlockKind::ListItem { content_range, .. } => {
            let raw = slice_summary_prefix(buffer, content_range);
            truncate_summary_chars(
                strip_leading_markdown_markers(&raw),
                BLOCK_DRAG_SUMMARY_MAX_CHARS,
            )
        }
        BlockKind::Callout { kind, title, .. } => {
            let label = title.as_deref().unwrap_or_else(|| kind.default_title());
            truncate_summary_chars(label, BLOCK_DRAG_SUMMARY_MAX_CHARS)
        }
        BlockKind::CodeBlock { lang, .. } => {
            let lang_name = lang
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("纯文本");
            truncate_summary_chars(lang_name, BLOCK_DRAG_SUMMARY_MAX_CHARS)
        }
        BlockKind::Table { model, .. } => truncate_summary_chars(
            &format!("{} 行 × {} 列", model.rows.len() + 1, model.col_count()),
            BLOCK_DRAG_SUMMARY_MAX_CHARS,
        ),
        BlockKind::MathBlock { content_range, .. } => {
            let expr = slice_summary_prefix(buffer, content_range);
            let first = expr
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("$$ ... $$");
            truncate_summary_chars(first, BLOCK_DRAG_SUMMARY_MAX_CHARS)
        }
        BlockKind::ImageBlock { alt, url, .. } => {
            let label = if !alt.trim().is_empty() {
                alt.trim()
            } else if url
                .trim()
                .as_bytes()
                .get(..5)
                .is_some_and(|b| b.eq_ignore_ascii_case(b"data:"))
            {
                "Base64 图片"
            } else if !url.trim().is_empty() {
                url.trim()
            } else {
                "图片"
            };
            truncate_summary_chars(label, BLOCK_DRAG_SUMMARY_MAX_CHARS)
        }
        BlockKind::LinkDef { display_label, .. } => {
            truncate_summary_chars(&format!("[{display_label}]"), BLOCK_DRAG_SUMMARY_MAX_CHARS)
        }
        BlockKind::FootnoteDef { display_label, .. } => {
            truncate_summary_chars(&format!("[^{display_label}]"), BLOCK_DRAG_SUMMARY_MAX_CHARS)
        }
        BlockKind::HtmlBlock { raw } => {
            let first = raw
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("HTML");
            truncate_summary_chars(first, BLOCK_DRAG_SUMMARY_MAX_CHARS)
        }
        BlockKind::ThematicBreak => "分割线".to_string(),
        BlockKind::Toc => "目录 [TOC]".to_string(),
        BlockKind::Frontmatter { .. } | BlockKind::BlankLine => String::new(),
    }
}

/// 计算不同内容块左侧 `⋮⋮` 拖动手柄的定位与尺寸，确保避开 `Hx` 徽标与 `tbl-row-grip`。
pub(crate) fn block_handle_layout(
    block: &MarkdownBlock,
    base_sz: f32,
    line_height: f32,
) -> BlockHandleLayout {
    match &block.kind {
        BlockKind::Heading { level, .. } => {
            let scale = match level {
                1 => 2.00,
                2 => 1.50,
                3 => 1.25,
                4 => 1.08,
                5 => 1.00,
                _ => 0.94,
            };
            let top_pad_px = match level {
                1 => 18.0,
                2 => 14.0,
                _ => 10.0,
            };
            let top = top_pad_px + ((base_sz * scale * line_height) - 18.0).max(0.0) * 0.5;
            BlockHandleLayout {
                left: -46.0,
                top,
                width: 14.0,
                height: 18.0,
            }
        }
        BlockKind::Table { .. } => BlockHandleLayout {
            left: -38.0,
            top: 10.0,
            width: 18.0,
            height: 20.0,
        },
        BlockKind::CodeBlock { .. }
        | BlockKind::MathBlock { .. }
        | BlockKind::HtmlBlock { .. }
        | BlockKind::ImageBlock { .. }
        | BlockKind::Callout { .. }
        | BlockKind::Toc => BlockHandleLayout {
            left: -34.0,
            top: 10.0,
            width: 18.0,
            height: 20.0,
        },
        BlockKind::Paragraph { .. }
        | BlockKind::Blockquote { .. }
        | BlockKind::ListItem { .. }
        | BlockKind::LinkDef { .. }
        | BlockKind::FootnoteDef { .. }
        | BlockKind::ThematicBreak
        | BlockKind::Frontmatter { .. }
        | BlockKind::BlankLine => BlockHandleLayout {
            left: -34.0,
            top: ((base_sz * line_height) - 20.0).max(0.0) * 0.5 + 2.0,
            width: 18.0,
            height: 20.0,
        },
    }
}

/// 构造内容块左侧 2×3 精巧六点拖动手柄图标。
pub(crate) fn build_block_grip_dots(dot_color: Hsla) -> Div {
    let mut dots = div().flex().flex_col().gap(px(2.0)).items_center();
    for _ in 0..3 {
        dots = dots.child(
            div()
                .flex()
                .flex_row()
                .gap(px(2.0))
                .child(div().w(px(2.0)).h(px(2.0)).rounded(px(1.0)).bg(dot_color))
                .child(div().w(px(2.0)).h(px(2.0)).rounded(px(1.0)).bg(dot_color)),
        );
    }
    dots
}

/// 渲染挤压让位腾出的落位空槽（居中对齐正文栏宽 `max_w`）。
pub(crate) fn render_block_drag_gap_slot(
    max_w: f32,
    height: f32,
    is_opening: bool,
    colors: &ThemeColors,
) -> AnyElement {
    let h = height.max(0.0);
    let inner_w = max_w.max(160.0);
    let accent = colors.accent.gpui();
    let accent_soft = colors.accent_soft.gpui();

    let inner = if is_opening && h >= 12.0 {
        div()
            .w(px(inner_w))
            .flex_shrink_0()
            .h_full()
            .py(px(2.0))
            .child(
                div()
                    .w_full()
                    .h_full()
                    .overflow_hidden()
                    .rounded(px(6.0))
                    .bg(accent_soft.opacity(0.72))
                    .border_1()
                    .border_color(accent.opacity(0.75))
                    .px_2p5()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(3.0))
                            .h(px((h - 14.0).clamp(8.0, 16.0)))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(accent),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(accent)
                            .child("落在此处"),
                    ),
            )
            .into_any_element()
    } else {
        // `closing` 空槽及超窄过渡态保持纯净透明平滑留白，防止视觉闪烁。
        div()
            .w(px(inner_w))
            .flex_shrink_0()
            .h_full()
            .into_any_element()
    };

    div()
        .w_full()
        .px(px(48.0))
        .h(px(h))
        .flex_shrink_0()
        .overflow_hidden()
        .flex()
        .flex_row()
        .justify_center()
        .child(inner)
        .into_any_element()
}

/// 渲染跟随指针的顶层阴影悬浮预览条（`deferred(...).with_priority(2)`，不拦截鼠标事件）。
pub(crate) fn render_block_drag_ghost(
    drag: &BlockDrag,
    in_cancel_zone: bool,
    viewport: Size<Pixels>,
    colors: &ThemeColors,
) -> AnyElement {
    let vp_w = f32::from(viewport.width);
    let vp_h = f32::from(viewport.height);
    let extra_badge_w = if drag.source.unit_count > 1 {
        46.0
    } else {
        0.0
    };
    let est_w =
        (168.0 + (drag.summary.chars().count() as f32) * 8.5 + extra_badge_w).clamp(240.0, 360.0);
    let bar_w = est_w.min((vp_w - 16.0).max(240.0));
    let bar_h = 32.0;
    let max_x = (vp_w - bar_w - 8.0).max(8.0);
    let max_y = (vp_h - bar_h - 8.0).max(8.0);
    let gx = (f32::from(drag.pointer.x) + 14.0).clamp(8.0, max_x);
    let gy = (f32::from(drag.pointer.y) - bar_h * 0.5).clamp(8.0, max_y);

    let drag_shadow = vec![BoxShadow {
        color: hsla(0.0, 0.0, 0.0, 0.18),
        offset: point(px(0.0), px(5.0)),
        blur_radius: px(16.0),
        spread_radius: px(0.0),
    }];

    let kind_label = editor_drag_kind_label(drag.source.lead_kind);
    let (badge_text, badge_bg, badge_fg, badge_border) = if in_cancel_zone {
        (
            "松手取消",
            colors.border_subtle.gpui(),
            colors.text_muted.gpui(),
            colors.border.gpui(),
        )
    } else if drag.target.is_some() {
        (
            "落在此处",
            colors.accent.gpui(),
            colors.editor_bg.gpui(),
            colors.accent.gpui(),
        )
    } else {
        (
            "原位",
            colors.border_subtle.gpui(),
            colors.text_muted.gpui(),
            colors.border.gpui(),
        )
    };

    let accent = colors.accent.gpui();
    let accent_soft = colors.accent_soft.gpui();
    let muted = colors.text_muted.gpui();

    deferred(
        div()
            .absolute()
            .left(px(gx))
            .top(px(gy))
            .w(px(bar_w))
            .h(px(bar_h))
            .px_2()
            .rounded(px(6.0))
            .bg(colors.popup_bg.gpui())
            .border_1()
            .border_color(if in_cancel_zone {
                colors.border.gpui()
            } else {
                accent
            })
            .when(in_cancel_zone, |d| d.opacity(0.76))
            .shadow(drag_shadow)
            .flex()
            .flex_row()
            .items_center()
            .gap_1p5()
            .text_xs()
            .text_color(colors.text_primary.gpui())
            .child(
                div()
                    .w(px(3.0))
                    .h(px(14.0))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(if in_cancel_zone { muted } else { accent }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px_1()
                    .rounded(px(3.0))
                    .bg(if in_cancel_zone {
                        colors.border_subtle.gpui()
                    } else {
                        accent_soft
                    })
                    .text_color(if in_cancel_zone { muted } else { accent })
                    .font_weight(FontWeight::MEDIUM)
                    .child(kind_label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(drag.summary.clone()),
            )
            .when(drag.source.unit_count > 1, |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .px_1()
                        .rounded(px(3.0))
                        .bg(colors.border_subtle.gpui())
                        .text_color(muted)
                        .child(format!("+{} 块", drag.source.unit_count - 1)),
                )
            })
            .child(
                div()
                    .flex_shrink_0()
                    .px_1()
                    .rounded(px(3.0))
                    .bg(badge_bg)
                    .border_1()
                    .border_color(badge_border)
                    .text_color(badge_fg)
                    .font_weight(FontWeight::MEDIUM)
                    .child(badge_text),
            ),
    )
    .with_priority(2)
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeroview_core::{
        Document, Selection, build_editor_drop_items, preview_editor_block_move,
        resolve_editor_drag_source,
    };

    #[test]
    fn gap_anim_conserves_total_height_across_transitions_and_converges() {
        let mut anim = BlockGapAnim::default();
        assert_eq!(anim.opening, None);
        assert_eq!(anim.closing, None);
        assert_eq!(anim.height_before(5), 0.0);
        assert_eq!(anim.slots_at(3), (None, None));

        // 首次设置目标锚点 3
        assert!(anim.set_target(Some(3)));
        assert!(!anim.set_target(Some(3)));
        assert!(anim.step());
        let (_, open_h) = anim.slots_at(3);
        assert!(open_h.is_some_and(|h| h > 0.0 && h < BLOCK_DROP_SLOT_HEIGHT));
        assert!((anim.height_before(3) - open_h.unwrap()).abs() < 1e-4);
        assert_eq!(anim.height_before(2), 0.0);

        // 从 3 切换至 7：立即与逐帧过渡中严格满足 opening_h + closing_h == BLOCK_DROP_SLOT_HEIGHT
        assert!(anim.set_target(Some(7)));
        let (c3, o7) = (anim.slots_at(3).0.unwrap(), anim.slots_at(7).1.unwrap());
        assert!((c3 + o7 - BLOCK_DROP_SLOT_HEIGHT).abs() < 1e-3);

        // 在过渡中途切回 3（触发 opening / closing 互换）
        assert!(anim.step());
        assert!(anim.set_target(Some(3)));
        let (c7, o3) = (anim.slots_at(7).0.unwrap(), anim.slots_at(3).1.unwrap());
        assert!((c7 + o3 - BLOCK_DROP_SLOT_HEIGHT).abs() < 1e-3);

        // 步进至收敛
        let mut frames = 0usize;
        while anim.step() {
            frames += 1;
            assert!(frames < 64, "gap anim should converge in bounded frames");
            if let (Some((_, oh)), Some((_, ch))) = (anim.opening, anim.closing) {
                assert!(
                    (oh + ch - BLOCK_DROP_SLOT_HEIGHT).abs() < 1e-3,
                    "height conservation violated: oh={oh}, ch={ch}"
                );
            }
        }
        assert_eq!(anim.opening, Some((3, BLOCK_DROP_SLOT_HEIGHT)));
        assert_eq!(anim.closing, None);
        assert_eq!(anim.slots_at(3), (None, Some(BLOCK_DROP_SLOT_HEIGHT)));

        // 切入取消区：opening 移入 closing 并逐步收敛至双 None
        assert!(anim.set_target(None));
        assert!(!anim.set_target(None));
        assert_eq!(anim.opening, None);
        assert_eq!(anim.closing, Some((3, BLOCK_DROP_SLOT_HEIGHT)));

        // 从取消区半途切回同一锚点 3：平滑继承残余高度而不是重开双槽
        assert!(anim.step());
        let residual_c3 = anim.slots_at(3).0.unwrap();
        assert!(anim.set_target(Some(3)));
        assert_eq!(anim.closing, None);
        assert_eq!(anim.opening, Some((3, residual_c3)));

        // 再进取消区后迅速切到不同锚点 9：依然严格保持 opening_h + closing_h == BLOCK_DROP_SLOT_HEIGHT
        assert!(anim.set_target(None));
        assert!(anim.step());
        assert!(anim.set_target(Some(9)));
        let (c3_new, o9_new) = (anim.slots_at(3).0.unwrap(), anim.slots_at(9).1.unwrap());
        assert!((c3_new + o9_new - BLOCK_DROP_SLOT_HEIGHT).abs() < 1e-3);

        // 切入取消区并运行至双 None 完全收敛
        assert!(anim.set_target(None));
        let mut close_frames = 0usize;
        while anim.step() {
            close_frames += 1;
            assert!(
                close_frames < 64,
                "closing anim should converge in bounded frames"
            );
        }
        assert_eq!(anim.opening, None);
        assert_eq!(anim.closing, None);
        assert_eq!(anim.height_before(10), 0.0);
    }

    #[test]
    fn hit_test_debias_strips_active_gap_and_distinguishes_cancel_vs_noop() {
        let src = "\
---
title: test
---

段落一

段落二

段落三
";
        let doc = Document::new(1, src, None);
        let drop_items = build_editor_drop_items(&doc.blocks, 0);
        // 3 个可投放段落
        assert_eq!(drop_items.len(), 3);
        let source = resolve_editor_drag_source(
            &doc.buffer,
            &doc.blocks,
            drop_items[0].block_range.start,
            &Selection::collapsed(0),
        )
        .unwrap();
        let is_valid = |ins: usize| {
            preview_editor_block_move(&doc.buffer, &doc.blocks, source.line_range.clone(), ins)
        };

        // 无空槽时的基准屏幕位置：item 0 (100..150), item 1 (160..210), item 2 (220..270)
        let base_geom = [
            VisibleDropItemGeometry {
                item_ix: 0,
                block_start: drop_items[0].block_range.start,
                screen_top: 100.0,
                screen_bottom: 150.0,
            },
            VisibleDropItemGeometry {
                item_ix: 1,
                block_start: drop_items[1].block_range.start,
                screen_top: 160.0,
                screen_bottom: 210.0,
            },
            VisibleDropItemGeometry {
                item_ix: 2,
                block_start: drop_items[2].block_range.start,
                screen_top: 220.0,
                screen_bottom: 270.0,
            },
        ];

        // 1. 取消区校验（横向/纵向超过 48px 容差）
        let cancel_left = hit_test_editor_block_drop(
            51.0,
            230.0,
            100.0,
            700.0,
            50.0,
            500.0,
            &base_geom,
            &drop_items,
            &BlockGapAnim::default(),
            &doc.buffer,
            is_valid,
        );
        assert_eq!(
            cancel_left,
            BlockDropHit {
                target: None,
                in_cancel_zone: true,
            }
        );

        let cancel_bottom = hit_test_editor_block_drop(
            300.0,
            549.0,
            100.0,
            700.0,
            50.0,
            500.0,
            &base_geom,
            &drop_items,
            &BlockGapAnim::default(),
            &doc.buffer,
            is_valid,
        );
        assert_eq!(
            cancel_bottom,
            BlockDropHit {
                target: None,
                in_cancel_zone: true,
            }
        );

        // 2. 原位 no-op（在视口内指向 item 0 本身或紧邻其后的 item 1 上半部 -> 与源邻接无变化）
        let noop_hit = hit_test_editor_block_drop(
            300.0,
            170.0,
            100.0,
            700.0,
            50.0,
            500.0,
            &base_geom,
            &drop_items,
            &BlockGapAnim::default(),
            &doc.buffer,
            is_valid,
        );
        assert_eq!(
            noop_hit,
            BlockDropHit {
                target: None,
                in_cancel_zone: false,
            }
        );

        // 3. item 1 下半部 (After(1)) 与 item 2 上半部 (Before(2)) 规范化为同一个 target
        let hit_after_1 = hit_test_editor_block_drop(
            300.0,
            195.0,
            100.0,
            700.0,
            50.0,
            500.0,
            &base_geom,
            &drop_items,
            &BlockGapAnim::default(),
            &doc.buffer,
            is_valid,
        );
        let hit_before_2 = hit_test_editor_block_drop(
            300.0,
            230.0,
            100.0,
            700.0,
            50.0,
            500.0,
            &base_geom,
            &drop_items,
            &BlockGapAnim::default(),
            &doc.buffer,
            is_valid,
        );
        assert!(!hit_after_1.in_cancel_zone);
        assert!(hit_after_1.target.is_some());
        assert_eq!(hit_after_1, hit_before_2);
        let expected_target = hit_before_2.target.unwrap();

        // 4. 在 item 2 之前打开双空槽后，模拟屏幕下推偏移：扣除活跃双空槽高度后指针位置不变仍稳定命中同一 target
        let gap_anim = BlockGapAnim {
            opening: Some((drop_items[2].block_range.start, 22.0)),
            closing: Some((drop_items[1].block_range.start, 12.0)),
        };
        let shifted_geom: Vec<VisibleDropItemGeometry> = base_geom
            .iter()
            .map(|g| {
                let shift = gap_anim.height_before(g.block_start);
                VisibleDropItemGeometry {
                    screen_top: g.screen_top + shift,
                    screen_bottom: g.screen_bottom + shift,
                    ..*g
                }
            })
            .collect();
        let stabilized = hit_test_editor_block_drop(
            300.0,
            230.0,
            100.0,
            700.0,
            50.0,
            500.0,
            &shifted_geom,
            &drop_items,
            &gap_anim,
            &doc.buffer,
            is_valid,
        );
        assert_eq!(
            stabilized,
            BlockDropHit {
                target: Some(expected_target),
                in_cancel_zone: false,
            }
        );

        // 5. 高于首项（Frontmatter 区域指针）或低于末项时稳定收敛至合法首/末边界
        let is_valid_from_last = |ins: usize| {
            preview_editor_block_move(
                &doc.buffer,
                &doc.blocks,
                drop_items[2].line_range.clone(),
                ins,
            )
        };
        let above_first = hit_test_editor_block_drop(
            300.0,
            60.0,
            100.0,
            700.0,
            50.0,
            500.0,
            &base_geom,
            &drop_items,
            &BlockGapAnim::default(),
            &doc.buffer,
            is_valid_from_last,
        );
        assert!(!above_first.in_cancel_zone);
        assert_eq!(
            above_first.target,
            Some(EditorBlockDropTarget {
                insert_line: drop_items[0].line_range.start,
                gap_before_block: drop_items[0].block_range.start,
            })
        );
        assert!(
            above_first.target.unwrap().insert_line
                >= zeroview_core::frontmatter_end_line(&doc.blocks)
        );

        let below_last = hit_test_editor_block_drop(
            300.0,
            400.0,
            100.0,
            700.0,
            50.0,
            500.0,
            &base_geom,
            &drop_items,
            &BlockGapAnim::default(),
            &doc.buffer,
            is_valid,
        );
        assert!(!below_last.in_cancel_zone);
        assert_eq!(
            below_last.target.unwrap().gap_before_block,
            drop_items[2].block_range.end
        );
    }

    #[test]
    fn autoscroll_delta_scales_in_hot_zones_and_stops_at_limits_or_cancel_zone() {
        assert_eq!(BLOCK_DRAG_ACTIVATE_DISTANCE, 4.0);
        assert_eq!(BLOCK_DROP_SLOT_HEIGHT, 34.0);
        assert_eq!(BLOCK_DRAG_AUTOSCROLL_EDGE, 44.0);

        let (vp_l, vp_r, vp_t, vp_b) = (100.0, 700.0, 50.0, 550.0);

        // 视口安全中部 -> 0.0
        assert_eq!(
            compute_block_drag_autoscroll_delta(
                300.0, 300.0, vp_l, vp_r, vp_t, vp_b, -200.0, 500.0
            ),
            0.0
        );

        // 顶部热区：边界刚进入 (50+44=94) 为 0，热区中点 (50+22=72) 为 11.0，顶缘 (50) 为 18.0
        let top_mid =
            compute_block_drag_autoscroll_delta(300.0, 72.0, vp_l, vp_r, vp_t, vp_b, -200.0, 500.0);
        assert!((top_mid - 11.0).abs() < 1e-3, "got {top_mid}");
        let top_max =
            compute_block_drag_autoscroll_delta(300.0, 50.0, vp_l, vp_r, vp_t, vp_b, -200.0, 500.0);
        assert!((top_max - 18.0).abs() < 1e-3, "got {top_max}");

        // 底部热区：底缘中点 (550-22=528) 为 -11.0，底缘 (550) 为 -18.0
        let bot_mid = compute_block_drag_autoscroll_delta(
            300.0, 528.0, vp_l, vp_r, vp_t, vp_b, -200.0, 500.0,
        );
        assert!((bot_mid + 11.0).abs() < 1e-3, "got {bot_mid}");
        let bot_max = compute_block_drag_autoscroll_delta(
            300.0, 550.0, vp_l, vp_r, vp_t, vp_b, -200.0, 500.0,
        );
        assert!((bot_max + 18.0).abs() < 1e-3, "got {bot_max}");

        // 触达滚动上下限时停滚；临近上限时钳位
        assert_eq!(
            compute_block_drag_autoscroll_delta(300.0, 50.0, vp_l, vp_r, vp_t, vp_b, 0.0, 500.0),
            0.0
        );
        assert_eq!(
            compute_block_drag_autoscroll_delta(
                300.0, 550.0, vp_l, vp_r, vp_t, vp_b, -500.0, 500.0
            ),
            0.0
        );
        let top_clamped =
            compute_block_drag_autoscroll_delta(300.0, 50.0, vp_l, vp_r, vp_t, vp_b, -5.0, 500.0);
        assert!((top_clamped - 5.0).abs() < 1e-3, "got {top_clamped}");

        // 横向或纵向超出取消容差（±48px）立即停滚
        assert_eq!(
            compute_block_drag_autoscroll_delta(51.0, 72.0, vp_l, vp_r, vp_t, vp_b, -200.0, 500.0),
            0.0
        );
        assert_eq!(
            compute_block_drag_autoscroll_delta(300.0, 1.0, vp_l, vp_r, vp_t, vp_b, -200.0, 500.0),
            0.0
        );
        assert_eq!(
            compute_block_drag_autoscroll_delta(
                300.0, 599.0, vp_l, vp_r, vp_t, vp_b, -200.0, 500.0
            ),
            0.0
        );
    }

    #[test]
    fn should_commit_guard_and_summary_utf8_truncation() {
        assert!(should_commit_block_drag(
            1,
            10,
            1,
            10,
            false,
            ViewMode::LivePreview
        ));
        assert!(!should_commit_block_drag(
            1,
            10,
            2,
            10,
            false,
            ViewMode::LivePreview
        ));
        assert!(!should_commit_block_drag(
            1,
            10,
            1,
            11,
            false,
            ViewMode::LivePreview
        ));
        assert!(!should_commit_block_drag(
            1,
            10,
            1,
            10,
            true,
            ViewMode::LivePreview
        ));
        assert!(!should_commit_block_drag(
            1,
            10,
            1,
            10,
            false,
            ViewMode::Source
        ));

        assert_eq!(editor_drag_kind_label(EditorDragKind::Heading(2)), "H2");
        assert_eq!(editor_drag_kind_label(EditorDragKind::Paragraph), "段落");
        assert_eq!(editor_drag_kind_label(EditorDragKind::Blockquote), "引用");
        assert_eq!(editor_drag_kind_label(EditorDragKind::ListItem), "列表");
        assert_eq!(editor_drag_kind_label(EditorDragKind::CodeBlock), "代码");
        assert_eq!(editor_drag_kind_label(EditorDragKind::MathBlock), "公式");
        assert_eq!(editor_drag_kind_label(EditorDragKind::Table), "表格");
        assert_eq!(
            editor_drag_kind_label(EditorDragKind::ThematicBreak),
            "分割线"
        );
        assert_eq!(editor_drag_kind_label(EditorDragKind::ImageBlock), "图片");
        assert_eq!(editor_drag_kind_label(EditorDragKind::HtmlBlock), "HTML");

        let src = "\
## 这是一段包含中文与Emoji🚀✨🔥的超级长的标题用来验证二十八个字符UTF8安全截断能力

> > 嵌套引用内容首行

- [x] 任务列表项文本

```rust
fn main() {}
```

```
plain block
```

$$
E = mc^2
$$

![架构示意图](assets/arch.png)

<div>自定义HTML</div>

| 姓名 | 角色 |
| --- | --- |
| Alice | Dev |
| Bob | QA |

---
";
        let doc = Document::new(7, src, None);
        let heading = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Heading { .. }))
            .unwrap();
        let h_sum = extract_block_drag_summary(&doc.buffer, heading);
        assert!(!h_sum.starts_with('#'));
        assert_eq!(h_sum.chars().count(), 28);
        assert!(h_sum.ends_with('…'));
        assert!(h_sum.starts_with("这是一段包含中文与Emoji🚀✨🔥"));

        let quote = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Blockquote { .. }))
            .unwrap();
        assert_eq!(
            extract_block_drag_summary(&doc.buffer, quote),
            "嵌套引用内容首行"
        );

        let list_item = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::ListItem { .. }))
            .unwrap();
        assert_eq!(
            extract_block_drag_summary(&doc.buffer, list_item),
            "任务列表项文本"
        );

        let mut codes = doc
            .blocks
            .iter()
            .filter(|b| matches!(b.kind, BlockKind::CodeBlock { .. }));
        let rust_code = codes.next().unwrap();
        let plain_code = codes.next().unwrap();
        assert_eq!(extract_block_drag_summary(&doc.buffer, rust_code), "rust");
        assert_eq!(
            extract_block_drag_summary(&doc.buffer, plain_code),
            "纯文本"
        );

        let math = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::MathBlock { .. }))
            .unwrap();
        assert_eq!(extract_block_drag_summary(&doc.buffer, math), "E = mc^2");

        let img = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::ImageBlock { .. }))
            .unwrap();
        assert_eq!(extract_block_drag_summary(&doc.buffer, img), "架构示意图");

        let html = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::HtmlBlock { .. }))
            .unwrap();
        assert_eq!(
            extract_block_drag_summary(&doc.buffer, html),
            "<div>自定义HTML</div>"
        );

        let table = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Table { .. }))
            .unwrap();
        assert_eq!(
            extract_block_drag_summary(&doc.buffer, table),
            "3 行 × 2 列"
        );

        let hr = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::ThematicBreak))
            .unwrap();
        assert_eq!(extract_block_drag_summary(&doc.buffer, hr), "分割线");

        // BlockSettle 淡出收敛验证
        let mut settle = BlockSettle {
            doc_id: 7,
            block_start: 0,
            block_end: 2,
            glow: 1.0,
        };
        let mut settle_frames = 0usize;
        while settle.step() {
            settle_frames += 1;
            assert!(settle_frames < 32);
        }
        assert!(settle.glow < 0.03);
    }

    #[test]
    fn block_handle_layout_avoids_heading_badge_and_table_row_grip() {
        let src = "\
# H1 Title

## H2 Title

| A | B |
|---|---|
| 1 | 2 |

```rust
let x = 1;
```

普通段落
";
        let doc = Document::new(1, src, None);
        let base_sz = 16.0;
        let line_height = 1.65;

        let h1 = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Heading { level: 1, .. }))
            .unwrap();
        let h1_lay = block_handle_layout(h1, base_sz, line_height);
        assert_eq!(h1_lay.left, -46.0);
        assert_eq!(h1_lay.width, 14.0);
        assert_eq!(h1_lay.height, 18.0);
        assert!(h1_lay.left >= -48.0);
        // 右缘 -32.0 严格位于 Hx 徽标 (-30.0) 左侧
        assert!(h1_lay.left + h1_lay.width <= -30.0);
        let expected_h1_top = 18.0 + ((base_sz * 2.0 * line_height) - 18.0).max(0.0) * 0.5;
        assert!((h1_lay.top - expected_h1_top).abs() < 1e-4);

        let h2 = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Heading { level: 2, .. }))
            .unwrap();
        let h2_lay = block_handle_layout(h2, base_sz, line_height);
        let expected_h2_top = 14.0 + ((base_sz * 1.5 * line_height) - 18.0).max(0.0) * 0.5;
        assert!((h2_lay.top - expected_h2_top).abs() < 1e-4);

        let table = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Table { .. }))
            .unwrap();
        let tbl_lay = block_handle_layout(table, base_sz, line_height);
        assert_eq!(tbl_lay.left, -38.0);
        assert_eq!(tbl_lay.width, 18.0);
        assert_eq!(tbl_lay.height, 20.0);
        assert_eq!(tbl_lay.top, 10.0);
        // 右缘 -20.0 严格避让 tbl-row-grip [-17.0, -1.0]
        assert!(tbl_lay.left + tbl_lay.width <= -17.0);

        let code = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::CodeBlock { .. }))
            .unwrap();
        let code_lay = block_handle_layout(code, base_sz, line_height);
        assert_eq!(
            code_lay,
            BlockHandleLayout {
                left: -34.0,
                top: 10.0,
                width: 18.0,
                height: 20.0,
            }
        );

        let para = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Paragraph { .. }))
            .unwrap();
        let para_lay = block_handle_layout(para, base_sz, line_height);
        let expected_para_top = ((base_sz * line_height) - 20.0).max(0.0) * 0.5 + 2.0;
        assert_eq!(para_lay.left, -34.0);
        assert_eq!(para_lay.width, 18.0);
        assert_eq!(para_lay.height, 20.0);
        assert!(para_lay.left + para_lay.width <= -16.0);
        assert!((para_lay.top - expected_para_top).abs() < 1e-4);
    }

    #[test]
    fn gpui_drag_overlays_and_grip_dots_construct_without_panic() {
        let colors = &zeroview_theme::builtin_themes()[0].colors;
        let _dots = build_block_grip_dots(colors.text_muted.gpui());
        let _open_large = render_block_drag_gap_slot(720.0, 34.0, true, colors);
        let _open_small = render_block_drag_gap_slot(720.0, 8.0, true, colors);
        let _closing = render_block_drag_gap_slot(720.0, 14.0, false, colors);

        let doc = Document::new(1, "第一段\n\n第二段\n", None);
        let drop_items = build_editor_drop_items(&doc.blocks, 0);
        let mut source = resolve_editor_drag_source(
            &doc.buffer,
            &doc.blocks,
            drop_items[0].block_range.start,
            &Selection::collapsed(0),
        )
        .unwrap();
        source.unit_count = 3;
        let mut drag = BlockDrag {
            doc_id: 1,
            edit_revision: 0,
            source,
            drop_items: drop_items.clone(),
            summary: "第一段摘要".to_string(),
            press: point(px(120.0), px(100.0)),
            pointer: point(px(140.0), px(180.0)),
            activated: true,
            target: Some(EditorBlockDropTarget {
                insert_line: drop_items[1].line_range.start,
                gap_before_block: drop_items[1].block_range.start,
            }),
            gap_anim: BlockGapAnim::default(),
        };
        let vp = gpui::size(px(1200.0), px(800.0));
        let _ghost_drop = render_block_drag_ghost(&drag, false, vp, colors);
        drag.target = None;
        let _ghost_noop = render_block_drag_ghost(&drag, false, vp, colors);
        let _ghost_cancel = render_block_drag_ghost(&drag, true, vp, colors);
    }

    #[test]
    fn paragraph_summary_preserves_numbered_text_emoticon_negative_and_long_utf8() {
        // 1. 直接验证 BlockKind::Paragraph 不误剥离 `"2026. 年度总结"` 与 `">_<"`
        for sample in ["2026. 年度总结", ">_<", "-100", "[ ] 非任务段落"] {
            let buf = TextBuffer::from_text(sample);
            let block = MarkdownBlock {
                id: 0,
                line_range: 0..1,
                range: 0..sample.len(),
                kind: BlockKind::Paragraph {
                    content_range: 0..sample.len(),
                },
            };
            assert_eq!(
                extract_block_drag_summary(&buf, &block),
                sample,
                "Paragraph 不应剥离 `{sample}` 的首字符"
            );
        }

        // 2. 通过 Document::new 验证真实解析出的 Paragraph（含缩进 >_<、超长数字序号、-100 及 >512B 中文截断）
        let long_cn = format!("a{}", "汉".repeat(200)); // 1 + 600 = 601 字节，512B 边界落在中文多字节字符内部
        let src = format!("-100\n\n    >_<\n\n1234567890. 年度总结\n\n{long_cn}\n");
        let doc = Document::new(9, &src, None);
        let para_summaries: Vec<String> = doc
            .blocks
            .iter()
            .filter(|b| matches!(b.kind, BlockKind::Paragraph { .. }))
            .map(|b| extract_block_drag_summary(&doc.buffer, b))
            .collect();
        assert_eq!(para_summaries.len(), 4);
        assert_eq!(para_summaries[0], "-100");
        assert_eq!(para_summaries[1], ">_<");
        assert_eq!(para_summaries[2], "1234567890. 年度总结");
        assert_eq!(para_summaries[3].chars().count(), 28);
        assert!(para_summaries[3].ends_with('…'));
        assert!(para_summaries[3].starts_with("a汉"));
    }

    #[test]
    fn hit_test_autoscroll_and_ghost_handle_nan_empty_slices_and_narrow_viewports() {
        let doc = Document::new(1, "第一段\n\n第二段\n", None);
        let drop_items = build_editor_drop_items(&doc.blocks, 0);
        let geom = [VisibleDropItemGeometry {
            item_ix: 0,
            block_start: drop_items[0].block_range.start,
            screen_top: 100.0,
            screen_bottom: 150.0,
        }];

        // 1. NaN / Inf 坐标安全拦截
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(
                hit_test_editor_block_drop(
                    bad,
                    120.0,
                    100.0,
                    700.0,
                    50.0,
                    500.0,
                    &geom,
                    &drop_items,
                    &BlockGapAnim::default(),
                    &doc.buffer,
                    |_| true,
                ),
                BlockDropHit {
                    target: None,
                    in_cancel_zone: true,
                }
            );
            assert_eq!(
                hit_test_editor_block_drop(
                    200.0,
                    bad,
                    100.0,
                    700.0,
                    50.0,
                    500.0,
                    &geom,
                    &drop_items,
                    &BlockGapAnim::default(),
                    &doc.buffer,
                    |_| true,
                ),
                BlockDropHit {
                    target: None,
                    in_cancel_zone: true,
                }
            );
            assert_eq!(
                compute_block_drag_autoscroll_delta(
                    bad, 70.0, 100.0, 700.0, 50.0, 500.0, -50.0, 200.0
                ),
                0.0
            );
            assert_eq!(
                compute_block_drag_autoscroll_delta(
                    200.0, bad, 100.0, 700.0, 50.0, 500.0, -50.0, 200.0
                ),
                0.0
            );
        }

        // 2. 空切片（空 visible_items / 空 drop_items）不越界 panic 且视为视口内无目标
        assert_eq!(
            hit_test_editor_block_drop(
                200.0,
                120.0,
                100.0,
                700.0,
                50.0,
                500.0,
                &[],
                &drop_items,
                &BlockGapAnim::default(),
                &doc.buffer,
                |_| true,
            ),
            BlockDropHit {
                target: None,
                in_cancel_zone: false,
            }
        );
        assert_eq!(
            hit_test_editor_block_drop(
                200.0,
                120.0,
                100.0,
                700.0,
                50.0,
                500.0,
                &geom,
                &[],
                &BlockGapAnim::default(),
                &doc.buffer,
                |_| true,
            ),
            BlockDropHit {
                target: None,
                in_cancel_zone: false,
            }
        );

        // 3. 窄视口（高度 < 88px，上下热区重叠）按中线正确切换滚向；超窄视口绘制悬浮条不 panic
        let narrow_top = compute_block_drag_autoscroll_delta(
            200.0, 20.0, 100.0, 170.0, 0.0, 60.0, -100.0, 200.0,
        );
        assert!(narrow_top > 0.0);
        let narrow_bot = compute_block_drag_autoscroll_delta(
            200.0, 40.0, 100.0, 170.0, 0.0, 60.0, -100.0, 200.0,
        );
        assert!(narrow_bot < 0.0);

        let colors = &zeroview_theme::builtin_themes()[0].colors;
        let source = resolve_editor_drag_source(
            &doc.buffer,
            &doc.blocks,
            drop_items[0].block_range.start,
            &Selection::collapsed(0),
        )
        .unwrap();
        let drag = BlockDrag {
            doc_id: 1,
            edit_revision: 0,
            source,
            drop_items,
            summary: "窄视口摘要".to_string(),
            press: point(px(10.0), px(10.0)),
            pointer: point(px(20.0), px(20.0)),
            activated: true,
            target: None,
            gap_anim: BlockGapAnim::default(),
        };
        let _narrow_ghost =
            render_block_drag_ghost(&drag, false, gpui::size(px(64.0), px(40.0)), colors);
    }
}
