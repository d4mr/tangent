// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_FRAME_MONITOR_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_FRAME_MONITOR_H_

#include <cstdint>
#include <memory>

namespace tangent {

class TangentBrowserView;

// A window owns a monitor only while enabled. Count one submission per
// successful UI tick, even if both Secant surfaces drew.
class TangentFrameMonitor {
 public:
  static std::unique_ptr<TangentFrameMonitor> Attach(TangentBrowserView& view);
  virtual ~TangentFrameMonitor() = default;
  virtual void SetVisible(bool visible) = 0;
  void Submitted() { ++submissions_; }

 protected:
  uint64_t submissions_ = 0;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_FRAME_MONITOR_H_
