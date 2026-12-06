# ZeroView 大纲栏章节拖动重排功能设计规格

- **日期**：2026-12-06
- **适用仓库**：`ZeroView_2`（Rust + GPUI `0.2.2`）
- **所属路线**：文本内容拖动重排体系 · **子项目 1 / 2**（后续子项目 2「正文编辑区内容块拖动重排」将直接复用本规格在 `zeroview-core` 沉淀的通用行区间原子搬移引擎）
- **状态**：设计已确认，待审阅规格并拆解实施计划

---

## 1. 背景与目标

ZeroView 已在编辑器 GFM 表格中实现了基于悬停六点把手的平滑行/列拖动重排体验（`TableDrag`），而侧边栏「大纲（Outline）」当前仅支持点击跳转、搜索过滤与折叠展开，尚不能通过拖动直接重排章节结构。长文写作与文档重构时，用户只能手动在正文中反复选中、剪切、粘贴整块章节并逐个调整子标题的 `#` 级别。

本特性在侧边栏大纲栏提供**类似表格行拖动的精准手感**，同时贴合 Markdown 树形大纲的结构语义：

1. **整行可抓 + 防误触阈值**：大纲任意可拖动行的**整行区域**（除左侧折叠箭头外）均可按下抓取，移动达到 `4px` 阈值后切入拖动挤压态，小于阈值松手仍为纯点击跳转；悬停时左侧保留柔和 2×3 六点提示图标；
2. **三段落点 + 自动层级同步**：
   - 拖至目标标题行**上边缘（`Before`）**或**下边缘（`After`）**：插入到目标章节前/后，并自动将源章节根标题对齐为目标同级（成为其前/后兄弟节点）；
   - 拖至目标标题行**中间（`Inside`）**：嵌套为目标章节的末位子章节（根级别设为 `min(T + 1, 6)`，`H6` 目标禁用中间嵌套）；
   - 源章节内的全部子标题按相同层级差 `level_delta` 同步升降级并安全钳位至 `1..=6`；
3. **类表格实时挤压让位 + 贴合列表悬浮条 + 清晰落位空槽**：
   - 起拖激活时，将源章节及其展开可见的子标题收拢为一张**与大纲列等宽、垂直贴合抓点且带投影的实体悬浮条**（缩进随目标层级实时变化，右侧显示 `+N 节` 与 `H2 → H3` / `子级 → H3` / `原位` / `松手取消` 徽标）；
   - 其余大纲行在虚拟列表内以 `0.35` 指数缓动（同构于 `TableDrag`）实时上下挤压让位，并在落点处清晰腾出一个**按目标层级缩进对齐的醒目落位空槽**（`落在此处 · Hx` / `放入子级 · Hx`），`Inside` 目标父行同步高亮；
   - 松手后执行类似 `TableSettle` 的 `0.62` 平滑滑入过渡；
   - 基于 `UniformListScrollHandle` 实现 $O(1)$ 零探针命中与列表顶/底边缘平滑自动滚动，兼容上千条标题的大文档；
4. **原子单步撤销与内核通用化**：
   - 在 `zeroview-core` 沉淀独立的 `reorder.rs` 模块，提供通用块对齐行区间原子搬移原语（供后续子项目 2 直接复用）；
   - 整块搬移与 `#` 级别重写合并为单条编辑记录，单次 `⌘Z` / `⇧⌘Z` 完整撤销/重做，并精确保真大纲折叠态、空行分隔风格与文档原有尾随换行。

### 非目标（保持范围克制）
- 不在本子项目中实现正文画布内的段落/块左侧六点拖动手柄（留作子项目 2，复用 `reorder.rs`）；
- 不在大纲栏引入多选（`Shift` / `⌘` 多选）批量拖动；
- 不在大纲搜索过滤态下启用拖动（过滤列表为非连续子集，插入位置存在语义歧义）；
- 不支持拖动嵌套在多行 HTML 块（`BlockKind::HtmlBlock`）内部的 `<h1>`–`<h6>` 标题。

---

## 2. 架构总览与数据流

