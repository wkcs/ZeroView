# 子项目 C：高频写作交互大特性 — 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在零新增外部依赖前提下，补齐 ZeroView 对标 Typora 的 7 项高频写作交互能力：自动配对与选区包裹、代码块自动缩进与围栏闭合、`Shift+Enter` 换行（含嵌套列表/多级引用逐级反缩进与表格 `<br>` 多行编辑展示）、HTML→Markdown 富文本粘贴与选字贴 URL 成链、编辑器画布右键上下文菜单、真正居中打字机模式，以及消除空行与标题即时渲染硬跳。

**Architecture:** 核心智能编辑规则（`zeroview-core/src/smart_edit.rs`）与 HTML→Markdown 转换引擎（`zeroview-core/src/html_to_md.rs`）全部下沉至无头纯 Rust crate 保证 100% 脱离 GPUI 单元测试；`zeroview-export/src/html.rs` 拆出带 `OnceLock` 缓存的 HTML 片段渲染供 `arboard 3.7.0` 原生富文本剪贴板复用；`zeroview-app` 保持薄接线，右键菜单复用 `ZeroViewApp::active_popover` 全局弹窗宿主，打字机居中在 `on_children_prepainted` 帧末精准对齐视觉行。

**Tech Stack:** Rust 2024、`gpui 0.2.2`、`ropey 1.6`、`arboard 3.7.0`、`pulldown-cmark 0.13`、`syntect 5.3`、`unicode-segmentation 1`。

## Global Constraints

- **零新增外部 crate**：禁止在任何 `Cargo.toml` 中引入新的第三方依赖，剪贴板 HTML 读写复用已有 `arboard 3.7.0`，HTML DOM 解析复用 `zeroview-core/src/html.rs`，Markdown→HTML 片段复用 `zeroview-export/src/html.rs`。
- **语言与注释规范**：所有用户可见文案、文档与代码注释均使用中文。
- **IME 事务绝对隔离**：自动配对/选区包裹/跳过闭合符仅允许在 `replace_text_in_range` 满足 `!doc.is_composing() && range_utf16.is_none() && new_text.chars().count() == 1` 时触发，绝不介入 `replace_and_mark_text_in_range`。
- **单行输入框隔离**：`SimpleTextInput` 仅在显式开启 `allow_newlines = true`（仅表格单元格 `table_cell_input`）时响应 `Shift+Enter` 换行，查找框/重命名框/过滤框行为保持不变。
- **跨平台无头编译门禁**：`zeroview-core`、`zeroview-workspace`、`zeroview-export` 必须在 `x86_64-unknown-linux-gnu` 与 `x86_64-pc-windows-msvc` 下保持 `0 errors`；全工作区 `cargo test --workspace` 全绿、`cargo clippy --workspace --all-targets` 零错误且修改文件不引入新 warning。
- **快速构建缓存**：在隔离 worktree 中运行 cargo 命令时，使用 `CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target` 复用主仓预热缓存。

---

## 文件职责总览

| 文件路径 | 操作 | 职责 |
| :--- | :--- | :--- |
| `crates/zeroview-core/src/smart_edit.rs` | 新增 | 无头智能输入引擎：自动配对、选区包裹、闭合跳过、成对退格、围栏闭合、代码缩进、多行 Tab/Shift+Tab、`Shift+Enter`、列表/引用逐级反缩进、隐藏前缀光标避让、纯文本剥离 |
| `crates/zeroview-core/src/document.rs` | 修改 | 暴露 `pub(crate) replace_range_with_selection`，将 `backspace`/`smart_enter` 委派至 `smart_edit` 实现 |
| `crates/zeroview-core/src/html.rs` | 修改 | 扩充常用排版命名实体解码，跳过 `<noscript>`/`<template>`/`<svg>` 子树 |
| `crates/zeroview-core/src/html_to_md.rs` | 新增 | 语义化 HTML→Markdown 转换器、IDE 纯代码剪贴板启发式识别、`detect_paste_url` 与 `try_paste_url_on_selection` |
| `crates/zeroview-core/src/lib.rs` | 修改 | 导出 `smart_edit`、`html_to_md` 公共 API 并补充核心单元测试 |
| `crates/zeroview-export/src/html.rs` | 修改 | 静态 `OnceLock` 缓存 `SyntaxSet`/`ThemeSet`，拆出 `markdown_to_html_fragment` |
| `crates/zeroview-export/src/lib.rs` | 修改 | 导出 `markdown_to_html_fragment` 并新增片段导出单测 |
| `crates/zeroview-app/src/actions.rs` | 修改 | 新增 `InsertSoftBreak`、`PasteAsPlainText`、`CopyAsPlainText`、`CopyAsHtml` 及快捷键与 macOS 原生菜单 |
| `crates/zeroview-app/src/text_input.rs` | 修改 | `SimpleTextInput` 新增 opt-in `allow_newlines` 与多 `WrappedLine` 光标/选区/点击命中/IME 位置遍历 |
| `crates/zeroview-app/src/html_render.rs` | 修改 | `render_inline_markup_text` 支持按反引号外 `<br>` 拆分为垂直多行渲染表格单元格 |
| `crates/zeroview-app/src/editor_view.rs` | 修改 | 接线自动配对、多行缩进、`Shift+Enter`、隐藏前缀避让、表格 `<br>` 往返、智能粘贴/复制、画布右键上下文捕获、动态打字机居中、恒定空行与标题左外挂 `H1–H6` 徽标 |
| `crates/zeroview-app/src/app_state.rs` | 修改 | `ActivePopover::EditorContext`、解除 `dispatch_editor_action` 平台限制、开启打字机模式立即居中 |
| `crates/zeroview-app/src/panels.rs` | 修改 | 渲染画布右键菜单、解除 `editor_menu_entry` 平台限制、非 macOS 顶栏编辑菜单同步 |
| `README.md` | 修改 | 补充新快捷键与写作特性说明 |

---

### Task 1: `zeroview-core` 无头智能输入引擎（`smart_edit.rs` + `document.rs`）

**Files:**
- Create: `crates/zeroview-core/src/smart_edit.rs`
- Modify: `crates/zeroview-core/src/document.rs:1256-1288, 1580-1658`
- Modify: `crates/zeroview-core/src/lib.rs:1-46`（导出模块与符号）及测试区

