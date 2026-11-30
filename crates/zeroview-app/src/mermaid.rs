//! Mermaid 图表渲染：源码 -> SVG -> 位图。
//!
//! GPUI 的 `paint_svg` 只把 SVG 当作单色 alpha 蒙版（用于图标着色），彩色图表必须
//! 自己栅格化成图片后用 `ImageSource::Render` 显示。这里用纯 Rust 的
//! `mermaid-rs-renderer` 生成 SVG，再用与 GPUI 同版本的 `resvg`/`usvg` 栅格化，
//! 结果按（源码、主题、可用宽度）缓存，滚动时不会重复渲染。

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock, Mutex};

use gpui::RenderImage;
use mermaid_rs_renderer::{LayoutConfig, RenderOptions, Theme as MermaidTheme};
use smallvec::SmallVec;

/// 栅格化倍率：按 2x 渲染再按 1x 显示，HiDPI 下保持清晰。
const RASTER_SCALE: f32 = 2.0;
/// 缓存上限：图表通常不多，超出后整体清空即可。
const MAX_CACHE_ENTRIES: usize = 96;

/// 一块渲染好的图表。
pub struct MermaidImage {
    pub image: Arc<RenderImage>,
    /// 逻辑显示尺寸（px），等于像素尺寸除以栅格化倍率。
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct CacheKey {
    source_hash: u64,
    source_len: usize,
    dark: bool,
    width_q: u32,
}

static CACHE: LazyLock<Mutex<HashMap<CacheKey, Option<Arc<MermaidImage>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static FONT_DB: LazyLock<Mutex<Option<Arc<usvg::fontdb::Database>>>> =
    LazyLock::new(|| Mutex::new(None));

/// 渲染 Mermaid 源码；失败（语法错误等）返回 None，调用方退回显示代码块。
pub fn render_mermaid(source: &str, dark: bool, max_width: f32) -> Option<Arc<MermaidImage>> {
    let source = source.trim_end();
    if source.trim().is_empty() {
        return None;
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    let key = CacheKey {
        source_hash: hasher.finish(),
        source_len: source.len(),
        dark,
        width_q: (max_width.clamp(160.0, 4000.0) * 4.0).round() as u32,
    };
    if let Ok(cache) = CACHE.lock()
        && let Some(hit) = cache.get(&key)
    {
        return hit.clone();
    }

    let rendered = rasterize(source, dark, key.width_q as f32 / 4.0).map(Arc::new);
    if let Ok(mut cache) = CACHE.lock() {
        if cache.len() >= MAX_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(key, rendered.clone());
    }
    rendered
}

fn rasterize(source: &str, dark: bool, max_width: f32) -> Option<MermaidImage> {
    let mut theme = if dark {
        MermaidTheme::dark()
    } else {
        MermaidTheme::modern()
    };
    // 背景交给编辑器自己画，图表只保留元素与文字。
    theme.background = "transparent".to_string();
    theme.font_family = font_stack();
    let options = RenderOptions {
        theme,
        layout: LayoutConfig::default(),
    };
    let svg = mermaid_rs_renderer::render_with_options(source, options).ok()?;

    let opt = parse_options();
    let tree = usvg::Tree::from_str(&svg, &opt).ok()?;
    let size = tree.size();
    if !(size.width() > 1.0 && size.height() > 1.0) {
        return None;
    }

    let max_px_w = (max_width * RASTER_SCALE).max(64.0);
    let scale = (max_px_w / size.width()).clamp(0.05, RASTER_SCALE);
    let px_w = (size.width() * scale).ceil().max(1.0) as u32;
    let px_h = (size.height() * scale).ceil().max(1.0) as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(px_w, px_h)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );

    // tiny-skia 输出预乘 RGBA，GPUI 纹理是 BGRA：逐像素交换 R/B。
    let mut pixels = pixmap.take();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(px_w, px_h, pixels)?;
    let frame = image::Frame::new(buffer);
    let image = RenderImage::new(SmallVec::<[image::Frame; 1]>::from_elem(frame, 1));

    Some(MermaidImage {
        image: Arc::new(image),
        width: px_w as f32 / RASTER_SCALE,
        height: px_h as f32 / RASTER_SCALE,
    })
}

/// 解析 SVG 用的选项：复用一份系统字体库，避免每张图都重新扫描字体。
fn parse_options() -> usvg::Options<'static> {
    let mut options = usvg::Options {
        font_family: font_stack(),
        ..Default::default()
    };
    let mut cache = match FONT_DB.lock() {
        Ok(cache) => cache,
        Err(poisoned) => poisoned.into_inner(),
    };
    let db = cache.get_or_insert_with(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        Arc::new(db)
    });
    options.fontdb = db.clone();
    options
}

fn font_stack() -> String {
    if cfg!(target_os = "windows") {
        "Segoe UI, Microsoft YaHei UI, Arial, sans-serif".to_string()
    } else if cfg!(target_os = "macos") {
        "PingFang SC, Helvetica Neue, Arial, sans-serif".to_string()
    } else {
        "Noto Sans CJK SC, DejaVu Sans, Liberation Sans, sans-serif".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::render_mermaid;

    #[test]
    fn renders_flowchart_bitmap() {
        // 与 README「Mermaid 示例」保持一致，防止文档里的写法无法渲染。
        let source = "flowchart LR\n    A[Markdown 源文件] --> B{ZeroView}\n    B -->|即时渲染| C[排版视图]\n    B -->|源码模式| D[语法高亮源码]\n    C --> E[导出 HTML / PDF]\n    D --> E";
        let diagram = render_mermaid(source, false, 720.0).expect("flowchart should render");
        assert!(
            diagram.width > 40.0 && diagram.height > 20.0,
            "unexpected size {}x{}",
            diagram.width,
            diagram.height
        );
        assert_eq!(diagram.image.frame_count(), 1);
        let bytes = diagram.image.as_bytes(0).expect("frame data");
        assert!(
            bytes.chunks_exact(4).any(|pixel| pixel[3] > 0),
            "all transparent"
        );
    }

    #[test]
    fn renders_sequence_diagram_bitmap() {
        // 与 README「Mermaid 示例」保持一致，防止文档里的写法无法渲染。
        let source = "sequenceDiagram\n    participant U as 作者\n    participant Z as ZeroView\n    participant F as 磁盘文件\n    U->>Z: 输入 Markdown\n    Z->>Z: 即时渲染 + 字数统计\n    U->>Z: 保存\n    Z->>F: 写入文件\n    F-->>Z: 外部修改\n    Z-->>U: 自动同步内容";
        let diagram = render_mermaid(source, true, 720.0).expect("sequence diagram should render");
        assert!(
            diagram.width > 40.0 && diagram.height > 20.0,
            "unexpected size {}x{}",
            diagram.width,
            diagram.height
        );
    }

    #[test]
    fn invalid_source_returns_none() {
        assert!(render_mermaid("这不是图表的语法", false, 600.0).is_none());
    }
}
