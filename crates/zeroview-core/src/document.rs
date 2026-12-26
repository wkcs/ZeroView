use crate::buffer::{CoalesceKind, Selection, TextBuffer};
use crate::markdown::{
    BlockKind, MarkdownBlock, normalize_ref_label, parse_blocks, parse_blocks_range,
};
use crate::outline::{
    OutlineItem, active_outline_index, extract_outline, remap_collapsed_offsets,
    shift_collapsed_offsets, update_outline_incremental,
};
use crate::reorder::{
    EditorBlockMoveOutcome, OutlineDropPosition, OutlineMoveOutcome,
    normalize_editor_block_move_range, permute_outline_index, plan_move_line_range,
    plan_outline_section_move,
};
use crate::search::{
    FindMatch, FindOptions, find_matches, is_literal_match_at, next_match_index, prev_match_index,
    replace_all_with_options, try_expand_replacement_for_match, validate_find_options,
};
use crate::stats::{DocumentStats, compute_stats_buffer};
use crate::table_edit::TableModel;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufWriter, Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// 字数统计的最短刷新间隔。3MB 级别的文档全量统计约 8~10ms，
/// 每次按键都跑会让输入明显掉帧，因此改为节流刷新。
const STATS_MIN_INTERVAL: Duration = Duration::from_millis(150);

/// 触发后台异步字数统计和全文检索的文档字节阈值（128KB）。
/// 小于该阈值时在主线程同步完成（< 0.5ms）；达到该阈值后切到后台计算线程。
pub const STATS_ASYNC_THRESHOLD_BYTES: usize = 128 * 1024;

/// 触发两阶段流式秒开的大文件体积阈值（4MB）。
/// 超出该体积的文件先在毫秒内读入可见前缀呈现首屏，再在后台流式读完并预解析全文。
pub const STAGED_OPEN_THRESHOLD_BYTES: u64 = 4 * 1024 * 1024;

/// 两阶段秒开的首屏预读字节上限（256KB），足以覆盖前数千行阅读视口。
pub const STAGED_OPEN_PREVIEW_BYTES: usize = 256 * 1024;

/// 回退检测的文档体积上限：同长度替换（覆盖输入、表格改字）每次编辑都会
/// 触发哈希比对，超大文档上不值得为了圆点精确到每一笔而拖慢输入，
/// 超过这个体积直接按“有改动”处理。
const DIRTY_CHECK_MAX_BYTES: usize = 512 * 1024;

/// 一次编辑需要重新解析的块区间及其覆盖的行范围。
#[derive(Clone, Copy, Debug)]
struct ReparseRegion {
    scan_start_line: usize,
    scan_end_line: usize,
    first_block: usize,
    last_block: usize,
}

/// 平移一个字节区间（编辑发生在它之前时使用）。
fn shift_range(range: &Range<usize>, delta: isize) -> Range<usize> {
    let shift = |v: usize| (v as isize + delta).max(0) as usize;
    shift(range.start)..shift(range.end)
}

/// 缓冲区内容的 FNV-1a 哈希，用于判断编辑是否已完全回退到保存点。
/// 直接在 rope 分块上计算，避免为了比较再拼一份完整字符串。
fn content_hash(buffer: &TextBuffer) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for chunk in buffer.rope().chunks() {
        for &byte in chunk.as_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

fn shift_range_opt(range: &Option<Range<usize>>, delta: isize) -> Option<Range<usize>> {
    range.as_ref().map(|r| shift_range(r, delta))
}

/// 平移块内所有字节偏移（块本身未被重新解析时使用）。
fn shift_block_offsets(block: &mut MarkdownBlock, delta: isize) {
    block.range = shift_range(&block.range, delta);
    match &mut block.kind {
        BlockKind::Frontmatter { content_range } => {
            *content_range = shift_range(content_range, delta);
        }
        BlockKind::Heading {
            marker_range,
            content_range,
            ..
        }
        | BlockKind::Blockquote {
            marker_range,
            content_range,
            ..
        } => {
            *marker_range = shift_range(marker_range, delta);
            *content_range = shift_range(content_range, delta);
        }
        BlockKind::Callout {
            header_marker_range,
            ..
        } => {
            *header_marker_range = shift_range(header_marker_range, delta);
        }
        BlockKind::Paragraph { content_range } => {
            *content_range = shift_range(content_range, delta);
        }
        BlockKind::ListItem {
            marker_range,
            checkbox_range,
            content_range,
            ..
        } => {
            *marker_range = shift_range(marker_range, delta);
            *checkbox_range = shift_range_opt(checkbox_range, delta);
            *content_range = shift_range(content_range, delta);
        }
        BlockKind::CodeBlock {
            fence_start_range,
            info_range,
            code_range,
            fence_end_range,
            ..
        } => {
            *fence_start_range = shift_range(fence_start_range, delta);
            *info_range = shift_range(info_range, delta);
            *code_range = shift_range(code_range, delta);
            *fence_end_range = shift_range_opt(fence_end_range, delta);
        }
        BlockKind::MathBlock {
            open_range,
            content_range,
            close_range,
            ..
        } => {
            *open_range = shift_range(open_range, delta);
            *content_range = shift_range(content_range, delta);
            *close_range = shift_range_opt(close_range, delta);
        }
        BlockKind::ImageBlock {
            alt_range,
            url_range,
            ..
        } => {
            *alt_range = shift_range(alt_range, delta);
            *url_range = shift_range(url_range, delta);
        }
        BlockKind::LinkDef {
            label_range,
            url_range,
            ..
        } => {
            *label_range = shift_range(label_range, delta);
            *url_range = shift_range(url_range, delta);
        }
        BlockKind::FootnoteDef {
            label_range,
            content_range,
            ..
        } => {
            *label_range = shift_range(label_range, delta);
            *content_range = shift_range(content_range, delta);
        }
        BlockKind::BlankLine
        | BlockKind::Table { .. }
        | BlockKind::ThematicBreak
        | BlockKind::Toc
        | BlockKind::HtmlBlock { .. } => {}
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewMode {
    #[default]
    LivePreview,
    Source,
}

/// 磁盘文件的版本标识：修改时间 + 长度。外部修改靠它判断，
/// 版本没变就不必把整个文件读进内存。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskStamp {
    pub mtime: Option<SystemTime>,
    pub len: u64,
}

/// 磁盘源文件的字符编码与 BOM 风格。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileEncoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Gb18030,
}

/// 磁盘源文件的行尾换行符风格。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineEnding {
    #[default]
    Lf,
    Crlf,
}

/// 磁盘持久化格式元数据：打开时自动识别，保存时按原格式无损写回。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FileFormat {
    pub encoding: FileEncoding,
    pub line_ending: LineEnding,
}

/// 文档级脚注定义元信息（按文档中定义首次出现顺序编号）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FootnoteDefMeta {
    pub label: String,
    pub display_label: String,
    pub ordinal: usize,
    pub block_ix: usize,
    pub line_idx: usize,
    pub byte_offset: usize,
    pub preview: String,
}

/// 从解析后的块列表中提取文档级引用式链接/图片定义表（同标签按 CommonMark 规范首定义生效）。
pub fn extract_link_defs(blocks: &[MarkdownBlock]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for block in blocks {
        if let BlockKind::LinkDef { label, url, .. } = &block.kind {
            map.entry(label.clone()).or_insert_with(|| url.clone());
        }
    }
    map
}

/// 从文档缓冲与块列表中提取脚注定义索引表与快速序号映射表（首定义生效）。
pub fn extract_footnote_defs(
    buffer: &TextBuffer,
    blocks: &[MarkdownBlock],
) -> (HashMap<String, FootnoteDefMeta>, HashMap<String, usize>) {
    let mut defs = HashMap::new();
    let mut ordinals = HashMap::new();
    let mut next_ordinal = 1usize;
    for (block_ix, block) in blocks.iter().enumerate() {
        if let BlockKind::FootnoteDef {
            label,
            display_label,
            content_range,
            ..
        } = &block.kind
        {
            if defs.contains_key(label) {
                continue;
            }
            let ordinal = next_ordinal;
            next_ordinal += 1;
            let raw_preview = buffer.slice_string(content_range.clone());
            let compact: String = raw_preview.split_whitespace().collect::<Vec<_>>().join(" ");
            let preview = if compact.chars().count() > 140 {
                let mut s: String = compact.chars().take(140).collect();
                s.push('…');
                s
            } else {
                compact
            };
            ordinals.insert(label.clone(), ordinal);
            defs.insert(
                label.clone(),
                FootnoteDefMeta {
                    label: label.clone(),
                    display_label: display_label.clone(),
                    ordinal,
                    block_ix,
                    line_idx: block.line_range.start,
                    byte_offset: content_range.start,
                    preview,
                },
            );
        }
    }
    (defs, ordinals)
}

/// 后台线程预解析完成的磁盘内容快照，回主线程只需 O(1) 字段交换即可完成无卡顿重载。
#[derive(Debug, Clone)]
pub struct ParsedDiskSnapshot {
    pub buffer: TextBuffer,
    pub blocks: Vec<MarkdownBlock>,
    pub link_defs: HashMap<String, String>,
    pub footnote_defs: HashMap<String, FootnoteDefMeta>,
    pub footnote_ordinals: HashMap<String, usize>,
    pub outline: Vec<OutlineItem>,
    pub stats: DocumentStats,
    pub saved_len: usize,
    pub saved_hash: u64,
    pub file_format: FileFormat,
}

/// 两阶段大文件打开的结果：小文件一步返回完整文档，超大文件先返回首屏预览文档。
#[derive(Debug, Clone)]
pub enum StagedOpenResult {
    Complete(Document),
    Preview { doc: Document, total_bytes: u64 },
}

/// 仅在后台 I/O 线程中读取原始磁盘字节与文件戳（与 CPU 解析解耦，便于分别调度至 I/O 池与计算池）。
pub fn read_disk_bytes_with_stamp(path: &Path) -> std::io::Result<(Option<DiskStamp>, Vec<u8>)> {
    let stamp = disk_stamp(path);
    let bytes = fs::read(path)?;
    Ok((stamp, bytes))
}

/// 在 CPU 计算池中将磁盘原始字节解码并构建完整文档快照（零 I/O）。
pub fn parse_disk_snapshot_bytes(bytes: &[u8]) -> ParsedDiskSnapshot {
    let (normalized, file_format) = decode_markdown_bytes_with_format(bytes);
    let buffer = TextBuffer::from_text(&normalized);
    let blocks = parse_blocks(&buffer);
    let link_defs = extract_link_defs(&blocks);
    let (footnote_defs, footnote_ordinals) = extract_footnote_defs(&buffer, &blocks);
    let outline = extract_outline(&blocks);
    let stats = compute_stats_buffer(&buffer);
    let saved_len = buffer.len_bytes();
    let saved_hash = if saved_len <= DIRTY_CHECK_MAX_BYTES {
        content_hash(&buffer)
    } else {
        0
    };
    ParsedDiskSnapshot {
        buffer,
        blocks,
        link_defs,
        footnote_defs,
        footnote_ordinals,
        outline,
        stats,
        saved_len,
        saved_hash,
        file_format,
    }
}

/// 在后台线程一次性读取并完整预解析磁盘文件（供两阶段打开的第二阶段调用）。
pub fn load_full_disk_snapshot(
    path: &Path,
) -> std::io::Result<(Option<DiskStamp>, ParsedDiskSnapshot)> {
    let (stamp, bytes) = read_disk_bytes_with_stamp(path)?;
    Ok((stamp, parse_disk_snapshot_bytes(&bytes)))
}

