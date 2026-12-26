use base64::Engine as _;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use futures::Future;
use gpui::{
    App, Asset, Context, ElementId, ImageCacheError, ImageSource, Img, InteractiveElement,
    RenderImage, Stateful, img,
};
use image::{
    AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageError, ImageFormat, ImageReader,
    Limits, Rgba,
    codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder},
    imageops::FilterType,
};
use smallvec::SmallVec;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::io::{self, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use zeroview_export::{ImageSourceKind, classify_image_source, resolve_image_path_candidates};

/// 静态图按此长边缩放后再上传纹理。
const MAX_DISPLAY_EDGE_PX: u32 = 1600;
/// 动画帧按更小的长边解码：显示宽度通常只有几百 px，纹理总量才可控。
const MAX_ANIMATION_EDGE_PX: u32 = 900;
const MAX_ANIMATION_FRAMES: usize = 240;
/// 动画纹理预算（像素总量，24M ≈ 96MB RGBA）。超限退回首帧静态图。
const MAX_ANIMATION_PIXELS: u64 = 24_000_000;
/// 本地图片尺寸/存在性缓存上限，超出后按 FIFO 淘汰最旧条目，避免周期性整表清空。
const IMAGE_PROBE_CACHE_LIMIT: usize = 1024;

/// 单张远程或 `data:` 图片允许的最大字节数（15 MiB）。
const MAX_REMOTE_IMAGE_BYTES: usize = 15 * 1024 * 1024;
/// 远程图片 HTTP 请求总超时时间（秒）。
const REMOTE_HTTP_TIMEOUT_SECS: u64 = 10;
/// 远程图片允许的最大 HTTP 重定向次数。
const REMOTE_MAX_REDIRECTS: u32 = 5;
/// 远程与 `data:` 图片内存 LRU 最大缓存条目数。
const REMOTE_MEM_ENTRY_LIMIT: usize = 128;
/// 远程与 `data:` 图片内存 LRU 总像素预算（64M ≈ 256 MiB RGBA）。
const REMOTE_MEM_PIXEL_BUDGET: u64 = 64_000_000;
/// 远程图片磁盘 LRU 缓存配额上限（128 MiB）。
const REMOTE_DISK_CACHE_MAX_BYTES: u64 = 128 * 1024 * 1024;
/// 远程图片磁盘 LRU 触发淘汰后的目标水位（96 MiB，保留滞回区间避免高频扫盘）。
const REMOTE_DISK_CACHE_TARGET_BYTES: u64 = 96 * 1024 * 1024;
/// 独立远程图片拉取线程池的工作线程数（与本地 `io_pool` 彻底隔离）。
const REMOTE_IMG_POOL_WORKERS: usize = 4;
/// 单张远程或 `data:` 光栅图解码允许的最大像素边长，防止压缩炸弹 OOM。
const MAX_DECODE_RASTER_EDGE_PX: u32 = 16_384;
/// 单张远程或 `data:` 光栅图解码允许的最大临时内存分配（128 MiB）。
const MAX_DECODE_RASTER_ALLOC_BYTES: u64 = 128 * 1024 * 1024;
/// 独立预览窗口静态光栅图解码长边上限（保留高清缩放细节同时防显存溢出）。
pub const MAX_PREVIEW_RASTER_EDGE_PX: u32 = 4096;
/// 独立预览窗口 SVG 动态重栅格化单边与总像素上限。
const MAX_PREVIEW_SVG_EDGE_PX: f32 = 8192.0;
const MAX_PREVIEW_SVG_PIXELS: f32 = 24_000_000.0;
/// 磁盘缓存中孤儿 `.tmp-` 临时文件超过该时长（10 分钟）后在裁剪阶段自动清理。
const ORPHAN_TMP_FILE_MAX_AGE_SECS: u64 = 10 * 60;

/// 宽松兼容标准填充与省略 `=` 填充的标准 Base64 解码引擎。
const LENIENT_BASE64_ENGINE: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);
/// 宽松兼容 URL-Safe 字符集（`-` / `_`）与省略 `=` 填充的 Base64 解码引擎。
const LENIENT_URL_SAFE_BASE64_ENGINE: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::URL_SAFE,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ImageProbeKey {
    pub doc_dir: Option<PathBuf>,
    pub raw_url: String,
}

impl ImageProbeKey {
    pub fn from_doc(doc_path: Option<&Path>, raw_url: &str) -> Self {
        Self {
            doc_dir: doc_path.and_then(|p| p.parent()).map(Path::to_path_buf),
            raw_url: raw_url.trim().to_string(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum CachedLocalImage {
    Ready {
        path: PathBuf,
        size: Option<(u32, u32)>,
    },
    Missing,
}

#[derive(Clone, Debug)]
pub enum LocalImageState {
    Loading,
    Ready {
        path: PathBuf,
        size: Option<(u32, u32)>,
    },
    Missing,
}

/// 将一组待探测图片派发到专用阻塞 I/O 线程池，完成后统一触发视图刷新（零重复逻辑）。
pub fn spawn_image_probes<V: 'static>(probes: Vec<ImageProbeKey>, cx: &Context<V>) {
    if probes.is_empty() {
        return;
    }
    cx.spawn(async move |this, cx| {
        crate::io_pool::run_background_io(move || {
            for key in probes {
                let res = probe_local_image_blocking(key.doc_dir.as_deref(), &key.raw_url);
                finish_local_image_probe(key, res);
            }
        })
        .await;
        let _ = this.update(cx, |_, cx| cx.notify());
    })
    .detach();
}

/// 渲染热路径专用（零磁盘 I/O）：查询本地图片缓存，未命中时登记待探测 key 并返回 `Loading`。
pub fn resolve_cached_local_image(
    doc_path: Option<&Path>,
    raw_url: &str,
    pending_probes: &mut Vec<ImageProbeKey>,
) -> LocalImageState {
    if resolve_image_path_candidates(doc_path, raw_url).is_empty() {
        return LocalImageState::Missing;
    }
    let key = ImageProbeKey::from_doc(doc_path, raw_url);
    match lookup_local_image_cache(&key) {
        Some(CachedLocalImage::Ready { path, size }) => LocalImageState::Ready { path, size },
        Some(CachedLocalImage::Missing) => LocalImageState::Missing,
        None => {
            if try_begin_local_image_probe(&key) {
                pending_probes.push(key);
            }
            LocalImageState::Loading
        }
    }
}

#[derive(Default)]
struct ProbeCacheState {
    entries: HashMap<ImageProbeKey, CachedLocalImage>,
    order: VecDeque<ImageProbeKey>,
    inflight: HashSet<ImageProbeKey>,
}

fn probe_cache() -> &'static Mutex<ProbeCacheState> {
    static PROBE_CACHE: OnceLock<Mutex<ProbeCacheState>> = OnceLock::new();
    PROBE_CACHE.get_or_init(|| Mutex::new(ProbeCacheState::default()))
}

/// 纯内存查询本地图片存在性与像素尺寸缓存（零磁盘 syscall）。
pub fn lookup_local_image_cache(key: &ImageProbeKey) -> Option<CachedLocalImage> {
    probe_cache()
        .lock()
        .ok()
        .and_then(|guard| guard.entries.get(key).cloned())
}

/// 尝试为 `key` 登记一次后台异步探测；若当前已有同一路径在探测中则合并跳过，返回 `false`。
pub fn try_begin_local_image_probe(key: &ImageProbeKey) -> bool {
    let Ok(mut guard) = probe_cache().lock() else {
        return false;
    };
    if guard.entries.contains_key(key) {
        return false;
    }
    guard.inflight.insert(key.clone())
}

/// 在专用阻塞 I/O 线程池上探测本地图片路径与尺寸（只读文件头，不阻塞 UI 主线程）。
pub fn probe_local_image_blocking(doc_dir: Option<&Path>, raw_url: &str) -> CachedLocalImage {
    let doc_dummy = doc_dir.map(|d| d.join("__anchor__"));
    let candidates = resolve_image_path_candidates(doc_dummy.as_deref(), raw_url);
    for candidate in candidates {
        if candidate.is_file() {
            let size = local_image_size(&candidate);
            return CachedLocalImage::Ready {
                path: candidate,
                size,
            };
        }
    }
    CachedLocalImage::Missing
}

/// 将后台探测结果写回内存缓存并解除 inflight 占位。
pub fn finish_local_image_probe(key: ImageProbeKey, result: CachedLocalImage) {
    let Ok(mut guard) = probe_cache().lock() else {
        return;
    };
    guard.inflight.remove(&key);
    if !guard.entries.contains_key(&key) {
        while guard.entries.len() >= IMAGE_PROBE_CACHE_LIMIT {
            let Some(old) = guard.order.pop_front() else {
                guard.entries.clear();
                break;
            };
            guard.entries.remove(&old);
        }
        guard.order.push_back(key.clone());
    }
    guard.entries.insert(key, result);
}

/// 读取本地图片的原始逻辑像素尺寸（光栅只解析文件头，SVG 走安全轻量解析，带进程内 FIFO 缓存）。
/// 注意：不应在 UI `render()` 中直接调用，需由后台 I/O 探测调用并缓存结果。
pub fn local_image_size(path: &Path) -> Option<(u32, u32)> {
    #[derive(Default)]
    struct SizeCache {
        map: HashMap<PathBuf, Option<(u32, u32)>>,
        order: VecDeque<PathBuf>,
    }
    static CACHE: OnceLock<Mutex<SizeCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(SizeCache::default()));
    if let Ok(guard) = cache.lock()
        && let Some(hit) = guard.map.get(path)
    {
        return *hit;
    }
    let is_svg_ext = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    let size = if is_svg_ext {
        read_svg_logical_dimensions(path)
    } else {
        image::image_dimensions(path).ok()
    };
    if let Ok(mut guard) = cache.lock() {
        let key = path.to_path_buf();
        if !guard.map.contains_key(&key) {
            while guard.map.len() >= IMAGE_PROBE_CACHE_LIMIT {
                let Some(old) = guard.order.pop_front() else {
                    guard.map.clear();
                    break;
                };
                guard.map.remove(&old);
            }
            guard.order.push_back(key.clone());
        }
        guard.map.insert(key, size);
    }
    size
}

fn read_svg_logical_dimensions(path: &Path) -> Option<(u32, u32)> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() == 0 || meta.len() > MAX_REMOTE_IMAGE_BYTES as u64 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let options = build_safe_svg_usvg_options();
    let tree = usvg::Tree::from_data(&bytes, &options).ok()?;
    let sz = tree.size();
    if !(sz.width().is_finite() && sz.height().is_finite() && sz.width() > 0.0 && sz.height() > 0.0)
    {
        return None;
    }
    Some((
        sz.width().round().clamp(1.0, 16384.0) as u32,
        sz.height().round().clamp(1.0, 16384.0) as u32,
    ))
}

/// 同一路径的图片复用稳定元素 id，GPUI 才会为多帧图片持续驱动动画帧。
fn stable_img_id(path: &Path) -> ElementId {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    ElementId::Name(format!("zv-local-img-{}", hasher.finish()).into())
}

/// Loads local images (raster, animated GIF/WebP/APNG, and SVG) with bounded memory and CPU:
/// - Animated GIF/WebP/APNG data is decoded frame-by-frame within a pixel budget so it plays like a
///   browser; oversized animations fall back to frame 0 instead of expanding into gigabytes of RAM.
/// - Local `.svg` files share the single process-wide `usvg` fontdb and bounded rasterizer instead
///   of bypassing into GPUI's unbounded SVG pipeline.
/// - Oversized frames are downscaled cleanly before texture upload.
pub fn fast_local_img(path: PathBuf) -> Stateful<Img> {
    let id = stable_img_id(&path);
    let source = ImageSource::Custom(Arc::new(move |window, cx| {
        window.use_asset::<FastLocalImageAsset>(&path, cx)
    }));
    img(source).id(id)
}

#[derive(Clone)]
enum FastLocalImageAsset {}

impl Asset for FastLocalImageAsset {
    type Source = PathBuf;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(
        source: Self::Source,
        _cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        // 将可能阻塞网络盘的 fs::read 与图像解码放到专用 I/O 线程池，不堵死 GPUI 异步执行器。
        crate::io_pool::run_blocking_io(move || {
            let bytes = std::fs::read(&source)?;
            if is_svg_image(&bytes, source.to_str()) {
                let (render_img, _, _) = decode_svg_bytes_bounded(&bytes).map_err(|msg| {
                    ImageCacheError::Io(Arc::new(io::Error::new(io::ErrorKind::InvalidData, msg)))
                })?;
                return Ok(render_img);
            }
            let limits = bounded_raster_limits();
            let frames = match image::guess_format(&bytes) {
                Ok(ImageFormat::Gif) => decode_gif_frames_with_limits(&bytes, Some(limits))?,
                Ok(ImageFormat::WebP) => decode_webp_frames(&bytes)?,
                Ok(ImageFormat::Png) => {
                    decode_png_frames_bounded(&bytes, Some(limits), MAX_DISPLAY_EDGE_PX)?
                }
                Ok(fmt) => {
                    let mut reader = ImageReader::with_format(Cursor::new(&bytes), fmt);
                    reader.limits(limits);
                    vec![static_frame(reader.decode()?.into_rgba8())]
                }
                Err(_) => {
                    let mut reader = ImageReader::new(Cursor::new(&bytes))
                        .with_guessed_format()
                        .map_err(ImageError::IoError)?;
                    reader.limits(limits);
                    vec![static_frame(reader.decode()?.into_rgba8())]
                }
            };
            Ok(Arc::new(RenderImage::new(SmallVec::from_iter(frames))))
        })
    }
}

