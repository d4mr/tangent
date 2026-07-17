// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tabs/tangent_presenter_manager.h"

#include <algorithm>
#include <limits>
#include <map>
#include <memory>
#include <numeric>
#include <optional>
#include <set>
#include <utility>
#include <variant>
#include <vector>

#include "base/auto_reset.h"
#include "base/check.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/location.h"
#include "base/logging.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/tabs/tab_enums.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/web_contents.h"
#include "ui/gfx/range/range.h"

namespace tangent {

namespace {

using DetachedTabs =
    std::vector<std::variant<std::unique_ptr<DetachedTab>,
                             std::unique_ptr<DetachedTabCollection>>>;

bool InsertDetachedTabs(TabStripModel* target, DetachedTabs detached) {
  CHECK(target);
  for (auto& tab_or_collection : detached) {
    if (auto* tab =
            std::get_if<std::unique_ptr<DetachedTab>>(&tab_or_collection)) {
      if (!*tab || !(*tab)->tab) {
        return false;
      }
      const int add_types =
          (*tab)->was_pinned_at_time_of_removal ? AddTabTypes::ADD_PINNED : 0;
      target->InsertDetachedTabAt(target->count(), std::move((*tab)->tab),
                                  add_types);
      continue;
    }

    auto* collection =
        std::get_if<std::unique_ptr<DetachedTabCollection>>(&tab_or_collection);
    if (!collection || !*collection) {
      return false;
    }
    if (std::holds_alternative<std::unique_ptr<tabs::TabGroupTabCollection>>(
            (*collection)->collection_)) {
      target->InsertDetachedTabGroupAt(std::move(*collection), target->count());
    } else {
      const bool pinned = (*collection)->pinned_;
      target->InsertDetachedSplitTabAt(
          std::move(*collection),
          pinned ? target->IndexOfFirstNonPinnedTab() : target->count(),
          pinned);
    }
  }
  return true;
}

}  // namespace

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
  params.omit_from_session_restore = true;
  params.should_trigger_session_restore = false;
  params.tangent_internal_browser_role = static_cast<int32_t>(role);
  params.tangent_viewport_id = viewport_id;
  params.tangent_space_id = space_id;
  return Browser::Create(params);
}

// static
std::string TangentPresenterManager::ProfileKey(Profile* profile) {
  CHECK(profile);
  return profile->GetPath().AsUTF8Unsafe();
}

// static
workspace::ProfileKey TangentPresenterManager::WorkspaceProfileKey(
    Profile* profile) {
  CHECK(profile);
  return workspace::ProfileKey(
      profile->GetBaseName().AsUTF8Unsafe());
}

void TangentPresenterManager::SetOrderedSpaceTabsResolver(
    OrderedSpaceTabsResolver resolver) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  resolver_ = std::move(resolver);
}

void TangentPresenterManager::SetBrowserCreatedCallback(
    BrowserCreatedCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  browser_created_callback_ = std::move(callback);
}

void TangentPresenterManager::SetTabMoveObservationPauser(
    TabMoveObservationPauser pauser) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  tab_move_observation_pauser_ = std::move(pauser);
}

void TangentPresenterManager::SetBrowserFactoryForTesting(
    BrowserFactory factory) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  CHECK(parking_browsers_.empty());
  CHECK(presenters_.empty());
  CHECK(factory);
  browser_factory_ = std::move(factory);
}

bool TangentPresenterManager::IsCurrent(const std::string& viewport_id,
                                        uint64_t generation) const {
  const workspace::ViewportRecord* viewport = workspace_state_.FindViewport(
      workspace::ViewportId(viewport_id));
  return viewport && viewport->pending &&
         viewport->pending->token.generation == generation;
}

bool TangentPresenterManager::EnsureWorkspaceIdentity(
    const std::string& viewport_id,
    const std::string& space_id,
    Profile* profile) {
  CHECK(profile);
  const workspace::ViewportId typed_viewport(viewport_id);
  const workspace::SpaceId typed_space(space_id);
  const workspace::ProfileKey profile_key = WorkspaceProfileKey(profile);

  const workspace::SpaceRecord* existing_space =
      workspace_state_.FindSpace(typed_space);
  if (!existing_space) {
    if (workspace_state_.AddSpace(typed_space, profile_key) !=
        workspace::Status::kOk) {
      return false;
    }
  } else if (existing_space->profile_key != profile_key) {
    return false;
  }

  if (!workspace_state_.FindViewport(typed_viewport)) {
    if (workspace_state_.RegisterViewport(typed_viewport) !=
        workspace::Status::kOk) {
      return false;
    }
  }
  CheckWorkspaceInvariants();
  return true;
}

