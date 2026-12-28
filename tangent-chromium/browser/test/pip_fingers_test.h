// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TEST_PIP_FINGERS_TEST_H_
#define TANGENT_BROWSER_TEST_PIP_FINGERS_TEST_H_

#import <AppKit/AppKit.h>

#include <vector>

#include "base/apple/scoped_objc_class_swizzler.h"
#include "base/auto_reset.h"
#include "tangent/browser/ui/views/tangent_pip_drag.h"
#include "ui/gfx/geometry/point_f.h"

namespace tangent::control_test {

// Two fingers on a picture-in-picture window, as the events a trackpad sends.
// The real pointer, which belongs to whoever uses this Mac, is left alone.
class PipFingers {
 public:
  explicit PipFingers(NSWindow* window);
  ~PipFingers();

  // The pointer goes to `right`, `down` from the window's middle.
  void Point(double right = 0, double down = 0);
  // One step at `seconds`, handed out by AppKit: first to the monitors, then
  // to the view under the pointer.
  NSEvent* Step(CGScrollPhase phase, int right, int down, double seconds);
  // One step of a pinch, which makes the window larger by the share `wider`.
  void Pinch(CGGesturePhase phase, double wider);

  // What the drags did to the pointer.
  static bool hidden();
  static std::vector<gfx::PointF>& landings();

 private:
  NSWindow* __strong window_;
  NSPoint at_ = {};
  base::apple::ScopedObjCClassSwizzler pointer_;
  base::AutoReset<PipDragPointer::Screen> screen_;
};

}  // namespace tangent::control_test

#endif  // TANGENT_BROWSER_TEST_PIP_FINGERS_TEST_H_