/// 单帧图片：按指定长边预算缩放并转成 GPUI 的原生 BGRA 像素布局。
fn static_frame_bounded(rgba: image::RgbaImage, max_edge: u32) -> Frame {
    let mut frame = Frame::new(rgba);
    scale_frame(&mut frame, max_edge);
    to_bgra(frame.buffer_mut());
    frame
}

/// 单帧图片：按静态展示预算缩放并转成 GPUI 的原生 BGRA 像素布局。
fn static_frame(rgba: image::RgbaImage) -> Frame {
    static_frame_bounded(rgba, MAX_DISPLAY_EDGE_PX)
}

fn scale_frame(frame: &mut Frame, max_edge: u32) {
    let (w, h) = frame.buffer().dimensions();
    if w > max_edge || h > max_edge {
        *frame.buffer_mut() = DynamicImage::ImageRgba8(frame.buffer().clone())
            .resize(max_edge, max_edge, FilterType::Triangle)
            .into_rgba8();
    }
}

/// GPUI 纹理是 BGRA 顺序，逐像素交换 R/B。
fn to_bgra(buffer: &mut image::RgbaImage) {
    for px_bytes in buffer.as_chunks_mut::<4>().0 {
        px_bytes.swap(0, 2);
    }
}

/// 逐帧收集动画：立即按动画预算缩放并转 BGRA，再判断预算是否够支撑完整动画。
#[derive(Default)]
struct AnimationCollector {
    frames: Vec<Frame>,
    pixels: u64,
    first: Option<Frame>,
}

impl AnimationCollector {
    /// 返回 `false` 表示预算已耗尽，调用方应立即停止解码。
    fn push(&mut self, mut frame: Frame) -> bool {
        scale_frame(&mut frame, MAX_ANIMATION_EDGE_PX);
        to_bgra(frame.buffer_mut());
        if self.frames.is_empty() {
            // 首帧留作退路：预算不够时退回静态图，而不是丢掉整张图。
            self.first = Some(frame.clone());
        }
        let (w, h) = frame.buffer().dimensions();
        self.pixels += u64::from(w) * u64::from(h);
        self.frames.push(frame);
        self.frames.len() < MAX_ANIMATION_FRAMES && self.pixels <= MAX_ANIMATION_PIXELS
    }

    /// `kind` 只用于错误信息。
    fn finish(mut self, kind: &str) -> Result<Vec<Frame>, ImageError> {
        if self.frames.is_empty() {
            return Err(ImageError::IoError(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("empty {kind}"),
            )));
        }
        if self.pixels > MAX_ANIMATION_PIXELS {
            return Ok(self.first.take().into_iter().collect());
        }
        Ok(self.frames)
    }
}

fn decode_gif_frames_with_limits(
    bytes: &[u8],
    limits: Option<Limits>,
) -> Result<Vec<Frame>, ImageError> {
    let mut decoder = GifDecoder::new(Cursor::new(bytes))?;
    if let Some(lim) = limits {
        decoder.set_limits(lim)?;
    }
    let mut collector = AnimationCollector::default();
    for frame in decoder.into_frames() {
        if !collector.push(frame?) {
            break;
        }
    }
    collector.finish("gif")
}

fn decode_webp_frames(bytes: &[u8]) -> Result<Vec<Frame>, ImageError> {
    let mut decoder = WebPDecoder::new(Cursor::new(bytes))?;
    if !decoder.has_animation() {
        return Ok(vec![static_frame(
            DynamicImage::from_decoder(decoder)?.into_rgba8(),
        )]);
    }
    let _ = decoder.set_background_color(Rgba([0, 0, 0, 0]));
    let mut collector = AnimationCollector::default();
    for frame in decoder.into_frames() {
        if !collector.push(frame?) {
            break;
        }
    }
    collector.finish("webp")
}

/// 解码 PNG / APNG：若为多帧 APNG 则按统一动画预算逐帧解码，普通静态 PNG 则按指定长边缩放。
fn decode_png_frames_bounded(
    bytes: &[u8],
    limits: Option<Limits>,
    max_static_edge: u32,
) -> Result<Vec<Frame>, ImageError> {
    let mut decoder = PngDecoder::new(Cursor::new(bytes))?;
    if let Some(lim) = limits {
        decoder.set_limits(lim)?;
    }
    if decoder.is_apng()? {
        let mut collector = AnimationCollector::default();
        for frame in decoder.apng()?.into_frames() {
            if !collector.push(frame?) {
                break;
            }
        }
        return collector.finish("apng");
    }
    Ok(vec![static_frame_bounded(
        DynamicImage::from_decoder(decoder)?.into_rgba8(),
        max_static_edge,
    )])
}

// ============================================================================
// 统一有界远程 `http(s)://` 与 `data:` 图片引擎 + 双层 LRU 缓存
// ============================================================================

/// 远程 `http(s)://` 或内联 `data:` 图片的非阻塞缓存查询状态。
#[derive(Clone)]
pub enum RemoteOrDataImageState {
    Loading,
    Ready(Arc<RenderImage>, gpui::Size<f32>),
    Failed(String),
}

/// 待后台加载的远程或 `data:` 图片请求。
///
/// 使用紧凑 128-bit 哈希键做缓存索引，原始来源字符串以 `Arc<str>` 共享，
/// 避免超大 `data:` URI 在队列与缓存结构中重复拷贝。
#[derive(Clone, Debug)]
pub struct RemoteImageRequest {
    cache_key: String,
    source: RemoteImageSource,
}

#[derive(Clone, Debug)]
enum RemoteImageSource {
    Http(Arc<str>),
    DataUri(Arc<str>),
    InlineSvg(Arc<str>),
}

/// 独立图片预览窗口支持的图片来源（本地文件、远程外链、内联 `data:` URI 与内联 `<svg>` 源码）。
#[derive(Clone, Debug)]
pub enum PreviewImageSource {
    LocalPath(PathBuf),
    DataUri(Arc<str>),
    InlineSvg(Arc<str>),
    RemoteHttp(Arc<str>),
}

/// 独立预览窗口解码完成后的高清/矢量图像快照与元信息。
#[derive(Clone)]
pub struct LoadedPreviewImage {
    pub image: Arc<RenderImage>,
    pub natural_size: gpui::Size<f32>,
    pub is_vector: bool,
    pub format_label: String,
}

/// `data:` URI 的轻量元信息摘要（用于引用定义折叠条、非图片内嵌资源占位卡与状态展示）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataUriSummary {
    pub mime: String,
    pub format_label: String,
    pub is_base64: bool,
    pub is_image: bool,
    pub approx_bytes: usize,
}

/// 判断字符串是否为原始内联 `<svg ...>` 标记源码。
pub fn is_raw_svg_markup(raw: &str) -> bool {
    let trimmed = raw.trim_start();
    starts_with_svg_tag(trimmed)
}

/// 格式化人类可读的近似字节大小（如 `512 B`、`42.5 KB`、`1.3 MB`）。
pub fn format_approx_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// 快速解析 `data:` URI 元信息与近似原始体积（零 Base64 解码拷贝，供 UI 摘要展示使用）。
pub fn summarize_data_uri(uri: &str) -> Option<DataUriSummary> {
    let mut cleaned = uri.trim();
    if let Some(inner) = cleaned.strip_prefix('<').and_then(|s| s.strip_suffix('>')) {
        cleaned = inner.trim();
    }
    if !starts_with_ignore_ascii_case(cleaned, "data:") {
        return None;
    }
    let rest = &cleaned["data:".len()..];
    let (meta, payload) = rest.split_once(',')?;
    let mut segments = meta.split(';');
    let raw_mime = segments.next().unwrap_or("").trim().to_ascii_lowercase();
    let mime = if raw_mime.is_empty() {
        "application/octet-stream".to_string()
    } else {
        raw_mime
    };
    let is_base64 = segments.any(|p| p.trim().eq_ignore_ascii_case("base64"));
    let approx_bytes = if is_base64 {
        let non_ws = payload
            .as_bytes()
            .iter()
            .filter(|b| !b.is_ascii_whitespace())
            .count();
        (non_ws / 4) * 3
    } else {
        payload.len()
    };
    let is_image = mime.starts_with("image/")
        || (is_base64
            && matches!(
                mime.as_str(),
                "application/octet-stream" | "binary/octet-stream"
            ));
    let format_label = match mime.as_str() {
        "image/png" => "PNG".to_string(),
        "image/jpeg" | "image/jpg" => "JPEG".to_string(),
        "image/gif" => "GIF".to_string(),
        "image/webp" => "WebP".to_string(),
        "image/svg+xml" | "image/svg" => "SVG".to_string(),
        "image/bmp" => "BMP".to_string(),
        "image/x-icon" | "image/vnd.microsoft.icon" => "ICO".to_string(),
        "image/tiff" => "TIFF".to_string(),
        "image/avif" => "AVIF".to_string(),
        other => other
            .strip_prefix("image/")
            .map(|s| s.to_ascii_uppercase())
            .unwrap_or_else(|| other.to_string()),
    };
    Some(DataUriSummary {
        mime,
        format_label,
        is_base64,
        is_image,
        approx_bytes,
    })
}

#[derive(Clone)]
enum RemoteCacheEntry {
    Ready {
        image: Arc<RenderImage>,
        size: gpui::Size<f32>,
        pixels: u64,
    },
    Failed(String),
}

impl RemoteCacheEntry {
    fn pixels(&self) -> u64 {
        match self {
            Self::Ready { pixels, .. } => *pixels,
            Self::Failed(_) => 0,
        }
    }

    fn to_state(&self) -> RemoteOrDataImageState {
        match self {
            Self::Ready { image, size, .. } => {
                RemoteOrDataImageState::Ready(Arc::clone(image), *size)
            }
            Self::Failed(err) => RemoteOrDataImageState::Failed(err.clone()),
        }
    }
}

/// 进程内有界 LRU 内存缓存（受条目上限与像素总预算双重约束）+ 单飞去重。
struct RemoteMemoryLru {
    entries: HashMap<String, RemoteCacheEntry>,
    /// 队首为最久未使用，队尾为最近访问或最新写入。
    lru: VecDeque<String>,
    total_pixels: u64,
    inflight: HashSet<String>,
    entry_limit: usize,
    pixel_budget: u64,
}

impl RemoteMemoryLru {
    fn new(entry_limit: usize, pixel_budget: u64) -> Self {
        Self {
            entries: HashMap::new(),
            lru: VecDeque::new(),
            total_pixels: 0,
            inflight: HashSet::new(),
            entry_limit: entry_limit.max(1),
            pixel_budget: pixel_budget.max(1),
        }
    }

    fn touch_lru(&mut self, cache_key: &str) {
        if let Some(pos) = self.lru.iter().position(|k| k == cache_key) {
            if let Some(key) = self.lru.remove(pos) {
                self.lru.push_back(key);
            }
        } else {
            self.lru.push_back(cache_key.to_string());
        }
    }

    fn lookup_or_begin(
        &mut self,
        cache_key: &str,
        make_req: impl FnOnce() -> RemoteImageRequest,
        pending: &mut Vec<RemoteImageRequest>,
    ) -> RemoteOrDataImageState {
        if let Some(state) = self.entries.get(cache_key).map(RemoteCacheEntry::to_state) {
            self.touch_lru(cache_key);
            return state;
        }
        if self.inflight.insert(cache_key.to_string()) {
            pending.push(make_req());
        }
        RemoteOrDataImageState::Loading
    }

    fn finish_load(&mut self, cache_key: String, entry: RemoteCacheEntry) {
        self.inflight.remove(&cache_key);
        if let Some(prev) = self.entries.remove(&cache_key) {
            self.total_pixels = self.total_pixels.saturating_sub(prev.pixels());
        }
        if let Some(pos) = self.lru.iter().position(|k| k == &cache_key) {
            self.lru.remove(pos);
        }
        self.total_pixels = self.total_pixels.saturating_add(entry.pixels());
        self.entries.insert(cache_key.clone(), entry);
        self.lru.push_back(cache_key);

        // 超出条目上限或总像素预算时淘汰最久未使用条目，始终至少保留刚写入的条目防重载循环。
        while (self.entries.len() > self.entry_limit || self.total_pixels > self.pixel_budget)
            && self.entries.len() > 1
        {
            let Some(oldest) = self.lru.pop_front() else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.total_pixels = self.total_pixels.saturating_sub(removed.pixels());
            }
        }
    }

    fn remove_entry(&mut self, cache_key: &str) {
        if let Some(removed) = self.entries.remove(cache_key) {
            self.total_pixels = self.total_pixels.saturating_sub(removed.pixels());
        }
        if let Some(pos) = self.lru.iter().position(|k| k == cache_key) {
            self.lru.remove(pos);
        }
    }
}

fn remote_mem_cache() -> &'static Mutex<RemoteMemoryLru> {
    static CACHE: OnceLock<Mutex<RemoteMemoryLru>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(RemoteMemoryLru::new(
            REMOTE_MEM_ENTRY_LIMIT,
            REMOTE_MEM_PIXEL_BUDGET,
        ))
    })
}

