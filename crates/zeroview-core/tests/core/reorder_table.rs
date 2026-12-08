//! 词数统计、表格编辑、大纲同步与区块/行重排相关公共 API 集成测试。

use zeroview_core::*;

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