全链路按「纯逻辑规划 → 文档原子执行 → 应用层指针状态机 → 侧边栏与顶层浮层渲染」划分为 4 个清晰边界：

```mermaid
flowchart LR
    A["zeroview-core/src/reorder.rs\n通用行区间搬移 + 大纲子树规划\npreview / plan_outline_section_move"] <--> B["zeroview-core/src/document.rs\nDocument::move_line_range\nDocument::move_outline_section\n单步 Undo + 折叠态置换保真"]
    B <--> C["zeroview-app/src/editor_view.rs\nMarkdownEditor::move_outline_section\n清理编辑态 / 同步光标与视口"]
    C <--> D["zeroview-app/src/app_state.rs\nOutlineDrag 指针状态机\n版本守卫 / 自动滚动帧循环 / 浮层卡片"]
    D <--> E["zeroview-app/src/sidebar.rs\n六点手柄 / 三段纯函数命中\n缩进插入线与嵌套高亮"]
```

- **单真源与零竞态**：文档改动统一经 `Document::replace_range_with_selection` 提交；`OutlineDrag` 绑定启动瞬间的 `(doc_id, edit_revision)`，任何切标签页、外部重载、切侧边栏页签或文档修改均立即取消拖动，杜绝误写旧快照。
- **零探针虚拟列表命中**：复用 `UniformListScrollHandle` 内置的 `base_handle`（视口 bounds、滚动偏移与滚动上限）及 `last_item_size`（实测行高），无需给每个可见行挂载额外 `SlotProbe` 元素即可完成像素级三段命中与平滑边缘滚动。

---

## 3. 分模块详细设计

### 3.1 核心纯逻辑层：`crates/zeroview-core/src/reorder.rs`

新建独立模块并在 `crates/zeroview-core/src/lib.rs` 中导出公开类型与函数。

#### 3.1.1 公开数据结构

```rust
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
    /// 源子树覆盖的大纲下标范围 `src_idx..subtree_end_idx`。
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
```

#### 3.1.2 辅助查询与块边界不变式

1. **实际内容行数 `content_line_count(buffer)` 与 `content_end_byte(buffer)`**：
   - `ropey::Rope` 对以 `\n` 结尾的文本会在 `len_lines()` 末尾附带一个空哨兵行；
   - 定义 `has_trailing_nl = buffer.len_bytes() > 0 && buffer.slice_string((len - 1)..len) == "\n"`；
   - 定义 `content_line_count = if has_trailing_nl { buffer.len_lines() - 1 } else { buffer.len_lines() }`，`content_end_byte = if has_trailing_nl { buffer.len_bytes() - 1 } else { buffer.len_bytes() }`。所有行搬移算法均在 `0..content_line_count` 闭区间上运算，从而天然无损保留文档原有尾随 `\n` 风格。
2. **大纲子树范围 `outline_subtree_end(outline, idx)`**：
   - 从 `idx + 1` 向后扫描，直到遇到首个 `item.level <= outline[idx].level` 或到达 `outline.len()`；返回独占终点 `subtree_end`。
3. **可拖动性判断 `is_outline_item_draggable(blocks, outline, idx)`**：
   - 仅当 `outline.get(idx)` 存在且 `blocks.get(item.block_index)` 为单行 `BlockKind::Heading` 时返回 `true`；嵌套在 `BlockKind::HtmlBlock` 内的标题返回 `false`。
4. **块边界不分裂守卫 `is_block_aligned_line(blocks, line)`**：
   - 通过二分查找定位覆盖 `line` 的块，要求不存在任何 `block` 满足 `block.line_range.start < line && line < block.line_range.end`；
   - 保证 `src_start`、`src_end` 与 `insert_line` 永远不会腰斩 `CodeBlock`、`MathBlock`、`Table`、`Frontmatter` 或多行 `HtmlBlock`。

#### 3.1.3 通用行区间原子搬移算法：`plan_move_line_range`

