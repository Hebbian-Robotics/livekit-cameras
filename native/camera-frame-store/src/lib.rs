//! Shared access to the latest received image from each video track.

use std::{
    collections::HashMap,
    sync::{Arc, RwLock},
    time::Instant,
};

/// `LiveKit` identity information, independent of application camera naming.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackIdentity {
    pub participant: String,
    pub track_sid: String,
}

/// A JPEG image with source time and local receipt time.
#[derive(Clone, Debug)]
pub struct CameraFrame {
    pub jpeg: Arc<[u8]>,
    pub width: u32,
    pub height: u32,
    /// Source-reported capture time, when available.
    pub captured_at_unix_ns: Option<u128>,
    pub received_at: Instant,
}

/// The observable state of a known or unknown track.
#[derive(Clone, Debug)]
pub enum LatestFrame {
    UnknownTrack,
    Waiting,
    Available(CameraFrame),
}

// A live writer keeps its allocation alive, so a later generation can never
// reuse its identity while a delayed write or cleanup is still possible.
#[derive(Clone)]
enum Owner {
    Manual,
    Scoped(Arc<()>),
}

impl Owner {
    fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Manual, Self::Manual) => true,
            (Self::Scoped(current), Self::Scoped(candidate)) => Arc::ptr_eq(current, candidate),
            (Self::Manual, Self::Scoped(_)) | (Self::Scoped(_), Self::Manual) => false,
        }
    }
}

/// Exclusive writer for one registration. Dropping it releases only that registration.
#[must_use = "dropping the writer unregisters the track"]
pub struct FrameWriter {
    frames: CameraFrames,
    track_sid: String,
    owner: Owner,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PublishOutcome {
    Published,
    Superseded,
}

impl FrameWriter {
    #[must_use]
    pub fn publish(&self, frame: CameraFrame) -> PublishOutcome {
        self.frames.publish(&self.track_sid, &self.owner, frame)
    }
}

impl Drop for FrameWriter {
    fn drop(&mut self) {
        self.frames.unregister(&self.track_sid, &self.owner);
    }
}

struct TrackFrames {
    owner: Owner,
    identity: TrackIdentity,
    latest: Option<CameraFrame>,
}

/// Retains at most one image per registered track. Readers share image bytes.
#[derive(Clone, Default)]
pub struct CameraFrames(Arc<RwLock<HashMap<String, TrackFrames>>>);

impl CameraFrames {
    /// Register a track, replacing any prior generation's image.
    pub fn register(&self, identity: TrackIdentity) {
        self.replace(identity, Owner::Manual);
    }

    /// Replace any prior registration and bind the new one to this writer's lifetime.
    pub fn register_writer(&self, identity: TrackIdentity) -> FrameWriter {
        let writer = FrameWriter {
            frames: self.clone(),
            track_sid: identity.track_sid.clone(),
            owner: Owner::Scoped(Arc::new(())),
        };
        self.replace(identity, writer.owner.clone());
        writer
    }

    fn replace(&self, identity: TrackIdentity, owner: Owner) {
        self.0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                identity.track_sid.clone(),
                TrackFrames {
                    owner,
                    identity,
                    latest: None,
                },
            );
    }

