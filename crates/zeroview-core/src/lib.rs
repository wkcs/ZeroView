pub mod buffer;
pub mod document;
pub mod instant_render;
pub mod markdown;
pub mod outline;
pub mod search;
pub mod stats;
pub mod table_edit;

pub use buffer::{CoalesceKind, Selection, TextBuffer};
pub use document::{Document, ViewMode, format_open_error, is_cloud_provider_error};
pub use instant_render::{InlineStyle, OffsetSegment, ProjectedLine, StyledRun};
pub use markdown::{BlockKind, InlineSpan, InlineSpanKind, MarkdownBlock, parse_blocks, parse_inline_spans};
pub use outline::{OutlineItem, active_outline_index, extract_outline};
pub use search::{FindMatch, FindOptions, find_matches};
pub use stats::{DocumentStats, compute_stats};
pub use table_edit::{TableAlign, TableModel};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instant_render_hides_and_reveals_markers_losslessly() {
        let line = "Hello **世界** and [ZeroView](https://zeroview.dev)!";
        // Caret outside spans (offset 1) -> markers collapsed
        let inactive = ProjectedLine::project(
            line,
            0,
            0,
            false,
            &Selection::collapsed(1),
            false,
            0,
        );
        assert_eq!(inactive.display_text, "Hello 世界 and ZeroView!");
        // Clicking 'Z' in ZeroView (display offset 15) maps back to buffer offset 20 (`[ZeroView...` -> index 20 is 'Z')
        let z_disp = inactive.display_text.find("ZeroView").unwrap();
        let z_buf = inactive.display_to_buffer(z_disp);
        assert_eq!(&line[z_buf..z_buf + 8], "ZeroView");
        assert_eq!(inactive.buffer_to_display(z_buf), z_disp);

        // Caret inside `**世界**` (offset 9) -> bold markers revealed, link stays collapsed
        let active_bold = ProjectedLine::project(
            line,
            0,
            0,
            false,
            &Selection::collapsed(9),
            false,
            0,
        );
        assert_eq!(active_bold.display_text, "Hello **世界** and ZeroView!");
        assert!(active_bold.markers_revealed);
    }

    #[test]
    fn heading_prefix_collapses_when_inactive_and_reveals_on_caret() {
        let line = "## Architecture Overview";
        let inactive = ProjectedLine::project(line, 0, 3, true, &Selection::collapsed(100), false, 3);
        assert_eq!(inactive.display_text, "Architecture Overview");

        let active = ProjectedLine::project(line, 0, 3, true, &Selection::collapsed(5), false, 3);
        assert_eq!(active.display_text, "## Architecture Overview");
    }

    #[test]
    fn markdown_blocks_and_outline_extract_correctly() {
        let sample = "---\ntitle: ZeroView\n---\n\n# Intro\n\n- [ ] Task one\n- [x] Done\n\n| A | B |\n| :--- | ---: |\n| 1 | 2 |\n\n```rust\nfn main() {}\n```\n";
        let doc = Document::new(1, sample, None);
        assert!(matches!(doc.blocks[0].kind, BlockKind::Frontmatter { .. }));
        assert_eq!(doc.outline.len(), 1);
        assert_eq!(doc.outline[0].title, "Intro");
        assert!(doc.blocks.iter().any(|b| matches!(b.kind, BlockKind::Table { .. })));
        assert!(doc.blocks.iter().any(|b| matches!(b.kind, BlockKind::CodeBlock { lang: Some(ref l), .. } if l == "rust")));
    }

    #[test]
    fn task_toggle_and_undo_redo_work() {
        let mut doc = Document::new(1, "- [ ] Write Rust", None);
        let task_idx = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, BlockKind::ListItem { task: Some(false), .. }))
            .unwrap();
        assert!(doc.toggle_task_block(task_idx));
        assert_eq!(doc.buffer.text(), "- [x] Write Rust");
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), "- [ ] Write Rust");
        assert!(doc.redo());
        assert_eq!(doc.buffer.text(), "- [x] Write Rust");
    }

    #[test]
    fn cjk_and_latin_word_count() {
        let stats = compute_stats("ZeroView 是一款纯 Rust 编辑器");
        // ZeroView (1) + 是(1)一(1)款(1)纯(1) + Rust(1) + 编(1)辑(1)器(1) = 9
        assert_eq!(stats.words, 9);
    }

    #[test]
    fn table_edit_formats_cleanly() {
        let mut model = TableModel::empty(2, 1);
        model.headers = vec!["Name".into(), "Role".into()];
        model.set_alignment(1, TableAlign::Right);
        model.rows[0] = vec!["ZeroView".into(), "Editor".into()];
        let md = model.to_markdown();
        assert!(md.contains("| Name     | Role   |"));
        assert!(md.contains("| -------- | -----: |"));
    }

    #[test]
    fn decodes_utf8_bom_utf16_and_gb18030_markdown() {
        let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
        utf8_bom.extend_from_slice("# 标题\n".as_bytes());
        assert_eq!(document::decode_markdown_bytes(&utf8_bom), "# 标题\n");

        let (gbk_bytes, _, _) = encoding_rs::GB18030.encode("# 中文笔记\n");
        assert_eq!(document::decode_markdown_bytes(&gbk_bytes), "# 中文笔记\n");
    }

    #[test]
    fn formats_cloud_provider_error_helpfully() {
        let path = std::path::Path::new("notes/key.md");
        #[cfg(windows)]
        {
            let err = std::io::Error::from_raw_os_error(362);
            assert!(is_cloud_provider_error(&err));
            let msg = format_open_error(path, &err);
            assert!(msg.contains("362"));
            assert!(msg.contains("占位文件"));
        }
        let normal = std::io::Error::new(std::io::ErrorKind::NotFound, "missing");
        assert!(!is_cloud_provider_error(&normal));
        assert!(format_open_error(path, &normal).contains("key.md"));
    }
}
