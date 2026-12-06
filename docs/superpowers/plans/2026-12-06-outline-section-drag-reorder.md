# ZeroView 大纲栏章节拖动重排实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在 ZeroView 侧边栏大纲栏实现基于悬停六点手柄的章节整块拖动重排，支持上/下边缘同级插入与行中间嵌套子章节（自动同步调整整个子树的 `#` 级别）、缩进对齐落点指示器、实时浮动预览卡片、边缘自动滚动及单步 `⌘Z` 撤销/重做，并在 `zeroview-core` 中沉淀供后续正文块拖动复用的通用行区间搬移引擎。

**Architecture:** 在 `zeroview-core` 新增独立的纯逻辑模块 `crates/zeroview-core/src/reorder.rs` 实现块对齐行区间搬移（`plan_move_line_range`）与大纲子树重排/级别重写（`preview_outline_section_move`、`plan_outline_section_move`、`permute_outline_index`）；在 `Document` 上提供 `move_line_range` 与 `move_outline_section` 两个薄入口以完成单步原子编辑与 `outline_collapsed` 无损重映射；在 `zeroview-app` 中由 `MarkdownEditor` 负责编辑态收口与跳转同步，`sidebar.rs` 提供纯函数三段命中与自动滚动计算及大纲行六点句柄/指示器渲染，`app_state.rs` 维护 `OutlineDrag` 指针状态机、版本守卫、帧驱动边缘自动滚动与顶层浮动预览卡片。

**Tech Stack:** Rust (`zeroview-core`、`zeroview-app`)，GPUI `0.2.2`，零新增第三方 crate。

## Global Constraints

