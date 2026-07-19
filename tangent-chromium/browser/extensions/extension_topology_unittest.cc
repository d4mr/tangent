// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/extension_topology.h"

#include <algorithm>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/test/test_file_util.h"
#include "base/uuid.h"
#include "chrome/test/base/testing_profile.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_task_environment.h"
#include "content/public/test/test_renderer_host.h"
#include "content/public/test/web_contents_tester.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {

namespace {

using DerivedTabFacts = ExtensionTopology::DerivedTabFacts;
using DerivedWindowState = ExtensionTopology::DerivedWindowState;
using Kind = ExtensionTopologyEvent::Kind;

ViewportId NewViewportId() {
  return ViewportId(base::Uuid::GenerateRandomV4());
}

SpaceUuid NewSpaceUuid() {
  return SpaceUuid(base::Uuid::GenerateRandomV4());
}

// Deterministic fake of the workspace-derived projection: each entry stands
// in for "viewport -> committed space host TabStripModel".
class FakeProjectionSource final : public ExtensionTopology::ProjectionSource {
 public:
  std::vector<ViewportId> Viewports() override {
    std::vector<ViewportId> result;
    for (const auto& [viewport_id, state] : windows_) {
      result.push_back(viewport_id);
    }
    return result;
  }

  std::optional<DerivedWindowState> Derive(
      const ViewportId& viewport_id) override {
    auto it = windows_.find(viewport_id);
    return it == windows_.end() ? std::nullopt
                                : std::make_optional(it->second);
  }

  // std::map for reference stability: tests hold references across Upserts.
  DerivedWindowState& Upsert(const ViewportId& viewport_id) {
    return windows_[viewport_id];
  }

  void Remove(const ViewportId& viewport_id) { windows_.erase(viewport_id); }

  void Clear() { windows_.clear(); }

 private:
  std::map<ViewportId, DerivedWindowState> windows_;
};

class ExtensionTopologyTest : public testing::Test {
 protected:
  void SetUp() override {
    topology_ = ExtensionTopology::GetInstance();
    topology_->ResetForTesting();
    topology_->SetProjectionSource(&source_);
    topology_->SetEventSink(base::BindRepeating(
        &ExtensionTopologyTest::RecordEvents, base::Unretained(this)));
  }

