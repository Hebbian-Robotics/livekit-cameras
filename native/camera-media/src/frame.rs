use crate::MediaError;

/// Contiguous planar BT.601 limited-range Y, U, V, with 2x2 chroma subsampling.
/// Odd edges use ceil(width / 2) and ceil(height / 2) chroma dimensions.
#[derive(Debug, PartialEq, Eq)]
pub struct I420Frame {
    width: u32,
    height: u32,
    data: Vec<u8>,
    y_length: usize,
    chroma_length: usize,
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
    packed_length(y_length, chroma_length)
}

fn packed_length(y_length: usize, chroma_length: usize) -> Result<usize, MediaError> {
    chroma_length
        .checked_mul(2)
        .and_then(|chroma| y_length.checked_add(chroma))
        .ok_or(MediaError::InvalidFrame)
}

impl I420Frame {
    /// Construct a frame from tightly packed Y, U and V storage.
    ///
    /// # Errors
    /// Returns `InvalidFrame` when the dimensions or storage are invalid.
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Result<Self, MediaError> {
        let (y_length, chroma_length) = plane_lengths(width, height)?;
        if data.len() != packed_length(y_length, chroma_length)? {
            return Err(MediaError::InvalidFrame);
        }
        Ok(Self {
            width,
            height,
            data,
            y_length,
            chroma_length,
        })
    }

    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    #[must_use]
    pub fn into_data(self) -> Vec<u8> {
        self.data
    }

    /// Borrow the Y, U and V planes without copying.
    #[must_use]
    pub fn planes(&self) -> I420Planes<'_> {
        let (y, chroma) = self.data.split_at(self.y_length);
        let (u, v) = chroma.split_at(self.chroma_length);
        I420Planes { y, u, v }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_frames_keep_odd_edge_chroma_and_reject_invalid_storage() -> Result<(), MediaError> {
        let frame = I420Frame::new(3, 3, (1..=17).collect())?;
        let planes = frame.planes();
        assert_eq!(planes.y, &[1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(planes.u, &[10, 11, 12, 13]);
        assert_eq!(planes.v, &[14, 15, 16, 17]);
        for (width, height, length) in [(0, 3, 0), (3, 0, 0), (3, 3, 16), (3, 3, 18)] {
            assert!(I420Frame::new(width, height, vec![0; length]).is_err());
        }
        Ok(())
    }
}
