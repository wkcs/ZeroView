# ZeroView 架构演进 · 阶段二（应用壳层与浮层 UI 解耦）设计规格

- **日期**：2026-12-08
- **适用仓库**：`ZeroView_2`（Rust Edition 2024 + GPUI `0.2.2`，当前版本 `v0.2.0`）
- **所属路线**：ZeroView 架构打底三阶段演进 · **阶段 2 / 3**（承接阶段一 `018047a` / `04a76be` 建立的四层单向依赖架构与三平台 CI 门禁）
- **状态**：设计已确认，待审阅规格并进入实施计划

---

## 1. 背景、现状度量与目标

阶段一已完成全仓 `rustfmt`、Clippy 零告警、三平台 CI 门禁、`crate::fonts` 字体策略收敛以及 `editor_view/`（14,006 行 → 12 个 ≤ 1,761 行的生产子模块 + 7 个域子状态）彻底解耦。当前应用壳层与面板渲染层仍存在三类突出结构债：

| 维度 | 当前实测现状 | 风险与瓶颈 |
| --- | --- | --- |
| 超大单文件 | `app_state.rs`（6,803 行）、`panels.rs`（6,144 行） | 合计 **12,947 行**，所有窗口状态、工作区同步、查找检索、菜单与弹窗全塞在两份文件内 |
| 上帝对象 | `ZeroViewApp` 平铺 **80+ 个字段** | 工作区监听、查找条、Quick Open、全局搜索、侧边栏动画/大纲拖拽、浮层/弹窗缺乏清晰归属边界 |
| 浮层互斥与焦点脆弱性 | 6 类模态框使用 6 个独立字段（`show_quick_open`、`show_preferences`、`show_about`、`pending_delete`、`pending_close`、`pending_reload`）；焦点回还使用 2 套并行标记（`pending_focus_editor: bool` + `pending_focus_input: Option<PendingFocusTarget>`）；`on_escape` 为 65 行 11 分支硬编码瀑布流 | 缺乏编译期互斥保证（多弹窗可意外叠压）；关闭偏好设置易遗漏清理 `font_picker`；同帧可能先聚焦编辑器又被输入框抢焦点；Esc 优先级无法直接用无头单元测试验证 |
| 未来特性接入点分散 | 文档变更、保存完成、强制重载、标签关闭处理分散在 `push_tab`、`save_editor_tab`、`force_reload_tab`、`remove_tab_at` 四个大函数中 | 后续接入未保存草稿崩溃恢复（Hot Exit）与工作区跨文件替换时容易漏接路径（例如阶段一终审指出的磁盘强制重载清草稿点位） |

### 阶段二核心目标
1. **收拢 `ZeroViewApp` 6 个内聚域子状态**：保持 `ZeroViewApp` 为窗口级单一 GPUI `Entity` 根，将 80+ 平铺字段收拢为 `WorkspaceSyncState`、`FindBarState`、`QuickOpenState`、`GlobalSearchState`、`SidebarUiState`、`OverlayState`。
2. **落地类型级互斥模态框 + 单一焦点仲裁 + 纯函数 Esc 状态机**：
   - 以 `ActiveModal` 单枚举替代 6 个独立 `show_*`/`pending_*` 开关；
   - 以单一 `Option<PendingFocusTarget>`（新增 `Editor` 变体）替代双焦点标记；
   - 将 `on_escape` 11 级层叠关闭规则抽离为纯函数 `decide_escape_action`，并覆盖全分支无头单元测试。
3. **拆解 `app_state.rs` 与 `panels.rs` 至 ≤ 1,500 行/文件**：
   - 拆分为 `crates/zeroview-app/src/app_state/`（7 个生产子模块 + 独立 `tests.rs`）与 `crates/zeroview-app/src/panels/`（7 个生产子模块 + 独立 `tests.rs`）；
   - 同步更新 `sidebar.rs` 对子状态的访问路径。
