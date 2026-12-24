//! Standalone updates for the Linux ARM64 camera publisher.

use std::fs::{self, OpenOptions};
use std::io::{self, IsTerminal};
use std::time::Duration;

use self_update::backends::github::{Update, UpdateBuilder};
use self_update::check_interval::UpdateCheckGuard;
use self_update::{Release, ReleaseAsset, version::bump_is_greater};

use crate::error::PublisherError;

const NAME: &str = env!("CARGO_PKG_NAME");
const INSTALLED_VERSION: &str = env!("CARGO_PKG_VERSION");
const ARCHIVE: &str = "livekit-camera-publisher-linux-arm64.tar.gz";
const CHECKSUM_ASSET: &str = "livekit-camera-publisher-linux-arm64.tar.gz.sha256";

#[derive(clap::Subcommand)]
pub(super) enum Command {
    /// Update a standalone install to the latest public release.
    Update {
        /// Check for a public release without installing it.
        #[arg(long)]
        check: bool,
    },
}

enum Availability {
    Current(String),
    Available {
        version: String,
        archive: ReleaseAsset,
    },
}

fn standalone_release() -> bool {
    cfg!(all(target_os = "linux", target_arch = "aarch64"))
        && option_env!("HEBBIAN_PUBLIC_CLI_RELEASE") == Some("1")
}

pub(super) fn run(check_only: bool) -> Result<(), PublisherError> {
    if !standalone_release() {
        return Err(PublisherError::Update(
            "Use the original installation method to update this publisher.".to_owned(),
        ));
    }
    let mut updater = release_updater(Duration::from_secs(90));
    match check_release(&updater)? {
        Availability::Current(latest) => {
            println!("{NAME} {INSTALLED_VERSION} is up to date (latest published: {latest}).");
        }
        Availability::Available { version, .. } if check_only => {
            println!("{}", available_message(&version));
        }
        Availability::Available { version, archive } => {
            println!("Updating {NAME} from {INSTALLED_VERSION} to {version}.");
            let status = updater
                .release_tag(format!("v{version}"))
                .asset_matcher(move |assets| {
                    assets
                        .iter()
                        .find(|asset| {
                            asset.name() == archive.name() && asset.digest() == archive.digest()
                        })
                        .cloned()
                })
                .verify_release_digest(true)
                .check_install_path_writable(true)
                .no_confirm(true)
                .build()
                .and_then(|updater| updater.update())
                .map_err(update_error)?;
            println!("Updated {NAME} to {}.", status.version());
        }
    }
    Ok(())
}

pub(super) fn notify() {
    if !standalone_release()
        || !io::stdout().is_terminal()
        || !io::stderr().is_terminal()
        || std::env::var_os("HEBBIAN_NO_UPDATE_CHECK").is_some()
    {
        return;
    }
    let Some(directories) = directories_next::BaseDirs::new() else {
        return;
    };
    let cache = directories.cache_dir().join(NAME);
    if fs::create_dir_all(&cache).is_err() {
        return;
    }
    let Ok(lock) = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(cache.join("update-check.lock"))
    else {
        return;
    };
    if lock.try_lock().is_err() {
        return;
    }
    let guard = UpdateCheckGuard::new(cache.join("last-update-check"), Duration::from_hours(24));
    let retry = UpdateCheckGuard::new(cache.join("last-update-attempt"), Duration::from_mins(5));
    if !guard.should_check().unwrap_or_default()
        || !retry.should_check().unwrap_or_default()
        || retry.record_check().is_err()
    {
        return;
    }
    if let Ok(availability) = check_release(&release_updater(Duration::from_millis(750))) {
        let _ = guard.record_check();
        if let Availability::Available { version, .. } = availability {
            eprintln!("{}", available_message(&version));
        }
    }
}

fn release_updater(timeout: Duration) -> UpdateBuilder {
    let mut updater = Update::configure();
    updater
        .repo_owner("Hebbian-Robotics")
        .repo_name("livekit-cameras")
        .bin_name(NAME)
        .current_version(INSTALLED_VERSION)
        .timeout(timeout)
        .show_output(false);
    updater
}

fn check_release(updater: &UpdateBuilder) -> Result<Availability, PublisherError> {
    let releases = updater
        .build()
        .and_then(|updater| updater.get_latest_release())
        .map_err(update_error)?;
    let release = releases
        .latest()
        .ok_or_else(|| PublisherError::Update("No public release is available.".to_owned()))?;
    release_availability(release, INSTALLED_VERSION)
}

fn release_availability(
    release: &Release,
    installed: &str,
) -> Result<Availability, PublisherError> {
    let version = release.version();
    if !bump_is_greater(installed, version).map_err(update_error)? {
        return Ok(Availability::Current(version.to_owned()));
    }
    let archive = release
        .assets()
        .iter()
        .find(|asset| asset.name() == ARCHIVE && asset.digest().is_some_and(valid_sha256));
    let has_checksum = release
        .assets()
        .iter()
        .any(|asset| asset.name() == CHECKSUM_ASSET && asset.digest().is_some_and(valid_sha256));
    match archive {
        Some(archive) if has_checksum => Ok(Availability::Available {
            version: version.to_owned(),
            archive: archive.clone(),
        }),
        _ => Err(PublisherError::Update(format!(
            "Release v{version} is missing the verified Linux ARM64 archive or checksum. Check again later."
        ))),
    }
}

fn valid_sha256(digest: &str) -> bool {
    digest
        .strip_prefix("sha256:")
        .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|digit| digit.is_ascii_hexdigit()))
}

fn available_message(version: &str) -> String {
    format!(
        "{NAME} {version} is available (installed: {INSTALLED_VERSION}). Run {NAME} update to install it."
    )
}

fn update_error(error: self_update::errors::Error) -> PublisherError {
    PublisherError::Update(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_release_requires_both_verified_platform_assets() -> Result<(), PublisherError> {
        let digest = format!("sha256:{}", "a".repeat(64));
        let asset = |name: &str, digest: &str| {
            ReleaseAsset::new(name, format!("https://example.invalid/{name}")).with_digest(digest)
        };
        let release = |assets: Vec<ReleaseAsset>| {
            let mut builder = Release::builder();
            builder.version("1.2.3");
            for asset in assets {
                builder.asset(asset);
            }
            builder.build().map_err(update_error)
        };

        // Each digested asset must verify: a bad or missing digest blocks the update.
        for assets in [
            vec![asset(ARCHIVE, &digest)],
            vec![asset(CHECKSUM_ASSET, &digest)],
            vec![asset(ARCHIVE, "sha256:bad"), asset(CHECKSUM_ASSET, &digest)],
            vec![asset(ARCHIVE, &digest), asset(CHECKSUM_ASSET, "sha256:bad")],
        ] {
            assert!(
                release_availability(&release(assets)?, "1.2.2").is_err(),
                "release missing a verified asset must not be installable"
            );
        }

        let verified = release(vec![
            asset(ARCHIVE, &digest),
            asset(CHECKSUM_ASSET, &digest),
        ])?;
        assert!(matches!(
            release_availability(&verified, "1.2.2")?,
            Availability::Available { version, .. } if version == "1.2.3"
        ));
        assert!(matches!(
            release_availability(&verified, "1.2.4")?,
            Availability::Current(version) if version == "1.2.3"
        ));
        Ok(())
    }
}
