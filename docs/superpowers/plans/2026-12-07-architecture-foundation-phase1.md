# ZeroView 架构打底（阶段一：工程门禁 + 编辑引擎解耦）实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在零行为回归前提下，清零全仓 Clippy 告警并升级三平台 CI 质量门禁，统一全应用字体解析策略至 `crate::fonts`，并将 14,006 行的 `editor_view.rs` 拆解为职责清晰、单文件 ≤ 1,800 行的 `editor_view/` 目录模块与 7 个高内聚域子状态，同时落地 `BlockRenderCtx` / `LiveLineSpec` 扩展接缝与 `EditorEvent::DocumentChanged(DocumentChangeMeta)` 规范。

**Architecture:** 保持现有 5-crate 工作区与 `gpui 0.2.2` 单 `Entity` 根不变；按“格式隔离提交 → 全仓 Clippy 清零与 CI 门禁 → 字体策略收敛 → `editor_view/state.rs` 域子状态与对外 API 收口 → 由底向上逐模块拆解 `viewport` / `live_line` / `table` / `block_drag_host` / `blocks/{mod,code,media}` / `input` / `render` / `tests`”的顺序分 9 个原子任务推进，每步保持全工作区编译通过且 286+ 测试全绿。

**Tech Stack:** Rust Edition 2024（workspace: `zeroview-core`、`zeroview-theme`、`zeroview-workspace`、`zeroview-export`、`zeroview-app`）、GPUI `0.2.2`、零新增第三方 crate。

## Global Constraints

