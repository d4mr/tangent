// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/saved_tabs/tangent_bookmark_import.h"

#include <memory>
#include <optional>
#include <string>
#include <vector>

#include "base/functional/bind.h"
#include "base/memory/scoped_refptr.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "base/test/bind.h"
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

using user_data_importer::ImportedBookmarkEntry;
using Item = TangentSavedTabBridge::ImportedItem;

ImportedBookmarkEntry Entry(const std::string& url,
                            std::vector<std::u16string> path = {},
                            bool in_toolbar = false) {
  ImportedBookmarkEntry entry;
  entry.in_toolbar = in_toolbar;
  entry.is_folder = false;
  entry.url = GURL(url);
  entry.path = std::move(path);
  entry.title = u"title";
  return entry;
}

std::vector<ImportedBookmarkEntry> FlatEntries(size_t count) {
  std::vector<ImportedBookmarkEntry> entries;
  entries.reserve(count);
  for (size_t i = 0; i < count; ++i) {
    entries.push_back(
        Entry("https://site" + base::NumberToString(i) + ".test/"));
  }
  return entries;
}

Item Row(const std::string& url, int depth = 0) {
  return Item{u"row", GURL(url), depth};
}

Item Folder(const std::u16string& title, int depth = 0) {
  return Item{title, GURL(), depth};
}

TEST(TangentBookmarkImportPlanTest, OnlyWebUrlsAreImported) {
  const TangentBookmarkImportPlan plan =
      PlanBookmarkImport({Entry("https://a.test/"), Entry("http://b.test/"),
                          Entry("javascript:alert(1)"), Entry("file:///etc"),
                          Entry("not a url")});

  ASSERT_EQ(plan.visible.size(), 2u);
  EXPECT_EQ(plan.dropped, 3u);
}

TEST(TangentBookmarkImportPlanTest, ARepeatedUrlIsImportedOnce) {
  const TangentBookmarkImportPlan plan = PlanBookmarkImport(
      {Entry("https://a.test/"), Entry("https://a.test/", {u"Elsewhere"})});

  ASSERT_EQ(plan.visible.size(), 1u);
  EXPECT_EQ(plan.dropped, 1u);
}

TEST(TangentBookmarkImportPlanTest, AnEmptySourceFolderMakesNoRow) {
  ImportedBookmarkEntry empty_folder = Entry("");
  empty_folder.is_folder = true;
  empty_folder.path = {u"Nothing here"};

  const TangentBookmarkImportPlan plan = PlanBookmarkImport({empty_folder});

  EXPECT_TRUE(plan.visible.empty());
  EXPECT_EQ(plan.dropped, 0u);
}

TEST(TangentBookmarkImportPlanTest, AnUntitledBookmarkShowsItsUrl) {
  ImportedBookmarkEntry entry = Entry("https://a.test/");
  entry.title.clear();

  const TangentBookmarkImportPlan plan = PlanBookmarkImport({entry});

  ASSERT_EQ(plan.visible.size(), 1u);
  EXPECT_EQ(plan.visible[0].title, u"https://a.test/");
}

TEST(TangentBookmarkImportPlanTest, ToolbarEntriesComeFirstWithoutItsName) {
  const TangentBookmarkImportPlan plan = PlanBookmarkImport(
      {Entry("https://menu.test/"),
       Entry("https://bar.test/", {u"Bookmarks Bar"}, /*in_toolbar=*/true)});

  ASSERT_EQ(plan.visible.size(), 2u);
  EXPECT_EQ(plan.visible[0].url.host(), "bar.test");
  EXPECT_EQ(plan.visible[0].depth, 0);
  EXPECT_EQ(plan.visible[1].url.host(), "menu.test");
}

