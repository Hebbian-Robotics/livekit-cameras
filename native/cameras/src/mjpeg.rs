//! Direct planar MJPEG decoding for the standalone Linux capture process.

use crate::{CameraError, CapturedFrame, RawCapturedFrame};
use camera_media::I420Frame;
use nokhwa::utils::FrameFormat;
use std::time::Instant;
use turbojpeg::{Colorspace, Decompressor, Subsamp, YuvImage};

#[derive(Default)]
pub(crate) struct Decoder {
    scratch: Vec<u8>,
}

impl Decoder {
    pub(crate) fn convert(
        &mut self,
        frame: RawCapturedFrame,
        mut storage: Vec<u8>,
    ) -> Result<CapturedFrame, CameraError> {
        let conversion_started = Instant::now();
        let resolution = frame.buffer.resolution();
        let (width, height) = (resolution.width(), resolution.height());
        if frame.buffer.source_frame_format() != FrameFormat::MJPEG
            || !self.decode(frame.buffer.buffer(), width, height, &mut storage)
        {
            let mut converted = frame.into_video_reusing(storage)?;
            converted.conversion_latency = conversion_started.elapsed();
            return Ok(converted);
        }
        Ok(CapturedFrame {
            i420: I420Frame::new(width, height, storage)?,
            jpeg: Vec::new(),
            captured_at_unix_ns: frame.captured_at_unix_ns,
            backend_timestamp: frame.buffer.capture_timestamp(),
            capture_wait: frame.capture_wait,
            conversion_latency: conversion_started.elapsed(),
        })
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "The limited-range formulas bound luma to 16–235 and chroma to 16–240"
    )]
    fn decode(&mut self, jpeg: &[u8], width: u32, height: u32, output: &mut Vec<u8>) -> bool {
        if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            return false;
        }
        let Ok(output_length) = camera_media::i420_data_len(width, height) else {
            return false;
        };
        // A fresh handle prevents abbreviated frames from inheriting earlier JPEG tables.
        let Ok(mut decompressor) = Decompressor::new() else {
            return false;
        };
        let Ok(header) = decompressor.read_header(jpeg) else {
            return false;
        };
        if (header.width, header.height) != (width as usize, height as usize)
            || header.subsamp != Subsamp::Sub2x1
            || header.colorspace != Colorspace::YCbCr
        {
            return false;
        }

        // Tightly packed 4:2:2 has a full luma plane and two half-width chroma planes.
        let pixels = header.width * header.height;
        let Some(scratch_length) = pixels.checked_mul(2) else {
            return false;
        };
        self.scratch.resize(scratch_length, 0);
        let planar = YuvImage {
            pixels: self.scratch.as_mut_slice(),
            width: header.width,
            height: header.height,
            align: 1,
            subsamp: header.subsamp,
        };
        if decompressor.decompress_to_yuv(jpeg, planar).is_err() {
            return false;
        }
        let (y, chroma) = self.scratch.split_at(pixels);
        let (u, v) = chroma.split_at(pixels / 2);
        output.resize(output_length, 0);
        let (output_y, chroma) = output.split_at_mut(pixels);
        let (output_u, output_v) = chroma.split_at_mut(pixels / 4);
        for (&sample, normalized) in y.iter().zip(output_y) {
            *normalized = (16 + (219 * u32::from(sample) + 127) / 255) as u8;
        }
        let chroma_width = width as usize / 2;
        for (source, destination) in [(u, output_u), (v, output_v)] {
            for (rows, row) in source
                .chunks_exact(chroma_width * 2)
                .zip(destination.chunks_exact_mut(chroma_width))
            {
                let (top, bottom) = rows.split_at(chroma_width);
                for ((&top, &bottom), normalized) in top.iter().zip(bottom).zip(row) {
                    let sum = u32::from(top) + u32::from(bottom);
                    *normalized = (16 + (224 * sum + 255) / 510) as u8;
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nokhwa::utils::Resolution;
    use std::time::Duration;

    // Synthetic 18×10 4:2:2 JPEG with a black/white luma split and alternating
    // U rows of 64 and 192. The dimensions exercise a partial JPEG block.
    const SYNTHETIC_JPEG: &[u8] = include_bytes!("fixtures/422-limited-range-check.jpg");

    fn frame(bytes: &[u8], width: u32, height: u32) -> RawCapturedFrame {
        RawCapturedFrame {
            buffer: nokhwa::Buffer::new(Resolution::new(width, height), bytes, FrameFormat::MJPEG),
            captured_at_unix_ns: 123,
            capture_wait: Duration::from_millis(4),
        }
    }

    #[test]
    fn decoder_normalizes_422_then_falls_back_for_unsupported_frames()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut decoder = Decoder::default();
        assert!(decoder.decode(SYNTHETIC_JPEG, 18, 10, &mut Vec::new()));
        let converted = decoder.convert(frame(SYNTHETIC_JPEG, 18, 10), Vec::new())?;
        assert_eq!(converted.captured_at_unix_ns, 123);
        assert_eq!(converted.capture_wait, Duration::from_millis(4));
        assert_eq!((converted.i420.width(), converted.i420.height()), (18, 10));
        let planes = converted.i420.planes();
        for row in planes.y.as_chunks::<18>().0 {
            assert!(row[..8].iter().all(|&sample| (16..=18).contains(&sample)));
            assert!(
                row[10..]
                    .iter()
                    .all(|&sample| (233..=235).contains(&sample))
            );
        }
        assert!(planes.u.iter().all(|&sample| (126..=130).contains(&sample)));
        assert!(planes.v.iter().all(|&sample| (126..=130).contains(&sample)));
        assert_eq!(converted.jpeg.len(), 0);

        // The next frame uses 4:4:4 sampling and reuses the previous output storage.
        let jpeg = camera_media::rgb_to_jpeg(2, 2, &[255, 0, 0].repeat(4))?;
        let fallback = decoder.convert(frame(&jpeg, 2, 2), converted.i420.into_data())?;
        crate::tests::assert_red_video(&fallback.i420);
        assert!(matches!(
            decoder.convert(frame(SYNTHETIC_JPEG, 20, 10), Vec::new()),
            Err(CameraError::Media(camera_media::MediaError::InvalidFrame))
        ));
        Ok(())
    }
}
