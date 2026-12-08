//! 窗口外框与常驻界面骨架渲染：标题栏、标签栏、空状态页、状态栏与外部冲突横幅。

use crate::actions::{
    ShortcutHint, ToggleFocusMode, ToggleSidebar, ToggleSourceMode, ToggleTypewriterMode,
    shortcut_label,
};
#[cfg(not(target_os = "macos"))]
use crate::app_state::TopMenuKind;
use crate::app_state::{ActivePopover, ZeroViewApp};
use crate::editor_view::MarkdownEditor;
use crate::icons::{UiIcon, sidebar_toggle_icon, ui_icon};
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
        let doc_title = self
            .active_editor()
            .map(|e| {
                let ed = e.read(cx);
                if ed.doc.dirty {
                    format!("{} •", ed.doc.title())
                } else {
                    ed.doc.title()
                }
            })
            .unwrap_or_else(|| "ZeroView".to_string());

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
            .h(px(32.0))
            .flex_shrink_0()
            .bg(c.titlebar_bg.gpui())
            .border_b_1()
            .border_color(c.border_subtle.gpui())
            .flex()
            .flex_row()
            .items_center();

        let title_text = div()
            .id("tb-title")
            .px_2()
            .h_full()
            .min_w_0()
            .max_w(px(320.0))
            .flex()
            .items_center()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(c.text_secondary.gpui())
            .child(div().truncate().child(doc_title));

        // 标题绝对定位到整条标题栏的中线，macOS 上为左侧红黄绿按钮保留对称安全内边距。
        let centered_title = div()
            .absolute()
            .inset_0()
            .when(cfg!(target_os = "macos"), |d| d.px(px(72.0)))
            .flex()
            .items_center()
            .justify_center()
            .child(title_text);

        #[cfg(target_os = "macos")]
        let bar = bar
            .child(centered_title)
            // macOS 使用原生系统顶栏菜单，窗口标题栏仅保留红黄绿灯安全留白与全宽拖拽区。
            .child(div().w(px(72.0)).h_full().flex_shrink_0())
            .child(drag_region("drag"));

        #[cfg(not(target_os = "macos"))]
        let mut bar = {
            let menu_bounds_ref = self.overlays.top_menu_bounds.clone();
            let active_top_menu = match self.overlays.popover {
                Some(ActivePopover::TopMenu(kind)) => Some(kind),
                _ => None,
            };
            let menu_group = div()
                .ml(px(6.0))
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
                        .h(ui_scale::metric(23.0))
                        .rounded(px(4.0))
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
                        .hover(|s| {
                            s.bg(c.border_subtle.gpui())
                                .text_color(c.text_primary.gpui())
                        })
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

            // 标题移出布局后，菜单右侧到标题栏末尾合成一块拖拽区即可。
            bar.child(centered_title)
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
                .hover(|s| s.bg(c.border_subtle.gpui()))
                .cursor_pointer()
                .child(
                    ui_icon(UiIcon::WindowMin, 13.0, c.text_secondary.gpui())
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
                .hover(|s| s.bg(c.border_subtle.gpui()))
                .cursor_pointer()
                .child(
                    ui_icon(
                        if is_max {
                            UiIcon::WindowRestore
                        } else {
                            UiIcon::WindowMax
                        },
                        12.5,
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
                .w(px(46.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(c.danger.gpui()))
                .cursor_pointer()
                .child(
                    ui_icon(UiIcon::Close, 12.5, c.text_secondary.gpui())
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
            .h(ui_scale::metric(28.0))
            .flex_shrink_0()
            .bg(c.sidebar_bg.gpui())
            .border_b_1()
            .border_color(c.border_subtle.gpui())
            .flex()
            .flex_row()
            .items_end()
            .px_2()
            .gap(px(2.0))
            .child(
                // 标签区可横向滚动：宽度不够时先用滚轮（或触控板）横向浏览，
                // 新开的标签由 scroll_to_item 自动滚动到可视位置。
                // 宽度按内容自适应，占满剩余空间时把后面的“新建”按钮顶到行尾。
                div()
                    .id("doc-tab-strip")
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_end()
                    .gap(px(2.0))
                    .overflow_x_scroll()
                    .track_scroll(&self.tab_scroll)
                    .children(tabs_meta.into_iter().map(
                        |(ix, title, dirty, disk_missing, path)| {
                            let is_active = ix == self.active_tab;
                            // 悬停显示完整磁盘路径，若外部已删除或移动则追加警示说明；右键弹出标签页菜单。
                            let path_tip = format_tab_tooltip(path.as_deref(), disk_missing);
                            let path_ctx = path.clone();
                            div()
                                .id(("doc-tab", ix))
                                // 光标悬停在标签上时显示关闭按钮（VS Code 行为）。
                                .group("doc-tab")
                                .h(ui_scale::metric(25.0))
                                // 标签宽度上限避免超长文件名吃掉整条标签栏，
                                // 下限与可收缩内容让标签多时先变窄、再横向滚动。
                                .min_w(px(88.0))
                                .max_w(px(220.0))
                                .pl(ui_scale::metric(10.0))
                                // 右侧只留一点内边距，让关闭按钮贴近标签右缘。
                                .pr(ui_scale::metric(3.0))
                                .rounded_t(px(4.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(ui_scale::metric(4.0))
                                .overflow_hidden()
                                .text_xs()
                                .bg(if is_active {
                                    c.editor_bg.gpui()
                                } else {
                                    gpui::transparent_black()
                                })
                                .when(is_active, |d| {
                                    d.border_t_1()
                                        .border_l_1()
                                        .border_r_1()
                                        .border_color(c.border_subtle.gpui())
                                        .font_weight(FontWeight::MEDIUM)
                                })
                                .text_color(if is_active {
                                    c.text_primary.gpui()
                                } else {
                                    c.text_muted.gpui()
                                })
                                .hover(|s| s.bg(c.editor_bg.gpui()))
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
                                .child(
                                    // 标题：flex_1 + min_w_0 才能让省略号真正生效；
                                    // truncate 额外带上 overflow_hidden，标签收缩时
                                    // 文字会被硬裁剪，不会盖到右侧的关闭按钮上。
                                    div().flex_1().min_w_0().truncate().child(title),
                                )
                                .child(
                                    // 关闭/未保存指示区，借鉴 VS Code：
                                    // 未改动 → 悬停标签显示 X；有改动 → 固定显示圆点，
                                    // 悬停圆点再换成 X。点击都执行关闭。
                                    div()
                                        .id(("tab-close", ix))
                                        .group("tab-indicator")
                                        .relative()
                                        .flex_shrink_0()
                                        .w(ui_scale::metric(16.0))
                                        .h(ui_scale::metric(16.0))
                                        .rounded(px(3.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c.border_subtle.gpui()))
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
                                                    .top_0()
                                                    .left_0()
                                                    .w_full()
                                                    .h_full()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .opacity(0.0)
                                                    .group_hover("tab-indicator", |s| {
                                                        s.opacity(1.0)
                                                    })
                                                    .child(ui_icon(
                                                        UiIcon::Close,
                                                        10.5,
                                                        c.text_muted.gpui(),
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
                                                        10.5,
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
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(c.border_subtle.gpui()))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.new_empty_tab(window, cx);
                    }))
                    .child(ui_icon(UiIcon::Plus, 12.5, c.text_muted.gpui())),
            )
            // 标签不足一行时用空白占位，让“新建”按钮紧跟在最后一个标签之后。
            .child(div().flex_1().min_w_0().h_full())
    }

    /// 空状态：没有任何打开的文档时，主区域居中显示一行提示语。
    /// 颜色、字体均取自当前主题，并带透明度，与背景融为一体。
    pub fn render_empty_state(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let font_size = (self.theme.base_font_size * 1.9).max(26.0);
        div()
            .id("empty-state")
            .size_full()
            .bg(c.editor_bg.gpui())
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            // 整块区域可点击，直接弹出打开文件对话框。
            .on_click(cx.listener(|this, _, window, cx| {
                this.prompt_open_file(window, cx);
            }))
            .child(
                div()
                    .text_color(c.text_muted.gpui_alpha(185))
                    .text_size(px(font_size))
                    .font_family(self.theme.sans_font.clone())
                    .font_weight(FontWeight::LIGHT)
                    .child("打开 Markdown 开始阅读"),
            )
    }

    pub fn render_statusbar(&self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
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
            .h(ui_scale::metric(24.0))
            .flex_shrink_0()
            .bg(c.statusbar_bg.gpui())
            .border_t_1()
            .border_color(c.border_subtle.gpui())
            .px_2()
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
                    .gap_1()
                    .child({
                        let icon_col = if self.sidebar.open {
                            c.accent.gpui()
                        } else {
                            c.text_muted.gpui()
                        };
                        let sb_key = shortcut_label(ShortcutHint::ToggleSidebar);
                        self.status_pill(
                            "sb-toggle",
                            if self.sidebar.open {
                                format!("隐藏侧边栏 ({sb_key})")
                            } else {
                                format!("显示侧边栏 ({sb_key})")
                            },
                            sidebar_toggle_icon(self.sidebar.open, icon_col),
                            self.sidebar.open,
                            cx,
                            |this, w, cx| {
                                this.toggle_sidebar(&ToggleSidebar, w, cx);
                            },
                        )
                    })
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
                            ui_icon(UiIcon::SourceCode, 14.0, src_col),
                            is_source,
                            cx,
                            |this, w, cx| {
                                this.toggle_source_mode(&ToggleSourceMode, w, cx);
                            },
                        )
                    })
                    .when(self.config.focus_mode, |d| {
                        d.child(
                            self.status_pill(
                                "focus-ind",
                                format!(
                                    "点击退出专注模式 ({})",
                                    shortcut_label(ShortcutHint::ToggleFocusMode)
                                ),
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .child(ui_icon(UiIcon::Focus, 12.0, c.accent.gpui()))
                                    .child("专注"),
                                true,
                                cx,
                                |this, w, cx| this.toggle_focus_mode(&ToggleFocusMode, w, cx),
                            ),
                        )
                    })
                    .when(self.config.typewriter_mode, |d| {
                        d.child(
                            self.status_pill(
                                "tw-ind",
                                format!(
                                    "点击退出打字机模式 ({})",
                                    shortcut_label(ShortcutHint::ToggleTypewriterMode)
                                ),
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .child(ui_icon(UiIcon::Typewriter, 12.0, c.accent.gpui()))
                                    .child("打字机"),
                                true,
                                cx,
                                |this, w, cx| {
                                    this.toggle_typewriter_mode(&ToggleTypewriterMode, w, cx)
                                },
                            ),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("theme-btn")
                            .px_1p5()
                            .py(px(1.0))
                            .rounded(px(3.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .hover(|s| {
                                s.bg(c.border_subtle.gpui())
                                    .text_color(c.text_primary.gpui())
                            })
                            .cursor_pointer()
                            .tooltip(self.build_tooltip("切换阅读主题"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_popover(ActivePopover::Themes, cx);
                            }))
                            .child(ui_icon(UiIcon::Palette, 12.0, c.text_muted.gpui()))
                            .child(self.theme.name.clone()),
                    )
                    .child(
                        div()
                            .id("word-count-btn")
                            .px_1p5()
                            .py(px(1.0))
                            .rounded(px(3.0))
                            .hover(|s| {
                                s.bg(c.border_subtle.gpui())
                                    .text_color(c.text_primary.gpui())
                            })
                            .cursor_pointer()
                            .tooltip(self.build_tooltip("查看详细字数统计"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_popover(ActivePopover::WordCount, cx);
                            }))
                            .child(format!("{words} 字 · {lines} 行")),
                    ),
            )
    }

    /// 当当前文档存在未处理的外部修改冲突时，在编辑区顶部渲染 36px 警示横幅。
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
        let ed_dismiss = ed.clone();

        Some(
            div()
                .id("conflict-banner")
                .w_full()
                .h(px(36.0))
                .flex_shrink_0()
                .px_3()
                .bg(c.danger.gpui_alpha(26))
                .border_b_1()
                .border_color(c.danger.gpui_alpha(96))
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
                        .child(ui_icon(UiIcon::Info, 14.0, c.danger.gpui()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c.text_primary.gpui())
                                .child("文件已在磁盘被外部修改，当前标签页存在未保存变更。"),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .id("conflict-reload")
                                .px(px(9.0))
                                .py(px(3.5))
                                .rounded(px(5.0))
                                .border_1()
                                .border_color(c.danger.gpui_alpha(120))
                                .bg(c.popup_bg.gpui())
                                .text_xs()
                                .text_color(c.danger.gpui())
                                .hover(|s| s.bg(c.danger.gpui_alpha(32)))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.force_reload_tab(doc_id, cx);
                                }))
                                .child("从磁盘重载（放弃本地）"),
                        )
                        .child(
                            div()
                                .id("conflict-overwrite")
                                .px(px(9.0))
                                .py(px(3.5))
                                .rounded(px(5.0))
                                .bg(c.accent.gpui())
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(gpui::white())
                                .hover(|s| s.opacity(0.9))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.save_tab_by_doc_id(doc_id, window, cx);
                                    this.focus_active_editor(window, cx);
                                }))
                                .child("以本地覆盖保存"),
                        )
                        .child(
                            div()
                                .id("conflict-dismiss")
                                .px(px(8.0))
                                .py(px(3.5))
                                .rounded(px(5.0))
                                .text_xs()
                                .text_color(c.text_secondary.gpui())
                                .hover(|s| {
                                    s.bg(c.border_subtle.gpui())
                                        .text_color(c.text_primary.gpui())
                                })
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
        div()
            .id(id)
            .h(ui_scale::metric(18.0))
            .px_1p5()
            .rounded(px(3.0))
            .flex()
            .items_center()
            .justify_center()
            .when(active, |d| {
                d.bg(c.accent_soft.gpui()).text_color(c.accent.gpui())
            })
            .hover(|s| {
                s.bg(c.border_subtle.gpui())
                    .text_color(c.text_primary.gpui())
            })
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
