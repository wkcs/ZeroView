# ZeroView 架构打底（阶段二：应用壳层与浮层 UI 解耦）实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在零行为回归前提下，将 `ZeroViewApp` 80+ 个平铺字段收敛为 6 个内聚域子状态（含无头可测的 `*Core` 状态机），以 `ActiveModal` 枚举实现编译期模态互斥、以单一 `PendingFocusTarget` 统一焦点仲裁、以纯函数 `decide_escape_action` 锁定 10 级 Esc 优先级，将 `app_state.rs`（6,803 行）与 `panels.rs`（6,144 行）分别拆分为生产文件均 ≤ 1,500 行的 `app_state/` 与 `panels/` 目录模块，并在 `app_state/tabs.rs` 收口 4 个文档生命周期单点钩子。

**Architecture:** 延续阶段一验证成功的“单 GPUI `Entity` 根 + 域子状态 + 无头纯函数状态机 + 由底向上模块拆解”模式；保持 `ZeroViewApp` 为窗口级单一 `Entity` 根与现有 5-crate 工作区不变；先建立 `app_state/state.rs`（TDD 锁定 `OverlayCore`、`ActiveModal`、`PendingFocusTarget`、`decide_escape_action`、`FindBarCore`、`QuickOpenCore`、`GlobalSearchCore`、`OutlineDragState` 契约）并完成全仓路径适配，随后分 5 个原子任务依次拆解 `app_state/` 与 `panels/`，每步保持全仓 `fmt`、`clippy -D warnings` 与全量 `cargo test --workspace` 全绿。

**Tech Stack:** Rust Edition 2024（workspace: `zeroview-core`、`zeroview-theme`、`zeroview-workspace`、`zeroview-export`、`zeroview-app`）、GPUI `0.2.2`、零新增第三方 crate。

## Global Constraints

