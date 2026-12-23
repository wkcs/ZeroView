# ZeroView

一款基于 **纯 Rust + GPUI**（Zed 开源的 GPU 加速 UI 框架）开发的跨平台（Windows / macOS / Linux）轻量级、高速、超低内存占用 Markdown 编辑与阅读软件，致力于提供 Typora 般简洁优雅的无缝写作与阅读体验。

## 核心特性

- **无缝即时渲染（Live Preview）**：单画布 Markdown 编辑体验，光标离开语法区间时自动折叠 `**`、`*`、`` ` ``、`[text](url)` 等行内标记并以纯净排版呈现；空行保持恒定 `1.0x` 行高，标题在实时预览下始终零位移并在左侧留白处外挂 `H1`–`H6` 柔和徽标，彻底消除光标移动时的垂直与水平硬跳。
- **智能写作输入与结构化换行**：
  - **自动配对与选区包裹**：支持括号、引号与 Markdown 行内标记（`*`、`_`、`~`、`` ` ``、`$`）自动配对、选区一键包裹、闭合符跳过及成对退格（严格隔离 IME 组合态，代码块内自动收窄避免干扰语法）
  - **代码块围栏闭合与自动缩进**：输入 ```` ```lang ```` / `~~~lang` / `$$` 回车自动补齐闭合围栏，代码块内回车继承前导缩进，支持多行 `Tab` / `Shift+Tab` 整体缩进/反缩进、嵌套列表升降级及空行 `Enter` / 行首 `Backspace` 逐级反缩进
  - **结构化软/硬换行（`Shift+Enter`）**：支持段落硬换行、列表/引用续行不拆项，以及 GFM 表格单元格内多行换行（自动与 `<br>` 双向同步）
- **源码模式（`Ctrl+/` / `⌘/`）**：在即时渲染模式与完整语法高亮 Markdown 源码之间零拷贝瞬时切换。
- **Typora 风格工作区**：
  - 可折叠侧边栏（`Ctrl+Shift+L` / `⌘⇧L`），内置**文件资源管理器**、支持过滤与折叠的**实时大纲导航（`H1`–`H6`）**以及**工作区全局搜索（`Ctrl+Shift+F` / `⌘⇧F`）**
  - **专注模式（`F8`）**与**真正居中打字机模式（`F9`）**：按视口高度动态留白并在打字、导航、点击后将当前视觉行精准居中，滚轮或滚动条自由浏览绝不回弹
  - **编辑器画布动态右键菜单**：按光标、选区、超链接、表格单元格与代码块上下文动态拼装快捷操作（链接跳转/复制、表格行列增删、剪贴板、格式与段落插入）
  - 内置 11 款主题（亮色：**GitHub**、**Vue**、**Newsprint**、**Gothic**、**Pixyll**、**Whitey**、**Solarized Light**；暗色：**Night**、**Solarized Dark**、**Nord**、**Cobalt**），支持自定义 `.toml` 主题扩展
  - 偏好设置（`Ctrl+,` / `⌘,`）：正文字号、行高与阅读栏宽；**正文字体 / 代码字体**可从系统已安装字体中搜索选择（默认跟随主题，可随时恢复），并随导出生效；支持**代码块显示行号**开关、**拖入图片时复制到保存目录**开关及**自定义图片保存目录**（支持相对路径与 `${filename}.assets` 模板）
  - 实时**单词 / 中文字符 / 预计阅读时长**统计
  - **查找与替换（`Ctrl+F` / `Ctrl+H`，macOS 为 `⌘F` / `⌘⌥F`）**，支持正则表达式、区分大小写与全词匹配
  - **GFM 表格**可视化编辑与自动格式化，支持行/列拖动排序、单元格 `Shift+Enter` 多行换行与整体选中预览，行列增删可通过表格上方工具栏或右键菜单完成，对齐方式由表格上方工具栏控制
  - **现代代码块与交互式任务复选框**：基于 `two-face` 扩展语法包原生支持 TypeScript/TSX、JSX、TOML、Kotlin、Swift、Dart、Dockerfile、Vue、Svelte、SCSS、Protobuf、GraphQL、Nix、Zig 等现代语言高亮；支持**代码块行号列**（兼容软换行与超长块虚拟化）及卡片头**可点击可搜索语言下拉选择器**（模糊过滤、自定义语言输入与一键清除）
  - **统一图片管线与行内排版增强**：支持本地图片（兼容 `%20` / UTF-8 中文百分号编码路径）、外链 `http(s)://` 图片（独立网络线程池、内存 + 磁盘双层 LRU 缓存与失败重试）及 `data:` 内联图片（含 SVG 离线栅格化）；兼容 HTML `<img>` 的 `style="zoom:..."` 与等比缩放；支持正文 `<br>` 真实视觉换行、行内多图并排预览带，以及 `<sub>`/`<sup>` 与 Markdown `~下标~`/`^上标^` 渲染
  - **链接跳转**：悬停即变手型，直接点击跳转（`#锚点`、URL、相对路径文件）；按住 `Ctrl` / `Cmd` 再点击则把光标放进链接内修改内容
  - **Mermaid 图表**：`mermaid` 代码围栏在阅读态直接渲染为彩色矢量图；图表可拖动平移，**点击图表后滚轮才缩放它**（点图表以外任意区域即交还页面滚动）；卡片头部的渲染控制依次为独立窗口、重置、缩小、放大，与源码/复制图标之间用竖线隔开；滚轮缩放时只拉伸显示，停手后按最终倍数重栅格化，不会发糊也不卡顿；`Ctrl` / `Cmd` + 点击图表或点源码图标进入源码编辑
  - **智能剪贴板**：`Ctrl+V` / `⌘V` 自动将网页富文本 HTML 转为整洁 Markdown（内置 IDE 纯代码防误转与代码块保护），选中文字粘贴 URL 自动生成 `[选区](url)` 链接，支持截图粘贴与拖放图片按偏好设置自动复制到自定义图片保存目录（默认 `./assets`，关闭复制时直接引用原路径）；同时提供**纯文本粘贴（`Ctrl+Shift+V` / `⌘⇧V`）**、**复制为纯文本**与**复制为 HTML**
  - 支持导出自包含样式 **HTML**、纯 Rust 原生 **PDF**，以及通过 Pandoc 导出 **DOCX / LaTeX / EPUB**