```rust
pub fn plan_move_line_range(
    buffer: &TextBuffer,
    blocks: &[MarkdownBlock],
    src_line_range: Range<usize>,
    insert_line: usize,
    transformed_src_core: Option<&str>,
) -> Option<LineRangeMovePlan>
```

执行步骤：
1. **前置校验**：
   - 令 `n = content_line_count(buffer)`；要求 `src_line_range.start < src_line_range.end <= n` 且 `insert_line <= n`；
   - 校验 `src_line_range.start`、`src_line_range.end`、`insert_line` 均通过 `is_block_aligned_line`；
   - 使用 `blocks` 逆向剥离 `src_line_range` 末尾连续的 `BlockKind::BlankLine`（绝不触碰代码块/HTML 块内空行），得到 `core_end`（要求 `src_start < core_end`）；
   - 提取源正文切片 `orig_core`（不含 `core_end - 1` 行的末尾 `\n`）；若调用方传入 `transformed_src_core` 则采用新串 `moved_core`，否则直接复用 `orig_core`。
2. **三类搬移路径**：
   - **路径 1（原地内容变化）**：当 `insert_line` 落入 `src_start..=src_end` 或 `src` 与 `insert_line` 之间不存在任何非空行时：
     - 若 `moved_core == orig_core`，返回 `None`（无变化 no-op）；
     - 否则仅替换 `line_start_byte(src_start)..line_content_end_byte(core_end - 1)` 为 `moved_core`，`new_moved_start_byte = line_start_byte(src_start)`。
   - **路径 2（上移：`insert_line < src_start`）**：
     - 剥离 `insert_line..src_start` 末尾连续 `BlockKind::BlankLine` 得到 `middle_core_end` 与 `middle_trailing_blanks`；
     - 扫描 `core_end..n` 紧随其后的连续 `BlockKind::BlankLine` 得到 `src_trailing_blanks`；令 `src_at_eof = core_end + src_trailing_blanks >= n`；
     - 若 `middle_core_end == insert_line`（上方仅有空行，无非空块），按路径 1 处理；
     - 段间分隔符：`sep = if src_trailing_blanks > 0 || middle_trailing_blanks > 0 { "\n\n" } else { "\n" }`；
     - 若 `src_at_eof`：替换 `line_start_byte(insert_line)..content_end_byte` 为 `{moved_core}{sep}{middle_core}`（保留文档尾随 `\n`）；
     - 若 `!src_at_eof`：替换 `line_start_byte(insert_line)..line_start_byte(core_end + src_trailing_blanks)` 为 `{moved_core}{sep}{middle_core}{sep}`；
     - `new_moved_start_byte = line_start_byte(insert_line)`。
   - **路径 3（下移：`insert_line >= core_end`）**：
     - 跳过 `core_end..insert_line` 起始连续 `BlockKind::BlankLine` 得到 `middle_start` 与 `src_trailing_blanks`；
     - 剥离 `middle_start..insert_line` 末尾连续 `BlockKind::BlankLine` 得到 `middle_core_end` 与 `middle_trailing_blanks`；
     - 若 `middle_start >= middle_core_end`（中间无非空块），按路径 1 处理；
     - 令 `insert_at_eof = insert_line >= n` 或 `insert_line..n` 全部为 `BlockKind::BlankLine`；
     - 段间分隔符：`sep = if src_trailing_blanks > 0 || middle_trailing_blanks > 0 { "\n\n" } else { "\n" }`；
     - 若 `insert_at_eof`：替换 `line_start_byte(src_start)..content_end_byte` 为 `{middle_core}{sep}{moved_core}`；
     - 若 `!insert_at_eof`：替换 `line_start_byte(src_start)..line_start_byte(insert_line)` 为 `{middle_core}{sep}{moved_core}{sep}`；
     - `new_moved_start_byte = line_start_byte(src_start) + middle_core.len() + sep.len()`。

#### 3.1.4 大纲章节搬移与层级同步重写：`preview_outline_section_move` & `plan_outline_section_move`