4. **预留面向阶段三之后新特性的编译期接缝（YAGNI，不写未接线业务实现）**：
   - 在 `app_state/tabs.rs` 收口 4 个文档生命周期单点钩子（供未来 Hot Exit 草稿快照挂载）；
   - 通过独立 `GlobalSearchState` 为未来工作区跨文件批量替换留好状态域边界。

### 非目标（严格控制阶段二范围）
- **不拆分 `sidebar.rs`（3,189 行）与 `html_render.rs`（4,159 行）本体**（仅更新 `sidebar.rs` 访问 `ZeroViewApp` 子状态的字段路径；两份文件的拆解归属阶段三）。
- **不迁移 `zeroview-core/src/lib.rs` 内的集成测试**（归属阶段三）。
- **不将弹窗/面板拆分为多个 GPUI `Entity` 组件树**，延续单窗口根实体的零开销清晰架构。
- **不实现未保存草稿磁盘读写或跨文件替换 UI**，保持阶段二为 100% 零行为回归的结构重构。
- **不升级 `gpui 0.2.2`、不新增第三方 crate、不新增 Cargo crate**。

---

## 2. `ZeroViewApp` 域子状态与统一浮层 / Esc / 焦点状态机

### 2.1 6 个域子状态结构（定义于 `app_state/state.rs`）

`ZeroViewApp` 核心字段仅保留窗口级全局共享态：
- `pub tabs: Vec<Entity<MarkdownEditor>>`、`tab_subs: Vec<Subscription>`、`pub active_tab: usize`、`pub next_doc_id: u64`
- `pub config: AppConfig`、`config_save_generation: u64`、`pub theme: Theme`、`pub available_themes: Vec<Theme>`、`pub font_families: Vec<String>`
- `pub focus_handle: FocusHandle`、`pub tab_scroll: ScrollHandle`、`pub tab_scroll_revealed: Cell<Option<usize>>`、`_subs: Vec<Subscription>`

其余字段收敛为 6 个子状态字段（`workspace`、`find`、`quick_open`、`global_search`、`sidebar`、`overlays`）：

| 子状态结构体 | 归属字段 | 内聚生命周期 / 辅助方法 |
| --- | --- | --- |
| `WorkspaceSyncState` | `tree: WorkspaceTree`、`watcher_tx`、`watcher_mode`、`watcher_generation`、`is_remote`、`tree_scan_*`、`doc_sync_*`、`doc_remote_flags`、`saving_doc_ids`、`reloading_doc_ids`、`opening_paths`、`staged_load_cancels` | `cancel_staged_load(&mut self, doc_id)`、`clear_doc_tracking(&mut self, doc_id)` |
| `FindBarState` | 内嵌无头核心 `core: FindBarCore`（`visible`、`show_replace_row`、`options`、`matches`、`current_idx`、`error`、`generation`、`suppress_refresh_change`）+ GPUI 输入控件 `find_input`、`replace_input` | `core.close()`（同步清空 `suppress_refresh_change`、错误与匹配）、`core.bump_generation() -> u64`、`core.clear_matches()` |
| `QuickOpenState` | 内嵌无头核心 `core: QuickOpenCore`（`root`、`files`、`indexing`、`generation`、`cancel`、`selected`、`candidates`）+ GPUI 控件 `input`、`scroll` | `core.cancel_scan()`（触发并释放 `CancelToken`、递增代际号、置 `indexing = false`）、`core.reset_index()` |
| `GlobalSearchState` | 内嵌无头核心 `core: GlobalSearchCore`（`options`、`error`、`outcome`、`in_flight`、`generation`、`cancel`、`collapsed_files`、`pending_jump_by_path`、`pending_jump_by_doc_id`）+ GPUI 控件 `input`、`scroll` | `core.cancel_search()`、`core.begin_search() -> (u64, CancelToken)`、`core.clear_pending_jump_for_doc(doc_id)` |
| `SidebarUiState` | `open`、`is_resizing`、`resize_start_*`、`anim_*`、`inline_edit`、`inline_input`、`inline_bounds`、`hovered_tree_path`、`selected_tree_dir`、`files_scroll`、`outline_scroll`、`outline_filter_input` + 内嵌无头核心 `outline_drag: OutlineDragState`（`drag`、`settle`、`frame_pending`、`suppress_click`） | `outline_drag.clear_active()`（与阶段一 `BlockDragState` 同理，**不**清零在途的 `frame_pending`，防止并发帧回调重入） |
| `OverlayState` | 内嵌无头核心 `core: OverlayCore`（`modal: Option<ActiveModal>`、`popover: Option<ActivePopover>`、`pending_focus: Option<PendingFocusTarget>`、`toast: Option<ToastNotice>`）+ GPUI 控件 `font_filter_input`、`image_folder_input`、`code_lang_input`、`code_lang_selected`、`code_lang_scroll`、`heading_picker_focus`、`heading_picker_selected`、`#[cfg(not(target_os = "macos"))] top_menu_bounds` | `core.has_active()`、`core.open_modal(modal) -> Option<ActiveModal>`、`core.close_modal() -> Option<ActiveModal>`、`core.font_picker()`、`core.set_font_picker(...)`、`core.request_focus(target)`、`core.take_pending_focus()`、`core.clear_focus_if(target)`、`core.modal_escape_kind()` |

