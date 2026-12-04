# 子项目 C：高频写作交互大特性 — 设计规格说明书

> **版本状态**：设计定稿（已确认）
> **前置基线**：`main` 分支（已合入子项目 A 写作基础手感与安全底线、子项目 B 搜索/Quick Open/大纲检索体系）
> **外部依赖策略**：**零新增第三方 crate**（复用既有 `arboard 3.7.0`、`zeroview-core/src/html.rs` 与 `zeroview-export/src/html.rs`）

---

## 1. 目标与范围

### 1.1 核心目标
围绕日常长文写作中最密集的交互闭环，消除 ZeroView 与 Typora 之间最直观的打字、粘贴、操作菜单与阅读聚焦体验差距：

1. **智能输入与自动配对**：自动配对、选区一键包裹、闭合符跳过、成对退格（严格与 IME 组合态隔离）。
2. **代码块与结构化换行**：围栏自动闭合（```` ```lang ```` / `~~~lang` / `$$`）、代码块内回车缩进继承、多行 `Tab` / `Shift+Tab` 整体缩进、段落/列表/引用/表格 `Shift+Enter` 换行，以及嵌套列表/多级引用逐级反缩进（含修复多级引用 `>> ` 拼接缺陷与表格单元格 `<br>` 多行编辑展示）。
3. **智能剪贴板**：`⌘V` / `Ctrl+V` 默认支持 HTML→Markdown 富文本粘贴（带 IDE 纯代码防误转启发式与代码块内保护）与选字贴 URL 自动成链；提供 `⌘⇧V` / `Ctrl+Shift+V` 纯文本粘贴退路，以及「复制为纯文本」「复制为 HTML」。
4. **编辑器画布右键菜单**：按光标/选区/链接/表格/代码块动态拼装的紧凑型上下文菜单，跨平台统一接入 `ZeroViewApp::active_popover` 基础设施。
5. **真正居中打字机模式**：按视口高度动态计算上下留白，在帧末布局就绪后将光标所在视觉行精准居中，不干扰鼠标滚轮/滚动条自由阅读。
6. **消除即时渲染硬跳**：空行保持恒定 `1.0x` 行高；标题在实时预览下始终隐藏行内 `# ` 并在左侧留白外挂 `H1`–`H6` 柔和徽标，同时修复 `Home`/`Left`/`Right` 落入隐藏前缀导致的光标“隐身”问题。

### 1.2 明确不在本期范围
- 正文普通段落内的 `<br>`、行内图片、`<sub>`/`<sup>` 与 `~`/`^` 渲染、外链图片加载及 `two-face` 现代代码高亮/行号/语言下拉选择器（归属**子项目 D**）。
- 表格内独立撤销栈重构与方向键跨越富媒体块进入表格（留待后续表格专项）。
- 嵌套引用内部包含列表/标题的 AST 树化重构（本期保持现有扁平块模型，修复单行多级引用 `> > ` 语法与逐级反缩进）。
- 独立的偏好设置项开关（如关闭自动配对或关闭智能粘贴的 UI 开关；本期提供 `⌘⇧V` 无转换纯文本粘贴作为即时退路，遵循 YAGNI 原则）。

---

## 2. 总体架构与模块边界

采用**方案 A：核心智能编辑与 HTML→Markdown 全部下沉无头 crate + 视图层薄接线与共享弹窗宿主**。

```
crates/zeroview-core/src/
├── smart_edit.rs      [新增] 无头智能输入引擎：自动配对、选区包裹、跳过闭合符、成对退格、
│                             围栏闭合、代码块缩进、多行 Tab/Shift+Tab、Shift+Enter、
│                             嵌套列表/多级引用逐级反缩进、隐藏前缀光标避让、纯文本剥离
├── html.rs            [增强] 扩充常用排版命名实体解码；跳过 <noscript>/<template>/<svg>
├── html_to_md.rs      [新增] 复用 html::parse_html_nodes 的语义化 HTML→Markdown 转换器、
│                             IDE 纯代码剪贴板启发式判定、detect_paste_url
├── document.rs        [接线] 暴露供 smart_edit 使用的封装方法并接入 smart_enter / backspace 改进
└── lib.rs             [导出] 导出 smart_edit 与 html_to_md 公共接口

crates/zeroview-export/src/
└── html.rs            [增强] 拆出带 OnceLock 静态缓存 SyntaxSet/ThemeSet 的
                              markdown_to_html_fragment(&str) -> String

crates/zeroview-app/src/
├── actions.rs         [扩展] 新增 InsertSoftBreak、PasteAsPlainText、CopyAsPlainText、
│                             CopyAsHtml 及全平台快捷键/原生菜单项
├── text_input.rs      [增强] SimpleTextInput 新增 opt-in allow_newlines 与多逻辑行 WrappedLine
│                             遍历（光标/选区/点击命中/IME 定位）
├── html_render.rs     [增强] render_inline_markup_text 支持按反引号外 <br> 分行渲染表格单元格
├── editor_view.rs     [接线] 非 IME 守卫下的自动配对接入、智能粘贴/复制、表格 <br>↔\n 往返、
│                             画布右键上下文捕获、动态打字机居中、恒定空行、标题外挂 H1–H6 徽标
├── app_state.rs       [接线] 新增 ActivePopover::EditorContext、解除 dispatch_editor_action
│                             平台 cfg 限制、开启打字机模式立即居中
└── panels.rs          [接线] 渲染画布右键菜单、解除 editor_menu_entry 平台限制、更新顶栏菜单
```

