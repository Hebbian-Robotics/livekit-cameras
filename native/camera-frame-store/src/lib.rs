//! Shared access to the latest received image from each video track.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, RwLock},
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
        self.frames
            .publish(&self.track_sid, &self.owner, Image::Ready(frame))
    }

    /// Replace the unread image. The first reader converts it on its own thread.
    /// Returning None makes this track unavailable until its next publication.
    #[must_use]
    pub fn publish_deferred(
        &self,
        received_at: Instant,
        convert: impl FnOnce() -> Option<CameraFrame> + Send + Sync + 'static,
    ) -> PublishOutcome {
        self.frames.publish(
            &self.track_sid,
            &self.owner,
            Image::Deferred(received_at, Some(Box::new(convert))),
        )
    }
}

impl Drop for FrameWriter {
    fn drop(&mut self) {
        self.frames.unregister(&self.track_sid, &self.owner);
    }
}

type Conversion = Box<dyn FnOnce() -> Option<CameraFrame> + Send + Sync>;

/// Metadata for the latest arrival, including failed conversions.
#[derive(Clone, Copy, Debug)]
pub struct FrameArrival {
    pub received_at: Instant,
    pub conversion_failed: bool,
}

enum Image {
    Ready(CameraFrame),
    // The conversion is taken while a reader works outside the store lock.
    Deferred(Instant, Option<Conversion>),
    Failed(Instant),
}

struct TrackFrames {
    owner: Owner,
    identity: TrackIdentity,
    image: Option<Image>,
    // Serialize readers of this registration without blocking publishers or other tracks.
    conversion: Arc<Mutex<()>>,
}

impl TrackFrames {
    fn available(&self) -> LatestFrame {
        match &self.image {
            Some(Image::Ready(image)) => LatestFrame::Available(image.clone()),
            _ => LatestFrame::Waiting,
        }
    }
}