- 所有代码注释、文档与提交信息必须使用中文。
- 严格遵循设计规格 [2026-12-06-outline-section-drag-reorder-design.md](file:///Volumes/nick-disk/projects/tools/ZeroView_2/docs/superpowers/specs/2026-12-06-outline-section-drag-reorder-design.md)：仅悬停显现的六点把手触发拖动（点击标题或折叠箭头零误触）；上/下边缘对齐目标同级、行中间嵌套为目标末位子章节（`min(T + 1, 6)`，`H6` 无中间嵌套区）；大纲搜索过滤态、大文件只读首屏加载态、HTML 块内标题不可拖动；绝不切开多行语法块，绝不误改代码块内 `#` 注释。
- 避免 GPUI `0.2.2` `uniform_list` 已知行为陷阱：`UniformListScrollState::last_item_size.item` 为视口尺寸而非单行高，且 `uniform_list` 自身 `.py(...)` 会被叠加两次（`uniform_list.rs:328,479`），因此大纲列表将垂直内边距移至外层容器 `div()`，单行高统一使用 `f32::from(ui_scale::metric(OUTLINE_ROW_BASE_HEIGHT))`。
- 禁止引入新 crate，禁止新增 clippy 错误或改动行新告警，必须通过 `cargo test --workspace`、`cargo clippy --workspace --all-targets` 及 Linux/Windows 无头核心包检查。
- 在隔离 worktree 执行时复用主仓库构建缓存：`CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target`。

---

## 文件结构与职责划分

| 任务 | 改动文件 | 职责 |
| :---: | :--- | :--- |
| **Task 1** | Create: `crates/zeroview-core/src/reorder.rs`<br>Modify: `crates/zeroview-core/src/lib.rs` | 通用行区间搬移引擎 `plan_move_line_range`、大纲章节预览/规划 `preview_outline_section_move` / `plan_outline_section_move`、子树级别重写、块边界守卫、下标置换 `permute_outline_index` 与完备单元测试。 |
| **Task 2** | Modify: `crates/zeroview-core/src/document.rs`<br>Modify: `crates/zeroview-core/src/lib.rs` | 新增 `Document::move_line_range` 与 `Document::move_outline_section`，接入单步 Undo/Redo、折叠态无损置换保真、向已折叠目标 `Inside` 投放自动展开及 `is_loading_full` 守卫与核心集成测试。 |
| **Task 3** | Modify: `crates/zeroview-app/src/editor_view.rs`<br>Modify: `crates/zeroview-app/src/sidebar.rs` | 编辑器桥接方法 `prepare_for_outline_drag` / `move_outline_section`；侧边栏纯函数 `hit_test_outline_drop_zone`、`compute_outline_autoscroll_delta` 及对应无头单元测试。 |
| **Task 4** | Modify: `crates/zeroview-app/src/app_state.rs`<br>Modify: `crates/zeroview-app/src/sidebar.rs` | `OutlineDrag` 指针状态机、版本/过滤态/切页生命周期守卫与单测、边缘自动滚动帧循环、顶层浮动预览卡片、大纲行六点手柄、源子树淡化、缩进对齐插入线与 `Inside` 嵌套框，并完成全量回归验证。 |

---

### Task 1: 核心纯逻辑搬移与大纲章节规划器（`zeroview-core/src/reorder.rs`）

**Files:**
- Create: `crates/zeroview-core/src/reorder.rs`
- Modify: `crates/zeroview-core/src/lib.rs:1-52`

**Interfaces:**
- Consumes: `TextBuffer`（`len_bytes`, `len_lines`, `line_to_byte`, `line_byte_range`, `slice_string`, `is_char_boundary`）、`MarkdownBlock`、`BlockKind`、`OutlineItem`
- Produces:
  - `pub enum OutlineDropPosition { Before(usize), After(usize), Inside(usize) }`
  - `pub struct OutlineMovePreview { pub src_outline_end: usize, pub new_root_level: u8, pub level_delta: i8 }`
  - `pub struct LineRangeMovePlan { pub replace_byte_range: Range<usize>, pub replacement: String, pub new_moved_start_byte: usize }`
  - `pub struct OutlineSectionMovePlan { pub line_plan: LineRangeMovePlan, pub src_outline_range: Range<usize>, pub insert_outline_idx: usize, pub new_root_level: u8, pub auto_expand_old_target_idx: Option<usize> }`
  - `pub struct OutlineMoveOutcome { pub new_heading_byte_offset: usize, pub new_outline_idx: usize, pub new_root_level: u8 }`
  - `pub fn outline_subtree_end(outline: &[OutlineItem], idx: usize) -> usize`
  - `pub fn is_outline_item_draggable(blocks: &[MarkdownBlock], outline: &[OutlineItem], idx: usize) -> bool`
  - `pub fn is_block_aligned_line(blocks: &[MarkdownBlock], line: usize) -> bool`
  - `pub fn permute_outline_index(old_idx: usize, src_range: Range<usize>, insert_idx: usize) -> usize`
  - `pub fn plan_move_line_range(buffer: &TextBuffer, blocks: &[MarkdownBlock], src_line_range: Range<usize>, insert_line: usize, transformed_src_core: Option<&str>) -> Option<LineRangeMovePlan>`
  - `pub fn preview_outline_section_move(buffer: &TextBuffer, blocks: &[MarkdownBlock], outline: &[OutlineItem], src_idx: usize, drop: OutlineDropPosition) -> Option<OutlineMovePreview>`
  - `pub fn plan_outline_section_move(buffer: &TextBuffer, blocks: &[MarkdownBlock], outline: &[OutlineItem], src_idx: usize, drop: OutlineDropPosition) -> Option<OutlineSectionMovePlan>`

- [ ] **Step 1: 在 `crates/zeroview-core/src/lib.rs` 声明模块并导出接口，同时新建仅含桩签名与失败测试的 `crates/zeroview-core/src/reorder.rs`**

在 `crates/zeroview-core/src/lib.rs` 中新增 `pub mod reorder;` 与 `pub use reorder::{...};`：

```rust
pub mod reorder;
```

并在 re-export 区域新增：

```rust
pub use reorder::{
    LineRangeMovePlan, OutlineDropPosition, OutlineMoveOutcome, OutlineMovePreview,
    OutlineSectionMovePlan, is_block_aligned_line, is_outline_item_draggable, outline_subtree_end,
    permute_outline_index, plan_move_line_range, plan_outline_section_move,
    preview_outline_section_move,
};
```

创建 `crates/zeroview-core/src/reorder.rs`，先写入公开类型、`todo!()` 桩函数与完整单元测试套件：

```rust
use crate::buffer::TextBuffer;
use crate::markdown::{BlockKind, MarkdownBlock};
use crate::outline::OutlineItem;
use std::ops::Range;

/// 大纲章节拖动投放位置（以目标大纲项在 `Document::outline` 中的下标为准）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutlineDropPosition {
    /// 插在目标标题之前，并将源根标题对齐为目标同级。
    Before(usize),
    /// 插在目标完整子树之后，并将源根标题对齐为目标同级。
    After(usize),
    /// 嵌套为目标的末位子章节（源根级别设为 `min(target.level + 1, 6)`）。
    Inside(usize),
}

/// 拖动悬停期的轻量预览结果（不构造完整替换字符串，供每帧鼠标移动时快速校验与渲染指示）。
/// 仅当投放合法且确实产生位置或层级变化时返回 `Some`，其余非法落点或 no-op 一律返回 `None`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutlineMovePreview {
    /// 源子树覆盖的大纲下标范围 `src_idx..src_outline_end`。
    pub src_outline_end: usize,
    /// 搬移后源根标题的新级别（`1..=6`）。
    pub new_root_level: u8,
    /// 源子树每个标题需要叠加的层级差（`new_root_level - src_level`）。
    pub level_delta: i8,
}

/// 通用行区间原子搬移计划（供大纲章节重排与后续正文内容块重排共同复用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineRangeMovePlan {
    /// 本次原子编辑覆盖的最小文档字节跨度（单次 `replace_range_with_selection` 目标区间）。
    pub replace_byte_range: Range<usize>,
    /// 替换写入的新文本（已完成空行分隔规范化与可选的内容变换）。
    pub replacement: String,
    /// 搬移完成后源内容在新文档中的起始字节偏移。
    pub new_moved_start_byte: usize,
}

/// 大纲章节完整搬移计划（含底层行区间计划及大纲下标置换信息）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineSectionMovePlan {
    pub line_plan: LineRangeMovePlan,
    pub src_outline_range: Range<usize>,
    /// 在原大纲坐标系中的插入大纲下标（用于无损重映射 `outline_collapsed`）。
    pub insert_outline_idx: usize,
    pub new_root_level: u8,
    /// 若为 `Inside(target_idx)`，记录原 `target_idx`，搬移后自动展开该目标父级。
    pub auto_expand_old_target_idx: Option<usize>,
}

/// `Document::move_outline_section` 成功执行后的结果摘要。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutlineMoveOutcome {
    /// 被搬移章节根标题在新文档中的起始字节偏移。
    pub new_heading_byte_offset: usize,
    /// 被搬移章节根标题在新 `Document::outline` 中的下标。
    pub new_outline_idx: usize,
    /// 搬移后源根标题的新级别（`1..=6`）。
    pub new_root_level: u8,
}

pub fn outline_subtree_end(_outline: &[OutlineItem], _idx: usize) -> usize {
    todo!()
}

pub fn is_outline_item_draggable(
    _blocks: &[MarkdownBlock],
    _outline: &[OutlineItem],
    _idx: usize,
) -> bool {
    todo!()
}

pub fn is_block_aligned_line(_blocks: &[MarkdownBlock], _line: usize) -> bool {
    todo!()
}

pub fn permute_outline_index(
    _old_idx: usize,
    _src_range: Range<usize>,
    _insert_idx: usize,
) -> usize {
    todo!()
}

pub fn plan_move_line_range(
    _buffer: &TextBuffer,
    _blocks: &[MarkdownBlock],
    _src_line_range: Range<usize>,
    _insert_line: usize,
    _transformed_src_core: Option<&str>,
) -> Option<LineRangeMovePlan> {
    todo!()
}

pub fn preview_outline_section_move(
    _buffer: &TextBuffer,
    _blocks: &[MarkdownBlock],
    _outline: &[OutlineItem],
    _src_idx: usize,
    _drop: OutlineDropPosition,
) -> Option<OutlineMovePreview> {
    todo!()
}

pub fn plan_outline_section_move(
    _buffer: &TextBuffer,
    _blocks: &[MarkdownBlock],
    _outline: &[OutlineItem],
    _src_idx: usize,
    _drop: OutlineDropPosition,
) -> Option<OutlineSectionMovePlan> {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;

    fn apply_line_plan(src: &str, plan: &LineRangeMovePlan) -> String {
        let mut out = String::new();
        out.push_str(&src[..plan.replace_byte_range.start]);
        out.push_str(&plan.replacement);
        out.push_str(&src[plan.replace_byte_range.end..]);
        out
    }

    #[test]
    fn move_line_range_preserves_blank_lines_compact_style_and_trailing_newline() {
        // 1. 空行分隔且无尾随换行：后段前移至首部
        let src = "# A\n\npara A\n\n# B\n\npara B";
        let doc = Document::new(1, src, None);
        let plan = plan_move_line_range(&doc.buffer, &doc.blocks, 4..7, 0, None).unwrap();
        let res = apply_line_plan(src, &plan);
        assert_eq!(res, "# B\n\npara B\n\n# A\n\npara A");
        assert!(res[plan.new_moved_start_byte..].starts_with("# B"));

        // 2. 空行分隔且有尾随换行：前段后移至末尾
        let src_nl = "# A\n\npara A\n\n# B\n\npara B\n";
        let doc_nl = Document::new(1, src_nl, None);
        let plan_nl = plan_move_line_range(&doc_nl.buffer, &doc_nl.blocks, 0..4, 7, None).unwrap();
        let res_nl = apply_line_plan(src_nl, &plan_nl);
        assert_eq!(res_nl, "# B\n\npara B\n\n# A\n\npara A\n");
        assert!(res_nl[plan_nl.new_moved_start_byte..].starts_with("# A"));

        // 3. 紧凑无空行文档保持紧凑
        let compact = "# A\n# B\n# C";
        let doc_c = Document::new(1, compact, None);
        let plan_c = plan_move_line_range(&doc_c.buffer, &doc_c.blocks, 2..3, 0, None).unwrap();
        assert_eq!(apply_line_plan(compact, &plan_c), "# C\n# A\n# B");

        // 4. 三段文档中段后移至末段前：不产生双空行
        let three = "# A\n\n# B\n\n# C\n";
        let doc_3 = Document::new(1, three, None);
        let plan_3 = plan_move_line_range(&doc_3.buffer, &doc_3.blocks, 0..2, 4, None).unwrap();
        assert_eq!(apply_line_plan(three, &plan_3), "# B\n\n# A\n\n# C\n");
    }

    #[test]
    fn move_line_range_rejects_splitting_multiline_code_block() {
        let src = "# A\n\n```rust\nfn main() {}\n```\n\n# B\n";
        let doc = Document::new(1, src, None);
        // 第 3 行位于代码块内部，严禁作为插入点或源边界
        assert!(!is_block_aligned_line(&doc.blocks, 3));
        assert!(plan_move_line_range(&doc.buffer, &doc.blocks, 6..7, 3, None).is_none());
    }

    #[test]
    fn outline_move_before_after_inside_rewrites_subtree_levels_and_preserves_code_comments() {
        let src = "\
---
title: ZeroView
---

导语段落

# 第一章

```python
# 代码注释绝不能被改写
print(1)
```

## 1.1 子节

### 1.1.1 孙节

# 第二章

第二章正文
";
        let doc = Document::new(1, src, None);
        assert_eq!(doc.outline.len(), 4);

        // 1. 将「第二章」(H1, idx=3) 拖入「1.1 子节」(H2, idx=1) 中间 -> 成为 H3 末位子节
        let preview = preview_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            3,
            OutlineDropPosition::Inside(1),
        )
        .unwrap();
        assert_eq!(preview.new_root_level, 3);
        assert_eq!(preview.level_delta, 2);
        let plan = plan_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            3,
            OutlineDropPosition::Inside(1),
        )
        .unwrap();
        assert_eq!(plan.auto_expand_old_target_idx, Some(1));
        let moved = apply_line_plan(src, &plan.line_plan);
        assert!(moved.starts_with("---\ntitle: ZeroView\n---\n\n导语段落\n\n# 第一章"));
        assert!(moved.contains("### 1.1.1 孙节\n\n### 第二章\n\n第二章正文\n"));

        // 2. 将「第一章」(H1, idx=0，携带代码块与子/孙标题) 拖入「第二章」(H1, idx=3) 中间 -> 整体 +1 级，代码块注释不动
        let plan_sub = plan_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            0,
            OutlineDropPosition::Inside(3),
        )
        .unwrap();
        let moved_sub = apply_line_plan(src, &plan_sub.line_plan);
        assert!(moved_sub.starts_with("---\ntitle: ZeroView\n---\n\n导语段落\n\n# 第二章"));
        assert!(moved_sub.contains("## 第一章\n\n```python\n# 代码注释绝不能被改写\nprint(1)\n```\n\n### 1.1 子节\n\n#### 1.1.1 孙节\n"));

        // 3. 将「第二章」(idx=3) 拖到「第一章」(idx=0) 之前 -> Frontmatter 与导语保持在顶部不动
        let plan_top = plan_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            3,
            OutlineDropPosition::Before(0),
        )
        .unwrap();
        let moved_top = apply_line_plan(src, &plan_top.line_plan);
        assert!(moved_top.starts_with("---\ntitle: ZeroView\n---\n\n导语段落\n\n# 第二章\n\n第二章正文\n\n# 第一章"));
    }

    #[test]
    fn outline_move_handles_in_place_level_change_h6_clamp_noop_and_self_drop() {
        // 原位仅改级 + H6 钳位 + 自拖/no-op 拦截
        let src = "# A\n\n## A1\n\n# B\n\n##### Deep\n\n###### Max\n";
        let doc = Document::new(1, src, None);
        // outline: 0:# A, 1:## A1, 2:# B, 3:##### Deep, 4:###### Max

        // 1. 紧跟 # A 子树后的 # B 拖到 # A 中间：顺序不变但 # B -> ## B，含深层子树钳位至 H6
        let plan_demote = plan_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            2,
            OutlineDropPosition::Inside(0),
        )
        .unwrap();
        let res_demote = apply_line_plan(src, &plan_demote.line_plan);
        assert!(res_demote.contains("## B\n\n###### Deep\n\n###### Max\n"));
        assert!(!res_demote.contains("#######"));

        // 2. # A 末尾的 ## A1 拖至 # B 上边缘：顺序不变但 ## A1 升级为 # A1
        let plan_promote = plan_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            1,
            OutlineDropPosition::Before(2),
        )
        .unwrap();
        let res_promote = apply_line_plan(src, &plan_promote.line_plan);
        assert_eq!(res_promote, "# A\n\n# A1\n\n# B\n\n##### Deep\n\n###### Max\n");

        // 3. 拖至自身或自身子孙 -> 拒绝
        assert!(preview_outline_section_move(&doc.buffer, &doc.blocks, &doc.outline, 0, OutlineDropPosition::Before(0)).is_none());
        assert!(preview_outline_section_move(&doc.buffer, &doc.blocks, &doc.outline, 0, OutlineDropPosition::After(1)).is_none());
        assert!(preview_outline_section_move(&doc.buffer, &doc.blocks, &doc.outline, 0, OutlineDropPosition::Inside(1)).is_none());

        // 4. 目标为 H6 的 Inside 嵌套 -> 拒绝
        assert!(preview_outline_section_move(&doc.buffer, &doc.blocks, &doc.outline, 1, OutlineDropPosition::Inside(4)).is_none());

        // 5. 同级相邻原位 no-op（# A 拖到 # B 之前 / # B 拖到 # A 之后）-> 拒绝
        assert!(preview_outline_section_move(&doc.buffer, &doc.blocks, &doc.outline, 0, OutlineDropPosition::Before(2)).is_none());
        assert!(preview_outline_section_move(&doc.buffer, &doc.blocks, &doc.outline, 2, OutlineDropPosition::After(0)).is_none());
    }

    #[test]
    fn outline_move_guards_html_block_headings() {
        let src = "# First\n\n<div>\n<h2>HtmlA</h2>\n<h2>HtmlB</h2>\n</div>\n\n# Last\n";
        let doc = Document::new(1, src, None);
        // outline: 0:# First, 1:HtmlA, 2:HtmlB, 3:# Last
        assert!(is_outline_item_draggable(&doc.blocks, &doc.outline, 0));
        assert!(!is_outline_item_draggable(&doc.blocks, &doc.outline, 1));
        assert!(!is_outline_item_draggable(&doc.blocks, &doc.outline, 2));
        assert!(is_outline_item_draggable(&doc.blocks, &doc.outline, 3));

        // 严禁把 # Last 插到 HtmlA 与 HtmlB 之间（会腰斩 <div>...</div>）
        assert!(preview_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            3,
            OutlineDropPosition::Before(2),
        )
        .is_none());

        // 可以把 # Last 插到整个 <div> HTML 块之前（Before(HtmlA) 自动对齐到 <div> 起始行）
        let plan = plan_outline_section_move(
            &doc.buffer,
            &doc.blocks,
            &doc.outline,
            3,
            OutlineDropPosition::Before(1),
        )
        .unwrap();
        let moved = apply_line_plan(src, &plan.line_plan);
        assert_eq!(
            moved,
            "# First\n\n## Last\n\n<div>\n<h2>HtmlA</h2>\n<h2>HtmlB</h2>\n</div>\n"
        );
    }

    #[test]
    fn permute_outline_index_maps_upward_and_downward_moves_losslessly() {
        // [0, 1, 2, 3, 4] 将 [3..5] 移到 1 之前 -> 新序 [0, 3, 4, 1, 2]
        assert_eq!(permute_outline_index(0, 3..5, 1), 0);
        assert_eq!(permute_outline_index(1, 3..5, 1), 3);
        assert_eq!(permute_outline_index(2, 3..5, 1), 4);
        assert_eq!(permute_outline_index(3, 3..5, 1), 1);
        assert_eq!(permute_outline_index(4, 3..5, 1), 2);

        // [0, 1, 2, 3, 4] 将 [0..2] 移到 4 之前 -> 新序 [2, 3, 0, 1, 4]
        assert_eq!(permute_outline_index(0, 0..2, 4), 2);
        assert_eq!(permute_outline_index(1, 0..2, 4), 3);
        assert_eq!(permute_outline_index(2, 0..2, 4), 0);
        assert_eq!(permute_outline_index(3, 0..2, 4), 1);
        assert_eq!(permute_outline_index(4, 0..2, 4), 4);
    }
}
```

- [ ] **Step 2: 运行单元测试确认红灯（`not yet implemented`）**

Run: `cargo test -p zeroview-core reorder`
Expected: FAIL（6 个测试均因 `not yet implemented` 失败）

- [ ] **Step 3: 实现 `crates/zeroview-core/src/reorder.rs` 全部核心逻辑**

将 `crates/zeroview-core/src/reorder.rs` 中所有桩函数替换为完整实现：

```rust
/// 文档末尾是否带 `\n`。
fn has_trailing_newline(buffer: &TextBuffer) -> bool {
    let len = buffer.len_bytes();
    len > 0 && buffer.slice_string((len - 1)..len) == "\n"
}

