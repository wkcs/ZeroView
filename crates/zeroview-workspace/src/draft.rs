//! Hot Exit 草稿快照：未保存正文的防抖落盘、崩溃恢复索引与清理。
//!
//! 设计要点：
//! - 每个文档一个草稿文件 `<key>.md`（正文，UTF-8）与 `<key>.meta`（简单 `key=value` 行格式）；
//! - 写入采用「临时文件 + 原子改名」，崩溃时不会留下半截草稿；
//! - `key` 由文档 id 与原文件路径哈希组成：已保存文件按路径稳定，未命名文档按会话 id 区分；
//! - 恢复时只读取草稿目录，不依赖任何内存状态，可在应用启动早期调用。

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use directories::ProjectDirs;

const BODY_EXT: &str = "md";
const META_EXT: &str = "meta";

/// 草稿元信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftMeta {
    /// 草稿唯一键（文件名主干）。
    pub key: String,
    /// 原始磁盘路径；未命名文档为 `None`。
    pub path: Option<PathBuf>,
    /// 未命名文档的虚拟标题（如 `Untitled`）。
    pub title: Option<String>,
    /// 草稿写入时间（Unix 秒）。
    pub saved_at: u64,
    /// 草稿写入时原文件的磁盘长度，恢复时用于判断磁盘文件是否已被外部改动。
    pub disk_len: Option<u64>,
}

/// 一份可恢复的草稿（元信息 + 正文）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftEntry {
    pub meta: DraftMeta,
    pub text: String,
}

/// 默认草稿目录：`<config_dir>/drafts`。
pub fn default_drafts_dir() -> PathBuf {
    ProjectDirs::from("io", "ZeroView", "ZeroView")
        .map(|dirs| dirs.data_local_dir().join("drafts"))
        .unwrap_or_else(|| PathBuf::from(".zeroview").join("drafts"))
}

/// 生成草稿键：已保存文件按路径哈希（跨会话稳定），未命名文档按文档 id（仅本会话有效）。
pub fn draft_key(doc_id: u64, path: Option<&Path>) -> String {
    match path {
        Some(p) => format!("p{:016x}", fnv1a(p.to_string_lossy().as_bytes())),
        None => format!("u{doc_id}"),
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn body_path(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("{key}.{BODY_EXT}"))
}

fn meta_path(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("{key}.{META_EXT}"))
}

fn atomic_write(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = target.with_extension("tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, target)
}

/// 转义元信息值中的换行与反斜杠，保证一行一个字段。
fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn encode_meta(meta: &DraftMeta) -> String {
    let mut s = String::new();
    if let Some(p) = &meta.path {
        s.push_str(&format!("path={}\n", escape(&p.to_string_lossy())));
    }
    if let Some(t) = &meta.title {
        s.push_str(&format!("title={}\n", escape(t)));
    }
    s.push_str(&format!("saved_at={}\n", meta.saved_at));
    if let Some(len) = meta.disk_len {
        s.push_str(&format!("disk_len={len}\n"));
    }
    s
}

fn decode_meta(key: &str, raw: &str) -> DraftMeta {
    let mut meta = DraftMeta {
        key: key.to_string(),
        path: None,
        title: None,
        saved_at: 0,
        disk_len: None,
    };
    for line in raw.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k {
            "path" => meta.path = Some(PathBuf::from(unescape(v))),
            "title" => meta.title = Some(unescape(v)),
            "saved_at" => meta.saved_at = v.trim().parse().unwrap_or(0),
            "disk_len" => meta.disk_len = v.trim().parse().ok(),
            _ => {}
        }
    }
    meta
}

/// 写入（或覆盖）一份草稿。先写正文再写元信息：元信息存在即代表正文完整。
pub fn write_draft(dir: &Path, meta: &DraftMeta, text: &str) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    atomic_write(&body_path(dir, &meta.key), text.as_bytes())?;
    atomic_write(&meta_path(dir, &meta.key), encode_meta(meta).as_bytes())
}

