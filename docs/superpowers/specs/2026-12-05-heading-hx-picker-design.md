# ZeroView 标题 `Hx` 便捷修改功能设计规格

- **日期**：2026-12-05
- **适用仓库**：`ZeroView_2`（Rust + GPUI `0.2.2`）
- **状态**：已确认设计，待实施计划拆解

---

## 1. 背景与目标

在所见即所得（`LivePreview`）模式下，ZeroView 已在光标所在标题行左侧显示外挂的 `H1`–`H6` 徽标（`crates/zeroview-app/src/editor_view.rs`），但目前仅作静态展示、不可交互；用户调整标题级别只能先将光标移至该行再按 `⌘1`–`⌘6`/`⌘0` 或右键菜单操作。

本特性参考 Typora 的轻快标题交互体验，为标题左侧的 `Hx` 徽标补齐以下能力：

1. **悬停任意标题行即显现可点击 `Hx` 徽标**（含光标行与选择器打开态常显），无需先点击进入该标题行即可直接调整级别；
2. **点击 `Hx` 弹出纵向轻量级别选择器**（`H1 一级标题` … `H6 六级标题` + 分割线 + `正文段落`，带当前级别勾选与快捷键提示）；
3. **支持完整键盘快选流**（`1`–`6`、`0`、`↑`/`↓` 循环、`Enter`/`Space` 确认、`Escape` 或点外关闭并恢复焦点）；
4. **核心原位无扰改级**：编辑光标所在标题时保留光标在正文内的相对位置，编辑其他悬停标题时不跳走原光标与视口，且支持单步 `⌘Z` 撤销。

### 非目标（保持范围克制）
- 不为普通正文段落增加左侧外挂徽标；
- 不新增与现有 `⌘=` / `⌘-`（缩放）冲突的升降级快捷键；
- 不改变 `Source` 源码模式下的纯源码编辑呈现（源码模式不渲染 `Hx` 徽标）。

---

## 2. 架构总览与数据流

沿用 ZeroView 已验证的顶层浮层体系（与 `ActivePopover::CodeLangPicker`、`EditorContext` 同构），全链路跨越 4 个清晰边界：

```mermaid
flowchart LR
    A["zeroview-core\nDocument::set_heading_at_line"] <-- "原位前缀替换 + 选区同步" --> B["zeroview-app/editor_view.rs\nHx 徽标整行悬停与点击触发"]
    B -- "EditorEvent::OpenHeadingLevelPicker\n(doc_id, edit_revision, line_idx, current_level, position)" --> C["zeroview-app/app_state.rs\nActivePopover::HeadingLevelPicker\n焦点管理 / 生命周期守卫 / 版本校验"]
    C -- "同步 heading_picker_line\n调用 set_heading_at_line" --> B
    C -- "渲染锚定顶层菜单" --> D["zeroview-app/panels.rs\nrender_heading_level_picker_popover\n键盘快选纯函数"]
```

- **规避裁切与互冲突**：菜单渲染于 `ZeroViewApp` 顶层 `render_popover_overlay`（`deferred` + `anchored` + `snap_to_window_with_margin(px(6.0))`），彻底避免编辑器滚动区 `.overflow_hidden()` 或底部视口裁切，并天然与顶部菜单、右键菜单、主题/字数弹窗、代码语言选择器互斥。
- **零重绘悬停桥接**：正文中栏两侧恒有至少 `48px` 留白（`SCROLL_PAD_X = 96.0`），`Hx` 徽标定位在 `left: -34px`、`w: 26px`，与正文左边缘之间存在 `8px` 间隙。将 GPUI `.group(...)` 挂在外层整行容器 `wrap_scroll_block` 上，使标题文本、`8px` 间隙与 `Hx` 徽标共属同一悬停命中盒，鼠标左移进入徽标时零闪烁、零额外状态重绘。

---

## 3. 分模块详细设计

### 3.1 核心层：`Document::set_heading_at_line`（`crates/zeroview-core/src/document.rs`）

新增方法：

```rust
pub fn set_heading_at_line(&mut self, line_idx: usize, level: u8) -> bool
```

语义规范：
1. **入参约束**：`level == 0` 表示将标题降为普通正文段落；`level` 为 `1..=6` 表示设为对应 `H1`–`H6`；高于 `6` 的值钳位为 `6`。
2. **只读与结构守卫**：
   - 若 `self.is_loading_full` 为 `true`（大文件首屏只读加载态），返回 `false`；
   - 若 `line_idx >= self.buffer.len_lines()`，返回 `false`；
   - 通过 `self.blocks` 查找覆盖 `line_idx` 的块（精确匹配单行 `BlockKind::Heading { level: orig_level, marker_range, .. }`）。若目标行不是 `BlockKind::Heading`（例如代码块内 `# 注释`、Frontmatter、HTML 块或普通段落），返回 `false`；
   - 校验 `marker_range` 在目标行有效字节范围内且起止均位于 UTF-8 字符边界。
