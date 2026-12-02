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
    /// 异步/同步双用事件接收端，供事件防抖任务与巡检读取。
    pub events: Receiver<WatchSignal>,
}

impl WorkspaceWatcher {
    /// 为指定工作区目录创建监听器；按完整递归、仅可见目录降级、纯轮询兜底三级顺序初始化。
    pub fn watch(dir: &Path) -> Self {
        let root = normalize_workspace_root(dir.to_path_buf());
        let canonical_root = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        let (tx, rx) = channel::unbounded();
        let extra_roots: Arc<Mutex<Vec<(PathBuf, PathBuf)>>> = Arc::new(Mutex::new(Vec::new()));

        if !root.is_dir() {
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

        let mut watcher = match create_recommended_watcher(
            root.clone(),
            canonical_root.clone(),
            extra_roots.clone(),
            tx.clone(),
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
        let (mode, watcher) = if watcher.watch(&root, RecursiveMode::Recursive).is_ok() {
            (WatchMode::FullRecursive, Some(watcher))
        } else {
            // `notify`（尤其是 Linux `inotify`）在 `RecursiveMode::Recursive` 中途因 watch 上限或子目录权限报错失败时，
            // 不会回滚此前已成功注册的部分子目录监听；因此必须先 `drop(watcher)` 关闭旧实例并释放残留 OS 句柄，
            // 再新建干净的 `RecommendedWatcher` 执行根目录非递归降级监听。
            drop(watcher);
            if let Ok(mut fallback_watcher) = create_recommended_watcher(
                root.clone(),
                canonical_root.clone(),
                extra_roots.clone(),
                tx,
            ) && fallback_watcher
                .watch(&root, RecursiveMode::NonRecursive)
                .is_ok()
            {
                watched_extra_dirs.insert(root.clone());
                (WatchMode::DegradedVisibleOnly, Some(fallback_watcher))
            } else {
                (WatchMode::PollingOnly, None)
            }
        };

        Self {
            root,
            canonical_root,
            mode,
            watcher,
            watched_extra_dirs,
            extra_roots,
            events: rx,
        }
    }

    /// 返回当前实际生效的监听降级模式。
    pub fn mode(&self) -> WatchMode {
        self.mode
    }

    /// 克隆事件接收端，便于在异步任务中挂起等待信号。
    pub fn receiver(&self) -> Receiver<WatchSignal> {
        self.events.clone()
    }

    /// 同步当前界面中真正展开的可见目录：
    /// - `FullRecursive` 下补充监听指向工作区外部的软链接目录；
    /// - `DegradedVisibleOnly` 下为每个可见展开目录维护非递归监听。
    pub fn sync_visible_dirs(&mut self, visible_dirs: &[PathBuf]) {
        if self.mode == WatchMode::PollingOnly {
            return;
        }
        let Some(watcher) = self.watcher.as_mut() else {
            return;
        };

        let (desired, next_extra_roots) =
            plan_visible_watches(self.mode, &self.root, &self.canonical_root, visible_dirs);

        // 即使锁曾中毒也恢复内部状态，避免后续目录同步停止更新附加根目录映射。
        {
            let mut guard = self.extra_roots.lock().unwrap_or_else(|e| e.into_inner());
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
            if !self.watched_extra_dirs.contains(&path)
                && watcher.watch(&path, RecursiveMode::NonRecursive).is_ok()
            {
                self.watched_extra_dirs.insert(path);
            }
        }
    }
}

/// 根据监听模式与当前可见目录列表，规划需要额外维护的监听目录集合及路径映射。
/// 返回 `(desired_watch_dirs, next_extra_roots)`，纯函数以便单元测试。
pub fn plan_visible_watches(
    mode: WatchMode,
    root: &Path,
    canonical_root: &Path,
    visible_dirs: &[PathBuf],
) -> (HashSet<PathBuf>, Vec<(PathBuf, PathBuf)>) {
    let mut desired: HashSet<PathBuf> = HashSet::new();
    let mut next_extra_roots: Vec<(PathBuf, PathBuf)> = Vec::new();

    match mode {
        WatchMode::PollingOnly => {}
        WatchMode::FullRecursive => {
            for dir in visible_dirs {
                if let Ok(canon) = fs::canonicalize(dir)
                    && canon.is_dir()
                    && !canon.starts_with(canonical_root)
                {
                    desired.insert(canon.clone());
                    next_extra_roots.push((dir.clone(), canon));
                }
            }
        }
        WatchMode::DegradedVisibleOnly => {
            // 降级模式下始终保留对工作区根目录本身的非递归监听（只要其仍在磁盘存在）。
            if root.is_dir() {
                desired.insert(root.to_path_buf());
            }
            for dir in visible_dirs {
                if dir.is_dir() {
                    desired.insert(dir.clone());
                    if let Ok(canon) = fs::canonicalize(dir)
                        && canon != *dir
                    {
                        next_extra_roots.push((dir.clone(), canon));
                    }
                }
            }
        }
    }

    (desired, next_extra_roots)
}

/// 构造底层 `notify` 监听器并在回调线程完成事件过滤与信号投递。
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
    if event.need_rescan() {
        return vec![WatchSignal::Rescan];
    }
    match event.kind {
        EventKind::Other | EventKind::Any => vec![WatchSignal::Rescan],
        EventKind::Create(_)
        | EventKind::Remove(_)
        | EventKind::Modify(ModifyKind::Name(_))
        | EventKind::Modify(ModifyKind::Metadata(_))
        | EventKind::Modify(ModifyKind::Other) => {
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
            .is_some_and(|n| should_ignore_entry(&n.to_string_lossy())),
    }
}
