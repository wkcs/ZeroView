# 子项目 D：高频阅读渲染大特性 — 设计规格说明书

> **版本状态**：设计定稿（已确认）
> **前置基线**：`main` 分支（已合入子项目 A 写作基础手感与安全底线、子项目 B 搜索/Quick Open/大纲检索体系、子项目 C 高频写作交互大特性）
> **依赖策略**：克制引入 2 个纯 Rust 零 C 依赖 crate：`two-face`（`default-features = false, features = ["syntect-fancy"]`）与 `ureq = "3"`（纯 Rust `rustls` + `gzip`，零 Tokio）；`data:` Base64 解码复用既有 `Cargo.lock` 中 `base64 = "0.22"`。

---

## 1. 目标与范围

### 1.1 核心目标
彻底解决打开真实技术博客、GitHub README、学术笔记与 Typora 迁移文档时的高频渲染失真与缺口，补齐「阅读美学 + 代码块专业度」闭环：

1. **统一图片管线（本地 + 外链 `http(s)://` + `data:` URI）**：
   - 修复 Markdown 独立图可选标题剥离（`![alt](pic.png "title")`）、尖括号空格路径（`<my pic.png>`）及同行多图（`![a](1.png) ![b](2.png)`）被误判为单个独立图的缺陷；
   - 本地图片路径支持 `%20`/UTF-8 中文 URL 百分号解码、`file://` 前缀与 `?query`/`#fragment` 剥离；
   - 原生加载 `http(s)://` 外链图片（独立有界网络池 + 10s 超时 + 15 MiB 体积硬上限 + 128 MiB 磁盘 LRU & 内存 LRU 双层缓存 + 离线降级/shields.io 胶囊兜底）与 `data:image/...` 内联图片（含 SVG 离线栅格化），全部复用既有长边与动图帧/像素防 OOM 预算；
   - HTML `<img>` 支持 Typora 高频 `style="zoom: 50%"` / `zoom: 0.5` 与 `max-width`，修复仅设 `height` 未设 `width` 时的拉伸变形；
   - 修复 `copy_image_on_drop` 开关真实生效（`false` 时直接引用原路径，含空格路径自动 `<...>` 包裹），并在偏好设置中补齐「图片保存目录」输入框与动态文案。
2. **行内 `<br>`、行内图片与 `<sub>`/`<sup>`（`~`/`^`）**：
   - 正文（段落/标题/列表/引用）内 `<br>` / `<br/>` / `<br />` 在实时预览下渲染为真实视觉换行（统一改造 `LiveLineElement` 全部 10 处 `.first()` 单段假设，光标移入自动展开 `<br>` 原文）；
   - 修复段落内 `<img ... />` 被 `HtmlHidden` 吞没消失与 `<img ...>` 裸露源码的问题；可编辑块保持单行连续 + 下方挂载横向换行**内联图片预览带**（支持并排徽章/混排图，点击直跳图片源码），只读 HTML 块内 `<p><img></p>` 真正行内混排；
   - 完整支持 `<sub>`/`<sup>` 与 Markdown `~下标~`/`^上标^`（严格免疫 `~~删除线~~`、`[^1]` 脚注、`$x^2$` 公式与含空白误配）：优先 Unicode 真上下标无损替换，含不可映射字符（如中文）自动降级为柔和样式 + OpenType `subs`/`sups`（补齐 `runs_signature` 哈希）；只读 HTML 块内直接真缩小字号与基线偏移渲染。
3. **现代代码高亮、代码块行号与可点击语言下拉选择器**：
   - 引入纯 Rust `two-face`（`syntect-fancy`），在 `zeroview-export` 维护全仓唯一 `OnceLock<SyntaxSet>` 与统一语言别名表并共享给 `zeroview-app`，原生支持 TypeScript/TSX、JSX、TOML、Kotlin、Swift、Dart、Dockerfile、Vue、Svelte、SCSS、PowerShell、Protobuf、GraphQL、Nix、Zig 等现代语言；
   - 接通 `config.show_line_numbers_in_code`（默认 `true`），按每行 `flex_row` 渲染右对齐行号列（兼容软换行、超过 120 行的代码块虚拟化行号偏移与围栏行对齐），并在偏好面板补齐开关；
   - 代码块左上角语言标签升级为可点击按钮，通过顶层 `ActivePopover::CodeLangPicker` 弹出可搜索语言下拉选择器（规避卡片 `.overflow_hidden()` 裁切，复用模糊打分与 `NavInput` 键盘流，支持自定义语言输入与一键清除语言，原位更新开围栏支持 Undo）。

### 1.2 明确不在本期范围
- GitHub Alerts (`> [!NOTE]`)、脚注双向跳转、`[TOC]` 自动目录、自动链接与引用式链接（归属后续现代语法专项）。
- 图片点击灯箱放大预览与图床上传集成（归属后续阅读增强与导出生态迭代）。
- 行内数学公式 `$...$` 从 Unicode 升级为 2D 盒模型（归属公式引擎专项）。

