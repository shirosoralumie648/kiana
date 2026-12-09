#!/bin/bash
set -eu
mkdir -p /logs/verifier
if printf '%s\n' 'harbor ready' | cmp -s - /app/connectivity.txt; then
    echo 1 > /logs/verifier/reward.txt
else
    echo 0 > /logs/verifier/reward.txt
fi
