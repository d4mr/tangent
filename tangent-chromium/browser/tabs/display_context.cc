// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tabs/display_context.h"

#include <algorithm>

#include "base/check.h"
#include "base/no_destructor.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "content/public/browser/web_contents.h"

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
  entry.owner = viewport_browser->GetWeakPtr();
  entry.profile_key = viewport_browser->profile()->GetBaseName().AsUTF8Unsafe();
  entries_.push_back(std::move(entry));
  return entries_.back().viewport_id;
}

void DisplayContextRegistry::UnregisterViewport(Browser* viewport_browser) {
  std::erase_if(entries_, [&](const Entry& entry) {
    return entry.viewport.get() == viewport_browser;
  });
}

void DisplayContextRegistry::UpdateViewport(Browser* viewport_browser,
                                            const std::string& space_id,
                                            const std::string& profile_key,
                                            Profile* profile,
                                            content::WebContents* contents,
                                            Browser* owner_browser,
                                            bool focused) {
  CHECK(viewport_browser);
  const std::string viewport_id = RegisterViewport(viewport_browser);
  auto it = std::ranges::find_if(entries_, [&](const Entry& entry) {
    return entry.viewport_id == viewport_id;
  });
  CHECK(it != entries_.end());
  it->space_id = space_id;
  it->profile_key = profile_key;
  it->contents =
      contents ? contents->GetWeakPtr() : base::WeakPtr<content::WebContents>();
  it->owner = owner_browser ? owner_browser->GetWeakPtr()
                            : base::WeakPtr<BrowserWindowInterface>();
  it->focused = focused;

  // `profile` is intentionally not stored: Profile destruction can be
  // asynchronous. Resolve() derives it from live contents/owner each time.
  if (profile) {
    DCHECK_EQ(profile->GetBaseName().AsUTF8Unsafe(), profile_key);
  }
}

DisplayContext DisplayContextRegistry::Resolve(const Entry& entry) const {
  DisplayContext result;
  result.viewport_id = entry.viewport_id;
  result.space_id = entry.space_id;
  result.profile_key = entry.profile_key;
  result.focused = entry.focused;
  BrowserWindowInterface* viewport = entry.viewport.get();
  BrowserWindowInterface* owner = entry.owner.get();
  result.viewport_browser =
      viewport ? viewport->GetBrowserForMigrationOnly() : nullptr;
  result.owner_browser = owner ? owner->GetBrowserForMigrationOnly() : nullptr;
  result.contents = entry.contents.get();
  if (result.contents) {
    result.profile =
        Profile::FromBrowserContext(result.contents->GetBrowserContext());
  } else if (result.owner_browser) {
    result.profile = result.owner_browser->profile();
  }
  return result;
}

void DisplayContextRegistry::PruneStaleEntries() {
  std::erase_if(entries_, [](const Entry& entry) {
    BrowserWindowInterface* viewport = entry.viewport.get();
    return !viewport || viewport->IsDeleteScheduled();
  });
}

DisplayContext DisplayContextRegistry::ForViewport(Browser* viewport_browser) {
  PruneStaleEntries();
  auto it = std::ranges::find_if(entries_, [&](const Entry& entry) {
    return entry.viewport.get() == viewport_browser;
  });
  return it == entries_.end() ? DisplayContext() : Resolve(*it);
}

DisplayContext DisplayContextRegistry::ForContents(
    content::WebContents* contents) {
  PruneStaleEntries();
  auto it = std::ranges::find_if(entries_, [&](const Entry& entry) {
    return entry.contents.get() == contents;
  });
  return it == entries_.end() ? DisplayContext() : Resolve(*it);
}

DisplayContext DisplayContextRegistry::ForOwner(Browser* owner_browser) {
  PruneStaleEntries();
  auto it = std::ranges::find_if(entries_, [&](const Entry& entry) {
    return entry.owner.get() == owner_browser && entry.focused;
  });
  if (it == entries_.end()) {
    it = std::ranges::find_if(entries_, [&](const Entry& entry) {
      return entry.owner.get() == owner_browser;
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
