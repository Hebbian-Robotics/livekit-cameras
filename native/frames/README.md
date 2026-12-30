# Latest camera frames

`livekit-camera-frames` provides the newest received image for model calls and
other still-image consumers. For each video track it retains the latest decoded
frame or its encoded JPEG. Readers share JPEG bytes through `Arc`.
Use `frames.latest_received_at("track SID")` to check arrival time without
encoding an image.

```rust,no_run
use livekit_camera_frames::{CameraFrames, LatestFrame};
let frames = CameraFrames::default();
match frames.latest("track SID") {
    LatestFrame::UnknownTrack => {},
    LatestFrame::Waiting => {},
    LatestFrame::Available(frame) => {
        let age = frame.received_at.elapsed();
        let jpeg = frame.jpeg;
    }
}
```

Run `subscribe(url, token, frames.clone(), cancellation_token)` in a task to
receive LiveKit video. Supply a pre-issued subscribe token. The caller owns
credential acquisition, retries, camera naming and freshness policy. `tracks()`
returns both participant identities and track SIDs, including multiple tracks
from one participant. Cancellation, unsubscription and disconnect remove images
and join decoding tasks before returning.

`camera_frame` converts decoded I420 video to an upright JPEG using the frame's
rotation metadata. It does not infer orientation or apply browser mirroring.
On Linux, the bundled TurboJPEG encoder reads unrotated frames directly from
WebRTC's RGBA buffer. Building it requires CMake and a C compiler, plus NASM
for SIMD on x86. Other platforms use the Rust JPEG encoder.

For native capture, keep a `FrameWriter` from `frames.register_writer(identity)`
for the lifetime of the producer. A new registration for the same SID clears the
image and supersedes the previous writer. Late calls to `writer.publish(image)`
return `PublishOutcome::Superseded`. Dropping a writer removes only its own
registration. Producers that manage their own lifetime can use `register`,
`insert` and `remove`. To convert a frame only when a reader requests it, use
`writer.publish_deferred` or `frames.insert_deferred` for manual registrations.

For callers that supply their own JPEGs, the `camera-frame-store` crate
provides the same types without a LiveKit dependency. Run its tests with
`cargo test -p camera-frame-store`.

`captured_at_unix_ns` is set only when the publisher supplies a nonzero capture
timestamp. `received_at` records local arrival on a monotonic clock.
After a conversion error, `latest()` returns `Waiting` until another frame
arrives. `latest_arrival()` retains the failed arrival time and reports
`conversion_failed` so callers can avoid falling back to older tracks.
Callers should reject images that exceed their age limit.

The first `latest()` call for a decoded frame converts it synchronously. Call it
from a blocking worker in async applications. Each track allows one conversion
at a time. New arrivals replace unread frames without waiting for conversion.
Live browser playback should subscribe to LiveKit directly.

## Live-room integration check

Start a local LiveKit development server on port 7880. Supply
`TEST_VIEWER_TOKEN` (subscribe permission) and `TEST_PUBLISHER_TOKEN` (publish
permission) for the same test room, then run:

```sh
cargo test -p livekit-camera-frames --features room-integration --lib --test room -- --ignored
```

This publishes generated video without opening a camera. It checks separate
tracks, late arrival, image availability, unsubscription and cancellation cleanup.
It also checks that a resubscribed track delivers an image after cancellation
interrupts the previous receiver’s stall recovery.
The normal workspace suite skips linking the live-room test. It checks
latest-image replacement, shared readers and all four rotations by decoding the
resulting JPEG pixels.

See the [TLA+ subscriber model](../../formal/subscriber/README.md) to check
receiver replacement, late writes and cleanup under cancellation.
