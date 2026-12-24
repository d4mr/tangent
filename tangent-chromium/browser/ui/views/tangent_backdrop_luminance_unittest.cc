// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_backdrop_luminance.h"

#include <algorithm>
#include <array>
#include <cmath>

#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

// Tolerance for float storage only; a coefficient rounded out of its band by
// even 0.001 of L still fails.
constexpr double kEpsilon = 1e-5;

using Rgb = std::array<double, 3>;

struct Oklab {
  double l;
  double a;
  double b;
};

double SrgbToLinear(double srgb) {
  return srgb <= 0.04045 ? srgb / 12.92
                         : std::pow((srgb + 0.055) / 1.055, 2.4);
}

// Oklab L of a neutral gray given its gamma-encoded sRGB component.
double NeutralOklabL(double srgb) {
  return std::cbrt(SrgbToLinear(srgb));
}

Oklab ToOklab(const Rgb& srgb) {
  const double r = SrgbToLinear(srgb[0]);
  const double g = SrgbToLinear(srgb[1]);
  const double b = SrgbToLinear(srgb[2]);
  const double l =
      std::cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const double m =
      std::cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const double s =
      std::cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  return {0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
          1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
          0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s};
}

// The matrix as CoreAnimation applies it: alpha 1 in, each output clamped.
Rgb ApplyClamped(const std::array<float, 20>& m, const Rgb& in) {
  Rgb out{};
  for (int row = 0; row < 3; ++row) {
    double value = m[row * 5 + 3] + m[row * 5 + 4];
    for (int column = 0; column < 3; ++column) {
      value += m[row * 5 + column] * in[column];
    }
    out[row] = std::clamp(value, 0.0, 1.0);
  }
  return out;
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
  constexpr BackdropLuminanceMap map{0.47458f, 0.52542f, 1.0f};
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

TEST(TangentBackdropLuminanceTest, DarkMatrixSaturatesBeforeTheLuminanceMap) {
  // Spelled out here rather than read from the header, so a changed constant
  // fails instead of agreeing with itself.
  constexpr double kGain = 0.38195;
  constexpr double kOffset = 0.00662;
  constexpr double kSaturation = 1.6;
  constexpr std::array<double, 3> kLuma{0.2126, 0.7152, 0.0722};

  const std::array<float, 20> m =
      BackdropLuminanceMatrix(BackdropLuminanceFor(/*is_light=*/false));
  for (int row = 0; row < 3; ++row) {
    double row_sum = 0.0;
    for (int column = 0; column < 3; ++column) {
      const double expected =
          kGain * ((1.0 - kSaturation) * kLuma[column] +
                   (row == column ? kSaturation : 0.0));
      EXPECT_NEAR(m[row * 5 + column], expected, kEpsilon);
      row_sum += m[row * 5 + column];
    }
    // A neutral input stays neutral.
    EXPECT_NEAR(row_sum, kGain, kEpsilon);
    EXPECT_EQ(m[row * 5 + 3], 0.0f);
    EXPECT_NEAR(m[row * 5 + 4], kOffset, kEpsilon);
  }
  EXPECT_EQ(m[15], 0.0f);
  EXPECT_EQ(m[16], 0.0f);
  EXPECT_EQ(m[17], 0.0f);
  EXPECT_EQ(m[18], 1.0f);
  EXPECT_EQ(m[19], 0.0f);
}

TEST(TangentBackdropLuminanceTest, DarkMatrixKeepsTheRgbCubeInsideItsBand) {
  constexpr int kSteps = 40;  // 41 samples per axis.
  const std::array<float, 20> m =
      BackdropLuminanceMatrix(BackdropLuminanceFor(/*is_light=*/false));
  double lowest = 1.0;
  double highest = 0.0;
  int clamped_samples = 0;
  for (int r = 0; r <= kSteps; ++r) {
    for (int g = 0; g <= kSteps; ++g) {
      for (int b = 0; b <= kSteps; ++b) {
        const Rgb in{r / double{kSteps}, g / double{kSteps},
                     b / double{kSteps}};
        const Rgb out = ApplyClamped(m, in);
        if (out[0] == 0.0 || out[1] == 0.0 || out[2] == 0.0) {
          ++clamped_samples;
        }
        const double lightness = ToOklab(out).l;
        lowest = std::min(lowest, lightness);
        highest = std::max(highest, lightness);
      }
    }
  }
  EXPECT_GE(lowest, 0.080 - kEpsilon);
  EXPECT_LE(highest, 0.500 + kEpsilon);
  // The sweep has to reach the clamp, or it says nothing about saturation.
  EXPECT_GT(clamped_samples, 0);
}

TEST(TangentBackdropLuminanceTest, LightMatrixKeepsTheRgbCubeInsideItsBand) {
  constexpr int kSteps = 40;  // 41 samples per axis.
  const std::array<float, 20> m =
      BackdropLuminanceMatrix(BackdropLuminanceFor(/*is_light=*/true));
  double lowest = 1.0;
  for (int r = 0; r <= kSteps; ++r) {
    for (int g = 0; g <= kSteps; ++g) {
      for (int b = 0; b <= kSteps; ++b) {
        const Rgb in{r / double{kSteps}, g / double{kSteps},
                     b / double{kSteps}};
        lowest = std::min(lowest, ToOklab(ApplyClamped(m, in)).l);
      }
    }
  }
  EXPECT_GE(lowest, 0.620 - kEpsilon);
}

TEST(TangentBackdropLuminanceTest, TheBlurTravelsWithTheLight) {
  EXPECT_EQ(BackdropBlurLerp(-1.0f), kDarkBackdropBlur);
  EXPECT_EQ(BackdropBlurLerp(0.0f), kDarkBackdropBlur);
  EXPECT_EQ(BackdropBlurLerp(0.5f), 12.0f);
  EXPECT_EQ(BackdropBlurLerp(1.0f), kLightBackdropBlur);
}

TEST(TangentBackdropLuminanceTest, DarkMatrixKeepsOrangeWarm) {
  const BackdropLuminanceMap dark = BackdropLuminanceFor(/*is_light=*/false);
  const std::array<float, 20> saturated_matrix = BackdropLuminanceMatrix(dark);
  const std::array<float, 20> unsaturated_matrix =
      BackdropLuminanceMatrix({dark.gain, dark.offset, 1.0f});
  const Rgb orange{220.0 / 255.0, 115.0 / 255.0, 25.0 / 255.0};

  const Rgb saturated = ApplyClamped(saturated_matrix, orange);
  const Rgb unsaturated = ApplyClamped(unsaturated_matrix, orange);
  const Rgb gray = ApplyClamped(saturated_matrix, {0.5, 0.5, 0.5});

  EXPECT_GT(saturated[0], unsaturated[0] + 0.05);
  EXPECT_NEAR(saturated[2], 0.0, 1.0 / 255.0);

  // A blue that clamps to zero would make the ratio infinite; floor it at one
  // 8-bit step so the comparison stays finite.
  const auto red_to_blue = [](const Rgb& color) {
    return color[0] / std::max(color[2], 1.0 / 255.0);
  };
  EXPECT_NEAR(red_to_blue(gray), 1.0, kEpsilon);
  EXPECT_GT(red_to_blue(saturated), 3.0 * red_to_blue(unsaturated));
  EXPECT_GT(red_to_blue(saturated), 10.0 * red_to_blue(gray));

  const Oklab saturated_lab = ToOklab(saturated);
  const Oklab unsaturated_lab = ToOklab(unsaturated);
  EXPECT_GT(std::hypot(saturated_lab.a, saturated_lab.b),
            1.25 * std::hypot(unsaturated_lab.a, unsaturated_lab.b));
  // Still a warm hue: toward red and toward yellow.
  EXPECT_GT(saturated_lab.a, 0.0);
  EXPECT_GT(saturated_lab.b, 0.0);
}

}  // namespace
}  // namespace tangent
