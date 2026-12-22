// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tabs/tangent_presenter_manager.h"

#include <algorithm>
#include <limits>
#include <memory>
#include <utility>

#include "base/check.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/task/task_traits.h"
#include "base/time/time.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/create_browser_window.h"
#include "chrome/browser/ui/browser_window/public/desktop_browser_window_capabilities.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "content/public/browser/browser_task_traits.h"
#include "content/public/browser/browser_thread.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/ui/views/tangent_frame_clock.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"

namespace tangent {

bool IsLiveBrowser(Browser* browser) {
  return browser && !IsCloseCommitted(browser);
}

Browser* ResolveLiveBrowser(
    const base::WeakPtr<BrowserWindowInterface>& browser) {
  BrowserWindowInterface* window = browser.get();
  if (!window || window->IsDeleteScheduled()) {
    return nullptr;
  }
  Browser* resolved = tangent::BrowserForInterface(window);
  return IsLiveBrowser(resolved) ? resolved : nullptr;
}

TangentPresenterManager::TangentPresenterManager() = default;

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
  if (GetBrowserWindowCreationStatusForProfile(*profile) !=
      BrowserWindowInterface::CreationStatus::kOk) {
    return nullptr;
  }
  BrowserWindowCreateParams params(BrowserWindowInterface::TYPE_NORMAL, profile,
                                   /*from_user_gesture=*/false);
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
  return BrowserForInterface(CreateBrowserWindow(std::move(params)));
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
  if (space_id.empty() || !browser || !browser->GetWindow() ||
      browser->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
      !browser->GetProfile() || !browser->GetProfile()->IsRegularProfile() ||
      browser->capabilities()->IsAttemptingToCloseBrowser() ||
      browser->IsDeleteScheduled()) {
    return std::nullopt;
  }
  const InternalBrowserInfo* info =
      GetInternalBrowserInfo(browser->GetSessionID().id());
  if (!info || info->role != InternalBrowserRole::kSpace ||
      info->space_id != space_id) {
    return std::nullopt;
  }
  const workspace::HostHandle handle(NextHandleValue());
  VLOG(1) << "tangent-diag: register space host space=" << space_id
          << " session=" << browser->GetSessionID().id()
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
  DeferSparePeekArm(it->second.peek_anchor.profile_key.value());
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
      CreateInternalBrowser(profile, InternalBrowserRole::kSpace, space_id);
  if (!browser || browser->GetProfile() != profile) {
    return std::nullopt;
  }
  return RegisterSpaceHost(space_id, browser);
}

std::optional<TangentPresenterManager::RegisteredSpaceHost>
TangentPresenterManager::AdoptRestoredHost(const std::string& space_id,
                                           Browser* browser) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (space_id.empty() || !browser || !browser->GetWindow() ||
      browser->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
      !browser->GetProfile() || !browser->GetProfile()->IsRegularProfile() ||
      browser->capabilities()->IsAttemptingToCloseBrowser() ||
      browser->IsDeleteScheduled()) {
    return std::nullopt;
  }
  return RegisterSpaceHost(space_id, browser);
}

std::optional<TangentPresenterManager::RegisteredSpaceHost>
TangentPresenterManager::RegisterEphemeralViewportHost(Browser* browser) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!browser || !browser->GetWindow() || !browser->GetProfile() ||
      !browser->GetProfile()->IsIncognitoProfile() ||
      browser->GetProfile()->IsGuestSession() ||
      browser->capabilities()->IsAttemptingToCloseBrowser() ||
      browser->IsDeleteScheduled() ||
      GetInternalBrowserRole(browser->GetSessionID().id()) !=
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

  Browser* browser = CreateInternalBrowser(
      profile, InternalBrowserRole::kFavoritesHost, std::string());
  if (!browser || browser->GetProfile() != profile ||
      GetInternalBrowserRole(browser->GetSessionID().id()) !=
          InternalBrowserRole::kFavoritesHost) {
    return nullptr;
  }
  FavoritesHostEntry entry;
  entry.profile = profile->GetWeakPtr();
  entry.browser = browser->GetWeakPtr();
  favorites_hosts_.insert_or_assign(profile_key, std::move(entry));
  // A profile with favourites can Peek: arm its spare host off the click.
  ScheduleSparePeekHost(profile);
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
  if (!browser || !browser->GetWindow() ||
      browser->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
      !browser->GetProfile() || !browser->GetProfile()->IsRegularProfile() ||
      browser->capabilities()->IsAttemptingToCloseBrowser() ||
      browser->IsDeleteScheduled()) {
    return false;
  }
  if (GetInternalBrowserRole(browser->GetSessionID().id()) !=
      InternalBrowserRole::kFavoritesHost) {
    return false;
  }
  const std::string profile_key =
      browser->GetProfile()->GetBaseName().AsUTF8Unsafe();
  if (favorites_hosts_.contains(profile_key)) {
    // Duplicate restored record (or restore raced a lazily created host).
    // The caller discards the candidate.
    return false;
  }
  FavoritesHostEntry entry;
  entry.profile = browser->GetProfile()->GetWeakPtr();
  entry.browser = browser->GetWeakPtr();
  favorites_hosts_.insert_or_assign(profile_key, std::move(entry));
  ScheduleSparePeekHost(browser->GetProfile());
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
  if (close_on_retire && browser && browser->GetWindow()) {
    browser->GetWindow()->Close();
  }
}

