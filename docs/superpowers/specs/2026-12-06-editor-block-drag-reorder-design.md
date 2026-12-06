# ZeroView 正文编辑区内容块拖动重排功能设计规格

- **日期**：2026-12-06
- **适用仓库**：`ZeroView_2`（Rust + GPUI `0.2.2`）
- **所属路线**：文本内容拖动重排体系 · **子项目 2 / 2**（直接复用子项目 1 在 `zeroview-core/src/reorder.rs` 沉淀的通用块对齐行区间原子搬移引擎）
- **状态**：设计已确认，待审阅规格并进入实施计划

---

## 1. 背景与目标

子项目 1 已完成大纲栏章节拖动重排并在 `zeroview-core/src/reorder.rs` 中沉淀了通用的 `plan_move_line_range` / `Document::move_line_range` 原子搬移引擎。在日常长文写作与编辑过程中，用户除了在大纲栏调整整章顺序外，还经常需要在**正文编辑区画布内**直接拖动段落、代码块、表格、引用、图片或嵌套列表项来重排上下文结构。

本特性在实时预览模式（`ViewMode::LivePreview`）下提供**Notion 风格左槽六点手柄 + 类表格平滑挤压落位空槽**的正文内容块拖动重排体验：

1. **语义内容块粒度**：
   - 多行/独立原子块（`CodeBlock`、`Table`、`MathBlock`、`HtmlBlock`、`ImageBlock`、`ThematicBreak`）与 `Heading` 各自作为 1 个语义单元（标题整章搬移保持由大纲栏负责，职责清晰不冲突）；
   - 连续相邻且无空行分隔的 `Paragraph` 合并为 1 个段落单元，连续相邻且无空行分隔的 `Blockquote` 合并为 1 个引用单元；
   - `ListItem` 拖动时自动带走其后续连续更深缩进（`indent > root.indent`）的子列表项（含松散嵌套列表内部夹杂的空行），同时子列表项自身也可单独抓取重排；
   - 文首 `Frontmatter` 固定钉死，不可拖动且禁止其他块投放到其上方；`BlankLine` 仅作分隔空行不单独作为拖动单元；
2. **左槽悬停手柄与跨块选区联动**：
   - 正文文本区域保持原有划词选区交互不变；
   - 悬停语义块任意行时，在 `wrap_scroll_block` 左侧 `48px` 槽区浮现六点手柄（`⋮⋮`），精确避让标题 `Hx` 徽标与表格内部行把手（`tbl-row-grip`）；
   - 悬停 `⋮⋮` 手柄时高亮提示即将搬移的完整范围；轻点手柄（移动 `< 4px`）直接选中该语义块，移动达到 `4px` 进入激活拖动态；
   - 若存在非空选区且抓取了选区覆盖范围内的任意语义块手柄，自动扩展为搬移选区所覆盖的完整连续语义块集合（绝不半截切开多行块、连续段落或列表子树）；
3. **双空槽总高守恒挤压动画 + 紧凑悬浮卡片 + 跨屏自动滚动**：
   - 拖动期间源块原地淡化留位（`opacity 0.35`），防止拖动超高代码块或大段多块选区时页面剧烈塌陷；
   - 鼠标旁渲染带阴影的紧凑悬浮预览条（显示块类型标签、首行摘要、多块 `+N 块` 与落点状态徽标）；
   - 目标落点处平滑挤开一条 `34px` 高的醒目落位空槽；落点切换时旧空槽收缩与新空槽撑开满足总高守恒（`opening_h + closing_h == 34px`），两落点之间的所有变高块丝滑平移让位，文档总高度与滚动条零抖动，且拖动期间暂停 `VirtualScrollModel` 实测高度回写；
   - 指针接近编辑区视口顶/底 `44px` 热区时平滑自动滚动，支持长文档跨屏拖放；松手提交后新落位块区间呈现柔和的淡出落位高亮；
4. **原子单步撤销与高内聚模块化**：
   - 所有搬移走 `Document::replace_range_with_selection` 单步 Undo/Redo，自动维护 `dirty`、空行分隔风格与尾随换行，不自动改写标题级别或列表标号；
   - 新建独立模块 `crates/zeroview-app/src/block_drag.rs` 封装正文拖动状态机、去抖命中、双空槽动画与浮层渲染，避免继续膨胀 1.2 万行的 `editor_view.rs`。

