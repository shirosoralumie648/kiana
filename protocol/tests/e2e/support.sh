# Sourced by the WP21 process checks.
e2e_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd -- "$e2e_dir/../../.." && pwd)
export KIANA_HOST_BIN=$(realpath -m -- "${KIANA_HOST_BIN:-$repo_root/target/debug/kiana-host}")
export KIANA_BIN=$(realpath -m -- "${KIANA_BIN:-$repo_root/target/debug/kiana}")
e2e_work=$(mktemp -d)
trap 'rm -rf -- "$e2e_work"' EXIT

# Match only this run so the scripts can run concurrently under nextest.
status=0
deadline=115s
if [[ $1 == dual_client ]]; then
    deadline=600s
fi
timeout --signal=TERM --kill-after=5s "$deadline" python3 "$e2e_dir/host_driver.py" "$1" "$e2e_work" || status=$?
pattern="kiana-host.*--(session|dual-client-fixture) $e2e_work/"
if pgrep -af -- "$pattern"; then
    pkill -KILL -f -- "$pattern" || true
    echo "WP21 E2E left processes for $e2e_work" >&2
    exit 1
fi
exit "$status"
