use image::{ImageBuffer, Rgba};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// 图片引用来源分类：本地文件路径、远程 `http(s)://` 外链或内联 `data:` URI。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageSourceKind {
    Local,
    RemoteHttp(String),
    DataUri(String),
}

/// 对图片原始 URL 字符串进行来源分类。
///
/// 会先去除首尾空白及最外层成对尖括号 `<...>`（不会误伤 `data:image/svg+xml,<svg></svg>` 的末尾 `>`），
/// 再以 ASCII 不区分大小写识别 `http://`、`https://` 与 `data:`。
pub fn classify_image_source(raw: &str) -> ImageSourceKind {
    let cleaned = strip_outer_angle_brackets(raw);
    if starts_with_ignore_ascii_case(cleaned, "http://")
        || starts_with_ignore_ascii_case(cleaned, "https://")
    {
        ImageSourceKind::RemoteHttp(cleaned.to_string())
    } else if starts_with_ignore_ascii_case(cleaned, "data:") {
        ImageSourceKind::DataUri(cleaned.to_string())
    } else {
        ImageSourceKind::Local
    }
}

/// 按字节流对路径中的 `%HH` 百分号编码进行 UTF-8 安全解码。
///
/// - 连续合法 `%HH` 字节序列仅在可解码为合法 UTF-8 时还原（支持 `%20` 与 `%E4%B8%AD%E6%96%87` 中文路径）；
/// - 遇到非法 `%`、不足两位十六进制或非合法 UTF-8 字节序列时，原样保留原始字符且绝不 panic；
/// - 保持 `+` 为字面加号，不做表单空格转换。
pub fn percent_decode_path(raw: &str) -> String {
    if !raw.contains('%') {
        return raw.to_string();
    }

    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut text_start = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(first_byte) = decode_hex_pair(bytes, i + 1)
        {
            if text_start < i {
                out.push_str(&raw[text_start..i]);
            }
            let run_start = i;
            let mut decoded = Vec::with_capacity(8);
            decoded.push(first_byte);
            i += 3;
            while i < bytes.len()
                && bytes[i] == b'%'
                && let Some(next_byte) = decode_hex_pair(bytes, i + 1)
            {
                decoded.push(next_byte);
                i += 3;
            }
            append_utf8_or_raw(&mut out, raw, run_start, &decoded);
            text_start = i;
            continue;
        }
        i += 1;
    }

    if text_start < raw.len() {
        out.push_str(&raw[text_start..]);
    }
    out
}

pub fn is_image_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg"
    )
}

pub fn resolve_assets_dir(doc_path: Option<&Path>, configured_dir: &str) -> PathBuf {
    let base = doc_path
        .and_then(|p| p.parent())
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| std::env::temp_dir().join("zeroview-assets"));

    let rel = configured_dir.trim();
    if rel.is_empty() {
        base.join("assets")
    } else {
        base.join(rel)
    }
}

pub fn save_rgba_png(
    doc_path: Option<&Path>,
    assets_dir: &str,
    width: u32,
    height: u32,
    rgba_bytes: &[u8],
) -> std::io::Result<(PathBuf, String)> {
    let dir = resolve_assets_dir(doc_path, assets_dir);
    fs::create_dir_all(&dir)?;

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let filename = format!("image-{ts}.png");
    let dest = dir.join(&filename);

    let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
        ImageBuffer::from_raw(width, height, rgba_bytes.to_vec()).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid RGBA dimensions")
        })?;
    img.save(&dest)
        .map_err(|e| std::io::Error::other(e.to_string()))?;

    let markdown = format_image_ref(&dest, doc_path, "image");
    Ok((dest, markdown))
}

pub fn import_image_file(
    source: &Path,
    doc_path: Option<&Path>,
    assets_dir: &str,
) -> std::io::Result<(PathBuf, String)> {
    let dir = resolve_assets_dir(doc_path, assets_dir);
    fs::create_dir_all(&dir)?;

    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("image");
    let ext = source.extension().and_then(|e| e.to_str()).unwrap_or("png");

    let mut dest = dir.join(format!("{stem}.{ext}"));
    if dest.exists() && dest != source {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        dest = dir.join(format!("{stem}-{ts}.{ext}"));
    }

    if dest != source {
        fs::copy(source, &dest)?;
    }

    let markdown = format_image_ref(&dest, doc_path, stem);
    Ok((dest, markdown))
}

