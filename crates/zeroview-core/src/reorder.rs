use crate::buffer::{Selection, TextBuffer};
use crate::markdown::{BlockKind, MarkdownBlock};
use crate::outline::OutlineItem;
use std::ops::Range;

/// 大纲章节拖动投放位置（以目标大纲项在 `Document::outline` 中的下标为准）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutlineDropPosition {
    /// 插在目标标题之前，并将源根标题对齐为目标同级。
    Before(usize),
    /// 插在目标完整子树之后，并将源根标题对齐为目标同级。
    After(usize),
    /// 嵌套为目标的末位子章节（源根级别设为 `min(target.level + 1, 6)`）。
    Inside(usize),
}

/// 拖动悬停期的轻量预览结果（不构造完整替换字符串，供每帧鼠标移动时快速校验与渲染指示）。
/// 仅当投放合法且确实产生位置或层级变化时返回 `Some`，其余非法落点或 no-op 一律返回 `None`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutlineMovePreview {
    /// 源子树覆盖的大纲下标范围 `src_idx..src_outline_end`。
    pub src_outline_end: usize,
    /// 搬移后源根标题的新级别（`1..=6`）。
    pub new_root_level: u8,
    /// 源子树每个标题需要叠加的层级差（`new_root_level - src_level`）。
    pub level_delta: i8,
}

/// 通用行区间原子搬移计划（供大纲章节重排与后续正文内容块重排共同复用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineRangeMovePlan {
    /// 本次原子编辑覆盖的最小文档字节跨度（单次 `replace_range_with_selection` 目标区间）。
    pub replace_byte_range: Range<usize>,
    /// 替换写入的新文本（已完成空行分隔规范化与可选的内容变换）。
    pub replacement: String,
    /// 搬移完成后源内容在新文档中的起始字节偏移。
    pub new_moved_start_byte: usize,
    /// 搬移完成后源内容在新文档中的结束字节偏移（独占）。
    pub new_moved_end_byte: usize,
}

/// 正文语义内容块的展示分类标签（用于悬浮条徽标，不依赖 UI 层）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorDragKind {
    Heading(u8),
    Paragraph,
    Blockquote,
    ListItem,
    CodeBlock,
    MathBlock,
    Table,
    ThematicBreak,
    ImageBlock,
    HtmlBlock,
}

/// 单个可拖动的正文语义内容块单元。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorDragUnit {
    /// 覆盖的 `Document::blocks` 连续下标范围（半开）。
    pub block_range: Range<usize>,
    /// 覆盖的逻辑行范围（半开，不含单元之后独立的分隔空行）。
    pub line_range: Range<usize>,
    /// 代表性块分类。
    pub kind: EditorDragKind,
    /// 若起始块为 `BlockKind::ListItem`，记录其缩进层级；否则为 `None`。
    pub list_indent: Option<usize>,
}

/// 解析后的正文拖动源（单语义块或跨块选区扩展后的连续语义块范围）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorDragSource {
    /// 源覆盖的 `Document::blocks` 连续下标范围（半开，可能包含内部夹杂的空行块）。
    pub block_range: Range<usize>,
    /// 源覆盖的逻辑行范围（半开，首尾均已剥离外部空行）。
    pub line_range: Range<usize>,
    /// 参与搬移的顶层语义单元数量（`>= 1`，`> 1` 时用于悬浮条展示 `+N 块`）。
    pub unit_count: usize,
    /// 是否由非空选区扩展而来（提交后保留整段搬移后的选区）。
    pub from_selection: bool,
    /// 首个语义块的展示分类。
    pub lead_kind: EditorDragKind,
    /// 若为单个 `ListItem` 拖动，记录其缩进层级以允许同级/上层列表内投放；其余为 `None`（按顶层 `0` 保护列表子树）。
    pub single_list_indent: Option<usize>,
}

/// 可用于命中判定与边界划分的非重叠正文投放单元。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorDropItem {
    pub block_range: Range<usize>,
    pub line_range: Range<usize>,
}

/// 正文拖动合法投放边界（同时携带逻辑插入行与虚拟列表空槽锚点）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditorBlockDropTarget {
    /// 传给 `plan_move_line_range` 的逻辑行插入边界（始终为非空内容行起点或 `content_line_count`）。
    pub insert_line: usize,
    /// 渲染层落位空槽插入在 `Document::blocks` 的哪一个块下标之前（`0..=blocks.len()`）。
    pub gap_before_block: usize,
}

/// `Document::move_editor_block_range` 成功执行后的结果摘要。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditorBlockMoveOutcome {
    /// 搬移后源正文在新文档中的起始字节偏移。
    pub new_start_byte: usize,
    /// 搬移后源正文在新文档中的结束字节偏移（独占）。
    pub new_end_byte: usize,
    /// 搬移后源正文在新 `Document::blocks` 中的连续块下标范围（用于松手高亮）。
    pub new_block_start: usize,
    pub new_block_end: usize,
}

/// 大纲章节完整搬移计划（含底层行区间计划及大纲下标置换信息）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineSectionMovePlan {
    pub line_plan: LineRangeMovePlan,
    pub src_outline_range: Range<usize>,
    /// 在原大纲坐标系中的插入大纲下标（用于无损重映射 `outline_collapsed`）。
    pub insert_outline_idx: usize,
    pub new_root_level: u8,
    /// 若为 `Inside(target_idx)`，记录原 `target_idx`，搬移后自动展开该目标父级。
    pub auto_expand_old_target_idx: Option<usize>,
}

/// `Document::move_outline_section` 成功执行后的结果摘要。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutlineMoveOutcome {
    /// 被搬移章节根标题在新文档中的起始字节偏移。
    pub new_heading_byte_offset: usize,
    /// 被搬移章节根标题在新 `Document::outline` 中的下标。
    pub new_outline_idx: usize,
    /// 搬移后源根标题的新级别（`1..=6`）。
    pub new_root_level: u8,
}

/// 文档末尾是否带 `\n`。
fn has_trailing_newline(buffer: &TextBuffer) -> bool {
    let len = buffer.len_bytes();
    len > 0 && buffer.is_char_boundary(len - 1) && buffer.slice_string((len - 1)..len) == "\n"
}

/// 去除 `ropey` 末尾 `\n` 产生的空哨兵行后，文档实际包含的内容行数。
fn content_line_count(buffer: &TextBuffer) -> usize {
    let lines = buffer.len_lines();
    if has_trailing_newline(buffer) {
        lines.saturating_sub(1)
    } else {
        lines
    }
}

/// 不含文档末尾最后一个 `\n` 的正文结束字节偏移。
fn content_end_byte(buffer: &TextBuffer) -> usize {
    let len = buffer.len_bytes();
    if has_trailing_newline(buffer) {
        len.saturating_sub(1)
    } else {
        len
    }
}

/// 返回第 `line` 行起始字节偏移；当 `line >= content_line_count` 时返回 `content_end_byte`。
fn content_line_start_byte(buffer: &TextBuffer, line: usize, n: usize) -> usize {
    if line >= n {
        content_end_byte(buffer)
    } else {
        buffer.line_to_byte(line)
    }
}

/// 返回覆盖 `[start_line, end_line)` 的纯正文切片字节范围（不含最后一行末尾 `\n`）。
fn lines_content_byte_range(
    buffer: &TextBuffer,
    start_line: usize,
    end_line: usize,
) -> Range<usize> {
    debug_assert!(start_line < end_line);
    let start = buffer.line_to_byte(start_line);
    let end = buffer.line_byte_range(end_line - 1).end;
    start..end
}

/// 计算 `outline[idx]` 覆盖的完整子树大纲下标独占终点（直到下一个 `level <= outline[idx].level` 或末尾）。
pub fn outline_subtree_end(outline: &[OutlineItem], idx: usize) -> usize {
    let Some(root) = outline.get(idx) else {
        return idx;
    };
    let mut end = idx + 1;
    while let Some(item) = outline.get(end) {
        if item.level <= root.level {
            break;
        }
        end += 1;
    }
    end
}

/// 判断大纲项是否允许作为拖动源：仅标准单行 Markdown `BlockKind::Heading` 可拖动，HTML 块内标题不可拖动。
pub fn is_outline_item_draggable(
    blocks: &[MarkdownBlock],
    outline: &[OutlineItem],
    idx: usize,
) -> bool {
    let Some(item) = outline.get(idx) else {
        return false;
    };
    let Some(block) = blocks.get(item.block_index) else {
        return false;
    };
    matches!(block.kind, BlockKind::Heading { .. })
        && block.line_range.start == item.line
        && block.line_range.end == item.line + 1
}