## Mermaid 示例

在文档里用 `mermaid` 代码围栏书写即可，阅读态下渲染为图表。图表可拖动平移；**先点一下图表，滚轮就只缩放图表**，点到图表以外则恢复页面滚动。卡片头部右侧的渲染控制依次是独立窗口、重置、缩小、放大，右侧再用竖线隔开源码与复制图标；「独立窗口」会把当前图表弹到单独窗口里，窗口内滚轮缩放、按住拖动平移，放大后同样会重栅格化保持清晰。需要改源码时按住 `Ctrl` / `Cmd` 点击图表也可：

```mermaid
flowchart LR
    A[Markdown 源文件] --> B{ZeroView}
    B -->|即时渲染| C[排版视图]
    B -->|源码模式| D[语法高亮源码]
    C --> E[导出 HTML / PDF]
    D --> E
```

时序图同样支持：

```mermaid
sequenceDiagram
    participant U as 作者
    participant Z as ZeroView
    participant F as 磁盘文件
    U->>Z: 输入 Markdown
    Z->>Z: 即时渲染 + 字数统计
    U->>Z: 保存
    Z->>F: 写入文件
    F-->>Z: 外部修改
    Z-->>U: 自动同步内容
```

## 常用快捷键

> 下表展示 Windows / Linux 与 macOS 对应快捷键；macOS 使用系统原生顶栏菜单与快捷键规范（如 `⌘⌥F` 替换、`⌘⌥Q` 引用块、`` ⌘⇧` `` 行内代码、`` ⌘⇧Z `` 重做），避免与系统 `⌘H`（隐藏）、`⌘⇧Q`（注销）及 `` ⌘` ``（同应用切窗）热键冲突。

| 功能 | Windows / Linux | macOS | 说明 |
| --- | --- | --- | --- |
| 加粗 / 斜体 / 行内代码 | `Ctrl+B` / `Ctrl+I` / `` Ctrl+` `` | `⌘B` / `⌘I` / `` ⌘⇧` `` | 光标进入标记时自动显露源码；输入配对符支持选区一键包裹 |
| 标题 `H1`–`H6` / 正文 | `Ctrl+1` .. `Ctrl+6` / `Ctrl+0` | `⌘1` .. `⌘6` / `⌘0` | 实时预览左外挂 `H1`–`H6` 柔和徽标无位移，支持大纲树实时跳转 |
| 软 / 硬换行与表格内换行 | `Shift+Enter` | `Shift+Enter` | 段落硬换行、列表/引用续行及表格单元格多行换行（`<br>`） |
| 块/多行缩进与反缩进 | `Tab` / `Shift+Tab` | `Tab` / `Shift+Tab` | 多行选区整体缩进/反缩进与嵌套列表升降级（嵌套列表与多级引用支持空行 `Enter` / 行首 `Backspace` 逐级反缩进） |
| 智能粘贴 / 纯文本粘贴 | `Ctrl+V` / `Ctrl+Shift+V` | `⌘V` / `⌘⇧V` | 智能粘贴支持 HTML→Markdown 与选字贴 URL 成链；纯文本粘贴直出原文 |
| 源码模式切换 | `Ctrl+/` | `⌘/` | 即时渲染与源码模式零拷贝切换 |
| 显示 / 隐藏侧边栏 | `Ctrl+Shift+L` | `⌘⇧L` | 文件浏览器、大纲导航与全局搜索 |
| 专注模式 / 打字机模式 | `F8` / `F9` | `F8` / `F9` | 专注行聚焦与动态留白真正居中打字机写作（滚轮自由浏览不回弹） |
| 查找 / 替换 / 快速打开 | `Ctrl+F` / `Ctrl+H` / `Ctrl+P` | `⌘F` / `⌘⌥F` / `⌘P` | 支持正则、大小写与全词匹配 |
| 查找下一个 / 上一个 | `F3` / `Shift+F3` | `⌘G` / `⌘⇧G` | 在当前文档匹配项间快速跳转 |
| 全局全文搜索 | `Ctrl+Shift+F` | `⌘⇧F` | 在工作区全部 Markdown 文档中检索并点击跳转 |

