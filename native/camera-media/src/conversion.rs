#[cfg(feature = "rgb-to-i420")]
use crate::I420Frame;
#[cfg(any(feature = "jpeg", feature = "rgb-to-i420"))]
use crate::MediaError;

/// Convert packed RGB to limited-range BT.601 I420.
///
/// # Errors
/// Returns `InvalidFrame` for empty dimensions, overflow or mismatched storage.
#[cfg(feature = "rgb-to-i420")]
pub fn rgb_to_i420(width: u32, height: u32, rgb: &[u8]) -> Result<I420Frame, MediaError> {
    rgb_to_i420_reusing(width, height, rgb, Vec::new())
}

/// Convert packed RGB to limited-range BT.601 I420, reusing the supplied storage.
///
/// # Errors
/// Returns `InvalidFrame` for empty dimensions, overflow or mismatched storage.
#[cfg(feature = "rgb-to-i420")]
pub fn rgb_to_i420_reusing(
    width: u32,
    height: u32,
    rgb: &[u8],
    mut data: Vec<u8>,
) -> Result<I420Frame, MediaError> {
    let width_pixels = usize::try_from(width).map_err(|_| MediaError::InvalidFrame)?;
    let height_pixels = usize::try_from(height).map_err(|_| MediaError::InvalidFrame)?;
    let pixel_count = width_pixels
        .checked_mul(height_pixels)
        .ok_or(MediaError::InvalidFrame)?;
    let rgb_stride = width.checked_mul(3).ok_or(MediaError::InvalidFrame)?;
    if pixel_count == 0 || pixel_count.checked_mul(3) != Some(rgb.len()) {
        return Err(MediaError::InvalidFrame);
    }
    let chroma_count = width_pixels
        .div_ceil(2)
        .checked_mul(height_pixels.div_ceil(2))
        .ok_or(MediaError::InvalidFrame)?;
    let frame_length = chroma_count
        .checked_mul(2)
        .and_then(|chroma| pixel_count.checked_add(chroma))
        .ok_or(MediaError::InvalidFrame)?;
    data.resize(frame_length, 0);
    let (y_plane, chroma_planes) = data.split_at_mut(pixel_count);
    let (u_plane, v_plane) = chroma_planes.split_at_mut(chroma_count);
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
    Ok(I420Frame {
        width,
        height,
        data,
    })
}

/// Encode packed RGB as quality-85 JPEG.
///
/// # Errors
/// Returns an image error for invalid storage or an encoding failure.
#[cfg(feature = "jpeg")]
pub fn rgb_to_jpeg(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>, MediaError> {
    // Validate before calling the encoder, whose buffer length contract can panic.
    let expected_length = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(3));
    if width == 0 || height == 0 || u64::try_from(rgb.len()).ok() != expected_length {
        return Err(MediaError::InvalidFrame);
    }
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85).encode(
        rgb,
        width,
        height,
        image::ExtendedColorType::Rgb8,
    )?;
    Ok(jpeg)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "Test assertions fail immediately on unexpected outcomes"
)]
mod tests {
    #[cfg(feature = "jpeg")]
    use super::rgb_to_jpeg;
    #[cfg(feature = "rgb-to-i420")]
    use super::{rgb_to_i420, rgb_to_i420_reusing};
    #[cfg(any(feature = "jpeg", feature = "rgb-to-i420"))]
    use crate::MediaError;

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
    fn primary_colour_blocks_have_bt601_planes() -> Result<(), MediaError> {
        // Four uniform 2x2 blocks: red, green, blue, white. Plane ordering matters.
        let mut rgb = Vec::new();
        for _ in 0..2 {
            for colour in [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]] {
                rgb.extend_from_slice(&colour);
                rgb.extend_from_slice(&colour);
            }
        }
        let converted = rgb_to_i420(8, 2, &rgb)?;
        assert_samples_close(
            &converted.data[..16],
            &[
                81, 81, 145, 145, 41, 41, 235, 235, 81, 81, 145, 145, 41, 41, 235, 235,
            ],
        );
        let planes = converted.planes()?;
        assert_samples_close(planes.u, &[90, 54, 240, 128]);
        assert_samples_close(planes.v, &[240, 34, 110, 128]);
        Ok(())
    }

    #[cfg(feature = "rgb-to-i420")]
    #[test]
    fn mixed_block_averages_chroma_and_odd_edges_keep_samples() -> Result<(), MediaError> {
        let rgb = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
        let converted = rgb_to_i420(2, 2, &rgb)?;
        assert_samples_close(&converted.data, &[81, 145, 41, 235, 128, 128]);
        let resized = rgb_to_i420_reusing(1, 1, &[0, 0, 0], converted.data)?;
        assert_eq!(resized.data, [16, 128, 128]);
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
