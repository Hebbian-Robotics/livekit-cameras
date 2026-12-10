//! Timestamp-preserving `FFmpeg` encoding for camera frames.

mod nut;
mod video;

pub use video::{CameraWriter, VideoRotation, hardware_encoder_available};

use std::time::{SystemTime, UNIX_EPOCH};

pub enum VideoEvent<'a> {
    CameraError {
        camera: &'a str,
        detail: &'a str,
        timestamp: u64,
    },
    SegmentStarted {
        camera: &'a str,
        segment: &'a str,
        timestamp: u64,
        width: u32,
        height: u32,
    },
    SegmentEnded {
        camera: &'a str,
        segment: &'a str,
        timestamp: u64,
    },
    Statistics {
        camera: &'a str,
        received: u64,
        encoded: u64,
        timestamp: u64,
    },
    /// Where a camera's frame times came from. Frames stamped on arrival instead of
    /// by the publisher bunch together after any delivery stall, so playback shows
    /// bursts and freezes.
    TimestampSources {
        camera: &'a str,
        publisher_stamped: u64,
        arrival_stamped: u64,
        /// Largest arrival time minus publisher time, which includes any clock offset
        /// between the machines.
        maximum_latency_nanoseconds: i64,
        timestamp: u64,
    },
}

/// Error returned by a recording destination.
pub type OutputError = Box<dyn std::error::Error + Send + Sync>;

pub trait VideoOutput: Send + Sync {
    /// # Errors
    /// Returns an error when the destination cannot accept the packet.
    fn video(&self, camera: &str, timestamp: u64, packet: Vec<u8>) -> Result<(), OutputError>;
    /// # Errors
    /// Returns an error when the destination cannot accept the event.
    fn event(&self, event: VideoEvent<'_>) -> Result<(), OutputError>;
}

#[derive(Debug, thiserror::Error)]
pub enum RecordingError {
    #[error("I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("media: {0}")]
    Media(#[from] camera_media::MediaError),
    #[error("invalid recording data: {0}")]
    InvalidData(String),
    #[error("{operation} exited with {status}")]
    Process {
        operation: &'static str,
        status: std::process::ExitStatus,
    },
    #[error("{0} timed out")]
    Timeout(&'static str),
    #[error("output: {0}")]
    Output(#[source] OutputError),
}

fn unix_nanoseconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .try_into()
        .unwrap_or(u64::MAX)
}