- 所有对话、文档、代码注释及 commit 信息均使用中文。
- 零新增第三方 crate 依赖；保持 `gpui = "0.2.2"` 不变；保持 5-crate 工作区结构不变。
- `MarkdownEditor` 保持单一 GPUI `Entity` 根，不拆分为多 Entity 组件树。
- 单向依赖铁律：`editor_view/` 严禁引用 `ZeroViewApp`、`panels`、`sidebar` 中任何符号，向上通信唯一通道为 `EditorEvent`。
- 不在阶段一修改 `app_state.rs` / `panels.rs` / `html_render.rs` / `sidebar.rs` 的文件拆分结构（仅适配 Clippy 告警与 `MarkdownEditor` 收口后的公开 API / `EditorEvent` 载荷）。
- 禁止使用全局 `#![allow(clippy::...)]` 掩盖静态告警；最终必须满足 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 与 `bash scripts/version.sh check` 全部退出码 `0`。
- `editor_view/` 下每个生产代码文件控制在 1,800 行以内（独立 `tests.rs` 不计入生产文件红线）。
- 严格遵循 TDD（凡新增子状态契约、公开 API 与事件载荷均先写失败测试 → 验证失败 → 实现 → 验证通过 → 提交）。
- 参考设计规格：[docs/superpowers/specs/2026-12-07-architecture-foundation-phase1-design.md](file:///Volumes/nick-disk/projects/tools/ZeroView_2/docs/superpowers/specs/2026-12-07-architecture-foundation-phase1-design.md)。

---

## 文件职责映射

- Modify: `.github/workflows/ci.yml` — 升级三平台 CI 门禁（`fmt`、`clippy -D warnings`、`cargo test --workspace`）。
- Modify: `crates/zeroview-core/src/{buffer.rs,document.rs,html.rs,instant_render.rs,layout_index.rs,lib.rs,markdown.rs,table_edit.rs}` — 清零 28 条 Clippy 告警（`TextBuffer::from_text`、`LineProjectionOpts` 等）。
- Modify: `crates/zeroview-workspace/src/file_tree.rs` — 清零 3 条 Clippy 告警。
- Modify: `crates/zeroview-app/{build.rs,src/app_state.rs,src/block_drag.rs,src/html_render.rs,src/image_fast.rs,src/math_render.rs,src/mermaid.rs,src/panels.rs,src/sidebar.rs,src/syntax.rs,src/text_input.rs}` — 清零应用层 Clippy 告警，并在 `app_state.rs` / `sidebar.rs` 切换为调用 `MarkdownEditor` 受控公开 API 与 `EditorEvent::DocumentChanged(DocumentChangeMeta)`。
- Modify: `crates/zeroview-app/src/fonts.rs` — 承接 `user_font`、`resolve_body_font`、`resolve_mono_font` 及对应单测，成为全应用字体回退策略单一真源。
- Replace: `crates/zeroview-app/src/editor_view.rs` → 目录模块 `crates/zeroview-app/src/editor_view/`：
  - Create: `crates/zeroview-app/src/editor_view/mod.rs` — 模块声明、公开重导出、`MarkdownEditor` 结构体定义、生命周期（`new` / `apply_theme` / `reset_layout_after_reload` / 磁盘重载与两阶段加载）与受控公开 API。
  - Create: `crates/zeroview-app/src/editor_view/state.rs` — 7 个域子状态结构（`ViewportState` / `RenderCacheState` / `TableState` / `MermaidState` / `BlockDragState` / `LinkState` / `FindHighlightState`）、`RenderPendingJobs`、`DocumentChangeMeta`、`EditorEvent` 及浮层请求快照类型。
  - Create: `crates/zeroview-app/src/editor_view/viewport.rs` — `HeightEstimateCtx`、`VirtualScrollModel`、`WindowBlockMap`、`ScrollbarGeometry`、`ModeSwitchAnchor`、Scroll Spy、打字机居中与垂直滚动条渲染。
  - Create: `crates/zeroview-app/src/editor_view/live_line.rs` — `FifoMap`、`LiveShapeKey`、`CachedShapedLine`、`LiveLineSpec`、`LiveLineElement`（`request_layout` / `prepaint` / `paint`）、代码/行内高亮 Run 构建与坐标命中。
  - Create: `crates/zeroview-app/src/editor_view/table.rs` — `ActiveTableCell` / `ActiveTableSource` / `TableDrag` / `TableSettle` / `TableLayoutInfo` / `SlotProbe`、单元格编辑导航、行列增删、可视化表格与源码卡片渲染。
  - Create: `crates/zeroview-app/src/editor_view/block_drag_host.rs` — 左槽块级拖拽集成（悬停保活、拖拽事件路由、滚轮协同、自动滚动、幽灵浮层、双空槽绘制与 `BlockHandleGate`）。
  - Create: `crates/zeroview-app/src/editor_view/blocks/mod.rs` — `BlockRenderCtx`、`BlockRowDecoration`、`render_block` 派发与基础文本块渲染（`BlankLine` / `Frontmatter` / `Heading` / `Paragraph` / `Blockquote` / `ListItem` / `ThematicBreak`）。
  - Create: `crates/zeroview-app/src/editor_view/blocks/code.rs` — `CodeBlock`（行号虚拟化、语言按钮）与 Mermaid 卡片交互渲染。
  - Create: `crates/zeroview-app/src/editor_view/blocks/media.rs` — `ImageBlock`、行内多图并排预览带、`MathBlock`、`HtmlBlock` 渲染与图片目录/URL/Slug 辅助函数。
  - Create: `crates/zeroview-app/src/editor_view/input.rs` — 键盘导航/编辑/格式化、智能剪贴板、鼠标点击拖选、`Focusable` + `EntityInputHandler`（IME）与链接激活。
  - Create: `crates/zeroview-app/src/editor_view/render.rs` — `impl Render for MarkdownEditor` 顶层画布装配与帧末回调协调。
  - Create: `crates/zeroview-app/src/editor_view/tests.rs` — `editor_view` 单元测试集。

---

### Task 1: 全仓统一 `rustfmt` 代码格式（隔离格式 Diff）

**Files:**
- Modify: 全仓所有 `.rs` 文件（仅格式空白换行，零语义变更）

**Interfaces:**
- Consumes: 无
- Produces: 全仓满足 `cargo fmt --all -- --check` 退出码 `0` 的干净基线

- [ ] **Step 1: 执行全仓格式化**

Run:
```bash
cargo fmt --all
```
Expected: 退出码 `0`，无报错。

- [ ] **Step 2: 校验格式检查与全量测试通过**

Run:
```bash
cargo fmt --all -- --check && cargo test --workspace
```
Expected: `cargo fmt` 退出码 `0`；`cargo test --workspace` 输出 `286 passed, 2 ignored`（0 failed）。

- [ ] **Step 3: 单独提交纯格式变更**

```bash
git add -A
git commit -m "style: 统一全仓 rustfmt 代码格式"
```

---

### Task 2: 清零无头内核与工作区 Clippy 告警（`zeroview-core`、`zeroview-workspace`）

**Files:**
- Modify: `crates/zeroview-core/src/buffer.rs`
- Modify: `crates/zeroview-core/src/document.rs`
- Modify: `crates/zeroview-core/src/html.rs`
- Modify: `crates/zeroview-core/src/instant_render.rs`
- Modify: `crates/zeroview-core/src/layout_index.rs`
- Modify: `crates/zeroview-core/src/markdown.rs`
- Modify: `crates/zeroview-core/src/table_edit.rs`
- Modify: `crates/zeroview-core/src/lib.rs`
- Modify: `crates/zeroview-workspace/src/file_tree.rs`
- Modify: `crates/zeroview-app/src/block_drag.rs`（同步 `TextBuffer::from_text` 1 处调用）
- Modify: `crates/zeroview-app/src/html_render.rs`（同步 `ProjectedLine::project_with_options` 3 处调用）

**Interfaces:**
- Consumes: Task 1 格式化基线
- Produces:
  - `TextBuffer::from_text(text: &str) -> Self` 及 `impl From<&str> for TextBuffer`（替代 `TextBuffer::from_str`）
  - `LineProjectionOpts` 结构体 + `ProjectedLine::project_with_options(line_text, line_start_byte, selection, opts)`（消除 `project_with_mode` 与 `project_live` 的 `too_many_arguments`）
  - `zeroview-core` 与 `zeroview-workspace` 满足 `cargo clippy -p zeroview-core -p zeroview-workspace -p zeroview-theme -p zeroview-export --all-targets -- -D warnings` 零告警

- [ ] **Step 1: 为 `TextBuffer::from_text` 与 `LineProjectionOpts` 编写单元测试（验证新接口契约）**

在 `crates/zeroview-core/src/lib.rs` 的 `mod tests` 末尾新增测试：

```rust
#[test]
fn text_buffer_from_text_and_from_trait_preserve_content() {
    let a = TextBuffer::from_text("第一行\n第二行");
    let b = TextBuffer::from("第一行\n第二行");
    assert_eq!(a.text(), "第一行\n第二行");
    assert_eq!(b.text(), a.text());
}

#[test]
fn projected_line_with_options_matches_live_and_source_modes() {
    let opts_live = LineProjectionOpts {
        prefix_marker_len: 2,
        hide_prefix_when_inactive: true,
        source_mode: false,
        inline_parse_start_rel: 2,
        reveal_prefix_on_cursor: false,
        reveal_inline_on_cursor: true,
    };
    let live = ProjectedLine::project_with_options(
        "# **标题**",
        0,
        &Selection::collapsed(10),
        opts_live,
    );
    assert_eq!(live.display_text, "标题");

    let opts_source = LineProjectionOpts {
        source_mode: true,
        ..opts_live
    };
    let src = ProjectedLine::project_with_options(
        "# **标题**",
        0,
        &Selection::collapsed(10),
        opts_source,
    );
    assert_eq!(src.display_text, "# **标题**");
}
```

- [ ] **Step 2: 运行新增测试确认编译失败（RED）**

Run:
```bash
cargo test -p zeroview-core text_buffer_from_text_and_from_trait_preserve_content
```
Expected: 编译失败，报错找不到 `TextBuffer::from_text` 与 `LineProjectionOpts`。

- [ ] **Step 3: 实现 `TextBuffer::from_text` / `From<&str>` 与 `LineProjectionOpts`，并清零 `zeroview-core` 全部 28 条告警**

1. `crates/zeroview-core/src/buffer.rs`：
   - 将 `pub fn from_str(text: &str) -> Self` 重命名为 `pub fn from_text(text: &str) -> Self`，并补充：
     ```rust
     impl From<&str> for TextBuffer {
         fn from(text: &str) -> Self {
             Self::from_text(text)
         }
     }
     ```
   - 合并 `buffer.rs` 中的嵌套 `if`（`collapsible_if`）。
   - 同步更新 `document.rs`（2 处）、`lib.rs`（1 处）、`crates/zeroview-app/src/block_drag.rs`（1 处）的 `TextBuffer::from_str` 调用为 `TextBuffer::from_text`。
2. `crates/zeroview-core/src/instant_render.rs`：
   - 定义并导出：
     ```rust
     /// 单行即时渲染投影选项。
     #[derive(Debug, Clone, Copy, Default)]
     pub struct LineProjectionOpts {
         pub prefix_marker_len: usize,
         pub hide_prefix_when_inactive: bool,
         pub source_mode: bool,
         pub inline_parse_start_rel: usize,
         pub reveal_prefix_on_cursor: bool,
         pub reveal_inline_on_cursor: bool,
     }
     ```
   - 新增 `ProjectedLine::project_with_options(line_text: &str, line_start_byte: usize, selection: &Selection, opts: LineProjectionOpts) -> Self`，移除 `project_with_mode` 及 `project_live` 上的 `#[allow(clippy::too_many_arguments)]`，让 `project(...)` 内部调用 `project_with_options`；同步更新 `crates/zeroview-core/src/lib.rs`、`crates/zeroview-app/src/html_render.rs`、`crates/zeroview-app/src/editor_view.rs` 中的调用点；合并 `instant_render.rs` 中的 `collapsible_if`。
   - 在 `crates/zeroview-core/src/lib.rs` 重导出 `LineProjectionOpts`。
3. 清理其余 `zeroview-core` 告警：
   - `html.rs`：改用 `strip_prefix` 并合并可折叠 `if`；
   - `layout_index.rs`：将第 92、126 行的 `idx & idx.wrapping_neg()` 替换为 `idx.isolate_lowest_one()`；
   - `markdown.rs`：合并 6 处可折叠 `if`；
   - `table_edit.rs`：改用 `widths.iter_mut().enumerate()` 替代按索引 `i` 访问；
   - `lib.rs` 测试：将 `[a..b]` 单元素切片迭代替换为 `std::iter::once(a..b)` 或直接断言，消除 4 处 `single_range_in_vec_init`。
4. 清理 `crates/zeroview-workspace/src/file_tree.rs`（3 处）：
   - 合并 1 处 `collapsible_if`；将 2 处 `.sort_by(|a, b| ...)` 替换为 `.sort_by_key(...)`。

- [ ] **Step 4: 验证无头 4 crate Clippy 零告警与全仓测试通过（GREEN）**

Run:
```bash
cargo clippy -p zeroview-core -p zeroview-workspace -p zeroview-theme -p zeroview-export --all-targets -- -D warnings && cargo test --workspace
```
Expected: Clippy 退出码 `0`（0 warnings / 0 errors）；`cargo test --workspace` 全部通过（288 passed, 2 ignored）。

- [ ] **Step 5: 提交**

```bash
git add crates/zeroview-core crates/zeroview-workspace crates/zeroview-app/src/block_drag.rs crates/zeroview-app/src/html_render.rs crates/zeroview-app/src/editor_view.rs
git commit -m "refactor(core,workspace): 清零无头内核与工作区 Clippy 告警并规范投影选项接口"
```

---

### Task 3: 清零应用层 Clippy 告警并升级三平台 CI 门禁

**Files:**
- Modify: `crates/zeroview-app/build.rs`
- Modify: `crates/zeroview-app/src/syntax.rs`
- Modify: `crates/zeroview-app/src/math_render.rs`
- Modify: `crates/zeroview-app/src/panels.rs`
- Modify: `crates/zeroview-app/src/app_state.rs`
- Modify: `crates/zeroview-app/src/editor_view.rs`
- Modify: `crates/zeroview-app/src/html_render.rs`
- Modify: `crates/zeroview-app/src/image_fast.rs`
- Modify: `crates/zeroview-app/src/mermaid.rs`
- Modify: `crates/zeroview-app/src/sidebar.rs`
- Modify: `crates/zeroview-app/src/text_input.rs`
- Modify: `.github/workflows/ci.yml`

**Interfaces:**
- Consumes: Task 2 的零告警内核基线
- Produces:
  - `syntax::HighlightedLines` 类型别名与 `Result<HighlightedLines, Box<HighlightJob>>`
  - `panels.rs` 内 `MenuEntrySpec` 参数结构（消除 `menu_entry` / `menu_entry_styled` 的 `too_many_arguments`）
  - 全工作区满足 `cargo clippy --workspace --all-targets -- -D warnings` 零告警且接入 `.github/workflows/ci.yml`

- [ ] **Step 1: 收口 `syntax.rs`、`math_render.rs`、`panels.rs` 的结构性 Clippy 告警**

1. `crates/zeroview-app/src/syntax.rs`：
   ```rust
   /// 单代码块按行切分的语法高亮色段集合。
   pub type HighlightedLines = Arc<Vec<Vec<(Range<usize>, Hsla)>>>;
   ```
   将 `compute_highlights`、`store_cached`、`highlight_block_lines`、`SyntaxCacheEntry.highlights` 统一使用 `HighlightedLines`，并将 `lookup_or_highlight_fast` 返回类型改为 `Result<HighlightedLines, Box<HighlightJob>>`（同步调整 `editor_view.rs` 中 `Err(job)` 的解包 `*job`）。
2. `crates/zeroview-app/src/math_render.rs`：
   - 将 `BoxContent::Glyph(ShapedLine)` 改为 `BoxContent::Glyph(Box<ShapedLine>)` 消除 `large_enum_variant`；
   - 定义 `struct MatrixDelims<'a> { left: &'a str, right: &'a str, align_left: bool }` 收口 `layout_matrix` 参数至 6 个，消除 `too_many_arguments`。
3. `crates/zeroview-app/src/panels.rs`：
   - 定义：
     ```rust
     /// 顶栏与上下文菜单项外观规格。
     struct MenuEntrySpec {
         id: &'static str,
         icon: Option<UiIcon>,
         label: &'static str,
         shortcut: &'static str,
         checked: bool,
         danger: bool,
     }
     ```
   - 新增 `render_menu_entry(&self, spec: MenuEntrySpec, cx: &Context<Self>, handler: ...)` 替代 `menu_entry` 与 `menu_entry_styled`（移除原有 `#[allow(clippy::too_many_arguments)]`），或保留薄包装仅 4 参数；同步更新 `panels.rs` 内调用点。

- [ ] **Step 2: 清理其余应用层局部 Clippy 告警**

- `build.rs`：合并 1 处 `collapsible_if`；
- `app_state.rs`：合并 5 处 `collapsible_if`，消除 2 处 `redundant_closure`；
- `editor_view.rs`：为 `html_ast_cache` 定义 `type HtmlAstCache = RefCell<FifoMap<u64, (String, Rc<Vec<HtmlNode>>) >>;` 消除 `type_complexity`；消除 3 处 `&cx.text_system()` 冗余取引用（`cx.text_system()` 已为 `&Arc<TextSystem>`）；合并 `collapsible_if`；清理 2 处 `let _ = ...` 单位值绑定；改用 `col_widths.iter().enumerate()`；测试中用结构体字面量初始化 `AppConfig` 消除 `field_reassign_with_default`；
- `html_render.rs`：提取回调/缓存 `type` 别名消除 2 处 `type_complexity`，清理 1 处 `let_unit_value`、6 处 `collapsible_if`、2 处 `needless_range_loop`；
- `image_fast.rs` 与 `mermaid.rs`：按 Clippy 建议改用 `as_chunks_mut::<4>()` / `as_chunks::<4>()`（Rust 1.88+ / Edition 2024 稳定）或 `chunks_exact` 对应无告警写法；
- `sidebar.rs`：为渲染函数复杂参数提取 `type` 别名消除 `type_complexity`；
- `text_input.rs`：合并 2 处 `collapsible_if`。

- [ ] **Step 3: 升级 `.github/workflows/ci.yml` 三平台门禁**

将 `.github/workflows/ci.yml` 的检查步骤更新为：

```yaml
      - name: Verify version consistency (Unix)
        if: runner.os != 'Windows'
        run: bash scripts/version.sh check

      - name: Verify version consistency (Windows)
        if: runner.os == 'Windows'
        shell: pwsh
        run: .\scripts\version.ps1 check

      - name: Check formatting
        run: cargo fmt --all -- --check

      - name: Run Clippy across workspace
        run: cargo clippy --workspace --all-targets -- -D warnings

      - name: Run full workspace unit tests
        run: cargo test --workspace
```

- [ ] **Step 4: 验证全仓格式、Clippy 零告警与全量测试通过**

Run:
```bash
cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```
Expected: 全部退出码 `0`（0 warnings / 0 errors，全部测试通过）。

- [ ] **Step 5: 提交**

```bash
git add .github/workflows/ci.yml crates/zeroview-app
git commit -m "refactor(app,ci): 清零应用层 Clippy 告警并升级三平台 CI 质量门禁"
```

---

### Task 4: 统一全应用字体解析策略至 `crates/zeroview-app/src/fonts.rs`

**Files:**
- Modify: `crates/zeroview-app/src/fonts.rs`
- Modify: `crates/zeroview-app/src/editor_view.rs`

**Interfaces:**
- Consumes: Task 3 零告警基线
- Produces:
  - `crate::fonts::resolve_body_font(theme: &Theme, config: &AppConfig) -> Font`
  - `crate::fonts::resolve_mono_font(theme: &Theme, config: &AppConfig) -> Font`
  - `crate::fonts::italic_font(text_system: &TextSystem, base: &Font) -> Font`

- [ ] **Step 1: 在 `crates/zeroview-app/src/fonts.rs` 中先写入跨平台字体解析测试（RED）**

将 `editor_view.rs` 中测试 `user_font`、`resolve_body_font`、`resolve_mono_font` 的 3 项单测迁入 `crates/zeroview-app/src/fonts.rs::tests` 并补充默认主题映射测试：

```rust
#[test]
fn resolve_body_font_maps_default_theme_font_for_platform() {
    let theme = zeroview_theme::find_theme("github", None);
    let cfg = zeroview_workspace::AppConfig::default();
    let body = resolve_body_font(&theme, &cfg);
    #[cfg(target_os = "macos")]
    assert_eq!(body.family.as_ref(), "PingFang SC");
    #[cfg(target_os = "windows")]
    assert_eq!(body.family.as_ref(), "Microsoft YaHei UI");
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    assert_eq!(body.family.as_ref(), "Noto Sans CJK SC");
    assert!(body.fallbacks.is_none());
}
```

- [ ] **Step 2: 运行 `fonts` 单测确认 RED**

Run:
```bash
cargo test -p zeroview-app -- fonts::tests
```
Expected: 编译失败，报错 `fonts` 模块尚未定义 `resolve_body_font` / `resolve_mono_font` / `user_font`。

- [ ] **Step 3: 将 `user_font` / `platform_*_fallbacks` / `resolve_body_font` / `resolve_mono_font` 迁入 `crates/zeroview-app/src/fonts.rs` 并更新 `editor_view.rs` 调用**

- 在 `crates/zeroview-app/src/fonts.rs` 导入 `zeroview_theme::Theme` 与 `zeroview_workspace::AppConfig`，暴露 `pub fn resolve_body_font` 与 `pub fn resolve_mono_font`，内部保留 `user_font`、`platform_body_fallbacks`、`platform_mono_fallbacks`（含 macOS 空回退表规避 `PingFangUI.ttc` 碰撞逻辑）。
- 删除 `editor_view.rs` 中旧的字体解析函数与重复测试，调用改为 `crate::fonts::resolve_body_font` 与 `crate::fonts::resolve_mono_font`。

- [ ] **Step 4: 验证格式、Clippy 与测试全部通过（GREEN）**

Run:
```bash
cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```
Expected: 全部退出码 `0`，`fonts::tests` 全部通过。

- [ ] **Step 5: 提交**

```bash
git add crates/zeroview-app/src/fonts.rs crates/zeroview-app/src/editor_view.rs
git commit -m "refactor(app): 统一正文字体、代码字体与斜体回退策略至 fonts 模块"
```

---

### Task 5: 建立 `editor_view/` 骨架、`state.rs`（7 域子状态 + `DocumentChangeMeta`）与外部 API 收口

**Files:**
- Rename / Split: `crates/zeroview-app/src/editor_view.rs` → `crates/zeroview-app/src/editor_view/mod.rs`
- Create: `crates/zeroview-app/src/editor_view/state.rs`
- Modify: `crates/zeroview-app/src/app_state.rs`（切换为调用 `MarkdownEditor` 受控公开 API 并解构 `EditorEvent::DocumentChanged(meta)`）
- Modify: `crates/zeroview-app/src/sidebar.rs`（`viewport_active_outline_idx()` 只读方法）

**Interfaces:**
- Consumes: Task 4 的 `crate::fonts`
- Produces:
  - `editor_view::state` 中的 7 个域子状态结构：`ViewportState`、`RenderCacheState`、`TableState`、`MermaidState`、`BlockDragState`、`LinkState`、`FindHighlightState`
  - `editor_view::state::RenderPendingJobs`
  - `editor_view::DocumentChangeMeta { pub doc_id: u64, pub edit_revision: u64, pub dirty: bool }`
  - `editor_view::EditorEvent::DocumentChanged(DocumentChangeMeta)`
  - `MarkdownEditor` 受控公开方法：
    - `pub fn find_matches(&self) -> &[FindMatch]`
    - `pub fn active_find_idx(&self) -> Option<usize>`
    - `pub fn set_find_matches(&mut self, matches: Vec<FindMatch>, active_idx: Option<usize>)`
    - `pub fn set_active_find_idx(&mut self, active_idx: Option<usize>)`
    - `pub fn clear_find_matches(&mut self)`
    - `pub fn commit_composition_before_save(&mut self, cx: &mut Context<Self>) -> bool`
    - `pub fn heading_picker_line(&self) -> Option<usize>`
    - `pub fn set_heading_picker_line(&mut self, line: Option<usize>)`
    - `pub fn viewport_active_outline_idx(&self) -> Option<usize>`

- [ ] **Step 1: 先编写域子状态重置契约测试与 `DocumentChangeMeta` 测试（RED）**

在 `editor_view/state.rs` 末尾或 `editor_view/mod.rs` 的 `mod tests` 中新增测试：

```rust
#[test]
fn link_and_find_and_mermaid_substates_clear_transient_state_on_reset() {
    let mut links = LinkState {
        cursor_active: true,
        modifier_down: true,
        pending_click: Some("https://example.com".to_string()),
        click_consumed: true,
        ..Default::default()
    };
    links.reset();
    assert!(!links.cursor_active);
    assert!(links.pending_click.is_none());
    assert!(!links.click_consumed);

    let mut mermaid = MermaidState::default();
    mermaid.views.insert(2, MermaidView::default());
    mermaid.active = Some(2);
    mermaid.reset_on_reload();
    assert!(mermaid.views.is_empty());
    assert!(mermaid.active.is_none());
    assert!(mermaid.pan.is_none());

    let mut find = FindHighlightState::default();
    find.set_matches(
        vec![FindMatch {
            range: 0..4,
            line: 0,
        }],
        Some(0),
    );
    assert_eq!(find.matches().len(), 1);
    assert_eq!(find.active_idx(), Some(0));
    find.clear();
    assert!(find.matches().is_empty());
    assert_eq!(find.active_idx(), None);
}

#[test]
fn block_drag_state_clear_all_resets_every_transient_slot() {
    let mut state = BlockDragState::default();
    state.frame_pending = true;
    state.did_autoscroll = true;
    state.in_cancel_zone = true;
    state.grabbed_ix = Some(3);
    state.hovered_unit_head = Some(3);
    state.hovered_grip_head = Some(3);
    state.hovered_grip_range = Some(3..5);
    state.clear_all();
    assert!(!state.frame_pending);
    assert!(!state.did_autoscroll);
    assert!(!state.in_cancel_zone);
    assert_eq!(state.grabbed_ix, None);
    assert_eq!(state.hovered_unit_head, None);
    assert_eq!(state.hovered_grip_head, None);
    assert_eq!(state.hovered_grip_range, None);
}

#[test]
fn document_change_meta_captures_doc_revision_and_dirty_flag() {
    let mut doc = Document::from_markdown(42, "hello", None);
    let rev0 = doc.edit_revision();
    let meta0 = DocumentChangeMeta::from_document(&doc);
    assert_eq!(
        meta0,
        DocumentChangeMeta {
            doc_id: 42,
            edit_revision: rev0,
            dirty: false,
        }
    );
    doc.insert_str(" world");
    let meta1 = DocumentChangeMeta::from_document(&doc);
    assert_eq!(meta1.doc_id, 42);
    assert!(meta1.edit_revision > rev0);
    assert!(meta1.dirty);
}
```

- [ ] **Step 2: 将 `editor_view.rs` 迁为 `editor_view/mod.rs` 并创建最小 `state.rs`，运行新测试确认 RED**

```bash
mkdir -p crates/zeroview-app/src/editor_view
git mv crates/zeroview-app/src/editor_view.rs crates/zeroview-app/src/editor_view/mod.rs
```
运行 `cargo test -p zeroview-app -- link_and_find_and_mermaid_substates` 确认测试因新类型尚未实现而编译失败（RED）。

- [ ] **Step 3: 完整实现 `editor_view/state.rs`、重构 `MarkdownEditor` 结构体字段分组与受控公开 API**

1. 在 `crates/zeroview-app/src/editor_view/state.rs` 定义：
   - `DocumentChangeMeta`（含 `pub fn from_document(doc: &Document) -> Self`）
   - `EditorContextMenuRequest`、`CodeLangPickerRequest`、`HeadingLevelPickerRequest`、`EditorEvent`（`DocumentChanged(DocumentChangeMeta)`）
   - `RenderPendingJobs`
   - `LinkState`、`TableState`、`MermaidState`、`BlockDragState`、`ViewportState`、`RenderCacheState`、`FindHighlightState` 及各自的 `reset_on_reload` / `clear_*` / 访问方法
2. 在 `editor_view/mod.rs`：
   - `mod state; pub use state::{CodeLangPickerRequest, DocumentChangeMeta, EditorContextMenuRequest, EditorEvent, HeadingLevelPickerRequest};`
   - 将 `MarkdownEditor` 的 56 个平铺字段替换为 7 个私有域子状态（`viewport`、`cache`、`table`、`mermaid`、`block_drag`、`links`、`find`）+ 精简核心字段；
   - 将 `reset_layout_after_reload` 收口为调用各子状态重置方法；
   - 将 `emit_document_changed` 改为发射 `EditorEvent::DocumentChanged(DocumentChangeMeta::from_document(&self.doc))`；
   - 实现对外受控 API（`find_matches` / `set_find_matches` / `clear_find_matches` / `set_active_find_idx` / `commit_composition_before_save` / `heading_picker_line` / `set_heading_picker_line` / `viewport_active_outline_idx`）。
3. 同步更新 `crates/zeroview-app/src/app_state.rs` 与 `crates/zeroview-app/src/sidebar.rs` 中 4 处裸字段读写与 `EditorEvent::DocumentChanged(_)` 模式匹配。

- [ ] **Step 4: 验证格式、Clippy 与全量测试通过（GREEN）**

Run:
```bash
cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```
Expected: 全部退出码 `0`，新增 3 项契约单测与既有 288 项单测全部通过（291 passed, 2 ignored）。

- [ ] **Step 5: 提交**

```bash
git add crates/zeroview-app/src/editor_view crates/zeroview-app/src/app_state.rs crates/zeroview-app/src/sidebar.rs
git commit -m "refactor(editor): 抽离 editor_view/state.rs 域子状态并收口对外 API 与变更事件"
```

---

### Task 6: 抽离虚拟滚动引擎 `viewport.rs` 与行排版元素 `live_line.rs`（含 `LiveLineSpec`）

**Files:**
- Create: `crates/zeroview-app/src/editor_view/viewport.rs`
- Create: `crates/zeroview-app/src/editor_view/live_line.rs`
- Modify: `crates/zeroview-app/src/editor_view/mod.rs`
- Modify: `crates/zeroview-app/src/editor_view/state.rs`（如 `ViewportState` / `RenderCacheState` 类型引用调整）

**Interfaces:**
- Consumes: Task 5 的 `editor_view/state.rs`
- Produces:
  - `viewport.rs`：导出 `LineLayoutRecord`、`PendingScroll`、`ModeSwitchAnchor`、`ScrollbarDrag`、`ScrollbarGeometry`、`HeightEstimateCtx`、`VirtualKey`、`VirtualScrollModel`、`WindowBlockMap`、`WindowCoverage`、`block_sig`、`blank_line_height_px` 及 `impl MarkdownEditor` 的视口滚动、模式锚点、Scroll Spy、打字机居中与垂直滚动条渲染方法
  - `live_line.rs`：导出 `FifoMap<K, V>`、`LiveShapeKey`、`CachedShapedLine`、`CodeFindHighlight`、`CodeLineRun`、`LiveLineSpec`、`LiveLineElement` 及 `MarkdownEditor::make_live_line(&self, spec: LiveLineSpec, cx: &Context<Self>) -> LiveLineElement`

- [ ] **Step 1: 为 `LiveLineSpec` 构造器编写单元测试（RED）**

在 `editor_view/live_line.rs`（或测试区）添加单测，验证 `LiveLineSpec::plain(...)` 默认关闭 `force_source` 与 `hide_prefix`、开启 `reveal_inline_on_cursor`，且链式修改字段行为准确：

```rust
#[test]
fn live_line_spec_plain_defaults_match_live_preview_contract() {
    let spec = LiveLineSpec::plain(3, gpui::font("PingFang SC"), 16.0, gpui::black());
    assert_eq!(spec.line_index, 3);
    assert_eq!(spec.prefix_len, 0);
    assert!(!spec.hide_prefix);
    assert_eq!(spec.inline_parse_rel, 0);
    assert!(!spec.reveal_prefix_on_cursor);
    assert!(spec.reveal_inline_on_cursor);
    assert!(!spec.force_source);
    assert!(spec.code_hl.is_none());
    assert!(spec.placeholder.is_none());
}
```

- [ ] **Step 2: 拆出 `viewport.rs` 与 `live_line.rs`，并用 `LiveLineSpec` 替代 11 参数 `make_live_line` / `make_live_line_opts`**

1. 将虚拟滚动、高度估算、模式锚点、滚动条几何与绘制、Scroll Spy、打字机居中相关结构体、纯函数与 `impl MarkdownEditor` 方法整体迁入 `crates/zeroview-app/src/editor_view/viewport.rs`。
2. 将 `FifoMap`、`LiveShapeKey`、`CachedShapedLine`、`CodeFindHighlight`、`CodeLineRun`、`LiveLineElement` 及 `build_runs` / `Element` 实现整体迁入 `crates/zeroview-app/src/editor_view/live_line.rs`。
3. 在 `live_line.rs` 定义 `LiveLineSpec` 并移除 `make_live_line_opts` 原有的 `#[allow(clippy::too_many_arguments)]`：
   ```rust
   pub(super) struct LiveLineSpec {
       pub line_index: usize,
       pub prefix_len: usize,
       pub hide_prefix: bool,
       pub inline_parse_rel: usize,
       pub font: Font,
       pub font_size: f32,
       pub base_color: Hsla,
       pub code_hl: Option<Vec<(Range<usize>, Hsla)>>,
       pub placeholder: Option<SharedString>,
       pub reveal_prefix_on_cursor: bool,
       pub reveal_inline_on_cursor: bool,
       pub force_source: bool,
   }
   ```
   提供 `LiveLineSpec::plain(line_index, font, font_size, base_color)`，把 `editor_view` 内所有 `make_live_line` / `make_live_line_opts` 调用切换为清晰的 `LiveLineSpec`。
4. 在 `editor_view/mod.rs` 挂载 `mod viewport; mod live_line;` 并保持 `pub use` 完整。

- [ ] **Step 3: 核验体量、格式、Clippy 与全量测试（GREEN）**

Run:
```bash
wc -l crates/zeroview-app/src/editor_view/viewport.rs crates/zeroview-app/src/editor_view/live_line.rs && cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```
Expected: 两个文件均 ≤ 1,800 行；格式、Clippy 与全量测试全部通过。

- [ ] **Step 4: 提交**

```bash
git add crates/zeroview-app/src/editor_view
git commit -m "refactor(editor): 抽离 viewport 虚拟滚动与 live_line 排版模块并收口 LiveLineSpec"
```

---

### Task 7: 抽离表格子系统 `table.rs` 与块级拖拽宿主 `block_drag_host.rs`

**Files:**
- Create: `crates/zeroview-app/src/editor_view/table.rs`
- Create: `crates/zeroview-app/src/editor_view/block_drag_host.rs`
- Modify: `crates/zeroview-app/src/editor_view/mod.rs`

**Interfaces:**
- Consumes: `editor_view/state.rs`、`editor_view/viewport.rs`、`editor_view/live_line.rs`、`crate::block_drag`
- Produces:
  - `table.rs`：导出 `ActiveTableCell`、`ActiveTableSource`、`TableDragAxis`、`TableDrag`、`TableSettle`、`TableLayoutInfo`、`SlotProbe` 及 `impl MarkdownEditor` 的表格单元格编辑、Tab/Enter 导航、行列增删、表格拖拽排序、可视化表格渲染（`render_visual_table`）与源码卡片渲染（`render_table_source_card`）
  - `block_drag_host.rs`：导出 `BlockHandleGate` 及 `impl MarkdownEditor` 的块级拖拽悬停保活、拖拽事件路由（`handle_block_drag_move` / `end_block_drag` / `cancel_block_drag` / `handle_block_drag_on_scroll_wheel`）、左槽手柄渲染与幽灵浮层渲染（`render_block_drag_ghost_overlay`）

- [ ] **Step 1: 迁出 `crates/zeroview-app/src/editor_view/table.rs`**

将表格全部数据结构（`ActiveTableCell`、`ActiveTableSource`、`TableDragAxis`、`TableDrag`、`TableSettle`、`TableLayoutInfo`、`ProbeKind`、`SlotProbe`）、纯函数（`table_cell_fraction`、`table_row_line_index`）以及 `impl MarkdownEditor` 的表格编辑、导航、行列增删、拖动/落位动画与可视化/源码渲染整体迁入 `table.rs`。

- [ ] **Step 2: 迁出 `crates/zeroview-app/src/editor_view/block_drag_host.rs`**

将 `BlockHandleGate`、`block_drag_handle_allowed`、`block_fraction_for_line`、`collect_visible_drop_items_bounds`、`hit_test_editor_block_drop`、`resolve_active_block_drag_handle_ix`、`resolve_block_tap_selection_range`、`visible_gap_slots_at` 以及 `impl MarkdownEditor` 全部 `block_drag` 宿主集成方法迁入 `block_drag_host.rs`。

- [ ] **Step 3: 在 `editor_view/mod.rs` 声明模块并保持所有对外 `pub use` 不变**

在 `mod.rs` 声明 `mod table; mod block_drag_host;` 并重导出 `pub use table::{ActiveTableCell, ActiveTableSource, TableDrag, TableDragAxis};`。

- [ ] **Step 4: 核验体量、格式、Clippy 与全量测试**

Run:
```bash
wc -l crates/zeroview-app/src/editor_view/table.rs crates/zeroview-app/src/editor_view/block_drag_host.rs && cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```
Expected: 两文件均 ≤ 1,800 行；格式、Clippy 与全量测试全部通过。

- [ ] **Step 5: 提交**

```bash
git add crates/zeroview-app/src/editor_view
git commit -m "refactor(editor): 抽离 table 表格子系统与 block_drag_host 块拖拽宿主模块"
```

---

### Task 8: 构建编译期块渲染派发层 `editor_view/blocks/{mod,code,media}.rs`（含 `BlockRenderCtx`）

**Files:**
- Create: `crates/zeroview-app/src/editor_view/blocks/mod.rs`
- Create: `crates/zeroview-app/src/editor_view/blocks/code.rs`
- Create: `crates/zeroview-app/src/editor_view/blocks/media.rs`
- Modify: `crates/zeroview-app/src/editor_view/mod.rs`

**Interfaces:**
- Consumes: `editor_view/state.rs`（`RenderPendingJobs`）、`editor_view/live_line.rs`（`LiveLineSpec`）、`editor_view/table.rs`（`render_visual_table`、`render_table_source_card`）
- Produces:
  - `blocks::BlockRenderCtx<'a>` 与 `blocks::BlockRowDecoration<'a>`
  - `MarkdownEditor::render_block(&self, block_ix, block, active_block_ix, pending, window, cx) -> gpui::AnyElement`（清晰派发到基础文本块、`code.rs`、`media.rs` 与 `table.rs`）
  - `blocks/media.rs` 导出图片路径与 URL/Slug 纯函数（`expand_image_save_folder`、`has_url_scheme`、`heading_slug`、`loose_slug`、`percent_decode`、`InlineImageSpec`）

- [ ] **Step 1: 创建 `editor_view/blocks/mod.rs`、`code.rs`、`media.rs`**

1. `blocks/mod.rs`：
   - 定义不可变帧上下文：
     ```rust
     pub(in crate::editor_view) struct BlockRenderCtx<'a> {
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
   - 定义 `BlockRowDecoration<'a>`；
   - 实现 `render_block`（先处理 `ViewMode::Source`，再构造 `BlockRenderCtx` 并按 `BlockKind` 派发，末尾统一施加专注模式淡化），以及基础文本块私有渲染方法（`render_blank_line_block`、`render_frontmatter_block`、`render_heading_block`、`render_paragraph_block`、`render_blockquote_block`、`render_list_item_block`、`render_thematic_break_block`）。
2. `blocks/code.rs`：
   - 承接 `render_code_block(&self, ctx: &BlockRenderCtx<'_>, ...)`（含行号列虚拟化、语言标签点击事件与 Mermaid 交互卡片缩放/平移/独立预览窗口逻辑）及 `MermaidView` / `MermaidPan` 辅助方法。
3. `blocks/media.rs`：
   - 承接 `render_math_block`、`render_html_block`、`render_image_block`、`render_inline_image_strip`、`extract_line_inline_images` 及图片目录展开/URL/Slug 辅助纯函数。

- [ ] **Step 2: 更新 `editor_view/mod.rs` 挂载 `mod blocks;`**

移除 `mod.rs` 中旧的 `render_block` 与对应辅助函数，确保 `render_block` 派发无任何死代码或重复定义。

- [ ] **Step 3: 核验体量、格式、Clippy 与全量测试**

Run:
```bash
wc -l crates/zeroview-app/src/editor_view/blocks/*.rs && cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```
Expected: `blocks/mod.rs`、`blocks/code.rs`、`blocks/media.rs` 均 ≤ 1,500 行；格式、Clippy 与全量测试全部通过。

- [ ] **Step 4: 提交**

```bash
git add crates/zeroview-app/src/editor_view
git commit -m "refactor(editor): 构建 blocks/ 块渲染派发层与 BlockRenderCtx 扩展接缝"
```

---

### Task 9: 抽离 `input.rs`、`render.rs` 与 `tests.rs`，并执行阶段一全量验收

**Files:**
- Create: `crates/zeroview-app/src/editor_view/input.rs`
- Create: `crates/zeroview-app/src/editor_view/render.rs`
- Create: `crates/zeroview-app/src/editor_view/tests.rs`
- Modify: `crates/zeroview-app/src/editor_view/mod.rs`

**Interfaces:**
- Consumes: Task 5–8 全部 `editor_view/` 子模块
- Produces:
  - 瘦身完成、职责纯粹的 `editor_view/mod.rs`（≤ 700 行）
  - 完整独立的 `input.rs`（键盘/编辑/格式化/剪贴板/鼠标选区/IME/链接跳转）、`render.rs`（`impl Render for MarkdownEditor`）与 `tests.rs`（单元测试集）
  - 阶段一架构验收全部达标

- [ ] **Step 1: 抽离 `input.rs`、`render.rs` 与 `tests.rs`**

1. `crates/zeroview-app/src/editor_view/input.rs`：
   - 迁入光标命中与链接检测（`hit_test`、`link_at_point*`、`activate_link`、`jump_to_anchor`）、键盘导航与编辑动作（`on_left`..`on_paste_plain`、所有格式化/标题/插入动作）、鼠标点击/拖选/右键菜单构造、`Focusable` 与 `EntityInputHandler`（IME）、`link_modifier_held` / `clamp_offset_out_of_hidden_prefix` 等纯函数（若 `input.rs` 超过 1,800 行，则将 `Focusable` + `EntityInputHandler` + 剪贴板操作顺势拆为独立 `ime_clipboard.rs`，严格守住 ≤ 1,800 行红线）。
2. `crates/zeroview-app/src/editor_view/render.rs`：
   - 迁入 `impl Render for MarkdownEditor` 顶层画布装配、可视块窗口计算、滚轮/键盘事件绑定与帧末回调协调（`RenderPendingJobs` 统一派发）。
3. `crates/zeroview-app/src/editor_view/tests.rs`：
   - 迁入 `mod tests` 全部单元测试，并在 `editor_view/mod.rs` 末尾通过 `#[cfg(test)] mod tests;` 挂载。
4. 审视 `editor_view/mod.rs`：仅保留模块声明、对外 `pub use`、`MarkdownEditor` 结构体定义、`new` / `apply_theme` / `reset_layout_after_reload` / 磁盘重载与两阶段加载及受控公开 API。

- [ ] **Step 2: 验证阶段一全部架构验收标准**

Run:
```bash
# 1. 检查 editor_view/ 各文件行数（所有生产文件须 ≤ 1,800 行）
wc -l crates/zeroview-app/src/editor_view/*.rs crates/zeroview-app/src/editor_view/blocks/*.rs

# 2. 检查单向依赖铁律（editor_view/ 严禁引用 ZeroViewApp / panels / sidebar）
! grep -rn "ZeroViewApp\|crate::panels\|crate::sidebar" crates/zeroview-app/src/editor_view/

# 3. 格式 + Clippy 零告警 + 全量单测 + 版本一致性校验
cargo fmt --all -- --check \
  && cargo clippy --workspace --all-targets -- -D warnings \
  && cargo test --workspace \
  && bash scripts/version.sh check
```
Expected:
- 所有生产文件 ≤ 1,800 行（且 `mod.rs` ≤ 700 行）；
- 单向依赖 grep 命中为 0；
- `cargo fmt`、`cargo clippy -D warnings`、`cargo test --workspace`（291+ passed, 0 failed）、`scripts/version.sh check` 全部退出码 `0`。

- [ ] **Step 3: 提交**

```bash
git add crates/zeroview-app/src/editor_view
git commit -m "refactor(editor): 完成 input/render/tests 拆分并收口阶段一架构解耦"
```
