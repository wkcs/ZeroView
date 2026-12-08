# ZeroView 架构设计文档

> **基线版本**：`v0.2.0`（Rust Edition 2024 · `gpui = "0.2.2"` · 5-Crate 工作区）

ZeroView 是一款基于 **纯 Rust + GPUI** 构建的跨平台（Windows / macOS / Linux）Markdown 编辑与阅读桌面应用，目标是在极低内存占用与瞬时启动响应的前提下，提供近似 Typora 的无缝即时渲染写作体验。

---

## 1. 核心设计原则

1. **纯 Rust + GPUI 零 WebView 架构**
   UI 直接运行在 GPUI GPU 加速渲染管线上（Windows: Direct3D 11 + DirectWrite；macOS: Metal + CoreText；Linux: Blade/Vulkan + Cosmic-Text），无 Electron / Chromium 进程与 JS 运行时开销；图标、内置主题、语法高亮定义与数学排版均编译期内嵌或由纯 Rust 原生实现。
2. **单一文档真源（Single Source of Truth）**
   文档正文统一保存在 `zeroview_core::TextBuffer`（底层为 `ropey::Rope`），支持百万字符级文档 $O(\log N)$ 编辑、事务合并式无限撤销/重做与 $O(1)$ 零拷贝 `rope_snapshot()` 快照。**即时渲染模式（`ViewMode::LivePreview`）** 与 **源码模式（`ViewMode::Source`）** 共享同一份 `Document` 实例，切换时零重解析开销、光标与选区无缝保留。
3. **内核与 UI 严格解耦**
   Markdown/GFM/HTML/LaTeX 解析、增量块与大纲更新、即时渲染映射、智能输入与 HTML→Markdown 转换、GFM 表格模型、字数统计、查找替换与 Quick Open 排序、拖拽重排规划、主题体系、工作区目录树/文件监听/全文检索以及 HTML/PDF/Pandoc 导出全部位于 4 个无头（Headless）纯 Rust crate 中，不引入 GPUI 依赖，可独立进行跨平台编译与单元测试。
4. **双 `Entity` 根 + 域子状态 + 无头 `*Core` 状态机**
   - 全应用保持**窗口级 `ZeroViewApp`** 与**文档级 `MarkdownEditor`** 两个核心 GPUI `Entity` 根（仅输入框原语 `SimpleTextInput` 与独立图表窗口 `MermaidPreview` 作为独立叶子 `Entity`），不将标题栏、侧边栏、弹窗或各个 Markdown 块拆分为碎片 `Entity` 树，从结构上保障虚拟滚动几何、跨块拖拽、模态互斥与统一 IME 选区的完整性。
   - `ZeroViewApp` 内部收拢为 **6 个域子状态**（`WorkspaceSyncState`、`FindBarState`、`QuickOpenState`、`GlobalSearchState`、`SidebarUiState`、`OverlayState`）；`MarkdownEditor` 内部收拢为 **7 个域子状态**（`ViewportState`、`RenderCacheState`、`TableState`、`MermaidState`、`BlockDragState`、`LinkState`、`FindHighlightState`），严禁向顶层对象平铺孤立裸字段。
   - 凡持有 GPUI 句柄的域子状态，均将纯数据状态转移收拢在可 `Default` 构造的**无头 `*Core` 状态机**（`FindBarCore`、`QuickOpenCore`、`GlobalSearchCore`、`OutlineDragState`、`OverlayCore`）中，并通过 `Deref` / `DerefMut` 保持壳层调用简洁与 100% 无窗口可测性。

---

## 2. Workspace 5-Crate 分层与单向依赖图

### 2.1 Crate 依赖关系（以 `Cargo.toml` 为准）

