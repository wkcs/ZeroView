//! 平台相关的界面缩放。
//!
//! 标题栏、标签行、侧边栏、状态栏这些自绘 UI 的尺寸最初按 Windows 的 12px 字号、
//! 12.5px 线性图标调校；macOS 的系统界面使用 13pt 字号和更大的工具栏图标，同样的
//! 数值在 Mac 上会偏小。这里只放大 UI 尺寸，正文排版仍沿用主题自身的字号。

use gpui::{Pixels, px};

/// macOS 上把 UI 标签从 12px 提到 13px，贴近系统的 13pt 字号。
#[cfg(target_os = "macos")]
const LABEL_SCALE: f32 = 13.0 / 12.0;
#[cfg(not(target_os = "macos"))]
const LABEL_SCALE: f32 = 1.0;

/// macOS 上把线性图标放大约 20%（12.5px → 15px）。
#[cfg(target_os = "macos")]
const ICON_SCALE: f32 = 1.2;
#[cfg(not(target_os = "macos"))]
const ICON_SCALE: f32 = 1.0;

/// macOS 上行高、内边距等界面尺寸的配套微调。
#[cfg(target_os = "macos")]
const METRIC_SCALE: f32 = 1.1;
#[cfg(not(target_os = "macos"))]
const METRIC_SCALE: f32 = 1.0;

/// 窗口的 rem 基准值。`text_xs()` / `text_sm()` 都以 rem 为单位，
/// 设置后整套 UI 标签会一起按 [`LABEL_SCALE`] 缩放。
pub fn rem_size() -> Pixels {
    px(16.0 * LABEL_SCALE)
}

/// 线性图标尺寸。所有图标都经由 `ui_icon` 渲染，因此在那一处统一缩放。
pub fn icon(size: f32) -> Pixels {
    px(size * ICON_SCALE)
}

/// 界面尺寸（行高、内边距、点击区域），让放大后的标签仍然舒展。
pub fn metric(value: f32) -> Pixels {
    px(value * METRIC_SCALE)
}
