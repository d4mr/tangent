// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/workspace_coordinator.h"

#include <algorithm>
#include <map>
#include <optional>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "base/check.h"
#include "base/functional/bind.h"
#include "base/memory/raw_ptr.h"
#include "tangent/browser/workspace/profile_restore_gate.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::workspace {
namespace {

SpaceId Space(int value) {
  return SpaceId("space-" + std::to_string(value));
}

ProfileKey Profile(int value) {
  return ProfileKey("ca000000-0000-4000-8000-00000000000" + std::to_string(value));
}

ViewportId Viewport(int value) {
  return ViewportId("viewport-" + std::to_string(value));
}

TabId Tab(int value) {
  return TabId("tab-" + std::to_string(value));
}

TabTarget Target(int tab, int profile = 1) {
  return TabTarget{Profile(profile), Tab(tab)};
}

SavedTarget Saved(int space,
                  std::string saved_id = "saved-1",
                  int profile = 1) {
  return SavedTarget{Profile(profile), Space(space), SavedId(std::move(saved_id))};
}

class TerminalTracker {
 public:
  int Issue() {
    completions_.push_back(0);
    return static_cast<int>(completions_.size() - 1);
  }

  void Complete(int id) {
    ASSERT_GE(id, 0);
    ASSERT_LT(static_cast<size_t>(id), completions_.size());
    ++completions_[id];
  }

  void ExpectExactlyOnce() const {
    ASSERT_FALSE(completions_.empty());
    for (size_t index = 0; index < completions_.size(); ++index) {
      EXPECT_EQ(completions_[index], 1) << "callback " << index;
    }
  }

 private:
  std::vector<int> completions_;
};

class ControlledProfileLoader final : public ProfileLoader {
 public:
  bool Exists(const ProfileKey&) const override { return true; }

  struct Pending {
    ProfileKey profile_key;
    Callback callback;
  };

  void Load(const ProfileKey& profile_key, Callback callback) override {
    pending_.emplace(++last_id_,
                     Pending{profile_key, std::move(callback)});
  }

  void Release(int id) {
    auto it = pending_.find(id);
    ASSERT_NE(it, pending_.end()) << "profile completion " << id;
    Callback callback = std::move(it->second.callback);
    pending_.erase(it);
    std::move(callback).Run(true);
  }

  bool empty() const { return pending_.empty(); }

 private:
  int last_id_ = 0;
  std::map<int, Pending> pending_;
};

class ControlledPresentationBackend final : public PresentationBackend {
 public:
  bool Detach(const ViewportId& viewport_id) override {
    attached_.erase(viewport_id);
    return true;
  }

  PresentationReplaceResult Replace(
      const ViewportId& viewport_id,
      std::optional<HostHandle> old_host,
      std::optional<HostHandle> target_host,
      const ProfileKey& profile_key,
      std::optional<TabId> target_tab,
      bool require_target,
      const std::vector<TabId>& excluded_tabs) override {
    const auto excluded = [&excluded_tabs](const TabId& tab_id) {
      return std::ranges::contains(excluded_tabs, tab_id);
    };
    const auto resolve = [&](const TabId& tab_id)
        -> std::optional<DisplayedTab> {
      if (target_host &&
          std::ranges::contains(host_tabs[*target_host], tab_id) &&
          !excluded(tab_id)) {
        return DisplayedTab{tab_id, /*is_favorite=*/false};
      }
      if (std::ranges::contains(favorite_tabs[profile_key], tab_id) &&
          !excluded(tab_id)) {
        return DisplayedTab{tab_id, /*is_favorite=*/true};
      }
      return std::nullopt;
    };

    PresentationReplaceResult result;
    if (target_tab) {
      result.displayed_tab = resolve(*target_tab);
    }
    if (require_target && !result.displayed_tab) {
      return result;
    }
    if (!require_target && !result.displayed_tab && target_host) {
      for (const TabId& candidate : host_tabs[*target_host]) {
        result.displayed_tab = resolve(candidate);
        if (result.displayed_tab) {
          break;
        }
      }
    }
    result.success = true;
    attached_[viewport_id] = result.displayed_tab;
    return result;
  }