workspace::SelectionToken TangentPresenterManager::SelectionTokenFor(
    const MountRequest& request) const {
  return workspace::SelectionToken{workspace::ViewportId(request.viewport_id),
                                   workspace::SpaceId(request.space_id),
                                   request.generation};
}

workspace::HostHandle TangentPresenterManager::NextHostHandle() {
  CHECK_NE(next_host_handle_, std::numeric_limits<uint64_t>::max());
  return workspace::HostHandle(++next_host_handle_);
}

void TangentPresenterManager::CheckWorkspaceInvariants() const {
  std::string error;
  CHECK(workspace_state_.CheckInvariants(&error)) << error;
}

uint64_t TangentPresenterManager::MountSpace(const std::string& viewport_id,
                                             Profile* profile,
                                             const std::string& space_id,
                                             TransactionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  PruneStaleEntries();
  if (viewport_id.empty() || !profile || space_id.empty()) {
    RunCallback(std::move(callback),
                ResultFor(PresenterTransactionStatus::kInvalidRequest,
                          viewport_id, space_id, 0));
    return 0;
  }

  if (!EnsureWorkspaceIdentity(viewport_id, space_id, profile)) {
    RunCallback(std::move(callback),
                ResultFor(PresenterTransactionStatus::kInvalidRequest,
                          viewport_id, space_id, 0));
    return 0;
  }
  workspace::BeginSelectionResult begin = workspace_state_.BeginSelection(
      workspace::ViewportId(viewport_id), workspace::SpaceId(space_id));
  if (begin.status != workspace::Status::kOk || !begin.token) {
    RunCallback(
        std::move(callback),
        ResultFor(begin.status == workspace::Status::kClaimedByOtherViewport
                      ? PresenterTransactionStatus::kSpacePresentedElsewhere
                      : PresenterTransactionStatus::kInvalidRequest,
                  viewport_id, space_id, 0));
    return 0;
  }
  CheckWorkspaceInvariants();

  MountRequest request{viewport_id,
                       space_id,
                       ProfileKey(profile),
                       profile->GetWeakPtr(),
                       begin.token->generation,
                       std::move(callback)};
  const uint64_t generation = request.generation;
  if (transaction_in_progress_) {
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(&TangentPresenterManager::StartMount,
                       weak_factory_.GetWeakPtr(), std::move(request)));
  } else {
    StartMount(std::move(request));
  }
  return generation;
}

uint64_t TangentPresenterManager::UnmountViewport(
    const std::string& viewport_id,
    TransactionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  PruneStaleEntries();
  if (viewport_id.empty()) {
    RunCallback(std::move(callback),
                ResultFor(PresenterTransactionStatus::kInvalidRequest,
                          viewport_id, std::string(), 0));
    return 0;
  }

  uint64_t generation = 0;
  if (const workspace::ViewportRecord* viewport =
          workspace_state_.FindViewport(workspace::ViewportId(viewport_id));
      viewport && viewport->pending) {
    generation = viewport->pending->token.generation;
  }
  UnmountRequest request{viewport_id, generation, std::move(callback)};
  if (transaction_in_progress_) {
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(&TangentPresenterManager::StartUnmount,
                       weak_factory_.GetWeakPtr(), std::move(request)));
  } else {
    StartUnmount(std::move(request));
  }
  return generation;
}

