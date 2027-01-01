// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/chrome_control_test.h"

#include <dlfcn.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <initializer_list>
#include <optional>
#include <tuple>
#include <utility>

#include "base/check.h"
#include "base/logging.h"
#include "base/run_loop.h"
#include "base/strings/sys_string_conversions.h"
#include "base/task/single_thread_task_runner.h"
#include "base/test/run_until.h"
#include "base/time/time.h"
#include "chrome/app/chrome_command_ids.h"
#include "chrome/browser/ui/browser_commands.h"
#include "content/public/test/browser_test_utils.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_keyboard_panes.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/base/ime/input_method.h"
#include "ui/events/event.h"
#include "ui/views/focus/focus_manager.h"
#include "ui/views/widget/widget.h"

// The clock of the tests has the real one (fast_clock.mm). Without it, time is
// real and nothing stops it.
extern "C" __attribute__((weak)) void StopTestClock(bool stop) {}

namespace tangent::control_test {
namespace {
NSEvent* Mouse(NSWindow* window, NSPoint point, NSEventType type) {
  return [NSEvent mouseEventWithType:type
                            location:point
                       modifierFlags:0
                           timestamp:NSProcessInfo.processInfo.systemUptime
                        windowNumber:window.windowNumber
                             context:nil
                         eventNumber:1
                          clickCount:type == NSEventTypeMouseMoved ? 0 : 1
                            pressure:1];
}

NSView* Hit(NSWindow* window, NSPoint point) {
  return [window.contentView
      hitTest:[window.contentView.superview convertPoint:point fromView:nil]];
}

// What changed between two pictures, in pixels: in the control, around it, and
// along its lines and its top and bottom edge.
struct Paint {
  double scale = 0;
  int changed = 0, outside = 0, inner = 0, longest = 0;
  int first = 0, last = -1;
  int bright_top = 0, bright_bottom = 0;
  // A two-point antialias / scale fringe and a little grain are fine.
  bool spills() const { return outside > 4 * scale * scale; }
  bool reacts() const { return changed > 4 * scale * scale; }
};

// Compare on the captured pixel grid. Nothing if they can't be compared.
std::optional<Paint> Compare(NSBitmapImageRep* before,
                             NSBitmapImageRep* after,
                             NSRect frame,
                             const Target& target) {
  if (!before || !after || before.pixelsWide != after.pixelsWide ||
      before.pixelsHigh != after.pixelsHigh || before.bitsPerPixel != 32 ||
      after.bitsPerPixel != 32 || before.bitsPerSample != 8 ||
      after.bitsPerSample != 8) {
    return std::nullopt;
  }
  const double scale = before.pixelsWide / NSWidth(frame);
  const NSRect paint = target.paint;
  const NSRect guard = target.guard;
  Paint result{.scale = scale, .first = int(before.pixelsWide)};
  auto& [_, changed, outside, inner, longest, first, last, bright_top,
         bright_bottom] = result;
  for (int y = std::max(0, int((NSMaxY(frame) - NSMaxY(guard)) * scale));
       y < std::min<int>(before.pixelsHigh,
                         (NSMaxY(frame) - NSMinY(guard)) * scale);
       ++y) {
    std::array<NSUInteger, 5> a{}, b{};
    int line = 0;
    for (int x = std::max(0, int((NSMinX(guard) - NSMinX(frame)) * scale));
         x < std::min<int>(before.pixelsWide,
                           (NSMaxX(guard) - NSMinX(frame)) * scale);
         ++x) {
      NSPoint p = NSMakePoint(NSMinX(frame) + (x + 0.5) / scale,
                              NSMaxY(frame) - (y + 0.5) / scale);
      [before getPixel:a.data() atX:x y:y];
      [after getPixel:b.data() atX:x y:y];
      int diff = 0;
      for (size_t c = 0; c < 4; ++c) {
        diff = std::max(diff, std::abs(int(a[c]) - int(b[c])));
      }
      bool inside = NSPointInRect(p, paint);
      if (target.feedback == Feedback::kCircle) {
        inside = std::hypot(p.x - NSMidX(paint), p.y - NSMidY(paint)) <=
                 NSWidth(paint) / 2;
      }
      inner += inside;
      if (diff < 4) {
        continue;
      }
      if (!inside) {
        if (NSPointInRect(p, target.moving_sibling))
          continue;
        outside += target.feedback == Feedback::kCircle
                       ? std::hypot(p.x - NSMidX(paint), p.y - NSMidY(paint)) >
                             NSWidth(paint) / 2 + 1.
                       : !NSPointInRect(p, NSInsetRect(paint, -2, -2));
        continue;
      }
      // A moving gradient alone must never satisfy an outline check.
      if (target.feedback == Feedback::kOutline &&
          int(b[0]) + int(b[1]) + int(b[2]) >
              int(a[0]) + int(a[1]) + int(a[2]) + 90) {
        bright_top += p.y > NSMaxY(paint) - 2;
        bright_bottom += p.y < NSMinY(paint) + 2;
      }
      ++changed;
      first = std::min(first, x);
      last = std::max(last, x);
      if (p.y < NSMinY(paint) + NSHeight(paint) * 0.4) {
        ++line;
      }
    }
    longest = std::max(longest, line);
  }
  return result;
}

// Require feedback across the declared shape, not merely one changed pixel (or
// a focus ring around it).
void CheckPaint(NSBitmapImageRep* before,
                NSBitmapImageRep* after,
                NSRect frame,
                const Target& target,
                bool pressing) {
  SCOPED_TRACE(pressing ? "held" : "hover");
  const std::optional<Paint> compared = Compare(before, after, frame, target);
  ASSERT_TRUE(compared) << "two pictures that can't be compared";
  const auto& [scale, changed, outside, inner, longest, first, last,
               bright_top, bright_bottom] = *compared;
  const NSRect paint = target.paint;
  ASSERT_GT(inner, 0);
  EXPECT_FALSE(compared->spills())
      << "feedback spilled outside control, " << outside << " pixels";
  if (target.feedback == Feedback::kDisabled) {
    EXPECT_FALSE(compared->reacts())
        << "disabled control reacted, " << changed << " pixels";
    return;
  }
  if (target.feedback == Feedback::kUnderline) {
    EXPECT_LT(changed, inner * 0.55) << "rectangle over a text link";
    EXPECT_GT(changed, inner * 0.02);
    if (!pressing) {
      EXPECT_GT(longest, NSWidth(paint) * scale * 0.60) << "missing underline";
    }
  } else if (target.feedback == Feedback::kInk) {
    EXPECT_GT(changed, inner * 0.04);
    EXPECT_LT(changed, inner * 0.55);
  } else if (target.feedback == Feedback::kOutline && !pressing) {
    EXPECT_GT(std::min(bright_top, bright_bottom),
              NSWidth(paint) * scale * 0.50)
        << "missing hover outline";
  } else {
    EXPECT_GT(changed, inner * 0.4);
  }
  EXPECT_GT(last - first + 1, NSWidth(paint) * scale * 0.70)
      << "partial feedback";
}
// Keeps the pictures of a check that failed, where TANGENT_FAILED_CAPTURE says.
void KeepFailed(
    std::initializer_list<std::pair<NSBitmapImageRep*, NSString*>> pictures,
    NSString* label) {
  NSString* path =
      NSProcessInfo.processInfo.environment[@"TANGENT_FAILED_CAPTURE"];
  if (!path) {
    return;
  }
  for (const auto& [rep, state] : pictures) {
    [[rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}]
        writeToFile:[NSString
                        stringWithFormat:@"%@-%@-%@.png", path, label, state]
         atomically:YES];
  }
}

// Whether anything inside the control differs between two captures.
bool Painted(NSBitmapImageRep* before,
             NSBitmapImageRep* after,
             NSRect frame,
             NSRect paint) {
  if (!before || !after || before.pixelsWide != after.pixelsWide ||
      before.pixelsHigh != after.pixelsHigh)
    return false;
  const double scale = before.pixelsWide / NSWidth(frame);
  int changed = 0, inner = 0;
  for (int y = std::max(0, int((NSMaxY(frame) - NSMaxY(paint)) * scale));
       y < std::min<int>(before.pixelsHigh,
                         (NSMaxY(frame) - NSMinY(paint)) * scale);
       ++y) {
    for (int x = std::max(0, int((NSMinX(paint) - NSMinX(frame)) * scale));
         x < std::min<int>(before.pixelsWide,
                           (NSMaxX(paint) - NSMinX(frame)) * scale);
         ++x) {
      std::array<NSUInteger, 5> a{}, b{};
      [before getPixel:a.data() atX:x y:y];
      [after getPixel:b.data() atX:x y:y];
      ++inner;
      for (size_t c = 0; c < 4; ++c) {
        if (std::abs(int(a[c]) - int(b[c])) >= 4) {
          ++changed;
          break;
        }
      }
    }
  }
  return changed > inner * 0.02;
}

// The AX focus bit alone is insufficient. Secant paints a two-point
// keyboard ring in the three points immediately outside the hit box.
// Compare only that perimeter, excluding animated button interiors.
bool ShowsFocus(NSBitmapImageRep* before,
                NSBitmapImageRep* after,
                NSRect window,
                NSRect rect) {
  if (!before || !after || before.pixelsWide != after.pixelsWide ||
      before.pixelsHigh != after.pixelsHigh) {
    return false;
  }
  const double scale = before.pixelsWide / NSWidth(window);
  NSRect outer = NSInsetRect(rect, -4, -4);
  int painted = 0;
  for (int y = std::max(0, int((NSMaxY(window) - NSMaxY(outer)) * scale));
       y < std::min<int>(before.pixelsHigh,
                         (NSMaxY(window) - NSMinY(outer)) * scale);
       ++y) {
    for (int x = std::max(0, int((NSMinX(outer) - NSMinX(window)) * scale));
         x < std::min<int>(before.pixelsWide,
                           (NSMaxX(outer) - NSMinX(window)) * scale);
         ++x) {
      if (NSPointInRect(NSMakePoint(NSMinX(window) + (x + 0.5) / scale,
                                    NSMaxY(window) - (y + 0.5) / scale),
                        rect))
        continue;
      std::array<NSUInteger, 5> a{}, b{};
      [before getPixel:a.data() atX:x y:y];
      [after getPixel:b.data() atX:x y:y];
      for (size_t c = 0; c < 3; ++c) {
        if (std::abs(int(a[c]) - int(b[c])) >= 16) {
          ++painted;
          break;
        }
      }
    }
  }
  return painted > (NSWidth(rect) + NSHeight(rect)) * scale * scale;
}

}  // namespace
id Find(id node, NSString* label, int depth) {
  if (depth > 64 || ![node respondsToSelector:@selector(accessibilityRole)] ||
      ![node respondsToSelector:@selector(accessibilityChildren)]) {
    return nil;
  }
  if ([[node accessibilityLabel] isEqual:label] ||
      [[node accessibilityTitle] isEqual:label]) {
    return node;
  }
  for (id child in [node accessibilityChildren]) {
    if (id match = Find(child, label, depth + 1)) {
      return match;
    }
  }
  return nil;
}

