#!/usr/bin/env bash
set -euo pipefail

for policy in native/*/deny.toml; do
  cargo deny --manifest-path "${policy%/*}/Cargo.toml" --config "$policy" \
    --all-features --exclude-dev --locked check bans
done
