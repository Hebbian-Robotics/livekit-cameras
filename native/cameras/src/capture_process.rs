//! Reads native frames and streams the latest I420 image to the supervisor.

use crate::{CameraCapture, CameraError, CapturedFrame, RawCapturedFrame, backoff::Backoff};
use camera_capture_protocol::{
    CAPTURE_INITIALIZING, CAPTURE_READY, CameraDevice, CaptureMode, CaptureOptions, ReopenPolicy,
    frame_interval,
};
use clap::Parser;
use std::{
    io::Write,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

const REOPEN_DELAY_CAP: Duration = Duration::from_secs(3);
const SUPERVISOR_CHECK_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, thiserror::Error)]
pub enum CaptureProcessError {
    #[error(transparent)]
    Camera(#[from] CameraError),
    #[error(transparent)]
    Media(#[from] camera_media::MediaError),
    #[error("invalid configuration: {0}")]
    Configuration(String),
    #[error("system operation: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Parser)]
struct CaptureArguments {
    name: String,
    device: String,
    #[arg(long)]
    avfoundation_id: bool,
    #[command(flatten)]
    capture: CaptureOptions,
    #[arg(long)]
    stream_fps: std::num::NonZeroU32,
    /// The process id of the supervisor that spawned this process.
    supervisor: u32,
}

/// Run the capture subprocess. On Linux, eligible MJPEG frames use direct decoding
/// when the optional system `TurboJPEG` library is available.
/// Stdout is a binary stream. Diagnostics go to stderr.
///
/// # Errors
/// Returns an error if initialization, capture or writing to the pipe fails.
pub fn run(
    arguments: impl IntoIterator<Item = std::ffi::OsString>,
) -> Result<(), CaptureProcessError> {
    let arguments = CaptureArguments::parse_from(arguments);
    #[cfg(target_os = "linux")]
    match crate::mjpeg::Decoder::open() {
        Ok(mut decoder) => {
            return run_with_conversion(arguments, &mut |frame, storage| {
                decoder.convert(frame, storage)
            });
        }
        Err(error) => {
            let diagnostic = format!(
                "Camera {}: TurboJPEG could not load ({error}). Install libturbojpeg0 on Debian or libturbojpeg on Ubuntu.",
                arguments.name
            );
            if std::env::var_os("LIVEKIT_CAMERA_REQUIRE_TURBOJPEG")
                .is_some_and(|value| value == "1")
            {
                return Err(CaptureProcessError::Configuration(diagnostic));
            }
            eprintln!("{diagnostic} Using the Rust MJPEG decoder.");
        }
    }
    run_with_conversion(arguments, &mut RawCapturedFrame::into_video_reusing)
}

/// Run the same capture subprocess entry point used by embedded publishers.
///
/// # Errors
/// Returns an error if initialization, capture or writing to the pipe fails.
pub fn run_standalone(
    arguments: impl IntoIterator<Item = std::ffi::OsString>,
) -> Result<(), CaptureProcessError> {
    run(arguments)
}

fn run_with_conversion(
    arguments: CaptureArguments,
    convert: &mut dyn FnMut(RawCapturedFrame, Vec<u8>) -> Result<CapturedFrame, CameraError>,
) -> Result<(), CaptureProcessError> {
    let supervisor = arguments.supervisor;
    camera_media::validate_camera_name(&arguments.name)?;
    #[cfg(unix)]
    watch_supervisor(supervisor)?;
    let device = if arguments.avfoundation_id {
        CameraDevice::AvFoundationId(arguments.device.parse().map_err(|_| {
            CaptureProcessError::Configuration("invalid numeric AVFoundation camera ID".into())
        })?)
    } else {
        CameraDevice::Selector(arguments.device)
    };
    eprintln!("Camera {}: capture worker started", arguments.name);
    let mut output = std::io::stdout().lock();
    output.write_all(&[CAPTURE_INITIALIZING])?;
    output.flush()?;
    crate::initialize()?;
    output.write_all(&[CAPTURE_READY])?;
    output.flush()?;
    let mode = arguments.capture.mode();
    let reopen_policy = device.reopen_policy();
    let mut backoff = Backoff::new(REOPEN_DELAY_CAP);
    loop {
        if supervisor_exited(supervisor) {
            return Ok(());
        }
        let attempt_started = Instant::now();
        match capture_to_pipe(
            &device,
            &mut output,
            supervisor,
            mode,
            arguments.stream_fps,
            convert,
        ) {
            Ok(()) => return Ok(()),
            Err(CaptureProcessError::Io(error)) => return Err(error.into()),
            Err(error) => eprintln!("Camera {}: {error}", arguments.name),
        }
        match reopen_policy {
            ReopenPolicy::Stop => {
                eprintln!(
                    "Camera {}: {device} unavailable or disconnected; capture stopped",
                    arguments.name
                );
                return Ok(());
            }
            ReopenPolicy::Retry => {
                let delay = backoff.next_delay(attempt_started.elapsed());
                eprintln!("Camera {}: reopening {device} in {delay:?}", arguments.name);
                std::thread::sleep(delay);
            }
        }
    }
}

/// Native initialization, device reads and pipe writes can block indefinitely.
/// The private capture subprocess must still release its resources when orphaned.
#[cfg(unix)]
fn watch_supervisor(supervisor: u32) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("capture-supervisor".to_owned())
        .spawn(move || {
            loop {
                if supervisor_exited(supervisor) {
                    // WHY: Only this isolated subprocess owns the camera. Process exit closes
                    // its native handles even when another thread cannot unwind a blocked call.
                    std::process::exit(0);
                }
                std::thread::sleep(SUPERVISOR_CHECK_INTERVAL);
            }
        })?;
    Ok(())
}

/// Whether the supervisor that spawned this process is gone: the process is reparented when
/// it exits, even if that happened before this process first looked. A capture process owns a camera and is in its own process group, so it must notice
/// this itself; a device that cannot open writes nothing, so a broken pipe never shows it.
fn supervisor_exited(supervisor: u32) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::process::parent_id() != supervisor
    }
    // Without a portable parent query, a broken pipe is the only signal.
    #[cfg(not(unix))]
    {
        let _ = supervisor;
        false
    }
}

