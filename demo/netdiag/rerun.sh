#!/bin/sh
# Reruns this sealed pipeline offline. Needs sh, coreutils, findutils, sed, awk and jif.
set -eu
cd "$(dirname "$0")"
export LC_ALL=C
sha256sum --quiet --strict -c MANIFEST.in
JIF="jif --replay --cache tape.jsonl" sh pipeline.sh > /dev/null
sha256sum --quiet --strict -c MANIFEST.out
echo "sealed: every output reproduced"