**Interfaces:**
- Consumes: `Document`, `Selection`, `BlockKind`, `ViewMode`, `CoalesceKind`, `outline::strip_inline_markdown`
- Produces:
  - `Document::try_smart_type_char(&mut self, ch: char) -> bool`
  - `Document::smart_soft_break(&mut self)`
  - `Document::indent_selection(&mut self)`
  - `Document::outdent_selection(&mut self)`
  - `Document::smart_home_offset(&self) -> usize`
  - `Document::smart_move_left_offset(&self, extend: bool) -> usize`
  - `Document::smart_move_right_offset(&self, extend: bool) -> usize`
  - `Document::smart_delete_to_line_start(&mut self)`
  - `pub fn visible_line_content_start(doc: &Document, line_idx: usize) -> usize`
  - `pub fn strip_markdown_to_plain_text(md: &str) -> String`
  - 改进后的 `Document::backspace(&mut self)`（成对退格 + 嵌套列表/任务列表/多级引用逐级反缩进）与 `Document::smart_enter(&mut self)`（围栏自动闭合 + 代码块缩进继承 + 嵌套列表/多级引用逐级退出与 `> > ` 修复）

- [ ] **Step 1: 在 `crates/zeroview-core/src/lib.rs` 先编写失败的单元测试**

在 `crates/zeroview-core/src/lib.rs` 测试模块末尾追加覆盖所有智能输入规则的单元测试：

```rust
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
    let plain = strip_markdown_to_plain_text("## **标题**\n- [x] 看 [文档](https://a.test)\n> `code`");
    assert_eq!(plain, "标题\n看 文档\ncode");
}
```

- [ ] **Step 2: 运行测试验证编译失败（确认 TDD 红灯）**

Run: `CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-core smart_`
Expected: FAIL，提示 `try_smart_type_char` / `smart_soft_break` / `visible_line_content_start` 等尚未定义。

- [ ] **Step 3: 创建 `crates/zeroview-core/src/smart_edit.rs` 并接入 `document.rs` 与 `lib.rs`**

1. 在 `crates/zeroview-core/src/document.rs`：
   - 将 `fn replace_range_with_selection` 改为 `pub(crate) fn replace_range_with_selection`（`L1649`）。
   - 在 `Document::backspace`（`L1256-1288`）中：
     - 选区非空直接删除；
     - 折叠选区时先尝试 `if self.try_smart_backspace_pair() { return; }`；
     - 在 `ViewMode::LivePreview` 下若光标位于隐藏前缀末端，调用 `if self.try_smart_backspace_prefix() { return; }`（处理任务列表剥 `[ ] `、缩进列表降级、多级引用降层、顶层列表/单级引用/标题清空前缀）；
     - 否则常规删除前一字素簇。
   - 将 `Document::smart_enter`（`L1582-1646`）主体委派到 `smart_edit::smart_enter_impl(self)`。
2. 创建 `crates/zeroview-core/src/smart_edit.rs`，实现完整逻辑：
   - `matching_pair(ch: char, in_code_block: bool) -> Option<(char, char)>` 与 `is_closing_char(ch: char, in_code_block: bool) -> bool`；
   - `is_opening_boundary(prev: Option<char>) -> bool`（行首 `None`、空白、`(`、`[`、`{`、`<`、`>`、中文左括号/引号 `（` `【` `《` `“`）；
   - `is_auto_pair_right_ok(next: Option<char>) -> bool`（行尾 `None`、空白或闭合标点 `) ] } , . ; : ! ? ， 。 、 ； ： ） 】 》`）；
   - `has_odd_leading_backslashes(line_prefix: &str) -> bool`；
   - `Document::try_smart_type_char(&mut self, ch: char) -> bool`（严格执行代码块收窄 → 选区包裹 → 空标记双符号升级判断 → 闭合符跳过 → 自动配对）；
   - `pub(crate) fn try_smart_backspace_pair(&mut self) -> bool` 与 `pub(crate) fn try_smart_backspace_prefix(&mut self) -> bool`；
   - `pub(crate) fn smart_enter_impl(doc: &mut Document)`：
     - 检测 `try_parse_opening_fence(line_text)`（```` ```lang ```` / `~~~lang` / `$$`，支持 0–3 空格前导缩进）+ 向前扫描最多 64 行 `has_unmatched_closing_fence`，自动插入闭合围栏并将光标置中；
     - `BlockKind::CodeBlock` 内容行提取前导空白（截断到光标列）并插入 `\n{ws}`；
     - `BlockKind::ListItem` 空项且有缩进（前导空格 `>= 2` 或 `\t`）时减一级缩进，否则清空退出；非空项续行保持原始前导空白字符串（修复奇空格截断问题）与列表标记递增；
     - `BlockKind::Blockquote` 空项按 `depth > 1` 减一层 `> `，`depth == 1` 清空退出；非空项使用 `"> ".repeat(depth as usize)` 修复原 `>> ` 缺陷。
   - `Document::smart_soft_break(&mut self)`（段落 `"  \n"`、列表对齐空格续行、引用 `"> ".repeat(depth)`、代码块继承缩进）；
   - `Document::indent_selection(&mut self)` 与 `Document::outdent_selection(&mut self)`（跨行选区整体缩进/反缩进，单次 `replace_range_with_selection` 保持撤销原子性，所有光标/锚点精确钳位 `>= line_start`）；
   - `visible_line_content_start`、`smart_home_offset`、`smart_move_left_offset`、`smart_move_right_offset`、`smart_delete_to_line_start`；
   - `strip_markdown_to_plain_text(md: &str) -> String`（去除围栏行、标题 `# `、引用 `> `、列表/任务前缀，再对每行正文调 `crate::outline::strip_inline_markdown`）。
3. 在 `crates/zeroview-core/src/lib.rs` 添加 `pub mod smart_edit;` 并导出 `pub use smart_edit::{strip_markdown_to_plain_text, visible_line_content_start};`。

- [ ] **Step 4: 运行单元测试与跨平台编译校验**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-core
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo clippy -p zeroview-core --all-targets
```
Expected: 全部测试通过（0 failed），`smart_edit.rs` 0 warnings。

- [ ] **Step 5: 提交 Task 1**

```bash
git add crates/zeroview-core/src/smart_edit.rs crates/zeroview-core/src/document.rs crates/zeroview-core/src/lib.rs
git commit -m "feat(core): 新增无头智能输入引擎支持自动配对、围栏闭合、多行缩进与前缀避让"
```

---

### Task 2: 无头 HTML→Markdown 富文本转换、选字贴 URL 成链与缓存版 HTML 片段导出

**Files:**
- Modify: `crates/zeroview-core/src/html.rs:395-530`
- Create: `crates/zeroview-core/src/html_to_md.rs`
- Modify: `crates/zeroview-core/src/lib.rs`（导出与单元测试）
- Modify: `crates/zeroview-export/src/html.rs:1-75`
- Modify: `crates/zeroview-export/src/lib.rs:1-57`

**Interfaces:**
- Consumes: `zeroview_core::html::{HtmlNode, parse_html_nodes}`, `Document::replace_range_with_selection`
- Produces:
  - `zeroview_core::html_to_md::html_to_markdown(html: &str) -> String`
  - `zeroview_core::html_to_md::html_to_markdown_if_rich(html: &str) -> Option<String>`
  - `zeroview_core::html_to_md::is_semantic_rich_html(nodes: &[HtmlNode]) -> bool`
  - `zeroview_core::html_to_md::detect_paste_url(raw: &str) -> Option<&str>`
  - `Document::try_paste_url_on_selection(&mut self, raw: &str) -> bool`
  - `zeroview_export::markdown_to_html_fragment(markdown: &str, syntax_theme_name: &str) -> String`

- [ ] **Step 1: 在 `zeroview-core/src/lib.rs` 与 `zeroview-export/src/lib.rs` 编写失败的单元测试**

在 `crates/zeroview-core/src/lib.rs` 测试模块追加：

```rust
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
    assert!(md.contains("[链接](https://example.com/a%281%29)") || md.contains("[链接](https://example.com/a\\(1\\))"));
    assert!(md.contains("![示例图](pic.png)"));
    assert!(md.contains("- [x] 已完成"));
    assert!(md.contains("  - 子项"));
    assert!(md.contains("```rust\nfn main() {\n    println!(\"hi\");\n}\n```"));
    assert!(md.contains("| 列A | 列B |"));
    assert!(md.contains("a\\|b"));
    assert!(md.contains("第1行<br>第2行"));
    assert!(!md.contains("不要出现"));
    assert!(!md.contains("Ignored"));
}

