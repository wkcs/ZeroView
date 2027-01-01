//! 窗口外框与常驻界面骨架渲染：标题栏、书签式标签栏、书桌式空状态页、状态栏与外部冲突横幅。

use crate::actions::{
    ShortcutHint, ToggleFocusMode, ToggleSidebar, ToggleSourceMode, ToggleTypewriterMode,
    shortcut_label,
};
#[cfg(not(target_os = "macos"))]
use crate::app_state::TopMenuKind;
use crate::app_state::{ActiveModal, ActivePopover, FontPickTarget, ZeroViewApp};
use crate::design_tokens::{
    accent_on_color, chrome, icon, radius, render_keycaps, surface_hover, text_size,
};
use crate::editor_view::MarkdownEditor;
use crate::icons::{UiIcon, brand_logo, sidebar_toggle_icon, ui_icon};
use crate::theme_ext::RgbaExt;
use crate::ui_scale;
// 只有 Windows 用系统窗口控制区处理拖动与最小化/最大化/关闭。
#[cfg(target_os = "windows")]
use gpui::WindowControlArea;
use gpui::{
    Context, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    SharedString, Window, div, prelude::*, px,
};
use zeroview_core::ViewMode;

impl ZeroViewApp {
    pub fn render_titlebar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        let (doc_title, is_dirty) = self
            .active_editor()
            .map(|e| {
                let ed = e.read(cx);
                (ed.doc.title(), ed.doc.dirty)
            })
            .unwrap_or_else(|| ("ZeroView".to_string(), false));

