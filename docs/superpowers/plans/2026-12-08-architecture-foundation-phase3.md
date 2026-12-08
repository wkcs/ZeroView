# ZeroView 架构打底（阶段三：外围大文件整理、内核测试分层与架构文档收官）实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在零行为回归、零新增第三方 crate 与外部调用路径 100% 向后兼容前提下，完成三阶段架构打底收官：将 `zeroview-core/src/lib.rs` 瘦身至纯模块导出（< 150 行）并把 74 项公共 API 测试迁入单二进制集成测试入口 `tests/core_integration.rs`；将 `app_state/tabs.rs` 导出链路抽离为轻量化 `app_state/export.rs`；将 `html_render.rs`（4,179 行）与 `sidebar.rs`（3,223 行）分别拆解为生产文件均 ≤ 1,500 行的目录模块；并全面重写 `ARCHITECTURE.md` 使文档与三阶段终态代码 100% 对齐。

**Architecture:** 延续阶段一、二验证成功的“门面重导出零破坏 + 垂直子域拆解 + 单向依赖红线 + 跨平台 `#[cfg]` 逐项静态审计”模式；先在 `zeroview-core` 导出 `pub use ropey::Rope;` 并完成核心测试分层，随后抽离 `app_state/export.rs` 减压 `tabs.rs`，再分步拆解 `html_render/`（2 任务）与 `sidebar/`（1 任务），最后全面重写 `ARCHITECTURE.md` 并执行全仓验收门禁。

**Tech Stack:** Rust Edition 2024（workspace: `zeroview-core`、`zeroview-theme`、`zeroview-workspace`、`zeroview-export`、`zeroview-app`）、GPUI `0.2.2`、零新增第三方 crate。

## Global Constraints

- 所有对话、文档、代码注释及 commit 信息均使用中文。
- 零新增第三方 crate 依赖；保持 `gpui = "0.2.2"` 不变；保持 5-crate 工作区结构不变。
- 保持 `ZeroViewApp` 与 `MarkdownEditor` 为唯二核心 GPUI `Entity` 根，不将 `sidebar` 或 `html_render` 拆成新 `Entity`。
- 不在本阶段拆解 `zeroview-core/src/document.rs`、`zeroview-core/src/html_to_md.rs`、`zeroview-app/src/image_fast.rs`；不实现 Hot Exit 磁盘持久化、跨文件批量替换 UI 或新导出格式。
- 生产文件行数上限：
  - `html_render/` 全部生产文件 ≤ 1,500 行，且 `html_render/mod.rs` ≤ 300 行；
  - `sidebar/` 全部生产文件 ≤ 1,500 行，且 `sidebar/mod.rs` ≤ 350 行；
  - `app_state/` 全部生产文件 ≤ 1,500 行，且 `app_state/mod.rs` ≤ 1,000 行、`app_state/tabs.rs` ≤ 1,400 行、`app_state/export.rs` ≤ 250 行；
  - `panels/` 全部生产文件 ≤ 1,500 行，且 `panels/mod.rs` ≤ 700 行；
  - `crates/zeroview-core/src/lib.rs` < 150 行。
- 单向依赖铁律：
  - `editor_view/` 严禁引用 `ZeroViewApp`、`crate::panels`、`crate::sidebar`；
  - `html_render/` 严禁引用 `crate::app_state`、`crate::panels`、`crate::sidebar`、`crate::editor_view`。
