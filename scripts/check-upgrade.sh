#!/bin/bash
# Read-only replay against a synced revision, including its nested DEPS pins.
set -euo pipefail
cd "$(dirname "$0")/.."
python3 scripts/patch_series_test.py
python3 scripts/check-wiring-complete.py --replay-only "$@"
