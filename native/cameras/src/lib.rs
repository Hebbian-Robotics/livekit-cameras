//! Native camera capture, JPEG and planar I420 without a publishing transport.
mod backoff;
pub mod capture_process;
pub mod config;
mod error;
#[cfg(target_os = "linux")]
mod mjpeg;
pub use camera_capture_protocol::{CAPTURE_FPS, CAPTURE_HEIGHT, CAPTURE_WIDTH, CaptureMode};
pub use error::CameraError;

use camera_media::{I420Frame, rgb_to_i420_reusing, rgb_to_jpeg};
use nokhwa::{
    Camera,
    pixel_format::RgbFormat,
    utils::{
        ApiBackend, CameraFormat, CameraIndex, CameraInfo, FrameFormat, RequestedFormat,
        RequestedFormatType,
    },
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
    match std::env::consts::OS {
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
    if camera_capture_protocol::is_numeric_device_index(device) {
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
    // An index could identify a different camera by the time it opens.
    Ok(CameraIndex::String(id))
}

#[derive(Debug)]
pub struct VideoFrame {
    /// Receipt time immediately after native capture, before colour conversion.
    pub captured_at_unix_ns: u128,
    /// Native timestamp, when supplied; its clock domain is backend-specific.
    pub backend_timestamp: Option<Duration>,
    pub i420: I420Frame,
    pub capture_wait: Duration,
    pub conversion_latency: Duration,
}

#[derive(Debug)]
pub struct Snapshot {
    pub video: VideoFrame,
    pub jpeg: Vec<u8>,
}

pub use Snapshot as CapturedFrame;

/// A freshly dequeued native frame, before color conversion.
pub struct RawCapturedFrame {
    buffer: nokhwa::Buffer,
    captured_at_unix_ns: u128,
    capture_wait: Duration,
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
    pub fn capture(&mut self) -> Result<Snapshot, CameraError> {
        self.read_raw_frame()?.into_snapshot()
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
    pub fn into_snapshot(self) -> Result<Snapshot, CameraError> {
        let conversion_started = Instant::now();
        let (i420, pixels) = self.decode(Vec::new())?;
        let jpeg = rgb_to_jpeg(i420.width(), i420.height(), &pixels)?;
        Ok(Snapshot {
            video: self.video_frame(i420, conversion_started),
            jpeg,
        })
    }

    pub fn into_video(self) -> Result<VideoFrame, CameraError> {
        self.into_video_reusing(Vec::new())
    }

    /// Convert a video frame using storage recovered from an earlier I420 frame.
    pub fn into_video_reusing(self, storage: Vec<u8>) -> Result<VideoFrame, CameraError> {
        let conversion_started = Instant::now();
        let (i420, _) = self.decode(storage)?;
        Ok(self.video_frame(i420, conversion_started))
    }

    fn decode(&self, storage: Vec<u8>) -> Result<(I420Frame, Vec<u8>), CameraError> {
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
        let (width, height) = rgb.dimensions();
        let mut pixels = rgb.into_raw();
        let length = (u64::from(width) * u64::from(height))
            .checked_mul(3)
            .and_then(|length| usize::try_from(length).ok())
            .ok_or(camera_media::MediaError::InvalidFrame)?;
        pixels.truncate(length);
        let i420 = rgb_to_i420_reusing(width, height, &pixels, storage)?;
        Ok((i420, pixels))
    }

    fn video_frame(self, i420: I420Frame, conversion_started: Instant) -> VideoFrame {
        VideoFrame {
            captured_at_unix_ns: self.captured_at_unix_ns,
            backend_timestamp: self.buffer.capture_timestamp(),
            i420,
            capture_wait: self.capture_wait,
            conversion_latency: conversion_started.elapsed(),
        }
    }
}

impl Drop for CameraCapture {
    fn drop(&mut self) {
        let _ = self.camera.stop_stream();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nokhwa::utils::Resolution;

    #[test]
    fn default_capture_prefers_mjpeg_but_explicit_modes_prioritize_size_and_rate() {
        let hd_mjpeg = CameraFormat::new(Resolution::new(1280, 720), FrameFormat::MJPEG, 30);
        let hd_native = CameraFormat::new(Resolution::new(1280, 720), FrameFormat::YUYV, 15);
        let smaller_30fps = CameraFormat::new(Resolution::new(640, 480), FrameFormat::YUYV, 30);
        let smaller_15fps = CameraFormat::new(Resolution::new(640, 480), FrameFormat::YUYV, 15);
        let formats = [hd_native, hd_mjpeg, smaller_30fps, smaller_15fps];

        assert_eq!(
            select_capture_format(formats, CaptureMode::default()),
            Some(hd_mjpeg)
        );
        let smaller_mode = CaptureMode {
            width: 640,
            height: 480,
            frames_per_second: 15,
        };
        assert_eq!(
            select_capture_format(formats, smaller_mode),
            Some(smaller_15fps)
        );
    }

    #[test]
    fn mjpeg_with_or_without_huffman_tables_preserves_pixels_and_receipt_time()
    -> Result<(), CameraError> {
        let jpeg = rgb_to_jpeg(2, 2, &[255, 0, 0].repeat(4))?;
        // Strip the DHT segments before the start of scan to simulate abbreviated UVC frames.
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
        assert!(without_tables.len() < jpeg.len());
        let frame = |bytes: &[u8]| RawCapturedFrame {
            buffer: nokhwa::Buffer::new(Resolution::new(2, 2), bytes, FrameFormat::MJPEG),
            captured_at_unix_ns: 123,
            capture_wait: Duration::ZERO,
        };
        let snapshot = frame(&without_tables).into_snapshot()?;
        let image = image::load_from_memory_with_format(&snapshot.jpeg, image::ImageFormat::Jpeg)?
            .into_rgb8();
        assert_eq!(image.dimensions(), (2, 2));
        assert!(
            image
                .pixels()
                .all(|pixel| pixel[0] > 245 && pixel[1] < 10 && pixel[2] < 10)
        );
        for video in [frame(&jpeg).into_video()?, snapshot.video] {
            assert_eq!(video.captured_at_unix_ns, 123);
            assert_red_video(&video.i420);
        }
        Ok(())
    }

    pub(super) fn assert_red_video(frame: &camera_media::I420Frame) {
        // Limited-range BT.601 red, allowing for lossy JPEG encoding.
        assert_eq!((frame.width(), frame.height()), (2, 2));
        let planes = frame.planes();
        assert!(planes.y.iter().all(|sample| sample.abs_diff(81) <= 2));
        assert!(planes.u[0].abs_diff(90) <= 2);
        assert!(planes.v[0].abs_diff(240) <= 2);
    }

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
