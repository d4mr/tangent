// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tab_targets.h"

#include <algorithm>
#include <array>
#include <set>
#include <variant>

#include "base/check.h"
#include "base/no_destructor.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/desktop_browser_window_capabilities.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "ui/views/view_utils.h"

namespace tangent {

namespace {

// The attachment-agreement read: a READ-ONLY checked-effect query of the
// viewport's transplant state. Native attachment is a checked effect owned by
// the viewport controller, so its agreement with the committed presentation is
// not derivable from WorkspaceState alone — this is the one sanctioned tabs/ ->
// ui/views seam, and it must never write anything.
bool AttachmentAgrees(Browser* viewport_browser,
                      const std::string& viewport_id,
                      TangentWorkspaceService* service) {
  BrowserView* view = BrowserView::GetBrowserViewForBrowser(viewport_browser);
  TangentBrowserView* tangent_view =
      view ? views::AsViewClass<TangentBrowserView>(view) : nullptr;
  TransplantController* transplant =
      tangent_view ? tangent_view->transplant_controller() : nullptr;
  if (!transplant) {
    return false;
  }
  const workspace::ViewportRecord* viewport =
      service->state().FindViewport(workspace::ViewportId(viewport_id));
  if (!viewport || !viewport->committed_space_id) {
    return false;
  }
  if (!viewport->displayed) {
    // Landing is a presentation fact, not an inference from host emptiness:
    // a non-empty space can land when every presentable tab is claimed.
    return transplant->pane_count() == 0;
  }
  if (tangent_view->ghost_active()) {
    return false;
  }
  if (std::holds_alternative<workspace::DisplayedTab>(*viewport->displayed)) {
    content::WebContents* expected = service->DisplayedContents(viewport_id);
    return expected && transplant->pane_count() == 1 &&
           transplant->active_pane() == 0 &&
           transplant->pane_is_attached(0) &&
           transplant->pane_contents(0) == expected &&
           transplant->transplanted_contents() == expected;
  }
  const workspace::DisplayedSplit* split =
      std::get_if<workspace::DisplayedSplit>(&*viewport->displayed);
  const std::optional<std::vector<content::WebContents*>> expected =
      service->DisplayedSplitContents(viewport_id);
  return split && expected && transplant->MatchesPanes(*expected) &&
         transplant->active_pane() == split->active_pane &&
         transplant->transplanted_contents() ==
             (*expected)[split->active_pane];
}

}  // namespace

ViewportRegistration::ViewportRegistration() = default;
ViewportRegistration::~ViewportRegistration() = default;

DisplayContextRegistry::DisplayContextRegistry() = default;
DisplayContextRegistry::~DisplayContextRegistry() = default;

// static
DisplayContextRegistry* DisplayContextRegistry::GetInstance() {
  static base::NoDestructor<DisplayContextRegistry> registry;
  return registry.get();
}

void DisplayContextRegistry::RegisterViewport(
    base::PassKey<TangentBrowserView>,
    Browser* viewport_browser,
    ViewportRegistration& registration) {
  CHECK(viewport_browser);
  PruneStaleEntries();
  if (!registration.id().empty() || IsViewport(viewport_browser)) {
    return;
  }
  registration.id_ = base::Uuid::GenerateRandomV4().AsLowercaseString();
  entries_.push_back({registration.weak_factory_.GetWeakPtr(),
                      viewport_browser->GetWeakPtr()});
}

bool DisplayContextRegistry::ExchangeViewportShells(
    base::PassKey<ProfileDeletionWindows>,
    const std::vector<
        std::pair<BrowserWindowInterface*, BrowserWindowInterface*>>& shells) {
  std::set<BrowserWindowInterface*> seen;
  std::vector<std::pair<Entry*, Entry*>> changes;
  auto find = [&](BrowserWindowInterface* browser) -> Entry* {
    if (!browser || !seen.insert(browser).second) {
      return nullptr;
    }
    auto it = std::ranges::find_if(entries_, [&](const Entry& entry) {
      return entry.viewport.get() == browser && entry.registration;
    });
    return it == entries_.end() ? nullptr : &*it;
  };
  for (const auto& [old, next] : shells) {
    Entry* left = find(old);
    Entry* right = find(next);
    if (!left || !right) {
      return false;
    }
    changes.emplace_back(left, right);
  }
  // No callouts after preflight. Keep the stable registration order of
  // logical viewports, including the tie-break for never-focused windows.
  for (auto [left, right] : changes) {
    std::swap(left->registration->id_, right->registration->id_);
    std::swap(*left, *right);
  }
  return true;
}

void DisplayContextRegistry::UnregisterViewport(
    base::PassKey<TangentBrowserView>,
    Browser* viewport_browser) {
  std::erase_if(entries_, [&](const Entry& entry) {
    return entry.viewport.get() == viewport_browser;
  });
}

DisplayContext DisplayContextRegistry::Resolve(const Entry& entry) const {
  DisplayContext result;
  result.viewport_id = entry.registration->id();
  BrowserWindowInterface* viewport = entry.viewport.get();
  result.viewport_browser =
      viewport ? tangent::BrowserForInterface(viewport) : nullptr;
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const workspace::ViewportRecord* viewport_record =
      service->state().FindViewport(workspace::ViewportId(result.viewport_id));
  // Focus is a workspace product fact, written on both activation and
  // deactivation. BrowserWindowInterface::IsActive() is only the input event
  // observed by TangentBrowserView; projections never read it directly.
  result.focused = viewport_record && viewport_record->focused;
  result.last_focus_rank =
      viewport_record ? viewport_record->last_focus_rank : 0;
  if (!result.viewport_browser) {
    return result;
  }

  // Commitment is derived on demand: the coordinator's WorkspaceState is the
  // only presentation ledger — there is no published latch here. An uncommitted
  // viewport resolves with an empty space_id.
  result.space_id = service->CommittedSpaceId(result.viewport_id);
  if (result.space_id.empty()) {
    return result;
  }

  const std::optional<tangent::workspace::SpaceRecord> space =
      service->FindSpace(result.space_id);
  if (!space) {
    result.space_id.clear();
    return result;
  }
  result.profile_key = space->profile_key.value();
  // The committed space host is optional: a favorite may be displayed from a
  // hostless committed space. Space-scoped semantics retain owner_browser
  // when present; generic tab/page semantics resolve the displayed instance's
  // physical host independently below.
  result.owner_browser = service->CommittedSpaceBrowser(result.viewport_id);
  if (result.owner_browser &&
      !ProfileOwnsRuntimeKey(result.owner_browser->GetProfile(),
                             result.profile_key)) {
    result.owner_browser = nullptr;
    return result;
  }
  if (!AttachmentAgrees(result.viewport_browser, result.viewport_id,
                        service)) {
    // The native attachment disagrees with the committed presentation
    // (selection gap, pending transplant, ghost, mid-teardown): fail closed.
    result.owner_browser = nullptr;
    return result;
  }
  // What this viewport displays is its own DISPLAYED tab, not the host's single
  // active tab: several viewports may project the same owner with different
  // tabs. The service resolves the recorded displayed tab in the host model,
  // fails closed when it vanished, and resolves nothing for a Landing viewport.
  result.contents = service->DisplayedContents(result.viewport_id);
  // The Browser whose TabStripModel physically holds the displayed contents:
  // the committed space host normally, the profile's FAVORITES host for a
  // displayed favorite. Generic tab/page commands route here.
  if (result.contents) {
    const std::string displayed_tab_id =
        service->DisplayedTabId(result.viewport_id);
    if (!displayed_tab_id.empty()) {
      // Reuse the one viewport-scoped host-resolution gateway introduced for
      // context commands. It spans the committed space and favorites hosts,
      // detects duplicate live identity, and remains valid when the space
      // itself has no host.
      const TangentWorkspaceService::ResolvedTabTarget target =
          service->Resolve(workspace::TabTarget{
              workspace::ProfileKey(result.profile_key),
              workspace::TabId(displayed_tab_id)});
      if (!target.host || target.contents != result.contents ||
          target.is_favorite !=
              service->DisplayedTabIsFavorite(result.viewport_id)) {
        result.owner_browser = nullptr;
        result.contents = nullptr;
        return result;
      }
      result.contents_host = target.host;
    } else {
      result.contents_host = result.owner_browser;
    }
  }
  Browser* profile_host = result.contents_host ? result.contents_host.get()
                                               : result.owner_browser.get();
  if (!profile_host ||
      !ProfileOwnsRuntimeKey(profile_host->GetProfile(), result.profile_key)) {
    result.owner_browser = nullptr;
    result.contents_host = nullptr;
    result.contents = nullptr;
    return result;
  }
  result.profile = profile_host->GetProfile();
  return result;
}

// DELIBERATELY NOT tangent::ResolveLiveBrowser (tangent_presenter_manager.h).
// That predicate also rejects a Browser running its close sequence, which is
// right for a HOST about to be commanded, and wrong here: unregistering a
// closing VIEWPORT is exactly the transaction that has to resolve it. Only
// delete-scheduled entries are stale for this registry.
void DisplayContextRegistry::PruneStaleEntries() {
  std::erase_if(entries_, [](const Entry& entry) {
    BrowserWindowInterface* viewport = entry.viewport.get();
    return !entry.registration || !viewport || viewport->IsDeleteScheduled();
  });
}

Browser* DisplayContextRegistry::ViewportBrowserById(
    const std::string& viewport_id) {
  PruneStaleEntries();
  auto it = std::ranges::find_if(entries_, [&](const Entry& entry) {
    return entry.registration->id() == viewport_id;
  });
  if (it == entries_.end()) {
    return nullptr;
  }
  BrowserWindowInterface* viewport = it->viewport.get();
  return viewport ? tangent::BrowserForInterface(viewport) : nullptr;
}

bool DisplayContextRegistry::IsViewport(
    const BrowserWindowInterface* browser) const {
  return browser && std::ranges::any_of(entries_, [&](const Entry& entry) {
           return entry.viewport.get() == browser;
         });
}

bool DisplayContextRegistry::IsInViewportWindow(
    content::WebContents* contents) const {
  const gfx::NativeWindow window = contents->GetTopLevelNativeWindow();
  BrowserView* view =
      window ? BrowserView::GetBrowserViewForNativeWindow(window) : nullptr;
  return view && IsViewport(view->browser());
}

DisplayContext DisplayContextRegistry::ForViewport(Browser* viewport_browser) {
  PruneStaleEntries();
  auto it = std::ranges::find_if(entries_, [&](const Entry& entry) {
    return entry.viewport.get() == viewport_browser;
  });
  return it == entries_.end() ? DisplayContext() : Resolve(*it);
}

bool DisplayContextRegistry::IsCommitted(const DisplayContext& context) {
  // Validate the caller-held snapshot's own coherence first (cheap checks
  // that need no re-derivation).
  if (context.viewport_id.empty() || context.space_id.empty() ||
      !context.viewport_browser || !context.profile ||
      !ProfileOwnsRuntimeKey(context.profile, context.profile_key) ||
      (!context.owner_browser && !context.contents_host)) {
    return false;
  }
  if (context.owner_browser) {
    if (IsCloseCommitted(context.owner_browser) ||
        context.owner_browser->GetProfile() != context.profile ||
        (GetInternalBrowserRole(context.owner_browser->GetSessionID().id()) !=
             InternalBrowserRole::kSpace &&
         GetInternalBrowserRole(context.owner_browser->GetSessionID().id()) !=
             InternalBrowserRole::kEphemeralViewport)) {
      return false;
    }
    const InternalBrowserInfo* info =
        GetInternalBrowserInfo(context.owner_browser->GetSessionID().id());
    if (!info ||
        (info->role == InternalBrowserRole::kSpace &&
         info->space_id != context.space_id) ||
        (info->role == InternalBrowserRole::kEphemeralViewport &&
         info->space_id.size() != 0)) {
      return false;
    }
  } else if (!context.contents ||
             !TangentWorkspaceService::GetInstance()->DisplayedTabIsFavorite(
                 context.viewport_id) ||
             context.contents_host->GetProfile() != context.profile ||
             GetInternalBrowserRole(
                 context.contents_host->GetSessionID().id()) !=
                 InternalBrowserRole::kFavoritesHost) {
    return false;
  }
  // Resolve() derives commitment on every query (committed space, catalog
  // identity, live space host, attachment agreement, displayed contents), so
  // re-resolving and comparing IS the staleness check for a caller-held
  // snapshot. The old separate catalog / IsCommittedPresentation /
  // DisplayedContents / host-membership re-checks were re-derivations of the
  // same facts and are folded into this comparison: a committed `current`
  // implies its contents resolved inside the owning model (space or
  // favorites host — DisplayedContents only resolves in-model tabs).
  const DisplayContext current = ForViewport(context.viewport_browser);
  if (current.viewport_id != context.viewport_id ||
      current.space_id != context.space_id ||
      current.owner_browser != context.owner_browser ||
      current.contents_host != context.contents_host ||
      current.contents != context.contents ||
      current.profile != context.profile) {
    return false;
  }
  if (!context.contents) {
    // Resolve admitted this only through the logical Landing branch with no
    // native panes. Host emptiness is not the presentation fact: a non-empty
    // space may legitimately land when every tab is claimed elsewhere.
    return true;
  }
  return !context.contents->IsBeingDestroyed() && context.contents_host;
}

DisplayContext DisplayContextRegistry::CommittedForViewport(
    Browser* viewport_browser,
    const std::string& expected_space_id) {
  DisplayContext context = ForViewport(viewport_browser);
  if (context.space_id == expected_space_id && IsCommitted(context)) {
    return context;
  }
  DisplayContext empty;
  empty.viewport_id = context.viewport_id;
  empty.viewport_browser = viewport_browser;
  empty.space_id = expected_space_id;
  if (const std::optional<workspace::SpaceRecord> space =
          TangentWorkspaceService::GetInstance()->FindSpace(
              expected_space_id)) {
    empty.profile_key = space->profile_key.value();
  }
  return empty;
}

// Presentation-window derivation for a specific tab (dialog anchoring et
// al.): because Resolve() projects each viewport's own displayed tab, this
// finds THE viewport displaying `contents` — exact even when several
// viewports present the same space (DisplayingViewport is the underlying
// exclusive claim).
DisplayContext DisplayContextRegistry::ForContents(
    content::WebContents* contents) {
  PruneStaleEntries();
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  for (const Entry& entry : entries_) {
    DisplayContext context = Resolve(entry);
    if (context.contents == contents) {
      return context;
    }
    // Resolve already verified the complete native split attachment. Extend
    // the lookup to its non-active pane without inferring from host
    // membership or NSView parentage alone.
    const std::optional<std::vector<content::WebContents*>> split =
        context.owner_browser
            ? service->DisplayedSplitContents(context.viewport_id)
            : std::nullopt;
    if (split && std::ranges::contains(*split, contents)) {
      context.contents = contents;
      context.contents_host = context.owner_browser;
      return context;
    }
  }
  return {};
}

DisplayContext DisplayContextRegistry::ForOwner(Browser* owner_browser) {
  PruneStaleEntries();
  // A context "presents" this Browser when it is the committed space host OR
  // the physical contents host (the profile's favorites host during a favorite
  // display). The contents_host match is load-bearing for command routing: the
  // redirect seam re-enters the routing gate on the target Browser's own
  // command controller, and a favorites host is never anyone's owner_browser.
  const auto presents = [&](const DisplayContext& context) {
    return context.owner_browser == owner_browser ||
           context.contents_host == owner_browser;
  };
  for (DisplayContext& context : AllByFocusRecency()) {
    if (presents(context)) {
      return context;
    }
  }
  return {};
}

std::vector<DisplayContext> DisplayContextRegistry::All() {
  PruneStaleEntries();
  std::vector<DisplayContext> contexts;
  contexts.reserve(entries_.size());
  for (const Entry& entry : entries_) {
    contexts.push_back(Resolve(entry));
  }
  return contexts;
}

std::vector<DisplayContext> DisplayContextRegistry::AllByFocusRecency() {
  std::vector<DisplayContext> contexts = All();
  std::ranges::stable_sort(
      contexts, [](const DisplayContext& left, const DisplayContext& right) {
        if (left.focused != right.focused) {
          return left.focused;
        }
        return left.last_focus_rank > right.last_focus_rank;
      });
  return contexts;
}

PhysicalTabOwner PhysicalTabOwner::ForTab(tabs::TabInterface& tab) {
  return PhysicalTabOwner(tab.GetBrowserWindowInterface());
}

PresentationTarget PresentationTarget::ForPage(content::WebContents* page) {
  const DisplayContext context =
      page ? DisplayContextRegistry::GetInstance()->ForContents(page)
           : DisplayContext{};
  return PresentationTarget(context.contents == page
                                ? context.viewport_browser.get()
                                : nullptr);
}

BrowserWindowInterface* PresentationWindowForTab(tabs::TabInterface* tab) {
  if (!tab) {
    return nullptr;
  }
  auto target = PresentationTarget::ForPage(tab->GetContents());
  return target.window() ? target.window() : PhysicalTabOwner::ForTab(*tab).window();
}

}  // namespace tangent
