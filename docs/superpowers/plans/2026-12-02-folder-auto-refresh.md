# ZeroView 文件夹列表自动刷新优化实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 为 ZeroView 构建高可靠、低延迟的跨平台文件夹列表自动刷新系统，并同步完善已打开文档在磁盘被外部删除/恢复时的状态与标签栏反馈。

**Architecture:** 采用三层协同架构：`zeroview-workspace` 提供带异步防抖唤醒、忽略路径过滤与三级降级能力（`FullRecursive` / `DegradedVisibleOnly` / `PollingOnly`）的 `WorkspaceWatcher`，以及带结构比对去重与缺失展开目录宽限清理的 `WorkspaceTree`；`zeroview-core` 在 `Document` 中增加 `disk_missing` 与 `ReloadOutcome::Missing` / `Restored` 状态机；`zeroview-app` 在 `ZeroViewApp` 中将「事件防抖协程 + 窗口激活核对 + 可见目录轻量巡检」统一收敛至 `refresh_workspace_from_fs` 与 `sync_external_changes`，并在标签栏渲染磁盘缺失状态。

**Tech Stack:** Rust (Edition 2024)、GPUI `0.2.2`、`notify 8`、`smol 2`（`smol::channel` / `smol::future::race`）、Cargo workspace 单元测试。

## Global Constraints

- 代码注释与文档全部使用中文。
- 保持 `zeroview-core` 与 `zeroview-workspace` 为无头纯 Rust crate，不引入 GPUI 依赖。
- 仅使用工作区既有依赖（可在 `crates/zeroview-workspace/Cargo.toml` 复用根工作区已声明的 `smol.workspace = true`），不新增外部 crate。
- 保持原有目录忽略规则（`.` 开头、`target`、`node_modules`、`__pycache__`、`dist`、`build`）与 Markdown 扩展名过滤（`md` / `markdown` / `mdown` / `mkd` / `txt`）。
- 不允许 `auto_save` 在磁盘文件被外部删除（`disk_missing == true`）时悄悄把文件写回磁盘；仅允许用户手动保存或关闭确认时重建文件。
- 所有任务按 TDD 节奏推进，每完成一个独立任务即执行验证与提交。

---

## 文件结构映射

- Modify: `crates/zeroview-core/src/document.rs` — 增加 `disk_missing`、`local_dirty`、`ReloadOutcome::{Missing, Restored}` 及对应恢复/保存状态流转。
- Modify: `crates/zeroview-core/src/lib.rs` — 为文档外部删除、重复静默、同内容/新内容恢复、本地冲突与手动重建写盘补充单元测试。
- Modify: `crates/zeroview-workspace/Cargo.toml` — 引入根工作区已有依赖 `smol.workspace = true`。
- Modify: `crates/zeroview-workspace/src/file_tree.rs` — 新增 `normalize_workspace_root`、`FileTreeNode: PartialEq + Eq`、`refresh_if_changed`、`refresh_with_grace`、`visible_watch_dirs` 与失效展开目录宽限清理。
- Modify: `crates/zeroview-workspace/src/watcher.rs` — 重构 `WorkspaceWatcher`，新增 `WatchMode`、`WatchSignal`、`classify_notify_event`、`should_ignore_event_path`、`sync_visible_dirs` 与三级降级策略。
- Modify: `crates/zeroview-workspace/src/lib.rs` — 导出新类型与辅助函数，补充目录树去重、路径规范化、宽限清理、软链接展开及事件分类/过滤测试。
- Modify: `crates/zeroview-app/src/editor_view.rs` — 在 `reload_from_disk` 遇到 `Missing` / `Restored` 时通知视图重绘。
- Modify: `crates/zeroview-app/src/app_state.rs` — 接入 `attach_workspace_watcher`（150ms 防抖 / 400ms 上限）、`observe_window_activation`、分级兜底巡检、`refresh_workspace_from_fs`、`toggle_workspace_dir`、内联编辑/选中/悬停状态清理、`sync_external_changes` 缺失与恢复提示，并调整 `auto_save` 跳过 `disk_missing`。
- Modify: `crates/zeroview-app/src/sidebar.rs` — 点击文件夹行改为调用 `toggle_workspace_dir` 以同步软链接/降级监听集合。
- Modify: `crates/zeroview-app/src/panels.rs` — 手动刷新菜单同步调用 `refresh_workspace_from_fs` / `sync_external_changes`；标签栏为 `disk_missing` 文档显示危险色圆点与缺失提示 tooltip。

---

### Task 1: `zeroview-core` 文档外部删除与恢复状态机

**Files:**
- Modify: `crates/zeroview-core/src/document.rs:145-305`
- Test: `crates/zeroview-core/src/lib.rs:395-430`

**Interfaces:**
- Produces:
  - `Document.disk_missing: bool`（公开字段，默认 `false`）
  - `ReloadOutcome::{NoFile, Unchanged, Reloaded, Conflict, Missing, Restored}`
  - `Document::reload_if_changed(&mut self) -> ReloadOutcome`

- [ ] **Step 1: 在 `crates/zeroview-core/src/lib.rs` 编写失败测试用例**

在 `crates/zeroview-core/src/lib.rs` 现有测试模块末尾（`follows_external_file_modifications` 之后）新增测试 `tracks_external_deletion_and_restoration`：

```rust
    #[test]
    fn tracks_external_deletion_and_restoration() {
        let dir = std::env::temp_dir().join(format!("zeroview-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("note.md");
        std::fs::write(&path, "hello\n").unwrap();

        let mut doc = Document::open_file(1, &path).unwrap();
        assert!(!doc.disk_missing);
        assert!(!doc.dirty);

        // 磁盘文件被外部删除：首次返回 Missing 并标脏，重复轮询不再刷屏。
        std::fs::remove_file(&path).unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Missing);
        assert!(doc.disk_missing);
        assert!(doc.dirty);
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Unchanged);

        // 缺失期间即便本地编辑后撤销回原点，dirty 仍保持 true。
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text("!");
        assert!(doc.undo());
        assert!(doc.disk_missing);
        assert!(doc.dirty);

        // 磁盘文件以原内容恢复：自动清除缺失标记并回到干净态。
        std::fs::write(&path, "hello\n").unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Restored);
        assert!(!doc.disk_missing);
        assert!(!doc.dirty);

        // 再次删除后由外部以新内容写回（且本地无未保存修改）：直接重载并清标。
        std::fs::remove_file(&path).unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Missing);
        std::fs::write(&path, "recreated\n").unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Reloaded);
        assert!(!doc.disk_missing);
        assert!(!doc.dirty);
        assert_eq!(doc.buffer.text(), "recreated\n");

        // 再次删除后本地也做了修改：新版本出现时报 Conflict 并保留本地内容；手动保存可写回。
        std::fs::remove_file(&path).unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Missing);
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text("mine\n");
        std::fs::write(&path, "theirs\n").unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
        assert!(!doc.disk_missing);
        assert!(doc.dirty);
        assert!(doc.buffer.text().ends_with("mine\n"));

        std::fs::remove_file(&path).unwrap();
        assert_eq!(doc.reload_if_changed(), ReloadOutcome::Missing);
        assert!(doc.disk_missing);
        doc.save().unwrap();
        assert!(!doc.disk_missing);
        assert!(!doc.dirty);
        assert!(path.exists());

        std::fs::remove_dir_all(&dir).ok();
    }
```

