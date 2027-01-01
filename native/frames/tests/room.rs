use livekit::{
    Room, RoomOptions,
    options::TrackPublishOptions,
    prelude::{LocalTrack, LocalVideoTrack},
    webrtc::{
        video_frame::{I420Buffer, VideoFrame, VideoRotation},
        video_source::{RtcVideoSource, VideoResolution, native::NativeVideoSource},
    },
};
use livekit_camera_frames::{CameraFrames, LatestFrame, subscribe};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[tokio::test]
#[ignore = "requires TEST_VIEWER_TOKEN and TEST_PUBLISHER_TOKEN with a local LiveKit server"]
async fn multiple_tracks_and_late_arrivals_produce_images_and_cancel_cleanly()
-> Result<(), Box<dyn std::error::Error>> {
    let frames = CameraFrames::default();
    let stopped = CancellationToken::new();
    let viewer_token = std::env::var("TEST_VIEWER_TOKEN")?;
    let subscriber = tokio::spawn({
        let frames = frames.clone();
        let stopped = stopped.clone();
        async move { subscribe("ws://127.0.0.1:7880", &viewer_token, frames, stopped).await }
    });
    let (room, _) = Room::connect(
        "ws://127.0.0.1:7880",
        &std::env::var("TEST_PUBLISHER_TOKEN")?,
        RoomOptions::default(),
    )
    .await?;
    let mut cameras = Vec::new();
    for (name, brightness) in [("dark", 16), ("light", 235)] {
        let source = NativeVideoSource::new(
            VideoResolution {
                width: 64,
                height: 32,
            },
            false,
        );
        let track =
            LocalVideoTrack::create_video_track(name, RtcVideoSource::Native(source.clone()));
        let publication = room
            .local_participant()
            .publish_track(LocalTrack::Video(track), TrackPublishOptions::default())
            .await?;
        cameras.push((publication.sid(), source, brightness));
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                for (_, source, luma) in &cameras {
                    let mut buffer = I420Buffer::new(64, 32);
                    let (y_plane, u_plane, v_plane) = buffer.data_mut();
                    y_plane.fill(*luma);
                    u_plane.fill(128);
                    v_plane.fill(128);
                    source.capture_frame(&VideoFrame {
                        rotation: VideoRotation::VideoRotation0,
                        timestamp_us: 0,
                        frame_metadata: None,
                        buffer,
                    });
                }
                if cameras.iter().all(|(sid, _, _)| {
                    matches!(frames.latest(&sid.to_string()), LatestFrame::Available(_))
                }) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await?;
    }
    assert_eq!(frames.tracks().len(), 2);
    for (sid, _, brightness) in &cameras {
        let LatestFrame::Available(frame) = frames.latest(&sid.to_string()) else {
            return Err("missing image".into());
        };
        assert_eq!((frame.width, frame.height), (64, 32));
        assert_eq!(frame.captured_at_unix_ns, None);
        let image = image::load_from_memory(&frame.jpeg)?.to_luma8();
        assert_eq!(image.dimensions(), (64, 32));
        assert!(image.get_pixel(32, 16)[0].abs_diff(*brightness) < 40);
    }
    let removed_sid = &cameras[0].0;
    room.local_participant()
        .unpublish_track(removed_sid)
        .await?;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !matches!(
            frames.latest(&removed_sid.to_string()),
            LatestFrame::UnknownTrack
        ) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?;
    assert_eq!(frames.tracks().len(), 1);
    assert!(matches!(
        frames.latest(&cameras[1].0.to_string()),
        LatestFrame::Available(_)
    ));
    stopped.cancel();
    tokio::time::timeout(Duration::from_secs(10), subscriber).await???;
    assert_eq!(frames.tracks(), Vec::new());
    room.close().await?;
    Ok(())
}
