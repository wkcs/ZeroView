use futures::Future;
use gpui::{App, Asset, ImageCacheError, ImageSource, Img, RenderImage, img};
use image::{
    AnimationDecoder, DynamicImage, Frame, ImageFormat, Rgba,
    codecs::{gif::GifDecoder, webp::WebPDecoder},
    imageops::FilterType,
};
use smallvec::SmallVec;
use std::io::{self, Cursor};
use std::path::PathBuf;
use std::sync::Arc;

const MAX_DISPLAY_EDGE_PX: u32 = 1600;

/// Loads local raster images with bounded memory and CPU:
/// - Animated GIF/WebP decodes frame 0 only instead of expanding every frame into gigabytes of RAM.
/// - Oversized images are downscaled cleanly before texture upload.
pub fn fast_local_img(path: PathBuf) -> Img {
    let is_svg = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    if is_svg {
        return img(path);
    }
    let source = ImageSource::Custom(Arc::new(move |window, cx| {
        window.use_asset::<FastLocalImageAsset>(&path, cx)
    }));
    img(source)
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
            let mut rgba = match image::guess_format(&bytes) {
                Ok(ImageFormat::Gif) => {
                    let decoder = GifDecoder::new(Cursor::new(&bytes))?;
                    let first =
                        decoder.into_frames().next().transpose()?.ok_or_else(|| {
                            io::Error::new(io::ErrorKind::InvalidData, "empty gif")
                        })?;
                    first.into_buffer()
                }
                Ok(ImageFormat::WebP) => {
                    let mut decoder = WebPDecoder::new(Cursor::new(&bytes))?;
                    if decoder.has_animation() {
                        let _ = decoder.set_background_color(Rgba([0, 0, 0, 0]));
                        let first = decoder.into_frames().next().transpose()?.ok_or_else(|| {
                            io::Error::new(io::ErrorKind::InvalidData, "empty webp")
                        })?;
                        first.into_buffer()
                    } else {
                        DynamicImage::from_decoder(decoder)?.into_rgba8()
                    }
                }
                Ok(fmt) => image::load_from_memory_with_format(&bytes, fmt)?.into_rgba8(),
                Err(_) => image::load_from_memory(&bytes)?.into_rgba8(),
            };

            let (w, h) = rgba.dimensions();
            if w > MAX_DISPLAY_EDGE_PX || h > MAX_DISPLAY_EDGE_PX {
                rgba = DynamicImage::ImageRgba8(rgba)
                    .resize(
                        MAX_DISPLAY_EDGE_PX,
                        MAX_DISPLAY_EDGE_PX,
                        FilterType::Triangle,
                    )
                    .into_rgba8();
            }

            // Convert RGBA to GPUI's native BGRA pixel layout
            for px_bytes in rgba.chunks_exact_mut(4) {
                px_bytes.swap(0, 2);
            }

            Ok(Arc::new(RenderImage::new(SmallVec::from_elem(
                Frame::new(rgba),
                1,
            ))))
        }
    }
}