1. **合法性与目标参数推算**：
   - 校验 `is_outline_item_draggable(blocks, outline, src_idx)`；
   - 计算 `src_end_idx = outline_subtree_end(outline, src_idx)`；
   - 校验 `target_idx < outline.len()` 且 `!(src_idx..src_end_idx).contains(&target_idx)`（严禁拖到自身或子孙节点上）；
   - 根据 `OutlineDropPosition` 确定 `(insert_outline_idx, new_root_level, auto_expand_old_target_idx)`：
     - `Before(t)` → `(t, outline[t].level, None)`
     - `After(t)` → `(outline_subtree_end(outline, t), outline[t].level, None)`
     - `Inside(t)` → 若 `outline[t].level >= 6` 则直接返回 `None`；否则 `(outline_subtree_end(outline, t), outline[t].level + 1, Some(t))`
   - 换算物理行号：
     - `src_start_line = outline[src_idx].line`
     - `src_end_line = section_boundary_line(blocks, outline, src_end_idx, n)`；
     - `insert_line = section_boundary_line(blocks, outline, insert_outline_idx, n)`；
     - 其中 `section_boundary_line(blocks, outline, idx, n)` 规则为：若 `idx >= outline.len()` 返回 `n`；若 `outline[idx]` 是其所属块的第一个大纲项（即 `idx == 0 || outline[idx - 1].block_index != outline[idx].block_index`），返回 `blocks[outline[idx].block_index].line_range.start`（从而对常见 `<div align="center"><h1>...</h1></div>` 单标题 HTML 块自然对齐到外层 `<div>` 之前，不误伤相邻 Markdown 章节）；若同一多行 `HtmlBlock` 内存在多个标题且落点指向非首个标题，则返回 `outline[idx].line`，随后由 `is_block_aligned_line` 精确拦截，杜绝腰斩 HTML 容器。
2. **子树 Markdown 标题级别重写**：
   - 计算 `level_delta = new_root_level as isize - outline[src_idx].level as isize`；
   - 仅当 `level_delta != 0` 时，遍历 `blocks` 中处于 `src_start_line..core_end` 范围内的 `BlockKind::Heading { level, marker_range, .. }` 块：
     - 校验 `marker_range` 落在源正文切片内且起止均为 UTF-8 字符边界；
     - 计算 `next_level = (*level as isize + level_delta).clamp(1, 6) as u8`；
     - 将该段 `marker_range` 替换为 `format!("{} ", "#".repeat(next_level as usize))`，正文文字、行内格式与代码块内容一字不动。
3. **`preview_outline_section_move`**：
   - 执行上述所有校验、计算 `new_root_level` 与 `level_delta`，并仅在 `level_delta == 0` 时检查源与目标之间是否确有非空块以排除 no-op，**零字符串拷贝**即可返回 `Option<OutlineMovePreview>`，供鼠标每帧实时调用。

---

### 3.2 文档内核薄入口：`crates/zeroview-core/src/document.rs`

在 `Document` 上新增两个公开方法：

1. **`Document::move_line_range(&mut self, src_line_range: Range<usize>, insert_line: usize) -> Option<usize>`**（通用底层接口，直接服务后续子项目 2）：
   - 若 `self.is_loading_full` 返回 `None`；
   - 调用 `plan_move_line_range(&self.buffer, &self.blocks, src_line_range, insert_line, None)`；
   - 调用 `self.replace_range_with_selection(plan.replace_byte_range, &plan.replacement, Selection::collapsed(plan.new_moved_start_byte))`；
   - 返回 `Some(plan.new_moved_start_byte)`。
