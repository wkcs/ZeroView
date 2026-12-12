//! `editor_view` 单元测试套件。

use super::blocks::media::{
    expand_image_save_folder, has_url_scheme, heading_slug, loose_slug, percent_decode,
};
use super::{
    ActiveTableCell, MarkdownEditor, TableDrag, TableDragAxis, link_modifier_held, point, px,
};
use gpui::Modifiers;
use zeroview_core::{BlockKind, MarkdownBlock, TableModel};

#[test]
fn link_modifier_is_platform_specific() {
    let command = Modifiers {
        platform: true,
        ..Default::default()
    };
    let control = Modifiers {
        control: true,
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    {
        assert!(link_modifier_held(&command));
        assert!(!link_modifier_held(&control));
    }
    #[cfg(not(target_os = "macos"))]
    {
        assert!(!link_modifier_held(&command));
        assert!(link_modifier_held(&control));
    }
}

#[test]
fn heading_slug_matches_github_anchor_style() {
    assert_eq!(heading_slug("Hello World"), "hello-world");
    assert_eq!(heading_slug("中文 标题"), "中文-标题");
    assert_eq!(heading_slug("API: v2 (beta)"), "api-v2-beta");
    assert_eq!(heading_slug("snake_case-name"), "snake_case-name");
}

#[test]
fn loose_slug_ignores_punctuation_and_spacing() {
    assert_eq!(loose_slug("一、概述"), "一概述");
    assert_eq!(loose_slug("1. 安装 Guide"), "1安装guide");
    assert_eq!(heading_slug("1. 安装 Guide"), "1-安装-guide");
}

#[test]
fn percent_decode_handles_utf8_escapes() {
    assert_eq!(percent_decode("%E4%B8%AD%E6%96%87"), "中文");
    assert_eq!(percent_decode("plain"), "plain");
    assert_eq!(percent_decode("50%zz"), "50%zz");
}

#[test]
fn url_scheme_detection_only_matches_external_links() {
    assert!(has_url_scheme("https://example.com/a#b"));
    assert!(has_url_scheme("mailto:a@b.c"));
    assert!(!has_url_scheme("#local-anchor"));
    assert!(!has_url_scheme("./notes/other.md"));
}

/// 构造一份行方向拖动的槽位快照：`press` 落在第 `from` 行的中线上。
fn row_drag(heights: &[f32], from: usize, target: usize) -> (TableDrag, Vec<f32>) {
    let top0 = 100.0_f32;
    let mut tops = Vec::with_capacity(heights.len());
    let mut acc = top0;
    for h in heights {
        tops.push(acc);
        acc += *h;
    }
    let slots: Vec<(f32, f32)> = tops.iter().copied().zip(heights.iter().copied()).collect();
    let extent = slots[from].1;
    let last = slots[slots.len() - 1];
    let press = point(px(0.0), px(tops[from] + extent * 0.5));
    let drag = TableDrag {
        block_ix: 0,
        axis: TableDragAxis::Row,
        from,
        target,
        press,
        pointer: press,
        extent,
        end_slot: last.0 + last.1 - extent,
        slots,
        shifts: vec![0.0; heights.len()],
    };
    (drag, tops)
}

#[test]
fn table_drag_ghost_starts_on_grabbed_slot_and_follows_pointer() {
    let heights = [40.0_f32, 40.0, 40.0];
    let (drag, tops) = row_drag(&heights, 0, 0);
    // 按下瞬间幽灵必须正好压在被抓的那一行上。
    assert!((drag.end_slot + drag.drag_offset() - tops[0]).abs() < 0.01);
    let mut moved = drag.clone();
    moved.pointer = point(px(0.0), px(tops[0] + 20.0 + 25.0));
    assert!((moved.end_slot + moved.drag_offset() - (tops[0] + 25.0)).abs() < 0.01);
    // 拖出表格后位移被夹在表格首尾之间。
    moved.pointer = point(px(0.0), px(tops[0] + 500.0));
    let max_top = tops[2];
    assert!((moved.end_slot + moved.drag_offset() - max_top).abs() < 0.01);
}

#[test]
fn table_drag_target_follows_element_center() {
    let heights = [40.0_f32, 40.0, 40.0];
    let (drag, tops) = row_drag(&heights, 1, 1);
    let at = |y: f32| MarkdownEditor::table_drag_target_at(&drag, point(px(0.0), px(y)));
    let mid = tops[1] + 20.0;
    assert_eq!(at(mid), 1);
    // 往下拖过半行才越过下一个槽位。
    assert_eq!(at(mid + 19.0), 1);
    assert_eq!(at(mid + 21.0), 2);
    // 往上同理。
    assert_eq!(at(mid - 19.0), 1);
    assert_eq!(at(mid - 21.0), 0);
}

#[test]
fn table_drag_other_slots_land_where_the_drop_will_leave_them() {
    // 行高不等：让位结果必须和松手后的真实排版完全一致，否则松手会跳一下。
    let heights = [40.0_f32, 80.0, 30.0, 55.0];
    let top0 = 100.0_f32;
    for from in 0..heights.len() {
        for target in 0..heights.len() {
            let (drag, tops) = row_drag(&heights, from, target);
            let mut order: Vec<usize> = (0..heights.len()).collect();
            let moved_row = order.remove(from);
            order.insert(target, moved_row);
            let mut final_tops = vec![0.0_f32; heights.len()];
            let mut acc = top0;
            for &ix in &order {
                final_tops[ix] = acc;
                acc += heights[ix];
            }
            for ix in 0..heights.len() {
                if ix == from {
                    continue;
                }
                // 被拖元素移走后自己先自然上移 extent，再叠加让位位移。
                let natural = tops[ix] - if ix > from { drag.extent } else { 0.0 };
                let visual = natural + MarkdownEditor::table_drag_goal(&drag, ix);
                assert!(
                    (visual - final_tops[ix]).abs() < 0.01,
                    "行 {ix} 让位后在 {visual}，松手后应到 {}（from={from} target={target}）",
                    final_tops[ix]
                );
            }
            // 滑回过渡的目标位置也必须是被拖行的最终位置。
            let settled = match drag.slots.get(target) {
                Some(&(top, thick)) if from < target => top + thick - drag.extent,
                Some(&(top, _)) => top,
                None => 0.0,
            };
            assert!(
                (settled - final_tops[from]).abs() < 0.01,
                "被拖行滑回 {settled}，松手后应到 {}（from={from} target={target}）",
                final_tops[from]
            );
        }
    }
}

#[test]
fn editor_ime_selection_helper_handles_utf16_surrogates_and_reversed_clamping() {
    use super::resolve_editor_ime_selection;

    let new_text = "你😀好"; // 1 + 2 + 1 UTF-16 码元；3 + 4 + 3 = 10 UTF-8 字节
    let marked_start = 12;
    let marked_end = marked_start + new_text.len();

    let (s, e, rev) = resolve_editor_ime_selection(marked_start, marked_end, new_text, 1..3);
    assert!(!rev);
    assert_eq!((s, e), (marked_start + 3, marked_start + 7));

    // 越界与反向选区均被安全钳位到组合区末尾并正确标记 reversed
    let (s2, e2, rev2) = resolve_editor_ime_selection(
        marked_start,
        marked_end,
        new_text,
        std::ops::Range { start: 99, end: 1 },
    );
    assert!(rev2);
    assert_eq!((s2, e2), (marked_end, marked_start + 3));
}

#[test]
fn page_line_step_and_visual_row_entry_respect_bounds() {
    use super::{compute_page_line_step, visual_row_entry_for_line_move};

    assert_eq!(compute_page_line_step(0.0, 24.0), 10);
    assert_eq!(compute_page_line_step(120.0, 24.0), 10);
    assert_eq!(compute_page_line_step(800.0, 25.0), 32);

    // 跨入上一逻辑行落在末条视觉行；跨入下一逻辑行落在首条视觉行
    assert_eq!(visual_row_entry_for_line_move(3, 2, -1, 4), 3);
    assert_eq!(visual_row_entry_for_line_move(2, 3, 1, 4), 0);
    // 首行继续向上停在首视觉行；末行继续向下停在末视觉行，避免原地反转跳转
    assert_eq!(visual_row_entry_for_line_move(0, 0, -1, 4), 0);
    assert_eq!(visual_row_entry_for_line_move(5, 5, 1, 4), 3);
}

#[test]
fn reveal_block_target_expands_frontmatter_html_mermaid_and_table() {
    use super::{BlockRevealTarget, resolve_block_reveal_target};
    use zeroview_core::Document;

    let md = concat!(
        "---\n",
        "title: demo\n",
        "---\n",
        "normal paragraph\n",
        "\n",
        "<div>\n",
        "hello html\n",
        "</div>\n",
        "\n",
        "```mermaid\n",
        "graph TD;\n",
        "  A-->B;\n",
        "```\n",
        "\n",
        "```rust\n",
        "let x = 1;\n",
        "```\n",
        "\n",
        "| A | B |\n",
        "| - | - |\n",
        "| 1 | 2 |\n",
    );
    let doc = Document::new(1, md, None);
    let line_of = |needle: &str| {
        let off = md.find(needle).expect("needle exists");
        doc.buffer.byte_to_line(off)
    };

    assert!(matches!(
        resolve_block_reveal_target(&doc.blocks, line_of("title: demo")),
        BlockRevealTarget::SourceBlock(0)
    ));
    assert_eq!(
        resolve_block_reveal_target(&doc.blocks, line_of("normal paragraph")),
        BlockRevealTarget::None
    );
    assert!(matches!(
        resolve_block_reveal_target(&doc.blocks, line_of("hello html")),
        BlockRevealTarget::SourceBlock(_)
    ));
    assert!(matches!(
        resolve_block_reveal_target(&doc.blocks, line_of("A-->B")),
        BlockRevealTarget::SourceBlock(_)
    ));
    assert_eq!(
        resolve_block_reveal_target(&doc.blocks, line_of("let x = 1;")),
        BlockRevealTarget::None
    );
    assert!(matches!(
        resolve_block_reveal_target(&doc.blocks, line_of("| 1 | 2 |")),
        BlockRevealTarget::TableSource { .. }
    ));
}

#[test]
fn table_cell_br_newline_roundtrip_preserves_code_and_pipes() {
    use super::table::{table_cell_edit_text_to_markdown, table_cell_markdown_to_edit_text};

    let md = "第一行<br>a\\|b<br />`c<br>d`";
    let edit = table_cell_markdown_to_edit_text(md);
    assert_eq!(edit, "第一行\na|b\n`c<br>d`");
    let back = table_cell_edit_text_to_markdown(&edit);
    assert_eq!(back, "第一行<br>a\\|b<br>`c<br>d`");
}

#[test]
fn table_cell_edit_text_to_markdown_avoids_double_escaping_and_normalizes_crlf() {
    use super::table::{table_cell_edit_text_to_markdown, table_cell_markdown_to_edit_text};

    // 已有 \| 不得二次转义为 \\|
    assert_eq!(table_cell_edit_text_to_markdown("a\\|b"), "a\\|b");
    // 未转义 | 转义为 \|，连续偶数反斜杠后的 | 也应转义并可往返
    assert_eq!(table_cell_edit_text_to_markdown("a|b"), "a\\|b");
    let escaped_double = table_cell_edit_text_to_markdown("a\\\\|b");
    assert_eq!(escaped_double, "a\\\\\\|b");
    assert_eq!(table_cell_markdown_to_edit_text(&escaped_double), "a\\\\|b");

    // \r\n、\r、\n 统一序列化为 <br>，保留尾随空行
    assert_eq!(
        table_cell_edit_text_to_markdown("行1\r\n行2\r行3\n"),
        "行1<br>行2<br>行3<br>"
    );
    assert_eq!(
        table_cell_markdown_to_edit_text("行1<BR>行2<br/>行3<br />"),
        "行1\n行2\n行3\n"
    );
}

#[test]
fn table_cell_backslash_parity_and_trailing_backslash_br_roundtrip() {
    use super::table::{table_cell_edit_text_to_markdown, table_cell_markdown_to_edit_text};

    // 反斜杠奇偶反转义对称性：仅奇数个反斜杠后的 | 去掉 1 个转义反斜杠
    assert_eq!(table_cell_markdown_to_edit_text("a\\|b"), "a|b");
    assert_eq!(table_cell_markdown_to_edit_text("a\\\\|b"), "a\\\\|b");
    assert_eq!(table_cell_markdown_to_edit_text("a\\\\\\|b"), "a\\\\|b");

    // 行内代码中的转义竖线往返保持不破列
    assert_eq!(table_cell_markdown_to_edit_text("`a\\|b`"), "`a|b`");
    assert_eq!(table_cell_edit_text_to_markdown("`a|b`"), "`a\\|b`");

    // 行末反斜杠 + 换行往返不丢失反斜杠也不吞掉 <br>
    let win_md = "C:\\Users\\<br>docs";
    let win_edit = table_cell_markdown_to_edit_text(win_md);
    assert_eq!(win_edit, "C:\\Users\\\ndocs");
    assert_eq!(table_cell_edit_text_to_markdown(&win_edit), win_md);
}

#[test]
fn smart_type_guard_blocks_composing_and_explicit_utf16_ranges() {
    use super::should_trigger_smart_type;

    // 普通单字符与中文单字在非组合态且未显式指定 UTF-16 范围时放行
    assert_eq!(should_trigger_smart_type(false, true, "("), Some('('));
    assert_eq!(should_trigger_smart_type(false, true, "中"), Some('中'));
    // IME 组合态禁止触发自动配对
    assert_eq!(should_trigger_smart_type(true, true, "("), None);
    assert_eq!(should_trigger_smart_type(true, true, "中"), None);
    // 显式指定 range_utf16 替换时禁止触发自动配对
    assert_eq!(should_trigger_smart_type(false, false, "("), None);
    // 多字符上屏/粘贴与空串禁止触发自动配对
    assert_eq!(should_trigger_smart_type(false, true, "ab"), None);
    assert_eq!(should_trigger_smart_type(false, true, "中文"), None);
    assert_eq!(should_trigger_smart_type(false, true, ""), None);
}

#[test]
fn smart_paste_router_respects_code_block_rich_html_and_plain_fallback() {
    use super::resolve_smart_paste_text;

    let rich = "<p>Hello <strong>World</strong></p>";
    let ide = "<div style=\"color:#d4d4d4;font-family:Menlo, monospace;\"><div><span style=\"color:#569cd6;\">let</span> x = 1;</div></div>";

    // 正文区遇到富文本 HTML -> 转为 Markdown
    assert_eq!(
        resolve_smart_paste_text(false, Some("Hello World"), Some(rich)).as_deref(),
        Some("Hello **World**")
    );
    // 代码块内始终保持纯文本
    assert_eq!(
        resolve_smart_paste_text(true, Some("Hello World"), Some(rich)).as_deref(),
        Some("Hello World")
    );
    // IDE 无语义着色 HTML -> 退回纯文本
    assert_eq!(
        resolve_smart_paste_text(false, Some("let x = 1;"), Some(ide)).as_deref(),
        Some("let x = 1;")
    );
    // 无 HTML -> 直接贴纯文本（含纯空格缩进不被错误裁剪）
    assert_eq!(
        resolve_smart_paste_text(false, Some("纯文本"), None).as_deref(),
        Some("纯文本")
    );
    assert_eq!(
        resolve_smart_paste_text(false, Some("    "), None).as_deref(),
        Some("    ")
    );
    // 仅 HTML 无纯文本（None 或空串）-> 正文区转 Markdown，代码块内不强转返回 None
    assert_eq!(
        resolve_smart_paste_text(false, None, Some(rich)).as_deref(),
        Some("Hello **World**")
    );
    assert_eq!(
        resolve_smart_paste_text(false, Some(""), Some(rich)).as_deref(),
        Some("Hello **World**")
    );
    assert_eq!(resolve_smart_paste_text(true, None, Some(rich)), None);
    // 两者均为空或空串 -> 返回 None
    assert_eq!(resolve_smart_paste_text(false, None, None), None);
    assert_eq!(resolve_smart_paste_text(false, Some(""), Some("")), None);
    assert_eq!(resolve_smart_paste_text(true, Some(""), None), None);
}

#[test]
fn selection_in_code_block_checks_active_and_range_start() {
    use super::is_selection_in_code_block;
    use zeroview_core::{Document, Selection};

    let text = "顶部段落\n```rust\nlet x = 1;\n```\n底部段落";
    let mut doc = Document::new(1, text, None);
    let fence_start = text.find("```rust").unwrap();
    let code_pos = text.find("let x").unwrap();
    let tail_pos = text.find("底部").unwrap();

    // 顶部普通段落 -> false
    doc.set_cursor(0, false);
    assert!(!is_selection_in_code_block(&doc));

    // 代码块内部折叠光标 -> true
    doc.set_cursor(code_pos, false);
    assert!(is_selection_in_code_block(&doc));

    // 选区从代码块起点正向拖到正文（head 在正文，range.start 在代码块）-> true
    doc.selection = Selection {
        anchor: code_pos,
        head: tail_pos + "底部".len(),
    };
    assert!(is_selection_in_code_block(&doc));

    // 选区从正文反向拖到代码块（head 在代码块）-> true
    doc.selection = Selection {
        anchor: tail_pos + "底部".len(),
        head: code_pos,
    };
    assert!(is_selection_in_code_block(&doc));

    // 选区从代码块反向拖到顶部普通段落（head 在 0，range.end 落在代码块内）-> true
    doc.selection = Selection {
        anchor: code_pos,
        head: 0,
    };
    assert!(is_selection_in_code_block(&doc));

    // 选区从顶部普通段落正向拖到代码块内部 -> true
    doc.selection = Selection {
        anchor: 0,
        head: code_pos + 3,
    };
    assert!(is_selection_in_code_block(&doc));

    // 仅选中代码块前一行及末尾换行符、光标停在开围栏行首 -> 不误判为代码块内
    doc.selection = Selection {
        anchor: 0,
        head: fence_start,
    };
    assert!(!is_selection_in_code_block(&doc));
    doc.selection = Selection {
        anchor: fence_start - 1,
        head: fence_start,
    };
    assert!(!is_selection_in_code_block(&doc));
    doc.selection = Selection {
        anchor: fence_start,
        head: 0,
    };
    assert!(!is_selection_in_code_block(&doc));

    // 选区完全在底部普通段落 -> false
    doc.selection = Selection {
        anchor: tail_pos,
        head: tail_pos + "底部".len(),
    };
    assert!(!is_selection_in_code_block(&doc));
}

#[test]
fn clipboard_error_reset_policy_distinguishes_fatal_and_transient_errors() {
    use super::should_reset_clipboard_on_error;

    // 连接级/未知错误必须重置句柄，防止永久持有坏连接
    assert!(should_reset_clipboard_on_error(
        &arboard::Error::ClipboardNotSupported
    ));
    assert!(should_reset_clipboard_on_error(&arboard::Error::Unknown {
        description: "x11 disconnected".into(),
    }));

    // 常规无匹配格式、转换失败或瞬态占用必须保留句柄以保活剪贴板所有权
    assert!(!should_reset_clipboard_on_error(
        &arboard::Error::ContentNotAvailable
    ));
    assert!(!should_reset_clipboard_on_error(
        &arboard::Error::ConversionFailure
    ));
    assert!(!should_reset_clipboard_on_error(
        &arboard::Error::ClipboardOccupied
    ));
}

#[test]
fn table_context_operations_guard_header_and_single_col_and_update_markdown() {
    use super::ActiveTableCell;
    use super::table::{
        doc_table_delete_col_at, doc_table_delete_row_at, doc_table_insert_col_relative,
        doc_table_insert_row_relative,
    };
    use zeroview_core::{BlockKind, Document};

    let md = "| A | B |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |";
    let mut doc = Document::new(1, md, None);
    let table_ix = doc
        .blocks
        .iter()
        .position(|b| matches!(b.kind, BlockKind::Table { .. }))
        .expect("应解析出表格块");

    let header_c0 = ActiveTableCell {
        block_ix: table_ix,
        is_header: true,
        row_ix: 0,
        col_ix: 0,
    };
    let row0_c0 = ActiveTableCell {
        block_ix: table_ix,
        is_header: false,
        row_ix: 0,
        col_ix: 0,
    };

    // 1. 表头上方拒绝插行、表头拒绝删行
    let before = doc.buffer.text();
    assert!(!doc_table_insert_row_relative(&mut doc, header_c0, false));
    assert!(!doc_table_delete_row_at(&mut doc, header_c0));
    assert_eq!(doc.buffer.text(), before);

    // 2. 表头下方插行 -> 插在第 0 数据行之前
    assert!(doc_table_insert_row_relative(&mut doc, header_c0, true));
    let BlockKind::Table { model, .. } = &doc.blocks[table_ix].kind else {
        panic!("仍应为表格块");
    };
    assert_eq!(model.rows.len(), 3);
    assert_eq!(model.rows[0], vec!["", ""]);
    assert_eq!(model.rows[1], vec!["1", "2"]);
    assert_eq!(model.rows[2], vec!["3", "4"]);

    // 3. 数据行上下插行与删除数据行
    let row1_c0 = ActiveTableCell {
        block_ix: table_ix,
        is_header: false,
        row_ix: 1,
        col_ix: 0,
    };
    assert!(doc_table_insert_row_relative(&mut doc, row1_c0, true));
    let BlockKind::Table { model, .. } = &doc.blocks[table_ix].kind else {
        panic!("仍应为表格块");
    };
    assert_eq!(model.rows.len(), 4);
    assert_eq!(model.rows[2], vec!["", ""]);
    assert_eq!(model.rows[3], vec!["3", "4"]);

    // 删除刚才插入的第 0 行空行
    assert!(doc_table_delete_row_at(&mut doc, row0_c0));
    let BlockKind::Table { model, .. } = &doc.blocks[table_ix].kind else {
        panic!("仍应为表格块");
    };
    assert_eq!(model.rows.len(), 3);
    assert_eq!(model.rows[0], vec!["1", "2"]);

    // 4. 左侧/右侧插列与删列，且仅剩 1 列时拒绝删列
    assert!(doc_table_insert_col_relative(&mut doc, header_c0, false));
    let BlockKind::Table { model, .. } = &doc.blocks[table_ix].kind else {
        panic!("仍应为表格块");
    };
    assert_eq!(model.col_count(), 3);
    assert_eq!(model.headers[1], "A");

    let header_c1 = ActiveTableCell {
        block_ix: table_ix,
        is_header: true,
        row_ix: 0,
        col_ix: 1,
    };
    assert!(doc_table_insert_col_relative(&mut doc, header_c1, true));
    let BlockKind::Table { model, .. } = &doc.blocks[table_ix].kind else {
        panic!("仍应为表格块");
    };
    assert_eq!(model.col_count(), 4);
    assert_eq!(model.headers[1], "A");
    assert_eq!(model.headers[3], "B");

    // 连续删列直至仅剩 1 列，再删必须拒绝
    assert!(doc_table_delete_col_at(&mut doc, header_c0));
    assert!(doc_table_delete_col_at(&mut doc, header_c0));
    assert!(doc_table_delete_col_at(&mut doc, header_c0));
    let BlockKind::Table { model, .. } = &doc.blocks[table_ix].kind else {
        panic!("仍应为表格块");
    };
    assert_eq!(model.col_count(), 1);
    assert!(!doc_table_delete_col_at(&mut doc, header_c0));

    // 5. 大文件首屏只读加载态期间拒绝全部写操作
    doc.is_loading_full = true;
    assert!(!doc_table_insert_row_relative(&mut doc, header_c0, true));
    assert!(!doc_table_insert_col_relative(&mut doc, header_c0, true));
    assert!(!doc_table_delete_row_at(&mut doc, row0_c0));
    assert!(!doc_table_delete_col_at(&mut doc, header_c0));
}

#[test]
fn right_click_cursor_preserves_selection_and_clamps_hidden_prefix() {
    use super::resolve_right_click_cursor_target;
    use zeroview_core::{Document, Selection, ViewMode};

    let mut doc = Document::new(1, "## 标题内容\n普通段落文本", None);
    let para_start = doc.buffer.text().find("普通").unwrap();
    let para_end = para_start + "普通段落".len();
    doc.selection = Selection::new(para_start, para_end);

    // 右键命中既有选区内部（含起止边界）应保留原选区
    assert_eq!(resolve_right_click_cursor_target(&doc, para_start), None);
    assert_eq!(
        resolve_right_click_cursor_target(&doc, para_start + "普通".len()),
        None
    );
    assert_eq!(resolve_right_click_cursor_target(&doc, para_end), None);

    // LivePreview 下右键命中标题隐藏前缀 "## " 内部时应归位至正文起点
    let heading_content_start = "## ".len();
    assert_eq!(
        resolve_right_click_cursor_target(&doc, 0),
        Some(heading_content_start)
    );
    assert_eq!(
        resolve_right_click_cursor_target(&doc, 2),
        Some(heading_content_start)
    );

    // Source 模式下不跳过前缀
    doc.view_mode = ViewMode::Source;
    assert_eq!(resolve_right_click_cursor_target(&doc, 0), Some(0));
}

#[test]
fn first_link_in_markdown_cell_extracts_links_across_br_and_ignores_inline_code() {
    use super::first_link_in_markdown_cell;

    assert_eq!(
        first_link_in_markdown_cell("查看 [官网](https://zeroview.dev) 详情").as_deref(),
        Some("https://zeroview.dev")
    );
    assert_eq!(
        first_link_in_markdown_cell("首行无链<br>次行 [文档](https://docs.rs)").as_deref(),
        Some("https://docs.rs")
    );
    assert_eq!(
        first_link_in_markdown_cell("行内代码 `[假链接](https://nope.test)`"),
        None
    );
    // 图片不能被误判为超链接，且不得遮蔽后续真实超链接
    assert_eq!(first_link_in_markdown_cell("![示例图](pic.png)"), None);
    assert_eq!(
        first_link_in_markdown_cell("![icon](icon.png) [官网](https://zeroview.dev)").as_deref(),
        Some("https://zeroview.dev")
    );
    // 图片徽章链接与空标签链接应正确提取外层 URL
    assert_eq!(
        first_link_in_markdown_cell("[![](badge.png)](https://example.com)").as_deref(),
        Some("https://example.com")
    );
    assert_eq!(
        first_link_in_markdown_cell("[](https://example.com)").as_deref(),
        Some("https://example.com")
    );
    assert_eq!(first_link_in_markdown_cell("纯文本单元格"), None);
}

#[test]
fn context_menu_block_classification_marks_paragraph_only_for_paragraph_and_blank_line() {
    use super::classify_block_for_context_menu;
    use zeroview_core::Document;

    let md = "---\ntitle: demo\n---\n\n正文段落\n\n## 二级标题\n\n> 引用\n\n- 列表\n\n$$\nx^2\n$$\n\n<div>html</div>\n\n![img](a.png)\n\n---";
    let doc = Document::new(1, md, None);
    for block in &doc.blocks {
        let (heading, quote, list, is_para) = classify_block_for_context_menu(&block.kind);
        match &block.kind {
            zeroview_core::BlockKind::Paragraph { .. } | zeroview_core::BlockKind::BlankLine => {
                assert!(is_para);
                assert_eq!(heading, None);
                assert!(!quote && !list);
            }
            zeroview_core::BlockKind::Heading { level, .. } => {
                assert!(!is_para);
                assert_eq!(heading, Some(*level));
            }
            zeroview_core::BlockKind::Blockquote { .. } => {
                assert!(!is_para);
                assert!(quote);
            }
            zeroview_core::BlockKind::ListItem { .. } => {
                assert!(!is_para);
                assert!(list);
            }
            _ => {
                // Frontmatter / MathBlock / HtmlBlock / ImageBlock / ThematicBreak 等不得误判为正文
                assert!(!is_para, "特殊块 {:?} 不应被标为正文", block.kind);
                assert_eq!(heading, None);
                assert!(!quote && !list);
            }
        }
    }
}

#[test]
fn hidden_prefix_clamp_protects_heading_list_quote_and_preserves_source_mode() {
    use super::clamp_offset_out_of_hidden_prefix;
    use zeroview_core::{Document, ViewMode};

    let md = "## 二级标题\n- 列表项\n> 引用正文\n普通段落";
    let mut doc = Document::new(1, md, None);
    let heading_content = "## ".len();
    let list_line_start = doc.buffer.line_byte_range(1).start;
    let list_content = list_line_start + "- ".len();
    let quote_line_start = doc.buffer.line_byte_range(2).start;
    let quote_content = quote_line_start + "> ".len();
    let para_line_start = doc.buffer.line_byte_range(3).start;

    // LivePreview 下：文档首 / 大纲跳转 / 跨行落入标题、列表、引用隐藏前缀时均自动避让到可见正文起点
    assert_eq!(clamp_offset_out_of_hidden_prefix(&doc, 0), heading_content);
    assert_eq!(clamp_offset_out_of_hidden_prefix(&doc, 2), heading_content);
    assert_eq!(
        clamp_offset_out_of_hidden_prefix(&doc, heading_content + "二".len()),
        heading_content + "二".len()
    );
    assert_eq!(
        clamp_offset_out_of_hidden_prefix(&doc, list_line_start),
        list_content
    );
    assert_eq!(
        clamp_offset_out_of_hidden_prefix(&doc, quote_line_start),
        quote_content
    );
    assert_eq!(
        clamp_offset_out_of_hidden_prefix(&doc, para_line_start),
        para_line_start
    );

    // Source 模式下必须保留原始偏移（包括 0 与各语法前缀首字节）
    doc.view_mode = ViewMode::Source;
    assert_eq!(clamp_offset_out_of_hidden_prefix(&doc, 0), 0);
    assert_eq!(
        clamp_offset_out_of_hidden_prefix(&doc, list_line_start),
        list_line_start
    );
    assert_eq!(
        clamp_offset_out_of_hidden_prefix(&doc, quote_line_start),
        quote_line_start
    );
}

#[test]
fn hit_test_and_mode_switch_clamp_top_padding_and_empty_prefix_lines() {
    use super::{
        LineLayoutRecord, clamp_collapsed_cursor_after_mode_switch, hit_test_in_records,
        index_in_record,
    };
    use gpui::{Bounds, point, px, size};
    use smallvec::SmallVec;
    use zeroview_core::{Document, ProjectedLine, Selection, ViewMode};

    // 首行为空标题，后续为空列表与空引用（wrapped_lines 均为空）
    let md = "## \n- \n> ";
    let mut doc = Document::new(1, md, None);
    let r0 = doc.buffer.line_byte_range(0);
    let r1 = doc.buffer.line_byte_range(1);
    let r2 = doc.buffer.line_byte_range(2);
    let make_empty_record =
        |line_index: usize, range: std::ops::Range<usize>, y: f32| LineLayoutRecord {
            line_index,
            buffer_range: range.clone(),
            projected: ProjectedLine::project(
                "",
                range.start,
                0,
                false,
                &Selection::collapsed(range.end),
                false,
                0,
            ),
            bounds: Bounds::new(point(px(40.0), px(y)), size(px(600.0), px(28.0))),
            line_height: px(28.0),
            wrapped_lines: SmallVec::new(),
            text_align: gpui::TextAlign::Left,
            atomic_block: false,
        };
    let records = vec![
        make_empty_record(0, r0.clone(), 380.0),
        make_empty_record(1, r1.clone(), 412.0),
        make_empty_record(2, r2.clone(), 444.0),
    ];

    // 1. LivePreview 下点击打字机顶部留白（y < records[0].top）应落至首行 `## ` 后的 content_start
    assert_eq!(
        hit_test_in_records(&doc, &records, point(px(100.0), px(20.0))),
        r0.end
    );
    // 2. 点击空标题 `## ` / 空列表 `- ` / 空引用 `> ` 均落至各自 content_start 而非 line_start
    assert_eq!(
        index_in_record(&doc, &records[0], point(px(50.0), px(390.0))),
        r0.end
    );
    assert_eq!(
        index_in_record(&doc, &records[1], point(px(50.0), px(420.0))),
        r1.end
    );
    assert_eq!(
        index_in_record(&doc, &records[2], point(px(50.0), px(450.0))),
        r2.end
    );

    // 3. Source 模式下点击顶部留白与空标题行保留原生 line_start
    doc.view_mode = ViewMode::Source;
    assert_eq!(
        hit_test_in_records(&doc, &records, point(px(100.0), px(20.0))),
        0
    );
    assert_eq!(
        index_in_record(&doc, &records[1], point(px(50.0), px(420.0))),
        r1.start
    );

    // 4. 从 Source 模式光标停在 `#` 前切回 LivePreview：折叠选区自动归位，非空选区保留原选区
    let mut switch_doc = Document::new(2, "# 标题\n正文", None);
    switch_doc.view_mode = ViewMode::Source;
    switch_doc.set_cursor(0, false);
    switch_doc.toggle_view_mode();
    clamp_collapsed_cursor_after_mode_switch(&mut switch_doc);
    assert_eq!(switch_doc.cursor_byte(), "# ".len());

    switch_doc.view_mode = ViewMode::Source;
    switch_doc.selection = Selection::new(0, 4);
    switch_doc.toggle_view_mode();
    clamp_collapsed_cursor_after_mode_switch(&mut switch_doc);
    assert_eq!(switch_doc.selection, Selection::new(0, 4));
}

#[test]
fn strict_link_at_display_offset_filters_empty_and_whitespace_targets() {
    use super::strict_link_at_display_offset;
    use zeroview_core::{ProjectedLine, Selection};

    // 空目标 `[文本]()` 与空白目标 `[文本](   )` 必须被过滤返回 None
    for line in ["前缀 [文本]() 后缀", "前缀 [文本](   ) 后缀"] {
        let proj = ProjectedLine::project(line, 0, 0, false, &Selection::collapsed(0), false, 0);
        let label_start = proj.display_text.find("文本").unwrap();
        assert_eq!(
            strict_link_at_display_offset(&proj, label_start),
            None,
            "空链接目标 {line:?} 不应暴露有效 link_url"
        );
    }

    // 合法链接精确命中链接文字内部返回 URL，紧邻右侧边界外返回 None
    let valid = "前缀 [官网](https://zeroview.dev) 后缀";
    let proj = ProjectedLine::project(valid, 0, 0, false, &Selection::collapsed(0), false, 0);
    let start = proj.display_text.find("官网").unwrap();
    let end = start + "官网".len();
    assert_eq!(
        strict_link_at_display_offset(&proj, start).as_deref(),
        Some("https://zeroview.dev")
    );
    assert_eq!(strict_link_at_display_offset(&proj, end), None);
    assert_eq!(strict_link_at_display_offset(&proj, 0), None);
}

#[test]
fn copy_image_on_drop_false_builds_direct_refs_without_copying_files() {
    use super::build_direct_drop_image_snippet;

    let root = std::env::temp_dir().join(format!("zv_drop_no_copy_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let doc_dir = root.join("docs");
    let assets_dir = doc_dir.join("assets");
    let doc_path = doc_dir.join("note.md");
    let src_dir = root.join("pics");
    std::fs::create_dir_all(&doc_dir).unwrap();
    std::fs::create_dir_all(&src_dir).unwrap();

    let img1 = src_dir.join("my chart.png");
    let img2 = doc_dir.join("banner[v1].png");
    std::fs::write(&img1, b"fake-png-1").unwrap();
    std::fs::write(&img2, b"fake-png-2").unwrap();

    let (refs, snippet) =
        build_direct_drop_image_snippet(&[img1.clone(), img2.clone()], Some(&doc_path));

    // 绝不创建 assets 复制目录，也不移动或复制源文件
    assert!(
        !assets_dir.exists(),
        "copy_image_on_drop=false 不应创建 assets 目录"
    );
    assert_eq!(refs.len(), 2);
    assert_eq!(refs[0], "![my chart](<../pics/my chart.png>)");
    assert_eq!(refs[1], "![banner\\[v1\\]](banner[v1].png)");
    assert_eq!(
        snippet,
        "![my chart](<../pics/my chart.png>)\n![banner\\[v1\\]](banner[v1].png)\n"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn fitted_image_box_f32_scales_wide_tall_and_rejects_invalid_sizes() {
    use super::blocks::media::fitted_image_box_f32;

    // 宽图按 max_w 缩放
    let (w1, h1) = fitted_image_box_f32((1600.0, 800.0), 800.0, 460.0).unwrap();
    assert!((w1 - 800.0).abs() < 0.5);
    assert!((h1 - 400.0).abs() < 0.5);

    // 竖图触及 max_h 后再等比缩宽
    let (w2, h2) = fitted_image_box_f32((400.0, 1200.0), 800.0, 460.0).unwrap();
    assert!((h2 - 460.0).abs() < 0.5);
    assert!((w2 - 460.0 / 3.0).abs() < 0.5);

    // 零/负/NaN 固有尺寸返回 None
    assert_eq!(fitted_image_box_f32((0.0, 100.0), 800.0, 460.0), None);
    assert_eq!(fitted_image_box_f32((-10.0, 100.0), 800.0, 460.0), None);
    assert_eq!(fitted_image_box_f32((f32::NAN, 100.0), 800.0, 460.0), None);
}

#[test]
fn runs_signature_distinguishes_font_features_and_extracts_inline_images() {
    use super::blocks::media::{compute_inline_strip_img_size, extract_inline_images_from_line};
    use super::live_line::{LiveLineRunStyle, build_projected_line_runs, runs_signature};
    use super::viewport::{HeightEstimateCtx, estimate_block_height};
    use crate::html_render::ImgStyleHints;
    use gpui::{Font, FontFeatures, TextRun};
    use std::sync::Arc;
    use zeroview_core::{Document, LineProjectionOpts, ProjectedLine, Selection};

    // 1. runs_signature 必须对 FontFeatures 敏感，避免上下标 OpenType 特性串缓存
    let f1 = gpui::font("Inter");
    let mut f2 = gpui::font("Inter");
    f2.features = FontFeatures(Arc::new(vec![("sups".to_string(), 1)]));
    let mut f3 = gpui::font("Inter");
    f3.features = FontFeatures(Arc::new(vec![("subs".to_string(), 1)]));
    let mk = |font: Font| {
        vec![TextRun {
            len: 3,
            font,
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }]
    };
    let r1 = mk(f1);
    let r2 = mk(f2);
    let r3 = mk(f3);
    assert_ne!(runs_signature(&r1), runs_signature(&r2));
    assert_ne!(runs_signature(&r2), runs_signature(&r3));

    // 2. 降级态上下标（中文）附加 OpenType sups/subs 与柔和主题色；Unicode 替换态与行内图芯片样式正确
    let body_font = gpui::font("Inter");
    let mono_font = gpui::font("Menlo");
    let subsup_col = gpui::hsla(0.0, 0.0, 0.65, 1.0);
    let link_col = gpui::hsla(0.6, 0.8, 0.6, 1.0);
    let code_bg = gpui::hsla(0.0, 0.0, 0.2, 1.0);
    let style = LiveLineRunStyle {
        font: &body_font,
        italic_font: &body_font,
        mono_font: &mono_font,
        base_color: gpui::hsla(0.0, 0.0, 0.9, 1.0),
        marker_color: gpui::hsla(0.0, 0.0, 0.5, 1.0),
        link_color: link_col,
        subsup_color: subsup_col,
        inline_code_bg: code_bg,
        highlight_bg: gpui::hsla(0.2, 0.7, 0.7, 0.2),
        caret_color: gpui::hsla(0.6, 0.9, 0.5, 1.0),
        find_highlight_bg: gpui::hsla(0.15, 0.8, 0.6, 0.25),
        active_find_highlight_bg: gpui::hsla(0.1, 0.9, 0.5, 0.36),
    };
    let rich = "前 <sup>注</sup> <sub>明</sub> H~2~O ![标](a.png)";
    let proj = ProjectedLine::project_with_options(
        rich,
        0,
        &Selection::collapsed(0),
        LineProjectionOpts {
            reveal_prefix_on_cursor: true,
            reveal_inline_on_cursor: true,
            ..Default::default()
        },
    );
    let rich_runs = build_projected_line_runs(&proj, &[], None, None, &style);
    let find_run_for = |needle: &str| -> &TextRun {
        let start = proj.display_text.find(needle).expect("needle in display");
        let mut off = 0usize;
        for r in &rich_runs {
            if start >= off && start < off + r.len {
                return r;
            }
            off += r.len;
        }
        panic!("run not found for {needle}");
    };
    let sup_run = find_run_for("注");
    assert!(
        sup_run
            .font
            .features
            .0
            .iter()
            .any(|(tag, v)| tag == "sups" && *v == 1)
    );
    assert_eq!(sup_run.color, subsup_col);

    let sub_run = find_run_for("明");
    assert!(
        sub_run
            .font
            .features
            .0
            .iter()
            .any(|(tag, v)| tag == "subs" && *v == 1)
    );
    assert_eq!(sub_run.color, subsup_col);

    // `~2~` 已被 Unicode 替换为 `₂`（is_replaced = true），不叠加多余 subs 特性
    let unicode_sub_run = find_run_for("₂");
    assert!(unicode_sub_run.font.features.0.is_empty());

    let img_run = find_run_for("标");
    assert_eq!(img_run.color, link_col);
    assert_eq!(img_run.background_color, Some(code_bg.opacity(0.75)));

    // 3. 行内图片提取：覆盖 Markdown 行内图、嵌套徽章链接、自闭合 HTML <img /> 与 HTML5 无斜杠 <img>
    let line = concat!(
        "看 ![徽章](https://a.test/b.svg) 与 ",
        "[![Build](https://img.shields.io/badge/build-pass-green)](https://ci.test) 与 ",
        "<img src=\"pic.png\" alt=\"图\" style=\"zoom: 50%\" /> 与 ",
        "<img src=\"banner.jpg\" alt=\"横幅\" width=\"320\">"
    );
    let specs = extract_inline_images_from_line(line, 100);
    assert_eq!(specs.len(), 4);

    assert_eq!(specs[0].url, "https://a.test/b.svg");
    assert_eq!(specs[0].alt, "徽章");
    assert_eq!(
        &line[specs[0].full_range.start - 100..specs[0].full_range.end - 100],
        "![徽章](https://a.test/b.svg)"
    );

    assert_eq!(
        specs[1].url,
        "https://img.shields.io/badge/build-pass-green"
    );
    assert_eq!(specs[1].alt, "Build");
    assert_eq!(
        &line[specs[1].full_range.start - 100..specs[1].full_range.end - 100],
        "![Build](https://img.shields.io/badge/build-pass-green)"
    );

    assert_eq!(specs[2].url, "pic.png");
    assert_eq!(specs[2].alt, "图");
    assert!((specs[2].style_hints.zoom.unwrap() - 0.5).abs() < 0.001);

    assert_eq!(specs[3].url, "banner.jpg");
    assert_eq!(specs[3].alt, "横幅");
    assert!(specs[3].style_hints.width.is_some());

    // 行内代码中的图片语法与空 URL 必须被过滤
    assert!(
        extract_inline_images_from_line("`![代码](a.png)` `<img src=\"b.png\">`", 0).is_empty()
    );
    assert!(extract_inline_images_from_line("![空]() <img src=\"   \" alt=\"空\">", 0).is_empty());

    // 4. 预览带单图高度超 240px 时必须等比同步缩宽防变形
    let (w, h) = compute_inline_strip_img_size((600.0, 1200.0), &ImgStyleHints::default(), 800.0);
    assert!((h - 240.0).abs() < 0.5);
    assert!((w - 120.0).abs() < 0.5);

    // 5. estimate_block_height 在 LivePreview 下为含行内图片的段落追加预估预览带高度，Source 模式不追加
    let doc_img = Document::new(1, "前文 ![图](a.png) 后文", None);
    let doc_plain = Document::new(2, "前文 普通文字后文", None);
    let live_ctx = HeightEstimateCtx {
        content_w: 760.0,
        base_sz: 16.0,
        line_height_mult: 1.6,
        line_h: 25.6,
        source_mode: false,
        show_line_numbers_in_code: true,
    };
    let src_ctx = HeightEstimateCtx {
        source_mode: true,
        ..live_ctx
    };
    let h_img = estimate_block_height(&doc_img.blocks[0], Some(&doc_img.buffer), live_ctx);
    let h_plain = estimate_block_height(&doc_plain.blocks[0], Some(&doc_plain.buffer), live_ctx);
    assert!(h_img >= h_plain + 100.0);
    assert!(
        (estimate_block_height(&doc_img.blocks[0], Some(&doc_img.buffer), src_ctx)
            - estimate_block_height(&doc_plain.blocks[0], Some(&doc_plain.buffer), src_ctx))
        .abs()
            < 0.01
    );
}

#[test]
fn expand_image_save_folder_resolves_filename_template_and_fallbacks() {
    use std::path::Path;
    // 合法模板与相对路径
    assert_eq!(
        expand_image_save_folder("${filename}.assets", Some(Path::new("/docs/my-note.md"))),
        "my-note.assets"
    );
    assert_eq!(
        expand_image_save_folder(
            "./${filename}.assets",
            Some(Path::new("/docs/中文 笔记.md"))
        ),
        "./中文 笔记.assets"
    );
    assert_eq!(
        expand_image_save_folder("./images/sub", Some(Path::new("/docs/a.md"))),
        "./images/sub"
    );
    assert_eq!(
        expand_image_save_folder(".", Some(Path::new("/docs/a.md"))),
        "."
    );
    assert_eq!(
        expand_image_save_folder("./", Some(Path::new("/docs/a.md"))),
        "."
    );
    assert_eq!(
        expand_image_save_folder("${filename}.assets", None),
        "untitled.assets"
    );
    assert_eq!(
        expand_image_save_folder("   ", Some(Path::new("/docs/a.md"))),
        "./assets"
    );

    // 纯扩展名点文件与全点主干 -> 回退 untitled
    assert_eq!(
        expand_image_save_folder("${filename}.assets", Some(Path::new("/docs/.md"))),
        "untitled.assets"
    );
    assert_eq!(
        expand_image_save_folder("${filename}.assets", Some(Path::new("/docs/...md"))),
        "untitled.assets"
    );
    assert_eq!(
        expand_image_save_folder("${filename}.assets", Some(Path::new("/docs/..md"))),
        "untitled.assets"
    );

    // 根路径逃逸、路径穿越、Windows 盘符、纯斜杠与控制字符 -> 统一安全回退 "./assets"
    for unsafe_dir in [
        "/${filename}.assets",
        "/.assets",
        "/assets",
        "../outside",
        "a/../../b",
        "..\\outside",
        "C:\\assets",
        "///",
        "assets/\0evil",
        "assets\nnewline",
    ] {
        assert_eq!(
            expand_image_save_folder(unsafe_dir, Some(Path::new("/docs/a.md"))),
            "./assets",
            "非法图片保存目录 `{unsafe_dir}` 应被拦截并回退 ./assets"
        );
    }
}

#[test]
fn scrollbar_hidden_when_content_fits_viewport() {
    use super::viewport::ScrollbarGeometry;

    assert!(ScrollbarGeometry::compute(744.0, 0.0, 0.0).is_none());
    assert!(ScrollbarGeometry::compute(744.0, 0.5, 0.0).is_none());
    assert!(ScrollbarGeometry::compute(0.0, 500.0, 0.0).is_none());
}

#[test]
fn scrollbar_maps_top_bottom_and_drag_accurately() {
    use super::viewport::ScrollbarGeometry;

    let top = ScrollbarGeometry::compute(800.0, 1600.0, 0.0).expect("scrollable");
    assert!((top.thumb_top - 0.0).abs() < 1e-4);
    assert!(top.thumb_h >= 28.0 && top.thumb_h < top.track_h);

    let bot = ScrollbarGeometry::compute(800.0, 1600.0, -1600.0).expect("scrollable");
    assert!((bot.thumb_top - bot.thumb_travel).abs() < 1e-4);

    let mid_y = top.scroll_offset_for_pointer_y(top.thumb_travel * 0.5, 0.0);
    assert!((mid_y - (-800.0)).abs() < 1e-3);

    let bottom_y = top.scroll_offset_for_pointer_y(top.track_h, top.thumb_h * 0.5);
    assert!((bottom_y - (-1600.0)).abs() < 1e-3);
}

#[test]
fn mode_switch_anchor_scroll_offset_clamps_cleanly() {
    use super::viewport::resolve_anchor_scroll_offset;

    // Placing unscrolled item at y=1200 to viewport top=32 + rel_y=200 => scroll 968px down (-968).
    let off = resolve_anchor_scroll_offset(1200.0, 32.0, 200.0, 1500.0);
    assert!((off - (-968.0)).abs() < 1e-4);

    // Above document top clamps cleanly to 0.
    let top = resolve_anchor_scroll_offset(100.0, 32.0, 200.0, 1500.0);
    assert!((top - 0.0).abs() < 1e-4);

    // Past max_scroll clamps cleanly to -max_scroll.
    let bot = resolve_anchor_scroll_offset(2000.0, 32.0, 100.0, 1500.0);
    assert!((bot - (-1500.0)).abs() < 1e-4);
}

#[test]
fn mode_switch_table_mapping_matches_source_lines_and_visual_rows() {
    use super::table::{table_cell_fraction, table_row_line_index};
    use super::viewport::block_fraction_for_line;

    let block = MarkdownBlock {
        id: 0,
        range: 0..200,
        line_range: 34..40, // header=34, sep=35, rows=36..39 (4 data rows)
        kind: BlockKind::Table {
            model: TableModel {
                headers: vec!["A".into(), "B".into()],
                alignments: vec![],
                rows: vec![
                    vec!["1".into(), "a".into()],
                    vec!["2".into(), "b".into()],
                    vec!["3".into(), "c".into()],
                    vec!["4".into(), "d".into()],
                ],
            },
            alignments: vec![],
        },
    };
    let hdr = ActiveTableCell {
        block_ix: 5,
        is_header: true,
        row_ix: 0,
        col_ix: 0,
    };
    assert_eq!(table_row_line_index(&block, hdr), 34);
    assert!((table_cell_fraction(&block, hdr) - 0.0).abs() < 1e-4);

    let row2 = ActiveTableCell {
        block_ix: 5,
        is_header: false,
        row_ix: 2,
        col_ix: 1,
    };
    assert_eq!(table_row_line_index(&block, row2), 38);
    assert!((table_cell_fraction(&block, row2) - 0.6).abs() < 1e-4);
    assert!((block_fraction_for_line(&block, 38) - 0.6).abs() < 1e-4);
}

#[test]
fn inner_row_window_virtualizes_huge_code_block_and_table_accurately() {
    use super::compute_inner_row_window;
    // 3000 行巨型代码块：块顶 y=100、头高 28px、行高 20px、滚动到 y=2000、视口高 800px、上下缓冲 10 行
    let (start, end) = compute_inner_row_window(3000, 100.0, 28.0, 20.0, 2000.0, 800.0, 10, None);
    assert!(start > 70 && end < 160);
    assert!(end - start <= 70, "块内虚拟化每帧渲染行数应严格有界");

    // 当光标停留在第 140 行时，该行必须被强制纳入窗口
    let (s2, e2) = compute_inner_row_window(3000, 100.0, 28.0, 20.0, 2000.0, 800.0, 10, Some(140));
    assert!(s2 <= 140 && 140 < e2);

    // 视口远超表格末尾时仍安全夹逼在合法范围
    let (s3, e3) = compute_inner_row_window(500, 0.0, 36.0, 32.0, 99999.0, 800.0, 12, None);
    assert!(s3 <= e3 && e3 <= 500);
}

#[test]
fn code_line_highlight_runs_split_only_underlines_ime_marked_substring() {
    use super::live_line::{CodeFindHighlight, CodeLineRun, split_code_line_highlight_runs};
    use gpui::rgba;

    let base = rgba(0x24292FFF).into();
    let kw = rgba(0xCF222EFF).into();
    let ident = rgba(0x0550AEFF).into();
    // 模拟代码行 `let foo中文bar = 1;`（长度 18）：`let` 0..3，`foo中文bar` 4..14
    let highlights = vec![(0..3, kw), (4..14, ident)];
    let run = |range, color, is_marked| CodeLineRun {
        range,
        color,
        find_kind: CodeFindHighlight::None,
        is_marked,
    };

    // 组合区间仅覆盖 `中文`（6..12），跨入高亮标识符内部
    let runs = split_code_line_highlight_runs(18, &highlights, base, &[], None, Some(6..12));
    assert_eq!(
        runs,
        vec![
            run(0..3, kw, false),
            run(3..4, base, false),
            run(4..6, ident, false),
            run(6..12, ident, true),
            run(12..14, ident, false),
            run(14..18, base, false),
        ]
    );

    // 组合区间横跨普通间隔与高亮段（2..8）时分别切分且均仅命中组合区
    let cross = split_code_line_highlight_runs(18, &highlights, base, &[], None, Some(2..8));
    assert_eq!(
        cross,
        vec![
            run(0..2, kw, false),
            run(2..3, kw, true),
            run(3..4, base, true),
            run(4..8, ident, true),
            run(8..14, ident, false),
            run(14..18, base, false),
        ]
    );

    // 无语法高亮且存在组合区间时，仅组合区间带下划线，绝不整行下划线
    let plain = split_code_line_highlight_runs(10, &[], base, &[], None, Some(3..7));
    assert_eq!(
        plain,
        vec![
            run(0..3, base, false),
            run(3..7, base, true),
            run(7..10, base, false),
        ]
    );

    // 空组合区间或 None 不触发下划线
    let none_runs = split_code_line_highlight_runs(10, &[(0..4, kw)], base, &[], None, Some(5..5));
    assert_eq!(
        none_runs,
        vec![run(0..4, kw, false), run(4..10, base, false)]
    );
}

#[test]
fn code_line_runs_layer_syntax_find_active_find_and_ime_underline() {
    use super::live_line::{CodeFindHighlight, split_code_line_highlight_runs};

    let base = gpui::hsla(0.0, 0.0, 0.9, 1.0);
    let kw = gpui::hsla(0.6, 0.8, 0.6, 1.0);
    // "let foo_bar = 1;" (16 bytes): "let" (0..3) 为关键字
    // 普通查找命中 4..7 ("foo")，当前激活查找命中 8..11 ("bar")，IME 组合 6..9 ("o_b")
    let runs = split_code_line_highlight_runs(
        16,
        &[(0..3, kw)],
        base,
        &[4..7, 8..11],
        Some(8..11),
        Some(6..9),
    );
    assert_eq!(runs.iter().map(|r| r.range.len()).sum::<usize>(), 16);
    assert!(
        runs.iter().any(|r| {
            r.range == (4..6) && r.find_kind == CodeFindHighlight::Match && !r.is_marked
        })
    );
    assert!(
        runs.iter().any(|r| {
            r.range == (6..7) && r.find_kind == CodeFindHighlight::Match && r.is_marked
        })
    );
    assert!(
        runs.iter().any(|r| {
            r.range == (8..9) && r.find_kind == CodeFindHighlight::Active && r.is_marked
        })
    );
    assert!(runs.iter().any(|r| {
        r.range == (9..11) && r.find_kind == CodeFindHighlight::Active && !r.is_marked
    }));
}

#[test]
fn scroll_spy_keeps_bottom_heading_when_cursor_is_further_at_doc_bottom() {
    use super::viewport::resolve_scroll_spy_outline_idx;

    // 顶部块在第 1 个标题（idx=0），但已滚到底部且光标在第 2 个标题（idx=1）时保留 idx=1
    assert_eq!(
        resolve_scroll_spy_outline_idx(Some(0), Some(1), true),
        Some(1)
    );
    // 未滚到底部时纯滚轮浏览优先跟随视口顶部标题
    assert_eq!(
        resolve_scroll_spy_outline_idx(Some(0), Some(1), false),
        Some(0)
    );
    // 已滚到底部且视口顶部标题本身更靠后时，不被上方旧光标拉回
    assert_eq!(
        resolve_scroll_spy_outline_idx(Some(2), Some(0), true),
        Some(2)
    );
    // 未滚到底部且视口滚到首个标题之前时返回 None
    assert_eq!(resolve_scroll_spy_outline_idx(None, Some(1), false), None);
}

#[test]
fn normal_line_runs_layer_active_find_over_find_highlight_and_inline_code() {
    use super::live_line::{LiveLineRunStyle, build_projected_line_runs};
    use zeroview_core::{LineProjectionOpts, ProjectedLine, Selection};

    // 构造包含普通文本、行内高亮 `==mark==`、行内代码 `` `code` `` 的行，光标在 0 保持折叠
    let line = "ab ==mark== `code` xy";
    let sel = Selection::collapsed(0);
    let projected = ProjectedLine::project_with_options(
        line,
        0,
        &sel,
        LineProjectionOpts {
            reveal_prefix_on_cursor: true,
            reveal_inline_on_cursor: true,
            ..Default::default()
        },
    );
    // 展示文本为 "ab mark code xy"（去掉了 `==` 与 `` ` ``）
    // "ab " -> 0..3; "mark" -> 5..9; " " -> 11..12; "code" -> 13..17; " xy" -> 18..21
    let active_bg = gpui::hsla(0.1, 0.9, 0.5, 0.36);
    let find_bg = gpui::hsla(0.15, 0.8, 0.6, 0.25);
    let hl_bg = gpui::hsla(0.2, 0.7, 0.7, 0.2);
    let code_bg = gpui::hsla(0.0, 0.0, 0.2, 1.0);
    let style_font = gpui::font("Inter");
    let style_mono = gpui::font("Menlo");
    let style = LiveLineRunStyle {
        font: &style_font,
        italic_font: &style_font,
        mono_font: &style_mono,
        base_color: gpui::hsla(0.0, 0.0, 0.9, 1.0),
        marker_color: gpui::hsla(0.0, 0.0, 0.5, 1.0),
        link_color: gpui::hsla(0.6, 0.8, 0.6, 1.0),
        subsup_color: gpui::hsla(0.0, 0.0, 0.65, 1.0),
        inline_code_bg: code_bg,
        highlight_bg: hl_bg,
        caret_color: gpui::hsla(0.6, 0.9, 0.5, 1.0),
        find_highlight_bg: find_bg,
        active_find_highlight_bg: active_bg,
    };

    // 普通命中覆盖 "ma" (5..7)，激活命中覆盖 "od" (14..16)，IME 组合覆盖 "ar" (6..8)
    let runs = build_projected_line_runs(
        &projected,
        &[5..7, 14..16],
        Some(&(14..16)),
        Some(&(6..8)),
        &style,
    );
    let total_len: usize = runs.iter().map(|r| r.len).sum();
    assert_eq!(total_len, projected.display_text.len());

    // 查找每段展示偏移对应的背景与下划线：
    // "m" (disp 3..4): 普通命中 > 行内高亮
    // "a" (disp 4..5): 普通命中 + IME 下划线
    // "r" (disp 5..6): 行内高亮 + IME 下划线
    // "k" (disp 6..7): 行内高亮
    // "c" (disp 8..9): 行内代码
    // "od" (disp 9..11): 激活命中 > 行内代码
    // "e" (disp 11..12): 行内代码
    let find_at = |pos: usize| -> &gpui::TextRun {
        let mut off = 0usize;
        for r in &runs {
            if pos >= off && pos < off + r.len {
                return r;
            }
            off += r.len;
        }
        panic!("missing run at {pos}");
    };
    assert_eq!(find_at(3).background_color, Some(find_bg));
    assert!(find_at(3).underline.is_none());
    assert_eq!(find_at(4).background_color, Some(find_bg));
    assert!(find_at(4).underline.is_some());
    assert_eq!(find_at(5).background_color, Some(hl_bg));
    assert!(find_at(5).underline.is_some());
    assert_eq!(find_at(6).background_color, Some(hl_bg));
    assert!(find_at(6).underline.is_none());
    assert_eq!(find_at(8).background_color, Some(code_bg));
    assert_eq!(find_at(9).background_color, Some(active_bg));
    assert_eq!(find_at(11).background_color, Some(code_bg));
}

#[test]
fn stale_multibyte_find_highlights_clamp_to_valid_utf8_boundaries() {
    use super::live_line::{
        LiveLineRunStyle, build_projected_line_runs, map_buf_range_to_display,
        split_code_line_highlight_runs,
    };
    use zeroview_core::{LineProjectionOpts, ProjectedLine, Selection};

    // 每个中文字符 3 字节："标题"(0..6) "中文"(6..12) "测试"(12..18)
    let line = "标题中文测试";
    let sel = Selection::collapsed(0);
    let projected = ProjectedLine::project_with_options(
        line,
        100,
        &sel,
        LineProjectionOpts {
            reveal_prefix_on_cursor: true,
            reveal_inline_on_cursor: true,
            ..Default::default()
        },
    );
    let style_font = gpui::font("Inter");
    let style_mono = gpui::font("Menlo");
    let find_bg = gpui::hsla(0.15, 0.8, 0.6, 0.25);
    let active_bg = gpui::hsla(0.1, 0.9, 0.5, 0.36);
    let style = LiveLineRunStyle {
        font: &style_font,
        italic_font: &style_font,
        mono_font: &style_mono,
        base_color: gpui::hsla(0.0, 0.0, 0.9, 1.0),
        marker_color: gpui::hsla(0.0, 0.0, 0.5, 1.0),
        link_color: gpui::hsla(0.6, 0.8, 0.6, 1.0),
        subsup_color: gpui::hsla(0.0, 0.0, 0.65, 1.0),
        inline_code_bg: gpui::hsla(0.0, 0.0, 0.2, 1.0),
        highlight_bg: gpui::hsla(0.2, 0.7, 0.7, 0.2),
        caret_color: gpui::hsla(0.6, 0.9, 0.5, 1.0),
        find_highlight_bg: find_bg,
        active_find_highlight_bg: active_bg,
    };

    // 模拟大文档 60ms 异步查找窗口期内传入落在多字节字符中间的过期偏移
    let stale_finds = vec![101..107, 108..110, 113..120];
    let stale_active = 107..113;
    let runs = build_projected_line_runs(
        &projected,
        &stale_finds,
        Some(&stale_active),
        Some(&(104..111)),
        &style,
    );
    let total_len: usize = runs.iter().map(|r| r.len).sum();
    assert_eq!(total_len, projected.display_text.len());
    let mut off = 0usize;
    for r in &runs {
        assert!(
            projected.display_text.is_char_boundary(off),
            "run start {off} is not char boundary"
        );
        assert!(
            projected.display_text.is_char_boundary(off + r.len),
            "run end {} is not char boundary",
            off + r.len
        );
        let _ = &projected.display_text[off..off + r.len];
        off += r.len;
    }

    // 代码行映射同样必须对落入多字节字符内部的偏移做安全边界兜底
    let code_line = "// 中文注释";
    let code_proj = ProjectedLine::project_with_options(
        code_line,
        50,
        &sel,
        LineProjectionOpts {
            source_mode: true,
            ..Default::default()
        },
    );
    let mapped_find = map_buf_range_to_display(&code_proj, &(54..61)).expect("non-empty");
    assert!(code_proj.display_text.is_char_boundary(mapped_find.start));
    assert!(code_proj.display_text.is_char_boundary(mapped_find.end));
    let code_runs = split_code_line_highlight_runs(
        code_proj.display_text.len(),
        &[],
        gpui::hsla(0.0, 0.0, 0.9, 1.0),
        &[mapped_find],
        None,
        None,
    );
    assert_eq!(
        code_runs.iter().map(|r| r.range.len()).sum::<usize>(),
        code_proj.display_text.len()
    );
    for cr in &code_runs {
        assert!(code_proj.display_text.is_char_boundary(cr.range.start));
        assert!(code_proj.display_text.is_char_boundary(cr.range.end));
    }
}

#[test]
fn collapsed_replaced_math_run_highlights_on_partial_find_match() {
    use super::live_line::{LiveLineRunStyle, build_projected_line_runs};
    use zeroview_core::{LineProjectionOpts, ProjectedLine, Selection};

    // 光标在 0，`$a^2$` (2..7, 内容 3..6) 处于折叠替换态 `a²` (`is_replaced == true`)
    let line = "x $a^2$ y";
    let sel = Selection::collapsed(0);
    let projected = ProjectedLine::project_with_options(
        line,
        0,
        &sel,
        LineProjectionOpts {
            reveal_prefix_on_cursor: true,
            reveal_inline_on_cursor: true,
            ..Default::default()
        },
    );
    let style_font = gpui::font("Inter");
    let style_mono = gpui::font("Menlo");
    let find_bg = gpui::hsla(0.15, 0.8, 0.6, 0.25);
    let active_bg = gpui::hsla(0.1, 0.9, 0.5, 0.36);
    let style = LiveLineRunStyle {
        font: &style_font,
        italic_font: &style_font,
        mono_font: &style_mono,
        base_color: gpui::hsla(0.0, 0.0, 0.9, 1.0),
        marker_color: gpui::hsla(0.0, 0.0, 0.5, 1.0),
        link_color: gpui::hsla(0.6, 0.8, 0.6, 1.0),
        subsup_color: gpui::hsla(0.0, 0.0, 0.65, 1.0),
        inline_code_bg: gpui::hsla(0.0, 0.0, 0.2, 1.0),
        highlight_bg: gpui::hsla(0.2, 0.7, 0.7, 0.2),
        caret_color: gpui::hsla(0.6, 0.9, 0.5, 1.0),
        find_highlight_bg: find_bg,
        active_find_highlight_bg: active_bg,
    };

    // 非激活查找命中公式内部 `a^` (3..5)，与 `3..6` 相交但不完全覆盖
    let runs = build_projected_line_runs(
        &projected,
        std::slice::from_ref(&(3..5)),
        None,
        None,
        &style,
    );
    let math_run = runs
        .iter()
        .find(|r| r.background_color == Some(find_bg))
        .expect("collapsed replaced math run should highlight on intersecting find match");
    assert_eq!(math_run.len, "a²".len());
}

#[test]
fn typewriter_padding_and_center_scroll_math_are_accurate() {
    use super::viewport::{compute_typewriter_padding, compute_typewriter_scroll_offset};

    // 关闭打字机模式返回默认留白
    assert_eq!(
        compute_typewriter_padding(800.0, 26.0, false),
        (32.0, 140.0)
    );
    // 开启打字机模式按视口半高动态留白
    let (top, bot) = compute_typewriter_padding(800.0, 26.0, true);
    assert!((top - 387.0).abs() < 0.5);
    assert!((bot - 427.0).abs() < 0.5);
    // 矮视口留白下限钳位（top >= 80, bot = top + 40）
    assert_eq!(compute_typewriter_padding(120.0, 26.0, true), (80.0, 120.0));
    // 未知或极小视口尺寸（<= 40px）安全回退
    assert_eq!(compute_typewriter_padding(0.0, 26.0, true), (260.0, 340.0));
    assert_eq!(compute_typewriter_padding(40.0, 26.0, true), (260.0, 340.0));

    // 光标在视口偏下（line=600..626, vp=0..800 -> vp_mid=400, cursor_mid=613 -> delta=-213）
    let next = compute_typewriter_scroll_offset(-100.0, 600.0, 626.0, 0.0, 800.0, 2000.0);
    assert_eq!(next, Some(-313.0));
    // 非零视口顶部偏移同样精准对齐中线（vp=50..850 -> vp_mid=450, cursor_mid=250 -> delta=+200）
    let shifted = compute_typewriter_scroll_offset(-400.0, 237.0, 263.0, 50.0, 800.0, 2000.0);
    assert_eq!(shifted, Some(-200.0));
    // 1.5px 死区内不重复微抖（delta = 0 与 delta = 1.5）
    assert_eq!(
        compute_typewriter_scroll_offset(-100.0, 387.0, 413.0, 0.0, 800.0, 2000.0),
        None
    );
    assert_eq!(
        compute_typewriter_scroll_offset(-100.0, 385.5, 411.5, 0.0, 800.0, 2000.0),
        None
    );
    // 超过滚动上界钳位到 0.0；已在 0.0 时不再重复返回
    let clamped_top = compute_typewriter_scroll_offset(-50.0, 100.0, 126.0, 0.0, 800.0, 2000.0);
    assert_eq!(clamped_top, Some(0.0));
    assert_eq!(
        compute_typewriter_scroll_offset(0.0, 100.0, 126.0, 0.0, 800.0, 2000.0),
        None
    );
    // 超过滚动下界钳位到 -max_scroll；已在底界不再重复返回
    let clamped_bot = compute_typewriter_scroll_offset(-1900.0, 600.0, 626.0, 0.0, 800.0, 2000.0);
    assert_eq!(clamped_bot, Some(-2000.0));
    assert_eq!(
        compute_typewriter_scroll_offset(-2000.0, 600.0, 626.0, 0.0, 800.0, 2000.0),
        None
    );
    // max_scroll <= 0 时安全钳位至 0.0，且视口高度 <= 1.0 直接返回 None
    assert_eq!(
        compute_typewriter_scroll_offset(0.0, 600.0, 626.0, 0.0, 800.0, 0.0),
        None
    );
    assert_eq!(
        compute_typewriter_scroll_offset(-12.0, 600.0, 626.0, 0.0, 800.0, -10.0),
        Some(0.0)
    );
    assert_eq!(
        compute_typewriter_scroll_offset(-100.0, 600.0, 626.0, 0.0, 1.0, 2000.0),
        None
    );
}

#[test]
fn blank_line_height_matches_full_line_height_without_jump() {
    use super::viewport::{HeightEstimateCtx, blank_line_height_px, estimate_block_height};

    assert!((blank_line_height_px(16.0, 1.6) - 25.6).abs() < 0.01);
    assert!((blank_line_height_px(10.0, 1.2) - 16.0).abs() < 0.01);

    // 估算高度与空行恒定渲染高度严格一致，不随光标进入/离开而跳变
    let blank = MarkdownBlock {
        id: 0,
        range: 0..0,
        line_range: 0..1,
        kind: BlockKind::BlankLine,
    };
    let ctx = HeightEstimateCtx {
        content_w: 760.0,
        base_sz: 16.0,
        line_height_mult: 1.6,
        line_h: 16.0 * 1.6,
        source_mode: false,
        show_line_numbers_in_code: true,
    };
    assert!(
        (estimate_block_height(&blank, None, ctx) - blank_line_height_px(16.0, 1.6)).abs() < 1e-4
    );
}

#[test]
fn ensure_visible_prescroll_skips_in_view_and_targets_center_or_top_when_offscreen() {
    use super::viewport::compute_ensure_visible_prescroll;

    // 块已完全在当前视口 [1000, 1800] 内：常规模式与打字机模式均不触发跨屏预滚动
    assert_eq!(
        compute_ensure_visible_prescroll(1000.0, 800.0, 1200.0, 40.0, 5000.0, false),
        None
    );
    assert_eq!(
        compute_ensure_visible_prescroll(1000.0, 800.0, 1200.0, 40.0, 5000.0, true),
        None
    );

    // 超高块已部分覆盖视口时不硬拉回块顶
    assert_eq!(
        compute_ensure_visible_prescroll(1000.0, 800.0, 600.0, 1500.0, 5000.0, false),
        None
    );

    // 跨屏跳回上方离屏块（block=100..140, scrolled=3000）：常规模式预滚至 block_top
    assert_eq!(
        compute_ensure_visible_prescroll(3000.0, 800.0, 100.0, 40.0, 5000.0, false),
        Some(100.0)
    );
    // 跨屏跳往下方离屏块（block=4200..4240, scrolled=1000）：
    // 常规模式预滚至 block_top=4200；打字机模式直接预居中至 4200 + 20 - 400 = 3820
    assert_eq!(
        compute_ensure_visible_prescroll(1000.0, 800.0, 4200.0, 40.0, 5000.0, false),
        Some(4200.0)
    );
    assert_eq!(
        compute_ensure_visible_prescroll(1000.0, 800.0, 4200.0, 40.0, 5000.0, true),
        Some(3820.0)
    );

    // 上下界钳位：靠文档顶部打字机预居中不小于 0，靠文档底部不超过 max_scroll
    assert_eq!(
        compute_ensure_visible_prescroll(2000.0, 800.0, 50.0, 40.0, 5000.0, true),
        Some(0.0)
    );
    assert_eq!(
        compute_ensure_visible_prescroll(0.0, 800.0, 5200.0, 40.0, 5000.0, false),
        Some(5000.0)
    );
    // 无效视口高度直接返回 None
    assert_eq!(
        compute_ensure_visible_prescroll(1000.0, 0.0, 4200.0, 40.0, 5000.0, true),
        None
    );
}

#[test]
fn multi_segment_display_offset_mapping_handles_br_newlines_accurately() {
    use super::live_line::{
        hit_wrapped_segment_by_y, locate_visual_row_segment, locate_wrapped_segment,
    };

    // 模拟 "第一行\n\n第三行" 三段（字节长度 9, 0, 9，段高 24, 24, 48，其中第 3 段软折两行）
    let segs = [(9usize, 24.0f32), (0, 24.0), (9, 48.0)];
    assert_eq!(locate_wrapped_segment(&segs, 0), (0, 0, 0.0));
    assert_eq!(locate_wrapped_segment(&segs, 9), (0, 9, 0.0));
    // 索引 10 位于第 2 段（空行）
    assert_eq!(locate_wrapped_segment(&segs, 10), (1, 0, 24.0));
    // 索引 11..=20 位于第 3 段
    assert_eq!(locate_wrapped_segment(&segs, 11), (2, 0, 48.0));
    assert_eq!(locate_wrapped_segment(&segs, 20), (2, 9, 48.0));
    // 越界偏移安全钳位至末段末尾
    assert_eq!(locate_wrapped_segment(&segs, 99), (2, 9, 48.0));
    assert_eq!(locate_wrapped_segment(&[], 5), (0, 0, 0.0));

    // Y 坐标命中测试（含非严格钳位与严格越界拒绝）
    assert_eq!(
        hit_wrapped_segment_by_y(&segs, 10.0, false),
        Some((0, 0, 0.0))
    );
    assert_eq!(
        hit_wrapped_segment_by_y(&segs, 30.0, false),
        Some((1, 10, 24.0))
    );
    assert_eq!(
        hit_wrapped_segment_by_y(&segs, 70.0, false),
        Some((2, 11, 48.0))
    );
    assert_eq!(
        hit_wrapped_segment_by_y(&segs, -5.0, false),
        Some((0, 0, 0.0))
    );
    assert_eq!(
        hit_wrapped_segment_by_y(&segs, 120.0, false),
        Some((2, 11, 48.0))
    );
    assert_eq!(hit_wrapped_segment_by_y(&segs, -5.0, true), None);
    assert_eq!(hit_wrapped_segment_by_y(&segs, 96.0, true), None);
    assert_eq!(hit_wrapped_segment_by_y(&segs, 120.0, true), None);
    assert_eq!(hit_wrapped_segment_by_y(&[], 10.0, false), None);

    // 跨 `<br>` 分段视觉行步进映射：第 0 段折 2 行、第 1 段空行 1 行、第 2 段折 2 行
    let row_segs = [(12usize, 2usize), (0, 1), (9, 2)];
    assert_eq!(locate_visual_row_segment(&row_segs, 0), Some((0, 0, 0)));
    assert_eq!(locate_visual_row_segment(&row_segs, 1), Some((0, 0, 1)));
    assert_eq!(locate_visual_row_segment(&row_segs, 2), Some((1, 13, 0)));
    assert_eq!(locate_visual_row_segment(&row_segs, 3), Some((2, 14, 0)));
    assert_eq!(locate_visual_row_segment(&row_segs, 4), Some((2, 14, 1)));
    assert_eq!(locate_visual_row_segment(&row_segs, 5), None);
}

#[test]
fn oversized_line_prunes_inline_image_hint_and_chunk_boundary_scan_is_exact() {
    use super::viewport::{HeightEstimateCtx, estimate_block_height};
    use super::{buffer_line_has_inline_image_hint, chunks_have_inline_image_hint};
    use zeroview_core::{Document, INLINE_PARSE_MAX_BYTES};

    // 1. 超过 INLINE_PARSE_MAX_BYTES 的压缩长行即使包含 `![a](b.png)` 也必须 O(1) 剪枝，不误加 120px 预估高
    let long_with_img = format!("![a](b.png) {}", "x".repeat(INLINE_PARSE_MAX_BYTES + 32));
    let long_plain = format!("plain_text! {}", "x".repeat(INLINE_PARSE_MAX_BYTES + 32));
    let doc_long_img = Document::new(10, &long_with_img, None);
    let doc_long_plain = Document::new(11, &long_plain, None);
    assert!(
        !buffer_line_has_inline_image_hint(&doc_long_img.buffer, 0),
        "超过 INLINE_PARSE_MAX_BYTES 的超长行必须剪枝返回 false"
    );
    let ctx = HeightEstimateCtx {
        content_w: 760.0,
        base_sz: 16.0,
        line_height_mult: 1.6,
        line_h: 25.6,
        source_mode: false,
        show_line_numbers_in_code: true,
    };
    let h_long_img =
        estimate_block_height(&doc_long_img.blocks[0], Some(&doc_long_img.buffer), ctx);
    let h_long_plain =
        estimate_block_height(&doc_long_plain.blocks[0], Some(&doc_long_plain.buffer), ctx);
    assert!(
        (h_long_img - h_long_plain).abs() < 0.01,
        "超长行不应因行内图片特征误加 120px（实际 {h_long_img} vs {h_long_plain}）"
    );

    // 2. 跨 chunk 边界（含 1 字节碎片）零拷贝扫描精确命中 `![` 与 `<img` 且不误判 `<imgx`
    let md_chunks: [&[u8]; 3] = [b"hello !", b"[alt](", b"a.png)"];
    let md_len: usize = md_chunks.iter().map(|c| c.len()).sum();
    assert!(chunks_have_inline_image_hint(md_chunks, md_len, 0));

    let html_chunks: [&[u8]; 4] = [b"pre <i", b"m", b"g", b" src=\"a.png\">"];
    let html_len: usize = html_chunks.iter().map(|c| c.len()).sum();
    assert!(chunks_have_inline_image_hint(html_chunks, html_len, 0));

    let false_tag: [&[u8]; 2] = [b"pre <img", b"x src=\"a.png\">"];
    let false_len: usize = false_tag.iter().map(|c| c.len()).sum();
    assert!(!chunks_have_inline_image_hint(false_tag, false_len, 0));

    // 3. 恰好在 prefix_len 之前的图片标记会被跳过，正文内的正常命中
    let prefixed: [&[u8]; 2] = [b"> ", b"![ok](x.png)"];
    let pref_len: usize = prefixed.iter().map(|c| c.len()).sum();
    assert!(chunks_have_inline_image_hint(prefixed, pref_len, 2));
}

#[test]
fn code_gutter_width_scales_with_line_digits_and_has_min_floor() {
    use super::viewport::{
        HeightEstimateCtx, VirtualKey, VirtualScrollModel, compute_code_gutter_width,
        estimate_block_height,
    };
    use zeroview_core::Document;

    // 1. 1/2/3/4 位行数宽度验证与 34px 最小下限
    let w_zero = compute_code_gutter_width(0, 8.0);
    let w_one_digit = compute_code_gutter_width(5, 8.0);
    let w_two_digits = compute_code_gutter_width(99, 8.0);
    let w_three_digits = compute_code_gutter_width(150, 8.0);
    let w_four_digits = compute_code_gutter_width(1200, 8.0);
    assert!(w_zero >= 34.0);
    assert!((w_one_digit - 34.0).abs() < 1e-4);
    assert!((w_two_digits - w_one_digit).abs() < 1e-4);
    assert!(w_three_digits > w_two_digits);
    assert!(w_four_digits > w_three_digits);
    // 极小等宽字宽下仍受 34px 最小下限保护
    assert!((compute_code_gutter_width(5, 4.0) - 34.0).abs() < 1e-4);

    // 2. 开启/关闭 show_line_numbers_in_code 时，宽代码行因扣除行号列宽度触发额外折行估算
    let wide_code = format!("```rust\n{}\n```\n", "a".repeat(60));
    let doc = Document::new(1, &wide_code, None);
    let ctx_no_ln = HeightEstimateCtx {
        content_w: 500.0,
        base_sz: 16.0,
        line_height_mult: 1.6,
        line_h: 25.6,
        source_mode: false,
        show_line_numbers_in_code: false,
    };
    let ctx_with_ln = HeightEstimateCtx {
        show_line_numbers_in_code: true,
        ..ctx_no_ln
    };
    let h_no_ln = estimate_block_height(&doc.blocks[0], Some(&doc.buffer), ctx_no_ln);
    let h_with_ln = estimate_block_height(&doc.blocks[0], Some(&doc.buffer), ctx_with_ln);
    assert!(
        h_with_ln > h_no_ln,
        "开启行号扣除行号列宽度后，临界宽代码行应估算更高（with_ln={h_with_ln}, no_ln={h_no_ln}）"
    );

    // 3. VirtualScrollModel::ensure 在切换 show_line_numbers_in_code 时必须使旧高度缓存失效并重算
    let mut vmodel = VirtualScrollModel::default();
    let key_no_ln = VirtualKey {
        font_bits: ctx_no_ln.base_sz.to_bits(),
        line_h_bits: ctx_no_ln.line_h.to_bits(),
        width_q: (ctx_no_ln.content_w * 4.0).round() as u32,
        source_mode: false,
        show_line_numbers_in_code: false,
    };
    let key_with_ln = VirtualKey {
        show_line_numbers_in_code: true,
        ..key_no_ln
    };
    vmodel.ensure(
        key_no_ln,
        doc.edit_revision,
        doc.last_block_edit,
        &doc.blocks,
        &doc.buffer,
        ctx_no_ln,
        0.0,
    );
    let cached_no_ln = vmodel.height_of(0);
    assert!((cached_no_ln - h_no_ln).abs() < 0.01);

    vmodel.ensure(
        key_with_ln,
        doc.edit_revision,
        doc.last_block_edit,
        &doc.blocks,
        &doc.buffer,
        ctx_with_ln,
        0.0,
    );
    let cached_with_ln = vmodel.height_of(0);
    assert!(
        (cached_with_ln - h_with_ln).abs() < 0.01 && cached_with_ln > cached_no_ln,
        "切换代码块行号开关后虚拟滚动模型必须重算高度（cached_with_ln={cached_with_ln}, cached_no_ln={cached_no_ln}）"
    );
}

#[test]
fn blocks_dispatch_layer_contracts_and_mermaid_helpers() {
    use super::blocks::code::{MermaidPan, MermaidView};
    use super::blocks::media::{
        InlineImageSpec, expand_image_save_folder, has_url_scheme, heading_slug, loose_slug,
        percent_decode,
    };
    use super::blocks::{BlockRenderCtx, BlockRowDecoration};
    use crate::html_render::ImgStyleHints;

    let block = MarkdownBlock {
        id: 42,
        range: 0..5,
        line_range: 0..1,
        kind: BlockKind::Paragraph {
            content_range: 0..5,
        },
    };
    let ctx = BlockRenderCtx {
        block_ix: 0,
        block: &block,
        is_active: true,
        base_sz: 16.0,
        max_content_w: 760.0,
        body_font: gpui::font("Inter"),
        mono_font: gpui::font("Menlo"),
        text_primary: gpui::hsla(0.0, 0.0, 0.9, 1.0),
        is_empty_doc: false,
    };
    assert_eq!(ctx.block_ix, 0);
    assert!(ctx.is_active);
    assert!((ctx.max_content_w - 760.0).abs() < f32::EPSILON);

    let theme = zeroview_theme::find_theme("github", None);
    let deco = BlockRowDecoration {
        row_group: None,
        left_handle: None,
        hover_preview: false,
        drag_source: false,
        settle_glow: 0.0,
        colors: &theme.colors,
    };
    assert!(!deco.hover_preview);

    // 验证 blocks::media 导出的纯函数与 InlineImageSpec 契约
    let spec = InlineImageSpec {
        full_range: 0..10,
        url: "a.png".to_string(),
        alt: "alt".to_string(),
        style_hints: ImgStyleHints::default(),
    };
    assert_eq!(spec.url, "a.png");
    assert_eq!(expand_image_save_folder("", None), "./assets");
    assert!(has_url_scheme("https://example.com"));
    assert_eq!(heading_slug("Hello World"), "hello-world");
    assert_eq!(loose_slug("一、概述"), "一概述");
    assert_eq!(percent_decode("%E4%B8%AD"), "中");

    // 验证 MermaidView / MermaidPan 缩放夹逼与块归属辅助方法
    let mv = MermaidView {
        zoom: 12.0,
        committed_zoom: 0.05,
        ..Default::default()
    };
    assert!((mv.clamped_zoom() - 4.0).abs() < f32::EPSILON);
    assert!((mv.clamped_committed_zoom() - 0.3).abs() < f32::EPSILON);
    assert!((MermaidView::clamp_zoom(1.5) - 1.5).abs() < f32::EPSILON);

    let pan = MermaidPan {
        block_ix: 7,
        origin: point(px(10.0), px(20.0)),
        start: (0.0, 0.0),
    };
    assert!(pan.is_for_block(7));
    assert!(!pan.is_for_block(8));
}

#[test]
fn commit_preedit_and_sync_marked_reports_change_only_when_revision_advances() {
    use super::ime_clipboard::commit_preedit_and_sync_marked;
    use zeroview_core::{Document, Selection};

    // 1. 非组合态且存在过期 marked_range 时，不视为内容变更并清除 marked_range
    let mut doc = Document::new(1, "hello", None);
    let rev0 = doc.edit_revision;
    let mut marked = Some(0..2);
    assert!(!commit_preedit_and_sync_marked(&mut doc, &mut marked));
    assert_eq!(doc.edit_revision, rev0);
    assert_eq!(marked, None);

    // 2. 空预编辑撤销组合（未改写原文）不递增修订号，不误报变更
    doc.selection = Selection::new(0, 5);
    marked = doc.update_composition(None, "hello");
    assert!(marked.is_some());
    assert!(!commit_preedit_and_sync_marked(&mut doc, &mut marked));
    assert_eq!(doc.edit_revision, rev0);
    assert_eq!(marked, None);
    assert_eq!(doc.buffer.text(), "hello");

    // 3. 真实预编辑提交会递增修订号并同步清空 marked_range
    doc.selection = Selection::collapsed(5);
    marked = doc.update_composition(None, " world");
    assert!(marked.is_some());
    assert!(commit_preedit_and_sync_marked(&mut doc, &mut marked));
    assert!(doc.edit_revision > rev0);
    assert_eq!(marked, None);
    assert_eq!(doc.buffer.text(), "hello world");
}

#[test]
fn large_base64_and_ref_images_pass_hints_extraction_and_bounded_height_estimation() {
    use super::blocks::media::extract_inline_images_from_line_with_refs;
    use super::table::safe_table_cell_display_width;
    use super::viewport::{HeightEstimateCtx, estimate_block_height};
    use super::{buffer_line_has_inline_image_hint, line_has_inline_image_hint};
    use zeroview_core::{Document, INLINE_PARSE_MAX_BYTES};

    // 1. 超过 8KB 的 Base64 行内图片不再被剪枝，能正确提取 URL 与估算合理块高（不爆表）
    let big_b64 = "A".repeat(INLINE_PARSE_MAX_BYTES + 20_000);
    let md_para = format!("说明 ![大图](data:image/png;base64,{big_b64}) 结束\n");
    assert!(line_has_inline_image_hint(&md_para));
    let doc_para = Document::new(1, &md_para, None);
    assert!(buffer_line_has_inline_image_hint(&doc_para.buffer, 0));

    let extracted = extract_inline_images_from_line_with_refs(&md_para, 0, None);
    assert_eq!(extracted.len(), 1);
    assert_eq!(extracted[0].alt, "大图");
    assert!(extracted[0].url.starts_with("data:image/png;base64,"));

    let ctx = HeightEstimateCtx {
        content_w: 760.0,
        base_sz: 16.0,
        line_height_mult: 1.6,
        line_h: 25.6,
        source_mode: false,
        show_line_numbers_in_code: false,
    };
    let h_para = estimate_block_height(&doc_para.blocks[0], Some(&doc_para.buffer), ctx);
    assert!(
        h_para > 100.0 && h_para < 600.0,
        "折叠后的超长 Base64 段落预估高度应保持合理范围，实际: {h_para}"
    );

    // 2. HTML Base64 块与引用定义块的高度估算不会随 Base64 长度线性爆炸
    let html_b64 = format!("<img src=\"data:image/png;base64,{big_b64}\" alt=\"x\" />\n");
    let doc_html = Document::new(2, &html_b64, None);
    let h_html = estimate_block_height(&doc_html.blocks[0], Some(&doc_html.buffer), ctx);
    assert!(
        h_html < 600.0,
        "HTML Base64 图片块预估高度不应随载荷爆炸，实际: {h_html}"
    );

    let ref_doc = Document::new(
        3,
        &format!("前面 ![徽标][logo] 后面\n\n[logo]: data:image/png;base64,{big_b64}\n"),
        None,
    );
    let ref_imgs = extract_inline_images_from_line_with_refs(
        "前面 ![徽标][logo] 后面",
        0,
        Some(&ref_doc.link_defs),
    );
    assert_eq!(ref_imgs.len(), 1);
    assert_eq!(ref_imgs[0].alt, "徽标");
    assert!(ref_imgs[0].url.starts_with("data:image/png;base64,"));

    let link_def_block = ref_doc
        .blocks
        .iter()
        .find(|b| matches!(b.kind, zeroview_core::BlockKind::LinkDef { .. }))
        .expect("应解析出 LinkDef 块");
    let h_def = estimate_block_height(link_def_block, Some(&ref_doc.buffer), ctx);
    assert!((h_def - 40.0).abs() < 1e-4);

    // 3. 表格 Base64 单元格宽度估算走常数快路径
    assert_eq!(safe_table_cell_display_width(&md_para), 24);
}

#[test]
fn selection_autoscroll_delta_and_granularity_drag_endpoints_work_accurately() {
    use super::input::{compute_drag_selection_endpoints, compute_selection_autoscroll_delta};
    use super::state::SelectionDragGranularity;
    use zeroview_core::Document;

    // 1. 边缘自动滚动：安全区为 0，顶部正值、底部负值、越界平滑加速
    assert_eq!(compute_selection_autoscroll_delta(250.0, 100.0, 500.0), 0.0);
    assert_eq!(compute_selection_autoscroll_delta(50.0, 100.0, 100.5), 0.0);
    let top_edge = compute_selection_autoscroll_delta(110.0, 100.0, 500.0);
    let top_far = compute_selection_autoscroll_delta(20.0, 100.0, 500.0);
    assert!(top_edge > 0.0 && top_far > top_edge && top_far <= 36.01);
    let bot_edge = compute_selection_autoscroll_delta(490.0, 100.0, 500.0);
    let bot_far = compute_selection_autoscroll_delta(580.0, 100.0, 500.0);
    assert!(bot_edge < 0.0 && bot_far < bot_edge && bot_far >= -36.01);

    // 2. 双击按词拖选与三击按行拖选：正反向拖动均始终保留初始锚词/锚行
    let doc = Document::new(1, "alpha beta gamma\nsecond line here\nthird row", None);
    let beta_start = "alpha ".len();
    let beta_end = beta_start + "beta".len();
    let word_mode = SelectionDragGranularity::Word {
        anchor_range: beta_start..beta_end,
    };
    let (a_fwd, h_fwd) = compute_drag_selection_endpoints(&doc, &word_mode, beta_end + 3);
    assert_eq!((a_fwd, h_fwd), (beta_start, "alpha beta gamma".len()));
    let (a_rev, h_rev) = compute_drag_selection_endpoints(&doc, &word_mode, 2);
    assert_eq!((a_rev, h_rev), (beta_end, 0));

    let line2_start = "alpha beta gamma\n".len();
    let line2_range = doc.buffer.line_select_range(line2_start + 2);
    let line_mode = SelectionDragGranularity::Line {
        anchor_range: line2_range.clone(),
    };
    let (la_up, lh_up) = compute_drag_selection_endpoints(&doc, &line_mode, 3);
    assert_eq!((la_up, lh_up), (line2_range.end, 0));
    let (la_dn, lh_dn) =
        compute_drag_selection_endpoints(&doc, &line_mode, doc.buffer.len_bytes() - 2);
    assert_eq!((la_dn, lh_dn), (line2_range.start, doc.buffer.len_bytes()));
}

#[test]
fn effective_active_block_freezes_morph_during_drag_and_multi_block_selection() {
    use super::input::resolve_effective_active_block;
    use zeroview_core::{BlockKind, Document, Selection};

    let md = "第一段\n\n$$\nx^2 + y^2\n$$\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n尾段";
    let mut doc = Document::new(1, md, None);
    let para_ix = 0usize;
    let math_ix = doc
        .blocks
        .iter()
        .position(|b| matches!(b.kind, BlockKind::MathBlock { .. }))
        .unwrap();
    let table_ix = doc
        .blocks
        .iter()
        .position(|b| matches!(b.kind, BlockKind::Table { .. }))
        .unwrap();
    let math_range = doc.blocks[math_ix].range.clone();

    // 1. 折叠光标落入数学块：允许展开编辑
    doc.selection = Selection::collapsed(math_range.start + 3);
    assert_eq!(
        resolve_effective_active_block(&doc, false, None, None),
        Some(math_ix)
    );

    // 2. 从段落起拖扫过数学块与表格：拖动中保持冻结原激活块，不临时引爆数学块/表格工具栏
    doc.selection = Selection::new(0, doc.blocks[table_ix].range.start + 2);
    assert_eq!(
        resolve_effective_active_block(&doc, true, Some(para_ix), Some(para_ix)),
        Some(para_ix)
    );

    // 3. 跨块拖选松手后：不激活终点处的表格工具栏或数学块源码框
    assert_eq!(
        resolve_effective_active_block(&doc, false, None, Some(para_ix)),
        None
    );

    // 4. 已打开数学块编辑态后在其内部拖选：保持展开可继续选中复制公式源码
    doc.selection = Selection::new(math_range.start + 3, math_range.end - 3);
    assert_eq!(
        resolve_effective_active_block(&doc, false, None, Some(math_ix)),
        Some(math_ix)
    );
}

#[test]
fn hit_test_in_records_with_viewport_handles_clipping_edge_dist_2d_tables_and_atomic_blocks() {
    use super::LineLayoutRecord;
    use super::input::hit_test_in_records_with_viewport;
    use gpui::{Bounds, TextAlign, point, px, size};
    use smallvec::SmallVec;
    use zeroview_core::{Document, ProjectedLine, Selection};

    let md = "OverscanTop\n# BigHeading\nShortPara\n| LeftCol | RightCol |\n|---|---|\n| L1 | R1 |\n![img](a.png)";
    let doc = Document::new(1, md, None);
    let make_rec = |line_index: usize,
                    range: std::ops::Range<usize>,
                    x: f32,
                    y: f32,
                    w: f32,
                    h: f32,
                    atomic_block: bool| LineLayoutRecord {
        line_index,
        buffer_range: range.clone(),
        projected: ProjectedLine::empty_atomic(range),
        bounds: Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
        line_height: px(h),
        wrapped_lines: SmallVec::new(),
        text_align: TextAlign::Left,
        atomic_block,
    };

    let r0 = doc.buffer.line_byte_range(0);
    let r1 = doc.buffer.line_byte_range(1);
    let r2 = doc.buffer.line_byte_range(2);
    let table_ranges = zeroview_core::split_table_row_ranges(
        &doc.buffer.line_text(3),
        doc.buffer.line_byte_range(3).start,
    )
    .unwrap();
    let r_img = doc.buffer.line_byte_range(6);

    let records = vec![
        // 位于视口外上方（y = -100..-72）的预取行
        make_rec(0, r0.clone(), 40.0, -100.0, 600.0, 28.0, false),
        // 视口内高标题（y = 10..90，高 80px）
        make_rec(1, r1.clone(), 40.0, 10.0, 600.0, 80.0, false),
        // 视口内紧邻下方矮段落（y = 100..124，高 24px），间隙为 [90, 100]
        make_rec(2, r2.clone(), 40.0, 100.0, 600.0, 24.0, false),
        // 同行双列表格单元格（y = 130..158）
        make_rec(3, table_ranges[0].clone(), 40.0, 130.0, 280.0, 28.0, false),
        make_rec(3, table_ranges[1].clone(), 340.0, 130.0, 280.0, 28.0, false),
        // 原子图片块（y = 170..370，高 200px）
        make_rec(6, r_img.clone(), 40.0, 170.0, 600.0, 200.0, true),
    ];

    let vp = Some((px(0.0), px(400.0)));

    // 1. 视口顶部越界应忽略屏外预取行 r0，落至首个可视行 r1 的可见内容起点
    assert_eq!(
        hit_test_in_records_with_viewport(&doc, &records, point(px(80.0), px(2.0)), vp),
        r1.start + "# ".len()
    );

    // 2. 落入高标题与矮段落间隙 y=92（距标题底边 2px，距段落顶边 8px）：按边距离命中标题而非中点更近的矮段落
    assert_eq!(
        hit_test_in_records_with_viewport(&doc, &records, point(px(80.0), px(92.0)), vp),
        r1.start + "# ".len()
    );

    // 3. 表格同行双列二维命中：左列/右列分别返回对应单元格字节起点
    assert_eq!(
        hit_test_in_records_with_viewport(&doc, &records, point(px(100.0), px(140.0)), vp),
        table_ranges[0].start
    );
    assert_eq!(
        hit_test_in_records_with_viewport(&doc, &records, point(px(420.0), px(140.0)), vp),
        table_ranges[1].start
    );

    // 4. 原子图片块（高 200px，中线 y=270）：上半命中块起点，下半命中块终点
    assert_eq!(
        hit_test_in_records_with_viewport(&doc, &records, point(px(200.0), px(220.0)), vp),
        r_img.start
    );
    assert_eq!(
        hit_test_in_records_with_viewport(&doc, &records, point(px(200.0), px(320.0)), vp),
        r_img.end
    );

    // 5. 末行下方越界：直接吸附到末个可视记录末尾
    assert_eq!(
        hit_test_in_records_with_viewport(&doc, &records, point(px(50.0), px(395.0)), vp),
        r_img.end
    );

    // 6. 文本记录嵌套在原子兜底探针内时，点击文本区优先命中非原子记录
    let nested = vec![
        make_rec(6, r_img.clone(), 40.0, 170.0, 600.0, 200.0, true),
        LineLayoutRecord {
            line_index: 2,
            buffer_range: r2.clone(),
            projected: ProjectedLine::project(
                "",
                r2.start,
                0,
                false,
                &Selection::collapsed(r2.start),
                false,
                0,
            ),
            bounds: Bounds::new(point(px(60.0), px(190.0)), size(px(200.0), px(24.0))),
            line_height: px(24.0),
            wrapped_lines: SmallVec::new(),
            text_align: TextAlign::Left,
            atomic_block: false,
        },
    ];
    assert_eq!(
        hit_test_in_records_with_viewport(&doc, &nested, point(px(100.0), px(200.0)), vp),
        r2.start
    );
}

#[test]
fn table_cell_caret_mapping_and_safe_multi_cell_clear_preserve_table_structure() {
    use super::table::{
        ActiveTableCell, locate_table_cell_at_byte, map_cell_markdown_offset_to_edit_offset,
        table_cell_markdown_to_edit_text, try_clear_table_selection_safely,
    };
    use zeroview_core::{BlockKind, Document, Selection, ViewMode};

    // 1. 单元格点击字节偏移映射到编辑框偏移（含 `<br>`、`\|`、`\\|`、行内代码与 UTF-8 中文）
    let raw = "第一行 \\| 甲<br>第二行 `<br>` 尾";
    let edit = table_cell_markdown_to_edit_text(raw);
    assert_eq!(edit, "第一行 | 甲\n第二行 `<br>` 尾");
    let pos_jia_md = raw.find("甲").unwrap();
    let pos_jia_edit = map_cell_markdown_offset_to_edit_offset(raw, pos_jia_md);
    assert_eq!(&edit[pos_jia_edit..pos_jia_edit + "甲".len()], "甲");
    let pos_line2_md = raw.find("第二行").unwrap();
    let pos_line2_edit = map_cell_markdown_offset_to_edit_offset(raw, pos_line2_md);
    assert_eq!(
        &edit[pos_line2_edit..pos_line2_edit + "第二行".len()],
        "第二行"
    );
    assert_eq!(
        map_cell_markdown_offset_to_edit_offset(raw, raw.len()),
        edit.len()
    );

    // 2. 可视化表格内多格安全清除与单格/整表放行策略
    let md = "前文\n\n| 列一 | 列二 |\n|---|---|\n| 数值A | 数值B |\n\n后文";
    let mut doc = Document::new(1, md, None);
    let table_ix = doc
        .blocks
        .iter()
        .position(|b| matches!(b.kind, BlockKind::Table { .. }))
        .unwrap();

    // 定位表头与数据单元格
    let col2_off = md.find("列二").unwrap();
    let val_a_off = md.find("数值A").unwrap();
    assert_eq!(
        locate_table_cell_at_byte(&doc, col2_off),
        Some((
            table_ix,
            ActiveTableCell {
                block_ix: table_ix,
                is_header: true,
                row_ix: 0,
                col_ix: 1,
            }
        ))
    );
    assert_eq!(
        locate_table_cell_at_byte(&doc, val_a_off),
        Some((
            table_ix,
            ActiveTableCell {
                block_ix: table_ix,
                is_header: false,
                row_ix: 0,
                col_ix: 0,
            }
        ))
    );
    assert_eq!(locate_table_cell_at_byte(&doc, 0), None);

    // 2a. 单单元格内选区不触发多格清格（交由常规删除替换）
    doc.selection = Selection::new(val_a_off, val_a_off + "数值A".len());
    assert!(!try_clear_table_selection_safely(&mut doc));

    // 2b. 跨表头、分隔行与数据行的多格选区：仅清格并完整保留 `|` 与 `|---|---|`，且单步撤销可恢复
    doc.selection = Selection::new(col2_off, val_a_off + "数值A".len());
    assert!(try_clear_table_selection_safely(&mut doc));
    assert!(
        doc.blocks
            .iter()
            .any(|b| matches!(b.kind, BlockKind::Table { .. })),
        "安全清格后仍应保持合法 GFM 表格块"
    );
    assert!(doc.buffer.text().contains("| 列一 |  |"));
    assert!(doc.buffer.text().contains("|---|---|"));
    assert!(doc.buffer.text().contains("|  | 数值B |"));
    assert!(doc.undo());
    assert_eq!(doc.buffer.text(), md);

    // 2c. 选中整张表或源码模式下不拦截，允许直接删除整表/原生源码编辑
    let table_range = doc.blocks[table_ix].range.clone();
    doc.selection = Selection::new(table_range.start, table_range.end);
    assert!(!try_clear_table_selection_safely(&mut doc));

    doc.view_mode = ViewMode::Source;
    doc.selection = Selection::new(col2_off, val_a_off + "数值A".len());
    assert!(!try_clear_table_selection_safely(&mut doc));
}

#[test]
fn smart_paste_converts_tsv_outside_code_block_and_preserves_inside_code_block() {
    use super::ime_clipboard::resolve_smart_paste_text;

    let tsv = "姓名\t分数\nAlice\t98\nBob\t95";
    // 正文粘贴多行多列 TSV 自动转为标准 GFM 表格
    let converted = resolve_smart_paste_text(false, Some(tsv), None).expect("tsv converted");
    assert_eq!(
        converted,
        "| 姓名  | 分数 |\n| ----- | ---- |\n| Alice | 98   |\n| Bob   | 95   |"
    );

    // 代码块内粘贴保留原始制表符，不误转表格
    let in_code = resolve_smart_paste_text(true, Some(tsv), None).expect("tsv kept in code");
    assert_eq!(in_code, tsv);

    // 单行 TSV 不在正文误转为表格（仅在表格单元格内做多列粘贴）
    let single_row = "A\tB\tC";
    assert_eq!(
        resolve_smart_paste_text(false, Some(single_row), None).as_deref(),
        Some(single_row)
    );
}

#[test]
fn dual_format_copy_policy_and_zeroview_roundtrip_paste_stay_lossless() {
    use super::ime_clipboard::{
        is_zeroview_rich_clipboard_html, resolve_smart_paste_text, should_copy_dual_format,
    };
    use zeroview_core::ViewMode;
    use zeroview_export::markdown_to_rich_clipboard_html;
    use zeroview_theme::builtin_themes;

    // 1. 仅即时渲染模式 + 开关打开 + 非代码块 + 非空且不超限时启用双格式复制
    assert!(should_copy_dual_format(
        true,
        ViewMode::LivePreview,
        false,
        128
    ));
    assert!(!should_copy_dual_format(
        false,
        ViewMode::LivePreview,
        false,
        128
    ));
    assert!(!should_copy_dual_format(true, ViewMode::Source, false, 128));
    assert!(!should_copy_dual_format(
        true,
        ViewMode::LivePreview,
        true,
        128
    ));
    assert!(!should_copy_dual_format(
        true,
        ViewMode::LivePreview,
        false,
        0
    ));
    assert!(!should_copy_dual_format(
        true,
        ViewMode::LivePreview,
        false,
        1024 * 1024
    ));

    // 2. ZeroView 自身双格式复制贴回 ZeroView 时直接走无损 Markdown 纯文本，保留 Callout/LaTeX/脚注
    let theme = &builtin_themes()[0];
    let original_md = "> [!NOTE]\n> 公式 $\\frac{a}{b}$ 与脚注[^1]\n\n[^1]: 说明";
    let rich_html = markdown_to_rich_clipboard_html(original_md, theme, true);
    assert!(is_zeroview_rich_clipboard_html(&rich_html));
    let pasted = resolve_smart_paste_text(false, Some(original_md), Some(&rich_html))
        .expect("roundtrip paste");
    assert_eq!(pasted, original_md);
}

#[test]
fn link_anchor_parser_file_url_relative_resolver_and_dedup_outline_anchors() {
    use super::blocks::media::{
        find_outline_byte_for_anchor, normalize_path_lexical, parse_file_url_to_path_and_anchor,
        parse_link_path_and_anchor, resolve_relative_doc_target,
    };
    use std::path::{Path, PathBuf};
    use zeroview_core::Document;

    // 1. 路径与 #锚点拆分（支持尖括号、?query 与 UTF-8 百分号解码）
    assert_eq!(
        parse_link_path_and_anchor("./docs/guide.md?plain=1#%E5%BF%AB%E9%80%9F%E5%BC%80%E5%A7%8B"),
        ("./docs/guide.md".to_string(), Some("快速开始".to_string()))
    );
    assert_eq!(
        parse_link_path_and_anchor("<./my doc.md#Section 2>"),
        ("./my doc.md".to_string(), Some("Section 2".to_string()))
    );
    assert_eq!(
        parse_link_path_and_anchor("guide.md#"),
        ("guide.md".to_string(), None)
    );

    // 2. file:// URL 兼容 Windows 盘符与 #锚点
    let (win_path, win_anchor) =
        parse_file_url_to_path_and_anchor("file:///C:/docs/a%20b.md#intro-1").unwrap();
    assert_eq!(
        win_path,
        normalize_path_lexical(Path::new("C:/docs/a b.md"))
    );
    assert_eq!(win_anchor.as_deref(), Some("intro-1"));

    // 3. 词法路径规整消除 `..` 与 `.`，保证 `../a.md` 与 `a.md` 命中同一标签页
    assert_eq!(
        normalize_path_lexical(Path::new("repo/docs/sub/.././guide.md")),
        PathBuf::from("repo").join("docs").join("guide.md")
    );

    // 4. 相对路径、省略 .md 扩展名、目录 README.md 与工作区根相对路径解析
    let root = std::env::temp_dir().join(format!("zv_rel_link_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let docs_dir = root.join("docs");
    let sub_dir = docs_dir.join("sub");
    let pkg_dir = root.join("pkg");
    std::fs::create_dir_all(&sub_dir).unwrap();
    std::fs::create_dir_all(&pkg_dir).unwrap();
    let current = sub_dir.join("page.md");
    let guide = docs_dir.join("guide.md");
    let pkg_readme = pkg_dir.join("README.md");
    std::fs::write(&current, "# Page").unwrap();
    std::fs::write(&guide, "# Guide").unwrap();
    std::fs::write(&pkg_readme, "# Pkg").unwrap();

    assert_eq!(
        resolve_relative_doc_target(Some(&current), Some(&root), "../guide.md"),
        Some(normalize_path_lexical(&guide))
    );
    assert_eq!(
        resolve_relative_doc_target(Some(&current), Some(&root), "../guide"),
        Some(normalize_path_lexical(&guide))
    );
    assert_eq!(
        resolve_relative_doc_target(Some(&current), Some(&root), "/docs/guide"),
        Some(normalize_path_lexical(&guide))
    );
    assert_eq!(
        resolve_relative_doc_target(Some(&current), Some(&root), "/pkg"),
        Some(normalize_path_lexical(&pkg_readme))
    );
    assert_eq!(
        resolve_relative_doc_target(Some(&current), Some(&root), "./missing.md"),
        None
    );
    let _ = std::fs::remove_dir_all(&root);

    // 5. 大纲锚点解析：重复标题 `-1/-2` 去重、显式 `{#id}`、Emoji 与内联格式剥离
    let md = "# Overview\n\n## **Quick** `Start` :rocket:\n\n## Overview\n\n## Overview\n\n## 安装指南 {#install}\n";
    let doc = Document::new(1, md, None);
    let first_ov = md.find("# Overview").unwrap();
    let quick_off = md.find("## **Quick**").unwrap();
    let second_ov = md[first_ov + 1..].find("## Overview").unwrap() + first_ov + 1;
    let third_ov = md[second_ov + 1..].find("## Overview").unwrap() + second_ov + 1;
    let install_off = md.find("## 安装指南").unwrap();

    assert_eq!(
        find_outline_byte_for_anchor(&doc.outline, "overview"),
        Some(first_ov)
    );
    assert_eq!(
        find_outline_byte_for_anchor(&doc.outline, "overview-1"),
        Some(second_ov)
    );
    assert_eq!(
        find_outline_byte_for_anchor(&doc.outline, "overview-2"),
        Some(third_ov)
    );
    assert_eq!(
        find_outline_byte_for_anchor(&doc.outline, "quick-start"),
        Some(quick_off)
    );
    assert_eq!(
        find_outline_byte_for_anchor(&doc.outline, "install"),
        Some(install_off)
    );
    assert_eq!(
        find_outline_byte_for_anchor(&doc.outline, "%E5%AE%89%E8%A3%85%E6%8C%87%E5%8D%97"),
        Some(install_off)
    );
    assert_eq!(
        find_outline_byte_for_anchor(&doc.outline, "nonexistent"),
        None
    );
}

#[test]
fn p0_wide_table_scroll_threshold_cell_width_and_utf8_file_url_safety() {
    use super::blocks::media::parse_file_url_to_path_and_anchor;
    use super::table::{safe_table_cell_display_width, should_use_horizontal_table_scroll};

    // 1. 宽表横向滚动判定：3-5 列自动折行，6 列窄表不滚，6-10 列宽表与 11+ 列启用横向滚动
    assert!(!should_use_horizontal_table_scroll(4, 960.0, 860.0));
    assert!(!should_use_horizontal_table_scroll(6, 504.0, 860.0));
    assert!(should_use_horizontal_table_scroll(6, 1080.0, 860.0));
    assert!(should_use_horizontal_table_scroll(8, 1280.0, 860.0));
    assert!(should_use_horizontal_table_scroll(11, 924.0, 860.0));

    // 2. 单元格列宽估算剥离隐藏 URL 并按 <br> 取最长单行
    let link_cell =
        "[文档](https://github.com/example/very-long-repository-path/blob/main/README.md)";
    assert_eq!(safe_table_cell_display_width(link_cell), 4);
    let br_cell = "短<br>这是一行更长的说明<br>尾";
    assert_eq!(safe_table_cell_display_width(br_cell), 18);

    // 3. 中文相对路径传入 file:// 解析器绝不触发 UTF-8 切片 panic
    assert_eq!(parse_file_url_to_path_and_anchor("中文指南文档.md"), None);
    assert_eq!(parse_file_url_to_path_and_anchor("a中文.md"), None);
}