### 非目标（保持范围克制）
- 不在源码模式（`ViewMode::Source`）下显示块拖动手柄；
- 不支持将正文块跨标签页/跨窗口拖放到另一篇文档；
- 不在正文拖动中自动升降标题 `#` 级别或重算有序列表标号（标题层级调整由大纲栏拖动与 `Hx` 徽标负责）；
- 不新增键盘上下移块快捷键（如 `Option+↑/↓`），保持本次改动聚焦在鼠标拖动重排。

---

## 2. 架构总览与数据流

```mermaid
flowchart LR
    A["zeroview-core/src/reorder.rs\n语义块归并 / 跨块选区扩展\n合法落点判定 / plan_move_line_range"] <--> B["zeroview-core/src/document.rs\nDocument::move_editor_block_range\n单步 Undo + 选区保真 + dirty"]
    B <--> C["zeroview-app/src/block_drag.rs\nBlockDrag / BlockGapAnim / BlockSettle\n去抖命中 / 双空槽守恒 / 悬浮卡片 / 左槽句柄"]
    C <--> D["zeroview-app/src/editor_view.rs\nwrap_scroll_block 左槽接入\n双空槽插入 / observe_heights 暂停"]
    D <--> E["zeroview-app/src/app_state.rs\n全窗口 mouse_move / mouse_up / Esc 转发"]
```

- **单真源与零竞态**：编辑提交唯一经由 `Document::move_editor_block_range` → `Document::replace_range_with_selection`；`BlockDrag` 绑定激活瞬间的 `(doc_id, edit_revision)`，任何切模式、切标签页、重载或外部变更均立即取消拖动。
- **零抖动虚拟滚动兼容**：拖动激活期间 `observe_heights = false`，命中计算在还原扣除当前双空槽临时高度后的基准坐标上执行，确保动画推进与滚动帧中落点稳定不震荡。

---

## 3. 分模块详细设计

### 3.1 核心纯逻辑层：`crates/zeroview-core/src/reorder.rs`

在现有 `reorder.rs` 中扩展正文块拖动规划 API，并在 `crates/zeroview-core/src/lib.rs` 导出。

#### 3.1.1 公开数据结构

```rust
/// 正文语义内容块的展示分类标签（用于悬浮条徽标，不依赖 UI 层）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorDragKind {
    Heading(u8),
    Paragraph,
    Blockquote,
    ListItem,
    CodeBlock,
    MathBlock,
    Table,
    ThematicBreak,
    ImageBlock,
    HtmlBlock,
}

/// 单个可拖动的正文语义内容块单元。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorDragUnit {
    /// 覆盖的 `Document::blocks` 连续下标范围（半开）。
    pub block_range: Range<usize>,
    /// 覆盖的逻辑行范围（半开，不含单元之后独立的分隔空行）。
    pub line_range: Range<usize>,
    /// 代表性块分类。
    pub kind: EditorDragKind,
    /// 若起始块为 `BlockKind::ListItem`，记录其缩进列宽；否则为 `None`。
    pub list_indent: Option<usize>,
}

/// 解析后的正文拖动源（单语义块或跨块选区扩展后的连续语义块范围）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorDragSource {
    /// 源覆盖的 `Document::blocks` 连续下标范围（半开，可能包含内部夹杂的空行块）。
    pub block_range: Range<usize>,
    /// 源覆盖的逻辑行范围（半开，首尾均已剥离外部空行）。
    pub line_range: Range<usize>,
    /// 参与搬移的顶层语义单元数量（`>= 1`，`> 1` 时用于悬浮条展示 `+N 块`）。
    pub unit_count: usize,
    /// 是否由非空选区扩展而来（提交后保留整段搬移后的选区）。
    pub from_selection: bool,
    /// 首个语义块的展示分类。
    pub lead_kind: EditorDragKind,
    /// 若为单个 `ListItem` 拖动，记录其缩进以允许同级/上层列表内投放；其余为 `None`（按顶层 `0` 保护列表子树）。
    pub single_list_indent: Option<usize>,
}

/// 可用于命中判定与边界划分的非重叠正文投放单元。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorDropItem {
    pub block_range: Range<usize>,
    pub line_range: Range<usize>,
}

/// 正文拖动合法投放边界（同时携带逻辑插入行与虚拟列表空槽锚点）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditorBlockDropTarget {
    /// 传给 `plan_move_line_range` 的逻辑行插入边界（始终为非空内容行起点或 `content_line_count`）。
    pub insert_line: usize,
    /// 渲染层落位空槽插入在 `Document::blocks` 的哪一个块下标之前（`0..=blocks.len()`）。
    pub gap_before_block: usize,
}

/// `Document::move_editor_block_range` 成功执行后的结果摘要。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditorBlockMoveOutcome {
    /// 搬移后源正文在新文档中的起始字节偏移。
    pub new_start_byte: usize,
    /// 搬移后源正文在新文档中的结束字节偏移（独占）。
    pub new_end_byte: usize,
    /// 搬移后源正文在新 `Document::blocks` 中的连续块下标范围（用于松手高亮）。
    pub new_block_start: usize,
    pub new_block_end: usize,
}
```

