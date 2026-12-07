use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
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

/// 后台扫描工作区可见目录树后产出的纯内存快照，供 UI 主线程无阻塞应用。
#[derive(Debug, Clone)]
pub struct WorkspaceScanSnapshot {
    pub root: PathBuf,
    pub visible_nodes: Vec<FileTreeNode>,
    pub expired_expanded_dirs: Vec<PathBuf>,
    pub next_missing_expanded_since: HashMap<PathBuf, Instant>,
    pub elapsed: Duration,
}

#[derive(Debug, Clone, Default)]
pub struct WorkspaceTree {
    pub root: Option<PathBuf>,
    pub expanded_dirs: HashSet<PathBuf>,
    pub visible_nodes: Vec<FileTreeNode>,
    /// 记录已展开目录首次从磁盘消失的时间，避免瞬时原子替换误折叠。
    pub missing_expanded_since: HashMap<PathBuf, Instant>,
}

/// 判断原始路径字符串是否为 Windows UNC 网络路径（如 `\\server\share` 或 `\\?\UNC\server\share`）。
pub fn is_unc_path_str(raw: &str) -> bool {
    if raw.starts_with(r"\\?\UNC\") || raw.starts_with(r"\\?\unc\") {
        return true;
    }
    if raw.starts_with(r"\\") && !raw.starts_with(r"\\?\") {
        return true;
    }
    false
}

/// 探测给定路径是否位于远程/网络文件系统（如 SMB / CIFS / NFS / WebDAV / FUSE 等）。
/// 该函数会进行轻量的系统调用，应在后台线程或初始化路径时调用，避免在每帧渲染中调用。
pub fn is_remote_filesystem(path: &Path) -> bool {
    if is_unc_path_str(&path.to_string_lossy()) {
        return true;
    }

    #[cfg(target_os = "macos")]
    {
        use std::ffi::{CStr, CString};
        use std::os::unix::ffi::OsStrExt;

        let mut probe = Some(path);
        while let Some(cur) = probe {
            if let Ok(c_path) = CString::new(cur.as_os_str().as_bytes()) {
                let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
                if unsafe { libc::statfs(c_path.as_ptr(), &mut stat) } == 0 {
                    let is_local = (stat.f_flags & (libc::MNT_LOCAL as u32)) != 0;
                    let fs_type = unsafe { CStr::from_ptr(stat.f_fstypename.as_ptr()) }
                        .to_string_lossy()
                        .to_ascii_lowercase();
                    if !is_local
                        || matches!(
                            fs_type.as_str(),
                            "smbfs"
                                | "cifs"
                                | "nfs"
                                | "afpfs"
                                | "webdav"
                                | "osxfuse"
                                | "macfuse"
                                | "fuse"
                        )
                    {
                        return true;
                    }
                    return false;
                }
            }
            probe = cur.parent();
        }
        false
    }

    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        // Linux statfs::f_type 常见网络盘/用户态文件系统魔数
        const SMB_SUPER_MAGIC: u64 = 0x517B;
        const CIFS_MAGIC_NUMBER: u64 = 0xFF53_4D42;
        const SMB2_MAGIC_NUMBER: u64 = 0xFE53_4D42;
        const NFS_SUPER_MAGIC: u64 = 0x6969;
        const FUSE_SUPER_MAGIC: u64 = 0x6573_5546;
        const V9FS_MAGIC: u64 = 0x0102_1997;

        let mut probe = Some(path);
        while let Some(cur) = probe {
            if let Ok(c_path) = CString::new(cur.as_os_str().as_bytes()) {
                let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
                if unsafe { libc::statfs(c_path.as_ptr(), &mut stat) } == 0 {
                    let f_type = stat.f_type as u64;
                    return matches!(
                        f_type,
                        SMB_SUPER_MAGIC
                            | CIFS_MAGIC_NUMBER
                            | SMB2_MAGIC_NUMBER
                            | NFS_SUPER_MAGIC
                            | FUSE_SUPER_MAGIC
                            | V9FS_MAGIC
                    );
                }
            }
            probe = cur.parent();
        }
        false
    }

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        const DRIVE_REMOTE: u32 = 4;
        unsafe extern "system" {
            fn GetDriveTypeW(lpRootPathName: *const u16) -> u32;
        }

        if let Some(Component::Prefix(prefix)) = path.components().next() {
            match prefix.kind() {
                std::path::Prefix::UNC(_, _) | std::path::Prefix::VerbatimUNC(_, _) => {
                    return true;
                }
                std::path::Prefix::Disk(drive) | std::path::Prefix::VerbatimDisk(drive) => {
                    let root_str = format!("{}:\\", drive as char);
                    let wide: Vec<u16> = std::ffi::OsStr::new(&root_str)
                        .encode_wide()
                        .chain(std::iter::once(0))
                        .collect();
                    let drive_type = unsafe { GetDriveTypeW(wide.as_ptr()) };
                    return drive_type == DRIVE_REMOTE;
                }
                _ => {}
            }
        }
        false
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = path;
        false
    }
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
    if out.as_os_str().is_empty() { abs } else { out }
}