#[test]
fn ide_plain_code_html_falls_back_to_none_and_url_paste_wraps_selection() {
    // 典型 VS Code / 终端带颜色 span 的纯代码 HTML，不含语义标签，应退回纯文本
    let ide_html = r#"<meta charset='utf-8'><div style="color:#d4d4d4;font-family:Menlo, monospace;"><div><span style="color:#569cd6;">let</span> x = 1;</div></div>"#;
    assert_eq!(html_to_markdown_if_rich(ide_html), None);

    // 选字贴 URL 成链
    assert_eq!(detect_paste_url("  https://rust-lang.org/docs  "), Some("https://rust-lang.org/docs"));
    assert_eq!(detect_paste_url("not a url"), None);
    assert_eq!(detect_paste_url("https://a.com\nhttps://b.com"), None);

    let mut doc = Document::new(1, "访问 官网 获取更多", None);
    let start = doc.buffer.text().find("官网").unwrap();
    doc.selection = Selection { anchor: start, head: start + "官网".len() };
    assert!(doc.try_paste_url_on_selection("https://zeroview.dev"));
    assert_eq!(doc.buffer.text(), "访问 [官网](https://zeroview.dev) 获取更多");

    // 代码块内不触发 URL 成链
    let mut code = Document::new(2, "```txt\n官网\n```", None);
    let s = code.buffer.text().find("官网").unwrap();
    code.selection = Selection { anchor: s, head: s + "官网".len() };
    assert!(!code.try_paste_url_on_selection("https://zeroview.dev"));
}
```

在 `crates/zeroview-export/src/lib.rs` 测试模块追加：

```rust
#[test]
fn html_fragment_omits_document_shell_and_renders_markdown() {
    let frag = markdown_to_html_fragment("# 标题\n\n**加粗** 与 `code`\n\n```rust\nlet x = 1;\n```", "InspiredGitHub");
    assert!(!frag.contains("<!DOCTYPE"));
    assert!(!frag.contains("<html"));
    assert!(!frag.contains("<body"));
    assert!(frag.contains("<h1>标题</h1>"));
    assert!(frag.contains("<strong>加粗</strong>"));
    assert!(frag.contains("zv-code-block"));
}
```

- [ ] **Step 2: 运行测试验证编译失败（TDD 红灯）**

Run: `CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-core -p zeroview-export html_`
Expected: FAIL，提示 `html_to_markdown_if_rich` / `markdown_to_html_fragment` 尚未定义。

- [ ] **Step 3: 增强 `html.rs`、实现 `html_to_md.rs` 并拆分 `zeroview-export/src/html.rs`**

1. `crates/zeroview-core/src/html.rs`：
   - 在 `decode_single_entity` 补充 `&lsquo;`、`&rsquo;`、`&ldquo;`、`&rdquo;`、`&bull;`、`&middot;`、`&trade;`、`&ensp;`、`&emsp;`、`&thinsp;`；
   - 在 `parse_html_nodes` 中与 `script`/`style` 同样跳过 `noscript`、`template`、`svg` 子树文本（注意不要影响现有 `html.rs` 单测，SVG 若作为块级 `<svg>` 独立块不会被 `html_render` 解析文字，但为保险起见确认现有单测是否有测 `<svg>` — 若有则改为在 `html_to_md.rs` 转换器中显式忽略 `svg`/`noscript`/`template` 节点，零副作用！）。
2. 创建 `crates/zeroview-core/src/html_to_md.rs`：
   - 实现 `is_semantic_rich_html(nodes: &[HtmlNode]) -> bool`（检查是否存在语义标签，或非 `monospace` 容器中的明确 `font-weight: bold/600..900`/`font-style: italic` 内联样式；扁平 IDE 代码着色返回 `false`）；
   - 实现 `html_to_markdown(html: &str) -> String` 与 `html_to_markdown_if_rich(html: &str) -> Option<String>`：
     - 定位 `<body>`（若存在则仅转换 `body` 子节点，跳过 `head`/`title`/`meta`/`link`/`script`/`style`/`noscript`/`template`/`svg`）；
     - 完整转换 `h1`..`h6`、`p`/`div`/`section`/`article`、`strong`/`b`、`em`/`i`、`del`/`s`/`strike`、`mark`、`code`（动态反引号计数）、`pre`（保留空白 + 提取 `language-`/`lang-`/`data-language` + 动态围栏长度）、`blockquote`、`ul`/`ol`/`li`（多层缩进 + `<input type="checkbox">`）、`table`（支持 `thead`/`tbody`/`tfoot` + `<br>` + `|` 转义）、`a[href]`（过滤 `javascript:` 并转义 URL 中的 `(` `)`）、`img[src]`（跳过空 `src` 和 1×1 追踪像素）、`br`、`hr`；
     - 输出尾部规范化压缩连续空行至最多 1 个空行并 `trim`。
   - 实现 `detect_paste_url(raw: &str) -> Option<&str>` 与 `Document::try_paste_url_on_selection(&mut self, raw: &str) -> bool`（跳过代码块、多行选区、以及选区本身已为 `[...](...)` 的情况）。
3. 在 `crates/zeroview-core/src/lib.rs` 导出 `pub mod html_to_md;` 及 `pub use html_to_md::{detect_paste_url, html_to_markdown, html_to_markdown_if_rich, is_semantic_rich_html};`。
4. 在 `crates/zeroview-export/src/html.rs`：
   - 新增静态缓存 `static SYNTAX_SET: OnceLock<SyntaxSet>` 与 `static THEME_SET: OnceLock<ThemeSet>`；
   - 实现 `pub fn markdown_to_html_fragment(markdown: &str, syntax_theme_name: &str) -> String`；
   - `export_html_string` 复用 `markdown_to_html_fragment(markdown, &theme.colors.syntax_theme)`；
   - 在 `crates/zeroview-export/src/lib.rs` 导出 `markdown_to_html_fragment`。

- [ ] **Step 4: 运行单元测试、clippy 与跨平台无头检查**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-core -p zeroview-export
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo clippy -p zeroview-core -p zeroview-export --all-targets
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo check -p zeroview-core -p zeroview-export --target x86_64-unknown-linux-gnu
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo check -p zeroview-core -p zeroview-export --target x86_64-pc-windows-msvc
```
Expected: 全部测试通过，clippy 0 errors，Linux/Windows 交叉编译 0 errors。

