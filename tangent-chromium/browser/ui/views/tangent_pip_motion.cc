// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_pip_motion.h"

#include <algorithm>
#include <cmath>

#include "ui/display/display.h"
#include "ui/display/screen.h"
#include "ui/gfx/geometry/point_conversions.h"
#include "ui/views/widget/widget.h"

namespace tangent {

PipMotion::PipMotion(views::Widget* window) : window_(window) {}
PipMotion::~PipMotion() = default;

void PipMotion::BeginMove() {
  origin_ = gfx::PointF(window_->GetWindowBoundsInScreen().origin());
}

void PipMotion::EndMove() {
  origin_.reset();
}

void PipMotion::MoveBy(float dx, float dy) {
  if (dx == 0 && dy == 0) {
    return;
  }
  if (!origin_) {
    BeginMove();
  }
  const gfx::Rect current = window_->GetWindowBoundsInScreen();
  origin_->Offset(dx, dy);
  gfx::Rect proposed(gfx::ToRoundedPoint(*origin_), current.size());
  const gfx::Rect area = display::Screen::Get()
                             ->GetDisplayNearestPoint(proposed.CenterPoint())
                             .work_area();
  if (!area.IsEmpty()) {
    // An edge with a screen beyond it is open.
    bool left = false, right = false, above = false, below = false;
    for (const auto& display : display::Screen::Get()->GetAllDisplays()) {
      const gfx::Rect other = display.work_area();
      left |= other.x() < area.x();
      right |= other.right() > area.right();
      above |= other.y() < area.y();
      below |= other.bottom() > area.bottom();
    }
    const auto keep = [](float at, int from, int to, bool open_before,
                         bool open_after) {
      if (!open_after) {
        at = std::min(at, static_cast<float>(to));
      }
      return open_before ? at : std::max(at, static_cast<float>(from));
    };
    origin_->SetPoint(keep(origin_->x(), area.x(),
                           area.right() - current.width(), left, right),
                      keep(origin_->y(), area.y(),
                           area.bottom() - current.height(), above, below));
    proposed.set_origin(gfx::ToRoundedPoint(*origin_));
  }
  if (proposed.origin() != current.origin()) {
    window_->SetBounds(proposed);
  }
}

void PipMotion::BeginPinch(const gfx::Size& min,
                           const gfx::Size& max,
                           const gfx::SizeF& shape) {
  pinch_from_ = window_->GetWindowBoundsInScreen();
  min_ = min;
  max_ = max;
  aspect_ = shape.width() / std::max(1.0f, shape.height());
  scale_ = 1;
}

void PipMotion::Pinch(float magnification) {
  if (pinch_from_.IsEmpty() || aspect_ <= 0 || magnification == 0) {
    return;
  }
  const float from = pinch_from_.width();
  const float min = std::max<float>(min_.width(), min_.height() * aspect_);
  const float max =
      std::max(min, std::min<float>(max_.width(), max_.height() * aspect_));
  scale_ = std::clamp(scale_ * std::clamp(1 + magnification, 0.5f, 2.0f),
                      min / from, max / from);
  const int width = std::max<int>(min_.width(), std::lround(from * scale_));
  const int height = std::max<int>(min_.height(), std::lround(width / aspect_));
  const gfx::Point center = pinch_from_.CenterPoint();
  gfx::Rect proposed(center.x() - width / 2, center.y() - height / 2, width,
                     height);
  const gfx::Rect area = window_->GetWorkAreaBoundsInScreen();
  if (!area.IsEmpty()) {
    proposed.AdjustToFit(area);
  }
  window_->SetBounds(proposed);
}

}  // namespace tangent