---

## 2. 总体架构与模块边界

采用**方案 A：统一有界图片引擎 + 无头语法/路径下沉 + 全仓单份共享 `two-face` `SyntaxSet` + 顶层 `ActivePopover` 语言选择器**。

```
Cargo.toml                             [修改] workspace 依赖新增 two-face (syntect-fancy)、ureq = "3"、base64 = "0.22"

crates/zeroview-core/src/
├── markdown.rs                        [修改] 抽离 parse_markdown_link_dest、修复 parse_standalone_image（标题/尖括号/同行多图）、
│                                             新增 InlineSpanKind::{LineBreak, Subscript, Superscript}、修复行内 <img ...>、
│                                             新增 ~下标~ / ^上标^（含 has_inline_syntax_byte 与防冲突守卫）
├── instant_render.rs                  [修改] InlineStyle 拆分 subscript/superscript + inline_image；统一文本替换管线支持
│                                             <br>→"\n"、行内 <img> 占位芯片与完整 Unicode 上下标优先替换 + 降级标记
├── document.rs                        [修改] 新增 Document::set_code_block_language（原位改 info_range，守卫 is_loading_full，支持 Undo）
└── lib.rs                             [修改] 导出新增类型/辅助函数并补充无头单测

crates/zeroview-export/src/
├── syntax_bundle.rs                   [新增] 全仓唯一 OnceLock<SyntaxSet>（two-face extra_newlines）、
│                                             normalize_syntax_lang、find_syntax_for_lang、POPULAR_CODE_LANGUAGES
├── html.rs                            [修改] 改用 syntax_bundle 共享 SyntaxSet 与别名解析
├── assets.rs                          [修改] 新增 ImageSourceKind、classify_image_source、percent_decode_path、
│                                             增强 resolve_image_path_candidates、公开 format_image_ref（含空格 <...>）
└── lib.rs                             [修改] 导出 syntax_bundle 与 assets 新增符号并补充单测

crates/zeroview-app/src/
├── syntax.rs                          [修改] 复用 zeroview_export::shared_syntax_set 与 find_syntax_for_lang（零重复加载）
├── image_fast.rs                      [修改] 扩展为统一有界图片引擎（本地 + RemoteHttp 独立 4 线程池 zv-net-img + DataUri），
│                                             10s 超时、15 MiB 单图上限、128 MiB 磁盘 LRU + 内存有界缓存、SVG 离线栅格化、失败重试
├── html_render.rs                     [修改] 支持 style="zoom: ..." / max-width、修复仅 height 等比推宽、接入统一图片引擎、
│                                             flush_inline 真正内联排布 <img>、只读 <sub>/<sup> 真缩小字号与基线偏移
├── editor_view.rs                     [修改] 修复 copy_image_on_drop；ImageBlock 接入外链/data: 加载态与错误重试卡；
│                                             10 处 .first() 统一收口多段 WrappedLine 映射；runs_signature 补齐 features 哈希；
│                                             Paragraph/ListItem/Blockquote 行内图片并排预览带；CodeBlock 行号列与可点击语言按钮
├── app_state.rs                       [修改] 新增 ActivePopover::CodeLangPicker、code_lang_input / image_folder_input（主题同步）
└── panels.rs                          [修改] 顶层渲染可搜索代码语言下拉选择器；偏好面板补齐「代码块显示行号」开关与「图片保存目录」输入框
```

---

## 3. 详细模块设计

### 3.1 统一图片管线（路径解码、外链/`data:` 有界加载、`zoom` 与 `copy_image_on_drop`）

#### 3.1.1 Markdown 图片 URL 解析与导出路径工具（`markdown.rs` + `assets.rs`）
1. **统一目标解析器 `parse_markdown_link_dest(raw: &str) -> Option<(String, Option<String>)>`（`markdown.rs`）**：
   - 输入为 `(...)` 括号内部原始文本 `raw.trim()`：
   - 若以 `'<'` 开头：查找首个未转义的 `'>'` 提取目标 URL（允许内部空格），其后仅允许为空白或合法可选标题（`"..."` / `'...'` / `(...)`），若含多余非标题尾随内容则返回 `None`；
   - 否则：扫描至首个空白字符作为目标 URL（要求括号平衡且不含控制字符），其后同样允许为空白或合法可选标题；
   - 统一用于 `parse_standalone_image` 与 `try_parse_link_or_image`。
