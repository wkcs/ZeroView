use crate::html::{HtmlNode, parse_html_nodes};
use crate::markdown::{BlockKind, MarkdownBlock};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlineItem {
    pub block_index: usize,
    pub level: u8,
    pub title: String,
    pub byte_offset: usize,
    pub line: usize,
}

pub fn extract_outline(blocks: &[MarkdownBlock]) -> Vec<OutlineItem> {
    extract_outline_slice(blocks, 0)
}

/// 仅对局部块切片提取大纲项，`base_block_index` 为切片首块在全局 `blocks` 中的下标。
pub fn extract_outline_slice(blocks: &[MarkdownBlock], base_block_index: usize) -> Vec<OutlineItem> {
    let mut out = Vec::new();
    for (rel_idx, block) in blocks.iter().enumerate() {
        let idx = base_block_index + rel_idx;
        match &block.kind {
            BlockKind::Heading { level, text, .. } => {
                out.push(OutlineItem {
                    block_index: idx,
                    level: *level,
                    title: if text.trim().is_empty() {
                        "(Untitled Heading)".to_string()
                    } else {
                        text.trim().to_string()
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

#[cfg(test)]
mod tests {
    use super::extract_outline;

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
