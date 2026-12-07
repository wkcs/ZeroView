pub mod buffer;
pub mod document;
pub mod html;
pub mod html_to_md;
pub mod instant_render;
pub mod layout_index;
pub mod markdown;
pub mod math;
pub mod outline;
pub mod reorder;
pub mod search;
pub mod smart_edit;
pub mod stats;
pub mod table_edit;

pub use buffer::{CoalesceKind, CompositionSession, Selection, TextBuffer, utf16_offset_in_str};
pub use document::{
    AsyncSavePayload, BlockEditDelta, DiskProbeResult, DiskStamp, Document, FileEncoding,
    FileFormat, LineEnding, ParsedDiskSnapshot, ReloadOutcome, STAGED_OPEN_PREVIEW_BYTES,
    STAGED_OPEN_THRESHOLD_BYTES, STATS_ASYNC_THRESHOLD_BYTES, StagedOpenResult, ViewMode,
    decode_markdown_bytes_with_format, format_open_error, is_cloud_provider_error,
    load_full_disk_snapshot, parse_disk_snapshot_bytes, probe_external_file_change,
    read_disk_bytes_with_stamp, save_rope_to_disk,
};
pub use html::{HtmlAlign, HtmlNode, parse_html_nodes};
pub use html_to_md::{
    detect_paste_url, html_to_markdown, html_to_markdown_if_rich, is_semantic_rich_html,
};
pub use instant_render::{
    DISPLAY_LINE_MAX_BYTES, InlineStyle, LineProjectionOpts, OffsetSegment, ProjectedLine,
    StyledRun, split_styled_runs, try_to_unicode_subscript, try_to_unicode_superscript,
};
pub use layout_index::VirtualHeightIndex;
pub use markdown::{
    BlockKind, INLINE_PARSE_MAX_BYTES, InlineSpan, InlineSpanKind, MarkdownBlock, parse_blocks,
    parse_inline_spans, parse_markdown_link_dest,
};
pub use math::{AccentKind, MathNode, MathTextStyle, format_inline_math_unicode, parse_latex_math};
pub use outline::{
    OutlineFilterRow, OutlineItem, active_outline_index, extract_outline, filter_outline_indices,
    remap_collapsed_offsets, shift_collapsed_offsets, strip_inline_markdown,
    update_outline_incremental,
};
pub use reorder::{
    EditorBlockDropTarget, EditorBlockMoveOutcome, EditorDragKind, EditorDragSource,
    EditorDragUnit, EditorDropItem, LineRangeMovePlan, OutlineDropPosition, OutlineMoveOutcome,
    OutlineMovePreview, OutlineSectionMovePlan, build_editor_drop_items, editor_drag_unit_at_block,
    frontmatter_end_line, is_block_aligned_line, is_outline_item_draggable,
    normalize_editor_drop_target, outline_subtree_end, permute_outline_index, plan_move_line_range,
    plan_outline_section_move, preview_editor_block_move, preview_outline_section_move,
    resolve_editor_drag_source,
};
pub use search::{
    FindMatch, FindOptions, FuzzyMatch, QuickOpenCandidate, compile_find_regex,
    expand_replacement_for_match, find_matches, find_matches_rope, fuzzy_match_subsequence,
    rank_quick_open_paths, replace_all_in_rope, replace_all_in_text, replace_all_with_options,
    validate_find_options,
};
pub use smart_edit::{strip_markdown_to_plain_text, visible_line_content_start};
pub use stats::{DocumentStats, compute_stats, compute_stats_rope};
pub use table_edit::{TableAlign, TableModel};

#[cfg(test)]
mod tests {
    use super::*;
    use std::ops::Range;

    #[test]
    fn instant_render_hides_and_reveals_markers_losslessly() {
        let line = "Hello **世界** and [ZeroView](https://zeroview.dev)!";
        // Caret outside spans (offset 1) -> markers collapsed
        let inactive =
            ProjectedLine::project(line, 0, 0, false, &Selection::collapsed(1), false, 0);
        assert_eq!(inactive.display_text, "Hello 世界 and ZeroView!");
        // Clicking 'Z' in ZeroView (display offset 15) maps back to buffer offset 20 (`[ZeroView...` -> index 20 is 'Z')
        let z_disp = inactive.display_text.find("ZeroView").unwrap();
        let z_buf = inactive.display_to_buffer(z_disp);
        assert_eq!(&line[z_buf..z_buf + 8], "ZeroView");
        assert_eq!(inactive.buffer_to_display(z_buf), z_disp);

        // Caret inside `**世界**` (offset 9) -> bold markers revealed, link stays collapsed
        let active_bold =
            ProjectedLine::project(line, 0, 0, false, &Selection::collapsed(9), false, 0);
        assert_eq!(active_bold.display_text, "Hello **世界** and ZeroView!");
        assert!(active_bold.markers_revealed);
    }

    #[test]
    fn heading_prefix_collapses_when_inactive_and_reveals_on_caret() {
        let line = "## Architecture Overview";
        let inactive =
            ProjectedLine::project(line, 0, 3, true, &Selection::collapsed(100), false, 3);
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
        assert!(
            doc.blocks
                .iter()
                .any(|b| matches!(b.kind, BlockKind::Table { .. }))
        );
        assert!(doc.blocks.iter().any(
            |b| matches!(b.kind, BlockKind::CodeBlock { lang: Some(ref l), .. } if l == "rust")
        ));
    }

    #[test]
    fn task_toggle_and_undo_redo_work() {
        let mut doc = Document::new(1, "- [ ] Write Rust", None);
        let task_idx = doc
            .blocks
            .iter()
            .position(|b| {
                matches!(
                    b.kind,
                    BlockKind::ListItem {
                        task: Some(false),
                        ..
                    }
                )
            })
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
    fn table_move_row_and_col_reorders_cells() {
        let mut model = TableModel::empty(3, 3);
        model.headers = vec!["A".into(), "B".into(), "C".into()];
        model.rows = vec![
            vec!["a1".into(), "b1".into(), "c1".into()],
            vec!["a2".into(), "b2".into(), "c2".into()],
        ];
        model.move_row(0, 1);
        assert_eq!(model.rows[0][0], "a2");
        assert_eq!(model.rows[1][0], "a1");
        model.move_col(2, 0);
        assert_eq!(model.headers, vec!["C", "A", "B"]);
        assert_eq!(model.rows[0], vec!["c2", "a2", "b2"]);
        // 越界调用是安全的空操作
        model.move_col(9, 0);
        model.move_row(9, 0);
        assert_eq!(model.headers, vec!["C", "A", "B"]);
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

    #[test]
    fn parses_html_blocks_and_inline_html_cleanly() {
        let md = "<div align=\"center\">\n  <h1>ZeroView</h1>\n  <p>Hello <b>World</b> &amp; <code>Rust</code></p>\n</div>\n\nNormal line with <kbd>Ctrl+B</kbd> and <a href=\"https://rust-lang.org\">link</a>.\n";
        let doc = Document::new(1, md, None);
        assert!(matches!(doc.blocks[0].kind, BlockKind::HtmlBlock { .. }));
        assert_eq!(doc.outline.len(), 1);
        assert_eq!(doc.outline[0].title, "ZeroView");

        if let BlockKind::HtmlBlock { raw } = &doc.blocks[0].kind {
            let nodes = parse_html_nodes(raw);
            assert_eq!(nodes.len(), 1);
            if let HtmlNode::Element { tag, .. } = &nodes[0] {
                assert_eq!(tag, "div");
                assert_eq!(nodes[0].align(), HtmlAlign::Center);
            } else {
                panic!("expected div element");
            }
        }

        let line = "Press <kbd>Ctrl+B</kbd> and <a href=\"https://rust-lang.org\">link</a>!";
        let wysiwyg = ProjectedLine::project_with_options(
            line,
            0,
            &Selection::collapsed(10),
            LineProjectionOpts {
                hide_prefix_when_inactive: true,
                ..Default::default()
            },
        );
        assert_eq!(wysiwyg.display_text, "Press Ctrl+B and link!");
        assert!(!wysiwyg.markers_revealed);
        assert!(wysiwyg.runs.iter().any(|r| r.style.code));
        assert!(
            wysiwyg
                .runs
                .iter()
                .any(|r| r.style.link_url.as_deref() == Some("https://rust-lang.org"))
        );

        let cjk_html = parse_html_nodes("<p>中文文本与 <kbd>Ctrl+B</kbd> 和 3 &lt; 5 混排</p>");
        assert_eq!(cjk_html.len(), 1);
        assert_eq!(cjk_html[0].plain_text(), "中文文本与 Ctrl+B 和 3 < 5 混排");
    }

    #[test]
    fn parses_picture_div_center_and_nested_badge_links() {
        let md = "<div align=\"center\">\n\n<picture>\n  <img src=\"assets/logo.png\" width=\"320px\" alt=\"OpenSpace Logo\">\n</picture>\n\n## Title\n\n[![Agents](https://img.shields.io/badge/Agents-Claude-99C9BF.svg)](https://modelcontextprotocol.io/)\n\n</div>\n";
        let doc = Document::new(1, md, None);
        assert!(matches!(doc.blocks[0].kind, BlockKind::HtmlBlock { .. }));
        if let BlockKind::HtmlBlock { raw } = &doc.blocks[0].kind {
            let nodes = parse_html_nodes(raw);
            assert_eq!(nodes.len(), 1);
            assert_eq!(nodes[0].align(), HtmlAlign::Center);
            if let HtmlNode::Element { children, .. } = &nodes[0] {
                assert!(
                    children
                        .iter()
                        .any(|c| matches!(c, HtmlNode::Element { tag, .. } if tag == "picture"))
                );
            } else {
                panic!("expected root div");
            }
        }

        let badge = "[![Agents](https://img.shields.io/badge/Agents-Claude-99C9BF.svg)](https://modelcontextprotocol.io/)";
        let wysiwyg = ProjectedLine::project_with_options(
            badge,
            0,
            &Selection::collapsed(0),
            LineProjectionOpts {
                hide_prefix_when_inactive: true,
                ..Default::default()
            },
        );
        assert_eq!(wysiwyg.display_text, "Agents");
        assert_eq!(
            wysiwyg.runs[0].style.link_url.as_deref(),
            Some("https://modelcontextprotocol.io/")
        );
    }

    #[test]
    fn parses_and_formats_latex_math() {
        let eq = r"E = mc^2 \quad \Longrightarrow \quad \int_{-\infty}^{\infty} e^{-x^2}\,dx = \sqrt{\pi}";
        let ast = parse_latex_math(eq);
        assert!(matches!(ast, MathNode::Row(ref items) if items.len() > 8));

        let frac_ast = parse_latex_math(r"\frac{a+b}{c_1} + \sqrt[3]{x}");
        assert!(matches!(frac_ast, MathNode::Row(_)));

        let mat_ast = parse_latex_math(r"\begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix}");
        assert!(
            matches!(mat_ast, MathNode::Matrix { ref rows, .. } if rows.len() == 2 && rows[0].len() == 2)
        );

        let inline_pretty = format_inline_math_unicode(r"\alpha^2 + \beta_i \leq \sqrt{\pi}");
        assert!(inline_pretty.contains('α'));
        assert!(inline_pretty.contains('²'));
        assert!(inline_pretty.contains('ᵢ'));
        assert!(inline_pretty.contains('≤'));
        assert!(inline_pretty.contains("√π"));
    }

    #[test]
    fn inline_math_projects_unicode_and_maps_offsets() {
        let line = r"Area is $A = \pi r^2$ end";
        let inactive =
            ProjectedLine::project(line, 0, 0, false, &Selection::collapsed(1), false, 0);
        assert_eq!(inactive.display_text, "Area is A = πr² end");
        let end_disp = inactive.display_text.find("end").unwrap();
        let end_buf = inactive.display_to_buffer(end_disp);
        assert_eq!(&line[end_buf..end_buf + 3], "end");
        assert_eq!(inactive.buffer_to_display(end_buf), end_disp);

        // Moving caret inside `$...$` reveals editable LaTeX
        let math_pos = line.find(r"\pi").unwrap();
        let active =
            ProjectedLine::project(line, 0, 0, false, &Selection::collapsed(math_pos), false, 0);
        assert_eq!(active.display_text, line);
    }

    #[test]
    fn cursor_and_selection_reveal_inline_and_heading_markdown() {
        let heading = "## Title **bold**";
        let heading_opts = LineProjectionOpts {
            prefix_marker_len: 3,
            hide_prefix_when_inactive: true,
            source_mode: false,
            inline_parse_start_rel: 3,
            reveal_prefix_on_cursor: true,
            reveal_inline_on_cursor: true,
        };
        let off_line = Selection::collapsed(heading.len() + 5);
        let h_inactive = ProjectedLine::project_with_options(heading, 0, &off_line, heading_opts);
        assert_eq!(h_inactive.display_text, "Title bold");

        let caret_on_title = Selection::collapsed(5);
        let h_line_active =
            ProjectedLine::project_with_options(heading, 0, &caret_on_title, heading_opts);
        assert_eq!(h_line_active.display_text, "## Title bold");

        let caret_on_bold = Selection::collapsed(heading.find("bold").unwrap() + 1);
        let h_span_active =
            ProjectedLine::project_with_options(heading, 0, &caret_on_bold, heading_opts);
        assert_eq!(h_span_active.display_text, "## Title **bold**");

        let list_line = "- item [link](https://example.com) and **strong**";
        let list_opts = LineProjectionOpts {
            prefix_marker_len: 2,
            hide_prefix_when_inactive: true,
            source_mode: false,
            inline_parse_start_rel: 2,
            reveal_prefix_on_cursor: false,
            reveal_inline_on_cursor: true,
        };
        let caret_in_link = Selection::collapsed(list_line.find("link").unwrap() + 1);
        let l_active = ProjectedLine::project_with_options(list_line, 0, &caret_in_link, list_opts);
        assert_eq!(
            l_active.display_text,
            "item [link](https://example.com) and strong"
        );

        let sel_both = Selection {
            anchor: list_line.find("link").unwrap(),
            head: list_line.len(),
        };
        let l_sel = ProjectedLine::project_with_options(list_line, 0, &sel_both, list_opts);
        assert_eq!(
            l_sel.display_text,
            "item [link](https://example.com) and **strong**"
        );
    }

    #[test]
    fn virtual_title_overrides_untitled_fallback() {
        let plain = Document::new(1, "", None);
        assert_eq!(plain.title(), "Untitled.md");

        let readme = Document::new(2, "# ZeroView", None).with_virtual_title("README.md");
        assert_eq!(readme.title(), "README.md");
        assert!(readme.path.is_none());
    }

    #[test]
    fn dirty_flag_clears_when_content_reverts_to_saved() {
        let mut doc = Document::new(1, "first\nsecond", None);
        assert!(!doc.dirty);

        // 追加后撤销回保存点，不再算未保存；重做后又算未保存。
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text("!");
        assert!(doc.dirty);
        assert!(doc.undo());
        assert!(!doc.dirty);
        assert!(doc.redo());
        assert!(doc.dirty);

        // 手动敲一个字再删掉，同样回到保存点。
        doc.undo();
        doc.set_cursor(0, false);
        doc.insert_text("x");
        assert!(doc.dirty);
        doc.set_cursor(0, false);
        doc.delete_forward();
        assert!(!doc.dirty);
    }

    #[test]
    fn saving_moves_the_dirty_baseline() {
        let dir = std::env::temp_dir().join(format!("zeroview-dirty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("dirty.md");
        std::fs::write(&path, "hello").unwrap();

        let mut doc = Document::open_file(1, &path).unwrap();
        assert!(!doc.dirty);
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text(" world");
        assert!(doc.dirty);

        doc.save().unwrap();
        assert!(!doc.dirty);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello world");

        // 保存后再撤销回上一次内容，依然算未保存。
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), "hello");
        assert!(doc.dirty);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn follows_external_file_modifications() {
        let dir = std::env::temp_dir().join(format!("zeroview-reload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("external.md");
        std::fs::write(&path, "first\n").unwrap();

        let mut doc = Document::open_file(1, &path).unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Unchanged);

        // 外部改写：没有本地修改时直接跟随磁盘内容。
        std::fs::write(&path, "second\n").unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Reloaded);
        assert_eq!(doc.buffer.text(), "second\n");
        assert!(!doc.dirty);

        // 自己保存写盘后不能被当成外部修改。
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text("local\n");
        doc.save().unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Unchanged);
        assert!(!doc.dirty);

        // 有未保存修改时保留本地内容，只报告一次冲突。
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text("edit\n");
        std::fs::write(&path, "external change\n").unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
        assert!(doc.buffer.text().ends_with("edit\n"));
        assert!(doc.dirty);
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Unchanged);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn tracks_external_deletion_and_restoration() {
        let dir = std::env::temp_dir().join(format!("zeroview-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("note.md");
        std::fs::write(&path, "hello\n").unwrap();

        let mut doc = Document::open_file(1, &path).unwrap();
        assert!(!doc.disk_missing);
        assert!(!doc.dirty);

        // 磁盘文件被外部删除：首次返回 Missing 并标脏，重复轮询不再刷屏。
        std::fs::remove_file(&path).unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Missing);
        assert!(doc.disk_missing);
        assert!(doc.dirty);
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Unchanged);

        // 缺失期间即便本地编辑后撤销回原点，dirty 仍保持 true。
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text("!");
        assert!(doc.undo());
        assert!(doc.disk_missing);
        assert!(doc.dirty);

        // 磁盘文件以原内容恢复：自动清除缺失标记并回到干净态。
        std::fs::write(&path, "hello\n").unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Restored);
        assert!(!doc.disk_missing);
        assert!(!doc.dirty);

        // 再次删除后由外部以新内容写回（且本地无未保存修改）：直接重载并清标。
        std::fs::remove_file(&path).unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Missing);
        std::fs::write(&path, "recreated\n").unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Reloaded);
        assert!(!doc.disk_missing);
        assert!(!doc.dirty);
        assert_eq!(doc.buffer.text(), "recreated\n");