| Crate | 定位 | 工作区内部依赖 | 关键外部依赖 |
| --- | --- | --- | --- |
| `zeroview-core` | 无头文档内核与编辑/渲染状态机 | 无 | `ropey`、`regex`、`encoding_rs`、`unicode-segmentation`、`unicode-width`、`serde` |
| `zeroview-theme` | 主题 Schema 与内置/自定义 TOML 加载 | 无 | `serde`、`toml`、`thiserror` |
| `zeroview-workspace` | 工作区配置、目录树、监听与全文检索 | `zeroview-core` | `notify`、`trash`、`directories`、`smol`、`toml`、`libc`（Unix） |
| `zeroview-export` | 导出管线、资源解析与共享语法高亮集 | `zeroview-core`、`zeroview-theme` | `pulldown-cmark`、`syntect`、`two-face`、`image`、`thiserror` |
| `zeroview-app` | GPUI 桌面应用与全套可视化渲染交互 | 上述全部 4 个 crate | `gpui = "0.2.2"`、`arboard`、`rfd`、`ureq`、`resvg`/`usvg`、`mermaid-rs-renderer`、`syntect` |

### 2.2 架构分层与单向依赖图

```mermaid
flowchart TD
    subgraph AppCrate["zeroview-app（GPUI 桌面应用层）"]
        Shell["应用壳层 · main.rs / app_state/ / panels/ / sidebar/"]
        Editor["编辑引擎层 · editor_view/（含 blocks/） / block_drag.rs"]
        Render["富内容与图表渲染 · html_render/ / math_render.rs / mermaid*.rs"]
        Infra["应用基础原语 · actions.rs / fonts.rs / icons.rs / image_fast.rs / io_pool.rs / syntax.rs / text_input.rs / theme_ext.rs / ui_scale.rs"]
    end

    subgraph HeadlessCrates["无头纯 Rust 核心层（零 GPUI 依赖）"]
        Export["zeroview-export"]
        Workspace["zeroview-workspace"]
        Theme["zeroview-theme"]
        Core["zeroview-core"]
    end

    Shell -->|"仅经受控公开 API 与 EditorEvent"| Editor
    Shell --> Render
    Shell --> Infra
    Editor --> Render
    Editor --> Infra
    Render --> Infra

    Shell --> Workspace
    Shell --> Export
    Shell --> Theme
    Shell --> Core

    Editor --> Workspace
    Editor --> Export
    Editor --> Theme
    Editor --> Core

    Render --> Export
    Render --> Theme
    Render --> Core
    Infra --> Export
    Infra --> Workspace
    Infra --> Theme
    Infra --> Core

    Export --> Theme
    Export --> Core
    Workspace --> Core
```

### 2.3 架构单向红线（CI / 静态扫描不可违背）

1. **编辑引擎单向红线**：`crates/zeroview-app/src/editor_view/` 严禁引用 `ZeroViewApp`、`crate::app_state`、`crate::panels` 或 `crate::sidebar`；编辑器向上通知壳层的唯一合法途径是发射 `EditorEvent`（如 `DocumentChanged(DocumentChangeMeta)`、`OutlineFocusChanged`、`OpenContextMenu`、`OpenCodeLangPicker`、`OpenHeadingLevelPicker` 等）。
2. **HTML 渲染器单向红线**：`crates/zeroview-app/src/html_render/` 严禁反向引用 `crate::app_state`、`crate::panels`、`crate::sidebar` 或 `crate::editor_view`；链接跳转通过 `LinkClickHandler` 回调由调用方注入，`<details>` 状态切换与远程图片重试重绘则通过 `render_block_nodes` 的泛型宿主回调与弱引用视图上下文向宿主转发（内部以 `DetailsToggleHandler` 与 `NotifyHandler` 封装）。

---

## 3. 核心目录架构地图

### 3.1 无头核心层与资产配置

