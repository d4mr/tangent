// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_SURFACE_AUDIT_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_SURFACE_AUDIT_H_

#include <map>
#include <string>
#include <string_view>

#include "ui/views/widget/any_widget_observer.h"

namespace views {
class Widget;
}

namespace tangent::surfaces {

// How the audit classified one shown widget.
enum class SurfaceDisposition {
  // A Tangent window frame (TangentBrowserView and the DevTools windows it
  // docks), not a surface.
  kFrame,
  // A surface Tangent draws itself.
  kOwned,
  // Deliberately native (macOS panels) or stock-and-tracked: listed with a
  // reason, reported once per class per run.
  kTolerated,
  // Anything else. Reported at ERROR every time; CHECKs under
  // --tangent-strict-surfaces.
  kUnowned,
};

// Observes every views::Widget shown in the process and classifies it. One
// instance per process, started with the first Tangent window. Uses
// AnyWidgetObserver, the production observer Chromium's own breadcrumb
// logger uses (apply-wiring adds the passkey friendship).
class SurfaceAudit {
 public:
  static void EnsureStarted();

  // The surface name the audit uses for `widget`: the class of its contents
  // view, refined past generic containers. Exposed for tests.
  static std::string SurfaceNameOf(views::Widget* widget);
  static SurfaceDisposition Classify(views::Widget* widget,
                                     std::string_view surface_name);

  // Reports a surface Chromium raised outside any widget (an infobar kind, a
  // download warning the card cannot answer) that no adapter draws: kUnowned,
  // with the widget audit's log and strict CHECK.
  static void ReportUnowned(std::string_view surface_name);

  // Number of times each surface name was seen as kUnowned in this process.
  static const std::map<std::string, int>& UnownedCountsForTesting();

 private:
  SurfaceAudit();
  void OnWidgetShown(views::Widget* widget);

  views::AnyWidgetObserver observer_;
  std::map<std::string, int> unowned_counts_;
  std::map<std::string, bool> tolerated_reported_;
};

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_SURFACE_AUDIT_H_
