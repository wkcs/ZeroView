//! 模态弹窗渲染与文案纯函数：固定尺寸分栏偏好设置（悬浮字体选择器零跳动）、关于与快捷键、删除/重载/关闭确认。

use crate::actions::{ShortcutHint, shortcut_label_for_platform};
use crate::app_state::{
    ActiveModal, CloseConfirm, CloseScope, DeleteConfirm, DeleteConfirmMode, FontPickTarget,
    PrefsTab, ReloadConfirm, ZeroViewApp,
};
use crate::design_tokens::{
    accent_on_color, icon, modal_backdrop, modal_shadow, radius, render_keycaps,
    render_toggle_switch, surface_hover, text_size,
};
use crate::icons::{UiIcon, brand_logo, ui_icon};
use crate::theme_ext::RgbaExt;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, div, prelude::*,
    px,
};
use zeroview_workspace::{AppConfig, ImageUploadMode};

impl ZeroViewApp {
    /// 偏好设置弹窗（固定 680×480 左右分栏）：
    /// - 切换分类、切换图床模式或展开字体选择器时外框尺寸严格零变化；
    /// - 字体选择器作为独立 `absolute()` 浮层悬浮在触发按钮下方，不挤动任何下方内容。
    pub(super) fn render_preferences_modal(
        &self,
        font_picker: Option<FontPickTarget>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        let mono_font = self.current_font_family(FontPickTarget::Code);
        let active_tab = self.overlays.prefs_tab;
        let config_path_full = AppConfig::config_file_path().display().to_string();
        let config_file_name = AppConfig::config_file_path()
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("config.toml")
            .to_string();

        let nav_item = |id: &'static str, tab: PrefsTab, ic: UiIcon, label: &'static str| {
            let active = active_tab == tab;
            div()
                .id(id)
                .w_full()
                .h(px(34.0))
                .px(px(10.0))
                .rounded(px(radius::CONTROL))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .text_xs()
                .cursor_pointer()
                .bg(if active {
                    c.editor_bg.gpui()
                } else {
                    gpui::transparent_black()
                })
                .border_1()
                .border_color(if active {
                    c.border_subtle.gpui()
                } else {
                    gpui::transparent_black()
                })
                .text_color(if active {
                    c.text_primary.gpui()
                } else {
                    c.text_secondary.gpui()
                })
                .when(active, |d| d.font_weight(FontWeight::MEDIUM))
                .when(!active, |d| {
                    d.hover(move |s| s.bg(hover_bg).text_color(c.text_primary.gpui()))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.overlays.prefs_tab != tab {
                        this.overlays.prefs_tab = tab;
                        this.close_font_picker(cx);
                        cx.notify();
                    }
                }))
                .child(ui_icon(
                    ic,
                    icon::MD,
                    if active {
                        c.accent.gpui()
                    } else {
                        c.text_muted.gpui()
                    },
                ))
                .child(label)
        };

        let section_title = match active_tab {
            PrefsTab::Typography => "排版与阅读",
            PrefsTab::Editing => "编辑体验",
            PrefsTab::Media => "图片与图床",
        };

        let active_font_overlay = (active_tab == PrefsTab::Typography)
            .then_some(font_picker)
            .flatten();

        let right_content: AnyElement = match active_tab {
            PrefsTab::Typography => div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(self.pref_font_row(
                    "正文字体",
                    FontPickTarget::Body,
                    active_font_overlay == Some(FontPickTarget::Body),
                    cx,
                ))
                .child(self.pref_font_row(
                    "代码字体",
                    FontPickTarget::Code,
                    active_font_overlay == Some(FontPickTarget::Code),
                    cx,
                ))
                .child(div().my(px(10.0)).h(px(1.0)).bg(c.border_subtle.gpui()))
                .child(self.pref_stepper(
                    "正文字号",
                    format!("{:.0} px", self.config.font_size),
                    &mono_font,
                    cx,
                    |this| {
                        this.config.font_size = (this.config.font_size - 1.0).max(12.0);
                    },
                    |this| {
                        this.config.font_size = (this.config.font_size + 1.0).min(28.0);
                    },
                ))
                .child(self.pref_stepper(
                    "行高比例",
                    format!("{:.2}", self.config.line_height),
                    &mono_font,
                    cx,
                    |this| {
                        this.config.line_height = (this.config.line_height - 0.05).max(1.2);
                    },
                    |this| {
                        this.config.line_height = (this.config.line_height + 0.05).min(2.2);
                    },
                ))
                .child(self.pref_stepper(
                    "阅读栏宽",
                    format!("{:.0} px", self.config.content_max_width),
                    &mono_font,
                    cx,
                    |this| {
                        this.config.content_max_width =
                            (this.config.content_max_width - 40.0).max(600.0);
                    },
                    |this| {
                        this.config.content_max_width =
                            (this.config.content_max_width + 40.0).min(1300.0);
                    },
                ))
                .into_any_element(),
            PrefsTab::Editing => div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(self.pref_toggle(
                    "pref-autosave",
                    "自动保存",
                    Some("修改已关联的本地文件时自动写入磁盘"),
                    self.config.auto_save,
                    cx,
                    |this| this.config.auto_save = !this.config.auto_save,
                ))
                .child(div().my(px(8.0)).h(px(1.0)).bg(c.border_subtle.gpui()))
                .child(self.pref_toggle(
                    "pref-code-linenum",
                    "代码块显示行号",
                    None,
                    self.config.show_line_numbers_in_code,
                    cx,
                    |this| {
                        this.config.show_line_numbers_in_code =
                            !this.config.show_line_numbers_in_code
                    },
                ))
                .child(div().my(px(8.0)).h(px(1.0)).bg(c.border_subtle.gpui()))
                .child(self.pref_toggle(
                    "pref-copy-rich-html",
                    "复制时同步写入富文本",
                    Some("用于粘贴到 Word、飞书、公众号等编辑器"),
                    self.config.copy_rich_html,
                    cx,
                    |this| this.config.copy_rich_html = !this.config.copy_rich_html,
                ))
                .into_any_element(),
            PrefsTab::Media => div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(self.pref_toggle(
                    "pref-copyimg",
                    "拖入图片时复制到本地目录",
                    None,
                    self.config.copy_image_on_drop,
                    cx,
                    |this| this.config.copy_image_on_drop = !this.config.copy_image_on_drop,
                ))
                .child(self.pref_image_folder_row(cx))
                .child(div().my(px(2.0)).h(px(1.0)).bg(c.border_subtle.gpui()))
                .child(self.pref_image_upload_section(cx))
                .into_any_element(),
        };

