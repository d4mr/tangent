// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include <cstddef>
#include <cstdint>
#include <vector>

extern "C" int LLVMFuzzerTestOneInput(const uint8_t* data, size_t size);

// Non-fuzzing developer builds still compile, link, and execute every harness.
// Coverage-guided fuzzing uses Chromium's normal fuzzer_test engine when
// use_fuzzing_engine=true; this main is only the fail-capable smoke driver for
// ordinary out/Tangent builds.
int main() {
  constexpr uint8_t kEmpty = 0;
  constexpr uint8_t kStructuredInput[] = {
      '{', '"', 't', 'y', 'p', 'e', '"', ':', '"', 't', 'a', 'b',
      '_', 's', 'e', 'l', 'e', 'c', 't', 'e', 'd', '"', '}'};
  if (LLVMFuzzerTestOneInput(&kEmpty, 0) != 0 ||
      LLVMFuzzerTestOneInput(kStructuredInput, sizeof(kStructuredInput)) !=
          0) {
    return 1;
  }
  // Two fixed inputs exercise almost nothing (a 23-byte string is about
  // seven workspace operations). A fixed-seed sweep makes the smoke run a
  // real, reproducible search: same inputs every run, so a failure replays.
  uint64_t seed = 0x9e3779b97f4a7c15ull;
  std::vector<uint8_t> input(2048);
  for (int run = 0; run < 2000; ++run) {
    for (uint8_t& byte : input) {
      seed ^= seed << 13;
      seed ^= seed >> 7;
      seed ^= seed << 17;
      byte = static_cast<uint8_t>(seed);
    }
    if (LLVMFuzzerTestOneInput(input.data(), input.size()) != 0) {
      return 1;
    }
  }
  return 0;
}