```text
ZeroView_2/
├── assets/themes/                  # 编译期内嵌的 11 款 TOML 主题预设
├── scripts/
│   ├── version.sh                  # Unix/macOS 统一版本管理脚本（current/check/bump/notes）
│   ├── version.ps1                 # Windows PowerShell 对等版本管理脚本
│   ├── package.sh / package.ps1    # 三平台打包构建脚本
├── .github/workflows/ci.yml        # 三平台 CI 质量与测试门禁
└── crates/
    ├── zeroview-core/
    │   ├── src/
    │   │   ├── lib.rs              # 纯模块声明与 pub use 重导出（62 行）
    │   │   ├── buffer.rs           # ropey::Rope 缓冲封装、UTF-16 映射、Selection 与 IME 组合会话
    │   │   ├── document.rs         # Document 状态机、原子写盘、两阶段大文件打开、外部变更与快照
    │   │   ├── markdown.rs         # 零拷贝游标块解析器与行内跨度解析
    │   │   ├── instant_render.rs   # 光标上下文显隐投影（ProjectedLine）与双向偏移映射
    │   │   ├── layout_index.rs     # 基于 Fenwick 树的 VirtualHeightIndex O(log N) 高度索引
    │   │   ├── outline.rs          # 大纲提取、增量更新、筛选与折叠偏移重映射
    │   │   ├── html.rs             # HTML 块识别与安全有限深度 AST 解析（MAX_HTML_NESTING_DEPTH）
    │   │   ├── html_to_md.rs       # 富文本 HTML 转 Markdown 与粘贴 URL 检测
    │   │   ├── math.rs             # LaTeX AST 解析器与行内 Unicode 公式映射
    │   │   ├── reorder.rs          # 大纲章节与正文内容块拖拽重排规划与选区规范化
    │   │   ├── search.rs           # Rope 查找/正则捕获组替换与 Quick Open 模糊评分
    │   │   ├── smart_edit.rs       # 自动配对、围栏自动闭合、缩进升降级与语义跳转
    │   │   ├── stats.rs            # 中英文词数、字符、行数、段落与阅读时长统计
    │   │   └── table_edit.rs       # GFM 表格解析、对齐、增删改查与格式化
    │   └── tests/
    │       ├── core_integration.rs # 单测试二进制入口（挂载 core/ 下 5 域 74 项公共 API 测试）
    │       ├── core/
    │       │   ├── document_io.rs      # 文档编解码、原子保存、冲突检测与两阶段加载（15 项）
    │       │   ├── editing_ime.rs      # IME 组合态、UTF-16、智能输入、HTML 智能粘贴（19 项）
    │       │   ├── instant_render.rs   # 即时渲染投影、公式/HTML/图片/徽章解析与切片（16 项）
    │       │   ├── search_replace.rs   # 查找替换、正则捕获组、Quick Open 排序与统计（12 项）
    │       │   └── reorder_table.rs    # GFM 表格操作、大纲折叠与块/章节搬移（12 项）
    │       ├── incremental_reparse.rs  # 增量重解析与全量重解析随机差分测试
    │       └── perf_probe.rs           # 大文件基准性能探针（默认 #[ignore]）
    ├── zeroview-theme/src/             # lib.rs、presets.rs（11 款内置 + 用户目录覆盖）、schema.rs
    ├── zeroview-workspace/src/         # lib.rs、config.rs、file_tree.rs、watcher.rs、workspace_search.rs
    └── zeroview-export/src/            # lib.rs、html.rs、pdf.rs、pandoc.rs、assets.rs、syntax_bundle.rs
```

### 3.2 桌面应用层（`crates/zeroview-app/src/`）

