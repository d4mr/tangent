#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
synth="$(mktemp -t tangent-score)"
trap 'rm -f "$synth"' EXIT
clang -Wall -O2 score.c -o "$synth"
for cue in hero loop handoff sfx-theme; do
  "$synth" "$cue" | ffmpeg -loglevel error -y -f f32le -ar 48000 -ac 2 -i - \
    -c:a aac -b:a 224k "../../tangent-ui/assets/audio/onboarding-$cue.m4a"
done
