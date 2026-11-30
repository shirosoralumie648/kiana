#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

status=0
node desktop/scripts/gen-types.mjs --check || status=1
bash desktop/scripts/check-root-workspace.sh || status=1
python3 scripts/check_i18n_catalog.py || status=1
python3 scripts/check_no_approve_in_shell.py || status=1
python3 scripts/check_work_structured_errors.py || status=1
node --test desktop/ui/tests/*.test.ts || status=1
exit "$status"
