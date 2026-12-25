#!/bin/bash
# Checks the sync library and server.
#
#   sync/check.sh                    daily checks with fresh seeds and at least 300 browser histories
#   sync/check.sh long               far more histories, then break each rule on purpose
#   sync/check.sh browsers           3,000 browser histories (override with RUNS)
#   sync/check.sh rules [--since <commit>]   break every rule or just those of changed files
#   sync/check.sh against <commit>   mixes that version with this one, and updates one to the other
#   sync/check.sh against            the same for every version listed in sync/versions
#
# With release builds ready and JOBS=8, the daily check takes about two minutes
# and 3,000 browser histories take about four.
# JOBS=1..8 sets the worker budget. START_SEED repeats a range.
# FOR=90 sync/check.sh browsers runs for 90 seconds. Explicit RUNS uses a fixed count.
# SEED=123 RUNS=1 sync/check.sh browsers replays one browser history.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
if [ -z "${TANGENT_CORES:-}" ]; then exec ../scripts/share-cores.py -n "${JOBS:-4}" ./check.sh "$@"; fi
export CARGO_TERM_COLOR=never
export JOBS="${JOBS:-4}"
case "$JOBS" in [1-8]) ;; *) echo "Set JOBS to a number from 1 to 8" >&2; exit 2 ;; esac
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

# These limit how long something takes, so they run last and alone.
timed=(renaming_one_of_ten_thousand_bookmarks_stays_quick importing_while_signed_in deleting_a_hundred_pages_from_fifty_thousand_visits)
speed() {
  say "Speed, with nothing beside it"
  cargo_test --test speed
  (cd chromium && checked_tests --test browsers -- "${timed[@]/#/recorded::}")
}

histories() {
  say "Library, $1 device histories, $2 cookie histories and $(($1 / 5)) restores"
  cargo_test --lib --test stop_gate
  RUNS="$1" cargo_test --test random
  RUNS="$2" cargo_test --test cookies
  RUNS="$(($1 / 5))" cargo_test --test history
}

decisions() {
  say "$1 decisions and every order of $2 profile and space changes"
  RUNS="$1" cargo_test --test decisions --test choices
  STEPS="$2" cargo_test --test orders
}

server() {
  say "Server"
  (cd server && npm run --silent typecheck && nice npm test --silent)
}

browsers() (
  # Allow time for the other Chromium tests to finish.
  if [[ "$1" == daily ]]; then
    unset RUNS
    export MIN_RUNS=300 FOR=$((SECONDS < 105 ? 105 - SECONDS : 0))
  else
    export RUNS="$1"
  fi
  shift
  say "Browser histories with crashes, lost files and an older version"
  cd chromium
  if [[ "${1:-}" != --test ]]; then set -- -- $(printf -- '--skip recorded::%s ' "${timed[@]}"); fi
  checked_tests "$@"
)

integration() {
  say "Known values, in a second implementation"
  node ../docs/sync-protocol/check_vectors.mjs
  say "Browser account, restart, incoming writes and revocation against the Worker"
  (cd browser && checked_tests --locked -- --include-ignored)
  say "Library and server together"
  (cd client && nice cargo build --release --quiet --example device)
  for suite in server live versions; do
    RUNS="$1" cargo_test --test "$suite" -- --ignored --test-threads=1
  done
}

quick() {
  local workers="$JOBS" pid failed=0
  local pids=()
  export START_SEED="${START_SEED:-$((RANDOM * 32768 + RANDOM))}"
  say "First seed $START_SEED with $workers workers"
  # Node starts three workers. With enough slots it can share the browser lane.
  if (( workers < 7 )); then server; fi
  # Each lane runs one Rust test at a time. Only decisions, orders and browsers
  # start their own groups of history workers.
  export RUST_TEST_THREADS=1
  if (( workers < 4 )); then
    histories "$1" "$2"
    decisions "$1" "$5"
    browsers "$4"
    integration "$3"
    speed
    return
  fi
  local -x CARGO_BUILD_JOBS=1
  JOBS=$((workers / 2 - 1)) decisions "$1" "$5" &
  pids+=($!)
  (
    if (( workers >= 7 )); then server; fi
    JOBS=$(((workers + 1) / 2 - 1)) browsers "$4"
  ) &
  pids+=($!)
  histories "$1" "$2" &
  pids+=($!)
  integration "$3" &
  pids+=($!)
  for pid in "${pids[@]}"; do
    wait "$pid" || failed=1
  done
  [ "$failed" = 0 ] && speed
}

rules() {
  nice python3 client/tests/break_rules.py --jobs "$JOBS" "$@"
}

against() {
  local commit old root
  root="$(git rev-parse --show-toplevel)"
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

seconds="${FOR:-}"
unset FOR MIN_RUNS
case "${1:-quick}" in
  browsers|rules) ;;
  *) [ -d server/node_modules ] || (cd server && npm ci --silent) ;;
esac

case "${1:-quick}" in
  browsers)
    if [[ -n "$seconds" && -z "${RUNS:-}" ]]; then
      (cd chromium && FOR="$seconds" checked_tests --test browsers browsers_agree -- --exact)
    else
      browsers "${RUNS:-3000}" --test browsers browsers_agree -- --exact
    fi
    ;;
  rules) shift; rules "$@" ;;
  quick) quick 3000 2000 10 daily 4 ;;
  long)
    quick 100000 50000 200 40000 5
    say "Known values with software AES, POLYVAL and SHA-256"
    RUSTFLAGS="--cfg aes_force_soft --cfg polyval_force_soft" cargo_test --features sha2/force-soft --lib vectors
    say "The rules as models"
    for rules in account_rules sync_rules; do nice python3 "../docs/sync-protocol/$rules.py"; done
    say "Breaking each rule on purpose"
    rules
    ;;
  against)
    if [ -n "${2:-}" ]; then
      against "$2"
    else
      listed="$(grep -vE '^(#|$)' versions | cut -d' ' -f1)" || { echo "sync/versions is empty" >&2; exit 1; }
      for commit in $listed; do against "$commit"; done
    fi
    ;;
  *) sed -n '2,15p' check.sh; exit 2 ;;
esac
say "All good"
