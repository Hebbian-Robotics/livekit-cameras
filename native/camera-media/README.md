# Camera media types

`camera-media` holds the frame types and conversions shared by capture,
publishing, subscribing and recording, without capture hardware or streaming
transport dependencies. Dependents can use planar frames and camera-name
validation without compiling Nokhwa, platform camera backends or the LiveKit SDK.

- `I420Frame` and `I420Planes` describe tightly packed planar BT.601
  limited-range video, with ceil-divided chroma dimensions on odd edges.
  `I420Frame::new` validates dimensions and storage once. `I420Frame::planes`
  borrows the planes, and `i420_data_len` computes the packed storage length.
- `validate_camera_name` enforces the shared `[a-z0-9_]{1,40}` participant and
  directory naming rule.
- `rgb_to_i420` (feature `rgb-to-i420`) converts packed RGB to I420.
- `rgb_to_jpeg` (feature `jpeg`) encodes packed RGB as quality-85 JPEG.

Both encoders are opt-in features and off by default. The recorder depends on
the frame types only and compiles neither encoder; the frame subscriber enables
`jpeg`; the capture crate enables both.
