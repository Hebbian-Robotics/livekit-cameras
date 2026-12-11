use crate::{CameraFrames, TrackIdentity, camera_frame};
use livekit::{
    Room, RoomEvent, RoomOptions,
    publication::RemoteTrackPublication,
    track::{RemoteTrack, RemoteVideoTrack},
    webrtc::video_stream::native::NativeVideoStream,
};
use std::{
    collections::HashMap,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio_stream::StreamExt;
use tokio_util::sync::CancellationToken;

const FRAME_STALL_TIMEOUT: Duration = Duration::from_secs(10);
const TRACK_REENABLE_DELAY: Duration = Duration::from_secs(1);

/// Subscribe to room video until cancelled or disconnected. The caller owns retries.
/// Tracks are removed and decoder tasks joined before returning.
///
/// # Errors
/// Returns a room connection or shutdown error.
pub async fn subscribe(
    url: &str,
    token: &str,
    frames: CameraFrames,
    stopped: CancellationToken,
) -> Result<(), livekit::RoomError> {
    let (room, mut events) = tokio::select! {
        () = stopped.cancelled() => return Ok(()),
        result = Room::connect(url, token, RoomOptions::default()) => result?,
    };
    let mut tasks: HashMap<String, (CancellationToken, tokio::task::JoinHandle<()>)> =
        HashMap::new();
    loop {
        let event = tokio::select! {
            () = stopped.cancelled() => break,
            event = events.recv() => event,
        };
        match event {
            Some(RoomEvent::TrackSubscribed {
                track: RemoteTrack::Video(track),
                participant,
                publication,
            }) => {
                let sid = track.sid().to_string();
                if let Some((cancel, task)) = tasks.remove(&sid) {
                    cancel.cancel();
                    let _ = task.await;
                }
                let camera_name = participant.identity().to_string();
                frames.register(TrackIdentity {
                    participant: camera_name.clone(),
                    track_sid: sid.clone(),
                });
                let track_stopped = stopped.child_token();
                let task_stopped = track_stopped.clone();
                let output = frames.clone();
                let task_sid = sid.clone();
                let task = tokio::spawn(receive_video(
                    track,
                    publication,
                    camera_name,
                    task_sid,
                    output,
                    task_stopped,
                ));
                tasks.insert(sid, (track_stopped, task));
            }
            Some(RoomEvent::TrackUnsubscribed { track, .. }) => {
                let sid = track.sid().to_string();
                if let Some((cancel, task)) = tasks.remove(&sid) {
                    cancel.cancel();
                    let _ = task.await;
                }
                frames.remove(&sid);
            }
            Some(RoomEvent::Disconnected { .. }) | None => break,
            _ => {}
        }
    }
    for (cancel, _) in tasks.values() {
        cancel.cancel();
    }
    for (sid, (_, task)) in tasks {
        let _ = task.await;
        frames.remove(&sid);
    }
    room.close().await
}

async fn restart_stalled_video(
    publication: &RemoteTrackPublication,
    camera_name: &str,
    track_sid: &str,
    stopped: &CancellationToken,
) -> bool {
    if publication.is_muted() || !publication.is_enabled() {
        return true;
    }
    eprintln!(
        "Camera {camera_name} ({track_sid}, {}) stalled; restarting video delivery",
        publication.mime_type(),
    );
    publication.set_enabled(false);
    tokio::select! {
        () = stopped.cancelled() => false,
        () = tokio::time::sleep(TRACK_REENABLE_DELAY) => {
            publication.set_enabled(true);
            true
        }
    }
}

async fn receive_video(
    track: RemoteVideoTrack,
    publication: RemoteTrackPublication,
    camera_name: String,
    task_sid: String,
    output: CameraFrames,
    task_stopped: CancellationToken,
) {
    let mut stream = NativeVideoStream::new(track.rtc_track());
    loop {
        let frame = tokio::select! {
            () = task_stopped.cancelled() => break,
            frame = tokio::time::timeout(FRAME_STALL_TIMEOUT, stream.next()) => frame,
        };
        let frame = match frame {
            Ok(Some(frame)) => frame,
            Ok(None) => break,
            Err(_) => {
                if !restart_stalled_video(&publication, &camera_name, &task_sid, &task_stopped)
                    .await
                {
                    break;
                }
                continue;
            }
        };
        let received_at = Instant::now();
        let timestamp = frame
            .frame_metadata
            .as_ref()
            .and_then(|metadata| metadata.user_timestamp)
            .filter(|timestamp| *timestamp != 0)
            .map_or_else(
                || {
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos()
                },
                |timestamp| u128::from(timestamp) * 1000,
            );
        // One conversion at a time. The SDK retains only the newest waiting frame.
        let converted = tokio::task::spawn_blocking(move || {
            camera_frame(
                &frame.buffer.to_i420(),
                frame.rotation,
                timestamp,
                received_at,
            )
        })
        .await;
        match converted {
            Ok(Ok(image)) => {
                output.insert(&task_sid, image);
            }
            Ok(Err(error)) => eprintln!("Frame conversion for {task_sid}: {error}"),
            Err(error) => {
                eprintln!("Frame conversion task for {task_sid}: {error}");
                break;
            }
        }
    }
    stream.close();
    output.remove(&task_sid);
}
