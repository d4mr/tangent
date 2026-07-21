// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/workspace_coordinator.h"

#include <deque>
#include <map>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include <algorithm>

#include "base/check.h"
#include "base/functional/bind.h"
#include "base/memory/raw_ptr.h"
#include "base/functional/callback.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::workspace {
namespace {

SpaceId Space(int value) {
  return SpaceId("space-" + std::to_string(value));
}

ViewportId Viewport(int value) {
  return ViewportId("viewport-" + std::to_string(value));
}

ProfileKey Profile(int value) {
  return ProfileKey("profile-" + std::to_string(value));
}

TabId Tab(int value) {
  return TabId("tab-" + std::to_string(value));
}

// Expected-value helpers for ViewportRecord::displayed comparisons: a
// coordinator-recorded presentation is Single-shaped today (splits arrive
// with the Phase-3.5 two-pane presenter), wrapped in DisplayedPresentation.
DisplayedPresentation SpaceDisplay(int value) {
  return DisplayedTab{Tab(value), /*is_favorite=*/false};
}

DisplayedPresentation FavoriteDisplay(int value) {
  return DisplayedTab{Tab(value), /*is_favorite=*/true};
}

class FakeProfileLoader final : public ProfileLoader {
 public:
  struct Request {
    ProfileKey profile_key;
    Callback callback;
  };

  void Load(const ProfileKey& profile_key, Callback callback) override {
    requests.push_back(Request{profile_key, std::move(callback)});
  }

  void CompleteNext(bool success) {
    ASSERT_FALSE(requests.empty());
    Callback callback = std::move(requests.front().callback);
    requests.pop_front();
    std::move(callback).Run(success);
  }

  std::deque<Request> requests;
};

class FakePresentationBackend final : public PresentationBackend {
 public:
  struct ReplaceCall {
    ViewportId viewport_id;
    std::optional<HostHandle> old_host;
    std::optional<HostHandle> target_host;
    ProfileKey profile_key;
    std::optional<TabId> target_tab;
    bool require_target = false;
    std::vector<TabId> excluded_tabs;
  };

  PresentationReplaceResult Replace(
      const ViewportId& viewport_id,
      std::optional<HostHandle> old_host,
      std::optional<HostHandle> target_host,
      const ProfileKey& profile_key,
      std::optional<TabId> target_tab,
      bool require_target,
      const std::vector<TabId>& excluded_tabs) override {
    calls.push_back({viewport_id, old_host, target_host, profile_key,
                     target_tab, require_target, excluded_tabs});
    if (fail_next) {
      fail_next = false;
      return {};
    }
    PresentationReplaceResult result;
    // Stand-ins for the committed space host's TabStripModel and the profile's
    // favorites host. Tab-id resolution spans both; only the space host
    // participates in active/nearest fallbacks (the favorites host's active tab
    // is a focus follower — never a resolution input).
    const std::vector<TabId>* tabs =
        target_host ? &host_tabs[*target_host] : nullptr;
    const std::vector<TabId>& favorites = favorites_tabs[profile_key];
    const auto excluded = [&](const TabId& tab) {
      return std::ranges::contains(excluded_tabs, tab);
    };
    const auto host_eligible = [&](const TabId& tab) {
      return tabs && std::ranges::contains(*tabs, tab) && !excluded(tab);
    };
    const auto resolve_target =
        [&](const TabId& tab) -> std::optional<DisplayedTab> {
      if (host_eligible(tab)) {
        return DisplayedTab{tab, /*is_favorite=*/false};
      }
      if (std::ranges::contains(favorites, tab) && !excluded(tab)) {
        return DisplayedTab{tab, /*is_favorite=*/true};
      }
      return std::nullopt;
    };
    if (require_target) {
      CHECK(target_tab.has_value());
      result.displayed_tab = resolve_target(*target_tab);
      if (!result.displayed_tab) {
        return {};
      }
    } else {
      // The documented resolution chain: preferred tab (either host),
      // space-host active, nearest-by-index to the space host's active
      // index, else Landing.
      if (target_tab) {
        result.displayed_tab = resolve_target(*target_tab);
      }
      if (!result.displayed_tab && tabs) {
        const std::optional<TabId> active = host_active[*target_host];
        if (active && host_eligible(*active)) {
          result.displayed_tab = DisplayedTab{*active, false};
        } else {
          size_t active_index = 0;
          for (size_t i = 0; i < tabs->size(); ++i) {
            if (active && (*tabs)[i] == *active) {
              active_index = i;
            }
          }
          std::optional<size_t> best;
          for (size_t i = 0; i < tabs->size(); ++i) {
            if (!host_eligible((*tabs)[i])) {
              continue;
            }
            const size_t distance = i > active_index ? i - active_index
                                                     : active_index - i;
            const size_t best_distance =
                best ? (*best > active_index ? *best - active_index
                                             : active_index - *best)
                     : 0;
            if (!best || distance < best_distance) {
              best = i;
            }
          }
          if (best) {
            result.displayed_tab = DisplayedTab{(*tabs)[*best], false};
          }
        }
      }
    }
    result.success = true;
    attached[viewport_id] = target_host;
    displayed[viewport_id] = result.displayed_tab;
    if (on_replace) {
      on_replace.Run();
    }
    return result;
  }

