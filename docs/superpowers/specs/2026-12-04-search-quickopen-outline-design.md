# ZeroView 子项目 B：搜索、Quick Open 与大纲检索体系设计规格

**日期**：2026-12-04  
**所属路线**：ZeroView 对标 Typora 用户体验升级（子项目 B / 共 4 期：A → B → C → D）  
**架构方案**：方案 A — 核心检索与清洗算法下沉无头 crate + 复用 `split_styled_runs` 与 `io_pool` + 侧边栏三页签与视口驱动大纲同步

---

## 1. 背景与目标

子项目 A 已完成基础输入手感与文件安全底线。对标 Typora 与现代知识库编辑器的高频检索体验，当前 ZeroView 仍存在四类显著短板：

1. **文档内查找与替换缺陷**：查找高亮未按匹配字节切片（整行涂黄）、代码块内无搜索高亮、当前命中项与普通命中项无色差、命中折叠/可视化块不展开；非法正则被静默吞掉、正则替换不支持 `$1`/`$2` 捕获组、全词匹配对 `C++`/`foo()` 等含符号词失效；查找栏缺少 `Shift+Enter`/`⌘G`/`F3`/`Tab` 键盘流、唤起不带入选区、无展开替换按钮，且存在英文残留与遮挡顶部冲突横幅问题。
2. **Quick Open（`⌘P`/`Ctrl+P`）不可用键盘操作**：缺少选中项状态与 `↑`/`↓`/`Enter` 键盘选择打开，仅做简单子串匹配、无相关性排序与命中字符高亮。
3. **缺少工作区全局全文搜索（`⌘⇧F`/`Ctrl+Shift+F`）**：无法跨目录检索所有 Markdown 笔记并按文件分组定位跳转。
4. **大纲阅读与编辑体验断层**：纯滚轮阅读长文时大纲高亮不跟随（仅跟光标）、大纲标题原样显示 `**`/`[text](url)` 源码标记、HTML 注释会干扰标题定位、在折叠标题上方打字会导致 `outline_collapsed` 错位失效，且缺少大纲过滤与一键全展开/全折叠。

本期目标是在**零新增外部依赖**的前提下，系统性地把文档内检索、快速打开、工作区全局搜索和大纲导航四条链路一次做透，并让所有检索、打分与大纲清洗算法全部在无头纯 Rust crate 中具备完备单元测试。

---

## 2. 模块边界与职责划分

| Crate / 文件 | 核心职责与变更 |
| :--- | :--- |
| **`zeroview-core/src/search.rs`** | 抽取 `compile_find_regex` / `validate_find_options`；修复含符号全词边界；实现正则捕获组展开替换（单次 + 全部）；新增纯 Rust 子序列模糊匹配打分器 `fuzzy_match_subsequence` 与 `rank_quick_open_paths` |
| **`zeroview-core/src/outline.rs`** | 新增 `strip_inline_markdown` 清洗标题行内标记；修复 `locate_heading_tag` 跳过 HTML `<!-- ... -->` 注释；新增 `shift_collapsed_offsets` 与 `remap_collapsed_offsets` |
| **`zeroview-core/src/document.rs`** | 将 `outline_collapsed: HashSet<usize>` 下沉至 `Document` 并在增量/全量重解析中自动维护；更新单次/全部替换接入正则捕获组展开 |
| **`zeroview-workspace/Cargo.toml` & `config.rs`** | 引入内部依赖 `zeroview-core` 与工作区既有 `ropey`；扩展 `SidebarTab::{Files, Outline, Search}` |
| **`zeroview-workspace/src/workspace_search.rs`**（新建） | 无头工作区全文检索引擎：优先检索已打开标签内存 `Rope` 快照，支持取消令牌、大文件/远程盘安全上限、按行上下文摘要与安全 UTF-8 裁剪 |
| **`zeroview-app/src/actions.rs`** | 新增 `GlobalSearch`（`⌘⇧F`/`Ctrl+Shift+F`）、`FindNext`（`⌘G`/`F3`）、`FindPrev`（`⌘⇧G`/`Shift+F3`）、`ShowSearchTab`；同步 `ShortcutHint`、原生菜单、自绘菜单与关于弹窗 |
| **`zeroview-app/src/text_input.rs`** | 通过显式 `emit_nav_keys: bool` 启用 `"NavInput"` 键上下文，向外转发 `ShiftSubmitted`、`MoveUp`、`MoveDown`、`Tab`、`ShiftTab` 事件，同时保持表格单元格等普通 `SimpleInput` 的原有键位传播不受破坏 |
| **`zeroview-app/src/editor_view.rs`** | 接入精确查找高亮与当前命中区分色（普通行 + 代码高亮行）；新增 `reveal_block_for_offset` 自动展开命中块；实现 `vlayout` 视口驱动的 Scroll Spy 与 `EditorEvent::OutlineFocusChanged` |
| **`zeroview-app/src/app_state.rs` & `panels.rs` & `sidebar.rs`** | 升级查找条（红框报错、折叠箭头、自动带入选区、全中文、避让冲突横幅）；升级 Quick Open（`↑/↓/Enter`、模糊打分与命中字符高亮）；新增侧边栏「搜索」页签与异步防抖检索/点击精准跳转；升级「大纲」页签（Scroll Spy 自动滚入视野、过滤框、全部展开/折叠） |

