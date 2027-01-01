//! Shared arguments and capture settings for native camera subprocesses.

pub const CAPTURE_WIDTH: u32 = 1280;
pub const CAPTURE_HEIGHT: u32 = 720;
pub const CAPTURE_FPS: u32 = 15;

/// Pipe marker written immediately before native permission initialization.
pub const CAPTURE_INITIALIZING: u8 = 0xCA;
/// Pipe marker written after permission is granted and before any frame data.
pub const CAPTURE_READY: u8 = 0xFE;

/// Preferred native dimensions and frame rate for a camera stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureMode {
    pub width: u32,
    pub height: u32,
    pub frames_per_second: u32,
}

impl Default for CaptureMode {
    fn default() -> Self {
        CaptureOptions::default().mode()
    }
}

/// The camera identity passed to the native capture process.
#[derive(Clone)]
pub enum CameraDevice {
    Selector(String),
    AvFoundationId(u64),
}

impl CameraDevice {
    /// Determine whether the device selector can be reused after capture fails.
    #[must_use]
    pub fn reopen_policy(&self) -> ReopenPolicy {
        match self {
            Self::Selector(device) => ReopenPolicy::for_device(device),
            // The supervisor resolves the USB identity again after replugging.
            Self::AvFoundationId(_) => ReopenPolicy::Stop,
        }
    }
}

impl std::fmt::Display for CameraDevice {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Selector(device) => formatter.write_str(device),
            Self::AvFoundationId(id) => write!(formatter, "{id:#018x}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReopenPolicy {
    Stop,
    Retry,
}

#[must_use]
pub fn is_numeric_device_index(selector: &str) -> bool {
    !selector.is_empty() && selector.bytes().all(|character| character.is_ascii_digit())
}

impl ReopenPolicy {
    #[must_use]
    pub fn for_device(device: &str) -> Self {
        if is_numeric_device_index(device) {
            Self::Stop
        } else {
            Self::Retry
        }
    }
}

/// Overrides for the native capture mode.
#[derive(Clone, Copy, Debug, Default, clap::Args)]
pub struct CaptureOptions {
    #[arg(
        long = "camera-width",
        env = "LIVEKIT_CAMERA_WIDTH",
        help = format!("Preferred camera width in pixels (default {CAPTURE_WIDTH})")
    )]
    pub width: Option<std::num::NonZeroU32>,
    #[arg(
        long = "camera-height",
        env = "LIVEKIT_CAMERA_HEIGHT",
        help = format!("Preferred camera height in pixels (default {CAPTURE_HEIGHT})")
    )]
    pub height: Option<std::num::NonZeroU32>,
    #[arg(
        long = "camera-capture-fps",
        env = "LIVEKIT_CAMERA_CAPTURE_FPS",
        help = format!("Preferred native camera frame rate (default {CAPTURE_FPS} fps)")
    )]
    pub frames_per_second: Option<std::num::NonZeroU32>,
}

impl CaptureOptions {
    #[must_use]
    pub fn mode(self) -> CaptureMode {
        CaptureMode {
            width: self.width.map_or(CAPTURE_WIDTH, std::num::NonZeroU32::get),
            height: self
                .height
                .map_or(CAPTURE_HEIGHT, std::num::NonZeroU32::get),
            frames_per_second: self
                .frames_per_second
                .map_or(CAPTURE_FPS, std::num::NonZeroU32::get),
        }
    }
}

/// Convert a positive frame rate into its minimum frame interval.
#[must_use]
pub fn frame_interval(frames_per_second: std::num::NonZeroU32) -> std::time::Duration {
    std::time::Duration::from_nanos(1_000_000_000_u64.div_ceil(u64::from(frames_per_second.get())))
}
