//! 文档内查找与替换、工作区全局搜索及 Quick Open 索引与交互逻辑。
//!
//! 扩展边界说明：`GlobalSearchState` 与本模块共同构成后续跨文件批量替换能力的演进扩展域，
//! 负责统一承接工作区扫描、命中快照与异步计算调度。

use super::ZeroViewApp;
use super::state::{ActiveModal, step_cyclic_selection};
use crate::actions::{Find, FindNext, FindPrev, GlobalSearch, QuickOpen, Replace};
use crate::editor_view::{DocumentChangeMeta, MarkdownEditor};
use crate::io_pool::{CancelToken, run_background_io, run_compute};
use crate::text_input::SimpleInputEvent;
use gpui::{Context, Entity, ScrollStrategy, Timer, Window};
use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;
use zeroview_core::search::{next_match_index, prev_match_index};
use zeroview_core::{
    FindMatch, STATS_ASYNC_THRESHOLD_BYTES, find_matches_rope, rank_quick_open_paths,
    replace_all_in_rope, validate_find_options,
};
use zeroview_workspace::{
    SidebarTab, WorkspaceSearchConfig, collect_markdown_files_cancellable, search_workspace_files,
};

/// 判断从编辑器选区提取的文本是否适合自动回填至查找框（非空、单行且不超过 256 字节）。
pub(super) fn is_valid_find_seed(text: &str) -> bool {
    !text.is_empty() && text.len() <= 256 && !text.contains(['\n', '\r'])
}

/// 选择查找结果的下一处匹配下标：
/// - 刷新/增量输入/选区回填（`advance_past_current == false`）以 `selection.start` 为锚点，稳停当前已选匹配；
/// - 显式「查找下一个」（`advance_past_current == true`）以 `selection.end` 为锚点推进至下一处。
pub(super) fn find_match_index_for_selection(
    matches: &[FindMatch],
    selection: Range<usize>,
    advance_past_current: bool,
) -> Option<usize> {
    let anchor = if advance_past_current {
        selection.end
    } else {
        selection.start
    };
    next_match_index(matches, anchor)
}

/// 判定收到 `EditorEvent::DocumentChanged` 后是否需要触发查找栏重搜；
/// 若该变更正是由查找替换主动提交且与抑制元数据精确匹配，则一次性消费抑制标记并跳过重复刷新。
pub(super) fn should_refresh_find_on_doc_change(
    show_find_bar: bool,
    suppressed: &mut Option<DocumentChangeMeta>,
    meta: DocumentChangeMeta,
) -> bool {
    let matched = suppressed.take() == Some(meta);
    show_find_bar && !matched
}

impl ZeroViewApp {
    // --- Find & Replace ---

    pub fn open_find(&mut self, with_replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlays.core.is_confirm_modal() {
            return;
        }
        // 空状态下没有可搜索的文档，保持空状态页不弹出查找条。
        let Some(ed) = self.active_editor() else {
            return;
        };
        if self.overlays.core.modal.is_some() {
            self.close_modal(None, cx);
        }
        let selected_seed = {
            let doc = &ed.read(cx).doc;
            let range = doc.selection.range();
            if !range.is_empty() && range.len() <= 256 {
                let text = doc.buffer.slice_string(range);
                is_valid_find_seed(&text).then_some(text)
            } else {
                None
            }
        };
        self.dismiss_active_popover(cx);
        self.find.visible = true;
        self.find.show_replace_row = with_replace;
        let _ = self.overlays.core.take_pending_focus();
        self.find.find_input.update(cx, |inp, cx| {
            if let Some(seed) = selected_seed {
                inp.set_text_selected(seed, None, cx);
            } else {
                inp.select_all_text(cx);
            }
        });
        window.focus(&self.find.find_input.read(cx).focus_handle);
        self.refresh_find(cx);
        cx.notify();
    }

    pub fn clear_find_highlights(&mut self, cx: &mut Context<Self>) {
        self.find.core.bump_generation();
        self.find.error = None;
        self.find.core.clear_matches();
        if let Some(ed) = self.active_editor() {
            ed.update(cx, |e, cx| {
                e.clear_find_matches();
                cx.notify();
            });
        }
        cx.notify();
    }

