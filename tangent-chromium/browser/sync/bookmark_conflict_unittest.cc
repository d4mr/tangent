// Copyright 2026 The Tangent Authors

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/path_service.h"
#include "base/test/task_environment.h"
#include "components/favicon/core/test/mock_favicon_service.h"
#include "components/sync/base/server_defined_unique_tags.h"
#include "components/sync_bookmarks/bookmark_local_changes_builder.h"
#include "components/sync_bookmarks/bookmark_model_merger.h"
#include "components/sync_bookmarks/bookmark_remote_updates_handler.h"
#include "components/sync_bookmarks/constants.h"
#include "components/sync_bookmarks/synced_bookmark_tracker_entity.h"
#include "components/sync_bookmarks/test_bookmark_model_view.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/base/resource/resource_bundle.h"

namespace sync_bookmarks {
namespace {

TEST(BookmarkConflict, PendingChangeKeepsItsBase) {
  base::test::TaskEnvironment tasks;
  ui::ResourceBundle::InitSharedInstanceWithPakPath(
      base::PathService::CheckedGet(base::DIR_EXE)
          .AppendASCII("components_tests_resources.pak"));
  base::ScopedClosureRunner cleanup(
      base::BindOnce(&ui::ResourceBundle::CleanupSharedInstance));
  TestBookmarkModelView model;
  testing::NiceMock<favicon::MockFaviconService> icons;
  auto tracker = SyncedBookmarkTracker::CreateEmpty(sync_pb::DataTypeState());
  syncer::UpdateResponseDataList roots;
  for (auto tag : {syncer::kBookmarkBarTag, syncer::kOtherBookmarksTag,
                   syncer::kSyncedBookmarksTag}) {
    auto& root = roots.emplace_back().entity;
    root.server_defined_unique_tag = tag;
    root.id = tag;
    root.specifics.mutable_bookmark();
  }
  BookmarkModelMerger(std::move(roots), &model, &icons, tracker.get()).Merge();
  BookmarkRemoteUpdatesHandler handler(&model, &icons, tracker.get());
  const auto guid = base::Uuid::GenerateRandomV4();
  const auto position = syncer::UniquePosition::InitialPosition(
      syncer::UniquePosition::RandomSuffix());
  auto receive = [&](int version, const char* title) {
    syncer::UpdateResponseDataList updates(1);
    updates.front().response_version = version;
    auto& entity = updates.front().entity;
    entity.id = "folder";
    entity.originator_client_item_id = guid.AsLowercaseString();
    auto* folder = entity.specifics.mutable_bookmark();
    folder->set_guid(guid.AsLowercaseString());
    folder->set_parent_guid(
        model.bookmark_bar_node()->uuid().AsLowercaseString());
    folder->set_full_title(title);
    folder->set_legacy_canonicalized_title(title);
    folder->set_type(sync_pb::BookmarkSpecifics::FOLDER);
    *folder->mutable_unique_position() = position.ToProto();
    handler.Process(updates, false);
  };
  receive(1, "local");
  auto* tracked = tracker->GetEntityForUuid(guid);
  ASSERT_TRUE(tracked);
  tracked->IncrementSequenceNumber();
  receive(2, "remote");
  EXPECT_TRUE(tracked->IsUnsynced());
  EXPECT_EQ(tracked->metadata().server_version(), 1);
  EXPECT_EQ(tracked->bookmark_node()->GetTitle(), u"local");
}

class BookmarkRecording : public testing::Test {
 protected:
  void SetUp() override {
    ui::ResourceBundle::InitSharedInstanceWithPakPath(
        base::PathService::CheckedGet(base::DIR_EXE)
            .AppendASCII("components_tests_resources.pak"));
    model = std::make_unique<TestBookmarkModelView>();
    tracker = SyncedBookmarkTracker::CreateEmpty(sync_pb::DataTypeState());
  }

  void Merge() {
    syncer::UpdateResponseDataList roots;
    for (auto tag : {syncer::kBookmarkBarTag, syncer::kOtherBookmarksTag,
                     syncer::kSyncedBookmarksTag}) {
      auto& root = roots.emplace_back().entity;
      root.server_defined_unique_tag = tag;
      root.id = tag;
      root.specifics.mutable_bookmark();
    }
    BookmarkModelMerger(std::move(roots), model.get(), &icons, tracker.get())
        .Merge();
  }

