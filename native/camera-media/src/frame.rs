use crate::MediaError;

/// Contiguous planar BT.601 limited-range Y, U, V, with 2x2 chroma subsampling.
/// Odd edges use ceil(width / 2) and ceil(height / 2) chroma dimensions.
#[derive(Debug, PartialEq, Eq)]
pub struct I420Frame {
    layout: I420Layout,
    data: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
struct I420Layout {
    width: u32,
    height: u32,
    y_length: usize,
    chroma_length: usize,
}

/// Borrowed planar storage, with tightly packed rows and ceil-divided chroma.
pub struct I420Planes<'frame> {
    pub y: &'frame [u8],
    pub u: &'frame [u8],
    pub v: &'frame [u8],
}

impl I420Layout {
    fn new(width: u32, height: u32) -> Result<Self, MediaError> {
        let y_length = usize::try_from(u64::from(width) * u64::from(height))
            .map_err(|_| MediaError::InvalidFrame)?;
        if y_length == 0 {
            return Err(MediaError::InvalidFrame);
        }
        let chroma_length =
            usize::try_from(u64::from(width.div_ceil(2)) * u64::from(height.div_ceil(2)))
                .map_err(|_| MediaError::InvalidFrame)?;
        Ok(Self {
            width,
            height,
            y_length,
            chroma_length,
        })
    }

    fn packed_length(&self) -> Result<usize, MediaError> {
        self.chroma_length
            .checked_mul(2)
            .and_then(|chroma| self.y_length.checked_add(chroma))
            .ok_or(MediaError::InvalidFrame)
    }
}

/// The byte length of tightly packed I420 storage for nonzero dimensions.
pub fn i420_data_len(width: u32, height: u32) -> Result<usize, MediaError> {
    I420Layout::new(width, height)?.packed_length()
}

impl I420Frame {
    /// Reject empty dimensions, overflow and storage that is not an exact fit.
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Result<Self, MediaError> {
        let layout = I420Layout::new(width, height)?;
        if data.len() != layout.packed_length()? {
            return Err(MediaError::InvalidFrame);
        }
        Ok(Self { layout, data })
    }

    #[cfg(feature = "rgb-to-i420")]
    pub(super) fn resize_storage(
        width: u32,
        height: u32,
        mut data: Vec<u8>,
    ) -> Result<Self, MediaError> {
        let layout = I420Layout::new(width, height)?;
        data.resize(layout.packed_length()?, 0);
        Ok(Self { layout, data })
    }

    #[cfg(feature = "rgb-to-i420")]
    pub(super) fn planes_mut(&mut self) -> (&mut [u8], &mut [u8], &mut [u8]) {
        let (y, chroma) = self.data.split_at_mut(self.layout.y_length);
        let (u, v) = chroma.split_at_mut(self.layout.chroma_length);
        (y, u, v)
    }

    #[must_use]
    pub fn width(&self) -> u32 {
        self.layout.width
    }

    #[must_use]
    pub fn height(&self) -> u32 {
        self.layout.height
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
        let (y, chroma) = self.data.split_at(self.layout.y_length);
        let (u, v) = chroma.split_at(self.layout.chroma_length);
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