/// 去除 `ropey` 末尾 `\n` 产生的空哨兵行后，文档实际包含的内容行数。
fn content_line_count(buffer: &TextBuffer) -> usize {
    let lines = buffer.len_lines();
    if has_trailing_newline(buffer) {
        lines.saturating_sub(1)
    } else {
        lines
    }
}

/// 不含文档末尾最后一个 `\n` 的正文结束字节偏移。
fn content_end_byte(buffer: &TextBuffer) -> usize {
    let len = buffer.len_bytes();
    if has_trailing_newline(buffer) {
        len.saturating_sub(1)
    } else {
        len
    }
}

/// 返回第 `line` 行起始字节偏移；当 `line >= content_line_count` 时返回 `content_end_byte`。
fn content_line_start_byte(buffer: &TextBuffer, line: usize, n: usize) -> usize {
    if line >= n {
        content_end_byte(buffer)
    } else {
        buffer.line_to_byte(line)
    }
}

/// 返回覆盖 `[start_line, end_line)` 的纯正文切片字节范围（不含最后一行末尾 `\n`）。
fn lines_content_byte_range(buffer: &TextBuffer, start_line: usize, end_line: usize) -> Range<usize> {
    let start = buffer.line_to_byte(start_line);
    let end = buffer.line_byte_range(end_line - 1).end;
    start..end
}

/// 计算 `outline[idx]` 覆盖的完整子树大纲下标独占终点（直到下一个 `level <= outline[idx].level` 或末尾）。
pub fn outline_subtree_end(outline: &[OutlineItem], idx: usize) -> usize {
    let Some(root) = outline.get(idx) else {
        return idx;
    };
    let mut end = idx + 1;
    while let Some(item) = outline.get(end) {
        if item.level <= root.level {
            break;
        }
        end += 1;
    }
    end
}

/// 判断大纲项是否允许作为拖动源：仅标准单行 Markdown `BlockKind::Heading` 可拖动，HTML 块内标题不可拖动。
pub fn is_outline_item_draggable(
    blocks: &[MarkdownBlock],
    outline: &[OutlineItem],
    idx: usize,
) -> bool {
    let Some(item) = outline.get(idx) else {
        return false;
    };
    let Some(block) = blocks.get(item.block_index) else {
        return false;
    };
    matches!(block.kind, BlockKind::Heading { .. })
        && block.line_range.start == item.line
        && block.line_range.end == item.line + 1
}

/// 块边界不分裂守卫：校验行号 `line` 不严格落入任何多行 `MarkdownBlock` 内部。
pub fn is_block_aligned_line(blocks: &[MarkdownBlock], line: usize) -> bool {
    let ix = blocks.partition_point(|b| b.line_range.end <= line);
    match blocks.get(ix) {
        Some(block) => !(block.line_range.start < line && line < block.line_range.end),
        None => true,
    }
}

/// 计算搬移大纲子树 `src_range` 到旧坐标系位置 `insert_idx` 后，旧大纲下标 `old_idx` 对应的新下标。
pub fn permute_outline_index(old_idx: usize, src_range: Range<usize>, insert_idx: usize) -> usize {
    let m = src_range.end.saturating_sub(src_range.start);
    if m == 0 {
        return old_idx;
    }
    if insert_idx <= src_range.start {
        if old_idx < insert_idx {
            old_idx
        } else if old_idx < src_range.start {
            old_idx + m
        } else if old_idx < src_range.end {
            insert_idx + (old_idx - src_range.start)
        } else {
            old_idx
        }
    } else if insert_idx >= src_range.end {
        if old_idx < src_range.start {
            old_idx
        } else if old_idx < src_range.end {
            insert_idx - m + (old_idx - src_range.start)
        } else if old_idx < insert_idx {
            old_idx - m
        } else {
            old_idx
        }
    } else {
        old_idx
    }
}

/// 在 `[start_line, end_line)` 末尾逆向剥离连续的 `BlockKind::BlankLine`，返回剥离后的独占行终点。
fn trim_trailing_blank_lines(
    blocks: &[MarkdownBlock],
    start_line: usize,
    end_line: usize,
) -> usize {
    let mut cur = end_line;
    let mut ix = blocks.partition_point(|b| b.line_range.start < cur);
    while ix > 0 && cur > start_line {
        ix -= 1;
        let block = &blocks[ix];
        if block.line_range.end > cur {
            break;
        }
        if block.line_range.start < start_line {
            break;
        }
        if matches!(block.kind, BlockKind::BlankLine) && block.line_range.end == cur {
            cur = block.line_range.start;
        } else {
            break;
        }
    }
    cur
}

/// 从 `start_line` 起向后跳过连续的 `BlockKind::BlankLine`（不超过 `limit_line`），返回首个非空行号。
fn skip_leading_blank_lines(
    blocks: &[MarkdownBlock],
    start_line: usize,
    limit_line: usize,
) -> usize {
    let mut cur = start_line.min(limit_line);
    let mut ix = blocks.partition_point(|b| b.line_range.end <= cur);
    while let Some(block) = blocks.get(ix) {
        if block.line_range.start >= limit_line {
            break;
        }
        if matches!(block.kind, BlockKind::BlankLine) && block.line_range.start == cur {
            cur = block.line_range.end.min(limit_line);
            ix += 1;
        } else {
            break;
        }
    }
    cur
}

/// 规划通用块对齐行区间的原子搬移（供大纲章节重排与正文内容块重排共同复用）。
pub fn plan_move_line_range(
    buffer: &TextBuffer,
    blocks: &[MarkdownBlock],
    src_line_range: Range<usize>,
    insert_line: usize,
    transformed_src_core: Option<&str>,
) -> Option<LineRangeMovePlan> {
    let n = content_line_count(buffer);
    let src_start = src_line_range.start;
    let src_end = src_line_range.end;
    if n == 0 || src_start >= src_end || src_end > n || insert_line > n {
        return None;
    }
    if !is_block_aligned_line(blocks, src_start)
        || !is_block_aligned_line(blocks, src_end)
        || !is_block_aligned_line(blocks, insert_line)
    {
        return None;
    }

    let core_end = trim_trailing_blank_lines(blocks, src_start, src_end);
    if core_end <= src_start {
        return None;
    }

    let orig_core_range = lines_content_byte_range(buffer, src_start, core_end);
    let orig_core = buffer.slice_string(orig_core_range.clone());
    let moved_core = transformed_src_core.unwrap_or(orig_core.as_str());

    let make_in_place = || -> Option<LineRangeMovePlan> {
        if moved_core == orig_core {
            None
        } else {
            Some(LineRangeMovePlan {
                replace_byte_range: orig_core_range.clone(),
                replacement: moved_core.to_string(),
                new_moved_start_byte: orig_core_range.start,
            })
        }
    };

    if insert_line < src_start {
        // 向上搬移
        let middle_core_end = trim_trailing_blank_lines(blocks, insert_line, src_start);
        if middle_core_end <= insert_line {
            return make_in_place();
        }
        let middle_trailing_blanks = src_start - middle_core_end;
        let after_src_non_blank = skip_leading_blank_lines(blocks, core_end, n);
        let src_trailing_blanks = after_src_non_blank - core_end;
        let src_at_eof = after_src_non_blank >= n;

        let sep = if src_trailing_blanks > 0 || middle_trailing_blanks > 0 {
            "\n\n"
        } else {
            "\n"
        };
        let middle_core = buffer.slice_string(lines_content_byte_range(
            buffer,
            insert_line,
            middle_core_end,
        ));
        let span_start = content_line_start_byte(buffer, insert_line, n);
        let (span_end, replacement) = if src_at_eof {
            (
                content_end_byte(buffer),
                format!("{moved_core}{sep}{middle_core}"),
            )
        } else {
            (
                content_line_start_byte(buffer, after_src_non_blank, n),
                format!("{moved_core}{sep}{middle_core}{sep}"),
            )
        };
        Some(LineRangeMovePlan {
            replace_byte_range: span_start..span_end,
            replacement,
            new_moved_start_byte: span_start,
        })
    } else if insert_line >= core_end {
        // 向下搬移（若中间不存在非空行则自动回退为原地变换）
        let middle_start = skip_leading_blank_lines(blocks, core_end, insert_line);
        let src_trailing_blanks = middle_start - core_end;
        let middle_core_end = trim_trailing_blank_lines(blocks, middle_start, insert_line);
        if middle_start >= middle_core_end {
            return make_in_place();
        }
        let middle_trailing_blanks = insert_line - middle_core_end;
        let after_insert_non_blank = skip_leading_blank_lines(blocks, insert_line, n);
        let insert_at_eof = after_insert_non_blank >= n;

        let sep = if src_trailing_blanks > 0 || middle_trailing_blanks > 0 {
            "\n\n"
        } else {
            "\n"
        };
        let middle_core = buffer.slice_string(lines_content_byte_range(
            buffer,
            middle_start,
            middle_core_end,
        ));
        let span_start = content_line_start_byte(buffer, src_start, n);
        let new_moved_start_byte = span_start + middle_core.len() + sep.len();
        let (span_end, replacement) = if insert_at_eof {
            (
                content_end_byte(buffer),
                format!("{middle_core}{sep}{moved_core}"),
            )
        } else {
            (
                content_line_start_byte(buffer, insert_line, n),
                format!("{middle_core}{sep}{moved_core}{sep}"),
            )
        };
        Some(LineRangeMovePlan {
            replace_byte_range: span_start..span_end,
            replacement,
            new_moved_start_byte,
        })
    } else {
        make_in_place()
    }
}

/// 将大纲下标转换为物理边界行号：
/// 若 `outline[idx]` 为所属块的首个标题，对齐至其块起始行（兼容 `<div align="center"><h1>...</h1></div>`）；
/// 若同一多行 HTML 块内有多个标题且落点指向后续标题，返回该标签所在行并交由 `is_block_aligned_line` 拦截。
fn section_boundary_line(
    blocks: &[MarkdownBlock],
    outline: &[OutlineItem],
    idx: usize,
    n: usize,
) -> usize {
    let Some(item) = outline.get(idx) else {
        return n;
    };
    let is_first_in_block =
        idx == 0 || outline[idx - 1].block_index != item.block_index;
    if is_first_in_block && let Some(block) = blocks.get(item.block_index) {
        block.line_range.start.min(n)
    } else {
        item.line.min(n)
    }
}