2. **`Document::move_outline_section(&mut self, src_idx: usize, drop: OutlineDropPosition) -> Option<OutlineMoveOutcome>`**：
   - 若 `self.is_loading_full` 返回 `None`；
   - 调用 `plan_outline_section_move(&self.buffer, &self.blocks, &self.outline, src_idx, drop)`；
   - 搬移前快照 `old_outline` 及其中处于 `self.outline_collapsed` 的**旧大纲下标集合** `old_collapsed_indices`；
   - 调用 `self.replace_range_with_selection(plan.line_plan.replace_byte_range, &plan.line_plan.replacement, Selection::collapsed(plan.line_plan.new_moved_start_byte))`（自动完成增量重解析与单步撤销压栈）；
   - 按确定的大纲下标置换函数 `permute_outline_index(old_idx, src_range, insert_outline_idx)` 重建 `self.outline_collapsed`（若极少数场景下新旧大纲长度不等，自动降级调用 `remap_collapsed_offsets`）；
   - 若 `plan.auto_expand_old_target_idx` 为 `Some(old_t)`，将置换后的新目标偏移从 `self.outline_collapsed` 中移除，确保刚嵌套进来的子章节立即可见；
   - 返回 `Some(OutlineMoveOutcome { new_heading_byte_offset, new_outline_idx, new_root_level })`。

---

### 3.3 编辑器桥接层：`crates/zeroview-app/src/editor_view.rs`

在 `MarkdownEditor` 上新增两个协作方法：

1. **`prepare_for_outline_drag(&mut self, cx: &mut Context<Self>)`**：
   - 启动大纲拖动时调用：提交活跃 IME 预编辑文本 `self.commit_active_composition(false, cx)`，清理 `active_table_cell`、`table_drag`、`active_source_block`、`active_table_source`、`mermaid_active`、`mermaid_pan`、`is_selecting`、`link_press`、`pending_link_click`。
2. **`move_outline_section(&mut self, src_idx: usize, drop: OutlineDropPosition, cx: &mut Context<Self>) -> Option<OutlineMoveOutcome>`**：
   - 若 `self.doc.is_loading_full` 返回 `None`；
   - 执行与 `prepare_for_outline_drag` 一致的编辑态收口；
   - 调用 `self.doc.move_outline_section(src_idx, drop)`；
   - 若成功：
     - 调用 `self.emit_document_changed(false, cx)` 刷新脏标、布局索引缓存、字数统计与自动保存计时；
     - 调用 `self.jump_to_byte(outcome.new_heading_byte_offset, cx)` 将光标定位至搬移后的标题起点并滚动编辑器视口使其可见；
     - 返回 `Some(outcome)`。

---

### 3.4 应用状态、指针状态机与顶层预览浮层：`crates/zeroview-app/src/app_state.rs`

#### 3.4.1 状态类型定义

```rust
/// 当前计算出的有效大纲投放目标（同时携带渲染所需的可见行号与目标级别）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OutlineDropTarget {
    /// 目标在当前未过滤可见行列表中的行下标（用于渲染该行上的插入线或嵌套框）。
    pub visible_row_ix: usize,
    /// 目标大纲操作（语义级 Before / After / Inside + 原始 `outline` 下标）。
    pub position: OutlineDropPosition,
    /// 源根标题落位后的新级别（用于计算插入线缩进与卡片 `Hx → Hy` 徽标）。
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
```

在 `ZeroViewApp` 上新增：
- `pub(crate) outline_drag: Option<OutlineDrag>`（默认 `None`）；
- `outline_drag_scroll_pending: bool`（默认 `false`，控制边缘自动滚动 `on_next_frame` 帧节流）。

#### 3.4.2 生命周期与事件接管

1. **启动拖动（`begin_outline_drag`）**：
   - 仅当当前处于未过滤大纲页签、活动编辑器存在、`!doc.is_loading_full` 且 `is_outline_item_draggable` 为 `true` 时生效；
   - 先调用 `self.dismiss_active_popover(cx)` 与活动编辑器的 `prepare_for_outline_drag(cx)`（注意：若提交 IME 改变了 `edit_revision`，以提交后的最新 `doc.edit_revision` 与 `outline` 重算 `src_outline_idx` 有效性）；
   - 记录 `OutlineDrag` 快照（含 `child_count = subtree_end - src_idx - 1`）并 `cx.notify()`。
