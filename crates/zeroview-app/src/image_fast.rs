use futures::Future;
use gpui::{
    App, Asset, Context, ElementId, ImageCacheError, ImageSource, Img, InteractiveElement,
    RenderImage, Stateful, img,
};
use image::{
    AnimationDecoder, DynamicImage, Frame, ImageError, ImageFormat, Rgba,
    codecs::{gif::GifDecoder, webp::WebPDecoder},
    imageops::FilterType,
};
use smallvec::SmallVec;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use zeroview_export::resolve_image_path_candidates;

/// 静态图按此长边缩放后再上传纹理。
const MAX_DISPLAY_EDGE_PX: u32 = 1600;
/// 动画帧按更小的长边解码：显示宽度通常只有几百 px，纹理总量才可控。
const MAX_ANIMATION_EDGE_PX: u32 = 900;
const MAX_ANIMATION_FRAMES: usize = 240;
/// 动画纹理预算（像素总量，24M ≈ 96MB RGBA）。超限退回首帧静态图。
const MAX_ANIMATION_PIXELS: u64 = 24_000_000;
/// 本地图片尺寸/存在性缓存上限，超出后按 FIFO 淘汰最旧条目，避免周期性整表清空。
const IMAGE_PROBE_CACHE_LIMIT: usize = 1024;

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
pub fn probe_local_image_blocking(
    doc_dir: Option<&Path>,
    raw_url: &str,
) -> CachedLocalImage {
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

/// 读取本地图片的原始像素尺寸（只解析文件头，带进程内 FIFO 缓存）。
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
    let size = image::image_dimensions(path).ok();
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

/// 同一路径的图片复用稳定元素 id，GPUI 才会为多帧图片持续驱动动画帧。
fn stable_img_id(path: &Path) -> ElementId {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    ElementId::Name(format!("zv-local-img-{}", hasher.finish()).into())
}

/// Loads local raster images with bounded memory and CPU:
/// - Animated GIF/WebP data is decoded frame-by-frame within a pixel budget so it plays like a
///   browser; oversized animations fall back to frame 0 instead of expanding into gigabytes of RAM.
/// - Oversized frames are downscaled cleanly before texture upload.
pub fn fast_local_img(path: PathBuf) -> Stateful<Img> {
    let id = stable_img_id(&path);
    let is_svg = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    if is_svg {
        return img(path).id(id);
    }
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
            let frames = match image::guess_format(&bytes) {
                Ok(ImageFormat::Gif) => decode_gif_frames(&bytes)?,
                Ok(ImageFormat::WebP) => decode_webp_frames(&bytes)?,
                Ok(fmt) => vec![static_frame(
                    image::load_from_memory_with_format(&bytes, fmt)?.into_rgba8(),
                )],
                Err(_) => vec![static_frame(image::load_from_memory(&bytes)?.into_rgba8())],
            };
            Ok(Arc::new(RenderImage::new(SmallVec::from_iter(frames))))
        })
    }
}

/// 单帧图片：按静态预算缩放并转成 GPUI 的原生 BGRA 像素布局。
fn static_frame(rgba: image::RgbaImage) -> Frame {
    let mut frame = Frame::new(rgba);
    scale_frame(&mut frame, MAX_DISPLAY_EDGE_PX);
    to_bgra(frame.buffer_mut());
    frame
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
    for px_bytes in buffer.chunks_exact_mut(4) {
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

fn decode_gif_frames(bytes: &[u8]) -> Result<Vec<Frame>, ImageError> {
    let decoder = GifDecoder::new(Cursor::new(bytes))?;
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
