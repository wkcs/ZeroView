//! 标签页生命周期管理、文档打开/两阶段大文件加载、保存/批处理退出及磁盘重载。

use super::ZeroViewApp;
use super::search::should_refresh_find_on_doc_change;
use super::state::{
    ActiveModal, ActivePopover, CloseConfirm, CloseScope, PendingFocusTarget, PendingJumpTarget,
    ReloadConfirm,
};
use crate::actions::ReloadFromDisk;
use crate::editor_view::{
    DocumentChangeMeta, EditorEvent, MarkdownEditor, normalize_path_lexical,
    resolve_relative_doc_target,
};
use crate::io_pool::{
    CancelToken, run_background_io, run_blocking_io, run_compute, run_interactive_io,
};
use gpui::{App, AppContext, Context, Entity, ScrollStrategy, Window};
use std::path::{Path, PathBuf};
use zeroview_core::{
    AsyncSavePayload, Document, StagedOpenResult, format_open_error, load_full_disk_snapshot,
    parse_disk_snapshot_bytes, read_disk_bytes_with_stamp, save_rope_to_disk,
};
use zeroview_workspace::{SidebarTab, is_markdown_file, is_remote_filesystem};

pub(super) const BUILTIN_README_MD: &str = include_str!("../../../../README.md");

/// 判断本地链接目标是否适合在 ZeroView 标签页中打开（Markdown 与常见纯文本/源码文件在编辑器打开，
/// PDF / Office / 图片 / 压缩包等二进制文件交由系统默认程序打开）。
fn should_open_link_in_editor(path: &Path) -> bool {
    if is_markdown_file(path) {
        return true;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return true;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "txt"
            | "text"
            | "log"
            | "csv"
            | "tsv"
            | "json"
            | "toml"
            | "yaml"
            | "yml"
            | "xml"
            | "html"
            | "htm"
            | "css"
            | "js"
            | "mjs"
            | "cjs"
            | "ts"
            | "tsx"
            | "jsx"
            | "rs"
            | "py"
            | "go"
            | "java"
            | "c"
            | "cpp"
            | "cc"
            | "h"
            | "hpp"
            | "sh"
            | "bash"
            | "zsh"
            | "ps1"
            | "bat"
            | "sql"
            | "ini"
            | "cfg"
            | "conf"
    )
}

fn path_to_file_url(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    if raw.starts_with('/') {
        format!("file://{raw}")
    } else {
        format!("file:///{raw}")
    }
}

/// 另存为成功后需要继续执行的收尾动作。
#[derive(Debug, Clone, PartialEq, Eq)]
enum SaveAfter {
    Nothing,
    CloseTab,
    CloseTabs(Vec<usize>),
    CloseWindow,
    Quit,
}

impl ZeroViewApp {
    pub(super) fn alloc_doc_id(&mut self) -> u64 {
        let id = self.next_doc_id;
        self.next_doc_id += 1;
        id
    }

    pub fn active_editor(&self) -> Option<Entity<MarkdownEditor>> {
        self.tabs.get(self.active_tab).cloned()
    }

    fn tab_index_by_doc_id(&self, doc_id: u64, cx: &App) -> Option<usize> {
        self.tabs.iter().position(|t| t.read(cx).doc.id == doc_id)
    }

    pub(super) fn find_tab_by_doc_id(
        &self,
        doc_id: u64,
        cx: &App,
    ) -> Option<Entity<MarkdownEditor>> {
        self.tab_index_by_doc_id(doc_id, cx)
            .map(|ix| self.tabs[ix].clone())
    }

    pub(super) fn is_active_doc(&self, doc_id: u64, cx: &App) -> bool {
        self.active_editor()
            .is_some_and(|active| active.read(cx).doc.id == doc_id)
    }

    pub(super) fn tab_index_by_path(&self, path: &Path, cx: &App) -> Option<usize> {
        let target = normalize_path_lexical(path);
        self.tabs.iter().position(|e| {
            e.read(cx).doc.path.as_deref().is_some_and(|p| {
                let norm = normalize_path_lexical(p);
                #[cfg(target_os = "windows")]
                {
                    norm.to_string_lossy()
                        .eq_ignore_ascii_case(&target.to_string_lossy())
                }
                #[cfg(not(target_os = "windows"))]
                {
                    norm == target
                }
            })
        })
    }

    pub(super) fn doc_parent_or_workspace_dir(&self, doc: &Document) -> Option<PathBuf> {
        doc.path
            .as_ref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .or_else(|| self.workspace.tree.root.clone())
    }

    // --- 统一文档生命周期单点钩子（为未来 Hot Exit 草稿快照预留接入边界） ---

    /// 文档编辑生命周期单点钩子：响应编辑器内容或脏状态变更。
    ///
    /// 未来 Hot Exit 将在此统一调度对应文档的防抖草稿快照持久化；
    /// 当前仅处理依赖旧文档版本的浮层收起、增量查找高亮同步与窗口重绘。
    pub(super) fn on_editor_document_changed(
        &mut self,
        ed: &Entity<MarkdownEditor>,
        meta: DocumentChangeMeta,
        cx: &mut Context<Self>,
    ) {
        self.schedule_draft_snapshot(ed, meta, cx);
        self.dismiss_doc_bound_picker_if_matches(Some(meta.doc_id), cx);
        if should_refresh_find_on_doc_change(
            self.find.core.visible,
            &mut self.find.core.suppress_refresh_change,
            meta,
        ) {
            self.refresh_find_matches_only(cx);
        }
        cx.notify();
    }

    /// 文档成功落盘生命周期单点钩子（覆盖手动保存、另存为、批量保存及自动保存）。
    ///
    /// 未来 Hot Exit 将在此统一清理该文档对应的草稿快照文件并更新恢复索引基线。
    pub(super) fn on_document_saved(&mut self, doc_id: u64) {
        self.discard_draft(doc_id);
    }

    /// 文档强制从磁盘全量重载成功生命周期单点钩子。
    ///
    /// 未来 Hot Exit 将在此统一丢弃被磁盘快照覆盖的未保存草稿缓存。
    pub(super) fn on_document_force_reloaded(&mut self, doc_id: u64) {
        self.discard_draft(doc_id);
    }

