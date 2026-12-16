// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/common/tangent_fingerprint_runtime.h"

#include <array>
#include <cstdint>
#include <vector>

#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::privacy {
namespace {

TEST(TangentFingerprintRuntimeTest, OriginSeedsAreDeterministicAndIsolated) {
  SetFingerprintShieldConfig(true, 0x123456789abcdef0ULL);
  const uint64_t a1 = DeriveOriginSeed("https://alpha.example");
  const uint64_t a2 = DeriveOriginSeed("https://alpha.example");
  const uint64_t b1 = DeriveOriginSeed("https://beta.example");
  EXPECT_EQ(a1, a2);
  EXPECT_NE(a1, b1);

  SetFingerprintShieldConfig(true, 0xfedcba9876543210ULL);
  const uint64_t a3 = DeriveOriginSeed("https://alpha.example");
  EXPECT_NE(a1, a3);
}

TEST(TangentFingerprintRuntimeTest, CanvasNoisePreservesBlankAndIsBounded) {
  SetFingerprintShieldConfig(true, 0xabcdef0123456789ULL);
  const uint64_t seed = DeriveOriginSeed("https://canvas.example");

  // Fully transparent canvas stays completely untouched.
  std::vector<uint8_t> blank(32 * 32 * 4, 0);
  ApplyCanvasPixelNoise(seed, blank.data(), 32, 32, 32 * 4);
  for (uint8_t b : blank) {
    EXPECT_EQ(b, 0);
  }

  // Opaque canvas gets deterministic +/-1 LSB changes on <= 16 pixels.
  std::vector<uint8_t> img1(32 * 32 * 4, 128);
  std::vector<uint8_t> img2 = img1;
  ApplyCanvasPixelNoise(seed, img1.data(), 32, 32, 32 * 4);
  ApplyCanvasPixelNoise(seed, img2.data(), 32, 32, 32 * 4);
  EXPECT_EQ(img1, img2);

  int changed_pixels = 0;
  for (size_t i = 0; i < img1.size(); i += 4) {
    bool diff = false;
    for (int c = 0; c < 3; ++c) {
      int delta = static_cast<int>(img1[i + c]) - 128;
      EXPECT_GE(delta, -1);
      EXPECT_LE(delta, 1);
      if (delta != 0) {
        diff = true;
      }
    }
    EXPECT_EQ(img1[i + 3], 128);
    if (diff) {
      ++changed_pixels;
    }
  }
  EXPECT_GT(changed_pixels, 0);
  EXPECT_LE(changed_pixels, 16);
}

TEST(TangentFingerprintRuntimeTest, HardwareConcurrencyBucketsWhenEnabled) {
  SetFingerprintShieldConfig(true, 0x1111ULL);
  EXPECT_EQ(BucketedHardwareConcurrency(2), 4u);
  EXPECT_EQ(BucketedHardwareConcurrency(4), 4u);
  EXPECT_EQ(BucketedHardwareConcurrency(10), 8u);
  EXPECT_EQ(BucketedHardwareConcurrency(16), 8u);

  SetFingerprintShieldConfig(false, 0x1111ULL);
  EXPECT_EQ(BucketedHardwareConcurrency(14), 14u);
  SetFingerprintShieldConfig(true, 0x1111ULL);
}

TEST(TangentFingerprintRuntimeTest, SanitizeHttpsProxyUrlRejectsUnsafeInputs) {
  EXPECT_EQ(SanitizeHttpsProxyUrl("https://proxy.example.org/sb/"),
            "https://proxy.example.org/sb");
  EXPECT_EQ(SanitizeHttpsProxyUrl("  "), "");
  EXPECT_EQ(SanitizeHttpsProxyUrl("http://insecure.example.org"), "");
  EXPECT_EQ(SanitizeHttpsProxyUrl("https://proxy.example.org/?a=1"), "");
  EXPECT_EQ(SanitizeHttpsProxyUrl("https://user:pass@proxy.example.org"), "");
}

}  // namespace
}  // namespace tangent::privacy