  void Focus(const ViewportId& viewport_id) override {
    focused.push_back(viewport_id);
  }

  std::vector<ReplaceCall> calls;
  std::map<ViewportId, std::optional<HostHandle>> attached;
  std::map<ViewportId, std::optional<DisplayedTab>> displayed;
  // The stand-in for each host's authoritative TabStripModel.
  std::map<HostHandle, std::vector<TabId>> host_tabs;
  std::map<HostHandle, std::optional<TabId>> host_active;
  // The stand-in for each profile's favorites-host model. Deliberately no
  // active-tab entry: the favorites host's active tab is a follower recorded on
  // the host backend (ActivateFavorite) and is never read back during
  // resolution.
  std::map<ProfileKey, std::vector<TabId>> favorites_tabs;
  std::vector<ViewportId> focused;
  base::RepeatingClosure on_replace;
  bool fail_next = false;
};

class FakeHostBackend final : public SpaceHostBackend {
 public:
  struct Request {
    SpaceId space_id;
    ProfileKey profile_key;
    Callback callback;
  };

  void PrepareSpace(const SpaceId& space_id,
                    const ProfileKey& profile_key,
                    Callback callback) override {
    requests.push_back(Request{space_id, profile_key, std::move(callback)});
  }

  void RetireHost(HostHandle host) override { retired.push_back(host); }

  void ActivateTab(HostHandle host, const TabId& tab_id) override {
    activated.push_back({host, tab_id});
    // Model reality: host activation follows the coordinator's instruction,
    // so subsequent resolutions observe the moved active tab.
    if (presentation) {
      presentation->host_active[host] = tab_id;
    }
  }

  void ActivateFavorite(const ViewportId& viewport_id,
                        const TabId& tab_id) override {
    // Favorites-host active-follows-focus. Recorded only: the favorites host's
    // active tab is a follower — resolution never reads it, so the fake keeps
    // no active entry for it.
    favorite_activated.push_back({viewport_id, tab_id});
  }

  void CompleteNext(std::optional<PreparedHost> host, bool success = true) {
    ASSERT_FALSE(requests.empty());
    Callback callback = std::move(requests.front().callback);
    requests.pop_front();
    std::move(callback).Run(HostPreparationResult{success, std::move(host)});
  }

  PreparedHost MatchingHost(HostHandle handle) const {
    CHECK(!requests.empty());
    return PreparedHost{requests.front().space_id, requests.front().profile_key,
                        handle};
  }

  std::deque<Request> requests;
  std::vector<HostHandle> retired;
  std::vector<std::pair<HostHandle, TabId>> activated;
  std::vector<std::pair<ViewportId, TabId>> favorite_activated;
  raw_ptr<FakePresentationBackend> presentation = nullptr;
};

class FakeProjectionSink final : public WorkspaceProjectionSink {
 public:
  void Publish(const WorkspaceSnapshot& snapshot) override {
    snapshots.push_back(snapshot);
    if (on_publish) {
      on_publish.Run();
    }
  }