2. **修复 `parse_standalone_image`（`markdown.rs`）**：
   - 从行首 `trim()` 起严格匹配完整 `![alt](dest ...)`：
     - 解析 `alt` 时支持转义 `\]` 与嵌套方括号 `[]`；
     - 闭合 `]` 后必须紧跟 `(`，扫描对应平衡闭合 `)`；
     - **关键修复**：闭合 `)` 之后若仍存在非空白字符（例如 `![a](1.png) ![b](2.png)`），返回 `None` 使其回归 `BlockKind::Paragraph` 作为行内并排图片处理；
     - 调用 `parse_markdown_link_dest` 提取干净 `url`（剥离 `"title"` 与尖括号）。
3. **路径分类、百分号解码与 `format_image_ref`（`zeroview-export/src/assets.rs`）**：
   - `pub enum ImageSourceKind { Local, RemoteHttp(String), DataUri(String) }`；
   - `pub fn classify_image_source(raw: &str) -> ImageSourceKind`：先去首尾空白与 `<` `>`；大小写不敏感匹配 `http://` / `https://` 返回 `RemoteHttp`，匹配 `data:` 返回 `DataUri`，其余返回 `Local`；
   - `pub fn percent_decode_path(raw: &str) -> String`：按字节流将合法 `%HH` 十六进制序列还原为原始字节再做有损 UTF-8 解码（仅当解码序列合法 UTF-8 时采用，遇非法 `%` 原样保留字符不 panic）；
   - `resolve_image_path_candidates(raw_url, doc_path, workspace_root)`：
     - 若 `classify_image_source` 非 `Local` 直接返回空 `Vec`；
     - 剥离 `file://` 前缀（兼容 Windows `file:///C:/...` 去掉多余前导 `/`）与尾部 `?query` / `#fragment`；
     - 生成候选列表时对「原始路径」与「`percent_decode_path` 解码后路径」分别构建相对文档目录 / 工作区根目录 / 绝对路径候选并保序去重（同时兼容字面含 `%` 的本地文件名与 Typora `%20`/中文编码路径）；
   - `pub fn format_image_ref(source_path: &Path, doc_path: Option<&Path>, alt: &str) -> String`：
     - 若 `source_path` 位于 `doc_path` 所在目录（或其同盘符相对可达）优先生成 POSIX `/` 相对路径，否则生成规范路径；
     - 若路径含空白、`(`、`)` 或 `<` `>`，用 `<...>` 包裹（否则裸写），返回 `format!("![{alt}]({dest})")`；`import_image_file` 同步复用该函数。
4. **修复 `copy_image_on_drop`（`editor_view.rs::on_drop_paths`）**：
   - 拖入图片文件时读取 `self.config.copy_image_on_drop`：
     - `true`：保持既有后台调用 `import_image_file(&path, doc_path, &assets_dir)` 复制并插入；
     - `false`：不复制文件，直接调用 `format_image_ref(&path, doc_path, &alt)` 插入原图引用（并弹出中文 Toast `"已插入图片引用"`）。

#### 3.1.2 统一有界图片加载与双层缓存引擎（`zeroview-app/src/image_fast.rs`）
1. **统一状态与键结构**：
   - 新增 `pub enum RemoteOrDataImageState { Loading, Ready(Arc<RenderImage>, gpui::Size<f32>), Failed(String) }`（本地图片继续沿用快速 `LocalImageState` + `FastLocalImageAsset`，外链与 `data:` 走 `RemoteImageState` 统一解码输出 `Arc<RenderImage>` 直接交给 `gpui::img(render_image)`，零二次加载开销）；
   - 新增独立 4 线程网络拉取池 `zv-net-img`（通过 `OnceLock` + 有界通道队列管理，绝不占用 `io_pool::zv-io-bg` / `zv-io-hi`）；
   - `ureq::Agent` 配置：全局请求总超时 `10s`、最大重定向 `5`、仅允许 `http://` / `https://`、标准 `User-Agent: ZeroView/0.1`、显式拒绝非 HTTP(S) 重定向目标；
   - 流式下载硬上限 `MAX_REMOTE_IMAGE_BYTES = 15 * 1024 * 1024`（15 MiB）：读取最多 `MAX_REMOTE_IMAGE_BYTES + 1` 字节，超限立即中止并返回中文错误 `"图片体积超过 15MB 限制"`。
2. **内存 + 磁盘双层 LRU 缓存**：
   - **内存缓存**：维护最近使用顺序（访问命中移至队尾），受 `REMOTE_MEM_ENTRY_LIMIT = 128` 与 `REMOTE_MEM_PIXEL_BUDGET = 64_000_000`（约 256MB RGBA 像素上限）双约束淘汰，超限时优先回收最久未使用条目；
   - **磁盘缓存（仅针对 `RemoteHttp`）**：
     - 目录：`directories::ProjectDirs::from("dev", "zeroview", "ZeroView")` 下 `cache_dir()/remote_images/`（取不到则回退 `std::env::temp_dir().join("zeroview-remote-images")`）；
     - 文件名：URL 稳定 128-bit 双种子哈希（十六进制）+ 扩展名提示（如 `.bin`）；
     - 写入采用同目录临时文件 + 原子 `rename` 避免并发读写撕裂；
     - 磁盘总配额 `REMOTE_DISK_CACHE_MAX_BYTES = 128 * 1024 * 1024`（128 MiB）：每次写入后若目录超限，按文件 `mtime` 升序清理最旧缓存直至低于 `96 MiB`（留滞回区间防高频扫盘）；
     - 读取命中磁盘缓存后刷新 `mtime` 并直接进入统一解码器，免网络请求秒开。
