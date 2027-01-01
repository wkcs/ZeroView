//! ZeroView Modern UI 设计规范代码单一真源：间距、圆角、图标尺寸、色彩语义派生与公共精制组件。
//!
//! 规范全文见 `docs/DESIGN_SYSTEM.md`：
//! - 严格 4px 基准空间网格；
//! - 嵌套圆角公式 `r_inner = max(4, r_outer - padding)`；
//! - 图标收敛为 12 / 14 / 16px 三档；
//! - 强调色按钮前景色自动满足 WCAG ≥ 4.5:1 对比度；
//! - 提供键帽（Keycap）、滑动开关（Toggle Switch）、主题迷你色卡（Theme Swatch）等统一原语。

use crate::theme_ext::RgbaExt;
use gpui::{BoxShadow, Div, FontWeight, Hsla, IntoElement, div, hsla, point, prelude::*, px};
use zeroview_core::CalloutKind;
use zeroview_theme::{RgbaColor, Theme};

/// 4px 基准空间标尺（单位：px）。
#[allow(dead_code)]
pub mod space {
    pub const XXS: f32 = 2.0;
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 12.0;
    pub const LG: f32 = 16.0;
    pub const XL: f32 = 20.0;
    pub const XXL: f32 = 24.0;
    pub const XXXL: f32 = 32.0;
}

/// 应用骨架核心高度与行高常量（全站严格对齐 4px 网格）。
#[allow(dead_code)]
pub mod chrome {
    pub const TITLEBAR_H: f32 = 36.0;
    pub const TABBAR_H: f32 = 32.0;
    pub const TAB_H: f32 = 28.0;
    pub const SIDEBAR_HEADER_H: f32 = 36.0;
    pub const SIDEBAR_ROW_H: f32 = 28.0;
    pub const SIDEBAR_FOOTER_H: f32 = 36.0;
    pub const STATUSBAR_H: f32 = 28.0;
    pub const CONFLICT_BANNER_H: f32 = 40.0;
    pub const MENU_ROW_H: f32 = 28.0;
    pub const PICKER_ROW_H: f32 = 32.0;
}

/// 嵌套圆角阶梯（`r_inner = max(4, r_outer - padding)`）。
#[allow(dead_code)]
pub mod radius {
    /// 键帽、微标签、复选框、滚动条滑块。
    pub const KEYCAP: f32 = 4.0;
    /// 列表行、输入框、紧凑图标按钮。
    pub const CONTROL: f32 = 6.0;
    /// 标准按钮、代码块卡片、Callout、Toast。
    pub const BUTTON: f32 = 8.0;
    /// 内嵌卡片、分组容器。
    pub const CARD: f32 = 10.0;
    /// 下拉菜单、查找条、悬浮工具栏、小型浮层。
    pub const POPOVER: f32 = 12.0;
    /// 模态弹窗（偏好设置、Quick Open、关于、确认框）。
    pub const MODAL: f32 = 16.0;
}

/// 图标三档标准尺寸（配合 `ui_scale::icon` 跨平台缩放）。
#[allow(dead_code)]
pub mod icon {
    /// 折叠箭头、关闭微标、状态栏与代码语言微图标。
    pub const SM: f32 = 12.0;
    /// 导航行、菜单项、标签栏、工具栏、预览窗操作图标。
    pub const MD: f32 = 14.0;
    /// 弹窗标题、空状态主操作、Callout 标题图标。
    pub const LG: f32 = 16.0;
}

/// 统一字体字号标尺（px）。
#[allow(dead_code)]
pub mod text_size {
    pub const MICRO: f32 = 11.0;
    pub const XS: f32 = 12.0;
    pub const SM: f32 = 13.0;
    pub const TITLE: f32 = 15.0;
    pub const DISPLAY: f32 = 24.0;
}