3. **幂等性**：当 `target_level != 0 && target_level == orig_level` 时直接返回 `false`，不修改缓冲、不标脏、不递增 `edit_revision`、不写入无意义的撤销栈记录。
4. **精准前缀替换与选区偏移修正**：
   - 构造替换串：`target_level == 0` 时为 `""`，否则为 `format!("{} ", "#".repeat(target_level as usize))`；
   - 仅替换 `marker_range`，完整保留标题正文内容、行内格式（加粗/代码/链接/上下标等）与类似 `C#` 的尾随字符；
   - 按 `delta = replacement.len() as isize - marker_range.len() as isize` 同步修正当前 `self.selection`（`anchor` 与 `head` 各自独立修正）：
     - `pos <= marker_range.start`：保持不变（光标/选区位于目标标题之前）；
     - `pos >= marker_range.end`：偏移 `(pos as isize + delta).max(0) as usize`（光标/选区位于标题正文内或目标标题之后，均严格保持相对内容位置）；
     - `marker_range.start < pos < marker_range.end`：钳位至 `marker_range.start + replacement.len()`（落在标题正文起始处，避开隐藏前缀）；
   - 调用 `self.replace_range_with_selection(marker_range, &replacement, adjusted_selection)`，天然支持单步 `⌘Z` 撤销/重做与块结构/大纲增量重建。
5. **向后兼容**：保留既有 `Document::set_heading(&mut self, level: u8)` 不变，供 `⌘1`–`⌘6`/`⌘0` 在任意行（含正文段落）上继续使用。

---

### 3.2 编辑器层：`Hx` 徽标悬停显现与点击触发（`crates/zeroview-app/src/editor_view.rs`）

1. **新增请求与事件类型**：
   ```rust
   #[derive(Clone, Debug)]
   pub struct HeadingLevelPickerRequest {
       pub doc_id: u64,
       pub edit_revision: u64,
       pub line_idx: usize,
       pub current_level: u8,
       pub position: Point<Pixels>,
   }
   ```
   在 `EditorEvent` 中新增 `OpenHeadingLevelPicker(HeadingLevelPickerRequest)`。
2. **选择器打开行同步状态**：
   - 在 `MarkdownEditor` 上新增 `pub heading_picker_line: Option<usize>`（默认 `None`）；
   - 当 `ZeroViewApp` 打开 `ActivePopover::HeadingLevelPicker(req)` 时，同步设置当前活动编辑器的 `heading_picker_line = Some(req.line_idx)`；
   - 当任何路径关闭/替换该浮层时，清除对应编辑器的 `heading_picker_line = None` 并触发重绘。
3. **整行悬停分组（`wrap_scroll_block`）**：
   - 为 `wrap_scroll_block` 扩展可选整行分组参数 `row_group: Option<SharedString>`；
   - 仅在 `self.doc.view_mode == ViewMode::LivePreview` 且当前块为 `BlockKind::Heading` 时传入 `Some(SharedString::from(format!("heading-row-{line_idx}")))`，其余块传 `None`，无额外开销。
4. **`Hx` 徽标显现与交互态（`BlockKind::Heading` 分支）**：
   - 仅在 `self.doc.view_mode == ViewMode::LivePreview` 下渲染 `Hx` 徽标；
   - 定义状态：
     - `is_cursor_line = self.doc.cursor_line() == line_idx`
     - `is_picker_open = self.heading_picker_line == Some(line_idx)`
     - `always_visible = is_cursor_line || is_picker_open`
     - `interactive = !self.doc.is_loading_full`
   - 视觉样式：
     - 位置保持既有外挂几何（`left: -34px`、`w: 26px`、`h: 18px`、`top: badge_top`），不侵占正文排版宽度；
     - `always_visible` 为 `true` 时默认 `opacity(1.0)`；否则默认 `opacity(0.0)` 并绑定 `.group_hover(row_group, |s| s.opacity(1.0))`；
     - `is_picker_open` 为 `true` 时采用主题激活态（`accent_soft` 背景 + `accent` 文字与描边）；
     - `interactive` 为 `true` 时启用 `cursor_pointer()`，并对徽标自身 `.hover(...)` 提供清晰的底色/文字加深反馈；
     - 交互事件（仅 `interactive` 为 `true` 时绑定）：
       - `.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())`（阻断正文选区启动）；
       - `.on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _window, cx| { ... }))`：调用 `this.open_heading_level_picker(line_idx, anchor_pos, cx)`，其中 `anchor_pos = point(ev.position().x, ev.position().y + px(8.0))`。
