#!/bin/bash
cd /home/ctyun/code/kiana
L=$1; shift
: > $L
for c in "$@"; do
  RUSTC_WRAPPER= cargo nextest run -p $c --no-fail-fast >> $L 2>&1; echo "EXIT $c $?" >> $L
done
RUSTC_WRAPPER= cargo clippy $(printf -- "-p %s " "$@") --all-targets 2>&1 | grep -cE "^error" | sed 's/^/CLIPPY_ERRORS /' >> $L
echo ALL_DONE >> $L
