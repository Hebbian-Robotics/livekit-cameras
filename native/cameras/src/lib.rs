//! Native camera capture, JPEG and planar I420 without a publishing transport.
pub mod config;
pub mod conversion;
mod error;
pub use config::validate_camera_name;
pub use error::CameraError;

use conversion::{I420Frame, rgb_to_i420_reusing, rgb_to_jpeg};
use nokhwa::{
    Camera,
    pixel_format::RgbFormat,
    utils::{
        ApiBackend, CameraFormat, CameraIndex, CameraInfo, FrameFormat, RequestedFormat,
        RequestedFormatType,
    },
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const CAPTURE_WIDTH: u32 = 1280;
pub const CAPTURE_HEIGHT: u32 = 720;
pub const CAPTURE_FPS: u32 = 15;

/// Initialize camera permissions before enumeration or opening a device.
///
/// # Errors
/// Returns an error if permission is denied or the native callback disconnects.
pub fn initialize() -> Result<(), CameraError> {
    let (permission_sender, permission_receiver) = std::sync::mpsc::sync_channel(1);
    nokhwa::nokhwa_initialize(move |allowed| {
        let _ = permission_sender.send(allowed);
    });
    if permission_receiver
        .recv()
        .map_err(|_| CameraError::InitializationDisconnected)?
    {
        Ok(())
    } else {
        Err(CameraError::PermissionDenied)
    }
}

fn native_backend() -> Result<ApiBackend, CameraError> {
    backend_for_platform(std::env::consts::OS)
}

fn backend_for_platform(platform: &str) -> Result<ApiBackend, CameraError> {
    match platform {
        "linux" => Ok(ApiBackend::Video4Linux),
        "macos" => Ok(ApiBackend::AVFoundation),
        "windows" => Ok(ApiBackend::MediaFoundation),
        _ => Err(CameraError::UnsupportedPlatform),
    }
}

/// Enumerate identifiers accepted by `CameraCapture::open`.
///
/// # Errors
/// Returns native enumeration or unsupported-platform errors.
pub fn list_cameras() -> Result<Vec<CameraInfo>, CameraError> {
    Ok(nokhwa::query(native_backend()?)?)
}

fn device_index(device: &str) -> Result<CameraIndex, CameraError> {
    if device.bytes().all(|character| character.is_ascii_digit()) && !device.is_empty() {
        return Ok(CameraIndex::Index(device.parse().map_err(|_| {
            CameraError::Configuration(format!("camera index out of range: {device}"))
        })?));
    }
    if cfg!(target_os = "linux") {
        // nokhwa's V4L2 backend accepts indices only. Resolve stable symlinks first.
        let resolved = std::fs::canonicalize(device)?;
        let index_text = resolved
            .to_str()
            .and_then(|path| path.strip_prefix("/dev/video"))
            .ok_or_else(|| {
                CameraError::Configuration(format!(
                    "expected a /dev/videoN device or symlink, got {device}"
                ))
            })?;
        let index = index_text
            .parse()
            .map_err(|_| CameraError::Configuration(format!("invalid V4L2 device: {device}")))?;
        Ok(CameraIndex::Index(index))
    } else {
        Ok(CameraIndex::String(device.to_owned()))
    }
}

#[cfg(any(target_os = "macos", test))]
fn exact_avfoundation_index(
    expected_id: u64,
    identifiers: impl Iterator<Item = String>,
) -> Result<CameraIndex, CameraError> {
    let mut matching_ids = identifiers.filter(|id| {
        id.strip_prefix("0x")
            .and_then(|hex| u64::from_str_radix(hex, 16).ok())
            == Some(expected_id)
    });
    let id = matching_ids.next().ok_or_else(|| {
        CameraError::Configuration(format!(
            "AVFoundation camera {expected_id:#018x} is unavailable"
        ))
    })?;
    if matching_ids.next().is_some() {
        return Err(CameraError::Configuration(format!(
            "Multiple AVFoundation cameras matched {expected_id:#018x}"
        )));
    }
    // SAFETY: Opening by the unique ID avoids reinterpreting an index if the inventory changes.
    Ok(CameraIndex::String(id))
}

#[derive(Debug)]
pub struct CapturedFrame {
    /// Receipt time immediately after native capture, before colour conversion.
    pub captured_at_unix_ns: u128,
    /// Native timestamp, when supplied; its clock domain is backend-specific.
    pub backend_timestamp: Option<Duration>,
    pub i420: I420Frame,
    /// JPEG bytes, empty for video-only conversion.
    pub jpeg: Vec<u8>,
    pub capture_wait: Duration,
    pub conversion_latency: Duration,
}

/// A freshly dequeued native frame, before color conversion.
pub struct RawCapturedFrame {
    buffer: nokhwa::Buffer,
    captured_at_unix_ns: u128,
    capture_wait: Duration,
}

/// Preferred native dimensions and frame rate for a camera stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureMode {
    pub width: u32,
    pub height: u32,
    pub frames_per_second: u32,
}

