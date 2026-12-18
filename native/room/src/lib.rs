//! Participant management for trusted backends using an existing `LiveKit` room client.

use std::collections::BTreeSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use livekit_api::services::{
    ServerError, ServerErrorCode, ServiceError,
    room::{RemoveParticipantOptions, RoomClient},
};

#[derive(Debug, thiserror::Error)]
pub enum ParticipantError {
    #[error("LiveKit participant request exceeded 5 seconds")]
    Timeout,
    #[error("LiveKit room service: {0}")]
    Service(#[from] ServiceError),
}

/// A missing room or participant is normal when a camera disconnects.
async fn request_if_present<T>(
    request: impl Future<Output = Result<T, ServiceError>>,
) -> Result<Option<T>, ParticipantError> {
    match tokio::time::timeout(Duration::from_secs(5), request)
        .await
        .map_err(|_| ParticipantError::Timeout)?
    {
        Ok(value) => Ok(Some(value)),
        Err(ServiceError::Twirp(ServerError::Twirp(error)))
            if error.code == ServerErrorCode::NOT_FOUND =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

/// Return an empty set if the room no longer exists.
pub async fn participant_identities(
    client: &RoomClient,
    room: &str,
) -> Result<BTreeSet<String>, ParticipantError> {
    Ok(request_if_present(client.list_participants(room))
        .await?
        .unwrap_or_default()
        .into_iter()
        .map(|participant| participant.identity)
        .collect())
}

pub async fn participant_connected(
    client: &RoomClient,
    room: &str,
    identity: &str,
) -> Result<bool, ParticipantError> {
    Ok(request_if_present(client.get_participant(room, identity))
        .await?
        .is_some())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Removal {
    Revoked,
    NotConnected,
}

// LiveKit reports joins in milliseconds but expects the token cutoff in Unix seconds.
struct Cutoff(Duration);

impl Cutoff {
    fn new(time: SystemTime) -> Self {
        Self(time.duration_since(UNIX_EPOCH).unwrap_or_default())
    }

    fn includes_join(&self, joined_at_ms: i64) -> bool {
        joined_at_ms < i64::try_from(self.0.as_millis()).unwrap_or(i64::MAX)
    }

    fn options(&self) -> RemoveParticipantOptions {
        RemoveParticipantOptions {
            revoke_token_ts: i64::try_from(self.0.as_secs()).unwrap_or(i64::MAX),
        }
    }
}

/// Remove a unique identity, including tokens minted in the current second.
/// Do not reuse this identity for replacement connections.
pub async fn revoke_unique_participant(
    client: &RoomClient,
    room: &str,
    identity: &str,
) -> Result<Removal, ParticipantError> {
    remove(
        client,
        room,
        identity,
        Cutoff::new(SystemTime::now() + Duration::from_secs(1)),
    )
    .await
}

/// Skip participants observed joining at or after the cutoff. Lookup and removal
/// are separate requests. Use unique identities if a replacement can race removal.
pub async fn revoke_before(
    client: &RoomClient,
    room: &str,
    identity: &str,
    changed_at: SystemTime,
) -> Result<Removal, ParticipantError> {
    let cutoff = Cutoff::new(changed_at);
    let current = request_if_present(client.get_participant(room, identity)).await?;
    if current.is_some_and(|participant| cutoff.includes_join(participant.joined_at_ms)) {
        remove(client, room, identity, cutoff).await
    } else {
        Ok(Removal::NotConnected)
    }
}

async fn remove(
    client: &RoomClient,
    room: &str,
    identity: &str,
    cutoff: Cutoff,
) -> Result<Removal, ParticipantError> {
    let removed = request_if_present(client.remove_participant_with_options(
        room,
        identity,
        cutoff.options(),
    ))
    .await?;
    Ok(match removed {
        Some(()) => Removal::Revoked,
        None => Removal::NotConnected,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_second_replacement_survives_but_earlier_join_is_eligible() {
        let cutoff = Cutoff::new(UNIX_EPOCH + Duration::from_millis(1_800_000_000_456));
        assert!(cutoff.includes_join(1_800_000_000_455));
        assert!(!cutoff.includes_join(1_800_000_000_456));
        assert!(!cutoff.includes_join(1_800_000_000_457));
        assert_eq!(cutoff.options().revoke_token_ts, 1_800_000_000);
    }
}
