//! Hot Exit：未保存草稿的防抖快照、清理与启动恢复。
//!
//! 4 个文档生命周期钩子（`tabs.rs`）统一调用本模块：
//! - 编辑 → `schedule_draft_snapshot`（800ms 防抖，后台 I/O 池写盘）；
//! - 保存 / 强制重载 / 关闭标签页 → `discard_draft`；
//! - 启动 → `restore_drafts_async`。

use super::ZeroViewApp;
use crate::editor_view::DocumentChangeMeta;
use crate::io_pool::{run_background_io, run_interactive_io};
use gpui::{Context, Timer};
use std::collections::HashMap;
use std::time::Duration;
use zeroview_core::Document;
use zeroview_workspace::draft::{
    DraftEntry, DraftMeta, default_drafts_dir, draft_key, list_drafts, now_unix_secs, remove_draft,
    sweep_orphans, write_draft,
};

const DRAFT_DEBOUNCE: Duration = Duration::from_millis(800);

/// Hot Exit 运行期状态。
#[derive(Default)]
pub(crate) struct HotExitState {
    /// `doc_id` -> 最近一次调度的防抖代际号，用于丢弃过期的快照任务。
    generations: HashMap<u64, u64>,
    /// `doc_id` -> 当前文档对应的草稿键，关闭或保存时据此清理。
    keys: HashMap<u64, String>,
    next_generation: u64,
}

impl ZeroViewApp {
    /// 编辑钩子：文档变脏时防抖落盘草稿；文档回到干净状态时立即清理。
    pub(super) fn schedule_draft_snapshot(
        &mut self,
        ed: &gpui::Entity<crate::editor_view::MarkdownEditor>,
        meta: DocumentChangeMeta,
        cx: &mut Context<Self>,
    ) {
        if !meta.dirty {
            self.discard_draft(meta.doc_id);
            return;
        }
        // 大文件两阶段加载期间正文是截断预览，绝不能当作草稿落盘。
        if ed.read(cx).doc.is_loading_full {
            return;
        }
        self.hot_exit.next_generation = self.hot_exit.next_generation.wrapping_add(1);
        let generation = self.hot_exit.next_generation;
        self.hot_exit.generations.insert(meta.doc_id, generation);

        let weak_ed = ed.downgrade();
        let doc_id = meta.doc_id;
        cx.spawn(async move |this, cx| {
            Timer::after(DRAFT_DEBOUNCE).await;
            // 主线程只做 O(1) Rope 引用计数克隆与元信息采集，写盘交给后台池。
            let snapshot = this
                .update(cx, |this, cx| {
                    if this.hot_exit.generations.get(&doc_id) != Some(&generation) {
                        return None;
                    }
                    let ed = weak_ed.upgrade()?;
                    let doc = &ed.read(cx).doc;
                    if !doc.dirty || doc.is_loading_full {
                        return None;
                    }
                    let key = draft_key(doc.id, doc.path.as_deref());
                    this.hot_exit.keys.insert(doc_id, key.clone());
                    let meta = DraftMeta {
                        key,
                        path: doc.path.clone(),
                        title: doc.path.is_none().then(|| doc.title()),
                        saved_at: now_unix_secs(),
                        disk_len: doc.disk_len(),
                    };
                    Some((meta, doc.buffer.rope_snapshot()))
                })
                .ok()
                .flatten();
            let Some((meta, rope)) = snapshot else {
                return;
            };
            run_background_io(move || {
                let dir = default_drafts_dir();
                if let Err(err) = write_draft(&dir, &meta, &rope.to_string()) {
                    log::warn!(target: "hot_exit", "草稿快照写盘失败: {err}");
                }
            })
            .await;
        })
        .detach();
    }

    /// 保存 / 重载 / 关闭钩子：作废待执行的快照任务并删除已落盘草稿。
    pub(super) fn discard_draft(&mut self, doc_id: u64) {
        self.hot_exit.generations.remove(&doc_id);
        let Some(key) = self.hot_exit.keys.remove(&doc_id) else {
            return;
        };
        // 同路径的另一份文档可能共享键；这里只删除自己写过的键。
        std::thread::Builder::new()
            .name("zv-draft-rm".into())
            .spawn(move || {
                if let Err(err) = remove_draft(&default_drafts_dir(), &key) {
                    log::warn!(target: "hot_exit", "草稿清理失败: {err}");
                }
            })
            .ok();
    }

    /// 启动恢复：扫描草稿目录，为每份草稿重建带未保存标记的标签页。
    pub(super) fn restore_drafts_async(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let loaded = run_interactive_io(|| {
                let dir = default_drafts_dir();
                sweep_orphans(&dir);
                list_drafts(&dir)
                    .into_iter()
                    .map(|entry| {
                        // 读取草稿对应的磁盘原文作为保存基线；失败则无基线。
                        let disk_text = entry
                            .meta
                            .path
                            .as_ref()
                            .and_then(|p| std::fs::read(p).ok())
                            .map(|b| String::from_utf8_lossy(&b).replace("\r\n", "\n"));
                        (entry, disk_text)
                    })
                    .collect::<Vec<(DraftEntry, Option<String>)>>()
            })
            .await;
            if loaded.is_empty() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                let mut restored = 0usize;
                for (entry, disk_text) in loaded {
                    // 与已打开标签页同路径的草稿（用户启动参数已打开该文件）不覆盖，留待下次。
                    if let Some(p) = entry.meta.path.as_ref()
                        && this.tab_index_by_path(p, cx).is_some()
                    {
                        continue;
                    }
                    let id = this.alloc_doc_id();
                    let mut doc = Document::new(id, &entry.text, entry.meta.path.clone());
                    if entry.meta.path.is_none() {
                        doc = doc.with_virtual_title(
                            entry
                                .meta
                                .title
                                .clone()
                                .unwrap_or_else(|| "Untitled.md".to_string()),
                        );
                    }
                    doc.restore_unsaved_draft(disk_text.as_deref());
                    let key = entry.meta.key.clone();
                    this.push_tab(doc, false, cx);
                    this.hot_exit.keys.insert(id, key);
                    restored += 1;
                }
                if restored > 0 {
                    this.notify_toast(
                        format!("已恢复 {restored} 份未保存的草稿，请检查后保存"),
                        cx,
                    );
                }
            });
        })
        .detach();
    }
}