impl Default for CaptureMode {
    fn default() -> Self {
        Self {
            width: CAPTURE_WIDTH,
            height: CAPTURE_HEIGHT,
            frames_per_second: CAPTURE_FPS,
        }
    }
}

pub struct CameraCapture {
    camera: Camera,
}

impl CameraCapture {
    /// Open an index, Linux path/symlink, or native identifier on macOS or Windows.
    /// Prefer MJPEG on USB; fall back to native decodable formats (e.g. macOS NV12).
    ///
    /// # Errors
    /// Returns configuration or native errors for absent, busy or unsupported devices.
    pub fn open(device: &str) -> Result<Self, CameraError> {
        Self::open_with_mode(device, CaptureMode::default())
    }

    /// Open a device using the supported format closest to the requested mode.
    ///
    /// # Errors
    /// Returns configuration or native errors for absent, busy or unsupported devices.
    pub fn open_with_mode(device: &str, mode: CaptureMode) -> Result<Self, CameraError> {
        Self::open_index(device_index(device)?, device, mode)
    }

    /// Enumerate and open the unique `AVFoundation` camera with this USB capture ID.
    ///
    /// # Errors
    /// Returns an error if `AVFoundation` is unavailable or the ID has no unique match.
    pub fn open_avfoundation_id(expected_id: u64) -> Result<Self, CameraError> {
        Self::open_avfoundation_id_with_mode(expected_id, CaptureMode::default())
    }

    /// Open a camera by its unique `AVFoundation` ID with the requested capture mode.
    ///
    /// # Errors
    /// Returns an error if `AVFoundation` is unavailable or the ID has no unique match.
    pub fn open_avfoundation_id_with_mode(
        expected_id: u64,
        mode: CaptureMode,
    ) -> Result<Self, CameraError> {
        #[cfg(target_os = "macos")]
        {
            let discovered_ids = list_cameras()?
                .into_iter()
                .map(|device| device.misc())
                .collect::<Vec<_>>();
            let index = exact_avfoundation_index(expected_id, discovered_ids.iter().cloned())
                .inspect_err(|error| {
                    tracing::debug!(
                        expected_id = format_args!("{expected_id:#018x}"),
                        ?discovered_ids,
                        %error,
                        "AVFoundation camera match failed",
                    );
                })?;
            Self::open_index(index, &format!("{expected_id:#018x}"), mode)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (expected_id, mode);
            Err(CameraError::UnsupportedPlatform)
        }
    }

    fn open_index(
        index: CameraIndex,
        device: &str,
        mode: CaptureMode,
    ) -> Result<Self, CameraError> {
        #[cfg(target_os = "macos")]
        let formats = nokhwa_bindings_macos::AVCaptureDevice::new(&index)?.supported_formats()?;
        #[cfg(not(target_os = "macos"))]
        let formats = Camera::with_backend(
            index.clone(),
            RequestedFormat::new::<RgbFormat>(RequestedFormatType::None),
            native_backend()?,
        )?
        .compatible_camera_formats()?;
        let selected = select_capture_format(formats, mode).ok_or_else(|| {
            CameraError::Configuration(format!("no RGB-decodable format for {device}"))
        })?;
        let mut camera = Camera::with_backend(
            index,
            RequestedFormat::new::<RgbFormat>(RequestedFormatType::Exact(selected)),
            native_backend()?,
        )?;
        camera.open_stream()?;
        Ok(Self { camera })
    }

    #[must_use]
    pub fn format(&self) -> CameraFormat {
        self.camera.camera_format()
    }

    /// Read a native frame promptly, before potentially slow color conversion.
    ///
    /// # Errors
    /// Returns native capture or clock errors.
    pub fn read_raw_frame(&mut self) -> Result<RawCapturedFrame, CameraError> {
        let capture_started = Instant::now();
        let buffer = self.camera.frame()?;
        Ok(RawCapturedFrame {
            buffer,
            captured_at_unix_ns: SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
            capture_wait: capture_started.elapsed(),
        })
    }