namespace {

// Idle distance between a trigger (favorites host appears, adoption,
// retirement) and arming the next spare: past the open motion (~250 ms) and
// past a close melt plus its recede-back (~500 ms), with margin — but short
// enough that back-to-back Peeks slower than this cadence still adopt a
// spare instead of falling back to the on-click build.
constexpr base::TimeDelta kSpareArmDelay = base::Milliseconds(700);

// Building a spare holds the UI thread for 15 to 45 ms, two to five frames of
// whatever moves. It waits this many times for the windows to rest, about ten
// seconds, then goes ahead: a page that loads for minutes must not cost the
// next Peek its spare.
constexpr int kMostSpareArmWaits = 14;

// A retired host's physical close costs ~16 ms of UI thread (BrowserView
// teardown) and retirement happens at the close melt's END — synchronous
// close dropped the first frames of the recede-back that follows. Past it,
// the screen is static and the cost is invisible.
constexpr base::TimeDelta kPeekCloseDelay = base::Milliseconds(500);

bool AnyPeekOpening() {
  for (const workspace::PeekRecord& peek :
       TangentWorkspaceService::GetInstance()->state().Snapshot().peeks) {
    if (peek.phase == workspace::PeekPhase::kOpening) {
      return true;
    }
  }
  return false;
}

bool IsUsablePeekHost(Browser* browser, Profile* profile) {
  return IsLiveBrowser(browser) && browser->GetWindow() &&
         browser->GetProfile() == profile &&
         browser->tab_strip_model()->count() == 1;
}

}  // namespace

