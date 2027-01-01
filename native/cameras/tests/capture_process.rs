#![cfg(unix)]

use camera_capture_protocol::CAPTURE_INITIALIZING;
use std::io::{self, Read};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn a_capture_process_exits_after_its_supervisor_dies() -> Result<(), Box<dyn std::error::Error>> {
    let mut supervisor = Command::new("sh")
        .args([
            "-c",
            r#""$1" orphan /nonexistent/camera $$ --stream-fps 15 </dev/null &
               read -r release || :"#,
            "capture-supervisor",
            env!("CARGO_BIN_EXE_livekit-camera-capture"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut output = supervisor.stdout.take().ok_or("missing capture pipe")?;
    let (started, startup) = mpsc::channel();
    let (closed, shutdown) = mpsc::channel();
    std::thread::spawn(move || {
        let mut marker = [0];
        let _ = started.send(output.read_exact(&mut marker).map(|()| marker[0]));
        let _ = closed.send(io::copy(&mut output, &mut io::sink()));
    });

    let timeout = Duration::from_secs(20);
    assert_eq!(startup.recv_timeout(timeout)??, CAPTURE_INITIALIZING);
    drop(supervisor.stdin.take());
    assert!(supervisor.wait()?.success());
    // The worker inherits stdout, so EOF requires both processes to exit.
    shutdown.recv_timeout(timeout)??;
    Ok(())
}