    /// Update a manual registration. Returns false for unknown or writer-owned tracks.
    #[expect(
        clippy::must_use_candidate,
        reason = "Manual producers can submit best-effort images without acting on registration loss"
    )]
    pub fn insert(&self, track_sid: &str, frame: CameraFrame) -> bool {
        self.publish(track_sid, &Owner::Manual, frame) == PublishOutcome::Published
    }

    fn publish(&self, track_sid: &str, owner: &Owner, frame: CameraFrame) -> PublishOutcome {
        let mut tracks = self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(track) = tracks
            .get_mut(track_sid)
            .filter(|track| track.owner.matches(owner))
        {
            track.latest = Some(frame);
            PublishOutcome::Published
        } else {
            PublishOutcome::Superseded
        }
    }

    /// Remove a manual registration. Writer-owned tracks are released by their writer.
    pub fn remove(&self, track_sid: &str) {
        self.unregister(track_sid, &Owner::Manual);
    }

    fn unregister(&self, track_sid: &str, owner: &Owner) {
        let mut tracks = self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if tracks
            .get(track_sid)
            .is_some_and(|track| track.owner.matches(owner))
        {
            tracks.remove(track_sid);
        }
    }

    /// Inspect the latest image without copying its JPEG bytes.
    #[must_use]
    pub fn latest(&self, track_sid: &str) -> LatestFrame {
        match self
            .0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(track_sid)
        {
            None => LatestFrame::UnknownTrack,
            Some(track) => match &track.latest {
                None => LatestFrame::Waiting,
                Some(frame) => LatestFrame::Available(frame.clone()),
            },
        }
    }

    /// List registered tracks, including tracks still waiting for an image.
    #[must_use]
    pub fn tracks(&self) -> Vec<TrackIdentity> {
        self.0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .map(|track| track.identity.clone())
            .collect()
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "Test assertions fail immediately on unexpected outcomes"
)]
mod tests {
    use super::*;

    fn frame(timestamp: u128) -> CameraFrame {
        CameraFrame {
            jpeg: Arc::from([1_u8, 2, 3]),
            width: 1,
            height: 1,
            captured_at_unix_ns: Some(timestamp),
            received_at: Instant::now(),
        }
    }

    #[test]
    fn readers_get_the_newest_shared_image_until_the_track_is_removed() {
        let frames = CameraFrames::default();
        let identity = TrackIdentity {
            participant: "camera".into(),
            track_sid: "track_1".into(),
        };
        assert!(matches!(
            frames.latest("track_1"),
            LatestFrame::UnknownTrack
        ));
        assert!(!frames.insert("track_1", frame(1)));
        frames.register(identity.clone());
        assert!(matches!(frames.latest("track_1"), LatestFrame::Waiting));
        assert!(frames.insert("track_1", frame(1)));
        let newest = frame(2);
        assert!(frames.insert("track_1", newest.clone()));
        let LatestFrame::Available(first_reader) = frames.latest("track_1") else {
            panic!("missing latest frame")
        };
        let LatestFrame::Available(second_reader) = frames.clone().latest("track_1") else {
            panic!("missing shared frame")
        };
        assert_eq!(first_reader.captured_at_unix_ns, Some(2));
        assert!(Arc::ptr_eq(&first_reader.jpeg, &newest.jpeg));
        assert!(Arc::ptr_eq(&second_reader.jpeg, &first_reader.jpeg));
        frames.register(TrackIdentity {
            participant: identity.participant.clone(),
            track_sid: "track_2".into(),
        });
        frames.remove("track_1");
        assert!(matches!(
            frames.latest("track_1"),
            LatestFrame::UnknownTrack
        ));
        assert!(matches!(frames.latest("track_2"), LatestFrame::Waiting));
        assert_eq!(frames.tracks().len(), 1);
    }

    #[test]
    fn replacement_survives_late_publication_and_cleanup() {
        let frames = CameraFrames::default();
        let identity = TrackIdentity {
            participant: "camera".into(),
            track_sid: "video".into(),
        };
        let previous = frames.register_writer(identity.clone());
        assert_eq!(previous.publish(frame(1)), PublishOutcome::Published);
        let current = frames.register_writer(identity);
        assert!(matches!(frames.latest("video"), LatestFrame::Waiting));
        assert_eq!(current.publish(frame(2)), PublishOutcome::Published);
        assert_eq!(previous.publish(frame(1)), PublishOutcome::Superseded);
        drop(previous);
        assert!(!frames.insert("video", frame(1)));
        frames.remove("video");
        assert!(
            matches!(frames.latest("video"), LatestFrame::Available(image) if image.captured_at_unix_ns == Some(2))
        );
        assert_eq!(current.publish(frame(3)), PublishOutcome::Published);
        drop(current);
        assert!(matches!(frames.latest("video"), LatestFrame::UnknownTrack));
    }
}