- [ ] **Step 5: 提交 Task 2**

```bash
git add crates/zeroview-core/src/html.rs crates/zeroview-core/src/html_to_md.rs crates/zeroview-core/src/lib.rs crates/zeroview-export/src/html.rs crates/zeroview-export/src/lib.rs
git commit -m "feat(core,export): 新增 HTML 转 Markdown、选字贴 URL 成链与缓存版 HTML 片段导出"
```

---

### Task 3: 新增写作/剪贴板 Action 与表格单元格 `<br>` 多行编辑展示

**Files:**
- Modify: `crates/zeroview-app/src/actions.rs`（新增 Action、键绑定与 macOS 原生菜单）
- Modify: `crates/zeroview-app/src/text_input.rs:100-175, 250-290, 580-630, 1020-1180`
- Modify: `crates/zeroview-app/src/html_render.rs:26-160`
- Modify: `crates/zeroview-app/src/editor_view.rs:1035-1060, 1265-1360`

**Interfaces:**
- Consumes: 现有 `SimpleTextInput`、`render_inline_markup_text`、`TableModel`
- Produces:
  - `actions::{InsertSoftBreak, PasteAsPlainText, CopyAsPlainText, CopyAsHtml}`
  - `SimpleTextInput::set_allow_newlines(&mut self, allow: bool)`（仅 `table_cell_input` 启用）
  - `html_render::split_table_cell_br_lines(raw: &str) -> Vec<&str>`
  - `editor_view::{table_cell_markdown_to_edit_text, table_cell_edit_text_to_markdown}`

- [ ] **Step 1: 在 `html_render.rs` 与 `editor_view.rs` 编写失败的单元测试**

在 `crates/zeroview-app/src/html_render.rs` 底部添加 `#[cfg(test)] mod tests`：

```rust
#[cfg(test)]
mod tests {
    use super::split_table_cell_br_lines;

    #[test]
    fn split_table_cell_br_lines_splits_case_insensitively_and_preserves_inline_code() {
        assert_eq!(
            split_table_cell_br_lines("第一行<br>第二行<BR />第三行<br/>第四行"),
            vec!["第一行", "第二行", "第三行", "第四行"]
        );
        assert_eq!(
            split_table_cell_br_lines("代码 `<br>` 不拆<br>下一行"),
            vec!["代码 `<br>` 不拆", "下一行"]
        );
        assert_eq!(split_table_cell_br_lines("单行文本"), vec!["单行文本"]);
    }
}
```

在 `crates/zeroview-app/src/editor_view.rs` 测试区添加：

```rust
#[test]
fn table_cell_br_newline_roundtrip_preserves_code_and_pipes() {
    let md = "第一行<br>a\\|b<br />`c<br>d`";
    let edit = table_cell_markdown_to_edit_text(md);
    assert_eq!(edit, "第一行\na|b\n`c<br>d`");
    let back = table_cell_edit_text_to_markdown(&edit);
    assert_eq!(back, "第一行<br>a\\|b<br>`c<br>d`");
}
```

- [ ] **Step 2: 运行测试确认失败（TDD 红灯）**

Run: `CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-app table_cell_`
Expected: FAIL，提示 `split_table_cell_br_lines` / `table_cell_markdown_to_edit_text` 尚未定义。

- [ ] **Step 3: 实现 Action、多行 `SimpleTextInput` 与表格 `<br>` 编辑/展示**

1. `crates/zeroview-app/src/actions.rs`：
   - 在 `actions!(zeroview, [...])` 新增 `InsertSoftBreak`、`PasteAsPlainText`、`CopyAsPlainText`、`CopyAsHtml`；
   - 在 `bind_keys` 的 `"Editor"` 上下文新增：
     - `KeyBinding::new("shift-enter", InsertSoftBreak, Some("Editor"))`
     - `#[cfg(target_os = "macos")] KeyBinding::new("cmd-shift-v", PasteAsPlainText, Some("Editor"))`
     - `#[cfg(not(target_os = "macos"))] KeyBinding::new("ctrl-shift-v", PasteAsPlainText, Some("Editor"))`
   - 在 macOS `build_app_menus` 的「编辑」子菜单中，在「复制」下方追加「复制为纯文本」（`CopyAsPlainText`）、「复制为 HTML」（`CopyAsHtml`），在「粘贴」下方追加「粘贴为纯文本」（`PasteAsPlainText`）。
2. `crates/zeroview-app/src/text_input.rs`：
   - 新增内部 Action `InputInsertNewline`（仅绑定在 `"MultilineInput"` 上下文的 `"shift-enter"`，**不污染 `"SimpleInput"` 与 `"NavInput"`**！）；
   - `SimpleTextInput` 新增 `allow_newlines: bool`（默认 `false`）及 `pub fn set_allow_newlines(&mut self, allow: bool)`；当 `allow_newlines` 为真时，`key_context` 为 `"SimpleInput MultilineInput"`（空格分隔 GPUI 多上下文，或按现有模式在 `on_action` 响应 `InputInsertNewline` 仅在 `self.allow_newlines` 为真时调用 `insert_text("\n", cx)`）；
   - 在 `SimpleTextInput::paste` 中，若 `self.allow_newlines` 为真则将 `\r\n`/`\r` 规范为 `\n` 保留换行，否则维持原 `.replace(['\r', '\n'], " ")`；
   - 在 `SimpleInputElement` 的 `prepaint`、`paint` 与 `SimpleTextInput::index_for_mouse_position` / `bounds_for_range` 中，增加多 `WrappedLine` 累积字节偏移与累积 Y 偏移辅助函数 `wrapped_position_for_index(wrapped: &[WrappedLine], text: &str, idx: usize, line_height: Pixels) -> Point<Pixels>` 与 `wrapped_index_for_position(...)`，彻底替换 `wrapped.first()` 假设，确保含 `\n` 的多行单元格里光标、拖选、点击与 IME 候选框位置 100% 准确。