struct ResolvedOutlineMove {
    src_end_idx: usize,
    src_line_range: Range<usize>,
    insert_outline_idx: usize,
    insert_line: usize,
    new_root_level: u8,
    level_delta: i8,
    auto_expand_old_target_idx: Option<usize>,
}

fn resolve_outline_move(
    buffer: &TextBuffer,
    blocks: &[MarkdownBlock],
    outline: &[OutlineItem],
    src_idx: usize,
    drop: OutlineDropPosition,
) -> Option<ResolvedOutlineMove> {
    if !is_outline_item_draggable(blocks, outline, src_idx) {
        return None;
    }
    let src_item = &outline[src_idx];
    let src_end_idx = outline_subtree_end(outline, src_idx);
    let target_idx = match drop {
        OutlineDropPosition::Before(t)
        | OutlineDropPosition::After(t)
        | OutlineDropPosition::Inside(t) => t,
    };
    let target_item = outline.get(target_idx)?;
    if (src_idx..src_end_idx).contains(&target_idx) {
        return None;
    }

    let (insert_outline_idx, new_root_level, auto_expand_old_target_idx) = match drop {
        OutlineDropPosition::Before(t) => (t, target_item.level, None),
        OutlineDropPosition::After(t) => {
            (outline_subtree_end(outline, t), target_item.level, None)
        }
        OutlineDropPosition::Inside(t) => {
            if target_item.level >= 6 {
                return None;
            }
            (
                outline_subtree_end(outline, t),
                (target_item.level + 1).min(6),
                Some(t),
            )
        }
    };

    let n = content_line_count(buffer);
    let src_start_line = src_item.line;
    let src_end_line = section_boundary_line(blocks, outline, src_end_idx, n);
    let insert_line = section_boundary_line(blocks, outline, insert_outline_idx, n);

    if src_start_line >= src_end_line || src_end_line > n || insert_line > n {
        return None;
    }
    if !is_block_aligned_line(blocks, src_start_line)
        || !is_block_aligned_line(blocks, src_end_line)
        || !is_block_aligned_line(blocks, insert_line)
    {
        return None;
    }

    let level_delta = (new_root_level as i8) - (src_item.level as i8);
    Some(ResolvedOutlineMove {
        src_end_idx,
        src_line_range: src_start_line..src_end_line,
        insert_outline_idx,
        insert_line,
        new_root_level,
        level_delta,
        auto_expand_old_target_idx,
    })
}

/// 仅针对源正文区段内已解析为 `BlockKind::Heading` 的块重写行首 `#` 前缀（绝不修改代码块内注释）。
fn rewrite_heading_levels_in_slice(
    buffer: &TextBuffer,
    blocks: &[MarkdownBlock],
    src_start_line: usize,
    core_end_line: usize,
    level_delta: i8,
) -> Option<String> {
    let base_range = lines_content_byte_range(buffer, src_start_line, core_end_line);
    let raw = buffer.slice_string(base_range.clone());
    if level_delta == 0 {
        return Some(raw);
    }

    let first_block = blocks.partition_point(|b| b.line_range.end <= src_start_line);
    let mut out = String::with_capacity(raw.len() + 16);
    let mut cursor = 0usize;

    for block in &blocks[first_block..] {
        if block.line_range.start >= core_end_line {
            break;
        }
        let BlockKind::Heading {
            level,
            marker_range,
            ..
        } = &block.kind
        else {
            continue;
        };
        if marker_range.start < base_range.start || marker_range.end > base_range.end {
            return None;
        }
        let rel_start = marker_range.start - base_range.start;
        let rel_end = marker_range.end - base_range.start;
        if rel_start < cursor
            || rel_end > raw.len()
            || !raw.is_char_boundary(rel_start)
            || !raw.is_char_boundary(rel_end)
        {
            return None;
        }
        out.push_str(&raw[cursor..rel_start]);
        let next_level = ((*level as isize) + (level_delta as isize)).clamp(1, 6) as usize;
        for _ in 0..next_level {
            out.push('#');
        }
        out.push(' ');
        cursor = rel_end;
    }

    out.push_str(&raw[cursor..]);
    Some(out)
}

/// 拖动悬停期的轻量预览：零字符串拷贝校验合法性与有效性，返回预期新级别。
pub fn preview_outline_section_move(
    buffer: &TextBuffer,
    blocks: &[MarkdownBlock],
    outline: &[OutlineItem],
    src_idx: usize,
    drop: OutlineDropPosition,
) -> Option<OutlineMovePreview> {
    let resolved = resolve_outline_move(buffer, blocks, outline, src_idx, drop)?;
    let core_end =
        trim_trailing_blank_lines(blocks, resolved.src_line_range.start, resolved.src_line_range.end);
    if core_end <= resolved.src_line_range.start {
        return None;
    }

    // 检查是否真正发生位置移动
    let moves_position = if resolved.insert_line < resolved.src_line_range.start {
        trim_trailing_blank_lines(blocks, resolved.insert_line, resolved.src_line_range.start)
            > resolved.insert_line
    } else if resolved.insert_line >= core_end {
        let mid_start = skip_leading_blank_lines(blocks, core_end, resolved.insert_line);
        let mid_end = trim_trailing_blank_lines(blocks, mid_start, resolved.insert_line);
        mid_start < mid_end
    } else {
        false
    };

    if !moves_position && resolved.level_delta == 0 {
        return None;
    }

    Some(OutlineMovePreview {
        src_outline_end: resolved.src_end_idx,
        new_root_level: resolved.new_root_level,
        level_delta: resolved.level_delta,
    })
}

/// 构造大纲章节完整搬移计划（含子树 `#` 级别重写、最小字节跨度替换及大纲下标置换参数）。
pub fn plan_outline_section_move(
    buffer: &TextBuffer,
    blocks: &[MarkdownBlock],
    outline: &[OutlineItem],
    src_idx: usize,
    drop: OutlineDropPosition,
) -> Option<OutlineSectionMovePlan> {
    let resolved = resolve_outline_move(buffer, blocks, outline, src_idx, drop)?;
    let core_end =
        trim_trailing_blank_lines(blocks, resolved.src_line_range.start, resolved.src_line_range.end);
    if core_end <= resolved.src_line_range.start {
        return None;
    }

    let rewritten = if resolved.level_delta != 0 {
        Some(rewrite_heading_levels_in_slice(
            buffer,
            blocks,
            resolved.src_line_range.start,
            core_end,
            resolved.level_delta,
        )?)
    } else {
        None
    };

    let line_plan = plan_move_line_range(
        buffer,
        blocks,
        resolved.src_line_range,
        resolved.insert_line,
        rewritten.as_deref(),
    )?;

    Some(OutlineSectionMovePlan {
        line_plan,
        src_outline_range: src_idx..resolved.src_end_idx,
        insert_outline_idx: resolved.insert_outline_idx,
        new_root_level: resolved.new_root_level,
        auto_expand_old_target_idx: resolved.auto_expand_old_target_idx,
    })
}
```

- [ ] **Step 4: 运行单元测试确认全部通过**

Run: `cargo test -p zeroview-core reorder`
Expected: PASS（`6 passed; 0 failed`）

- [ ] **Step 5: 提交 Task 1**

```bash
git add crates/zeroview-core/src/reorder.rs crates/zeroview-core/src/lib.rs
git commit -m "feat(core): 新增通用行区间搬移与大纲章节重排规划器"
```

---

### Task 2: 文档内核薄入口、单步撤销与折叠态无损重映射（`zeroview-core/src/document.rs`）

**Files:**
- Modify: `crates/zeroview-core/src/document.rs:1-20` 及 `crates/zeroview-core/src/document.rs:1785-1800`
- Test: `crates/zeroview-core/src/lib.rs`（末尾 `#[cfg(test)] mod tests`）

**Interfaces:**
- Consumes: Task 1 产出的 `OutlineDropPosition`, `OutlineMoveOutcome`, `permute_outline_index`, `plan_move_line_range`, `plan_outline_section_move`；既有 `Document::replace_range_with_selection`, `Document::outline_collapsed`, `Document::is_loading_full`, `remap_collapsed_offsets`
- Produces:
  - `pub fn Document::move_line_range(&mut self, src_line_range: Range<usize>, insert_line: usize) -> Option<usize>`
  - `pub fn Document::move_outline_section(&mut self, src_idx: usize, drop: OutlineDropPosition) -> Option<OutlineMoveOutcome>`

- [ ] **Step 1: 在 `crates/zeroview-core/src/lib.rs` 末尾测试模块先编写失败的文档级集成测试**

在 `crates/zeroview-core/src/lib.rs` 的 `mod tests` 末尾新增两个测试：

```rust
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
        assert_eq!(doc.selection, Selection::collapsed(outcome.new_heading_byte_offset));
        assert!(doc.buffer.text()[outcome.new_heading_byte_offset..].starts_with("## 重复标题"));
        assert!(doc.buffer.text().contains("### 子项 B"));

        // 原第 0 项折叠态应精确保持；目标父级「目标章节」(新 idx=2) 因 Inside 投放自动展开
        assert!(doc.outline_collapsed.contains(&doc.outline[0].byte_offset));
        assert!(!doc.outline_collapsed.contains(&doc.outline[2].byte_offset));

        // 2. 单步 Undo 完整还原原文、标题级别与原光标
        assert!(doc.undo());
        assert_eq!(doc.buffer.text(), src);
        assert_eq!(doc.selection, Selection::collapsed(init_cursor));

        // 3. 单步 Redo 完整复现搬移结果与目标光标
        assert!(doc.redo());
        assert!(doc.buffer.text().contains("### 子项 B"));
        assert_eq!(doc.selection, Selection::collapsed(outcome.new_heading_byte_offset));
    }

    #[test]
    fn document_move_outline_section_respects_loading_guard_and_noop() {
        let src = "# A\n\n# B\n";
        let mut doc = Document::new(1, src, None);
        let rev0 = doc.edit_revision;

        // 1. 同级原位 no-op：返回 None，不标脏、不写撤销栈
        assert!(doc.move_outline_section(0, OutlineDropPosition::Before(1)).is_none());
        assert!(!doc.dirty);
        assert_eq!(doc.edit_revision, rev0);
        assert!(!doc.buffer.can_undo());

        // 2. 大文件首屏只读加载态严格拒绝
        doc.is_loading_full = true;
        assert!(doc.move_outline_section(1, OutlineDropPosition::Before(0)).is_none());
        assert!(doc.move_line_range(2..3, 0).is_none());
        assert_eq!(doc.buffer.text(), src);
        assert_eq!(doc.edit_revision, rev0);
    }
```

- [ ] **Step 2: 运行测试确认编译失败（方法尚未定义）**

Run: `cargo test -p zeroview-core document_move_outline_section`
Expected: FAIL（`no method named move_outline_section found for struct Document`）

- [ ] **Step 3: 在 `crates/zeroview-core/src/document.rs` 实现 `Document::move_line_range` 与 `Document::move_outline_section`**