2. **指针移动（`on_app_mouse_move`）**：
   - 优先于滚动条拖动分支处理 `self.outline_drag.is_some()`：
     - 校验当前活动文档是否仍匹配 `(drag.doc_id, drag.edit_revision)` 且仍在未过滤大纲页签，否则立即取消拖动并返回；
     - 更新 `drag.pointer = event.position`；
     - 调用 `recompute_outline_drag_target(cx)` 重算 `drag.target`；
     - 若指针处于列表顶/底 `28px` 自动滚动热区内，调用 `schedule_outline_drag_autoscroll(window, cx)`；
     - `cx.notify()`。
3. **自动滚动帧循环（`schedule_outline_drag_autoscroll`）**：
   - 使用纯函数 `compute_outline_autoscroll_delta(pointer_y, list_top, list_bottom, scroll_y, max_scroll_y) -> f32`：
     - 距顶/底边缘 `< 28px` 且未滚到头时，按深度比例输出 `±3.0..±12.0 px/frame`；其余返回 `0.0`；
   - 通过 `self.sidebar_outline_scroll.0.borrow().base_handle.set_offset(...)` 增量更新垂直偏移，重算 `drag.target`，`cx.notify()`，并只要仍需滚动就续约下一帧。
4. **释放提交（`on_app_mouse_up`，同时绑定 `on_mouse_up` 与 `on_mouse_up_out`）**：
   - 取出 `let Some(drag) = self.outline_drag.take()`；
   - 若存在有效 `drag.target` 且经纯函数 `should_commit_outline_drag(active_doc_id, active_edit_revision, is_loading_full, is_filtering, &drag)` 校验通过：
     - 调用活动编辑器 `move_outline_section(drag.src_outline_idx, target.position, cx)`；
     - 若成功返回 `outcome`，刷新大纲滚动定位使 `outcome.new_outline_idx` 可见（复用 `scroll_outline_to_active` 逻辑）并聚焦编辑器；
   - 无论提交或取消均 `cx.notify()`。
5. **取消与清理守卫**：
   - `ZeroViewApp::on_escape` 最高优先级：若 `self.outline_drag.take().is_some()`，立即取消并 `cx.notify()`；
   - 凡触发切标签页、关标签页、切侧边栏页签（切至文件/搜索）、输入大纲过滤词、外部重载、收起侧边栏时，均清空 `self.outline_drag = None`。
6. **顶层浮动预览卡片（`render_outline_drag_ghost`）**：
   - 在 `ZeroViewApp::render` 顶层（与 `render_popover_overlay` 同级，使用 `deferred` + 绝对定位且不消费鼠标事件）渲染：
   - 根容器在 `self.outline_drag.is_some()` 时切换为 `CursorStyle::ClosedHand`；
   - 卡片位于 `pointer + (14px, 12px)`（钳位至窗口视口内），显示：
     - 2×3 六点图标 + 截断章节标题（最大宽度 `196px`）；
     - 若 `child_count > 0`，显示紧凑角标 `+{child_count} 节`；
     - 右侧状态胶囊：
       - `target` 有效且 `new_root_level != src_level`：主题 `accent_soft` / `accent` 胶囊 `H{src} → H{new}`；
       - `target` 有效且 `new_root_level == src_level`：中性描边胶囊 `H{src}`；
       - `target` 为 `None`：静音色胶囊 `松手取消`。

---

### 3.5 侧边栏大纲行、手柄与三段命中纯函数：`crates/zeroview-app/src/sidebar.rs`

#### 3.5.1 三段落点命中纯函数

```rust
/// 单行内的三段纵向命中区。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OutlineRowHitZone {
    Before,
    Inside,
    After,
}

/// 纯函数：由指针坐标、列表视口几何与可见行信息计算命中的可见行与三段区域。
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
) -> Option<(usize, OutlineRowHitZone)>
```

