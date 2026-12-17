// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_SURFACE_AUDIT_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_SURFACE_AUDIT_H_

#include <cstdint>
#include <map>
#include <set>
#include <string>
#include <string_view>
#include <vector>

#include "base/memory/weak_ptr.h"

#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "ui/views/widget/any_widget_observer.h"

namespace content {
class WebContents;
}

namespace views {
class Widget;
}

namespace tangent::surfaces {

// How the audit classified one shown widget.
enum class SurfaceDisposition {
  // A Tangent window frame (TangentBrowserView and the DevTools windows it
  // docks), not a surface.
  kFrame,
  // Deliberately native (macOS panels) or stock-and-tracked: listed with a
  // reason, reported once per class per run.
  kTolerated,
  // Anything else, and anything at all on a hidden host's window (nobody sees
  // it, so no rule applies; counted as `hidden-host:<name>`). Reported at ERROR
  // every time; CHECKs under --tangent-strict-surfaces unless the name is on
  // the known-unowned list (shown as stock on the presenting viewport) or a
  // ScopedExpectedUnownedForTesting covers it.
  kUnowned,
};

// Whether any Tangent window can show a surface's contents ("Where it renders
// is derived").
enum class SurfaceReach {
  // A window displays the contents now.
  kShown,
  // A tab of a space or favorites host: it renders when a window shows the
  // tab, as a stock prompt waits for its background tab.
  kWaiting,
  // Contents no window ever projects (in no tab strip), or a surface no
  // window can draw over the Peek page it is on: the surface could only
  // wait forever.
  kNever,
};

// Observes every views::Widget in the process and classifies it (a dialog or
// bubble at creation, other widgets when shown). Recheck the parent on show
// since Chromium can reparent a dialog after creation. Also judge whether a
// window can show each surface registered on a tab.
// One instance per process, started with the first Tangent window. Uses
// AnyWidgetObserver, the production observer Chromium's own breadcrumb
// logger uses (the Chromium patch adds the passkey friendship).
class SurfaceAudit : public TangentTabSurfaces::Observer {
 public:
  static void EnsureStarted();

  // From the initiating tab, never inferred from the widget's parent.
  static void TrackPageWidget(views::Widget* widget, content::WebContents* page);
  static void CheckPageWidgets();

  static SurfaceDisposition Classify(views::Widget* widget,
                                     std::string_view surface_name);
  static SurfaceReach ReachOf(content::WebContents* contents,
                              const SurfaceFacts& facts);

  // Reports a surface Chromium raised outside any widget (an infobar kind, a
  // download warning the card cannot answer) that no adapter draws: kUnowned,
  // with the widget audit's log and strict CHECK.
  static void ReportUnowned(std::string_view surface_name);

  // Whether `surface_name` is on the known-unowned list: still kUnowned and
  // reported, but not fatal under --tangent-strict-surfaces. Never true for
  // a `hidden-host:` name.
  static bool IsKnownUnownedForTesting(std::string_view surface_name);

  // Number of times each surface name was seen as kUnowned in this process.
  static const std::map<std::string, int>& UnownedCountsForTesting();

  // While one is alive, an unowned report of `surface_name` is logged and
  // counted but does not CHECK under --tangent-strict-surfaces: for a test
  // that raises an unowned surface on purpose to prove the audit sees it.
  // Every other unowned surface still fails the test.
  class ScopedExpectedUnownedForTesting {
   public:
    explicit ScopedExpectedUnownedForTesting(std::string surface_name);
    ScopedExpectedUnownedForTesting(const ScopedExpectedUnownedForTesting&) =
        delete;
    ScopedExpectedUnownedForTesting& operator=(
        const ScopedExpectedUnownedForTesting&) = delete;
    ~ScopedExpectedUnownedForTesting();

   private:
    const std::string surface_name_;
  };

 private:
  SurfaceAudit();
  ~SurfaceAudit() override;
  void Judge(views::Widget* widget);

  // TangentTabSurfaces::Observer: judges each surface once, when it is
  // registered. A surface no window can ever show is reported unowned and
  // dismissed, so the page's request ends instead of hanging.
  void OnTabSurfacesChanged(content::WebContents* contents) override;

  struct PageWidget {
    base::WeakPtr<views::Widget> widget;
    base::WeakPtr<content::WebContents> page;
  };
  std::vector<PageWidget> page_widgets_;
  views::AnyWidgetObserver observer_;
  // Surface ids are minted in order and every registration notifies, so
  // every id up to this one has been judged.
  uint64_t judged_through_ = 0;
  std::map<std::string, int> unowned_counts_;
  std::set<std::string> tolerated_reported_;
};

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_SURFACE_AUDIT_H_
