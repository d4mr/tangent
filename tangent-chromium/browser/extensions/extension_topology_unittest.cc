// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/extension_topology.h"

#include <algorithm>
#include <memory>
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

ViewportId NewViewportId() {
  return ViewportId(base::Uuid::GenerateRandomV4());
}

SpaceUuid NewSpaceUuid() {
  return SpaceUuid(base::Uuid::GenerateRandomV4());
}

TangentTabUuid NewTangentTabUuid() {
  return TangentTabUuid(base::Uuid::GenerateRandomV4());
}

class ExtensionTopologyTest : public testing::Test {
 protected:
  void SetUp() override {
    topology_ = ExtensionTopology::GetInstance();
    topology_->ResetForTesting();
    topology_->SetEventSink(base::BindRepeating(
        &ExtensionTopologyTest::RecordEvents, base::Unretained(this)));
  }

  void TearDown() override { topology_->ResetForTesting(); }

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

  LogicalWindowId RegisterWindow(ViewportId viewport_id,
                                 Profile* profile = nullptr) {
    auto result =
        topology_->RegisterWindow(viewport_id, profile ? profile : &profile_);
    EXPECT_TRUE(result.has_value());
    return result.has_value() ? result.value() : LogicalWindowId{0};
  }

  TangentTabUuid RegisterTab(
      LogicalWindowId window_id,
      content::WebContents* contents,
      size_t index,
      bool make_active = false,
      std::optional<ExtensionTabId> opener = std::nullopt,
      Profile* profile = nullptr,
      std::optional<TangentTabUuid> tangent_id = std::nullopt,
      std::optional<ExtensionTabId> extension_id = std::nullopt) {
    LogicalTabRegistration registration;
    registration.tangent_tab_id = tangent_id.value_or(NewTangentTabUuid());
    registration.extension_tab_id =
        extension_id.value_or(ExtensionTabId{next_extension_tab_id_++});
    registration.window_id = window_id;
    registration.space_id = NewSpaceUuid();
    registration.profile = profile ? profile : &profile_;
    registration.contents = contents;
    registration.index = index;
    registration.make_active = make_active;
    registration.opener_tab_id = opener;
    EXPECT_TRUE(topology_->RegisterTab(registration).has_value());
    return registration.tangent_tab_id;
  }

