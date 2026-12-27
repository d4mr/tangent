// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_surface_audit.h"

#include <array>
#include <map>
#include <string>
#include <utility>
#include <variant>

#include "base/check.h"
#include "base/command_line.h"
#include "base/functional/bind.h"
#include "base/location.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/strings/strcat.h"
#include "base/strings/string_util.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "components/infobars/core/infobar_delegate.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/surfaces/tangent_unowned_presentation.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/tangent_switches.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "third_party/abseil-cpp/absl/functional/overload.h"
#include "ui/base/class_property.h"
#include "ui/views/view.h"
#include "ui/views/view_utils.h"
#include "ui/views/widget/widget.h"
#include "ui/views/widget/widget_delegate.h"

namespace tangent::surfaces {

namespace {

// A kTolerated surface.
struct Rule {
  std::string_view surface_name;
  // Why this surface is allowed to appear at all: debt with an owner in
  // docs/surfaces.md, or a native panel kept on purpose.
  std::string_view reason;
};

// Seeded from what Tangent knowingly still shows. Everything not listed is
// kUnowned: the point of the audit is that an unknown surface is loud.
constexpr std::array<Rule, 3> kRules = {{
    {"PageInfoBubbleView",
     "stock site-info bubble anchored under the GPUI site button; replace "
     "(owned-surfaces)"},
    {"JavaScriptTabModalDialogViewViews",
     "stock JS alert/confirm/prompt, redirected into the visible window; "
     "replace"},
    {"StockInfoBarStrip",
     "Tangent's own window over an attached Peek page holding the Peek "
     "tab's unowned stock infobars (each reported as infobar:<id>); goes "
     "when every infobar kind is a card (owned-surfaces)"},
}};

// The unowned surfaces Tangent knowingly shows as stock Chromium UI on the
// visible window presenting their tab (docs/surfaces.md, "Unowned surfaces
// show through"). They are still kUnowned, logged at ERROR every time and
// counted; listing one only keeps --tangent-strict-surfaces from failing the
// process for it. A name off this list still fails every test, and so does any
// `hidden-host:` name: a surface left on a window nobody sees is never
// known-good.
struct KnownUnowned {
  std::string_view surface_name;
  // Why it may show as stock for now, and what owning it would take.
  std::string_view reason;
};

// infobars::InfoBarDelegate::InfoBarIdentifier values are stable ("never
// renumber", infobar_delegate.h); the static_assert catches it if one moves.
static_assert(infobars::InfoBarDelegate::TAB_SHARING_INFOBAR_DELEGATE == 93);

constexpr std::array<KnownUnowned, 2> kKnownUnowned = {{
    {"QRCodeGeneratorBubble",
     "stock QR code bubble, hung from the presenting pane's top edge; no "
     "GPUI share sheet yet"},
    {"infobar:93",
     "stock tab-sharing infobar (TAB_SHARING_INFOBAR_DELEGATE) in the "
     "presenting pane's strip; its buttons have no card kind yet"},
}};

constexpr std::string_view kHiddenHostPrefix = "hidden-host:";

// Deduplicate the diagnostic on this widget only. Its current parent is
// always read from Views, including after a web-modal HostChanged().
DEFINE_UI_CLASS_PROPERTY_KEY(bool, kReportedHiddenHost, false)

SurfaceAudit* g_audit = nullptr;

std::map<std::string, int>& ExpectedUnowned() {
  static base::NoDestructor<std::map<std::string, int>> expected;
  return *expected;
}

bool IsKnownUnowned(std::string_view surface_name) {
  if (base::StartsWith(surface_name, kHiddenHostPrefix)) {
    return false;
  }
  for (const KnownUnowned& known : kKnownUnowned) {
    if (known.surface_name == surface_name) {
      return true;
    }
  }
  return false;
}

// Whether an unowned `surface_name` must fail the process.
bool StrictFor(const std::string& surface_name) {
  return base::CommandLine::ForCurrentProcess()->HasSwitch(
             switches::kTangentStrictSurfaces) &&
         !IsKnownUnowned(surface_name) &&
         !ExpectedUnowned().contains(surface_name);
}

// Whether the browser whose window `widget` shows in is a hidden host: its
// own, for a frame, else the frame its parent chain ends in (a bubble or
// dialog anchored there).
bool OnHiddenHost(views::Widget* widget) {
  for (views::Widget* w = widget; w; w = w->parent()) {
    if (BrowserView* view =
            BrowserView::GetBrowserViewForNativeWindow(w->GetNativeWindow())) {
      return IsInternalBrowser(view->browser());
    }
  }
  return false;
}

std::string_view KindName(const SurfaceFacts& facts) {
  return std::visit(
      absl::Overload{
          [](const PermissionPromptFacts&) { return "permission"; },
          [](const ExtensionInstallFacts&) { return "extension-install"; },
          [](const FedCmFacts&) { return "fedcm"; },
          [](const DeviceChooserFacts&) { return "device-chooser"; },
          [](const HttpAuthFacts&) { return "http-auth"; },
          [](const DownloadWarningFacts&) { return "download-warning"; },
          [](const InfoBarFacts&) { return "infobar"; },
          [](const FindFacts&) { return "find"; },
          [](const AddressSaveFacts&) { return "address-save"; },
          [](const PasswordSaveFacts&) { return "password-save"; },
          [](const SadTabFacts&) { return "sad-tab"; },
          [](const ContentChipFacts&) { return "content-chip"; },
      },
      facts);
}

// A dialog or bubble: Chromium builds one only to show it, and its show
// can be deferred (a sheet waits for its parent, a bubble for its anchor),
// so it is judged when built.
bool IsDialog(views::Widget* widget) {
  views::WidgetDelegate* delegate = widget->widget_delegate();
  return delegate && delegate->AsDialogDelegate();
}

// The surface name the audit uses for `widget`: the class of its contents
// view, refined past generic containers.
std::string SurfaceNameOf(views::Widget* widget) {
  // Video PiP uses a plain View. Never exempt every View to test PiP.
  if (widget->GetName() == "PictureInPictureWindow") {
    return widget->GetName();
  }
  // SubtleNotificationView::CreatePopupWidget installs its contents on
  // the widget after Init. Its default delegate manufactures an unrelated
  // plain View when asked. Report the actual notice, still as unowned.
  if (auto* contents = widget->GetContentsView();
      contents && contents->GetClassName() == "SubtleNotificationView") {
    return std::string(contents->GetClassName());
  }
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

}  // namespace

// static
void SurfaceAudit::EnsureStarted() {
  if (!g_audit) {
    g_audit = new SurfaceAudit();  // Process lifetime, intentionally leaked.
  }
}

SurfaceAudit::SurfaceAudit() : observer_(views::AnyWidgetPasskey()) {
  observer_.set_initialized_callback(base::BindRepeating(
      [](SurfaceAudit* audit, views::Widget* widget) {
        if (IsDialog(widget)) {
          if (auto* page = StockSurfaceTab(widget->widget_delegate())) {
            TrackPageWidget(widget, page);
          }
          audit->Judge(widget);
        }
      },
      base::Unretained(this)));
  observer_.set_shown_callback(base::BindRepeating(
      [](SurfaceAudit* audit, views::Widget* widget) {
        if (IsDialog(widget)) {
          CheckPageWidgets();
        }
        if (!IsDialog(widget) ||
            (OnHiddenHost(widget) && !widget->GetProperty(kReportedHiddenHost))) {
          audit->Judge(widget);
        }
      },
      base::Unretained(this)));
  TangentTabSurfaces::AddObserver(this);
}

// static
void SurfaceAudit::TrackPageWidget(views::Widget* widget,
                                   content::WebContents* page) {
  if (!g_audit || !page) {
    return;
  }
  std::erase_if(g_audit->page_widgets_, [widget](const PageWidget& entry) {
    return !entry.widget || entry.widget.get() == widget;
  });
  g_audit->page_widgets_.push_back({widget->GetWeakPtr(), page->GetWeakPtr()});
}

// static
void SurfaceAudit::CheckPageWidgets() {
  if (!g_audit) {
    return;
  }
  for (const auto& [widget, page] : g_audit->page_widgets_) {
    if (!widget || widget->IsClosed() || !widget->IsVisible()) {
      continue;
    }
    for (auto* parent = widget->parent(); parent; parent = parent->parent()) {
      auto* view = BrowserView::GetBrowserViewForNativeWindow(
          parent->GetNativeWindow());
      auto* registry = DisplayContextRegistry::GetInstance();
      if (!view || !parent->IsVisible() || !registry->IsViewport(view->browser())) {
        continue;
      }
      if (!page || registry->ForContents(page.get()).viewport_browser !=
                       BrowserForInterface(view->browser())) {
        ReportUnowned(base::StrCat({"wrong-viewport:", SurfaceNameOf(widget.get())}));
      }
      break;
    }
  }
}

SurfaceAudit::~SurfaceAudit() {
  TangentTabSurfaces::RemoveObserver(this);
}

// static
SurfaceDisposition SurfaceAudit::Classify(views::Widget* widget,
                                          std::string_view surface_name) {
  if (widget->is_top_level() &&
      BrowserView::GetBrowserViewForNativeWindow(widget->GetNativeWindow())) {
    return SurfaceDisposition::kFrame;
  }
  if (surface_name == "TangentAutoPipCardView") {
    return SurfaceDisposition::kFrame;
  }
  // A rule tolerates a stock surface because it shows; on a hidden host's
  // window nobody sees it.
  if (OnHiddenHost(widget)) {
    return SurfaceDisposition::kUnowned;
  }
  for (const Rule& rule : kRules) {
    if (rule.surface_name == surface_name) {
      return SurfaceDisposition::kTolerated;
    }
  }
  return SurfaceDisposition::kUnowned;
}

void SurfaceAudit::Judge(views::Widget* widget) {
  std::string name = SurfaceNameOf(widget);
  switch (Classify(widget, name)) {
    case SurfaceDisposition::kFrame:
      return;
    case SurfaceDisposition::kTolerated:
      if (tolerated_reported_.insert(name).second) {
        LOG(WARNING) << "tangent-tolerated-surface: " << name;
      }
      return;
    case SurfaceDisposition::kUnowned:
      // A surface left on a window nobody sees is its own, never-known
      // failure (PresentUnownedSurface found no viewport for its tab).
      if (OnHiddenHost(widget)) {
        widget->SetProperty(kReportedHiddenHost, true);
        name = base::StrCat({kHiddenHostPrefix, name});
      }
      ++unowned_counts_[name];
      LOG(ERROR) << "tangent-unowned-surface: " << name
                 << " (widget name '" << widget->GetName()
                 << "'): Chromium showed UI Tangent does not draw"
                 << (IsKnownUnowned(name) ? " (known, shown as stock)" : "")
                 << "; see docs/surfaces.md";
      CHECK(!StrictFor(name)) << "unowned surface under "
                                 "--tangent-strict-surfaces: "
                              << name;
      return;
  }
}

// static
SurfaceReach SurfaceAudit::ReachOf(content::WebContents* contents,
                                   const SurfaceFacts& facts) {
  if (DisplayContextRegistry::GetInstance()->ForContents(contents).contents) {
    return SurfaceReach::kShown;
  }
  // Which host holds the contents is Chromium's TabModel fact; the host's
  // role says whether a window can ever show it.
  tabs::TabInterface* tab = tabs::TabInterface::MaybeGetFromContents(contents);
  BrowserWindowInterface* host = tab ? tab->GetBrowserWindowInterface() : nullptr;
  if (!host) {
    return SurfaceReach::kNever;
  }
  if (GetInternalBrowserRole(host->GetSessionID().id()) ==
      InternalBrowserRole::kPeek) {
    // A Peek page shows only while a viewport has it attached, and then
    // only the kinds the Peek card draws.
    return RendersOverPeek(facts) && TangentBrowserView::ShowingPeekHost(
                                         BrowserForInterface(host))
               ? SurfaceReach::kShown
               : SurfaceReach::kNever;
  }
  return SurfaceReach::kWaiting;
}

void SurfaceAudit::OnTabSurfacesChanged(content::WebContents* contents) {
  for (const Surface& surface : TangentTabSurfaces::SurfacesOf(contents)) {
    if (surface.id.value() <= judged_through_) {
      continue;
    }
    judged_through_ = surface.id.value();
    const std::string_view kind = KindName(surface.facts);
    switch (ReachOf(contents, surface.facts)) {
      case SurfaceReach::kShown:
        break;
      case SurfaceReach::kWaiting:
        LOG(WARNING) << "tangent-undisplayed-surface: " << kind
                     << " waits until a window shows its tab";
        break;
      case SurfaceReach::kNever:
        ReportUnowned(base::StrCat({"undisplayable:", kind}));
        // Observers may not dispatch; the answer runs as its own task.
        base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
            FROM_HERE,
            base::BindOnce(
                [](base::WeakPtr<content::WebContents> contents, SurfaceId id) {
                  if (contents &&
                      !TangentTabSurfaces::Dispatch(contents.get(), id,
                                                    SurfaceAction::kDismiss)) {
                    VLOG(1) << "tangent-surfaces: undisplayable surface "
                            << id.value() << " cannot be dismissed";
                  }
                },
                contents->GetWeakPtr(), surface.id));
        break;
    }
  }
}

// static
void SurfaceAudit::ReportUnowned(std::string_view surface_name) {
  const std::string name(surface_name);
  if (g_audit) {
    ++g_audit->unowned_counts_[name];
  }
  LOG(ERROR) << "tangent-unowned-surface: " << name
             << ": Chromium raised UI Tangent does not draw"
             << (IsKnownUnowned(name) ? " (known, shown as stock)" : "")
             << "; see docs/surfaces.md";
  CHECK(!StrictFor(name)) << "unowned surface under "
                             "--tangent-strict-surfaces: "
                          << name;
}

SurfaceAudit::ScopedExpectedUnownedForTesting::
    ScopedExpectedUnownedForTesting(std::string surface_name)
    : surface_name_(std::move(surface_name)) {
  ++ExpectedUnowned()[surface_name_];
}

SurfaceAudit::ScopedExpectedUnownedForTesting::
    ~ScopedExpectedUnownedForTesting() {
  auto it = ExpectedUnowned().find(surface_name_);
  CHECK(it != ExpectedUnowned().end());
  if (--it->second == 0) {
    ExpectedUnowned().erase(it);
  }
}

// static
bool SurfaceAudit::IsKnownUnownedForTesting(std::string_view surface_name) {
  return IsKnownUnowned(surface_name);
}

// static
const std::map<std::string, int>& SurfaceAudit::UnownedCountsForTesting() {
  static const base::NoDestructor<std::map<std::string, int>> kEmpty;
  return g_audit ? g_audit->unowned_counts_ : *kEmpty;
}

}  // namespace tangent::surfaces