规则：
- 若 `visible_row_count == 0` 或 `row_height <= 0.0`，返回 `None`；
- 若 `pointer_x < list_left - 24.0 || pointer_x > list_right + 48.0`，返回 `None`；
- 若 `pointer_y < list_top - 40.0 || pointer_y > list_bottom + 40.0`，返回 `None`；
- 计算 `content_y = (pointer_y - list_top) - scroll_offset_y - pad_top`（GPUI `uniform_list` 向下滚动时 `scroll_offset_y <= 0.0`；列表样式统一改用显式常量 `.py(px(OUTLINE_LIST_PAD_Y))`，`OUTLINE_LIST_PAD_Y = 8.0`，与 `pad_top` 严格一致，不受根字体缩放偏差影响）；
- 若 `content_y < 0.0`：吸附至 `(0, OutlineRowHitZone::Before)`；
- 若 `content_y >= row_height * (visible_row_count as f32)`：吸附至 `(visible_row_count - 1, OutlineRowHitZone::After)`；
- 否则 `row_ix = (content_y / row_height).floor() as usize`，`frac = (content_y - row_ix as f32 * row_height) / row_height`：
  - `level = row_level_at(row_ix)`；
  - 若 `level >= 6`：`frac < 0.5` → `Before`，否则 `After`；
  - 若 `level < 6`：`frac < 0.28` → `Before`，`frac <= 0.72` → `Inside`，否则 `After`。

#### 3.5.2 大纲行与视觉指示渲染

- 在 `render_outline_row` 外层包裹 `relative()` 容器，以便绘制不占布局高度的插入线：
  - **六点句柄槽位**（宽 `14px`，位于层级缩进左侧，仅非过滤态渲染）：
    - 普通可拖动行：默认 `opacity(0.0)`，挂 `.group_hover(row_group, |s| s.opacity(1.0))`（当全局已有 `outline_drag` 时隐藏其他行句柄，避免视觉干扰），指针为 `OpenHand`，`on_mouse_down(MouseButton::Left)` 调 `cx.stop_propagation()` 并调用 `this.begin_outline_drag(ix, ev.position, cx)`；
    - 正在被拖动的源根行：常显主色竖条（复用 `table_row_grip` 样式）；
    - 不可拖动行（HTML 块内标题或 `is_loading_full`）：保留空白 `14px` 占位以维持左侧对齐，不绑定拖拽事件。
  - **源子树淡化**：当 `drag.src_outline_idx <= ix && ix < drag.src_subtree_end_idx` 时，整行应用 `opacity(0.42)`；
  - **`Before` / `After` 缩进对齐插入线**：
    - 计算左起点 `line_left = 6.0 + 14.0 + (new_root_level.saturating_sub(1) as f32) * 12.0`（严格对齐目标新级别标题的文字/折叠图标起点）；
    - 在行顶（`top: 0px`）或行底（`bottom: 0px`）绝对定位渲染 `2px` 主色横线 + 左侧 `6px` 实心圆点（`rounded_full()`）；
  - **`Inside` 嵌套高亮框**：
    - 目标行本体应用 `.bg(c.accent_soft.gpui()).border_1().border_color(c.accent.gpui())`，并在行尾渲染精巧徽标 `→ H{new_root_level}`。

---

## 4. 错误处理与边界条件

