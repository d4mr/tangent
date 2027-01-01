// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_pip_gestures.h"

#include <cmath>

#include "base/apple/scoped_cftyperef.h"
#include "base/functional/bind.h"
#include "base/task/sequenced_task_runner.h"
#include "content/public/browser/render_widget_host_view.h"
#include "tangent/browser/ui/views/tangent_pip_motion.h"
#include "third_party/blink/public/common/input/web_gesture_event.h"
#include "third_party/blink/public/mojom/input/input_event_result.mojom-shared.h"

namespace tangent {

namespace {

constexpr NSEventMask kEvents = NSEventMaskScrollWheel | NSEventMaskMagnify;

// After a page scrolled, more fingers at its end are for the page as well: a
// chat flicked to its last message must not send the window away.
constexpr base::TimeDelta kPageKeepsFingers = base::Seconds(1);

}  // namespace

PipGestures::PipGestures(PipGestureWindow* window) : window_(window) {
  base::WeakPtr<PipGestures> weak = weak_factory_.GetWeakPtr();
  local_monitor_ = [NSEvent
      addLocalMonitorForEventsMatchingMask:kEvents
                                   handler:^NSEvent*(NSEvent* event) {
                                     return weak && weak->Handle(event, true)
                                                ? nil
                                                : event;
                                   }];
}

PipGestures::~PipGestures() {
  StopAsking();
  [NSEvent removeMonitor:local_monitor_];
  if (global_monitor_) {
    [NSEvent removeMonitor:global_monitor_];
  }
}

bool IsNaturalScrollDirectionEnabled() {
  id value = [NSUserDefaults.standardUserDefaults
      objectForKey:@"com.apple.swipescrolldirection"];
  return value ? [value boolValue] : true;
}

void PipGestures::WatchOtherApps() {
  if (global_monitor_) {
    return;
  }
  base::WeakPtr<PipGestures> weak = weak_factory_.GetWeakPtr();
  global_monitor_ =
      [NSEvent addGlobalMonitorForEventsMatchingMask:kEvents
                                             handler:^(NSEvent* event) {
                                               if (weak) {
                                                 weak->Handle(event, false);
                                               }
                                             }];
}

void PipGestures::StopWatchingOtherApps() {
  if (global_monitor_ && drag_ != Drag::kWindow && !pinching_) {
    [NSEvent removeMonitor:global_monitor_];
    global_monitor_ = nil;
  }
}

bool PipGestures::Handle(NSEvent* event, bool is_local) {
  if (!window_->PipWindow().visible) {
    StopAsking();
    if (drag_ == Drag::kWindow) {
      StopDrag(false);
    }
    if (pinching_) {
      StopPinch();
    }
    return false;
  }
  return event.type == NSEventTypeMagnify ? HandlePinch(event, is_local)
                                          : HandleScroll(event, is_local);
}

std::optional<gfx::Point> PipGestures::StartOf(NSEvent* event) {
  NSWindow* window = window_->PipWindow();
  const NSPoint at = NSEvent.mouseLocation;
  const NSRect frame = window.frame;
  // A bubble over the window has the fingers to itself.
  if (!NSPointInRect(at, frame) || (event.window && event.window != window)) {
    return std::nullopt;
  }
  const gfx::Point point(static_cast<int>(at.x - NSMinX(frame)),
                         static_cast<int>(NSMaxY(frame) - at.y));
  if (window_->KeepsFingersAt(point)) {
    return std::nullopt;
  }
  return point;
}

bool PipGestures::OnlyLeftWindow(NSEvent* event) {
  NSWindow* window = window_->PipWindow();
  return event.window == window &&
         !NSPointInRect(NSEvent.mouseLocation, window.frame);
}

bool PipGestures::HandlePinch(NSEvent* event, bool is_local) {
  const NSEventPhase phase = event.phase;
  if (pinching_) {
    if (phase == NSEventPhaseEnded ||
        (phase == NSEventPhaseCancelled && !OnlyLeftWindow(event))) {
      StopPinch();
      return true;
    }
    if (phase == NSEventPhaseCancelled) {
      return true;
    }
  } else {
    if (!is_local ||
        (phase != NSEventPhaseBegan && phase != NSEventPhaseChanged) ||
        !StartOf(event)) {
      return false;
    }
    StopAsking();
    pinching_ = true;
    window_->BeginPinch();
    WatchOtherApps();
  }
  window_->Motion().Pinch(event.magnification);
  window_->Moved();
  return true;
}

void PipGestures::StopPinch() {
  pinching_ = false;
  StopWatchingOtherApps();
}

gfx::Vector2dF PipGestures::StepOf(NSEvent* event) {
  // The way the fingers went, whatever way pages scroll. AppKit's step is for
  // scrolling; the speed makes it the pointer's.
  const float way = event.directionInvertedFromDevice ? 1 : -1;
  gfx::Vector2dF step(event.scrollingDeltaX * way, event.scrollingDeltaY * way);
  step.Scale(speed_.GainFor(std::hypot(step.x(), step.y()), event.timestamp));
  return step;
}

void PipGestures::Move(const gfx::Vector2dF& step) {
  window_->Motion().MoveBy(step.x(), step.y());
  window_->Moved();
}

bool PipGestures::HandleScroll(NSEvent* event, bool is_local) {
  if (!event.hasPreciseScrollingDeltas) {
    return false;
  }
  const NSEventPhase phase = event.phase;
  const NSEventPhase momentum = event.momentumPhase;
  const bool momentum_over =
      momentum == NSEventPhaseEnded || momentum == NSEventPhaseCancelled;

  if (drag_ == Drag::kWindow) {
    // Until the fingers lift, wherever the pointer is.
    if (phase == NSEventPhaseEnded ||
        (phase == NSEventPhaseCancelled && !OnlyLeftWindow(event))) {
      FinishDrag(/*swallow_momentum=*/true);
      return true;
    }
    if (phase == NSEventPhaseCancelled) {
      return true;
    }
    if (phase == NSEventPhaseNone && momentum != NSEventPhaseNone) {
      FinishDrag(!momentum_over);
      return true;
    }
    if (phase == NSEventPhaseNone) {
      return false;
    }
    Move(StepOf(event));
    return true;
  }

  // What is under the pointer now must not run on with the momentum.
  if (swallow_momentum_) {
    const bool running_on = momentum != NSEventPhaseNone &&
                            phase != NSEventPhaseBegan &&
                            phase != NSEventPhaseMayBegin;
    swallow_momentum_ = running_on && !momentum_over;
    if (running_on) {
      return is_local;
    }
  }

  if (!is_local || pinching_) {
    return false;
  }
  if (drag_ == Drag::kAskingPage && phase == NSEventPhaseChanged) {
    last_for_page_ = event;
    waiting_ += StepOf(event);
    return false;
  }
  StopAsking();
  if (phase != NSEventPhaseMayBegin && phase != NSEventPhaseBegan &&
      phase != NSEventPhaseChanged) {
    return false;
  }
  const std::optional<gfx::Point> start = StartOf(event);
  if (!start) {
    return false;
  }
  content::RenderWidgetHost* page = window_->PageAt(*start);
  if (phase == NSEventPhaseMayBegin) {
    return !page;
  }
  if (page) {
    // Later in a gesture the page has had its say.
    if (phase == NSEventPhaseBegan) {
      speed_ = PipDragSpeed::OfThisMac();
      AskPage(page);
      last_for_page_ = event;
      waiting_ = StepOf(event);
    }
    return false;
  }
  speed_ = PipDragSpeed::OfThisMac();
  StartDrag();
  Move(StepOf(event));
  return true;
}

void PipGestures::StartDrag() {
  drag_ = Drag::kWindow;
  swallow_momentum_ = false;
  pointer_.Hide(window_->PipWindow());
  window_->Motion().BeginMove();
  WatchOtherApps();
}

void PipGestures::FinishDrag(bool swallow_momentum) {
  pointer_.LandOn(window_->PipWindow().frame,
                  NSMaxY(NSScreen.screens.firstObject.frame));
  StopDrag(swallow_momentum);
}

void PipGestures::StopDrag(bool swallow_momentum) {
  drag_ = Drag::kNone;
  swallow_momentum_ = swallow_momentum;
  pointer_.Show();
  window_->Motion().EndMove();
  StopWatchingOtherApps();
}

void PipGestures::AskPage(content::RenderWidgetHost* page) {
  drag_ = Drag::kAskingPage;
  page_.Observe(page);
  page->AddInputEventObserver(this);
}

void PipGestures::StopAsking() {
  if (drag_ == Drag::kAskingPage) {
    drag_ = Drag::kNone;
    page_.GetSource()->RemoveInputEventObserver(this);
    page_.Reset();
    last_for_page_ = nil;
  }
}

void PipGestures::OnInputEventAck(const content::RenderWidgetHost& page,
                                  blink::mojom::InputEventResultSource source,
                                  blink::mojom::InputEventResultState state,
                                  const blink::WebInputEvent& event) {
  if (event.GetType() != blink::WebInputEvent::Type::kGestureScrollUpdate) {
    return;
  }
  const base::TimeTicks now = base::TimeTicks::Now();
  if (state == blink::mojom::InputEventResultState::kConsumed ||
      now - page_scrolled_ < kPageKeepsFingers) {
    page_scrolled_ = now;
    StopAsking();
  } else {
    // Not from within the page's own handling of the event.
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(&PipGestures::TakeFromPage, weak_factory_.GetWeakPtr()));
  }
}