/// 将首屏预读切片安全裁切到完整行尾或 UTF-8 字符边界，避免把汉字或末尾行拦腰截断。
fn trim_preview_bytes(raw: &[u8]) -> &[u8] {
    if raw.is_empty() {
        return raw;
    }
    // UTF-16 BOM：保证偶数长度对齐
    if raw.starts_with(&[0xFF, 0xFE]) || raw.starts_with(&[0xFE, 0xFF]) {
        return &raw[..(raw.len() & !1)];
    }
    // 优先在最后一个换行处截断，确保首屏最后一行语法完整
    if let Some(nl) = raw.iter().rposition(|&b| b == b'\n')
        && nl > 0
    {
        return &raw[..=nl];
    }
    // 无换行（如超长压缩单行）：按 UTF-8 有效前缀截断
    match std::str::from_utf8(raw) {
        Ok(_) => raw,
        Err(err) => &raw[..err.valid_up_to()],
    }
}

/// 后台外部变更探测的结果，供主线程无阻塞合并进 `Document`。
#[derive(Debug, Clone)]
pub enum DiskProbeResult {
    Unchanged,
    Missing,
    Changed {
        stamp: DiskStamp,
        snapshot: Box<ParsedDiskSnapshot>,
    },
}

/// 异步流式写盘所需的数据快照（通过 Rope O(1) 克隆获得，不阻塞编辑主线程）。
pub struct AsyncSavePayload {
    pub revision: u64,
    pub path: PathBuf,
    pub rope: ropey::Rope,
    pub saved_len: usize,
    pub saved_hash: u64,
    pub file_format: FileFormat,
}

fn disk_stamp(path: &Path) -> Option<DiskStamp> {
    fs::metadata(path).ok().map(|meta| DiskStamp {
        mtime: meta.modified().ok(),
        len: meta.len(),
    })
}

/// 在后台 I/O 线程中执行外部文件变更探测与预解析：
/// 仅当时间戳或大小变化时才读取、解码并在后台完成块/大纲/统计构建，避免重载大文件阻塞主线程。
pub fn probe_external_file_change(
    path: &Path,
    known_stamp: Option<DiskStamp>,
    was_missing: bool,
) -> DiskProbeResult {
    let Some(stamp) = disk_stamp(path) else {
        return DiskProbeResult::Missing;
    };
    if !was_missing && known_stamp == Some(stamp) {
        return DiskProbeResult::Unchanged;
    }
    let Ok(bytes) = fs::read(path) else {
        return DiskProbeResult::Unchanged;
    };
    let snapshot = parse_disk_snapshot_bytes(&bytes);
    DiskProbeResult::Changed {
        stamp,
        snapshot: Box::new(snapshot),
    }
}

/// 流式写入单个 UTF-8 chunk，并在需要时将 `\n` 原地转换为 `\r\n`。
fn write_utf8_chunk_with_line_ending(
    writer: &mut impl Write,
    chunk: &str,
    line_ending: LineEnding,
) -> std::io::Result<()> {
    if line_ending == LineEnding::Lf || !chunk.contains('\n') {
        return writer.write_all(chunk.as_bytes());
    }
    let bytes = chunk.as_bytes();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            if i > start {
                writer.write_all(&bytes[start..i])?;
            }
            writer.write_all(b"\r\n")?;
            start = i + 1;
        }
    }
    if start < bytes.len() {
        writer.write_all(&bytes[start..])?;
    }
    Ok(())
}

/// 按指定的编码（含 BOM）与行尾换行风格将 Rope 流式写入输出流。
fn write_rope_formatted(
    writer: &mut impl Write,
    rope: &ropey::Rope,
    format: FileFormat,
) -> std::io::Result<()> {
    match format.encoding {
        FileEncoding::Utf8 => {
            for chunk in rope.chunks() {
                write_utf8_chunk_with_line_ending(writer, chunk, format.line_ending)?;
            }
        }
        FileEncoding::Utf8Bom => {
            writer.write_all(&[0xEF, 0xBB, 0xBF])?;
            for chunk in rope.chunks() {
                write_utf8_chunk_with_line_ending(writer, chunk, format.line_ending)?;
            }
        }
        FileEncoding::Utf16Le | FileEncoding::Utf16Be => {
            let le = format.encoding == FileEncoding::Utf16Le;
            writer.write_all(if le { &[0xFF, 0xFE] } else { &[0xFE, 0xFF] })?;
            let mut buf = [0u16; 2];
            for chunk in rope.chunks() {
                for ch in chunk.chars() {
                    if ch == '\n' && format.line_ending == LineEnding::Crlf {
                        let cr: u16 = '\r' as u16;
                        writer.write_all(&if le {
                            cr.to_le_bytes()
                        } else {
                            cr.to_be_bytes()
                        })?;
                    }
                    let encoded = ch.encode_utf16(&mut buf);
                    for &unit in encoded.iter() {
                        writer.write_all(&if le {
                            unit.to_le_bytes()
                        } else {
                            unit.to_be_bytes()
                        })?;
                    }
                }
            }
        }
        FileEncoding::Gb18030 => {
            let mut encoder = encoding_rs::GB18030.new_encoder();
            let mut out = vec![0u8; 8192];
            for chunk in rope.chunks() {
                let piece: Cow<'_, str> =
                    if format.line_ending == LineEnding::Crlf && chunk.contains('\n') {
                        Cow::Owned(chunk.replace('\n', "\r\n"))
                    } else {
                        Cow::Borrowed(chunk)
                    };
                let mut src = piece.as_ref();
                while !src.is_empty() {
                    let (res, read, written, _) = encoder.encode_from_utf8(src, &mut out, false);
                    if written > 0 {
                        writer.write_all(&out[..written])?;
                    }
                    src = &src[read..];
                    if matches!(res, encoding_rs::CoderResult::InputEmpty) {
                        break;
                    }
                    // 防御性保护：避免极端情况下缓冲区未推进导致死循环。
                    if read == 0 && written == 0 {
                        return Err(std::io::Error::other(
                            "GB18030 encoder stalled without consuming input or producing output",
                        ));
                    }
                }
            }
            loop {
                let (res, _, written, _) = encoder.encode_from_utf8("", &mut out, true);
                if written > 0 {
                    writer.write_all(&out[..written])?;
                }
                if matches!(res, encoding_rs::CoderResult::InputEmpty) {
                    break;
                }
                if written == 0 {
                    return Err(std::io::Error::other(
                        "GB18030 encoder flush stalled without producing output",
                    ));
                }
            }
        }
    }
    writer.flush()
}

/// 原子写盘临时文件递增序列号，防止同纳秒内并发或连续保存产生文件名冲突。
static TMP_SAVE_SEQ: AtomicU64 = AtomicU64::new(0);

/// 按原文件编码与换行风格流式写入磁盘，优先采用同目录临时文件 + `sync_all` + 原子 `rename`。
pub fn save_rope_to_disk(
    path: &Path,
    rope: &ropey::Rope,
    format: FileFormat,
) -> std::io::Result<DiskStamp> {
    // 若目标是软链接且指向已存在文件，解析真实目标以防 rename 破坏软链接。
    let target = match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
        }
        _ => path.to_path_buf(),
    };
    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let existing_perms = fs::metadata(&target).ok().map(|m| m.permissions());
    let seq = TMP_SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
    let raw_name = target.file_name().and_then(|n| n.to_str()).unwrap_or("doc");
    // 按 UTF-8 字符边界截断原始文件名前缀（最多保留 64 字节），避免超长文件名拼接后缀触发 ENAMETOOLONG。
    let safe_prefix = if raw_name.is_empty() {
        "doc"
    } else if raw_name.len() > 64 {
        let mut end = 64;
        while end > 0 && !raw_name.is_char_boundary(end) {
            end -= 1;
        }
        if end == 0 { "doc" } else { &raw_name[..end] }
    } else {
        raw_name
    };
    let tmp_name = format!(
        ".{safe_prefix}.zvtmp.{}.{}.{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
        seq,
    );
    let tmp_path = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.join(&tmp_name))
        .unwrap_or_else(|| PathBuf::from(&tmp_name));

    let open_tmp = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path);

    match open_tmp {
        Ok(tmp_file) => {
            let write_res = (|| -> std::io::Result<()> {
                let mut writer = BufWriter::new(tmp_file);
                write_rope_formatted(&mut writer, rope, format)?;
                let file = writer.into_inner().map_err(|e| e.into_error())?;
                file.sync_all()?;
                if let Some(perms) = existing_perms {
                    let _ = file.set_permissions(perms);
                }
                Ok(())
            })();
            if let Err(err) = write_res {
                let _ = fs::remove_file(&tmp_path);
                return Err(err);
            }
            if let Err(err) = fs::rename(&tmp_path, &target) {
                let _ = fs::remove_file(&tmp_path);
                return Err(err);
            }
        }
        Err(err)
            if target.exists()
                && matches!(
                    err.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
                ) =>
        {
            // 父目录不可创建临时文件但目标文件本身可写时，降级至直写 + sync_all。
            let file = fs::File::create(&target)?;
            let mut writer = BufWriter::new(file);
            write_rope_formatted(&mut writer, rope, format)?;
            let file = writer.into_inner().map_err(|e| e.into_error())?;
            file.sync_all()?;
        }
        Err(err) => return Err(err),
    }

    Ok(disk_stamp(path).unwrap_or(DiskStamp {
        mtime: None,
        len: rope.len_bytes() as u64,
    }))
}

/// 逐 chunk 对比两份 Rope 内容是否完全一致，无需构造整份 `String`。
fn rope_equals_rope(a: &ropey::Rope, b: &ropey::Rope) -> bool {
    if a.len_bytes() != b.len_bytes() {
        return false;
    }
    let mut a_chunks = a.chunks();
    let mut b_chunks = b.chunks();
    let mut a_cur: &[u8] = &[];
    let mut b_cur: &[u8] = &[];
    loop {
        if a_cur.is_empty() {
            match a_chunks.next() {
                Some(s) => a_cur = s.as_bytes(),
                None => return b_cur.is_empty() && b_chunks.next().is_none(),
            }
        }
        if b_cur.is_empty() {
            match b_chunks.next() {
                Some(s) => b_cur = s.as_bytes(),
                None => return false,
            }
        }
        let n = a_cur.len().min(b_cur.len());
        if a_cur[..n] != b_cur[..n] {
            return false;
        }
        a_cur = &a_cur[n..];
        b_cur = &b_cur[n..];
    }
}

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

/// 记录最近一次增量重解析影响的块区间，供虚拟滚动布局 O(log N) 局部修正估算高度。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockEditDelta {
    pub revision: u64,
    pub start_block: usize,
    pub old_len: usize,
    pub new_len: usize,
}

