// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"

#include <algorithm>
#include <memory>
#include <string>
#include <vector>

#include "base/strings/utf_string_conversions.h"
#include "base/test/test_file_util.h"
#include "base/uuid.h"
#include "chrome/browser/bookmarks/bookmark_model_factory.h"
#include "chrome/test/base/testing_profile.h"
#include "components/bookmarks/browser/bookmark_model.h"
#include "components/bookmarks/browser/bookmark_node.h"
#include "components/bookmarks/test/bookmark_test_helpers.h"
#include "content/public/test/browser_task_environment.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "url/gurl.h"

namespace tangent {

namespace {

const char kSpaceUuidKey[] = "tangent.space_uuid";
const char kTabUuidKey[] = "tangent.tab_uuid";
const char kIconKey[] = "tangent.icon";

using Before = TangentSavedTabBridge::InsertBefore;

base::Uuid NewUuid() {
  return base::Uuid::GenerateRandomV4();
}

class CountingObserver final : public TangentSavedTabBridge::Observer {
 public:
  void OnTangentSavedTabsChanged(TangentSavedTabBridge*) override {
    ++changed;
  }
  void OnTangentSavedTabsDestroyed(TangentSavedTabBridge*) override {
    ++destroyed;
  }

  int changed = 0;
  int destroyed = 0;
};

class NestedRemovalObserver final
    : public bookmarks::BaseBookmarkModelObserver {
 public:
  NestedRemovalObserver(bookmarks::BookmarkModel* model,
                        const bookmarks::BookmarkNode* outer,
                        const bookmarks::BookmarkNode* nested)
      : model_(model), outer_(outer), nested_(nested) {
    model_->AddObserver(this);
  }
  ~NestedRemovalObserver() override { model_->RemoveObserver(this); }

  bool CanRemoveBookmarks(const bookmarks::BookmarkNode* parent,
                          size_t old_index,
                          const bookmarks::BookmarkNode* node,
                          const base::Location& location) override {
    if (node != outer_ || in_callback_) {
      return true;
    }
    in_callback_ = true;
    model_->Remove(nested_, bookmarks::metrics::BookmarkEditSource::kOther,
                   FROM_HERE);
    in_callback_ = false;
    return true;
  }

  void BookmarkModelChanged() override {}

 private:
  raw_ptr<bookmarks::BookmarkModel> model_;
  raw_ptr<const bookmarks::BookmarkNode> outer_;
  raw_ptr<const bookmarks::BookmarkNode> nested_;
  bool in_callback_ = false;
};

class TangentSavedTabBridgeTest : public testing::Test {
 protected:
  void SetUp() override {
    TestingProfile::Builder builder;
    builder.SetPath(base::CreateUniqueTempDirectoryScopedToTest());
    builder.AddTestingFactory(BookmarkModelFactory::GetInstance(),
                              BookmarkModelFactory::GetDefaultFactory());
    profile_ = builder.Build();
    space_id_ = NewUuid();
    other_space_id_ = NewUuid();
  }

  TangentSavedTabBridge* bridge() {
    return TangentSavedTabBridge::GetForProfile(profile_.get());
  }

  bookmarks::BookmarkModel* model() {
    return BookmarkModelFactory::GetForBrowserContext(profile_.get());
  }

  void WaitForModelLoad() {
    bookmarks::test::WaitForBookmarkModelToLoad(model());
  }

  // The Tangent root under other_node, as the durable structure defines it —
  // resolved independently of the bridge so tests can cross-check.
  const bookmarks::BookmarkNode* FindTangentRoot() {
    for (const auto& child : model()->other_node()->children()) {
      std::string value;
      if (child->is_folder() && child->GetMetaInfo("tangent.root", &value) &&
          value == "1") {
        return child.get();
      }
    }
    return nullptr;
  }

  const bookmarks::BookmarkNode* FindFavoritesFolder() {
    const bookmarks::BookmarkNode* root = FindTangentRoot();
    if (!root) {
      return nullptr;
    }
    for (const auto& child : root->children()) {
      std::string value;
      if (child->is_folder() &&
          child->GetMetaInfo("tangent.favorites", &value) && value == "1") {
        return child.get();
      }
    }
    return nullptr;
  }

  const bookmarks::BookmarkNode* FindSpaceFolder(const base::Uuid& space_id) {
    const bookmarks::BookmarkNode* root = FindTangentRoot();
    if (!root) {
      return nullptr;
    }
    for (const auto& child : root->children()) {
      std::string value;
      if (child->is_folder() && child->GetMetaInfo(kSpaceUuidKey, &value) &&
          value == space_id.AsLowercaseString()) {
        return child.get();
      }
    }
    return nullptr;
  }

  std::optional<base::Uuid> AddRow(
      const base::Uuid& tab_id,
      const std::string& url,
      std::optional<Before> before = std::nullopt) {
    return bridge()->AddRow(space_id_, "Work", GURL(url), u"row", before,
                            tab_id);
  }

  content::BrowserTaskEnvironment task_environment_;
  std::unique_ptr<TestingProfile> profile_;
  base::Uuid space_id_;
  base::Uuid other_space_id_;
};

TEST_F(TangentSavedTabBridgeTest, LifecycleGatesBeforeReady) {
  // The model load completes on the task runner; before that the bridge is
  // Loading and every read fails closed and every write refuses. A missing
  // folder before Ready means only "not loaded" — nothing may be created.
  TangentSavedTabBridge* saved = bridge();
  ASSERT_TRUE(saved);
  EXPECT_EQ(TangentSavedTabBridge::State::kLoading, saved->state());
  EXPECT_FALSE(saved->ready());
  EXPECT_FALSE(AddRow(NewUuid(), "https://example.com/").has_value());
  EXPECT_TRUE(saved->RowsForSpace(space_id_).empty());
  EXPECT_TRUE(saved->FavoriteRows().empty());
  EXPECT_FALSE(saved->RowForSavedId(space_id_, NewUuid()).has_value());
  EXPECT_FALSE(saved->RowForTabId(space_id_, NewUuid()).has_value());
  EXPECT_FALSE(saved->SpaceFolderUuid(space_id_).has_value());
  EXPECT_FALSE(saved->SetFavorite(space_id_, "Work", NewUuid(), true));

  WaitForModelLoad();
  EXPECT_TRUE(saved->ready());
  // Nothing was minted by the gated calls above.
  EXPECT_EQ(nullptr, FindTangentRoot());
  EXPECT_TRUE(AddRow(NewUuid(), "https://example.com/").has_value());
}

TEST_F(TangentSavedTabBridgeTest, LazyFolderCreationOnFirstWrite) {
  WaitForModelLoad();
  // Ready alone creates nothing: a space with no saved rows has no folder.
  EXPECT_EQ(nullptr, FindTangentRoot());
  EXPECT_FALSE(bridge()->SpaceFolderUuid(space_id_).has_value());

  ASSERT_TRUE(AddRow(NewUuid(), "https://example.com/").has_value());

  const bookmarks::BookmarkNode* root = FindTangentRoot();
  ASSERT_NE(nullptr, root);
  const bookmarks::BookmarkNode* space_folder = FindSpaceFolder(space_id_);
  ASSERT_NE(nullptr, space_folder);
  EXPECT_EQ(root, space_folder->parent());
  EXPECT_EQ(bridge()->SpaceFolderUuid(space_id_), space_folder->uuid());
  // The untouched space still has no folder, and the Favorites folder is
  // only minted by the first favorite write.
  EXPECT_EQ(nullptr, FindSpaceFolder(other_space_id_));
  EXPECT_FALSE(bridge()->SpaceFolderUuid(other_space_id_).has_value());
  EXPECT_EQ(nullptr, FindFavoritesFolder());
}

TEST_F(TangentSavedTabBridgeTest, AddRowAndRemoveRow) {
  WaitForModelLoad();
  const base::Uuid tab_a = NewUuid();
  const base::Uuid tab_b = NewUuid();
  std::optional<base::Uuid> saved_a = AddRow(tab_a, "https://a.example/");
  ASSERT_TRUE(saved_a.has_value());
  // Position 0 inserts before the existing row.
  std::optional<base::Uuid> saved_b =
      AddRow(tab_b, "https://b.example/", /*position=*/0);
  ASSERT_TRUE(saved_b.has_value());

  std::vector<TangentSavedTabBridge::Row> rows =
      bridge()->RowsForSpace(space_id_);
  ASSERT_EQ(2u, rows.size());
  EXPECT_EQ(*saved_b, rows[0].saved_id);
  EXPECT_EQ(tab_b, rows[0].tab_id);
  EXPECT_EQ(GURL("https://b.example/"), rows[0].url);
  EXPECT_FALSE(rows[0].is_favorite);
  EXPECT_EQ(*saved_a, rows[1].saved_id);
  EXPECT_EQ(tab_a, rows[1].tab_id);

  std::optional<TangentSavedTabBridge::Row> by_saved =
      bridge()->RowForSavedId(space_id_, *saved_a);
  ASSERT_TRUE(by_saved.has_value());
  EXPECT_EQ(tab_a, by_saved->tab_id);
  std::optional<TangentSavedTabBridge::Row> by_tab =
      bridge()->RowForTabId(space_id_, tab_b);
  ASSERT_TRUE(by_tab.has_value());
  EXPECT_EQ(*saved_b, by_tab->saved_id);

  EXPECT_TRUE(bridge()->RemoveRow(space_id_, *saved_a));
  EXPECT_FALSE(bridge()->RowForSavedId(space_id_, *saved_a).has_value());
  EXPECT_EQ(1u, bridge()->RowsForSpace(space_id_).size());
  // A second remove of the same id is a clean failure, not a crash.
  EXPECT_FALSE(bridge()->RemoveRow(space_id_, *saved_a));
}

// A durable identity is asserted idempotently but never rewritten, and one tab
// identity binds at most one row across the whole profile.
TEST_F(TangentSavedTabBridgeTest, TabIdentityIsUniqueAcrossProfile) {
  WaitForModelLoad();
  const base::Uuid tab_id = NewUuid();
  std::optional<base::Uuid> saved = AddRow(tab_id, "https://a.example/");
  ASSERT_TRUE(saved.has_value());

  // Idempotent re-add in the same space resolves to the existing row.
  EXPECT_EQ(saved, AddRow(tab_id, "https://elsewhere.example/"));
  EXPECT_EQ(1u, bridge()->RowsForSpace(space_id_).size());

  // The same identity may not be bound into another space's container.
  EXPECT_FALSE(bridge()
                   ->AddRow(other_space_id_, "Personal",
                            GURL("https://b.example/"), u"row", std::nullopt,
                            tab_id)
                   .has_value());
  EXPECT_EQ(nullptr, FindSpaceFolder(other_space_id_));

  // A favorited row keeps satisfying the same-identity resolution (favorites
  // materialize into the current space).
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *saved, true));
  EXPECT_EQ(saved, AddRow(tab_id, "https://elsewhere.example/"));
  EXPECT_TRUE(bridge()->RowsForSpace(space_id_).empty());
}

