use crate::{CameraFrames, TrackIdentity, camera_frame};
use backon::{BackoffBuilder, ExponentialBuilder};
use livekit::{
    Room, RoomEvent, RoomOptions,
    publication::RemoteTrackPublication,
    track::{RemoteTrack, RemoteVideoTrack},
    webrtc::{stats::RtcStats, video_stream::native::NativeVideoStream},
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tokio_stream::StreamExt;
use tokio_util::sync::CancellationToken;

const FRAME_STALL_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RECOVERY_DELAY: Duration = Duration::from_secs(60);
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
    let disconnect_error = loop {
        let event = tokio::select! {
            biased;
            () = stopped.cancelled() => break None,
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
            Some(event) => {
                if let Some(error) = disconnect_from_event(Some(&event)) {
                    break Some(error);
                }
            }
            None => break disconnect_from_event(None),
        }
    };
    for (cancel, _) in tasks.values() {
        cancel.cancel();
    }
    for (sid, (_, task)) in tasks {
        let _ = task.await;
        frames.remove(&sid);
    }
    finish_subscribe(disconnect_error, room.close().await)
}

fn finish_subscribe(
    disconnect_error: Option<livekit::RoomError>,
    close_result: Result<(), livekit::RoomError>,
) -> Result<(), livekit::RoomError> {
    if let Some(error) = disconnect_error {
        return Err(error);
    }
    match close_result {
        Ok(()) | Err(livekit::RoomError::AlreadyClosed) => Ok(()),
        Err(error) => Err(error),
    }
}

fn disconnect_from_event(event: Option<&RoomEvent>) -> Option<livekit::RoomError> {
    match event {
        Some(RoomEvent::Disconnected { reason }) => Some(livekit::RoomError::Internal(format!(
            "LiveKit room disconnected: {reason:?}"
        ))),
        None => Some(livekit::RoomError::Internal(
            "LiveKit room event stream closed".to_owned(),
        )),
        _ => None,
    }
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
    let mut last_decoded = None;
    let mut last_jpeg = None;
    let retry_schedule = ExponentialBuilder::default()
        .with_min_delay(FRAME_STALL_TIMEOUT)
        .with_max_delay(MAX_RECOVERY_DELAY)
        .without_max_times();
    let mut recovery_delays = retry_schedule.build();
    let mut recovery_allowed_at = Instant::now();
    loop {
        let frame = tokio::select! {
            () = task_stopped.cancelled() => break,
            frame = tokio::time::timeout(FRAME_STALL_TIMEOUT, stream.next()) => frame,
        };
        let frame = match frame {
            Ok(Some(frame)) => frame,
            Ok(None) => break,
            Err(_) => {
                if publication.is_enabled() && !publication.is_muted() {
                    report_frame_stall(&track, &camera_name, &task_sid, last_decoded, last_jpeg)
                        .await;
                }
                if Instant::now() >= recovery_allowed_at
                    && publication.is_enabled()
                    && !publication.is_muted()
                {
                    if !restart_stalled_video(&publication, &camera_name, &task_sid, &task_stopped)
                        .await
                    {
                        break;
                    }
                    let delay = recovery_delays.next().unwrap_or(MAX_RECOVERY_DELAY);
                    recovery_allowed_at = Instant::now() + delay;
                }
                continue;
            }
        };
        let received_at = Instant::now();
        if last_decoded
            .is_none_or(|previous| received_at.duration_since(previous) >= FRAME_STALL_TIMEOUT)
        {
            recovery_delays = retry_schedule.build();
            recovery_allowed_at = received_at;
        }
        last_decoded = Some(received_at);
        let timestamp = frame
            .frame_metadata
            .as_ref()
            .and_then(|metadata| metadata.user_timestamp)
            .filter(|timestamp| *timestamp != 0)
            .map(|timestamp| u128::from(timestamp) * 1_000);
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
                last_jpeg = Some(Instant::now());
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

async fn report_frame_stall(
    track: &RemoteVideoTrack,
    camera_name: &str,
    track_sid: &str,
    last_decoded: Option<Instant>,
    last_jpeg: Option<Instant>,
) {
    let now = Instant::now();
    let decoded_age = last_decoded.map(|time| now.duration_since(time));
    let jpeg_age = last_jpeg.map(|time| now.duration_since(time));
    eprintln!(
        "Camera {camera_name} ({track_sid}) frame stall: last decoded age={decoded_age:?}, last JPEG age={jpeg_age:?}"
    );
    if let Ok(Ok(stats)) = tokio::time::timeout(Duration::from_secs(1), track.get_stats()).await {
        for entry in stats {
            if let RtcStats::InboundRtp(rtp) = entry {
                eprintln!(
                    "Camera {camera_name} ({track_sid}) RTP: packets_received={}, packets_lost={}, frames_decoded={}, frames_dropped={}, last_packet_received_timestamp={}",
                    rtp.received.packets_received,
                    rtp.received.packets_lost,
                    rtp.inbound.frames_decoded,
                    rtp.inbound.frames_dropped,
                    rtp.inbound.last_packet_received_timestamp,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{disconnect_from_event, finish_subscribe};
    use livekit::{DisconnectReason, RoomError, RoomEvent};

    #[test]
    fn room_disconnects_are_returned_as_errors() {
        let disconnected = RoomEvent::Disconnected {
            reason: DisconnectReason::JoinFailure,
        };
        assert!(matches!(
            disconnect_from_event(Some(&disconnected)),
            Some(RoomError::Internal(detail)) if detail == "LiveKit room disconnected: JoinFailure"
        ));
        assert!(matches!(
            disconnect_from_event(None),
            Some(RoomError::Internal(detail)) if detail == "LiveKit room event stream closed"
        ));
        assert!(disconnect_from_event(Some(&RoomEvent::Reconnecting)).is_none());
    }

    #[test]
    fn final_subscribe_result_handles_cancellation_and_close_races() {
        assert!(finish_subscribe(None, Ok(())).is_ok());
        assert!(finish_subscribe(None, Err(RoomError::AlreadyClosed)).is_ok());

        let disconnected = disconnect_from_event(Some(&RoomEvent::Disconnected {
            reason: DisconnectReason::JoinFailure,
        }));
        assert!(matches!(
            finish_subscribe(disconnected, Err(RoomError::AlreadyClosed)),
            Err(RoomError::Internal(detail)) if detail == "LiveKit room disconnected: JoinFailure"
        ));

        assert!(matches!(
            finish_subscribe(None, Err(RoomError::Internal("close failed".to_owned()))),
            Err(RoomError::Internal(detail)) if detail == "close failed"
        ));
    }
}
