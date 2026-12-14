use crate::{
    capture::{CaptureWorker, CapturedI420Frame},
    config::{CameraConfiguration, frame_interval},
    diagnostics::PublishingDiagnostics,
    error::PublisherError,
};
use livekit::{
    Room, RoomEvent, RoomOptions,
    options::{FrameMetadataFeatures, TrackPublishOptions, VideoEncoding},
    prelude::{LocalTrack, LocalVideoTrack, TrackSource},
    webrtc::{
        video_frame::{FrameMetadata, I420Buffer, VideoFrame, VideoRotation},
        video_source::{RtcVideoSource, VideoResolution, native::NativeVideoSource},
    },
};
use std::sync::Arc;
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
    time::Instant,
};
use tokio_util::sync::CancellationToken;

/// Observable publication transitions within one room connection.
#[derive(Debug, Clone, Copy)]
pub enum PublicationEvent {
    Publishing,
    Reconnecting,
}

/// Publish one camera using an already issued room access token.
///
/// # Errors
/// Returns connection, capture, publication or shutdown failures.
pub async fn publish_camera(
    camera: CameraConfiguration,
    server_url: &str,
    access_token: &str,
    stopped: CancellationToken,
) -> Result<(), PublisherError> {
    publish_camera_to_rooms(camera, server_url, &[access_token], stopped).await
}

/// Publish one native capture into rooms hosted on the same `LiveKit` server.
///
/// Each token authorizes a separate room connection. Each room encodes and
/// sends its own track, while all rooms share the same capture worker.
///
/// # Errors
/// Returns invalid configuration, capture failures, or the first publication
/// error after the remaining room connections stop.
pub async fn publish_camera_to_rooms(
    camera: CameraConfiguration,
    server_url: &str,
    access_tokens: &[impl AsRef<str>],
    stopped: CancellationToken,
) -> Result<(), PublisherError> {
    let access_tokens = publishing_tokens(access_tokens)?;
    let capture = CaptureWorker::start(&camera)?;
    let publication_stopped = stopped.child_token();
    let publications = publish_to_rooms(
        Arc::new(camera),
        server_url,
        &access_tokens,
        capture.frames.clone(),
        &publication_stopped,
    );
    tokio::pin!(publications);
    let publication_result = tokio::select! {
        () = capture.finished() => {
            publication_stopped.cancel();
            publications.await
        }
        result = &mut publications => result,
    };
    let capture_result = capture.stop().await;
    publication_result?;
    capture_result
}

fn publishing_tokens(access_tokens: &[impl AsRef<str>]) -> Result<Vec<&str>, PublisherError> {
    let tokens = access_tokens
        .iter()
        .map(|token| token.as_ref().trim())
        .collect::<Vec<_>>();
    if tokens.is_empty() || tokens.contains(&"") {
        return Err(PublisherError::Configuration(
            "provide a publishing token for every destination room".to_owned(),
        ));
    }
    Ok(tokens)
}

