// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_BACKDROP_LUMINANCE_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_BACKDROP_LUMINANCE_H_

#include <array>

namespace tangent {

// The window backdrop's luminance promise: whatever the desktop shows, the
// blurred pixels land inside Oklab L [0.62, 1.0] for a light theme and
// [0.08, 0.50] for a dark one, the bands secant_kit::material::host_band
// declares to the UI solving ink against them.
//
// `out = offset + gain * S(saturation) * in`, in gamma-encoded sRGB: the space
// a CABackdropLayer colorMatrix operates in (measured on macOS 27 against known
// gray patches). The endpoints are the bands converted through
// L -> linear Y = L^3 -> sRGB, rounded INTO the band:
//   L 0.62 -> 0.525420, L 0.08 -> 0.006615, L 0.50 -> 0.388573.
//
// S is the Rec. 709 luma saturation matrix. It fixes neutrals, so the endpoints
// above still hold. Dark uses 1.6 to give back the color lost when
// StripBlurLayerColor removed AppKit's own saturation; without it the squeezed
// wallpaper reads as gray, and light as much, as a light card does to the
// page under it. Saturated colors leave [0, 1] before CoreAnimation clamps
// them, so the bands over the whole RGB cube are swept facts (see the unit
// test), not corollaries of the endpoints.
struct BackdropLuminanceMap {
  float gain;
  float offset;
  float saturation;
};

inline constexpr BackdropLuminanceMap kDarkBackdropLuminance{0.38195f, 0.00662f,
                                                             1.6f};
inline constexpr BackdropLuminanceMap kLightBackdropLuminance{
    0.47458f, 0.52542f, 1.6f};

// How far the desktop is blurred, in points: as the page is behind a floating
// card, so that the window's frame is the same glass (docs/materials.md). The
// kit owns the numbers; tangent-ui/tests/abi_drift.rs compares them.
inline constexpr float kDarkBackdropBlur = 11.0f;
inline constexpr float kLightBackdropBlur = 13.0f;

constexpr float BackdropBlurLerp(float light_weight) {
  const float t = light_weight < 0.0f ? 0.0f
                                      : (light_weight > 1.0f ? 1.0f : light_weight);
  return kDarkBackdropBlur + (kLightBackdropBlur - kDarkBackdropBlur) * t;
}

constexpr BackdropLuminanceMap BackdropLuminanceFor(bool is_light) {
  return is_light ? kLightBackdropLuminance : kDarkBackdropLuminance;
}

// Continuous blend between the dark (0.0) and light (1.0) luminance clamps so
// live space swipes, rail-click slides, and theme edits travel smoothly through
// the backdrop without snapping on release/commit.
constexpr BackdropLuminanceMap BackdropLuminanceLerp(float light_weight) {
  const float t = light_weight < 0.0f ? 0.0f
                                      : (light_weight > 1.0f ? 1.0f : light_weight);
  return {
      kDarkBackdropLuminance.gain +
          (kLightBackdropLuminance.gain - kDarkBackdropLuminance.gain) * t,
      kDarkBackdropLuminance.offset +
          (kLightBackdropLuminance.offset - kDarkBackdropLuminance.offset) * t,
      kDarkBackdropLuminance.saturation +
          (kLightBackdropLuminance.saturation -
           kDarkBackdropLuminance.saturation) *
              t,
  };
}

// The map as QuartzCore's CAColorMatrix (m11..m45, row order). Each RGB row
// sums to the gain, so a neutral stays neutral; alpha is untouched.
constexpr std::array<float, 20> BackdropLuminanceMatrix(
    const BackdropLuminanceMap& map) {
  constexpr std::array<float, 3> kRec709Luma{0.2126f, 0.7152f, 0.0722f};
  const float s = map.saturation;
  std::array<float, 20> matrix{};
  for (int row = 0; row < 3; ++row) {
    for (int column = 0; column < 3; ++column) {
      matrix[row * 5 + column] =
          map.gain * ((1.0f - s) * kRec709Luma[column] +
                      (row == column ? s : 0.0f));
    }
    matrix[row * 5 + 4] = map.offset;
  }
  matrix[18] = 1.0f;
  return matrix;
}

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_BACKDROP_LUMINANCE_H_
