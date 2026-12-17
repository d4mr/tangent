#!/bin/bash
# Checks the sync library and server.
#
#   sync/check.sh                    everything once, in about two minutes
#   sync/check.sh long               far more random histories, and breaks each rule on purpose (about an hour)
#   sync/check.sh against <commit>   mixes that version with this one, and updates one to the other
#   sync/check.sh against            the same for every version listed in sync/versions
#
# A failed random test prints a number. SEED=<number> repeats that history and prints each step.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
root="$(git rev-parse --show-toplevel)"
export CARGO_TERM_COLOR=never
say() { printf '\n== %s\n' "$*"; }
# Cargo also succeeds when a filter no longer matches anything.
checked_tests() {
  nice cargo test --release --quiet "$@" | awk '
    { print; fflush() }
    /^test result: (ok|FAILED)[.] [1-9][0-9]* passed/ || /; [1-9][0-9]* failed;/ { ran = 1 }
    END { if (!ran) { print "No tests ran in this step" > "/dev/stderr"; exit 1 } }
  '
}
cargo_test() { (cd client && checked_tests "$@"); }

[ -d server/node_modules ] || (cd server && npm ci --silent)

quick() {
  say "Library: its own tests, then ${1} histories of devices, as many of what the person decided, ${2} of cookies and $((${1} / 5)) that go back to every earlier moment"
  cargo_test --lib --test stop_gate
  RUNS="$1" cargo_test --test random
  RUNS="$1" cargo_test --test decisions --test choices
  cargo_test --test speed
  RUNS="$2" cargo_test --test cookies
  RUNS="$((${1} / 5))" cargo_test --test history
  say "Library: deleted profiles and spaces, in every order of ${5} steps"
  STEPS="$5" cargo_test --test orders
  say "Browsers: ${4} histories of Chromium's data, with crashes, lost files and an older version"
  (cd chromium && RUNS="$4" checked_tests)
  say "Known values, in a second implementation"
  node ../docs/sync-protocol/check_vectors.mjs
  say "Server"
  (cd server && npm run --silent typecheck && nice npm test --silent)
  say "Browser account, restart, incoming writes and revocation against the Worker"
  (cd browser && checked_tests --locked -- --include-ignored)
  say "Library and server together"
  (cd client && nice cargo build --release --quiet --example device)
  for suite in server live versions; do
    RUNS="$3" cargo_test --test "$suite" -- --ignored --test-threads=1
  done
}

against() {
  local commit old
  commit="$(git rev-parse --short=12 "$1^{commit}")"
  old="$PWD/client/target/versions/$commit"
  say "Version $commit"
  rm -rf "$old" && mkdir -p "$old"
  git -C "$root" archive "$commit" sync/client sync/server docs/sync-protocol | tar x -C "$old"
  (cd "$old/sync/client" && CARGO_TARGET_DIR="$old/target" nice cargo build --release --quiet --example device)
  (cd "$old/sync/server" && npm ci --silent)
  (cd client && nice cargo build --release --quiet --example device)
  say "Old and new devices, with the new server"
  OLD="$old/target/release/examples/device" RUNS="${RUNS:-20}" cargo_test --test versions -- --ignored
  say "Old and new devices, with the old server"
  OLD="$old/target/release/examples/device" SERVER="$old/sync/server" RUNS="${RUNS:-20}" cargo_test --test versions -- --ignored
  say "The old version's known values"
  VECTORS="$old/docs/sync-protocol/vectors.json" cargo_test --lib vectors
  rm -rf "$old"
}

case "${1:-quick}" in
  quick) quick 3000 2000 10 600 4 ;;
  long)
    quick 100000 50000 200 40000 5
    say "The rules as models"
    for rules in account_rules sync_rules; do nice python3 "../docs/sync-protocol/$rules.py"; done
    say "Breaking each rule on purpose"
    nice python3 client/tests/break_rules.py
    ;;
  against)
    if [ -n "${2:-}" ]; then
      against "$2"
    else
      listed="$(grep -vE '^(#|$)' versions | cut -d' ' -f1)" || { echo "sync/versions is empty" >&2; exit 1; }
      for commit in $listed; do against "$commit"; done
    fi
    ;;
  *) sed -n '2,10p' check.sh; exit 2 ;;
esac
say "All good"
