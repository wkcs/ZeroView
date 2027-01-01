//! 应用级面板与浮层模块入口：模块挂载、重导出、公共菜单/按钮基元、顶层浮层模态派发与 Toast 渲染。

mod chrome;
mod context_menus;
mod find_bar;
mod modals;
mod pickers;
#[cfg(not(target_os = "macos"))]
mod top_menu;

pub(crate) use pickers::{
    HEADING_PICKER_ITEMS, build_code_lang_picker_items, build_highlighted_styled_text,
};

use crate::app_state::{ActiveModal, ActivePopover, FontPickTarget, ToastNotice, ZeroViewApp};
use crate::design_tokens::{
    chrome as dt_chrome, icon, popover_shadow, radius, render_menu_shortcut, render_theme_swatch,
    surface_hover,
};
use crate::icons::{UiIcon, ui_icon};
use crate::theme_ext::RgbaExt;
use crate::ui_scale;
use gpui::{
    Action, AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement,
    MouseButton, Stateful, Window, div, prelude::*, px,
};

/// 顶栏与上下文菜单项外观规格。
pub(super) struct MenuEntrySpec {
    pub(super) id: &'static str,
    pub(super) icon: Option<UiIcon>,
    pub(super) label: &'static str,
    pub(super) shortcut: &'static str,
    pub(super) checked: bool,
    pub(super) danger: bool,
}

impl MenuEntrySpec {
    pub(super) fn new(
        id: &'static str,
        icon: Option<UiIcon>,
        label: &'static str,
        shortcut: &'static str,
    ) -> Self {
        Self {
            id,
            icon,
            label,
            shortcut,
            checked: false,
            danger: false,
        }
    }
}