#[derive(Debug, Clone)]
pub struct Document {
    pub id: u64,
    pub path: Option<PathBuf>,
    pub virtual_title: Option<String>,
    pub buffer: TextBuffer,
    pub selection: Selection,
    pub selection_reversed: bool,
    pub dirty: bool,
    /// 每次正文变更/保存基线更新递增，用于校验异步写盘期间是否发生新编辑。
    pub edit_revision: u64,
    /// 最近一次增量解析对应的受影响块范围；全量重解析时置为 `None`。
    pub last_block_edit: Option<BlockEditDelta>,
    /// 磁盘文件已被外部删除或移走（仅在本地保留内存版本）。
    pub disk_missing: bool,
    /// 大文件两阶段加载期间为 `true`（仅载入首屏预览，保护文档不被截断写盘）。
    pub is_loading_full: bool,
    /// 大文件两阶段加载时的磁盘文件总字节数（用于顶部提示条展示进度信息）。
    pub loading_total_bytes: Option<u64>,
    /// 本地正文相对上次保存点是否存在未保存修改。
    local_dirty: bool,
    /// 进入 IME 组合前记录的 `(local_dirty, dirty)`，供取消空组合时还原脏标。
    composition_saved_dirty: Option<(bool, bool)>,
    /// 上次保存（或打开）时的内容快照：长度 + 哈希，用来判断是否已完全回退。
    saved_len: usize,
    saved_hash: u64,
    /// 上次读写磁盘时的文件版本，用来检测外部修改。
    disk_stamp: Option<DiskStamp>,
    /// 磁盘持久化格式元数据（编码/BOM 与换行符风格）。
    pub file_format: FileFormat,
    /// 外部磁盘已发生变化且与本地未保存修改产生冲突。
    pub external_conflict: bool,
    /// 用户是否已手动收起当前冲突横幅。
    pub conflict_banner_dismissed: bool,
    pub view_mode: ViewMode,
    pub blocks: Vec<MarkdownBlock>,
    /// 文档级引用式链接/图片定义映射（归一化小写标签 -> 目标 URL / `data:` URI）。
    pub link_defs: HashMap<String, String>,
    /// 文档级脚注定义元信息（归一化小写标签 -> 位置与预览）。
    pub footnote_defs: HashMap<String, FootnoteDefMeta>,
    /// 脚注归一化标签 -> 1-based 显示序号映射（供行内投影 O(1) 零分配查询）。
    pub footnote_ordinals: HashMap<String, usize>,
    pub outline: Vec<OutlineItem>,
    /// 大纲中当前处于折叠状态的标题起始字节偏移集合（随增量/全量解析自动维护）。
    pub outline_collapsed: HashSet<usize>,
    pub stats: DocumentStats,
    stats_stale: bool,
    stats_at: Option<Instant>,
}

impl Document {
    pub fn new(id: u64, content: &str, path: Option<PathBuf>) -> Self {
        let buffer = TextBuffer::from_text(content);
        let blocks = parse_blocks(&buffer);
        let link_defs = extract_link_defs(&blocks);
        let (footnote_defs, footnote_ordinals) = extract_footnote_defs(&buffer, &blocks);
        let outline = extract_outline(&blocks);
        let stats = compute_stats_buffer(&buffer);
        let saved_len = buffer.len_bytes();
        let saved_hash = if saved_len <= DIRTY_CHECK_MAX_BYTES {
            content_hash(&buffer)
        } else {
            0
        };
        Self {
            id,
            path,
            virtual_title: None,
            buffer,
            selection: Selection::collapsed(0),
            selection_reversed: false,
            dirty: false,
            edit_revision: 0,
            last_block_edit: None,
            disk_missing: false,
            is_loading_full: false,
            loading_total_bytes: None,
            local_dirty: false,
            composition_saved_dirty: None,
            saved_len,
            saved_hash,
            disk_stamp: None,
            file_format: FileFormat::default(),
            external_conflict: false,
            conflict_banner_dismissed: false,
            view_mode: ViewMode::LivePreview,
            blocks,
            link_defs,
            footnote_defs,
            footnote_ordinals,
            outline,
            outline_collapsed: HashSet::new(),
            stats,
            stats_stale: false,
            stats_at: Some(Instant::now()),
        }
    }

    /// 按归一化标签查询文档中的引用式链接/图片目标地址。
    pub fn resolve_ref_url(&self, label: &str) -> Option<&str> {
        if self.link_defs.is_empty() {
            return None;
        }
        let key = normalize_ref_label(label);
        self.link_defs.get(&key).map(String::as_str)
    }

    pub fn with_virtual_title(mut self, title: impl Into<String>) -> Self {
        self.virtual_title = Some(title.into());
        self
    }

    pub fn open_file(id: u64, path: &Path) -> std::io::Result<Self> {
        let bytes = fs::read(path)?;
        let (normalized, file_format) = decode_markdown_bytes_with_format(&bytes);
        let mut doc = Self::new(id, &normalized, Some(path.to_path_buf()));
        doc.file_format = file_format;
        doc.disk_stamp = disk_stamp(path);
        Ok(doc)
    }

    /// 两阶段流式打开：低于 `STAGED_OPEN_THRESHOLD_BYTES` 一次完整打开；
    /// 达到阈值的大文件先只读前 256KB 秒开首屏，再由调用方在后台补齐全文快照。
    pub fn open_file_staged(id: u64, path: &Path) -> std::io::Result<StagedOpenResult> {
        let mut file = fs::File::open(path)?;
        let meta = file.metadata()?;
        let total_bytes = meta.len();
        if total_bytes < STAGED_OPEN_THRESHOLD_BYTES {
            let mut bytes = Vec::with_capacity(total_bytes as usize);
            file.read_to_end(&mut bytes)?;
            let (normalized, file_format) = decode_markdown_bytes_with_format(&bytes);
            let mut doc = Self::new(id, &normalized, Some(path.to_path_buf()));
            doc.file_format = file_format;
            doc.disk_stamp = Some(DiskStamp {
                mtime: meta.modified().ok(),
                len: total_bytes,
            });
            return Ok(StagedOpenResult::Complete(doc));
        }

        let preview_cap = STAGED_OPEN_PREVIEW_BYTES.min(total_bytes as usize);
        let mut preview_buf = vec![0u8; preview_cap];
        let mut read_n = 0usize;
        while read_n < preview_cap {
            match file.read(&mut preview_buf[read_n..])? {
                0 => break,
                n => read_n += n,
            }
        }
        preview_buf.truncate(read_n);
        let safe_slice = trim_preview_bytes(&preview_buf);
        let (normalized, file_format) = decode_markdown_bytes_with_format(safe_slice);
        let mut doc = Self::new(id, &normalized, Some(path.to_path_buf()));
        doc.file_format = file_format;
        doc.is_loading_full = true;
        doc.loading_total_bytes = Some(total_bytes);
        doc.disk_stamp = Some(DiskStamp {
            mtime: meta.modified().ok(),
            len: total_bytes,
        });
        Ok(StagedOpenResult::Preview { doc, total_bytes })
    }

    /// 应用两阶段打开后台加载完成的完整文档快照（O(1) 字段交换，保留用户当前光标偏移）。
    pub fn finish_staged_load(&mut self, stamp: Option<DiskStamp>, snapshot: ParsedDiskSnapshot) {
        self.replace_with_disk_snapshot(snapshot);
        if stamp.is_some() {
            self.disk_stamp = stamp;
        }
        self.is_loading_full = false;
        self.loading_total_bytes = None;
    }

