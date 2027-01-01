// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/pip_fingers_test.h"

#include <dlfcn.h>

#include "base/no_destructor.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "testing/gtest/include/gtest/gtest.h"

@interface TangentTestPointer : NSObject
@property(class) NSPoint mouseLocation;
@end
@implementation TangentTestPointer
static NSPoint gTestPointer;
+ (NSPoint)mouseLocation {
  return gTestPointer;
}
+ (void)setMouseLocation:(NSPoint)point {
  gTestPointer = point;
}
@end

namespace tangent::control_test {

namespace {

struct PointerCalls {
  bool hidden = false;
  std::vector<gfx::PointF> landings;
};
PointerCalls& Pointer() {
  static base::NoDestructor<PointerCalls> calls;
  return *calls;
}

}  // namespace

PipFingers::PipFingers(NSWindow* window)
    : window_(window),
      pointer_(NSEvent.class,
               [TangentTestPointer class],
               @selector(mouseLocation)),
      screen_(&PipDragPointer::TheScreen(),
              PipDragPointer::Screen{[](bool hidden) {
                                       EXPECT_NE(Pointer().hidden, hidden);
                                       Pointer().hidden = hidden;
                                     },
                                     [](CGPoint point) {
                                       // Moved while hidden, so nobody sees it
                                       // jump.
                                       EXPECT_TRUE(Pointer().hidden);
                                       Pointer().landings.emplace_back(point.x,
                                                                       point.y);
                                     }}) {
  Pointer() = {};
  Point();
}

PipFingers::~PipFingers() = default;

void PipFingers::Point(double right, double down) {
  at_ =
      NSMakePoint(NSMidX(window_.frame) + right, NSMidY(window_.frame) - down);
  TangentTestPointer.mouseLocation = at_;
}

NSEvent* PipFingers::Step(CGScrollPhase phase,
                          int right,
                          int down,
                          double seconds) {
  CGEventRef wheel = CGEventCreateScrollWheelEvent(
      nullptr, kCGScrollEventUnitPixel, 2, down, right);
  CGEventSetIntegerValueField(wheel, kCGScrollWheelEventScrollPhase, phase);
  CGEventSetTimestamp(wheel, static_cast<uint64_t>(seconds * 1e9));
  // An event made here has no window until it is told one.
  if (NSPointInRect(at_, window_.frame)) {
    static const auto set_location =
        reinterpret_cast<void (*)(CGEventRef, CGPoint)>(
            dlsym(RTLD_DEFAULT, "CGEventSetWindowLocation"));
    constexpr auto kWindowNumber = static_cast<CGEventField>(51);
    CGEventSetIntegerValueField(wheel, kWindowNumber, window_.windowNumber);
    set_location(wheel, CGPointMake(at_.x - NSMinX(window_.frame),
                                    NSMaxY(window_.frame) - at_.y));
  }
  NSEvent* event = [NSEvent eventWithCGEvent:wheel];
  CFRelease(wheel);
  EXPECT_TRUE(event.hasPreciseScrollingDeltas);
  [NSApp postEvent:event atStart:NO];
  Frames(20);
  return event;
}

void PipFingers::Pinch(CGGesturePhase phase, double wider) {
  // The fields of a trackpad's zoom, which have no public names.
  constexpr auto kGesture = static_cast<CGEventType>(29);
  constexpr auto kKind = static_cast<CGEventField>(110);
  constexpr auto kMagnification = static_cast<CGEventField>(113);
  constexpr auto kPhase = static_cast<CGEventField>(132);
  constexpr int kZoom = 8;
  CGEventRef pinch = CGEventCreate(nullptr);
  CGEventSetType(pinch, kGesture);
  CGEventSetIntegerValueField(pinch, kKind, kZoom);
  CGEventSetDoubleValueField(pinch, kMagnification, wider);
  CGEventSetIntegerValueField(pinch, kPhase, phase);
  NSEvent* event = [NSEvent eventWithCGEvent:pinch];
  CFRelease(pinch);
  EXPECT_EQ(event.type, NSEventTypeMagnify);
  [NSApp postEvent:event atStart:NO];
  Frames(20);
}

// static
bool PipFingers::hidden() {
  return Pointer().hidden;
}

// static
std::vector<gfx::PointF>& PipFingers::landings() {
  return Pointer().landings;
}

}  // namespace tangent::control_test
