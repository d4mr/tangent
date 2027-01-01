// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_PIP_MOTION_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_PIP_MOTION_H_

#include <optional>

#include "base/memory/raw_ptr.h"
#include "ui/gfx/geometry/point_f.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/gfx/geometry/size.h"
#include "ui/gfx/geometry/size_f.h"

namespace views {
class Widget;
}

namespace tangent {

// Where two fingers take a picture-in-picture window, and the size a pinch
// gives it. The video's window and a page's (Google Meet) both move by this.
class PipMotion {
 public:
  explicit PipMotion(views::Widget* window);
  PipMotion(const PipMotion&) = delete;
  PipMotion& operator=(const PipMotion&) = delete;
  ~PipMotion();

  // Between the two, steps smaller than a point add up.
  void BeginMove();
  void EndMove();
  // The window stays on the screens.
  void MoveBy(float dx, float dy);

  // The window keeps `shape`, width to height, between `min` and `max`.
  void BeginPinch(const gfx::Size& min,
                  const gfx::Size& max,
                  const gfx::SizeF& shape);
  void Pinch(float magnification);

 private:
  const raw_ptr<views::Widget> window_;
  std::optional<gfx::PointF> origin_;
  gfx::Rect pinch_from_;
  gfx::Size min_;
  gfx::Size max_;
  float aspect_ = 1;
  float scale_ = 1;
};

// Whether this Mac's scrolling follows the fingers.
bool IsNaturalScrollDirectionEnabled();

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_PIP_MOTION_H_