// Keep pumping AppKit and the compositor between every input edge.
void Frames(int ms) {
  base::RunLoop loop;
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE, loop.QuitClosure(), base::Milliseconds(ms));
  loop.Run();
}

namespace {
// How late macOS shows a frame has nothing to do with the app's clock, which
// can run faster (fast_clock.mm). The system's own uptime is always real time.
double RealSeconds() {
  return NSProcessInfo.processInfo.systemUptime;
}

// The app's time stands still, while the Mac does something for the test.
class StoppedClock {
 public:
  StoppedClock() { StopTestClock(true); }
  StoppedClock(const StoppedClock&) = delete;
  StoppedClock& operator=(const StoppedClock&) = delete;
  ~StoppedClock() { StopTestClock(false); }
};

// For what macOS does by itself. Foundation sleeps in real time.
void LetMacWork(double seconds) {
  StoppedClock stopped;
  [NSThread sleepForTimeInterval:seconds];
}
}  // namespace

bool ComesTrue(base::FunctionRef<bool()> condition, double seconds) {
  const double until = RealSeconds() + seconds;
  while (!condition()) {
    if (RealSeconds() > until) {
      return false;
    }
    Frames(50);
    LetMacWork(0.02);
  }
  return true;
}

bool Appears(id node, NSString* label) {
  return ComesTrue([&] { return Find(node, label) != nil; });
}