        div()
            .id("prefs-modal")
            .absolute()
            .inset_0()
            .occlude()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .bg(modal_backdrop(&self.theme))
            .p_6()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    this.close_modal(Some(w), cx);
                }),
            )
            .child(
                div()
                    .id("prefs-dialog")
                    .relative()
                    .w(px(680.0))
                    .h(px(480.0))
                    .max_w_full()
                    .max_h_full()
                    .rounded(px(radius::MODAL))
                    .bg(c.editor_bg.gpui())
                    .border_1()
                    .border_color(c.border.gpui())
                    .shadow(modal_shadow(&self.theme))
                    .overflow_hidden()
                    .flex()
                    .flex_row()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // 左侧分类导览栏（显式设置内贴圆角 radius::MODAL - 1，避免 GPUI 矩形裁切导致直角溢出色块）
                    .child(
                        div()
                            .w(px(176.0))
                            .h_full()
                            .flex_shrink_0()
                            .rounded_l(px(radius::MODAL - 1.0))
                            .bg(c.sidebar_bg.gpui())
                            .border_r_1()
                            .border_color(c.border_subtle.gpui())
                            .px(px(12.0))
                            .py(px(20.0))
                            .flex()
                            .flex_col()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(16.0))
                                    .child(
                                        div()
                                            .px(px(10.0))
                                            .text_size(px(text_size::TITLE))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c.text_primary.gpui())
                                            .child("偏好设置"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.0))
                                            .child(nav_item(
                                                "prefs-nav-type",
                                                PrefsTab::Typography,
                                                UiIcon::FileText,
                                                "排版与阅读",
                                            ))
                                            .child(nav_item(
                                                "prefs-nav-edit",
                                                PrefsTab::Editing,
                                                UiIcon::Edit,
                                                "编辑体验",
                                            ))
                                            .child(nav_item(
                                                "prefs-nav-media",
                                                PrefsTab::Media,
                                                UiIcon::Cloud,
                                                "图片与图床",
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .id("prefs-config-path")
                                    .px(px(10.0))
                                    .py(px(6.0))
                                    .rounded(px(radius::CONTROL))
                                    .font_family(mono_font.clone())
                                    .text_size(px(text_size::MICRO))
                                    .text_color(c.text_muted.gpui())
                                    .truncate()
                                    .tooltip(self.build_tooltip(format!(
                                        "配置文件：{config_path_full}"
                                    )))
                                    .child(config_file_name),
                            ),
                    )
                    // 右侧详情面板（透明底色复用外层圆角容器的 editor_bg，彻底杜绝右侧圆角溢出）
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .px(px(24.0))
                                    .pt(px(20.0))
                                    .pb(px(16.0))
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(text_size::TITLE))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c.text_primary.gpui())
                                            .child(section_title),
                                    )
                                    .child(self.icon_btn(
                                        "prefs-close",
                                        UiIcon::Close,
                                        icon::MD,
                                        cx,
                                        |this, cx| {
                                            this.close_modal(None, cx);
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .id("prefs-scroll-body")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .px(px(24.0))
                                    .pb(px(20.0))
                                    .child(right_content),
                            ),
                    )
                    // 悬浮字体选择器遮罩与绝对定位浮层（彻底脱离文档流，绝不撑开弹窗或推动下方控件）
                    .when_some(active_font_overlay, |d, target| {
                        let popover_top = match target {
                            FontPickTarget::Body => 104.0,
                            FontPickTarget::Code => 148.0,
                        };
                        d.child(
                            div()
                                .id("font-picker-dismiss")
                                .absolute()
                                .inset_0()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.close_font_picker(cx);
                                    }),
                                ),
                        )
                        .child(
                            div()
                                .absolute()
                                .right(px(24.0))
                                .top(px(popover_top))
                                .child(self.render_font_picker(target, cx)),
                        )
                    }),
            )
    }

    pub(super) fn render_delete_confirm_modal(
        &self,
        confirm: &DeleteConfirm,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        let (title, subtitle, confirm_label, is_permanent) =
            delete_confirm_copy_for_platform(confirm, cfg!(target_os = "macos"));
        let path_text = confirm.path.display().to_string();
        let target_icon = if confirm.is_dir {
            UiIcon::Folder
        } else {
            UiIcon::FileText
        };
        let badge_bg = if is_permanent {
            c.danger.gpui_alpha(26)
        } else {
            c.accent_soft.gpui()
        };
        let badge_fg = if is_permanent {
            c.danger.gpui()
        } else {
            c.accent.gpui()
        };
        let title_col = if is_permanent {
            c.danger.gpui()
        } else {
            c.text_primary.gpui()
        };
        let primary_bg = if is_permanent {
            c.danger.gpui()
        } else {
            c.accent.gpui()
        };
        let primary_fg = if is_permanent {
            gpui::white()
        } else {
            accent_on_color(c.accent)
        };

        div()
            .id("delete-confirm-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .bg(modal_backdrop(&self.theme))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    this.close_modal(Some(w), cx);
                }),
            )
            .child(
                div()
                    .id("delete-confirm-card")
                    .w(px(420.0))
                    .p(px(24.0))
                    .rounded(px(radius::MODAL))
                    .bg(c.popup_bg.gpui())
                    .border_1()
                    .border_color(if is_permanent {
                        c.danger.gpui_alpha(120)
                    } else {
                        c.border.gpui()
                    })
                    .shadow(modal_shadow(&self.theme))
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .w(px(36.0))
                                    .h(px(36.0))
                                    .flex_shrink_0()
                                    .rounded(px(radius::CARD))
                                    .bg(badge_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(ui_icon(UiIcon::Trash, icon::LG, badge_fg)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_size(px(text_size::TITLE))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(title_col)
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(c.text_secondary.gpui())
                                            .child(subtitle),
                                    ),
                            )
                            .child(self.icon_btn(
                                "del-close",
                                UiIcon::Close,
                                icon::MD,
                                cx,
                                |this, cx| {
                                    this.close_modal(None, cx);
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .px_3()
                                    .py(px(10.0))
                                    .rounded(px(radius::BUTTON))
                                    .bg(c.sidebar_bg.gpui())
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .text_xs()
                                    .child(ui_icon(target_icon, icon::MD, c.text_muted.gpui()))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(c.text_secondary.gpui())
                                            .child(path_text),
                                    ),
                            )
                            .when(confirm.has_dirty_tab, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .text_xs()
                                        .text_color(c.danger.gpui())
                                        .child(
                                            div()
                                                .w(px(6.0))
                                                .h(px(6.0))
                                                .rounded_full()
                                                .bg(c.danger.gpui()),
                                        )
                                        .child("该文档在标签页中还有未保存的修改"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .pt(px(4.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("del-cancel")
                                    .h(px(32.0))
                                    .px(px(14.0))
                                    .rounded(px(radius::BUTTON))
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .text_color(c.text_secondary.gpui())
                                    .hover(move |s| {
                                        s.bg(hover_bg).text_color(c.text_primary.gpui())
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.close_modal(Some(w), cx);
                                    }))
                                    .child("取消"),
                            )
                            .child(
                                div()
                                    .id("del-confirm")
                                    .h(px(32.0))
                                    .px(px(16.0))
                                    .rounded(px(radius::BUTTON))
                                    .bg(primary_bg)
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(primary_fg)
                                    .hover(|s| s.opacity(0.92))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.confirm_delete_entry(w, cx);
                                    }))
                                    .child(confirm_label),
                            ),
                    ),
            )
    }

    pub(super) fn render_reload_confirm_modal(
        &self,
        confirm: &ReloadConfirm,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        let doc_id = confirm.doc_id;
        let path_text = confirm.path.display().to_string();

        div()
            .id("reload-confirm-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .bg(modal_backdrop(&self.theme))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    this.close_modal(Some(w), cx);
                }),
            )
            .child(
                div()
                    .id("reload-confirm-card")
                    .w(px(420.0))
                    .p(px(24.0))
                    .rounded(px(radius::MODAL))
                    .bg(c.popup_bg.gpui())
                    .border_1()
                    .border_color(c.border.gpui())
                    .shadow(modal_shadow(&self.theme))
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .w(px(36.0))
                                    .h(px(36.0))
                                    .flex_shrink_0()
                                    .rounded(px(radius::CARD))
                                    .bg(c.danger.gpui_alpha(26))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(ui_icon(UiIcon::Refresh, icon::LG, c.danger.gpui())),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_size(px(text_size::TITLE))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c.text_primary.gpui())
                                            .child("从磁盘重新加载"),
                                    )
                                    .child(
                                        div().text_xs().text_color(c.text_secondary.gpui()).child(
                                            format!(
                                                "“{}”有未保存修改，重新加载将丢弃本地更改。",
                                                confirm.title
                                            ),
                                        ),
                                    ),
                            )
                            .child(self.icon_btn(
                                "reload-close",
                                UiIcon::Close,
                                icon::MD,
                                cx,
                                |this, cx| {
                                    this.close_modal(None, cx);
                                },
                            )),
                    )
                    .child(
                        div()
                            .px_3()
                            .py(px(10.0))
                            .rounded(px(radius::BUTTON))
                            .bg(c.sidebar_bg.gpui())
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .text_xs()
                            .child(ui_icon(UiIcon::FileText, icon::MD, c.text_muted.gpui()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(c.text_secondary.gpui())
                                    .child(path_text),
                            ),
                    )
                    .child(
                        div()
                            .pt(px(4.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("reload-cancel")
                                    .h(px(32.0))
                                    .px(px(14.0))
                                    .rounded(px(radius::BUTTON))
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .text_color(c.text_secondary.gpui())
                                    .hover(move |s| {
                                        s.bg(hover_bg).text_color(c.text_primary.gpui())
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.close_modal(Some(w), cx);
                                    }))
                                    .child("取消"),
                            )
                            .child(
                                div()
                                    .id("reload-confirm")
                                    .h(px(32.0))
                                    .px(px(16.0))
                                    .rounded(px(radius::BUTTON))
                                    .bg(c.danger.gpui())
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(gpui::white())
                                    .hover(|s| s.opacity(0.92))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.force_reload_tab(doc_id, cx);
                                    }))
                                    .child("放弃修改并重载"),
                            ),
                    ),
            )
    }

    pub(super) fn render_close_confirm_modal(
        &self,
        confirm: &CloseConfirm,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        let on_accent = accent_on_color(c.accent);
        let count = confirm.titles.len();
        let (action_label, subtitle) = close_confirm_copy(&confirm.scope, count);
        let names: Vec<String> = confirm.titles.iter().take(4).cloned().collect();
        let rest = count.saturating_sub(names.len());

        div()
            .id("close-confirm-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .bg(modal_backdrop(&self.theme))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    this.cancel_pending_close(w, cx);
                }),
            )
            .child(
                div()
                    .id("close-confirm-card")
                    .w(px(420.0))
                    .p(px(24.0))
                    .rounded(px(radius::MODAL))
                    .bg(c.popup_bg.gpui())
                    .border_1()
                    .border_color(c.border.gpui())
                    .shadow(modal_shadow(&self.theme))
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .w(px(36.0))
                                    .h(px(36.0))
                                    .flex_shrink_0()
                                    .rounded(px(radius::CARD))
                                    .bg(c.accent_soft.gpui())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(ui_icon(UiIcon::Save, icon::LG, c.accent.gpui())),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_size(px(text_size::TITLE))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c.text_primary.gpui())
                                            .child("保存修改"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(c.text_secondary.gpui())
                                            .child(subtitle),
                                    ),
                            )
                            .child(self.icon_btn(
                                "close-prompt-x",
                                UiIcon::Close,
                                icon::MD,
                                cx,
                                |this, cx| {
                                    this.close_modal(None, cx);
                                },
                            )),
                    )
                    .when(!names.is_empty(), |d| {
                        d.child(
                            div()
                                .px_3()
                                .py(px(10.0))
                                .rounded(px(radius::BUTTON))
                                .bg(c.sidebar_bg.gpui())
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .children(names.into_iter().map(|name| {
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .text_xs()
                                        .child(
                                            div()
                                                .w(px(6.0))
                                                .h(px(6.0))
                                                .rounded_full()
                                                .bg(c.accent.gpui()),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(c.text_primary.gpui())
                                                .child(name),
                                        )
                                        .child(
                                            div().text_color(c.text_muted.gpui()).child("未保存"),
                                        )
                                }))
                                .when(rest > 0, |d| {
                                    d.child(
                                        div()
                                            .pt(px(2.0))
                                            .text_xs()
                                            .text_color(c.text_muted.gpui())
                                            .child(format!("以及其他 {rest} 个文档")),
                                    )
                                }),
                        )
                    })
                    .child(
                        div()
                            .pt(px(4.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("close-prompt-cancel")
                                    .h(px(32.0))
                                    .px(px(14.0))
                                    .rounded(px(radius::BUTTON))
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .text_color(c.text_secondary.gpui())
                                    .hover(move |s| {
                                        s.bg(hover_bg).text_color(c.text_primary.gpui())
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.cancel_pending_close(w, cx);
                                    }))
                                    .child("取消"),
                            )
                            .child(
                                div()
                                    .id("close-prompt-discard")
                                    .h(px(32.0))
                                    .px(px(14.0))
                                    .rounded(px(radius::BUTTON))
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .text_color(c.danger.gpui())
                                    .hover(|s| s.bg(c.danger.gpui_alpha(20)))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.confirm_close_discard(w, cx);
                                    }))
                                    .child("不保存"),
                            )
                            .child(
                                div()
                                    .id("close-prompt-save")
                                    .h(px(32.0))
                                    .px(px(16.0))
                                    .rounded(px(radius::BUTTON))
                                    .bg(c.accent.gpui())
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(on_accent)
                                    .hover(|s| s.opacity(0.92))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.confirm_close_save(w, cx);
                                    }))
                                    .child(format!("保存并{action_label}")),
                            ),
                    ),
            )
    }

    /// 关于弹窗：独立、简洁的品牌信息卡片（与快捷键参考弹窗拆分为两个独立入口）。
    pub(super) fn render_about_modal(&self, cx: &Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        let mono_font = self.current_font_family(FontPickTarget::Code);

        let meta_row = |k: &'static str, v: &'static str| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .text_xs()
                .child(div().text_color(c.text_muted.gpui()).child(k))
                .child(
                    div()
                        .font_family(mono_font.clone())
                        .text_color(c.text_secondary.gpui())
                        .child(v),
                )
        };

        div()
            .id("about-modal")
            .absolute()
            .inset_0()
            .occlude()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .bg(modal_backdrop(&self.theme))
            .p_6()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    this.close_modal(Some(w), cx);
                }),
            )
            .child(
                div()
                    .id("about-dialog")
                    .relative()
                    .w(px(380.0))
                    .p(px(24.0))
                    .rounded(px(radius::MODAL))
                    .bg(c.popup_bg.gpui())
                    .border_1()
                    .border_color(c.border.gpui())
                    .shadow(modal_shadow(&self.theme))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(16.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div().absolute().top(px(12.0)).right(px(12.0)).child(
                            self.icon_btn("about-close", UiIcon::Close, icon::MD, cx, |this, cx| {
                                this.close_modal(None, cx);
                            }),
                        ),
                    )
                    .child(div().pt(px(8.0)).child(brand_logo(64.0)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(20.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c.text_primary.gpui())
                                    .child("ZeroView"),
                            )
                            .child(
                                div()
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded(px(radius::KEYCAP))
                                    .bg(c.code_inline_bg.gpui())
                                    .font_family(mono_font.clone())
                                    .text_size(px(text_size::MICRO))
                                    .text_color(c.text_secondary.gpui())
                                    .child(format!("v{}", env!("CARGO_PKG_VERSION"))),
                            )
                            .child(
                                div()
                                    .pt(px(2.0))
                                    .text_xs()
                                    .text_color(c.text_muted.gpui())
                                    .child("Markdown 阅读与编辑器"),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .px(px(14.0))
                            .py(px(12.0))
                            .rounded(px(radius::CARD))
                            .bg(c.sidebar_bg.gpui())
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(meta_row("引擎", "Rust · GPUI"))
                            .child(meta_row("许可证", "MIT + NO CLAUDE (MITNC-1.0)")),
                    )
                    .child(
                        div()
                            .w_full()
                            .pt(px(4.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("about-open-shortcuts")
                                    .h(px(32.0))
                                    .px(px(14.0))
                                    .rounded(px(radius::BUTTON))
                                    .border_1()
                                    .border_color(c.border.gpui())
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .text_color(c.text_secondary.gpui())
                                    .hover(move |s| {
                                        s.bg(hover_bg).text_color(c.text_primary.gpui())
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_modal(ActiveModal::Shortcuts, cx);
                                    }))
                                    .child("查看快捷键"),
                            )
                            .child(
                                div()
                                    .id("about-ok")
                                    .h(px(32.0))
                                    .px(px(16.0))
                                    .rounded(px(radius::BUTTON))
                                    .bg(c.sidebar_bg.gpui())
                                    .border_1()
                                    .border_color(c.border.gpui())
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c.text_primary.gpui())
                                    .hover(move |s| s.bg(hover_bg))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.close_modal(Some(w), cx);
                                    }))
                                    .child("关闭"),
                            ),
                    ),
            )
    }

    /// 快捷键参考弹窗（固定 560×480）：独立弹窗 + 4 分段圆角切换条 + 单列宽敞列表，切换不抖动。
    pub(super) fn render_shortcuts_modal(&self, cx: &Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        let mono_font = self.current_font_family(FontPickTarget::Code);
        let groups = about_shortcut_groups_for_platform(cfg!(target_os = "macos"));
        let active_ix = self.overlays.about_tab.min(groups.len().saturating_sub(1));
        let tab_labels = ["文件与窗口", "编辑与导航", "段落与格式", "视图与模式"];
        let active_items = groups
            .get(active_ix)
            .map(|(_, items)| items.clone())
            .unwrap_or_default();
        let seg_track_bg = if self.theme.is_dark {
            c.text_primary.gpui().opacity(0.05)
        } else {
            c.text_primary.gpui().opacity(0.045)
        };

        div()
            .id("shortcuts-modal")
            .absolute()
            .inset_0()
            .occlude()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .bg(modal_backdrop(&self.theme))
            .p_6()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    this.close_modal(Some(w), cx);
                }),
            )
            .child(
                div()
                    .id("shortcuts-dialog")
                    .w(px(560.0))
                    .h(px(480.0))
                    .max_w_full()
                    .max_h_full()
                    .rounded(px(radius::MODAL))
                    .bg(c.popup_bg.gpui())
                    .border_1()
                    .border_color(c.border.gpui())
                    .shadow(modal_shadow(&self.theme))
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(24.0))
                            .pt(px(20.0))
                            .pb(px(12.0))
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(text_size::TITLE))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c.text_primary.gpui())
                                    .child("快捷键"),
                            )
                            .child(self.icon_btn(
                                "shortcuts-close",
                                UiIcon::Close,
                                icon::MD,
                                cx,
                                |this, cx| {
                                    this.close_modal(None, cx);
                                },
                            )),
                    )
                    // 4 分段圆角切换条
                    .child(
                        div().px(px(24.0)).pb(px(12.0)).flex_shrink_0().child(
                            div()
                                .w_full()
                                .h(px(32.0))
                                .p(px(3.0))
                                .rounded(px(radius::BUTTON))
                                .bg(seg_track_bg)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(2.0))
                                .children(tab_labels.into_iter().enumerate().map(|(ix, label)| {
                                    let active = ix == active_ix;
                                    div()
                                        .id(("shortcuts-tab", ix))
                                        .flex_1()
                                        .h_full()
                                        .rounded(px(radius::CONTROL))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_xs()
                                        .cursor_pointer()
                                        .bg(if active {
                                            c.editor_bg.gpui()
                                        } else {
                                            gpui::transparent_black()
                                        })
                                        .border_1()
                                        .border_color(if active {
                                            c.border_subtle.gpui()
                                        } else {
                                            gpui::transparent_black()
                                        })
                                        .text_color(if active {
                                            c.text_primary.gpui()
                                        } else {
                                            c.text_muted.gpui()
                                        })
                                        .when(active, |d| d.font_weight(FontWeight::MEDIUM))
                                        .when(!active, |d| {
                                            d.hover(move |s| {
                                                s.bg(hover_bg).text_color(c.text_primary.gpui())
                                            })
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.overlays.about_tab = ix;
                                            cx.notify();
                                        }))
                                        .child(label)
                                })),
                        ),
                    )
                    // 单列宽敞快捷键列表
                    .child(
                        div()
                            .id("about-shortcuts-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(16.0))
                            .pb(px(16.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .children(active_items.into_iter().map(|(desc, keys)| {
                                div()
                                    .h(px(34.0))
                                    .px(px(8.0))
                                    .rounded(px(radius::CONTROL))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .text_xs()
                                    .hover(move |s| s.bg(hover_bg))
                                    .child(div().text_color(c.text_secondary.gpui()).child(desc))
                                    .child(div().flex_shrink_0().child(render_keycaps(
                                        &keys,
                                        &self.theme,
                                        &mono_font,
                                    )))
                            })),
                    ),
            )
    }

    fn pref_font_row(
        &self,
        label: &'static str,
        target: FontPickTarget,
        open: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        let selected = self.font_override(target).is_some();
        let current = self.current_font_family(target);
        let value = if selected {
            current
        } else {
            format!("{current}（默认）")
        };
        div()
            .h(px(40.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_3()
            .text_xs()
            .child(div().text_color(c.text_primary.gpui()).child(label))
            .child(
                div()
                    .id(("pref-font", target as usize))
                    .w(px(220.0))
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(radius::CONTROL))
                    .border_1()
                    .border_color(if open {
                        c.accent.gpui()
                    } else {
                        c.border.gpui()
                    })
                    .bg(if open {
                        c.accent_soft.gpui()
                    } else {
                        c.sidebar_bg.gpui()
                    })
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .when(!open, |d| d.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.overlays.font_picker() == Some(target) {
                            this.close_font_picker(cx);
                        } else {
                            this.overlays.core.set_font_picker(Some(target));
                            this.overlays
                                .font_filter_input
                                .update(cx, |inp, cx| inp.set_text("", cx));
                            let _ = this.overlays.core.take_pending_focus();
                            let focus = this
                                .overlays
                                .font_filter_input
                                .read(cx)
                                .focus_handle
                                .clone();
                            window.focus(&focus);
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(if open {
                                c.accent.gpui()
                            } else {
                                c.text_secondary.gpui()
                            })
                            .child(value),
                    )
                    .child(ui_icon(
                        UiIcon::ChevronDown,
                        icon::SM,
                        if open {
                            c.accent.gpui()
                        } else {
                            c.text_muted.gpui()
                        },
                    )),
            )
    }

    fn pref_stepper(
        &self,
        label: &'static str,
        value: String,
        mono_font: &str,
        cx: &Context<Self>,
        on_dec: impl Fn(&mut Self) + 'static,
        on_inc: impl Fn(&mut Self) + 'static,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        div()
            .h(px(40.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .text_xs()
            .child(div().text_color(c.text_primary.gpui()).child(label))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id((label, 1usize))
                            .w(px(26.0))
                            .h(px(26.0))
                            .rounded(px(radius::CONTROL))
                            .border_1()
                            .border_color(c.border.gpui())
                            .bg(c.sidebar_bg.gpui())
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(move |s| s.bg(hover_bg))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                on_dec(this);
                                this.sync_config_to_tabs(cx);
                            }))
                            .child(ui_icon(UiIcon::Minus, icon::SM, c.text_secondary.gpui())),
                    )
                    .child(
                        div()
                            .w(px(60.0))
                            .text_center()
                            .font_family(mono_font.to_string())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c.text_primary.gpui())
                            .child(value),
                    )
                    .child(
                        div()
                            .id((label, 2usize))
                            .w(px(26.0))
                            .h(px(26.0))
                            .rounded(px(radius::CONTROL))
                            .border_1()
                            .border_color(c.border.gpui())
                            .bg(c.sidebar_bg.gpui())
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(move |s| s.bg(hover_bg))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                on_inc(this);
                                this.sync_config_to_tabs(cx);
                            }))
                            .child(ui_icon(UiIcon::Plus, icon::SM, c.text_secondary.gpui())),
                    ),
            )
    }

    fn pref_toggle(
        &self,
        id: &'static str,
        label: &'static str,
        caption: Option<&'static str>,
        enabled: bool,
        cx: &Context<Self>,
        toggle: impl Fn(&mut Self) + 'static,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        div()
            .id(id)
            .min_h(px(40.0))
            .py(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_4()
            .text_xs()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                toggle(this);
                this.sync_config_to_tabs(cx);
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(div().text_color(c.text_primary.gpui()).child(label))
                    .when_some(caption, |d, note| {
                        d.child(div().text_color(c.text_muted.gpui()).child(note))
                    }),
            )
            .child(render_toggle_switch(enabled, &self.theme))
    }

    /// 偏好设置：图片保存目录配置行与模板说明。
    fn pref_image_folder_row(&self, _cx: &Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .text_xs()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(c.text_primary.gpui())
                            .child("图片保存目录"),
                    )
                    .child(
                        div()
                            .w(px(220.0))
                            .h(px(28.0))
                            .px_2()
                            .rounded(px(radius::CONTROL))
                            .bg(c.sidebar_bg.gpui())
                            .border_1()
                            .border_color(c.border.gpui())
                            .flex()
                            .items_center()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.overlays.image_folder_input.clone()),
                            ),
                    ),
            )
            .child(
                div()
                    .text_color(c.text_muted.gpui())
                    .child("留空默认 ./assets，支持 ${filename}.assets 模板"),
            )
    }

    /// 偏好设置：图床上传配置区块（位于固定高详情区内，切换模式不改变外框尺寸）。
    fn pref_image_upload_section(&self, cx: &Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        let on_accent = accent_on_color(c.accent);
        let mode = self.config.image_upload_mode;
        let seg_track_bg = if self.theme.is_dark {
            c.text_primary.gpui().opacity(0.05)
        } else {
            c.text_primary.gpui().opacity(0.045)
        };
        let mode_btn = |id: &'static str, target: ImageUploadMode, label: &'static str| {
            let active = mode == target;
            div()
                .id(id)
                .h(px(24.0))
                .px(px(10.0))
                .rounded(px(radius::CONTROL))
                .border_1()
                .border_color(if active {
                    c.border_subtle.gpui()
                } else {
                    gpui::transparent_black()
                })
                .bg(if active {
                    c.editor_bg.gpui()
                } else {
                    gpui::transparent_black()
                })
                .flex()
                .items_center()
                .text_color(if active {
                    c.text_primary.gpui()
                } else {
                    c.text_muted.gpui()
                })
                .when(active, |d| d.font_weight(FontWeight::MEDIUM))
                .when(!active, |d| {
                    d.hover(move |s| s.bg(hover_bg).text_color(c.text_primary.gpui()))
                })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.config.image_upload_mode != target {
                        this.config.image_upload_mode = target;
                        this.sync_config_to_tabs(cx);
                    }
                }))
                .child(label)
        };

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .text_xs()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().text_color(c.text_primary.gpui()).child("图床上传"))
                    .child(
                        div()
                            .p(px(2.0))
                            .rounded(px(radius::BUTTON))
                            .bg(seg_track_bg)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0))
                            .child(mode_btn("pref-upload-none", ImageUploadMode::None, "关闭"))
                            .child(mode_btn(
                                "pref-upload-picgo",
                                ImageUploadMode::PicGoServer,
                                "PicGo / PicList",
                            ))
                            .child(mode_btn(
                                "pref-upload-cli",
                                ImageUploadMode::CustomCommand,
                                "自定义 CLI",
                            )),
                    ),
            )
            .when(mode == ImageUploadMode::PicGoServer, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_color(c.text_primary.gpui())
                                        .child("上传接口 URL"),
                                )
                                .child(
                                    div()
                                        .w(px(220.0))
                                        .h(px(28.0))
                                        .px_2()
                                        .rounded(px(radius::CONTROL))
                                        .bg(c.sidebar_bg.gpui())
                                        .border_1()
                                        .border_color(c.border.gpui())
                                        .flex()
                                        .items_center()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_mouse_down(MouseButton::Right, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .child(
                                            div().flex_1().min_w_0().child(
                                                self.overlays.image_upload_endpoint_input.clone(),
                                            ),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .text_color(c.text_muted.gpui())
                                .child("默认 http://127.0.0.1:36677/upload"),
                        ),
                )
            })
            .when(mode == ImageUploadMode::CustomCommand, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_color(c.text_primary.gpui())
                                        .child("上传命令模板"),
                                )
                                .child(
                                    div()
                                        .w(px(220.0))
                                        .h(px(28.0))
                                        .px_2()
                                        .rounded(px(radius::CONTROL))
                                        .bg(c.sidebar_bg.gpui())
                                        .border_1()
                                        .border_color(c.border.gpui())
                                        .flex()
                                        .items_center()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_mouse_down(MouseButton::Right, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .child(
                                            div().flex_1().min_w_0().child(
                                                self.overlays.image_upload_command_input.clone(),
                                            ),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .text_color(c.text_muted.gpui())
                                .child("支持 {path} 占位符，标准输出返回图片 URL"),
                        ),
                )
            })
            .when(mode != ImageUploadMode::None, |d| {
                d.child(self.pref_toggle(
                    "pref-auto-upload-img",
                    "插入图片时自动上传",
                    None,
                    self.config.auto_upload_images,
                    cx,
                    |this| this.config.auto_upload_images = !this.config.auto_upload_images,
                ))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_color(c.text_secondary.gpui())
                                .child("当前文档中的本地图片"),
                        )
                        .child(
                            div()
                                .id("pref-upload-all-now")
                                .h(px(28.0))
                                .px_3()
                                .rounded(px(radius::CONTROL))
                                .bg(c.accent.gpui())
                                .flex()
                                .items_center()
                                .text_color(on_accent)
                                .font_weight(FontWeight::MEDIUM)
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.92))
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.close_modal(Some(w), cx);
                                    this.upload_all_local_images_in_active_tab(cx);
                                }))
                                .child("上传本地图片"),
                        ),
                )
            })
    }
}

