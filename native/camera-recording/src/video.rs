use super::{
    RecordingError, VideoEvent, VideoOutput,
    nut::{NutReader, NutWriter},
    unix_nanoseconds,
};
use camera_media::{CameraName, I420Frame};
#[cfg(unix)]
use nix::sys::signal::{Signal, kill};
#[cfg(unix)]
use nix::unistd::Pid;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::{
    process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio},
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::Duration,
};

/// Clockwise rotation to apply before encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoRotation {
    Degrees0,
    Degrees90,
    Degrees180,
    Degrees270,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PictureFormat {
    width: u32,
    height: u32,
    rotation: VideoRotation,
}

impl PictureFormat {
    fn encoded_dimensions(self) -> (u32, u32) {
        match self.rotation {
            VideoRotation::Degrees0 | VideoRotation::Degrees180 => (self.width, self.height),
            VideoRotation::Degrees90 | VideoRotation::Degrees270 => (self.height, self.width),
        }
    }
}

// Reap the encoder even if writing to its pipe or reading packets fails.
struct EncoderProcess {
    process_id: u32,
    exited: Receiver<std::io::Result<ExitStatus>>,
    reaped: bool,
}

impl EncoderProcess {
    fn new(mut child: Child) -> Self {
        let process_id = child.id();
        let (sender, exited) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(child.wait());
        });
        Self {
            process_id,
            exited,
            reaped: false,
        }
    }

    fn spawn_piped(
        command: &mut Command,
    ) -> Result<(Self, ChildStdin, ChildStdout), RecordingError> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let process = Self::new(child);
        let stdin =
            stdin.ok_or_else(|| RecordingError::InvalidData("encoder stdin unavailable".into()))?;
        let stdout = stdout
            .ok_or_else(|| RecordingError::InvalidData("encoder stdout unavailable".into()))?;
        Ok((process, stdin, stdout))
    }

    /// The exit status, or `None` when the process outlives `limit`.
    fn exit_within(&mut self, limit: Duration) -> std::io::Result<Option<ExitStatus>> {
        match self.exited.recv_timeout(limit) {
            Ok(status) => {
                self.reaped = true;
                status.map(Some)
            }
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => {
                self.reaped = true;
                Err(std::io::Error::other("the process waiter ended"))
            }
        }
    }

    fn wait(&mut self, operation: &'static str) -> Result<(), RecordingError> {
        match self.exit_within(Duration::from_secs(30))? {
            Some(status) if status.success() => Ok(()),
            Some(status) => Err(RecordingError::Process { operation, status }),
            None => Err(RecordingError::Timeout(operation)),
        }
    }
}

impl Drop for EncoderProcess {
    fn drop(&mut self) {
        if !self.reaped
            && let Ok(pid) = i32::try_from(self.process_id)
        {
            #[cfg(unix)]
            let _ = kill(Pid::from_raw(pid), Signal::SIGKILL);
            #[cfg(windows)]
            let _ = Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/F"])
                .status();
            let _ = self.exited.recv();
        }
    }
}

#[cfg(target_os = "linux")]
#[must_use]
pub fn hardware_encoder_available() -> bool {
    let process = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-vaapi_device",
            "/dev/dri/renderD128",
            "-f",
            "lavfi",
            "-i",
            "color=size=640x480:rate=15",
            "-frames:v",
            "1",
            "-vf",
            "format=nv12,hwupload",
            "-c:v",
            "h264_vaapi",
            "-f",
            "null",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(child) = process else { return false };
    let mut process = EncoderProcess::new(child);
    matches!(process.exit_within(Duration::from_secs(10)), Ok(Some(status)) if status.success())
}

#[cfg(not(target_os = "linux"))]
#[must_use]
pub fn hardware_encoder_available() -> bool {
    false
}

struct TimestampedEncoder {
    pipe: ChildStdin,
    frames: NutWriter,
    process: EncoderProcess,
    packets: std::thread::JoinHandle<Result<u64, RecordingError>>,
    first_at_unix_us: u64,
    last_pts: i64,
}