bool Goes(id node, NSString* label) {
  return ComesTrue([&] { return Find(node, label) == nil; });
}

id Await(id node, NSString* label) {
  return Appears(node, label) ? Find(node, label) : nil;
}

void Drawn(content::WebContents* page) {
  ASSERT_TRUE(base::test::RunUntil([&] {
    return content::EvalJs(page,
                           "performance.getEntriesByType('paint').length > 0",
                           content::EXECUTE_SCRIPT_NO_USER_GESTURE)
        .ExtractBool();
  }));
  content::SimulateEndOfPaintHoldingOnPrimaryMainFrame(page);
  ASSERT_TRUE(content::ExecJs(page, "true",
                              content::EXECUTE_SCRIPT_NO_USER_GESTURE));
  Frames(300);
}

void CommandW(NSWindow* window) {
  for (auto type : {NSEventTypeKeyDown, NSEventTypeKeyUp}) {
    NSEvent* event =
        [NSEvent keyEventWithType:type
                               location:NSZeroPoint
                          modifierFlags:NSEventModifierFlagCommand
                              timestamp:NSProcessInfo.processInfo.systemUptime
                           windowNumber:window.windowNumber
                                context:nil
                             characters:@"w"
            charactersIgnoringModifiers:@"w"
                              isARepeat:NO
                                keyCode:13];
    if (type == NSEventTypeKeyDown && ([window performKeyEquivalent:event] ||
                                       [NSApp.mainMenu performKeyEquivalent:event]))
      continue;
    [window sendEvent:event];
  }
}

ChromeControl::ChromeControl(TangentBrowserView* view,
                             NSString* prefix,
                             NSString* scope)
    : window_(view->GetWidget()->GetNativeWindow().GetNativeNSWindow()),
      scope_(scope),
      prefix_(prefix),
      view_(view) {}

ChromeControl::ChromeControl(NSWindow* sheet, NSString* prefix)
    : window_(sheet), prefix_(prefix), view_(nullptr) {}

ChromeControl ChromeControl::Welcome(TangentBrowserView* view,
                                     NSWindow* panel,
                                     NSString* prefix) {
  ChromeControl result(view, prefix);
  result.window_ = panel;
  result.welcome_ = true;
  return result;
}

id ChromeControl::Locate(NSString* label) {
  // A native form can have the same title as its submit button.
  if (!view_ && [window_.title isEqual:label])
    return Find(window_.contentView, label);
  return Find(scope_ ? Find(window_, scope_) : window_, label);
}