TEST_F(TangentSavedTabBridgeTest,
       SetFavoriteMovesBetweenFoldersPreservingIdentity) {
  WaitForModelLoad();
  const base::Uuid tab_id = NewUuid();
  std::optional<base::Uuid> saved = AddRow(tab_id, "https://a.example/");
  ASSERT_TRUE(saved.has_value());

  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *saved, true));
  // Membership is the only favorite fact: the row left the space folder and
  // lives in the Favorites folder, same node uuid, same tab binding.
  EXPECT_TRUE(bridge()->RowsForSpace(space_id_).empty());
  std::vector<TangentSavedTabBridge::Row> favorites = bridge()->FavoriteRows();
  ASSERT_EQ(1u, favorites.size());
  EXPECT_EQ(*saved, favorites[0].saved_id);
  EXPECT_EQ(tab_id, favorites[0].tab_id);
  EXPECT_TRUE(favorites[0].is_favorite);
  const bookmarks::BookmarkNode* favorites_folder = FindFavoritesFolder();
  ASSERT_NE(nullptr, favorites_folder);
  ASSERT_EQ(1u, favorites_folder->children().size());
  std::string bound;
  ASSERT_TRUE(
      favorites_folder->children()[0]->GetMetaInfo(kTabUuidKey, &bound));
  EXPECT_EQ(tab_id.AsLowercaseString(), bound);

  // Favoriting an already-favorite row is an idempotent success.
  EXPECT_TRUE(bridge()->SetFavorite(space_id_, "Work", *saved, true));
  EXPECT_EQ(1u, bridge()->FavoriteRows().size());

  // Unfavoriting moves it into the CURRENT space's folder.
  ASSERT_TRUE(
      bridge()->SetFavorite(other_space_id_, "Personal", *saved, false));
  EXPECT_TRUE(bridge()->FavoriteRows().empty());
  std::vector<TangentSavedTabBridge::Row> rows =
      bridge()->RowsForSpace(other_space_id_);
  ASSERT_EQ(1u, rows.size());
  EXPECT_EQ(*saved, rows[0].saved_id);
  EXPECT_EQ(tab_id, rows[0].tab_id);
  EXPECT_FALSE(rows[0].is_favorite);
}

TEST_F(TangentSavedTabBridgeTest,
       MoveFavoriteToFolderCommitsMembershipAndExactPlacementTogether) {
  WaitForModelLoad();
  const base::Uuid tab_id = NewUuid();
  const std::optional<base::Uuid> saved =
      AddRow(tab_id, "https://atomic-folder-drop.example/");
  ASSERT_TRUE(saved);
  const std::optional<base::Uuid> folder =
      bridge()->CreateFolder(space_id_, "Work", u"Target");
  ASSERT_TRUE(folder);
  const std::optional<base::Uuid> before =
      AddRow(NewUuid(), "https://atomic-folder-before.example/");
  const std::optional<base::Uuid> after =
      AddRow(NewUuid(), "https://atomic-folder-after.example/");
  ASSERT_TRUE(before);
  ASSERT_TRUE(after);
  ASSERT_TRUE(bridge()->MoveRow(space_id_, *before, folder, std::nullopt));
  ASSERT_TRUE(bridge()->MoveRow(space_id_, *after, folder, std::nullopt));
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *saved, true));

  // An anchor outside the destination folder refuses with nothing moved.
  EXPECT_FALSE(bridge()->MoveFavoriteToFolder(space_id_, *saved, folder,
                                              Before(*saved)));
  EXPECT_EQ(bridge()->FavoriteRows().size(), 1u);
  ASSERT_TRUE(bridge()->MoveFavoriteToFolder(space_id_, *saved, folder,
                                             Before(*after)));

  EXPECT_TRUE(bridge()->FavoriteRows().empty());
  const bookmarks::BookmarkNode* space = FindSpaceFolder(space_id_);
  ASSERT_NE(space, nullptr);
  const auto folder_it =
      std::ranges::find(space->children(), *folder,
                        [](const auto& child) { return child->uuid(); });
  ASSERT_NE(folder_it, space->children().end());
  ASSERT_EQ((*folder_it)->children().size(), 3u);
  EXPECT_EQ((*folder_it)->children()[0]->uuid(), *before);
  EXPECT_EQ((*folder_it)->children()[1]->uuid(), *saved);
  EXPECT_EQ((*folder_it)->children()[2]->uuid(), *after);
  const std::optional<TangentSavedTabBridge::Row> row =
      bridge()->RowForSavedId(space_id_, *saved);
  ASSERT_TRUE(row);
  EXPECT_FALSE(row->is_favorite);
  EXPECT_EQ(row->tab_id, tab_id);
}

TEST_F(TangentSavedTabBridgeTest,
       FavoriteTransactionSuppressionCoalescesObserverFanout) {
  WaitForModelLoad();
  const base::Uuid tab_id = NewUuid();
  const std::optional<base::Uuid> saved = AddRow(tab_id, "https://a.example/");
  ASSERT_TRUE(saved);
  CountingObserver observer;
  bridge()->AddObserver(&observer);
  ASSERT_EQ(observer.changed, 1);

  ASSERT_TRUE(bridge()->BeginFavoriteTransactionProjectionSuppression());
  EXPECT_TRUE(
      TangentSavedTabBridge::IsFavoriteTransactionProjectionSuppressed());
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *saved, true));
  EXPECT_EQ(observer.changed, 1);
  bridge()->EndFavoriteTransactionProjectionSuppression();

  EXPECT_FALSE(
      TangentSavedTabBridge::IsFavoriteTransactionProjectionSuppressed());
  EXPECT_EQ(observer.changed, 2);
  bridge()->RemoveObserver(&observer);
}

TEST_F(TangentSavedTabBridgeTest, FavoritesOrderIsChildOrder) {
  WaitForModelLoad();
  std::optional<base::Uuid> a = AddRow(NewUuid(), "https://a.example/");
  std::optional<base::Uuid> b = AddRow(NewUuid(), "https://b.example/");
  std::optional<base::Uuid> c = AddRow(NewUuid(), "https://c.example/");
  ASSERT_TRUE(a && b && c);
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *a, true));
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *b, true));
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *c, true));

  std::vector<TangentSavedTabBridge::Row> favorites = bridge()->FavoriteRows();
  ASSERT_EQ(3u, favorites.size());
  EXPECT_EQ(*a, favorites[0].saved_id);
  EXPECT_EQ(*b, favorites[1].saved_id);
  EXPECT_EQ(*c, favorites[2].saved_id);

  // Reordering the folder's children IS reordering the favorites.
  const bookmarks::BookmarkNode* favorites_folder = FindFavoritesFolder();
  ASSERT_NE(nullptr, favorites_folder);
  model()->Move(favorites_folder->children()[2].get(), favorites_folder, 0);
  favorites = bridge()->FavoriteRows();
  ASSERT_EQ(3u, favorites.size());
  EXPECT_EQ(*c, favorites[0].saved_id);
  EXPECT_EQ(*a, favorites[1].saved_id);
  EXPECT_EQ(*b, favorites[2].saved_id);
}

TEST_F(TangentSavedTabBridgeTest, RowLookupsSearchFavoritesFromAnySpace) {
  WaitForModelLoad();
  const base::Uuid tab_id = NewUuid();
  std::optional<base::Uuid> saved = AddRow(tab_id, "https://a.example/");
  ASSERT_TRUE(saved.has_value());
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *saved, true));

  // A profile-level favorite resolves through ANY of the profile's spaces —
  // that is what lets it materialize into the current committed space.
  std::optional<TangentSavedTabBridge::Row> by_saved =
      bridge()->RowForSavedId(other_space_id_, *saved);
  ASSERT_TRUE(by_saved.has_value());
  EXPECT_TRUE(by_saved->is_favorite);
  std::optional<TangentSavedTabBridge::Row> by_tab =
      bridge()->RowForTabId(other_space_id_, tab_id);
  ASSERT_TRUE(by_tab.has_value());
  EXPECT_EQ(*saved, by_tab->saved_id);

  // A non-favorite row of one space does NOT resolve through another space.
  const base::Uuid plain_tab = NewUuid();
  std::optional<base::Uuid> plain = AddRow(plain_tab, "https://b.example/");
  ASSERT_TRUE(plain.has_value());
  EXPECT_FALSE(bridge()->RowForSavedId(other_space_id_, *plain).has_value());
  EXPECT_FALSE(bridge()->RowForTabId(other_space_id_, plain_tab).has_value());
}

