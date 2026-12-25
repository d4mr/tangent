// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/extension_topology.h"

#include <algorithm>
#include <iterator>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/scoped_refptr.h"
#include "base/test/test_file_util.h"
#include "base/run_loop.h"
#include "base/uuid.h"
#include "base/values.h"
#include "chrome/browser/extensions/api/tabs/tabs_api.h"
#include "chrome/browser/extensions/extension_tab_util.h"
#include "chrome/test/base/testing_profile.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_task_environment.h"
#include "content/public/test/test_renderer_host.h"
#include "content/public/test/web_contents_tester.h"
#include "extensions/browser/api_test_utils.h"
#include "extensions/common/extension.h"
#include "extensions/common/extension_builder.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "tangent/browser/extensions/extension_api_adapter.h"
#include "tangent/browser/extensions/tab_list_mutation.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "url/gurl.h"

namespace tangent {

// A fresh topology per test; ExtensionTopology's constructor and destructor
// are private to keep production on the one process instance.
class ExtensionTopologyTestAccess {
 public:
  struct Deleter {
    void operator()(ExtensionTopology* topology) const { delete topology; }
  };
  using Owned = std::unique_ptr<ExtensionTopology, Deleter>;
  static Owned Create() { return Owned(new ExtensionTopology()); }
  static ExtensionTopology::ProjectionSource* Source(
      ExtensionTopology* topology) {
    return topology->source_;
  }
};

namespace {

using DerivedTabFacts = ExtensionTopology::DerivedTabFacts;
using DerivedWindowState = ExtensionTopology::DerivedWindowState;
using Kind = ExtensionTopologyEvent::Kind;

SpaceUuid NewSpaceUuid() {
  return SpaceUuid(base::Uuid::GenerateRandomV4());
}

// Deterministic fake of the workspace-derived projection under window = Space:
// each entry stands in for "space -> live space host TabStripModel". Viewports
// do not exist at this seam — a viewport's only influence on the projection is
// what the production source folds into the derived state (focused, the
// appended displayed favorite), which tests set directly.
class FakeProjectionSource final : public ExtensionTopology::ProjectionSource {
 public:
  std::vector<SpaceUuid> Spaces() override {
    std::vector<SpaceUuid> result;
    for (const auto& [space_id, state] : windows_) {
      result.push_back(space_id);
    }
    return result;
  }

  std::optional<DerivedWindowState> Derive(
      const SpaceUuid& space_id) override {
    auto it = windows_.find(space_id);
    return it == windows_.end() ? std::nullopt
                                : std::make_optional(it->second);
  }

  // std::map for reference stability: tests hold references across Upserts.
  DerivedWindowState& Upsert(const SpaceUuid& space_id) {
    return windows_[space_id];
  }

  void Remove(const SpaceUuid& space_id) { windows_.erase(space_id); }

  void Clear() { windows_.clear(); }

 private:
  std::map<SpaceUuid, DerivedWindowState> windows_;
};

// Puts `inner` behind the process topology, which chrome.tabs reads, and counts
// how often a space is derived.
class ScopedCountingSource final : public ExtensionTopology::ProjectionSource {
 public:
  explicit ScopedCountingSource(ExtensionTopology::ProjectionSource* inner)
      : inner_(inner) {
    // The first lookup installs the production source. Let it do so now.
    TangentExtensionApi::LogicalTabId(nullptr);
    ExtensionTopology* topology = ExtensionTopology::GetInstance();
    previous_ = ExtensionTopologyTestAccess::Source(topology);
    topology->SetProjectionSource(this);
  }
  ~ScopedCountingSource() override {
    ExtensionTopology::GetInstance()->SetProjectionSource(previous_);
  }

  std::vector<SpaceUuid> Spaces() override { return inner_->Spaces(); }
  std::optional<DerivedWindowState> Derive(
      const SpaceUuid& space_id) override {
    ++derives_;
    return inner_->Derive(space_id);
  }

  size_t TakeDerives() { return std::exchange(derives_, 0u); }

 private:
  const raw_ptr<ExtensionTopology::ProjectionSource> inner_;
  raw_ptr<ExtensionTopology::ProjectionSource> previous_ = nullptr;
  size_t derives_ = 0;
};

class ExtensionTopologyTest : public testing::Test {
 protected:
  void SetUp() override {
    topology_ = ExtensionTopologyTestAccess::Create();
    ConfigureTopology();
  }

  void ConfigureTopology() {
    topology_->SetProjectionSource(&source_);
    topology_->SetEventSink(base::BindRepeating(
        &ExtensionTopologyTest::RecordEvents, base::Unretained(this)));
  }

  void TearDown() override {
    topology_.reset();
    // Drop derived raw pointers before the WebContents they reference die.
    source_.Clear();
    web_contents_.clear();
  }

  content::WebContents* CreateWebContents(Profile* profile = nullptr) {
    auto contents = content::WebContentsTester::CreateTestWebContents(
        profile ? profile : &profile_, nullptr);
    content::WebContents* result = contents.get();
    web_contents_.push_back(std::move(contents));
    return result;
  }

  std::unique_ptr<content::WebContents> CreateOwnedWebContents(
      Profile* profile = nullptr) {
    return content::WebContentsTester::CreateTestWebContents(
        profile ? profile : &profile_, nullptr);
  }

  DerivedWindowState& AddSpaceForTesting(const SpaceUuid& space_id,
                               Profile* profile = nullptr) {
    DerivedWindowState& state = source_.Upsert(space_id);
    state.profile = profile ? profile : &profile_;
    return state;
  }

  static void AddTab(DerivedWindowState& state,
                     content::WebContents* contents) {
    DerivedTabFacts facts;
    facts.contents = contents;
    state.tabs.push_back(std::move(facts));
  }

  size_t CountEvents(Kind kind) const {
    size_t result = 0;
    for (const auto& batch : event_batches_) {
      result += static_cast<size_t>(std::ranges::count_if(
          batch, [kind](const ExtensionTopologyEvent& event) {
            return event.kind == kind;
          }));
    }
    return result;
  }

  size_t CountTabEvents() const {
    size_t result = 0;
    for (const auto& batch : event_batches_) {
      result += static_cast<size_t>(std::ranges::count_if(
          batch, [](const ExtensionTopologyEvent& event) {
            return event.kind != Kind::kWindowCreated &&
                   event.kind != Kind::kWindowRemoved &&
                   event.kind != Kind::kWindowPresentationChanged;
          }));
    }
    return result;
  }

  const ExtensionTopologyEvent* FindEvent(Kind kind) const {
    for (const auto& batch : event_batches_) {
      for (const auto& event : batch) {
        if (event.kind == kind) {
          return &event;
        }
      }
    }
    return nullptr;
  }

  void RecordEvents(ExtensionTopology::EventBatch batch) {
    event_batches_.push_back(std::move(batch));
  }