    pub fn save(&mut self) -> std::io::Result<()> {
        if self.is_loading_full {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "大文件全文仍在后台加载中，暂禁止保存以避免截断内容",
            ));
        }
        // 写盘前先提交活跃的 IME 组合文本，避免将未提交的临时态连同脏状态写入磁盘。
        if self.is_composing() {
            self.commit_current_preedit();
        }
        let Some(path) = self.path.as_ref() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "document has no file path",
            ));
        };
        let stamp = save_rope_to_disk(path, self.buffer.rope(), self.file_format)?;
        // 立刻记下写入后的版本，自动保存/手动保存都不会被当成外部修改。
        self.disk_stamp = Some(stamp);
        self.mark_saved();
        Ok(())
    }

    /// 构造异步流式写盘快照（主线程仅做 O(1) Rope 引用计数克隆）。
    pub fn prepare_async_save(&self) -> Option<AsyncSavePayload> {
        if self.is_loading_full {
            return None;
        }
        let path = self.path.clone()?;
        let saved_len = self.buffer.len_bytes();
        let saved_hash = if saved_len <= DIRTY_CHECK_MAX_BYTES {
            content_hash(&self.buffer)
        } else {
            0
        };
        Some(AsyncSavePayload {
            revision: self.edit_revision,
            path,
            rope: self.buffer.rope_snapshot(),
            saved_len,
            saved_hash,
            file_format: self.file_format,
        })
    }

    /// 异步写盘完成后在主线程提交状态；若写盘期间发生过新编辑，保留未保存标记。
    pub fn finish_async_save(
        &mut self,
        payload_revision: u64,
        saved_len: usize,
        saved_hash: u64,
        stamp: Option<DiskStamp>,
    ) {
        self.disk_stamp = stamp;
        self.saved_len = saved_len;
        self.saved_hash = saved_hash;
        self.disk_missing = false;
        self.external_conflict = false;
        self.conflict_banner_dismissed = false;
        if self.edit_revision == payload_revision {
            self.local_dirty = false;
            self.dirty = false;
        } else {
            self.local_dirty = true;
            self.dirty = true;
        }
    }

    /// 提取供后台线程执行的磁盘探针参数；无关联路径时返回 `None`。
    /// 返回后台外部变更探测所需参数；未命名或正处于两阶段预览加载期时返回 `None`。
    pub fn disk_probe_args(&self) -> Option<(PathBuf, Option<DiskStamp>, bool)> {
        if self.is_loading_full {
            return None;
        }
        self.path
            .as_ref()
            .map(|p| (p.clone(), self.disk_stamp, self.disk_missing))
    }

    /// 将后台探测到的磁盘状态合并进内存文档（纯内存操作，零 I/O）。
    pub fn apply_disk_probe(&mut self, probe: DiskProbeResult) -> ReloadOutcome {
        if self.path.is_none() {
            return ReloadOutcome::NoFile;
        }
        match probe {
            DiskProbeResult::Missing => {
                if !self.disk_missing {
                    self.disk_missing = true;
                    self.dirty = true;
                    return ReloadOutcome::Missing;
                }
                ReloadOutcome::Unchanged
            }
            DiskProbeResult::Unchanged => ReloadOutcome::Unchanged,
            DiskProbeResult::Changed { stamp, snapshot } => {
                let was_missing = self.disk_missing;
                // 先记下读取前的版本：若读取期间文件又被改写，下一轮仍能检测到。
                self.disk_stamp = Some(stamp);
                self.disk_missing = false;
                if rope_equals_rope(self.buffer.rope(), snapshot.buffer.rope()) {
                    self.file_format = snapshot.file_format;
                    self.mark_saved();
                    return if was_missing {
                        ReloadOutcome::Restored
                    } else {
                        ReloadOutcome::Unchanged
                    };
                }
                if self.local_dirty {
                    self.external_conflict = true;
                    self.conflict_banner_dismissed = false;
                    self.dirty = true;
                    return ReloadOutcome::Conflict;
                }
                self.replace_with_disk_snapshot(*snapshot);
                ReloadOutcome::Reloaded
            }
        }
    }

    /// 检测磁盘文件是否被其他程序改写或删除，必要时重载或标记缺失。
    /// 本地存在未保存修改时绝不覆盖，只报告 `Conflict`。
    pub fn reload_if_changed(&mut self) -> ReloadOutcome {
        let Some((path, known_stamp, was_missing)) = self.disk_probe_args() else {
            return ReloadOutcome::NoFile;
        };
        let probe = probe_external_file_change(&path, known_stamp, was_missing);
        self.apply_disk_probe(probe)
    }

    /// 强制用磁盘快照覆盖当前内存版本（供用户解决外部冲突时选择“重载磁盘版本”调用）。
    pub fn force_replace_with_disk_snapshot(
        &mut self,
        stamp: Option<DiskStamp>,
        snapshot: ParsedDiskSnapshot,
    ) {
        self.disk_stamp = stamp;
        self.disk_missing = false;
        self.replace_with_disk_snapshot(snapshot);
    }

    /// 用后台已预解析的磁盘快照 O(1) 替换当前文档：零主线程重解析，尽可能保住光标位置。
    fn replace_with_disk_snapshot(&mut self, snapshot: ParsedDiskSnapshot) {
        let cursor = self.selection.head;
        self.buffer = snapshot.buffer;
        let clamped = self.buffer.clamp_byte_to_char_boundary(cursor);
        self.selection = Selection::collapsed(clamped);
        self.selection_reversed = false;
        self.blocks = snapshot.blocks;
        self.link_defs = snapshot.link_defs;
        self.footnote_defs = snapshot.footnote_defs;
        self.footnote_ordinals = snapshot.footnote_ordinals;
        self.outline = snapshot.outline;
        self.outline_collapsed.clear();
        self.stats = snapshot.stats;
        self.stats_stale = false;
        self.stats_at = Some(Instant::now());
        self.saved_len = snapshot.saved_len;
        self.saved_hash = snapshot.saved_hash;
        self.file_format = snapshot.file_format;
        self.local_dirty = false;
        self.composition_saved_dirty = None;
        self.disk_missing = false;
        self.external_conflict = false;
        self.conflict_banner_dismissed = false;
        self.dirty = false;
        self.last_block_edit = None;
        self.edit_revision = self.edit_revision.wrapping_add(1);
    }

    /// 记录当前内容为已保存状态（写完盘或刚打开文件时调用）。
    fn mark_saved(&mut self) {
        self.saved_len = self.buffer.len_bytes();
        self.saved_hash = if self.saved_len <= DIRTY_CHECK_MAX_BYTES {
            content_hash(&self.buffer)
        } else {
            0
        };
        self.local_dirty = false;
        self.composition_saved_dirty = None;
        self.disk_missing = false;
        self.external_conflict = false;
        self.conflict_banner_dismissed = false;
        self.dirty = false;
    }

    /// Hot Exit 恢复：把当前内容视为「相对磁盘原文尚未保存的草稿」。
    ///
    /// `disk_text` 为草稿对应的磁盘原文（读取失败或为未命名文档时传 `None`），
    /// 用它重建保存基线，使得用户把草稿改回原文后脏标记能正确清除；
    /// 无基线时保存点置为空文档，草稿必然显示为未保存。
    pub fn restore_unsaved_draft(&mut self, disk_text: Option<&str>) {
        let baseline = disk_text.map(TextBuffer::from_text);
        match baseline {
            Some(base) => {
                self.saved_len = base.len_bytes();
                self.saved_hash = if self.saved_len <= DIRTY_CHECK_MAX_BYTES {
                    content_hash(&base)
                } else {
                    0
                };
            }
            None => {
                self.saved_len = usize::MAX;
                self.saved_hash = 0;
            }
        }
        self.composition_saved_dirty = None;
        self.edit_revision = self.edit_revision.wrapping_add(1);
        // 草稿与基线完全相同则无需标脏。
        let same = disk_text.is_some()
            && self.saved_len == self.buffer.len_bytes()
            && self.saved_len <= DIRTY_CHECK_MAX_BYTES
            && content_hash(&self.buffer) == self.saved_hash;
        self.local_dirty = !same;
        self.dirty = self.local_dirty || self.disk_missing || self.external_conflict;
    }

    /// 内容变化后刷新未保存标记。
    /// 长度先回到保存点的长度时再比对哈希，能识别「全部改回原样」的情形
    /// （逐字删回、撤销/重做回到保存点都不再算未保存）。
    /// 若磁盘文件当前缺失或存在外部冲突，则总体 `dirty` 仍保持为 true。
    fn mark_modified(&mut self) {
        self.edit_revision = self.edit_revision.wrapping_add(1);
        let reverted = self.saved_len == self.buffer.len_bytes()
            && self.saved_len <= DIRTY_CHECK_MAX_BYTES
            && content_hash(&self.buffer) == self.saved_hash;
        self.local_dirty = !reverted;
        self.dirty = self.local_dirty || self.disk_missing || self.external_conflict;
    }

    pub fn save_as(&mut self, path: PathBuf) -> std::io::Result<()> {
        self.path = Some(path);
        self.save()
    }

    /// 最近一次读写磁盘时记录的文件字节数（Hot Exit 草稿元信息使用）。
    pub fn disk_len(&self) -> Option<u64> {
        self.disk_stamp.map(|s| s.len)
    }

    pub fn title(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(|s| s.to_string())
            .or_else(|| self.virtual_title.clone())
            .unwrap_or_else(|| "Untitled.md".to_string())
    }

    pub fn cursor_byte(&self) -> usize {
        self.selection.head
    }

    pub fn cursor_line(&self) -> usize {
        self.buffer.byte_to_line(self.selection.head)
    }

    pub fn active_block_index(&self) -> Option<usize> {
        let line = self.cursor_line();
        // `blocks` is ordered by `line_range`, so binary search instead of scanning
        // thousands of blocks on every frame of very large documents.
        let ix = self.blocks.partition_point(|b| b.line_range.end <= line);
        self.blocks
            .get(ix)
            .filter(|b| line >= b.line_range.start)
            .map(|_| ix)
    }

    pub fn active_outline(&self) -> Option<usize> {
        active_outline_index(&self.outline, self.cursor_byte())
    }

    /// 切换指定标题字节偏移的大纲折叠状态，返回切换后的状态（`true` 表示已折叠）。
    pub fn toggle_outline_collapsed(&mut self, byte_offset: usize) -> bool {
        if self.outline_collapsed.remove(&byte_offset) {
            false
        } else {
            self.outline_collapsed.insert(byte_offset);
            true
        }
    }

    /// 折叠当前大纲中所有拥有子标题的父级标题。
    pub fn collapse_all_outline(&mut self) {
        self.outline_collapsed.clear();
        for (ix, item) in self.outline.iter().enumerate() {
            if self
                .outline
                .get(ix + 1)
                .is_some_and(|next| next.level > item.level)
            {
                self.outline_collapsed.insert(item.byte_offset);
            }
        }
    }

    /// 展开全部已折叠的大纲标题。
    pub fn expand_all_outline(&mut self) {
        self.outline_collapsed.clear();
    }

    pub fn reparse(&mut self) {
        let old_outline = std::mem::take(&mut self.outline);
        self.blocks = parse_blocks(&self.buffer);
        self.link_defs = extract_link_defs(&self.blocks);
        let (fn_defs, fn_ordinals) = extract_footnote_defs(&self.buffer, &self.blocks);
        self.footnote_defs = fn_defs;
        self.footnote_ordinals = fn_ordinals;
        self.outline = extract_outline(&self.blocks);
        remap_collapsed_offsets(&mut self.outline_collapsed, &old_outline, &self.outline);
        self.last_block_edit = None;
        self.stats_stale = true;
        self.refresh_stats_if_due(false);
    }

    /// 定位一次编辑实际影响到的块区间：向前回退 1 块（覆盖表格表头等跨块情形），
    /// 向后多取 1 块（覆盖新增/删除块边界时的合并）。
    fn reparse_region_for(&self, range: &Range<usize>) -> Option<ReparseRegion> {
        let len = self.blocks.len();
        if len == 0 {
            return None;
        }
        let start_line = self.buffer.byte_to_line(range.start);
        let end_line = self.buffer.byte_to_line(range.end);
        let first = self
            .blocks
            .partition_point(|b| b.line_range.end <= start_line);
        let last = self
            .blocks
            .partition_point(|b| b.line_range.end <= end_line);
        let mut first_block = first.saturating_sub(1).min(len - 1);
        let mut last_block = last.saturating_add(1).min(len - 1);
        if last_block < first_block {
            return None;
        }
        // Callout 跨连续 `>` 行消费，脚注定义跨缩进续行消费，列表内缩进围栏代码块依赖上方 ListItem 上下文：
        // 遇到相邻引用/Callout/脚注/列表上下文时将重解析边界扩展至整个连续语义组，避免合并或拆分漏判。
        while first_block > 0
            && matches!(
                self.blocks[first_block].kind,
                BlockKind::Blockquote { .. } | BlockKind::Callout { .. }
            )
            && matches!(
                self.blocks[first_block - 1].kind,
                BlockKind::Blockquote { .. } | BlockKind::Callout { .. }
            )
        {
            first_block -= 1;
        }
        while last_block + 1 < len
            && matches!(
                self.blocks[last_block].kind,
                BlockKind::Blockquote { .. } | BlockKind::Callout { .. }
            )
            && matches!(
                self.blocks[last_block + 1].kind,
                BlockKind::Blockquote { .. } | BlockKind::Callout { .. }
            )
        {
            last_block += 1;
        }
        // 列表项与紧随空行后的缩进代码块可能耦合，往前多看 1 块即可覆盖 `ListItem + BlankLine + CodeBlock`。
        if first_block > 0
            && matches!(self.blocks[first_block].kind, BlockKind::BlankLine)
            && matches!(
                self.blocks[first_block - 1].kind,
                BlockKind::ListItem { .. }
            )
        {
            first_block -= 1;
        }
        let scan_start_line = self.blocks[first_block].line_range.start;
        // HTML 块的边界靠向前探测 400 行（`detect_html_block_end_from_line`）来确定，
        // 编辑可能让一个更早的块“向后吃进”新区间，所以要把探测窗口内的 HTML 块
        // 一并纳入重解析范围。
        const HTML_LOOKAHEAD_LINES: usize = 400;
        let floor_line = scan_start_line.saturating_sub(HTML_LOOKAHEAD_LINES);
        let window_start = self
            .blocks
            .partition_point(|b| b.line_range.end <= floor_line);
        for (ix, block) in self
            .blocks
            .iter()
            .enumerate()
            .skip(window_start)
            .take(first_block - window_start)
        {
            if matches!(block.kind, BlockKind::HtmlBlock { .. }) {
                first_block = ix;
                break;
            }
        }
        Some(ReparseRegion {
            scan_start_line: self.blocks[first_block].line_range.start,
            scan_end_line: self.blocks[last_block].line_range.end,
            first_block,
            last_block,
        })
    }

    /// 只重解析受影响的块，其余块原地平移且增量维护大纲。凡是可能超出区间的情形都回退到全量解析。
    fn reparse_incremental(
        &mut self,
        region: ReparseRegion,
        edit_range: Range<usize>,
        old_lines: usize,
        old_bytes: usize,
    ) {
        let line_delta = self.buffer.len_lines() as isize - old_lines as isize;
        let byte_delta = self.buffer.len_bytes() as isize - old_bytes as isize;
        let new_end_line = ((region.scan_end_line as isize + line_delta).max(0) as usize)
            .min(self.buffer.len_lines());
        let (mut fresh, hit_limit) =
            parse_blocks_range(&self.buffer, region.scan_start_line, new_end_line);
        let covers_region = fresh.first().map(|b| b.line_range.start)
            == Some(region.scan_start_line)
            && fresh.last().map(|b| b.line_range.end) == Some(new_end_line);
        if hit_limit || fresh.is_empty() || !covers_region {
            self.reparse();
            return;
        }

        let old_span = region.last_block + 1 - region.first_block;
        let fresh_len = fresh.len();
        let block_delta = fresh_len as isize - old_span as isize;
        for (rel_ix, block) in fresh.iter_mut().enumerate() {
            block.id = region.first_block + rel_ix;
        }

        // 先增量更新大纲（只解析局部新块，彻底避免每次打字重解析整篇文档的所有 HTML 块）
        update_outline_incremental(
            &mut self.outline,
            region.first_block,
            region.last_block,
            &fresh,
            block_delta,
            line_delta,
            byte_delta,
        );
        if !self.outline_collapsed.is_empty() {
            shift_collapsed_offsets(&mut self.outline_collapsed, edit_range, byte_delta);
            // 剔除已不存在于最新大纲中的陈旧偏移，防止后续新标题恰好落到该偏移时误折叠。
            self.outline_collapsed.retain(|off| {
                self.outline
                    .binary_search_by_key(off, |item| item.byte_offset)
                    .is_ok()
            });
        }

        let link_defs_touched = self.blocks[region.first_block..=region.last_block]
            .iter()
            .any(|b| matches!(b.kind, BlockKind::LinkDef { .. }))
            || fresh
                .iter()
                .any(|b| matches!(b.kind, BlockKind::LinkDef { .. }));
        let footnote_defs_touched = self.blocks[region.first_block..=region.last_block]
            .iter()
            .any(|b| matches!(b.kind, BlockKind::FootnoteDef { .. }))
            || fresh
                .iter()
                .any(|b| matches!(b.kind, BlockKind::FootnoteDef { .. }));

        let tail_start = region.first_block + fresh_len;
        if fresh_len == old_span {
            // 高频快路径：块数量未变时原地覆写，零 Vec 分配、零内存大块搬移
            for (rel_ix, block) in fresh.into_iter().enumerate() {
                self.blocks[region.first_block + rel_ix] = block;
            }
            if line_delta != 0 || byte_delta != 0 {
                for block in &mut self.blocks[tail_start..] {
                    if line_delta != 0 {
                        block.line_range = shift_range(&block.line_range, line_delta);
                    }
                    if byte_delta != 0 {
                        shift_block_offsets(block, byte_delta);
                    }
                }
            }
        } else {
            // 块数量变化时原地 splice 一次，并同步修正后半段块偏移与块 id
            self.blocks
                .splice(region.first_block..=region.last_block, fresh);
            for (rel_ix, block) in self.blocks[tail_start..].iter_mut().enumerate() {
                block.id = tail_start + rel_ix;
                if line_delta != 0 {
                    block.line_range = shift_range(&block.line_range, line_delta);
                }
                if byte_delta != 0 {
                    shift_block_offsets(block, byte_delta);
                }
            }
        }

        if link_defs_touched {
            self.link_defs = extract_link_defs(&self.blocks);
        }
        if footnote_defs_touched {
            let (fn_defs, fn_ordinals) = extract_footnote_defs(&self.buffer, &self.blocks);
            self.footnote_defs = fn_defs;
            self.footnote_ordinals = fn_ordinals;
        } else if !self.footnote_defs.is_empty()
            && (block_delta != 0 || line_delta != 0 || byte_delta != 0)
        {
            for meta in self.footnote_defs.values_mut() {
                if meta.block_ix > region.last_block {
                    meta.block_ix = (meta.block_ix as isize + block_delta).max(0) as usize;
                    meta.line_idx = (meta.line_idx as isize + line_delta).max(0) as usize;
                    meta.byte_offset = (meta.byte_offset as isize + byte_delta).max(0) as usize;
                }
            }
        }

        self.last_block_edit = Some(BlockEditDelta {
            revision: self.edit_revision,
            start_block: region.first_block,
            old_len: old_span,
            new_len: fresh_len,
        });
        self.stats_stale = true;
        self.refresh_stats_if_due(false);
    }

    /// Recomputes word/character counts if the document changed since the last pass.
    /// `force` bypasses the throttle (open / save / explicit refresh).
    pub fn refresh_stats_if_due(&mut self, force: bool) {
        if !self.stats_stale {
            return;
        }
        if !force && self.buffer.len_bytes() >= STATS_ASYNC_THRESHOLD_BYTES {
            // 超出阈值的编辑态统计交由后台线程异步计算，避免阻塞 UI 渲染/输入帧。
            return;
        }
        let now = Instant::now();
        let due = self
            .stats_at
            .is_none_or(|at| now.duration_since(at) >= STATS_MIN_INTERVAL);
        if !(force || due) {
            return;
        }
        self.stats = compute_stats_buffer(&self.buffer);
        self.stats_stale = false;
        self.stats_at = Some(now);
    }

    /// 是否需要改为后台异步计算字数统计（超过阈值且当前统计已过期）。
    pub fn should_compute_stats_async(&self) -> bool {
        self.stats_stale && self.buffer.len_bytes() >= STATS_ASYNC_THRESHOLD_BYTES
    }

    /// 为后台字数统计构造 `(edit_revision, Rope)` 零拷贝快照。
    pub fn prepare_async_stats(&self) -> Option<(u64, ropey::Rope)> {
        if self.stats_stale {
            Some((self.edit_revision, self.buffer.rope_snapshot()))
        } else {
            None
        }
    }

    /// 写回后台异步字数统计结果；若期间文档已有更新的编辑版本，则忽略旧结果。
    pub fn apply_async_stats(&mut self, revision: u64, stats: DocumentStats) -> bool {
        if revision != self.edit_revision {
            return false;
        }
        self.stats = stats;
        self.stats_stale = false;
        self.stats_at = Some(Instant::now());
        true
    }

    /// `true` while `stats` is older than the buffer contents (waiting for the throttle window).
    pub fn stats_are_stale(&self) -> bool {
        self.stats_stale
    }

    pub fn replace_range(&mut self, range: Range<usize>, new_text: &str, coalesce: CoalesceKind) {
        let _ = self.replace_range_inner(range, new_text, coalesce);
    }

    /// 执行底层范围替换与增量重解析；返回本次 `apply_edit` 是否压入了新的撤销记录。
    fn replace_range_inner(
        &mut self,
        range: Range<usize>,
        new_text: &str,
        coalesce: CoalesceKind,
    ) -> bool {
        if self.is_loading_full {
            // 全文仍在后台加载中：禁止改动预览文本，防止编辑丢失或截断原文件。
            return false;
        }
        // 既有编辑入口保护：进入直接编辑前先提交活跃的 IME 预编辑，防止 composition 偏移与缓冲脱节。
        if self.is_composing() {
            self.commit_current_preedit();
        }
        let normalized = if new_text.contains("\r\n") {
            // 循环替换以消除 `\r\r\n` 这类嵌套 CRLF 残留，保证进入 buffer 的文本不含 CRLF。
            let mut text = new_text.replace("\r\n", "\n");
            while text.contains("\r\n") {
                text = text.replace("\r\n", "\n");
            }
            Cow::Owned(text)
        } else {
            Cow::Borrowed(new_text)
        };
        let old_lines = self.buffer.len_lines();
        let old_bytes = self.buffer.len_bytes();
        let edit_range = self.buffer.clamp_range_to_char_boundary(range.clone());
        let region = self.reparse_region_for(&range);
        let did_change = self.buffer.slice_string(edit_range.clone()) != normalized.as_ref();
        let undo_before = self.buffer.undo_len();
        let after =
            self.buffer
                .apply_edit(range, normalized.as_ref(), self.selection.clone(), coalesce);
        let pushed_undo = self.buffer.undo_len() > undo_before;
        self.selection = after;
        self.selection_reversed = false;
        self.mark_modified();
        let shift_range = if did_change { edit_range.clone() } else { 0..0 };
        let is_full_replace =
            did_change && old_bytes > 0 && edit_range.start == 0 && edit_range.end == old_bytes;
        match region {
            Some(region) if !is_full_replace => {
                self.reparse_incremental(region, shift_range, old_lines, old_bytes)
            }
            _ => self.reparse(),
        }
        pushed_undo
    }

    pub fn insert_text(&mut self, text: &str) {
        let range = self.selection.range();
        let coalesce = if range.is_empty() && text.chars().count() == 1 && !text.contains('\n') {
            CoalesceKind::InsertWord
        } else {
            CoalesceKind::None
        };
        self.replace_range(range, text, coalesce);
    }

    pub fn backspace(&mut self) {
        let range = self.selection.range();
        if !range.is_empty() {
            self.replace_range(range, "", CoalesceKind::None);
            return;
        }
        let head = self.selection.head;
        if head == 0 {
            return;
        }
        if self.try_smart_backspace_pair() {
            return;
        }
        // 在实时预览模式下，位于块前缀末尾按退格将剥离任务复选框、降低缩进/引用层级或清空前缀。
        if self.try_smart_backspace_prefix() {
            return;
        }
        let prev = self.buffer.prev_grapheme(head);
        self.replace_range(prev..head, "", CoalesceKind::DeleteBackward);
    }

    pub fn delete_forward(&mut self) {
        let range = self.selection.range();
        if !range.is_empty() {
            self.replace_range(range, "", CoalesceKind::None);
            return;
        }
        let head = self.selection.head;
        if head >= self.buffer.len_bytes() {
            return;
        }
        let next = self.buffer.next_grapheme(head);
        self.replace_range(head..next, "", CoalesceKind::None);
    }

    pub fn is_composing(&self) -> bool {
        self.buffer.composition().is_some()
    }

    pub fn composition_range(&self) -> Option<Range<usize>> {
        self.buffer.composition_range()
    }

    /// 更新 IME 预编辑文本（不压入 Undo 栈、不清空 Redo 栈、不污染 dirty 标志）。
    /// 返回当前活跃的组合字节区间；若组合已结束/取消则返回 `None`。
    pub fn update_composition(
        &mut self,
        target_range: Option<Range<usize>>,
        preedit: &str,
    ) -> Option<Range<usize>> {
        if self.is_loading_full {
            return None;
        }
        let normalized = if preedit.contains('\r') {
            Cow::Owned(preedit.replace("\r\n", "\n").replace('\r', "\n"))
        } else {
            Cow::Borrowed(preedit)
        };
        let preedit_str = normalized.as_ref();

        // 若已在组合中但 OS 传入了组合区之外的新目标区间，先提交旧组合。
        if let (Some(req), Some(cur)) = (target_range.as_ref(), self.buffer.composition_range())
            && *req != cur
        {
            self.commit_current_preedit();
        }

        // 已在组合中且新预编辑为空：视原选区是否为空决定无痕回滚还是单次删除入栈。
        if preedit_str.is_empty() && self.buffer.composition().is_some() {
            let orig_non_empty = self
                .buffer
                .composition()
                .is_some_and(|c| !c.original_text.is_empty());
            if orig_non_empty {
                self.commit_composition(None, "", CoalesceKind::None);
            } else {
                let old_lines = self.buffer.len_lines();
                let old_bytes = self.buffer.len_bytes();
                let comp_range = self.buffer.composition_range();
                let region = comp_range.as_ref().and_then(|r| self.reparse_region_for(r));
                if let Some(session) = self.buffer.take_and_restore_composition() {
                    self.selection = session.before_selection;
                    self.selection_reversed = self.selection.head < self.selection.anchor;
                    if let Some((saved_local, saved_dirty)) = self.composition_saved_dirty.take() {
                        self.local_dirty = saved_local;
                        self.dirty = saved_dirty || self.disk_missing || self.external_conflict;
                    }
                    match region {
                        Some(region) => self.reparse_incremental(
                            region,
                            comp_range.unwrap_or(0..0),
                            old_lines,
                            old_bytes,
                        ),
                        None => self.reparse(),
                    }
                }
            }
            return None;
        }

        let range = target_range
            .or_else(|| self.buffer.composition_range())
            .unwrap_or_else(|| self.selection.range());
        if preedit_str.is_empty() && range.is_empty() {
            return None;
        }

        if !self.is_composing() {
            self.composition_saved_dirty = Some((self.local_dirty, self.dirty));
        }

        let old_lines = self.buffer.len_lines();
        let old_bytes = self.buffer.len_bytes();
        let region = self.reparse_region_for(&range);
        let (replaced_range, new_range) =
            self.buffer
                .update_composition_raw(range, preedit_str, self.selection.clone());
        self.selection = Selection::collapsed(new_range.end);
        self.selection_reversed = false;
        match region {
            Some(region) => self.reparse_incremental(region, replaced_range, old_lines, old_bytes),
            None => self.reparse(),
        }
        Some(new_range)
    }

    /// 上屏提交 IME 组合文本：先还原组合前文本，再一次性写入单条纯净 Undo 记录。
    pub fn commit_composition(
        &mut self,
        target_range: Option<Range<usize>>,
        committed: &str,
        coalesce: CoalesceKind,
    ) {
        if self.is_loading_full {
            return;
        }
        let matches_active = match (target_range.as_ref(), self.buffer.composition_range()) {
            (_, None) => false,
            (None, Some(_)) => true,
            (Some(req), Some(cur)) => *req == cur,
        };
        if !matches_active {
            if self.is_composing() {
                self.commit_current_preedit();
            }
            let range = target_range.unwrap_or_else(|| self.selection.range());
            self.replace_range(range, committed, coalesce);
            return;
        }

        let old_lines = self.buffer.len_lines();
        let old_bytes = self.buffer.len_bytes();
        let cur_range = self.buffer.composition_range().unwrap_or(0..0);
        let region = self.reparse_region_for(&cur_range);
        let saved_dirty = self.composition_saved_dirty.take();
        let Some(session) = self.buffer.take_and_restore_composition() else {
            return;
        };
        self.selection = session.before_selection.clone();
        self.selection_reversed = self.selection.head < self.selection.anchor;

        if committed == session.original_text {
            if let Some((ld, d)) = saved_dirty {
                self.local_dirty = ld;
                self.dirty = d || self.disk_missing || self.external_conflict;
            }
            match region {
                Some(region) => self.reparse_incremental(region, cur_range, old_lines, old_bytes),
                None => self.reparse(),
            }
            return;
        }

        let orig_range = session.start..(session.start + session.original_text.len());
        self.replace_range(orig_range, committed, coalesce);
    }

    /// 若当前处于 IME 组合态，将当前可见预编辑内容作为单次编辑提交并结束组合。
    pub fn commit_current_preedit(&mut self) {
        let Some(cur_range) = self.buffer.composition_range() else {
            return;
        };
        let preedit = self.buffer.slice_string(cur_range);
        if preedit.is_empty() {
            let _ = self.update_composition(None, "");
        } else {
            self.commit_composition(None, &preedit, CoalesceKind::None);
        }
    }

    /// 向左删除一个词（`Alt+Backspace` / `Ctrl+Backspace`）。
    pub fn delete_word_backward(&mut self) {
        self.commit_current_preedit();
        let range = self.selection.range();
        if !range.is_empty() {
            self.replace_range(range, "", CoalesceKind::None);
            return;
        }
        let head = self.selection.head;
        if head == 0 {
            return;
        }
        let prev = self.buffer.prev_word(head);
        if prev < head {
            self.replace_range(prev..head, "", CoalesceKind::None);
        }
    }

    /// 删除光标至当前逻辑行首的全部内容（macOS `Cmd+Backspace`）。
    pub fn delete_to_line_start(&mut self) {
        self.commit_current_preedit();
        let range = self.selection.range();
        if !range.is_empty() {
            self.replace_range(range, "", CoalesceKind::None);
            return;
        }
        let head = self.selection.head;
        let line_start = self.buffer.line_byte_range(self.cursor_line()).start;
        if head > line_start {
            self.replace_range(line_start..head, "", CoalesceKind::None);
        }
    }

    pub fn undo(&mut self) -> bool {
        self.commit_current_preedit();
        let old_lines = self.buffer.len_lines();
        let old_bytes = self.buffer.len_bytes();
        let undo_range = self.buffer.peek_undo_range();
        let region = undo_range.as_ref().and_then(|r| self.reparse_region_for(r));
        if let Some(sel) = self.buffer.undo() {
            self.selection = sel;
            self.selection_reversed = self.selection.head < self.selection.anchor;
            self.mark_modified();
            let is_full_replace = old_bytes > 0
                && undo_range
                    .as_ref()
                    .is_some_and(|r| r.start == 0 && r.end == old_bytes);
            match region {
                Some(region) if !is_full_replace => self.reparse_incremental(
                    region,
                    undo_range.unwrap_or(0..0),
                    old_lines,
                    old_bytes,
                ),
                _ => self.reparse(),
            }
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        self.commit_current_preedit();
        let old_lines = self.buffer.len_lines();
        let old_bytes = self.buffer.len_bytes();
        let redo_range = self.buffer.peek_redo_range();
        let region = redo_range.as_ref().and_then(|r| self.reparse_region_for(r));
        if let Some(sel) = self.buffer.redo() {
            self.selection = sel;
            self.selection_reversed = self.selection.head < self.selection.anchor;
            self.mark_modified();
            let is_full_replace = old_bytes > 0
                && redo_range
                    .as_ref()
                    .is_some_and(|r| r.start == 0 && r.end == old_bytes);
            match region {
                Some(region) if !is_full_replace => self.reparse_incremental(
                    region,
                    redo_range.unwrap_or(0..0),
                    old_lines,
                    old_bytes,
                ),
                _ => self.reparse(),
            }
            true
        } else {
            false
        }
    }

    pub fn set_cursor(&mut self, offset: usize, extend_selection: bool) {
        let clamped = self.buffer.clamp_byte_to_char_boundary(offset);
        if extend_selection {
            self.selection.head = clamped;
            self.selection_reversed = self.selection.head < self.selection.anchor;
        } else {
            self.selection = Selection::collapsed(clamped);
            self.selection_reversed = false;
        }
    }

    pub fn select_all(&mut self) {
        self.selection = Selection::new(0, self.buffer.len_bytes());
        self.selection_reversed = false;
    }

    pub fn toggle_view_mode(&mut self) {
        self.view_mode = match self.view_mode {
            ViewMode::LivePreview => ViewMode::Source,
            ViewMode::Source => ViewMode::LivePreview,
        };
    }

    /// 智能回车：支持围栏自动闭合、代码块缩进继承、列表/引用续行以及空列表/空引用逐级退出。
    pub fn smart_enter(&mut self) {
        crate::smart_edit::smart_enter_impl(self);
    }

    /// 替换指定范围并设置精确的目标选区，统一走增量重解析，避免大文档格式化操作退化为全量解析。
    /// 若本次调用确实产生了文本变更并压入新的撤销记录，同时将钳位后的目标选区回写到该记录的
    /// `after_selection`，保证 `undo() -> redo()` 后完整恢复选区与远端光标位置。
    pub fn replace_range_with_selection(
        &mut self,
        range: Range<usize>,
        new_text: &str,
        next_selection: Selection,
    ) {
        if self.is_loading_full {
            return;
        }
        let pushed_undo = self.replace_range_inner(range, new_text, CoalesceKind::None);
        let max_bytes = self.buffer.len_bytes();
        let anchor = self
            .buffer
            .clamp_byte_to_char_boundary(next_selection.anchor.min(max_bytes));
        let head = self
            .buffer
            .clamp_byte_to_char_boundary(next_selection.head.min(max_bytes));
        self.selection = Selection::new(anchor, head);
        self.selection_reversed = self.selection.head < self.selection.anchor;
        if pushed_undo {
            self.buffer
                .set_last_undo_after_selection(self.selection.clone());
        }
    }

    /// Toggles `[ ]` <-> `[x]` at the task list item block index.
    pub fn toggle_task_block(&mut self, block_index: usize) -> bool {
        if self.is_loading_full {
            return false;
        }
        let Some(block) = self.blocks.get(block_index).cloned() else {
            return false;
        };
        if let BlockKind::ListItem {
            task: Some(checked),
            checkbox_range: Some(cb_range),
            ..
        } = block.kind
        {
            let replacement = if checked { "[ ]" } else { "[x]" };
            let saved_sel = self.selection.clone();
            self.replace_range_with_selection(cb_range, replacement, saved_sel);
            true
        } else {
            false
        }
    }

    /// Wraps or unwraps the active selection (or inserts delimiters around caret) for Typora shortcuts.
    pub fn toggle_inline_wrap(&mut self, marker: &str) {
        if self.is_loading_full {
            return;
        }
        let range = self.selection.range();
        let mlen = marker.len();
        if range.is_empty() {
            let pos = range.start;
            let insert = format!("{marker}{marker}");
            self.replace_range_with_selection(pos..pos, &insert, Selection::collapsed(pos + mlen));
            return;
        }

        let selected = self.buffer.slice_string(range.clone());
        if selected.starts_with(marker) && selected.ends_with(marker) && selected.len() >= mlen * 2
        {
            let inner = selected[mlen..selected.len() - mlen].to_string();
            let new_end = range.start + inner.len();
            self.replace_range_with_selection(
                range.clone(),
                &inner,
                Selection::new(range.start, new_end),
            );
            return;
        }

        // Check surrounding text
        if range.start >= mlen && range.end + mlen <= self.buffer.len_bytes() {
            let before = self.buffer.slice_string((range.start - mlen)..range.start);
            let after = self.buffer.slice_string(range.end..(range.end + mlen));
            if before == marker && after == marker {
                let outer = (range.start - mlen)..(range.end + mlen);
                let new_start = range.start - mlen;
                let new_end = new_start + selected.len();
                self.replace_range_with_selection(
                    outer,
                    &selected,
                    Selection::new(new_start, new_end),
                );
                return;
            }
        }

        let wrapped = format!("{marker}{selected}{marker}");
        let new_start = range.start + mlen;
        let new_end = new_start + selected.len();
        self.replace_range_with_selection(range, &wrapped, Selection::new(new_start, new_end));
    }

    pub fn insert_link(&mut self) {
        if self.is_loading_full {
            return;
        }
        let range = self.selection.range();
        let selected = self.buffer.slice_string(range.clone());
        let label = if selected.is_empty() {
            "link text".to_string()
        } else {
            selected
        };
        let snippet = format!("[{label}](https://)");
        let url_start = range.start + label.len() + 3;
        let url_end = url_start + "https://".len();
        self.replace_range_with_selection(range, &snippet, Selection::new(url_start, url_end));
    }

    /// Sets current line heading level (`0` = paragraph, `1..=6` = H1..H6).
    pub fn set_heading(&mut self, level: u8) {
        if self.is_loading_full {
            return;
        }
        let line_idx = self.cursor_line();
        let line_range = self.buffer.line_byte_range(line_idx);
        let line_text = self.buffer.line_text(line_idx);
        let stripped = line_text.trim_start_matches('#').trim_start();
        let new_line = if level == 0 {
            stripped.to_string()
        } else {
            format!("{} {}", "#".repeat(level.min(6) as usize), stripped)
        };
        let end = line_range.start + new_line.len();
        self.replace_range(line_range, &new_line, CoalesceKind::None);
        self.selection = Selection::collapsed(end);
    }

    /// 原位修改指定标题行的级别（`0` = 转为普通正文，`1..=6` = 设为 H1..H6，支持单步撤销）。
    ///
    /// 仅替换行首 `marker_range` 并按字节差同步修正当前选区，因此修改当前标题时保留光标在正文内的
    /// 相对位置，修改非光标所在悬停标题时不跳走原光标。
    /// 若处于大文件首屏只读态、行号越界、目标行不是 `BlockKind::Heading` 或级别未变化则返回 `false`。
    pub fn set_heading_at_line(&mut self, line_idx: usize, level: u8) -> bool {
        if self.is_loading_full || line_idx >= self.buffer.len_lines() {
            return false;
        }
        let target_level = level.min(6);
        let block_ix = self
            .blocks
            .partition_point(|block| block.line_range.end <= line_idx);
        let Some(block) = self.blocks.get(block_ix) else {
            return false;
        };
        if block.line_range.start != line_idx || block.line_range.end != line_idx + 1 {
            return false;
        }
        let BlockKind::Heading {
            level: orig_level,
            marker_range,
            ..
        } = &block.kind
        else {
            return false;
        };
        let orig_level = *orig_level;
        let marker_range = marker_range.clone();

        // 同级不标脏、不写入无意义的撤销记录
        if target_level != 0 && target_level == orig_level {
            return false;
        }

        let line_range = self.buffer.line_byte_range(line_idx);
        if marker_range.start < line_range.start
            || marker_range.start > marker_range.end
            || marker_range.end > line_range.end
            || !self.buffer.is_char_boundary(marker_range.start)
            || !self.buffer.is_char_boundary(marker_range.end)
        {
            return false;
        }

        let replacement = if target_level == 0 {
            String::new()
        } else {
            format!("{} ", "#".repeat(target_level as usize))
        };

        let delta = replacement.len() as isize - marker_range.len() as isize;
        let adjust_pos = |pos: usize| -> usize {
            if pos <= marker_range.start {
                pos
            } else if pos >= marker_range.end {
                (pos as isize + delta).max(0) as usize
            } else {
                marker_range.start + replacement.len()
            }
        };
        let adjusted_selection = Selection::new(
            adjust_pos(self.selection.anchor),
            adjust_pos(self.selection.head),
        );
        self.replace_range_with_selection(marker_range, &replacement, adjusted_selection);
        true
    }

    /// 原子搬移块对齐的行区间 `src_line_range` 至逻辑行边界 `insert_line`（支持单步撤销）。
    ///
    /// 返回搬移后源内容在新文档中的起始字节偏移；处于只读首屏加载态、越界、切开多行块或无实际变化时返回 `None`。
    pub fn move_line_range(
        &mut self,
        src_line_range: Range<usize>,
        insert_line: usize,
    ) -> Option<usize> {
        if self.is_loading_full {
            return None;
        }
        let plan = plan_move_line_range(
            &self.buffer,
            &self.blocks,
            src_line_range,
            insert_line,
            None,
        )?;
        let new_start = plan.new_moved_start_byte;
        self.replace_range_with_selection(
            plan.replace_byte_range,
            &plan.replacement,
            Selection::collapsed(new_start),
        );
        Some(new_start)
    }

    /// 原子搬移正文语义内容块区间 `src_line_range` 至逻辑行边界 `insert_line`（支持单步撤销与选区保真）。
    ///
    /// 严格保护文首 `Frontmatter` 与只读首屏加载态；当 `preserve_selection` 为 `true` 时保留搬移后的整段选区。
    pub fn move_editor_block_range(
        &mut self,
        src_line_range: Range<usize>,
        insert_line: usize,
        preserve_selection: bool,
    ) -> Option<EditorBlockMoveOutcome> {
        if self.is_loading_full {
            return None;
        }
        let (norm_src_range, norm_insert_line) = normalize_editor_block_move_range(
            &self.buffer,
            &self.blocks,
            src_line_range,
            insert_line,
        )?;
        let plan = plan_move_line_range(
            &self.buffer,
            &self.blocks,
            norm_src_range,
            norm_insert_line,
            None,
        )?;
        let new_start_byte = plan.new_moved_start_byte;
        let new_end_byte = plan.new_moved_end_byte;
        let next_sel = if preserve_selection && new_end_byte > new_start_byte {
            Selection::new(new_start_byte, new_end_byte)
        } else {
            Selection::collapsed(new_start_byte)
        };
        self.replace_range_with_selection(plan.replace_byte_range, &plan.replacement, next_sel);

        let start_line = self.buffer.byte_to_line(new_start_byte);
        let end_probe = if new_end_byte > new_start_byte {
            self.buffer.prev_grapheme(new_end_byte)
        } else {
            new_start_byte
        };
        let end_line = self.buffer.byte_to_line(end_probe);
        let new_block_start = self
            .blocks
            .partition_point(|b| b.line_range.end <= start_line)
            .min(self.blocks.len().saturating_sub(1));
        let new_block_end = self
            .blocks
            .partition_point(|b| b.line_range.start <= end_line)
            .max(new_block_start.saturating_add(1))
            .min(self.blocks.len());

        Some(EditorBlockMoveOutcome {
            new_start_byte,
            new_end_byte,
            new_block_start,
            new_block_end,
        })
    }

    /// 原子搬移大纲指定章节（含其正文与全部子标题）到目标投放位置，自动同步调整子树标题级别与折叠态。
    ///
    /// 整个搬移与级别重写合并为单条撤销记录；若目标处于折叠态且执行 `Inside` 嵌套，自动展开该目标标题。
    pub fn move_outline_section(
        &mut self,
        src_idx: usize,
        drop: OutlineDropPosition,
    ) -> Option<OutlineMoveOutcome> {
        if self.is_loading_full {
            return None;
        }
        let plan =
            plan_outline_section_move(&self.buffer, &self.blocks, &self.outline, src_idx, drop)?;

        // 搬移前按旧大纲下标快照折叠状态，确保跨区搬移和存在重复标题时均无损保真。
        let old_outline = self.outline.clone();
        let old_collapsed_indices: Vec<usize> = old_outline
            .iter()
            .enumerate()
            .filter_map(|(ix, item)| {
                self.outline_collapsed
                    .contains(&item.byte_offset)
                    .then_some(ix)
            })
            .collect();

        let new_heading_byte_offset = plan.line_plan.new_moved_start_byte;
        self.replace_range_with_selection(
            plan.line_plan.replace_byte_range,
            &plan.line_plan.replacement,
            Selection::collapsed(new_heading_byte_offset),
        );

        let src_range = plan.src_outline_range;
        let insert_idx = plan.insert_outline_idx;
        if self.outline.len() == old_outline.len() {
            self.outline_collapsed.clear();
            for old_ix in old_collapsed_indices {
                let new_ix = permute_outline_index(old_ix, src_range.clone(), insert_idx);
                if let Some(item) = self.outline.get(new_ix) {
                    self.outline_collapsed.insert(item.byte_offset);
                }
            }
            if let Some(old_target_ix) = plan.auto_expand_old_target_idx {
                let new_target_ix =
                    permute_outline_index(old_target_ix, src_range.clone(), insert_idx);
                if let Some(target_item) = self.outline.get(new_target_ix) {
                    self.outline_collapsed.remove(&target_item.byte_offset);
                }
            }
        } else {
            let mut restored: HashSet<usize> = old_collapsed_indices
                .into_iter()
                .filter(|ix| plan.auto_expand_old_target_idx != Some(*ix))
                .filter_map(|ix| old_outline.get(ix).map(|item| item.byte_offset))
                .collect();
            remap_collapsed_offsets(&mut restored, &old_outline, &self.outline);
            self.outline_collapsed = restored;
        }

        let new_outline_idx = self
            .outline
            .binary_search_by_key(&new_heading_byte_offset, |item| item.byte_offset)
            .unwrap_or_else(|_| permute_outline_index(src_idx, src_range, insert_idx));

        Some(OutlineMoveOutcome {
            new_heading_byte_offset,
            new_outline_idx,
            new_root_level: plan.new_root_level,
        })
    }

    pub fn toggle_line_prefix(&mut self, prefix: &str) {
        if self.is_loading_full {
            return;
        }
        let line_idx = self.cursor_line();
        let line_range = self.buffer.line_byte_range(line_idx);
        let line_text = self.buffer.line_text(line_idx);
        let new_line = if let Some(rest) = line_text.strip_prefix(prefix) {
            rest.to_string()
        } else {
            format!("{prefix}{line_text}")
        };
        let end = line_range.start + new_line.len();
        self.replace_range(line_range, &new_line, CoalesceKind::None);
        self.selection = Selection::collapsed(end);
    }

    pub fn insert_code_block(&mut self, lang: &str) {
        if self.is_loading_full {
            return;
        }
        let line_idx = self.cursor_line();
        let line_end = self.buffer.line_byte_range(line_idx).end;
        let snippet = format!("\n```{lang}\n\n```\n");
        let caret = line_end + 4 + lang.len() + 1;
        self.replace_range(line_end..line_end, &snippet, CoalesceKind::None);
        self.selection = Selection::collapsed(caret);
    }

    /// 原位更新指定围栏代码块的语言标识（保留首 token 后的尾随元信息并支持单步撤销）。
    ///
    /// 当大文件处于只读首屏加载态、目标块不是代码块、语言名在反引号围栏中非法包含反引号，
    /// 或最终 info 字符串与原文一致时返回 `false`（不标脏、不写撤销记录）。
    pub fn set_code_block_language(&mut self, block_index: usize, new_lang: &str) -> bool {
        if self.is_loading_full {
            return false;
        }
        let Some(block) = self.blocks.get(block_index).cloned() else {
            return false;
        };
        let BlockKind::CodeBlock {
            fence_char,
            info_range,
            ..
        } = block.kind
        else {
            return false;
        };
        if info_range.start > info_range.end
            || info_range.end > self.buffer.len_bytes()
            || !self.buffer.is_char_boundary(info_range.start)
            || !self.buffer.is_char_boundary(info_range.end)
        {
            return false;
        }

        // 清洗输入：仅取首个非空白 token（自动剔除空白与换行），
        // 并拦截反引号围栏内的非法 `` ` `` 以及波浪线围栏以 `~` 开头导致围栏被拉长吞并后文。
        let cleaned_lang = new_lang.split_whitespace().next().unwrap_or("");
        if (fence_char == '`' && cleaned_lang.contains('`'))
            || (fence_char == '~' && cleaned_lang.starts_with('~'))
        {
            return false;
        }

        let orig_info = self.buffer.slice_string(info_range.clone());
        let trimmed_start = orig_info.trim_start();
        // 当原 info 非空时保留语言前导空白以保证幂等性（如 ```` ``` rust ```` 再设 `"rust"` 返回 `false`）。
        let leading_ws = if trimmed_start.is_empty() {
            ""
        } else {
            &orig_info[..orig_info.len() - trimmed_start.len()]
        };
        // 定位首个非空白 token 结束位置及其后的尾随元信息（例如 `rust title="main.rs"` -> `" title=\"main.rs\""`）。
        let first_token_end = trimmed_start
            .find(char::is_whitespace)
            .unwrap_or(trimmed_start.len());
        let after_first = &trimmed_start[first_token_end..];
        let trailing = if after_first.trim().is_empty() {
            ""
        } else {
            after_first
        };

        let replacement = if !cleaned_lang.is_empty() {
            format!("{leading_ws}{cleaned_lang}{trailing}")
        } else if !trailing.is_empty() {
            // 清除语言但保留尾随元信息时保持开围栏后单空格分隔，避免与围栏粘连。
            format!(" {}", trailing.trim_start())
        } else {
            String::new()
        };

        if replacement == orig_info {
            return false;
        }

        let adjust_pos = |pos: usize| -> usize {
            if pos <= info_range.start {
                pos
            } else if pos >= info_range.end {
                let delta = replacement.len() as isize - info_range.len() as isize;
                (pos as isize + delta).max(0) as usize
            } else {
                info_range.start + replacement.len()
            }
        };
        let adjusted_selection = Selection::new(
            adjust_pos(self.selection.anchor),
            adjust_pos(self.selection.head),
        );
        self.replace_range_with_selection(info_range, &replacement, adjusted_selection);
        true
    }

    pub fn insert_math_block(&mut self) {
        if self.is_loading_full {
            return;
        }
        let line_idx = self.cursor_line();
        let line_end = self.buffer.line_byte_range(line_idx).end;
        let snippet = "\n$$\n\n$$\n";
        let caret = line_end + 4;
        self.replace_range(line_end..line_end, snippet, CoalesceKind::None);
        self.selection = Selection::collapsed(caret);
    }

    pub fn insert_table(&mut self, cols: usize, rows: usize) {
        if self.is_loading_full {
            return;
        }
        let line_idx = self.cursor_line();
        let line_end = self.buffer.line_byte_range(line_idx).end;
        let model = TableModel::empty(cols, rows);
        let snippet = format!("\n{}\n", model.to_markdown());
        self.replace_range(line_end..line_end, &snippet, CoalesceKind::None);
    }

    pub fn insert_hr(&mut self) {
        if self.is_loading_full {
            return;
        }
        let line_idx = self.cursor_line();
        let line_end = self.buffer.line_byte_range(line_idx).end;
        self.replace_range(line_end..line_end, "\n---\n", CoalesceKind::None);
    }

    pub fn update_table_block(&mut self, block_index: usize, model: &TableModel) -> bool {
        if self.is_loading_full {
            return false;
        }
        let Some(block) = self.blocks.get(block_index).cloned() else {
            return false;
        };
        if !matches!(block.kind, BlockKind::Table { .. }) {
            return false;
        }
        let formatted = model.to_markdown();
        self.replace_range(block.range, &formatted, CoalesceKind::None);
        true
    }

    pub fn find_all(&self, options: &FindOptions) -> Result<Vec<FindMatch>, String> {
        find_matches(&self.buffer.text(), options)
    }

    pub fn jump_next_match(&mut self, matches: &[FindMatch]) -> Option<usize> {
        let idx = next_match_index(matches, self.selection.range().end)?;
        let m = &matches[idx];
        self.selection = Selection::new(m.range.start, m.range.end);
        self.selection_reversed = false;
        Some(idx)
    }

    pub fn jump_prev_match(&mut self, matches: &[FindMatch]) -> Option<usize> {
        let idx = prev_match_index(matches, self.selection.range().start)?;
        let m = &matches[idx];
        self.selection = Selection::new(m.range.start, m.range.end);
        self.selection_reversed = false;
        Some(idx)
    }

    /// 基于已有排序匹配列表 O(log M) 替换当前或下一处匹配，支持正则捕获组展开。
    /// 返回 `Ok(Some((被替换项下标, 字节长度变化量)))` 供调用方原地平移剩余匹配区间。
    pub fn replace_current_in_matches(
        &mut self,
        matches: &[FindMatch],
        options: &FindOptions,
        replacement: &str,
    ) -> Result<Option<(usize, isize)>, String> {
        validate_find_options(options)?;
        if self.is_loading_full || matches.is_empty() || options.query.is_empty() {
            return Ok(None);
        }
        let cur = self.selection.range();
        let idx = match matches.binary_search_by_key(&cur.start, |m| m.range.start) {
            Ok(i) if matches[i].range == cur => i,
            _ => match next_match_index(matches, cur.end) {
                Some(i) => i,
                None => return Ok(None),
            },
        };
        let target = matches[idx].range.clone();
        if target.start > target.end
            || target.end > self.buffer.len_bytes()
            || !self.buffer.is_char_boundary(target.start)
            || !self.buffer.is_char_boundary(target.end)
        {
            return Ok(None);
        }
        let expanded = if options.use_regex {
            // 优先仅截取覆盖匹配行及上下各一行的局部窗口，避免大文档单次替换触发 O(N) 全文复制。
            let start_line = self.buffer.byte_to_line(target.start);
            let end_line = self.buffer.byte_to_line(target.end);
            let last_line = self.buffer.len_lines().saturating_sub(1);
            let win_start = self.buffer.line_to_byte(start_line.saturating_sub(1));
            let win_end = self
                .buffer
                .line_full_byte_range((end_line + 1).min(last_line))
                .end;
            let local_slice = self.buffer.slice_string(win_start..win_end);
            let local_range = (target.start - win_start)..(target.end - win_start);
            if let Some(local_expanded) =
                try_expand_replacement_for_match(&local_slice, local_range, options, replacement)?
            {
                local_expanded
            } else {
                // 仅当局部窗口未精准命中（例如极罕见的全文锚点场景）时回退全文；仍未命中则拒绝改写。
                let text = self.buffer.text();
                let Some(full_expanded) =
                    try_expand_replacement_for_match(&text, target.clone(), options, replacement)?
                else {
                    return Ok(None);
                };
                full_expanded
            }
        } else {
            // 仅抽取目标区间及其前后各 1 个字符的最小局部窗口，校验字面内容、大小写与全词边界。
            let rope = self.buffer.rope();
            let c_start = rope.byte_to_char(target.start);
            let c_end = rope.byte_to_char(target.end);
            let ctx_c_start = c_start.saturating_sub(1);
            let ctx_c_end = (c_end + 1).min(rope.len_chars());
            let ctx_start_byte = rope.char_to_byte(ctx_c_start);
            let local = rope.slice(ctx_c_start..ctx_c_end).to_string();
            let local_range = (target.start - ctx_start_byte)..(target.end - ctx_start_byte);
            if !is_literal_match_at(&local, local_range, options)? {
                return Ok(None);
            }
            replacement.to_string()
        };
        let normalized_len = if expanded.contains('\r') {
            expanded.replace("\r\n", "\n").len()
        } else {
            expanded.len()
        };
        let delta = normalized_len as isize - target.len() as isize;
        self.replace_range(target, &expanded, CoalesceKind::None);
        Ok(Some((idx, delta)))
    }

    pub fn replace_current_match(&mut self, options: &FindOptions, replacement: &str) -> bool {
        let Ok(matches) = self.find_all(options) else {
            return false;
        };
        matches!(
            self.replace_current_in_matches(&matches, options, replacement),
            Ok(Some(_))
        )
    }

    pub fn replace_all_matches(&mut self, options: &FindOptions, replacement: &str) -> usize {
        if self.is_loading_full {
            return 0;
        }
        let text = self.buffer.text();
        let Ok(Some((count, replaced))) = replace_all_with_options(&text, options, replacement)
        else {
            return 0;
        };
        let full = 0..self.buffer.len_bytes();
        self.replace_range(full, &replaced, CoalesceKind::None);
        count
    }

    /// 写回后台计算线程生成的全量替换文本；仅在文档修订号未变化时应用，保留完整撤销能力。
    pub fn apply_replaced_full_text(&mut self, expected_revision: u64, new_text: &str) -> bool {
        if self.edit_revision != expected_revision {
            return false;
        }
        let full = 0..self.buffer.len_bytes();
        self.replace_range(full, new_text, CoalesceKind::None);
        true
    }
}

