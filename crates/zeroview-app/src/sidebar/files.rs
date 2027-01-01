//! 侧边栏「文件」页签：工作区目录树、拖放移动与内联新建/重命名行渲染。

use crate::actions::{ShortcutHint, shortcut_label};
use crate::app_state::{SidebarDragEntry, SidebarInlineEdit, ZeroViewApp};
use crate::design_tokens::{chrome, icon, radius, surface_hover};
use crate::icons::{UiIcon, ui_icon};
use crate::theme_ext::RgbaExt;
use crate::ui_scale;
use gpui::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, Window, div, prelude::*, px, uniform_list,
};
use zeroview_workspace::can_move_entry;

/// 侧栏底部快捷操作按钮点击回调类型。
type SidebarFooterClickHandler = Box<
    dyn Fn(&mut ZeroViewApp, &gpui::ClickEvent, &mut Window, &mut Context<ZeroViewApp>) + 'static,
>;

/// 侧边栏文件树虚拟列表的轻量行描述，避免对未上屏节点构造 GPUI 元素或克隆路径。
#[derive(Clone, Copy)]
enum SidebarFileRow {
    InlineEdit {
        depth: usize,
        is_dir: bool,
        id: &'static str,
    },
    Node(usize),
}

struct DragEntryPreview {
    name: String,
    is_dir: bool,
    bg: Hsla,
    border: Hsla,
    fg: Hsla,
    accent: Hsla,
}

impl gpui::Render for DragEntryPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py(px(6.0))
            .rounded(px(radius::BUTTON))
            .bg(self.bg)
            .border_1()
            .border_color(self.border)
            .shadow_md()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(self.fg)
            .child(ui_icon(
                if self.is_dir {
                    UiIcon::Folder
                } else {
                    UiIcon::FileText
                },
                icon::MD,
                self.accent,
            ))
            .child(self.name.clone())
    }
}

