# Contributing

Describe the problem and the affected device, browser or platform. Follow the
[code of conduct](CODE_OF_CONDUCT.md). Keep tokens, private invite links and
other people's video out of issues, pull requests and commits.

## Browser TypeScript

Install Node.js 26 and pnpm, then run:

```sh
pnpm install --frozen-lockfile
pnpm format
pnpm check
pnpm test
pnpm build
```

`check` runs Biome, Oxc's `tsrs` type checker and Knip. `check:all` also runs native Rust checks and
requires the native prerequisites below. The lockfile retains the configured
three-day minimum release age; update dependencies with `pnpm update --latest`
and review the manifest and lockfile together.

The camera UI uses shadcn/ui with Base UI and Tailwind CSS. Components live in
`src/components/ui` and theme tokens live in `src/theme.css`. Use
`pnpm exec shadcn add <component> --dry-run` to review generated changes before applying them.

## Native Rust

Install Rust 1.98+. Linux builds need GLib/libclang headers and clang 21 or newer:

```sh
sudo apt-get install libglib2.0-dev libclang-21-dev clang-21 cmake nasm
```

If your distribution does not provide clang 21, use LLVM's
[official package repository](https://apt.llvm.org/). Recording tests also need
the `ffmpeg` command with `libx264` available.

```sh
cargo install cargo-machete --version 0.10.1 --locked
cargo install cargo-deny --version 0.22.3 --locked
cargo machete --with-metadata --skip-target-dir
cargo deny --manifest-path native/cameras/Cargo.toml --config native/cameras/deny.toml --all-features --exclude-dev --locked check bans
cargo deny --manifest-path native/camera-media/Cargo.toml --config native/camera-media/deny.toml --all-features --exclude-dev --locked check bans
cargo deny --manifest-path native/frames/Cargo.toml --config native/frames/deny.toml --all-features --exclude-dev --locked check bans
cargo deny --manifest-path native/camera-recording/Cargo.toml --config native/camera-recording/deny.toml --all-features --exclude-dev --locked check bans
cargo deny --manifest-path native/recorder/Cargo.toml --config native/recorder/deny.toml --all-features --exclude-dev --locked check bans
cargo deny --manifest-path native/invite/Cargo.toml --config native/invite/deny.toml --all-features --exclude-dev --locked check bans
cargo deny --manifest-path native/room/Cargo.toml --config native/room/deny.toml --all-features --exclude-dev --locked check bans
cargo fmt
CXX=clang++-21 cargo clippy --workspace --all-targets --all-features -- -D warnings
CXX=clang++-21 cargo test --workspace
```

`CXX` applies to Linux; use the platform compiler elsewhere. On Windows, set
`RUSTFLAGS=-C target-feature=+crt-static` to match LiveKit's WebRTC library.
CI builds and runs non-hardware tests on Linux, macOS and Windows. Report which
real devices and rooms you tested; CI does not validate hardware encoders or
physical cameras.

On Linux, keep the pinned WebRTC archive outside Cargo's target directory to
reuse it across clean builds and build profiles. The helper uses curl and unzip,
verifies the upstream SHA-256 digest, and prints the extracted library path.
Linux CI caches this directory separately from the Rust build cache.

```sh
artifact_directory=$(bash scripts/prepare-webrtc.sh)
if [ -n "$artifact_directory" ]; then
  export LK_CUSTOM_WEBRTC="$artifact_directory"
fi
CXX=clang++-21 cargo test --locked --workspace
```

If the locked SDK version or host is outside the helper's supported set, Cargo
uses the SDK's regular download path. For an SDK upgrade, verify the release tag
in the new `webrtc-sys-build` source and update the helper's version and digests.

Run `cargo upgrade --dry-run --incompatible --pinned` to review newer releases.
Review the resolved signaling version when updating the LiveKit SDK, and verify
capture backend changes on the OS matrix. Keep linker and sccache choices machine-local
so contributors and portable builds can use their platform defaults.

## CI scope and caching

Native source, Cargo configuration, lockfiles and workflow changes run the Rust
matrix on all three operating systems. Pull requests scope the native checks to
what changed. Capture changes check the capture protocol, cameras and the
publisher. Changes in `native/camera-media` check every dependent crate. Changes
in `native/camera-recording` check both the encoder and its LiveKit recorder
adapter. Changes in `native/camera-frame-store` check both the store and the
LiveKit frames adapter. Recorder adapter, frames and invite changes check their
own crate.
Shared Cargo configuration and workflow changes check the full workspace.
Main-branch pushes and manual runs always run the full native matrix. Browser
inputs run lint, tests and a build that includes typechecking. Documentation-only pull requests run link checks
and Biome without compiling Rust or building the browser app. Every main-branch
push runs browser validation and prepares a Pages deployment, including pushes
that only change documentation or native code. This ensures a newer push replaces
any older browser deployment it supersedes. Manual workflow runs always run every
check.

Jog runs trusted Linux x64 checks. GitHub hosts fork checks, ARM builds,
macOS, Windows, Pages deployment and release uploads.
Pushes and pull requests use Intel macOS.
Manual runs can use Apple Silicon. Dev and test builds omit debug symbols
to reduce the build cache size.

Rust dependency artifacts are cached by platform, compiler/toolchain settings,
Cargo manifests and lockfile. The native matrix installs the exact Rust version
specified in the workflow in its own Rustup directory. Compiler variables are set
before restoring the cache, including Windows' static runtime flag. A separate
Linux job checks formatting and dependency rules with prebuilt tools. The browser
job caches pnpm's store. Ubuntu caches the package archives in its current APT
install plan and reuses matching archives when the plan changes.

The native matrix installs FFmpeg when the test scope includes
`camera-recording`. Windows uses the static executable from a checksum-verified
imageio-ffmpeg wheel. macOS uses the same approach when the runner
doesn't have a compatible FFmpeg executable. When the test
scope includes both cameras and camera-media, Cargo enables both media encoder features
and runs those tests in the same invocation. Other scopes run the encoder suite
separately. Main-branch jobs save the native caches, and pull requests can restore them.
A cold run still compiles dependencies, and cached runs still execute tests and
build the native executables. Superseded pull-request runs are cancelled. Main
runs finish independently so a later documentation-only push cannot cancel an
outstanding Rust check. Pages deployment verifies the latest main revision.

## Code and documentation

Use descriptive names, explicit types and exhaustive variants where practical.
Keep this repository generic and independent of its consumers: camera naming,
freshness policy and credentials belong to the consuming application.

Test observable outcomes through the same entry points the application uses;
avoid tests that only repeat third-party behavior. Check decoded pixels and
recorder events against independent expectations, and build artifacts and
formats through the same construction production uses instead of duplicating
format strings or payloads in the test. When testing a rejected or late event,
show that the valid path still succeeds.

Follow the [Google developer documentation style guide](https://developers.google.com/style/highlights).
Keep setup instructions task-focused, use sentence-case headings and descriptive
links, and link to official upstream references for general SDK behavior. Keep
this project's defaults, contracts and limitations documented here.

Check local links with `lychee --offline --include-fragments=anchor-only README.md
CONTRIBUTING.md docs/*.md native/*/README.md`; use `lychee` without `--offline`
when validating external references. It checks links, not spelling.

Squash fixup commits before merging when useful. Preserve published revisions
that consumers pin. Contributions use the [MIT license](LICENSE).