在 `crates/zeroview-core/src/document.rs` 顶部导入区新增：

```rust
use crate::reorder::{
    OutlineDropPosition, OutlineMoveOutcome, permute_outline_index, plan_move_line_range,
    plan_outline_section_move,
};
```

在 `crates/zeroview-core/src/document.rs` 的 `set_heading_at_line` 之后新增两个公开方法：

```rust
    /// 原子搬移块对齐的行区间 `src_line_range` 至逻辑行边界 `insert_line`（支持单步撤销）。
    ///
    /// 返回搬移后源内容在新文档中的起始字节偏移；处于只读首屏加载态、越界、切开多行块或无实际变化时返回 `None`。
    pub fn move_line_range(
        &mut self,
        src_line_range: Range<usize>,
        insert_line: usize,
    ) -> Option<usize> {
        if self.is_loading_full {
            return None;
        }
        let plan = plan_move_line_range(&self.buffer, &self.blocks, src_line_range, insert_line, None)?;
        let new_start = plan.new_moved_start_byte;
        self.replace_range_with_selection(
            plan.replace_byte_range,
            &plan.replacement,
            Selection::collapsed(new_start),
        );
        Some(new_start)
    }

    /// 原子搬移大纲指定章节（含其正文与全部子标题）到目标投放位置，自动同步调整子树标题级别与折叠态。
    ///
    /// 整个搬移与级别重写合并为单条撤销记录；若目标处于折叠态且执行 `Inside` 嵌套，自动展开该目标标题。
    pub fn move_outline_section(
        &mut self,
        src_idx: usize,
        drop: OutlineDropPosition,
    ) -> Option<OutlineMoveOutcome> {
        if self.is_loading_full {
            return None;
        }
        let plan = plan_outline_section_move(
            &self.buffer,
            &self.blocks,
            &self.outline,
            src_idx,
            drop,
        )?;

        // 搬移前按旧大纲下标快照折叠状态，确保跨区搬移和存在重复标题时均无损保真。
        let old_outline = self.outline.clone();
        let old_collapsed_indices: Vec<usize> = old_outline
            .iter()
            .enumerate()
            .filter_map(|(ix, item)| self.outline_collapsed.contains(&item.byte_offset).then_some(ix))
            .collect();

        let new_heading_byte_offset = plan.line_plan.new_moved_start_byte;
        self.replace_range_with_selection(
            plan.line_plan.replace_byte_range,
            &plan.line_plan.replacement,
            Selection::collapsed(new_heading_byte_offset),
        );

        let src_range = plan.src_outline_range;
        let insert_idx = plan.insert_outline_idx;
        if self.outline.len() == old_outline.len() {
            self.outline_collapsed.clear();
            for old_ix in old_collapsed_indices {
                let new_ix = permute_outline_index(old_ix, src_range.clone(), insert_idx);
                if let Some(item) = self.outline.get(new_ix) {
                    self.outline_collapsed.insert(item.byte_offset);
                }
            }
            if let Some(old_target_ix) = plan.auto_expand_old_target_idx {
                let new_target_ix =
                    permute_outline_index(old_target_ix, src_range.clone(), insert_idx);
                if let Some(target_item) = self.outline.get(new_target_ix) {
                    self.outline_collapsed.remove(&target_item.byte_offset);
                }
            }
        } else {
            let mut restored: HashSet<usize> = old_collapsed_indices
                .into_iter()
                .filter_map(|ix| old_outline.get(ix).map(|item| item.byte_offset))
                .collect();
            remap_collapsed_offsets(&mut restored, &old_outline, &self.outline);
            self.outline_collapsed = restored;
        }

        let new_outline_idx = self
            .outline
            .binary_search_by_key(&new_heading_byte_offset, |item| item.byte_offset)
            .unwrap_or_else(|_| permute_outline_index(src_idx, src_range, insert_idx));

        Some(OutlineMoveOutcome {
            new_heading_byte_offset,
            new_outline_idx,
            new_root_level: plan.new_root_level,
        })
    }
```

- [ ] **Step 4: 运行整个 `zeroview-core` 测试套件验证通过**

Run: `cargo test -p zeroview-core`
Expected: PASS（全部现有与新增核心测试通过）

- [ ] **Step 5: 提交 Task 2**

```bash
git add crates/zeroview-core/src/document.rs crates/zeroview-core/src/lib.rs
git commit -m "feat(core): 新增 Document::move_line_range 与 move_outline_section 支持单步撤销与折叠态保真"
```

---

### Task 3: 编辑器桥接方法与侧边栏三段命中/自动滚动纯函数（`editor_view.rs` + `sidebar.rs`）

**Files:**
- Modify: `crates/zeroview-app/src/editor_view.rs:3790-3810`
- Modify: `crates/zeroview-app/src/sidebar.rs:1-75` 及 `crates/zeroview-app/src/sidebar.rs:2075-2241`

**Interfaces:**
- Consumes: Task 2 产出的 `Document::move_outline_section`, `OutlineDropPosition`, `OutlineMoveOutcome`；既有 `MarkdownEditor::commit_active_composition`, `emit_document_changed`, `jump_to_byte`
- Produces:
  - `pub fn MarkdownEditor::prepare_for_outline_drag(&mut self, cx: &mut Context<Self>)`
  - `pub fn MarkdownEditor::move_outline_section(&mut self, src_idx: usize, drop: OutlineDropPosition, cx: &mut Context<Self>) -> Option<OutlineMoveOutcome>`
  - `pub(crate) const OUTLINE_ROW_BASE_HEIGHT: f32 = 25.0`
  - `pub(crate) const OUTLINE_LIST_PAD_Y: f32 = 8.0`
  - `pub(crate) enum OutlineRowHitZone { Before, Inside, After }`
  - `pub(crate) fn hit_test_outline_drop_zone(...) -> Option<(usize, OutlineRowHitZone)>`
  - `pub(crate) fn compute_outline_autoscroll_delta(pointer_y: f32, list_top: f32, list_bottom: f32, scroll_offset_y: f32, max_scroll_y: f32) -> f32`

- [ ] **Step 1: 在 `crates/zeroview-app/src/sidebar.rs` 先编写失败的三段命中与自动滚动纯函数单元测试**

在 `crates/zeroview-app/src/sidebar.rs` 末尾 `mod tests` 中新增两个测试：

```rust
    #[test]
    fn hit_test_outline_drop_zone_splits_three_zones_clamps_h6_and_checks_bounds() {
        let levels = [1u8, 2, 6];
        let level_at = |ix: usize| levels[ix];
        // list_x: 0..240, list_y: 100..300, row_h = 25.0, pad_top = 0.0, scroll_y = 0.0
        // 第 0 行 (H1, y: 100..125)：上 28% (<107) -> Before，中 44% (107..118) -> Inside，下 28% (>118) -> After
        assert_eq!(
            hit_test_outline_drop_zone(60.0, 103.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at),
            Some((0, OutlineRowHitZone::Before))
        );
        assert_eq!(
            hit_test_outline_drop_zone(60.0, 112.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at),
            Some((0, OutlineRowHitZone::Inside))
        );
        assert_eq!(
            hit_test_outline_drop_zone(60.0, 122.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at),
            Some((0, OutlineRowHitZone::After))
        );

        // 第 2 行 (H6, y: 150..175)：二分无 Inside
        assert_eq!(
            hit_test_outline_drop_zone(60.0, 160.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at),
            Some((2, OutlineRowHitZone::Before))
        );
        assert_eq!(
            hit_test_outline_drop_zone(60.0, 164.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at),
            Some((2, OutlineRowHitZone::After))
        );

        // 末尾空白区 (y = 220) 吸附至最后一行 After；顶部容差负偏移 (y = 90) 吸附至第 0 行 Before
        assert_eq!(
            hit_test_outline_drop_zone(60.0, 220.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at),
            Some((2, OutlineRowHitZone::After))
        );
        assert_eq!(
            hit_test_outline_drop_zone(60.0, 90.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at),
            Some((0, OutlineRowHitZone::Before))
        );

        // 向下滚动 25px (scroll_offset_y = -25.0) 后，y = 112 应命中第 1 行 (H2) 的 Inside
        assert_eq!(
            hit_test_outline_drop_zone(60.0, 112.0, 0.0, 240.0, 100.0, 300.0, -25.0, 0.0, 25.0, 3, level_at),
            Some((1, OutlineRowHitZone::Inside))
        );

        // 超出水平容差 (x > 240 + 48) 或垂直容差 (y > 300 + 40) -> 返回 None（松手取消）
        assert_eq!(
            hit_test_outline_drop_zone(300.0, 112.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at),
            None
        );
        assert_eq!(
            hit_test_outline_drop_zone(60.0, 350.0, 0.0, 240.0, 100.0, 300.0, 0.0, 0.0, 25.0, 3, level_at),
            None
        );
    }

    #[test]
    fn compute_outline_autoscroll_delta_scales_near_edges_and_stops_at_limits() {
        // list_y: 100..400, max_scroll_y = 200.0, 当前滚动位置 scroll_offset_y = -50.0
        // 顶部热区内 (y = 105) -> 正值（向 0 方向回滚）
        let up = compute_outline_autoscroll_delta(105.0, 100.0, 400.0, -50.0, 200.0);
        assert!(up > 3.0 && up <= 12.0);
        // 底部热区内 (y = 395) -> 负值（向 -max_scroll_y 方向下滚）
        let down = compute_outline_autoscroll_delta(395.0, 100.0, 400.0, -50.0, 200.0);
        assert!(down < -3.0 && down >= -12.0);
        // 中间静默区 -> 0.0
        assert_eq!(
            compute_outline_autoscroll_delta(250.0, 100.0, 400.0, -50.0, 200.0),
            0.0
        );
        // 已滚到顶 (scroll_offset_y = 0.0) 或已滚到底 (-200.0) -> 停止滚动
        assert_eq!(
            compute_outline_autoscroll_delta(102.0, 100.0, 400.0, 0.0, 200.0),
            0.0
        );
        assert_eq!(
            compute_outline_autoscroll_delta(398.0, 100.0, 400.0, -200.0, 200.0),
            0.0
        );
    }
```

- [ ] **Step 2: 运行测试确认失败（函数尚未定义）**

Run: `cargo test -p zeroview-app hit_test_outline_drop_zone`
Expected: FAIL（`cannot find function hit_test_outline_drop_zone`）

- [ ] **Step 3: 在 `crates/zeroview-app/src/sidebar.rs` 实现纯函数并在 `crates/zeroview-app/src/editor_view.rs` 实现桥接方法**

1. 在 `crates/zeroview-app/src/sidebar.rs` 顶部（`VisibleOutlineRow` 附近）新增常量、枚举与两个纯函数：