impl ZeroViewApp {
    pub fn render_popovers_and_modals(
        &self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let popover = self.overlays.popover.clone();
        #[cfg(not(target_os = "macos"))]
        let is_top_menu = matches!(popover, Some(ActivePopover::TopMenu(_)));
        #[cfg(target_os = "macos")]
        let is_top_menu = false;

        div()
            .absolute()
            .inset_0()
            .when(popover.is_some(), |d| {
                d.child(
                    div()
                        .id("popover-backdrop")
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .top(if is_top_menu {
                            px(dt_chrome::TITLEBAR_H)
                        } else {
                            px(0.0)
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, w, cx| {
                                this.dismiss_active_popover(cx);
                                this.focus_active_editor(w, cx);
                                cx.notify();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, w, cx| {
                                this.dismiss_active_popover(cx);
                                this.focus_active_editor(w, cx);
                                cx.notify();
                            }),
                        ),
                )
            })
            .children(match popover {
                #[cfg(not(target_os = "macos"))]
                Some(ActivePopover::TopMenu(kind)) => Some(self.render_top_menu_popover(kind, cx)),
                Some(ActivePopover::TreeContext {
                    target,
                    is_dir,
                    is_root,
                    position,
                }) => Some(self.render_tree_context_popover(target, is_dir, is_root, position, cx)),
                Some(ActivePopover::TabContext {
                    tab_index,
                    path,
                    position,
                }) => Some(self.render_tab_context_popover(tab_index, path, position, cx)),
                Some(ActivePopover::EditorContext(req)) => {
                    Some(self.render_editor_context_popover(req, cx))
                }
                Some(ActivePopover::CodeLangPicker(req)) => {
                    Some(self.render_code_lang_picker_popover(req, cx))
                }
                Some(ActivePopover::HeadingLevelPicker(req)) => {
                    Some(self.render_heading_level_picker_popover(req, cx))
                }
                Some(ActivePopover::Themes) => Some(self.render_themes_popover(cx)),
                Some(ActivePopover::WordCount) => Some(self.render_word_count_popover(cx)),
                None => None,
            })
            .children(match &self.overlays.core.modal {
                Some(ActiveModal::QuickOpen) => {
                    Some(self.render_quick_open_modal(cx).into_any_element())
                }
                Some(ActiveModal::Preferences { font_picker }) => Some(
                    self.render_preferences_modal(*font_picker, cx)
                        .into_any_element(),
                ),
                Some(ActiveModal::About) => Some(self.render_about_modal(cx).into_any_element()),
                Some(ActiveModal::Shortcuts) => {
                    Some(self.render_shortcuts_modal(cx).into_any_element())
                }
                Some(ActiveModal::DeleteConfirm(confirm)) => Some(
                    self.render_delete_confirm_modal(confirm, cx)
                        .into_any_element(),
                ),
                Some(ActiveModal::CloseConfirm(confirm)) => Some(
                    self.render_close_confirm_modal(confirm, cx)
                        .into_any_element(),
                ),
                Some(ActiveModal::ReloadConfirm(confirm)) => Some(
                    self.render_reload_confirm_modal(confirm, cx)
                        .into_any_element(),
                ),
                None => None,
            })
    }

    fn render_themes_popover(&self, cx: &Context<Self>) -> AnyElement {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        div()
            .id("theme-popover")
            .occlude()
            .absolute()
            .bottom(px(dt_chrome::STATUSBAR_H + 8.0))
            .right(px(96.0))
            .w(px(236.0))
            .max_h(px(400.0))
            .p(px(6.0))
            .rounded(px(radius::POPOVER))
            .bg(c.popup_bg.gpui())
            .border_1()
            .border_color(c.border.gpui())
            .shadow(popover_shadow(&self.theme))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .overflow_y_scroll()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px_2()
                    .py(px(4.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c.text_secondary.gpui())
                    .child(ui_icon(UiIcon::Palette, icon::MD, c.text_muted.gpui()))
                    .child("阅读主题"),
            )
            .children({
                let mut group: Option<bool> = None;
                let mut rows: Vec<AnyElement> = Vec::new();
                for (ix, t) in self.available_themes.iter().enumerate() {
                    if group != Some(t.is_dark) {
                        let is_second = group.is_some();
                        group = Some(t.is_dark);
                        rows.push(
                            div()
                                .px_2()
                                .pt(px(if is_second { 10.0 } else { 4.0 }))
                                .pb(px(4.0))
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c.text_muted.gpui())
                                .child(if t.is_dark { "暗色主题" } else { "亮色主题" })
                                .into_any_element(),
                        );
                    }
                    let is_cur = t.id == self.theme.id;
                    let tid = t.id.clone();
                    rows.push(
                        div()
                            .id(("theme-item", ix))
                            .h(ui_scale::metric(dt_chrome::MENU_ROW_H))
                            .px_2()
                            .rounded(px(radius::CONTROL))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .text_xs()
                            .text_color(if is_cur {
                                c.accent.gpui()
                            } else {
                                c.text_primary.gpui()
                            })
                            .when(is_cur, |d| {
                                d.bg(c.accent_soft.gpui()).font_weight(FontWeight::MEDIUM)
                            })
                            .when(!is_cur, |d| d.hover(move |s| s.bg(hover_bg)))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.apply_theme_by_id(&tid, cx);
                                this.dismiss_active_popover(cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .min_w_0()
                                    .child(render_theme_swatch(t, &self.theme))
                                    .child(div().truncate().child(t.name.clone())),
                            )
                            .when(is_cur, |d| {
                                d.child(ui_icon(UiIcon::Check, icon::SM, c.accent.gpui()))
                            })
                            .into_any_element(),
                    );
                }
                rows
            })
            .into_any_element()
    }

