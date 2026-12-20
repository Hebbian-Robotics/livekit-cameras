use crate::error::PublisherError;
pub(crate) use camera_capture_protocol::frame_interval;
pub use camera_capture_protocol::{CameraDevice, CaptureOptions, ReopenPolicy};

/// A named native camera and the operating-system identifier used to open it.
#[derive(Clone)]
pub struct CameraConfiguration {
    name: String,
    device: CameraDevice,
    pub publishing: PublishingOptions,
    pub(crate) publication_number: usize,
}

impl CameraConfiguration {
    /// Parse a camera name and device identifier at the input boundary.
    ///
    /// # Errors
    /// Returns an error if the name is invalid or the device identifier is empty.
    pub fn new(name: String, device: String) -> Result<Self, PublisherError> {
        Self::for_device(name, CameraDevice::Selector(device))
    }

    /// Configure a named camera using a native device selector.
    ///
    /// # Errors
    /// Returns an error for an invalid name or an empty explicit selector.
    pub fn for_device(name: String, device: CameraDevice) -> Result<Self, PublisherError> {
        camera_media::validate_camera_name(&name)?;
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
        &self.name
    }

    #[must_use]
    pub fn device(&self) -> &CameraDevice {
        &self.device
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU32;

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
                    publishing.stream_frame_rate()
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

/// Video publishing choices shared by native integrations and the CLI.
#[derive(Clone, Debug, Default, clap::Args)]
pub struct PublishingOptions {
    #[command(flatten)]
    pub capture: CaptureOptions,
    /// Maximum conversion and publishing frame rate. Defaults to 15 fps.
    #[arg(long = "camera-stream-fps", env = "LIVEKIT_CAMERA_STREAM_FPS")]
    pub stream_frames_per_second: Option<std::num::NonZeroU32>,
    /// Maximum encoded video bitrate per camera in bits per second (default 1500000).
    #[arg(long = "camera-max-bitrate", env = "LIVEKIT_CAMERA_MAX_BITRATE")]
    pub max_bitrate: Option<std::num::NonZeroU32>,
    /// Clockwise rotation of published frames in degrees.
    #[arg(
        long = "camera-rotation",
        env = "LIVEKIT_CAMERA_ROTATION",
        value_enum,
        default_value = "0"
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
        default_value = "vp8"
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
    pub fn stream_frame_rate(&self) -> u32 {
        self.stream_frames_per_second
            .map_or(15, std::num::NonZeroU32::get)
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
