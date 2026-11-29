use crate::actions::ToggleSidebar;
use crate::app_state::ZeroViewApp;
use crate::icons::{UiIcon, sidebar_collapse_icon, ui_icon};
use crate::theme_ext::RgbaExt;
use gpui::{Context, FontWeight, InteractiveElement, IntoElement, Window, div, prelude::*, px};
use zeroview_workspace::{SidebarTab, create_markdown_file};

impl ZeroViewApp {
    pub fn render_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = &self.theme.colors;
        let width = self.sidebar_width_clamped(window);

        let (active_path, outline_items, active_outline_idx) =
            if let Some(ed_handle) = self.active_editor() {
                let ed = ed_handle.read(cx);
                (
                    ed.doc.path.clone(),
                    ed.doc.outline.clone(),
                    ed.doc.active_outline(),
                )
            } else {
                (None, Vec::new(), None)
            };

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

        // Typora-style 50/50 Files & Outline tab bar with clean underline
        let header = div()
            .w_full()
            .h(px(36.0))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .border_b_1()
            .border_color(c.border_subtle.gpui())
            .child(
                div()
                    .id("sb-tab-files")
                    .flex_1()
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
                        this.config.sidebar_tab = SidebarTab::Files;
                        let _ = this.config.save();
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("sb-tab-outline")
                    .flex_1()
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
                        let _ = this.config.save();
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
                    .hover(|s| s.bg(c.border_subtle.gpui()).text_color(c.text_primary.gpui()))
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.toggle_sidebar(&ToggleSidebar, w, cx);
                    }))
                    .child(sidebar_collapse_icon(c.text_secondary.gpui())),
            );

        let body: gpui::AnyElement = match self.config.sidebar_tab {
            SidebarTab::Files => {
                if self.workspace_tree.root.is_none() {
                    div()
                        .flex_1()
                        .p_5()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_2p5()
                        .child(
                            div()
                                .text_xs()
                                .text_color(c.text_muted.gpui())
                                .child("尚未打开文件夹"),
                        )
                        .child(
                            div()
                                .id("sb-empty-open-folder")
                                .w_full()
                                .py_1p5()
                                .rounded(px(4.0))
                                .bg(c.editor_bg.gpui())
                                .border_1()
                                .border_color(c.border.gpui())
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap_1p5()
                                .text_xs()
                                .text_color(c.text_primary.gpui())
                                .cursor_pointer()
                                .hover(|s| s.border_color(c.accent.gpui()))
                                .child(ui_icon(UiIcon::FolderOpen, 13.5, c.text_primary.gpui()))
                                .child("打开文件夹...")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.prompt_open_folder(window, cx);
                                })),
                        )
                        .child(
                            div()
                                .id("sb-empty-open-file")
                                .w_full()
                                .py_1p5()
                                .rounded(px(4.0))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap_1p5()
                                .text_xs()
                                .text_color(c.text_secondary.gpui())
                                .cursor_pointer()
                                .hover(|s| s.bg(c.border_subtle.gpui()))
                                .child(ui_icon(UiIcon::FileText, 13.5, c.text_secondary.gpui()))
                                .child("打开 Markdown 文件...")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.prompt_open_file(window, cx);
                                })),
                        )
                        .into_any_element()
                } else {
                    let nodes = self.workspace_tree.visible_nodes.clone();
                    let folder_name = self
                        .workspace_tree
                        .root
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .and_then(|s| s.to_str())
                        .unwrap_or("Workspace")
                        .to_string();

                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id("sb-files-scroll")
                                .flex_1()
                                .overflow_y_scroll()
                                .py_1p5()
                                .px_1()
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .children(nodes.into_iter().enumerate().map(|(ix, node)| {
                                    let selected = active_path.as_ref() == Some(&node.path);
                                    let indent = px((node.depth as f32) * 14.0 + 10.0);
                                    let path_clone = node.path.clone();
                                    let is_dir = node.is_dir;
                                    let cloud_offline = node.is_cloud_offline;
                                    let icon_col = if selected {
                                        c.accent.gpui()
                                    } else {
                                        c.text_muted.gpui()
                                    };

                                    div()
                                        .id(("sb-node", ix))
                                        .w_full()
                                        .pl(indent)
                                        .pr_2()
                                        .py(px(5.0))
                                        .rounded(px(4.0))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_1p5()
                                        .text_xs()
                                        .cursor_pointer()
                                        .bg(if selected {
                                            c.border_subtle.gpui()
                                        } else {
                                            gpui::transparent_black()
                                        })
                                        .when(selected, |d| d.font_weight(FontWeight::MEDIUM))
                                        .text_color(if selected {
                                            c.text_primary.gpui()
                                        } else if cloud_offline {
                                            c.text_muted.gpui()
                                        } else {
                                            c.text_secondary.gpui()
                                        })
                                        .hover(|s| s.bg(c.border_subtle.gpui()))
                                        .when(is_dir, |d| {
                                            d.child(ui_icon(
                                                if node.expanded {
                                                    UiIcon::ChevronDown
                                                } else {
                                                    UiIcon::ChevronRight
                                                },
                                                11.0,
                                                c.text_muted.gpui(),
                                            ))
                                            .child(ui_icon(
                                                if node.expanded {
                                                    UiIcon::FolderOpen
                                                } else {
                                                    UiIcon::Folder
                                                },
                                                13.0,
                                                icon_col,
                                            ))
                                        })
                                        .when(!is_dir, |d| {
                                            d.child(div().w(px(11.0)).flex_shrink_0())
                                                .child(ui_icon(UiIcon::FileText, 13.0, icon_col))
                                        })
                                        .child(div().flex_1().truncate().child(node.name))
                                        .when(cloud_offline && !is_dir, |d| {
                                            d.child(ui_icon(UiIcon::Cloud, 12.5, c.text_muted.gpui()))
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if is_dir {
                                                this.workspace_tree.toggle_dir(&path_clone);
                                                cx.notify();
                                            } else {
                                                this.open_path(path_clone.clone(), window, cx);
                                            }
                                        }))
                                })),
                        )
                        .child(
                            div()
                                .h(px(32.0))
                                .px_2p5()
                                .border_t_1()
                                .border_color(c.border_subtle.gpui())
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .text_xs()
                                .text_color(c.text_muted.gpui())
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_1p5()
                                        .child(ui_icon(UiIcon::FolderOpen, 13.0, c.text_muted.gpui()))
                                        .child(div().flex_1().truncate().child(folder_name)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_1p5()
                                        .flex_shrink_0()
                                        .child(
                                            div()
                                                .id("sb-ft-new")
                                                .w(px(24.0))
                                                .h(px(22.0))
                                                .rounded(px(4.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(|s| {
                                                    s.bg(c.border_subtle.gpui())
                                                        .text_color(c.text_primary.gpui())
                                                })
                                                .child(ui_icon(
                                                    UiIcon::FilePlus,
                                                    13.5,
                                                    c.text_secondary.gpui(),
                                                ))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    if let Some(root) = this.workspace_tree.root.clone() {
                                                        for i in 1..999 {
                                                            let name = if i == 1 {
                                                                "Note.md".to_string()
                                                            } else {
                                                                format!("Note-{i}.md")
                                                            };
                                                            if let Ok(path) = create_markdown_file(&root, &name) {
                                                                this.workspace_tree.refresh();
                                                                this.open_path(path, window, cx);
                                                                this.notify_toast(format!("Created {name}"), cx);
                                                                return;
                                                            }
                                                        }
                                                    }
                                                })),
                                        )
                                        .child(
                                            div()
                                                .id("sb-ft-folder")
                                                .h(px(22.0))
                                                .px_2()
                                                .rounded(px(4.0))
                                                .border_1()
                                                .border_color(c.border.gpui())
                                                .bg(c.editor_bg.gpui().opacity(0.65))
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap_1()
                                                .text_color(c.text_secondary.gpui())
                                                .cursor_pointer()
                                                .hover(|s| {
                                                    s.bg(c.border_subtle.gpui())
                                                        .text_color(c.text_primary.gpui())
                                                })
                                                .child(ui_icon(
                                                    UiIcon::FolderOpen,
                                                    12.5,
                                                    c.text_secondary.gpui(),
                                                ))
                                                .child("打开")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.prompt_open_folder(window, cx);
                                                })),
                                        ),
                                ),
                        )
                        .into_any_element()
                }
            }
            SidebarTab::Outline => {
                if outline_items.is_empty() {
                    div()
                        .flex_1()
                        .p_5()
                        .text_xs()
                        .text_color(c.text_muted.gpui())
                        .child("当前文档暂无标题")
                        .into_any_element()
                } else {
                    div()
                        .id("sb-outline-scroll")
                        .flex_1()
                        .overflow_y_scroll()
                        .py_2()
                        .px_1p5()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .children(outline_items.into_iter().enumerate().map(|(ix, item)| {
                            let active = active_outline_idx == Some(ix);
                            let indent = px((item.level.saturating_sub(1) as f32) * 12.0 + 8.0);
                            let byte_offset = item.byte_offset;
                            div()
                                .id(("sb-outline-item", ix))
                                .w_full()
                                .flex_shrink_0()
                                .pl(indent)
                                .pr_2()
                                .py(px(4.0))
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .text_xs()
                                .font_weight(if active || item.level == 1 {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .when(active, |d| d.border_l_2().border_color(c.accent.gpui()))
                                .text_color(if active {
                                    c.accent.gpui()
                                } else {
                                    c.text_secondary.gpui()
                                })
                                .hover(|s| s.bg(c.border_subtle.gpui()).text_color(c.text_primary.gpui()))
                                .child(div().w_full().truncate().child(item.title))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(ed) = this.active_editor() {
                                        ed.update(cx, |e, cx| e.jump_to_byte(byte_offset, cx));
                                        this.focus_active_editor(window, cx);
                                        cx.notify();
                                    }
                                }))
                        }))
                        .into_any_element()
                }
            }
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
}
