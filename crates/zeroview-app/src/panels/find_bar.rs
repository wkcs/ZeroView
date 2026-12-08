//! 编辑器内查找与替换浮层渲染。

use crate::actions::{ShortcutHint, shortcut_label};
use crate::app_state::{PendingFocusTarget, ZeroViewApp};
use crate::icons::{UiIcon, ui_icon};
use crate::theme_ext::RgbaExt;
use gpui::{
    Context, Div, InteractiveElement, IntoElement, MouseButton, Stateful, Window, div, prelude::*,
    px,
};

/// 查找条在编辑区相对定位容器内的顶部与右侧内边距（容器已位于标题栏、标签栏与冲突横幅之下）。
pub(super) const FIND_BAR_TOP_INSET_PX: f32 = 8.0;
pub(super) const FIND_BAR_RIGHT_INSET_PX: f32 = 24.0;

impl ZeroViewApp {
    pub fn render_find_bar(&self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let has_error = self.find.error.is_some();
        let match_label = if self.find.matches.is_empty() {
            if self.find.find_input.read(cx).text().is_empty() {
                "0 / 0".to_string()
            } else {
                "0".to_string()
            }
        } else {
            format!(
                "{}/{}",
                self.find.current_idx.map(|i| i + 1).unwrap_or(0),
                self.find.matches.len()
            )
        };
        let rep_toggle_tip = if self.find.show_replace_row {
            "收起替换行".to_string()
        } else {
            format!("展开替换行 ({})", shortcut_label(ShortcutHint::Replace))
        };

        div()
            .id("find-bar")
            .occlude()
            .absolute()
            .top(px(FIND_BAR_TOP_INSET_PX))
            .right(px(FIND_BAR_RIGHT_INSET_PX))
            .w(px(420.0))
            .p_2()
            .rounded(px(6.0))
            .bg(c.popup_bg.gpui())
            .border_1()
            .border_color(c.border.gpui())
            .shadow_md()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id("f-rep-toggle")
                            .w(px(20.0))
                            .h(px(24.0))
                            .flex_shrink_0()
                            .rounded(px(4.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(c.accent_soft.gpui()))
                            .cursor_pointer()
                            .tooltip(self.build_tooltip(rep_toggle_tip))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.find.show_replace_row = !this.find.show_replace_row;
                                cx.notify();
                            }))
                            .child(ui_icon(
                                if self.find.show_replace_row {
                                    UiIcon::ChevronDown
                                } else {
                                    UiIcon::ChevronRight
                                },
                                12.0,
                                c.text_secondary.gpui(),
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .px_2()
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .bg(c.editor_bg.gpui())
                            .border_1()
                            .border_color(if has_error {
                                c.danger.gpui()
                            } else {
                                c.border.gpui()
                            })
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .child(ui_icon(UiIcon::Search, 12.5, c.text_muted.gpui()))
                            .child(div().flex_1().min_w_0().child(self.find.find_input.clone())),
                    )
                    .child(
                        self.flag_btn("f-case", "Aa", self.find.options.case_sensitive, cx, |o| {
                            o.case_sensitive = !o.case_sensitive;
                        })
                        .tooltip(self.build_tooltip("区分大小写")),
                    )
                    .child(
                        self.flag_btn("f-word", "\\b", self.find.options.whole_word, cx, |o| {
                            o.whole_word = !o.whole_word;
                        })
                        .tooltip(self.build_tooltip("全词匹配")),
                    )
                    .child(
                        self.flag_btn("f-regex", ".*", self.find.options.use_regex, cx, |o| {
                            o.use_regex = !o.use_regex;
                        })
                        .tooltip(self.build_tooltip("使用正则表达式")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(c.text_muted.gpui())
                            .px_1()
                            .child(match_label),
                    )
                    .child(
                        self.icon_btn("f-prev", UiIcon::ArrowUp, 12.5, cx, |this, cx| {
                            this.find_prev(cx);
                        })
                        .tooltip(self.build_tooltip(format!(
                            "上一个匹配 ({})",
                            shortcut_label(ShortcutHint::FindPrev)
                        ))),
                    )
                    .child(
                        self.icon_btn("f-next", UiIcon::ArrowDown, 12.5, cx, |this, cx| {
                            this.find_next(cx);
                        })
                        .tooltip(self.build_tooltip(format!(
                            "下一个匹配 ({})",
                            shortcut_label(ShortcutHint::FindNext)
                        ))),
                    )
                    .child(
                        self.icon_btn("f-close", UiIcon::Close, 11.5, cx, |this, cx| {
                            this.find.close();
                            this.request_focus(PendingFocusTarget::Editor);
                            this.clear_find_highlights(cx);
                        })
                        .tooltip(self.build_tooltip("关闭查找栏 (Esc)")),
                    ),
            )
            .when_some(self.find.error.as_ref(), |d, err| {
                d.child(
                    div()
                        .w_full()
                        .pl(px(24.0))
                        .pr_1()
                        .truncate()
                        .text_xs()
                        .text_color(c.danger.gpui())
                        .child(err.clone()),
                )
            })
            .when(self.find.show_replace_row, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(div().w(px(20.0)).flex_shrink_0())
                        .child(
                            div()
                                .flex_1()
                                .px_2()
                                .py(px(3.0))
                                .rounded(px(4.0))
                                .bg(c.editor_bg.gpui())
                                .border_1()
                                .border_color(c.border.gpui())
                                .child(self.find.replace_input.clone()),
                        )
                        .child(
                            self.small_btn("f-rep1", "替换", cx, |this, cx| {
                                this.replace_one(cx);
                            })
                            .tooltip(self.build_tooltip("替换当前匹配 (Enter)")),
                        )
                        .child(
                            self.small_btn("f-repall", "全部", cx, |this, cx| {
                                this.replace_all(cx);
                            })
                            .tooltip(self.build_tooltip("替换全部匹配")),
                        ),
                )
            })
    }

    fn small_btn(
        &self,
        id: &'static str,
        label: &'static str,
        cx: &Context<Self>,
        handler: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let c = &self.theme.colors;
        div()
            .id(id)
            .px_2()
            .py(px(3.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(c.border.gpui())
            .text_xs()
            .text_color(c.text_primary.gpui())
            .hover(|s| s.bg(c.accent_soft.gpui()))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| handler(this, cx)))
            .child(label)
    }

    fn flag_btn(
        &self,
        id: &'static str,
        label: &'static str,
        active: bool,
        cx: &Context<Self>,
        mutate: impl Fn(&mut zeroview_core::FindOptions) + 'static,
    ) -> Stateful<Div> {
        let c = &self.theme.colors;
        div()
            .id(id)
            .px_2()
            .py(px(3.0))
            .rounded(px(4.0))
            .text_xs()
            .bg(if active {
                c.accent_soft.gpui()
            } else {
                c.editor_bg.gpui()
            })
            .text_color(if active {
                c.accent.gpui()
            } else {
                c.text_muted.gpui()
            })
            .border_1()
            .border_color(if active {
                c.accent.gpui()
            } else {
                c.border.gpui()
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                mutate(&mut this.find.options);
                this.refresh_find(cx);
            }))
            .child(label)
    }
}
