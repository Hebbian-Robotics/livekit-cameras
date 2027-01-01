#![cfg(feature = "self-update")]

use std::io;
use std::process::Command;

#[test]
fn update_ignores_publishing_environment() -> io::Result<()> {
    if cfg!(all(target_os = "linux", target_arch = "aarch64"))
        && option_env!("HEBBIAN_PUBLIC_CLI_RELEASE") == Some("1")
    {
        return Ok(());
    }

    let publisher = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_livekit-camera-publisher"));
        command
            .env("LIVEKIT_URL", "https://example.invalid")
            .env("LIVEKIT_TOKEN", "test-token")
            .env("LIVEKIT_CAMERA_STREAM_FPS", "bad-stream-fps");
        command
    };

    let update = publisher().args(["update", "--check"]).output()?;
    let update_error = String::from_utf8_lossy(&update.stderr);
    assert_eq!(update.status.code(), Some(1), "{update_error}");
    assert!(
        update_error.contains("Use the original installation method"),
        "{update_error}"
    );

    let publish = publisher()
        .args(["--name", "front", "--device", "0"])
        .output()?;
    let publish_error = String::from_utf8_lossy(&publish.stderr);
    assert_eq!(publish.status.code(), Some(2), "{publish_error}");
    assert!(
        publish_error.contains("--camera-stream-fps") && publish_error.contains("bad-stream-fps"),
        "{publish_error}"
    );
    Ok(())
}
