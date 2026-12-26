//! 工作区目录树同步、文件监听三通道事件循环、异步自动保存与文件/文件夹 CRUD 管理。

use super::ZeroViewApp;
use super::state::{ActiveModal, DeleteConfirm, DeleteConfirmMode, SidebarInlineEdit};
use crate::io_pool::{WatcherCmd, WatcherEvent, run_background_io, run_blocking_io};
use gpui::{Context, Window};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use zeroview_core::{Document, ReloadOutcome, probe_external_file_change, save_rope_to_disk};
use zeroview_workspace::{
    DeleteError, SidebarTab, WatchMode, WatchSignal, WorkspaceTree, create_folder,
    create_markdown_file, is_remote_filesystem, move_entry, next_available_folder_name,
    next_available_markdown_name, permanently_delete_entry, rename_entry, scan_visible_tree,
    trash_entry,
};

impl ZeroViewApp {
    /// 消费后台 `WatcherService` 发来的模式更新与文件系统变更信号，做 150ms/400ms 窗口防抖。
    /// 只对当前激活 Tab 与已展开且可见的文件目录树做按需刷新。
    pub(super) fn start_watcher_event_loop(
        &self,
        rx: smol::channel::Receiver<WatcherEvent>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            const DEBOUNCE_WINDOW: Duration = Duration::from_millis(150);
            const MAX_BATCH_WAIT: Duration = Duration::from_millis(400);
            loop {
                let Ok(first) = rx.recv().await else {
                    break;
                };
                let mut mode_update: Option<(u64, WatchMode)> = None;
                let mut need_tree_refresh = false;
                let mut sync_any_active = false;
                let mut changed_paths: Vec<PathBuf> = Vec::new();

                Self::fold_watcher_event(
                    first,
                    &mut mode_update,
                    &mut need_tree_refresh,
                    &mut sync_any_active,
                    &mut changed_paths,
                );

                let batch_start = Instant::now();
                loop {
                    let elapsed = batch_start.elapsed();
                    if elapsed >= MAX_BATCH_WAIT {
                        break;
                    }
                    let wait = DEBOUNCE_WINDOW.min(MAX_BATCH_WAIT - elapsed);
                    let next = smol::future::race(async { rx.recv().await.ok() }, async {
                        gpui::Timer::after(wait).await;
                        None
                    })
                    .await;
                    match next {
                        Some(ev) => {
                            Self::fold_watcher_event(
                                ev,
                                &mut mode_update,
                                &mut need_tree_refresh,
                                &mut sync_any_active,
                                &mut changed_paths,
                            );
                            while let Ok(more) = rx.try_recv() {
                                Self::fold_watcher_event(
                                    more,
                                    &mut mode_update,
                                    &mut need_tree_refresh,
                                    &mut sync_any_active,
                                    &mut changed_paths,
                                );
                            }
                        }
                        None => break,
                    }
                }

                let ok = this
                    .update(cx, |this, cx| {
                        if let Some((epoch, mode)) = mode_update
                            && epoch == this.workspace.watcher_generation
                        {
                            if this.workspace.watcher_mode != mode {
                                log::info!(
                                    target: "watcher",
                                    "文件监听模式更新: {mode:?} (generation={epoch})"
                                );
                            }
                            this.workspace.watcher_mode = mode;
                        }
                        if need_tree_refresh
                            && this.sidebar.open
                            && this.config.sidebar_tab == SidebarTab::Files
                            && this.workspace.tree.root.is_some()
                        {
                            this.request_workspace_refresh_async(cx);
                        }
                        // 只同步当前正在查看的激活文档；未激活标签页和未打开文件一概不刷新。
                        let should_sync_active = sync_any_active
                            || this.active_editor().is_some_and(|ed| {
                                ed.read(cx).doc.path.as_ref().is_some_and(|active_p| {
                                    changed_paths.iter().any(|p| {
                                        p == active_p || p.file_name() == active_p.file_name()
                                    })
                                })
                            });
                        if should_sync_active {
                            this.sync_active_document_async(cx);
                        }
                    })
                    .is_ok();
                if !ok {
                    break;
                }
            }
        })
        .detach();
    }

    fn fold_watcher_event(
        ev: WatcherEvent,
        mode_update: &mut Option<(u64, WatchMode)>,
        need_tree_refresh: &mut bool,
        sync_any_active: &mut bool,
        changed_paths: &mut Vec<PathBuf>,
    ) {
        match ev {
            WatcherEvent::ModeUpdated { generation, mode } => {
                *mode_update = Some((generation, mode));
            }
            WatcherEvent::Signal(sig) => match sig {
                WatchSignal::TreeChanged | WatchSignal::Rescan => {
                    *need_tree_refresh = true;
                    *sync_any_active = true;
                }
                WatchSignal::ContentChanged(path) => {
                    changed_paths.push(path);
                }
            },
        }
    }

    /// 异步恢复上次打开的工作区目录（避免启动时同步阻塞在失联的网络盘上）。
    pub(super) fn restore_last_workspace_async(&self, root: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let probe = run_blocking_io(move || {
                let exists = root.is_dir();
                let is_remote = if exists {
                    is_remote_filesystem(&root)
                } else {
                    false
                };
                (root, exists, is_remote)
            })
            .await;

            let (root, exists, is_remote) = probe;
            if !exists {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                // 若用户在恢复期间已打开了其他文件夹，放弃旧恢复结果。
                if this.workspace.tree.root.is_some() {
                    return;
                }
                this.apply_workspace_root_probed(root, is_remote, false, cx);
            });
        })
        .detach();
    }

    /// 按需向后台 `WatcherService` 同步监听目标：
    /// - 仅在侧边栏打开且位于「文件」Tab 时纳入已展开的可见目录；
    /// - 始终纳入当前激活文档的父目录（本地盘时监听单文档变更）。
    pub fn sync_watcher_targets(&mut self, cx: &gpui::App) {
        let mut dirs = Vec::new();
        if self.workspace.tree.root.is_some() {
            if self.sidebar.open && self.config.sidebar_tab == SidebarTab::Files {
                dirs.extend(self.workspace.tree.visible_watch_dirs());
            }
            if !self.workspace.is_remote
                && let Some(active_parent) = self.active_editor().and_then(|ed| {
                    ed.read(cx)
                        .doc
                        .path
                        .as_ref()
                        .and_then(|p| p.parent().map(Path::to_path_buf))
                })
                && !dirs.contains(&active_parent)
            {
                dirs.push(active_parent);
            }
            let _ = self.workspace.watcher_tx.try_send(WatcherCmd::SyncDirs {
                generation: self.workspace.watcher_generation,
                watch_dirs: dirs,
            });
            return;
        }

        // 无工作区打开时，只监听当前激活文档所在目录（若为远程文件则停止原生监听）。
        let active_target = self.active_editor().and_then(|ed| {
            let r = ed.read(cx);
            let is_remote = self
                .workspace
                .doc_remote_flags
                .get(&r.doc.id)
                .copied()
                .unwrap_or(false);
            let parent = r.doc.path.as_ref()?.parent()?.to_path_buf();
            Some((parent, is_remote))
        });
        self.workspace.watcher_generation = self.workspace.watcher_generation.wrapping_add(1);
        match active_target {
            Some((parent, is_remote)) => {
                let _ = self.workspace.watcher_tx.try_send(WatcherCmd::SetRoot {
                    generation: self.workspace.watcher_generation,
                    root: Some(parent.clone()),
                    is_remote,
                    watch_dirs: vec![parent],
                });
            }
            None => {
                self.workspace.watcher_mode = WatchMode::PollingOnly;
                let _ = self.workspace.watcher_tx.try_send(WatcherCmd::SetRoot {
                    generation: self.workspace.watcher_generation,
                    root: None,
                    is_remote: false,
                    watch_dirs: Vec::new(),
                });
            }
        }
    }

    /// 异步触发可见目录树扫描：同一时刻最多允许 1 个扫描任务在飞，新请求自动单飞合并。
    pub fn request_workspace_refresh_async(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.workspace.tree.root.clone() else {
            return;
        };
        if self.workspace.tree_scan_in_flight {
            self.workspace.tree_scan_pending = true;
            return;
        }

        self.workspace.tree_scan_in_flight = true;
        self.workspace.last_tree_reconcile_at = Instant::now();
        let generation = self.workspace.tree_scan_generation;
        let expanded_dirs = self.workspace.tree.expanded_dirs.clone();
        let missing_since = self.workspace.tree.missing_expanded_since.clone();
        let is_remote = self.workspace.is_remote;

        cx.spawn(async move |this, cx| {
            let snapshot = run_background_io(move || {
                scan_visible_tree(
                    &root,
                    &expanded_dirs,
                    &missing_since,
                    Instant::now(),
                    Duration::from_millis(1500),
                    is_remote,
                )
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                this.workspace.tree_scan_in_flight = false;
                if generation == this.workspace.tree_scan_generation {
                    this.workspace.last_tree_reconcile_at = Instant::now();
                    this.workspace.last_tree_scan_duration = snapshot.elapsed;
                    let changed = this.workspace.tree.apply_scan_snapshot(snapshot);
                    if changed {
                        this.sync_watcher_targets(cx);
                        if this
                            .sidebar
                            .selected_tree_dir
                            .as_ref()
                            .is_some_and(|dir| !this.workspace.tree.is_known_dir(dir))
                        {
                            this.sidebar.selected_tree_dir = this.workspace.tree.root.clone();
                        }
                        if this
                            .sidebar
                            .hovered_tree_path
                            .as_ref()
                            .is_some_and(|p| !this.workspace.tree.contains_visible_path(p))
                        {
                            this.sidebar.hovered_tree_path = None;
                        }
                        cx.notify();
                    }
                    if let Some(msg) = this
                        .sidebar
                        .inline_edit
                        .as_ref()
                        .and_then(|edit| stale_inline_edit_notice(edit, &this.workspace.tree))
                    {
                        this.sidebar.inline_edit = None;
                        this.sidebar.inline_bounds.set(None);
                        this.notify_toast(msg, cx);
                    }
                }
                if this.workspace.tree_scan_pending {
                    this.workspace.tree_scan_pending = false;
                    this.request_workspace_refresh_async(cx);
                }
            });
        })
        .detach();
    }

    pub fn toggle_workspace_dir(&mut self, dir: &Path, cx: &mut Context<Self>) {
        self.sidebar.selected_tree_dir = Some(dir.to_path_buf());
        // 纯内存乐观切换：折叠立即生效且不碰磁盘，展开时立即更新箭头并在后台扫盘。
        let expanded = self.workspace.tree.toggle_dir_optimistic(dir);
        self.sync_watcher_targets(cx);
        cx.notify();
        if expanded {
            self.request_workspace_refresh_async(cx);
        }
    }

    /// 异步触发当前工作区可见目录树刷新（供手动刷新按钮与外部事件调用）。
    pub fn refresh_workspace_from_fs(&mut self, cx: &mut Context<Self>) -> bool {
        if self.workspace.tree.root.is_none() {
            return false;
        }
        self.request_workspace_refresh_async(cx);
        true
    }

    pub(super) fn background_tick(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = &self.overlays.toast
            && t.created_at.elapsed() >= t.duration
        {
            self.overlays.toast = None;
            cx.notify();
        }

        // 1. 仅同步当前正在查看的激活文档，未激活标签页不轮询，避免对 Samba 产生 N 倍请求。
        let active_is_remote = self
            .active_editor()
            .and_then(|ed| {
                self.workspace
                    .doc_remote_flags
                    .get(&ed.read(cx).doc.id)
                    .copied()
            })
            .unwrap_or(self.workspace.is_remote);
        let doc_interval = adaptive_doc_sync_interval(
            self.workspace.watcher_mode,
            active_is_remote,
            self.workspace.last_doc_sync_duration,
        );
        if self.workspace.last_doc_sync_at.elapsed() >= doc_interval {
            self.sync_active_document_async(cx);
        }

        // 2. 异步自动保存：主线程仅做 O(1) Rope 引用计数克隆，写盘由专用 I/O 线程流式完成。
        if self.config.auto_save && !self.overlays.is_close_confirm_open() {
            self.trigger_async_auto_save(cx);
        }

        // 3. 仅当侧边栏打开且处于「文件」标签页时才对已展开目录执行自适应兜底巡检。
        if self.sidebar.open
            && self.config.sidebar_tab == SidebarTab::Files
            && self.workspace.tree.root.is_some()
        {
            let reconcile_interval = adaptive_tree_reconcile_interval(
                self.workspace.watcher_mode,
                self.workspace.is_remote,
                self.workspace.last_tree_scan_duration,
            );
            if self.workspace.last_tree_reconcile_at.elapsed() >= reconcile_interval {
                self.request_workspace_refresh_async(cx);
            }
        }
    }

    /// 对存在未保存改动且未处于保存中/重载中/外部冲突/IME组合态的文档发起异步 Rope 快照流式写盘。
    fn trigger_async_auto_save(&mut self, cx: &mut Context<Self>) {
        let pending_reload_doc_id = self.overlays.reload_confirm().map(|r| r.doc_id);
        for tab in &self.tabs {
            let (doc_id, payload) = {
                let r = tab.read(cx);
                let doc = &r.doc;
                if should_skip_auto_save(
                    doc,
                    &self.workspace.saving_doc_ids,
                    pending_reload_doc_id,
                    self.workspace.reloading_doc_ids.contains(&doc.id),
                ) {
                    continue;
                }
                (doc.id, doc.prepare_async_save())
            };
            let Some(payload) = payload else {
                continue;
            };
            self.workspace.saving_doc_ids.insert(doc_id);
            cx.spawn(async move |this, cx| {
                let res = run_blocking_io(move || {
                    let stamp =
                        save_rope_to_disk(&payload.path, &payload.rope, payload.file_format);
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
                            if let Some(ed) = this.find_tab_by_doc_id(doc_id, cx) {
                                ed.update(cx, |ed, _| {
                                    ed.doc.finish_async_save(
                                        rev,
                                        saved_len,
                                        saved_hash,
                                        Some(stamp),
                                    );
                                });
                                this.on_document_saved(doc_id);
                                cx.notify();
                            }
                        }
                        Err(err) => {
                            log::warn!(target: "autosave", "自动保存失败: doc_id={doc_id}: {err}");
                        }
                    }
                });
            })
            .detach();
        }
    }

    /// 异步检测并同步**当前激活展示的标签页**的外部磁盘变更（不扫描后台未展示标签页）。
    pub(crate) fn sync_active_document_async(&mut self, cx: &mut Context<Self>) {
        if self.overlays.is_close_confirm_open()
            || self.overlays.reload_confirm().is_some()
            || self.workspace.doc_sync_in_flight
        {
            return;
        }
        let Some(ed) = self.active_editor() else {
            return;
        };
        let (doc_id, probe_args) = {
            let r = ed.read(cx);
            (r.doc.id, r.doc.disk_probe_args())
        };
        if self.workspace.saving_doc_ids.contains(&doc_id)
            || self.workspace.reloading_doc_ids.contains(&doc_id)
        {
            return;
        }
        let Some((path, known_stamp, was_missing)) = probe_args else {
            return;
        };

        self.workspace.doc_sync_in_flight = true;
        let started = Instant::now();
        cx.spawn(async move |this, cx| {
            let probe = run_background_io(move || {
                probe_external_file_change(&path, known_stamp, was_missing)
            })
            .await;
            let elapsed = started.elapsed();

            let _ = this.update(cx, |this, cx| {
                this.workspace.doc_sync_in_flight = false;
                this.workspace.last_doc_sync_at = Instant::now();
                this.workspace.last_doc_sync_duration = elapsed;

                if this.workspace.reloading_doc_ids.contains(&doc_id) {
                    return;
                }

                let Some(target_ed) = this.find_tab_by_doc_id(doc_id, cx) else {
                    return;
                };
                let (outcome, title) = target_ed.update(cx, |ed, cx| {
                    let outcome = ed.apply_disk_probe(probe, cx);
                    (outcome, ed.doc.title())
                });
                match outcome {
                    ReloadOutcome::Reloaded => {
                        log::info!(
                            target: "watcher",
                            "文档已被外部修改并自动同步: {title}"
                        );
                        this.dismiss_doc_bound_picker_if_matches(Some(doc_id), cx);
                        if this.find.visible && this.is_active_doc(doc_id, cx) {
                            this.refresh_find_matches_only(cx);
                        }
                        this.notify_toast(format!("已同步「{title}」的磁盘内容"), cx);
                    }
                    ReloadOutcome::Conflict => {
                        log::warn!(
                            target: "watcher",
                            "文档外部变更冲突，保留本地未保存版本: {title}"
                        );
                        this.notify_error_toast(
                            format!("「{title}」已被外部修改，但有未保存的编辑，已保留本地版本"),
                            cx,
                        );
                    }
                    ReloadOutcome::Missing => {
                        log::warn!(
                            target: "watcher",
                            "文档在磁盘上被删除或移走: {title}"
                        );
                        this.notify_error_toast(
                            format!(
                                "「{title}」已在磁盘上被删除或移走，已保留当前内容并标为未保存"
                            ),
                            cx,
                        );
                    }
                    ReloadOutcome::Restored => {
                        log::info!(target: "watcher", "文档已在磁盘恢复: {title}");
                        this.notify_toast(format!("「{title}」已在磁盘恢复"), cx);
                    }
                    ReloadOutcome::NoFile | ReloadOutcome::Unchanged => {}
                }
            });
        })
        .detach();
    }

    /// 供手动刷新按钮调用：同步当前激活标签页的外部变化。
    pub(crate) fn sync_external_changes(&mut self, cx: &mut Context<Self>) {
        self.sync_active_document_async(cx);
    }

    pub fn set_workspace_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.set_workspace_root_async(root, true, cx);
    }

    fn set_workspace_root_async(
        &mut self,
        root: PathBuf,
        update_ui_state: bool,
        cx: &mut Context<Self>,
    ) {
        self.workspace.tree.set_root_pending(root);
        let Some(norm_root) = self.workspace.tree.root.clone() else {
            return;
        };
        self.sidebar.selected_tree_dir = Some(norm_root.clone());
        self.workspace.tree_scan_generation = self.workspace.tree_scan_generation.wrapping_add(1);
        self.workspace.tree_scan_in_flight = false;
        self.workspace.tree_scan_pending = false;
        self.quick_open.core.reset_index();
        self.global_search.core.reset_results();

        if update_ui_state {
            self.config.record_recent_folder(&norm_root);
            self.set_sidebar_open(true);
            self.config.sidebar_tab = SidebarTab::Files;
            self.schedule_config_save(cx);
        }
        cx.notify();

        let scan_gen = self.workspace.tree_scan_generation;
        cx.spawn(async move |this, cx| {
            let probe_root = norm_root.clone();
            let is_remote = run_blocking_io(move || is_remote_filesystem(&probe_root)).await;
            let _ = this.update(cx, |this, cx| {
                if this.workspace.tree_scan_generation != scan_gen {
                    return;
                }
                this.apply_workspace_root_probed(norm_root, is_remote, false, cx);
            });
        })
        .detach();
    }

    fn apply_workspace_root_probed(
        &mut self,
        root: PathBuf,
        is_remote: bool,
        update_ui_state: bool,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.tree.root.as_ref() != Some(&root) {
            self.workspace.tree.set_root_pending(root.clone());
            self.sidebar.selected_tree_dir = Some(root.clone());
            self.workspace.tree_scan_generation =
                self.workspace.tree_scan_generation.wrapping_add(1);
        }
        self.workspace.is_remote = is_remote;
        self.workspace.watcher_generation = self.workspace.watcher_generation.wrapping_add(1);
        self.workspace.watcher_mode = WatchMode::PollingOnly;
        log::info!(
            target: "workspace",
            "切换工作区根目录: {} (remote={is_remote})",
            root.display()
        );

        if update_ui_state {
            self.config.record_recent_folder(&root);
            self.set_sidebar_open(true);
            self.config.sidebar_tab = SidebarTab::Files;
            self.schedule_config_save(cx);
        }

        let mut watch_dirs = if self.sidebar.open && self.config.sidebar_tab == SidebarTab::Files {
            self.workspace.tree.visible_watch_dirs()
        } else {
            Vec::new()
        };
        if !is_remote
            && let Some(active_parent) = self.active_editor().and_then(|ed| {
                ed.read(cx)
                    .doc
                    .path
                    .as_ref()
                    .and_then(|p| p.parent().map(Path::to_path_buf))
            })
            && !watch_dirs.contains(&active_parent)
        {
            watch_dirs.push(active_parent);
        }

        let _ = self.workspace.watcher_tx.try_send(WatcherCmd::SetRoot {
            generation: self.workspace.watcher_generation,
            root: Some(root),
            is_remote,
            watch_dirs,
        });
        self.request_workspace_refresh_async(cx);
        if self.config.sidebar_tab == SidebarTab::Search
            && !self.global_search.input.read(cx).text().is_empty()
        {
            self.trigger_global_search(true, cx);
        }
        cx.notify();
    }

    pub fn copy_path_to_clipboard(&mut self, path: &Path, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(path.display().to_string()));
        self.notify_toast("已复制完整路径", cx);
    }

    pub fn reveal_in_file_manager(&mut self, path: &Path, cx: &mut Context<Self>) {
        let path_owned = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            let res = run_blocking_io(move || reveal_path_in_file_manager(&path_owned)).await;
            if let Err(err) = res {
                let _ = this.update(cx, |this, cx| {
                    this.notify_error_toast(format!("打开所在文件夹失败: {err}"), cx);
                });
            }
        })
        .detach();
    }

    fn ensure_files_sidebar_visible(&mut self, cx: &mut Context<Self>) {
        if !self.sidebar.open {
            self.set_sidebar_open(true);
        }
        self.config.sidebar_tab = SidebarTab::Files;
        self.schedule_config_save(cx);
        cx.notify();
    }

    pub fn workspace_create_target_dir(&self, cx: &gpui::App) -> Option<PathBuf> {
        let root = self.workspace.tree.root.as_ref()?;
        if let Some(sel_dir) = self.sidebar.selected_tree_dir.as_ref()
            && sel_dir.starts_with(root)
            && self.workspace.tree.is_known_dir(sel_dir)
        {
            return Some(sel_dir.clone());
        }
        if let Some(parent) = self.active_editor().and_then(|e| {
            e.read(cx)
                .doc
                .path
                .as_ref()
                .and_then(|p| p.parent().map(Path::to_path_buf))
        }) && parent.starts_with(root)
        {
            return Some(parent);
        }
        Some(root.clone())
    }

    pub fn move_workspace_entry(
        &mut self,
        from: PathBuf,
        is_dir: bool,
        target_dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_active_popover(cx);
        cx.spawn(async move |this, cx| {
            let from_bg = from.clone();
            let target_bg = target_dir.clone();
            let res = run_blocking_io(move || move_entry(&from_bg, &target_bg)).await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(dest) => {
                        this.sync_paths_after_rename(&from, &dest, is_dir, cx);
                        if this.sidebar.selected_tree_dir.as_ref() == Some(&from) && is_dir {
                            this.sidebar.selected_tree_dir = Some(dest.clone());
                        }
                        this.workspace.tree.expanded_dirs.insert(target_dir.clone());
                        this.request_workspace_refresh_async(cx);
                        this.sync_watcher_targets(cx);
                        let item_name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("文件");
                        let dir_name = target_dir
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("文件夹");
                        this.notify_toast(format!("已将 {item_name} 移动至 {dir_name}"), cx);
                    }
                    Err(err) => {
                        this.notify_error_toast(format!("移动失败: {err}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn next_available_name_in_tree(
        &self,
        parent_dir: &Path,
        stem: &str,
        ext: Option<&str>,
    ) -> String {
        let existing: HashSet<&str> = self
            .workspace
            .tree
            .visible_nodes
            .iter()
            .filter(|n| n.path.parent() == Some(parent_dir))
            .map(|n| n.name.as_str())
            .collect();
        for i in 1..1000 {
            let candidate = match (i, ext) {
                (1, Some(e)) => format!("{stem}.{e}"),
                (_, Some(e)) => format!("{stem}-{i}.{e}"),
                (1, None) => stem.to_string(),
                (_, None) => format!("{stem}-{i}"),
            };
            if !existing.contains(candidate.as_str()) {
                return candidate;
            }
        }
        match ext {
            Some(e) => format!("{stem}-new.{e}"),
            None => format!("{stem}-new"),
        }
    }

    fn begin_sidebar_inline_edit(
        &mut self,
        text: String,
        select_end: Option<usize>,
        edit: SidebarInlineEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar.inline_bounds.set(None);
        self.sidebar.inline_input.update(cx, |inp, cx| {
            inp.set_text_selected(text, select_end, cx);
        });
        self.sidebar.inline_edit = Some(edit);
        let _ = self.overlays.core.take_pending_focus();
        window.focus(&self.sidebar.inline_input.read(cx).focus_handle);
        cx.notify();
    }

    pub fn start_create_doc_in_dir(
        &mut self,
        parent_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_active_popover(cx);
        self.ensure_files_sidebar_visible(cx);
        let expanded_new = self.workspace.tree.expanded_dirs.insert(parent_dir.clone());
        if expanded_new {
            self.request_workspace_refresh_async(cx);
            self.sync_watcher_targets(cx);
        }

        let default_name = if self.workspace.tree.is_known_dir(&parent_dir) {
            self.next_available_name_in_tree(&parent_dir, "Note", Some("md"))
        } else {
            next_available_markdown_name(&parent_dir, "Note")
        };
        let stem_len = default_name
            .strip_suffix(".md")
            .map(|s| s.len())
            .unwrap_or(default_name.len());
        self.begin_sidebar_inline_edit(
            default_name,
            Some(stem_len),
            SidebarInlineEdit::CreateFile { parent_dir },
            window,
            cx,
        );
    }

    pub fn start_create_folder_in_dir(
        &mut self,
        parent_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_active_popover(cx);
        self.ensure_files_sidebar_visible(cx);
        let expanded_new = self.workspace.tree.expanded_dirs.insert(parent_dir.clone());
        if expanded_new {
            self.request_workspace_refresh_async(cx);
            self.sync_watcher_targets(cx);
        }

        let default_name = if self.workspace.tree.is_known_dir(&parent_dir) {
            self.next_available_name_in_tree(&parent_dir, "新建文件夹", None)
        } else {
            next_available_folder_name(&parent_dir, "新建文件夹")
        };
        self.begin_sidebar_inline_edit(
            default_name,
            None,
            SidebarInlineEdit::CreateFolder { parent_dir },
            window,
            cx,
        );
    }

    pub fn start_rename_entry(
        &mut self,
        target: PathBuf,
        is_dir: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_active_popover(cx);
        if self.workspace.tree.root.as_ref() == Some(&target) {
            self.notify_toast("不支持重命名当前工作区根目录", cx);
            return;
        }
        self.ensure_files_sidebar_visible(cx);
        let cur_name = target
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let select_end = if !is_dir {
            target.file_stem().and_then(|s| s.to_str()).map(|s| s.len())
        } else {
            None
        };
        self.begin_sidebar_inline_edit(
            cur_name,
            select_end,
            SidebarInlineEdit::Rename { target, is_dir },
            window,
            cx,
        );
    }

    pub fn cancel_sidebar_inline_edit(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.sidebar.inline_bounds.set(None);
        if self.sidebar.inline_edit.take().is_some() {
            if let Some(w) = window {
                self.focus_active_editor(w, cx);
            }
            cx.notify();
        }
    }

    pub fn commit_sidebar_inline_edit_with_window(
        &mut self,
        _window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self.sidebar.inline_edit.clone() else {
            return;
        };
        let raw_name = self.sidebar.inline_input.read(cx).text().to_string();
        if raw_name.trim().is_empty() {
            self.notify_error_toast("名称不能为空", cx);
            return;
        }

        cx.spawn(async move |this, cx| match edit {
            SidebarInlineEdit::CreateFile { parent_dir } => {
                let pd = parent_dir.clone();
                let name = raw_name.clone();
                let res = run_blocking_io(move || create_markdown_file(&pd, &name)).await;
                let _ = this.update(cx, |this, cx| {
                    match res {
                        Ok(path) => {
                            this.sidebar.inline_edit = None;
                            this.sidebar.inline_bounds.set(None);
                            this.workspace.tree.expanded_dirs.insert(parent_dir);
                            this.request_workspace_refresh_async(cx);
                            this.sync_watcher_targets(cx);
                            let should_focus = !this.overlays.has_active() && !this.find.visible;
                            this.open_path_impl(path.clone(), should_focus, cx);
                            this.request_editor_focus_if_idle(None, cx);
                            let file_label =
                                path.file_name().and_then(|n| n.to_str()).unwrap_or("文档");
                            this.notify_toast(format!("已新建文档 {file_label}"), cx);
                        }
                        Err(err) => {
                            this.notify_error_toast(format!("新建文档失败: {err}"), cx);
                        }
                    }
                    cx.notify();
                });
            }
            SidebarInlineEdit::CreateFolder { parent_dir } => {
                let pd = parent_dir.clone();
                let name = raw_name.clone();
                let res = run_blocking_io(move || create_folder(&pd, &name)).await;
                let _ = this.update(cx, |this, cx| {
                    match res {
                        Ok(dir_path) => {
                            this.sidebar.inline_edit = None;
                            this.sidebar.inline_bounds.set(None);
                            this.workspace.tree.expanded_dirs.insert(parent_dir);
                            this.workspace.tree.expanded_dirs.insert(dir_path.clone());
                            this.request_workspace_refresh_async(cx);
                            this.sync_watcher_targets(cx);
                            this.request_editor_focus_if_idle(None, cx);
                            let dir_label = dir_path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("文件夹");
                            this.notify_toast(format!("已新建文件夹 {dir_label}"), cx);
                        }
                        Err(err) => {
                            this.notify_error_toast(format!("新建文件夹失败: {err}"), cx);
                        }
                    }
                    cx.notify();
                });
            }
            SidebarInlineEdit::Rename { target, is_dir } => {
                let tgt = target.clone();
                let name = raw_name.clone();
                let res = run_blocking_io(move || rename_entry(&tgt, &name)).await;
                let _ = this.update(cx, |this, cx| {
                    match res {
                        Ok(dest) => {
                            this.sidebar.inline_edit = None;
                            this.sidebar.inline_bounds.set(None);
                            this.sync_paths_after_rename(&target, &dest, is_dir, cx);
                            this.request_workspace_refresh_async(cx);
                            this.sync_watcher_targets(cx);
                            this.request_editor_focus_if_idle(None, cx);
                            let new_label =
                                dest.file_name().and_then(|n| n.to_str()).unwrap_or("文件");
                            this.notify_toast(format!("已重命名为 {new_label}"), cx);
                        }
                        Err(err) => {
                            this.notify_error_toast(format!("重命名失败: {err}"), cx);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn sync_paths_after_rename(
        &mut self,
        from: &Path,
        to: &Path,
        is_dir: bool,
        cx: &mut Context<Self>,
    ) {
        if is_dir {
            let old_dirs: Vec<PathBuf> =
                self.workspace.tree.expanded_dirs.iter().cloned().collect();
            let mut next_dirs = HashSet::new();
            for dir in old_dirs {
                if let Ok(rel) = dir.strip_prefix(from) {
                    next_dirs.insert(to.join(rel));
                } else {
                    next_dirs.insert(dir);
                }
            }
            self.workspace.tree.expanded_dirs = next_dirs;
        }

        for tab in &self.tabs {
            tab.update(cx, |ed, cx| {
                let updated = ed.doc.path.as_ref().and_then(|cur| {
                    if !is_dir && cur == from {
                        Some(to.to_path_buf())
                    } else if is_dir {
                        cur.strip_prefix(from).ok().map(|rel| to.join(rel))
                    } else {
                        None
                    }
                });
                if let Some(new_path) = updated {
                    ed.doc.path = Some(new_path);
                    cx.notify();
                }
            });
        }

        for recent in &mut self.config.recent_files {
            if !is_dir && recent == from {
                *recent = to.to_path_buf();
            } else if is_dir && let Ok(rel) = recent.strip_prefix(from) {
                *recent = to.join(rel);
            }
        }
        self.schedule_config_save(cx);
        self.sync_native_menus(cx);
    }

    pub fn request_delete_entry(&mut self, target: PathBuf, is_dir: bool, cx: &mut Context<Self>) {
        if self.overlays.core.is_confirm_modal() {
            return;
        }
        if self.workspace.tree.root.as_ref() == Some(&target) {
            self.notify_toast("不支持删除工作区根目录", cx);
            return;
        }
        let name = target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("文档")
            .to_string();
        let has_dirty_tab = self.tabs.iter().any(|tab| {
            let doc = &tab.read(cx).doc;
            doc.dirty
                && doc.path.as_ref().is_some_and(|p| {
                    if is_dir {
                        p.starts_with(&target)
                    } else {
                        p == &target
                    }
                })
        });
        self.open_modal(
            ActiveModal::DeleteConfirm(DeleteConfirm {
                path: target,
                name,
                is_dir,
                has_dirty_tab,
                mode: DeleteConfirmMode::Trash,
            }),
            cx,
        );
    }

    /// 确认删除目录项：首段优先移至回收站；若目标磁盘不支持回收站则降级为永久删除二次确认。
    pub fn confirm_delete_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.overlays.delete_confirm().cloned() else {
            return;
        };
        self.close_modal(Some(window), cx);
        let del_path = confirm.path.clone();
        let mode = confirm.mode.clone();
        cx.spawn(async move |this, cx| {
            let res: Result<(), DeleteError> = match mode {
                DeleteConfirmMode::Trash => run_blocking_io(move || trash_entry(&del_path)).await,
                DeleteConfirmMode::PermanentFallback { .. } => {
                    run_blocking_io(move || permanently_delete_entry(&del_path))
                        .await
                        .map_err(DeleteError::Io)
                }
            };
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(()) => {
                        let toast_msg = delete_success_toast_for_platform(
                            &confirm.name,
                            &confirm.mode,
                            cfg!(target_os = "macos"),
                        );
                        this.finish_delete_entry_cleanup(&confirm, toast_msg, cx);
                    }
                    Err(DeleteError::TrashUnsupported(reason)) => {
                        // 目标位置不支持回收站时保留上下文，切换为红色永久删除二次确认弹窗。
                        this.open_modal(
                            ActiveModal::DeleteConfirm(DeleteConfirm {
                                mode: DeleteConfirmMode::PermanentFallback { reason },
                                ..confirm
                            }),
                            cx,
                        );
                    }
                    Err(DeleteError::Io(err)) => {
                        this.notify_error_toast(format!("删除失败: {err}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_delete_entry_cleanup(
        &mut self,
        confirm: &DeleteConfirm,
        toast_msg: String,
        cx: &mut Context<Self>,
    ) {
        self.clear_all_drag_sessions(cx);
        if this_inline_edit_affected(self.sidebar.inline_edit.as_ref(), &confirm.path) {
            self.sidebar.inline_edit = None;
        }
        if confirm.is_dir {
            self.workspace
                .tree
                .expanded_dirs
                .retain(|d| !d.starts_with(&confirm.path));
        }

        let mut ix = self.tabs.len();
        while ix > 0 {
            ix -= 1;
            let (matches, doc_id) = {
                let doc = &self.tabs[ix].read(cx).doc;
                let m = doc.path.as_ref().is_some_and(|p| {
                    if confirm.is_dir {
                        p.starts_with(&confirm.path)
                    } else {
                        p == &confirm.path
                    }
                });
                (m, doc.id)
            };
            if matches {
                // 移除标签页前先关闭绑定该文档的浮层并同步清理标题 `Hx` 高亮态与正文块拖动状态。
                self.dismiss_doc_bound_picker_if_matches(Some(doc_id), cx);
                self.tabs[ix].update(cx, |e, _| e.clear_block_drag_state());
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
                if ix < self.active_tab {
                    self.active_tab = self.active_tab.saturating_sub(1);
                }
            }
        }
        if self.tabs.is_empty() {
            self.enter_empty_state(cx);
        } else {
            if self.active_tab >= self.tabs.len() {
                self.active_tab = self.tabs.len() - 1;
            }
            if self.find.visible {
                self.refresh_find_matches_only(cx);
            }
        }

        self.config.recent_files.retain(|p| {
            if confirm.is_dir {
                !p.starts_with(&confirm.path)
            } else {
                p != &confirm.path
            }
        });
        self.global_search.pending_jump_by_path.retain(|p, _| {
            if confirm.is_dir {
                !p.starts_with(&confirm.path)
            } else {
                p != &confirm.path
            }
        });
        self.schedule_config_save(cx);
        self.sync_native_menus(cx);
        self.request_workspace_refresh_async(cx);
        self.sync_watcher_targets(cx);
        self.request_editor_focus_if_idle(None, cx);
        self.notify_toast(toast_msg, cx);
    }
}

/// 在系统文件管理器中打开目录，或在其中定位并选中文件。
pub(super) fn reveal_path_in_file_manager(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = std::process::Command::new("explorer.exe");
        if path.is_dir() {
            cmd.raw_arg(format!("\"{}\"", path.display()));
        } else {
            cmd.raw_arg(format!("/select,\"{}\"", path.display()));
        }
        cmd.spawn().map(|_| ())
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("open");
        if path.is_dir() {
            cmd.arg(path);
        } else {
            cmd.arg("-R").arg(path);
        }
        cmd.spawn().map(|_| ())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        std::process::Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map(|_| ())
    }
}

/// 根据监听模式、是否远程挂载盘及最近一次扫描耗时，自适应计算可见目录树兜底巡检周期。
pub(super) fn adaptive_tree_reconcile_interval(
    mode: WatchMode,
    is_remote: bool,
    last_scan_duration: Duration,
) -> Duration {
    if is_remote {
        let backoff = last_scan_duration.saturating_mul(12);
        return Duration::from_secs(15)
            .max(backoff)
            .min(Duration::from_secs(60));
    }
    match mode {
        WatchMode::VisibleDirsOnly => Duration::from_secs(12),
        WatchMode::PollingOnly => Duration::from_secs(3),
    }
}

/// 根据监听模式、是否远程挂载盘及最近一次探测耗时，自适应计算当前激活文档外部变更轮询周期。
pub(super) fn adaptive_doc_sync_interval(
    mode: WatchMode,
    is_remote: bool,
    last_probe_duration: Duration,
) -> Duration {
    if is_remote {
        let backoff = last_probe_duration.saturating_mul(10);
        return Duration::from_secs(8)
            .max(backoff)
            .min(Duration::from_secs(30));
    }
    match mode {
        WatchMode::VisibleDirsOnly => Duration::from_secs(5),
        WatchMode::PollingOnly => Duration::from_millis(2500),
    }
}

/// 判断某文档在当前周期是否应跳过自动保存（避免覆盖外部冲突、写盘/重载竞态或打断输入法组合）。
pub(super) fn should_skip_auto_save(
    doc: &Document,
    saving_doc_ids: &HashSet<u64>,
    pending_reload_doc_id: Option<u64>,
    is_reloading: bool,
) -> bool {
    !doc.dirty
        || doc.disk_missing
        || doc.external_conflict
        || doc.is_composing()
        || saving_doc_ids.contains(&doc.id)
        || pending_reload_doc_id == Some(doc.id)
        || is_reloading
}

fn this_inline_edit_affected(edit: Option<&SidebarInlineEdit>, deleted_path: &Path) -> bool {
    edit.is_some_and(|e| match e {
        SidebarInlineEdit::CreateFile { parent_dir }
        | SidebarInlineEdit::CreateFolder { parent_dir } => parent_dir.starts_with(deleted_path),
        SidebarInlineEdit::Rename { target, .. } => target.starts_with(deleted_path),
    })
}

pub(super) fn delete_success_toast_for_platform(
    name: &str,
    mode: &DeleteConfirmMode,
    is_macos: bool,
) -> String {
    match mode {
        DeleteConfirmMode::Trash => {
            if is_macos {
                format!("已移至废纸篓 {name}")
            } else {
                format!("已移至回收站 {name}")
            }
        }
        DeleteConfirmMode::PermanentFallback { .. } => format!("已永久删除 {name}"),
    }
}

/// 纯内存检查行内编辑目标或其父目录是否仍存在于当前可见目录树中（零磁盘 syscall）。
pub(super) fn stale_inline_edit_notice(
    edit: &SidebarInlineEdit,
    tree: &WorkspaceTree,
) -> Option<&'static str> {
    match edit {
        SidebarInlineEdit::CreateFile { parent_dir }
        | SidebarInlineEdit::CreateFolder { parent_dir }
            if !tree.is_known_dir(parent_dir) =>
        {
            Some("目标文件夹已不存在")
        }
        SidebarInlineEdit::Rename { target, .. }
            if tree.root.as_ref().is_some_and(|r| target.starts_with(r))
                && !tree.contains_visible_path(target) =>
        {
            Some("目标项目已不存在")
        }
        _ => None,
    }
}
