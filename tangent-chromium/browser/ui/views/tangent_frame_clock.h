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
#include "tangent/browser/ui/views/tangent_frame_clock_policy.h"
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
// The clock runs on demand (FrameClockPolicy): an idle or occluded window
// holds no display link and runs no frames.
//
// One per TangentBrowserView. `display_id` names the window's current
// display (display::kInvalidDisplayId when it has none); `tick` drives one
// frame and reports what it still needs. While ticking, the clock re-checks
// the display about once a second and follows a window dragged to another
// monitor; a clock waking from sleep resolves it afresh.
class TangentFrameClock {
 public:
  using TickResult = FrameClockPolicy::TickReport;

  TangentFrameClock(base::RepeatingCallback<int64_t()> display_id,
                    base::RepeatingCallback<TickResult()> tick);
  TangentFrameClock(const TangentFrameClock&) = delete;
  TangentFrameClock& operator=(const TangentFrameClock&) = delete;
  ~TangentFrameClock();

  // Begins running. A no-op while already running.
  void Start();
  // Stops every tick; Start() re-arms.
  void Stop();

  // Something needs a frame. UI thread.
  void RequestFrame();
  // Whether any window draws now or did a moment ago. Long work that can wait
  // (a spare browser) waits for this to end.
  static bool AnyRunning();
  // The window went on or off screen.
  void SetVisible(bool visible);
  // Runs the first frame immediately on initial Show() if active and no frame
  // has run yet; no-op once a frame has run or while occluded/stopped.
  void PresentInitialFrame();

  // The GPUI wake callback and its context, which live as long as this
  // clock. The callback may run on any thread: it only posts RequestFrame to
  // this one. Clear it on the GPUI side before destroying the clock.
  static void OnFrameWake(void* context);
  void* frame_wake_context() { return wake_relay_.get(); }

  // Browser-test receipts: the policy state and how many frames really ran.
  FrameClockPolicy::State state_for_testing() const { return policy_.state(); }
  uint64_t ticks_for_testing() const { return ticks_run_; }
  // The bound link goes silent, as one might after sleep or a display change.
  void SilenceLinkForTesting();

 private:
  struct WakeRelay;

  void Apply(const FrameClockPolicy::Effects& effects);
  void RunTick();
  void OnVSync(ui::VSyncParamsMac params);
  void OnFallbackTimer();
  void OnWakeTimer();
  // Binds a vsync source for the window's current display, unless already
  // bound to it.
  void BindVSyncSource();
  void ReleaseVSyncSource();
  // Takes a fresh link when the bound one has gone silent. A clock waiting
  // for vsync has no other way to run, and its window would stand still.
  void CheckLink();

  const base::RepeatingCallback<int64_t()> display_id_;
  const base::RepeatingCallback<TickResult()> tick_;
  FrameClockPolicy policy_;
  base::RepeatingTimer frame_timer_;
  base::OneShotTimer wake_timer_;
  // Runs only while a link is bound.
  base::RepeatingTimer link_check_;
  uint64_t vsyncs_ = 0;
  uint64_t vsyncs_at_link_check_ = 0;
  scoped_refptr<ui::DisplayLinkMac> display_link_;
  std::unique_ptr<ui::VSyncCallbackMac> vsync_callback_;
  int64_t display_link_display_id_ = display::kInvalidDisplayId;
  // Frames since the display link's display was last re-checked against the
  // window's (a window dragged to another monitor must follow ITS vsync).
  uint32_t ticks_since_display_check_ = 0;
  uint64_t ticks_run_ = 0;
  // Counted in AnyRunning.
  bool counted_running_ = false;
  std::unique_ptr<WakeRelay> wake_relay_;
  base::WeakPtrFactory<TangentFrameClock> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_FRAME_CLOCK_H_
