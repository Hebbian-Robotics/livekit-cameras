use crate::{
    config::{CameraConfiguration, CameraDevice, CaptureOptions, ReopenPolicy, frame_interval},
    error::PublisherError,
};
use camera_media::I420Frame;
use cameras::{CameraCapture, CaptureMode, RawCapturedFrame};
use clap::Parser;
use std::{
    io::Write,
    process::Stdio,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, ChildStdout, Command},
    sync::watch,
};
use tokio_util::sync::CancellationToken;

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(15);
const FRAME_TIMEOUT: Duration = Duration::from_secs(5);
const REOPEN_DELAY_CAP: Duration = Duration::from_secs(3);
/// How often a capture process that is waiting for a frame checks that its supervisor lives.
const SUPERVISOR_CHECK_INTERVAL: Duration = Duration::from_secs(1);

pub struct CapturedI420Frame {
    pub captured_at_unix_ns: u128,
    pub i420: I420Frame,
}

/// An isolated native reader: nokhwa's blocking reads cannot be cancelled.
/// Process ownership lets shutdown release even a stalled camera's native handles.
pub struct CaptureWorker {
    pub frames: watch::Receiver<Option<Arc<CapturedI420Frame>>>,
    stop_requested: CancellationToken,
    finished: CancellationToken,
    task: tokio::task::JoinHandle<Result<(), PublisherError>>,
}

