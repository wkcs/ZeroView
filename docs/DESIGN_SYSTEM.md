# ZeroView Design System Specification (v1.1)

> **定位**：ZeroView 是纯 Rust + GPUI 构建的桌面 Markdown 阅读与编辑器。本规范与项目根目录 [AGENTS.md](../AGENTS.md) 共同定义 ZeroView 主窗口、全部弹窗/浮层、独立预览窗以及 Windows 原生安装/卸载程序的统一视觉与交互标准。

---

## 1. 设计方向（Direction）

| 维度 | 定义 |
| --- | --- |
| **Product** | 桌面端 Markdown 阅读与即时渲染编辑器，支持目录树、大纲、全文检索、代码块、数学公式、表格与 Mermaid 图表。 |
| **Character** | **清晰、安静、结构稳定**（`calm, exact, tactile`）。界面退居文字之后，操作响应确定，不抖动、不喧哗。 |
| **World** | **纸页、碳墨与圆角工作台**。统一克制的外壳承载带圆角的独立阅读画布，消除旧式满宽十字硬分割线。 |
| **Moments** | 1. **原版 ZeroView 品牌徽标与圆角阅读画布**：保留原版高辨识度品牌图标；阅读画布采用 VS Code 风格圆角内嵌卡片。<br>2. **固定尺寸分栏弹窗与独立预览窗**：偏好设置、关于与快捷键采用 `680×480` 固定尺寸分栏布局；图片与 Mermaid 独立预览窗保持一致的悬浮工具栏。 |
| **Signature** | **圆角内嵌画布 + 靛青书签细线 + 等宽键帽**：圆角标签与阅读区卡片承载柔和的强调色指示条，配合等宽行号、页边 `H1`–`H6` 标与等宽键帽。 |

### 核心硬约束（同步固化于 `AGENTS.md`）

1. **严禁布局跳动与容器撑开（Zero Layout Shift）**：任何下拉选择器（正文字体/代码字体/代码语言/标题级别）、开关、分段切换或提示项展开，绝不允许把下方控件挤下去或改变外层弹窗/卡片的尺寸。所有选择器必须采用 `absolute()` 悬浮浮层，多区块弹窗固定宽高。
2. **减少直角十字分割线**：标题栏、侧边栏与状态栏共享统一外壳底色；标签栏与编辑区合为独立的圆角画布卡片（`10px` 圆角），侧栏分割线仅在悬停/拖拽时以圆角细胶囊显现。
3. **关键开关唯一、常驻且纯图标**：侧边栏展开/收起仅在顶部标题栏保留**唯一**常驻纯图标按钮（不随收起而消失或移位，不与侧边栏/标签栏/状态栏重复）；所有简单工具与开关按钮严禁附加冗余文字，仅以图标 + Tooltip（含快捷键）表达。
4. **文案克制、杜绝 AI 营销腔**：标题、按钮与说明均使用直白事实描述，禁用营销修饰语、感叹号与冗余英文括号。

---

## 2. 品牌徽标（Brand Mark）

- **主应用图标**：完整保留原版 ZeroView 图标（`assets/icons/zeroview.svg`、`.png`、`.ico`、`.icns` 及全套 `assets/icons/png/*.png`）——深墨圆角底、带 `M↓` 标记的折角文档页与折纸感 `Z` 字标识。
- **应用内嵌入**：标题栏（`18px`）、欢迎页（`56px`）、关于弹窗（`64px`）与安装器统一使用内嵌原版彩色图标（`icons::brand_logo`）。

---

## 3. 色彩体系（Color System）

### 3.1 默认双主题色板

内置 13 套主题，以 **ZeroView Light**（默认）与 **ZeroView Dark** 领衔，完整保留 11 套经典主题（GitHub、Vue、Newsprint、Gothic、Pixyll、Whitey、Solarized Light、Night、Solarized Dark、Nord、Cobalt）。

#### ZeroView Light（`zeroview-light`，默认亮色）

| 角色 Token | Hex | 说明 |
| --- | --- | --- |
| `window_bg` / `sidebar_bg` / `titlebar_bg` / `statusbar_bg` | `#F3F2EE` | 统一外壳底色（标题栏、侧边栏、状态栏无缝一体） |
| `editor_bg` | `#FCFBF9` | 圆角阅读画布主底色 |
| `popup_bg` | `#FFFFFF` | 悬浮菜单、下拉选择器、确认弹窗底色 |
| `code_bg` / `table_header_bg` | `#F4F3EF` | 代码块与表头底色 |
| `code_inline_bg` | `#ECEAE4` | 行内代码、键帽底色 |
| `text_primary` / `text_secondary` / `text_muted` | `#1C1B19` / `#57534E` / `#78716C` | 三档文字层级（均满足 WCAG 对比度） |
| `accent` / `accent_soft` | `#2B5B84` / `#E6EEF5` | 靛青蓝强调色与选中柔底 |
| `border` / `border_subtle` | `#DDDAD3` / `#E9E7E1` | 控件描边与极细画布描边 |
| `danger` / `success` | `#C83E3B` / `#237A57` | 克制语义色 |

#### ZeroView Dark（`zeroview-dark`，旗舰暗色）

