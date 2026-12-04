# ZeroView 子项目 A：写作基础手感与安全底线设计规格

**日期**：2026-12-04  
**所属路线**：ZeroView 对标 Typora 用户体验升级（子项目 A / 共 4 期：A → B → C → D）  
**架构方案**：方案 A — 核心状态机下沉 `zeroview-core` + 事务式 IME 会话 + 通用 Run 切分器 + 平台原生菜单与生命周期解耦

---

## 1. 背景与目标

ZeroView 已在纯 Rust + GPUI、虚拟滚动、大文件两阶段秒开与远程目录韧性上建立显著性能优势，但对标 Typora 时，日常写作与阅读的前 5 分钟仍存在三类高频显性硬伤：

1. **输入与基础编辑手感缺陷**：中文 IME 组合过程污染 Undo 栈、组合光标偏移错位、组合下划线误画整行；不支持双击选词/三击选段；软换行长段落按 `↑`/`↓` 跳过整个逻辑行；缺少按词扩选/删除与文档首尾跳转。
2. **文件安全与数据完整性风险**：写盘直接截断原文件（非原子写入）；打开 GB18030 / UTF-16 / UTF-8 BOM / CRLF 文件后保存会静默覆写为无 BOM UTF-8 + LF；开启自动保存时外部修改冲突会被静默反覆盖且缺少重载入口；侧边栏删除直接永久删除而非移至回收站。
3. **跨平台（尤其 macOS）快捷键、菜单与生命周期割裂**：macOS 多处快捷键与系统热键冲突（`Cmd+H`、`Cmd+Shift+Q`、`Cmd+` 反引号、`Cmd+←/→`）；原生英文残缺菜单栏与窗口内中文自绘菜单栏并存且提示全写死 `Ctrl+...`；非主内容区焦点触发 `Quit` 绕过保存确认；关闭空窗口与点 Dock 重开缺失。

本期目标是在保持内核/UI 严格解耦的前提下，一次性根治上述三类基础体验与安全底线问题，并为后续子项目 B（搜索高亮切分）和 C（右键菜单与智能输入）提供干净可复用的内核接口。

---

## 2. 模块边界与职责划分

| Crate / 文件 | 核心职责与变更 |
| :--- | :--- |
| **`zeroview-core/src/buffer.rs`** | 引入 `CompositionSession` 事务式 IME 状态机；新增 `word_range_at` / `line_select_range` 与 `delete_word_backward` / `delete_to_line_start` 辅助边界；提供 `utf16_offset_in_str` 纯函数 |
| **`zeroview-core/src/instant_render.rs`** | 新增通用区间切分函数 `split_styled_runs`，支持按任意字节区间（IME `marked_range`、后续搜索高亮）精确切分 `StyledRun` |
| **`zeroview-core/src/document.rs`** | 封装 IME 组合 API（`update_composition` / `commit_composition` / `cancel_composition` / `commit_current_preedit`）；新增 `FileEncoding`、`LineEnding`、`FileFormat` 与流式编码写回；实现同目录临时文件原子写盘；新增 `external_conflict` / `conflict_banner_dismissed` 与强制重载方法 |
| **`zeroview-workspace/src/file_tree.rs`** | 引入 `trash` crate，拆分 `trash_entry` 与 `permanently_delete_entry`，定义 `DeleteError::{TrashUnsupported, Io}` |
| **`zeroview-app/src/actions.rs`** | 规范跨平台快捷键绑定；提供统一平台化快捷键文案函数；新增参数化 Action 与完整 9 组中文动态原生菜单构建器 `build_app_menus` |
| **`zeroview-app/src/editor_view.rs`** | 接入事务式 IME 与精确下划线切分；实现双击选词/三击选段与软换行视觉行 `move_vertical`；补齐导航/删除 Action 处理 |
| **`zeroview-app/src/text_input.rs`** | 修复 UTF-16 相对偏移与 `character_index_for_point` 坐标 Bug；补齐多击选词/全选与跨平台导航/删除快捷键 |
| **`zeroview-app/src/main.rs` & `app_state.rs` & `panels.rs` & `sidebar.rs`** | 修复全局 `Quit` 拦截与 macOS `on_reopen` / `NewWindow` / `Cmd+W` 关空窗；动态同步原生顶栏菜单并隐藏 macOS 窗口内自绘菜单栏；新增外部冲突持久化警示横幅与「从磁盘重新加载」；改造侧边栏删除为“回收站优先 + 不支持时二次确认永久删除”；全局清理硬编码 `Ctrl+...` |

---

## 3. 详细组件设计

