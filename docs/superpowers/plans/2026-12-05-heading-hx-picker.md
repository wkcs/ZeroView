# ZeroView 标题 `Hx` 便捷级别选择器实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 为 ZeroView 所见即所得模式下的标题左侧外挂 `H1`–`H6` 徽标补齐整行零闪烁悬停显现、点击弹出纵向级别选择器（`H1`–`H6` + `正文段落`）、键盘快选流及核心原位无扰改级能力。

**Architecture:** 在 `zeroview-core` 新增 `Document::set_heading_at_line(line_idx, level) -> bool` 做精准前缀替换与选区偏移同步；在 `zeroview-app` 中由 `wrap_scroll_block` 为标题整行挂载 GPUI `.group(...)` 以消除 `8px` 槽隙闪烁，点击 `Hx` 后经 `EditorEvent::OpenHeadingLevelPicker` 交由顶层 `ActivePopover::HeadingLevelPicker`（`deferred + anchored + snap_to_window_with_margin`）承载纵向菜单、独立 `FocusHandle` 键盘快选与 `doc_id + edit_revision` 版本防错写守卫。

**Tech Stack:** Rust (`zeroview-core`、`zeroview-app`), GPUI `0.2.2`, 零新增第三方 crate。

## Global Constraints

- 所有代码注释与提交信息必须使用中文。
- 严格遵循设计规格 [2026-12-05-heading-hx-picker-design.md](file:///Volumes/nick-disk/projects/tools/ZeroView_2/docs/superpowers/specs/2026-12-05-heading-hx-picker-design.md)：不给普通正文段落加左外挂徽标、不新增与 `⌘=`/`⌘-` 冲突的快捷键、源码模式不渲染 `Hx` 徽标。
- 所有 `cargo` 命令在隔离 worktree 执行时复用主仓库构建缓存：`CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target`。
- 禁止引入新 crate，禁止新增 clippy 错误或改动行新告警，必须通过 `cargo test --workspace`、`cargo clippy --workspace --all-targets` 及 Linux (`x86_64-unknown-linux-gnu`) / Windows (`x86_64-pc-windows-msvc`) 无头编译校验。

---

## 文件结构与职责划分

| 任务 | 改动文件 | 职责 |
| :---: | :--- | :--- |
| **Task 1** | `crates/zeroview-core/src/document.rs`<br>`crates/zeroview-core/src/lib.rs` | 新增 `Document::set_heading_at_line(line_idx, level) -> bool` 与完备核心单测（原位改级、转正文、幂等、选区保持、单步撤销、只读/非标题守卫）。 |
| **Task 2** | `crates/zeroview-app/src/editor_view.rs`<br>`crates/zeroview-app/src/app_state.rs`<br>`crates/zeroview-app/src/panels.rs`<br>`crates/zeroview-app/src/actions.rs` | 标题行整行 `group_hover` 显现可点击 `Hx`、`HeadingLevelPickerRequest` / `EditorEvent::OpenHeadingLevelPicker`、顶层 `ActivePopover::HeadingLevelPicker`、统一 `set_active_popover` 生命周期清理、纵向菜单 UI、纯函数键盘快选与无头单测。 |

---

### Task 1: 核心层原位标题改级 API（`Document::set_heading_at_line`）

**Files:**
- Modify: `crates/zeroview-core/src/document.rs:1684-1705`
- Test: `crates/zeroview-core/src/lib.rs:2540-2564`

**Interfaces:**
- Consumes: `Document::blocks`（`BlockKind::Heading { level, marker_range, .. }`）、`Document::replace_range_with_selection`、`Document::is_loading_full`、`Selection`
- Produces: `pub fn Document::set_heading_at_line(&mut self, line_idx: usize, level: u8) -> bool`（`0` = 转为正文段落，`1..=6` = 设为对应级别，`>6` 钳位为 `6`；无变化或被守卫拦截时返回 `false`）

- [ ] **Step 1: 在 `crates/zeroview-core/src/lib.rs` 先编写失败的单元测试**

在 `crates/zeroview-core/src/lib.rs` 末尾测试模块中新增 `set_heading_at_line_updates_in_place_preserves_selection_and_guards_boundaries`：

```rust
    #[test]
    fn set_heading_at_line_updates_in_place_preserves_selection_and_guards_boundaries() {
        let src = "## Hello **C#** 世界\n\n普通正文\n\n```py\n# comment\n```\n\n### 远端标题\n";
        let mut doc = Document::from_markdown(src);
        let rev0 = doc.edit_revision;

        // 1. 同级幂等：H2 -> H2 不标脏、不递增 revision、不写入撤销栈
        assert!(!doc.set_heading_at_line(0, 2));
        assert!(!doc.is_dirty);
        assert_eq!(doc.edit_revision, rev0);
        assert!(!doc.can_undo());

        // 2. 光标在当前标题正文中间时修改级别：保持正文内相对位置不变
        let world_pos = doc.buffer.text().find("世界").unwrap();
        doc.selection = Selection::new(world_pos, world_pos + "世".len());
        assert!(doc.set_heading_at_line(0, 4));
        assert_eq!(doc.buffer.line_text(0), "#### Hello **C#** 世界");
        assert_eq!(doc.buffer.slice_string(doc.selection.range()), "世");
        assert!(doc.is_dirty);

        // 3. 单步撤销完整还原原文与选区
        assert!(doc.undo());
        assert_eq!(doc.buffer.line_text(0), "## Hello **C#** 世界");
        assert_eq!(doc.buffer.slice_string(doc.selection.range()), "世");

        // 4. 光标位于「普通正文」时修改前后远端标题：原光标相对正文位置完全不动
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
        // 修改光标之前的远端标题（第 0 行：## -> ######）
        assert!(doc.set_heading_at_line(0, 6));
        assert_eq!(doc.buffer.line_text(0), "###### Hello **C#** 世界");
        assert_eq!(
            doc.buffer
                .slice_string(doc.selection.head..doc.selection.head + "正文".len()),
            "正文"
        );

        // 5. 转为普通正文（level == 0）保留 C# 与行内格式，且支持越界钳位（9 -> H6）
        assert!(doc.set_heading_at_line(0, 0));
        assert_eq!(doc.buffer.line_text(0), "Hello **C#** 世界");
        // 已成普通段落后再次调用 set_heading_at_line 应安全拒绝
        assert!(!doc.set_heading_at_line(0, 2));
        // 越界级别 9 钳位到 6
        assert!(doc.set_heading_at_line(8, 9));
        assert_eq!(doc.buffer.line_text(8), "###### 远端标题");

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
```

- [ ] **Step 2: 运行定向测试确认红灯失败**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-core set_heading_at_line_updates_in_place_preserves_selection_and_guards_boundaries
```
Expected: FAIL（编译失败，提示 `no method named set_heading_at_line found for struct Document`）。

- [ ] **Step 3: 在 `crates/zeroview-core/src/document.rs` 实现 `Document::set_heading_at_line`**

紧接 `Document::set_heading`（约第 1702 行）新增：

```rust
    /// 原位修改指定标题行的级别（`0` = 转为普通正文，`1..=6` = 设为 H1..H6，支持单步撤销）。
    ///
    /// 仅替换行首 `marker_range` 并按字节差同步修正当前选区，因此修改当前标题时保留光标在正文内的
    /// 相对位置，修改非光标所在悬停标题时不跳走原光标。
    /// 若处于大文件首屏只读态、行号越界、目标行不是 `BlockKind::Heading` 或级别未变化则返回 `false`。
    pub fn set_heading_at_line(&mut self, line_idx: usize, level: u8) -> bool {
        if self.is_loading_full || line_idx >= self.buffer.len_lines() {
            return false;
        }
        let target_level = level.min(6);
        let Some((orig_level, marker_range)) = self.blocks.iter().find_map(|block| {
            if block.line_range.start == line_idx && block.line_range.end == line_idx + 1 {
                if let BlockKind::Heading {
                    level: orig_level,
                    marker_range,
                    ..
                } = &block.kind
                {
                    return Some((*orig_level, marker_range.clone()));
                }
            }
            None
        }) else {
            return false;
        };

        // 同级不标脏、不写入无意义的撤销记录
        if target_level != 0 && target_level == orig_level {
            return false;
        }

        let line_range = self.buffer.line_byte_range(line_idx);
        if marker_range.start < line_range.start
            || marker_range.start > marker_range.end
            || marker_range.end > line_range.end
            || !self.buffer.is_char_boundary(marker_range.start)
            || !self.buffer.is_char_boundary(marker_range.end)
        {
            return false;
        }

        let replacement = if target_level == 0 {
            String::new()
        } else {
            format!("{} ", "#".repeat(target_level as usize))
        };

        let delta = replacement.len() as isize - marker_range.len() as isize;
        let adjust_pos = |pos: usize| -> usize {
            if pos <= marker_range.start {
                pos
            } else if pos >= marker_range.end {
                (pos as isize + delta).max(0) as usize
            } else {
                marker_range.start + replacement.len()
            }
        };
        let adjusted_selection = Selection::new(
            adjust_pos(self.selection.anchor),
            adjust_pos(self.selection.head),
        );
        self.replace_range_with_selection(marker_range, &replacement, adjusted_selection);
        true
    }
```

- [ ] **Step 4: 运行测试与 clippy 确认绿灯通过**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-core
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo clippy -p zeroview-core --all-targets
```
Expected: 全部 `zeroview-core` 测试通过，0 errors。

- [ ] **Step 5: 提交 Task 1**

```bash
git add crates/zeroview-core/src/document.rs crates/zeroview-core/src/lib.rs
git commit -m "feat(core): 新增 Document::set_heading_at_line 支持原位修改标题级别并保留选区"
```

---

### Task 2: 编辑器 `Hx` 徽标悬停点击与顶层标题级别选择器（`zeroview-app`）

**Files:**
- Modify: `crates/zeroview-app/src/editor_view.rs:329-353, 1460-1545, 3655-3740, 4606-4692, 8204-8222, 8415-8440`
- Modify: `crates/zeroview-app/src/app_state.rs:1-15, 89-110, 200-220, 290-320, 665-690, 1265-1495, 2515-2645, 4185-4205, 4880-4955, 5350-5629`
- Modify: `crates/zeroview-app/src/panels.rs:1-15, 155-170, 1005-1065, 1130-1145, 1855-1870, 2100-2115, 2655-2670, 3190-3395, 4845-4915, 5700-5765`
- Modify: `crates/zeroview-app/src/actions.rs:180-188`（清理现已全平台使用的 `ShortcutHint::Heading4..6` 的 macOS `dead_code` 抑制属性）

**Interfaces:**
- Consumes: `Document::set_heading_at_line(&mut self, line_idx: usize, level: u8) -> bool`（Task 1）
- Produces:
  - `pub struct HeadingLevelPickerRequest { pub doc_id: u64, pub edit_revision: u64, pub line_idx: usize, pub current_level: u8, pub position: Point<Pixels> }`
  - `EditorEvent::OpenHeadingLevelPicker(HeadingLevelPickerRequest)`
  - `MarkdownEditor.heading_picker_line: Option<usize>`、`MarkdownEditor::set_heading_at_line(&mut self, line_idx: usize, level: u8, cx: &mut Context<Self>)`
  - `ActivePopover::HeadingLevelPicker(HeadingLevelPickerRequest)`、`PendingFocusTarget::HeadingLevelPicker`
  - `ZeroViewApp::set_active_popover`、`ZeroViewApp::dismiss_active_popover`、`ZeroViewApp::apply_heading_level_picker_choice`
  - `pub(crate) fn should_apply_heading_level_picker_choice(...) -> bool`
  - `pub(crate) enum HeadingPickerKeyAction`、`pub(crate) fn resolve_heading_picker_key(...) -> HeadingPickerKeyAction`
  - `ZeroViewApp::render_heading_level_picker_popover`

- [ ] **Step 1: 在 `panels.rs` 与 `app_state.rs` 先编写纯函数无头测试（TDD 红灯）**

在 `crates/zeroview-app/src/panels.rs` 底部 `#[cfg(test)] mod tests` 新增键盘快选映射单测：

```rust
    #[test]
    fn heading_picker_key_resolution_handles_digits_navigation_confirm_and_modifiers() {
        let count = HEADING_PICKER_ITEMS.len();
        assert_eq!(count, 7);

        // 数字 1..=6 与 0 无论单按还是配 Cmd/Ctrl 均直达对应级别
        assert_eq!(
            resolve_heading_picker_key("1", false, false, 0, count),
            HeadingPickerKeyAction::Apply(1)
        );
        assert_eq!(
            resolve_heading_picker_key("6", true, false, 0, count),
            HeadingPickerKeyAction::Apply(6)
        );
        assert_eq!(
            resolve_heading_picker_key("0", false, false, 2, count),
            HeadingPickerKeyAction::Apply(0)
        );
        assert_eq!(
            resolve_heading_picker_key("0", true, false, 2, count),
            HeadingPickerKeyAction::Apply(0)
        );

        // 带 Alt / Shift / Fn 修饰键一律忽略（避免误吃 Shift+1 等符号键）
        assert_eq!(
            resolve_heading_picker_key("1", false, true, 0, count),
            HeadingPickerKeyAction::Ignored
        );
        assert_eq!(
            resolve_heading_picker_key("up", false, true, 0, count),
            HeadingPickerKeyAction::Ignored
        );

        // 上下键支持首尾循环，但带 Cmd/Ctrl 时不劫持
        assert_eq!(
            resolve_heading_picker_key("up", false, false, 0, count),
            HeadingPickerKeyAction::Move(count - 1)
        );
        assert_eq!(
            resolve_heading_picker_key("down", false, false, count - 1, count),
            HeadingPickerKeyAction::Move(0)
        );
        assert_eq!(
            resolve_heading_picker_key("down", false, false, 2, count),
            HeadingPickerKeyAction::Move(3)
        );
        assert_eq!(
            resolve_heading_picker_key("up", true, false, 2, count),
            HeadingPickerKeyAction::Ignored
        );

        // Enter / Space 确认当前高亮项；带 Cmd/Ctrl 忽略
        assert_eq!(
            resolve_heading_picker_key("enter", false, false, 3, count),
            HeadingPickerKeyAction::ConfirmSelected
        );
        assert_eq!(
            resolve_heading_picker_key("space", false, false, 3, count),
            HeadingPickerKeyAction::ConfirmSelected
        );
        assert_eq!(
            resolve_heading_picker_key("enter", true, false, 3, count),
            HeadingPickerKeyAction::Ignored
        );

        // Escape 必须忽略，交由 ZeroViewApp::on_escape 关闭浮层并恢复编辑器焦点
        assert_eq!(
            resolve_heading_picker_key("escape", false, false, 1, count),
            HeadingPickerKeyAction::Ignored
        );
        assert_eq!(
            resolve_heading_picker_key("a", false, false, 1, count),
            HeadingPickerKeyAction::Ignored
        );
    }
```

在 `crates/zeroview-app/src/app_state.rs` 底部 `#[cfg(test)] mod tests` 新增版本守卫单测：

```rust
    #[test]
    fn heading_level_picker_apply_guard_rejects_stale_doc_revision_or_loading() {
        assert!(should_apply_heading_level_picker_choice(
            42, 7, 42, 7, false
        ));
        // 切换标签页（doc_id 变化）必须拒绝
        assert!(!should_apply_heading_level_picker_choice(
            42, 7, 43, 7, false
        ));
        // 文档已被后台编辑或重载（edit_revision 变化）必须拒绝
        assert!(!should_apply_heading_level_picker_choice(
            42, 7, 42, 8, false
        ));
        // 大文件首屏只读加载态必须拒绝
        assert!(!should_apply_heading_level_picker_choice(
            42, 7, 42, 7, true
        ));
    }
```

- [ ] **Step 2: 运行测试确认红灯失败**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-app heading_picker
```
Expected: FAIL（提示未定义 `HEADING_PICKER_ITEMS` / `resolve_heading_picker_key` / `should_apply_heading_level_picker_choice`）。

- [ ] **Step 3: 改造 `crates/zeroview-app/src/editor_view.rs`（事件、状态、整行 `group_hover` 与可点击 `Hx` 徽标）**

1. 在 `CodeLangPickerRequest` 之后新增请求类型与事件变体：

```rust
/// 请求在标题左侧 `Hx` 徽标处弹出顶层标题级别选择器。
#[derive(Clone, Debug, PartialEq)]
pub struct HeadingLevelPickerRequest {
    pub doc_id: u64,
    pub edit_revision: u64,
    pub line_idx: usize,
    pub current_level: u8,
    pub position: Point<Pixels>,
}
```

并在 `EditorEvent` 新增：
```rust
    /// 请求在标题左侧 `Hx` 徽标处弹出顶层标题级别选择器。
    OpenHeadingLevelPicker(HeadingLevelPickerRequest),
```

2. 在 `MarkdownEditor` 结构体新增字段 `pub heading_picker_line: Option<usize>`，并在 `MarkdownEditor::new` 中初始化为 `None`。

3. 在 `MarkdownEditor::open_code_lang_picker` / `set_code_block_language` 附近新增：

```rust
    /// 在标题 `Hx` 徽标点击处请求打开顶层标题级别选择器（先提交 IME 并清理表格/Mermaid 活跃态）。
    fn open_heading_level_picker(
        &mut self,
        line_idx: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.doc.is_loading_full || self.doc.view_mode != ViewMode::LivePreview {
            return;
        }
        let was_composing = self.commit_active_composition(false, cx);
        let had_table_cell = self.active_table_cell.take().is_some();
        let had_mermaid_active = self.mermaid_active.take().is_some();
        let had_mermaid_pan = self.mermaid_pan.take().is_some();
        let had_mermaid = had_mermaid_active || had_mermaid_pan;
        self.is_selecting = false;
        self.table_drag = None;
        self.link_press = None;
        self.pending_link_click = None;

        let Some(current_level) = self.doc.blocks.iter().find_map(|block| {
            if block.line_range.start == line_idx && block.line_range.end == line_idx + 1 {
                if let BlockKind::Heading { level, .. } = block.kind {
                    return Some(level);
                }
            }
            None
        }) else {
            if was_composing || had_table_cell || had_mermaid {
                cx.notify();
            }
            return;
        };

        cx.emit(EditorEvent::OpenHeadingLevelPicker(
            HeadingLevelPickerRequest {
                doc_id: self.doc.id,
                edit_revision: self.doc.edit_revision,
                line_idx,
                current_level,
                position,
            },
        ));
        if was_composing || had_table_cell || had_mermaid {
            cx.notify();
        }
    }

    /// 原位更新指定标题行的级别（供顶层标题级别选择器调用，不强行滚动视口回旧光标）。
    pub fn set_heading_at_line(&mut self, line_idx: usize, level: u8, cx: &mut Context<Self>) {
        if self.doc.is_loading_full {
            return;
        }
        let had_table_cell = self.active_table_cell.take().is_some();
        let was_composing = self.commit_active_composition(false, cx);
        let changed = self.doc.set_heading_at_line(line_idx, level);
        if changed {
            // 不强制将视口跳回旧光标，确保悬停修改远端标题时页面保持稳定。
            self.emit_document_changed(false, cx);
        } else if had_table_cell || was_composing {
            cx.notify();
        }
    }
```

4. 扩展 `wrap_scroll_block` 接受可选行级悬停分组 `row_group: Option<SharedString>`：

```rust
fn wrap_scroll_block(
    max_w: f32,
    row_group: Option<SharedString>,
    content: gpui::AnyElement,
) -> gpui::AnyElement {
    div()
        .w_full()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .justify_center()
        .when_some(row_group, |d, grp| d.group(grp))
        .child(
            div()
                .w(px(max_w.max(160.0)))
                .flex_shrink_0()
                .min_w_0()
                .flex()
                .flex_col()
                .child(content),
        )
        .into_any_element()
}
```

在 `MarkdownEditor::render` 组装 `scroll_children` 处（表格源码卡片传 `None`），对常规块：
```rust
let heading_row_group = (self.doc.view_mode == ViewMode::LivePreview)
    .then(|| {
        if matches!(block.kind, BlockKind::Heading { .. }) {
            Some(SharedString::from(format!(
                "heading-row-{}",
                block.line_range.start
            )))
        } else {
            None
        }
    })
    .flatten();
let block_el = self.render_block(ix, block, active_block, &mut pending, window, cx);
scroll_children.push(wrap_scroll_block(estimate_w, heading_row_group, block_el));
```

5. 升级 `render_block` 中 `BlockKind::Heading` 的左侧外挂 `Hx` 徽标（`editor_view.rs:4631-4670`）：

```rust
let is_live_preview = self.doc.view_mode == ViewMode::LivePreview;
let is_cursor_line = self.doc.cursor_line() == line_idx;
let is_picker_open = self.heading_picker_line == Some(line_idx);
let always_visible = is_cursor_line || is_picker_open;
let badge_interactive = !self.doc.is_loading_full;
let row_group = SharedString::from(format!("heading-row-{line_idx}"));
// 左侧外挂 H1–H6 徽标垂直居中对齐标题首行，不占正文宽度、不触发水平位移。
let badge_top =
    top_pad_px + ((base_sz * scale * self.config.line_height) - 18.0).max(0.0) * 0.5;
let badge_text_color = if is_picker_open {
    self.theme.colors.accent.gpui()
} else {
    self.theme.colors.syntax_marker.gpui()
};
let badge_bg_color = if is_picker_open {
    self.theme.colors.accent_soft.gpui()
} else {
    self.theme.colors.code_inline_bg.gpui().opacity(0.65)
};
let badge_hover_bg = self.theme.colors.accent_soft.gpui();
let badge_hover_fg = self.theme.colors.accent.gpui();
let badge_border = if is_picker_open {
    self.theme.colors.accent.gpui()
} else {
    self.theme.colors.border_subtle.gpui().opacity(0.0)
};
```

并用 `.when(is_live_preview, |d| { ... })` 挂载可交互 `Hx` 徽标：
```rust
.when(is_live_preview, |d| {
    d.child(
        div()
            .id(("heading-badge", line_idx))
            .absolute()
            .left(px(-34.0))
            .top(px(badge_top))
            .w(px(26.0))
            .h(px(18.0))
            .rounded(px(4.0))
            .bg(badge_bg_color)
            .border_1()
            .border_color(badge_border)
            .flex()
            .items_center()
            .justify_center()
            .font(mono_font)
            .text_size(px(10.5))
            .text_color(badge_text_color)
            .when(!always_visible, |b| {
                b.opacity(0.0)
                    .group_hover(row_group.clone(), |s| s.opacity(1.0))
            })
            .when(badge_interactive, |b| {
                b.cursor_pointer()
                    .hover(move |s| {
                        s.bg(badge_hover_bg)
                            .text_color(badge_hover_fg)
                            .border_color(badge_hover_fg.opacity(0.45))
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _window, cx| {
                        let anchor = point(ev.position().x, ev.position().y + px(8.0));
                        this.open_heading_level_picker(line_idx, anchor, cx);
                    }))
            })
            .child(format!("H{level}")),
    )
})
```

- [ ] **Step 4: 改造 `crates/zeroview-app/src/app_state.rs`（顶层状态、统一生命周期清理、焦点交付与落盘守卫）**

1. 引入 `HeadingLevelPickerRequest`；在 `ActivePopover` 增加 `HeadingLevelPicker(HeadingLevelPickerRequest)`；在 `PendingFocusTarget` 增加 `HeadingLevelPicker`。
2. 在 `ZeroViewApp` 结构体新增：
   - `pub(crate) heading_picker_focus: FocusHandle`（在 `ZeroViewApp::new` 中初始化为 `cx.focus_handle()`）
   - `pub(crate) heading_picker_selected: usize`（初始化为 `0`）
3. 将 `step_cyclic_selection` 可见性从 `fn` 改为 `pub(crate) fn` 供 `panels.rs` 复用。
4. 统一浮层状态切换与清理入口：

```rust
    /// 统一设置/替换当前顶层浮层，自动同步标题 `Hx` 激活态并清理失效的挂起焦点目标。
    pub(crate) fn set_active_popover(
        &mut self,
        next: Option<ActivePopover>,
        cx: &mut Context<Self>,
    ) {
        let prev_heading = match &self.active_popover {
            Some(ActivePopover::HeadingLevelPicker(req)) => Some((req.doc_id, req.line_idx)),
            _ => None,
        };
        let next_heading = match &next {
            Some(ActivePopover::HeadingLevelPicker(req)) => Some((req.doc_id, req.line_idx)),
            _ => None,
        };

        self.active_popover = next;

        if !matches!(self.active_popover, Some(ActivePopover::CodeLangPicker(_)))
            && self.pending_focus_input == Some(PendingFocusTarget::CodeLangPicker)
        {
            self.pending_focus_input = None;
        }
        if !matches!(
            self.active_popover,
            Some(ActivePopover::HeadingLevelPicker(_))
        ) && self.pending_focus_input == Some(PendingFocusTarget::HeadingLevelPicker)
        {
            self.pending_focus_input = None;
        }

        if prev_heading != next_heading {
            if let Some((old_doc_id, _)) = prev_heading {
                for tab in &self.tabs {
                    if tab.read(cx).doc.id == old_doc_id
                        && tab.read(cx).heading_picker_line.is_some()
                    {
                        tab.update(cx, |ed, cx| {
                            ed.heading_picker_line = None;
                            cx.notify();
                        });
                    }
                }
            }
            if let Some((new_doc_id, line_idx)) = next_heading {
                for tab in &self.tabs {
                    if tab.read(cx).doc.id == new_doc_id
                        && tab.read(cx).heading_picker_line != Some(line_idx)
                    {
                        tab.update(cx, |ed, cx| {
                            ed.heading_picker_line = Some(line_idx);
                            cx.notify();
                        });
                    }
                }
            }
        }
    }

    /// 关闭当前活动顶层浮层，并同步清理挂起焦点与标题 `Hx` 高亮态。
    pub(crate) fn dismiss_active_popover(&mut self, cx: &mut Context<Self>) {
        self.set_active_popover(None, cx);
    }

    /// 仅当当前活动浮层为文档绑定型选择器（代码语言 / 标题级别）且匹配可选 `doc_id` 时关闭之。
    fn dismiss_doc_bound_picker_if_matches(&mut self, doc_id: Option<u64>, cx: &mut Context<Self>) {
        let should_dismiss = match &self.active_popover {
            Some(ActivePopover::CodeLangPicker(req)) => {
                doc_id.is_none_or(|id| req.doc_id == id)
            }
            Some(ActivePopover::HeadingLevelPicker(req)) => {
                doc_id.is_none_or(|id| req.doc_id == id)
            }
            _ => false,
        };
        if should_dismiss {
            self.dismiss_active_popover(cx);
        }
    }
```

将 `app_state.rs` 与 `panels.rs` 中全部直接赋值 `self.active_popover = None` / `Some(...)` 替换为 `self.dismiss_active_popover(cx)` / `self.set_active_popover(Some(...), cx)`，并将 `dismiss_code_lang_picker_if_matches(...)` 统一替换为 `dismiss_doc_bound_picker_if_matches(..., cx)`。

5. 在 `push_tab` 的 `EditorEvent` 订阅中新增 `EditorEvent::OpenHeadingLevelPicker(req)` 分支：

```rust
            EditorEvent::OpenHeadingLevelPicker(req) => {
                if this.active_editor().as_ref() == Some(&ed) {
                    let item_count = crate::panels::HEADING_PICKER_ITEMS.len();
                    this.heading_picker_selected = (req.current_level.saturating_sub(1) as usize)
                        .min(item_count.saturating_sub(1));
                    this.set_active_popover(
                        Some(ActivePopover::HeadingLevelPicker(req.clone())),
                        cx,
                    );
                    this.pending_focus_editor = false;
                    this.pending_focus_input = Some(PendingFocusTarget::HeadingLevelPicker);
                    cx.notify();
                }
            }
```

6. 在 `ZeroViewApp::render` 的 `pending_focus_input` 分发中新增：

```rust
                PendingFocusTarget::HeadingLevelPicker => {
                    if matches!(
                        self.active_popover,
                        Some(ActivePopover::HeadingLevelPicker(_))
                    ) {
                        window.focus(&self.heading_picker_focus);
                    }
                }
```

7. 新增 `apply_heading_level_picker_choice` 与纯函数 `should_apply_heading_level_picker_choice`：

```rust
    /// 应用标题级别选择器的选定级别，关闭浮层并将焦点交还活动编辑器。
    pub fn apply_heading_level_picker_choice(
        &mut self,
        req: &HeadingLevelPickerRequest,
        level: u8,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_active_popover(cx);
        if let Some(ed) = self.active_editor() {
            let can_apply = {
                let doc = &ed.read(cx).doc;
                should_apply_heading_level_picker_choice(
                    req.doc_id,
                    req.edit_revision,
                    doc.id,
                    doc.edit_revision,
                    doc.is_loading_full,
                )
            };
            if can_apply {
                let line_idx = req.line_idx;
                ed.update(cx, |editor, cx| {
                    editor.set_heading_at_line(line_idx, level, cx);
                });
            }
        }
        if let Some(w) = window {
            self.pending_focus_editor = false;
            self.focus_active_editor(w, cx);
        } else {
            self.pending_focus_editor = true;
        }
        cx.notify();
    }
```

```rust
/// 标题级别选择器落盘前的一致性守卫：仅当活动文档身份、修订号匹配且非只读加载态时放行。
pub(crate) fn should_apply_heading_level_picker_choice(
    req_doc_id: u64,
    req_edit_revision: u64,
    active_doc_id: u64,
    active_edit_revision: u64,
    active_is_loading_full: bool,
) -> bool {
    !active_is_loading_full
        && req_doc_id == active_doc_id
        && req_edit_revision == active_edit_revision
}
```

- [ ] **Step 5: 改造 `crates/zeroview-app/src/panels.rs` 与 `actions.rs`（纵向轻量菜单、键盘快选纯函数与挂载）**

1. 在 `crates/zeroview-app/src/actions.rs` 清理 `ShortcutHint::Heading4..Heading6` 上多余的 `#[cfg_attr(target_os = "macos", allow(dead_code))]`（若全平台均已使用）。
2. 在 `crates/zeroview-app/src/panels.rs` 新增常量与键盘解析纯函数：

```rust
/// 标题 `Hx` 级别选择器的单个选项元数据。
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeadingPickerItem {
    /// 目标级别：`1..=6` 对应 `H1`–`H6`，`0` 对应普通正文段落。
    pub level: u8,
    /// 左侧紧凑徽标文字（`H1`..`H6` 或 `¶`）。
    pub badge: &'static str,
    /// 选项中文名称。
    pub label: &'static str,
    /// 右侧平台自适应快捷键提示。
    pub shortcut: ShortcutHint,
}

/// 标题级别选择器的固定有序选项列表（`H1`–`H6` + `正文段落`）。
pub(crate) const HEADING_PICKER_ITEMS: [HeadingPickerItem; 7] = [
    HeadingPickerItem {
        level: 1,
        badge: "H1",
        label: "一级标题",
        shortcut: ShortcutHint::Heading1,
    },
    HeadingPickerItem {
        level: 2,
        badge: "H2",
        label: "二级标题",
        shortcut: ShortcutHint::Heading2,
    },
    HeadingPickerItem {
        level: 3,
        badge: "H3",
        label: "三级标题",
        shortcut: ShortcutHint::Heading3,
    },
    HeadingPickerItem {
        level: 4,
        badge: "H4",
        label: "四级标题",
        shortcut: ShortcutHint::Heading4,
    },
    HeadingPickerItem {
        level: 5,
        badge: "H5",
        label: "五级标题",
        shortcut: ShortcutHint::Heading5,
    },
    HeadingPickerItem {
        level: 6,
        badge: "H6",
        label: "六级标题",
        shortcut: ShortcutHint::Heading6,
    },
    HeadingPickerItem {
        level: 0,
        badge: "¶",
        label: "正文段落",
        shortcut: ShortcutHint::Paragraph,
    },
];

/// 标题级别选择器键盘输入解析结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeadingPickerKeyAction {
    /// 移动键盘高亮至指定项索引。
    Move(usize),
    /// 直接应用指定级别（`0` = 正文，`1..=6` = `H1`–`H6`）。
    Apply(u8),
    /// 确认应用当前键盘高亮项。
    ConfirmSelected,
    /// 忽略该按键（不吞掉事件，允许如 `Escape` 冒泡）。
    Ignored,
}

/// 将标题级别选择器收到的按键映射为确定动作（纯函数，便于无头测试）。
pub(crate) fn resolve_heading_picker_key(
    key: &str,
    has_cmd_or_ctrl: bool,
    has_alt_or_shift_or_fn: bool,
    selected: usize,
    item_count: usize,
) -> HeadingPickerKeyAction {
    if has_alt_or_shift_or_fn {
        return HeadingPickerKeyAction::Ignored;
    }
    match key {
        "1" => return HeadingPickerKeyAction::Apply(1),
        "2" => return HeadingPickerKeyAction::Apply(2),
        "3" => return HeadingPickerKeyAction::Apply(3),
        "4" => return HeadingPickerKeyAction::Apply(4),
        "5" => return HeadingPickerKeyAction::Apply(5),
        "6" => return HeadingPickerKeyAction::Apply(6),
        "0" => return HeadingPickerKeyAction::Apply(0),
        _ => {}
    }
    if has_cmd_or_ctrl {
        return HeadingPickerKeyAction::Ignored;
    }
    match key {
        "up" => crate::app_state::step_cyclic_selection(selected, item_count, false)
            .map(|(next, _)| HeadingPickerKeyAction::Move(next))
            .unwrap_or(HeadingPickerKeyAction::Ignored),
        "down" => crate::app_state::step_cyclic_selection(selected, item_count, true)
            .map(|(next, _)| HeadingPickerKeyAction::Move(next))
            .unwrap_or(HeadingPickerKeyAction::Ignored),
        "enter" | "space" => HeadingPickerKeyAction::ConfirmSelected,
        _ => HeadingPickerKeyAction::Ignored,
    }
}
```

3. 在 `render_popover_overlay` 增加匹配分支：

```rust
                Some(ActivePopover::HeadingLevelPicker(req)) => {
                    Some(self.render_heading_level_picker_popover(req, cx))
                }
```

4. 新增 `render_heading_level_picker_popover`：

```rust
    /// 渲染标题左侧 `Hx` 触发的顶层纵向级别选择器（支持鼠标点选与 `1–6`/`0`/`↑`/`↓`/`Enter`/`Esc` 快选）。
    fn render_heading_level_picker_popover(
        &self,
        req: HeadingLevelPickerRequest,
        cx: &Context<Self>,
    ) -> AnyElement {
        let c = &self.theme.colors;
        let accent = c.accent.gpui();
        let accent_soft = c.accent_soft.gpui();
        let hover_bg = c.border_subtle.gpui();
        let text_primary = c.text_primary.gpui();
        let text_muted = c.text_muted.gpui();
        let badge_idle_bg = c.code_inline_bg.gpui().opacity(0.75);
        let item_count = HEADING_PICKER_ITEMS.len();
        let selected_ix = self
            .heading_picker_selected
            .min(item_count.saturating_sub(1));
        let position = req.position;
        let req_for_key = req.clone();

        let mut box_el = self
            .popup_menu_box("heading-level-picker", 204.0)
            .track_focus(&self.heading_picker_focus)
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(move |this, ev: &gpui::KeyDownEvent, window, cx| {
                let m = &ev.keystroke.modifiers;
                let has_cmd_or_ctrl = m.platform || m.control;
                let has_alt_or_shift_or_fn = m.alt || m.shift || m.function;
                match resolve_heading_picker_key(
                    ev.keystroke.key.as_str(),
                    has_cmd_or_ctrl,
                    has_alt_or_shift_or_fn,
                    this.heading_picker_selected,
                    HEADING_PICKER_ITEMS.len(),
                ) {
                    HeadingPickerKeyAction::Move(next) => {
                        cx.stop_propagation();
                        this.heading_picker_selected = next;
                        cx.notify();
                    }
                    HeadingPickerKeyAction::Apply(level) => {
                        cx.stop_propagation();
                        this.apply_heading_level_picker_choice(
                            &req_for_key,
                            level,
                            Some(window),
                            cx,
                        );
                    }
                    HeadingPickerKeyAction::ConfirmSelected => {
                        cx.stop_propagation();
                        let ix = this
                            .heading_picker_selected
                            .min(HEADING_PICKER_ITEMS.len().saturating_sub(1));
                        let level = HEADING_PICKER_ITEMS[ix].level;
                        this.apply_heading_level_picker_choice(
                            &req_for_key,
                            level,
                            Some(window),
                            cx,
                        );
                    }
                    HeadingPickerKeyAction::Ignored => {}
                }
            }));

        for (ix, item) in HEADING_PICKER_ITEMS.iter().enumerate() {
            // 在 H6 与「正文段落」之间放置视觉分割线
            if ix == 6 {
                box_el = box_el.child(self.menu_sep());
            }
            let is_current = item.level == req.current_level;
            let is_selected = ix == selected_ix;
            let req_click = req.clone();
            let target_level = item.level;

            box_el = box_el.child(
                div()
                    .id(("heading-picker-row", ix))
                    .w_full()
                    .h(px(28.0))
                    .flex_shrink_0()
                    .px_2()
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .when(is_selected, |d| d.bg(accent_soft))
                    .when(!is_selected, |d| d.hover(move |s| s.bg(hover_bg)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.apply_heading_level_picker_choice(
                            &req_click,
                            target_level,
                            Some(window),
                            cx,
                        );
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(24.0))
                                    .h(px(18.0))
                                    .rounded(px(3.0))
                                    .bg(if is_current {
                                        accent_soft
                                    } else {
                                        badge_idle_bg
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if is_current { accent } else { text_muted })
                                    .child(item.badge),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .when(is_current, |d| {
                                        d.font_weight(FontWeight::SEMIBOLD).text_color(accent)
                                    })
                                    .when(!is_current, |d| d.text_color(text_primary))
                                    .child(item.label),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .when(is_current, |d| d.child(ui_icon(UiIcon::Check, 12.0, accent)))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(text_muted)
                                    .child(shortcut_label(item.shortcut)),
                            ),
                    ),
            );
        }

        deferred(
            anchored()
                .position(position)
                .snap_to_window_with_margin(px(6.0))
                .child(box_el),
        )
        .into_any_element()
    }
```

- [ ] **Step 6: 运行全量测试、clippy 与跨平台交叉编译验证**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test --workspace
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo clippy --workspace --all-targets
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo check -p zeroview-core -p zeroview-workspace -p zeroview-export --target x86_64-unknown-linux-gnu
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo check -p zeroview-core -p zeroview-workspace -p zeroview-export --target x86_64-pc-windows-msvc
```
Expected:
- `cargo test --workspace`：全量通过（含 Task 1 & Task 2 新增单测）；
- `cargo clippy --workspace --all-targets`：0 errors，改动行 0 新增 warning；
- Linux & Windows 无头交叉编译：0 errors。

- [ ] **Step 7: 提交 Task 2**

```bash
git add crates/zeroview-app/src/editor_view.rs crates/zeroview-app/src/app_state.rs crates/zeroview-app/src/panels.rs crates/zeroview-app/src/actions.rs
git commit -m "feat(app): 实现标题 Hx 悬停显现与顶层可键盘快选的级别选择器"
```
