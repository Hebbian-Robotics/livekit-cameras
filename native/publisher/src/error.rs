#[derive(Debug, thiserror::Error)]
pub enum PublisherError {
    #[cfg(feature = "embedded-capture")]
    #[error(transparent)]
    Camera(#[from] cameras::CameraError),
    #[error(transparent)]
    Media(#[from] camera_media::MediaError),
    #[error("LiveKit room: {0}")]
    Room(#[from] livekit::RoomError),
    #[error("invalid configuration: {0}")]
    Configuration(String),
    #[error("system operation: {0}")]
    Io(#[from] std::io::Error),
    #[cfg(feature = "self-update")]
    #[error("update: {0}")]
    Update(String),
    #[error("camera subprocess exited with {0}")]
    CaptureProcess(std::process::ExitStatus),
    #[error("No local camera frame received for {0:?}")]
    CaptureTimeout(std::time::Duration),
    #[error("publisher task: {0}")]
    Task(#[from] tokio::task::JoinError),
    #[error("capture timestamp is outside the supported microsecond range")]
    TimestampOutOfRange,
    #[error("LiveKit disconnected: {0}")]
    Disconnected(String),
}
