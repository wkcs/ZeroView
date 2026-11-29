use crate::actions::*;
use crate::app_state::{ActivePopover, ZeroViewApp};
use crate::icons::{UiIcon, sidebar_toggle_icon, ui_icon};
use crate::theme_ext::RgbaExt;
use gpui::{
    Context, FontWeight, InteractiveElement, IntoElement, MouseButton, Window, WindowControlArea,
    div, prelude::*, px,
};
use zeroview_core::ViewMode;
use zeroview_export::PandocFormat;
use zeroview_theme::all_themes;
use zeroview_workspace::{AppConfig, search_markdown_files};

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

        let mut bar = div()
            .id("titlebar")
            .w_full()
            .h(px(32.0))
            .flex_shrink_0()
            .bg(c.titlebar_bg.gpui())
            .flex()
            .flex_row()
            .items_center()
            .when(cfg!(target_os = "macos"), |d| d.pl(px(72.0)))
            .child(
                // Typora hamburger menu button — isolated from window drag region so clicks always fire!
                div()
                    .id("tb-hamburger")
                    .group("tb-hb")
                    .w(px(36.0))
                    .h(px(32.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(c.border_subtle.gpui()))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_popover(ActivePopover::MainMenu, cx);
                    }))
                    .child(
                        ui_icon(UiIcon::Menu, 15.0, c.text_secondary.gpui())
                            .group_hover("tb-hb", |s| s.text_color(c.text_primary.gpui())),
                    ),
            )
            .child(drag_region("drag-left"))
            .child({
                let title_el = div()
                    .id("tb-title")
                    .px_2()
                    .h_full()
                    .flex()
                    .items_center()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c.text_secondary.gpui())
                    .child(doc_title);
                #[cfg(target_os = "windows")]
                {
                    title_el.window_control_area(WindowControlArea::Drag)
                }
                #[cfg(not(target_os = "windows"))]
                {
                    title_el.on_mouse_down(MouseButton::Left, |ev, window, _| {
                        if ev.click_count >= 2 {
                            window.zoom_window();
                        } else {
                            window.start_window_move();
                        }
                    })
                }
            })
            .child(drag_region("drag-right"));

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
            let close_btn = close_btn.on_click(|_, window, _| window.remove_window());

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
        let tabs_meta: Vec<(usize, String, bool)> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(ix, ed_handle)| {
                let ed = ed_handle.read(cx);
                (ix, ed.doc.title(), ed.doc.dirty)
            })
            .collect();

        div()
            .w_full()
            .h(px(28.0))
            .flex_shrink_0()
            .bg(c.sidebar_bg.gpui())
            .border_b_1()
            .border_color(c.border_subtle.gpui())
            .flex()
            .flex_row()
            .items_end()
            .px_2()
            .gap(px(2.0))
            .overflow_x_hidden()
            .children(tabs_meta.into_iter().map(|(ix, title, dirty)| {
                let is_active = ix == self.active_tab;
                div()
                    .id(("doc-tab", ix))
                    .h(px(25.0))
                    .px_3()
                    .rounded_t(px(4.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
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
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.switch_tab(ix, window, cx);
                    }))
                    .child(if dirty {
                        format!("{title} •")
                    } else {
                        title
                    })
                    .child(
                        div()
                            .id(("tab-close", ix))
                            .w(px(16.0))
                            .h(px(16.0))
                            .rounded(px(3.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(c.border_subtle.gpui()))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_tab(ix, window, cx);
                            }))
                            .child(ui_icon(UiIcon::Close, 10.5, c.text_muted.gpui())),
                    )
            }))
            .child(
                div()
                    .id("tab-new")
                    .w(px(24.0))
                    .h(px(24.0))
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
            .h(px(24.0))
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
                        let icon_col = if self.config.show_sidebar {
                            c.accent.gpui()
                        } else {
                            c.text_muted.gpui()
                        };
                        self.status_pill(
                            "sb-toggle",
                            sidebar_toggle_icon(self.config.show_sidebar, icon_col),
                            self.config.show_sidebar,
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
                        self.status_pill(
                            "src-toggle",
                            ui_icon(UiIcon::SourceCode, 14.0, src_col),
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
                        ))
                    })
                    .when(self.config.typewriter_mode, |d| {
                        d.child(self.status_pill(
                            "tw-ind",
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .child(ui_icon(UiIcon::Typewriter, 12.0, c.accent.gpui()))
                                .child("打字机"),
                            true,
                            cx,
                            |this, w, cx| this.toggle_typewriter_mode(&ToggleTypewriterMode, w, cx),
                        ))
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
                            .hover(|s| s.bg(c.border_subtle.gpui()).text_color(c.text_primary.gpui()))
                            .cursor_pointer()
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
                            .hover(|s| s.bg(c.border_subtle.gpui()).text_color(c.text_primary.gpui()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_popover(ActivePopover::WordCount, cx);
                            }))
                            .child(format!("{words} 字 · {lines} 行")),
                    ),
            )
    }

    pub fn render_find_bar(&self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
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

        div()
            .absolute()
            .top(px(38.0))
            .right(px(24.0))
            .w(px(400.0))
            .p_2()
            .rounded(px(6.0))
            .bg(c.popup_bg.gpui())
            .border_1()
            .border_color(c.border.gpui())
            .shadow_md()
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
                            .flex_1()
                            .px_2()
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .bg(c.editor_bg.gpui())
                            .border_1()
                            .border_color(c.border.gpui())
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .child(ui_icon(UiIcon::Search, 12.5, c.text_muted.gpui()))
                            .child(div().flex_1().min_w_0().child(self.find_input.clone())),
                    )
                    .child(self.flag_btn("f-case", "Aa", self.find_options.case_sensitive, cx, |o| {
                        o.case_sensitive = !o.case_sensitive;
                    }))
                    .child(self.flag_btn("f-word", "\\b", self.find_options.whole_word, cx, |o| {
                        o.whole_word = !o.whole_word;
                    }))
                    .child(self.flag_btn("f-regex", ".*", self.find_options.use_regex, cx, |o| {
                        o.use_regex = !o.use_regex;
                    }))
                    .child(div().text_xs().text_color(c.text_muted.gpui()).px_1().child(match_label))
                    .child(self.icon_btn("f-prev", UiIcon::ArrowUp, 12.5, cx, |this, cx| {
                        this.find_prev(cx);
                    }))
                    .child(self.icon_btn("f-next", UiIcon::ArrowDown, 12.5, cx, |this, cx| {
                        this.find_next(cx);
                    }))
                    .child(self.icon_btn("f-close", UiIcon::Close, 11.5, cx, |this, cx| {
                        this.show_find_bar = false;
                        this.clear_find_highlights(cx);
                    })),
            )
            .when(self.show_replace_row, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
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
                        .child(self.small_btn("f-rep1", "替换", cx, |this, cx| {
                            this.replace_one(cx);
                        }))
                        .child(self.small_btn("f-repall", "全部", cx, |this, cx| {
                            this.replace_all(cx);
                        })),
                )
            })
    }

    pub fn render_popovers_and_modals(
        &self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let popover = self.active_popover;

        div()
            .when(popover.is_some(), |d| {
                d.child(
                    div()
                        .id("popover-backdrop")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                            this.active_popover = None;
                            cx.notify();
                        })),
                )
            })
            .children(match popover {
                Some(ActivePopover::MainMenu) => {
                    let custom_dir = AppConfig::custom_themes_dir();
                    let themes = all_themes(Some(&custom_dir));
                    let recent = self.config.recent_files.iter().take(3).cloned().collect::<Vec<_>>();
                    let is_source = self
                        .active_editor()
                        .is_some_and(|e| e.read(cx).doc.view_mode == ViewMode::Source);

                    Some(
                        div()
                            .id("main-menu-popover")
                            .absolute()
                            .top(px(34.0))
                            .left(px(6.0))
                            .w(px(272.0))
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
                            .child(self.menu_entry("mm-new", Some(UiIcon::FilePlus), "新建标签页", "Ctrl+N", false, cx, |this, w, cx| {
                                this.new_empty_tab(w, cx);
                            }))
                            .child(self.menu_entry("mm-open", Some(UiIcon::FileOpen), "打开文件...", "Ctrl+O", false, cx, |this, w, cx| {
                                this.prompt_open_file(w, cx);
                            }))
                            .child(self.menu_entry("mm-folder", Some(UiIcon::FolderOpen), "打开文件夹...", "Ctrl+Shift+O", false, cx, |this, w, cx| {
                                this.prompt_open_folder(w, cx);
                            }))
                            .child(self.menu_entry("mm-save", Some(UiIcon::Save), "保存", "Ctrl+S", false, cx, |this, w, cx| {
                                this.save_active(w, cx);
                            }))
                            .child(self.menu_entry("mm-saveas", Some(UiIcon::Save), "另存为...", "Ctrl+Shift+S", false, cx, |this, w, cx| {
                                this.prompt_save_as(w, cx);
                            }))
                            .when(!recent.is_empty(), |d| {
                                let mut sub = d.child(div().h(px(1.0)).my_1().bg(c.border_subtle.gpui()));
                                for (ix, path) in recent.into_iter().enumerate() {
                                    let name = path
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("File")
                                        .to_string();
                                    sub = sub.child(
                                        div()
                                            .id(("mm-rec", ix))
                                            .px_2p5()
                                            .py(px(5.0))
                                            .rounded(px(4.0))
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap_2()
                                            .text_color(c.text_secondary.gpui())
                                            .hover(|s| s.bg(c.accent_soft.gpui()).text_color(c.text_primary.gpui()))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, w, cx| {
                                                this.active_popover = None;
                                                this.open_path(path.clone(), w, cx);
                                            }))
                                            .child(ui_icon(UiIcon::FileText, 13.5, c.text_muted.gpui()))
                                            .child(div().flex_1().truncate().child(format!("打开最近: {name}"))),
                                    );
                                }
                                sub
                            })
                            .child(div().h(px(1.0)).my_1().bg(c.border_subtle.gpui()))
                            .child(self.menu_entry("mm-find", Some(UiIcon::Search), "查找与替换...", "Ctrl+F", false, cx, |this, w, cx| {
                                this.open_find(true, w, cx);
                            }))
                            .child(self.menu_entry("mm-qo", Some(UiIcon::Search), "快速打开...", "Ctrl+P", false, cx, |this, w, cx| {
                                this.show_quick_open = true;
                                w.focus(&this.quick_open_input.read(cx).focus_handle);
                                cx.notify();
                            }))
                            .child(div().h(px(1.0)).my_1().bg(c.border_subtle.gpui()))
                            .child(self.menu_entry(
                                "mm-sb",
                                Some(if self.config.show_sidebar { UiIcon::SidebarClose } else { UiIcon::SidebarOpen }),
                                "侧栏 (文件/大纲)",
                                "Ctrl+Shift+L",
                                self.config.show_sidebar,
                                cx,
                                |this, w, cx| this.toggle_sidebar(&ToggleSidebar, w, cx),
                            ))
                            .child(self.menu_entry(
                                "mm-src",
                                Some(UiIcon::SourceCode),
                                "源代码模式",
                                "Ctrl+/",
                                is_source,
                                cx,
                                |this, w, cx| {
                                    this.toggle_source_mode(&ToggleSourceMode, w, cx);
                                },
                            ))
                            .child(self.menu_entry(
                                "mm-focus",
                                Some(UiIcon::Focus),
                                "专注模式",
                                "F8",
                                self.config.focus_mode,
                                cx,
                                |this, w, cx| this.toggle_focus_mode(&ToggleFocusMode, w, cx),
                            ))
                            .child(self.menu_entry(
                                "mm-tw",
                                Some(UiIcon::Typewriter),
                                "打字机模式",
                                "F9",
                                self.config.typewriter_mode,
                                cx,
                                |this, w, cx| this.toggle_typewriter_mode(&ToggleTypewriterMode, w, cx),
                            ))
                            .child(div().h(px(1.0)).my_1().bg(c.border_subtle.gpui()))
                            .child(self.menu_entry("mm-exp-html", Some(UiIcon::Export), "导出 HTML...", "", false, cx, |this, w, cx| {
                                this.export_html_action(&ExportHtml, w, cx);
                            }))
                            .child(self.menu_entry("mm-exp-pdf", Some(UiIcon::Export), "导出 PDF...", "", false, cx, |this, w, cx| {
                                this.export_pdf_action(&ExportPdf, w, cx);
                            }))
                            .child(self.menu_entry("mm-exp-docx", Some(UiIcon::Export), "导出 Word (.docx)...", "", false, cx, |this, w, cx| {
                                this.export_pandoc_format(PandocFormat::Docx, w, cx);
                            }))
                            .child(div().h(px(1.0)).my_1().bg(c.border_subtle.gpui()))
                            .child(
                                div()
                                    .px_2p5()
                                    .py(px(3.0))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1p5()
                                    .text_color(c.text_muted.gpui())
                                    .child(ui_icon(UiIcon::Palette, 12.5, c.text_muted.gpui()))
                                    .child("主题 (Themes)"),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .gap_1()
                                    .children(themes.into_iter().enumerate().map(|(ix, t)| {
                                        let is_cur = t.id == self.theme.id;
                                        let tid = t.id.clone();
                                        div()
                                            .id(("mm-theme", ix))
                                            .px_2()
                                            .py(px(3.0))
                                            .rounded(px(4.0))
                                            .border_1()
                                            .border_color(if is_cur {
                                                c.accent.gpui()
                                            } else {
                                                c.border_subtle.gpui()
                                            })
                                            .bg(if is_cur {
                                                c.accent_soft.gpui()
                                            } else {
                                                c.editor_bg.gpui()
                                            })
                                            .text_color(if is_cur {
                                                c.accent.gpui()
                                            } else {
                                                c.text_primary.gpui()
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.apply_theme_by_id(&tid, cx);
                                                this.active_popover = None;
                                            }))
                                            .child(t.name)
                                    })),
                            )
                            .child(div().h(px(1.0)).my_1().bg(c.border_subtle.gpui()))
                            .child(self.menu_entry("mm-prefs", Some(UiIcon::Settings), "偏好设置...", "Ctrl+,", false, cx, |this, _, cx| {
                                this.show_preferences = true;
                                cx.notify();
                            }))
                            .into_any_element(),
                    )
                }
                Some(ActivePopover::Themes) => {
                    let custom_dir = AppConfig::custom_themes_dir();
                    let themes = all_themes(Some(&custom_dir));
                    Some(
                        div()
                            .id("theme-popover")
                            .absolute()
                            .bottom(px(28.0))
                            .right(px(90.0))
                            .w(px(196.0))
                            .p_1p5()
                            .rounded(px(6.0))
                            .bg(c.popup_bg.gpui())
                            .border_1()
                            .border_color(c.border.gpui())
                            .shadow_lg()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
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
                            .children(themes.into_iter().enumerate().map(|(ix, t)| {
                                let is_cur = t.id == self.theme.id;
                                let tid = t.id.clone();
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
                                        this.active_popover = None;
                                    }))
                                    .child(t.name)
                                    .when(is_cur, |d| d.child(ui_icon(UiIcon::Check, 12.5, c.accent.gpui())))
                            }))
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
                            .child(stat_row("词数 (Words)", stats.words, c.text_muted.gpui(), c.text_primary.gpui()))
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
                            .child(stat_row("行数", stats.lines, c.text_muted.gpui(), c.text_primary.gpui()))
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
                let query = self.quick_open_input.read(cx).text().to_string();
                let mut candidates = if let Some(root) = &self.workspace_tree.root {
                    search_markdown_files(root, &query, 15)
                } else {
                    self.config
                        .recent_files
                        .iter()
                        .filter(|p| {
                            query.is_empty()
                                || p.to_string_lossy()
                                    .to_ascii_lowercase()
                                    .contains(&query.to_ascii_lowercase())
                        })
                        .take(15)
                        .cloned()
                        .collect()
                };
                if candidates.is_empty() && query.is_empty() {
                    candidates = self.config.recent_files.iter().take(10).cloned().collect();
                }

                d.child(
                    div()
                        .id("quick-open-backdrop")
                        .absolute()
                        .inset_0()
                        .bg(gpui::black().opacity(0.22))
                        .flex()
                        .justify_center()
                        .pt(px(72.0))
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| {
                            this.show_quick_open = false;
                            this.focus_active_editor(w, cx);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .w(px(480.0))
                                .max_h(px(380.0))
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
                                        .child(div().flex_1().min_w_0().child(self.quick_open_input.clone())),
                                )
                                .child(
                                    div()
                                        .id("qo-list-scroll")
                                        .flex_1()
                                        .min_h_0()
                                        .overflow_y_scroll()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .children(candidates.into_iter().enumerate().map(|(ix, p)| {
                                            let label = p
                                                .file_name()
                                                .and_then(|n| n.to_str())
                                                .unwrap_or("File")
                                                .to_string();
                                            let sub = p.to_string_lossy().to_string();
                                            div()
                                                .id(("qo-item", ix))
                                                .px_2()
                                                .py(px(5.0))
                                                .rounded(px(4.0))
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .gap_2()
                                                .text_xs()
                                                .hover(|s| s.bg(c.accent_soft.gpui()))
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.show_quick_open = false;
                                                    this.open_path(p.clone(), window, cx);
                                                }))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(c.text_primary.gpui())
                                                        .child(ui_icon(UiIcon::FileText, 13.0, c.text_muted.gpui()))
                                                        .child(label),
                                                )
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_color(c.text_muted.gpui())
                                                        .child(sub),
                                                )
                                        })),
                                ),
                        ),
                )
            })
            .when(self.show_preferences, |d| {
                d.child(
                    div()
                        .id("prefs-modal")
                        .absolute()
                        .inset_0()
                        .bg(gpui::black().opacity(0.24))
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| {
                            this.show_preferences = false;
                            this.focus_active_editor(w, cx);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .w(px(460.0))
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
                                        .child(self.icon_btn("prefs-close", UiIcon::Close, 13.0, cx, |this, cx| {
                                            this.show_preferences = false;
                                            cx.notify();
                                        })),
                                )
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
                                    "pref-copyimg",
                                    "拖放图片时复制到 ./assets 目录",
                                    self.config.copy_image_on_drop,
                                    cx,
                                    |this| {
                                        this.config.copy_image_on_drop =
                                            !this.config.copy_image_on_drop
                                    },
                                ))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(c.text_muted.gpui())
                                        .child(format!(
                                            "配置路径: {}",
                                            AppConfig::config_file_path().display()
                                        )),
                                ),
                        ),
                )
            })
            .when_some(self.toast.as_ref(), |d, notice| {
                let border_col = if notice.is_error {
                    c.danger.gpui()
                } else {
                    c.border.gpui()
                };
                d.child(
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
                        ),
                )
            })
    }

    fn menu_entry(
        &self,
        id: &'static str,
        icon: Option<UiIcon>,
        label: &'static str,
        shortcut: &'static str,
        checked: bool,
        cx: &Context<Self>,
        handler: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        div()
            .id(id)
            .px_2p5()
            .py(px(5.0))
            .rounded(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .text_color(c.text_primary.gpui())
            .hover(|s| s.bg(c.accent_soft.gpui()))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, w, cx| {
                this.active_popover = None;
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
                            .w(px(15.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when_some(icon, |d, ic| d.child(ui_icon(ic, 13.5, c.text_secondary.gpui()))),
                    )
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1p5()
                    .when(checked, |d| d.child(ui_icon(UiIcon::Check, 12.0, c.accent.gpui())))
                    .when(!shortcut.is_empty(), |d| {
                        d.child(div().text_color(c.text_muted.gpui()).child(shortcut))
                    }),
            )
    }

    fn status_pill(
        &self,
        id: &'static str,
        content: impl IntoElement,
        active: bool,
        cx: &Context<Self>,
        handler: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        div()
            .id(id)
            .h(px(18.0))
            .px_1p5()
            .rounded(px(3.0))
            .flex()
            .items_center()
            .justify_center()
            .when(active, |d| d.bg(c.accent_soft.gpui()).text_color(c.accent.gpui()))
            .hover(|s| s.bg(c.border_subtle.gpui()).text_color(c.text_primary.gpui()))
            .cursor_pointer()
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
    ) -> impl IntoElement {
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
    ) -> impl IntoElement {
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
    ) -> impl IntoElement {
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
}

fn stat_row(label: &'static str, val: usize, k_col: gpui::Hsla, v_col: gpui::Hsla) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .justify_between()
        .child(div().text_color(k_col).child(label))
        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(v_col).child(val.to_string()))
}