impl WorkspaceTree {
    /// 仅设置工作区根目录并重置内存状态，不触发同步磁盘扫描（供异步加载路径使用）。
    pub fn set_root_pending(&mut self, root: PathBuf) {
        let root = normalize_workspace_root(root);
        self.expanded_dirs.clear();
        self.missing_expanded_since.clear();
        self.visible_nodes.clear();
        self.expanded_dirs.insert(root.clone());
        self.root = Some(root);
    }

    pub fn set_root(&mut self, root: PathBuf) {
        self.set_root_pending(root);
        self.refresh();
    }

    /// 乐观切换目录展开状态（纯内存操作，零磁盘 I/O）：
    /// - 折叠时直接从 `visible_nodes` 中摘除子节点，返回 `false`（无需扫盘）；
    /// - 展开时记录到 `expanded_dirs` 并标记 `expanded = true`，返回 `true`（需要后台扫盘）。
    pub fn toggle_dir_optimistic(&mut self, dir: &Path) -> bool {
        if self.expanded_dirs.contains(dir) {
            self.expanded_dirs.remove(dir);
            self.missing_expanded_since.remove(dir);
            if let Some(pos) = self
                .visible_nodes
                .iter()
                .position(|n| n.is_dir && n.path == dir)
            {
                let base_depth = self.visible_nodes[pos].depth;
                self.visible_nodes[pos].expanded = false;
                let mut remove_end = pos + 1;
                while remove_end < self.visible_nodes.len()
                    && self.visible_nodes[remove_end].depth > base_depth
                {
                    remove_end += 1;
                }
                if remove_end > pos + 1 {
                    self.visible_nodes.drain((pos + 1)..remove_end);
                }
            }
            false
        } else {
            self.expanded_dirs.insert(dir.to_path_buf());
            self.missing_expanded_since.remove(dir);
            if let Some(node) = self
                .visible_nodes
                .iter_mut()
                .find(|n| n.is_dir && n.path == dir)
            {
                node.expanded = true;
            }
            true
        }
    }

    pub fn toggle_dir(&mut self, dir: &Path) {
        let _ = self.toggle_dir_optimistic(dir);
        self.refresh();
    }

    pub fn refresh(&mut self) {
        let _ = self.refresh_with_grace(Instant::now(), EXPANDED_MISSING_GRACE);
    }

    /// 重新扫描可见目录树；仅当展示节点集合确实发生变化时更新并返回 `true`。
    pub fn refresh_if_changed(&mut self) -> bool {
        self.refresh_with_grace(Instant::now(), EXPANDED_MISSING_GRACE)
    }

    /// 应用后台线程产出的可见目录树快照；仅当可见节点列表发生变化时返回 `true`。
    pub fn apply_scan_snapshot(&mut self, snapshot: WorkspaceScanSnapshot) -> bool {
        if self.root.as_ref() != Some(&snapshot.root) {
            return false;
        }
        for dir in &snapshot.expired_expanded_dirs {
            self.expanded_dirs.remove(dir);
        }
        self.missing_expanded_since = snapshot.next_missing_expanded_since;
        self.missing_expanded_since
            .retain(|dir, _| self.expanded_dirs.contains(dir));

        if snapshot.visible_nodes == self.visible_nodes {
            return false;
        }
        self.visible_nodes = snapshot.visible_nodes;
        true
    }