> **无头可测性原则**：凡持有 `Entity<SimpleTextInput>` / `FocusHandle` 等 GPUI 句柄的域子状态，一律将纯数据状态机收拢在可 `Default` 构造的无头 `*Core` 子结构中（`OverlayCore`、`FindBarCore`、`QuickOpenCore`、`GlobalSearchCore`、`OutlineDragState`），使全部互斥、取消令牌、焦点仲裁与重置契约无需启动 GPUI 窗口即可在 `cargo test --workspace` 中直接单测。

### 2.2 类型级模态框互斥（`ActiveModal`）与焦点仲裁（`PendingFocusTarget`）

```rust
/// 窗口级互斥模态弹窗：任意时刻至多存在一个激活模态，编译期杜绝多弹窗叠压。
#[derive(Clone, Debug)]
pub enum ActiveModal {
    ReloadConfirm(ReloadConfirm),
    CloseConfirm(CloseConfirm),
    DeleteConfirm(DeleteConfirm),
    About,
    Preferences {
        /// 偏好设置内展开的字体选择器；随偏好设置关闭自动销毁，杜绝残留。
        font_picker: Option<FontPickTarget>,
    },
    QuickOpen,
}

/// 渲染帧首统一下发的单一焦点目标（合并原 `pending_focus_editor` 与 `pending_focus_input`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PendingFocusTarget {
    WindowBody,
    Editor,
    Find,
    Replace,
    CodeLangPicker,
    HeadingLevelPicker,
}
```

**统一开关网关不变式**（位于 `app_state/overlays.rs`）：
1. `ZeroViewApp::open_modal(&mut self, modal: ActiveModal, cx: &mut Context<Self>)`：
   - 清理全部活动拖拽会话（`clear_all_drag_sessions`）；
   - 关闭当前顶层 `popover`（`dismiss_active_popover`，同步清除标题 `Hx` 徽标高亮）；
   - 替换 `self.overlays.modal`；若前一个模态是 `ActiveModal::QuickOpen` 且新模态不是 `QuickOpen`，立即调用 `self.quick_open.cancel_scan()` 中止后台文件扫描；
   - 若新模态为 `ActiveModal::Preferences { .. }`，同步回填 `image_folder_input`。
2. `ZeroViewApp::close_modal(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>)`：
   - 取出 `self.overlays.modal`；若关闭的是 `ActiveModal::QuickOpen`，调用 `self.quick_open.cancel_scan()`；
   - 将焦点归还活动编辑器（有 `window` 时立刻聚焦并清空 `pending_focus`，无 `window` 时设置 `PendingFocusTarget::Editor`）。