/// 块边界不分裂守卫：校验行号 `line` 不严格落入任何多行 `MarkdownBlock` 内部。
pub fn is_block_aligned_line(blocks: &[MarkdownBlock], line: usize) -> bool {
    let ix = blocks.partition_point(|b| b.line_range.end <= line);
    match blocks.get(ix) {
        Some(block) => !(block.line_range.start < line && line < block.line_range.end),
        None => true,
    }
}

/// 计算搬移大纲子树 `src_range` 到旧坐标系位置 `insert_idx` 后，旧大纲下标 `old_idx` 对应的新下标。
pub fn permute_outline_index(old_idx: usize, src_range: Range<usize>, insert_idx: usize) -> usize {
    let m = src_range.end.saturating_sub(src_range.start);
    if m == 0 {
        return old_idx;
    }
    if insert_idx <= src_range.start {
        if old_idx < insert_idx {
            old_idx
        } else if old_idx < src_range.start {
            old_idx + m
        } else if old_idx < src_range.end {
            insert_idx + (old_idx - src_range.start)
        } else {
            old_idx
        }
    } else if insert_idx >= src_range.end {
        if old_idx < src_range.start {
            old_idx
        } else if old_idx < src_range.end {
            insert_idx - m + (old_idx - src_range.start)
        } else if old_idx < insert_idx {
            old_idx - m
        } else {
            old_idx
        }
    } else {
        old_idx
    }
}

/// 在 `[start_line, end_line)` 末尾逆向剥离连续的 `BlockKind::BlankLine`，返回剥离后的独占行终点。
fn trim_trailing_blank_lines(
    blocks: &[MarkdownBlock],
    start_line: usize,
    end_line: usize,
) -> usize {
    let mut cur = end_line;
    let mut ix = blocks.partition_point(|b| b.line_range.start < cur);
    while ix > 0 && cur > start_line {
        ix -= 1;
        let block = &blocks[ix];
        if block.line_range.end > cur || block.line_range.start < start_line {
            break;
        }
        if matches!(block.kind, BlockKind::BlankLine) && block.line_range.end == cur {
            cur = block.line_range.start;
        } else {
            break;
        }
    }
    cur
}

/// 从 `start_line` 起向后跳过连续的 `BlockKind::BlankLine`（不超过 `limit_line`），返回首个非空行号。
fn skip_leading_blank_lines(
    blocks: &[MarkdownBlock],
    start_line: usize,
    limit_line: usize,
) -> usize {
    let mut cur = start_line.min(limit_line);
    let mut ix = blocks.partition_point(|b| b.line_range.end <= cur);
    while let Some(block) = blocks.get(ix) {
        if block.line_range.start >= limit_line {
            break;
        }
        if matches!(block.kind, BlockKind::BlankLine) && block.line_range.start == cur {
            cur = block.line_range.end.min(limit_line);
            ix += 1;
        } else {
            break;
        }
    }
    cur
}

/// 规划通用块对齐行区间的原子搬移（供大纲章节重排与正文内容块重排共同复用）。
///
/// 要求传入的 `TextBuffer` 已按 LF（`\n`）归一化行尾（与 `Document` 的标准不变量一致）。
pub fn plan_move_line_range(
    buffer: &TextBuffer,
    blocks: &[MarkdownBlock],
    src_line_range: Range<usize>,
    insert_line: usize,
    transformed_src_core: Option<&str>,
) -> Option<LineRangeMovePlan> {
    let n = content_line_count(buffer);
    let src_start = src_line_range.start;
    let src_end = src_line_range.end;
    if n == 0 || src_start >= src_end || src_end > n || insert_line > n {
        return None;
    }
    if !is_block_aligned_line(blocks, src_start)
        || !is_block_aligned_line(blocks, src_end)
        || !is_block_aligned_line(blocks, insert_line)
    {
        return None;
    }

    let core_end = trim_trailing_blank_lines(blocks, src_start, src_end);
    if core_end <= src_start {
        return None;
    }

    let orig_core_range = lines_content_byte_range(buffer, src_start, core_end);
    let orig_core = buffer.slice_string(orig_core_range.clone());
    let moved_core = transformed_src_core.unwrap_or(orig_core.as_str());

    let make_in_place = || -> Option<LineRangeMovePlan> {
        if moved_core == orig_core {
            None
        } else {
            let new_moved_start_byte = orig_core_range.start;
            Some(LineRangeMovePlan {
                replace_byte_range: orig_core_range.clone(),
                replacement: moved_core.to_string(),
                new_moved_start_byte,
                new_moved_end_byte: new_moved_start_byte + moved_core.len(),
            })
        }
    };

    if insert_line < src_start {
        // 向上搬移
        let middle_core_end = trim_trailing_blank_lines(blocks, insert_line, src_start);
        if middle_core_end <= insert_line {
            return make_in_place();
        }
        let middle_trailing_blanks = src_start - middle_core_end;
        let after_src_non_blank = skip_leading_blank_lines(blocks, core_end, n);
        let src_trailing_blanks = after_src_non_blank - core_end;
        let src_at_eof = after_src_non_blank >= n;

        let sep = if src_trailing_blanks > 0 || middle_trailing_blanks > 0 {
            "\n\n"
        } else {
            "\n"
        };
        let middle_core = buffer.slice_string(lines_content_byte_range(
            buffer,
            insert_line,
            middle_core_end,
        ));
        let span_start = content_line_start_byte(buffer, insert_line, n);
        let (span_end, replacement) = if src_at_eof {
            (
                content_end_byte(buffer),
                format!("{moved_core}{sep}{middle_core}"),
            )
        } else {
            (
                content_line_start_byte(buffer, after_src_non_blank, n),
                format!("{moved_core}{sep}{middle_core}{sep}"),
            )
        };
        Some(LineRangeMovePlan {
            replace_byte_range: span_start..span_end,
            replacement,
            new_moved_start_byte: span_start,
            new_moved_end_byte: span_start + moved_core.len(),
        })
    } else if insert_line >= core_end {
        // 向下搬移（若中间不存在非空行则自动回退为原地变换）
        let middle_start = skip_leading_blank_lines(blocks, core_end, insert_line);
        let src_trailing_blanks = middle_start - core_end;
        let middle_core_end = trim_trailing_blank_lines(blocks, middle_start, insert_line);
        if middle_start >= middle_core_end {
            return make_in_place();
        }
        let middle_trailing_blanks = insert_line - middle_core_end;
        let after_insert_non_blank = skip_leading_blank_lines(blocks, insert_line, n);
        let insert_at_eof = after_insert_non_blank >= n;

        let sep = if src_trailing_blanks > 0 || middle_trailing_blanks > 0 {
            "\n\n"
        } else {
            "\n"
        };
        let middle_core = buffer.slice_string(lines_content_byte_range(
            buffer,
            middle_start,
            middle_core_end,
        ));
        let span_start = content_line_start_byte(buffer, src_start, n);
        let new_moved_start_byte = span_start + middle_core.len() + sep.len();
        let (span_end, replacement) = if insert_at_eof {
            (
                content_end_byte(buffer),
                format!("{middle_core}{sep}{moved_core}"),
            )
        } else {
            (
                content_line_start_byte(buffer, insert_line, n),
                format!("{middle_core}{sep}{moved_core}{sep}"),
            )
        };
        Some(LineRangeMovePlan {
            replace_byte_range: span_start..span_end,
            replacement,
            new_moved_start_byte,
            new_moved_end_byte: new_moved_start_byte + moved_core.len(),
        })
    } else {
        make_in_place()
    }
}

/// 将大纲下标转换为物理边界行号：
/// 若 `outline[idx]` 为所属块的首个标题，对齐至其块起始行（兼容 `<div align="center"><h1>...</h1></div>`）；
/// 若同一多行 HTML 块内有多个标题且落点指向后续标题，返回该标签所在行并交由 `is_block_aligned_line` 拦截。
fn section_boundary_line(
    blocks: &[MarkdownBlock],
    outline: &[OutlineItem],
    idx: usize,
    n: usize,
) -> usize {
    let Some(item) = outline.get(idx) else {
        return n;
    };
    let is_first_in_block = idx == 0 || outline[idx - 1].block_index != item.block_index;
    if is_first_in_block && let Some(block) = blocks.get(item.block_index) {
        block.line_range.start.min(n)
    } else {
        item.line.min(n)
    }
}

