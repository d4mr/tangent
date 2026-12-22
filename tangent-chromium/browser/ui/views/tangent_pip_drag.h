// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_PIP_DRAG_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_PIP_DRAG_H_

#include <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>
#include <IOKit/IOKitLib.h>

#include <algorithm>
#include <cmath>
#include <optional>

#include "base/apple/bridging.h"
#include "base/mac/scoped_ioobject.h"

namespace tangent {

// AppKit global coordinates use a bottom-left origin. Quartz uses the
// primary screen's top left, also in points. Use the window's actual frame
// after clamping, never the sum of the input deltas.
struct PipDragAnchor {
  CGPoint start = {};
  CGPoint origin = {};

  std::optional<CGPoint> CursorAfterMove(CGRect frame,
                                         CGPoint cursor,
                                         CGFloat primary_top) const {
    if (CGPointEqualToPoint(origin, frame.origin) ||
        !CGPointEqualToPoint(cursor, start)) {
      return std::nullopt;  // No displacement, or the user moved the mouse.
    }
    CGPoint target = CGPointMake(frame.origin.x + (start.x - origin.x),
                                 frame.origin.y + (start.y - origin.y));
    if (!CGRectContainsPoint(frame, target)) {
      return std::nullopt;
    }
    return CGPointMake(target.x, primary_top - target.y);
  }
};

// macOS gives a trackpad two speed curves, one for the pointer and one for
// scrolling, each with its own slider in System Settings. Dragging the video
// with two fingers arrives as scrolling, which is up to four times slower when
// the pointer's slider is high. This turns each step back into the way the
// fingers went, and that into the way the pointer would have gone.
//
// The curves come from the trackpad itself; what they mean is published in
// Apple's IOHIDFamily (IOHIDParametricAcceleration, IOHIDPointerAccelerator,
// IOHIDScrollAccelerator).
class PipDragSpeed {
 public:
  // One curve, from "how fast the fingers go" to "how fast the screen goes".
  // It is a polynomial, then a straight line, then a square root.
  struct Curve {
    double linear = 1, parabolic = 0, cubic = 0, quartic = 0;
    double line_from = 0, root_from = 0;

    double At(double v) const {
      if (!line_from || v <= line_from) {
        return Polynomial(v);
      }
      const double slope = linear + 2 * line_from * std::pow(parabolic, 2) +
                           3 * std::pow(line_from, 2) * std::pow(cubic, 3) +
                           4 * std::pow(line_from, 3) * std::pow(quartic, 4);
      const double base = Polynomial(line_from) - slope * line_from;
      if (!root_from || v <= root_from) {
        return slope * v + base;
      }
      const double top = slope * root_from + base;
      return std::sqrt(top * top + 2 * top * slope * (v - root_from));
    }

   private:
    double Polynomial(double v) const {
      return linear * v + std::pow(parabolic * v, 2) + std::pow(cubic * v, 3) +
             std::pow(quartic * v, 4);
    }
  };

  // Moves as AppKit says.
  PipDragSpeed() = default;
  PipDragSpeed(Curve pointer, Curve scroll, double resolution, double rate)
      : valid_(resolution > 0 && rate > 0),
        pointer_(pointer),
        scroll_(scroll),
        resolution_(resolution),
        rate_(rate) {}

  // The curve for a slider's value, between the two nearest of `curves`.
  static std::optional<Curve> CurveFor(NSArray* curves, double slider) {
    if (![curves isKindOfClass:NSArray.class] || slider < 0) {
      return std::nullopt;
    }
    const auto value = [](NSDictionary* curve, NSString* key) {
      return [curve[key] doubleValue] / 65536;
    };
    NSDictionary* below = nil;
    NSDictionary* above = nil;
    for (NSDictionary* curve in curves) {
      if (![curve isKindOfClass:NSDictionary.class]) {
        return std::nullopt;
      }
      if (value(curve, @"HIDAccelIndex") <= slider) {
        below = curve;
      } else if (!above) {
        above = curve;
      }
    }
    if (!below) {
      return std::nullopt;
    }
    double share = 0;
    if (above) {
      const double from = value(below, @"HIDAccelIndex");
      share = (slider - from) / (value(above, @"HIDAccelIndex") - from);
    }
    const auto mix = [&](NSString* key) {
      const double from = value(below, key);
      return above ? from + share * (value(above, key) - from) : from;
    };
    return Curve{mix(@"HIDAccelGainLinear"),
                 mix(@"HIDAccelGainParabolic"),
                 mix(@"HIDAccelGainCubic"),
                 mix(@"HIDAccelGainQuartic"),
                 mix(@"HIDAccelTangentSpeedLinear"),
                 mix(@"HIDAccelTangentSpeedParabolicRoot")};
  }