同时为 `LineRangeMovePlan` 补充一个只读字段 `pub new_moved_end_byte: usize`（等于 `new_moved_start_byte + moved_core.len()`），使调用方零成本获知搬移后源正文的精确字节跨度。

#### 3.1.2 语义块归并与手柄判定算法

1. **`editor_drag_unit_at_block(blocks: &[MarkdownBlock], block_ix: usize) -> Option<EditorDragUnit>`**：
   - `block_ix >= blocks.len()`，或 `blocks[block_ix].kind` 为 `Frontmatter` / `BlankLine` → 返回 `None`；
   - `BlockKind::Paragraph`：向前后连续扫描所有相邻 `BlockKind::Paragraph`，返回完整连续区间；
   - `BlockKind::Blockquote`：向前后连续扫描所有相邻 `BlockKind::Blockquote`，返回完整连续区间；
   - `BlockKind::ListItem { indent: root_indent, .. }`：起点为 `block_ix`，向下吸收所有更深缩进的 `ListItem`（`indent > root_indent`）；遇到 `BlankLine` 时向前窥探下一条非空块，仅当该非空块仍是 `ListItem` 且 `indent > root_indent` 时才将中间空行与该子项一并纳入，否则在空行之前截止（确保不吞入列表后的外部空行）；
   - `Heading` / `CodeBlock` / `MathBlock` / `Table` / `ThematicBreak` / `ImageBlock` / `HtmlBlock`：直接返回 `block_ix..(block_ix + 1)`。

2. **手柄挂载规则**：
   - 块 `ix` 渲染左侧 `⋮⋮` 手柄，当且仅当 `editor_drag_unit_at_block(blocks, ix)` 返回 `Some(unit)` 且 `unit.block_range.start == ix`；
   - 结果：连续多行段落/引用仅在首行显示 1 个手柄；嵌套列表的父项与各子项均在各自首行显示手柄（拖父项带走整棵子树，拖子项只拖该子项及其更深子项）；`Frontmatter` 与 `BlankLine` 不显示手柄。

3. **跨块选区扩展：`resolve_editor_drag_source(buffer, blocks, block_ix, selection) -> Option<EditorDragSource>`**：
   - 先求被抓取块对应的基础单元 `base = editor_drag_unit_at_block(blocks, block_ix)?`；
   - 若 `selection.is_collapsed()`，直接返回单单元 `EditorDragSource`（`from_selection = false`，`unit_count = 1`）；
   - 若选区非空：
     - 将 `sel_range = buffer.clamp_range_to_char_boundary(selection.range())` 换算为逻辑行闭区间 `[sel_start_line, sel_end_line]`：
       - `sel_start_line = buffer.byte_to_line(sel_range.start)`；
       - 若 `sel_range.end > sel_range.start` 且 `sel_range.end == buffer.line_to_byte(buffer.byte_to_line(sel_range.end))`（选区停在下一行行首 0 列，即末尾恰好包含上一行 `\n`），则 `sel_end_line = buffer.byte_to_line(sel_range.end).saturating_sub(1)`，否则 `sel_end_line = buffer.byte_to_line(sel_range.end)`；
     - 判断 `base.line_range` 是否与 `[sel_start_line, sel_end_line]` 有交集（`base.line_range.start <= sel_end_line && base.line_range.end > sel_start_line`）：
       - 无交集 → 退回单单元 `base`（不强行劫持远处选区）；
       - 有交集 → 扫描所有与 `[sel_start_line, sel_end_line]` 相交的非 `Frontmatter`、非 `BlankLine` 块，合并它们各自 `editor_drag_unit_at_block` 的 `block_range` 并集（连带被覆盖块所在的完整段落/引用/多行块/列表子树），再计算并集内的顶层单元数 `unit_count`；
       - 若合并后覆盖范围与单单元 `base` 完全相同，则 `from_selection = false`、`unit_count = 1`；若覆盖了多个单元，则 `from_selection = true`、`single_list_indent = None`。