// NSButton enters AppKit's nested tracking loop on down. Queue the up
// there, after taking the held sample. Posting it from the outer loop
// would deadlock. Do not use performClick or change system input settings.
void ChromeControl::ClickSheetButton(Target target) {
  // AppKit can expose the button cell as the AX element. Use that
  // element's screen point to find the view that will take the press.
  id element = Locate(target.label);
  ASSERT_TRUE(element);
  NSRect rect = [element accessibilityFrame];
  ASSERT_FALSE(NSIsEmptyRect(rect));
  NSPoint point =
      [window_ convertPointFromScreen:NSMakePoint(NSMidX(rect), NSMidY(rect))];
  NSView* hit = Hit(window_, point);
  ASSERT_TRUE([hit isKindOfClass:NSButton.class]);
  NSButton* button = (NSButton*)hit;
  ASSERT_TRUE(button.enabled);
  ASSERT_TRUE([button.title isEqual:target.label] ||
              [button.accessibilityLabel isEqual:target.label]);
  target.guard = NSInsetRect(rect, -4, -4);
  target.paint = [window_
      convertRectToScreen:[button convertRect:button.focusRingMaskBounds
                                       toView:nil]];
  // WindowServer can retain the pre-press backing store throughout
  // AppKit's nested tracking loop. Sample the sheet's actual drawing
  // in all three states, without setting its focus or highlight.
  NSView* content = window_.contentView;
  NSRect frame = [window_
      convertRectToScreen:[content convertRect:content.bounds toView:nil]];
  auto sample = ^{
    NSBitmapImageRep* rep =
        [content bitmapImageRepForCachingDisplayInRect:content.bounds];
    [content cacheDisplayInRect:content.bounds toBitmapImageRep:rep];
    return rep;
  };
  auto* rest = sample();
  NSEvent* enter =
      [NSEvent enterExitEventWithType:NSEventTypeMouseEntered
                             location:point
                        modifierFlags:0
                            timestamp:NSProcessInfo.processInfo.systemUptime
                         windowNumber:window_.windowNumber
                              context:nil
                          eventNumber:0
                       trackingNumber:0
                             userData:nullptr];
  [button mouseEntered:enter];
  [button cursorUpdate:Mouse(window_, point, NSEventTypeMouseMoved)];
  Frames(300);
  EXPECT_TRUE([NSCursor.currentCursor isEqual:target.cursor]);
  auto* hover = sample();
  __block NSBitmapImageRep* held = nil;
  NSEvent* up = Mouse(window_, point, NSEventTypeLeftMouseUp);
  // Keep the pointer on the button during tracking. No hardware mouse
  // events arrive on a virtual display.
  NSTimer* motion = [NSTimer
      timerWithTimeInterval:0.04
                    repeats:NO
                      block:^(NSTimer*) {
                        [NSApp postEvent:Mouse(window_, point,
                                               NSEventTypeLeftMouseDragged)
                                 atStart:YES];
                      }];
  [NSRunLoop.currentRunLoop addTimer:motion forMode:NSEventTrackingRunLoopMode];
  NSTimer* release =
      [NSTimer timerWithTimeInterval:0.20
                             repeats:NO
                               block:^(NSTimer*) {
                                 EXPECT_TRUE(button.cell.isHighlighted);
                                 held = sample();
                                 [NSApp postEvent:up atStart:YES];
                               }];
  [NSRunLoop.currentRunLoop addTimer:release
                             forMode:NSEventTrackingRunLoopMode];
  [NSApp sendEvent:Mouse(window_, point, NSEventTypeLeftMouseDown)];
  [motion invalidate];
  [release invalidate];
  if (!held) {
    // Newer AppKit versions can track asynchronously.
    [NSApp sendEvent:Mouse(window_, point, NSEventTypeLeftMouseDragged)];
    Frames();
    EXPECT_TRUE(button.cell.isHighlighted);
    held = sample();
    [NSApp sendEvent:up];
  }
  Frames(350);
  ASSERT_TRUE(held);
  if (target.shot) {
    Write(rest, [target.shot stringByAppendingString:@"-rest"]);
    Write(hover, [target.shot stringByAppendingString:@"-hover"]);
    Write(held, [target.shot stringByAppendingString:@"-pressed"]);
  }
  CheckPaint(rest, hover, frame, target, false);
  CheckPaint(hover, held, frame, target, true);
}

void ChromeControl::Move(NSPoint screen, int settle_ms) {
  NSPoint point = [window_ convertPointFromScreen:screen];
  // A tracking area continues receiving moves over draggable background
  // even when the click hit test returns nil. AppKit only synthesizes these
  // moves for the hardware cursor, which an offscreen test must leave alone.
  NSView* tracking = Hit(window_, point) ?: window_.contentView;
  NSEvent* move = Mouse(window_, point, NSEventTypeMouseMoved);
  [tracking mouseMoved:move];
  // A synthetic tracking move doesn't cause AppKit to send the matching
  // cursor update. Ask the window to install the cursor Views supplied.
  [window_ cursorUpdate:move];
  Frames(settle_ms);
}