impl TimestampedEncoder {
    fn start(
        picture: PictureFormat,
        hardware: bool,
        first_at: u64,
        camera: &CameraName,
        archive: &Arc<dyn VideoOutput>,
    ) -> Result<Self, RecordingError> {
        let mut command = Command::new("ffmpeg");
        command.args(["-hide_banner", "-loglevel", "error"]);
        if hardware {
            command.args(["-vaapi_device", "/dev/dri/renderD128"]);
        }
        command.args(["-f", "nut", "-i", "pipe:0"]);
        let rotation = match picture.rotation {
            VideoRotation::Degrees0 => "",
            VideoRotation::Degrees90 => "transpose=clock",
            VideoRotation::Degrees180 => "transpose=clock,transpose=clock",
            VideoRotation::Degrees270 => "transpose=cclock",
        };
        let filter = [rotation, if hardware { "format=nv12,hwupload" } else { "" }]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(",");
        if !filter.is_empty() {
            command.args(["-vf", &filter]);
        }
        // Preserve source timestamps with a portable microsecond time base.
        command.args(["-fps_mode", "vfr", "-enc_time_base", "1:1000000"]);
        if hardware {
            command.args(["-c:v", "h264_vaapi", "-qp", "23"]);
        } else {
            command.args([
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-tune",
                "zerolatency",
                "-crf",
                "23",
                "-pix_fmt",
                "yuv420p",
            ]);
        }
        // Include SPS/PPS with every keyframe so decoding can start there.
        command
            .args(["-bf", "0", "-g", "30", "-bsf:v", "dump_extra=freq=keyframe"])
            .args(["-f", "nut", "pipe:1"])
            .stderr(Stdio::inherit());
        #[cfg(unix)]
        command.process_group(0);
        let (process, pipe, encoded) = EncoderProcess::spawn_piped(&mut command)?;
        let first_at_unix_us = first_at / 1000;
        let archive = archive.clone();
        let camera = camera.to_owned();
        let packets = std::thread::spawn(move || {
            archive_packets(encoded, &camera, first_at_unix_us, &archive)
        });
        Ok(Self {
            pipe,
            frames: NutWriter::new(picture.width, picture.height),
            process,
            packets,
            first_at_unix_us,
            last_pts: -1,
        })
    }

    fn write(&mut self, frame: &I420Frame, timestamp: u64) -> Result<(), RecordingError> {
        let relative = i128::from(timestamp / 1000) - i128::from(self.first_at_unix_us);
        let pts = i64::try_from(relative.max(i128::from(self.last_pts) + 1))
            .map_err(|_| RecordingError::InvalidData("frame timestamp overflow".into()))?;
        self.last_pts = pts;
        self.frames.write_frame(&mut self.pipe, pts, frame.data())?;
        Ok(())
    }

    fn finish(mut self) -> Result<FinishedEncode, RecordingError> {
        drop(self.pipe);
        self.process.wait("video encoder")?;
        let packets = self
            .packets
            .join()
            .map_err(|_| RecordingError::InvalidData("packet reader panicked".into()))??;
        let last_frame_unix_nano = u64::try_from(
            i128::from(self.first_at_unix_us) * 1000 + i128::from(self.last_pts.max(0)) * 1000,
        )
        .map_err(|_| RecordingError::InvalidData("frame timestamp overflow".into()))?;
        Ok(FinishedEncode {
            packets,
            last_frame_unix_nano,
        })
    }
}

struct FinishedEncode {
    packets: u64,
    last_frame_unix_nano: u64,
}

fn archive_packets(
    encoded: ChildStdout,
    camera: &CameraName,
    first_at_unix_us: u64,
    archive: &Arc<dyn VideoOutput>,
) -> Result<u64, RecordingError> {
    let mut reader = NutReader::new(encoded);
    let mut packets = 0_u64;
    loop {
        let packet = match reader.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => return Ok(packets),
            // An encoder killed mid-write ends the stream abruptly; keep what arrived.
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(packets),
            Err(error) => return Err(error.into()),
        };
        let (numerator, denominator) = reader.time_base();
        let elapsed = i128::from(packet.timestamp) * i128::from(numerator) * 1_000_000_000
            / i128::from(denominator.max(1));
        let timestamp = u64::try_from(i128::from(first_at_unix_us) * 1000 + elapsed)
            .map_err(|_| RecordingError::InvalidData("encoded timestamp overflow".into()))?;
        archive
            .video(camera.as_str(), timestamp, packet.data)
            .map_err(RecordingError::Output)?;
        packets += 1;
    }
}

pub struct CameraWriter {
    camera: CameraName,
    hardware: bool,
    archive: Arc<dyn VideoOutput>,
    segment: Option<Segment>,
}

struct Segment {
    picture: PictureFormat,
    name: String,
    encoder: TimestampedEncoder,
    received_frames: u64,
}

impl CameraWriter {
    /// Validate the camera name before the first frame starts the encoder.
    pub fn new(
        camera: String,
        hardware: bool,
        archive: Arc<dyn VideoOutput>,
    ) -> Result<Self, RecordingError> {
        Ok(Self::for_camera(
            CameraName::try_from(camera)?,
            hardware,
            archive,
        ))
    }

    pub fn for_camera(camera: CameraName, hardware: bool, archive: Arc<dyn VideoOutput>) -> Self {
        Self {
            camera,
            hardware,
            archive,
            segment: None,
        }
    }

