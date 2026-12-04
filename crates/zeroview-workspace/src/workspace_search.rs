use crate::file_tree::{collect_markdown_files_cancellable, is_cloud_placeholder};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use zeroview_core::document::decode_markdown_bytes;
use zeroview_core::{FindOptions, compile_find_regex, validate_find_options};

/// 摘要裁剪时在命中前后各保留的字符数。
const SNIPPET_CONTEXT_CHARS: usize = 50;
/// 单条命中自身在预览文本中最多展示的字符数，避免超长单行正则命中撑爆侧边栏 UI。
const SNIPPET_MAX_MATCH_CHARS: usize = 256;

/// 工作区全局全文检索的资源上限配置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkspaceSearchConfig {
    pub max_files: usize,
    pub max_depth: usize,
    pub max_file_bytes: u64,
    pub max_total_matches: usize,
    pub max_matches_per_file: usize,
}

impl WorkspaceSearchConfig {
    /// 本地磁盘工作区默认配置。
    pub fn for_local() -> Self {
        Self {
            max_files: 4000,
            max_depth: 16,
            max_file_bytes: 4 * 1024 * 1024,
            max_total_matches: 2000,
            max_matches_per_file: 200,
        }
    }

    /// 远程/网络文件系统工作区的保守限流配置，避免拖慢 SMB/NAS。
    pub fn for_remote() -> Self {
        Self {
            max_files: 800,
            max_depth: 6,
            max_file_bytes: 1024 * 1024,
            max_total_matches: 2000,
            max_matches_per_file: 200,
        }
    }
}

impl Default for WorkspaceSearchConfig {
    fn default() -> Self {
        Self::for_local()
    }
}

/// 单行全文命中结果及安全的上下文摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchLineHit {
    /// 1-based 行号。
    pub line_number: usize,
    /// 命中在整个文档中的精确 UTF-8 字节区间（供点击后精准跳转）。
    pub byte_range: Range<usize>,
    /// 裁剪后的单行上下文预览文本。
    pub preview_text: String,
    /// `preview_text` 内可直接切片的高亮 UTF-8 字节区间。
    pub highlight_range: Range<usize>,
}

/// 单个文件内的全文命中聚合。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSearchFileResult {
    pub path: PathBuf,
    pub rel_path: String,
    pub matches: Vec<SearchLineHit>,
    pub total_in_file: usize,
}

/// 工作区全局全文检索汇总结果。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkspaceSearchOutcome {
    pub files: Vec<WorkspaceSearchFileResult>,
    pub total_matches: usize,
    pub scanned_files: usize,
    pub skipped_large_files: usize,
    pub truncated: bool,
    pub cancelled: bool,
}

