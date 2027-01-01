//! 非 macOS 平台顶栏下拉菜单（文件 / 编辑 / 段落 / 格式 / 视图 / 主题 / 帮助）浮层渲染。

use super::MenuEntrySpec;
use crate::actions::*;
use crate::app_state::{ActiveModal, TopMenuKind, ZeroViewApp};
use crate::design_tokens::{chrome, icon, radius, render_theme_swatch, surface_hover};
use crate::icons::{UiIcon, ui_icon};
use crate::theme_ext::RgbaExt;
use crate::ui_scale;
use gpui::{AnyElement, Context, FontWeight, anchored, div, point, prelude::*, px};
use zeroview_core::ViewMode;
use zeroview_export::PandocFormat;
use zeroview_workspace::SidebarTab;

impl ZeroViewApp {
    pub(super) fn render_top_menu_popover(
        &self,
        kind: TopMenuKind,
        cx: &Context<Self>,
    ) -> AnyElement {
        let idx = TopMenuKind::ALL
            .iter()
            .position(|&k| k == kind)
            .unwrap_or(0);
        let anchor_pos = self
            .overlays
            .top_menu_bounds
            .borrow()
            .get(idx)
            .filter(|b| f32::from(b.size.width) > 0.5)
            .map(|b| point(b.left(), b.bottom() + px(4.0)))
            .unwrap_or_else(|| point(px(40.0 + (idx as f32) * 44.0), px(chrome::TITLEBAR_H + 4.0)));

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
                                    .h(ui_scale::metric(chrome::MENU_ROW_H))
                                    .px_2()
                                    .rounded(px(radius::CONTROL))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .text_color(c.text_secondary.gpui())
                                    .hover({
                                        let hover_bg = surface_hover(&self.theme);
                                        move |s| s.bg(hover_bg).text_color(c.text_primary.gpui())
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.dismiss_active_popover(cx);
                                        this.open_path(path.clone(), w, cx);
                                    }))
                                    .child(ui_icon(UiIcon::FileText, icon::MD, c.text_muted.gpui()))
                                    .child(
                                        div().flex_1().truncate().child(format!("最近：{name}")),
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
                        if this.find.visible || !this.find.matches.is_empty() {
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
                        if this.find.visible || !this.find.matches.is_empty() {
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
                .popup_menu_box("tm-fmt-box", 232.0)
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
                ))
                .child(self.menu_sep())
                .child(self.render_menu_entry(
                    MenuEntrySpec::new(
                        "tm-upload-images",
                        Some(UiIcon::Cloud),
                        "上传全部本地图片至图床",
                        "",
                    ),
                    cx,
                    |this, _, cx| {
                        this.upload_all_local_images_in_active_tab(cx);
                    },
                )),
            TopMenuKind::View => self
                .popup_menu_box("tm-view-box", 232.0)
                .child(self.render_menu_entry(
                    MenuEntrySpec {
                        checked: self.sidebar.open,
                        ..MenuEntrySpec::new(
                            "tm-sb",
                            Some(if self.sidebar.open {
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
                        checked: self.sidebar.open && self.config.sidebar_tab == SidebarTab::Files,
                        ..MenuEntrySpec::new("tm-files", Some(UiIcon::Folder), "文件目录面板", "")
                    },
                    cx,
                    |this, w, cx| {
                        this.on_show_files(&ShowFilesTab, w, cx);
                    },
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec {
                        checked: self.sidebar.open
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
                        checked: self.sidebar.open && self.config.sidebar_tab == SidebarTab::Search,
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
                let hover_bg = surface_hover(&self.theme);
                self.popup_menu_box("tm-theme-box", 232.0)
                    .max_h(px(440.0))
                    .overflow_y_scroll()
                    .children({
                        let mut group: Option<bool> = None;
                        let mut rows: Vec<AnyElement> = Vec::new();
                        for (ix, t) in self.available_themes.iter().enumerate() {
                            if group != Some(t.is_dark) {
                                let is_second = group.is_some();
                                group = Some(t.is_dark);
                                rows.push(
                                    div()
                                        .px_2()
                                        .pt(px(if is_second { 10.0 } else { 4.0 }))
                                        .pb(px(4.0))
                                        .text_color(c.text_muted.gpui())
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(if t.is_dark { "暗色主题" } else { "亮色主题" })
                                        .into_any_element(),
                                );
                            }
                            let is_cur = t.id == self.theme.id;
                            let tid = t.id.clone();
                            rows.push(
                                div()
                                    .id(("tm-theme-item", ix))
                                    .h(ui_scale::metric(chrome::MENU_ROW_H))
                                    .px_2()
                                    .rounded(px(radius::CONTROL))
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
                                        d.bg(c.accent_soft.gpui()).font_weight(FontWeight::MEDIUM)
                                    })
                                    .when(!is_cur, |d| d.hover(move |s| s.bg(hover_bg)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.apply_theme_by_id(&tid, cx);
                                        this.dismiss_active_popover(cx);
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .min_w_0()
                                            .child(render_theme_swatch(t, &self.theme))
                                            .child(div().truncate().child(t.name.clone())),
                                    )
                                    .when(is_cur, |d| {
                                        d.child(ui_icon(UiIcon::Check, icon::SM, c.accent.gpui()))
                                    })
                                    .into_any_element(),
                            );
                        }
                        rows
                    })
            }
            TopMenuKind::Help => self
                .popup_menu_box("tm-help-box", 216.0)
                .child(self.render_menu_entry(
                    MenuEntrySpec::new("tm-readme", Some(UiIcon::FileText), "打开说明文档", ""),
                    cx,
                    |this, w, cx| {
                        this.open_builtin_readme(w, cx);
                    },
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec::new("tm-shortcuts", Some(UiIcon::Outline), "快捷键...", ""),
                    cx,
                    |this, _, cx| {
                        this.open_modal(ActiveModal::Shortcuts, cx);
                    },
                ))
                .child(self.render_menu_entry(
                    MenuEntrySpec::new("tm-logs", Some(UiIcon::FolderOpen), "打开日志目录", ""),
                    cx,
                    |this, w, cx| {
                        this.on_open_logs_directory(&crate::actions::OpenLogsDirectory, w, cx);
                    },
                ))
                .child(self.menu_sep())
                .child(self.render_menu_entry(
                    MenuEntrySpec::new("tm-about", Some(UiIcon::Info), "关于 ZeroView...", ""),
                    cx,
                    |this, _, cx| {
                        this.open_modal(ActiveModal::About, cx);
                    },
                )),
        };

        anchored()
            .position(anchor_pos)
            .snap_to_window_with_margin(px(6.0))
            .child(box_el)
            .into_any_element()
    }
}
