// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_FRAME_CLOCK_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_FRAME_CLOCK_H_

#include <cstdint>
#include <memory>

#include "base/functional/callback.h"
#include "base/memory/scoped_refptr.h"
#include "base/memory/weak_ptr.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "ui/display/display.h"
#include "ui/display/mac/display_link_mac.h"

namespace tangent {

// GPUI redraws only when ticked; Chromium owns the cadence. The cadence is the
// DISPLAY's: a CVDisplayLink callback on this thread at vsync phase
// (ui::DisplayLinkMac; peek.md) -- a free-running 120Hz timer beat against the
// panel's refresh and delivered two ticks to one refresh and none to the next.
// The timer remains only as the fallback when no display link can be had for
// the window's display.
//
// One per TangentBrowserView. `display_id` names the window's current
// display (display::kInvalidDisplayId when it has none); `tick` drives one
// frame. The clock re-checks the display about once a second and follows a
// window dragged to another monitor.
class TangentFrameClock {
 public:
  TangentFrameClock(base::RepeatingCallback<int64_t()> display_id,
                    base::RepeatingClosure tick);
  TangentFrameClock(const TangentFrameClock&) = delete;
  TangentFrameClock& operator=(const TangentFrameClock&) = delete;
  ~TangentFrameClock();

  // (Re)arm for the window's current display: the display link when
  // available, else the 120Hz timer. A no-op while already bound to it.
  void Start();
  // Stops every tick; Start() re-arms.
  void Stop();

 private:
  void OnVSync(ui::VSyncParamsMac params);
  void Tick();

  const base::RepeatingCallback<int64_t()> display_id_;
  const base::RepeatingClosure tick_;
  base::RepeatingTimer frame_timer_;
  scoped_refptr<ui::DisplayLinkMac> display_link_;
  std::unique_ptr<ui::VSyncCallbackMac> vsync_callback_;
  int64_t display_link_display_id_ = display::kInvalidDisplayId;
  // Ticks since the display link's display was last re-checked against the
  // window's (a window dragged to another monitor must follow ITS vsync).
  uint32_t ticks_since_display_check_ = 0;
  base::TimeTicks last_vsync_frame_;
  base::WeakPtrFactory<TangentFrameClock> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_FRAME_CLOCK_H_