void ChromeControl::Drag(NSPoint from, NSPoint to, int steps,
                         base::FunctionRef<void(int)> step) {
  Move(from);
  const NSPoint start = [window_ convertPointFromScreen:from];
  const NSPoint end = [window_ convertPointFromScreen:to];
  [NSApp sendEvent:Mouse(window_, start, NSEventTypeLeftMouseDown)];
  for (int i = 1; i <= steps; ++i) {
    const double t = static_cast<double>(i) / steps;
    [NSApp sendEvent:Mouse(window_,
                           NSMakePoint(start.x + (end.x - start.x) * t,
                                       start.y + (end.y - start.y) * t),
                           NSEventTypeLeftMouseDragged)];
    step(i);
  }
  [NSApp sendEvent:Mouse(window_, end, NSEventTypeLeftMouseUp)];
  Frames();
}

NSBitmapImageRep* Cut(NSBitmapImageRep* picture,
                      NSWindow* window,
                      NSRect screen) {
  if (!picture)
    return nil;
  const double scale = picture.pixelsWide / NSWidth(window.frame);
  CGImageRef part = CGImageCreateWithImageInRect(
      picture.CGImage,
      CGRectMake((NSMinX(screen) - NSMinX(window.frame)) * scale,
                 (NSMaxY(window.frame) - NSMaxY(screen)) * scale,
                 NSWidth(screen) * scale, NSHeight(screen) * scale));
  if (!part)
    return nil;
  NSBitmapImageRep* cut = [[NSBitmapImageRep alloc] initWithCGImage:part];
  CGImageRelease(part);
  return cut;
}

int Difference(NSBitmapImageRep* a, NSBitmapImageRep* b) {
  if (!a || !b || a.pixelsWide != b.pixelsWide ||
      a.pixelsHigh != b.pixelsHigh || a.bitsPerPixel != b.bitsPerPixel ||
      a.bitsPerSample != 8 || b.bitsPerSample != 8) {
    return 255;
  }
  const unsigned char *x = a.bitmapData, *y = b.bitmapData;
  int most = 0;
  for (NSInteger row = 0; row < a.pixelsHigh; ++row) {
    for (NSInteger i = 0; i < a.pixelsWide * a.bitsPerPixel / 8; ++i) {
      most = std::max(most, std::abs(x[row * a.bytesPerRow + i] -
                                     y[row * b.bytesPerRow + i]));
    }
  }
  return most;
}

NSBitmapImageRep* AtRest(TakePicture take) {
  NSBitmapImageRep* last = take();
  for (int i = 0; i < 20; ++i) {
    Frames(300);
    LetMacWork(0.3);
    NSBitmapImageRep* next = take();
    if (Difference(last, next) <= 4) {
      return next;
    }
    last = next;
  }
  ADD_FAILURE() << "the window never came to rest";
  return last;
}

namespace {
int DifferenceOnce(NSBitmapImageRep* from,
                   TakePicture take,
                   base::FunctionRef<bool(int)> enough) {
  int difference;
  ComesTrue([&] { return enough(difference = Difference(from, take())); }, 3);
  return difference;
}
}  // namespace

int DifferenceOnceLike(NSBitmapImageRep* from, TakePicture take, int most) {
  return DifferenceOnce(from, take, [&](int now) { return now <= most; });
}

int DifferenceOnceUnlike(NSBitmapImageRep* from, TakePicture take) {
  return DifferenceOnce(from, take, [](int now) { return now > 60; });
}

namespace {

// macOS sometimes hands over a picture of a shown window with nothing in it,
// not even its background.
bool IsBlank(NSBitmapImageRep* rep) {
  const unsigned char* bytes = rep.bitmapData;
  const size_t size = rep.bytesPerRow * rep.pixelsHigh;
  return std::all_of(bytes, bytes + size, [](auto byte) { return !byte; });
}

// `screen` of `window`, in screen coordinates. Nothing else is fetched: the
// picture of a whole window takes macOS many times as long.
NSBitmapImageRep* Picture(NSWindow* window, NSRect screen) {
  using Capture = CGImageRef (*)(CGRect, CGWindowListOption, CGWindowID,
                                 CGWindowImageOption);
  auto capture =
      reinterpret_cast<Capture>(dlsym(RTLD_DEFAULT, "CGWindowListCreateImage"));
  if (!capture)
    return nil;
  // A card that leaves by itself doesn't while it is photographed.
  StoppedClock stopped;
  CGImageRef image =
      capture(NSEqualRects(screen, window.frame)
                  ? CGRectNull
                  : CGRectMake(NSMinX(screen),
                               NSMaxY(NSScreen.screens.firstObject.frame) -
                                   NSMaxY(screen),
                               NSWidth(screen), NSHeight(screen)),
              kCGWindowListOptionIncludingWindow, window.windowNumber,
              kCGWindowImageBoundsIgnoreFraming);
  if (!image)
    return nil;
  NSBitmapImageRep* rep = [[NSBitmapImageRep alloc] initWithCGImage:image];
  // The pixels are fetched when they are first read, and by then a still
  // window may already show the next state. Fetch them now.
  CHECK([rep bitmapData]);
  CGImageRelease(image);
  return rep;
}

// macOS sometimes gives an empty picture of a window that shows something. The
// next one is asked for without running the window's tasks, which would move on
// what it shows. But a window that hasn't drawn yet needs them to do so, and
// while another app keeps the graphics busy, both can take seconds.
NSBitmapImageRep* Shown(NSWindow* window, NSRect screen) {
  NSBitmapImageRep* rep = Picture(window, screen);
  const double start = RealSeconds();
  while (rep && IsBlank(rep) && RealSeconds() < start + 10) {
    LetMacWork(0.01);
    if (RealSeconds() > start + 1) {
      Frames(50);
    }
    rep = Picture(window, screen);
  }
  EXPECT_FALSE(rep && IsBlank(rep)) << "macOS gave no picture of the window";
  return rep;
}

}  // namespace

