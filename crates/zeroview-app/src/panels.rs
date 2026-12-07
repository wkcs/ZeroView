use crate::actions::*;
#[cfg(not(target_os = "macos"))]
use crate::app_state::TopMenuKind;
use crate::app_state::{
    ActivePopover, CloseConfirm, CloseScope, DeleteConfirm, DeleteConfirmMode, FontPickTarget,
    ReloadConfirm, ZeroViewApp,
};
use crate::editor_view::{
    CodeLangPickerRequest, EditorContextMenuRequest, HeadingLevelPickerRequest, MarkdownEditor,
};
use crate::icons::{UiIcon, sidebar_toggle_icon, ui_icon};
use crate::theme_ext::RgbaExt;
use crate::ui_scale;
#[cfg(not(target_os = "macos"))]
use gpui::point;
use gpui::{
    Action, AnyElement, Context, Div, Entity, Font, FontWeight, Hsla, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, SharedString, Stateful, StyledText, TextRun, Window,
    anchored, deferred, div, prelude::*, px, uniform_list,
};
use std::rc::Rc;
// 只有 Windows 用系统窗口控制区处理拖动与最小化/最大化/关闭。
#[cfg(target_os = "windows")]
use gpui::WindowControlArea;
use zeroview_core::{ViewMode, fuzzy_match_subsequence};
use zeroview_export::POPULAR_CODE_LANGUAGES;
#[cfg(not(target_os = "macos"))]
use zeroview_export::PandocFormat;
use zeroview_workspace::AppConfig;
#[cfg(not(target_os = "macos"))]
use zeroview_workspace::SidebarTab;

/// 顶栏与上下文菜单项外观规格。
struct MenuEntrySpec {
    id: &'static str,
    icon: Option<UiIcon>,
    label: &'static str,
    shortcut: &'static str,
    checked: bool,
    danger: bool,
}

