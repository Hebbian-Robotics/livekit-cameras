#!/usr/bin/env bash
set -euo pipefail

# Keep this pair in sync with webrtc-sys-build's WEBRTC_TAG.
sdk_build_version=0.3.22
webrtc_tag=webrtc-a6e4448

repository_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
locked_version=$(awk '
  $0 == "name = \"webrtc-sys-build\"" {
    getline
    gsub(/"/, "", $3)
    print $3
  }
' "$repository_root/Cargo.lock")
if [[ "$locked_version" != "$sdk_build_version" || "$(uname -s)" != Linux || ${LK_DEBUG_WEBRTC:-} == true ]]; then
  exit 0
fi

case "$(uname -m)" in
x86_64)
  platform=linux-x64-release
  archive_digest=f132b5744dc5b3d0a4a5cf5e06b8331a0a71fc955e73901cacb9f0ca027031fa
  ;;
aarch64)
  platform=linux-arm64-release
  archive_digest=a64d2f14e125e51ceb7a855527401df0d3fce21772c67e2aef95afff0caebdf3
  ;;
*) exit 0 ;;
esac

cache_root=${1:-${XDG_CACHE_HOME:-$HOME/.cache}/livekit-cameras/webrtc}
mkdir -p -- "$cache_root"
cache_root=$(cd -- "$cache_root" && pwd)
artifact_directory="$cache_root/$webrtc_tag-$platform"
exec {lock_fd}>"$artifact_directory.lock"
flock "$lock_fd"

# Publish only the verified, fully extracted directory. The SDK can use it
# across Cargo target directories and profiles through LK_CUSTOM_WEBRTC.
if [[ ! -d "$artifact_directory" ]]; then
  staging_directory=$(mktemp -d "$cache_root/.download.XXXXXXXX")
  trap 'rm -rf -- "$staging_directory"' EXIT
  archive="$staging_directory/webrtc.zip"
  curl --fail --silent --show-error --location --retry 3 --output "$archive" \
    "https://github.com/livekit/rust-sdks/releases/download/$webrtc_tag/webrtc-$platform.zip"
  printf '%s  %s\n' "$archive_digest" "$archive" | sha256sum --check --status
  unzip -q "$archive" -d "$staging_directory"
  chmod -R u+rX "$staging_directory/$platform"
  test -s "$staging_directory/$platform/lib/libwebrtc.a"
  test -s "$staging_directory/$platform/webrtc.ninja"
  test -s "$staging_directory/$platform/desktop_capture.ninja"
  mv -T -- "$staging_directory/$platform" "$artifact_directory"
fi

printf '%s\n' "$artifact_directory"
