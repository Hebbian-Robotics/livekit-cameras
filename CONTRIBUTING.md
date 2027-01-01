# Contributing

Describe the problem and the affected device, browser or platform. Follow the
[code of conduct](CODE_OF_CONDUCT.md). Keep tokens, private invite links and
other people's video out of issues, pull requests and commits.

## Browser TypeScript

Install [Node.js](.nvmrc) and [pnpm](package.json), then run:

```sh
pnpm install --frozen-lockfile
pnpm format
pnpm check
pnpm test
pnpm build
```

`pnpm check:all` also runs the [native checks](#native-rust).
Review `pnpm update --latest` changes against the [release age policy](pnpm-workspace.yaml).

The camera UI uses shadcn/ui with Base UI and Tailwind CSS. Components live in
`src/components/ui` and theme tokens live in `src/theme.css`. Use
`pnpm exec shadcn add <component> --dry-run` to review generated changes before applying them.

## Native Rust

Rustup uses the [workspace toolchain](rust-toolchain.toml).
Linux builds need GLib/libclang headers and clang 21 or newer:

```sh
sudo apt-get install libglib2.0-dev libclang-21-dev clang-21 cmake nasm
```

If your distribution does not provide clang 21, use LLVM's
[official package repository](https://apt.llvm.org/). Recording tests also need
the `ffmpeg` command with `libx264` available.

```sh
cargo install --locked cargo-machete cargo-deny
bash native/check-architecture.sh
cargo machete --with-metadata --skip-target-dir
cargo fmt
CXX=clang++-21 cargo clippy --workspace --all-targets --all-features -- -D warnings
CXX=clang++-21 cargo test --workspace
```

Set `CXX` on Linux. On Windows, use Git Bash for scripts and set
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
CXX=clang++-21 cargo test --locked --workspace --features livekit-camera-publisher/self-update
```

If the locked SDK version or host is outside the helper's supported set, Cargo
uses the SDK's regular download path. For an SDK upgrade, verify the release tag
in the new `webrtc-sys-build` source and update the helper's version and digests.

Run `cargo upgrade --dry-run --incompatible --pinned` to review newer releases.
Review the resolved signaling version when updating the LiveKit SDK, and verify
capture backend changes on the OS matrix. Keep linker and sccache choices machine-local
so contributors and portable builds can use their platform defaults.

## CI checks

The [validation workflow](.github/workflows/deploy.yml) selects checks by changed
paths, configures platform caches and publishes Pages. Use a manual run for
the full matrix or Apple Silicon.

## Code and documentation

Use descriptive names, explicit types and exhaustive variants where practical.
Keep this repository generic and independent of its consumers: camera naming,
freshness policy and credentials belong to the consuming application.

Test observable outcomes through the same entry points the application uses;
avoid tests that only repeat third-party behavior. When a type rules out a
state, remove fixtures that manufacture it. Check decoded pixels and
recorder events against independent expectations, and build artifacts and
formats through the same construction production uses instead of duplicating
format strings or payloads in the test. When testing a rejected or late event,
show that the valid path still succeeds.

Follow the [Google developer documentation style guide](https://developers.google.com/style/highlights).
Keep setup instructions task-focused, use sentence-case headings and descriptive
links, and link to official upstream references for general SDK behavior. Keep
this project's defaults, contracts and limitations documented here.

Check local links with `lychee --offline --include-fragments=anchor-only README.md
CONTRIBUTING.md docs/*.md native/*/README.md formal/*/README.md`; use `lychee` without `--offline`
when validating external references. It checks links, not spelling.

Squash fixup commits before merging when useful. Preserve published revisions
that consumers pin. Contributions use the [MIT license](LICENSE).
