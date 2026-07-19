// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tabs/display_context.h"

#include <algorithm>

#include "base/check.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"

namespace tangent {

DisplayContextRegistry::DisplayContextRegistry() = default;
DisplayContextRegistry::~DisplayContextRegistry() = default;

// static
DisplayContextRegistry* DisplayContextRegistry::GetInstance() {
  static base::NoDestructor<DisplayContextRegistry> registry;
  return registry.get();
}

std::string DisplayContextRegistry::RegisterViewport(
    Browser* viewport_browser) {
  CHECK(viewport_browser);
  PruneStaleEntries();
  auto it = std::ranges::find_if(entries_, [&](const Entry& entry) {
    return entry.viewport.get() == viewport_browser;
  });
  if (it != entries_.end()) {
    return it->viewport_id;
  }

  Entry entry;
  entry.viewport_id = base::Uuid::GenerateRandomV4().AsLowercaseString();
  entry.viewport = viewport_browser->GetWeakPtr();
  entries_.push_back(std::move(entry));
  return entries_.back().viewport_id;
}

void DisplayContextRegistry::UnregisterViewport(Browser* viewport_browser) {
  std::erase_if(entries_, [&](const Entry& entry) {
    return entry.viewport.get() == viewport_browser;
  });
}

void DisplayContextRegistry::UpdateViewport(Browser* viewport_browser,
                                            const std::string& space_id) {
  CHECK(viewport_browser);
  const std::string viewport_id = RegisterViewport(viewport_browser);
  auto it = std::ranges::find_if(entries_, [&](const Entry& entry) {
    return entry.viewport_id == viewport_id;
  });
  CHECK(it != entries_.end());
  it->published_space_id = space_id;
}

DisplayContext DisplayContextRegistry::Resolve(const Entry& entry) const {
  DisplayContext result;
  result.viewport_id = entry.viewport_id;
  result.space_id = entry.published_space_id;
  BrowserWindowInterface* viewport = entry.viewport.get();
  result.viewport_browser =
      viewport ? viewport->GetBrowserForMigrationOnly() : nullptr;
  result.focused = viewport && viewport->IsActive();
  if (!result.viewport_browser || result.space_id.empty()) {
    return result;
  }

  const std::optional<Space> space =
      SpaceRegistry::GetInstance()->FindSpace(result.space_id);
  if (!space) {
    result.space_id.clear();
    return result;
  }
  result.profile_key = space->profile_key;
  TangentWorkspaceService* workspace = TangentWorkspaceService::GetInstance();
  result.owner_browser =
      workspace->CommittedSpaceBrowser(result.viewport_id);
  if (!workspace->IsCommittedPresentation(result.viewport_id, result.space_id,
                                          result.owner_browser) ||
      !result.owner_browser ||
      result.owner_browser->profile()->GetBaseName().AsUTF8Unsafe() !=
          result.profile_key) {
    result.owner_browser = nullptr;
    return result;
  }
  result.profile = result.owner_browser->profile();
  // What this viewport displays is its own DISPLAYED tab, not the host's single active tab: several
  // viewports may project the same owner with different tabs. The service
  // resolves the recorded displayed tab in the host model (falling back to
  // host active only when unset) and fails closed when it vanished.
  result.contents = workspace->DisplayedContents(result.viewport_id);
  return result;
}

void DisplayContextRegistry::PruneStaleEntries() {
  std::erase_if(entries_, [](const Entry& entry) {
    BrowserWindowInterface* viewport = entry.viewport.get();
    return !viewport || viewport->IsDeleteScheduled();
  });
}

Browser* DisplayContextRegistry::ViewportBrowserById(
    const std::string& viewport_id) {
  PruneStaleEntries();
  auto it = std::ranges::find_if(entries_, [&](const Entry& entry) {
    return entry.viewport_id == viewport_id;
  });
  if (it == entries_.end()) {
    return nullptr;
  }
  BrowserWindowInterface* viewport = it->viewport.get();
  return viewport ? viewport->GetBrowserForMigrationOnly() : nullptr;
}

DisplayContext DisplayContextRegistry::ForViewport(Browser* viewport_browser) {
  PruneStaleEntries();
  auto it = std::ranges::find_if(entries_, [&](const Entry& entry) {
    return entry.viewport.get() == viewport_browser;
  });
  return it == entries_.end() ? DisplayContext() : Resolve(*it);
}

bool DisplayContextRegistry::IsCommitted(const DisplayContext& context) {
  if (context.viewport_id.empty() || context.space_id.empty() ||
      !context.viewport_browser || !context.owner_browser || !context.profile ||
      context.owner_browser->IsDeleteScheduled() ||
      context.owner_browser->IsAttemptingToCloseBrowser() ||
      context.owner_browser->profile() != context.profile ||
      context.profile->GetBaseName().AsUTF8Unsafe() != context.profile_key ||
      GetInternalBrowserRole(context.owner_browser->session_id().id()) !=
          InternalBrowserRole::kSpace) {
    return false;
  }
  const std::optional<Space> space =
      SpaceRegistry::GetInstance()->FindSpace(context.space_id);
  const InternalBrowserInfo* info =
      GetInternalBrowserInfo(context.owner_browser->session_id().id());
  if (!space || space->profile_key != context.profile_key || !info ||
      info->space_id != context.space_id) {
    return false;
  }
  if (!TangentWorkspaceService::GetInstance()->IsCommittedPresentation(
          context.viewport_id, context.space_id, context.owner_browser)) {
    return false;
  }
  const DisplayContext current = ForViewport(context.viewport_browser);
  if (current.viewport_id != context.viewport_id ||
      current.space_id != context.space_id ||
      current.owner_browser != context.owner_browser ||
      current.contents != context.contents) {
    return false;
  }

  TabStripModel* model = context.owner_browser->tab_strip_model();
  if (!context.contents) {
    return model->empty();
  }
  // The committed presentation is the viewport's DISPLAYED tab, not the
  // host's active tab (which follows the focused viewport and may belong to
  // another window presenting the same space).
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  if (context.contents->IsBeingDestroyed() ||
      service->DisplayedContents(context.viewport_id) != context.contents) {
    return false;
  }
  if (model->GetIndexOfWebContents(context.contents) != TabStripModel::kNoTab) {
    return true;
  }
  // Favorite display: the instance lives
  // in the profile's FAVORITES host, not the committed space host. Same
  // profile by construction; verify physical membership all the same.
  if (service->DisplayedTabIsFavorite(context.viewport_id)) {
    Browser* favorites_host =
        service->FavoritesHostBrowser(context.viewport_id);
    return favorites_host &&
           favorites_host->tab_strip_model()->GetIndexOfWebContents(
               context.contents) != TabStripModel::kNoTab;
  }
  return false;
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
  if (const std::optional<Space> space =
          SpaceRegistry::GetInstance()->FindSpace(expected_space_id)) {
    empty.profile_key = space->profile_key;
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
  auto it = std::ranges::find_if(entries_, [&](const Entry& entry) {
    return Resolve(entry).contents == contents;
  });
  return it == entries_.end() ? DisplayContext() : Resolve(*it);
}

DisplayContext DisplayContextRegistry::ForOwner(Browser* owner_browser) {
  PruneStaleEntries();
  auto it = std::ranges::find_if(entries_, [&](const Entry& entry) {
    const DisplayContext context = Resolve(entry);
    return context.owner_browser == owner_browser && context.focused;
  });
  if (it == entries_.end()) {
    it = std::ranges::find_if(entries_, [&](const Entry& entry) {
      return Resolve(entry).owner_browser == owner_browser;
    });
  }
  return it == entries_.end() ? DisplayContext() : Resolve(*it);
}

std::vector<DisplayContext> DisplayContextRegistry::ForProfile(
    Profile* profile) {
  PruneStaleEntries();
  std::vector<DisplayContext> contexts;
  for (const Entry& entry : entries_) {
    DisplayContext context = Resolve(entry);
    if (context.profile == profile) {
      contexts.push_back(std::move(context));
    }
  }
  return contexts;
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

}  // namespace tangent
