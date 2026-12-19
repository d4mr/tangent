// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#import <AppKit/AppKit.h>

#include "tangent/browser/spaces/space_registry.h"

#include <algorithm>
#include <utility>
#include <vector>

#include "base/check_is_test.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/browser_window/public/create_browser_window.h"
#include "chrome/browser/ui/exclusive_access/exclusive_access_manager.h"
#include "chrome/browser/ui/exclusive_access/fullscreen_controller.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "tangent/browser/session/tangent_window_tag_controller.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_peek_presentation.h"
#include "tangent/browser/workspace/production_backends.h"
#include "ui/views/view_utils.h"
#include "ui/views/widget/widget.h"

namespace tangent {
namespace {

TangentBrowserView* ViewFor(BrowserWindowInterface* window) {
  return views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(BrowserForInterface(window)));
}

NSWindow* Native(TangentBrowserView* view) {
  return view->GetWidget()->GetNativeWindow().GetNativeNSWindow();
}

bool Live(TangentBrowserView* view) {
  return view && !IsCloseCommitted(view->browser()) && view->GetWidget() &&
         !view->GetWidget()->IsClosed() && Native(view);
}

// Inventory by Chromium ownership, never by what a viewport presents.
// Include a window whose GPUI init failed so deletion fails closed for it.
std::vector<base::WeakPtr<BrowserWindowInterface>> Shells(
    const base::FilePath& path) {
  std::vector<base::WeakPtr<BrowserWindowInterface>> result;
  for (auto* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        IsInternalBrowser(window) || IsCloseCommitted(window) ||
        !window->GetProfile()->IsRegularProfile() ||
        window->GetProfile()->GetPath() != path) {
      continue;
    }
    auto* view = ViewFor(window);
    if (!view || !view->GetWidget() || !view->GetWidget()->IsClosed()) {
      result.push_back(window->GetWeakPtr());
    }
  }
  return result;
}

}  // namespace

// UI-task-local native adapter. Browser::profile_ and its window features
// are immutable. Keep the logical viewport (including memory and claims)
// and replace only the physical shell that serves it.
class ProfileDeletionWindows {
 public:
  ~ProfileDeletionWindows() {
    for (auto& pair : pairs_) {
      if (Live(pair.next.get())) {
        pair.next->GetWidget()->Close();
      }
    }
  }

  bool Move(const base::FilePath& path, Profile* target) {
    for (const auto& shell : Shells(path)) {
      if (IsCloseCommitted(shell.get())) {
        continue;
      }
      auto* old = ViewFor(shell.get());
      if (!Live(old) || old->viewport_id().empty() || !old->has_gpui_bridge() ||
          !Prepare(old, target)) {
        return false;
      }
    }
    if (pairs_.empty()) {
      return true;
    }
    std::vector<workspace::ViewportId> ids;
    for (const auto& pair : pairs_) {
      if (!Live(pair.old.get()) || !Live(pair.next.get())) {
        return false;
      }
      const auto* blank = service_->state().FindViewport(
          workspace::ViewportId(pair.next->viewport_id()));
      if (!blank || blank->committed_space_id || blank->pending ||
          blank->displayed || blank->sealed_ephemeral) {
        return false;
      }
      ids.emplace_back(pair.id);
    }
    return service_->coordinator_->TryReplaceViewportShells(
        ids, [&] { return Exchange(); },
        [&] {
          if (!Verify(path, target)) {
            return false;
          }
          Reveal();
          return true;
        });
  }

 private:
  void Reveal() {
    // All candidates have their own presentation before any old frame
    // leaves. Order each replacement next to its own original, without
    // activating another user's window.
    for (auto& pair : pairs_) {
      if (!Live(pair.old.get()) || !Live(pair.next.get())) {
        continue;  // A user close wins. The destructor retires its peer.
      }
      NSWindow* before = Native(pair.old.get());
      NSWindow* after = Native(pair.next.get());
      if (before.visible) {
        [after orderWindow:NSWindowBelow relativeTo:before.windowNumber];
      }
      // Remote Cocoa can still be holding the window transparent until
      // its first compositor frame. Update the pending value as well.
      pair.next->GetWidget()->SetOpacity(1.f);
      if (before.miniaturized) {
        [after miniaturize:nil];
      } else if (before.keyWindow) {
        [after makeKeyWindow];
      }
      pair.next.reset();
      if (Live(pair.old.get())) {
        pair.old->GetWidget()->Close();
      }
    }
  }

  struct Pair {
    base::WeakPtr<TangentBrowserView> old;
    base::WeakPtr<TangentBrowserView> next;
    std::string id;
    std::string space;
    NSRect frame;
  };