  void TearDown() override {
    topology_->ResetForTesting();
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

  DerivedWindowState& AddViewport(const ViewportId& viewport_id,
                                  Profile* profile = nullptr) {
    DerivedWindowState& state = source_.Upsert(viewport_id);
    state.space_id = NewSpaceUuid();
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
  raw_ptr<ExtensionTopology> topology_ = nullptr;
  std::vector<std::unique_ptr<content::WebContents>> web_contents_;
  std::vector<ExtensionTopology::EventBatch> event_batches_;
};

TEST_F(ExtensionTopologyTest, WindowAndTabIdsAreStableAcrossEmitsAndReorders) {
  const ViewportId viewport = NewViewportId();
  content::WebContents* first = CreateWebContents();
  content::WebContents* second = CreateWebContents();
  DerivedWindowState& state = AddViewport(viewport);
  AddTab(state, first);
  AddTab(state, second);
  state.active_index = 0;
  topology_->EmitDiffs();

  const std::optional<LogicalWindowSnapshot> window =
      topology_->WindowForViewportAndProfile(viewport, &profile_);
  ASSERT_TRUE(window);
  ASSERT_EQ(window->tabs.size(), 2u);
  const LogicalWindowId window_id = window->id;
  const ExtensionTabId first_id = window->tabs[0];
  const ExtensionTabId second_id = window->tabs[1];
  EXPECT_NE(first_id, second_id);
  EXPECT_EQ(window->active_tab, first_id);

  // Same durable identity through every lookup path.
  ASSERT_TRUE(topology_->TabForContents(first));
  EXPECT_EQ(topology_->TabForContents(first)->extension_tab_id, first_id);
  ASSERT_TRUE(topology_->TabByExtensionId(first_id));
  EXPECT_EQ(topology_->TabByExtensionId(first_id)->contents.get(), first);
  EXPECT_EQ(topology_->WindowsForProfile(&profile_).size(), 1u);
  EXPECT_TRUE(topology_->WindowsForProfile(&other_profile_).empty());
  ASSERT_TRUE(topology_->WindowById(window_id));

  // Reorder in the authoritative (fake) model; ids must not change.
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
  EXPECT_EQ(topology_->WindowForViewportAndProfile(viewport, &profile_)->id,
            window_id);
}

TEST_F(ExtensionTopologyTest, CommittedChangeEmitsOneLogicalBatch) {
  const ViewportId viewport = NewViewportId();
  content::WebContents* first = CreateWebContents();
  DerivedWindowState& state = AddViewport(viewport);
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

  // Activate the other tab -> activation plus its highlight update.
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

TEST_F(ExtensionTopologyTest, ProfileSwitchAllocatesFreshWindowId) {
  const ViewportId viewport = NewViewportId();
  content::WebContents* contents = CreateWebContents();
  DerivedWindowState& state = AddViewport(viewport);
  AddTab(state, contents);
  state.active_index = 0;
  topology_->EmitDiffs();

  const LogicalWindowId old_id =
      topology_->WindowForViewportAndProfile(viewport, &profile_)->id;
  event_batches_.clear();

  // The viewport commits a space of another profile: derived window swaps
  // profile and contents wholesale.
  content::WebContents* other_contents = CreateWebContents(&other_profile_);
  state.profile = &other_profile_;
  state.space_id = NewSpaceUuid();
  state.tabs.clear();
  AddTab(state, other_contents);
  state.active_index = 0;
  topology_->EmitDiffs();

  const std::optional<LogicalWindowSnapshot> new_window =
      topology_->WindowForViewportAndProfile(viewport, &other_profile_);
  ASSERT_TRUE(new_window);
  EXPECT_NE(new_window->id, old_id);
  EXPECT_FALSE(topology_->WindowById(old_id));
  EXPECT_FALSE(topology_->WindowForViewportAndProfile(viewport, &profile_));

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
  const ViewportId viewport = NewViewportId();
  content::WebContents* contents = CreateWebContents();
  DerivedWindowState& state = AddViewport(viewport);

  bool queried_committed_tab = false;
  bool did_reenter = false;
  topology_->SetEventSink(base::BindRepeating(
      [](ExtensionTopology* topology, FakeProjectionSource* source,
         const ViewportId* viewport,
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
        source->Upsert(*viewport).tabs[0].pinned = true;
        topology->EmitDiffs();
      },
      topology_.get(), &source_, &viewport, &event_batches_,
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

TEST_F(ExtensionTopologyTest, DestroyedWebContentsRetiresIndexAndEmitsRemoval) {
  const ViewportId viewport = NewViewportId();
  std::unique_ptr<content::WebContents> doomed = CreateOwnedWebContents();
  content::WebContents* doomed_address = doomed.get();
  content::WebContents* survivor = CreateWebContents();
  DerivedWindowState& state = AddViewport(viewport);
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
  const ViewportId viewport = NewViewportId();
  AddViewport(viewport, profile.get());
  topology_->EmitDiffs();

  const std::optional<LogicalWindowSnapshot> window =
      topology_->WindowForViewportAndProfile(viewport, profile.get());
  ASSERT_TRUE(window);
  const LogicalWindowId window_id = window->id;
  event_batches_.clear();

  // Mirror production teardown order: the viewport stops deriving the dying
  // profile's space, then the profile is destroyed. Retirement must come
  // from the profile observation, before keyed services shut down.
  source_.Remove(viewport);
  profile.reset();

  ASSERT_EQ(event_batches_.size(), 1u);
  ASSERT_EQ(event_batches_[0].size(), 1u);
  EXPECT_EQ(event_batches_[0][0].kind, Kind::kWindowRemoved);
  ASSERT_TRUE(event_batches_[0][0].window);
  EXPECT_EQ(event_batches_[0][0].window->id, window_id);
  EXPECT_FALSE(topology_->WindowById(window_id));
}

TEST_F(ExtensionTopologyTest, RetireViewportEmitsRemovalFromCache) {
  const ViewportId viewport = NewViewportId();
  content::WebContents* contents = CreateWebContents();
  DerivedWindowState& state = AddViewport(viewport);
  AddTab(state, contents);
  state.active_index = 0;
  topology_->EmitDiffs();
  const LogicalWindowId window_id =
      topology_->WindowForViewportAndProfile(viewport, &profile_)->id;
  event_batches_.clear();

  // Viewport teardown retires from the emitted cache even though the source
  // still derives (mid-teardown order independence).
  topology_->RetireViewport(viewport);

  ASSERT_EQ(event_batches_.size(), 1u);
  ASSERT_EQ(event_batches_[0].size(), 2u);
  EXPECT_EQ(event_batches_[0][0].kind, Kind::kTabRemoved);
  EXPECT_TRUE(event_batches_[0][0].window_closing);
  EXPECT_EQ(event_batches_[0][1].kind, Kind::kWindowRemoved);
  EXPECT_FALSE(topology_->WindowById(window_id));
  // The durable tab id survives retirement (the tab still lives in its host).
  EXPECT_TRUE(topology_->TabForContents(contents));
}

TEST_F(ExtensionTopologyTest, CrossViewportMoveEmitsDetachAttach) {
  const ViewportId first_viewport = NewViewportId();
  const ViewportId second_viewport = NewViewportId();
  content::WebContents* moved = CreateWebContents();
  content::WebContents* stays = CreateWebContents();
  content::WebContents* target_tab = CreateWebContents();
  DerivedWindowState& first_state = AddViewport(first_viewport);
  AddTab(first_state, moved);
  AddTab(first_state, stays);
  first_state.active_index = 1;
  DerivedWindowState& second_state = AddViewport(second_viewport);
  AddTab(second_state, target_tab);
  second_state.active_index = 0;
  topology_->EmitDiffs();

  const LogicalWindowId first_window =
      topology_->WindowForViewportAndProfile(first_viewport, &profile_)->id;
  const LogicalWindowId second_window =
      topology_->WindowForViewportAndProfile(second_viewport, &profile_)->id;
  const ExtensionTabId moved_id =
      topology_->TabForContents(moved)->extension_tab_id;
  event_batches_.clear();

  // Explicit cross-space transaction lands the tab in the other committed
  // host; one diff describes it as detach + attach with the stable id.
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
}

TEST_F(ExtensionTopologyTest, OpenerResolvesInWindowAndClearsOnRemoval) {
  const ViewportId viewport = NewViewportId();
  content::WebContents* opener = CreateWebContents();
  content::WebContents* child = CreateWebContents();
  DerivedWindowState& state = AddViewport(viewport);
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

TEST_F(ExtensionTopologyTest, SameSpaceViewportsProjectPerViewportActiveTabs) {
  // Multi-window same-space: two viewports legitimately
  // project the SAME host tabs — one logical window per viewport — while
  // window.active differs per viewport (each viewport's displayed tab).
  const ViewportId first_viewport = NewViewportId();
  const ViewportId second_viewport = NewViewportId();
  content::WebContents* first_tab = CreateWebContents();
  content::WebContents* second_tab = CreateWebContents();

  DerivedWindowState& first_state = AddViewport(first_viewport);
  AddTab(first_state, first_tab);
  AddTab(first_state, second_tab);
  first_state.active_index = 0;

  DerivedWindowState& second_state = AddViewport(second_viewport);
  second_state.space_id = first_state.space_id;
  AddTab(second_state, first_tab);
  AddTab(second_state, second_tab);
  second_state.active_index = 1;
  topology_->EmitDiffs();

  const std::optional<LogicalWindowSnapshot> first_window =
      topology_->WindowForViewportAndProfile(first_viewport, &profile_);
  const std::optional<LogicalWindowSnapshot> second_window =
      topology_->WindowForViewportAndProfile(second_viewport, &profile_);
  ASSERT_TRUE(first_window);
  ASSERT_TRUE(second_window);
  EXPECT_NE(first_window->id, second_window->id);

  // A physical tab keeps ONE stable extension id across both projections.
  ASSERT_EQ(first_window->tabs.size(), 2u);
  ASSERT_EQ(second_window->tabs.size(), 2u);
  EXPECT_EQ(first_window->tabs, second_window->tabs);

  // Per-viewport active: each logical window reports its own displayed tab.
  EXPECT_EQ(first_window->active_tab, first_window->tabs[0]);
  EXPECT_EQ(second_window->active_tab, second_window->tabs[1]);
  const std::vector<LogicalTabSnapshot> first_tabs =
      topology_->TabsForWindow(first_window->id);
  const std::vector<LogicalTabSnapshot> second_tabs =
      topology_->TabsForWindow(second_window->id);
  ASSERT_EQ(first_tabs.size(), 2u);
  ASSERT_EQ(second_tabs.size(), 2u);
  EXPECT_TRUE(first_tabs[0].active);
  EXPECT_FALSE(first_tabs[1].active);
  EXPECT_FALSE(second_tabs[0].active);
  EXPECT_TRUE(second_tabs[1].active);
}

TEST_F(ExtensionTopologyTest, DisplayedFavoriteAppendsAsActiveTab) {
  // Favorites-host spec, 2026-07-20 (extension-model.md "favorites host"):
  // when a viewport displays a FAVORITE, the production adapter derives the
  // logical window as the committed host's tabs PLUS the displayed favorite
  // instance appended LAST, with active = it. This exercises the topology
  // side of that contract: the appended tab gets a stable extension id, is
  // the window's active tab, and deactivating it (space-tab selection
  // removes the appended entry) diffs cleanly back.
  const ViewportId viewport = NewViewportId();
  content::WebContents* host_tab = CreateWebContents();
  content::WebContents* favorite_instance = CreateWebContents();

  DerivedWindowState& state = AddViewport(viewport);
  AddTab(state, host_tab);
  state.active_index = 0;
  topology_->EmitDiffs();
  const std::optional<LogicalWindowSnapshot> before =
      topology_->WindowForViewportAndProfile(viewport, &profile_);
  ASSERT_TRUE(before);
  ASSERT_EQ(before->tabs.size(), 1u);

  // The favorite becomes the displayed tab: appended last, active.
  AddTab(state, favorite_instance);
  state.active_index = 1;
  topology_->EmitDiffs();

  const std::optional<LogicalWindowSnapshot> with_favorite =
      topology_->WindowForViewportAndProfile(viewport, &profile_);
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
  EXPECT_GE(CountEvents(Kind::kTabCreated), 1u);
  EXPECT_GE(CountEvents(Kind::kTabActivated), 1u);

  // Selecting a space tab again removes the appended favorite from the
  // logical window; the host tab regains active with a clean diff.
  state.tabs.pop_back();
  state.active_index = 0;
  topology_->EmitDiffs();

  const std::optional<LogicalWindowSnapshot> after =
      topology_->WindowForViewportAndProfile(viewport, &profile_);
  ASSERT_TRUE(after);
  ASSERT_EQ(after->tabs.size(), 1u);
  EXPECT_EQ(after->active_tab, after->tabs[0]);
  EXPECT_GE(CountEvents(Kind::kTabRemoved), 1u);
}

}  // namespace

}  // namespace tangent