  PresentationReplaceResult CreateSplit(
      const ViewportId& viewport_id,
      HostHandle host,
      const ProfileKey& profile_key,
      const TabId& displayed_tab,
      const TabId& other_tab,
      std::optional<SplitSide> other_side,
      const std::vector<TabId>& excluded_tabs) override {
    return {};
  }

  bool SetSplitRatio(const ViewportId& viewport_id,
                     HostHandle host,
                     const ProfileKey& profile_key,
                     const DisplayedSplit& displayed_split,
                     double ratio) override {
    return false;
  }

  PresentationReplaceResult SwapSplit(
      const ViewportId& viewport_id,
      HostHandle host,
      const ProfileKey& profile_key,
      const DisplayedSplit& displayed_split,
      const std::vector<TabId>& excluded_tabs) override {
    return {};
  }

  PresentationReplaceResult OpenUrlInSplit(
      const ViewportId& viewport_id,
      HostHandle host,
      const ProfileKey& profile_key,
      const TabId& anchor_tab,
      const std::string& url,
      SplitSide side,
      bool opened_active,
      const std::vector<TabId>& excluded_tabs) override {
    return {};
  }

  bool SetSplitLayout(const ViewportId& viewport_id,
                      HostHandle host,
                      const ProfileKey& profile_key,
                      const DisplayedSplit& displayed_split,
                      SplitLayout layout) override {
    return false;
  }

  PresentationReplaceResult ReplaceSplitPane(
      const ViewportId& viewport_id,
      HostHandle host,
      const ProfileKey& profile_key,
      const DisplayedSplit& displayed_split,
      int pane,
      const TabId& replacement,
      int active_pane,
      const std::vector<TabId>& excluded_tabs) override {
    return {};
  }

  PresentationReplaceResult OpenUrlReplacingPane(
      const ViewportId& viewport_id,
      HostHandle host,
      const ProfileKey& profile_key,
      const DisplayedSplit& displayed_split,
      int pane,
      const std::string& url,
      const std::vector<TabId>& excluded_tabs) override {
    return {};
  }

  PresentationReplaceResult PresentSavedSplit(
      const ViewportId& viewport_id,
      HostHandle host,
      const ProfileKey& profile_key,
      const SavedSplitPresentation& saved,
      const std::vector<TabId>& excluded_tabs) override {
    return {};
  }

  bool UnwindSplitEffect(HostHandle host,
                         const ProfileKey& profile_key,
                         const DisplayedSplit& split,
                         const std::vector<TabId>& opened_tabs,
                         bool formed_split) override {
    return false;
  }

  bool UndoOpenUrlInSplit(const ViewportId& viewport_id,
                          HostHandle host,
                          const ProfileKey& profile_key,
                          const DisplayedSplit& created,
                          const TabId& anchor_tab,
                          const std::vector<TabId>& excluded_tabs) override {
    return false;
  }

  PresentationReplaceResult CloseSplit(
      const ViewportId& viewport_id,
      HostHandle host,
      const ProfileKey& profile_key,
      const DisplayedSplit& displayed_split,
      const std::vector<TabId>& excluded_tabs) override {
    return {};
  }

  void Focus(const ViewportId& viewport_id) override {}

  std::map<HostHandle, std::vector<TabId>> host_tabs;
  std::map<ProfileKey, std::vector<TabId>> favorite_tabs;

 private:
  std::map<ViewportId, std::optional<DisplayedTab>> attached_;
};

class ControlledHostBackend final : public SpaceHostBackend {
 public:
  struct PendingHost {
    SpaceId space_id;
    ProfileKey profile_key;
    Callback callback;
  };

  explicit ControlledHostBackend(ControlledPresentationBackend* presentation)
      : presentation_(presentation) {}

  void PrepareSpace(const SpaceId& space_id,
                    const ProfileKey& profile_key,
                    Callback callback) override {
    ProfileRestoreGate::RequestDisposition disposition = restore_gate_.Request(
        profile_key,
        base::BindOnce(&ControlledHostBackend::QueueHostCompletion,
                       base::Unretained(this), space_id, profile_key,
                       std::move(callback)));
    if (disposition == ProfileRestoreGate::RequestDisposition::kStartRestore) {
      pending_restores_.insert(profile_key);
    }
  }

