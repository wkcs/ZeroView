//! 窗口级模态框与弹出浮层统一网关、主题与字体管理、选择器应用、全局 Action 分发与 Esc 处理。

use super::ZeroViewApp;
#[cfg(not(target_os = "macos"))]
use super::state::TopMenuKind;
use super::state::{
    ActiveModal, ActivePopover, EscapeAction, EscapeContext, FontPickTarget, ModalActionGuard,
    PendingFocusTarget, decide_escape_action, step_cyclic_selection,
};
use crate::actions::{
    ClearRecentFiles, CloseTab, DeleteActiveDocument, Escape, ExportDocx, MinimizeWindow, NewFile,
    NewTab, NewWorkspaceDoc, NewWorkspaceFolder, OpenFile, OpenFolder, OpenLogsDirectory,
    OpenReadme, OpenRecentFile, Quit, RenameActiveDocument, SaveAs, SaveFile, SelectTheme,
    ShowFilesTab, ShowOutlineTab, ShowSearchTab, ToggleAbout, ToggleFocusMode, TogglePreferences,
    ToggleShortcuts, ToggleSourceMode, ToggleTypewriterMode, UploadLocalImages, ZoomIn, ZoomOut,
    ZoomReset, ZoomWindow,
};
use crate::editor_view::{CodeLangPickerRequest, HeadingLevelPickerRequest};
use crate::io_pool::{run_background_io, run_blocking_io};
use crate::text_input::SimpleInputEvent;
use gpui::{Action, App, Context, Pixels, Point, ScrollStrategy, Window};
use std::path::PathBuf;
use zeroview_core::ViewMode;
use zeroview_export::PandocFormat;
use zeroview_theme::{Theme, all_themes, builtin_themes};
use zeroview_workspace::{AppConfig, SidebarTab};

