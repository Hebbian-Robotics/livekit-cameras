//! Command-line entry point for the native camera publisher.

use std::ffi::OsString;

use crate::{config::CameraConfiguration, publisher};
use clap::Parser;
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(about = "Publish a local camera to a LiveKit room")]
struct Arguments {
    /// `LiveKit` server URL.
    #[arg(long, env = "LIVEKIT_URL")]
    url: String,
    /// A token granting camera publication to the desired room.
    #[arg(long, env = "LIVEKIT_TOKEN", hide_env_values = true)]
    token: String,
    /// Track name: 1–40 lowercase letters, digits or underscores.
    #[arg(long)]
    name: String,
    /// Camera index, device path or native identifier.
    #[arg(long)]
    device: String,
    #[command(flatten)]
    publishing: crate::config::PublishingOptions,
}

/// Run the publisher command with a program name followed by its arguments.
///
/// Invalid command-line input and help are handled by Clap.
///
/// # Errors
/// Returns an error if the runtime, camera, or LiveKit publication fails.
pub fn run_from(
    arguments: impl IntoIterator<Item = OsString>,
) -> Result<(), Box<dyn std::error::Error>> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(publish(Arguments::parse_from(arguments)))
}

async fn publish(arguments: Arguments) -> Result<(), Box<dyn std::error::Error>> {
    let mut camera = CameraConfiguration::new(arguments.name, arguments.device)?;
    camera.publishing = arguments.publishing;
    cameras::initialize()?;
    let stopped = CancellationToken::new();
    let signal_stopped = stopped.clone();
    tokio::spawn(async move {
        #[cfg(unix)]
        {
            if let Ok(mut termination) =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            {
                tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = termination.recv() => {} }
            } else {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
        signal_stopped.cancel();
    });
    publisher::publish_camera(camera, &arguments.url, &arguments.token, stopped).await?;
    Ok(())
}
