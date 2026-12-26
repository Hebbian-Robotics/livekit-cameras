use crate::{
    CameraFrames, FrameWriter, PublishOutcome, TrackIdentity, camera_frame,
    lifecycle::Subscription,
    recovery::{Delivery, FRAME_STALL_TIMEOUT, Recovery, StallAction},
};
use livekit::{
    publication::RemoteTrackPublication,
    track::RemoteVideoTrack,
    webrtc::{stats::RtcStats, video_stream::native::NativeVideoStream},
};
use std::time::{Duration, Instant};
use tokio_stream::StreamExt;
use tokio_util::sync::{CancellationToken, DropGuard};

const TRACK_REENABLE_DELAY: Duration = Duration::from_secs(1);

pub(super) struct Receiver {
    // Dropping the subscription future must also signal detached receivers.
    cancellation: DropGuard,
    task: tokio::task::JoinHandle<()>,
}

impl Receiver {
    pub(super) fn start(
        subscription: Subscription,
        frames: &CameraFrames,
        stopped: &CancellationToken,
    ) -> Self {
        let track_sid = subscription.track.sid().to_string();
        let writer = frames.register_writer(TrackIdentity {
            participant: subscription.camera_name.clone(),
            track_sid: track_sid.clone(),
        });
        let cancellation = stopped.child_token();
        let task = tokio::spawn(receive_video(
            subscription,
            track_sid,
            writer,
            cancellation.clone(),
        ));
        Self {
            cancellation: cancellation.drop_guard(),
            task,
        }
    }

    pub(super) async fn stop(self) {
        drop(self.cancellation);
        if let Err(error) = self.task.await {
            eprintln!("Video receiver failed: {error}");
        }
    }
}

fn delivery(publication: &RemoteTrackPublication) -> Delivery {
    if publication.is_muted() || !publication.is_enabled() {
        Delivery::Paused
    } else {
        Delivery::Expected
    }
}

async fn restart_stalled_video(
    publication: &RemoteTrackPublication,
    camera_name: &str,
    track_sid: &str,
    stopped: &CancellationToken,
) -> bool {
    eprintln!(
        "Camera {camera_name} ({track_sid}, {}) stalled; restarting video delivery",
        publication.mime_type(),
    );
    publication.set_enabled(false);
    let elapsed = tokio::select! {
        () = stopped.cancelled() => false,
        () = tokio::time::sleep(TRACK_REENABLE_DELAY) => true,
    };
    // A resubscription can attach a replacement to this shared publication
    // before the old receiver stops. Balance the pause on both exit paths.
    publication.set_enabled(true);
    elapsed
}

async fn receive_video(
    subscription: Subscription,
    task_sid: String,
    writer: FrameWriter,
    task_stopped: CancellationToken,
) {
    let Subscription {
        track,
        publication,
        camera_name,
    } = subscription;
    let mut stream = NativeVideoStream::new(track.rtc_track());
    let mut recovery = Recovery::new(Instant::now());
    let mut last_jpeg = None;
    loop {
        let frame = tokio::select! {
            () = task_stopped.cancelled() => break,
            frame = tokio::time::timeout(FRAME_STALL_TIMEOUT, stream.next()) => frame,
        };
        let frame = match frame {
            Ok(Some(frame)) => frame,
            Ok(None) => break,
            Err(_) => {
                if delivery(&publication) == Delivery::Paused {
                    continue;
                }
                report_frame_stall(
                    &track,
                    &camera_name,
                    &task_sid,
                    recovery.last_decoded(),
                    last_jpeg,
                )
                .await;
                // Stats collection can span a mute or the end of a cooldown.
                match recovery.stalled(Instant::now(), delivery(&publication)) {
                    StallAction::Wait => continue,
                    StallAction::Restart => {
                        if !restart_stalled_video(
                            &publication,
                            &camera_name,
                            &task_sid,
                            &task_stopped,
                        )
                        .await
                        {
                            break;
                        }
                        recovery.restarted(Instant::now());
                        continue;
                    }
                }
            }
        };
        let received_at = Instant::now();
        recovery.decoded(received_at);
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
            Ok(Ok(image)) => match writer.publish(image) {
                PublishOutcome::Published => last_jpeg = Some(Instant::now()),
                PublishOutcome::Superseded => break,
            },
            Ok(Err(error)) => eprintln!("Frame conversion for {task_sid}: {error}"),
            Err(error) => {
                eprintln!("Frame conversion task for {task_sid}: {error}");
                break;
            }
        }
    }
    stream.close();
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

#[cfg(all(test, feature = "room-integration"))]
mod room;