TEST_F(TangentSavedTabBridgeTest, DuplicateTabBindingIsDeconflictedAtIngress) {
  WaitForModelLoad();
  const base::Uuid tab_id = NewUuid();
  const std::optional<base::Uuid> original =
      AddRow(tab_id, "https://a.example/");
  ASSERT_TRUE(original.has_value());
  // Simulate a sync-materialized duplicate binding: a second row carrying
  // the same tangent.tab_uuid meta_info.
  const bookmarks::BookmarkNode* folder = FindSpaceFolder(space_id_);
  ASSERT_NE(nullptr, folder);
  bookmarks::BookmarkNode::MetaInfoMap meta;
  meta[kTabUuidKey] = tab_id.AsLowercaseString();
  const bookmarks::BookmarkNode* duplicate =
      model()->AddURL(folder, folder->children().size(), u"dup",
                      GURL("https://dup.example/"), &meta);
  ASSERT_NE(nullptr, duplicate);

  // Synced identity is profile-scoped hostile input. The newly arriving row
  // is deconflicted before observers can project it, preserving the existing
  // row's binding and giving the newcomer a distinct durable identity.
  std::string deconflicted_value;
  ASSERT_TRUE(duplicate->GetMetaInfo(kTabUuidKey, &deconflicted_value));
  const base::Uuid deconflicted =
      base::Uuid::ParseLowercase(deconflicted_value);
  ASSERT_TRUE(deconflicted.is_valid());
  EXPECT_NE(tab_id, deconflicted);

  const std::optional<TangentSavedTabBridge::Row> original_row =
      bridge()->RowForTabId(space_id_, tab_id);
  ASSERT_TRUE(original_row.has_value());
  EXPECT_EQ(*original, original_row->saved_id);
  const std::optional<TangentSavedTabBridge::Row> duplicate_row =
      bridge()->RowForTabId(space_id_, deconflicted);
  ASSERT_TRUE(duplicate_row.has_value());
  EXPECT_EQ(duplicate->uuid(), duplicate_row->saved_id);
}

TEST_F(TangentSavedTabBridgeTest, SpaceFolderConflictFailsClosed) {
  WaitForModelLoad();
  ASSERT_TRUE(AddRow(NewUuid(), "https://a.example/").has_value());
  const bookmarks::BookmarkNode* root = FindTangentRoot();
  ASSERT_NE(nullptr, root);
  // A duplicate folder claiming the same space uuid (e.g. two devices raced
  // the first write through sync).
  bookmarks::BookmarkNode::MetaInfoMap meta;
  meta[kSpaceUuidKey] = space_id_.AsLowercaseString();
  ASSERT_NE(nullptr, model()->AddFolder(root, root->children().size(),
                                        u"Work (dup)", &meta));

  EXPECT_FALSE(bridge()->SpaceFolderUuid(space_id_).has_value());
  EXPECT_TRUE(bridge()->RowsForSpace(space_id_).empty());
  EXPECT_FALSE(bridge()->RowForTabId(space_id_, NewUuid()).has_value());
  // Writes refuse too: never mint a third folder next to a corrupt pair.
  EXPECT_FALSE(AddRow(NewUuid(), "https://b.example/").has_value());
}

TEST_F(TangentSavedTabBridgeTest, NormalizeMintsIdentityForSyncCreatedRows) {
  WaitForModelLoad();
  ASSERT_TRUE(AddRow(NewUuid(), "https://a.example/").has_value());
  const bookmarks::BookmarkNode* folder = FindSpaceFolder(space_id_);
  ASSERT_NE(nullptr, folder);

  // A row landing without local identity (sync-created) is minted a
  // tangent.tab_uuid at the observation edge — including rows nested in
  // user folders.
  const bookmarks::BookmarkNode* synced =
      model()->AddURL(folder, folder->children().size(), u"synced",
                      GURL("https://synced.example/"));
  ASSERT_NE(nullptr, synced);
  std::string minted;
  ASSERT_TRUE(synced->GetMetaInfo(kTabUuidKey, &minted));
  EXPECT_TRUE(base::Uuid::ParseLowercase(minted).is_valid());

  const bookmarks::BookmarkNode* nested_folder =
      model()->AddFolder(folder, folder->children().size(), u"reading");
  ASSERT_NE(nullptr, nested_folder);
  const bookmarks::BookmarkNode* nested_row = model()->AddURL(
      nested_folder, 0, u"nested", GURL("https://nested.example/"));
  ASSERT_NE(nullptr, nested_row);
  std::string nested_minted;
  ASSERT_TRUE(nested_row->GetMetaInfo(kTabUuidKey, &nested_minted));
  EXPECT_TRUE(base::Uuid::ParseLowercase(nested_minted).is_valid());

  // Existing identity is never rewritten by normalization passes.
  // 4 entries: 3 URL rows + the nested user folder (RowsForSpace emits
  // folder rows depth-first since the saved-folders feature; see
  // RowsForSpaceEmitsFoldersDepthFirst).
  const std::vector<TangentSavedTabBridge::Row> rows =
      bridge()->RowsForSpace(space_id_);
  ASSERT_EQ(4u, rows.size());
  std::string after;
  ASSERT_TRUE(synced->GetMetaInfo(kTabUuidKey, &after));
  EXPECT_EQ(minted, after);
}

TEST_F(TangentSavedTabBridgeTest,
       ArbitraryDepthAndWideTreesRemainVisibleNormalizedAndSaveable) {
  WaitForModelLoad();
  ASSERT_TRUE(AddRow(NewUuid(), "https://seed.example/").has_value());
  const bookmarks::BookmarkNode* space = FindSpaceFolder(space_id_);
  ASSERT_NE(nullptr, space);

  const bookmarks::BookmarkNode* parent = space;
  const bookmarks::BookmarkNode* shallow_row = nullptr;
  const bookmarks::BookmarkNode* deep_row = nullptr;
  for (int depth = 0; depth < 70; ++depth) {
    parent = model()->AddFolder(parent, parent->children().size(), u"deep");
    ASSERT_NE(nullptr, parent);
    const bookmarks::BookmarkNode* row =
        model()->AddURL(parent, parent->children().size(), u"row",
                        GURL("https://deep.example/" + std::to_string(depth)));
    ASSERT_NE(nullptr, row);
    model()->DeleteNodeMetaInfo(row, kTabUuidKey);
    if (depth == 2) {
      shallow_row = row;
    }
    deep_row = row;
  }
  ASSERT_NE(nullptr, shallow_row);
  ASSERT_NE(nullptr, deep_row);

  // Re-run the same whole-subtree pass used after sync/model load. User
  // folders are arbitrarily nested, so both ends of the valid tree must be
  // normalized and projected.
  bridge()->BookmarkModelLoaded(/*ids_reassigned=*/false);
  std::string value;
  EXPECT_TRUE(shallow_row->GetMetaInfo(kTabUuidKey, &value));
  EXPECT_TRUE(deep_row->GetMetaInfo(kTabUuidKey, &value));

  const bookmarks::BookmarkNode* wide =
      model()->AddFolder(space, space->children().size(), u"wide");
  ASSERT_NE(nullptr, wide);
  const bookmarks::BookmarkNode* first_wide = nullptr;
  const bookmarks::BookmarkNode* last_wide = nullptr;
  for (int i = 0; i < 4200; ++i) {
    const bookmarks::BookmarkNode* row =
        model()->AddURL(wide, wide->children().size(), u"wide row",
                        GURL("https://wide.example/" + std::to_string(i)));
    ASSERT_NE(nullptr, row);
    model()->DeleteNodeMetaInfo(row, kTabUuidKey);
    first_wide = first_wide ? first_wide : row;
    last_wide = row;
  }
  bridge()->BookmarkModelLoaded(/*ids_reassigned=*/false);
  EXPECT_TRUE(first_wide->GetMetaInfo(kTabUuidKey, &value));
  EXPECT_TRUE(last_wide->GetMetaInfo(kTabUuidKey, &value));

  const std::vector<TangentSavedTabBridge::Row> rows =
      bridge()->RowsForSpace(space_id_);
  EXPECT_EQ(rows.size(), 4342u);
  EXPECT_TRUE(
      std::ranges::any_of(rows, [&](const TangentSavedTabBridge::Row& row) {
        return row.saved_id == deep_row->uuid();
      }));
  EXPECT_TRUE(
      std::ranges::any_of(rows, [&](const TangentSavedTabBridge::Row& row) {
        return row.saved_id == last_wide->uuid();
      }));

  const base::Uuid unrelated_identity = NewUuid();
  EXPECT_TRUE(AddRow(unrelated_identity, "https://after-deep-tree.example/")
                  .has_value());

  // A tail row claiming the live UUID must resolve idempotently, never mint a
  // second bookmark with the same identity. The unrelated successful add
  // above proves this assertion is not an incidental result of a globally
  // failed scan caused by the deep branch.
  const base::Uuid tail_identity = NewUuid();
  model()->SetNodeMetaInfo(last_wide, kTabUuidKey,
                           tail_identity.AsLowercaseString());
  const size_t direct_children_before = space->children().size();
  EXPECT_EQ(AddRow(tail_identity, "https://duplicate-tail.example/"),
            std::optional<base::Uuid>(last_wide->uuid()));
  EXPECT_EQ(direct_children_before, space->children().size());
}

