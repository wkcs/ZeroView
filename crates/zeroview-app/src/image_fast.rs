use futures::Future;
use gpui::{
    App, Asset, ElementId, ImageCacheError, ImageSource, Img, InteractiveElement, RenderImage,
    Stateful, img,
};
use image::{
    AnimationDecoder, DynamicImage, Frame, ImageError, ImageFormat, Rgba,
    codecs::{gif::GifDecoder, webp::WebPDecoder},
    imageops::FilterType,
};
use smallvec::SmallVec;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// 静态图按此长边缩放后再上传纹理。
const MAX_DISPLAY_EDGE_PX: u32 = 1600;
/// 动画帧按更小的长边解码：显示宽度通常只有几百 px，纹理总量才可控。
const MAX_ANIMATION_EDGE_PX: u32 = 900;
const MAX_ANIMATION_FRAMES: usize = 240;
/// 动画纹理预算（像素总量，24M ≈ 96MB RGBA）。超限退回首帧静态图。
const MAX_ANIMATION_PIXELS: u64 = 24_000_000;

/// 读取本地图片的原始像素尺寸（只解析文件头，带进程内缓存）。
///
/// HTML `<img width="100%">` 之类的百分比宽度需要原始宽高比才能算出精确高度，
/// 否则 GPUI 会按未约束的自然尺寸占位，渲染出大块留白。
pub fn local_image_size(path: &Path) -> Option<(u32, u32)> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Option<(u32, u32)>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(hit) = guard.get(path)
    {
        return *hit;
    }
    let size = image::image_dimensions(path).ok();
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 1024 {
            guard.clear();
        }
        guard.insert(path.to_path_buf(), size);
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
        async move {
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
        }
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