### 3.1 事务式 IME 组合会话（`buffer.rs` & `document.rs` & `editor_view.rs`）

#### 数据结构
在 `zeroview-core/src/buffer.rs` 新增：
```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompositionSession {
    /// 组合区间在 Rope 中的起始字节偏移
    pub start: usize,
    /// 当前预编辑文本在 Rope 中的字节长度
    pub preedit_len: usize,
    /// 进入组合时被替换的原选区文本（若原选区折叠则为空）
    pub original_text: String,
    /// 进入组合前的原始选区（供最终提交写入 EditOperation.before_selection）
    pub before_selection: Selection,
}
```
- `TextBuffer` 持有 `composition: Option<CompositionSession>`；
- `Document` 持有 `composition_saved_dirty: Option<(bool, bool)>`（记录进入组合前的 `(local_dirty, dirty)`）。

#### 核心不变量与状态流转
1. **更新预编辑 `update_composition(target_range: Option<Range<usize>>, preedit: &str) -> Range<usize>`**：
   - 若尚未进入组合：
     - 取 `range = target_range.unwrap_or(selection.range())` 并钳位至字符边界；
     - 若 `range.is_empty() && preedit.is_empty()`，直接返回空区间，无副作用；
     - 保存 `composition_saved_dirty = Some((self.local_dirty, self.dirty))`；
     - 创建 `CompositionSession` 记录 `original_text = slice(range)` 与 `before_selection = selection.clone()`；
     - 调用 `buffer.replace_raw(range, preedit)` 写入预编辑文本，执行增量块/大纲重解析，**严禁压入 `undo_stack`、严禁清空 `redo_stack`、严禁修改 `local_dirty`/`dirty`**。
   - 若已在组合中：
     - 若 `target_range` 为 `None` 或与当前 `marked_range` 一致：直接用 `replace_raw(current_marked, preedit)` 替换预编辑，更新 `preedit_len = preedit.len()`，做增量重解析；
     - 若 `preedit.is_empty()`：
       - 当 `original_text.is_empty()` 时，执行取消回滚：清除 `composition`，恢复 `composition_saved_dirty` 到 `(local_dirty, dirty)`，**零 Undo 污染**；
       - 当 `original_text` 非空（用户选中文字后打字又删空拼音）时，等价于将原选区替换为空串：调用 `commit_composition("")` 压入 1 条单次删除的 Undo 记录（用户按撤销可找回原选中文字）。
     - 若 OS 传入的 `target_range` 落在当前组合区间之外：先提交当前预编辑，再以新区间开启新会话。

2. **上屏提交 `commit_composition(target_range: Option<Range<usize>>, committed: &str, coalesce: CoalesceKind)`**：
   - 若当前处于组合态且 `target_range` 为 `None` 或等于当前 `marked_range`：
     1. 取出 `session` 与 `saved_dirty`；
     2. 先用 `replace_raw(session.start .. session.start + session.preedit_len, &session.original_text)` 还原至组合前字节状态；
     3. 恢复 `self.selection = session.before_selection.clone()`；
     4. 若 `committed == session.original_text`：还原 `saved_dirty` 并增量重解析，不压入 Undo；
     5. 否则对 `session.start .. session.start + session.original_text.len()` 执行**单次标准 `replace_range(..., committed, coalesce)`**，压入唯一 1 条纯净 Undo 记录，并触发正常的 `dirty` 与统计/大纲更新。
   - 若非组合态，直接走常规 `replace_range`。

3. **中断兜底（点击鼠标 / 切焦点 / 保存 / Undo / Redo / 方向键）**：
   - 新增 `commit_current_preedit(&mut self)`：若当前处于组合态，直接将当前可见预编辑文本通过 `commit_composition` 落入单条 Undo 并清空 `marked_range`（与 macOS `NSTextView` 点击别处自动确认预编辑行为一致，不丢失用户输入）；若预编辑为空则静默取消。
   - `on_mouse_down`、保存、Undo、Redo、键盘导航前统一调用 `commit_current_preedit()`，彻底杜绝残留 `marked_range` 或在 Undo 栈不一致状态下撤销。

4. **UTF-16 相对偏移纯函数**：
   - 在 `zeroview-core/src/buffer.rs` 提供 `pub fn utf16_offset_in_str(text: &str, utf16_units: usize) -> usize`：遍历 `text.char_indices()` 累加 `ch.len_utf16()` 返回对应的 UTF-8 字节偏移（超长钳位至 `text.len()`）。
   - `editor_view.rs::replace_and_mark_text_in_range` 与 `text_input.rs::replace_and_mark_text_in_range` 均改为基于 `new_text` 局部调用 `utf16_offset_in_str`，修复文档前含多字节字符时组合光标算飞的 Bug。
   - 同步修复 `text_input.rs:487`：`last_layout.index_for_x(pt.x - line_pt.x)` 修正为 `last_layout.index_for_x(line_pt.x)`。