3. `crates/zeroview-app/src/html_render.rs`：
   - 实现 `pub(crate) fn split_table_cell_br_lines(raw: &str) -> Vec<&str>`（扫描反引号跨度，跳过行内代码内部，匹配大小写不敏感 `<br>` / `<br/>` / `<br />`）；
   - 在 `render_inline_markup_text` 中调用 `split_table_cell_br_lines(raw)`：当切片数 `> 1` 时返回 `div().w_full().min_w_0().flex().flex_col().gap(px(2.0)).children(...)` 逐行调用单行渲染子函数（给每行唯一 `id_base` 避免 `InteractiveText` ID 碰撞）；单行时直走原路径零开销。
4. `crates/zeroview-app/src/editor_view.rs`：
   - 初始化 `table_cell_input` 时开启 `i.set_allow_newlines(true)`；
   - 实现 `pub(crate) fn table_cell_markdown_to_edit_text(md: &str) -> String` 与 `pub(crate) fn table_cell_edit_text_to_markdown(edit: &str) -> String`；
   - 在 `focus_table_cell`、`advance_table_cell_row` 中用 `table_cell_markdown_to_edit_text`，在 `commit_active_table_cell` 中用 `table_cell_edit_text_to_markdown`。

- [ ] **Step 4: 运行 `zeroview-app` 测试与 clippy**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-app
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo clippy -p zeroview-app --all-targets
```
Expected: 全部测试通过（0 failed），clippy 0 errors。

- [ ] **Step 5: 提交 Task 3**

```bash
git add crates/zeroview-app/src/actions.rs crates/zeroview-app/src/text_input.rs crates/zeroview-app/src/html_render.rs crates/zeroview-app/src/editor_view.rs
git commit -m "feat(app): 新增写作剪贴板动作并支持表格单元格 Shift+Enter 多行编辑与展示"
```

---

### Task 4: 编辑器智能输入接线（自动配对、多行缩进、`Shift+Enter`、隐藏前缀光标避让）

**Files:**
- Modify: `crates/zeroview-app/src/editor_view.rs:2195-2475, 5730-5765, 6585-6605`

**Interfaces:**
- Consumes: Task 1 的 `Document::{try_smart_type_char, smart_soft_break, indent_selection, outdent_selection, smart_home_offset, smart_move_left_offset, smart_move_right_offset, smart_delete_to_line_start}`；Task 3 的 `actions::InsertSoftBreak`
- Produces: 编辑器完整键盘智能输入闭环

- [ ] **Step 1: 在 `editor_view.rs` 编写针对 IME 守卫条件的单元测试（先红后绿）**

在 `crates/zeroview-app/src/editor_view.rs` 单元测试区新增：

```rust
#[test]
fn smart_type_guard_blocks_composing_and_explicit_utf16_ranges() {
    assert_eq!(should_trigger_smart_type(false, true, "("), Some('('));
    assert_eq!(should_trigger_smart_type(true, true, "("), None); // IME 组合态禁止
    assert_eq!(should_trigger_smart_type(false, false, "("), None); // 显式 range_utf16 替换禁止
    assert_eq!(should_trigger_smart_type(false, true, "ab"), None); // 多字符粘贴/上屏禁止
    assert_eq!(should_trigger_smart_type(false, true, ""), None);
}
```

- [ ] **Step 2: 运行测试确认失败（TDD 红灯）**

Run: `CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-app smart_type_guard_`
Expected: FAIL，提示 `should_trigger_smart_type` 未定义。

- [ ] **Step 3: 接线 `editor_view.rs` 的输入与导航处理**

1. 定义纯守卫辅助函数：
   ```rust
   /// 仅在非 IME 组合态、未显式指定替换范围且输入为单个 Unicode 字符时允许触发自动配对。
   fn should_trigger_smart_type(
       is_composing: bool,
       range_utf16_is_none: bool,
       new_text: &str,
   ) -> Option<char> {
       if is_composing || !range_utf16_is_none {
           return None;
       }
       let mut chars = new_text.chars();
       let ch = chars.next()?;
       if chars.next().is_some() {
           return None;
       }
       Some(ch)
   }
   ```
2. 在 `EntityInputHandler::replace_text_in_range`（`L5734-5757`）：
   - 在 `!self.doc.is_composing()` 分支中，若 `let Some(ch) = should_trigger_smart_type(false, range_utf16.is_none(), new_text)` 且 `self.doc.try_smart_type_char(ch)` 返回 `true`，则直接走 `self.emit_changed(cx); return;`（同时清理可能残留的 `active_table_cell` 逻辑按既有规则一致）；否则回退既有 `self.doc.insert_text(new_text)`。
   - **严禁改动 `replace_and_mark_text_in_range`**。
3. 在 `editor_view.rs` 新增 `on_soft_break(&mut self, _: &InsertSoftBreak, _: &mut Window, cx: &mut Context<Self>)`：提交 IME 后调用 `self.doc.smart_soft_break()` + `self.emit_changed(cx)`，并在 `render()` 绑定 `.on_action(cx.listener(Self::on_soft_break))`。
4. 升级 `on_tab` 与 `on_shift_tab`：表格单元格激活时继续走 `move_table_cell_tab`；正文区统一调用 `self.doc.indent_selection()` / `self.doc.outdent_selection()` + `self.emit_changed(cx)`（同步清理 `desired_x`）。
5. 升级 `on_home` / `on_select_home`（调 `self.doc.smart_home_offset()`）、`on_left` / `on_select_left`（调 `self.doc.smart_move_left_offset(extend)`）、`on_right` / `on_select_right`（调 `self.doc.smart_move_right_offset(extend)`）、`on_delete_to_line_start`（调 `self.doc.smart_delete_to_line_start()`）。

- [ ] **Step 4: 运行全工作区测试与 clippy**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test --workspace
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo clippy --workspace --all-targets
```
Expected: 全绿，clippy 0 errors。

- [ ] **Step 5: 提交 Task 4**

```bash
git add crates/zeroview-app/src/editor_view.rs
git commit -m "feat(editor): 接入自动配对、Shift+Enter、多行缩进与隐藏前缀光标避让"
```

---

### Task 5: 智能剪贴板接线（HTML→Markdown 富文本粘贴、URL 成链与纯文本/HTML 复制）

**Files:**
- Modify: `crates/zeroview-app/src/editor_view.rs:2475-2565, 6590-6605`
- Modify: `crates/zeroview-app/src/panels.rs`（非 macOS 顶栏编辑菜单同步新增 3 项）

**Interfaces:**
- Consumes: Task 1 `strip_markdown_to_plain_text`；Task 2 `html_to_markdown_if_rich`、`Document::try_paste_url_on_selection`、`zeroview_export::markdown_to_html_fragment`；Task 3 `actions::{PasteAsPlainText, CopyAsPlainText, CopyAsHtml}`
- Produces: `MarkdownEditor::{on_paste, on_paste_plain, on_copy_plain, on_copy_html}` 完整全平台剪贴板闭环

- [ ] **Step 1: 在 `editor_view.rs` 编写粘贴路由决策纯函数与失败单测**