  void OnProfileRestoreComplete(const ProfileKey& profile_key,
                                bool success) override {
    pending_restores_.erase(profile_key);
    std::vector<ProfileRestoreGate::Callback> waiters =
        restore_gate_.Complete(profile_key);
    for (auto& waiter : waiters) {
      std::move(waiter).Run(true);
    }
  }

  void OnProfileRestoreAbandoned(const ProfileKey& profile_key) override {
    pending_restores_.erase(profile_key);
    std::vector<ProfileRestoreGate::Callback> waiters =
        restore_gate_.Abandon(profile_key);
    for (auto& waiter : waiters) {
      std::move(waiter).Run(false);
    }
  }

  void RetireHost(HostHandle host) override {}
  // No interleaving schedule rebinds a profile; the carry mirrors the model.
  std::optional<RebindTabCarryReceipt> CarryTabsForRebind(
      HostHandle source_host,
      HostHandle target_host) override {
    RebindTabCarryReceipt receipt{source_host, target_host};
    receipt.source_tabs = presentation_->host_tabs[source_host];
    presentation_->host_tabs[target_host] = receipt.source_tabs;
    receipt.carried_tabs = presentation_->host_tabs[target_host];
    return receipt;
  }
  void ActivateTab(HostHandle host, const TabId& tab_id) override {}
  void ActivateFavorite(const ViewportId& viewport_id,
                        const TabId& tab_id) override {}

  void ReleaseRestore(const ProfileKey& profile_key) {
    OnProfileRestoreComplete(profile_key, true);
  }

  void ReleaseHost(const SpaceId& space_id) {
    auto it = std::ranges::find(pending_hosts_, space_id,
                                &PendingHost::space_id);
    ASSERT_NE(it, pending_hosts_.end())
        << "host completion for " << space_id.value();
    PendingHost pending = std::move(*it);
    pending_hosts_.erase(it);
    HostHandle handle = HandleFor(space_id);
    presentation_->host_tabs[handle] = tabs_by_space_[space_id];
    std::move(pending.callback)
        .Run(HostPreparationResult{
            true, PreparedHost{space_id, pending.profile_key, handle}});
  }

  void SetTabs(const SpaceId& space_id, std::vector<TabId> tabs) {
    tabs_by_space_[space_id] = std::move(tabs);
  }

  HostHandle HandleFor(const SpaceId& space_id) {
    auto it = handles_.find(space_id);
    if (it != handles_.end()) {
      return it->second;
    }
    HostHandle handle(++last_handle_);
    handles_.emplace(space_id, handle);
    return handle;
  }

  bool has_pending_restore() const { return !pending_restores_.empty(); }
  bool has_pending_hosts() const { return !pending_hosts_.empty(); }

 private:
  void QueueHostCompletion(SpaceId space_id,
                           ProfileKey profile_key,
                           Callback callback,
                           bool success) {
    if (!success) {
      std::move(callback).Run(HostPreparationResult{});
      return;
    }
    pending_hosts_.push_back(
        PendingHost{std::move(space_id), std::move(profile_key),
                    std::move(callback)});
  }

  raw_ptr<ControlledPresentationBackend> presentation_;
  ProfileRestoreGate restore_gate_;
  std::set<ProfileKey> pending_restores_;
  std::vector<PendingHost> pending_hosts_;
  std::map<SpaceId, std::vector<TabId>> tabs_by_space_;
  std::map<SpaceId, HostHandle> handles_;
  uint64_t last_handle_ = 0;
};

class ControlledFavoriteBackend final : public FavoriteBackend {
 public:
  ControlledFavoriteBackend(ControlledHostBackend* hosts,
                            ControlledPresentationBackend* presentation)
      : hosts_(hosts), presentation_(presentation) {}

