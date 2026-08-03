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

bool IsLiveBrowser(Browser* browser) {
  return browser && !browser->IsDeleteScheduled() &&
         !browser->IsAttemptingToCloseBrowser();
}

Browser* ResolveLiveBrowser(
    const base::WeakPtr<BrowserWindowInterface>& browser) {
  BrowserWindowInterface* window = browser.get();
  if (!window || window->IsDeleteScheduled()) {
    return nullptr;
  }
  Browser* resolved = window->GetBrowserForMigrationOnly();
  return IsLiveBrowser(resolved) ? resolved : nullptr;
}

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

uint64_t TangentPresenterManager::NextHandleValue() {
  CHECK_NE(next_host_handle_, std::numeric_limits<uint64_t>::max());
  return ++next_host_handle_;
}

const TangentPresenterManager::HostEntry* TangentPresenterManager::FindEntry(
    uint64_t handle,
    InternalBrowserRole role) const {
  auto it = hosts_.find(handle);
  return it == hosts_.end() || it->second.role != role ? nullptr
                                                       : &it->second;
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
  const workspace::HostHandle handle(NextHandleValue());
  VLOG(1) << "tangent-diag: register space host space=" << space_id
          << " session=" << browser->session_id().id()
          << " handle=" << handle.value();
  HostEntry entry;
  entry.role = InternalBrowserRole::kSpace;
  entry.browser = browser->GetWeakPtr();
  entry.close_subscription = browser->RegisterBrowserDidClose(
      base::BindRepeating(&TangentPresenterManager::OnSpaceHostDidClose,
                          base::Unretained(this), space_id, handle));
  const bool inserted = hosts_.emplace(handle.value(), std::move(entry)).second;
  CHECK(inserted);
  return RegisteredSpaceHost{handle, browser};
}

void TangentPresenterManager::OnSpaceHostDidClose(
    const std::string& space_id,
    workspace::HostHandle expected_handle,
    BrowserWindowInterface* closed_browser) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto it = hosts_.find(expected_handle.value());
  if (it == hosts_.end() || it->second.role != InternalBrowserRole::kSpace ||
      it->second.browser.get() != closed_browser) {
    return;
  }
  hosts_.erase(it);
  TangentWorkspaceService::GetInstance()->UnbindHost(space_id, expected_handle);
}

void TangentPresenterManager::OnPeekHostDidClose(
    workspace::PeekHostHandle expected_handle,
    BrowserWindowInterface* closed_browser) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto it = hosts_.find(expected_handle.value());
  if (it == hosts_.end() || it->second.role != InternalBrowserRole::kPeek ||
      it->second.browser.get() != closed_browser) {
    return;
  }
  // Dropping the entry is the whole job. The logical retirement rides the
  // Peek WebContents observer (its destruction is what OnPeekResourceLost
  // keys off), so there is deliberately no second notification path here.
  hosts_.erase(it);
}