新增纯路由函数 `resolve_smart_paste_text(in_code_block: bool, plain: Option<&str>, html: Option<&str>) -> Option<String>` 并在测试区先写红灯单测：

```rust
#[test]
fn smart_paste_router_respects_code_block_rich_html_and_plain_fallback() {
    let rich = "<p>Hello <strong>World</strong></p>";
    let ide = "<div style=\"font-family:monospace\"><span>let x = 1;</span></div>";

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
    // 无 HTML -> 直接贴纯文本
    assert_eq!(
        resolve_smart_paste_text(false, Some("纯文本"), None).as_deref(),
        Some("纯文本")
    );
}
```

- [ ] **Step 2: 运行测试确认失败（TDD 红灯）**

Run: `CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-app smart_paste_router_`
Expected: FAIL，提示 `resolve_smart_paste_text` 未定义。

- [ ] **Step 3: 实现共享 `arboard` 句柄与 4 个剪贴板处理器 + 非 macOS 编辑菜单**

1. 在 `crates/zeroview-app/src/editor_view.rs` 中新增进程级可复用剪贴板访问辅助（`static SHARED_CLIPBOARD: OnceLock<Mutex<Option<arboard::Clipboard>>>`）：
   - `with_system_clipboard<R>(f: impl FnOnce(&mut arboard::Clipboard) -> R) -> Option<R>`：按需懒初始化 `arboard::Clipboard::new().ok()` 并在出错时安全降级返回 `None`，兼顾 Linux X11/Wayland 富文本所有权保持与句柄复用。
2. 实现 `resolve_smart_paste_text`：若 `!in_code_block`，先用 `html.and_then(zeroview_core::html_to_markdown_if_rich)`，非空即返回；否则回退 `plain.map(ToOwned::to_owned)`。
3. 升级 `on_paste`（`⌘V` / `Ctrl+V`）：
   - 提交未完成 IME；
   - 优先检查 GPUI `cx.read_from_clipboard()`：
     - 若存在 `ClipboardEntry::Image` 且 `item.text()` 为空 → 沿用既有异步 PNG 落盘逻辑；
     - 提取 `plain = item.text().or_else(|| with_system_clipboard(|cb| cb.get_text().ok()).flatten())`；
   - 判断 `in_code_block = matches!(self.doc.active_block_index().and_then(|ix| self.doc.blocks.get(ix)), Some(b) if matches!(b.kind, BlockKind::CodeBlock { .. }))`；
   - 若 `!in_code_block`，且 `plain` 存在并命中 `self.doc.try_paste_url_on_selection(plain)` → `self.emit_changed(cx); return;`；
   - 若 `!in_code_block`，通过 `with_system_clipboard(|cb| cb.get().html().ok()).flatten()` 读取 HTML；
   - 调用 `resolve_smart_paste_text(in_code_block, plain.as_deref(), html.as_deref())`：命中则 `self.doc.insert_text(&text); self.emit_changed(cx); return;`；
   - 否则沿用既有 `arboard::get_image()` 截图粘贴兜底。
4. 新增 `on_paste_plain`（`PasteAsPlainText`）：读取纯文本（GPUI 优先，`arboard::get_text` 兜底），不做任何 HTML 转换与 URL 成链直接 `insert_text`。
5. 新增 `on_copy_plain`（`CopyAsPlainText`）：取 `doc.selected_text()`（为空直接返回），调用 `zeroview_core::strip_markdown_to_plain_text` 写入 GPUI 剪贴板并弹轻 Toast `"已复制为纯文本"`。
6. 新增 `on_copy_html`（`CopyAsHtml`）：取 `doc.selected_text()`（为空直接返回），调用 `zeroview_export::markdown_to_html_fragment(&selected, &self.theme.colors.syntax_theme)` 与 `strip_markdown_to_plain_text(&selected)`，通过 `with_system_clipboard(|cb| cb.set_html(&fragment, Some(&plain)))` 写入原生 HTML 剪贴板；若 `arboard` 写入失败则降级 `cx.write_to_clipboard(ClipboardItem::new_string(fragment))` 并弹中文 Toast 提示。
7. 在 `editor_view.rs::render()` 绑定 `.on_action(cx.listener(Self::on_paste_plain))`、`.on_action(cx.listener(Self::on_copy_plain))`、`.on_action(cx.listener(Self::on_copy_html))`。
8. 在 `crates/zeroview-app/src/panels.rs` 的非 macOS 顶栏「编辑」菜单（`render_top_menu_popover`）同步加入「复制为纯文本」「复制为 HTML」「粘贴为纯文本」。

