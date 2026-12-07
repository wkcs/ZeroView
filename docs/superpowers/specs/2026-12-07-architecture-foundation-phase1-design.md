# ZeroView 架构演进蓝图与阶段一（工程门禁 + 编辑引擎解耦）设计规格

- **日期**：2026-12-07
- **适用仓库**：`ZeroView_2`（Rust Edition 2024 + GPUI `0.2.2`，当前版本 `v0.2.0`）
- **所属路线**：ZeroView 架构打底三阶段演进 · **阶段 1 / 3**（总体蓝图 + 阶段一落地规格）
- **状态**：设计已确认，待审阅规格并进入实施计划

---

## 1. 背景、现状度量与目标

经过 146 次迭代与 4 个主要 UX 子项目落地后，ZeroView 已具备完整的 Typora 级阅读与写作能力（即时渲染、大文档虚拟滚动、Samba 异步 I/O、事务式 IME、智能输入/粘贴、块级与大纲拖动重排、现代语法高亮、外链与内联图片管线、Mermaid 交互图表等）。但在高频功能迭代过程中，核心 UI 层的代码集中度与工程门禁出现了明显债务：

| 维度 | 当前实测现状 | 风险与瓶颈 |
| --- | --- | --- |
| 超大单文件 | `editor_view.rs`（14,006 行）、`app_state.rs`（6,695 行）、`panels.rs`（6,118 行）、`html_render.rs`（4,159 行）、`sidebar.rs`（3,103 行） | 5 个文件占全仓 68,783 行的 **49.6%**；上下文认知与精确编辑成本高，增量重编颗粒度粗 |
| 上帝对象 | `MarkdownEditor` 平铺 **56 个字段**；`ZeroViewApp` 平铺 **80+ 个字段** | 新增交互状态时容易在 `reset_layout_after_reload` / 切换文档 / 关闭浮层时遗漏清理，历史已反复触发残留态 Bug |
| 外部耦合 | `app_state.rs` 与 `sidebar.rs` 直接读写 `MarkdownEditor` 的 `find_matches`、`active_find_idx`、`marked_range`、`heading_picker_line`、`viewport_active_outline_idx` | 内部状态重组会牵动壳层代码，无法局部维护不变式 |
| 长参数与巨型分支 | `render_block` 跨越 ~2,600 行；`make_live_line` 含 11 个位置参数 | 后续扩展 GitHub Callouts、脚注、`[TOC]`、Frontmatter 卡片时侵入面大 |
| 字体策略分散 | `crate::fonts`（斜体回退）与 `editor_view.rs`（正文/代码字体回退）分处两地 | 平台回退策略缺少单一真源 |
| 工程门禁 | 全仓 `cargo clippy --workspace --all-targets` 累计 **71 条告警**；`cargo fmt` 存在历史格式差异；CI 未运行 `zeroview-app` 的 136 项单测与 lint 门禁 | 静态缺陷与 UI 侧回归无法在 PR/CI 阶段自动拦停 |

### 阶段一核心目标
1. **建立三阶段总体架构蓝图与四层单向依赖规范**，为后续阶段二、三及新特性演进统一边界标准。
2. **补齐全仓工程质量门禁**：统一 `rustfmt` 格式、清零全仓 71 条 Clippy 告警，在三平台 CI 中启用 `fmt`、`clippy -D warnings` 与全工作区 `cargo test --workspace`。
3. **完成编辑引擎层结构解耦（零行为回归）**：
   - 统一全应用字体解析策略至 `crates/zeroview-app/src/fonts.rs`；
   - 将 `editor_view.rs`（14,006 行）拆分为职责清晰的 `crates/zeroview-app/src/editor_view/` 目录模块；
   - 将 `MarkdownEditor` 的 56 个平铺字段收拢为 7 个高内聚域子状态，每个子状态自管重置/清理契约，并对外收口裸字段访问；
   - 引入 `BlockRenderCtx`、`LiveLineSpec` 与 `blocks/` 派发层，落地面向未来新块类型的编译期扩展接缝；
   - 规范 `EditorEvent::DocumentChanged` 元数据载荷，为阶段二草稿崩溃恢复（Hot Exit）与工作区同步预留稳定订阅入口。

