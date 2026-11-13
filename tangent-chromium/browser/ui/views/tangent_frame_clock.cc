// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_frame_clock.h"

#include <stdlib.h>

#include <string_view>
#include <utility>

#include "base/functional/bind.h"
#include "base/logging.h"

namespace tangent {

TangentFrameClock::TangentFrameClock(
    base::RepeatingCallback<int64_t()> display_id,
    base::RepeatingClosure tick)
    : display_id_(std::move(display_id)), tick_(std::move(tick)) {}

TangentFrameClock::~TangentFrameClock() {
  Stop();
}

void TangentFrameClock::Start() {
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
    display_link_ = ui::DisplayLinkMac::GetForDisplay(display_id);
  }
  if (display_link_) {
    // The callback is delivered on THIS thread (VSyncCallbackMac posts from
    // the display-link thread to the registering sequence), once per vsync
    // of the window's own display, for as long as the callback object lives.
    vsync_callback_ = display_link_->RegisterCallback(base::BindRepeating(
        [](base::WeakPtr<TangentFrameClock> self, ui::VSyncParamsMac params) {
          if (self) {
            self->OnVSync(params);
          }
        },
        weak_factory_.GetWeakPtr()));
  }
  if (vsync_callback_) {
    frame_timer_.Stop();
    VLOG(1) << "TangentBrowserView: frame clock = display link, display "
            << display_id << " interval "
            << display_link_->GetRefreshInterval().InMicroseconds() << "us";
  } else if (!frame_timer_.IsRunning()) {
    LOG(WARNING) << "TangentBrowserView: no display link for display "
                 << display_id << "; frame clock = 120Hz timer";
    frame_timer_.Start(FROM_HERE, base::Hertz(120), this,
                       &TangentFrameClock::Tick);
  }
}

void TangentFrameClock::Stop() {
  frame_timer_.Stop();
  vsync_callback_.reset();
  display_link_.reset();
}

void TangentFrameClock::OnVSync(ui::VSyncParamsMac params) {
  const base::TimeTicks now = base::TimeTicks::Now();
  base::TimeDelta interval = params.callback_times_valid
                                 ? params.callback_interval
                                 : (display_link_ ? display_link_->GetRefreshInterval()
                                                  : base::Hertz(120));
  if (interval <= base::TimeDelta()) {
    interval = base::Hertz(120);
  }
  // One frame per backlog (see last_vsync_frame_).
  if (!last_vsync_frame_.is_null() && now - last_vsync_frame_ < interval / 2) {
    return;
  }
  last_vsync_frame_ = now;
  Tick();
}

void TangentFrameClock::Tick() {
  // Follow the window's display: re-resolve it about once a second (cheap;
  // a display change mid-animation costs at most that long of the old
  // cadence) and re-arm the clock when it moved.
  if (++ticks_since_display_check_ >= 120) {
    ticks_since_display_check_ = 0;
    Start();
  }
  tick_.Run();
}

}  // namespace tangent
