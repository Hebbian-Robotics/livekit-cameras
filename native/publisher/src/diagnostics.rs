use camera_media::CameraName;
use livekit::{
    prelude::LocalVideoTrack,
    webrtc::stats::{OutboundRtpStats, RtcStats},
};
use std::{
    io::Write as _,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::Instant;
use tokio_util::task::AbortOnDropHandle;

/// The task is aborted with its publication, including on errors or cancellation.
pub(crate) struct PublishingDiagnostics {
    _task: AbortOnDropHandle<()>,
    submission_age_us: Option<Arc<AtomicU64>>,
}

impl PublishingDiagnostics {
    pub(crate) fn start(
        name: CameraName,
        track: LocalVideoTrack,
        enabled: bool,
        metrics_path: Option<PathBuf>,
        publication_number: usize,
    ) -> Self {
        let periodic = enabled || metrics_path.is_some();
        let submission_age_us = periodic.then(|| Arc::new(AtomicU64::new(u64::MAX)));
        let reported_age = submission_age_us.clone();
        let task = tokio::spawn(async move {
            // The encoder may not exist until the first frame has been submitted.
            tokio::time::sleep(Duration::from_secs(1)).await;
            let mut previous = None;
            let mut next_metrics_write = Instant::now();
            let cadence = if enabled { 5 } else { 30 };
            loop {
                match track.get_stats().await {
                    Ok(statistics) => {
                        if let Some(rates) = report_statistics(
                            &name,
                            &statistics,
                            reported_age.as_deref(),
                            &mut previous,
                            enabled,
                        ) && let Some(path) = &metrics_path
                            && Instant::now() >= next_metrics_write
                        {
                            next_metrics_write = Instant::now() + Duration::from_secs(30);
                            let path = path.clone();
                            let age = reported_age.as_ref().and_then(|age| {
                                let value = age.load(Ordering::Relaxed);
                                (value != u64::MAX).then(|| Duration::from_micros(value))
                            });
                            let sampled_at = SystemTime::now();
                            let camera_name = name.clone();
                            let result = tokio::task::spawn_blocking(move || {
                                write_metrics(
                                    &path,
                                    &camera_name,
                                    publication_number,
                                    rates,
                                    age,
                                    sampled_at,
                                )
                            })
                            .await;
                            if let Ok(Err(error)) = result {
                                eprintln!("Camera publisher {name}: cannot write metrics: {error}");
                            }
                        }
                    }
                    Err(error) => {
                        eprintln!(
                            "Camera publisher {name}: publishing statistics unavailable: {error}"
                        );
                    }
                }
                if !periodic {
                    return;
                }
                tokio::time::sleep(Duration::from_secs(cadence)).await;
            }
        });
        Self {
            _task: AbortOnDropHandle::new(task),
            submission_age_us,
        }
    }

    pub(crate) fn record_submission(&self, captured_at_unix_ns: u128) {
        let Some(age) = &self.submission_age_us else {
            return;
        };
        let microseconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|now| now.as_nanos().checked_sub(captured_at_unix_ns))
            .and_then(|nanoseconds| u64::try_from(nanoseconds / 1000).ok())
            .unwrap_or(u64::MAX);
        age.store(microseconds, Ordering::Relaxed);
    }
}

fn report_statistics(
    name: &CameraName,
    statistics: &[RtcStats],
    submission_age_us: Option<&AtomicU64>,
    previous: &mut Option<EncodingSnapshot>,
    log_rates: bool,
) -> Option<EncodingRates> {
    let main_stream = statistics
        .iter()
        .filter_map(|statistic| {
            let RtcStats::OutboundRtp(outbound) = statistic else {
                return None;
            };
            if outbound.stream.kind != "video" {
                return None;
            }
            let codec = statistics
                .iter()
                .find_map(|statistic| match statistic {
                    RtcStats::Codec(codec) if codec.rtc.id == outbound.stream.codec_id => {
                        Some(codec.codec.mime_type.as_str())
                    }
                    _ => None,
                })
                .unwrap_or("unavailable");
            // WHY: Retransmission streams do not describe the encoder.
            (!codec.eq_ignore_ascii_case("video/rtx")).then_some((outbound, codec))
        })
        .max_by_key(|(outbound, _)| outbound.sent.bytes_sent);
    let Some((outbound, codec)) = main_stream else {
        eprintln!("Camera publisher {name}: codec and encoder statistics unavailable");
        return None;
    };
    let encoder = if outbound.outbound.encoder_implementation.is_empty() {
        "unavailable"
    } else {
        &outbound.outbound.encoder_implementation
    };
    if previous.is_none() {
        eprintln!("Camera publisher {name}: negotiated codec={codec}; encoder={encoder}");
    }
    let age = submission_age_us?;
    let current = EncodingSnapshot::new(outbound);
    let rates = previous
        .as_ref()
        .and_then(|previous| current.rates_since(previous));
    if log_rates && let Some(rates) = &rates {
        let age = match age.load(Ordering::Relaxed) {
            u64::MAX => "unavailable".to_owned(),
            microseconds => format!(
                "{:.2} ms",
                Duration::from_micros(microseconds).as_secs_f64() * 1000.0
            ),
        };
        let encode_time = rates.encode_ms.map_or_else(
            || "unavailable".to_owned(),
            |milliseconds| format!("{milliseconds:.2} ms"),
        );
        eprintln!(
            "Camera publisher {name}: codec={codec}; encoder={encoder}; encoded_fps={:.2}; sent_kbit_s={:.1}; mean_encode={encode_time}; latest_submission_age={age}",
            rates.frames_per_second, rates.kilobits_per_second
        );
    }
    *previous = Some(current);
    rates
}