---

## 3. 详细模块设计

### 3.1 智能输入、自动配对与结构化换行（`zeroview-core/src/smart_edit.rs`）

#### 3.1.1 自动配对、选区包裹、跳过闭合符与成对退格
定义对称与非对称配对集：
- 非对称括号：`('(', ')')`、`('[', ']')`、`('{', '}')`
- 对称引号与行内标记：`('"', '"')`、`('`', '`')`、`('*', '*')`、`('_', '_')`、`('~', '~')`、`('$', '$')`

统一入口 `Document::try_smart_type_char(&mut self, ch: char) -> bool`（返回 `true` 表示已处理，否则调用方回退普通 `insert_text`）：

1. **代码块上下文收窄**：若光标所在块为 `BlockKind::CodeBlock`，仅启用代码类配对 `(`、`[`、`{`、`"`、`` ` ``，禁用 Markdown 语法标记 `*`、`_`、`~`、`$`，避免写代码乘法/指针/下划线变量时产生干扰。
2. **非空选区包裹**：若 `!self.selection.is_collapsed()` 且 `ch` 是当前上下文允许的左配对符（开括号或对称符）：
   - 将选中区间 `range` 替换为 `{open}{selected}{close}`，并将选区保持在 `{selected}` 上（`range.start + open.len() .. range.start + open.len() + selected.len()`），作为单条 `CoalesceKind::None` 撤销事务提交。
   - **例外**：若输入的是右括号 `)`/`]`/`}`，不包裹，返回 `false` 按普通替换选中文本处理。
3. **空选区闭合符跳过（Skip-over）**：若光标紧邻右侧字符等于 `ch` 且 `ch` 属于右闭合符（`)`、`]`、`}`）或对称符（`"`、`` ` ``、`*`、`_`、`~`、`$`）：
   - 特殊情况处理（双标记升级）：当 `ch` 为 `*`、`~` 或 `$`，且光标左右紧邻成对空标记（`*|*`、`~|~`、`$|$`），同时左侧标记前一个字符为**行首、空白或左开括号/标点**（排除 `**bold*|*` 这类处于正文右侧的闭合场景，且再往左不是同字符）时，允许升级插入一对标记成为 `**|**` / `~~|~~` / `$$|$$`（光标置于中间）而不是直接跳过；
   - 其余情况（例如 `(|)` 按 `)`、`"abc|"` 按 `"`、`**bold|**` 连续两次按 `*` 依次跳出 `**bold*|*` → `**bold**|`），不插入新字符，直接将光标右移 `ch.len_utf8()` 字节并返回 `true`。
4. **空选区自动配对条件**：
   - 转义保护：若光标左侧紧邻奇数个连续 `\`，返回 `false`；
   - 右侧上下文限制：仅当光标在行尾，或右侧字符属于空白 / 闭合标点（`)`、`]`、`}`、`,`、`.`、`;`、`:`、`!`、`?`、`，`、`。`、`、`、`；`、`：`、`）`、`】`、`》`）时触发；
   - 左侧词内限制（针对对称符 `"`、`` ` ``、`*`、`_`、`~`、`$`）：若左侧紧邻 ASCII 字母或数字（如 `foo_bar`、`2*3`、`a$`），不自动配对（但上述 `*|*` → `**|**` 等双标记升级不受此限）；
   - 满足条件则一次性插入 `{open}{close}`，并将光标置于中间 `pos + open.len_utf8()`，记为单条撤销事务。
5. **成对退格（`Document::try_smart_backspace_pair`）**：
   - 仅当选区折叠、未处于 IME 组合态、且光标左右字符恰好构成当前上下文允许的紧邻配对（如 `(|)`、`[|]`、`{|}`、`"|"`、`` `|` ``、`*|*`、`_|_`、`~|~`、`$|$`）时，一次性删除左右两个字符（2 字节），单条撤销事务可复原。
6. **IME 绝对安全守卫（`editor_view.rs::replace_text_in_range`）**：
   - 仅在 `!self.doc.is_composing() && range_utf16.is_none() && new_text.chars().count() == 1` 时调用 `try_smart_type_char`；
   - `replace_and_mark_text_in_range` 绝不触发任何自动配对。

#### 3.1.2 代码块围栏闭合与自动缩进
扩展 `Document::smart_enter(&mut self)`（保持现有选区非空时先删除选区再换行的语义）：

