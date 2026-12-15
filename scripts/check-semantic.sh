#!/bin/bash
# Usage: check-semantic.sh [SNAPSHOT | --fixtures]
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd -P)"
if [ -z "${TANGENT_LLVM:-}" ]; then
    for formula in llvm@23 llvm; do
        prefix="$(brew --prefix "$formula" 2>/dev/null || true)"
        if [ -x "$prefix/bin/llvm-config" ]; then
            export TANGENT_LLVM="$prefix"
            break
        fi
    done
fi
if [ "${1:-}" = --fixtures-if-available ]; then
    if [[ "$("${TANGENT_LLVM:-}/bin/llvm-config" --version 2>/dev/null || true)" != 23.* ]]; then
        echo "Skipping compiler fixtures (LLVM 23 unavailable)." >&2
        exit 0
    fi
    set -- --fixtures
fi
if [ ! -x "${TANGENT_LLVM:-}/bin/llvm-config" ]; then
    echo "Install LLVM 23 or set TANGENT_LLVM to its installation prefix." >&2
    exit 1
fi
if [ "$#" -gt 1 ]; then
    echo "Usage: $0 [SNAPSHOT | --fixtures]" >&2
    exit 2
fi
cd "$root"
nice -n 10 python3 tools/clang/contracts_test.py
if [ "${1:-}" = "--fixtures" ]; then
    exit 0
fi
python3 scripts/check-wiring-complete.py
nice -n 10 python3 tools/clang/analyze.py
if [ "$#" -eq 1 ]; then
    python3 scripts/check-test-filter.py --out "$1"
fi
