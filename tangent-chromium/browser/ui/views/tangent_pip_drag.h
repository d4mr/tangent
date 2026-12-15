// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_PIP_DRAG_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_PIP_DRAG_H_

#include <CoreGraphics/CoreGraphics.h>

#include <optional>

namespace tangent {

// AppKit global coordinates use a bottom-left origin. Quartz uses the
// primary screen's top left, also in points. Use the window's actual frame
// after clamping, never the sum of the input deltas.
struct PipDragAnchor {
  CGPoint start = {};
  CGPoint origin = {};

  std::optional<CGPoint> CursorAfterMove(CGRect frame,
                                         CGPoint cursor,
                                         CGFloat primary_top) const {
    if (CGPointEqualToPoint(origin, frame.origin) ||
        !CGPointEqualToPoint(cursor, start)) {
      return std::nullopt;  // No displacement, or the user moved the mouse.
    }
    CGPoint target = CGPointMake(frame.origin.x + (start.x - origin.x),
                                 frame.origin.y + (start.y - origin.y));
    if (!CGRectContainsPoint(frame, target)) {
      return std::nullopt;
    }
    return CGPointMake(target.x, primary_top - target.y);
  }
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_PIP_DRAG_H_
