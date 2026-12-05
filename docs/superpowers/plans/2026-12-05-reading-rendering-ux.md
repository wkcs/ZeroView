# 子项目 D：高频阅读渲染大特性 — 实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 补齐 ZeroView 对标 Typora 的高频阅读渲染与代码块专业体验：外链 `http(s)://` 与 `data:` 图片有界加载及双层缓存、`%20`/中文路径解码、独立图标题剥离、`style="zoom:..."`、修复 `copy_image_on_drop`、正文 `<br>` 真换行、行内图片预览带、`<sub>`/`<sup>` 与 `~下标~`/`^上标^`、全仓共享 `two-face` 现代代码高亮、代码块行号列、顶层可搜索语言下拉选择器及偏好设置收口。

**Architecture:** 核心行内语法/投影与代码块改语言接口下沉至无头 `zeroview-core`；全仓唯一 `OnceLock<SyntaxSet>`（`two-face` `syntect-fancy`）与路径解码/分类/引用格式化集中在 `zeroview-export`；`zeroview-app` 在 `image_fast.rs` 构建独立 4 线程远程拉取池 `zv-net-img` + 内存/磁盘双层 LRU + 共享有界解码，在 `editor_view.rs` 将 10 处 `.first()` 收口为统一多段 `WrappedLine` 映射并实现行内图片预览带与代码块行号，语言下拉通过 `ZeroViewApp::ActivePopover::CodeLangPicker` 顶层弹出规避卡片 `.overflow_hidden()` 裁切。

**Tech Stack:** Rust 2024、`gpui 0.2.2`、`two-face 0.4`（`syntect-fancy`，零 `onig` C 依赖）、`ureq 3`（纯 Rust `rustls` + `gzip`，零 Tokio）、`base64 0.22`、`image 0.25`、`resvg`/`usvg 0.45`、`directories 6`。

## Global Constraints

- **依赖最小化与无 C 依赖**：全仓仅新增 `two-face = { version = "0.4", default-features = false, features = ["syntect-fancy"] }` 与 `ureq = "3"`（及提升既有 `Cargo.lock` 中的 `base64 = "0.22"` 至 workspace 依赖）；严禁引入 `onig` 或 `tokio`。
- **语言与注释规范**：所有用户可见文案、文档与代码注释均使用中文。
- **全仓单份 `SyntaxSet`**：仅允许在 `zeroview-export/src/syntax_bundle.rs` 中加载一份 `OnceLock<SyntaxSet>`，`zeroview-app` 与 `zeroview-export/src/html.rs` 必须共用该静态引用。
- **网络线程池隔离**：远程图片下载必须走独立 `zv-net-img` 池，绝不占用 `io_pool` 的本地 `zv-io-bg` / `zv-io-hi`；硬上限 `10s` 超时、`5` 次重定向、`15 MiB` 单图体积、`128 MiB` 磁盘 LRU，且拒绝非 `http(s)://` 重定向。
- **跨平台无头编译门禁**：`zeroview-core`、`zeroview-workspace`、`zeroview-export` 在 `x86_64-unknown-linux-gnu` 与 `x86_64-pc-windows-msvc` 下必须 `0 errors`；全工作区 `cargo test --workspace` 全绿、`cargo clippy --workspace --all-targets` 零错误且修改文件不引入新 warning。
- **快速构建缓存**：在隔离 worktree 中运行 cargo 命令时，使用 `CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target` 复用主仓预热缓存。

---

## 文件职责总览

| 文件路径 | 操作 | 职责 |
| :--- | :--- | :--- |
| `Cargo.toml` | 修改 | workspace 新增 `two-face` (`syntect-fancy`)、`ureq = "3"`、`base64 = "0.22"` |
| `crates/zeroview-core/src/markdown.rs` | 修改 | `parse_markdown_link_dest`、修复 `parse_standalone_image`（标题/`<space>`/同行多图）、新增 `LineBreak`/`Subscript`/`Superscript`、行内 `<img ...>`、`~下标~`/`^上标^` |
| `crates/zeroview-core/src/instant_render.rs` | 修改 | `InlineStyle` 拆分 `subscript`/`superscript` + `inline_image`；统一替换管线（`<br>`→`"\n"`、行内图芯片、完整 Unicode 上下标映射与降级） |
| `crates/zeroview-core/src/document.rs` | 修改 | `Document::set_code_block_language`（原位改 `info_range`，守卫 `is_loading_full`，保留尾随元信息） |
| `crates/zeroview-core/src/lib.rs` | 修改 | 导出新增辅助函数并补充无头单测 |
| `crates/zeroview-export/Cargo.toml` | 修改 | 引入 `two-face.workspace = true` |
| `crates/zeroview-export/src/syntax_bundle.rs` | 新增 | 全仓唯一 `OnceLock<SyntaxSet>`/`ThemeSet`、`normalize_syntax_lang`、`find_syntax_for_lang`、`POPULAR_CODE_LANGUAGES` |
| `crates/zeroview-export/src/html.rs` | 修改 | 复用 `syntax_bundle` 共享 `SyntaxSet`/`ThemeSet` 与语言别名解析 |
| `crates/zeroview-export/src/assets.rs` | 修改 | `ImageSourceKind`、`classify_image_source`、`percent_decode_path`、增强 `resolve_image_path_candidates`、公开 `format_image_ref` |
| `crates/zeroview-export/src/lib.rs` | 修改 | 导出 `syntax_bundle` 与 `assets` 新增符号并补充单测 |
| `crates/zeroview-app/Cargo.toml` | 修改 | 引入 `ureq.workspace = true`、`base64.workspace = true`、`directories.workspace = true` |
| `crates/zeroview-app/src/syntax.rs` | 修改 | 复用 `zeroview_export::shared_syntax_set` / `shared_theme_set` / `find_syntax_for_lang` |
| `crates/zeroview-app/src/image_fast.rs` | 修改 | 独立 4 线程 `zv-net-img`、双层 LRU、`data:` URI 解码、SVG 离线栅格化、统一有界图片引擎与 `spawn_remote_image_loads` / `retry_remote_image` |
| `crates/zeroview-app/src/html_render.rs` | 修改 | `style="zoom:..."` / `max-width`、仅 `height` 等比推宽、统一图片引擎接入、`flush_inline` 真内联 `<img>`、只读 `<sub>`/`<sup>` 真缩小字号与基线偏移 |
| `crates/zeroview-app/src/editor_view.rs` | 修改 | 修复 `copy_image_on_drop`、`ImageBlock` 外链/`data:` 渲染与重试、10 处多段 `WrappedLine` 收口、`runs_signature` 哈希 `features`、行内图片预览带、代码块行号与可点击语言按钮 |
| `crates/zeroview-app/src/app_state.rs` | 修改 | `ActivePopover::CodeLangPicker`、`code_lang_input` / `image_folder_input`（主题同步） |
| `crates/zeroview-app/src/panels.rs` | 修改 | 顶层渲染可搜索代码语言选择器；偏好面板补齐「代码块显示行号」与「图片保存目录」 |
| `README.md` | 修改 | 同步子项目 D 阅读渲染与代码块特性说明 |

---

### Task 1: `zeroview-core` 图片/行内 `<br>`/`<img>`/上下标解析投影与代码块改语言