void TangentPresenterManager::StartMount(MountRequest request) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!IsCurrent(request.viewport_id, request.generation)) {
    RunCallback(
        std::move(request.callback),
        ResultFor(PresenterTransactionStatus::kCancelled, request.viewport_id,
                  request.space_id, request.generation));
    return;
  }
  Profile* profile = request.profile.get();
  if (!profile || ProfileKey(profile) != request.profile_key) {
    RunCallback(
        std::move(request.callback),
        ResultFor(PresenterTransactionStatus::kProfileDestroyed,
                  request.viewport_id, request.space_id, request.generation));
    return;
  }
  if (workspace_state_.AdvanceSelection(
          SelectionTokenFor(request),
          workspace::SelectionStage::kEnsuringHost) !=
      workspace::Status::kOk) {
    RunCallback(
        std::move(request.callback),
        ResultFor(PresenterTransactionStatus::kCancelled, request.viewport_id,
                  request.space_id, request.generation));
    return;
  }
  CheckWorkspaceInvariants();
  bool browsers_ready = false;
  {
    // Browser creation publishes lifecycle events synchronously. Defer a
    // reentrant request instead of recursively creating infrastructure.
    base::AutoReset<bool> transaction(&transaction_in_progress_, true);
    browsers_ready = GetOrCreateParkingBrowser(profile) &&
                     GetOrCreateSpaceBrowser(request.space_id, profile);
  }
  if (!IsCurrent(request.viewport_id, request.generation)) {
    RunCallback(
        std::move(request.callback),
        ResultFor(PresenterTransactionStatus::kCancelled, request.viewport_id,
                  request.space_id, request.generation));
    return;
  }
  if (!browsers_ready) {
    RunCallback(
        std::move(request.callback),
        ResultFor(PresenterTransactionStatus::kBrowserCreationFailed,
                  request.viewport_id, request.space_id, request.generation));
    return;
  }
  const PresenterEntry* space_entry = FindSpaceEntry(request.space_id, profile);
  CHECK(space_entry);
  if (space_entry->adopted_legacy_tabs) {
    OnSpaceTabsResolved(std::move(request), true, {});
    return;
  }
  if (!resolver_) {
    LOG(ERROR) << "Presenter mount has no ordered-space resolver for viewport "
               << request.viewport_id << " space " << request.space_id;
    RunCallback(
        std::move(request.callback),
        ResultFor(PresenterTransactionStatus::kResolutionFailed,
                  request.viewport_id, request.space_id, request.generation));
    return;
  }

  // Snapshot every argument before moving `request` into the completion.
  // Function-argument evaluation order must never decide transaction
  // identity: the previous single expression could move `request` first and
  // then read its emptied `space_id`, making every click/swipe resolve "" and
  // roll back despite the enclosing transaction retaining the correct id.
  base::WeakPtr<Profile> resolver_profile = request.profile;
  const std::string resolver_space_id = request.space_id;
  ResolveResultCallback completion =
      base::BindOnce(&TangentPresenterManager::OnSpaceTabsResolved,
                     weak_factory_.GetWeakPtr(), std::move(request));
  resolver_.Run(std::move(resolver_profile), resolver_space_id,
                std::move(completion));
}

void TangentPresenterManager::OnSpaceTabsResolved(
    MountRequest request,
    bool success,
    std::vector<PresenterSpaceTab> resolved_tabs) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!IsCurrent(request.viewport_id, request.generation)) {
    RunCallback(
        std::move(request.callback),
        ResultFor(PresenterTransactionStatus::kCancelled, request.viewport_id,
                  request.space_id, request.generation));
    return;
  }
  if (!success) {
    LOG(ERROR) << "Presenter ordered-space resolution failed for viewport "
               << request.viewport_id << " space " << request.space_id;
    RunCallback(
        std::move(request.callback),
        ResultFor(PresenterTransactionStatus::kResolutionFailed,
                  request.viewport_id, request.space_id, request.generation));
    return;
  }
  if (transaction_in_progress_) {
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(&TangentPresenterManager::OnSpaceTabsResolved,
                       weak_factory_.GetWeakPtr(), std::move(request), true,
                       std::move(resolved_tabs)));
    return;
  }

  PresenterTransactionResult result;
  {
    base::AutoReset<bool> transaction(&transaction_in_progress_, true);
    result = CommitMount(request, std::move(resolved_tabs));
  }
  RunCallback(std::move(request.callback), std::move(result));
}

void TangentPresenterManager::StartUnmount(UnmountRequest request) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (transaction_in_progress_) {
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(&TangentPresenterManager::StartUnmount,
                       weak_factory_.GetWeakPtr(), std::move(request)));
    return;
  }

  PresenterTransactionResult result;
  {
    base::AutoReset<bool> transaction(&transaction_in_progress_, true);
    result = CommitUnmount(request);
  }
  RunCallback(std::move(request.callback), std::move(result));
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