3. **`data:` URI 解析与共享有界解码器**：
   - 纯函数 `decode_data_uri_image(uri: &str) -> Result<(Vec<u8>, Option<String>), String>`：
     - 解析 `data:<mime>[;charset=...][;base64],<payload>`，校验 `<mime>` 以 `image/` 开头；
     - 支持 `;base64`（过滤空白后经 `base64::engine::general_purpose::STANDARD` 解码，解码前校验估算长度 ≤ `15 MiB`）与非 Base64 URL 编码载荷（针对 `data:image/svg+xml,...`）；
   - 共享解码入口 `decode_image_bytes_bounded(bytes: &[u8], mime_or_url_hint: Option<&str>) -> Result<(Arc<RenderImage>, gpui::Size<f32>), String>`：
     - 检测 SVG（MIME 含 `svg`、URL 路径以 `.svg` 结尾、或去前导空白/BOM 后以 `<svg` / `<?xml` 含 `<svg` 开头）：使用 `usvg::Tree::from_data`（默认不加载外部资源与脚本）+ `resvg::render` 按 2x 清晰度栅格化（长边上限 `MAX_DISPLAY_EDGE_PX = 1600`），转为 BGRA `RenderImage`；
     - 光栅/动图：复用既有 `decode_gif_frames`、`decode_webp_frames` 与 `static_frame`（严格执行 `MAX_DISPLAY_EDGE_PX = 1600`、`MAX_ANIMATION_EDGE_PX = 900`、`MAX_ANIMATION_FRAMES = 240`、`MAX_ANIMATION_PIXELS = 24_000_000`）；
   - 提供 `retry_remote_image(url: &str)` 清除失败缓存并重新入队，供失败占位卡点击「重试」使用；
   - **UI 唤醒机制**：沿用既有 `spawn_image_probes` 模式，渲染期间仅收集待加载的远程/`data:` 键，通过 `spawn_remote_image_loads` 派发至 `zv-net-img` 池并在完成后经 `cx.spawn` 回调 `cx.notify()` 触发精准重绘（`render()` 保持零阻塞）。
4. **渲染呈现与降级（`editor_view.rs` + `html_render.rs`）**：
   - `BlockKind::ImageBlock`：仅在光标激活或展开源码态下显示原始 Markdown 行；非编辑态遇到 `RemoteHttp` / `DataUri` 时接入统一引擎：
     - `Loading` → 居中轻量「正在加载图片…」占位框；
     - `Ready` → 居中渲染真图（应用 `fitted_image_box`）+ alt 图注；
     - `Failed` → 若为 `shields.io` 链接无缝降级渲染原生色点胶囊；否则渲染紧凑错误卡（展示失败原因与「重试」按钮，点击图标/文字或点击「编辑源码」可切回源码）。

#### 3.1.3 HTML `<img>` 的 `zoom` 缩放与等比高度修复（`html_render.rs`）
- 在 `html_render.rs` 扩展 `parse_img_style_hints(attrs)` 解析：
  - `style="zoom: 50%"` → `0.5`、`style="zoom: 0.5"` → `0.5`（钳位至 `0.05..=4.0`）；
  - `style="max-width: ..."`（支持 `px` 与 `%`）；
- 纯计算函数 `compute_html_img_display_size(intrinsic, width_hint, height_hint, zoom, max_width_hint, container_max_w) -> (f32, f32)`：
  1. 确定基准 `(w, h)`：
     - 同时给出 `width` 与 `height`：直接采用；
     - 仅给出 `width`：按原图比例 `h = w * (ih / iw)`；
     - **仅给出 `height`（修复变形 Bug）**：按原图比例 `w = h * (iw / ih)`；
     - 均未给出：采用原图 `(iw, ih)`；
  2. 应用 `zoom`：`w *= zoom; h *= zoom;`；
  3. 确定有效最大宽 `eff_max_w = max_width_hint.map(|m| m.min(container_max_w)).unwrap_or(container_max_w)`：若 `w > eff_max_w`，等比缩放 `(w, h)` 使 `w == eff_max_w`。
- 同时将 `render_html_img` 接入统一图片引擎，完整支持本地、`http(s)://`（含失败回退 shields.io 胶囊）与 `data:` URI。

---

### 3.2 行内 `<br>` 真换行、行内图片预览带与 `<sub>`/`<sup>`（`~`/`^`）

