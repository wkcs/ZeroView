# ZeroView 正文编辑区内容块拖动重排实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在 ZeroView 实时预览模式（`ViewMode::LivePreview`）下实现正文编辑区语义内容块（及跨块选区）的左侧六点手柄拖动重排，配合双空槽总高守恒挤压动画、紧凑悬浮预览条、视口边缘自动滚动与单步原子撤销/重做。

**Architecture:** 在 `zeroview-core/src/reorder.rs` 扩展语义内容块归并、跨块选区扩展与规范化投放边界计算，并在 `Document::move_editor_block_range` 直接复用既有的 `plan_move_line_range` 与 `replace_range_with_selection` 原子提交；在 `zeroview-app` 新建高内聚模块 `block_drag.rs` 承载状态机、去抖命中、双空槽总高守恒步进与左槽/空槽/悬浮卡片渲染，对 `editor_view.rs` 与 `app_state.rs` 做最小钩子接入与全窗口鼠标/生命周期转发。

**Tech Stack:** Rust（workspace: `zeroview-core`, `zeroview-app`）、GPUI `0.2.2`、`ropey`、零新增第三方 crate。

## Global Constraints

- 所有对话、文档、代码注释及 commit 信息均使用中文。
- 零新增第三方 crate 依赖；保持 `cargo clippy --workspace --all-targets` 零错误且在所有改动文件/改动行中零新增警告。
- 所有正文搬移均走 `Document::replace_range_with_selection`，保证单步 `⌘Z` / `⇧⌘Z` 撤销重做、`dirty` 标记维护与增量/全量解析一致性；绝不自动改写标题级别或列表标号。
- 仅在 `ViewMode::LivePreview` 启用块拖动手柄，源码模式（`ViewMode::Source`）与大文件首屏只读加载态（`is_loading_full`）严格隐藏并禁用；文首 `Frontmatter` 固定钉死，不可拖动且禁止投放到其上方。
- 激活阈值 `BLOCK_DRAG_ACTIVATE_DISTANCE = 4.0` px，落位空槽展开高度 `BLOCK_DROP_SLOT_HEIGHT = 34.0` px，边缘自动滚动热区 `BLOCK_DRAG_AUTOSCROLL_EDGE = 44.0` px；拖动激活期间暂停 `VirtualScrollModel` 实测高度回写（`observe_heights = false`）。
- 严格遵循 TDD（先写失败测试 → 验证失败 → 最小实现 → 验证通过 → 提交），直接工作在 `main` 分支（用户已确认）。
- 参考设计规格：[docs/superpowers/specs/2026-12-06-editor-block-drag-reorder-design.md](file:///Volumes/nick-disk/projects/tools/ZeroView_2/docs/superpowers/specs/2026-12-06-editor-block-drag-reorder-design.md)。

---

## 文件职责映射

- Modify: `crates/zeroview-core/src/reorder.rs` — 为 `LineRangeMovePlan` 增加 `new_moved_end_byte`；新增 `EditorDragKind` / `EditorDragUnit` / `EditorDragSource` / `EditorDropItem` / `EditorBlockDropTarget` / `EditorBlockMoveOutcome` 及语义块归并、跨块选区扩展、合法投放单元构建、规范化落点与轻量预览纯函数。
- Modify: `crates/zeroview-core/src/document.rs` — 新增 `Document::move_editor_block_range`，执行 `Frontmatter` / `is_loading_full` 保护、选区保留/折叠与单步撤销提交。
- Modify: `crates/zeroview-core/src/lib.rs` — 导出新增 `reorder` 公共 API，并补充 `Document::move_editor_block_range` 端到端单测。
- Create: `crates/zeroview-app/src/block_drag.rs` — 独立模块：正文块拖动状态机数据结构（`BlockDrag`、`BlockGapAnim`、`BlockSettle`）、去抖基准命中、双空槽总高守恒动画、边缘自动滚动、提交版本守卫、各块手柄左槽定位、块摘要提取与 GPUI 渲染辅助函数及单测。
- Modify: `crates/zeroview-app/src/main.rs` — 注册 `mod block_drag;`。
- Modify: `crates/zeroview-app/src/editor_view.rs` — 接入 `block_drag` / `block_settle` / `hovered_drag_unit_head` / `hovered_grip_range` 字段、`Hx` 徽标左槽协调、在 `wrap_scroll_block` 挂载左槽 `⋮⋮` 手柄、在 `render` 中插入双空槽与暂停 `observe_heights`、实现拖动状态机方法与生命周期清理。
- Modify: `crates/zeroview-app/src/app_state.rs` — 全窗口 `on_app_mouse_move`、`on_app_mouse_up`、`on_escape` 与标签页切换/关闭时的正文块拖动转发与清理。

---

### Task 1: 核心层语义块归并、选区扩展与投放边界（`zeroview-core/src/reorder.rs`）

**Files:**
- Modify: `crates/zeroview-core/src/reorder.rs:29-585`
- Modify: `crates/zeroview-core/src/lib.rs:44-49`

**Interfaces:**
- Consumes: `TextBuffer`、`Selection`、`MarkdownBlock`、`BlockKind`、既有 `plan_move_line_range`、`is_block_aligned_line`、`content_line_count`、`trim_trailing_blank_lines`、`skip_leading_blank_lines`
- Produces:
  - `LineRangeMovePlan { replace_byte_range, replacement, new_moved_start_byte, new_moved_end_byte }`
  - `EditorDragKind`、`EditorDragUnit`、`EditorDragSource`、`EditorDropItem`、`EditorBlockDropTarget`、`EditorBlockMoveOutcome`
  - `pub fn frontmatter_end_line(blocks: &[MarkdownBlock]) -> usize`
  - `pub fn editor_drag_unit_at_block(blocks: &[MarkdownBlock], block_ix: usize) -> Option<EditorDragUnit>`
  - `pub fn resolve_editor_drag_source(buffer: &TextBuffer, blocks: &[MarkdownBlock], block_ix: usize, selection: &Selection) -> Option<EditorDragSource>`
  - `pub fn build_editor_drop_items(blocks: &[MarkdownBlock], max_list_split_indent: usize) -> Vec<EditorDropItem>`
  - `pub fn normalize_editor_drop_target(buffer: &TextBuffer, drop_items: &[EditorDropItem], item_ix: usize, after: bool) -> Option<EditorBlockDropTarget>`
  - `pub fn preview_editor_block_move(buffer: &TextBuffer, blocks: &[MarkdownBlock], src_line_range: Range<usize>, insert_line: usize) -> bool`

- [ ] **Step 1: 在 `crates/zeroview-core/src/reorder.rs` 末尾 `mod tests` 中先编写失败测试**

覆盖全部 12 种 `BlockKind` 语义块归并、嵌套/松散列表父子树 vs 子项独立抓取、跨块选区扩展（含末尾 `\n` 整行边界与裁剪 `Frontmatter`）、规范化投放落点去重、`preview_editor_block_move` 边界守卫以及 `LineRangeMovePlan::new_moved_end_byte`：

```rust
    #[test]
    fn editor_drag_unit_groups_paragraphs_quotes_nested_lists_and_rejects_frontmatter_or_blank() {
        let src = "\
---
title: demo
---

# 标题一

第一段第一行
第一段第二行

> 引用第一行
> 引用第二行

- 父项 A
  - 子项 A1

  - 子项 A2
- 父项 B

```rust
let x = 1;
```

| A | B |
| --- | --- |
| 1 | 2 |

---
";
        let doc = Document::new(1, src, None);
        // Frontmatter 与 BlankLine 不可拖动
        assert!(editor_drag_unit_at_block(&doc.blocks, 0).is_none());
        assert_eq!(frontmatter_end_line(&doc.blocks), 3);
        let blank_ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, BlockKind::BlankLine))
            .unwrap();
        assert!(editor_drag_unit_at_block(&doc.blocks, blank_ix).is_none());

        // 标题为单行独立单元
        let h1_ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, BlockKind::Heading { .. }))
            .unwrap();
        let h1_unit = editor_drag_unit_at_block(&doc.blocks, h1_ix).unwrap();
        assert_eq!(h1_unit.block_range, h1_ix..(h1_ix + 1));
        assert_eq!(h1_unit.kind, EditorDragKind::Heading(1));

        // 连续两行普通段落合并为同一单元，点击第 2 行也反查到同一完整区间
        let p1_ix = doc
            .blocks
            .iter()
            .position(|b| doc.buffer.line_text(b.line_range.start) == "第一段第一行")
            .unwrap();
        let p_from_first = editor_drag_unit_at_block(&doc.blocks, p1_ix).unwrap();
        let p_from_second = editor_drag_unit_at_block(&doc.blocks, p1_ix + 1).unwrap();
        assert_eq!(p_from_first, p_from_second);
        assert_eq!(p_from_first.block_range, p1_ix..(p1_ix + 2));
        assert_eq!(p_from_first.kind, EditorDragKind::Paragraph);

        // 连续两行引用合并为同一单元
        let q1_ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, BlockKind::Blockquote { .. }))
            .unwrap();
        let q_unit = editor_drag_unit_at_block(&doc.blocks, q1_ix).unwrap();
        assert_eq!(q_unit.block_range, q1_ix..(q1_ix + 2));
        assert_eq!(q_unit.kind, EditorDragKind::Blockquote);

        // 嵌套松散列表：父项 A 吸收子项 A1、夹杂空行、子项 A2，但止步于同级父项 B
        let parent_a_ix = doc
            .blocks
            .iter()
            .position(|b| doc.buffer.line_text(b.line_range.start) == "- 父项 A")
            .unwrap();
        let parent_b_ix = doc
            .blocks
            .iter()
            .position(|b| doc.buffer.line_text(b.line_range.start) == "- 父项 B")
            .unwrap();
        let parent_a_unit = editor_drag_unit_at_block(&doc.blocks, parent_a_ix).unwrap();
        assert_eq!(parent_a_unit.block_range, parent_a_ix..parent_b_ix);
        assert_eq!(parent_a_unit.list_indent, Some(0));

        // 子项 A1 自身可独立抓取（不含夹杂空行与同级子项 A2）
        let child_a1_ix = parent_a_ix + 1;
        let child_a1_unit = editor_drag_unit_at_block(&doc.blocks, child_a1_ix).unwrap();
        assert_eq!(child_a1_unit.block_range, child_a1_ix..(child_a1_ix + 1));
        assert_eq!(child_a1_unit.list_indent, Some(2));
    }

    #[test]
    fn resolve_editor_drag_source_expands_multiline_selection_and_trims_frontmatter() {
        let src = "\
---
k: v
---

段落一第一行
段落一第二行

段落二

段落三
";
        let doc = Document::new(1, src, None);
        let p1_ix = doc
            .blocks
            .iter()
            .position(|b| doc.buffer.line_text(b.line_range.start) == "段落一第一行")
            .unwrap();
        let p2_ix = doc
            .blocks
            .iter()
            .position(|b| doc.buffer.line_text(b.line_range.start) == "段落二")
            .unwrap();
        let p3_ix = doc
            .blocks
            .iter()
            .position(|b| doc.buffer.line_text(b.line_range.start) == "段落三")
            .unwrap();

        // 1. 选区位于段落三，但抓的是段落一：不劫持选区，仅拖段落一
        let p3_range = doc.blocks[p3_ix].range.clone();
        let sel_p3 = crate::Selection::new(p3_range.start, p3_range.end);
        let src_single = resolve_editor_drag_source(&doc.buffer, &doc.blocks, p1_ix, &sel_p3).unwrap();
        assert!(!src_single.from_selection);
        assert_eq!(src_single.unit_count, 1);
        assert_eq!(src_single.block_range, p1_ix..(p1_ix + 2));

        // 2. 选区从 Frontmatter 中部拉到段落二末尾（含行尾换行符停在下一行行首）：自动裁掉 Frontmatter，且不误吞段落三
        let sel_end_with_nl = doc.buffer.line_full_byte_range(doc.blocks[p2_ix].line_range.start).end;
        let sel_cross = crate::Selection::new(4, sel_end_with_nl);
        let src_multi =
            resolve_editor_drag_source(&doc.buffer, &doc.blocks, p2_ix, &sel_cross).unwrap();
        assert!(src_multi.from_selection);
        assert_eq!(src_multi.unit_count, 2);
        assert_eq!(src_multi.block_range, p1_ix..(p2_ix + 1));
    }

    #[test]
    fn drop_items_and_preview_enforce_frontmatter_list_subtree_and_canonical_boundaries() {
        let src = "\
---
k: v
---

段落一

- 父项 A
  - 子项 A1
  - 子项 A2
- 父项 B
";
        let doc = Document::new(1, src, None);
        // 顶层拖动（max_list_split_indent = 0）：父项 A 与子项 A1/A2 保持整体不拆开
        let top_items = build_editor_drop_items(&doc.blocks, 0);
        assert_eq!(top_items.len(), 3); // 段落一、父项 A 子树、父项 B
        assert_eq!(top_items[0].line_range, 4..5);
        assert_eq!(top_items[1].line_range, 6..9);
        assert_eq!(top_items[2].line_range, 9..10);

        // After(0) 与 Before(1) 规范化为完全相同的非空边界（避免交界闪烁与空行叠加）
        let after_0 = normalize_editor_drop_target(&doc.buffer, &top_items, 0, true).unwrap();
        let before_1 = normalize_editor_drop_target(&doc.buffer, &top_items, 1, false).unwrap();
        assert_eq!(after_0, before_1);
        assert_eq!(after_0.insert_line, 6);

        // 末项 After 锚点落在末尾哨兵 BlankLine 之前
        let after_last = normalize_editor_drop_target(&doc.buffer, &top_items, 2, true).unwrap();
        assert_eq!(after_last.insert_line, 10);
        assert_eq!(after_last.gap_before_block, top_items[2].block_range.end);

        // 禁止投放到 Frontmatter 上方（line 0）或紧邻原位（no-op）
        assert!(!preview_editor_block_move(&doc.buffer, &doc.blocks, 6..9, 0));
        assert!(!preview_editor_block_move(&doc.buffer, &doc.blocks, 6..9, 6));
        assert!(!preview_editor_block_move(&doc.buffer, &doc.blocks, 6..9, 9));
        // 合法：父项 A 子树拖到段落一之前（line 4）或父项 B 之后（line 10）
        assert!(preview_editor_block_move(&doc.buffer, &doc.blocks, 6..9, 4));
        assert!(preview_editor_block_move(&doc.buffer, &doc.blocks, 6..9, 10));

        // 缩进子项拖动（max_list_split_indent = 2）：允许在子项 A1 与子项 A2 之间投放
        let nested_items = build_editor_drop_items(&doc.blocks, 2);
        assert_eq!(nested_items.len(), 5); // 段落一、父项 A、子项 A1、子项 A2、父项 B
        assert!(preview_editor_block_move(&doc.buffer, &doc.blocks, 7..8, 9));
    }
```

- [ ] **Step 2: 运行单测确认编译失败（TDD 红灯）**

Run: `cargo test -p zeroview-core editor_drag_unit`
Expected: FAIL（新增类型与函数尚未定义）

- [ ] **Step 3: 实现 `reorder.rs` 新增类型与纯函数，并在 `lib.rs` 导出**

在 `crates/zeroview-core/src/reorder.rs` 中：
1. 引入 `use crate::buffer::{Selection, TextBuffer};`；
2. 给 `LineRangeMovePlan` 增加 `pub new_moved_end_byte: usize`，并在 `plan_move_line_range` 的三个返回分支（`make_in_place`、向上搬移、向下搬移）分别填为 `new_moved_start_byte + moved_core.len()`；
3. 实现 `EditorDragKind`、`EditorDragUnit`、`EditorDragSource`、`EditorDropItem`、`EditorBlockDropTarget`、`EditorBlockMoveOutcome`；
4. 实现 `frontmatter_end_line`、`block_drag_kind`、`editor_drag_unit_at_block`、`resolve_editor_drag_source`、`build_editor_drop_items`、`normalize_editor_drop_target`、`preview_editor_block_move`（注意处理：空文档、尾随空行、全空行选区、`Frontmatter` 行区间保护、`list_subtree_end_block` 对松散嵌套列表空行的向前窥探且绝不吞入尾部外部空行）；
5. 在 `crates/zeroview-core/src/lib.rs` 的 `pub use reorder::{ ... };` 导出以上所有新增类型与公开函数。

- [ ] **Step 4: 运行测试验证绿灯并通过 clippy**

Run: `cargo test -p zeroview-core && cargo clippy -p zeroview-core --all-targets`
Expected: 全部测试通过，新增代码零 clippy 警告。

- [ ] **Step 5: 提交 Task 1**

```bash
git add crates/zeroview-core/src/reorder.rs crates/zeroview-core/src/lib.rs
git commit -m "feat(core): 新增正文语义内容块归并、跨块选区扩展与投放边界规划"
```

---

### Task 2: 文档原子块搬移方法 `Document::move_editor_block_range`（`zeroview-core/src/document.rs`）

**Files:**
- Modify: `crates/zeroview-core/src/document.rs:4-11`、`1795-1825`
- Modify: `crates/zeroview-core/src/lib.rs`（末尾 `mod tests`）

**Interfaces:**
- Consumes: `EditorBlockMoveOutcome`、`frontmatter_end_line`、`plan_move_line_range`、`Document::replace_range_with_selection`
- Produces: `pub fn Document::move_editor_block_range(&mut self, src_line_range: Range<usize>, insert_line: usize, preserve_selection: bool) -> Option<EditorBlockMoveOutcome>`

- [ ] **Step 1: 在 `crates/zeroview-core/src/lib.rs` 末尾 `mod tests` 先编写失败测试**

覆盖单块上下搬移、多块选区搬移与选区保留、单步 Undo/Redo 完整还原文本/选区/`dirty`/增量解析一致性，以及 `is_loading_full` 与 `Frontmatter` 保护：

```rust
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
        assert!(doc.buffer.slice_string(out.new_start_byte..out.new_end_byte).starts_with("```rust"));
        assert!(out.new_block_start < out.new_block_end);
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
```

- [ ] **Step 2: 运行测试确认失败（TDD 红灯）**

Run: `cargo test -p zeroview-core document_move_editor_block_range`
Expected: FAIL（`move_editor_block_range` 尚未定义）

- [ ] **Step 3: 在 `crates/zeroview-core/src/document.rs` 实现 `Document::move_editor_block_range`**

```rust
    /// 原子搬移正文语义内容块区间 `src_line_range` 至逻辑行边界 `insert_line`（支持单步撤销与选区保真）。
    ///
    /// 严格保护文首 `Frontmatter` 与只读首屏加载态；当 `preserve_selection` 为 `true` 时保留搬移后的整段选区。
    pub fn move_editor_block_range(
        &mut self,
        src_line_range: Range<usize>,
        insert_line: usize,
        preserve_selection: bool,
    ) -> Option<EditorBlockMoveOutcome> {
        if self.is_loading_full {
            return None;
        }
        let fm_end = frontmatter_end_line(&self.blocks);
        if src_line_range.start < fm_end || insert_line < fm_end {
            return None;
        }
        let plan =
            plan_move_line_range(&self.buffer, &self.blocks, src_line_range, insert_line, None)?;
        let new_start_byte = plan.new_moved_start_byte;
        let new_end_byte = plan.new_moved_end_byte;
        let next_sel = if preserve_selection && new_end_byte > new_start_byte {
            Selection::new(new_start_byte, new_end_byte)
        } else {
            Selection::collapsed(new_start_byte)
        };
        self.replace_range_with_selection(plan.replace_byte_range, &plan.replacement, next_sel);

        let start_line = self.buffer.byte_to_line(new_start_byte);
        let end_probe = if new_end_byte > new_start_byte {
            self.buffer.prev_grapheme(new_end_byte)
        } else {
            new_start_byte
        };
        let end_line = self.buffer.byte_to_line(end_probe);
        let new_block_start = self
            .blocks
            .partition_point(|b| b.line_range.end <= start_line)
            .min(self.blocks.len().saturating_sub(1));
        let new_block_end = (self
            .blocks
            .partition_point(|b| b.line_range.start <= end_line))
        .max(new_block_start.saturating_add(1))
        .min(self.blocks.len());

        Some(EditorBlockMoveOutcome {
            new_start_byte,
            new_end_byte,
            new_block_start,
            new_block_end,
        })
    }
```

- [ ] **Step 4: 运行测试并校验 clippy**

Run: `cargo test -p zeroview-core && cargo clippy -p zeroview-core --all-targets`
Expected: 全部通过，零新增警告。

- [ ] **Step 5: 提交 Task 2**

```bash
git add crates/zeroview-core/src/document.rs crates/zeroview-core/src/lib.rs
git commit -m "feat(core): 新增 Document::move_editor_block_range 支持正文块原子搬移与选区保真"
```

---

### Task 3: 应用层正文块拖动独立模块（`crates/zeroview-app/src/block_drag.rs`）

**Files:**
- Create: `crates/zeroview-app/src/block_drag.rs`
- Modify: `crates/zeroview-app/src/main.rs:1-20`

**Interfaces:**
- Consumes: `zeroview_core::{BlockKind, EditorBlockDropTarget, EditorDragKind, EditorDragSource, EditorDropItem, MarkdownBlock, TextBuffer, ViewMode, normalize_editor_drop_target}`、`zeroview_theme::ThemeColors`、`crate::theme_ext::RgbaExt`
- Produces:
  - 常量：`BLOCK_DRAG_ACTIVATE_DISTANCE` (`4.0`)、`BLOCK_DROP_SLOT_HEIGHT` (`34.0`)、`BLOCK_DRAG_AUTOSCROLL_EDGE` (`44.0`)
  - 类型：`BlockGapAnim`、`BlockDrag`、`BlockSettle`、`VisibleDropItemGeometry`、`BlockDropHit`、`BlockHandleLayout`
  - 纯函数：`should_commit_block_drag`、`hit_test_editor_block_drop`、`compute_block_drag_autoscroll_delta`、`editor_drag_kind_label`、`extract_block_drag_summary`、`block_handle_layout`
  - 渲染辅助：`build_block_grip_dots`、`render_block_drag_gap_slot`、`render_block_drag_ghost`

- [ ] **Step 1: 创建 `crates/zeroview-app/src/block_drag.rs`（含完整状态结构、纯函数、GPUI 渲染辅助与全套单测），并在 `main.rs` 注册 `mod block_drag;`**

在 `crates/zeroview-app/src/main.rs` 中按字母序加入 `mod block_drag;`。

在 `crates/zeroview-app/src/block_drag.rs` 中实现：
1. **`BlockGapAnim`**：
   - `set_target(&mut self, next_anchor: Option<usize>) -> bool`（若锚点变化并需要排帧返回 `true`；支持 `opening`/`closing` 互换防重开跳变、总高守恒 `opening_h + closing_h == BLOCK_DROP_SLOT_HEIGHT`）；
   - `step(&mut self) -> bool`（每帧按 `0.65` 衰减，严格守恒 `opening_h + closing_h == BLOCK_DROP_SLOT_HEIGHT`，收敛至 `< 0.5px` 时吸附终态并返回是否还需续帧）；
   - `height_before(&self, block_ix: usize) -> f32`（累加所有满足 `anchor <= block_ix` 的活跃空槽高度，供去抖基准坐标还原）；
   - `slots_at(&self, anchor_ix: usize) -> (Option<f32>, Option<f32>)`（返回挂载在该锚点的 `(closing_h, opening_h)`）。
2. **`hit_test_editor_block_drop`**：
   - 输入指针 `(pointer_x, pointer_y)`、视口 `(vp_left, vp_right, vp_top, vp_bottom)`、`visible_items: &[VisibleDropItemGeometry]`、`drop_items: &[EditorDropItem]`、`gap_anim: &BlockGapAnim`、`buffer: &TextBuffer`、`is_valid: impl Fn(usize) -> bool`；
   - 返回 `BlockDropHit { target: Option<EditorBlockDropTarget>, in_cancel_zone: bool }`；
   - 横/纵超出视口 `±48px` 时返回 `in_cancel_zone: true, target: None`；
   - 视口内先按 `gap_anim.height_before(item.block_start)` 扣除临时空槽高度，用中线判定 `Before`/`After`，调用 `normalize_editor_drop_target` 规范化后过 `is_valid(t.insert_line)`；无变化返回 `in_cancel_zone: false, target: None`。
3. **`compute_block_drag_autoscroll_delta`**：
   - 位于横向容差 `vp_left - 48.0 ..= vp_right + 48.0` 且纵向在取消区外时，顶/底 `44px` 热区线性插值 `4.0..=18.0 px/帧`，受 `scroll_offset_y` / `max_scroll_y` 边界钳位；取消区外返回 `0.0`。
4. **`should_commit_block_drag`**：
   - 校验 `drag_doc_id == cur_doc_id && drag_rev == cur_rev && !is_loading_full && view_mode == ViewMode::LivePreview`。
5. **`block_handle_layout(block: &MarkdownBlock, base_sz: f32, line_height: f32) -> BlockHandleLayout`**：
   - `Heading { level, .. }` → `left: -46.0, width: 14.0, height: 18.0, top: top_pad_px + ((base_sz * scale * line_height) - 18.0).max(0.0) * 0.5`（与 `Hx` 徽标严格同基线）；
   - `Table` → `left: -38.0, width: 18.0, height: 20.0, top: 10.0`（避开 `tbl-row-grip` 的 `[-17, -1]`）；
   - `CodeBlock` / `MathBlock` / `HtmlBlock` / `ImageBlock` → `left: -26.0, width: 18.0, height: 20.0, top: 10.0`;
   - 其余块（`Paragraph` / `Blockquote` / `ListItem` / `ThematicBreak`）→ `left: -26.0, width: 18.0, height: 20.0, top: ((base_sz * line_height) - 20.0).max(0.0) * 0.5 + 2.0`。
6. **`editor_drag_kind_label`** 与 **`extract_block_drag_summary`**（按 UTF-8 字符安全截断至 28 字符，去掉首行 Markdown 装饰符如 `#`/`>`/`-`，代码块显示语言名，表格显示行列数，分割线显示 `分割线`）。
7. **GPUI 渲染辅助**：
   - `build_block_grip_dots(dot_color: Hsla)`（2×3 精巧六点）；
   - `render_block_drag_gap_slot(max_w: f32, height: f32, is_opening: bool, colors: &ThemeColors)`（居中对齐正文栏宽 `max_w`，`opening` 在 `h >= 12.0` 时渲染主题色圆角虚/实框 + 左侧指示条 + 「落在此处」，`closing` 渲染纯净平滑收缩留白）；
   - `render_block_drag_ghost(drag: &BlockDrag, in_cancel_zone: bool, viewport: Size<Pixels>, colors: &ThemeColors)`（`deferred(...).with_priority(2)` 顶层阴影悬浮条，含类型徽标、摘要、`+N 块` 与 `落在此处` / `原位` / `松手取消` 状态徽标）。
8. **模块内 `#[cfg(test)] mod tests`**：
   - `gap_anim_conserves_total_height_across_transitions_and_converges`
   - `hit_test_debias_strips_active_gap_and_distinguishes_cancel_vs_noop`
   - `autoscroll_delta_scales_in_hot_zones_and_stops_at_limits_or_cancel_zone`
   - `should_commit_guard_and_summary_utf8_truncation`
   - `block_handle_layout_avoids_heading_badge_and_table_row_grip`

- [ ] **Step 2: 运行单测并验证 clippy**

Run: `cargo test -p zeroview-app block_drag && cargo clippy -p zeroview-app --all-targets`
Expected: 全部 `block_drag` 单测通过，零错误、零新增 clippy 警告。

- [ ] **Step 3: 提交 Task 3**

```bash
git add crates/zeroview-app/src/block_drag.rs crates/zeroview-app/src/main.rs
git commit -m "feat(app): 新增正文块拖动状态机、去抖命中与双空槽守恒动画模块"
```

---

### Task 4: 正文编辑器与顶层应用集成、左槽手柄接入与生命周期互斥（`editor_view.rs` & `app_state.rs`）

**Files:**
- Modify: `crates/zeroview-app/src/editor_view.rs`
- Modify: `crates/zeroview-app/src/app_state.rs`

**Interfaces:**
- Consumes: Task 1–3 在 `zeroview-core` 与 `crate::block_drag` 提供的全部 API
- Produces:
  - `MarkdownEditor::handle_block_drag_move(&mut self, pointer: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> bool`
  - `MarkdownEditor::finish_block_drag(&mut self, pointer: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>)`
  - `MarkdownEditor::cancel_block_drag(&mut self, cx: &mut Context<Self>) -> bool`
  - `MarkdownEditor::clear_block_drag_state(&mut self)`（供切标签页、重载、切模式、大纲拖动、Undo/Redo 清理）

- [ ] **Step 1: 在 `MarkdownEditor` 结构体与构造/清理入口接入状态字段**

1. 在 `MarkdownEditor` 增加私有字段：
   - `block_drag: Option<BlockDrag>`
   - `block_settle: Option<BlockSettle>`
   - `block_drag_frame_pending: bool`
   - `hovered_drag_unit_head: Option<usize>`
   - `hovered_grip_range: Option<Range<usize>>`
2. 在 `MarkdownEditor::new` 初始化为 `None`/`false`；
3. 在 `reset_layout_after_reload`、`toggle_view_mode`、`prepare_for_outline_drag`、`on_undo`、`on_redo`、`on_mouse_down`、`on_mouse_up_out` 中统一调用 `self.clear_block_drag_state()`（同时在 `on_mouse_move` 中若无活跃拖动且处于 `LivePreview`，根据指针纵坐标轻量刷新 `hovered_drag_unit_head`，仅在变化时 `cx.notify()`）。

- [ ] **Step 2: 调整标题 `Hx` 徽标定位，并在 `wrap_scroll_block` 统一挂载左槽 `⋮⋮` 手柄与状态视觉**

1. 在 `editor_view.rs` `BlockKind::Heading` 渲染处（约 `4793-4796` 行），将 `Hx` 徽标微调为 `.left(px(-30.0)).w(px(24.0))`（给左侧 `⋮⋮` 手柄留出 `[-46, -32]` 空间）；
2. 扩展 `wrap_scroll_block` 支持可选的左槽 `⋮⋮` 句柄元素、源块淡化态（`opacity(0.35)` + 浅色虚线/边框留位）、悬停手柄预览范围提示（左侧细竖条 + 极浅 `accent_soft` 底纹）与松手 `BlockSettle` 柔和淡出高亮；
3. 在 `MarkdownEditor::render` 循环（`8576-8630` 行）中：
   - 当 `LivePreview && !is_loading_full && table_drag.is_none() && scrollbar_drag.is_none() && !is_selecting` 且不处于活跃表格源码卡时：
     - 对满足 `editor_drag_unit_at_block(&self.doc.blocks, ix).is_some_and(|u| u.block_range.start == ix)` 的块挂载左槽 `⋮⋮` 手柄：
       - `.on_mouse_down(MouseButton::Left, ...)` 调用 `cx.stop_propagation(); this.begin_block_drag(ix, ev.position, window, cx);`
       - `.on_hover(...)` 更新 `this.hovered_grip_range`（展开为该手柄按下时实际会搬移的 `source.block_range`）并 `cx.notify()`；
       - 若 `this.hovered_drag_unit_head == Some(ix)` 或 `block_drag` 正处于当前块悬停，强制手柄常亮不闪烁；
   - 若存在活跃 `block_drag`：
     - 在每个 `ix in win_first..win_last` 之前，根据 `drag.gap_anim.slots_at(ix)` 推入 `closing`/`opening` 空槽元素，再记录 `last_block_to_child.set(ix, scroll_children.len())`；
     - 循环结束后若 `win_last == self.doc.blocks.len()`，检查 `drag.gap_anim.slots_at(self.doc.blocks.len())` 推入文末空槽；
     - 设 `observe_heights = self.active_table_source.is_none() && !block_drag_active`；
     - 在 `editor-root` 顶层挂入 `render_block_drag_ghost` 悬浮卡片，并在激活拖动时切鼠标样式为 `CursorStyle::ClosedHand`。

- [ ] **Step 3: 实现 `MarkdownEditor` 拖动生命周期与动画循环方法**

在 `crates/zeroview-app/src/editor_view.rs`（调用 `block_drag.rs` 纯函数）实现：
- `begin_block_drag(&mut self, block_ix: usize, press: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>)`：调用 `resolve_editor_drag_source` 构造未激活 `BlockDrag`（快照 `drop_items`、摘要、`doc.id`、`doc.edit_revision`）；
- `activate_block_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool`：先提交活跃 IME 预编辑，清空编辑器内所有临时交互态，重新校验并刷新 `edit_revision`、`source`、`drop_items`、聚焦编辑器，置 `activated = true`；
- `recompute_block_drag_target(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>)`：读取 `win_first..win_last` 内可见 `drop_items` 的 `bounds_for_block` 屏幕坐标，调用 `hit_test_editor_block_drop`，同步更新 `drag.target` 与 `drag.gap_anim.set_target(...)`，需要动画时排期 `schedule_block_drag_frames`；
- `schedule_block_drag_frames(&mut self, window: &mut Window, cx: &mut Context<Self>)`：`cx.on_next_frame` 统一推进（1）边缘自动滚动 + 落点重算、（2）双空槽总高守恒步进 `gap_anim.step()`、（3）`block_settle.glow *= 0.78` 淡出；
- `handle_block_drag_move(&mut self, pointer: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> bool`：判定 `>= 4px` 激活、更新 `pointer`、重算落点、启动自动滚动帧循环并 `cx.notify()`；
- `finish_block_drag(&mut self, pointer: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>)`：
  - 未达 `4px` 激活阈值 → 轻点手柄选中该语义块完整字节范围、聚焦编辑器并 `cx.notify()`；
  - 已激活 → 用最终 `pointer` 刷新一次落点，校验 `should_commit_block_drag`，合法则调用 `self.doc.move_editor_block_range(src_line_range, target.insert_line, from_selection)`；单块拖动时将光标钳位出隐藏前缀，调用 `self.emit_document_changed(false, cx)`（保持视口不动），写入 `BlockSettle` 并启动淡出动画；
- `cancel_block_drag(&mut self, cx: &mut Context<Self>) -> bool`：清空活跃 `block_drag` 与 `hovered_grip_range` 并 `cx.notify()`。

- [ ] **Step 4: 在 `crates/zeroview-app/src/app_state.rs` 接入全窗口事件转发与生命周期清理**

1. `on_app_mouse_move`（约 `5013` 行）：在 `outline_drag` 返回之后、滚动条拖动之前，转发给 `ed.update(cx, |e, cx| e.handle_block_drag_move(event.position, window, cx))`，返回 `true` 时提前结束；
2. `on_app_mouse_up`（约 `5041` 行）：转发 `ed.update(cx, |e, cx| e.finish_block_drag(event.position, window, cx))`；
3. `on_escape`（约 `5801` 行）：在 `outline_drag` 取消分支之后，检查 `active_editor()` 的 `cancel_block_drag(cx)`，若返回 `true` 则直接消费 `Esc`；
4. 切标签页 / 关闭标签页 / 触发退出或重载确认前，对活动编辑器调用 `clear_block_drag_state()`，确保绝不残留跨标签页拖动状态。

- [ ] **Step 5: 全工作区完整验证（测试 + clippy + check）**

Run:
```bash
cargo test --workspace
cargo clippy --workspace --all-targets
cargo check --workspace
```
Expected: 全部测试通过（0 failed），`cargo clippy` 0 errors 且新增/改动文件中 0 new warnings，`cargo check` 成功。

- [ ] **Step 6: 提交 Task 4**

```bash
git add crates/zeroview-app/src/editor_view.rs crates/zeroview-app/src/app_state.rs
git commit -m "feat(app): 集成正文编辑区左槽内容块拖动重排、双空槽挤压与全窗口事件路由"
```
