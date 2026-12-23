// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_frame_clock.h"

#include <stdlib.h>

#include <string_view>
#include <utility>

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/location.h"
#include "base/logging.h"
#include "base/task/bind_post_task.h"
#include "base/task/sequenced_task_runner.h"
#include "ui/display/mac/ca_display_link_mac.h"

namespace tangent {

namespace {

constexpr base::TimeDelta kFallbackInterval = base::Hertz(120);

// How long a bound display link may stay silent.
constexpr base::TimeDelta kSilentLink = base::Milliseconds(500);

// Clocks that hold a vsync source. UI thread.
int g_running_clocks = 0;

}  // namespace

struct TangentFrameClock::WakeRelay {
  scoped_refptr<base::SequencedTaskRunner> task_runner;
  base::WeakPtr<TangentFrameClock> clock;
};

TangentFrameClock::TangentFrameClock(
    base::RepeatingCallback<int64_t()> display_id,
    base::RepeatingCallback<TickResult()> tick)
    : display_id_(std::move(display_id)), tick_(std::move(tick)) {
  wake_relay_ = std::make_unique<WakeRelay>(
      base::SequencedTaskRunner::GetCurrentDefault(),
      weak_factory_.GetWeakPtr());
}

TangentFrameClock::~TangentFrameClock() {
  Stop();
}

// static
void TangentFrameClock::OnFrameWake(void* context) {
  const auto* relay = static_cast<const WakeRelay*>(context);
  relay->task_runner->PostTask(
      FROM_HERE,
      base::BindOnce(&TangentFrameClock::RequestFrame, relay->clock));
}

// static
bool TangentFrameClock::AnyRunning() {
  return g_running_clocks > 0;
}

void TangentFrameClock::Start() {
  Apply(policy_.Start(base::TimeTicks::Now()));
}

void TangentFrameClock::Stop() {
  Apply(policy_.Stop());
}

void TangentFrameClock::RequestFrame() {
  Apply(policy_.OnDemand(base::TimeTicks::Now()));
}

void TangentFrameClock::SetVisible(bool visible) {
  Apply(policy_.OnVisibilityChanged(visible, base::TimeTicks::Now()));
}

void TangentFrameClock::PresentInitialFrame() {
  Apply(policy_.OnInitialShow(base::TimeTicks::Now()));
}

void TangentFrameClock::Apply(const FrameClockPolicy::Effects& effects) {
  if (counted_running_ != effects.wants_vsync) {
    counted_running_ = effects.wants_vsync;
    g_running_clocks += counted_running_ ? 1 : -1;
  }
  if (effects.wants_vsync) {
    if (!vsync_callback_ && !frame_timer_.IsRunning()) {
      BindVSyncSource();
    }
  } else {
    ReleaseVSyncSource();
  }
  if (effects.wake_after) {
    wake_timer_.Start(FROM_HERE, *effects.wake_after, this,
                      &TangentFrameClock::OnWakeTimer);
  } else {
    wake_timer_.Stop();
  }
  if (effects.run_tick) {
    RunTick();
  }
}

void TangentFrameClock::RunTick() {
  // Follow the window's display: re-resolve it about once a second (cheap;
  // a display change mid-animation costs at most that long of the old
  // cadence) and re-arm the clock when it moved.
  if (++ticks_since_display_check_ >= 120) {
    ticks_since_display_check_ = 0;
    BindVSyncSource();
  }
  ++ticks_run_;
  const base::WeakPtr<TangentFrameClock> self = weak_factory_.GetWeakPtr();
  const TickResult result = tick_.Run();
  if (self) {
    Apply(policy_.OnTickFinished(result, base::TimeTicks::Now()));
  }
}

void TangentFrameClock::OnVSync(ui::VSyncParamsMac params) {
  ++vsyncs_;
  base::TimeDelta interval =
      params.callback_times_valid
          ? params.callback_interval
          : (display_link_ ? display_link_->GetRefreshInterval()
                           : kFallbackInterval);
  if (interval <= base::TimeDelta()) {
    interval = kFallbackInterval;
  }
  // DisplayLink posts to the browser sequence. A slow present can leave
  // many callbacks queued. Their delivery times are fresh, their frames
  // are not. Drain those callbacks without drawing over navigation/input.
  const auto now = base::TimeTicks::Now();
  if (params.callback_times_valid && !params.callback_timebase.is_null() &&
      now - params.callback_timebase > interval * 2) {
    return;
  }
  policy_.set_min_frame_interval(interval);
  Apply(policy_.OnVSync(now, interval));
}

void TangentFrameClock::OnFallbackTimer() {
  Apply(policy_.OnVSync(base::TimeTicks::Now(), kFallbackInterval));
}

void TangentFrameClock::OnWakeTimer() {
  Apply(policy_.OnWakeTimer(base::TimeTicks::Now()));
}

void TangentFrameClock::BindVSyncSource() {
  const int64_t display_id = display_id_.Run();
  if (display_id != display::kInvalidDisplayId &&
      display_id == display_link_display_id_ && vsync_callback_) {
    return;
  }
  vsync_callback_.reset();
  display_link_.reset();
  display_link_display_id_ = display_id;
  // TANGENT_FRAME_CLOCK=timer uses a free-running 120Hz timer instead, to
  // compare the two.
  const char* clock_override = getenv("TANGENT_FRAME_CLOCK");
  const bool force_timer =
      clock_override && std::string_view(clock_override) == "timer";
  if (display_id != display::kInvalidDisplayId && !force_timer) {
    // Not DisplayLinkMac's own choice. That is CVDisplayLink unless a field
    // trial says otherwise, and Tangent has none. macOS deprecates it, and
    // its thread has crashed inside CoreVideo as windows opened and closed.
    display_link_ = ui::CADisplayLinkMac::GetForDisplay(display_id);
  }
  if (display_link_) {
    // Once per vsync of the window's own display, for as long as the callback
    // object lives. The link calls from this thread's run loop, also inside
    // AppKit's tracking loops, so the frame is posted: it must not run within
    // the host call that opened a menu, nor release the link from under it.
    vsync_callback_ = display_link_->RegisterCallback(
        base::BindPostTaskToCurrentDefault(base::BindRepeating(
            [](base::WeakPtr<TangentFrameClock> self,
               ui::VSyncParamsMac params) {
              // One posted before the link was released comes too late.
              if (self && self->vsync_callback_) {
                self->OnVSync(params);
              }
            },
            weak_factory_.GetWeakPtr())));
  }
  if (vsync_callback_) {
    frame_timer_.Stop();
    vsyncs_at_link_check_ = vsyncs_;
    link_check_.Start(FROM_HERE, kSilentLink, this,
                      &TangentFrameClock::CheckLink);
    policy_.set_min_frame_interval(display_link_->GetRefreshInterval());
    VLOG(1) << "TangentBrowserView: frame clock = display link, display "
            << display_id << " interval "
            << display_link_->GetRefreshInterval().InMicroseconds() << "us";
  } else if (!frame_timer_.IsRunning()) {
    LOG(WARNING) << "TangentBrowserView: no display link for display "
                 << display_id << "; frame clock = 120Hz timer";
    policy_.set_min_frame_interval(kFallbackInterval);
    frame_timer_.Start(FROM_HERE, kFallbackInterval, this,
                       &TangentFrameClock::OnFallbackTimer);
  }
}

void TangentFrameClock::CheckLink() {
  if (vsyncs_ != vsyncs_at_link_check_) {
    vsyncs_at_link_check_ = vsyncs_;
    return;
  }
  ReleaseVSyncSource();
  BindVSyncSource();
}

void TangentFrameClock::SilenceLinkForTesting() {
  vsync_callback_ = display_link_->RegisterCallback(base::DoNothing());
}

void TangentFrameClock::ReleaseVSyncSource() {
  frame_timer_.Stop();
  link_check_.Stop();
  vsync_callback_.reset();
  display_link_.reset();
  display_link_display_id_ = display::kInvalidDisplayId;
}

}  // namespace tangent
