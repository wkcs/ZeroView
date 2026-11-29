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
                collect_html_headings(
                    idx,
                    block.range.start,
                    block.line_range.start,
                    &nodes,
                    &mut out,
                );
            }
            _ => {}
        }
    }
    out
}

fn collect_html_headings(
    block_index: usize,
    byte_offset: usize,
    line: usize,
    nodes: &[HtmlNode],
    out: &mut Vec<OutlineItem>,
) {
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
                    out.push(OutlineItem {
                        block_index,
                        level: lvl,
                        title: text.trim().to_string(),
                        byte_offset,
                        line,
                    });
                }
            } else {
                collect_html_headings(block_index, byte_offset, line, children, out);
            }
        }
    }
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