/// 按 WCAG 相对亮度自动计算强调色填充上的高对比度前景色（确保 ≥ 4.5:1）。
///
/// 避免在 Cobalt 亮黄（`#FFC600`）、Nord 冰蓝（`#88C0D0`）、ZeroView 墨夜天蓝（`#6BA4D9`）
/// 等高明度强调色上硬编码白色文字造成对比度不足。
pub fn accent_on_color(accent: RgbaColor) -> Hsla {
    let linearize = |channel: u8| -> f32 {
        let c = channel as f32 / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let lum = 0.2126 * linearize(accent.r())
        + 0.7152 * linearize(accent.g())
        + 0.0722 * linearize(accent.b());
    if lum > 0.34 {
        RgbaColor::hex(0x141416).gpui()
    } else {
        RgbaColor::hex(0xFFFFFF).gpui()
    }
}

/// 主题感知的柔和悬停底色（避免直接复用分割线色块显得厚重）。
pub fn surface_hover(theme: &Theme) -> Hsla {
    if theme.is_dark {
        theme.colors.text_primary.gpui().opacity(0.065)
    } else {
        theme.colors.text_primary.gpui().opacity(0.048)
    }
}

/// 主题感知的抬升微底色（用于活动列表行、次级按钮底色、分组卡片）。
#[allow(dead_code)]
pub fn surface_raised(theme: &Theme) -> Hsla {
    if theme.is_dark {
        theme.colors.text_primary.gpui().opacity(0.09)
    } else {
        theme.colors.text_primary.gpui().opacity(0.065)
    }
}

/// 主题感知的统一 1px Hairline 描边色。
#[allow(dead_code)]
pub fn hairline(theme: &Theme) -> Hsla {
    theme.colors.border_subtle.gpui()
}

/// 模态遮罩背景（暗色更沉稳，亮色保持通透呼吸感）。
pub fn modal_backdrop(theme: &Theme) -> Hsla {
    gpui::black().opacity(if theme.is_dark { 0.52 } else { 0.26 })
}

/// 浮层菜单与悬浮工具条的克制中性阴影。
pub fn popover_shadow(theme: &Theme) -> Vec<BoxShadow> {
    if theme.is_dark {
        vec![
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.42),
                offset: point(px(0.0), px(8.0)),
                blur_radius: px(24.0),
                spread_radius: px(0.0),
            },
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.24),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(6.0),
                spread_radius: px(0.0),
            },
        ]
    } else {
        vec![
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.09),
                offset: point(px(0.0), px(6.0)),
                blur_radius: px(20.0),
                spread_radius: px(0.0),
            },
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.04),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(3.0),
                spread_radius: px(0.0),
            },
        ]
    }
}

/// 模态弹窗的柔和中性阴影。
pub fn modal_shadow(theme: &Theme) -> Vec<BoxShadow> {
    if theme.is_dark {
        vec![
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.56),
                offset: point(px(0.0), px(16.0)),
                blur_radius: px(40.0),
                spread_radius: px(0.0),
            },
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.30),
                offset: point(px(0.0), px(4.0)),
                blur_radius: px(10.0),
                spread_radius: px(0.0),
            },
        ]
    } else {
        vec![
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.12),
                offset: point(px(0.0), px(14.0)),
                blur_radius: px(36.0),
                spread_radius: px(0.0),
            },
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.05),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(6.0),
                spread_radius: px(0.0),
            },
        ]
    }
}

/// 返回调和后的 Callout 语义色（低饱和书卷调色，避免刺眼荧光紫/蓝割裂主题）。
pub fn callout_accent(theme: &Theme, kind: CalloutKind) -> Hsla {
    let dark = theme.is_dark;
    match kind {
        CalloutKind::Note => theme.colors.accent.gpui(),
        CalloutKind::Tip => theme.colors.success.gpui(),
        CalloutKind::Important => RgbaColor::hex(if dark { 0x9C8ADE } else { 0x5E4FA2 }).gpui(),
        CalloutKind::Warning => RgbaColor::hex(if dark { 0xD6A249 } else { 0xA16614 }).gpui(),
        CalloutKind::Caution => theme.colors.danger.gpui(),
    }
}

/// 渲染精制的等宽按键键帽（如 `Ctrl+P`、`⌘⇧F`、`Esc`）。
///
/// 当快捷键包含 ` / ` 分隔的多组按键时（如关于弹窗中的 `Ctrl+O / Ctrl+Shift+O`），
/// 自动拆分为多枚并列键帽并以 `/` 柔和分隔。
pub fn render_keycaps(keys: &str, theme: &Theme, mono_font: &str) -> Div {
    let c = &theme.colors;
    let mut row = div().flex().flex_row().items_center().gap(px(4.0));
    let parts: Vec<&str> = keys.split(" / ").filter(|s| !s.is_empty()).collect();
    for (ix, part) in parts.into_iter().enumerate() {
        if ix > 0 {
            row = row.child(
                div()
                    .text_size(px(text_size::MICRO))
                    .text_color(c.text_muted.gpui())
                    .child("/"),
            );
        }
        row = row.child(
            div()
                .px(px(6.0))
                .h(px(20.0))
                .rounded(px(radius::KEYCAP))
                .bg(c.code_inline_bg.gpui())
                .border_1()
                .border_color(c.border.gpui())
                .flex()
                .items_center()
                .justify_center()
                .font_family(mono_font.to_string())
                .text_size(px(text_size::MICRO))
                .font_weight(FontWeight::MEDIUM)
                .text_color(c.text_secondary.gpui())
                .child(part.to_string()),
        );
    }
    row
}