NSBitmapImageRep* ChromeControl::Save(NSString* state) {
  NSBitmapImageRep* rep = Shown(window_, window_.frame);
  if (rep) {
    Write(rep, state);
  }
  return rep;
}

void ChromeControl::Write(NSBitmapImageRep* rep, NSString* state) {
  if (prefix_ && state) {
    NSString* path = [NSString stringWithFormat:@"%@-%@.png", prefix_, state];
    EXPECT_TRUE([[rep representationUsingType:NSBitmapImageFileTypePNG
                                   properties:@{}] writeToFile:path
                                                    atomically:YES]);
  }
}

void ChromeControl::Click(Target target) {
  SCOPED_TRACE(base::SysNSStringToUTF8(target.label));
  if (!view_) {
    ClickSheetButton(target);
    return;
  }
  id control = Locate(target.label);
  ASSERT_TRUE(control);
  EXPECT_EQ(bool([control isAccessibilityEnabled]),
            target.feedback != Feedback::kDisabled);
  NSRect rect = [control accessibilityFrame];
  ASSERT_FALSE(NSIsEmptyRect(rect));
  if (NSIsEmptyRect(target.paint))
    target.paint = rect;
  if (NSIsEmptyRect(target.guard))
    target.guard = NSInsetRect(rect, -4, -4);
  NSPoint screen = NSMakePoint(NSMidX(target.paint), NSMidY(target.paint));
  ASSERT_TRUE(NSPointInRect(screen, rect));
  NSPoint point = [window_ convertPointFromScreen:screen];
  NSView* hit = Hit(window_, point);
  EXPECT_TRUE(hit) << "AppKit classified the control as window background "
                   << base::SysNSStringToUTF8(NSStringFromPoint(point));
  // Keep PNG encoding and comparisons off the input path. A disclosure
  // may have a dwell timer, so sample its hover before that timer expires.
  // Someone who keeps the pictures wants the window around the control too.
  const NSRect frame =
      prefix_ && target.shot
          ? window_.frame
          : NSIntersectionRect(
                NSIntegralRect(NSInsetRect(
                    NSUnionRect(target.guard, target.paint), -8, -8)),
                window_.frame);
  const auto picture = [&] { return Shown(window_, frame); };
  auto* rest = picture();
  // Deliver entry and motion within the target, including after the view
  // under the previous pointer location has just been removed. Keep the
  // total dwell unchanged for disclosures.
  base::TimeTicks entered = base::TimeTicks::Now();
  Move(NSMakePoint(screen.x - NSWidth(target.paint) / 4, screen.y), 32);
  Move(screen, 0);
  if (welcome_) {
    // The browser window is still behind setup, and Views tells it that the
    // pointer left whenever it likes. That is not setup's pointer.
    ui::MouseEvent exited(ui::EventType::kMouseExited, gfx::Point(),
                          gfx::Point(), base::TimeTicks::Now(), 0, 0);
    static_cast<ui::EventHandler*>(view_)->OnMouseEvent(&exited);
  }
  Frames(target.hover_ms - 32);
  EXPECT_TRUE([NSCursor.currentCursor isEqual:target.cursor])
      << base::SysNSStringToUTF8(NSCursor.currentCursor.description) << " hit "
      << base::SysNSStringToUTF8(NSStringFromClass(hit.class))
      << ", Secant link "
      << PointsAtControlGpuiMac(
             view_->gpui_handle(),
             gfx::Point(
                 std::floor(point.x),
                 std::floor(NSHeight(window_.contentView.bounds) - point.y)));
  auto* hover = picture();
  // macOS can show a frame seconds after Tangent drew it, so a lost state and
  // a late picture look the same at first. Look again for a while: only a
  // state that never arrives fails.
  const auto arrived = [&](NSBitmapImageRep* from, NSBitmapImageRep* to,
                           bool pressing) {
    const auto compared = Compare(from, to, frame, target);
    if (!compared) {
      return true;
    }
    if (target.feedback == Feedback::kDisabled) {
      return !compared->spills() && !compared->reacts();
    }
    // Whatever else the last step changed can be late as well. Some presses
    // take the card or the page away, and there that is no spill.
    return Painted(from, to, frame, target.paint) &&
           ((pressing && (target.ends_on_down || target.navigates)) ||
            !compared->spills());
  };
  const auto wait_for = [&](NSBitmapImageRep* from, NSBitmapImageRep* to,
                            const char* state, bool pressing) {
    const double start = RealSeconds();
    bool late = false;
    ComesTrue(
        [&] {
          if (late) {
            to = picture();
          }
          return arrived(from, to, pressing) || !(late = true);
        },
        3);
    if (late) {
      LOG(WARNING) << state << " of " << base::SysNSStringToUTF8(target.label)
                   << " painted " << int((RealSeconds() - start) * 1000)
                   << " ms after the dwell";
    }
    return to;
  };
  // The picture at rest can itself be late, and show the last hover or the
  // page before the last press. And a tooltip, or whatever a control with a
  // dwell timer opens, shows up in a picture of the hover that is taken late.
  // So both are taken again, with the pointer coming from another side. From
  // below first: a list keeps the row lit that the pointer left sideways.
  const std::array<NSPoint, 4> beside = {
      NSMakePoint(screen.x, NSMinY(rect) - 6),
      NSMakePoint(NSMinX(rect) - 6, screen.y),
      NSMakePoint(NSMaxX(rect) + 6, screen.y),
      NSMakePoint(screen.x, NSMaxY(rect) + 6)};
  for (size_t tries = 0;; ++tries) {
    bool in_time = true;
    if (target.opens_ms) {
      in_time = base::TimeTicks::Now() - entered <
                base::Milliseconds(target.opens_ms);
    } else {
      hover = wait_for(rest, hover, "Hover", false);
    }
    if (tries == beside.size() || (in_time && arrived(rest, hover, false))) {
      break;
    }
    LOG(WARNING) << "Taking the hover of "
                 << base::SysNSStringToUTF8(target.label) << " again";
    Move(target.opens_ms
             ? [window_ convertPointToScreen:NSMakePoint(100, 200)]
             : beside[tries],
         1000);
    rest = picture();
    // A list can have made its rows anew by now.
    control = Locate(target.label);
    ASSERT_TRUE(control);
    entered = base::TimeTicks::Now();
    Move(screen, target.hover_ms);
    hover = picture();
  }
  auto stable = [&] {
    id current = Locate(target.label);
    EXPECT_TRUE(current && [current isEqual:control]);
    EXPECT_TRUE(NSEqualRects(rect, [current accessibilityFrame]));
    EXPECT_EQ(hit, Hit(window_, point));
  };
  stable();
  [NSApp sendEvent:Mouse(window_, point, NSEventTypeLeftMouseDown)];
  Frames();
  auto* held = picture();
  if (target.feedback != Feedback::kDisabled) {
    held = wait_for(hover, held, "Press", true);
  }
  // Nothing may change under a disabled control, and a page that arrives
  // between two pictures looks like a change. Take all three again to tell.
  for (int tries = 0;
       target.feedback == Feedback::kDisabled && tries < 4 &&
       !(arrived(rest, hover, false) && arrived(hover, held, true));
       ++tries) {
    [NSApp sendEvent:Mouse(window_, point, NSEventTypeLeftMouseUp)];
    Move(beside[tries], 1000);
    rest = picture();
    Move(screen, target.hover_ms);
    hover = picture();
    [NSApp sendEvent:Mouse(window_, point, NSEventTypeLeftMouseDown)];
    Frames();
    held = picture();
  }
  if (target.ends_on_down || target.swaps_on_down) {
    EXPECT_FALSE(Locate(target.label));
  } else if (!target.navigates) {
    stable();
  }
  [NSApp sendEvent:Mouse(window_, point, NSEventTypeLeftMouseUp)];
  Frames(350);
  Write(rest, [target.shot stringByAppendingString:@"-rest"]);
  Write(hover, [target.shot stringByAppendingString:@"-hover"]);
  Write(held, [target.shot stringByAppendingString:@"-pressed"]);
  const auto* result =
      testing::UnitTest::GetInstance()->current_test_info()->result();
  const int parts = result->total_part_count();
  CheckPaint(rest, hover, frame, target, false);
  // A missing hover and one that was there before look the same in numbers.
  if (result->total_part_count() > parts) {
    KeepFailed({{rest, @"rest"}, {hover, @"hover"}, {held, @"pressed"}},
               target.label);
  }
  if (target.swaps_on_down) {
    EXPECT_TRUE(Painted(hover, held, frame, target.paint));
    return;
  }
  if (target.ends_on_down || target.navigates) {
    // Still require visible change across the target. Do not interpret
    // removal of the rest of the card as a hover spill.
    target.feedback = Feedback::kFill;
    target.guard = target.paint;
  }
  CheckPaint(hover, held, frame, target, true);
}
void ChromeControl::Key(ui::KeyboardCode code) {
  if (!view_ || welcome_) {
    NSString* key = code == ui::VKEY_TAB      ? @"\t"
                    : code == ui::VKEY_ESCAPE ? @"\x1b"
                    : code == ui::VKEY_RETURN ? @"\r"
                                              : @" ";
    unsigned short keycode = code == ui::VKEY_TAB      ? 48
                             : code == ui::VKEY_ESCAPE ? 53
                             : code == ui::VKEY_RETURN ? 36
                                                       : 49;
    for (auto type : {NSEventTypeKeyDown, NSEventTypeKeyUp}) {
      [window_
          sendEvent:[NSEvent keyEventWithType:type
                                           location:NSZeroPoint
                                      modifierFlags:0
                                          timestamp:NSProcessInfo.processInfo
                                                        .systemUptime
                                       windowNumber:window_.windowNumber
                                            context:nil
                                         characters:key
                        charactersIgnoringModifiers:key
                                          isARepeat:NO
                                            keyCode:keycode]];
    }
    Frames(100);
    return;
  }
  for (auto type : {ui::EventType::kKeyPressed, ui::EventType::kKeyReleased}) {
    ui::KeyEvent key(type, code, ui::EF_NONE, base::TimeTicks::Now());
    std::ignore = view_->GetWidget()->GetInputMethod()->DispatchKeyEvent(&key);
  }
  Frames(60);
}