1. **围栏自动闭合**：
   - 在非 `CodeBlock`（且非 `MathBlock`）行内、光标位于行尾（允许右侧仅剩空白）时，检测当前行是否匹配开围栏：
     - ```` ```<lang> ````（允许 0–3 空格前导缩进，3 个及以上反引号，后接不含反引号的语言标识）
     - `~~~<lang>`（允许 0–3 空格前导缩进，3 个及以上波浪线）
     - `$$`（允许 0–3 空格前导缩进，后无其他非空白字符）
   - 扫描后续行（最多向前看 64 行或至文档尾）：若在遇到同级别空围栏之前**不存在**对应的孤立闭合围栏（避免用户手动把围栏包在已有代码顶部时多余插入闭合行），则插入 `\n{indent}\n{indent}{fence}`，将光标置于中间空行的缩进后，记作单条撤销事务。
2. **代码块内回车缩进继承**：
   - 当光标位于 `BlockKind::CodeBlock` 的代码内容行（非首尾围栏行）时，提取当前行前导空白（空格与 Tab，截断到光标所在列以内），插入 `\n{leading_ws}` 并定位光标至缩进后。
   - 当光标位于代码块闭合围栏行行尾时，正常插入 `\n` 开启新段落。
3. **多行 `Tab` / `Shift+Tab` 缩进（`Document::indent_selection` / `Document::outdent_selection`）**：
   - 跨行选区（或选区覆盖多于 1 个逻辑行）：
     - `indent_selection`：在每个覆盖行首插入 `"  "`（2 空格），若某行为纯空行则跳过避免产生尾随空白；按各行位移精确更新 `selection.anchor` 与 `selection.head`。
     - `outdent_selection`：移除每个覆盖行首的 `"\t"` 或最多 2 个 `" "`，精确更新 `selection.anchor` 与 `selection.head` 并各自钳位在所在行 `line_start` 之后。
   - 单行无跨行选区：
     - 列表项内 `Tab` 在行首加 `"  "`，`Shift+Tab` 在行首去 `"\t"` 或最多 2 空格，光标位移钳位 `>= line_start`（顺带修复既有 `saved.saturating_sub(remove_len)` 导致光标退到上一行尾的 Bug）；
     - 代码块或正文普通单行 `Tab` 插入 `"  "`，`Shift+Tab` 对当前行执行行首反缩进并钳位 `>= line_start`。
   - 多行修改作为单次 `replace_range` 事务写入，一次 `⌘Z` 整体撤销。

#### 3.1.3 `Shift+Enter` 换行 + 嵌套列表/多级引用逐级反缩进
1. **新增 Action `InsertSoftBreak`**：
   - 在 `actions.rs` 注册 `InsertSoftBreak`，键位绑定 `shift-enter`（上下文 `"Editor"` 与开启多行的 `"SimpleInput"`）。
   - `Document::smart_soft_break(&mut self)` 行为：
     - `BlockKind::ListItem { content_range, .. }`：计算当前列表正文相对行首的列宽（`content_range.start - line_start`，上限 16 空格），插入 `\n` + 等宽空格续行（不新建列表项目符号或编号）；
     - `BlockKind::Blockquote { depth, .. }`：在当前深度下续行，插入 `\n` + `"> ".repeat(depth as usize)`；
     - `BlockKind::CodeBlock { .. }`：等同代码块回车，继承当前行前导缩进；
     - 其他普通段落/标题：插入标准 Markdown 硬换行 `"  \n"`。
2. **嵌套列表与多级引用逐级反缩进**：
   - **多级引用语法修复**：`smart_enter` 续行使用 `"> ".repeat(depth as usize)`（修复原 `">".repeat(depth) + " "` 产出 `>> ` 的问题）。
   - **空引用逐级退出**：当引用行正文为空且光标在行尾按 `Enter`，或光标在 `content_range.start` 按 `Backspace` 时：
     - 若 `depth > 1`，将整行前缀缩减为 `"> ".repeat(depth as usize - 1)`（减少一层引用），光标置于新前缀后；
     - 若 `depth == 1`，清空 `> ` 退回普通段落。
   - **嵌套列表与任务列表逐级退出**：
     - 空列表项按 `Enter`：若前导缩进 `>= 2` 空格（或 `\t`），减少一级缩进（2 空格或 1 Tab）并保留同类型列表标记；若已在顶层则清空该行退出列表；
     - 列表项在 `content_range.start` 按 `Backspace`：
       1. 若为任务列表（`- [ ] ` / `- [x] ` / `1. [ ] `），优先剥离 `[ ] ` / `[x] ` 退化为普通列表项；
       2. 否则若前导缩进 `>= 2` 空格（或 `\t`），减少一级缩进（2 空格或 1 Tab）；
       3. 否则（顶层普通列表项），剥离列表标记退回普通段落。
3. **表格单元格 `Shift+Enter`（`<br>` ↔ `\n` 与多行显示）**：
   - `SimpleTextInput` 新增 `allow_newlines: bool`（默认 `false`，仅 `table_cell_input` 显式调用 `set_allow_newlines(true)`）：
     - 仅当 `allow_newlines == true` 时，`shift-enter` 插入 `'\n'`，粘贴保留 `'\n'`（统一 `\r\n`/`\r`→`\n`），其余单行输入框行为零变化；
     - `SimpleInputElement` 在 `multiline` 模式下，将光标定位、选区高亮矩形、鼠标点击/拖选命中（`index_for_mouse_position`）及 IME `bounds_for_range` 从仅查 `wrapped.first()` 升级为按累积字节偏移与累积行高遍历全部 `wrapped` 逻辑行。
   - `editor_view.rs` 中：
     - 新增纯函数 `table_cell_markdown_to_edit_text(&str) -> String`（将反引号外的 `<br>` / `<br/>` / `<br />` 大小写不敏感还原为 `\n`，并反转义 `\|` → `|`）与 `table_cell_edit_text_to_markdown(&str) -> String`（将 `\r\n`/`\r`/`\n` 序列化为 `<br>`，并转义未转义的 `|` → `\|`）；
     - `focus_table_cell` 与 `advance_table_cell_row` 使用 `table_cell_markdown_to_edit_text`，`commit_active_table_cell` 使用 `table_cell_edit_text_to_markdown`（彻底取代原 `.replace(['\r', '\n'], " ")`）。
   - `html_render.rs` 中：
     - 新增辅助函数 `split_table_cell_br_lines(raw: &str) -> Vec<&str>`（跳过反引号代码片段，按大小写不敏感 `<br>` / `<br/>` / `<br />` 拆分）；
     - `render_inline_markup_text` 在拆分结果多于 1 行时以 `div().flex().flex_col()` 逐行渲染每段内联格式（保留加粗/斜体/代码/可点击链接/对齐方式），单行路径零额外开销。

---

### 3.2 智能剪贴板与编辑器画布右键菜单

#### 3.2.1 无头 HTML→Markdown 转换器与 URL 识别（`zeroview-core/src/html_to_md.rs`）
1. **底层解析增强（`zeroview-core/src/html.rs`）**：
   - 在 `decode_single_entity` 补充常用排版实体：`&lsquo;`(`‘`)、`&rsquo;`(`’`)、`&ldquo;`(`“`)、`&rdquo;`(`”`)、`&bull;`(`•`)、`&middot;`(`·`)、`&hellip;`(`…`)、`&copy;`(`©`)、`&reg;`(`®`)、`&trade;`(`™`)、`&times;`(`×`)、`&divide;`(`÷`)、`&ensp;`、`&emsp;`、`&thinsp;`。
   - 在 `parse_html_nodes` 中与 `script`/`style` 一并跳过 `<noscript>`、`<template>`、`<svg>` 内部无用文本。
2. **语义富文本检测（`is_semantic_rich_html(nodes: &[HtmlNode]) -> bool`）**：
   - 递归检查 DOM 树：仅当出现至少一个结构化/格式语义节点（`h1`–`h6`、`strong`/`b`、`em`/`i`、`del`/`s`/`strike`、`mark`、`a` 且含非空合法 `href`、`img` 且含非空 `src`、`ul`/`ol`/`li`、`blockquote`、`pre`、`code`、`table`、`hr`，或含明确 `font-weight: bold/600..900` / `font-style: italic` 的语义内联节点且整体不是 `monospace` 代码容器）时返回 `true`；
   - 若整段 HTML 仅为扁平 `<div>`/`<span>`/`<br>` + 颜色/等宽字体样式（典型 VS Code / JetBrains / 终端复制特征），返回 `false`，由 `html_to_markdown_if_rich` 返回 `None`，确保退回剪贴板原纯文本。
3. **DOM → Markdown 转换规则（`html_to_markdown(&str) -> String` / `html_to_markdown_if_rich(&str) -> Option<String>`）**：
   - 跳过 `<head>`、`<meta>`、`<title>`、`<link>`、`Comment`；若存在 `<body>` 节点优先仅转换 `<body>` 子树。
   - **块级元素**：
     - `h1`–`h6`：`# `..`###### ` + 去首尾空白的标题文本；
     - `p` / 块级 `div` / `section` / `article`：折叠内部连续空白与换行符为单个空格，前后用空行分隔，最终压缩连续空行至最多 1 行；
     - `pre`（及 `pre > code`）：保留内部原始缩进与换行，自动从 `code`/`pre` 的 `class`（`language-xxx`/`lang-xxx`）或 `data-language`/`data-lang` 提取语言名，动态选择比内容中最长连续反引号更长的围栏（至少 3 个 `` ` ``）；
     - `blockquote`：递归转换子节点后逐行添加 `> ` 前缀（空行补 `>`）；
     - `ul` / `ol` / `li`：维护嵌套深度（每层 2 空格）与有序编号（尊重 `ol[start]` 属性）；若首子节点为 `<input type="checkbox">` 则输出 `- [x] ` / `- [ ] `；
     - `table`：收集 `thead`/`tbody`/`tfoot` 中所有 `tr`，每行取 `th`/`td` 文本（内部 `<br>` 保留为 `<br>`、转义 `|` 为 `\|`、多行折单行），按最大列数对齐补齐，首行输出表头及 `| --- | ... |` 分隔行；
     - `hr`：输出 `---`。
   - **行内元素**：
     - `strong`/`b` → `**...**`，`em`/`i` → `*...*`，`del`/`s`/`strike` → `~~...~~`，`mark` → `==...==`（对内文首尾空格外移避免产出 `** text **` 失效语法）；
     - `code`（非 `pre` 内）：统计内文最长连续反引号长度 `k`，使用 `k + 1` 个反引号包裹（首尾含反引号时自动补空格）；
     - `a`：忽略空 `href` 或 `javascript:` 伪协议；若可见文本为空则用 `href`，若文本与 `href` 相同直接输出 `href`，否则输出 `[文本](href)`（自动转义 `(` `)`）；
     - `img`：忽略空 `src` 或 `width="1" height="1"` 类追踪像素，输出 `![alt](src)`；
     - `br`：正文内输出 `"  \n"`，表格单元格内输出 `"<br>"`。
4. **选字贴 URL 成链（`detect_paste_url(raw: &str) -> Option<&str>`）**：
   - `raw.trim()` 满足：非空、不含任意空白/换行、以 `http://`、`https://`、`mailto:` 或 `ftp://`（大小写不敏感）开头，且协议头后至少包含 1 个有效非空白字符（对 `http(s)://` 额外校验含主机段）。
   - 在 `Document::try_paste_url_on_selection(&mut self, raw: &str) -> bool` 中：仅当选区非空、选区文本不含 `\n`、光标不在 `CodeBlock` 内、选区文本自身不已经是 `[...](...)` 链接形式、且 `detect_paste_url` 命中时，替换为 `[{selected}]({url})` 并落标到链接末尾。
