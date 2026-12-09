#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
PROFILE="${1:-release}"
TARGET_TRIPLE="${2:-$(rustc -vV | awk '/^host: / { print $2 }')}"

if [[ -z "${TARGET_TRIPLE}" ]]; then
  echo "error: unable to determine Rust target triple" >&2
  exit 1
fi

case "${PROFILE}" in
  debug|release) ;;
  *)
    echo "usage: $0 [debug|release] [target-triple]" >&2
    exit 2
    ;;
esac

CARGO_ARGS=(build --locked --target "${TARGET_TRIPLE}" -p kiana-host)
if [[ "${PROFILE}" == "release" ]]; then
  CARGO_ARGS+=(--release)
fi

(cd "${ROOT_DIR}" && cargo "${CARGO_ARGS[@]}")

TARGET_DIR="$(
  cd "${ROOT_DIR}" && cargo metadata --format-version 1 --no-deps --offline |
    python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])'
)"
EXT=""
if [[ "${TARGET_TRIPLE}" == *windows* ]]; then
  EXT=".exe"
fi

SRC_BIN="${TARGET_DIR}/${TARGET_TRIPLE}/${PROFILE}/kiana-host${EXT}"
if [[ ! -f "${SRC_BIN}" ]]; then
  echo "error: built kiana-host not found at ${SRC_BIN}" >&2
  exit 1
fi

DEST_DIR="${ROOT_DIR}/desktop/src-tauri/binaries"
mkdir -p "${DEST_DIR}"
DEST_BIN="${DEST_DIR}/kiana-host-${TARGET_TRIPLE}${EXT}"
cp "${SRC_BIN}" "${DEST_BIN}"
chmod 0755 "${DEST_BIN}"

echo "staged sidecar: ${DEST_BIN}"
