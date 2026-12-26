use super::{Delivery, delivery, restart_stalled_video};
use livekit::{
    Room, RoomEvent, RoomOptions,
    options::TrackPublishOptions,
    prelude::{LocalTrack, LocalVideoTrack},
    webrtc::{
        video_frame::{I420Buffer, VideoFrame, VideoRotation},
        video_source::{RtcVideoSource, VideoResolution, native::NativeVideoSource},
    },
};
use std::{error::Error, time::Duration};
use tokio_util::sync::CancellationToken;

async fn next_subscription(
    events: &mut tokio::sync::mpsc::UnboundedReceiver<RoomEvent>,
) -> Result<crate::lifecycle::Subscription, Box<dyn Error>> {
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(event) = events.recv().await {
            if let crate::lifecycle::Action::StartOrReplace(subscription) =
                crate::lifecycle::decide(Some(event))
            {
                return Some(subscription);
            }
        }
        None
    })
    .await?
    .ok_or_else(|| "room closed before subscription".into())
}

#[tokio::test]
#[ignore = "requires TEST_VIEWER_TOKEN and TEST_PUBLISHER_TOKEN with a local LiveKit server"]
async fn cancellation_during_recovery_leaves_a_replacement_enabled() -> Result<(), Box<dyn Error>> {
    let url = "ws://127.0.0.1:7880";
    let (viewer, mut events) = Room::connect(
        url,
        &std::env::var("TEST_VIEWER_TOKEN")?,
        RoomOptions::default(),
    )
    .await?;
    let (publisher, _) = Room::connect(
        url,
        &std::env::var("TEST_PUBLISHER_TOKEN")?,
        RoomOptions::default(),
    )
    .await?;
    let source = NativeVideoSource::new(
        VideoResolution {
            width: 64,
            height: 32,
        },
        false,
    );
    let camera =
        LocalVideoTrack::create_video_track("camera", RtcVideoSource::Native(source.clone()));
    publisher
        .local_participant()
        .publish_track(LocalTrack::Video(camera), TrackPublishOptions::default())
        .await?;
    let video = tokio::spawn(async move {
        loop {
            source.capture_frame(&VideoFrame {
                rotation: VideoRotation::VideoRotation0,
                timestamp_us: 0,
                frame_metadata: None,
                buffer: I420Buffer::new(64, 32),
            });
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    let previous = next_subscription(&mut events).await?.publication;
    previous.set_subscribed(false);
    tokio::time::sleep(Duration::from_millis(500)).await;
    previous.set_subscribed(true);
    let replacement = next_subscription(&mut events).await?;
    assert_eq!(previous.sid(), replacement.publication.sid());
    assert_eq!(delivery(&replacement.publication), Delivery::Expected);
    // The old receiver can finish its stall diagnostics before the subscriber
    // processes the queued unsubscribe and asks it to stop.
    let stopped = CancellationToken::new();
    let sid = previous.sid().to_string();
    let restart = restart_stalled_video(&previous, "camera", &sid, &stopped);
    tokio::pin!(restart);
    tokio::select! {
        biased;
        _ = &mut restart => return Err("recovery finished before cancellation".into()),
        () = tokio::task::yield_now() => {}
    }
    assert_eq!(delivery(&replacement.publication), Delivery::Paused);
    stopped.cancel();
    assert!(!restart.await);
    assert_eq!(delivery(&replacement.publication), Delivery::Expected);
    let frames = crate::CameraFrames::default();
    let receiver = super::Receiver::start(replacement, &frames, &CancellationToken::new());
    let frame_result = tokio::time::timeout(Duration::from_secs(10), async {
        while !matches!(frames.latest(&sid), crate::LatestFrame::Available(_)) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    receiver.stop().await;
    video.abort();
    viewer.close().await?;
    publisher.close().await?;
    frame_result?;
    Ok(())
}