/// 删除指定草稿（不存在视为成功）。
pub fn remove_draft(dir: &Path, key: &str) -> io::Result<()> {
    for p in [meta_path(dir, key), body_path(dir, key)] {
        match fs::remove_file(&p) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// 列出所有完整草稿，按写入时间从新到旧排序；损坏或残缺的条目会被跳过。
pub fn list_drafts(dir: &Path) -> Vec<DraftEntry> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some(META_EXT) {
            continue;
        }
        let Some(key) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let (Ok(raw), Ok(text)) = (
            fs::read_to_string(&p),
            fs::read_to_string(body_path(dir, key)),
        ) else {
            continue;
        };
        out.push(DraftEntry {
            meta: decode_meta(key, &raw),
            text,
        });
    }
    out.sort_by_key(|e| std::cmp::Reverse(e.meta.saved_at));
    out
}

/// 清理残留的 `.tmp` 临时文件与没有元信息的孤儿正文（崩溃发生在两次写入之间）。
pub fn sweep_orphans(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        match p.extension().and_then(|e| e.to_str()) {
            Some("tmp") => {
                let _ = fs::remove_file(&p);
            }
            Some(BODY_EXT) => {
                if let Some(key) = p.file_stem().and_then(|s| s.to_str())
                    && !meta_path(dir, key).exists()
                {
                    let _ = fs::remove_file(&p);
                }
            }
            _ => {}
        }
    }
}

/// 当前 Unix 时间（秒）。
pub fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zeroview_draft_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn meta(key: &str, path: Option<&str>, at: u64) -> DraftMeta {
        DraftMeta {
            key: key.to_string(),
            path: path.map(PathBuf::from),
            title: None,
            saved_at: at,
            disk_len: Some(42),
        }
    }

    #[test]
    fn draft_key_is_stable_for_paths_and_session_scoped_for_untitled() {
        let a = draft_key(1, Some(Path::new("/notes/a.md")));
        let b = draft_key(99, Some(Path::new("/notes/a.md")));
        assert_eq!(a, b);
        assert_ne!(a, draft_key(1, Some(Path::new("/notes/b.md"))));
        assert_eq!(draft_key(7, None), "u7");
    }

    #[test]
    fn write_list_remove_round_trip_preserves_text_and_meta() {
        let dir = temp_dir("roundtrip");
        let m = meta("k1", Some("/notes/中文 a.md"), 100);
        let text = "# 标题\r\n正文 with\nmixed newlines\\and backslash";
        write_draft(&dir, &m, text).unwrap();

        let list = list_drafts(&dir);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].meta, m);
        assert_eq!(list[0].text, text);

        remove_draft(&dir, "k1").unwrap();
        assert!(list_drafts(&dir).is_empty());
        // 重复删除不报错。
        remove_draft(&dir, "k1").unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn overwrite_replaces_previous_draft_and_sorts_newest_first() {
        let dir = temp_dir("sort");
        write_draft(&dir, &meta("old", None, 10), "old").unwrap();
        write_draft(&dir, &meta("new", None, 20), "new v1").unwrap();
        write_draft(&dir, &meta("new", None, 30), "new v2").unwrap();

        let list = list_drafts(&dir);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].meta.key, "new");
        assert_eq!(list[0].text, "new v2");
        assert_eq!(list[1].meta.key, "old");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn title_with_newline_is_escaped_and_restored() {
        let dir = temp_dir("title");
        let mut m = meta("t", None, 1);
        m.title = Some("a\nb".to_string());
        write_draft(&dir, &m, "x").unwrap();
        assert_eq!(list_drafts(&dir)[0].meta.title.as_deref(), Some("a\nb"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sweep_removes_tmp_and_orphan_bodies_but_keeps_complete_drafts() {
        let dir = temp_dir("sweep");
        write_draft(&dir, &meta("ok", None, 1), "keep").unwrap();
        fs::write(dir.join("half.md"), "orphan body").unwrap();
        fs::write(dir.join("ok.tmp"), "leftover").unwrap();

        sweep_orphans(&dir);
        assert!(!dir.join("half.md").exists());
        assert!(!dir.join("ok.tmp").exists());
        assert_eq!(list_drafts(&dir).len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_dir_lists_empty() {
        assert!(list_drafts(&temp_dir("missing")).is_empty());
    }
}