std::optional<std::pair<Browser*, base::Uuid>>
TangentPresenterManager::BuildPeekHost(Profile* profile,
                                       const std::string& anchor_tab_id,
                                       uint64_t generation) {
  BrowserWindowCreateParams params(BrowserWindowInterface::TYPE_NORMAL, profile,
                                   /*from_user_gesture=*/false);
  // docs/peek.md: a Peek is process-lifetime only. Restore must have no record
  // it could adopt.
  params.omit_from_session_restore = true;
  params.should_trigger_session_restore = false;
  params.tangent_internal_browser_role =
      static_cast<int32_t>(InternalBrowserRole::kPeek);
  params.tangent_peek_anchor_tab_id = anchor_tab_id;
  params.tangent_peek_generation = generation;
  const base::TimeTicks create_started = base::TimeTicks::Now();
  Browser* browser =
      BrowserForInterface(CreateBrowserWindow(std::move(params)));
  const base::TimeTicks created = base::TimeTicks::Now();
  if (!browser || browser->GetProfile() != profile || !browser->GetWindow()) {
    return std::nullopt;
  }
  const InternalBrowserInfo* info =
      GetInternalBrowserInfo(browser->GetSessionID().id());
  if (!info || info->role != InternalBrowserRole::kPeek ||
      info->peek_anchor_tab_id != anchor_tab_id ||
      info->peek_generation != generation) {
    browser->GetWindow()->Close();
    return std::nullopt;
  }
  // The host's ONE tab, blank until the Peek navigates it. Appended here so a
  // spare is a complete host, not half of one.
  std::unique_ptr<content::WebContents> contents =
      content::WebContents::Create(content::WebContents::CreateParams(profile));
  const base::Uuid tab_id = TangentTabId::GetOrCreate(contents.get());
  browser->tab_strip_model()->AppendWebContents(std::move(contents),
                                                /*foreground=*/true);
  if (!TangentTabId::FindInModel(browser->tab_strip_model(), tab_id) ||
      browser->tab_strip_model()->count() != 1) {
    browser->GetWindow()->Close();
    return std::nullopt;
  }
  VLOG(1) << "tangent-diag: peek host built: Browser::Create "
          << (created - create_started).InMillisecondsF() << "ms, tab "
          << (base::TimeTicks::Now() - created).InMillisecondsF() << "ms ("
          << (generation == 0 ? "spare" : "bound") << ", generation "
          << generation << ")";
  return std::make_pair(browser, tab_id);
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
      GetBrowserWindowCreationStatusForProfile(*profile) !=
          BrowserWindowInterface::CreationStatus::kOk) {
    return std::nullopt;
  }
  const std::string profile_key = anchor.profile_key.value();

  // Adopt the profile's spare when it is exactly what a fresh host would be:
  // live, this profile's, role kPeek and still unbound, one tab. Anything
  // else is closed and forgotten; the fresh path below covers the click.
  Browser* browser = nullptr;
  base::Uuid tab_id;
  auto spare = spare_peek_hosts_.find(profile_key);
  if (spare != spare_peek_hosts_.end()) {
    Browser* candidate = ResolveLiveBrowser(spare->second.browser);
    const InternalBrowserInfo* info =
        candidate ? GetInternalBrowserInfo(candidate->GetSessionID().id())
                  : nullptr;
    const bool usable =
        candidate && spare->second.profile.get() == profile &&
        IsUsablePeekHost(candidate, profile) && info &&
        info->role == InternalBrowserRole::kPeek && !info->peek_bound() &&
        TangentTabId::FindInModel(candidate->tab_strip_model(),
                                  spare->second.tab_id);
    if (usable) {
      BindPeekHost(candidate->GetSessionID().id(), anchor.anchor_tab_id.value(),
                   generation);
      browser = candidate;
      tab_id = spare->second.tab_id;
      VLOG(1) << "tangent-diag: peek host adopted spare (generation "
              << generation << ")";
    } else if (candidate && candidate->GetWindow()) {
      LOG(ERROR) << "tangent-diag: peek spare host unusable; closing it";
      candidate->GetWindow()->Close();
    }
    // Erasing drops the spare's close subscription; the bound entry below
    // registers its own.
    spare_peek_hosts_.erase(spare);
  }
  if (!browser) {
    std::optional<std::pair<Browser*, base::Uuid>> built =
        BuildPeekHost(profile, anchor.anchor_tab_id.value(), generation);
    if (!built) {
      return std::nullopt;
    }
    browser = built->first;
    tab_id = built->second;
  }
  // One verification for both paths: the host is bound to exactly this Peek.
  const InternalBrowserInfo* info =
      GetInternalBrowserInfo(browser->GetSessionID().id());
  CHECK(info && info->role == InternalBrowserRole::kPeek &&
        info->peek_anchor_tab_id == anchor.anchor_tab_id.value() &&
        info->peek_generation == generation &&
        IsUsablePeekHost(browser, profile));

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
  ScheduleSparePeekHost(profile);
  return RegisteredPeekHost{handle, browser, tab_id};
}

void TangentPresenterManager::ScheduleSparePeekHost(Profile* profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!profile || !profile->IsRegularProfile()) {
    return;
  }
  const std::string profile_key = profile->GetBaseName().AsUTF8Unsafe();
  DeferSparePeekArm(profile_key);
  if (SparePeekHostFor(profile) || spare_arms_pending_.contains(profile_key)) {
    return;
  }
  spare_arms_pending_.insert(profile_key);
  content::GetUIThreadTaskRunner({base::TaskPriority::BEST_EFFORT})
      ->PostDelayedTask(
          FROM_HERE,
          base::BindOnce(&TangentPresenterManager::ArmSparePeekHostIfStillWanted,
                         base::Unretained(this), profile_key,
                         profile->GetWeakPtr(), /*waits=*/0),
          kSpareArmDelay);
}

void TangentPresenterManager::DeferSparePeekArm(const std::string& profile_key) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  base::TimeTicks& not_before = spare_arm_not_before_[profile_key];
  not_before = std::max(not_before, base::TimeTicks::Now() + kSpareArmDelay);
}

void TangentPresenterManager::ArmSparePeekHostIfStillWanted(
    const std::string& profile_key,
    base::WeakPtr<Profile> profile,
    int waits) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  spare_arms_pending_.erase(profile_key);
  if (!profile) {
    spare_arm_not_before_.erase(profile_key);
    return;
  }
  // Never inside a Peek's own presentation: a retirement bumped the clock
  // past its close melt and recede-back, and an Opening Peek is mid-growth
  // right now. Arming while one is LIVE stays allowed — that is what makes
  // the NEXT back-to-back Peek instant.
  const base::TimeTicks now = base::TimeTicks::Now();
  auto not_before = spare_arm_not_before_.find(profile_key);
  base::TimeDelta wait;
  if (not_before != spare_arm_not_before_.end() &&
      now < not_before->second) {
    wait = not_before->second - now;
  } else if (AnyPeekOpening()) {
    wait = kSpareArmDelay;
  } else if (waits < kMostSpareArmWaits && TangentFrameClock::AnyRunning()) {
    wait = kSpareArmDelay;
    ++waits;
  }
  if (!wait.is_zero()) {
    spare_arms_pending_.insert(profile_key);
    content::GetUIThreadTaskRunner({base::TaskPriority::BEST_EFFORT})
        ->PostDelayedTask(
            FROM_HERE,
            base::BindOnce(
                &TangentPresenterManager::ArmSparePeekHostIfStillWanted,
                base::Unretained(this), profile_key, profile, waits),
            wait);
    return;
  }
  spare_arm_not_before_.erase(profile_key);
  ArmSparePeekHost(profile.get());
}