TEST(TangentBookmarkImportPlanTest, FoldersComeOutDepthFirstAndShared) {
  const TangentBookmarkImportPlan plan =
      PlanBookmarkImport({Entry("https://a.test/", {u"Work"}),
                          Entry("https://top.test/"),
                          Entry("https://b.test/", {u"Work", u"Deep"}),
                          Entry("https://c.test/", {u"Work"})});

  ASSERT_EQ(plan.visible.size(), 6u);
  EXPECT_TRUE(plan.visible[0].is_folder());
  EXPECT_EQ(plan.visible[0].title, u"Work");
  EXPECT_EQ(plan.visible[1].url.host(), "a.test");
  EXPECT_EQ(plan.visible[1].depth, 1);
  EXPECT_TRUE(plan.visible[2].is_folder());
  EXPECT_EQ(plan.visible[2].depth, 1);
  EXPECT_EQ(plan.visible[3].url.host(), "b.test");
  EXPECT_EQ(plan.visible[3].depth, 2);
  EXPECT_EQ(plan.visible[4].url.host(), "c.test");
  EXPECT_EQ(plan.visible[4].depth, 1);
  EXPECT_EQ(plan.visible[5].url.host(), "top.test");
}

TEST(TangentBookmarkImportPlanTest, DeepFoldersFoldIntoTheDeepestAllowed) {
  const TangentBookmarkImportPlan plan = PlanBookmarkImport(
      {Entry("https://a.test/", {u"1", u"2", u"3", u"4"}),
       Entry("https://b.test/", {u"1", u"2", u"other"})});

  ASSERT_EQ(plan.visible.size(), 4u);
  EXPECT_EQ(plan.visible[2].depth, 2);
  EXPECT_EQ(plan.visible[3].depth, 2) << "both land in folder 2";
}

TEST(TangentBookmarkImportPlanTest, TwoThousandBookmarksNeverFloodASpace) {
  const TangentBookmarkImportPlan plan =
      PlanBookmarkImport(FlatEntries(2000));

  EXPECT_EQ(plan.visible.size(), kMaxImportVisibleRows);
  EXPECT_EQ(plan.overflow.size(), 2000 - kMaxImportVisibleRows);
  EXPECT_EQ(plan.dropped, 0u);
  for (const Item& item : plan.overflow) {
    EXPECT_EQ(item.depth, 0);
    EXPECT_FALSE(item.is_folder());
  }
}

TEST(TangentBookmarkImportPlanTest, AFolderRowCountsAgainstTheVisibleCap) {
  std::vector<ImportedBookmarkEntry> entries = FlatEntries(199);
  entries.push_back(Entry("https://needs-a-folder.test/", {u"Folder"}));

  const TangentBookmarkImportPlan plan = PlanBookmarkImport(entries);

  EXPECT_EQ(plan.visible.size(), 199u);
  ASSERT_EQ(plan.overflow.size(), 1u);
  EXPECT_EQ(plan.overflow[0].url.host(), "needs-a-folder.test");
}

TEST(TangentBookmarkImportPlanTest, TheFolderCapSendsTheRestToOverflow) {
  std::vector<ImportedBookmarkEntry> entries;
  for (size_t i = 0; i < kMaxImportFolders + 5; ++i) {
    const std::string n = base::NumberToString(i);
    entries.push_back(
        Entry("https://f" + n + ".test/", {base::UTF8ToUTF16("Folder" + n)}));
  }

  const TangentBookmarkImportPlan plan = PlanBookmarkImport(entries);

  size_t folders = 0;
  for (const Item& item : plan.visible) {
    folders += item.is_folder();
  }
  EXPECT_EQ(folders, kMaxImportFolders);
  EXPECT_EQ(plan.overflow.size(), 5u);
}

TEST(TangentBookmarkImportPlanTest, TheWholeImportHasACeiling) {
  const TangentBookmarkImportPlan plan =
      PlanBookmarkImport(FlatEntries(kMaxImportUrls + 7));

  EXPECT_EQ(plan.visible.size() + plan.overflow.size(), kMaxImportUrls);
  EXPECT_EQ(plan.dropped, 7u);
}

