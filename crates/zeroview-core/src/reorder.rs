use crate::buffer::TextBuffer;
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
    len > 0
        && buffer.is_char_boundary(len - 1)
        && buffer.slice_string((len - 1)..len) == "\n"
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
fn lines_content_byte_range(buffer: &TextBuffer, start_line: usize, end_line: usize) -> Range<usize> {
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
            Some(LineRangeMovePlan {
                replace_byte_range: orig_core_range.clone(),
                replacement: moved_core.to_string(),
                new_moved_start_byte: orig_core_range.start,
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
    let is_first_in_block =
        idx == 0 || outline[idx - 1].block_index != item.block_index;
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
        OutlineDropPosition::After(t) => {
            (outline_subtree_end(outline, t), target_item.level, None)
        }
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

/// 拖动悬停期的轻量预览：零字符串拷贝校验合法性与有效性，返回预期新级别。
pub fn preview_outline_section_move(
    buffer: &TextBuffer,
    blocks: &[MarkdownBlock],
    outline: &[OutlineItem],
    src_idx: usize,
    drop: OutlineDropPosition,
) -> Option<OutlineMovePreview> {
    let resolved = resolve_outline_move(buffer, blocks, outline, src_idx, drop)?;
    let core_end =
        trim_trailing_blank_lines(blocks, resolved.src_line_range.start, resolved.src_line_range.end);
    if core_end <= resolved.src_line_range.start {
        return None;
    }

    // 检查是否真正发生位置移动
    let moves_position = if resolved.insert_line < resolved.src_line_range.start {
        trim_trailing_blank_lines(blocks, resolved.insert_line, resolved.src_line_range.start)
            > resolved.insert_line
    } else if resolved.insert_line >= core_end {
        let mid_start = skip_leading_blank_lines(blocks, core_end, resolved.insert_line);
        let mid_end = trim_trailing_blank_lines(blocks, mid_start, resolved.insert_line);
        mid_start < mid_end
    } else {
        false
    };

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
    let core_end =
        trim_trailing_blank_lines(blocks, resolved.src_line_range.start, resolved.src_line_range.end);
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
        assert!(moved_top.starts_with("---\ntitle: ZeroView\n---\n\n导语段落\n\n# 第二章\n\n第二章正文\n\n# 第一章"));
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
        assert_eq!(res_promote, "# A\n\n# A1\n\n# B\n\n##### Deep\n\n###### Max\n");

        // 3. 拖至自身或自身子孙 -> 拒绝
        assert!(preview_outline_section_move(&doc.buffer, &doc.blocks, &doc.outline, 0, OutlineDropPosition::Before(0)).is_none());
        assert!(preview_outline_section_move(&doc.buffer, &doc.blocks, &doc.outline, 0, OutlineDropPosition::After(1)).is_none());
        assert!(preview_outline_section_move(&doc.buffer, &doc.blocks, &doc.outline, 0, OutlineDropPosition::Inside(1)).is_none());

        // 4. 目标为 H6 的 Inside 嵌套 -> 拒绝
        assert!(preview_outline_section_move(&doc.buffer, &doc.blocks, &doc.outline, 1, OutlineDropPosition::Inside(4)).is_none());

        // 5. 同级相邻原位 no-op（# A 拖到 # B 之前 / # B 拖到 # A 之后）-> 拒绝
        assert!(preview_outline_section_move(&doc.buffer, &doc.blocks, &doc.outline, 0, OutlineDropPosition::Before(2)).is_none());
        assert!(preview_outline_section_move(&doc.buffer, &doc.blocks, &doc.outline, 2, OutlineDropPosition::After(0)).is_none());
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
        assert!(preview_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            3,
            OutlineDropPosition::Before(2),
        )
        .is_none());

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
}
