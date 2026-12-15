// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/offscreen_display.h"

#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#include <unistd.h>

#include "base/apple/scoped_objc_class_swizzler.h"
#include "base/command_line.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/stringprintf.h"
#include "chrome/common/chrome_switches.h"

namespace {

CGDirectDisplayID test_display = kCGNullDirectDisplay;

NSScreen* TestScreen() {
  const auto monitor = test_display;
  if (!monitor || !CGDisplayIsOnline(monitor) || !CGDisplayIsActive(monitor) ||
      CGDisplayIsMain(monitor) || CGDisplayIsInMirrorSet(monitor) ||
      CGDisplayVendorNumber(monitor) != 0x5ec0 ||
      CGDisplayModelNumber(monitor) != 1 ||
      CGDisplaySerialNumber(monitor) != 1) {
    return nil;
  }
  NSScreen* target = nil;
  const CGRect bounds = CGDisplayBounds(monitor);
  for (NSScreen* screen in NSScreen.screens) {
    auto other = [screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue];
    if (other == monitor) {
      target = screen;
    } else if (CGRectIntersectsRect(bounds, CGDisplayBounds(other))) {
      return nil;
    }
  }
  return target;
}

// Browser placement switches don't cover every Views widget (e.g. PiP) or
// native panel. Check the actual AppKit rectangle before ordering it in.
// Keep valid geometry unchanged so tests can assert exact anchor positions.
NSRect OnTestDisplay(NSRect frame) {
  NSScreen* screen = TestScreen();
  if (!screen) {
    LOG(ERROR) << "Lost Secant Offscreen during browser test";
    _exit(69);
  }
  if (NSWidth(frame) > NSWidth(screen.frame) ||
      NSHeight(frame) > NSHeight(screen.frame)) {
    LOG(ERROR) << "Test window exceeds Secant Offscreen bounds";
    _exit(69);
  }
  if (!NSContainsRect(screen.frame, frame)) {
    frame.origin.x = NSMidX(screen.frame) - NSWidth(frame) / 2;
    frame.origin.y = NSMidY(screen.frame) - NSHeight(frame) / 2;
  }
  return frame;
}

void BeforeOrder(NSWindow* window) {
  NSRect frame = OnTestDisplay(window.frame);
  if (!NSEqualRects(frame, window.frame)) {
    [window setFrame:frame display:NO];
  }
  if (!NSIsEmptyRect(window.frame) &&
      !NSContainsRect(TestScreen().frame, window.frame)) {
    LOG(ERROR) << "Refusing to show a test window outside Secant Offscreen";
    _exit(69);
  }
}

}  // namespace

@interface NSWindow (TangentTestDisplay)
- (void)tangent_orderFront:(id)sender;
- (void)tangent_orderFrontRegardless;
- (void)tangent_makeKeyAndOrderFront:(id)sender;
- (void)tangent_orderWindow:(NSWindowOrderingMode)mode relativeTo:(NSInteger)other;
- (void)tangent_setFrame:(NSRect)frame display:(BOOL)display;
@end

@implementation NSWindow (TangentTestDisplay)
- (void)tangent_orderFront:(id)sender {
  BeforeOrder(self);
  [self tangent_orderFront:sender];
}

- (void)tangent_orderFrontRegardless {
  BeforeOrder(self);
  [self tangent_orderFrontRegardless];
}

- (void)tangent_makeKeyAndOrderFront:(id)sender {
  BeforeOrder(self);
  [self tangent_makeKeyAndOrderFront:sender];
}

- (void)tangent_orderWindow:(NSWindowOrderingMode)mode
                 relativeTo:(NSInteger)other {
  if (mode != NSWindowOut) {
    BeforeOrder(self);
  }
  [self tangent_orderWindow:mode relativeTo:other];
}

- (void)tangent_setFrame:(NSRect)frame display:(BOOL)display {
  [self tangent_setFrame:self.visible ? OnTestDisplay(frame) : frame
                display:display];
}
@end

namespace tangent {

bool PrepareOffscreenDisplay() {
  const char* value = getenv("SECANT_OFFSCREEN_DISPLAY");
  if (!value || !base::StringToUint(value, &test_display) || !TestScreen()) {
    return false;
  }
  const CGRect bounds = CGDisplayBounds(test_display);
  if (bounds.size.width < 1280 || bounds.size.height < 900) {
    return false;
  }
  auto* command = base::CommandLine::ForCurrentProcess();
  command->AppendSwitchASCII(
      ::switches::kWindowPosition,
      base::StringPrintf("%.0f,%.0f", bounds.origin.x + 40, bounds.origin.y + 40));
  command->AppendSwitchASCII(::switches::kWindowSize, "1200,800");

  // Process-local, only in the unbundled browser test executable. Keep these
  // installed through teardown, including delayed window orders.
  using Hook = base::NoDestructor<base::apple::ScopedObjCClassSwizzler>;
  static Hook front(NSWindow.class, @selector(orderFront:),
                    @selector(tangent_orderFront:));
  static Hook regardless(NSWindow.class, @selector(orderFrontRegardless),
                         @selector(tangent_orderFrontRegardless));
  static Hook key(NSWindow.class, @selector(makeKeyAndOrderFront:),
                  @selector(tangent_makeKeyAndOrderFront:));
  static Hook order(
      NSWindow.class, @selector(orderWindow:relativeTo:),
      @selector(tangent_orderWindow:relativeTo:));
  static Hook frame(
      NSWindow.class, @selector(setFrame:display:),
      @selector(tangent_setFrame:display:));
  return true;
}

}  // namespace tangent