TEST_F(TangentSavedTabBridgeTest,
       DeepExternalFavoritesDeletionRestoresCompleteAuthorityReceipt) {
  WaitForModelLoad();
  const base::Uuid live_tab = NewUuid();
  const std::optional<base::Uuid> live_saved =
      AddRow(live_tab, "https://deep-removal-live.example/");
  ASSERT_TRUE(live_saved);
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *live_saved, true));
  const bookmarks::BookmarkNode* favorites = FindFavoritesFolder();
  ASSERT_NE(favorites, nullptr);
  const base::Uuid favorites_id = favorites->uuid();

  const bookmarks::BookmarkNode* parent = favorites;
  for (int depth = 0; depth < 70; ++depth) {
    parent =
        model()->AddFolder(parent, parent->children().size(), u"deep receipt");
    ASSERT_NE(parent, nullptr);
  }

  // This isolated fixture has no workspace catalog target, so the live
  // demotion rejects. The bridge must still enter that transaction and replay
  // the complete bookmark receipt; an unrelated deep branch cannot skip it.
  model()->Remove(favorites, bookmarks::metrics::BookmarkEditSource::kOther,
                  FROM_HERE);
  task_environment_.RunUntilIdle();

  const bookmarks::BookmarkNode* restored = FindFavoritesFolder();
  ASSERT_NE(restored, nullptr);
  EXPECT_EQ(restored->uuid(), favorites_id);
  ASSERT_EQ(restored->children().size(), 2u);
  const bookmarks::BookmarkNode* restored_deep = restored->children()[1].get();
  for (int depth = 0; depth < 70; ++depth) {
    ASSERT_TRUE(restored_deep->is_folder());
    if (depth != 69) {
      ASSERT_EQ(restored_deep->children().size(), 1u);
      restored_deep = restored_deep->children().front().get();
    }
  }
  const std::optional<TangentSavedTabBridge::Row> restored_live =
      bridge()->RowForSavedId(space_id_, *live_saved);
  ASSERT_TRUE(restored_live);
  EXPECT_TRUE(restored_live->is_favorite);
  EXPECT_EQ(restored_live->tab_id, live_tab);
}

TEST_F(TangentSavedTabBridgeTest,
       RemovalBeyondTraversalCeilingIsDeclinedBeforeAuthorityChanges) {
  WaitForModelLoad();
  const base::Uuid live_tab = NewUuid();
  const std::optional<base::Uuid> live_saved =
      AddRow(live_tab, "https://bounded-removal-live.example/");
  ASSERT_TRUE(live_saved);
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *live_saved, true));
  const bookmarks::BookmarkNode* favorites = FindFavoritesFolder();
  ASSERT_NE(favorites, nullptr);
  const base::Uuid favorites_id = favorites->uuid();
  const bookmarks::BookmarkNode* folder =
      model()->AddFolder(favorites, favorites->children().size(), u"bounded");
  ASSERT_NE(folder, nullptr);
  ASSERT_NE(
      model()->AddURL(folder, 0, u"one", GURL("https://bounded-one.example/")),
      nullptr);
  ASSERT_NE(
      model()->AddURL(folder, 1, u"two", GURL("https://bounded-two.example/")),
      nullptr);
  const std::vector<TangentSavedTabBridge::Row> rows_before =
      bridge()->FavoriteRows();
  ASSERT_EQ(rows_before.size(), 3u);
  bridge()->SetTraversalNodeLimitForTesting(3);

  model()->Remove(favorites, bookmarks::metrics::BookmarkEditSource::kOther,
                  FROM_HERE);
  task_environment_.RunUntilIdle();

  const bookmarks::BookmarkNode* still_present = FindFavoritesFolder();
  ASSERT_NE(still_present, nullptr);
  EXPECT_EQ(still_present->uuid(), favorites_id);
  ASSERT_EQ(still_present->children().size(), 2u);
  const std::vector<TangentSavedTabBridge::Row> rows_after =
      bridge()->FavoriteRows();
  ASSERT_EQ(rows_after.size(), rows_before.size());
  for (size_t i = 0; i < rows_before.size(); ++i) {
    EXPECT_EQ(rows_after[i].saved_id, rows_before[i].saved_id);
    EXPECT_EQ(rows_after[i].tab_id, rows_before[i].tab_id);
  }
}

TEST_F(TangentSavedTabBridgeTest,
       BulkRemovalDeclinesWholeOperationWhileTangentAuthorityExists) {
  WaitForModelLoad();
  const base::Uuid tab_id = NewUuid();
  const std::optional<base::Uuid> saved =
      AddRow(tab_id, "https://bulk-protected.example/");
  ASSERT_TRUE(saved);
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *saved, true));
  const bookmarks::BookmarkNode* ordinary =
      model()->AddURL(model()->bookmark_bar_node(), 0, u"ordinary",
                      GURL("https://ordinary-bookmark.example/"));
  ASSERT_NE(ordinary, nullptr);
  const base::Uuid ordinary_id = ordinary->uuid();

  model()->RemoveAllUserBookmarks(FROM_HERE);
  task_environment_.RunUntilIdle();

  ASSERT_NE(FindTangentRoot(), nullptr);
  ASSERT_NE(FindFavoritesFolder(), nullptr);
  ASSERT_EQ(bridge()->FavoriteRows().size(), 1u);
  EXPECT_EQ(bridge()->FavoriteRows()[0].saved_id, *saved);
  ASSERT_EQ(model()->bookmark_bar_node()->children().size(), 1u);
  EXPECT_EQ(model()->bookmark_bar_node()->children()[0]->uuid(), ordinary_id);
}

TEST_F(TangentSavedTabBridgeTest,
       NestedForeignRemovalCannotClobberOuterFavoritePreflight) {
  WaitForModelLoad();
  const base::Uuid tab_id = NewUuid();
  const std::optional<base::Uuid> saved =
      AddRow(tab_id, "https://nested-preflight.example/");
  ASSERT_TRUE(saved);
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *saved, true));
  const bookmarks::BookmarkNode* favorites = FindFavoritesFolder();
  ASSERT_NE(favorites, nullptr);
  const base::Uuid favorites_id = favorites->uuid();
  const bookmarks::BookmarkNode* ordinary = model()->AddURL(
      model()->bookmark_bar_node(), 0, u"nested foreign removal",
      GURL("https://nested-ordinary.example/"));
  ASSERT_NE(ordinary, nullptr);
  const base::Uuid ordinary_id = ordinary->uuid();
  NestedRemovalObserver nested_removal(model(), favorites, ordinary);

  model()->Remove(favorites, bookmarks::metrics::BookmarkEditSource::kOther,
                  FROM_HERE);
  task_environment_.RunUntilIdle();

  EXPECT_EQ(model()->GetNodeByUuid(
                ordinary_id, bookmarks::BookmarkModel::NodeTypeForUuidLookup::
                                 kLocalOrSyncableNodes),
            nullptr);
  const bookmarks::BookmarkNode* restored = FindFavoritesFolder();
  ASSERT_NE(restored, nullptr);
  EXPECT_EQ(restored->uuid(), favorites_id);
  ASSERT_EQ(bridge()->FavoriteRows().size(), 1u);
  EXPECT_EQ(bridge()->FavoriteRows()[0].saved_id, *saved);
}

TEST_F(TangentSavedTabBridgeTest, RowsForSpaceEmitsFoldersDepthFirst) {
  WaitForModelLoad();
  const base::Uuid tab_top = NewUuid();
  ASSERT_TRUE(AddRow(tab_top, "https://top.example/").has_value());
  const bookmarks::BookmarkNode* folder = FindSpaceFolder(space_id_);
  ASSERT_NE(nullptr, folder);
  const bookmarks::BookmarkNode* nested =
      model()->AddFolder(folder, folder->children().size(), u"nested");
  ASSERT_NE(nullptr, nested);
  const bookmarks::BookmarkNode* nested_row =
      model()->AddURL(nested, 0, u"deep", GURL("https://deep.example/"));
  ASSERT_NE(nullptr, nested_row);
  const base::Uuid tab_tail = NewUuid();
  ASSERT_TRUE(AddRow(tab_tail, "https://tail.example/").has_value());

  // Depth-first with folder rows: top, [nested], deep, tail. The folder row
  // carries the folder node's uuid as its saved id and no tab identity; the
  // flat order + depth encode the tree.
  std::vector<TangentSavedTabBridge::Row> rows =
      bridge()->RowsForSpace(space_id_);
  ASSERT_EQ(4u, rows.size());
  EXPECT_EQ(GURL("https://top.example/"), rows[0].url);
  EXPECT_FALSE(rows[0].is_folder);
  EXPECT_EQ(0, rows[0].depth);
  EXPECT_TRUE(rows[1].is_folder);
  EXPECT_EQ(nested->uuid(), rows[1].saved_id);
  EXPECT_EQ(u"nested", rows[1].title);
  EXPECT_EQ(0, rows[1].depth);
  EXPECT_FALSE(rows[1].tab_id.is_valid());
  EXPECT_EQ(GURL("https://deep.example/"), rows[2].url);
  EXPECT_EQ(1, rows[2].depth);
  EXPECT_EQ(GURL("https://tail.example/"), rows[3].url);
  EXPECT_EQ(0, rows[3].depth);
  // The nested row resolves by its minted identity like any other.
  ASSERT_TRUE(rows[2].tab_id.is_valid());
  EXPECT_TRUE(bridge()->RowForTabId(space_id_, rows[2].tab_id).has_value());
}

TEST_F(TangentSavedTabBridgeTest, CreateAndRenameFolder) {
  WaitForModelLoad();
  // Create mints the root/space folders lazily, appends at the end, and
  // returns the folder node's uuid.
  std::optional<base::Uuid> folder_id =
      bridge()->CreateFolder(space_id_, "Work", u"New Folder");
  ASSERT_TRUE(folder_id.has_value());
  const bookmarks::BookmarkNode* space_folder = FindSpaceFolder(space_id_);
  ASSERT_NE(nullptr, space_folder);
  ASSERT_EQ(1u, space_folder->children().size());
  EXPECT_EQ(*folder_id, space_folder->children()[0]->uuid());
  EXPECT_EQ(u"New Folder", space_folder->children()[0]->GetTitle());

  // The folder projects as a row.
  std::vector<TangentSavedTabBridge::Row> rows =
      bridge()->RowsForSpace(space_id_);
  ASSERT_EQ(1u, rows.size());
  EXPECT_TRUE(rows[0].is_folder);
  EXPECT_EQ(*folder_id, rows[0].saved_id);

  // Rename commits through the model; empty names refuse.
  EXPECT_TRUE(bridge()->RenameNode(space_id_, *folder_id, u"Research",
                                   /*expect_folder=*/true));
  EXPECT_EQ(u"Research", space_folder->children()[0]->GetTitle());
  EXPECT_FALSE(bridge()->RenameNode(space_id_, *folder_id, u"",
                                    /*expect_folder=*/true));
  // The space folder itself and unknown uuids refuse.
  EXPECT_FALSE(
      bridge()->RenameNode(space_id_, space_folder->uuid(), u"nope",
                           /*expect_folder=*/true));
  EXPECT_FALSE(bridge()->RenameNode(space_id_, NewUuid(), u"nope",
                                    /*expect_folder=*/true));
  // Empty create names refuse too.
  EXPECT_FALSE(bridge()->CreateFolder(space_id_, "Work", u"").has_value());
}