3. 辅助查询方法保持代码清晰简洁：
   - `overlays.is_preferences_open()`、`overlays.is_quick_open()`、`overlays.is_about_open()`、`overlays.is_close_confirm_open()`、`overlays.reload_confirm()`、`overlays.delete_confirm()`、`overlays.close_confirm()`。
4. `auto_save` 守卫（原 `self.pending_close.is_none()`）对应改为 `!self.overlays.is_close_confirm_open()`，行为 100% 等价。

### 2.3 纯函数 Esc 层叠关闭裁决机

将原先 65 行 `on_escape` 的 11 级关闭优先级抽离为无头纯函数（定义于 `app_state/state.rs`）：

```rust
/// Esc 按键触发时的窗口态只读快照。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct EscapeContext {
    pub has_outline_drag: bool,
    pub has_editor_block_drag: bool,
    pub modal_kind: Option<ModalEscapeKind>,
    pub has_popover: bool,
    pub has_sidebar_inline_edit: bool,
    pub find_bar_visible: bool,
    pub sidebar_input_focused: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModalEscapeKind {
    PreferencesWithFontPicker,
    QuickOpen,
    OtherModal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EscapeAction {
    CancelOutlineDrag,
    CancelEditorBlockDrag,
    CloseFontPicker,
    CloseQuickOpen,
    CloseModal,
    DismissPopover,
    CancelSidebarInlineEdit,
    CloseFindBar,
    FocusEditorFromSidebarInput,
    ClearEditorActiveModes,
}
```

`decide_escape_action(ctx: EscapeContext) -> EscapeAction` 严格按以下顺序返回决策：
1. `has_outline_drag` → `CancelOutlineDrag`
2. `has_editor_block_drag` → `CancelEditorBlockDrag`
3. `modal_kind == Some(PreferencesWithFontPicker)` → `CloseFontPicker`（保持偏好设置打开，不切焦点）
4. `modal_kind == Some(QuickOpen)` → `CloseQuickOpen`（取消扫描 + 关模态 + 焦点还编辑器）
5. `modal_kind == Some(OtherModal)` → `CloseModal`（关模态 + 焦点还编辑器）
6. `has_popover` → `DismissPopover`（关浮层 + 焦点还编辑器）
7. `has_sidebar_inline_edit` → `CancelSidebarInlineEdit`
8. `find_bar_visible` → `CloseFindBar`（关查找条 + 清高亮 + 清焦点挂起 + 焦点还编辑器）
9. `sidebar_input_focused` → `FocusEditorFromSidebarInput`
10. 默认 → `ClearEditorActiveModes`（清编辑器表格单元格/源码块活跃态，若有清理则焦点还编辑器）

`ZeroViewApp::on_escape` 仅负责采集快照并执行对应 `EscapeAction` 分支，彻底消除多层 `if / else if` 嵌套，且全部 10 条分支均由无头单测严格锁定。

---

## 3. `app_state/` 与 `panels/` 模块拆解蓝图

### 3.1 `crates/zeroview-app/src/app_state/`（原 6,803 行 → 单生产文件 ≤ 1,500 行）