    fn apply_find_results_on_editor(
        &mut self,
        ed: &Entity<MarkdownEditor>,
        matches: Vec<FindMatch>,
        jump_to_next: bool,
        cx: &mut Context<Self>,
    ) {
        self.find.error = None;
        self.find.matches = matches.clone();
        let idx = ed.update(cx, |e, cx| {
            let idx = if jump_to_next {
                find_match_index_for_selection(&matches, e.doc.selection.range(), false)
            } else {
                e.active_find_idx().filter(|&i| i < matches.len())
            };
            e.set_find_matches(matches, idx);
            if jump_to_next && let Some(ix) = idx {
                let range = e.find_matches()[ix].range.clone();
                e.jump_to_match_range(range, cx);
            } else {
                cx.notify();
            }
            idx
        });
        self.find.current_idx = idx;
        cx.notify();
    }

    fn clear_editor_find_on_error(
        &mut self,
        ed: &Entity<MarkdownEditor>,
        err: String,
        cx: &mut Context<Self>,
    ) {
        self.find.error = Some(err);
        self.find.core.clear_matches();
        ed.update(cx, |e, cx| {
            e.clear_find_matches();
            cx.notify();
        });
        cx.notify();
    }

    pub fn refresh_find(&mut self, cx: &mut Context<Self>) {
        self.refresh_find_impl(true, cx);
    }

    pub(super) fn refresh_find_matches_only(&mut self, cx: &mut Context<Self>) {
        self.refresh_find_impl(false, cx);
    }