    /// 带缺失宽限期的目录树增量比对刷新：持续消失超过 `missing_grace` 的展开目录会被清理。
    pub fn refresh_with_grace(&mut self, now: Instant, missing_grace: Duration) -> bool {
        let Some(root) = self.root.clone() else {
            let had_nodes = !self.visible_nodes.is_empty();
            self.visible_nodes.clear();
            self.missing_expanded_since.clear();
            return had_nodes;
        };

        let snapshot = scan_visible_tree(
            &root,
            &self.expanded_dirs,
            &self.missing_expanded_since,
            now,
            missing_grace,
            false,
        );
        self.apply_scan_snapshot(snapshot)
    }

    /// 返回当前实际可见并处于展开状态的目录列表（根目录 + 可达展开子目录），纯内存无 I/O。
    pub fn visible_watch_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Some(root) = self.root.as_ref() {
            dirs.push(root.clone());
        }
        for node in &self.visible_nodes {
            if node.is_dir && node.expanded {
                dirs.push(node.path.clone());
            }
        }
        dirs
    }

    /// 纯内存判断路径是否为当前树中已知的目录（含根目录）。
    pub fn is_known_dir(&self, path: &Path) -> bool {
        if self.root.as_deref() == Some(path) {
            return true;
        }
        self.visible_nodes
            .iter()
            .any(|node| node.is_dir && node.path == path)
    }

    /// 纯内存判断路径是否仍存在于当前可见目录树中（含根目录）。
    pub fn contains_visible_path(&self, path: &Path) -> bool {
        if self.root.as_deref() == Some(path) {
            return true;
        }
        self.visible_nodes.iter().any(|node| node.path == path)
    }

    /// 纯内存返回当前已加载可见节点中的 Markdown 文件列表（供 Quick Open 瞬时首屏）。
    pub fn cached_markdown_files(&self) -> Vec<PathBuf> {
        self.visible_nodes
            .iter()
            .filter(|node| !node.is_dir)
            .map(|node| node.path.clone())
            .collect()
    }
}

/// 后台可安全调用的纯可见目录树扫描函数：
/// - 仅扫描 `root` 及其可达的已展开目录，未展开目录绝不 `read_dir`；
/// - 优先使用 `DirEntry::file_type()`，避免在 Samba 等网络盘上产生 N+1 `stat` RPC；
/// - 非 Windows 或远程盘跳过 `entry.metadata()` 云盘离线检查。
pub fn scan_visible_tree(
    root: &Path,
    expanded_dirs: &HashSet<PathBuf>,
    prev_missing: &HashMap<PathBuf, Instant>,
    now: Instant,
    missing_grace: Duration,
    is_remote: bool,
) -> WorkspaceScanSnapshot {
    let started = Instant::now();
    let mut visible_nodes = Vec::new();
    let mut scanned_dirs = HashSet::new();
    let mut seen_subdirs = HashSet::new();

    collect_dir_nodes(
        root,
        0,
        expanded_dirs,
        is_remote,
        &mut visible_nodes,
        &mut scanned_dirs,
        &mut seen_subdirs,
    );

    let mut expired_expanded_dirs = Vec::new();
    let mut next_missing_expanded_since = HashMap::new();

    for dir in expanded_dirs {
        if dir == root {
            continue;
        }
        if seen_subdirs.contains(dir) {
            continue;
        }
        // 仅当从 `root` 到该目录的所有祖先都处于展开态且其中有祖先刚被扫盘验证时，
        // 才说明该目录是在展开状态下从磁盘消失（而非被用户折叠隐藏），避免误删也避免多余 stat。
        let reachable_via_expanded = has_expanded_chain_to_root(dir, root, expanded_dirs);
        let parent_was_scanned = dir
            .parent()
            .is_some_and(|parent| scanned_dirs.contains(parent));
        if parent_was_scanned || (reachable_via_expanded && !scanned_dirs.is_empty()) {
            let first_seen = prev_missing.get(dir).copied().unwrap_or(now);
            if now.saturating_duration_since(first_seen) >= missing_grace {
                expired_expanded_dirs.push(dir.clone());
            } else {
                next_missing_expanded_since.insert(dir.clone(), first_seen);
            }
        } else if let Some(&prev) = prev_missing.get(dir) {
            next_missing_expanded_since.insert(dir.clone(), prev);
        }
    }

    WorkspaceScanSnapshot {
        root: root.to_path_buf(),
        visible_nodes,
        expired_expanded_dirs,
        next_missing_expanded_since,
        elapsed: started.elapsed(),
    }
}

