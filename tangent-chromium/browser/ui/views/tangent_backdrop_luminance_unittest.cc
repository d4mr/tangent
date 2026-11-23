// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_backdrop_luminance.h"

#include <array>
#include <cmath>

#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

// Tolerance for float storage only; a coefficient rounded out of its band by
// even 0.001 of L still fails.
constexpr double kEpsilon = 1e-5;

// Oklab L of a neutral gray given its gamma-encoded sRGB component.
double NeutralOklabL(double srgb) {
  const double linear = srgb <= 0.04045
                            ? srgb / 12.92
                            : std::pow((srgb + 0.055) / 1.055, 2.4);
  return std::cbrt(linear);
}

double Output(const BackdropLuminanceMap& map, double in) {
  return static_cast<double>(map.offset) + static_cast<double>(map.gain) * in;
}

void ExpectBand(const BackdropLuminanceMap& map, double low, double high) {
  EXPECT_GE(NeutralOklabL(Output(map, 0.0)), low - kEpsilon);
  EXPECT_NEAR(NeutralOklabL(Output(map, 0.0)), low, 0.001);
  EXPECT_LE(NeutralOklabL(Output(map, 1.0)), high + kEpsilon);
  EXPECT_NEAR(NeutralOklabL(Output(map, 1.0)), high, 0.001);
  // Every input in between stays inside and keeps its order.
  double previous = -1.0;
  for (int step = 0; step <= 255; ++step) {
    const double lightness = NeutralOklabL(Output(map, step / 255.0));
    EXPECT_GE(lightness, low - kEpsilon);
    EXPECT_LE(lightness, high + kEpsilon);
    EXPECT_GT(lightness, previous);
    previous = lightness;
  }
}

TEST(TangentBackdropLuminanceTest, LightThemeStaysInsideItsBand) {
  ExpectBand(BackdropLuminanceFor(/*is_light=*/true), 0.62, 1.0);
}

TEST(TangentBackdropLuminanceTest, DarkThemeStaysInsideItsBand) {
  ExpectBand(BackdropLuminanceFor(/*is_light=*/false), 0.08, 0.50);
}

TEST(TangentBackdropLuminanceTest, MatrixIsRowOrderedAndLeavesAlphaAlone) {
  const BackdropLuminanceMap map = kLightBackdropLuminance;
  const std::array<float, 20> m = BackdropLuminanceMatrix(map);
  for (int row = 0; row < 3; ++row) {
    for (int column = 0; column < 4; ++column) {
      EXPECT_EQ(m[row * 5 + column], row == column ? map.gain : 0.0f);
    }
    EXPECT_EQ(m[row * 5 + 4], map.offset);
  }
  EXPECT_EQ(m[15], 0.0f);
  EXPECT_EQ(m[16], 0.0f);
  EXPECT_EQ(m[17], 0.0f);
  EXPECT_EQ(m[18], 1.0f);
  EXPECT_EQ(m[19], 0.0f);
}

}  // namespace
}  // namespace tangent