    /// Read one frame and produce both encodings with one shared timestamp.
    ///
    /// # Errors
    /// Returns capture, decode, clock or conversion errors.
    pub fn capture(&mut self) -> Result<CapturedFrame, CameraError> {
        self.read_raw_frame()?.convert(true, Vec::new())
    }
}

fn select_capture_format(
    formats: impl IntoIterator<Item = CameraFormat>,
    mode: CaptureMode,
) -> Option<CameraFormat> {
    use nokhwa::FormatDecoder;
    let prefer_mjpeg_over_mode = mode == CaptureMode::default();
    formats
        .into_iter()
        .filter(|format| RgbFormat::FORMATS.contains(&format.format()))
        .min_by_key(|format| {
            let is_not_mjpeg = format.format() != FrameFormat::MJPEG;
            (
                prefer_mjpeg_over_mode && is_not_mjpeg,
                u64::from(format.width().abs_diff(mode.width))
                    + u64::from(format.height().abs_diff(mode.height)),
                format.frame_rate().abs_diff(mode.frames_per_second),
                is_not_mjpeg,
            )
        })
}

impl RawCapturedFrame {
    /// Convert a native frame for streaming without the unused JPEG encoding.
    ///
    /// # Errors
    /// Returns decode or conversion errors.
    pub fn into_video(self) -> Result<CapturedFrame, CameraError> {
        self.into_video_reusing(Vec::new())
    }

    /// Convert a video frame using storage recovered from an earlier I420 frame.
    ///
    /// # Errors
    /// Returns decode or conversion errors.
    pub fn into_video_reusing(self, storage: Vec<u8>) -> Result<CapturedFrame, CameraError> {
        self.convert(false, storage)
    }

    fn convert(self, include_jpeg: bool, storage: Vec<u8>) -> Result<CapturedFrame, CameraError> {
        let conversion_started = Instant::now();
        // Nokhwa's optional MJPEG decoder and WebRTC both link JPEG symbols;
        // use the pure-Rust image decoder so they can coexist under strict linkers.
        let rgb = if self.buffer.source_frame_format() == FrameFormat::MJPEG {
            let data = self.buffer.buffer();
            let decoded = image::load_from_memory_with_format(data, image::ImageFormat::Jpeg)
                .or_else(|original_error| {
                    // Some UVC MJPEG frames omit standard Huffman tables. The AVI1
                    // marker tells the decoder to supply those defaults.
                    if !data.starts_with(&[0xff, 0xd8]) {
                        return Err(original_error);
                    }
                    let mut mjpeg = Vec::with_capacity(data.len() + 9);
                    mjpeg.extend_from_slice(&data[..2]);
                    mjpeg.extend_from_slice(b"\xff\xe0\x00\x07AVI1\0");
                    mjpeg.extend_from_slice(&data[2..]);
                    image::load_from_memory_with_format(&mjpeg, image::ImageFormat::Jpeg)
                })?
                .into_rgb8();
            let resolution = self.buffer.resolution();
            if decoded.width() != resolution.width() || decoded.height() != resolution.height() {
                return Err(camera_media::MediaError::InvalidFrame.into());
            }
            decoded
        } else {
            self.buffer.decode_image::<RgbFormat>()?
        };
        // ImageBuffer permits trailing bytes; encode only its declared pixels.
        let rgb_length = usize::try_from(u64::from(rgb.width()) * u64::from(rgb.height()) * 3)
            .map_err(|_| camera_media::MediaError::InvalidFrame)?;
        let pixels = rgb
            .as_raw()
            .get(..rgb_length)
            .ok_or(camera_media::MediaError::InvalidFrame)?;
        let i420 = rgb_to_i420_reusing(rgb.width(), rgb.height(), pixels, storage)?;
        let jpeg = if include_jpeg {
            rgb_to_jpeg(rgb.width(), rgb.height(), pixels)?
        } else {
            Vec::new()
        };
        Ok(CapturedFrame {
            captured_at_unix_ns: self.captured_at_unix_ns,
            backend_timestamp: self.buffer.capture_timestamp(),
            i420,
            jpeg,
            capture_wait: self.capture_wait,
            conversion_latency: conversion_started.elapsed(),
        })
    }
}

impl Drop for CameraCapture {
    fn drop(&mut self) {
        let _ = self.camera.stop_stream();
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "Test assertions fail immediately on unexpected outcomes"
)]
mod platform_tests {
    use super::*;

