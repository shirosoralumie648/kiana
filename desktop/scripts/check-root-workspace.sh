#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
# This gate checks the workspace exclusion, manifest, lockfile, and Cargo package graph.
python3 scripts/check_desktop_isolation.py --check-metadata