struct ResolvedOutlineMove {
    src_end_idx: usize,
    src_line_range: Range<usize>,
    insert_outline_idx: usize,
    insert_line: usize,
    new_root_level: u8,
    level_delta: i8,
    auto_expand_old_target_idx: Option<usize>,
}

fn resolve_outline_move(
    buffer: &TextBuffer,
    blocks: &[MarkdownBlock],
    outline: &[OutlineItem],
    src_idx: usize,
    drop: OutlineDropPosition,
) -> Option<ResolvedOutlineMove> {
    if !is_outline_item_draggable(blocks, outline, src_idx) {
        return None;
    }
    let src_item = &outline[src_idx];
    let src_end_idx = outline_subtree_end(outline, src_idx);
    let target_idx = match drop {
        OutlineDropPosition::Before(t)
        | OutlineDropPosition::After(t)
        | OutlineDropPosition::Inside(t) => t,
    };
    let target_item = outline.get(target_idx)?;
    if (src_idx..src_end_idx).contains(&target_idx) {
        return None;
    }

    let (insert_outline_idx, new_root_level, auto_expand_old_target_idx) = match drop {
        OutlineDropPosition::Before(t) => (t, target_item.level, None),
        OutlineDropPosition::After(t) => (outline_subtree_end(outline, t), target_item.level, None),
        OutlineDropPosition::Inside(t) => {
            if target_item.level >= 6 {
                return None;
            }
            (
                outline_subtree_end(outline, t),
                (target_item.level + 1).min(6),
                Some(t),
            )
        }
    };

    let n = content_line_count(buffer);
    let src_start_line = src_item.line;
    let src_end_line = section_boundary_line(blocks, outline, src_end_idx, n);
    let insert_line = section_boundary_line(blocks, outline, insert_outline_idx, n);

    if src_start_line >= src_end_line || src_end_line > n || insert_line > n {
        return None;
    }
    if !is_block_aligned_line(blocks, src_start_line)
        || !is_block_aligned_line(blocks, src_end_line)
        || !is_block_aligned_line(blocks, insert_line)
    {
        return None;
    }

    let level_delta = (new_root_level as i8) - (src_item.level as i8);
    Some(ResolvedOutlineMove {
        src_end_idx,
        src_line_range: src_start_line..src_end_line,
        insert_outline_idx,
        insert_line,
        new_root_level,
        level_delta,
        auto_expand_old_target_idx,
    })
}

/// 仅针对源正文区段内已解析为 `BlockKind::Heading` 的块重写行首 `#` 前缀（绝不修改代码块内注释）。
fn rewrite_heading_levels_in_slice(
    buffer: &TextBuffer,
    blocks: &[MarkdownBlock],
    src_start_line: usize,
    core_end_line: usize,
    level_delta: i8,
) -> Option<String> {
    let base_range = lines_content_byte_range(buffer, src_start_line, core_end_line);
    let raw = buffer.slice_string(base_range.clone());
    if level_delta == 0 {
        return Some(raw);
    }

    let first_block = blocks.partition_point(|b| b.line_range.end <= src_start_line);
    let mut out = String::with_capacity(raw.len() + 16);
    let mut cursor = 0usize;

    for block in &blocks[first_block..] {
        if block.line_range.start >= core_end_line {
            break;
        }
        let BlockKind::Heading {
            level,
            marker_range,
            ..
        } = &block.kind
        else {
            continue;
        };
        if marker_range.start < base_range.start || marker_range.end > base_range.end {
            return None;
        }
        let rel_start = marker_range.start - base_range.start;
        let rel_end = marker_range.end - base_range.start;
        if rel_start < cursor
            || rel_end > raw.len()
            || !raw.is_char_boundary(rel_start)
            || !raw.is_char_boundary(rel_end)
        {
            return None;
        }
        out.push_str(&raw[cursor..rel_start]);
        let next_level = ((*level as isize) + (level_delta as isize)).clamp(1, 6) as usize;
        for _ in 0..next_level {
            out.push('#');
        }
        out.push(' ');
        cursor = rel_end;
    }

    out.push_str(&raw[cursor..]);
    Some(out)
}

/// 判断将 `[src_start, core_end)` 搬移至 `insert_line` 是否会越过至少一行非空中间内容。
fn line_move_changes_position(
    blocks: &[MarkdownBlock],
    src_start: usize,
    core_end: usize,
    insert_line: usize,
) -> bool {
    if insert_line < src_start {
        trim_trailing_blank_lines(blocks, insert_line, src_start) > insert_line
    } else if insert_line >= core_end {
        let mid_start = skip_leading_blank_lines(blocks, core_end, insert_line);
        let mid_end = trim_trailing_blank_lines(blocks, mid_start, insert_line);
        mid_start < mid_end
    } else {
        false
    }
}

/// 拖动悬停期的轻量预览：零字符串拷贝校验合法性与有效性，返回预期新级别。
pub fn preview_outline_section_move(
    buffer: &TextBuffer,
    blocks: &[MarkdownBlock],
    outline: &[OutlineItem],
    src_idx: usize,
    drop: OutlineDropPosition,
) -> Option<OutlineMovePreview> {
    let resolved = resolve_outline_move(buffer, blocks, outline, src_idx, drop)?;
    let core_end = trim_trailing_blank_lines(
        blocks,
        resolved.src_line_range.start,
        resolved.src_line_range.end,
    );
    if core_end <= resolved.src_line_range.start {
        return None;
    }

    let moves_position = line_move_changes_position(
        blocks,
        resolved.src_line_range.start,
        core_end,
        resolved.insert_line,
    );

    if !moves_position && resolved.level_delta == 0 {
        return None;
    }

    Some(OutlineMovePreview {
        src_outline_end: resolved.src_end_idx,
        new_root_level: resolved.new_root_level,
        level_delta: resolved.level_delta,
    })
}

/// 构造大纲章节完整搬移计划（含子树 `#` 级别重写、最小字节跨度替换及大纲下标置换参数）。
pub fn plan_outline_section_move(
    buffer: &TextBuffer,
    blocks: &[MarkdownBlock],
    outline: &[OutlineItem],
    src_idx: usize,
    drop: OutlineDropPosition,
) -> Option<OutlineSectionMovePlan> {
    let resolved = resolve_outline_move(buffer, blocks, outline, src_idx, drop)?;
    let core_end = trim_trailing_blank_lines(
        blocks,
        resolved.src_line_range.start,
        resolved.src_line_range.end,
    );
    if core_end <= resolved.src_line_range.start {
        return None;
    }

    let rewritten = if resolved.level_delta != 0 {
        Some(rewrite_heading_levels_in_slice(
            buffer,
            blocks,
            resolved.src_line_range.start,
            core_end,
            resolved.level_delta,
        )?)
    } else {
        None
    };

    let line_plan = plan_move_line_range(
        buffer,
        blocks,
        resolved.src_line_range,
        resolved.insert_line,
        rewritten.as_deref(),
    )?;

    Some(OutlineSectionMovePlan {
        line_plan,
        src_outline_range: src_idx..resolved.src_end_idx,
        insert_outline_idx: resolved.insert_outline_idx,
        new_root_level: resolved.new_root_level,
        auto_expand_old_target_idx: resolved.auto_expand_old_target_idx,
    })
}

/// 返回文首 YAML `Frontmatter` 结束后的首个正文逻辑行号（若无 `Frontmatter` 则返回 `0`）。
pub fn frontmatter_end_line(blocks: &[MarkdownBlock]) -> usize {
    match blocks.first() {
        Some(block) if matches!(block.kind, BlockKind::Frontmatter { .. }) => block.line_range.end,
        _ => 0,
    }
}