| 场景 | 预期行为 |
| :--- | :--- |
| 拖到自身或自身任意子孙标题上 | `preview_outline_section_move` 返回 `None`，不显示落点指示线，松手无痕取消 |
| 拖到相邻位置且位置与层级均未变化（no-op） | `preview_outline_section_move` 返回 `None`，不显示误导性高亮，不标脏也不压入撤销栈 |
| 紧邻 `# A` 后的 `# B` 拖至 `# A` 中间（`Inside`） | 物理顺序不变但级别由 `H1 → H2`，判定为有效变更，仅原地将 `# B`（及子树）降级 |
| 拖动已折叠的父标题 | 完整搬运其所有隐藏子标题与正文，预览卡片展示 `+N 节`，搬移后保持该父标题折叠态 |
| 将章节拖入（`Inside`）一个已折叠的目标标题 | 搬移后自动展开该目标标题，使用户立即可见刚放入的子章节 |
| 源子树含深度嵌套标题（如 `H4 → H5 → H6`）拖入 `H4`（`+1` 级） | 每级标题钳位在 `1..=6`（`H5 → H6 → H6`），绝不产生非法 `#######` |
| 拖到 `H6` 标题行上 | 该行按 50% / 50% 二分为 `Before` / `After`，不触发无效 `Inside` 嵌套 |
| 源章节内含围栏代码块，代码内有 `# Python 注释` | 仅重写已解析 `BlockKind::Heading` 的 `marker_range`，代码块内容一字不改 |
| 文档顶部存在 YAML `Frontmatter` 或首标题前有导语段落 | 拖到首个标题的 `Before` 仅插在首标题之前、导语与 Frontmatter 之后，永不破坏 Frontmatter |
| 文档含多行 `HtmlBlock`（如 `<div><h2>Title</h2></div>`） | HTML 块内标题不显示六点把手、不可拖动；若作为落点边界会切开多行块则被 `is_block_aligned_line` 安全拦截 |
| 大文件处于两阶段首屏只读加载态（`is_loading_full`） | 隐藏拖动手柄且核心方法直接返回 `None` |
| 大纲处于搜索过滤态（`is_filtering`） | 隐藏拖动手柄并禁用拖动；拖动期间若过滤词变化则自动取消 |
| 拖动期间按 `Esc`、移出侧边栏容差区松手、切标签页或外部重载 | 立即安全取消拖动，文档零改动 |
| 搬移后按下 `⌘Z` / `⇧⌘Z` | 单步完整撤销/重做（含位置、所有子树 `#` 级别与原光标选区） |

---

## 5. 验证与测试计划

1. **`zeroview-core` 单元测试（`crates/zeroview-core/src/reorder.rs` & `crates/zeroview-core/src/lib.rs`）**：
   - 通用 `plan_move_line_range` / `Document::move_line_range`：
     - 向上/向下搬移、移至首行与末行；
     - 空行分隔文档不产生双空行、紧凑无空行文档保持紧凑；
     - 保留文档末尾有 `\n` 与无 `\n` 两种风格；
     - YAML `Frontmatter` 与首标题前导语绝对不动；
     - 尝试切开多行代码块/表格/HTML 块时安全返回 `None`。
   - 大纲 `preview_outline_section_move` / `plan_outline_section_move` / `Document::move_outline_section`：
     - `Before` / `After` / `Inside` 跨级重排与自动对齐目标层级；
     - 多层子树（`H1 → H2 → H3`）同步升降级与 `H6` 封顶钳位；
     - 同位置仅降级/升级（`# A` 后的 `# B` 拖入 `Inside(# A)` 变 `## B`；`# A` 末尾的 `## A1` 拖至 `Before(# B)` 升为 `# A1`）；
     - 代码块内 `# 注释` 与标题内中文/Emoji/`**格式**`/`C#` 无损保真；
     - 自身/子孙自拖、对 `H6` 的 `Inside`、真 no-op 均返回 `None` 且文档不标脏、撤销栈不变；
     - HTML 块内标题不可拖动且绝不腰斩多行 `HtmlBlock`；
     - 单步 `undo()` + `redo()` 完整还原文档与原选区；
     - `outline_collapsed` 在同名重复标题和跨区移动后精确保持，且向折叠目标 `Inside` 投放后自动展开目标。
2. **`zeroview-app` 无头单元测试（`crates/zeroview-app/src/sidebar.rs` & `app_state.rs`）**：
   - `hit_test_outline_drop_zone`：覆盖 `H1`–`H5` 三段 `28% / 44% / 28%` 边界、`H6` 二分无 `Inside`、末尾空白吸附 `After(last)`、顶部负偏移吸附 `Before(0)`、滚动偏移换算、越出水平/垂直容差返回 `None`；
   - `compute_outline_autoscroll_delta`：覆盖顶/底热区速度梯度、中间静默区、已滚到顶/底钳位为 `0.0`；
   - `should_commit_outline_drag`：覆盖正常提交、不同 `doc_id`、不同 `edit_revision`、`is_loading_full`、`is_filtering` 拦截。
3. **全量工作区验收**：
   - `cargo test --workspace` 全部通过；
   - `cargo clippy --workspace --all-targets` 零错误、改动代码零告警。
