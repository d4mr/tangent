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
#include <tuple>
#include <utility>
#include <variant>
#include <vector>

#include "base/auto_reset.h"
#include "base/check.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/location.h"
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

bool TangentPresenterManager::PresenterKey::operator<(
    const PresenterKey& other) const {
  return std::tie(viewport_id, profile_key) <
         std::tie(other.viewport_id, other.profile_key);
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
    const std::string& viewport_id) {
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
  return Browser::Create(params);
}

// static
std::string TangentPresenterManager::ProfileKey(Profile* profile) {
  CHECK(profile);
  return profile->GetPath().AsUTF8Unsafe();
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

uint64_t TangentPresenterManager::NextGeneration(
    const std::string& viewport_id) {
  uint64_t& generation = viewport_generations_[viewport_id];
  CHECK_NE(generation, std::numeric_limits<uint64_t>::max());
  return ++generation;
}

bool TangentPresenterManager::IsCurrent(const std::string& viewport_id,
                                        uint64_t generation) const {
  auto it = viewport_generations_.find(viewport_id);
  return it != viewport_generations_.end() && it->second == generation;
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

  MountRequest request{viewport_id,
                       space_id,
                       ProfileKey(profile),
                       profile->GetWeakPtr(),
                       NextGeneration(viewport_id),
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

  UnmountRequest request{viewport_id, NextGeneration(viewport_id),
                         std::move(callback)};
  const uint64_t generation = request.generation;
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
  bool browsers_ready = false;
  {
    // Browser creation publishes lifecycle events synchronously. Defer a
    // reentrant request instead of recursively creating infrastructure.
    base::AutoReset<bool> transaction(&transaction_in_progress_, true);
    browsers_ready = GetOrCreateParkingBrowser(profile) &&
                     GetOrCreatePresenterBrowser(request.viewport_id, profile);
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
  if (!resolver_) {
    RunCallback(
        std::move(request.callback),
        ResultFor(PresenterTransactionStatus::kResolutionFailed,
                  request.viewport_id, request.space_id, request.generation));
    return;
  }

  resolver_.Run(request.profile, request.space_id,
                base::BindOnce(&TangentPresenterManager::OnSpaceTabsResolved,
                               weak_factory_.GetWeakPtr(), std::move(request)));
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
  if (!IsCurrent(request.viewport_id, request.generation)) {
    RunCallback(
        std::move(request.callback),
        ResultFor(PresenterTransactionStatus::kCancelled, request.viewport_id,
                  std::string(), request.generation));
    return;
  }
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
      profile, InternalBrowserRole::kParking, std::string());
  if (!browser || browser->profile() != profile ||
      GetInternalBrowserRole(browser->session_id().id()) !=
          InternalBrowserRole::kParking) {
    return nullptr;
  }
  parking_browsers_[key] =
      BrowserEntry{profile->GetWeakPtr(), browser->GetWeakPtr()};
  if (browser_created_callback_) {
    browser_created_callback_.Run(browser, InternalBrowserRole::kParking,
                                  std::string());
  }
  return browser;
}

Browser* TangentPresenterManager::GetOrCreatePresenterBrowser(
    const std::string& viewport_id,
    Profile* profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (viewport_id.empty() || !profile || !GetOrCreateParkingBrowser(profile)) {
    return nullptr;
  }
  PresenterKey key{viewport_id, ProfileKey(profile)};
  auto existing = presenters_.find(key);
  if (existing != presenters_.end() &&
      existing->second.profile.get() == profile) {
    if (Browser* browser = ResolveBrowser(existing->second.browser)) {
      return browser;
    }
  }

  Browser* browser = browser_factory_.Run(
      profile, InternalBrowserRole::kPresenter, viewport_id);
  if (!browser || browser->profile() != profile ||
      GetInternalBrowserRole(browser->session_id().id()) !=
          InternalBrowserRole::kPresenter) {
    return nullptr;
  }
  PresenterEntry entry;
  entry.profile = profile->GetWeakPtr();
  entry.browser = browser->GetWeakPtr();
  entry.key = key;
  presenters_.insert_or_assign(key, std::move(entry));
  if (browser_created_callback_) {
    browser_created_callback_.Run(browser, InternalBrowserRole::kPresenter,
                                  viewport_id);
  }
  return browser;
}

const TangentPresenterManager::PresenterEntry*
TangentPresenterManager::FindPresenterEntry(const std::string& viewport_id,
                                            Profile* profile) const {
  if (!profile) {
    return nullptr;
  }
  auto it = presenters_.find(PresenterKey{viewport_id, ProfileKey(profile)});
  return it == presenters_.end() ? nullptr : &it->second;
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

bool TangentPresenterManager::UnmountPresenter(PresenterEntry& presenter) {
  Browser* source = ResolveBrowser(presenter.browser);
  Profile* profile = presenter.profile.get();
  if (!source || !profile) {
    presenter.mounted_space_id.clear();
    return true;
  }
  Browser* parking = GetOrCreateParkingBrowser(profile);
  if (!parking || !MoveAllTabs(source, parking)) {
    return false;
  }
  presenter.mounted_space_id.clear();
  SetInternalBrowserMountedSpace(source->session_id().id(), std::string());
  return true;
}

void TangentPresenterManager::ClearEmptyPresenterMetadata() {
  for (auto& [key, presenter] : presenters_) {
    Browser* browser = ResolveBrowser(presenter.browser);
    if (browser && browser->tab_strip_model()->empty()) {
      presenter.mounted_space_id.clear();
      SetInternalBrowserMountedSpace(browser->session_id().id(), std::string());
    }
  }
}

void TangentPresenterManager::PruneStaleEntries() {
  std::erase_if(parking_browsers_, [this](const auto& entry) {
    return !entry.second.profile || !ResolveBrowser(entry.second.browser);
  });
  std::erase_if(presenters_, [this](const auto& entry) {
    return !entry.second.profile || !ResolveBrowser(entry.second.browser);
  });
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
  Browser* target = GetOrCreatePresenterBrowser(request.viewport_id, profile);
  Browser* parking = GetOrCreateParkingBrowser(profile);
  auto presenter_it =
      presenters_.find(PresenterKey{request.viewport_id, request.profile_key});
  if (!target || !parking || presenter_it == presenters_.end()) {
    return ResultFor(PresenterTransactionStatus::kBrowserCreationFailed,
                     request.viewport_id, request.space_id, request.generation);
  }
  PresenterEntry& target_entry = presenter_it->second;
  TabStripModel* target_model = target->tab_strip_model();

  std::vector<content::WebContents*> ordered_contents;
  ordered_contents.reserve(resolved_tabs.size());
  std::set<content::WebContents*> desired_contents;
  std::map<Browser*, std::set<content::WebContents*>> desired_by_owner;
  content::WebContents* selected_contents = nullptr;
  bool saw_non_pinned = false;
  for (const PresenterSpaceTab& tab : resolved_tabs) {
    Browser* owner = ResolveBrowser(tab.owner);
    content::WebContents* contents = tab.contents.get();
    if (!owner || !contents || owner->profile() != profile ||
        Profile::FromBrowserContext(contents->GetBrowserContext()) != profile ||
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

  // A split or group is an ownership unit. Refuse a resolver result that cuts
  // through one; DetachTabsAndCollectionsForInsertion can then preserve the
  // complete collection and all of its TabModel feature state.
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

  if (!target_entry.mounted_space_id.empty() &&
      target_entry.mounted_space_id != request.space_id) {
    if (desired_by_owner.contains(target) || !UnmountPresenter(target_entry)) {
      return ResultFor(PresenterTransactionStatus::kInvariantViolation,
                       request.viewport_id, request.space_id,
                       request.generation);
    }
  } else {
    std::vector<int> extra_indices;
    for (int index = 0; index < target_model->count(); ++index) {
      if (!desired_contents.contains(target_model->GetWebContentsAt(index))) {
        extra_indices.push_back(index);
      }
    }
    if (!MoveTabsAtIndices(target, parking, std::move(extra_indices))) {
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
    const int index = owner->tab_strip_model()->GetIndexOfWebContents(contents);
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
                     request.viewport_id, request.space_id, request.generation);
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

  // One physical viewport presents one profile at a time. Retain the other
  // per-profile presenters for reuse, but park every tab they own.
  for (auto& [key, presenter] : presenters_) {
    if (key.viewport_id == request.viewport_id && &presenter != &target_entry &&
        !UnmountPresenter(presenter)) {
      MoveAllTabs(target, parking);
      return ResultFor(PresenterTransactionStatus::kInvariantViolation,
                       request.viewport_id, request.space_id,
                       request.generation);
    }
  }
  ClearEmptyPresenterMetadata();

  if (!IsCurrent(request.viewport_id, request.generation)) {
    MoveAllTabs(target, parking);
    ClearEmptyPresenterMetadata();
    return ResultFor(PresenterTransactionStatus::kCancelled,
                     request.viewport_id, request.space_id, request.generation);
  }

  target_entry.mounted_space_id = request.space_id;
  SetInternalBrowserMountedSpace(target->session_id().id(), request.space_id);
  if (selected_contents) {
    const int selected_index =
        target_model->GetIndexOfWebContents(selected_contents);
    if (selected_index != TabStripModel::kNoTab) {
      target_model->ActivateTabAt(selected_index);
    }
  }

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
  if (!IsCurrent(request.viewport_id, request.generation)) {
    return ResultFor(PresenterTransactionStatus::kCancelled,
                     request.viewport_id, std::string(), request.generation);
  }
  for (auto& [key, presenter] : presenters_) {
    if (key.viewport_id == request.viewport_id &&
        !UnmountPresenter(presenter)) {
      return ResultFor(PresenterTransactionStatus::kInvariantViolation,
                       request.viewport_id, std::string(), request.generation);
    }
  }
  if (!IsCurrent(request.viewport_id, request.generation)) {
    return ResultFor(PresenterTransactionStatus::kCancelled,
                     request.viewport_id, std::string(), request.generation);
  }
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

Browser* TangentPresenterManager::GetPresenterBrowserForTesting(
    const std::string& viewport_id,
    Profile* profile) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const PresenterEntry* entry = FindPresenterEntry(viewport_id, profile);
  return entry ? ResolveBrowser(entry->browser) : nullptr;
}

std::string TangentPresenterManager::MountedSpaceForTesting(
    const std::string& viewport_id,
    Profile* profile) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const PresenterEntry* entry = FindPresenterEntry(viewport_id, profile);
  return entry ? entry->mounted_space_id : std::string();
}

uint64_t TangentPresenterManager::GenerationForTesting(
    const std::string& viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto it = viewport_generations_.find(viewport_id);
  return it == viewport_generations_.end() ? 0 : it->second;
}

}  // namespace tangent
