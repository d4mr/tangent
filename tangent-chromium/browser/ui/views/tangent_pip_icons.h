// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_PIP_ICONS_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_PIP_ICONS_H_

#include "ui/gfx/vector_icon_types.h"

namespace tangent::pip_icons {

// Match Secant's chrome glyphs on their 24-unit grid. Views supplies the
// foreground color for each state and rasterizes at the display scale.
using gfx::ARC_TO;
using gfx::CLOSE;
using gfx::CUBIC_TO;
using gfx::H_LINE_TO;
using gfx::LINE_TO;
using gfx::MOVE_TO;
using gfx::NEW_PATH;
using gfx::QUADRATIC_TO;
using gfx::ROUND_RECT;
using gfx::STROKE;
using gfx::V_LINE_TO;

#define TANGENT_PIP_ICON(name, ...)                                         \
  inline constexpr gfx::PathElement name##Path[] = {gfx::CANVAS_DIMENSIONS, \
                                                    24, __VA_ARGS__};       \
  inline constexpr gfx::VectorIconRep name##Reps[] = {{name##Path}};        \
  inline constexpr gfx::VectorIcon name(name##Reps, 1, "TangentPip" #name)

// clang-format off
TANGENT_PIP_ICON(kMinimize,
    STROKE, 1.8f, MOVE_TO, 6, 12, H_LINE_TO, 18);

TANGENT_PIP_ICON(kClose,
    STROKE, 1.8f,
    MOVE_TO, 6.5f, 6.5f, LINE_TO, 17.5f, 17.5f,
    MOVE_TO, 17.5f, 6.5f, LINE_TO, 6.5f, 17.5f);

TANGENT_PIP_ICON(kBackToTab,
    STROKE, 1.7f,
    MOVE_TO, 10, 20, H_LINE_TO, 9,
    CUBIC_TO, 4.325f, 20, 3.5f, 19.175f, 3.5f, 14.5f, V_LINE_TO, 9.5f,
    CUBIC_TO, 3.5f, 4.825f, 4.325f, 4, 9, 4, H_LINE_TO, 15,
    CUBIC_TO, 19.675f, 4, 20.5f, 4.825f, 20.5f, 9.5f, V_LINE_TO, 10,
    MOVE_TO, 8, 12, V_LINE_TO, 8.5f, H_LINE_TO, 11.5f,
    MOVE_TO, 8, 8.5f, LINE_TO, 12, 12.5f,
    NEW_PATH, ROUND_RECT, 13, 13.5f, 8.5f, 7.25f, 2);

TANGENT_PIP_ICON(kCaptions,
    STROKE, 1.7f,
    MOVE_TO, 9, 4, H_LINE_TO, 15,
    CUBIC_TO, 19.675f, 4, 20.5f, 4.825f, 20.5f, 9.5f, V_LINE_TO, 14.5f,
    CUBIC_TO, 20.5f, 19.175f, 19.675f, 20, 15, 20, H_LINE_TO, 9,
    CUBIC_TO, 4.325f, 20, 3.5f, 19.175f, 3.5f, 14.5f, V_LINE_TO, 9.5f,
    CUBIC_TO, 3.5f, 4.825f, 4.325f, 4, 9, 4, CLOSE,
    MOVE_TO, 7.5f, 10.5f, H_LINE_TO, 9,
    MOVE_TO, 12, 10.5f, H_LINE_TO, 16.5f,
    MOVE_TO, 7.5f, 14.5f, H_LINE_TO, 12,
    MOVE_TO, 15, 14.5f, H_LINE_TO, 16.5f);

#define TANGENT_PIP_SPEAKER \
    MOVE_TO, 4, 9.5f, H_LINE_TO, 7.5f, LINE_TO, 12, 5.5f, \
    V_LINE_TO, 18.5f, LINE_TO, 7.5f, 14.5f, H_LINE_TO, 4, CLOSE

TANGENT_PIP_ICON(kVolume,
    TANGENT_PIP_SPEAKER,
    NEW_PATH, STROKE, 1.7f,
    MOVE_TO, 15.5f, 9, ARC_TO, 4.2f, 4.2f, 0, 0, 1, 15.5f, 15,
    MOVE_TO, 18, 6.5f, ARC_TO, 7.8f, 7.8f, 0, 0, 1, 18, 17.5f);

TANGENT_PIP_ICON(kMuted,
    TANGENT_PIP_SPEAKER,
    NEW_PATH, STROKE, 1.7f,
    MOVE_TO, 15, 9.5f, LINE_TO, 20, 14.5f,
    MOVE_TO, 20, 9.5f, LINE_TO, 15, 14.5f);

#undef TANGENT_PIP_SPEAKER

// Optically balance the triangle's heavier vertical edge.
TANGENT_PIP_ICON(kPlay,
    MOVE_TO, 6, 6,
    QUADRATIC_TO, 6, 2.8f, 8.8f, 4.4f, LINE_TO, 19, 10.4f,
    QUADRATIC_TO, 21.8f, 12, 19, 13.6f, LINE_TO, 8.8f, 19.6f,
    QUADRATIC_TO, 6, 21.2f, 6, 18, CLOSE);

TANGENT_PIP_ICON(kPause,
    ROUND_RECT, 5, 4, 5, 16, 2.5f, ROUND_RECT, 14, 4, 5, 16, 2.5f);

TANGENT_PIP_ICON(kReplay,
    STROKE, 2,
    MOVE_TO, 4.5f, 10, ARC_TO, 8, 8, 0, 1, 0, 12, 5,
    MOVE_TO, 15.5f, 1.5f, LINE_TO, 12, 5, LINE_TO, 15.5f, 8.5f);

// Mirror the orbit while keeping the same upright numeral in both controls.
#define TANGENT_PIP_TEN \
    NEW_PATH, STROKE, 1.5f, \
    MOVE_TO, 7.6f, 11.5f, LINE_TO, 9.5f, 10, V_LINE_TO, 16.5f, \
    ROUND_RECT, 12.5f, 10, 4, 6.5f, 2

TANGENT_PIP_ICON(kSeekBack,
    STROKE, 1.8f,
    MOVE_TO, 4.25f, 9.5f, ARC_TO, 8.5f, 8.5f, 0, 1, 0, 12, 4.5f,
    MOVE_TO, 14.75f, 1.75f, LINE_TO, 12, 4.5f, LINE_TO, 14.75f, 7.25f,
    TANGENT_PIP_TEN);

TANGENT_PIP_ICON(kSeekForward,
    STROKE, 1.8f,
    MOVE_TO, 19.75f, 9.5f, ARC_TO, 8.5f, 8.5f, 0, 1, 1, 12, 4.5f,
    MOVE_TO, 9.25f, 1.75f, LINE_TO, 12, 4.5f, LINE_TO, 9.25f, 7.25f,
    TANGENT_PIP_TEN);

#undef TANGENT_PIP_TEN

TANGENT_PIP_ICON(kPrevious,
    ROUND_RECT, 4, 5, 2.5f, 14, 1.25f,
    MOVE_TO, 20, 6.5f, QUADRATIC_TO, 20, 4, 17.8f, 5.4f,
    LINE_TO, 9, 10.8f, QUADRATIC_TO, 7, 12, 9, 13.2f,
    LINE_TO, 17.8f, 18.6f, QUADRATIC_TO, 20, 20, 20, 17.5f, CLOSE);

TANGENT_PIP_ICON(kNext,
    ROUND_RECT, 17.5f, 5, 2.5f, 14, 1.25f,
    MOVE_TO, 4, 6.5f, QUADRATIC_TO, 4, 4, 6.2f, 5.4f,
    LINE_TO, 15, 10.8f, QUADRATIC_TO, 17, 12, 15, 13.2f,
    LINE_TO, 6.2f, 18.6f, QUADRATIC_TO, 4, 20, 4, 17.5f, CLOSE);
// clang-format on

#undef TANGENT_PIP_ICON

}  // namespace tangent::pip_icons

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_PIP_ICONS_H_
