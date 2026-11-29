use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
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
}

impl WorkspaceTree {
    pub fn set_root(&mut self, root: PathBuf) {
        self.expanded_dirs.clear();
        self.expanded_dirs.insert(root.clone());
        self.root = Some(root);
        self.refresh();
    }

    pub fn toggle_dir(&mut self, dir: &Path) {
        if self.expanded_dirs.contains(dir) {
            self.expanded_dirs.remove(dir);
        } else {
            self.expanded_dirs.insert(dir.to_path_buf());
        }
        self.refresh();
    }

    pub fn refresh(&mut self) {
        self.visible_nodes.clear();
        let Some(root) = self.root.clone() else {
            return;
        };
        collect_dir_nodes(&root, 0, &self.expanded_dirs, &mut self.visible_nodes);
    }
}

fn collect_dir_nodes(
    dir: &Path,
    depth: usize,
    expanded_dirs: &HashSet<PathBuf>,
    out: &mut Vec<FileTreeNode>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut dirs = Vec::new();
    let mut files = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if should_ignore_entry(&name) {
            continue;
        }
        if path.is_dir() {
            dirs.push((name, path));
        } else if is_markdown_file(&path) {
            let cloud_offline = entry
                .metadata()
                .map(|m| metadata_is_cloud_offline(&m))
                .unwrap_or(false);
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
            collect_dir_nodes(&path, depth + 1, expanded_dirs, out);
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

fn should_ignore_entry(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name,
            "target" | "node_modules" | "__pycache__" | "dist" | "build"
        )
}

pub fn search_markdown_files(root: &Path, query: &str, max_results: usize) -> Vec<PathBuf> {
    let mut results = Vec::new();
    let needle = query.trim().to_ascii_lowercase();
    walk_search(root, &needle, max_results, &mut results);
    results
}

fn walk_search(dir: &Path, needle: &str, max_results: usize, out: &mut Vec<PathBuf>) {
    if out.len() >= max_results {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= max_results {
            break;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if should_ignore_entry(&name) {
            continue;
        }
        if path.is_dir() {
            walk_search(&path, needle, max_results, out);
        } else if is_markdown_file(&path) {
            if needle.is_empty() || name.to_ascii_lowercase().contains(needle) {
                out.push(path);
            }
        }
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

pub fn delete_entry(path: &Path) -> std::io::Result<()> {
    if path.parent().is_none() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "无法删除根目录",
        ));
    }
    if !path.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "目标文件或文件夹不存在",
        ));
    }
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

pub fn can_move_entry(from: &Path, is_dir: bool, target_dir: &Path) -> bool {
    if !target_dir.is_dir() {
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