        // 再次删除后本地也做了修改：新版本出现时报 Conflict 并保留本地内容；手动保存可写回。
        std::fs::remove_file(&path).unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Missing);
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text("mine\n");
        std::fs::write(&path, "theirs\n").unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
        assert!(!doc.disk_missing);
        assert!(doc.dirty);
        assert!(doc.buffer.text().ends_with("mine\n"));

        std::fs::remove_file(&path).unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Missing);
        assert!(doc.disk_missing);
        doc.save().unwrap();
        assert!(!doc.disk_missing);
        assert!(!doc.dirty);
        assert!(path.exists());

        // 删除后本地存在未撤销修改，若磁盘又以删除前原内容恢复（与本地缓冲不一致），
        // 必须报 Conflict、清除缺失标记、保持 dirty 且保留本地修改，后续轮询返回 Unchanged。
        let original_content = doc.buffer.text();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Missing);
        assert!(doc.disk_missing);
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text("unsaved\n");
        assert!(doc.dirty);
        std::fs::write(&path, &original_content).unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
        assert!(!doc.disk_missing);
        assert!(doc.dirty);
        assert_eq!(doc.buffer.text(), format!("{original_content}unsaved\n"));
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Unchanged);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn async_save_preserves_dirty_flag_when_edited_in_flight() {
        let dir = std::env::temp_dir().join(format!("zeroview-async-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("async.md");
        std::fs::write(&path, "initial").unwrap();

        let mut doc = Document::open_file(1, &path).unwrap();
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text(" v1");
        assert!(doc.dirty);

        let payload = doc.prepare_async_save().expect("should build payload");
        // 模拟后台写盘期间用户继续编辑文档
        doc.insert_text(" v2");
        let stamp = save_rope_to_disk(&payload.path, &payload.rope, payload.file_format).unwrap();
        doc.finish_async_save(
            payload.revision,
            payload.saved_len,
            payload.saved_hash,
            Some(stamp),
        );

        assert_eq!(std::fs::read_to_string(&path).unwrap(), "initial v1");
        assert!(doc.dirty, "写盘期间新增编辑必须继续保持未保存标记");

        // 无并发新编辑时提交写盘应清除 dirty
        let payload2 = doc.prepare_async_save().expect("should build payload2");
        let stamp2 =
            save_rope_to_disk(&payload2.path, &payload2.rope, payload2.file_format).unwrap();
        doc.finish_async_save(
            payload2.revision,
            payload2.saved_len,
            payload2.saved_hash,
            Some(stamp2),
        );
        assert!(!doc.dirty);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "initial v1 v2");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn async_disk_probe_detects_change_and_missing() {
        let dir = std::env::temp_dir().join(format!("zeroview-async-probe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("probe.md");
        std::fs::write(&path, "hello").unwrap();

        let mut doc = Document::open_file(1, &path).unwrap();
        let (p, stamp, was_missing) = doc.disk_probe_args().unwrap();
        assert!(matches!(
            probe_external_file_change(&p, stamp, was_missing),
            DiskProbeResult::Unchanged
        ));

        std::fs::write(&path, "updated\r\nline").unwrap();
        let res = probe_external_file_change(&p, stamp, was_missing);
        assert_eq!(doc.apply_disk_probe(res), ReloadOutcome::Reloaded);
        assert_eq!(doc.buffer.text(), "updated\nline");

        std::fs::remove_file(&path).unwrap();
        let (p2, stamp2, was_missing2) = doc.disk_probe_args().unwrap();
        let res2 = probe_external_file_change(&p2, stamp2, was_missing2);
        assert_eq!(doc.apply_disk_probe(res2), ReloadOutcome::Missing);
        assert!(doc.disk_missing);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn binary_search_match_and_outline_navigation_match_boundaries() {
        let matches = vec![
            FindMatch { range: 10..14 },
            FindMatch { range: 25..29 },
            FindMatch { range: 50..54 },
        ];
        assert_eq!(search::next_match_index(&matches, 0), Some(0));
        assert_eq!(search::next_match_index(&matches, 10), Some(0));
        assert_eq!(search::next_match_index(&matches, 11), Some(1));
        assert_eq!(search::next_match_index(&matches, 51), Some(0));

        assert_eq!(search::prev_match_index(&matches, 0), Some(2));
        assert_eq!(search::prev_match_index(&matches, 10), Some(2));
        assert_eq!(search::prev_match_index(&matches, 11), Some(0));
        assert_eq!(search::prev_match_index(&matches, 51), Some(2));

        let items = vec![
            OutlineItem {
                block_index: 0,
                level: 1,
                title: "A".into(),
                byte_offset: 10,
                line: 1,
            },
            OutlineItem {
                block_index: 2,
                level: 2,
                title: "B".into(),
                byte_offset: 40,
                line: 3,
            },
        ];
        assert_eq!(active_outline_index(&items, 5), None);
        assert_eq!(active_outline_index(&items, 10), Some(0));
        assert_eq!(active_outline_index(&items, 39), Some(0));
        assert_eq!(active_outline_index(&items, 40), Some(1));
        assert_eq!(active_outline_index(&items, 200), Some(1));
    }

    #[test]
    fn find_matches_rope_supports_literal_case_whole_word_and_regex() {
        let rope = ropey::Rope::from_str("Alpha alpha alpha1 _alpha ALPHA\n");
        let literal = find_matches_rope(
            &rope,
            &FindOptions {
                query: "alpha".into(),
                case_sensitive: true,
                whole_word: false,
                use_regex: false,
            },
        )
        .unwrap();
        assert_eq!(literal.len(), 3);

        let whole_ci = find_matches_rope(
            &rope,
            &FindOptions {
                query: "alpha".into(),
                case_sensitive: false,
                whole_word: true,
                use_regex: false,
            },
        )
        .unwrap();
        assert_eq!(whole_ci.len(), 3);

        let regex = find_matches_rope(
            &rope,
            &FindOptions {
                query: r"alpha\d+".into(),
                case_sensitive: true,
                whole_word: false,
                use_regex: true,
            },
        )
        .unwrap();
        assert_eq!(regex.len(), 1);
    }

    #[test]
    fn async_stats_ignores_stale_revision_and_applies_current() {
        let big = "word ".repeat((STATS_ASYNC_THRESHOLD_BYTES / 5) + 16);
        let mut doc = Document::new(1, &big, None);
        assert!(!doc.should_compute_stats_async());

        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text(" tail");
        assert!(doc.should_compute_stats_async());
        let (rev1, rope1) = doc.prepare_async_stats().expect("should prepare rev1");
        let stats1 = compute_stats_rope(&rope1);

        // 后台统计期间发生第二次编辑：旧版本号必须被拒绝
        doc.insert_text(" more");
        assert!(!doc.apply_async_stats(rev1, stats1));
        assert!(doc.stats_are_stale());

        let (rev2, rope2) = doc.prepare_async_stats().expect("should prepare rev2");
        let stats2 = compute_stats_rope(&rope2);
        assert!(doc.apply_async_stats(rev2, stats2));
        assert!(!doc.stats_are_stale());
        assert_eq!(doc.stats, stats2);
    }

    #[test]
    fn incremental_outline_and_undo_redo_match_full_reparse() {
        let sample =
            "# Title 1\n\nParagraph A\n\n<div>\n<h2>HTML H2</h2>\n</div>\n\n## Title 2\n\nTail\n";
        let mut doc = Document::new(1, sample, None);

        // 在普通段落中编辑（含换行增块、删除减块、修改标题）
        let p_pos = doc.buffer.text().find("Paragraph A").unwrap();
        doc.set_cursor(p_pos, false);
        doc.insert_text("Prefix ");
        assert_eq!(doc.outline, extract_outline(&doc.blocks));
        assert!(doc.last_block_edit.is_some());

        doc.insert_text("\n### Inserted H3\n");
        assert_eq!(doc.outline, extract_outline(&doc.blocks));

        // 撤销与重做应走增量重解析且大纲与全量提取完全一致
        assert!(doc.undo());
        assert_eq!(doc.outline, extract_outline(&doc.blocks));
        assert!(doc.undo());
        assert_eq!(doc.outline, extract_outline(&doc.blocks));
        assert!(doc.redo());
        assert_eq!(doc.outline, extract_outline(&doc.blocks));
        assert!(doc.redo());
        assert_eq!(doc.outline, extract_outline(&doc.blocks));
    }

    #[test]
    fn linear_replace_all_handles_many_matches_and_preserves_undo() {
        let mut doc = Document::new(1, &"foo bar foo baz\n".repeat(200), None);
        let opts = FindOptions {
            query: "foo".into(),
            case_sensitive: true,
            whole_word: false,
            use_regex: false,
        };
        let (count, replaced) = replace_all_in_rope(&doc.buffer.rope_snapshot(), &opts, "quux")
            .unwrap()
            .unwrap();
        assert_eq!(count, 400);
        assert!(replaced.starts_with("quux bar quux baz\n"));

        let rev = doc.edit_revision;
        assert!(!doc.apply_replaced_full_text(rev + 1, &replaced));
        assert!(doc.apply_replaced_full_text(rev, &replaced));
        assert!(!doc.buffer.text().contains("foo"));
        assert!(doc.undo());
        assert!(doc.buffer.text().starts_with("foo bar foo baz\n"));
    }

    #[test]
    fn incremental_formatting_and_in_place_match_replace_work() {
        let mut doc = Document::new(1, "# Head\n\n- [ ] task item\n\nhello world hello\n", None);
        // 切换任务复选框走增量解析
        let task_ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, BlockKind::ListItem { task: Some(_), .. }))
            .unwrap();
        assert!(doc.toggle_task_block(task_ix));
        assert!(doc.last_block_edit.is_some());
        assert!(doc.buffer.text().contains("- [x] task item"));

        // 选中 "world" 加粗并再取消加粗，均走增量解析
        let w_pos = doc.buffer.text().find("world").unwrap();
        doc.selection = Selection::new(w_pos, w_pos + 5);
        doc.toggle_inline_wrap("**");
        assert!(doc.last_block_edit.is_some());
        assert!(doc.buffer.text().contains("**world**"));
        doc.toggle_inline_wrap("**");
        assert!(!doc.buffer.text().contains("**world**"));

        // 插入链接走增量解析
        doc.insert_link();
        assert!(doc.last_block_edit.is_some());
        assert!(doc.buffer.text().contains("[world](https://)"));

        // 基于已有匹配列表原地单处替换
        let opts = FindOptions {
            query: "hello".into(),
            case_sensitive: true,
            whole_word: false,
            use_regex: false,
        };
        let matches = doc.find_all(&opts).unwrap();
        assert_eq!(matches.len(), 2);
        doc.selection = Selection::new(matches[0].range.start, matches[0].range.end);
        let (idx, delta) = doc
            .replace_current_in_matches(&matches, &opts, "greetings")
            .unwrap()
            .unwrap();
        assert_eq!(idx, 0);
        assert_eq!(delta, "greetings".len() as isize - "hello".len() as isize);
        assert!(doc.buffer.text().contains("greetings"));
    }

    #[test]
    fn ultra_long_line_skips_inline_parse_and_clips_display_window() {
        // 构造 40KB 超长单行（含 Markdown 标记与多字节汉字），验证：
        // 1) parse_inline_spans 在超过 8KB 时自动跳过复杂行内嵌套解析；
        // 2) ProjectedLine 在超过 16KB 时自动按光标邻域开窗裁剪且双向映射精准。
        let chunk = "数据**加粗**`code`[link](https://example.com) ";
        let repeat_n = (40 * 1024) / chunk.len() + 2;
        let long_line = chunk.repeat(repeat_n);
        assert!(long_line.len() > DISPLAY_LINE_MAX_BYTES * 2);
        assert!(parse_inline_spans(&long_line, 0).is_empty());

        // 光标在行中段（约 20KB 处），应围绕光标开窗且两侧均有省略提示
        let mut mid = long_line.len() / 2;
        while !long_line.is_char_boundary(mid) {
            mid += 1;
        }
        let proj =
            ProjectedLine::project(&long_line, 0, 0, false, &Selection::collapsed(mid), true, 0);
        assert!(proj.is_long_line_clipped);
        assert!(proj.display_text.len() <= DISPLAY_LINE_MAX_BYTES + 256);
        assert!(proj.display_text.starts_with("… "));
        assert!(proj.display_text.contains("行过长，已折叠剩余"));

        // 校验光标位置的双向映射精确无偏移（按完整 UTF-8 字符比较）
        let disp_at_mid = proj.buffer_to_display(mid);
        assert_eq!(proj.display_to_buffer(disp_at_mid), mid);
        let ch_len = long_line[mid..].chars().next().unwrap().len_utf8();
        assert_eq!(
            &long_line[mid..mid + ch_len],
            &proj.display_text[disp_at_mid..disp_at_mid + ch_len]
        );
    }

    #[test]
    fn staged_large_file_open_protects_until_full_snapshot_loaded() {
        let tmp_dir = std::env::temp_dir();
        let path = tmp_dir.join(format!(
            "zeroview_staged_test_{}_{}.md",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));

        // 构造略大于 STAGED_OPEN_THRESHOLD_BYTES（4MB）的 Markdown 测试文件
        let unit = "## Section Title\n这是一段用于测试超大文件两阶段流式秒开的中文段落内容。\n\n";
        let repeat_n = (STAGED_OPEN_THRESHOLD_BYTES as usize) / unit.len() + 16;
        let mut full_content = String::with_capacity(repeat_n * unit.len() + 64);
        for _ in 0..repeat_n {
            full_content.push_str(unit);
        }
        full_content.push_str("## TAIL_MARKER_END\n");
        std::fs::write(&path, &full_content).unwrap();

        let opened = Document::open_file_staged(7, &path).unwrap();
        let (mut doc, total_bytes) = match opened {
            StagedOpenResult::Preview { doc, total_bytes } => (doc, total_bytes),
            StagedOpenResult::Complete(_) => panic!("4MB+ 文件应触发两阶段首屏预览"),
        };
        assert_eq!(total_bytes as usize, full_content.len());
        assert!(doc.is_loading_full);
        assert_eq!(doc.loading_total_bytes, Some(total_bytes));
        assert!(doc.buffer.len_bytes() <= STAGED_OPEN_PREVIEW_BYTES);
        assert!(!doc.buffer.text().contains("TAIL_MARKER_END"));

        // 预览加载阶段严禁写盘、禁止修改正文、跳过外部变更探针
        assert!(doc.prepare_async_save().is_none());
        assert!(doc.disk_probe_args().is_none());
        assert!(doc.save().is_err());
        let preview_len = doc.buffer.len_bytes();
        doc.insert_text("SHOULD_NOT_INSERT");
        assert_eq!(doc.buffer.len_bytes(), preview_len);

        // 模拟阶段 2：I/O 池读字节 + 计算池解析 + 主线程 O(1) 切换
        let (stamp, raw_bytes) = read_disk_bytes_with_stamp(&path).unwrap();
        let snapshot = parse_disk_snapshot_bytes(&raw_bytes);
        doc.finish_staged_load(stamp, snapshot);

        assert!(!doc.is_loading_full);
        assert!(doc.loading_total_bytes.is_none());
        assert_eq!(doc.buffer.len_bytes(), full_content.len());
        assert!(doc.buffer.text().ends_with("## TAIL_MARKER_END\n"));
        assert!(doc.prepare_async_save().is_some());

        // 恢复编辑能力
        doc.selection = Selection::collapsed(0);
        doc.insert_text("OK ");
        assert!(doc.buffer.text().starts_with("OK "));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ime_composition_does_not_pollute_undo_or_redo_and_commits_atomically() {
        let mut doc = Document::new(1, "hello ", None);
        doc.set_cursor(6, false);
        // 先制造一条可重做历史，验证组合态不会清空 redo_stack
        doc.insert_text("world");
        assert!(doc.undo());
        assert!(doc.buffer.can_redo());
        assert!(!doc.dirty);

        // 模拟拼音逐步预编辑：n -> ni -> nih -> nihao
        for pre in ["n", "ni", "nih", "nihao"] {
            let marked = doc.update_composition(None, pre);
            assert_eq!(marked, Some(6..(6 + pre.len())));
            assert!(doc.is_composing());
            assert!(doc.buffer.can_redo(), "组合态不应清空 redo_stack");
            assert!(!doc.dirty, "组合未上屏前不应污染 dirty 标志");
        }

        // 取消组合（预编辑清零且原选区为空）：完全恢复且不入 Undo
        assert_eq!(doc.update_composition(None, ""), None);
        assert!(!doc.is_composing());
        assert_eq!(doc.buffer.text(), "hello ");
        assert!(!doc.dirty);
        assert!(doc.buffer.can_redo());
        assert!(!doc.buffer.can_undo());

        // 再次组合并上屏提交：仅产生 1 条 Undo 记录
        doc.update_composition(None, "ni");
        doc.update_composition(None, "nihao");
        doc.commit_composition(None, "你好", CoalesceKind::None);
        assert!(!doc.is_composing());
        assert_eq!(doc.buffer.text(), "hello 你好");
        assert!(doc.dirty);

        // 仅需一次 Undo 即整词回退，不出现拼音残留
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), "hello ");
        assert!(!doc.buffer.can_undo());
    }

    #[test]
    fn ime_composition_replacing_selection_and_clearing_records_single_delete() {
        let mut doc = Document::new(1, "abc def", None);
        doc.selection = Selection::new(0, 3); // 选中 "abc"
        doc.update_composition(None, "n");
        assert_eq!(doc.buffer.text(), "n def");
        // 用户退格删空预编辑：原选中文本已被删，应压入 1 条单次删除记录以便 Undo 找回 "abc"
        assert_eq!(doc.update_composition(None, ""), None);
        assert!(!doc.is_composing());
        assert_eq!(doc.buffer.text(), " def");
        assert!(doc.dirty);
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), "abc def");
    }

    #[test]
    fn utf16_offset_in_str_handles_ascii_cjk_and_surrogate_pairs() {
        let s = "A你😀B";
        assert_eq!(utf16_offset_in_str(s, 0), 0);
        assert_eq!(utf16_offset_in_str(s, 1), 1); // 'A' (1 utf16, 1 byte)
        assert_eq!(utf16_offset_in_str(s, 2), 4); // '你' (1 utf16, 3 bytes)
        assert_eq!(utf16_offset_in_str(s, 4), 8); // '😀' (2 utf16, 4 bytes)
        assert_eq!(utf16_offset_in_str(s, 5), 9); // 'B' (1 utf16, 1 byte)
        assert_eq!(utf16_offset_in_str(s, 99), s.len()); // 越界钳位
    }

    #[test]
    fn word_range_and_line_select_and_delete_helpers_work() {
        let buf = TextBuffer::from_text("hello foo_bar  中文!\nsecond");
        // 选中英文与下划线标识符
        let r_hello = buf.word_range_at(2);
        assert_eq!(buf.slice_string(r_hello), "hello");
        let r_ident = buf.word_range_at(9); // 'o' in foo_bar
        assert_eq!(buf.slice_string(r_ident), "foo_bar");
        let r_ws = buf.word_range_at(14); // 连续空白
        assert_eq!(buf.slice_string(r_ws), "  ");
        let r_line = buf.line_select_range(2);
        assert_eq!(buf.slice_string(r_line), "hello foo_bar  中文!");

        let mut doc = Document::new(1, "alpha beta gamma", None);
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.delete_word_backward();
        assert_eq!(doc.buffer.text(), "alpha beta ");
        doc.delete_to_line_start();
        assert_eq!(doc.buffer.text(), "");
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), "alpha beta ");
    }

    #[test]
    fn ime_composition_is_committed_before_direct_edits_and_save() {
        // 组合态中调用 delete_forward：应先提交当前预编辑，再删除目标字符，且 Undo 顺序正确
        let mut doc = Document::new(1, "hello ", None);
        doc.set_cursor(6, false);
        doc.update_composition(None, "nihao");
        assert!(doc.is_composing());
        doc.set_cursor(6, false);
        doc.delete_forward();
        assert!(!doc.is_composing());
        assert_eq!(doc.buffer.text(), "hello ihao");
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), "hello nihao");
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), "hello ");

        // 组合态中调用 insert_text：应先提交预编辑再插入字符，不导致 composition 偏移错乱
        doc.set_cursor(6, false);
        doc.update_composition(None, "ni");
        assert!(doc.is_composing());
        doc.insert_text("!");
        assert!(!doc.is_composing());
        assert_eq!(doc.buffer.text(), "hello ni!");
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), "hello ni");
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), "hello ");

        // 组合态中调用 save：写盘前应先提交当前预编辑并结束组合态
        let path = std::env::temp_dir().join(format!(
            "zeroview_ime_save_test_{}_{}.md",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let mut file_doc = Document::new(2, "hi ", Some(path.clone()));
        file_doc.set_cursor(3, false);
        file_doc.update_composition(None, "abc");
        assert!(file_doc.is_composing());
        file_doc.save().unwrap();
        assert!(!file_doc.is_composing());
        assert!(!file_doc.dirty);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hi abc");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn split_styled_runs_precisely_slices_by_overlay_ranges() {
        let line = "Hello **world** test";
        let sel = Selection::collapsed(0);
        let live_opts = LineProjectionOpts {
            reveal_prefix_on_cursor: true,
            reveal_inline_on_cursor: true,
            ..Default::default()
        };
        let proj = ProjectedLine::project_with_options(line, 100, &sel, live_opts);
        // 原始 runs: "Hello " (100..106), "world" (108..113, bold), " test" (115..120)
        // 用跨越第 1 个和第 2 个 run 的 overlay [102..111] 切分
        let split = split_styled_runs(&proj.runs, std::slice::from_ref(&(102..111)));
        let slices: Vec<(Range<usize>, &str, bool)> = split
            .iter()
            .map(|r| {
                (
                    r.buffer_range.clone(),
                    &proj.display_text[r.display_range.clone()],
                    r.style.bold,
                )
            })
            .collect();
        assert_eq!(
            slices,
            vec![
                (100..102, "He", false),
                (102..106, "llo ", false),
                (108..111, "wor", true),
                (111..113, "ld", true),
                (115..120, " test", false),
            ]
        );
        for r in &split {
            assert_eq!(r.display_range.len(), r.buffer_range.len());
        }

        // 空 overlay 切片或空字节区间（如 102..102）应保持原 runs 不变
        assert_eq!(split_styled_runs(&proj.runs, &[]), proj.runs);
        assert_eq!(
            split_styled_runs(&proj.runs, std::slice::from_ref(&(102..102))),
            proj.runs
        );

        // 重叠多区间 [101..104, 102..111, 109..112] 应正确去重排序切分
        let multi = split_styled_runs(&proj.runs, &[101..104, 102..111, 109..112]);
        let multi_slices: Vec<(Range<usize>, &str, bool)> = multi
            .iter()
            .map(|r| {
                (
                    r.buffer_range.clone(),
                    &proj.display_text[r.display_range.clone()],
                    r.style.bold,
                )
            })
            .collect();
        assert_eq!(
            multi_slices,
            vec![
                (100..101, "H", false),
                (101..102, "e", false),
                (102..104, "ll", false),
                (104..106, "o ", false),
                (108..109, "w", true),
                (109..111, "or", true),
                (111..112, "l", true),
                (112..113, "d", true),
                (115..120, " test", false),
            ]
        );
    }

    #[test]
    fn split_styled_runs_preserves_collapsed_math_runs() {
        let sel = Selection::collapsed(0);
        let live_opts = LineProjectionOpts {
            reveal_prefix_on_cursor: true,
            reveal_inline_on_cursor: true,
            ..Default::default()
        };

        // 等长替换型折叠公式：`a^2` (3 字节) -> `a²` (3 字节)，不得按字节切入 `'²'` 中间
        let line = "x $a^2$ y";
        let proj = ProjectedLine::project_with_options(line, 0, &sel, live_opts);
        let split = split_styled_runs(&proj.runs, std::slice::from_ref(&(3..5)));
        let math_slices: Vec<&str> = split
            .iter()
            .filter_map(|r| {
                // 所有返回 Run 的 display_range 必须为合法 UTF-8 切片（不会 panic）
                let s = &proj.display_text[r.display_range.clone()];
                r.style.math.then_some(s)
            })
            .collect();
        assert_eq!(math_slices, vec!["a²"]);

        // 不等长替换型折叠公式：`\pi` (3 字节) -> `π` (2 字节)，保持整体不切分
        let pi_line = r"x $\pi$ y";
        let pi_proj = ProjectedLine::project_with_options(pi_line, 0, &sel, live_opts);
        let pi_split = split_styled_runs(&pi_proj.runs, std::slice::from_ref(&(4..5)));
        let pi_math_runs: Vec<&StyledRun> = pi_split.iter().filter(|r| r.style.math).collect();
        assert_eq!(pi_math_runs.len(), 1);
        assert_eq!(pi_math_runs[0].buffer_range, 3..6);
        assert_eq!(
            &pi_proj.display_text[pi_math_runs[0].display_range.clone()],
            "π"
        );
        for r in &pi_split {
            let _ = &pi_proj.display_text[r.display_range.clone()];
        }
    }

    #[test]
    fn preserves_all_encodings_and_line_endings_on_save_roundtrip() {
        let dir = std::env::temp_dir().join(format!("zeroview-fmt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let sample = "# 标题 Title\n第二行 🚀\n第三行 end";
        let formats = [
            FileFormat {
                encoding: FileEncoding::Utf8,
                line_ending: LineEnding::Lf,
            },
            FileFormat {
                encoding: FileEncoding::Utf8,
                line_ending: LineEnding::Crlf,
            },
            FileFormat {
                encoding: FileEncoding::Utf8Bom,
                line_ending: LineEnding::Lf,
            },
            FileFormat {
                encoding: FileEncoding::Utf8Bom,
                line_ending: LineEnding::Crlf,
            },
            FileFormat {
                encoding: FileEncoding::Utf16Le,
                line_ending: LineEnding::Lf,
            },
            FileFormat {
                encoding: FileEncoding::Utf16Le,
                line_ending: LineEnding::Crlf,
            },
            FileFormat {
                encoding: FileEncoding::Utf16Be,
                line_ending: LineEnding::Lf,
            },
            FileFormat {
                encoding: FileEncoding::Utf16Be,
                line_ending: LineEnding::Crlf,
            },
            FileFormat {
                encoding: FileEncoding::Gb18030,
                line_ending: LineEnding::Lf,
            },
            FileFormat {
                encoding: FileEncoding::Gb18030,
                line_ending: LineEnding::Crlf,
            },
        ];

        for (ix, fmt) in formats.iter().enumerate() {
            let path = dir.join(format!("case_{ix}.md"));
            let rope = ropey::Rope::from_str(sample);
            save_rope_to_disk(&path, &rope, *fmt).unwrap();

            let raw = std::fs::read(&path).unwrap();
            let (decoded, detected) = decode_markdown_bytes_with_format(&raw);
            assert_eq!(detected, *fmt, "case {ix} format mismatch");
            assert_eq!(decoded, sample, "case {ix} content mismatch");

            // 通过 Document::open_file 修改后再保存，验证格式仍保持不变
            let mut doc = Document::open_file(ix as u64 + 1, &path).unwrap();
            assert_eq!(doc.file_format, *fmt);
            doc.set_cursor(doc.buffer.len_bytes(), false);
            doc.insert_text("\n第四行");
            doc.save().unwrap();
            let raw2 = std::fs::read(&path).unwrap();
            let (decoded2, detected2) = decode_markdown_bytes_with_format(&raw2);
            assert_eq!(detected2, *fmt);
            assert_eq!(decoded2, format!("{sample}\n第四行"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_save_leaves_no_temp_files_and_preserves_symlink() {
        let dir = std::env::temp_dir().join(format!("zeroview-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let real_file = dir.join("real.md");
        std::fs::write(&real_file, "v1\n").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&real_file, std::fs::Permissions::from_mode(0o640)).unwrap();
            let link_file = dir.join("link.md");
            std::os::unix::fs::symlink(&real_file, &link_file).unwrap();

            let rope = ropey::Rope::from_str("v2\n");
            save_rope_to_disk(&link_file, &rope, FileFormat::default()).unwrap();

            assert!(
                std::fs::symlink_metadata(&link_file)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert_eq!(std::fs::read_to_string(&real_file).unwrap(), "v2\n");
            let mode = std::fs::metadata(&real_file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o640);
        }

        #[cfg(not(unix))]
        {
            let rope = ropey::Rope::from_str("v2\n");
            save_rope_to_disk(&real_file, &rope, FileFormat::default()).unwrap();
            assert_eq!(std::fs::read_to_string(&real_file).unwrap(), "v2\n");
        }

        // 目录中不应残留 .zvtmp. 临时文件
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".zvtmp."))
            .collect();
        assert!(leftovers.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn external_conflict_flag_sets_and_clears_properly() {
        let dir = std::env::temp_dir().join(format!("zeroview-conflict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("note.md");
        std::fs::write(&path, "base\n").unwrap();

        let mut doc = Document::open_file(1, &path).unwrap();
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text("local\n");
        assert!(doc.dirty);
        assert!(!doc.external_conflict);

        std::fs::write(&path, "external\r\n").unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
        assert!(doc.external_conflict);
        assert!(!doc.conflict_banner_dismissed);

        // 冲突态下撤销回原保存点，dirty 与 external_conflict 必须仍保持 true
        doc.conflict_banner_dismissed = true;
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), "base\n");
        assert!(doc.external_conflict);
        assert!(doc.dirty, "冲突态下撤销回原基线也不得误清 dirty");

        // 存在本地未保存修改且已收起提示条时，二次外部改写再次触发 Conflict 应重新展开提示条
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text("local2\n");
        assert!(doc.conflict_banner_dismissed);
        std::fs::write(&path, "external_v2\r\n").unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
        assert!(doc.external_conflict);
        assert!(!doc.conflict_banner_dismissed);

        // 强制重载磁盘版本后，清除冲突标记、恢复磁盘内容并同步新换行格式
        let (stamp, snap) = load_full_disk_snapshot(&path).unwrap();
        doc.force_replace_with_disk_snapshot(stamp, snap);
        assert!(!doc.external_conflict);
        assert!(!doc.conflict_banner_dismissed);
        assert!(!doc.dirty);
        assert_eq!(doc.buffer.text(), "external_v2\n");
        assert_eq!(doc.file_format.line_ending, LineEnding::Crlf);

        // 再次制造冲突并通过手动保存清除冲突
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text("mine\n");
        std::fs::write(&path, "external2\r\n").unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
        assert!(doc.external_conflict);
        doc.save().unwrap();
        assert!(!doc.external_conflict);
        assert!(!doc.dirty);

        // 再次制造冲突并通过异步写盘 finish_async_save 清除冲突标记
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text("async_mine\n");
        std::fs::write(&path, "external3\r\n").unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
        assert!(doc.external_conflict);
        doc.conflict_banner_dismissed = true;
        let payload = doc.prepare_async_save().unwrap();
        let async_stamp =
            save_rope_to_disk(&payload.path, &payload.rope, payload.file_format).unwrap();
        doc.finish_async_save(
            payload.revision,
            payload.saved_len,
            payload.saved_hash,
            Some(async_stamp),
        );
        assert!(!doc.external_conflict);
        assert!(!doc.conflict_banner_dismissed);
        assert!(!doc.dirty);

        // 冲突态异步写盘期间产生并发新编辑：finish_async_save 应清除旧冲突标记但保留 dirty
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text("inflight_base\n");
        std::fs::write(&path, "external4\r\n").unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
        assert!(doc.external_conflict);
        let payload2 = doc.prepare_async_save().unwrap();
        doc.insert_text("inflight_extra\n");
        let async_stamp2 =
            save_rope_to_disk(&payload2.path, &payload2.rope, payload2.file_format).unwrap();
        doc.finish_async_save(
            payload2.revision,
            payload2.saved_len,
            payload2.saved_hash,
            Some(async_stamp2),
        );
        assert!(!doc.external_conflict);
        assert!(!doc.conflict_banner_dismissed);
        assert!(doc.dirty);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_save_handles_long_multibyte_filename_without_nametoolong() {
        let dir = std::env::temp_dir().join(format!("zeroview-longname-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 覆盖接近 255 字符/字节上限的超长 ASCII 文件名（拼接临时后缀后将超出 255）及多字节中文文件名
        for long_name in [
            format!("{}.md", "a".repeat(240)),
            format!("{}.md", "长".repeat(78)),
        ] {
            let path = dir.join(&long_name);
            let rope = ropey::Rope::from_str("# 长文件名测试\n");
            save_rope_to_disk(&path, &rope, FileFormat::default()).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "# 长文件名测试\n");
        }

        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".zvtmp."))
            .collect();
        assert!(leftovers.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gb18030_large_multibyte_crlf_handles_output_full_cleanly() {
        let dir = std::env::temp_dir().join(format!("zeroview-gb-large-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("large_gb18030.md");

        // 构造超过 8192 字节输出缓冲区的多字节中文 + Emoji + 换行文本，覆盖多 chunk 与 OutputFull 分段写盘
        let unit = "中文多字节内容 🚀 测试行\n";
        let large_text = unit.repeat(900);
        let rope = ropey::Rope::from_str(&large_text);
        let fmt = FileFormat {
            encoding: FileEncoding::Gb18030,
            line_ending: LineEnding::Crlf,
        };
        save_rope_to_disk(&path, &rope, fmt).unwrap();

        let raw = std::fs::read(&path).unwrap();
        assert!(raw.len() > 8192 * 2);
        let (decoded, detected) = decode_markdown_bytes_with_format(&raw);
        assert_eq!(detected, fmt);
        assert_eq!(decoded, large_text);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn whole_word_search_handles_symbols_and_validates_regex() {
        let text = "use C++ and myC++ and foo() and bar_foo()";
        let cpp = FindOptions {
            query: "C++".into(),
            case_sensitive: true,
            whole_word: true,
            use_regex: false,
        };
        let m = find_matches(text, &cpp).unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(&text[m[0].range.clone()], "C++");
        assert_eq!(m[0].range.start, 4);

        let call = FindOptions {
            query: "foo()".into(),
            case_sensitive: true,
            whole_word: true,
            use_regex: false,
        };
        let m2 = find_matches(text, &call).unwrap();
        assert_eq!(m2.len(), 1);
        assert_eq!(m2[0].range.start, 22);

        let bad = FindOptions {
            query: "[unclosed".into(),
            use_regex: true,
            ..FindOptions::default()
        };
        assert!(validate_find_options(&bad).is_err());
    }

    #[test]
    fn regex_replacement_expands_capture_groups_for_single_and_all() {
        let opts = FindOptions {
            query: r"(\w+)-(\d+)".into(),
            case_sensitive: true,
            whole_word: false,
            use_regex: true,
        };
        let text = "item-12 and box-34";
        let (count, replaced) = replace_all_with_options(text, &opts, "$2:$1")
            .unwrap()
            .unwrap();
        assert_eq!(count, 2);
        assert_eq!(replaced, "12:item and 34:box");

        let mut doc = Document::new(1, text, None);
        let matches = doc.find_all(&opts).unwrap();
        doc.jump_next_match(&matches);
        let (ix, delta) = doc
            .replace_current_in_matches(&matches, &opts, "$2:$1")
            .unwrap()
            .unwrap();
        assert_eq!(ix, 0);
        assert_eq!(delta, 0);
        assert_eq!(doc.buffer.text(), "12:item and box-34");
    }

    #[test]
    fn fuzzy_match_and_quick_open_ranking_prioritize_filename_and_recency() {
        let m = fuzzy_match_subsequence("zvd", "ZeroViewDoc.md").unwrap();
        assert_eq!(m.matched_char_indices, vec![0, 4, 8]);
        assert!(fuzzy_match_subsequence("xyz", "ZeroViewDoc.md").is_none());

        let cn = fuzzy_match_subsequence("笔记", "工作笔记摘要.md").unwrap();
        assert_eq!(cn.matched_char_indices, vec![2, 3]);

        let root = std::path::Path::new("/ws");
        let paths = vec![
            std::path::PathBuf::from("/ws/arch/notes.md"),
            std::path::PathBuf::from("/ws/docs/architecture.md"),
            std::path::PathBuf::from("/ws/docs/arch.md"),
        ];
        let recents = vec![std::path::PathBuf::from("/ws/docs/architecture.md")];
        let ranked = rank_quick_open_paths("arch", &paths, Some(root), &recents, 10);
        assert_eq!(ranked.len(), 3);
        // 文件名命中（docs/arch.md、docs/architecture.md）必须排在仅目录命中（arch/notes.md）之前
        assert_ne!(ranked[0].path, paths[0]);
        assert_eq!(ranked[2].path, paths[0]);
        assert!(!ranked[0].name_highlights.is_empty());
    }

    #[test]
    fn find_and_replace_edge_cases_handle_symbols_named_groups_and_zero_width_regex() {
        // 纯符号全词匹配 `->` 与正则非法校验
        let arrow_opts = FindOptions {
            query: "->".into(),
            case_sensitive: true,
            whole_word: true,
            use_regex: false,
        };
        assert!(validate_find_options(&arrow_opts).is_ok());
        let arrow_matches = find_matches("a->b and -> end", &arrow_opts).unwrap();
        assert_eq!(arrow_matches.len(), 2);

        let empty_opts = FindOptions::default();
        assert!(validate_find_options(&empty_opts).is_ok());
        assert!(compile_find_regex(&empty_opts).is_err());

        // 非正则模式不得展开 `$1`
        let literal_opts = FindOptions {
            query: "foo".into(),
            case_sensitive: true,
            whole_word: false,
            use_regex: false,
        };
        assert_eq!(
            expand_replacement_for_match("foo", 0..3, &literal_opts, "$1$$").unwrap(),
            "$1$$"
        );

        // 命名捕获组 `${key}` 与 `$$` 字面美元符展开，以及 Rope 批量替换
        let named_opts = FindOptions {
            query: r"(?P<k>[a-z]+)=(?P<v>\d+)".into(),
            case_sensitive: true,
            whole_word: false,
            use_regex: true,
        };
        let rope = ropey::Rope::from_str("x=10, y=20");
        let (cnt, replaced) = replace_all_in_rope(&rope, &named_opts, "${v}->$$${k}")
            .unwrap()
            .unwrap();
        assert_eq!(cnt, 2);
        assert_eq!(replaced, "10->$x, 20->$y");

        // 零宽正则（如 `^`）不应死循环或产生空区间替换
        let zero_opts = FindOptions {
            query: "^".into(),
            case_sensitive: true,
            whole_word: false,
            use_regex: true,
        };
        assert!(
            replace_all_with_options("abc", &zero_opts, "X")
                .unwrap()
                .is_none()
        );

        // 非法区间（反向或越界）报错，使用 Range { start, end } 避开 clippy::reversed_empty_ranges
        let rev_range = std::ops::Range { start: 3, end: 1 };
        assert!(expand_replacement_for_match("abcd", rev_range, &named_opts, "$1").is_err());

        // 非正则模式入口同样校验反转、越界与非 UTF-8 字符边界
        assert!(expand_replacement_for_match("中文", 0..1, &literal_opts, "x").is_err());
        assert!(expand_replacement_for_match("中文", 0..99, &literal_opts, "x").is_err());
        let rev_cn = std::ops::Range { start: 3, end: 0 };
        assert!(expand_replacement_for_match("中文", rev_cn, &literal_opts, "x").is_err());
    }

    #[test]
    fn multiline_regex_single_replace_handles_anchors_word_boundaries_and_multiline_captures() {
        let md = "prefix line\nkey_1 = val_a\nkey_2 = val_b\nsuffix line\n";
        let mut doc = Document::new(1, md, None);
        let line_opts = FindOptions {
            query: r"^(\bkey_\d+\b)\s*=\s*(\w+)$".into(),
            case_sensitive: true,
            whole_word: false,
            use_regex: true,
        };
        let matches = doc.find_all(&line_opts).unwrap();
        assert_eq!(matches.len(), 2);
        doc.selection = Selection::new(matches[1].range.start, matches[1].range.end);
        let (ix, _) = doc
            .replace_current_in_matches(&matches, &line_opts, "$2 <- $1")
            .unwrap()
            .unwrap();
        assert_eq!(ix, 1);
        assert_eq!(
            doc.buffer.text(),
            "prefix line\nkey_1 = val_a\nval_b <- key_2\nsuffix line\n"
        );

        let multi_md = "header\n## Alpha\nBody 1\n## Beta\nBody 2\nfooter\n";
        let mut doc2 = Document::new(2, multi_md, None);
        let cross_opts = FindOptions {
            query: r"(?m)^## (\w+)\n(Body \d+)$".into(),
            case_sensitive: true,
            whole_word: false,
            use_regex: true,
        };
        let m2 = doc2.find_all(&cross_opts).unwrap();
        assert_eq!(m2.len(), 2);
        doc2.selection = Selection::new(m2[0].range.start, m2[0].range.end);
        let (ix2, _) = doc2
            .replace_current_in_matches(&m2, &cross_opts, "### $1: $2")
            .unwrap()
            .unwrap();
        assert_eq!(ix2, 0);
        assert_eq!(
            doc2.buffer.text(),
            "header\n### Alpha: Body 1\n## Beta\nBody 2\nfooter\n"
        );

        let anchor_md = "alpha\nbeta\ngamma";
        let mut doc3 = Document::new(3, anchor_md, None);
        let z_opts = FindOptions {
            query: r"(gamma)\z".into(),
            case_sensitive: true,
            whole_word: false,
            use_regex: true,
        };
        let mz = doc3.find_all(&z_opts).unwrap();
        assert_eq!(mz.len(), 1);
        doc3.selection = Selection::new(mz[0].range.start, mz[0].range.end);
        doc3.replace_current_in_matches(&mz, &z_opts, "[$1]")
            .unwrap()
            .unwrap();
        assert_eq!(doc3.buffer.text(), "alpha\nbeta\n[gamma]");
    }

    #[test]
    fn fuzzy_match_and_quick_open_handle_consecutive_empty_cross_dir_and_long_paths() {
        // 连续命中优先于分散词首命中
        let m = fuzzy_match_subsequence("doc", "d_o_c_doc.md").unwrap();
        assert_eq!(m.matched_char_indices, vec![6, 7, 8]);

        // 空查询返回 0 分与空索引
        let empty = fuzzy_match_subsequence("", "anything.md").unwrap();
        assert_eq!(empty.score, 0);
        assert!(empty.matched_char_indices.is_empty());

        // 超长路径触发贪心退化路径 (> 512 字符)
        let long_target = format!("{}ZeroView.md", "a/".repeat(270));
        let long_hit = fuzzy_match_subsequence("zv", &long_target).unwrap();
        assert_eq!(long_hit.matched_char_indices.len(), 2);

        // 跨目录 + 文件名混合模糊命中："darch" 命中 "docs/arch.md"
        let root = std::path::Path::new("/ws");
        let paths = vec![
            std::path::PathBuf::from("/ws/zeta.md"),
            std::path::PathBuf::from("/ws/docs/arch.md"),
            std::path::PathBuf::from("/ws/alpha.md"),
        ];
        let cross = rank_quick_open_paths("darch", &paths, Some(root), &[], 10);
        assert_eq!(cross.len(), 1);
        assert_eq!(cross[0].display_name, "arch.md");
        assert_eq!(cross[0].rel_dir, "docs");
        assert_eq!(cross[0].dir_highlights, vec![0]);
        assert_eq!(cross[0].name_highlights, vec![0, 1, 2, 3]);

        // 空查询优先最近打开，再按相对路径字典序，并遵守 limit 截断
        let recents = vec![std::path::PathBuf::from("/ws/zeta.md")];
        let empty_ranked = rank_quick_open_paths("", &paths, Some(root), &recents, 2);
        assert_eq!(empty_ranked.len(), 2);
        assert_eq!(empty_ranked[0].path, paths[0]); // zeta.md 在 recents 中排第一
        assert_eq!(empty_ranked[1].path, paths[2]); // alpha.md 字典序排在 docs/arch.md 之前
    }

    #[test]
    fn outline_collapsed_offsets_stay_synced_across_edits_undo_and_full_reparse() {
        let mut doc = Document::new(1, "intro\n# 第一章\n## 细节\n# 第二章\n正文\n", None);
        let h1_off = doc.outline[0].byte_offset;
        assert!(doc.toggle_outline_collapsed(h1_off));
        assert!(doc.outline_collapsed.contains(&h1_off));

        // 在折叠标题上方插入多行文字，增量解析应平移折叠偏移而不展开
        doc.set_cursor(0, false);
        doc.insert_text("前置段落第一行\n前置段落第二行\n");
        let new_h1_off = doc.outline[0].byte_offset;
        assert!(new_h1_off > h1_off);
        assert!(doc.outline_collapsed.contains(&new_h1_off));
        assert_eq!(doc.outline_collapsed.len(), 1);

        // Undo 回去后偏移自动还原
        assert!(doc.undo());
        assert!(doc.outline_collapsed.contains(&h1_off));

        // 全量替换触发全量重解析时按签名重映射保留折叠态
        let opts = FindOptions {
            query: "intro".into(),
            case_sensitive: true,
            ..FindOptions::default()
        };
        assert_eq!(doc.replace_all_matches(&opts, "longer_intro"), 1);
        let mapped_off = doc.outline[0].byte_offset;
        assert!(doc.outline_collapsed.contains(&mapped_off));

        // 撤销全量替换后折叠偏移应还原为 `h1_off`
        assert!(doc.undo());
        assert!(doc.outline_collapsed.contains(&h1_off));
        assert!(doc.redo());
        assert!(doc.outline_collapsed.contains(&mapped_off));

        // 全部折叠与全部展开
        doc.expand_all_outline();
        assert!(doc.outline_collapsed.is_empty());
        doc.collapse_all_outline();
        assert!(doc.outline_collapsed.contains(&mapped_off));

        // 编辑折叠标题自身文本时应保持折叠；删除该标题时自动清理失效偏移
        let h1_end = doc.blocks[doc.outline[0].block_index].range.end;
        doc.set_cursor(h1_end, false);
        doc.insert_text("（修订）");
        assert!(doc.outline_collapsed.contains(&mapped_off));
        let updated_end = doc.blocks[doc.outline[0].block_index].range.end;
        doc.replace_range(mapped_off..updated_end, "普通段落", CoalesceKind::None);
        assert!(!doc.outline_collapsed.contains(&mapped_off));
    }

    #[test]
    fn document_outline_strips_inline_markdown_in_atx_headings() {
        let doc = Document::new(
            1,
            "# **架构** 与 [设计文档](https://example.com) `v2`\n## <span>细节</span>\n",
            None,
        );
        assert_eq!(doc.outline.len(), 2);
        assert_eq!(doc.outline[0].title, "架构 与 设计文档 v2");
        assert_eq!(doc.outline[1].title, "细节");
    }

    #[test]
    fn replace_current_in_matches_rejects_stale_or_invalid_ranges_and_validates_options() {
        // 1. 过期/错位区间（内容不匹配、反向区间、越界区间、非 UTF-8 字符边界）必须返回 None 且缓冲不变
        let original = "中文 alpha foobar foo\n";
        let mut doc = Document::new(1, original, None);
        let literal_opts = FindOptions {
            query: "foo".into(),
            case_sensitive: true,
            whole_word: false,
            use_regex: false,
        };
        let wrong_text_matches = vec![FindMatch { range: 7..10 }]; // "alp"
        assert_eq!(
            doc.replace_current_in_matches(&wrong_text_matches, &literal_opts, "BAR"),
            Ok(None)
        );
        assert_eq!(doc.buffer.text(), original);

        let rev_range = std::ops::Range { start: 10, end: 7 };
        assert_eq!(
            doc.replace_current_in_matches(&[FindMatch { range: rev_range }], &literal_opts, "BAR"),
            Ok(None)
        );
        assert_eq!(doc.buffer.text(), original);

        assert_eq!(
            doc.replace_current_in_matches(&[FindMatch { range: 0..999 }], &literal_opts, "BAR"),
            Ok(None)
        );
        assert_eq!(doc.buffer.text(), original);

        // "中" 为 3 字节 (0..3)，1..4 落在 UTF-8 字符内部，必须拒绝
        assert_eq!(
            doc.replace_current_in_matches(&[FindMatch { range: 1..4 }], &literal_opts, "BAR"),
            Ok(None)
        );
        assert_eq!(doc.buffer.text(), original);

        // 2. 区分大小写与全词边界校验：即使区间内容字面相同，不符合大小写或全词边界也必须拒绝
        let whole_opts = FindOptions {
            query: "foo".into(),
            case_sensitive: true,
            whole_word: true,
            use_regex: false,
        };
        let foobar_pos = original.find("foobar").unwrap();
        let stale_non_word = vec![FindMatch {
            range: foobar_pos..(foobar_pos + 3),
        }];
        assert_eq!(
            doc.replace_current_in_matches(&stale_non_word, &whole_opts, "qux"),
            Ok(None)
        );
        assert_eq!(doc.buffer.text(), original);

        // 正常全词匹配应成功替换
        let word_pos = original.rfind("foo").unwrap();
        let valid_word = vec![FindMatch {
            range: word_pos..(word_pos + 3),
        }];
        doc.selection = Selection::new(word_pos, word_pos + 3);
        let res = doc
            .replace_current_in_matches(&valid_word, &whole_opts, "qux")
            .unwrap();
        assert_eq!(res, Some((0, 0)));
        assert_eq!(doc.buffer.text(), "中文 alpha foobar qux\n");

        // 3. 大小写不敏感匹配校验：敏感模式拒绝 "Foo"，不敏感模式正常替换
        let mut doc_ci = Document::new(2, "prefix Foo suffix", None);
        let foo_range = 7..10;
        let ci_matches = vec![FindMatch {
            range: foo_range.clone(),
        }];
        doc_ci.selection = Selection::new(foo_range.start, foo_range.end);
        assert_eq!(
            doc_ci.replace_current_in_matches(&ci_matches, &literal_opts, "baz"),
            Ok(None)
        );
        assert_eq!(doc_ci.buffer.text(), "prefix Foo suffix");

        let ci_opts = FindOptions {
            query: "foo".into(),
            case_sensitive: false,
            whole_word: true,
            use_regex: false,
        };
        let ci_res = doc_ci
            .replace_current_in_matches(&ci_matches, &ci_opts, "baz")
            .unwrap();
        assert_eq!(ci_res, Some((0, 0)));
        assert_eq!(doc_ci.buffer.text(), "prefix baz suffix");

        // 4. 正则模式传入过期区间同样拒绝改写
        let mut doc_re = Document::new(3, "item-xx", None);
        let re_opts = FindOptions {
            query: r"item-\d+".into(),
            case_sensitive: true,
            whole_word: false,
            use_regex: true,
        };
        assert_eq!(
            doc_re.replace_current_in_matches(&[FindMatch { range: 0..7 }], &re_opts, "ok"),
            Ok(None)
        );
        assert_eq!(doc_re.buffer.text(), "item-xx");
    }

    #[test]
    fn smart_type_auto_pairs_wraps_skips_and_upgrades_correctly() {
        // 1. 空行自动配对 + 升级 **|** + 跳过闭合 **bold**|
        let mut doc = Document::new(1, "", None);
        assert!(doc.try_smart_type_char('*'));
        assert_eq!(doc.buffer.text(), "**");
        assert_eq!(doc.cursor_byte(), 1);
        assert!(doc.try_smart_type_char('*'));
        assert_eq!(doc.buffer.text(), "****");
        assert_eq!(doc.cursor_byte(), 2);
        doc.insert_text("bold");
        assert_eq!(doc.buffer.text(), "**bold**");
        assert_eq!(doc.cursor_byte(), 6);
        // 连续两次按 * 必须跳出，绝不能误触发升级
        assert!(doc.try_smart_type_char('*'));
        assert_eq!(doc.buffer.text(), "**bold**");
        assert_eq!(doc.cursor_byte(), 7);
        assert!(doc.try_smart_type_char('*'));
        assert_eq!(doc.buffer.text(), "**bold**");
        assert_eq!(doc.cursor_byte(), 8);

        // 2. 选区包裹保留内文选区
        let mut doc = Document::new(2, "hello world", None);
        doc.selection = Selection { anchor: 0, head: 5 };
        assert!(doc.try_smart_type_char('('));
        assert_eq!(doc.buffer.text(), "(hello) world");
        assert_eq!(doc.selection.range(), 1..6);

        // 3. 英文词内与转义字符保护 + 代码块内禁用 Markdown 标记配对
        let mut doc = Document::new(3, "foo", None);
        doc.set_cursor(3, false);
        assert!(!doc.try_smart_type_char('_'));
        let mut doc = Document::new(4, "\\", None);
        doc.set_cursor(1, false);
        assert!(!doc.try_smart_type_char('('));
        let mut code = Document::new(5, "```rust\nlet x = \n```", None);
        let pos = code.buffer.text().find("= ").unwrap() + 2;
        code.set_cursor(pos, false);
        assert!(!code.try_smart_type_char('*'));
        assert!(code.try_smart_type_char('('));
        assert_eq!(code.buffer.text(), "```rust\nlet x = ()\n```");
    }

    #[test]
    fn smart_backspace_deletes_pairs_and_steps_out_nested_list_and_quote() {
        // 成对退格
        let mut doc = Document::new(1, "()", None);
        doc.set_cursor(1, false);
        doc.backspace();
        assert_eq!(doc.buffer.text(), "");

        // 任务列表 -> 普通列表 -> 缩进降级 -> 正文
        let mut doc = Document::new(2, "  - [ ] task", None);
        doc.set_cursor(8, false);
        doc.backspace();
        assert_eq!(doc.buffer.text(), "  - task");
        doc.backspace();
        assert_eq!(doc.buffer.text(), "- task");
        doc.backspace();
        assert_eq!(doc.buffer.text(), "task");

        // 多级引用逐级退层
        let mut doc = Document::new(3, "> > nested", None);
        doc.set_cursor(4, false);
        doc.backspace();
        assert_eq!(doc.buffer.text(), "> nested");
        doc.backspace();
        assert_eq!(doc.buffer.text(), "nested");
    }

    #[test]
    fn smart_enter_closes_fences_indents_code_and_fixes_nested_quote() {
        // 围栏自动闭合
        let mut doc = Document::new(1, "```rust", None);
        doc.set_cursor(7, false);
        doc.smart_enter();
        assert_eq!(doc.buffer.text(), "```rust\n\n```");
        assert_eq!(doc.cursor_byte(), 8);

        // 已有闭合围栏不重复插入
        let mut doc = Document::new(2, "```rust\nlet a = 1;\n```", None);
        doc.set_cursor(7, false);
        doc.smart_enter();
        assert_eq!(doc.buffer.text(), "```rust\n\nlet a = 1;\n```");

        // 数学块围栏闭合
        let mut math = Document::new(3, "$$", None);
        math.set_cursor(2, false);
        math.smart_enter();
        assert_eq!(math.buffer.text(), "$$\n\n$$");
        assert_eq!(math.cursor_byte(), 3);

        // 代码块自动继承前导缩进
        let mut code = Document::new(4, "```rust\n    let x = 1;\n```", None);
        let end_of_line = code.buffer.text().find("1;").unwrap() + 2;
        code.set_cursor(end_of_line, false);
        code.smart_enter();
        assert_eq!(code.buffer.text(), "```rust\n    let x = 1;\n    \n```");

        // 多级引用回车生成 "> > " 且空行逐级退层
        let mut q = Document::new(5, "> > hi", None);
        q.set_cursor(6, false);
        q.smart_enter();
        assert_eq!(q.buffer.text(), "> > hi\n> > ");
        q.smart_enter();
        assert_eq!(q.buffer.text(), "> > hi\n> ");
        q.smart_enter();
        assert_eq!(q.buffer.text(), "> > hi\n");
    }

    #[test]
    fn smart_soft_break_multiline_indent_prefix_navigation_and_plain_strip() {
        // Shift+Enter
        let mut p = Document::new(1, "hello", None);
        p.set_cursor(5, false);
        p.smart_soft_break();
        assert_eq!(p.buffer.text(), "hello  \n");

        let mut li = Document::new(2, "- item", None);
        li.set_cursor(6, false);
        li.smart_soft_break();
        assert_eq!(li.buffer.text(), "- item\n  ");

        // 多行 Tab / Shift+Tab 缩进与行首钳位
        let mut m = Document::new(3, "aaa\n\nbbb", None);
        m.selection = Selection { anchor: 0, head: 8 };
        m.indent_selection();
        assert_eq!(m.buffer.text(), "  aaa\n\n  bbb");
        m.outdent_selection();
        assert_eq!(m.buffer.text(), "aaa\n\nbbb");

        // 单行行首 Shift+Tab 不退回上一行
        let mut s = Document::new(4, "line1\n  line2", None);
        s.set_cursor(6, false); // line2 的 line_start
        s.outdent_selection();
        assert_eq!(s.buffer.text(), "line1\nline2");
        assert_eq!(s.cursor_byte(), 6);

        // 隐藏前缀导航避让
        let mut h = Document::new(5, "top\n## 标题", None);
        let content_start = visible_line_content_start(&h, 1);
        assert_eq!(content_start, 7); // "top\n## ".len()
        h.set_cursor(h.buffer.len_bytes(), false);
        assert_eq!(h.smart_home_offset(), 7);
        h.set_cursor(7, false);
        assert_eq!(h.smart_move_left_offset(false), 3); // 跳到 "top" 行尾
        h.set_cursor(3, false);
        assert_eq!(h.smart_move_right_offset(false), 7); // 跳过 "## " 直接进正文

        // 纯文本剥离
        let plain =
            strip_markdown_to_plain_text("## **标题**\n- [x] 看 [文档](https://a.test)\n> `code`");
        assert_eq!(plain, "标题\n看 文档\ncode");
    }

    #[test]
    fn html_to_markdown_converts_rich_document_structures() {
        let html = r#"
        <html><head><title>Ignored</title><style>.a{}</style></head>
        <body>
          <h1>Hello &ldquo;World&rdquo;</h1>
          <p>这是一段 <strong>加粗</strong>、<em>斜体</em>、<del>删除</del>、<mark>高亮</mark> 与 <code>a `b` c</code>，
          带 <a href="https://example.com/a(1)">链接</a> 和 <img src="pic.png" alt="示例图" />。</p>
          <ul>
            <li><input type="checkbox" checked /> 已完成</li>
            <li>父项<ul><li>子项</li></ul></li>
          </ul>
          <blockquote><p>引用第一行<br/>引用第二行</p></blockquote>
          <pre><code class="language-rust">fn main() {
    println!("hi");
}</code></pre>
          <table>
            <thead><tr><th>列A</th><th>列B</th></tr></thead>
            <tbody><tr><td>a|b</td><td>第1行<br>第2行</td></tr></tbody>
          </table>
          <noscript>不要出现</noscript>
          <svg><text>也不要出现</text></svg>
        </body></html>"#;

        let md = html_to_markdown_if_rich(html).expect("富文本 HTML 应成功转换");
        assert!(md.contains("# Hello “World”"));
        assert!(md.contains("**加粗**"));
        assert!(md.contains("*斜体*"));
        assert!(md.contains("~~删除~~"));
        assert!(md.contains("==高亮=="));
        assert!(md.contains("``a `b` c``"));
        assert!(
            md.contains("[链接](https://example.com/a%281%29)")
                || md.contains("[链接](https://example.com/a\\(1\\))")
        );
        assert!(md.contains("![示例图](pic.png)"));
        assert!(md.contains("- [x] 已完成"));
        assert!(md.contains("  - 子项"));
        assert!(md.contains("```rust\nfn main() {\n    println!(\"hi\");\n}\n```"));
        assert!(md.contains("| 列A | 列B |"));
        assert!(md.contains("a\\|b"));
        assert!(md.contains("第1行<br>第2行"));
        assert!(!md.contains("不要出现"));
        assert!(!md.contains("也不要出现"));
        assert!(!md.contains("Ignored"));
    }

    #[test]
    fn ide_plain_code_html_falls_back_to_none_and_url_paste_wraps_selection() {
        // 典型 VS Code / 终端带颜色 span 的纯代码 HTML，不含语义标签，应退回纯文本
        let ide_html = r#"<meta charset='utf-8'><div style="color:#d4d4d4;font-family:Menlo, monospace;"><div><span style="color:#569cd6;">let</span> x = 1;</div></div>"#;
        assert_eq!(html_to_markdown_if_rich(ide_html), None);

        // 选字贴 URL 成链
        assert_eq!(
            detect_paste_url("  https://rust-lang.org/docs  "),
            Some("https://rust-lang.org/docs")
        );
        assert_eq!(detect_paste_url("not a url"), None);
        assert_eq!(detect_paste_url("https://a.com\nhttps://b.com"), None);

        let mut doc = Document::new(1, "访问 官网 获取更多", None);
        let start = doc.buffer.text().find("官网").unwrap();
        doc.selection = Selection {
            anchor: start,
            head: start + "官网".len(),
        };
        assert!(doc.try_paste_url_on_selection("https://zeroview.dev"));
        assert_eq!(
            doc.buffer.text(),
            "访问 [官网](https://zeroview.dev) 获取更多"
        );

        // 代码块内不触发 URL 成链
        let mut code = Document::new(2, "```txt\n官网\n```", None);
        let s = code.buffer.text().find("官网").unwrap();
        code.selection = Selection {
            anchor: s,
            head: s + "官网".len(),
        };
        assert!(!code.try_paste_url_on_selection("https://zeroview.dev"));
    }

    #[test]
    fn loading_full_readonly_blocks_formatting_and_insert_without_corrupting_selection() {
        let initial = "中文段落\n- [ ] 待办事项\n\n| A | B |\n| --- | --- |\n| 1 | 2 |";
        let mut doc = Document::new(1, initial, None);
        let task_ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, BlockKind::ListItem { task: Some(_), .. }))
            .expect("应存在任务列表块");
        let table_ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, BlockKind::Table { .. }))
            .expect("应存在表格块");
        let BlockKind::Table { mut model, .. } = doc.blocks[table_ix].kind.clone() else {
            unreachable!();
        };
        model.insert_row(0);

        // 在中文字符边界上设置初始选区后切入大文件首屏只读阶段
        let expected_sel = Selection::new(0, "中文".len());
        doc.selection = expected_sel.clone();
        doc.is_loading_full = true;
        let rev_before = doc.edit_revision;

        doc.set_heading(2);
        doc.set_heading(0);
        doc.toggle_line_prefix("> ");
        doc.insert_code_block("rust");
        doc.insert_math_block();
        doc.insert_table(3, 2);
        doc.insert_hr();
        doc.insert_link();
        doc.toggle_inline_wrap("**");
        assert!(!doc.toggle_task_block(task_ix));
        assert!(!doc.update_table_block(table_ix, &model));

        // 文本、选区（未越界且未破坏 UTF-8 字符边界）、修订号与脏状态必须保持严格不变
        assert_eq!(doc.buffer.text(), initial);
        assert_eq!(doc.selection, expected_sel);
        assert!(initial.is_char_boundary(doc.selection.anchor));
        assert!(initial.is_char_boundary(doc.selection.head));
        assert_eq!(doc.edit_revision, rev_before);
        assert!(!doc.dirty);
    }

    #[test]
    fn standalone_and_inline_image_parsing_strips_titles_angle_brackets_and_multi_image_lines() {
        // 1. 独立图剥离可选标题与尖括号空格路径
        let doc1 = Document::new(
            1,
            "![封面](pic.png \"示例标题\")\n![架构](<my dir/a b.png> '说明')\n![括号](pic(1).png (含括号标题))\n![引号含括号](a.png \"图 (1)\")\n",
            None,
        );
        match &doc1.blocks[0].kind {
            BlockKind::ImageBlock { alt, url, .. } => {
                assert_eq!(alt, "封面");
                assert_eq!(url, "pic.png");
            }
            other => panic!("期望 ImageBlock，实际: {other:?}"),
        }
        match &doc1.blocks[1].kind {
            BlockKind::ImageBlock { alt, url, .. } => {
                assert_eq!(alt, "架构");
                assert_eq!(url, "my dir/a b.png");
            }
            other => panic!("期望 ImageBlock，实际: {other:?}"),
        }
        match &doc1.blocks[2].kind {
            BlockKind::ImageBlock { alt, url, .. } => {
                assert_eq!(alt, "括号");
                assert_eq!(url, "pic(1).png");
            }
            other => panic!("期望 ImageBlock，实际: {other:?}"),
        }
        match &doc1.blocks[3].kind {
            BlockKind::ImageBlock { alt, url, .. } => {
                assert_eq!(alt, "引号含括号");
                assert_eq!(url, "a.png");
            }
            other => panic!("期望 ImageBlock，实际: {other:?}"),
        }

        // 2. 同行多图与图后带文本必须回归 Paragraph，不可误判为单个 ImageBlock
        let doc2 = Document::new(2, "![a](1.png) ![b](2.png)\n![a](1.png) 后续文本\n", None);
        assert!(matches!(doc2.blocks[0].kind, BlockKind::Paragraph { .. }));
        assert!(matches!(doc2.blocks[1].kind, BlockKind::Paragraph { .. }));

        // 3. 行内图片与行内链接复用 parse_markdown_link_dest（修复尖括号空格截断与可选标题剥离）
        let line = "![a](1.png) ![b](<two pic.png> \"t\") [文档](<my docs/guide v2.md> '说明')";
        let spans = parse_inline_spans(line, 0);
        let imgs: Vec<_> = spans
            .iter()
            .filter(|s| s.kind == InlineSpanKind::Image)
            .collect();
        assert_eq!(imgs.len(), 2);
        assert_eq!(imgs[0].url.as_deref(), Some("1.png"));
        assert_eq!(imgs[1].url.as_deref(), Some("two pic.png"));
        let links: Vec<_> = spans
            .iter()
            .filter(|s| s.kind == InlineSpanKind::Link)
            .collect();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].url.as_deref(), Some("my docs/guide v2.md"));

        // 4. parse_markdown_link_dest 边界行为
        assert_eq!(parse_markdown_link_dest(""), None);
        assert_eq!(parse_markdown_link_dest("   "), None);
        assert_eq!(parse_markdown_link_dest("<a\nb.png>"), None);
        assert_eq!(parse_markdown_link_dest("a.png extra_word"), None);
        assert_eq!(parse_markdown_link_dest("a.png \"t\" extra"), None);
        assert_eq!(parse_markdown_link_dest("a(b.png"), None);
        assert_eq!(
            parse_markdown_link_dest("<C:\\Users\\nick\\my pic.png> \"win\""),
            Some((
                "C:\\Users\\nick\\my pic.png".to_string(),
                Some("win".to_string())
            ))
        );
    }

    #[test]
    fn inline_br_html_img_sub_sup_and_conflicts_parse_and_project_cleanly() {
        // 1. <br> 投影为真实 '\n'，光标移入展开对应 <br> 原文，另一处保持换行
        let line = "第一行<br>第二行<BR />第三行";
        let reveal_opts = LineProjectionOpts {
            reveal_prefix_on_cursor: true,
            reveal_inline_on_cursor: true,
            ..Default::default()
        };
        let collapsed =
            ProjectedLine::project_with_options(line, 0, &Selection::collapsed(0), reveal_opts);
        assert_eq!(collapsed.display_text, "第一行\n第二行\n第三行");
        let br_pos = line.find("<br>").unwrap() + 1;
        let expanded = ProjectedLine::project_with_options(
            line,
            0,
            &Selection::collapsed(br_pos),
            reveal_opts,
        );
        assert_eq!(expanded.display_text, "第一行<br>第二行\n第三行");
        // 嵌套加粗内 <br> 替换成 '\n' 且继承加粗样式，无重叠区间
        let bold_br = "**粗体<br>续行**";
        let bold_proj = ProjectedLine::project_with_options(
            bold_br,
            0,
            &Selection::collapsed(bold_br.len() + 5),
            reveal_opts,
        );
        assert_eq!(bold_proj.display_text, "粗体\n续行");
        assert!(bold_proj.runs.iter().all(|r| r.style.bold));
        assert!(bold_proj.runs.iter().any(|r| {
            &bold_proj.display_text[r.display_range.clone()] == "\n"
                && r.style.bold
                && r.style.is_replaced
        }));

        // 2. 段落内 <img ... />、HTML5 <img ...>、大小写与无引号属性归入 Image 且投影为可见芯片；无 src 不误吞
        let html_img_line = "前 <img src=\"a.png\" alt=\"图标\" /> 中 <IMG SRC='b.png'> 与 <img src=c.png alt=无引号> 空 <img alt=\"无源\" /> 后";
        let spans = parse_inline_spans(html_img_line, 0);
        let imgs: Vec<_> = spans
            .iter()
            .filter(|s| s.kind == InlineSpanKind::Image)
            .collect();
        assert_eq!(imgs.len(), 3);
        assert_eq!(imgs[0].url.as_deref(), Some("a.png"));
        assert_eq!(imgs[1].url.as_deref(), Some("b.png"));
        assert_eq!(imgs[2].url.as_deref(), Some("c.png"));
        // 无 src 的 <img> 不能被吞为 HtmlHidden
        assert!(!spans.iter().any(|s| s.kind == InlineSpanKind::HtmlHidden));

        let proj_img = ProjectedLine::project_with_options(
            html_img_line,
            0,
            &Selection::collapsed(0),
            LineProjectionOpts::default(),
        );
        assert!(proj_img.display_text.contains("[图标]"));
        assert!(proj_img.display_text.contains("[图片]"));
        assert!(proj_img.display_text.contains("[无引号]"));
        assert!(proj_img.display_text.contains("<img alt=\"无源\" />"));
        assert!(
            proj_img
                .runs
                .iter()
                .any(|r| r.style.inline_image && r.style.is_replaced)
        );

        // Markdown 行内图片：有 alt 保留 alt 并置 inline_image，无 alt 替换为 [图片]
        let md_img_line = "看 ![封面](cover.png) 和 ![](empty.png)";
        let proj_md_img = ProjectedLine::project_with_options(
            md_img_line,
            0,
            &Selection::collapsed(0),
            LineProjectionOpts::default(),
        );
        assert_eq!(proj_md_img.display_text, "看 封面 和 [图片]");
        assert!(proj_md_img.runs.iter().any(|r| {
            &proj_md_img.display_text[r.display_range.clone()] == "封面"
                && r.style.inline_image
                && !r.style.is_replaced
        }));
        assert!(proj_md_img.runs.iter().any(|r| {
            &proj_md_img.display_text[r.display_range.clone()] == "[图片]"
                && r.style.inline_image
                && r.style.is_replaced
        }));

        // 3. ~下标~ / ^上标^ / <sub> / <sup> Unicode 替换、中文降级与光标展开
        assert_eq!(
            try_to_unicode_subscript("0123456789+-=()aehijklmnoprstuvx").as_deref(),
            Some("₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎ₐₑₕᵢⱼₖₗₘₙₒₚᵣₛₜᵤᵥₓ")
        );
        assert_eq!(try_to_unicode_subscript("q"), None);
        assert_eq!(try_to_unicode_subscript(""), None);
        assert_eq!(
            try_to_unicode_superscript(
                "0123456789+-=()abcdefghijklmnoprstuvwxyzABDEGHIJKLMNOPRTUVW"
            )
            .as_deref(),
            Some("⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ᵃᵇᶜᵈᵉᶠᵍʰⁱʲᵏˡᵐⁿᵒᵖʳˢᵗᵘᵛʷˣʸᶻᴬᴮᴰᴱᴳᴴᴵᴶᴷᴸᴹᴺᴼᴾᴿᵀᵁⱽᵂ")
        );
        assert_eq!(try_to_unicode_superscript("q"), None);
        assert_eq!(try_to_unicode_superscript("注"), None);
        assert_eq!(try_to_unicode_superscript(""), None);

        let sub_sup = "H~2~O 与 x^2^ 与 <sub>n</sub> 与 <sup>注</sup>";
        let proj =
            ProjectedLine::project_with_options(sub_sup, 0, &Selection::collapsed(0), reveal_opts);
        assert!(proj.display_text.contains("H₂O"));
        assert!(proj.display_text.contains("x²"));
        assert!(proj.display_text.contains("ₙ"));
        assert!(proj.display_text.contains("注"));
        assert!(
            proj.runs
                .iter()
                .any(|r| r.style.superscript && !r.style.is_replaced)
        );
        assert!(
            proj.runs
                .iter()
                .any(|r| r.style.subscript && r.style.is_replaced)
        );

        // 校验任意 buffer 偏移映射到 display 均落在合法 UTF-8 字符边界
        for b in 0..=sub_sup.len() {
            if sub_sup.is_char_boundary(b) {
                let d = proj.buffer_to_display(b);
                assert!(proj.display_text.is_char_boundary(d));
            }
        }
        // 光标移入 H~2~O 展开原文
        let sub_pos = sub_sup.find('2').unwrap();
        let proj_sub_active = ProjectedLine::project_with_options(
            sub_sup,
            0,
            &Selection::collapsed(sub_pos),
            reveal_opts,
        );
        assert!(proj_sub_active.display_text.contains("H~2~O"));

        // 4. 冲突隔离验证（~~删除线~~、未闭合 ~~、[^1] 脚注、$x^2$ 公式、空白、转义、行内代码）
        let conflict = "~~删除~~ 未闭~~a~ 见[^1]和[^2] 区间 ~10 ~ 20 公式 $a^2+b^2$ 转义 \\~1~ \\^2^ 代码 `~x~ ^y^` 括号 x^a[1]^";
        let c_spans = parse_inline_spans(conflict, 0);
        assert!(
            c_spans
                .iter()
                .any(|s| s.kind == InlineSpanKind::Strikethrough)
        );
        assert!(c_spans.iter().any(|s| s.kind == InlineSpanKind::InlineMath));
        assert!(c_spans.iter().any(|s| s.kind == InlineSpanKind::InlineCode));
        assert!(
            !c_spans
                .iter()
                .any(|s| s.kind == InlineSpanKind::Superscript)
        );
        assert!(!c_spans.iter().any(|s| s.kind == InlineSpanKind::Subscript));

        // 5. 大纲剥离在 <br>/上下标/<img> 下保持整洁
        assert_eq!(strip_inline_markdown("Hello<br>World"), "Hello World");
        assert_eq!(
            strip_inline_markdown("H~2~O 与 x^2^ 与 <sup>注</sup>"),
            "H2O 与 x2 与 注"
        );
        assert_eq!(
            strip_inline_markdown("标题 <img src=\"a.png\" alt=\"图标\" />"),
            "标题 图标"
        );
    }

    #[test]
    fn set_code_block_language_updates_info_preserves_metadata_respects_readonly_and_undo() {
        let mut doc = Document::new(1, "```rust title=\"main.rs\"\nlet x = 1;\n```\n", None);
        // 把光标放到代码体 `let x = 1;` 中，验证改语言后光标随平移保持原位
        let body_pos = doc.buffer.text().find("x = 1").unwrap();
        doc.set_cursor(body_pos, false);

        assert!(doc.set_code_block_language(0, "  typescript \n ignored"));
        assert_eq!(
            doc.buffer.text(),
            "```typescript title=\"main.rs\"\nlet x = 1;\n```\n"
        );
        assert_eq!(
            doc.buffer
                .slice_string(doc.cursor_byte()..(doc.cursor_byte() + 5)),
            "x = 1"
        );

        // 相同语言返回 false 且不标脏/不写多余撤销步
        let rev_before = doc.edit_revision;
        assert!(!doc.set_code_block_language(0, "typescript"));
        assert_eq!(doc.edit_revision, rev_before);

        // 清除语言但保留尾随元信息与单空格分隔
        assert!(doc.set_code_block_language(0, ""));
        assert_eq!(
            doc.buffer.text(),
            "``` title=\"main.rs\"\nlet x = 1;\n```\n"
        );
        assert!(doc.undo());
        assert_eq!(
            doc.buffer.text(),
            "```typescript title=\"main.rs\"\nlet x = 1;\n```\n"
        );

        // 纯语言替换、清除、非法反引号拒绝、只读守卫与非代码块/越界校验
        let mut doc2 = Document::new(2, "```\nhello\n```\n段落\n", None);
        assert!(!doc2.set_code_block_language(0, ""));
        assert!(!doc2.dirty);
        assert!(!doc2.set_code_block_language(0, "rust`bad"));
        assert!(!doc2.dirty);
        assert!(doc2.set_code_block_language(0, "toml"));
        assert_eq!(doc2.buffer.text(), "```toml\nhello\n```\n段落\n");
        assert!(doc2.set_code_block_language(0, ""));
        assert_eq!(doc2.buffer.text(), "```\nhello\n```\n段落\n");
        assert!(doc2.set_code_block_language(0, "toml"));
        assert!(!doc2.set_code_block_language(1, "rust"));
        assert!(!doc2.set_code_block_language(99, "rust"));

        doc2.is_loading_full = true;
        assert!(!doc2.set_code_block_language(0, "python"));
        assert_eq!(doc2.buffer.text(), "```toml\nhello\n```\n段落\n");
    }

    #[test]
    fn equal_length_replaced_segments_keep_utf8_boundaries_and_monotonic_mapping() {
        // 1. `"![](a.g)"` (8 字节) -> `"[图片]"` (8 字节) 等长替换
        // 2. `"$a_1中\\pi$"` 中内容 `"a_1中\\pi"` (9 字节) -> `"a₁中π"` (9 字节) 等长替换
        for line in ["前 ![](a.g) 后", "值 $a_1中\\pi$ 尾"] {
            let proj = ProjectedLine::project_with_options(
                line,
                0,
                &Selection::collapsed(0),
                LineProjectionOpts::default(),
            );
            assert!(
                proj.segments.iter().any(|s| s.is_replaced),
                "行 `{line}` 应产生替换型 OffsetSegment"
            );

            // 全 buffer 字符边界遍历：映射到 display 均须合法且单调非递减
            let mut prev_disp = 0usize;
            for b in 0..=line.len() {
                if line.is_char_boundary(b) {
                    let d = proj.buffer_to_display(b);
                    assert!(
                        proj.display_text.is_char_boundary(d),
                        "buffer_to_display({b})={d} 非法 UTF-8 边界，display=`{}`",
                        proj.display_text
                    );
                    assert!(
                        d >= prev_disp,
                        "buffer_to_display 发生非单调倒退：{prev_disp} -> {d} (b={b})"
                    );
                    prev_disp = d;
                }
            }

            // 全 display 字符边界遍历：映射回 buffer 均须合法且单调非递减
            let mut prev_buf = 0usize;
            for d in 0..=proj.display_text.len() {
                if proj.display_text.is_char_boundary(d) {
                    let b = proj.display_to_buffer(d);
                    assert!(
                        line.is_char_boundary(b),
                        "display_to_buffer({d})={b} 非法 UTF-8 边界，line=`{line}`"
                    );
                    assert!(
                        b >= prev_buf,
                        "display_to_buffer 发生非单调倒退：{prev_buf} -> {b} (d={d})"
                    );
                    prev_buf = b;
                }
            }
        }
    }

    #[test]
    fn nested_badge_links_html_img_trailing_slash_sub_br_and_angle_dest_guards() {
        // 1. 徽章链接 `[![alt](img.png)](https://x.test)` 保留内层 Image 且链接优先指向外层
        let b1 = "[![alt](img.png)](https://x.test)";
        let s1 = parse_inline_spans(b1, 0);
        assert!(
            s1.iter()
                .any(|s| s.kind == InlineSpanKind::Link
                    && s.url.as_deref() == Some("https://x.test"))
        );
        assert!(
            s1.iter()
                .any(|s| s.kind == InlineSpanKind::Image && s.url.as_deref() == Some("img.png"))
        );
        let p1 = ProjectedLine::project_with_options(
            b1,
            0,
            &Selection::collapsed(0),
            LineProjectionOpts::default(),
        );
        assert_eq!(p1.display_text, "alt");
        assert_eq!(p1.runs[0].style.link_url.as_deref(), Some("https://x.test"));
        assert!(p1.runs[0].style.inline_image);

        // 2. 空 alt 徽章链接 `[![](img.png)](https://x.test)`
        let b2 = "[![](img.png)](https://x.test)";
        let s2 = parse_inline_spans(b2, 0);
        assert!(
            s2.iter()
                .any(|s| s.kind == InlineSpanKind::Image && s.url.as_deref() == Some("img.png"))
        );
        let p2 = ProjectedLine::project_with_options(
            b2,
            0,
            &Selection::collapsed(0),
            LineProjectionOpts::default(),
        );
        assert_eq!(p2.display_text, "[图片]");
        assert_eq!(p2.runs[0].style.link_url.as_deref(), Some("https://x.test"));
        assert!(p2.runs[0].style.inline_image && p2.runs[0].style.is_replaced);

        // 3. 加粗包裹图片的链接 `[**![icon](a.png)**](https://x.test)`
        let b3 = "[**![icon](a.png)**](https://x.test)";
        let s3 = parse_inline_spans(b3, 0);
        assert!(
            s3.iter()
                .any(|s| s.kind == InlineSpanKind::Image && s.url.as_deref() == Some("a.png"))
        );
        let p3 = ProjectedLine::project_with_options(
            b3,
            0,
            &Selection::collapsed(0),
            LineProjectionOpts::default(),
        );
        assert_eq!(p3.display_text, "icon");
        assert!(p3.runs[0].style.bold && p3.runs[0].style.inline_image);
        assert_eq!(p3.runs[0].style.link_url.as_deref(), Some("https://x.test"));

        // 4. HTML `<a href="https://x.test"><img src="a.png" alt="图标"></a>` 外层链接不被内层图片覆盖
        let h4 = "<a href=\"https://x.test\"><img src=\"a.png\" alt=\"图标\"></a>";
        let s4 = parse_inline_spans(h4, 0);
        assert!(
            s4.iter()
                .any(|s| s.kind == InlineSpanKind::Image && s.url.as_deref() == Some("a.png"))
        );
        let p4 = ProjectedLine::project_with_options(
            h4,
            0,
            &Selection::collapsed(0),
            LineProjectionOpts::default(),
        );
        assert_eq!(p4.display_text, "[图标]");
        assert_eq!(p4.runs[0].style.link_url.as_deref(), Some("https://x.test"));
        assert!(p4.runs[0].style.inline_image && p4.runs[0].style.is_replaced);

        // 5. HTML `<img>` 无引号属性末尾斜杠不被误删
        let h5 = "图 <img src=https://example.com/ > 与 <img src=\"a.png\" alt=foo/ > 尾";
        let s5 = parse_inline_spans(h5, 0);
        let imgs5: Vec<_> = s5
            .iter()
            .filter(|s| s.kind == InlineSpanKind::Image)
            .collect();
        assert_eq!(imgs5.len(), 2);
        assert_eq!(imgs5[0].url.as_deref(), Some("https://example.com/"));
        let p5 = ProjectedLine::project_with_options(
            h5,
            0,
            &Selection::collapsed(0),
            LineProjectionOpts::default(),
        );
        assert!(p5.display_text.contains("[foo/]"));

        // 6. `<sub>a<br>b</sub>` 内含子 `<br>` 不误整体替换，保留真实换行并继承 subscript
        let sub_br = "<sub>a<br>b</sub>";
        let p_sub_br = ProjectedLine::project_with_options(
            sub_br,
            0,
            &Selection::collapsed(0),
            LineProjectionOpts::default(),
        );
        assert_eq!(p_sub_br.display_text, "a\nb");
        assert!(p_sub_br.runs.iter().all(|r| r.style.subscript));
        assert!(p_sub_br.runs.iter().any(|r| {
            &p_sub_br.display_text[r.display_range.clone()] == "\n" && r.style.is_replaced
        }));

        // 7. 尖括号目标拒绝控制字符与未转义 `<`
        assert_eq!(parse_markdown_link_dest("<a<b.png>"), None);
        assert_eq!(parse_markdown_link_dest("<a\x00b.png>"), None);
        assert_eq!(parse_markdown_link_dest("<a\tb.png>"), None);
    }

    #[test]
    fn set_code_block_language_handles_tilde_fence_indented_leading_ws_and_selections() {
        // 1. 波浪线围栏拒绝以 `~` 开头的语言名，防止围栏被拉长吞并后文
        let mut tilde_doc = Document::new(1, "~~~rust\nlet a = 1;\n~~~\n后文\n", None);
        assert!(!tilde_doc.set_code_block_language(0, "~rust"));
        assert!(!tilde_doc.dirty);
        assert!(tilde_doc.set_code_block_language(0, "python"));
        assert_eq!(
            tilde_doc.buffer.text(),
            "~~~python\nlet a = 1;\n~~~\n后文\n"
        );

        // 2. 缩进围栏保持前导缩进不破坏块结构
        let mut indented_doc = Document::new(2, "  ```rust\n  fn f() {}\n  ```\n", None);
        assert!(indented_doc.set_code_block_language(0, "go"));
        assert_eq!(indented_doc.buffer.text(), "  ```go\n  fn f() {}\n  ```\n");

        // 3. `info_range` 前导空白幂等性：```` ``` rust title="main.rs" ```` 设为 `"rust"` 不标脏不写 Undo
        let mut ws_doc = Document::new(3, "``` rust title=\"main.rs\"\nlet x = 1;\n```\n", None);
        let rev0 = ws_doc.edit_revision;
        assert!(!ws_doc.set_code_block_language(0, "rust"));
        assert!(!ws_doc.dirty);
        assert_eq!(ws_doc.edit_revision, rev0);
        // 改语言时保留前导空格与尾随元信息
        assert!(ws_doc.set_code_block_language(0, "ts"));
        assert_eq!(
            ws_doc.buffer.text(),
            "``` ts title=\"main.rs\"\nlet x = 1;\n```\n"
        );
        // 清除语言时去除多余前导空格，保留单空格与尾随元信息
        assert!(ws_doc.set_code_block_language(0, ""));
        assert_eq!(
            ws_doc.buffer.text(),
            "``` title=\"main.rs\"\nlet x = 1;\n```\n"
        );

        // 4. 非空正向与反向选区随语言长度变更精确平移
        let mut sel_doc = Document::new(4, "```rs\n中文变量 = 42;\n```\n", None);
        let target_start = sel_doc.buffer.text().find("中文变量").unwrap();
        let target_end = target_start + "中文变量".len();

        // 正向选区（anchor < head）
        sel_doc.selection = Selection::new(target_start, target_end);
        sel_doc.selection_reversed = false;
        assert!(sel_doc.set_code_block_language(0, "typescript"));
        assert!(!sel_doc.selection_reversed);
        assert!(sel_doc.selection.anchor < sel_doc.selection.head);
        assert_eq!(
            sel_doc.buffer.slice_string(sel_doc.selection.range()),
            "中文变量"
        );

        // 反向选区（anchor > head）
        let cur_range = sel_doc.selection.range();
        sel_doc.selection = Selection::new(cur_range.end, cur_range.start);
        sel_doc.selection_reversed = true;
        assert!(sel_doc.set_code_block_language(0, "c"));
        assert!(sel_doc.selection_reversed);
        assert!(sel_doc.selection.anchor > sel_doc.selection.head);
        assert_eq!(
            sel_doc.buffer.slice_string(sel_doc.selection.range()),
            "中文变量"
        );
    }

    #[test]
    fn set_heading_at_line_updates_in_place_preserves_selection_and_guards_boundaries() {
        let src = "## Hello **C#** 世界\n\n普通正文\n\n```py\n# comment\n```\n\n### 远端标题\n";
        let mut doc = Document::new(1, src, None);
        let rev0 = doc.edit_revision;

        // 1. 同级幂等：H2 -> H2 不标脏、不递增 revision、不写入撤销栈
        assert!(!doc.set_heading_at_line(0, 2));
        assert!(!doc.dirty);
        assert_eq!(doc.edit_revision, rev0);
        assert!(!doc.buffer.can_undo());

        // 2. 光标在当前标题正文中间时修改级别：保持正文内相对位置不变
        let world_pos = doc.buffer.text().find("世界").unwrap();
        doc.selection = Selection::new(world_pos, world_pos + "世".len());
        assert!(doc.set_heading_at_line(0, 4));
        assert_eq!(doc.buffer.line_text(0), "#### Hello **C#** 世界");
        assert_eq!(doc.buffer.slice_string(doc.selection.range()), "世");
        assert!(doc.dirty);
        assert_eq!(doc.outline[0].level, 4);

        // 3. 单步撤销与重做完整还原原文、选区与大纲
        assert!(doc.undo());
        assert_eq!(doc.buffer.line_text(0), "## Hello **C#** 世界");
        assert_eq!(doc.buffer.slice_string(doc.selection.range()), "世");
        assert_eq!(doc.outline[0].level, 2);
        assert!(doc.redo());
        assert_eq!(doc.buffer.line_text(0), "#### Hello **C#** 世界");
        assert_eq!(doc.buffer.slice_string(doc.selection.range()), "世");
        assert_eq!(doc.outline[0].level, 4);
        assert!(doc.undo());
        assert_eq!(doc.buffer.line_text(0), "## Hello **C#** 世界");

        // 4. 光标位于「普通正文」时修改前后远端标题：原光标相对正文位置完全不动（含 undo -> redo）
        let body_pos = doc.buffer.text().find("正文").unwrap();
        doc.selection = Selection::collapsed(body_pos);
        // 修改光标之后的远端标题（第 8 行：### 远端标题 -> # 远端标题）
        assert!(doc.set_heading_at_line(8, 1));
        assert_eq!(doc.buffer.line_text(8), "# 远端标题");
        assert_eq!(
            doc.buffer
                .slice_string(doc.selection.head..doc.selection.head + "正文".len()),
            "正文"
        );
        assert!(doc.undo());
        assert_eq!(doc.buffer.line_text(8), "### 远端标题");
        assert_eq!(
            doc.buffer
                .slice_string(doc.selection.head..doc.selection.head + "正文".len()),
            "正文"
        );
        assert!(doc.redo());
        assert_eq!(doc.buffer.line_text(8), "# 远端标题");
        assert_eq!(
            doc.buffer
                .slice_string(doc.selection.head..doc.selection.head + "正文".len()),
            "正文"
        );
        // 修改光标之前的远端标题（第 0 行：## -> ######）
        assert!(doc.set_heading_at_line(0, 6));
        assert_eq!(doc.buffer.line_text(0), "###### Hello **C#** 世界");
        assert_eq!(
            doc.buffer
                .slice_string(doc.selection.head..doc.selection.head + "正文".len()),
            "正文"
        );
        assert!(doc.undo());
        assert_eq!(doc.buffer.line_text(0), "## Hello **C#** 世界");
        assert_eq!(
            doc.buffer
                .slice_string(doc.selection.head..doc.selection.head + "正文".len()),
            "正文"
        );
        assert!(doc.redo());
        assert_eq!(doc.buffer.line_text(0), "###### Hello **C#** 世界");
        assert_eq!(
            doc.buffer
                .slice_string(doc.selection.head..doc.selection.head + "正文".len()),
            "正文"
        );

        // 5. 转为普通正文（level == 0）保留 C# 与行内格式，且支持越界钳位（9 -> H6）
        assert!(doc.set_heading_at_line(0, 0));
        assert_eq!(doc.buffer.line_text(0), "Hello **C#** 世界");
        assert_eq!(doc.outline.len(), 1);
        // 已成普通段落后再次调用 set_heading_at_line 应安全拒绝
        assert!(!doc.set_heading_at_line(0, 2));
        // 越界级别 9 钳位到 6
        assert!(doc.set_heading_at_line(8, 9));
        assert_eq!(doc.buffer.line_text(8), "###### 远端标题");
        assert_eq!(doc.outline[0].level, 6);
        // 已是 H6 时再次传入越界级别 9，钳位后同级幂等返回 false
        let rev_h6 = doc.edit_revision;
        assert!(!doc.set_heading_at_line(8, 9));
        assert_eq!(doc.edit_revision, rev_h6);

        // 6. 非标题行守卫：普通段落、代码块内 `# comment`、越界行号均返回 false
        assert!(!doc.set_heading_at_line(2, 1));
        assert!(!doc.set_heading_at_line(5, 2));
        assert!(!doc.set_heading_at_line(999, 1));

        // 7. 光标位于 marker_range 内部时修改后钳位至新正文起始处
        let h8_start = doc.buffer.line_byte_range(8).start;
        doc.selection = Selection::collapsed(h8_start + 2);
        assert!(doc.set_heading_at_line(8, 2));
        assert_eq!(doc.buffer.line_text(8), "## 远端标题");
        assert_eq!(doc.selection, Selection::collapsed(h8_start + "## ".len()));

        // 8. 大文件只读首屏加载态严格拒绝修改
        doc.is_loading_full = true;
        let snapshot = doc.buffer.text();
        let sel_snapshot = doc.selection.clone();
        let rev_before = doc.edit_revision;
        assert!(!doc.set_heading_at_line(8, 3));
        assert!(!doc.set_heading_at_line(8, 0));
        assert_eq!(doc.buffer.text(), snapshot);
        assert_eq!(doc.selection, sel_snapshot);
        assert_eq!(doc.edit_revision, rev_before);
    }

    #[test]
    fn set_heading_at_line_handles_reversed_selection_utf8_empty_and_indented_headings() {
        // 1. 正文内反向选区（anchor > head）改级及 undo -> redo 均保持方向和 UTF-8 边界
        let mut doc = Document::new(2, "## 🚀 中文标题\n\n  ### 缩进标题\n\n##\n", None);
        let cn_start = doc.buffer.text().find("中文").unwrap();
        let cn_end = cn_start + "中文".len();
        doc.selection = Selection::new(cn_end, cn_start);
        doc.selection_reversed = true;

        assert!(doc.set_heading_at_line(0, 5));
        assert_eq!(doc.buffer.line_text(0), "##### 🚀 中文标题");
        assert!(doc.selection_reversed);
        assert!(doc.selection.anchor > doc.selection.head);
        assert_eq!(doc.buffer.slice_string(doc.selection.range()), "中文");
        assert!(doc.undo());
        assert_eq!(doc.buffer.line_text(0), "## 🚀 中文标题");
        assert!(doc.selection_reversed);
        assert!(doc.selection.anchor > doc.selection.head);
        assert_eq!(doc.buffer.slice_string(doc.selection.range()), "中文");
        assert!(doc.redo());
        assert_eq!(doc.buffer.line_text(0), "##### 🚀 中文标题");
        assert!(doc.selection_reversed);
        assert!(doc.selection.anchor > doc.selection.head);
        assert_eq!(doc.buffer.slice_string(doc.selection.range()), "中文");

        // 1b. 跨越 marker_range 与正文的反向选区（anchor 在正文内、head 在 marker_range 内）
        let cn_end_h5 = doc.buffer.text().find("中文").unwrap() + "中文".len();
        doc.selection = Selection::new(cn_end_h5, 2);
        doc.selection_reversed = true;
        assert!(doc.set_heading_at_line(0, 2));
        assert_eq!(doc.buffer.line_text(0), "## 🚀 中文标题");
        assert!(doc.selection_reversed);
        assert!(doc.selection.anchor > doc.selection.head);
        assert_eq!(doc.selection.head, "## ".len());
        assert_eq!(doc.buffer.slice_string(doc.selection.range()), "🚀 中文");
        assert!(doc.undo());
        assert_eq!(doc.selection, Selection::new(cn_end_h5, 2));
        assert!(doc.selection_reversed);
        assert!(doc.redo());
        assert_eq!(doc.buffer.line_text(0), "## 🚀 中文标题");
        assert!(doc.selection_reversed);
        assert!(doc.selection.anchor > doc.selection.head);
        assert_eq!(doc.selection.head, "## ".len());
        assert_eq!(doc.buffer.slice_string(doc.selection.range()), "🚀 中文");

        // 2. 光标在行首（marker_range.start）时改级，光标保持在行首
        doc.selection = Selection::collapsed(0);
        doc.selection_reversed = false;
        assert!(doc.set_heading_at_line(0, 1));
        assert_eq!(doc.buffer.line_text(0), "# 🚀 中文标题");
        assert_eq!(doc.selection, Selection::collapsed(0));

        // 3. 缩进 ATX 标题（`  ### 缩进标题`）：同级幂等，改级后正常替换 marker_range
        assert!(!doc.set_heading_at_line(2, 3));
        assert!(doc.set_heading_at_line(2, 2));
        assert_eq!(doc.buffer.line_text(2), "## 缩进标题");

        // 4. 空内容标题（仅 `##`）：同级幂等，改级补齐规范空格，降级为正文变空行
        assert!(!doc.set_heading_at_line(4, 2));
        assert!(doc.set_heading_at_line(4, 3));
        assert_eq!(doc.buffer.line_text(4), "### ");
        assert!(doc.set_heading_at_line(4, 0));
        assert_eq!(doc.buffer.line_text(4), "");

        // 5. 干净 H6 文档传入越界级别 9：钳位后同级幂等，不标脏、不递增 revision、不入 Undo 栈
        let mut h6_doc = Document::new(3, "###### 已是六级\n", None);
        let h6_rev = h6_doc.edit_revision;
        assert!(!h6_doc.set_heading_at_line(0, 9));
        assert!(!h6_doc.dirty);
        assert_eq!(h6_doc.edit_revision, h6_rev);
        assert!(!h6_doc.buffer.can_undo());

        // 6. 紧邻无空行分隔的两行标题逐行改级，验证 partition_point 紧邻边界
        let mut adjacent_doc = Document::new(4, "# A\n## B\n", None);
        assert!(adjacent_doc.set_heading_at_line(0, 3));
        assert_eq!(adjacent_doc.buffer.line_text(0), "### A");
        assert_eq!(adjacent_doc.buffer.line_text(1), "## B");
        assert!(adjacent_doc.set_heading_at_line(1, 5));
        assert_eq!(adjacent_doc.buffer.line_text(0), "### A");
        assert_eq!(adjacent_doc.buffer.line_text(1), "##### B");
        assert_eq!(adjacent_doc.outline.len(), 2);
        assert_eq!(adjacent_doc.outline[0].level, 3);
        assert_eq!(adjacent_doc.outline[1].level, 5);
        assert!(adjacent_doc.set_heading_at_line(0, 0));
        assert_eq!(adjacent_doc.buffer.line_text(0), "A");
        assert!(adjacent_doc.set_heading_at_line(1, 1));
        assert_eq!(adjacent_doc.buffer.line_text(1), "# B");
        assert_eq!(adjacent_doc.outline.len(), 1);
        assert_eq!(adjacent_doc.outline[0].level, 1);
    }

    #[test]
    fn replace_range_with_selection_noop_does_not_clobber_previous_undo_after_selection() {
        let mut doc = Document::new(5, "## 标题\n\n保留远端光标\n", None);
        let body_pos = doc.buffer.text().find("远端光标").unwrap();
        doc.selection = Selection::collapsed(body_pos);

        // 先执行一次真实改级并记录重做应恢复的目标选区
        assert!(doc.set_heading_at_line(0, 4));
        let expected_after_sel = doc.selection.clone();
        assert_eq!(
            doc.buffer
                .slice_string(expected_after_sel.head..expected_after_sel.head + "远端光标".len()),
            "远端光标"
        );

        // 无文本变化的 replace_range_with_selection 不压栈，绝不能覆盖上一条 Undo 记录的 after_selection
        doc.replace_range_with_selection(0..4, "####", Selection::collapsed(0));
        assert_eq!(doc.selection, Selection::collapsed(0));

        assert!(doc.undo());
        assert_eq!(doc.buffer.line_text(0), "## 标题");
        assert!(doc.redo());
        assert_eq!(doc.buffer.line_text(0), "#### 标题");
        assert_eq!(doc.selection, expected_after_sel);
        assert_eq!(
            doc.buffer
                .slice_string(doc.selection.head..doc.selection.head + "远端光标".len()),
            "远端光标"
        );
    }

    #[test]
    fn document_move_outline_section_supports_single_step_undo_redo_and_preserves_collapsed() {
        let src = "\
# 重复标题

## 子项 A

# 重复标题

## 子项 B

# 目标章节

## 目标子项
";
        let mut doc = Document::new(1, src, None);
        // outline: 0:# 重复标题(A), 1:## 子项 A, 2:# 重复标题(B), 3:## 子项 B, 4:# 目标章节, 5:## 目标子项
        let init_cursor = doc.buffer.text().find("子项 B").unwrap();
        doc.selection = Selection::collapsed(init_cursor);
        // 折叠第 0 项（第一个「重复标题」）与第 4 项（「目标章节」）
        doc.toggle_outline_collapsed(doc.outline[0].byte_offset);
        doc.toggle_outline_collapsed(doc.outline[4].byte_offset);
        assert_eq!(doc.outline_collapsed.len(), 2);

        // 1. 将第 2 项（第二个「重复标题」含「子项 B」）拖入已折叠的「目标章节」(idx=4) 中间
        let outcome = doc
            .move_outline_section(2, OutlineDropPosition::Inside(4))
            .expect("搬移应成功");
        assert_eq!(outcome.new_root_level, 2);
        assert_eq!(outcome.new_outline_idx, 4);
        assert!(doc.dirty);
        assert_eq!(
            doc.selection,
            Selection::collapsed(outcome.new_heading_byte_offset)
        );
        assert!(doc.buffer.text()[outcome.new_heading_byte_offset..].starts_with("## 重复标题"));
        assert!(doc.buffer.text().contains("### 子项 B"));

        // 原第 0 项折叠态应精确保持；目标父级「目标章节」(新 idx=2) 因 Inside 投放自动展开，且被搬移的重复标题未被误折叠
        assert_eq!(doc.outline_collapsed.len(), 1);
        assert!(doc.outline_collapsed.contains(&doc.outline[0].byte_offset));
        assert!(!doc.outline_collapsed.contains(&doc.outline[2].byte_offset));

        // 2. 单步 Undo 完整还原原文、标题级别与原光标
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), src);
        assert_eq!(doc.selection, Selection::collapsed(init_cursor));

        // 3. 单步 Redo 完整复现搬移结果与目标光标
        assert!(doc.redo());
        assert!(doc.buffer.text().contains("### 子项 B"));
        assert_eq!(
            doc.selection,
            Selection::collapsed(outcome.new_heading_byte_offset)
        );
    }

    #[test]
    fn document_move_outline_section_respects_loading_guard_and_noop() {
        let src = "# A\n\n# B\n";
        let mut doc = Document::new(1, src, None);
        let rev0 = doc.edit_revision;

        // 1. 同级原位 no-op：返回 None，不标脏、不写撤销栈
        assert!(
            doc.move_outline_section(0, OutlineDropPosition::Before(1))
                .is_none()
        );
        assert!(!doc.dirty);
        assert_eq!(doc.edit_revision, rev0);
        assert!(!doc.buffer.can_undo());

        // 2. 大文件首屏只读加载态严格拒绝
        doc.is_loading_full = true;
        assert!(
            doc.move_outline_section(1, OutlineDropPosition::Before(0))
                .is_none()
        );
        assert!(doc.move_line_range(2..3, 0).is_none());
        assert_eq!(doc.buffer.text(), src);
        assert_eq!(doc.edit_revision, rev0);
    }

    #[test]
    fn document_move_line_range_supports_single_step_undo_redo_and_noop() {
        let src = "第一段\n\n第二段\n\n第三段\n";
        let mut doc = Document::new(1, src, None);
        let rev0 = doc.edit_revision;
        let init_cursor = doc.buffer.text().find("第二段").unwrap();
        doc.selection = Selection::collapsed(init_cursor);

        // 1. 原位 no-op：返回 None，不标脏、不推进修订号、不写入撤销栈
        assert!(doc.move_line_range(0..2, 0).is_none());
        assert!(doc.move_line_range(0..2, 2).is_none());
        assert!(!doc.dirty);
        assert_eq!(doc.edit_revision, rev0);
        assert!(!doc.buffer.can_undo());

        // 2. 向上搬移第 4..5 行（「第三段」）至第 0 行：验证起始字节、光标与单步 Undo/Redo
        let up_start = doc.move_line_range(4..5, 0).expect("向上搬移行区间应成功");
        assert_eq!(up_start, 0);
        assert_eq!(doc.buffer.text(), "第三段\n\n第一段\n\n第二段\n");
        assert_eq!(doc.selection, Selection::collapsed(up_start));
        assert!(doc.dirty);

        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), src);
        assert_eq!(doc.selection, Selection::collapsed(init_cursor));

        assert!(doc.redo());
        assert_eq!(doc.buffer.text(), "第三段\n\n第一段\n\n第二段\n");
        assert_eq!(doc.selection, Selection::collapsed(up_start));

        // 3. 向下搬移第 0..2 行（「第三段」）至末尾（第 5 行）：验证目标起始字节、光标与单步 Undo/Redo
        let down_start = doc.move_line_range(0..2, 5).expect("向下搬移行区间应成功");
        let expected_down = "第一段\n\n第二段\n\n第三段\n";
        assert_eq!(doc.buffer.text(), expected_down);
        assert_eq!(down_start, expected_down.find("第三段").unwrap());
        assert_eq!(doc.selection, Selection::collapsed(down_start));

        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), "第三段\n\n第一段\n\n第二段\n");
        assert_eq!(doc.selection, Selection::collapsed(up_start));

        assert!(doc.redo());
        assert_eq!(doc.buffer.text(), expected_down);
        assert_eq!(doc.selection, Selection::collapsed(down_start));
    }

    #[test]
    fn document_move_editor_block_range_handles_single_multi_undo_redo_and_guards() {
        let src = "\
---
title: demo
---

# 标题

段落一第一行
段落一第二行

```rust
fn a() {}
```

段落二
";
        let mut doc = Document::new(1, src, None);
        let init_cursor = doc.buffer.text().find("段落二").unwrap();
        doc.selection = Selection::collapsed(init_cursor);

        // 1. 禁止拖入 Frontmatter 上方或拖动 Frontmatter 自身
        assert!(doc.move_editor_block_range(6..8, 0, false).is_none());
        assert!(doc.move_editor_block_range(0..3, 6, false).is_none());
        assert!(!doc.dirty);

        // 2. 单块搬移：将代码块（行 9..12）移到段落一之前（行 6）
        let out = doc
            .move_editor_block_range(9..12, 6, false)
            .expect("代码块上移应成功");
        assert!(doc.dirty);
        assert_eq!(doc.selection, Selection::collapsed(out.new_start_byte));
        assert!(
            doc.buffer
                .slice_string(out.new_start_byte..out.new_end_byte)
                .starts_with("```rust")
        );
        assert_eq!(out.new_block_start..out.new_block_end, 4..5);
        assert!(matches!(
            doc.blocks[out.new_block_start].kind,
            BlockKind::CodeBlock { .. }
        ));
        assert_eq!(doc.blocks, parse_blocks(&doc.buffer));
        assert_eq!(doc.outline, extract_outline(&doc.blocks));

        // 单步 Undo 完整还原原文、原光标并清 dirty；Redo 完整复现
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), src);
        assert_eq!(doc.selection, Selection::collapsed(init_cursor));
        assert!(!doc.dirty);
        assert_eq!(doc.blocks, parse_blocks(&doc.buffer));
        assert!(doc.redo());
        assert!(doc.dirty);
        assert_eq!(doc.selection, Selection::collapsed(out.new_start_byte));

        // 3. 多块选区搬移（preserve_selection = true）：搬移代码块 + 段落一（行 6..12）至段落二之后（文末行 14）
        let before_multi = doc.buffer.text();
        let before_sel = doc.selection.clone();
        let multi_out = doc
            .move_editor_block_range(6..12, 14, true)
            .expect("多块下移应成功");
        assert_eq!(
            doc.selection,
            Selection::new(multi_out.new_start_byte, multi_out.new_end_byte)
        );
        let moved_slice = doc
            .buffer
            .slice_string(multi_out.new_start_byte..multi_out.new_end_byte);
        assert!(moved_slice.starts_with("```rust"));
        assert!(moved_slice.ends_with("段落一第二行"));
        assert_eq!(multi_out.new_block_start..multi_out.new_block_end, 6..10);
        assert!(matches!(doc.blocks[6].kind, BlockKind::CodeBlock { .. }));
        assert!(matches!(doc.blocks[7].kind, BlockKind::BlankLine));
        assert!(matches!(doc.blocks[8].kind, BlockKind::Paragraph { .. }));
        assert!(matches!(doc.blocks[9].kind, BlockKind::Paragraph { .. }));
        assert_eq!(doc.blocks, parse_blocks(&doc.buffer));

        // 单步 Undo/Redo 精确还原多块选区
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), before_multi);
        assert_eq!(doc.selection, before_sel);
        assert!(doc.redo());
        assert_eq!(
            doc.selection,
            Selection::new(multi_out.new_start_byte, multi_out.new_end_byte)
        );

        // 4. 首屏只读加载态严格拒绝
        doc.is_loading_full = true;
        let rev = doc.edit_revision;
        assert!(doc.move_editor_block_range(4..5, 14, false).is_none());
        assert_eq!(doc.edit_revision, rev);
    }

    #[test]
    fn document_move_editor_block_range_preserves_heading_levels_list_markers_and_noop() {
        let src = "\
# 一级标题

### 三级标题

1. 第一项
2. 第二项
- [ ] 待办项
";
        let mut doc = Document::new(1, src, None);
        let rev0 = doc.edit_revision;

        // 1. 原位 / 落点落在源区间内部属于 no-op：不标脏、不推进修订号、不压撤销栈
        assert!(doc.move_editor_block_range(2..3, 2, false).is_none());
        assert!(doc.move_editor_block_range(2..3, 4, false).is_none());
        assert!(doc.move_editor_block_range(4..7, 5, false).is_none());
        assert!(!doc.dirty);
        assert_eq!(doc.edit_revision, rev0);
        assert!(!doc.buffer.can_undo());

        // 2. 将 `### 三级标题`（行 2..3）移到 `# 一级标题`（行 0）之前：绝不自动改写标题级别
        let h_out = doc
            .move_editor_block_range(2..3, 0, true)
            .expect("标题上移应成功");
        assert_eq!(
            doc.buffer
                .slice_string(h_out.new_start_byte..h_out.new_end_byte),
            "### 三级标题"
        );
        assert_eq!(
            doc.selection,
            Selection::new(h_out.new_start_byte, h_out.new_end_byte)
        );
        assert!(matches!(
            doc.blocks[h_out.new_block_start].kind,
            BlockKind::Heading { level: 3, .. }
        ));
        assert_eq!(h_out.new_block_start..h_out.new_block_end, 0..1);

        // 3. 将 `2. 第二项`（行 5..6）移到 `1. 第一项`（行 4）之前：绝不自动改写列表标号
        let list_out = doc
            .move_editor_block_range(5..6, 4, false)
            .expect("列表项上移应成功");
        assert_eq!(
            doc.buffer
                .slice_string(list_out.new_start_byte..list_out.new_end_byte),
            "2. 第二项"
        );
        assert_eq!(doc.selection, Selection::collapsed(list_out.new_start_byte));
        assert_eq!(list_out.new_block_start..list_out.new_block_end, 4..5);
        assert!(matches!(
            doc.blocks[list_out.new_block_start].kind,
            BlockKind::ListItem {
                ordered: true,
                number: Some(2),
                ..
            }
        ));
        assert!(
            doc.buffer
                .text()
                .contains("2. 第二项\n1. 第一项\n- [ ] 待办项")
        );

        // 连续两次 Undo 完整回到初始原文与未脏状态
        assert!(doc.undo());
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), src);
        assert!(!doc.dirty);
    }

    #[test]
    fn document_move_editor_block_range_normalizes_blank_boundaries_frontmatter_and_eof_without_newline()
     {
        // 1. Frontmatter 后紧跟空行时，外部直接传入 insert_line == fm_end 必须规范化到首块正文前，绝不生成 `\n\n\n`
        let fm_blank_src = "\
---
title: demo
---

# 标题

段落一

段落二
";
        let mut doc = Document::new(1, fm_blank_src, None);
        let fm_end = frontmatter_end_line(&doc.blocks);
        assert_eq!(fm_end, 3);
        assert!(preview_editor_block_move(
            &doc.buffer,
            &doc.blocks,
            8..9,
            fm_end
        ));
        let out_fm_blank = doc
            .move_editor_block_range(8..9, fm_end, false)
            .expect("insert_line == fm_end 应规范化并成功上移");
        let expected_after_fm_blank = "\
---
title: demo
---

段落二

# 标题

段落一
";
        assert_eq!(doc.buffer.text(), expected_after_fm_blank);
        assert!(!doc.buffer.text().contains("\n\n\n"));
        assert_eq!(
            doc.buffer
                .slice_string(out_fm_blank.new_start_byte..out_fm_blank.new_end_byte),
            "段落二"
        );
        assert_eq!(
            out_fm_blank.new_block_start..out_fm_blank.new_block_end,
            2..3
        );
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), fm_blank_src);

        // 2. Frontmatter 后无空行时，insert_line == fm_end 紧贴 Frontmatter 之后放置
        let fm_tight_src = "---\ntitle: demo\n---\n# 标题\n\n段落一\n";
        let mut tight_doc = Document::new(2, fm_tight_src, None);
        let tight_fm_end = frontmatter_end_line(&tight_doc.blocks);
        assert_eq!(tight_fm_end, 3);
        assert!(preview_editor_block_move(
            &tight_doc.buffer,
            &tight_doc.blocks,
            5..6,
            tight_fm_end
        ));
        tight_doc
            .move_editor_block_range(5..6, tight_fm_end, false)
            .expect("无空行 Frontmatter 后应紧贴搬移");
        assert_eq!(
            tight_doc.buffer.text(),
            "---\ntitle: demo\n---\n段落一\n\n# 标题\n"
        );

        // 3. 部分跨 Frontmatter（2..5）与纯空行源区间必须拒绝
        let rev_before = doc.edit_revision;
        assert!(!preview_editor_block_move(
            &doc.buffer,
            &doc.blocks,
            2..5,
            8
        ));
        assert!(doc.move_editor_block_range(2..5, 8, false).is_none());
        assert!(!preview_editor_block_move(
            &doc.buffer,
            &doc.blocks,
            3..4,
            8
        ));
        assert!(doc.move_editor_block_range(3..4, 8, false).is_none());
        // Frontmatter 后首个空行向紧随其后的首块（4..5）传入 insert_line == fm_end 规范化后属于原位 no-op
        assert!(!preview_editor_block_move(
            &doc.buffer,
            &doc.blocks,
            4..5,
            fm_end
        ));
        assert!(doc.move_editor_block_range(4..5, fm_end, false).is_none());
        assert_eq!(doc.edit_revision, rev_before);
        assert!(!doc.dirty);

        // 4. 带前导空行的 src_line_range（7..9）与落在中间空行上的 insert_line（5）均规范化，不出现 `\n\n\n`
        let out_leading = doc
            .move_editor_block_range(7..9, 5, false)
            .expect("带前导空行搬移到中间空行位置应自动规范化");
        assert_eq!(
            doc.buffer.text(),
            "---\ntitle: demo\n---\n\n# 标题\n\n段落二\n\n段落一\n"
        );
        assert!(!doc.buffer.text().contains("\n\n\n"));
        assert_eq!(
            doc.buffer
                .slice_string(out_leading.new_start_byte..out_leading.new_end_byte),
            "段落二"
        );

        // 5. 无尾随 `\n` 文档向 EOF 搬移保持无尾随换行并精确返回末尾块区间
        let no_nl_src = "---\nk: v\n---\n\n段落A\n\n段落B";
        let mut no_nl_doc = Document::new(3, no_nl_src, None);
        assert!(preview_editor_block_move(
            &no_nl_doc.buffer,
            &no_nl_doc.blocks,
            4..5,
            7
        ));
        let eof_out = no_nl_doc
            .move_editor_block_range(4..5, 7, false)
            .expect("无尾随换行文档向 EOF 搬移应成功");
        assert_eq!(no_nl_doc.buffer.text(), "---\nk: v\n---\n\n段落B\n\n段落A");
        assert_eq!(
            no_nl_doc
                .buffer
                .slice_string(eof_out.new_start_byte..eof_out.new_end_byte),
            "段落A"
        );
        assert_eq!(
            eof_out.new_block_start..eof_out.new_block_end,
            (no_nl_doc.blocks.len() - 1)..no_nl_doc.blocks.len()
        );
        assert!(no_nl_doc.undo());
        assert_eq!(no_nl_doc.buffer.text(), no_nl_src);
    }

    #[test]
    fn text_buffer_from_text_and_from_trait_preserve_content() {
        let a = TextBuffer::from_text("第一行\n第二行");
        let b = TextBuffer::from("第一行\n第二行");
        assert_eq!(a.text(), "第一行\n第二行");
        assert_eq!(b.text(), a.text());
    }

    #[test]
    fn projected_line_with_options_matches_live_and_source_modes() {
        let opts_live = LineProjectionOpts {
            prefix_marker_len: 2,
            hide_prefix_when_inactive: true,
            source_mode: false,
            inline_parse_start_rel: 2,
            reveal_prefix_on_cursor: false,
            reveal_inline_on_cursor: true,
        };
        // `"# **标题**"` 共 12 字节，使用 100 表示光标不在本行内以验证折叠投影
        let live = ProjectedLine::project_with_options(
            "# **标题**",
            0,
            &Selection::collapsed(100),
            opts_live,
        );
        assert_eq!(live.display_text, "标题");

        let opts_source = LineProjectionOpts {
            source_mode: true,
            ..opts_live
        };
        let src = ProjectedLine::project_with_options(
            "# **标题**",
            0,
            &Selection::collapsed(100),
            opts_source,
        );
        assert_eq!(src.display_text, "# **标题**");
    }
}