#[inline]
fn floor_char_boundary(s: &str, idx: usize) -> usize {
    let mut pos = idx.min(s.len());
    while pos > 0 && !s.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

#[inline]
fn ceil_char_boundary(s: &str, idx: usize) -> usize {
    let mut pos = idx.min(s.len());
    while pos < s.len() && !s.is_char_boundary(pos) {
        pos += 1;
    }
    pos
}

/// 按 UTF-8 字符边界在单行文本命中前后各保留约 `SNIPPET_CONTEXT_CHARS` 个字符，
/// 超长端拼接 `"…"`，并返回可安全用于 `&preview[highlight_range]` 的字节区间。
pub fn build_line_snippet(
    line_text: &str,
    rel_start: usize,
    rel_end: usize,
) -> (String, Range<usize>) {
    let start = floor_char_boundary(line_text, rel_start);
    let end = ceil_char_boundary(line_text, rel_end).max(start);

    let mut snip_start = 0usize;
    let mut has_leading_ellipsis = false;
    if !line_text[..start].is_empty() {
        let mut seen_chars = 0usize;
        for (byte_idx, _) in line_text[..start].char_indices().rev() {
            seen_chars += 1;
            if seen_chars == SNIPPET_CONTEXT_CHARS {
                snip_start = byte_idx;
            } else if seen_chars > SNIPPET_CONTEXT_CHARS {
                has_leading_ellipsis = true;
                break;
            }
        }
    }

    // 限制超长单行匹配在预览中的最大字符数，但保留正常长度匹配的完整高亮。
    let mut match_vis_end = end;
    let mut match_truncated = false;
    for (char_ix, (rel_b, _)) in line_text[start..end].char_indices().enumerate() {
        if char_ix == SNIPPET_MAX_MATCH_CHARS {
            match_vis_end = start + rel_b;
            match_truncated = true;
            break;
        }
    }

    let mut snip_end = line_text.len();
    let mut has_trailing_ellipsis = match_truncated;
    if match_truncated {
        snip_end = match_vis_end;
    } else {
        for (char_ix, (rel_b, _)) in line_text[end..].char_indices().enumerate() {
            if char_ix == SNIPPET_CONTEXT_CHARS {
                snip_end = end + rel_b;
                has_trailing_ellipsis = true;
                break;
            }
        }
    }

    let ellipsis_bytes =
        usize::from(has_leading_ellipsis) * 3 + usize::from(has_trailing_ellipsis) * 3;
    let mut preview = String::with_capacity((snip_end - snip_start) + ellipsis_bytes);
    if has_leading_ellipsis {
        preview.push('…');
    }
    preview.push_str(&line_text[snip_start..start]);
    let hl_start = preview.len();
    preview.push_str(&line_text[start..match_vis_end]);
    let hl_end = preview.len();
    if !match_truncated {
        preview.push_str(&line_text[match_vis_end..snip_end]);
    }
    if has_trailing_ellipsis {
        preview.push('…');
    }

    (preview, hl_start..hl_end)
}

/// 仅对发生命中的文件构建一次行首字节偏移表，使每次命中定位行号与行切片均为 O(log L)。
fn build_line_starts(text: &str) -> Vec<usize> {
    let mut starts = Vec::with_capacity(64);
    starts.push(0);
    for (idx, b) in text.bytes().enumerate() {
        if b == b'\n' {
            starts.push(idx + 1);
        }
    }
    starts
}

fn hit_from_byte_range(
    text: &str,
    line_starts: &[usize],
    byte_range: Range<usize>,
) -> SearchLineHit {
    let line_idx = line_starts
        .partition_point(|&start| start <= byte_range.start)
        .saturating_sub(1);
    let line_start = line_starts[line_idx];
    let raw_line_end = if line_idx + 1 < line_starts.len() {
        line_starts[line_idx + 1].saturating_sub(1)
    } else {
        text.len()
    };
    let line_end = if raw_line_end > line_start
        && text.as_bytes().get(raw_line_end - 1) == Some(&b'\r')
    {
        raw_line_end - 1
    } else {
        raw_line_end
    };
    let line_text = &text[line_start..line_end];

    // 跨行正则匹配或命中落在行尾 `\r` 上时，将预览高亮范围安全钳位至首行内。
    let rel_start = byte_range
        .start
        .saturating_sub(line_start)
        .min(line_text.len());
    let rel_end = byte_range
        .end
        .saturating_sub(line_start)
        .clamp(rel_start, line_text.len());
    let (preview_text, highlight_range) = build_line_snippet(line_text, rel_start, rel_end);

    SearchLineHit {
        line_number: line_idx + 1,
        byte_range,
        preview_text,
        highlight_range,
    }
}

/// 纯词法路径规范化（消除 `.` / `..`），不触发任何文件系统 syscall。
fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !path.is_absolute() {
                    out.push(comp);
                }
            }
            other => out.push(other),
        }
    }
    if out.as_os_str().is_empty() {
        path.to_path_buf()
    } else {
        out
    }
}

/// 已打开内存文档的多级路径索引，用于去重并确保内存 `Rope` 始终优先于磁盘内容。
struct OpenDocIndex {
    exact: HashMap<PathBuf, usize>,
    normalized: HashMap<PathBuf, usize>,
    canonical: HashMap<PathBuf, usize>,
    file_names: HashSet<OsString>,
}

impl OpenDocIndex {
    fn build(open_docs: &[(PathBuf, ropey::Rope)]) -> Self {
        let mut exact = HashMap::with_capacity(open_docs.len());
        let mut normalized = HashMap::with_capacity(open_docs.len());
        let mut canonical = HashMap::with_capacity(open_docs.len());
        let mut file_names = HashSet::with_capacity(open_docs.len());

        for (idx, (path, _)) in open_docs.iter().enumerate() {
            exact.entry(path.clone()).or_insert(idx);
            normalized.entry(normalize_lexical(path)).or_insert(idx);
            if let Some(name) = path.file_name() {
                file_names.insert(name.to_os_string());
            }
            if let Ok(canon) = fs::canonicalize(path) {
                canonical.entry(canon).or_insert(idx);
            }
        }

        Self {
            exact,
            normalized,
            canonical,
            file_names,
        }
    }

    /// 依次按精确路径、词法规范化路径、工作区规范根拼接路径及同文件名 `canonicalize` 匹配。
    /// 先做零 syscall 检查与文件名守卫，避免在远程盘对无关文件产生额外 `stat` RPC。
    fn lookup(
        &self,
        path: &Path,
        root: Option<&Path>,
        canon_root: Option<&Path>,
    ) -> Option<usize> {
        if let Some(&idx) = self.exact.get(path) {
            return Some(idx);
        }
        let norm = normalize_lexical(path);
        if let Some(&idx) = self.normalized.get(&norm) {
            return Some(idx);
        }
        if let (Some(r), Some(cr)) = (root, canon_root)
            && let Ok(rel) = path.strip_prefix(r)
        {
            let via_canon_root = normalize_lexical(&cr.join(rel));
            if let Some(&idx) = self
                .canonical
                .get(&via_canon_root)
                .or_else(|| self.normalized.get(&via_canon_root))
            {
                return Some(idx);
            }
        }
        if path
            .file_name()
            .is_some_and(|name| self.file_names.contains(name))
            && let Ok(canon) = fs::canonicalize(path)
            && let Some(&idx) = self.canonical.get(&canon)
        {
            return Some(idx);
        }
        None
    }
}