TEST_F(TangentSavedTabBridgeTest, RenameSavedRowUsesBookmarkTitleGateway) {
  WaitForModelLoad();
  const std::optional<base::Uuid> saved_id =
      AddRow(NewUuid(), "https://rename-saved.example/");
  ASSERT_TRUE(saved_id);

  EXPECT_TRUE(bridge()->RenameNode(space_id_, *saved_id, u"Renamed row",
                                   /*expect_folder=*/false));
  const std::optional<TangentSavedTabBridge::Row> renamed =
      bridge()->RowForSavedId(space_id_, *saved_id);
  ASSERT_TRUE(renamed);
  EXPECT_EQ(renamed->title, u"Renamed row");
  EXPECT_FALSE(bridge()->RenameNode(space_id_, *saved_id, u"",
                                    /*expect_folder=*/false));
  EXPECT_FALSE(bridge()->RenameNode(space_id_, *saved_id, u"Wrong kind",
                                    /*expect_folder=*/true));

  ASSERT_TRUE(bridge()->RemoveRow(space_id_, *saved_id));
  EXPECT_FALSE(bridge()->RenameNode(space_id_, *saved_id, u"Deleted target",
                                    /*expect_folder=*/false));
}

TEST_F(TangentSavedTabBridgeTest, FolderIconUsesSyncedMetaInfoGrammar) {
  WaitForModelLoad();
  const std::optional<base::Uuid> folder_id =
      bridge()->CreateFolder(space_id_, "Work", u"Research");
  ASSERT_TRUE(folder_id);

  ASSERT_TRUE(
      bridge()->SetFolderIcon(space_id_, *folder_id, "phosphor:folder-open"));
  std::optional<TangentSavedTabBridge::FolderInfo> info =
      bridge()->GetFolderInfo(space_id_, *folder_id);
  ASSERT_TRUE(info);
  EXPECT_EQ("phosphor:folder-open", info->icon);
  std::vector<TangentSavedTabBridge::Row> rows =
      bridge()->RowsForSpace(space_id_);
  ASSERT_EQ(1u, rows.size());
  EXPECT_EQ("phosphor:folder-open", rows[0].icon);

  const bookmarks::BookmarkNode* node = model()->GetNodeByUuid(
      *folder_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(nullptr, node);
  std::string stored;
  ASSERT_TRUE(node->GetMetaInfo(kIconKey, &stored));
  EXPECT_EQ("phosphor:folder-open", stored);

  ASSERT_TRUE(bridge()->SetFolderIcon(space_id_, *folder_id, "🧪"));
  EXPECT_EQ("🧪", bridge()->RowsForSpace(space_id_)[0].icon);
  ASSERT_TRUE(bridge()->SetFolderIcon(space_id_, *folder_id, ""));
  EXPECT_TRUE(bridge()->RowsForSpace(space_id_)[0].icon.empty());
  EXPECT_FALSE(node->GetMetaInfo(kIconKey, &stored));
}

TEST_F(TangentSavedTabBridgeTest,
       DeleteFolderPromotesChildrenInOrderAndCoalescesProjection) {
  WaitForModelLoad();
  const std::optional<base::Uuid> before =
      AddRow(NewUuid(), "https://before.example/");
  const std::optional<base::Uuid> folder_id =
      bridge()->CreateFolder(space_id_, "Work", u"Research");
  const std::optional<base::Uuid> first =
      AddRow(NewUuid(), "https://first.example/");
  const std::optional<base::Uuid> nested_id =
      bridge()->CreateFolder(space_id_, "Work", u"Nested");
  const std::optional<base::Uuid> nested_row =
      AddRow(NewUuid(), "https://nested.example/");
  const std::optional<base::Uuid> after =
      AddRow(NewUuid(), "https://after.example/");
  ASSERT_TRUE(before && folder_id && first && nested_id && nested_row && after);
  ASSERT_TRUE(bridge()->MoveRow(space_id_, *first, folder_id, std::nullopt));
  ASSERT_TRUE(
      bridge()->MoveRow(space_id_, *nested_id, folder_id, std::nullopt));
  ASSERT_TRUE(
      bridge()->MoveRow(space_id_, *nested_row, nested_id, std::nullopt));

  std::optional<TangentSavedTabBridge::FolderInfo> info =
      bridge()->GetFolderInfo(space_id_, *folder_id);
  ASSERT_TRUE(info);
  EXPECT_EQ(3u, info->descendant_count);

  CountingObserver observer;
  bridge()->AddObserver(&observer);
  ASSERT_EQ(1, observer.changed);
  ASSERT_TRUE(bridge()->DeleteFolderPromotingChildren(space_id_, *folder_id));
  EXPECT_EQ(2, observer.changed);
  bridge()->RemoveObserver(&observer);

  const std::vector<TangentSavedTabBridge::Row> rows =
      bridge()->RowsForSpace(space_id_);
  ASSERT_EQ(5u, rows.size());
  EXPECT_EQ(*before, rows[0].saved_id);
  EXPECT_EQ(*first, rows[1].saved_id);
  EXPECT_EQ(*nested_id, rows[2].saved_id);
  EXPECT_TRUE(rows[2].is_folder);
  EXPECT_EQ(*nested_row, rows[3].saved_id);
  EXPECT_EQ(1, rows[3].depth);
  EXPECT_EQ(*after, rows[4].saved_id);
}

TEST_F(TangentSavedTabBridgeTest, DeleteFolderWithContentsRemovesSubtree) {
  WaitForModelLoad();
  const std::optional<base::Uuid> before =
      AddRow(NewUuid(), "https://before.example/");
  const std::optional<base::Uuid> folder_id =
      bridge()->CreateFolder(space_id_, "Work", u"Research");
  const std::optional<base::Uuid> child =
      AddRow(NewUuid(), "https://child.example/");
  const std::optional<base::Uuid> after =
      AddRow(NewUuid(), "https://after.example/");
  ASSERT_TRUE(before && folder_id && child && after);
  ASSERT_TRUE(bridge()->MoveRow(space_id_, *child, folder_id, std::nullopt));

  ASSERT_TRUE(bridge()->DeleteFolderWithContents(space_id_, *folder_id));
  const std::vector<TangentSavedTabBridge::Row> rows =
      bridge()->RowsForSpace(space_id_);
  ASSERT_EQ(2u, rows.size());
  EXPECT_EQ(*before, rows[0].saved_id);
  EXPECT_EQ(*after, rows[1].saved_id);
  EXPECT_FALSE(bridge()->RowForSavedId(space_id_, *child).has_value());
}

TEST_F(TangentSavedTabBridgeTest, MoveRowIntoFolderAndReorder) {
  WaitForModelLoad();
  const base::Uuid tab_a = NewUuid();
  const base::Uuid tab_b = NewUuid();
  std::optional<base::Uuid> saved_a = AddRow(tab_a, "https://a.example/");
  std::optional<base::Uuid> saved_b = AddRow(tab_b, "https://b.example/");
  ASSERT_TRUE(saved_a.has_value());
  ASSERT_TRUE(saved_b.has_value());
  std::optional<base::Uuid> folder_id =
      bridge()->CreateFolder(space_id_, "Work", u"Research");
  ASSERT_TRUE(folder_id.has_value());
  // Layout now: a, b, [Research].

  // Move a INTO the folder (append).
  ASSERT_TRUE(bridge()->MoveRow(space_id_, *saved_a, folder_id,
                                /*before=*/std::nullopt));
  std::vector<TangentSavedTabBridge::Row> rows =
      bridge()->RowsForSpace(space_id_);
  ASSERT_EQ(3u, rows.size());  // b, [Research], a(depth 1)
  EXPECT_EQ(*saved_b, rows[0].saved_id);
  EXPECT_EQ(*folder_id, rows[1].saved_id);
  EXPECT_EQ(*saved_a, rows[2].saved_id);
  EXPECT_EQ(1, rows[2].depth);

  // Move b into the folder in front of a.
  ASSERT_TRUE(
      bridge()->MoveRow(space_id_, *saved_b, folder_id, Before(*saved_a)));
  rows = bridge()->RowsForSpace(space_id_);
  ASSERT_EQ(3u, rows.size());  // [Research], b, a
  EXPECT_EQ(*folder_id, rows[0].saved_id);
  EXPECT_EQ(*saved_b, rows[1].saved_id);
  EXPECT_EQ(*saved_a, rows[2].saved_id);

  // Sibling reorder within the folder: an anchor naming the row itself or
  // its next sibling is a clean no-op.
  ASSERT_TRUE(
      bridge()->MoveRow(space_id_, *saved_b, folder_id, Before(*saved_b)));
  ASSERT_TRUE(
      bridge()->MoveRow(space_id_, *saved_b, folder_id, Before(*saved_a)));
  rows = bridge()->RowsForSpace(space_id_);
  EXPECT_EQ(*saved_b, rows[1].saved_id);
  ASSERT_TRUE(bridge()->MoveRow(space_id_, *saved_b, folder_id, std::nullopt));
  rows = bridge()->RowsForSpace(space_id_);
  EXPECT_EQ(*saved_a, rows[1].saved_id);
  EXPECT_EQ(*saved_b, rows[2].saved_id);

  // Move a back to the space root, in front of the folder.
  ASSERT_TRUE(
      bridge()->MoveRow(space_id_, *saved_a, std::nullopt, Before(*folder_id)));
  rows = bridge()->RowsForSpace(space_id_);
  ASSERT_EQ(3u, rows.size());  // a, [Research], b
  EXPECT_EQ(*saved_a, rows[0].saved_id);
  EXPECT_EQ(0, rows[0].depth);

  // An anchor that is not a child of the destination refuses: a sits at the
  // root, not in Research, and an unknown id names nothing.
  EXPECT_FALSE(
      bridge()->MoveRow(space_id_, *saved_b, folder_id, Before(*saved_a)));
  EXPECT_FALSE(
      bridge()->MoveRow(space_id_, *saved_b, std::nullopt, Before(NewUuid())));
  rows = bridge()->RowsForSpace(space_id_);
  EXPECT_EQ(*saved_b, rows[2].saved_id);
  EXPECT_EQ(1, rows[2].depth);

  // Fail-closed: a folder never moves into its own subtree, favorites and
  // unknown ids never move through this path.
  EXPECT_FALSE(
      bridge()->MoveRow(space_id_, *folder_id, folder_id, std::nullopt));
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *saved_a, true));
  EXPECT_FALSE(bridge()->MoveRow(space_id_, *saved_a, folder_id, std::nullopt));
  EXPECT_FALSE(
      bridge()->MoveRow(space_id_, NewUuid(), std::nullopt, std::nullopt));
}

