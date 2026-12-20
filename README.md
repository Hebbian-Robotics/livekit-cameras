# LiveKit Cameras: browser streaming and Rust camera tools

[![CI](https://github.com/Hebbian-Robotics/livekit-cameras/actions/workflows/deploy.yml/badge.svg)](https://github.com/Hebbian-Robotics/livekit-cameras/actions/workflows/deploy.yml)

Stream phone, tablet, laptop and USB camera video into a LiveKit room. This
open-source project includes a browser publisher, a room viewer and Rust camera
libraries. Maintained by Hebbian Robotics for robotics and other shared-video
applications. This is an independent project, not an official LiveKit product.

## Choose a tool

| Task                                    | Start here                                          |
| --------------------------------------- | --------------------------------------------------- |
| Publish a browser camera                | [Browser camera](#browser-camera)                   |
| Watch published camera feeds            | [Room viewer](#room-viewer)                         |
| Publish a native USB camera             | [Native camera publisher](#native-camera-publisher) |
| Read the latest image                   | [Rust frame API](native/frames/README.md)           |
| Record timestamped H.264 video          | [Rust recorder](native/recorder/README.md)          |
| Build browser invite links and QR codes | [Rust invite API](native/invite/README.md)          |
| Manage room participants                | [Rust room API](native/room/README.md)              |

## Browser camera

**[Open the camera page](https://hebbian-robotics.github.io/livekit-cameras/)**

Before connecting, obtain a LiveKit server URL and a room-scoped participant token.
See LiveKit's [tokens and grants](https://docs.livekit.io/frontends/reference/tokens-grants/)
for token creation and permissions.

1. In **Setup**, enter the server URL and a camera-publishing token, then save
   the connection. This opens **Stream**, just like a publishing invite link or QR code.
2. In **Stream**, select **Start streaming** and allow camera access.
3. Keep the page open and the device unlocked while streaming.

The publisher sends video only, targeting 720p at 15 fps without simulcast.
Automatic orientation publishes directly from the camera, so streaming can
continue in a background tab when the browser allows it. Use **Rotate camera**
to switch between Automatic and fixed angles while streaming. Keep the page
visible when using a fixed angle. Camera selection and zoom depend on the
device. Camera capture requires a secure origin; see MDN's
[getUserMedia security requirements](https://developer.mozilla.org/en-US/docs/Web/API/MediaDevices/getUserMedia#privacy_and_security).

### Create an invite

Install Node.js 26 and pnpm, then run `pnpm install --frozen-lockfile`.
On a trusted computer or backend, set:

```sh
export LIVEKIT_URL='wss://your-project.livekit.cloud'
export LIVEKIT_API_KEY='your-api-key'
export LIVEKIT_API_SECRET='your-api-secret'
export LIVEKIT_ROOM='your-room'
export CAMERA_IDENTITY='phone-table'
pnpm invite
```

The [example](examples/create-invite.ts) prints a one-hour publishing link and
writes `invite.svg`. API secrets remain on the issuing computer. Use a unique
participant identity for each camera.

Treat invite links and QR codes as secrets. Anyone holding one can use its room
token. Only use a hosted page you trust, or host your own copy. See the
[browser integration reference](docs/browser-integration.md) for the URL contract
and token handling.

## Room viewer

Save a viewer-only token in **Setup** to open **Room viewer**, then select
**Join room**. If the token also allows camera publishing, **Stream** opens
first and you can switch to **Room viewer**. A viewer invite opens **Room viewer** directly. The viewer watches
existing tracks, including cameras that join later, without opening a camera or
playing audio.

A token with publishing and subscription grants works on both pages. To use
both connections at once, enter a **Separate viewer token** for a different
participant identity in the same room. Switching pages keeps active room
connections running.

With the same server credentials and room configured above, run:

```sh
pnpm viewer-invite
```

This creates a one-hour subscribe-only link. `VIEWER_IDENTITY` is optional; the
example otherwise generates one. Keep the link private. The viewer is a LiveKit
participant and consumes room resources. See LiveKit's
[track subscription documentation](https://docs.livekit.io/transport/media/subscribe/)
for the underlying model.

## Native camera publisher

The Rust publisher accepts a pre-issued camera-publishing token. Linux ARM64
release builds are attached to the [GitHub releases](https://github.com/Hebbian-Robotics/livekit-cameras/releases).
For a non-release test, run the Linux ARM64 publisher workflow manually and
download its artifact.

For a standalone Linux ARM64 release binary, run `livekit-camera-publisher update --check`
to check immediately or `livekit-camera-publisher update` to install the latest
public release. Updates verify the archive's SHA-256 digest before replacing the
executable. Interactive runs check at most once per day after a successful lookup.
Set `HEBBIAN_NO_UPDATE_CHECK=1` to disable automatic checks. Update a RUA-managed
publisher through the RUA deployment that installed it.

To build and run from source:

```sh
export LIVEKIT_URL='wss://your-project.livekit.cloud'
export LIVEKIT_TOKEN='<camera-publishing-token>'
cargo run --release -p livekit-camera-publisher -- --name front --device /dev/video0
cargo run -p cameras -- list
```

To share one camera across rooms on the same LiveKit server, set
`LIVEKIT_TOKEN` to a comma-separated list of publishing tokens, one per room.
The publisher opens the camera once and publishes the same named feed to each
room. Each room still uses its own encoding and upload. If one room fails, the
remaining feeds keep running.

Set `--camera-max-bitrate 350000` to cap encoded video at 350 kbps per camera.
The default ceiling is 1.5 Mbps. Network overhead is additional.

The publisher logs the camera's negotiated mode and publishes the newest
frame at up to 15 fps by default, without simulcast. Set
`--camera-width 640 --camera-height 360 --camera-capture-fps 30 --camera-stream-fps 8`
to request a 640×360 camera mode at 30 fps and publish at up to 8 fps. The
driver selects from the modes the camera supports. The streaming limit caps
decoding and publishing, while the capture worker keeps draining the native
camera at its negotiated rate. Both settings default to 15 fps and can be set
independently. Use `LIVEKIT_CAMERA_CAPTURE_FPS` for the capture preference and
`LIVEKIT_CAMERA_STREAM_FPS` for the streaming limit.
Persistent device identifiers reconnect. Numeric indices stop on failure to
avoid selecting a different camera. Capture runs in a subprocess so blocked
reads can be stopped.
See [native publisher integration](native/publisher/README.md) before embedding it.

Use `--camera-rotation 90` or `--camera-rotation 270` for a sideways mount,
or `--camera-rotation 180` for an upside-down camera. Quarter turns swap the
published width and height. The default is `0`.
For live adjustment, pass `--camera-rotation-file PATH` and atomically
replace that file with one angle in degrees. A missing or invalid file
preserves the last valid angle. A quarter turn that changes the frame size
replaces the video track without closing the capture device or leaving the room.

For the upstream SDK and examples, see
[LiveKit's Rust SDK](https://github.com/livekit/rust-sdks/tree/main/examples/local_video).
Build prerequisites and platform checks are in [Contributing](CONTRIBUTING.md#native-rust).

## Develop and host

```sh
pnpm install --frozen-lockfile
pnpm dev
pnpm build
```

Deploy `dist/` to a static HTTPS host. GitHub Actions validates changes and deploys
`main` to GitHub Pages; forks must select **GitHub Actions** as the Pages source.
Deployment needs no LiveKit credentials. For another public URL, update the
canonical and social-preview URLs in `index.html`. The preview image source is
`public/social-preview.svg`; its PNG copy is used for sharing.

See [Contributing](CONTRIBUTING.md) for validation and documentation style.

## Related tools and license

[MCAP Tools](https://github.com/Hebbian-Robotics/mcap-tools) writes MCAP recordings
and exports camera topics to MP4 from Rust/Python applications.

[MIT license](LICENSE). See [security reporting](SECURITY.md) and the hosted
[third-party notices](https://hebbian-robotics.github.io/livekit-cameras/third-party-licenses.txt).
Native dependencies and system libraries retain their own licenses.
