// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tabs/tangent_presenter_manager.h"

#include <limits>
#include <utility>

#include "base/check.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"

namespace tangent {

TangentPresenterManager::TangentPresenterManager()
    : browser_factory_(base::BindRepeating(
          &TangentPresenterManager::CreateInternalBrowser)) {}

TangentPresenterManager::~TangentPresenterManager() = default;

// static
TangentPresenterManager* TangentPresenterManager::GetInstance() {
  static base::NoDestructor<TangentPresenterManager> manager;
  return manager.get();
}

// static
Browser* TangentPresenterManager::CreateInternalBrowser(
    Profile* profile,
    InternalBrowserRole role,
    const std::string& viewport_id,
    const std::string& space_id) {
  CHECK(profile);
  CHECK_NE(role, InternalBrowserRole::kNone);
  if (Browser::GetCreationStatusForProfile(profile) !=
      BrowserWindowInterface::CreationStatus::kOk) {
    return nullptr;
  }
  Browser::CreateParams params(Browser::TYPE_NORMAL, profile,
                               /*user_gesture=*/false);
  // Permanent kSpace hosts and per-profile kFavoritesHost hosts are persisted
  // and restored by Chromium's regular SessionService (tagged via window extra
  // data; docs/tab-model.md, "Persistence and restore"). Every other internal
  // role stays out of the session record.
  params.omit_from_session_restore =
      role != InternalBrowserRole::kSpace &&
      role != InternalBrowserRole::kFavoritesHost;
  params.should_trigger_session_restore = false;
  params.tangent_internal_browser_role = static_cast<int32_t>(role);
  params.tangent_viewport_id = viewport_id;
  params.tangent_space_id = space_id;
  return Browser::Create(params);
}

void TangentPresenterManager::SetBrowserFactoryForTesting(
    BrowserFactory factory) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  CHECK(hosts_.empty());
  CHECK(factory);
  browser_factory_ = std::move(factory);
}

Browser* TangentPresenterManager::ResolveBrowser(
    const base::WeakPtr<BrowserWindowInterface>& browser) const {
  BrowserWindowInterface* window = browser.get();
  if (!window || window->IsDeleteScheduled()) {
    return nullptr;
  }
  Browser* resolved = window->GetBrowserForMigrationOnly();
  return resolved && !resolved->IsAttemptingToCloseBrowser() ? resolved
                                                             : nullptr;
}

workspace::HostHandle TangentPresenterManager::StableHandleForSpace(
    const std::string& space_id) {
  auto it = stable_handles_.find(space_id);
  if (it != stable_handles_.end()) {
    return it->second;
  }
  CHECK_NE(next_host_handle_, std::numeric_limits<uint64_t>::max());
  const workspace::HostHandle handle(++next_host_handle_);
  stable_handles_.emplace(space_id, handle);
  return handle;
}

void TangentPresenterManager::PruneStaleEntries() {
  std::erase_if(hosts_, [this](const auto& entry) {
    return !entry.second.profile || !ResolveBrowser(entry.second.browser);
  });
  std::erase_if(favorites_hosts_, [this](const auto& entry) {
    return !entry.second.profile || !ResolveBrowser(entry.second.browser);
  });
}

Browser* TangentPresenterManager::GetOrCreateSpaceBrowser(
    const std::string& space_id,
    Profile* profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  PruneStaleEntries();
  if (space_id.empty() || !profile) {
    return nullptr;
  }
  auto existing = hosts_.find(space_id);
  if (existing != hosts_.end()) {
    if (existing->second.profile.get() != profile) {
      // A live host under another profile means a rebind skipped the
      // workspace-service retirement transaction. Fail closed.
      LOG(ERROR) << "Space host exists under a different profile for space "
                 << space_id;
      return nullptr;
    }
    if (Browser* browser = ResolveBrowser(existing->second.browser)) {
      return browser;
    }
    hosts_.erase(existing);
  }

  Browser* browser = browser_factory_.Run(profile, InternalBrowserRole::kSpace,
                                          std::string(), space_id);
  if (!browser || browser->profile() != profile ||
      GetInternalBrowserRole(browser->session_id().id()) !=
          InternalBrowserRole::kSpace) {
    return nullptr;
  }
  HostEntry entry;
  entry.profile = profile->GetWeakPtr();
  entry.browser = browser->GetWeakPtr();
  entry.handle = StableHandleForSpace(space_id);
  hosts_.insert_or_assign(space_id, std::move(entry));
  return browser;
}

bool TangentPresenterManager::AdoptRestoredHost(const std::string& space_id,
                                                Browser* browser) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  PruneStaleEntries();
  if (space_id.empty() || !browser || !browser->window() ||
      browser->IsAttemptingToCloseBrowser() ||
      browser->IsDeleteScheduled()) {
    return false;
  }
  if (GetInternalBrowserRole(browser->session_id().id()) !=
      InternalBrowserRole::kSpace) {
    return false;
  }
  if (hosts_.contains(space_id)) {
    // A live host is already bound (duplicate restored record, or restore
    // raced a lazily created host). The caller discards the candidate.
    return false;
  }
  HostEntry entry;
  entry.profile = browser->profile()->GetWeakPtr();
  entry.browser = browser->GetWeakPtr();
  entry.handle = StableHandleForSpace(space_id);
  hosts_.insert_or_assign(space_id, std::move(entry));
  return true;
}

