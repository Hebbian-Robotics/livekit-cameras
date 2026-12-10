use crate::{
    config::{CameraConfiguration, CameraDevice},
    error::PublisherError,
};
use camera_capture_protocol::{CAPTURE_INITIALIZING, CAPTURE_READY};
use camera_media::I420Frame;
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, ChildStdout, Command},
    sync::watch,
};
use tokio_util::sync::CancellationToken;

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(15);
const FRAME_TIMEOUT: Duration = Duration::from_secs(5);
const CAPTURE_EXIT_GRACE_PERIOD: Duration = Duration::from_secs(1);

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
    /// Start the capture subprocess for the configured camera.
    ///
    /// # Errors
    /// Returns an error if the current executable or subprocess cannot be started.
    pub fn start(camera: &CameraConfiguration) -> Result<Self, PublisherError> {
        let (frame_sender, frames) = watch::channel(None);
        let mut command = capture_command()?;
        command.arg(camera.name());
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
        let mut child = command.spawn().map_err(|error| {
            let executable = command.as_std().get_program().to_string_lossy();
            std::io::Error::new(
                error.kind(),
                format!("could not start capture executable {executable}: {error}"),
            )
        })?;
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

fn capture_command() -> std::io::Result<Command> {
    if let Some(helper) = std::env::var_os("LIVEKIT_CAMERA_CAPTURE_HELPER") {
        return Ok(Command::new(helper));
    }
    let executable = std::env::current_exe()?;
    #[cfg(feature = "embedded-capture")]
    {
        let mut command = Command::new(executable);
        command.arg("__capture");
        Ok(command)
    }
    #[cfg(not(feature = "embedded-capture"))]
    {
        Ok(Command::new(executable.with_file_name(format!(
            "livekit-camera-capture{}",
            std::env::consts::EXE_SUFFIX
        ))))
    }
}

/// Run the private capture entry point in an executable embedding native capture.
///
/// # Errors
/// Returns an error if initialization, capture or writing to the pipe fails.
#[cfg(feature = "embedded-capture")]
pub fn run_capture_process() -> Result<(), PublisherError> {
    use cameras::capture_process::CaptureProcessError;
    cameras::capture_process::run(std::env::args_os().skip(1)).map_err(|error| match error {
        CaptureProcessError::Camera(error) => error.into(),
        CaptureProcessError::Media(error) => error.into(),
        CaptureProcessError::Configuration(detail) => PublisherError::Configuration(detail),
        CaptureProcessError::Io(error) => error.into(),
    })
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
        result = read_frames(&mut output, &frame_sender, frame_timeout) => Some(result),
        () = stop.cancelled() => None,
    };
    let pipe_closed = match &capture_result {
        Some(Ok(())) => true,
        Some(Err(PublisherError::Io(error))) => error.kind() == std::io::ErrorKind::UnexpectedEof,
        _ => false,
    };
    let completed_status = if pipe_closed {
        // The pipe may close just before the OS makes the exit status available.
        tokio::select! {
            status = child.wait() => Some(status?),
            () = tokio::time::sleep(CAPTURE_EXIT_GRACE_PERIOD) => child.try_wait()?,
            () = stop.cancelled() => child.try_wait()?,
        }
    } else {
        child.try_wait()?
    };
    if completed_status.is_none() {
        child.kill().await?;
    }
    // Release the camera before notifying consumers that they can reopen it.
    frame_sender.send_replace(None);
    if let Some(status) = completed_status
        && !status.success()
    {
        return Err(PublisherError::CaptureProcess(status));
    }
    capture_result.unwrap_or(Ok(()))
}

async fn read_frames(
    mut output: impl AsyncRead + Unpin,
    frame_sender: &watch::Sender<Option<Arc<CapturedI420Frame>>>,
    frame_timeout: Duration,
) -> Result<(), PublisherError> {
    tokio::time::timeout(
        FIRST_FRAME_TIMEOUT,
        read_capture_marker(&mut output, CAPTURE_INITIALIZING),
    )
    .await
    .map_err(|_| PublisherError::CaptureTimeout(FIRST_FRAME_TIMEOUT))??;
    // A first-use permission prompt can remain open until the user answers.
    // supervise_capture still handles cancellation while waiting.
    read_capture_marker(&mut output, CAPTURE_READY).await?;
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

async fn read_capture_marker(
    output: &mut (impl AsyncRead + Unpin),
    expected: u8,
) -> Result<(), PublisherError> {
    let marker = output.read_u8().await?;
    if marker != expected {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("invalid capture handshake marker {marker:#04x}"),
        )
        .into());
    }
    Ok(())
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

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "Test assertions fail immediately on unexpected outcomes"
)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[cfg(unix)]
    #[tokio::test]
    async fn capture_initialization_failure_reports_the_child_exit_status()
    -> Result<(), Box<dyn std::error::Error>> {
        let initializing_marker = format!("\\0{CAPTURE_INITIALIZING:03o}");
        let mut child = Command::new("sh")
            .args([
                "-c",
                "printf '%b' \"$1\"; exec 1>&-; sleep 0.05; exit 23",
                "capture",
                &initializing_marker,
            ])
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let output = child.stdout.take().ok_or("missing child stdout")?;
        let (sender, _receiver) = watch::channel(None);
        let result = supervise_capture(
            &mut child,
            output,
            sender,
            CancellationToken::new(),
            FRAME_TIMEOUT,
        )
        .await;
        assert!(
            matches!(result, Err(PublisherError::CaptureProcess(status)) if status.code() == Some(23))
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn permission_wait_does_not_use_the_first_frame_deadline()
    -> Result<(), Box<dyn std::error::Error>> {
        let (mut writer, reader) = tokio::io::duplex(64);
        let (sender, receiver) = watch::channel(None);
        let mut frame_bytes = vec![CAPTURE_READY];
        frame_bytes.extend(1_u32.to_le_bytes()); // Width
        frame_bytes.extend(1_u32.to_le_bytes()); // Height
        frame_bytes.extend(5_u128.to_le_bytes()); // Capture timestamp
        frame_bytes.extend([16, 128, 128]); // I420 planes
        let send = async {
            writer.write_all(&[CAPTURE_INITIALIZING]).await?;
            tokio::time::sleep(FIRST_FRAME_TIMEOUT * 2).await;
            writer.write_all(&frame_bytes).await?;
            writer.shutdown().await
        };
        let (result, write_result) =
            tokio::join!(read_frames(reader, &sender, FRAME_TIMEOUT), send);
        result?;
        write_result?;
        assert_eq!(
            receiver
                .borrow()
                .as_ref()
                .map(|frame| frame.captured_at_unix_ns),
            Some(5)
        );
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stalled_capture_is_reaped_after_its_last_complete_frame()
    -> Result<(), Box<dyn std::error::Error>> {
        // One 1x1 I420 frame followed by the header of a second frame. The child
        // keeps stdout open, like a camera blocked reading from its device.
        let mut child = Command::new("sh")
            .args(["-c", "cat; exec sleep 30"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut input = child.stdin.take().ok_or("missing child stdin")?;
        let mut frames_with_partial_header = vec![CAPTURE_INITIALIZING, CAPTURE_READY];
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