| 区域 | 模块文件 | 核心职责 |
| --- | --- | --- |
| **入口与原语** | `main.rs` | CLI 参数解析（`--version` / `-V` / `--` 透传）、多窗口启动、安全退出分发与全局 Action 绑定 |
| | `actions.rs` | GPUI Action 定义、三平台菜单构造与平台自适应 `ShortcutHint` 快捷键真源 |
| | `fonts.rs` | 全应用统一字体解析与回退策略（`resolve_body_font` / `resolve_mono_font` / `italic_font` 及 macOS `PingFang` PostScript 规整） |
| | `io_pool.rs` | 分级异步线程池（交互 I/O / 后台 I/O / CPU 计算）、无锁 `CancelToken` 与常驻后台文件监听服务 |
| | `icons.rs` / `text_input.rs` / `theme_ext.rs` / `ui_scale.rs` | 编译期内嵌 SVG/PNG 图标资产（`ZeroViewAssets`）、通用单/多行输入框原语、主题色转换与 macOS UI 缩放 |
| **编辑引擎 (`editor_view/`)** | `mod.rs` / `state.rs` / `tests.rs` | `MarkdownEditor` 结构体宿主、7 个域子状态、受控公开 API、`DocumentChangeMeta`、`EditorEvent` 协议与引擎单元测试 |
| | `viewport.rs` / `live_line.rs` | 虚拟滚动布局估算、Scroll Spy、打字机居中；`LiveLineSpec` / `LiveLineElement` 单行排版与 FIFO 缓存 |
| | `input.rs` / `ime_clipboard.rs` | 键盘/鼠标导航选区、链接/锚点跳转、右键菜单请求、文件拖放；IME 事务集成与智能粘贴/复制 |
| | `table.rs` / `block_drag_host.rs` / `render.rs` | GFM 表格双视图与行列拖拽排序；左槽块拖拽集成与双空槽动画；顶层画布装配与帧末任务派发 |
| | `blocks/{mod.rs,code.rs,media.rs}` | `BlockRenderCtx` 按 `BlockKind` 编译期派发文本块、代码块/Mermaid 卡片、公式/HTML/图片块渲染 |
| **外围渲染引擎** | `html_render/{mod,inline_markup,blocks,media_table,rich_inline,badges,tests}.rs` | HTML 块与富行内混排引擎、表格细胞 `<br>` 拆行、本地/远程图片尺寸解析与 `shields.io` 离线胶囊降级 |
| | `math_render.rs` / `mermaid.rs` / `mermaid_window.rs` | 原生 GPUI 基线对齐 LaTeX 数学公式元素；Mermaid SVG→位图双级 FIFO 缓存与独立缩放平移窗口 |
| | `image_fast.rs` / `syntax.rs` / `block_drag.rs` | 本地图片探测、远程/`data:` 图片独立拉取池与内存/磁盘双层 LRU；共享 `two-face` 异步语法高亮；双空槽总高守恒动画 |
| **应用壳层 (`app_state/`)** | `mod.rs` / `state.rs` / `tests.rs` | `ZeroViewApp` 结构体、初始化预热、焦点消费、配置防抖落盘；6 域子状态、无头 `*Core`、Esc 裁决机与壳层单元测试 |
| | `tabs.rs` / `export.rs` | 标签页管理、两阶段大文件加载、批量异步保存/退出、磁盘重载与 4 文档生命周期钩子；轻量 `ExportPayload` 导出链路 |
| | `search.rs` / `workspace_sync.rs` | 文档内查找/替换、工作区全局搜索、Quick Open 索引排序；三通道文件监听事件循环、自动保存与目录树 CRUD |
| | `overlays.rs` / `outline_drag.rs` | 模态/浮层统一开关网关、主题与字体切换、全局 Action 派发与 Esc 执行；侧栏动画/拖宽与大纲整行拖拽宿主 |
| **面板与侧边栏** | `panels/{mod,chrome,find_bar,top_menu,context_menus,pickers,modals,tests}.rs` | 标题栏、标签栏、状态栏、冲突横幅、查找替换浮条、非 macOS 顶栏菜单、动态右键菜单、语言/标题/字体/Quick Open 选择器、偏好设置与确认弹窗 |
| | `sidebar/{mod,files,outline,search,tests}.rs` | 侧边栏三页签统一外壳（文件树行内编辑与拖放移动 / 大纲筛选与拖动重排 / 工作区全局搜索虚拟列表） |