- [ ] **Step 2: 运行测试确认编译/运行失败**

Run: `cargo test -p zeroview-core tracks_external_deletion_and_restoration`
Expected: FAIL with compile error (`no field disk_missing`, `no variant Missing` / `Restored`)

- [ ] **Step 3: 在 `crates/zeroview-core/src/document.rs` 实现最小正确逻辑**

修改 `ReloadOutcome`、`Document` 结构体以及 `new` / `reload_if_changed` / `mark_saved` / `mark_modified`：

```rust
/// 外部修改检测的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReloadOutcome {
    /// 未命名文档，没有可追随的磁盘文件。
    NoFile,
    /// 磁盘状态无新变化（包括文件持续处于缺失状态）。
    Unchanged,
    /// 已用磁盘内容替换当前文档。
    Reloaded,
    /// 磁盘内容已变化，但本地有未保存修改，保留本地内容。
    Conflict,
    /// 磁盘文件首次被检测到删除或移走。
    Missing,
    /// 此前缺失的磁盘文件以一致内容恢复。
    Restored,
}
```

在 `Document` 结构体中新增字段（紧挨 `pub dirty: bool,` 后）：

```rust
    pub dirty: bool,
    /// 磁盘文件已被外部删除或移走（仅在本地保留内存版本）。
    pub disk_missing: bool,
    /// 本地正文相对上次保存点是否存在未保存修改。
    local_dirty: bool,
```

在 `Document::new` 中初始化这两个字段为 `false`：

```rust
            dirty: false,
            disk_missing: false,
            local_dirty: false,
```

更新 `reload_if_changed`、`mark_saved` 和 `mark_modified`：

```rust
    /// 检测磁盘文件是否被其他程序改写或删除，必要时重载或标记缺失。
    /// 本地存在未保存修改时绝不覆盖，只报告 `Conflict`。
    pub fn reload_if_changed(&mut self) -> ReloadOutcome {
        let Some(path) = self.path.clone() else {
            return ReloadOutcome::NoFile;
        };
        let Some(stamp) = disk_stamp(&path) else {
            if !self.disk_missing {
                self.disk_missing = true;
                self.dirty = true;
                return ReloadOutcome::Missing;
            }
            return ReloadOutcome::Unchanged;
        };

        let was_missing = self.disk_missing;
        if !was_missing && self.disk_stamp == Some(stamp) {
            return ReloadOutcome::Unchanged;
        }
        let Ok(bytes) = fs::read(&path) else {
            return ReloadOutcome::Unchanged;
        };

        // 先记下读取前的版本：若读取期间文件又被改写，下一轮仍能检测到。
        self.disk_stamp = Some(stamp);
        self.disk_missing = false;
        let decoded = decode_markdown_bytes(&bytes);
        let normalized = decoded.replace("\r\n", "\n");
        if normalized == self.buffer.text() {
            // 内容与当前内存一致：同步刷新保存基线并消除缺失/脏标。
            self.mark_saved();
            return if was_missing {
                ReloadOutcome::Restored
            } else {
                ReloadOutcome::Unchanged
            };
        }
        if self.local_dirty {
            self.dirty = true;
            return ReloadOutcome::Conflict;
        }
        self.replace_with_disk_content(&normalized);
        ReloadOutcome::Reloaded
    }
```

```rust
    /// 记录当前内容为已保存状态（写完盘或刚打开文件时调用）。
    fn mark_saved(&mut self) {
        self.saved_len = self.buffer.len_bytes();
        self.saved_hash = content_hash(&self.buffer);
        self.local_dirty = false;
        self.disk_missing = false;
        self.dirty = false;
    }

    /// 内容变化后刷新未保存标记。
    /// 长度先回到保存点的长度时再比对哈希，能识别「全部改回原样」的情形
    /// （逐字删回、撤销/重做回到保存点都不再算未保存）。
    /// 若磁盘文件当前缺失，则总体 `dirty` 仍保持为 true。
    fn mark_modified(&mut self) {
        let reverted = self.saved_len == self.buffer.len_bytes()
            && self.saved_len <= DIRTY_CHECK_MAX_BYTES
            && content_hash(&self.buffer) == self.saved_hash;
        self.local_dirty = !reverted;
        self.dirty = self.local_dirty || self.disk_missing;
    }
```

- [ ] **Step 4: 运行 `zeroview-core` 全部测试验证通过**

Run: `cargo test -p zeroview-core`
Expected: PASS（含 `follows_external_file_modifications`、`dirty_flag_clears_when_content_reverts_to_saved`、`tracks_external_deletion_and_restoration` 全部通过）

- [ ] **Step 5: 提交 Task 1**

```bash
git add crates/zeroview-core/src/document.rs crates/zeroview-core/src/lib.rs
git commit -m "feat(core): 支持检测已打开文档的外部删除与磁盘恢复状态"
```

---

### Task 2: `zeroview-workspace` 目录树规范化、结构去重与失效展开清理

**Files:**
- Modify: `crates/zeroview-workspace/src/file_tree.rs:1-155`
- Modify: `crates/zeroview-workspace/src/lib.rs:8-13`
- Test: `crates/zeroview-workspace/src/lib.rs:15-117`

**Interfaces:**
- Consumes: `std::time::{Duration, Instant}`, `std::collections::HashMap`
- Produces:
  - `FileTreeNode: PartialEq + Eq`
  - `pub fn normalize_workspace_root(root: PathBuf) -> PathBuf`
  - `pub fn should_ignore_entry(name: &str) -> bool`（改为 `pub` 供 `watcher.rs` 复用）
  - `WorkspaceTree::refresh_if_changed(&mut self) -> bool`
  - `WorkspaceTree::refresh_with_grace(&mut self, now: Instant, missing_grace: Duration) -> bool`
  - `WorkspaceTree::visible_watch_dirs(&self) -> Vec<PathBuf>`

- [ ] **Step 1: 在 `crates/zeroview-workspace/src/lib.rs` 编写失败测试**

在 `crates/zeroview-workspace/src/lib.rs` 的 `tests` 模块末尾新增测试：

