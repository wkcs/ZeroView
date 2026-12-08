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

use crate::actions::{ShortcutHint, ToggleSidebar, shortcut_label};
use crate::app_state::ZeroViewApp;
use crate::icons::{UiIcon, sidebar_collapse_icon, ui_icon};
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

        // 三等分顶栏页签：文件 / 大纲 / 搜索 + 右侧收起按钮
        let header = div()
            .w_full()
            .h(ui_scale::metric(36.0))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .border_b_1()
            .border_color(c.border_subtle.gpui())
            .child(
                div()
                    .id("sb-tab-files")
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(if files_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .when(files_active, |d| {
                        d.border_b_2().border_color(c.text_primary.gpui())
                    })
                    .text_color(files_fg)
                    .child(ui_icon(UiIcon::Folder, 12.5, files_fg))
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
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(if outline_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .when(outline_active, |d| {
                        d.border_b_2().border_color(c.text_primary.gpui())
                    })
                    .text_color(outline_fg)
                    .child(ui_icon(UiIcon::Outline, 12.5, outline_fg))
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
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(if search_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .when(search_active, |d| {
                        d.border_b_2().border_color(c.text_primary.gpui())
                    })
                    .text_color(search_fg)
                    .child(ui_icon(UiIcon::Search, 12.5, search_fg))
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
            )
            .child(
                div()
                    .id("sb-collapse")
                    .w(px(28.0))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(c.text_muted.gpui())
                    .hover(|s| {
                        s.bg(c.border_subtle.gpui())
                            .text_color(c.text_primary.gpui())
                    })
                    .tooltip(self.build_tooltip(format!(
                        "收起侧边栏 ({})",
                        shortcut_label(ShortcutHint::ToggleSidebar)
                    )))
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.toggle_sidebar(&ToggleSidebar, w, cx);
                    }))
                    .child(sidebar_collapse_icon(c.text_secondary.gpui())),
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
        icon: UiIcon,
        cx: &Context<Self>,
        handler: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let c = &self.theme.colors;
        div()
            .id(id)
            .w(ui_scale::metric(22.0))
            .h(ui_scale::metric(22.0))
            .flex_shrink_0()
            .rounded(px(4.0))
            .border_1()
            .border_color(c.border.gpui())
            .bg(c.editor_bg.gpui())
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(c.border_subtle.gpui()))
            .tooltip(self.build_tooltip(tip))
            .on_click(cx.listener(move |this, _, _, cx| handler(this, cx)))
            .child(ui_icon(icon, 11.5, c.text_secondary.gpui()))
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
        div()
            .id(id)
            .px_1p5()
            .py(px(2.0))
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
