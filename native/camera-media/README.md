# Camera media types

`camera-media` holds the frame types and conversions shared by capture,
publishing, subscribing and recording, without capture hardware or streaming
transport dependencies. Dependents can use planar frames and camera-name
validation without compiling Nokhwa, platform camera backends or the LiveKit SDK.

- `I420Frame` and `I420Planes` describe tightly packed planar BT.601
  limited-range video, with ceil-divided chroma dimensions on odd edges.
  `I420Frame::planes` validates that dimensions and storage agree, and
  `i420_data_len` computes the packed storage length for valid dimensions.
- `validate_camera_name` enforces the shared `[a-z0-9_]{1,40}` participant and
  directory naming rule.
- `rgb_to_i420` (feature `rgb-to-i420`) converts packed RGB to I420.
- `rgb_to_jpeg` (feature `jpeg`) encodes packed RGB as quality-85 JPEG.

Both encoders are opt-in features and off by default. The recorder depends on
the frame types only and compiles neither encoder; the frame subscriber enables
`jpeg`; the capture crate enables both.

## Migrating from the capture crate's types

These types used to live in the `cameras` crate, which re-exports them from
`cameras::conversion` so existing import paths keep working and a captured frame
can pass straight to `CameraWriter::write`. The error types changed because
frame operations no longer depend on capture:

- `I420Frame::planes` returns `camera_media::MediaError` instead of
  `cameras::CameraError`. Match on `MediaError::InvalidFrame` instead of
  `cameras::CameraError::InvalidFrame`.
- `cameras::CameraError::InvalidFrame` is removed. Capture APIs surface frame
  validation as `cameras::CameraError::Media`, which wraps `MediaError`.
- `validate_camera_name` returns `MediaError::InvalidCameraName` instead of
  `cameras::CameraError::Configuration`. The `cameras::validate_camera_name`
  re-export keeps the old path but returns the new error type.
- `rgb_to_i420` and `rgb_to_jpeg` return `MediaError`; `rgb_to_jpeg` encoding
  failures are `MediaError::Jpeg` instead of `cameras::CameraError::Image`.
- `RecorderError::Camera` is now `RecorderError::Media` and carries
  `camera_media::MediaError` instead of `cameras::CameraError`, since the
  recorder no longer depends on capture. Callers matching on
  `RecorderError::Camera` should match on `RecorderError::Media`.