fn write_metrics(
    path: &Path,
    camera_name: &CameraName,
    publication_number: usize,
    rates: EncodingRates,
    age: Option<Duration>,
    sampled_at: SystemTime,
) -> std::io::Result<()> {
    let labels = format!(r#"{{camera="{camera_name}",publication="{publication_number}"}}"#);
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut output = tempfile::NamedTempFile::new_in(parent)?;
    let unix_seconds = sampled_at
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    writeln!(
        output,
        "camera_publisher_encoded_frames_per_second{labels} {}",
        rates.frames_per_second
    )?;
    writeln!(
        output,
        "camera_publisher_sent_frames_per_second{labels} {}",
        rates.sent_frames_per_second
    )?;
    if let Some(age) = age {
        writeln!(
            output,
            "camera_publisher_submission_age_seconds{labels} {}",
            age.as_secs_f64()
        )?;
    }
    writeln!(
        output,
        "camera_publisher_sample_unixtime{labels} {unix_seconds}"
    )?;
    output.persist(path)?;
    Ok(())
}

struct EncodingSnapshot {
    sampled_at: Instant,
    ssrc: u32,
    frames: u32,
    sent_frames: u32,
    bytes: u64,
    encode_seconds: f64,
}

impl EncodingSnapshot {
    fn new(statistics: &OutboundRtpStats) -> Self {
        Self {
            sampled_at: Instant::now(),
            ssrc: statistics.stream.ssrc,
            frames: statistics.outbound.frames_encoded,
            sent_frames: statistics.outbound.frames_sent,
            bytes: statistics.sent.bytes_sent,
            encode_seconds: statistics.outbound.total_encode_time,
        }
    }

    // Throughput is approximate telemetry; sub-byte precision is unnecessary.
    #[allow(clippy::cast_precision_loss)]
    fn rates_since(&self, previous: &Self) -> Option<EncodingRates> {
        if self.ssrc != previous.ssrc {
            return None;
        }
        let seconds = self
            .sampled_at
            .checked_duration_since(previous.sampled_at)?
            .as_secs_f64();
        let frames = self.frames.checked_sub(previous.frames)?;
        let sent_frames = self.sent_frames.checked_sub(previous.sent_frames)?;
        let bytes = self.bytes.checked_sub(previous.bytes)?;
        let encode_seconds = self.encode_seconds - previous.encode_seconds;
        if seconds <= 0.0 || !encode_seconds.is_finite() || encode_seconds < 0.0 {
            return None;
        }
        Some(EncodingRates {
            frames_per_second: f64::from(frames) / seconds,
            sent_frames_per_second: f64::from(sent_frames) / seconds,
            kilobits_per_second: bytes as f64 * 8.0 / seconds / 1000.0,
            encode_ms: (frames > 0).then(|| encode_seconds * 1000.0 / f64::from(frames)),
        })
    }
}

struct EncodingRates {
    frames_per_second: f64,
    sent_frames_per_second: f64,
    kilobits_per_second: f64,
    encode_ms: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publications_have_distinct_prometheus_label_sets() -> Result<(), Box<dyn std::error::Error>>
    {
        let camera = CameraName::try_from("front".to_owned())?;
        let directory = tempfile::tempdir()?;
        for (number, expected) in [
            (
                1,
                r#"camera_publisher_sent_frames_per_second{camera="front",publication="1"} 11"#,
            ),
            (
                2,
                r#"camera_publisher_sent_frames_per_second{camera="front",publication="2"} 11"#,
            ),
        ] {
            let path = directory.path().join(format!("{number}.prom"));
            write_metrics(
                &path,
                &camera,
                number,
                EncodingRates {
                    frames_per_second: 12.0,
                    sent_frames_per_second: 11.0,
                    kilobits_per_second: 200.0,
                    encode_ms: None,
                },
                None,
                UNIX_EPOCH + Duration::from_secs(1),
            )?;
            assert!(
                std::fs::read_to_string(path)?
                    .lines()
                    .any(|line| line == expected)
            );
        }
        Ok(())
    }

    #[test]
    fn rates_use_interval_deltas_and_reject_reset_counters() -> Result<(), &'static str> {
        let previous = EncodingSnapshot {
            sampled_at: Instant::now(),
            ssrc: 1,
            frames: 100,
            sent_frames: 98,
            bytes: 50_000,
            encode_seconds: 1.0,
        };
        let mut current = EncodingSnapshot {
            sampled_at: previous.sampled_at + Duration::from_secs(5),
            ssrc: 1,
            frames: 175,
            sent_frames: 168,
            bytes: 675_000,
            encode_seconds: 1.15,
        };
        let rates = current
            .rates_since(&previous)
            .ok_or("missing interval rates")?;
        assert!((rates.frames_per_second - 15.0).abs() < 1e-9);
        assert!((rates.sent_frames_per_second - 14.0).abs() < 1e-9);
        assert!((rates.kilobits_per_second - 1000.0).abs() < 1e-9);
        assert!((rates.encode_ms.ok_or("missing encode duration")? - 2.0).abs() < 1e-9);
        current.frames = previous.frames;
        assert!(
            current
                .rates_since(&previous)
                .is_some_and(|rates| rates.encode_ms.is_none())
        );
        current.frames = 0;
        assert!(current.rates_since(&previous).is_none());
        current.frames = 175;
        current.ssrc = 2;
        assert!(current.rates_since(&previous).is_none());
        Ok(())
    }
}
