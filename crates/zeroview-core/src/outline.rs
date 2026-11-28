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
    blocks
        .iter()
        .enumerate()
        .filter_map(|(idx, block)| match &block.kind {
            BlockKind::Heading { level, text, .. } => Some(OutlineItem {
                block_index: idx,
                level: *level,
                title: if text.trim().is_empty() {
                    "(Untitled Heading)".to_string()
                } else {
                    text.trim().to_string()
                },
                byte_offset: block.range.start,
                line: block.line_range.start,
            }),
            _ => None,
        })
        .collect()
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
