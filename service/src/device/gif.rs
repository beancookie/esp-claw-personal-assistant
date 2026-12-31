//! GIF conversion for the personal-assistant "动图" page.
//!
//! The device firmware can only decode JPEG/PNG still images, so the Hub
//! converts one uploaded GIF into a versioned package of JPEG frames plus a
//! `manifest.json` describing frame durations. Nothing is persisted on the
//! Hub; the original GIF bytes live only for the duration of the request.

use std::io::Cursor;

use image::codecs::gif::GifDecoder;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::{resize, FilterType};
use image::{AnimationDecoder, ExtendedColorType, ImageDecoder, Rgb, RgbImage, RgbaImage};
use serde::{Deserialize, Serialize};

/// Maximum accepted original GIF size (20 MiB).
pub const MAX_GIF_UPLOAD_BYTES: u64 = 20 * 1024 * 1024;
/// Maximum converted frame package size (10 MiB).
pub const MAX_GIF_CONVERTED_BYTES: u64 = 10 * 1024 * 1024;
/// Maximum accepted source width or height.
pub const MAX_GIF_SOURCE_DIMENSION: u32 = 1024;
/// Maximum accepted source frame count.
pub const MAX_GIF_SOURCE_FRAMES: usize = 120;
/// Maximum number of resampled frames after conversion.
pub const MAX_GIF_OUTPUT_FRAMES: usize = 240;
/// Device display canvas limit (fit inside 360x360 without upscaling).
pub const MAX_GIF_DISPLAY_SIZE: u32 = 360;
/// Target output frame interval (~8 fps).
pub const GIF_FRAME_INTERVAL_MS: u64 = 125;
/// Device background colour used to flatten transparent GIF pixels.
const GIF_BACKGROUND: [u8; 3] = [0xF2, 0xEF, 0xE7];
const JPEG_QUALITY: u8 = 82;

#[derive(Debug, Clone)]
pub struct GifError {
    pub status: u16,
    pub message: String,
}

