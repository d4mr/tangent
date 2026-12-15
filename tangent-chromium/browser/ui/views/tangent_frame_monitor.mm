// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_frame_monitor.h"

#import <AppKit/AppKit.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <optional>

#include "base/functional/bind.h"
#include "base/memory/raw_ref.h"
#include "base/memory/weak_ptr.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "components/viz/host/host_frame_sink_manager.h"
#include "content/public/browser/context_factory.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/render_widget_host.h"
#include "content/public/browser/web_contents.h"
#include "mojo/public/cpp/bindings/callback_helpers.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#import "tangent/browser/ui/views/tangent_gpui_host_views_mac.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "ui/compositor/compositor.h"

namespace {

constexpr auto kInterval = base::Milliseconds(250);
constexpr int kSamples = 40;
constexpr CGFloat kWidth = 216;
constexpr CGFloat kHeight = 86;

struct Series {
  std::array<int, kSamples> bars{};
  std::optional<int> rate;
  std::optional<uint64_t> previous;

  void Sample(std::optional<uint64_t> count, double elapsed) {
    if (!count || !previous || *count < *previous || elapsed <= 0 ||
        elapsed > 1) {
      bars.fill(0);
      rate.reset();
    } else {
      rate = std::lround((*count - *previous) / elapsed);
      std::shift_left(bars.begin(), bars.end(), 1);
      bars.back() = *rate;
    }
    previous = count;
  }

  bool operator==(const Series&) const = default;
};

NSString* Reading(const Series& series) {
  return series.rate ? [NSString stringWithFormat:@"%d", *series.rate] : @"—";
}

void Label(NSString* text, CGFloat x, CGFloat y, NSFont* font, NSColor* color) {
  [text drawAtPoint:NSMakePoint(x, y)
      withAttributes:@{NSFontAttributeName : font,
                       NSForegroundColorAttributeName : color}];
}

void DrawSeries(const Series& series, NSString* name, CGFloat y, NSColor* tint,
                int ceiling) {
  Label(name, 12, y + 4, [NSFont systemFontOfSize:11 weight:NSFontWeightMedium],
        tint);
  NSString* value = Reading(series);
  NSFont* font = [NSFont monospacedDigitSystemFontOfSize:16
                                                 weight:NSFontWeightSemibold];
  CGFloat width = [value sizeWithAttributes:@{NSFontAttributeName : font}].width;
  Label(value, 75 - width, y + 1, font, NSColor.whiteColor);
  [[NSColor colorWithWhite:1 alpha:0.10] setFill];
  NSRectFill(NSMakeRect(85, y + 20, 119, 1));
  NSRectFill(NSMakeRect(85, y + 10, 119, 0.5));
  [tint setFill];
  CGFloat x = 85;
  for (int fps : series.bars) {
    if (fps > 0) {
      CGFloat h = std::max(1.0, std::round(20.0 * fps / ceiling));
      NSRectFill(NSMakeRect(x, y + 21 - h, 2, h));
    }
    x += 3;
  }
}

}  // namespace

// This small backing layer paints independently of both measured surfaces.
// Never invalidate the full-window Metal overlay to update the graph.
@interface TangentFrameRateView : NSView {
 @public
  Series page;
  Series chrome;
}
@end

@implementation TangentFrameRateView
- (BOOL)isFlipped {
  return YES;
}
- (NSView*)hitTest:(NSPoint)point {
  return nil;
}
- (NSString*)accessibilityValue {
  return [NSString stringWithFormat:@"Page %@ FPS, UI %@ FPS", Reading(page),
                                    Reading(chrome)];
}
- (void)drawRect:(NSRect)dirtyRect {
  NSBezierPath* panel = [NSBezierPath bezierPathWithRoundedRect:
      NSInsetRect(self.bounds, 0.5, 0.5) xRadius:12 yRadius:12];
  [[NSColor colorWithWhite:0.075 alpha:0.94] setFill];
  [panel fill];
  [[NSColor colorWithWhite:1 alpha:0.19] setStroke];
  [panel stroke];
  // One scale for both charts, adapting to higher refresh rates.
  int peak = std::max(std::ranges::max(page.bars), std::ranges::max(chrome.bars));
  int ceiling = std::max(60, ((peak + 59) / 60) * 60);
  NSFont* small = [NSFont systemFontOfSize:10 weight:NSFontWeightSemibold];
  NSColor* muted = [NSColor colorWithWhite:1 alpha:0.65];
  Label(@"FPS", 12, 8, small, muted);
  Label(@"10 s", 85, 8, small, muted);
  NSString* scale = [NSString stringWithFormat:@"0–%d", ceiling];
  Label(scale, 204 - [scale sizeWithAttributes:@{NSFontAttributeName : small}].width,
        8, small, muted);
  DrawSeries(page, @"Page", 25,
             [NSColor colorWithSRGBRed:0.33 green:0.9 blue:0.75 alpha:1], ceiling);
  DrawSeries(chrome, @"UI", 54,
             [NSColor colorWithSRGBRed:0.51 green:0.73 blue:1 alpha:1], ceiling);
}
@end

