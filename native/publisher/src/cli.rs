//! Command-line entry point for the native camera publisher.

use std::ffi::OsString;

use crate::{config::CameraConfiguration, error::PublisherError, publisher};
use clap::Parser;
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(about = "Publish a local camera to one or more LiveKit rooms")]
struct Arguments {
    /// `LiveKit` server URL.
    #[arg(long, env = "LIVEKIT_URL")]
    url: String,
    /// Camera publishing token for each room on this server.
    #[arg(
        long = "token",
        env = "LIVEKIT_TOKEN",
        value_delimiter = ',',
        hide_env_values = true,
        required = true
    )]
    tokens: Vec<String>,
    /// Track name: 1–40 lowercase letters, digits or underscores.
    #[arg(long)]
    name: String,
    /// Camera index, device path or native identifier.
    #[arg(long)]
    device: String,
    #[command(flatten)]
    publishing: crate::config::PublishingOptions,
}

/// Run the publisher as a process entry point.
///
/// Pass a program name followed by its arguments. The caller must exit the
/// process when this function returns, since Tokio installs process-wide
/// signal handlers. Applications with their own lifecycle can call
/// [`publisher::publish_camera`] with their own cancellation token.
///
/// Invalid command-line input and help are handled by Clap.
///
/// # Errors
/// Returns an error if capture or publication fails.
pub async fn run_process_from(
    arguments: impl IntoIterator<Item = OsString>,
) -> Result<(), PublisherError> {
    let arguments = Arguments::parse_from(arguments);
    let mut camera = CameraConfiguration::new(arguments.name, arguments.device)?;
    camera.publishing = arguments.publishing;
    cameras::initialize()?;
    let stopped = CancellationToken::new();
    let publication = publisher::publish_camera_to_rooms(
        camera,
        &arguments.url,
        &arguments.tokens,
        stopped.clone(),
    );
    tokio::pin!(publication);
    tokio::select! {
        result = &mut publication => result,
        () = wait_for_shutdown() => {
            stopped.cancel();
            publication.await
        }
    }
}

async fn wait_for_shutdown() {
    #[cfg(unix)]
    if let Ok(mut termination) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = termination.recv() => {} }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_preference_and_stream_limit_apply_independently() -> Result<(), clap::Error> {
        let common = [
            "publisher",
            "--url",
            "wss://example.test",
            "--token",
            "room-token",
            "--name",
            "overview",
            "--device",
            "0",
        ];
        for (options, expected) in [
            (vec![], (15, 15)),
            (vec!["--camera-capture-fps", "30"], (30, 15)),
            (vec!["--camera-stream-fps", "8"], (15, 8)),
            (
                vec!["--camera-capture-fps", "30", "--camera-stream-fps", "8"],
                (30, 8),
            ),
        ] {
            let publishing =
                Arguments::try_parse_from(common.into_iter().chain(options))?.publishing;
            assert_eq!(
                (
                    publishing.capture.mode().frames_per_second,
                    publishing.stream_frame_rate(),
                ),
                expected,
            );
        }
        Ok(())
    }

    #[test]
    fn accepts_one_or_multiple_room_tokens() -> Result<(), clap::Error> {
        for (tokens, expected) in [
            (vec!["--token", "first-room"], vec!["first-room"]),
            (
                vec!["--token", "first-room", "--token", "second-room"],
                vec!["first-room", "second-room"],
            ),
            (
                vec!["--token", "first-room,second-room"],
                vec!["first-room", "second-room"],
            ),
        ] {
            let common = [
                "publisher",
                "--url",
                "wss://example.test",
                "--name",
                "overview",
                "--device",
                "0",
            ];
            let arguments = Arguments::try_parse_from(common.into_iter().chain(tokens))?;
            assert_eq!(arguments.tokens, expected);
        }
        Ok(())
    }
}
