# Browser camera invites

`livekit-camera-invite` builds a browser camera page link and a QR code from an
already-issued LiveKit token. It does not issue tokens or choose permissions.

```rust
let invite = livekit_camera_invite::camera_invite(
    "https://hebbian-robotics.github.io/livekit-cameras/",
    "wss://your-livekit-server.example",
    "your-publish-token",
)?;
# Ok::<(), livekit_camera_invite::InviteError>(())
```

`invite.url` preserves the page query and replaces the fragment with the
[browser invite parameters](../../docs/browser-integration.md#invite-url).
`invite.qr_code_image` is an SVG data URL for that link. Both fields contain
the bearer token. Keep them private and avoid logging them.