- [ ] **Step 4: 运行测试与 clippy**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test --workspace
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo clippy --workspace --all-targets
```
Expected: 全部测试通过，clippy 0 errors。

- [ ] **Step 5: 提交 Task 5**

```bash
git add crates/zeroview-app/src/editor_view.rs crates/zeroview-app/src/panels.rs
git commit -m "feat(app): 实现 HTML 转 Markdown 智能粘贴、选字贴 URL 与纯文本/HTML 复制"
```

---

### Task 6: 编辑器画布右键上下文菜单（上下文捕获、表格/链接专属操作与全平台统一弹窗）

**Files:**
- Modify: `crates/zeroview-app/src/editor_view.rs`（`EditorContextMenuRequest`、`EditorEvent::OpenContextMenu`、右键监听与表格/链接公开操作）
- Modify: `crates/zeroview-app/src/app_state.rs`（`ActivePopover::EditorContext`、事件监听、移除 `dispatch_editor_action` 的 `cfg` 限制）
- Modify: `crates/zeroview-app/src/panels.rs`（移除 `editor_menu_entry` 的 `cfg` 限制、渲染画布右键菜单与单测）

**Interfaces:**
- Consumes: Task 3 & Task 5 的全部剪贴板/格式/插入 Action；`ZeroViewApp::active_popover` 与 `popup_menu_box` 基础设施
- Produces:
  - `editor_view::{EditorContextMenuRequest, EditorEvent::OpenContextMenu}`
  - `MarkdownEditor::{table_insert_row_relative, table_delete_row_at, table_insert_col_relative, table_delete_col_at, open_context_link}`
  - `panels::EditorContextMenuSections`（纯逻辑分组判定，供 UI 渲染与单测共享）

- [ ] **Step 1: 在 `panels.rs` 编写右键菜单上下文分区判定失败单测**

在 `crates/zeroview-app/src/panels.rs` 测试模块新增：

```rust
#[test]
fn editor_context_menu_sections_adapt_to_link_table_code_and_selection() {
    let normal = EditorContextMenuSections::from_flags(false, false, false, false, 0, false);
    assert!(!normal.show_link_section);
    assert!(!normal.show_table_section);
    assert!(normal.show_format_section);
    assert!(normal.show_block_section);
    assert!(!normal.can_copy_or_cut);

    let in_code = EditorContextMenuSections::from_flags(true, true, false, false, 0, false);
    assert!(!in_code.show_format_section);
    assert!(in_code.show_block_section);
    assert!(in_code.can_copy_or_cut);

    let table_header = EditorContextMenuSections::from_flags(false, false, false, true, 1, true);
    assert!(table_header.show_table_section);
    assert!(!table_header.can_delete_table_row);
    assert!(!table_header.can_delete_table_col);
    assert!(!table_header.show_format_section);

    let table_body = EditorContextMenuSections::from_flags(true, false, true, true, 3, false);
    assert!(table_body.show_link_section);
    assert!(table_body.show_table_section);
    assert!(table_body.can_delete_table_row);
    assert!(table_body.can_delete_table_col);
}
```

- [ ] **Step 2: 运行测试确认失败（TDD 红灯）**

Run: `CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-app editor_context_menu_sections_`
Expected: FAIL，提示 `EditorContextMenuSections` 未定义。

- [ ] **Step 3: 实现上下文捕获、表格操作方法与全平台右键菜单渲染**

1. `crates/zeroview-app/src/editor_view.rs`：
   - 定义 `pub struct EditorContextMenuRequest`（字段：`position: Point<Pixels>`、`has_selection: bool`、`in_code_block: bool`、`link_url: Option<String>`、`table_cell: Option<ActiveTableCell>`、`table_col_count: usize`、`heading_level: Option<u8>`、`in_blockquote: bool`、`in_list: bool`）；
   - 在 `EditorEvent` 新增 `OpenContextMenu(EditorContextMenuRequest)`；
   - 在 `editor-root` 绑定 `.on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_click))`，在表格表头单元格与数据单元格额外绑定 `MouseButton::Right`（`cx.stop_propagation()` 并传入 `Some(cell)`）；
   - `open_context_menu_at`：先收口 IME；非表格右键时通过 `hit_test(pos)` 得到 `off`，若当前选区非空且 `off` 在 `selection.range()` 内（包含边界）则**保留选区**，否则移动光标至 `off` 并退出原表格单元格编辑态；检测 `link_at_point(pos)` 与所在块状态后发出 `EditorEvent::OpenContextMenu(req)`；
   - 新增公开操作方法：
     - `pub fn table_insert_row_relative(&mut self, cell: ActiveTableCell, below: bool, cx: &mut Context<Self>)`
     - `pub fn table_delete_row_at(&mut self, cell: ActiveTableCell, cx: &mut Context<Self>)`（拒绝删表头）
     - `pub fn table_insert_col_relative(&mut self, cell: ActiveTableCell, right: bool, cx: &mut Context<Self>)`
     - `pub fn table_delete_col_at(&mut self, cell: ActiveTableCell, cx: &mut Context<Self>)`（列数 `<= 1` 拒绝）
     - `pub fn open_context_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>)`（复用现有链接打开/锚点跳转逻辑）。
2. `crates/zeroview-app/src/app_state.rs`：
   - `ActivePopover` 新增 `EditorContext(EditorContextMenuRequest)`；
   - 在 `ZeroViewApp` 订阅 `EditorEvent` 的 match 中处理 `EditorEvent::OpenContextMenu(req)`，将 `self.active_popover = Some(ActivePopover::EditorContext(req))` 并 `cx.notify()`；
   - 移除 `dispatch_editor_action` 的 `#[cfg(not(target_os = "macos"))]` 标注使其三端可用。
3. `crates/zeroview-app/src/panels.rs`：
   - 移除 `editor_menu_entry` 的 `#[cfg(not(target_os = "macos"))]` 标注；
   - 定义 `EditorContextMenuSections::from_flags(...)`；
   - 在 `render_popovers_and_modals` 中增加 `ActivePopover::EditorContext(req)` 渲染分支，使用 `self.popup_menu_box("editor-context-menu", 224.0)` + `.max_h(px(520.0)).overflow_y_scroll()` + `anchored().position(req.position).snap_to_window_with_margin(px(6.0))`：
     - 链接区（打开链接 / 复制链接地址）；
     - 表格区（上方插行 / 下方插行 / 左侧插列 / 右侧插列 / 删除当前行 / 删除当前列，禁用项置灰不可点）；
     - 剪贴板区（剪切 / 复制 / 复制为纯文本 / 复制为 HTML / 粘贴 / 粘贴为纯文本 / 全选，无选区时前 4 项置灰不可点）；
     - 格式区（加粗 / 斜体 / 行内代码 / 删除线 / 高亮 / 插入链接）；
     - 段落与插入区（正文 / 标题 1 / 标题 2 / 标题 3 带勾选态、引用 / 无序 / 有序 / 任务列表、代码块 / 数学公式 / 表格 / 分割线）；
     - 所有菜单动作完成后自动清除弹窗并 `this.focus_active_editor(w, cx)`。

- [ ] **Step 4: 运行全工作区测试与 clippy**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test --workspace
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo clippy --workspace --all-targets
```
Expected: 全部测试通过，clippy 0 errors（特别核实 macOS 上无死代码 warning）。

- [ ] **Step 5: 提交 Task 6**

```bash
git add crates/zeroview-app/src/editor_view.rs crates/zeroview-app/src/app_state.rs crates/zeroview-app/src/panels.rs
git commit -m "feat(app): 实现编辑器画布动态右键上下文菜单与表格/链接快捷操作"
```

---

### Task 7: 真正居中打字机模式、消除空行与标题硬跳及文档同步

**Files:**
- Modify: `crates/zeroview-app/src/editor_view.rs:640-655, 1165-1190, 1555-1575, 2720-2770, 3110-3148, 3225-3290, 6315-6350, 6625-6695`
- Modify: `crates/zeroview-app/src/app_state.rs:4025-4050`
- Modify: `README.md`

**Interfaces:**
- Consumes: Task 1 的隐藏前缀避让导航（确保标题永久隐藏 `# ` 后光标流畅无隐身）
- Produces:
  - `editor_view::{compute_typewriter_padding, compute_typewriter_scroll_offset, blank_line_height_px}`
  - `MarkdownEditor::request_typewriter_center(&mut self, cx: &mut Context<Self>)`
  - 左侧外挂 `H1–H6` 柔和徽标（零位移标题）+ 恒定 `1.0x` 空行高度

- [ ] **Step 1: 在 `editor_view.rs` 编写打字机几何与空行高度一致性的失败单测**

在 `crates/zeroview-app/src/editor_view.rs` 测试区新增：