TEST_F(TangentSavedTabBridgeTest, ReorderFavoriteLandsInFrontOfItsAnchor) {
  WaitForModelLoad();
  const base::Uuid tab_a = NewUuid();
  const base::Uuid tab_b = NewUuid();
  const base::Uuid tab_c = NewUuid();
  std::optional<base::Uuid> saved_a = AddRow(tab_a, "https://a.example/");
  std::optional<base::Uuid> saved_b = AddRow(tab_b, "https://b.example/");
  std::optional<base::Uuid> saved_c = AddRow(tab_c, "https://c.example/");
  ASSERT_TRUE(saved_a && saved_b && saved_c);
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *saved_a, true));
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *saved_b, true));
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *saved_c, true));
  auto favorite_order = [&]() {
    std::vector<base::Uuid> order;
    for (const TangentSavedTabBridge::Row& row : bridge()->FavoriteRows()) {
      order.push_back(row.saved_id);
    }
    return order;
  };
  ASSERT_EQ((std::vector<base::Uuid>{*saved_a, *saved_b, *saved_c}),
            favorite_order());

  // Forward move to the end (no anchor).
  EXPECT_TRUE(bridge()->ReorderFavorite(*saved_a, std::nullopt));
  EXPECT_EQ((std::vector<base::Uuid>{*saved_b, *saved_c, *saved_a}),
            favorite_order());
  // Backward move in front of b.
  EXPECT_TRUE(bridge()->ReorderFavorite(*saved_a, Before(*saved_b)));
  EXPECT_EQ((std::vector<base::Uuid>{*saved_a, *saved_b, *saved_c}),
            favorite_order());
  // Forward move in front of a later anchor lands just before it.
  EXPECT_TRUE(bridge()->ReorderFavorite(*saved_a, Before(*saved_c)));
  EXPECT_EQ((std::vector<base::Uuid>{*saved_b, *saved_a, *saved_c}),
            favorite_order());
  // Anchoring on itself or its next sibling is a no-op success.
  EXPECT_TRUE(bridge()->ReorderFavorite(*saved_a, Before(*saved_a)));
  EXPECT_TRUE(bridge()->ReorderFavorite(*saved_a, Before(*saved_c)));
  EXPECT_EQ((std::vector<base::Uuid>{*saved_b, *saved_a, *saved_c}),
            favorite_order());

  // Non-favorites, unknown ids, and anchors outside Favorites refuse.
  const base::Uuid tab_d = NewUuid();
  std::optional<base::Uuid> saved_d = AddRow(tab_d, "https://d.example/");
  ASSERT_TRUE(saved_d.has_value());
  EXPECT_FALSE(bridge()->ReorderFavorite(*saved_d, std::nullopt));
  EXPECT_FALSE(bridge()->ReorderFavorite(NewUuid(), std::nullopt));
  EXPECT_FALSE(bridge()->ReorderFavorite(*saved_a, Before(*saved_d)));
  EXPECT_FALSE(bridge()->ReorderFavorite(*saved_a, Before(NewUuid())));
  EXPECT_EQ((std::vector<base::Uuid>{*saved_b, *saved_a, *saved_c}),
            favorite_order());
}

// A drop is composed against the window's projection and executed later;
// another writer may change the folder in between. The anchor keeps the user's
// intent ("in front of y") where an index would have landed the row in front of
// whatever then sat at that position.
TEST_F(TangentSavedTabBridgeTest, AnchorsResolveWhenTheMoveRuns) {
  WaitForModelLoad();
  const std::optional<base::Uuid> x = AddRow(NewUuid(), "https://x.example/");
  const std::optional<base::Uuid> y = AddRow(NewUuid(), "https://y.example/");
  const std::optional<base::Uuid> z = AddRow(NewUuid(), "https://z.example/");
  ASSERT_TRUE(x && y && z);
  // The user drags z in front of y (index 1). Before it runs, a sync or an
  // extension inserts w at the front.
  const bookmarks::BookmarkNode* space = FindSpaceFolder(space_id_);
  ASSERT_NE(space, nullptr);
  model()->AddURL(space, 0, u"w", GURL("https://w.example/"));

  ASSERT_TRUE(bridge()->MoveRow(space_id_, *z, std::nullopt, Before(*y)));
  std::vector<TangentSavedTabBridge::Row> rows =
      bridge()->RowsForSpace(space_id_);
  ASSERT_EQ(rows.size(), 4u);
  EXPECT_EQ(rows[1].saved_id, *x);
  EXPECT_EQ(rows[2].saved_id, *z);
  EXPECT_EQ(rows[3].saved_id, *y);

  // The anchor is deleted before the drop runs: refuse, nothing moves.
  ASSERT_TRUE(bridge()->RemoveRow(space_id_, *y));
  EXPECT_FALSE(bridge()->MoveRow(space_id_, *x, std::nullopt, Before(*y)));
  rows = bridge()->RowsForSpace(space_id_);
  ASSERT_EQ(rows.size(), 3u);
  EXPECT_EQ(rows[1].saved_id, *x);
  EXPECT_EQ(rows[2].saved_id, *z);

  // Saving a tab in front of a row inserts there; a stale anchor refuses
  // rather than appending somewhere the user did not point.
  const std::optional<base::Uuid> saved =
      AddRow(NewUuid(), "https://saved.example/", Before(*x));
  ASSERT_TRUE(saved);
  rows = bridge()->RowsForSpace(space_id_);
  ASSERT_EQ(rows.size(), 4u);
  EXPECT_EQ(rows[1].saved_id, *saved);
  EXPECT_EQ(rows[2].saved_id, *x);
  EXPECT_FALSE(AddRow(NewUuid(), "https://stale.example/", Before(*y)));
  EXPECT_EQ(bridge()->RowsForSpace(space_id_).size(), 4u);
}

// An anchored save into a space with no folder yet cannot name a row, so it
// refuses without minting the folder.
TEST_F(TangentSavedTabBridgeTest, AnchoredSaveNeverMintsAFolder) {
  WaitForModelLoad();
  EXPECT_FALSE(AddRow(NewUuid(), "https://first.example/", Before(NewUuid())));
  EXPECT_EQ(nullptr, FindSpaceFolder(space_id_));
}

TEST_F(TangentSavedTabBridgeTest, UnloadBookkeepingValidatesBinding) {
  WaitForModelLoad();
  const base::Uuid tab_id = NewUuid();
  std::optional<base::Uuid> saved = AddRow(tab_id, "https://a.example/");
  ASSERT_TRUE(saved.has_value());

  // BeginUnload validates the row/tab binding it is asked to unload.
  EXPECT_FALSE(bridge()->BeginUnload(space_id_, *saved, NewUuid()));
  EXPECT_FALSE(bridge()->BeginUnload(space_id_, NewUuid(), tab_id));
  EXPECT_TRUE(bridge()->BeginUnload(space_id_, *saved, tab_id));
  // Commit writes nothing durable — membership already encodes favorite
  // state — and the row survives, still bound to its identity.
  bridge()->CommitUnload(tab_id);
  std::optional<TangentSavedTabBridge::Row> row =
      bridge()->RowForSavedId(space_id_, *saved);
  ASSERT_TRUE(row.has_value());
  EXPECT_EQ(tab_id, row->tab_id);
  EXPECT_FALSE(row->is_favorite);

  // A favorite unloads the same way and stays a favorite.
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *saved, true));
  EXPECT_TRUE(bridge()->BeginUnload(space_id_, *saved, tab_id));
  bridge()->CommitUnload(tab_id);
  row = bridge()->RowForSavedId(space_id_, *saved);
  ASSERT_TRUE(row.has_value());
  EXPECT_TRUE(row->is_favorite);
}

