# Camera media types

`camera-media` provides planar frames and camera-name validation without
camera backends or the LiveKit SDK. Enable the [encoder features](Cargo.toml)
only for the conversions you use.

- `I420Frame` and `I420Planes` describe tightly packed planar BT.601
  limited-range video, with ceil-divided chroma dimensions on odd edges.
  `I420Frame::new` validates dimensions and storage once. `I420Frame::planes`
  borrows the planes, and `i420_data_len` computes the packed storage length.
- [`CameraName::try_from`](src/name.rs) checks a name once for use in
  capture, publishing and recording.
- `rgb_to_i420` (feature `rgb-to-i420`) converts packed RGB to I420.
- `rgb_to_jpeg` (feature `jpeg`) encodes packed RGB as quality-85 JPEG.