fn has_expanded_chain_to_root(dir: &Path, root: &Path, expanded_dirs: &HashSet<PathBuf>) -> bool {
    let mut cur = dir.parent();
    while let Some(parent) = cur {
        if parent == root {
            return true;
        }
        if !expanded_dirs.contains(parent) {
            return false;
        }
        cur = parent.parent();
    }
    false
}

fn collect_dir_nodes(
    dir: &Path,
    depth: usize,
    expanded_dirs: &HashSet<PathBuf>,
    is_remote: bool,
    out: &mut Vec<FileTreeNode>,
    scanned_dirs: &mut HashSet<PathBuf>,
    seen_subdirs: &mut HashSet<PathBuf>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    scanned_dirs.insert(dir.to_path_buf());

    let mut dirs = Vec::new();
    let mut files = Vec::new();

    for entry in entries.flatten() {
        let name_os = entry.file_name();
        let name = name_os.to_string_lossy().to_string();
        if should_ignore_entry(&name) {
            continue;
        }
        let path = entry.path();

        // 优先使用 readdir 自带的 d_type，避免对每个文件发一次网络 stat；仅软链接才探测目标。
        let is_dir = match entry.file_type() {
            Ok(ft) if ft.is_dir() => true,
            Ok(ft) if ft.is_file() => false,
            Ok(ft) if ft.is_symlink() => fs::metadata(&path).is_ok_and(|m| m.is_dir()),
            _ => path.is_dir(),
        };

        if is_dir {
            seen_subdirs.insert(path.clone());
            dirs.push((name, path));
        } else if is_markdown_file(&path) {
            let cloud_offline = if cfg!(windows) && !is_remote {
                entry
                    .metadata()
                    .map(|m| metadata_is_cloud_offline(&m))
                    .unwrap_or(false)
            } else {
                false
            };
            files.push((name, path, cloud_offline));
        }
    }

    dirs.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    files.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));

    for (name, path) in dirs {
        let expanded = expanded_dirs.contains(&path);
        out.push(FileTreeNode {
            name,
            path: path.clone(),
            is_dir: true,
            depth,
            expanded,
            is_cloud_offline: false,
        });
        if expanded {
            collect_dir_nodes(
                &path,
                depth + 1,
                expanded_dirs,
                is_remote,
                out,
                scanned_dirs,
                seen_subdirs,
            );
        }
    }

    for (name, path, is_cloud_offline) in files {
        out.push(FileTreeNode {
            name,
            path,
            is_dir: false,
            depth,
            expanded: false,
            is_cloud_offline,
        });
    }
}

#[cfg(windows)]
pub fn is_cloud_offline_attributes(file_attributes: u32) -> bool {
    const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
    const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
    (file_attributes & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)) != 0
}

fn metadata_is_cloud_offline(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        is_cloud_offline_attributes(meta.file_attributes())
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

/// Checks via local filesystem metadata whether `path` is a dehydrated cloud placeholder
/// without triggering on-demand download.
pub fn is_cloud_placeholder(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| metadata_is_cloud_offline(&m))
        .unwrap_or(false)
}

pub fn is_markdown_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "md" | "markdown" | "mdown" | "mkd" | "txt"
    )
}

pub fn should_ignore_entry(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name,
            "target" | "node_modules" | "__pycache__" | "dist" | "build"
        )
}

pub fn search_markdown_files(root: &Path, query: &str, max_results: usize) -> Vec<PathBuf> {
    let mut results = Vec::new();
    let needle = query.trim().to_ascii_lowercase();
    walk_search(
        root,
        &needle,
        max_results,
        usize::MAX,
        0,
        None,
        &mut results,
    );
    results
}

/// 在后台线程中按最大数量与最大目录深度收集工作区 Markdown 文件（供 Quick Open 内存索引）。
/// 使用 `DirEntry::file_type()` 避免对网络盘产生 N+1 `stat` 开销。
pub fn collect_markdown_files_bounded(
    root: &Path,
    max_results: usize,
    max_depth: usize,
) -> Vec<PathBuf> {
    let mut results = Vec::new();
    walk_search(root, "", max_results, max_depth, 0, None, &mut results);
    results
}

