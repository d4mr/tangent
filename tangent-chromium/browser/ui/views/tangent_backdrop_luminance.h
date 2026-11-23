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
// `out = offset + gain * in`, per channel, in gamma-encoded sRGB: the space a
// CABackdropLayer colorMatrix operates in (measured on macOS 27 against known
// gray patches). The endpoints are the bands converted through
// L -> linear Y = L^3 -> sRGB, rounded INTO the band:
//   L 0.62 -> 0.525420, L 0.08 -> 0.006615, L 0.50 -> 0.388573.
struct BackdropLuminanceMap {
  float gain;
  float offset;
};

inline constexpr BackdropLuminanceMap kDarkBackdropLuminance{0.38195f,
                                                             0.00662f};
inline constexpr BackdropLuminanceMap kLightBackdropLuminance{0.47458f,
                                                              0.52542f};

constexpr BackdropLuminanceMap BackdropLuminanceFor(bool is_light) {
  return is_light ? kLightBackdropLuminance : kDarkBackdropLuminance;
}

// The map as QuartzCore's CAColorMatrix (m11..m45, row order): equal gain and
// offset on RGB so a neutral stays neutral, alpha untouched.
constexpr std::array<float, 20> BackdropLuminanceMatrix(
    const BackdropLuminanceMap& map) {
  const float g = map.gain;
  const float o = map.offset;
  return {g, 0, 0, 0, o,  //
          0, g, 0, 0, o,  //
          0, 0, g, 0, o,  //
          0, 0, 0, 1, 0};
}

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_BACKDROP_LUMINANCE_H_