Browser* TangentPresenterManager::GetOrCreateParkingBrowser(Profile* profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  // CommitMount/CommitUnmount may call this while iterating presenters_. Do
  // not erase registry entries from inside that transaction; public request
  // entry points already prune before taking references/iterators.
  if (!transaction_in_progress_) {
    PruneStaleEntries();
  }
  if (!profile) {
    return nullptr;
  }
  const std::string key = ProfileKey(profile);
  auto existing = parking_browsers_.find(key);
  if (existing != parking_browsers_.end() &&
      existing->second.profile.get() == profile) {
    if (Browser* browser = ResolveBrowser(existing->second.browser)) {
      return browser;
    }
  }

  // Adopt a parking Browser created by the shipping profile-loader bridge
  // before creating another one. During the presenter rollout,
  // TransplantController still owns asynchronous profile loading and may have
  // materialized the profile's creation-time-tagged parking Browser first.
  // Role identity, rather than enumeration order or visibility, makes this
  // compatibility bridge deterministic and preserves the exactly-one-parking
  // invariant.
  for (BrowserWindowInterface* candidate : GetAllBrowserWindowInterfaces()) {
    if (!candidate || candidate->IsDeleteScheduled() ||
        candidate->GetProfile() != profile ||
        GetInternalBrowserRole(candidate->GetSessionID().id()) !=
            InternalBrowserRole::kParking) {
      continue;
    }
    Browser* browser = ResolveBrowser(candidate->GetWeakPtr());
    if (!browser) {
      continue;
    }
    parking_browsers_[key] =
        BrowserEntry{profile->GetWeakPtr(), browser->GetWeakPtr()};
    return browser;
  }

  Browser* browser = browser_factory_.Run(
      profile, InternalBrowserRole::kParking, std::string(), std::string());
  if (!browser || browser->profile() != profile ||
      GetInternalBrowserRole(browser->session_id().id()) !=
          InternalBrowserRole::kParking) {
    return nullptr;
  }
  parking_browsers_[key] =
      BrowserEntry{profile->GetWeakPtr(), browser->GetWeakPtr()};
  if (browser_created_callback_) {
    browser_created_callback_.Run(browser, InternalBrowserRole::kParking,
                                  std::string(), std::string());
  }
  return browser;
}

Browser* TangentPresenterManager::GetOrCreateSpaceBrowser(
    const std::string& space_id,
    Profile* profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (space_id.empty() || !profile || !GetOrCreateParkingBrowser(profile)) {
    return nullptr;
  }
  auto existing = presenters_.find(space_id);
  if (existing != presenters_.end() &&
      existing->second.profile.get() == profile) {
    if (Browser* browser = ResolveBrowser(existing->second.browser)) {
      return browser;
    }
  }

  Browser* browser = browser_factory_.Run(profile, InternalBrowserRole::kSpace,
                                          std::string(), space_id);
  if (!browser || browser->profile() != profile ||
      GetInternalBrowserRole(browser->session_id().id()) !=
          InternalBrowserRole::kSpace) {
    return nullptr;
  }
  PresenterEntry entry;
  entry.profile = profile->GetWeakPtr();
  entry.browser = browser->GetWeakPtr();
  entry.space_id = space_id;
  entry.host_handle = NextHostHandle();
  const workspace::SpaceId typed_space(space_id);
  const workspace::ProfileKey profile_key = WorkspaceProfileKey(profile);
  const workspace::SpaceRecord* state_space =
      workspace_state_.FindSpace(typed_space);
  if (!state_space) {
    if (workspace_state_.AddSpace(typed_space, profile_key) !=
        workspace::Status::kOk) {
      return nullptr;
    }
  } else if (state_space->profile_key != profile_key) {
    return nullptr;
  }
  if (workspace_state_.BindHost(typed_space, profile_key,
                                entry.host_handle) !=
      workspace::Status::kOk) {
    return nullptr;
  }
  presenters_.insert_or_assign(space_id, std::move(entry));
  CheckWorkspaceInvariants();
  if (browser_created_callback_) {
    browser_created_callback_.Run(browser, InternalBrowserRole::kSpace,
                                  std::string(), space_id);
  }
  return browser;
}