```rust
#[test]
fn typewriter_padding_and_center_scroll_math_are_accurate() {
    // 关闭打字机模式返回默认留白
    assert_eq!(compute_typewriter_padding(800.0, 26.0, false), (32.0, 140.0));
    // 开启打字机模式按视口半高动态留白
    let (top, bot) = compute_typewriter_padding(800.0, 26.0, true);
    assert!((top - 387.0).abs() < 0.5);
    assert!((bot - 427.0).abs() < 0.5);
    // 未知视口尺寸安全回退
    assert_eq!(compute_typewriter_padding(0.0, 26.0, true), (260.0, 340.0));

    // 光标在视口偏下（line_top=600..626, vp=0..800 -> mid=400, cursor_mid=613 -> delta=-213）
    let next = compute_typewriter_scroll_offset(-100.0, 600.0, 626.0, 0.0, 800.0, 2000.0);
    assert_eq!(next, Some(-313.0));
    // 1.5px 死区内不重复抖动
    assert_eq!(
        compute_typewriter_scroll_offset(-100.0, 387.0, 413.0, 0.0, 800.0, 2000.0),
        None
    );
    // 超过滚动上下界时正确钳位
    let clamped_top = compute_typewriter_scroll_offset(-50.0, 100.0, 126.0, 0.0, 800.0, 2000.0);
    assert_eq!(clamped_top, Some(0.0));
}

#[test]
fn blank_line_height_matches_full_line_height_without_jump() {
    assert!((blank_line_height_px(16.0, 1.6) - 25.6).abs() < 0.01);
    assert!((blank_line_height_px(10.0, 1.2) - 16.0).abs() < 0.01);
}
```

- [ ] **Step 2: 运行测试确认失败（TDD 红灯）**

Run: `CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-app typewriter_padding_`
Expected: FAIL，提示 `compute_typewriter_padding` / `blank_line_height_px` 未定义。

- [ ] **Step 3: 实现居中打字机模式、恒定空行与标题左外挂 `H1–H6` 徽标**

1. **纯几何辅助函数（`editor_view.rs`）**：
   - `compute_typewriter_padding(viewport_height: f32, line_height: f32, enabled: bool) -> (f32, f32)`
   - `compute_typewriter_scroll_offset(cur_offset_y: f32, line_top: f32, line_bot: f32, vp_top: f32, vp_h: f32, max_scroll: f32) -> Option<f32>`
   - `blank_line_height_px(base_font_size: f32, line_height_mult: f32) -> f32`（返回 `(base_font_size * line_height_mult).max(16.0)`）
2. **动态留白与帧末精准居中（`editor_view.rs` + `app_state.rs`）**：
   - `MarkdownEditor` 新增字段 `pending_typewriter_center: Rc<Cell<bool>>`（默认 `false`），并将既有 `last_scroll_spy_y: Cell<f32>` 升级为 `Rc<Cell<f32>>` 供帧末闭包安全同步；新增 `pub fn request_typewriter_center(&mut self, cx: &mut Context<Self>)`（设 `pending_typewriter_center = true` + `scroll_to_cursor()` + `cx.notify()`）；
   - `editor_top_pad(&self)` 与 `render()` 中顶部/底部留白均调用 `compute_typewriter_padding(f32::from(self.scroll_handle.bounds().size.height), self.base_font_size() * self.config.line_height, self.config.typewriter_mode)`；
   - `scroll_to_cursor(&mut self)`：在 `self.config.typewriter_mode` 为真时同步置 `self.pending_typewriter_center.set(true)`；
   - `on_mouse_up`：在 `self.config.typewriter_mode && self.dragging && self.doc.selection.is_collapsed()`（纯点击未拖选）时置 `self.pending_typewriter_center.set(true)` 并 `cx.notify()`；
   - `on_children_prepainted`：在 `anchor_moved` 之后、`measure_blocks` / 几何快照之前，检查 `pending_typewriter_center_ref.take()`：
     - 优先在 `line_records_ref` 查找 `cur_line` 对应视觉行 `(line_top, line_bot)`（兼容软换行），无记录时回退 `block_to_child_ref` 对应块边界；
     - 调用 `compute_typewriter_scroll_offset` 计算目标 `next_y`（`max_scroll` 从 `sb_for_sync.max_offset().height` 读取）；
     - 写回 `sb_for_sync.set_offset(point(offset.x, px(next_y)))` 并同步 `last_scroll_spy_y_ref.set((-next_y).max(0.0))`，将 `typewriter_moved` 并入 `changed` 触发下一帧同步重绘。
   - `app_state.rs::toggle_typewriter_mode`：在切换到 `true` 并 `sync_config_to_tabs` 后，调用活动编辑器的 `request_typewriter_center(cx)`。
3. **空行恒定高度与标题左侧外挂 `H1–H6` 徽标（`editor_view.rs`）**：
   - `estimate_block_height`（`BlockKind::BlankLine`）与 `render_block`（`BlockKind::BlankLine`）均改调 `blank_line_height_px(base_sz, self.config.line_height)`，不再按 `cursor_line == line_idx` 在 `0.5x ↔ 1.0x` 间跳变；
   - `render_block`（`BlockKind::Heading`）：
     - 将 `make_live_line_opts` 的 `reveal_prefix_on_cursor` 参数改为 `false`（`SourceCode` 模式仍由 `ProjectedLine` 完整展示原始 `# `）；
     - 标题容器加 `.relative()`，在 `self.doc.view_mode == ViewMode::LivePreview && self.doc.cursor_line() == line_idx` 时于左侧既有 `48px` 留白区渲染外挂柔和徽标：
       ```rust
       let top_pad_px = if *level == 1 { 18.0 } else if *level == 2 { 14.0 } else { 10.0 };
       // 左侧外挂 H1–H6 徽标，不占正文宽度、不触发水平位移
       let badge_top = top_pad_px + ((base_sz * scale * self.config.line_height) - 18.0).max(0.0) * 0.5;
       ```
       定位 `.absolute().left(px(-34.0)).top(px(badge_top)).w(px(26.0)).h(px(18.0))`，居中展示 `format!("H{level}")`（`10.5px` 等宽字体、`syntax_marker` 文本色、极浅底色圆角胶囊）。
4. 更新 `README.md` 快捷键与写作特性表：补充 `Shift+Enter`（软/硬换行及表格单元格换行）、`⌘⇧V`/`Ctrl+Shift+V`（纯文本粘贴）、自动配对与选区包裹、HTML→Markdown 富文本智能粘贴与选字贴 URL、编辑器画布右键菜单及居中打字机模式。

- [ ] **Step 4: 全量工作区验证（测试、Clippy、跨平台无头检查）**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test --workspace
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo clippy --workspace --all-targets
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo check -p zeroview-core -p zeroview-workspace -p zeroview-export --target x86_64-unknown-linux-gnu
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo check -p zeroview-core -p zeroview-workspace -p zeroview-export --target x86_64-pc-windows-msvc
```
Expected: 全部测试通过（0 failed），clippy 0 errors，Linux/Windows 交叉编译 0 errors。

- [ ] **Step 5: 提交 Task 7**

```bash
git add crates/zeroview-app/src/editor_view.rs crates/zeroview-app/src/app_state.rs README.md
git commit -m "feat(editor): 实现真正居中打字机模式并消除空行与标题即时渲染硬跳"
```