5. **`open_heading_level_picker` 清理与发事件**：
   - 若 `self.doc.is_loading_full` 直接返回；
   - 提交活跃 IME 组合态 `self.commit_active_composition(false, cx)`（若提交改变了文档，`edit_revision` 已最新，随后读取最新块状态）；
   - 清理 `active_table_cell`、`table_drag`、`mermaid_active`、`mermaid_pan`、`is_selecting`、`link_press`、`pending_link_click`；
   - 核实 `line_idx` 对应的当前块仍是 `BlockKind::Heading { level, .. }`；
   - 发出 `EditorEvent::OpenHeadingLevelPicker(HeadingLevelPickerRequest { doc_id: self.doc.id, edit_revision: self.doc.edit_revision, line_idx, current_level: *level, position })`；
   - 若清理了组合态/活跃态，调用 `cx.notify()`。
6. **`MarkdownEditor::set_heading_at_line` 应用入口**：
   - 校验 `!self.doc.is_loading_full`；
   - 清理 `active_table_cell` 并提交可能残留的 IME 组合态；
   - 调用 `self.doc.set_heading_at_line(line_idx, level)`；
   - 若返回 `true`，调用 `self.emit_document_changed(false, cx)`（刷新脏态、大纲与布局缓存，且**不强制把视口滚回光标**）。

---

### 3.3 应用状态层：生命周期、版本守卫与焦点（`crates/zeroview-app/src/app_state.rs`）

1. **枚举与状态字段**：
   - `ActivePopover` 新增 `HeadingLevelPicker(HeadingLevelPickerRequest)`；
   - `PendingFocusTarget` 新增 `HeadingLevelPicker`；
   - `ZeroViewApp` 新增：
     - `pub(crate) heading_picker_focus: FocusHandle`（初始化自 `cx.focus_handle()`）；
     - `pub(crate) heading_picker_selected: usize`（默认 `0`）。
2. **打开流（`EditorEvent::OpenHeadingLevelPicker(req)`）**：
   - 先通过统一清理方法清除旧的 `heading_picker_line`（防止异常情况下旧标签残留高亮）；
   - `self.heading_picker_selected = (req.current_level.saturating_sub(1) as usize).min(HEADING_PICKER_ITEM_COUNT - 1)`（打开时高亮当前级别本身）；
   - 设置 `self.active_popover = Some(ActivePopover::HeadingLevelPicker(req.clone()))`；
   - 设置 `self.pending_focus_input = Some(PendingFocusTarget::HeadingLevelPicker)`；
   - 将当前活动编辑器的 `heading_picker_line` 置为 `Some(req.line_idx)` 并 `cx.notify()`。
3. **焦点交付（`ZeroViewApp::render`）**：
   - `PendingFocusTarget::HeadingLevelPicker` 在 `matches!(self.active_popover, Some(ActivePopover::HeadingLevelPicker(_)))` 时执行 `window.focus(&self.heading_picker_focus)`。
4. **统一关闭与状态同步（杜绝残留高亮与陈旧误写）**：
   - 封装辅助方法 `clear_heading_picker_state(&mut self, cx: &mut Context<Self>)`（将当前所有/活动编辑器的 `heading_picker_line` 置 `None` 并在变化时 `notify`），并在 `dismiss_active_popover` 以及所有会关闭或替换 `active_popover` 的路径上统一调用：
     - 切换/新建/关闭标签页、进入空态；
     - `EditorEvent::DocumentChanged`（外部编辑或磁盘重载导致修订号变化）；
     - `reload_tab_from_disk` / 自动重载 / 切换源码模式 `toggle_source_mode`；
     - 打开查找栏、替换栏、快速打开、全局搜索、偏好设置或其他 `ActivePopover`（如 `toggle_popover`、`EditorContext`、`CodeLangPicker`、`TreeContext`、`TabContext`）；
     - `Escape`（`ZeroViewApp::on_escape`）或点击全局透明遮罩（`dismiss_active_popover` + `pending_focus_editor = true`）。