---

## 4. 关键运行时机制与工程不变量

### 4.1 即时渲染与大文件两阶段只读加载

1. **上下文语法显隐映射**：`zeroview-core::instant_render` 根据当前选区/光标精确判定行内语法区间是否处于编辑态，在折叠 Markdown 标记与展示源码之间平滑切换，并维护无损的 `DisplayOffset <-> BufferByteOffset` 偏移段表，确保鼠标点击、拖拽选区与中文 IME 候选框定位精确对齐。超长单行受 `INLINE_PARSE_MAX_BYTES` 与 `DISPLAY_LINE_MAX_BYTES` 保护以防止极端长行阻塞排版。
2. **大文件两阶段只读秒开**：
   - 文件体积小于 `STAGED_OPEN_THRESHOLD_BYTES`（**4 MiB**）时直接完整读取并解析。
   - 达到或超过阈值时，`Document::open_file_staged` 仅读取前 `STAGED_OPEN_PREVIEW_BYTES`（**256 KiB**）按 UTF-8/换行安全边界裁剪后毫秒级呈现实用首屏，并设置 `doc.is_loading_full = true`。
   - **只读保护不变量**：在 `is_loading_full == true` 期间，核心层与壳层全面禁止正文编辑、格式化、查找替换、块/大纲拖拽重排与写盘保存，避免未完整加载的文档在覆盖写入磁盘时被截断。
   - 后台通过低优 I/O 池（`run_background_io`）读取全盘字节并交由专用 CPU 计算池（`run_compute`）解析 `ParsedDiskSnapshot`，完成后在 UI 主线程通过 `finish_staged_load` 执行 $O(1)$ 快照切换并解除只读保护；若用户此前点击过全局搜索命中行且落在预览区之外，随即自动消费 `pending_jump_by_doc_id` 完成定位。
3. **分级线程池隔离**：`io_pool.rs` 物理隔离高优交互 I/O 池（`zv-io-hi`，4 线程）、低优后台 I/O 池（`zv-io-bg`，2 线程，避免大目录扫描/巡检在 Samba/NAS 盘打满连接或饿死打开/保存交互）、CPU 计算池（`zv-cpu`，2–6 线程）与常驻文件监听控制线程（`zv-watcher-ctl` / `zv-watcher-fwd`）；`image_fast.rs` 额外维护独立的 4 线程远程图片拉取池。超过 `STATS_ASYNC_THRESHOLD_BYTES`（**128 KiB**）的字数统计与全文查找替换自动调度至计算池异步执行。

### 4.2 互斥模态弹窗、单一焦点仲裁与 10 级 Esc 裁决机

1. **类型级模态互斥（`ActiveModal`）**：
   窗口级弹窗收敛为单个枚举 `ActiveModal`（`ReloadConfirm`、`CloseConfirm`、`DeleteConfirm`、`About`、`Preferences { font_picker: Option<FontPickTarget> }`、`QuickOpen`），在编译期杜绝多模态叠压与字体选择器状态残留。所有弹出入口统一经由 `ZeroViewApp::open_modal` / `close_modal` 网关执行：自动清理进行中的拖拽会话、收起顶层 `ActivePopover` 并中止失活的 `QuickOpen` 后台扫描。
2. **准入守卫（`ModalActionGuard`）**：
   全局操作调用 `allow_action_closing_non_confirm_modal` 查验当前状态：`Proceed` 直接放行；处于 `About` / `Preferences` / `QuickOpen` 时返回 `CloseNonConfirmAndProceed` 先干净关闭再执行；处于 3 类破坏性/丢弃确认弹窗（`is_confirm() == true`）时返回 `BlockConfirmModal` 严格拦截。
