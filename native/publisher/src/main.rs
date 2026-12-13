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
    // WHY: The updater also enables AWS-LC. LiveKit WebSockets expect a process-wide default when both providers are present.
    #[cfg(feature = "self-update")]
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(cli::run_process_from(std::env::args_os()))?;
    Ok(())
}
