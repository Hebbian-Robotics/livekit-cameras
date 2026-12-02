//! Frame types and conversions shared with media consumers that do not capture.
//! These are re-exports of the `camera-media` crate, so a frame produced here is
//! the same type a recorder or subscriber consumes.
pub use camera_media::{
    I420Frame, I420Planes, i420_data_len, rgb_to_i420, rgb_to_i420_reusing, rgb_to_jpeg,
};