```rust
    #[test]
    fn tree_refresh_if_changed_dedups_and_prunes_missing_expanded_dirs() {
        use std::time::{Duration, Instant};

        let base = std::env::temp_dir().join(format!("zeroview_tree_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("sub")).unwrap();
        std::fs::write(base.join("a.md"), "# A").unwrap();

        let mut tree = WorkspaceTree::default();
        tree.set_root(base.clone());
        assert!(!tree.refresh_if_changed());

        // 展开 sub 并新增文件后，refresh_if_changed 应返回 true，再次刷新无变动返回 false。
        tree.toggle_dir(&base.join("sub"));
        assert!(!tree.refresh_if_changed());
        std::fs::write(base.join("sub").join("b.md"), "# B").unwrap();
        assert!(tree.refresh_if_changed());
        assert!(tree.visible_nodes.iter().any(|n| n.name == "b.md"));
        assert!(!tree.refresh_if_changed());

        // 验证 visible_watch_dirs 包含 root 与已展开目录。
        let watch_dirs = tree.visible_watch_dirs();
        assert!(watch_dirs.contains(&base));
        assert!(watch_dirs.contains(&base.join("sub")));

        // 外部删除 sub：宽限期内保留展开记录；超过宽限期后自动清理 expanded_dirs。
        std::fs::remove_dir_all(base.join("sub")).unwrap();
        let t0 = Instant::now();
        assert!(tree.refresh_with_grace(t0, Duration::from_millis(1500)));
        assert!(tree.expanded_dirs.contains(&base.join("sub")));
        assert!(!tree.refresh_with_grace(t0 + Duration::from_millis(1600), Duration::from_millis(1500)));
        assert!(!tree.expanded_dirs.contains(&base.join("sub")));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn normalizes_relative_workspace_root_and_preserves_dot_parent_segments() {
        let cwd = std::env::current_dir().unwrap();
        let norm = normalize_workspace_root(PathBuf::from("."));
        assert!(norm.is_absolute());
        assert_eq!(norm, cwd);
        assert!(norm.file_name().is_some());
    }
```

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p zeroview-workspace tree_refresh_if_changed_dedups`
Expected: FAIL with compile error (`no method named refresh_if_changed`, `cannot find function normalize_workspace_root`)

- [ ] **Step 3: 实现 `crates/zeroview-workspace/src/file_tree.rs` 与导出更新**

在 `crates/zeroview-workspace/src/file_tree.rs` 顶部及 `WorkspaceTree` 区域做如下修改（保留后续行 153-381 不变）：

```rust
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

/// 外部原子替换（先删后建）目录时保留展开状态的宽限时间。
const EXPANDED_MISSING_GRACE: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileTreeNode {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub depth: usize,
    pub expanded: bool,
    pub is_cloud_offline: bool,
}

#[derive(Debug, Clone, Default)]
pub struct WorkspaceTree {
    pub root: Option<PathBuf>,
    pub expanded_dirs: HashSet<PathBuf>,
    pub visible_nodes: Vec<FileTreeNode>,
    /// 记录已展开目录首次从磁盘消失的时间，避免瞬时原子替换误折叠。
    missing_expanded_since: HashMap<PathBuf, Instant>,
}

/// 将工作区根目录规范化为消除 `.` / `..` 的绝对路径，保留末段名称供 UI 展示。
pub fn normalize_workspace_root(root: PathBuf) -> PathBuf {
    let abs = if root.is_relative() {
        std::env::current_dir()
            .map(|cwd| cwd.join(&root))
            .unwrap_or(root)
    } else {
        root
    };
    let mut out = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            other => out.push(other),
        }
    }
    if out.as_os_str().is_empty() {
        abs
    } else {
        out
    }
}

impl WorkspaceTree {
    pub fn set_root(&mut self, root: PathBuf) {
        let root = normalize_workspace_root(root);
        self.expanded_dirs.clear();
        self.missing_expanded_since.clear();
        self.expanded_dirs.insert(root.clone());
        self.root = Some(root);
        self.refresh();
    }

    pub fn toggle_dir(&mut self, dir: &Path) {
        if self.expanded_dirs.contains(dir) {
            self.expanded_dirs.remove(dir);
            self.missing_expanded_since.remove(dir);
        } else {
            self.expanded_dirs.insert(dir.to_path_buf());
            self.missing_expanded_since.remove(dir);
        }
        self.refresh();
    }

    pub fn refresh(&mut self) {
        let _ = self.refresh_with_grace(Instant::now(), EXPANDED_MISSING_GRACE);
    }

    /// 重新扫描可见目录树；仅当展示节点集合确实发生变化时更新并返回 `true`。
    pub fn refresh_if_changed(&mut self) -> bool {
        self.refresh_with_grace(Instant::now(), EXPANDED_MISSING_GRACE)
    }

    /// 带缺失宽限期的目录树增量比对刷新：持续消失超过 `missing_grace` 的展开目录会被清理。
    pub fn refresh_with_grace(&mut self, now: Instant, missing_grace: Duration) -> bool {
        let Some(root) = self.root.clone() else {
            let had_nodes = !self.visible_nodes.is_empty();
            self.visible_nodes.clear();
            self.missing_expanded_since.clear();
            return had_nodes;
        };

        let mut expired = Vec::new();
        for dir in &self.expanded_dirs {
            if dir == &root {
                continue;
            }
            if dir.is_dir() {
                self.missing_expanded_since.remove(dir);
            } else {
                let first_seen = *self
                    .missing_expanded_since
                    .entry(dir.clone())
                    .or_insert(now);
                if now.saturating_duration_since(first_seen) >= missing_grace {
                    expired.push(dir.clone());
                }
            }
        }
        for dir in expired {
            self.expanded_dirs.remove(&dir);
            self.missing_expanded_since.remove(&dir);
        }
        self.missing_expanded_since
            .retain(|dir, _| self.expanded_dirs.contains(dir));

        let mut next_nodes = Vec::new();
        collect_dir_nodes(&root, 0, &self.expanded_dirs, &mut next_nodes);
        if next_nodes == self.visible_nodes {
            return false;
        }
        self.visible_nodes = next_nodes;
        true
    }