3. **单一焦点仲裁（`PendingFocusTarget`）**：
   合并历史双焦点标记为单一槽位 `OverlayCore::pending_focus: Option<PendingFocusTarget>`（`WindowBody`、`Editor`、`Find`、`Replace`、`CodeLangPicker`、`HeadingLevelPicker`），后写覆盖前写并在渲染帧首由 `apply_pending_focus` 统一消费；`request_editor_focus_if_idle` 在确认模态、浮层或查找条可见时拒绝抢占焦点。
4. **10 级纯函数 Esc 裁决机（`decide_escape_action`）**：
   `app_state/state.rs` 将窗口快照 `EscapeContext` 纯函数映射为唯一动作，按严格优先级依次收口：
   `CancelOutlineDrag` → `CancelEditorBlockDrag` → `CloseFontPicker` → `CloseQuickOpen` → `CloseModal` → `DismissPopover` → `CancelSidebarInlineEdit` → `CloseFindBar` → `FocusEditorFromSidebarInput` → `ClearEditorActiveModes`。

### 4.3 动画帧单飞防重入与异步防过期

1. **`frame_pending` 单飞守卫**：
   `BlockDragState::frame_pending`、`TableState::frame_pending`、`OutlineDragState::frame_pending` 以及 `ViewportState::scroll_spy_frame_pending` 用于保障同一类逐帧动画/滚轮侦听在 `window.on_next_frame` 队列中至多存在一个在飞回调。拖拽状态清理方法（`BlockDragState::clear_all`、`OutlineDragState::clear_active`、`TableState::reset_on_reload`）**故意保留**在途 `frame_pending`，仅由已排期的回调自身在执行时归零，彻底杜绝同帧重开拖拽时并发启动第二个动画循环。
2. **`CancelToken` + `generation` 异步防过期**：
   所有异步检索、目录扫描、监听切根、防抖落盘与图片/图表重栅格化任务，均在派发前递增对应代际号（`FindBarCore::generation`、`QuickOpenCore::generation`、`GlobalSearchCore::generation`、`WorkspaceSyncState::tree_scan_generation` / `watcher_generation`、`ZeroViewApp::config_save_generation`、`MermaidPreview::epoch`），并在耗时路径搭配无锁 `CancelToken`（`Arc<AtomicBool>`，应用于 Quick Open 扫描、全局搜索及 `staged_load_cancels` 大文件二阶段加载）；任务恢复 UI 线程时双检代际与取消态，避免迟到结果污染当前会话。

### 4.4 macOS 主线程限制下的无头单元测试分层与三平台 CI 门禁

1. **macOS 主线程约束与无头测试策略**：
   在 macOS 上，GPUI 窗口与平台输入法/键盘布局查询（如 AppKit / TSM 的 `TISCopyCurrentKeyboardInputSource`）强制要求运行在主线程上，而 `cargo test` 默认在子线程并发执行测试函数，直接拉起 `gpui::Application` 或 `TestAppContext` 会在无头 Runner 或子线程中触发中止异常。为此，ZeroView 将所有核心算法、文件树/监听分类、导出管线、字体平台映射、Esc 裁决机、模态互斥、焦点仲裁、拖拽几何与动画步进全部提炼为不启动窗口事件循环的纯 Rust 状态机与纯函数，使全工作区测试在无显示服务器的 CI 环境稳定并行通过。
2. **三平台 CI 强制门禁（`.github/workflows/ci.yml`）**：
   每次向 `main` 推送或发起 PR，均在 `ubuntu-latest`、`macos-latest`、`windows-latest` 三个系统矩阵并行执行 4 道刚性门禁：
   - 版本号与变更日志一致性校验：`bash scripts/version.sh check` / `.\scripts\version.ps1 check`
   - 代码格式门禁：`cargo fmt --all -- --check`
   - 静态分析零告警：`cargo clippy --workspace --all-targets -- -D warnings`（禁止顶层 `#![allow(clippy::...)]` 掩盖问题）
   - 全工作区单元测试与集成测试：`cargo test --workspace`（全仓 307 项测试全绿，含 `zeroview-core` `core_integration` 74 项公共 API 测试与 `zeroview-app` 155 项无头 UI 契约/状态机测试；另有 2 项大文件/性能 `#[ignore]` 用例）

