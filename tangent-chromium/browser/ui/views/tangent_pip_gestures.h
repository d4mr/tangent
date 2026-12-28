// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_PIP_GESTURES_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_PIP_GESTURES_H_

#import <AppKit/AppKit.h>

#include <optional>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/scoped_observation.h"
#include "base/time/time.h"
#include "content/public/browser/render_widget_host.h"
#include "content/public/browser/render_widget_host_observer.h"
#include "tangent/browser/ui/views/tangent_pip_drag.h"
#include "ui/gfx/geometry/point.h"
#include "ui/gfx/geometry/vector2d_f.h"

namespace tangent {

class PipMotion;

// A picture-in-picture window that two fingers move and a pinch resizes.
// Points are from its top left.
class PipGestureWindow {
 public:
  virtual NSWindow* PipWindow() = 0;
  virtual PipMotion& Motion() = 0;
  // Something at `point` has its own use for the fingers.
  virtual bool KeepsFingersAt(const gfx::Point& point) = 0;
  // The page at `point`, which scrolls first if it can. Null for none.
  virtual content::RenderWidgetHost* PageAt(const gfx::Point& point) = 0;
  // Calls Motion().BeginPinch().
  virtual void BeginPinch() = 0;
  virtual void Moved() = 0;

 protected:
  virtual ~PipGestureWindow() = default;
};

// Turns the trackpad's events into the window's motion.
class PipGestures : public content::RenderWidgetHost::InputEventObserver,
                    public content::RenderWidgetHostObserver {
 public:
  explicit PipGestures(PipGestureWindow* window);
  PipGestures(const PipGestures&) = delete;
  PipGestures& operator=(const PipGestures&) = delete;
  ~PipGestures() override;

 private:
  // Whose the fingers are. The page is asked by letting it have the events
  // until it says whether they scrolled anything.
  enum class Drag { kNone, kAskingPage, kWindow };

  // Whether the event was the window's and goes no further. Events come from
  // this app, and during a gesture also from others: the window slides out
  // from under the pointer, and the fingers then scroll what is below it.
  bool Handle(NSEvent* event, bool is_local);
  bool HandlePinch(NSEvent* event, bool is_local);
  bool HandleScroll(NSEvent* event, bool is_local);
  // The point in the window where a gesture may start.
  std::optional<gfx::Point> StartOf(NSEvent* event);
  // macOS cancels a gesture for the window that slid away. It goes on.
  bool OnlyLeftWindow(NSEvent* event);

  gfx::Vector2dF StepOf(NSEvent* event);
  void Move(const gfx::Vector2dF& step);
  void StartDrag();
  void FinishDrag(bool swallow_momentum);
  void StopDrag(bool swallow_momentum);
  void StopPinch();
  void WatchOtherApps();
  void StopWatchingOtherApps();

  void AskPage(content::RenderWidgetHost* page);
  void StopAsking();
  // The page didn't scroll: it gets the end of its gesture, and the window
  // the way that the fingers have gone since.
  void TakeFromPage();

  // content::RenderWidgetHost::InputEventObserver:
  void OnInputEventAck(const content::RenderWidgetHost& page,
                       blink::mojom::InputEventResultSource source,
                       blink::mojom::InputEventResultState state,
                       const blink::WebInputEvent& event) override;
  // content::RenderWidgetHostObserver:
  void RenderWidgetHostDestroyed(content::RenderWidgetHost* page) override;

  const raw_ptr<PipGestureWindow> window_;
  id local_monitor_ = nil;
  id global_monitor_ = nil;
  Drag drag_ = Drag::kNone;
  bool pinching_ = false;
  bool swallow_momentum_ = false;
  PipDragPointer pointer_;
  PipDragSpeed speed_;

  base::ScopedObservation<content::RenderWidgetHost,
                          content::RenderWidgetHostObserver>
      page_{this};
  NSEvent* last_for_page_ = nil;
  gfx::Vector2dF waiting_;
  base::TimeTicks page_scrolled_;

  base::WeakPtrFactory<PipGestures> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_PIP_GESTURES_H_