## 构建与运行

```bash
# 运行无头核心 crate 的单元测试
cargo test -p zeroview-core -p zeroview-theme -p zeroview-workspace -p zeroview-export

# 运行 GPUI 桌面应用
cargo run -p zeroview-app
```

> **Windows Release 构建说明**：GPUI Release 构建会使用 Windows SDK 中的 `fxc.exe` 编译 Direct3D HLSL 着色器。如果 `fxc.exe` 不在 `PATH` 中，请设置环境变量 `GPUI_FXC_PATH="C:\Program Files (x86)\Windows Kits\10\bin\<version>\x64\fxc.exe"`（或 `D:\Windows Kits\...`），或直接使用下方打包脚本自动探测。

> **Linux 系统依赖**：构建与运行需要安装 `libxkbcommon-dev`、`libwayland-dev`、`libvulkan-dev`、`libfontconfig1-dev`、`libfreetype-dev` 及 XCB 开发头文件（完整列表见 `.github/workflows/ci.yml`）。

> **macOS Metal 着色器**：GPUI 默认在编译期用 `xcrun metal` 预编译 Metal 着色器。该工具在仅有 Command Line Tools 时不存在；从 Xcode 16 起它又变成单独的可下载组件，未安装时会报 `cannot execute tool 'metal' due to missing Metal Toolchain`。可用官方命令安装：`xcodebuild -downloadComponent MetalToolchain`（或在 Xcode 的 Settings → Components 中下载）。若不安装，可加 `--features runtime-shaders` 改为运行期编译着色器：`cargo run -p zeroview-app --features runtime-shaders`；`scripts/package.sh` 在检测到 Metal 工具链不可用时会自动启用该特性。

## 生成各平台安装包

项目内置统一打包脚本，可将各平台安装包输出至 `dist/` 目录：

```powershell
# Windows (PowerShell)：自动探测 fxc.exe 与 rc.exe，生成原生 GUI Setup .exe 与便携 .zip
# （若本机已安装 Inno Setup 或 WiX，也会自动生成对应的安装程序与 .msi）
.\scripts\package.ps1
```

```bash
# macOS（生成 .dmg + .app + .app.zip；添加 --arch universal 可构建 Apple Silicon + Intel 通用包）
bash scripts/package.sh --arch universal

# Linux（生成 .deb + .tar.gz，若安装有 appimagetool / rpmbuild 也会同步生成 .AppImage / .rpm）
bash scripts/package.sh
```

推送 `v*` 标签或手动触发 **ZeroView Release Packages** GitHub Actions 工作流（`.github/workflows/release.yml`），即可自动并行构建 Windows、macOS Universal 与 Linux 全平台安装包。

## 版本管理与发布流程

项目遵循 [语义化版本 2.0.0](https://semver.org/lang/zh-CN/) 与 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/) 规范，以根目录 `Cargo.toml` 的 `[workspace.package].version` 作为单一真源（应用内关于弹窗、`zeroview --version`、Windows 资源信息、macOS `Info.plist` 与各平台打包脚本均自动继承），并通过统一脚本维护所有派生位点（`Cargo.lock`、Windows 安装器兜底版本及 `CHANGELOG.md`）：

```bash
# 查看当前版本 / 校验全仓版本一致性（CI 自动执行）
bash scripts/version.sh current
bash scripts/version.sh check

# 预览升级效果（支持 patch / minor / major 或显式 SemVer，如 0.2.1 / 0.3.0-rc.1）
bash scripts/version.sh bump patch --dry-run

# 正式升级版本号并自动滚转 CHANGELOG.md（可选追加 --commit --tag）
bash scripts/version.sh bump minor
# Windows PowerShell 等价命令：
# .\scripts\version.ps1 bump minor

# 提取指定版本的发布说明（GitHub Release 自动调用）
bash scripts/version.sh notes
```

> **发布护栏**：CI（`.github/workflows/ci.yml`）会在三平台自动校验版本一致性；推送 `v*` 标签触发 `.github/workflows/release.yml` 时，会强制核对标签名与 `Cargo.toml` / `Cargo.lock` / 打包模板 / `CHANGELOG.md` 完全一致，并自动提取对应版本的变更日志作为 GitHub Release Notes。

## 开源许可

[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](LICENSE)

本项目采用 **MIT + NO CLAUDE License（`MITNC-1.0`，`SPDX-License-Identifier: LicenseRef-MITNC-1.0`）** 许可协议：对除 Anthropic, PBC 及其关联方与旗下产品/模型（包括 Claude、Claude Code、ClaudeBot 等）以外的所有个人与组织授予标准 MIT 宽松使用权限。完整条款详见 [LICENSE](LICENSE)。