Browser* TangentPresenterManager::GetOrCreateFavoritesBrowser(
    Profile* profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  PruneStaleEntries();
  if (!profile || profile->IsOffTheRecord()) {
    return nullptr;
  }
  const std::string profile_key = profile->GetBaseName().AsUTF8Unsafe();
  auto existing = favorites_hosts_.find(profile_key);
  if (existing != favorites_hosts_.end()) {
    if (existing->second.profile.get() != profile) {
      // A live favorites host under a different Profile object for the same
      // key means the key was reused across a profile destroy/reload without
      // the host dying with it. Fail closed.
      LOG(ERROR) << "Favorites host exists under a different profile object "
                    "for key "
                 << profile_key;
      return nullptr;
    }
    if (Browser* browser = ResolveBrowser(existing->second.browser)) {
      return browser;
    }
    favorites_hosts_.erase(existing);
  }

  Browser* browser =
      browser_factory_.Run(profile, InternalBrowserRole::kFavoritesHost,
                           std::string(), std::string());
  if (!browser || browser->profile() != profile ||
      GetInternalBrowserRole(browser->session_id().id()) !=
          InternalBrowserRole::kFavoritesHost) {
    return nullptr;
  }
  HostEntry entry;
  entry.profile = profile->GetWeakPtr();
  entry.browser = browser->GetWeakPtr();
  favorites_hosts_.insert_or_assign(profile_key, std::move(entry));
  return browser;
}

Browser* TangentPresenterManager::GetFavoritesBrowser(Profile* profile) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!profile) {
    return nullptr;
  }
  auto it = favorites_hosts_.find(profile->GetBaseName().AsUTF8Unsafe());
  if (it == favorites_hosts_.end() || it->second.profile.get() != profile) {
    return nullptr;
  }
  return ResolveBrowser(it->second.browser);
}

Browser* TangentPresenterManager::GetFavoritesBrowserForProfileKey(
    const std::string& profile_key) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (profile_key.empty()) {
    return nullptr;
  }
  auto it = favorites_hosts_.find(profile_key);
  if (it == favorites_hosts_.end() || !it->second.profile) {
    return nullptr;
  }
  return ResolveBrowser(it->second.browser);
}

bool TangentPresenterManager::AdoptRestoredFavoritesHost(Browser* browser) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  PruneStaleEntries();
  if (!browser || !browser->window() || !browser->profile() ||
      browser->profile()->IsOffTheRecord() ||
      browser->IsAttemptingToCloseBrowser() || browser->IsDeleteScheduled()) {
    return false;
  }
  if (GetInternalBrowserRole(browser->session_id().id()) !=
      InternalBrowserRole::kFavoritesHost) {
    return false;
  }
  const std::string profile_key =
      browser->profile()->GetBaseName().AsUTF8Unsafe();
  if (favorites_hosts_.contains(profile_key)) {
    // Duplicate restored record (or restore raced a lazily created host).
    // The caller discards the candidate.
    return false;
  }
  HostEntry entry;
  entry.profile = browser->profile()->GetWeakPtr();
  entry.browser = browser->GetWeakPtr();
  favorites_hosts_.insert_or_assign(profile_key, std::move(entry));
  return true;
}

Browser* TangentPresenterManager::GetSpaceBrowser(const std::string& space_id,
                                                  Profile* profile) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!profile || space_id.empty()) {
    return nullptr;
  }
  auto it = hosts_.find(space_id);
  if (it == hosts_.end() || it->second.profile.get() != profile) {
    return nullptr;
  }
  return ResolveBrowser(it->second.browser);
}

workspace::HostHandle TangentPresenterManager::HostHandleForSpace(
    const std::string& space_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto it = hosts_.find(space_id);
  if (it == hosts_.end() || !ResolveBrowser(it->second.browser)) {
    return workspace::HostHandle(0);
  }
  return it->second.handle;
}

Browser* TangentPresenterManager::ResolveHostBrowser(
    workspace::HostHandle handle) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (handle.value() == 0) {
    return nullptr;
  }
  for (const auto& [space_id, entry] : hosts_) {
    if (entry.handle == handle) {
      return ResolveBrowser(entry.browser);
    }
  }
  return nullptr;
}

void TangentPresenterManager::RetireHost(workspace::HostHandle handle) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (handle.value() == 0) {
    return;
  }
  for (auto it = hosts_.begin(); it != hosts_.end(); ++it) {
    if (it->second.handle != handle) {
      continue;
    }
    Browser* browser = ResolveBrowser(it->second.browser);
    hosts_.erase(it);
    if (browser && browser->window()) {
      browser->window()->Close();
    }
    return;
  }
}

}  // namespace tangent
