// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/ui/views/tangent_devtools_dock_coordinator.h"

#include <algorithm>
#include <memory>
#include <set>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/memory/raw_ptr.h"
#include "base/no_destructor.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/devtools/devtools_contents_resizing_strategy.h"
#include "chrome/browser/devtools/devtools_ui_controller.h"
#include "chrome/browser/devtools/devtools_window.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/global_browser_collection.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "content/public/browser/browser_thread.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_devtools_dock_presenter.h"
#include "ui/views/view_utils.h"

namespace tangent {
namespace {

TangentBrowserView* TangentViewFor(Browser* browser) {
  BrowserView* view =
      browser ? BrowserView::GetBrowserViewForBrowser(browser) : nullptr;
  return view ? views::AsViewClass<TangentBrowserView>(view) : nullptr;
}

struct DesiredPane {
  raw_ptr<TangentBrowserView> view = nullptr;
  int pane = 0;
  raw_ptr<content::WebContents> inspected = nullptr;
  raw_ptr<content::WebContents> frontend = nullptr;
  std::unique_ptr<DevToolsContentsResizingStrategy> strategy;
};

}  // namespace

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
  DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
  if (!inspected_contents) {
    return false;
  }
  const DisplayContext context =
      DisplayContextRegistry::GetInstance()->ForContents(inspected_contents);
  if (context.contents == inspected_contents && context.viewport_browser) {
    return true;
  }
  BrowserWindowInterface* owner =
      GlobalBrowserCollection::GetInstance()->FindBrowserWithTab(
          inspected_contents);
  return !owner || !IsInternalBrowser(owner);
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

void TangentDevToolsDockCoordinator::RequestGeometryUpdate(
    content::WebContents* inspected_contents) {
  DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
  if (!inspected_contents) {
    return;
  }
  const DisplayContext context =
      DisplayContextRegistry::GetInstance()->ForContents(inspected_contents);
  TangentBrowserView* view =
      context.contents == inspected_contents
          ? TangentViewFor(context.viewport_browser)
          : nullptr;
  TangentDevToolsDockPresenter* presenter =
      view ? view->devtools_dock_presenter() : nullptr;
  if (presenter) {
    DevToolsContentsResizingStrategy strategy;
    content::WebContents* frontend =
        DevToolsWindow::GetInTabWebContents(inspected_contents, &strategy);
    if (presenter->UpdateStrategyForBoundPane(inspected_contents, frontend,
                                              strategy)) {
      return;
    }
  }
  // Binding is not what a geometry update assumed (dock/undock, displacement,
  // claim transfer): the gateway remains the sole topology authority.
  RequestRefresh(inspected_contents);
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
  RefreshAllEndpoints();
  RefreshStockEndpoints(std::move(changed_contents));
  refreshing_ = false;
  if (refresh_again_) {
    refresh_again_ = false;
    RequestRefresh();
  }
}

void TangentDevToolsDockCoordinator::RefreshAllEndpoints() {
  std::vector<DesiredPane> desired;
  std::set<content::WebContents*> assigned_frontends;
  std::set<content::WebContents*> duplicate_frontends;

  for (const DisplayContext& viewport :
       DisplayContextRegistry::GetInstance()->All()) {
    TangentBrowserView* view = TangentViewFor(viewport.viewport_browser);
    TangentDevToolsDockPresenter* presenter =
        view ? view->devtools_dock_presenter() : nullptr;
    TransplantController* transplant =
        view ? view->transplant_controller() : nullptr;
    if (!view || !presenter || !transplant) {
      continue;
    }

    for (int pane = 0; pane < 2; ++pane) {
      DesiredPane target;
      target.view = view;
      target.pane = pane;
      target.inspected = transplant->pane_contents(pane);
      target.strategy =
          std::make_unique<DevToolsContentsResizingStrategy>();

      if (target.inspected) {
        const DisplayContext presenting =
            DisplayContextRegistry::GetInstance()->ForContents(
                target.inspected);
        if (presenting.viewport_browser == viewport.viewport_browser &&
            presenting.contents == target.inspected) {
          target.frontend = DevToolsWindow::GetInTabWebContents(
              target.inspected, target.strategy.get());
          if (target.frontend &&
              !assigned_frontends.insert(target.frontend).second) {
            duplicate_frontends.insert(target.frontend);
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
      if (duplicate_frontends.contains(target.frontend)) {
        target.frontend = nullptr;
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
        presenter->BoundFrontendContents(target.pane) != target.frontend) {
      presenter->DetachPane(target.pane);
    }
  }

  for (const DesiredPane& target : desired) {
    if (!target.view || !target.inspected || !target.frontend ||
        !target.strategy) {
      continue;
    }
    TangentDevToolsDockPresenter* presenter =
        target.view->devtools_dock_presenter();
    if (!presenter) {
      continue;
    }
    const DevToolsDockAttachmentReceipt receipt = presenter->AttachPane(
        target.pane, target.inspected, target.frontend, *target.strategy);
    if (!receipt.verified()) {
      LOG(ERROR) << "tangent-diag: dock attach receipt failed pane="
                 << target.pane
                 << " identity=" << receipt.frontend_identity
                 << " binding=" << receipt.web_view_binding
                 << " parent=" << receipt.native_parent_matches
                 << " window=" << receipt.native_window_matches
                 << " pane_match=" << receipt.pane_matches
                 << " z_order=" << receipt.z_order_matches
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
    Browser* owner_browser =
        owner ? tangent::BrowserForInterface(owner) : nullptr;
    if (!owner || IsInternalBrowser(owner) || TangentViewFor(owner_browser)) {
      continue;
    }
    if (DevtoolsUIController* controller =
            DevtoolsUIController::From(owner)) {
      controller->UpdateDevtools(inspected);
    }
  }
}

void TangentDevToolsDockCoordinator::DetachViewport(
    TangentBrowserView* viewport) {
  DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
  if (viewport && viewport->devtools_dock_presenter()) {
    viewport->devtools_dock_presenter()->DetachAll();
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
    TangentBrowserView* view = TangentViewFor(context.viewport_browser);
    if (view && view->devtools_dock_presenter() &&
        view->devtools_dock_presenter()->SetScrimVisibilityForFrontend(
            frontend, visible)) {
      return true;
    }
  }
  return false;
}

}  // namespace tangent
