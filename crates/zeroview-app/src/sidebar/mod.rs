//! 侧边栏门面、顶栏页签切换外壳与公共工具按钮。

mod files;
mod outline;
mod search;

pub(crate) use outline::{
    OUTLINE_DRAG_ACTIVATE_DISTANCE, OUTLINE_ROW_BASE_HEIGHT, OutlineDragSlot, OutlineRowHitZone,
    VisibleOutlineRow, advance_outline_shifts, build_outline_drag_slots,
    build_visible_outline_rows, compute_outline_autoscroll_delta, compute_outline_gap_slot,
    fold_dragged_subtree_rows, hit_test_outline_drop_zone,
    update_outline_row_shifts_for_transition, visible_outline_row_for_index,
};

use crate::app_state::ZeroViewApp;
use crate::design_tokens::{icon, radius, surface_hover};
use crate::icons::{UiIcon, ui_icon};
use crate::theme_ext::RgbaExt;
use crate::ui_scale;
use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, Stateful, Window, div,
    prelude::*, px,
};
use zeroview_core::FindOptions;
use zeroview_workspace::SidebarTab;

impl ZeroViewApp {
    pub fn render_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let width = self.sidebar_width_clamped(window);

        let files_active = self.config.sidebar_tab == SidebarTab::Files;
        let files_fg = if files_active {
            c.text_primary.gpui()
        } else {
            c.text_muted.gpui()
        };
        let outline_active = self.config.sidebar_tab == SidebarTab::Outline;
        let outline_fg = if outline_active {
            c.text_primary.gpui()
        } else {
            c.text_muted.gpui()
        };
        let search_active = self.config.sidebar_tab == SidebarTab::Search;
        let search_fg = if search_active {
            c.text_primary.gpui()
        } else {
            c.text_muted.gpui()
        };