/// 生成两段式删除确认弹窗的平台化文案与高危样式标记。
pub(super) fn delete_confirm_copy_for_platform(
    confirm: &DeleteConfirm,
    is_macos: bool,
) -> (&'static str, String, &'static str, bool) {
    match &confirm.mode {
        DeleteConfirmMode::Trash => {
            if is_macos {
                (
                    "移至废纸篓",
                    format!("将把“{}”移至废纸篓，后续可在系统中还原。", confirm.name),
                    "移至废纸篓",
                    false,
                )
            } else {
                (
                    "移至回收站",
                    format!("将把“{}”移至回收站，后续可在系统中还原。", confirm.name),
                    "移至回收站",
                    false,
                )
            }
        }
        DeleteConfirmMode::PermanentFallback { reason } => (
            "无法移至回收站",
            format!(
                "此位置不支持回收站（{reason}）。是否改为永久删除“{}”？该操作无法撤销。",
                confirm.name
            ),
            "确认永久删除",
            true,
        ),
    }
}

/// 生成关闭/退出未保存文档确认弹窗的动作文案与副标题。
pub(super) fn close_confirm_copy(scope: &CloseScope, count: usize) -> (&'static str, String) {
    let is_quit = matches!(scope, CloseScope::Quit);
    let action_label = if is_quit { "退出" } else { "关闭" };
    let subtitle = if count > 1 {
        format!("{action_label}前有 {count} 个文档尚未保存，选择“不保存”将丢失这些修改。")
    } else {
        format!("{action_label}前该文档尚未保存，选择“不保存”将丢失修改。")
    };
    (action_label, subtitle)
}