fn compute_rel_path(
    path: &Path,
    root: Option<&Path>,
    norm_root: Option<&Path>,
    canon_root: Option<&Path>,
) -> (String, bool) {
    if let Some(r) = root
        && let Ok(rel) = path.strip_prefix(r)
    {
        return (rel.to_string_lossy().into_owned(), true);
    }
    let norm_path = normalize_lexical(path);
    if let Some(nr) = norm_root
        && let Ok(rel) = norm_path.strip_prefix(nr)
    {
        return (rel.to_string_lossy().into_owned(), true);
    }
    if let Some(cr) = canon_root
        && let Ok(canon_path) = fs::canonicalize(path)
        && let Ok(rel) = canon_path.strip_prefix(cr)
    {
        return (rel.to_string_lossy().into_owned(), true);
    }
    (path.to_string_lossy().into_owned(), false)
}

enum SearchSource {
    OpenDoc(usize),
    Disk,
}

struct SearchCandidate {
    path: PathBuf,
    rel_path: String,
    in_workspace: bool,
    source: SearchSource,
}

fn collect_file_hits<I>(
    text: &str,
    ranges: I,
    config: &WorkspaceSearchConfig,
    cancelled: &AtomicBool,
    outcome: &mut WorkspaceSearchOutcome,
) -> (Vec<SearchLineHit>, usize, bool)
where
    I: Iterator<Item = Range<usize>>,
{
    let mut line_starts: Option<Vec<usize>> = None;
    let mut hits = Vec::new();
    let mut total_in_file = 0usize;

    for range in ranges {
        if cancelled.load(Ordering::Relaxed) {
            outcome.cancelled = true;
            return (hits, total_in_file, true);
        }
        if range.start >= range.end {
            continue;
        }
        if outcome.total_matches >= config.max_total_matches {
            outcome.truncated = true;
            return (hits, total_in_file, true);
        }
        total_in_file += 1;
        if hits.len() < config.max_matches_per_file {
            let starts = line_starts.get_or_insert_with(|| build_line_starts(text));
            hits.push(hit_from_byte_range(text, starts, range));
            outcome.total_matches += 1;
        } else {
            outcome.truncated = true;
        }
    }

    (hits, total_in_file, false)
}

/// 遍历候选文件并使用给定匹配回调收集结果（统一处理大小限制、解码与取消）。
fn run_candidates_search<F>(
    candidates: Vec<SearchCandidate>,
    open_docs: &[(PathBuf, ropey::Rope)],
    config: &WorkspaceSearchConfig,
    cancelled: &AtomicBool,
    outcome: &mut WorkspaceSearchOutcome,
    mut match_file: F,
) where
    F: FnMut(
        &str,
        &WorkspaceSearchConfig,
        &AtomicBool,
        &mut WorkspaceSearchOutcome,
    ) -> (Vec<SearchLineHit>, usize, bool),
{
    for cand in candidates {
        if cancelled.load(Ordering::Relaxed) {
            outcome.cancelled = true;
            break;
        }

        let text = match cand.source {
            SearchSource::OpenDoc(idx) => {
                outcome.scanned_files += 1;
                open_docs[idx].1.to_string()
            }
            SearchSource::Disk => {
                if cfg!(windows) && is_cloud_placeholder(&cand.path) {
                    continue;
                }
                let Ok(meta) = fs::metadata(&cand.path) else {
                    continue;
                };
                if meta.len() > config.max_file_bytes {
                    outcome.skipped_large_files += 1;
                    continue;
                }
                let Ok(bytes) = fs::read(&cand.path) else {
                    continue;
                };
                outcome.scanned_files += 1;
                decode_markdown_bytes(&bytes)
            }
        };

        let (hits, total_in_file, stop) = match_file(&text, config, cancelled, outcome);

        if !hits.is_empty() {
            outcome.files.push(WorkspaceSearchFileResult {
                path: cand.path,
                rel_path: cand.rel_path,
                matches: hits,
                total_in_file,
            });
        }

        if stop {
            break;
        }
    }
}