5. **纯文本剥离（`strip_markdown_to_plain_text(md: &str) -> String`）**：
   - 逐行去除块级前缀（标题 `# `、引用 `> `、列表 `- `/`1. `/`[ ] `、代码围栏行），并复用既有 `outline::strip_inline_markdown` 去除行内加粗/斜体/代码/链接/删除线/高亮标记，供「复制为纯文本」使用。

#### 3.2.2 跨平台剪贴板读写与导出片段复用
- **`crates/zeroview-export/src/html.rs`**：
  - 将 `SyntaxSet::load_defaults_newlines()` 与 `ThemeSet::load_defaults()` 提取为模块级 `OnceLock<SyntaxSet>` 与 `OnceLock<ThemeSet>` 静态缓存；
  - 拆出公共函数 `pub fn markdown_to_html_fragment(markdown: &str) -> String`，复用现有 `pulldown_cmark` + `syntect` 高亮管线，仅输出干净的 HTML 片段（不包裹 `<!DOCTYPE html>` / `<html>` / `<body>`，完美契合 `arboard::set_html` 的平台自动包装行为）；原有 `export_html_string` 直接调用该片段函数再拼装完整 HTML5 文档，消除重复逻辑。
- **`crates/zeroview-app/src/editor_view.rs` 剪贴板路由**：
  - 在 `MarkdownEditor`（或进程级 `OnceLock<Mutex<Option<arboard::Clipboard>>>`）持有可复用的 `arboard::Clipboard` 实例，既避免频繁开关系统剪贴板句柄，也避免 Linux X11/Wayland 临时 `Clipboard` 析构导致写入的 HTML 丢失。
  - **`on_paste`（`⌘V` / `Ctrl+V`）严格优先级**：
    1. 读取 GPUI 剪贴板 `cx.read_from_clipboard()`：
       - 若存在 `ClipboardEntry::Image` 且 `item.text()` 为空 → 沿用现有异步 PNG 落盘插入图片流程；
       - 否则提取纯文本 `plain`（若 GPUI 无文本则尝试 `arboard::get_text()`）。
    2. 若光标位于 `CodeBlock` 内：有 `plain` 则直接插入纯文本；无文本则回退 `arboard::get_image()`。
    3. 非代码块且存在 `plain`：
       - 先尝试 `doc.try_paste_url_on_selection(&plain)`，命中即完成 `[选区](url)` 成链；
       - 否则尝试通过 `arboard` 读取 HTML（`cb.get().html()`），若读取成功且 `html_to_markdown_if_rich(&html)` 返回 `Some(md)`，则插入 `md`；
       - 否则降级直接插入 `plain`。
    4. 若无任何文本与 HTML，则沿用现有 `arboard::get_image()` 截图粘贴兜底。
  - **`on_paste_plain`（`PasteAsPlainText`，`⌘⇧V` / `Ctrl+Shift+V`）**：
    - 仅读取纯文本（GPUI `item.text()`，不足时回退 `arboard::get_text()`），不做任何 HTML 转换或 URL 成链，直接插入。
  - **`on_copy_plain`（`CopyAsPlainText`）**：
    - 读取选区文本（无选区时不操作），经 `strip_markdown_to_plain_text` 清洗后写入纯文本剪贴板并轻提示 Toast。
  - **`on_copy_html`（`CopyAsHtml`）**：
    - 读取选区 Markdown（无选区时不操作），生成 `fragment = markdown_to_html_fragment(&selected)` 与 `plain = strip_markdown_to_plain_text(&selected)`，调用 `arboard::set_html(&fragment, Some(&plain))`；若平台剪贴板异常则降级 `cx.write_to_clipboard(ClipboardItem::new_string(fragment))` 并弹出 Toast 反馈。