/// 纯路径计算本地图片候选路径（不做任何磁盘 `exists()` / `is_file()` syscall，供渲染热路径与异步探测使用）。
///
/// 规则：
/// - `http(s)://` 与 `data:` 来源直接返回空列表；
/// - 剥离可选 `file://` 前缀（兼容 `file://localhost/...`、Windows `file:///C:/...` 与 Unix `file:///...`）
///   及尾部 `?query` / `#fragment`；
/// - 对百分号解码路径与原始路径（二者不同时均保留）分别构建相对文档目录与工作目录/绝对路径候选并保序去重。
pub fn resolve_image_path_candidates(doc_path: Option<&Path>, raw_url: &str) -> Vec<PathBuf> {
    if !matches!(classify_image_source(raw_url), ImageSourceKind::Local) {
        return Vec::new();
    }

    let cleaned = strip_outer_angle_brackets(raw_url);
    if cleaned.is_empty() {
        return Vec::new();
    }

    let (stripped, was_file_uri) = strip_file_uri_and_query(cleaned);
    if stripped.is_empty() {
        return Vec::new();
    }

    let decoded_raw = percent_decode_path(stripped);
    let decoded = if was_file_uri {
        normalize_windows_file_uri_drive(&decoded_raw)
    } else {
        decoded_raw.as_str()
    };

    // 优先尝试解码后路径（兼容 Typora 的 %20 / 中文编码），同时保留原始路径以兼容字面含 `%` 的文件名。
    let variants: Vec<&str> = if decoded != stripped {
        vec![decoded, stripped]
    } else {
        vec![stripped]
    };

    let doc_dir = doc_path
        .and_then(|p| p.parent())
        .filter(|p| !p.as_os_str().is_empty());

    let mut out = Vec::with_capacity(variants.len() * 2);

    // 先为相对路径生成基于文档目录的候选，再追加绝对路径或相对工作目录的兜底候选，避免被 CWD 误抢占。
    if let Some(parent) = doc_dir {
        for path_str in &variants {
            if !is_absolute_or_windows_drive(path_str) {
                push_unique(&mut out, parent.join(path_str));
            }
        }
    }
    for path_str in &variants {
        push_unique(&mut out, PathBuf::from(path_str));
    }

    out
}

pub fn resolve_image_path(doc_path: Option<&Path>, raw_url: &str) -> Option<PathBuf> {
    resolve_image_path_candidates(doc_path, raw_url)
        .into_iter()
        .find(|candidate| candidate.exists())
}

/// 将图片磁盘路径格式化为 Markdown 图片引用 `![alt](dest)`。
///
/// - 若 `doc_path` 存在有效父目录，优先计算 POSIX `/` 相对路径（同目录子树或近邻共享祖先目录）；
/// - 路径包含空白字符、`(`、`)`、`<` 或 `>` 时自动使用 `<...>` 包裹（内部 `<`/`>` 做反斜杠转义）；
/// - `alt` 中未转义的 `]` 自动转义为 `\]`，确保与 Markdown 解析器无损往返。
pub fn format_image_ref(source_path: &Path, doc_path: Option<&Path>, alt: &str) -> String {
    let chosen = doc_path
        .and_then(|p| p.parent())
        .filter(|p| !p.as_os_str().is_empty())
        .and_then(|doc_dir| compute_preferred_relative(source_path, doc_dir))
        .unwrap_or_else(|| source_path.to_path_buf());

    let posix = chosen.to_string_lossy().replace('\\', "/");
    let escaped_alt = escape_markdown_alt(alt);

    let needs_angles = posix
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>'));
    if needs_angles {
        let escaped_dest = escape_angle_dest(&posix);
        format!("![{escaped_alt}](<{escaped_dest}>)")
    } else {
        format!("![{escaped_alt}]({posix})")
    }
}

fn strip_outer_angle_brackets(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed.strip_prefix('<').and_then(|s| s.strip_suffix('>')) {
        inner.trim()
    } else {
        trimmed
    }
}

fn starts_with_ignore_ascii_case(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len()
        && s.is_char_boundary(prefix.len())
        && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// 剥离尾部 `#fragment`、`?query` 与可选 `file://` URI 前缀，返回 `(路径片段, 是否为 file:// URI)`。
fn strip_file_uri_and_query(cleaned: &str) -> (&str, bool) {
    let no_frag = cleaned.split('#').next().unwrap_or(cleaned);
    let no_query = no_frag.split('?').next().unwrap_or(no_frag).trim();

    if starts_with_ignore_ascii_case(no_query, "file://") {
        let mut rest = &no_query["file://".len()..];
        if starts_with_ignore_ascii_case(rest, "localhost/") {
            rest = &rest["localhost".len()..];
        }
        rest = normalize_windows_file_uri_drive(rest);
        (rest, true)
    } else {
        (no_query, false)
    }
}

/// 将 Windows `file:///C:/...` 剥离前导 `/` 规范为 `C:/...`，保持 Unix `/Users/...` 不变。
fn normalize_windows_file_uri_drive(path: &str) -> &str {
    let bytes = path.as_bytes();
    if bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes.len() == 3 || matches!(bytes[3], b'/' | b'\\'))
    {
        &path[1..]
    } else {
        path
    }
}

