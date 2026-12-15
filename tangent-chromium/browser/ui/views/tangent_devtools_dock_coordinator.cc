// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_devtools_dock_coordinator.h"

#include <algorithm>
#include <optional>
#include <set>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/memory/raw_ptr.h"
#include "base/no_destructor.h"
#include "base/strings/strcat.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/devtools/devtools_contents_resizing_strategy.h"
#include "chrome/browser/devtools/devtools_settings.h"
#include "chrome/browser/devtools/devtools_ui_controller.h"
#include "chrome/browser/devtools/devtools_window.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/global_browser_collection.h"
#include "components/pref_registry/pref_registry_syncable.h"
#include "components/sessions/core/session_id.h"
#include "content/public/browser/browser_thread.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_devtools_dock_presenter.h"

namespace tangent {
namespace {

struct DesiredPane {
  raw_ptr<TangentBrowserView> view = nullptr;
  int pane = 0;
  raw_ptr<content::WebContents> inspected = nullptr;
  // The docked frontend (null while undocked) and the toolbox beneath the
  // page, with the page's bounds inside it (DevToolsContentsResizingStrategy).
  raw_ptr<content::WebContents> frontend = nullptr;
  raw_ptr<content::WebContents> toolbox = nullptr;
  gfx::Rect page_bounds;
};

// A dock state the frontend stored, as the window's side is named.
std::string_view DockSideName(devtools::DockSide side) {
  switch (side) {
    case devtools::DockSide::kRight:
      return "right";
    case devtools::DockSide::kBottom:
      return "bottom";
    case devtools::DockSide::kLeft:
      return "left";
    case devtools::DockSide::kNone:
      return "undocked";
  }
}

}  // namespace

void RegisterDevToolsDockPrefs(user_prefs::PrefRegistrySyncable* registry) {
  registry->RegisterDictionaryPref(kDevToolsDockPref);
}

TangentDevToolsDockCoordinator::TangentDevToolsDockCoordinator() = default;
TangentDevToolsDockCoordinator::~TangentDevToolsDockCoordinator() = default;

// static
TangentDevToolsDockCoordinator*
TangentDevToolsDockCoordinator::GetInstance() {
  static base::NoDestructor<TangentDevToolsDockCoordinator> coordinator;
  return coordinator.get();
}

bool TangentDevToolsDockCoordinator::CanDock(
    content::WebContents* inspected_contents) {
  // Dockable where it is presented, or when no Browser owns it at all.
  return inspected_contents &&
         (PresentationBrowserForContents(inspected_contents) ||
          !GlobalBrowserCollection::GetInstance()->FindBrowserWithTab(
              inspected_contents));
}

void TangentDevToolsDockCoordinator::ResolveCreateTarget(
    content::WebContents* inspected_contents,
    bool* can_dock,
    SessionID* activation_browser_session_id) {
  if (!CanDock(inspected_contents)) {
    *can_dock = false;
  }
  BrowserWindowInterface* presentation =
      PresentationBrowserForContents(inspected_contents);
  *activation_browser_session_id =
      presentation ? presentation->GetSessionID() : SessionID::InvalidValue();
}

std::optional<BrowserWindow*>
TangentDevToolsDockCoordinator::InspectedBrowserWindow(
    content::WebContents* inspected_contents) {
  if (!inspected_contents) {
    return std::nullopt;
  }
  BrowserWindowInterface* presentation =
      PresentationBrowserForContents(inspected_contents);
  if (presentation ==
      GlobalBrowserCollection::GetInstance()->FindBrowserWithTab(
          inspected_contents)) {
    return std::nullopt;
  }
  return presentation ? BrowserWindow::FromBrowser(presentation) : nullptr;
}

BrowserWindowInterface*
TangentDevToolsDockCoordinator::PresentationBrowserForContents(
    content::WebContents* inspected_contents) {
  DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
  if (!inspected_contents) {
    return nullptr;
  }
  const DisplayContext context =
      DisplayContextRegistry::GetInstance()->ForContents(inspected_contents);
  if (context.contents == inspected_contents && context.viewport_browser) {
    return context.viewport_browser;
  }
  BrowserWindowInterface* owner =
      GlobalBrowserCollection::GetInstance()->FindBrowserWithTab(
          inspected_contents);
  return owner && !IsInternalBrowser(owner) ? owner : nullptr;
}

bool TangentDevToolsDockCoordinator::HostsNativeSplit(
    content::WebContents* inspected_contents) {
  return inspected_contents &&
         TangentBrowserView::ForBrowser(
             PresentationBrowserForContents(inspected_contents));
}

bool TangentDevToolsDockCoordinator::DockRequested(DevToolsWindow* window,
                                                   bool dock_requested,
                                                   bool load_completed) {
  DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
  content::WebContents* inspected = window->GetInspectedWebContents();
  TangentBrowserView* view =
      inspected ? TangentBrowserView::ForBrowser(
                      PresentationBrowserForContents(inspected))
                : nullptr;
  if (!window->tangent_split()) {
    return dock_requested && !view;
  }
  if (!view || !view->devtools_dock_side()) {
    // No window shows the tab: as in stock, a docked frontend waits, hidden,
    // and the window that next presents it converges it on its side.
    return dock_requested;
  }
  if (load_completed) {
    // The frontend stored the side it wants just before asking, over the
    // same channel. It enters the window's gateway; the drain then pushes
    // the window's side back to every frontend it presents, this one too.
    view->ChooseDevToolsDockSide(DockSideName(DevToolsSettings::GetDockSide(
        Profile::FromBrowserContext(
            window->GetDevToolsWebContents()->GetBrowserContext()))));
    RequestRefresh(inspected);
  }
  return view->devtools_dock_side() != "undocked";
}

void TangentDevToolsDockCoordinator::ProjectDockSide(
    content::WebContents* frontend,
    base::DictValue& preferences) {
  DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
  DevToolsWindow* window =
      frontend ? DevToolsWindow::AsDevToolsWindow(frontend) : nullptr;
  if (!window || !window->tangent_split()) {
    return;
  }
  TangentBrowserView* view = TangentBrowserView::ForBrowser(
      PresentationBrowserForContents(window->GetInspectedWebContents()));
  if (const std::optional<std::string_view> side =
          view ? view->devtools_dock_side() : std::nullopt) {
    // Stored as the frontend stores it: a JSON string.
    preferences.Set("currentDockState", base::StrCat({"\"", *side, "\""}));
  }
}

void TangentDevToolsDockCoordinator::RequestRefresh(
    content::WebContents* changed_contents) {
  DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
  if (changed_contents &&
      std::ranges::none_of(
          changed_contents_,
          [changed_contents](
              const base::WeakPtr<content::WebContents>& pending) {
            return pending.get() == changed_contents;
          })) {
    changed_contents_.push_back(changed_contents->GetWeakPtr());
  }
  if (refreshing_) {
    refresh_again_ = true;
    return;
  }
  if (refresh_posted_) {
    return;
  }
  refresh_posted_ = true;
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE,
      base::BindOnce(&TangentDevToolsDockCoordinator::RunRefresh,
                     base::Unretained(this)));
}