/// 将底层 `BlockKind` 映射为正文块拖动分类；不可拖动的 `Frontmatter` 与 `BlankLine` 返回 `None`。
fn block_drag_kind(kind: &BlockKind) -> Option<EditorDragKind> {
    match kind {
        BlockKind::Frontmatter { .. } | BlockKind::BlankLine => None,
        BlockKind::Heading { level, .. } => Some(EditorDragKind::Heading(*level)),
        BlockKind::Paragraph { .. } => Some(EditorDragKind::Paragraph),
        BlockKind::Blockquote { .. } | BlockKind::Callout { .. } => {
            Some(EditorDragKind::Blockquote)
        }
        BlockKind::ListItem { .. } => Some(EditorDragKind::ListItem),
        BlockKind::CodeBlock { .. } => Some(EditorDragKind::CodeBlock),
        BlockKind::MathBlock { .. } => Some(EditorDragKind::MathBlock),
        BlockKind::Table { .. } => Some(EditorDragKind::Table),
        BlockKind::ThematicBreak | BlockKind::Toc => Some(EditorDragKind::ThematicBreak),
        BlockKind::ImageBlock { .. } => Some(EditorDragKind::ImageBlock),
        BlockKind::LinkDef { .. } | BlockKind::FootnoteDef { .. } => {
            Some(EditorDragKind::Paragraph)
        }
        BlockKind::HtmlBlock { .. } => Some(EditorDragKind::HtmlBlock),
    }
}

/// 向前后扫描同属连续同类行（如连续 `Paragraph` 或连续 `Blockquote`）的块下标半开区间。
fn contiguous_kind_range(
    blocks: &[MarkdownBlock],
    ix: usize,
    is_same: fn(&BlockKind) -> bool,
) -> Range<usize> {
    let mut start = ix;
    while start > 0 && is_same(&blocks[start - 1].kind) {
        start -= 1;
    }
    let mut end = ix + 1;
    while end < blocks.len() && is_same(&blocks[end].kind) {
        end += 1;
    }
    start..end
}

