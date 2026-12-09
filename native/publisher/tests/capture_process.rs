//! A capture process owns a camera and runs in its own process group, so it must exit by
//! itself when the supervisor that spawned it dies without cleaning up.

#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn process_is_running(process_id: &str) -> bool {
    Command::new("ps")
        .args(["-o", "stat=", "-p", process_id])
        .output()
        .is_ok_and(|output| {
            let status = String::from_utf8_lossy(&output.stdout);
            let status = status.trim();
            output.status.success() && !status.is_empty() && !status.starts_with('Z')
        })
}

#[test]
fn a_capture_process_exits_after_its_supervisor_dies() -> Result<(), Box<dyn std::error::Error>> {
    let scratch = tempfile::tempdir()?;
    let diagnostics = scratch.path().join("capture.log");
    let mut supervisor = Command::new("sh")
        .args([
            "-c",
            r#""$1" __capture orphan /nonexistent/camera $$ --stream-fps 15 >/dev/null </dev/null &
               echo "$!"
               read -r release || :"#,
            "capture-supervisor",
            env!("CARGO_BIN_EXE_livekit-camera-publisher"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(&diagnostics)?)
        .spawn()?;
    let mut process_id = String::new();
    let mut stdout = BufReader::new(
        supervisor
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("missing supervisor stdout"))?,
    );
    stdout.read_line(&mut process_id)?;
    let process_id = process_id.trim();
    assert!(
        !process_id.is_empty(),
        "the supervisor reported a process id"
    );

    let startup_deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let log = std::fs::read_to_string(&diagnostics)?;
        assert!(
            process_is_running(process_id) && Instant::now() < startup_deadline,
            "capture did not reach its device reopen loop: {log}"
        );
        if log.contains("reopening /nonexistent/camera") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(supervisor.stdin.take());
    assert!(supervisor.wait()?.success());

    let deadline = Instant::now() + Duration::from_secs(20);
    while process_is_running(process_id) {
        assert!(
            Instant::now() < deadline,
            "capture process {process_id} outlived its supervisor"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}