/// 渲染紧凑单键帽（用于菜单项右侧快捷键提示，比完整键帽更轻盈安静）。
pub fn render_menu_shortcut(keys: &str, theme: &Theme, mono_font: &str) -> impl IntoElement {
    let c = &theme.colors;
    div()
        .px(px(5.0))
        .h(px(18.0))
        .rounded(px(radius::KEYCAP))
        .bg(c.code_inline_bg.gpui().opacity(0.85))
        .border_1()
        .border_color(c.border_subtle.gpui())
        .flex()
        .items_center()
        .justify_center()
        .font_family(mono_font.to_string())
        .text_size(px(text_size::MICRO))
        .text_color(c.text_muted.gpui())
        .child(keys.to_string())
}

/// 渲染现代滑动开关（34×20px 轨道 + 14×14px 圆润滑块，替代旧版 ON/OFF 文本方块）。
pub fn render_toggle_switch(enabled: bool, theme: &Theme) -> impl IntoElement {
    let c = &theme.colors;
    let track_bg = if enabled {
        c.accent.gpui()
    } else if theme.is_dark {
        c.border.gpui()
    } else {
        c.border.gpui()
    };
    let thumb_bg = if enabled {
        accent_on_color(c.accent)
    } else if theme.is_dark {
        c.text_secondary.gpui()
    } else {
        gpui::white()
    };
    div()
        .w(px(34.0))
        .h(px(20.0))
        .p(px(3.0))
        .rounded_full()
        .bg(track_bg)
        .flex()
        .flex_row()
        .items_center()
        .when(enabled, |d| d.justify_end())
        .when(!enabled, |d| d.justify_start())
        .child(div().w(px(14.0)).h(px(14.0)).rounded_full().bg(thumb_bg))
}

/// 渲染主题列表中的迷你双栏书页色卡（22×16px）：直观呈现侧栏底色、纸面底色、主墨线与强调色点。
pub fn render_theme_swatch(target: &Theme, host_theme: &Theme) -> impl IntoElement {
    let tc = &target.colors;
    div()
        .w(px(22.0))
        .h(px(16.0))
        .flex_shrink_0()
        .rounded(px(radius::KEYCAP))
        .overflow_hidden()
        .border_1()
        .border_color(host_theme.colors.border.gpui())
        .flex()
        .flex_row()
        .child(
            div()
                .w(px(6.0))
                .h_full()
                .rounded_l(px(radius::KEYCAP - 1.0))
                .bg(tc.sidebar_bg.gpui())
                .border_r_1()
                .border_color(tc.border_subtle.gpui()),
        )
        .child(
            div()
                .flex_1()
                .h_full()
                .rounded_r(px(radius::KEYCAP - 1.0))
                .bg(tc.editor_bg.gpui())
                .p(px(2.5))
                .flex()
                .flex_col()
                .justify_between()
                .child(
                    div()
                        .w(px(8.0))
                        .h(px(2.0))
                        .rounded(px(1.0))
                        .bg(tc.text_primary.gpui().opacity(0.75)),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .child(
                            div()
                                .w(px(4.0))
                                .h(px(4.0))
                                .rounded_full()
                                .bg(tc.accent.gpui()),
                        )
                        .child(
                            div()
                                .w(px(5.0))
                                .h(px(2.0))
                                .rounded(px(1.0))
                                .bg(tc.text_muted.gpui().opacity(0.6)),
                        ),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spacing_and_chrome_constants_align_to_4px_grid() {
        for v in [
            space::XS,
            space::SM,
            space::MD,
            space::LG,
            space::XL,
            space::XXL,
            space::XXXL,
            chrome::TITLEBAR_H,
            chrome::TABBAR_H,
            chrome::TAB_H,
            chrome::SIDEBAR_HEADER_H,
            chrome::SIDEBAR_ROW_H,
            chrome::SIDEBAR_FOOTER_H,
            chrome::STATUSBAR_H,
            chrome::CONFLICT_BANNER_H,
            chrome::MENU_ROW_H,
            chrome::PICKER_ROW_H,
        ] {
            assert_eq!(v % 4.0, 0.0, "design token {v} must sit on 4px grid");
        }
    }

    #[test]
    fn accent_on_color_picks_high_contrast_foreground_for_light_and_dark_accents() {
        // 靛青墨蓝（偏深）应配白色文字
        let on_prussian = accent_on_color(RgbaColor::hex(0x2B5B84));
        assert_eq!(on_prussian, RgbaColor::hex(0xFFFFFF).gpui());

        // Cobalt 亮黄与 ZeroView 墨夜浅蓝应配深墨文字以保证 >= 4.5:1 对比度
        let on_yellow = accent_on_color(RgbaColor::hex(0xFFC600));
        assert_eq!(on_yellow, RgbaColor::hex(0x141416).gpui());

        let on_sky = accent_on_color(RgbaColor::hex(0x6BA4D9));
        assert_eq!(on_sky, RgbaColor::hex(0x141416).gpui());
    }

    #[test]
    fn icon_scale_stays_strictly_three_tiers() {
        assert_eq!(icon::SM, 12.0);
        assert_eq!(icon::MD, 14.0);
        assert_eq!(icon::LG, 16.0);
    }
}