#### 3.2.1 行内解析与投影（`zeroview-core/src/markdown.rs` + `instant_render.rs`）
1. **语法解析（`markdown.rs`）**：
   - `has_inline_syntax_byte` 与主循环快跳白名单补入 `b'^'`；
   - `InlineSpanKind` 更新：
     - 新增 `LineBreak`（匹配大小写不敏感 `<br>` / `<br/>` / `<br />`）；
     - 拆分原 `SubSup` 为 `Subscript` 与 `Superscript`；
     - 行内 `<img ...>` / `<img ... />`（大小写不敏感，不要求闭合斜杠）解析为 `InlineSpanKind::Image`：`open_marker = full_range`、`content_range = empty`（`full_range` 指向完整 `<img ...>` 标签以便渲染层提取 `width`/`height`/`zoom`/`alt`），`url = Some(src)`（若无有效 `src` 则不误吞为隐藏标签）。
   - `~下标~` 与 `^上标^` 规则（仅在 `~~删除线~~` 与 `$math$` 之后扫描）：
     - `~下标~`：开 `~` 后不能紧跟 `~`；向右扫描首个未转义且**非 `~~` 组成部分**的 `~`；内容非空且不含空白字符（`is_whitespace()`）；
     - `^上标^`：开 `^` 前一字节不能是 `b'['`（彻底免疫 `[^1]` 脚注），后一字节不能是 `b'^'`；向右扫描首个未转义的 `^`；内容非空且不含空白、`[`、`]`、`^`。
2. **投影替换与 Unicode 上下标表（`instant_render.rs`）**：
   - `InlineStyle` 将 `subsup: bool` 替换为 `pub subscript: bool`、`pub superscript: bool`，新增 `pub inline_image: bool`；
   - 统一内部替换表 `TextReplacement { range: Range<usize>, display: String, style_patch }`（保持 `is_replaced = true` 与 `OffsetSegment { display_range, buffer_range }`）：
     - `LineBreak`（非光标触碰）：`full_range` → `"\n"`；光标移入/选区触碰 `full_range` 自动展开 `<br>` 原文；
     - 行内 `Image`（非光标触碰）：
       - Markdown `![alt](url)` 若 `alt` 非空保持显示 `alt` 并置 `inline_image: true`；若 `alt` 为空则 `full_range` 替换为 `"[图片]"`（`inline_image: true`、`is_replaced: true`）；
       - HTML `<img ...>` 则 `full_range` 替换为 `format!("[{alt}]")`（无 `alt` 用 `"[图片]"`，`inline_image: true`、`is_replaced: true`）；
     - `Subscript` / `Superscript`（非光标触碰）：
       - 调用 `try_to_unicode_subscript(text)` / `try_to_unicode_superscript(text)`：
         - 上标覆盖：`0`–`9`、`+ - = ( )`、小写 `a`–`z`（除 Unicode 无标准码位的 `q` 共 25 个）、大写 `A B D E G H I J K L M N O P R T U V W`；
         - 下标覆盖：`0`–`9`、`+ - = ( )`、小写 `a e h i j k l m n o p r s t u v x`；
       - 若全串均可映射 → 隐藏开闭标记并将 `content_range` 替换为 Unicode 上下标串（`is_replaced: true`）；
       - 若任一字符不可映射（如中文 `<sup>注</sup>`、`<sub>说明</sub>`、含 `q`）→ 仅隐藏开闭标记、保留完整原文不混杂残缺字形，并置 `style.subscript = true` / `style.superscript = true` 交由渲染层做优雅降级。

#### 3.2.2 `LiveLineElement` 10 处多段 `WrappedLine` 统一改造（`editor_view.rs`）
- 抽出 3 个纯辅助函数处理 `wrapped_lines: &[WrappedLine]`（兼容任意数量由 `'\n'` 拆出的逻辑分段及各段内软折行）：
  1. `wrapped_lines_position_for_index(wrapped: &[WrappedLine], disp_idx: usize, lh: Pixels) -> Option<Point<Pixels>>`：遍历各段，第 `k` 段覆盖 `[seg_start, seg_start + wl.len()]`，命中后返回 `point(pt.x, y_acc + pt.y)`；未命中推进 `seg_start += wl.len() + 1`（跨越 1 字节 `'\n'`）、`y_acc += wl.size(lh).height`。
  2. `wrapped_lines_index_for_position(wrapped: &[WrappedLine], local: Point<Pixels>, lh: Pixels, strict: bool) -> Option<usize>`：按 `local.y` 落入的段范围 `[y_acc, y_acc + seg_h)` 定位分段（非严格模式首尾钳位至首/末段），局部坐标换算后加回 `seg_start`。
  3. `wrapped_lines_selection_quads(wrapped: &[WrappedLine], sel: Range<usize>, bounds: Bounds<Pixels>, lh: Pixels, bg: Hsla) -> Vec<PaintQuad>`：逐段求交集 `seg_sel = sel.start.max(seg_start)..sel.end.min(seg_end)`，段内复用软折多行高亮矩形逻辑（并在选中包含段尾 `'\n'` 时画至段右缘，提供连续跨行选区反馈）。