---

## 5. 当前功能矩阵（按源码实况核对）

| 模块领域 | 已落地能力（均已集成至主干并有测试/实现支撑） |
| --- | --- |
| **编辑内核与模式** | 无缝即时渲染与源码模式切换（`⌘/` / `Ctrl+/`）、`ropey::Rope` 缓冲、事务合并无限 Undo/Redo、事务式 IME 预编辑与 UTF-16 双向同步、`VirtualHeightIndex` 虚拟滚动、4MB+ 大文件两阶段只读秒开、外部修改/删除冲突检测与强刷重载 |
| **格式、智能输入与剪贴板** | `⌘B/I`（粗体/斜体）、`⌘1..6/0`（标题/正文）、行内代码、删除线、高亮、链接、引用、有序/无序/任务列表、代码块、公式块、表格、分割线；括号/引号/标记自动配对与选区包裹/跳过/成对退格；围栏自动闭合与多行 `Tab`/`Shift+Tab` 缩进升降级；`Shift+Enter` 软换行；标题左侧 `H1`–`H6` 悬浮级别选择器；HTML 智能粘贴转 Markdown（含代码块保护）、选字贴 URL 自动成链、纯文本粘贴与复制为纯文本/HTML；专注模式（`F8`）与居中打字机模式（`F9`） |
| **拖拽重排与表格交互** | 正文左槽 `⋮⋮` 内容块拖动手柄（语义块归并、跨块选区扩展、双空槽挤压让位动画、单步撤销）；侧边栏大纲整行拖动重排（三段式落点指示、自动滚动、子树级别重映射与折叠状态保持）；GFM 表格单元格内编辑、Tab 导航、行列增删及行列拖拽排序 |
| **导航、侧边栏与全局检索** | 可折叠/拖宽三页签侧边栏（文件树 / 实时大纲含关键词筛选与 Scroll Spy / 工作区全局搜索）；Quick Open（`⌘P`/`Ctrl+P` 模糊匹配打分 + 最近文件加权）；浮动查找替换栏（`⌘F`/`Ctrl+F`、`⌘⌥F`/`Ctrl+H`，大小写/全字/正则捕获组/大文档异步替换）；工作区全局搜索（`⌘⇧F`/`Ctrl+Shift+F`，未保存内存文档优先 + 精确字节跳转）；三通道防抖目录监视、文件树行内新建/重命名/拖放移动与两段式回收站删除；多标签页管理、批量关闭保存确认、原生（macOS）与自绘（Windows/Linux）顶栏菜单及编辑器动态右键菜单 |
| **媒体、公式、图表与 HTML** | 剪贴板截图与文件拖放自动保存至自定义目录（支持 `${filename}.assets`）；本地图片快探与动画帧限流；远程 `http(s)://` 与 `data:` 图片（独立拉取池、内存/磁盘双层 LRU、重定向/压缩炸弹防护、失败重试）；HTML 块与富行内混排（`<details>` 折叠、表格、`<img>` 尺寸/`zoom`、`<br>`、`<sub>`/`<sup>`、`shields.io` 离线胶囊回退）；`two-face`/`syntect` 共享现代代码高亮（行号列虚拟化与可搜索语言选择器）；原生 GPUI LaTeX 数学公式元素 + 行内 Unicode 投影；Mermaid SVG→位图缓存卡片与独立缩放平移窗口 |
| **主题、字体与偏好设置** | 11 款内置 TOML 主题（亮色：`github`、`vue`、`newsprint`、`gothic`、`pixyll`、`whitey`、`solarized-light`；暗色：`night`、`solarized-dark`、`nord`、`cobalt`）+ 用户目录 `.toml` 自定义扩展；一体化偏好设置弹窗（系统正文字体/代码字体搜索选择器与平台原生级联回退、字号、行高、栏宽、自动保存、代码行号、拖放复制图片、图片保存目录） |
| **导出、CLI 与版本管理** | 轻量化后台导出管线（HTML / Pandoc 仅快照 `Rope` 与标题）；主题化独立 HTML 导出；无头 Chromium/Edge 打印优先 + 纯 Rust PDF 1.4 兜底导出；Pandoc 多格式桥接；CLI `zeroview --version` / `-V` / `--` 路径隔离；`scripts/version.sh` 与 `scripts/version.ps1` 全仓版本同步与 `CHANGELOG.md` 校验/提取 |