impl MenuEntrySpec {
    fn new(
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
            let menu_bounds_ref = self.top_menu_bounds.clone();
            let active_top_menu = match self.active_popover {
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
                                    this.active_popover,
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
                        let icon_col = if self.sidebar_open {
                            c.accent.gpui()
                        } else {
                            c.text_muted.gpui()
                        };
                        let sb_key = shortcut_label(ShortcutHint::ToggleSidebar);
                        self.status_pill(
                            "sb-toggle",
                            if self.sidebar_open {
                                format!("隐藏侧边栏 ({sb_key})")
                            } else {
                                format!("显示侧边栏 ({sb_key})")
                            },
                            sidebar_toggle_icon(self.sidebar_open, icon_col),
                            self.sidebar_open,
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

    pub fn render_find_bar(&self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let has_error = self.find_error.is_some();
        let match_label = if self.find_matches.is_empty() {
            if self.find_input.read(cx).text().is_empty() {
                "0 / 0".to_string()
            } else {
                "0".to_string()
            }
        } else {
            format!(
                "{}/{}",
                self.current_match_idx.map(|i| i + 1).unwrap_or(0),
                self.find_matches.len()
            )
        };
        let rep_toggle_tip = if self.show_replace_row {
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
                                this.show_replace_row = !this.show_replace_row;
                                cx.notify();
                            }))
                            .child(ui_icon(
                                if self.show_replace_row {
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
                            .child(div().flex_1().min_w_0().child(self.find_input.clone())),
                    )
                    .child(
                        self.flag_btn("f-case", "Aa", self.find_options.case_sensitive, cx, |o| {
                            o.case_sensitive = !o.case_sensitive;
                        })
                        .tooltip(self.build_tooltip("区分大小写")),
                    )
                    .child(
                        self.flag_btn("f-word", "\\b", self.find_options.whole_word, cx, |o| {
                            o.whole_word = !o.whole_word;
                        })
                        .tooltip(self.build_tooltip("全词匹配")),
                    )
                    .child(
                        self.flag_btn("f-regex", ".*", self.find_options.use_regex, cx, |o| {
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
                            this.show_find_bar = false;
                            this.pending_focus_input = None;
                            this.pending_focus_editor = true;
                            this.clear_find_highlights(cx);
                        })
                        .tooltip(self.build_tooltip("关闭查找栏 (Esc)")),
                    ),
            )
            .when_some(self.find_error.as_ref(), |d, err| {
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
            .when(self.show_replace_row, |d| {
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
                                .child(self.replace_input.clone()),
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

    pub fn render_popovers_and_modals(
        &self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let popover = self.active_popover.clone();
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
                        .top(if is_top_menu { px(32.0) } else { px(0.0) })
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
                Some(ActivePopover::Themes) => {
                    Some(
                        div()
                            .id("theme-popover")
                            .occlude()
                            .absolute()
                            .bottom(px(28.0))
                            .right(px(90.0))
                            .w(px(196.0))
                            .max_h(px(360.0))
                            .p_1p5()
                            .rounded(px(6.0))
                            .bg(c.popup_bg.gpui())
                            .border_1()
                            .border_color(c.border.gpui())
                            .shadow_lg()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .overflow_y_scroll()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1p5()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c.text_muted.gpui())
                                    .child(ui_icon(UiIcon::Palette, 12.5, c.text_muted.gpui()))
                                    .child("主题"),
                            )
                            .children({
                                let mut group: Option<bool> = None;
                                let mut rows: Vec<AnyElement> = Vec::new();
                                for (ix, t) in self.available_themes.iter().enumerate() {
                                    if group != Some(t.is_dark) {
                                        group = Some(t.is_dark);
                                        rows.push(
                                            div()
                                                .px_2()
                                                .py(px(2.0))
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(c.text_muted.gpui())
                                                .child(if t.is_dark { "暗色" } else { "亮色" })
                                                .into_any_element(),
                                        );
                                    }
                                    let is_cur = t.id == self.theme.id;
                                    let tid = t.id.clone();
                                    rows.push(
                                        div()
                                            .id(("theme-item", ix))
                                            .px_2()
                                            .py(px(5.0))
                                            .rounded(px(4.0))
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .text_xs()
                                            .text_color(if is_cur {
                                                c.accent.gpui()
                                            } else {
                                                c.text_primary.gpui()
                                            })
                                            .when(is_cur, |d| {
                                                d.bg(c.accent_soft.gpui())
                                                    .font_weight(FontWeight::SEMIBOLD)
                                            })
                                            .hover(|s| s.bg(c.border_subtle.gpui()))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.apply_theme_by_id(&tid, cx);
                                                this.dismiss_active_popover(cx);
                                            }))
                                            .child(t.name.clone())
                                            .when(is_cur, |d| {
                                                d.child(ui_icon(
                                                    UiIcon::Check,
                                                    12.5,
                                                    c.accent.gpui(),
                                                ))
                                            })
                                            .into_any_element(),
                                    );
                                }
                                rows
                            })
                            .into_any_element(),
                    )
                }
                Some(ActivePopover::WordCount) => {
                    let stats = self
                        .active_editor()
                        .map(|e| e.read(cx).doc.stats)
                        .unwrap_or_default();
                    Some(
                        div()
                            .id("wc-popover")
                            .occlude()
                            .absolute()
                            .bottom(px(28.0))
                            .right(px(12.0))
                            .w(px(220.0))
                            .p_3()
                            .rounded(px(6.0))
                            .bg(c.popup_bg.gpui())
                            .border_1()
                            .border_color(c.border.gpui())
                            .shadow_lg()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .text_xs()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .pb_1()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c.text_primary.gpui())
                                    .child("字数统计"),
                            )
                            .child(stat_row(
                                "词数 (Words)",
                                stats.words,
                                c.text_muted.gpui(),
                                c.text_primary.gpui(),
                            ))
                            .child(stat_row(
                                "字符 (含空格)",
                                stats.chars_with_spaces,
                                c.text_muted.gpui(),
                                c.text_primary.gpui(),
                            ))
                            .child(stat_row(
                                "字符 (不含空格)",
                                stats.chars_no_spaces,
                                c.text_muted.gpui(),
                                c.text_primary.gpui(),
                            ))
                            .child(stat_row(
                                "行数",
                                stats.lines,
                                c.text_muted.gpui(),
                                c.text_primary.gpui(),
                            ))
                            .child(stat_row(
                                "段落",
                                stats.paragraphs,
                                c.text_muted.gpui(),
                                c.text_primary.gpui(),
                            ))
                            .child(stat_row(
                                "预计阅读 (分钟)",
                                stats.reading_minutes,
                                c.text_muted.gpui(),
                                c.text_primary.gpui(),
                            ))
                            .into_any_element(),
                    )
                }
                None => None,
            })
            .when(self.show_quick_open, |d| {
                let candidates_len = self.quick_open_candidates.len();
                let indexing_hint = self.quick_open_indexing && candidates_len == 0;
                let empty_hint = !self.quick_open_indexing && candidates_len == 0;
                let row_h = ui_scale::metric(30.0);
                let list_h = ((candidates_len as f32) * f32::from(row_h)).min(300.0);

                d.child(
                    div()
                        .id("quick-open-backdrop")
                        .absolute()
                        .inset_0()
                        // 阻断下层命中：弹窗上的滚轮不应传给后面的编辑器。
                        .occlude()
                        // 冒泡由内向外：弹窗内部列表先滚动，再在这里截断，后面的文档不再跟随。
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                        .bg(gpui::black().opacity(0.22))
                        .flex()
                        .justify_center()
                        .pt(px(72.0))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, w, cx| {
                                this.close_quick_open();
                                this.focus_active_editor(w, cx);
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .w(px(520.0))
                                .max_h(px(396.0))
                                .p_3()
                                .rounded(px(8.0))
                                .bg(c.popup_bg.gpui())
                                .border_1()
                                .border_color(c.border.gpui())
                                .shadow_lg()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    div()
                                        .px_2()
                                        .py_1()
                                        .rounded(px(5.0))
                                        .bg(c.editor_bg.gpui())
                                        .border_1()
                                        .border_color(c.accent.gpui())
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_1p5()
                                        .child(ui_icon(UiIcon::Search, 13.5, c.text_muted.gpui()))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .child(self.quick_open_input.clone()),
                                        ),
                                )
                                .when(indexing_hint, |d| {
                                    d.child(
                                        div()
                                            .px_2()
                                            .py_3()
                                            .text_xs()
                                            .text_color(c.text_muted.gpui())
                                            .child("正在后台索引工作区文件..."),
                                    )
                                })
                                .when(empty_hint, |d| {
                                    d.child(
                                        div()
                                            .px_2()
                                            .py_3()
                                            .text_xs()
                                            .text_color(c.text_muted.gpui())
                                            .child("未找到匹配的文档"),
                                    )
                                })
                                .when(candidates_len > 0, |d| {
                                    d.child(
                                        div().w_full().h(px(list_h)).min_h_0().child(
                                            uniform_list(
                                                "qo-list-scroll",
                                                candidates_len,
                                                cx.processor(
                                                    move |this,
                                                          range: std::ops::Range<usize>,
                                                          window,
                                                          cx| {
                                                        let c = &this.theme.colors;
                                                        let base_font = window.text_style().font();
                                                        let accent = c.accent.gpui();
                                                        let accent_soft = c.accent_soft.gpui();
                                                        let hover_bg =
                                                            c.accent_soft.gpui().opacity(0.45);
                                                        let text_primary = c.text_primary.gpui();
                                                        let text_muted = c.text_muted.gpui();

                                                        let mut items: Vec<AnyElement> =
                                                            Vec::with_capacity(
                                                                range
                                                                    .end
                                                                    .saturating_sub(range.start),
                                                            );
                                                        for ix in range {
                                                            let Some(cand) =
                                                                this.quick_open_candidates.get(ix)
                                                            else {
                                                                continue;
                                                            };
                                                            let selected =
                                                                ix == this.quick_open_selected;
                                                            let cand_path = cand.path.clone();
                                                            let name_el =
                                                                build_highlighted_styled_text(
                                                                    &cand.display_name,
                                                                    &cand.name_highlights,
                                                                    &base_font,
                                                                    text_primary,
                                                                    FontWeight::MEDIUM,
                                                                    accent,
                                                                );
                                                            let has_dir = !cand.rel_dir.is_empty();
                                                            let dir_el = has_dir.then(|| {
                                                                build_highlighted_styled_text(
                                                                    &cand.rel_dir,
                                                                    &cand.dir_highlights,
                                                                    &base_font,
                                                                    text_muted,
                                                                    FontWeight::NORMAL,
                                                                    accent,
                                                                )
                                                            });

                                                            items.push(
                                                                div()
                                                                    .w_full()
                                                                    .h(row_h)
                                                                    .pb(px(2.0))
                                                                    .child(
                                                                        div()
                                                                            .id(("qo-item", ix))
                                                                            .w_full()
                                                                            .h_full()
                                                                            .px_2()
                                                                            .rounded(px(4.0))
                                                                            .border_l_2()
                                                                            .border_color(
                                                                                if selected {
                                                                                    accent
                                                                                } else {
                                                                                    gpui::transparent_black()
                                                                                },
                                                                            )
                                                                            .when(selected, |d| {
                                                                                d.bg(accent_soft)
                                                                            })
                                                                            .when(!selected, |d| {
                                                                                d.hover(move |s| {
                                                                                    s.bg(hover_bg)
                                                                                })
                                                                            })
                                                                            .flex()
                                                                            .flex_row()
                                                                            .items_center()
                                                                            .justify_between()
                                                                            .gap_2()
                                                                            .text_xs()
                                                                            .cursor_pointer()
                                                                            .on_click(cx.listener(
                                                                                move |this,
                                                                                      _,
                                                                                      window,
                                                                                      cx| {
                                                                                    this.close_quick_open();
                                                                                    this.open_path(
                                                                                        cand_path.clone(),
                                                                                        window,
                                                                                        cx,
                                                                                    );
                                                                                },
                                                                            ))
                                                                            .child(
                                                                                div()
                                                                                    .min_w_0()
                                                                                    .when(has_dir, |d| {
                                                                                        d.max_w(px(280.0))
                                                                                    })
                                                                                    .flex()
                                                                                    .flex_row()
                                                                                    .items_center()
                                                                                    .gap_1p5()
                                                                                    .child(ui_icon(
                                                                                        UiIcon::FileText,
                                                                                        13.0,
                                                                                        if selected {
                                                                                            accent
                                                                                        } else {
                                                                                            text_muted
                                                                                        },
                                                                                    ))
                                                                                    .child(
                                                                                        div()
                                                                                            .flex_1()
                                                                                            .min_w_0()
                                                                                            .truncate()
                                                                                            .child(name_el),
                                                                                    ),
                                                                            )
                                                                            .when_some(dir_el, |d, el| {
                                                                                d.child(
                                                                                    div()
                                                                                        .flex_1()
                                                                                        .min_w_0()
                                                                                        .truncate()
                                                                                        .text_right()
                                                                                        .child(el),
                                                                                )
                                                                            }),
                                                                    )
                                                                    .into_any_element(),
                                                            );
                                                        }
                                                        items
                                                    },
                                                ),
                                            )
                                            .w_full()
                                            .h_full()
                                            .track_scroll(self.quick_open_scroll.clone()),
                                        ),
                                    )
                                })
                                .when(self.quick_open_indexing && candidates_len > 0, |d| {
                                    d.child(
                                        div()
                                            .px_2()
                                            .text_xs()
                                            .text_color(c.text_muted.gpui())
                                            .child("正在后台继续索引工作区文件..."),
                                    )
                                }),
                        ),
                )
            })
            .when(self.show_preferences, |d| {
                d.child(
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
                                this.show_preferences = false;
                                this.close_font_picker(cx);
                                this.focus_active_editor(w, cx);
                                cx.notify();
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
                                                .child(ui_icon(
                                                    UiIcon::Settings,
                                                    16.0,
                                                    c.text_primary.gpui(),
                                                ))
                                                .child("偏好设置 (Preferences)"),
                                        )
                                        .child(self.icon_btn(
                                            "prefs-close",
                                            UiIcon::Close,
                                            13.0,
                                            cx,
                                            |this, cx| {
                                                this.show_preferences = false;
                                                this.close_font_picker(cx);
                                                this.pending_focus_editor = true;
                                                cx.notify();
                                            },
                                        )),
                                )
                                .child(self.pref_font_row("正文字体", FontPickTarget::Body, cx))
                                .when(self.font_picker == Some(FontPickTarget::Body), |d| {
                                    d.child(self.render_font_picker(FontPickTarget::Body, cx))
                                })
                                .child(self.pref_font_row("代码字体", FontPickTarget::Code, cx))
                                .when(self.font_picker == Some(FontPickTarget::Code), |d| {
                                    d.child(self.render_font_picker(FontPickTarget::Code, cx))
                                })
                                .child(self.pref_stepper(
                                    "正文字号",
                                    format!("{:.0} px", self.config.font_size),
                                    cx,
                                    |this| {
                                        this.config.font_size =
                                            (this.config.font_size - 1.0).max(12.0);
                                    },
                                    |this| {
                                        this.config.font_size =
                                            (this.config.font_size + 1.0).min(28.0);
                                    },
                                ))
                                .child(self.pref_stepper(
                                    "行高比例",
                                    format!("{:.2}", self.config.line_height),
                                    cx,
                                    |this| {
                                        this.config.line_height =
                                            (this.config.line_height - 0.05).max(1.2);
                                    },
                                    |this| {
                                        this.config.line_height =
                                            (this.config.line_height + 0.05).min(2.2);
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
                                    "pref-copyimg",
                                    "拖入图片时复制到保存目录",
                                    self.config.copy_image_on_drop,
                                    cx,
                                    |this| {
                                        this.config.copy_image_on_drop =
                                            !this.config.copy_image_on_drop
                                    },
                                ))
                                .child(self.pref_image_folder_row(cx))
                                .child(div().text_xs().text_color(c.text_muted.gpui()).child(
                                    format!(
                                        "配置路径: {}",
                                        AppConfig::config_file_path().display()
                                    ),
                                )),
                        ),
                )
            })
            .when(self.show_about, |d| d.child(self.render_about_modal(cx)))
            .when_some(self.pending_delete.as_ref(), |d, confirm| {
                d.child(self.render_delete_confirm_modal(confirm, cx))
            })
            .when_some(self.pending_close.as_ref(), |d, confirm| {
                d.child(self.render_close_confirm_modal(confirm, cx))
            })
            .when_some(self.pending_reload.as_ref(), |d, confirm| {
                d.child(self.render_reload_confirm_modal(confirm, cx))
            })
    }

    pub fn render_toast(
        &self,
        notice: &crate::app_state::ToastNotice,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let border_col = if notice.is_error {
            c.danger.gpui()
        } else {
            c.border.gpui()
        };
        div()
            .absolute()
            .bottom(px(34.0))
            .left_0()
            .right_0()
            .px_6()
            .flex()
            .justify_center()
            .child(
                div()
                    .id("toast-banner")
                    .max_w(px(720.0))
                    .px_3()
                    .py_1p5()
                    .rounded(px(6.0))
                    .bg(c.popup_bg.gpui())
                    .border_1()
                    .border_color(border_col)
                    .shadow_md()
                    .text_xs()
                    .text_color(if notice.is_error {
                        c.danger.gpui()
                    } else {
                        c.text_primary.gpui()
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toast = None;
                        cx.notify();
                    }))
                    .child(notice.text.clone()),
            )
    }

    fn popup_menu_box(&self, id: &'static str, width: f32) -> gpui::Stateful<gpui::Div> {
        let c = &self.theme.colors;
        div()
            .id(id)
            .occlude()
            .w(px(width))
            .p_1p5()
            .rounded(px(6.0))
            .bg(c.popup_bg.gpui())
            .border_1()
            .border_color(c.border.gpui())
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .text_xs()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
    }

    fn menu_sep(&self) -> impl IntoElement {
        div()
            .flex_shrink_0()
            .h(px(1.0))
            .my_1()
            .bg(self.theme.colors.border_subtle.gpui())
    }

    fn editor_menu_entry<A: Action + Clone>(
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
    fn editor_menu_entry_toggleable<A: Action + Clone>(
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
    fn menu_entry_disabled(
        &self,
        id: &'static str,
        icon: Option<UiIcon>,
        label: &'static str,
        shortcut: &'static str,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let disabled_col = c.text_muted.gpui().opacity(0.55);
        div()
            .id(id)
            .flex_shrink_0()
            .px_2p5()
            .py(px(5.0))
            .rounded(px(4.0))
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
                    .gap_2()
                    .child(
                        div()
                            .w(ui_scale::metric(15.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when_some(icon, |d, ic| d.child(ui_icon(ic, 13.5, disabled_col))),
                    )
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1p5()
                    .when(!shortcut.is_empty(), |d| {
                        d.child(div().text_color(disabled_col).child(shortcut))
                    }),
            )
    }

    fn render_menu_entry(
        &self,
        spec: MenuEntrySpec,
        cx: &Context<Self>,
        handler: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let MenuEntrySpec {
            id,
            icon,
            label,
            shortcut,
            checked,
            danger,
        } = spec;
        let c = &self.theme.colors;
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
            .px_2p5()
            .py(px(5.0))
            .rounded(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .text_color(text_col)
            .hover(move |s| {
                if danger {
                    s.bg(c.border_subtle.gpui())
                } else {
                    s.bg(c.accent_soft.gpui())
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
                    .gap_2()
                    .child(
                        div()
                            .w(ui_scale::metric(15.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when_some(icon, |d, ic| d.child(ui_icon(ic, 13.5, icon_col))),
                    )
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1p5()
                    .when(checked, |d| {
                        d.child(ui_icon(UiIcon::Check, 12.0, c.accent.gpui()))
                    })
                    .when(!shortcut.is_empty(), |d| {
                        d.child(div().text_color(c.text_muted.gpui()).child(shortcut))
                    }),
            )
    }

    #[cfg(not(target_os = "macos"))]
    fn render_top_menu_popover(&self, kind: TopMenuKind, cx: &Context<Self>) -> gpui::AnyElement {
        let idx = TopMenuKind::ALL
            .iter()
            .position(|&k| k == kind)
            .unwrap_or(0);
        let anchor_pos = self
            .top_menu_bounds
            .borrow()
            .get(idx)
            .filter(|b| f32::from(b.size.width) > 0.5)
            .map(|b| point(b.left(), b.bottom() + px(3.0)))
            .unwrap_or_else(|| point(px(42.0 + (idx as f32) * 40.0), px(34.0)));

        let has_active_file = self
            .active_editor()
            .is_some_and(|e| e.read(cx).doc.path.is_some());
        let is_source = self
            .active_editor()
            .is_some_and(|e| e.read(cx).doc.view_mode == ViewMode::Source);

        let box_el = match kind {
            TopMenuKind::File => {
                let c = &self.theme.colors;
                let recent = self
                    .config
                    .recent_files
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>();
                self.popup_menu_box("tm-file-box", 248.0)
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new(
                            "tm-new-tab",
                            Some(UiIcon::FilePlus),
                            "新建标签页",
                            shortcut_label(ShortcutHint::NewTab),
                        ),
                        cx,
                        |this, w, cx| {
                            this.new_empty_tab(w, cx);
                        },
                    ))
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new(
                            "tm-new-win",
                            Some(UiIcon::FilePlus),
                            "新建窗口",
                            shortcut_label(ShortcutHint::NewWindow),
                        ),
                        cx,
                        |_, _, cx| {
                            cx.defer(|cx| crate::open_main_window(Vec::new(), cx));
                        },
                    ))
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new(
                            "tm-open-file",
                            Some(UiIcon::FileOpen),
                            "打开文件...",
                            shortcut_label(ShortcutHint::OpenFile),
                        ),
                        cx,
                        |this, w, cx| {
                            this.prompt_open_file(w, cx);
                        },
                    ))
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new(
                            "tm-open-dir",
                            Some(UiIcon::FolderOpen),
                            "打开文件夹...",
                            shortcut_label(ShortcutHint::OpenFolder),
                        ),
                        cx,
                        |this, w, cx| {
                            this.prompt_open_folder(w, cx);
                        },
                    ))
                    .child(self.menu_sep())
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new(
                            "tm-ws-doc",
                            Some(UiIcon::FilePlus),
                            "在文件夹内新建文档...",
                            "",
                        ),
                        cx,
                        |this, w, cx| {
                            if let Some(dir) = this.workspace_create_target_dir(cx) {
                                this.start_create_doc_in_dir(dir, w, cx);
                            } else {
                                this.prompt_open_folder(w, cx);
                                this.notify_toast("请先打开一个文件夹后再新建文档", cx);
                            }
                        },
                    ))
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new(
                            "tm-ws-dir",
                            Some(UiIcon::FolderPlus),
                            "新建文件夹...",
                            "",
                        ),
                        cx,
                        |this, w, cx| {
                            if let Some(dir) = this.workspace_create_target_dir(cx) {
                                this.start_create_folder_in_dir(dir, w, cx);
                            } else {
                                this.prompt_open_folder(w, cx);
                                this.notify_toast("请先打开一个文件夹", cx);
                            }
                        },
                    ))
                    .when(has_active_file, |d| {
                        d.child(self.render_menu_entry(
                            MenuEntrySpec::new(
                                "tm-rename-cur",
                                Some(UiIcon::Edit),
                                "重命名当前文档...",
                                shortcut_label(ShortcutHint::RenameDocument),
                            ),
                            cx,
                            |this, w, cx| {
                                if let Some(path) = this
                                    .active_editor()
                                    .and_then(|e| e.read(cx).doc.path.clone())
                                {
                                    this.start_rename_entry(path, false, w, cx);
                                }
                            },
                        ))
                        .child(self.render_menu_entry(
                            MenuEntrySpec {
                                danger: true,
                                ..MenuEntrySpec::new(
                                    "tm-delete-cur",
                                    Some(UiIcon::Trash),
                                    "移至回收站...",
                                    "",
                                )
                            },
                            cx,
                            |this, _, cx| {
                                if let Some(path) = this
                                    .active_editor()
                                    .and_then(|e| e.read(cx).doc.path.clone())
                                {
                                    this.request_delete_entry(path, false, cx);
                                }
                            },
                        ))
                    })
                    .child(self.menu_sep())
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new(
                            "tm-save",
                            Some(UiIcon::Save),
                            "保存",
                            shortcut_label(ShortcutHint::Save),
                        ),
                        cx,
                        |this, w, cx| {
                            this.save_active(w, cx);
                        },
                    ))
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new(
                            "tm-saveas",
                            Some(UiIcon::Save),
                            "另存为...",
                            shortcut_label(ShortcutHint::SaveAs),
                        ),
                        cx,
                        |this, w, cx| {
                            this.prompt_save_as(w, cx);
                        },
                    ))
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new(
                            "tm-reload",
                            Some(UiIcon::Refresh),
                            "从磁盘重新加载",
                            "",
                        ),
                        cx,
                        |this, w, cx| {
                            this.on_reload_from_disk(&ReloadFromDisk, w, cx);
                        },
                    ))
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new(
                            "tm-close-tab",
                            Some(UiIcon::Close),
                            "关闭当前标签页",
                            shortcut_label(ShortcutHint::CloseTab),
                        ),
                        cx,
                        |this, w, cx| {
                            this.close_tab(this.active_tab, w, cx);
                        },
                    ))
                    .when(!recent.is_empty(), |d| {
                        let mut sub = d.child(self.menu_sep());
                        for (ix, path) in recent.into_iter().enumerate() {
                            let name = path
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("File")
                                .to_string();
                            sub = sub.child(
                                div()
                                    .id(("tm-rec", ix))
                                    .px_2p5()
                                    .py(px(5.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .text_color(c.text_secondary.gpui())
                                    .hover(|s| {
                                        s.bg(c.accent_soft.gpui()).text_color(c.text_primary.gpui())
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.dismiss_active_popover(cx);
                                        this.open_path(path.clone(), w, cx);
                                    }))
                                    .child(ui_icon(UiIcon::FileText, 13.5, c.text_muted.gpui()))
                                    .child(
                                        div().flex_1().truncate().child(format!("最近: {name}")),
                                    ),
                            );
                        }
                        sub
                    })
                    .child(self.menu_sep())
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new("tm-exp-html", Some(UiIcon::Export), "导出 HTML...", ""),
                        cx,
                        |this, w, cx| {
                            this.export_html_action(&ExportHtml, w, cx);
                        },
                    ))
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new("tm-exp-pdf", Some(UiIcon::Export), "导出 PDF...", ""),
                        cx,
                        |this, w, cx| {
                            this.export_pdf_action(&ExportPdf, w, cx);
                        },
                    ))
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new(
                            "tm-exp-docx",
                            Some(UiIcon::Export),
                            "导出 Word (.docx)...",
                            "",
                        ),
                        cx,
                        |this, w, cx| {
                            this.export_pandoc_format(PandocFormat::Docx, w, cx);
                        },
                    ))
                    .child(self.menu_sep())
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new(
                            "tm-prefs",
                            Some(UiIcon::Settings),
                            "偏好设置...",
                            shortcut_label(ShortcutHint::Preferences),
                        ),
                        cx,
                        |this, _, cx| {
                            this.open_preferences(cx);
                        },
                    ))
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new(
                            "tm-quit",
                            Some(UiIcon::Close),
                            "退出 ZeroView",
                            shortcut_label(ShortcutHint::Quit),
                        ),
                        cx,
                        |this, _, cx| {
                            this.request_quit(cx);
                        },
                    ))
            }
            TopMenuKind::Edit => self
                .popup_menu_box("tm-edit-box", 232.0)
                .child(self.editor_menu_entry(
                    "tm-undo",
                    None,
                    "撤销",
                    shortcut_label(ShortcutHint::Undo),
                    Undo,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-redo",
                    None,
                    "重做",
                    shortcut_label(ShortcutHint::Redo),
                    Redo,
                    cx,
                ))
                .child(self.menu_sep())
                .child(self.editor_menu_entry(
                    "tm-cut",
                    None,
                    "剪切",
                    shortcut_label(ShortcutHint::Cut),
                    Cut,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-copy",
                    Some(UiIcon::Copy),
                    "复制",
                    shortcut_label(ShortcutHint::Copy),
                    Copy,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-copy-plain",
                    None,
                    "复制为纯文本",
                    "",
                    CopyAsPlainText,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-copy-html",
                    None,
                    "复制为 HTML",
                    "",
                    CopyAsHtml,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-paste",
                    None,
                    "粘贴",
                    shortcut_label(ShortcutHint::Paste),
                    Paste,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-paste-plain",
                    None,
                    "粘贴为纯文本",
                    shortcut_label(ShortcutHint::PasteAsPlainText),
                    PasteAsPlainText,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-selall",
                    None,
                    "全选",
                    shortcut_label(ShortcutHint::SelectAll),
                    SelectAll,
                    cx,
                ))
                .child(self.menu_sep())
                .child(self.render_menu_entry(
                    MenuEntrySpec::new(
                        "tm-find",
                        Some(UiIcon::Search),
                        "查找...",
                        shortcut_label(ShortcutHint::Find),
                    ),
                    cx,
                    |this, w, cx| {
                        this.open_find(false, w, cx);
                    },
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec::new(
                        "tm-find-next",
                        None,
                        "查找下一个",
                        shortcut_label(ShortcutHint::FindNext),
                    ),
                    cx,
                    |this, _, cx| {
                        if this.show_find_bar || !this.find_matches.is_empty() {
                            this.find_next(cx);
                        }
                    },
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec::new(
                        "tm-find-prev",
                        None,
                        "查找上一个",
                        shortcut_label(ShortcutHint::FindPrev),
                    ),
                    cx,
                    |this, _, cx| {
                        if this.show_find_bar || !this.find_matches.is_empty() {
                            this.find_prev(cx);
                        }
                    },
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec::new(
                        "tm-replace",
                        Some(UiIcon::Search),
                        "替换...",
                        shortcut_label(ShortcutHint::Replace),
                    ),
                    cx,
                    |this, w, cx| {
                        this.open_find(true, w, cx);
                    },
                ))
                .child(self.menu_sep())
                .child(self.render_menu_entry(
                    MenuEntrySpec::new(
                        "tm-global-search",
                        Some(UiIcon::Search),
                        "全局搜索...",
                        shortcut_label(ShortcutHint::GlobalSearch),
                    ),
                    cx,
                    |this, w, cx| {
                        this.on_global_search(&GlobalSearch, w, cx);
                    },
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec::new(
                        "tm-qo",
                        Some(UiIcon::FileOpen),
                        "快速打开...",
                        shortcut_label(ShortcutHint::QuickOpen),
                    ),
                    cx,
                    |this, w, cx| {
                        this.open_quick_open(w, cx);
                    },
                )),
            TopMenuKind::Paragraph => self
                .popup_menu_box("tm-para-box", 224.0)
                .child(self.editor_menu_entry(
                    "tm-h1",
                    None,
                    "一级标题",
                    shortcut_label(ShortcutHint::Heading1),
                    Heading1,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-h2",
                    None,
                    "二级标题",
                    shortcut_label(ShortcutHint::Heading2),
                    Heading2,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-h3",
                    None,
                    "三级标题",
                    shortcut_label(ShortcutHint::Heading3),
                    Heading3,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-h4",
                    None,
                    "四级标题",
                    shortcut_label(ShortcutHint::Heading4),
                    Heading4,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-h5",
                    None,
                    "五级标题",
                    shortcut_label(ShortcutHint::Heading5),
                    Heading5,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-h6",
                    None,
                    "六级标题",
                    shortcut_label(ShortcutHint::Heading6),
                    Heading6,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-p",
                    None,
                    "正文段落",
                    shortcut_label(ShortcutHint::Paragraph),
                    Paragraph,
                    cx,
                ))
                .child(self.menu_sep())
                .child(self.editor_menu_entry(
                    "tm-quote",
                    None,
                    "引用块",
                    shortcut_label(ShortcutHint::Blockquote),
                    ToggleBlockquote,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-ul",
                    None,
                    "无序列表",
                    shortcut_label(ShortcutHint::BulletList),
                    ToggleBulletList,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-ol",
                    None,
                    "有序列表",
                    shortcut_label(ShortcutHint::OrderedList),
                    ToggleOrderedList,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-task",
                    Some(UiIcon::Check),
                    "任务列表",
                    shortcut_label(ShortcutHint::TaskList),
                    ToggleTaskList,
                    cx,
                ))
                .child(self.menu_sep())
                .child(self.editor_menu_entry(
                    "tm-codeblk",
                    Some(UiIcon::SourceCode),
                    "代码块",
                    shortcut_label(ShortcutHint::CodeBlock),
                    InsertCodeBlock,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-mathblk",
                    None,
                    "数学公式块",
                    shortcut_label(ShortcutHint::MathBlock),
                    InsertMathBlock,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-table",
                    None,
                    "插入表格",
                    shortcut_label(ShortcutHint::InsertTable),
                    InsertTable,
                    cx,
                ))
                .child(self.editor_menu_entry("tm-hr", None, "分割线", "", InsertHr, cx)),
            TopMenuKind::Format => self
                .popup_menu_box("tm-fmt-box", 218.0)
                .child(self.editor_menu_entry(
                    "tm-bold",
                    None,
                    "加粗",
                    shortcut_label(ShortcutHint::Bold),
                    FormatBold,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-italic",
                    None,
                    "斜体",
                    shortcut_label(ShortcutHint::Italic),
                    FormatItalic,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-code",
                    Some(UiIcon::SourceCode),
                    "行内代码",
                    shortcut_label(ShortcutHint::InlineCode),
                    FormatInlineCode,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-strike",
                    None,
                    "删除线",
                    shortcut_label(ShortcutHint::Strikethrough),
                    FormatStrikethrough,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "tm-hl",
                    None,
                    "高亮",
                    shortcut_label(ShortcutHint::Highlight),
                    FormatHighlight,
                    cx,
                ))
                .child(self.menu_sep())
                .child(self.editor_menu_entry(
                    "tm-link",
                    None,
                    "插入超链接",
                    shortcut_label(ShortcutHint::InsertLink),
                    InsertLink,
                    cx,
                )),
            TopMenuKind::View => self
                .popup_menu_box("tm-view-box", 232.0)
                .child(self.render_menu_entry(
                    MenuEntrySpec {
                        checked: self.sidebar_open,
                        ..MenuEntrySpec::new(
                            "tm-sb",
                            Some(if self.sidebar_open {
                                UiIcon::SidebarClose
                            } else {
                                UiIcon::SidebarOpen
                            }),
                            "侧栏 (文件/大纲/搜索)",
                            shortcut_label(ShortcutHint::ToggleSidebar),
                        )
                    },
                    cx,
                    |this, w, cx| this.toggle_sidebar(&ToggleSidebar, w, cx),
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec {
                        checked: self.sidebar_open && self.config.sidebar_tab == SidebarTab::Files,
                        ..MenuEntrySpec::new("tm-files", Some(UiIcon::Folder), "文件目录面板", "")
                    },
                    cx,
                    |this, w, cx| {
                        this.on_show_files(&ShowFilesTab, w, cx);
                    },
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec {
                        checked: self.sidebar_open
                            && self.config.sidebar_tab == SidebarTab::Outline,
                        ..MenuEntrySpec::new(
                            "tm-outline",
                            Some(UiIcon::Outline),
                            "文档大纲面板",
                            "",
                        )
                    },
                    cx,
                    |this, w, cx| {
                        this.on_show_outline(&ShowOutlineTab, w, cx);
                    },
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec {
                        checked: self.sidebar_open && self.config.sidebar_tab == SidebarTab::Search,
                        ..MenuEntrySpec::new("tm-search", Some(UiIcon::Search), "全局搜索", "")
                    },
                    cx,
                    |this, w, cx| {
                        this.on_show_search(&ShowSearchTab, w, cx);
                    },
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec::new("tm-refresh", Some(UiIcon::Refresh), "刷新目录树", ""),
                    cx,
                    |this, _, cx| {
                        this.refresh_workspace_from_fs(cx);
                        this.sync_external_changes(cx);
                        this.notify_toast("已刷新目录树", cx);
                    },
                ))
                .child(self.menu_sep())
                .child(self.render_menu_entry(
                    MenuEntrySpec {
                        checked: is_source,
                        ..MenuEntrySpec::new(
                            "tm-src",
                            Some(UiIcon::SourceCode),
                            "源代码模式",
                            shortcut_label(ShortcutHint::ToggleSourceMode),
                        )
                    },
                    cx,
                    |this, w, cx| this.toggle_source_mode(&ToggleSourceMode, w, cx),
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec {
                        checked: self.config.focus_mode,
                        ..MenuEntrySpec::new(
                            "tm-focus",
                            Some(UiIcon::Focus),
                            "专注模式",
                            shortcut_label(ShortcutHint::ToggleFocusMode),
                        )
                    },
                    cx,
                    |this, w, cx| this.toggle_focus_mode(&ToggleFocusMode, w, cx),
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec {
                        checked: self.config.typewriter_mode,
                        ..MenuEntrySpec::new(
                            "tm-tw",
                            Some(UiIcon::Typewriter),
                            "打字机模式",
                            shortcut_label(ShortcutHint::ToggleTypewriterMode),
                        )
                    },
                    cx,
                    |this, w, cx| this.toggle_typewriter_mode(&ToggleTypewriterMode, w, cx),
                ))
                .child(self.menu_sep())
                .child(self.render_menu_entry(
                    MenuEntrySpec::new(
                        "tm-zoomin",
                        Some(UiIcon::Plus),
                        "放大视图",
                        shortcut_label(ShortcutHint::ZoomIn),
                    ),
                    cx,
                    |this, w, cx| {
                        this.on_zoom_in(&ZoomIn, w, cx);
                    },
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec::new(
                        "tm-zoomout",
                        Some(UiIcon::Minus),
                        "缩小视图",
                        shortcut_label(ShortcutHint::ZoomOut),
                    ),
                    cx,
                    |this, w, cx| {
                        this.on_zoom_out(&ZoomOut, w, cx);
                    },
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec::new(
                        "tm-zoomreset",
                        None,
                        "实际大小",
                        shortcut_label(ShortcutHint::ZoomReset),
                    ),
                    cx,
                    |this, w, cx| {
                        this.on_zoom_reset(&ZoomReset, w, cx);
                    },
                )),
            TopMenuKind::Theme => {
                let c = &self.theme.colors;
                self.popup_menu_box("tm-theme-box", 210.0)
                    .max_h(px(420.0))
                    .overflow_y_scroll()
                    .children({
                        let mut group: Option<bool> = None;
                        let mut rows: Vec<AnyElement> = Vec::new();
                        for (ix, t) in self.available_themes.iter().enumerate() {
                            if group != Some(t.is_dark) {
                                group = Some(t.is_dark);
                                rows.push(
                                    div()
                                        .px_2p5()
                                        .py(px(2.0))
                                        .text_color(c.text_muted.gpui())
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(if t.is_dark { "暗色" } else { "亮色" })
                                        .into_any_element(),
                                );
                            }
                            let is_cur = t.id == self.theme.id;
                            let tid = t.id.clone();
                            rows.push(
                                div()
                                    .id(("tm-theme-item", ix))
                                    .px_2p5()
                                    .py(px(5.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .cursor_pointer()
                                    .text_color(if is_cur {
                                        c.accent.gpui()
                                    } else {
                                        c.text_primary.gpui()
                                    })
                                    .when(is_cur, |d| {
                                        d.bg(c.accent_soft.gpui()).font_weight(FontWeight::SEMIBOLD)
                                    })
                                    .hover(|s| s.bg(c.border_subtle.gpui()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.apply_theme_by_id(&tid, cx);
                                        this.dismiss_active_popover(cx);
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap_2()
                                            .child(ui_icon(
                                                UiIcon::Palette,
                                                13.0,
                                                if is_cur {
                                                    c.accent.gpui()
                                                } else {
                                                    c.text_secondary.gpui()
                                                },
                                            ))
                                            .child(t.name.clone()),
                                    )
                                    .when(is_cur, |d| {
                                        d.child(ui_icon(UiIcon::Check, 12.0, c.accent.gpui()))
                                    })
                                    .into_any_element(),
                            );
                        }
                        rows
                    })
            }
            TopMenuKind::Help => self
                .popup_menu_box("tm-help-box", 232.0)
                .child(self.render_menu_entry(
                    MenuEntrySpec::new(
                        "tm-readme",
                        Some(UiIcon::FileText),
                        "打开内置说明文档 (README)",
                        "",
                    ),
                    cx,
                    |this, w, cx| {
                        this.open_builtin_readme(w, cx);
                    },
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec::new(
                        "tm-about",
                        Some(UiIcon::Info),
                        "快捷键与关于 ZeroView...",
                        "",
                    ),
                    cx,
                    |this, _, cx| {
                        this.show_about = true;
                        cx.notify();
                    },
                )),
        };

        anchored()
            .position(anchor_pos)
            .snap_to_window_with_margin(px(6.0))
            .child(box_el)
            .into_any_element()
    }

    fn render_editor_context_popover(
        &self,
        req: EditorContextMenuRequest,
        cx: &Context<Self>,
    ) -> AnyElement {
        let sections = EditorContextMenuSections::from_request(&req);
        let mut menu = self
            .popup_menu_box("editor-context-menu", 224.0)
            .max_h(px(520.0))
            .overflow_y_scroll();

        // 1. 链接专属区
        if sections.show_link_section
            && let Some(url) = req.link_url.clone()
        {
            let open_url = url.clone();
            let copy_url = url;
            menu = menu
                .child(self.render_menu_entry(
                    MenuEntrySpec::new("ed-ctx-open-link", Some(UiIcon::PopOut), "打开链接", ""),
                    cx,
                    move |this, w, cx| {
                        if let Some(ed) = this.active_editor() {
                            ed.update(cx, |e, cx| e.open_context_link(&open_url, w, cx));
                        }
                        this.focus_active_editor(w, cx);
                        cx.notify();
                    },
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec::new("ed-ctx-copy-link", Some(UiIcon::Copy), "复制链接地址", ""),
                    cx,
                    move |this, w, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_url.clone()));
                        this.notify_toast("已复制链接地址", cx);
                        this.focus_active_editor(w, cx);
                    },
                ))
                .child(self.menu_sep());
        }

        // 2. 表格专属区
        if sections.show_table_section
            && let Some(cell) = req.table_cell
        {
            menu = menu
                .child(if sections.can_insert_table_row_above {
                    self.render_menu_entry(
                        MenuEntrySpec::new(
                            "ed-ctx-tbl-row-above",
                            Some(UiIcon::ArrowUp),
                            "在上方插入行",
                            "",
                        ),
                        cx,
                        move |this, w, cx| {
                            if let Some(ed) = this.active_editor() {
                                ed.update(cx, |e, cx| e.table_insert_row_relative(cell, false, cx));
                            }
                            this.focus_active_editor(w, cx);
                            cx.notify();
                        },
                    )
                    .into_any_element()
                } else {
                    self.menu_entry_disabled(
                        "ed-ctx-tbl-row-above",
                        Some(UiIcon::ArrowUp),
                        "在上方插入行",
                        "",
                    )
                    .into_any_element()
                })
                .child(if sections.can_insert_table_row_below {
                    self.render_menu_entry(
                        MenuEntrySpec::new(
                            "ed-ctx-tbl-row-below",
                            Some(UiIcon::ArrowDown),
                            "在下方插入行",
                            "",
                        ),
                        cx,
                        move |this, w, cx| {
                            if let Some(ed) = this.active_editor() {
                                ed.update(cx, |e, cx| e.table_insert_row_relative(cell, true, cx));
                            }
                            this.focus_active_editor(w, cx);
                            cx.notify();
                        },
                    )
                    .into_any_element()
                } else {
                    self.menu_entry_disabled(
                        "ed-ctx-tbl-row-below",
                        Some(UiIcon::ArrowDown),
                        "在下方插入行",
                        "",
                    )
                    .into_any_element()
                })
                .child(if sections.can_insert_table_col {
                    self.render_menu_entry(
                        MenuEntrySpec::new(
                            "ed-ctx-tbl-col-left",
                            Some(UiIcon::Plus),
                            "在左侧插入列",
                            "",
                        ),
                        cx,
                        move |this, w, cx| {
                            if let Some(ed) = this.active_editor() {
                                ed.update(cx, |e, cx| e.table_insert_col_relative(cell, false, cx));
                            }
                            this.focus_active_editor(w, cx);
                            cx.notify();
                        },
                    )
                    .into_any_element()
                } else {
                    self.menu_entry_disabled(
                        "ed-ctx-tbl-col-left",
                        Some(UiIcon::Plus),
                        "在左侧插入列",
                        "",
                    )
                    .into_any_element()
                })
                .child(if sections.can_insert_table_col {
                    self.render_menu_entry(
                        MenuEntrySpec::new(
                            "ed-ctx-tbl-col-right",
                            Some(UiIcon::Plus),
                            "在右侧插入列",
                            "",
                        ),
                        cx,
                        move |this, w, cx| {
                            if let Some(ed) = this.active_editor() {
                                ed.update(cx, |e, cx| e.table_insert_col_relative(cell, true, cx));
                            }
                            this.focus_active_editor(w, cx);
                            cx.notify();
                        },
                    )
                    .into_any_element()
                } else {
                    self.menu_entry_disabled(
                        "ed-ctx-tbl-col-right",
                        Some(UiIcon::Plus),
                        "在右侧插入列",
                        "",
                    )
                    .into_any_element()
                })
                .child(if sections.can_delete_table_row {
                    self.render_menu_entry(
                        MenuEntrySpec {
                            danger: true,
                            ..MenuEntrySpec::new(
                                "ed-ctx-tbl-del-row",
                                Some(UiIcon::Trash),
                                "删除当前行",
                                "",
                            )
                        },
                        cx,
                        move |this, w, cx| {
                            if let Some(ed) = this.active_editor() {
                                ed.update(cx, |e, cx| e.table_delete_row_at(cell, cx));
                            }
                            this.focus_active_editor(w, cx);
                            cx.notify();
                        },
                    )
                    .into_any_element()
                } else {
                    self.menu_entry_disabled(
                        "ed-ctx-tbl-del-row",
                        Some(UiIcon::Trash),
                        "删除当前行",
                        "",
                    )
                    .into_any_element()
                })
                .child(if sections.can_delete_table_col {
                    self.render_menu_entry(
                        MenuEntrySpec {
                            danger: true,
                            ..MenuEntrySpec::new(
                                "ed-ctx-tbl-del-col",
                                Some(UiIcon::Trash),
                                "删除当前列",
                                "",
                            )
                        },
                        cx,
                        move |this, w, cx| {
                            if let Some(ed) = this.active_editor() {
                                ed.update(cx, |e, cx| e.table_delete_col_at(cell, cx));
                            }
                            this.focus_active_editor(w, cx);
                            cx.notify();
                        },
                    )
                    .into_any_element()
                } else {
                    self.menu_entry_disabled(
                        "ed-ctx-tbl-del-col",
                        Some(UiIcon::Trash),
                        "删除当前列",
                        "",
                    )
                    .into_any_element()
                })
                .child(self.menu_sep());
        }

        // 3. 剪贴板区（无选区、表格右键或大文件只读加载态下自动禁用无效/写操作项）
        menu = menu
            .child(self.editor_menu_entry_toggleable(
                "ed-ctx-cut",
                None,
                "剪切",
                shortcut_label(ShortcutHint::Cut),
                sections.can_cut,
                false,
                Cut,
                cx,
            ))
            .child(self.editor_menu_entry_toggleable(
                "ed-ctx-copy",
                Some(UiIcon::Copy),
                "复制",
                shortcut_label(ShortcutHint::Copy),
                sections.can_copy,
                false,
                Copy,
                cx,
            ))
            .child(self.editor_menu_entry_toggleable(
                "ed-ctx-copy-plain",
                None,
                "复制为纯文本",
                "",
                sections.can_copy,
                false,
                CopyAsPlainText,
                cx,
            ))
            .child(self.editor_menu_entry_toggleable(
                "ed-ctx-copy-html",
                None,
                "复制为 HTML",
                "",
                sections.can_copy,
                false,
                CopyAsHtml,
                cx,
            ))
            .child(self.editor_menu_entry_toggleable(
                "ed-ctx-paste",
                None,
                "粘贴",
                shortcut_label(ShortcutHint::Paste),
                sections.can_paste,
                false,
                Paste,
                cx,
            ))
            .child(self.editor_menu_entry_toggleable(
                "ed-ctx-paste-plain",
                None,
                "粘贴为纯文本",
                shortcut_label(ShortcutHint::PasteAsPlainText),
                sections.can_paste,
                false,
                PasteAsPlainText,
                cx,
            ))
            .child(self.editor_menu_entry(
                "ed-ctx-select-all",
                None,
                "全选",
                shortcut_label(ShortcutHint::SelectAll),
                SelectAll,
                cx,
            ));

        // 4. 行内格式区（代码块与表格上下文自动隐藏）
        if sections.show_format_section {
            menu = menu
                .child(self.menu_sep())
                .child(self.editor_menu_entry(
                    "ed-ctx-bold",
                    None,
                    "加粗",
                    shortcut_label(ShortcutHint::Bold),
                    FormatBold,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "ed-ctx-italic",
                    None,
                    "斜体",
                    shortcut_label(ShortcutHint::Italic),
                    FormatItalic,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "ed-ctx-inline-code",
                    Some(UiIcon::SourceCode),
                    "行内代码",
                    shortcut_label(ShortcutHint::InlineCode),
                    FormatInlineCode,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "ed-ctx-strike",
                    None,
                    "删除线",
                    shortcut_label(ShortcutHint::Strikethrough),
                    FormatStrikethrough,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "ed-ctx-highlight",
                    None,
                    "高亮",
                    shortcut_label(ShortcutHint::Highlight),
                    FormatHighlight,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "ed-ctx-insert-link",
                    None,
                    "插入链接",
                    shortcut_label(ShortcutHint::InsertLink),
                    InsertLink,
                    cx,
                ));
        }

        // 5. 段落与块级插入区（表格与只读上下文自动隐藏）
        if sections.show_block_section {
            let is_plain_paragraph = req.is_paragraph
                && !req.in_code_block
                && req.heading_level.is_none()
                && !req.in_blockquote
                && !req.in_list;
            menu = menu
                .child(self.menu_sep())
                .child(self.editor_menu_entry_toggleable(
                    "ed-ctx-paragraph",
                    None,
                    "正文",
                    shortcut_label(ShortcutHint::Paragraph),
                    true,
                    is_plain_paragraph,
                    Paragraph,
                    cx,
                ))
                .child(self.editor_menu_entry_toggleable(
                    "ed-ctx-h1",
                    None,
                    "标题 1",
                    shortcut_label(ShortcutHint::Heading1),
                    true,
                    req.heading_level == Some(1),
                    Heading1,
                    cx,
                ))
                .child(self.editor_menu_entry_toggleable(
                    "ed-ctx-h2",
                    None,
                    "标题 2",
                    shortcut_label(ShortcutHint::Heading2),
                    true,
                    req.heading_level == Some(2),
                    Heading2,
                    cx,
                ))
                .child(self.editor_menu_entry_toggleable(
                    "ed-ctx-h3",
                    None,
                    "标题 3",
                    shortcut_label(ShortcutHint::Heading3),
                    true,
                    req.heading_level == Some(3),
                    Heading3,
                    cx,
                ))
                .child(self.menu_sep())
                .child(self.editor_menu_entry_toggleable(
                    "ed-ctx-quote",
                    None,
                    "引用",
                    shortcut_label(ShortcutHint::Blockquote),
                    true,
                    req.in_blockquote,
                    ToggleBlockquote,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "ed-ctx-ul",
                    None,
                    "无序列表",
                    shortcut_label(ShortcutHint::BulletList),
                    ToggleBulletList,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "ed-ctx-ol",
                    None,
                    "有序列表",
                    shortcut_label(ShortcutHint::OrderedList),
                    ToggleOrderedList,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "ed-ctx-task",
                    Some(UiIcon::Check),
                    "任务列表",
                    shortcut_label(ShortcutHint::TaskList),
                    ToggleTaskList,
                    cx,
                ))
                .child(self.menu_sep())
                .child(self.editor_menu_entry(
                    "ed-ctx-code-block",
                    Some(UiIcon::SourceCode),
                    "插入代码块",
                    shortcut_label(ShortcutHint::CodeBlock),
                    InsertCodeBlock,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "ed-ctx-math-block",
                    None,
                    "插入数学公式",
                    shortcut_label(ShortcutHint::MathBlock),
                    InsertMathBlock,
                    cx,
                ))
                .child(self.editor_menu_entry(
                    "ed-ctx-table",
                    None,
                    "插入表格",
                    shortcut_label(ShortcutHint::InsertTable),
                    InsertTable,
                    cx,
                ))
                .child(self.editor_menu_entry("ed-ctx-hr", None, "插入分割线", "", InsertHr, cx));
        }

        anchored()
            .position(req.position)
            .snap_to_window_with_margin(px(6.0))
            .child(menu)
            .into_any_element()
    }

    /// 渲染代码块顶层可搜索语言下拉选择器（规避代码块卡片 `.overflow_hidden()` 裁切）。
    fn render_code_lang_picker_popover(
        &self,
        req: CodeLangPickerRequest,
        cx: &Context<Self>,
    ) -> AnyElement {
        let c = &self.theme.colors;
        let query = self.code_lang_input.read(cx).text().to_string();
        let items = Rc::new(build_code_lang_picker_items(&query, &req.current_lang));
        let item_count = items.len();
        let selected_ix = self.code_lang_selected.min(item_count.saturating_sub(1));
        let position = req.position;
        let req_for_list = Rc::new(req);
        const ROW_H: f32 = 28.0;
        let list_h = ((item_count as f32) * ROW_H).clamp(ROW_H, 260.0);

        let search_box = div()
            .px_2()
            .py(px(4.0))
            .mb_1()
            .rounded(px(4.0))
            .bg(c.editor_bg.gpui())
            .border_1()
            .border_color(c.accent.gpui())
            .flex()
            .flex_row()
            .items_center()
            .gap_1p5()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(ui_icon(UiIcon::Search, 12.5, c.text_muted.gpui()))
            .child(div().flex_1().min_w_0().child(self.code_lang_input.clone()));

        let mut box_el = self
            .popup_menu_box("code-lang-picker", 240.0)
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(search_box);

        if item_count == 0 {
            box_el = box_el.child(
                div()
                    .w_full()
                    .h(px(ROW_H))
                    .flex_shrink_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(c.text_muted.gpui())
                    .child("无匹配语言"),
            );
        } else {
            let items_for_list = Rc::clone(&items);
            box_el = box_el.child(
                div().w_full().h(px(list_h)).min_h_0().child(
                    uniform_list(
                        "code-lang-list",
                        item_count,
                        cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                            let c = &this.theme.colors;
                            let accent = c.accent.gpui();
                            let accent_soft = c.accent_soft.gpui();
                            let hover_bg = c.border_subtle.gpui();
                            let border_subtle = c.border_subtle.gpui();
                            let text_primary = c.text_primary.gpui();
                            let text_muted = c.text_muted.gpui();
                            let mono_font = this.current_font_family(FontPickTarget::Code);

                            let mut rows: Vec<AnyElement> =
                                Vec::with_capacity(range.end.saturating_sub(range.start));
                            for ix in range {
                                let Some(item) = items_for_list.get(ix) else {
                                    continue;
                                };
                                let is_selected = ix == selected_ix;
                                let lang_id_click = item.lang_id.clone();
                                let req_click = req_for_list.as_ref().clone();
                                let label_color = if item.is_current || is_selected {
                                    accent
                                } else if item.is_clear {
                                    text_muted
                                } else {
                                    text_primary
                                };
                                let show_id =
                                    !item.is_clear && !item.is_custom && !item.lang_id.is_empty();

                                rows.push(
                                    div()
                                        .id(("code-lang-item", ix))
                                        .w_full()
                                        .h(px(ROW_H))
                                        .flex_shrink_0()
                                        .px_2()
                                        .rounded(px(4.0))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .text_xs()
                                        .cursor_pointer()
                                        .when(item.is_clear, |d| {
                                            d.border_b_1().border_color(border_subtle)
                                        })
                                        .when(is_selected, |d| d.bg(accent_soft))
                                        .when(!is_selected, |d| d.hover(move |s| s.bg(hover_bg)))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.apply_code_lang_picker_choice(
                                                &req_click,
                                                &lang_id_click,
                                                Some(window),
                                                cx,
                                            );
                                        }))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap_1p5()
                                                .when(item.is_current, |d| {
                                                    d.child(ui_icon(UiIcon::Check, 12.0, accent))
                                                })
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_color(label_color)
                                                        .when(item.is_current || is_selected, |d| {
                                                            d.font_weight(FontWeight::SEMIBOLD)
                                                        })
                                                        .child(item.label.clone()),
                                                ),
                                        )
                                        .when(show_id, |d| {
                                            d.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .font_family(mono_font.clone())
                                                    .text_size(px(11.0))
                                                    .text_color(text_muted)
                                                    .child(item.lang_id.clone()),
                                            )
                                        })
                                        .into_any_element(),
                                );
                            }
                            rows
                        }),
                    )
                    .w_full()
                    .h_full()
                    .track_scroll(self.code_lang_scroll.clone()),
                ),
            );
        }

        anchored()
            .position(position)
            .snap_to_window_with_margin(px(6.0))
            .child(box_el)
            .into_any_element()
    }

    /// 渲染标题左侧 `Hx` 触发的顶层纵向级别选择器（支持鼠标点选与 `1–6`/`0`/`↑`/`↓`/`Enter`/`Esc` 快选）。
    fn render_heading_level_picker_popover(
        &self,
        req: HeadingLevelPickerRequest,
        cx: &Context<Self>,
    ) -> AnyElement {
        let c = &self.theme.colors;
        let accent = c.accent.gpui();
        let accent_soft = c.accent_soft.gpui();
        let hover_bg = c.border_subtle.gpui();
        let text_primary = c.text_primary.gpui();
        let text_muted = c.text_muted.gpui();
        let badge_idle_bg = c.code_inline_bg.gpui().opacity(0.75);
        let mono_font = self.current_font_family(FontPickTarget::Code);
        let item_count = HEADING_PICKER_ITEMS.len();
        let selected_ix = self
            .heading_picker_selected
            .min(item_count.saturating_sub(1));
        let position = req.position;
        let req_for_key = req.clone();

        let mut box_el = self
            .popup_menu_box("heading-level-picker", 204.0)
            .track_focus(&self.heading_picker_focus)
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .on_key_down(
                cx.listener(move |this, ev: &gpui::KeyDownEvent, window, cx| {
                    let m = &ev.keystroke.modifiers;
                    let has_cmd_or_ctrl = m.platform || m.control;
                    let has_alt_or_shift_or_fn = m.alt || m.shift || m.function;
                    match resolve_heading_picker_key(
                        ev.keystroke.key.as_str(),
                        has_cmd_or_ctrl,
                        has_alt_or_shift_or_fn,
                        this.heading_picker_selected,
                        HEADING_PICKER_ITEMS.len(),
                    ) {
                        HeadingPickerKeyAction::Move(next) => {
                            cx.stop_propagation();
                            this.heading_picker_selected = next;
                            cx.notify();
                        }
                        HeadingPickerKeyAction::Apply(level) => {
                            cx.stop_propagation();
                            this.apply_heading_level_picker_choice(
                                &req_for_key,
                                level,
                                Some(window),
                                cx,
                            );
                        }
                        HeadingPickerKeyAction::ConfirmSelected => {
                            cx.stop_propagation();
                            let ix = this
                                .heading_picker_selected
                                .min(HEADING_PICKER_ITEMS.len().saturating_sub(1));
                            let level = HEADING_PICKER_ITEMS[ix].level;
                            this.apply_heading_level_picker_choice(
                                &req_for_key,
                                level,
                                Some(window),
                                cx,
                            );
                        }
                        HeadingPickerKeyAction::Ignored => {}
                    }
                }),
            );

        for (ix, item) in HEADING_PICKER_ITEMS.iter().enumerate() {
            // 在 H6 与「正文段落」之间放置视觉分割线
            if ix == 6 {
                box_el = box_el.child(self.menu_sep());
            }
            let is_current = item.level == req.current_level;
            let is_selected = ix == selected_ix;
            let req_click = req.clone();
            let target_level = item.level;

            box_el = box_el.child(
                div()
                    .id(("heading-picker-row", ix))
                    .w_full()
                    .h(px(28.0))
                    .flex_shrink_0()
                    .px_2()
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .when(is_selected, |d| d.bg(accent_soft))
                    .when(!is_selected, |d| d.hover(move |s| s.bg(hover_bg)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.apply_heading_level_picker_choice(
                            &req_click,
                            target_level,
                            Some(window),
                            cx,
                        );
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(24.0))
                                    .h(px(18.0))
                                    .rounded(px(3.0))
                                    .bg(if is_current {
                                        accent_soft
                                    } else {
                                        badge_idle_bg
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .font_family(mono_font.clone())
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if is_current { accent } else { text_muted })
                                    .child(item.badge),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .when(is_current, |d| {
                                        d.font_weight(FontWeight::SEMIBOLD).text_color(accent)
                                    })
                                    .when(!is_current, |d| d.text_color(text_primary))
                                    .child(item.label),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .when(is_current, |d| {
                                d.child(ui_icon(UiIcon::Check, 12.0, accent))
                            })
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(text_muted)
                                    .child(shortcut_label(item.shortcut)),
                            ),
                    ),
            );
        }

        deferred(
            anchored()
                .position(position)
                .snap_to_window_with_margin(px(6.0))
                .child(box_el),
        )
        .into_any_element()
    }

    fn render_tab_context_popover(
        &self,
        tab_index: usize,
        path: std::path::PathBuf,
        position: gpui::Point<gpui::Pixels>,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let c = &self.theme.colors;
        let p_copy = path.clone();
        let p_reveal = path.clone();
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("文档")
            .to_string();

        anchored()
            .position(position)
            .snap_to_window_with_margin(px(6.0))
            .child(
                self.popup_menu_box("tab-ctx-menu", 216.0)
                    .child(
                        div()
                            .px_2p5()
                            .py(px(3.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .text_color(c.text_muted.gpui())
                            .child(ui_icon(UiIcon::FileText, 12.5, c.text_muted.gpui()))
                            .child(div().flex_1().min_w_0().truncate().child(file_name)),
                    )
                    .child(self.menu_sep())
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new("tab-ctx-copy", Some(UiIcon::Copy), "复制完整路径", ""),
                        cx,
                        move |this, _, cx| this.copy_path_to_clipboard(&p_copy, cx),
                    ))
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new(
                            "tab-ctx-reveal",
                            Some(UiIcon::FolderOpen),
                            "打开所在文件夹",
                            "",
                        ),
                        cx,
                        move |this, _, cx| this.reveal_in_file_manager(&p_reveal, cx),
                    ))
                    .child(self.menu_sep())
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new("tab-ctx-close", Some(UiIcon::Close), "关闭标签页", ""),
                        cx,
                        move |this, window, cx| this.close_tab(tab_index, window, cx),
                    ))
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new(
                            "tab-ctx-close-others",
                            Some(UiIcon::Close),
                            "关闭其他标签页",
                            "",
                        ),
                        cx,
                        move |this, window, cx| this.close_other_tabs(tab_index, window, cx),
                    ))
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new(
                            "tab-ctx-close-saved",
                            Some(UiIcon::Check),
                            "关闭已保存的标签页",
                            "",
                        ),
                        cx,
                        |this, window, cx| this.close_saved_tabs(window, cx),
                    ))
                    .child(self.render_menu_entry(
                        MenuEntrySpec::new(
                            "tab-ctx-close-all",
                            Some(UiIcon::Trash),
                            "关闭所有标签页",
                            "",
                        ),
                        cx,
                        |this, window, cx| this.close_all_tabs(window, cx),
                    )),
            )
            .into_any_element()
    }

    fn render_tree_context_popover(
        &self,
        target: std::path::PathBuf,
        is_dir: bool,
        is_root: bool,
        position: gpui::Point<gpui::Pixels>,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let create_dir = if is_dir {
            target.clone()
        } else {
            target
                .parent()
                .map(std::path::Path::to_path_buf)
                .unwrap_or_else(|| target.clone())
        };
        let t_open = target.clone();
        let t_new_doc = create_dir.clone();
        let t_new_dir = create_dir;
        let t_ren = target.clone();
        let t_copy = target.clone();
        let t_reveal = target.clone();
        let t_del = target;

        let mut menu = self.popup_menu_box("sb-ctx-menu", 204.0);
        if !is_dir {
            menu = menu.child(self.render_menu_entry(
                MenuEntrySpec::new("ctx-open", Some(UiIcon::FileOpen), "打开文档", ""),
                cx,
                move |this, w, cx| this.open_path(t_open.clone(), w, cx),
            ));
        }
        menu = menu
            .child(self.render_menu_entry(
                MenuEntrySpec::new("ctx-copy-path", Some(UiIcon::Copy), "复制完整路径", ""),
                cx,
                move |this, _, cx| this.copy_path_to_clipboard(&t_copy, cx),
            ))
            .child(self.render_menu_entry(
                MenuEntrySpec::new(
                    "ctx-reveal",
                    Some(UiIcon::FolderOpen),
                    if is_dir {
                        "在文件管理器中打开"
                    } else {
                        "打开所在文件夹"
                    },
                    "",
                ),
                cx,
                move |this, _, cx| this.reveal_in_file_manager(&t_reveal, cx),
            ))
            .child(self.menu_sep())
            .child(self.render_menu_entry(
                MenuEntrySpec::new(
                    "ctx-new-doc",
                    Some(UiIcon::FilePlus),
                    if is_dir {
                        "在此新建文档..."
                    } else {
                        "同级新建文档..."
                    },
                    "",
                ),
                cx,
                move |this, w, cx| this.start_create_doc_in_dir(t_new_doc.clone(), w, cx),
            ))
            .child(self.render_menu_entry(
                MenuEntrySpec::new(
                    "ctx-new-dir",
                    Some(UiIcon::FolderPlus),
                    "新建子文件夹...",
                    "",
                ),
                cx,
                move |this, w, cx| this.start_create_folder_in_dir(t_new_dir.clone(), w, cx),
            ));

        if is_root {
            menu = menu.child(self.menu_sep()).child(self.render_menu_entry(
                MenuEntrySpec::new("ctx-refresh", Some(UiIcon::Refresh), "刷新目录", ""),
                cx,
                |this, _, cx| {
                    this.refresh_workspace_from_fs(cx);
                    this.sync_external_changes(cx);
                    cx.notify();
                },
            ));
        } else {
            menu = menu
                .child(self.menu_sep())
                .child(self.render_menu_entry(
                    MenuEntrySpec::new(
                        "ctx-rename",
                        Some(UiIcon::Edit),
                        if is_dir {
                            "重命名文件夹..."
                        } else {
                            "重命名文档..."
                        },
                        if is_dir {
                            ""
                        } else {
                            shortcut_label(ShortcutHint::RenameDocument)
                        },
                    ),
                    cx,
                    move |this, w, cx| this.start_rename_entry(t_ren.clone(), is_dir, w, cx),
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec {
                        danger: true,
                        ..MenuEntrySpec::new(
                            "ctx-delete",
                            Some(UiIcon::Trash),
                            if is_dir {
                                "删除文件夹..."
                            } else {
                                "删除文档..."
                            },
                            "",
                        )
                    },
                    cx,
                    move |this, _, cx| this.request_delete_entry(t_del.clone(), is_dir, cx),
                ));
        }

        anchored()
            .position(position)
            .snap_to_window_with_margin(px(6.0))
            .child(menu)
            .into_any_element()
    }

    fn render_delete_confirm_modal(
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
                    this.pending_delete = None;
                    this.focus_active_editor(w, cx);
                    cx.notify();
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
                                    this.pending_delete = None;
                                    this.pending_focus_editor = true;
                                    cx.notify();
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
                                        this.pending_delete = None;
                                        this.focus_active_editor(w, cx);
                                        cx.notify();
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

    fn render_reload_confirm_modal(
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
                    this.pending_reload = None;
                    this.focus_active_editor(w, cx);
                    cx.notify();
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
                                    this.pending_reload = None;
                                    this.pending_focus_editor = true;
                                    cx.notify();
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
                                        this.pending_reload = None;
                                        this.focus_active_editor(w, cx);
                                        cx.notify();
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

    fn render_close_confirm_modal(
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
                                    this.pending_close = None;
                                    cx.notify();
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

    fn render_about_modal(&self, cx: &Context<Self>) -> impl IntoElement {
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
                    this.show_about = false;
                    this.focus_active_editor(w, cx);
                    cx.notify();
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
                                    this.show_about = false;
                                    cx.notify();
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

    fn status_pill(
        &self,
        id: &'static str,
        tooltip: impl Into<gpui::SharedString>,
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

    fn icon_btn(
        &self,
        id: &'static str,
        icon: UiIcon,
        icon_size: f32,
        cx: &Context<Self>,
        handler: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let c = &self.theme.colors;
        div()
            .id(id)
            .w(px(24.0))
            .h(px(24.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(c.border.gpui())
            .flex()
            .items_center()
            .justify_center()
            .hover(|s| s.bg(c.accent_soft.gpui()))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| handler(this, cx)))
            .child(ui_icon(icon, icon_size, c.text_secondary.gpui()))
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
                mutate(&mut this.find_options);
                this.refresh_find(cx);
            }))
            .child(label)
    }

    /// 字体选择器一次最多列出的字族数：先用关键词缩小范围再浏览。
    const FONT_PICKER_LIMIT: usize = 80;

    fn pref_font_row(
        &self,
        label: &'static str,
        target: FontPickTarget,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let open = self.font_picker == Some(target);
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
                        if this.font_picker == Some(target) {
                            this.close_font_picker(cx);
                        } else {
                            this.font_picker = Some(target);
                            this.font_filter_input
                                .update(cx, |inp, cx| inp.set_text("", cx));
                            let focus = this.font_filter_input.read(cx).focus_handle.clone();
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

    fn render_font_picker(&self, target: FontPickTarget, cx: &Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let theme_family = self.theme_font_family(target).to_string();
        let query = self.font_filter_input.read(cx).text().trim().to_lowercase();
        let matches_query = |name: &str| query.is_empty() || name.to_lowercase().contains(&query);
        let matched = self
            .font_families
            .iter()
            .filter(|name| matches_query(name))
            .cloned()
            .collect::<Vec<String>>();
        let truncated = matched.len() > Self::FONT_PICKER_LIMIT;

        let mut rows: Vec<AnyElement> =
            Vec::with_capacity(matched.len().min(Self::FONT_PICKER_LIMIT) + 1);
        rows.push(
            self.font_choice_row(
                target,
                0,
                None,
                format!("跟随主题 · {theme_family}"),
                Some(theme_family.clone()),
                cx,
            )
            .into_any_element(),
        );
        for (ix, name) in matched
            .into_iter()
            .take(Self::FONT_PICKER_LIMIT)
            .enumerate()
        {
            rows.push(
                self.font_choice_row(
                    target,
                    ix + 1,
                    Some(name.clone()),
                    name.clone(),
                    Some(name),
                    cx,
                )
                .into_any_element(),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_1p5()
            .rounded(px(4.0))
            .bg(c.editor_bg.gpui())
            .border_1()
            .border_color(c.border.gpui())
            // gpui 的嵌套滚动容器会同时处理同一个滚轮事件；
            // 阻断其后命中框后，列表滚动不会再带着外层弹窗内容一起动。
            .occlude()
            .child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(c.text_muted.gpui())
                    .child("选择系统已安装字体"),
            )
            .child(
                div()
                    .px_2()
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .bg(c.popup_bg.gpui())
                    .border_1()
                    .border_color(c.border.gpui())
                    .child(self.font_filter_input.clone()),
            )
            .child(
                div()
                    .id(("font-picker-list", target as usize))
                    .max_h(px(200.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .children(rows),
            )
            .when(truncated, |d| {
                d.child(
                    div()
                        .px_1()
                        .text_xs()
                        .text_color(c.text_muted.gpui())
                        .child(format!(
                            "仅列出前 {} 个匹配，输入关键字可缩小范围",
                            Self::FONT_PICKER_LIMIT
                        )),
                )
            })
    }

    /// 字体候选行：整行用候选字族本身渲染，方便直接比较字形。
    fn font_choice_row(
        &self,
        target: FontPickTarget,
        ix: usize,
        value: Option<String>,
        label: String,
        preview: Option<String>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let is_current = self.font_override(target) == value.as_deref();
        let click_value = value;
        div()
            .id(("font-choice", ix))
            .px_2()
            .py(px(4.0))
            .rounded(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .text_xs()
            .when_some(preview, |d, family| d.font_family(family))
            .when(is_current, |d| {
                d.bg(c.accent_soft.gpui())
                    .text_color(c.accent.gpui())
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!is_current, |d| d.text_color(c.text_primary.gpui()))
            .hover(|s| s.bg(c.border_subtle.gpui()))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_font_override(target, click_value.clone(), cx);
                cx.notify();
            }))
            .child(div().truncate().child(label))
            .when(is_current, |d| {
                d.child(ui_icon(UiIcon::Check, 12.0, c.accent.gpui()))
            })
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
                            .child(self.image_folder_input.clone()),
                    ),
            )
            .child(
                div()
                    .text_color(c.text_muted.gpui())
                    .child("支持相对路径与 ${filename}.assets 模板（留空默认 ./assets）"),
            )
    }
}

/// 代码块语言下拉选择器的单条候选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeLangPickerItem {
    pub lang_id: String,
    pub label: String,
    pub is_clear: bool,
    pub is_custom: bool,
    pub is_current: bool,
}

/// 根据用户输入查询串与代码块当前语言，构建可搜索语言下拉选择器候选项列表。
///
/// 规则：
/// - 空查询时，若当前代码块已有语言则置顶「清除语言（纯文本）」，随后按预设顺序展示全部常用语言；
/// - 非空查询时，使用 `fuzzy_match_subsequence` 同时对 `lang_id` 与展示名 `label` 打分取最高分，
///   对精确/前缀命中给予加权后按分数降序（同分保留原序）排列；
/// - 若首 token 非空、不含非法反引号 `` ` `` 且不以 `~` 开头，并与所有已命中项的 `lang_id`
///   均不大小写相等，则在末尾追加「使用自定义语言」条目。
pub fn build_code_lang_picker_items(query: &str, current_lang: &str) -> Vec<CodeLangPickerItem> {
    let cur = current_lang.trim();
    let trimmed = query.trim();

    if trimmed.is_empty() {
        let mut items =
            Vec::with_capacity(POPULAR_CODE_LANGUAGES.len() + usize::from(!cur.is_empty()));
        if !cur.is_empty() {
            items.push(CodeLangPickerItem {
                lang_id: String::new(),
                label: "清除语言（纯文本）".to_string(),
                is_clear: true,
                is_custom: false,
                is_current: false,
            });
        }
        for &(lang_id, label) in POPULAR_CODE_LANGUAGES {
            items.push(CodeLangPickerItem {
                lang_id: lang_id.to_string(),
                label: label.to_string(),
                is_clear: false,
                is_custom: false,
                is_current: !cur.is_empty() && lang_id.eq_ignore_ascii_case(cur),
            });
        }
        return items;
    }

    let trimmed_lower = trimmed.to_lowercase();
    let mut scored: Vec<(i32, usize, CodeLangPickerItem)> = Vec::new();
    for (orig_ix, &(lang_id, label)) in POPULAR_CODE_LANGUAGES.iter().enumerate() {
        let id_score = fuzzy_match_subsequence(trimmed, lang_id).map(|m| m.score);
        let label_score = fuzzy_match_subsequence(trimmed, label).map(|m| m.score);
        let Some(base_score) = (match (id_score, label_score) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }) else {
            continue;
        };

        // 精确命中与前缀命中适度加权，保证键入 "rust"/"ts"/"py" 时最相关语言稳居最前。
        let bonus = if lang_id.eq_ignore_ascii_case(trimmed) {
            10_000
        } else if label.eq_ignore_ascii_case(trimmed) {
            8_000
        } else if lang_id.to_lowercase().starts_with(&trimmed_lower) {
            2_000
        } else if label.to_lowercase().starts_with(&trimmed_lower) {
            1_000
        } else {
            0
        };

        scored.push((
            base_score + bonus,
            orig_ix,
            CodeLangPickerItem {
                lang_id: lang_id.to_string(),
                label: label.to_string(),
                is_clear: false,
                is_custom: false,
                is_current: !cur.is_empty() && lang_id.eq_ignore_ascii_case(cur),
            },
        ));
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut items: Vec<CodeLangPickerItem> = scored.into_iter().map(|(_, _, item)| item).collect();

    let custom_token = trimmed.split_whitespace().next().unwrap_or("");
    if !custom_token.is_empty()
        && !custom_token.contains('`')
        && !custom_token.starts_with('~')
        && !items
            .iter()
            .any(|item| item.lang_id.eq_ignore_ascii_case(custom_token))
        && !POPULAR_CODE_LANGUAGES
            .iter()
            .any(|&(lang_id, _)| lang_id.eq_ignore_ascii_case(custom_token))
    {
        items.push(CodeLangPickerItem {
            lang_id: custom_token.to_string(),
            label: format!("使用自定义语言：`{custom_token}`"),
            is_clear: false,
            is_custom: true,
            is_current: !cur.is_empty() && custom_token.eq_ignore_ascii_case(cur),
        });
    }

    items
}

/// 标题 `Hx` 级别选择器的单个选项元数据。
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeadingPickerItem {
    /// 目标级别：`1..=6` 对应 `H1`–`H6`，`0` 对应普通正文段落。
    pub level: u8,
    /// 左侧紧凑徽标文字（`H1`..`H6` 或 `¶`）。
    pub badge: &'static str,
    /// 选项中文名称。
    pub label: &'static str,
    /// 右侧平台自适应快捷键提示。
    pub shortcut: ShortcutHint,
}

/// 标题级别选择器的固定有序选项列表（`H1`–`H6` + `正文段落`）。
pub(crate) const HEADING_PICKER_ITEMS: [HeadingPickerItem; 7] = [
    HeadingPickerItem {
        level: 1,
        badge: "H1",
        label: "一级标题",
        shortcut: ShortcutHint::Heading1,
    },
    HeadingPickerItem {
        level: 2,
        badge: "H2",
        label: "二级标题",
        shortcut: ShortcutHint::Heading2,
    },
    HeadingPickerItem {
        level: 3,
        badge: "H3",
        label: "三级标题",
        shortcut: ShortcutHint::Heading3,
    },
    HeadingPickerItem {
        level: 4,
        badge: "H4",
        label: "四级标题",
        shortcut: ShortcutHint::Heading4,
    },
    HeadingPickerItem {
        level: 5,
        badge: "H5",
        label: "五级标题",
        shortcut: ShortcutHint::Heading5,
    },
    HeadingPickerItem {
        level: 6,
        badge: "H6",
        label: "六级标题",
        shortcut: ShortcutHint::Heading6,
    },
    HeadingPickerItem {
        level: 0,
        badge: "¶",
        label: "正文段落",
        shortcut: ShortcutHint::Paragraph,
    },
];

/// 标题级别选择器键盘输入解析结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeadingPickerKeyAction {
    /// 移动键盘高亮至指定项索引。
    Move(usize),
    /// 直接应用指定级别（`0` = 正文，`1..=6` = `H1`–`H6`）。
    Apply(u8),
    /// 确认应用当前键盘高亮项。
    ConfirmSelected,
    /// 忽略该按键（不吞掉事件，允许如 `Escape` 冒泡）。
    Ignored,
}

/// 将标题级别选择器收到的按键映射为确定动作（纯函数，便于无头测试）。
pub(crate) fn resolve_heading_picker_key(
    key: &str,
    has_cmd_or_ctrl: bool,
    has_alt_or_shift_or_fn: bool,
    selected: usize,
    item_count: usize,
) -> HeadingPickerKeyAction {
    if has_alt_or_shift_or_fn {
        return HeadingPickerKeyAction::Ignored;
    }
    match key {
        "1" => return HeadingPickerKeyAction::Apply(1),
        "2" => return HeadingPickerKeyAction::Apply(2),
        "3" => return HeadingPickerKeyAction::Apply(3),
        "4" => return HeadingPickerKeyAction::Apply(4),
        "5" => return HeadingPickerKeyAction::Apply(5),
        "6" => return HeadingPickerKeyAction::Apply(6),
        "0" => return HeadingPickerKeyAction::Apply(0),
        _ => {}
    }
    if has_cmd_or_ctrl {
        return HeadingPickerKeyAction::Ignored;
    }
    match key {
        "up" => crate::app_state::step_cyclic_selection(selected, item_count, false)
            .map(|(next, _)| HeadingPickerKeyAction::Move(next))
            .unwrap_or(HeadingPickerKeyAction::Ignored),
        "down" => crate::app_state::step_cyclic_selection(selected, item_count, true)
            .map(|(next, _)| HeadingPickerKeyAction::Move(next))
            .unwrap_or(HeadingPickerKeyAction::Ignored),
        "enter" | "space" => HeadingPickerKeyAction::ConfirmSelected,
        _ => HeadingPickerKeyAction::Ignored,
    }
}

fn stat_row(
    label: &'static str,
    val: usize,
    k_col: gpui::Hsla,
    v_col: gpui::Hsla,
) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .justify_between()
        .child(div().text_color(k_col).child(label))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(v_col)
                .child(val.to_string()),
        )
}

