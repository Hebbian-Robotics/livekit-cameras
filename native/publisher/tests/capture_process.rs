//! A capture process must release its camera even when its supervisor disappears.

#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

#[test]
fn a_capture_process_exits_after_its_supervisor_dies() -> Result<(), Box<dyn std::error::Error>> {
    let mut supervisor = Command::new("sh")
        .args([
            "-c",
            r#""$1" __capture orphan /nonexistent/camera $$ --stream-fps 15 >/dev/null </dev/null &
               read -r release || :"#,
            "capture-supervisor",
            env!("CARGO_BIN_EXE_livekit-camera-publisher"),
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let diagnostics = supervisor.stderr.take().ok_or("missing diagnostics pipe")?;
    let (diagnostic_sender, diagnostic_receiver) = mpsc::channel();
    let diagnostic_reader = std::thread::spawn(move || -> std::io::Result<()> {
        for line in BufReader::new(diagnostics).lines() {
            if diagnostic_sender.send(line?).is_err() {
                break;
            }
        }
        Ok(())
    });

    let startup_deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let line = diagnostic_receiver
            .recv_timeout(startup_deadline.saturating_duration_since(Instant::now()))?;
        if line.contains("Camera orphan: capture worker started") {
            break;
        }
    }

    drop(supervisor.stdin.take());
    assert!(supervisor.wait()?.success());

    // The worker inherits stderr, so the pipe stays open until it also exits.
    let shutdown_deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match diagnostic_receiver
            .recv_timeout(shutdown_deadline.saturating_duration_since(Instant::now()))
        {
            Ok(_) => {}
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                return Err("capture worker outlived its supervisor".into());
            }
        }
    }
    diagnostic_reader
        .join()
        .map_err(|_| "diagnostics reader panicked")??;
    Ok(())
}