**Files:**
- Modify: `crates/zeroview-core/src/markdown.rs:48-96, 560-578, 807-960, 1020-1120, 1250-1475`
- Modify: `crates/zeroview-core/src/instant_render.rs:1-310, 480-565`
- Modify: `crates/zeroview-core/src/document.rs:1670-1775`
- Modify: `crates/zeroview-core/src/lib.rs`

**Interfaces:**
- Consumes: 现有 `parse_inline_spans`、`ProjectedLine::project_with_mode`、`Document::replace_range_with_selection`
- Produces:
  - `markdown::parse_markdown_link_dest(raw: &str) -> Option<(String, Option<String>)>`
  - `InlineSpanKind::{LineBreak, Subscript, Superscript}`（替换旧 `SubSup`）及行内 `<img ...>` / `<img ... />` 归入 `InlineSpanKind::Image`
  - `InlineStyle::{subscript: bool, superscript: bool, inline_image: bool}`（替换旧 `subsup`）
  - `instant_render::{try_to_unicode_subscript, try_to_unicode_superscript}`
  - `Document::set_code_block_language(&mut self, block_index: usize, new_lang: &str) -> bool`

- [ ] **Step 1: 在 `crates/zeroview-core/src/lib.rs` 编写失败的单元测试（TDD 红灯）**

在 `crates/zeroview-core/src/lib.rs` 测试模块追加：