impl ZeroViewApp {
    /// 后台异步扫描自定义主题目录并刷新内存缓存，绝不阻塞 UI 渲染或启动首帧。
    pub fn refresh_themes_async(&mut self, cx: &mut Context<Self>) {
        let custom_dir = AppConfig::custom_themes_dir();
        cx.spawn(async move |this, cx| {
            let themes = run_background_io(move || all_themes(Some(&custom_dir))).await;
            let _ = this.update(cx, |this, cx| {
                this.available_themes = themes;
                // 若用户配置指向自定义主题，后台加载完成后立即生效
                if !this.theme.id.eq_ignore_ascii_case(&this.config.theme_id)
                    && let Some(matched) = this
                        .available_themes
                        .iter()
                        .find(|t| t.id.eq_ignore_ascii_case(&this.config.theme_id))
                        .cloned()
                {
                    this.theme = matched;
                    this.sync_config_to_tabs(cx);
                    this.sync_native_menus(cx);
                    return;
                }
                this.sync_native_menus(cx);
                #[cfg(not(target_os = "macos"))]
                let is_theme_popover = matches!(
                    this.overlays.popover,
                    Some(ActivePopover::Themes | ActivePopover::TopMenu(TopMenuKind::Theme))
                );
                #[cfg(target_os = "macos")]
                let is_theme_popover = matches!(this.overlays.popover, Some(ActivePopover::Themes));
                if is_theme_popover {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn apply_theme_by_id(&mut self, id: &str, cx: &mut Context<Self>) {
        let matched = self
            .available_themes
            .iter()
            .find(|t| t.id.eq_ignore_ascii_case(id))
            .cloned();
        if matched.is_none() {
            log::warn!(target: "theme", "未找到主题 {id}，回退到可用主题");
        }
        let theme = matched
            .or_else(|| self.available_themes.first().cloned())
            .unwrap_or_else(|| builtin_themes().into_iter().next().unwrap());
        log::info!(
            target: "theme",
            "应用主题: {} (dark={})",
            theme.id,
            theme.is_dark
        );
        self.theme = theme.clone();
        self.config.theme_id = theme.id.clone();
        self.sync_config_to_tabs(cx);
        self.sync_native_menus(cx);
    }

    pub fn set_font_override(
        &mut self,
        target: FontPickTarget,
        family: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let family = family.filter(|name| !name.trim().is_empty());
        match target {
            FontPickTarget::Body => self.config.body_font = family,
            FontPickTarget::Code => self.config.code_font = family,
        }
        self.close_font_picker(cx);
        self.sync_config_to_tabs(cx);
    }

    pub fn close_font_picker(&mut self, cx: &mut Context<Self>) {
        self.overlays.core.set_font_picker(None);
        self.overlays
            .font_filter_input
            .update(cx, |inp, cx| inp.set_text("", cx));
        if self.overlays.is_preferences_open() {
            self.request_focus(PendingFocusTarget::WindowBody);
        }
    }

    /// 用户自选的字族；`None` 表示跟随主题。
    pub fn font_override(&self, target: FontPickTarget) -> Option<&str> {
        match target {
            FontPickTarget::Body => self.config.body_font.as_deref(),
            FontPickTarget::Code => self.config.code_font.as_deref(),
        }
        .filter(|name| !name.is_empty())
    }

    pub fn theme_font_family(&self, target: FontPickTarget) -> &str {
        match target {
            FontPickTarget::Body => &self.theme.sans_font,
            FontPickTarget::Code => &self.theme.mono_font,
        }
    }

    /// 偏好设置里展示的当前字族（已选字体或主题默认值）。
    pub fn current_font_family(&self, target: FontPickTarget) -> String {
        self.font_override(target)
            .unwrap_or_else(|| self.theme_font_family(target))
            .to_string()
    }

    /// 导出时把用户自选字族写进主题，保证导出件与编辑器观感一致。
    pub fn export_theme(&self) -> Theme {
        let mut theme = self.theme.clone();
        if let Some(family) = self.font_override(FontPickTarget::Body) {
            theme.sans_font = family.to_string();
        }
        if let Some(family) = self.font_override(FontPickTarget::Code) {
            theme.mono_font = family.to_string();
        }
        theme
    }

    pub fn sync_config_to_tabs(&mut self, cx: &mut Context<Self>) {
        self.schedule_config_save(cx);
        let theme = self.theme.clone();
        let cfg = self.config.clone();
        for tab in &self.tabs {
            tab.update(cx, |ed, cx| {
                ed.apply_theme(theme.clone(), cfg.clone(), cx);
                cx.notify();
            });
        }
        self.find
            .find_input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.find
            .replace_input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.quick_open
            .input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.sidebar
            .inline_input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.overlays
            .font_filter_input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.global_search
            .input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.sidebar
            .outline_filter_input
            .update(cx, |i, _| i.apply_theme(&theme));
        self.overlays.code_lang_input.update(cx, |i, cx| {
            i.apply_theme(&theme);
            cx.notify();
        });
        self.overlays.image_folder_input.update(cx, |i, cx| {
            i.apply_theme(&theme);
            cx.notify();
        });
        self.overlays
            .image_upload_endpoint_input
            .update(cx, |i, cx| {
                i.apply_theme(&theme);
                cx.notify();
            });
        self.overlays
            .image_upload_command_input
            .update(cx, |i, cx| {
                i.apply_theme(&theme);
                cx.notify();
            });
        cx.notify();
    }

    /// 统一设置/替换当前顶层浮层，自动同步标题 `Hx` 激活态并清理失效的挂起焦点目标。
    pub(crate) fn set_active_popover(
        &mut self,
        next: Option<ActivePopover>,
        cx: &mut Context<Self>,
    ) {
        if next.is_some() && self.overlays.core.modal.is_some() {
            return;
        }
        if next.is_some() {
            self.clear_all_drag_sessions(cx);
        }
        let prev_heading = match &self.overlays.core.popover {
            Some(ActivePopover::HeadingLevelPicker(req)) => Some((req.doc_id, req.line_idx)),
            _ => None,
        };
        let next_heading = match &next {
            Some(ActivePopover::HeadingLevelPicker(req)) => Some((req.doc_id, req.line_idx)),
            _ => None,
        };

        self.overlays.core.popover = next;

        if !matches!(
            self.overlays.core.popover,
            Some(ActivePopover::CodeLangPicker(_))
        ) {
            self.overlays
                .core
                .clear_focus_if(PendingFocusTarget::CodeLangPicker);
        }
        if !matches!(
            self.overlays.core.popover,
            Some(ActivePopover::HeadingLevelPicker(_))
        ) {
            self.overlays
                .core
                .clear_focus_if(PendingFocusTarget::HeadingLevelPicker);
        }

        if prev_heading != next_heading {
            if let Some((old_doc_id, _)) = prev_heading {
                for tab in &self.tabs {
                    if tab.read(cx).doc.id == old_doc_id
                        && tab.read(cx).heading_picker_line().is_some()
                    {
                        tab.update(cx, |ed, cx| {
                            ed.set_heading_picker_line(None);
                            cx.notify();
                        });
                    }
                }
            }
            if let Some((new_doc_id, line_idx)) = next_heading {
                for tab in &self.tabs {
                    if tab.read(cx).doc.id == new_doc_id
                        && tab.read(cx).heading_picker_line() != Some(line_idx)
                    {
                        tab.update(cx, |ed, cx| {
                            ed.set_heading_picker_line(Some(line_idx));
                            cx.notify();
                        });
                    }
                }
            }
        }
    }

    /// 关闭当前活动顶层浮层，并同步清理挂起焦点与标题 `Hx` 高亮态。
    pub(crate) fn dismiss_active_popover(&mut self, cx: &mut Context<Self>) {
        self.set_active_popover(None, cx);
    }

    /// 窗口级统一模态网关：互斥替换活动模态、取消 Quick Open 后台扫描、清理 popover 并回填偏好设置输入框。
    pub(crate) fn open_modal(&mut self, modal: ActiveModal, cx: &mut Context<Self>) {
        self.clear_all_drag_sessions(cx);
        self.dismiss_active_popover(cx);
        let is_prefs = matches!(modal, ActiveModal::Preferences { .. });
        let is_quick_open = matches!(modal, ActiveModal::QuickOpen);
        let prev = self.overlays.core.open_modal(modal);
        if matches!(prev, Some(ActiveModal::QuickOpen)) && !is_quick_open {
            self.quick_open.core.cancel_scan();
        }
        if matches!(prev, Some(ActiveModal::Preferences { .. }))
            && self.overlays.core.font_picker().is_none()
        {
            self.overlays
                .font_filter_input
                .update(cx, |inp, cx| inp.set_text("", cx));
        }
        if is_prefs {
            let folder = self.config.image_save_folder.clone();
            let endpoint = self.config.image_upload_endpoint.clone();
            let command = self.config.image_upload_command.clone();
            self.overlays
                .image_folder_input
                .update(cx, |inp, cx| inp.set_text(folder, cx));
            self.overlays
                .image_upload_endpoint_input
                .update(cx, |inp, cx| inp.set_text(endpoint, cx));
            self.overlays
                .image_upload_command_input
                .update(cx, |inp, cx| inp.set_text(command, cx));
        }
        cx.notify();
    }

    /// 窗口级统一模态关闭网关：关闭当前模态、中止 Quick Open 后台扫描并将焦点归还活动编辑器。
    pub(crate) fn close_modal(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let prev = self.overlays.core.close_modal();
        if matches!(prev, Some(ActiveModal::QuickOpen)) {
            self.quick_open.core.cancel_scan();
        }
        if matches!(prev, Some(ActiveModal::Preferences { .. })) {
            self.overlays
                .font_filter_input
                .update(cx, |inp, cx| inp.set_text("", cx));
        }
        if let Some(w) = window {
            let _ = self.overlays.core.take_pending_focus();
            self.focus_active_editor(w, cx);
        } else {
            self.overlays.core.request_focus(PendingFocusTarget::Editor);
        }
        cx.notify();
    }

    /// 统一请求下一渲染帧首聚焦目标（单一焦点槽位，后写自动覆盖旧目标）。
    pub(crate) fn request_focus(&mut self, target: PendingFocusTarget) {
        self.overlays.core.request_focus(target);
    }

    /// 若当前存在确认模态则返回 `false` 拦截操作；若存在非确认模态则先干净关闭再放行。
    pub(super) fn allow_action_closing_non_confirm_modal(
        &mut self,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.overlays.core.modal_action_guard() {
            ModalActionGuard::BlockConfirmModal => false,
            ModalActionGuard::CloseNonConfirmAndProceed => {
                self.close_modal(None, cx);
                true
            }
            ModalActionGuard::Proceed => true,
        }
    }

    /// 仅当当前无行内编辑、无激活模态/浮层、查找栏未打开且（若指定）目标文档仍为活动标签时，请求将焦点归还编辑器。
    pub(super) fn request_editor_focus_if_idle(&mut self, doc_id: Option<u64>, cx: &App) {
        if self.sidebar.inline_edit.is_some() {
            return;
        }
        if doc_id.is_none_or(|id| self.is_active_doc(id, cx)) {
            let _ = self
                .overlays
                .core
                .request_editor_focus_if_idle(self.find.visible);
        }
    }

    /// 消费下一渲染帧的挂起聚焦目标，并将窗口焦点路由至对应控件。
    pub(super) fn apply_pending_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.overlays.core.take_pending_focus() else {
            return;
        };
        match target {
            PendingFocusTarget::WindowBody => {
                window.focus(&self.focus_handle);
            }
            PendingFocusTarget::Editor => {
                if !self.overlays.has_active() {
                    self.focus_active_editor(window, cx);
                }
            }
            PendingFocusTarget::Find => {
                if self.find.visible && self.overlays.core.modal.is_none() {
                    self.find
                        .find_input
                        .update(cx, |inp, cx| inp.select_all_text(cx));
                    window.focus(&self.find.find_input.read(cx).focus_handle);
                }
            }
            PendingFocusTarget::Replace => {
                if self.find.visible && self.overlays.core.modal.is_none() {
                    self.find
                        .replace_input
                        .update(cx, |inp, cx| inp.select_all_text(cx));
                    window.focus(&self.find.replace_input.read(cx).focus_handle);
                }
            }
            PendingFocusTarget::CodeLangPicker => {
                if matches!(
                    self.overlays.core.popover,
                    Some(ActivePopover::CodeLangPicker(_))
                ) {
                    window.focus(&self.overlays.code_lang_input.read(cx).focus_handle);
                }
            }
            PendingFocusTarget::HeadingLevelPicker => {
                if matches!(
                    self.overlays.core.popover,
                    Some(ActivePopover::HeadingLevelPicker(_))
                ) {
                    window.focus(&self.overlays.heading_picker_focus);
                }
            }
        }
    }

    /// 仅当当前活动浮层为文档绑定型选择器（代码语言 / 标题级别）且匹配可选 `doc_id` 时关闭之，
    /// 并同步清理关联文档已失效的拖动会话状态。
    pub(super) fn dismiss_doc_bound_picker_if_matches(
        &mut self,
        doc_id: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        if self
            .sidebar
            .outline_drag
            .drag
            .as_ref()
            .is_some_and(|d| doc_id.is_none_or(|id| d.doc_id == id))
        {
            self.sidebar.outline_drag.clear_active();
            cx.notify();
        }
        for tab in &self.tabs {
            let matches = doc_id.is_none_or(|id| tab.read(cx).doc.id == id);
            if matches {
                tab.update(cx, |e, cx| {
                    if e.clear_stale_block_drag() {
                        cx.notify();
                    }
                });
            }
        }
        let should_dismiss = match &self.overlays.core.popover {
            Some(ActivePopover::CodeLangPicker(req)) => doc_id.is_none_or(|id| req.doc_id == id),
            Some(ActivePopover::HeadingLevelPicker(req)) => {
                doc_id.is_none_or(|id| req.doc_id == id)
            }
            _ => false,
        };
        if should_dismiss {
            self.dismiss_active_popover(cx);
        }
    }

    /// 打开偏好设置弹窗并回填当前图片保存目录至输入框。
    pub fn open_preferences(&mut self, cx: &mut Context<Self>) {
        if self.overlays.core.is_confirm_modal() {
            return;
        }
        self.open_modal(ActiveModal::Preferences { font_picker: None }, cx);
    }

    /// 处理代码块语言选择器输入框的键盘导航与提交事件。
    pub(super) fn handle_code_lang_input_event(
        &mut self,
        event: &SimpleInputEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(ActivePopover::CodeLangPicker(req)) = self.overlays.popover.clone() else {
            return;
        };
        match event {
            SimpleInputEvent::Changed(_) => {
                self.overlays.code_lang_selected = 0;
                self.overlays
                    .code_lang_scroll
                    .scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }
            SimpleInputEvent::MoveUp => {
                let query = self.overlays.code_lang_input.read(cx).text().to_string();
                let items = crate::panels::build_code_lang_picker_items(&query, &req.current_lang);
                if let Some((next, wrapped)) =
                    step_cyclic_selection(self.overlays.code_lang_selected, items.len(), false)
                {
                    self.overlays.code_lang_selected = next;
                    let strategy = if wrapped {
                        ScrollStrategy::Bottom
                    } else {
                        ScrollStrategy::Top
                    };
                    self.overlays
                        .code_lang_scroll
                        .scroll_to_item(next, strategy);
                    cx.notify();
                }
            }
            SimpleInputEvent::MoveDown => {
                let query = self.overlays.code_lang_input.read(cx).text().to_string();
                let items = crate::panels::build_code_lang_picker_items(&query, &req.current_lang);
                if let Some((next, wrapped)) =
                    step_cyclic_selection(self.overlays.code_lang_selected, items.len(), true)
                {
                    self.overlays.code_lang_selected = next;
                    let strategy = if wrapped {
                        ScrollStrategy::Top
                    } else {
                        ScrollStrategy::Bottom
                    };
                    self.overlays
                        .code_lang_scroll
                        .scroll_to_item(next, strategy);
                    cx.notify();
                }
            }
            SimpleInputEvent::Submitted(_) => {
                let query = self.overlays.code_lang_input.read(cx).text().to_string();
                let items = crate::panels::build_code_lang_picker_items(&query, &req.current_lang);
                let chosen_ix = self
                    .overlays
                    .code_lang_selected
                    .min(items.len().saturating_sub(1));
                if let Some(item) = items.get(chosen_ix) {
                    self.apply_code_lang_picker_choice(&req, &item.lang_id, None, cx);
                }
            }
            _ => {}
        }
    }

    /// 应用代码块语言下拉选择器的选定语言，关闭弹窗并将焦点交还活动编辑器。
    ///
    /// 仅当活动文档的 `doc_id`、`edit_revision` 与弹窗打开时一致且非大文件只读态时才执行修改，
    /// 避免切标签、后台编辑或磁盘重载后误改错误文档/陈旧块索引。
    pub fn apply_code_lang_picker_choice(
        &mut self,
        req: &CodeLangPickerRequest,
        lang_id: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_active_popover(cx);
        if let Some(ed) = self.active_editor() {
            let can_apply = {
                let doc = &ed.read(cx).doc;
                should_apply_code_lang_picker_choice(
                    req.doc_id,
                    req.edit_revision,
                    doc.id,
                    doc.edit_revision,
                    doc.is_loading_full,
                )
            };
            if can_apply {
                let block_index = req.block_index;
                let lang = lang_id.to_string();
                ed.update(cx, |editor, cx| {
                    editor.set_code_block_language(block_index, &lang, cx);
                });
            }
        }
        if let Some(w) = window {
            let _ = self.overlays.core.take_pending_focus();
            self.focus_active_editor(w, cx);
        } else {
            self.request_focus(PendingFocusTarget::Editor);
        }
        cx.notify();
    }

    /// 应用标题级别选择器的选定级别，关闭浮层并将焦点交还活动编辑器。
    pub fn apply_heading_level_picker_choice(
        &mut self,
        req: &HeadingLevelPickerRequest,
        level: u8,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_active_popover(cx);
        if let Some(ed) = self.active_editor() {
            let can_apply = {
                let doc = &ed.read(cx).doc;
                should_apply_heading_level_picker_choice(
                    req.doc_id,
                    req.edit_revision,
                    doc.id,
                    doc.edit_revision,
                    doc.is_loading_full,
                )
            };
            if can_apply {
                let line_idx = req.line_idx;
                ed.update(cx, |editor, cx| {
                    editor.set_heading_at_line(line_idx, level, cx);
                });
            }
        }
        if let Some(w) = window {
            let _ = self.overlays.core.take_pending_focus();
            self.focus_active_editor(w, cx);
        } else {
            self.request_focus(PendingFocusTarget::Editor);
        }
        cx.notify();
    }

    pub fn toggle_popover(&mut self, target: ActivePopover, cx: &mut Context<Self>) {
        if self.overlays.core.popover.as_ref() == Some(&target) {
            self.dismiss_active_popover(cx);
        } else {
            #[cfg(not(target_os = "macos"))]
            let needs_theme_refresh = matches!(
                target,
                ActivePopover::Themes | ActivePopover::TopMenu(TopMenuKind::Theme)
            );
            #[cfg(target_os = "macos")]
            let needs_theme_refresh = matches!(target, ActivePopover::Themes);
            self.set_active_popover(Some(target), cx);
            if needs_theme_refresh {
                self.refresh_themes_async(cx);
            }
        }
        cx.notify();
    }

    pub fn open_tree_context_menu(
        &mut self,
        target: PathBuf,
        is_dir: bool,
        is_root: bool,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.set_active_popover(
            Some(ActivePopover::TreeContext {
                target,
                is_dir,
                is_root,
                position,
            }),
            cx,
        );
        cx.notify();
    }

    pub fn open_tab_context_menu(
        &mut self,
        tab_index: usize,
        path: PathBuf,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.set_active_popover(
            Some(ActivePopover::TabContext {
                tab_index,
                path,
                position,
            }),
            cx,
        );
        cx.notify();
    }

    pub fn dispatch_editor_action<A: Action>(
        &mut self,
        action: A,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_active_popover(cx);
        if let Some(ed) = self.active_editor() {
            let fh = ed.read(cx).focus_handle.clone();
            window.focus(&fh);
            fh.dispatch_action(&action, window, &mut *cx);
        }
        cx.notify();
    }

    pub fn has_active_overlay(&self) -> bool {
        self.overlays.has_active()
    }

    // --- 顶层 Action 处理器 ---

    pub fn toggle_source_mode(
        &mut self,
        _: &ToggleSourceMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        self.dismiss_doc_bound_picker_if_matches(None, cx);
        if let Some(ed) = self.active_editor() {
            let label = ed.update(cx, |e, cx| {
                e.toggle_view_mode(window, cx);
                match e.doc.view_mode {
                    ViewMode::LivePreview => "Live Preview Mode",
                    ViewMode::Source => "Source Code Mode",
                }
            });
            self.notify_toast(label, cx);
        }
    }

    pub fn toggle_focus_mode(
        &mut self,
        _: &ToggleFocusMode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.config.focus_mode = !self.config.focus_mode;
        let on = self.config.focus_mode;
        self.sync_config_to_tabs(cx);
        self.notify_toast(
            if on {
                "Focus Mode: On"
            } else {
                "Focus Mode: Off"
            },
            cx,
        );
    }

    pub fn toggle_typewriter_mode(
        &mut self,
        _: &ToggleTypewriterMode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.config.typewriter_mode = !self.config.typewriter_mode;
        let on = self.config.typewriter_mode;
        self.sync_config_to_tabs(cx);
        if on && let Some(ed) = self.active_editor() {
            ed.update(cx, |e, cx| e.request_typewriter_center(cx));
        }
        self.notify_toast(
            if on {
                "Typewriter Mode: On"
            } else {
                "Typewriter Mode: Off"
            },
            cx,
        );
    }

    pub(super) fn on_new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        self.new_empty_tab(window, cx);
    }

    pub(super) fn on_new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        self.new_empty_tab(window, cx);
    }

    pub(super) fn on_new_workspace_doc(
        &mut self,
        _: &NewWorkspaceDoc,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        if let Some(dir) = self.workspace_create_target_dir(cx) {
            let _ = self.overlays.core.take_pending_focus();
            self.start_create_doc_in_dir(dir, window, cx);
        } else {
            self.prompt_open_folder(window, cx);
            self.notify_toast("请先打开一个文件夹后再在文件夹内新建文档", cx);
        }
    }

    pub(super) fn on_new_workspace_folder(
        &mut self,
        _: &NewWorkspaceFolder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        if let Some(dir) = self.workspace_create_target_dir(cx) {
            let _ = self.overlays.core.take_pending_focus();
            self.start_create_folder_in_dir(dir, window, cx);
        } else {
            self.prompt_open_folder(window, cx);
            self.notify_toast("请先打开一个文件夹", cx);
        }
    }

    pub(super) fn on_rename_active_doc(
        &mut self,
        _: &RenameActiveDocument,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar.inline_edit.is_some() || !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        let Some(path) = self
            .active_editor()
            .and_then(|e| e.read(cx).doc.path.clone())
        else {
            self.notify_toast("当前文档尚未保存到磁盘，请先使用“另存为”", cx);
            return;
        };
        if let Some(parent) = path.parent()
            && self
                .workspace
                .tree
                .root
                .as_ref()
                .is_some_and(|r| path.starts_with(r))
        {
            self.workspace
                .tree
                .expanded_dirs
                .insert(parent.to_path_buf());
            self.request_workspace_refresh_async(cx);
            self.sync_watcher_targets(cx);
        }
        let _ = self.overlays.core.take_pending_focus();
        self.start_rename_entry(path, false, window, cx);
    }

    pub(super) fn on_delete_active_doc(
        &mut self,
        _: &DeleteActiveDocument,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlays.core.is_confirm_modal() {
            return;
        }
        let Some(path) = self
            .active_editor()
            .and_then(|e| e.read(cx).doc.path.clone())
        else {
            self.notify_toast("未保存的临时文档无磁盘文件可删除", cx);
            return;
        };
        self.request_delete_entry(path, false, cx);
    }

    pub(super) fn on_toggle_about(
        &mut self,
        _: &ToggleAbout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlays.core.is_confirm_modal() {
            return;
        }
        if self.overlays.is_about_open() {
            self.close_modal(Some(window), cx);
        } else {
            self.open_modal(ActiveModal::About, cx);
        }
    }

    pub(super) fn on_toggle_shortcuts(
        &mut self,
        _: &ToggleShortcuts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlays.core.is_confirm_modal() {
            return;
        }
        if self.overlays.is_shortcuts_open() {
            self.close_modal(Some(window), cx);
        } else {
            self.open_modal(ActiveModal::Shortcuts, cx);
        }
    }

    pub(super) fn on_open_file(
        &mut self,
        _: &OpenFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        self.prompt_open_file(window, cx);
    }

    pub(super) fn on_open_folder(
        &mut self,
        _: &OpenFolder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        self.prompt_open_folder(window, cx);
    }

    pub(super) fn on_save_file(
        &mut self,
        _: &SaveFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        self.save_active(window, cx);
    }

    pub(super) fn on_save_as(&mut self, _: &SaveAs, window: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        self.prompt_save_as(window, cx);
    }

    pub(super) fn on_close_tab(
        &mut self,
        _: &CloseTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        if self.tabs.is_empty() {
            window.remove_window();
            return;
        }
        self.close_tab(self.active_tab, window, cx);
    }

    pub(super) fn on_quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        self.request_quit(cx);
    }

    pub(super) fn on_select_theme(
        &mut self,
        action: &SelectTheme,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_active_popover(cx);
        self.apply_theme_by_id(&action.theme_id, cx);
    }

    pub(super) fn on_open_recent_file(
        &mut self,
        action: &OpenRecentFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        self.dismiss_active_popover(cx);
        self.open_path(action.path.clone(), window, cx);
    }

    pub(super) fn on_clear_recent_files(
        &mut self,
        _: &ClearRecentFiles,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 空态占位菜单项也绑定了 ClearRecentFiles，列表为空时静默忽略以免误弹提示。
        if self.config.recent_files.is_empty() {
            return;
        }
        self.config.recent_files.clear();
        self.schedule_config_save(cx);
        self.sync_native_menus(cx);
        self.notify_toast("已清空最近打开记录", cx);
        cx.notify();
    }

    pub(super) fn on_open_readme(
        &mut self,
        _: &OpenReadme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        self.dismiss_active_popover(cx);
        self.open_builtin_readme(window, cx);
    }

    pub fn on_open_logs_directory(
        &mut self,
        _: &OpenLogsDirectory,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        self.dismiss_active_popover(cx);
        let dir = crate::app_log::log_dir();
        let dir_for_open = dir.clone();
        cx.spawn(async move |this, cx| {
            let res = run_blocking_io(move || {
                std::fs::create_dir_all(&dir_for_open)
                    .map_err(|e| e.to_string())
                    .and_then(|_| {
                        super::workspace_sync::reveal_path_in_file_manager(&dir_for_open)
                            .map_err(|e| e.to_string())
                    })
            })
            .await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(()) => {
                    log::info!(target: "zeroview", "已打开日志目录: {}", dir.display());
                    this.notify_toast(format!("日志目录: {}", dir.display()), cx);
                }
                Err(err) => {
                    log::warn!(
                        target: "zeroview",
                        "打开日志目录失败: {}: {err}",
                        dir.display()
                    );
                    this.notify_error_toast(format!("打开日志目录失败: {err}"), cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn on_minimize_window(
        &mut self,
        _: &MinimizeWindow,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.minimize_window();
    }

    pub(super) fn on_zoom_window(
        &mut self,
        _: &ZoomWindow,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.zoom_window();
    }

    pub(super) fn on_export_docx(
        &mut self,
        _: &ExportDocx,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        self.export_pandoc_format(PandocFormat::Docx, window, cx);
    }

    pub(crate) fn upload_all_local_images_in_active_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(ed) = self.active_editor() {
            ed.update(cx, |ed, cx| ed.upload_all_local_images(cx));
        } else {
            self.notify_toast("当前没有打开的文档", cx);
        }
    }

    pub(super) fn on_upload_local_images(
        &mut self,
        _: &UploadLocalImages,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        self.upload_all_local_images_in_active_tab(cx);
    }

    pub(super) fn on_toggle_prefs(
        &mut self,
        _: &TogglePreferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlays.core.is_confirm_modal() {
            return;
        }
        if self.overlays.is_preferences_open() {
            self.close_modal(Some(window), cx);
        } else {
            self.open_preferences(cx);
        }
    }

    pub fn on_show_files(&mut self, _: &ShowFilesTab, _: &mut Window, cx: &mut Context<Self>) {
        self.clear_all_drag_sessions(cx);
        self.set_sidebar_open(true);
        self.config.sidebar_tab = SidebarTab::Files;
        self.schedule_config_save(cx);
        self.sync_watcher_targets(cx);
        self.request_workspace_refresh_async(cx);
        cx.notify();
    }

    pub fn on_show_outline(&mut self, _: &ShowOutlineTab, _: &mut Window, cx: &mut Context<Self>) {
        self.set_sidebar_open(true);
        self.config.sidebar_tab = SidebarTab::Outline;
        self.schedule_config_save(cx);
        self.sync_watcher_targets(cx);
        self.scroll_outline_to_active(cx);
        cx.notify();
    }

    pub fn on_show_search(
        &mut self,
        _: &ShowSearchTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlays.core.is_confirm_modal() {
            return;
        }
        self.clear_all_drag_sessions(cx);
        self.dismiss_active_popover(cx);
        if self.overlays.core.modal.is_some() {
            self.close_modal(None, cx);
        }
        self.set_sidebar_open(true);
        self.config.sidebar_tab = SidebarTab::Search;
        self.schedule_config_save(cx);
        self.sync_watcher_targets(cx);
        let _ = self.overlays.core.take_pending_focus();
        self.global_search
            .input
            .update(cx, |inp, cx| inp.select_all_text(cx));
        window.focus(&self.global_search.input.read(cx).focus_handle);
        if !self.global_search.input.read(cx).text().is_empty() {
            self.trigger_global_search(true, cx);
        }
        cx.notify();
    }

    pub fn on_zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        for t in &self.tabs {
            t.update(cx, |e, cx| {
                e.zoom_scale = (e.zoom_scale + 0.1).min(2.0);
                cx.notify();
            });
        }
    }

    pub fn on_zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        for t in &self.tabs {
            t.update(cx, |e, cx| {
                e.zoom_scale = (e.zoom_scale - 0.1).max(0.7);
                cx.notify();
            });
        }
    }

    pub fn on_zoom_reset(&mut self, _: &ZoomReset, _: &mut Window, cx: &mut Context<Self>) {
        for t in &self.tabs {
            t.update(cx, |e, cx| {
                e.zoom_scale = 1.0;
                cx.notify();
            });
        }
    }

    pub(super) fn on_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        let ctx = EscapeContext {
            has_outline_drag: self.sidebar.outline_drag.drag.is_some(),
            has_editor_block_drag: self
                .active_editor()
                .is_some_and(|ed| ed.read(cx).has_active_block_drag()),
            modal_kind: self.overlays.modal_escape_kind(),
            has_popover: self.overlays.popover.is_some(),
            has_sidebar_inline_edit: self.sidebar.inline_edit.is_some(),
            find_bar_visible: self.find.visible,
            sidebar_input_focused: self
                .global_search
                .input
                .read(cx)
                .focus_handle
                .is_focused(window)
                || self
                    .sidebar
                    .outline_filter_input
                    .read(cx)
                    .focus_handle
                    .is_focused(window),
        };
        match decide_escape_action(ctx) {
            EscapeAction::CancelOutlineDrag => {
                self.sidebar.outline_drag.clear_active();
            }
            EscapeAction::CancelEditorBlockDrag => {
                if let Some(ed) = self.active_editor() {
                    ed.update(cx, |e, cx| {
                        e.cancel_block_drag(cx);
                    });
                }
            }
            EscapeAction::CloseFontPicker => {
                self.close_font_picker(cx);
                let _ = self.overlays.core.take_pending_focus();
                window.focus(&self.focus_handle);
            }
            EscapeAction::CloseQuickOpen | EscapeAction::CloseModal => {
                self.close_modal(Some(window), cx);
                return;
            }
            EscapeAction::DismissPopover => {
                self.dismiss_active_popover(cx);
                self.focus_active_editor(window, cx);
            }
            EscapeAction::CancelSidebarInlineEdit => {
                self.cancel_sidebar_inline_edit(Some(window), cx);
            }
            EscapeAction::CloseFindBar => {
                self.find.core.close();
                self.overlays.core.clear_focus_if(PendingFocusTarget::Find);
                self.overlays
                    .core
                    .clear_focus_if(PendingFocusTarget::Replace);
                self.clear_find_highlights(cx);
                self.focus_active_editor(window, cx);
            }
            EscapeAction::FocusEditorFromSidebarInput => {
                self.focus_active_editor(window, cx);
            }
            EscapeAction::ClearEditorActiveModes => {
                if let Some(ed) = self.active_editor() {
                    let cleared = ed.update(cx, |e, _| e.clear_active_edit_modes());
                    if cleared {
                        self.focus_active_editor(window, cx);
                    }
                }
            }
        }
        cx.notify();
    }
}

/// 判断代码语言选择器的提交是否仍对应打开时的同一文档与同一编辑版本（且非只读加载态）。
pub(super) fn should_apply_code_lang_picker_choice(
    req_doc_id: u64,
    req_edit_revision: u64,
    active_doc_id: u64,
    active_edit_revision: u64,
    active_is_loading_full: bool,
) -> bool {
    !active_is_loading_full
        && active_doc_id == req_doc_id
        && active_edit_revision == req_edit_revision
}

/// 标题级别选择器落盘前的一致性守卫：仅当活动文档身份、修订号匹配且非只读加载态时放行。
pub(super) fn should_apply_heading_level_picker_choice(
    req_doc_id: u64,
    req_edit_revision: u64,
    active_doc_id: u64,
    active_edit_revision: u64,
    active_is_loading_full: bool,
) -> bool {
    !active_is_loading_full
        && req_doc_id == active_doc_id
        && req_edit_revision == active_edit_revision
}