    fn render_word_count_popover(&self, cx: &Context<Self>) -> AnyElement {
        let c = &self.theme.colors;
        let mono_font = self.current_font_family(FontPickTarget::Code);
        let stats = self
            .active_editor()
            .map(|e| e.read(cx).doc.stats)
            .unwrap_or_default();
        div()
            .id("wc-popover")
            .occlude()
            .absolute()
            .bottom(px(dt_chrome::STATUSBAR_H + 8.0))
            .right(px(12.0))
            .w(px(236.0))
            .p_4()
            .rounded(px(radius::POPOVER))
            .bg(c.popup_bg.gpui())
            .border_1()
            .border_color(c.border.gpui())
            .shadow(popover_shadow(&self.theme))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .text_xs()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .pb(px(4.0))
                    .border_b_1()
                    .border_color(c.border_subtle.gpui())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c.text_primary.gpui())
                    .child("文档统计"),
            )
            .child(stat_row(
                "词数",
                stats.words.to_string(),
                &mono_font,
                c.text_muted.gpui(),
                c.text_primary.gpui(),
            ))
            .child(stat_row(
                "字符（含空格）",
                stats.chars_with_spaces.to_string(),
                &mono_font,
                c.text_muted.gpui(),
                c.text_primary.gpui(),
            ))
            .child(stat_row(
                "字符（不含空格）",
                stats.chars_no_spaces.to_string(),
                &mono_font,
                c.text_muted.gpui(),
                c.text_primary.gpui(),
            ))
            .child(stat_row(
                "行数",
                stats.lines.to_string(),
                &mono_font,
                c.text_muted.gpui(),
                c.text_primary.gpui(),
            ))
            .child(stat_row(
                "段落",
                stats.paragraphs.to_string(),
                &mono_font,
                c.text_muted.gpui(),
                c.text_primary.gpui(),
            ))
            .child(
                div()
                    .pt(px(4.0))
                    .border_t_1()
                    .border_color(c.border_subtle.gpui())
                    .child(stat_row(
                        "预计阅读",
                        format!("{} 分钟", stats.reading_minutes),
                        &mono_font,
                        c.text_muted.gpui(),
                        c.accent.gpui(),
                    )),
            )
            .into_any_element()
    }

    pub fn render_toast(&self, notice: &ToastNotice, cx: &Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let dot_col = if notice.is_error {
            c.danger.gpui()
        } else {
            c.accent.gpui()
        };
        let border_col = if notice.is_error {
            c.danger.gpui_alpha(120)
        } else {
            c.border.gpui()
        };
        div()
            .absolute()
            .bottom(px(dt_chrome::STATUSBAR_H + 12.0))
            .left_0()
            .right_0()
            .px_6()
            .flex()
            .justify_center()
            .child(
                div()
                    .id("toast-banner")
                    .max_w(px(680.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(radius::BUTTON))
                    .bg(c.popup_bg.gpui())
                    .border_1()
                    .border_color(border_col)
                    .shadow(popover_shadow(&self.theme))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .text_xs()
                    .text_color(if notice.is_error {
                        c.danger.gpui()
                    } else {
                        c.text_primary.gpui()
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.overlays.toast = None;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w(px(6.0))
                            .h(px(6.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(dot_col),
                    )
                    .child(notice.text.clone()),
            )
    }

    pub(super) fn popup_menu_box(&self, id: &'static str, width: f32) -> Stateful<Div> {
        let c = &self.theme.colors;
        div()
            .id(id)
            .occlude()
            .w(px(width))
            .p(px(6.0))
            .rounded(px(radius::POPOVER))
            .bg(c.popup_bg.gpui())
            .border_1()
            .border_color(c.border.gpui())
            .shadow(popover_shadow(&self.theme))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .text_xs()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
    }

    pub(super) fn menu_sep(&self) -> impl IntoElement {
        div()
            .flex_shrink_0()
            .h(px(1.0))
            .my(px(4.0))
            .mx(px(4.0))
            .bg(self.theme.colors.border_subtle.gpui())
    }

    pub(super) fn editor_menu_entry<A: Action + Clone>(
        &self,
        id: &'static str,
        icon: Option<UiIcon>,
        label: &'static str,
        shortcut: &'static str,
        action: A,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        self.render_menu_entry(
            MenuEntrySpec::new(id, icon, label, shortcut),
            cx,
            move |this, w, cx| {
                this.dispatch_editor_action(action.clone(), w, cx);
            },
        )
    }

    /// 按启用态与勾选态渲染派发至活动编辑器的菜单项；禁用时以灰态展示且不可点击。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn editor_menu_entry_toggleable<A: Action + Clone>(
        &self,
        id: &'static str,
        icon: Option<UiIcon>,
        label: &'static str,
        shortcut: &'static str,
        enabled: bool,
        checked: bool,
        action: A,
        cx: &Context<Self>,
    ) -> AnyElement {
        if enabled {
            self.render_menu_entry(
                MenuEntrySpec {
                    checked,
                    ..MenuEntrySpec::new(id, icon, label, shortcut)
                },
                cx,
                move |this, w, cx| {
                    this.dispatch_editor_action(action.clone(), w, cx);
                },
            )
            .into_any_element()
        } else {
            self.menu_entry_disabled(id, icon, label, shortcut)
                .into_any_element()
        }
    }

    /// 渲染禁用态菜单项（灰色不可点击、无悬停高亮），供无选区剪贴板项及受限表格操作复用。
    pub(super) fn menu_entry_disabled(
        &self,
        id: &'static str,
        ic: Option<UiIcon>,
        label: &'static str,
        shortcut: &'static str,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let disabled_col = c.text_muted.gpui().opacity(0.50);
        let mono_font = self.current_font_family(FontPickTarget::Code);
        div()
            .id(id)
            .flex_shrink_0()
            .h(ui_scale::metric(dt_chrome::MENU_ROW_H))
            .px_2()
            .rounded(px(radius::CONTROL))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .text_color(disabled_col)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(ui_scale::metric(16.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when_some(ic, |d, item| d.child(ui_icon(item, icon::MD, disabled_col))),
                    )
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .when(!shortcut.is_empty(), |d| {
                        d.child(
                            div()
                                .font_family(mono_font)
                                .text_color(disabled_col)
                                .child(shortcut),
                        )
                    }),
            )
    }

    pub(super) fn render_menu_entry(
        &self,
        spec: MenuEntrySpec,
        cx: &Context<Self>,
        handler: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let MenuEntrySpec {
            id,
            icon: ic,
            label,
            shortcut,
            checked,
            danger,
        } = spec;
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        let mono_font = self.current_font_family(FontPickTarget::Code);
        let text_col = if danger {
            c.danger.gpui()
        } else {
            c.text_primary.gpui()
        };
        let icon_col = if danger {
            c.danger.gpui()
        } else {
            c.text_secondary.gpui()
        };
        div()
            .id(id)
            .flex_shrink_0()
            .h(ui_scale::metric(dt_chrome::MENU_ROW_H))
            .px_2()
            .rounded(px(radius::CONTROL))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_3()
            .text_color(text_col)
            .hover(move |s| {
                if danger {
                    s.bg(c.danger.gpui_alpha(20))
                } else {
                    s.bg(hover_bg)
                }
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, w, cx| {
                this.dismiss_active_popover(cx);
                handler(this, w, cx);
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(ui_scale::metric(16.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when_some(ic, |d, item| d.child(ui_icon(item, icon::MD, icon_col))),
                    )
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .when(checked, |d| {
                        d.child(ui_icon(UiIcon::Check, icon::SM, c.accent.gpui()))
                    })
                    .when(!shortcut.is_empty(), |d| {
                        d.child(render_menu_shortcut(shortcut, &self.theme, &mono_font))
                    }),
            )
    }

    pub(super) fn icon_btn(
        &self,
        id: &'static str,
        ic: UiIcon,
        icon_size: f32,
        cx: &Context<Self>,
        handler: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        div()
            .id(id)
            .w(px(28.0))
            .h(px(28.0))
            .rounded(px(radius::CONTROL))
            .flex()
            .items_center()
            .justify_center()
            .hover(move |s| s.bg(hover_bg))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| handler(this, cx)))
            .child(ui_icon(ic, icon_size, c.text_secondary.gpui()))
    }
}

fn stat_row(
    label: &'static str,
    val: String,
    mono_font: &str,
    k_col: Hsla,
    v_col: Hsla,
) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(div().text_color(k_col).child(label))
        .child(
            div()
                .font_family(mono_font.to_string())
                .font_weight(FontWeight::MEDIUM)
                .text_color(v_col)
                .child(val),
        )
}

#[cfg(test)]
mod tests;