```rust
/// 侧边栏大纲单行基础高度（经 `ui_scale::metric` 缩放后与 `uniform_list` 行高严格一致）。
pub(crate) const OUTLINE_ROW_BASE_HEIGHT: f32 = 25.0;
/// 侧边栏大纲外层上下留白（放置在 `uniform_list` 外层容器上，避免 GPUI 0.2.2 双重叠加内边距）。
pub(crate) const OUTLINE_LIST_PAD_Y: f32 = 8.0;

/// 大纲单行内的三段纵向命中区。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OutlineRowHitZone {
    Before,
    Inside,
    After,
}

/// 纯函数：根据指针坐标、大纲视口几何与滚动偏移，计算命中的可见行及三段投放区。
#[allow(clippy::too_many_arguments)]
pub(crate) fn hit_test_outline_drop_zone(
    pointer_x: f32,
    pointer_y: f32,
    list_left: f32,
    list_right: f32,
    list_top: f32,
    list_bottom: f32,
    scroll_offset_y: f32,
    pad_top: f32,
    row_height: f32,
    visible_row_count: usize,
    row_level_at: impl Fn(usize) -> u8,
) -> Option<(usize, OutlineRowHitZone)> {
    if visible_row_count == 0 || row_height <= 0.0 || list_right <= list_left || list_bottom <= list_top
    {
        return None;
    }
    // 允许适度左右/上下晃动容差，超出范围视为取消区域。
    if pointer_x < list_left - 24.0 || pointer_x > list_right + 48.0 {
        return None;
    }
    if pointer_y < list_top - 40.0 || pointer_y > list_bottom + 40.0 {
        return None;
    }

    let content_y = (pointer_y - list_top) - scroll_offset_y - pad_top;
    if content_y < 0.0 {
        return Some((0, OutlineRowHitZone::Before));
    }
    let total_height = row_height * (visible_row_count as f32);
    if content_y >= total_height {
        return Some((visible_row_count - 1, OutlineRowHitZone::After));
    }

    let row_ix = ((content_y / row_height).floor() as usize).min(visible_row_count - 1);
    let frac = ((content_y - (row_ix as f32) * row_height) / row_height).clamp(0.0, 1.0);
    let zone = if row_level_at(row_ix) >= 6 {
        // H6 在 Markdown 中无法继续嵌套子标题，仅保留上下二分排序。
        if frac < 0.5 {
            OutlineRowHitZone::Before
        } else {
            OutlineRowHitZone::After
        }
    } else if frac < 0.28 {
        OutlineRowHitZone::Before
    } else if frac <= 0.72 {
        OutlineRowHitZone::Inside
    } else {
        OutlineRowHitZone::After
    };
    Some((row_ix, zone))
}

/// 纯函数：计算大纲拖动靠近视口顶/底边缘时的单帧垂直滚动增量（GPUI 滚动偏移向上为正、向下为负）。
pub(crate) fn compute_outline_autoscroll_delta(
    pointer_y: f32,
    list_top: f32,
    list_bottom: f32,
    scroll_offset_y: f32,
    max_scroll_y: f32,
) -> f32 {
    const EDGE_ZONE: f32 = 28.0;
    const MIN_SPEED: f32 = 3.0;
    const MAX_SPEED: f32 = 12.0;

    if max_scroll_y <= 0.5 || list_bottom <= list_top {
        return 0.0;
    }
    if pointer_y < list_top + EDGE_ZONE && scroll_offset_y < -0.5 {
        let ratio = ((list_top + EDGE_ZONE - pointer_y) / EDGE_ZONE).clamp(0.0, 1.0);
        MIN_SPEED + (MAX_SPEED - MIN_SPEED) * ratio
    } else if pointer_y > list_bottom - EDGE_ZONE && scroll_offset_y > -max_scroll_y + 0.5 {
        let ratio = ((pointer_y - (list_bottom - EDGE_ZONE)) / EDGE_ZONE).clamp(0.0, 1.0);
        -(MIN_SPEED + (MAX_SPEED - MIN_SPEED) * ratio)
    } else {
        0.0
    }
}
```

2. 在 `crates/zeroview-app/src/editor_view.rs` 顶部 `use zeroview_core::{...};` 中引入 `OutlineDropPosition, OutlineMoveOutcome`，并在 `set_heading_at_line` 之后新增两个公开方法：

```rust
    /// 开始大纲拖动前收口编辑器内临时交互态并提交活跃 IME 预编辑，防止偏移漂移。
    pub fn prepare_for_outline_drag(&mut self, cx: &mut Context<Self>) {
        let was_composing = self.commit_active_composition(false, cx);
        let had_transient = self.active_table_cell.take().is_some()
            || self.table_drag.take().is_some()
            || self.active_source_block.take().is_some()
            || self.active_table_source.take().is_some()
            || self.mermaid_active.take().is_some()
            || self.mermaid_pan.take().is_some()
            || self.is_selecting
            || self.link_press.take().is_some()
            || self.pending_link_click.take().is_some();
        self.is_selecting = false;
        if was_composing {
            self.emit_document_changed(false, cx);
        } else if had_transient {
            cx.notify();
        }
    }

    /// 执行大纲章节原子搬移，同步刷新文档变更事件并将光标与视口定位至搬移后的标题。
    pub fn move_outline_section(
        &mut self,
        src_idx: usize,
        drop: OutlineDropPosition,
        cx: &mut Context<Self>,
    ) -> Option<OutlineMoveOutcome> {
        if self.doc.is_loading_full {
            return None;
        }
        self.prepare_for_outline_drag(cx);
        let outcome = self.doc.move_outline_section(src_idx, drop)?;
        self.emit_document_changed(false, cx);
        self.jump_to_byte(outcome.new_heading_byte_offset, cx);
        Some(outcome)
    }
```

- [ ] **Step 4: 运行 `zeroview-app` 单元测试验证通过**

Run: `cargo test -p zeroview-app sidebar::tests`
Expected: PASS（含新增 `hit_test_outline_drop_zone` 与 `compute_outline_autoscroll_delta` 全部通过）

- [ ] **Step 5: 提交 Task 3**

```bash
git add crates/zeroview-app/src/editor_view.rs crates/zeroview-app/src/sidebar.rs
git commit -m "feat(app): 新增编辑器大纲搬移桥接与侧边栏三段命中及自动滚动纯函数"
```

---

### Task 4: 应用层 `OutlineDrag` 状态机、侧边栏六点手柄、三段指示器与浮动预览卡片（`app_state.rs` + `sidebar.rs`）

**Files:**
- Modify: `crates/zeroview-app/src/app_state.rs`（结构体状态、生命周期清理、`on_app_mouse_move`、`on_app_mouse_up`、`on_escape`、`render` 浮动卡片与版本守卫单测）
- Modify: `crates/zeroview-app/src/sidebar.rs`（大纲六点手柄、源子树淡化、缩进对齐插入线、`Inside` 高亮与 `→ Hx` 徽标、外层 `OUTLINE_LIST_PAD_Y` 包装）

**Interfaces:**
- Consumes: Task 1–3 产出的 `OutlineDropPosition`, `is_outline_item_draggable`, `outline_subtree_end`, `preview_outline_section_move`, `MarkdownEditor::prepare_for_outline_drag`, `MarkdownEditor::move_outline_section`, `OUTLINE_ROW_BASE_HEIGHT`, `OUTLINE_LIST_PAD_Y`, `OutlineRowHitZone`, `hit_test_outline_drop_zone`, `compute_outline_autoscroll_delta`
- Produces:
  - `pub(crate) struct OutlineDropTarget`
  - `pub(crate) struct OutlineDrag`
  - `pub(crate) fn should_commit_outline_drag(...) -> bool`
  - `ZeroViewApp::begin_outline_drag`, `cancel_outline_drag`, `recompute_outline_drag_target`, `schedule_outline_drag_autoscroll`, `render_outline_drag_ghost`
  - 完整可交互的大纲栏六点手柄拖动重排 UI

- [ ] **Step 1: 在 `crates/zeroview-app/src/app_state.rs` 末尾测试模块先编写失败的版本/状态提交守卫单元测试**

在 `crates/zeroview-app/src/app_state.rs` 末尾 `mod tests` 新增：

```rust
    #[test]
    fn outline_drag_commit_guard_rejects_stale_doc_revision_loading_or_filtering() {
        assert!(should_commit_outline_drag(42, 7, 42, 7, false, false));
        // 切换文档后拒绝提交
        assert!(!should_commit_outline_drag(42, 7, 43, 7, false, false));
        // 文档修订号漂移（外部重载或编辑）后拒绝提交
        assert!(!should_commit_outline_drag(42, 7, 42, 8, false, false));
        // 大文件首屏只读加载态拒绝提交
        assert!(!should_commit_outline_drag(42, 7, 42, 7, true, false));
        // 大纲处于搜索过滤态拒绝提交
        assert!(!should_commit_outline_drag(42, 7, 42, 7, false, true));
    }
```

- [ ] **Step 2: 运行测试确认失败（`should_commit_outline_drag` 尚未定义）**

Run: `cargo test -p zeroview-app outline_drag_commit_guard`
Expected: FAIL（`cannot find function should_commit_outline_drag`）

- [ ] **Step 3: 在 `crates/zeroview-app/src/app_state.rs` 实现 `OutlineDrag` 状态机、自动滚动、生命周期清理与顶层浮动预览卡片**

1. 在 `app_state.rs` 顶部导入区补充：
   - `gpui` 导入补充 `deferred, point`；
   - `zeroview_core` 导入补充 `OutlineDropPosition, is_outline_item_draggable, outline_subtree_end, preview_outline_section_move`；
2. 在 `SidebarDragEntry` 附近新增状态结构体：

```rust
/// 当前计算出的有效大纲投放目标（携带渲染所需的可见行下标、语义投放位置与新级别）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OutlineDropTarget {
    pub visible_row_ix: usize,
    pub position: OutlineDropPosition,
    pub new_root_level: u8,
}

/// 正在进行中的大纲栏章节拖动会话。
#[derive(Clone, Debug)]
pub(crate) struct OutlineDrag {
    pub doc_id: u64,
    pub edit_revision: u64,
    pub src_outline_idx: usize,
    pub src_subtree_end_idx: usize,
    pub src_level: u8,
    pub title: String,
    pub child_count: usize,
    pub press: Point<Pixels>,
    pub pointer: Point<Pixels>,
    pub target: Option<OutlineDropTarget>,
}

/// 落盘前校验大纲拖动会话是否仍与当前文档、修订号及交互模式一致。
pub(crate) fn should_commit_outline_drag(
    drag_doc_id: u64,
    drag_edit_revision: u64,
    active_doc_id: u64,
    active_edit_revision: u64,
    is_loading_full: bool,
    is_filtering: bool,
) -> bool {
    !is_loading_full
        && !is_filtering
        && drag_doc_id == active_doc_id
        && drag_edit_revision == active_edit_revision
}
```

3. 在 `ZeroViewApp` 结构体新增字段（`sidebar_outline_scroll` 下方）并在 `ZeroViewApp::new` 中初始化为 `None` / `false`：

```rust
    /// 正在进行中的大纲栏章节拖动会话。
    pub(crate) outline_drag: Option<OutlineDrag>,
    /// 大纲拖动边缘自动滚动的下一帧回调是否已排期。
    outline_drag_scroll_pending: bool,
```

4. 在 `ZeroViewApp` 上实现大纲拖动控制与顶层预览卡片渲染方法：

