use crate::{CameraWriter, RecorderError, VideoEvent, VideoOutput, unix_nanoseconds};
use camera_media::I420Frame;
use livekit::{
    Room, RoomEvent, RoomOptions,
    track::{RemoteTrack, RemoteVideoTrack},
    webrtc::{
        video_frame::{BoxVideoFrame, VideoBuffer},
        video_stream::native::NativeVideoStream,
    },
};
use std::{collections::HashMap, sync::Arc};
use tokio_stream::StreamExt;
use tokio_util::sync::CancellationToken;

/// Counts where a camera's frame times came from, to expose silent arrival-time fallback.
#[derive(Default)]
struct TimestampAudit {
    publisher_stamped: u64,
    arrival_stamped: u64,
    maximum_latency_nanoseconds: Option<i64>,
}

impl TimestampAudit {
    /// Choose the timestamp sent to the encoder and account for its source together.
    fn timestamp_for_frame(
        &mut self,
        publisher_us: Option<u64>,
        arrival_ns: u64,
    ) -> Result<u64, RecorderError> {
        let Some(publisher_us) = publisher_us.filter(|timestamp| *timestamp != 0) else {
            if self.arrival_stamped == 0 {
                eprintln!("A frame had no publisher timestamp; stamping it on arrival");
            }
            self.arrival_stamped += 1;
            return Ok(arrival_ns);
        };
        let capture_nanoseconds = publisher_us.checked_mul(1000).ok_or_else(|| {
            RecorderError::InvalidData("publisher timestamp exceeds nanosecond range".into())
        })?;
        self.publisher_stamped += 1;
        let latency = i128::from(arrival_ns) - i128::from(capture_nanoseconds);
        let latency = i64::try_from(latency).unwrap_or(i64::MAX);
        self.maximum_latency_nanoseconds = Some(
            self.maximum_latency_nanoseconds
                .map_or(latency, |maximum| maximum.max(latency)),
        );
        Ok(capture_nanoseconds)
    }

    fn report<'camera>(&self, camera: &'camera str) -> VideoEvent<'camera> {
        VideoEvent::TimestampSources {
            camera,
            publisher_stamped: self.publisher_stamped,
            arrival_stamped: self.arrival_stamped,
            maximum_latency_nanoseconds: self.maximum_latency_nanoseconds.unwrap_or(0),
            timestamp: unix_nanoseconds(),
        }
    }
}

struct CameraTask {
    name: String,
    stopped: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

/// Record subscribed video tracks until cancellation.
///
/// # Errors
/// Returns connection, room disconnection, room closure, or task errors.
pub async fn record_room(
    url: &str,
    token: &str,
    archive: &Arc<dyn VideoOutput>,
    hardware: bool,
    stopped: CancellationToken,
) -> Result<(), RecorderError> {
    let (room, mut events) = tokio::select! {
        () = stopped.cancelled() => return Ok(()),
        result = Room::connect(url, token, RoomOptions::default()) => result?,
    };
    let mut recorders: HashMap<String, CameraTask> = HashMap::new();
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
                ..
            }) => {
                let participant_identity = participant.identity().to_string();
                let track_sid = track.sid().to_string();
                let Some(camera_name) = archive.camera_name(&participant_identity, &track_sid)
                else {
                    continue;
                };
                if camera_media::validate_camera_name(&camera_name).is_err() {
                    continue;
                }
                let previous_track = recorders.iter().find_map(|(sid, recorder)| {
                    (sid == &track_sid || recorder.name == camera_name).then(|| sid.clone())
                });
                if let Some(previous) = previous_track.and_then(|sid| recorders.remove(&sid)) {
                    previous.stopped.cancel();
                    if let Err(error) = previous.task.await {
                        eprintln!("Recording {camera_name}: {error}");
                    }
                }
                let camera_stopped = stopped.child_token();
                let task_stopped = camera_stopped.clone();
                let camera_archive = archive.clone();
                let task_name = camera_name.clone();
                eprintln!("Recording {camera_name}");
                let task = tokio::spawn(async move {
                    let result = record_camera(
                        track,
                        task_name.clone(),
                        hardware,
                        camera_archive.clone(),
                        task_stopped,
                    )
                    .await;
                    if let Err(error) = result {
                        eprintln!("Recording {task_name} failed: {error}");
                        if let Err(log_error) = camera_archive.event(VideoEvent::CameraError {
                            camera: &task_name,
                            detail: &error.to_string(),
                            timestamp: unix_nanoseconds(),
                        }) {
                            eprintln!("Could not archive recording error: {log_error}");
                        }
                    }
                });
                recorders.insert(
                    track_sid,
                    CameraTask {
                        name: camera_name,
                        stopped: camera_stopped,
                        task,
                    },
                );
            }
            Some(event) => {
                if let Some(error) = disconnect_from_event(Some(&event)) {
                    break Some(error);
                }
            }
            None => {
                if let Some(error) = disconnect_from_event(None) {
                    break Some(error);
                }
            }
        }
    };
    // Stop reception first; cooperative cancellation leaves every writer alive
    // until its current frame and final archive pass are finished.
    let room_result = room.close().await;
    for recorder in recorders.values() {
        recorder.stopped.cancel();
    }
    for (name, recorder) in recorders {
        if let Err(error) = recorder.task.await {
            eprintln!("Recording {name}: {error}");
        }
    }
    if let Some(error) = disconnect_error {
        return Err(error);
    }
    room_result?;
    Ok(())
}