4. **合法投放单元与边界：`build_editor_drop_items(blocks, max_list_split_indent)` & `preview_editor_block_move(buffer, blocks, src_line_range, insert_line)`**：
   - `max_list_split_indent = source.single_list_indent.unwrap_or(0)`；
   - 跳过文首 `Frontmatter` 与 `BlankLine`，顺序切分非重叠的 `EditorDropItem` 列表：
     - 连续 `Paragraph` → 1 项；
     - 连续 `Blockquote` → 1 项；
     - `ListItem { indent, .. }`：合并后续连续 `indent > cur_indent.max(max_list_split_indent)` 的更深子项（当 `max_list_split_indent == 0` 时，顶层列表项的整棵子树作为 1 个整体，外部块不会插进父子列表项之间；当拖动缩进为 `k` 的子列表项时，允许在同级 `indent == k` 列表项之间投放，但仍不拆开更深层的孙列表项）；
     - 其余块 → 1 项。
   - **规范化落点映射（防相邻空行与双边界抖动）**：
     - 投放于 `drop_items[i]` **之前**：`insert_line = drop_items[i].line_range.start`，`gap_before_block = drop_items[i].block_range.start`；
     - 投放于 `drop_items[i]` **之后**：
       - 若存在 `drop_items[i + 1]`：规范化为与 `Before(i + 1)` 完全一致的 `(drop_items[i + 1].line_range.start, drop_items[i + 1].block_range.start)`（始终落在非空内容行起点，既避免 `plan_move_line_range` 吃进多余空行，也让上下两块交界处不会出现两个不同空槽导致闪烁）；
       - 若 `i` 为最后一项：`insert_line = content_line_count(buffer)`，`gap_before_block = drop_items[i].block_range.end`（若文件末尾带 `\n` 产生哨兵 `BlankLine`，该下标恰好落在哨兵空行之前，保证空槽紧贴最后一个真实内容块下方；若文件无尾随 `\n`，则等于 `blocks.len()`，由循环尾部的末位挂点承接）。
   - **`preview_editor_block_move(buffer, blocks, src_line_range, insert_line) -> bool`**：
     - 零字符串拷贝校验：拒绝 `insert_line < frontmatter_end_line`、拒绝 `insert_line` 落在 `src_line_range` 内部、校验 `is_block_aligned_line`，并检查源与落点之间存在非空中间块（避免原地 no-op）。

---

### 3.2 文档执行层：`crates/zeroview-core/src/document.rs`

新增 `Document::move_editor_block_range`：

```rust
pub fn move_editor_block_range(
    &mut self,
    src_line_range: Range<usize>,
    insert_line: usize,
    preserve_selection: bool,
) -> Option<EditorBlockMoveOutcome>
```

1. 若 `self.is_loading_full` 或 `insert_line` 落入文首 `Frontmatter` 行区间内（含 `insert_line == 0` 且 `blocks[0]` 为 `Frontmatter`）或 `src_line_range` 与 `Frontmatter` 重叠，直接返回 `None`；
2. 调用 `plan_move_line_range(&self.buffer, &self.blocks, src_line_range, insert_line, None)?`；
3. 构造目标选区：
   - `preserve_selection == true` → `Selection::new(plan.new_moved_start_byte, plan.new_moved_end_byte)`；
   - `preserve_selection == false` → `Selection::collapsed(plan.new_moved_start_byte)`；
4. 调用 `self.replace_range_with_selection(plan.replace_byte_range, &plan.replacement, next_sel)`（单条 Undo 记录，自动 `mark_modified()` 标脏、更新 `edit_revision`、增量重解析 `blocks` 与 `outline`，并将 `next_sel` 同步写入 `after_selection` 以支持对称 Undo/Redo）；
5. 依据新 `self.blocks` 的字节/行范围反查 `new_block_start..new_block_end`，返回 `EditorBlockMoveOutcome`。

---

### 3.3 应用层拖动引擎：`crates/zeroview-app/src/block_drag.rs`