fn classify_remote_request(raw_url: &str) -> Option<(String, RemoteImageSource)> {
    if is_raw_svg_markup(raw_url) {
        let trimmed = raw_url.trim();
        let key = format!("s:{}", stable_hash_128_hex(trimmed));
        return Some((key, RemoteImageSource::InlineSvg(Arc::from(trimmed))));
    }
    match classify_image_source(raw_url) {
        ImageSourceKind::RemoteHttp(url) => {
            let key = format!("h:{}", stable_hash_128_hex(&url));
            Some((key, RemoteImageSource::Http(Arc::from(url))))
        }
        ImageSourceKind::DataUri(uri) => {
            let key = format!("d:{}", stable_hash_128_hex(&uri));
            Some((key, RemoteImageSource::DataUri(Arc::from(uri))))
        }
        ImageSourceKind::Local => None,
    }
}

/// 渲染热路径专用（零网络/磁盘阻塞）：查询内联 `<svg>...</svg>` 栅格化缓存；
/// 未命中时登记单飞后台任务并立即返回 `Loading`。
pub fn resolve_cached_inline_svg(
    svg_xml: &str,
    pending: &mut Vec<RemoteImageRequest>,
) -> RemoteOrDataImageState {
    resolve_cached_remote_or_data_image(svg_xml, pending)
}

/// 渲染热路径专用（零网络/磁盘阻塞）：查询远程或 `data:` 图片内存 LRU 缓存。
/// 未命中时登记单飞异步请求并立即返回 `Loading`。
pub fn resolve_cached_remote_or_data_image(
    raw_url: &str,
    pending: &mut Vec<RemoteImageRequest>,
) -> RemoteOrDataImageState {
    let Some((cache_key, source)) = classify_remote_request(raw_url) else {
        return RemoteOrDataImageState::Failed("不支持的图片来源".to_string());
    };
    let mut guard = match remote_mem_cache().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.lookup_or_begin(
        &cache_key,
        || RemoteImageRequest {
            cache_key: cache_key.clone(),
            source,
        },
        pending,
    )
}

/// 清除指定远程或 `data:` 图片的失败缓存记录（及可能损坏的磁盘缓存文件），以便重新拉取。
pub fn retry_remote_image(raw_url: &str) {
    let Some((cache_key, source)) = classify_remote_request(raw_url) else {
        return;
    };
    {
        let mut guard = match remote_mem_cache().lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.remove_entry(&cache_key);
    }
    if let RemoteImageSource::Http(url) = source {
        let path = remote_disk_cache_dir().join(remote_cache_key_filename(&url));
        let _ = std::fs::remove_file(path);
    }
}

/// 将渲染期间收集到的远程 / `data:` 图片请求派发到独立 `zv-net-img` 4 线程池执行，
/// 每批请求完成后通过 `cx.spawn` 合并唤醒通知视图 `cx.notify()` 重绘。
pub fn spawn_remote_image_loads<V: 'static>(requests: Vec<RemoteImageRequest>, cx: &Context<V>) {
    if requests.is_empty() {
        return;
    }
    let mut seen = HashSet::with_capacity(requests.len());
    let mut unique = Vec::with_capacity(requests.len());
    for req in requests {
        if seen.insert(req.cache_key.clone()) {
            unique.push(req);
        }
    }
    if unique.is_empty() {
        return;
    }

    let (done_tx, done_rx) = smol::channel::bounded::<()>(unique.len());
    for req in unique {
        let tx = done_tx.clone();
        submit_to_remote_img_pool(move || {
            execute_remote_image_request(req);
            let _ = tx.try_send(());
        });
    }
    drop(done_tx);

    cx.spawn(async move |this, cx| {
        while done_rx.recv().await.is_ok() {
            // 合并同一批次已就绪的完成信号，减少多余 UI 重绘。
            while done_rx.try_recv().is_ok() {}
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        }
    })
    .detach();
}

type NetImgJob = Box<dyn FnOnce() + Send + 'static>;

struct NetImgPoolQueue {
    jobs: Mutex<VecDeque<NetImgJob>>,
    cv: Condvar,
}

/// 独立 4 线程远程图片拉取与解码池（`zv-net-img-0..3`），与本地文件 `io_pool` 彻底隔离。
fn remote_img_pool() -> &'static Arc<NetImgPoolQueue> {
    static POOL: OnceLock<Arc<NetImgPoolQueue>> = OnceLock::new();
    POOL.get_or_init(|| {
        let queue = Arc::new(NetImgPoolQueue {
            jobs: Mutex::new(VecDeque::new()),
            cv: Condvar::new(),
        });
        for idx in 0..REMOTE_IMG_POOL_WORKERS {
            let q = Arc::clone(&queue);
            let _ = std::thread::Builder::new()
                .name(format!("zv-net-img-{idx}"))
                .spawn(move || {
                    loop {
                        let job = {
                            let mut guard = match q.jobs.lock() {
                                Ok(g) => g,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                            loop {
                                if let Some(job) = guard.pop_front() {
                                    break job;
                                }
                                guard = match q.cv.wait(guard) {
                                    Ok(g) => g,
                                    Err(poisoned) => poisoned.into_inner(),
                                };
                            }
                        };
                        // 捕获任务内部意外 panic，确保常驻工作线程持续可用。
                        if let Err(payload) =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(job))
                        {
                            let detail = crate::crash_log::panic_payload_message(payload.as_ref());
                            log::error!(target: "image_pool", "远程图片任务发生 panic: {detail}");
                        }
                    }
                });
        }
        queue
    })
}

fn submit_to_remote_img_pool(job: impl FnOnce() + Send + 'static) {
    let queue = remote_img_pool();
    let mut guard = match queue.jobs.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.push_back(Box::new(job));
    queue.cv.notify_one();
}

fn finish_remote_image_load(cache_key: String, entry: RemoteCacheEntry) {
    let mut guard = match remote_mem_cache().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.finish_load(cache_key, entry);
}

fn execute_remote_image_request(req: RemoteImageRequest) {
    let cache_key = req.cache_key.clone();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        load_remote_or_data_entry(&req.source)
    }));
    let entry = match result {
        Ok(Ok((image, size, pixels))) => RemoteCacheEntry::Ready {
            image,
            size,
            pixels,
        },
        Ok(Err(msg)) => RemoteCacheEntry::Failed(msg),
        Err(payload) => {
            let detail = crate::crash_log::panic_payload_message(payload.as_ref());
            log::error!(target: "image_pool", "远程图片加载发生 panic: {detail}");
            RemoteCacheEntry::Failed("图片解码发生内部异常".to_string())
        }
    };
    finish_remote_image_load(cache_key, entry);
}

fn load_remote_or_data_entry(
    source: &RemoteImageSource,
) -> Result<(Arc<RenderImage>, gpui::Size<f32>, u64), String> {
    match source {
        RemoteImageSource::InlineSvg(svg) => {
            if svg.len() > MAX_REMOTE_IMAGE_BYTES {
                return Err("SVG 体积超过 15MB 限制".to_string());
            }
            decode_svg_bytes_bounded(svg.as_bytes())
        }
        RemoteImageSource::DataUri(uri) => {
            let (bytes, mime) = decode_data_uri_image(uri)?;
            decode_image_bytes_bounded_with_pixels(&bytes, mime.as_deref())
        }
        RemoteImageSource::Http(url) => {
            // 优先查磁盘 LRU 缓存，命中且解码成功时免网络请求秒开。
            if let Some(cached_bytes) = read_disk_cache_hit(url) {
                match decode_image_bytes_bounded_with_pixels(&cached_bytes, Some(url.as_ref())) {
                    Ok(decoded) => return Ok(decoded),
                    Err(_) => {
                        // 磁盘缓存文件已损坏，清理后回退走网络重拉。
                        let _ = std::fs::remove_file(
                            remote_disk_cache_dir().join(remote_cache_key_filename(url)),
                        );
                    }
                }
            }

            let (bytes, content_type) = fetch_remote_image_bytes(url)?;
            let hint = if content_type
                .as_deref()
                .is_some_and(|ct| contains_ascii_case_insensitive(ct, "svg"))
            {
                content_type.as_deref()
            } else if url_path_ends_with_svg(url) {
                Some(url.as_ref())
            } else {
                content_type.as_deref().or(Some(url.as_ref()))
            };
            let decoded = decode_image_bytes_bounded_with_pixels(&bytes, hint)?;
            // 仅在图片确认合法可解码后再原子写入磁盘缓存并触发配额裁剪。
            write_disk_cache_atomic(url, &bytes);
            Ok(decoded)
        }
    }
}

fn remote_http_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        // 禁用自动重定向（max_redirects(0)），改由手控循环在发起下一跳连接前严格校验 http/https 协议，
        // 并跨全部重定向跳共享同一总超时截止时间。
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(REMOTE_HTTP_TIMEOUT_SECS)))
            .max_redirects(0)
            .user_agent("ZeroView/0.1")
            .build();
        config.into()
    })
}

fn is_http_or_https_url(url: &str) -> bool {
    starts_with_ignore_ascii_case(url, "http://") || starts_with_ignore_ascii_case(url, "https://")
}

/// 识别明确的网页/脚本/媒体非图片 `Content-Type`，避免下载无用响应体浪费带宽。
/// 对无 `Content-Type`、`image/*`、`application/octet-stream`、`binary/octet-stream`、
/// `text/xml`、`application/xml` 等常见图床响应头保持放行。
fn is_rejected_non_image_content_type(ct: &str) -> bool {
    matches!(
        ct,
        "text/html"
            | "application/xhtml+xml"
            | "application/json"
            | "text/javascript"
            | "application/javascript"
    ) || ct.starts_with("video/")
        || ct.starts_with("audio/")
}

/// 解析 HTTP 重定向 `Location`（支持绝对 URL、协议相对 `//host/...`、根相对 `/...`、
/// 查询相对 `?...`、锚点 `#...` 与目录相对路径），并在发起下一跳前严格校验目标协议仅为 `http`/`https`。
fn resolve_redirect_url(base_url: &str, location: &str) -> Result<String, String> {
    let loc = location.trim();
    if loc.is_empty() {
        return Err("重定向响应缺少有效的 Location 头".to_string());
    }

    // 1. 显式带 scheme 的绝对 URI（RFC 3986：字母开头，后跟字母/数字/+/-/. 且紧跟 ':'）
    if let Some(scheme) = extract_explicit_uri_scheme(loc) {
        if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
            return Err("重定向目标协议不受支持".to_string());
        }
        if !is_http_or_https_url(loc) {
            return Err("重定向目标 URL 无效".to_string());
        }
        return Ok(loc.to_string());
    }

    // 2. 从当前已校验的 http(s) base_url 提取 scheme、authority 与路径
    let Some((base_scheme, rest)) = base_url.split_once("://") else {
        return Err("无效的基准 URL".to_string());
    };
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty() {
        return Err("无效的基准 URL".to_string());
    }
    let base_tail = &rest[auth_end..];
    let base_path_raw = base_tail
        .split('#')
        .next()
        .unwrap_or(base_tail)
        .split('?')
        .next()
        .unwrap_or(base_tail);
    let base_path = if base_path_raw.is_empty() {
        "/"
    } else {
        base_path_raw
    };

    let resolved = if loc.starts_with("//") {
        format!("{base_scheme}:{loc}")
    } else if loc.starts_with('/') {
        format!("{base_scheme}://{authority}{loc}")
    } else if loc.starts_with('?') {
        format!("{base_scheme}://{authority}{base_path}{loc}")
    } else if loc.starts_with('#') {
        let base_no_frag = base_url.split('#').next().unwrap_or(base_url);
        format!("{base_no_frag}{loc}")
    } else {
        // 目录相对路径：基于 base_path 最后一个 '/' 所在目录拼接并消解 '.' / '..'
        let (loc_path, loc_suffix) = match loc.find(['?', '#']) {
            Some(idx) => (&loc[..idx], &loc[idx..]),
            None => (loc, ""),
        };
        let dir_prefix = match base_path.rfind('/') {
            Some(idx) => &base_path[..=idx],
            None => "/",
        };
        let merged = normalize_url_path(&format!("{dir_prefix}{loc_path}"));
        format!("{base_scheme}://{authority}{merged}{loc_suffix}")
    };

    if !is_http_or_https_url(&resolved) {
        return Err("重定向目标协议不受支持".to_string());
    }
    Ok(resolved)
}

fn extract_explicit_uri_scheme(loc: &str) -> Option<&str> {
    let colon = loc.find(':')?;
    let prefix = &loc[..colon];
    if prefix.is_empty() {
        return None;
    }
    // 若冒号前已出现 '/' / '?' / '#'，说明是相对路径而非 scheme。
    if prefix.contains(['/', '?', '#']) {
        return None;
    }
    let bytes = prefix.as_bytes();
    if !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    if bytes[1..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    {
        Some(prefix)
    } else {
        None
    }
}

fn normalize_url_path(path: &str) -> String {
    let trailing_slash = path.ends_with('/') || path.ends_with("/.") || path.ends_with("/..");
    let mut stack: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            other => stack.push(other),
        }
    }
    let mut out = String::from("/");
    out.push_str(&stack.join("/"));
    if trailing_slash && !out.ends_with('/') {
        out.push('/');
    }
    out
}