  FavoriteRowResolution ResolveRowAndLiveInstance(
      const SpaceId& space_id,
      const ProfileKey& profile_key,
      const std::string& saved_id,
      const TabId& tab_id) override {
    if (saved_id != "saved-1" || tab_id != Tab(1)) {
      return {};
    }
    return {true, favorite_, true, favorite_};
  }

  FavoriteTargetPreparation PrepareTargetHost(
      const SpaceId& space_id,
      const ProfileKey& profile_key,
      bool favorite) override {
    return {true, std::nullopt};
  }

  bool BeginProjectionSuppression(const ProfileKey& profile_key) override {
    return true;
  }
  void EndProjectionSuppression(const ProfileKey& profile_key) override {}

  std::optional<FavoriteLiveMoveReceipt> MoveLiveInstance(
      const SpaceId& space_id,
      const ProfileKey& profile_key,
      const TabId& tab_id,
      bool favorite,
      bool activate_target,
      std::optional<HostHandle> prepared_space_host) override {
    HostHandle host = hosts_->HandleFor(space_id);
    auto& space_tabs = presentation_->host_tabs[host];
    auto& favorites = presentation_->favorite_tabs[profile_key];
    auto& source = favorite ? space_tabs : favorites;
    auto& target = favorite ? favorites : space_tabs;
    auto it = std::ranges::find(source, tab_id);
    if (it == source.end() || std::ranges::contains(target, tab_id)) {
      return std::nullopt;
    }
    FavoriteLiveMoveReceipt receipt{
        space_id, profile_key, tab_id, favorite, std::nullopt,
        HostTabMoveReceipt{
            profile_key, tab_id, -1, -1,
            static_cast<size_t>(std::distance(source.begin(), it)),
            target.size(), {}, {}}};
    source.erase(it);
    target.push_back(tab_id);
    favorite_ = favorite;
    return receipt;
  }

  bool UndoLiveInstanceMove(
      const FavoriteLiveMoveReceipt& receipt) override {
    HostHandle host = hosts_->HandleFor(receipt.space_id);
    auto& space_tabs = presentation_->host_tabs[host];
    auto& favorites = presentation_->favorite_tabs[receipt.profile_key];
    auto& source =
        receipt.moved_to_favorite ? favorites : space_tabs;
    auto& target =
        receipt.moved_to_favorite ? space_tabs : favorites;
    auto it = std::ranges::find(source, receipt.tab_id);
    if (it == source.end() || std::ranges::contains(target, receipt.tab_id)) {
      return false;
    }
    source.erase(it);
    target.insert(target.begin() +
                      std::min(receipt.host_move.source_index, target.size()),
                  receipt.tab_id);
    favorite_ = !receipt.moved_to_favorite;
    return true;
  }

  bool RecoverLiveInstanceToDurableState(
      const SpaceId& space_id,
      const ProfileKey& profile_key,
      const TabId& tab_id,
      bool durable_favorite,
      std::optional<HostHandle> prepared_space_host) override {
    favorite_ = durable_favorite;
    return true;
  }

  bool MoveBookmarkRow(const SpaceId& space_id,
                       const ProfileKey& profile_key,
                       const std::string& saved_id,
                       bool favorite,
                       std::optional<SavedRowPlacement> placement) override {
    favorite_ = favorite;
    return true;
  }

  bool RemoveBookmarkRow(const SpaceId& space_id,
                         const ProfileKey& profile_key,
                         const std::string& saved_id) override {
    return true;
  }

  void SyncSavedTabs(const ProfileKey& profile_key) override {}
  bool CanRemoveSpaceFolder(const SpaceId&, const ProfileKey&) override {
    return true;
  }
  bool RemoveSpaceFolder(const SpaceId&, const ProfileKey&) override {
    return true;
  }
  bool CanMoveSpaceFolder(const SpaceId&,
                          const ProfileKey&,
                          const ProfileKey&) override {
    return true;
  }
  std::optional<SpaceFolderCopyReceipt> CopySpaceFolderToProfile(
      const SpaceId& space_id,
      const ProfileKey& source_profile_key,
      const ProfileKey& target_profile_key) override {
    return SpaceFolderCopyReceipt{space_id, source_profile_key,
                                  target_profile_key};
  }
  void SaveSpaceFolderCopy(const SpaceId&, const std::optional<ProfileKey>&,
                           const ProfileKey&,
                           base::OnceCallback<void(bool, bool)> done) override {
    std::move(done).Run(true, true);
  }
  bool UndoSpaceFolderCopy(const SpaceFolderCopyReceipt&) override {
    return true;
  }