namespace tangent {
namespace {

class Monitor final : public TangentFrameMonitor {
 public:
  Monitor(TangentBrowserView& view, TangentFrameRateView* panel)
      : view_(view), panel_(panel) {}
  ~Monitor() override { [panel_ removeFromSuperview]; }

  void SetVisible(bool visible) override {
    timer_.Stop();
    weak_factory_.InvalidateWeakPtrs();
    panel_.hidden = !visible;
    if (visible) {
      panel_->chrome = {};
      panel_->page = {};
      panel_.needsDisplay = YES;
      Sample();
    }
  }

 private:
  viz::FrameSinkId PageSink() const {
    auto* page = view_->EffectivePageWebContents();
    if (!page || TangentContentEngine::IsCarrier(page)) {
      return {};
    }
    return page->GetPrimaryMainFrame()->GetRenderWidgetHost()->GetFrameSinkId();
  }

  // Arm the next sample only after the reply. A busy GPU cannot build up a
  // queue, and a disconnect retires the sample as unavailable.
  void Sample() {
    auto id = PageSink();
    if (id.is_valid()) {
      auto* manager = content::GetContextFactory()->GetHostFrameSinkManager();
      if (auto* metrics = manager->GetFrameSinksMetricsRecorder()) {
        metrics->GetPresentedFrameCount(
            id, mojo::WrapCallbackWithDefaultInvokeIfNotRun(
                    base::BindOnce(&Monitor::Update, weak_factory_.GetWeakPtr(),
                                   id),
                    std::optional<uint64_t>()));
        return;
      }
    }
    Update(id, std::nullopt);
  }

  void Update(viz::FrameSinkId id, std::optional<uint64_t> count) {
    const auto now = base::TimeTicks::Now();
    const double elapsed = last_.is_null() ? 0 : (now - last_).InSecondsF();
    last_ = now;
    const auto old_page = panel_->page;
    const auto old_chrome = panel_->chrome;
    if (id != sink_) {
      panel_->page = {};
      sink_ = id;
    }
    if (count && id != PageSink()) {
      count.reset();
    }
    panel_->page.Sample(count, elapsed);
    panel_->chrome.Sample(submissions_, elapsed);
    if (panel_->page != old_page || panel_->chrome != old_chrome) {
      panel_.needsDisplay = YES;
    }
    timer_.Start(FROM_HERE, kInterval, this, &Monitor::Sample);
  }

  const raw_ref<TangentBrowserView> view_;
  TangentFrameRateView* __strong panel_;
  viz::FrameSinkId sink_;
  base::TimeTicks last_;
  base::OneShotTimer timer_;
  base::WeakPtrFactory<Monitor> weak_factory_{this};
};

}  // namespace

std::unique_ptr<TangentFrameMonitor> TangentFrameMonitor::Attach(
    TangentBrowserView& view) {
  NSView* host = gpui_bridge_internal::HostViewFor(view.gpui_handle());
  if (!host.window) {
    return nullptr;
  }
  NSRect frame = NSMakeRect(NSWidth(host.bounds) - kWidth - 16, 16, kWidth,
                            kHeight);
  auto* panel = [[TangentFrameRateView alloc] initWithFrame:frame];
  panel.identifier = @"TangentFrameRateMonitor";
  panel.autoresizingMask = NSViewMinXMargin | NSViewMaxYMargin;
  panel.wantsLayer = YES;
  panel.accessibilityElement = YES;
  panel.accessibilityRole = NSAccessibilityStaticTextRole;
  panel.accessibilityLabel = @"Frame rate monitor";
  [host addSubview:panel];
  if (panel.superview != host || panel.window != host.window) {
    [panel removeFromSuperview];
    return nullptr;
  }
  return std::make_unique<Monitor>(view, panel);
}

void TangentBrowserView::OnEventToggleFrameRateMonitor(const base::DictValue&) {
  if (frame_monitor_) {
    frame_monitor_.reset();
  } else if (auto monitor = TangentFrameMonitor::Attach(*this)) {
    monitor->SetVisible(window_visible_);
    frame_monitor_ = std::move(monitor);
  }
}

}  // namespace tangent
