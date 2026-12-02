use crate::MediaError;

/// Contiguous planar BT.601 limited-range Y, U, V, with 2x2 chroma subsampling.
/// Odd edges use ceil(width / 2) and ceil(height / 2) chroma dimensions.
#[derive(Debug, PartialEq, Eq)]
pub struct I420Frame {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Borrowed planar storage, with tightly packed rows and ceil-divided chroma.
pub struct I420Planes<'frame> {
    pub y: &'frame [u8],
    pub u: &'frame [u8],
    pub v: &'frame [u8],
}

/// Luma and chroma plane lengths for nonzero dimensions, rejecting overflow.
fn plane_lengths(width: u32, height: u32) -> Result<(usize, usize), MediaError> {
    let width = usize::try_from(width).map_err(|_| MediaError::InvalidFrame)?;
    let height = usize::try_from(height).map_err(|_| MediaError::InvalidFrame)?;
    let y_length = width.checked_mul(height).ok_or(MediaError::InvalidFrame)?;
    let chroma_length = width
        .div_ceil(2)
        .checked_mul(height.div_ceil(2))
        .ok_or(MediaError::InvalidFrame)?;
    if y_length == 0 {
        return Err(MediaError::InvalidFrame);
    }
    Ok((y_length, chroma_length))
}

/// The byte length of tightly packed I420 storage for the given dimensions.
///
/// # Errors
/// Returns `InvalidFrame` for zero or overflowing dimensions.
pub fn i420_data_len(width: u32, height: u32) -> Result<usize, MediaError> {
    let (y_length, chroma_length) = plane_lengths(width, height)?;
    chroma_length
        .checked_mul(2)
        .and_then(|chroma| y_length.checked_add(chroma))
        .ok_or(MediaError::InvalidFrame)
}

impl I420Frame {
    /// Borrow the Y, U and V planes without copying.
    ///
    /// # Errors
    /// Returns `InvalidFrame` if dimensions and storage disagree.
    pub fn planes(&self) -> Result<I420Planes<'_>, MediaError> {
        let (y_length, chroma_length) = plane_lengths(self.width, self.height)?;
        if self.data.len() != i420_data_len(self.width, self.height)? {
            return Err(MediaError::InvalidFrame);
        }
        let (y, chroma) = self.data.split_at(y_length);
        let (u, v) = chroma.split_at(chroma_length);
        Ok(I420Planes { y, u, v })
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "Test assertions fail immediately on unexpected outcomes"
)]
mod tests {
    use super::*;

    #[test]
    fn packed_storage_length_matches_plane_layout() {
        assert_eq!(i420_data_len(2, 2).unwrap(), 6);
        // Odd edges keep ceil-divided chroma samples.
        assert_eq!(i420_data_len(1, 1).unwrap(), 3);
        assert_eq!(i420_data_len(3, 3).unwrap(), 17);
        for zero in [(0, 2), (2, 0), (0, 0)] {
            assert!(matches!(
                i420_data_len(zero.0, zero.1),
                Err(MediaError::InvalidFrame)
            ));
        }
    }

    #[test]
    fn planes_split_only_exactly_sized_storage() {
        let frame = I420Frame {
            width: 2,
            height: 2,
            data: vec![1, 2, 3, 4, 5, 6],
        };
        let planes = frame.planes().unwrap();
        assert_eq!(planes.y, &[1, 2, 3, 4]);
        assert_eq!(planes.u, &[5]);
        assert_eq!(planes.v, &[6]);
        for data in [Vec::new(), vec![0; 5], vec![0; 7]] {
            let invalid = I420Frame {
                width: 2,
                height: 2,
                data,
            };
            assert!(matches!(invalid.planes(), Err(MediaError::InvalidFrame)));
        }
    }
}
