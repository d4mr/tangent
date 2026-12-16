// Copyright 2026 The Tangent Authors

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/path_service.h"
#include "base/test/task_environment.h"
#include "components/favicon/core/test/mock_favicon_service.h"
#include "components/sync/base/server_defined_unique_tags.h"
#include "components/sync_bookmarks/bookmark_model_merger.h"
#include "components/sync_bookmarks/bookmark_remote_updates_handler.h"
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

}  // namespace
}  // namespace sync_bookmarks