impl ZeroViewApp {
    pub(super) fn render_sidebar_files_tab(&self, cx: &Context<Self>) -> AnyElement {
        let c = &self.theme.colors;
        // 重命名目标不在工作区内时（例如只单独打开了一个文件），
        // 在侧栏顶部单独渲染一个内联编辑行，避免为它强行打开所在文件夹。
        let external_rename_is_dir = match &self.sidebar.inline_edit {
            Some(SidebarInlineEdit::Rename { target, is_dir })
                if self
                    .workspace
                    .tree
                    .root
                    .as_ref()
                    .is_none_or(|r| !target.starts_with(r)) =>
            {
                Some(*is_dir)
            }
            _ => None,
        };
        if self.workspace.tree.root.is_none() {
            let hover_bg = surface_hover(&self.theme);
            div()
                .flex_1()
                .p_5()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.0))
                .when_some(external_rename_is_dir, |d, is_dir| {
                    d.child(self.render_sidebar_inline_row(0, is_dir, "sb-inline-external", cx))
                })
                .child(
                    div()
                        .text_xs()
                        .text_color(c.text_muted.gpui())
                        .child("尚未打开文件夹"),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id("sb-empty-open-folder")
                                .w_full()
                                .h(px(32.0))
                                .px_3()
                                .rounded(px(radius::BUTTON))
                                .bg(c.editor_bg.gpui())
                                .border_1()
                                .border_color(c.border.gpui())
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap(px(8.0))
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c.text_primary.gpui())
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg).border_color(c.accent.gpui()))
                                .child(ui_icon(
                                    UiIcon::FolderOpen,
                                    icon::MD,
                                    c.text_secondary.gpui(),
                                ))
                                .child("打开文件夹")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.prompt_open_folder(window, cx);
                                })),
                        )
                        .child(
                            div()
                                .id("sb-empty-open-file")
                                .w_full()
                                .h(px(32.0))
                                .px_3()
                                .rounded(px(radius::BUTTON))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap(px(8.0))
                                .text_xs()
                                .text_color(c.text_secondary.gpui())
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg).text_color(c.text_primary.gpui()))
                                .child(ui_icon(
                                    UiIcon::FileOpen,
                                    icon::MD,
                                    c.text_muted.gpui(),
                                ))
                                .child("打开文档")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.prompt_open_file(window, cx);
                                })),
                        ),
                )
                .into_any_element()
        } else {
            let root_path = self.workspace.tree.root.clone();
            let folder_name = root_path
                .as_ref()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or("Workspace")
                .to_string();

            // 只构造轻量行描述符；真正的 GPUI 元素由 uniform_list 仅针对可视区按需生成。
            let nodes_len = self.workspace.tree.visible_nodes.len();
            let mut rows: Vec<SidebarFileRow> = Vec::with_capacity(nodes_len + 2);
            if let Some(is_dir) = external_rename_is_dir {
                rows.push(SidebarFileRow::InlineEdit {
                    depth: 0,
                    is_dir,
                    id: "sb-inline-external",
                });
            }
            if let (Some(root), Some(inline)) =
                (root_path.as_ref(), self.sidebar.inline_edit.as_ref())
            {
                match inline {
                    SidebarInlineEdit::CreateFile { parent_dir } if parent_dir == root => {
                        rows.push(SidebarFileRow::InlineEdit {
                            depth: 0,
                            is_dir: false,
                            id: "sb-inline-root",
                        });
                    }
                    SidebarInlineEdit::CreateFolder { parent_dir } if parent_dir == root => {
                        rows.push(SidebarFileRow::InlineEdit {
                            depth: 0,
                            is_dir: true,
                            id: "sb-inline-root",
                        });
                    }
                    _ => {}
                }
            }

            for (ix, node) in self.workspace.tree.visible_nodes.iter().enumerate() {
                let is_renaming = matches!(
                    &self.sidebar.inline_edit,
                    Some(SidebarInlineEdit::Rename { target, .. }) if target == &node.path
                );
                if is_renaming {
                    rows.push(SidebarFileRow::InlineEdit {
                        depth: node.depth,
                        is_dir: node.is_dir,
                        id: "sb-inline-rename",
                    });
                    continue;
                }
                rows.push(SidebarFileRow::Node(ix));
                if node.is_dir {
                    match &self.sidebar.inline_edit {
                        Some(SidebarInlineEdit::CreateFile { parent_dir })
                            if parent_dir == &node.path =>
                        {
                            rows.push(SidebarFileRow::InlineEdit {
                                depth: node.depth + 1,
                                is_dir: false,
                                id: "sb-inline-sub",
                            });
                        }
                        Some(SidebarInlineEdit::CreateFolder { parent_dir })
                            if parent_dir == &node.path =>
                        {
                            rows.push(SidebarFileRow::InlineEdit {
                                depth: node.depth + 1,
                                is_dir: true,
                                id: "sb-inline-sub",
                            });
                        }
                        _ => {}
                    }
                }
            }

            let row_count = rows.len();
            let active_path = self
                .active_editor()
                .and_then(|ed| ed.read(cx).doc.path.clone());
            let file_list = uniform_list(
                "sb-files-list",
                row_count,
                cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                    let c = &this.theme.colors;
                    let drag_bg = c.popup_bg.gpui();
                    let drag_border = c.accent.gpui();
                    let drag_fg = c.text_primary.gpui();
                    let drag_accent = c.accent.gpui();
                    let accent_soft = c.accent_soft.gpui();
                    let hover_bg = surface_hover(&this.theme);
                    let row_h = ui_scale::metric(chrome::SIDEBAR_ROW_H);
                    let mut items: Vec<AnyElement> =
                        Vec::with_capacity(range.end.saturating_sub(range.start));

                    for row_ix in range {
                        let Some(row_kind) = rows.get(row_ix).copied() else {
                            continue;
                        };
                        match row_kind {
                            SidebarFileRow::InlineEdit { depth, is_dir, id } => {
                                items.push(
                                    div()
                                        .w_full()
                                        .h(row_h)
                                        .px_2()
                                        .flex()
                                        .items_center()
                                        .child(
                                            this.render_sidebar_inline_row(depth, is_dir, id, cx),
                                        )
                                        .into_any_element(),
                                );
                            }
                            SidebarFileRow::Node(ix) => {
                                let Some(node) = this.workspace.tree.visible_nodes.get(ix) else {
                                    continue;
                                };
                                let is_dir = node.is_dir;
                                let selected = active_path.as_ref() == Some(&node.path);
                                let is_selected_dir = is_dir
                                    && this.sidebar.selected_tree_dir.as_ref() == Some(&node.path);
                                let is_hovered =
                                    this.sidebar.hovered_tree_path.as_ref() == Some(&node.path);
                                let indent = px((node.depth as f32) * 16.0 + 8.0);
                                let path_click = node.path.clone();
                                let path_hover = node.path.clone();
                                let path_ctx = node.path.clone();
                                let path_drag = node.path.clone();
                                let name_drag = node.name.clone();
                                let path_drop_check = node.path.clone();
                                let path_drop_exec = node.path.clone();
                                let cloud_offline = node.is_cloud_offline;
                                let icon_col = if selected || is_selected_dir {
                                    c.accent.gpui()
                                } else {
                                    c.text_muted.gpui()
                                };

                                let mut row = div()
                                    .id(("sb-node", ix))
                                    .relative()
                                    .w_full()
                                    .h_full()
                                    .pl(indent)
                                    .pr_2()
                                    .rounded(px(radius::CONTROL))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .text_xs()
                                    .cursor_pointer()
                                    .bg(if selected {
                                        accent_soft
                                    } else if is_selected_dir {
                                        accent_soft.opacity(0.55)
                                    } else {
                                        gpui::transparent_black()
                                    })
                                    .when(selected, |d| {
                                        d.child(
                                            div()
                                                .absolute()
                                                .left_0()
                                                .top(px(4.0))
                                                .bottom(px(4.0))
                                                .w(px(2.0))
                                                .rounded_full()
                                                .bg(c.accent.gpui()),
                                        )
                                    })
                                    .when(selected || is_selected_dir, |d| {
                                        d.font_weight(FontWeight::MEDIUM)
                                    })
                                    .text_color(if selected || is_selected_dir {
                                        c.text_primary.gpui()
                                    } else if cloud_offline {
                                        c.text_muted.gpui()
                                    } else {
                                        c.text_secondary.gpui()
                                    })
                                    .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                        if *hovered {
                                            if this.sidebar.hovered_tree_path.as_ref()
                                                != Some(&path_hover)
                                            {
                                                this.sidebar.hovered_tree_path =
                                                    Some(path_hover.clone());
                                                cx.notify();
                                            }
                                        } else if this.sidebar.hovered_tree_path.as_ref()
                                            == Some(&path_hover)
                                        {
                                            this.sidebar.hovered_tree_path = None;
                                            cx.notify();
                                        }
                                    }))
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            this.open_tree_context_menu(
                                                path_ctx.clone(),
                                                is_dir,
                                                false,
                                                ev.position,
                                                cx,
                                            );
                                        }),
                                    )
                                    .on_drag(
                                        SidebarDragEntry {
                                            path: path_drag,
                                            name: name_drag,
                                            is_dir,
                                        },
                                        move |drag, _, _, cx| {
                                            let name = drag.name.clone();
                                            let is_dir = drag.is_dir;
                                            cx.new(|_| DragEntryPreview {
                                                name,
                                                is_dir,
                                                bg: drag_bg,
                                                border: drag_border,
                                                fg: drag_fg,
                                                accent: drag_accent,
                                            })
                                        },
                                    )
                                    .when(is_dir, |d| {
                                        d.can_drop(move |val, _, _| {
                                            val.downcast_ref::<SidebarDragEntry>().is_some_and(
                                                |e| {
                                                    can_move_entry(
                                                        &e.path,
                                                        e.is_dir,
                                                        &path_drop_check,
                                                    )
                                                },
                                            )
                                        })
                                        .drag_over::<SidebarDragEntry>(move |s, _, _, _| {
                                            s.bg(accent_soft).border_1().border_color(drag_border)
                                        })
                                        .on_drop::<SidebarDragEntry>(cx.listener(
                                            move |this, drag: &SidebarDragEntry, _, cx| {
                                                cx.stop_propagation();
                                                this.move_workspace_entry(
                                                    drag.path.clone(),
                                                    drag.is_dir,
                                                    path_drop_exec.clone(),
                                                    cx,
                                                );
                                            },
                                        ))
                                    })
                                    .when(!is_dir, |d| {
                                        // 文件行不是有效的投放目标：吞掉拖放事件，
                                        // 避免冒泡到列表容器被当成“移动到根目录”。
                                        d.can_drop(|val, _, _| {
                                            val.downcast_ref::<SidebarDragEntry>().is_some()
                                        })
                                        .on_drop::<SidebarDragEntry>(|_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                    })
                                    .when(is_dir, |d| {
                                        d.child(ui_icon(
                                            if node.expanded {
                                                UiIcon::ChevronDown
                                            } else {
                                                UiIcon::ChevronRight
                                            },
                                            icon::SM,
                                            c.text_muted.gpui(),
                                        ))
                                        .child(ui_icon(
                                            if node.expanded {
                                                UiIcon::FolderOpen
                                            } else {
                                                UiIcon::Folder
                                            },
                                            icon::MD,
                                            icon_col,
                                        ))
                                    })
                                    .when(!is_dir, |d| {
                                        d.child(div().w(px(12.0)).flex_shrink_0()).child(ui_icon(
                                            UiIcon::FileText,
                                            icon::MD,
                                            icon_col,
                                        ))
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(node.name.clone()),
                                    )
                                    .when(cloud_offline && !is_dir && !is_hovered, |d| {
                                        d.child(ui_icon(UiIcon::Cloud, icon::SM, c.text_muted.gpui()))
                                    });

                                if is_hovered {
                                    let path_new = node.path.clone();
                                    let path_rename = node.path.clone();
                                    let path_del = node.path.clone();
                                    let actions = div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(2.0))
                                        .flex_shrink_0()
                                        .when(is_dir, |d| {
                                            d.child(this.tree_row_action_btn(
                                                ("sb-act-new", ix),
                                                "在此文件夹内新建文档",
                                                UiIcon::FilePlus,
                                                false,
                                                cx,
                                                move |this, window, cx| {
                                                    this.start_create_doc_in_dir(
                                                        path_new.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                },
                                            ))
                                        })
                                        .child(this.tree_row_action_btn(
                                            ("sb-act-ren", ix),
                                            if is_dir {
                                                "重命名文件夹"
                                            } else {
                                                "重命名文档"
                                            },
                                            UiIcon::Edit,
                                            false,
                                            cx,
                                            move |this, window, cx| {
                                                this.start_rename_entry(
                                                    path_rename.clone(),
                                                    is_dir,
                                                    window,
                                                    cx,
                                                );
                                            },
                                        ))
                                        .child(this.tree_row_action_btn(
                                            ("sb-act-del", ix),
                                            if is_dir {
                                                "删除文件夹..."
                                            } else {
                                                "删除文档..."
                                            },
                                            UiIcon::Trash,
                                            true,
                                            cx,
                                            move |this, _, cx| {
                                                this.request_delete_entry(
                                                    path_del.clone(),
                                                    is_dir,
                                                    cx,
                                                );
                                            },
                                        ));
                                    row = row.child(actions);
                                }

                                row = row.on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    if is_dir {
                                        this.toggle_workspace_dir(&path_click, cx);
                                    } else {
                                        if let Some(parent) = path_click.parent() {
                                            this.sidebar.selected_tree_dir =
                                                Some(parent.to_path_buf());
                                        }
                                        this.open_path(path_click.clone(), window, cx);
                                    }
                                }));

                                items.push(
                                    div()
                                        .w_full()
                                        .h(row_h)
                                        .px_2()
                                        .py(px(1.0))
                                        .child(row)
                                        .into_any_element(),
                                );
                            }
                        }
                    }
                    items
                }),
            )
            .flex_1()
            .h_full()
            .py_1p5()
            .track_scroll(self.sidebar.files_scroll.clone());

            let root_ctx = root_path.clone();
            let root_scroll_click = root_path.clone();
            let root_scroll_drop_check = root_path.clone();
            let root_scroll_drop_exec = root_path.clone();
            let target_dir_name = self
                .workspace_create_target_dir(cx)
                .and_then(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|s| s.to_string())
                })
                .unwrap_or_else(|| folder_name.clone());

            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("sb-files-scroll")
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.sidebar.selected_tree_dir = root_scroll_click.clone();
                            cx.notify();
                        }))
                        .can_drop(move |val, _, _| {
                            root_scroll_drop_check.as_ref().is_some_and(|root| {
                                val.downcast_ref::<SidebarDragEntry>()
                                    .is_some_and(|e| can_move_entry(&e.path, e.is_dir, root))
                            })
                        })
                        .on_drop::<SidebarDragEntry>(cx.listener(
                            move |this, drag: &SidebarDragEntry, _, cx| {
                                cx.stop_propagation();
                                if let Some(root) = root_scroll_drop_exec.clone() {
                                    this.move_workspace_entry(
                                        drag.path.clone(),
                                        drag.is_dir,
                                        root,
                                        cx,
                                    );
                                }
                            },
                        ))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                if let Some(root) = root_ctx.clone() {
                                    cx.stop_propagation();
                                    this.open_tree_context_menu(root, true, true, ev.position, cx);
                                }
                            }),
                        )
                        .child(file_list),
                )
                .child({
                    let hover_bg = surface_hover(&self.theme);
                    let footer_icon_btn =
                        |id: &'static str,
                         tooltip_text: String,
                         ic: UiIcon,
                         on_click: SidebarFooterClickHandler| {
                            div()
                                .id(id)
                                .group(id)
                                .w(ui_scale::metric(24.0))
                                .h(ui_scale::metric(24.0))
                                .rounded(px(radius::CONTROL))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .tooltip(self.build_tooltip(tooltip_text))
                                .child(
                                    ui_icon(ic, icon::MD, c.text_secondary.gpui())
                                        .group_hover(id, |s| s.text_color(c.text_primary.gpui())),
                                )
                                .on_click(cx.listener(move |this, ev, window, cx| {
                                    on_click(this, ev, window, cx);
                                }))
                        };
                    let root_footer_ctx = root_path.clone();
                    let root_footer_click = root_path.clone();
                    let root_footer_drop_check = root_path.clone();
                    let root_footer_drop_exec = root_path.clone();
                    let footer_accent = c.accent.gpui();
                    let footer_accent_soft = c.accent_soft.gpui();

                    div()
                        .h(ui_scale::metric(chrome::SIDEBAR_FOOTER_H))
                        .px_1()
                        .pt(px(4.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .text_xs()
                        .text_color(c.text_muted.gpui())
                        .child(
                            div()
                                .id("sb-ft-root-label")
                                .flex_1()
                                .min_w_0()
                                .h(ui_scale::metric(24.0))
                                .px(px(6.0))
                                .rounded(px(radius::CONTROL))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .tooltip(self.build_tooltip(format!(
                                    "选中根目录“{folder_name}”（可拖放文件至此）"
                                )))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.sidebar.selected_tree_dir = root_footer_click.clone();
                                    cx.notify();
                                }))
                                .can_drop(move |val, _, _| {
                                    root_footer_drop_check.as_ref().is_some_and(|root| {
                                        val.downcast_ref::<SidebarDragEntry>().is_some_and(|e| {
                                            can_move_entry(&e.path, e.is_dir, root)
                                        })
                                    })
                                })
                                .drag_over::<SidebarDragEntry>(move |s, _, _, _| {
                                    s.bg(footer_accent_soft).text_color(footer_accent)
                                })
                                .on_drop::<SidebarDragEntry>(cx.listener(
                                    move |this, drag: &SidebarDragEntry, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(root) = root_footer_drop_exec.clone() {
                                            this.move_workspace_entry(
                                                drag.path.clone(),
                                                drag.is_dir,
                                                root,
                                                cx,
                                            );
                                        }
                                    },
                                ))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        if let Some(root) = root_footer_ctx.clone() {
                                            cx.stop_propagation();
                                            this.open_tree_context_menu(
                                                root,
                                                true,
                                                true,
                                                ev.position,
                                                cx,
                                            );
                                        }
                                    }),
                                )
                                .child(ui_icon(UiIcon::FolderOpen, icon::MD, c.text_muted.gpui()))
                                .child(div().flex_1().truncate().child(folder_name)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .flex_shrink_0()
                                .child(footer_icon_btn(
                                    "sb-ft-new",
                                    format!("在“{target_dir_name}”中新建文档"),
                                    UiIcon::FilePlus,
                                    Box::new(|this, _, window, cx| {
                                        if let Some(dir) = this.workspace_create_target_dir(cx) {
                                            this.start_create_doc_in_dir(dir, window, cx);
                                        }
                                    }),
                                ))
                                .child(footer_icon_btn(
                                    "sb-ft-new-folder",
                                    format!("在“{target_dir_name}”中新建文件夹"),
                                    UiIcon::FolderPlus,
                                    Box::new(|this, _, window, cx| {
                                        if let Some(dir) = this.workspace_create_target_dir(cx) {
                                            this.start_create_folder_in_dir(dir, window, cx);
                                        }
                                    }),
                                ))
                                .child(footer_icon_btn(
                                    "sb-ft-file",
                                    format!(
                                        "打开单篇 Markdown 文档 ({})",
                                        shortcut_label(ShortcutHint::OpenFile)
                                    ),
                                    UiIcon::FileOpen,
                                    Box::new(|this, _, window, cx| {
                                        this.prompt_open_file(window, cx);
                                    }),
                                ))
                                .child(footer_icon_btn(
                                    "sb-ft-folder",
                                    format!(
                                        "打开工作区文件夹 ({})",
                                        shortcut_label(ShortcutHint::OpenFolder)
                                    ),
                                    UiIcon::FolderOpen,
                                    Box::new(|this, _, window, cx| {
                                        this.prompt_open_folder(window, cx);
                                    }),
                                )),
                        )
                })
                .into_any_element()
        }
    }

    fn tree_row_action_btn(
        &self,
        id: (&'static str, usize),
        tooltip_text: &'static str,
        ic: UiIcon,
        danger: bool,
        cx: &Context<Self>,
        handler: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let base_fg = c.text_muted.gpui();
        let hover_fg = if danger {
            c.danger.gpui()
        } else {
            c.text_primary.gpui()
        };
        let grp = gpui::SharedString::from(format!("{}-{}", id.0, id.1));
        div()
            .id(id)
            .group(grp.clone())
            .w(px(20.0))
            .h(px(20.0))
            .rounded(px(radius::KEYCAP))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(c.popup_bg.gpui()))
            .tooltip(self.build_tooltip(tooltip_text))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                handler(this, window, cx);
            }))
            .child(ui_icon(ic, icon::SM, base_fg).group_hover(grp, move |s| s.text_color(hover_fg)))
    }

    fn render_sidebar_inline_row(
        &self,
        depth: usize,
        is_dir: bool,
        id: &'static str,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let c = &self.theme.colors;
        let hover_bg = surface_hover(&self.theme);
        let indent = px((depth as f32) * 16.0 + 8.0);
        let inline_bounds_ref = self.sidebar.inline_bounds.clone();
        div()
            .w_full()
            .on_children_prepainted(move |bounds, _, _| {
                inline_bounds_ref.set(bounds.first().copied());
            })
            .child(
                div()
                    .id(id)
                    .w_full()
                    .pl(indent)
                    .pr_1()
                    .py(px(2.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(is_dir, |d| {
                        d.child(div().w(px(12.0)).flex_shrink_0()).child(ui_icon(
                            UiIcon::Folder,
                            icon::MD,
                            c.accent.gpui(),
                        ))
                    })
                    .when(!is_dir, |d| {
                        d.child(div().w(px(12.0)).flex_shrink_0()).child(ui_icon(
                            UiIcon::FileText,
                            icon::MD,
                            c.accent.gpui(),
                        ))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(radius::CONTROL))
                            .bg(c.editor_bg.gpui())
                            .border_1()
                            .border_color(c.accent.gpui())
                            .child(self.sidebar.inline_input.clone()),
                    )
                    .child(
                        div()
                            .id("sb-inline-ok")
                            .w(ui_scale::metric(20.0))
                            .h(ui_scale::metric(20.0))
                            .rounded(px(radius::KEYCAP))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(c.accent_soft.gpui()))
                            .tooltip(self.build_tooltip("确认 (Enter)"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.commit_sidebar_inline_edit_with_window(Some(window), cx);
                            }))
                            .child(ui_icon(UiIcon::Check, icon::SM, c.accent.gpui())),
                    )
                    .child(
                        div()
                            .id("sb-inline-cancel")
                            .w(ui_scale::metric(20.0))
                            .h(ui_scale::metric(20.0))
                            .rounded(px(radius::KEYCAP))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(self.build_tooltip("取消 (Esc)"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.cancel_sidebar_inline_edit(Some(window), cx);
                            }))
                            .child(ui_icon(UiIcon::Close, icon::SM, c.text_muted.gpui())),
                    ),
            )
    }
}