class CountingObserver final : public TangentSavedTabBridge::Observer {
 public:
  void OnTangentSavedTabsChanged(TangentSavedTabBridge*) override { ++changed; }
  void OnTangentSavedTabsDestroyed(TangentSavedTabBridge*) override {}

  int changed = 0;
};

class TangentBookmarkImportTest : public testing::Test {
 protected:
  void SetUp() override {
    TestingProfile::Builder builder;
    builder.SetPath(base::CreateUniqueTempDirectoryScopedToTest());
    builder.AddTestingFactory(BookmarkModelFactory::GetInstance(),
                              BookmarkModelFactory::GetDefaultFactory());
    profile_ = builder.Build();
    space_id_ = base::Uuid::GenerateRandomV4();
    bookmarks::test::WaitForBookmarkModelToLoad(model());
    ASSERT_TRUE(bridge()->ready());
  }

  TangentSavedTabBridge* bridge() {
    return TangentSavedTabBridge::GetForProfile(profile_.get());
  }

  bookmarks::BookmarkModel* model() {
    return BookmarkModelFactory::GetForBrowserContext(profile_.get());
  }

  std::optional<TangentSavedTabBridge::ImportReceipt> Import(
      const std::vector<Item>& visible,
      const std::vector<Item>& overflow = {}) {
    return bridge()->ImportBookmarks(space_id_, "Work", u"From Safari", visible,
                                     overflow);
  }

  const bookmarks::BookmarkNode* OverflowHolder() {
    for (const auto& child : model()->other_node()->children()) {
      std::string value;
      if (child->GetMetaInfo("tangent.import_overflow", &value)) {
        return child.get();
      }
    }
    return nullptr;
  }

  content::BrowserTaskEnvironment task_environment_;
  std::unique_ptr<TestingProfile> profile_;
  base::Uuid space_id_;
};

TEST_F(TangentBookmarkImportTest, FavoritesAppendOnceInProfileOrder) {
  ASSERT_TRUE(bridge()->ImportFavoriteTiles({Row("https://kept.test/")}));
  const auto before = bridge()->FavoriteRows();
  ASSERT_EQ(before.size(), 1u);
  const auto receipt = bridge()->ImportFavoriteTiles(
      {Row("https://z.test/"), Row("https://kept.test/"),
       Row("https://a.test/"), Row("https://z.test/")});
  ASSERT_TRUE(receipt);
  EXPECT_EQ(receipt->visible_rows, 2u);
  const auto tiles = bridge()->FavoriteRows();
  ASSERT_EQ(tiles.size(), 3u);
  EXPECT_EQ(tiles[0].saved_id, before[0].saved_id);
  EXPECT_EQ(tiles[1].url, GURL("https://z.test/"));
  EXPECT_EQ(tiles[2].url, GURL("https://a.test/"));
  for (const auto& tile : tiles) {
    EXPECT_TRUE(tile.is_favorite);
    EXPECT_FALSE(tile.is_folder);
    EXPECT_TRUE(tile.tab_id.is_valid());
  }
  EXPECT_NE(tiles[1].tab_id, tiles[2].tab_id);
  EXPECT_TRUE(bridge()->RowsForSpace(space_id_).empty());
  EXPECT_FALSE(bridge()->SpaceFolderUuid(space_id_));
}

TEST_F(TangentBookmarkImportTest, FavoriteFailureRollsBackOnlyNewTiles) {
  const std::vector<Item> batch = {Row("https://a.test/"),
                                   Row("https://b.test/")};
  bridge()->FailNextImportAfterForTesting(1);
  EXPECT_FALSE(bridge()->ImportFavoriteTiles(batch));
  EXPECT_TRUE(model()->other_node()->children().empty());
  ASSERT_TRUE(bridge()->ImportFavoriteTiles({Row("https://kept.test/")}));
  EXPECT_FALSE(bridge()->ImportFavoriteTiles({Folder(u"Favorites")}));
  bridge()->FailNextImportAfterForTesting(1);
  EXPECT_FALSE(bridge()->ImportFavoriteTiles(batch));
  const auto tiles = bridge()->FavoriteRows();
  ASSERT_EQ(tiles.size(), 1u);
  EXPECT_EQ(tiles.front().url, GURL("https://kept.test/"));
}