---

### 3.2 通用 `StyledRun` 精确切分器（`instant_render.rs` & `editor_view.rs`）

在 `zeroview-core/src/instant_render.rs` 新增纯函数：
```rust
/// 按给定的缓冲字节区间集合（如 IME 组合区间或搜索命中区间）进一步切分 `ProjectedLine.runs`。
/// 切分仅作用于 `display_range.len() == buffer_range.len()` 的一比一映射 Run；
/// 对于折叠替换类 Run（如行内公式 Unicode 替换），保留原整体区间不做截断。
pub fn split_styled_runs(runs: &[StyledRun], overlay_ranges: &[Range<usize>]) -> Vec<StyledRun>
```
- **算法**：若 `overlay_ranges` 为空，直接克隆返回；否则对每个 `StyledRun` 收集落在 `(run.buffer_range.start, run.buffer_range.end)` 内部的所有 `overlay_ranges` 端点，排序去重后按子区间同步切分 `buffer_range` 与 `display_range`。
- **`LiveLineElement::build_runs` 接入**：
  - 将 `self.marked_range` 传入 `split_styled_runs` 得到精确切片后的 `runs`；
  - 对每个切分后 Run，判定 `mr.start <= prun.buffer_range.start && prun.buffer_range.end <= mr.end` 才施加组合下划线，彻底解决整行画下划线问题；
  - 该接口不做任何 IME 硬编码，子项目 B 可直接把 `find_highlights` 一并传入 `overlay_ranges` 实现精确搜索高亮。

---

### 3.3 双击选词 / 三击选段、视觉行导航与基础编辑动作

#### 1. 选词与选段边界（`buffer.rs`）
- 新增 `pub fn word_range_at(&self, byte_idx: usize) -> Range<usize>`：
  - 基于工作区已有依赖 `unicode_segmentation::UnicodeSegmentation::split_word_bound_indices` 对所在行进行分词（与既有 `prev_word`/`next_word` 保持同一分词体系），并显式将紧邻字母/数字的下划线 `_` 与词素合并（确保 `foo_bar`、`snake_case` 一击选中）；
  - 英文单词/数字/标识符整词选中，连续空白整段选中，单个标点或 CJK 汉字按 UAX#29 词元边界选中（避免无空格中文长句一双击全选整段）；若点击恰好落在词尾边界，优先吸附到左侧非空白词元。
- 新增 `pub fn line_select_range(&self, byte_idx: usize) -> Range<usize>`：返回当前逻辑行不含末尾 `\n` 的字节范围（若该行为空行，返回空区间 `start..start`）。
- `editor_view.rs::on_mouse_down` 与 `text_input.rs::on_mouse_down` 识别 `event.click_count`：
  - `click_count == 2`：先调用 `commit_current_preedit()`，选中 `word_range_at(offset)` 并将 `is_selecting = false` 避免松手微动误缩选区；
  - `click_count >= 3`：编辑器选中整行/段 `line_select_range(offset)`，单行输入框选中全部文本 `0..content.len()`。

#### 2. 软换行视觉行垂直移动（`editor_view.rs::move_vertical`）
1. 获取当前光标字节 `cur_byte` 所在逻辑行 `cur_line` 与 `target_x`（复用/初始化 `preferred_x`）。
2. 在 `line_records` 中查找 `cur_line` 对应的 `LineLayoutRecord` 与 `wrapped = rec.wrapped_lines.first()`：
   - 计算当前显示偏移 `disp = rec.projected.buffer_to_display(cur_byte)`；
   - 计算 `cur_pos = wrapped.position_for_index(disp, rec.line_height)`；
   - 当前视觉行号 `cur_row = (f32::from(cur_pos.y) / f32::from(rec.line_height)).floor().max(0.0) as usize`；
   - 总视觉行数 `total_rows = wrapped.wrap_boundaries().len() + 1`。
3. 判定是否留在同一逻辑行：
   - 当 `delta == -1 && cur_row > 0`：目标视觉行 `target_row = cur_row - 1`，以 `local = point((target_x - rec.bounds.left()).max(0), rec.line_height * (target_row as f32 + 0.5))` 查 `closest_index_for_position`；
   - 当 `delta == 1 && cur_row + 1 < total_rows`：目标视觉行 `target_row = cur_row + 1`，同上探测。
