use image::{ImageBuffer, Rgba};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;

    let markdown = markdown_image_ref(doc_path, &dest, "image");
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

    let markdown = markdown_image_ref(doc_path, &dest, stem);
    Ok((dest, markdown))
}

/// 纯路径计算本地图片候选路径（不做任何磁盘 `exists()` / `is_file()` syscall，供渲染热路径与异步探测使用）。
pub fn resolve_image_path_candidates(doc_path: Option<&Path>, raw_url: &str) -> Vec<PathBuf> {
    let trimmed = raw_url.trim().trim_matches(|c| c == '<' || c == '>');
    if trimmed.is_empty()
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("data:")
    {
        return Vec::new();
    }

    let candidate = PathBuf::from(trimmed);
    if candidate.is_absolute() {
        return vec![candidate];
    }

    let mut out = Vec::with_capacity(2);
    if let Some(parent) = doc_path.and_then(|p| p.parent()) {
        out.push(parent.join(&candidate));
    }
    out.push(candidate);
    out
}

pub fn resolve_image_path(doc_path: Option<&Path>, raw_url: &str) -> Option<PathBuf> {
    resolve_image_path_candidates(doc_path, raw_url)
        .into_iter()
        .find(|candidate| candidate.exists())
}

fn markdown_image_ref(doc_path: Option<&Path>, dest: &Path, alt: &str) -> String {
    if let Some(doc_dir) = doc_path.and_then(|p| p.parent())
        && let Ok(rel) = dest.strip_prefix(doc_dir)
    {
        let posix = rel.to_string_lossy().replace('\\', "/");
        return format!("![{alt}]({posix})");
    }
    let abs = dest.to_string_lossy().replace('\\', "/");
    format!("![{alt}]({abs})")
}