/// 从 `root_ix` 开始向下吸收所有 `indent > min_child_indent` 的连续子列表项。
///
/// 遇到 `BlankLine` 时向前窥探下一条非空块，仅当该非空块仍是 `ListItem` 且 `indent > min_child_indent`
/// 时才连同内部空行一并纳入，绝不吞入列表之后的外部分隔或尾部空行。
fn list_subtree_end_block(
    blocks: &[MarkdownBlock],
    root_ix: usize,
    min_child_indent: usize,
) -> usize {
    let mut end = root_ix + 1;
    while end < blocks.len() {
        match &blocks[end].kind {
            BlockKind::ListItem { indent, .. } if *indent > min_child_indent => {
                end += 1;
            }
            BlockKind::BlankLine => {
                let mut probe = end + 1;
                while probe < blocks.len() && matches!(blocks[probe].kind, BlockKind::BlankLine) {
                    probe += 1;
                }
                if let Some(next_block) = blocks.get(probe)
                    && matches!(
                        next_block.kind,
                        BlockKind::ListItem { indent, .. } if indent > min_child_indent
                    )
                {
                    end = probe + 1;
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
    end
}

/// 反查 `blocks[block_ix]` 所属的完整可拖动正文语义单元；不可拖动或越界返回 `None`。
pub fn editor_drag_unit_at_block(
    blocks: &[MarkdownBlock],
    block_ix: usize,
) -> Option<EditorDragUnit> {
    let block = blocks.get(block_ix)?;
    let kind = block_drag_kind(&block.kind)?;
    let (block_range, list_indent) = match &block.kind {
        BlockKind::Paragraph { .. } => (
            contiguous_kind_range(blocks, block_ix, |k| {
                matches!(k, BlockKind::Paragraph { .. })
            }),
            None,
        ),
        BlockKind::Blockquote { .. } => (
            contiguous_kind_range(blocks, block_ix, |k| {
                matches!(k, BlockKind::Blockquote { .. })
            }),
            None,
        ),
        BlockKind::ListItem { indent, .. } => {
            let end = list_subtree_end_block(blocks, block_ix, *indent);
            (block_ix..end, Some(*indent))
        }
        _ => (block_ix..(block_ix + 1), None),
    };
    let line_range =
        blocks[block_range.start].line_range.start..blocks[block_range.end - 1].line_range.end;
    Some(EditorDragUnit {
        block_range,
        line_range,
        kind,
        list_indent,
    })
}

/// 解析被抓取块的实际拖动源：若当前非空选区覆盖该语义单元，则自动扩展为选区触及的完整连续语义块集合并裁掉 `Frontmatter`。
pub fn resolve_editor_drag_source(
    buffer: &TextBuffer,
    blocks: &[MarkdownBlock],
    block_ix: usize,
    selection: &Selection,
) -> Option<EditorDragSource> {
    let base = editor_drag_unit_at_block(blocks, block_ix)?;
    let single_source = || EditorDragSource {
        block_range: base.block_range.clone(),
        line_range: base.line_range.clone(),
        unit_count: 1,
        from_selection: false,
        lead_kind: base.kind,
        single_list_indent: base.list_indent,
    };

    if selection.is_collapsed() {
        return Some(single_source());
    }
    let sel_range = buffer.clamp_range_to_char_boundary(selection.range());
    if sel_range.is_empty() {
        return Some(single_source());
    }

    let sel_start_line = buffer.byte_to_line(sel_range.start);
    let raw_end_line = buffer.byte_to_line(sel_range.end);
    // 选区末端恰停在下一行行首 0 列时（包含上一行末尾 `\n`），不误吞下一行
    let sel_end_line =
        if sel_range.end > sel_range.start && sel_range.end == buffer.line_to_byte(raw_end_line) {
            raw_end_line.saturating_sub(1)
        } else {
            raw_end_line
        };

    if !(base.line_range.start <= sel_end_line && base.line_range.end > sel_start_line) {
        return Some(single_source());
    }

    let mut union_start = base.block_range.start;
    let mut union_end = base.block_range.end;
    let first_candidate = blocks.partition_point(|b| b.line_range.end <= sel_start_line);
    for (ix, block) in blocks.iter().enumerate().skip(first_candidate) {
        if block.line_range.start > sel_end_line {
            break;
        }
        let Some(unit) = editor_drag_unit_at_block(blocks, ix) else {
            continue;
        };
        union_start = union_start.min(unit.block_range.start);
        union_end = union_end.max(unit.block_range.end);
    }

    if (union_start..union_end) == base.block_range {
        return Some(single_source());
    }

    let mut unit_count = 0usize;
    let mut cursor = union_start;
    while cursor < union_end {
        if let Some(unit) = editor_drag_unit_at_block(blocks, cursor) {
            unit_count += 1;
            cursor = unit.block_range.end.max(cursor + 1);
        } else {
            cursor += 1;
        }
    }

    let unit_count = unit_count.max(1);
    let single_list_indent = if unit_count == 1 {
        editor_drag_unit_at_block(blocks, union_start).and_then(|u| u.list_indent)
    } else {
        None
    };
    let lead_kind = block_drag_kind(&blocks[union_start].kind).unwrap_or(base.kind);
    let line_range = blocks[union_start].line_range.start..blocks[union_end - 1].line_range.end;
    Some(EditorDragSource {
        block_range: union_start..union_end,
        line_range,
        unit_count,
        from_selection: true,
        lead_kind,
        single_list_indent,
    })
}

/// 构建用于命中判定与落点划分的非重叠正文投放单元列表。
///
/// `max_list_split_indent == 0` 时保留顶层列表整棵子树不被拆开；拖动缩进为 `k` 的子项时允许在同级列表项之间投放。
pub fn build_editor_drop_items(
    blocks: &[MarkdownBlock],
    max_list_split_indent: usize,
) -> Vec<EditorDropItem> {
    let mut items = Vec::new();
    let mut ix = 0usize;
    while ix < blocks.len() {
        let Some(unit) = editor_drag_unit_at_block(blocks, ix) else {
            ix += 1;
            continue;
        };
        let end_ix = match &blocks[ix].kind {
            BlockKind::ListItem { indent, .. } if max_list_split_indent > *indent => {
                list_subtree_end_block(blocks, ix, max_list_split_indent)
            }
            _ => unit.block_range.end,
        };
        let line_range = blocks[ix].line_range.start..blocks[end_ix - 1].line_range.end;
        items.push(EditorDropItem {
            block_range: ix..end_ix,
            line_range,
        });
        ix = end_ix;
    }
    items
}

/// 将投放单元的 `Before` / `After` 候选位置规范化为无歧义的非空边界与虚拟列表空槽锚点。
///
/// 相邻两项的 `After(i)` 与 `Before(i + 1)` 映射到完全相同的 `EditorBlockDropTarget`，消除交界抖动。
pub fn normalize_editor_drop_target(
    buffer: &TextBuffer,
    drop_items: &[EditorDropItem],
    item_ix: usize,
    after: bool,
) -> Option<EditorBlockDropTarget> {
    let item = drop_items.get(item_ix)?;
    if !after {
        Some(EditorBlockDropTarget {
            insert_line: item.line_range.start,
            gap_before_block: item.block_range.start,
        })
    } else if let Some(next) = drop_items.get(item_ix + 1) {
        Some(EditorBlockDropTarget {
            insert_line: next.line_range.start,
            gap_before_block: next.block_range.start,
        })
    } else {
        Some(EditorBlockDropTarget {
            insert_line: content_line_count(buffer),
            gap_before_block: item.block_range.end,
        })
    }
}

/// 规范化正文内容块搬移的源行区间与目标插入行，并统一校验 Frontmatter 边界、块对齐与有效性。
///
/// 先守卫 `src_line_range` 与 `insert_line` 不侵入 `Frontmatter`，再剥离源区间前后外部空行并将落在
/// `BlankLine` 上的 `insert_line` 前进对齐到紧随其后的非空内容行起点（或文档末尾 `content_line_count`）。
pub(crate) fn normalize_editor_block_move_range(
    buffer: &TextBuffer,
    blocks: &[MarkdownBlock],
    src_line_range: Range<usize>,
    insert_line: usize,
) -> Option<(Range<usize>, usize)> {
    let n = content_line_count(buffer);
    let raw_src_start = src_line_range.start;
    let raw_src_end = src_line_range.end;
    if n == 0 || raw_src_start >= raw_src_end || raw_src_end > n || insert_line > n {
        return None;
    }
    let fm_end = frontmatter_end_line(blocks);
    if raw_src_start < fm_end || insert_line < fm_end {
        return None;
    }
    if !is_block_aligned_line(blocks, raw_src_start)
        || !is_block_aligned_line(blocks, raw_src_end)
        || !is_block_aligned_line(blocks, insert_line)
    {
        return None;
    }
    let core_end = trim_trailing_blank_lines(blocks, raw_src_start, raw_src_end);
    let src_start = skip_leading_blank_lines(blocks, raw_src_start, core_end);
    if src_start >= core_end {
        return None;
    }
    let norm_insert = skip_leading_blank_lines(blocks, insert_line, n);
    if !is_block_aligned_line(blocks, src_start)
        || !is_block_aligned_line(blocks, core_end)
        || !is_block_aligned_line(blocks, norm_insert)
    {
        return None;
    }
    if norm_insert >= src_start && norm_insert < core_end {
        return None;
    }
    if !line_move_changes_position(blocks, src_start, core_end, norm_insert) {
        return None;
    }
    Some((src_start..core_end, norm_insert))
}

/// 零字符串拷贝校验正文内容块搬移的合法性与有效性（拒绝 `Frontmatter` 上方、源内部、跨块切分及原位 no-op）。
pub fn preview_editor_block_move(
    buffer: &TextBuffer,
    blocks: &[MarkdownBlock],
    src_line_range: Range<usize>,
    insert_line: usize,
) -> bool {
    normalize_editor_block_move_range(buffer, blocks, src_line_range, insert_line).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;

    fn apply_line_plan(src: &str, plan: &LineRangeMovePlan) -> String {
        let mut out = String::new();
        out.push_str(&src[..plan.replace_byte_range.start]);
        out.push_str(&plan.replacement);
        out.push_str(&src[plan.replace_byte_range.end..]);
        out
    }

    #[test]
    fn move_line_range_preserves_blank_lines_compact_style_and_trailing_newline() {
        // 1. 空行分隔且无尾随换行：后段前移至首部
        let src = "# A\n\npara A\n\n# B\n\npara B";
        let doc = Document::new(1, src, None);
        let plan = plan_move_line_range(&doc.buffer, &doc.blocks, 4..7, 0, None).unwrap();
        let res = apply_line_plan(src, &plan);
        assert_eq!(res, "# B\n\npara B\n\n# A\n\npara A");
        assert!(res[plan.new_moved_start_byte..].starts_with("# B"));

        // 2. 空行分隔且有尾随换行：前段后移至末尾
        let src_nl = "# A\n\npara A\n\n# B\n\npara B\n";
        let doc_nl = Document::new(1, src_nl, None);
        let plan_nl = plan_move_line_range(&doc_nl.buffer, &doc_nl.blocks, 0..4, 7, None).unwrap();
        let res_nl = apply_line_plan(src_nl, &plan_nl);
        assert_eq!(res_nl, "# B\n\npara B\n\n# A\n\npara A\n");
        assert!(res_nl[plan_nl.new_moved_start_byte..].starts_with("# A"));

        // 3. 紧凑无空行文档保持紧凑
        let compact = "# A\n# B\n# C";
        let doc_c = Document::new(1, compact, None);
        let plan_c = plan_move_line_range(&doc_c.buffer, &doc_c.blocks, 2..3, 0, None).unwrap();
        assert_eq!(apply_line_plan(compact, &plan_c), "# C\n# A\n# B");

        // 4. 三段文档中段后移至末段前：不产生双空行
        let three = "# A\n\n# B\n\n# C\n";
        let doc_3 = Document::new(1, three, None);
        let plan_3 = plan_move_line_range(&doc_3.buffer, &doc_3.blocks, 0..2, 4, None).unwrap();
        assert_eq!(apply_line_plan(three, &plan_3), "# B\n\n# A\n\n# C\n");
    }

    #[test]
    fn move_line_range_rejects_splitting_multiline_code_block() {
        let src = "# A\n\n```rust\nfn main() {}\n```\n\n# B\n";
        let doc = Document::new(1, src, None);
        // 第 3 行位于代码块内部，严禁作为插入点或源边界
        assert!(!is_block_aligned_line(&doc.blocks, 3));
        assert!(plan_move_line_range(&doc.buffer, &doc.blocks, 6..7, 3, None).is_none());
    }

    #[test]
    fn outline_move_before_after_inside_rewrites_subtree_levels_and_preserves_code_comments() {
        let src = "\
---
title: ZeroView
---

导语段落

# 第一章

```python
# 代码注释绝不能被改写
print(1)
```

## 1.1 子节

### 1.1.1 孙节

# 第二章

第二章正文
";
        let doc = Document::new(1, src, None);
        assert_eq!(doc.outline.len(), 4);

        // 1. 将「第二章」(H1, idx=3) 拖入「1.1 子节」(H2, idx=1) 中间 -> 成为 H3 末位子节
        let preview = preview_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            3,
            OutlineDropPosition::Inside(1),
        )
        .unwrap();
        assert_eq!(preview.new_root_level, 3);
        assert_eq!(preview.level_delta, 2);
        let plan = plan_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            3,
            OutlineDropPosition::Inside(1),
        )
        .unwrap();
        assert_eq!(plan.auto_expand_old_target_idx, Some(1));
        let moved = apply_line_plan(src, &plan.line_plan);
        assert!(moved.starts_with("---\ntitle: ZeroView\n---\n\n导语段落\n\n# 第一章"));
        assert!(moved.contains("### 1.1.1 孙节\n\n### 第二章\n\n第二章正文\n"));

        // 2. 将「第一章」(H1, idx=0，携带代码块与子/孙标题) 拖入「第二章」(H1, idx=3) 中间 -> 整体 +1 级，代码块注释不动
        let plan_sub = plan_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            0,
            OutlineDropPosition::Inside(3),
        )
        .unwrap();
        let moved_sub = apply_line_plan(src, &plan_sub.line_plan);
        assert!(moved_sub.starts_with("---\ntitle: ZeroView\n---\n\n导语段落\n\n# 第二章"));
        assert!(moved_sub.contains("## 第一章\n\n```python\n# 代码注释绝不能被改写\nprint(1)\n```\n\n### 1.1 子节\n\n#### 1.1.1 孙节\n"));

        // 3. 将「第二章」(idx=3) 拖到「第一章」(idx=0) 之前 -> Frontmatter 与导语保持在顶部不动
        let plan_top = plan_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            3,
            OutlineDropPosition::Before(0),
        )
        .unwrap();
        let moved_top = apply_line_plan(src, &plan_top.line_plan);
        assert!(moved_top.starts_with(
            "---\ntitle: ZeroView\n---\n\n导语段落\n\n# 第二章\n\n第二章正文\n\n# 第一章"
        ));
    }

    #[test]
    fn outline_move_after_crosses_target_subtree_and_aligns_level() {
        let src = "\
# 序章

## 序章子节

# 第一章

## 1.1 子节

### 1.1.1 孙节

# 第二章
";
        let doc = Document::new(1, src, None);
        // outline: 0:# 序章, 1:## 序章子节, 2:# 第一章, 3:## 1.1 子节, 4:### 1.1.1 孙节, 5:# 第二章

        // 1. 将「## 1.1 子节」（含孙节 ### 1.1.1）向上拖至「# 序章」(idx=0) 之后：
        // 必须越过「## 序章子节」落入「# 序章」整棵子树之后，并对齐目标级别为 H1 / H2
        let plan_up = plan_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            3,
            OutlineDropPosition::After(0),
        )
        .unwrap();
        assert_eq!(plan_up.new_root_level, 1);
        let moved_up = apply_line_plan(src, &plan_up.line_plan);
        assert_eq!(
            moved_up,
            "# 序章\n\n## 序章子节\n\n# 1.1 子节\n\n## 1.1.1 孙节\n\n# 第一章\n\n# 第二章\n"
        );

        // 2. 将「## 序章子节」(idx=1) 向下拖至「# 第一章」(idx=2) 之后：
        // 必须越过「## 1.1 子节」与「### 1.1.1 孙节」整棵子树，落在「# 第二章」之前，并升级为 H1
        let plan_down = plan_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            1,
            OutlineDropPosition::After(2),
        )
        .unwrap();
        assert_eq!(plan_down.new_root_level, 1);
        let moved_down = apply_line_plan(src, &plan_down.line_plan);
        assert_eq!(
            moved_down,
            "# 序章\n\n# 第一章\n\n## 1.1 子节\n\n### 1.1.1 孙节\n\n# 序章子节\n\n# 第二章\n"
        );
    }

    #[test]
    fn outline_move_handles_in_place_level_change_h6_clamp_noop_and_self_drop() {
        // 原位仅改级 + H6 钳位 + 自拖/no-op 拦截
        let src = "# A\n\n## A1\n\n# B\n\n##### Deep\n\n###### Max\n";
        let doc = Document::new(1, src, None);
        // outline: 0:# A, 1:## A1, 2:# B, 3:##### Deep, 4:###### Max

        // 1. 紧跟 # A 子树后的 # B 拖到 # A 中间：顺序不变但 # B -> ## B，含深层子树钳位至 H6
        let plan_demote = plan_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            2,
            OutlineDropPosition::Inside(0),
        )
        .unwrap();
        let res_demote = apply_line_plan(src, &plan_demote.line_plan);
        assert!(res_demote.contains("## B\n\n###### Deep\n\n###### Max\n"));
        assert!(!res_demote.contains("#######"));

        // 2. # A 末尾的 ## A1 拖至 # B 上边缘：顺序不变但 ## A1 升级为 # A1
        let plan_promote = plan_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            1,
            OutlineDropPosition::Before(2),
        )
        .unwrap();
        let res_promote = apply_line_plan(src, &plan_promote.line_plan);
        assert_eq!(
            res_promote,
            "# A\n\n# A1\n\n# B\n\n##### Deep\n\n###### Max\n"
        );

        // 3. 拖至自身或自身子孙 -> 拒绝
        assert!(
            preview_outline_section_move(
                &doc.buffer,
                &doc.blocks,
                &doc.outline,
                0,
                OutlineDropPosition::Before(0)
            )
            .is_none()
        );
        assert!(
            preview_outline_section_move(
                &doc.buffer,
                &doc.blocks,
                &doc.outline,
                0,
                OutlineDropPosition::After(1)
            )
            .is_none()
        );
        assert!(
            preview_outline_section_move(
                &doc.buffer,
                &doc.blocks,
                &doc.outline,
                0,
                OutlineDropPosition::Inside(1)
            )
            .is_none()
        );

        // 4. 目标为 H6 的 Inside 嵌套 -> 拒绝
        assert!(
            preview_outline_section_move(
                &doc.buffer,
                &doc.blocks,
                &doc.outline,
                1,
                OutlineDropPosition::Inside(4)
            )
            .is_none()
        );

        // 5. 同级相邻原位 no-op（# A 拖到 # B 之前 / # B 拖到 # A 之后）-> 拒绝
        assert!(
            preview_outline_section_move(
                &doc.buffer,
                &doc.blocks,
                &doc.outline,
                0,
                OutlineDropPosition::Before(2)
            )
            .is_none()
        );
        assert!(
            preview_outline_section_move(
                &doc.buffer,
                &doc.blocks,
                &doc.outline,
                2,
                OutlineDropPosition::After(0)
            )
            .is_none()
        );
    }

    #[test]
    fn outline_move_guards_html_block_headings() {
        let src = "# First\n\n<div>\n<h2>HtmlA</h2>\n<h2>HtmlB</h2>\n</div>\n\n# Last\n";
        let doc = Document::new(1, src, None);
        // outline: 0:# First, 1:HtmlA, 2:HtmlB, 3:# Last
        assert!(is_outline_item_draggable(&doc.blocks, &doc.outline, 0));
        assert!(!is_outline_item_draggable(&doc.blocks, &doc.outline, 1));
        assert!(!is_outline_item_draggable(&doc.blocks, &doc.outline, 2));
        assert!(is_outline_item_draggable(&doc.blocks, &doc.outline, 3));

        // 严禁把 # Last 插到 HtmlA 与 HtmlB 之间（会腰斩 <div>...</div>）
        assert!(
            preview_outline_section_move(
                &doc.buffer,
                &doc.blocks,
                &doc.outline,
                3,
                OutlineDropPosition::Before(2),
            )
            .is_none()
        );

        // 可以把 # Last 插到整个 <div> HTML 块之前（Before(HtmlA) 自动对齐到 <div> 起始行）
        let plan = plan_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            3,
            OutlineDropPosition::Before(1),
        )
        .unwrap();
        let moved = apply_line_plan(src, &plan.line_plan);
        assert_eq!(
            moved,
            "# First\n\n## Last\n\n<div>\n<h2>HtmlA</h2>\n<h2>HtmlB</h2>\n</div>\n"
        );
    }

    #[test]
    fn permute_outline_index_maps_upward_and_downward_moves_losslessly() {
        // [0, 1, 2, 3, 4] 将 [3..5] 移到 1 之前 -> 新序 [0, 3, 4, 1, 2]
        assert_eq!(permute_outline_index(0, 3..5, 1), 0);
        assert_eq!(permute_outline_index(1, 3..5, 1), 3);
        assert_eq!(permute_outline_index(2, 3..5, 1), 4);
        assert_eq!(permute_outline_index(3, 3..5, 1), 1);
        assert_eq!(permute_outline_index(4, 3..5, 1), 2);

        // [0, 1, 2, 3, 4] 将 [0..2] 移到 4 之前 -> 新序 [2, 3, 0, 1, 4]
        assert_eq!(permute_outline_index(0, 0..2, 4), 2);
        assert_eq!(permute_outline_index(1, 0..2, 4), 3);
        assert_eq!(permute_outline_index(2, 0..2, 4), 0);
        assert_eq!(permute_outline_index(3, 0..2, 4), 1);
        assert_eq!(permute_outline_index(4, 0..2, 4), 4);
    }

    #[test]
    fn editor_drag_unit_groups_paragraphs_quotes_nested_lists_and_rejects_frontmatter_or_blank() {
        let src = "\
---
title: demo
---

# 标题一

第一段第一行
第一段第二行

> 引用第一行
> 引用第二行

- 父项 A
  - 子项 A1

  - 子项 A2
- 父项 B

```rust
let x = 1;
```

$$
x^2 + y^2 = z^2
$$

| A | B |
| --- | --- |
| 1 | 2 |

![示例图](https://example.com/a.png)

<div>
<span>HTML块</span>
</div>

---
";
        let doc = Document::new(1, src, None);
        // Frontmatter 与 BlankLine 不可拖动
        assert!(editor_drag_unit_at_block(&doc.blocks, 0).is_none());
        assert!(editor_drag_unit_at_block(&doc.blocks, doc.blocks.len()).is_none());
        assert_eq!(frontmatter_end_line(&doc.blocks), 3);
        let blank_ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, BlockKind::BlankLine))
            .unwrap();
        assert!(editor_drag_unit_at_block(&doc.blocks, blank_ix).is_none());

        // 标题为单行独立单元
        let h1_ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, BlockKind::Heading { .. }))
            .unwrap();
        let h1_unit = editor_drag_unit_at_block(&doc.blocks, h1_ix).unwrap();
        assert_eq!(h1_unit.block_range, h1_ix..(h1_ix + 1));
        assert_eq!(h1_unit.kind, EditorDragKind::Heading(1));
        assert_eq!(h1_unit.list_indent, None);

        // 连续两行普通段落合并为同一单元，点击第 2 行也反查到同一完整区间
        let p1_ix = doc
            .blocks
            .iter()
            .position(|b| doc.buffer.line_text(b.line_range.start) == "第一段第一行")
            .unwrap();
        let p_from_first = editor_drag_unit_at_block(&doc.blocks, p1_ix).unwrap();
        let p_from_second = editor_drag_unit_at_block(&doc.blocks, p1_ix + 1).unwrap();
        assert_eq!(p_from_first, p_from_second);
        assert_eq!(p_from_first.block_range, p1_ix..(p1_ix + 2));
        assert_eq!(p_from_first.kind, EditorDragKind::Paragraph);

        // 连续两行引用合并为同一单元，点击第 2 行也反查到同一完整区间
        let q1_ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, BlockKind::Blockquote { .. }))
            .unwrap();
        let q_unit = editor_drag_unit_at_block(&doc.blocks, q1_ix).unwrap();
        let q_from_second = editor_drag_unit_at_block(&doc.blocks, q1_ix + 1).unwrap();
        assert_eq!(q_unit, q_from_second);
        assert_eq!(q_unit.block_range, q1_ix..(q1_ix + 2));
        assert_eq!(q_unit.kind, EditorDragKind::Blockquote);

        // 嵌套松散列表：父项 A 吸收子项 A1、夹杂空行、子项 A2，但止步于同级父项 B
        let parent_a_ix = doc
            .blocks
            .iter()
            .position(|b| doc.buffer.line_text(b.line_range.start) == "- 父项 A")
            .unwrap();
        let parent_b_ix = doc
            .blocks
            .iter()
            .position(|b| doc.buffer.line_text(b.line_range.start) == "- 父项 B")
            .unwrap();
        let parent_a_unit = editor_drag_unit_at_block(&doc.blocks, parent_a_ix).unwrap();
        assert_eq!(parent_a_unit.block_range, parent_a_ix..parent_b_ix);
        assert_eq!(parent_a_unit.kind, EditorDragKind::ListItem);
        assert_eq!(parent_a_unit.list_indent, Some(0));

        // 子项 A1 自身可独立抓取（不含夹杂空行与同级子项 A2）
        let child_a1_ix = parent_a_ix + 1;
        let child_a1_unit = editor_drag_unit_at_block(&doc.blocks, child_a1_ix).unwrap();
        assert_eq!(child_a1_unit.block_range, child_a1_ix..(child_a1_ix + 1));
        assert_eq!(child_a1_unit.kind, EditorDragKind::ListItem);
        assert_eq!(child_a1_unit.list_indent, Some(1));

        // 其余 6 种原子块均各自作为 1 个独立单元
        for (pred, expected_kind) in [
            (
                Box::new(|b: &MarkdownBlock| matches!(b.kind, BlockKind::CodeBlock { .. }))
                    as Box<dyn Fn(&MarkdownBlock) -> bool>,
                EditorDragKind::CodeBlock,
            ),
            (
                Box::new(|b: &MarkdownBlock| matches!(b.kind, BlockKind::MathBlock { .. })),
                EditorDragKind::MathBlock,
            ),
            (
                Box::new(|b: &MarkdownBlock| matches!(b.kind, BlockKind::Table { .. })),
                EditorDragKind::Table,
            ),
            (
                Box::new(|b: &MarkdownBlock| matches!(b.kind, BlockKind::ImageBlock { .. })),
                EditorDragKind::ImageBlock,
            ),
            (
                Box::new(|b: &MarkdownBlock| matches!(b.kind, BlockKind::HtmlBlock { .. })),
                EditorDragKind::HtmlBlock,
            ),
            (
                Box::new(|b: &MarkdownBlock| matches!(b.kind, BlockKind::ThematicBreak)),
                EditorDragKind::ThematicBreak,
            ),
        ] {
            let ix = doc.blocks.iter().position(pred).unwrap();
            let unit = editor_drag_unit_at_block(&doc.blocks, ix).unwrap();
            assert_eq!(unit.block_range, ix..(ix + 1));
            assert_eq!(unit.kind, expected_kind);
            assert_eq!(unit.list_indent, None);
        }
    }

    #[test]
    fn resolve_editor_drag_source_expands_multiline_selection_and_trims_frontmatter() {
        let src = "\
---
k: v
---

段落一第一行
段落一第二行

段落二

段落三
";
        let doc = Document::new(1, src, None);
        let p1_ix = doc
            .blocks
            .iter()
            .position(|b| doc.buffer.line_text(b.line_range.start) == "段落一第一行")
            .unwrap();
        let p2_ix = doc
            .blocks
            .iter()
            .position(|b| doc.buffer.line_text(b.line_range.start) == "段落二")
            .unwrap();
        let p3_ix = doc
            .blocks
            .iter()
            .position(|b| doc.buffer.line_text(b.line_range.start) == "段落三")
            .unwrap();

        // 1. 选区位于段落三，但抓的是段落一：不劫持选区，仅拖段落一
        let p3_range = doc.blocks[p3_ix].range.clone();
        let sel_p3 = crate::Selection::new(p3_range.start, p3_range.end);
        let src_single =
            resolve_editor_drag_source(&doc.buffer, &doc.blocks, p1_ix, &sel_p3).unwrap();
        assert!(!src_single.from_selection);
        assert_eq!(src_single.unit_count, 1);
        assert_eq!(src_single.block_range, p1_ix..(p1_ix + 2));

        // 2. 选区仅落在同一多行段落内部（如仅选中段落一第一行部分文字）：保持单单元不标记 from_selection
        let p1_first_range = doc.blocks[p1_ix].range.clone();
        let sel_within_p1 = crate::Selection::new(p1_first_range.start, p1_first_range.end);
        let src_within =
            resolve_editor_drag_source(&doc.buffer, &doc.blocks, p1_ix, &sel_within_p1).unwrap();
        assert!(!src_within.from_selection);
        assert_eq!(src_within.unit_count, 1);
        assert_eq!(src_within.block_range, p1_ix..(p1_ix + 2));

        // 3. 选区从 Frontmatter 中部拉到段落二末尾（含行尾换行符停在下一行行首）：自动裁掉 Frontmatter，且不误吞段落三
        let sel_end_with_nl = doc
            .buffer
            .line_full_byte_range(doc.blocks[p2_ix].line_range.start)
            .end;
        let sel_cross = crate::Selection::new(4, sel_end_with_nl);
        let src_multi =
            resolve_editor_drag_source(&doc.buffer, &doc.blocks, p2_ix, &sel_cross).unwrap();
        assert!(src_multi.from_selection);
        assert_eq!(src_multi.unit_count, 2);
        assert_eq!(src_multi.block_range, p1_ix..(p2_ix + 1));
        assert_eq!(src_multi.single_list_indent, None);

        // 4. 全空行选区不与正文相交，回退为被抓取单块
        let blank_line = doc.blocks[p1_ix - 1].line_range.start;
        let blank_range = doc.buffer.line_full_byte_range(blank_line);
        let sel_blank = crate::Selection::new(blank_range.start, blank_range.end);
        let src_blank_sel =
            resolve_editor_drag_source(&doc.buffer, &doc.blocks, p1_ix, &sel_blank).unwrap();
        assert!(!src_blank_sel.from_selection);
        assert_eq!(src_blank_sel.unit_count, 1);

        // 5. 反向选区（anchor > head）与跨列表单/多子项识别
        let rev_sel = crate::Selection::new(sel_end_with_nl, 4);
        let src_rev =
            resolve_editor_drag_source(&doc.buffer, &doc.blocks, p1_ix, &rev_sel).unwrap();
        assert_eq!(src_rev, src_multi);

        let list_doc = Document::new(2, "- 父\n  - 子1\n  - 子2\n", None);
        let single_child = resolve_editor_drag_source(
            &list_doc.buffer,
            &list_doc.blocks,
            1,
            &crate::Selection::collapsed(0),
        )
        .unwrap();
        assert_eq!(single_child.single_list_indent, Some(1));
        assert!(!single_child.from_selection);

        let child1_start = list_doc.blocks[1].range.start;
        let child2_end = list_doc.blocks[2].range.end;
        let two_children = resolve_editor_drag_source(
            &list_doc.buffer,
            &list_doc.blocks,
            1,
            &crate::Selection::new(child1_start, child2_end),
        )
        .unwrap();
        assert!(two_children.from_selection);
        assert_eq!(two_children.unit_count, 2);
        assert_eq!(two_children.block_range, 1..3);
        assert_eq!(two_children.single_list_indent, None);

        // 6. 跨选区扩展后恰收敛为单棵缩进列表子树时，保留其 single_list_indent 以允许同级重排
        let deep_list_doc = Document::new(3, "- 父\n  - 子1\n    - 孙1\n  - 子2\n", None);
        let child1_start = deep_list_doc.blocks[1].range.start;
        let grand1_end = deep_list_doc.blocks[2].range.end;
        let expanded_single_subtree = resolve_editor_drag_source(
            &deep_list_doc.buffer,
            &deep_list_doc.blocks,
            2,
            &crate::Selection::new(child1_start, grand1_end),
        )
        .unwrap();
        assert!(expanded_single_subtree.from_selection);
        assert_eq!(expanded_single_subtree.unit_count, 1);
        assert_eq!(expanded_single_subtree.block_range, 1..3);
        assert_eq!(expanded_single_subtree.single_list_indent, Some(1));
        let sibling_items = build_editor_drop_items(
            &deep_list_doc.blocks,
            expanded_single_subtree.single_list_indent.unwrap_or(0),
        );
        assert_eq!(sibling_items.len(), 3); // 父、子1+孙1、子2
        assert!(preview_editor_block_move(
            &deep_list_doc.buffer,
            &deep_list_doc.blocks,
            expanded_single_subtree.line_range,
            4
        ));
    }

    #[test]
    fn drop_items_and_preview_enforce_frontmatter_list_subtree_and_canonical_boundaries() {
        let src = "\
---
k: v
---

段落一

- 父项 A
  - 子项 A1
  - 子项 A2
- 父项 B
";
        let doc = Document::new(1, src, None);
        // 顶层拖动（max_list_split_indent = 0）：父项 A 与子项 A1/A2 保持整体不拆开
        let top_items = build_editor_drop_items(&doc.blocks, 0);
        assert_eq!(top_items.len(), 3); // 段落一、父项 A 子树、父项 B
        assert_eq!(top_items[0].line_range, 4..5);
        assert_eq!(top_items[1].line_range, 6..9);
        assert_eq!(top_items[2].line_range, 9..10);

        // After(0) 与 Before(1) 规范化为完全相同的非空边界（避免交界闪烁与空行叠加）
        let after_0 = normalize_editor_drop_target(&doc.buffer, &top_items, 0, true).unwrap();
        let before_1 = normalize_editor_drop_target(&doc.buffer, &top_items, 1, false).unwrap();
        assert_eq!(after_0, before_1);
        assert_eq!(after_0.insert_line, 6);

        // 末项 After 锚点落在末尾哨兵 BlankLine 之前
        let after_last = normalize_editor_drop_target(&doc.buffer, &top_items, 2, true).unwrap();
        assert_eq!(after_last.insert_line, 10);
        assert_eq!(after_last.gap_before_block, top_items[2].block_range.end);

        // 禁止投放到 Frontmatter 上方（line 0）或紧邻原位（no-op）
        assert!(!preview_editor_block_move(
            &doc.buffer,
            &doc.blocks,
            6..9,
            0
        ));
        assert!(!preview_editor_block_move(
            &doc.buffer,
            &doc.blocks,
            6..9,
            6
        ));
        assert!(!preview_editor_block_move(
            &doc.buffer,
            &doc.blocks,
            6..9,
            9
        ));
        // 合法：父项 A 子树拖到段落一之前（line 4）或父项 B 之后（line 10）
        assert!(preview_editor_block_move(&doc.buffer, &doc.blocks, 6..9, 4));
        assert!(preview_editor_block_move(
            &doc.buffer,
            &doc.blocks,
            6..9,
            10
        ));

        // 缩进子项拖动（max_list_split_indent = 1）：允许在子项 A1 与子项 A2 之间投放
        let nested_items = build_editor_drop_items(&doc.blocks, 1);
        assert_eq!(nested_items.len(), 5); // 段落一、父项 A、子项 A1、子项 A2、父项 B
        assert!(preview_editor_block_move(&doc.buffer, &doc.blocks, 7..8, 9));

        // 空文档、尾随多空行与松散嵌套列表尾部外部空行保护
        let empty_doc = Document::new(2, "", None);
        assert_eq!(frontmatter_end_line(&empty_doc.blocks), 0);
        assert!(editor_drag_unit_at_block(&empty_doc.blocks, 0).is_none());
        assert!(build_editor_drop_items(&empty_doc.blocks, 0).is_empty());
        assert!(normalize_editor_drop_target(&empty_doc.buffer, &[], 0, false).is_none());
        assert!(!preview_editor_block_move(
            &empty_doc.buffer,
            &empty_doc.blocks,
            0..1,
            0
        ));

        let loose_trailing = "- 父\n  - 子1\n\n  - 子2\n\n\n";
        let loose_doc = Document::new(3, loose_trailing, None);
        let loose_unit = editor_drag_unit_at_block(&loose_doc.blocks, 0).unwrap();
        assert_eq!(loose_unit.line_range, 0..4); // 绝不吞入尾部第 4、5 行外部空行
        assert!(!preview_editor_block_move(
            &loose_doc.buffer,
            &loose_doc.blocks,
            0..4,
            6
        ));

        // 无尾随换行符文档：末项 After 的 gap_before_block 等于 blocks.len()
        let no_nl_doc = Document::new(4, "段落A\n\n段落B", None);
        let no_nl_items = build_editor_drop_items(&no_nl_doc.blocks, 0);
        let no_nl_after_last =
            normalize_editor_drop_target(&no_nl_doc.buffer, &no_nl_items, 1, true).unwrap();
        assert_eq!(no_nl_after_last.insert_line, 3);
        assert_eq!(no_nl_after_last.gap_before_block, no_nl_doc.blocks.len());
        assert!(preview_editor_block_move(
            &no_nl_doc.buffer,
            &no_nl_doc.blocks,
            0..1,
            3
        ));

        // 孙列表项在 max_list_split_indent = 1 时仍紧随其直属父子项
        let deep_doc = Document::new(5, "- 父\n  - 子1\n    - 孙1\n  - 子2\n", None);
        let deep_items = build_editor_drop_items(&deep_doc.blocks, 1);
        assert_eq!(deep_items.len(), 3); // 父、子1+孙1、子2
        assert_eq!(deep_items[1].line_range, 1..3);

        // 仅含 Frontmatter 的文档无任何可投放项
        let fm_only_doc = Document::new(6, "---\nk: v\n---\n", None);
        assert!(build_editor_drop_items(&fm_only_doc.blocks, 0).is_empty());
        assert!(!preview_editor_block_move(
            &fm_only_doc.buffer,
            &fm_only_doc.blocks,
            0..3,
            3
        ));
    }

    #[test]
    fn line_range_move_plan_reports_exact_new_moved_end_byte() {
        let src = "# A\n\npara A\n\n# B\n\npara B\n";
        let doc = Document::new(1, src, None);

        // 1. 向上搬移
        let up_plan = plan_move_line_range(&doc.buffer, &doc.blocks, 4..7, 0, None).unwrap();
        let up_res = apply_line_plan(src, &up_plan);
        assert_eq!(
            &up_res[up_plan.new_moved_start_byte..up_plan.new_moved_end_byte],
            "# B\n\npara B"
        );

        // 2. 向下搬移
        let down_plan = plan_move_line_range(&doc.buffer, &doc.blocks, 0..4, 7, None).unwrap();
        let down_res = apply_line_plan(src, &down_plan);
        assert_eq!(
            &down_res[down_plan.new_moved_start_byte..down_plan.new_moved_end_byte],
            "# A\n\npara A"
        );

        // 3. 原地变换
        let in_place_plan =
            plan_move_line_range(&doc.buffer, &doc.blocks, 0..3, 0, Some("## A\n\npara A"))
                .unwrap();
        let in_place_res = apply_line_plan(src, &in_place_plan);
        assert_eq!(
            &in_place_res[in_place_plan.new_moved_start_byte..in_place_plan.new_moved_end_byte],
            "## A\n\npara A"
        );
    }
}