    /// 标签页移除生命周期单点钩子（关闭标签页及删除文件关联关闭均经此路径）。
    ///
    /// 统一清理工作区文档跟踪状态与待跳转记录，并为未来 Hot Exit 提供草稿回收单点入口。
    pub(super) fn on_tab_removed(&mut self, doc_id: u64) {
        self.workspace.clear_doc_tracking(doc_id);
        self.global_search.clear_pending_jump_for_doc(doc_id);
        self.discard_draft(doc_id);
    }

    pub(super) fn push_tab(&mut self, doc: Document, is_remote: bool, cx: &mut Context<Self>) {
        let doc_id = doc.id;
        let theme = self.theme.clone();
        let config = self.config.clone();
        let editor = cx.new(|cx| MarkdownEditor::new(doc, theme, config, cx));
        let sub = cx.subscribe(&editor, |this, ed, event, cx| match event {
            EditorEvent::DocumentChanged(meta) => {
                this.on_editor_document_changed(&ed, *meta, cx);
            }
            EditorEvent::OpenExternalFile { path, anchor } => {
                let jump = anchor.clone().map(PendingJumpTarget::HeadingAnchor);
                this.open_path_with_jump(path.clone(), true, jump, cx);
            }
            EditorEvent::OpenRelativeLink {
                target_path,
                doc_path,
                anchor,
            } => {
                this.open_relative_link_async(
                    target_path.clone(),
                    doc_path.clone(),
                    anchor.clone(),
                    cx,
                );
            }
            EditorEvent::Notify(msg) => {
                this.notify_toast(msg.clone(), cx);
            }
            EditorEvent::OutlineFocusChanged(next_idx) => {
                if this.active_editor().as_ref() == Some(&ed)
                    && this.config.sidebar_tab == SidebarTab::Outline
                {
                    if let Some(target_idx) = *next_idx {
                        this.scroll_outline_to_index(&ed.read(cx).doc, target_idx, cx);
                    }
                    cx.notify();
                }
            }
            EditorEvent::OpenContextMenu(req) => {
                if this.active_editor().as_ref() == Some(&ed) {
                    this.set_active_popover(Some(ActivePopover::EditorContext(req.clone())), cx);
                    cx.notify();
                }
            }
            EditorEvent::OpenCodeLangPicker(req) => {
                if this.active_editor().as_ref() == Some(&ed) {
                    this.overlays
                        .code_lang_input
                        .update(cx, |inp, cx| inp.set_text("", cx));
                    this.overlays.code_lang_selected = 0;
                    this.overlays
                        .code_lang_scroll
                        .scroll_to_item(0, ScrollStrategy::Top);
                    this.set_active_popover(Some(ActivePopover::CodeLangPicker(req.clone())), cx);
                    this.request_focus(PendingFocusTarget::CodeLangPicker);
                    cx.notify();
                }
            }
            EditorEvent::OpenHeadingLevelPicker(req) => {
                if this.active_editor().as_ref() == Some(&ed) {
                    let item_count = crate::panels::HEADING_PICKER_ITEMS.len();
                    this.overlays.heading_picker_selected = (req.current_level.saturating_sub(1)
                        as usize)
                        .min(item_count.saturating_sub(1));
                    this.set_active_popover(
                        Some(ActivePopover::HeadingLevelPicker(req.clone())),
                        cx,
                    );
                    this.request_focus(PendingFocusTarget::HeadingLevelPicker);
                    cx.notify();
                }
            }
        });
        self.clear_all_drag_sessions(cx);
        self.dismiss_active_popover(cx);
        self.workspace.doc_remote_flags.insert(doc_id, is_remote);
        self.tab_subs.push(sub);
        self.tabs.push(editor);
        self.active_tab = self.tabs.len() - 1;
        self.sync_watcher_targets(cx);
        cx.notify();
    }

    /// 切换或打开文档并完成可选跳转后，同步刷新查找高亮（不移动光标）与大纲滚动位置。
    fn sync_find_and_outline_after_tab_change(&mut self, cx: &mut Context<Self>) {
        if self.find.visible {
            self.refresh_find_matches_only(cx);
        }
        self.scroll_outline_to_active(cx);
    }

    fn activate_tab_slot(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.clear_all_drag_sessions(cx);
        self.dismiss_active_popover(cx);
        self.active_tab = ix;
    }

    /// 切换至已打开的标签页并执行可选跳转，保持跳转光标不被后续查找刷新拉走。
    pub(super) fn switch_to_existing_tab_with_jump(
        &mut self,
        existing: usize,
        focus_after: bool,
        jump_target: Option<PendingJumpTarget>,
        cx: &mut Context<Self>,
    ) {
        self.activate_tab_slot(existing, cx);
        if focus_after {
            self.request_focus(PendingFocusTarget::Editor);
        }
        if let Some(target) = jump_target {
            self.apply_or_queue_jump_on_tab(existing, target, cx);
        }
        self.sync_find_and_outline_after_tab_change(cx);
        self.sync_watcher_targets(cx);
        self.sync_active_document_async(cx);
        cx.notify();
    }