  bool Prepare(TangentBrowserView* old, Profile* target) {
    // A fullscreen controller owns the page's exclusive access. A new
    // NSWindow cannot inherit it or another desktop's Space membership.
    auto* fullscreen =
        ExclusiveAccessManager::From(old->browser())->fullscreen_controller();
    NSWindow* before = Native(old);
    if (GetBrowserWindowCreationStatusForProfile(*target) !=
            BrowserWindowInterface::CreationStatus::kOk ||
        fullscreen->IsWindowFullscreenForTabOrPending() ||
        fullscreen->IsFullscreenForBrowser() || old->IsFullscreen() ||
        (before.styleMask & NSWindowStyleMaskFullScreen) ||
        (before.visible && !before.miniaturized && !before.onActiveSpace) ||
        before.tabGroup.windows.count > 1) {
      return false;
    }
    Pair& pair =
        pairs_.emplace_back(Pair{old->weak_factory_.GetWeakPtr(),
                                 {},
                                 old->viewport_id(),
                                 service_->CommittedSpaceId(old->viewport_id()),
                                 Native(old).frame});
    BrowserWindowCreateParams params(target, /*from_user_gesture=*/false);
    params.should_trigger_session_restore = false;
    params.initial_bounds = old->GetWidget()->GetWindowBoundsInScreen();
    auto* shell = CreateBrowserWindow(std::move(params));
    if (!shell) {
      return false;
    }
    auto* next = ViewFor(shell);
    if (!next) {
      shell->GetWindow()->Close();
      return false;
    }
    pair.next = next->weak_factory_.GetWeakPtr();
    if (base::internal::get_is_test_impl() && next->viewport_id().empty()) {
      next->InitializeWorkspaceViewportForTesting();
    }
    if (!Live(pair.next.get()) || !next->has_gpui_bridge() ||
        next->viewport_id().empty() || shell->GetProfile() != target) {
      return false;
    }
    if (!Live(pair.old.get()) ||
        !CarrySettingsSectionGpuiMac(pair.old->gpui_handle(),
                                     next->gpui_handle())) {
      return false;
    }
    if (const auto& bounds = pair.old->peek_presentation().bounds()) {
      next->peek_presentation().SetBounds(bounds->bounds,
                                          bounds->corner_radius);
    }
    NSWindow* window = Native(next);
    next->GetWidget()->SetOpacity(0.f);
    [window setFrame:pair.frame display:NO];
    next->GetWidget()->ShowInactive();
    return Live(pair.next.get()) && NSEqualRects(window.frame, pair.frame);
  }

  // Preflight the whole permutation. The actual exchange and its exact
  // undo have no callouts. No Browser survives with two registrations.
  bool Exchange() {
    auto& entries = DisplayContextRegistry::GetInstance()->entries_;
    using Entry = DisplayContextRegistry::Entry;
    std::vector<std::pair<Entry*, Entry*>> changes;
    for (const auto& pair : pairs_) {
      if (!pair.old || !pair.next) {
        return false;
      }
      auto find = [&](TangentBrowserView* view) {
        return std::ranges::find_if(entries, [&](const Entry& entry) {
          return entry.viewport.get() == view->browser() &&
                 entry.viewport_id == view->viewport_id();
        });
      };
      auto old = find(pair.old.get());
      auto next = find(pair.next.get());
      if (old == entries.end() || next == entries.end()) {
        return false;
      }
      changes.emplace_back(&*old, &*next);
    }
    for (size_t i = 0; i < changes.size(); ++i) {
      std::swap(changes[i].first->viewport, changes[i].second->viewport);
      std::swap(pairs_[i].old->viewport_id_, pairs_[i].next->viewport_id_);
    }
    return true;
  }

  bool Verify(const base::FilePath& path, Profile* target) {
    for (const auto& pair : pairs_) {
      if (!Live(pair.old.get()) || !Live(pair.next.get())) {
        return false;
      }
      auto* view = pair.next.get();
      const auto* record =
          service_->state().FindViewport(workspace::ViewportId(pair.id));
      if (!record || view->viewport_id() != pair.id ||
          service_->CommittedSpaceId(pair.id) != pair.space) {
        return false;
      }
      // Normal projection writes the session tag for the new SessionID.
      // The posted startup task must never choose a different space.
      service_->projection_sink_->ProjectCommittedChange(*record);
      if (!pair.space.empty()) {
        view->FinishStartupInitialization();
      }
      if (!Live(pair.next.get()) ||
          !FrameTickGpuiMac(view->gpui_handle()).alive) {
        return false;
      }
    }
    auto* contexts = DisplayContextRegistry::GetInstance();
    for (const auto& pair : pairs_) {
      Browser* shell = contexts->ViewportBrowserById(pair.id);
      if (!Live(pair.old.get()) || !Live(pair.next.get()) ||
          shell != pair.next->browser() || shell->GetProfile() != target ||
          !NSEqualRects(Native(pair.old.get()).frame, pair.frame) ||
          !NSEqualRects(Native(pair.next.get()).frame, pair.frame) ||
          !Native(pair.next.get()).visible ||
          ViewportSessionSpace(shell) != pair.space ||
          service_->CommittedSpaceId(pair.id) != pair.space) {
        return false;
      }
      const auto* record =
          service_->state().FindViewport(workspace::ViewportId(pair.id));
      if (!record ||
          (record->displayed
               ? !contexts->ForViewport(shell).contents
               : pair.next->transplant_controller()->pane_count() != 0)) {
        return false;
      }
    }
    return Shells(path).size() == pairs_.size();
  }

  const raw_ptr<TangentWorkspaceService> service_ =
      TangentWorkspaceService::GetInstance();
  std::vector<Pair> pairs_;
};

bool SpaceRegistry::HasWindowsForDeletion(const base::FilePath& path) {
  return !Shells(path).empty();
}

bool SpaceRegistry::MoveWindowsForDeletion(const base::FilePath& path,
                                           Profile* target) {
  return ProfileDeletionWindows().Move(path, target);
}

}  // namespace tangent
