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
    let mut out = Vec::new();
    for (idx, block) in blocks.iter().enumerate() {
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

pub fn active_outline_index(outline: &[OutlineItem], cursor_byte: usize) -> Option<usize> {
    let mut active = None;
    for (idx, item) in outline.iter().enumerate() {
        if item.byte_offset <= cursor_byte {
            active = Some(idx);
        } else {
            break;
        }
    }
    active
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