```text
crates/zeroview-app/src/app_state/
├── mod.rs             # 模块挂载、重导出、ZeroViewApp 结构体定义、new() 初始化、Focusable/Render 顶层布局、Toast/Tooltip 与防抖配置保存（~900 行）
├── state.rs           # 6 个域子状态、ActiveModal、PendingFocusTarget、EscapeContext/EscapeAction 裁决纯函数及子状态契约测试（~550 行）
├── workspace_sync.rs  # 文件监听三通道事件循环、自适应刷新/同步、目录树新建/重命名/移动/回收站删除、文件管理器定位与外部打开（~1,050 行）
├── tabs.rs            # 标签页创建/两阶段异步加载/切换/关闭、批量保存与退出流程、磁盘强制重载、HTML/PDF/Pandoc 导出与文档生命周期 4 个扩展钩子（~1,300 行）
├── search.rs          # 文档内查找/替换、工作区全局搜索与跨文件跳转、Quick Open 后台扫描与模糊候选筛选（~950 行）
├── overlays.rs        # open_modal/close_modal/set_active_popover 网关、主题/字体/偏好修改、代码语言与标题级别选择器应用、全局 Action 处理与 on_escape 执行（~1,050 行）
├── outline_drag.rs    # 侧边栏折叠动画/宽度拖拽、大纲拖动状态机、边缘自动滚动、幽灵浮层渲染与窗口级鼠标移动/松手路由（~750 行）
└── tests.rs           # app_state 既有单元测试集（~350 行，#[cfg(test)] mod tests;）
```

### 3.2 `crates/zeroview-app/src/panels/`（原 6,144 行 → 单生产文件 ≤ 1,500 行）

```text
crates/zeroview-app/src/panels/
├── mod.rs             # 模块挂载、重导出、公共 UI 基元（MenuEntrySpec / render_menu_entry / popup_menu_box / menu_sep / editor_menu_entry* / menu_entry_disabled / status_pill / icon_btn / small_btn / flag_btn）、顶层 render_popovers_and_modals 派发与 render_toast（~650 行）
├── chrome.rs          # 标题栏（render_titlebar）、标签栏（render_tabbar）、空状态页（render_empty_state）、状态栏（render_statusbar）、冲突横幅（render_conflict_banner）（~900 行）
├── find_bar.rs        # 查找替换浮条（render_find_bar）与高亮片段切片渲染（~250 行）
├── top_menu.rs        # 非 macOS 顶栏下拉菜单（render_top_menu_popover）（~900 行）
├── context_menus.rs   # 编辑器动态右键菜单（render_editor_context_popover + EditorContextMenuSections）、标签页右键菜单、文件树右键菜单（~850 行）
├── pickers.rs         # 代码语言下拉选择器（CodeLangPickerItem）、标题级别选择器、Quick Open 弹窗与字体选择器（~1,000 行）
├── modals.rs          # 偏好设置弹窗（含 pref_* 控件）、关于弹窗、删除/重载/关闭三类确认弹窗（~1,150 行）
└── tests.rs           # panels 既有单元测试集（~550 行，#[cfg(test)] mod tests;）
```

### 3.3 模块依赖与可见性规则
- `app_state/state.rs` 处于 `app_state/` 最底层，不依赖 `panels` 或其他业务动作模块；
- `panels/*` 全部以 `impl ZeroViewApp` 视图扩展块访问子状态，并通过 `open_modal` / `close_modal` / `set_active_popover` / `dismiss_active_popover` / `request_focus` 等受控网关变更浮层与焦点，不再直接手改内部布尔标志；
- `sidebar.rs` 在阶段二仅同步适配 `ZeroViewApp` 子状态字段路径（如 `self.workspace.tree`、`self.global_search.*`、`self.sidebar.*`），不拆文件本体；
- `editor_view/` 继续严格保持对 `ZeroViewApp` / `app_state` / `panels` / `sidebar` 的零引用。

---

## 4. 编译期扩展接缝（Hot Exit 与跨文件替换）