    pub fn new_empty_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let doc = Document::new(self.alloc_doc_id(), "", None);
        self.push_tab(doc, false, cx);
        if self.find.visible {
            self.refresh_find_matches_only(cx);
        }
        self.focus_active_editor(window, cx);
    }

    pub fn switch_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        self.activate_tab_slot(ix, cx);
        self.focus_active_editor(window, cx);
        self.sync_watcher_targets(cx);
        if self.find.visible {
            self.refresh_find_matches_only(cx);
        }
        if self.config.sidebar_tab == SidebarTab::Outline {
            self.scroll_outline_to_active(cx);
        }
        // 切换到另一篇文档时立即按需检查一次外部磁盘变动。
        self.sync_active_document_async(cx);
        cx.notify();
    }

    /// 关闭标签页：存在未保存修改时先弹出保存确认。
    pub fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() || !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        if self.tabs[ix].read(cx).doc.dirty {
            let title = self.tabs[ix].read(cx).doc.title();
            self.open_modal(
                ActiveModal::CloseConfirm(CloseConfirm {
                    scope: CloseScope::Tab(ix),
                    titles: vec![title],
                }),
                cx,
            );
            return;
        }
        self.close_tab_now(ix, window, cx);
    }

    fn close_tab_now(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        self.clear_all_drag_sessions(cx);
        self.remove_tab_at(ix, cx);
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    /// 移除指定标签页并修正活动标签索引（不负责焦点与重绘）。
    fn remove_tab_at(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        self.clear_all_drag_sessions(cx);
        self.tabs[ix].update(cx, |e, _| e.clear_block_drag_state());
        self.dismiss_active_popover(cx);
        let (doc_id, closed_readme) = {
            let r = self.tabs[ix].read(cx);
            (
                r.doc.id,
                r.doc.virtual_title.as_deref() == Some("README.md"),
            )
        };
        if closed_readme && !self.config.welcome_shown {
            self.config.welcome_shown = true;
            self.schedule_config_save(cx);
        }
        self.tabs.remove(ix);
        if ix < self.tab_subs.len() {
            let _ = self.tab_subs.remove(ix);
        }
        self.on_tab_removed(doc_id);
        if self
            .overlays
            .reload_confirm()
            .is_some_and(|r| r.doc_id == doc_id)
        {
            let _ = self.overlays.core.close_modal();
        }
        if self.tabs.is_empty() {
            self.enter_empty_state(cx);
        } else if ix < self.active_tab {
            self.active_tab -= 1;
        } else if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
        if self.find.visible && !self.tabs.is_empty() {
            self.refresh_find_matches_only(cx);
        }
        self.sync_watcher_targets(cx);
    }

    /// 一次性关闭多个标签页：按下标从后往前移除，避免索引错位。
    fn close_tabs_now(&mut self, indices: &[usize], window: &mut Window, cx: &mut Context<Self>) {
        self.clear_all_drag_sessions(cx);
        let mut sorted = indices.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        for &ix in sorted.iter().rev() {
            self.remove_tab_at(ix, cx);
        }
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    /// 批量关闭：目标都干净时直接关闭，否则汇总脏文档弹窗确认。
    fn request_close_tabs(
        &mut self,
        targets: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_all_drag_sessions(cx);
        let mut targets: Vec<usize> = targets
            .into_iter()
            .filter(|ix| *ix < self.tabs.len())
            .collect();
        targets.sort_unstable();
        targets.dedup();
        if targets.is_empty() {
            return;
        }
        let dirty_titles: Vec<String> = targets
            .iter()
            .filter(|ix| self.tabs[**ix].read(cx).doc.dirty)
            .map(|ix| self.tabs[*ix].read(cx).doc.title())
            .collect();
        if dirty_titles.is_empty() {
            self.close_tabs_now(&targets, window, cx);
            return;
        }
        self.open_modal(
            ActiveModal::CloseConfirm(CloseConfirm {
                scope: CloseScope::Tabs(targets),
                titles: dirty_titles,
            }),
            cx,
        );
    }

    /// 关闭除 `keep_ix` 之外的所有标签页。
    pub fn close_other_tabs(
        &mut self,
        keep_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if keep_ix >= self.tabs.len() || self.tabs.len() <= 1 {
            self.notify_toast("没有其他标签页可关闭", cx);
            return;
        }
        let targets = (0..self.tabs.len()).filter(|&ix| ix != keep_ix).collect();
        self.request_close_tabs(targets, window, cx);
    }

    /// 关闭所有没有未保存修改的标签页；有未保存修改的标签页保留。
    pub fn close_saved_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            self.notify_toast("没有可关闭的标签页", cx);
            return;
        }
        let targets: Vec<usize> = (0..self.tabs.len())
            .filter(|&ix| !self.tabs[ix].read(cx).doc.dirty)
            .collect();
        if targets.is_empty() {
            self.notify_toast("没有已保存的标签页可关闭", cx);
            return;
        }
        self.close_tabs_now(&targets, window, cx);
    }

    /// 关闭全部标签页。
    pub fn close_all_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let targets: Vec<usize> = (0..self.tabs.len()).collect();
        if targets.is_empty() {
            self.notify_toast("没有可关闭的标签页", cx);
            return;
        }
        self.request_close_tabs(targets, window, cx);
    }

    // --- 关闭与退出时的保存确认 ---

    /// 收集所有存在未保存修改的标签页。
    fn dirty_tab_indices(&self, cx: &App) -> Vec<usize> {
        self.tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.read(cx).doc.dirty)
            .map(|(ix, _)| ix)
            .collect()
    }

    /// 检查当前窗口是否存在未保存修改的标签页。
    pub fn has_unsaved_tabs(&self, cx: &App) -> bool {
        self.tabs.iter().any(|tab| tab.read(cx).doc.dirty)
    }

    /// 检查除当前窗口外，是否还有其他 `ZeroViewApp` 窗口存在未保存修改。
    fn has_other_dirty_windows(&self, window: &Window, cx: &App) -> bool {
        let current_id = window.window_handle().window_id();
        cx.windows().into_iter().any(|handle| {
            if handle.window_id() == current_id {
                return false;
            }
            handle
                .downcast::<ZeroViewApp>()
                .and_then(|zv_win| {
                    zv_win
                        .read_with(cx, |app, cx| app.has_unsaved_tabs(cx))
                        .ok()
                })
                .unwrap_or(false)
        })
    }

    /// 多窗口安全退出收尾：若还有其他含未保存文档的窗口，关闭当前窗口并续派全局安全退出；否则直接退出。
    fn finish_quit_scope(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_other_dirty_windows(window, cx) {
            window.remove_window();
            cx.defer(crate::dispatch_safe_quit);
        } else {
            cx.quit();
        }
    }

    fn build_close_confirm(&self, scope: CloseScope, cx: &App) -> CloseConfirm {
        let titles = self
            .tabs
            .iter()
            .filter(|tab| tab.read(cx).doc.dirty)
            .map(|tab| tab.read(cx).doc.title())
            .collect();
        CloseConfirm { scope, titles }
    }

    /// 退出整个应用（菜单 / Cmd+Q / Ctrl+Q）：有未保存修改时先询问。
    pub fn request_quit(&mut self, cx: &mut Context<Self>) {
        self.clear_all_drag_sessions(cx);
        if self.overlays.core.is_confirm_modal() {
            return;
        }
        if !self.dirty_tab_indices(cx).is_empty() {
            let confirm = self.build_close_confirm(CloseScope::Quit, cx);
            self.open_modal(ActiveModal::CloseConfirm(confirm), cx);
            return;
        }
        // 当前窗口无未保存改动时，通过 defer 归还实体借用后再交由全局路由检查其余窗口。
        cx.defer(crate::dispatch_safe_quit);
    }

    /// 由 `on_window_should_close` 调用：返回 false 可阻止当前窗口关闭。
    pub fn should_allow_window_close(&mut self, cx: &mut Context<Self>) -> bool {
        self.clear_all_drag_sessions(cx);
        if self.overlays.core.is_confirm_modal() {
            return false;
        }
        if self.dirty_tab_indices(cx).is_empty() {
            return true;
        }
        let confirm = self.build_close_confirm(CloseScope::Window, cx);
        self.open_modal(ActiveModal::CloseConfirm(confirm), cx);
        false
    }

    pub fn cancel_pending_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlays.is_close_confirm_open() {
            self.close_modal(Some(window), cx);
        }
    }

    /// “保存并关闭 / 保存并退出”（全部通过后台 I/O 池异步落盘，绝不卡死主线程）。
    pub fn confirm_close_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.overlays.close_confirm().cloned() else {
            return;
        };
        self.close_modal(Some(window), cx);
        match confirm.scope {
            CloseScope::Tab(ix) if ix < self.tabs.len() => {
                let ed = self.tabs[ix].clone();
                let (doc_id, title) = {
                    let doc = &ed.read(cx).doc;
                    (doc.id, doc.title())
                };
                if self.workspace.reloading_doc_ids.contains(&doc_id) {
                    self.notify_toast(format!("「{title}」正在从磁盘重新加载，请稍后再保存"), cx);
                    return;
                }
                Self::commit_editor_preedit(&ed, cx);
                if let Some(payload) = ed.read(cx).doc.prepare_async_save() {
                    if !self.workspace.saving_doc_ids.insert(doc_id) {
                        return;
                    }
                    self.run_async_save_batch(
                        vec![(doc_id, payload)],
                        window,
                        cx,
                        move |this, window, cx| {
                            if let Some(cur_ix) = this.tab_index_by_doc_id(doc_id, cx) {
                                this.close_tab_now(cur_ix, window, cx);
                            }
                        },
                    );
                } else {
                    // 未命名的文档先另存为，保存成功后再关闭。
                    self.save_tab_as_then(ix, SaveAfter::CloseTab, window, cx);
                }
            }
            CloseScope::Tab(_) => {}
            CloseScope::Tabs(targets) => self.save_dirty_then_close_tabs(targets, window, cx),
            CloseScope::Window => self.save_dirty_then_finish(false, window, cx),
            CloseScope::Quit => self.save_dirty_then_finish(true, window, cx),
        }
    }

    /// “不保存”。
    pub fn confirm_close_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.overlays.close_confirm().cloned() else {
            return;
        };
        self.close_modal(None, cx);
        match confirm.scope {
            CloseScope::Tab(ix) if ix < self.tabs.len() => self.close_tab_now(ix, window, cx),
            CloseScope::Tab(_) => {}
            CloseScope::Tabs(targets) => self.close_tabs_now(&targets, window, cx),
            CloseScope::Window => window.remove_window(),
            CloseScope::Quit => self.finish_quit_scope(window, cx),
        }
    }

    fn any_tab_reloading(&self, indices: &[usize], cx: &App) -> bool {
        indices.iter().any(|&ix| {
            self.tabs.get(ix).is_some_and(|t| {
                self.workspace
                    .reloading_doc_ids
                    .contains(&t.read(cx).doc.id)
            })
        })
    }

    fn collect_dirty_save_jobs(
        &mut self,
        indices: &[usize],
        cx: &mut Context<Self>,
    ) -> Vec<(u64, AsyncSavePayload)> {
        let mut jobs = Vec::new();
        for &ix in indices {
            let Some(ed) = self.tabs.get(ix).cloned() else {
                continue;
            };
            Self::commit_editor_preedit(&ed, cx);
            let doc = &ed.read(cx).doc;
            if doc.dirty
                && let Some(payload) = doc.prepare_async_save()
                && self.workspace.saving_doc_ids.insert(doc.id)
            {
                jobs.push((doc.id, payload));
            }
        }
        jobs
    }

    /// 通用批量异步写盘管道：将多个文档的 `AsyncSavePayload` 交给后台 I/O 池流式落盘，
    /// 全部成功后在主线程提交保存基线并执行后续回调。
    fn run_async_save_batch(
        &mut self,
        jobs: Vec<(u64, AsyncSavePayload)>,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_all_saved: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if jobs.is_empty() {
            on_all_saved(self, window, cx);
            return;
        }
        let wh = window.window_handle();
        let job_ids: Vec<u64> = jobs.iter().map(|(id, _)| *id).collect();
        cx.spawn(async move |this, cx| {
            let results = run_blocking_io(move || {
                let mut done = Vec::with_capacity(jobs.len());
                for (doc_id, payload) in jobs {
                    match save_rope_to_disk(&payload.path, &payload.rope, payload.file_format) {
                        Ok(stamp) => done.push((
                            doc_id,
                            payload.revision,
                            payload.saved_len,
                            payload.saved_hash,
                            stamp,
                        )),
                        Err(err) => return Err((done, err)),
                    }
                }
                Ok(done)
            })
            .await;
            let _ = cx.update_window(wh, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    for id in &job_ids {
                        this.workspace.saving_doc_ids.remove(id);
                    }
                    let (saved, err_opt) = match results {
                        Ok(done) => (done, None),
                        Err((done, err)) => (done, Some(err)),
                    };
                    for (doc_id, rev, saved_len, saved_hash, stamp) in saved {
                        if let Some(tab) = this.find_tab_by_doc_id(doc_id, cx) {
                            tab.update(cx, |e, _| {
                                e.doc
                                    .finish_async_save(rev, saved_len, saved_hash, Some(stamp));
                            });
                            this.on_document_saved(doc_id);
                        }
                    }
                    if let Some(err) = err_opt {
                        this.notify_error_toast(format!("保存失败：{err}"), cx);
                        return;
                    }
                    on_all_saved(this, window, cx);
                });
            });
        })
        .detach();
    }

    /// 批量关闭前异步保存所有已命名脏文档；未命名的文档逐个弹出另存为。
    fn save_dirty_then_close_tabs(
        &mut self,
        targets: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.any_tab_reloading(&targets, cx) {
            self.notify_toast("有文档正在从磁盘重新加载，请稍后再保存关闭", cx);
            return;
        }
        let target_doc_ids: Vec<u64> = targets
            .iter()
            .filter_map(|&ix| self.tabs.get(ix).map(|t| t.read(cx).doc.id))
            .collect();
        let jobs = self.collect_dirty_save_jobs(&targets, cx);
        let finish = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let cur_targets: Vec<usize> = this
                .tabs
                .iter()
                .enumerate()
                .filter_map(|(ix, t)| target_doc_ids.contains(&t.read(cx).doc.id).then_some(ix))
                .collect();
            let unnamed = cur_targets.iter().copied().find(|&ix| {
                let doc = &this.tabs[ix].read(cx).doc;
                doc.dirty && doc.path.is_none()
            });
            match unnamed {
                Some(ix) => {
                    this.save_tab_as_then(ix, SaveAfter::CloseTabs(cur_targets), window, cx)
                }
                None => this.close_tabs_now(&cur_targets, window, cx),
            }
        };
        self.run_async_save_batch(jobs, window, cx, finish);
    }

    /// 关闭窗口或退出前异步保存所有已命名脏文档；未命名的文档逐个弹出另存为。
    fn save_dirty_then_finish(
        &mut self,
        is_quit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dirty_indices = self.dirty_tab_indices(cx);
        if self.any_tab_reloading(&dirty_indices, cx) {
            let msg = if is_quit {
                "有文档正在从磁盘重新加载，请稍后再保存退出"
            } else {
                "有文档正在从磁盘重新加载，请稍后再保存关闭"
            };
            self.notify_toast(msg, cx);
            return;
        }
        let jobs = self.collect_dirty_save_jobs(&dirty_indices, cx);
        let finish = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let unnamed = this
                .dirty_tab_indices(cx)
                .into_iter()
                .find(|ix| this.tabs[*ix].read(cx).doc.path.is_none());
            match unnamed {
                Some(ix) => this.save_tab_as_then(
                    ix,
                    if is_quit {
                        SaveAfter::Quit
                    } else {
                        SaveAfter::CloseWindow
                    },
                    window,
                    cx,
                ),
                None if is_quit => this.finish_quit_scope(window, cx),
                None => window.remove_window(),
            }
        };
        self.run_async_save_batch(jobs, window, cx, finish);
    }

    pub fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_path_impl(path, true, cx);
        self.focus_active_editor(window, cx);
    }

    pub(super) fn open_path_impl(
        &mut self,
        path: PathBuf,
        focus_after: bool,
        cx: &mut Context<Self>,
    ) {
        self.open_path_with_jump(path, focus_after, None, cx);
    }

    /// 异步解析相对路径 / 工作区根相对路径并在目标文件内精准定位可选 `#heading` 锚点。
    fn open_relative_link_async(
        &mut self,
        target_path: String,
        doc_path: Option<PathBuf>,
        anchor: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let workspace_root = self.workspace.tree.root.clone();
        let target_bg = target_path.clone();
        cx.spawn(async move |this, cx| {
            let resolved = run_blocking_io(move || {
                resolve_relative_doc_target(
                    doc_path.as_deref(),
                    workspace_root.as_deref(),
                    &target_bg,
                )
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(existing) = resolved {
                    if should_open_link_in_editor(&existing) {
                        let jump = anchor.map(PendingJumpTarget::HeadingAnchor);
                        this.open_path_with_jump(existing, true, jump, cx);
                    } else {
                        let url = path_to_file_url(&existing);
                        cx.open_url(&url);
                    }
                } else {
                    this.notify_toast(format!("未找到目标文件：{target_path}"), cx);
                }
            });
        })
        .detach();
    }

    /// 针对目标标签页执行精确字节区间或 `#heading` 锚点跳转；
    /// 若大文件仍在二阶段加载且目标尚未出现在预览区，则暂存待二阶段完成后自动跳转。
    fn apply_or_queue_jump_on_tab(
        &mut self,
        tab_ix: usize,
        target: PendingJumpTarget,
        cx: &mut Context<Self>,
    ) {
        let Some(ed) = self.tabs.get(tab_ix).cloned() else {
            return;
        };
        match target {
            PendingJumpTarget::ByteRange(range) => {
                let (doc_id, can_jump_now) = {
                    let doc = &ed.read(cx).doc;
                    (
                        doc.id,
                        !doc.is_loading_full || range.end <= doc.buffer.len_bytes(),
                    )
                };
                if can_jump_now {
                    self.global_search.clear_pending_jump_for_doc(doc_id);
                    ed.update(cx, |e, cx| e.jump_to_match_range(range, cx));
                } else {
                    self.global_search
                        .pending_jump_by_doc_id
                        .insert(doc_id, PendingJumpTarget::ByteRange(range));
                }
            }
            PendingJumpTarget::HeadingAnchor(anchor) => {
                let (doc_id, is_loading_full) = {
                    let doc = &ed.read(cx).doc;
                    (doc.id, doc.is_loading_full)
                };
                let jumped = ed.update(cx, |e, cx| e.jump_to_anchor_silent(&anchor, cx));
                if jumped {
                    self.global_search.clear_pending_jump_for_doc(doc_id);
                } else if is_loading_full {
                    self.global_search
                        .pending_jump_by_doc_id
                        .insert(doc_id, PendingJumpTarget::HeadingAnchor(anchor));
                } else {
                    self.global_search.clear_pending_jump_for_doc(doc_id);
                    self.notify_toast(format!("已打开文档，但未找到标题锚点 #{anchor}"), cx);
                }
            }
        }
    }

    /// 阶段 1 打开完成后统一创建标签、应用待定跳转并同步查找与大纲状态。
    fn finish_staged_open_tab(
        &mut self,
        doc: Document,
        path: &Path,
        is_remote: bool,
        focus_after: bool,
        pending_target: Option<PendingJumpTarget>,
        cx: &mut Context<Self>,
    ) {
        log::info!(
            target: "zeroview",
            "打开文档: {} ({} 字节, remote={is_remote})",
            path.display(),
            doc.buffer.len_bytes()
        );
        self.config.record_recent_file(path);
        self.schedule_config_save(cx);
        self.sync_native_menus(cx);
        // 打开单个文件只打开文件本身，不再自动把所在文件夹作为工作区打开。
        self.push_tab(doc, is_remote, cx);
        if focus_after {
            self.request_editor_focus_if_idle(None, cx);
        }
        if let Some(target) = pending_target {
            self.apply_or_queue_jump_on_tab(self.active_tab, target, cx);
        }
        self.sync_find_and_outline_after_tab_change(cx);
    }

    pub(super) fn open_path_with_jump(
        &mut self,
        path: PathBuf,
        focus_after: bool,
        jump_target: Option<PendingJumpTarget>,
        cx: &mut Context<Self>,
    ) {
        let path = normalize_path_lexical(&if path.is_relative() {
            std::env::current_dir()
                .map(|cwd| cwd.join(&path))
                .unwrap_or(path)
        } else {
            path
        });
        if let Some(existing) = self.tab_index_by_path(&path, cx) {
            self.switch_to_existing_tab_with_jump(existing, focus_after, jump_target, cx);
            return;
        }
        if let Some(target) = jump_target {
            self.global_search
                .pending_jump_by_path
                .insert(path.clone(), target);
        } else {
            self.global_search.pending_jump_by_path.remove(&path);
        }
        if !self.workspace.opening_paths.insert(path.clone()) {
            return;
        }
        let id = self.alloc_doc_id();
        cx.spawn(async move |this, cx| {
            let path_bg = path.clone();
            // 阶段 1 走高优交互 I/O 池：小文件直接完整打开；>=4MB 大文件仅读前 256KB 秒开首屏预览。
            let result = run_interactive_io(move || {
                let res = Document::open_file_staged(id, &path_bg);
                let is_remote = if res.is_ok() {
                    is_remote_filesystem(&path_bg)
                } else {
                    false
                };
                (res, is_remote)
            })
            .await;

            let (res, is_remote) = result;
            let _ = this.update(cx, |this, cx| {
                this.workspace.opening_paths.remove(&path);
                let pending_range = this.global_search.pending_jump_by_path.remove(&path);
                if let Some(existing) = this.tab_index_by_path(&path, cx) {
                    this.switch_to_existing_tab_with_jump(existing, focus_after, pending_range, cx);
                    return;
                }
                match res {
                    Ok(StagedOpenResult::Complete(doc)) => {
                        this.finish_staged_open_tab(
                            doc,
                            &path,
                            is_remote,
                            focus_after,
                            pending_range,
                            cx,
                        );
                    }
                    Ok(StagedOpenResult::Preview { doc, total_bytes }) => {
                        log::info!(
                            target: "zeroview",
                            "大文件预览打开: {} ({} 字节，后台加载全文)",
                            path.display(),
                            total_bytes
                        );
                        let doc_id = doc.id;
                        this.finish_staged_open_tab(
                            doc,
                            &path,
                            is_remote,
                            focus_after,
                            pending_range,
                            cx,
                        );
                        this.spawn_staged_full_load(doc_id, path.clone(), total_bytes, cx);
                    }
                    Err(err) => {
                        log::warn!(
                            target: "zeroview",
                            "打开文档失败: {}: {err}",
                            path.display()
                        );
                        this.notify_error_toast(format_open_error(&path, &err), cx);
                    }
                }
            });
        })
        .detach();
    }

    /// 两阶段大文件打开的第二阶段：
    /// 低优 I/O 池读取完整字节 → 校验取消令牌 → CPU 计算池解析全量块/大纲/统计 → 主线程 O(1) 无缝切换。
    fn spawn_staged_full_load(
        &mut self,
        doc_id: u64,
        path: PathBuf,
        total_bytes: u64,
        cx: &mut Context<Self>,
    ) {
        let cancel = CancelToken::new();
        if let Some(old) = self
            .workspace
            .staged_load_cancels
            .insert(doc_id, cancel.clone())
        {
            old.cancel();
        }
        cx.spawn(async move |this, cx| {
            let cancel_io = cancel.clone();
            let path_io = path.clone();
            let read_res = run_background_io(move || {
                if cancel_io.is_cancelled() {
                    return Ok(None);
                }
                read_disk_bytes_with_stamp(&path_io).map(Some)
            })
            .await;

            let (stamp, raw_bytes) = match read_res {
                Ok(Some(pair)) => pair,
                Ok(None) => return,
                Err(err) => {
                    log::warn!(
                        target: "zeroview",
                        "大文件后台全文加载失败: {}: {err}",
                        path.display()
                    );
                    let _ = this.update(cx, |this, cx| {
                        this.workspace.staged_load_cancels.remove(&doc_id);
                        this.global_search.clear_pending_jump_for_doc(doc_id);
                        if !cancel.is_cancelled() {
                            this.notify_error_toast(
                                format!("大文件后台全文加载失败（保持只读预览以防截断）：{err}"),
                                cx,
                            );
                        }
                    });
                    return;
                }
            };

            if cancel.is_cancelled() {
                return;
            }
            let cancel_cpu = cancel.clone();
            let snapshot = run_compute(move || {
                if cancel_cpu.is_cancelled() {
                    return None;
                }
                Some(parse_disk_snapshot_bytes(&raw_bytes))
            })
            .await;

            let Some(snapshot) = snapshot else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.workspace.staged_load_cancels.remove(&doc_id);
                if cancel.is_cancelled() {
                    return;
                }
                let Some(target_ed) = this.find_tab_by_doc_id(doc_id, cx) else {
                    return;
                };
                target_ed.update(cx, |ed, cx| ed.finish_staged_load(stamp, snapshot, cx));
                if let Some(pending_target) =
                    this.global_search.pending_jump_by_doc_id.remove(&doc_id)
                {
                    match pending_target {
                        PendingJumpTarget::ByteRange(pending_range) => {
                            target_ed
                                .update(cx, |ed, cx| ed.jump_to_match_range(pending_range, cx));
                        }
                        PendingJumpTarget::HeadingAnchor(anchor) => {
                            let jumped = target_ed
                                .update(cx, |ed, cx| ed.jump_to_anchor_silent(&anchor, cx));
                            if !jumped {
                                this.notify_toast(
                                    format!("已完整加载大文件，但未找到标题锚点 #{anchor}"),
                                    cx,
                                );
                            }
                        }
                    }
                }
                if this.is_active_doc(doc_id, cx) {
                    this.sync_find_and_outline_after_tab_change(cx);
                }
                this.sync_watcher_targets(cx);
                log::info!(
                    target: "zeroview",
                    "大文件全文加载完成: doc_id={doc_id}, {total_bytes} 字节"
                );
                let mb = (total_bytes as f64) / (1024.0 * 1024.0);
                this.notify_toast(format!("已完整加载大文件（{mb:.1} MB）"), cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_builtin_readme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self
            .tabs
            .iter()
            .position(|t| t.read(cx).doc.virtual_title.as_deref() == Some("README.md"))
        {
            self.switch_tab(ix, window, cx);
            return;
        }
        let doc = Document::new(self.alloc_doc_id(), BUILTIN_README_MD, None)
            .with_virtual_title("README.md");
        self.push_tab(doc, false, cx);
        self.sync_find_and_outline_after_tab_change(cx);
        self.focus_active_editor(window, cx);
    }

    // --- File Dialogs ---

    pub fn prompt_open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start_dir = self
            .active_editor()
            .and_then(|e| self.doc_parent_or_workspace_dir(&e.read(cx).doc))
            .or_else(|| self.workspace.tree.root.clone());
        let weak = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                let mut dialog = rfd::AsyncFileDialog::new()
                    .set_title("Open Markdown File")
                    .add_filter("Markdown", &["md", "markdown", "mdown", "mkd", "txt"])
                    .add_filter("All Files", &["*"]);
                if let Some(dir) = start_dir {
                    dialog = dialog.set_directory(dir);
                }
                let Some(files) = dialog.pick_files().await else {
                    return;
                };
                let paths: Vec<PathBuf> =
                    files.into_iter().map(|f| f.path().to_path_buf()).collect();
                let _ = cx.update(|window, cx| {
                    if let Some(entity) = weak.upgrade() {
                        entity.update(cx, |this, cx| {
                            for p in paths {
                                this.open_path(p, window, cx);
                            }
                        });
                    }
                });
            })
            .detach();
    }

    pub fn prompt_open_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start_dir = self.workspace.tree.root.clone();
        let weak = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                let mut dialog = rfd::AsyncFileDialog::new().set_title("Open Workspace Folder");
                if let Some(dir) = start_dir {
                    dialog = dialog.set_directory(dir);
                }
                let Some(folder) = dialog.pick_folder().await else {
                    return;
                };
                let dir = folder.path().to_path_buf();
                let _ = cx.update(|_, cx| {
                    if let Some(entity) = weak.upgrade() {
                        entity.update(cx, |this, cx| this.set_workspace_root(dir, cx));
                    }
                });
            })
            .detach();
    }

    /// 手动写盘前提交活跃 IME 预编辑，避免漏写或保留过期组合区间。
    fn commit_editor_preedit(ed: &Entity<MarkdownEditor>, cx: &mut Context<Self>) {
        ed.update(cx, |ed, cx| {
            let _ = ed.commit_composition_before_save(cx);
        });
    }

    pub fn save_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        self.save_editor_tab(ed, window, cx);
    }

    /// 按文档 ID 触发手动保存（供外部冲突警示横幅「以本地覆盖保存」按钮复用）。
    pub fn save_tab_by_doc_id(&mut self, doc_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.find_tab_by_doc_id(doc_id, cx) else {
            return;
        };
        self.save_editor_tab(ed, window, cx);
    }

    /// 校验文档未处于大文件加载或磁盘重载中，并提交 IME 预编辑，通过后返回 `doc_id`。
    fn prepare_tab_for_save(
        &mut self,
        ed: &Entity<MarkdownEditor>,
        loading_msg: &str,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let (doc_id, title, is_loading_full) = {
            let doc = &ed.read(cx).doc;
            (doc.id, doc.title(), doc.is_loading_full)
        };
        if is_loading_full {
            self.notify_toast(loading_msg, cx);
            return None;
        }
        if self.workspace.reloading_doc_ids.contains(&doc_id) {
            self.notify_toast(format!("「{title}」正在从磁盘重新加载，请稍后再保存"), cx);
            return None;
        }
        Self::commit_editor_preedit(ed, cx);
        Some(doc_id)
    }

    fn save_editor_tab(
        &mut self,
        ed: Entity<MarkdownEditor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc_id) =
            self.prepare_tab_for_save(&ed, "大文件全文仍在后台加载中，加载完成后即可保存", cx)
        else {
            return;
        };
        let (was_missing, payload) = {
            let r = ed.read(cx);
            (r.doc.disk_missing, r.doc.prepare_async_save())
        };
        let Some(payload) = payload else {
            if let Some(ix) = self.tab_index_by_doc_id(doc_id, cx) {
                self.save_tab_as_then(ix, SaveAfter::Nothing, window, cx);
            }
            return;
        };
        if !self.workspace.saving_doc_ids.insert(doc_id) {
            return;
        }
        let save_path = payload.path.clone();
        cx.spawn(async move |this, cx| {
            let res = run_blocking_io(move || {
                let stamp = save_rope_to_disk(&payload.path, &payload.rope, payload.file_format);
                (
                    payload.revision,
                    payload.saved_len,
                    payload.saved_hash,
                    stamp,
                )
            })
            .await;

            let (rev, saved_len, saved_hash, stamp_res) = res;
            let _ = this.update(cx, |this, cx| {
                this.workspace.saving_doc_ids.remove(&doc_id);
                match stamp_res {
                    Ok(stamp) => {
                        log::info!(
                            target: "zeroview",
                            "保存文档: {} ({saved_len} 字节)",
                            save_path.display()
                        );
                        if let Some(target_ed) = this.find_tab_by_doc_id(doc_id, cx) {
                            target_ed.update(cx, |e, _| {
                                e.doc
                                    .finish_async_save(rev, saved_len, saved_hash, Some(stamp));
                            });
                            this.on_document_saved(doc_id);
                        }
                        if was_missing {
                            this.request_workspace_refresh_async(cx);
                        }
                        this.notify_toast("Saved", cx);
                    }
                    Err(err) => {
                        log::warn!(
                            target: "zeroview",
                            "保存文档失败: {}: {err}",
                            save_path.display()
                        );
                        this.notify_error_toast(format!("Save failed: {err}"), cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn prompt_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ix = self.active_tab;
        self.save_tab_as_then(ix, SaveAfter::Nothing, window, cx);
    }

    /// 为指定标签页弹出另存为对话框，保存成功后继续执行 `after`。
    fn save_tab_as_then(
        &mut self,
        ix: usize,
        after: SaveAfter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ed) = self.tabs.get(ix).cloned() else {
            return;
        };
        if self
            .prepare_tab_for_save(&ed, "大文件全文仍在后台加载中，加载完成后即可另存为", cx)
            .is_none()
        {
            return;
        }
        let (doc_id, dir, title, rope, rev, saved_len, file_format) = {
            let r = ed.read(cx);
            (
                r.doc.id,
                self.doc_parent_or_workspace_dir(&r.doc),
                r.doc.title(),
                r.doc.buffer.rope_snapshot(),
                r.doc.edit_revision,
                r.doc.buffer.len_bytes(),
                r.doc.file_format,
            )
        };
        let weak = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                let mut dialog = rfd::AsyncFileDialog::new()
                    .set_title("Save Markdown As")
                    .set_file_name(&title)
                    .add_filter("Markdown", &["md", "markdown"])
                    .add_filter("All Files", &["*"]);
                if let Some(d) = dir {
                    dialog = dialog.set_directory(d);
                }
                let Some(file) = dialog.save_file().await else {
                    return;
                };
                let dest = file.path().to_path_buf();
                let dest_bg = dest.clone();
                let (stamp_res, is_remote) = run_blocking_io(move || {
                    let res = save_rope_to_disk(&dest_bg, &rope, file_format);
                    let remote = res.is_ok() && is_remote_filesystem(&dest_bg);
                    (res, remote)
                })
                .await;
                let _ = cx.update(|window, cx| {
                    if let Some(entity) = weak.upgrade() {
                        entity.update(cx, |this, cx| match stamp_res {
                            Ok(stamp) => {
                                log::info!(
                                    target: "zeroview",
                                    "另存为: {} ({saved_len} 字节)",
                                    dest.display()
                                );
                                ed.update(cx, |e, _| {
                                    e.doc.path = Some(dest.clone());
                                    e.doc.finish_async_save(rev, saved_len, 0, Some(stamp));
                                });
                                this.on_document_saved(doc_id);
                                this.workspace.doc_remote_flags.insert(doc_id, is_remote);
                                this.config.record_recent_file(&dest);
                                this.schedule_config_save(cx);
                                this.sync_native_menus(cx);
                                this.request_workspace_refresh_async(cx);
                                this.sync_watcher_targets(cx);
                                this.notify_toast(format!("Saved {}", dest.display()), cx);
                                this.run_save_after(ix, after, window, cx);
                            }
                            Err(err) => {
                                log::warn!(
                                    target: "zeroview",
                                    "另存为失败: {}: {err}",
                                    dest.display()
                                );
                                this.notify_error_toast(format!("Save failed: {err}"), cx);
                            }
                        });
                    }
                });
            })
            .detach();
    }

    fn run_save_after(
        &mut self,
        ix: usize,
        after: SaveAfter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match after {
            SaveAfter::Nothing => {}
            SaveAfter::CloseTab => {
                if ix < self.tabs.len() {
                    self.close_tab_now(ix, window, cx);
                }
            }
            SaveAfter::CloseTabs(targets) => {
                self.save_dirty_then_close_tabs(targets, window, cx);
            }
            SaveAfter::CloseWindow => self.save_dirty_then_finish(false, window, cx),
            SaveAfter::Quit => self.save_dirty_then_finish(true, window, cx),
        }
    }

    // --- 磁盘强制重载 ---

    pub fn on_reload_from_disk(
        &mut self,
        _: &ReloadFromDisk,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        let Some(ed) = self.active_editor() else {
            return;
        };
        let (doc_id, title, path, dirty) = {
            let doc = &ed.read(cx).doc;
            let Some(p) = doc.path.clone() else {
                self.notify_toast("未保存的新建文档无法从磁盘重新加载", cx);
                return;
            };
            (doc.id, doc.title(), p, doc.dirty)
        };
        if self.workspace.reloading_doc_ids.contains(&doc_id) {
            return;
        }
        if dirty {
            self.open_modal(
                ActiveModal::ReloadConfirm(ReloadConfirm {
                    doc_id,
                    title,
                    path,
                }),
                cx,
            );
        } else {
            self.force_reload_tab(doc_id, cx);
        }
    }

    /// 异步从磁盘强制全量重载指定标签页，覆盖内存内容并清理冲突标记。
    pub fn force_reload_tab(&mut self, doc_id: u64, cx: &mut Context<Self>) {
        if self.overlays.reload_confirm().is_some() {
            self.close_modal(None, cx);
        }
        self.dismiss_doc_bound_picker_if_matches(Some(doc_id), cx);
        let Some(ed) = self.find_tab_by_doc_id(doc_id, cx) else {
            return;
        };
        ed.update(cx, |e, cx| {
            if e.clear_block_drag_state() {
                cx.notify();
            }
        });
        let (path, title) = {
            let doc = &ed.read(cx).doc;
            let Some(path) = doc.path.clone() else {
                return;
            };
            (path, doc.title())
        };
        if self.workspace.saving_doc_ids.contains(&doc_id) {
            self.notify_toast(format!("「{title}」正在保存，请稍后再重新加载"), cx);
            return;
        }
        if !self.workspace.reloading_doc_ids.insert(doc_id) {
            return;
        }
        self.workspace.cancel_staged_load(doc_id);
        self.global_search.clear_pending_jump_for_doc(doc_id);
        let reload_path = path.clone();
        cx.spawn(async move |this, cx| {
            let res = run_blocking_io(move || load_full_disk_snapshot(&path)).await;
            let _ = this.update(cx, |this, cx| {
                this.workspace.reloading_doc_ids.remove(&doc_id);
                match res {
                    Ok((stamp, snapshot)) => {
                        log::info!(
                            target: "zeroview",
                            "从磁盘重新加载文档: {} ({title})",
                            reload_path.display()
                        );
                        if let Some(target) = this.find_tab_by_doc_id(doc_id, cx) {
                            target.update(cx, |ed, cx| {
                                let _ = ed.commit_composition_before_save(cx);
                                ed.doc.force_replace_with_disk_snapshot(stamp, snapshot);
                                ed.doc.is_loading_full = false;
                                ed.doc.loading_total_bytes = None;
                                ed.reset_layout_after_reload();
                                cx.notify();
                            });
                            this.on_document_force_reloaded(doc_id);
                            this.dismiss_doc_bound_picker_if_matches(Some(doc_id), cx);
                            if this.find.visible && this.is_active_doc(doc_id, cx) {
                                this.refresh_find_matches_only(cx);
                            }
                            this.request_editor_focus_if_idle(Some(doc_id), cx);
                            this.notify_toast(format!("已从磁盘重新加载「{title}」"), cx);
                        }
                    }
                    Err(err) => {
                        log::warn!(
                            target: "zeroview",
                            "从磁盘重新加载文档失败: {}: {err}",
                            reload_path.display()
                        );
                        this.request_editor_focus_if_idle(Some(doc_id), cx);
                        this.notify_error_toast(format!("重新加载失败: {err}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