新建独立模块并在 `crates/zeroview-app/src/main.rs` 声明 `mod block_drag;`。

#### 3.3.1 状态结构

```rust
pub(crate) const BLOCK_DRAG_ACTIVATE_DISTANCE: f32 = 4.0;
pub(crate) const BLOCK_DROP_SLOT_HEIGHT: f32 = 34.0;
pub(crate) const BLOCK_DRAG_AUTOSCROLL_EDGE: f32 = 44.0;

#[derive(Clone, Debug)]
pub(crate) struct BlockGapAnim {
    /// 正在撑开的当前落点空槽 `(gap_before_block, current_height_px)`。
    pub opening: Option<(usize, f32)>,
    /// 正在收拢的旧落点空槽 `(gap_before_block, current_height_px)`。
    pub closing: Option<(usize, f32)>,
}

#[derive(Clone, Debug)]
pub(crate) struct BlockDrag {
    pub doc_id: u64,
    pub edit_revision: u64,
    pub source: EditorDragSource,
    /// 用于去抖命中与渲染锚定的非重叠投放单元快照。
    pub drop_items: Vec<EditorDropItem>,
    /// 悬浮条展示的首行精简摘要。
    pub summary: String,
    pub press: Point<Pixels>,
    pub pointer: Point<Pixels>,
    pub activated: bool,
    pub target: Option<EditorBlockDropTarget>,
    pub gap_anim: BlockGapAnim,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BlockSettle {
    pub doc_id: u64,
    pub block_start: usize,
    pub block_end: usize,
    /// 高亮不透明度强度 `1.0 -> 0.0`（每帧乘以 `0.78`，低于 `0.03` 自动清理）。
    pub glow: f32,
}
```

#### 3.3.2 左侧 `48px` 槽区句柄排布与范围预览

| 块类型 | 手柄定位（相对内容列左缘） | 与相邻槽内控件的关系 |
|---|---|---|
| 普通块（Paragraph / Blockquote / ListItem / CodeBlock / MathBlock / ImageBlock / ThematicBreak / HtmlBlock） | `left: -26px`，尺寸 `18 × 20px`（占 `[-26, -8]`） | 独享左侧槽区，距正文 `8px` |
| `Heading` | `left: -46px`，尺寸 `14 × 18px`（占 `[-46, -32]`） | 现有 `Hx` 徽标微调至 `left: -30px`、`w: 24px`（占 `[-30, -6]`），间隔 `2px`，两者全在 `48px` 左槽内 |
| `Table` | `left: -38px`，尺寸 `18 × 20px`（占 `[-38, -20]`），对齐表格顶部 | 表格内部行把手 `tbl-row-grip` 占 `[-17, -1]`，留 `3px` 清晰间隙 |

- **多行语义块悬停保活**：除单行直接受益于 `wrap_scroll_block` 的 `group_hover` 外，`MarkdownEditor` 维护轻量的 `hovered_drag_unit_head: Option<usize>`（仅在 `on_mouse_move` 中发现指针所属语义块首行变化时刷新），确保鼠标停留在多行段落/引用第 2、3 行时首行手柄不闪烁；
- **悬停手柄高亮预览**：额外记录 `hovered_grip_range: Option<Range<usize>>`（通过手柄 `.on_hover` 更新，仅当鼠标进出 `⋮⋮` 按钮时触发一次刷新），在即将被搬移的整块（或整个跨块选区范围）左侧渲染柔和主题色细竖条 + 极浅 `accent_soft` 底纹，抓取前即所见即所得；
- **轻点手柄快速选块**：按下手柄若未达到 `4px` 即松手，不触发搬移，改为将编辑器选区设为该语义块完整字节范围并聚焦编辑器。

#### 3.3.3 去抖基准命中与双空槽总高守恒动画