TEST_F(TangentBookmarkImportTest, TheTreeLandsInOneFolderOfTheSpace) {
  const auto receipt = Import({Row("https://a.test/"), Folder(u"Work"),
                               Row("https://b.test/", 1)});

  ASSERT_TRUE(receipt);
  EXPECT_EQ(receipt->visible_rows, 3u);
  const std::vector<TangentSavedTabBridge::Row> rows =
      bridge()->RowsForSpace(space_id_);
  ASSERT_EQ(rows.size(), 4u);
  EXPECT_TRUE(rows[0].is_folder);
  EXPECT_EQ(rows[0].title, u"From Safari");
  EXPECT_EQ(rows[0].saved_id, receipt->folder_id);
  EXPECT_EQ(rows[1].url.host(), "a.test");
  EXPECT_EQ(rows[1].depth, 1);
  EXPECT_TRUE(rows[1].tab_id.is_valid());
  EXPECT_TRUE(rows[2].is_folder);
  EXPECT_EQ(rows[3].url.host(), "b.test");
  EXPECT_EQ(rows[3].depth, 2);
}

TEST_F(TangentBookmarkImportTest, OverflowIsNeverARowOfTheSpace) {
  const auto receipt =
      Import({Row("https://shown.test/")}, {Row("https://hidden.test/")});

  ASSERT_TRUE(receipt);
  EXPECT_EQ(receipt->overflow_rows, 1u);
  for (const TangentSavedTabBridge::Row& row :
       bridge()->RowsForSpace(space_id_)) {
    EXPECT_NE(row.url.host(), "hidden.test");
  }
  const bookmarks::BookmarkNode* holder = OverflowHolder();
  ASSERT_TRUE(holder);
  ASSERT_EQ(holder->children().size(), 1u);
  ASSERT_EQ(holder->children()[0]->children().size(), 1u);
  EXPECT_EQ(holder->children()[0]->children()[0]->url().host(), "hidden.test");
}

TEST_F(TangentBookmarkImportTest, TwoImportsShareOneOverflowHolder) {
  ASSERT_TRUE(Import({Row("https://a.test/")}, {Row("https://b.test/")}));
  ASSERT_TRUE(Import({Row("https://c.test/")}, {Row("https://d.test/")}));

  const bookmarks::BookmarkNode* holder = OverflowHolder();
  ASSERT_TRUE(holder);
  EXPECT_EQ(holder->children().size(), 2u);
}

TEST_F(TangentBookmarkImportTest, ObserversSeeOneChange) {
  CountingObserver observer;
  bridge()->AddObserver(&observer);
  // AddObserver delivers an initial sync when the bridge is already ready.
  observer.changed = 0;

  ASSERT_TRUE(Import({Row("https://a.test/"), Row("https://b.test/"),
                      Row("https://c.test/")},
                     {Row("https://d.test/")}));

  EXPECT_EQ(observer.changed, 1);
  bridge()->RemoveObserver(&observer);
}

TEST_F(TangentBookmarkImportTest, AFailureLeavesAnEmptyProfileEmpty) {
  const size_t before = model()->other_node()->children().size();
  // All three visible rows are written and the holder is minted first.
  bridge()->FailNextImportAfterForTesting(3);

  EXPECT_FALSE(Import({Row("https://a.test/"), Row("https://b.test/"),
                       Row("https://c.test/")},
                      {Row("https://d.test/")}));

  EXPECT_EQ(model()->other_node()->children().size(), before)
      << "the minted root and overflow holder are gone";
  EXPECT_EQ(bridge()->SpaceFolderUuid(space_id_), std::nullopt);
  EXPECT_FALSE(OverflowHolder());
  EXPECT_TRUE(bridge()->ImportFavoriteTiles({Row("https://retry.test/")}));
}