/// 按「文件与窗口」「编辑与导航」「段落与格式」「视图与模式」四组生成当前平台的快捷键参考列表。
pub(super) fn about_shortcut_groups_for_platform(
    is_macos: bool,
) -> Vec<(&'static str, Vec<(&'static str, String)>)> {
    let k = |hint: ShortcutHint| shortcut_label_for_platform(hint, is_macos);
    let pair = |a: ShortcutHint, b: ShortcutHint| {
        [k(a), k(b)]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" / ")
    };
    let triple = |a: ShortcutHint, b: ShortcutHint, c: ShortcutHint| {
        [k(a), k(b), k(c)]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" / ")
    };

    let mut groups = vec![
        (
            "文件与窗口",
            vec![
                ("新建标签页", k(ShortcutHint::NewTab).to_string()),
                ("新建窗口", k(ShortcutHint::NewWindow).to_string()),
                (
                    "打开文件 / 文件夹",
                    pair(ShortcutHint::OpenFile, ShortcutHint::OpenFolder),
                ),
                (
                    "保存 / 另存为",
                    pair(ShortcutHint::Save, ShortcutHint::SaveAs),
                ),
                ("关闭标签页", k(ShortcutHint::CloseTab).to_string()),
                (
                    "重命名当前文档",
                    k(ShortcutHint::RenameDocument).to_string(),
                ),
                ("偏好设置", k(ShortcutHint::Preferences).to_string()),
                ("最小化窗口", k(ShortcutHint::MinimizeWindow).to_string()),
                (
                    "隐藏应用 / 其他",
                    pair(ShortcutHint::HideApp, ShortcutHint::HideOthers),
                ),
                ("退出 ZeroView", k(ShortcutHint::Quit).to_string()),
            ],
        ),
        (
            "编辑与导航",
            vec![
                ("撤销 / 重做", pair(ShortcutHint::Undo, ShortcutHint::Redo)),
                (
                    "剪切 / 复制 / 粘贴",
                    triple(ShortcutHint::Cut, ShortcutHint::Copy, ShortcutHint::Paste),
                ),
                ("全选", k(ShortcutHint::SelectAll).to_string()),
                (
                    "查找 / 查找与替换",
                    pair(ShortcutHint::Find, ShortcutHint::Replace),
                ),
                (
                    "查找下一个 / 上一个",
                    pair(ShortcutHint::FindNext, ShortcutHint::FindPrev),
                ),
                ("全局搜索", k(ShortcutHint::GlobalSearch).to_string()),
                ("快速打开", k(ShortcutHint::QuickOpen).to_string()),
                (
                    "行首 / 行尾",
                    pair(ShortcutHint::LineStart, ShortcutHint::LineEnd),
                ),
                (
                    "按词左移 / 右移",
                    pair(ShortcutHint::WordLeft, ShortcutHint::WordRight),
                ),
                (
                    "文档开头 / 末尾",
                    pair(ShortcutHint::DocumentStart, ShortcutHint::DocumentEnd),
                ),
                (
                    "向上 / 向下翻页",
                    pair(ShortcutHint::PageUp, ShortcutHint::PageDown),
                ),
                ("向左删词", k(ShortcutHint::DeleteWordBackward).to_string()),
                ("删至行首", k(ShortcutHint::DeleteToLineStart).to_string()),
            ],
        ),
        (
            "段落与格式",
            vec![
                (
                    "标题层级 / 正文",
                    pair(ShortcutHint::HeadingRange, ShortcutHint::Paragraph),
                ),
                ("引用块", k(ShortcutHint::Blockquote).to_string()),
                (
                    "无序 / 有序列表",
                    pair(ShortcutHint::BulletList, ShortcutHint::OrderedList),
                ),
                ("任务列表", k(ShortcutHint::TaskList).to_string()),
                (
                    "代码块 / 公式块",
                    pair(ShortcutHint::CodeBlock, ShortcutHint::MathBlock),
                ),
                (
                    "插入表格 / 超链接",
                    pair(ShortcutHint::InsertTable, ShortcutHint::InsertLink),
                ),
                (
                    "加粗 / 斜体",
                    pair(ShortcutHint::Bold, ShortcutHint::Italic),
                ),
                ("行内代码", k(ShortcutHint::InlineCode).to_string()),
                (
                    "删除线 / 高亮",
                    pair(ShortcutHint::Strikethrough, ShortcutHint::Highlight),
                ),
            ],
        ),
        (
            "视图与模式",
            vec![
                (
                    "显示 / 隐藏侧边栏",
                    k(ShortcutHint::ToggleSidebar).to_string(),
                ),
                (
                    "源代码模式切换",
                    k(ShortcutHint::ToggleSourceMode).to_string(),
                ),
                ("专注模式", k(ShortcutHint::ToggleFocusMode).to_string()),
                (
                    "打字机模式",
                    k(ShortcutHint::ToggleTypewriterMode).to_string(),
                ),
                (
                    "放大 / 缩小视图",
                    pair(ShortcutHint::ZoomIn, ShortcutHint::ZoomOut),
                ),
                ("实际大小", k(ShortcutHint::ZoomReset).to_string()),
            ],
        ),
    ];

    for (_, items) in &mut groups {
        items.retain(|(_, key)| !key.is_empty());
    }
    groups
}