    fn refresh_find_impl(&mut self, jump_to_next: bool, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        let query = self.find.find_input.read(cx).text().to_string();
        self.find.options.query = query;
        let find_gen = self.find.core.bump_generation();

        if self.find.options.query.is_empty() {
            self.find.error = None;
            self.find.core.clear_matches();
            ed.update(cx, |e, cx| {
                e.clear_find_matches();
                cx.notify();
            });
            cx.notify();
            return;
        }

        let opts = self.find.options.clone();
        if let Err(err) = validate_find_options(&opts) {
            self.clear_editor_find_on_error(&ed, err, cx);
            return;
        }
        self.find.error = None;

        let (doc_id, doc_rev, doc_bytes) = {
            let doc = &ed.read(cx).doc;
            (doc.id, doc.edit_revision, doc.buffer.len_bytes())
        };

        if doc_bytes < STATS_ASYNC_THRESHOLD_BYTES {
            match ed.read(cx).doc.find_all(&opts) {
                Ok(matches) => self.apply_find_results_on_editor(&ed, matches, jump_to_next, cx),
                Err(err) => self.clear_editor_find_on_error(&ed, err, cx),
            }
            return;
        }

        // 大文档（>= 128KB）：进入 60ms 防抖异步搜索前先清空旧查询匹配，防止窗口期内替换/跳转误用旧区间。
        self.find.core.clear_matches();
        ed.update(cx, |e, cx| {
            e.clear_find_matches();
            cx.notify();
        });
        cx.notify();

        let rope = ed.read(cx).doc.buffer.rope_snapshot();
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_millis(60)).await;
            let still_current = this
                .read_with(cx, |this, cx| {
                    this.find.generation == find_gen
                        && this.active_editor().is_some_and(|active| {
                            let doc = &active.read(cx).doc;
                            doc.id == doc_id && doc.edit_revision == doc_rev
                        })
                })
                .unwrap_or(false);
            if !still_current {
                return;
            }
            let result = run_compute(move || find_matches_rope(&rope, &opts)).await;
            let _ = this.update(cx, |this, cx| {
                if this.find.generation != find_gen {
                    return;
                }
                let Some(active) = this.active_editor() else {
                    return;
                };
                let matches_doc = {
                    let doc = &active.read(cx).doc;
                    doc.id == doc_id && doc.edit_revision == doc_rev
                };
                if !matches_doc {
                    return;
                }
                match result {
                    Ok(matches) => {
                        this.apply_find_results_on_editor(&active, matches, jump_to_next, cx)
                    }
                    Err(err) => this.clear_editor_find_on_error(&active, err, cx),
                }
            });
        })
        .detach();
    }

    fn jump_find_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        let idx = ed.update(cx, |e, cx| {
            let idx = if forward {
                find_match_index_for_selection(e.find_matches(), e.doc.selection.range(), true)
            } else {
                prev_match_index(e.find_matches(), e.doc.selection.range().start)
            };
            e.set_active_find_idx(idx);
            if let Some(ix) = idx {
                let range = e.find_matches()[ix].range.clone();
                e.jump_to_match_range(range, cx);
            } else {
                cx.notify();
            }
            idx
        });
        self.find.current_idx = idx;
        cx.notify();
    }

    pub fn find_next(&mut self, cx: &mut Context<Self>) {
        self.jump_find_match(true, cx);
    }

    pub fn find_prev(&mut self, cx: &mut Context<Self>) {
        self.jump_find_match(false, cx);
    }

    pub fn replace_one(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        self.find.options.query = self.find.find_input.read(cx).text().to_string();
        let opts = self.find.options.clone();
        if opts.query.is_empty() {
            return;
        }
        if let Err(err) = validate_find_options(&opts) {
            self.clear_editor_find_on_error(&ed, err.clone(), cx);
            self.notify_error_toast(format!("替换失败: {err}"), cx);
            return;
        }
        self.find.error = None;
        let rep = self.find.replace_input.read(cx).text().to_string();
        let (doc_bytes, is_loading_full) = {
            let doc = &ed.read(cx).doc;
            (doc.buffer.len_bytes(), doc.is_loading_full)
        };
        if is_loading_full {
            self.notify_toast("大文件正在后台加载中，请稍候再替换", cx);
            return;
        }

        if !self.find.matches.is_empty() {
            let matches_snapshot = self.find.matches.clone();
            let replaced = ed.update(cx, |e, cx| {
                let res = e
                    .doc
                    .replace_current_in_matches(&matches_snapshot, &opts, &rep);
                let meta = if matches!(res, Ok(Some(_))) {
                    Some(e.finish_external_doc_edit(false, cx))
                } else {
                    None
                };
                (res, meta)
            });
            match replaced {
                (Ok(Some((removed_ix, delta))), meta) => {
                    self.find.suppress_refresh_change = meta;
                    self.notify_toast("已替换 1 处匹配", cx);
                    if doc_bytes < STATS_ASYNC_THRESHOLD_BYTES {
                        self.refresh_find(cx);
                        return;
                    }
                    // 大文档原地更新剩余匹配区间偏移量，零主线程全文搜索并瞬间跳到下一处匹配。
                    let mut updated = self.find.matches.clone();
                    if removed_ix < updated.len() {
                        updated.remove(removed_ix);
                        if delta != 0 {
                            for m in &mut updated[removed_ix..] {
                                m.range.start = (m.range.start as isize + delta).max(0) as usize;
                                m.range.end = (m.range.end as isize + delta).max(0) as usize;
                            }
                        }
                    }
                    self.apply_find_results_on_editor(&ed, updated, true, cx);
                    return;
                }
                (Ok(None), _) => {}
                (Err(err), _) => {
                    self.clear_editor_find_on_error(&ed, err.clone(), cx);
                    self.notify_error_toast(format!("替换失败: {err}"), cx);
                    return;
                }
            }
        }
        let replaced_meta = ed.update(cx, |e, cx| {
            let ok = e.doc.replace_current_match(&opts, &rep);
            if ok {
                Some(e.finish_external_doc_edit(false, cx))
            } else {
                None
            }
        });
        if let Some(meta) = replaced_meta {
            self.find.suppress_refresh_change = Some(meta);
            self.notify_toast("已替换 1 处匹配", cx);
            self.refresh_find(cx);
        } else {
            self.notify_toast("已替换 0 处匹配", cx);
        }
    }

    pub fn replace_all(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor() else {
            return;
        };
        self.find.options.query = self.find.find_input.read(cx).text().to_string();
        let opts = self.find.options.clone();
        if opts.query.is_empty() {
            return;
        }
        if let Err(err) = validate_find_options(&opts) {
            self.clear_editor_find_on_error(&ed, err.clone(), cx);
            self.notify_error_toast(format!("替换失败: {err}"), cx);
            return;
        }
        self.find.error = None;
        let rep = self.find.replace_input.read(cx).text().to_string();
        let (doc_id, doc_rev, doc_bytes, is_loading_full) = {
            let doc = &ed.read(cx).doc;
            (
                doc.id,
                doc.edit_revision,
                doc.buffer.len_bytes(),
                doc.is_loading_full,
            )
        };
        if is_loading_full {
            self.notify_toast("大文件正在后台加载中，请稍候再替换", cx);
            return;
        }
        if doc_bytes < STATS_ASYNC_THRESHOLD_BYTES {
            let (count, replaced_meta) = ed.update(cx, |e, cx| {
                let c = e.doc.replace_all_matches(&opts, &rep);
                let meta = if c > 0 {
                    Some(e.finish_external_doc_edit(false, cx))
                } else {
                    None
                };
                (c, meta)
            });
            if let Some(meta) = replaced_meta {
                self.find.suppress_refresh_change = Some(meta);
            }
            self.notify_toast(format!("已替换 {count} 处匹配"), cx);
            self.refresh_find(cx);
            return;
        }

        // 大文档（>= 128KB）：在专用 CPU 计算池单遍 O(N) 构造替换文本，避免主线程冻结。
        let rope = ed.read(cx).doc.buffer.rope_snapshot();
        cx.spawn(async move |this, cx| {
            let result = run_compute(move || replace_all_in_rope(&rope, &opts, &rep)).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Some((count, replaced))) => {
                    let Some(active) = this.active_editor() else {
                        return;
                    };
                    let applied_meta = active.update(cx, |e, cx| {
                        if e.doc.id != doc_id {
                            return None;
                        }
                        let ok = e.doc.apply_replaced_full_text(doc_rev, &replaced);
                        if ok {
                            Some(e.finish_external_doc_edit(false, cx))
                        } else {
                            None
                        }
                    });
                    if let Some(meta) = applied_meta {
                        this.find.suppress_refresh_change = Some(meta);
                        this.notify_toast(format!("已替换 {count} 处匹配"), cx);
                        this.refresh_find(cx);
                    }
                }
                Ok(None) => {
                    this.notify_toast("已替换 0 处匹配", cx);
                }
                Err(err) => {
                    this.find.error = Some(err.clone());
                    this.notify_error_toast(format!("替换失败: {err}"), cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn on_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(false, window, cx);
    }

    pub(super) fn on_find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        if self.overlays.core.modal.is_some() {
            return;
        }
        if self.find.visible || !self.find.matches.is_empty() {
            self.find_next(cx);
        }
    }

    pub(super) fn on_find_prev(&mut self, _: &FindPrev, _: &mut Window, cx: &mut Context<Self>) {
        if self.overlays.core.modal.is_some() {
            return;
        }
        if self.find.visible || !self.find.matches.is_empty() {
            self.find_prev(cx);
        }
    }

    pub(super) fn on_replace(&mut self, _: &Replace, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(true, window, cx);
    }

    // --- Workspace Global Search ---

    /// 触发全工作区（含未保存已打开文档）后台可取消检索。
    pub fn trigger_global_search(&mut self, immediate: bool, cx: &mut Context<Self>) {
        let query = self.global_search.input.read(cx).text().to_string();
        self.global_search.options.query = query;

        if self.global_search.options.query.is_empty() {
            self.global_search.core.reset_results();
            cx.notify();
            return;
        }

        let opts = self.global_search.options.clone();
        if let Err(err) = validate_find_options(&opts) {
            self.global_search.core.cancel_search();
            self.global_search.error = Some(err);
            self.global_search.outcome = None;
            cx.notify();
            return;
        }

        let (search_gen, cancel) = self.global_search.core.begin_search();
        let root = self.workspace.tree.root.clone();
        let search_cfg = if self.workspace.is_remote {
            WorkspaceSearchConfig::for_remote()
        } else {
            WorkspaceSearchConfig::for_local()
        };
        // 在主线程做 O(1) Rope 引用快照，保证未保存修改优先于磁盘且不阻塞 UI 线程。
        let open_docs: Vec<_> = self
            .tabs
            .iter()
            .filter_map(|ed| {
                let doc = &ed.read(cx).doc;
                doc.path
                    .as_ref()
                    .map(|p| (p.clone(), doc.buffer.rope_snapshot()))
            })
            .collect();
        cx.notify();

        cx.spawn(async move |this, cx| {
            if !immediate {
                Timer::after(Duration::from_millis(180)).await;
                let still_current = this
                    .read_with(cx, |this, _| {
                        this.global_search.generation == search_gen && !cancel.is_cancelled()
                    })
                    .unwrap_or(false);
                if !still_current {
                    return;
                }
            }
            let cancel_bg = cancel.clone();
            let result = run_background_io(move || {
                search_workspace_files(
                    root.as_deref(),
                    &open_docs,
                    &opts,
                    &search_cfg,
                    cancel_bg.flag(),
                )
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if this.global_search.generation != search_gen || cancel.is_cancelled() {
                    return;
                }
                this.global_search.cancel = None;
                this.global_search.in_flight = false;
                match result {
                    Ok(outcome) => {
                        if outcome.cancelled {
                            return;
                        }
                        this.global_search.error = None;
                        let valid_paths: HashSet<&PathBuf> =
                            outcome.files.iter().map(|f| &f.path).collect();
                        this.global_search
                            .collapsed_files
                            .retain(|p| valid_paths.contains(p));
                        this.global_search.outcome = Some(outcome);
                        this.global_search
                            .scroll
                            .scroll_to_item(0, ScrollStrategy::Top);
                    }
                    Err(err) => {
                        this.global_search.error = Some(err);
                        this.global_search.outcome = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 点击全局搜索命中行后切换或打开目标文档并精准跳转到对应字节区间。
    pub fn jump_to_global_search_hit(
        &mut self,
        path: PathBuf,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let norm_path = if path.is_relative() {
            std::env::current_dir()
                .map(|cwd| cwd.join(&path))
                .unwrap_or(path)
        } else {
            path
        };
        if let Some(existing) = self
            .tabs
            .iter()
            .position(|e| e.read(cx).doc.path.as_ref() == Some(&norm_path))
        {
            self.switch_to_existing_tab_with_jump(
                existing,
                false,
                Some(super::state::PendingJumpTarget::ByteRange(range)),
                cx,
            );
            self.focus_active_editor(window, cx);
            return;
        }
        self.open_path_with_jump(
            norm_path,
            true,
            Some(super::state::PendingJumpTarget::ByteRange(range)),
            cx,
        );
    }

    pub fn on_global_search(
        &mut self,
        _: &GlobalSearch,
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

        let selected_seed = self.active_editor().and_then(|ed| {
            let doc = &ed.read(cx).doc;
            let range = doc.selection.range();
            if !range.is_empty() && range.len() <= 256 {
                let text = doc.buffer.slice_string(range);
                is_valid_find_seed(&text).then_some(text)
            } else {
                None
            }
        });
        self.global_search.input.update(cx, |inp, cx| {
            if let Some(seed) = selected_seed {
                inp.set_text_selected(seed, None, cx);
            } else {
                inp.select_all_text(cx);
            }
        });
        window.focus(&self.global_search.input.read(cx).focus_handle);
        self.trigger_global_search(true, cx);
        cx.notify();
    }

    // --- Quick Open ---

    pub fn refresh_quick_open_candidates(&mut self, cx: &Context<Self>) {
        let query = self.quick_open.input.read(cx).text().to_string();
        let source_list: &[PathBuf] = if self.workspace.tree.root.is_some() {
            &self.quick_open.files
        } else {
            &self.config.recent_files
        };
        self.quick_open.candidates = rank_quick_open_paths(
            &query,
            source_list,
            self.workspace.tree.root.as_deref(),
            &self.config.recent_files,
            50,
        );
        if self.quick_open.candidates.is_empty() {
            self.quick_open.selected = 0;
        } else {
            self.quick_open.selected = self
                .quick_open
                .selected
                .min(self.quick_open.candidates.len() - 1);
        }
    }

    pub fn open_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlays.core.is_confirm_modal() {
            return;
        }
        self.open_modal(ActiveModal::QuickOpen, cx);
        self.quick_open.selected = 0;
        let _ = self.overlays.core.take_pending_focus();
        self.ensure_quick_open_index_async(cx);
        self.refresh_quick_open_candidates(cx);
        self.quick_open
            .scroll
            .scroll_to_item(0, ScrollStrategy::Top);
        self.quick_open
            .input
            .update(cx, |inp, cx| inp.select_all_text(cx));
        window.focus(&self.quick_open.input.read(cx).focus_handle);
        cx.notify();
    }

    /// 异步构建工作区 Markdown 文件列表索引，确保 Quick Open 打开与输入时完全零磁盘阻塞。
    fn ensure_quick_open_index_async(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.workspace.tree.root.clone() else {
            return;
        };
        let need_refresh = self.quick_open.root.as_ref() != Some(&root)
            || (!self.quick_open.indexing && self.quick_open.files.is_empty());
        if !need_refresh || self.quick_open.indexing {
            return;
        }
        self.quick_open.root = Some(root.clone());
        // 先用已展开节点做瞬时首屏预填
        self.quick_open.files = self.workspace.tree.cached_markdown_files();
        self.quick_open.indexing = true;
        self.quick_open.generation = self.quick_open.generation.wrapping_add(1);
        let qo_gen = self.quick_open.generation;
        let cancel = CancelToken::new();
        if let Some(old) = self.quick_open.cancel.replace(cancel.clone()) {
            old.cancel();
        }
        let (max_files, max_depth) = if self.workspace.is_remote {
            (800, 6)
        } else {
            (4000, 16)
        };

        cx.spawn(async move |this, cx| {
            let cancel_bg = cancel.clone();
            let files = run_background_io(move || {
                collect_markdown_files_cancellable(&root, max_files, max_depth, cancel_bg.flag())
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.quick_open.generation != qo_gen || cancel.is_cancelled() {
                    return;
                }
                this.quick_open.cancel = None;
                this.quick_open.files = files;
                this.quick_open.indexing = false;
                this.refresh_quick_open_candidates(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn handle_quick_open_input_event(
        &mut self,
        event: &SimpleInputEvent,
        cx: &mut Context<Self>,
    ) {
        if !self.overlays.is_quick_open() {
            return;
        }
        match event {
            SimpleInputEvent::Changed(_) => {
                self.quick_open.selected = 0;
                self.refresh_quick_open_candidates(cx);
                self.quick_open
                    .scroll
                    .scroll_to_item(0, ScrollStrategy::Top);
            }
            SimpleInputEvent::MoveUp => {
                if let Some((next, wrapped)) = step_cyclic_selection(
                    self.quick_open.selected,
                    self.quick_open.candidates.len(),
                    false,
                ) {
                    self.quick_open.selected = next;
                    let strategy = if wrapped {
                        ScrollStrategy::Bottom
                    } else {
                        ScrollStrategy::Top
                    };
                    self.quick_open.scroll.scroll_to_item(next, strategy);
                }
            }
            SimpleInputEvent::MoveDown => {
                if let Some((next, wrapped)) = step_cyclic_selection(
                    self.quick_open.selected,
                    self.quick_open.candidates.len(),
                    true,
                ) {
                    self.quick_open.selected = next;
                    let strategy = if wrapped {
                        ScrollStrategy::Top
                    } else {
                        ScrollStrategy::Bottom
                    };
                    self.quick_open.scroll.scroll_to_item(next, strategy);
                }
            }
            SimpleInputEvent::Submitted(_) => {
                if let Some(cand) = self
                    .quick_open
                    .candidates
                    .get(self.quick_open.selected)
                    .cloned()
                {
                    self.close_modal(None, cx);
                    self.open_path_impl(cand.path, true, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn on_quick_open(
        &mut self,
        _: &QuickOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.overlays.is_quick_open() {
            self.open_quick_open(window, cx);
        } else {
            self.close_modal(Some(window), cx);
        }
    }
}