/// 解码磁盘原始字节并同步识别其编码/BOM 与换行符风格，同时将内存正文归一化为 `\n`。
pub fn decode_markdown_bytes_with_format(bytes: &[u8]) -> (String, FileFormat) {
    let (raw_text, encoding) = if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        if let Ok(s) = std::str::from_utf8(rest) {
            (s.to_string(), FileEncoding::Utf8Bom)
        } else {
            (
                String::from_utf8_lossy(rest).into_owned(),
                FileEncoding::Utf8Bom,
            )
        }
    } else if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        let (decoded, _, _) = enc.decode(&bytes[bom_len..]);
        let fe = if enc == encoding_rs::UTF_16LE {
            FileEncoding::Utf16Le
        } else if enc == encoding_rs::UTF_16BE {
            FileEncoding::Utf16Be
        } else {
            FileEncoding::Utf8Bom
        };
        (decoded.into_owned(), fe)
    } else if let Ok(s) = std::str::from_utf8(bytes) {
        if let Some(stripped) = s.strip_prefix('\u{FEFF}') {
            (stripped.to_string(), FileEncoding::Utf8Bom)
        } else {
            (s.to_string(), FileEncoding::Utf8)
        }
    } else {
        let (decoded, _, had_errors) = encoding_rs::GB18030.decode(bytes);
        if !had_errors {
            (decoded.into_owned(), FileEncoding::Gb18030)
        } else {
            (
                String::from_utf8_lossy(bytes).into_owned(),
                FileEncoding::Utf8,
            )
        }
    };

    let line_ending = if raw_text.contains("\r\n") {
        LineEnding::Crlf
    } else {
        LineEnding::Lf
    };
    let normalized = if raw_text.contains('\r') {
        raw_text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        raw_text
    };
    (
        normalized,
        FileFormat {
            encoding,
            line_ending,
        },
    )
}

