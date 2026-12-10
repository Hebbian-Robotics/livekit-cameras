//! Direct planar MJPEG decoding for the standalone Linux capture process.

use crate::{CameraError, CapturedFrame, RawCapturedFrame};
use camera_media::I420Frame;
use libloading::os::unix::{Library, RTLD_LOCAL, RTLD_NOW};
use nokhwa::utils::FrameFormat;
use std::{
    ffi::{c_int, c_ulong, c_void},
    ptr::NonNull,
    time::Instant,
};

const SUBSAMPLING_422: c_int = 1;
const COLOR_SPACE_YCBCR: c_int = 1;

type Init = unsafe extern "C" fn() -> *mut c_void;
type Destroy = unsafe extern "C" fn(*mut c_void) -> c_int;
type ReadHeader = unsafe extern "C" fn(
    *mut c_void,
    *const u8,
    c_ulong,
    *mut c_int,
    *mut c_int,
    *mut c_int,
    *mut c_int,
) -> c_int;
type DecodePlanes = unsafe extern "C" fn(
    *mut c_void,
    *const u8,
    c_ulong,
    *mut *mut u8,
    c_int,
    *mut c_int,
    c_int,
    c_int,
) -> c_int;

pub(crate) struct Decoder {
    initialize: Init,
    destroy: Destroy,
    read_header: ReadHeader,
    decode_planes: DecodePlanes,
    scratch: Vec<u8>,
    _library: Library,
}

impl Decoder {
    pub(crate) fn open() -> Option<Self> {
        // SAFETY: Load the system TurboJPEG ABI with local symbol visibility.
        // Retain the library until after the handle and its function pointers are finished.
        unsafe {
            let library = Library::open(Some("libturbojpeg.so.0"), RTLD_LOCAL | RTLD_NOW).ok()?;
            let initialize = *library.get::<Init>(b"tjInitDecompress\0").ok()?;
            let destroy = *library.get::<Destroy>(b"tjDestroy\0").ok()?;
            let read_header = *library.get::<ReadHeader>(b"tjDecompressHeader3\0").ok()?;
            let decode_planes = *library
                .get::<DecodePlanes>(b"tjDecompressToYUVPlanes\0")
                .ok()?;
            Some(Self {
                initialize,
                destroy,
                read_header,
                decode_planes,
                scratch: Vec::new(),
                _library: library,
            })
        }
    }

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
        let (Ok(expected_width), Ok(expected_height), Ok(length), Ok(output_length)) = (
            c_int::try_from(width),
            c_int::try_from(height),
            c_ulong::try_from(jpeg.len()),
            camera_media::i420_data_len(width, height),
        ) else {
            return false;
        };
        let Some(pixels) = (width as usize).checked_mul(height as usize) else {
            return false;
        };
        let Some(scratch_length) = pixels.checked_mul(2) else {
            return false;
        };
        // Each frame starts with a fresh handle so abbreviated frames cannot
        // inherit custom JPEG tables from a previous frame.
        // SAFETY: The library is still loaded and this call has no arguments.
        let Some(handle) = NonNull::new(unsafe { (self.initialize)() }) else {
            return false;
        };
        let handle = DecodeHandle {
            pointer: handle,
            destroy: self.destroy,
        };
        let (mut jpeg_width, mut jpeg_height, mut subsampling, mut colorspace) = (0, 0, 0, 0);
        // SAFETY: The input slice and each header output remain valid for the call.
        let header_status = unsafe {
            (self.read_header)(
                handle.pointer.as_ptr(),
                jpeg.as_ptr(),
                length,
                &raw mut jpeg_width,
                &raw mut jpeg_height,
                &raw mut subsampling,
                &raw mut colorspace,
            )
        };
        if header_status != 0
            || (jpeg_width, jpeg_height) != (expected_width, expected_height)
            || (subsampling, colorspace) != (SUBSAMPLING_422, COLOR_SPACE_YCBCR)
        {
            return false;
        }

        self.scratch.resize(scratch_length, 0);
        let (y, chroma) = self.scratch.split_at_mut(pixels);
        let (u, v) = chroma.split_at_mut(pixels / 2);
        let mut planes = [y.as_mut_ptr(), u.as_mut_ptr(), v.as_mut_ptr()];
        let mut strides = [jpeg_width, jpeg_width / 2, jpeg_width / 2];
        // SAFETY: For even-width 4:2:2, the disjoint planes have width, width/2
        // and width/2 samples per row, each with exactly jpeg_height rows.
        let decode_status = unsafe {
            (self.decode_planes)(
                handle.pointer.as_ptr(),
                jpeg.as_ptr(),
                length,
                planes.as_mut_ptr(),
                jpeg_width,
                strides.as_mut_ptr(),
                jpeg_height,
                0,
            )
        };
        if decode_status != 0 {
            return false;
        }
        output.resize(output_length, 0);
        let (output_y, chroma) = output.split_at_mut(pixels);
        let (output_u, output_v) = chroma.split_at_mut(pixels / 4);
        for (&sample, normalized) in y.iter().zip(output_y) {
            *normalized = (16 + (219 * u32::from(sample) + 127) / 255) as u8;
        }
        let chroma_width = width as usize / 2;
        for (source, destination) in [(&*u, output_u), (&*v, output_v)] {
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

struct DecodeHandle {
    pointer: NonNull<c_void>,
    destroy: Destroy,
}

impl Drop for DecodeHandle {
    fn drop(&mut self) {
        // SAFETY: This is the owned handle created by tjInitDecompress.
        unsafe { (self.destroy)(self.pointer.as_ptr()) };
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
    fn direct_capture_normalizes_luma_and_averages_vertical_chroma()
    -> Result<(), Box<dyn std::error::Error>> {
        let Some(mut decoder) = Decoder::open() else {
            // Native CI installs TurboJPEG. Local builds also support its absence.
            assert!(
                std::env::var_os("CI").is_none(),
                "install libturbojpeg.so.0"
            );
            return Ok(());
        };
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
        assert_eq!(converted.jpeg, [] as [u8; 0]);
        Ok(())
    }

    #[test]
    fn unsupported_sampling_uses_the_existing_rgb_conversion()
    -> Result<(), Box<dyn std::error::Error>> {
        let Some(mut decoder) = Decoder::open() else {
            assert!(
                std::env::var_os("CI").is_none(),
                "install libturbojpeg.so.0"
            );
            return Ok(());
        };
        let jpeg = camera_media::rgb_to_jpeg(2, 2, &[255, 0, 0].repeat(4))?;
        let baseline = frame(&jpeg, 2, 2).into_video()?;
        let candidate = decoder.convert(frame(&jpeg, 2, 2), Vec::new())?;
        assert_eq!(candidate.i420.data(), baseline.i420.data());
        assert!(matches!(
            decoder.convert(frame(SYNTHETIC_JPEG, 20, 10), Vec::new()),
            Err(CameraError::Media(camera_media::MediaError::InvalidFrame))
        ));
        Ok(())
    }
}