4. 跨逻辑行（或翻页多行 `|delta| > 1`）：
   - 定位目标逻辑行 `next_line`；若其 `LineLayoutRecord` 在视口缓存中：
     - 计算 `next_total_rows = next_wrapped.wrap_boundaries().len() + 1`；
     - 向上跨入（`delta < 0`）取最后一条视觉行 `next_total_rows - 1`；
     - 向下跨入（`delta > 0`）取第一条视觉行 `0`；
     - 探测 `y = next_rec.line_height * (row as f32 + 0.5)` 对应的偏移并映射回 buffer 字节。
   - 若目标逻辑行尚未在视口布局缓存内，回退到该行起始字节并在滚动后自动对齐。

#### 3. 新增基础导航与删除动作
在 `actions.rs`、`editor_view.rs`、`text_input.rs` 同步补齐：
- `SelectWordLeft` / `SelectWordRight`
- `MoveDocumentStart` / `MoveDocumentEnd` / `SelectDocumentStart` / `SelectDocumentEnd`
- `PageUp` / `PageDown` / `SelectPageUp` / `SelectPageDown`（按当前视口高度估算视觉行步长，至少 10 行）
- `DeleteWordBackward`（有选区删选区，无选区删至 `prev_word(cursor)`，按 `CoalesceKind::None` 入 Undo 栈）
- `DeleteToLineStart`（有选区删选区，无选区删至当前逻辑行内容起点，macOS `Cmd+Backspace`）

---

### 3.4 文件编码与换行符保留 + 原子写盘（`zeroview-core/src/document.rs`）