    #[test]
    fn smaller_capture_mode_can_select_a_native_format_over_mjpeg() {
        use nokhwa::utils::Resolution;

        let hd_mjpeg = CameraFormat::new(Resolution::new(1280, 720), FrameFormat::MJPEG, 30);
        let smaller_30fps = CameraFormat::new(Resolution::new(640, 480), FrameFormat::YUYV, 30);
        let smaller_15fps = CameraFormat::new(Resolution::new(640, 480), FrameFormat::YUYV, 15);
        let formats = [hd_mjpeg, smaller_30fps, smaller_15fps];

        assert_eq!(
            select_capture_format(formats, CaptureMode::default()),
            Some(hd_mjpeg)
        );
        assert_eq!(
            select_capture_format(
                formats,
                CaptureMode {
                    width: 640,
                    height: 480,
                    frames_per_second: 15
                }
            ),
            Some(smaller_15fps)
        );
    }

    #[test]
    fn mjpeg_capture_converts_to_video_and_preserves_receipt_time() -> Result<(), CameraError> {
        let jpeg = rgb_to_jpeg(2, 2, &[255, 0, 0].repeat(4))?;
        let frame = RawCapturedFrame {
            buffer: nokhwa::Buffer::new(
                nokhwa::utils::Resolution::new(2, 2),
                &jpeg,
                FrameFormat::MJPEG,
            ),
            captured_at_unix_ns: 123,
            capture_wait: Duration::ZERO,
        };
        let converted = frame.into_video()?;
        assert_eq!(converted.captured_at_unix_ns, 123);
        assert_eq!((converted.i420.width, converted.i420.height), (2, 2));
        assert_eq!(converted.i420.data.len(), 6);
        assert!(
            converted
                .i420
                .planes()?
                .y
                .iter()
                .all(|value| (60..100).contains(value))
        );
        assert_eq!(converted.jpeg.len(), 0);
        Ok(())
    }

    #[test]
    fn mjpeg_without_huffman_tables_uses_standard_tables() -> Result<(), CameraError> {
        let jpeg = rgb_to_jpeg(2, 2, &[255, 0, 0].repeat(4))?;
        let mut without_tables = jpeg[..2].to_vec();
        let mut offset = 2;
        while jpeg[offset + 1] != 0xda {
            let segment_length =
                usize::from(u16::from_be_bytes([jpeg[offset + 2], jpeg[offset + 3]]));
            let segment_end = offset + 2 + segment_length;
            if jpeg[offset + 1] != 0xc4 {
                without_tables.extend_from_slice(&jpeg[offset..segment_end]);
            }
            offset = segment_end;
        }
        without_tables.extend_from_slice(&jpeg[offset..]);
        let frame = RawCapturedFrame {
            buffer: nokhwa::Buffer::new(
                nokhwa::utils::Resolution::new(2, 2),
                &without_tables,
                FrameFormat::MJPEG,
            ),
            captured_at_unix_ns: 123,
            capture_wait: Duration::ZERO,
        };
        let converted = frame.into_video()?;
        assert!(
            converted
                .i420
                .planes()?
                .y
                .iter()
                .all(|value| (60..100).contains(value))
        );
        Ok(())
    }

    #[test]
    fn each_supported_platform_selects_its_native_backend() {
        assert_eq!(
            backend_for_platform("windows").unwrap(),
            ApiBackend::MediaFoundation
        );
        assert_eq!(
            backend_for_platform("macos").unwrap(),
            ApiBackend::AVFoundation
        );
        assert_eq!(
            backend_for_platform("linux").unwrap(),
            ApiBackend::Video4Linux
        );
        assert!(backend_for_platform("other").is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::{CameraError, CameraIndex, exact_avfoundation_index};

    #[test]
    fn avfoundation_open_keeps_the_unique_id_when_other_cameras_come_first()
    -> Result<(), CameraError> {
        let expected = 0x1470_0000_1234_abcd;
        let webcam = "0x146000001234abcd";
        let wrist = "0x147000001234abcd";
        assert_eq!(
            exact_avfoundation_index(expected, [webcam, wrist].into_iter().map(str::to_owned))?,
            CameraIndex::String(wrist.to_owned())
        );
        assert!(
            exact_avfoundation_index(expected, [webcam].into_iter().map(str::to_owned)).is_err()
        );
        assert!(
            exact_avfoundation_index(expected, [wrist, wrist].into_iter().map(str::to_owned))
                .is_err()
        );
        Ok(())
    }
}
