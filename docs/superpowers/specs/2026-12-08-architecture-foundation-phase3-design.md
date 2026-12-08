# ZeroView 架构打底（阶段三：外围大文件整理、内核测试分层与架构文档收官）设计规格

- **日期**：2026-12-08
- **适用仓库**：`ZeroView_2`（Rust Edition 2024，5-crate 工作区，`gpui = "0.2.2"`）
- **前置阶段**：
  - 阶段一设计规格：[2026-12-07-architecture-foundation-phase1-design.md](file:///Volumes/nick-disk/projects/tools/ZeroView_2/docs/superpowers/specs/2026-12-07-architecture-foundation-phase1-design.md)（已完成，`editor_view/` 拆解 + 全仓 `fmt`/`clippy -D warnings` 三平台门禁 + 统一 `crate::fonts`）
  - 阶段二设计规格：[2026-12-08-architecture-foundation-phase2-design.md](file:///Volumes/nick-disk/projects/tools/ZeroView_2/docs/superpowers/specs/2026-12-08-architecture-foundation-phase2-design.md)（已完成，`app_state/` 与 `panels/` 拆解 + 6 域子状态/`*Core` + 互斥 `ActiveModal` + 单一焦点 + 10 级 `decide_escape_action` + 4 文档生命周期钩子）
- **目标版本基线**：`v0.2.0`（分支 `main`，阶段二终态提交 `1febf60`）

---

## 1. 目标与边界

### 1.1 核心目标

在**零行为回归、零新增第三方 crate、对外调用路径 100% 向后兼容**的前提下，完成三阶段架构打底的收官工作：

1. **拆解 `crates/zeroview-app/src/html_render.rs`（4,179 行）**为职责清晰的目录模块 `html_render/`，顺带清理零调用死代码 `HtmlRenderer::render_block` 并补齐 `NotifyHandler` 类型别名。
2. **拆解 `crates/zeroview-app/src/sidebar.rs`（3,223 行）**为目录模块 `sidebar/`，将文件树/大纲/全局搜索三大页签对称收敛为 `render_sidebar_{files,outline,search}_tab`，保持全部既有 `pub(crate)` 门面重导出。
3. **轻量化 `app_state/tabs.rs`（1,498 行 → ≤ 1,400 行）**：将文档导出流程迁出至独立子模块 `app_state/export.rs`，同时优化 HTML/Pandoc 导出载荷仅克隆 `Rope` 与标题（避免克隆整份 `Document`），为未来 Hot Exit 草稿持久化留出充足演进余量。
4. **分层 `crates/zeroview-core/src/lib.rs`（3,385 行 → < 150 行）**：将 74 项全部基于公共 API 的测试迁至单测试二进制集成测试入口 `crates/zeroview-core/tests/core_integration.rs` 及 5 个领域子模块，`src/lib.rs` 回归纯模块声明与重导出。
5. **全面重写 [ARCHITECTURE.md](file:///Volumes/nick-disk/projects/tools/ZeroView_2/ARCHITECTURE.md)**：使全仓架构文档与三阶段完成后的真实代码、目录边界、依赖铁律、无头测试原则与扩展锚点 100% 一致。

### 1.2 明确不做（Non-Goals / YAGNI）

- 不升级 `gpui`（保持 `0.2.2`）或新增第三方 crate；不改变 5-crate 工作区结构。
- 不将 `sidebar` 或 `html_render` 拆成新的 GPUI `Entity`（继续保持窗口级 `ZeroViewApp` 与文档级 `MarkdownEditor` 两个核心 `Entity` 根）。
- 不在本阶段拆解 `zeroview-core/src/document.rs`（2,342 行）、`zeroview-core/src/html_to_md.rs`（2,248 行）与 `zeroview-app/src/image_fast.rs`（2,201 行）。
- 不重写 `HtmlRenderer::render_block_nodes` / `render_inline_markup_text` / `sidebar` 的既有对外调用签名（避免波及阶段一、二刚收敛的 `editor_view/` 与 `app_state/` 调用点）。
- 不实现 Hot Exit 磁盘持久化、跨文件批量替换 UI 或新导出格式；不引入新的 `#![allow(clippy::...)]` 或随意局部 `#[allow]`。

---

## 2. 模块一：`html_render/` 目录拆解设计

### 2.1 目标目录结构与行数上限

将 `crates/zeroview-app/src/html_render.rs`（4,179 行）迁移为目录模块 `crates/zeroview-app/src/html_render/`：

| 文件 | 职责范围 | 目标上限 |
|---|---|---|
| `html_render/mod.rs` | 模块声明、门面重导出、`LinkClickHandler` / `DetailsToggleHandler` / `NotifyHandler` 类型别名、`HtmlRenderer<'a>` 结构体、`render_block_nodes` 顶层编排与 `next_id` / `italic_of` 基础方法 | ≤ 300 行 |
| `html_render/inline_markup.rs` | 编辑器单行与表格单元格行内标记解析渲染：`match_br_tag`、`find_closing_code_span`、`split_table_cell_br_lines`、`build_inline_markup_runs`、`render_single_inline_markup_line`、`render_inline_markup_text` | ≤ 450 行 |
| `html_render/blocks.rs` | `impl HtmlRenderer` 块级与内置卡片渲染：`render_children`、`push_text_with_markdown`、`render_code_card`、`render_markdown_heading`、`render_badge_row`、`render_block_node` | ≤ 1,100 行 |
| `html_render/media_table.rs` | 图片/HTML 表格渲染与尺寸样式纯函数：`render_img_element`、`render_img_loading_card`、`render_remote_img_error_card`、`render_local_image`、`render_html_table`、`collect_rows`、`html_nodes_char_len`、`DimHint`、`ImgStyleHints`、`strip_css_important`、`parse_dim_hint`、`parse_zoom_hint`、`resolve_dim_hint`、`parse_img_style_hints`、`clamp_html_img_render_size`、`compute_html_img_display_size`、`cell_is_caption`、`style_dim_hint`、`normalize_html_whitespace` | ≤ 850 行 |
| `html_render/rich_inline.rs` | 富行内混排流引擎：`flush_inline`、`flush_rich_inline`、`ScriptKind`、`InlineStyleState`、`RichInlineItem`、`trim_rich_row_whitespace`、`nodes_need_rich_inline_flow`、`inspect_standalone_img`、`append_styled_html_text`、`trim_text_segment_edges`、`is_rendered_as_block` | ≤ 1,050 行 |
| `html_render/badges.rs` | Markdown 块/徽章解析、`shields.io` 离线胶囊回退与链接打开：`BadgeLink`、`looks_like_markdown_block_or_badge`、`parse_atx_heading`、`is_hr_line`、`parse_list_line`、`parse_badge_links_line`、`find_matching_bracket`、`find_matching_paren`、`ShieldsBadgeFallback`、`parse_shields_badge_fallback`、`render_shields_badge_pill`、`is_shields_io_url`、`parse_shields_*`、`extract_shields_dynamic_label`、`split_shields_segments`、`decode_shields_text`、`percent_decode_simple`、`badge_value_text_color`、`open_badge_target`、`open_path_with_default` | ≤ 600 行 |
| `html_render/tests.rs` | 既有 6 项单元测试（通过 `#[cfg(test)] mod tests;` 挂载于 `mod.rs` 末尾） | ~470 行 |

### 2.2 接口契约、微清理与跨平台约束

- **对外门面 100% 兼容**：`html_render/mod.rs` 保留所有外部消费者使用的公开与 `pub(crate)` 符号：`LinkClickHandler`、`HtmlRenderer`、`render_inline_markup_text`、`split_table_cell_br_lines`、`ImgStyleHints`、`parse_img_style_hints`、`compute_html_img_display_size`、`ShieldsBadgeFallback`、`parse_shields_badge_fallback`、`render_shields_badge_pill`。外部文件（`editor_view/blocks/media.rs`、`editor_view/table.rs`、`editor_view/input.rs`、`editor_view/tests.rs`）无需任何导入路径修改。
- **死代码与类型别名清理**：
  - 删除全仓零调用者的 `HtmlRenderer::render_block`（同步移除 `#[allow(dead_code, clippy::too_many_arguments)]`）；
  - 定义 `type NotifyHandler = std::rc::Rc<dyn Fn(&mut App) + 'static>;` 替换 `HtmlRenderer::on_notify` 与 `render_block_nodes` 中的裸类型写法。
- **单向依赖铁律**：`html_render/` 仅允许依赖 `zeroview-core`、`zeroview-theme`、`zeroview-export`、`gpui` 以及底层工具模块（`crate::fonts`、`crate::highlight`、`crate::image_fast`、`crate::mermaid_render`、`crate::remote_image`、`crate::theme_ext`），**严禁**引用 `crate::app_state`、`crate::panels`、`crate::sidebar` 或 `crate::editor_view`。
- **跨平台 `#[cfg]` 审计**：`badges.rs::open_path_with_default` 包含 `#[cfg(target_os = "macos")]`、`#[cfg(target_os = "windows")]`、`#[cfg(all(unix, not(target_os = "macos")))]`（或 `not(any(macos, windows))`）三套实现；必须确保 `std::process::Command` 及 Windows 独占导入（如有）与对应平台门控严格匹配，在三平台 `clippy -D warnings` 下零未用导入或死代码告警。

---

## 3. 模块二：`sidebar/` 目录拆解与 `app_state/export.rs` 减压

### 3.1 `sidebar/` 目录结构与行数上限

将 `crates/zeroview-app/src/sidebar.rs`（3,223 行）迁移为目录模块 `crates/zeroview-app/src/sidebar/`：

| 文件 | 职责范围 | 目标上限 |
|---|---|---|
| `sidebar/mod.rs` | 模块挂载与 `pub(crate) use` 门面重导出、`render_sidebar` 顶层外壳/页签切换栏/拖宽手柄及公共按钮原语（`sidebar_toolbar_btn`、`sidebar_flag_btn`） | ≤ 350 行 |
| `sidebar/files.rs` | 文件树页签 `render_sidebar_files_tab`（从 `render_sidebar` 的 `SidebarTab::Files` 分支对称抽离）、`SidebarFileRow`、`DragEntryPreview`（`impl gpui::Render`）、`tree_row_action_btn`、`render_sidebar_inline_row` | ≤ 1,000 行 |
| `sidebar/outline.rs` | 大纲页签与大纲拖拽几何纯函数：`VisibleOutlineRow`、`OUTLINE_ROW_BASE_HEIGHT`、`OUTLINE_LIST_PAD_Y`、`OUTLINE_DRAG_ACTIVATE_DISTANCE`、`OutlineDragSlot`、`OutlineRowHitZone`、`fold_dragged_subtree_rows`、`compute_outline_gap_slot`、`build_outline_drag_slots`、`update_outline_row_shifts_for_transition`、`advance_outline_shifts`、`hit_test_outline_drop_zone`、`compute_outline_autoscroll_delta`、`build_visible_outline_rows`、`visible_outline_row_for_index`、`OutlineRowDragState`、`build_outline_grip_dots`、`render_outline_drag_gap_slot`、`render_outline_row`、`render_sidebar_outline_tab` | ≤ 1,150 行 |
| `sidebar/search.rs` | 全局搜索页签与结果行辅助：`GlobalSearchRow`、`flatten_global_search_rows`、`char_indices_for_byte_range`、`format_global_search_status`、`split_rel_path_name_and_dir`、`render_sidebar_search_tab` | ≤ 550 行 |
| `sidebar/tests.rs` | 既有全部侧边栏单元测试（通过 `#[cfg(test)] mod tests;` 挂载于 `mod.rs` 末尾） | ~500 行 |

- **对外门面 100% 兼容**：`sidebar/mod.rs` 通过 `pub(crate) use outline::{...};` 与 `pub(crate) use search::{...};` 完整保持 `app_state/`（`outline_drag.rs`、`mod.rs`、`state.rs`）访问的所有符号路径，零跨模块调用点修改。
- **对称架构**：`render_sidebar` 内的页签内容分发统一为：
  - `SidebarTab::Files => self.render_sidebar_files_tab(cx)`
  - `SidebarTab::Outline => self.render_sidebar_outline_tab(cx)`
  - `SidebarTab::Search => self.render_sidebar_search_tab(cx)`

### 3.2 `app_state/export.rs` 抽离与轻量导出载荷

将 `crates/zeroview-app/src/app_state/tabs.rs`（当前 1,498 行）中的文档导出链路整体抽离为独立子模块 `crates/zeroview-app/src/app_state/export.rs`（≤ 250 行），由 `app_state/mod.rs` 挂载 `mod export;`：

- **迁出符号**：`ExportKind`、`run_export_dialog`、`export_html_action`、`export_pdf_action`、`export_pandoc_format`。
- **轻量化导出载荷（解决阶段二 Minor P2-T3）**：
  ```rust
  /// 供后台 I/O 线程消费的导出数据快照：HTML/Pandoc 仅克隆 Rope 与标题，
  /// 避免在超大文档导出时额外克隆 blocks/outline/layout 索引。
  enum ExportPayload {
      Html { rope: Rope, title: String },
      Pdf(Box<Document>),
      Pandoc { fmt: PandocFormat, rope: Rope },
  }
  ```
  - HTML 与 Pandoc 分支仅在 UI 线程执行 $O(1)$ 的 `doc.buffer.rope_snapshot()`（`ropey::Rope` 底层为 `Arc` 持久化树，快照克隆几乎零成本）与 `doc.title().to_string()`，并在 `run_blocking_io` 线程中执行 `rope.to_string()` 与写盘；
  - 纯 Rust PDF 导出因需要完整块列表与大纲信息，保持 `Box<Document>` 克隆；
  - 保留既有 `allow_action_closing_non_confirm_modal(cx)` 模态守卫、`pandoc_available()` 前置校验与全部对话框/Toast 文案不变。
- **收效**：`app_state/tabs.rs` 降至 **≤ 1,350 行**（远低于 1,500 行上限），为后续接入 Hot Exit 草稿快照预留充足空间。

---

## 4. 模块三：`zeroview-core` 集成测试分层

### 4.1 现状与迁移策略

- `crates/zeroview-core/src/lib.rs` 当前共 3,385 行：第 1–62 行为模块声明与 `pub use` 重导出，第 63–3,385 行为 `#[cfg(test)] mod tests`，包含 **74 项** `#[test]` 函数，经静态核验 100% 通过 `zeroview_core::*` 公共 API 断言、零私有内部字段/方法依赖。
- 迁移采用**单测试二进制入口 + 5 个领域子模块**结构，避免为每组测试重复链接独立可执行文件，同时保留既有 `incremental_reparse.rs` 与 `perf_probe.rs` 不动：

```text
crates/zeroview-core/
├── src/
│   └── lib.rs                     # 纯模块声明与 pub use 重导出（~65 行，< 150 行）
└── tests/
    ├── core_integration.rs        # 单测试二进制入口：声明 mod core; 下的 5 个领域测试模块
    ├── core/
    │   ├── document_io.rs         # 文档编解码、原子保存、外部变更/删除/冲突、异步保存/探测、两阶段加载（15 项）
    │   ├── editing_ime.rs         # IME 组合输入、UTF-16/选删、智能编辑、任务/代码块/标题原位修改、HTML 智能粘贴（19 项）
    │   ├── instant_render.rs      # 即时渲染映射、标题/HTML/公式/图片/徽章解析与投影、styled runs 切片（16 项）
    │   ├── search_replace.rs      # Rope 查找替换、正则捕获组与多行边界、单条原位替换、Quick Open 模糊排序、异步统计（12 项）
    │   └── reorder_table.rs       # GFM 表格操作、大纲折叠偏移与增量同步、大纲/行/编辑器块搬移、字数统计（12 项）
    ├── incremental_reparse.rs     # 既有，不动（2 passed + 1 ignored）
    └── perf_probe.rs              # 既有，不动（1 ignored）
```

### 4.2 严格测试守恒不变量

- 迁移前后总测试数量与行为 100% 守恒：`zeroview-core` 既有各子模块内的 40 项单元测试保持原位不动，74 项公共 API 测试完整迁入 `core_integration`（40 + 74 + 2 = 116 passed + 2 ignored），全工作区维持 **306 passed, 0 failed, 2 ignored**。
- 迁移过程中只调整 `use super::*;` → `use zeroview_core::*;` 及模块组织，不删减、不弱化任何断言。

---

## 5. 模块四：全面重写 `ARCHITECTURE.md`

当前根目录 [ARCHITECTURE.md](file:///Volumes/nick-disk/projects/tools/ZeroView_2/ARCHITECTURE.md) 仅 44 行，内容停留在早期 MVP 阶段，存在两类严重过时：
1. 未反映阶段一至三完成后的完整目录模块结构（`editor_view/`、`app_state/`、`panels/`、`sidebar/`、`html_render/`、`fonts.rs`、`zeroview-core/tests/`）；
2. 功能对照表仍将已落地的“文件夹全文搜索”“偏好设置弹窗”“HTML 智能粘贴”“LaTeX 数学公式渲染”“大纲与块拖拽重排”误标为“后续扩展”。

重写后的 [ARCHITECTURE.md](file:///Volumes/nick-disk/projects/tools/ZeroView_2/ARCHITECTURE.md) 全部用中文编写，包含以下 6 个精炼章节：

1. **核心设计原则**：纯 Rust + GPUI 零 WebView、单一文档真源（`ropey::Rope`）、内核与 UI 严格解耦、单一 GPUI `Entity` 根 + 域子状态 + 无头 `*Core` 状态机。
2. **Workspace 5-Crate 分层与单向依赖图**：用 Mermaid `flowchart` 清晰展示 5 个 crate 及 `zeroview-app` 内部各目录模块的单向依赖方向与红线（`editor_view/` 不依赖壳层、`html_render/` 不反向依赖编辑器/壳层）。
3. **核心目录架构地图**：
   - `zeroview-core`（模块职责 + `tests/core_integration.rs` 分层测试布局）；
   - `zeroview-app`（`editor_view/`、`app_state/`、`panels/`、`sidebar/`、`html_render/`、`fonts.rs`、`io_pool.rs`、媒体/公式/高亮子系统）。
4. **关键运行时机制与工程不变量**：
   - 无缝即时渲染（Instant Rendering）与大文件两阶段只读加载；
   - 模态互斥（`ActiveModal`）、单一焦点仲裁（`PendingFocusTarget` + `ModalActionGuard`）、10 级纯函数 `decide_escape_action`；
   - 动画帧单飞防重入（`frame_pending` 独占生命周期）与异步防过期（`CancelToken` + `generation`）；
   - 跨平台约束与测试分层（macOS 主线程 `TISCopyCurrentKeyboardInputSource` 限制下的无头纯 Rust 单测策略、三平台 `#[cfg]` 门控与 CI `fmt` + `clippy -D warnings` + `cargo test --workspace` 门禁）。
5. **当前功能矩阵（按真实代码核对）**：准确列示编辑器、导航、搜索、媒体/公式/HTML 渲染、主题/字体、导出管线与版本管理（`scripts/version.{sh,ps1}`）已实现能力。
6. **已落地的三大演进扩展锚点**：
   - **Hot Exit 未保存草稿快照**：[app_state/tabs.rs](file:///Volumes/nick-disk/projects/tools/ZeroView_2/crates/zeroview-app/src/app_state/tabs.rs) 的 4 个文档生命周期单点钩子（`on_editor_document_changed` / `on_document_saved` / `on_document_force_reloaded` / `on_tab_removed`）；
   - **工作区跨文件批量替换**：[app_state/search.rs](file:///Volumes/nick-disk/projects/tools/ZeroView_2/crates/zeroview-app/src/app_state/search.rs) + `GlobalSearchState`；
   - **扩展导出格式与独立预览管线**：[app_state/export.rs](file:///Volumes/nick-disk/projects/tools/ZeroView_2/crates/zeroview-app/src/app_state/export.rs) + `zeroview-export`。

---

## 6. 阶段三全量验收门禁

完成全部任务后，必须现场执行以下全部命令并确认退出码为 `0`：

1. **生产文件行数门禁**：
   - `html_render/` 全部生产文件 ≤ 1,500 行（`mod.rs ≤ 300`）；
   - `sidebar/` 全部生产文件 ≤ 1,500 行（`mod.rs ≤ 350`）；
   - `app_state/` 全部生产文件 ≤ 1,500 行（`mod.rs ≤ 1,000`、`tabs.rs ≤ 1,400`、`export.rs ≤ 250`）；
   - `panels/` 全部生产文件 ≤ 1,500 行（`mod.rs ≤ 700`）；
   - `crates/zeroview-core/src/lib.rs` < 150 行。
2. **单向依赖铁律扫描**：
   - `! grep -rn "ZeroViewApp\|crate::panels\|crate::sidebar" crates/zeroview-app/src/editor_view/`
   - `! grep -rn "crate::app_state\|crate::panels\|crate::sidebar\|crate::editor_view" crates/zeroview-app/src/html_render/`
3. **测试守恒与代码质量门禁**：
   - `cargo fmt --all -- --check`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo test --workspace`（306+ passed, 0 failed, 2 ignored，含 `core_integration` 74/74 全绿）
   - `bash scripts/version.sh check`
   - 零新增第三方 crate 依赖；零新增 `#![allow(...)]` 或随意局部 `#[allow]`（且因删除 `HtmlRenderer::render_block` 净减少 1 处既有 `#[allow]`）。
