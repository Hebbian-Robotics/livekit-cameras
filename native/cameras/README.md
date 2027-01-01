# Native camera capture

A native camera capture library and `cameras` binary. `livekit-camera-publisher`
uses it to publish frames to a LiveKit room.

Run from the repository root:

```sh
cargo run -p cameras -- list
cargo run -p cameras -- --camera chest=/dev/video0 grab chest --out frame.jpg --count 150
cargo run -p cameras -- grab 0 --out frame.jpg
```

Repeat `--camera name=device` to assign [camera names](../camera-media/README.md)
to devices. For example, use `--camera chest=/run/cameras/cam_chest`.
Native indices, Linux `/dev/videoN` paths and stable symlinks (including
`/run/cameras/*` and `/dev/v4l/by-id/*`), and native identifiers on macOS and Windows
are supported.
The capture tool does not support URLs or video files.

The [capture backends](Cargo.toml) are V4L2 on Linux, AVFoundation on macOS
and Media Foundation on Windows. See the [native build prerequisites](../../CONTRIBUTING.md#native-rust).
On macOS, grant the terminal camera access before enumeration.

On Linux, both the embedded capture subprocess and the standalone
`livekit-camera-capture` helper try to decode even-sized 4:2:2 YCbCr MJPEG
frames directly into limited-range I420. Linux builds statically link the bundled
TurboJPEG decoder. No system TurboJPEG package or runtime configuration is
needed. Unsupported frame layouts and decode failures fall back to the Rust
decoder. JPEG snapshots still use the Rust decoder, which supplies standard
MJPEG Huffman tables for frames that omit them.

The [default mode](../camera-capture-protocol/src/lib.rs) prioritizes MJPEG.
Other modes prioritize the closest resolution, then frame rate, with MJPEG
as a tiebreaker. The CLI prints the negotiated format.
`--count` captures and converts every frame and writes the last JPEG to `--out`.

`CameraCapture::capture` returns a `Snapshot` with `video.i420` and `jpeg`.
For video only, call `read_raw_frame` followed by `into_video` to get a
`VideoFrame` without encoding a JPEG. The Unix nanosecond timestamp records
host receipt immediately after the native frame read, before decoding.
Exposure time is unknown.
The optional backend timestamp may use a different clock.

The CLI reports achieved throughput, mean blocking capture wait, and mean
RGB decode + I420 + JPEG conversion time. Throughput excludes device opening and
includes the final file write. These timings do not measure sensor-to-host
latency or guarantee newest-frame delivery. The native backend controls buffering.
Validate capture on the target device.