| 角色 Token | Hex | 说明 |
| --- | --- | --- |
| `window_bg` / `sidebar_bg` / `titlebar_bg` / `statusbar_bg` | `#111113` | 统一暗色外壳底色 |
| `editor_bg` | `#17171A` | 圆角暗色阅读画布 |
| `popup_bg` | `#1C1C1F` | 悬浮菜单与浮层底色 |
| `code_bg` / `table_header_bg` | `#1B1B1E` | 代码块与表头表面 |
| `code_inline_bg` | `#242428` | 行内代码与键帽底色 |
| `text_primary` / `text_secondary` / `text_muted` | `#ECEBE8` / `#A1A09C` / `#787773` | 三档暗色文字层级 |
| `accent` / `accent_soft` | `#6BA4D9` / `#1D2B38` | 暗色靛蓝强调色与选中柔底 |
| `border` / `border_subtle` | `#2D2D32` / `#222226` | 控件描边与极细画布描边 |
| `danger` / `success` | `#E06262` / `#4CC38A` | 暗色语义色 |

### 3.2 对比度与阴影护栏

- **自动前景色（`accent_on_color`）**：所有强调色填充按钮按 WCAG 相对亮度自动计算高对比度文字色（亮度 > 0.42 取 `#141416`，否则 `#FFFFFF`），确保 13 套主题均 ≥ 4.5:1。
- **暗/亮色阴影分离**：亮色浮层使用轻柔中性阴影；暗色浮层依靠表面明度阶梯 + 1px 描边 + 克制阴影区分层级。

---

## 4. 空间网格与窗口架构（4px Grid & Rounded Inset Shell）

| 区域 | 尺寸与圆角规格 |
| --- | --- |
| 窗口外壳 | 统一 `sidebar_bg` 底色，标题栏高 `36px`（无满宽底边线），状态栏高 `28px`（无满宽顶边线） |
| 主工作区画布 | 圆角 `10px` 内嵌卡片（`editor_bg` + `border_subtle`），左右保留 `6px` 呼吸边；与侧边栏间为 `8px` 拖拽间隙（悬停显现 `3px` 圆角胶囊） |
| 内嵌标签栏 | 位于圆角画布顶部，高 `36px`；标签为独立 `26px` 高、圆角 `6px` 浮卡（激活态左侧 `3×12px` 圆角强调色细条），保持纯粹不混入侧栏开关 |
| 侧边栏 | 默认宽 `256px`（`180–420px`）；顶部为满宽对称圆角 `8px` 分段切换条（文件 / 大纲 / 搜索），收起/展开统一由顶部标题栏唯一纯图标按钮控制；三页签列表行高统一 `28px` |
| 偏好设置 / 快捷键 / 关于弹窗 | 偏好设置固定 `680×480` 左右分栏；快捷键固定 `560×480` 独立弹窗（4 分段页签）；关于独立 `360px` 精简卡片。所有贴边子背景须配同心内圆角 `R - 1px` 防止 GPUI 矩形裁切溢出 |
| 确认弹窗 | 宽 `420px`，内边距 `24px`，圆角 `16px`，去除套娃边框与满宽底部横线 |
| 阅读画布 | 默认栏宽 `820px`（`600–1300px`），默认正文 `16px`、行高 `1.68` |

---

## 5. 圆角嵌套阶梯（Nested Radius）

| Token | 圆角值 | 用途 |
| --- | --- | --- |
| `radius::KEYCAP` | `4px` | 键帽、复选框、状态栏微按钮 |
| `radius::CONTROL` | `6px` | 列表行、输入框、浮卡标签、分段滑块、图标按钮 |
| `radius::BUTTON` | `8px` | 标准按钮、分段轨道、代码块卡片、Callout、Toast |
| `radius::CARD` | `10px` | 主工作区圆角画布、确认框图标徽章 |
| `radius::POPOVER` | `12px` | 右键菜单、查找条、悬浮字体选择器、主题/字数浮层、独立预览工具条 |
| `radius::MODAL` | `16px` | 偏好设置、关于、Quick Open、删除/重载/关闭确认弹窗 |

---

## 6. 字体、图标与文案规范

- **中英协同字体**：Windows 上为 `Segoe UI` 显式挂载 `Microsoft YaHei UI` 回退；macOS 保留原生级联表；Linux 默认 `Noto Sans CJK SC`；所有统计计数、行号、快捷键、步进值均使用等宽字体。
- **功能图标**：`assets/icons/ui/*.svg` 统一 `24×24`、`stroke-width="1.5"`、`round` 端帽；尺寸严格为 `12 / 14 / 16px`，全界面零 Emoji 图标。
- **克制文案**：统一纯中文表达（去除冗余英文括号），禁用感叹号、短标签句号及 AI 营销修饰语（如“沉静、高速、一键、极速、无缝、完美”等）。

---

## 7. Windows 原生安装与卸载程序

位于 `packaging/windows/native-installer/`，保持零第三方 crate 依赖：
- 自动检测 `AppsUseLightTheme` 同步 `ZeroView Light` / `ZeroView Dark` 色板，并通过 `DwmSetWindowAttribute` 启用 Win11 沉浸式标题栏色与原生圆角窗口。
- 双缓冲 GDI 自绘安装界面（原版品牌图标 + 版本徽标 + 安装位置/系统集成圆角卡片 + 自定义复选框 + 扁平圆角进度条 + 主次按钮）及同源现代卸载确认窗口。

---

*本设计规范参考 [unslop](https://heydamir.design/unslop)（by Damir Sokolovsky / `@heydamir`, CC BY 4.0）方法论，并结合 ZeroView 桌面端体验约束定制。*
