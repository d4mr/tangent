// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_frame_clock_policy.h"

#include <algorithm>

namespace tangent {

FrameClockPolicy::FrameClockPolicy() = default;
FrameClockPolicy::~FrameClockPolicy() = default;

FrameClockPolicy::Effects FrameClockPolicy::Current(
    base::TimeTicks now) const {
  Effects effects;
  effects.wants_vsync =
      state_ == State::kActive || state_ == State::kCoasting;
  if (state_ == State::kDelayedWake) {
    effects.wake_after = std::max(wake_at_ - now, base::TimeDelta());
  }
  return effects;
}

FrameClockPolicy::Effects FrameClockPolicy::BeginTick(base::TimeTicks now) {
  in_tick_ = true;
  demand_during_tick_ = false;
  last_tick_ = now;
  Effects effects = Current(now);
  effects.run_tick = true;
  return effects;
}

FrameClockPolicy::Effects FrameClockPolicy::Wake(base::TimeTicks now) {
  state_ = State::kActive;
  wake_at_ = base::TimeTicks();
  // Too soon after the last frame: the now-registered vsync serves it.
  if (in_tick_ ||
      (!last_tick_.is_null() && now - last_tick_ < min_frame_interval_)) {
    return Current(now);
  }
  return BeginTick(now);
}

FrameClockPolicy::Effects FrameClockPolicy::Start(base::TimeTicks now) {
  if (state_ == State::kStopped) {
    state_ = visible_ ? State::kActive : State::kOccluded;
  }
  return Current(now);
}

FrameClockPolicy::Effects FrameClockPolicy::Stop() {
  state_ = State::kStopped;
  wake_at_ = base::TimeTicks();
  demand_during_tick_ = false;
  return Effects();
}

FrameClockPolicy::Effects FrameClockPolicy::OnDemand(base::TimeTicks now) {
  if (in_tick_) {
    demand_during_tick_ = true;
    return Current(now);
  }
  switch (state_) {
    case State::kCoasting:
      // The vsync is live and in phase: the next one serves this.
      state_ = State::kActive;
      break;
    case State::kSleeping:
    case State::kDelayedWake:
      return Wake(now);
    case State::kStopped:
    case State::kActive:
    case State::kOccluded:
      // kOccluded needs no record: showing the window always runs a frame.
      break;
  }
  return Current(now);
}

FrameClockPolicy::Effects FrameClockPolicy::OnVSync(base::TimeTicks now,
                                                    base::TimeDelta interval) {
  // A nested run loop can deliver a vsync inside a frame.
  if (in_tick_) {
    return Current(now);
  }
  if (state_ == State::kCoasting) {
    if (!wake_at_.is_null() && now >= wake_at_) {
      state_ = State::kActive;
      wake_at_ = base::TimeTicks();
    } else if (now >= coast_until_) {
      state_ = wake_at_.is_null() ? State::kSleeping : State::kDelayedWake;
      return Current(now);
    } else {
      return Current(now);
    }
  }
  if (state_ != State::kActive) {
    return Current(now);
  }
  // Vsync callbacks queue up when this thread falls behind. Running every
  // one would starve the rest of the UI thread, so a callback within half an
  // interval of the last frame is the backlog draining.
  if (!last_tick_.is_null() && now - last_tick_ < interval / 2) {
    return Current(now);
  }
  return BeginTick(now);
}

FrameClockPolicy::Effects FrameClockPolicy::OnWakeTimer(base::TimeTicks now) {
  if (state_ != State::kDelayedWake || in_tick_) {
    return Current(now);
  }
  return Wake(now);
}

FrameClockPolicy::Effects FrameClockPolicy::OnVisibilityChanged(
    bool visible,
    base::TimeTicks now) {
  if (visible_ == visible) {
    return Current(now);
  }
  visible_ = visible;
  if (state_ == State::kStopped) {
    return Current(now);
  }
  if (!visible) {
    state_ = State::kOccluded;
    wake_at_ = base::TimeTicks();
    return Current(now);
  }
  return Wake(now);
}

FrameClockPolicy::Effects FrameClockPolicy::OnInitialShow(base::TimeTicks now) {
  if (state_ != State::kActive || in_tick_ || !last_tick_.is_null()) {
    return Current(now);
  }
  return BeginTick(now);
}

FrameClockPolicy::Effects FrameClockPolicy::OnTickFinished(
    const TickReport& report,
    base::TimeTicks now) {
  in_tick_ = false;
  const bool demand = report.wants_next_vsync || demand_during_tick_;
  demand_during_tick_ = false;
  if (!report.alive) {
    return Stop();
  }
  // Stopped or hidden during the frame. Showing the window runs a frame, so
  // no demand has to be carried across occlusion.
  if (state_ == State::kStopped || state_ == State::kOccluded) {
    return Current(now);
  }
  wake_at_ = report.wake_in_ms > 0
                 ? now + base::Milliseconds(report.wake_in_ms)
                 : base::TimeTicks();
  if (demand) {
    state_ = State::kActive;
  } else {
    state_ = State::kCoasting;
    coast_until_ = now + kCoastDuration;
  }
  return Current(now);
}

}  // namespace tangent