void PipGestures::RenderWidgetHostDestroyed(content::RenderWidgetHost* page) {
  StopAsking();
}

void PipGestures::TakeFromPage() {
  if (drag_ != Drag::kAskingPage || !window_->PipWindow().visible) {
    return;
  }
  NSEvent* last = last_for_page_;
  content::RenderWidgetHostView* view = page_.GetSource()->GetView();
  StopAsking();
  StartDrag();
  Move(waiting_);
  if (!view) {
    return;
  }
  base::apple::ScopedCFTypeRef<CGEventRef> end(CGEventCreateCopy(last.CGEvent));
  for (CGEventField field :
       {kCGScrollWheelEventDeltaAxis1, kCGScrollWheelEventDeltaAxis2,
        kCGScrollWheelEventPointDeltaAxis1, kCGScrollWheelEventPointDeltaAxis2,
        kCGScrollWheelEventFixedPtDeltaAxis1,
        kCGScrollWheelEventFixedPtDeltaAxis2}) {
    CGEventSetIntegerValueField(end.get(), field, 0);
  }
  CGEventSetIntegerValueField(end.get(), kCGScrollWheelEventScrollPhase,
                              kCGScrollPhaseEnded);
  [view->GetNativeView().GetNativeNSView()
      scrollWheel:[NSEvent eventWithCGEvent:end.get()]];
}

}  // namespace tangent