#### 3.2.3 编辑器画布右键菜单
- **上下文捕获与事件协议（`editor_view.rs`）**：
  - 定义结构体：
    ```rust
    #[derive(Clone, Debug)]
    pub struct EditorContextMenuRequest {
        pub position: Point<Pixels>,
        pub has_selection: bool,
        pub in_code_block: bool,
        pub link_url: Option<String>,
        pub table_cell: Option<ActiveTableCell>,
        pub heading_level: Option<u8>,
        pub in_blockquote: bool,
        pub in_list: bool,
    }
    ```
  - 在 `EditorEvent` 新增 `OpenContextMenu(EditorContextMenuRequest)`。
  - `editor-root` 绑定 `.on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_click))`；表格单元格与表头容器额外绑定 `MouseButton::Right` 捕获精确 `ActiveTableCell` 并调用统一 `open_context_menu_at(ev.position, Some(cell), cx)`（同时 `cx.stop_propagation()` 防止重复触发）。
  - 光标/选区策略：
    - 先收口未完成 IME（`commit_active_composition(true, cx)`）；
    - 若当前非表格右键且 `hit_test(ev.position)` 命中了字节偏移 `off`：如果当前已有非空选区且 `off` 落在 `selection.range()` 内部，**保留原选区**；否则将光标移至 `off`（若此前激活了表格单元格则先退出表格聚焦）；
    - 检测 `link_at_point(ev.position)` 及当前块元数据，发出 `EditorEvent::OpenContextMenu(req)`。