bool TangentPresenterManager::ParkViewportTabs(Browser* viewport_browser) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  PruneStaleEntries();
  if (!viewport_browser ||
      GetInternalBrowserRole(viewport_browser->session_id().id()) !=
          InternalBrowserRole::kNone) {
    return false;
  }
  Browser* parking = GetOrCreateParkingBrowser(viewport_browser->profile());
  return parking && MoveAllTabs(viewport_browser, parking);
}

const TangentPresenterManager::PresenterEntry*
TangentPresenterManager::FindSpaceEntry(const std::string& space_id,
                                        Profile* profile) const {
  if (!profile || space_id.empty()) {
    return nullptr;
  }
  auto it = presenters_.find(space_id);
  return it == presenters_.end() || it->second.profile.get() != profile
             ? nullptr
             : &it->second;
}

bool TangentPresenterManager::MoveTabsAtIndices(Browser* source,
                                                Browser* target,
                                                std::vector<int> indices) {
  CHECK(source);
  CHECK(target);
  if (source == target || indices.empty()) {
    return true;
  }
  TabStripModel* source_model = source->tab_strip_model();
  TabStripModel* target_model = target->tab_strip_model();
  base::ScopedClosureRunner observation_pause(
      tab_move_observation_pauser_
          ? tab_move_observation_pauser_.Run(source->profile())
          : base::OnceClosure());
  std::ranges::sort(indices);
  indices.erase(std::unique(indices.begin(), indices.end()), indices.end());
  if (indices.empty() || indices.front() < 0 ||
      indices.back() >= source_model->count()) {
    return false;
  }

  // TabModel::OnRemovedFromModel clears opener state. Preserve opener edges
  // whose endpoints both move in this transaction and restore them after all
  // owning models/collections have been inserted.
  std::set<tabs::TabInterface*> moved_tabs;
  for (int index : indices) {
    moved_tabs.insert(source_model->GetTabAtIndex(index));
  }
  tabs::TabInterface* active_tab = source_model->GetActiveTab();
  const bool moving_active_tab = moved_tabs.contains(active_tab);
  std::vector<std::pair<tabs::TabInterface*, tabs::TabInterface*>> openers;
  for (int index : indices) {
    tabs::TabInterface* tab = source_model->GetTabAtIndex(index);
    tabs::TabInterface* opener = source_model->GetOpenerOfTabAt(index);
    if (opener && moved_tabs.contains(opener)) {
      openers.emplace_back(tab, opener);
    }
  }

  if (!InsertDetachedTabs(
          target_model,
          source_model->DetachTabsAndCollectionsForInsertion(indices))) {
    return false;
  }
  for (const auto& [tab, opener] : openers) {
    const int index = target_model->GetIndexOfTab(tab);
    if (index == TabStripModel::kNoTab ||
        target_model->GetIndexOfTab(opener) == TabStripModel::kNoTab) {
      return false;
    }
    target_model->SetOpenerOfTabAt(index, opener);
  }
  if (moving_active_tab) {
    const int active_index = target_model->GetIndexOfTab(active_tab);
    if (active_index == TabStripModel::kNoTab) {
      return false;
    }
    target_model->ActivateTabAt(active_index);
  }
  return true;
}

bool TangentPresenterManager::MoveAllTabs(Browser* source, Browser* target) {
  if (!source || !target || source == target) {
    return source && target;
  }
  std::vector<int> indices(source->tab_strip_model()->count());
  std::iota(indices.begin(), indices.end(), 0);
  return MoveTabsAtIndices(source, target, std::move(indices));
}

void TangentPresenterManager::PruneStaleEntries() {
  std::erase_if(parking_browsers_, [this](const auto& entry) {
    return !entry.second.profile || !ResolveBrowser(entry.second.browser);
  });
  std::erase_if(presenters_, [this](const auto& entry) {
    if (entry.second.profile && ResolveBrowser(entry.second.browser)) {
      return false;
    }
    workspace_state_.UnbindHost(workspace::SpaceId(entry.first),
                                entry.second.host_handle);
    return true;
  });
  CheckWorkspaceInvariants();
}