- 同步改造全部 10 处 `.first()` 调用点：`current_cursor_line_band`、`link_at_point_strict`、`link_at_point`、`caret_screen_x`、`move_vertical`（行内视觉行上/下步进跨 `<br>` 分段 + 跨逻辑行进入末分段）、`index_in_record`、`bounds_for_range`（IME）、打字机 `target_band`、`LiveLineElement::prepaint`（选区与光标）。
- **`runs_signature` 补齐 `FontFeatures` 哈希**：在 `editor_view.rs` 的 `runs_signature` 中遍历哈希 `r.font.features.0`（tag 与 value），对降级态 `subscript`/`superscript` run 附加 `FontFeatures(Arc::new(vec![("subs" / "sups", 1)]))` 与柔和主题色（如 `quote_text` / `accent` 轻染），确保缓存绝不串帧。

#### 3.2.3 行内图片预览带与只读 HTML 块混排（`editor_view.rs` + `html_render.rs`）
- **可编辑块（`Paragraph` / `ListItem` / `Blockquote`）**：
  - 新增提取函数 `extract_inline_images_from_line(line_text: &str, line_start: usize) -> Vec<InlineImageSpec>`（基于 `parse_inline_spans`，同时支持 Markdown `![alt](url)` 与 HTML `<img ...>`，携带 `full_range`、`url`、`alt` 及解析出的 `width`/`height`/`zoom`）；
  - 当列表非空时，在 `LiveLineElement` 下方渲染 `div().w_full().flex().flex_row().flex_wrap().items_end().gap(px(8.0)).mt(px(4.0))` 预览带，单图经统一图片引擎渲染（最大高 `240px`、最大宽 `content_w`），点击单图定位光标到 `spec.full_range.start` 立即展开源码供编辑；
  - `estimate_block_height` 在块含行内图片特征（`![` 或 `<img`）时追加合理预估预览带高度，避免虚拟滚动跳跃。
- **只读 HTML 块（`html_render.rs`）**：
  - `flush_inline` 遇到含 `<img>` 子节点时改为 `flex_row().flex_wrap().items_center().gap(px(4.0))` 真正行内并排渲染图片（支持 `<p align="center"><img ...><img ...></p>` 与 `zoom`）；
  - 只读 HTML 块内的 `<sub>` / `<sup>` 在行内流中渲染为真实缩小字号（`font_size * 0.78`）并辅以 `pt(px(3.0))`（下标下沉）/ `pb(px(4.0))`（上标上抬），完整支持中文图注与注释。

---

### 3.3 现代代码高亮、代码块行号、语言下拉选择器与偏好收口

#### 3.3.1 全仓共享 `two-face` 语法包（`zeroview-export/src/syntax_bundle.rs`）
- 新增模块 `crates/zeroview-export/src/syntax_bundle.rs` 并从 `zeroview-export/src/lib.rs` 导出：
  - `pub fn shared_syntax_set() -> &'static SyntaxSet`：全仓唯一 `OnceLock<SyntaxSet>`，通过 `two_face::syntax::extra_newlines()` 加载；
  - `pub fn normalize_syntax_lang(lang: &str) -> Option<&'static str>`（或归一化字符串映射表）：
    - 明确识别 `""` / `"plain"` / `"text"` / `"txt"` / `"plaintext"` 返回 `None`（不着色）；
    - 映射高频现代语言别名：`ts`/`typescript`、`tsx`、`jsx`、`js`/`mjs`/`cjs`、`py`/`python3`、`rs`/`rust`、`sh`/`zsh`/`fish`/`shell`/`bash`、`yml`/`yaml`、`toml`、`dockerfile`/`docker`、`kt`/`kts`/`kotlin`、`swift`、`dart`、`vue`、`svelte`、`scss`/`sass`、`ps1`/`pwsh`/`powershell`、`proto`/`protobuf`、`nix`、`zig`、`graphql`/`gql`、`cs`/`csharp`/`c#`、`cpp`/`c++`/`cc`/`cxx`、`objc`/`objective-c`、`md`/`markdown`、`jsonc`/`json5`、`sql`/`postgres`/`mysql`/`sqlite`、`diff`/`patch`、`ini`/`conf`/`cfg`、`tex`/`latex` 等；
  - `pub fn find_syntax_for_lang<'a>(ss: &'a SyntaxSet, lang: &str) -> Option<&'a SyntaxReference>`：先做空白清理与小写归一化，先按别名映射查找再回退 `ss.find_syntax_by_token` / `ss.find_syntax_by_extension` / `ss.find_syntax_by_name`；
  - `pub const POPULAR_CODE_LANGUAGES: &[(&str, &str)]`：36+ 常用现代语言（标识 + 展示名）供语言下拉选择器与模糊搜索复用；
  - `zeroview-export/src/html.rs` 与 `zeroview-app/src/syntax.rs` 均统一调用 `shared_syntax_set()` 与 `find_syntax_for_lang()`，消除两份 `SyntaxSet` 重复内存占用。