impl CaptureWorker {
    /// Start a capture subprocess using the calling executable's private capture entry point.
    ///
    /// # Errors
    /// Returns an error if the current executable or subprocess cannot be started.
    pub fn start(camera: &CameraConfiguration) -> Result<Self, PublisherError> {
        let (frame_sender, frames) = watch::channel(None);
        let mut command = Command::new(std::env::current_exe()?);
        command.arg("__capture").arg(camera.name());
        match camera.device() {
            CameraDevice::Selector(device) => command.arg(device),
            CameraDevice::AvFoundationId(id) => {
                command.arg(id.to_string()).arg("--avfoundation-id")
            }
        };
        let mode = camera.publishing.capture.mode();
        command
            .arg(std::process::id().to_string())
            .arg("--camera-width")
            .arg(mode.width.to_string())
            .arg("--camera-height")
            .arg(mode.height.to_string())
            .arg("--camera-capture-fps")
            .arg(mode.frames_per_second.to_string())
            .arg("--stream-fps")
            .arg(camera.publishing.stream_frame_rate().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        // Only the supervisor handles terminal signals and orders cleanup.
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn()?;
        let output = child.stdout.take().ok_or_else(|| {
            PublisherError::Configuration("capture subprocess has no stdout pipe".to_owned())
        })?;
        let stop_requested = CancellationToken::new();
        let finished = CancellationToken::new();
        let finished_guard = finished.clone().drop_guard();
        let stop = stop_requested.clone();
        let task = tokio::spawn(async move {
            let _finished_guard = finished_guard;
            supervise_capture(&mut child, output, frame_sender, stop, FRAME_TIMEOUT).await
        });
        Ok(Self {
            frames,
            stop_requested,
            finished,
            task,
        })
    }

    /// Wait for the capture process to finish and release its camera handles.
    pub async fn finished(&self) {
        self.finished.cancelled().await;
    }

    /// Stop the capture subprocess and release its resources.
    ///
    /// # Errors
    /// Returns process, pipe or task failures observed during capture or shutdown.
    pub async fn stop(mut self) -> Result<(), PublisherError> {
        self.stop_requested.cancel();
        (&mut self.task).await?
    }
}

impl Drop for CaptureWorker {
    fn drop(&mut self) {
        self.stop_requested.cancel();
    }
}

async fn supervise_capture(
    child: &mut Child,
    mut output: ChildStdout,
    frame_sender: watch::Sender<Option<Arc<CapturedI420Frame>>>,
    stop: CancellationToken,
    frame_timeout: Duration,
) -> Result<(), PublisherError> {
    let capture_result = tokio::select! {
        biased;
        result = read_frames(&mut output, &frame_sender, frame_timeout) => result,
        () = stop.cancelled() => Ok(()),
    };
    let completed_status = child.try_wait()?;
    if completed_status.is_none() {
        child.kill().await?;
    }
    // Release the camera before notifying consumers that they can reopen it.
    frame_sender.send_replace(None);
    capture_result?;
    if let Some(status) = completed_status
        && !status.success()
    {
        return Err(PublisherError::CaptureProcess(status));
    }
    Ok(())
}

async fn read_frames(
    mut output: impl AsyncRead + Unpin,
    frame_sender: &watch::Sender<Option<Arc<CapturedI420Frame>>>,
    frame_timeout: Duration,
) -> Result<(), PublisherError> {
    // Native initialization can include a first-use permission prompt.
    let mut deadline = FIRST_FRAME_TIMEOUT;
    loop {
        let frame = tokio::time::timeout(deadline, read_frame(&mut output))
            .await
            .map_err(|_| PublisherError::CaptureTimeout(deadline))??;
        deadline = frame_timeout;
        let Some(frame) = frame else {
            return Ok(());
        };
        if frame_sender.send(Some(Arc::new(frame))).is_err() {
            return Ok(());
        }
    }
}

async fn read_frame(
    output: &mut (impl AsyncRead + Unpin),
) -> Result<Option<CapturedI420Frame>, PublisherError> {
    let width = match output.read_u32_le().await {
        Ok(width) => width,
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let height = output.read_u32_le().await?;
    let captured_at_unix_ns = output.read_u128_le().await?;
    let length = camera_media::i420_data_len(width, height)?;
    let mut data = vec![0; length];
    output.read_exact(&mut data).await?;
    let i420 = I420Frame::new(width, height, data)?;
    Ok(Some(CapturedI420Frame {
        captured_at_unix_ns,
        i420,
    }))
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

/// Private subprocess entry point; stdout is a binary stream, diagnostics use stderr.
///
/// # Errors
/// Returns an error if initialization, capture or writing to the pipe fails.
pub fn run_capture_process() -> Result<(), PublisherError> {
    let arguments = CaptureArguments::parse_from(std::env::args_os().skip(1));
    let supervisor = arguments.supervisor;
    camera_media::validate_camera_name(&arguments.name)?;
    #[cfg(unix)]
    watch_supervisor(supervisor)?;
    let device = if arguments.avfoundation_id {
        CameraDevice::AvFoundationId(arguments.device.parse().map_err(|_| {
            PublisherError::Configuration("invalid numeric AVFoundation camera ID".into())
        })?)
    } else {
        CameraDevice::Selector(arguments.device)
    };
    eprintln!("Camera {}: capture worker started", arguments.name);
    cameras::initialize()?;
    let mode = arguments.capture.mode();
    let reopen_policy = device.reopen_policy();
    let mut backoff = crate::backoff::Backoff::new(REOPEN_DELAY_CAP);
    let mut output = std::io::stdout().lock();
    loop {
        if supervisor_exited(supervisor) {
            return Ok(());
        }
        let attempt_started = Instant::now();
        match capture_to_pipe(&device, &mut output, supervisor, mode, arguments.stream_fps) {
            Ok(()) => return Ok(()),
            Err(PublisherError::Io(error)) => return Err(error.into()),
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
) -> Result<(), PublisherError> {
    // Drain the native backend on its own thread. Some backends queue frames
    // without a bound; conversion or a slow pipe must not build up old images.
    let pending_capture = Arc::new(PendingCapture::<RawCapturedFrame>::default());
    let reader_capture = Arc::downgrade(&pending_capture);
    let device = device.clone();
    let capture_thread = std::thread::spawn(move || {
        let capture_result: Result<(), cameras::CameraError> = (|| {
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
                pending_capture.replace(raw_frame)?;
            }
        })();
        if let Err(error) = capture_result
            && let Some(pending_capture) = reader_capture.upgrade()
        {
            let Ok(mut pending_state) = pending_capture.state.lock() else {
                return;
            };
            *pending_state = PendingCaptureState::Failed(error);
            pending_capture.ready.notify_one();
        }
    });
    let mut next_conversion_at = Instant::now();
    let conversion_interval = frame_interval(stream_fps.get());
    let mut conversion_storage = Vec::new();
    loop {
        // WHY: Keep draining the camera during the delay, then decode only its newest frame.
        std::thread::sleep(next_conversion_at.saturating_duration_since(Instant::now()));
        let mut pending_state = pending_capture
            .state
            .lock()
            .map_err(|_| std::io::Error::other("camera capture state lock poisoned"))?;
        while matches!(*pending_state, PendingCaptureState::Waiting) {
            let (next_state, _) = pending_capture
                .ready
                .wait_timeout(pending_state, SUPERVISOR_CHECK_INTERVAL)
                .map_err(|_| std::io::Error::other("camera capture state lock poisoned"))?;
            pending_state = next_state;
            if capture_thread.is_finished()
                && matches!(*pending_state, PendingCaptureState::Waiting)
            {
                return Err(PublisherError::Configuration(
                    "camera reader stopped unexpectedly".to_owned(),
                ));
            }
            if supervisor_exited(supervisor) {
                return Ok(());
            }
        }
        let raw_frame = match std::mem::take(&mut *pending_state) {
            PendingCaptureState::Frame(frame) => frame,
            PendingCaptureState::Failed(error) => return Err(error.into()),
            PendingCaptureState::Waiting => continue,
        };
        drop(pending_state);
        next_conversion_at = Instant::now() + conversion_interval;
        let frame = raw_frame.into_video_reusing(conversion_storage)?;
        // Same-executable private protocol: packed dimensions, Unix ns, then I420.
        output.write_all(&frame.i420.width().to_le_bytes())?;
        output.write_all(&frame.i420.height().to_le_bytes())?;
        output.write_all(&frame.captured_at_unix_ns.to_le_bytes())?;
        output.write_all(frame.i420.data())?;
        output.flush()?;
        conversion_storage = frame.i420.into_data();
    }
}

/// Only the newest unconverted frame is useful to a live subscriber.
struct PendingCapture<Frame> {
    state: Mutex<PendingCaptureState<Frame>>,
    ready: Condvar,
}

#[derive(Default)]
enum PendingCaptureState<Frame> {
    #[default]
    Waiting,
    Frame(Frame),
    Failed(cameras::CameraError),
}

impl<Frame> PendingCaptureState<Frame> {
    fn receive_frame(&mut self, frame: Frame) {
        // Reader failure is terminal, even if a previously queued frame was present.
        if !matches!(self, Self::Failed(_)) {
            *self = Self::Frame(frame);
        }
    }
}

impl<Frame> Default for PendingCapture<Frame> {
    fn default() -> Self {
        Self {
            state: Mutex::new(PendingCaptureState::Waiting),
            ready: Condvar::new(),
        }
    }
}

impl<Frame> PendingCapture<Frame> {
    fn replace(&self, frame: Frame) -> std::io::Result<()> {
        self.state
            .lock()
            .map_err(|_| std::io::Error::other("camera capture state lock poisoned"))?
            .receive_frame(frame);
        self.ready.notify_one();
        Ok(())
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
    fn slow_conversion_resumes_with_the_newest_capture() {
        let mut pending_frame = PendingCaptureState::Waiting;
        for frame in [1, 2, 3] {
            pending_frame.receive_frame(frame);
        }
        assert!(matches!(
            std::mem::take(&mut pending_frame),
            PendingCaptureState::Frame(3)
        ));
        assert!(matches!(pending_frame, PendingCaptureState::Waiting));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stalled_capture_is_reaped_after_its_last_complete_frame()
    -> Result<(), Box<dyn std::error::Error>> {
        // One 1x1 I420 frame followed by the header of a second frame. The child
        // keeps stdout open, like a camera blocked reading from its device.
        use tokio::io::AsyncWriteExt;

        let mut child = Command::new("sh")
            .args(["-c", "cat; exec sleep 30"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut input = child.stdin.take().ok_or("missing child stdin")?;
        let mut frames_with_partial_header = Vec::new();
        frames_with_partial_header.extend(1_u32.to_le_bytes()); // Width
        frames_with_partial_header.extend(1_u32.to_le_bytes()); // Height
        frames_with_partial_header.extend(1_u128.to_le_bytes()); // Capture timestamp
        frames_with_partial_header.extend([16, 128, 128]); // I420 planes
        frames_with_partial_header.extend(1_u32.to_le_bytes()); // Next frame's width
        input.write_all(&frames_with_partial_header).await?;
        drop(input);
        let output = child.stdout.take().ok_or("missing child stdout")?;
        let (sender, mut frames) = watch::channel(None);
        let frame_timeout = Duration::from_millis(300);
        let capture = supervise_capture(
            &mut child,
            output,
            sender,
            CancellationToken::new(),
            frame_timeout,
        );
        let observe_frame = async {
            frames.changed().await?;
            Ok::<_, watch::error::RecvError>(
                frames
                    .borrow_and_update()
                    .as_ref()
                    .map(|frame| frame.captured_at_unix_ns),
            )
        };
        let (result, timestamp) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(capture, observe_frame)
        })
        .await?;
        assert_eq!(timestamp?, Some(1));
        assert!(
            matches!(result, Err(PublisherError::CaptureTimeout(timeout)) if timeout == frame_timeout)
        );
        assert!(child.try_wait()?.is_some());
        assert!(frames.borrow().is_none());
        Ok(())
    }
}