void TangentDevToolsDockCoordinator::RunRefresh() {
  DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
  refresh_posted_ = false;
  if (refreshing_) {
    refresh_again_ = true;
    return;
  }
  refreshing_ = true;
  refresh_again_ = false;
  std::vector<base::WeakPtr<content::WebContents>> changed_contents;
  changed_contents.swap(changed_contents_);
  ConvergeDockStates();
  RefreshAllEndpoints();
  RefreshStockEndpoints(std::move(changed_contents));
  refreshing_ = false;
  if (refresh_again_) {
    refresh_again_ = false;
    RequestRefresh();
  }
}

void TangentDevToolsDockCoordinator::ConvergeDockStates() {
  // Collected first: docking or undocking creates and closes windows, which
  // must not happen while the viewports are being walked.
  std::vector<std::pair<base::WeakPtr<content::WebContents>, std::string>>
      presented;
  for (const DisplayContext& viewport :
       DisplayContextRegistry::GetInstance()->All()) {
    TangentBrowserView* view =
        TangentBrowserView::ForBrowser(viewport.viewport_browser);
    TransplantController* transplant =
        view ? view->transplant_controller() : nullptr;
    const std::optional<std::string_view> side =
        view ? view->devtools_dock_side() : std::nullopt;
    if (!transplant || !side) {
      continue;
    }
    for (int pane = 0; pane < TransplantController::kMaxPanes; ++pane) {
      content::WebContents* inspected = transplant->pane_contents(pane);
      if (inspected &&
          DisplayContextRegistry::GetInstance()
                  ->ForContents(inspected)
                  .viewport_browser == viewport.viewport_browser) {
        presented.emplace_back(inspected->GetWeakPtr(), std::string(*side));
      }
    }
  }
  for (const auto& [weak_inspected, side] : presented) {
    DevToolsWindow* window =
        weak_inspected ? DevToolsWindow::GetInstanceForInspectedWebContents(
                             weak_inspected.get())
                       : nullptr;
    if (window) {
      // A frontend without tangent_split cannot show Tangent's split.
      window->TangentConverge(window->tangent_split() && side != "undocked",
                              side);
    }
  }
}