TEST_F(TangentSavedTabBridgeTest,
       FailedExternalFavoriteMoveRestoresExactBookmarkReceipt) {
  WaitForModelLoad();
  const base::Uuid tab_id = NewUuid();
  const std::optional<base::Uuid> saved =
      AddRow(tab_id, "https://external-move.example/");
  ASSERT_TRUE(saved);
  const std::optional<base::Uuid> favorite_seed =
      AddRow(NewUuid(), "https://favorite-seed.example/");
  ASSERT_TRUE(favorite_seed);
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *favorite_seed, true));

  const bookmarks::BookmarkNode* original_parent = FindSpaceFolder(space_id_);
  const bookmarks::BookmarkNode* favorites = FindFavoritesFolder();
  ASSERT_NE(original_parent, nullptr);
  ASSERT_NE(favorites, nullptr);
  const bookmarks::BookmarkNode* row = model()->GetNodeByUuid(
      *saved,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(row, nullptr);
  const std::optional<size_t> original_index = original_parent->GetIndexOf(row);
  ASSERT_TRUE(original_index);

  // The workspace service has no catalog entry for this isolated test space,
  // so the externally initiated favorite transaction deterministically fails.
  model()->Move(row, favorites, favorites->children().size());
  task_environment_.RunUntilIdle();

  EXPECT_EQ(row->parent(), original_parent);
  EXPECT_EQ(original_parent->GetIndexOf(row), original_index);
  const std::optional<TangentSavedTabBridge::Row> resolved =
      bridge()->RowForSavedId(space_id_, *saved);
  ASSERT_TRUE(resolved);
  EXPECT_FALSE(resolved->is_favorite);
  EXPECT_EQ(resolved->tab_id, tab_id);
}

// A space folder is Tangent structure, valid only under the Tangent root. An
// external writer (an extension, sync) moving it elsewhere must not drop its
// rows from the projection while their tabs stay live.
TEST_F(TangentSavedTabBridgeTest, ExternalMoveOfASpaceFolderIsRefused) {
  WaitForModelLoad();
  const base::Uuid tab_id = NewUuid();
  const std::optional<base::Uuid> saved =
      AddRow(tab_id, "https://tagged-folder.example/");
  ASSERT_TRUE(saved);
  const bookmarks::BookmarkNode* root = FindTangentRoot();
  const bookmarks::BookmarkNode* folder = FindSpaceFolder(space_id_);
  ASSERT_NE(root, nullptr);
  ASSERT_NE(folder, nullptr);
  const std::optional<size_t> index = root->GetIndexOf(folder);
  ASSERT_TRUE(index);

  model()->Move(folder, model()->bookmark_bar_node(), 0);
  task_environment_.RunUntilIdle();

  EXPECT_EQ(folder->parent(), root);
  EXPECT_EQ(root->GetIndexOf(folder), index);
  const std::optional<TangentSavedTabBridge::Row> row =
      bridge()->RowForSavedId(space_id_, *saved);
  ASSERT_TRUE(row);
  EXPECT_EQ(row->tab_id, tab_id);
}

TEST_F(TangentSavedTabBridgeTest,
       BookmarkDeletionCancelsPendingExternalRemovalCompletion) {
  WaitForModelLoad();
  const base::Uuid tab_id = NewUuid();
  const std::optional<base::Uuid> saved =
      AddRow(tab_id, "https://teardown-removal.example/");
  ASSERT_TRUE(saved);
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *saved, true));
  const bookmarks::BookmarkNode* favorite = model()->GetNodeByUuid(
      *saved,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(favorite, nullptr);

  // Removing a favorite starts an async workspace reconciliation and posts a
  // bridge completion. Model teardown may happen before that posted receipt;
  // the completion must not drain a suppression barrier that teardown retired.
  model()->Remove(favorite, bookmarks::metrics::BookmarkEditSource::kOther,
                  FROM_HERE);
  bridge()->BookmarkModelBeingDeleted();
  task_environment_.RunUntilIdle();

  EXPECT_EQ(bridge()->state(), TangentSavedTabBridge::State::kDestroyed);
}

TEST_F(TangentSavedTabBridgeTest,
       ExternalFolderMoveAcrossSpacesRestoresWholeSubtreeReceipt) {
  WaitForModelLoad();
  const std::optional<base::Uuid> folder_id =
      bridge()->CreateFolder(space_id_, "Work", u"Research");
  const std::optional<base::Uuid> child =
      AddRow(NewUuid(), "https://folder-child.example/");
  const std::optional<base::Uuid> target_seed = bridge()->AddRow(
      other_space_id_, "Other", GURL("https://target-seed.example/"), u"target",
      std::nullopt, NewUuid());
  ASSERT_TRUE(folder_id && child && target_seed);
  ASSERT_TRUE(bridge()->MoveRow(space_id_, *child, folder_id, std::nullopt));

  const bookmarks::BookmarkNode* source = FindSpaceFolder(space_id_);
  const bookmarks::BookmarkNode* target = FindSpaceFolder(other_space_id_);
  const bookmarks::BookmarkNode* folder = model()->GetNodeByUuid(
      *folder_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(source, nullptr);
  ASSERT_NE(target, nullptr);
  ASSERT_NE(folder, nullptr);
  const std::optional<size_t> source_index = source->GetIndexOf(folder);
  ASSERT_TRUE(source_index);

  // A folder move is one external write covering an arbitrary subtree. The
  // bridge cannot partially reconcile its descendants, so it must reject the
  // boundary crossing and replay the folder's exact parent/index receipt.
  model()->Move(folder, target, target->children().size());
  task_environment_.RunUntilIdle();

  EXPECT_EQ(folder->parent(), source);
  EXPECT_EQ(source->GetIndexOf(folder), source_index);
  ASSERT_EQ(bridge()->RowsForSpace(space_id_).size(), 2u);
  EXPECT_TRUE(bridge()->RowsForSpace(other_space_id_).size() == 1u);
}

TEST_F(TangentSavedTabBridgeTest,
       ExternalFavoritesFolderDeletionRestoresExactSubtreeWhenDemotionFails) {
  WaitForModelLoad();
  const base::Uuid first_tab = NewUuid();
  const base::Uuid second_tab = NewUuid();
  const std::optional<base::Uuid> first =
      AddRow(first_tab, "https://restore-subtree-first.example/");
  const std::optional<base::Uuid> second =
      AddRow(second_tab, "https://restore-subtree-second.example/");
  ASSERT_TRUE(first && second);
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *first, true));
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *second, true));
  const bookmarks::BookmarkNode* favorites = FindFavoritesFolder();
  ASSERT_NE(favorites, nullptr);
  const base::Uuid folder_id = favorites->uuid();

  // This isolated bridge fixture has no workspace catalog entry, so the
  // batch live-demotion transaction cannot choose a target space. The exact
  // folder receipt must therefore restore both durable rows, their UUIDs,
  // metadata, and order before the projection barrier drains.
  model()->Remove(favorites, bookmarks::metrics::BookmarkEditSource::kOther,
                  FROM_HERE);
  task_environment_.RunUntilIdle();

  const bookmarks::BookmarkNode* restored = FindFavoritesFolder();
  ASSERT_NE(restored, nullptr);
  EXPECT_EQ(restored->uuid(), folder_id);
  const std::vector<TangentSavedTabBridge::Row> rows = bridge()->FavoriteRows();
  ASSERT_EQ(rows.size(), 2u);
  EXPECT_EQ(rows[0].saved_id, *first);
  EXPECT_EQ(rows[0].tab_id, first_tab);
  EXPECT_EQ(rows[1].saved_id, *second);
  EXPECT_EQ(rows[1].tab_id, second_tab);
}

TEST_F(TangentSavedTabBridgeTest,
       LargeExternalFavoritesDeletionRestoresOneExactSubtreeReceipt) {
  WaitForModelLoad();
  const base::Uuid live_tab = NewUuid();
  const std::optional<base::Uuid> live_saved =
      AddRow(live_tab, "https://large-removal-live.example/");
  ASSERT_TRUE(live_saved);
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *live_saved, true));
  const bookmarks::BookmarkNode* favorites = FindFavoritesFolder();
  ASSERT_NE(favorites, nullptr);
  const bookmarks::BookmarkNode* wide =
      model()->AddFolder(favorites, favorites->children().size(), u"wide");
  ASSERT_NE(wide, nullptr);
  for (int i = 0; i < 4200; ++i) {
    ASSERT_NE(model()->AddURL(
                  wide, wide->children().size(), u"wide row",
                  GURL("https://large-removal.example/" + std::to_string(i))),
              nullptr);
  }
  const base::Uuid favorites_id = favorites->uuid();

  // The isolated fixture has no workspace catalog target, so reconciliation
  // rejects the hostile deletion. A 4,200-node child folder is deliberately
  // beyond the UI projection budget: rollback capture and identity collection
  // must nevertheless share the larger transaction bound and restore the
  // complete Favorites authority before publishing.
  model()->Remove(favorites, bookmarks::metrics::BookmarkEditSource::kOther,
                  FROM_HERE);
  task_environment_.RunUntilIdle();

  const bookmarks::BookmarkNode* restored = FindFavoritesFolder();
  ASSERT_NE(restored, nullptr);
  EXPECT_EQ(restored->uuid(), favorites_id);
  ASSERT_EQ(restored->children().size(), 2u);
  EXPECT_EQ(restored->children()[1]->children().size(), 4200u);
  const std::optional<TangentSavedTabBridge::Row> restored_live =
      bridge()->RowForSavedId(space_id_, *live_saved);
  ASSERT_TRUE(restored_live);
  EXPECT_TRUE(restored_live->is_favorite);
  EXPECT_EQ(restored_live->tab_id, live_tab);
}