    /// 返回当前实际可见并处于展开状态的目录列表（根目录 + 可达展开子目录），
    /// 供监听器的软链接追加监听及降级模式使用。
    pub fn visible_watch_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Some(root) = self.root.as_ref().filter(|p| p.is_dir()) {
            dirs.push(root.clone());
        }
        for node in &self.visible_nodes {
            if node.is_dir && node.expanded {
                dirs.push(node.path.clone());
            }
        }
        dirs
    }
}
```

并将 `file_tree.rs` 第 145 行的 `fn should_ignore_entry` 改为 `pub fn should_ignore_entry(name: &str) -> bool`。

更新 `crates/zeroview-workspace/src/lib.rs` 导出：

```rust
pub use file_tree::{
    FileTreeNode, WorkspaceTree, can_move_entry, create_folder, create_markdown_file, delete_entry,
    is_cloud_placeholder, is_markdown_file, move_entry, next_available_folder_name,
    next_available_markdown_name, normalize_workspace_root, rename_entry, search_markdown_files,
    should_ignore_entry, validate_entry_name,
};
```

- [ ] **Step 4: 运行 `zeroview-workspace` 全部测试验证通过**

Run: `cargo test -p zeroview-workspace`
Expected: PASS

- [ ] **Step 5: 提交 Task 2**

```bash
git add crates/zeroview-workspace/src/file_tree.rs crates/zeroview-workspace/src/lib.rs
git commit -m "feat(workspace): 优化目录树路径规范化、结构去重与失效展开目录清理"
```

---

### Task 3: `zeroview-workspace` 异步监听、事件过滤与三级降级机制

**Files:**
- Modify: `crates/zeroview-workspace/Cargo.toml:1-11`
- Modify: `crates/zeroview-workspace/src/watcher.rs:1-31`
- Modify: `crates/zeroview-workspace/src/lib.rs:13-117`

**Interfaces:**
- Consumes: `smol::channel`, `crate::file_tree::{normalize_workspace_root, should_ignore_entry}`
- Produces:
  - `WatchMode::{FullRecursive, DegradedVisibleOnly, PollingOnly}`
  - `WatchSignal::{TreeChanged, ContentChanged(PathBuf), Rescan}`
  - `WorkspaceWatcher::watch(dir: &Path) -> Self`
  - `WorkspaceWatcher::mode(&self) -> WatchMode`
  - `WorkspaceWatcher::receiver(&self) -> smol::channel::Receiver<WatchSignal>`
  - `WorkspaceWatcher::sync_visible_dirs(&mut self, visible_dirs: &[PathBuf])`

- [ ] **Step 1: 在 `crates/zeroview-workspace/Cargo.toml` 添加 `smol.workspace = true` 并在 `lib.rs` 编写失败测试**

修改 `crates/zeroview-workspace/Cargo.toml`（在 `[dependencies]` 中添加 `smol.workspace = true`）：

```toml
[dependencies]
directories.workspace = true
notify.workspace = true
serde.workspace = true
smol.workspace = true
toml.workspace = true
```

在 `crates/zeroview-workspace/src/lib.rs` 的 `tests` 模块新增事件分类、相对忽略路径过滤以及真实目录监听测试：

```rust
    #[test]
    fn classifies_watcher_events_and_filters_ignored_relative_paths() {
        use notify::event::{CreateKind, DataChange, ModifyKind, RemoveKind, RenameMode};
        use notify::{Event, EventKind};

        // 即使工作区自身处于带 `.` 的祖先目录下，工作区内部正常文件也不应被过滤。
        let root = PathBuf::from("/tmp/.hidden-parent/notes");
        let canonical_root = PathBuf::from("/private/tmp/.hidden-parent/notes");
        let extra = Vec::new();

        let create_md = Event::new(EventKind::Create(CreateKind::File))
            .add_path(canonical_root.join("sub/hello.md"));
        assert_eq!(
            watcher::classify_notify_event(&create_md, &root, &canonical_root, &extra),
            vec![WatchSignal::TreeChanged]
        );

        let create_git = Event::new(EventKind::Create(CreateKind::File))
            .add_path(canonical_root.join(".git/index.lock"));
        assert!(watcher::classify_notify_event(&create_git, &root, &canonical_root, &extra).is_empty());

        let create_target = Event::new(EventKind::Create(CreateKind::File))
            .add_path(root.join("target/debug/out"));
        assert!(watcher::classify_notify_event(&create_target, &root, &canonical_root, &extra).is_empty());

        let modify_md = Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Content)))
            .add_path(canonical_root.join("readme.md"));
        assert_eq!(
            watcher::classify_notify_event(&modify_md, &root, &canonical_root, &extra),
            vec![WatchSignal::ContentChanged(canonical_root.join("readme.md"))]
        );

        let rename_md = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Any)))
            .add_path(canonical_root.join("renamed.md"));
        assert_eq!(
            watcher::classify_notify_event(&rename_md, &root, &canonical_root, &extra),
            vec![WatchSignal::TreeChanged]
        );

        let remove_md = Event::new(EventKind::Remove(RemoveKind::File))
            .add_path(canonical_root.join("gone.md"));
        assert_eq!(
            watcher::classify_notify_event(&remove_md, &root, &canonical_root, &extra),
            vec![WatchSignal::TreeChanged]
        );

        // 空路径的 Rescan / Other 事件必须放行。
        let rescan = Event::new(EventKind::Other);
        assert_eq!(
            watcher::classify_notify_event(&rescan, &root, &canonical_root, &extra),
            vec![WatchSignal::Rescan]
        );
    }

    #[test]
    fn watcher_falls_back_cleanly_for_missing_dir_and_emits_signals_for_real_dir() {
        let missing = std::env::temp_dir().join(format!("zeroview_missing_ws_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&missing);
        let fallback = WorkspaceWatcher::watch(&missing);
        assert_eq!(fallback.mode(), WatchMode::PollingOnly);

        let dir = std::env::temp_dir().join(format!("zeroview_watch_live_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut watcher = WorkspaceWatcher::watch(&dir);
        assert_eq!(watcher.mode(), WatchMode::FullRecursive);
        let rx = watcher.receiver();

        std::fs::write(dir.join("added.md"), "# added").unwrap();
        let sig = smol::block_on(async {
            smol::future::race(async { rx.recv().await.ok() }, async {
                smol::Timer::after(std::time::Duration::from_secs(3)).await;
                None
            })
            .await
        });
        assert!(sig.is_some());

        watcher.sync_visible_dirs(&[dir.clone()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
```

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p zeroview-workspace classifies_watcher_events`
Expected: FAIL with compile error (`cannot find type WatchSignal`, `WatchMode`, `classify_notify_event`)

- [ ] **Step 3: 实现 `crates/zeroview-workspace/src/watcher.rs` 并更新 `lib.rs` 导出**

重写 `crates/zeroview-workspace/src/watcher.rs`：

```rust
use crate::file_tree::{normalize_workspace_root, should_ignore_entry};
use notify::event::ModifyKind;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use smol::channel::{self, Receiver, Sender};
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

/// 监听器的工作模式：优先完整递归，受限时自动降级，杜绝静默失灵。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchMode {
    /// 根目录递归监听，并为展开的外部软链接子目录附加非递归监听。
    FullRecursive,
    /// 递归监听受限（如 inotify 上限或局部无权限），降级为只监听当前展开目录。
    DegradedVisibleOnly,
    /// 原生监听不可用，完全交由上层定时巡检兜底。
    PollingOnly,
}

/// 归类后的文件系统变更信号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchSignal {
    /// 文件或目录增删、改名或属性变更，需要核对目录树。
    TreeChanged,
    /// 仅文件正文内容变更，用于低延迟同步已打开文档。
    ContentChanged(PathBuf),
    /// 底层发生事件溢出或模糊通知，需要全量核对。
    Rescan,
}

/// 工作区文件系统监听器：封装原生 `notify` 事件流、路径过滤与动态补充监听。
pub struct WorkspaceWatcher {
    root: PathBuf,
    canonical_root: PathBuf,
    mode: WatchMode,
    watcher: Option<RecommendedWatcher>,
    watched_extra_dirs: HashSet<PathBuf>,
    extra_roots: Arc<Mutex<Vec<(PathBuf, PathBuf)>>>,
    pub events: Receiver<WatchSignal>,
}

impl WorkspaceWatcher {
    pub fn watch(dir: &Path) -> Self {
        let root = normalize_workspace_root(dir.to_path_buf());
        let canonical_root = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        let (tx, rx) = channel::unbounded();
        let extra_roots: Arc<Mutex<Vec<(PathBuf, PathBuf)>>> = Arc::new(Mutex::new(Vec::new()));

        let mut watcher = match create_recommended_watcher(
            root.clone(),
            canonical_root.clone(),
            extra_roots.clone(),
            tx,
        ) {
            Ok(w) => w,
            Err(_) => {
                return Self {
                    root,
                    canonical_root,
                    mode: WatchMode::PollingOnly,
                    watcher: None,
                    watched_extra_dirs: HashSet::new(),
                    extra_roots,
                    events: rx,
                };
            }
        };

        let mut watched_extra_dirs = HashSet::new();
        let mode = if watcher.watch(&root, RecursiveMode::Recursive).is_ok() {
            WatchMode::FullRecursive
        } else if watcher.watch(&root, RecursiveMode::NonRecursive).is_ok() {
            watched_extra_dirs.insert(root.clone());
            WatchMode::DegradedVisibleOnly
        } else {
            return Self {
                root,
                canonical_root,
                mode: WatchMode::PollingOnly,
                watcher: None,
                watched_extra_dirs,
                extra_roots,
                events: rx,
            };
        };

        Self {
            root,
            canonical_root,
            mode,
            watcher: Some(watcher),
            watched_extra_dirs,
            extra_roots,
            events: rx,
        }
    }

    pub fn mode(&self) -> WatchMode {
        self.mode
    }

    pub fn receiver(&self) -> Receiver<WatchSignal> {
        self.events.clone()
    }

    /// 同步当前界面中真正展开的可见目录：
    /// - `FullRecursive` 下补充监听指向工作区外部的软链接目录；
    /// - `DegradedVisibleOnly` 下为每个可见展开目录维护非递归监听。
    pub fn sync_visible_dirs(&mut self, visible_dirs: &[PathBuf]) {
        let Some(watcher) = self.watcher.as_mut() else {
            return;
        };

        let mut desired: HashSet<PathBuf> = HashSet::new();
        let mut next_extra_roots: Vec<(PathBuf, PathBuf)> = Vec::new();

        match self.mode {
            WatchMode::PollingOnly => return,
            WatchMode::FullRecursive => {
                for dir in visible_dirs {
                    if let Ok(canon) = fs::canonicalize(dir) {
                        if !canon.starts_with(&self.canonical_root) {
                            desired.insert(canon.clone());
                            next_extra_roots.push((dir.clone(), canon));
                        }
                    }
                }
            }
            WatchMode::DegradedVisibleOnly => {
                for dir in visible_dirs {
                    if dir.is_dir() {
                        desired.insert(dir.clone());
                        if let Ok(canon) = fs::canonicalize(dir) {
                            if canon != *dir {
                                next_extra_roots.push((dir.clone(), canon));
                            }
                        }
                    }
                }
            }
        }

        if let Ok(mut guard) = self.extra_roots.lock() {
            *guard = next_extra_roots;
        }

        let to_remove: Vec<PathBuf> = self
            .watched_extra_dirs
            .difference(&desired)
            .cloned()
            .collect();
        for path in to_remove {
            let _ = watcher.unwatch(&path);
            self.watched_extra_dirs.remove(&path);
        }

        for path in desired {
            if !self.watched_extra_dirs.contains(&path) {
                if watcher.watch(&path, RecursiveMode::NonRecursive).is_ok() {
                    self.watched_extra_dirs.insert(path);
                }
            }
        }
    }
}

fn create_recommended_watcher(
    root: PathBuf,
    canonical_root: PathBuf,
    extra_roots: Arc<Mutex<Vec<(PathBuf, PathBuf)>>>,
    tx: Sender<WatchSignal>,
) -> notify::Result<RecommendedWatcher> {
    notify::recommended_watcher(move |res: notify::Result<Event>| {
        let Ok(event) = res else {
            return;
        };
        let extra = extra_roots
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|e| e.into_inner().clone());
        for sig in classify_notify_event(&event, &root, &canonical_root, &extra) {
            let _ = tx.try_send(sig);
        }
    })
}

/// 将 `notify::Event` 分类并过滤忽略路径。纯函数以便单元测试。
pub fn classify_notify_event(
    event: &Event,
    root: &Path,
    canonical_root: &Path,
    extra_roots: &[(PathBuf, PathBuf)],
) -> Vec<WatchSignal> {
    match event.kind {
        EventKind::Other | EventKind::Any => vec![WatchSignal::Rescan],
        EventKind::Create(_)
        | EventKind::Remove(_)
        | EventKind::Modify(ModifyKind::Name(_))
        | EventKind::Modify(ModifyKind::Metadata(_)) => {
            if event.paths.is_empty()
                || event
                    .paths
                    .iter()
                    .any(|p| !should_ignore_event_path(p, root, canonical_root, extra_roots))
            {
                vec![WatchSignal::TreeChanged]
            } else {
                Vec::new()
            }
        }
        EventKind::Modify(ModifyKind::Data(_)) | EventKind::Modify(ModifyKind::Any) => event
            .paths
            .iter()
            .filter(|p| !should_ignore_event_path(p, root, canonical_root, extra_roots))
            .cloned()
            .map(WatchSignal::ContentChanged)
            .collect(),
        EventKind::Access(_) => Vec::new(),
    }
}

/// 判断事件路径是否落入工作区内部忽略目录（如 `.git`、`target`、`node_modules` 或隐藏文件）。
/// 只检查相对于工作区/附加监听根目录的相对路径分量，避免祖先路径含 `.` 导致误过滤。
pub fn should_ignore_event_path(
    path: &Path,
    root: &Path,
    canonical_root: &Path,
    extra_roots: &[(PathBuf, PathBuf)],
) -> bool {
    let rel = path
        .strip_prefix(canonical_root)
        .ok()
        .or_else(|| path.strip_prefix(root).ok())
        .or_else(|| {
            extra_roots.iter().find_map(|(raw, canon)| {
                path.strip_prefix(canon)
                    .ok()
                    .or_else(|| path.strip_prefix(raw).ok())
            })
        });

    match rel {
        Some(rel_path) => {
            if rel_path.as_os_str().is_empty() {
                return false;
            }
            rel_path.components().any(|comp| {
                matches!(
                    comp,
                    Component::Normal(seg) if should_ignore_entry(&seg.to_string_lossy())
                )
            })
        }
        None => path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(should_ignore_entry),
    }
}
```

在 `crates/zeroview-workspace/src/lib.rs` 第 13 行更新导出：

```rust
pub use watcher::{WatchMode, WatchSignal, WorkspaceWatcher};
```

- [ ] **Step 4: 运行 `zeroview-workspace` 全部测试验证通过**

Run: `cargo test -p zeroview-workspace`
Expected: PASS（含新增 `classifies_watcher_events_and_filters_ignored_relative_paths`、`watcher_falls_back_cleanly_for_missing_dir_and_emits_signals_for_real_dir`）

- [ ] **Step 5: 提交 Task 3**

```bash
git add crates/zeroview-workspace/Cargo.toml crates/zeroview-workspace/src/watcher.rs crates/zeroview-workspace/src/lib.rs
git commit -m "feat(workspace): 升级异步防抖监听通道、相对路径过滤与三级降级机制"
```

---

### Task 4: `zeroview-app` 三通道刷新协调、状态清理与标签栏视觉提示

**Files:**
- Modify: `crates/zeroview-app/src/editor_view.rs:866-879`
- Modify: `crates/zeroview-app/src/app_state.rs:1-26,166-220,258-475,868-880,1045-1075,1134-1310`
- Modify: `crates/zeroview-app/src/sidebar.rs:540-546`
- Modify: `crates/zeroview-app/src/panels.rs:247-422,1908-1920,2268-2282`

**Interfaces:**
- Consumes: `zeroview_workspace::{WatchMode, WatchSignal, WorkspaceWatcher}`, `zeroview_core::ReloadOutcome`
- Produces:
  - `ZeroViewApp::refresh_workspace_from_fs(&mut self, cx: &mut Context<Self>) -> bool`
  - `ZeroViewApp::toggle_workspace_dir(&mut self, dir: &Path, cx: &mut Context<Self>)`
  - `ZeroViewApp::sync_watcher_visible_dirs(&mut self)`
  - `pub(crate) fn sync_external_changes(&mut self, cx: &mut Context<Self>)`

- [ ] **Step 1: 更新 `crates/zeroview-app/src/editor_view.rs` 的 `reload_from_disk`**

将 `crates/zeroview-app/src/editor_view.rs:868-878` 更新为：

```rust
    pub fn reload_from_disk(&mut self, cx: &mut Context<Self>) -> ReloadOutcome {
        let outcome = self.doc.reload_if_changed();
        match outcome {
            ReloadOutcome::Reloaded => {
                self.active_table_cell = None;
                self.active_table_source = None;
                self.active_source_block = None;
                self.marked_range = None;
                cx.notify();
            }
            ReloadOutcome::Missing | ReloadOutcome::Restored => {
                cx.notify();
            }
            ReloadOutcome::NoFile | ReloadOutcome::Unchanged | ReloadOutcome::Conflict => {}
        }
        outcome
    }
```

- [ ] **Step 2: 更新 `crates/zeroview-app/src/app_state.rs` 引入与字段**

1. 在 `crates/zeroview-app/src/app_state.rs` 顶部 import 补充 `Task` 与 `WatchMode, WatchSignal`：

```rust
use gpui::{
    Action, AnyView, App, Bounds, Context, CursorStyle, Entity, ExternalPaths, FocusHandle,
    Focusable, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollHandle, SharedString, Subscription, Task, Timer, Window, div, prelude::*, px,
};
```

```rust
use zeroview_workspace::{
    AppConfig, SidebarTab, WatchMode, WatchSignal, WorkspaceTree, WorkspaceWatcher, create_folder,
    create_markdown_file, delete_entry, move_entry, next_available_folder_name,
    next_available_markdown_name, rename_entry,
};
```

2. 在 `ZeroViewApp` 结构体（约第 173 行）新增 `watcher_task` 与 `last_tree_reconcile_at`：

```rust
    pub workspace_tree: WorkspaceTree,
    pub watcher: Option<WorkspaceWatcher>,
    watcher_task: Option<Task<()>>,
    last_tree_reconcile_at: Instant,
```

- [ ] **Step 3: 改造 `ZeroViewApp::new`、`attach_workspace_watcher`、`background_tick`、`sync_external_changes`、`set_workspace_root` 与目录状态同步**

1. 在 `ZeroViewApp::new`（替换第 261-271 行、307-308 行与 348-395 行附近对应段）：

```rust
        let mut workspace_tree = WorkspaceTree::default();
        if let Some(root) = config
            .last_workspace
            .clone()
            .filter(|p| restore_last_workspace && p.is_dir())
        {
            workspace_tree.set_root(root);
        }
```

在 `Self { ... }` 中初始化：

```rust
            workspace_tree,
            watcher: None,
            watcher_task: None,
            last_tree_reconcile_at: Instant::now(),
```

在 `let mut app = Self { ... };` 之后：

```rust
        for path in initial_paths {
            if path.is_dir() {
                app.set_workspace_root(path, cx);
            } else if path.is_file() {
                app.open_path(path, window, cx);
            }
        }
        // 未通过命令行指定目录但恢复了上次工作区时，补充挂接监听器。
        if !has_dir_arg {
            if let Some(root) = app.workspace_tree.root.clone() {
                app.attach_workspace_watcher(&root, cx);
            }
        }
```

同时在 `ZeroViewApp::new` 注册窗口激活监听（保存到 `app._subs`）：

```rust
        let activation_sub = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.refresh_workspace_from_fs(cx);
                this.sync_external_changes(cx);
            }
        });
        app._subs.push(activation_sub);
```

2. 新增 `attach_workspace_watcher`、`sync_watcher_visible_dirs`、`toggle_workspace_dir` 与 `refresh_workspace_from_fs`，并更新 `background_tick`、`sync_external_changes` 与 `set_workspace_root`：

```rust
    /// 为指定根目录创建文件系统监听器并启动异步防抖接收任务。
    fn attach_workspace_watcher(&mut self, root: &Path, cx: &mut Context<Self>) {
        let mut watcher = WorkspaceWatcher::watch(root);
        watcher.sync_visible_dirs(&self.workspace_tree.visible_watch_dirs());
        let rx = watcher.receiver();
        self.watcher = Some(watcher);
        self.last_tree_reconcile_at = Instant::now();

        let task = cx.spawn(async move |this, cx| {
            const DEBOUNCE_WINDOW: Duration = Duration::from_millis(150);
            const MAX_BATCH_WAIT: Duration = Duration::from_millis(400);
            loop {
                let Ok(first) = rx.recv().await else {
                    break;
                };
                let mut need_tree_refresh =
                    matches!(first, WatchSignal::TreeChanged | WatchSignal::Rescan);
                let mut need_doc_sync = matches!(
                    first,
                    WatchSignal::TreeChanged | WatchSignal::Rescan | WatchSignal::ContentChanged(_)
                );

                let batch_start = Instant::now();
                loop {
                    let elapsed = batch_start.elapsed();
                    if elapsed >= MAX_BATCH_WAIT {
                        break;
                    }
                    let wait = DEBOUNCE_WINDOW.min(MAX_BATCH_WAIT - elapsed);
                    let next = smol::future::race(
                        async { rx.recv().await.ok().map(Some) },
                        async {
                            Timer::after(wait).await;
                            Some(None)
                        },
                    )
                    .await;
                    match next {
                        Some(Some(sig)) => {
                            if matches!(sig, WatchSignal::TreeChanged | WatchSignal::Rescan) {
                                need_tree_refresh = true;
                            }
                            need_doc_sync = true;
                            while let Ok(more) = rx.try_recv() {
                                if matches!(more, WatchSignal::TreeChanged | WatchSignal::Rescan) {
                                    need_tree_refresh = true;
                                }
                                need_doc_sync = true;
                            }
                        }
                        Some(None) | None => break,
                    }
                }

                let ok = this
                    .update(cx, |this, cx| {
                        if need_tree_refresh {
                            this.refresh_workspace_from_fs(cx);
                        }
                        if need_doc_sync {
                            this.sync_external_changes(cx);
                        }
                    })
                    .is_ok();
                if !ok {
                    break;
                }
            }
        });
        self.watcher_task = Some(task);
    }

    pub fn sync_watcher_visible_dirs(&mut self) {
        if let Some(watcher) = self.watcher.as_mut() {
            watcher.sync_visible_dirs(&self.workspace_tree.visible_watch_dirs());
        }
    }

    pub fn toggle_workspace_dir(&mut self, dir: &Path, cx: &mut Context<Self>) {
        self.selected_tree_dir = Some(dir.to_path_buf());
        self.workspace_tree.toggle_dir(dir);
        self.sync_watcher_visible_dirs();
        cx.notify();
    }

    /// 从磁盘重新核对可见目录树：仅在列表结构变化时重绘，并清理已失效的树交互状态。
    pub fn refresh_workspace_from_fs(&mut self, cx: &mut Context<Self>) -> bool {
        self.last_tree_reconcile_at = Instant::now();
        if self.workspace_tree.root.is_none() {
            return false;
        }
        let changed = self.workspace_tree.refresh_if_changed();
        if changed {
            self.sync_watcher_visible_dirs();
            if self
                .selected_tree_dir
                .as_ref()
                .is_some_and(|dir| !dir.is_dir())
            {
                self.selected_tree_dir = self.workspace_tree.root.clone();
            }
            if self.hovered_tree_path.as_ref().is_some_and(|p| {
                !self.workspace_tree.visible_nodes.iter().any(|n| &n.path == p)
            }) {
                self.hovered_tree_path = None;
            }
            if let Some(edit) = self.sidebar_inline_edit.as_ref() {
                let stale_msg = match edit {
                    SidebarInlineEdit::CreateFile { parent_dir }
                    | SidebarInlineEdit::CreateFolder { parent_dir }
                        if !parent_dir.is_dir() =>
                    {
                        Some("目标文件夹已不存在")
                    }
                    SidebarInlineEdit::Rename { target, .. } if !target.exists() => {
                        Some("目标项目已不存在")
                    }
                    _ => None,
                };
                if let Some(msg) = stale_msg {
                    self.sidebar_inline_edit = None;
                    self.sidebar_inline_bounds.set(None);
                    self.notify_toast(msg, cx);
                }
            }
            cx.notify();
        }
        changed
    }

    fn background_tick(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = &self.toast {
            if t.created_at.elapsed() >= t.duration {
                self.toast = None;
                cx.notify();
            }
        }

        // 先同步磁盘删改状态，避免 auto_save 误将外部刚删除的文件重新写回磁盘。
        self.sync_external_changes(cx);

        // 关闭确认弹窗显示期间暂停自动保存，避免弹窗内容与实际状态不一致。
        if self.config.auto_save && self.pending_close.is_none() {
            let mut saved_any = false;
            for tab in &self.tabs {
                tab.update(cx, |ed, _| {
                    if ed.doc.dirty
                        && !ed.doc.disk_missing
                        && ed.doc.path.is_some()
                        && ed.doc.save().is_ok()
                    {
                        saved_any = true;
                    }
                });
            }
            if saved_any {
                // 自动保存后需要重绘，标签页上的未保存圆点才会消失。
                cx.notify();
            }
        }

        // 轻量兜底巡检：仅核对当前展开的可见目录，覆盖网络盘、云盘与软链接等无事件场景。
        let reconcile_interval = match self.watcher.as_ref().map(|w| w.mode()) {
            Some(WatchMode::FullRecursive) => Duration::from_secs(4),
            _ => Duration::from_millis(1200),
        };
        if self.workspace_tree.root.is_some()
            && self.last_tree_reconcile_at.elapsed() >= reconcile_interval
        {
            self.refresh_workspace_from_fs(cx);
        }
    }

    /// 轮询已打开文件的磁盘版本，发现外部改写、删除或恢复后同步状态。
    /// 打开与每次保存都会记下版本，因此自动保存不会被误判成外部修改。
    pub(crate) fn sync_external_changes(&mut self, cx: &mut Context<Self>) {
        if self.tabs.is_empty() || self.pending_close.is_some() {
            return;
        }
        let mut reloaded: Vec<String> = Vec::new();
        let mut conflicts: Vec<String> = Vec::new();
        let mut missing: Vec<String> = Vec::new();
        let mut restored: Vec<String> = Vec::new();
        for tab in &self.tabs {
            tab.update(cx, |ed, cx| match ed.reload_from_disk(cx) {
                ReloadOutcome::Reloaded => reloaded.push(ed.doc.title()),
                ReloadOutcome::Conflict => conflicts.push(ed.doc.title()),
                ReloadOutcome::Missing => missing.push(ed.doc.title()),
                ReloadOutcome::Restored => restored.push(ed.doc.title()),
                ReloadOutcome::NoFile | ReloadOutcome::Unchanged => {}
            });
        }
        if !reloaded.is_empty() && self.show_find_bar {
            self.refresh_find(cx);
        }
        if !missing.is_empty() {
            self.notify_error_toast(
                format!(
                    "「{}」已在磁盘上被删除或移走，已保留当前内容并标为未保存",
                    missing.join("、")
                ),
                cx,
            );
        } else if !conflicts.is_empty() {
            self.notify_error_toast(
                format!(
                    "「{}」已被外部修改，但有未保存的编辑，已保留本地版本",
                    conflicts.join("、")
                ),
                cx,
            );
        } else if !reloaded.is_empty() {
            self.notify_toast(format!("已同步「{}」的磁盘内容", reloaded.join("、")), cx);
        } else if !restored.is_empty() {
            self.notify_toast(format!("「{}」已在磁盘恢复", restored.join("、")), cx);
        }
        if !missing.is_empty()
            || !conflicts.is_empty()
            || !reloaded.is_empty()
            || !restored.is_empty()
        {
            cx.notify();
        }
    }
```

并在 `set_workspace_root`（约第 869 行）中使用规范化后的根目录并调用 `attach_workspace_watcher`：

```rust
    pub fn set_workspace_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.workspace_tree.set_root(root);
        let Some(norm_root) = self.workspace_tree.root.clone() else {
            return;
        };
        self.selected_tree_dir = Some(norm_root.clone());
        self.attach_workspace_watcher(&norm_root, cx);
        self.config.record_recent_folder(&norm_root);
        self.set_sidebar_open(true);
        self.config.sidebar_tab = SidebarTab::Files;
        let _ = self.config.save();
        cx.notify();
    }
```

同时在 `app_state.rs` 里所有内部操作导致 `expanded_dirs` 变化的位置（`move_workspace_entry`、`start_create_doc_in_dir`、`start_create_folder_in_dir`、`commit_sidebar_inline_edit_with_window`、`confirm_delete_entry`、`on_rename_active_doc`）在 `self.workspace_tree.refresh()` 之后追加 `self.sync_watcher_visible_dirs();`。

- [ ] **Step 4: 更新 `crates/zeroview-app/src/sidebar.rs` 与 `crates/zeroview-app/src/panels.rs`**

1. 在 `crates/zeroview-app/src/sidebar.rs`（约第 542-545 行）：

```rust
                            if is_dir {
                                this.toggle_workspace_dir(&path_click, cx);
                            } else {
```

2. 在 `crates/zeroview-app/src/panels.rs` 两处手动刷新（第 1915-1918 行与第 2276-2279 行）：

```rust
                    |this, _, cx| {
                        this.workspace_tree.refresh();
                        this.sync_watcher_visible_dirs();
                        this.sync_external_changes(cx);
                        this.notify_toast("已刷新目录树", cx);
                    },
```

```rust
                |this, _, cx| {
                    this.workspace_tree.refresh();
                    this.sync_watcher_visible_dirs();
                    this.sync_external_changes(cx);
                    cx.notify();
                },
```

3. 在 `crates/zeroview-app/src/panels.rs` `render_tabbar`（第 249-257 行、292-300 行与 381-390 行）读取 `disk_missing` 并渲染警示圆点与 tooltip：

```rust
        let tabs_meta: Vec<(usize, String, bool, bool, Option<std::path::PathBuf>)> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(ix, ed_handle)| {
                let ed = ed_handle.read(cx);
                (
                    ix,
                    ed.doc.title(),
                    ed.doc.dirty,
                    ed.doc.disk_missing,
                    ed.doc.path.clone(),
                )
            })
            .collect();
```

```rust
                    .children(tabs_meta.into_iter().map(|(ix, title, dirty, disk_missing, path)| {
                        let is_active = ix == self.active_tab;
                        // 悬停显示完整磁盘路径，若外部已删除或移动则追加警示说明。
                        let path_tip = path
                            .as_ref()
                            .map(|p| {
                                if disk_missing {
                                    format!("{}（磁盘文件已删除或移动）", p.display())
                                } else {
                                    p.display().to_string()
                                }
                            })
                            .unwrap_or_else(|| "尚未保存到磁盘".to_string());
```

```rust
                                    .when(dirty, |d| {
                                        d.child(
                                            div()
                                                .w(px(6.0))
                                                .h(px(6.0))
                                                .rounded_full()
                                                .bg(if disk_missing {
                                                    c.danger.gpui()
                                                } else {
                                                    c.accent.gpui()
                                                })
                                                .group_hover("tab-indicator", |s| s.opacity(0.0)),
                                        )
```

- [ ] **Step 5: 编译检查并运行全工作区测试**

Run: `cargo check --workspace && cargo test --workspace`
Expected: `cargo check --workspace` 无错误通过；`cargo test --workspace` 所有测试通过（0 failed）

- [ ] **Step 6: 提交 Task 4**

```bash
git add crates/zeroview-app/src/editor_view.rs crates/zeroview-app/src/app_state.rs crates/zeroview-app/src/sidebar.rs crates/zeroview-app/src/panels.rs
git commit -m "feat(app): 实现工作区三通道自动刷新调度与外部删改标签页提示"
```

---

## Plan Self-Review

1. **Spec 覆盖度核对**：
   - `WorkspaceWatcher` 异步唤醒、事件归类（含 `Rescan`/`Other`/`Any`）、相对路径过滤、三级降级与软链接同步 → Task 3。
   - `WorkspaceTree` 根目录规范化、`refresh_if_changed` 结构去重、缺失展开目录 1.5s 宽限清理、`visible_watch_dirs` → Task 2。
   - `Document` 外部删除与恢复状态机（`disk_missing`、`local_dirty`、`ReloadOutcome::{Missing, Restored}`） → Task 1。
   - 三通道协同调度（150ms/400ms 防抖事件流、窗口激活核对、4s/1.2s 可见目录巡检）、树交互状态清理、`auto_save` 防幽灵写回、Toast 与标签栏视觉反馈 → Task 4。
2. **占位符扫描**：全计划无 `TBD`、`TODO` 或笼统省略描述，每个代码改动与测试均给出完整代码与命令。
3. **类型与签名一致性**：`WatchMode`、`WatchSignal`、`WorkspaceWatcher::watch`/`mode`/`receiver`/`sync_visible_dirs`、`WorkspaceTree::refresh_if_changed`/`visible_watch_dirs`、`ReloadOutcome::{Missing, Restored}`、`Document::disk_missing` 在各任务 `Interfaces` 与代码中完全一致。