void TangentDevToolsDockCoordinator::RefreshAllEndpoints() {
  std::vector<DesiredPane> desired;
  std::set<content::WebContents*> assigned_frontends;
  std::set<content::WebContents*> duplicate_frontends;

  for (const DisplayContext& viewport :
       DisplayContextRegistry::GetInstance()->All()) {
    TangentBrowserView* view =
        TangentBrowserView::ForBrowser(viewport.viewport_browser);
    TangentDevToolsDockPresenter* presenter =
        view ? view->devtools_dock_presenter() : nullptr;
    TransplantController* transplant =
        view ? view->transplant_controller() : nullptr;
    if (!view || !presenter || !transplant) {
      continue;
    }

    for (int pane = 0; pane < TransplantController::kMaxPanes; ++pane) {
      DesiredPane target;
      target.view = view;
      target.pane = pane;
      target.inspected = transplant->pane_contents(pane);

      if (target.inspected) {
        const DisplayContext presenting =
            DisplayContextRegistry::GetInstance()->ForContents(
                target.inspected);
        if (presenting.viewport_browser == viewport.viewport_browser &&
            presenting.contents == target.inspected) {
          // The split's geometry is GPUI's (devtools_dock.rs); the stock
          // resizing strategy only places the page inside the toolbox (the
          // device toolbar's emulated viewport).
          DevToolsContentsResizingStrategy strategy;
          content::WebContents* in_tab = DevToolsWindow::GetInTabWebContents(
              target.inspected, &strategy);
          DevToolsWindow* window =
              in_tab ? DevToolsWindow::GetInstanceForInspectedWebContents(
                           target.inspected)
                     : nullptr;
          if (window && window->tangent_split()) {
            target.frontend = window->IsDocked() ? in_tab : nullptr;
            target.toolbox = window->tangent_toolbox();
            target.page_bounds = strategy.bounds();
          }
          for (content::WebContents* contents :
               {target.frontend.get(), target.toolbox.get()}) {
            if (contents && !assigned_frontends.insert(contents).second) {
              duplicate_frontends.insert(contents);
            }
          }
        }
      }
      desired.push_back(std::move(target));
    }
  }

  if (!duplicate_frontends.empty()) {
    LOG(ERROR) << "tangent-diag: DevTools frontend resolved to multiple "
                  "dock panes; failing every ambiguous endpoint closed";
    for (DesiredPane& target : desired) {
      if (duplicate_frontends.contains(target.frontend) ||
          duplicate_frontends.contains(target.toolbox)) {
        target.frontend = nullptr;
        target.toolbox = nullptr;
      }
    }
  }

  // Displacement/claim transfer ordering: every losing or changing endpoint
  // is unbound before any winner binds the same frontend.
  for (const DesiredPane& target : desired) {
    TangentDevToolsDockPresenter* presenter =
        target.view ? target.view->devtools_dock_presenter() : nullptr;
    if (!presenter) {
      continue;
    }
    if (presenter->BoundInspectedContents(target.pane) != target.inspected ||
        presenter->BoundFrontendContents(target.pane) != target.frontend ||
        presenter->BoundToolboxContents(target.pane) != target.toolbox) {
      presenter->DetachPane(target.pane);
    }
  }

  for (const DesiredPane& target : desired) {
    if (!target.view || !target.inspected ||
        (!target.frontend && !target.toolbox)) {
      continue;
    }
    TangentDevToolsDockPresenter* presenter =
        target.view->devtools_dock_presenter();
    if (!presenter) {
      continue;
    }
    const DevToolsDockAttachmentReceipt receipt =
        presenter->AttachPane(target.pane, target.inspected, target.frontend,
                              target.toolbox, target.page_bounds);
    if (!receipt.verified()) {
      LOG(ERROR) << "tangent-diag: dock attach receipt failed pane="
                 << target.pane
                 << " identity=" << receipt.frontend_identity
                 << " binding=" << receipt.web_view_binding
                 << " parent=" << receipt.native_parent_matches
                 << " window=" << receipt.native_window_matches
                 << " toolbox=" << receipt.toolbox_binding
                 << " beneath=" << receipt.toolbox_beneath_page
                 << " pane_match=" << receipt.pane_matches
                 << "; keeping DevTools docked-but-hidden";
      presenter->DetachPane(target.pane);
    }
  }
}

void TangentDevToolsDockCoordinator::RefreshStockEndpoints(
    std::vector<base::WeakPtr<content::WebContents>> changed_contents) {
  for (const base::WeakPtr<content::WebContents>& weak_contents :
       changed_contents) {
    content::WebContents* inspected = weak_contents.get();
    if (!inspected) {
      continue;
    }
    BrowserWindowInterface* owner =
        GlobalBrowserCollection::GetInstance()->FindBrowserWithTab(inspected);
    if (!owner || IsInternalBrowser(owner) ||
        TangentBrowserView::ForBrowser(owner)) {
      continue;
    }
    if (DevtoolsUIController* controller =
            DevtoolsUIController::From(owner)) {
      controller->UpdateDevtools(inspected);
    }
  }
}

bool TangentDevToolsDockCoordinator::ActivatePresentingViewport(
    content::WebContents* inspected_contents) {
  DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
  BrowserWindowInterface* presentation =
      PresentationBrowserForContents(inspected_contents);
  if (!presentation || !presentation->GetWindow()) {
    return false;
  }
  presentation->GetWindow()->Activate();
  return true;
}

bool TangentDevToolsDockCoordinator::SetScrimVisibility(
    content::WebContents* frontend,
    bool visible) {
  DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
  if (!frontend) {
    return false;
  }
  for (const DisplayContext& context :
       DisplayContextRegistry::GetInstance()->All()) {
    TangentBrowserView* view =
        TangentBrowserView::ForBrowser(context.viewport_browser);
    if (view && view->devtools_dock_presenter() &&
        view->devtools_dock_presenter()->SetScrimVisibilityForFrontend(
            frontend, visible)) {
      return true;
    }
  }
  return false;
}

}  // namespace tangent