### 非目标（严格控制阶段一范围）
- **不升级或替换 `gpui 0.2.2`**：保持官方 crates.io `0.2.2` 稳定不动，避免跨框架 API 变动叠加重构风险。
- **不新增 Cargo crate**：保持现有 5-crate 工作区不变，避免在壳层尚未梳理前引入 `zeroview-ui-kit` 等过渡性跨 crate 摩擦。
- **不拆分多 GPUI `Entity` 组件树**：`MarkdownEditor` 保持单一 `Entity` 根，保障虚拟滚动几何、统一选区/IME 与窗口级拖拽互斥逻辑零回归。
- **不在阶段一拆分 `app_state.rs` / `panels.rs` / `html_render.rs` / `sidebar.rs`**（仅同步适配 `MarkdownEditor` 收口后的公开方法与 `EditorEvent` 载荷；这些文件的拆解归属阶段二与阶段三）。
- **不在阶段一引入新的用户可见功能**（如 Callout 渲染、脚注、草稿恢复本体），确保阶段一纯粹是“零行为回归的结构打底”。

---

## 2. ZeroView 三阶段总体架构蓝图

### 2.1 四层单向依赖架构

```mermaid
flowchart TD
    Shell["应用壳层（Shell）<br/>main.rs · app_state/ · panels/ · sidebar/"]
    Editor["编辑引擎层（Editor）<br/>editor_view/ · block_drag.rs · html_render.rs · math_render.rs · mermaid*.rs"]
    Infra["应用基础原语（App Infra）<br/>actions.rs · fonts.rs · icons.rs · image_fast.rs · io_pool.rs · syntax.rs · text_input.rs · theme_ext.rs · ui_scale.rs"]
    Core["无头核心层（Headless Crates）<br/>zeroview-core · zeroview-workspace · zeroview-theme · zeroview-export"]

    Shell -->|"仅经由受控公开方法与 EditorEvent"| Editor
    Editor --> Infra
    Shell --> Infra
    Editor --> Core
    Shell --> Core
    Infra --> Core
```

### 2.2 全仓架构不变量
1. **严格单向依赖**：`editor_view/` 禁止引用 `ZeroViewApp`、`panels`、`sidebar` 中的任何符号；编辑器向上通知壳层唯一合法途径是发射 `EditorEvent`。
2. **禁止向顶层上帝对象平铺裸字段**：后续在 `MarkdownEditor` 或 `ZeroViewApp` 新增交互特性时，必须归属到已有域子状态或新建独立子状态结构，并实现对应的重置/清理方法。
3. **单一真源与纯函数可测性**：平台字体回退策略收敛于 `crate::fonts`；复杂命中计算、状态机转移、版本解析等优先沉淀为不依赖 GPUI `Window` 的纯函数，纳入 `cargo test --workspace` 覆盖。
4. **文件体量红线**：拆分后的生产代码文件以 **300–1,700 行**为健康区间，若单文件（不含独立测试文件）超过 2,000 行，必须在设计阶段提前拆分子模块。

### 2.3 三阶段分步演进路线

| 阶段 | 聚焦范围 | 核心交付物 | 退出门禁 |
| --- | --- | --- | --- |
| **阶段一（本规格）** | 工程质量门禁 + 编辑引擎层解耦 | 全仓 `rustfmt` + Clippy 0 告警 + CI 全量测试；`crate::fonts` 收敛；`editor_view/` 模块拆分 + 7 个域子状态 + `BlockRenderCtx`/`LiveLineSpec` + `EditorEvent` 规范化 | 三平台 CI 全绿；`editor_view/` 单生产文件 ≤ 1,800 行；原有 286+ 测试与新增子状态契约测试全通过 |
| **阶段二（独立子项目）** | 应用壳层与浮层 UI 解耦 | 拆分 `app_state.rs` → `app_state/`、`panels.rs` → `panels/`；收拢 `WorkspaceSyncState` / `FindBarState` / `QuickOpenState` / `GlobalSearchState` / `SidebarUiState` / `OverlayState`；统一 Esc 层叠关闭、焦点回还与弹窗互斥状态机；预留未保存草稿快照（Hot Exit）与跨文件替换接缝 | `app_state/` 与 `panels/` 单文件 ≤ 1,500 行；浮层互斥与焦点回还单测覆盖；全量测试与门禁全绿 |
| **阶段三（独立子项目）** | 外围大文件整理与内核测试分层 | 整理 `html_render.rs` 与 `sidebar.rs`；将 `zeroview-core/src/lib.rs` 中 ~3,100 行集成测试拆入 `crates/zeroview-core/tests/`；同步更新 `ARCHITECTURE.md` 反映最终模块化架构 | `zeroview-core/src/lib.rs` 瘦身至纯模块导出（< 150 行）；全仓核心模块体量达标；文档与代码完全一致 |

