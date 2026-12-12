use crate::html::{HtmlNode, parse_html_nodes};
use crate::instant_render::extract_html_img_alt;
use crate::markdown::{BlockKind, InlineSpanKind, MarkdownBlock, parse_inline_spans};
use crate::search::fuzzy_match_subsequence;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlineItem {
    pub block_index: usize,
    pub level: u8,
    pub title: String,
    pub byte_offset: usize,
    pub line: usize,
}

/// 大纲模糊过滤结果中的单条可视行（直接命中项或为保持树层级而保留的祖先项）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineFilterRow {
    pub outline_index: usize,
    pub is_direct_match: bool,
    pub matched_char_indices: Vec<usize>,
}

/// 剥离标题中的行内 Markdown/HTML 装饰标记，最多执行 3 轮以展开嵌套格式（如 `**[嵌套*斜体*](url)**`）。
pub fn strip_inline_markdown(raw: &str) -> String {
    let raw_trimmed = raw.trim();
    if raw_trimmed.is_empty() {
        return String::new();
    }

    let mut cur = raw_trimmed.to_string();
    for _ in 0..3 {
        let mut spans = parse_inline_spans(&cur, 0);
        if spans.is_empty() {
            break;
        }
        // `parse_inline_spans` 会返回嵌套子 span；按起点升序、跨度降序排序后仅替换顶层不重叠区间。
        spans.sort_by(|a, b| {
            a.full_range
                .start
                .cmp(&b.full_range.start)
                .then_with(|| b.full_range.end.cmp(&a.full_range.end))
        });

        let mut out = String::with_capacity(cur.len());
        let mut cursor = 0usize;
        let mut changed = false;
        for span in spans {
            if span.full_range.start < cursor
                || span.full_range.end > cur.len()
                || span.content_range.start < span.full_range.start
                || span.content_range.end > span.full_range.end
                || !cur.is_char_boundary(span.full_range.start)
                || !cur.is_char_boundary(span.full_range.end)
                || !cur.is_char_boundary(span.content_range.start)
                || !cur.is_char_boundary(span.content_range.end)
            {
                continue;
            }
            out.push_str(&cur[cursor..span.full_range.start]);
            // `<br>` 转为单空格防粘连；HTML `<img ...>` 提取 alt；其余跨度剥离标记保留 `content_range` 正文。
            if span.kind == InlineSpanKind::LineBreak {
                if !out.ends_with(|c: char| c.is_whitespace())
                    && !cur[span.full_range.end..].starts_with(|c: char| c.is_whitespace())
                {
                    out.push(' ');
                }
            } else if span.kind == InlineSpanKind::Image && span.content_range.is_empty() {
                if let Some(alt) = extract_html_img_alt(&cur[span.full_range.clone()]) {
                    out.push_str(&alt);
                }
            } else if span.kind == InlineSpanKind::Emoji {
                if let Some(emoji) = &span.url {
                    out.push_str(emoji);
                }
            } else if span.kind == InlineSpanKind::FootnoteRef {
                out.push('[');
                out.push_str(&cur[span.content_range.clone()]);
                out.push(']');
            } else {
                out.push_str(&cur[span.content_range.clone()]);
            }
            cursor = span.full_range.end;
            changed = true;
        }
        out.push_str(&cur[cursor..]);

        if !changed || out == cur {
            break;
        }
        cur = out;
    }

    let trimmed = cur.trim();
    if trimmed.is_empty() {
        raw_trimmed.to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn extract_outline(blocks: &[MarkdownBlock]) -> Vec<OutlineItem> {
    extract_outline_slice(blocks, 0)
}

/// 仅对局部块切片提取大纲项，`base_block_index` 为切片首块在全局 `blocks` 中的下标。
pub fn extract_outline_slice(
    blocks: &[MarkdownBlock],
    base_block_index: usize,
) -> Vec<OutlineItem> {
    let mut out = Vec::new();
    for (rel_idx, block) in blocks.iter().enumerate() {
        let idx = base_block_index + rel_idx;
        match &block.kind {
            BlockKind::Heading { level, text, .. } => {
                let cleaned = strip_inline_markdown(text);
                out.push(OutlineItem {
                    block_index: idx,
                    level: *level,
                    title: if cleaned.is_empty() {
                        "(Untitled Heading)".to_string()
                    } else {
                        cleaned
                    },
                    byte_offset: block.range.start,
                    line: block.line_range.start,
                });
            }
            BlockKind::HtmlBlock { raw } => {
                // 快速预检：不包含 `<h` / `<H` 的 HTML 块绝无标题，直接跳过完整 HTML 解析。
                if !may_contain_html_heading(raw) {
                    continue;
                }
                let nodes = parse_html_nodes(raw);
                let mut found: Vec<(u8, String)> = Vec::new();
                collect_html_headings(&nodes, &mut found);
                // 一个 HTML 块里可能有多个标题，逐个回到原文里定位各自的 `<hN` 标签，
                // 否则它们会共用整块起点，点击大纲后全都跳到块首。
                let mut search_from = 0usize;
                for (level, title) in found {
                    let (rel_byte, rel_line) = locate_heading_tag(raw, level, search_from);
                    search_from = rel_byte.saturating_add(4);
                    out.push(OutlineItem {
                        block_index: idx,
                        level,
                        title,
                        byte_offset: block.range.start + rel_byte,
                        line: block.line_range.start + rel_line,
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// 增量更新大纲：只解析本次受影响的新块切片，对后续大纲项原地平移块号/行号/字节偏移，
/// 彻底避免每次打字重解析整篇文档里的全部 HTML 块。
pub fn update_outline_incremental(
    outline: &mut Vec<OutlineItem>,
    first_block: usize,
    last_block: usize,
    fresh_blocks: &[MarkdownBlock],
    block_delta: isize,
    line_delta: isize,
    byte_delta: isize,
) {
    let start = outline.partition_point(|item| item.block_index < first_block);
    let end = outline.partition_point(|item| item.block_index <= last_block);

    if block_delta != 0 || line_delta != 0 || byte_delta != 0 {
        for item in &mut outline[end..] {
            item.block_index = (item.block_index as isize + block_delta).max(0) as usize;
            item.line = (item.line as isize + line_delta).max(0) as usize;
            item.byte_offset = (item.byte_offset as isize + byte_delta).max(0) as usize;
        }
    }

    let fresh_items = extract_outline_slice(fresh_blocks, first_block);
    if start == end && fresh_items.is_empty() {
        return;
    }
    outline.splice(start..end, fresh_items);
}

#[inline]
fn may_contain_html_heading(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i + 2 < bytes.len() {
        if bytes[i] == b'<'
            && bytes[i + 1].eq_ignore_ascii_case(&b'h')
            && matches!(bytes[i + 2], b'1'..=b'6')
        {
            return true;
        }
        i += 1;
    }
    false
}

fn collect_html_headings(nodes: &[HtmlNode], out: &mut Vec<(u8, String)>) {
    for node in nodes {
        if let HtmlNode::Element { tag, children, .. } = node {
            let level = match tag.as_str() {
                "h1" => Some(1),
                "h2" => Some(2),
                "h3" => Some(3),
                "h4" => Some(4),
                "h5" => Some(5),
                "h6" => Some(6),
                _ => None,
            };
            if let Some(lvl) = level {
                let text = node.plain_text();
                if !text.trim().is_empty() {
                    out.push((lvl, text.trim().to_string()));
                }
            } else {
                collect_html_headings(children, out);
            }
        }
    }
}

/// 在 HTML 块源码里定位第 `level` 级标题开标签，返回（块内字节偏移，块内行号偏移）。
fn locate_heading_tag(raw: &str, level: u8, from: usize) -> (usize, usize) {
    let bytes = raw.as_bytes();
    let tag = b'0' + level;
    let mut i = from.min(bytes.len());
    while i + 3 <= bytes.len() {
        // 跳过 HTML 注释 `<!-- ... -->`，避免误匹配注释内残留的 `<hN>` 标签。
        if bytes[i..].starts_with(b"<!--") {
            if let Some(rel) = bytes[i + 4..].windows(3).position(|w| w == b"-->") {
                i += 4 + rel + 3;
            } else {
                i = bytes.len();
            }
            continue;
        }
        if bytes[i] == b'<'
            && bytes[i + 1].eq_ignore_ascii_case(&b'h')
            && bytes[i + 2] == tag
            && matches!(bytes.get(i + 3), Some(c) if c.is_ascii_whitespace() || *c == b'>' || *c == b'/')
        {
            let rel_line = bytes[..i].iter().filter(|c| **c == b'\n').count();
            return (i, rel_line);
        }
        i += 1;
    }
    (from.min(bytes.len()), 0)
}

/// 按 `byte_offset` 升序二分定位光标所在标题索引（O(log N)）。
pub fn active_outline_index(outline: &[OutlineItem], cursor_byte: usize) -> Option<usize> {
    let pos = outline.partition_point(|item| item.byte_offset <= cursor_byte);
    pos.checked_sub(1)
}

/// 按单次编辑的旧影响字节区间与字节增量同步平移大纲折叠偏移集合。
///
/// 位于 `affected_range.start` 之前的偏移保持不变；位于 `affected_range.end` 及之后的偏移
/// 按 `byte_delta` 平移；严格落入被替换区间内部（`start..end`）的旧偏移则被移除。
pub fn shift_collapsed_offsets(
    collapsed: &mut HashSet<usize>,
    affected_range: Range<usize>,
    byte_delta: isize,
) {
    if collapsed.is_empty() {
        return;
    }
    let start = affected_range.start.min(affected_range.end);
    let end = affected_range.start.max(affected_range.end);
    let prev: Vec<usize> = collapsed.drain().collect();
    for off in prev {
        if off < start {
            collapsed.insert(off);
        } else if off >= end
            && let Some(shifted) = off.checked_add_signed(byte_delta)
        {
            collapsed.insert(shifted);
        }
    }
}

/// 在全量重解析前后按 `(level, title, occurrence_idx)` 签名无损重映射折叠偏移集合。
pub fn remap_collapsed_offsets(
    collapsed: &mut HashSet<usize>,
    old_outline: &[OutlineItem],
    new_outline: &[OutlineItem],
) {
    if collapsed.is_empty() {
        return;
    }
    remap_collapsed_offsets_inner(collapsed, old_outline, new_outline);
}

fn remap_collapsed_offsets_inner<'a>(
    collapsed: &mut HashSet<usize>,
    old_outline: &'a [OutlineItem],
    new_outline: &'a [OutlineItem],
) {
    let mut old_counts: HashMap<(u8, &'a str), usize> = HashMap::new();
    let mut collapsed_sigs: HashSet<(u8, &'a str, usize)> = HashSet::new();
    for item in old_outline {
        let count = old_counts
            .entry((item.level, item.title.as_str()))
            .or_insert(0);
        let occ = *count;
        *count += 1;
        if collapsed.contains(&item.byte_offset) {
            collapsed_sigs.insert((item.level, item.title.as_str(), occ));
        }
    }

    collapsed.clear();
    if collapsed_sigs.is_empty() {
        return;
    }

    let mut new_counts: HashMap<(u8, &'a str), usize> = HashMap::new();
    for item in new_outline {
        let count = new_counts
            .entry((item.level, item.title.as_str()))
            .or_insert(0);
        let occ = *count;
        *count += 1;
        if collapsed_sigs.contains(&(item.level, item.title.as_str(), occ)) {
            collapsed.insert(item.byte_offset);
        }
    }
}

/// 按查询关键字模糊过滤大纲条目，并为每个命中项保留其尚未入列的祖先路径。
pub fn filter_outline_indices(outline: &[OutlineItem], query: &str) -> Vec<OutlineFilterRow> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return (0..outline.len())
            .map(|outline_index| OutlineFilterRow {
                outline_index,
                is_direct_match: true,
                matched_char_indices: Vec::new(),
            })
            .collect();
    }

    let mut out = Vec::new();
    // 维护当前标题层级栈：`(level, outline_index, emitted)`
    let mut stack: Vec<(u8, usize, bool)> = Vec::with_capacity(8);

    for (ix, item) in outline.iter().enumerate() {
        while stack.last().is_some_and(|(lvl, _, _)| *lvl >= item.level) {
            stack.pop();
        }

        if let Some(m) = fuzzy_match_subsequence(trimmed, &item.title) {
            for ancestor in &mut stack {
                if !ancestor.2 {
                    ancestor.2 = true;
                    out.push(OutlineFilterRow {
                        outline_index: ancestor.1,
                        is_direct_match: false,
                        matched_char_indices: Vec::new(),
                    });
                }
            }
            out.push(OutlineFilterRow {
                outline_index: ix,
                is_direct_match: true,
                matched_char_indices: m.matched_char_indices,
            });
            stack.push((item.level, ix, true));
        } else {
            stack.push((item.level, ix, false));
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::{
        extract_outline, filter_outline_indices, remap_collapsed_offsets, shift_collapsed_offsets,
        strip_inline_markdown,
    };
    use std::collections::HashSet;

    #[test]
    fn strip_inline_markdown_removes_formatting_markers_and_urls() {
        assert_eq!(
            strip_inline_markdown("**架构** 与 [设计文档](https://example.com) `v2`"),
            "架构 与 设计文档 v2"
        );
        assert_eq!(
            strip_inline_markdown("<u>下划线</u> ~~旧版~~ ==重点== ![图标](a.png)"),
            "下划线 旧版 重点 图标"
        );
        assert_eq!(
            strip_inline_markdown("**[嵌套*斜体*](https://a.dev)**"),
            "嵌套斜体"
        );
        assert_eq!(
            strip_inline_markdown("<span class=\"tag\">标签</span> 与 <kbd>Ctrl+P</kbd>"),
            "标签 与 Ctrl+P"
        );
        assert_eq!(strip_inline_markdown("标题<!-- hidden -->"), "标题");
    }

    #[test]
    fn html_heading_locator_skips_commented_headings() {
        let sample = "<div>\n<!-- <h2>Commented</h2> -->\n<h2>Real</h2>\n</div>\n";
        let doc = crate::Document::new(1, sample, None);
        let items = extract_outline(&doc.blocks);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Real");
        assert!(sample[items[0].byte_offset..].starts_with("<h2>Real</h2>"));
    }

    #[test]
    fn filter_outline_indices_preserves_ancestors_of_matches() {
        let md = "# 第一章\n## 架构\n### 存储引擎\n## 附录\n# 第二章\n## 总结\n";
        let doc = crate::Document::new(1, md, None);
        let rows = filter_outline_indices(&doc.outline, "引擎");
        let titles: Vec<(&str, bool)> = rows
            .iter()
            .map(|r| {
                (
                    doc.outline[r.outline_index].title.as_str(),
                    r.is_direct_match,
                )
            })
            .collect();
        assert_eq!(
            titles,
            vec![("第一章", false), ("架构", false), ("存储引擎", true)]
        );
        assert_eq!(rows[2].matched_char_indices, vec![2, 3]);

        // 空查询返回全部大纲项并标记为直接匹配
        let all_rows = filter_outline_indices(&doc.outline, "   ");
        assert_eq!(all_rows.len(), doc.outline.len());
        assert!(
            all_rows
                .iter()
                .all(|r| r.is_direct_match && r.matched_char_indices.is_empty())
        );
    }

    #[test]
    fn shift_and_remap_collapsed_offsets_handle_boundaries_and_duplicates() {
        let mut collapsed = HashSet::from([4, 12, 20, 25]);
        shift_collapsed_offsets(&mut collapsed, 10..20, 5);
        assert_eq!(collapsed, HashSet::from([4, 25, 30]));

        // 空插入区间 `10..10` 处位于 `10` 的标题应随之后移
        let mut insert_collapsed = HashSet::from([5, 10, 20]);
        shift_collapsed_offsets(&mut insert_collapsed, 10..10, 4);
        assert_eq!(insert_collapsed, HashSet::from([5, 14, 24]));

        let old_doc = crate::Document::new(1, "# 重复\n## 子项\n# 重复\n## 子项二\n", None);
        let new_doc =
            crate::Document::new(1, "前置段落\n\n# 重复\n## 子项\n# 重复\n## 子项二\n", None);
        let mut remapped = HashSet::from([old_doc.outline[2].byte_offset]);
        remap_collapsed_offsets(&mut remapped, &old_doc.outline, &new_doc.outline);
        assert_eq!(remapped, HashSet::from([new_doc.outline[2].byte_offset]));
    }

    #[test]
    fn html_block_headings_get_distinct_offsets() {
        let sample = "<div>\n<h2>First</h2>\n<h3>Sub</h3>\n<h2>Second</h2>\n</div>\n";
        let doc = crate::Document::new(1, sample, None);
        let items = extract_outline(&doc.blocks);
        let titles: Vec<&str> = items.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(titles, ["First", "Sub", "Second"]);
        for item in &items {
            let rest = &sample[item.byte_offset..];
            assert!(
                rest.starts_with(&format!("<h{}", item.level)),
                "offset {:?} does not point at the h{} tag: {:?}",
                item.byte_offset,
                item.level,
                &rest[..rest.len().min(10)]
            );
        }
        assert!(items[0].byte_offset < items[1].byte_offset);
        assert!(items[1].byte_offset < items[2].byte_offset);
        assert_eq!(items[2].line, 3);
    }
}
