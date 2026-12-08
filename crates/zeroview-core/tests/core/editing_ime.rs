//! 文本编辑、撤销/重做、IME 组合输入与智能编辑相关公共 API 集成测试。

use zeroview_core::*;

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
fn text_buffer_from_text_and_from_trait_preserve_content() {
    let a = TextBuffer::from_text("第一行\n第二行");
    let b = TextBuffer::from("第一行\n第二行");
    assert_eq!(a.text(), "第一行\n第二行");
    assert_eq!(b.text(), a.text());
}