```rust
    /// 取消当前大纲拖动会话。
    pub(crate) fn cancel_outline_drag(&mut self, cx: &mut Context<Self>) {
        if self.outline_drag.take().is_some() {
            cx.notify();
        }
    }

    /// 按住大纲行左侧六点句柄时启动章节拖动。
    pub(crate) fn begin_outline_drag(
        &mut self,
        src_outline_idx: usize,
        press: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.config.sidebar_tab != SidebarTab::Outline
            || !self.outline_filter_input.read(cx).text().trim().is_empty()
        {
            return;
        }
        self.dismiss_active_popover(cx);
        let Some(ed) = self.active_editor() else {
            return;
        };
        ed.update(cx, |e, cx| e.prepare_for_outline_drag(cx));

        let drag = {
            let ed_ref = ed.read(cx);
            let doc = &ed_ref.doc;
            if doc.is_loading_full
                || !is_outline_item_draggable(&doc.blocks, &doc.outline, src_outline_idx)
            {
                return;
            }
            let item = &doc.outline[src_outline_idx];
            let subtree_end = outline_subtree_end(&doc.outline, src_outline_idx);
            OutlineDrag {
                doc_id: doc.id,
                edit_revision: doc.edit_revision,
                src_outline_idx,
                src_subtree_end_idx: subtree_end,
                src_level: item.level,
                title: item.title.clone(),
                child_count: subtree_end.saturating_sub(src_outline_idx + 1),
                press,
                pointer: press,
                target: None,
            }
        };
        self.outline_drag = Some(drag);
        cx.notify();
    }

    /// 根据当前指针坐标与 `sidebar_outline_scroll` 视口几何实时重算落点目标。
    fn recompute_outline_drag_target(&mut self, cx: &mut Context<Self>) {
        let Some(drag_snapshot) = self.outline_drag.as_ref().map(|d| {
            (
                d.doc_id,
                d.edit_revision,
                d.src_outline_idx,
                d.pointer,
            )
        }) else {
            return;
        };
        let (drag_doc_id, drag_rev, src_outline_idx, pointer) = drag_snapshot;
        let is_filtering = !self.outline_filter_input.read(cx).text().trim().is_empty();
        let Some(ed) = self.active_editor() else {
            self.outline_drag = None;
            return;
        };
        let ed_ref = ed.read(cx);
        let doc = &ed_ref.doc;
        if self.config.sidebar_tab != SidebarTab::Outline
            || !should_commit_outline_drag(
                drag_doc_id,
                drag_rev,
                doc.id,
                doc.edit_revision,
                doc.is_loading_full,
                is_filtering,
            )
        {
            self.outline_drag = None;
            return;
        }

        let visible_rows =
            crate::sidebar::build_visible_outline_rows(&doc.outline, &doc.outline_collapsed);
        let (list_bounds, scroll_offset) = {
            let state = self.sidebar_outline_scroll.0.borrow();
            (state.base_handle.bounds(), state.base_handle.offset())
        };
        let row_h = f32::from(crate::ui_scale::metric(
            crate::sidebar::OUTLINE_ROW_BASE_HEIGHT,
        ));
        let hit = crate::sidebar::hit_test_outline_drop_zone(
            f32::from(pointer.x),
            f32::from(pointer.y),
            f32::from(list_bounds.left()),
            f32::from(list_bounds.right()),
            f32::from(list_bounds.top()),
            f32::from(list_bounds.bottom()),
            f32::from(scroll_offset.y),
            0.0,
            row_h,
            visible_rows.len(),
            |row_ix| {
                visible_rows
                    .get(row_ix)
                    .and_then(|r| doc.outline.get(r.outline_index))
                    .map(|item| item.level)
                    .unwrap_or(1)
            },
        );

        let next_target = hit.and_then(|(visible_row_ix, zone)| {
            let target_outline_idx = visible_rows.get(visible_row_ix)?.outline_index;
            let position = match zone {
                crate::sidebar::OutlineRowHitZone::Before => {
                    OutlineDropPosition::Before(target_outline_idx)
                }
                crate::sidebar::OutlineRowHitZone::Inside => {
                    OutlineDropPosition::Inside(target_outline_idx)
                }
                crate::sidebar::OutlineRowHitZone::After => {
                    OutlineDropPosition::After(target_outline_idx)
                }
            };
            let preview = preview_outline_section_move(
                &doc.buffer,
                &doc.blocks,
                &doc.outline,
                src_outline_idx,
                position,
            )?;
            Some(OutlineDropTarget {
                visible_row_ix,
                position,
                new_root_level: preview.new_root_level,
            })
        });

        if let Some(drag) = self.outline_drag.as_mut() {
            drag.target = next_target;
        }
    }

    /// 计算当前大纲拖动的边缘自动滚动单帧增量（不处于水平容差内或未到热区时返回 `0.0`）。
    fn current_outline_drag_autoscroll_delta(&self) -> f32 {
        let Some(drag) = self.outline_drag.as_ref() else {
            return 0.0;
        };
        let (list_bounds, scroll_offset, max_offset) = {
            let state = self.sidebar_outline_scroll.0.borrow();
            (
                state.base_handle.bounds(),
                state.base_handle.offset(),
                state.base_handle.max_offset(),
            )
        };
        let px_x = f32::from(drag.pointer.x);
        if px_x < f32::from(list_bounds.left()) - 24.0
            || px_x > f32::from(list_bounds.right()) + 48.0
        {
            return 0.0;
        }
        crate::sidebar::compute_outline_autoscroll_delta(
            f32::from(drag.pointer.y),
            f32::from(list_bounds.top()),
            f32::from(list_bounds.bottom()),
            f32::from(scroll_offset.y),
            f32::from(max_offset.height),
        )
    }

    /// 排期下一帧推进大纲边缘自动滚动并重算落点。
    fn schedule_outline_drag_autoscroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.outline_drag_scroll_pending || self.outline_drag.is_none() {
            return;
        }
        self.outline_drag_scroll_pending = true;
        cx.on_next_frame(window, |this, window, cx| {
            this.outline_drag_scroll_pending = false;
            let delta = this.current_outline_drag_autoscroll_delta();
            if delta.abs() < 0.01 {
                return;
            }
            {
                let state = this.sidebar_outline_scroll.0.borrow();
                let cur = state.base_handle.offset();
                let max_y = f32::from(state.base_handle.max_offset().height).max(0.0);
                let next_y = (f32::from(cur.y) + delta).clamp(-max_y, 0.0);
                state.base_handle.set_offset(point(cur.x, px(next_y)));
            }
            this.recompute_outline_drag_target(cx);
            cx.notify();
            if this.current_outline_drag_autoscroll_delta().abs() >= 0.01 {
                this.schedule_outline_drag_autoscroll(window, cx);
            }
        });
    }

    /// 鼠标松手结束大纲拖动：校验通过则提交原子搬移，否则静默取消。
    fn finish_outline_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.outline_drag.take() else {
            return;
        };
        let is_filtering = !self.outline_filter_input.read(cx).text().trim().is_empty();
        if let (Some(target), Some(ed)) = (drag.target, self.active_editor()) {
            let can_commit = {
                let doc = &ed.read(cx).doc;
                self.config.sidebar_tab == SidebarTab::Outline
                    && should_commit_outline_drag(
                        drag.doc_id,
                        drag.edit_revision,
                        doc.id,
                        doc.edit_revision,
                        doc.is_loading_full,
                        is_filtering,
                    )
            };
            if can_commit {
                let outcome = ed.update(cx, |e, cx| {
                    e.move_outline_section(drag.src_outline_idx, target.position, cx)
                });
                if outcome.is_some() {
                    self.scroll_outline_to_active(cx);
                    self.focus_active_editor(window, cx);
                }
            }
        }
        cx.notify();
    }

    /// 渲染跟随鼠标的大纲拖动浮动预览卡片（顶层绝对定位，不拦截鼠标事件）。
    fn render_outline_drag_ghost(&self, drag: &OutlineDrag, window: &Window) -> impl IntoElement {
        let c = &self.theme.colors;
        let vp = window.viewport_size();
        let max_x = (f32::from(vp.width) - 260.0).max(8.0);
        let max_y = (f32::from(vp.height) - 44.0).max(8.0);
        let gx = (f32::from(drag.pointer.x) + 14.0).clamp(8.0, max_x);
        let gy = (f32::from(drag.pointer.y) + 12.0).clamp(8.0, max_y);
        let dot_col = c.accent.gpui();

        let mut dots = div().flex().flex_col().gap(px(2.0)).flex_shrink_0();
        for _ in 0..3 {
            dots = dots.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(2.0))
                    .child(div().w(px(2.0)).h(px(2.0)).rounded(px(1.0)).bg(dot_col))
                    .child(div().w(px(2.0)).h(px(2.0)).rounded(px(1.0)).bg(dot_col)),
            );
        }

        let (badge_text, badge_bg, badge_fg, badge_border) = match drag.target {
            Some(t) if t.new_root_level != drag.src_level => (
                format!("H{} → H{}", drag.src_level, t.new_root_level),
                c.accent_soft.gpui(),
                c.accent.gpui(),
                c.accent.gpui(),
            ),
            Some(t) => (
                format!("H{}", t.new_root_level),
                c.border_subtle.gpui(),
                c.text_secondary.gpui(),
                c.border.gpui(),
            ),
            None => (
                "松手取消".to_string(),
                c.border_subtle.gpui(),
                c.text_muted.gpui(),
                c.border.gpui(),
            ),
        };

        deferred(
            div()
                .absolute()
                .left(px(gx))
                .top(px(gy))
                .max_w(px(252.0))
                .px_2p5()
                .py_1()
                .rounded(px(6.0))
                .bg(c.popup_bg.gpui())
                .border_1()
                .border_color(if drag.target.is_some() {
                    c.accent.gpui()
                } else {
                    c.border.gpui()
                })
                .shadow_md()
                .flex()
                .flex_row()
                .items_center()
                .gap_1p5()
                .text_xs()
                .text_color(c.text_primary.gpui())
                .child(dots)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(drag.title.clone()),
                )
                .when(drag.child_count > 0, |d| {
                    d.child(
                        div()
                            .flex_shrink_0()
                            .px_1()
                            .py(px(1.0))
                            .rounded(px(3.0))
                            .bg(c.border_subtle.gpui())
                            .text_color(c.text_muted.gpui())
                            .child(format!("+{} 节", drag.child_count)),
                    )
                })
                .child(
                    div()
                        .flex_shrink_0()
                        .px_1p5()
                        .py(px(1.0))
                        .rounded(px(3.0))
                        .bg(badge_bg)
                        .border_1()
                        .border_color(badge_border)
                        .text_color(badge_fg)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(badge_text),
                ),
        )
        .with_priority(2)
    }
```