fn is_absolute_or_windows_drive(path_str: &str) -> bool {
    if Path::new(path_str).is_absolute() {
        return true;
    }
    let bytes = path_str.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
}

fn push_unique(list: &mut Vec<PathBuf>, candidate: PathBuf) {
    if !list.iter().any(|existing| existing == &candidate) {
        list.push(candidate);
    }
}

fn decode_hex_pair(bytes: &[u8], start: usize) -> Option<u8> {
    let hi = hex_nibble(*bytes.get(start)?)?;
    let lo = hex_nibble(*bytes.get(start + 1)?)?;
    Some((hi << 4) | lo)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn append_utf8_or_raw(out: &mut String, raw: &str, run_start: usize, decoded: &[u8]) {
    let mut pos = 0usize;
    while pos < decoded.len() {
        match std::str::from_utf8(&decoded[pos..]) {
            Ok(valid) => {
                out.push_str(valid);
                break;
            }
            Err(err) => {
                let valid_len = err.valid_up_to();
                if valid_len > 0 {
                    if let Ok(valid) = std::str::from_utf8(&decoded[pos..pos + valid_len]) {
                        out.push_str(valid);
                    }
                    pos += valid_len;
                }
                let bad_len = err.error_len().unwrap_or(decoded.len() - pos).max(1);
                let raw_slice_start = run_start + pos * 3;
                let raw_slice_end = run_start + (pos + bad_len) * 3;
                out.push_str(&raw[raw_slice_start..raw_slice_end]);
                pos += bad_len;
            }
        }
    }
}

/// 计算相对 `doc_dir` 的友好路径：
/// 1. 位于 `doc_dir` 子树内时直接返回相对路径；
/// 2. 位于共享非根祖先的近邻目录（最多向上两层 `..`）时返回相对路径；
/// 3. 跨盘符或无共享非根目录时返回 `None`，由调用方回退原路径。
fn compute_preferred_relative(source_path: &Path, doc_dir: &Path) -> Option<PathBuf> {
    if let Ok(rel) = source_path.strip_prefix(doc_dir)
        && !rel.as_os_str().is_empty()
    {
        return Some(rel.to_path_buf());
    }

    let src_comps: Vec<Component<'_>> = source_path
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect();
    let dir_comps: Vec<Component<'_>> = doc_dir
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect();

    if src_comps.is_empty() || dir_comps.is_empty() {
        return None;
    }
    // 绝对/相对属性或 Windows 盘符前缀必须一致
    if source_path.is_absolute() != doc_dir.is_absolute() {
        return None;
    }

    let mut common = 0usize;
    let mut common_normal = 0usize;
    while common < src_comps.len()
        && common < dir_comps.len()
        && src_comps[common] == dir_comps[common]
    {
        if matches!(src_comps[common], Component::Normal(_)) {
            common_normal += 1;
        }
        common += 1;
    }

    // 仅共享根目录 `/` 或盘符时不生成长串 `../../../...`
    if common_normal == 0 {
        return None;
    }

    let up_count = dir_comps.len() - common;
    if up_count > 2 || dir_comps[common..].iter().any(|c| matches!(c, Component::ParentDir)) {
        return None;
    }

    let mut rel = PathBuf::new();
    for _ in 0..up_count {
        rel.push("..");
    }
    for comp in &src_comps[common..] {
        rel.push(comp.as_os_str());
    }
    if rel.as_os_str().is_empty() {
        None
    } else {
        Some(rel)
    }
}

fn escape_markdown_alt(alt: &str) -> String {
    let mut out = String::with_capacity(alt.len());
    let mut backslashes = 0usize;
    for ch in alt.chars() {
        match ch {
            '\r' => continue,
            '\n' => {
                out.push(' ');
                backslashes = 0;
            }
            '\\' => {
                out.push('\\');
                backslashes += 1;
            }
            ']' => {
                if backslashes.is_multiple_of(2) {
                    out.push('\\');
                }
                out.push(']');
                backslashes = 0;
            }
            other => {
                out.push(other);
                backslashes = 0;
            }
        }
    }
    out
}

fn escape_angle_dest(dest: &str) -> String {
    if !dest.contains('<') && !dest.contains('>') {
        return dest.to_string();
    }
    let mut out = String::with_capacity(dest.len() + 2);
    for ch in dest.chars() {
        match ch {
            '<' | '>' => {
                out.push('\\');
                out.push(ch);
            }
            other => out.push(other),
        }
    }
    out
}
