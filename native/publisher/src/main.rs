use livekit_camera_publisher::{capture, cli};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|argument| argument == "__capture")
    {
        capture::run_capture_process()?;
        return Ok(());
    }
    cli::run_from(std::env::args_os())
}
