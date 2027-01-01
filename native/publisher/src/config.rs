use crate::error::PublisherError;
pub(crate) use camera_capture_protocol::frame_interval;
pub use camera_capture_protocol::{CameraDevice, CaptureOptions, ReopenPolicy};

use camera_media::CameraName;
use std::num::NonZeroU32;

const DEFAULT_STREAM_FPS: NonZeroU32 = NonZeroU32::new(15).expect("positive default frame rate");
const DEFAULT_MAX_BITRATE: u64 = 1_500_000;

/// A named native camera and the operating-system identifier used to open it.
#[derive(Clone)]
pub struct CameraConfiguration {
    pub(crate) name: CameraName,
    device: CameraDevice,
    pub publishing: PublishingOptions,
    pub(crate) publication_number: usize,
}

impl CameraConfiguration {
    /// Reject invalid camera names and empty selectors.
    pub fn new(name: String, device: String) -> Result<Self, PublisherError> {
        Self::for_device(name, CameraDevice::Selector(device))
    }

    pub fn for_device(name: String, device: CameraDevice) -> Result<Self, PublisherError> {
        let name = CameraName::try_from(name)?;
        if matches!(&device, CameraDevice::Selector(selector) if selector.is_empty()) {
            return Err(PublisherError::Configuration(
                "camera device cannot be empty".into(),
            ));
        }
        Ok(Self {
            name,
            device,
            publishing: PublishingOptions::default(),
            publication_number: 1,
        })
    }

    #[must_use]
    pub fn name(&self) -> &str {
        self.name.as_str()
    }

    #[must_use]
    pub fn device(&self) -> &CameraDevice {
        &self.device
    }
}

/// Video publishing choices shared by native integrations and the CLI.
#[derive(Clone, Debug, Default, clap::Args)]
pub struct PublishingOptions {
    #[command(flatten)]
    pub capture: CaptureOptions,
    #[arg(
        long = "camera-stream-fps",
        env = "LIVEKIT_CAMERA_STREAM_FPS",
        help = format!("Maximum conversion and publishing frame rate (default {DEFAULT_STREAM_FPS} fps)")
    )]
    pub stream_frames_per_second: Option<NonZeroU32>,
    #[arg(
        long = "camera-max-bitrate",
        env = "LIVEKIT_CAMERA_MAX_BITRATE",
        help = format!("Maximum encoded video bitrate per camera in bits per second (default {DEFAULT_MAX_BITRATE})")
    )]
    pub max_bitrate: Option<NonZeroU32>,
    /// Clockwise rotation of published frames in degrees.
    #[arg(
        long = "camera-rotation",
        env = "LIVEKIT_CAMERA_ROTATION",
        value_enum,
        default_value_t
    )]
    pub rotation: CameraRotation,
    /// Read live orientation from a file containing one rotation in degrees.
    #[arg(long = "camera-rotation-file", env = "LIVEKIT_CAMERA_ROTATION_FILE")]
    pub rotation_file: Option<std::path::PathBuf>,
    /// Requested video codec; the SDK falls back if unavailable.
    #[arg(
        long = "video-codec",
        env = "LIVEKIT_CAMERA_CODEC",
        value_enum,
        default_value_t
    )]
    pub codec: CameraCodec,
    /// Report publishing performance every five seconds.
    #[arg(long = "camera-diagnostics", env = "LIVEKIT_CAMERA_DIAGNOSTICS")]
    pub diagnostics: bool,
    /// Atomically publish encoder and frame age metrics to a Prometheus textfile.
    #[arg(long = "camera-metrics-file", env = "LIVEKIT_CAMERA_METRICS_FILE")]
    pub metrics_file: Option<std::path::PathBuf>,
}

impl PublishingOptions {
    /// The maximum frame rate for decoding and publishing the captured frames.
    #[must_use]
    pub fn stream_frame_rate(&self) -> NonZeroU32 {
        self.stream_frames_per_second.unwrap_or(DEFAULT_STREAM_FPS)
    }

    pub(crate) fn maximum_bitrate(&self) -> u64 {
        self.max_bitrate
            .map_or(DEFAULT_MAX_BITRATE, |rate| u64::from(rate.get()))
    }
}

/// Physical rotation applied to the native publisher's captured pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum CameraRotation {
    #[default]
    #[value(name = "0")]
    Degrees0,
    #[value(name = "90")]
    Degrees90,
    #[value(name = "180")]
    Degrees180,
    #[value(name = "270")]
    Degrees270,
}

impl CameraRotation {
    pub(crate) fn dimensions(self, width: u32, height: u32) -> (u32, u32) {
        match self {
            Self::Degrees90 | Self::Degrees270 => (height, width),
            Self::Degrees0 | Self::Degrees180 => (width, height),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, clap::ValueEnum)]
pub enum CameraCodec {
    #[default]
    Vp8,
    H264,
}

impl CameraCodec {
    #[must_use]
    pub fn livekit_codec(self) -> livekit::options::VideoCodec {
        match self {
            Self::Vp8 => livekit::options::VideoCodec::VP8,
            Self::H264 => livekit::options::VideoCodec::H264,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_preference_and_stream_limit_have_independent_defaults() {
        for (capture_rate, stream_rate, expected) in [
            (None, None, (15, 15)),
            (NonZeroU32::new(30), None, (30, 15)),
            (None, NonZeroU32::new(8), (15, 8)),
        ] {
            let publishing = PublishingOptions {
                capture: CaptureOptions {
                    frames_per_second: capture_rate,
                    ..CaptureOptions::default()
                },
                stream_frames_per_second: stream_rate,
                ..PublishingOptions::default()
            };
            assert_eq!(
                (
                    publishing.capture.mode().frames_per_second,
                    publishing.stream_frame_rate().get()
                ),
                expected,
            );
        }
    }

    #[test]
    fn camera_configuration_validates_selectors_and_preserves_reopen_policy()
    -> Result<(), PublisherError> {
        assert!(CameraConfiguration::new("../front".into(), "0".into()).is_err());
        assert!(CameraConfiguration::new("front".into(), String::new()).is_err());

        let camera =
            CameraConfiguration::for_device("front".into(), CameraDevice::AvFoundationId(1))?;
        assert_eq!(camera.device().reopen_policy(), ReopenPolicy::Stop);
        for selector in ["0", "12", "0002", "99999999999999999999"] {
            let camera = CameraConfiguration::new("front".into(), selector.into())?;
            assert_eq!(camera.device().reopen_policy(), ReopenPolicy::Stop);
        }
        for selector in [
            "/dev/video0",
            "/run/cameras/cam_chest",
            "/dev/v4l/by-id/usb-camera",
            "0x123macos",
        ] {
            let camera = CameraConfiguration::new("front".into(), selector.into())?;
            assert_eq!(camera.device().reopen_policy(), ReopenPolicy::Retry);
        }
        Ok(())
    }
}