fn capture_to_pipe(
    device: &CameraDevice,
    output: &mut impl Write,
    supervisor: u32,
    mode: CaptureMode,
    stream_fps: std::num::NonZeroU32,
    convert: &mut dyn FnMut(RawCapturedFrame, Vec<u8>) -> Result<CapturedFrame, CameraError>,
) -> Result<(), CaptureProcessError> {
    // Drain the native backend on its own thread. Some backends queue frames
    // without a bound; conversion or a slow pipe must not build up old images.
    let pending_capture = Arc::new(PendingCapture::default());
    let reader_capture = Arc::downgrade(&pending_capture);
    let device = device.clone();
    let capture_thread = std::thread::spawn(move || {
        let capture_result: Result<(), CameraError> = (|| {
            let mut capture = match &device {
                CameraDevice::Selector(selector) => CameraCapture::open_with_mode(selector, mode)?,
                CameraDevice::AvFoundationId(id) => {
                    CameraCapture::open_avfoundation_id_with_mode(*id, mode)?
                }
            };
            let negotiated_format = capture.format();
            eprintln!(
                "Camera {device}: negotiated {}x{} at {} fps ({:?})",
                negotiated_format.width(),
                negotiated_format.height(),
                negotiated_format.frame_rate(),
                negotiated_format.format(),
            );
            loop {
                let raw_frame = capture.read_raw_frame()?;
                let Some(pending_capture) = reader_capture.upgrade() else {
                    return Ok(());
                };
                pending_capture.publish(Ok(raw_frame))?;
            }
        })();
        if let Err(error) = capture_result
            && let Some(pending_capture) = reader_capture.upgrade()
        {
            // The consumer detects a poisoned lock independently.
            let _ = pending_capture.publish(Err(error));
        }
    });
    let mut next_conversion_at = Instant::now();
    let conversion_interval = frame_interval(stream_fps.get());
    let mut conversion_storage = Vec::new();
    loop {
        // WHY: Keep draining the camera during the delay, then decode only its newest frame.
        std::thread::sleep(next_conversion_at.saturating_duration_since(Instant::now()));
        let raw_frame = loop {
            // Sample before taking the frame so a final reader error cannot be
            // mistaken for an unexpected exit between the wait and the check.
            let reader_finished = capture_thread.is_finished();
            if let Some(frame) = pending_capture.take_latest()? {
                break frame;
            }
            if reader_finished {
                return Err(CaptureProcessError::Configuration(
                    "camera reader stopped unexpectedly".to_owned(),
                ));
            }
            if supervisor_exited(supervisor) {
                return Ok(());
            }
        };
        next_conversion_at = Instant::now() + conversion_interval;
        let frame = convert(raw_frame, conversion_storage)?;
        // Private capture protocol: packed dimensions, Unix ns, then I420.
        output.write_all(&frame.i420.width().to_le_bytes())?;
        output.write_all(&frame.i420.height().to_le_bytes())?;
        output.write_all(&frame.captured_at_unix_ns.to_le_bytes())?;
        output.write_all(frame.i420.data())?;
        output.flush()?;
        conversion_storage = frame.i420.into_data();
    }
}