  content::BrowserTaskEnvironment task_environment_;
  content::RenderViewHostTestEnabler test_render_host_factories_;
  // Never let a browser-free unit test inherit Chromium's machine-level user
  // data directory. In restricted builders that path is intentionally
  // read-only, and default TestingProfile construction then crashes before a
  // topology assertion can run.
  TestingProfile profile_{base::CreateUniqueTempDirectoryScopedToTest()};
  TestingProfile other_profile_{
      base::CreateUniqueTempDirectoryScopedToTest()};
  FakeProjectionSource source_;
  ExtensionTopologyTestAccess::Owned topology_;
  std::vector<std::unique_ptr<content::WebContents>> web_contents_;
  std::vector<ExtensionTopology::EventBatch> event_batches_;
};

TEST_F(ExtensionTopologyTest,
       RestoreRejectsDuplicateUuidInsideOneProfileNamespace) {
  const base::Uuid durable_id = base::Uuid::GenerateRandomV4();
  std::unique_ptr<content::WebContents> first =
      CreateOwnedWebContents(&profile_);
  std::unique_ptr<content::WebContents> duplicate =
      CreateOwnedWebContents(&profile_);

  ASSERT_TRUE(TangentTabId::Restore(first.get(), durable_id));
  EXPECT_FALSE(TangentTabId::Restore(duplicate.get(), durable_id));
  EXPECT_EQ(TangentTabId::Get(duplicate.get()), nullptr);
  ASSERT_NE(TangentTabId::Get(first.get()), nullptr);
  EXPECT_EQ(*TangentTabId::Get(first.get()), durable_id);

  // The scope is live-carrier cardinality, not historical reservation.
  first.reset();
  EXPECT_TRUE(TangentTabId::Restore(duplicate.get(), durable_id));
}

TEST_F(ExtensionTopologyTest,
       SameUuidAcrossProfilesHasDistinctOrderIndependentIndexRecords) {
  const base::Uuid durable_id = base::Uuid::GenerateRandomV4();
  content::WebContents* first = CreateWebContents(&profile_);
  content::WebContents* second = CreateWebContents(&other_profile_);
  ASSERT_TRUE(TangentTabId::Restore(first, durable_id));
  ASSERT_TRUE(TangentTabId::Restore(second, durable_id));

  struct ProjectionOutcome {
    bool ids_distinct = false;
    bool uuid_lookups_match = false;
    bool extension_lookups_match = false;
    bool contents_lookups_match = false;

    bool operator==(const ProjectionOutcome&) const = default;
  };
  const SpaceUuid lower_space(base::Uuid::ParseLowercase(
      "00000000-0000-4000-8000-000000000001"));
  const SpaceUuid upper_space(base::Uuid::ParseLowercase(
      "00000000-0000-4000-8000-000000000002"));
  const TangentTabUuid tab_uuid(durable_id);

  const auto project_in_order =
      [&](Profile* lower_profile, content::WebContents* lower_contents,
          Profile* upper_profile,
          content::WebContents* upper_contents) -> ProjectionOutcome {
    topology_ = ExtensionTopologyTestAccess::Create();
    source_.Clear();
    event_batches_.clear();
    ConfigureTopology();

    DerivedWindowState& lower = AddSpaceForTesting(lower_space, lower_profile);
    AddTab(lower, lower_contents);
    lower.active_index = 0;
    DerivedWindowState& upper = AddSpaceForTesting(upper_space, upper_profile);
    AddTab(upper, upper_contents);
    upper.active_index = 0;
    topology_->EmitDiffs();

    const std::optional<LogicalTabSnapshot> first_by_uuid =
        topology_->TabByUuid(&profile_, tab_uuid);
    const std::optional<LogicalTabSnapshot> second_by_uuid =
        topology_->TabByUuid(&other_profile_, tab_uuid);
    if (!first_by_uuid || !second_by_uuid) {
      return {};
    }
    const std::optional<LogicalTabSnapshot> first_by_extension =
        topology_->TabByExtensionId(first_by_uuid->extension_tab_id);
    const std::optional<LogicalTabSnapshot> second_by_extension =
        topology_->TabByExtensionId(second_by_uuid->extension_tab_id);
    const std::optional<LogicalTabSnapshot> first_by_contents =
        topology_->TabForContents(first);
    const std::optional<LogicalTabSnapshot> second_by_contents =
        topology_->TabForContents(second);

    ProjectionOutcome outcome;
    outcome.ids_distinct =
        first_by_uuid->extension_tab_id != second_by_uuid->extension_tab_id;
    outcome.uuid_lookups_match =
        first_by_uuid->contents.get() == first &&
        first_by_uuid->profile.get() == &profile_ &&
        second_by_uuid->contents.get() == second &&
        second_by_uuid->profile.get() == &other_profile_;
    outcome.extension_lookups_match =
        first_by_extension && second_by_extension &&
        first_by_extension->contents.get() == first &&
        second_by_extension->contents.get() == second;
    outcome.contents_lookups_match =
        first_by_contents && second_by_contents &&
        first_by_contents->extension_tab_id ==
            first_by_uuid->extension_tab_id &&
        second_by_contents->extension_tab_id ==
            second_by_uuid->extension_tab_id;
    return outcome;
  };

  // Swap which profile is enumerated first. Stable integer values may be
  // allocated in a different sequence, but every observable identity outcome
  // must be identical: two records, two ids, and profile-correct lookup in
  // both directions with neither record replacing the other.
  const ProjectionOutcome first_profile_first =
      project_in_order(&profile_, first, &other_profile_, second);
  const ProjectionOutcome second_profile_first =
      project_in_order(&other_profile_, second, &profile_, first);
  const ProjectionOutcome expected{/*ids_distinct=*/true,
                                   /*uuid_lookups_match=*/true,
                                   /*extension_lookups_match=*/true,
                                   /*contents_lookups_match=*/true};
  EXPECT_EQ(first_profile_first, expected);
  EXPECT_EQ(second_profile_first, expected);
}

TEST_F(ExtensionTopologyTest, WindowAndTabIdsAreStableAcrossEmitsAndReorders) {
  const SpaceUuid space = NewSpaceUuid();
  content::WebContents* first = CreateWebContents();
  content::WebContents* second = CreateWebContents();
  DerivedWindowState& state = AddSpaceForTesting(space);
  AddTab(state, first);
  AddTab(state, second);
  state.active_index = 0;
  topology_->EmitDiffs();

  const std::optional<LogicalWindowSnapshot> window =
      topology_->WindowForSpaceAndProfile(space, &profile_);
  ASSERT_TRUE(window);
  ASSERT_EQ(window->tabs.size(), 2u);
  EXPECT_EQ(window->space_id, space);
  const LogicalWindowId window_id = window->id;
  const ExtensionTabId first_id = window->tabs[0];
  const ExtensionTabId second_id = window->tabs[1];
  EXPECT_NE(first_id, second_id);
  EXPECT_EQ(window->active_tab, first_id);

  // Same durable identity through every lookup path.
  ASSERT_TRUE(topology_->TabForContents(first));
  EXPECT_EQ(topology_->TabForContents(first)->extension_tab_id, first_id);
  EXPECT_EQ(topology_->TabForContents(first)->space_id, space);
  ASSERT_TRUE(topology_->TabByExtensionId(first_id));
  EXPECT_EQ(topology_->TabByExtensionId(first_id)->contents.get(), first);
  EXPECT_EQ(topology_->WindowsForProfile(&profile_).size(), 1u);
  EXPECT_TRUE(topology_->WindowsForProfile(&other_profile_).empty());
  ASSERT_TRUE(topology_->WindowById(window_id));

  // Reorder in the authoritative (fake) host model; ids must not change.
  std::swap(state.tabs[0], state.tabs[1]);
  state.active_index = 1;  // Still `first`.
  topology_->EmitDiffs();

  const std::vector<LogicalTabSnapshot> tabs =
      topology_->TabsForWindow(window_id);
  ASSERT_EQ(tabs.size(), 2u);
  EXPECT_EQ(tabs[0].extension_tab_id, second_id);
  EXPECT_EQ(tabs[1].extension_tab_id, first_id);
  EXPECT_EQ(tabs[0].index, 0u);
  EXPECT_EQ(tabs[1].index, 1u);
  EXPECT_TRUE(tabs[1].active);
  EXPECT_EQ(topology_->WindowForSpaceAndProfile(space, &profile_)->id,
            window_id);
}

TEST_F(ExtensionTopologyTest, CommittedChangeEmitsOneLogicalBatch) {
  const SpaceUuid space = NewSpaceUuid();
  content::WebContents* first = CreateWebContents();
  DerivedWindowState& state = AddSpaceForTesting(space);
  AddTab(state, first);
  state.active_index = 0;
  state.focused = true;
  topology_->EmitDiffs();

  // Initial projection: one batch with created window/tab, activation, focus.
  ASSERT_EQ(event_batches_.size(), 1u);
  EXPECT_EQ(CountEvents(Kind::kWindowCreated), 1u);
  EXPECT_EQ(CountEvents(Kind::kTabCreated), 1u);
  EXPECT_EQ(CountEvents(Kind::kTabActivated), 1u);
  EXPECT_EQ(CountEvents(Kind::kWindowPresentationChanged), 1u);
  ASSERT_EQ(event_batches_[0][0].kind, Kind::kWindowCreated);

  // No authoritative change: no batch.
  event_batches_.clear();
  topology_->EmitDiffs();
  EXPECT_TRUE(event_batches_.empty());

  // New tab in the host model -> exactly one batch, one created event.
  content::WebContents* second = CreateWebContents();
  AddTab(state, second);
  topology_->EmitDiffs();
  ASSERT_EQ(event_batches_.size(), 1u);
  ASSERT_EQ(event_batches_[0].size(), 1u);
  EXPECT_EQ(event_batches_[0][0].kind, Kind::kTabCreated);
  ASSERT_TRUE(event_batches_[0][0].tab);
  EXPECT_EQ(event_batches_[0][0].tab->index, 1u);

  // Reorder -> one batch containing the logical move with previous index.
  event_batches_.clear();
  std::swap(state.tabs[0], state.tabs[1]);
  state.active_index = 1;
  topology_->EmitDiffs();
  ASSERT_EQ(event_batches_.size(), 1u);
  EXPECT_EQ(CountEvents(Kind::kTabMoved), 2u);
  const ExtensionTopologyEvent* moved = FindEvent(Kind::kTabMoved);
  ASSERT_TRUE(moved);
  ASSERT_TRUE(moved->previous_index);

  // Pin -> one batch, one kTabUpdated{kPinned}.
  event_batches_.clear();
  state.tabs[0].pinned = true;
  topology_->EmitDiffs();
  ASSERT_EQ(event_batches_.size(), 1u);
  ASSERT_EQ(event_batches_[0].size(), 1u);
  EXPECT_EQ(event_batches_[0][0].kind, Kind::kTabUpdated);
  EXPECT_EQ(event_batches_[0][0].tab_changes,
            std::vector<LogicalTabChange>{LogicalTabChange::kPinned});

  // Activate the other tab (the host model's active follows the focused
  // viewport) -> activation plus its highlight update.
  event_batches_.clear();
  state.active_index = 0;
  topology_->EmitDiffs();
  ASSERT_EQ(event_batches_.size(), 1u);
  EXPECT_EQ(CountEvents(Kind::kTabActivated), 1u);

  // Focus loss -> presentation change only.
  event_batches_.clear();
  state.focused = false;
  topology_->EmitDiffs();
  ASSERT_EQ(event_batches_.size(), 1u);
  ASSERT_EQ(event_batches_[0].size(), 1u);
  EXPECT_EQ(event_batches_[0][0].kind, Kind::kWindowPresentationChanged);
  EXPECT_EQ(event_batches_[0][0].window_changes,
            std::vector<LogicalWindowChange>{LogicalWindowChange::kFocused});
  ASSERT_TRUE(event_batches_[0][0].window);
  EXPECT_FALSE(event_batches_[0][0].window->focused);
}

TEST_F(ExtensionTopologyTest,
       FavoriteTransactionSuppressesIntermediateAndEmitsOneNetDiff) {
  const SpaceUuid space = NewSpaceUuid();
  content::WebContents* promoted = CreateWebContents();
  content::WebContents* other = CreateWebContents();
  DerivedWindowState& state = AddSpaceForTesting(space);
  AddTab(state, promoted);
  AddTab(state, other);
  state.active_index = 0;
  topology_->EmitDiffs();
  event_batches_.clear();

  topology_->BeginEmitSuppression();
  topology_->BeginEmitSuppression();
  // Live promotion first removes the instance from the space host. The
  // committed favorite projection then appends that same instance last and
  // keeps it active. Neither half-applied shape may escape.
  state.tabs.erase(state.tabs.begin());
  state.active_index = 0;
  topology_->EmitDiffs();
  EXPECT_TRUE(event_batches_.empty());

  AddTab(state, promoted);
  state.active_index = 1;
  topology_->EmitDiffs();
  topology_->EndEmitSuppression();
  EXPECT_TRUE(event_batches_.empty());
  topology_->EndEmitSuppression();

  // One terminal batch, diffed directly from the pre-transaction order to
  // the committed order. No removal/recreation churn from the intermediate
  // host move is visible.
  ASSERT_EQ(event_batches_.size(), 1u);
  EXPECT_EQ(CountEvents(Kind::kTabRemoved), 0u);
  EXPECT_EQ(CountEvents(Kind::kTabCreated), 0u);
  EXPECT_GE(CountEvents(Kind::kTabMoved), 1u);
}

TEST_F(ExtensionTopologyTest,
       FavoriteTransactionRollbackEmitsNoExtensionEvents) {
  const SpaceUuid space = NewSpaceUuid();
  content::WebContents* promoted = CreateWebContents();
  content::WebContents* other = CreateWebContents();
  DerivedWindowState& state = AddSpaceForTesting(space);
  AddTab(state, promoted);
  AddTab(state, other);
  state.active_index = 0;
  topology_->EmitDiffs();
  event_batches_.clear();

  topology_->BeginEmitSuppression();
  // The live move succeeds, then MoveBookmarkRow fails and the coordinator
  // replays its exact undo receipt before ending the barrier.
  state.tabs.erase(state.tabs.begin());
  state.active_index = 0;
  topology_->EmitDiffs();
  DerivedTabFacts restored;
  restored.contents = promoted;
  state.tabs.insert(state.tabs.begin(), std::move(restored));
  state.active_index = 0;
  topology_->EmitDiffs();
  topology_->EndEmitSuppression();

  EXPECT_TRUE(event_batches_.empty());
}

TEST_F(ExtensionTopologyTest,
       RolledBackSplitTransactionEmitsNoExtensionEvents) {
  const SpaceUuid space = NewSpaceUuid();
  content::WebContents* first = CreateWebContents();
  content::WebContents* second = CreateWebContents();
  DerivedWindowState& state = AddSpaceForTesting(space);
  AddTab(state, first);
  AddTab(state, second);
  state.active_index = 0;
  topology_->EmitDiffs();
  event_batches_.clear();

  topology_->BeginEmitSuppression();
  std::swap(state.tabs[0], state.tabs[1]);
  state.tabs[0].split_id = 17;
  state.tabs[1].split_id = 17;
  topology_->EmitDiffs();
  EXPECT_TRUE(event_batches_.empty());

  state.tabs[0].split_id.reset();
  state.tabs[1].split_id.reset();
  std::swap(state.tabs[0], state.tabs[1]);
  topology_->EmitDiffs();
  topology_->EndEmitSuppression();

  EXPECT_TRUE(event_batches_.empty());
}

TEST_F(ExtensionTopologyTest, ProfileRebindAllocatesFreshWindowId) {
  const SpaceUuid space = NewSpaceUuid();
  content::WebContents* contents = CreateWebContents();
  DerivedWindowState& state = AddSpaceForTesting(space);
  AddTab(state, contents);
  state.active_index = 0;
  topology_->EmitDiffs();

  const LogicalWindowId old_id =
      topology_->WindowForSpaceAndProfile(space, &profile_)->id;
  event_batches_.clear();

  // The space rebinds to another profile (host retired and recreated under
  // the new profile): the derived window swaps profile and contents
  // wholesale, and no profile's event stream may observe one window id
  // spanning two profiles.
  content::WebContents* other_contents = CreateWebContents(&other_profile_);
  state.profile = &other_profile_;
  state.tabs.clear();
  AddTab(state, other_contents);
  state.active_index = 0;
  topology_->EmitDiffs();

  const std::optional<LogicalWindowSnapshot> new_window =
      topology_->WindowForSpaceAndProfile(space, &other_profile_);
  ASSERT_TRUE(new_window);
  EXPECT_NE(new_window->id, old_id);
  EXPECT_FALSE(topology_->WindowById(old_id));
  EXPECT_FALSE(topology_->WindowForSpaceAndProfile(space, &profile_));

  // One batch: the old profile's window retires, the new one appears.
  ASSERT_EQ(event_batches_.size(), 1u);
  EXPECT_EQ(CountEvents(Kind::kWindowRemoved), 1u);
  EXPECT_EQ(CountEvents(Kind::kWindowCreated), 1u);
  EXPECT_EQ(CountEvents(Kind::kTabRemoved), 1u);
  EXPECT_EQ(CountEvents(Kind::kTabCreated), 1u);
  const ExtensionTopologyEvent* removed = FindEvent(Kind::kWindowRemoved);
  ASSERT_TRUE(removed);
  ASSERT_TRUE(removed->window);
  EXPECT_EQ(removed->window->id, old_id);
  EXPECT_EQ(removed->window->profile.get(), &profile_);
  const ExtensionTopologyEvent* created = FindEvent(Kind::kWindowCreated);
  ASSERT_TRUE(created);
  EXPECT_EQ(created->window->profile.get(), &other_profile_);
}

TEST_F(ExtensionTopologyTest, EventSinkMayQueryAndReenterEmit) {
  const SpaceUuid space = NewSpaceUuid();
  content::WebContents* contents = CreateWebContents();
  DerivedWindowState& state = AddSpaceForTesting(space);

  bool queried_committed_tab = false;
  bool did_reenter = false;
  topology_->SetEventSink(base::BindRepeating(
      [](ExtensionTopology* topology, FakeProjectionSource* source,
         const SpaceUuid* space,
         std::vector<ExtensionTopology::EventBatch>* batches,
         bool* queried_committed_tab, bool* did_reenter,
         ExtensionTopology::EventBatch batch) {
        std::optional<ExtensionTabId> created_tab;
        for (const auto& event : batch) {
          if (event.kind == Kind::kTabCreated && event.tab) {
            created_tab = event.tab->extension_tab_id;
          }
        }
        batches->push_back(std::move(batch));
        if (!created_tab || *did_reenter) {
          return;
        }
        *did_reenter = true;
        // The emitted batch reflects the already-overwritten cache: the tab
        // is queryable from inside the sink.
        auto snapshot = topology->TabByExtensionId(*created_tab);
        *queried_committed_tab = snapshot && snapshot->contents;
        // Mutate the authority (fake host model) and re-enter the emitter.
        source->Upsert(*space).tabs[0].pinned = true;
        topology->EmitDiffs();
      },
      topology_.get(), &source_, &space, &event_batches_,
      &queried_committed_tab, &did_reenter));

  AddTab(state, contents);
  state.active_index = 0;
  topology_->EmitDiffs();

  EXPECT_TRUE(did_reenter);
  EXPECT_TRUE(queried_committed_tab);
  ASSERT_EQ(event_batches_.size(), 2u);
  ASSERT_EQ(event_batches_[1].size(), 1u);
  EXPECT_EQ(event_batches_[1][0].kind, Kind::kTabUpdated);
  EXPECT_EQ(event_batches_[1][0].tab_changes,
            std::vector<LogicalTabChange>{LogicalTabChange::kPinned});
  ASSERT_TRUE(topology_->TabForContents(contents));
  EXPECT_TRUE(topology_->TabForContents(contents)->pinned);
}

// A discard replaces the WebContents under one logical tab. Extensions must
// see the same tab: same id, and neither half of a remove/create pair.
TEST_F(ExtensionTopologyTest, DiscardKeepsExtensionTabIdAndEmitsNoTabEvents) {
  const SpaceUuid space = NewSpaceUuid();
  std::unique_ptr<content::WebContents> old_contents =
      CreateOwnedWebContents();
  const base::Uuid durable_id = TangentTabId::GetOrCreate(old_contents.get());
  DerivedWindowState& state = AddSpaceForTesting(space);
  AddTab(state, old_contents.get());
  state.active_index = 0;
  topology_->EmitDiffs();
  const std::optional<LogicalTabSnapshot> before =
      topology_->TabForContents(old_contents.get());
  ASSERT_TRUE(before);
  event_batches_.clear();

  content::WebContents* replacement = CreateWebContents();
  old_contents->AboutToBeDiscarded(replacement);
  ASSERT_NE(TangentTabId::Get(replacement), nullptr);
  EXPECT_EQ(*TangentTabId::Get(replacement), durable_id);
  state.tabs[0].contents = replacement;
  old_contents.reset();
  base::RunLoop().RunUntilIdle();
  topology_->EmitDiffs();

  const std::optional<LogicalTabSnapshot> after =
      topology_->TabForContents(replacement);
  ASSERT_TRUE(after);
  EXPECT_EQ(after->extension_tab_id, before->extension_tab_id);
  EXPECT_EQ(CountEvents(Kind::kTabRemoved), 0u);
  EXPECT_EQ(CountEvents(Kind::kTabCreated), 0u);
}

// In-place discard (kWebContentsDiscard) names the same contents.
TEST_F(ExtensionTopologyTest, InPlaceDiscardLeavesTheIndexAlone) {
  const SpaceUuid space = NewSpaceUuid();
  content::WebContents* contents = CreateWebContents();
  const base::Uuid durable_id = TangentTabId::GetOrCreate(contents);
  DerivedWindowState& state = AddSpaceForTesting(space);
  AddTab(state, contents);
  state.active_index = 0;
  topology_->EmitDiffs();
  const std::optional<LogicalTabSnapshot> before =
      topology_->TabForContents(contents);
  ASSERT_TRUE(before);
  event_batches_.clear();

  contents->AboutToBeDiscarded(contents);
  topology_->EmitDiffs();

  ASSERT_NE(TangentTabId::Get(contents), nullptr);
  EXPECT_EQ(*TangentTabId::Get(contents), durable_id);
  const std::optional<LogicalTabSnapshot> after =
      topology_->TabForContents(contents);
  ASSERT_TRUE(after);
  EXPECT_EQ(after->extension_tab_id, before->extension_tab_id);
  EXPECT_EQ(CountTabEvents(), 0u);
}

// The trap in migrating early: the old contents is still alive after the
// first hook. A GetOrCreate on it must return the durable id. If it minted a
// fresh one, the kReplaced fallback would promote that over the real identity.
TEST_F(ExtensionTopologyTest, ReleasedCarrierCannotMintACompetingIdentity) {
  std::unique_ptr<content::WebContents> old_contents =
      CreateOwnedWebContents();
  const base::Uuid durable_id = TangentTabId::GetOrCreate(old_contents.get());
  content::WebContents* replacement = CreateWebContents();

  old_contents->AboutToBeDiscarded(replacement);
  EXPECT_EQ(TangentTabId::Get(old_contents.get()), nullptr);
  EXPECT_EQ(TangentTabId::GetOrCreate(old_contents.get()), durable_id);
  EXPECT_FALSE(TangentTabId::Restore(old_contents.get(), durable_id));

  // The kReplaced fallback after the first hook: a successful no-op.
  EXPECT_TRUE(TangentTabId::Migrate(old_contents.get(), replacement));
  ASSERT_NE(TangentTabId::Get(replacement), nullptr);
  EXPECT_EQ(*TangentTabId::Get(replacement), durable_id);
  EXPECT_EQ(TangentTabId::FindLive(ProfileRuntimeKey(&profile_), durable_id),
            replacement);

  // The released carrier's death must not unregister the live one.
  old_contents.reset();
  EXPECT_EQ(TangentTabId::FindLive(ProfileRuntimeKey(&profile_), durable_id),
            replacement);
}

TEST_F(ExtensionTopologyTest, DestroyedWebContentsRetiresIndexAndEmitsRemoval) {
  const SpaceUuid space = NewSpaceUuid();
  std::unique_ptr<content::WebContents> doomed = CreateOwnedWebContents();
  content::WebContents* doomed_address = doomed.get();
  content::WebContents* survivor = CreateWebContents();
  DerivedWindowState& state = AddSpaceForTesting(space);
  AddTab(state, doomed.get());
  AddTab(state, survivor);
  state.active_index = 1;
  topology_->EmitDiffs();

  ASSERT_TRUE(topology_->TabForContents(doomed_address));
  const ExtensionTabId doomed_id =
      topology_->TabForContents(doomed_address)->extension_tab_id;
  event_batches_.clear();

  // The authoritative model drops the tab, then the contents dies without any
  // observed model event in between: destruction itself must retire the id
  // and emit the removal diff synchronously.
  state.tabs.erase(state.tabs.begin());
  state.active_index = 0;
  doomed.reset();

  ASSERT_EQ(event_batches_.size(), 1u);
  EXPECT_EQ(CountEvents(Kind::kTabRemoved), 1u);
  const ExtensionTopologyEvent* removed = FindEvent(Kind::kTabRemoved);
  ASSERT_TRUE(removed->tab);
  EXPECT_EQ(removed->tab->extension_tab_id, doomed_id);
  EXPECT_FALSE(topology_->TabForContents(doomed_address));
  EXPECT_FALSE(topology_->TabByExtensionId(doomed_id));
  ASSERT_TRUE(topology_->TabForContents(survivor));
  EXPECT_EQ(topology_->TabForContents(survivor)->index, 0u);
  task_environment_.RunUntilIdle();
}

TEST_F(ExtensionTopologyTest, ProfileDestructionRetiresLogicalWindows) {
  auto profile = std::make_unique<TestingProfile>(
      base::CreateUniqueTempDirectoryScopedToTest());
  const SpaceUuid space = NewSpaceUuid();
  AddSpaceForTesting(space, profile.get());
  topology_->EmitDiffs();

  const std::optional<LogicalWindowSnapshot> window =
      topology_->WindowForSpaceAndProfile(space, profile.get());
  ASSERT_TRUE(window);
  const LogicalWindowId window_id = window->id;
  event_batches_.clear();

  // Mirror production teardown order: the dying profile's space host stops
  // deriving, then the profile is destroyed. Retirement must come from the
  // profile observation, before keyed services shut down.
  source_.Remove(space);
  profile.reset();

  ASSERT_EQ(event_batches_.size(), 1u);
  ASSERT_EQ(event_batches_[0].size(), 1u);
  EXPECT_EQ(event_batches_[0][0].kind, Kind::kWindowRemoved);
  ASSERT_TRUE(event_batches_[0][0].window);
  EXPECT_EQ(event_batches_[0][0].window->id, window_id);
  EXPECT_FALSE(topology_->WindowById(window_id));
}

TEST_F(ExtensionTopologyTest, SpaceHostRetirementEmitsWindowRemoval) {
  const SpaceUuid space = NewSpaceUuid();
  content::WebContents* contents = CreateWebContents();
  DerivedWindowState& state = AddSpaceForTesting(space);
  AddTab(state, contents);
  state.active_index = 0;
  topology_->EmitDiffs();
  const LogicalWindowId window_id =
      topology_->WindowForSpaceAndProfile(space, &profile_)->id;
  const ExtensionTabId stable_tab_id =
      topology_->TabForContents(contents)->extension_tab_id;
  event_batches_.clear();

  // The space's host retires (space removal / rebind): the space leaves
  // enumeration and the next emit retires the window. NOTE window = Space:
  // viewport teardown never does this — only host lifetime does.
  source_.Remove(space);
  topology_->EmitDiffs();

  ASSERT_EQ(event_batches_.size(), 1u);
  ASSERT_EQ(event_batches_[0].size(), 2u);
  EXPECT_EQ(event_batches_[0][0].kind, Kind::kTabRemoved);
  EXPECT_TRUE(event_batches_[0][0].window_closing);
  EXPECT_EQ(event_batches_[0][1].kind, Kind::kWindowRemoved);
  EXPECT_FALSE(topology_->WindowById(window_id));

  // The durable extension tab id survives while its contents lives: host
  // re-creation re-projects the SAME extension tab id under a fresh window
  // id (windows.onCreated for the revived space).
  DerivedWindowState& revived = AddSpaceForTesting(space);
  AddTab(revived, contents);
  revived.active_index = 0;
  topology_->EmitDiffs();
  const std::optional<LogicalWindowSnapshot> new_window =
      topology_->WindowForSpaceAndProfile(space, &profile_);
  ASSERT_TRUE(new_window);
  EXPECT_NE(new_window->id, window_id);
  ASSERT_TRUE(topology_->TabForContents(contents));
  EXPECT_EQ(topology_->TabForContents(contents)->window_id, new_window->id);
  EXPECT_EQ(topology_->TabForContents(contents)->extension_tab_id,
            stable_tab_id);
}

TEST_F(ExtensionTopologyTest, CrossSpaceMoveEmitsDetachAttach) {
  const SpaceUuid first_space = NewSpaceUuid();
  const SpaceUuid second_space = NewSpaceUuid();
  content::WebContents* moved = CreateWebContents();
  content::WebContents* stays = CreateWebContents();
  content::WebContents* target_tab = CreateWebContents();
  DerivedWindowState& first_state = AddSpaceForTesting(first_space);
  AddTab(first_state, moved);
  AddTab(first_state, stays);
  first_state.active_index = 1;
  DerivedWindowState& second_state = AddSpaceForTesting(second_space);
  AddTab(second_state, target_tab);
  second_state.active_index = 0;
  topology_->EmitDiffs();

  const LogicalWindowId first_window =
      topology_->WindowForSpaceAndProfile(first_space, &profile_)->id;
  const LogicalWindowId second_window =
      topology_->WindowForSpaceAndProfile(second_space, &profile_)->id;
  const ExtensionTabId moved_id =
      topology_->TabForContents(moved)->extension_tab_id;
  event_batches_.clear();

  // The explicit cross-space host-to-host move (the ONLY way a tab changes
  // windowId under window = Space) lands the tab in the other space's host; one
  // diff describes it as detach + attach with the stable id.
  first_state.tabs.erase(first_state.tabs.begin());
  first_state.active_index = 0;
  AddTab(second_state, moved);
  topology_->EmitDiffs();

  ASSERT_EQ(event_batches_.size(), 1u);
  EXPECT_EQ(CountEvents(Kind::kTabRemoved), 0u);
  EXPECT_EQ(CountEvents(Kind::kTabCreated), 0u);
  const ExtensionTopologyEvent* detached = FindEvent(Kind::kTabDetached);
  const ExtensionTopologyEvent* attached = FindEvent(Kind::kTabAttached);
  ASSERT_TRUE(detached);
  ASSERT_TRUE(attached);
  EXPECT_EQ(detached->tab->extension_tab_id, moved_id);
  EXPECT_EQ(detached->previous_window_id, first_window);
  EXPECT_EQ(detached->previous_index, 0u);
  EXPECT_EQ(attached->tab->window_id, second_window);
  EXPECT_EQ(attached->tab->index, 1u);
  EXPECT_EQ(topology_->TabForContents(moved)->window_id, second_window);
  EXPECT_EQ(topology_->TabForContents(moved)->space_id, second_space);
}

TEST_F(ExtensionTopologyTest,
       CrossSpaceMoveObserverSequenceNeverPublishesBetweenHosts) {
  const SpaceUuid first_space = NewSpaceUuid();
  const SpaceUuid second_space = NewSpaceUuid();
  content::WebContents* moved = CreateWebContents();
  DerivedWindowState& first_state = AddSpaceForTesting(first_space);
  AddTab(first_state, moved);
  first_state.active_index = 0;
  DerivedWindowState& second_state = AddSpaceForTesting(second_space);
  topology_->EmitDiffs();
  event_batches_.clear();

  // TabListBridge detaches and inserts synchronously, but each host observer
  // currently asks for a diff. No extension observer may see the transaction's
  // between-host state: stable identity requires one detached/attached batch.
  // ExtensionTopologyMutationBarrier brackets the process topology; this
  // test owns its own, so it brackets that one the same way.
  topology_->BeginEmitSuppression();
  first_state.tabs.clear();
  first_state.active_index.reset();
  topology_->EmitDiffs();
  AddTab(second_state, moved);
  second_state.active_index = 0;
  topology_->EmitDiffs();
  topology_->EndEmitSuppression();

  ASSERT_EQ(event_batches_.size(), 1u);
  EXPECT_EQ(CountEvents(Kind::kTabRemoved), 0u);
  EXPECT_EQ(CountEvents(Kind::kTabCreated), 0u);
  EXPECT_EQ(CountEvents(Kind::kTabDetached), 1u);
  EXPECT_EQ(CountEvents(Kind::kTabAttached), 1u);
}

TEST_F(ExtensionTopologyTest, OpenerResolvesInWindowAndClearsOnRemoval) {
  const SpaceUuid space = NewSpaceUuid();
  content::WebContents* opener = CreateWebContents();
  content::WebContents* child = CreateWebContents();
  DerivedWindowState& state = AddSpaceForTesting(space);
  AddTab(state, opener);
  AddTab(state, child);
  state.tabs[1].opener_contents = opener;
  state.active_index = 0;
  topology_->EmitDiffs();

  const ExtensionTabId opener_id =
      topology_->TabForContents(opener)->extension_tab_id;
  ASSERT_TRUE(topology_->TabForContents(child));
  EXPECT_EQ(topology_->TabForContents(child)->opener_tab_id, opener_id);
  event_batches_.clear();

  // The opener leaves the window. Even with a stale opener pointer in the
  // derived facts, the projection must not resolve a cross-window opener;
  // the diff reports removal plus the opener clearing.
  state.tabs.erase(state.tabs.begin());
  state.active_index = 0;
  topology_->EmitDiffs();

  ASSERT_EQ(event_batches_.size(), 1u);
  EXPECT_EQ(CountEvents(Kind::kTabRemoved), 1u);
  const ExtensionTopologyEvent* updated = FindEvent(Kind::kTabUpdated);
  ASSERT_TRUE(updated);
  EXPECT_TRUE(std::ranges::find(updated->tab_changes,
                                LogicalTabChange::kOpener) !=
              updated->tab_changes.end());
  EXPECT_FALSE(topology_->TabForContents(child)->opener_tab_id);
}

TEST_F(ExtensionTopologyTest, SameSpaceViewportsProjectOneLogicalWindow) {
  // Window = Space: two OS windows displaying one space are ONE logical
  // extension window with ONE windowId and ONE active tab — the host's active,
  // which follows the focused viewport. Viewports do not exist at the
  // projection seam, so multi-viewport display cannot even be expressed as a
  // second window: the space derives exactly once.
  const SpaceUuid space = NewSpaceUuid();
  content::WebContents* first_tab = CreateWebContents();
  content::WebContents* second_tab = CreateWebContents();

  DerivedWindowState& state = AddSpaceForTesting(space);
  AddTab(state, first_tab);
  AddTab(state, second_tab);
  state.active_index = 0;
  state.focused = true;  // Some viewport committed to the space is focused.
  topology_->EmitDiffs();

  // Exactly one logical window exists for the profile — and it is the
  // space's.
  const std::vector<LogicalWindowSnapshot> windows =
      topology_->WindowsForProfile(&profile_);
  ASSERT_EQ(windows.size(), 1u);
  EXPECT_EQ(windows[0].space_id, space);
  EXPECT_EQ(CountEvents(Kind::kWindowCreated), 1u);

  // Both tabs carry that single windowId; active is the host's active tab.
  const std::optional<LogicalWindowSnapshot> window =
      topology_->WindowForSpaceAndProfile(space, &profile_);
  ASSERT_TRUE(window);
  ASSERT_EQ(window->tabs.size(), 2u);
  EXPECT_EQ(window->active_tab, window->tabs[0]);
  EXPECT_EQ(topology_->TabForContents(first_tab)->window_id, window->id);
  EXPECT_EQ(topology_->TabForContents(second_tab)->window_id, window->id);
  const std::vector<LogicalTabSnapshot> tabs =
      topology_->TabsForWindow(window->id);
  ASSERT_EQ(tabs.size(), 2u);
  EXPECT_TRUE(tabs[0].active);
  EXPECT_FALSE(tabs[1].active);
}

TEST_F(ExtensionTopologyTest, FocusFlipBetweenSameSpaceViewportsEmitsNothing) {
  // A focus flip between two viewports committed to the SAME space changes no
  // projected fact: the window stays focused, tabs never move (focus NEVER
  // moves tabs), and the host's active tab is untouched. The topology must emit
  // NO batch at all.
  const SpaceUuid space = NewSpaceUuid();
  content::WebContents* contents = CreateWebContents();
  DerivedWindowState& state = AddSpaceForTesting(space);
  AddTab(state, contents);
  state.active_index = 0;
  state.focused = true;
  topology_->EmitDiffs();
  event_batches_.clear();

  // OS focus moves from one committed viewport of the space to another: the
  // derived state is IDENTICAL (focused stays true; membership, order, and
  // active are the host's). Re-deriving must be a no-op.
  topology_->EmitDiffs();
  EXPECT_TRUE(event_batches_.empty());
}

TEST_F(ExtensionTopologyTest, CrossSpaceFocusFlipEmitsOnlyWindowMetadata) {
  // Focus moving between viewports committed to DIFFERENT spaces is window
  // METADATA only: focus loss then gain, no tab events of any kind.
  const SpaceUuid first_space = NewSpaceUuid();
  const SpaceUuid second_space = NewSpaceUuid();
  content::WebContents* first_tab = CreateWebContents();
  content::WebContents* second_tab = CreateWebContents();
  DerivedWindowState& first_state = AddSpaceForTesting(first_space);
  AddTab(first_state, first_tab);
  first_state.active_index = 0;
  first_state.focused = true;
  DerivedWindowState& second_state = AddSpaceForTesting(second_space);
  AddTab(second_state, second_tab);
  second_state.active_index = 0;
  second_state.focused = false;
  topology_->EmitDiffs();
  event_batches_.clear();

  first_state.focused = false;
  second_state.focused = true;
  topology_->EmitDiffs();

  ASSERT_EQ(event_batches_.size(), 1u);
  ASSERT_EQ(event_batches_[0].size(), 2u);
  EXPECT_EQ(CountTabEvents(), 0u);
  // Losses before gains: the visible sequence ends on the focused window.
  EXPECT_EQ(event_batches_[0][0].kind, Kind::kWindowPresentationChanged);
  EXPECT_FALSE(event_batches_[0][0].window->focused);
  EXPECT_EQ(event_batches_[0][1].kind, Kind::kWindowPresentationChanged);
  EXPECT_TRUE(event_batches_[0][1].window->focused);
  EXPECT_EQ(event_batches_[0][1].window->space_id, second_space);
}

TEST_F(ExtensionTopologyTest, BackgroundSpaceStillEnumeratesUnfocused) {
  // A space with no committed viewport is still a real logical window (its host
  // and tabs exist; docs/tab-model.md): enumerable with focused=false,
  // queryable by id, and its host-model mutations still emit logical events
  // (e.g. a background-space tabs.create).
  const SpaceUuid space = NewSpaceUuid();
  content::WebContents* contents = CreateWebContents();
  DerivedWindowState& state = AddSpaceForTesting(space);
  AddTab(state, contents);
  state.active_index = 0;
  state.focused = false;
  topology_->EmitDiffs();

  const std::vector<LogicalWindowSnapshot> windows =
      topology_->WindowsForProfile(&profile_);
  ASSERT_EQ(windows.size(), 1u);
  EXPECT_FALSE(windows[0].focused);
  ASSERT_TRUE(topology_->WindowById(windows[0].id));
  EXPECT_EQ(CountEvents(Kind::kWindowPresentationChanged), 0u);

  // Mutating the background host still projects.
  event_batches_.clear();
  content::WebContents* created = CreateWebContents();
  AddTab(state, created);
  topology_->EmitDiffs();
  ASSERT_EQ(event_batches_.size(), 1u);
  EXPECT_EQ(CountEvents(Kind::kTabCreated), 1u);
  EXPECT_EQ(topology_->TabForContents(created)->window_id, windows[0].id);
}

TEST_F(ExtensionTopologyTest, DisplayedFavoriteAppendsAsActiveTab) {
  // The displayed favorite, per space (docs/extension-model.md): while a
  // viewport committed to the space displays a FAVORITE, the production adapter
  // derives the space's logical window as the host's tabs PLUS the displayed
  // instance appended LAST, with active = it. This exercises the topology side
  // of that contract: the appended tab gets a stable extension id, is the
  // window's active tab, and deactivating it (space-tab selection removes the
  // appended entry) diffs cleanly back.
  const SpaceUuid space = NewSpaceUuid();
  content::WebContents* host_tab = CreateWebContents();
  content::WebContents* favorite_instance = CreateWebContents();

  DerivedWindowState& state = AddSpaceForTesting(space);
  AddTab(state, host_tab);
  state.active_index = 0;
  topology_->EmitDiffs();
  const std::optional<LogicalWindowSnapshot> before =
      topology_->WindowForSpaceAndProfile(space, &profile_);
  ASSERT_TRUE(before);
  ASSERT_EQ(before->tabs.size(), 1u);

  // The favorite becomes the displayed tab: appended last, active.
  AddTab(state, favorite_instance);
  state.tabs.back().is_favorite = true;
  state.active_index = 1;
  topology_->EmitDiffs();

  const std::optional<LogicalWindowSnapshot> with_favorite =
      topology_->WindowForSpaceAndProfile(space, &profile_);
  ASSERT_TRUE(with_favorite);
  ASSERT_EQ(with_favorite->tabs.size(), 2u);
  EXPECT_EQ(with_favorite->id, before->id);
  const std::optional<LogicalTabSnapshot> favorite_tab =
      topology_->TabForContents(favorite_instance);
  ASSERT_TRUE(favorite_tab);
  EXPECT_EQ(with_favorite->tabs[1], favorite_tab->extension_tab_id);
  EXPECT_EQ(with_favorite->active_tab, favorite_tab->extension_tab_id);
  EXPECT_EQ(favorite_tab->index, 1u);
  EXPECT_TRUE(favorite_tab->active);
  // The appended favorite's physical owner is the favorites host: every
  // topology edit is refused, only activation, close and discard pass.
  std::string topology_error;
  for (const TabListMutation mutation :
       {TabListMutation::kDuplicateTab, TabListMutation::kMoveTab,
        TabListMutation::kAddTabsToGroup, TabListMutation::kUngroup,
        TabListMutation::kPinTab, TabListMutation::kHighlightMany}) {
    topology_error.clear();
    EXPECT_TRUE(TangentExtensionApi::IsRejectedTopologyMutation(
        *favorite_tab, mutation, /*tab_is_displayed=*/true, &topology_error));
    EXPECT_FALSE(topology_error.empty());
  }
  const std::optional<LogicalTabSnapshot> space_tab =
      topology_->TabForContents(host_tab);
  ASSERT_TRUE(space_tab);
  EXPECT_FALSE(TangentExtensionApi::IsRejectedTopologyMutation(
      *space_tab, TabListMutation::kMoveTab, /*tab_is_displayed=*/false,
      &topology_error));
  EXPECT_GE(CountEvents(Kind::kTabCreated), 1u);
  EXPECT_GE(CountEvents(Kind::kTabActivated), 1u);

  // Selecting a space tab again removes the appended favorite from the
  // logical window; the host tab regains active with a clean diff.
  state.tabs.pop_back();
  state.active_index = 0;
  topology_->EmitDiffs();

  const std::optional<LogicalWindowSnapshot> after =
      topology_->WindowForSpaceAndProfile(space, &profile_);
  ASSERT_TRUE(after);
  ASSERT_EQ(after->tabs.size(), 1u);
  EXPECT_EQ(after->active_tab, after->tabs[0]);
  EXPECT_GE(CountEvents(Kind::kTabRemoved), 1u);
}

// The one classification every mutation of a Tangent logical Browser's tab list
// passes through. The table lists every TabListMutation for every owner; a new
// enum entry without a row here fails the size check.
TEST(TabListMutationClassificationTest, EveryMutationHasOneVerdictPerOwner) {
  using enum TabListMutation;
  constexpr TabListDisposition D = TabListDisposition::kDelegate;
  constexpr TabListDisposition T = TabListDisposition::kTranslate;
  constexpr TabListDisposition R = TabListDisposition::kRefuse;
  struct Row {
    TabListMutation mutation;
    TabListDisposition space;
    TabListDisposition space_displayed;
    TabListDisposition favorite;
  };
  constexpr Row kRows[] = {
      {kActivateTab, T, T, T},
      {kOpenBackgroundTab, D, D, R},
      {kOpenForegroundTab, T, T, R},
      {kSetOpenerForTab, D, D, R},
      {kInsertWebContents, R, R, R},
      {kDiscardTab, D, R, D},
      {kDuplicateTab, T, T, R},
      {kHighlightActiveOnly, T, T, T},
      {kHighlightMany, R, R, R},
      {kMoveTab, D, D, R},
      {kCloseTab, D, D, D},
      {kDetachWebContents, R, R, R},
      {kPinTab, D, D, R},
      {kUnpinTab, D, D, R},
      {kCreateTabGroup, R, R, R},
      {kSetTabGroupVisualData, R, R, R},
      {kAddTabsToGroup, R, R, R},
      {kUngroup, R, R, R},
      {kMoveGroupTo, R, R, R},
      {kMoveTabGroupToWindow, R, R, R},
      {kCreateSplit, R, R, R},
      {kUnsplit, R, R, R},
      {kMoveTabToWindow, T, T, R},
  };
  static_assert(std::size(kRows) ==
                static_cast<size_t>(TabListMutation::kMoveTabToWindow) + 1);
  for (size_t i = 0; i < std::size(kRows); ++i) {
    const Row& row = kRows[i];
    ASSERT_EQ(static_cast<size_t>(row.mutation), i) << "rows out of order";
    EXPECT_EQ(ClassifyTabListMutation(TabListOwner::kSpaceHost, row.mutation,
                                      /*tab_is_displayed=*/false)
                  .disposition,
              row.space)
        << i;
    EXPECT_EQ(ClassifyTabListMutation(TabListOwner::kSpaceHost, row.mutation,
                                      /*tab_is_displayed=*/true)
                  .disposition,
              row.space_displayed)
        << i;
    // A favorite is only extension-visible while displayed, except that a
    // discard of an undisplayed instance is a plain page-lifecycle edit.
    const bool favorite_displayed = row.mutation != kDiscardTab;
    EXPECT_EQ(ClassifyTabListMutation(TabListOwner::kFavoritesHost,
                                      row.mutation, favorite_displayed)
                  .disposition,
              row.favorite)
        << i;
    // A Peek belongs to the workspace Peek transaction: nothing passes.
    const TabListVerdict peek = ClassifyTabListMutation(
        TabListOwner::kPeekHost, row.mutation, /*tab_is_displayed=*/false);
    EXPECT_EQ(peek.disposition, R) << i;
    EXPECT_FALSE(peek.refusal.empty()) << i;
    for (const TabListOwner owner :
         {TabListOwner::kSpaceHost, TabListOwner::kFavoritesHost}) {
      for (const bool displayed : {false, true}) {
        const TabListVerdict verdict =
            ClassifyTabListMutation(owner, row.mutation, displayed);
        // A refusal always explains itself; nothing else carries one.
        EXPECT_EQ(verdict.disposition == R, !verdict.refusal.empty()) << i;
      }
    }
  }
}

// tabs.query and the tab list of a window hold the snapshot of each tab they
// report. Looking a tab up again derives the spaces again, for every tab.
TEST_F(ExtensionTopologyTest, TabListsDeriveNoSpacePerTab) {
  constexpr size_t kSpaces = 3;
  constexpr size_t kTabs = 5;
  for (size_t space = 0; space < kSpaces; ++space) {
    DerivedWindowState& state = AddSpaceForTesting(NewSpaceUuid());
    for (size_t tab = 0; tab < kTabs; ++tab) {
      content::WebContents* contents = CreateWebContents();
      content::WebContentsTester::For(contents)->SetLastCommittedURL(
          GURL("https://example.com/"));
      AddTab(state, contents);
    }
    state.tabs[0].pinned = true;
    state.tabs[1].group_id = 7;
    state.tabs[2].split_id = 8;
    state.tabs[2].highlighted = true;
    state.tabs[3].opener_contents = state.tabs[1].contents;
    // A displayed favorite is the last tab and the active one.
    state.tabs.back().is_favorite = true;
    state.active_index = kTabs - 1;
  }
  const scoped_refptr<const extensions::Extension> extension =
      extensions::ExtensionBuilder("Tab lister")
          .AddAPIPermission("tabs")
          .Build();

  ScopedCountingSource source(&source_);
  ExtensionTopology* topology = ExtensionTopology::GetInstance();

  // What one lookup per tab answers, in the order of the spaces.
  const std::vector<LogicalWindowSnapshot> windows =
      topology->WindowsForProfile(&profile_);
  ASSERT_EQ(windows.size(), kSpaces);
  base::ListValue all;
  base::ListValue active;
  std::vector<base::ListValue> by_window;
  for (const LogicalWindowSnapshot& window : windows) {
    base::ListValue& in_window = by_window.emplace_back();
    for (const LogicalTabSnapshot& tab : topology->TabsForWindow(window.id)) {
      const base::DictValue value =
          extensions::ExtensionTabUtil::CreateTabObject(
              tab.contents.get(),
              {extensions::ExtensionTabUtil::kDontScrubTab,
               extensions::ExtensionTabUtil::kDontScrubTab},
              extension.get())
              .ToValue();
      EXPECT_EQ(value.FindInt("id"), tab.extension_tab_id.value());
      EXPECT_EQ(value.FindInt("windowId"), window.id.value());
      EXPECT_EQ(value.FindInt("index"), static_cast<int>(in_window.size()));
      if (tab.active) {
        active.Append(value.Clone());
      }
      in_window.Append(value.Clone());
      all.Append(value.Clone());
    }
  }
  ASSERT_EQ(all.size(), kSpaces * kTabs);
  ASSERT_EQ(active.size(), kSpaces);

  const auto query = [&](const std::string& args) {
    auto function = base::MakeRefCounted<extensions::TabsQueryFunction>();
    function->set_extension(extension);
    std::optional<base::Value> result =
        extensions::api_test_utils::RunFunctionAndReturnSingleResult(
            function, args, &profile_);
    return result && result->is_list() ? std::move(*result).TakeList()
                                       : base::ListValue();
  };
  // Each space is derived once for its window and once for its tabs.
  source.TakeDerives();
  EXPECT_EQ(query("[{}]"), all);
  EXPECT_EQ(source.TakeDerives(), 2 * kSpaces);
  // A url filter also asks which fields the extension may read.
  EXPECT_EQ(query(R"([{"url": "https://example.com/*"}])"), all);
  EXPECT_EQ(source.TakeDerives(), 2 * kSpaces);
  EXPECT_EQ(query(R"([{"active": true}])"), active);
  EXPECT_EQ(source.TakeDerives(), 2 * kSpaces);

  // windows.get and windows.getAll with {populate: true}.
  for (size_t i = 0; i < kSpaces; ++i) {
    EXPECT_EQ(TangentExtensionApi::CreateTabList(
                  windows[i].id.value(), extension.get(),
                  extensions::mojom::ContextType::kUnspecified),
              by_window[i]);
    EXPECT_EQ(source.TakeDerives(), 1u);
  }
}

}  // namespace

}  // namespace tangent