async fn publish_to_rooms(
    camera: Arc<CameraConfiguration>,
    server_url: &str,
    access_tokens: &[&str],
    frames: watch::Receiver<Option<Arc<CapturedI420Frame>>>,
    stopped: &CancellationToken,
) -> Result<(), PublisherError> {
    let mut publications = JoinSet::new();
    for (index, token) in access_tokens.iter().enumerate() {
        let camera = Arc::clone(&camera);
        let server_url = server_url.to_owned();
        let token = (*token).to_owned();
        let frames = frames.clone();
        let stopped = stopped.clone();
        publications.spawn(async move {
            let result =
                publish_camera_frames(&camera, &server_url, &token, frames, stopped, |_| {}).await;
            (index + 1, result)
        });
    }
    let mut first_error = None;
    while let Some(room) = publications.join_next().await {
        match room {
            Ok((_, Ok(()))) => {}
            Ok((room_number, Err(error))) => {
                if access_tokens.len() > 1 {
                    eprintln!(
                        "Camera {}: room {room_number} publication ended: {error}",
                        camera.name()
                    );
                }
                first_error.get_or_insert(error);
            }
            Err(error) => {
                if access_tokens.len() > 1 {
                    eprintln!("Camera {}: publication task failed: {error}", camera.name());
                }
                first_error.get_or_insert(error.into());
            }
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// Publish frames from an existing capture worker for one room connection.
///
/// # Errors
/// Returns room connection, publication or shutdown failures.
pub async fn publish_camera_frames(
    camera: &CameraConfiguration,
    server_url: &str,
    access_token: &str,
    mut frames: watch::Receiver<Option<Arc<CapturedI420Frame>>>,
    stopped: CancellationToken,
    observe: impl Fn(PublicationEvent),
) -> Result<(), PublisherError> {
    let mut options = RoomOptions::default();
    options.auto_subscribe = false;
    let (room, mut events) = tokio::select! {
        () = stopped.cancelled() => return Ok(()),
        connected = Room::connect(server_url, access_token, options) => connected?,
    };
    let publication_result =
        publish_frames(camera, &room, &mut events, &mut frames, &stopped, observe).await;
    let disconnect_result = room.close().await;
    // Closing is attempted even after capture or publication fails.
    publication_result?;
    disconnect_result?;
    Ok(())
}

async fn publish_frames(
    camera: &CameraConfiguration,
    room: &Room,
    events: &mut mpsc::UnboundedReceiver<RoomEvent>,
    frames: &mut watch::Receiver<Option<Arc<CapturedI420Frame>>>,
    stopped: &CancellationToken,
    observe: impl Fn(PublicationEvent),
) -> Result<(), PublisherError> {
    let name = camera.name();
    let participant = room.local_participant();
    let mut publication: Option<PublishedTrack> = None;
    let maximum_frames_per_second = camera.publishing.stream_frame_rate();
    let publish_interval = frame_interval(maximum_frames_per_second);
    let mut next_publish_at = Instant::now();
    loop {
        tokio::select! {
            biased;
            () = stopped.cancelled() => return Ok(()),
            event = events.recv() => {
                match event {
                    Some(RoomEvent::Disconnected { reason }) => return Err(PublisherError::Disconnected(format!("{reason:?}"))),
                    Some(RoomEvent::Reconnecting) => observe(PublicationEvent::Reconnecting),
                    Some(RoomEvent::Reconnected) if publication.is_some() => observe(PublicationEvent::Publishing),
                    None => return Err(PublisherError::Disconnected("event stream closed".to_owned())),
                    Some(_) => {}
                }
                continue;
            }
            changed = frames.changed() => {
                if changed.is_err() { return Ok(()); }
            }
        }
        tokio::select! {
            () = stopped.cancelled() => return Ok(()),
            () = tokio::time::sleep_until(next_publish_at) => {}
        }
        // Read only after pacing: any intervening frames have replaced this slot.
        if publication.is_none() {
            let Some(frame) = frames.borrow_and_update().clone() else {
                continue;
            };
            let video_source = NativeVideoSource::new(
                VideoResolution {
                    width: frame.i420.width(),
                    height: frame.i420.height(),
                },
                false,
            );
            let track = LocalVideoTrack::create_video_track(
                name,
                RtcVideoSource::Native(video_source.clone()),
            );
            let mut metadata_features = FrameMetadataFeatures::default();
            metadata_features.user_timestamp = true;
            let options = TrackPublishOptions {
                source: TrackSource::Camera,
                video_codec: camera.publishing.codec.livekit_codec(),
                simulcast: false,
                video_encoding: Some(VideoEncoding {
                    max_framerate: f64::from(maximum_frames_per_second),
                    max_bitrate: 1_500_000,
                }),
                frame_metadata_features: metadata_features,
                ..Default::default()
            };
            tokio::select! {
                () = stopped.cancelled() => return Ok(()),
                published = participant.publish_track(LocalTrack::Video(track.clone()), options) => { published?; }
            }
            eprintln!(
                "Camera {name}: publishing {}x{}",
                frame.i420.width(),
                frame.i420.height()
            );
            publication = Some(PublishedTrack {
                source: video_source,
                diagnostics: PublishingDiagnostics::start(
                    name.to_owned(),
                    track,
                    camera.publishing.diagnostics,
                ),
            });
            observe(PublicationEvent::Publishing);
        }
        let (Some(track), Some(frame)) = (&publication, frames.borrow_and_update().clone()) else {
            continue;
        };
        let video_frame = livekit_frame(&frame, camera.publishing.rotate_180)?;
        let _ = track.source.capture_frame(&video_frame);
        track
            .diagnostics
            .record_submission(frame.captured_at_unix_ns);
        // Schedule from actual submission, so slow reads/encodes never cause catch-up bursts.
        next_publish_at = Instant::now() + publish_interval;
    }
}

struct PublishedTrack {
    source: NativeVideoSource,
    diagnostics: PublishingDiagnostics,
}

fn livekit_frame(
    frame: &crate::capture::CapturedI420Frame,
    rotate_180: bool,
) -> Result<VideoFrame<I420Buffer>, PublisherError> {
    let planes = frame.i420.planes();
    // Explicit packed strides match the shared I420 plane layout.
    let mut buffer = I420Buffer::with_strides(
        frame.i420.width(),
        frame.i420.height(),
        frame.i420.width(),
        frame.i420.width().div_ceil(2),
        frame.i420.width().div_ceil(2),
    );
    let (target_y, target_u, target_v) = buffer.data_mut();
    copy_plane(target_y, planes.y, rotate_180);
    copy_plane(target_u, planes.u, rotate_180);
    copy_plane(target_v, planes.v, rotate_180);
    let timestamp_us = u64::try_from(frame.captured_at_unix_ns / 1_000)
        .map_err(|_| PublisherError::TimestampOutOfRange)?;
    Ok(VideoFrame {
        rotation: VideoRotation::VideoRotation0,
        timestamp_us: i64::try_from(timestamp_us)
            .map_err(|_| PublisherError::TimestampOutOfRange)?,
        frame_metadata: Some(FrameMetadata {
            user_timestamp: Some(timestamp_us),
            frame_id: None,
            user_data: None,
        }),
        buffer,
    })
}

fn copy_plane(target: &mut [u8], source: &[u8], rotate_180: bool) {
    if rotate_180 {
        for (output, input) in target.iter_mut().zip(source.iter().rev()) {
            *output = *input;
        }
    } else {
        target.copy_from_slice(source);
    }
}

#[cfg(test)]
mod tests {
    use super::{PublisherError, copy_plane, publishing_tokens};

    #[test]
    fn an_inverted_mount_reverses_both_axes_of_each_plane() {
        let source = [1, 2, 3, 4, 5, 6];
        let mut target = [0; 6];
        copy_plane(&mut target, &source, true);
        assert_eq!(target, [6, 5, 4, 3, 2, 1]);
        copy_plane(&mut target, &source, false);
        assert_eq!(target, source);
    }

    #[test]
    fn trims_room_token_whitespace_and_rejects_empty_tokens() -> Result<(), PublisherError> {
        assert_eq!(
            publishing_tokens(&["first-room", " second-room "])?,
            ["first-room", "second-room"]
        );
        assert!(publishing_tokens(&["first-room", " "]).is_err());
        Ok(())
    }
}