fn fetch_remote_image_bytes(url: &str) -> Result<(Vec<u8>, Option<String>), String> {
    let mut current_url = url.trim().to_string();
    if !is_http_or_https_url(&current_url) {
        return Err("仅支持 http:// 或 https:// 远程图片链接".to_string());
    }

    let deadline = Instant::now() + Duration::from_secs(REMOTE_HTTP_TIMEOUT_SECS);
    let mut redirects: u32 = 0;

    let mut response = loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(format!("图片加载超时（{REMOTE_HTTP_TIMEOUT_SECS}s）"));
        };
        if remaining.is_zero() {
            return Err(format!("图片加载超时（{REMOTE_HTTP_TIMEOUT_SECS}s）"));
        }

        let resp = remote_http_agent()
            .get(&current_url)
            .config()
            .timeout_global(Some(remaining))
            .build()
            .call()
            .map_err(format_ureq_error)?;

        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if redirects >= REMOTE_MAX_REDIRECTS {
                return Err("图片重定向次数超过上限".to_string());
            }
            let location = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| "重定向响应缺少有效的 Location 头".to_string())?;
            // 发起下一跳连接前严格事前解析并校验目标协议仅为 http / https。
            current_url = resolve_redirect_url(&current_url, location)?;
            redirects += 1;
            continue;
        }

        if !(200..300).contains(&status) {
            return Err(format!("HTTP 请求失败（状态码 {status}）"));
        }

        break resp;
    };

    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(';').next().unwrap_or(s).trim().to_ascii_lowercase());

    if let Some(ref ct) = content_type
        && is_rejected_non_image_content_type(ct)
    {
        return Err(format!("远程地址返回的不是图片（{ct}）"));
    }

    if let Some(content_len) = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        && content_len > MAX_REMOTE_IMAGE_BYTES as u64
    {
        return Err("图片体积超过 15MB 限制".to_string());
    }

    let mut buf = Vec::new();
    let mut limited = response
        .body_mut()
        .as_reader()
        .take((MAX_REMOTE_IMAGE_BYTES + 1) as u64);
    if let Err(err) = limited.read_to_end(&mut buf) {
        if err.kind() == io::ErrorKind::TimedOut || Instant::now() >= deadline {
            return Err(format!("图片加载超时（{REMOTE_HTTP_TIMEOUT_SECS}s）"));
        }
        return Err(format!("读取远程图片数据失败：{err}"));
    }

    if buf.len() > MAX_REMOTE_IMAGE_BYTES {
        return Err("图片体积超过 15MB 限制".to_string());
    }
    if buf.is_empty() {
        return Err("远程图片响应内容为空".to_string());
    }
    Ok((buf, content_type))
}

fn format_ureq_error(err: ureq::Error) -> String {
    match err {
        ureq::Error::Timeout(_) => format!("图片加载超时（{REMOTE_HTTP_TIMEOUT_SECS}s）"),
        ureq::Error::TooManyRedirects => "图片重定向次数超过上限".to_string(),
        ureq::Error::StatusCode(code) => format!("HTTP 请求失败（状态码 {code}）"),
        ureq::Error::BadUri(_) => "无效的图片 URL".to_string(),
        other => format!("网络请求失败：{other}"),
    }
}

/// 解析内联 `data:image/...`（或通用二进制 Base64 图像）URI 为原始字节与规范化 MIME 类型。
///
/// - 允许所有 `image/*` 明确子类型；
/// - 当含 `;base64` 且 MIME 省略或为 `application/octet-stream`/`binary/octet-stream`/`text/xml`/`application/xml` 时，
///   解码后嗅探真实图片魔数或 `<svg>`，拒绝任何非图片伪造载荷；
/// - 支持标准与 URL-Safe Base64（忽略空白、兼容百分号转义 `%2B`/`%2F`/`%3D` 与省略 `=` 填充）
///   以及非 Base64 百分号编码（如 `data:image/svg+xml,...`）；
/// - 强制限制解码体积 ≤ `15 MiB`。
pub(crate) fn decode_data_uri_image(uri: &str) -> Result<(Vec<u8>, Option<String>), String> {
    let mut cleaned = uri.trim();
    if let Some(inner) = cleaned.strip_prefix('<').and_then(|s| s.strip_suffix('>')) {
        cleaned = inner.trim();
    }
    if !starts_with_ignore_ascii_case(cleaned, "data:") {
        return Err("无效的 data URI：缺少 data: 前缀".to_string());
    }
    let rest = &cleaned["data:".len()..];
    let Some((meta, payload)) = rest.split_once(',') else {
        return Err("无效的 data URI：缺少逗号分隔符".to_string());
    };

    let mut segments = meta.split(';');
    let raw_mime = segments.next().unwrap_or("").trim().to_ascii_lowercase();
    let mut is_base64 = false;
    for param in segments {
        if param.trim().eq_ignore_ascii_case("base64") {
            is_base64 = true;
        }
    }

    let mut needs_magic_sniff = false;
    let resolved_mime = if let Some(subtype) = raw_mime.strip_prefix("image/") {
        if subtype.is_empty() {
            return Err(format!("不支持的 data URI 图片类型：{raw_mime}"));
        }
        Some(raw_mime.clone())
    } else if is_base64
        && (raw_mime.is_empty()
            || matches!(
                raw_mime.as_str(),
                "application/octet-stream" | "binary/octet-stream" | "application/xml" | "text/xml"
            ))
    {
        needs_magic_sniff = true;
        None
    } else {
        let display_mime = if raw_mime.is_empty() {
            "text/plain"
        } else {
            raw_mime.as_str()
        };
        return Err(format!("不支持的 data URI 图片类型：{display_mime}"));
    };

    let bytes = if is_base64 {
        decode_base64_payload_bounded(payload, MAX_REMOTE_IMAGE_BYTES)?
    } else {
        percent_decode_bytes_bounded(payload, MAX_REMOTE_IMAGE_BYTES)?
    };

    if bytes.is_empty() {
        return Err("data URI 图片内容为空".to_string());
    }

    if needs_magic_sniff {
        if let Ok(fmt) = image::guess_format(&bytes) {
            return Ok((bytes, Some(fmt.to_mime_type().to_string())));
        }
        if has_known_raster_magic(&bytes) {
            return Ok((bytes, None));
        }
        if is_svg_image(&bytes, None) {
            return Ok((bytes, Some("image/svg+xml".to_string())));
        }
        let display_mime = if raw_mime.is_empty() {
            "text/plain"
        } else {
            raw_mime.as_str()
        };
        return Err(format!("不支持的 data URI 图片类型：{display_mime}"));
    }

    Ok((bytes, resolved_mime))
}

/// 有界解码 Base64 载荷：忽略空白，兼容 `%XX` 百分号转义（如 `%2B`/`%2F`/`%3D`/`%0A`）、
/// 省略 `=` 填充以及 URL-Safe 字符集（`-`/`_`）。
fn decode_base64_payload_bounded(payload: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let max_b64_chars = (max_bytes / 3) * 4 + 4;
    let raw = payload.as_bytes();
    let mut compact = Vec::with_capacity(raw.len().min(max_b64_chars));
    let mut has_url_safe_chars = false;
    let mut i = 0usize;
    while i < raw.len() {
        let b = if raw[i] == b'%'
            && i + 2 < raw.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(raw[i + 1]), hex_nibble(raw[i + 2]))
        {
            i += 3;
            (hi << 4) | lo
        } else {
            let cur = raw[i];
            i += 1;
            cur
        };
        if b.is_ascii_whitespace() {
            continue;
        }
        if compact.len() >= max_b64_chars {
            return Err("图片体积超过 15MB 限制".to_string());
        }
        if b == b'-' || b == b'_' {
            has_url_safe_chars = true;
        }
        compact.push(b);
    }

    let decoded = if has_url_safe_chars {
        LENIENT_URL_SAFE_BASE64_ENGINE
            .decode(&compact)
            .or_else(|_| {
                // 混合 `+`/`/` 与 `-`/`_` 时统一归一化到标准 Base64 字符集再解码一次
                let mut normalized = compact.clone();
                for ch in &mut normalized {
                    if *ch == b'-' {
                        *ch = b'+';
                    } else if *ch == b'_' {
                        *ch = b'/';
                    }
                }
                LENIENT_BASE64_ENGINE.decode(&normalized)
            })
            .map_err(|e| format!("Base64 图片解码失败：{e}"))?
    } else {
        LENIENT_BASE64_ENGINE
            .decode(&compact)
            .map_err(|e| format!("Base64 图片解码失败：{e}"))?
    };
    if decoded.len() > max_bytes {
        return Err("图片体积超过 15MB 限制".to_string());
    }
    Ok(decoded)
}

/// 字节级百分号解码（用于非 Base64 `data:image/svg+xml,...` 等载荷），解码期间硬限制输出体积。
fn percent_decode_bytes_bounded(raw: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len().min(max_bytes));
    let mut i = 0usize;
    while i < bytes.len() {
        if out.len() >= max_bytes {
            return Err("图片体积超过 15MB 限制".to_string());
        }
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 共享有界图片解码入口（支持 SVG 离线安全栅格化、动图 GIF/WebP 及静态光栅图），
/// 输出可直接交给 `gpui::img(render_image)` 的 BGRA `RenderImage` 与逻辑尺寸。
#[cfg(test)]
pub(crate) fn decode_image_bytes_bounded(
    bytes: &[u8],
    mime_or_url_hint: Option<&str>,
) -> Result<(Arc<RenderImage>, gpui::Size<f32>), String> {
    let (img, sz, _) = decode_image_bytes_bounded_with_pixels(bytes, mime_or_url_hint)?;
    Ok((img, sz))
}

fn decode_image_bytes_bounded_with_pixels(
    bytes: &[u8],
    mime_or_url_hint: Option<&str>,
) -> Result<(Arc<RenderImage>, gpui::Size<f32>, u64), String> {
    if bytes.is_empty() {
        return Err("图片数据为空".to_string());
    }
    if is_svg_image(bytes, mime_or_url_hint) {
        return decode_svg_bytes_bounded(bytes);
    }

    let limits = bounded_raster_limits();
    let format = image::guess_format(bytes).ok();

    let (frames, orig_w, orig_h) = match format {
        Some(ImageFormat::Gif) => {
            let (w, h) = read_raster_dimensions_checked(bytes, Some(ImageFormat::Gif))?;
            let frames = decode_gif_frames_with_limits(bytes, Some(limits))
                .map_err(|e| format!("GIF 解码失败：{e}"))?;
            (frames, w, h)
        }
        Some(ImageFormat::WebP) => {
            let (w, h) = read_raster_dimensions_checked(bytes, Some(ImageFormat::WebP))?;
            let frames = decode_webp_frames(bytes).map_err(|e| format!("WebP 解码失败：{e}"))?;
            (frames, w, h)
        }
        Some(ImageFormat::Png) => {
            let (w, h) = read_raster_dimensions_checked(bytes, Some(ImageFormat::Png))?;
            let frames = decode_png_frames_bounded(bytes, Some(limits), MAX_DISPLAY_EDGE_PX)
                .map_err(|e| format!("PNG 解码失败：{e}"))?;
            (frames, w, h)
        }
        Some(fmt) => {
            let mut reader = ImageReader::with_format(Cursor::new(bytes), fmt);
            reader.limits(limits);
            let rgba = reader
                .decode()
                .map_err(|e| format!("图片解码失败：{e}"))?
                .into_rgba8();
            let (w, h) = rgba.dimensions();
            (vec![static_frame(rgba)], w, h)
        }
        None => {
            let mut reader = ImageReader::new(Cursor::new(bytes))
                .with_guessed_format()
                .map_err(|e| format!("识别图片格式失败：{e}"))?;
            reader.limits(limits);
            let rgba = reader
                .decode()
                .map_err(|e| format!("图片解码失败：{e}"))?
                .into_rgba8();
            let (w, h) = rgba.dimensions();
            (vec![static_frame(rgba)], w, h)
        }
    };

    if frames.is_empty() || orig_w == 0 || orig_h == 0 {
        return Err("图片不含有效图像帧".to_string());
    }

    let total_pixels: u64 = frames
        .iter()
        .map(|f| {
            let (fw, fh) = f.buffer().dimensions();
            u64::from(fw) * u64::from(fh)
        })
        .sum();
    let render_img = Arc::new(RenderImage::new(SmallVec::from_iter(frames)));
    Ok((
        render_img,
        gpui::size(orig_w as f32, orig_h as f32),
        total_pixels,
    ))
}

fn bounded_raster_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODE_RASTER_EDGE_PX);
    limits.max_image_height = Some(MAX_DECODE_RASTER_EDGE_PX);
    limits.max_alloc = Some(MAX_DECODE_RASTER_ALLOC_BYTES);
    limits
}

fn read_raster_dimensions_checked(
    bytes: &[u8],
    format: Option<ImageFormat>,
) -> Result<(u32, u32), String> {
    let mut reader = match format {
        Some(fmt) => ImageReader::with_format(Cursor::new(bytes), fmt),
        None => ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|e| format!("识别图片格式失败：{e}"))?,
    };
    reader.limits(bounded_raster_limits());
    let (w, h) = reader
        .into_dimensions()
        .map_err(|e| format!("读取图片尺寸失败：{e}"))?;
    let single_frame_bytes = u64::from(w).saturating_mul(u64::from(h)).saturating_mul(4);
    if w == 0
        || h == 0
        || w > MAX_DECODE_RASTER_EDGE_PX
        || h > MAX_DECODE_RASTER_EDGE_PX
        || single_frame_bytes > MAX_DECODE_RASTER_ALLOC_BYTES
    {
        return Err("图片分辨率超出安全限制".to_string());
    }
    Ok((w, h))
}

