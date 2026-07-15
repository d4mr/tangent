// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/tangent_commands.h"

#include "base/logging.h"
#include "build/build_config.h"
#include "chrome/app/chrome_command_ids.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "tangent/browser/tangent_features.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "ui/views/view_utils.h"

namespace tangent {

namespace {

// These commands act on the physical window the user can see. Everything
// else acts on browser/profile/tab/page state and therefore follows the
// displayed WebContents to its owning Browser.
bool IsVisibleWindowCommand(int command_id) {
  switch (command_id) {
    case IDC_CLOSE_WINDOW:
    case IDC_FULLSCREEN:
    case IDC_NAME_WINDOW:
    case IDC_MINIMIZE_WINDOW:
    case IDC_MAXIMIZE_WINDOW:
#if BUILDFLAG(IS_LINUX) || BUILDFLAG(IS_WIN)
    case IDC_RESTORE_WINDOW:
#endif
    case IDC_TOGGLE_FULLSCREEN_TOOLBAR:
    case IDC_EXIT:
      return true;
    default:
      return false;
  }
}

}  // namespace

bool MaybeHandleBrowserCommand(Browser* browser, int command_id) {
  VLOG(0) << "Tangent: MaybeHandleBrowserCommand id=" << command_id;
  BrowserView* view = BrowserView::GetBrowserViewForBrowser(browser);
  if (!view) {
    return false;
  }
  TangentBrowserView* tangent_view =
      views::AsViewClass<TangentBrowserView>(view);
  if (!tangent_view) {
    return false;
  }
  return tangent_view->HandleBrowserCommand(command_id);
}

Browser* BrowserForUnhandledCommand(Browser* browser, int command_id) {
  if (!browser) {
    return browser;
  }
  BrowserView* view = BrowserView::GetBrowserViewForBrowser(browser);
  auto* tangent_view =
      view ? views::AsViewClass<TangentBrowserView>(view) : nullptr;
  if (IsVisibleWindowCommand(command_id)) {
    if (!tangent_view || !tangent_view->is_headless_home_browser()) {
      return browser;
    }
    // AppKit may originate a key equivalent from the hidden owner of a
    // transplanted native view. Resolve physical-window commands back to the
    // visible host instead of trying to close/fullscreen a headless window.
    for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
      if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
          window->IsDeleteScheduled()) {
        continue;
      }
      Browser* candidate_browser = window->GetBrowserForMigrationOnly();
      BrowserView* candidate_view =
          candidate_browser
              ? BrowserView::GetBrowserViewForBrowser(candidate_browser)
              : nullptr;
      auto* candidate =
          candidate_view
              ? views::AsViewClass<TangentBrowserView>(candidate_view)
              : nullptr;
      if (candidate && candidate != tangent_view &&
          candidate->has_gpui_bridge() &&
          candidate->EffectiveCommandBrowser() == browser) {
        return candidate_browser;
      }
    }
    return browser;
  }
  return tangent_view ? tangent_view->EffectiveCommandBrowser() : browser;
}

bool ShouldKeepEmptyWindowOpen(Browser* browser) {
  BrowserView* view = BrowserView::GetBrowserViewForBrowser(browser);
  if (!view) {
    return false;
  }
  TangentBrowserView* tangent_view =
      views::AsViewClass<TangentBrowserView>(view);
  if (!tangent_view) {
    return false;
  }
  // A synchronous tab handoff and ghost mode (a donated last tab) always keep
  // the donor window. The explicit handoff guard is structural: it covers the
  // detach/insert observer fan-out even if the visible ghost state changes.
  // Under the no-NTP flag, ANY zero-tab window stays open in the empty state
  // instead of closing — but only with a live GPUI bridge (otherwise there is
  // no empty surface and the window would be an invisible zombie; mirrors the
  // !gpui_handle_ bail in EnterGhostMode).
  // Headless per-profile home browsers (cross-profile view transplant) carry
  // NO GPUI bridge by design (MarkHeadlessHomeBrowser tears it down), but a
  // home whose strip empties must stay resident: the visible window may still
  // display one of its profile's spaces (settling into that space's empty
  // Landing), and the next tab open / transplant reuses the home instead of
  // recreating it. It is deliberately invisible, so the zombie concern above
  // does not apply.
  return tangent_view->tab_handoff_in_progress() ||
         tangent_view->ghost_active() ||
         tangent_view->is_headless_home_browser() ||
         (tangent::kTangentNewTabPageDisabled &&
          tangent_view->has_gpui_bridge());
}

}  // namespace tangent
