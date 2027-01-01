#[cfg(feature = "rgb-to-i420")]
use crate::I420Frame;
#[cfg(any(feature = "jpeg", feature = "rgb-to-i420"))]
use crate::MediaError;

#[cfg(any(feature = "jpeg", feature = "rgb-to-i420"))]
fn check_rgb_storage(width: u32, height: u32, rgb: &[u8]) -> Result<(), MediaError> {
    let pixels = u64::from(width) * u64::from(height);
    let length = pixels.checked_mul(3).ok_or(MediaError::InvalidFrame)?;
    if length == 0 || u64::try_from(rgb.len()).ok() != Some(length) {
        return Err(MediaError::InvalidFrame);
    }
    Ok(())
}

/// Convert packed RGB to limited-range BT.601 I420.
///
/// # Errors
/// Returns `InvalidFrame` for empty dimensions, overflow or mismatched storage.
#[cfg(feature = "rgb-to-i420")]
pub fn rgb_to_i420(width: u32, height: u32, rgb: &[u8]) -> Result<I420Frame, MediaError> {
    rgb_to_i420_reusing(width, height, rgb, Vec::new())
}

/// Like [`rgb_to_i420`], reusing the supplied storage.
#[cfg(feature = "rgb-to-i420")]
pub fn rgb_to_i420_reusing(
    width: u32,
    height: u32,
    rgb: &[u8],
    data: Vec<u8>,
) -> Result<I420Frame, MediaError> {
    check_rgb_storage(width, height, rgb)?;
    let rgb_stride = width.checked_mul(3).ok_or(MediaError::InvalidFrame)?;
    let mut frame = I420Frame::resize_storage(width, height, data)?;
    let (y_plane, u_plane, v_plane) = frame.planes_mut();
    let mut image = yuv::YuvPlanarImageMut {
        y_plane: yuv::BufferStoreMut::Borrowed(y_plane),
        y_stride: width,
        u_plane: yuv::BufferStoreMut::Borrowed(u_plane),
        u_stride: width.div_ceil(2),
        v_plane: yuv::BufferStoreMut::Borrowed(v_plane),
        v_stride: width.div_ceil(2),
        width,
        height,
    };
    yuv::rgb_to_yuv420(
        &mut image,
        rgb,
        rgb_stride,
        yuv::YuvRange::Limited,
        yuv::YuvStandardMatrix::Bt601,
        yuv::YuvConversionMode::Balanced,
    )
    .map_err(|_| MediaError::InvalidFrame)?;
    Ok(frame)
}

/// Encode packed RGB as quality-85 JPEG.
#[cfg(feature = "jpeg")]
pub fn rgb_to_jpeg(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>, MediaError> {
    // Validate before calling the encoder, whose buffer length contract can panic.
    check_rgb_storage(width, height, rgb)?;
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85).encode(
        rgb,
        width,
        height,
        image::ExtendedColorType::Rgb8,
    )?;
    Ok(jpeg)
}

#[cfg(all(test, any(feature = "jpeg", feature = "rgb-to-i420")))]
mod tests {
    use super::*;

    #[cfg(feature = "rgb-to-i420")]
    fn assert_samples_close(actual: &[u8], expected: &[u8]) {
        assert_eq!(actual.len(), expected.len());
        for (actual, expected) in actual.iter().zip(expected) {
            assert!(
                actual.abs_diff(*expected) <= 1,
                "expected {expected}, got {actual}"
            );
        }
    }

    #[cfg(feature = "rgb-to-i420")]
    #[test]
    fn bt601_planes_preserve_colours_and_resize_for_odd_edges() -> Result<(), MediaError> {
        let mut row = Vec::new();
        for colour in [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]] {
            row.extend(colour.repeat(2));
        }
        let converted = rgb_to_i420(8, 2, &row.repeat(2))?;
        let planes = converted.planes();
        assert_samples_close(planes.y, &[81, 81, 145, 145, 41, 41, 235, 235].repeat(2));
        assert_samples_close(planes.u, &[90, 54, 240, 128]);
        assert_samples_close(planes.v, &[240, 34, 110, 128]);
        let resized = rgb_to_i420_reusing(1, 1, &[0, 0, 0], converted.into_data())?;
        assert_eq!(resized.data(), [16, 128, 128]);
        assert!(matches!(
            rgb_to_i420(2, 2, &[0; 3]),
            Err(MediaError::InvalidFrame)
        ));
        Ok(())
    }

    #[cfg(feature = "jpeg")]
    #[test]
    fn jpeg_encoding_rejects_mismatched_storage() {
        assert!(matches!(
            rgb_to_jpeg(2, 2, &[0; 3]),
            Err(MediaError::InvalidFrame)
        ));
    }
}