  std::vector<WorkspaceSnapshot> snapshots;
  base::RepeatingClosure on_publish;
};

class WorkspaceCoordinatorTest : public testing::Test {
 protected:
  WorkspaceCoordinatorTest()
      : coordinator(profile_loader, hosts, presentation, projections) {
    hosts.presentation = &presentation;
  }

  void Add(const SpaceId& space, const ProfileKey& profile) {
    std::optional<Status> result;
    coordinator.AddSpace(space, profile,
                         base::BindOnce([](std::optional<Status>* out,
                                           Status status) { *out = status; },
                                        &result));
    ASSERT_EQ(result, Status::kOk);
  }

  void AddViewport(const ViewportId& viewport) {
    std::optional<Status> result;
    coordinator.RegisterViewport(
        viewport, base::BindOnce([](std::optional<Status>* out,
                                    Status status) { *out = status; },
                                 &result));
    ASSERT_EQ(result, Status::kOk);
  }

  void CompleteSelectionWithHost(HostHandle handle) {
    profile_loader.CompleteNext(true);
    PreparedHost host = hosts.MatchingHost(handle);
    hosts.CompleteNext(host);
  }

  void ExpectValid() {
    std::string error;
    EXPECT_TRUE(coordinator.state().CheckInvariants(&error)) << error;
  }

  FakeProfileLoader profile_loader;
  FakeHostBackend hosts;
  FakePresentationBackend presentation;
  FakeProjectionSink projections;
  WorkspaceCoordinator coordinator;
};

TEST_F(WorkspaceCoordinatorTest, DelayedHappyPathCommitsOnceReady) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  std::vector<SelectionOutcome> outcomes;
  coordinator.SelectSpace(
      Viewport(1), Space(1),
      base::BindOnce(
          [](std::vector<SelectionOutcome>* values, SelectionOutcome outcome) {
            values->push_back(outcome);
          },
          &outcomes));

  ASSERT_EQ(profile_loader.requests.size(), 1u);
  EXPECT_FALSE(coordinator.state().CommittedSpace(Viewport(1)));
  CompleteSelectionWithHost(HostHandle(11));

