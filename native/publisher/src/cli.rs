//! Command-line entry point for the native camera publisher.

use std::ffi::OsString;

use crate::{config::CameraConfiguration, error::PublisherError, publisher};
use clap::Parser;
#[cfg(feature = "self-update")]
use clap::{CommandFactory, FromArgMatches, Subcommand};
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(version, about = "Publish a local camera to one or more LiveKit rooms")]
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
    #[cfg(feature = "self-update")]
    let arguments = {
        let arguments: Vec<_> = arguments.into_iter().collect();
        let mut cli = Arguments::command();
        if arguments
            .get(1)
            .is_some_and(|argument| argument == "update")
        {
            cli = cli.mut_args(|argument| argument.env(clap::builder::Resettable::Reset));
        }
        let mut matches = crate::update::Command::augment_subcommands(cli)
            .subcommand_negates_reqs(true)
            .args_conflicts_with_subcommands(true)
            .get_matches_from(arguments);
        if matches.subcommand().is_some() {
            let command = crate::update::Command::from_arg_matches(&matches)
                .unwrap_or_else(|error| error.exit());
            let crate::update::Command::Update { check } = command;
            return crate::update::run(check);
        }
        Arguments::from_arg_matches_mut(&mut matches).unwrap_or_else(|error| error.exit())
    };
    #[cfg(not(feature = "self-update"))]
    let arguments = Arguments::parse_from(arguments);
    let mut camera = CameraConfiguration::new(arguments.name, arguments.device)?;
    camera.publishing = arguments.publishing;
    #[cfg(feature = "self-update")]
    crate::update::notify();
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