### 4.1 文档生命周期单点钩子（面向未来 Hot Exit 草稿快照）
在 `app_state/tabs.rs` 统一收敛 4 个内聚生命周期方法，所有相关路径必须经过它们：
1. `on_editor_document_changed(&mut self, ed: &Entity<MarkdownEditor>, meta: DocumentChangeMeta, cx: &mut Context<Self>)`：统一承接 `EditorEvent::DocumentChanged(meta)`（覆盖正文编辑、查找替换与 IME 真实提交），按序执行文档绑定选择器收口、查找匹配防抖刷新（尊重 `suppress_refresh_change`）与未来草稿防抖调度入口；
2. `on_document_saved(&mut self, doc_id: u64)`：写盘成功回调统一调用，负责清理已保存文档的临时追踪（未来同步清理磁盘草稿）；
3. `on_document_force_reloaded(&mut self, doc_id: u64)`：磁盘强制重载替换本地缓冲后统一调用（直接回应阶段一终审备注，防止重载前预编辑遗留旧草稿）；
4. `on_tab_removed(&mut self, doc_id: u64)`：关闭标签页统一调用，集中清理 `workspace.clear_doc_tracking(doc_id)`、`global_search.clear_pending_jump_for_doc(doc_id)` 与未来草稿清理。

### 4.2 工作区跨文件替换接缝
`GlobalSearchState`（`app_state/state.rs`）与 `app_state/search.rs` 完整封装工作区全文检索状态、代际防抖、取消令牌与结果集合；后续引入跨文件批量替换只需在 `GlobalSearchState` 增补替换预览/选中集合并在 `app_state/search.rs` 复用既有 `io_pool` 写盘通道，无需改动 `mod.rs` 或其他壳层模块。

---

## 5. 迁移顺序、风险控制与验收标准

### 5.1 零回归分步拆分顺序
1. **Task 1**：建立 `app_state/` 骨架与 `state.rs`（6 个域子状态、`ActiveModal`、单一 `PendingFocusTarget`、纯函数 `decide_escape_action` 及全量 TDD 契约单测），完成 `ZeroViewApp` 字段收拢、`panels.rs` 与 `sidebar.rs` 路径适配及 `on_escape` 切换；
2. **Task 2**：从 `app_state/mod.rs` 抽离 `outline_drag.rs` 与 `search.rs`；
3. **Task 3**：从 `app_state/mod.rs` 抽离 `workspace_sync.rs` 与 `tabs.rs`（落齐 4 个文档生命周期单点钩子）；
4. **Task 4**：从 `app_state/mod.rs` 抽离 `overlays.rs` 与 `tests.rs`，收敛 `app_state/mod.rs` 至 ≤ 1,000 行；
5. **Task 5**：将 `panels.rs` 迁为 `panels/mod.rs`，抽离 `find_bar.rs`、`chrome.rs` 与 `top_menu.rs`；
6. **Task 6**：抽离 `context_menus.rs`、`pickers.rs`、`modals.rs` 与 `tests.rs`，并执行阶段二全量门禁验收。

### 5.2 阶段二验收清单
- **体量门禁**：`app_state/` 与 `panels/` 下所有生产代码文件（不含独立 `tests.rs`）均 **≤ 1,500 行**；
- **类型互斥门禁**：`ZeroViewApp` 不再存在裸字段 `show_about`、`show_preferences`、`show_quick_open`、`pending_delete`、`pending_close`、`pending_reload`、`pending_focus_editor`、`font_picker`；
- **新增契约单测全绿**：`OverlayCore` 模态互斥与 `font_picker` 自动清理、`PendingFocusTarget` 单一焦点仲裁、`decide_escape_action` 全 10 种决策分支、`QuickOpenCore` / `FindBarCore` / `GlobalSearchCore` 取消与重置契约、`OutlineDragState::clear_active` 保留在途 `frame_pending` 守卫；
- **全仓质量门禁**：
  - `cargo fmt --all -- --check` 退出码 `0`；
  - `cargo clippy --workspace --all-targets -- -D warnings` 0 errors / 0 warnings；
  - `cargo test --workspace` 全部通过（299+ 既有测试 + 阶段二新增测试，0 failed）；
  - `bash scripts/version.sh check` 通过；
  - `! grep -rn "ZeroViewApp\|crate::panels\|crate::sidebar" crates/zeroview-app/src/editor_view/` 退出码 `0`。