        let drag_region = |id: &'static str| {
            let d = div().id(id).flex_1().h_full();
            #[cfg(target_os = "windows")]
            {
                d.window_control_area(WindowControlArea::Drag)
            }
            #[cfg(not(target_os = "windows"))]
            {
                d.on_mouse_down(MouseButton::Left, |ev, window, _| {
                    if ev.click_count >= 2 {
                        window.zoom_window();
                    } else {
                        window.start_window_move();
                    }
                })
            }
        };

        let bar = div()
            .id("titlebar")
            .w_full()
            .h(px(chrome::TITLEBAR_H))
            .flex_shrink_0()
            .bg(c.sidebar_bg.gpui())
            .flex()
            .flex_row()
            .items_center();

        let sb_key = shortcut_label(ShortcutHint::ToggleSidebar);
        let sidebar_title_btn = div()
            .id("sb-titlebar-toggle")
            .w(ui_scale::metric(28.0))
            .h(ui_scale::metric(24.0))
            .rounded(px(radius::CONTROL))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(if self.sidebar.open {
                c.accent_soft.gpui()
            } else {
                gpui::transparent_black()
            })
            .hover(move |s| s.bg(hover_bg))
            .tooltip(self.build_tooltip(if self.sidebar.open {
                format!("收起侧边栏 ({sb_key})")
            } else {
                format!("展开侧边栏 ({sb_key})")
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, w, cx| {
                this.toggle_sidebar(&ToggleSidebar, w, cx);
            }))
            .child(sidebar_toggle_icon(
                self.sidebar.open,
                if self.sidebar.open {
                    c.accent.gpui()
                } else {
                    c.text_secondary.gpui()
                },
            ));

        let title_text = div()
            .id("tb-title")
            .px_2()
            .h_full()
            .min_w_0()
            .max_w(px(360.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(c.text_secondary.gpui())
            .child(div().truncate().child(doc_title))
            .when(is_dirty, |d| {
                d.child(
                    div()
                        .w(px(6.0))
                        .h(px(6.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(c.accent.gpui()),
                )
            });

        // 标题绝对定位到整条标题栏的中线，macOS 上为左侧红黄绿按钮保留对称安全内边距。
        let centered_title = div()
            .absolute()
            .inset_0()
            .when(cfg!(target_os = "macos"), |d| d.px(px(76.0)))
            .flex()
            .items_center()
            .justify_center()
            .child(title_text);

        #[cfg(target_os = "macos")]
        let bar = bar
            .child(centered_title)
            // macOS 使用原生系统顶栏菜单，窗口标题栏保留红黄绿灯安全留白、常驻侧边栏开关与拖拽区。
            .child(div().w(px(76.0)).h_full().flex_shrink_0())
            .child(div().mr_2().child(sidebar_title_btn))
            .child(drag_region("drag"));

        #[cfg(not(target_os = "macos"))]
        let mut bar = {
            let menu_bounds_ref = self.overlays.top_menu_bounds.clone();
            let active_top_menu = match self.overlays.popover {
                Some(ActivePopover::TopMenu(kind)) => Some(kind),
                _ => None,
            };
            let brand_glyph = div()
                .ml(px(10.0))
                .mr(px(6.0))
                .w(px(20.0))
                .h(px(20.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .child(brand_logo(18.0));

            let menu_group = div()
                .h_full()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .min_w_0()
                .overflow_x_hidden()
                .on_children_prepainted(move |bounds, _, _| {
                    *menu_bounds_ref.borrow_mut() = bounds;
                })
                .children(TopMenuKind::ALL.iter().enumerate().map(|(ix, &kind)| {
                    let is_open = active_top_menu == Some(kind);
                    div()
                        .id(("tb-menu", ix))
                        .px_2()
                        .h(ui_scale::metric(24.0))
                        .rounded(px(radius::CONTROL))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .cursor_pointer()
                        .bg(if is_open {
                            c.accent_soft.gpui()
                        } else {
                            gpui::transparent_black()
                        })
                        .text_color(if is_open {
                            c.accent.gpui()
                        } else {
                            c.text_secondary.gpui()
                        })
                        .when(is_open, |d| d.font_weight(FontWeight::MEDIUM))
                        .hover(move |s| s.bg(hover_bg).text_color(c.text_primary.gpui()))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_popover(ActivePopover::TopMenu(kind), cx);
                        }))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered
                                && matches!(
                                    this.overlays.popover,
                                    Some(ActivePopover::TopMenu(cur)) if cur != kind
                                )
                            {
                                this.set_active_popover(Some(ActivePopover::TopMenu(kind)), cx);
                                cx.notify();
                            }
                        }))
                        .child(kind.label())
                }));

            bar.child(centered_title)
                .child(brand_glyph)
                .child(menu_group)
                .child(drag_region("drag"))
        };

        #[cfg(not(target_os = "macos"))]
        {
            let is_max = window.is_maximized();
            let min_btn = div()
                .id("win-min")
                .group("w-min")
                .w(px(44.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .hover(move |s| s.bg(hover_bg))
                .cursor_pointer()
                .child(
                    ui_icon(UiIcon::WindowMin, icon::SM, c.text_secondary.gpui())
                        .group_hover("w-min", |s| s.text_color(c.text_primary.gpui())),
                );
            #[cfg(target_os = "windows")]
            let min_btn = min_btn.window_control_area(WindowControlArea::Min);
            #[cfg(not(target_os = "windows"))]
            let min_btn = min_btn.on_click(|_, window, _| window.minimize_window());

            let max_btn = div()
                .id("win-max")
                .group("w-max")
                .w(px(44.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .hover(move |s| s.bg(hover_bg))
                .cursor_pointer()
                .child(
                    ui_icon(
                        if is_max {
                            UiIcon::WindowRestore
                        } else {
                            UiIcon::WindowMax
                        },
                        icon::SM,
                        c.text_secondary.gpui(),
                    )
                    .group_hover("w-max", |s| s.text_color(c.text_primary.gpui())),
                );
            #[cfg(target_os = "windows")]
            let max_btn = max_btn.window_control_area(WindowControlArea::Max);
            #[cfg(not(target_os = "windows"))]
            let max_btn = max_btn.on_click(|_, window, _| window.zoom_window());

            let close_btn = div()
                .id("win-close")
                .group("w-cls")
                .w(px(44.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(c.danger.gpui()))
                .cursor_pointer()
                .child(
                    ui_icon(UiIcon::Close, icon::SM, c.text_secondary.gpui())
                        .group_hover("w-cls", |s| s.text_color(gpui::white())),
                );
            #[cfg(target_os = "windows")]
            let close_btn = close_btn.window_control_area(WindowControlArea::Close);
            #[cfg(not(target_os = "windows"))]
            let close_btn = close_btn.on_click(cx.listener(|this, _, window, cx| {
                if this.should_allow_window_close(cx) {
                    window.remove_window();
                }
            }));

            bar = bar.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .h_full()
                    .child(div().mr(px(4.0)).child(sidebar_title_btn))
                    .child(min_btn)
                    .child(max_btn)
                    .child(close_btn),
            );
        }

        #[cfg(target_os = "macos")]
        let _ = window;

        bar
    }

    pub fn render_tabbar(&self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        let tabs_meta: Vec<(usize, String, bool, bool, Option<std::path::PathBuf>)> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(ix, ed_handle)| {
                let ed = ed_handle.read(cx);
                (
                    ix,
                    ed.doc.title(),
                    ed.doc.dirty,
                    ed.doc.disk_missing,
                    ed.doc.path.clone(),
                )
            })
            .collect();

        // 标签过多时让滚动条自动把当前标签带回可视范围，
        // 只在活动标签变化时触发，避免顶掉用户手动的横向滚动。
        if self.tab_scroll_revealed.get() != Some(self.active_tab) {
            self.tab_scroll_revealed.set(Some(self.active_tab));
            self.tab_scroll.scroll_to_item(self.active_tab);
        }

        div()
            .w_full()
            .h(ui_scale::metric(36.0))
            .flex_shrink_0()
            .rounded_t(px(9.0))
            .bg(c.sidebar_bg.gpui().opacity(0.45))
            .border_b_1()
            .border_color(c.border_subtle.gpui())
            .px_2()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .id("doc-tab-strip")
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .overflow_x_scroll()
                    .track_scroll(&self.tab_scroll)
                    .children(tabs_meta.into_iter().map(
                        |(ix, title, dirty, disk_missing, path)| {
                            let is_active = ix == self.active_tab;
                            let path_tip = format_tab_tooltip(path.as_deref(), disk_missing);
                            let path_ctx = path.clone();
                            div()
                                .id(("doc-tab", ix))
                                .group("doc-tab")
                                .relative()
                                .h(ui_scale::metric(26.0))
                                .min_w(px(96.0))
                                .max_w(px(220.0))
                                .pl(ui_scale::metric(10.0))
                                .pr(ui_scale::metric(4.0))
                                .rounded(px(radius::CONTROL))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(ui_scale::metric(6.0))
                                .overflow_hidden()
                                .text_xs()
                                .bg(if is_active {
                                    c.editor_bg.gpui()
                                } else {
                                    gpui::transparent_black()
                                })
                                .border_1()
                                .border_color(if is_active {
                                    c.border.gpui()
                                } else {
                                    gpui::transparent_black()
                                })
                                .when(is_active, |d| d.font_weight(FontWeight::MEDIUM))
                                .text_color(if is_active {
                                    c.text_primary.gpui()
                                } else {
                                    c.text_muted.gpui()
                                })
                                .when(!is_active, |d| {
                                    d.hover(move |s| {
                                        s.bg(hover_bg).text_color(c.text_secondary.gpui())
                                    })
                                })
                                .cursor_pointer()
                                .tooltip(self.build_tooltip(path_tip))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        match path_ctx.clone() {
                                            Some(p) => {
                                                this.open_tab_context_menu(ix, p, ev.position, cx)
                                            }
                                            None => {
                                                this.notify_toast("未保存的文档没有磁盘路径", cx)
                                            }
                                        }
                                    }),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.switch_tab(ix, window, cx);
                                }))
                                // 激活标签左侧柔和圆角指示条
                                .when(is_active, |d| {
                                    d.child(
                                        div()
                                            .w(px(3.0))
                                            .h(px(12.0))
                                            .flex_shrink_0()
                                            .rounded_full()
                                            .bg(c.accent.gpui()),
                                    )
                                })
                                .child(div().flex_1().min_w_0().truncate().child(title))
                                .child(
                                    div()
                                        .id(("tab-close", ix))
                                        .group("tab-indicator")
                                        .relative()
                                        .flex_shrink_0()
                                        .w(ui_scale::metric(20.0))
                                        .h(ui_scale::metric(20.0))
                                        .rounded(px(radius::KEYCAP))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.close_tab(ix, window, cx);
                                        }))
                                        .when(dirty, |d| {
                                            d.child(
                                                div()
                                                    .w(px(6.0))
                                                    .h(px(6.0))
                                                    .rounded_full()
                                                    .bg(if disk_missing {
                                                        c.danger.gpui()
                                                    } else {
                                                        c.accent.gpui()
                                                    })
                                                    .group_hover("tab-indicator", |s| {
                                                        s.opacity(0.0)
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .absolute()
                                                    .inset_0()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .opacity(0.0)
                                                    .group_hover("tab-indicator", |s| {
                                                        s.opacity(1.0)
                                                    })
                                                    .child(ui_icon(
                                                        UiIcon::Close,
                                                        icon::SM,
                                                        c.text_secondary.gpui(),
                                                    )),
                                            )
                                        })
                                        .when(!dirty, |d| {
                                            d.child(
                                                div()
                                                    .opacity(0.0)
                                                    .group_hover("doc-tab", |s| s.opacity(1.0))
                                                    .child(ui_icon(
                                                        UiIcon::Close,
                                                        icon::SM,
                                                        c.text_muted.gpui(),
                                                    )),
                                            )
                                        }),
                                )
                        },
                    )),
            )
            .child(
                div()
                    .id("tab-new")
                    .flex_shrink_0()
                    .w(ui_scale::metric(24.0))
                    .h(ui_scale::metric(24.0))
                    .rounded(px(radius::CONTROL))
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(move |s| s.bg(hover_bg))
                    .cursor_pointer()
                    .tooltip(self.build_tooltip(format!(
                        "新建标签页 ({})",
                        shortcut_label(ShortcutHint::NewTab)
                    )))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.new_empty_tab(window, cx);
                    }))
                    .child(ui_icon(UiIcon::Plus, icon::MD, c.text_muted.gpui())),
            )
            .child(div().flex_1().min_w_0().h_full())
    }

    /// 书桌式空状态页：沉静纸面上的启程入口，提供品牌徽标、主次动作、键帽快捷提示与最近文档快开。
    pub fn render_empty_state(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        let on_accent = accent_on_color(c.accent);
        let mono_font = self.current_font_family(FontPickTarget::Code);
        let recent_files: Vec<std::path::PathBuf> =
            self.config.recent_files.iter().take(5).cloned().collect();

        let shortcut_hint = |label: &'static str, hint: ShortcutHint| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(div().text_xs().text_color(c.text_muted.gpui()).child(label))
                .child(render_keycaps(
                    shortcut_label(hint),
                    &self.theme,
                    &mono_font,
                ))
        };

        // 欢迎页内容列：采用弹性上下留白实现视觉居中且小窗口下永不裁切顶部。
        let content_col = div()
            .w_full()
            .max_w(px(480.0))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(24.0))
            // 原版品牌徽标与克制标题
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.0))
                    .child(brand_logo(56.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(text_size::DISPLAY))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c.text_primary.gpui())
                                    .child("ZeroView"),
                            )
                            .child(
                                div()
                                    .text_size(px(text_size::SM))
                                    .text_color(c.text_muted.gpui())
                                    .child("Markdown 阅读与编辑"),
                            ),
                    ),
            )
            // 主操作与次操作并列
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .id("empty-open-file")
                            .h(px(36.0))
                            .px(px(16.0))
                            .rounded(px(radius::BUTTON))
                            .bg(c.accent.gpui())
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(px(text_size::SM))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(on_accent)
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.92))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.prompt_open_file(window, cx);
                            }))
                            .child(ui_icon(UiIcon::FileOpen, icon::MD, on_accent))
                            .child("打开文件"),
                    )
                    .child(
                        div()
                            .id("empty-open-folder")
                            .h(px(36.0))
                            .px(px(16.0))
                            .rounded(px(radius::BUTTON))
                            .bg(c.popup_bg.gpui())
                            .border_1()
                            .border_color(c.border.gpui())
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(px(text_size::SM))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c.text_primary.gpui())
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.prompt_open_folder(window, cx);
                            }))
                            .child(ui_icon(
                                UiIcon::FolderOpen,
                                icon::MD,
                                c.text_secondary.gpui(),
                            ))
                            .child("打开文件夹"),
                    ),
            )
            // 快捷键键帽提示条
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_center()
                    .gap(px(16.0))
                    .child(
                        div()
                            .id("empty-new-doc")
                            .px(px(6.0))
                            .py(px(4.0))
                            .rounded(px(radius::CONTROL))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.new_empty_tab(window, cx);
                            }))
                            .child(shortcut_hint("新建文档", ShortcutHint::NewTab)),
                    )
                    .child(
                        div()
                            .id("empty-quick-open")
                            .px(px(6.0))
                            .py(px(4.0))
                            .rounded(px(radius::CONTROL))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_quick_open(window, cx);
                            }))
                            .child(shortcut_hint("快速打开", ShortcutHint::QuickOpen)),
                    )
                    .child(
                        div()
                            .id("empty-prefs")
                            .px(px(6.0))
                            .py(px(4.0))
                            .rounded(px(radius::CONTROL))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_modal(
                                    ActiveModal::Preferences { font_picker: None },
                                    cx,
                                );
                            }))
                            .child(shortcut_hint("偏好设置", ShortcutHint::Preferences)),
                    ),
            )
            // 最近打开文档区（仅在存在历史记录时呈现）
            .when(!recent_files.is_empty(), |d| {
                d.child(
                    div()
                        .w_full()
                        .pt(px(16.0))
                        .border_t_1()
                        .border_color(c.border_subtle.gpui())
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .px_2()
                                .pb(px(4.0))
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c.text_muted.gpui())
                                .child("最近打开"),
                        )
                        .children(recent_files.into_iter().enumerate().map(|(ix, path)| {
                            let file_name = path
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("未命名文档")
                                .to_string();
                            let full_dir = path
                                .parent()
                                .map(|p| p.display().to_string())
                                .unwrap_or_default();
                            let short_dir = path
                                .parent()
                                .map(|p| shorten_recent_parent_dir(p, 38))
                                .unwrap_or_default();
                            div()
                                .id(("empty-recent", ix))
                                .w_full()
                                .h(px(32.0))
                                .px_2()
                                .rounded(px(radius::CONTROL))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(12.0))
                                .text_xs()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .tooltip(self.build_tooltip(full_dir))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_path(path.clone(), window, cx);
                                }))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .max_w(px(196.0))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(ui_icon(
                                            UiIcon::FileText,
                                            icon::MD,
                                            c.text_muted.gpui(),
                                        ))
                                        .child(
                                            div()
                                                .truncate()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(c.text_primary.gpui())
                                                .child(file_name),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_right()
                                        .text_color(c.text_muted.gpui())
                                        .child(short_dir),
                                )
                        })),
                )
            });

        div()
            .id("empty-state")
            .flex_1()
            .w_full()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(32.0))
            .flex()
            .flex_col()
            .items_center()
            .child(div().flex_1().min_h(px(28.0)))
            .child(content_col)
            .child(div().flex_1().min_h(px(40.0)))
    }

    pub fn render_statusbar(&self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        let mono_font = self.current_font_family(FontPickTarget::Code);
        let (is_source, words, lines) = self
            .active_editor()
            .map(|e| {
                let ed = e.read(cx);
                (
                    ed.doc.view_mode == ViewMode::Source,
                    ed.doc.stats.words,
                    ed.doc.stats.lines,
                )
            })
            .unwrap_or((false, 0, 0));

        div()
            .w_full()
            .h(ui_scale::metric(chrome::STATUSBAR_H))
            .flex_shrink_0()
            .bg(c.sidebar_bg.gpui())
            .px_3()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .text_xs()
            .text_color(c.text_muted.gpui())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child({
                        let src_col = if is_source {
                            c.accent.gpui()
                        } else {
                            c.text_muted.gpui()
                        };
                        let src_key = shortcut_label(ShortcutHint::ToggleSourceMode);
                        self.status_pill(
                            "src-toggle",
                            if is_source {
                                format!("切换为实时预览模式 ({src_key})")
                            } else {
                                format!("切换为源代码模式 ({src_key})")
                            },
                            ui_icon(UiIcon::SourceCode, icon::MD, src_col),
                            is_source,
                            cx,
                            |this, w, cx| {
                                this.toggle_source_mode(&ToggleSourceMode, w, cx);
                            },
                        )
                    })
                    .when(self.config.focus_mode, |d| {
                        d.child(self.status_pill(
                            "focus-ind",
                            format!(
                                "退出专注模式 ({})",
                                shortcut_label(ShortcutHint::ToggleFocusMode)
                            ),
                            ui_icon(UiIcon::Focus, icon::MD, c.accent.gpui()),
                            true,
                            cx,
                            |this, w, cx| this.toggle_focus_mode(&ToggleFocusMode, w, cx),
                        ))
                    })
                    .when(self.config.typewriter_mode, |d| {
                        d.child(self.status_pill(
                            "tw-ind",
                            format!(
                                "退出打字机模式 ({})",
                                shortcut_label(ShortcutHint::ToggleTypewriterMode)
                            ),
                            ui_icon(UiIcon::Typewriter, icon::MD, c.accent.gpui()),
                            true,
                            cx,
                            |this, w, cx| {
                                this.toggle_typewriter_mode(&ToggleTypewriterMode, w, cx)
                            },
                        ))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("theme-btn")
                            .h(ui_scale::metric(20.0))
                            .px(px(8.0))
                            .rounded(px(radius::KEYCAP))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .hover(move |s| s.bg(hover_bg).text_color(c.text_primary.gpui()))
                            .cursor_pointer()
                            .tooltip(self.build_tooltip("切换阅读主题"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_popover(ActivePopover::Themes, cx);
                            }))
                            .child(div().w(px(8.0)).h(px(8.0)).rounded_full().bg(c.accent.gpui()))
                            .child(self.theme.name.clone()),
                    )
                    .child(div().w(px(1.0)).h(px(12.0)).bg(c.border_subtle.gpui()))
                    .child(
                        div()
                            .id("word-count-btn")
                            .h(ui_scale::metric(20.0))
                            .px(px(8.0))
                            .rounded(px(radius::KEYCAP))
                            .flex()
                            .items_center()
                            .font_family(mono_font)
                            .hover(move |s| s.bg(hover_bg).text_color(c.text_primary.gpui()))
                            .cursor_pointer()
                            .tooltip(self.build_tooltip("查看详细字数统计"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_popover(ActivePopover::WordCount, cx);
                            }))
                            .child(format!("{words} 字 · {lines} 行")),
                    ),
            )
    }

    /// 当当前文档存在未处理的外部修改冲突时，在编辑区顶部渲染 40px 警示横幅。
    pub fn render_conflict_banner(
        &self,
        ed: &Entity<MarkdownEditor>,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement> {
        let doc = &ed.read(cx).doc;
        if !should_show_conflict_banner(doc) {
            return None;
        }
        let doc_id = doc.id;
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        let on_accent = accent_on_color(c.accent);
        let ed_dismiss = ed.clone();

        Some(
            div()
                .id("conflict-banner")
                .w_full()
                .h(px(chrome::CONFLICT_BANNER_H))
                .flex_shrink_0()
                .px_4()
                .bg(c.danger.gpui_alpha(22))
                .border_b_1()
                .border_color(c.danger.gpui_alpha(84))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(ui_icon(UiIcon::Warning, icon::MD, c.danger.gpui()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c.text_primary.gpui())
                                .child("文件已在磁盘被外部修改，当前标签页存在未保存变更"),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id("conflict-reload")
                                .h(px(24.0))
                                .px(px(10.0))
                                .rounded(px(radius::CONTROL))
                                .border_1()
                                .border_color(c.danger.gpui_alpha(120))
                                .bg(c.popup_bg.gpui())
                                .flex()
                                .items_center()
                                .text_xs()
                                .text_color(c.danger.gpui())
                                .hover(|s| s.bg(c.danger.gpui_alpha(28)))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.force_reload_tab(doc_id, cx);
                                }))
                                .child("从磁盘重载"),
                        )
                        .child(
                            div()
                                .id("conflict-overwrite")
                                .h(px(24.0))
                                .px(px(10.0))
                                .rounded(px(radius::CONTROL))
                                .bg(c.accent.gpui())
                                .flex()
                                .items_center()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(on_accent)
                                .hover(|s| s.opacity(0.92))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.save_tab_by_doc_id(doc_id, window, cx);
                                    this.focus_active_editor(window, cx);
                                }))
                                .child("覆盖保存"),
                        )
                        .child(
                            div()
                                .id("conflict-dismiss")
                                .h(px(24.0))
                                .px(px(8.0))
                                .rounded(px(radius::CONTROL))
                                .flex()
                                .items_center()
                                .text_xs()
                                .text_color(c.text_secondary.gpui())
                                .hover(move |s| s.bg(hover_bg).text_color(c.text_primary.gpui()))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    ed_dismiss.update(cx, |ed, cx| {
                                        ed.doc.conflict_banner_dismissed = true;
                                        cx.notify();
                                    });
                                    this.focus_active_editor(window, cx);
                                    cx.notify();
                                }))
                                .child("暂不处理"),
                        ),
                ),
        )
    }

    fn status_pill(
        &self,
        id: &'static str,
        tooltip: impl Into<SharedString>,
        content: impl IntoElement,
        active: bool,
        cx: &Context<Self>,
        handler: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        div()
            .id(id)
            .h(ui_scale::metric(20.0))
            .px(px(6.0))
            .rounded(px(radius::KEYCAP))
            .flex()
            .items_center()
            .justify_center()
            .when(active, |d| {
                d.bg(c.accent_soft.gpui()).text_color(c.accent.gpui())
            })
            .hover(move |s| s.bg(hover_bg).text_color(c.text_primary.gpui()))
            .cursor_pointer()
            .tooltip(self.build_tooltip(tooltip))
            .on_click(cx.listener(move |this, _, w, cx| handler(this, w, cx)))
            .child(content)
    }
}

