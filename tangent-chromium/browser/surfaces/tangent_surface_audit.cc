// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_surface_audit.h"

#include <array>

#include "base/check.h"
#include "base/command_line.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "tangent/browser/tangent_switches.h"
#include "ui/views/view.h"
#include "ui/views/widget/widget.h"
#include "ui/views/widget/widget_delegate.h"

namespace tangent::surfaces {

namespace {

struct Rule {
  std::string_view surface_name;
  SurfaceDisposition disposition;
  // Why this surface is allowed to appear at all. Every kTolerated entry is
  // debt with an owner in docs/owned-surfaces.md §6, or a native panel kept on
  // purpose.
  std::string_view reason;
};

// Seeded from what Tangent knowingly still shows. Everything not listed is
// kUnowned: the point of the audit is that an unknown surface is loud.
constexpr std::array<Rule, 2> kRules = {{
    {"PageInfoBubbleView", SurfaceDisposition::kTolerated,
     "stock site-info bubble anchored under the GPUI site button; replace "
     "(owned-surfaces)"},
    {"JavaScriptTabModalDialogViewViews", SurfaceDisposition::kTolerated,
     "stock JS alert/confirm/prompt, redirected into the visible window; "
     "replace"},
}};

SurfaceAudit* g_audit = nullptr;

bool StrictSurfaces() {
  return base::CommandLine::ForCurrentProcess()->HasSwitch(
      switches::kTangentStrictSurfaces);
}

}  // namespace

// static
void SurfaceAudit::EnsureStarted() {
  if (!g_audit) {
    g_audit = new SurfaceAudit();  // Process lifetime, intentionally leaked.
  }
}

SurfaceAudit::SurfaceAudit() : observer_(views::AnyWidgetPasskey()) {
  observer_.set_shown_callback(base::BindRepeating(
      &SurfaceAudit::OnWidgetShown, base::Unretained(this)));
}

// static
std::string SurfaceAudit::SurfaceNameOf(views::Widget* widget) {
  // Dialogs and bubbles put the interesting class behind generic containers
  // (NonClientView -> ClientView -> ...); the delegate's own contents view is
  // the innermost one, e.g. PageInfoBubbleView.
  if (views::WidgetDelegate* delegate = widget->widget_delegate()) {
    if (views::View* inner = delegate->GetContentsView()) {
      return std::string(inner->GetClassName());
    }
  }
  if (views::View* contents = widget->GetContentsView()) {
    return std::string(contents->GetClassName());
  }
  return "<no contents>:" + widget->GetName();
}

// static
SurfaceDisposition SurfaceAudit::Classify(views::Widget* widget,
                                          std::string_view surface_name) {
  if (widget->is_top_level() &&
      BrowserView::GetBrowserViewForNativeWindow(widget->GetNativeWindow())) {
    return SurfaceDisposition::kFrame;
  }
  for (const Rule& rule : kRules) {
    if (rule.surface_name == surface_name) {
      return rule.disposition;
    }
  }
  return SurfaceDisposition::kUnowned;
}

void SurfaceAudit::OnWidgetShown(views::Widget* widget) {
  const std::string name = SurfaceNameOf(widget);
  switch (Classify(widget, name)) {
    case SurfaceDisposition::kFrame:
    case SurfaceDisposition::kOwned:
      return;
    case SurfaceDisposition::kTolerated:
      if (!tolerated_reported_[name]) {
        tolerated_reported_[name] = true;
        LOG(WARNING) << "tangent-tolerated-surface: " << name;
      }
      return;
    case SurfaceDisposition::kUnowned:
      ++unowned_counts_[name];
      LOG(ERROR) << "tangent-unowned-surface: " << name
                 << " (widget name '" << widget->GetName()
                 << "'): Chromium showed UI Tangent does not draw; see "
                    "docs/owned-surfaces.md";
      CHECK(!StrictSurfaces()) << "unowned surface under "
                                  "--tangent-strict-surfaces: "
                               << name;
      return;
  }
}

// static
void SurfaceAudit::ReportUnowned(std::string_view surface_name) {
  const std::string name(surface_name);
  if (g_audit) {
    ++g_audit->unowned_counts_[name];
  }
  LOG(ERROR) << "tangent-unowned-surface: " << name
             << ": Chromium raised UI Tangent does not draw; see "
                "docs/owned-surfaces.md";
  CHECK(!StrictSurfaces()) << "unowned surface under "
                              "--tangent-strict-surfaces: "
                           << name;
}

// static
const std::map<std::string, int>& SurfaceAudit::UnownedCountsForTesting() {
  static const base::NoDestructor<std::map<std::string, int>> kEmpty;
  return g_audit ? g_audit->unowned_counts_ : *kEmpty;
}

}  // namespace tangent::surfaces