bool ChromeControl::TabTo(NSString* label, NSString* shot) {
  // Creating another viewport makes it key. Chromium's test focus donor
  // changes the key window on makeKeyWindow, never on orderFront alone.
  if (!window_.isKeyWindow) {
    [window_ makeKeyWindow];
    Frames();
    if (!window_.isKeyWindow) {
      ADD_FAILURE() << "the window doesn't become the key window";
      return false;
    }
  }
  SCOPED_TRACE(base::SysNSStringToUTF8(label));
  id initial = Locate(label);
  if (!initial || (view_ && ![initial isAccessibilityEnabled])) {
    ADD_FAILURE() << (initial ? "the control is disabled" : "no such control");
    return false;
  }
  if (!view_) {
    NSRect rect = [initial accessibilityFrame];
    NSView* button = Hit(
        window_, [window_ convertPointFromScreen:NSMakePoint(NSMidX(rect),
                                                             NSMidY(rect))]);
    if (![button isKindOfClass:NSButton.class] ||
        ![(NSButton*)button isEnabled])
      return false;
    for (int i = 0; i < 8; ++i) {
      Key(ui::VKEY_TAB);
      if (window_.firstResponder == button)
        return true;
    }
    ADD_FAILURE() << "Tab missed native control, accepts first responder "
                  << bool(button.acceptsFirstResponder) << ", key view "
                  << bool(button.canBecomeKeyView) << ", responder "
                  << base::SysNSStringToUTF8(
                         NSStringFromClass(window_.firstResponder.class));
    return false;
  }
  bool already_focused = [initial isAccessibilityFocused];
  auto* before = Save(nil);
  if (!welcome_)
    view_->GetFocusManager()->SetKeyboardAccessible(true);
  if (!welcome_ &&
      view_->GetFocusManager()->GetFocusedView() != view_->chrome_pane()) {
    if (!chrome::ExecuteCommand(view_->browser(), IDC_FOCUS_NEXT_PANE)) {
      ADD_FAILURE() << "the focus can't move to the next pane";
      return false;
    }
    Frames();
  }
  // Settings alone has about a hundred stops, and the way round can start just
  // past the control.
  for (int i = 0; i < 200; ++i) {
    if ([Locate(label) isAccessibilityFocused]) {
      // Setup moves the focus by itself, maybe just now, and a control focused
      // that way shows no ring.
      already_focused = already_focused || (welcome_ && i == 0);
      Frames();
      NSString* focused = [shot stringByAppendingString:@"-focused"];
      auto* after = Save(focused);
      EXPECT_TRUE(after);
      // macOS can show the ring seconds after Tangent drew it.
      const auto shows = [&] {
        return ShowsFocus(before, after, window_.frame,
                          [Locate(label) accessibilityFrame]);
      };
      const double start = RealSeconds();
      int late = 0;
      ComesTrue(
          [&] {
            if (late) {
              after = Save(focused);
            }
            return already_focused || shows() ||
                   !(late = (RealSeconds() - start) * 1000 + 1);
          },
          15);
      if (late) {
        LOG(WARNING) << "Focus ring of " << base::SysNSStringToUTF8(label)
                     << " painted " << late << " ms late";
      }
      const bool ring = already_focused || shows();
      EXPECT_TRUE(ring) << "no visible keyboard focus ring after " << i
                        << " tabs";
      if (!ring) {
        KeepFailed({{before, @"before"}, {after, @"focused"}}, label);
      }
      return true;
    }
    // macOS can say late that a control has the focus. Its ring is then in the
    // first picture already, so the last one without the focus counts.
    if (i) {
      before = Save(nil);
    }
    Key(ui::VKEY_TAB);
  }
  ADD_FAILURE() << "Tab never reaches it, and it is "
                << (Locate(label) ? "still there" : "gone");
  return false;
}

}  // namespace tangent::control_test
