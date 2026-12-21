// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_FRAME_CLOCK_POLICY_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_FRAME_CLOCK_POLICY_H_

#include <cstdint>
#include <optional>

#include "base/time/time.h"

namespace tangent {

// When a window's frame clock runs. Pure: time comes in as an argument, and
// every input returns what the clock must do, so each transition is testable
// with no display link.
//
//   kActive       vsync registered; every vsync runs a frame.
//   kCoasting     vsync stays registered for a moment after the last demand,
//                 so the next input lands on a live phase. A vsync here does
//                 no work at all: no Rust call, no Core Animation commit.
//   kSleeping     vsync released; only demand restarts it.
//   kDelayedWake  kSleeping with a timer for timed work.
//   kOccluded     the window is off screen; nothing runs until it is shown.
//   kStopped      not started, or the window died.
//
// Waking from sleep runs one frame immediately when a frame interval has
// passed since the last one, so idle costs no added input latency.
class FrameClockPolicy {
 public:
  enum class State {
    kStopped,
    kActive,
    kCoasting,
    kSleeping,
    kDelayedWake,
    kOccluded,
  };

  static constexpr base::TimeDelta kCoastDuration = base::Milliseconds(250);

  // What one frame did for the clock's purposes.
  struct TickReport {
    bool alive = true;
    bool wants_next_vsync = false;
    uint32_t wake_in_ms = 0;
  };

  // What the clock must do now, in this order: hold or release its vsync
  // source, arm or cancel the wake timer, then run one frame.
  struct Effects {
    bool wants_vsync = false;
    std::optional<base::TimeDelta> wake_after;
    bool run_tick = false;
  };

  FrameClockPolicy();
  ~FrameClockPolicy();

  Effects Start(base::TimeTicks now);
  Effects Stop();
  // Something needs a frame.
  Effects OnDemand(base::TimeTicks now);
  // `interval` is the display's refresh interval.
  Effects OnVSync(base::TimeTicks now, base::TimeDelta interval);
  Effects OnWakeTimer(base::TimeTicks now);
  Effects OnVisibilityChanged(bool visible, base::TimeTicks now);
  // First window show: ticks immediately when active and no frame has run yet
  // so a newly shown window presents chrome before the first vsync callback.
  Effects OnInitialShow(base::TimeTicks now);
  // Must follow every Effects with `run_tick`. Never itself asks for a tick.
  Effects OnTickFinished(const TickReport& report, base::TimeTicks now);

  void set_min_frame_interval(base::TimeDelta interval) {
    min_frame_interval_ = interval;
  }
  State state() const { return state_; }

 private:
  Effects Current(base::TimeTicks now) const;
  // Leaves sleep or occlusion, ticking now if an interval has passed.
  Effects Wake(base::TimeTicks now);
  Effects BeginTick(base::TimeTicks now);

  State state_ = State::kStopped;
  bool visible_ = true;
  bool in_tick_ = false;
  // Demand that arrived during a frame, which that frame may have missed.
  bool demand_during_tick_ = false;
  base::TimeTicks last_tick_;
  base::TimeTicks coast_until_;
  // When timed work is due; null for none.
  base::TimeTicks wake_at_;
  base::TimeDelta min_frame_interval_ = base::Hertz(120);
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_FRAME_CLOCK_POLICY_H_
