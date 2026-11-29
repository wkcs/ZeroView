# ZeroView 架构设计文档

ZeroView 是一款基于 **纯 Rust + GPUI** 开发的跨平台（Windows / macOS / Linux）轻量级 Markdown 编辑与阅读软件，目标是在保持极低内存占用与瞬时启动速度的前提下，1:1 复刻 Typora 简洁优雅的无缝写作与阅读体验。

## 1. 核心设计原则

1. **纯 Rust 零 WebView 架构**：UI 层直接运行在 Zed 开源的 GPU 加速框架 `gpui` 上（Windows: Direct3D 11 + DirectWrite；macOS: Metal + CoreText；Linux: Blade/Vulkan + Cosmic-Text），无 Electron/Chromium 与 JS 运行时开销。
2. **单一文档真源（Single Source of Truth）**：文档内容由 `ropey::Rope` 统一承载，支持百万字级大文件 $O(\log N)$ 编辑、撤销/重做与零拷贝切片。无论是 **无缝即时渲染模式（Instant Rendering）** 还是 **源码模式（Source Mode）**，都共享同一个底层缓冲区，切换时零解析卡顿、光标与选区无缝保留。
3. **内核与 UI 严格解耦**：所有 Markdown 解析、光标上下文语法显隐映射、大纲提取、字数统计、查找替换、GFM 表格操作、导出管线与工作区管理均位于无头（Headless）纯 Rust crate 中，可独立进行单元测试与跨平台验证。

## 2. Crate 分层结构

```text
ZeroView/
├── crates/
│   ├── zeroview-core        # 文档内核：Rope 缓冲、Markdown/GFM 解析、Instant Rendering 状态机、大纲、统计、搜索、表格编辑
│   ├── zeroview-theme       # 主题系统：11 款内置主题（GitHub / Vue / Newsprint / Gothic / Pixyll / Whitey / Solarized Light / Night / Solarized Dark / Nord / Cobalt）与自定义 TOML 主题加载
│   ├── zeroview-workspace   # 工作区管理：目录树扫描、文件过滤、最近文件、持久化偏好设置、外部变更监控
│   ├── zeroview-export      # 导出与资源：主题化 HTML 导出、纯 Rust PDF 导出、Pandoc 扩展桥接、图片粘贴/拖拽归档
│   └── zeroview-app         # GPUI 桌面应用：无缝实时渲染编辑器、源码模式、IME、代码块语法高亮、侧边栏、大纲、查找替换、多标签页
└── assets/themes/           # 内置主题定义文件（编译期嵌入 + 支持用户目录覆盖）
```

## 3. 无缝即时渲染（Instant Rendering）原理

与传统左右分栏预览不同，ZeroView 的编辑视口在同一画布中动态决定每个 Markdown 块与行内元素的渲染形态：

- **上下文语法显隐映射（`instant_render.rs`）**：
  - 针对当前光标准确计算其所处的**块级范围**（标题、引用、分割线、代码块、表格、公式块、图片块）与**行内语法范围**（`**粗体**`、`*斜体*`、`~~删除线~~`、`` `行内代码` ``、`==高亮==`、`[链接](url)`、`![图片](src)`、`$公式$`）。
  - 光标**离开**语法区间时：自动折叠 `# `、`**`、`*`、`~~`、`` ` ``、`](url)` 等 Markdown 标记，以纯净排版样式渲染；图片直接内联预览，分割线渲染为细线，任务列表渲染为可点击复选框，代码块渲染为带语言标识与语法高亮的圆角卡片，GFM 表格渲染为网格视图。
  - 光标**进入**语法区间时：原位温和显露静音色（muted）语法标记，允许直接编辑任何字符或格式符号；同时维护无损的 `DisplayOffset <-> BufferByteOffset` 双向坐标映射，保证鼠标点击定位、拖选、光标移动与中文输入法（IME）候选框位置 100% 精确。

## 4. Typora 1:1 功能对照与演进路线

| 模块 | 本期已实现（MVP+ 核心版） | 后续扩展接口（已预留结构） |
| --- | --- | --- |
| **编辑内核** | 无缝即时渲染 + 源码模式一键切换 (`Ctrl+/`)、Rope 缓冲、无限 Undo/Redo、全平台 IME | 表格单元格内 Tab 跳格可视化工具栏、多光标 |
| **格式与快捷键** | `Ctrl+B/I/U/K/1..6/0`、代码块、引用、有序/无序/任务列表、分割线、自动配对括号/符号 | 一键智能粘贴（HTML 转 Markdown） |
| **阅读与写作模式** | 专注模式（Focus Mode, `F8`）、打字机模式（Typewriter Mode, `F9`）、极简无边框标题栏 | 一体化全局偏好设置可视化弹窗 |
| **导航与视图** | 可折叠侧边栏（文件目录树 + 实时大纲 Outline 切换）、多标签页、状态栏字数统计浮层 | 文件夹全文模糊搜索（Ctrl+Shift+F） |
| **查找与替换** | 浮动查找/替换栏（`Ctrl+F` / `Ctrl+H`）、大小写/全字/正则、高亮计数与上下跳转 | 跨文件批量替换 |
| **媒体与代码块** | 剪贴板截图 `Ctrl+V` 自动保存至 `./assets/`、外部文件拖拽插入图片、内联图片预览、`syntect` 多语言代码块高亮 | LaTeX 数学公式矢量排版（`rex`/Typst 内核）、Mermaid 图表（SVG 渲染器） |
| **主题系统** | 内置 GitHub / Vue / Newsprint / Gothic / Pixyll / Whitey / Solarized Light 亮色主题与 Night / Solarized Dark / Nord / Cobalt 暗色主题，共 11 款 + 用户目录扩展 | Typora `.css` 主题子集自动转换器 |
| **导出管线** | 主题化独立 HTML 导出、纯 Rust 原生 PDF 导出（含分页与 CJK/ASCII 排版）、Pandoc（DOCX/EPUB/LaTeX）桥接 | 完整富排版 PDF（内嵌字体子集与矢量公式图） |