 private:
  raw_ptr<ControlledHostBackend> hosts_;
  raw_ptr<ControlledPresentationBackend> presentation_;
  bool favorite_ = false;
};

class NullProjectionSink final : public WorkspaceProjectionSink {
 public:
  void Publish(const WorkspaceSnapshot& snapshot) override {}
};

enum class Scenario {
  kSelectSelect,
  kSelectStartup,
  kSelectRestore,
  kSelectUnregister,
  kSelectTabRefresh,
  kSetFavoriteSelectTab,
};

enum class Action {
  kSelectOne,
  kSelectTwo,
  kStartupOne,
  kStartupTwo,
  kUnregister,
  kRestore,
  kProfileOne,
  kProfileTwo,
  kHostOne,
  kHostTwo,
  kSelectTab,
  kRefresh,
  kSetFavorite,
};

class InterleavingHarness {
 public:
  explicit InterleavingHarness(Scenario scenario)
      : hosts_(&presentation_),
        favorites_(&hosts_, &presentation_),
        coordinator_(profiles_, hosts_, favorites_, presentation_, peek_,
                     projections_) {
    coordinator_.AddSpaceForTesting(Space(1), Profile(1));
    coordinator_.AddSpaceForTesting(Space(2), Profile(1));
    coordinator_.RegisterViewport(Viewport(1));
    hosts_.SetTabs(Space(1), {Tab(1), Tab(2)});
    hosts_.SetTabs(Space(2), {Tab(3), Tab(4)});
    if (scenario == Scenario::kSelectTabRefresh ||
        scenario == Scenario::kSetFavoriteSelectTab) {
      IssueSelect(Space(1));
      profiles_.Release(1);
      hosts_.ReleaseRestore(Profile(1));
      hosts_.ReleaseHost(Space(1));
    }
  }

  void Run(Action action) {
    switch (action) {
      case Action::kSelectOne:
        IssueSelect(Space(1));
        return;
      case Action::kSelectTwo:
        IssueSelect(Space(2));
        return;
      case Action::kStartupOne:
        IssueStartup(Space(1));
        return;
      case Action::kStartupTwo:
        IssueStartup(Space(2));
        return;
      case Action::kUnregister:
        IssueUnregister();
        return;
      case Action::kRestore:
        hosts_.ReleaseRestore(Profile(1));
        return;
      case Action::kProfileOne:
        profiles_.Release(1);
        return;
      case Action::kProfileTwo:
        profiles_.Release(2);
        return;
      case Action::kHostOne:
        hosts_.ReleaseHost(Space(1));
        return;
      case Action::kHostTwo:
        hosts_.ReleaseHost(Space(2));
        return;
      case Action::kSelectTab:
        IssueSelectTab();
        return;
      case Action::kRefresh:
        IssueRefresh();
        return;
      case Action::kSetFavorite:
        IssueSetFavorite();
        return;
    }
  }

  void ExpectFinalInvariants() {
    std::string error;
    EXPECT_TRUE(coordinator_.state().CheckInvariants(&error)) << error;

    const WorkspaceSnapshot snapshot = coordinator_.state().Snapshot();
    std::map<SpaceId, const SpaceRecord*> spaces;
    for (const SpaceRecord& space : snapshot.spaces) {
      spaces.emplace(space.id, &space);
    }
    for (const ViewportRecord& viewport : snapshot.viewports) {
      EXPECT_FALSE(viewport.pending.has_value());
      if (!viewport.committed_space_id) {
        EXPECT_TRUE(viewport.all_displayed_tabs().empty());
        continue;
      }
      auto space_it = spaces.find(*viewport.committed_space_id);
      ASSERT_NE(space_it, spaces.end());
      const SpaceRecord* space = space_it->second;
      for (const DisplayedTab* displayed : viewport.all_displayed_tabs()) {
        if (displayed->is_favorite) {
          EXPECT_TRUE(std::ranges::contains(
              presentation_.favorite_tabs[space->profile_key],
              displayed->tab_id));
        } else {
          ASSERT_TRUE(space->host.has_value());
          EXPECT_TRUE(std::ranges::contains(
              presentation_.host_tabs[*space->host], displayed->tab_id));
        }
      }
    }

    EXPECT_TRUE(profiles_.empty());
    EXPECT_FALSE(hosts_.has_pending_restore());
    EXPECT_FALSE(hosts_.has_pending_hosts());
    terminals_.ExpectExactlyOnce();
  }