/// 判断字节流是否为 SVG 图像（同时防止把明确的光栅魔数因 URL 路径误判为 SVG）。
fn is_svg_image(bytes: &[u8], mime_or_url_hint: Option<&str>) -> bool {
    // 若字节流本身是明确的光栅图片魔数，直接走光栅解码器。
    if has_known_raster_magic(bytes) {
        return false;
    }

    if let Some(hint) = mime_or_url_hint {
        let trimmed = hint.trim();
        if starts_with_ignore_ascii_case(trimmed, "image/")
            && contains_ascii_case_insensitive(trimmed, "svg")
        {
            return true;
        }
        if url_path_ends_with_svg(trimmed) {
            return true;
        }
    }

    // 内容嗅探：跳过可选 UTF-8 BOM 与前导 ASCII 空白后检测 `<svg` 或 `<?xml` + `<svg`。
    let mut slice = bytes;
    if slice.starts_with(&[0xEF, 0xBB, 0xBF]) {
        slice = &slice[3..];
    }
    while let Some((&first, rest)) = slice.split_first() {
        if first.is_ascii_whitespace() {
            slice = rest;
        } else {
            break;
        }
    }
    let probe = &slice[..slice.len().min(2048)];
    // 若 2048 字节边界恰好落在多字节 UTF-8（如中文注释/徽章文案）中间，仅取前段合法 UTF-8。
    let head_str = match std::str::from_utf8(probe) {
        Ok(s) => s,
        Err(err) => {
            let valid = err.valid_up_to();
            if valid == 0 {
                return false;
            }
            std::str::from_utf8(&probe[..valid]).unwrap_or("")
        }
    };
    if starts_with_svg_tag(head_str) {
        return true;
    }
    if (starts_with_ignore_ascii_case(head_str, "<?xml")
        || starts_with_ignore_ascii_case(head_str, "<!--")
        || starts_with_ignore_ascii_case(head_str, "<!doctype"))
        && contains_ascii_case_insensitive(head_str, "<svg")
    {
        return true;
    }
    false
}

fn url_path_ends_with_svg(raw: &str) -> bool {
    let path_part = raw
        .split('#')
        .next()
        .unwrap_or(raw)
        .split('?')
        .next()
        .unwrap_or(raw);
    path_part.len() >= 4
        && path_part.is_char_boundary(path_part.len() - 4)
        && path_part[path_part.len() - 4..].eq_ignore_ascii_case(".svg")
}

fn starts_with_svg_tag(s: &str) -> bool {
    if !starts_with_ignore_ascii_case(s, "<svg") {
        return false;
    }
    match s.as_bytes().get(4) {
        None => true,
        Some(&b) => b.is_ascii_whitespace() || b == b'>' || b == b'/',
    }
}

fn has_known_raster_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
}

fn build_safe_svg_usvg_options() -> usvg::Options<'static> {
    usvg::Options {
        resources_dir: None,
        // 传入经系统库验证的单一有效中文字族名，避免 usvg 无法解析逗号栈而退回无中文默认字体。
        font_family: crate::mermaid::primary_svg_font_family().to_string(),
        // 与 mermaid.rs 共享全进程唯一系统字体库，避免重复扫描与双份常驻内存。
        fontdb: crate::mermaid::shared_svg_fontdb(),
        // 严格屏蔽一切外部文件/URL 引用，仅允许受体积与分辨率约束的内嵌 data: 图片。
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|mime, data, opt| {
                if data.len() > MAX_REMOTE_IMAGE_BYTES {
                    return None;
                }
                // 对内嵌光栅 data: 载荷做分辨率与单帧内存上限检查，防超高分辨率内嵌图炸弹。
                if !contains_ascii_case_insensitive(mime, "svg")
                    && read_raster_dimensions_checked(&data, None).is_err()
                {
                    return None;
                }
                (usvg::ImageHrefResolver::default_data_resolver())(mime, data, opt)
            }),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    }
}

/// 离线安全栅格化 SVG（绝不发起外部资源请求，不执行脚本，按 2x 清晰度且长边不超过 1600px）。
fn decode_svg_bytes_bounded(
    bytes: &[u8],
) -> Result<(Arc<RenderImage>, gpui::Size<f32>, u64), String> {
    decode_svg_bytes_at_density(
        bytes,
        2.0,
        MAX_DISPLAY_EDGE_PX as f32,
        (MAX_DISPLAY_EDGE_PX as f32) * (MAX_DISPLAY_EDGE_PX as f32),
    )
}

/// 按指定栅格化密度与像素上限离线安全渲染 SVG（供编辑器内嵌图与独立预览窗口放大清晰化共用）。
pub(crate) fn decode_svg_bytes_at_density(
    bytes: &[u8],
    density: f32,
    max_edge: f32,
    max_pixels: f32,
) -> Result<(Arc<RenderImage>, gpui::Size<f32>, u64), String> {
    let options = build_safe_svg_usvg_options();

    let tree = usvg::Tree::from_data(bytes, &options).map_err(|e| format!("SVG 解析失败：{e}"))?;
    let size = tree.size();
    let logic_w = size.width();
    let logic_h = size.height();
    if !(logic_w.is_finite() && logic_h.is_finite() && logic_w > 0.0 && logic_h > 0.0) {
        return Err("SVG 尺寸无效".to_string());
    }

    let safe_density = if density.is_finite() && density > 0.0 {
        density.clamp(0.25, 16.0)
    } else {
        2.0
    };
    let mut scale = safe_density;
    let max_dim = logic_w.max(logic_h);
    if max_dim * scale > max_edge {
        scale = max_edge / max_dim;
    }
    let area = (logic_w * scale) * (logic_h * scale);
    if area > max_pixels && area.is_finite() {
        scale *= (max_pixels / area).sqrt();
    }

    let px_w = (logic_w * scale).round().clamp(1.0, max_edge) as u32;
    let px_h = (logic_h * scale).round().clamp(1.0, max_edge) as u32;
    let sx = px_w as f32 / logic_w;
    let sy = px_h as f32 / logic_h;

    let mut pixmap = resvg::tiny_skia::Pixmap::new(px_w, px_h)
        .ok_or_else(|| "无法分配 SVG 栅格画布".to_string())?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(sx, sy),
        &mut pixmap.as_mut(),
    );

    let mut pixels = pixmap.take();
    premul_rgba_to_straight_bgra(&mut pixels);

    let buffer = image::RgbaImage::from_raw(px_w, px_h, pixels)
        .ok_or_else(|| "构建 SVG 图像缓冲失败".to_string())?;
    let frame = Frame::new(buffer);
    let render_img = Arc::new(RenderImage::new(SmallVec::from_elem(frame, 1)));
    let total_pixels = u64::from(px_w) * u64::from(px_h);
    Ok((render_img, gpui::size(logic_w, logic_h), total_pixels))
}

fn format_label_for_raster(fmt: Option<ImageFormat>) -> String {
    match fmt {
        Some(ImageFormat::Png) => "PNG",
        Some(ImageFormat::Jpeg) => "JPEG",
        Some(ImageFormat::Gif) => "GIF",
        Some(ImageFormat::WebP) => "WebP",
        Some(ImageFormat::Bmp) => "BMP",
        Some(ImageFormat::Ico) => "ICO",
        Some(ImageFormat::Tiff) => "TIFF",
        Some(ImageFormat::Avif) => "AVIF",
        _ => "图片",
    }
    .to_string()
}

/// 解码原始字节流为独立预览窗口使用的高清图像（SVG 按 `density` 矢量栅格化，静态光栅按 `MAX_PREVIEW_RASTER_EDGE_PX` 解码）。
pub(crate) fn decode_preview_bytes_at_density(
    bytes: &[u8],
    mime_or_url_hint: Option<&str>,
    density: f32,
) -> Result<LoadedPreviewImage, String> {
    if bytes.is_empty() {
        return Err("图片数据为空".to_string());
    }
    if is_svg_image(bytes, mime_or_url_hint) {
        let (image, natural_size, _) = decode_svg_bytes_at_density(
            bytes,
            density,
            MAX_PREVIEW_SVG_EDGE_PX,
            MAX_PREVIEW_SVG_PIXELS,
        )?;
        return Ok(LoadedPreviewImage {
            image,
            natural_size,
            is_vector: true,
            format_label: "SVG".to_string(),
        });
    }

    let limits = bounded_raster_limits();
    let format = image::guess_format(bytes).ok();
    let format_label = format_label_for_raster(format);

    let (frames, orig_w, orig_h) = match format {
        Some(ImageFormat::Gif) => {
            let (w, h) = read_raster_dimensions_checked(bytes, Some(ImageFormat::Gif))?;
            let frames = decode_gif_frames_with_limits(bytes, Some(limits))
                .map_err(|e| format!("GIF 解码失败：{e}"))?;
            (frames, w, h)
        }
        Some(ImageFormat::WebP) => {
            let (w, h) = read_raster_dimensions_checked(bytes, Some(ImageFormat::WebP))?;
            let mut decoder =
                WebPDecoder::new(Cursor::new(bytes)).map_err(|e| format!("WebP 解码失败：{e}"))?;
            let frames = if !decoder.has_animation() {
                let rgba = DynamicImage::from_decoder(decoder)
                    .map_err(|e| format!("WebP 解码失败：{e}"))?
                    .into_rgba8();
                vec![static_frame_bounded(rgba, MAX_PREVIEW_RASTER_EDGE_PX)]
            } else {
                let _ = decoder.set_background_color(Rgba([0, 0, 0, 0]));
                let mut collector = AnimationCollector::default();
                for frame in decoder.into_frames() {
                    if !collector.push(frame.map_err(|e| format!("WebP 解码失败：{e}"))?) {
                        break;
                    }
                }
                collector
                    .finish("webp")
                    .map_err(|e| format!("WebP 解码失败：{e}"))?
            };
            (frames, w, h)
        }
        Some(ImageFormat::Png) => {
            let (w, h) = read_raster_dimensions_checked(bytes, Some(ImageFormat::Png))?;
            let frames = decode_png_frames_bounded(bytes, Some(limits), MAX_PREVIEW_RASTER_EDGE_PX)
                .map_err(|e| format!("PNG 解码失败：{e}"))?;
            (frames, w, h)
        }
        Some(fmt) => {
            let mut reader = ImageReader::with_format(Cursor::new(bytes), fmt);
            reader.limits(limits);
            let rgba = reader
                .decode()
                .map_err(|e| format!("图片解码失败：{e}"))?
                .into_rgba8();
            let (w, h) = rgba.dimensions();
            (
                vec![static_frame_bounded(rgba, MAX_PREVIEW_RASTER_EDGE_PX)],
                w,
                h,
            )
        }
        None => {
            let mut reader = ImageReader::new(Cursor::new(bytes))
                .with_guessed_format()
                .map_err(|e| format!("识别图片格式失败：{e}"))?;
            reader.limits(limits);
            let rgba = reader
                .decode()
                .map_err(|e| format!("图片解码失败：{e}"))?
                .into_rgba8();
            let (w, h) = rgba.dimensions();
            (
                vec![static_frame_bounded(rgba, MAX_PREVIEW_RASTER_EDGE_PX)],
                w,
                h,
            )
        }
    };

    if frames.is_empty() || orig_w == 0 || orig_h == 0 {
        return Err("图片不含有效图像帧".to_string());
    }
    let image = Arc::new(RenderImage::new(SmallVec::from_iter(frames)));
    Ok(LoadedPreviewImage {
        image,
        natural_size: gpui::size(orig_w as f32, orig_h as f32),
        is_vector: false,
        format_label,
    })
}

/// 在后台线程池为独立图片预览窗口加载源图像（支持本地文件、Base64/`data:`、内联 `<svg>` 与远程图片）。
pub fn load_preview_image_blocking(
    source: &PreviewImageSource,
    density: f32,
) -> Result<LoadedPreviewImage, String> {
    match source {
        PreviewImageSource::LocalPath(path) => {
            let bytes = std::fs::read(path).map_err(|e| format!("无法读取本地图片：{e}"))?;
            let hint = path.to_string_lossy();
            decode_preview_bytes_at_density(&bytes, Some(hint.as_ref()), density)
        }
        PreviewImageSource::DataUri(uri) => {
            let (bytes, mime) = decode_data_uri_image(uri)?;
            decode_preview_bytes_at_density(&bytes, mime.as_deref(), density)
        }
        PreviewImageSource::InlineSvg(svg) => {
            if svg.len() > MAX_REMOTE_IMAGE_BYTES {
                return Err("SVG 体积超过 15MB 限制".to_string());
            }
            decode_preview_bytes_at_density(svg.as_bytes(), Some("image/svg+xml"), density)
        }
        PreviewImageSource::RemoteHttp(url) => {
            if let Some(cached_bytes) = read_disk_cache_hit(url)
                && let Ok(loaded) =
                    decode_preview_bytes_at_density(&cached_bytes, Some(url.as_ref()), density)
            {
                return Ok(loaded);
            }
            let (bytes, content_type) = fetch_remote_image_bytes(url)?;
            let hint = if content_type
                .as_deref()
                .is_some_and(|ct| contains_ascii_case_insensitive(ct, "svg"))
            {
                content_type.as_deref()
            } else if url_path_ends_with_svg(url) {
                Some(url.as_ref())
            } else {
                content_type.as_deref().or(Some(url.as_ref()))
            };
            let loaded = decode_preview_bytes_at_density(&bytes, hint, density)?;
            write_disk_cache_atomic(url, &bytes);
            Ok(loaded)
        }
    }
}

