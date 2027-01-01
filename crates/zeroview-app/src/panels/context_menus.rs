//! 编辑器画布、标签页与侧边栏文件树右键上下文菜单渲染及能力裁剪规则。

use super::MenuEntrySpec;
use crate::actions::*;
use crate::app_state::ZeroViewApp;
use crate::design_tokens::icon;
use crate::editor_view::EditorContextMenuRequest;
use crate::icons::{UiIcon, ui_icon};
use crate::theme_ext::RgbaExt;
use gpui::{AnyElement, Context, Pixels, Point, anchored, div, prelude::*, px};
use std::path::{Path, PathBuf};

impl ZeroViewApp {
    pub(super) fn render_editor_context_popover(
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

    pub(super) fn render_tab_context_popover(
        &self,
        tab_index: usize,
        path: PathBuf,
        position: Point<Pixels>,
        cx: &Context<Self>,
    ) -> AnyElement {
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
                self.popup_menu_box("tab-ctx-menu", 224.0)
                    .child(
                        div()
                            .px_2()
                            .py(px(6.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .text_color(c.text_muted.gpui())
                            .child(ui_icon(UiIcon::FileText, icon::SM, c.text_muted.gpui()))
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

    pub(super) fn render_tree_context_popover(
        &self,
        target: PathBuf,
        is_dir: bool,
        is_root: bool,
        position: Point<Pixels>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let create_dir = if is_dir {
            target.clone()
        } else {
            target
                .parent()
                .map(Path::to_path_buf)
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
}

/// 编辑器画布右键上下文菜单的动态分区与能力开关（纯函数计算，供 UI 渲染与单元测试共享）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct EditorContextMenuSections {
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
    pub(super) fn from_flags(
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
    pub(super) fn from_request(req: &EditorContextMenuRequest) -> Self {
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