5. **落盘前最终版本校验（无头纯函数）**：
   ```rust
   pub(crate) fn should_apply_heading_level_picker_choice(
       active_doc_id: u64,
       active_edit_revision: u64,
       is_loading_full: bool,
       req: &HeadingLevelPickerRequest,
   ) -> bool
   ```
   仅当 `!is_loading_full && active_doc_id == req.doc_id && active_edit_revision == req.edit_revision` 时返回 `true`。
   在 `apply_heading_level_picker_choice(&mut self, req, level, window, cx)` 中：
   - 先关闭浮层、清除 `heading_picker_line` 与 `PendingFocusTarget::HeadingLevelPicker`；
   - 核验通过后调用活动编辑器的 `set_heading_at_line(req.line_idx, level, cx)`；
   - 恢复焦点到编辑器（若传入 `Some(window)` 立即聚焦，否则置 `self.pending_focus_editor = true`），并 `cx.notify()`。

---

### 3.4 浮层界面与键盘快选层（`crates/zeroview-app/src/panels.rs`）

1. **选项定义常量**：
   固定 7 项有序表 `HEADING_PICKER_ITEMS: [HeadingPickerItem; 7]`：
   | 索引 | 目标 `level` | 左侧徽标 | 中文标题 | 右侧快捷键提示（自动随 macOS/Win/Linux 适配） |
   | :---: | :---: | :---: | :--- | :--- |
   | `0` | `1` | `H1` | 一级标题 | `ShortcutHint::Heading1`（`⌘1` / `Ctrl+1`） |
   | `1` | `2` | `H2` | 二级标题 | `ShortcutHint::Heading2`（`⌘2` / `Ctrl+2`） |
   | `2` | `3` | `H3` | 三级标题 | `ShortcutHint::Heading3`（`⌘3` / `Ctrl+3`） |
   | `3` | `4` | `H4` | 四级标题 | `ShortcutHint::Heading4`（`⌘4` / `Ctrl+4`） |
   | `4` | `5` | `H5` | 五级标题 | `ShortcutHint::Heading5`（`⌘5` / `Ctrl+5`） |
   | `5` | `6` | `H6` | 六级标题 | `ShortcutHint::Heading6`（`⌘6` / `Ctrl+6`） |
   | `6` | `0` | `¶` | 正文段落 | `ShortcutHint::Paragraph`（`⌘0` / `Ctrl+0`） |

   在索引 `5` 与 `6` 之间渲染一条水平分割线 `self.menu_sep()`（带 `.flex_shrink_0()`）。

2. **浮层布局（`render_heading_level_picker_popover`）**：
   - 使用 `self.popup_menu_box("heading-level-picker", 196.0)`，挂载：
     - `.track_focus(&self.heading_picker_focus)`
     - `.on_scroll_wheel(|_, _, cx| cx.stop_propagation())`
     - `.on_key_down(cx.listener(...))`
   - 每行结构（高度 `28px`，`flex_shrink_0()`）：
     - 左侧等宽紧凑标记胶囊（`w: 24px`、`h: 18px`，当前级别呈主题高亮）；
     - 中间标题文字（当前级别 `FontWeight::SEMIBOLD` + `accent` 色）；
     - 右侧当前勾选图标 `UiIcon::Check`（仅当前级别显示）+ 快捷键灰字提示；
     - 键盘选中态 `ix == selected_ix` 显示 `accent_soft` 底色，鼠标悬停显示温和 hover 底色；
     - 鼠标点击调用 `apply_heading_level_picker_choice(&req, item.level, Some(window), cx)`。
   - 外层经 `deferred(anchored().position(position).snap_to_window_with_margin(px(6.0)).child(box_el))` 挂载于 `render_popover_overlay`。

3. **键盘快选纯函数**：
   ```rust
   #[derive(Debug, Clone, Copy, PartialEq, Eq)]
   pub(crate) enum HeadingPickerKeyAction {
       Move(usize),
       Apply(u8),
       ConfirmSelected,
       Ignored,
   }

   pub(crate) fn resolve_heading_picker_key(
       key: &str,
       has_cmd_or_ctrl: bool,
       has_alt_or_shift_or_fn: bool,
       selected: usize,
       item_count: usize,
   ) -> HeadingPickerKeyAction
   ```
   按键映射规则：
   - 若 `has_alt_or_shift_or_fn` 为 `true`：返回 `Ignored`（避免与 `Shift+1`=`!` 等符号键冲突）；
   - `"1"`..=`"6"`：返回 `Apply(1..=6)`（无论是否按下 `⌘`/`Ctrl`，同时兼容单按数字键与 `⌘/Ctrl+1..6`）；
   - `"0"`：返回 `Apply(0)`（同时兼容单按 `0` 与 `⌘/Ctrl+0`）；
   - 当 `!has_cmd_or_ctrl` 时：
     - `"up"`：经 `step_cyclic_selection(selected, item_count, false)` 返回 `Move(next)`；
     - `"down"`：经 `step_cyclic_selection(selected, item_count, true)` 返回 `Move(next)`；
     - `"enter"` / `"space"`：返回 `ConfirmSelected`；
   - 其他键（包括 `"escape"` 及带 `⌘`/`Ctrl` 的非数字键）：返回 `Ignored`（不调用 `cx.stop_propagation()`，使 `"escape"` 正常冒泡给 `ZeroViewApp::on_escape` 关闭浮层并恢复编辑器焦点）。
   - 命中的动作分支一律调用 `cx.stop_propagation()`，确保按键绝不泄漏到底层编辑器或触发全局杂项事件。