Browser* TangentPresenterManager::ArmSparePeekHost(Profile* profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!profile || !profile->IsRegularProfile() ||
      GetBrowserWindowCreationStatusForProfile(*profile) !=
          BrowserWindowInterface::CreationStatus::kOk) {
    return nullptr;
  }
  if (Browser* existing = SparePeekHostFor(profile)) {
    return existing;
  }
  const std::string profile_key = profile->GetBaseName().AsUTF8Unsafe();
  spare_peek_hosts_.erase(profile_key);
  std::optional<std::pair<Browser*, base::Uuid>> built =
      BuildPeekHost(profile, std::string(), /*generation=*/0);
  if (!built) {
    return nullptr;
  }
  SparePeekHost spare;
  spare.profile = profile->GetWeakPtr();
  spare.browser = built->first->GetWeakPtr();
  spare.tab_id = built->second;
  spare.close_subscription = built->first->RegisterBrowserDidClose(
      base::BindRepeating(&TangentPresenterManager::OnSparePeekHostDidClose,
                          base::Unretained(this), profile_key));
  spare_peek_hosts_.insert_or_assign(profile_key, std::move(spare));
  return built->first;
}

Browser* TangentPresenterManager::SparePeekHostFor(Profile* profile) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!profile) {
    return nullptr;
  }
  auto it = spare_peek_hosts_.find(profile->GetBaseName().AsUTF8Unsafe());
  if (it == spare_peek_hosts_.end() || it->second.profile.get() != profile) {
    return nullptr;
  }
  return ResolveLiveBrowser(it->second.browser);
}

void TangentPresenterManager::DropSparePeekHost(
    const std::string& profile_key) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto it = spare_peek_hosts_.find(profile_key);
  if (it == spare_peek_hosts_.end()) {
    return;
  }
  Browser* browser = ResolveLiveBrowser(it->second.browser);
  spare_peek_hosts_.erase(it);
  if (browser && browser->GetWindow()) {
    browser->GetWindow()->Close();
  }
}

void TangentPresenterManager::OnSparePeekHostDidClose(
    const std::string& profile_key,
    BrowserWindowInterface* closed_browser) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto it = spare_peek_hosts_.find(profile_key);
  if (it != spare_peek_hosts_.end() &&
      it->second.browser.get() == closed_browser) {
    spare_peek_hosts_.erase(it);
  }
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
  DeferSparePeekArm(it->second.peek_anchor.profile_key.value());
  Browser* browser = ResolveLiveBrowser(it->second.browser);
  hosts_.erase(it);
  if (!browser || !browser->GetWindow()) {
    return;
  }
  // Logical retirement is complete (the entry is gone; nothing resolves this
  // host any more). Only the physical window close is deferred, clear of the
  // dismissal's recede-back.
  const int32_t session_id = browser->GetSessionID().id();
  pending_peek_closes_[session_id] = browser->GetWeakPtr();
  content::GetUIThreadTaskRunner({base::TaskPriority::BEST_EFFORT})
      ->PostDelayedTask(
          FROM_HERE,
          base::BindOnce(&TangentPresenterManager::ClosePendingPeekHost,
                         base::Unretained(this), session_id),
          kPeekCloseDelay);
}

void TangentPresenterManager::ClosePendingPeekHost(int32_t session_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto it = pending_peek_closes_.find(session_id);
  if (it == pending_peek_closes_.end()) {
    return;
  }
  Browser* browser = ResolveLiveBrowser(it->second);
  pending_peek_closes_.erase(it);
  if (browser && browser->GetWindow()) {
    browser->GetWindow()->Close();
  }
}

bool TangentPresenterManager::IsPeekHostClosePending(
    const Browser* browser) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!browser) {
    return false;
  }
  auto it = pending_peek_closes_.find(browser->GetSessionID().id());
  return it != pending_peek_closes_.end() &&
         it->second.get() ==
             static_cast<const BrowserWindowInterface*>(browser);
}

}  // namespace tangent