/// Retains one image per track. Readers share encoded image bytes.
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
        // Discard unread conversions outside the lock. Their captures may own
        // other writers whose destructors unregister from this same store.
        let previous = self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                identity.track_sid.clone(),
                TrackFrames {
                    owner,
                    identity,
                    image: None,
                    conversion: Arc::default(),
                },
            );
        drop(previous);
    }

    /// Update a manual registration. Returns false for unknown or writer-owned tracks.
    #[expect(
        clippy::must_use_candidate,
        reason = "Manual producers can submit best-effort images without acting on registration loss"
    )]
    pub fn insert(&self, track_sid: &str, frame: CameraFrame) -> bool {
        self.publish(track_sid, &Owner::Manual, Image::Ready(frame)) == PublishOutcome::Published
    }

    /// Replace a manual track's image and run the conversion only on first read.
    /// Returns false for unknown or writer-owned tracks.
    pub fn insert_deferred(
        &self,
        track_sid: &str,
        received_at: Instant,
        convert: impl FnOnce() -> Option<CameraFrame> + Send + Sync + 'static,
    ) -> bool {
        self.publish(
            track_sid,
            &Owner::Manual,
            Image::Deferred(received_at, Some(Box::new(convert))),
        ) == PublishOutcome::Published
    }

    fn publish(&self, track_sid: &str, owner: &Owner, image: Image) -> PublishOutcome {
        let mut tracks = self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(track) = tracks
            .get_mut(track_sid)
            .filter(|track| track.owner.matches(owner))
        {
            // A ready publication supersedes even a conversion already in flight.
            if matches!(image, Image::Ready(_)) && matches!(track.image, Some(Image::Deferred(..)))
            {
                track.conversion = Arc::default();
            }
            let previous = track.image.replace(image);
            drop(tracks);
            drop(previous);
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
            let removed = tracks.remove(track_sid);
            drop(tracks);
            drop(removed);
        }
    }

    /// Inspect arrival time without converting an image, even if conversion failed.
    #[must_use]
    pub fn latest_received_at(&self, track_sid: &str) -> Option<Instant> {
        self.latest_arrival(track_sid)
            .map(|arrival| arrival.received_at)
    }

    /// Read arrival time and conversion status together without encoding.
    #[must_use]
    pub fn latest_arrival(&self, track_sid: &str) -> Option<FrameArrival> {
        let tracks = self
            .0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let image = tracks.get(track_sid)?.image.as_ref()?;
        Some(FrameArrival {
            received_at: match image {
                Image::Ready(frame) => frame.received_at,
                Image::Deferred(time, _) | Image::Failed(time) => *time,
            },
            conversion_failed: matches!(image, Image::Failed(_)),
        })
    }

    /// Read the latest image, converting a pending frame synchronously if necessary.
    /// Async callers should use a blocking worker.
    #[must_use]
    pub fn latest(&self, track_sid: &str) -> LatestFrame {
        let conversion = {
            let tracks = self
                .0
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(track) = tracks.get(track_sid) else {
                return LatestFrame::UnknownTrack;
            };
            if !matches!(track.image, Some(Image::Deferred(..))) {
                return track.available();
            }
            Arc::clone(&track.conversion)
        };
        let _reader = conversion
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let convert = {
            let mut tracks = self
                .0
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(track) = tracks.get_mut(track_sid) else {
                return LatestFrame::UnknownTrack;
            };
            if !Arc::ptr_eq(&track.conversion, &conversion) {
                return track.available();
            }
            let Some(Image::Deferred(_, pending)) = &mut track.image else {
                return track.available();
            };
            let Some(convert) = pending.take() else {
                return LatestFrame::Waiting;
            };
            convert
        };
        let image = convert();
        let mut tracks = self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(track) = tracks.get_mut(track_sid) else {
            return LatestFrame::UnknownTrack;
        };
        // A replacement registration or a ready image takes precedence.
        if !Arc::ptr_eq(&track.conversion, &conversion) {
            return track.available();
        }
        if let Some(Image::Deferred(received_at, None)) = track.image {
            track.image = Some(image.map_or(Image::Failed(received_at), Image::Ready));
            return track.available();
        }
        // A newer deferred image arrived during encoding. Leave it for the next reader.
        image.map_or(LatestFrame::Waiting, LatestFrame::Available)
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
    fn discarding_unread_conversions_releases_other_writers_without_deadlocking() {
        let (finished, completion) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let frames = CameraFrames::default();
            let identity = TrackIdentity {
                participant: "camera".into(),
                track_sid: "video".into(),
            };
            let queue = || {
                let writer = frames.register_writer(TrackIdentity {
                    participant: "camera".into(),
                    track_sid: "other".into(),
                });
                assert!(frames.insert_deferred("video", Instant::now(), move || {
                    drop(writer);
                    panic!("unread image converted")
                }));
            };
            frames.register(identity.clone());
            queue();
            assert!(frames.insert("video", frame(1)));
            assert!(matches!(frames.latest("other"), LatestFrame::UnknownTrack));
            queue();
            frames.register(identity);
            assert!(matches!(frames.latest("other"), LatestFrame::UnknownTrack));
            queue();
            frames.remove("video");
            assert_eq!(frames.tracks(), [] as [TrackIdentity; 0]);
            finished.send(()).unwrap();
        });
        completion
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
    }

    #[test]
    fn unread_frames_are_skipped_and_metadata_never_requires_conversion() {
        let frames = CameraFrames::default();
        let writer = frames.register_writer(TrackIdentity {
            participant: "camera".into(),
            track_sid: "video".into(),
        });
        assert_eq!(frames.latest_received_at("video"), None);
        let first = Instant::now();
        assert_eq!(
            writer.publish_deferred(first, || panic!("unread image converted")),
            PublishOutcome::Published
        );
        assert_eq!(frames.latest_received_at("video"), Some(first));
        let second = frame(2);
        let received_at = second.received_at;
        assert_eq!(
            writer.publish_deferred(received_at, move || Some(second)),
            PublishOutcome::Published
        );
        let LatestFrame::Available(image) = frames.latest("video") else {
            panic!("missing converted image");
        };
        assert_eq!(image.captured_at_unix_ns, Some(2));
        assert!(
            matches!(frames.latest("video"), LatestFrame::Available(other) if Arc::ptr_eq(&image.jpeg, &other.jpeg))
        );
    }

    #[test]
    fn failed_conversion_hides_cached_image_until_next_publication() {
        let frames = CameraFrames::default();
        let writer = frames.register_writer(TrackIdentity {
            participant: "camera".into(),
            track_sid: "video".into(),
        });
        assert_eq!(writer.publish(frame(1)), PublishOutcome::Published);
        let failed_at = Instant::now();
        assert_eq!(
            writer.publish_deferred(failed_at, || None),
            PublishOutcome::Published
        );
        assert!(matches!(frames.latest("video"), LatestFrame::Waiting));
        assert!(matches!(frames.latest("video"), LatestFrame::Waiting));
        let arrival = frames.latest_arrival("video").unwrap();
        assert_eq!(arrival.received_at, failed_at);
        assert!(arrival.conversion_failed);
        let next = frame(3);
        assert_eq!(
            writer.publish_deferred(next.received_at, move || Some(next)),
            PublishOutcome::Published
        );
        assert!(
            matches!(frames.latest("video"), LatestFrame::Available(image) if image.captured_at_unix_ns == Some(3))
        );
        assert!(!frames.latest_arrival("video").unwrap().conversion_failed);
    }

    #[test]
    fn conversion_does_not_block_or_overwrite_newer_publications() {
        let frames = CameraFrames::default();
        let identity = TrackIdentity {
            participant: "camera".into(),
            track_sid: "video".into(),
        };
        let writer = Arc::new(frames.register_writer(identity.clone()));
        let producer = Arc::downgrade(&writer);
        let first = frame(1);
        let first_arrival = first.received_at;
        let second = frame(2);
        let second_arrival = second.received_at;
        let convert = move || {
            let writer = producer.upgrade().unwrap();
            assert_eq!(
                writer.publish_deferred(second_arrival, move || Some(second)),
                PublishOutcome::Published
            );
            Some(first)
        };
        assert_eq!(
            writer.publish_deferred(first_arrival, convert),
            PublishOutcome::Published
        );
        assert!(
            matches!(frames.latest("video"), LatestFrame::Available(image) if image.captured_at_unix_ns == Some(1))
        );
        assert_eq!(frames.latest_received_at("video"), Some(second_arrival));
        assert!(
            matches!(frames.latest("video"), LatestFrame::Available(image) if image.captured_at_unix_ns == Some(2))
        );
        let replacement = frames.clone();
        let replace = move || {
            replacement.register(identity);
            Some(frame(3))
        };
        assert_eq!(
            writer.publish_deferred(Instant::now(), replace),
            PublishOutcome::Published
        );
        assert!(matches!(frames.latest("video"), LatestFrame::Waiting));
        assert_eq!(frames.latest_received_at("video"), None);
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
        assert!(!frames.insert_deferred("video", Instant::now(), || Some(frame(1))));
        frames.remove("video");
        assert!(
            matches!(frames.latest("video"), LatestFrame::Available(image) if image.captured_at_unix_ns == Some(2))
        );
        assert_eq!(current.publish(frame(3)), PublishOutcome::Published);
        drop(current);
        assert!(matches!(frames.latest("video"), LatestFrame::UnknownTrack));
    }
}