1. **去抖基准命中纯函数 `hit_test_editor_block_drop(...)`**：
   - 输入：指针 `(px, py)`、编辑区视口 `vp_left..vp_right` / `vp_top..vp_bottom`、当前可视窗口内各 `EditorDropItem` 的屏幕纵坐标 `(item_ix, block_start, block_end, line_start, line_end, screen_top, screen_bottom)`、当前双空槽状态 `gap_anim`、以及 `is_valid(insert_line) -> bool` 回调；
   - **取消区 vs 原位区分**：当指针超出编辑区容差（`px < vp_left - 48.0 || px > vp_right + 48.0 || py < vp_top - 48.0 || py > vp_bottom + 48.0`）时为**取消区**（`in_cancel_zone = true`，`target = None`，悬浮条显示「松手取消」并收起空槽）；当指针在编辑区内但落点落入源区间内部或紧邻源前/后（`is_valid(insert_line) == false`）时为**原位无变化**（`in_cancel_zone = false`，`target = None`，悬浮条显示「原位」并收起空槽）；
   - **基准坐标还原**：对每个可视项，累加所有满足 `gap_before_block <= item.block_start` 的活跃空槽高度 `shift`，令 `base_top = screen_top - shift`、`base_bottom = screen_bottom - shift`、`mid = (base_top + base_bottom) * 0.5`；
   - 遍历可视项找到指针 `py` 所落位置（上方于首个可视项 → 选其 `Before`；落入某项且 `py < mid` → `Before`，否则 `After`；下方于末个可视项 → 选其 `After`）；
   - 将候选 `(Before/After)` 经规范化映射到 `(insert_line, gap_before_block)`，通过 `is_valid(insert_line)` 校验（非法或 no-op 时返回 `None`）。

2. **双空槽总高守恒步进**：
   - 切换目标落点 `next_anchor: Option<usize>`（`BlockGapAnim::set_target`）：
     - 若 `next_anchor == opening.map(|(a, _)| a)`：保持不变；
     - 若从旧锚点 `Some((old_a, old_h))` 切到新锚点 `Some(new_a)`：若 `closing` 恰好是 `new_a` 则对调，否则将旧 `opening` 转为 `closing = Some((old_a, old_h))`，设置 `opening = Some((new_a, (BLOCK_DROP_SLOT_HEIGHT - old_h).max(0.0)))`；
     - 若从 `None` 进入 `Some(new_a)`：设置 `opening = Some((new_a, 0.0))`；
     - 若进入取消区 `None`：将当前 `opening` 移入 `closing`（若非空）并置 `opening = None`。
   - 单帧步进（`BlockGapAnim::step` → 返回是否需继续排帧）：
     - 当 `opening` 与 `closing` 同时存在时：`closing_h *= 0.65`；若 `closing_h < 0.5` 则清空 `closing` 并将 `opening_h = BLOCK_DROP_SLOT_HEIGHT`，否则 `opening_h = (BLOCK_DROP_SLOT_HEIGHT - closing_h).clamp(0.0, BLOCK_DROP_SLOT_HEIGHT)`——严格满足 `opening_h + closing_h == BLOCK_DROP_SLOT_HEIGHT`；
     - 仅存在 `opening` 时：`opening_h = BLOCK_DROP_SLOT_HEIGHT - (BLOCK_DROP_SLOT_HEIGHT - opening_h) * 0.65`，接近目标 `< 0.5px` 直接吸附到位；
     - 仅存在 `closing` 时：`closing_h *= 0.65`，`< 0.5px` 清空。

3. **渲染层空槽插入规则（`editor_view.rs` 渲染循环）**：
   - 遍历 `ix in win_first..win_last` 时，在推送块 `ix` 之前检查 `gap_anim` 是否存在 `anchor == ix` 的空槽（先渲染 `closing`，再渲染 `opening`，若二者不同且恰好有一个等于 `ix` 则直接插入对应高度元素）；
   - **文末锚点对齐**：若 `gap_before_block == blocks.len()`（无尾随 `\n` 文档插在最后一块之后）且 `win_last == blocks.len()`，在 `for ix in win_first..win_last` 循环结束后追加渲染对应空槽；若文件带尾随 `\n`，`gap_before_block == drop_items[last].block_range.end < blocks.len()` 已在循环内自然渲染在哨兵 `BlankLine` 之前，确保底部空槽紧贴末块可见；
   - 推送完前置空槽后再执行 `self.last_block_to_child.borrow_mut().set(ix, scroll_children.len())`，保证 `bounds_for_block(ix)` 始终指向真实块元素；
   - 拖动激活期间将 `observe_heights` 设为 `self.active_table_source.is_none() && !block_drag_active`，避免临时空槽干扰 `VirtualScrollModel` 实测高度索引。