- **宿主渲染与统一派发（`app_state.rs` + `panels.rs` + `actions.rs`）**：
  - 在 `ActivePopover` 新增 `EditorContext(EditorContextMenuRequest)`；`ZeroViewApp` 监听 `EditorEvent::OpenContextMenu` 后设置 `self.active_popover = Some(ActivePopover::EditorContext(req))`。
  - 解除 `app_state.rs` 中 `dispatch_editor_action` 与 `panels.rs` 中 `editor_menu_entry` 的 `#[cfg(not(target_os = "macos"))]` 限制，全平台统一可用；所有菜单点击前自动清 `active_popover = None`，执行完毕恢复焦点至 `active_editor`。
  - 菜单使用既有 `popup_menu_box("editor-context-menu", 220.0)` + `anchored().position(req.position).snap_to_window_with_margin(px(6.0))` 渲染，设置合理 `.max_h(px(520.0))` 与 `.overflow_y_scroll()` 防止矮窗口裁切。
  - **动态菜单分区**：
    1. **链接专属区**（仅 `req.link_url.is_some()` 时显示）：「打开链接」、「复制链接地址」+ 分割线；
    2. **表格专属区**（仅 `req.table_cell.is_some()` 时显示）：「上方插入行」、「下方插入行」、「左侧插入列」、「右侧插入列」、「删除当前行」（仅非表头数据行可用）、「删除当前列」（列数 > 1 可用）+ 分割线（直接复用既有 `TableModel` 增删行列方法并同步 `update_table_block` + `DocumentChanged`）；
    3. **剪贴板区**：剪切、复制、复制为纯文本、复制为 HTML、粘贴、粘贴为纯文本（`⌘⇧V` / `Ctrl+Shift+V`）、全选（当 `!req.has_selection` 时前四项以禁用态展示不可点击）；
    4. **格式区**（仅 `!req.in_code_block && req.table_cell.is_none()` 时显示）：加粗、斜体、行内代码、删除线、高亮、插入链接；
    5. **段落与插入区**（仅 `req.table_cell.is_none()` 时显示）：段落（正文）/ 标题 1 / 标题 2 / 标题 3（勾选当前级别）、引用 / 无序列表 / 有序列表 / 任务列表、插入代码块 / 数学公式 / 表格 / 分割线。
  - **顶栏编辑菜单同步**：在 `actions.rs`（macOS 原生编辑菜单）与 `panels.rs`（非 macOS 顶栏编辑菜单）同步补齐「粘贴为纯文本」「复制为纯文本」「复制为 HTML」，保证菜单与右键体验一致。

---

### 3.3 真正居中打字机模式与消除即时渲染硬跳

