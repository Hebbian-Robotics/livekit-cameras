//! Shared access to the latest received image from each video track.

mod conversion;
mod subscriber;
pub use conversion::{FrameError, camera_frame};
pub use subscriber::subscribe;

pub use camera_frame_store::{CameraFrame, CameraFrames, LatestFrame, TrackIdentity};