/// 在工作区目录及已打开内存文档中执行可取消、有界的全局全文检索。
///
/// - `open_docs` 中的内存 `Rope` 始终优先于磁盘同名文件，且同一文件不会重复出现；
/// - `root` 为 `None` 时仅检索 `open_docs`；
/// - 磁盘文件会先校验 `metadata().len() <= config.max_file_bytes`，超限记入 `skipped_large_files`；
/// - 命中结果按工作区内相对路径有序返回，保证跨平台稳定性。
pub fn search_workspace_files(
    root: Option<&Path>,
    open_docs: &[(PathBuf, ropey::Rope)],
    options: &FindOptions,
    config: &WorkspaceSearchConfig,
    cancelled: &AtomicBool,
) -> Result<WorkspaceSearchOutcome, String> {
    validate_find_options(options)?;
    if options.query.is_empty() {
        return Ok(WorkspaceSearchOutcome::default());
    }
    if cancelled.load(Ordering::Relaxed) {
        return Ok(WorkspaceSearchOutcome {
            cancelled: true,
            ..Default::default()
        });
    }

    let mut outcome = WorkspaceSearchOutcome::default();
    let open_index = OpenDocIndex::build(open_docs);
    let norm_root = root.map(normalize_lexical);
    let canon_root = root.and_then(|r| fs::canonicalize(r).ok());

    let mut candidates: Vec<SearchCandidate> = Vec::new();
    let mut matched_open_indices: HashSet<usize> = HashSet::with_capacity(open_docs.len());

    if let Some(root_dir) = root {
        // 多取 1 个上限用于精确判断是否真实超过 `config.max_files`。
        let mut disk_files = collect_markdown_files_cancellable(
            root_dir,
            config.max_files.saturating_add(1),
            config.max_depth,
            cancelled,
        );
        if cancelled.load(Ordering::Relaxed) {
            outcome.cancelled = true;
            return Ok(outcome);
        }
        if disk_files.len() > config.max_files {
            disk_files.truncate(config.max_files);
            outcome.truncated = true;
        }

        candidates.reserve(disk_files.len() + open_docs.len());
        for disk_path in disk_files {
            if let Some(open_idx) =
                open_index.lookup(&disk_path, Some(root_dir), canon_root.as_deref())
            {
                if matched_open_indices.insert(open_idx) {
                    let open_path = open_docs[open_idx].0.clone();
                    let (rel_path, in_workspace) = compute_rel_path(
                        &open_path,
                        Some(root_dir),
                        norm_root.as_deref(),
                        canon_root.as_deref(),
                    );
                    candidates.push(SearchCandidate {
                        path: open_path,
                        rel_path,
                        in_workspace,
                        source: SearchSource::OpenDoc(open_idx),
                    });
                }
            } else {
                let (rel_path, in_workspace) = compute_rel_path(
                    &disk_path,
                    Some(root_dir),
                    norm_root.as_deref(),
                    canon_root.as_deref(),
                );
                candidates.push(SearchCandidate {
                    path: disk_path,
                    rel_path,
                    in_workspace,
                    source: SearchSource::Disk,
                });
            }
        }
    }

    // 合入工作区外、新增未落盘或超出遍历上限的已打开文档（自身也去重）。
    for (idx, (open_path, _)) in open_docs.iter().enumerate() {
        let canonical_idx = open_index
            .lookup(open_path, root, canon_root.as_deref())
            .unwrap_or(idx);
        if matched_open_indices.insert(canonical_idx) {
            let chosen_path = open_docs[canonical_idx].0.clone();
            let (rel_path, in_workspace) = compute_rel_path(
                &chosen_path,
                root,
                norm_root.as_deref(),
                canon_root.as_deref(),
            );
            candidates.push(SearchCandidate {
                path: chosen_path,
                rel_path,
                in_workspace,
                source: SearchSource::OpenDoc(canonical_idx),
            });
        }
    }

    candidates.sort_by(|a, b| {
        (!a.in_workspace)
            .cmp(&(!b.in_workspace))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
            .then_with(|| a.path.cmp(&b.path))
    });

    // 预先编译一次正则或切至字面量快路径，避免在数千个文件上重复编译 Regex。
    if !options.use_regex && options.case_sensitive && !options.whole_word {
        run_candidates_search(
            candidates,
            open_docs,
            config,
            cancelled,
            &mut outcome,
            |text, cfg, cancel, out| {
                collect_file_hits(
                    text,
                    text.match_indices(&options.query)
                        .map(|(s, m)| s..(s + m.len())),
                    cfg,
                    cancel,
                    out,
                )
            },
        );
    } else {
        let re = compile_find_regex(options)?;
        run_candidates_search(
            candidates,
            open_docs,
            config,
            cancelled,
            &mut outcome,
            |text, cfg, cancel, out| {
                collect_file_hits(
                    text,
                    re.find_iter(text).map(|m| m.start()..m.end()),
                    cfg,
                    cancel,
                    out,
                )
            },
        );
    }

    Ok(outcome)
}