  // This Mac's trackpad with the person's settings now.
  static PipDragSpeed OfThisMac() {
    io_iterator_t found = IO_OBJECT_NULL;
    if (IOServiceGetMatchingServices(
            kIOMainPortDefault, IOServiceMatching("AppleMultitouchDevice"),
            &found) != KERN_SUCCESS) {
      return {};
    }
    base::mac::ScopedIOObject<io_iterator_t> devices(found);
    while (base::mac::ScopedIOObject<io_service_t> device{
        IOIteratorNext(devices.get())}) {
      const auto read = [&](NSString* key) {
        return (__bridge_transfer id)IORegistryEntryCreateCFProperty(
            device.get(), base::apple::NSToCFPtrCast(key), kCFAllocatorDefault,
            0);
      };
      // Not a Magic Mouse.
      if (![read(@"HIDPointerAccelerationType")
              isEqual:@"HIDTrackpadAcceleration"]) {
        continue;
      }
      const auto pointer = CurveFor(read(@"HIDAccelCurves"),
                                    Slider(@"com.apple.trackpad.scaling",
                                           0.6875));
      const auto scroll = CurveFor(read(@"HIDScrollAccelCurves"),
                                   Slider(@"com.apple.trackpad.scrolling",
                                          0.3125));
      const id resolution = read(@"HIDPointerResolution");
      const id rate = read(@"HIDPointerReportRate");
      if (pointer && scroll && [resolution isKindOfClass:NSNumber.class] &&
          [rate isKindOfClass:NSNumber.class] &&
          [resolution isEqual:read(@"HIDScrollResolution")]) {
        return PipDragSpeed(*pointer, *scroll,
                            [resolution doubleValue] / 65536,
                            [rate doubleValue]);
      }
    }
    return {};
  }

  // How much farther the pointer would have gone than AppKit's `points`, for a
  // step reported at `seconds`.
  double GainFor(double points, double seconds) {
    const double period = 1000 / rate_;
    const double since =
        last_ ? std::clamp((seconds - last_) * 1000, period, 150.0) : period;
    last_ = seconds;
    if (!valid_ || points <= 0) {
      return 1;
    }
    // Counts of the trackpad in one step, as the curves measure them.
    const double unit = resolution_ / kFrameRate;
    // Scrolling weighs a step by the time it took.
    const double weight =
        (2 * since * since - 955 * since + 98369) / 65536;
    const double wanted = points * weight / kPointsPerCurve;
    double low = 0;
    double high = 1;
    while (scroll_.At(high) < wanted && high < 1e6) {
      high *= 2;
    }
    for (int i = 0; i < 40; ++i) {
      const double middle = (low + high) / 2;
      (scroll_.At(middle) < wanted ? low : high) = middle;
    }
    const double fingers = high * unit / weight;
    const double v = fingers / unit * period / since;
    return v > 0 ? fingers * pointer_.At(v) / (v * unit) * kPointsPerCurve /
                       points
                 : 1;
  }

 private:
  // The published constants: 96 dots an inch, 67 steps a second.
  static constexpr double kFrameRate = 67;
  static constexpr double kPointsPerCurve = 96 / kFrameRate;

  static double Slider(NSString* key, double unset) {
    const id value = [NSUserDefaults.standardUserDefaults objectForKey:key];
    return [value respondsToSelector:@selector(doubleValue)]
               ? [value doubleValue]
               : unset;
  }

  bool valid_ = false;
  Curve pointer_;
  Curve scroll_;
  double resolution_ = 400;
  double rate_ = 120;
  double last_ = 0;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_PIP_DRAG_H_