#### 3.3.1 真正居中打字机模式（`editor_view.rs` + `app_state.rs`）
1. **动态视口留白**：
   - 新增纯辅助函数 `compute_typewriter_padding(viewport_height: f32, line_height: f32, enabled: bool) -> (f32, f32)`：
     - `enabled == false`：返回 `(32.0, 140.0)`（与现状一致）；
     - `enabled == true`：若 `viewport_height > 40.0`，`top = (viewport_height * 0.5 - line_height * 0.5).max(80.0)`，`bottom = top + 40.0`；首次未知视口高度时回退 `(260.0, 340.0)`。
   - `editor_top_pad()` 与 `render()` 中 `scroll_children` 顶部/底部留白均调用该函数，确保 `VirtualHeightIndex` 的偏移坐标与真实布局 100% 同步。
2. **帧末精准像素居中**：
   - 在 `MarkdownEditor` 新增状态 `pending_typewriter_center: Rc<Cell<bool>>`（配合既有 `scroll_to_cursor()`）。
   - **触发源**：
     - `scroll_to_cursor()` 在 `self.config.typewriter_mode == true` 时，照常设置 `PendingScroll::EnsureBlockVisible(block_ix)`（保证超长虚拟滚动文档中目标块本帧被纳入渲染窗口），同时置 `self.pending_typewriter_center.set(true)`；
     - `app_state.rs::toggle_typewriter_mode` 在切换到 `true` 时，调用当前活动编辑器的 `request_typewriter_center(cx)` 立即将当前行居中；
     - 鼠标左键点击：`on_mouse_up` 中若 `self.config.typewriter_mode` 开启、未触发拖选（`self.doc.selection.is_collapsed()`）且本次为正文内普通点击，置 `pending_typewriter_center.set(true)` 并 `cx.notify()`（避免 `on_mouse_down` 瞬间跳动导致拖选错位）。
   - **永不触发源**：`on_scroll_wheel`、滚动条拖拽、后台异步加载/外部探针均不触碰 `pending_typewriter_center`，保证自由浏览不回弹。
   - **帧末对齐算法（`on_children_prepainted`）**：
     - 在本帧所有 `LiveLineElement` 完成 prepaint 写入 `line_records_ref` 后，若 `pending_typewriter_center.take()` 为 `true`：
       - 从 `line_records_ref` 查找 `cur_line` 对应的 `LineRecord`，按 `wrapped_lines.first().position_for_index(disp, rec.line_height)` 获取当前**视觉行**的 `(line_top, line_bot)`（无精确子行时回退该块边界 `block_to_child_ref`）；
       - 纯计算函数 `compute_typewriter_scroll_offset(cur_offset_y, line_top, line_bot, vp_top, vp_h, max_scroll) -> Option<f32>`：
         - `cursor_mid = (line_top + line_bot) * 0.5`
         - `vp_mid = vp_top + vp_h * 0.5`
         - `delta = vp_mid - cursor_mid`
         - 若 `delta.abs() <= 1.5` 返回 `None`（死区防微抖）；
         - 否则 `next_y = (cur_offset_y + delta).clamp(-max_scroll.max(0.0), 0.0)`，与 `cur_offset_y` 差值 `> 0.5` 时返回 `Some(next_y)`；
       - 写回 `sb_for_sync.set_offset(point(offset.x, px(next_y)))`，同步更新 `last_scroll_spy_y_ref.set((-next_y).max(0.0))`，并将 `typewriter_moved` 并入 `changed` 触发 `window.on_next_frame` 重绘。

#### 3.3.2 消除空行与标题硬跳
1. **空行恒定 `1.0x` 行高**：
   - `editor_view.rs::render_block`（`BlockKind::BlankLine`）：无论 `cursor_line == line_idx` 与否，统一采用 `full_h = (base_sz * self.config.line_height).max(16.0)`；
   - `editor_view.rs::estimate_block_height`（`BlockKind::BlankLine`）：统一返回 `lh.max(16.0)`（替代 `(lh * 0.5).max(8.0)`）；
   - 保证估算高度与渲染高度严格一致，彻底消除光标经过空行时的垂直硬跳及高度模型重测抖动。
2. **标题左侧外挂 `H1–H6` 徽标（零位移）**：
   - `editor_view.rs::render_block`（`BlockKind::Heading`）：
     - 在 `LivePreview` 下将 `make_live_line_opts` 的 `reveal_prefix_on_cursor` 参数设为 `false`（与 `Blockquote` / `ListItem` 保持一致），标题文字水平起点恒定不动；`SourceCode` 模式不受影响，依然行内展示 `# `。
     - 标题外层容器加 `.relative()`；当 `self.doc.view_mode == ViewMode::LivePreview && self.doc.cursor_line() == line_idx` 时，在左侧既有 `48px` 留白区（`editor-scroll` 恒定 `.px(px(48.0))`）渲染绝对定位外挂徽标：
       - 内容：`H1`..`H6`，定位 `.absolute().left(px(-34.0))` 并在垂直方向与标题首行基线对齐（按标题 `pt` 偏移 + 轻微垂直微调）；
       - 样式：小号等宽字体（`10.5px`）、主题柔和辅助色 `syntax_marker` + 低对比底色微胶囊，不响应指针抢焦，绝不挤压正文宽度。