/// 兼容旧调用方的解码接口，仅返回归一化后的正文字符串。
pub fn decode_markdown_bytes(bytes: &[u8]) -> String {
    decode_markdown_bytes_with_format(bytes).0
}

/// Returns `true` when `err` originates from the Windows Cloud Files filter (`cldflt.sys`),
/// e.g. `ERROR_CLOUD_FILE_PROVIDER_NOT_RUNNING` (os error 362) on an unhydrated placeholder.
pub fn is_cloud_provider_error(err: &std::io::Error) -> bool {
    #[cfg(windows)]
    {
        matches!(err.raw_os_error(), Some(362..=399))
    }
    #[cfg(not(windows))]
    {
        let _ = err;
        false
    }
}

/// Formats a file-open I/O error with actionable context (especially for Windows cloud placeholders).
pub fn format_open_error(path: &Path, err: &std::io::Error) -> String {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| path.display().to_string());

    #[cfg(windows)]
    if let Some(code) = err.raw_os_error() {
        if code == 362 {
            return format!(
                "无法打开「{name}」：该文件为云盘/NAS 在线占位文件，且云同步客户端未运行 (os error 362)。请先启动对应云同步客户端或将文件保留到本地。"
            );
        }
        if (363..=399).contains(&code) {
            return format!(
                "无法打开「{name}」：云文件读取失败 (os error {code}: {err})。请检查云同步程序状态或改打开本地文件。"
            );
        }
    }

    format!("无法打开「{name}」：{err}")
}