/// 判断当前文档是否需要展示顶部外部冲突警示横幅。
pub(super) fn should_show_conflict_banner(doc: &zeroview_core::Document) -> bool {
    doc.external_conflict && !doc.conflict_banner_dismissed
}

/// 生成标签页悬停提示文本：有磁盘路径时显示路径，外部删除或移动后追加警示说明。
pub(super) fn format_tab_tooltip(path: Option<&std::path::Path>, disk_missing: bool) -> String {
    path.map(|p| {
        if disk_missing {
            format!("{}（磁盘文件已删除或移动）", p.display())
        } else {
            p.display().to_string()
        }
    })
    .unwrap_or_else(|| "尚未保存到磁盘".to_string())
}

/// 将过长的父目录路径按中段省略号缩短（如 `F:\…\02-design\design`），避免右对齐文本在左侧被生硬裁切。
pub(super) fn shorten_recent_parent_dir(path: &std::path::Path, max_chars: usize) -> String {
    let raw = path.display().to_string();
    let chars: Vec<char> = raw.chars().collect();
    if chars.len() <= max_chars || max_chars < 10 {
        return raw;
    }
    let sep = if raw.contains('\\') { '\\' } else { '/' };
    let parts: Vec<&str> = raw.split(sep).filter(|s| !s.is_empty()).collect();
    if parts.len() <= 2 {
        let keep_tail = max_chars.saturating_sub(1);
        let tail: String = chars[chars.len().saturating_sub(keep_tail)..]
            .iter()
            .collect();
        return format!("…{tail}");
    }
    let prefix = if raw.starts_with('/') {
        format!("/{}", parts[0])
    } else {
        parts[0].to_string()
    };
    let mut tail_parts: Vec<&str> = Vec::new();
    let prefix_len = prefix.chars().count() + 2; // prefix + sep + "…"
    let mut used = prefix_len;
    for part in parts[1..].iter().rev() {
        let need = part.chars().count() + 1;
        if !tail_parts.is_empty() && used + need > max_chars {
            break;
        }
        tail_parts.push(part);
        used += need;
    }
    tail_parts.reverse();
    let candidate = format!("{prefix}{sep}…{sep}{}", tail_parts.join(&sep.to_string()));
    if candidate.chars().count() <= max_chars {
        candidate
    } else {
        let keep_tail = max_chars.saturating_sub(1);
        let tail: String = chars[chars.len().saturating_sub(keep_tail)..]
            .iter()
            .collect();
        format!("…{tail}")
    }
}