/// Only the newest unconverted frame is useful to a live subscriber.
#[derive(Default)]
struct PendingCapture {
    latest: Mutex<Option<Result<RawCapturedFrame, CameraError>>>,
    ready: Condvar,
}

impl PendingCapture {
    // A reader failure supersedes a queued frame and must reach the consumer.
    fn publish(&self, result: Result<RawCapturedFrame, CameraError>) -> std::io::Result<()> {
        let mut latest = self.latest.lock().map_err(Self::lock_error)?;
        if matches!(*latest, Some(Err(_))) {
            return Ok(());
        }
        *latest = Some(result);
        drop(latest);
        self.ready.notify_one();
        Ok(())
    }

    /// Return None on timeout so the caller can check the reader and supervisor.
    fn take_latest(&self) -> Result<Option<RawCapturedFrame>, CaptureProcessError> {
        let latest = self.latest.lock().map_err(Self::lock_error)?;
        let (mut latest, _) = self
            .ready
            .wait_timeout_while(latest, SUPERVISOR_CHECK_INTERVAL, |slot| slot.is_none())
            .map_err(Self::lock_error)?;
        Ok(latest.take().transpose()?)
    }

    fn lock_error<T>(_: std::sync::PoisonError<T>) -> std::io::Error {
        std::io::Error::other("camera capture state lock poisoned")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nokhwa::utils::{FrameFormat, Resolution};

    #[test]
    fn capture_delivers_the_newest_frame_until_the_reader_fails()
    -> Result<(), Box<dyn std::error::Error>> {
        let pending = PendingCapture::default();
        let frame = |captured_at_unix_ns| RawCapturedFrame {
            buffer: nokhwa::Buffer::new(Resolution::new(1, 1), &[0, 0, 0], FrameFormat::RAWRGB),
            captured_at_unix_ns,
            capture_wait: Duration::ZERO,
        };
        pending.publish(Ok(frame(1)))?;
        pending.publish(Ok(frame(2)))?;
        let newest = pending.take_latest()?.ok_or("missing pending frame")?;
        assert_eq!(newest.captured_at_unix_ns, 2);

        pending.publish(Ok(frame(3)))?;
        pending.publish(Err(CameraError::PermissionDenied))?;
        pending.publish(Ok(frame(4)))?;
        assert!(matches!(
            pending.take_latest(),
            Err(CaptureProcessError::Camera(CameraError::PermissionDenied))
        ));
        Ok(())
    }
}