---

## 3. 详细组件设计

### 3.1 文档内查找与替换引擎升级（`zeroview-core/src/search.rs` & `document.rs`）

#### 1. 边界精确的全词匹配与正则校验
- 抽取 `pub fn compile_find_regex(options: &FindOptions) -> Result<Regex, String>` 与 `pub fn validate_find_options(options: &FindOptions) -> Result<(), String>`：
  - `options.query.is_empty()` 直接返回 `Ok(())`；
  - `options.use_regex == false && options.whole_word == true` 时，定义 `is_word_char = |c: char| c.is_alphanumeric() || c == '_'`：仅当 `query` 首字符满足 `is_word_char` 时前置 `\b`，仅当尾字符满足 `is_word_char` 时后置 `\b`（例如 `C++` → `\bC\+\+`，`foo()` → `\bfoo\(\)`，`->` → `->`），不再出现合法词 0 命中问题；
  - `options.use_regex == true` 时保留原 `\b(?:...)\b` 或原正则语义，语法错误时返回具体 `regex::Error` 文本供 UI 展示。

#### 2. 正则捕获组替换展开
- 新增 `pub fn expand_replacement_for_match(text: &str, match_range: Range<usize>, options: &FindOptions, replacement: &str) -> Result<String, String>`：
  - 当 `!options.use_regex` 时直接返回 `replacement.to_string()`；
  - 当 `options.use_regex` 时用 `compile_find_regex(options)?` 对命中片段匹配并调用 `caps.expand(replacement, &mut expanded)`，完整支持 `$1`、`$2`、`${name}`、`$$`。
- 新增 `pub fn replace_all_with_options(text: &str, options: &FindOptions, replacement: &str) -> Result<Option<(usize, String)>, String>`：
  - 正则模式单遍 `regex.captures_iter(text)` 逐项 `expand` 构造结果并计数（零二次匹配，O(N) 线性构造）；非正则模式复用既有单遍替换逻辑；
  - `replace_all_in_rope` 改为委托 `replace_all_with_options`；
  - `Document::replace_current_in_matches` 签名更新为 `(&mut self, matches: &[FindMatch], options: &FindOptions, replacement: &str) -> Result<Option<(usize, isize)>, String>`，单次替换同样展开捕获组并返回展开后的精确 `delta` 供大文档原地平移后续匹配偏移；`Document::replace_all_matches` 与 `Document::replace_current_match` 同步对齐。

---

### 3.2 精确查找高亮、当前命中区分色与折叠块展开（`editor_view.rs`）

#### 1. 普通正文与代码块的精确四层高亮叠加
- **普通文本行（`LiveLineElement::build_runs`）**：
  - `LiveLineElement` 新增 `active_find_range: Option<Range<usize>>` 与 `active_find_highlight_bg: Hsla`（基于主题 `accent` 高可见度半透明色，明显区别于普通 `find_highlight_bg`）；
  - 将本行所有 `find_highlights` 与 `marked_range` 合并为切分区间传入 `zeroview_core::split_styled_runs`，确保仅精确命中子串获得背景色；
  - 优先级：`active_find_range` → `active_find_highlight_bg` > 其他 `find_highlights` → `find_highlight_bg` > `st.highlight` → `st.code`。