    /// Encode a frame at its Unix timestamp in nanoseconds.
    pub fn write(
        &mut self,
        frame: &I420Frame,
        rotation: VideoRotation,
        timestamp: u64,
    ) -> Result<(), RecordingError> {
        let picture = PictureFormat {
            width: frame.width(),
            height: frame.height(),
            rotation,
        };
        if self
            .segment
            .as_ref()
            .is_none_or(|segment| segment.picture != picture)
        {
            self.finish()?;
            let seconds = i64::try_from(timestamp / 1_000_000_000)
                .map_err(|_| RecordingError::InvalidData("timestamp overflow".into()))?;
            let nanos = u32::try_from(timestamp % 1_000_000_000)
                .map_err(|_| RecordingError::InvalidData("nanosecond overflow".into()))?;
            let started = chrono::DateTime::from_timestamp(seconds, nanos)
                .ok_or_else(|| RecordingError::InvalidData("timestamp outside UTC range".into()))?;
            let encoder = TimestampedEncoder::start(
                picture,
                self.hardware,
                timestamp,
                &self.camera,
                &self.archive,
            )?;
            let segment = format!(
                "{}/{}",
                self.camera,
                started.format("%Y-%m-%dT%H-%M-%S-%6fZ")
            );
            let (width, height) = picture.encoded_dimensions();
            self.archive
                .event(VideoEvent::SegmentStarted {
                    camera: self.camera.as_str(),
                    segment: &segment,
                    timestamp,
                    width,
                    height,
                })
                .map_err(RecordingError::Output)?;
            self.segment = Some(Segment {
                picture,
                name: segment,
                encoder,
                received_frames: 0,
            });
        }
        if let Some(segment) = &mut self.segment {
            segment.encoder.write(frame, timestamp)?;
            segment.received_frames += 1;
        }
        Ok(())
    }

    /// Finalize the active segment.
    pub fn finish(&mut self) -> Result<(), RecordingError> {
        if let Some(segment) = self.segment.take() {
            let finished = segment.encoder.finish()?;
            self.archive
                .event(VideoEvent::SegmentEnded {
                    camera: self.camera.as_str(),
                    segment: &segment.name,
                    timestamp: finished.last_frame_unix_nano,
                })
                .map_err(RecordingError::Output)?;
            self.archive
                .event(VideoEvent::Statistics {
                    camera: self.camera.as_str(),
                    received: segment.received_frames,
                    encoded: finished.packets,
                    timestamp: unix_nanoseconds(),
                })
                .map_err(RecordingError::Output)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OutputError;
    use std::sync::mpsc;

    #[derive(Debug, PartialEq)]
    enum Recording {
        Started(u64, u32, u32),
        Packet(u64),
        Ended(u64),
        Statistics(u64, u64),
    }

    struct Output(mpsc::Sender<Recording>);

    impl VideoOutput for Output {
        /// Accept an Annex B H.264 packet at its Unix timestamp in nanoseconds.
        fn video(&self, camera: &str, timestamp: u64, packet: Vec<u8>) -> Result<(), OutputError> {
            assert_eq!(camera, "front");
            assert!(packet.starts_with(&[0, 0, 1]) || packet.starts_with(&[0, 0, 0, 1]));
            self.0.send(Recording::Packet(timestamp))?;
            Ok(())
        }

        fn event(&self, event: VideoEvent<'_>) -> Result<(), OutputError> {
            self.0.send(match event {
                VideoEvent::SegmentStarted {
                    timestamp,
                    width,
                    height,
                    ..
                } => Recording::Started(timestamp, width, height),
                VideoEvent::SegmentEnded { timestamp, .. } => Recording::Ended(timestamp),
                VideoEvent::Statistics {
                    received, encoded, ..
                } => Recording::Statistics(received, encoded),
                _ => return Err("unexpected recording event".into()),
            })?;
            Ok(())
        }
    }

    #[test]
    fn h264_packets_preserve_capture_timestamps_across_keyframes() -> Result<(), OutputError> {
        let (sender, recording) = mpsc::channel();
        let mut writer = CameraWriter::new("front".into(), false, Arc::new(Output(sender)))?;
        let start = 1_700_000_000_123_456_000_u64;
        let offsets_us = [0, 66_667, 175_111, 175_112, 5_000_000]
            .into_iter()
            .chain((51..=150).map(|index| index * 100_000));
        let mut expected = vec![Recording::Started(start, 480, 640)];
        // Large frames require NUT checksums. The long gaps exceed its low-bit timestamp window.
        let frame_length = camera_media::i420_data_len(640, 480)?;
        for (index, offset) in offsets_us.enumerate() {
            let frame = I420Frame::new(640, 480, vec![u8::try_from(index)?; frame_length])?;
            let timestamp = start + offset * 1_000;
            writer.write(&frame, VideoRotation::Degrees90, timestamp)?;
            expected.push(Recording::Packet(timestamp));
        }
        writer.finish()?;
        expected.push(Recording::Ended(start + 15_000_000_000));
        expected.push(Recording::Statistics(105, 105));
        assert_eq!(recording.try_iter().collect::<Vec<_>>(), expected);
        Ok(())
    }
}
