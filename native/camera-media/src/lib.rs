//! Camera frame types, camera-name validation and color conversion shared by
//! capture, publishing and recording, without capture hardware or streaming
//! transport dependencies. JPEG encoding and RGB-to-I420 conversion are opt-in
//! features so frame consumers can use the types without compiling either encoder.
mod conversion;
mod error;
mod frame;
mod name;

#[cfg(feature = "jpeg")]
pub use conversion::rgb_to_jpeg;
#[cfg(feature = "rgb-to-i420")]
pub use conversion::{rgb_to_i420, rgb_to_i420_reusing};
pub use error::MediaError;
pub use frame::{I420Frame, I420Planes, i420_data_len};
pub use name::{CameraName, validate_camera_name};