#### 3.3.2 代码块行号列（`editor_view.rs`）
- 读取 `self.config.show_line_numbers_in_code`：
  - 纯函数 `compute_code_gutter_width(total_lines: usize, mono_char_w: f32) -> f32`：`digits = total_lines.max(1).to_string().len().max(2)`，返回 `(digits as f32 * mono_char_w + 18.0).max(34.0)`；
  - 代码体每一行包在 `div().w_full().min_w_0().flex().flex_row().items_start()`：
    - 左侧固定宽行号列 `div().w(px(gutter_w)).flex_shrink_0().pr(px(12.0)).text_right().font(mono_font).text_size(px(code_sz * 0.9)).line_height(relative(code_lh)).text_color(syntax_marker).child(format!("{}", offset + 1))`；
    - 右侧 `div().flex_1().min_w_0().child(live_line)`；
  - 虚拟化路径（超过 `CODE_BLOCK_VIRTUAL_THRESHOLD = 120` 行）严格使用真实行号 `offset + 1`；
  - 围栏展开态（`show_fences == true`）下，开/闭围栏行左侧放置同宽 `w(px(gutter_w)).flex_shrink_0()` 空白占位，保持代码列垂直齐整；
  - `estimate_block_height` 在 `show_line_numbers_in_code == true` 时扣除 `gutter_w` 计算 `mono_cpr`。

#### 3.3.3 顶层可搜索代码块语言下拉选择器（`document.rs` + `editor_view.rs` + `app_state.rs` + `panels.rs`）
1. **`Document::set_code_block_language(&mut self, block_index: usize, new_lang: &str) -> bool`（`document.rs`）**：
   - 守卫 `if self.is_loading_full { return false; }`；
   - 读取 `blocks.get(block_index)` 的 `BlockKind::CodeBlock { info_range, .. }`；
   - 清理 `new_lang`（去除换行与首尾空白，仅保留首个非空白 token）；
   - 读取原 `info_str = buffer.slice_string(info_range)`：
     - 若原 `info_str` 包含尾随元信息（如 `rust title="main.rs"`），仅替换前导空白后的首个语言 token，完整保留尾随元信息；若 `new_lang` 为空则去除首 token 与多余前导空白；
     - 经 `replace_range_with_selection` 原位替换（增量重解析 + 单步撤销），内容无变化时直接返回 `false`。
2. **编辑器触发与顶层弹窗（`editor_view.rs` + `app_state.rs` + `panels.rs`）**：
   - `pub struct CodeLangPickerRequest { pub block_index: usize, pub current_lang: String, pub position: Point<Pixels> }`；
   - `EditorEvent::OpenCodeLangPicker(CodeLangPickerRequest)`；
   - 代码块卡片头左侧语言标签（原静态文本）在 `!self.doc.is_loading_full` 时改为可点击按钮（hover 轻底色 + 柔和 `▾` 提示，显示原语言名或 `"纯文本"`），点击 `cx.stop_propagation()` 发射 `OpenCodeLangPicker`；
   - `ZeroViewApp` 新增 `ActivePopover::CodeLangPicker(CodeLangPickerRequest)`、`code_lang_input: Entity<SimpleTextInput>`（开启 `emit_nav_keys = true`、同步主题色、占位符 `"搜索或输入语言…"`）与 `code_lang_selected: usize`；
   - 抽离纯函数 `build_code_lang_picker_items(query: &str, current_lang: &str) -> Vec<CodeLangPickerItem>`：
     - 复用 `zeroview_core::fuzzy_match_subsequence` 对 `POPULAR_CODE_LANGUAGES` 匹配打分排序；
     - 当 `query.trim()` 非空且不完全等于列表中任一语言 id 时，追加「使用自定义语言：`{token}`」项；
     - 当 `query.trim()` 为空且 `current_lang` 非空时，置顶提供「清除语言（纯文本）」项；
   - 交互闭环：打开自动清空并聚焦 `code_lang_input`；在 `ZeroViewApp` 订阅 `code_lang_input` 的 `SimpleInputEvent::{Changed, MoveUp, MoveDown, Submitted, Cancelled}`，输入实时过滤并复位 `code_lang_selected = 0`，`↑`/`↓` 切换高亮、`Enter` 或点击任意项立即调用 `ed.set_code_block_language(block_index, lang, cx)` + 关闭弹窗 + 恢复编辑器焦点、`Esc`（`Cancelled`）或点击遮罩关闭并恢复编辑器焦点；
   - 渲染位置：在 `render_popovers_and_modals` 使用 `anchored().position(req.position).snap_to_window_with_margin(px(6.0))` + `popup_menu_box("code-lang-picker", 230.0)`（内部列表 `.max_h(px(260.0)).overflow_y_scroll()`，所有条目加 `.flex_shrink_0()`），彻底免疫代码块 `.overflow_hidden()` 裁切。

