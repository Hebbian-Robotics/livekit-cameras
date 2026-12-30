//! Shared access to the latest received image from each video track.

mod conversion;
mod lifecycle;
mod receiver;
mod recovery;
mod subscriber;
pub use conversion::{FrameError, camera_frame};
pub use subscriber::subscribe;

pub use camera_frame_store::{
    CameraFrame, CameraFrames, FrameArrival, FrameWriter, LatestFrame, PublishOutcome,
    TrackIdentity,
};