TEST_F(TangentSavedTabBridgeTest,
       OverlappingExternalMovesPublishOnlyAfterEveryReceiptCompletes) {
  WaitForModelLoad();
  const std::optional<base::Uuid> first =
      AddRow(NewUuid(), "https://first-overlap.example/");
  const std::optional<base::Uuid> second =
      AddRow(NewUuid(), "https://second-overlap.example/");
  const std::optional<base::Uuid> target_seed = bridge()->AddRow(
      other_space_id_, "Other", GURL("https://target-seed.example/"), u"target",
      std::nullopt, NewUuid());
  ASSERT_TRUE(first && second && target_seed);
  const bookmarks::BookmarkNode* source = FindSpaceFolder(space_id_);
  const bookmarks::BookmarkNode* target = FindSpaceFolder(other_space_id_);
  ASSERT_NE(source, nullptr);
  ASSERT_NE(target, nullptr);

  class SnapshotObserver final : public TangentSavedTabBridge::Observer {
   public:
    SnapshotObserver(TangentSavedTabBridge* bridge, base::Uuid space_id)
        : bridge_(bridge), space_id_(space_id) {}
    void OnTangentSavedTabsChanged(TangentSavedTabBridge*) override {
      source_row_counts.push_back(bridge_->RowsForSpace(space_id_).size());
    }
    void OnTangentSavedTabsDestroyed(TangentSavedTabBridge*) override {}

    raw_ptr<TangentSavedTabBridge> bridge_;
    base::Uuid space_id_;
    std::vector<size_t> source_row_counts;
  } observer(bridge(), space_id_);
  bridge()->AddObserver(&observer);

  const bookmarks::BookmarkNode* first_node = model()->GetNodeByUuid(
      *first,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  const bookmarks::BookmarkNode* second_node = model()->GetNodeByUuid(
      *second,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(first_node, nullptr);
  ASSERT_NE(second_node, nullptr);
  model()->Move(first_node, target, target->children().size());
  model()->Move(second_node, target, target->children().size());
  task_environment_.RunUntilIdle();

  ASSERT_FALSE(observer.source_row_counts.empty());
  EXPECT_TRUE(std::ranges::all_of(observer.source_row_counts,
                                  [](size_t count) { return count == 2u; }));
  EXPECT_EQ(bridge()->RowsForSpace(space_id_).size(), 2u);
  bridge()->RemoveObserver(&observer);
}

TEST_F(TangentSavedTabBridgeTest,
       StaleExternalMoveReceiptRecoversFromCurrentBookmarkAuthority) {
  WaitForModelLoad();
  const std::optional<base::Uuid> moved =
      AddRow(NewUuid(), "https://stale-receipt.example/");
  const std::optional<base::Uuid> unrelated =
      AddRow(NewUuid(), "https://unrelated.example/");
  const std::optional<base::Uuid> target_seed = bridge()->AddRow(
      other_space_id_, "Other", GURL("https://target-seed.example/"), u"target",
      std::nullopt, NewUuid());
  ASSERT_TRUE(moved && unrelated && target_seed);
  const bookmarks::BookmarkNode* target = FindSpaceFolder(other_space_id_);
  ASSERT_NE(target, nullptr);
  const bookmarks::BookmarkNode* moved_node = model()->GetNodeByUuid(
      *moved,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(moved_node, nullptr);

  model()->Move(moved_node, target, target->children().size());
  // A later external writer invalidates the first move's exact undo receipt
  // before its posted coordinator completion. The bridge must converge to the
  // current BookmarkModel facts instead of blanking every unrelated row.
  model()->Remove(moved_node, bookmarks::metrics::BookmarkEditSource::kOther,
                  FROM_HERE);
  task_environment_.RunUntilIdle();

  const std::vector<TangentSavedTabBridge::Row> rows =
      bridge()->RowsForSpace(space_id_);
  ASSERT_EQ(rows.size(), 1u);
  EXPECT_EQ(rows.front().saved_id, *unrelated);
}

TEST_F(TangentSavedTabBridgeTest,
       TaggedRootMovePublishesEmptyInvalidationAndRestores) {
  WaitForModelLoad();
  const base::Uuid tab_id = NewUuid();
  ASSERT_TRUE(AddRow(tab_id, "https://a.example/"));
  ASSERT_EQ(bridge()->RowsForSpace(space_id_).size(), 1u);
  CountingObserver observer;
  bridge()->AddObserver(&observer);
  const int before_move = observer.changed;

  const bookmarks::BookmarkNode* root = FindTangentRoot();
  ASSERT_NE(root, nullptr);
  model()->Move(root, model()->bookmark_bar_node(),
                model()->bookmark_bar_node()->children().size());

  EXPECT_GT(observer.changed, before_move);
  EXPECT_TRUE(bridge()->RowsForSpace(space_id_).empty());
  EXPECT_TRUE(bridge()->FavoriteRows().empty());

  model()->Move(root, model()->other_node(),
                model()->other_node()->children().size());
  EXPECT_EQ(bridge()->RowsForSpace(space_id_).size(), 1u);
  bridge()->RemoveObserver(&observer);
}

}  // namespace
}  // namespace tangent

// A profile rebind moves the space's folder into the rebound profile's
// BookmarkModel. Two profiles, one bridge each.
class TangentSavedTabBridgeFolderMoveTest : public TangentSavedTabBridgeTest {
 protected:
  void SetUp() override {
    TangentSavedTabBridgeTest::SetUp();
    TestingProfile::Builder builder;
    builder.SetPath(base::CreateUniqueTempDirectoryScopedToTest());
    builder.AddTestingFactory(BookmarkModelFactory::GetInstance(),
                              BookmarkModelFactory::GetDefaultFactory());
    target_profile_ = builder.Build();
  }

  TangentSavedTabBridge* target_bridge() {
    return TangentSavedTabBridge::GetForProfile(target_profile_.get());
  }

  bookmarks::BookmarkModel* target_model() {
    return BookmarkModelFactory::GetForBrowserContext(target_profile_.get());
  }

  void WaitForBothModels() {
    WaitForModelLoad();
    bookmarks::test::WaitForBookmarkModelToLoad(target_model());
    ASSERT_TRUE(target_bridge());
  }

  std::unique_ptr<TestingProfile> target_profile_;
};

TEST_F(TangentSavedTabBridgeFolderMoveTest,
       CopyKeepsEveryNodesIdentityOrderAndTabId) {
  WaitForBothModels();
  const base::Uuid first_tab = NewUuid();
  const base::Uuid second_tab = NewUuid();
  const std::optional<base::Uuid> first =
      AddRow(first_tab, "https://first.example/");
  ASSERT_TRUE(first);
  ASSERT_TRUE(bridge()->CreateFolder(space_id_, "Work", u"nested"));
  const std::optional<base::Uuid> second =
      AddRow(second_tab, "https://second.example/");
  ASSERT_TRUE(second);
  const bookmarks::BookmarkNode* source = FindSpaceFolder(space_id_);
  ASSERT_NE(source, nullptr);
  ASSERT_EQ(source->children().size(), 3u);

  ASSERT_TRUE(bridge()->CanCopySpaceFolderTo(*target_bridge(), space_id_));
  const std::optional<TangentSavedTabBridge::SpaceFolderCopyCounts> counts =
      bridge()->CopySpaceFolderTo(*target_bridge(), space_id_);
  ASSERT_TRUE(counts);
  EXPECT_EQ(counts->source_nodes, 4u);
  EXPECT_EQ(counts->copied_nodes, 4u);

  const bookmarks::BookmarkNode* copied = target_model()->GetNodeByUuid(
      source->uuid(),
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(copied, nullptr);
  ASSERT_EQ(copied->children().size(), source->children().size());
  for (size_t i = 0; i < source->children().size(); ++i) {
    EXPECT_EQ(copied->children()[i]->uuid(), source->children()[i]->uuid());
    EXPECT_EQ(copied->children()[i]->GetTitle(),
              source->children()[i]->GetTitle());
    EXPECT_EQ(copied->children()[i]->url(), source->children()[i]->url());
  }
  const std::optional<TangentSavedTabBridge::Row> row =
      target_bridge()->RowForSavedId(space_id_, *second);
  ASSERT_TRUE(row);
  EXPECT_EQ(row->tab_id, second_tab);
  // The source is untouched until the rebind commits and removes it.
  EXPECT_TRUE(bridge()->RowForSavedId(space_id_, *first));

  // A second copy would make two folders for one space.
  EXPECT_FALSE(bridge()->CanCopySpaceFolderTo(*target_bridge(), space_id_));
  // Undo is the target's folder removal.
  ASSERT_TRUE(target_bridge()->RemoveSpaceFolder(space_id_));
  EXPECT_TRUE(bridge()->CanCopySpaceFolderTo(*target_bridge(), space_id_));
}

TEST_F(TangentSavedTabBridgeFolderMoveTest,
       CopyRefusesANodeUuidTheTargetAlreadyHolds) {
  WaitForBothModels();
  const std::optional<base::Uuid> saved =
      AddRow(NewUuid(), "https://collide.example/");
  ASSERT_TRUE(saved);
  target_model()->AddURL(target_model()->bookmark_bar_node(), 0, u"elsewhere",
                         GURL("https://elsewhere.example/"),
                         /*meta_info=*/nullptr, /*creation_time=*/std::nullopt,
                         *saved);

  EXPECT_FALSE(bridge()->CanCopySpaceFolderTo(*target_bridge(), space_id_));
  EXPECT_FALSE(bridge()->CopySpaceFolderTo(*target_bridge(), space_id_));
  EXPECT_EQ(target_bridge()->SpaceFolderUuid(space_id_), std::nullopt);
}

TEST_F(TangentSavedTabBridgeFolderMoveTest, AnAbsentFolderCopiesNothing) {
  WaitForBothModels();
  const size_t target_nodes = target_model()->other_node()->children().size();

  const std::optional<TangentSavedTabBridge::SpaceFolderCopyCounts> counts =
      bridge()->CopySpaceFolderTo(*target_bridge(), space_id_);

  ASSERT_TRUE(counts);
  EXPECT_EQ(counts->source_nodes, 0u);
  EXPECT_EQ(counts->copied_nodes, 0u);
  EXPECT_EQ(target_model()->other_node()->children().size(), target_nodes);
}