- 禁止新增 `#![allow(clippy::...)]` 或随意局部 `#[allow]`（并随删除死方法 `HtmlRenderer::render_block` 净减少 1 处既有 `#[allow]`）；保持 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`bash scripts/version.sh check` 全部退出码 `0`。
- 测试严格守恒：`zeroview-core` 74 项公共 API 测试全部保留且不弱化断言，全工作区通过数只增不减（≥ 306 passed, 0 failed, 2 ignored）。
- 参考设计规格：[docs/superpowers/specs/2026-12-08-architecture-foundation-phase3-design.md](file:///Volumes/nick-disk/projects/tools/ZeroView_2/docs/superpowers/specs/2026-12-08-architecture-foundation-phase3-design.md)。

---

## 文件职责映射

- Modify: `crates/zeroview-core/src/lib.rs` — 纯 crate 根模块声明与 `pub use` 重导出（新增 `pub use ropey::Rope;`；< 150 行）。
- Create: `crates/zeroview-core/tests/core_integration.rs` — 单测试二进制入口，挂载 `tests/core/` 下 5 个领域测试子模块：
  - Create: `crates/zeroview-core/tests/core/document_io.rs` — 编码/保存/外部变更/异步保存/两阶段加载（15 项）。
  - Create: `crates/zeroview-core/tests/core/editing_ime.rs` — IME/选删/智能编辑/代码块与标题修改/HTML 粘贴（19 项）。
  - Create: `crates/zeroview-core/tests/core/instant_render.rs` — 即时渲染/HTML/公式/图片/徽章/styled runs（16 项）。
  - Create: `crates/zeroview-core/tests/core/search_replace.rs` — Rope 查找替换/正则/Quick Open 模糊排序/异步统计（12 项）。
  - Create: `crates/zeroview-core/tests/core/reorder_table.rs` — GFM 表格/大纲折叠与搬移/编辑器块搬移/字数统计（12 项）。
- Create: `crates/zeroview-app/src/app_state/export.rs` — 文档导出流程（`ExportKind`、`ExportPayload`、`run_export_dialog`、`export_html_action`、`export_pdf_action`、`export_pandoc_format` 及轻量化载荷单测，≤ 250 行）。
- Modify: `crates/zeroview-app/src/app_state/tabs.rs`、`crates/zeroview-app/src/app_state/mod.rs` — 移除迁出导出逻辑（`tabs.rs` ≤ 1,400 行）并挂载 `mod export;`。
- Replace: `crates/zeroview-app/src/html_render.rs` → 目录模块 `crates/zeroview-app/src/html_render/`：
  - Create: `crates/zeroview-app/src/html_render/mod.rs` — 门面重导出、`LinkClickHandler`/`DetailsToggleHandler`/`NotifyHandler`、`HtmlRenderer` 结构体与 `render_block_nodes`（≤ 300 行）。
  - Create: `crates/zeroview-app/src/html_render/inline_markup.rs` — 单行与表格单元格行内标记引擎（≤ 450 行）。
  - Create: `crates/zeroview-app/src/html_render/media_table.rs` — 图片与 HTML 表格渲染 + 尺寸样式纯函数（≤ 850 行）。
  - Create: `crates/zeroview-app/src/html_render/badges.rs` — Markdown 块/徽章解析、`shields.io` 离线胶囊回退与三平台 `open_path_with_default`（≤ 600 行）。
  - Create: `crates/zeroview-app/src/html_render/rich_inline.rs` — 富行内混排流引擎（≤ 1,050 行）。
  - Create: `crates/zeroview-app/src/html_render/blocks.rs` — 块级编排与代码/标题/徽章卡片（≤ 1,100 行）。
  - Create: `crates/zeroview-app/src/html_render/tests.rs` — 既有 6 项单元测试。
- Replace: `crates/zeroview-app/src/sidebar.rs` → 目录模块 `crates/zeroview-app/src/sidebar/`：
  - Create: `crates/zeroview-app/src/sidebar/mod.rs` — 门面重导出、`render_sidebar` 顶层外壳与公共按钮原语（≤ 350 行）。
  - Create: `crates/zeroview-app/src/sidebar/files.rs` — 文件树页签 `render_sidebar_files_tab`、行内编辑与拖拽预览（≤ 1,000 行）。
  - Create: `crates/zeroview-app/src/sidebar/outline.rs` — 大纲页签与大纲拖拽几何纯函数（≤ 1,150 行）。
  - Create: `crates/zeroview-app/src/sidebar/search.rs` — 全局搜索页签与结果行纯函数（≤ 550 行）。
  - Create: `crates/zeroview-app/src/sidebar/tests.rs` — 既有全部侧边栏单元测试。
- Modify: `ARCHITECTURE.md` — 全面重写，反映三阶段终态架构、依赖铁律、无头测试原则、当前功能矩阵与三大扩展锚点。

---

### Task 1: 瘦身 `zeroview-core/src/lib.rs` 并将 74 项公共 API 测试迁入 `tests/core_integration.rs`

**Files:**
- Modify: `crates/zeroview-core/src/lib.rs`
- Create: `crates/zeroview-core/tests/core_integration.rs`
- Create: `crates/zeroview-core/tests/core/document_io.rs`
- Create: `crates/zeroview-core/tests/core/editing_ime.rs`
- Create: `crates/zeroview-core/tests/core/instant_render.rs`
- Create: `crates/zeroview-core/tests/core/search_replace.rs`
- Create: `crates/zeroview-core/tests/core/reorder_table.rs`

**Interfaces:**
- Consumes: `zeroview-core` 全部既有公共导出及 `ropey` 工作区依赖
- Produces:
  - `zeroview_core::Rope`（在 `crates/zeroview-core/src/lib.rs` 中新增 `pub use ropey::Rope;` 供 Task 2 `app_state/export.rs` 直接引用，零新增依赖）
  - 瘦身后的 `crates/zeroview-core/src/lib.rs`（< 150 行）
  - 单测试二进制集成测试入口 `crates/zeroview-core/tests/core_integration.rs`（74 项全通过）

- [ ] **Step 1: 创建单测试二进制入口与 5 个领域子模块并按精确清单迁入全部 74 项测试**

1. 创建 `crates/zeroview-core/tests/core_integration.rs`：
```rust
//! `zeroview-core` 公共 API 集成测试入口（单测试二进制，按 5 个核心域分文件组织）。

#[path = "core/document_io.rs"]
mod document_io;
#[path = "core/editing_ime.rs"]
mod editing_ime;
#[path = "core/instant_render.rs"]
mod instant_render;
#[path = "core/reorder_table.rs"]
mod reorder_table;
#[path = "core/search_replace.rs"]
mod search_replace;
```

2. 将 `crates/zeroview-core/src/lib.rs` 中 `#[cfg(test)] mod tests` 内的 74 项 `#[test]` 函数按以下精确归属原样迁入对应文件（将 `use super::*;` 替换为 `use zeroview_core::*;`，保留全部断言不作任何弱化）：
   - `tests/core/document_io.rs`（15 项）：`decodes_utf8_bom_utf16_and_gb18030_markdown`、`formats_cloud_provider_error_helpfully`、`virtual_title_overrides_untitled_fallback`、`dirty_flag_clears_when_content_reverts_to_saved`、`saving_moves_the_dirty_baseline`、`follows_external_file_modifications`、`tracks_external_deletion_and_restoration`、`async_save_preserves_dirty_flag_when_edited_in_flight`、`async_disk_probe_detects_change_and_missing`、`staged_large_file_open_protects_until_full_snapshot_loaded`、`preserves_all_encodings_and_line_endings_on_save_roundtrip`、`atomic_save_leaves_no_temp_files_and_preserves_symlink`、`external_conflict_flag_sets_and_clears_properly`、`atomic_save_handles_long_multibyte_filename_without_nametoolong`、`gb18030_large_multibyte_crlf_handles_output_full_cleanly`。
   - `tests/core/editing_ime.rs`（19 项）：`task_toggle_and_undo_redo_work`、`ime_composition_does_not_pollute_undo_or_redo_and_commits_atomically`、`ime_composition_replacing_selection_and_clearing_records_single_delete`、`utf16_offset_in_str_handles_ascii_cjk_and_surrogate_pairs`、`word_range_and_line_select_and_delete_helpers_work`、`ime_composition_is_committed_before_direct_edits_and_save`、`smart_type_auto_pairs_wraps_skips_and_upgrades_correctly`、`smart_backspace_deletes_pairs_and_steps_out_nested_list_and_quote`、`smart_enter_closes_fences_indents_code_and_fixes_nested_quote`、`smart_soft_break_multiline_indent_prefix_navigation_and_plain_strip`、`html_to_markdown_converts_rich_document_structures`、`ide_plain_code_html_falls_back_to_none_and_url_paste_wraps_selection`、`loading_full_readonly_blocks_formatting_and_insert_without_corrupting_selection`、`set_code_block_language_updates_info_preserves_metadata_respects_readonly_and_undo`、`set_code_block_language_handles_tilde_fence_indented_leading_ws_and_selections`、`set_heading_at_line_updates_in_place_preserves_selection_and_guards_boundaries`、`set_heading_at_line_handles_reversed_selection_utf8_empty_and_indented_headings`、`replace_range_with_selection_noop_does_not_clobber_previous_undo_after_selection`、`text_buffer_from_text_and_from_trait_preserve_content`（总计 15 + 19 + 16 + 12 + 12 = 74 项）。
   - `tests/core/instant_render.rs`（16 项）：`instant_render_hides_and_reveals_markers_losslessly`、`heading_prefix_collapses_when_inactive_and_reveals_on_caret`、`markdown_blocks_and_outline_extract_correctly`、`parses_html_blocks_and_inline_html_cleanly`、`parses_picture_div_center_and_nested_badge_links`、`parses_and_formats_latex_math`、`inline_math_projects_unicode_and_maps_offsets`、`cursor_and_selection_reveal_inline_and_heading_markdown`、`ultra_long_line_skips_inline_parse_and_clips_display_window`、`split_styled_runs_precisely_slices_by_overlay_ranges`、`split_styled_runs_preserves_collapsed_math_runs`、`standalone_and_inline_image_parsing_strips_titles_angle_brackets_and_multi_image_lines`、`inline_br_html_img_sub_sup_and_conflicts_parse_and_project_cleanly`、`equal_length_replaced_segments_keep_utf8_boundaries_and_monotonic_mapping`、`nested_badge_links_html_img_trailing_slash_sub_br_and_angle_dest_guards`、`projected_line_with_options_matches_live_and_source_modes`。
   - `tests/core/search_replace.rs`（12 项）：`binary_search_match_and_outline_navigation_match_boundaries`、`find_matches_rope_supports_literal_case_whole_word_and_regex`、`async_stats_ignores_stale_revision_and_applies_current`、`linear_replace_all_handles_many_matches_and_preserves_undo`、`incremental_formatting_and_in_place_match_replace_work`、`whole_word_search_handles_symbols_and_validates_regex`、`regex_replacement_expands_capture_groups_for_single_and_all`、`fuzzy_match_and_quick_open_ranking_prioritize_filename_and_recency`、`find_and_replace_edge_cases_handle_symbols_named_groups_and_zero_width_regex`、`multiline_regex_single_replace_handles_anchors_word_boundaries_and_multiline_captures`、`fuzzy_match_and_quick_open_handle_consecutive_empty_cross_dir_and_long_paths`、`replace_current_in_matches_rejects_stale_or_invalid_ranges_and_validates_options`。
   - `tests/core/reorder_table.rs`（12 项）：`cjk_and_latin_word_count`、`table_edit_formats_cleanly`、`table_move_row_and_col_reorders_cells`、`incremental_outline_and_undo_redo_match_full_reparse`、`outline_collapsed_offsets_stay_synced_across_edits_undo_and_full_reparse`、`document_outline_strips_inline_markdown_in_atx_headings`、`document_move_outline_section_supports_single_step_undo_redo_and_preserves_collapsed`、`document_move_outline_section_respects_loading_guard_and_noop`、`document_move_line_range_supports_single_step_undo_redo_and_noop`、`document_move_editor_block_range_handles_single_multi_undo_redo_and_guards`、`document_move_editor_block_range_preserves_heading_levels_list_markers_and_noop`、`document_move_editor_block_range_normalizes_blank_boundaries_frontmatter_and_eof_without_newline`。

- [ ] **Step 2: 清理 `crates/zeroview-core/src/lib.rs` 并补齐 `pub use ropey::Rope;`**

删除 `crates/zeroview-core/src/lib.rs` 中的 `#[cfg(test)] mod tests { ... }`，在顶层重导出区新增：
```rust
pub use ropey::Rope;
```
确认 `crates/zeroview-core/src/lib.rs` 仅剩纯模块声明与重导出（约 65 行，< 150 行）。

- [ ] **Step 3: 验证行数、测试数量守恒、格式与 Clippy**

Run:
```bash
wc -l crates/zeroview-core/src/lib.rs crates/zeroview-core/tests/core_integration.rs crates/zeroview-core/tests/core/*.rs \
  && cargo fmt --all -- --check \
  && cargo clippy --workspace --all-targets -- -D warnings \
  && cargo test -p zeroview-core --test core_integration \
  && cargo test --workspace
```
Expected:
- `crates/zeroview-core/src/lib.rs` < 150 行；
- `core_integration` 精确通过 `74 passed; 0 failed; 0 ignored`；
- `zeroview-core` 单元测试 `40 passed; 0 failed`；全工作区精确 `306 passed, 0 failed, 2 ignored`；
- `fmt` 与 `clippy -D warnings` 全部退出码 `0`。

- [ ] **Step 4: 提交**

```bash
git add crates/zeroview-core/src/lib.rs crates/zeroview-core/tests/core_integration.rs crates/zeroview-core/tests/core
git commit -m "refactor(core): 瘦身 lib.rs 并将 74 项公共 API 测试分层迁入 tests/core_integration"
```

---

### Task 2: 抽离 `app_state/export.rs` 轻量化导出链路，为 `tabs.rs` 减压

**Files:**
- Create: `crates/zeroview-app/src/app_state/export.rs`
- Modify: `crates/zeroview-app/src/app_state/tabs.rs`
- Modify: `crates/zeroview-app/src/app_state/mod.rs`

**Interfaces:**
- Consumes: Task 1 导出的 `zeroview_core::Rope`，以及 `app_state/tabs.rs` 的 `active_editor` / `doc_parent_or_workspace_dir`、`app_state/overlays.rs` 的 `allow_action_closing_non_confirm_modal` / `export_theme`、`app_state/mod.rs` 的 `notify_toast`
- Produces:
  - `crates/zeroview-app/src/app_state/export.rs`（≤ 250 行）：`ExportKind`、`ExportPayload`（`Html { rope, title }` / `Pdf(Box<Document>)` / `Pandoc { fmt, rope }`）、`ExportPayload::from_document`、`run_export_dialog`、`export_html_action`、`export_pdf_action`、`export_pandoc_format` 及无头单测
  - 瘦身后的 `crates/zeroview-app/src/app_state/tabs.rs`（≤ 1,400 行）

- [ ] **Step 1: 先编写 `ExportPayload::from_document` 无头单测并验证 RED**

在 `crates/zeroview-app/src/app_state/export.rs` 中先写入 `#[cfg(test)] mod tests` 并在 `app_state/mod.rs` 挂载 `mod export;`：
```rust
#[cfg(test)]
mod tests {
    use super::*;
    use zeroview_core::Document;

    #[test]
    fn export_payload_snapshots_lightweight_rope_for_html_and_pandoc_and_full_doc_for_pdf() {
        let mut doc = Document::new(7, "# 标题\n\n正文内容\n", None);
        doc.set_virtual_title("导出示例");

        match ExportPayload::from_document(&doc, ExportKind::Html) {
            ExportPayload::Html { rope, title } => {
                assert_eq!(title, "导出示例");
                assert_eq!(rope.to_string(), "# 标题\n\n正文内容\n");
            }
            _ => panic!("HTML 导出应生成轻量 Rope + 标题快照"),
        }

        match ExportPayload::from_document(&doc, ExportKind::Pandoc(PandocFormat::Docx)) {
            ExportPayload::Pandoc { fmt, rope } => {
                assert_eq!(fmt, PandocFormat::Docx);
                assert_eq!(rope.to_string(), "# 标题\n\n正文内容\n");
            }
            _ => panic!("Pandoc 导出应生成轻量 Rope 快照"),
        }

        match ExportPayload::from_document(&doc, ExportKind::Pdf) {
            ExportPayload::Pdf(cloned) => {
                assert_eq!(cloned.title(), "导出示例");
                assert_eq!(cloned.buffer.text(), "# 标题\n\n正文内容\n");
            }
            _ => panic!("PDF 导出应保留完整 Document 快照"),
        }
    }
}
```
运行 `cargo test -p zeroview-app -- export_payload_snapshots_lightweight_rope` 确认编译失败（RED）。

- [ ] **Step 2: 迁出导出链路至 `app_state/export.rs` 并落地 `ExportPayload`（GREEN）**

1. 从 `crates/zeroview-app/src/app_state/tabs.rs` 迁出 `ExportKind`、`run_export_dialog`、`export_html_action`、`export_pdf_action`、`export_pandoc_format` 到 `crates/zeroview-app/src/app_state/export.rs`；同时清理 `tabs.rs` 中不再需要的导出导入（`ExportHtml`、`ExportPdf`、`PandocFormat`、`export_html_file`、`export_pdf_file`、`export_with_pandoc`、`pandoc_available`），将 `doc_parent_or_workspace_dir` 在 `tabs.rs` 设为 `pub(super) fn`。
2. 在 `export.rs` 中实现 `ExportPayload::from_document(doc: &Document, kind: ExportKind) -> Self`：
   - `ExportKind::Html` → `ExportPayload::Html { rope: doc.buffer.rope_snapshot(), title: doc.title().to_string() }`；
   - `ExportKind::Pandoc(fmt)` → `ExportPayload::Pandoc { fmt, rope: doc.buffer.rope_snapshot() }`；
   - `ExportKind::Pdf` → `ExportPayload::Pdf(Box::new(doc.clone()))`。
3. 后台 `run_blocking_io` 闭包内：HTML 与 Pandoc 将 `rope.to_string()` 传入 `export_html_file(&dest_bg, &title, &md, &theme)` / `export_with_pandoc(&md, fmt, &dest_bg)`；PDF 传入 `export_pdf_file(&dest_bg, &doc, &theme)`；完整保留原有 `allow_action_closing_non_confirm_modal(cx)` 守卫、`pandoc_available()` 前置检查、文件对话框标题/后缀/过滤器与 Toast 文案。

- [ ] **Step 3: 验证行数、格式、Clippy 与全量测试（GREEN）**

Run:
```bash
wc -l crates/zeroview-app/src/app_state/tabs.rs crates/zeroview-app/src/app_state/export.rs \
  && cargo fmt --all -- --check \
  && cargo clippy --workspace --all-targets -- -D warnings \
  && cargo test -p zeroview-app -- export_payload_snapshots_lightweight_rope \
  && cargo test --workspace
```
Expected: `tabs.rs` ≤ 1,400 行、`export.rs` ≤ 250 行；全工作区 **307 passed, 0 failed, 2 ignored**；`fmt` 与 `clippy -D warnings` 均退出码 `0`。

- [ ] **Step 4: 提交**

```bash
git add crates/zeroview-app/src/app_state/mod.rs crates/zeroview-app/src/app_state/tabs.rs crates/zeroview-app/src/app_state/export.rs
git commit -m "refactor(app): 抽离 app_state/export.rs 轻量化导出载荷并为 tabs.rs 减压"
```

---

### Task 3: 迁移 `html_render.rs` → `html_render/mod.rs`，抽离 `inline_markup.rs`、`media_table.rs` 与 `badges.rs`

**Files:**
- Rename / Split: `crates/zeroview-app/src/html_render.rs` → `crates/zeroview-app/src/html_render/mod.rs`
- Create: `crates/zeroview-app/src/html_render/inline_markup.rs`
- Create: `crates/zeroview-app/src/html_render/media_table.rs`
- Create: `crates/zeroview-app/src/html_render/badges.rs`

**Interfaces:**
- Consumes: `zeroview-core`（`HtmlAlign`、`HtmlNode`、`parse_html_nodes` 等）、`zeroview-theme`、`zeroview-export`、`gpui`、`crate::fonts`、`crate::image_fast`、`crate::remote_image`、`crate::theme_ext`
- Produces:
  - `html_render/mod.rs` 门面重导出（100% 保持既有 `crate::html_render::*` 导出路径：`LinkClickHandler`、`HtmlRenderer`、`render_inline_markup_text`、`split_table_cell_br_lines`、`ImgStyleHints`、`parse_img_style_hints`、`compute_html_img_display_size`、`ShieldsBadgeFallback`、`parse_shields_badge_fallback`、`render_shields_badge_pill`），补齐 `NotifyHandler` 类型别名并删除零调用死方法 `HtmlRenderer::render_block`
  - `html_render/inline_markup.rs`（≤ 450 行）
  - `html_render/media_table.rs`（≤ 850 行）
  - `html_render/badges.rs`（≤ 600 行，含三平台 `#[cfg]` `open_path_with_default`）

- [ ] **Step 1: 迁移 `html_render.rs` → `html_render/mod.rs`，删除死代码并补充 `NotifyHandler` 别名**

```bash
mkdir -p crates/zeroview-app/src/html_render
git mv crates/zeroview-app/src/html_render.rs crates/zeroview-app/src/html_render/mod.rs
```
在 `html_render/mod.rs` 中：
1. 删除零调用的 `HtmlRenderer::render_block` 及其 `#[allow(dead_code, clippy::too_many_arguments)]` 属性；
2. 定义 `type NotifyHandler = std::rc::Rc<dyn Fn(&mut App) + 'static>;` 替换 `HtmlRenderer::on_notify` 字段与 `render_block_nodes` 局部变量中的裸类型。

- [ ] **Step 2: 抽离 `inline_markup.rs`、`media_table.rs` 与 `badges.rs`**

1. **`html_render/inline_markup.rs`**：迁入 `match_br_tag`、`find_closing_code_span`、`split_table_cell_br_lines`、`build_inline_markup_runs`、`render_single_inline_markup_line`、`render_inline_markup_text`（及仅其使用的内部辅助类型/函数）。
2. **`html_render/media_table.rs`**：迁入 `impl HtmlRenderer<'_>` 中的图片与表格渲染方法（`render_img_element`、`render_img_loading_card`、`render_remote_img_error_card`、`render_local_image`、`render_html_table`、`collect_rows`、`html_nodes_char_len`）以及图片尺寸/样式纯函数（`DimHint`、`ImgStyleHints`、`strip_css_important`、`parse_dim_hint`、`parse_zoom_hint`、`resolve_dim_hint`、`parse_img_style_hints`、`clamp_html_img_render_size`、`compute_html_img_display_size`、`cell_is_caption`、`style_dim_hint`、`normalize_html_whitespace`）。
3. **`html_render/badges.rs`**：迁入 `BadgeLink`、`looks_like_markdown_block_or_badge`、`parse_atx_heading`、`is_hr_line`、`parse_list_line`、`parse_badge_links_line`、`find_matching_bracket`、`find_matching_paren`、`ShieldsBadgeFallback`、`parse_shields_badge_fallback`、`render_shields_badge_pill`、`is_shields_io_url`、`parse_shields_*`、`extract_shields_dynamic_label`、`split_shields_segments`、`decode_shields_text`、`percent_decode_simple`、`badge_value_text_color`、`open_badge_target`、`open_path_with_default`（务必逐行核对 `#[cfg(target_os = "macos")]`、`#[cfg(target_os = "windows")]` 与 Linux 分支导入与无死代码！）。
4. 在 `html_render/mod.rs` 挂载 `mod badges; mod inline_markup; mod media_table;` 并做好 `pub use` / `pub(crate) use` 重导出，保证 `editor_view/` 与 `html_render/mod.rs` 内既有单测无需更改外部调用签名。

- [ ] **Step 3: 验证行数、单向依赖、格式、Clippy 与全量测试**

Run:
```bash
wc -l crates/zeroview-app/src/html_render/inline_markup.rs crates/zeroview-app/src/html_render/media_table.rs crates/zeroview-app/src/html_render/badges.rs \
  && ! grep -rn "crate::app_state\|crate::panels\|crate::sidebar\|crate::editor_view" crates/zeroview-app/src/html_render/ \
  && cargo fmt --all -- --check \
  && cargo clippy --workspace --all-targets -- -D warnings \
  && cargo test --workspace
```
Expected: 三文件分别 ≤ 450 / ≤ 850 / ≤ 600 行；单向依赖 0 命中；格式、Clippy 与 307 项测试全部通过。

- [ ] **Step 4: 提交**

```bash
git add crates/zeroview-app/src/html_render
git commit -m "refactor(html): 拆出 html_render/{inline_markup,media_table,badges} 并清理死代码"
```

---

### Task 4: 抽离 `html_render/{rich_inline,blocks,tests}.rs` 并收敛 `html_render/mod.rs`

**Files:**
- Create: `crates/zeroview-app/src/html_render/rich_inline.rs`
- Create: `crates/zeroview-app/src/html_render/blocks.rs`
- Create: `crates/zeroview-app/src/html_render/tests.rs`
- Modify: `crates/zeroview-app/src/html_render/mod.rs`

**Interfaces:**
- Consumes: Task 3 的 `html_render/{mod,inline_markup,media_table,badges}.rs`
- Produces:
  - `html_render/rich_inline.rs`（≤ 1,050 行）：`flush_inline`、`flush_rich_inline`、`ScriptKind`、`InlineStyleState`、`RichInlineItem`、`trim_rich_row_whitespace`、`nodes_need_rich_inline_flow`、`inspect_standalone_img`、`append_styled_html_text`、`trim_text_segment_edges`、`is_rendered_as_block`
  - `html_render/blocks.rs`（≤ 1,100 行）：`render_children`、`push_text_with_markdown`、`render_code_card`、`render_markdown_heading`、`render_badge_row`、`render_block_node`
  - `html_render/tests.rs`：既有 6 项单元测试
  - 收敛后的 `html_render/mod.rs`（≤ 300 行）

- [ ] **Step 1: 迁出 `rich_inline.rs`、`blocks.rs` 与 `tests.rs`，收敛 `html_render/mod.rs`**

1. 将富行内混排状态机与纯辅助迁入 `crates/zeroview-app/src/html_render/rich_inline.rs`。
2. 将 `impl HtmlRenderer<'_>` 块级与卡片渲染方法迁入 `crates/zeroview-app/src/html_render/blocks.rs`。
3. 将 `#[cfg(test)] mod tests` 全部 6 项单测迁入 `crates/zeroview-app/src/html_render/tests.rs`，并在 `html_render/mod.rs` 末尾以 `#[cfg(test)] mod tests;` 挂载。
4. 审视并收敛 `crates/zeroview-app/src/html_render/mod.rs` 至 ≤ 300 行（仅保留模块挂载、对外重导出、类型别名、`HtmlRenderer<'a>` 定义、`render_block_nodes` 与 `next_id`/`italic_of` 基础方法，清理全部冗余导入）。

- [ ] **Step 2: 验证 `html_render/` 全目录行数、单向依赖、格式、Clippy 与全量测试**

Run:
```bash
wc -l crates/zeroview-app/src/html_render/*.rs | sort -n \
  && ! grep -rn "crate::app_state\|crate::panels\|crate::sidebar\|crate::editor_view" crates/zeroview-app/src/html_render/ \
  && cargo fmt --all -- --check \
  && cargo clippy --workspace --all-targets -- -D warnings \
  && cargo test --workspace
```
Expected: `html_render/mod.rs` ≤ 300 行，所有生产文件均 ≤ 1,500 行（各达目标上限）；单向依赖 0 命中；格式、Clippy 与 307 项测试全部通过。

- [ ] **Step 3: 提交**

```bash
git add crates/zeroview-app/src/html_render
git commit -m "refactor(html): 完成 html_render/{rich_inline,blocks,tests} 拆分并收敛 mod.rs"
```

---

### Task 5: 将 `sidebar.rs` 拆分为 `sidebar/{mod,files,outline,search,tests}.rs`

**Files:**
- Rename / Split: `crates/zeroview-app/src/sidebar.rs` → `crates/zeroview-app/src/sidebar/mod.rs`
- Create: `crates/zeroview-app/src/sidebar/files.rs`
- Create: `crates/zeroview-app/src/sidebar/outline.rs`
- Create: `crates/zeroview-app/src/sidebar/search.rs`
- Create: `crates/zeroview-app/src/sidebar/tests.rs`

**Interfaces:**
- Consumes: `crate::app_state::*`（阶段二子状态路径）、`crate::panels::build_highlighted_styled_text`、`crate::icons::*`、`crate::theme_ext::*`
- Produces:
  - `sidebar/mod.rs`（≤ 350 行）：对外门面重导出（100% 兼容 `app_state/` 既有 `crate::sidebar::*` 全部符号）、`render_sidebar` 顶层外壳与 `sidebar_toolbar_btn`/`sidebar_flag_btn`
  - `sidebar/files.rs`（≤ 1,000 行）：`render_sidebar_files_tab`、`SidebarFileRow`、`DragEntryPreview`、`tree_row_action_btn`、`render_sidebar_inline_row`
  - `sidebar/outline.rs`（≤ 1,150 行）：全部大纲常量/结构体/拖拽几何纯函数与 `render_outline_row` / `render_sidebar_outline_tab`
  - `sidebar/search.rs`（≤ 550 行）：`GlobalSearchRow`、`flatten_global_search_rows`、`char_indices_for_byte_range`、`format_global_search_status`、`split_rel_path_name_and_dir` 与 `render_sidebar_search_tab`
  - `sidebar/tests.rs`：既有全部侧边栏单元测试

- [ ] **Step 1: 迁移 `sidebar.rs` → `sidebar/mod.rs` 并拆出 4 个子模块**

```bash
mkdir -p crates/zeroview-app/src/sidebar
git mv crates/zeroview-app/src/sidebar.rs crates/zeroview-app/src/sidebar/mod.rs
```
1. 将 `render_sidebar` 内部的 `SidebarTab::Files => { ... }` 分支对称抽离为 `fn render_sidebar_files_tab(&self, cx: &Context<Self>) -> AnyElement`，连同 `SidebarFileRow`、`DragEntryPreview`、`tree_row_action_btn`、`render_sidebar_inline_row` 迁入 `crates/zeroview-app/src/sidebar/files.rs`。
2. 将全部大纲常量/类型/拖拽几何纯函数、`OutlineRowDragState`、`build_outline_grip_dots`、`render_outline_drag_gap_slot`、`render_outline_row`、`render_sidebar_outline_tab` 迁入 `crates/zeroview-app/src/sidebar/outline.rs`。
3. 将 `GlobalSearchRow`、`flatten_global_search_rows`、`char_indices_for_byte_range`、`format_global_search_status`、`split_rel_path_name_and_dir` 与 `render_sidebar_search_tab` 迁入 `crates/zeroview-app/src/sidebar/search.rs`。
4. 将 `#[cfg(test)] mod tests` 全部测试迁入 `crates/zeroview-app/src/sidebar/tests.rs`，在 `sidebar/mod.rs` 末尾以 `#[cfg(test)] mod tests;` 挂载。
5. 在 `sidebar/mod.rs` 中保留全部 `pub(crate) use outline::{...};` 与 `pub(crate) use search::{...};` 重导出，收敛 `sidebar/mod.rs` 至 ≤ 350 行并清理冗余导入（零改动 `app_state/`）。

- [ ] **Step 2: 验证 `sidebar/` 全目录行数、格式、Clippy 与全量测试**

Run:
```bash
wc -l crates/zeroview-app/src/sidebar/*.rs | sort -n \
  && cargo fmt --all -- --check \
  && cargo clippy --workspace --all-targets -- -D warnings \
  && cargo test --workspace
```
Expected: `sidebar/mod.rs` ≤ 350 行，`files.rs` ≤ 1,000 行，`outline.rs` ≤ 1,150 行，`search.rs` ≤ 550 行；格式、Clippy 与 307 项测试全部通过。

- [ ] **Step 3: 提交**

```bash
git add crates/zeroview-app/src/sidebar
git commit -m "refactor(sidebar): 拆分为 files/outline/search/tests 目录模块并收敛 mod.rs"
```

---

### Task 6: 全面重写 `ARCHITECTURE.md` 并执行阶段三全仓终态验收

**Files:**
- Modify: `ARCHITECTURE.md`

**Interfaces:**
- Consumes: 阶段一至三全部已落地代码结构与实测指标（`editor_view/`、`app_state/`、`panels/`、`sidebar/`、`html_render/`、`fonts.rs`、`zeroview-core/tests/core_integration.rs`、`scripts/version.{sh,ps1}`、`.github/workflows/ci.yml`）
- Produces: 与代码 100% 一致的中文 [ARCHITECTURE.md](file:///Volumes/nick-disk/projects/tools/ZeroView_2/ARCHITECTURE.md)

- [ ] **Step 1: 按设计规格第 5 节全面重写 `ARCHITECTURE.md`**

全部使用中文编写，覆盖 6 个章节（须对照工作区真实文件逐项核验，杜绝与源码不一致的过时描述）：
1. **核心设计原则**（纯 Rust + GPUI 零 WebView、`ropey::Rope` 单一真源、内核与 UI 严格解耦、双 `Entity` 根 + 域子状态 + 无头 `*Core` 状态机）；
2. **Workspace 5-Crate 分层与单向依赖图**（标准 Mermaid `flowchart TD` 展示 5 crate 及 `zeroview-app` 内部目录模块的依赖边界与单向红线）；
3. **核心目录架构地图**（完整列出 `zeroview-core` 模块及 `tests/core_integration.rs` 5 域分层，完整列出 `zeroview-app` 下 `editor_view/`、`app_state/`、`panels/`、`sidebar/`、`html_render/`、`fonts.rs`、`io_pool.rs` 等真实模块与职责）；
4. **关键运行时机制与工程不变量**（即时渲染与大文件两阶段只读加载、`ActiveModal` 互斥 + 单一 `PendingFocusTarget` + `ModalActionGuard` + 10 级 `decide_escape_action`、`frame_pending` 单飞防重入、`CancelToken` + `generation` 异步防过期、macOS 主线程限制下的无头单元测试分层与三平台 CI `fmt` / `clippy -D warnings` / `cargo test --workspace` 门禁）；
5. **当前功能矩阵**（按真实代码核对，修正旧文档误标为“未实现”的全局搜索、偏好设置弹窗、HTML 智能粘贴、LaTeX 公式、大纲/块拖拽重排等，补齐版本管理脚本 `scripts/version.{sh,ps1}` 与 CLI `--version`）；
6. **已落地的演进扩展锚点**（明确指向 `app_state/tabs.rs` 4 文档生命周期钩子 → Hot Exit、`app_state/search.rs` + `GlobalSearchState` → 跨文件批量替换、`app_state/export.rs` + `zeroview-export` → 扩展导出格式）。

- [ ] **Step 2: 执行阶段三全仓验收门禁**

Run:
```bash
wc -l crates/zeroview-core/src/lib.rs
wc -l crates/zeroview-app/src/app_state/*.rs | sort -n
wc -l crates/zeroview-app/src/panels/*.rs | sort -n
wc -l crates/zeroview-app/src/html_render/*.rs | sort -n
wc -l crates/zeroview-app/src/sidebar/*.rs | sort -n
! grep -rn "ZeroViewApp\|crate::panels\|crate::sidebar" crates/zeroview-app/src/editor_view/
! grep -rn "crate::app_state\|crate::panels\|crate::sidebar\|crate::editor_view" crates/zeroview-app/src/html_render/
cargo fmt --all -- --check \
  && cargo clippy --workspace --all-targets -- -D warnings \
  && cargo test --workspace \
  && bash scripts/version.sh check
```
Expected:
- `crates/zeroview-core/src/lib.rs` < 150 行；
- `app_state/`、`panels/`、`html_render/`、`sidebar/` 全部生产文件严格 ≤ 1,500 行（且 `app_state/mod.rs` ≤ 1,000、`app_state/tabs.rs` ≤ 1,400、`app_state/export.rs` ≤ 250、`panels/mod.rs` ≤ 700、`html_render/mod.rs` ≤ 300、`sidebar/mod.rs` ≤ 350）；
- 两条单向依赖扫描均 0 命中；
- `cargo fmt`、`cargo clippy -D warnings`、`cargo test --workspace`（307 passed, 0 failed, 2 ignored，含 `core_integration` 74/74）、`bash scripts/version.sh check` 全部退出码 `0`。

- [ ] **Step 3: 提交**

```bash
git add ARCHITECTURE.md
git commit -m "docs(arch): 重写 ARCHITECTURE.md 同步三阶段终态模块化架构与扩展锚点"
```