- **语法高亮代码块（`split_code_line_highlight_runs`）**：
  - 扩展返回结构为 `CodeLineRun { range: Range<usize>, color: Hsla, find_kind: CodeFindHighlight, is_marked: bool }`（`CodeFindHighlight::{None, Match, Active}`）；
  - 将本行 `find_highlights` 与 `active_find_range` 映射到展示字节坐标后与语法 token 区间、IME `marked_range` 统一求端点集合并切片，使代码关键字彩色前景、查找背景高亮与 IME 下划线三者互不覆盖。
  - 同步把 `background_color` 纳入 `runs_signature` 校验（确认现有哈希已覆盖 `background_color`，避免命中过期整形缓存）。

#### 2. 命中折叠/可视化块自动展开
- 在 `MarkdownEditor` 新增 `pub fn reveal_block_for_offset(&mut self, offset: usize)`：
  - 二分查找包含 `offset` 的块下标 `block_ix` 与 `block`：
    - `BlockKind::Frontmatter { .. }` → 置 `self.frontmatter_expanded = true`；
    - `BlockKind::Table { .. }` → 关闭 `active_table_cell` 并设置 `self.active_table_source = Some(TableSourceTarget { start_line: block.line_range.start, end_line: block.line_range.end })` 以源码卡片清晰高亮命中文本；
    - `BlockKind::HtmlBlock { .. }` 或 `BlockKind::CodeBlock { language, .. }`（当 `language` 为 `mermaid`）→ 置 `self.active_source_block = Some(block_ix)`；
    - `BlockKind::MathBlock { .. }` → 光标/选区落入块内即自动切换至源码 + 预览展开态。
  - 在 `find_next`、`find_prev`、`refresh_find`（自动跳首命中）与全局搜索点击跳转时统一调用 `reveal_block_for_offset`，随后执行 `scroll_to_cursor()`。

---

### 3.3 查找条交互、键盘流与防遮挡布局（`text_input.rs` & `actions.rs` & `app_state.rs` & `panels.rs`）

#### 1. `SimpleTextInput` 导航键选择性转发（零回归保护）
- 在 `SimpleTextInput` 新增 `pub emit_nav_keys: bool`（默认 `false`），在渲染时按该标志设置键上下文：
  - `false`：`.key_context("SimpleInput")`（表格单元格、侧边栏内联重命名、字体搜索等保持原有行为，不拦截 `Tab`/`Up`/`Down`）；
  - `true`：`.key_context("SimpleInput NavInput")`（仅查找框、替换框、Quick Open 框、全局搜索框启用）。
- 仅在 `"NavInput"` 上下文绑定 `shift-enter` (`InputShiftSubmit`)、`up` (`InputUp`)、`down` (`InputDown`)、`tab` (`InputTab`)、`shift-tab` (`InputShiftTab`)，触发对应的 `SimpleInputEvent::{ShiftSubmitted(String), MoveUp, MoveDown, Tab, ShiftTab}`。

#### 2. 查找条完整键盘流与视觉完善
- **新增全局动作**：`FindNext`（macOS `cmd-g` 与 `f3`，Win/Linux `f3`）、`FindPrev`（macOS `cmd-shift-g` 与 `shift-f3`，Win/Linux `shift-f3`）；查找条开启时直接跳转上/下一处匹配。
- **唤起带入选区**：`open_find` 若当前编辑器选区非空且不含换行符（长度 `<= 256` 字节），自动填入 `find_input`；始终调用 `find_input.select_all()` 并聚焦。
- **查找/替换框键盘联动**：
  - `find_input`：`Enter` → `find_next`；`Shift+Enter` → `find_prev`；`Tab` → 若替换行已展开则切焦点至 `replace_input` 并全选；
  - `replace_input`：`Enter` → `replace_one`；`Shift+Tab` → 切回 `find_input` 并全选。
- **UI 细节与冲突横幅避让**：
  - 左侧增加折叠/展开替换行图标按钮（带中文 Tooltip）；
  - `ZeroViewApp` 维护 `find_error: Option<String>`：正则非法时查找输入框边框切换 `danger` 红框，并在查找条底部展示单行红色错误提示；
  - 全面中文化：输入框占位符改为 `"在当前文档中查找..."` / `"替换为..."`，Toast 改为 `"已替换 {count} 处匹配"`，所有开关与图标按钮补充中文 Tooltip（区分大小写、全词匹配、正则表达式、上一个、下一个、关闭）；
  - 当当前激活文档正在显示顶部 `conflict-banner`（`36px`）时，`render_find_bar` 的 `.top(...)` 自动由 `px(38.0)` 调整为 `px(74.0)`，彻底消除重叠遮挡。

