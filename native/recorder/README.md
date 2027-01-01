# LiveKit camera recorder

`livekit-camera-recorder` subscribes to LiveKit video and sends timestamped H.264
packets and segment events to a caller-provided `VideoOutput`. It uses the `ffmpeg`
executable on PATH. See the [native build prerequisites](../../CONTRIBUTING.md#native-rust).

Call [`record_room`](src/room.rs) with a LiveKit URL, a pre-issued subscribe
token, an `Arc<dyn VideoOutput>`, an encoder selection and a cancellation token.
Pass `hardware_encoder_available()` to use VAAPI when the Linux probe succeeds
and `libx264` otherwise. Pass `false` to force software encoding. Cancel the
token from another task to stop receiving frames and finalize each encoder
before the function returns. The caller owns authentication, reconnection
and the output format.

For direct encoding without the LiveKit SDK, use `camera-recording`.
Its `CameraWriter` takes an I420 frame, a
`VideoRotation` and a Unix nanosecond timestamp. Run the encoder tests with
`cargo test -p camera-recording` and FFmpeg on PATH.

The default output names use lowercased LiveKit track SIDs. Override
`VideoOutput::camera_name` to select a name based on participant identity and
track SID, or return `None` to skip a track.
The recorder skips [invalid names](../camera-media/README.md). Reusing a name
replaces the previous recording for that name.

The recorder converts nonzero publisher timestamps from Unix microseconds
to nanoseconds and uses frame arrival time otherwise. Exposure times and
clock synchronization are unknown. The synchronous output methods may be
called concurrently. A slow destination can slow encoding and increase
dropped frames. Return an error when output fails.

The packet callback receives Annex B H.264 with Unix nanosecond timestamps.
Segment events report dimensions and boundaries. The recorder emits
`CameraError` for a failed track and continues recording the others.
`RecorderError::Media` carries validation failures from
[camera-media](../camera-media/README.md).