/// 支持协作式取消令牌的有界目录遍历：当用户关闭 Quick Open 或切换工作区时立即中止扫描，
/// 避免继续占用 Samba/NAS 带宽与后台 I/O 线程。
pub fn collect_markdown_files_cancellable(
    root: &Path,
    max_results: usize,
    max_depth: usize,
    cancelled: &AtomicBool,
) -> Vec<PathBuf> {
    let mut results = Vec::new();
    walk_search(
        root,
        "",
        max_results,
        max_depth,
        0,
        Some(cancelled),
        &mut results,
    );
    results
}

fn walk_search(
    dir: &Path,
    needle: &str,
    max_results: usize,
    max_depth: usize,
    depth: usize,
    cancelled: Option<&AtomicBool>,
    out: &mut Vec<PathBuf>,
) {
    if out.len() >= max_results
        || depth > max_depth
        || cancelled.is_some_and(|c| c.load(Ordering::Relaxed))
    {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        if out.len() >= max_results || cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if should_ignore_entry(&name) {
            continue;
        }
        let is_dir = match entry.file_type() {
            Ok(ft) if ft.is_dir() => true,
            Ok(ft) if ft.is_file() => false,
            Ok(ft) if ft.is_symlink() => fs::metadata(&path).is_ok_and(|m| m.is_dir()),
            _ => path.is_dir(),
        };
        if is_dir {
            if depth < max_depth {
                subdirs.push(path);
            }
        } else if is_markdown_file(&path)
            && (needle.is_empty() || name.to_ascii_lowercase().contains(needle))
        {
            out.push(path);
        }
    }
    for sub in subdirs {
        if out.len() >= max_results || cancelled.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        walk_search(
            &sub,
            needle,
            max_results,
            max_depth,
            depth + 1,
            cancelled,
            out,
        );
    }
}

pub fn validate_entry_name(raw: &str) -> std::io::Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "名称不能为空",
        ));
    }
    if trimmed
        .chars()
        .any(|ch| matches!(ch, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "名称包含非法字符",
        ));
    }
    Ok(trimmed.to_string())
}

pub fn normalize_markdown_filename(raw: &str) -> std::io::Result<String> {
    let valid = validate_entry_name(raw)?;
    if is_markdown_file(Path::new(&valid)) {
        Ok(valid)
    } else {
        Ok(format!("{valid}.md"))
    }
}

pub fn next_available_markdown_name(parent_dir: &Path, stem: &str) -> String {
    for i in 1..1000 {
        let candidate = if i == 1 {
            format!("{stem}.md")
        } else {
            format!("{stem}-{i}.md")
        };
        if !parent_dir.join(&candidate).exists() {
            return candidate;
        }
    }
    format!("{stem}-new.md")
}

pub fn next_available_folder_name(parent_dir: &Path, base: &str) -> String {
    for i in 1..1000 {
        let candidate = if i == 1 {
            base.to_string()
        } else {
            format!("{base}-{i}")
        };
        if !parent_dir.join(&candidate).exists() {
            return candidate;
        }
    }
    format!("{base}-new")
}

pub fn create_markdown_file(parent_dir: &Path, file_name: &str) -> std::io::Result<PathBuf> {
    let sanitized = normalize_markdown_filename(file_name)?;
    let target = parent_dir.join(sanitized);
    if target.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "目标文档已存在",
        ));
    }
    fs::write(&target, "")?;
    Ok(target)
}

pub fn create_folder(parent_dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    let valid = validate_entry_name(name)?;
    let target = parent_dir.join(valid);
    if target.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "目标文件夹已存在",
        ));
    }
    fs::create_dir_all(&target)?;
    Ok(target)
}

pub fn rename_entry(from: &Path, to_name: &str) -> std::io::Result<PathBuf> {
    let valid = validate_entry_name(to_name)?;
    let Some(parent) = from.parent() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "无法重命名根目录",
        ));
    };
    let final_name =
        if from.is_file() && is_markdown_file(from) && !is_markdown_file(Path::new(&valid)) {
            let ext = from
                .extension()
                .and_then(|e| e.to_str())
                .filter(|e| !e.is_empty())
                .unwrap_or("md");
            format!("{valid}.{ext}")
        } else {
            valid
        };

    let dest = parent.join(&final_name);
    if dest == from {
        return Ok(dest);
    }
    let same_case_insensitive = from
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|cur| cur.eq_ignore_ascii_case(&final_name));
    if dest.exists() && !same_case_insensitive {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "同名文件或文件夹已存在",
        ));
    }
    fs::rename(from, &dest)?;
    Ok(dest)
}