PresenterTransactionResult TangentPresenterManager::CommitMount(
    const MountRequest& request,
    std::vector<PresenterSpaceTab> resolved_tabs) {
  if (!IsCurrent(request.viewport_id, request.generation)) {
    return ResultFor(PresenterTransactionStatus::kCancelled,
                     request.viewport_id, request.space_id, request.generation);
  }
  Profile* profile = request.profile.get();
  if (!profile || ProfileKey(profile) != request.profile_key) {
    return ResultFor(PresenterTransactionStatus::kProfileDestroyed,
                     request.viewport_id, request.space_id, request.generation);
  }
  Browser* target = GetOrCreateSpaceBrowser(request.space_id, profile);
  Browser* parking = GetOrCreateParkingBrowser(profile);
  auto presenter_it = presenters_.find(request.space_id);
  if (!target || !parking || presenter_it == presenters_.end()) {
    return ResultFor(PresenterTransactionStatus::kBrowserCreationFailed,
                     request.viewport_id, request.space_id, request.generation);
  }
  PresenterEntry& target_entry = presenter_it->second;
  TabStripModel* target_model = target->tab_strip_model();

  // One-time migration only: adopt the legacy logical partition into the
  // permanent space host. Once this bit is set, the host TabStripModel is the
  // authority and normal mounts never invoke the resolver or move tabs.
  std::vector<content::WebContents*> ordered_contents;
  content::WebContents* selected_contents = nullptr;
  if (!target_entry.adopted_legacy_tabs) {
    ordered_contents.reserve(resolved_tabs.size());
    std::set<content::WebContents*> desired_contents;
    std::map<Browser*, std::set<content::WebContents*>> desired_by_owner;
    bool saw_non_pinned = false;
    for (const PresenterSpaceTab& tab : resolved_tabs) {
      Browser* owner = ResolveBrowser(tab.owner);
      content::WebContents* contents = tab.contents.get();
      if (!owner || !contents || owner->profile() != profile ||
          Profile::FromBrowserContext(contents->GetBrowserContext()) !=
              profile ||
          !desired_contents.insert(contents).second) {
        return ResultFor(PresenterTransactionStatus::kInvariantViolation,
                         request.viewport_id, request.space_id,
                         request.generation);
      }
      TabStripModel* owner_model = owner->tab_strip_model();
      const int index = owner_model->GetIndexOfWebContents(contents);
      if (index == TabStripModel::kNoTab) {
        return ResultFor(PresenterTransactionStatus::kInvariantViolation,
                         request.viewport_id, request.space_id,
                         request.generation);
      }
      const bool pinned = owner_model->IsTabPinned(index);
      if (pinned && saw_non_pinned) {
        return ResultFor(PresenterTransactionStatus::kInvariantViolation,
                         request.viewport_id, request.space_id,
                         request.generation);
      }
      saw_non_pinned |= !pinned;
      if (tab.selected) {
        if (selected_contents) {
          return ResultFor(PresenterTransactionStatus::kInvariantViolation,
                           request.viewport_id, request.space_id,
                           request.generation);
        }
        selected_contents = contents;
      }
      ordered_contents.push_back(contents);
      desired_by_owner[owner].insert(contents);
    }
    if (!selected_contents && !ordered_contents.empty()) {
      selected_contents = ordered_contents.front();
    }

    // A split or group is an ownership unit. Refuse a legacy partition that
    // cuts through one so Chromium's complete collection remains intact.
    for (const auto& [owner, selected] : desired_by_owner) {
      TabStripModel* model = owner->tab_strip_model();
      for (content::WebContents* contents : selected) {
        const int index = model->GetIndexOfWebContents(contents);
        tabs::TabInterface* tab = model->GetTabAtIndex(index);
        for (int candidate_index = 0; candidate_index < model->count();
             ++candidate_index) {
          tabs::TabInterface* candidate = model->GetTabAtIndex(candidate_index);
          const bool same_group = tab->GetGroup().has_value() &&
                                  candidate->GetGroup() == tab->GetGroup();
          const bool same_split = tab->GetSplit().has_value() &&
                                  candidate->GetSplit() == tab->GetSplit();
          if ((same_group || same_split) &&
              !selected.contains(candidate->GetContents())) {
            return ResultFor(PresenterTransactionStatus::kInvariantViolation,
                             request.viewport_id, request.space_id,
                             request.generation);
          }
        }
      }
    }

    // A newly-created permanent host must not already contain unrelated
    // contents. If a future creation path inserts infrastructure, that path
    // must identify and remove it explicitly before adoption.
    for (int index = 0; index < target_model->count(); ++index) {
      if (!desired_contents.contains(target_model->GetWebContentsAt(index))) {
        return ResultFor(PresenterTransactionStatus::kInvariantViolation,
                         request.viewport_id, request.space_id,
                         request.generation);
      }
    }

    std::map<Browser*, std::vector<int>> indices_by_source;
    for (const PresenterSpaceTab& tab : resolved_tabs) {
      Browser* owner = ResolveBrowser(tab.owner);
      content::WebContents* contents = tab.contents.get();
      if (!owner || !contents) {
        MoveAllTabs(target, parking);
        return ResultFor(PresenterTransactionStatus::kInvariantViolation,
                         request.viewport_id, request.space_id,
                         request.generation);
      }
      if (owner == target) {
        continue;
      }
      const int index =
          owner->tab_strip_model()->GetIndexOfWebContents(contents);
      if (index == TabStripModel::kNoTab) {
        MoveAllTabs(target, parking);
        return ResultFor(PresenterTransactionStatus::kInvariantViolation,
                         request.viewport_id, request.space_id,
                         request.generation);
      }
      indices_by_source[owner].push_back(index);
    }
    for (auto& [source, indices] : indices_by_source) {
      if (!MoveTabsAtIndices(source, target, std::move(indices))) {
        MoveAllTabs(target, parking);
        return ResultFor(PresenterTransactionStatus::kInvariantViolation,
                         request.viewport_id, request.space_id,
                         request.generation);
      }
    }

    for (size_t desired_index = 0; desired_index < ordered_contents.size();
         ++desired_index) {
      const int current_index =
          target_model->GetIndexOfWebContents(ordered_contents[desired_index]);
      if (current_index == TabStripModel::kNoTab ||
          target_model->MoveWebContentsAt(
              current_index, static_cast<int>(desired_index),
              /*select_after_move=*/false) != static_cast<int>(desired_index)) {
        MoveAllTabs(target, parking);
        return ResultFor(PresenterTransactionStatus::kInvariantViolation,
                         request.viewport_id, request.space_id,
                         request.generation);
      }
    }
    if (target_model->count() != static_cast<int>(ordered_contents.size())) {
      MoveAllTabs(target, parking);
      return ResultFor(PresenterTransactionStatus::kInvariantViolation,
                       request.viewport_id, request.space_id,
                       request.generation);
    }
    for (size_t index = 0; index < ordered_contents.size(); ++index) {
      if (target_model->GetWebContentsAt(static_cast<int>(index)) !=
          ordered_contents[index]) {
        MoveAllTabs(target, parking);
        return ResultFor(PresenterTransactionStatus::kInvariantViolation,
                         request.viewport_id, request.space_id,
                         request.generation);
      }
    }
    target_entry.adopted_legacy_tabs = true;
  } else {
    selected_contents = target_model->GetActiveWebContents();
    if (!selected_contents && !target_model->empty()) {
      selected_contents = target_model->GetWebContentsAt(0);
    }
  }

  if (!IsCurrent(request.viewport_id, request.generation)) {
    return ResultFor(PresenterTransactionStatus::kCancelled,
                     request.viewport_id, request.space_id, request.generation);
  }

  if (selected_contents) {
    const int selected_index =
        target_model->GetIndexOfWebContents(selected_contents);
    if (selected_index != TabStripModel::kNoTab) {
      target_model->ActivateTabAt(selected_index);
    }
  }

  const workspace::SelectionToken token = SelectionTokenFor(request);
  if (workspace_state_.AdvanceSelection(
          token, workspace::SelectionStage::kReadyToAttach) !=
          workspace::Status::kOk ||
      workspace_state_.CommitSelection(token) != workspace::Status::kOk) {
    return ResultFor(PresenterTransactionStatus::kCancelled,
                     request.viewport_id, request.space_id,
                     request.generation);
  }
  CheckWorkspaceInvariants();

  PresenterTransactionResult result =
      ResultFor(PresenterTransactionStatus::kMounted, request.viewport_id,
                request.space_id, request.generation);
  result.presenter = target->GetWeakPtr();
  if (selected_contents) {
    result.selected_contents = selected_contents->GetWeakPtr();
  }
  return result;
}