 private:
  void IssueSelect(const SpaceId& space_id) {
    const int callback_id = terminals_.Issue();
    coordinator_.SelectSpace(
        Viewport(1), space_id,
        base::BindOnce(
            [](TerminalTracker* terminals, int callback_id,
               SelectionOutcome outcome) {
              terminals->Complete(callback_id);
            },
            &terminals_, callback_id));
  }

  void IssueStartup(const SpaceId& space_id) {
    const int callback_id = terminals_.Issue();
    coordinator_.SelectStartupSpace(
        Viewport(1), space_id,
        base::BindOnce(
            [](TerminalTracker* terminals, int callback_id,
               SelectionOutcome outcome) {
              terminals->Complete(callback_id);
            },
            &terminals_, callback_id));
  }

  void IssueUnregister() {
    const int callback_id = terminals_.Issue();
    coordinator_.UnregisterViewport(
        Viewport(1),
        base::BindOnce(
            [](TerminalTracker* terminals, int callback_id, Status status) {
              terminals->Complete(callback_id);
            },
            &terminals_, callback_id));
  }

  void IssueSelectTab() {
    const int callback_id = terminals_.Issue();
    coordinator_.SelectTab(
        Viewport(1), Target(1),
        base::BindOnce(
            [](TerminalTracker* terminals, int callback_id,
               TabSelectionOutcome outcome) {
              terminals->Complete(callback_id);
            },
            &terminals_, callback_id));
  }

  void IssueRefresh() {
    const int callback_id = terminals_.Issue();
    coordinator_.RefreshPresentation(
        Viewport(1),
        base::BindOnce(
            [](TerminalTracker* terminals, int callback_id,
               RefreshOutcome outcome) {
              terminals->Complete(callback_id);
            },
            &terminals_, callback_id));
  }

  void IssueSetFavorite() {
    const int callback_id = terminals_.Issue();
    coordinator_.SetFavorite(
        Saved(1), Tab(1), true,
        base::BindOnce(
            [](TerminalTracker* terminals, int callback_id,
               FavoriteMutationOutcome outcome) {
              terminals->Complete(callback_id);
            },
            &terminals_, callback_id));
  }