5. 接入事件与生命周期清理点（`app_state.rs`）：
   - `on_app_mouse_move`（在 `is_resizing_sidebar` 之后、编辑器滚动条拖动之前）：
     ```rust
     if self.outline_drag.is_some() {
         if let Some(drag) = self.outline_drag.as_mut() {
             drag.pointer = event.position;
         }
         self.recompute_outline_drag_target(cx);
         if self.current_outline_drag_autoscroll_delta().abs() >= 0.01 {
             self.schedule_outline_drag_autoscroll(window, cx);
         }
         cx.notify();
         return;
     }
     ```
   - `on_app_mouse_up`（将第二个参数改为 `window: &mut Window`）：
     ```rust
     if self.outline_drag.is_some() {
         self.finish_outline_drag(window, cx);
     }
     ```
   - `on_escape`（最高优先级分支之前）：
     ```rust
     if self.outline_drag.take().is_some() {
         cx.notify();
         return;
     }
     ```
   - `dismiss_doc_bound_picker_if_matches`：若 `self.outline_drag.as_ref().is_some_and(|d| doc_id.is_none_or(|id| d.doc_id == id))` 则 `self.outline_drag = None; cx.notify();`；
   - `outline_filter_input` 订阅（`s7`）：`this.outline_drag = None;`；
   - `set_sidebar_open`：若 `!open` 则 `self.outline_drag = None;`；
   - `switch_tab` / `activate_existing_tab` / `close_tab_now` / `close_tabs_now` / `on_show_files` / `on_show_search`：同步清理 `self.outline_drag = None;`；
   - `ZeroViewApp::render` 根容器：
     - 挂载 `.when(self.outline_drag.is_some(), |d| d.cursor(CursorStyle::ClosedHand))`；
     - 在 `.when(self.has_active_overlay(), ...)` 之后挂载：
       ```rust
       .when_some(self.outline_drag.as_ref(), |d, drag| {
           d.child(self.render_outline_drag_ghost(drag, window))
       })
       ```

- [ ] **Step 4: 在 `crates/zeroview-app/src/sidebar.rs` 接入六点拖动手柄、源子树淡化、缩进对齐插入线与 `Inside` 高亮**

1. 在 `crates/zeroview-app/src/sidebar.rs` 顶部导入区补充 `CursorStyle` 与 `OutlineDropPosition, is_outline_item_draggable`，并在切换「文件 / 搜索」页签的 `on_click` 中补充 `this.cancel_outline_drag(cx);`。
2. 定义行级拖动状态结构与六点图标辅助方法，并扩展 `render_outline_row`：

```rust
/// 未过滤大纲单行的拖动交互与视觉反馈状态。
#[derive(Clone, Copy, Debug)]
struct OutlineRowDragState {
    draggable: bool,
    is_drag_source_root: bool,
    in_drag_subtree: bool,
    any_drag_active: bool,
    drop_before_level: Option<u8>,
    drop_after_level: Option<u8>,
    drop_inside_level: Option<u8>,
}

/// 构造大纲行左侧 2×3 六点把手（与表格行拖动手柄视觉一致）。
fn build_outline_grip_dots(dot_color: Hsla) -> Div {
    let mut dots = div().flex().flex_col().gap(px(2.0)).items_center();
    for _ in 0..3 {
        dots = dots.child(
            div()
                .flex()
                .flex_row()
                .gap(px(2.0))
                .child(div().w(px(2.0)).h(px(2.0)).rounded(px(1.0)).bg(dot_color))
                .child(div().w(px(2.0)).h(px(2.0)).rounded(px(1.0)).bg(dot_color)),
        );
    }
    dots
}

/// 构造对齐目标新层级缩进的水平插入线（含左侧实心圆点）。
fn render_outline_drop_line(is_top: bool, target_level: u8, accent: Hsla) -> AnyElement {
    let left_offset = 6.0 + 14.0 + (target_level.saturating_sub(1) as f32) * 12.0 + 2.0;
    let mut line = div()
        .absolute()
        .left(px(left_offset))
        .right(px(6.0))
        .h(px(2.0))
        .bg(accent)
        .rounded_full()
        .child(
            div()
                .absolute()
                .left(px(-3.0))
                .top(px(-2.0))
                .w(px(6.0))
                .h(px(6.0))
                .rounded_full()
                .bg(accent),
        );
    line = if is_top {
        line.top(px(0.0))
    } else {
        line.bottom(px(0.0))
    };
    line.into_any_element()
}
```

在 `render_outline_row` 中接收 `drag_state: Option<OutlineRowDragState>`：

```rust
    #[allow(clippy::too_many_arguments)]
    fn render_outline_row(
        &self,
        id_prefix: &'static str,
        ix: usize,
        level: u8,
        byte_offset: usize,
        active: bool,
        is_direct: bool,
        left_slot: AnyElement,
        title_el: AnyElement,
        drag_state: Option<OutlineRowDragState>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let c = &self.theme.colors;
        let row_h = ui_scale::metric(OUTLINE_ROW_BASE_HEIGHT);
        let accent = c.accent.gpui();
        let accent_soft = c.accent_soft.gpui();
        let text_primary = c.text_primary.gpui();
        let text_secondary = c.text_secondary.gpui();
        let text_muted = c.text_muted.gpui();
        let border_subtle = c.border_subtle.gpui();
        let row_group = SharedString::from(format!("{id_prefix}-{ix}"));
        let indent = if drag_state.is_some() {
            px((level.saturating_sub(1) as f32) * 12.0 + 2.0)
        } else {
            px((level.saturating_sub(1) as f32) * 12.0 + 6.0)
        };

        let grip_slot: Option<AnyElement> = drag_state.map(|ds| {
            let show_grip = ds.draggable && (!ds.any_drag_active || ds.is_drag_source_root);
            let mut slot = div()
                .id(("sb-outline-grip", ix))
                .w(px(14.0))
                .h_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(3.0));
            if show_grip {
                if ds.is_drag_source_root {
                    slot = slot
                        .cursor(CursorStyle::ClosedHand)
                        .child(div().w(px(3.0)).h(px(14.0)).rounded_full().bg(accent));
                } else {
                    slot = slot
                        .cursor(CursorStyle::OpenHand)
                        .opacity(0.0)
                        .hover(|s| s.opacity(1.0))
                        .group_hover(row_group.clone(), |s| s.opacity(1.0))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.begin_outline_drag(ix, ev.position, cx);
                            }),
                        )
                        .child(build_outline_grip_dots(text_muted));
                }
            }
            slot.into_any_element()
        });

        let in_drag_subtree = drag_state.is_some_and(|ds| ds.in_drag_subtree);
        let drop_inside_level = drag_state.and_then(|ds| ds.drop_inside_level);
        let drop_before_level = drag_state.and_then(|ds| ds.drop_before_level);
        let drop_after_level = drag_state.and_then(|ds| ds.drop_after_level);

        div()
            .relative()
            .w_full()
            .h(row_h)
            .px_1p5()
            .py(px(0.5))
            .child(
                div()
                    .id((id_prefix, ix))
                    .group(row_group)
                    .w_full()
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .pr_2()
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .text_xs()
                    .when(in_drag_subtree, |d| d.opacity(0.42))
                    .when(drop_inside_level.is_some(), |d| {
                        d.bg(accent_soft).border_1().border_color(accent)
                    })
                    .font_weight(if is_direct && (active || level == 1) {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .when(active && drop_inside_level.is_none(), |d| {
                        d.border_l_2().border_color(accent)
                    })
                    .text_color(if active || drop_inside_level.is_some() {
                        accent
                    } else if is_direct {
                        text_secondary
                    } else {
                        text_muted
                    })
                    .when(!drag_state.is_some_and(|ds| ds.any_drag_active), |d| {
                        d.hover(move |s| s.bg(border_subtle).text_color(text_primary))
                    })
                    .children(grip_slot)
                    .child(div().w(indent).flex_shrink_0())
                    .child(left_slot)
                    .child(div().flex_1().min_w_0().truncate().child(title_el))
                    .when_some(drop_inside_level, |d, new_lvl| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .ml_1()
                                .px_1()
                                .rounded(px(3.0))
                                .bg(accent)
                                .text_color(c.editor_bg.gpui())
                                .text_xs()
                                .child(format!("→ H{new_lvl}")),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.outline_drag.is_some() {
                            return;
                        }
                        if let Some(ed) = this.active_editor() {
                            ed.update(cx, |e, cx| e.jump_to_byte(byte_offset, cx));
                            this.focus_active_editor(window, cx);
                            cx.notify();
                        }
                    })),
            )
            .when_some(drop_before_level, |d, lvl| {
                d.child(render_outline_drop_line(true, lvl, accent))
            })
            .when_some(drop_after_level, |d, lvl| {
                d.child(render_outline_drop_line(false, lvl, accent))
            })
            .into_any_element()
    }
```

3. 在 `render_sidebar_outline_tab` 中：
   - 过滤态分支调用 `this.render_outline_row(..., None, cx)`；
   - 未过滤态分支中，`visible_slice` 额外携带 `(row_ix, draggable)`，基于 `this.outline_drag.as_ref()` 计算每行的 `OutlineRowDragState` 并传入 `render_outline_row(..., Some(drag_state), cx)`：

```rust
let drag_state = match this.outline_drag.as_ref() {
    Some(drag) => {
        let mut drop_before_level = None;
        let mut drop_after_level = None;
        let mut drop_inside_level = None;
        if let Some(t) = drag.target
            && t.visible_row_ix == row_ix
        {
            match t.position {
                OutlineDropPosition::Before(_) => drop_before_level = Some(t.new_root_level),
                OutlineDropPosition::After(_) => drop_after_level = Some(t.new_root_level),
                OutlineDropPosition::Inside(_) => drop_inside_level = Some(t.new_root_level),
            }
        }
        OutlineRowDragState {
            draggable,
            is_drag_source_root: ix == drag.src_outline_idx,
            in_drag_subtree: ix >= drag.src_outline_idx && ix < drag.src_subtree_end_idx,
            any_drag_active: true,
            drop_before_level,
            drop_after_level,
            drop_inside_level,
        }
    }
    None => OutlineRowDragState {
        draggable,
        is_drag_source_root: false,
        in_drag_subtree: false,
        any_drag_active: false,
        drop_before_level: None,
        drop_after_level: None,
        drop_inside_level: None,
    },
};
```

   - 将未过滤分支的 `uniform_list(...).flex_1().h_full().py_2().track_scroll(...)` 替换为外层留白包装，避免 GPUI `uniform_list` 内部双重叠加 `padding.top`：

```rust
div()
    .flex_1()
    .min_h_0()
    .flex()
    .flex_col()
    .py(px(OUTLINE_LIST_PAD_Y))
    .child(
        uniform_list("sb-outline-scroll", row_count, /* processor */)
            .flex_1()
            .h_full()
            .track_scroll(self.sidebar_outline_scroll.clone()),
    )
    .into_any_element()
```

- [ ] **Step 5: 运行完整测试与 Clippy 校验**

Run:
```bash
cargo test --workspace
cargo clippy --workspace --all-targets
```
Expected:
- `cargo test --workspace`：全部测试 PASS（0 failed）；
- `cargo clippy --workspace --all-targets`：0 error，改动文件 0 warning。

- [ ] **Step 6: 提交 Task 4**

```bash
git add crates/zeroview-app/src/app_state.rs crates/zeroview-app/src/sidebar.rs
git commit -m "feat(app): 实现大纲栏六点手柄拖动重排、三段落点指示、自动滚动与实时预览卡片"
```
