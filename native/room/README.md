# Manage camera room participants

Use `livekit-camera-room` on a trusted backend with a configured
`livekit_api::services::room::RoomClient` and a Tokio runtime with time enabled.
The caller owns credentials, access policy and retries. Each request times out
after five seconds.

Use `participant_identities` for a room snapshot or `participant_connected` for
one identity. Missing rooms produce an empty snapshot. Other service failures
propagate so callers can distinguish outages from disconnects.

Use `revoke_unique_participant` for single-use identities. It includes tokens
issued during the current second. For reused identities, `revoke_before`
skips a participant observed joining at or after the cutoff. Join times have
millisecond precision. Token revocation uses whole Unix seconds. Lookup and
removal are separate requests, so a replacement can race removal.
`Removal::NotConnected` also covers skipped replacements and does not confirm
token revocation.