        // 顶栏圆角分段页签：文件 / 大纲 / 搜索（满宽对称，收起入口统一归口到顶部标题栏）
        let hover_bg = surface_hover(&self.theme);
        let seg_track_bg = if self.theme.is_dark {
            c.text_primary.gpui().opacity(0.05)
        } else {
            c.text_primary.gpui().opacity(0.045)
        };
        let header = div()
            .w_full()
            .px_1()
            .pb(px(6.0))
            .flex_shrink_0()
            .child(
                div()
                    .w_full()
                    .h(ui_scale::metric(30.0))
                    .p(px(2.0))
                    .rounded(px(radius::BUTTON))
                    .bg(seg_track_bg)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .child(
                        div()
                            .id("sb-tab-files")
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .h_full()
                            .rounded(px(radius::CONTROL))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(5.0))
                            .cursor_pointer()
                            .text_xs()
                            .font_weight(if files_active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(files_fg)
                            .when(files_active, |d| {
                                d.bg(c.editor_bg.gpui())
                                    .border_1()
                                    .border_color(c.border_subtle.gpui())
                            })
                            .when(!files_active, |d| {
                                d.hover(move |s| s.bg(hover_bg).text_color(c.text_primary.gpui()))
                            })
                            .child(ui_icon(
                                UiIcon::Folder,
                                icon::SM,
                                if files_active {
                                    c.accent.gpui()
                                } else {
                                    files_fg
                                },
                            ))
                            .child("文件")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_outline_drag(cx);
                                this.config.sidebar_tab = SidebarTab::Files;
                                this.schedule_config_save(cx);
                                this.sync_watcher_targets(cx);
                                this.request_workspace_refresh_async(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("sb-tab-outline")
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .h_full()
                            .rounded(px(radius::CONTROL))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(5.0))
                            .cursor_pointer()
                            .text_xs()
                            .font_weight(if outline_active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(outline_fg)
                            .when(outline_active, |d| {
                                d.bg(c.editor_bg.gpui())
                                    .border_1()
                                    .border_color(c.border_subtle.gpui())
                            })
                            .when(!outline_active, |d| {
                                d.hover(move |s| s.bg(hover_bg).text_color(c.text_primary.gpui()))
                            })
                            .child(ui_icon(
                                UiIcon::Outline,
                                icon::SM,
                                if outline_active {
                                    c.accent.gpui()
                                } else {
                                    outline_fg
                                },
                            ))
                            .child("大纲")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.config.sidebar_tab = SidebarTab::Outline;
                                this.schedule_config_save(cx);
                                this.sync_watcher_targets(cx);
                                this.scroll_outline_to_active(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("sb-tab-search")
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .h_full()
                            .rounded(px(radius::CONTROL))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(5.0))
                            .cursor_pointer()
                            .text_xs()
                            .font_weight(if search_active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(search_fg)
                            .when(search_active, |d| {
                                d.bg(c.editor_bg.gpui())
                                    .border_1()
                                    .border_color(c.border_subtle.gpui())
                            })
                            .when(!search_active, |d| {
                                d.hover(move |s| s.bg(hover_bg).text_color(c.text_primary.gpui()))
                            })
                            .child(ui_icon(
                                UiIcon::Search,
                                icon::SM,
                                if search_active {
                                    c.accent.gpui()
                                } else {
                                    search_fg
                                },
                            ))
                            .child("搜索")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.cancel_outline_drag(cx);
                                this.config.sidebar_tab = SidebarTab::Search;
                                this.schedule_config_save(cx);
                                this.sync_watcher_targets(cx);
                                this.global_search
                                    .input
                                    .update(cx, |inp, cx| inp.select_all_text(cx));
                                window.focus(&this.global_search.input.read(cx).focus_handle);
                                if !this.global_search.input.read(cx).text().is_empty() {
                                    this.trigger_global_search(true, cx);
                                }
                                cx.notify();
                            })),
                    ),
            );

        let body: AnyElement = match self.config.sidebar_tab {
            SidebarTab::Files => self.render_sidebar_files_tab(cx),
            SidebarTab::Outline => self.render_sidebar_outline_tab(cx),
            SidebarTab::Search => self.render_sidebar_search_tab(cx),
        };

        div()
            .w(px(width))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(c.sidebar_bg.gpui())
            .child(header)
            .child(body)
    }

    pub(super) fn sidebar_toolbar_btn(
        &self,
        id: &'static str,
        tip: &'static str,
        ic: UiIcon,
        cx: &Context<Self>,
        handler: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        div()
            .id(id)
            .w(ui_scale::metric(24.0))
            .h(ui_scale::metric(24.0))
            .flex_shrink_0()
            .rounded(px(radius::CONTROL))
            .border_1()
            .border_color(c.border.gpui())
            .bg(c.editor_bg.gpui())
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .tooltip(self.build_tooltip(tip))
            .on_click(cx.listener(move |this, _, _, cx| handler(this, cx)))
            .child(ui_icon(ic, icon::SM, c.text_secondary.gpui()))
    }

    pub(super) fn sidebar_flag_btn(
        &self,
        id: &'static str,
        label: &'static str,
        tip: &'static str,
        active: bool,
        cx: &Context<Self>,
        mutate: impl Fn(&mut FindOptions) + 'static,
    ) -> Stateful<Div> {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        div()
            .id(id)
            .h(ui_scale::metric(22.0))
            .px(px(6.0))
            .rounded(px(radius::KEYCAP))
            .flex()
            .items_center()
            .justify_center()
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
            .when(!active, |d| {
                d.hover(move |s| s.bg(hover_bg).text_color(c.text_primary.gpui()))
            })
            .cursor_pointer()
            .tooltip(self.build_tooltip(tip))
            .on_click(cx.listener(move |this, _, _, cx| {
                mutate(&mut this.global_search.options);
                this.trigger_global_search(true, cx);
            }))
            .child(label)
    }
}

#[cfg(test)]
mod tests;