impl GifError {
    fn bad(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            message: message.into(),
        }
    }

    fn too_large(message: impl Into<String>) -> Self {
        Self {
            status: 413,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct GifFrameData {
    pub file: String,
    pub duration_ms: u32,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct GifConversion {
    pub width: u32,
    pub height: u32,
    pub frame_count: usize,
    pub duration_ms: u64,
    pub frames: Vec<GifFrameData>,
    pub manifest: Vec<u8>,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GifManifest {
    pub version: u32,
    pub package: String,
    pub source_name: String,
    pub source_bytes: u64,
    pub width: u32,
    pub height: u32,
    pub frame_count: usize,
    pub duration_ms: u64,
    pub frames: Vec<GifManifestFrame>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GifManifestFrame {
    pub file: String,
    pub duration_ms: u32,
}

/// Parse and validate a frame-package manifest stored on the device.
pub fn parse_manifest(source: &[u8]) -> Result<GifManifest, GifError> {
    let manifest: GifManifest = serde_json::from_slice(source)
        .map_err(|error| GifError::bad(format!("动图清单无效：{error}")))?;
    if manifest.version != 1 {
        return Err(GifError::bad("动图清单版本不受支持"));
    }
    if manifest.width == 0
        || manifest.height == 0
        || manifest.width > MAX_GIF_DISPLAY_SIZE
        || manifest.height > MAX_GIF_DISPLAY_SIZE
    {
        return Err(GifError::bad("动图清单尺寸无效"));
    }
    if manifest.frames.is_empty()
        || manifest.frames.len() > MAX_GIF_OUTPUT_FRAMES
        || manifest.frame_count != manifest.frames.len()
    {
        return Err(GifError::bad("动图清单帧数无效"));
    }
    if manifest.duration_ms == 0 {
        return Err(GifError::bad("动图清单时长无效"));
    }
    let mut total = 0u64;
    for (index, frame) in manifest.frames.iter().enumerate() {
        if frame.duration_ms == 0 || frame.duration_ms > 60_000 {
            return Err(GifError::bad("动图帧时长无效"));
        }
        if frame.file != format!("f{index:04}.jpg") {
            return Err(GifError::bad("动图帧文件名无效"));
        }
        total += u64::from(frame.duration_ms);
    }
    if total == 0 {
        return Err(GifError::bad("动图清单时长无效"));
    }
    Ok(manifest)
}

fn is_gif_magic(source: &[u8]) -> bool {
    source.starts_with(b"GIF87a") || source.starts_with(b"GIF89a")
}

fn frame_delay_ms(frame: &image::Frame) -> u32 {
    let (numer, denom) = frame.delay().numer_denom_ms();
    let ms = if denom == 0 {
        0
    } else {
        (u64::from(numer) + u64::from(denom) / 2) / u64::from(denom)
    };
    // Browsers treat 0/10 ms delays as 100 ms so animations stay visible.
    if ms < 20 {
        100
    } else {
        ms.min(10_000) as u32
    }
}

fn target_dimensions(width: u32, height: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= MAX_GIF_DISPLAY_SIZE {
        return (width, height);
    }
    let scale = f64::from(MAX_GIF_DISPLAY_SIZE) / f64::from(longest);
    let target_w = ((f64::from(width) * scale).round() as u32).max(1);
    let target_h = ((f64::from(height) * scale).round() as u32).max(1);
    (target_w, target_h)
}

fn flatten_and_resize(source: &RgbaImage, width: u32, height: u32) -> RgbImage {
    let mut flattened = RgbImage::new(source.width(), source.height());
    for (x, y, pixel) in source.enumerate_pixels() {
        let alpha = u32::from(pixel[3]);
        let inverse = 255 - alpha;
        let blend = |channel: u8, background: u8| -> u8 {
            ((u32::from(channel) * alpha + u32::from(background) * inverse + 127) / 255) as u8
        };
        flattened.put_pixel(
            x,
            y,
            Rgb([
                blend(pixel[0], GIF_BACKGROUND[0]),
                blend(pixel[1], GIF_BACKGROUND[1]),
                blend(pixel[2], GIF_BACKGROUND[2]),
            ]),
        );
    }
    if flattened.dimensions() == (width, height) {
        flattened
    } else {
        resize(&flattened, width, height, FilterType::Triangle)
    }
}

fn encode_jpeg(image: &RgbImage) -> Result<Vec<u8>, GifError> {
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY);
    encoder
        .encode(
            image.as_raw(),
            image.width(),
            image.height(),
            ExtendedColorType::Rgb8,
        )
        .map_err(|error| GifError::bad(format!("GIF 帧编码失败：{error}")))?;
    Ok(bytes)
}

/// Convert one GIF into JPEG frames and a manifest.
///
/// The GIF is decoded twice: the first pass validates limits and collects frame
/// delays, then output sample times are computed; the second pass scales and
/// encodes only the frames needed by the resampled timeline. Consecutive
/// samples that map to the same source frame are merged into one output frame
/// with the combined duration so the loop duration stays exact.
pub fn convert_gif(
    source: &[u8],
    source_name: &str,
    package: &str,
) -> Result<GifConversion, GifError> {
    if source.is_empty() {
        return Err(GifError::bad("GIF 文件为空"));
    }
    if source.len() as u64 > MAX_GIF_UPLOAD_BYTES {
        return Err(GifError::too_large(format!(
            "GIF 文件超过最大上传大小（{} MiB）",
            MAX_GIF_UPLOAD_BYTES / (1024 * 1024)
        )));
    }
    if !is_gif_magic(source) {
        return Err(GifError::bad("仅支持 GIF 动图文件"));
    }

    // Pass 1: header validation, frame count and delays.
    let decoder = GifDecoder::new(Cursor::new(source))
        .map_err(|error| GifError::bad(format!("GIF 解码失败：{error}")))?;
    let (source_width, source_height) = decoder.dimensions();
    if source_width == 0 || source_height == 0 {
        return Err(GifError::bad("GIF 尺寸无效"));
    }
    if source_width > MAX_GIF_SOURCE_DIMENSION || source_height > MAX_GIF_SOURCE_DIMENSION {
        return Err(GifError::bad(format!(
            "GIF 最大边长不能超过 {MAX_GIF_SOURCE_DIMENSION} 像素"
        )));
    }
    let mut delays: Vec<u32> = Vec::new();
    for frame in decoder.into_frames() {
        let frame =
            frame.map_err(|error| GifError::bad(format!("GIF 解码失败：{error}")))?;
        if delays.len() >= MAX_GIF_SOURCE_FRAMES {
            return Err(GifError::bad(format!(
                "GIF 源帧数超过限制（最多 {MAX_GIF_SOURCE_FRAMES} 帧）"
            )));
        }
        delays.push(frame_delay_ms(&frame));
    }
    if delays.is_empty() {
        return Err(GifError::bad("GIF 不包含任何帧"));
    }
    let total_ms: u64 = delays.iter().map(|delay| u64::from(*delay)).sum();
    if total_ms == 0 {
        return Err(GifError::bad("GIF 循环时长无效"));
    }
    let sampled_count =
        ((total_ms + GIF_FRAME_INTERVAL_MS / 2) / GIF_FRAME_INTERVAL_MS).max(1) as usize;
    if sampled_count > MAX_GIF_OUTPUT_FRAMES {
        return Err(GifError::bad(format!(
            "GIF 循环时长过长（最多约 {} 秒），请缩短后再上传",
            (MAX_GIF_OUTPUT_FRAMES as u64 * GIF_FRAME_INTERVAL_MS) / 1000
        )));
    }
    let sample_times: Vec<u64> = (0..sampled_count)
        .map(|index| total_ms * index as u64 / sampled_count as u64)
        .collect();
    let sample_durations: Vec<u32> = (0..sampled_count)
        .map(|index| {
            let start = total_ms * index as u64 / sampled_count as u64;
            let end = total_ms * (index + 1) as u64 / sampled_count as u64;
            (end - start).max(1) as u32
        })
        .collect();

    let (target_width, target_height) = target_dimensions(source_width, source_height);

    // Pass 2: scale and encode each needed source frame once.
    let decoder = GifDecoder::new(Cursor::new(source))
        .map_err(|error| GifError::bad(format!("GIF 解码失败：{error}")))?;
    let mut frames: Vec<GifFrameData> = Vec::new();
    let mut out_index = 0usize;
    let mut source_start = 0u64;
    for (source_index, frame) in decoder.into_frames().enumerate() {
        let frame =
            frame.map_err(|error| GifError::bad(format!("GIF 解码失败：{error}")))?;
        let delay = delays.get(source_index).copied().unwrap_or(100);
        let source_end = source_start + u64::from(delay);
        let first_out = out_index;
        while out_index < sample_times.len() && sample_times[out_index] < source_end {
            out_index += 1;
        }
        if out_index > first_out {
            let duration_ms: u32 = sample_durations[first_out..out_index]
                .iter()
                .copied()
                .fold(0u64, |sum, value| sum + u64::from(value))
                .min(u64::from(u32::MAX)) as u32;
            let scaled = flatten_and_resize(frame.buffer(), target_width, target_height);
            let jpeg = encode_jpeg(&scaled)?;
            frames.push(GifFrameData {
                file: format!("f{:04}.jpg", frames.len()),
                duration_ms,
                bytes: jpeg,
            });
        }
        source_start = source_end;
        if out_index >= sample_times.len() {
            break;
        }
    }
    if out_index < sample_times.len() || frames.is_empty() {
        return Err(GifError::bad("GIF 帧数据不完整"));
    }

    let manifest_frames: Vec<GifManifestFrame> = frames
        .iter()
        .map(|frame| GifManifestFrame {
            file: frame.file.clone(),
            duration_ms: frame.duration_ms,
        })
        .collect();
    let manifest = GifManifest {
        version: 1,
        package: package.to_string(),
        source_name: source_name.to_string(),
        source_bytes: source.len() as u64,
        width: target_width,
        height: target_height,
        frame_count: frames.len(),
        duration_ms: total_ms,
        frames: manifest_frames,
    };
    let manifest_bytes = serde_json::to_vec(&manifest)
        .map_err(|error| GifError::bad(format!("生成动图清单失败：{error}")))?;
    let total_bytes = frames
        .iter()
        .map(|frame| frame.bytes.len() as u64)
        .sum::<u64>()
        + manifest_bytes.len() as u64;
    if total_bytes > MAX_GIF_CONVERTED_BYTES {
        return Err(GifError::too_large(format!(
            "转换后的动图超过 {} MiB 限制，请缩短时长或降低尺寸",
            MAX_GIF_CONVERTED_BYTES / (1024 * 1024)
        )));
    }
    Ok(GifConversion {
        width: target_width,
        height: target_height,
        frame_count: frames.len(),
        duration_ms: total_ms,
        frames,
        manifest: manifest_bytes,
        total_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Frame, Rgba, RgbaImage};

    fn encode_gif(frames: Vec<(RgbaImage, u32)>) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            encoder.set_repeat(Repeat::Infinite).unwrap();
            for (image, delay_ms) in frames {
                let frame = Frame::from_parts(image, 0, 0, Delay::from_numer_denom_ms(delay_ms, 1));
                encoder.encode_frame(frame).unwrap();
            }
        }
        bytes
    }

    fn solid_frame(width: u32, height: u32, color: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(width, height, Rgba(color))
    }

    #[test]
    fn converts_and_resamples_gif() {
        let gif = encode_gif(vec![
            (solid_frame(64, 32, [255, 0, 0, 255]), 250),
            (solid_frame(64, 32, [0, 0, 255, 255]), 250),
        ]);
        let converted = convert_gif(&gif, "test.gif", "gif-1-1").unwrap();
        assert_eq!((converted.width, converted.height), (64, 32));
        assert_eq!(converted.frame_count, 2);
        assert_eq!(converted.duration_ms, 500);
        let manifest: serde_json::Value = serde_json::from_slice(&converted.manifest).unwrap();
        assert_eq!(manifest["version"], 1);
        assert_eq!(manifest["package"], "gif-1-1");
        assert_eq!(manifest["source_bytes"], gif.len() as u64);
        assert_eq!(manifest["frame_count"], 2);
        assert_eq!(manifest["frames"][0]["file"], "f0000.jpg");
        assert_eq!(manifest["frames"][0]["duration_ms"], 250);
        assert_eq!(manifest["frames"][1]["duration_ms"], 250);
        assert!(converted.total_bytes > 0);
    }

    #[test]
    fn scales_down_and_flattens_transparency() {
        let gif = encode_gif(vec![(solid_frame(720, 360, [0, 0, 0, 0]), 100)]);
        let converted = convert_gif(&gif, "alpha.gif", "gif-1-2").unwrap();
        assert_eq!((converted.width, converted.height), (360, 180));
        let frame = image::load_from_memory(&converted.frames[0].bytes)
            .unwrap()
            .to_rgb8();
        assert_eq!(frame.dimensions(), (360, 180));
        // Transparent pixels are flattened onto the light device background.
        let pixel = frame.get_pixel(10, 10);
        assert!(pixel[0] > 220 && pixel[1] > 220 && pixel[2] > 200);
    }

    #[test]
    fn rejects_non_gif_and_oversized_dimensions() {
        let err = convert_gif(b"not a gif", "x.gif", "gif-1-3").unwrap_err();
        assert_eq!(err.status, 400);
        let gif = encode_gif(vec![(solid_frame(1100, 10, [255, 0, 0, 255]), 100)]);
        let err = convert_gif(&gif, "wide.gif", "gif-1-4").unwrap_err();
        assert_eq!(err.status, 400);
        assert!(err.message.contains("最大边长"));
    }

    #[test]
    fn rejects_too_many_source_frames() {
        let mut frames = Vec::new();
        for index in 0..121 {
            frames.push((
                solid_frame(4, 4, [(index % 255) as u8, 0, 0, 255]),
                100,
            ));
        }
        let gif = encode_gif(frames);
        let err = convert_gif(&gif, "many.gif", "gif-1-5").unwrap_err();
        assert_eq!(err.status, 400);
        assert!(err.message.contains("源帧数"));
    }
}
