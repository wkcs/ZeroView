use crate::file_tree::{is_remote_filesystem, normalize_workspace_root, should_ignore_entry};
use notify::event::ModifyKind;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use smol::channel::{self, Receiver, Sender};
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

/// 监听器的工作模式：仅按需监听可见已展开目录，或在网络盘/受限环境下纯轮询兜底。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchMode {
    /// 仅对当前展开且可见的目录（及当前激活文档所在目录）注册非递归 OS 监听，绝不递归扫描整棵目录树。
    VisibleDirsOnly,
    /// 远程挂载盘（Samba/NFS/UNC）或原生监听不可用时禁用 OS 监听，交由上层自适应异步巡检兜底。
    PollingOnly,
}

/// 归类后的文件系统变更信号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchSignal {
    /// 文件或目录增删、改名，需要核对可见目录树。
    TreeChanged,
    /// 仅文件正文内容变更，用于低延迟同步当前激活文档。
    ContentChanged(PathBuf),
    /// 底层发生事件溢出或模糊通知，需要重检。
    Rescan,
}

/// 工作区文件系统监听器：封装原生 `notify` 非递归监听、路径过滤与按需目录同步。
pub struct WorkspaceWatcher {
    root: PathBuf,
    canonical_root: PathBuf,
    mode: WatchMode,
    watcher: Option<RecommendedWatcher>,
    watched_dirs: HashSet<PathBuf>,
    last_requested_dirs: Vec<PathBuf>,
    extra_roots: Arc<Mutex<Vec<(PathBuf, PathBuf)>>>,
    /// 异步/同步双用事件接收端，供事件防抖任务与巡检读取。
    pub events: Receiver<WatchSignal>,
}

impl WorkspaceWatcher {
    /// 为指定工作区目录创建按需非递归监听器；自动探测远程文件系统并降级为纯轮询。
    pub fn watch(dir: &Path) -> Self {
        let is_remote = is_remote_filesystem(dir);
        Self::watch_with_remote_flag(dir, is_remote)
    }

    /// 为指定工作区目录创建监听器（由调用方显式传入是否远程盘，避免重复系统探测）。
    pub fn watch_with_remote_flag(dir: &Path, is_remote: bool) -> Self {
        let root = normalize_workspace_root(dir.to_path_buf());
        let (tx, rx) = channel::unbounded();
        let extra_roots: Arc<Mutex<Vec<(PathBuf, PathBuf)>>> = Arc::new(Mutex::new(Vec::new()));

        if is_remote {
            return Self {
                root: root.clone(),
                canonical_root: root,
                mode: WatchMode::PollingOnly,
                watcher: None,
                watched_dirs: HashSet::new(),
                last_requested_dirs: Vec::new(),
                extra_roots,
                events: rx,
            };
        }

        let canonical_root = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        if !root.is_dir() {
            return Self {
                root,
                canonical_root,
                mode: WatchMode::PollingOnly,
                watcher: None,
                watched_dirs: HashSet::new(),
                last_requested_dirs: Vec::new(),
                extra_roots,
                events: rx,
            };
        }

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
                    watched_dirs: HashSet::new(),
                    last_requested_dirs: Vec::new(),
                    extra_roots,
                    events: rx,
                };
            }
        };

        let mut watched_dirs = HashSet::new();
        let (mode, watcher) = if watcher.watch(&root, RecursiveMode::NonRecursive).is_ok() {
            watched_dirs.insert(root.clone());
            (WatchMode::VisibleDirsOnly, Some(watcher))
        } else {
            (WatchMode::PollingOnly, None)
        };

        Self {
            root,
            canonical_root,
            mode,
            watcher,
            watched_dirs,
            last_requested_dirs: Vec::new(),
            extra_roots,
            events: rx,
        }
    }

    /// 在未打开工作区文件夹时，仅为单个本地激活文档所在目录创建非递归监听器；
    /// 若文档位于远程盘则自动降级为 `PollingOnly`。
    pub fn watch_standalone_doc_dir(dir: &Path) -> Self {
        Self::watch(dir)
    }

    /// 返回当前实际生效的监听模式。
    pub fn mode(&self) -> WatchMode {
        self.mode
    }

    /// 克隆事件接收端，便于在异步任务中挂起等待信号。
    pub fn receiver(&self) -> Receiver<WatchSignal> {
        self.events.clone()
    }

    /// 按需同步当前需要监听的目录集合（已展开可见目录 + 当前激活文档目录）：
    /// 仅注册 `RecursiveMode::NonRecursive`，对未展开目录保持零监听、零系统句柄占用。
    pub fn sync_watched_dirs(&mut self, dirs: &[PathBuf]) {
        if self.mode == WatchMode::PollingOnly {
            return;
        }
        if self.last_requested_dirs == dirs {
            return;
        }
        let Some(watcher) = self.watcher.as_mut() else {
            return;
        };

        let (desired, next_extra_roots) =
            plan_visible_watches(self.mode, &self.root, &self.canonical_root, dirs);

        {
            let mut guard = self.extra_roots.lock().unwrap_or_else(|e| e.into_inner());
            *guard = next_extra_roots;
        }

        let to_remove: Vec<PathBuf> = self.watched_dirs.difference(&desired).cloned().collect();
        for path in to_remove {
            let _ = watcher.unwatch(&path);
            self.watched_dirs.remove(&path);
        }

        for path in desired {
            if !self.watched_dirs.contains(&path)
                && watcher.watch(&path, RecursiveMode::NonRecursive).is_ok()
            {
                self.watched_dirs.insert(path);
            }
        }
        self.last_requested_dirs = dirs.to_vec();
    }

    /// 兼容旧接口：同步可见展开目录列表。
    pub fn sync_visible_dirs(&mut self, visible_dirs: &[PathBuf]) {
        self.sync_watched_dirs(visible_dirs);
    }
}

/// 根据监听模式与当前可见/激活目录列表，规划需要非递归监听的目录集合及路径映射。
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
        WatchMode::VisibleDirsOnly => {
            // 非递归模式下只保留明确传入的可见展开目录（以及仍存在的根目录）。
            if root.is_dir() {
                desired.insert(root.to_path_buf());
            }
            for dir in visible_dirs {
                if dir.is_dir() {
                    desired.insert(dir.clone());
                    if let Ok(canon) = fs::canonicalize(dir)
                        && (canon != *dir || !canon.starts_with(canonical_root))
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
/// 忽略纯元数据刷新（`ModifyKind::Metadata`），防止网络盘或索引服务触发无意义的目录树全量刷新。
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
        EventKind::Modify(ModifyKind::Metadata(_)) | EventKind::Access(_) => Vec::new(),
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