4. **视口边缘自动滚动（`compute_block_drag_autoscroll_delta`）**：
   - 指针位于编辑器视口横向容差内且距视口顶/底边缘 `<= 44px` 时，按靠近程度线性插值产生 `4.0..=18.0 px/帧` 的滚动增量（向上滚为正、向下滚为负），并受 `scroll_handle.max_offset().height` 钳位；
   - 统一由 `MarkdownEditor::schedule_block_drag_frames`（`cx.on_next_frame` 单飞调度）同时推进：边缘自动滚动 → 落点重算 → 双空槽步进 → `BlockSettle` 淡出。

5. **悬浮卡片与落位空槽视觉**：
   - 落位空槽（`opening` 高度 `>= 10px` 时显示内部提示）：圆角卡片（`h(px(h))`、`rounded(px(6.0))`、`bg(accent_soft)`、`border_1().border_color(accent)`），内含左侧主题色指示条与精简标签「落在此处」；`closing` 空槽渲染为同高透明平滑收缩占位，无文字闪烁；
   - 顶层悬浮卡片（`deferred(...).with_priority(2)`，不拦截鼠标事件）：宽 `240..360px`、投影 `shadow`、`bg(popup_bg)`、`border_1().border_color(accent)`，包含左侧竖条、块类型徽标（如 `段落` / `H2` / `代码` / `表格` / `列表` / `引用` / `公式` / `图片` / `HTML` / `分割线`）、首行裁剪摘要、多块 `+N 块` 徽标与右侧状态徽标（`落在此处` / `原位` / `松手取消`）。

---

### 3.4 交互互斥、全窗口事件转发与生命周期防护

1. **全窗口事件转发（`app_state.rs`）**：
   - `ZeroViewApp::on_app_mouse_move`：在 `is_resizing_sidebar` 与 `outline_drag` 之后、滚动条拖动之前，调用 `ed.update(cx, |e, cx| e.handle_block_drag_move(event.position, window, cx))`；若返回 `true` 直接返回；
   - `ZeroViewApp::on_app_mouse_up`：在 `outline_drag` 处理之后，调用 `ed.update(cx, |e, cx| e.finish_block_drag(event.position, window, cx))`（并在提交前用 `event.position` 刷新一次落点，防止快速甩鼠标出取消区误提交）；
   - `ZeroViewApp::on_escape`：在 `outline_drag` 之后检查 `ed.update(cx, |e, cx| e.cancel_block_drag(cx))`，若取消了活跃块拖动则直接消费 `Esc`。

2. **提交守卫（`should_commit_block_drag`）**：
   ```rust
   pub(crate) fn should_commit_block_drag(
       drag_doc_id: u64,
       drag_revision: u64,
       cur_doc_id: u64,
       cur_revision: u64,
       is_loading_full: bool,
       view_mode: ViewMode,
   ) -> bool
   ```
   仅当文档 id 一致、修订号一致、非首屏加载态、仍处于 `ViewMode::LivePreview` 时允许提交；否则静默放弃并清空拖动状态。

3. **状态互斥与清理清单**：
   - 激活块拖动（`activate_block_drag`）：先 `commit_active_composition(false, cx)`，清空 `active_table_cell`、`table_drag`、`active_source_block`、`active_table_source`、`mermaid_active`、`mermaid_pan`、`is_selecting`、`link_press`、`pending_link_click`，再采样 `doc.edit_revision` 并聚焦编辑区；
   - 下列任意入口立即清空 `block_drag` 与 `block_settle`：
     - `MarkdownEditor::prepare_for_outline_drag`（与大纲拖动互斥）；
     - `MarkdownEditor::toggle_view_mode`；
     - `MarkdownEditor::on_mouse_down`（正文点击）、`on_mouse_up_out`（窗口外松手）；
     - `MarkdownEditor::on_undo` / `on_redo`；
     - `MarkdownEditor::handle_reload_outcome`（外部重载或大文件全文加载完成）；
     - `ZeroViewApp` 切标签页、关标签页、退出弹窗、重载弹窗。
   - **提交后视口稳定**：成功调用 `self.doc.move_editor_block_range(...)` 后，若为单块拖动则将光标钳位出实时预览隐藏前缀（`clamp_offset_out_of_hidden_prefix`），调用 `self.emit_document_changed(false, cx)`（保持当前视口不动），写入 `BlockSettle { doc_id, block_start, block_end, glow: 1.0 }` 并启动缓出动画。

---

## 4. 测试策略（TDD）