  size_t CountEvents(ExtensionTopologyEvent::Kind kind) const {
    size_t result = 0;
    for (const auto& batch : event_batches_) {
      result += static_cast<size_t>(std::ranges::count_if(
          batch, [kind](const ExtensionTopologyEvent& event) {
            return event.kind == kind;
          }));
    }
    return result;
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
  raw_ptr<ExtensionTopology> topology_ = nullptr;
  int32_t next_extension_tab_id_ = 1000;
  std::vector<std::unique_ptr<content::WebContents>> web_contents_;
  std::vector<ExtensionTopology::EventBatch> event_batches_;
};

TEST_F(ExtensionTopologyTest, WindowIdsAreUniqueAndLookupsAreStable) {
  const ViewportId first_viewport = NewViewportId();
  const ViewportId second_viewport = NewViewportId();
  const LogicalWindowId first = RegisterWindow(first_viewport);
  const LogicalWindowId same_key = RegisterWindow(first_viewport);
  const LogicalWindowId second = RegisterWindow(second_viewport);
  const LogicalWindowId other_profile =
      RegisterWindow(first_viewport, &other_profile_);

  EXPECT_EQ(first, same_key);
  EXPECT_NE(first, second);
  EXPECT_NE(first, other_profile);
  EXPECT_NE(second, other_profile);
  EXPECT_EQ(CountEvents(ExtensionTopologyEvent::Kind::kWindowCreated), 3u);

  ASSERT_TRUE(
      topology_->WindowForViewportAndProfile(first_viewport, &profile_));
  EXPECT_EQ(
      topology_->WindowForViewportAndProfile(first_viewport, &profile_)->id,
      first);
  EXPECT_EQ(topology_->WindowsForProfile(&profile_).size(), 2u);
  EXPECT_EQ(topology_->WindowsForProfile(&other_profile_).size(), 1u);
  EXPECT_TRUE(topology_->CheckInvariants());

  auto invalid_viewport =
      topology_->RegisterWindow(ViewportId{base::Uuid()}, &profile_);
  ASSERT_FALSE(invalid_viewport.has_value());
  EXPECT_EQ(invalid_viewport.error(), ExtensionTopologyError::kInvalidArgument);
  auto null_profile = topology_->RegisterWindow(NewViewportId(), nullptr);
  ASSERT_FALSE(null_profile.has_value());
  EXPECT_EQ(null_profile.error(), ExtensionTopologyError::kInvalidArgument);
}

TEST_F(ExtensionTopologyTest, NestedTransactionsBatchAndRollbackAtomically) {
  const ViewportId viewport = NewViewportId();
  content::WebContents* contents = CreateWebContents();
  LogicalWindowId window{0};
  TangentTabUuid tab{base::Uuid()};

  {
    auto outer = topology_->BeginTransaction();
    window = RegisterWindow(viewport);
    {
      auto inner = topology_->BeginTransaction();
      tab = RegisterTab(window, contents, 0);
      EXPECT_TRUE(inner.Commit().has_value());
    }
    EXPECT_TRUE(event_batches_.empty());
    EXPECT_TRUE(outer.Commit().has_value());
  }

  ASSERT_EQ(event_batches_.size(), 1u);
  EXPECT_EQ(event_batches_[0].size(), 3u);
  EXPECT_EQ(event_batches_[0][0].kind,
            ExtensionTopologyEvent::Kind::kWindowCreated);
  EXPECT_EQ(event_batches_[0][1].kind,
            ExtensionTopologyEvent::Kind::kTabCreated);
  EXPECT_EQ(event_batches_[0][2].kind,
            ExtensionTopologyEvent::Kind::kTabActivated);
  EXPECT_TRUE(topology_->TabByUuid(tab));

  event_batches_.clear();
  const ViewportId rolled_back_viewport = NewViewportId();
  LogicalWindowId rolled_back_window{0};
  {
    auto transaction = topology_->BeginTransaction();
    rolled_back_window = RegisterWindow(rolled_back_viewport);
  }
  EXPECT_FALSE(topology_->WindowById(rolled_back_window));
  EXPECT_FALSE(
      topology_->WindowForViewportAndProfile(rolled_back_viewport, &profile_));
  EXPECT_TRUE(event_batches_.empty());

  LogicalWindowId nested_abort_window{0};
  auto outer = topology_->BeginTransaction();
  nested_abort_window = RegisterWindow(NewViewportId());
  {
    auto inner = topology_->BeginTransaction();
    EXPECT_TRUE(
        topology_->SetWindowPresentation(nested_abort_window, true, true)
            .has_value());
  }
  auto result = outer.Commit();
  ASSERT_FALSE(result.has_value());
  EXPECT_EQ(result.error(), ExtensionTopologyError::kInvariantViolation);
  EXPECT_FALSE(topology_->WindowById(nested_abort_window));
  EXPECT_TRUE(event_batches_.empty());
  EXPECT_TRUE(topology_->CheckInvariants());
}

TEST_F(ExtensionTopologyTest, EventSinkMayQueryAndMutateCommittedTopology) {
  const LogicalWindowId window = RegisterWindow(NewViewportId());
  content::WebContents* contents = CreateWebContents();
  event_batches_.clear();

  bool queried_committed_tab = false;
  bool reentrant_mutation_succeeded = false;
  bool did_reenter = false;
  topology_->SetEventSink(base::BindRepeating(
      [](ExtensionTopology* topology,
         std::vector<ExtensionTopology::EventBatch>* batches,
         bool* queried_committed_tab, bool* reentrant_mutation_succeeded,
         bool* did_reenter, ExtensionTopology::EventBatch batch) {
        std::optional<TangentTabUuid> created_tab;
        for (const auto& event : batch) {
          if (event.kind == ExtensionTopologyEvent::Kind::kTabCreated &&
              event.tab) {
            created_tab = event.tab->tangent_tab_id;
          }
        }
        batches->push_back(std::move(batch));
        if (!created_tab || *did_reenter) {
          return;
        }
        *did_reenter = true;
        auto snapshot = topology->TabByUuid(*created_tab);
        *queried_committed_tab = snapshot && snapshot->contents;
        *reentrant_mutation_succeeded =
            topology->SetTabPinned(*created_tab, true).has_value();
      },
      topology_, &event_batches_, &queried_committed_tab,
      &reentrant_mutation_succeeded, &did_reenter));

  const TangentTabUuid tab = RegisterTab(window, contents, 0);

  EXPECT_TRUE(queried_committed_tab);
  EXPECT_TRUE(reentrant_mutation_succeeded);
  ASSERT_TRUE(topology_->TabByUuid(tab));
  EXPECT_TRUE(topology_->TabByUuid(tab)->pinned);
  ASSERT_EQ(event_batches_.size(), 2u);
  ASSERT_FALSE(event_batches_[0].empty());
  ASSERT_TRUE(event_batches_[0][0].tab);
  EXPECT_FALSE(event_batches_[0][0].tab->pinned);
  ASSERT_EQ(event_batches_[1].size(), 1u);
  EXPECT_EQ(event_batches_[1][0].kind,
            ExtensionTopologyEvent::Kind::kTabUpdated);
  EXPECT_EQ(event_batches_[1][0].tab_changes,
            std::vector<LogicalTabChange>{LogicalTabChange::kPinned});
}

TEST_F(ExtensionTopologyTest, PresentationMaintainsGlobalFocusAndMountRules) {
  const ViewportId first_viewport = NewViewportId();
  const ViewportId second_viewport = NewViewportId();
  const LogicalWindowId first = RegisterWindow(first_viewport);
  const LogicalWindowId same_viewport_other_profile =
      RegisterWindow(first_viewport, &other_profile_);
  const LogicalWindowId second_viewport_window =
      RegisterWindow(second_viewport);
  event_batches_.clear();

  EXPECT_TRUE(topology_->SetWindowPresentation(first, true, true).has_value());
  EXPECT_TRUE(topology_->WindowById(first)->mounted);
  EXPECT_TRUE(topology_->WindowById(first)->focused);

  EXPECT_TRUE(
      topology_->SetWindowPresentation(same_viewport_other_profile, true, true)
          .has_value());
  EXPECT_FALSE(topology_->WindowById(first)->mounted);
  EXPECT_FALSE(topology_->WindowById(first)->focused);
  EXPECT_TRUE(topology_->WindowById(same_viewport_other_profile)->mounted);
  EXPECT_TRUE(topology_->WindowById(same_viewport_other_profile)->focused);

  EXPECT_TRUE(
      topology_->SetWindowPresentation(second_viewport_window, true, true)
          .has_value());
  EXPECT_TRUE(topology_->WindowById(same_viewport_other_profile)->mounted);
  EXPECT_FALSE(topology_->WindowById(same_viewport_other_profile)->focused);
  EXPECT_TRUE(topology_->WindowById(second_viewport_window)->focused);

  auto invalid = topology_->SetWindowPresentation(first, false, true);
  ASSERT_FALSE(invalid.has_value());
  EXPECT_EQ(invalid.error(), ExtensionTopologyError::kInvalidArgument);
  EXPECT_TRUE(topology_->CheckInvariants());

  ASSERT_FALSE(event_batches_.empty());
  for (const auto& batch : event_batches_) {
    for (const auto& event : batch) {
      ASSERT_EQ(event.kind,
                ExtensionTopologyEvent::Kind::kWindowPresentationChanged);
      EXPECT_FALSE(event.window_changes.empty());
    }
  }
}

TEST_F(ExtensionTopologyTest, ActiveTabCannotBecomeUnhighlighted) {
  const LogicalWindowId window = RegisterWindow(NewViewportId());
  const TangentTabUuid first = RegisterTab(window, CreateWebContents(), 0);
  const TangentTabUuid second = RegisterTab(window, CreateWebContents(), 1);

  ASSERT_TRUE(topology_->WindowById(window));
  EXPECT_EQ(topology_->WindowById(window)->active_tab,
            topology_->TabByUuid(first)->extension_tab_id);
  EXPECT_TRUE(topology_->TabByUuid(first)->active);
  EXPECT_TRUE(topology_->TabByUuid(first)->highlighted);

  auto unhighlight_active = topology_->SetTabHighlighted(first, false);
  ASSERT_FALSE(unhighlight_active.has_value());
  EXPECT_EQ(unhighlight_active.error(),
            ExtensionTopologyError::kInvariantViolation);

  EXPECT_TRUE(topology_->SetActiveTab(window, second).has_value());
  EXPECT_FALSE(topology_->TabByUuid(first)->active);
  EXPECT_TRUE(topology_->TabByUuid(second)->active);
  EXPECT_TRUE(topology_->TabByUuid(second)->highlighted);

  event_batches_.clear();
  EXPECT_TRUE(topology_->RemoveTab(second, false).has_value());
  ASSERT_TRUE(topology_->TabByUuid(first));
  EXPECT_TRUE(topology_->TabByUuid(first)->active);
  EXPECT_EQ(CountEvents(ExtensionTopologyEvent::Kind::kTabRemoved), 1u);
  EXPECT_EQ(CountEvents(ExtensionTopologyEvent::Kind::kTabActivated), 1u);
  EXPECT_TRUE(topology_->CheckInvariants());
}

TEST_F(ExtensionTopologyTest, SameWindowMoveEmitsOnlyLogicalMove) {
  const LogicalWindowId window = RegisterWindow(NewViewportId());
  const TangentTabUuid first = RegisterTab(window, CreateWebContents(), 0);
  const TangentTabUuid second = RegisterTab(window, CreateWebContents(), 1);
  const TangentTabUuid third = RegisterTab(window, CreateWebContents(), 2);
  const SpaceUuid target_space = NewSpaceUuid();
  event_batches_.clear();

  EXPECT_TRUE(topology_->MoveTab(first, window, 2, target_space).has_value());
  ASSERT_EQ(event_batches_.size(), 1u);
  ASSERT_EQ(event_batches_[0].size(), 1u);
  const ExtensionTopologyEvent& moved = event_batches_[0][0];
  EXPECT_EQ(moved.kind, ExtensionTopologyEvent::Kind::kTabMoved);
  EXPECT_EQ(moved.previous_index, 0u);
  ASSERT_TRUE(moved.tab);
  EXPECT_EQ(moved.tab->index, 2u);
  EXPECT_EQ(moved.tab->space_id, target_space);
  EXPECT_TRUE(moved.tab->active);
  EXPECT_EQ(CountEvents(ExtensionTopologyEvent::Kind::kTabActivated), 0u);

  const auto tabs = topology_->TabsForWindow(window);
  ASSERT_EQ(tabs.size(), 3u);
  EXPECT_EQ(tabs[0].tangent_tab_id, second);
  EXPECT_EQ(tabs[1].tangent_tab_id, third);
  EXPECT_EQ(tabs[2].tangent_tab_id, first);

  event_batches_.clear();
  EXPECT_TRUE(topology_->MoveTab(first, window, 2, NewSpaceUuid()).has_value());
  EXPECT_TRUE(event_batches_.empty());
  EXPECT_TRUE(topology_->CheckInvariants());
}

TEST_F(ExtensionTopologyTest, CrossWindowMoveDetachesAttachesAndFallsBack) {
  const LogicalWindowId source = RegisterWindow(NewViewportId());
  const LogicalWindowId target = RegisterWindow(NewViewportId());
  const TangentTabUuid moved_tab = RegisterTab(source, CreateWebContents(), 0);
  const TangentTabUuid fallback = RegisterTab(source, CreateWebContents(), 1);
  const TangentTabUuid target_tab = RegisterTab(target, CreateWebContents(), 0);
  event_batches_.clear();

  EXPECT_TRUE(
      topology_->MoveTab(moved_tab, target, 1, NewSpaceUuid()).has_value());
  ASSERT_EQ(event_batches_.size(), 1u);
  ASSERT_EQ(event_batches_[0].size(), 3u);
  EXPECT_EQ(event_batches_[0][0].kind,
            ExtensionTopologyEvent::Kind::kTabDetached);
  EXPECT_EQ(event_batches_[0][0].previous_window_id, source);
  EXPECT_EQ(event_batches_[0][0].previous_index, 0u);
  EXPECT_EQ(event_batches_[0][1].kind,
            ExtensionTopologyEvent::Kind::kTabAttached);
  EXPECT_EQ(event_batches_[0][2].kind,
            ExtensionTopologyEvent::Kind::kTabActivated);
  ASSERT_TRUE(event_batches_[0][2].tab);
  EXPECT_EQ(event_batches_[0][2].tab->tangent_tab_id, fallback);

  EXPECT_EQ(topology_->TabsForWindow(source).size(), 1u);
  EXPECT_EQ(topology_->TabsForWindow(target).size(), 2u);
  EXPECT_EQ(topology_->TabsForWindow(target)[0].tangent_tab_id, target_tab);
  EXPECT_EQ(topology_->TabsForWindow(target)[1].tangent_tab_id, moved_tab);
  EXPECT_FALSE(topology_->TabByUuid(moved_tab)->active);
  EXPECT_TRUE(topology_->TabByUuid(fallback)->active);
  EXPECT_TRUE(topology_->CheckInvariants());
}

TEST_F(ExtensionTopologyTest, RemovingOrMovingOpenerClearsRelationships) {
  const LogicalWindowId source = RegisterWindow(NewViewportId());
  const LogicalWindowId target = RegisterWindow(NewViewportId());
  const TangentTabUuid opener = RegisterTab(source, CreateWebContents(), 0);
  const ExtensionTabId opener_extension_id =
      topology_->TabByUuid(opener)->extension_tab_id;
  const TangentTabUuid child =
      RegisterTab(source, CreateWebContents(), 1, false, opener_extension_id);
  event_batches_.clear();

  EXPECT_TRUE(
      topology_->MoveTab(opener, target, 0, NewSpaceUuid()).has_value());
  ASSERT_TRUE(topology_->TabByUuid(child));
  EXPECT_FALSE(topology_->TabByUuid(child)->opener_tab_id);
  EXPECT_EQ(CountEvents(ExtensionTopologyEvent::Kind::kTabUpdated), 1u);
  EXPECT_EQ(event_batches_[0][0].tab_changes,
            std::vector<LogicalTabChange>{LogicalTabChange::kOpener});

  const TangentTabUuid second_opener =
      RegisterTab(source, CreateWebContents(), 1);
  const ExtensionTabId second_opener_id =
      topology_->TabByUuid(second_opener)->extension_tab_id;
  EXPECT_TRUE(topology_->SetTabOpener(child, second_opener_id).has_value());
  event_batches_.clear();
  EXPECT_TRUE(topology_->RemoveTab(second_opener, false).has_value());
  EXPECT_FALSE(topology_->TabByUuid(child)->opener_tab_id);
  ASSERT_FALSE(event_batches_.empty());
  EXPECT_EQ(event_batches_[0][0].kind,
            ExtensionTopologyEvent::Kind::kTabUpdated);
  EXPECT_EQ(event_batches_[0][0].tab_changes,
            std::vector<LogicalTabChange>{LogicalTabChange::kOpener});
  EXPECT_TRUE(topology_->CheckInvariants());
}

TEST_F(ExtensionTopologyTest, DestroyedWebContentsIsRemovedAtomically) {
  const LogicalWindowId window = RegisterWindow(NewViewportId());
  auto contents = CreateOwnedWebContents();
  content::WebContents* contents_address = contents.get();
  const TangentTabUuid tab = RegisterTab(window, contents.get(), 0);

  ASSERT_TRUE(topology_->TabForContents(contents_address));
  event_batches_.clear();
  contents.reset();

  EXPECT_FALSE(topology_->TabByUuid(tab));
  EXPECT_FALSE(topology_->TabForContents(contents_address));
  ASSERT_TRUE(topology_->WindowById(window));
  EXPECT_TRUE(topology_->TabsForWindow(window).empty());
  EXPECT_FALSE(topology_->WindowById(window)->active_tab);
  EXPECT_TRUE(topology_->CheckInvariants());
  ASSERT_EQ(event_batches_.size(), 1u);
  ASSERT_EQ(event_batches_[0].size(), 1u);
  EXPECT_EQ(event_batches_[0][0].kind,
            ExtensionTopologyEvent::Kind::kTabRemoved);
  task_environment_.RunUntilIdle();
}

TEST_F(ExtensionTopologyTest, ProfileDestructionRetiresLogicalWindows) {
  auto profile = std::make_unique<TestingProfile>(
      base::CreateUniqueTempDirectoryScopedToTest());
  const LogicalWindowId window = RegisterWindow(NewViewportId(), profile.get());
  ASSERT_TRUE(topology_->WindowById(window));

  event_batches_.clear();
  profile.reset();

  EXPECT_FALSE(topology_->WindowById(window));
  EXPECT_TRUE(topology_->CheckInvariants());
  ASSERT_EQ(event_batches_.size(), 1u);
  ASSERT_EQ(event_batches_[0].size(), 1u);
  EXPECT_EQ(event_batches_[0][0].kind,
            ExtensionTopologyEvent::Kind::kWindowRemoved);
}

TEST_F(ExtensionTopologyTest, InvalidMutationsFailWithoutChangingState) {
  const LogicalWindowId first_window = RegisterWindow(NewViewportId());
  const LogicalWindowId second_window = RegisterWindow(NewViewportId());
  content::WebContents* first_contents = CreateWebContents();
  const TangentTabUuid first = RegisterTab(first_window, first_contents, 0);
  const LogicalTabSnapshot original = *topology_->TabByUuid(first);
  const TangentTabUuid duplicate_uuid = first;
  const ExtensionTabId duplicate_extension_id = original.extension_tab_id;
  const size_t original_batch_count = event_batches_.size();

  LogicalTabRegistration duplicate;
  duplicate.tangent_tab_id = duplicate_uuid;
  duplicate.extension_tab_id = ExtensionTabId{next_extension_tab_id_++};
  duplicate.window_id = first_window;
  duplicate.space_id = NewSpaceUuid();
  duplicate.profile = &profile_;
  duplicate.contents = CreateWebContents();
  auto duplicate_uuid_result = topology_->RegisterTab(duplicate);
  ASSERT_FALSE(duplicate_uuid_result.has_value());
  EXPECT_EQ(duplicate_uuid_result.error(),
            ExtensionTopologyError::kDuplicateTab);

  duplicate.tangent_tab_id = NewTangentTabUuid();
  duplicate.extension_tab_id = duplicate_extension_id;
  auto duplicate_id_result = topology_->RegisterTab(duplicate);
  ASSERT_FALSE(duplicate_id_result.has_value());
  EXPECT_EQ(duplicate_id_result.error(), ExtensionTopologyError::kDuplicateTab);

  duplicate.extension_tab_id = ExtensionTabId{next_extension_tab_id_++};
  duplicate.contents = first_contents;
  auto duplicate_contents_result = topology_->RegisterTab(duplicate);
  ASSERT_FALSE(duplicate_contents_result.has_value());
  EXPECT_EQ(duplicate_contents_result.error(),
            ExtensionTopologyError::kDuplicateTab);

  duplicate.contents = CreateWebContents(&other_profile_);
  duplicate.profile = &other_profile_;
  auto profile_mismatch = topology_->RegisterTab(duplicate);
  ASSERT_FALSE(profile_mismatch.has_value());
  EXPECT_EQ(profile_mismatch.error(), ExtensionTopologyError::kProfileMismatch);

  auto negative_group = topology_->SetTabGroup(first, -1);
  ASSERT_FALSE(negative_group.has_value());
  EXPECT_EQ(negative_group.error(), ExtensionTopologyError::kInvalidArgument);
  auto negative_split = topology_->SetTabSplit(first, -1);
  ASSERT_FALSE(negative_split.has_value());
  EXPECT_EQ(negative_split.error(), ExtensionTopologyError::kInvalidArgument);

  auto missing_opener = topology_->SetTabOpener(first, ExtensionTabId{999999});
  ASSERT_FALSE(missing_opener.has_value());
  EXPECT_EQ(missing_opener.error(), ExtensionTopologyError::kTabNotFound);
  auto self_opener = topology_->SetTabOpener(first, duplicate_extension_id);
  ASSERT_FALSE(self_opener.has_value());
  EXPECT_EQ(self_opener.error(), ExtensionTopologyError::kInvalidArgument);
  EXPECT_EQ(event_batches_.size(), original_batch_count);

  const TangentTabUuid other_window_tab =
      RegisterTab(second_window, CreateWebContents(), 0);
  const size_t batch_count_before_cross_window_errors = event_batches_.size();
  auto cross_window_opener = topology_->SetTabOpener(
      first, topology_->TabByUuid(other_window_tab)->extension_tab_id);
  ASSERT_FALSE(cross_window_opener.has_value());
  EXPECT_EQ(cross_window_opener.error(),
            ExtensionTopologyError::kInvalidArgument);
  auto wrong_window_activation =
      topology_->SetActiveTab(first_window, other_window_tab);
  ASSERT_FALSE(wrong_window_activation.has_value());
  EXPECT_EQ(wrong_window_activation.error(),
            ExtensionTopologyError::kTabNotFound);
  EXPECT_EQ(event_batches_.size(), batch_count_before_cross_window_errors);

  auto wrong_profile_move = topology_->MoveTab(
      first, RegisterWindow(NewViewportId(), &other_profile_), 0,
      NewSpaceUuid());
  ASSERT_FALSE(wrong_profile_move.has_value());
  EXPECT_EQ(wrong_profile_move.error(),
            ExtensionTopologyError::kProfileMismatch);
  auto invalid_space_move =
      topology_->MoveTab(first, first_window, 0, SpaceUuid{base::Uuid()});
  ASSERT_FALSE(invalid_space_move.has_value());
  EXPECT_EQ(invalid_space_move.error(),
            ExtensionTopologyError::kInvalidArgument);

  auto remove_nonempty = topology_->RemoveWindow(first_window);
  ASSERT_FALSE(remove_nonempty.has_value());
  EXPECT_EQ(remove_nonempty.error(), ExtensionTopologyError::kWindowNotEmpty);
  EXPECT_EQ(topology_->TabsForWindow(first_window).size(), 1u);
  EXPECT_EQ(topology_->TabByUuid(first)->extension_tab_id,
            original.extension_tab_id);
  EXPECT_TRUE(topology_->CheckInvariants());
}

}  // namespace

}  // namespace tangent