PresenterTransactionResult TangentPresenterManager::CommitUnmount(
    const UnmountRequest& request) {
  const workspace::ViewportId viewport_id(request.viewport_id);
  if (const workspace::ViewportRecord* viewport =
          workspace_state_.FindViewport(viewport_id);
      viewport && viewport->pending) {
    workspace_state_.FailSelection(viewport->pending->token);
  }
  const workspace::Status status = workspace_state_.UnregisterViewport(
      viewport_id);
  if (status != workspace::Status::kOk &&
      status != workspace::Status::kNotFound) {
    return ResultFor(PresenterTransactionStatus::kInvariantViolation,
                     request.viewport_id, std::string(), request.generation);
  }
  CheckWorkspaceInvariants();
  return ResultFor(PresenterTransactionStatus::kUnmounted, request.viewport_id,
                   std::string(), request.generation);
}

PresenterTransactionResult TangentPresenterManager::ResultFor(
    PresenterTransactionStatus status,
    const std::string& viewport_id,
    const std::string& space_id,
    uint64_t generation) const {
  PresenterTransactionResult result;
  result.status = status;
  result.generation = generation;
  result.viewport_id = viewport_id;
  result.space_id = space_id;
  return result;
}

void TangentPresenterManager::RunCallback(TransactionCallback callback,
                                          PresenterTransactionResult result) {
  if (result.status != PresenterTransactionStatus::kMounted &&
      result.generation != 0 && !result.viewport_id.empty() &&
      !result.space_id.empty()) {
    workspace_state_.FailSelection(workspace::SelectionToken{
        workspace::ViewportId(result.viewport_id),
        workspace::SpaceId(result.space_id), result.generation});
    CheckWorkspaceInvariants();
  }
  if (callback) {
    std::move(callback).Run(std::move(result));
  }
}