---

## 3. 阶段一详细设计 A：全仓工程质量门禁

### 3.1 独立格式化提交（防污染 Diff）
当前工作区 `cargo fmt --all -- --check` 存在约 302 处历史格式差异。为了不让格式化改动淹没结构重构的 git 历史：
- 阶段一实施的**第 1 步**单独执行 `cargo fmt --all`，生成纯格式提交（`style: 统一全仓 rustfmt 代码格式`），不做任何语义修改。

### 3.2 全仓 71 条 Clippy 告警清零策略
当前 `cargo clippy --workspace --all-targets` 告警按成因分布如下：
- `collapsible_if`（38 处）：合并可折叠的嵌套 `if` / `if let`（Edition 2024 原生支持 `let` 链）。
- `type_complexity`（10 处）：提取语义清晰的类型别名（如回调、缓存映射、区间元组），提升可读性。
- `single_range_in_vec_init` / `let_unit_value` / `needless_borrow` / `redundant_closure` / `needless_range_loop` / `manual_strip` 等局部写法问题（~17 处）：直接按 Clippy 建议简化为惯用 Rust。
- `too_many_arguments`（3 处，分别位于 `zeroview-core/src/instant_render.rs::project_with_mode`、`zeroview-app/src/math_render.rs::layout_matrix`、`zeroview-app/src/panels.rs::menu_entry`）：按职责提炼轻量参数结构体消除告警；同时在 `editor_view/` 拆分中顺带把 `make_live_line` 原有的 11 参数与局部 `#[allow]` 收口为 `LiveLineSpec`。
- `result_large_err` / `large_enum_variant`（2 处）：按实际数据结构评估 `Box<T>` 包装，降低栈拷贝开销。
- `should_implement_trait`（`from_str` 命名冲突，1 处）：重命名为更贴切的解析方法（如 `parse_label` / `from_name`）或实现 `std::str::FromStr`。

**约束**：禁止在 crate 顶部添加全局 `#![allow(clippy::...)]` 掩盖告警；仅在极个别外部 FFI 或 GPUI 接口强制要求且无法合理拆分的站点，才允许带中文理由注释的局部 `#[allow(...)]`。

### 3.3 CI 三平台门禁升级（`.github/workflows/ci.yml`）
在 `ubuntu-latest`、`macos-latest`、`windows-latest` 三个矩阵节点统一执行以下 4 道强制门禁：
1. **版本一致性校验**（已接入）：`bash scripts/version.sh check`（Unix）/ `.\scripts\version.ps1 check`（Windows）
2. **格式门禁（新增）**：`cargo fmt --all -- --check`
3. **静态检查门禁（新增）**：`cargo clippy --workspace --all-targets -- -D warnings`
4. **全工作区测试门禁（升级）**：由原先仅测试 4 个无头 crate 改为 `cargo test --workspace`（正式纳入 `zeroview-app` 的 136+ 项单元测试）。
   - *注*：由于 `zeroview-app` 的全部测试均为无窗口纯 Rust 逻辑/状态机/解析测试（不启动 AppKit/Win32/Wayland 主线程事件循环），可在无头 Linux/macOS/Windows CI Runner 上直接稳定运行。

---

## 4. 阶段一详细设计 B：字体策略统一收敛至 `crate::fonts`

目前正文字体与代码字体的解析散落在 `editor_view.rs`（`user_font`、`platform_body_fallbacks`、`platform_mono_fallbacks`、`resolve_body_font`、`resolve_mono_font`），而斜体回退与 macOS `PingFang` 规整逻辑在 `crates/zeroview-app/src/fonts.rs`。