/// 删除文件或目录时的细粒度错误分类。
#[derive(Debug)]
pub enum DeleteError {
    /// 目标所在磁盘（如 SMB/NFS 网络共享或无回收站服务）不支持系统回收站。
    TrashUnsupported(String),
    /// 常规文件系统或参数校验错误。
    Io(std::io::Error),
}

impl std::fmt::Display for DeleteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TrashUnsupported(msg) => write!(f, "{msg}"),
            Self::Io(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for DeleteError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::TrashUnsupported(_) => None,
            Self::Io(err) => Some(err),
        }
    }
}

/// 将 `trash` crate 返回的错误分类为不支持回收站或普通 I/O 错误。
pub(crate) fn classify_trash_error(err: trash::Error) -> DeleteError {
    match err {
        trash::Error::CouldNotAccess { .. }
        | trash::Error::Unknown { .. }
        | trash::Error::Os { .. } => DeleteError::TrashUnsupported(err.to_string()),
        #[cfg(all(
            unix,
            not(target_os = "macos"),
            not(target_os = "ios"),
            not(target_os = "android"),
        ))]
        trash::Error::FileSystem { ref source, .. }
            if matches!(
                source.kind(),
                std::io::ErrorKind::PermissionDenied
                    | std::io::ErrorKind::ReadOnlyFilesystem
                    | std::io::ErrorKind::Unsupported
                    | std::io::ErrorKind::NotFound
            ) =>
        {
            DeleteError::TrashUnsupported(err.to_string())
        }
        other => DeleteError::Io(std::io::Error::other(other.to_string())),
    }
}

/// 校验待删除路径：禁止删除根目录，并通过 `symlink_metadata` 确认目标自身存在（含悬空软链接）。
fn validate_deletable_path(path: &Path) -> std::io::Result<fs::Metadata> {
    if path.parent().is_none() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "无法删除根目录",
        ));
    }
    fs::symlink_metadata(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            std::io::Error::new(std::io::ErrorKind::NotFound, "目标文件或文件夹不存在")
        } else {
            err
        }
    })
}

/// 优先将文件或目录移入系统废纸篓/回收站；网络盘直接返回 `TrashUnsupported` 以便前端二次确认。
pub fn trash_entry(path: &Path) -> Result<(), DeleteError> {
    validate_deletable_path(path).map_err(DeleteError::Io)?;
    if is_remote_filesystem(path) {
        return Err(DeleteError::TrashUnsupported(
            "网络磁盘不支持系统回收站".to_string(),
        ));
    }
    trash::delete(path).map_err(classify_trash_error)
}

/// 永久删除文件或目录（不可撤销，仅在用户二次确认后调用）。
/// 显式按 `symlink_metadata` 区分真实目录与目录软链接，避免误删软链接目标目录。
pub fn permanently_delete_entry(path: &Path) -> std::io::Result<()> {
    let meta = validate_deletable_path(path)?;
    if meta.file_type().is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// 兼容旧名：转发至 `permanently_delete_entry`。
pub fn delete_entry(path: &Path) -> std::io::Result<()> {
    permanently_delete_entry(path)
}

/// 纯路径层面校验拖拽移动是否合法（不执行磁盘 syscall，避免在渲染/悬停热路径阻塞）。
pub fn can_move_entry(from: &Path, is_dir: bool, target_dir: &Path) -> bool {
    if target_dir.as_os_str().is_empty() {
        return false;
    }
    if from.parent() == Some(target_dir) {
        return false;
    }
    if is_dir && target_dir.starts_with(from) {
        return false;
    }
    true
}

pub fn move_entry(from: &Path, target_dir: &Path) -> std::io::Result<PathBuf> {
    if !from.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "源文件或文件夹不存在",
        ));
    }
    if !target_dir.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "目标路径不是有效文件夹",
        ));
    }
    let is_dir = from.is_dir();
    if from.parent() == Some(target_dir) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "已在当前文件夹中",
        ));
    }
    if is_dir && target_dir.starts_with(from) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "不能将文件夹移动到自身或其子文件夹内",
        ));
    }
    let Some(name) = from.file_name() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "无法获取源名称",
        ));
    };
    let dest = target_dir.join(name);
    if dest.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "目标文件夹已存在同名项目",
        ));
    }
    fs::rename(from, &dest)?;
    Ok(dest)
}