/// 将 `tiny_skia::Pixmap` 输出的预乘 RGBA 像素转换为 GPUI `RenderImage` 所需的非预乘 BGRA，
/// 避免半透明抗锯齿边缘或半透明色块出现偏色或变暗。
pub(crate) fn premul_rgba_to_straight_bgra(pixels: &mut [u8]) {
    for px in pixels.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
        let a = px[3];
        if a > 0 && a < 255 {
            let alpha = f32::from(a) / 255.0;
            px[0] = (f32::from(px[0]) / alpha).round().min(255.0) as u8;
            px[1] = (f32::from(px[1]) / alpha).round().min(255.0) as u8;
            px[2] = (f32::from(px[2]) / alpha).round().min(255.0) as u8;
        }
    }
}

// ============================================================================
// 磁盘 LRU 缓存（仅用于 RemoteHttp）
// ============================================================================

/// 为远程图片 URL 生成跨平台确定的 128-bit 双种子十六进制缓存文件名（以 `.img` 结尾，无路径分隔符）。
pub(crate) fn remote_cache_key_filename(url: &str) -> String {
    format!("{}.img", stable_hash_128_hex(url))
}

fn stable_hash_128_hex(input: &str) -> String {
    const FNV_OFFSET_1: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME_1: u64 = 0x0000_0100_0000_01b3;
    const FNV_OFFSET_2: u64 = 0x9e37_79b9_7f4a_7c15;
    const FNV_PRIME_2: u64 = 0x0000_0100_0000_01b3;

    let bytes = input.as_bytes();
    let mut h1 = FNV_OFFSET_1;
    let mut h2 = FNV_OFFSET_2 ^ (bytes.len() as u64);
    for (idx, &b) in bytes.iter().enumerate() {
        h1 ^= u64::from(b);
        h1 = h1.wrapping_mul(FNV_PRIME_1);

        let rev = bytes[bytes.len() - 1 - idx];
        h2 ^= u64::from(rev).wrapping_add((idx as u64).wrapping_mul(0x517c_c1b7_2722_0a95));
        h2 = h2.wrapping_mul(FNV_PRIME_2).rotate_left(7);
    }
    let h1 = splitmix64(h1 ^ (bytes.len() as u64));
    let h2 = splitmix64(h2 ^ h1);
    format!("{h1:016x}{h2:016x}")
}

fn splitmix64(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn remote_disk_cache_dir() -> PathBuf {
    directories::ProjectDirs::from("dev", "zeroview", "ZeroView")
        .map(|dirs| dirs.cache_dir().join("remote_images"))
        .unwrap_or_else(|| std::env::temp_dir().join("zeroview-remote-images"))
}

fn read_disk_cache_hit(url: &str) -> Option<Vec<u8>> {
    read_disk_cache_hit_in(&remote_disk_cache_dir(), url)
}

fn read_disk_cache_hit_in(dir: &Path, url: &str) -> Option<Vec<u8>> {
    let path = dir.join(remote_cache_key_filename(url));
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_REMOTE_IMAGE_BYTES as u64 {
        return None;
    }
    let file = std::fs::File::open(&path).ok()?;
    let mut buf = Vec::with_capacity(meta.len() as usize);
    file.take((MAX_REMOTE_IMAGE_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.is_empty() || buf.len() > MAX_REMOTE_IMAGE_BYTES {
        return None;
    }
    touch_disk_cache_mtime(&path);
    Some(buf)
}

fn touch_disk_cache_mtime(path: &Path) {
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// 原子写盘（同目录临时文件 + `rename`）并在写完后执行磁盘 LRU 配额裁剪；
/// 目录不可写时静默降级为纯内存模式，绝不 panic。
fn write_disk_cache_atomic(url: &str, bytes: &[u8]) {
    write_disk_cache_atomic_in(
        &remote_disk_cache_dir(),
        url,
        bytes,
        REMOTE_DISK_CACHE_MAX_BYTES,
        REMOTE_DISK_CACHE_TARGET_BYTES,
    );
}

fn write_disk_cache_atomic_in(
    dir: &Path,
    url: &str,
    bytes: &[u8],
    max_bytes: u64,
    target_bytes: u64,
) {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    if bytes.is_empty() || bytes.len() > MAX_REMOTE_IMAGE_BYTES {
        return;
    }
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let filename = remote_cache_key_filename(url);
    let target_path = dir.join(&filename);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!(".tmp-{}-{seq}-{filename}.part", std::process::id()));

    let write_ok = std::fs::File::create(&tmp_path)
        .and_then(|mut f| {
            f.write_all(bytes)?;
            f.flush()
        })
        .is_ok();
    if !write_ok {
        let _ = std::fs::remove_file(&tmp_path);
        return;
    }

    if std::fs::rename(&tmp_path, &target_path).is_err() {
        // Windows 上目标文件已存在时 rename 可能报错，尝试删旧后重试一次。
        let _ = std::fs::remove_file(&target_path);
        if std::fs::rename(&tmp_path, &target_path).is_err() {
            let _ = std::fs::remove_file(&tmp_path);
            return;
        }
    }

    prune_disk_cache_lru(dir, max_bytes, target_bytes);
}

/// 当磁盘缓存目录中常规 `.img` 缓存文件总大小超过 `max_bytes` 时，
/// 仅对非隐藏且扩展名为 `.img` 的常规文件按 `mtime` 升序淘汰至不超过 `target_bytes`。
///
/// - 跳过子目录及 `.DS_Store`、`readme.txt` 等非缓存文件（不计入配额也不删除）；
/// - 自动清理 `mtime` 超过 10 分钟的崩溃遗留孤儿 `.tmp-` 临时文件，保留仍在写入的新鲜 `.tmp-` 文件。
pub(crate) fn prune_disk_cache_lru(dir: &Path, max_bytes: u64, target_bytes: u64) {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };

    let now = SystemTime::now();
    let orphan_max_age = Duration::from_secs(ORPHAN_TMP_FILE_MAX_AGE_SECS);
    let mut entries: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total_bytes: u64 = 0;

    for item in read_dir.flatten() {
        let path = item.path();
        let Ok(meta) = item.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let file_name = item.file_name();
        let name = file_name.to_string_lossy();

        if name.starts_with(".tmp-") {
            if let Ok(mtime) = meta.modified()
                && now
                    .duration_since(mtime)
                    .is_ok_and(|age| age > orphan_max_age)
            {
                let _ = std::fs::remove_file(&path);
            }
            continue;
        }

        // 严格限定仅统计与淘汰非隐藏且扩展名为 .img（大小写不敏感）的缓存文件。
        if name.starts_with('.') {
            continue;
        }
        let is_img_ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("img"));
        if !is_img_ext {
            continue;
        }

        let len = meta.len();
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        total_bytes = total_bytes.saturating_add(len);
        entries.push((path, len, mtime));
    }

    if total_bytes <= max_bytes {
        return;
    }

    entries.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(&b.0)));

    for (path, len, _) in entries {
        if total_bytes <= target_bytes {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total_bytes = total_bytes.saturating_sub(len);
        }
    }
}