  ASSERT_EQ(outcomes.size(), 1u);
  EXPECT_EQ(outcomes[0], SelectionOutcome::kCommitted);
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));
  EXPECT_EQ(presentation.attached[Viewport(1)], HostHandle(11));
  EXPECT_EQ(presentation.focused, std::vector{Viewport(1)});
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SupersededProfileCompletionIsHarmless) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  std::vector<SelectionOutcome> outcomes;
  auto record = [&] {
    return base::BindOnce(
        [](std::vector<SelectionOutcome>* values, SelectionOutcome outcome) {
          values->push_back(outcome);
        },
        &outcomes);
  };
  coordinator.SelectSpace(Viewport(1), Space(1), record());
  coordinator.SelectSpace(Viewport(1), Space(2), record());

  ASSERT_EQ(outcomes, std::vector{SelectionOutcome::kSuperseded});
  profile_loader.CompleteNext(true);
  EXPECT_TRUE(hosts.requests.empty());
  profile_loader.CompleteNext(true);
  ASSERT_EQ(hosts.requests.size(), 1u);
  EXPECT_EQ(hosts.requests.front().space_id, Space(2));
  PreparedHost host = hosts.MatchingHost(HostHandle(22));
  hosts.CompleteNext(host);

  ASSERT_EQ(outcomes.size(), 2u);
  EXPECT_EQ(outcomes[1], SelectionOutcome::kCommitted);
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(2));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, ValidStaleHostCompletionIsRetainedNotShown) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  profile_loader.CompleteNext(true);
  ASSERT_EQ(hosts.requests.front().space_id, Space(1));

  coordinator.SelectSpace(Viewport(1), Space(2));
  PreparedHost old_host = hosts.MatchingHost(HostHandle(10));
  hosts.CompleteNext(old_host);
  EXPECT_EQ(coordinator.state().FindSpace(Space(1))->host, HostHandle(10));
  EXPECT_TRUE(presentation.calls.empty());

  profile_loader.CompleteNext(true);
  PreparedHost current_host = hosts.MatchingHost(HostHandle(20));
  hosts.CompleteNext(current_host);
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(2));
  EXPECT_EQ(presentation.attached[Viewport(1)], HostHandle(20));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, FailedReplacementPreservesOldCommitAndView) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(presentation.attached[Viewport(1)], HostHandle(1));

  std::optional<SelectionOutcome> outcome;
  coordinator.SelectSpace(
      Viewport(1), Space(2),
      base::BindOnce([](std::optional<SelectionOutcome>* out,
                        SelectionOutcome result) { *out = result; },
                     &outcome));
  profile_loader.CompleteNext(true);
  presentation.fail_next = true;
  hosts.CompleteNext(hosts.MatchingHost(HostHandle(2)));

  EXPECT_EQ(outcome, SelectionOutcome::kPresentationFailed);
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));
  EXPECT_EQ(presentation.attached[Viewport(1)], HostHandle(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       TwoViewportsCommitSameSpaceWithDifferentDisplayedTabs) {
  // Multi-window same-space: the space is shared; the displayed TAB is the
  // exclusive claim. The second viewport's commit skips the first viewport's
  // tab and lands on the nearest unclaimed one.
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);

  std::optional<SelectionOutcome> first;
  coordinator.SelectSpace(
      Viewport(1), Space(1),
      base::BindOnce([](std::optional<SelectionOutcome>* out,
                        SelectionOutcome result) { *out = result; },
                     &first));
  CompleteSelectionWithHost(HostHandle(1));
  EXPECT_EQ(first, SelectionOutcome::kCommitted);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));

  std::optional<SelectionOutcome> second;
  coordinator.SelectSpace(
      Viewport(2), Space(1),
      base::BindOnce([](std::optional<SelectionOutcome>* out,
                        SelectionOutcome result) { *out = result; },
                     &second));
  CompleteSelectionWithHost(HostHandle(1));
  EXPECT_EQ(second, SelectionOutcome::kCommitted);

  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(2))->id, Space(1));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SpaceDisplay(2));
  EXPECT_EQ(presentation.attached[Viewport(1)], HostHandle(1));
  EXPECT_EQ(presentation.attached[Viewport(2)], HostHandle(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SelectTabRejectsTabDisplayedElsewhere) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  const size_t replaces_before = presentation.calls.size();

  // v1 policy: no steal — reject and change nothing (the GPUI layer may
  // focus the displaying window as a nicety).
  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(
      Viewport(2), Tab(1),
      base::BindOnce([](std::optional<TabSelectionOutcome>* out,
                        TabSelectionOutcome result) { *out = result; },
                     &outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kClaimedByOtherViewport);
  EXPECT_EQ(presentation.calls.size(), replaces_before);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SpaceDisplay(2));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SelectTabAttachesRecordsAndFollowsFocus) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2), Tab(3)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SetFocusedViewport(Viewport(1));
  ASSERT_EQ(hosts.activated.back(),
            (std::pair<HostHandle, TabId>{HostHandle(1), Tab(1)}));

  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(
      Viewport(1), Tab(3),
      base::BindOnce([](std::optional<TabSelectionOutcome>* out,
                        TabSelectionOutcome result) { *out = result; },
                     &outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kSelected);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(3));
  const FakePresentationBackend::ReplaceCall& call = presentation.calls.back();
  EXPECT_EQ(call.target_tab, Tab(3));
  EXPECT_TRUE(call.require_target);
  // Host activation follows the focused viewport's selection.
  EXPECT_EQ(hosts.activated.back(),
            (std::pair<HostHandle, TabId>{HostHandle(1), Tab(3)}));
  EXPECT_EQ(presentation.host_active[HostHandle(1)], Tab(3));

  // An UNFOCUSED viewport's selection updates its displayed tab without
  // touching host activation.
  AddViewport(Viewport(2));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SetFocusedViewport(Viewport(1));
  const size_t activations_before = hosts.activated.size();
  std::optional<TabSelectionOutcome> unfocused;
  coordinator.SelectTab(
      Viewport(2), Tab(2),
      base::BindOnce([](std::optional<TabSelectionOutcome>* out,
                        TabSelectionOutcome result) { *out = result; },
                     &unfocused));
  EXPECT_EQ(unfocused, TabSelectionOutcome::kSelected);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SpaceDisplay(2));
  EXPECT_EQ(hosts.activated.size(), activations_before);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SelectTabFailsClosed) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));

  const auto record = [](std::optional<TabSelectionOutcome>* out) {
    return base::BindOnce([](std::optional<TabSelectionOutcome>* out,
                             TabSelectionOutcome result) { *out = result; },
                          out);
  };

  // Unknown viewport / uncommitted viewport / missing tab.
  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(Viewport(9), Tab(1), record(&outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kInvalidRequest);
  AddViewport(Viewport(2));
  coordinator.SelectTab(Viewport(2), Tab(1), record(&outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kInvalidRequest);
  coordinator.SelectTab(Viewport(1), Tab(9), record(&outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kPresentationFailed);

  // A native replace failure leaves logical state unchanged.
  presentation.fail_next = true;
  coordinator.SelectTab(Viewport(1), Tab(2), record(&outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kPresentationFailed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, RefreshFallsBackWhenDisplayedTabCloses) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2), Tab(3)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SpaceDisplay(2));

  // Viewport 2's displayed tab closes; the host's active tab (Tab(1)) is
  // displayed by viewport 1, so the unfocused refresh falls back to the
  // nearest unclaimed tab and records it.
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(3)};
  std::optional<RefreshOutcome> outcome;
  coordinator.RefreshPresentation(
      Viewport(2), base::BindOnce([](std::optional<RefreshOutcome>* out,
                                     RefreshOutcome o) { *out = o; },
                                  &outcome));
  EXPECT_EQ(outcome, RefreshOutcome::kRefreshed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SpaceDisplay(3));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, FocusedRefreshFollowsHostActivation) {
  // Foreground tab activation (window.open, close-selects-neighbor): the
  // FOCUSED viewport's refresh adopts the host's active tab; an unfocused
  // viewport keeps its own displayed tab.
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SetFocusedViewport(Viewport(1));

  // A new foreground tab appears in the host and takes model activation.
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2), Tab(3)};
  presentation.host_active[HostHandle(1)] = Tab(3);

  std::optional<RefreshOutcome> outcome;
  auto record = [&outcome] {
    return base::BindOnce([](std::optional<RefreshOutcome>* out,
                             RefreshOutcome o) { *out = o; },
                          &outcome);
  };
  coordinator.RefreshPresentation(Viewport(1), record());
  EXPECT_EQ(outcome, RefreshOutcome::kRefreshed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(3));

  coordinator.RefreshPresentation(Viewport(2), record());
  EXPECT_EQ(outcome, RefreshOutcome::kRefreshed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SpaceDisplay(2));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, FocusChangeActivatesDisplayedTab) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));

  coordinator.SetFocusedViewport(Viewport(2));
  ASSERT_FALSE(hosts.activated.empty());
  EXPECT_EQ(hosts.activated.back(),
            (std::pair<HostHandle, TabId>{HostHandle(1), Tab(2)}));
  EXPECT_EQ(presentation.host_active[HostHandle(1)], Tab(2));

  coordinator.SetFocusedViewport(Viewport(1));
  EXPECT_EQ(hosts.activated.back(),
            (std::pair<HostHandle, TabId>{HostHandle(1), Tab(1)}));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, RemoveSharedSpaceClearsEveryViewport) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));

  std::optional<Status> status;
  coordinator.RemoveSpace(
      Space(1), base::BindOnce([](std::optional<Status>* out,
                                  Status s) { *out = s; },
                               &status));
  EXPECT_EQ(status, Status::kOk);
  EXPECT_EQ(hosts.retired, std::vector{HostHandle(1)});
  for (int viewport = 1; viewport <= 2; ++viewport) {
    const ViewportRecord* record =
        coordinator.state().FindViewport(Viewport(viewport));
    ASSERT_NE(record, nullptr);
    EXPECT_FALSE(record->committed_space_id.has_value());
    EXPECT_FALSE(record->displayed.has_value());
    EXPECT_EQ(presentation.attached[Viewport(viewport)], std::nullopt);
  }
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, MismatchedHostIsRetiredAndNeverAttached) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  std::optional<SelectionOutcome> outcome;
  coordinator.SelectSpace(
      Viewport(1), Space(1),
      base::BindOnce([](std::optional<SelectionOutcome>* out,
                        SelectionOutcome result) { *out = result; },
                     &outcome));
  profile_loader.CompleteNext(true);
  hosts.CompleteNext(PreparedHost{Space(2), Profile(1), HostHandle(91)});

  EXPECT_EQ(outcome, SelectionOutcome::kHostIdentityMismatch);
  EXPECT_EQ(hosts.retired, std::vector{HostHandle(91)});
  EXPECT_TRUE(presentation.calls.empty());
  EXPECT_FALSE(coordinator.state().CommittedSpace(Viewport(1)));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, EmptySpaceCommitsLandingWithoutHost) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  profile_loader.CompleteNext(true);
  hosts.CompleteNext(std::nullopt);

  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));
  ASSERT_EQ(presentation.calls.size(), 1u);
  EXPECT_FALSE(presentation.calls[0].target_host.has_value());
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, ReentrantProjectionSelectionRunsAfterCommit) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  bool requested_second = false;
  projections.on_publish = base::BindRepeating(
      [](WorkspaceCoordinator* coordinator, bool* requested_second) {
        const SpaceRecord* committed =
            coordinator->state().CommittedSpace(Viewport(1));
        if (!*requested_second && committed && committed->id == Space(1)) {
          *requested_second = true;
          coordinator->SelectSpace(Viewport(1), Space(2));
        }
      },
      base::Unretained(&coordinator), base::Unretained(&requested_second));

  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_TRUE(requested_second);
  ASSERT_EQ(profile_loader.requests.size(), 1u);
  EXPECT_EQ(profile_loader.requests.front().profile_key, Profile(1));
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));
  EXPECT_EQ(coordinator.state()
                .FindViewport(Viewport(1))
                ->pending->token.target_space_id,
            Space(2));

  CompleteSelectionWithHost(HostHandle(2));
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(2));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, RemoveSpaceRetiresHostAndClearsPresentation) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(5));
  ASSERT_EQ(presentation.attached[Viewport(1)], HostHandle(5));

  std::optional<Status> status;
  coordinator.RemoveSpace(
      Space(1), base::BindOnce([](std::optional<Status>* out,
                                  Status s) { *out = s; },
                               &status));

  EXPECT_EQ(status, Status::kOk);
  EXPECT_EQ(hosts.retired, std::vector{HostHandle(5)});
  // The viewport's native presentation was released (Landing owns the
  // island), not left pointing at a retired host.
  EXPECT_EQ(presentation.attached[Viewport(1)], std::nullopt);
  EXPECT_FALSE(
      coordinator.state().FindViewport(Viewport(1))->committed_space_id);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, RebindProfileRetiresHostAndUncommits) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(6));
  ASSERT_EQ(presentation.attached[Viewport(1)], HostHandle(6));

  std::optional<Status> status;
  coordinator.RebindSpaceProfile(
      Space(1), Profile(2),
      base::BindOnce([](std::optional<Status>* out, Status s) { *out = s; },
                     &status));

  EXPECT_EQ(status, Status::kOk);
  EXPECT_EQ(hosts.retired, std::vector{HostHandle(6)});
  EXPECT_EQ(presentation.attached[Viewport(1)], std::nullopt);
  EXPECT_EQ(coordinator.state().FindSpace(Space(1))->profile_key, Profile(2));
  EXPECT_FALSE(coordinator.state().FindSpace(Space(1))->host);

  // Re-selecting materializes a fresh host under the new profile.
  coordinator.SelectSpace(Viewport(1), Space(1));
  ASSERT_EQ(profile_loader.requests.size(), 1u);
  EXPECT_EQ(profile_loader.requests.front().profile_key, Profile(2));
  CompleteSelectionWithHost(HostHandle(7));
  EXPECT_EQ(presentation.attached[Viewport(1)], HostHandle(7));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, RefreshReattachesCommittedHostWithoutFocus) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(7));
  ASSERT_EQ(presentation.attached[Viewport(1)], HostHandle(7));
  const size_t replaces_before = presentation.calls.size();
  const size_t focuses_before = presentation.focused.size();
  const uint64_t revision_before = coordinator.state().revision();

  std::optional<RefreshOutcome> outcome;
  coordinator.RefreshPresentation(
      Viewport(1), base::BindOnce([](std::optional<RefreshOutcome>* out,
                                     RefreshOutcome o) { *out = o; },
                                  &outcome));

  ASSERT_EQ(outcome, RefreshOutcome::kRefreshed);
  ASSERT_EQ(presentation.calls.size(), replaces_before + 1);
  EXPECT_EQ(presentation.calls.back().old_host, HostHandle(7));
  EXPECT_EQ(presentation.calls.back().target_host, HostHandle(7));
  // Refresh must never steal focus or change logical state.
  EXPECT_EQ(presentation.focused.size(), focuses_before);
  EXPECT_EQ(coordinator.state().revision(), revision_before);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, RefreshSkipsWhilePendingAndFailsClosed) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));

  std::optional<RefreshOutcome> outcome;
  auto record = [&outcome] {
    return base::BindOnce([](std::optional<RefreshOutcome>* out,
                             RefreshOutcome o) { *out = o; },
                          &outcome);
  };
  coordinator.RefreshPresentation(Viewport(1), record());
  EXPECT_EQ(outcome, RefreshOutcome::kNoCommittedSpace);

  coordinator.RefreshPresentation(Viewport(2), record());
  EXPECT_EQ(outcome, RefreshOutcome::kInvalidRequest);

  coordinator.SelectSpace(Viewport(1), Space(1));
  coordinator.RefreshPresentation(Viewport(1), record());
  EXPECT_EQ(outcome, RefreshOutcome::kSkippedPendingSelection);
  CompleteSelectionWithHost(HostHandle(3));

  presentation.fail_next = true;
  coordinator.RefreshPresentation(Viewport(1), record());
  EXPECT_EQ(outcome, RefreshOutcome::kPresentationFailed);
  // A failed refresh changes nothing: the committed space stays committed.
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, FavoriteActivatesFavoritesHostNotSpaceHost) {
  // Favorites-host active-follows-focus: the focused viewport's displayed
  // favorite activates in its OWNING host — the profile's favorites host,
  // through the handle-free ActivateFavorite seam — while NO space host's
  // active tab ever moves.
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SetFocusedViewport(Viewport(1));
  const size_t space_activations_before = hosts.activated.size();
  const size_t favorite_activations_before = hosts.favorite_activated.size();

  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(
      Viewport(1), Tab(7),
      base::BindOnce([](std::optional<TabSelectionOutcome>* out,
                        TabSelectionOutcome result) { *out = result; },
                     &outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kSelected);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));
  // The favorite activated in the favorites host (activation-event-scoped
  // alignment)...
  ASSERT_EQ(hosts.favorite_activated.size(), favorite_activations_before + 1);
  EXPECT_EQ(hosts.favorite_activated.back(),
            (std::pair<ViewportId, TabId>{Viewport(1), Tab(7)}));
  // ...and NO space host activation happened: its active tab is untouched.
  EXPECT_EQ(hosts.activated.size(), space_activations_before);
  EXPECT_EQ(presentation.host_active[HostHandle(1)], Tab(1));

  // A focus (re-)assertion re-activates the displayed favorite in the
  // favorites host — active follows focus — and still never touches a
  // space host.
  coordinator.SetFocusedViewport(Viewport(1));
  ASSERT_EQ(hosts.favorite_activated.size(), favorite_activations_before + 2);
  EXPECT_EQ(hosts.favorite_activated.back(),
            (std::pair<ViewportId, TabId>{Viewport(1), Tab(7)}));
  EXPECT_EQ(hosts.activated.size(), space_activations_before);
  EXPECT_EQ(presentation.host_active[HostHandle(1)], Tab(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, FavoriteSelectableOnHostlessSpace) {
  // An empty (hostless) committed space can still display a favorite: the
  // instance lives in the profile's favorites host.
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  profile_loader.CompleteNext(true);
  hosts.CompleteNext(std::nullopt);
  ASSERT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));

  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(
      Viewport(1), Tab(7),
      base::BindOnce([](std::optional<TabSelectionOutcome>* out,
                        TabSelectionOutcome result) { *out = result; },
                     &outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kSelected);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));
  const FakePresentationBackend::ReplaceCall& call = presentation.calls.back();
  EXPECT_EQ(call.profile_key, Profile(1));
  EXPECT_FALSE(call.target_host.has_value());
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, PerSpaceMemoryWinsOverHostActiveOnReturn) {
  // Returning to a space shows what the user last viewed THERE (per-window
  // per-space memory) — consulted BEFORE the host-active fallback.
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.host_tabs[HostHandle(2)] = {Tab(5)};
  presentation.host_active[HostHandle(2)] = Tab(5);

  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  // The user selects the non-active tab, then leaves and returns.
  coordinator.SelectTab(Viewport(1), Tab(2));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(2));
  coordinator.SelectSpace(Viewport(1), Space(2));
  CompleteSelectionWithHost(HostHandle(2));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(5));

  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  // Memory (Tab(2)) beats the host's active tab (Tab(1)).
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(2));

  // A vanished remembered tab is re-validated by the backend and falls back.
  coordinator.SelectSpace(Viewport(1), Space(2));
  CompleteSelectionWithHost(HostHandle(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, FavoriteDisplayIsRememberedPerSpace) {
  // One favorite instance viewed from two same-profile spaces. Activating it
  // from either space attaches the SAME instance, never touches a SPACE host's
  // active tab (the focused display activates in the favorites host instead),
  // and each space's memory restores independently.
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.host_tabs[HostHandle(2)] = {Tab(5)};
  presentation.host_active[HostHandle(2)] = Tab(5);
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SetFocusedViewport(Viewport(1));

  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectTab(Viewport(1), Tab(7));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));

  // Space 2: its own host-active display first, then the same favorite.
  coordinator.SelectSpace(Viewport(1), Space(2));
  CompleteSelectionWithHost(HostHandle(2));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(5));
  coordinator.SelectTab(Viewport(1), Tab(7));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));

  // Neither space host's active tab moved at any point.
  EXPECT_EQ(presentation.host_active[HostHandle(1)], Tab(1));
  EXPECT_EQ(presentation.host_active[HostHandle(2)], Tab(5));

  // Returning to space 1 restores ITS memory — the favorite.
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, FocusedRefreshKeepsDisplayedFavorite) {
  // Routine refreshes (strip churn, transplant reassert) must not kick a
  // focused viewport off its favorite onto the space host's stale active
  // tab; the favorite is preferred and re-validated instead. Only once the
  // instance is gone does the refresh fall back to the space host.
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SetFocusedViewport(Viewport(1));
  coordinator.SelectTab(Viewport(1), Tab(7));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));

  std::optional<RefreshOutcome> outcome;
  auto record = [&outcome] {
    return base::BindOnce([](std::optional<RefreshOutcome>* out,
                             RefreshOutcome o) { *out = o; },
                          &outcome);
  };
  coordinator.RefreshPresentation(Viewport(1), record());
  EXPECT_EQ(outcome, RefreshOutcome::kRefreshed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));

  // The favorite instance unloads: the refresh falls back to the space
  // host's active tab and records it.
  presentation.favorites_tabs[Profile(1)] = {};
  coordinator.RefreshPresentation(Viewport(1), record());
  EXPECT_EQ(outcome, RefreshOutcome::kRefreshed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, FavoriteClaimIsExclusiveAcrossViewports) {
  // Two windows on same-profile spaces: the shared favorite instance can be
  // displayed by only one of them (a native contents view has one parent).
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.host_tabs[HostHandle(2)] = {Tab(5)};
  presentation.host_active[HostHandle(2)] = Tab(5);
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(2));
  CompleteSelectionWithHost(HostHandle(2));
  coordinator.SelectTab(Viewport(1), Tab(7));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));

  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(
      Viewport(2), Tab(7),
      base::BindOnce([](std::optional<TabSelectionOutcome>* out,
                        TabSelectionOutcome result) { *out = result; },
                     &outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kClaimedByOtherViewport);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SpaceDisplay(5));
  ExpectValid();
}

}  // namespace
}  // namespace tangent::workspace