#### 3.3.4 偏好设置面板收口（`panels.rs` + `app_state.rs`）
- 在偏好设置弹窗中：
  - 新增「代码块显示行号」开关（`config.show_line_numbers_in_code`），切换即 `sync_config_to_tabs` + `save_config`；
  - 将「拖入图片复制到目录」开关标签更新为动态/准确中文文案「拖入图片时复制到保存目录」，移除硬编码 `"./assets"`；
  - 新增 `image_folder_input: Entity<SimpleTextInput>`（同步主题色、占位符 `"./assets 或 ${filename}.assets"`），随打开偏好面板回填 `config.image_save_folder`，编辑变更时实时更新 `config.image_save_folder`（空串回退 `"./assets"`）并持久化同步到全部已开标签页。

---

## 4. 错误处理与安全边界

- **远程图片防滥用与离线韧性**：仅允许 `http(s)://`，禁止 `file://` 重定向，硬上限 `15 MiB`、`10s` 超时、`5` 次重定向，解码复用既有 `MAX_DISPLAY_EDGE_PX` / `MAX_ANIMATION_PIXELS` 防 OOM；网络或磁盘缓存目录不可写时静默降级为纯内存缓存，绝不 panic。
- **SVG 安全**：`usvg` 默认不执行脚本、不发起外部资源请求，仅将纯矢量安全栅格化。
- **跨平台无头编译**：`two-face` 严格禁用 `onig` 默认 feature（仅启 `syntect-fancy`），`ureq` 使用纯 Rust `rustls`，`zeroview-core` / `zeroview-workspace` / `zeroview-export` 保持 Linux (`x86_64-unknown-linux-gnu`) 与 Windows (`x86_64-pc-windows-msvc`) `0 errors` 交叉编译通过。
- **大文件只读保护**：`is_loading_full == true` 时，`Document::set_code_block_language` 拒绝修改且代码块语言按钮不可点击；拖入图片 `on_drop_paths` 同样守卫 `is_loading_full`。

---

## 5. 测试与验收计划

| 层级 | 模块 | 核心验证场景 |
| :--- | :--- | :--- |
| 单元测试 | `zeroview-core/src/markdown.rs` & `instant_render.rs` & `document.rs` | `parse_markdown_link_dest` / `parse_standalone_image`（标题剥离、`<space>`、同行多图回归段落）；`<br>`、`<img ...>` / `<img ... />`、`<sub>`/`<sup>`、`~下标~`/`^上标^` 与 `~~删除线~~`/`[^1]`/`$x^2$`/空白防误判；`ProjectedLine` `<br>`→`'\n'` 替换与光标展开、Unicode 上下标映射与中文降级；`Document::set_code_block_language`（含尾随元信息保留、空语言清除、只读守卫与 Undo） |
| 单元测试 | `zeroview-export/src/assets.rs` & `syntax_bundle.rs` & `html.rs` | `classify_image_source`、`percent_decode_path`（`%20`、UTF-8 中文、非法 `%` 安全保留）、`resolve_image_path_candidates`、`format_image_ref`（含空格 `<...>`）；`shared_syntax_set` 与 `find_syntax_for_lang` 命中 TypeScript/TSX/TOML/Kotlin/Swift/Dockerfile/Vue/SCSS/PowerShell/Protobuf/Nix 与 `plain`→`None`；`markdown_to_html_fragment` 渲染 TypeScript/TOML 高亮片段 |
| 单元测试 | `zeroview-app` | `decode_data_uri_image`（PNG/SVG Base64、URL 编码 SVG、超 15MB 拦截、非图片 MIME 拦截）；磁盘缓存配额淘汰逻辑；`compute_html_img_display_size`（`zoom: 50%`、`zoom: 0.5`、`max-width`、仅 `height` 等比推宽）；多段 `WrappedLine` 位置/命中/跨 `<br>` 选区辅助函数；`runs_signature` 对 `FontFeatures` 哈希敏感性；`extract_inline_images_from_line`；`compute_code_gutter_width`；`build_code_lang_picker_items` 模糊排序/自定义输入/清除项 |
| 集成门禁 | 全工作区 | `cargo test --workspace` 全通过、`cargo clippy --workspace --all-targets` 零错误、Linux/Windows 无头 crate 交叉编译零错误 |
