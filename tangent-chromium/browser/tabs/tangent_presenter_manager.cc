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
#include "tangent/browser/workspace/tangent_workspace_service.h"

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
    const std::string& space_id) {
  CHECK(profile);
  CHECK_NE(role, InternalBrowserRole::kNone);
  if (!profile->IsRegularProfile()) {
    return nullptr;
  }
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

std::optional<TangentPresenterManager::RegisteredSpaceHost>
TangentPresenterManager::RegisterSpaceHost(const std::string& space_id,
                                           Browser* browser) {
  if (space_id.empty() || !browser || !browser->window() ||
      !browser->is_type_normal() || !browser->profile() ||
      !browser->profile()->IsRegularProfile() ||
      browser->IsAttemptingToCloseBrowser() || browser->IsDeleteScheduled()) {
    return std::nullopt;
  }
  const InternalBrowserInfo* info =
      GetInternalBrowserInfo(browser->session_id().id());
  if (!info || info->role != InternalBrowserRole::kSpace ||
      info->space_id != space_id) {
    return std::nullopt;
  }
  CHECK_NE(next_host_handle_, std::numeric_limits<uint64_t>::max());
  const workspace::HostHandle handle(++next_host_handle_);
  VLOG(1) << "tangent-diag: register space host space=" << space_id
          << " session=" << browser->session_id().id()
          << " handle=" << handle.value();
  HostEntry entry;
  entry.browser = browser->GetWeakPtr();
  entry.close_subscription = browser->RegisterBrowserDidClose(
      base::BindRepeating(&TangentPresenterManager::OnSpaceHostDidClose,
                          base::Unretained(this), space_id, handle));
  const bool inserted = hosts_.emplace(handle, std::move(entry)).second;
  CHECK(inserted);
  return RegisteredSpaceHost{handle, browser};
}

void TangentPresenterManager::OnSpaceHostDidClose(
    const std::string& space_id,
    workspace::HostHandle expected_handle,
    BrowserWindowInterface* closed_browser) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto it = hosts_.find(expected_handle);
  if (it == hosts_.end() || it->second.browser.get() != closed_browser) {
    return;
  }
  hosts_.erase(it);
  TangentWorkspaceService::GetInstance()->UnbindHost(space_id, expected_handle);
}

void TangentPresenterManager::PruneStaleFavoritesEntries() {
  std::erase_if(favorites_hosts_, [this](const auto& entry) {
    return !entry.second.profile || !ResolveBrowser(entry.second.browser);
  });
}

std::optional<TangentPresenterManager::RegisteredSpaceHost>
TangentPresenterManager::CreateSpaceBrowser(const std::string& space_id,
                                            Profile* profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (space_id.empty() || !profile || !profile->IsRegularProfile()) {
    return std::nullopt;
  }

  Browser* browser =
      browser_factory_.Run(profile, InternalBrowserRole::kSpace, space_id);
  if (!browser || browser->profile() != profile) {
    return std::nullopt;
  }
  return RegisterSpaceHost(space_id, browser);
}

std::optional<TangentPresenterManager::RegisteredSpaceHost>
TangentPresenterManager::AdoptRestoredHost(const std::string& space_id,
                                           Browser* browser) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (space_id.empty() || !browser || !browser->window() ||
      !browser->is_type_normal() || !browser->profile() ||
      !browser->profile()->IsRegularProfile() ||
      browser->IsAttemptingToCloseBrowser() || browser->IsDeleteScheduled()) {
    return std::nullopt;
  }
  return RegisterSpaceHost(space_id, browser);
}

std::optional<TangentPresenterManager::RegisteredSpaceHost>
TangentPresenterManager::RegisterEphemeralViewportHost(Browser* browser) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!browser || !browser->window() || !browser->profile() ||
      !browser->profile()->IsIncognitoProfile() ||
      browser->profile()->IsGuestSession() ||
      browser->IsAttemptingToCloseBrowser() || browser->IsDeleteScheduled() ||
      GetInternalBrowserRole(browser->session_id().id()) !=
          InternalBrowserRole::kEphemeralViewport) {
    return std::nullopt;
  }
  CHECK_NE(next_host_handle_, std::numeric_limits<uint64_t>::max());
  const workspace::HostHandle handle(++next_host_handle_);
  HostEntry entry;
  entry.browser = browser->GetWeakPtr();
  entry.close_on_retire = false;
  const bool inserted = hosts_.emplace(handle, std::move(entry)).second;
  CHECK(inserted);
  return RegisteredSpaceHost{handle, browser};
}

Browser* TangentPresenterManager::GetOrCreateFavoritesBrowser(
    Profile* profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  PruneStaleFavoritesEntries();
  if (!profile || !profile->IsRegularProfile()) {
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

  Browser* browser = browser_factory_.Run(
      profile, InternalBrowserRole::kFavoritesHost, std::string());
  if (!browser || browser->profile() != profile ||
      GetInternalBrowserRole(browser->session_id().id()) !=
          InternalBrowserRole::kFavoritesHost) {
    return nullptr;
  }
  FavoritesHostEntry entry;
  entry.profile = profile->GetWeakPtr();
  entry.browser = browser->GetWeakPtr();
  favorites_hosts_.insert_or_assign(profile_key, std::move(entry));
  return browser;
}

Browser* TangentPresenterManager::GetFavoritesBrowser(Profile* profile) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!profile || !profile->IsRegularProfile()) {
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
  PruneStaleFavoritesEntries();
  if (!browser || !browser->window() || !browser->is_type_normal() ||
      !browser->profile() || !browser->profile()->IsRegularProfile() ||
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
  FavoritesHostEntry entry;
  entry.profile = browser->profile()->GetWeakPtr();
  entry.browser = browser->GetWeakPtr();
  favorites_hosts_.insert_or_assign(profile_key, std::move(entry));
  return true;
}

Browser* TangentPresenterManager::ResolveHostBrowser(
    workspace::HostHandle handle) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (handle.value() == 0) {
    return nullptr;
  }
  auto it = hosts_.find(handle);
  return it == hosts_.end() ? nullptr : ResolveBrowser(it->second.browser);
}

void TangentPresenterManager::RetireHost(workspace::HostHandle handle) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (handle.value() == 0) {
    return;
  }
  auto it = hosts_.find(handle);
  if (it == hosts_.end()) {
    return;
  }
  Browser* browser = ResolveBrowser(it->second.browser);
  const bool close_on_retire = it->second.close_on_retire;
  // Destroying the subscription distinguishes coordinator-requested retire
  // from an external teardown. The coordinator has already cleared the
  // binding in the former case, so no redundant close notification is sent.
  hosts_.erase(it);
  if (close_on_retire && browser && browser->window()) {
    browser->window()->Close();
  }
}

}  // namespace tangent