```rust
#[test]
fn standalone_and_inline_image_parsing_strips_titles_angle_brackets_and_multi_image_lines() {
    // 1. 独立图剥离可选标题与尖括号空格路径
    let doc1 = Document::new(1, "![封面](pic.png \"示例标题\")\n![架构](<my dir/a b.png> '说明')\n", None);
    match &doc1.blocks[0].kind {
        BlockKind::ImageBlock { alt, url } => {
            assert_eq!(alt, "封面");
            assert_eq!(url, "pic.png");
        }
        other => panic!("期望 ImageBlock，实际: {other:?}"),
    }
    match &doc1.blocks[1].kind {
        BlockKind::ImageBlock { alt, url } => {
            assert_eq!(alt, "架构");
            assert_eq!(url, "my dir/a b.png");
        }
        other => panic!("期望 ImageBlock，实际: {other:?}"),
    }

    // 2. 同行多图必须回归 Paragraph（含 2 个 Image span），不可误判为单个 ImageBlock
    let doc2 = Document::new(2, "![a](1.png) ![b](2.png)", None);
    assert!(matches!(doc2.blocks[0].kind, BlockKind::Paragraph { .. }));
    let spans = parse_inline_spans("![a](1.png) ![b](<two pic.png> \"t\")", 0);
    let imgs: Vec<_> = spans
        .iter()
        .filter(|s| s.kind == InlineSpanKind::Image)
        .collect();
    assert_eq!(imgs.len(), 2);
    assert_eq!(imgs[0].url.as_deref(), Some("1.png"));
    assert_eq!(imgs[1].url.as_deref(), Some("two pic.png"));
}

#[test]
fn inline_br_html_img_sub_sup_and_conflicts_parse_and_project_cleanly() {
    // <br> 投影为真实 '\n'，光标移入展开原文
    let line = "第一行<br>第二行<BR />第三行";
    let collapsed = ProjectedLine::project_with_mode(line, 0, 0, false, &Selection::collapsed(0), false, 0, false);
    assert_eq!(collapsed.display_text, "第一行\n第二行\n第三行");
    let br_pos = line.find("<br>").unwrap() + 1;
    let expanded = ProjectedLine::project_with_mode(line, 0, 0, true, &Selection::collapsed(br_pos), false, 0, false);
    assert!(expanded.display_text.contains("<br>"));

    // 段落内 <img ... /> 与 HTML5 <img ...> 均归入 Image 且投影为可见芯片
    let html_img_line = "前 <img src=\"a.png\" alt=\"图标\" /> 中 <img src=\"b.png\"> 后";
    let spans = parse_inline_spans(html_img_line, 0);
    let imgs: Vec<_> = spans.iter().filter(|s| s.kind == InlineSpanKind::Image).collect();
    assert_eq!(imgs.len(), 2);
    assert_eq!(imgs[0].url.as_deref(), Some("a.png"));
    assert_eq!(imgs[1].url.as_deref(), Some("b.png"));
    let proj_img = ProjectedLine::project_with_mode(html_img_line, 0, 0, false, &Selection::collapsed(0), false, 0, false);
    assert!(proj_img.display_text.contains("[图标]"));
    assert!(proj_img.display_text.contains("[图片]"));

    // ~下标~ / ^上标^ / <sub> / <sup> 与冲突防护（~~删除线~~、[^1] 脚注、$x^2$ 公式、含空白）
    let sub_sup = "H~2~O 与 x^2^ 与 <sub>n</sub> 与 <sup>注</sup>";
    let proj = ProjectedLine::project_with_mode(sub_sup, 0, 0, false, &Selection::collapsed(0), false, 0, false);
    assert!(proj.display_text.contains("H₂O"));
    assert!(proj.display_text.contains("x²"));
    assert!(proj.display_text.contains("ₙ"));
    assert!(proj.display_text.contains("注"));
    assert!(proj.runs.iter().any(|r| r.style.superscript && !r.style.is_replaced));

    // 冲突隔离验证
    let conflict = "~~删除~~ 见[^1]和[^2] 区间 ~10 ~ 20 公式 $a^2+b^2$";
    let c_spans = parse_inline_spans(conflict, 0);
    assert!(c_spans.iter().any(|s| s.kind == InlineSpanKind::Strikethrough));
    assert!(!c_spans.iter().any(|s| s.kind == InlineSpanKind::Superscript));
    assert!(!c_spans.iter().any(|s| s.kind == InlineSpanKind::Subscript));
}

#[test]
fn set_code_block_language_updates_info_preserves_metadata_respects_readonly_and_undo() {
    let mut doc = Document::new(1, "```rust title=\"main.rs\"\nlet x = 1;\n```\n", None);
    assert!(doc.set_code_block_language(0, "typescript"));
    assert_eq!(doc.buffer.text(), "```typescript title=\"main.rs\"\nlet x = 1;\n```\n");
    assert!(doc.set_code_block_language(0, ""));
    assert_eq!(doc.buffer.text(), "``` title=\"main.rs\"\nlet x = 1;\n```\n");
    assert!(doc.undo());
    assert_eq!(doc.buffer.text(), "```typescript title=\"main.rs\"\nlet x = 1;\n```\n");

    // 纯语言替换与只读守卫
    let mut doc2 = Document::new(2, "```\nhello\n```\n", None);
    assert!(doc2.set_code_block_language(0, "toml"));
    assert_eq!(doc2.buffer.text(), "```toml\nhello\n```\n");
    doc2.is_loading_full = true;
    assert!(!doc2.set_code_block_language(0, "python"));
    assert_eq!(doc2.buffer.text(), "```toml\nhello\n```\n");
}
```

- [ ] **Step 2: 运行测试确认编译红灯**

Run: `CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-core inline_br_html_img_`
Expected: FAIL，提示 `InlineSpanKind::Subscript` / `Document::set_code_block_language` 未定义。

- [ ] **Step 3: 实现 `markdown.rs`、`instant_render.rs`、`document.rs` 与 `lib.rs`**

1. **`crates/zeroview-core/src/markdown.rs`**：
   - 将 `InlineSpanKind::SubSup` 替换为 `Subscript`、`Superscript`，新增 `LineBreak`；
   - 实现 `pub fn parse_markdown_link_dest(raw: &str) -> Option<(String, Option<String>)>` 并统一接入 `parse_standalone_image`（严格配对首个 `![alt](dest)` 且闭合 `)` 后仅允许行尾空白，防止同行多图误判）与 `try_parse_link_or_image`（支持 `<path with space>` 与可选标题剥离）；
   - 在 `has_inline_syntax_byte` 与 `parse_inline_spans_nested` 快跳循环加入 `b'^'`；
   - 在 `try_parse_inline_html` 中：
     - `<br>` / `<br/>` / `<br />` → `InlineSpanKind::LineBreak`；
     - `<img ...>` / `<img ... />`（无论有无自闭合斜杠）提取 `src` 属性（调用现有属性扫描或轻量提取），有非空 `src` 时产出 `InlineSpanKind::Image`（`open_marker = full_range`，`content_range = full_range.end..full_range.end`，`url = Some(src)`）；
     - `<sub>` → `Subscript`，`<sup>` → `Superscript`；
   - 在 `parse_inline_spans_nested`（`~~删除线~~` 之后）新增单 `~下标~` 与 `^上标^` 扫描（带 `~~` 避让、`[^` 脚注避让、无空白与转义支持）。
2. **`crates/zeroview-core/src/instant_render.rs`**：
   - `InlineStyle` 将 `subsup: bool` 改为 `pub subscript: bool`、`pub superscript: bool`，并新增 `pub inline_image: bool`；
   - 新增完整 Unicode 映射纯函数 `pub fn try_to_unicode_subscript(text: &str) -> Option<String>` 与 `pub fn try_to_unicode_superscript(text: &str) -> Option<String>`；
   - 将 `ProjectedLine::project_with_mode` 的行内替换逻辑泛化支持：
     - `InlineSpanKind::LineBreak`（未触碰光标）→ 替换 `full_range` 为 `"\n"`（`is_replaced: true`）；
     - `InlineSpanKind::Image`（未触碰光标）：Markdown 图像 `content_range` 非空时保留 `alt` 并置 `inline_image: true`；Markdown 空 alt `![](url)` 或 HTML `<img ...>`（`content_range.is_empty()`）则替换 `full_range` 为 `"[alt]"` 或 `"[图片]"`（`inline_image: true`、`is_replaced: true`）；
     - `InlineSpanKind::Subscript` / `Superscript`（未触碰光标）：若 `try_to_unicode_*` 返回 `Some(u)` 则替换 `content_range` 为 `u`（`is_replaced: true`），否则隐藏开闭标记并置 `style.subscript = true` / `style.superscript = true`；
   - 同步修正全仓（含 `editor_view.rs` / `html_render.rs`）中对旧 `SubSup` / `subsup` 的引用（若有）。
3. **`crates/zeroview-core/src/document.rs`**：
   - 实现 `pub fn set_code_block_language(&mut self, block_index: usize, new_lang: &str) -> bool`：守卫 `is_loading_full`、读取 `info_range` 保留尾随元信息、仅替换首 token（新语言为空且存在尾随元信息时保留单空格分隔，如 ```` ``` title="a" ````；无尾随元信息时彻底清空为 ```` ``` ````）、通过 `replace_range_with_selection` 原位更新并保持原光标/选区有效钳位。
4. **`crates/zeroview-core/src/lib.rs`**：导出 `parse_markdown_link_dest`、`try_to_unicode_subscript`、`try_to_unicode_superscript`。

- [ ] **Step 4: 运行单元测试、clippy 与跨平台编译**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-core
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo clippy -p zeroview-core --all-targets
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo check --workspace
```
Expected: `zeroview-core` 全绿，`cargo check --workspace` 0 errors。

- [ ] **Step 5: 提交 Task 1**

```bash
git add crates/zeroview-core/src/markdown.rs crates/zeroview-core/src/instant_render.rs crates/zeroview-core/src/document.rs crates/zeroview-core/src/lib.rs
git commit -m "feat(core): 完善图片/行内<br>/上下标解析投影与代码块改语言接口"
```

---

### Task 2: 引入 `two-face` 共享现代语法包与 `zeroview-export` 路径解码/分类升级

**Files:**
- Modify: `Cargo.toml:16-41`
- Modify: `crates/zeroview-export/Cargo.toml`
- Create: `crates/zeroview-export/src/syntax_bundle.rs`
- Modify: `crates/zeroview-export/src/html.rs`
- Modify: `crates/zeroview-export/src/assets.rs`
- Modify: `crates/zeroview-export/src/lib.rs`

**Interfaces:**
- Consumes: `two-face 0.4` (`syntect-fancy`)、`syntect 5.3`
- Produces:
  - `zeroview_export::{shared_syntax_set, shared_theme_set, normalize_syntax_lang, find_syntax_for_lang, POPULAR_CODE_LANGUAGES}`
  - `zeroview_export::{ImageSourceKind, classify_image_source, percent_decode_path, format_image_ref}`

- [ ] **Step 1: 在 `Cargo.toml` 添加工作区依赖并在 `zeroview-export/src/lib.rs` 编写失败单测**

1. 在根 `Cargo.toml` `[workspace.dependencies]` 增加：
   ```toml
   base64 = "0.22"
   two-face = { version = "0.4", default-features = false, features = ["syntect-fancy"] }
   ureq = "3"
   ```
   在 `crates/zeroview-export/Cargo.toml` 增加 `two-face.workspace = true`。
2. 在 `crates/zeroview-export/src/lib.rs` 测试区新增：
   ```rust
   #[test]
   fn two_face_shared_syntax_set_supports_modern_languages_and_aliases() {
       let ss = shared_syntax_set();
       for lang in [
           "ts", "typescript", "tsx", "jsx", "toml", "kotlin", "kt", "swift", "dart",
           "dockerfile", "docker", "vue", "svelte", "scss", "powershell", "ps1",
           "protobuf", "proto", "nix", "zig", "graphql", "rust", "rs", "yml", "sh", "zsh",
       ] {
           assert!(
               find_syntax_for_lang(ss, lang).is_some(),
               "现代语言 `{lang}` 应命中 two-face 语法高亮"
           );
       }
       assert!(find_syntax_for_lang(ss, "plain").is_none());
       assert!(find_syntax_for_lang(ss, "text").is_none());
       assert!(find_syntax_for_lang(ss, "").is_none());

       let frag = markdown_to_html_fragment("```tsx\nconst x: number = 1;\n```", "InspiredGitHub");
       assert!(frag.contains("zv-code-block"));
       assert!(frag.contains("<span"));
   }

   #[test]
   fn assets_classify_percent_decode_candidates_and_format_image_ref() {
       assert!(matches!(classify_image_source("https://example.com/a.png"), ImageSourceKind::RemoteHttp(_)));
       assert!(matches!(classify_image_source("  HTTP://a.test/x.svg  "), ImageSourceKind::RemoteHttp(_)));
       assert!(matches!(classify_image_source("data:image/png;base64,AAA="), ImageSourceKind::DataUri(_)));
       assert!(matches!(classify_image_source("assets/my%20pic.png"), ImageSourceKind::Local));

       assert_eq!(percent_decode_path("my%20pic/%E4%B8%AD%E6%96%87.png"), "my pic/中文.png");
       assert_eq!(percent_decode_path("100%_ok%ZZ.png"), "100%_ok%ZZ.png");

       let tmp = std::env::temp_dir().join("zv_assets_test_doc");
       let doc_file = tmp.join("note.md");
       let img_space = tmp.join("assets").join("my chart.png");
       assert_eq!(
           format_image_ref(&img_space, Some(&doc_file), "图表"),
           "![图表](<assets/my chart.png>)"
       );
       let img_simple = tmp.join("assets").join("chart.png");
       assert_eq!(
           format_image_ref(&img_simple, Some(&doc_file), "图表"),
           "![图表](assets/chart.png)"
       );
   }
   ```

- [ ] **Step 2: 运行测试确认红灯**

Run: `CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-export two_face_`
Expected: FAIL，提示 `shared_syntax_set` / `classify_image_source` 未定义。

- [ ] **Step 3: 实现 `syntax_bundle.rs`、更新 `html.rs` 与 `assets.rs`**

1. 创建 `crates/zeroview-export/src/syntax_bundle.rs`：
   - `shared_syntax_set() -> &'static SyntaxSet`：使用 `OnceLock` 加载 `two_face::syntax::extra_newlines()`；
   - `shared_theme_set() -> &'static ThemeSet`：使用 `OnceLock` 加载 `ThemeSet::load_defaults()`；
   - `normalize_syntax_lang(lang: &str) -> Option<String>`（或返回 `Option<&str>`）归一化高频别名（特别注意实测 `two-face 0.4` 中每门语言在 `extra_newlines()` 的精确 token/extension/name，确保上述 26 门测试语言 100% 命中，且 `plain`/`text`/`txt`/`plaintext` 返回 `None`）；
   - `find_syntax_for_lang<'a>(ss: &'a SyntaxSet, lang: &str) -> Option<&'a SyntaxReference>`；
   - `pub const POPULAR_CODE_LANGUAGES: &[(&str, &str)]`（含 36+ 常用现代语言及中文/可读展示名）。
2. 更新 `crates/zeroview-export/src/html.rs`：删除局部 `SYNTAX_SET`/`THEME_SET`，统一改为调用 `crate::syntax_bundle::{shared_syntax_set, shared_theme_set, find_syntax_for_lang}`。
3. 更新 `crates/zeroview-export/src/assets.rs`：
   - 新增 `ImageSourceKind`、`classify_image_source`、`percent_decode_path`、`strip_file_uri_and_query`；
   - 升级 `resolve_image_path_candidates`：非 `Local` 直接空返回；本地剥离 `file://` 与 `?query`/`#fragment` 后，同时对原路径与 `percent_decode_path` 解码路径生成去重候选；
   - 公开 `format_image_ref(source_path: &Path, doc_path: Option<&Path>, alt: &str) -> String`（含空格/括号自动 `<...>` 包裹），`import_image_file` 同步复用。
4. 更新 `crates/zeroview-export/src/lib.rs` 导出全部新增符号。

- [ ] **Step 4: 运行测试、clippy 与 Linux/Windows 交叉编译校验**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-export
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo clippy -p zeroview-export --all-targets
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo check -p zeroview-core -p zeroview-workspace -p zeroview-export --target x86_64-unknown-linux-gnu
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo check -p zeroview-core -p zeroview-workspace -p zeroview-export --target x86_64-pc-windows-msvc
```
Expected: 全部测试通过，clippy 0 errors，Linux/Windows 交叉编译 0 errors（验证无 `onig` C 依赖！）。

- [ ] **Step 5: 提交 Task 2**

```bash
git add Cargo.toml Cargo.lock crates/zeroview-export/Cargo.toml crates/zeroview-export/src/syntax_bundle.rs crates/zeroview-export/src/html.rs crates/zeroview-export/src/assets.rs crates/zeroview-export/src/lib.rs
git commit -m "feat(export): 引入共享 two-face 现代语法高亮包并升级图片路径分类与解码"
```

---

### Task 3: `zeroview-app` 共享 `two-face` 高亮 + 统一有界远程/`data:` 图片引擎与双层缓存

**Files:**
- Modify: `crates/zeroview-app/Cargo.toml`
- Modify: `crates/zeroview-app/src/syntax.rs`
- Modify: `crates/zeroview-app/src/image_fast.rs`

**Interfaces:**
- Consumes: Task 2 `zeroview_export::{shared_syntax_set, shared_theme_set, find_syntax_for_lang, ImageSourceKind, classify_image_source}`、`ureq 3`、`base64 0.22`、`directories 6`
- Produces:
  - `image_fast::{RemoteOrDataImageState, RemoteImageRequest, resolve_cached_remote_or_data_image, spawn_remote_image_loads, retry_remote_image, decode_data_uri_image, remote_cache_key_filename, prune_disk_cache_lru}`

- [ ] **Step 1: 更新 `crates/zeroview-app/Cargo.toml` 并在 `image_fast.rs` 编写失败单测**

1. 在 `crates/zeroview-app/Cargo.toml` `[dependencies]` 增加 `base64.workspace = true`、`directories.workspace = true`、`ureq.workspace = true`。
2. 在 `crates/zeroview-app/src/image_fast.rs` 底部新增单元测试：
   ```rust
   #[cfg(test)]
   mod tests {
       use super::*;

       #[test]
       fn data_uri_decoder_handles_base64_png_svg_and_rejects_non_image_or_oversize() {
           // 1x1 透明 PNG
           let png_uri = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
           let (bytes, mime) = decode_data_uri_image(png_uri).expect("合法 PNG data URI 应解码成功");
           assert!(bytes.starts_with(b"\x89PNG"));
           assert_eq!(mime.as_deref(), Some("image/png"));

           // URL 编码 SVG
           let svg_uri = "data:image/svg+xml,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20width%3D%2210%22%20height%3D%2210%22%3E%3C%2Fsvg%3E";
           let (svg_bytes, svg_mime) = decode_data_uri_image(svg_uri).expect("SVG data URI 应解码成功");
           assert!(String::from_utf8_lossy(&svg_bytes).contains("<svg"));
           assert_eq!(svg_mime.as_deref(), Some("image/svg+xml"));

           // 拒绝非图片 MIME
           assert!(decode_data_uri_image("data:text/html;base64,PGgxPmhpPC9oMT4=").is_err());
       }

       #[test]
       fn remote_cache_key_is_deterministic_and_disk_lru_prunes_oldest() {
           let k1 = remote_cache_key_filename("https://example.com/a.png");
           let k2 = remote_cache_key_filename("https://example.com/a.png");
           let k3 = remote_cache_key_filename("https://example.com/b.png");
           assert_eq!(k1, k2);
           assert_ne!(k1, k3);
           assert!(!k1.contains('/') && !k1.contains('\\'));

           // 验证磁盘 LRU 淘汰逻辑
           let dir = std::env::temp_dir().join(format!("zv_lru_test_{}", std::process::id()));
           let _ = std::fs::remove_dir_all(&dir);
           std::fs::create_dir_all(&dir).unwrap();
           std::fs::write(dir.join("old.bin"), vec![1u8; 60]).unwrap();
           std::thread::sleep(std::time::Duration::from_millis(20));
           std::fs::write(dir.join("new.bin"), vec![2u8; 60]).unwrap();
           prune_disk_cache_lru(&dir, 100, 70);
           assert!(!dir.join("old.bin").exists());
           assert!(dir.join("new.bin").exists());
           let _ = std::fs::remove_dir_all(&dir);
       }
   }
   ```

- [ ] **Step 2: 运行测试确认红灯**

Run: `CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-app data_uri_decoder_`
Expected: FAIL，提示 `decode_data_uri_image` / `remote_cache_key_filename` 未定义。

- [ ] **Step 3: 升级 `syntax.rs` 与 `image_fast.rs`**

1. **`crates/zeroview-app/src/syntax.rs`**：
   - 将 `SyntaxEngine` 的 `syntax_set` / `theme_set` 改为 `&'static SyntaxSet` / `&'static ThemeSet`，在 `global()` 中直接引用 `zeroview_export::shared_syntax_set()` 与 `zeroview_export::shared_theme_set()`；
   - `compute_highlights` 改用 `zeroview_export::find_syntax_for_lang(self.syntax_set, l)`，使编辑器原生支持 `two-face` 全部现代语言且零重复加载开销。
2. **`crates/zeroview-app/src/image_fast.rs`**：
   - 新增常量：`MAX_REMOTE_IMAGE_BYTES = 15 * 1024 * 1024`、`REMOTE_HTTP_TIMEOUT_SECS = 10`、`REMOTE_MAX_REDIRECTS = 5`、`REMOTE_MEM_ENTRY_LIMIT = 128`、`REMOTE_MEM_PIXEL_BUDGET = 64_000_000`、`REMOTE_DISK_CACHE_MAX_BYTES = 128 * 1024 * 1024`、`REMOTE_DISK_CACHE_TARGET_BYTES = 96 * 1024 * 1024`；
   - 实现 `decode_data_uri_image`（校验 `image/` MIME、支持 `;base64` 与 URL 编码、超 `15 MiB` 拒绝）；
   - 实现共享解码器 `decode_image_bytes_bounded(bytes, mime_or_url_hint) -> Result<(Arc<RenderImage>, gpui::Size<f32>), String>`（SVG 经 `usvg`+`resvg` 2x 离线安全栅格化、GIF/WebP/静态图复用既有长边与动图预算转为 BGRA `RenderImage`）；
   - 实现独立 4 线程远程拉取池 `zv-net-img`（通过 `OnceLock` + `mpsc` / 固定工作线程或有界信号量，绝不触碰 `io_pool`），配置 `ureq::Agent` 强制 `http(s)://`、10s 超时、5 次重定向、流式 `take(MAX_REMOTE_IMAGE_BYTES + 1)` 拦截超大响应；
   - 实现内存 LRU 缓存（按访问刷新队尾，受条目与总像素双重约束）与磁盘 LRU 缓存（原子临时文件 + `rename` 写盘、`prune_disk_cache_lru` 按 `mtime` 淘汰）；
   - 暴露 `resolve_cached_remote_or_data_image(raw_url: &str, pending: &mut Vec<RemoteImageRequest>) -> RemoteOrDataImageState`、`spawn_remote_image_loads<V: 'static>(requests: Vec<RemoteImageRequest>, cx: &mut Context<V>)`（加载完成后 `cx.notify()`）与 `retry_remote_image(raw_url: &str)`。

- [ ] **Step 4: 运行全工作区测试与 clippy**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test --workspace
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo clippy --workspace --all-targets
```
Expected: 全绿，clippy 0 errors。

- [ ] **Step 5: 提交 Task 3**

```bash
git add crates/zeroview-app/Cargo.toml crates/zeroview-app/src/syntax.rs crates/zeroview-app/src/image_fast.rs
git commit -m "feat(app): 接入共享 two-face 代码高亮并构建有界远程与 data URI 图片引擎"
```

---

### Task 4: HTML `<img>` 缩放与混排、外链/`data:` 图片渲染及 `copy_image_on_drop` 修复

**Files:**
- Modify: `crates/zeroview-app/src/html_render.rs`
- Modify: `crates/zeroview-app/src/editor_view.rs`（`ImageBlock`、`HtmlBlock` 调用、`on_drop_paths`）

**Interfaces:**
- Consumes: Task 2 `classify_image_source` / `format_image_ref`；Task 3 `image_fast::{RemoteOrDataImageState, RemoteImageRequest, resolve_cached_remote_or_data_image, spawn_remote_image_loads, retry_remote_image}`
- Produces:
  - `html_render::{ImgStyleHints, parse_img_style_hints, compute_html_img_display_size}`（Task 5 行内图片预览带复用）
  - 完整的 `ImageBlock` / `HtmlBlock` 外链与 `data:` 渲染 + 重试 + shields.io 降级 + 生效的 `copy_image_on_drop`

- [ ] **Step 1: 在 `html_render.rs` 编写失败单元测试（TDD 红灯）**

在 `crates/zeroview-app/src/html_render.rs` 测试区追加：

```rust
#[test]
fn html_img_zoom_and_height_only_proportional_scaling_work_accurately() {
    let attrs_zoom = vec![("style".to_string(), "zoom: 50%; max-width: 600px;".to_string())];
    let hints = parse_img_style_hints(&attrs_zoom);
    assert!((hints.zoom.unwrap() - 0.5).abs() < 0.001);
    assert_eq!(hints.max_width, Some(DimHint::Px(600.0)));

    // 仅 zoom: 50%
    let (w, h) = compute_html_img_display_size((800.0, 400.0), &hints, 1000.0);
    assert!((w - 400.0).abs() < 0.5);
    assert!((h - 200.0).abs() < 0.5);

    // 仅指定 height（修复原拉伸变形 Bug）
    let attrs_h = vec![("height".to_string(), "100".to_string())];
    let hints_h = parse_img_style_hints(&attrs_h);
    let (w2, h2) = compute_html_img_display_size((800.0, 400.0), &hints_h, 1000.0);
    assert!((w2 - 200.0).abs() < 0.5);
    assert!((h2 - 100.0).abs() < 0.5);

    // zoom 小数形式 + 超出容器宽度等比收缩
    let attrs_dec = vec![("style".to_string(), "zoom: 1.5".to_string())];
    let hints_dec = parse_img_style_hints(&attrs_dec);
    let (w3, h3) = compute_html_img_display_size((800.0, 400.0), &hints_dec, 600.0);
    assert!((w3 - 600.0).abs() < 0.5);
    assert!((h3 - 300.0).abs() < 0.5);
}
```

- [ ] **Step 2: 运行测试确认红灯**

Run: `CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-app html_img_zoom_`
Expected: FAIL，提示 `parse_img_style_hints` / `compute_html_img_display_size` 未定义。

- [ ] **Step 3: 升级 `html_render.rs` 与 `editor_view.rs` 图片渲染和拖放**

1. **`crates/zeroview-app/src/html_render.rs`**：
   - 新增 `pub(crate) struct ImgStyleHints`、`parse_img_style_hints(attrs)`（解析 `width`、`height`、`style` 中的 `zoom` 百分比/小数并钳位 `0.05..=4.0`、`max-width`）与 `compute_html_img_display_size(intrinsic, hints, container_max_w)`（含仅 `height` 等比推算 `width`）；
   - 在 `HtmlRenderCtx` 补充 `pending_remote_images: &'a mut Vec<RemoteImageRequest>`；
   - 升级 `render_html_img`：通过 `classify_image_source(&src)` 区分 `Local` / `RemoteHttp` / `DataUri`：
     - `Local` 走既有 `resolve_cached_local_image` + `compute_html_img_display_size`；
     - `RemoteHttp` / `DataUri` 走 `resolve_cached_remote_or_data_image`：`Ready(render_img, sz)` 直接 `gpui::img(render_img)` 应用 `compute_html_img_display_size`；`Loading` 显示轻量加载态；`Failed` 若命中 `parse_shields_badge` 自动无缝降级为既有原生色点胶囊，否则展示紧凑错误提示；
   - 升级 `flush_inline`：当行内节点序列包含 `<img>` 时，按文本片段与 `<img>` 交替构造 `div().flex().flex_row().flex_wrap().items_center().gap(px(4.0))` 真正行内混排渲染图片；
   - 在 `flush_inline` 中遇到 `<sub>` / `<sup>` 元素时渲染为真缩小字号（`font_size * 0.78`）并辅以 `pt(px(3.0))` / `pb(px(4.0))` 基线偏移（完整支持中文注释与图注）。
2. **`crates/zeroview-app/src/editor_view.rs`**：
   - 在 `render()` 收集 `pending_remote_images: Vec<RemoteImageRequest>`，渲染后若非空调用 `spawn_remote_image_loads(pending_remote_images, cx)`；
   - 升级 `BlockKind::ImageBlock` 渲染：非编辑态遇到 `RemoteHttp`/`DataUri` 时调用 `resolve_cached_remote_or_data_image`，展示 `Loading` 加载框、`Ready` 居中真图+图注、`Failed`（shields.io 降级胶囊或错误提示+可点击「重试」按钮调用 `retry_remote_image` + `cx.notify()`），不再把外链/`data:` 图片强退回裸源码；
   - 修复 `on_drop_paths`：前置 `if self.doc.is_loading_full { return; }`；读取 `self.config.copy_image_on_drop`：`true` 走既有 `import_image_file` 复制至 `self.config.image_save_folder`，`false` 直接调用 `zeroview_export::format_image_ref(&path, doc_path, &alt)` 插入原路径引用。

- [ ] **Step 4: 运行全工作区测试与 clippy**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test --workspace
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo clippy --workspace --all-targets
```
Expected: 全绿，clippy 0 errors。

- [ ] **Step 5: 提交 Task 4**

```bash
git add crates/zeroview-app/src/html_render.rs crates/zeroview-app/src/editor_view.rs
git commit -m "feat(app): 接入外链与 data URI 图片渲染、支持 zoom 缩放与行内 HTML 混排并修复拖图开关"
```

---

### Task 5: `LiveLineElement` 10 处多段 `WrappedLine` 统一改造（`<br>` 真换行）、`FontFeatures` 哈希与行内图片并排预览带

**Files:**
- Modify: `crates/zeroview-app/src/editor_view.rs`

**Interfaces:**
- Consumes: Task 1 的 `<br>`→`"\n"` 投影、`InlineStyle::{subscript, superscript, inline_image}`、`parse_inline_spans`；Task 3/4 的统一图片引擎与 `parse_img_style_hints` / `compute_html_img_display_size`
- Produces:
  - 多段 `WrappedLine` 纯映射辅助函数（覆盖全部 10 处原 `.first()` 点位）
  - `extract_inline_images_from_line` 与 `Paragraph`/`ListItem`/`Blockquote` 行内图片并排预览带

- [ ] **Step 1: 在 `editor_view.rs` 编写失败单元测试（TDD 红灯）**

在 `crates/zeroview-app/src/editor_view.rs` 测试区新增：

```rust
#[test]
fn multi_segment_display_offset_mapping_handles_br_newlines_accurately() {
    // 模拟 "第一行\n\n第三行" 三段（字节长度 9, 0, 9，段高 24, 24, 48）
    let segs = [(9usize, 24.0f32), (0, 24.0), (9, 48.0)];
    assert_eq!(locate_wrapped_segment(&segs, 0), (0, 0, 0.0));
    assert_eq!(locate_wrapped_segment(&segs, 9), (0, 9, 0.0));
    // 索引 10 位于第 2 段（空行）
    assert_eq!(locate_wrapped_segment(&segs, 10), (1, 0, 24.0));
    // 索引 11..=20 位于第 3 段
    assert_eq!(locate_wrapped_segment(&segs, 11), (2, 0, 48.0));
    assert_eq!(locate_wrapped_segment(&segs, 20), (2, 9, 48.0));

    // Y 坐标命中测试
    assert_eq!(hit_wrapped_segment_by_y(&segs, 10.0, false), Some((0, 0, 0.0)));
    assert_eq!(hit_wrapped_segment_by_y(&segs, 30.0, false), Some((1, 10, 24.0)));
    assert_eq!(hit_wrapped_segment_by_y(&segs, 70.0, false), Some((2, 11, 48.0)));
    assert_eq!(hit_wrapped_segment_by_y(&segs, -5.0, true), None);
    assert_eq!(hit_wrapped_segment_by_y(&segs, 120.0, true), None);
}

#[test]
fn runs_signature_distinguishes_font_features_and_extracts_inline_images() {
    let mut f1 = Font::default();
    let mut f2 = Font::default();
    f2.features = gpui::FontFeatures(Arc::new(vec![("sups".to_string(), 1)]));
    let r1 = vec![TextRun { len: 3, font: f1, color: gpui::black(), background_color: None, underline: None, strikethrough: None }];
    let r2 = vec![TextRun { len: 3, font: f2, color: gpui::black(), background_color: None, underline: None, strikethrough: None }];
    assert_ne!(runs_signature(&r1), runs_signature(&r2));

    let line = "看 ![徽章](https://a.test/b.svg) 与 <img src=\"pic.png\" alt=\"图\" style=\"zoom: 50%\" />";
    let specs = extract_inline_images_from_line(line, 100);
    assert_eq!(specs.len(), 2);
    assert_eq!(specs[0].url, "https://a.test/b.svg");
    assert_eq!(specs[0].alt, "徽章");
    assert_eq!(specs[1].url, "pic.png");
    assert_eq!(specs[1].alt, "图");
    assert!((specs[1].style_hints.zoom.unwrap() - 0.5).abs() < 0.001);
}
```

- [ ] **Step 2: 运行测试确认红灯**

Run: `CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-app multi_segment_display_`
Expected: FAIL，提示 `locate_wrapped_segment` / `extract_inline_images_from_line` 未定义。

- [ ] **Step 3: 统一收口 10 处多段 `WrappedLine`、补齐 `runs_signature` 哈希与挂载行内图片预览带**

1. **多段 `WrappedLine` 辅助函数（`editor_view.rs`）**：
   - 实现纯索引映射函数 `locate_wrapped_segment`、`hit_wrapped_segment_by_y` 以及 GPUI 包装函数：
     - `wrapped_lines_position_for_index(wrapped: &[WrappedLine], disp: usize, lh: Pixels) -> Option<Point<Pixels>>`
     - `wrapped_lines_index_for_position(wrapped: &[WrappedLine], local: Point<Pixels>, lh: Pixels, strict: bool) -> Option<usize>`
     - `wrapped_lines_selection_quads(wrapped: &[WrappedLine], sel: Range<usize>, bounds: Bounds<Pixels>, lh: Pixels, bg: Hsla) -> Vec<PaintQuad>`
     - `wrapped_lines_total_height(wrapped: &[WrappedLine], lh: Pixels) -> Pixels`
   - 逐一升级全部 10 处 `.first()` 调用点：`current_cursor_line_band`、`link_at_point_strict`、`link_at_point`、`caret_screen_x`、`move_vertical`（行内视觉行跨 `<br>` 段步进 + 跨逻辑行进末段）、`index_in_record`、`bounds_for_range`（IME）、打字机 `target_band`、`LiveLineElement::prepaint`（选区与光标）。
2. **`runs_signature` 与上下标/行内图芯片样式（`editor_view.rs`）**：
   - 在 `runs_signature` 遍历哈希 `r.font.features.0`（tag 与 value）；
   - 在 `build_projected_line_runs` 中：
     - 当 `st.subscript` 或 `st.superscript`（且 `!st.is_replaced`，即不可映射字符降级态）时，为 `f.features` 注入 OpenType `("subs", 1)` / `("sups", 1)` 并赋柔和色 `quote_text` 视觉区分；
     - 当 `st.inline_image` 时使用柔和芯片底色 `code_inline_bg` 与链接色（保持紧凑无干扰）。
3. **行内图片并排预览带（`editor_view.rs`）**：
   - 实现 `extract_inline_images_from_line(line_text: &str, line_start: usize) -> Vec<InlineImageSpec>`（解析 Markdown `![alt](url)` 与 HTML `<img ...>` 属性含 `alt`/`width`/`height`/`zoom`）；
   - 新增 `render_inline_image_strip`：横向换行 `flex_row().flex_wrap().items_end().gap(px(8.0)).mt(px(4.0))` 展示行内图片（接入本地/`RemoteHttp`/`DataUri` 统一引擎，单图高上限 `240px`、宽上限 `content_w`），左键点击任意图直接将光标定位到 `spec.full_range.start` 并聚焦编辑器展开源码；
   - 在 `Paragraph`、`ListItem`、`Blockquote` 块渲染中按需挂载该预览带，并在 `estimate_block_height` 对含行内图片特征的行适当增加预估高度。

- [ ] **Step 4: 运行全工作区测试与 clippy**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test --workspace
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo clippy --workspace --all-targets
```
Expected: 全绿，clippy 0 errors。

- [ ] **Step 5: 提交 Task 5**

```bash
git add crates/zeroview-app/src/editor_view.rs
git commit -m "feat(editor): 支持正文 <br> 多段真换行、上下标样式降级与行内图片并排预览带"
```

---

### Task 6: 代码块行号列（兼容软换行与 >120 行虚拟化）与可点击语言按钮触发

**Files:**
- Modify: `crates/zeroview-app/src/editor_view.rs`

**Interfaces:**
- Consumes: Task 1 `Document::set_code_block_language`；`config.show_line_numbers_in_code`
- Produces:
  - `editor_view::{CodeLangPickerRequest, EditorEvent::OpenCodeLangPicker, compute_code_gutter_width}`
  - `MarkdownEditor::set_code_block_language(&mut self, block_index: usize, new_lang: &str, cx: &mut Context<Self>)`

- [ ] **Step 1: 在 `editor_view.rs` 编写失败单元测试（TDD 红灯）**

在 `crates/zeroview-app/src/editor_view.rs` 测试区新增：

```rust
#[test]
fn code_gutter_width_scales_with_line_digits_and_has_min_floor() {
    let w_small = compute_code_gutter_width(5, 8.0);
    let w_hundred = compute_code_gutter_width(150, 8.0);
    let w_thousand = compute_code_gutter_width(1200, 8.0);
    assert!(w_small >= 34.0);
    assert!(w_hundred > w_small);
    assert!(w_thousand > w_hundred);
}
```

- [ ] **Step 2: 运行测试确认红灯**

Run: `CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-app code_gutter_width_`
Expected: FAIL，提示 `compute_code_gutter_width` 未定义。

- [ ] **Step 3: 实现代码块行号列与可点击语言按钮**

1. **数据结构与事件（`editor_view.rs`）**：
   - 定义 `#[derive(Clone, Debug)] pub struct CodeLangPickerRequest { pub block_index: usize, pub current_lang: String, pub position: Point<Pixels> }`；
   - 在 `EditorEvent` 新增 `OpenCodeLangPicker(CodeLangPickerRequest)`；
   - 新增公开方法 `pub fn set_code_block_language(&mut self, block_index: usize, new_lang: &str, cx: &mut Context<Self>)`：先提交 IME，若 `self.doc.set_code_block_language(block_index, new_lang)` 返回 `true` 则 `self.emit_changed(cx)`（同时避免破坏原光标或只读态误改）。
2. **行号列渲染（`BlockKind::CodeBlock`）**：
   - 实现 `compute_code_gutter_width(total_lines: usize, mono_char_w: f32) -> f32`；
   - 当 `self.config.show_line_numbers_in_code` 为真时：
     - 普通与虚拟化（`> 120` 行）两条路径统一按每行 `flex_row().items_start()` 左侧挂固定宽右对齐行号 `format!("{}", offset + 1)` + 右侧 `div().flex_1().min_w_0().child(live_line)`，软换行时行号严格对齐每条逻辑代码行首；
     - `show_fences == true` 时开/闭围栏行左侧放同宽 `w(px(gutter_w)).flex_shrink_0()` 空白占位，不计入代码行号；
   - `estimate_block_height` 对 `BlockKind::CodeBlock` 在 `show_line_numbers_in_code` 开启时扣除 `gutter_w`。
3. **可点击卡片头语言标签**：
   - 将卡片头左侧静态 `lang_label` 升级为可点击按钮（有语言展示语言名，无语言展示 `"纯文本"`，右侧带柔和 `▾` 符号）；
   - 大文件只读加载态（`self.doc.is_loading_full`）置灰不可点；
   - 正常态点击 `cx.stop_propagation()` 发射 `EditorEvent::OpenCodeLangPicker(CodeLangPickerRequest { block_index: block_ix, current_lang, position: ev.position })`。
   - **同步适配 `app_state.rs` 的 `EditorEvent` match 穷尽检查**（先在 `app_state.rs` 留好 `EditorEvent::OpenCodeLangPicker(_) => {}` 占位分支或在 Task 7 立即接线，确保 Task 6 编译 0 errors 0 warnings！）。

- [ ] **Step 4: 运行全工作区测试与 clippy**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test --workspace
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo clippy --workspace --all-targets
```
Expected: 全绿，clippy 0 errors。

- [ ] **Step 5: 提交 Task 6**

```bash
git add crates/zeroview-app/src/editor_view.rs crates/zeroview-app/src/app_state.rs
git commit -m "feat(editor): 实现代码块行号列并支持卡片头可点击语言标签触发"
```

---

### Task 7: 顶层可搜索代码块语言下拉选择器、偏好面板收口与 `README.md` 同步

**Files:**
- Modify: `crates/zeroview-app/src/app_state.rs`
- Modify: `crates/zeroview-app/src/panels.rs`
- Modify: `README.md`

**Interfaces:**
- Consumes: Task 2 `zeroview_export::POPULAR_CODE_LANGUAGES`、`zeroview_core::fuzzy_match_subsequence`；Task 6 `CodeLangPickerRequest`、`EditorEvent::OpenCodeLangPicker`、`MarkdownEditor::set_code_block_language`
- Produces:
  - `panels::{CodeLangPickerItem, build_code_lang_picker_items}`
  - 完整的顶层语言选择器弹窗 + 偏好面板「代码块显示行号」「图片保存目录」与动态「拖入图片复制到保存目录」

- [ ] **Step 1: 在 `panels.rs` 编写失败单元测试（TDD 红灯）**

在 `crates/zeroview-app/src/panels.rs` 测试区新增：

```rust
#[test]
fn code_lang_picker_items_fuzzy_filter_custom_entry_and_clear_option() {
    // 1. 空查询 + 当前有语言 -> 置顶提供清除项
    let empty_with_cur = build_code_lang_picker_items("", "rust");
    assert!(empty_with_cur.first().is_some_and(|i| i.is_clear && i.lang_id.is_empty()));
    assert!(empty_with_cur.iter().any(|i| i.lang_id == "typescript"));

    // 2. 模糊过滤命中 TypeScript/TSX
    let ts_items = build_code_lang_picker_items("ts", "rust");
    assert!(ts_items.iter().any(|i| i.lang_id == "typescript" || i.lang_id == "tsx"));

    // 3. 输入未知自定义语言 -> 追加自定义语言条目
    let custom = build_code_lang_picker_items("wgsl", "");
    assert!(custom.iter().any(|i| i.is_custom && i.lang_id == "wgsl"));

    // 4. 空查询 + 当前无语言 -> 不显示多余清除项
    let empty_no_cur = build_code_lang_picker_items("", "");
    assert!(!empty_no_cur.iter().any(|i| i.is_clear));
}
```

- [ ] **Step 2: 运行测试确认红灯**

Run: `CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test -p zeroview-app code_lang_picker_items_`
Expected: FAIL，提示 `build_code_lang_picker_items` 未定义。

- [ ] **Step 3: 实现顶层语言选择器、偏好面板收口与 `README.md` 同步**

1. **`crates/zeroview-app/src/app_state.rs`**：
   - 在 `ActivePopover` 新增 `CodeLangPicker(CodeLangPickerRequest)`；
   - 在 `ZeroViewApp` 新增 `code_lang_input: Entity<SimpleTextInput>`（`emit_nav_keys = true`）、`code_lang_selected: usize`、`image_folder_input: Entity<SimpleTextInput>`；
   - 在 `sync_input_themes`（同步搜索框/字体过滤框主题色的地方）同步 `code_lang_input` 与 `image_folder_input` 主题色；
   - 订阅 `code_lang_input` 的 `SimpleInputEvent::{Changed, MoveUp, MoveDown, Submitted, Cancelled}`：
     - `Changed`：重置 `code_lang_selected = 0`，`cx.notify()`；
     - `MoveUp` / `MoveDown`：在当前过滤结果列表中循环/钳位移动 `code_lang_selected`；
     - `Submitted`：应用当前选中项调用活动编辑器 `set_code_block_language(req.block_index, &item.lang_id, cx)`，清空 `active_popover = None` 并 `focus_active_editor(window, cx)`；
     - `Cancelled`：关闭 `active_popover = None` 并 `focus_active_editor(window, cx)`；
   - 订阅 `image_folder_input` 的 `SimpleInputEvent::Changed`：更新 `self.config.image_save_folder`（空串归一化回 `"./assets"`），立即 `sync_config_to_tabs(cx)` 与 `save_config`；打开偏好面板时回填当前 `self.config.image_save_folder` 到 `image_folder_input`；
   - 在 `EditorEvent::OpenCodeLangPicker(req)` 处理中：清空 `code_lang_input`、设 `code_lang_selected = 0`、置 `self.active_popover = Some(ActivePopover::CodeLangPicker(req))`、聚焦 `code_lang_input` 并 `cx.notify()`。
2. **`crates/zeroview-app/src/panels.rs`**：
   - 实现 `CodeLangPickerItem` 与 `build_code_lang_picker_items(query: &str, current_lang: &str) -> Vec<CodeLangPickerItem>`（复用 `zeroview_core::fuzzy_match_subsequence` 与 `zeroview_export::POPULAR_CODE_LANGUAGES`，自定义语言项自动清洗空白与换行）；
   - 在 `render_popovers_and_modals` 中渲染 `ActivePopover::CodeLangPicker(req)`：
     - `anchored().position(req.position).snap_to_window_with_margin(px(6.0))` 包裹 `popup_menu_box("code-lang-picker", 232.0)`；
     - 顶部渲染 `code_lang_input` 搜索框，下方渲染带滚动跟随的 `uniform_list` 或 `.max_h(px(260.0)).overflow_y_scroll()` 列表（配合 `UniformListScrollHandle::scroll_to_item` 确保 `↑`/`↓` 键盘导航自动滚入视野，所有条目加 `.flex_shrink_0()`），高亮 `code_lang_selected` 与当前语言勾选态，点击任意项立即更新代码块语言并恢复焦点；
   - 在偏好设置面板中补齐：
     - 「代码块显示行号」开关（绑定 `config.show_line_numbers_in_code`，同步标签页并落盘）；
     - 将既有「拖入图片复制到 `./assets`」文案更新为「拖入图片时复制到保存目录」；
     - 新增「图片保存目录」行与 `image_folder_input` 输入框（带 `${filename}.assets` 提示）。
3. **`README.md`**：
   - 补充子项目 D 阅读渲染能力说明：外链 `http(s)://` 与 `data:` 图片缓存加载、`%20` 路径解码与 `style="zoom:..."`、正文 `<br>` 换行与行内图片并排预览、`<sub>`/`<sup>` 与 `~下标~`/`^上标^`、`two-face` 现代语言高亮、代码块行号与可点击语言下拉选择器。

- [ ] **Step 4: 运行完整门禁（测试、Clippy、Linux/Windows 交叉编译）**

Run:
```bash
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo test --workspace
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo clippy --workspace --all-targets
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo check -p zeroview-core -p zeroview-workspace -p zeroview-export --target x86_64-unknown-linux-gnu
CARGO_TARGET_DIR=/Volumes/nick-disk/projects/tools/ZeroView_2/target cargo check -p zeroview-core -p zeroview-workspace -p zeroview-export --target x86_64-pc-windows-msvc
```
Expected: 全部测试通过（0 failed），clippy 0 errors，Linux/Windows 交叉编译 0 errors。

- [ ] **Step 5: 提交 Task 7**

```bash
git add crates/zeroview-app/src/app_state.rs crates/zeroview-app/src/panels.rs README.md
git commit -m "feat(app): 实现顶层可搜索代码语言选择器并补齐偏好面板行号与图片目录配置"
```