---

## 4. 错误处理与边界条件

| 场景 | 预期行为 |
| :--- | :--- |
| 大文件首屏只读加载态（`is_loading_full`） | `Hx` 徽标不可点击、无指针手势；即使通过并发事件到达核心层，也被 `should_apply_heading_level_picker_choice` 与 `Document::set_heading_at_line` 双重拦截 |
| 弹窗打开期间外部修改磁盘并自动重载 / 切换标签 / 关闭标签 | `ActivePopover::HeadingLevelPicker` 与 `heading_picker_line` 立即自动清理，落盘校验同时拒绝旧 `doc_id` 或旧 `edit_revision` |
| 从表格单元格编辑态或 Mermaid 激活态直接点击某标题 `Hx` | 打开浮层前自动提交 IME 并清理 `active_table_cell` / `mermaid_active` 等活跃态，避免关闭浮层后按键被残留态劫持 |
| 鼠标悬停远端非光标标题行并修改级别 | 标题原地变换级别与字号、大纲即时同步、原光标与选区相对正文不动、视口不跳回旧光标 |
| 修改当前光标所在标题（光标在标题文字中间或选中部分文字） | 仅替换行首 `#..# ` 前缀，光标/选区精确停留在原字符位置 |
| 点击当前相同级别（例如对 `H2` 点 `H2`） | 关闭浮层并归还焦点；核心层幂等返回 `false`，不标脏、不写撤销记录 |
| 处于 `Source` 源码模式 | 不渲染 `Hx` 徽标；切入源码模式时若浮层正开则自动关闭 |
| 标题位于窗口最底部或最左侧 | `snap_to_window_with_margin(px(6.0))` 自动将菜单推回可视窗口内，永不裁切 |
| 标题含行内格式、中文、Emoji 或末尾 `C#` | 仅替换 `marker_range`，正文内容与 UTF-8 字符边界零破坏 |

---

## 5. 验证与测试计划

1. **`zeroview-core` 单元测试（`crates/zeroview-core/src/lib.rs`）**：
   - `set_heading_at_line` 覆盖：`H2 -> H4`、`H3 -> H1`、`H2 -> 正文(0)`；
   - 同级幂等（`H2 -> H2` 返回 `false`，`is_dirty`、`edit_revision`、撤销栈不变）；
   - 光标在当前标题正文中间及非空选区时保持相对偏移；
   - 光标在其他行时修改远端标题（在光标之前/之后）精确保持原光标相对正文位置；
   - 中文、行内加粗/代码与末尾 `C#` 内容无损，单步 `undo()` 完整还原；
   - 对代码块内 `# 注释`、普通段落、越界行号与 `is_loading_full == true` 均返回 `false` 且文档/选区零改动。
2. **`zeroview-app` 无头单元测试（`crates/zeroview-app/src/panels.rs` 与 `app_state.rs`）**：
   - `resolve_heading_picker_key` 覆盖 `"1"`–`"6"`、`"0"`、`"up"`/`"down"` 首尾循环回绕、`"enter"`/`"space"`、`"escape"`（`Ignored`）、`has_alt_or_shift_or_fn == true` 过滤；
   - `should_apply_heading_level_picker_choice` 覆盖正常放行、不同 `doc_id` 拒绝、不同 `edit_revision` 拒绝、`is_loading_full` 拒绝。
3. **全量工作区与跨平台验收**：
   - `cargo test --workspace` 全部通过；
   - `cargo clippy --workspace --all-targets` 零错误、改动行零新增告警；
   - `cargo check -p zeroview-core -p zeroview-workspace -p zeroview-export` 针对 `x86_64-unknown-linux-gnu` 与 `x86_64-pc-windows-msvc` 零错误。