TEST_F(TangentBookmarkImportTest, AFailureInOverflowKeepsWhatWasThere) {
  ASSERT_TRUE(Import({Row("https://kept.test/")}, {Row("https://old.test/")}));
  const size_t rows = bridge()->RowsForSpace(space_id_).size();
  bridge()->FailNextImportAfterForTesting(2);

  EXPECT_FALSE(Import({Row("https://new.test/")},
                      {Row("https://x.test/"), Row("https://y.test/")}));

  EXPECT_EQ(bridge()->RowsForSpace(space_id_).size(), rows);
  const bookmarks::BookmarkNode* holder = OverflowHolder();
  ASSERT_TRUE(holder);
  ASSERT_EQ(holder->children().size(), 1u) << "only this import's folder goes";
  EXPECT_EQ(holder->children()[0]->children()[0]->url().host(), "old.test");
}

TEST_F(TangentBookmarkImportTest, AMalformedTreeChangesNothing) {
  const size_t before = model()->other_node()->children().size();

  EXPECT_FALSE(Import({Row("https://a.test/", 1)})) << "a skipped level";
  EXPECT_FALSE(Import({Folder(u"")})) << "an unnamed folder";
  EXPECT_FALSE(Import({Row("https://a.test/")}, {Folder(u"Not flat")}));
  EXPECT_FALSE(Import({}));

  EXPECT_EQ(model()->other_node()->children().size(), before);
}

TEST_F(TangentBookmarkImportTest, ACorruptOverflowHolderRefusesTheImport) {
  bookmarks::BookmarkNode::MetaInfoMap meta_info;
  meta_info["tangent.import_overflow"] = "1";
  model()->AddFolder(model()->other_node(), 0, u"one", &meta_info);
  model()->AddFolder(model()->other_node(), 0, u"two", &meta_info);

  EXPECT_FALSE(Import({Row("https://a.test/")}, {Row("https://b.test/")}));
  EXPECT_EQ(bridge()->SpaceFolderUuid(space_id_), std::nullopt);
}

TEST_F(TangentBookmarkImportTest, TheWriterSendsAnImporterRunToTheSpace) {
  std::optional<TangentSavedTabBridge::ImportReceipt> result;
  size_t dropped = 0;
  auto writer = base::MakeRefCounted<TangentBookmarkImportWriter>(
      profile_.get(), space_id_, "Work",
      base::BindLambdaForTesting(
          [&](std::optional<TangentSavedTabBridge::ImportReceipt> receipt,
              size_t dropped_entries) {
            result = receipt;
            dropped = dropped_entries;
          }));
  std::vector<ImportedBookmarkEntry> entries = FlatEntries(250);
  entries.push_back(Entry("javascript:alert(1)"));

  writer->AddBookmarks(entries, u"Imported from Safari");

  ASSERT_TRUE(result);
  EXPECT_EQ(result->visible_rows, kMaxImportVisibleRows);
  EXPECT_EQ(result->overflow_rows, 50u);
  EXPECT_EQ(dropped, 1u);
  EXPECT_EQ(model()->bookmark_bar_node()->children().size(), 0u)
      << "nothing reaches the stock bookmark bar";
}

TEST_F(TangentBookmarkImportTest, AnEmptySourceIsASuccessThatWritesNothing) {
  std::optional<TangentSavedTabBridge::ImportReceipt> result;
  auto writer = base::MakeRefCounted<TangentBookmarkImportWriter>(
      profile_.get(), space_id_, "Work",
      base::BindLambdaForTesting(
          [&](std::optional<TangentSavedTabBridge::ImportReceipt> receipt,
              size_t) { result = receipt; }));

  writer->AddBookmarks({}, u"Imported from Safari");

  ASSERT_TRUE(result);
  EXPECT_FALSE(result->folder_id.is_valid());
  EXPECT_EQ(bridge()->SpaceFolderUuid(space_id_), std::nullopt);
}

}  // namespace
}  // namespace tangent