---

### 3.4 Quick Open 模糊匹配引擎与键盘流（`zeroview-core/src/search.rs` & `app_state.rs` & `panels.rs`）

#### 1. 纯 Rust 模糊匹配打分器
在 `zeroview-core/src/search.rs` 新增：
```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyMatch {
    pub score: i32,
    /// 命中字符在目标字符串中的字符下标（按升序排列）
    pub matched_char_indices: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickOpenCandidate {
    pub path: PathBuf,
    pub display_name: String,
    pub rel_dir: String,
    pub score: i32,
    pub name_highlights: Vec<usize>,
    pub dir_highlights: Vec<usize>,
}
```
- `pub fn fuzzy_match_subsequence(query: &str, target: &str) -> Option<FuzzyMatch>`：
  - 将 `query` 与 `target` 转为小写字符序列执行子序列匹配；
  - 当存在多种匹配位置时（贪心+词首优先动态规划），优先匹配更靠近词首（索引 `0`、或紧跟 `/` `\` `-` `_` `.` 空格、或原字符串驼峰大写字母）及连续字符段；
  - 计分权重：基础命中 `+10`、连续命中 `+16`、首字符/词首边界 `+14`、相邻命中间隔惩罚 `-1/char`、总长度轻微惩罚（鼓励更短精确文件名）。
- `pub fn rank_quick_open_paths(query: &str, paths: &[PathBuf], workspace_root: Option<&Path>, recent_files: &[PathBuf], limit: usize) -> Vec<QuickOpenCandidate>`：
  - 文件名命中得分额外 `+120` 权重，保证文件名命中始终排在仅父目录命中的结果之前；
  - 位于 `recent_files` 中的文件追加最近度加权（最高 `+40` 递减）；
  - 空查询时按最近打开优先，其次按相对路径字典序返回前 `limit` 条（上限 50 条，列表可滚动）。

#### 2. Quick Open 键盘流与命中高亮 UI
- `ZeroViewApp` 新增 `quick_open_selected: usize`、`quick_open_candidates: Vec<QuickOpenCandidate>` 与 `quick_open_scroll: UniformListScrollHandle`（或 `ScrollHandle`）；`quick_open_input` 开启 `emit_nav_keys = true`。
- 打开时全选 `quick_open_input`、重置 `quick_open_selected = 0` 并同步刷新候选；后台索引完成更新 `quick_open_files` 后自动重算候选并保持选中索引合法钳位；
- `MoveUp` / `MoveDown` 在候选列表内循环移动并滚动保持可见；`Submitted` 打开当前高亮项并关闭弹窗；悬停条目同步更新 `quick_open_selected`；
- 每行展示文件名与相对路径，按 `name_highlights` / `dir_highlights` 对命中字符应用强调色 + 半粗体渲染；无匹配时展示「未找到匹配的文档」。

---

### 3.5 工作区全局全文搜索（`zeroview-workspace/src/workspace_search.rs` & `sidebar.rs` & `app_state.rs`）

#### 1. 无头检索引擎
- 在 `crates/zeroview-workspace/Cargo.toml` 声明 `zeroview-core = { path = "../zeroview-core" }` 与 `ropey.workspace = true`。
- 在 `crates/zeroview-workspace/src/workspace_search.rs` 实现：
  - `WorkspaceSearchConfig::for_local()`（`max_files: 4000`, `max_depth: 16`, `max_file_bytes: 4 * 1024 * 1024`, `max_total_matches: 2000`, `max_matches_per_file: 200`）与 `WorkspaceSearchConfig::for_remote()`（`max_files: 800`, `max_depth: 6`, `max_file_bytes: 1024 * 1024`, `max_total_matches: 2000`, `max_matches_per_file: 200`）；
  - `pub fn search_workspace_files(root: Option<&Path>, open_docs: &[(PathBuf, ropey::Rope)], options: &FindOptions, config: &WorkspaceSearchConfig, cancelled: &AtomicBool) -> Result<WorkspaceSearchOutcome, String>`：
    1. 先调用 `validate_find_options(options)?` 校验正则（非法立即返回 `Err`）；
    2. 收集候选路径：先按所有关联磁盘路径的已打开标签页 `open_docs`（不含无磁盘路径的未命名空白标签）建立内存快照表 `HashMap<PathBuf, Rope>`；若存在 `root`，用既有忽略规则与 Markdown 过滤有界遍历磁盘文件，再并入不在 `root` 下的已打开磁盘文档；
    3. 逐文件检索：若在 `open_docs` 内存表中，直接检索其 `Rope` 快照（确保未保存改动立即可搜！）；否则检查 `metadata().len() <= config.max_file_bytes`（超限递增 `skipped_large_files` 并跳过）后读盘并 `decode_markdown_bytes`；
    4. 对每处命中构造 `SearchLineHit`：计算 1-based 行号与所在行文本，围绕命中字节区间按 UTF-8 字符边界安全裁剪前后各约 50 字符（超长处加 `…`）并给出摘要内精确 `highlight_range`；
    5. 每次文件切换与命中收集检查 `cancelled.load(Ordering::Relaxed)`，命中总数达上限时置 `truncated = true` 并提前终止。

#### 2. 侧边栏「搜索」页签与点击精准跳转
- `SidebarTab`（`crates/zeroview-workspace/src/config.rs`）扩展为 `Files | Outline | Search`。
- 新增 `GlobalSearch`（`⌘⇧F`/`Ctrl+Shift+F`）与 `ShowSearchTab` Action；菜单栏（macOS 原生菜单 + 非 macOS 自绘菜单）及关于弹窗同步补齐「全局搜索…」。
- 侧边栏头部由两等分升级为三等分：**「文件」「大纲」「搜索」** + 收起按钮。
- `ZeroViewApp` 维护全局搜索状态：
  - `global_search_input: Entity<SimpleTextInput>`（启用 `emit_nav_keys = true`）
  - `global_search_options: FindOptions`、`global_search_error: Option<String>`
  - `global_search_outcome: Option<WorkspaceSearchOutcome>`、`global_search_in_flight: bool`
  - `global_search_generation: u64`、`global_search_cancel: Option<CancelToken>`
  - `global_search_collapsed_files: HashSet<PathBuf>`
  - `pending_jump_by_doc_id: HashMap<u64, Range<usize>>`
- **交互闭环**：
  - 触发 `GlobalSearch`：展开侧边栏、切换至 `SidebarTab::Search`、带入编辑器当前单行选区（若有）并全选聚焦输入框；
  - 输入或切换选项后 180ms 防抖：取消上一轮 `CancelToken`，在主线程 O(1) 收集打开标签的 `(PathBuf, Rope)` 快照，投递至 `run_background_io` 执行 `search_workspace_files`；
  - 面板展示：输入框 + `Aa`/`\b`/`.*` 按钮 + 正则报错红框 + 统计条（含「正在搜索…」及截断/跳过大文件说明）+ 可折叠文件分组列表（扁平化行模型配合 `uniform_list` 虚拟化滚动，支持渲染 2000 条命中零卡顿！）；
  - 点击某条命中行：若已打开则切标签并执行 `jump_to_match_range(range)`（自动 `reveal_block_for_offset` + 选中高亮 + `scroll_to_cursor`）；若未打开则异步打开并在打开完成（或大文件两阶段全文落盘完成）后消费 `pending_jump_by_doc_id` 精准定位。

---

### 3.6 大纲清洗、滚动跟随与稳定折叠（`outline.rs` & `document.rs` & `editor_view.rs` & `sidebar.rs`）

#### 1. 标题行内 Markdown 剥离与 HTML 注释跳过（`zeroview-core/src/outline.rs`）
- 新增 `pub fn strip_inline_markdown(raw: &str) -> String`：
  - 基于既有 `parse_inline_spans` 解析单行行内语法（迭代剥离最多 3 层嵌套）：
    - `Bold` / `Italic` / `Strikethrough` / `Highlight` / `Underline` / `InlineCode` / `InlineMath` / `Link` → 保留内容区文字（剥离标记与链接 URL）；
    - `Image` → 保留 `alt` 文本；
    - `HtmlHidden` → 直接移除；
  - 清洗后若为空串回退为原文 `raw.trim()`；`extract_outline_slice` 对 `BlockKind::Heading` 使用 `strip_inline_markdown(text)` 作为 `OutlineItem.title`。
- 修复 `locate_heading_tag`：扫描字节流遇到 `<!--` 时跳至匹配的 `-->` 之后，避免 HTML 注释内 `<h1..6>` 抢占真实标题偏移。

#### 2. 折叠集合下沉 `Document` 与编辑自动同步（`outline.rs` & `document.rs`）
- 在 `Document` 新增 `pub outline_collapsed: HashSet<usize>`，提供：
  - `pub fn toggle_outline_collapsed(&mut self, byte_offset: usize) -> bool`
  - `pub fn collapse_all_outline(&mut self)`（折叠所有拥有子标题的父级标题）
  - `pub fn expand_all_outline(&mut self)`（清空 `outline_collapsed`）
- 在 `outline.rs` 新增两个纯函数：
  - `pub fn shift_collapsed_offsets(collapsed: &mut HashSet<usize>, affected_range: Range<usize>, byte_delta: isize)`：增量重解析后，对严格位于 `affected_range.end` 之后的折叠偏移加上 `byte_delta`，位于被改写区间内部的偏移在重解析后保留若仍存在匹配标题、否则移除；
  - `pub fn remap_collapsed_offsets(collapsed: &mut HashSet<usize>, old_outline: &[OutlineItem], new_outline: &[OutlineItem])`：全量重解析前记录已折叠项的 `(level, title, occurrence_idx)` 签名，重解析后按同签名映射回新 `byte_offset`，保证全部替换、Undo/Redo 也不丢失折叠状态。
- 移除 `MarkdownEditor.outline_collapsed` 重复字段，统一读写 `ed.doc.outline_collapsed`。

#### 3. 滚动跟随（Scroll Spy）与大纲工具栏（`editor_view.rs` & `app_state.rs` & `sidebar.rs`）
- **Scroll Spy**：
  - `MarkdownEditor` 新增 `pub viewport_active_outline_idx: Option<usize>` 与 `last_scroll_spy_y: f32`；
  - **双态协同（防文档底部点击回弹）**：
    - 当用户点击大纲项跳转、查找跳转或打字移动光标时，直接将 `viewport_active_outline_idx` 同步为 `self.doc.active_outline()` 并记录当前 `last_scroll_spy_y`；
    - 仅当视口垂直滚动量 `scrolled` 相对 `last_scroll_spy_y` 变化超过 `1.0px`（纯滚轮或拖动滚动条阅读）时，按 `probe_y = scrolled + 24.0` 从 `vlayout` 反查视口顶部块下标 `top_block_ix`（复用既有 `block_window(probe_y, probe_y + 1.0).0`），取该块 `range.start` 调用 `active_outline_index(&self.doc.outline, top_byte)` 更新 `viewport_active_outline_idx`（若已滚动到底部且光标位于更靠后的章节，则保留靠后的章节高亮，避免末尾短章节无法置顶时高亮回跳）；
  - 在滚动容器 `on_scroll_wheel` 挂载轻量回调，在下一帧核对 `scroll_handle.offset().y` 变化并驱动检查；
  - 仅当 `next_idx != self.viewport_active_outline_idx` 时更新字段并发出 `EditorEvent::OutlineFocusChanged(next_idx)`（零冗余重绘）。
  - `ZeroViewApp` 监听 `EditorEvent::OutlineFocusChanged`：当侧边栏处于 `SidebarTab::Outline` 时触发刷新，并在大纲未处于过滤态时通过 `sidebar_outline_scroll.scroll_to_item(visible_row_ix, ScrollStrategy::Nearest)` 自动把当前高亮标题保持在视野内。
- **大纲工具栏（`sidebar.rs`）**：
  - `ZeroViewApp` 新增 `outline_filter_input: Entity<SimpleTextInput>`（占位符 `"筛选标题..."`）；
  - 大纲顶部增加紧凑工具栏：过滤框（含一键清空小按钮）+ 右侧「全部展开」「全部折叠」纯图标按钮（均带中文 Tooltip）；
  - 当过滤词非空时，使用 `fuzzy_match_subsequence` 过滤标题，并**自动保留匹配标题的所有祖先父标题**且忽略折叠态展示，确保层次清晰可见。

---

## 4. 错误处理与边界保护

1. **非法正则统一保护**：文档内查找、替换与工作区全局搜索在正则编译失败时一律保留清晰错误提示文本（红框 + 错误行），清空过期命中高亮，绝不 panic 或静默显示 `0`。
2. **异步取消与代际防竞态**：工作区全局搜索与大文档异步查找均通过 `generation` + `CancelToken` 双守卫，快速连续打字或关闭工作区/切标签时立即中止过时任务且丢弃过期回包。
3. **超大文件与远程盘保护**：全局搜索在远程盘自动降级使用更保守的 `WorkspaceSearchConfig::for_remote()` 并在结果摘要明确告知用户「已达检索上限 / 已跳过 N 个超大文件」，绝不把 SMB/NAS 拖卡。
4. **普通 `SimpleTextInput` 键位零回归**：仅通过 `emit_nav_keys = true` 显式开启 `"NavInput"` 上下文的输入框才会拦截 `Up/Down/Tab/Shift+Tab/Shift+Enter`，表格单元格编辑与行内重命名零影响。

---

## 5. 测试与验收计划

### 5.1 自动化单元测试（无头纯 Rust + app 纯逻辑）
1. **`zeroview-core`（`cargo test -p zeroview-core`）**：
   - 全词匹配测试：`C++`、`foo()`、英文整词、中文词与边界反例；
   - 正则捕获组替换测试：单次 `replace_current_in_matches` 与全部 `replace_all_with_options` / `replace_all_in_rope` 支持 `$1`/`$2`/`${name}`/`$$`，非法正则返回 `Err`；
   - 模糊匹配打分测试：`fuzzy_match_subsequence` 与 `rank_quick_open_paths` 覆盖文件名优先于目录、连续命中加分、词首/驼峰加分、最近文件加权、中文匹配索引准确性；
   - 大纲测试：`strip_inline_markdown` 覆盖粗体/斜体/代码/链接/图片/嵌套/HTML 标签；`locate_heading_tag` 跳过 `<!-- <h2>ignored</h2> -->`；`Document.outline_collapsed` 在折叠标题上方增删多行、`undo()`/`redo()`、`replace_all` 后保持精准同步。
2. **`zeroview-workspace`（`cargo test -p zeroview-workspace`）**：
   - `search_workspace_files` 覆盖：递归扫描忽略 `.git`/`node_modules`、未保存内存 `Rope` 优先于磁盘版本、无工作区仅搜已打开文档、大小写/全词/正则、超 `max_total_matches` 置 `truncated = true`、超大文件计入 `skipped_large_files`、`CancelToken` 中途取消、多字节中文长行安全摘要裁剪。
3. **`zeroview-app`（`cargo test -p zeroview-app`）**：
   - 扩展 `split_code_line_highlight_runs` 单测：语法高亮 + 普通查找高亮 + 当前命中高亮 + IME 下划线四层精确叠加；
   - 校验 `actions.rs` 新菜单项（全局搜索、查找下一个/上一个）与快捷键文案；
   - 校验大纲过滤树保留匹配项祖先路径的纯函数单测。

### 5.2 手工 GUI 验收清单
- [ ] 文档内搜索短词仅精准高亮命中子串，当前命中项颜色明显更醒目；代码块内同样有精确查找高亮；命中折叠 Frontmatter/表格/HTML/Mermaid 时自动展开；正则错误时出现红框提示，正则 `$1` 替换生效；`Enter`/`Shift+Enter`/`⌘G`/`F3`/`Tab` 键盘流顺畅，且存在顶部冲突横幅时查找条不遮挡按钮。
- [ ] 按 `⌘P`/`Ctrl+P` 打开 Quick Open：输入缩写模糊排序并高亮命中字母，`↑`/`↓` 选中行跟随滚动，`Enter` 立即打开。
- [ ] 按 `⌘⇧F`/`Ctrl+Shift+F` 打开侧边栏「搜索」页签：支持搜索未保存修改内容、按文件分组折叠展开、高亮摘要片段，点击命中项精准打开并跳至目标行高亮。
- [ ] 长文档纯滚轮阅读时侧边栏「大纲」高亮实时跟随并自动滚入视野；标题不再显示 `**`/`[text](url)` 标记；折叠大纲章节后在上方打字不会意外展开；过滤框与「全部展开/全部折叠」按钮可用。
