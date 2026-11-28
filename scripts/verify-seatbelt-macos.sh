#!/usr/bin/env bash
set -euo pipefail

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "skipped: not macOS"
    exit 0
fi

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
cargo nextest run -p kiana-sandbox --test seatbelt_live
cargo nextest run -p kiana-sandbox -p kiana-config