fn starts_with_ignore_ascii_case(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len()
        && s.is_char_boundary(prefix.len())
        && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn contains_ascii_case_insensitive(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.len() > h.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1x1 透明 PNG 的 Base64 data URI。
    const SAMPLE_PNG_DATA_URI: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

    #[test]
    fn data_uri_decoder_handles_base64_png_svg_and_rejects_non_image_or_oversize() {
        // 1x1 透明 PNG
        let (bytes, mime) =
            decode_data_uri_image(SAMPLE_PNG_DATA_URI).expect("合法 PNG data URI 应解码成功");
        assert!(bytes.starts_with(b"\x89PNG"));
        assert_eq!(mime.as_deref(), Some("image/png"));

        // 省略 '=' 填充且含换行的 Base64 同样兼容
        let unpadded_uri = format!(
            "data:image/png;charset=utf-8;BASE64,\n{}",
            SAMPLE_PNG_DATA_URI
                .split_once(',')
                .unwrap()
                .1
                .trim_end_matches('=')
        );
        let (bytes2, mime2) =
            decode_data_uri_image(&unpadded_uri).expect("无填充/含换行 Base64 应解码成功");
        assert_eq!(bytes2, bytes);
        assert_eq!(mime2.as_deref(), Some("image/png"));

        // URL 编码 SVG
        let svg_uri = "data:image/svg+xml,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20width%3D%2210%22%20height%3D%2210%22%3E%3C%2Fsvg%3E";
        let (svg_bytes, svg_mime) =
            decode_data_uri_image(svg_uri).expect("SVG data URI 应解码成功");
        assert!(String::from_utf8_lossy(&svg_bytes).contains("<svg"));
        assert_eq!(svg_mime.as_deref(), Some("image/svg+xml"));

        // 拒绝非图片 MIME、空子类型与缺省 text/plain
        assert!(decode_data_uri_image("data:text/html;base64,PGgxPmhpPC9oMT4=").is_err());
        assert!(decode_data_uri_image("data:image/;base64,AAAA").is_err());
        assert!(decode_data_uri_image("data:,hello").is_err());
        assert!(decode_data_uri_image("https://example.com/a.png").is_err());

        // 拒绝非法 Base64 字符
        assert!(decode_data_uri_image("data:image/png;base64,!!!invalid!!!").is_err());

        // 非 UTF-8 百分号字节按字节流精确还原
        let (raw_non_utf8, raw_mime) = decode_data_uri_image("data:image/png,%FF%FE%00%01")
            .expect("非 Base64 百分号编码字节应按原始字节还原");
        assert_eq!(raw_non_utf8, vec![0xFF, 0xFE, 0x00, 0x01]);
        assert_eq!(raw_mime.as_deref(), Some("image/png"));

        // 拦截超过 15 MiB 的 Base64 与非 Base64 载荷
        let oversize_b64_len = (MAX_REMOTE_IMAGE_BYTES / 3 + 64) * 4;
        let mut oversize_b64 = String::with_capacity(32 + oversize_b64_len);
        oversize_b64.push_str("data:image/png;base64,");
        for _ in 0..oversize_b64_len {
            oversize_b64.push('A');
        }
        let err_b64 = decode_data_uri_image(&oversize_b64).expect_err("超 15MB Base64 应被拒绝");
        assert!(
            err_b64.contains("15MB"),
            "错误信息应明确提示 15MB: {err_b64}"
        );

        let mut oversize_raw = String::with_capacity(32 + MAX_REMOTE_IMAGE_BYTES + 16);
        oversize_raw.push_str("data:image/svg+xml,");
        for _ in 0..(MAX_REMOTE_IMAGE_BYTES + 16) {
            oversize_raw.push('a');
        }
        let err_raw = decode_data_uri_image(&oversize_raw).expect_err("超 15MB 原始载荷应被拒绝");
        assert!(
            err_raw.contains("15MB"),
            "错误信息应明确提示 15MB: {err_raw}"
        );
    }

    #[test]
    fn decode_image_bytes_bounded_decodes_png_and_svg_offline_in_bgra() {
        // 1. 真实 1x1 纯红 PNG，验证解码尺寸与 BGRA 通道无偏色
        let mut red_png_bytes = Vec::new();
        let red_img = image::RgbaImage::from_pixel(1, 1, Rgba([255, 0, 0, 255]));
        DynamicImage::ImageRgba8(red_img)
            .write_to(&mut Cursor::new(&mut red_png_bytes), ImageFormat::Png)
            .unwrap();
        let (png_render, png_size) = decode_image_bytes_bounded(&red_png_bytes, Some("image/png"))
            .expect("1x1 PNG 应解码成功");
        assert_eq!(png_render.frame_count(), 1);
        assert_eq!(png_size, gpui::size(1.0, 1.0));
        let png_px = png_render.as_bytes(0).expect("应有首帧像素");
        assert_eq!(
            png_px,
            &[0, 0, 255, 255],
            "纯红 RGBA(255,0,0,255) 转为 BGRA 应为 [0,0,255,255]"
        );

        // 2. 真实彩色 SVG（含半透明红块），验证 2x 栅格化、逻辑尺寸、BGRA 通道及反预乘无黑边
        let svg_doc = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20">
            <rect x="0" y="0" width="20" height="20" fill="#ff0000"/>
            <rect x="20" y="0" width="20" height="20" fill="#00ff00" fill-opacity="0.5"/>
        </svg>"##;
        let (svg_render, svg_size) =
            decode_image_bytes_bounded(svg_doc.as_bytes(), Some("image/svg+xml"))
                .expect("SVG 应离线栅格化成功");
        assert_eq!(svg_render.frame_count(), 1);
        assert!((svg_size.width - 40.0).abs() < 0.01);
        assert!((svg_size.height - 20.0).abs() < 0.01);
        let svg_px = svg_render.as_bytes(0).expect("SVG 应有像素");
        // 2x 栅格化 => 80x40 = 3200 像素
        assert_eq!(svg_px.len(), 80 * 40 * 4);
        // 左侧纯红区中心像素 (x=10, y=10) 应为 BGRA [0, 0, 255, 255]
        let red_idx = (10 * 80 + 10) * 4;
        assert_eq!(&svg_px[red_idx..red_idx + 4], &[0, 0, 255, 255]);
        // 右侧半透明纯绿区中心像素 (x=60, y=10) 反预乘后 G 通道应接近 255（而非预乘的 ~128）
        let green_idx = (10 * 80 + 60) * 4;
        assert!(svg_px[green_idx] < 5, "B 通道应接近 0");
        assert!(
            svg_px[green_idx + 1] > 240,
            "反预乘后 G 通道应接近 255，实际: {}",
            svg_px[green_idx + 1]
        );
        assert!(svg_px[green_idx + 2] < 5, "R 通道应接近 0");
        assert!(
            (120..=135).contains(&svg_px[green_idx + 3]),
            "Alpha 应约为 128"
        );

        // 3. 无 hint 的 SVG 嗅探 + 超大画布长边钳位至 MAX_DISPLAY_EDGE_PX + URL 含 "svg" 的 PNG 防误判
        let big_svg = r##"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="2400" height="1200"><rect width="2400" height="1200" fill="#0000ff"/></svg>"##;
        let (big_render, big_size) = decode_image_bytes_bounded(big_svg.as_bytes(), None)
            .expect("无 hint 的 XML 头 SVG 应通过嗅探识别");
        assert!((big_size.width - 2400.0).abs() < 0.01);
        assert!((big_size.height - 1200.0).abs() < 0.01);
        let big_px = big_render.as_bytes(0).unwrap();
        // 长边钳位为 1600 => 1600 x 800
        assert_eq!(big_px.len(), 1600 * 800 * 4);

        // URL 路径含 "svg" 单词但实际是 PNG 时不应误判为 SVG
        let (png_from_svg_url, _) = decode_image_bytes_bounded(
            &red_png_bytes,
            Some("https://example.com/svg-guide/logo.png"),
        )
        .expect("路径含 svg 单词的真实 PNG 不应误判为 SVG");
        assert_eq!(png_from_svg_url.as_bytes(0).unwrap(), &[0, 0, 255, 255]);

        // 含大量中文导致第 2048 字节落在多字节 UTF-8 中间的 SVG 也能正确嗅探
        let mut cn_svg = String::from(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\"><!-- ",
        );
        for _ in 0..800 {
            cn_svg.push('中');
        }
        cn_svg.push_str(" --><rect width=\"16\" height=\"16\" fill=\"#ff0000\"/></svg>");
        assert!(decode_image_bytes_bounded(cn_svg.as_bytes(), None).is_ok());

        // 确认 SVG 与 Mermaid 共享全进程唯一字体库实例
        let db1 = crate::mermaid::shared_svg_fontdb();
        let db2 = crate::mermaid::shared_svg_fontdb();
        assert!(Arc::ptr_eq(&db1, &db2));
    }

    #[test]
    fn decode_image_bytes_bounded_rejects_oversize_gif_and_webp_dimensions_without_oom() {
        // 1. 合法头部声明 10000 x 10000 的 GIF89a（单帧 RGBA = 400 MB > 128 MiB），必须在分配前拦截
        let mut huge_gif = Vec::new();
        huge_gif.extend_from_slice(b"GIF89a");
        huge_gif.extend_from_slice(&10_000u16.to_le_bytes()); // logical screen width
        huge_gif.extend_from_slice(&10_000u16.to_le_bytes()); // logical screen height
        huge_gif.extend_from_slice(&[0x80, 0x00, 0x00]); // packed (GCT 2 colors), bg, aspect
        huge_gif.extend_from_slice(&[0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF]); // 2-color GCT
        // 合法 1x1 首帧图像描述符 + 最小 LZW 载荷 + Trailer
        huge_gif.extend_from_slice(&[0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0]);
        huge_gif.extend_from_slice(&[0x02, 0x02, 0x4C, 0x01, 0x00, 0x3B]);
        let gif_err = decode_image_bytes_bounded(&huge_gif, Some("image/gif"))
            .expect_err("10000x10000 GIF 应因单帧超过 128 MiB 限制被拒绝");
        assert_eq!(
            gif_err, "图片分辨率超出安全限制",
            "GIF 应命中单帧 128 MiB 尺寸拦截，实际: {gif_err}"
        );

        // 2. 合法头部声明 10000 x 10000 的 WebP VP8L（单帧 RGBA = 400 MB > 128 MiB），必须在分配前拦截
        let vp8l_bits: u32 = (10_000 - 1) | ((10_000 - 1) << 14);
        let mut huge_webp = Vec::new();
        huge_webp.extend_from_slice(b"RIFF");
        huge_webp.extend_from_slice(&18u32.to_le_bytes()); // 4 ("WEBP") + 8 (chunk hdr) + 5 (VP8L hdr) + 1 (pad)
        huge_webp.extend_from_slice(b"WEBP");
        huge_webp.extend_from_slice(b"VP8L");
        huge_webp.extend_from_slice(&5u32.to_le_bytes());
        huge_webp.push(0x2F); // VP8L signature
        huge_webp.extend_from_slice(&vp8l_bits.to_le_bytes());
        huge_webp.push(0x00); // RIFF even-byte padding
        let webp_err = decode_image_bytes_bounded(&huge_webp, Some("image/webp"))
            .expect_err("10000x10000 WebP 应因单帧超过 128 MiB 限制被拒绝");
        assert_eq!(
            webp_err, "图片分辨率超出安全限制",
            "WebP 应命中单帧 128 MiB 尺寸拦截，实际: {webp_err}"
        );
    }

    #[test]
    fn remote_cache_key_is_deterministic_and_disk_lru_prunes_oldest() {
        let k1 = remote_cache_key_filename("https://example.com/a.png");
        let k2 = remote_cache_key_filename("https://example.com/a.png");
        let k3 = remote_cache_key_filename("https://example.com/b.png");
        assert_eq!(k1, k2);
        assert_ne!(k1, k3);
        assert!(k1.ends_with(".img"));
        assert!(!k1.contains('/') && !k1.contains('\\'));

        // 验证磁盘 LRU 淘汰逻辑（仅统计与淘汰非隐藏 .img 文件、跳过非缓存文件与子目录、清理超时孤儿 .tmp-）
        let dir = std::env::temp_dir().join(format!("zv_lru_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("nested")).unwrap();
        std::fs::write(dir.join("old.img"), vec![1u8; 60]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        std::fs::write(dir.join("new.img"), vec![2u8; 60]).unwrap();
        // 非缓存文件与子目录（即使体积很大也不应计入配额或被误删）
        std::fs::write(dir.join(".DS_Store"), vec![9u8; 500]).unwrap();
        std::fs::write(dir.join(".hidden.img"), vec![9u8; 500]).unwrap();
        std::fs::write(dir.join("readme.txt"), vec![9u8; 500]).unwrap();
        std::fs::write(dir.join("nested").join("keep.img"), vec![9u8; 500]).unwrap();
        // 新鲜写入中的 .tmp- 保留，超过 10 分钟的孤儿 .tmp- 自动清理
        std::fs::write(dir.join(".tmp-inflight.part"), vec![3u8; 80]).unwrap();
        let orphan_tmp = dir.join(".tmp-stale-orphan.part");
        std::fs::write(&orphan_tmp, vec![4u8; 80]).unwrap();
        if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&orphan_tmp) {
            let stale_time =
                SystemTime::now() - Duration::from_secs(ORPHAN_TMP_FILE_MAX_AGE_SECS + 60);
            let _ = file.set_modified(stale_time);
        }

        prune_disk_cache_lru(&dir, 100, 70);
        assert!(!dir.join("old.img").exists(), "最旧 .img 缓存文件应被淘汰");
        assert!(dir.join("new.img").exists(), "较新 .img 缓存文件应保留");
        assert!(dir.join(".DS_Store").exists(), ".DS_Store 不得被删除");
        assert!(dir.join(".hidden.img").exists(), "隐藏文件不得被删除");
        assert!(dir.join("readme.txt").exists(), "非 .img 文件不得被删除");
        assert!(
            dir.join("nested").join("keep.img").exists(),
            "子目录及其文件不得被删除"
        );
        assert!(
            dir.join(".tmp-inflight.part").exists(),
            "新鲜写入中的临时文件不应被误删"
        );
        assert!(
            !orphan_tmp.exists(),
            "超过 10 分钟的孤儿 .tmp- 文件应被清理"
        );

        // 验证原子写盘、读取命中刷新 mtime 及触发配额淘汰
        let u1 = "https://example.com/lru-1.png";
        let u2 = "https://example.com/lru-2.png";
        let u3 = "https://example.com/lru-3.png";
        let atomic_dir = dir.join("atomic");
        write_disk_cache_atomic_in(&atomic_dir, u1, &[10u8; 60], 150, 120);
        std::thread::sleep(std::time::Duration::from_millis(30));
        write_disk_cache_atomic_in(&atomic_dir, u2, &[20u8; 60], 150, 120);
        std::thread::sleep(std::time::Duration::from_millis(30));
        // 读取 u1 刷新其 mtime，使 u2 成为最旧文件
        assert_eq!(
            read_disk_cache_hit_in(&atomic_dir, u1),
            Some(vec![10u8; 60])
        );
        std::thread::sleep(std::time::Duration::from_millis(30));
        // 写入 u3 后总大小 180 > 150，应淘汰最旧的 u2，保留 u1 与 u3
        write_disk_cache_atomic_in(&atomic_dir, u3, &[30u8; 60], 150, 120);
        assert!(
            atomic_dir.join(remote_cache_key_filename(u1)).exists(),
            "刚读命中的 u1 应刷新 mtime 并保留"
        );
        assert!(
            !atomic_dir.join(remote_cache_key_filename(u2)).exists(),
            "最久未读的 u2 应被淘汰"
        );
        assert!(
            atomic_dir.join(remote_cache_key_filename(u3)).exists(),
            "新写入的 u3 应保留"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn retry_remote_image_clears_failed_state_and_pool_loads_data_uri() {
        let test_url = "https://zv-unit-test.invalid/retry-case-1.png";
        let mut pending = Vec::new();

        // 首次解析应返回 Loading 并入队，重复解析应单飞去重不重复入队
        assert!(matches!(
            resolve_cached_remote_or_data_image(test_url, &mut pending),
            RemoteOrDataImageState::Loading
        ));
        assert_eq!(pending.len(), 1);
        assert!(matches!(
            resolve_cached_remote_or_data_image(test_url, &mut pending),
            RemoteOrDataImageState::Loading
        ));
        assert_eq!(pending.len(), 1, "单飞去重不应重复追加 pending 请求");

        // 模拟后台失败写回后，再次查询应返回 Failed
        let req = pending.pop().unwrap();
        finish_remote_image_load(
            req.cache_key.clone(),
            RemoteCacheEntry::Failed("模拟网络超时".to_string()),
        );
        match resolve_cached_remote_or_data_image(test_url, &mut pending) {
            RemoteOrDataImageState::Failed(msg) => assert!(msg.contains("模拟网络超时")),
            _ => panic!("失败写回后应返回 Failed"),
        }

        // 调用 retry_remote_image 后清除失败态，再次解析重新进入 Loading 并入队
        retry_remote_image(test_url);
        assert!(matches!(
            resolve_cached_remote_or_data_image(test_url, &mut pending),
            RemoteOrDataImageState::Loading
        ));
        assert_eq!(pending.len(), 1, "重试清除失败记录后应重新入队");
        // 清理测试态 inflight
        let req2 = pending.pop().unwrap();
        finish_remote_image_load(
            req2.cache_key,
            RemoteCacheEntry::Failed("cleanup".to_string()),
        );
        retry_remote_image(test_url);

        // 通过独立 zv-net-img 池真实离线加载 data: PNG 并验证线程名与缓存命中
        let mut data_pending = Vec::new();
        let data_state =
            resolve_cached_remote_or_data_image(SAMPLE_PNG_DATA_URI, &mut data_pending);
        if matches!(data_state, RemoteOrDataImageState::Loading) {
            let data_req = data_pending.pop().expect("应生成 data URI 加载请求");
            let (tx, rx) = std::sync::mpsc::channel();
            submit_to_remote_img_pool(move || {
                let thread_name = std::thread::current().name().unwrap_or("").to_string();
                execute_remote_image_request(data_req);
                let _ = tx.send(thread_name);
            });
            let worker_name = rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("zv-net-img 池应在 5 秒内完成任务");
            assert!(
                worker_name.starts_with("zv-net-img-"),
                "远程图片加载必须运行在独立 zv-net-img 池，实际线程名: {worker_name}"
            );
        }
        match resolve_cached_remote_or_data_image(SAMPLE_PNG_DATA_URI, &mut data_pending) {
            RemoteOrDataImageState::Ready(img, sz) => {
                assert_eq!(img.frame_count(), 1);
                assert_eq!(sz, gpui::size(1.0, 1.0));
            }
            _ => panic!("data URI 加载完成后应命中内存缓存并返回 Ready"),
        }
    }

    #[test]
    fn remote_memory_lru_evicts_by_entry_limit_and_pixel_budget_and_refreshes_on_hit() {
        let (png_bytes, _) = decode_data_uri_image(SAMPLE_PNG_DATA_URI).unwrap();
        let (img, sz) = decode_image_bytes_bounded(&png_bytes, Some("image/png")).unwrap();

        // 1. 条目上限 = 2，验证读命中会刷新 LRU 顺序，淘汰真正最久未用的条目
        let mut lru = RemoteMemoryLru::new(2, 1_000_000);
        lru.finish_load(
            "k1".to_string(),
            RemoteCacheEntry::Ready {
                image: Arc::clone(&img),
                size: sz,
                pixels: 100,
            },
        );
        lru.finish_load(
            "k2".to_string(),
            RemoteCacheEntry::Ready {
                image: Arc::clone(&img),
                size: sz,
                pixels: 100,
            },
        );
        // 读命中 k1，使 k2 变成最久未使用
        let mut pending = Vec::new();
        assert!(matches!(
            lru.lookup_or_begin("k1", || panic!("应命中缓存"), &mut pending),
            RemoteOrDataImageState::Ready(_, _)
        ));
        lru.finish_load(
            "k3".to_string(),
            RemoteCacheEntry::Ready {
                image: Arc::clone(&img),
                size: sz,
                pixels: 100,
            },
        );
        assert!(lru.entries.contains_key("k1"), "刚访问过的 k1 不应被淘汰");
        assert!(!lru.entries.contains_key("k2"), "最久未使用的 k2 应被淘汰");
        assert!(lru.entries.contains_key("k3"), "最新写入的 k3 应保留");
        assert_eq!(lru.total_pixels, 200);

        // 2. 像素预算 = 250，写入 200 像素的 k4 应淘汰最旧的 k1 保持总像素 <= 250
        let mut lru_px = RemoteMemoryLru::new(16, 250);
        lru_px.finish_load(
            "a".to_string(),
            RemoteCacheEntry::Ready {
                image: Arc::clone(&img),
                size: sz,
                pixels: 100,
            },
        );
        lru_px.finish_load(
            "b".to_string(),
            RemoteCacheEntry::Ready {
                image: Arc::clone(&img),
                size: sz,
                pixels: 100,
            },
        );
        lru_px.finish_load(
            "c".to_string(),
            RemoteCacheEntry::Ready {
                image: Arc::clone(&img),
                size: sz,
                pixels: 200,
            },
        );
        assert!(!lru_px.entries.contains_key("a"));
        assert!(!lru_px.entries.contains_key("b"));
        assert!(lru_px.entries.contains_key("c"));
        assert_eq!(lru_px.total_pixels, 200);
    }

    #[test]
    fn fetch_remote_image_bytes_validates_scheme_redirects_content_type_and_oversize() {
        use std::io::Write as _;
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

        // 1. 拒绝非 http(s):// 协议
        assert!(fetch_remote_image_bytes("file:///etc/passwd").is_err());
        assert!(fetch_remote_image_bytes("ftp://example.com/a.png").is_err());

        // 2. 重定向 URL 解析与协议事前校验纯函数测试
        assert_eq!(
            resolve_redirect_url("https://a.test/dir/p.png", "/cdn/x.png").unwrap(),
            "https://a.test/cdn/x.png"
        );
        assert_eq!(
            resolve_redirect_url("https://a.test/dir/sub/p.png", "../img/q.png?v=1").unwrap(),
            "https://a.test/dir/img/q.png?v=1"
        );
        assert_eq!(
            resolve_redirect_url("https://a.test/p.png", "//cdn.test/z.png").unwrap(),
            "https://cdn.test/z.png"
        );
        assert!(resolve_redirect_url("https://a.test/p.png", "socks5://127.0.0.1:1080/x").is_err());
        assert!(resolve_redirect_url("https://a.test/p.png", "file:///etc/passwd").is_err());
        assert!(resolve_redirect_url("https://a.test/p.png", "javascript:alert(1)").is_err());

        // 3. 启动本地 loopback 测试服务器（纯离线）覆盖正常下载、302 跳转、恶意重定向拦截、超 5 跳、text/html 早停、超 15MB 拦截
        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定本地环回端口失败");
        let addr = listener.local_addr().unwrap();
        let (png_bytes, _) = decode_data_uri_image(SAMPLE_PNG_DATA_URI).unwrap();
        let png_for_server = png_bytes.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);

        let server = std::thread::spawn(move || {
            let _ = listener.set_nonblocking(true);
            while !stop_srv.load(AtomicOrdering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let mut req_buf = [0u8; 1024];
                        let n = stream.read(&mut req_buf).unwrap_or(0);
                        let req_str = String::from_utf8_lossy(&req_buf[..n]);
                        let path = req_str
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .unwrap_or("/");
                        match path {
                            "/ok.png" => {
                                let header = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    png_for_server.len()
                                );
                                let _ = stream.write_all(header.as_bytes());
                                let _ = stream.write_all(&png_for_server);
                            }
                            "/redir-ok" => {
                                let resp = "HTTP/1.1 302 Found\r\nLocation: /ok.png\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                                let _ = stream.write_all(resp.as_bytes());
                            }
                            "/redir-socks" => {
                                let resp = "HTTP/1.1 302 Found\r\nLocation: socks5://127.0.0.1:1080/evil.png\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                                let _ = stream.write_all(resp.as_bytes());
                            }
                            "/redir-file" => {
                                let resp = "HTTP/1.1 302 Found\r\nLocation: file:///etc/passwd\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                                let _ = stream.write_all(resp.as_bytes());
                            }
                            "/redir-loop" => {
                                let resp = "HTTP/1.1 302 Found\r\nLocation: /redir-loop\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                                let _ = stream.write_all(resp.as_bytes());
                            }
                            "/page.html" => {
                                let body = b"<html><body>not an image</body></html>";
                                let header = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    body.len()
                                );
                                let _ = stream.write_all(header.as_bytes());
                                let _ = stream.write_all(body);
                            }
                            "/huge.png" => {
                                // 不发 Content-Length，直接流式推送超过 15 MiB 字节，测试流式 take 拦截
                                let header = "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nConnection: close\r\n\r\n";
                                let _ = stream.write_all(header.as_bytes());
                                let chunk = vec![0x42u8; 64 * 1024];
                                let mut sent = 0usize;
                                while sent <= MAX_REMOTE_IMAGE_BYTES + 128 * 1024 {
                                    if stream.write_all(&chunk).is_err() {
                                        break;
                                    }
                                    sent += chunk.len();
                                }
                            }
                            _ => {
                                let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                            }
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        // 正常下载
        let (downloaded, ct) = fetch_remote_image_bytes(&format!("http://{addr}/ok.png"))
            .expect("本地环回 PNG 应下载成功");
        assert_eq!(downloaded, png_bytes);
        assert_eq!(ct.as_deref(), Some("image/png"));

        // 302 正常相对跳转成功
        let (redir_bytes, redir_ct) = fetch_remote_image_bytes(&format!("http://{addr}/redir-ok"))
            .expect("302 跳转至 PNG 应成功");
        assert_eq!(redir_bytes, png_bytes);
        assert_eq!(redir_ct.as_deref(), Some("image/png"));

        // 302 -> socks5:// 与 file:// 事前拦截
        let err_socks = fetch_remote_image_bytes(&format!("http://{addr}/redir-socks"))
            .expect_err("重定向到 socks5:// 应被事前拦截");
        assert!(
            err_socks.contains("协议"),
            "错误信息应指明协议受限: {err_socks}"
        );

        let err_file = fetch_remote_image_bytes(&format!("http://{addr}/redir-file"))
            .expect_err("重定向到 file:// 应被事前拦截");
        assert!(
            err_file.contains("协议"),
            "错误信息应指明协议受限: {err_file}"
        );

        // 超过 5 跳重定向被拦截
        let err_loop = fetch_remote_image_bytes(&format!("http://{addr}/redir-loop"))
            .expect_err("超过 5 跳重定向应被拦截");
        assert!(
            err_loop.contains("重定向"),
            "错误信息应指明重定向超限: {err_loop}"
        );

        // 200 text/html 非图片 Content-Type 早停拒绝
        let err_html = fetch_remote_image_bytes(&format!("http://{addr}/page.html"))
            .expect_err("200 text/html 应在读 body 前早停拒绝");
        assert!(
            err_html.contains("不是图片"),
            "错误信息应指明非图片响应: {err_html}"
        );

        // 超 15 MiB 流式拦截
        let err_big = fetch_remote_image_bytes(&format!("http://{addr}/huge.png"))
            .expect_err("超过 15MB 的流式响应应被立即中止");
        assert!(
            err_big.contains("15MB"),
            "错误信息应包含 15MB 提示，实际: {err_big}"
        );

        stop.store(true, AtomicOrdering::Relaxed);
        let _ = server.join();
    }

    #[test]
    fn base64_variants_magic_sniffing_summary_and_preview_decoder() {
        // 1. 生成真实 4x4 PNG 构造 URL-Safe Base64、百分号编码 Base64 与无 MIME 魔数嗅探用例
        let mut png_bytes = Vec::new();
        let img_buf = image::RgbaImage::from_pixel(4, 4, Rgba([12, 180, 240, 255]));
        DynamicImage::ImageRgba8(img_buf)
            .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
            .unwrap();

        let std_b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
        let url_safe_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&png_bytes);
        let pct_b64 = std_b64
            .replace('+', "%2B")
            .replace('/', "%2F")
            .replace('=', "%3D");

        // URL-Safe Base64
        let (dec_url_safe, mime_us) =
            decode_data_uri_image(&format!("data:image/png;base64,{url_safe_b64}"))
                .expect("URL-Safe Base64 应解码成功");
        assert_eq!(dec_url_safe, png_bytes);
        assert_eq!(mime_us.as_deref(), Some("image/png"));

        // 百分号编码 Base64
        let (dec_pct, _) = decode_data_uri_image(&format!("data:image/png;base64,{pct_b64}"))
            .expect("百分号编码 Base64 应解码成功");
        assert_eq!(dec_pct, png_bytes);

        // 省略/通用 MIME 的 PNG 魔数嗅探放行，且仍拒绝非图片文本载荷
        let (dec_generic, sniffed_mime) =
            decode_data_uri_image(&format!("data:application/octet-stream;base64,{std_b64}"))
                .expect("通用二进制 MIME 携带合法 PNG 魔数应自动嗅探通过");
        assert_eq!(dec_generic, png_bytes);
        assert_eq!(sniffed_mime.as_deref(), Some("image/png"));

        let (dec_empty_mime, empty_sniffed) =
            decode_data_uri_image(&format!("data:;base64,{std_b64}"))
                .expect("省略 MIME 携带合法 PNG 魔数应自动嗅探通过");
        assert_eq!(dec_empty_mime, png_bytes);
        assert_eq!(empty_sniffed.as_deref(), Some("image/png"));

        assert!(
            decode_data_uri_image("data:application/octet-stream;base64,SGVsbG8gd29ybGQ=").is_err(),
            "通用 MIME 携带普通文本不应被误判为图片"
        );

        // 2. summarize_data_uri 轻量摘要
        let sum = summarize_data_uri(&format!("data:image/png;base64,{std_b64}"))
            .expect("应成功提取 data URI 摘要");
        assert_eq!(sum.format_label, "PNG");
        assert!(sum.is_base64 && sum.is_image);
        assert!(sum.approx_bytes > 0);
        assert!(!format_approx_bytes(sum.approx_bytes).is_empty());

        // 3. 独立预览窗口高清解码器（光栅与矢量 SVG 分辨率缩放）
        let loaded_png = decode_preview_bytes_at_density(&png_bytes, Some("image/png"), 2.0)
            .expect("预览解码器应成功解码 PNG");
        assert!(!loaded_png.is_vector);
        assert_eq!(loaded_png.format_label, "PNG");
        assert_eq!(loaded_png.natural_size, gpui::size(4.0, 4.0));

        let svg_xml = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 10" width="20" height="10"><rect width="20" height="10" fill="#ff0000"/></svg>"##;
        let svg_1x =
            decode_preview_bytes_at_density(svg_xml.as_bytes(), Some("image/svg+xml"), 1.0)
                .expect("SVG 1x 栅格化应成功");
        let svg_4x =
            decode_preview_bytes_at_density(svg_xml.as_bytes(), Some("image/svg+xml"), 4.0)
                .expect("SVG 4x 栅格化应成功");
        assert!(svg_1x.is_vector && svg_4x.is_vector);
        assert_eq!(svg_1x.natural_size, gpui::size(20.0, 10.0));
        assert_eq!(svg_4x.natural_size, gpui::size(20.0, 10.0));
        assert!(
            svg_4x.image.as_bytes(0).unwrap().len() > svg_1x.image.as_bytes(0).unwrap().len(),
            "高倍率 SVG 重栅格化应产出更高像素密度纹理"
        );
        assert!(is_raw_svg_markup(svg_xml));
    }

    #[test]
    fn local_svg_dimensions_and_premul_unpremultiply_work_cleanly() {
        // 1. 本地 .svg 文件经统一安全解析器正确探测逻辑尺寸，避免无尺寸约束撑破正文
        let tmp_dir =
            std::env::temp_dir().join(format!("zv_svg_probe_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let svg_path = tmp_dir.join("diagram.svg");
        let svg_xml = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 360" width="640" height="360"><rect width="640" height="360" fill="#2563eb"/></svg>"##;
        std::fs::write(&svg_path, svg_xml).expect("write temp svg");
        assert_eq!(local_image_size(&svg_path), Some((640, 360)));
        let _ = std::fs::remove_file(&svg_path);
        let _ = std::fs::remove_dir(&tmp_dir);

        // 2. 预乘 RGBA -> 直通 BGRA 反预乘验证：半透明像素不再发暗
        let mut pixels = [64u8, 32, 0, 128]; // premul RGBA (alpha ≈ 0.502): R≈128, G≈64, B=0
        premul_rgba_to_straight_bgra(&mut pixels);
        assert_eq!(pixels[0], 0); // B
        assert!((pixels[1] as i16 - 64).abs() <= 1); // G
        assert!((pixels[2] as i16 - 128).abs() <= 1); // R
        assert_eq!(pixels[3], 128); // A
    }
}