#### 1. `FileFormat` 模型
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileEncoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Gb18030,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineEnding {
    #[default]
    Lf,
    Crlf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FileFormat {
    pub encoding: FileEncoding,
    pub line_ending: LineEnding,
}
```
- `decode_markdown_bytes_with_format(bytes: &[u8]) -> (String, FileFormat)`：
  - 保留旧函数 `decode_markdown_bytes` 作为薄包装兼容现有调用与测试；
  - 按顺序检测：`UTF-8 BOM` → `UTF-16 LE/BE BOM` → 严格 `UTF-8` → `GB18030` → `UTF-8 lossy`（记为 `Utf8`）；
  - 对解码后的字符串扫描首个 `\n` 或 `\r\n`：若存在 `\r\n` 则记为 `LineEnding::Crlf`，否则 `LineEnding::Lf`；
  - 内存统一归一化为 `\n`（先替换 `\r\n` 为 `\n`，再将剩余孤立 `\r` 替换为 `\n`）。
- `Document`、`ParsedDiskSnapshot`、`AsyncSavePayload` 均携带 `file_format: FileFormat`；新建空白文档默认 `FileFormat::default()`（UTF-8 无 BOM + LF）。

#### 2. 流式编码写回与原子替换
统一由 `save_rope_to_disk(path: &Path, rope: &ropey::Rope, format: FileFormat) -> std::io::Result<DiskStamp>` 承担所有同步保存（`save`/`save_as`）与异步保存（手动/自动保存）：
1. **解析真实写入路径**：若 `fs::symlink_metadata(path)` 显示为软链接且 `fs::canonicalize(path)` 成功，则以真实目标路径作为 `target`（避免原子 `rename` 覆盖破坏软链接）。
2. **创建同目录临时文件**：在 `target.parent()` 下生成 `.{file_name}.zvtmp.{pid}.{nanos}`，用 `OpenOptions::new().write(true).create_new(true)` 创建。
3. **流式写入 `write_rope_formatted(&mut writer, rope, format)`**：
   - 先写 BOM（`Utf8Bom`: `EF BB BF`；`Utf16Le`: `FF FE`；`Utf16Be`: `FE FF`）；
   - 遍历 `rope.chunks()` 逐块转换换行（`LineEnding::Crlf` 将 `\n` 输出为 `\r\n`）并按目标编码写出：
     - `Utf8` / `Utf8Bom`：直接写入 UTF-8 字节；
     - `Utf16Le` / `Utf16Be`：逐字符 `encode_utf16` 按端序写入缓冲；
     - `Gb18030`：使用 `encoding_rs::GB18030.new_encoder()` 流式编码写入（`GB18030` 完整覆盖 Unicode，无损）。
   - `writer.flush()?` 后调用 `file.sync_all()?`。
4. **继承权限与原子替换**：
   - Unix 平台若 `target` 已存在，尝试拷贝原 `Permissions` 至临时文件；
   - 执行 `fs::rename(&tmp_path, &target)`；若失败立即删除 `tmp_path` 清理残留。
5. **受限目录降级兜底**：
   - 仅当第 2 步在父目录创建临时文件因权限/只读目录失败（`PermissionDenied` / `ReadOnlyFilesystem`）且 `target` 已存在时，回退至直接打开 `target` 截断写入 + `sync_all()`；其余 I/O 错误直接向上返回并展示错误 Toast，绝不静默吞错。

---

### 3.5 外部修改冲突锁定与持久化警示横幅（`document.rs` & `app_state.rs` & `panels.rs`）

#### 状态机扩展
- `Document` 新增：
  - `pub external_conflict: bool`
  - `pub conflict_banner_dismissed: bool`
- 转换规则：
  1. `apply_disk_probe` 命中 `ReloadOutcome::Conflict`：置 `external_conflict = true`、`conflict_banner_dismissed = false`、`dirty = true`；
  2. `apply_disk_probe` 命中 `ReloadOutcome::Reloaded` / `Restored`（内容一致）或用户调用 `force_replace_with_disk_snapshot`：置 `external_conflict = false`、`conflict_banner_dismissed = false`；
  3. 用户执行手动保存并成功落盘（`finish_async_save` / `save` / `save_as`）：置 `external_conflict = false`、`conflict_banner_dismissed = false`；
  4. `trigger_async_auto_save` 条件更新为：`if !doc.dirty || doc.disk_missing || doc.external_conflict || self.saving_doc_ids.contains(&doc.id) { continue; }` —— **冲突期间彻底暂停该文档的自动保存**。

#### 强制从磁盘重载（`ReloadFromDisk`）
- 新增 `ReloadFromDisk` Action，挂载到「文件」菜单（「从磁盘重新加载」）与冲突横幅按钮。
- 异步在 `run_blocking_io` 调用 `load_full_disk_snapshot(&path)`（绕过 `disk_stamp` 相等跳过逻辑），完成后主线程调用 `doc.force_replace_with_disk_snapshot(stamp, snapshot)`：替换 `buffer`/`blocks`/`outline`/`stats`/`file_format`，清除 `dirty`/`local_dirty`/`external_conflict`，重置光标至有效范围，并刷新查找结果与侧栏大纲。
- 在 `ZeroViewApp` 新增 `pending_reload: Option<ReloadConfirm>`（`{ doc_id: u64, title: String, path: PathBuf }`）：从文件菜单手动触发且文档 `dirty == true` 时先弹出确认弹窗（「放弃本地未保存修改并从磁盘重新加载？」），文档干净或从冲突横幅点击「从磁盘重载（放弃本地）」时直接执行异步重载。

#### 冲突警示横幅 UI
- 位置：位于 `ZeroViewApp` 主编辑区顶部（标签栏下方、编辑器画布上方），仅当当前激活标签 `ed.doc.external_conflict && !ed.doc.conflict_banner_dismissed` 时渲染。
- 视觉：高度 `36px` 柔和告警底色（基于主题 `danger` 透明混合）+ 左边框警示色 + 单行信息「`「{title}」已在磁盘上被外部程序修改，自动保存已暂停以防覆盖。`」+ 右侧 3 个按钮：
  1. **从磁盘重载（放弃本地）**：触发异步强制重载；
  2. **以本地覆盖保存**：触发手动 `SaveFile`；
  3. **暂不处理**：置 `conflict_banner_dismissed = true`（收起横幅，但保持 `external_conflict = true` 继续暂停自动保存；若后续检测到外部再次更新 `DiskStamp`，横幅重新弹出）。

---

### 3.6 系统回收站删除与网络盘降级（`file_tree.rs` & `app_state.rs` & `panels.rs`）

#### 依赖与接口（`crates/zeroview-workspace`）
- 在 `crates/zeroview-workspace/Cargo.toml` 引入 `trash = "5"`。
- 在 `crates/zeroview-workspace/src/file_tree.rs` 定义：
```rust
#[derive(Debug)]
pub enum DeleteError {
    /// 目标位置不支持系统回收站（如 SMB/NFS 网络盘或平台回收站不可用）
    TrashUnsupported(String),
    /// 常规文件系统或校验错误
    Io(std::io::Error),
}
```
- `pub fn trash_entry(path: &Path) -> Result<(), DeleteError>`：
  - 先做根目录与存在性校验（失败返回 `DeleteError::Io`）；
  - 若 `is_remote_filesystem(path)` 为 `true`，直接返回 `DeleteError::TrashUnsupported("网络磁盘不支持回收站".into())`（避免在 SMB 上调用系统回收站阻塞或异常失败）；
  - 调用 `trash::delete(path)`；若返回错误，根据 `trash::Error` 变体将不支持/不可访问回收站归类为 `DeleteError::TrashUnsupported`，其余归类为 `DeleteError::Io`。
- `pub fn permanently_delete_entry(path: &Path) -> std::io::Result<()>`：保留原 `fs::remove_dir_all` / `fs::remove_file` 逻辑（并保留兼容别名或明确替换所有调用点）。

#### 两段式 UI 确认流（`app_state.rs` & `panels.rs`）
- 扩展 `DeleteConfirm` 结构体，增加 `mode: DeleteConfirmMode`，且 `trash_entry` 与 `permanently_delete_entry` 均在 `run_blocking_io` 后台线程执行，严禁阻塞 UI 主线程：
  - `DeleteConfirmMode::Trash`（默认）：弹窗标题「移至废纸篓？」(macOS) /「移至回收站？」(Win/Linux)，主按钮「移至废纸篓 / 回收站」（仍保留对未保存关联标签页的提示）；
  - `DeleteConfirmMode::PermanentFallback { reason: String }`：当 `trash_entry` 返回 `DeleteError::TrashUnsupported(reason)` 时，不关闭弹窗，直接原位切换为红色警示二次确认态：「此位置不支持回收站（{reason}），是否改为永久删除？该操作无法撤销。」，主按钮切换为红色「确认永久删除」，用户再次点击后在 `run_blocking_io` 执行 `permanently_delete_entry`。

---

### 3.7 跨平台快捷键规范、原生中文顶栏菜单与生命周期修复

#### 1. 平台键位对齐表（`actions.rs` & `text_input.rs`）

| 动作 | macOS 绑定 | Windows / Linux 绑定 | 说明 |
| :--- | :--- | :--- | :--- |
| `Replace` | `cmd-alt-f` | `ctrl-h` | 避开 macOS 隐藏应用 |
| `HideApp` / `HideOthers` | `cmd-h` / `cmd-alt-h` | — | 原生 macOS 隐藏 |
| `MinimizeWindow` | `cmd-m` | — | 原生 macOS 最小化 |
| `NewWindow` | `cmd-shift-n` | `ctrl-shift-n` | 打开新窗口 |
| `ToggleBlockquote` | `cmd-alt-q` | `ctrl-shift-q` | 避开 macOS 注销 |
| `FormatInlineCode` | `cmd-shift-\`` | `ctrl-\`` | 避开 macOS 同应用切窗 |
| `MoveHome` / `MoveEnd` | `cmd-left` / `cmd-right`（兼容 `home`/`end`） | `home` / `end` | 选区版本加 `shift` |
| `MoveWordLeft` / `MoveWordRight` | `alt-left` / `alt-right` | `ctrl-left` / `ctrl-right` | 选区版本加 `shift` |
| `MoveDocumentStart` / `End` | `cmd-up` / `cmd-down` | `ctrl-home` / `ctrl-end` | 选区版本加 `shift` |
| `DeleteWordBackward` | `alt-backspace` | `ctrl-backspace` | 按词删除 |
| `DeleteToLineStart` | `cmd-backspace` | — | 删至行首 |
| `PageUp` / `PageDown` | `pageup` / `pagedown` | `pageup` / `pagedown` | 选区版本加 `shift` |

- 新增强类型枚举 `pub enum ShortcutHint` 与 `pub fn shortcut_label(hint: ShortcutHint) -> &'static str`（内部委托 `shortcut_label_for_platform(hint, is_macos)` 以便跨平台单测），在 macOS 输出 `⌘`、`⌥`、`⇧`、`⌫`（例如 `⌘S`、`⌘⌥F`、`⌘⇧Z`），在 Win/Linux 输出 `Ctrl+S`、`Ctrl+H`、`Ctrl+Y`，替换 `panels.rs`、`sidebar.rs` 与关于弹窗中的全部硬编码 `"Ctrl+..."`，并将关于弹窗快捷键速查表扩充为完整分组表（文件、编辑与导航、段落与格式、视图与模式）。

#### 2. 动态原生中文菜单与标题栏瘦身（`actions.rs` & `app_state.rs` & `panels.rs`）
- 新增参数化 Action（`#[derive(Clone, PartialEq, gpui::Action)] #[action(namespace = zeroview, no_json)]`）：
  - `SelectTheme { pub theme_id: String }`
  - `OpenRecentFile { pub path: PathBuf }`
- 新增无参 Action：`ClearRecentFiles`、`ReloadFromDisk`、`OpenReadme`、`NewWindow`、`MinimizeWindow`、`ZoomWindow`、`HideApp`、`HideOthers`、`ShowAll`。
- `build_app_menus(themes: &[Theme], active_theme_id: &str, recent_files: &[PathBuf]) -> Vec<Menu>` 生成完整 **9 组中文顶栏菜单**：
  1. `ZeroView`：关于 ZeroView、偏好设置…、服务（`SystemMenuType::Services`）、隐藏 ZeroView、隐藏其他、全部显示、退出 ZeroView
  2. `文件`：新建标签页、新建窗口、在工作区新建文档/文件夹、打开文件…、打开文件夹…、最近打开（动态子菜单，最多展示 10 条 + 分割线 + 清空历史；无记录时显示提示项）、保存、另存为…、从磁盘重新加载、重命名当前文档、移至废纸篓/回收站、导出（HTML / PDF / Word `.docx`）、关闭标签页
  3. `编辑`：撤销/重做（`OsAction::Undo`/`Redo`）、剪切/复制/粘贴/全选（对应 `OsAction`）、查找…、替换…、快速打开…
  4. `段落`：标题 1–6（补全 H4/H5/H6）、正文段落、代码块、数学公式块、表格、引用、无序列表、有序列表、任务列表、分割线
  5. `格式`：加粗、斜体、行内代码、删除线、高亮、超链接
  6. `视图`：显示/隐藏侧边栏、文件浏览、大纲视图、源码模式、专注模式、打字机模式、放大、缩小、实际大小
  7. `主题`：亮色主题组 + 分割线 + 暗色主题组（当前生效项前加 `"✓ "`）
  8. `窗口`：最小化、缩放
  9. `帮助`：打开内置说明文档 (README)、快捷键与关于 ZeroView…
- **动态同步**：`ZeroViewApp::sync_native_menus(&self, cx)` 在 `#[cfg(target_os = "macos")]` 下于启动初始化、切换主题、异步加载自定义主题完成、以及 `recent_files` 变更后调用 `cx.set_menus(build_app_menus(...))`；`build_app_menus` 本身不加 `cfg` 门控，确保全平台均可编译并运行单测。
- **macOS 标题栏去重**：`panels.rs::render_titlebar` 仅在 `#[cfg(not(target_os = "macos"))]` 下渲染窗口内 `menu_group`；Win/Linux 保留自绘菜单栏并同步补全 H4–H6、「从磁盘重新加载」及平台化快捷键显示。

#### 3. 退出安全与 macOS 窗口生命周期闭环（`main.rs` & `app_state.rs`）
- 抽取 `pub(crate) fn open_main_window(initial_paths: Vec<PathBuf>, cx: &mut App)` 统一负责打开主窗口、设置 `rem_size`、聚焦编辑器与激活应用。
- **全局 `Quit` 安全路由**：移除 `main.rs:47` 直接 `cx.quit()` 的逻辑，改为：
  - 遍历 `cx.windows()` 寻找 `WindowHandle<ZeroViewApp>`；
  - 若存在包含脏标签页的 `ZeroViewApp` 窗口，激活该窗口并调用 `app.request_quit(window, cx)` 弹出保存确认（用户确认退出后关闭该窗口或继续检查下一个含脏标签窗口，直至全部无脏标签再调用 `cx.quit()`）；
  - 若没有任何 `ZeroViewApp` 窗口或全部窗口均无未保存标签，直接 `cx.quit()`。
- **`Cmd+W` 关空窗**：`ZeroViewApp::on_close_tab` 在 `self.tabs.is_empty()` 时调用 `window.remove_window()`。
- **macOS Dock 重开**：在 `main.rs` 注册 `cx.on_reopen(|cx| { if cx.windows().is_empty() { open_main_window(Vec::new(), cx); } })`；全局绑定 `NewWindow`、`HideApp`、`HideOthers`、`ShowAll`。

---

## 4. 错误处理与边界保护

1. **IME 边界**：预编辑期间如触发外部磁盘自动重载，先取消/提交组合态再重载，避免 `marked_range` 越界 panic；`utf16_offset_in_str` 对越界 UTF-16 长度安全钳位至字符串末尾。
2. **原子写盘边界**：临时文件命名含 `pid` + 纳秒时间戳防并发冲突；任意写入/落盘/重命名失败必尝试 `let _ = fs::remove_file(&tmp_path)` 防残留垃圾文件；跨软链接先解析目标路径。
3. **冲突并发边界**：若在手动点击「以本地覆盖保存」期间文件再次被外部修改，保存完成后更新 `disk_stamp` 为新落盘戳；若保存失败则保持 `external_conflict = true` 且弹错误 Toast，不误清状态。
4. **回收站边界**：删除目录包含已打开脏标签时，两段式弹窗均完整展示受影响的未保存文档清单；删除完成后关闭对应已删除的干净标签或标记脏标签 `disk_missing = true`，沿用既有同步逻辑。

---

## 5. 测试与验收计划

### 5.1 自动化单元测试（无头纯 Rust，必须全部通过）
1. **`zeroview-core`（`cargo test -p zeroview-core`）**：
   - IME 事务测试：连续多次 `update_composition`（模拟输入 `"n" -> "ni" -> "nih" -> "nihao"`）→ `commit_composition("你好")` 后 `undo_stack.len() == 1`、Undo 一次完全回退；验证组合期间 `redo_stack` 未被清空；验证空原选区取消组合后 `dirty` 与 `undo_stack` 完全还原；验证非空原选区删空预编辑压入单条删除撤销记录。
   - UTF-16 偏移测试：`utf16_offset_in_str` 覆盖纯 ASCII、中文汉字、4 字节 Emoji（UTF-16 代理对）与越界钳位。
   - Run 切分测试：`split_styled_runs` 覆盖切分单 Run 中间、跨多样式 Run 切分、重叠区间与空区间；验证 `display_range.len() == buffer_range.len()` 不变量。
   - 选词边界测试：`word_range_at` 与 `line_select_range` 覆盖英文单词、中英混排、连续空白、标点符号与行首尾边界。
   - 编码与换行往返测试：`Utf8`、`Utf8Bom`、`Utf16Le`、`Utf16Be`、`Gb18030` × `Lf`/`Crlf` 共 10 种组合读写字节级无损往返（含大文本跨 chunk 边界与 Emoji/CJK）。
   - 原子写盘测试：正常覆盖写盘不留 `.zvtmp.` 残留文件、保留软链接本身不被替换为普通文件、Unix 下保留文件权限位。
   - 冲突状态机测试：`Conflict` 置位 `external_conflict`、`force_replace_with_disk_snapshot` 清除冲突与脏标、手动保存清除冲突。
2. **`zeroview-workspace`（`cargo test -p zeroview-workspace`）**：
   - `DeleteError` 分类、根目录/不存在路径保护、远程文件系统直接返回 `TrashUnsupported` 测试。
3. **`zeroview-app`（`cargo test -p zeroview-app` 或 `cargo check`）**：
   - 快捷键标签格式化单元测试（macOS 与非 macOS 预期输出）；
   - `build_app_menus` 结构单元测试（9 组顶栏菜单完整、含 H1–H6、活动主题带 `✓ `、最近文件截断与空态）。

### 5.2 手工验收清单（GUI 运行核验）
- [ ] 中文输入法连续输入多词组：候选框定位准确、下划线仅覆盖当前拼音词、按一次 `Cmd/Ctrl+Z` 整词撤销且不出现拼音残留、先 Undo 再打拼音后取消不破坏 Redo 栈。
- [ ] 长段自动折行中文中按 `↑`/`↓` 按视觉行逐行移动；双击选中词语、三击选中整行；单行搜索/重命名输入框同样支持双击选词与 `Alt/Ctrl+←/→/Backspace`。
- [ ] 打开 CRLF + GBK / UTF-8 BOM 测试文件修改并保存，外部用 `file`/`xxd` 验证编码、BOM 与 CRLF 均原样保留。
- [ ] 开启自动保存后在外部修改并同时本地未保存编辑：顶部出现持久化冲突横幅、不会自动覆写外部修改，分别验证「从磁盘重载」「以本地覆盖保存」「暂不处理」与文件菜单「从磁盘重新加载」。
- [ ] 侧边栏删除本地文件进入系统废纸篓/回收站可还原；模拟/在不支持回收站路径触发二次确认永久删除。
- [ ] macOS 上顶部显示完整中文原生菜单栏、窗口标题栏无重复自绘菜单；`Cmd+H` 隐藏、`Cmd+M` 最小化、`Cmd+Option+F` 替换、`Cmd+←/→` 行首尾、`Option+←/→` 按词移动；焦点移到 Mermaid 独立窗口按 `Cmd+Q` 仍触发未保存弹窗；关闭全部标签后再按 `Cmd+W` 关窗，点 Dock 图标可正常重开窗口。