### 4.1 `zeroview-core` 单元测试（`reorder.rs` & `lib.rs`）
1. **语义块归并全覆盖**：
   - 连续多行 `Paragraph` 合并、空行打断拆分；
   - 连续多行 `Blockquote` 合并；
   - 嵌套 `ListItem`（含松散嵌套空行）：拖父项带走整棵子树、拖子项仅带走自身及更深层子项；
   - `Heading`、`CodeBlock`、`Table`、`MathBlock`、`HtmlBlock`、`ImageBlock`、`ThematicBreak` 各自独立为 1 单元；
   - `Frontmatter` 与 `BlankLine` 返回 `None`。
2. **跨块选区扩展**：
   - 无选区或选区未覆盖抓取块 → 仅拖单块；
   - 跨多块选区（含末尾停在下一行行首 `\n` 的整行选区）→ 自动扩展为完整连续语义块集合，不劈开段落/代码块/列表子树；
   - 选区覆盖文首 `Frontmatter` + 正文 → 自动裁掉 `Frontmatter` 仅搬移正文。
3. **投放边界与 `preview_editor_block_move`**：
   - 禁止投放到 `Frontmatter` 上方；
   - 禁止投放到源区间内部及紧邻源前/后的 no-op 边界；
   - 顶层块拖动时禁止拆开父子列表项，缩进子列表项拖动时允许在同级列表项之间重排；
   - `After(i)` 与 `Before(i + 1)` 规范化为同一非空 `insert_line`。
4. **`Document::move_editor_block_range` 端到端**：
   - 单块向上/向下搬移：校验文本、空行规范化、尾换行、`dirty == true`、光标落点、增量解析 `blocks`/`outline` 与全量解析严格一致、单步 `undo()` 完整还原并清 `dirty`、单步 `redo()` 完整复现；
   - 多块选区搬移：`preserve_selection = true` 保留搬移后整段选区，单步 `undo()` 还原原文本与原选区，单步 `redo()` 还原搬移后选区；
   - 处于 `is_loading_full` 时严格拒绝、不标脏、不入撤销栈。

### 4.2 `zeroview-app` 单元测试（`block_drag.rs`）
1. **去抖基准命中**：扣除 `opening` / `closing` 双空槽高度后，前后帧命中结果保持稳定；单元上半部→`Before`、下半部→`After`、相邻单元交界规范化去重、横向/纵向越界返回取消态 `None`；
2. **双空槽总高守恒**：落点切换时任意过渡帧均满足 `opening_h + closing_h == BLOCK_DROP_SLOT_HEIGHT`（误差 `< 1e-3`），有限帧内收敛至终态；进入取消区平滑收敛至双 `None`；
3. **边缘自动滚动**：顶/底 `44px` 热区外返回 `0.0`，热区内按深度线性递增至 `18.0`，到达顶/底滚动极限自动归零，横向取消区自动停滚；
4. **提交守卫与摘要提取**：`should_commit_block_drag` 在 `doc_id` / `edit_revision` / `is_loading_full` / `ViewMode::Source` 任一失配时返回 `false`；各块类型标签与长文本 UTF-8 安全截断正确。

---

## 5. 改动文件清单

| 文件 | 变更性质 |
|---|---|
| `crates/zeroview-core/src/reorder.rs` | 新增语义块归并、跨块选区扩展、投放边界与轻量预览纯函数及 `LineRangeMovePlan::new_moved_end_byte` |
| `crates/zeroview-core/src/document.rs` | 新增 `Document::move_editor_block_range` |
| `crates/zeroview-core/src/lib.rs` | 导出新增公共类型/函数并补充核心端到端单测 |
| `crates/zeroview-app/src/block_drag.rs` | **新建**：正文块拖动状态机、去抖命中、双空槽守恒动画、边缘自动滚动、左槽手柄与浮层渲染及单测 |
| `crates/zeroview-app/src/main.rs` | 注册 `mod block_drag;` |
| `crates/zeroview-app/src/editor_view.rs` | 挂载左槽 `⋮⋮` 手柄（微调 `Hx` 左移 `4px`）、插入双空槽与落位高亮、暂停拖动期 `observe_heights`、暴露移动/提交/取消入口与状态清理 |
| `crates/zeroview-app/src/app_state.rs` | 全窗口 `on_app_mouse_move` / `on_app_mouse_up` / `on_escape` 与切/关标签页生命周期转发 |