/// 判断当前文档是否需要展示顶部外部冲突警示横幅。
fn should_show_conflict_banner(doc: &zeroview_core::Document) -> bool {
    doc.external_conflict && !doc.conflict_banner_dismissed
}

/// 生成两段式删除确认弹窗的平台化文案与高危样式标记。
fn delete_confirm_copy_for_platform(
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
fn close_confirm_copy(scope: &CloseScope, count: usize) -> (&'static str, String) {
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
fn about_shortcut_groups_for_platform(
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

/// 查找条在编辑区相对定位容器内的顶部与右侧内边距（容器已位于标题栏、标签栏与冲突横幅之下）。
const FIND_BAR_TOP_INSET_PX: f32 = 8.0;
const FIND_BAR_RIGHT_INSET_PX: f32 = 24.0;

/// 按匹配字符下标集合将文本切分为 `(子串, 是否高亮)` 连续片段（安全支持 ASCII 与多字节 UTF-8 字符）。
pub(crate) fn split_text_highlight_segments(
    text: &str,
    matched_char_indices: &[usize],
) -> Vec<(String, bool)> {
    if text.is_empty() {
        return Vec::new();
    }
    if matched_char_indices.is_empty() {
        return vec![(text.to_string(), false)];
    }
    let sorted_buf: Vec<usize>;
    let sorted: &[usize] = if matched_char_indices.windows(2).all(|w| w[0] < w[1]) {
        matched_char_indices
    } else {
        let mut buf = matched_char_indices.to_vec();
        buf.sort_unstable();
        buf.dedup();
        sorted_buf = buf;
        &sorted_buf
    };

    let mut segments = Vec::new();
    let mut cur_hl = false;
    let mut seg_start_byte = 0usize;
    let mut m_pos = 0usize;

    for (char_ix, (byte_ix, _)) in text.char_indices().enumerate() {
        while m_pos < sorted.len() && sorted[m_pos] < char_ix {
            m_pos += 1;
        }
        let is_hl = m_pos < sorted.len() && sorted[m_pos] == char_ix;
        if byte_ix == 0 {
            cur_hl = is_hl;
        } else if is_hl != cur_hl {
            segments.push((text[seg_start_byte..byte_ix].to_string(), cur_hl));
            seg_start_byte = byte_ix;
            cur_hl = is_hl;
        }
    }
    if seg_start_byte < text.len() {
        segments.push((text[seg_start_byte..].to_string(), cur_hl));
    }
    segments
}

/// 基于 `split_text_highlight_segments` 生成单行高亮 `StyledText`，保证连贯字距与单行省略号截断。
pub(crate) fn build_highlighted_styled_text(
    text: &str,
    matched_char_indices: &[usize],
    base_font: &Font,
    base_color: Hsla,
    base_weight: FontWeight,
    highlight_color: Hsla,
) -> StyledText {
    let mut normal_font = base_font.clone();
    normal_font.weight = base_weight;
    let mut hl_font = base_font.clone();
    hl_font.weight = FontWeight::SEMIBOLD;

    let segments = split_text_highlight_segments(text, matched_char_indices);
    let runs: Vec<TextRun> = segments
        .into_iter()
        .filter(|(s, _)| !s.is_empty())
        .map(|(seg, hl)| TextRun {
            len: seg.len(),
            font: if hl {
                hl_font.clone()
            } else {
                normal_font.clone()
            },
            color: if hl { highlight_color } else { base_color },
            background_color: None,
            underline: None,
            strikethrough: None,
        })
        .collect();
    let shared: SharedString = text.to_string().into();
    if runs.is_empty() {
        StyledText::new(shared)
    } else {
        StyledText::new(shared).with_runs(runs)
    }
}

/// 生成标签页悬停提示文本：有磁盘路径时显示路径，外部删除或移动后追加警示说明。
fn format_tab_tooltip(path: Option<&std::path::Path>, disk_missing: bool) -> String {
    path.map(|p| {
        if disk_missing {
            format!("{}（磁盘文件已删除或移动）", p.display())
        } else {
            p.display().to_string()
        }
    })
    .unwrap_or_else(|| "尚未保存到磁盘".to_string())
}

/// 编辑器画布右键上下文菜单的动态分区与能力开关（纯函数计算，供 UI 渲染与单元测试共享）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EditorContextMenuSections {
    pub show_link_section: bool,
    pub show_table_section: bool,
    pub show_format_section: bool,
    pub show_block_section: bool,
    /// 只读复制能力（复制 / 复制为纯文本 / 复制为 HTML）。
    pub can_copy: bool,
    /// 剪切写操作能力（要求非只读、有选区且非表格右键）。
    pub can_cut: bool,
    /// 粘贴与粘贴为纯文本写操作能力（要求非只读且非表格右键）。
    pub can_paste: bool,
    pub can_insert_table_row_above: bool,
    pub can_insert_table_row_below: bool,
    pub can_insert_table_col: bool,
    pub can_delete_table_row: bool,
    pub can_delete_table_col: bool,
}

impl EditorContextMenuSections {
    /// 根据右键上下文标志计算动态分区与单项启用状态。
    /// 当 `is_read_only == true`（大文件首屏只读加载态）时，禁用所有写操作，
    /// 仅保留只读能力（打开/复制链接、复制系列及全选）。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_flags(
        has_selection: bool,
        in_code_block: bool,
        has_link: bool,
        has_table: bool,
        table_col_count: usize,
        is_table_header: bool,
        is_read_only: bool,
    ) -> Self {
        let can_edit_table = has_table && !is_read_only;
        Self {
            show_link_section: has_link,
            show_table_section: can_edit_table,
            show_format_section: !in_code_block && !has_table && !is_read_only,
            show_block_section: !has_table && !is_read_only,
            // 表格右键退出内联编辑态，禁用可能静默失效或破坏表首行源码的正文剪贴板项；
            // 大文件只读加载态下允许只读复制但禁用剪切与粘贴。
            can_copy: has_selection && !has_table,
            can_cut: has_selection && !has_table && !is_read_only,
            can_paste: !has_table && !is_read_only,
            can_insert_table_row_above: can_edit_table && !is_table_header,
            can_insert_table_row_below: can_edit_table,
            can_insert_table_col: can_edit_table,
            can_delete_table_row: can_edit_table && !is_table_header,
            can_delete_table_col: can_edit_table && table_col_count > 1,
        }
    }

    /// 从编辑器发出的右键菜单请求快照派生分区与能力开关。
    pub(crate) fn from_request(req: &EditorContextMenuRequest) -> Self {
        Self::from_flags(
            req.has_selection,
            req.in_code_block,
            req.link_url.is_some(),
            req.table_cell.is_some(),
            req.table_col_count,
            req.table_cell.is_some_and(|cell| cell.is_header),
            req.is_read_only,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        EditorContextMenuSections, FIND_BAR_RIGHT_INSET_PX, FIND_BAR_TOP_INSET_PX,
        HEADING_PICKER_ITEMS, HeadingPickerKeyAction, about_shortcut_groups_for_platform,
        build_code_lang_picker_items, close_confirm_copy, delete_confirm_copy_for_platform,
        format_tab_tooltip, resolve_heading_picker_key, should_show_conflict_banner,
        split_text_highlight_segments,
    };
    use crate::app_state::{CloseScope, DeleteConfirm, DeleteConfirmMode};
    use std::path::{Path, PathBuf};
    use zeroview_core::{
        CoalesceKind, DiskProbeResult, DiskStamp, Document, parse_disk_snapshot_bytes,
    };

    #[test]
    fn formats_tab_tooltip_for_normal_missing_and_unnamed_tabs() {
        let path = Path::new("/tmp/notes/demo.md");
        assert_eq!(format_tab_tooltip(Some(path), false), "/tmp/notes/demo.md");
        assert_eq!(
            format_tab_tooltip(Some(path), true),
            "/tmp/notes/demo.md（磁盘文件已删除或移动）"
        );
        assert_eq!(format_tab_tooltip(None, false), "尚未保存到磁盘");
    }

    #[test]
    fn conflict_banner_visibility_tracks_conflict_dismiss_and_resolution() {
        let mut doc = Document::new(1, "hello", Some(PathBuf::from("/tmp/conflict.md")));
        assert!(!should_show_conflict_banner(&doc));

        doc.replace_range(5..5, " local", CoalesceKind::None);
        let snapshot = parse_disk_snapshot_bytes(b"remote disk");
        let _ = doc.apply_disk_probe(DiskProbeResult::Changed {
            stamp: DiskStamp {
                mtime: None,
                len: snapshot.saved_len as u64,
            },
            snapshot: Box::new(snapshot),
        });
        assert!(should_show_conflict_banner(&doc));

        // 暂不处理仅收起当前横幅，但保留 external_conflict 标志。
        doc.conflict_banner_dismissed = true;
        assert!(!should_show_conflict_banner(&doc));
        assert!(doc.external_conflict);

        // 再次检测到外部改动会重新弹出横幅。
        let snapshot2 = parse_disk_snapshot_bytes(b"remote disk v2");
        let _ = doc.apply_disk_probe(DiskProbeResult::Changed {
            stamp: DiskStamp {
                mtime: None,
                len: snapshot2.saved_len as u64,
            },
            snapshot: Box::new(snapshot2),
        });
        assert!(should_show_conflict_banner(&doc));

        // 以本地覆盖保存成功后应自动关闭冲突横幅。
        let payload = doc.prepare_async_save().unwrap();
        doc.finish_async_save(
            payload.revision,
            payload.saved_len,
            payload.saved_hash,
            None,
        );
        assert!(!should_show_conflict_banner(&doc));
        assert!(!doc.external_conflict);

        // 再次进入冲突后强制从磁盘重载，同样应清掉冲突与横幅。
        doc.replace_range(0..0, "edit ", CoalesceKind::None);
        let snapshot3 = parse_disk_snapshot_bytes(b"remote disk v3");
        let _ = doc.apply_disk_probe(DiskProbeResult::Changed {
            stamp: DiskStamp {
                mtime: None,
                len: snapshot3.saved_len as u64,
            },
            snapshot: Box::new(snapshot3),
        });
        assert!(should_show_conflict_banner(&doc));

        let reload_snap = parse_disk_snapshot_bytes(b"remote disk v3");
        doc.force_replace_with_disk_snapshot(None, reload_snap);
        assert!(!should_show_conflict_banner(&doc));
        assert!(!doc.external_conflict);
    }

    #[test]
    fn delete_confirm_copy_renders_trash_and_permanent_fallback_stages() {
        let trash_confirm = DeleteConfirm {
            path: PathBuf::from("/tmp/demo.md"),
            name: "demo.md".to_string(),
            is_dir: false,
            has_dirty_tab: false,
            mode: DeleteConfirmMode::Trash,
        };
        let (title_mac, sub_mac, btn_mac, perm_mac) =
            delete_confirm_copy_for_platform(&trash_confirm, true);
        assert_eq!(title_mac, "移至废纸篓");
        assert!(sub_mac.contains("demo.md"));
        assert!(sub_mac.contains("废纸篓"));
        assert_eq!(btn_mac, "移至废纸篓");
        assert!(!perm_mac);

        let (title_win, sub_win, btn_win, perm_win) =
            delete_confirm_copy_for_platform(&trash_confirm, false);
        assert_eq!(title_win, "移至回收站");
        assert!(sub_win.contains("回收站"));
        assert_eq!(btn_win, "移至回收站");
        assert!(!perm_win);

        let fallback_confirm = DeleteConfirm {
            mode: DeleteConfirmMode::PermanentFallback {
                reason: "网络磁盘不支持系统回收站".to_string(),
            },
            ..trash_confirm
        };
        let (title_fb, sub_fb, btn_fb, perm_fb) =
            delete_confirm_copy_for_platform(&fallback_confirm, true);
        assert_eq!(title_fb, "无法移至回收站");
        assert!(sub_fb.contains("网络磁盘不支持系统回收站"));
        assert!(sub_fb.contains("demo.md"));
        assert!(sub_fb.contains("无法撤销"));
        assert_eq!(btn_fb, "确认永久删除");
        assert!(perm_fb);
    }

    #[test]
    fn about_shortcut_groups_cover_four_sections_and_adapt_to_platform() {
        let mac_groups = about_shortcut_groups_for_platform(true);
        let win_groups = about_shortcut_groups_for_platform(false);

        let mac_titles: Vec<&str> = mac_groups.iter().map(|(t, _)| *t).collect();
        let win_titles: Vec<&str> = win_groups.iter().map(|(t, _)| *t).collect();
        assert_eq!(
            mac_titles,
            vec!["文件与窗口", "编辑与导航", "段落与格式", "视图与模式"]
        );
        assert_eq!(win_titles, mac_titles);

        let mac_keys: Vec<&str> = mac_groups
            .iter()
            .flat_map(|(_, items)| items.iter().map(|(_, k)| k.as_str()))
            .collect();
        assert!(!mac_keys.iter().any(|k| k.contains("Ctrl+")));
        assert!(mac_keys.iter().any(|k| k.contains("⌘⌥F")));
        assert!(mac_keys.iter().any(|k| k.contains("⌘G")));
        assert!(mac_keys.iter().any(|k| k.contains("⌘⇧F")));
        assert!(mac_keys.iter().any(|k| k.contains("⌘⇧`")));
        assert!(mac_keys.iter().any(|k| k.contains("⌘M")));
        assert!(mac_keys.iter().any(|k| k.contains("⌘⌫")));

        let win_keys: Vec<&str> = win_groups
            .iter()
            .flat_map(|(_, items)| items.iter().map(|(_, k)| k.as_str()))
            .collect();
        assert!(!win_keys.iter().any(|k| k.contains('⌘')));
        assert!(win_keys.iter().any(|k| k.contains("Ctrl+H")));
        assert!(win_keys.iter().any(|k| k.contains("F3")));
        assert!(win_keys.iter().any(|k| k.contains("Ctrl+Shift+F")));
        assert!(win_keys.iter().any(|k| k.contains("Ctrl+`")));
        assert!(win_keys.iter().any(|k| k.contains("Ctrl+Y")));
        assert!(!win_groups[0].1.iter().any(|(d, _)| *d == "最小化窗口"));
    }

    #[test]
    fn close_confirm_copy_distinguishes_window_and_quit_scopes() {
        let (lbl_win, sub_win) = close_confirm_copy(&CloseScope::Window, 1);
        assert_eq!(lbl_win, "关闭");
        assert!(sub_win.starts_with("关闭前"));

        let (lbl_quit, sub_quit) = close_confirm_copy(&CloseScope::Quit, 2);
        assert_eq!(lbl_quit, "退出");
        assert!(sub_quit.starts_with("退出前有 2 个文档"));
    }

    #[test]
    fn find_bar_relative_insets_stay_positive_and_compact() {
        const {
            assert!(FIND_BAR_TOP_INSET_PX > 0.0 && FIND_BAR_TOP_INSET_PX <= 16.0);
            assert!(FIND_BAR_RIGHT_INSET_PX > 0.0 && FIND_BAR_RIGHT_INSET_PX <= 32.0);
        }
    }

    #[test]
    fn highlight_segments_split_ascii_and_cjk_matched_indices() {
        let segs = split_text_highlight_segments("工作笔记.md", &[2, 3]);
        assert_eq!(
            segs,
            vec![
                ("工作".to_string(), false),
                ("笔记".to_string(), true),
                (".md".to_string(), false),
            ]
        );
        assert_eq!(
            split_text_highlight_segments("abc", &[2, 0, 2, 99]),
            vec![
                ("a".to_string(), true),
                ("b".to_string(), false),
                ("c".to_string(), true),
            ]
        );
        assert!(split_text_highlight_segments("", &[0]).is_empty());
        assert_eq!(
            split_text_highlight_segments("notes.md", &[]),
            vec![("notes.md".to_string(), false)]
        );
    }

    #[test]
    fn editor_context_menu_sections_adapt_to_link_table_code_and_selection() {
        // 正文无选区：隐藏链接/表格区，显示格式/段落区，禁用复制剪切、允许粘贴
        let normal =
            EditorContextMenuSections::from_flags(false, false, false, false, 0, false, false);
        assert!(!normal.show_link_section);
        assert!(!normal.show_table_section);
        assert!(normal.show_format_section);
        assert!(normal.show_block_section);
        assert!(!normal.can_copy);
        assert!(!normal.can_cut);
        assert!(normal.can_paste);
        assert!(!normal.can_insert_table_row_above);
        assert!(!normal.can_insert_table_row_below);
        assert!(!normal.can_insert_table_col);
        assert!(!normal.can_delete_table_row);
        assert!(!normal.can_delete_table_col);

        // 代码块内有选区：隐藏行内格式区，保留段落区与剪贴板读写
        let in_code =
            EditorContextMenuSections::from_flags(true, true, false, false, 0, false, false);
        assert!(!in_code.show_link_section);
        assert!(!in_code.show_table_section);
        assert!(!in_code.show_format_section);
        assert!(in_code.show_block_section);
        assert!(in_code.can_copy);
        assert!(in_code.can_cut);
        assert!(in_code.can_paste);

        // 表格表头且仅 1 列：不可上方插行、不可删表头、不可删唯一列，且不放行会误改整表的正文剪贴板写操作
        let table_header =
            EditorContextMenuSections::from_flags(false, false, false, true, 1, true, false);
        assert!(!table_header.show_link_section);
        assert!(table_header.show_table_section);
        assert!(!table_header.can_insert_table_row_above);
        assert!(table_header.can_insert_table_row_below);
        assert!(table_header.can_insert_table_col);
        assert!(!table_header.can_delete_table_row);
        assert!(!table_header.can_delete_table_col);
        assert!(!table_header.show_format_section);
        assert!(!table_header.show_block_section);
        assert!(!table_header.can_copy);
        assert!(!table_header.can_cut);
        assert!(!table_header.can_paste);

        // 表格数据行 3 列 + 链接：同时显示链接区与表格区，全部表格增删操作可用
        let table_body =
            EditorContextMenuSections::from_flags(true, false, true, true, 3, false, false);
        assert!(table_body.show_link_section);
        assert!(table_body.show_table_section);
        assert!(table_body.can_insert_table_row_above);
        assert!(table_body.can_insert_table_row_below);
        assert!(table_body.can_insert_table_col);
        assert!(table_body.can_delete_table_row);
        assert!(table_body.can_delete_table_col);
        assert!(!table_body.show_format_section);
        assert!(!table_body.show_block_section);
        assert!(!table_body.can_copy);
        assert!(!table_body.can_cut);
        assert!(!table_body.can_paste);

        // 大文件只读加载态（正文有选区 + 链接）：仅保留链接操作与只读复制，禁用一切写操作
        let readonly_text =
            EditorContextMenuSections::from_flags(true, false, true, false, 0, false, true);
        assert!(readonly_text.show_link_section);
        assert!(!readonly_text.show_table_section);
        assert!(!readonly_text.show_format_section);
        assert!(!readonly_text.show_block_section);
        assert!(readonly_text.can_copy);
        assert!(!readonly_text.can_cut);
        assert!(!readonly_text.can_paste);

        // 大文件只读加载态（表格数据行 3 列 + 链接）：保留链接只读操作，隐藏并禁用全部表格写操作
        let readonly_table =
            EditorContextMenuSections::from_flags(false, false, true, true, 3, false, true);
        assert!(readonly_table.show_link_section);
        assert!(!readonly_table.show_table_section);
        assert!(!readonly_table.can_insert_table_row_above);
        assert!(!readonly_table.can_insert_table_row_below);
        assert!(!readonly_table.can_insert_table_col);
        assert!(!readonly_table.can_delete_table_row);
        assert!(!readonly_table.can_delete_table_col);
        assert!(!readonly_table.show_format_section);
        assert!(!readonly_table.show_block_section);
        assert!(!readonly_table.can_copy);
        assert!(!readonly_table.can_cut);
        assert!(!readonly_table.can_paste);

        // 验证 from_request 与 from_flags 完全一致
        let req_header = crate::editor_view::EditorContextMenuRequest {
            position: gpui::point(gpui::px(120.0), gpui::px(80.0)),
            has_selection: false,
            in_code_block: false,
            is_read_only: false,
            is_paragraph: false,
            link_url: None,
            table_cell: Some(crate::editor_view::ActiveTableCell {
                block_ix: 0,
                is_header: true,
                row_ix: 0,
                col_ix: 0,
            }),
            table_col_count: 1,
            heading_level: None,
            in_blockquote: false,
            in_list: false,
        };
        assert_eq!(
            EditorContextMenuSections::from_request(&req_header),
            table_header
        );

        let req_body = crate::editor_view::EditorContextMenuRequest {
            position: gpui::point(gpui::px(160.0), gpui::px(140.0)),
            has_selection: true,
            in_code_block: false,
            is_read_only: false,
            is_paragraph: false,
            link_url: Some("https://zeroview.dev".to_string()),
            table_cell: Some(crate::editor_view::ActiveTableCell {
                block_ix: 0,
                is_header: false,
                row_ix: 1,
                col_ix: 2,
            }),
            table_col_count: 3,
            heading_level: None,
            in_blockquote: false,
            in_list: false,
        };
        assert_eq!(
            EditorContextMenuSections::from_request(&req_body),
            table_body
        );

        let req_readonly = crate::editor_view::EditorContextMenuRequest {
            position: gpui::point(gpui::px(90.0), gpui::px(60.0)),
            has_selection: true,
            in_code_block: false,
            is_read_only: true,
            is_paragraph: true,
            link_url: Some("https://zeroview.dev".to_string()),
            table_cell: None,
            table_col_count: 0,
            heading_level: None,
            in_blockquote: false,
            in_list: false,
        };
        assert_eq!(
            EditorContextMenuSections::from_request(&req_readonly),
            readonly_text
        );
    }

    #[test]
    fn code_lang_picker_items_fuzzy_filter_custom_entry_and_clear_option() {
        // 1. 空查询 + 当前有语言 -> 置顶提供清除项，并标注当前语言（大小写不敏感）
        let empty_with_cur = build_code_lang_picker_items("", "RUST");
        assert!(
            empty_with_cur
                .first()
                .is_some_and(|i| i.is_clear && i.lang_id.is_empty() && !i.is_custom)
        );
        assert!(
            empty_with_cur
                .iter()
                .any(|i| i.lang_id == "rust" && i.is_current && !i.is_clear && !i.is_custom)
        );
        assert!(empty_with_cur.iter().any(|i| i.lang_id == "typescript"));

        // 2. 空查询 + 当前无语言（或纯空白） -> 不显示多余清除项，且不生成自定义项
        let empty_no_cur = build_code_lang_picker_items("", "");
        assert!(!empty_no_cur.iter().any(|i| i.is_clear || i.is_custom));
        assert!(!empty_no_cur.is_empty());
        let ws_only = build_code_lang_picker_items("   \t ", "   ");
        assert!(!ws_only.iter().any(|i| i.is_clear || i.is_custom));
        assert_eq!(ws_only.len(), empty_no_cur.len());

        // 3. 模糊搜索 "ts" -> 命中 TypeScript 与 TSX，不含清除项
        let ts_items = build_code_lang_picker_items("ts", "rust");
        assert!(!ts_items.iter().any(|i| i.is_clear));
        assert!(ts_items.iter().any(|i| i.lang_id == "typescript"));
        assert!(ts_items.iter().any(|i| i.lang_id == "tsx"));

        // 4. 输入未知自定义语言 "wgsl" -> 追加自定义语言条目
        let custom = build_code_lang_picker_items("wgsl", "");
        assert!(
            custom
                .iter()
                .any(|i| i.is_custom && !i.is_clear && i.lang_id == "wgsl")
        );

        // 5. 含非法反引号或波浪线开头 -> 不生成非法自定义项
        let bad_tick = build_code_lang_picker_items("foo`bar", "rust");
        assert!(bad_tick.is_empty());
        let triple_tick = build_code_lang_picker_items("```", "rust");
        assert!(triple_tick.is_empty());
        let tilde_start = build_code_lang_picker_items("~~~lang", "rust");
        assert!(!tilde_start.iter().any(|i| i.is_custom));

        // 6. 精确匹配已有语言（含大小写变体） -> 不重复追加自定义项
        let exact_rust = build_code_lang_picker_items("rust", "");
        assert_eq!(exact_rust.first().map(|i| i.lang_id.as_str()), Some("rust"));
        assert!(!exact_rust.iter().any(|i| i.is_custom));
        let exact_upper = build_code_lang_picker_items("RUST", "rust");
        assert_eq!(
            exact_upper.first().map(|i| i.lang_id.as_str()),
            Some("rust")
        );
        assert!(!exact_upper.iter().any(|i| i.is_custom));

        // 7. 带尾随词且首 token 已属内置常用语言（如 "rust foo"）-> 不误产出自定义语言项
        let trailing_known = build_code_lang_picker_items("rust foo", "");
        assert!(!trailing_known.iter().any(|i| i.is_custom));
        let trailing_known_upper = build_code_lang_picker_items("RUST extra", "");
        assert!(!trailing_known_upper.iter().any(|i| i.is_custom));
    }

    #[test]
    fn heading_picker_key_resolution_handles_digits_navigation_confirm_and_modifiers() {
        let count = HEADING_PICKER_ITEMS.len();
        assert_eq!(count, 7);

        // 数字 1..=6 与 0 无论单按还是配 Cmd/Ctrl 均直达对应级别
        assert_eq!(
            resolve_heading_picker_key("1", false, false, 0, count),
            HeadingPickerKeyAction::Apply(1)
        );
        assert_eq!(
            resolve_heading_picker_key("6", true, false, 0, count),
            HeadingPickerKeyAction::Apply(6)
        );
        assert_eq!(
            resolve_heading_picker_key("0", false, false, 2, count),
            HeadingPickerKeyAction::Apply(0)
        );
        assert_eq!(
            resolve_heading_picker_key("0", true, false, 2, count),
            HeadingPickerKeyAction::Apply(0)
        );

        // 带 Alt / Shift / Fn 修饰键一律忽略（避免误吃 Shift+1 等符号键）
        assert_eq!(
            resolve_heading_picker_key("1", false, true, 0, count),
            HeadingPickerKeyAction::Ignored
        );
        assert_eq!(
            resolve_heading_picker_key("up", false, true, 0, count),
            HeadingPickerKeyAction::Ignored
        );

        // 上下键支持首尾循环，但带 Cmd/Ctrl 时不劫持
        assert_eq!(
            resolve_heading_picker_key("up", false, false, 0, count),
            HeadingPickerKeyAction::Move(count - 1)
        );
        assert_eq!(
            resolve_heading_picker_key("down", false, false, count - 1, count),
            HeadingPickerKeyAction::Move(0)
        );
        assert_eq!(
            resolve_heading_picker_key("down", false, false, 2, count),
            HeadingPickerKeyAction::Move(3)
        );
        assert_eq!(
            resolve_heading_picker_key("up", true, false, 2, count),
            HeadingPickerKeyAction::Ignored
        );

        // Enter / Space 确认当前高亮项；带 Cmd/Ctrl 忽略
        assert_eq!(
            resolve_heading_picker_key("enter", false, false, 3, count),
            HeadingPickerKeyAction::ConfirmSelected
        );
        assert_eq!(
            resolve_heading_picker_key("space", false, false, 3, count),
            HeadingPickerKeyAction::ConfirmSelected
        );
        assert_eq!(
            resolve_heading_picker_key("enter", true, false, 3, count),
            HeadingPickerKeyAction::Ignored
        );

        // Escape 必须忽略，交由 ZeroViewApp::on_escape 关闭浮层并恢复编辑器焦点
        assert_eq!(
            resolve_heading_picker_key("escape", false, false, 1, count),
            HeadingPickerKeyAction::Ignored
        );
        assert_eq!(
            resolve_heading_picker_key("a", false, false, 1, count),
            HeadingPickerKeyAction::Ignored
        );
    }
}
