#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("invalid frame dimensions or plane storage length")]
    InvalidFrame,
    #[error("invalid camera name {0:?}; use 1–40 lowercase letters, digits or underscores")]
    InvalidCameraName(String),
    #[cfg(feature = "jpeg")]
    #[error("JPEG conversion: {0}")]
    Jpeg(#[from] image::ImageError),
}