3. **隐藏前缀光标避让（`smart_edit.rs` + `editor_view.rs`）**：
   - 在 `smart_edit.rs` 新增无头辅助函数：
     - `visible_line_content_start(doc: &Document, line_idx: usize) -> usize`：在 `ViewMode::LivePreview` 下，对 `Heading` / `ListItem` / `Blockquote` 返回 `content_range.start`；其他块或 `SourceCode` 模式返回 `line_byte_range.start`。
     - `smart_home_offset(doc: &Document) -> usize`：返回当前行 `visible_line_content_start`。
     - `smart_move_left_offset(doc: &Document) -> usize`：选区折叠且处于 `LivePreview` 时，若当前光标 `<= content_start` 且所在行不是第 0 行，直接跳到上一行末尾 `line_start.saturating_sub(1)`；否则按常规 `prev_grapheme` 移动（若落入 `line_start..content_start` 则归位至上一行末或 `content_start`）。
     - `smart_move_right_offset(doc: &Document) -> usize`：选区折叠且处于 `LivePreview` 时，从上一行行尾向右跨越 `\n` 进入下一行时，若下一行有隐藏前缀，直接落至下一行的 `content_start`；若光标意外已在隐藏前缀内部，一步跳到 `content_start`。
   - `editor_view.rs` 中 `on_home` / `on_select_home`、`on_left` / `on_select_left`、`on_right` / `on_select_right` 统一调用上述无头函数；`on_delete_to_line_start`（`⌘⌫`）在处于正文内时删至 `content_start`，已在 `content_start` 时走 `backspace` 剥离前缀，手感与 Typora 高度一致。

---

## 4. 错误处理与边界防护

- **剪贴板异常与无权限降级**：`arboard::Clipboard::new()` / `get().html()` / `set_html()` 任何错误均静默捕获并平滑降级至 GPUI 纯文本通道或提示中文 Toast，绝不 panic 或阻断主流程。
- **UTF-8 字符边界与大文件保护**：所有 `smart_edit` 偏移计算与 `html_to_md` 切片均严格校验 UTF-8 字符边界；大文件处于 `is_loading_full` 阶段时沿用现有只读拦截不破坏文档状态。
- **表格操作安全**：删除表格最后 1 列或表头行时禁用/拒绝，防止产出非法 Markdown 表格。
- **跨平台编译卫生**：`zeroview-core`、`zeroview-workspace`、`zeroview-export` 保持 100% 纯 Rust 无头编译，确保 `x86_64-unknown-linux-gnu` 与 `x86_64-pc-windows-msvc` 零错误。

---

## 5. 测试与验收计划

| 层级 | 模块 | 核心验证场景 |
| :--- | :--- | :--- |
| 单元测试 | `zeroview-core/src/smart_edit.rs` | 自动配对（括号/引号/Markdown 标记、转义 `\`、英文词内防误触、`**`/`~~`/`$$` 升级、代码块禁用 Markdown 配对）、选区包裹、闭合符跳过、成对退格、围栏闭合（```` ```lang ````/`~~~`/`$$` 及已有闭合不重复）、代码块回车缩进、多行 `Tab`/`Shift+Tab`（含行首钳位）、`Shift+Enter`（段落/列表/引用/代码）、嵌套列表与多级引用逐级反缩进（含 `> > ` 修复）、`Home`/`Left`/`Right` 隐藏前缀避让、`strip_markdown_to_plain_text` |
| 单元测试 | `zeroview-core/src/html_to_md.rs` | 标题/段落/加粗/斜体/删除线/高亮/行内代码（含反引号转义）/链接（过滤 `javascript:`）/图片/嵌套与任务列表/引用/围栏代码语言提取/GFM 表格（`<br>` 与 `|` 转义）/新增排版实体/跳过 `noscript`/`svg`；IDE 扁平着色 HTML 判定为非富文本返回 `None`；`detect_paste_url` 合法与非法样例及 `try_paste_url_on_selection`（含代码块跳过与防嵌套链接） |
| 单元测试 | `zeroview-export/src/html.rs` | `markdown_to_html_fragment` 产出干净片段不含外层 `<html><body>`，代码高亮与表格正常渲染且静态缓存多次调用稳定 |
| 单元测试 | `zeroview-app` | 表格 `<br>` ↔ `\n` 往返与反引号外 `<br>` 拆行；`compute_typewriter_padding` 与 `compute_typewriter_scroll_offset` 死区/钳位；空行估算与渲染高度一致性；`EditorContextMenuRequest` 上下文可见性判定 |
| 集成门禁 | 全工作区 | `cargo test --workspace` 全通过、`cargo clippy --workspace --all-targets` 零错误、Linux/Windows 无头 crate 交叉 `cargo check` 零错误 |