void TangentPresenterManager::PruneStaleFavoritesEntries() {
  std::erase_if(favorites_hosts_, [](const auto& entry) {
    return !entry.second.profile || !ResolveLiveBrowser(entry.second.browser);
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
  const workspace::HostHandle handle(NextHandleValue());
  HostEntry entry;
  entry.role = InternalBrowserRole::kEphemeralViewport;
  entry.browser = browser->GetWeakPtr();
  entry.close_on_retire = false;
  const bool inserted = hosts_.emplace(handle.value(), std::move(entry)).second;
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
    if (Browser* browser = ResolveLiveBrowser(existing->second.browser)) {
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
  return ResolveLiveBrowser(it->second.browser);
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
  return ResolveLiveBrowser(it->second.browser);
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
  auto it = hosts_.find(handle.value());
  // A space handle must never resolve a Peek host even if the integer
  // matched: Peek hosts have their own accessor and their own strong type.
  return it == hosts_.end() || it->second.role == InternalBrowserRole::kPeek
             ? nullptr
             : ResolveLiveBrowser(it->second.browser);
}

void TangentPresenterManager::RetireHost(workspace::HostHandle handle) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (handle.value() == 0) {
    return;
  }
  auto it = hosts_.find(handle.value());
  if (it == hosts_.end() || it->second.role == InternalBrowserRole::kPeek) {
    return;
  }
  Browser* browser = ResolveLiveBrowser(it->second.browser);
  const bool close_on_retire = it->second.close_on_retire;
  // Destroying the subscription distinguishes coordinator-requested retire
  // from an external teardown. The coordinator has already cleared the
  // binding in the former case, so no redundant close notification is sent.
  hosts_.erase(it);
  if (close_on_retire && browser && browser->window()) {
    browser->window()->Close();
  }
}

std::optional<TangentPresenterManager::RegisteredPeekHost>
TangentPresenterManager::CreatePeekBrowser(
    Profile* profile,
    const workspace::ProfileScopedAnchor& anchor,
    uint64_t generation) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!profile || !profile->IsRegularProfile() ||
      anchor.profile_key.value().empty() ||
      anchor.anchor_tab_id.value().empty() || generation == 0 ||
      profile->GetBaseName().AsUTF8Unsafe() != anchor.profile_key.value() ||
      Browser::GetCreationStatusForProfile(profile) !=
          BrowserWindowInterface::CreationStatus::kOk) {
    return std::nullopt;
  }

  Browser::CreateParams params(Browser::TYPE_NORMAL, profile,
                               /*user_gesture=*/false);
  // docs/peek.md: a Peek is process-lifetime only. Restore must have no record
  // it could adopt.
  params.omit_from_session_restore = true;
  params.should_trigger_session_restore = false;
  params.tangent_internal_browser_role =
      static_cast<int32_t>(InternalBrowserRole::kPeek);
  params.tangent_peek_anchor_tab_id = anchor.anchor_tab_id.value();
  params.tangent_peek_generation = generation;
  Browser* browser = Browser::Create(params);
  if (!browser || browser->profile() != profile || !browser->window()) {
    return std::nullopt;
  }
  const InternalBrowserInfo* info =
      GetInternalBrowserInfo(browser->session_id().id());
  if (!info || info->role != InternalBrowserRole::kPeek ||
      info->peek_anchor_tab_id != params.tangent_peek_anchor_tab_id ||
      info->peek_generation != generation) {
    browser->window()->Close();
    return std::nullopt;
  }

  const workspace::PeekHostHandle handle(NextHandleValue());
  HostEntry entry;
  entry.role = InternalBrowserRole::kPeek;
  entry.browser = browser->GetWeakPtr();
  entry.peek_anchor = anchor;
  entry.peek_generation = generation;
  entry.close_subscription = browser->RegisterBrowserDidClose(
      base::BindRepeating(&TangentPresenterManager::OnPeekHostDidClose,
                          base::Unretained(this), handle));
  CHECK(hosts_.emplace(handle.value(), std::move(entry)).second);
  return RegisteredPeekHost{handle, browser};
}

Browser* TangentPresenterManager::ResolvePeekHost(
    workspace::PeekHostHandle handle) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const HostEntry* entry =
      handle.value() == 0
          ? nullptr
          : FindEntry(handle.value(), InternalBrowserRole::kPeek);
  return entry ? ResolveLiveBrowser(entry->browser) : nullptr;
}

std::optional<TangentPresenterManager::PeekHostBinding>
TangentPresenterManager::PeekHostFor(Browser* browser) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!browser) {
    return std::nullopt;
  }
  for (const auto& [handle, entry] : hosts_) {
    if (entry.role != InternalBrowserRole::kPeek ||
        ResolveLiveBrowser(entry.browser) != browser) {
      continue;
    }
    return PeekHostBinding{workspace::PeekHostHandle(handle), entry.peek_anchor,
                           entry.peek_generation, browser};
  }
  return std::nullopt;
}

std::vector<TangentPresenterManager::PeekHostBinding>
TangentPresenterManager::PeekHostBindings() const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  std::vector<PeekHostBinding> bindings;
  for (const auto& [handle, entry] : hosts_) {
    if (entry.role != InternalBrowserRole::kPeek) {
      continue;
    }
    bindings.push_back(PeekHostBinding{workspace::PeekHostHandle(handle),
                                       entry.peek_anchor, entry.peek_generation,
                                       ResolveLiveBrowser(entry.browser)});
  }
  return bindings;
}

void TangentPresenterManager::RetirePeekHost(
    workspace::PeekHostHandle handle) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto it = hosts_.find(handle.value());
  if (it == hosts_.end() || it->second.role != InternalBrowserRole::kPeek) {
    return;
  }
  Browser* browser = ResolveLiveBrowser(it->second.browser);
  hosts_.erase(it);
  if (browser && browser->window()) {
    browser->window()->Close();
  }
}

}  // namespace tangent