阶段一将前者整体迁入 [fonts.rs](file:///Volumes/nick-disk/projects/tools/ZeroView_2/crates/zeroview-app/src/fonts.rs)，对外统一提供：
- `pub fn resolve_body_font(theme: &Theme, config: &AppConfig) -> Font`
- `pub fn resolve_mono_font(theme: &Theme, config: &AppConfig) -> Font`
- `pub fn italic_font(text_system: &TextSystem, base: &Font) -> Font`

同步将 `editor_view.rs` 中对应的 3 个字体单测迁移至 `fonts.rs::tests`，让 `crate::fonts` 成为全应用跨平台字体解析与回退策略的唯一真源。

---

## 5. 阶段一详细设计 C：`editor_view/` 目录模块蓝图

将 `crates/zeroview-app/src/editor_view.rs`（14,006 行）转换为目录模块 `crates/zeroview-app/src/editor_view/`，对外模块路径 `crate::editor_view` 保持 100% 向后兼容：

```text
crates/zeroview-app/src/editor_view/
├── mod.rs              # 模块声明、重导出、MarkdownEditor 结构体定义、生命周期（new / apply_theme / reload / staged_load）与受控公开 API（~550 行）
├── state.rs            # 7 个域子状态结构、RenderPendingJobs、EditorEvent、DocumentChangeMeta 与浮层请求类型（~500 行）
├── viewport.rs         # HeightEstimateCtx、VirtualScrollModel、WindowBlockMap、ScrollbarGeometry、ModeSwitchAnchor、Scroll Spy、打字机居中与垂直滚动条（~1,250 行）
├── live_line.rs        # FifoMap、LiveShapeKey、CachedShapedLine、LiveLineSpec、LiveLineElement（request_layout / prepaint / paint）、代码/行内 Run 构建与坐标命中（~1,600 行）
├── input.rs            # 键盘导航/编辑/格式化动作、剪贴板智能粘贴与复制、鼠标点击拖选、Focusable + EntityInputHandler（IME）、链接点击与锚点跳转（~1,700 行）
├── table.rs            # ActiveTableCell / ActiveTableSource / TableDrag / TableSettle / TableLayoutInfo / SlotProbe、单元格编辑与导航、行列增删、可视化表格与源码卡片渲染（~1,550 行）
├── block_drag_host.rs  # 正文左槽块级拖拽集成（悬停保活、拖拽事件路由、滚轮协同、自动滚动、幽灵浮层、双空槽绘制与 BlockHandleGate）（~850 行）
├── blocks/             # 块渲染派发层（按 BlockKind 拆分）
│   ├── mod.rs          # BlockRenderCtx、BlockRowDecoration、render_block 统一派发与基础文本块（BlankLine / Frontmatter / Heading / Paragraph / Blockquote / ListItem / ThematicBreak）（~1,150 行）
│   ├── code.rs         # CodeBlock（行号虚拟化、卡片头语言按钮）与 Mermaid 卡片交互渲染（缩放/平移/独立窗口触发）（~850 行）
│   └── media.rs        # ImageBlock、行内多图并排预览带、MathBlock、HtmlBlock 渲染及图片目录/URL/Slug 纯函数（~1,100 行）
├── render.rs           # impl Render for MarkdownEditor 顶层画布装配、可视块窗口计算与帧末回调协调（~750 行）
└── tests.rs            # editor_view 单元测试集（~2,300 行，#[cfg(test)] mod tests;）
```

### 模块内部依赖流向约束
- `state.rs` 为最底层数据定义，仅依赖 `zeroview_core`、`gpui`、`crate::block_drag`、`crate::mermaid`、`crate::text_input`，不依赖任何兄弟渲染/交互模块。
- `viewport.rs`、`live_line.rs`、`table.rs`、`block_drag_host.rs`、`input.rs`、`blocks/*` 通过 `impl MarkdownEditor` 扩展块各自聚焦一个领域，共享状态仅通过 `state.rs` 中定义的域子状态结构体读写。
- `render.rs` 作为顶层编排者，调用 `viewport` 计算可视窗口，调用 `blocks::render_block` 与 `block_drag_host` 装配画布，并统一调度 `RenderPendingJobs` 后台任务。
- 除 `mod.rs` 显式 `pub use` 的对外契约类型外，所有内部辅助类型和子状态字段一律收紧为 `pub(super)` 或私有。

---

## 6. 阶段一详细设计 D：`MarkdownEditor` 域子状态与对外边界收口

### 6.1 7 个域子状态定义（位于 `editor_view/state.rs`）

| 子状态结构体 | 收拢的现有字段 | 必须提供的生命周期/清理方法 |
| --- | --- | --- |
| `ViewportState` | `scroll_handle`, `pending_scroll`, `pending_mode_anchor`, `last_block_to_child`, `scrollbar_drag`, `rendered_scroll_metrics`, `vlayout`, `vscroll_cover`, `active_outline_idx`, `last_scroll_spy_y`, `pending_typewriter_center`, `typewriter_mount_retries`, `scroll_spy_frame_pending` | `reset_on_reload(&mut self)`（含重置虚拟高度索引与防抖标记）、`set_pending_typewriter_center(&self, bool)` |
| `RenderCacheState` | `line_records`, `html_ast_cache`, `live_shape_cache`, `body_font`, `italic_body_font`, `mono_font` | `refresh_fonts(&mut self, theme, config, text_system)`、`clear_line_records(&self)` |
| `TableState` | `active_cell`, `active_source`, `cell_input`, `drag`, `layout`, `settle`, `frame_pending`, `suppress_cell_click` | `reset_on_reload(&mut self)`、`clear_drag(&mut self)`、`is_editing(&self) -> bool` |
| `MermaidState` | `views`, `active`, `pan` | `reset_on_reload(&mut self)`、`clear_block(&mut self, block_ix)` |
| `BlockDragState` | `drag`, `settle`, `frame_pending`, `did_autoscroll`, `in_cancel_zone`, `grabbed_ix`, `hovered_unit_head`, `hovered_grip_head`, `hovered_grip_range`, `rendered_gap_anim` | `clear_all(&mut self)`、`clear_hover(&mut self)`、`is_dragging(&self) -> bool` |
| `LinkState` | `last_mouse_pos`, `cursor_active`, `modifier_down`, `pending_click`, `press`, `click_consumed` | `reset(&mut self)`、`clear_press(&mut self)` |
| `FindHighlightState` | `matches`, `active_idx` | `set_matches(&mut self, matches)`、`set_active(&mut self, idx)`、`clear(&mut self)` |

收拢后，`MarkdownEditor::reset_layout_after_reload()` 从原先 30 余行分散字段清零简化为依次调用各子状态的 `reset_on_reload()` / `clear_*()`，从结构上杜绝新增字段遗漏清理的问题。

### 6.2 `MarkdownEditor` 精简核心字段与对外受控 API
`MarkdownEditor` 核心字段仅保留文档与基础视图态：
- `pub doc: Document`、`pub focus_handle: FocusHandle`、`pub theme: Theme`、`pub config: AppConfig`、`pub zoom_scale: f32`
- 私有内部态：`marked_range`、`is_selecting`、`preferred_x`、`active_source_block`、`heading_picker_line`、`toggled_html_details`、`stats_in_flight_rev`、`_sub`
- 7 个私有域子状态：`viewport`、`cache`、`table`、`mermaid`、`block_drag`、`links`、`find`

将 `app_state.rs` 与 `sidebar.rs` 原先直接读写 `MarkdownEditor` 裸字段的 4 处外部耦合全部收口为受控方法：

| 原直接访问字段 | 新受控公开 API | 调用方 |
| --- | --- | --- |
| `ed.find_matches` / `ed.active_find_idx` | `find_matches(&self)`、`active_find_idx(&self)`、`set_find_matches(&mut self, matches, active_idx)`、`set_active_find_idx(&mut self, idx)`、`clear_find_matches(&mut self)` | `app_state.rs` |
| `ed.marked_range`（保存前提交 IME 组合态） | `commit_composition_before_save(&mut self, cx) -> bool` | `app_state.rs` |
| `ed.heading_picker_line` | `heading_picker_line(&self) -> Option<usize>`、`set_heading_picker_line(&mut self, line: Option<usize>)` | `app_state.rs` |
| `ed.viewport_active_outline_idx` | `viewport_active_outline_idx(&self) -> Option<usize>` | `app_state.rs`、`sidebar.rs` |

---

## 7. 阶段一详细设计 E：编译期扩展接缝与 `EditorEvent` 协议

### 7.1 `BlockRenderCtx` 与 `LiveLineSpec`
1. **`BlockRenderCtx<'a>`**（位于 `editor_view/blocks/mod.rs`）：
   ```rust
   pub(super) struct BlockRenderCtx<'a> {
       pub block_ix: usize,
       pub block: &'a MarkdownBlock,
       pub is_active: bool,
       pub base_sz: f32,
       pub max_content_w: f32,
       pub body_font: Font,
       pub mono_font: Font,
       pub text_primary: Hsla,
       pub is_empty_doc: bool,
   }
   ```
   `render_block` 在处理完 `ViewMode::Source` 后构造一次 `BlockRenderCtx`，直接按 `BlockKind` 派发：
   - 基础文本块（`BlankLine` / `Frontmatter` / `Heading` / `Paragraph` / `Blockquote` / `ListItem` / `ThematicBreak`）→ `blocks/mod.rs` 各自独立私有渲染函数；
   - 代码与 Mermaid 块（`CodeBlock`）→ `blocks/code.rs`；
   - 媒体与富内容块（`ImageBlock` / `MathBlock` / `HtmlBlock` + 行内图片预览带）→ `blocks/media.rs`；
   - 表格块（`Table`）→ `table.rs`。

2. **`LiveLineSpec`**（位于 `editor_view/live_line.rs`）：
   将原本 11 个位置参数的 `make_live_line(...)` 收敛为带具名字段的 `LiveLineSpec`，配合便捷构造器（如 `LiveLineSpec::plain(...)`），既彻底消除 `clippy::too_many_arguments`，又大幅提升调用点可读性。

3. **面向未来新块类型的扩展方式**：
   后续新增 GitHub Callouts（`BlockKind::Callout`）、脚注定义（`BlockKind::FootnoteDef`）、`[TOC]` 块或可折叠 Frontmatter 卡片时，仅需在 `blocks/` 增加对应的渲染函数并在 `blocks/mod.rs` 的 `match` 派发表挂载 1 行，无需改动 `render.rs`、`viewport.rs`、`input.rs` 或其他块渲染代码。

### 7.2 规范化 `EditorEvent` 向上通信协议
在 `editor_view/state.rs` 中定义轻量变更元数据：
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocumentChangeMeta {
    pub doc_id: u64,
    pub edit_revision: u64,
    pub dirty: bool,
}
```
将 `EditorEvent::DocumentChanged` 升级为 `EditorEvent::DocumentChanged(DocumentChangeMeta)`（其余变体保持不变：`OpenExternalFile`、`Notify`、`OutlineFocusChanged`、`OpenContextMenu`、`OpenCodeLangPicker`、`OpenHeadingLevelPicker`）。
- **价值**：`ZeroViewApp` 收到变更事件时无需再反向读锁 `MarkdownEditor` 获取文档 ID / 修订号 / 脏状态，同时天然为阶段二实现**未保存草稿自动快照（Hot Exit）**提供按 `(doc_id, edit_revision)` 去重防抖的标准事件源。

---

## 8. 迁移顺序、风险控制与验证标准

### 8.1 零回归增量拆分顺序
实施计划将按“先建门禁、再收敛纯模块、最后分片拆大文件”的顺序分批提交，**每一步均保证可编译且全量测试通过**：
1. 独立执行 `cargo fmt --all` 提交（隔离格式 diff）；
2. 清零全仓 71 条 Clippy 告警（`zeroview-core` → `zeroview-workspace` → `zeroview-app`）并升级 `.github/workflows/ci.yml`；
3. 将字体解析逻辑与测试收敛至 `crates/zeroview-app/src/fonts.rs`；
4. 建立 `editor_view/` 目录与 `state.rs`（7 个域子状态 + `DocumentChangeMeta`），完成 `MarkdownEditor` 字段分组与对外 API 收口，并补充域子状态 `reset_on_reload()` / 公开 API 单元测试；
5. 按依赖由底向上逐个抽离模块：`viewport.rs` → `live_line.rs`（含 `LiveLineSpec`）→ `table.rs` → `block_drag_host.rs` → `blocks/{mod,code,media}.rs`（含 `BlockRenderCtx`）→ `input.rs` → `render.rs` → `tests.rs`；
6. 最终全量验证（`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`bash scripts/version.sh check`）。

### 8.2 测试与验收清单
- **零回归基线**：全部既有 **286 项单元测试**（含 `zeroview-app` 的 136 项）持续通过。
- **新增架构契约测试**：
  - 域子状态重置契约测试（验证 `ViewportState` / `TableState` / `MermaidState` / `BlockDragState` / `LinkState` / `FindHighlightState` 在 `reset_on_reload` / `clear_all` 后所有临时交互态清零且保留持久配置/缓存边界）；
  - `MarkdownEditor` 受控公开 API 边界测试（`set_find_matches` / `clear_find_matches`、`set_heading_picker_line`、`DocumentChangeMeta` 载荷一致性）；
  - 字体收敛测试全部在 `fonts::tests` 下通过。
- **体量与静态质量验收**：
  - `cargo fmt --all -- --check` 退出码 `0`；
  - `cargo clippy --workspace --all-targets -- -D warnings` 0 errors / 0 warnings；
  - `editor_view/` 下单生产代码文件不超过 1,800 行，不再存在万行巨型文件；
  - `git grep` 确认 `editor_view/` 内零引用 `ZeroViewApp`、`panels`、`sidebar`。