- 所有对话、文档、代码注释及 commit 信息均使用中文。
- 零新增第三方 crate 依赖；保持 `gpui = "0.2.2"` 不变；保持 5-crate 工作区结构不变。
- 保持 `ZeroViewApp` 为单一 GPUI `Entity` 根，不将浮层/面板拆为多 GPUI `Entity`。
- 不在阶段二拆分 `sidebar.rs`（3,189 行）与 `html_render.rs`（4,159 行）本体（仅同步更新 `sidebar.rs` 访问 `ZeroViewApp` 子状态的字段路径）；不实现 Hot Exit 磁盘读写或跨文件替换 UI。
- `app_state/` 与 `panels/` 下所有生产代码文件（不含独立 `tests.rs`）均须严格 ≤ 1,500 行（且 `app_state/mod.rs` ≤ 1,000 行、`panels/mod.rs` ≤ 700 行）。
- 单向依赖铁律保持不变：`editor_view/` 严禁引用 `ZeroViewApp`、`panels`、`sidebar`。
- 禁止新增 `#![allow(clippy::...)]` 或随意局部 `#[allow]`；保持 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`bash scripts/version.sh check` 全部退出码 `0`。
- `OutlineDragState::clear_active()` 绝不清零在途 `frame_pending`（与阶段一 `BlockDragState::clear_all()` 同理，防止 `on_next_frame` 并发动画帧重入）。
- 严格遵循 TDD（所有新增 `*Core` 状态机、互斥与 Esc 裁决先写失败测试 → 验证 RED → 实现 → 验证 GREEN → 提交）。
- 参考设计规格：[docs/superpowers/specs/2026-12-08-architecture-foundation-phase2-design.md](file:///Volumes/nick-disk/projects/tools/ZeroView_2/docs/superpowers/specs/2026-12-08-architecture-foundation-phase2-design.md)。

---

## 文件职责映射

- Replace: `crates/zeroview-app/src/app_state.rs` → 目录模块 `crates/zeroview-app/src/app_state/`：
  - Create: `crates/zeroview-app/src/app_state/mod.rs` — 模块挂载、重导出、`ZeroViewApp` 核心定义、`new()` 初始化装配、`Focusable` / `Render` 顶层窗口布局、Toast/Tooltip 与防抖配置保存（≤ 1,000 行）。
  - Create: `crates/zeroview-app/src/app_state/state.rs` — 6 个域子状态及无头 `*Core`（`WorkspaceSyncState`、`FindBarState`/`FindBarCore`、`QuickOpenState`/`QuickOpenCore`、`GlobalSearchState`/`GlobalSearchCore`、`SidebarUiState`/`OutlineDragState`、`OverlayState`/`OverlayCore`）、`ActiveModal`、`PendingFocusTarget`、`EscapeContext`/`ModalEscapeKind`/`EscapeAction`/`decide_escape_action` 及契约单测（≤ 800 行）。
  - Create: `crates/zeroview-app/src/app_state/outline_drag.rs` — 侧边栏折叠动画/宽度拖拽、大纲拖动状态机、边缘自动滚动、幽灵浮层渲染与窗口级鼠标移动/松手路由（≤ 1,000 行）。
  - Create: `crates/zeroview-app/src/app_state/search.rs` — 文档内查找/替换、工作区全局搜索与跨文件跳转、Quick Open 后台扫描与模糊筛选（≤ 1,200 行）。
  - Create: `crates/zeroview-app/src/app_state/workspace_sync.rs` — 文件监听三通道事件循环、自适应刷新/同步、目录树增删改移、回收站删除、文件管理器定位（≤ 1,300 行）。
  - Create: `crates/zeroview-app/src/app_state/tabs.rs` — 标签页创建/两阶段异步加载/切换/关闭、批量保存与退出流程、磁盘强制重载、HTML/PDF/Pandoc 导出与 4 个文档生命周期扩展钩子（≤ 1,500 行）。
  - Create: `crates/zeroview-app/src/app_state/overlays.rs` — `open_modal`/`close_modal`/`set_active_popover`/`dismiss_active_popover` 统一网关、主题/字体/偏好修改、代码语言与标题级别选择器应用、全局 Action 处理与 `on_escape` 执行（≤ 1,300 行）。
  - Create: `crates/zeroview-app/src/app_state/tests.rs` — `app_state` 既有单元测试集（独立测试文件）。
- Replace: `crates/zeroview-app/src/panels.rs` → 目录模块 `crates/zeroview-app/src/panels/`：
  - Create: `crates/zeroview-app/src/panels/mod.rs` — 模块挂载与重导出、公共基础组件（`MenuEntrySpec`、`render_menu_entry`、`popup_menu_box`、`menu_sep`、`editor_menu_entry*`、`menu_entry_disabled`、`status_pill`、`icon_btn`、`small_btn`、`flag_btn`）、顶层 `render_popovers_and_modals` 分发与 `render_toast`（≤ 700 行）。
  - Create: `crates/zeroview-app/src/panels/find_bar.rs` — 查找/替换浮条（`render_find_bar`）与高亮切片辅助（≤ 400 行）。
  - Create: `crates/zeroview-app/src/panels/chrome.rs` — 标题栏、标签栏、空状态页、状态栏与外部冲突横幅（≤ 1,200 行）。
  - Create: `crates/zeroview-app/src/panels/top_menu.rs` — 非 macOS 顶栏下拉菜单（`render_top_menu_popover`）（≤ 1,100 行）。
  - Create: `crates/zeroview-app/src/panels/context_menus.rs` — 编辑器动态右键菜单（含 `EditorContextMenuSections`）、标签页右键菜单、文件树右键菜单（≤ 1,100 行）。
  - Create: `crates/zeroview-app/src/panels/pickers.rs` — 代码语言下拉选择器（含 `CodeLangPickerItem`）、标题级别选择器、Quick Open 弹窗与字体选择器（≤ 1,200 行）。
  - Create: `crates/zeroview-app/src/panels/modals.rs` — 偏好设置弹窗（含 `pref_*` 控件）、关于弹窗、删除/重载/关闭三类确认弹窗（≤ 1,350 行）。
  - Create: `crates/zeroview-app/src/panels/tests.rs` — `panels` 既有单元测试集（独立测试文件）。
- Modify: `crates/zeroview-app/src/sidebar.rs` — 仅同步适配 `ZeroViewApp` 6 个域子状态字段路径，不拆文件本体。

---

### Task 1: 建立 `app_state/` 骨架与 `state.rs`（6 域子状态 + `ActiveModal` + 单一焦点 + 纯函数 Esc 裁决）

**Files:**
- Rename / Split: `crates/zeroview-app/src/app_state.rs` → `crates/zeroview-app/src/app_state/mod.rs`
- Create: `crates/zeroview-app/src/app_state/state.rs`
- Modify: `crates/zeroview-app/src/panels.rs`（适配新子状态路径与 `ActiveModal` / `open_modal` / `close_modal` / `request_focus`）
- Modify: `crates/zeroview-app/src/sidebar.rs`（适配 `self.workspace.tree` / `self.global_search.*` / `self.sidebar.*` 路径）

**Interfaces:**
- Consumes: 阶段一完成的 `crate::editor_view`（含 `DocumentChangeMeta`、`MarkdownEditor` 受控 API）
- Produces:
  - `app_state::state` 中 6 个域子状态及其无头 `*Core`：
    - `WorkspaceSyncState`（含 `cancel_staged_load`、`clear_doc_tracking`）
    - `FindBarState` + `FindBarCore`（含 `close`、`bump_generation`、`clear_matches`）
    - `QuickOpenState` + `QuickOpenCore`（含 `cancel_scan`、`reset_index`）
    - `GlobalSearchState` + `GlobalSearchCore`（含 `cancel_search`、`begin_search`、`clear_pending_jump_for_doc`）
    - `SidebarUiState` + `OutlineDragState`（含 `clear_active`，**保留**在途 `frame_pending`）
    - `OverlayState` + `OverlayCore`（含 `has_active`、`open_modal`、`close_modal`、`font_picker`、`set_font_picker`、`request_focus`、`take_pending_focus`、`clear_focus_if`、`modal_escape_kind`、`is_preferences_open`、`is_quick_open`、`is_about_open`、`is_close_confirm_open`、`reload_confirm`、`delete_confirm`、`close_confirm`）
  - `pub enum ActiveModal { ReloadConfirm(ReloadConfirm), CloseConfirm(CloseConfirm), DeleteConfirm(DeleteConfirm), About, Preferences { font_picker: Option<FontPickTarget> }, QuickOpen }`
  - `pub(crate) enum PendingFocusTarget { Editor, Find, Replace, CodeLangPicker, HeadingLevelPicker }`
  - `pub(crate) fn decide_escape_action(ctx: EscapeContext) -> EscapeAction`
  - `ZeroViewApp` 统一浮层与焦点网关：`open_modal`、`close_modal`、`request_focus`、`set_active_popover`、`dismiss_active_popover`

- [ ] **Step 1: 先编写无头 `*Core` 状态机、互斥模态、单一焦点与 10 级 Esc 优先级测试（RED）**

在 `crates/zeroview-app/src/app_state/state.rs` 的 `#[cfg(test)] mod tests` 中写入以下 5 项测试：

```rust
#[test]
fn overlay_core_enforces_modal_mutual_exclusion_and_clears_popover_and_font_picker() {
    let mut core = OverlayCore::default();
    assert!(!core.has_active());

    core.popover = Some(ActivePopover::WordCount);
    assert!(core.has_active());

    let prev = core.open_modal(ActiveModal::Preferences {
        font_picker: Some(FontPickTarget::Body),
    });
    assert!(prev.is_none());
    assert!(core.popover.is_none(), "打开模态框时必须清空顶层 popover");
    assert_eq!(core.font_picker(), Some(FontPickTarget::Body));
    assert_eq!(
        core.modal_escape_kind(),
        Some(ModalEscapeKind::PreferencesWithFontPicker)
    );

    // 打开另一个模态框时必须互斥替换前一个模态，并自动销毁旧偏好设置中的 font_picker。
    let prev2 = core.open_modal(ActiveModal::About);
    assert!(matches!(prev2, Some(ActiveModal::Preferences { .. })));
    assert!(core.is_about_open());
    assert!(!core.is_preferences_open());
    assert_eq!(core.font_picker(), None);
    assert_eq!(core.modal_escape_kind(), Some(ModalEscapeKind::OtherModal));

    let closed = core.close_modal();
    assert!(matches!(closed, Some(ActiveModal::About)));
    assert!(!core.has_active());
}

#[test]
fn overlay_core_pending_focus_is_single_target_and_clears_selectively() {
    let mut core = OverlayCore::default();
    core.request_focus(PendingFocusTarget::Editor);
    core.request_focus(PendingFocusTarget::Find);
    assert_eq!(core.pending_focus, Some(PendingFocusTarget::Find));

    core.clear_focus_if(PendingFocusTarget::Replace);
    assert_eq!(core.pending_focus, Some(PendingFocusTarget::Find));

    core.clear_focus_if(PendingFocusTarget::Find);
    assert_eq!(core.pending_focus, None);

    core.request_focus(PendingFocusTarget::CodeLangPicker);
    assert_eq!(
        core.take_pending_focus(),
        Some(PendingFocusTarget::CodeLangPicker)
    );
    assert_eq!(core.take_pending_focus(), None);
}

#[test]
fn decide_escape_action_follows_strict_ten_level_priority() {
    let all = EscapeContext {
        has_outline_drag: true,
        has_editor_block_drag: true,
        modal_kind: Some(ModalEscapeKind::PreferencesWithFontPicker),
        has_popover: true,
        has_sidebar_inline_edit: true,
        find_bar_visible: true,
        sidebar_input_focused: true,
    };
    assert_eq!(decide_escape_action(all), EscapeAction::CancelOutlineDrag);
    assert_eq!(
        decide_escape_action(EscapeContext {
            has_outline_drag: false,
            ..all
        }),
        EscapeAction::CancelEditorBlockDrag
    );
    assert_eq!(
        decide_escape_action(EscapeContext {
            has_outline_drag: false,
            has_editor_block_drag: false,
            ..all
        }),
        EscapeAction::CloseFontPicker
    );
    assert_eq!(
        decide_escape_action(EscapeContext {
            has_outline_drag: false,
            has_editor_block_drag: false,
            modal_kind: Some(ModalEscapeKind::QuickOpen),
            ..all
        }),
        EscapeAction::CloseQuickOpen
    );
    assert_eq!(
        decide_escape_action(EscapeContext {
            has_outline_drag: false,
            has_editor_block_drag: false,
            modal_kind: Some(ModalEscapeKind::OtherModal),
            ..all
        }),
        EscapeAction::CloseModal
    );
    assert_eq!(
        decide_escape_action(EscapeContext {
            has_outline_drag: false,
            has_editor_block_drag: false,
            modal_kind: None,
            ..all
        }),
        EscapeAction::DismissPopover
    );
    assert_eq!(
        decide_escape_action(EscapeContext {
            has_outline_drag: false,
            has_editor_block_drag: false,
            modal_kind: None,
            has_popover: false,
            ..all
        }),
        EscapeAction::CancelSidebarInlineEdit
    );
    assert_eq!(
        decide_escape_action(EscapeContext {
            has_outline_drag: false,
            has_editor_block_drag: false,
            modal_kind: None,
            has_popover: false,
            has_sidebar_inline_edit: false,
            ..all
        }),
        EscapeAction::CloseFindBar
    );
    assert_eq!(
        decide_escape_action(EscapeContext {
            has_outline_drag: false,
            has_editor_block_drag: false,
            modal_kind: None,
            has_popover: false,
            has_sidebar_inline_edit: false,
            find_bar_visible: false,
            ..all
        }),
        EscapeAction::FocusEditorFromSidebarInput
    );
    assert_eq!(
        decide_escape_action(EscapeContext::default()),
        EscapeAction::ClearEditorActiveModes
    );
}

#[test]
fn search_and_quick_open_cores_cancel_tokens_and_reset_cleanly() {
    let mut qo = QuickOpenCore::default();
    let tok = CancelToken::new();
    qo.indexing = true;
    qo.cancel = Some(tok.clone());
    let prev_gen = qo.generation;
    qo.cancel_scan();
    assert!(tok.is_cancelled());
    assert!(!qo.indexing);
    assert!(qo.cancel.is_none());
    assert!(qo.generation > prev_gen);

    let mut gs = GlobalSearchCore::default();
    let (gen1, tok1) = gs.begin_search();
    assert!(gs.in_flight);
    let (gen2, tok2) = gs.begin_search();
    assert!(tok1.is_cancelled(), "发起新一轮搜索必须中止旧令牌");
    assert!(!tok2.is_cancelled());
    assert!(gen2 > gen1);
    gs.cancel_search();
    assert!(tok2.is_cancelled());
    assert!(!gs.in_flight);

    let mut fb = FindBarCore::default();
    fb.visible = true;
    fb.error = Some("bad regex".to_string());
    fb.suppress_refresh_change = Some(DocumentChangeMeta {
        doc_id: 1,
        edit_revision: 2,
        dirty: true,
    });
    fb.close();
    assert!(!fb.visible);
    assert!(fb.error.is_none());
    assert!(fb.suppress_refresh_change.is_none());
}

#[test]
fn outline_drag_state_clear_active_preserves_in_flight_frame_pending() {
    let mut od = OutlineDragState {
        frame_pending: true,
        suppress_click: true,
        ..Default::default()
    };
    od.clear_active();
    assert!(
        od.frame_pending,
        "frame_pending 必须由 schedule_outline_drag_frames 独占管理，防止并发帧重入"
    );
    assert!(!od.suppress_click);
    assert!(od.drag.is_none());
    assert!(od.settle.is_none());
}
```

- [ ] **Step 2: 迁移 `app_state.rs` → `app_state/mod.rs` 并运行新单测确认 RED**

```bash
mkdir -p crates/zeroview-app/src/app_state
git mv crates/zeroview-app/src/app_state.rs crates/zeroview-app/src/app_state/mod.rs
```
在 `app_state/mod.rs` 挂载 `pub(crate) mod state;` 并写入仅含上述测试的 `state.rs`，运行 `cargo test -p zeroview-app -- overlay_core_enforces_modal_mutual_exclusion` 确认编译失败（RED）。

- [ ] **Step 3: 完整实现 `app_state/state.rs`，收拢 `ZeroViewApp` 6 个域子状态，并同步适配 `panels.rs` 与 `sidebar.rs`**

1. 在 `crates/zeroview-app/src/app_state/state.rs` 定义并导出：
   - 既有公共枚举/结构体：`TopMenuKind`（`#[cfg(not(target_os = "macos"))]`）、`FontPickTarget`、`ActivePopover`、`SidebarInlineEdit`、`DeleteConfirmMode`、`DeleteConfirm`、`ReloadConfirm`、`CloseScope`、`CloseConfirm`、`SaveAfter`、`SidebarDragEntry`、`OutlineDropTarget`、`OutlineDrag`、`OutlineSettle`、`AppTooltip`、`ToastNotice`、`QuickOpenCandidate`、`PendingFocusTarget`（新增 `Editor` 变体）。
   - 新增：`ActiveModal`、`EscapeContext`、`ModalEscapeKind`、`EscapeAction`、`decide_escape_action` 及 6 个域子状态与其无头 `*Core`（`WorkspaceSyncState`、`FindBarState`/`FindBarCore`、`QuickOpenState`/`QuickOpenCore`、`GlobalSearchState`/`GlobalSearchCore`、`SidebarUiState`/`OutlineDragState`、`OverlayState`/`OverlayCore`）。
   - 为子状态结构实现清晰的字段访问或 `Deref`/`DerefMut` 到对应 `*Core`（或显式字段访问 `self.overlays.core.*` / 便捷转发方法），保证调用点简洁直观。
2. 在 `crates/zeroview-app/src/app_state/mod.rs`：
   - `pub use state::{...};` 完整保持外部既有导出路径（`ZeroViewApp`、`ActiveModal`、`ActivePopover`、`CloseConfirm`、`CloseScope`、`DeleteConfirm`、`DeleteConfirmMode`、`FontPickTarget`、`ReloadConfirm`、`SidebarDragEntry`、`SidebarInlineEdit`、`ToastNotice`、`TopMenuKind` 等）。
   - 将 `ZeroViewApp` 的 80+ 平铺字段收拢为核心字段 + `workspace` / `find` / `quick_open` / `global_search` / `sidebar` / `overlays`；彻底删除 `show_about`、`show_preferences`、`show_quick_open`、`pending_delete`、`pending_close`、`pending_reload`、`pending_focus_editor`、`font_picker` 等裸字段。
   - 新增统一网关方法 `open_modal(&mut self, modal: ActiveModal, cx: &mut Context<Self>)`、`close_modal(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>)`、`request_focus(&mut self, target: PendingFocusTarget)`，更新 `render()` 的单一焦点派发分支与 `on_escape` 调用 `decide_escape_action(...)`。
3. 同步更新 `crates/zeroview-app/src/panels.rs` 与 `crates/zeroview-app/src/sidebar.rs` 的字段路径与模态/焦点网关调用（注意检查 `#[cfg(not(target_os = "macos"))]`、`#[cfg(target_os = "windows")]` 等跨平台条件编译块无遗漏旧字段名！）。

- [ ] **Step 4: 验证格式、Clippy 与全量测试通过（GREEN）**

Run:
```bash
cargo fmt --all -- --check \
  && cargo clippy --workspace --all-targets -- -D warnings \
  && cargo test --workspace \
  && ! grep -rn "\.show_about\|\.show_preferences\|\.show_quick_open\|\.pending_delete\|\.pending_close\|\.pending_reload\|\.pending_focus_editor" crates/zeroview-app/src/
```
Expected: 全部退出码 `0`（新增 5 项单测与既有 299 项全部通过，304 passed, 2 ignored；零残留旧模态/双焦点裸字段）。

- [ ] **Step 5: 提交**

```bash
git add crates/zeroview-app/src/app_state crates/zeroview-app/src/panels.rs crates/zeroview-app/src/sidebar.rs
git commit -m "refactor(app): 抽离 app_state/state.rs 域子状态并落地互斥模态与 Esc 裁决机"
```

---

### Task 2: 从 `app_state/mod.rs` 抽离 `outline_drag.rs` 与 `search.rs`

**Files:**
- Create: `crates/zeroview-app/src/app_state/outline_drag.rs`
- Create: `crates/zeroview-app/src/app_state/search.rs`
- Modify: `crates/zeroview-app/src/app_state/mod.rs`

**Interfaces:**
- Consumes: Task 1 的 `app_state/state.rs`
- Produces:
  - `outline_drag.rs`：侧边栏宽度夹紧/动画/开关（`sidebar_width_clamped`、`current_sidebar_progress`、`set_sidebar_open`、`step_sidebar_animation`、`toggle_sidebar`）、大纲拖动状态机全链路（`cancel_outline_drag`、`begin_outline_drag`、`activate_outline_drag`、`recompute_outline_drag_target`、`current_outline_drag_autoscroll_delta`、`current_outline_ghost_y`、`schedule_outline_drag_frames`、`finish_outline_drag`、`render_outline_drag_ghost`、`should_commit_outline_drag`）及全窗口鼠标路由（`on_app_mouse_move`、`on_app_mouse_up`）
  - `search.rs`：文档内查找/替换全链路（`open_find`、`clear_find_highlights`、`apply_find_results_on_editor`、`clear_editor_find_on_error`、`refresh_find*`、`jump_find_match`、`find_next`、`find_prev`、`replace_one`、`replace_all`、`should_refresh_find_on_doc_change` 及查找锚点纯函数）、工作区全局搜索（`trigger_global_search`、`jump_to_global_search_hit`、`on_global_search`）与 Quick Open（`refresh_quick_open_candidates`、`open_quick_open`、`ensure_quick_open_index_async`、`close_quick_open`、`on_quick_open`）

- [ ] **Step 1: 迁出 `crates/zeroview-app/src/app_state/outline_drag.rs`**

将大纲拖动状态机、幽灵浮层、侧边栏动画/拖拽宽度计算与 `on_app_mouse_move` / `on_app_mouse_up` 整体迁入 `outline_drag.rs`（保留精确可见性，无逻辑改动）。

- [ ] **Step 2: 迁出 `crates/zeroview-app/src/app_state/search.rs`**

将文档内查找替换、工作区全局搜索、Quick Open 及对应纯辅助函数整体迁入 `search.rs`（在模块头注释中明确 `GlobalSearchState` + `search.rs` 为后续跨文件批量替换扩展域）。

- [ ] **Step 3: 在 `app_state/mod.rs` 挂载 `mod outline_drag; mod search;` 并清理冗余导入**

- [ ] **Step 4: 验证行数、格式、Clippy 与全量测试**

Run:
```bash
wc -l crates/zeroview-app/src/app_state/outline_drag.rs crates/zeroview-app/src/app_state/search.rs \
  && cargo fmt --all -- --check \
  && cargo clippy --workspace --all-targets -- -D warnings \
  && cargo test --workspace
```
Expected: 两文件均 ≤ 1,500 行；格式、Clippy 与全量测试全部通过。

- [ ] **Step 5: 提交**

```bash
git add crates/zeroview-app/src/app_state
git commit -m "refactor(app): 抽离 outline_drag 与 search 子模块"
```

---

### Task 3: 从 `app_state/mod.rs` 抽离 `workspace_sync.rs` 与 `tabs.rs`（含 4 个文档生命周期扩展钩子）

**Files:**
- Create: `crates/zeroview-app/src/app_state/workspace_sync.rs`
- Create: `crates/zeroview-app/src/app_state/tabs.rs`
- Modify: `crates/zeroview-app/src/app_state/mod.rs`

**Interfaces:**
- Consumes: Task 1–2 的 `state.rs`、`search.rs`、`outline_drag.rs`
- Produces:
  - `workspace_sync.rs`：文件监听三通道事件循环（`start_watcher_event_loop`、`fold_watcher_event`、`sync_watcher_targets`）、自适应后台刷新/同步（`request_workspace_refresh_async`、`toggle_workspace_dir`、`refresh_workspace_from_fs`、`background_tick`、`trigger_async_auto_save`、`set_workspace_root*`、`apply_workspace_root_probed`）、目录树操作（`move_workspace_entry`、`start_create_doc_in_dir`、`start_create_folder_in_dir`、`start_rename_entry`、`cancel_sidebar_inline_edit`、`commit_sidebar_inline_edit_with_window`、`sync_paths_after_rename`、`request_delete_entry`、`confirm_delete_entry`、`finish_delete_entry_cleanup`）、剪贴板路径复制与文件管理器定位及纯函数（自适应间隔、自动保存守卫、删除文案）
  - `tabs.rs`：标签页管理（`alloc_doc_id`、`active_editor`、`push_tab`、`new_empty_tab`、`switch_tab`、`close_tab*`、`remove_tab_at`、`request_close_tabs`、`close_other_tabs`、`close_saved_tabs`、`close_all_tabs`、`request_quit`、`should_allow_window_close`、`cancel_pending_close`、`confirm_close_save`、`confirm_close_discard`）、打开/两阶段加载（`open_path*`、`spawn_staged_full_load`、`open_builtin_readme`、`prompt_open_file`、`prompt_open_folder`）、保存/重载/导出（`save_*`、`prompt_save_as`、`run_async_save_batch`、`on_reload_from_disk`、`force_reload_tab`、`export_html_action`、`export_pdf_action`、`export_pandoc_format`）
  - 4 个统一文档生命周期单点钩子（供未来 Hot Exit 草稿快照挂载）：
    - `on_editor_document_changed(&mut self, ed: &Entity<MarkdownEditor>, meta: DocumentChangeMeta, cx: &mut Context<Self>)`
    - `on_document_saved(&mut self, doc_id: u64)`
    - `on_document_force_reloaded(&mut self, doc_id: u64)`
    - `on_tab_removed(&mut self, doc_id: u64)`

- [ ] **Step 1: 迁出 `crates/zeroview-app/src/app_state/workspace_sync.rs`**

将文件监听、自适应同步、自动保存、工作区根目录加载与目录树 CRUD/删除回收站逻辑整体迁入 `workspace_sync.rs`。

- [ ] **Step 2: 迁出 `crates/zeroview-app/src/app_state/tabs.rs` 并收口 4 个文档生命周期钩子**

将标签页、打开/两阶段加载、保存/批处理退出、磁盘重载与导出逻辑整体迁入 `tabs.rs`，并在以下 4 处统一走单点生命周期钩子（零行为变化，同时为未来 Hot Exit 预留清晰入口）：
- `push_tab` 订阅 `EditorEvent::DocumentChanged(meta)` → 调用 `this.on_editor_document_changed(&ed, meta, cx)`；
- `save_editor_tab` / `run_async_save_batch` / `save_tab_as_then` 写盘成功分支 → 调用 `this.on_document_saved(doc_id)`；
- `force_reload_tab` 成功应用磁盘快照分支 → 调用 `this.on_document_force_reloaded(doc_id)`；
- `remove_tab_at` 关闭标签页 → 调用 `self.on_tab_removed(doc_id)`（内部统一执行 `workspace.clear_doc_tracking(doc_id)` 与 `global_search.clear_pending_jump_for_doc(doc_id)`）。
（注意控制 `tabs.rs` ≤ 1,500 行；若因批量保存与导出代码合计接近 1,500 行，可将 3 个导出方法 `export_html_action`/`export_pdf_action`/`export_pandoc_format` 与另存为收拢或保持精炼，严格不超 1,500 行。）

- [ ] **Step 3: 在 `app_state/mod.rs` 挂载 `mod workspace_sync; mod tabs;` 并清理冗余导入**

- [ ] **Step 4: 验证行数、格式、Clippy 与全量测试**

Run:
```bash
wc -l crates/zeroview-app/src/app_state/workspace_sync.rs crates/zeroview-app/src/app_state/tabs.rs \
  && cargo fmt --all -- --check \
  && cargo clippy --workspace --all-targets -- -D warnings \
  && cargo test --workspace
```
Expected: 两文件均 ≤ 1,500 行；格式、Clippy 与全量测试全部通过。

- [ ] **Step 5: 提交**

```bash
git add crates/zeroview-app/src/app_state
git commit -m "refactor(app): 抽离 workspace_sync 与 tabs 模块并收口文档生命周期钩子"
```

---

### Task 4: 从 `app_state/mod.rs` 抽离 `overlays.rs` 与 `tests.rs`，收敛 `app_state/mod.rs`

**Files:**
- Create: `crates/zeroview-app/src/app_state/overlays.rs`
- Create: `crates/zeroview-app/src/app_state/tests.rs`
- Modify: `crates/zeroview-app/src/app_state/mod.rs`

**Interfaces:**
- Consumes: Task 1–3 的 `state.rs`、`outline_drag.rs`、`search.rs`、`workspace_sync.rs`、`tabs.rs`
- Produces:
  - `overlays.rs`：模态/浮层统一网关（`open_modal`、`close_modal`、`set_active_popover`、`dismiss_active_popover`、`dismiss_doc_bound_picker_if_matches`、`toggle_popover`、`open_preferences`、`open_tree_context_menu`、`open_tab_context_menu`、`has_active_overlay`、`request_focus`）、主题与字体管理（`refresh_themes_async`、`apply_theme_by_id`、`set_font_override`、`close_font_picker`、`font_override`、`theme_font_family`、`current_font_family`、`export_theme`、`sync_config_to_tabs`）、选择器应用（`apply_code_lang_picker_choice`、`apply_heading_level_picker_choice`）、全局 Action 分发（`dispatch_editor_action`、`on_*` 全部窗口/视图/格式快捷动作）与 `on_escape`
  - `tests.rs`：`app_state` 既有单元测试集（独立测试文件）
  - 瘦身完成后的 `app_state/mod.rs`（≤ 1,000 行）

- [ ] **Step 1: 迁出 `crates/zeroview-app/src/app_state/overlays.rs` 与 `crates/zeroview-app/src/app_state/tests.rs`**

将浮层/模态控制网关、主题字体配置、选择器应用、全局 Action 处理器与 `on_escape` 迁入 `overlays.rs`；将 `mod tests` 迁入 `tests.rs` 并在 `mod.rs` 末尾通过 `#[cfg(test)] mod tests;` 挂载。

- [ ] **Step 2: 审视并收敛 `app_state/mod.rs` 至 ≤ 1,000 行**

`app_state/mod.rs` 仅保留模块声明、公开重导出、`ZeroViewApp` 定义、`new()` 初始化、Toast/Tooltip/配置异步保存、`sync_native_menus`、`Focusable` 与 `Render` 顶层装配。

- [ ] **Step 3: 验证 `app_state/` 全目录行数、格式、Clippy 与全量测试**

Run:
```bash
wc -l crates/zeroview-app/src/app_state/*.rs | sort -n \
  && cargo fmt --all -- --check \
  && cargo clippy --workspace --all-targets -- -D warnings \
  && cargo test --workspace
```
Expected: `app_state/mod.rs` ≤ 1,000 行，其余 `app_state/*.rs` 生产文件全部 ≤ 1,500 行；格式、Clippy 与全量测试全部通过。

- [ ] **Step 4: 提交**

```bash
git add crates/zeroview-app/src/app_state
git commit -m "refactor(app): 完成 app_state/overlays 与 tests 拆分并收敛 mod.rs"
```

---

### Task 5: 将 `panels.rs` 迁为 `panels/mod.rs`，抽离 `find_bar.rs`、`chrome.rs` 与 `top_menu.rs`

**Files:**
- Rename / Split: `crates/zeroview-app/src/panels.rs` → `crates/zeroview-app/src/panels/mod.rs`
- Create: `crates/zeroview-app/src/panels/find_bar.rs`
- Create: `crates/zeroview-app/src/panels/chrome.rs`
- Create: `crates/zeroview-app/src/panels/top_menu.rs`

**Interfaces:**
- Consumes: Task 1–4 拆分完成的 `crate::app_state`
- Produces:
  - `panels/find_bar.rs`：`render_find_bar` 与 `find_bar_relative_insets` / 高亮切片辅助
  - `panels/chrome.rs`：`render_titlebar`、`render_tabbar`、`render_empty_state`、`render_statusbar`、`render_conflict_banner` 及标签页 tooltip / 冲突横幅可见性纯函数
  - `panels/top_menu.rs`：`#[cfg(not(target_os = "macos"))]` 顶栏下拉菜单 `render_top_menu_popover`

- [ ] **Step 1: 迁移 `panels.rs` → `panels/mod.rs` 并抽离 `find_bar.rs`、`chrome.rs`、`top_menu.rs`**

```bash
mkdir -p crates/zeroview-app/src/panels
git mv crates/zeroview-app/src/panels.rs crates/zeroview-app/src/panels/mod.rs
```
1. 迁出 `panels/find_bar.rs`（`render_find_bar` 及查找栏纯辅助函数）。
2. 迁出 `panels/chrome.rs`（标题栏、标签栏、空状态页、状态栏、外部冲突横幅及纯辅助函数）。
3. 迁出 `panels/top_menu.rs`（`#[cfg(not(target_os = "macos"))]` 的 `render_top_menu_popover`；注意保证 macOS 与非 macOS 两侧均零 `unused_imports` / `dead_code` 告警！）。
4. 在 `panels/mod.rs` 挂载子模块并保持对外 `pub(crate)` / `pub` 导出不变。

- [ ] **Step 2: 验证行数、格式、Clippy 与全量测试**

Run:
```bash
wc -l crates/zeroview-app/src/panels/find_bar.rs crates/zeroview-app/src/panels/chrome.rs crates/zeroview-app/src/panels/top_menu.rs \
  && cargo fmt --all -- --check \
  && cargo clippy --workspace --all-targets -- -D warnings \
  && cargo test --workspace
```
Expected: 三文件均 ≤ 1,500 行；格式、Clippy 与全量测试全部通过。

- [ ] **Step 3: 提交**

```bash
git add crates/zeroview-app/src/panels
git commit -m "refactor(panels): 拆出 find_bar、chrome 与 top_menu 子模块"
```

---

### Task 6: 抽离 `panels/{context_menus,pickers,modals,tests}.rs` 并执行阶段二全量验收

**Files:**
- Create: `crates/zeroview-app/src/panels/context_menus.rs`
- Create: `crates/zeroview-app/src/panels/pickers.rs`
- Create: `crates/zeroview-app/src/panels/modals.rs`
- Create: `crates/zeroview-app/src/panels/tests.rs`
- Modify: `crates/zeroview-app/src/panels/mod.rs`

**Interfaces:**
- Consumes: Task 5 的 `panels/mod.rs` 公共 UI 基元与 `crate::app_state`
- Produces:
  - `panels/context_menus.rs`：`render_editor_context_popover`、`EditorContextMenuSections`、`render_tab_context_popover`、`render_tree_context_popover`
  - `panels/pickers.rs`：`render_code_lang_picker_popover`、`CodeLangPickerItem`、`render_heading_level_picker_popover`、Quick Open 弹窗渲染、`render_font_picker` 与 `font_choice_row`、高亮切片辅助与纯函数
  - `panels/modals.rs`：偏好设置弹窗（`render_preferences_modal` 与 `pref_*` 控件）、`render_about_modal`、`render_delete_confirm_modal`、`render_reload_confirm_modal`、`render_close_confirm_modal` 及对应文案纯函数
  - `panels/tests.rs`：`panels` 既有单元测试集
  - 收敛完成后的 `panels/mod.rs`（≤ 700 行）

- [ ] **Step 1: 迁出 `context_menus.rs`、`pickers.rs`、`modals.rs` 与 `tests.rs`，收敛 `panels/mod.rs`**

1. 将三大右键菜单（编辑器动态右键菜单、标签页右键菜单、文件树右键菜单）及 `EditorContextMenuSections` 迁入 `context_menus.rs`。
2. 将代码语言选择器、标题级别选择器、Quick Open 模态渲染、字体选择器及相关纯函数（`CodeLangPickerItem`、键盘解析、模糊高亮分段等）迁入 `pickers.rs`。
3. 将偏好设置弹窗（含 `pref_font_row`/`pref_stepper`/`pref_toggle`/`pref_image_folder_row`）、关于弹窗、删除/重载/关闭三类确认弹窗及对应文案辅助迁入 `modals.rs`。
4. 将 `mod tests` 迁入 `tests.rs` 并在 `panels/mod.rs` 末尾以 `#[cfg(test)] mod tests;` 挂载。
5. 审视 `panels/mod.rs`：仅保留模块挂载与重导出、通用按钮/菜单基元、`render_popovers_and_modals` 顶层派发（用 `match &self.overlays.core.modal` 清晰分支调用 `pickers` / `modals`）与 `render_toast`，控制在 ≤ 700 行。

- [ ] **Step 2: 执行阶段二全量门禁验收**

Run:
```bash
# 1. 检查 app_state/ 与 panels/ 全部生产文件行数（所有生产文件须 ≤ 1,500 行，mod.rs 分别 ≤ 1,000 / ≤ 700）
wc -l crates/zeroview-app/src/app_state/*.rs | sort -n
wc -l crates/zeroview-app/src/panels/*.rs | sort -n

# 2. 检查旧裸模态与双焦点字段零残留
! grep -rn "\.show_about\|\.show_preferences\|\.show_quick_open\|\.pending_delete\|\.pending_close\|\.pending_reload\|\.pending_focus_editor" crates/zeroview-app/src/

# 3. 检查 editor_view/ 单向依赖铁律
! grep -rn "ZeroViewApp\|crate::panels\|crate::sidebar" crates/zeroview-app/src/editor_view/

# 4. 格式 + Clippy 零告警 + 全量单测 + 版本一致性校验
cargo fmt --all -- --check \
  && cargo clippy --workspace --all-targets -- -D warnings \
  && cargo test --workspace \
  && bash scripts/version.sh check
```
Expected:
- `app_state/` 与 `panels/` 所有生产文件均 ≤ 1,500 行（`app_state/mod.rs` ≤ 1,000 行、`panels/mod.rs` ≤ 700 行）；
- 旧裸字段与单向依赖扫描均 0 命中；
- `cargo fmt`、`cargo clippy -D warnings`、`cargo test --workspace`（304+ passed, 0 failed）、`scripts/version.sh check` 全部退出码 `0`。

- [ ] **Step 3: 提交**

```bash
git add crates/zeroview-app/src/panels
git commit -m "refactor(panels): 完成 context_menus/pickers/modals/tests 拆分并收口阶段二架构解耦"
```