  void TearDown() override {
    tracker.reset();
    model.reset();
    ui::ResourceBundle::CleanupSharedInstance();
  }

  void Folder(const base::Uuid& guid, const base::Uuid& parent, int version) {
    syncer::UpdateResponseDataList updates(1);
    updates.front().response_version = version;
    auto& entity = updates.front().entity;
    entity.id = guid.AsLowercaseString();
    entity.originator_client_item_id = entity.id;
    auto* folder = entity.specifics.mutable_bookmark();
    folder->set_guid(entity.id);
    folder->set_parent_guid(parent.AsLowercaseString());
    folder->set_full_title(version == 1 ? "before" : "after");
    folder->set_type(sync_pb::BookmarkSpecifics::FOLDER);
    *folder->mutable_unique_position() = syncer::UniquePosition::InitialPosition(
        syncer::UniquePosition::RandomSuffix()).ToProto();
    BookmarkRemoteUpdatesHandler(model.get(), &icons, tracker.get())
        .Process(updates, false);
  }

  base::test::TaskEnvironment tasks;
  testing::NiceMock<favicon::MockFaviconService> icons;
  std::unique_ptr<TestBookmarkModelView> model;
  std::unique_ptr<SyncedBookmarkTracker> tracker;
};

TEST_F(BookmarkRecording, WaitForIconEvenOnLastPage) {
  const GURL url("https://reading.example/");
  model->AddURL(model->bookmark_bar_node(), 0, u"read", url);
  Merge();
  BookmarkLocalChangesBuilder builder(tracker.get(), model.get());
  EXPECT_TRUE(builder.BuildCommitRequests(128, 65536).empty());
  EXPECT_TRUE(builder.has_more_changes());
  ASSERT_TRUE(model->underlying_client()->SimulateEmptyFaviconLoaded(url));
  EXPECT_EQ(builder.BuildCommitRequests(128, 65536).size(), 1u);
  EXPECT_FALSE(builder.has_more_changes());
}

TEST_F(BookmarkRecording, PendingGrandchildPreventsRecursiveDelete) {
  Merge();
  auto outer = base::Uuid::GenerateRandomV4();
  auto inner = base::Uuid::GenerateRandomV4();
  auto leaf = base::Uuid::GenerateRandomV4();
  Folder(outer, model->bookmark_bar_node()->uuid(), 1);
  Folder(inner, outer, 1);
  Folder(leaf, inner, 1);
  tracker->GetEntityForUuid(leaf)->IncrementSequenceNumber();
  syncer::UpdateResponseDataList updates(1);
  updates.front().response_version = 2;
  updates.front().entity.id = outer.AsLowercaseString();
  BookmarkRemoteUpdatesHandler(model.get(), &icons, tracker.get())
      .Process(updates, false);
  ASSERT_TRUE(tracker->GetEntityForUuid(outer));
  EXPECT_EQ(tracker->GetEntityForUuid(outer)->metadata().server_version(), 1);
  ASSERT_TRUE(model->GetNodeByUuid(leaf));
  EXPECT_TRUE(tracker->GetEntityForUuid(leaf)->IsUnsynced());
}

TEST_F(BookmarkRecording, DescendantCannotBecomeParent) {
  Merge();
  auto outer = base::Uuid::GenerateRandomV4();
  auto inner = base::Uuid::GenerateRandomV4();
  Folder(outer, model->bookmark_bar_node()->uuid(), 1);
  Folder(inner, outer, 1);
  Folder(outer, inner, 2);
  EXPECT_EQ(model->GetNodeByUuid(outer)->parent(), model->bookmark_bar_node());
  EXPECT_EQ(model->GetNodeByUuid(outer)->GetTitle(), u"before");
  EXPECT_EQ(tracker->GetEntityForUuid(outer)->metadata().server_version(), 1);
}

TEST_F(BookmarkRecording, GreaterThanOneHundredThousandAllowed) {
  EXPECT_GT(kSyncBookmarksLimit, 100000u);
}

}  // namespace
}  // namespace sync_bookmarks
