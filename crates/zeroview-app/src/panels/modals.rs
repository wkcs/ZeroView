//! 模态弹窗渲染与文案纯函数：偏好设置、关于与快捷键参考、删除确认、磁盘重载确认与关闭保存确认。

use crate::actions::{ShortcutHint, shortcut_label_for_platform};
use crate::app_state::{
    CloseConfirm, CloseScope, DeleteConfirm, DeleteConfirmMode, FontPickTarget, ReloadConfirm,
    ZeroViewApp,
};
use crate::icons::{UiIcon, ui_icon};
use crate::theme_ext::RgbaExt;
use gpui::{
    Context, FontWeight, InteractiveElement, IntoElement, MouseButton, div, prelude::*, px,
};
use zeroview_workspace::{AppConfig, ImageUploadMode};

impl ZeroViewApp {
    pub(super) fn render_preferences_modal(
        &self,
        font_picker: Option<FontPickTarget>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        div()
            .id("prefs-modal")
            .absolute()
            .inset_0()
            // 阻断下层命中：弹窗上的滚轮不应传给后面的编辑器。
            .occlude()
            // 冒泡由内向外：弹窗内部列表先滚动，再在这里截断，后面的文档不再跟随。
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .bg(gpui::black().opacity(0.24))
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
                    .w(px(460.0))
                    .max_h_full()
                    .overflow_y_scroll()
                    .p_5()
                    .rounded(px(8.0))
                    .bg(c.popup_bg.gpui())
                    .border_1()
                    .border_color(c.border.gpui())
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .text_base()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c.text_primary.gpui())
                                    .child(ui_icon(UiIcon::Settings, 16.0, c.text_primary.gpui()))
                                    .child("偏好设置 (Preferences)"),
                            )
                            .child(self.icon_btn(
                                "prefs-close",
                                UiIcon::Close,
                                13.0,
                                cx,
                                |this, cx| {
                                    this.close_modal(None, cx);
                                },
                            )),
                    )
                    .child(self.pref_font_row(
                        "正文字体",
                        FontPickTarget::Body,
                        font_picker == Some(FontPickTarget::Body),
                        cx,
                    ))
                    .when(font_picker == Some(FontPickTarget::Body), |d| {
                        d.child(self.render_font_picker(FontPickTarget::Body, cx))
                    })
                    .child(self.pref_font_row(
                        "代码字体",
                        FontPickTarget::Code,
                        font_picker == Some(FontPickTarget::Code),
                        cx,
                    ))
                    .when(font_picker == Some(FontPickTarget::Code), |d| {
                        d.child(self.render_font_picker(FontPickTarget::Code, cx))
                    })
                    .child(self.pref_stepper(
                        "正文字号",
                        format!("{:.0} px", self.config.font_size),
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
                    .child(self.pref_toggle(
                        "pref-autosave",
                        "自动保存已关联文件",
                        self.config.auto_save,
                        cx,
                        |this| this.config.auto_save = !this.config.auto_save,
                    ))
                    .child(self.pref_toggle(
                        "pref-code-linenum",
                        "代码块显示行号",
                        self.config.show_line_numbers_in_code,
                        cx,
                        |this| {
                            this.config.show_line_numbers_in_code =
                                !this.config.show_line_numbers_in_code
                        },
                    ))
                    .child(self.pref_toggle(
                        "pref-copy-rich-html",
                        "复制时同时写入富文本 (Word / 飞书 / 公众号)",
                        self.config.copy_rich_html,
                        cx,
                        |this| this.config.copy_rich_html = !this.config.copy_rich_html,
                    ))
                    .child(self.pref_toggle(
                        "pref-copyimg",
                        "拖入图片时复制到保存目录",
                        self.config.copy_image_on_drop,
                        cx,
                        |this| this.config.copy_image_on_drop = !this.config.copy_image_on_drop,
                    ))
                    .child(self.pref_image_folder_row(cx))
                    .child(self.pref_image_upload_section(cx))
                    .child(
                        div()
                            .text_xs()
                            .text_color(c.text_muted.gpui())
                            .child(format!(
                                "配置路径: {}",
                                AppConfig::config_file_path().display()
                            )),
                    ),
            )
    }

    pub(super) fn render_delete_confirm_modal(
        &self,
        confirm: &DeleteConfirm,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let (title, subtitle, confirm_label, is_permanent) =
            delete_confirm_copy_for_platform(confirm, cfg!(target_os = "macos"));
        let path_text = confirm.path.display().to_string();
        let icon = if confirm.is_dir {
            UiIcon::Folder
        } else {
            UiIcon::FileText
        };
        let badge_bg = if is_permanent {
            c.danger.gpui_alpha(30)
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

        div()
            .id("delete-confirm-backdrop")
            .absolute()
            .inset_0()
            // 阻断下层命中：弹窗上的滚轮不应传给后面的编辑器。
            .occlude()
            // 冒泡由内向外：弹窗内部列表先滚动，再在这里截断，后面的文档不再跟随。
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .bg(gpui::black().opacity(0.24))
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
                    .rounded(px(10.0))
                    .bg(c.popup_bg.gpui())
                    .border_1()
                    .border_color(if is_permanent {
                        c.danger.gpui_alpha(120)
                    } else {
                        c.border_subtle.gpui()
                    })
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // 头部：警示图标 + 标题 + 说明
                    .child(
                        div()
                            .px(px(18.0))
                            .pt(px(16.0))
                            .pb(px(12.0))
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .rounded(px(6.0))
                                    .bg(badge_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(ui_icon(UiIcon::Trash, 13.5, badge_fg)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::MEDIUM)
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
                                12.0,
                                cx,
                                |this, cx| {
                                    this.close_modal(None, cx);
                                },
                            )),
                    )
                    // 目标路径与未保存提示
                    .child(
                        div()
                            .px(px(18.0))
                            .pb(px(2.0))
                            .child(
                                div()
                                    .py(px(4.0))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .text_xs()
                                    .child(ui_icon(icon, 13.0, c.text_muted.gpui()))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(c.text_muted.gpui())
                                            .child(path_text),
                                    ),
                            )
                            .when(confirm.has_dirty_tab, |d| {
                                d.child(
                                    div()
                                        .py(px(2.0))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .text_xs()
                                        .text_color(c.danger.gpui())
                                        .child(
                                            div()
                                                .w(px(5.0))
                                                .h(px(5.0))
                                                .rounded_full()
                                                .bg(c.danger.gpui()),
                                        )
                                        .child("该文档在标签页中还有未保存的修改"),
                                )
                            }),
                    )
                    // 底部操作区
                    .child(
                        div()
                            .mt(px(12.0))
                            .px(px(18.0))
                            .py(px(12.0))
                            .border_t_1()
                            .border_color(c.border_subtle.gpui())
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("del-cancel")
                                    .px(px(12.0))
                                    .py(px(5.0))
                                    .rounded(px(5.0))
                                    .text_xs()
                                    .text_color(c.text_secondary.gpui())
                                    .hover(|s| {
                                        s.bg(c.border_subtle.gpui())
                                            .text_color(c.text_primary.gpui())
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
                                    .px(px(14.0))
                                    .py(px(5.0))
                                    .rounded(px(5.0))
                                    .bg(primary_bg)
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(gpui::white())
                                    .hover(|s| s.opacity(0.9))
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
        let doc_id = confirm.doc_id;
        let path_text = confirm.path.display().to_string();

        div()
            .id("reload-confirm-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .bg(gpui::black().opacity(0.24))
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
                    .rounded(px(10.0))
                    .bg(c.popup_bg.gpui())
                    .border_1()
                    .border_color(c.border_subtle.gpui())
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(18.0))
                            .pt(px(16.0))
                            .pb(px(12.0))
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .rounded(px(6.0))
                                    .bg(c.danger.gpui_alpha(28))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(ui_icon(UiIcon::Refresh, 13.5, c.danger.gpui())),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c.text_primary.gpui())
                                            .child("从磁盘重新加载"),
                                    )
                                    .child(
                                        div().text_xs().text_color(c.text_secondary.gpui()).child(
                                            format!(
                                                "文档 “{}” 存在未保存的修改。重新加载将放弃全部本地更改并替换为磁盘最新版本。",
                                                confirm.title
                                            ),
                                        ),
                                    ),
                            )
                            .child(self.icon_btn(
                                "reload-close",
                                UiIcon::Close,
                                12.0,
                                cx,
                                |this, cx| {
                                    this.close_modal(None, cx);
                                },
                            )),
                    )
                    .child(
                        div().px(px(18.0)).pb(px(2.0)).child(
                            div()
                                .py(px(4.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .text_xs()
                                .child(ui_icon(UiIcon::FileText, 13.0, c.text_muted.gpui()))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(c.text_muted.gpui())
                                        .child(path_text),
                                ),
                        ),
                    )
                    .child(
                        div()
                            .mt(px(12.0))
                            .px(px(18.0))
                            .py(px(12.0))
                            .border_t_1()
                            .border_color(c.border_subtle.gpui())
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("reload-cancel")
                                    .px(px(12.0))
                                    .py(px(5.0))
                                    .rounded(px(5.0))
                                    .text_xs()
                                    .text_color(c.text_secondary.gpui())
                                    .hover(|s| {
                                        s.bg(c.border_subtle.gpui())
                                            .text_color(c.text_primary.gpui())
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
                                    .px(px(14.0))
                                    .py(px(5.0))
                                    .rounded(px(5.0))
                                    .bg(c.danger.gpui())
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(gpui::white())
                                    .hover(|s| s.opacity(0.9))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.force_reload_tab(doc_id, cx);
                                    }))
                                    .child("放弃本地并重新加载"),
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
        let count = confirm.titles.len();
        let (action_label, subtitle) = close_confirm_copy(&confirm.scope, count);
        let names: Vec<String> = confirm.titles.iter().take(4).cloned().collect();
        let rest = count.saturating_sub(names.len());

        div()
            .id("close-confirm-backdrop")
            .absolute()
            .inset_0()
            // 阻断下层命中：弹窗上的滚轮不应传给后面的编辑器。
            .occlude()
            // 冒泡由内向外：弹窗内部列表先滚动，再在这里截断，后面的文档不再跟随。
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .bg(gpui::black().opacity(0.24))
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
                    .rounded(px(10.0))
                    .bg(c.popup_bg.gpui())
                    .border_1()
                    .border_color(c.border_subtle.gpui())
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // 头部：图标徽标 + 标题 + 一句说明
                    .child(
                        div()
                            .px(px(18.0))
                            .pt(px(16.0))
                            .pb(px(12.0))
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .rounded(px(6.0))
                                    .bg(c.accent_soft.gpui())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(ui_icon(UiIcon::Save, 14.0, c.accent.gpui())),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::MEDIUM)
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
                                12.0,
                                cx,
                                |this, cx| {
                                    this.close_modal(None, cx);
                                },
                            )),
                    )
                    // 待保存的文档列表
                    .child(
                        div()
                            .px(px(18.0))
                            .pb(px(2.0))
                            .flex()
                            .flex_col()
                            .when(!names.is_empty(), |d| {
                                d.child(div().h(px(1.0)).mb(px(6.0)).bg(c.border_subtle.gpui()))
                            })
                            .children(names.into_iter().map(|name| {
                                div()
                                    .py(px(4.0))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .text_xs()
                                    .child(
                                        div()
                                            .w(px(5.0))
                                            .h(px(5.0))
                                            .rounded_full()
                                            .bg(c.accent.gpui()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(c.text_secondary.gpui())
                                            .child(name),
                                    )
                                    .child(div().text_color(c.text_muted.gpui()).child("未保存"))
                            }))
                            .when(rest > 0, |d| {
                                d.child(
                                    div()
                                        .py(px(2.0))
                                        .text_xs()
                                        .text_color(c.text_muted.gpui())
                                        .child(format!("以及其他 {rest} 个文档")),
                                )
                            }),
                    )
                    // 底部操作区
                    .child(
                        div()
                            .mt(px(12.0))
                            .px(px(18.0))
                            .py(px(12.0))
                            .border_t_1()
                            .border_color(c.border_subtle.gpui())
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("close-prompt-cancel")
                                    .px(px(12.0))
                                    .py(px(5.0))
                                    .rounded(px(5.0))
                                    .text_xs()
                                    .text_color(c.text_secondary.gpui())
                                    .hover(|s| {
                                        s.bg(c.border_subtle.gpui())
                                            .text_color(c.text_primary.gpui())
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
                                    .px(px(12.0))
                                    .py(px(5.0))
                                    .rounded(px(5.0))
                                    .text_xs()
                                    .text_color(c.danger.gpui())
                                    .hover(|s| s.bg(c.accent_soft.gpui()))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.confirm_close_discard(w, cx);
                                    }))
                                    .child("不保存"),
                            )
                            .child(
                                div()
                                    .id("close-prompt-save")
                                    .px(px(14.0))
                                    .py(px(5.0))
                                    .rounded(px(5.0))
                                    .bg(c.accent.gpui())
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(gpui::white())
                                    .hover(|s| s.opacity(0.9))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.confirm_close_save(w, cx);
                                    }))
                                    .child(format!("保存并{action_label}")),
                            ),
                    ),
            )
    }

    pub(super) fn render_about_modal(&self, cx: &Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let groups = about_shortcut_groups_for_platform(cfg!(target_os = "macos"));
        let mut iter = groups.into_iter();
        let g_file = iter.next().unwrap();
        let g_edit = iter.next().unwrap();
        let g_para = iter.next().unwrap();
        let g_view = iter.next().unwrap();

        let render_group = |(title, items): (&'static str, Vec<(&'static str, String)>)| {
            div()
                .p_2p5()
                .rounded(px(6.0))
                .bg(c.editor_bg.gpui())
                .border_1()
                .border_color(c.border_subtle.gpui())
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .pb_1()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.accent.gpui())
                        .child(title),
                )
                .children(items.into_iter().map(|(desc, keys)| {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .text_xs()
                        .child(div().text_color(c.text_secondary.gpui()).child(desc))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c.text_primary.gpui())
                                .flex_shrink_0()
                                .child(keys),
                        )
                }))
        };

        div()
            .id("about-modal")
            .absolute()
            .inset_0()
            // 阻断下层命中：弹窗上的滚轮不应传给后面的编辑器。
            .occlude()
            // 冒泡由内向外：弹窗内部列表先滚动，再在这里截断，后面的文档不再跟随。
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .bg(gpui::black().opacity(0.24))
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
                    .w(px(680.0))
                    .max_w(px(740.0))
                    .p_5()
                    .rounded(px(8.0))
                    .bg(c.popup_bg.gpui())
                    .border_1()
                    .border_color(c.border.gpui())
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .text_base()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c.text_primary.gpui())
                                    .child(ui_icon(UiIcon::Info, 16.0, c.accent.gpui()))
                                    .child(format!("ZeroView v{}", env!("CARGO_PKG_VERSION"))),
                            )
                            .child(self.icon_btn(
                                "about-close",
                                UiIcon::Close,
                                13.0,
                                cx,
                                |this, cx| {
                                    this.close_modal(None, cx);
                                },
                            )),
                    )
                    .child(
                        div().text_xs().text_color(c.text_secondary.gpui()).child(
                            "Zero 品牌轻量 Markdown 阅读与即时渲染编辑器（纯 Rust + GPUI）。",
                        ),
                    )
                    .child(
                        div()
                            .id("about-shortcuts-scroll")
                            .max_h(px(480.0))
                            .overflow_y_scroll()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_2p5()
                                    .child(render_group(g_file))
                                    .child(render_group(g_view)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_2p5()
                                    .child(render_group(g_edit))
                                    .child(render_group(g_para)),
                            ),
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
        let selected = self.font_override(target).is_some();
        let current = self.current_font_family(target);
        let value = if selected {
            current
        } else {
            format!("{current}（主题）")
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .text_xs()
            .child(div().text_color(c.text_primary.gpui()).child(label))
            .child(
                div()
                    .id(("pref-font", target as usize))
                    .max_w(px(220.0))
                    .px_2()
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(if open {
                        c.accent.gpui()
                    } else {
                        c.border.gpui()
                    })
                    .bg(if open {
                        c.accent_soft.gpui()
                    } else {
                        c.editor_bg.gpui()
                    })
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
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
                            .truncate()
                            .text_color(c.text_secondary.gpui())
                            .child(value),
                    )
                    .child(ui_icon(UiIcon::ChevronDown, 11.0, c.text_muted.gpui())),
            )
    }

    fn pref_stepper(
        &self,
        label: &'static str,
        value: String,
        cx: &Context<Self>,
        on_dec: impl Fn(&mut Self) + 'static,
        on_inc: impl Fn(&mut Self) + 'static,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        div()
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
                    .gap_2()
                    .child(
                        div()
                            .id((label, 1usize))
                            .w(px(24.0))
                            .h(px(22.0))
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(c.border.gpui())
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(c.accent_soft.gpui()))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                on_dec(this);
                                this.sync_config_to_tabs(cx);
                            }))
                            .child(ui_icon(UiIcon::Minus, 11.5, c.text_primary.gpui())),
                    )
                    .child(
                        div()
                            .w(px(54.0))
                            .text_center()
                            .text_color(c.text_secondary.gpui())
                            .child(value),
                    )
                    .child(
                        div()
                            .id((label, 2usize))
                            .w(px(24.0))
                            .h(px(22.0))
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(c.border.gpui())
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(c.accent_soft.gpui()))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                on_inc(this);
                                this.sync_config_to_tabs(cx);
                            }))
                            .child(ui_icon(UiIcon::Plus, 11.5, c.text_primary.gpui())),
                    ),
            )
    }

    fn pref_toggle(
        &self,
        id: &'static str,
        label: &'static str,
        enabled: bool,
        cx: &Context<Self>,
        toggle: impl Fn(&mut Self) + 'static,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        div()
            .id(id)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .text_xs()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                toggle(this);
                this.sync_config_to_tabs(cx);
            }))
            .child(div().text_color(c.text_primary.gpui()).child(label))
            .child(
                div()
                    .px_2()
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(if enabled {
                        c.accent.gpui()
                    } else {
                        c.border_subtle.gpui()
                    })
                    .text_color(if enabled {
                        gpui::white()
                    } else {
                        c.text_muted.gpui()
                    })
                    .child(if enabled { "ON" } else { "OFF" }),
            )
    }

    /// 偏好设置：图片保存目录配置行与模板说明。
    fn pref_image_folder_row(&self, _cx: &Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        div()
            .flex()
            .flex_col()
            .gap_1()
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
                            .w(px(236.0))
                            .px_2()
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .bg(c.editor_bg.gpui())
                            .border_1()
                            .border_color(c.border.gpui())
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                            .child(self.overlays.image_folder_input.clone()),
                    ),
            )
            .child(
                div()
                    .text_color(c.text_muted.gpui())
                    .child("支持相对路径与 ${filename}.assets 模板（留空默认 ./assets）"),
            )
    }

    /// 偏好设置：图床上传配置区块（PicGo / PicList HTTP Server 或自定义 CLI 命令）。
    fn pref_image_upload_section(&self, cx: &Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let mode = self.config.image_upload_mode;
        let mode_btn = |id: &'static str, target: ImageUploadMode, label: &'static str| {
            let active = mode == target;
            div()
                .id(id)
                .px_2()
                .py(px(3.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(if active {
                    c.accent.gpui()
                } else {
                    c.border.gpui()
                })
                .bg(if active {
                    c.accent_soft.gpui()
                } else {
                    c.editor_bg.gpui()
                })
                .text_color(if active {
                    c.accent.gpui()
                } else {
                    c.text_secondary.gpui()
                })
                .when(active, |d| d.font_weight(FontWeight::MEDIUM))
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
            .pt_2()
            .mt_1()
            .border_t_1()
            .border_color(c.border_subtle.gpui())
            .flex()
            .flex_col()
            .gap_2()
            .text_xs()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .text_color(c.text_primary.gpui())
                            .child(ui_icon(UiIcon::Cloud, 13.0, c.accent.gpui()))
                            .child("图床上传方式"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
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
                        .gap_1()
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
                                        .w(px(236.0))
                                        .px_2()
                                        .py(px(4.0))
                                        .rounded(px(4.0))
                                        .bg(c.editor_bg.gpui())
                                        .border_1()
                                        .border_color(c.border.gpui())
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_mouse_down(MouseButton::Right, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .child(self.overlays.image_upload_endpoint_input.clone()),
                                ),
                        )
                        .child(
                            div()
                                .text_color(c.text_muted.gpui())
                                .child("默认 http://127.0.0.1:36677/upload（需开启 PicGo / PicList HTTP Server）"),
                        ),
                )
            })
            .when(mode == ImageUploadMode::CustomCommand, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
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
                                        .w(px(236.0))
                                        .px_2()
                                        .py(px(4.0))
                                        .rounded(px(4.0))
                                        .bg(c.editor_bg.gpui())
                                        .border_1()
                                        .border_color(c.border.gpui())
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_mouse_down(MouseButton::Right, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .child(self.overlays.image_upload_command_input.clone()),
                                ),
                        )
                        .child(
                            div()
                                .text_color(c.text_muted.gpui())
                                .child("支持 {path} 占位符（留空则自动追加文件路径），标准输出返回 https:// URL"),
                        ),
                )
            })
            .when(mode != ImageUploadMode::None, |d| {
                d.child(self.pref_toggle(
                    "pref-auto-upload-img",
                    "粘贴 / 拖入图片时自动上传至图床",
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
                                .child("批量替换当前文档内所有本地图片"),
                        )
                        .child(
                            div()
                                .id("pref-upload-all-now")
                                .px_2p5()
                                .py(px(4.0))
                                .rounded(px(4.0))
                                .bg(c.accent.gpui())
                                .text_color(gpui::white())
                                .font_weight(FontWeight::MEDIUM)
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.9))
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.close_modal(Some(w), cx);
                                    this.upload_all_local_images_in_active_tab(cx);
                                }))
                                .child("一键上传本地图片"),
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
                    format!("将把 “{}” 移至废纸篓，后续可在系统中还原。", confirm.name),
                    "移至废纸篓",
                    false,
                )
            } else {
                (
                    "移至回收站",
                    format!("将把 “{}” 移至回收站，后续可在系统中还原。", confirm.name),
                    "移至回收站",
                    false,
                )
            }
        }
        DeleteConfirmMode::PermanentFallback { reason } => (
            "无法移至回收站",
            format!(
                "此位置不支持回收站（{reason}）。是否改为永久删除 “{}”？该操作无法撤销。",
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
