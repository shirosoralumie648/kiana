#!/usr/bin/env bash
# Run the gate contract checker and keep a local, hashable log.
# CI and merge flows must call this script; a green local run is not a Gate PASS.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p target/gate-check
stamp="$(date -u +%Y%m%dT%H%M%SZ)"
commit="$(git rev-parse --short HEAD)"
log="target/gate-check/${stamp}-${commit}.log"
python3 scripts/check_gate_records.py 2>&1 | tee "$log"
sha="$(sha256sum "$log" | awk '{print $1}')"
echo "gate-check log: $log (sha256 $sha)"
