use livekit_camera_publisher::cli;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(feature = "embedded-capture")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|argument| argument == "__capture")
    {
        livekit_camera_publisher::capture::run_capture_process()?;
        return Ok(());
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(cli::run_process_from(std::env::args_os()))?;
    Ok(())
}
