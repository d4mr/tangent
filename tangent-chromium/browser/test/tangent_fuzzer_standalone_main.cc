// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include <cstddef>
#include <cstdint>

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
  if (LLVMFuzzerTestOneInput(&kEmpty, 0) != 0) {
    return 1;
  }
  return LLVMFuzzerTestOneInput(kStructuredInput, sizeof(kStructuredInput));
}