Browser* TangentPresenterManager::GetParkingBrowserForTesting(
    Profile* profile) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!profile) {
    return nullptr;
  }
  auto it = parking_browsers_.find(ProfileKey(profile));
  return it == parking_browsers_.end() ? nullptr
                                       : ResolveBrowser(it->second.browser);
}

Browser* TangentPresenterManager::GetSpaceBrowser(
    const std::string& space_id,
    Profile* profile) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const PresenterEntry* entry = FindSpaceEntry(space_id, profile);
  return entry ? ResolveBrowser(entry->browser) : nullptr;
}

std::string TangentPresenterManager::MountedSpaceForTesting(
    const std::string& viewport_id,
    Profile* profile) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!profile) {
    return std::string();
  }
  const workspace::SpaceRecord* space = workspace_state_.CommittedSpace(
      workspace::ViewportId(viewport_id));
  if (!space || space->profile_key != WorkspaceProfileKey(profile)) {
    return std::string();
  }
  return space->id.value();
}

uint64_t TangentPresenterManager::GenerationForTesting(
    const std::string& viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const workspace::ViewportRecord* viewport = workspace_state_.FindViewport(
      workspace::ViewportId(viewport_id));
  return viewport && viewport->pending
             ? viewport->pending->token.generation
             : 0;
}

Browser* TangentPresenterManager::GetCommittedSpaceBrowser(
    const std::string& viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const workspace::SpaceRecord* space = workspace_state_.CommittedSpace(
      workspace::ViewportId(viewport_id));
  if (!space) {
    return nullptr;
  }
  auto it = presenters_.find(space->id.value());
  if (it == presenters_.end() || !space->host ||
      it->second.host_handle != *space->host) {
    return nullptr;
  }
  return ResolveBrowser(it->second.browser);
}

std::string TangentPresenterManager::GetCommittedSpaceId(
    const std::string& viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const workspace::SpaceRecord* space = workspace_state_.CommittedSpace(
      workspace::ViewportId(viewport_id));
  return space ? space->id.value() : std::string();
}

bool TangentPresenterManager::IsCommittedPresentation(
    const std::string& viewport_id,
    const std::string& space_id,
    Browser* space_browser) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return !viewport_id.empty() && !space_id.empty() && space_browser &&
         GetCommittedSpaceId(viewport_id) == space_id &&
         GetCommittedSpaceBrowser(viewport_id) == space_browser;
}

}  // namespace tangent
