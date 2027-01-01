use std::sync::Arc;

use camera_media::{CameraName, I420Frame};
use camera_recording::{OutputError, RecordingError};
use livekit::webrtc::video_frame::VideoRotation;

use crate::{RecorderError, VideoEvent, VideoOutput};

struct RoomOutput(Arc<dyn VideoOutput>);

impl camera_recording::VideoOutput for RoomOutput {
    /// Accept an Annex B H.264 packet at its Unix timestamp in nanoseconds.
    fn video(&self, camera: &str, timestamp: u64, packet: Vec<u8>) -> Result<(), OutputError> {
        self.0.video(camera, timestamp, packet).map_err(Into::into)
    }

    fn event(&self, event: VideoEvent<'_>) -> Result<(), OutputError> {
        self.0.event(event).map_err(Into::into)
    }
}

impl From<RecordingError> for RecorderError {
    fn from(error: RecordingError) -> Self {
        match error {
            RecordingError::Io(error) => Self::Io(error),
            RecordingError::Media(error) => Self::Media(error),
            RecordingError::InvalidData(detail) => Self::InvalidData(detail),
            RecordingError::Process { operation, status } => Self::Process { operation, status },
            RecordingError::Timeout(operation) => Self::Timeout(operation),
            RecordingError::Output(error) => match error.downcast::<Self>() {
                Ok(original) => *original,
                Err(error) => Self::Output(error.to_string()),
            },
        }
    }
}

pub struct CameraWriter(camera_recording::CameraWriter);

impl CameraWriter {
    /// Validate the camera name before the first frame starts the encoder.
    pub fn new(
        camera: String,
        hardware: bool,
        archive: Arc<dyn VideoOutput>,
    ) -> Result<Self, RecorderError> {
        Ok(Self::for_camera(
            CameraName::try_from(camera)?,
            hardware,
            archive,
        ))
    }

    pub fn for_camera(camera: CameraName, hardware: bool, archive: Arc<dyn VideoOutput>) -> Self {
        Self(camera_recording::CameraWriter::for_camera(
            camera,
            hardware,
            Arc::new(RoomOutput(archive)),
        ))
    }

    /// Encode a frame at its Unix timestamp in nanoseconds.
    pub fn write(
        &mut self,
        frame: &I420Frame,
        rotation: VideoRotation,
        timestamp: u64,
    ) -> Result<(), RecorderError> {
        let rotation = match rotation {
            VideoRotation::VideoRotation0 => camera_recording::VideoRotation::Degrees0,
            VideoRotation::VideoRotation90 => camera_recording::VideoRotation::Degrees90,
            VideoRotation::VideoRotation180 => camera_recording::VideoRotation::Degrees180,
            VideoRotation::VideoRotation270 => camera_recording::VideoRotation::Degrees270,
        };
        Ok(self.0.write(frame, rotation, timestamp)?)
    }

    /// Finalize the active segment.
    pub fn finish(&mut self) -> Result<(), RecorderError> {
        Ok(self.0.finish()?)
    }
}
