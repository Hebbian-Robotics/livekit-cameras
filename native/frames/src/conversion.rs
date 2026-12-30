use crate::CameraFrame;
use livekit::webrtc::video_frame::{
    VideoBuffer, VideoFormatType, VideoRotation, native::VideoFrameBufferExt,
};
use std::{sync::Arc, time::Instant};

/// Convert a decoded video frame to an upright JPEG.
///
/// # Errors
/// Returns an error when dimensions, conversion or JPEG encoding are invalid.
pub fn camera_frame(
    buffer: &livekit::webrtc::video_frame::I420Buffer,
    rotation: VideoRotation,
    captured_at_unix_ns: Option<u128>,
    received_at: Instant,
) -> Result<CameraFrame, FrameError> {
    let jpeg = encode_jpeg(buffer, rotation).ok_or(FrameError::InvalidImage)?;
    let (width, height) = match rotation {
        VideoRotation::VideoRotation90 | VideoRotation::VideoRotation270 => {
            (buffer.height(), buffer.width())
        }
        _ => (buffer.width(), buffer.height()),
    };
    Ok(CameraFrame {
        jpeg,
        width,
        height,
        captured_at_unix_ns,
        received_at,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("invalid image dimensions, conversion or JPEG encoding")]
    InvalidImage,
}

fn encode_jpeg(
    buffer: &livekit::webrtc::video_frame::I420Buffer,
    rotation: VideoRotation,
) -> Option<Arc<[u8]>> {
    let width = buffer.width();
    let height = buffer.height();
    if width == 0 || height == 0 {
        return None;
    }
    let mut rgba = vec![0; usize::try_from(width.checked_mul(height)?.checked_mul(4)?).ok()?];
    buffer.to_argb(
        VideoFormatType::ABGR,
        &mut rgba,
        width.checked_mul(4)?,
        i32::try_from(width).ok()?,
        i32::try_from(height).ok()?,
    );
    // WebRTC's ABGR format stores R, G, B, A in memory. TurboJPEG can skip
    // the fourth byte without an intermediate RGB allocation.
    #[cfg(target_os = "linux")]
    if matches!(rotation, VideoRotation::VideoRotation0) {
        return turbo_jpeg(&rgba, width, height, turbojpeg::PixelFormat::RGBX);
    }
    let (out_width, out_height) = match rotation {
        VideoRotation::VideoRotation90 | VideoRotation::VideoRotation270 => (height, width),
        _ => (width, height),
    };
    let mut rgb =
        vec![0; usize::try_from(out_width.checked_mul(out_height)?.checked_mul(3)?).ok()?];
    for y in 0..height {
        for x in 0..width {
            let (target_x, target_y) = match rotation {
                VideoRotation::VideoRotation0 => (x, y),
                VideoRotation::VideoRotation90 => (height - 1 - y, x),
                VideoRotation::VideoRotation180 => (width - 1 - x, height - 1 - y),
                VideoRotation::VideoRotation270 => (y, width - 1 - x),
            };
            let source = usize::try_from((y * width + x) * 4).ok()?;
            let target = usize::try_from((target_y * out_width + target_x) * 3).ok()?;
            rgb[target..target + 3].copy_from_slice(&rgba[source..source + 3]);
        }
    }
    #[cfg(target_os = "linux")]
    {
        turbo_jpeg(&rgb, out_width, out_height, turbojpeg::PixelFormat::RGB)
    }
    #[cfg(not(target_os = "linux"))]
    {
        camera_media::rgb_to_jpeg(out_width, out_height, &rgb)
            .ok()
            .map(Arc::from)
    }
}

#[cfg(target_os = "linux")]
fn turbo_jpeg(
    pixels: &[u8],
    width: u32,
    height: u32,
    format: turbojpeg::PixelFormat,
) -> Option<Arc<[u8]>> {
    let width = usize::try_from(width).ok()?;
    let image = turbojpeg::Image {
        pixels,
        width,
        height: usize::try_from(height).ok()?,
        pitch: width.checked_mul(format.size())?,
        format,
    };
    let jpeg = turbojpeg::compress(image, 85, turbojpeg::Subsamp::None).ok()?;
    Some(Arc::from(&jpeg[..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jpeg_preserves_colors_and_video_rotation() -> Result<(), Box<dyn std::error::Error>> {
        let mut buffer = livekit::webrtc::video_frame::I420Buffer::new(32, 16);
        let (luma, chroma_blue, chroma_red) = buffer.data_mut();
        // Red on the left and blue on the right in limited-range BT.601.
        for (plane, stride, left, right) in [
            (luma, 32, 81, 41),
            (chroma_blue, 16, 90, 240),
            (chroma_red, 16, 240, 110),
        ] {
            for row in plane.chunks_mut(stride) {
                row[..stride / 2].fill(left);
                row[stride / 2..].fill(right);
            }
        }
        for (rotation, dimensions, red, blue) in [
            (VideoRotation::VideoRotation0, (32, 16), (4, 8), (28, 8)),
            (VideoRotation::VideoRotation90, (16, 32), (8, 4), (8, 28)),
            (VideoRotation::VideoRotation180, (32, 16), (28, 8), (4, 8)),
            (VideoRotation::VideoRotation270, (16, 32), (8, 28), (8, 4)),
        ] {
            let frame = camera_frame(&buffer, rotation, Some(123), Instant::now())?;
            assert_eq!((frame.width, frame.height), dimensions);
            assert_eq!(frame.captured_at_unix_ns, Some(123));
            let image = image::load_from_memory(&frame.jpeg)?.to_rgb8();
            assert_eq!(image.dimensions(), dimensions);
            let [red_value, green_value, blue_value] = image.get_pixel(red.0, red.1).0;
            assert!(red_value > 245 && green_value < 10 && blue_value < 10);
            let [red_value, green_value, blue_value] = image.get_pixel(blue.0, blue.1).0;
            assert!(red_value < 10 && green_value < 10 && blue_value > 245);
        }
        Ok(())
    }
}