  ControlledProfileLoader profiles_;
  ControlledPresentationBackend presentation_;
  ControlledHostBackend hosts_;
  ControlledFavoriteBackend favorites_;
  PeekBackend peek_;
  NullProjectionSink projections_;
  WorkspaceCoordinator coordinator_;
  TerminalTracker terminals_;
};

using Schedule = std::vector<Action>;

void RunSchedules(Scenario scenario, const std::vector<Schedule>& schedules) {
  for (size_t ordering = 0; ordering < schedules.size(); ++ordering) {
    SCOPED_TRACE(testing::Message() << "ordering " << ordering);
    InterleavingHarness harness(scenario);
    for (Action action : schedules[ordering]) {
      harness.Run(action);
    }
    harness.ExpectFinalInvariants();
  }
}

TEST(WorkspaceCoordinatorInterleavingTest,
     SelectSpaceSupersessionCompletionOrders) {
  const std::vector<Schedule> schedules = {
      {Action::kSelectOne, Action::kSelectTwo, Action::kProfileOne,
       Action::kProfileTwo, Action::kRestore, Action::kHostTwo},
      {Action::kSelectOne, Action::kSelectTwo, Action::kProfileTwo,
       Action::kProfileOne, Action::kRestore, Action::kHostTwo},
      {Action::kSelectOne, Action::kSelectTwo, Action::kProfileTwo,
       Action::kRestore, Action::kProfileOne, Action::kHostTwo},
      {Action::kSelectOne, Action::kSelectTwo, Action::kProfileTwo,
       Action::kRestore, Action::kHostTwo, Action::kProfileOne},
  };
  ASSERT_EQ(schedules.size(), 4u);
  RunSchedules(Scenario::kSelectSelect, schedules);
}

TEST(WorkspaceCoordinatorInterleavingTest,
     StartupDefaultYieldsAtEveryCompletionOrder) {
  const std::vector<Schedule> schedules = {
      {Action::kSelectOne, Action::kStartupTwo, Action::kProfileOne,
       Action::kRestore, Action::kHostOne},
      {Action::kStartupOne, Action::kSelectTwo, Action::kProfileOne,
       Action::kProfileTwo, Action::kRestore, Action::kHostTwo},
      {Action::kStartupOne, Action::kSelectTwo, Action::kProfileTwo,
       Action::kProfileOne, Action::kRestore, Action::kHostTwo},
      {Action::kStartupOne, Action::kSelectTwo, Action::kProfileTwo,
       Action::kRestore, Action::kProfileOne, Action::kHostTwo},
      {Action::kStartupOne, Action::kSelectTwo, Action::kProfileTwo,
       Action::kRestore, Action::kHostTwo, Action::kProfileOne},
  };
  ASSERT_EQ(schedules.size(), 5u);
  RunSchedules(Scenario::kSelectStartup, schedules);
}

TEST(WorkspaceCoordinatorInterleavingTest,
     RestoreCompletionExploresEveryReleasePoint) {
  const std::vector<Schedule> schedules = {
      {Action::kRestore, Action::kSelectOne, Action::kProfileOne,
       Action::kHostOne},
      {Action::kSelectOne, Action::kRestore, Action::kProfileOne,
       Action::kHostOne},
      {Action::kSelectOne, Action::kProfileOne, Action::kRestore,
       Action::kHostOne},
  };
  ASSERT_EQ(schedules.size(), 3u);
  RunSchedules(Scenario::kSelectRestore, schedules);
}

TEST(WorkspaceCoordinatorInterleavingTest,
     UnregisterExploresEverySelectionReleasePoint) {
  const std::vector<Schedule> schedules = {
      {Action::kUnregister, Action::kSelectOne},
      {Action::kSelectOne, Action::kUnregister, Action::kProfileOne},
      {Action::kSelectOne, Action::kProfileOne, Action::kUnregister,
       Action::kRestore, Action::kHostOne},
      {Action::kSelectOne, Action::kProfileOne, Action::kRestore,
       Action::kUnregister, Action::kHostOne},
      {Action::kSelectOne, Action::kProfileOne, Action::kRestore,
       Action::kHostOne, Action::kUnregister},
  };
  ASSERT_EQ(schedules.size(), 5u);
  RunSchedules(Scenario::kSelectUnregister, schedules);
}

TEST(WorkspaceCoordinatorInterleavingTest,
     SelectTabAndRefreshAreSerializedInBothOrders) {
  const std::vector<Schedule> schedules = {
      {Action::kSelectTab, Action::kRefresh},
      {Action::kRefresh, Action::kSelectTab},
  };
  ASSERT_EQ(schedules.size(), 2u);
  RunSchedules(Scenario::kSelectTabRefresh, schedules);
}

TEST(WorkspaceCoordinatorInterleavingTest,
     SetFavoriteAndSelectTabAreSerializedInBothOrders) {
  const std::vector<Schedule> schedules = {
      {Action::kSetFavorite, Action::kSelectTab},
      {Action::kSelectTab, Action::kSetFavorite},
  };
  ASSERT_EQ(schedules.size(), 2u);
  RunSchedules(Scenario::kSetFavoriteSelectTab, schedules);
}

}  // namespace
}  // namespace tangent::workspace