fn disconnect_from_event(event: Option<&RoomEvent>) -> Option<RecorderError> {
    match event {
        Some(RoomEvent::Disconnected { reason }) => {
            Some(RecorderError::Disconnected(format!("{reason:?}")))
        }
        None => Some(RecorderError::Disconnected("event stream closed".into())),
        _ => None,
    }
}

async fn record_camera(
    track: RemoteVideoTrack,
    camera: String,
    hardware: bool,
    archive: Arc<dyn VideoOutput>,
    stopped: CancellationToken,
) -> Result<(), RecorderError> {
    let mut stream = NativeVideoStream::new(track.rtc_track()); // SDK bounded queue: newest frame only.
    let mut writer = CameraWriter::new(camera.clone(), hardware, archive.clone())?;
    let mut audit = TimestampAudit::default();
    let result = loop {
        let frame = tokio::select! {
            () = stopped.cancelled() => break Ok(()),
            frame = stream.next() => match frame { Some(frame) => frame, None => break Ok(()) },
        };
        let arrival = unix_nanoseconds();
        let timestamp = match audit.timestamp_for_frame(
            frame
                .frame_metadata
                .as_ref()
                .and_then(|metadata| metadata.user_timestamp),
            arrival,
        ) {
            Ok(timestamp) => timestamp,
            Err(error) => break Err(error),
        };
        let result = tokio::task::spawn_blocking(move || {
            let result =
                pack_i420(&frame).and_then(|i420| writer.write(&i420, frame.rotation, timestamp));
            (writer, result)
        })
        .await?;
        writer = result.0;
        if let Err(error) = result.1 {
            break Err(error);
        }
    };
    stream.close();
    let finish_result = tokio::task::spawn_blocking(move || writer.finish()).await?;
    let audit_result = archive.event(audit.report(&camera));
    result?;
    finish_result?;
    audit_result
}

fn pack_i420(frame: &BoxVideoFrame) -> Result<I420Frame, RecorderError> {
    let buffer = frame.buffer.to_i420();
    let width = buffer.width();
    let height = buffer.height();
    let (stride_y, stride_u, stride_v) = buffer.strides();
    let (plane_y, plane_u, plane_v) = buffer.data();
    let mut data = Vec::new();
    for (plane, stride, columns, rows) in [
        (plane_y, stride_y, width, height),
        (plane_u, stride_u, width.div_ceil(2), height.div_ceil(2)),
        (plane_v, stride_v, width.div_ceil(2), height.div_ceil(2)),
    ] {
        let stride = usize::try_from(stride)
            .map_err(|_| RecorderError::InvalidData("stride overflow".into()))?;
        let columns = usize::try_from(columns)
            .map_err(|_| RecorderError::InvalidData("width overflow".into()))?;
        let rows = usize::try_from(rows)
            .map_err(|_| RecorderError::InvalidData("height overflow".into()))?;
        if stride == 0 || columns > stride {
            return Err(RecorderError::InvalidData("invalid I420 stride".into()));
        }
        for row in plane.chunks(stride).take(rows) {
            data.extend_from_slice(
                row.get(..columns)
                    .ok_or_else(|| RecorderError::InvalidData("truncated I420 row".into()))?,
            );
        }
    }
    Ok(I420Frame::new(width, height, data)?)
}

#[cfg(test)]
mod tests {
    use super::{RecorderError, TimestampAudit, VideoEvent, disconnect_from_event};
    use livekit::{DisconnectReason, RoomEvent};

    #[test]
    fn room_disconnection_is_reported_as_an_error() {
        let disconnected = RoomEvent::Disconnected {
            reason: DisconnectReason::JoinFailure,
        };
        assert!(matches!(
            disconnect_from_event(Some(&disconnected)),
            Some(RecorderError::Disconnected(reason)) if reason == "JoinFailure"
        ));
        assert!(matches!(
            disconnect_from_event(None),
            Some(RecorderError::Disconnected(reason)) if reason == "event stream closed"
        ));
        assert!(disconnect_from_event(Some(&RoomEvent::Reconnecting)).is_none());
    }

    #[test]
    fn recording_uses_publisher_time_and_reports_arrival_fallbacks() -> Result<(), RecorderError> {
        let mut audit = TimestampAudit::default();
        let arrival_ns = 1_700_000_000_127_456_000;
        for published_us in [
            1_700_000_000_125_456,
            1_700_000_000_123_456,
            1_700_000_000_126_456,
        ] {
            assert_eq!(
                audit.timestamp_for_frame(Some(published_us), arrival_ns)?,
                published_us * 1_000
            );
        }
        assert!(matches!(
            audit.report("front"),
            VideoEvent::TimestampSources {
                publisher_stamped: 3,
                arrival_stamped: 0,
                ..
            }
        ));
        assert!(matches!(
            audit.timestamp_for_frame(Some(u64::MAX), arrival_ns),
            Err(RecorderError::InvalidData(_))
        ));
        for missing in [None, Some(0)] {
            assert_eq!(audit.timestamp_for_frame(missing, arrival_ns)?, arrival_ns);
        }
        assert!(matches!(
            audit.report("front"),
            VideoEvent::TimestampSources {
                camera: "front",
                publisher_stamped: 3,
                arrival_stamped: 2,
                maximum_latency_nanoseconds: 4_000_000,
                ..
            }
        ));
        Ok(())
    }
}