---

## 6. 已落地的三大演进扩展锚点

三阶段架构打底已在编译期与模块边界处预留三大后续演进锚点（严守 YAGNI 原则，仅落地干净接缝而不预埋未接线业务实现）：

1. **Hot Exit 未保存草稿快照与崩溃恢复 → [app_state/tabs.rs](crates/zeroview-app/src/app_state/tabs.rs)**
   已将标签页全部内容演进收敛至 4 个文档生命周期单点钩子：
   - `on_editor_document_changed(&mut self, ed, meta: DocumentChangeMeta, cx)`（由 `EditorEvent::DocumentChanged(meta)` 统一路由，携带 `(doc_id, edit_revision, dirty)` 防抖键）；
   - `on_document_saved(&mut self, doc_id)`（覆盖手动保存、另存为、批量异步保存及 `workspace_sync.rs` 自动保存成功路径）；
   - `on_document_force_reloaded(&mut self, doc_id)`（磁盘强制全量重载覆盖本地缓冲时清理旧草稿）；
   - `on_tab_removed(&mut self, doc_id)`（关闭标签页与删除关联文件时统一回收）。
   后续实现 Hot Exit 仅需在这 4 个单点钩子挂载防抖草稿落盘与清理逻辑，即可确保任何编辑、保存、重载与关闭路径零遗漏。
2. **工作区跨文件批量替换 → [app_state/search.rs](crates/zeroview-app/src/app_state/search.rs) + `GlobalSearchState`**
   `GlobalSearchCore` / `GlobalSearchState`（`app_state/state.rs`）与 `app_state/search.rs` 已封装完整的工作区扫描配置、选项校验、代际防抖、`CancelToken`、`Rope` 快照优先匹配及文件级/行级命中快照，`sidebar/search.rs` 已独立承接交互视图。后续落地跨文件批量替换只需在 `GlobalSearchState` 扩展替换目标与勾选集，并在 `app_state/search.rs` 复用 `zeroview_core::replace_all_in_rope` 与 `io_pool` 写盘通道及同步刷新已打开标签页。
3. **扩展导出格式与独立排版管线 → [app_state/export.rs](crates/zeroview-app/src/app_state/export.rs) + `zeroview-export`**
   `app_state/export.rs` 通过 `ExportKind` 与 `ExportPayload`（HTML/Pandoc 仅传轻量 `Rope` 快照，富排版路径传完整 `Document`）隔离了主线程文档访问与后台阻塞导出管线；新增导出格式或富排版 PDF 渲染后端时，仅需在 `zeroview-export` 新增纯 Rust 后端并在 `ExportKind` / `ExportPayload` 挂载枚举分支即可复用全套对话框、异步池与错误通知链路。
   *(附注：若后续新增 GitHub Callouts、脚注或 `[TOC]` 等块级语法类型，编辑引擎侧已预留 `editor_view/blocks/mod.rs` 的 `BlockRenderCtx` 与 `BlockKind` 编译期派发接缝，仅需增量挂接渲染分支。)*
