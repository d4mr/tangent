// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"

#include <algorithm>
#include <map>
#include <memory>
#include <set>
#include <string>
#include <vector>

#include "base/auto_reset.h"
#include "base/scoped_observation.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "base/test/test_file_util.h"
#include "base/uuid.h"
#include "chrome/browser/bookmarks/bookmark_model_factory.h"
#include "chrome/test/base/testing_profile.h"
#include "components/bookmarks/browser/bookmark_model.h"
#include "components/bookmarks/browser/bookmark_node.h"
#include "components/bookmarks/test/bookmark_test_helpers.h"
#include "content/public/test/browser_task_environment.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/workspace/workspace_state.h"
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

// Gives every bookmark that is added the tab id `tab_id`.
class RebindOnAdd final : public bookmarks::BaseBookmarkModelObserver {
 public:
  RebindOnAdd(bookmarks::BookmarkModel* model, const base::Uuid& tab_id)
      : model_(model), tab_id_(tab_id) {
    model_->AddObserver(this);
  }
  ~RebindOnAdd() override { model_->RemoveObserver(this); }

  void BookmarkNodeAdded(const bookmarks::BookmarkNode* parent,
                         size_t index,
                         bool added_by_user) override {
    const bookmarks::BookmarkNode* node = parent->children()[index].get();
    if (node->is_url()) {
      model_->SetNodeMetaInfo(node, kTabUuidKey, tab_id_.AsLowercaseString());
    }
  }
  void BookmarkModelChanged() override {}

 private:
  raw_ptr<bookmarks::BookmarkModel> model_;
  const base::Uuid tab_id_;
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

// Reads the space at every change, as a projection may, and expects each row to
// have a tab id of its own.
class BoundRowsObserver final : public TangentSavedTabBridge::Observer {
 public:
  BoundRowsObserver(TangentSavedTabBridge* bridge, const base::Uuid& space_id)
      : space_id_(space_id) {
    observation_.Observe(bridge);
  }

  void OnTangentSavedTabsChanged(TangentSavedTabBridge* bridge) override {
    ++changed;
    std::set<base::Uuid> seen;
    for (const auto& row : bridge->RowsForSpace(space_id_)) {
      if (!row.is_folder) {
        EXPECT_TRUE(row.tab_id.is_valid());
        EXPECT_TRUE(seen.insert(row.tab_id).second);
      }
    }
  }
  void OnTangentSavedTabsDestroyed(TangentSavedTabBridge*) override {
    observation_.Reset();
  }

  int changed = 0;

 private:
  const base::Uuid space_id_;
  base::ScopedObservation<TangentSavedTabBridge,
                          TangentSavedTabBridge::Observer>
      observation_{this};
};

// The same numbers in every run.
class Dice {
 public:
  explicit Dice(uint32_t seed) : state_(seed) {}
  size_t Roll(size_t sides) {
    state_ = state_ * 1664525u + 1013904223u;
    return (state_ >> 16) % sides;
  }

 private:
  uint32_t state_;
};

// One of a few tab ids, so that rows often bring the same one.
std::string RepeatedTabId(Dice& dice) {
  return "30000000-0000-4000-8000-00000000000" +
         base::NumberToString(dice.Roll(8));
}

// Now and then gives a bookmark that was just added another tab id, or adds one
// more, while the other observers have not heard of the first yet.
class Meddler final : public bookmarks::BaseBookmarkModelObserver {
 public:
  Meddler(bookmarks::BookmarkModel* model, uint32_t seed)
      : model_(model), dice_(seed) {
    model_->AddObserver(this);
  }
  ~Meddler() override { model_->RemoveObserver(this); }

  void BookmarkNodeAdded(const bookmarks::BookmarkNode* parent,
                         size_t index,
                         bool added_by_user) override {
    const bookmarks::BookmarkNode* node = parent->children()[index].get();
    std::string favorites;
    if (busy_ || !node->is_url() || dice_.Roll(5) ||
        parent->GetMetaInfo("tangent.favorites", &favorites)) {
      return;
    }
    base::AutoReset<bool> busy(&busy_, true);
    const size_t action = dice_.Roll(3);
    const std::string tab_id = RepeatedTabId(dice_);
    if (action == 0) {
      model_->SetNodeMetaInfo(node, kTabUuidKey, tab_id);
      return;
    }
    bookmarks::BookmarkNode::MetaInfoMap meta;
    if (action == 1) {
      meta[kTabUuidKey] = tab_id;
    }
    model_->AddURL(parent, parent->children().size(), u"another",
                   GURL("https://another.example/"), &meta);
  }
  void BookmarkModelChanged() override {}

 private:
  raw_ptr<bookmarks::BookmarkModel> model_;
  Dice dice_;
  bool busy_ = false;
};

// Changes the bookmarks of one profile at random, and writes down what an
// observer of its bridge can read at every notification. Two of these make the
// same changes as long as their bookmarks are the same.
class RandomChanges final : public TangentSavedTabBridge::Observer {
 public:
  RandomChanges(bookmarks::BookmarkModel* model, const base::Uuid& space_id)
      : model_(model), space_id_(space_id) {}

  void Observe(TangentSavedTabBridge* bridge) { observation_.Observe(bridge); }

  void OnTangentSavedTabsChanged(TangentSavedTabBridge* bridge) override {
    std::string text;
    for (const auto& rows :
         {bridge->FavoriteRows(), bridge->RowsForSpace(space_id_)}) {
      for (const auto& row : rows) {
        text +=
            row.is_folder ? "folder " : Label(row.tab_id.AsLowercaseString());
      }
      text += "/ ";
    }
    seen.push_back(std::move(text));
  }
  void OnTangentSavedTabsDestroyed(TangentSavedTabBridge*) override {
    observation_.Reset();
  }

  void Step() {
    const bookmarks::BookmarkNode* bar = model_->bookmark_bar_node();
    const auto* root = Tagged(model_->other_node(), kRoot, 0);
    if (!root) {
      AddTagged(model_->other_node(), kRoot, "1");
      return;
    }
    const bookmarks::BookmarkNode* favorites = Tagged(root, kFavorites, 0);
    const bookmarks::BookmarkNode* space = Tagged(root, kSpaceUuidKey, 0);
    if (!favorites || !space) {
      AddTagged(root, favorites ? kSpaceUuidKey : kFavorites,
                favorites ? space_id_.AsLowercaseString() : "1");
      return;
    }
    std::vector<const bookmarks::BookmarkNode*> folders = {space};
    std::vector<const bookmarks::BookmarkNode*> links;
    for (size_t i = 0; i < folders.size(); ++i) {
      for (const auto& child : folders[i]->children()) {
        (child->is_folder() ? folders : links).push_back(child.get());
      }
    }
    const auto* parent = folders[dice_.Roll(folders.size())];
    const auto* link =
        links.empty() ? nullptr : links[dice_.Roll(links.size())];
    const size_t others = bar->children().size();
    const auto* outside =
        others ? bar->children()[dice_.Roll(others)].get() : nullptr;
    const size_t action = dice_.Roll(100);
    if (action < 8) {
      model_->AddFolder(parent, dice_.Roll(parent->children().size() + 1),
                        u"folder");
    } else if (action < 40) {
      AddLink(parent, "");
    } else if (action < 55) {
      AddLink(parent, RepeatedTabId(dice_));
    } else if (action < 58) {
      AddLink(parent, "not an id");
    } else if (action < 62) {
      AddLink(favorites, dice_.Roll(2) ? RepeatedTabId(dice_) : "");
    } else if (action < 67) {
      AddLink(bar, dice_.Roll(2) ? RepeatedTabId(dice_) : "");
    } else if (action < 70) {
      const auto* folder = model_->AddFolder(bar, 0, u"from outside");
      AddLink(folder, RepeatedTabId(dice_));
      AddLink(folder, "");
    } else if (action < 76) {
      if (link) {
        Remove(link);
      }
    } else if (action < 79) {
      // Sometimes the space itself, with all that is in it.
      Remove(parent);
    } else if (action < 86) {
      const auto* moved = dice_.Roll(3) ? link : folders.back();
      if (moved && !parent->HasAncestor(moved) && moved != space) {
        model_->Move(moved, parent, parent->children().size());
      }
    } else if (action < 90) {
      if (outside) {
        model_->Move(outside, parent, 0);
      }
    } else if (action < 92) {
      if (link) {
        model_->Move(link, bar, 0);
      }
    } else if (action < 96) {
      if (link) {
        model_->SetNodeMetaInfo(link, kTabUuidKey, RepeatedTabId(dice_));
      }
    } else if (action < 98) {
      if (link) {
        model_->DeleteNodeMetaInfo(link, kTabUuidKey);
      }
    } else if (const auto* second = Tagged(model_->other_node(), kRoot, 1)) {
      Remove(second);
    } else {
      AddTagged(model_->other_node(), kRoot, "1");
    }
  }

  std::string Bookmarks() {
    std::string text;
    Write(model_->other_node(), text);
    Write(model_->bookmark_bar_node(), text);
    return text;
  }

  std::vector<std::string> seen;

 private:
  static constexpr char kRoot[] = "tangent.root";
  static constexpr char kFavorites[] = "tangent.favorites";

  // The child of `parent` that has `key`, after `skip` others.
  static const bookmarks::BookmarkNode* Tagged(
      const bookmarks::BookmarkNode* parent,
      const std::string& key,
      size_t skip) {
    for (const auto& child : parent->children()) {
      std::string value;
      if (child->GetMetaInfo(key, &value) && skip-- == 0) {
        return child.get();
      }
    }
    return nullptr;
  }
  void AddTagged(const bookmarks::BookmarkNode* parent,
                 const std::string& key,
                 const std::string& value) {
    bookmarks::BookmarkNode::MetaInfoMap meta;
    meta[key] = value;
    model_->AddFolder(parent, parent->children().size(), u"tagged", &meta);
  }
  void AddLink(const bookmarks::BookmarkNode* parent,
               const std::string& tab_id) {
    bookmarks::BookmarkNode::MetaInfoMap meta;
    if (!tab_id.empty()) {
      meta[kTabUuidKey] = tab_id;
    }
    model_->AddURL(parent, dice_.Roll(parent->children().size() + 1), u"link",
                   GURL("https://link.example/"), &meta);
  }
  void Remove(const bookmarks::BookmarkNode* node) {
    model_->Remove(node, bookmarks::metrics::BookmarkEditSource::kOther,
                   FROM_HERE);
  }
  // New ids are random. They count as the same if they came up in the same
  // order and belong to the same rows.
  std::string Label(const std::string& tab_id) {
    if (tab_id.empty() || tab_id.starts_with("30000000-") ||
        tab_id == "not an id") {
      return tab_id + " ";
    }
    return "new " +
           base::NumberToString(
               new_ids_.emplace(tab_id, new_ids_.size()).first->second) +
           " ";
  }
  void Write(const bookmarks::BookmarkNode* node, std::string& text) {
    std::string tab_id;
    node->GetMetaInfo(kTabUuidKey, &tab_id);
    text += node->is_folder() ? "folder " : Label(tab_id);
    text += "( ";
    for (const auto& child : node->children()) {
      Write(child.get(), text);
    }
    text += ") ";
  }

  raw_ptr<bookmarks::BookmarkModel> model_;
  const base::Uuid space_id_;
  Dice dice_{7};
  std::map<std::string, size_t> new_ids_;
  base::ScopedObservation<TangentSavedTabBridge,
                          TangentSavedTabBridge::Observer>
      observation_{this};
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

  // A row as sync adds it, usually without a tab id.
  static const bookmarks::BookmarkNode* AddSyncedTo(
      bookmarks::BookmarkModel* model,
      const bookmarks::BookmarkNode* parent,
      std::optional<base::Uuid> tab_id = std::nullopt) {
    bookmarks::BookmarkNode::MetaInfoMap meta;
    if (tab_id) {
      meta[kTabUuidKey] = tab_id->AsLowercaseString();
    }
    return model->AddURL(parent, parent->children().size(), u"synced",
                         GURL("https://synced.example/"), &meta);
  }
  const bookmarks::BookmarkNode* AddSynced(
      const bookmarks::BookmarkNode* parent,
      std::optional<base::Uuid> tab_id = std::nullopt) {
    return AddSyncedTo(model(), parent, tab_id);
  }
  const bookmarks::BookmarkNode* AddFolder(
      const bookmarks::BookmarkNode* parent) {
    return model()->AddFolder(parent, parent->children().size(), u"folder");
  }
  static base::Uuid TabIdOf(const bookmarks::BookmarkNode* node) {
    std::string value;
    return node->GetMetaInfo(kTabUuidKey, &value)
               ? base::Uuid::ParseLowercase(value)
               : base::Uuid();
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
  // Anchored by identity: before the existing row.
  std::optional<base::Uuid> saved_b =
      AddRow(tab_b, "https://b.example/", Before(*saved_a));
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

TEST_F(TangentSavedTabBridgeTest, PromotionInsertsBeforeTheNamedFavorite) {
  WaitForModelLoad();
  const auto a = AddRow(NewUuid(), "https://a.example/");
  const auto b = AddRow(NewUuid(), "https://b.example/");
  const auto incoming = AddRow(NewUuid(), "https://incoming.example/");
  const auto other = AddRow(NewUuid(), "https://other.example/");
  ASSERT_TRUE(a && b && incoming && other);
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *a, true));
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *b, true));

  // A sibling that isn't a favorite cannot silently mean append.
  using Before = TangentSavedTabBridge::InsertBefore;
  EXPECT_FALSE(bridge()->SetFavorite(space_id_, "Work", *incoming, true,
                                     Before(*other)));
  ASSERT_EQ(2u, bridge()->FavoriteRows().size());
  ASSERT_TRUE(bridge()->RowForSavedId(space_id_, *incoming));
  EXPECT_FALSE(bridge()->RowForSavedId(space_id_, *incoming)->is_favorite);

  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *incoming, true,
                                    Before(*b)));
  const auto favorites = bridge()->FavoriteRows();
  ASSERT_EQ(3u, favorites.size());
  EXPECT_EQ(*a, favorites[0].saved_id);
  EXPECT_EQ(*incoming, favorites[1].saved_id);
  EXPECT_EQ(*b, favorites[2].saved_id);
  ASSERT_TRUE(bridge()->RowForSavedId(space_id_, *other));
  EXPECT_FALSE(bridge()->RowForSavedId(space_id_, *other)->is_favorite);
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

TEST_F(TangentSavedTabBridgeTest, TabIdsWithRowAgreesWithRowForTabId) {
  const base::Uuid row = NewUuid(), nested = NewUuid(), favorite = NewUuid(),
                   elsewhere = NewUuid(), twice = NewUuid();
  const std::set<base::Uuid> tabs = {row,       nested, favorite,
                                     elsewhere, twice,  NewUuid()};
  EXPECT_TRUE(bridge()->TabIdsWithRow(space_id_, tabs).empty())
      << "not loaded yet";
  WaitForModelLoad();
  EXPECT_TRUE(bridge()->TabIdsWithRow(space_id_, tabs).empty())
      << "no rows yet";
  ASSERT_TRUE(AddRow(row, "https://row.example/"));
  const auto nested_id = AddRow(nested, "https://nested.example/");
  const auto folder = bridge()->CreateFolder(space_id_, "Work", u"folder");
  ASSERT_TRUE(nested_id && folder);
  ASSERT_TRUE(bridge()->MoveRow(space_id_, *nested_id, folder, std::nullopt));
  const auto favorite_id = AddRow(favorite, "https://favorite.example/");
  ASSERT_TRUE(favorite_id);
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *favorite_id, true));
  ASSERT_TRUE(bridge()->AddRow(other_space_id_, "Home",
                               GURL("https://elsewhere.example/"), u"row",
                               std::nullopt, elsewhere));
  {
    // Writes during the bridge's own transaction are not checked, which is the
    // one way two rows can come to claim one id.
    RebindOnAdd rebind(model(), twice);
    ASSERT_TRUE(bridge()->ImportBookmarks(
        space_id_, "Work", u"import",
        {{u"one", GURL("https://one.example/")},
         {u"two", GURL("https://two.example/")}},
        {}));
  }
  const auto rows = bridge()->RowsForSpace(space_id_);
  ASSERT_EQ(
      std::ranges::count(rows, twice, &TangentSavedTabBridge::Row::tab_id), 2);

  EXPECT_EQ(bridge()->TabIdsWithRow(space_id_, tabs),
            (std::set<base::Uuid>{row, nested, favorite}));
  EXPECT_EQ(bridge()->TabIdsWithRow(other_space_id_, tabs),
            (std::set<base::Uuid>{favorite, elsewhere}));
  EXPECT_EQ(bridge()->TabIdsWithRow(space_id_, {nested}),
            (std::set<base::Uuid>{nested}));
  for (const base::Uuid& space :
       {space_id_, other_space_id_, NewUuid(), base::Uuid()}) {
    const std::set<base::Uuid> bound = bridge()->TabIdsWithRow(space, tabs);
    for (const base::Uuid& tab : tabs) {
      EXPECT_EQ(bound.contains(tab),
                bridge()->RowForTabId(space, tab).has_value());
    }
  }

  // Two folders for one space: neither search answers.
  bookmarks::BookmarkNode::MetaInfoMap meta;
  meta[kSpaceUuidKey] = space_id_.AsLowercaseString();
  ASSERT_TRUE(model()->AddFolder(FindTangentRoot(), 0, u"again", &meta));
  EXPECT_FALSE(bridge()->RowForTabId(space_id_, favorite));
  EXPECT_TRUE(bridge()->TabIdsWithRow(space_id_, tabs).empty());
}

TEST_F(TangentSavedTabBridgeTest, TabIdsWithRowReadsEachRowOnce) {
  WaitForModelLoad();
  std::set<base::Uuid> tabs;
  for (int i = 0; i < 20; ++i) {
    const base::Uuid tab = NewUuid();
    ASSERT_TRUE(AddRow(tab, "https://row.example/"));
    tabs.insert(tab);
  }
  const size_t before = bridge()->tab_id_nodes_read_for_testing();
  EXPECT_TRUE(bridge()->TabIdsWithRow(space_id_, {}).empty());
  EXPECT_EQ(bridge()->tab_id_nodes_read_for_testing(), before);
  EXPECT_EQ(bridge()->TabIdsWithRow(space_id_, tabs), tabs);
  EXPECT_EQ(bridge()->tab_id_nodes_read_for_testing() - before, 20u);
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

// Sync delivers an account's rows in one task, with a BookmarkNodeAdded for
// each. Reading the whole tree for each of them froze a new Mac for as long as
// the square of the number of rows.
TEST_F(TangentSavedTabBridgeTest, ADeliveryReadsOnlyTheRowsThatArrive) {
  WaitForModelLoad();
  for (int i = 0; i < 20; ++i) {
    ASSERT_TRUE(AddRow(NewUuid(), "https://here.example/"));
  }
  const bookmarks::BookmarkNode* folder = FindSpaceFolder(space_id_);
  ASSERT_TRUE(folder);
  BoundRowsObserver observer(bridge(), space_id_);

  const size_t before = bridge()->tab_id_nodes_read_for_testing();
  size_t added = 0;
  model()->BeginExtensiveChanges();
  for (int i = 0; i < 200; ++i) {
    if (i % 50 == 25) {
      folder = AddFolder(folder);
      ++added;
    }
    ASSERT_TRUE(TabIdOf(AddSynced(folder)).is_valid());
    ++added;
  }
  model()->EndExtensiveChanges();
  EXPECT_EQ(bridge()->tab_id_nodes_read_for_testing() - before, added);
  EXPECT_EQ(bridge()->RowsForSpace(space_id_).size(), 20 + added);
  EXPECT_GE(observer.changed, 204);
}

// A folder that carries a space's tag but is not under the Tangent root is not
// Tangent's, and a bookmark moved into it is left alone.
TEST_F(TangentSavedTabBridgeTest, ABookmarkOutsideTheTangentTreeGetsNoTabId) {
  WaitForModelLoad();
  ASSERT_TRUE(AddRow(NewUuid(), "https://here.example/"));
  bookmarks::BookmarkNode::MetaInfoMap meta;
  meta[kSpaceUuidKey] = other_space_id_.AsLowercaseString();
  const bookmarks::BookmarkNode* bar = model()->bookmark_bar_node();
  const bookmarks::BookmarkNode* stray =
      model()->AddFolder(bar, 0, u"stray", &meta);
  const bookmarks::BookmarkNode* bookmark = AddSynced(bar);
  ASSERT_TRUE(stray && bookmark);
  model()->Move(bookmark, stray, 0);
  ASSERT_EQ(bookmark->parent(), stray);
  EXPECT_FALSE(TabIdOf(bookmark).is_valid());
}

TEST_F(TangentSavedTabBridgeTest, ADeliveryKeepsEveryTabIdUnique) {
  WaitForModelLoad();
  const base::Uuid existing = NewUuid(), arriving = NewUuid();
  const auto existing_id = AddRow(existing, "https://here.example/");
  ASSERT_TRUE(existing_id);
  const bookmarks::BookmarkNode* space = FindSpaceFolder(space_id_);
  ASSERT_TRUE(space);
  BoundRowsObserver observer(bridge(), space_id_);

  model()->BeginExtensiveChanges();
  const bookmarks::BookmarkNode* missing = AddSynced(space);
  const bookmarks::BookmarkNode* first = AddSynced(space, arriving);
  const bookmarks::BookmarkNode* again = AddSynced(space, arriving);
  const bookmarks::BookmarkNode* deep = AddFolder(AddFolder(space));
  const bookmarks::BookmarkNode* nested_again = AddSynced(deep, arriving);
  const bookmarks::BookmarkNode* nested_existing = AddSynced(deep, existing);
  const bookmarks::BookmarkNode* copies_minted =
      AddSynced(deep, TabIdOf(missing));
  const bookmarks::BookmarkNode* broken = AddSynced(space);
  model()->SetNodeMetaInfo(broken, kTabUuidKey, "not an id");
  model()->EndExtensiveChanges();

  EXPECT_EQ(TabIdOf(first), arriving) << "the first to arrive keeps it";
  const auto row = bridge()->RowForTabId(space_id_, existing);
  ASSERT_TRUE(row);
  EXPECT_EQ(row->saved_id, *existing_id) << "a row that was here keeps it";
  std::set<base::Uuid> ids = {existing};
  for (const bookmarks::BookmarkNode* node :
       {missing, first, again, nested_again, nested_existing, copies_minted,
        broken}) {
    EXPECT_TRUE(TabIdOf(node).is_valid());
    EXPECT_TRUE(ids.insert(TabIdOf(node)).second);
  }
}

// An id given up during a delivery is free again, and one taken by a write or
// a move is not.
TEST_F(TangentSavedTabBridgeTest, ADeliveryFollowsRemovalsRebindingsAndMoves) {
  WaitForModelLoad();
  ASSERT_TRUE(AddRow(NewUuid(), "https://here.example/"));
  const bookmarks::BookmarkNode* space = FindSpaceFolder(space_id_);
  ASSERT_TRUE(space);
  const base::Uuid removed = NewUuid(), in_folder = NewUuid(),
                   old_id = NewUuid(), new_id = NewUuid(), outside = NewUuid();
  const bookmarks::BookmarkNode* bookmark =
      AddSynced(model()->bookmark_bar_node(), outside);
  BoundRowsObserver observer(bridge(), space_id_);
  const auto remove = [&](const bookmarks::BookmarkNode* node) {
    model()->Remove(node, bookmarks::metrics::BookmarkEditSource::kOther,
                    FROM_HERE);
  };

  model()->BeginExtensiveChanges();
  remove(AddSynced(space, removed));
  EXPECT_EQ(TabIdOf(AddSynced(space, removed)), removed);
  EXPECT_NE(TabIdOf(AddSynced(space, removed)), removed);

  const bookmarks::BookmarkNode* folder = AddFolder(space);
  AddSynced(folder, in_folder);
  remove(folder);
  EXPECT_EQ(TabIdOf(AddSynced(space, in_folder)), in_folder);

  const bookmarks::BookmarkNode* rebound = AddSynced(space, old_id);
  model()->SetNodeMetaInfo(rebound, kTabUuidKey, new_id.AsLowercaseString());
  EXPECT_EQ(TabIdOf(rebound), new_id);
  EXPECT_NE(TabIdOf(AddSynced(space, new_id)), new_id);
  EXPECT_EQ(TabIdOf(AddSynced(space, old_id)), old_id);

  EXPECT_TRUE(TabIdOf(AddSynced(space)).is_valid());
  model()->Move(bookmark, space, 0);
  EXPECT_EQ(TabIdOf(bookmark), outside);
  EXPECT_NE(TabIdOf(AddSynced(space, outside)), outside);
  model()->EndExtensiveChanges();

  // A write between two deliveries counts in the second.
  const base::Uuid between = NewUuid();
  ASSERT_TRUE(AddRow(between, "https://between.example/"));
  model()->BeginExtensiveChanges();
  EXPECT_NE(TabIdOf(AddSynced(space, between)), between);
  model()->EndExtensiveChanges();
  EXPECT_TRUE(bridge()->RowForTabId(space_id_, between));
}

// A second tagged root hides the tree, and rows that arrive then are not
// bound. Their ids count once the tree is back.
TEST_F(TangentSavedTabBridgeTest, IdsThatArriveUnderASecondRootCount) {
  WaitForModelLoad();
  ASSERT_TRUE(AddRow(NewUuid(), "https://here.example/"));
  const bookmarks::BookmarkNode* space = FindSpaceFolder(space_id_);
  ASSERT_TRUE(space);
  const base::Uuid hidden = NewUuid();

  model()->BeginExtensiveChanges();
  AddSynced(space);
  bookmarks::BookmarkNode::MetaInfoMap meta;
  meta["tangent.root"] = "1";
  const bookmarks::BookmarkNode* second =
      model()->AddFolder(model()->other_node(), 0, u"Tangent", &meta);
  const bookmarks::BookmarkNode* unseen = AddSynced(space, hidden);
  model()->Remove(second, bookmarks::metrics::BookmarkEditSource::kOther,
                  FROM_HERE);
  EXPECT_NE(TabIdOf(AddSynced(space, hidden)), hidden);
  model()->EndExtensiveChanges();
  EXPECT_EQ(TabIdOf(unseen), hidden);
  EXPECT_TRUE(bridge()->RowForTabId(space_id_, hidden));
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

// The BookmarkModel is the authority and sync is one of its writers. A sync
// deletion of a favorite stands even when no live instance can follow it:
// replaying the deleted subtree would carry it back to every device.
TEST_F(TangentSavedTabBridgeTest,
       ExternalFavoritesDeletionStandsWhenNoLiveInstanceCanFollow) {
  WaitForModelLoad();
  const base::Uuid first_tab = NewUuid();
  const base::Uuid second_tab = NewUuid();
  const std::optional<base::Uuid> first =
      AddRow(first_tab, "https://removal-stands-first.example/");
  const std::optional<base::Uuid> second =
      AddRow(second_tab, "https://removal-stands-second.example/");
  ASSERT_TRUE(first && second);
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *first, true));
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *second, true));
  const bookmarks::BookmarkNode* favorites = FindFavoritesFolder();
  ASSERT_NE(favorites, nullptr);
  const base::Uuid folder_id = favorites->uuid();

  // This isolated fixture has no workspace catalog entry, so no live
  // instance has a space to demote into. That is the follower's problem,
  // never a reason to undo the authority's write.
  model()->Remove(favorites, bookmarks::metrics::BookmarkEditSource::kOther,
                  FROM_HERE);
  task_environment_.RunUntilIdle();

  EXPECT_EQ(model()->GetNodeByUuid(
                folder_id, bookmarks::BookmarkModel::NodeTypeForUuidLookup::
                               kLocalOrSyncableNodes),
            nullptr);
  EXPECT_TRUE(bridge()->FavoriteRows().empty());
  EXPECT_FALSE(bridge()->RowForSavedId(space_id_, *first));
  EXPECT_FALSE(bridge()->RowForSavedId(space_id_, *second));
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

  // Both outside removals stand; the outer one's favorite identities were
  // read before the nested removal ran, and nothing restores either.
  EXPECT_EQ(model()->GetNodeByUuid(
                ordinary_id, bookmarks::BookmarkModel::NodeTypeForUuidLookup::
                                 kLocalOrSyncableNodes),
            nullptr);
  EXPECT_EQ(model()->GetNodeByUuid(
                favorites_id, bookmarks::BookmarkModel::NodeTypeForUuidLookup::
                                  kLocalOrSyncableNodes),
            nullptr);
  EXPECT_TRUE(bridge()->FavoriteRows().empty());
  EXPECT_FALSE(bridge()->RowForSavedId(space_id_, *saved));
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

TEST_F(TangentSavedTabBridgeTest, FavoriteEditsKeepTheOriginalBinding) {
  WaitForModelLoad();
  const auto tab = NewUuid();
  const auto saved = AddRow(tab, "https://example.com/");
  ASSERT_TRUE(saved);
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *saved, true));
  ASSERT_TRUE(bridge()->SetNodeIcon(space_id_, *saved, "phosphor:star"));
  ASSERT_TRUE(bridge()->RenameNode(space_id_, *saved, u"Mail", false));
  const GURL updated("https://example.com/inbox");
  ASSERT_TRUE(bridge()->SetNodeUrl(space_id_, *saved, updated));
  const auto row = bridge()->RowForSavedId(other_space_id_, *saved);
  ASSERT_TRUE(row);
  EXPECT_TRUE(row->is_favorite);
  EXPECT_EQ(tab, row->tab_id);
  EXPECT_EQ("phosphor:star", row->icon);
  EXPECT_EQ(u"Mail", row->title);
  EXPECT_EQ(updated, row->url);
  ASSERT_TRUE(bridge()->SetNodeIcon(space_id_, *saved, ""));
  const auto favorites = bridge()->FavoriteRows();
  ASSERT_EQ(1u, favorites.size());
  EXPECT_TRUE(favorites.front().icon.empty());
  EXPECT_FALSE(bridge()->SetNodeIcon(space_id_, NewUuid(), "🧪"));
}

TEST_F(TangentSavedTabBridgeTest, FolderIconUsesSyncedMetaInfoGrammar) {
  WaitForModelLoad();
  const std::optional<base::Uuid> folder_id =
      bridge()->CreateFolder(space_id_, "Work", u"Research");
  ASSERT_TRUE(folder_id);

  ASSERT_TRUE(
      bridge()->SetNodeIcon(space_id_, *folder_id, "phosphor:folder-open"));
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

  ASSERT_TRUE(bridge()->SetNodeIcon(space_id_, *folder_id, "🧪"));
  EXPECT_EQ("🧪", bridge()->RowsForSpace(space_id_)[0].icon);
  ASSERT_TRUE(bridge()->SetNodeIcon(space_id_, *folder_id, ""));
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

TEST_F(TangentSavedTabBridgeTest,
       ExternalMoveIntoTheFavoritesStandsWhenNoLiveInstanceCanFollow) {
  WaitForModelLoad();
  const base::Uuid tab_id = NewUuid();
  const std::optional<base::Uuid> saved =
      AddRow(tab_id, "https://external-move.example/");
  ASSERT_TRUE(saved);
  const std::optional<base::Uuid> favorite_seed =
      AddRow(NewUuid(), "https://favorite-seed.example/");
  ASSERT_TRUE(favorite_seed);
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *favorite_seed, true));

  const bookmarks::BookmarkNode* favorites = FindFavoritesFolder();
  ASSERT_NE(favorites, nullptr);
  const bookmarks::BookmarkNode* row = model()->GetNodeByUuid(
      *saved,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(row, nullptr);

  // The workspace service has no catalog entry for this isolated test space.
  // The move is still the authority's state.
  model()->Move(row, favorites, favorites->children().size());
  task_environment_.RunUntilIdle();

  EXPECT_EQ(row->parent(), favorites);
  const std::optional<TangentSavedTabBridge::Row> resolved =
      bridge()->RowForSavedId(space_id_, *saved);
  ASSERT_TRUE(resolved);
  EXPECT_TRUE(resolved->is_favorite);
  EXPECT_EQ(resolved->tab_id, tab_id);
}

// An outside writer rebinding a favorite to another tab is the authority's
// write too. The old live instance follows (it is demoted); the new binding is
// never rewritten back.
TEST_F(TangentSavedTabBridgeTest, ExternalRebindingOfAFavoriteStands) {
  WaitForModelLoad();
  const base::Uuid old_tab = NewUuid();
  const std::optional<base::Uuid> saved =
      AddRow(old_tab, "https://external-rebind.example/");
  ASSERT_TRUE(saved);
  ASSERT_TRUE(bridge()->SetFavorite(space_id_, "Work", *saved, true));
  const bookmarks::BookmarkNode* row = model()->GetNodeByUuid(
      *saved,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(row, nullptr);

  const base::Uuid new_tab = NewUuid();
  model()->SetNodeMetaInfo(row, kTabUuidKey, new_tab.AsLowercaseString());
  task_environment_.RunUntilIdle();

  std::string bound;
  ASSERT_TRUE(row->GetMetaInfo(kTabUuidKey, &bound));
  EXPECT_EQ(bound, new_tab.AsLowercaseString());
  const std::optional<TangentSavedTabBridge::Row> resolved =
      bridge()->RowForSavedId(space_id_, *saved);
  ASSERT_TRUE(resolved);
  EXPECT_TRUE(resolved->is_favorite);
  EXPECT_EQ(resolved->tab_id, new_tab);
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

  workspace::WorkspaceState state_;
  std::unique_ptr<SpaceRegistry> registry_ = SpaceRegistry::CreateForTesting(
      base::CreateUniqueTempDirectoryScopedToTest().AppendASCII("catalog"), {});
  base::ScopedClosureRunner move_ = registry_->BeginSpaceMove();
  std::unique_ptr<TestingProfile> target_profile_;
};

// Giving a single row an id without reading the other rows, and reading the
// whole tree for every row: both have to leave the same bookmarks and tell
// observers the same, whatever arrives, moves, goes, or is changed by another
// observer before or after the bridge hears of it.
TEST_F(TangentSavedTabBridgeFolderMoveTest,
       RandomChangesMatchReadingTheWholeTree) {
  WaitForModelLoad();
  bookmarks::test::WaitForBookmarkModelToLoad(target_model());
  RandomChanges now(model(), space_id_), old(target_model(), space_id_);
  // These come before the bridges among the observers of the models.
  Meddler early_now(model(), 1), early_old(target_model(), 1);
  now.Observe(bridge());
  old.Observe(target_bridge());
  target_bridge()->ReadWholeTreePerRowForTesting();
  Meddler late_now(model(), 2), late_old(target_model(), 2);

  for (int step = 0; step < 4000; ++step) {
    now.Step();
    old.Step();
    ASSERT_TRUE(now.seen == old.seen) << "step " << step;
    ASSERT_EQ(now.Bookmarks(), old.Bookmarks()) << "step " << step;
    now.seen.clear();
    old.seen.clear();
  }
  EXPECT_LT(bridge()->tab_id_nodes_read_for_testing(),
            target_bridge()->tab_id_nodes_read_for_testing());
}

// Tab ids are unique within a profile, not between profiles.
TEST_F(TangentSavedTabBridgeFolderMoveTest,
       DeliveriesToTwoProfilesDoNotShareTabIds) {
  WaitForBothModels();
  ASSERT_TRUE(AddRow(NewUuid(), "https://here.example/"));
  ASSERT_TRUE(target_bridge()->AddRow(space_id_, "Work",
                                      GURL("https://there.example/"), u"row",
                                      std::nullopt, NewUuid()));
  const bookmarks::BookmarkNode* here = FindSpaceFolder(space_id_);
  const std::optional<base::Uuid> there_id =
      target_bridge()->SpaceFolderUuid(space_id_);
  ASSERT_TRUE(here && there_id);
  const bookmarks::BookmarkNode* there = target_model()->GetNodeByUuid(
      *there_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_TRUE(there);
  const base::Uuid tab_id = NewUuid();

  model()->BeginExtensiveChanges();
  target_model()->BeginExtensiveChanges();
  AddSynced(here);
  AddSyncedTo(target_model(), there);
  EXPECT_EQ(TabIdOf(AddSynced(here, tab_id)), tab_id);
  EXPECT_EQ(TabIdOf(AddSyncedTo(target_model(), there, tab_id)), tab_id);
  EXPECT_NE(TabIdOf(AddSynced(here, tab_id)), tab_id);
  target_model()->EndExtensiveChanges();
  EXPECT_NE(TabIdOf(AddSynced(here, tab_id)), tab_id);
  model()->EndExtensiveChanges();
  EXPECT_TRUE(bridge()->RowForTabId(space_id_, tab_id));
  EXPECT_TRUE(target_bridge()->RowForTabId(space_id_, tab_id));
}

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

  ASSERT_TRUE(bridge()->CanCopySpaceFolderTo(*target_bridge(), space_id_, state_));
  const std::optional<TangentSavedTabBridge::SpaceFolderCopyCounts> counts =
      bridge()->CopySpaceFolderTo(*target_bridge(), space_id_, state_, *registry_);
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
  EXPECT_FALSE(bridge()->CanCopySpaceFolderTo(*target_bridge(), space_id_, state_));
  // Undo is the target's folder removal.
  ASSERT_TRUE(target_bridge()->RemoveSpaceFolder(space_id_));
  EXPECT_TRUE(bridge()->CanCopySpaceFolderTo(*target_bridge(), space_id_, state_));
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

  EXPECT_FALSE(bridge()->CanCopySpaceFolderTo(*target_bridge(), space_id_, state_));
  EXPECT_FALSE(bridge()->CopySpaceFolderTo(*target_bridge(), space_id_, state_, *registry_));
  EXPECT_EQ(target_bridge()->SpaceFolderUuid(space_id_), std::nullopt);
}

TEST_F(TangentSavedTabBridgeFolderMoveTest, AnAbsentFolderCopiesNothing) {
  WaitForBothModels();
  const size_t target_nodes = target_model()->other_node()->children().size();

  const std::optional<TangentSavedTabBridge::SpaceFolderCopyCounts> counts =
      bridge()->CopySpaceFolderTo(*target_bridge(), space_id_, state_, *registry_);

  ASSERT_TRUE(counts);
  EXPECT_EQ(counts->source_nodes, 0u);
  EXPECT_EQ(counts->copied_nodes, 0u);
  EXPECT_EQ(target_model()->other_node()->children().size(), target_nodes);
}

// Saved splits: a folder of two to four URL rows tagged with the split entries.
// Each test reads the BookmarkModel itself, never only the bridge's projection.
TangentSavedTabBridge::SavedSplitPane SplitPane(const std::string& url,
                                                const base::Uuid& tab_id) {
  return {GURL(url), u"pane", tab_id};
}

TEST_F(TangentSavedTabBridgeTest, SaveSplitWritesOneFolderOfTwoRowsInPaneOrder) {
  WaitForModelLoad();
  const std::optional<base::Uuid> anchor = AddRow(NewUuid(), "https://a.test/");
  ASSERT_TRUE(anchor);
  const base::Uuid left = NewUuid();
  const base::Uuid right = NewUuid();
  CountingObserver observer;
  bridge()->AddObserver(&observer);
  ASSERT_EQ(observer.changed, 1);
  const std::optional<base::Uuid> folder_id = bridge()->CreateSavedSplit(
      space_id_, "Work",
      {SplitPane("https://left.test/", left),
       SplitPane("https://right.test/", right)},
      SavedSplitLayout::kStacked, 0.3, Before(*anchor));
  bridge()->RemoveObserver(&observer);
  ASSERT_TRUE(folder_id);
  // One grouped change: one projection invalidation beyond the initial sync.
  EXPECT_EQ(observer.changed, 2);

  const bookmarks::BookmarkNode* space_folder = FindSpaceFolder(space_id_);
  ASSERT_EQ(space_folder->children().size(), 2u);
  const bookmarks::BookmarkNode* folder = space_folder->children()[0].get();
  EXPECT_EQ(folder->uuid(), *folder_id);
  EXPECT_TRUE(folder->GetTitle().empty());
  std::string layout;
  std::string ratio;
  ASSERT_TRUE(folder->GetMetaInfo(kSavedSplitLayoutKey, &layout));
  ASSERT_TRUE(folder->GetMetaInfo(kSavedSplitRatioKey, &ratio));
  EXPECT_EQ(layout, "stacked");
  EXPECT_EQ(ratio, "0.3");
  ASSERT_EQ(folder->children().size(), 2u);
  EXPECT_EQ(folder->children()[0]->url(), GURL("https://left.test/"));
  EXPECT_EQ(folder->children()[1]->url(), GURL("https://right.test/"));

  // The projection: the folder row carries the split, its rows follow.
  const std::vector<TangentSavedTabBridge::Row> rows =
      bridge()->RowsForSpace(space_id_);
  ASSERT_EQ(rows.size(), 4u);
  EXPECT_TRUE(rows[0].is_folder);
  EXPECT_EQ(rows[0].split_layout, SavedSplitLayout::kStacked);
  EXPECT_DOUBLE_EQ(rows[0].split_ratio, 0.3);
  EXPECT_EQ(rows[1].tab_id, left);
  EXPECT_EQ(rows[1].depth, 1);
  EXPECT_EQ(rows[2].tab_id, right);
  EXPECT_FALSE(rows[3].is_folder);
  EXPECT_FALSE(rows[3].split_layout);

  const std::optional<TangentSavedTabBridge::SavedSplit> by_tab =
      bridge()->SavedSplitForTabId(space_id_, right);
  ASSERT_TRUE(by_tab);
  EXPECT_EQ(by_tab->folder_id, *folder_id);
  EXPECT_EQ(by_tab->panes[0].tab_id, left);
  // A root row is in no split.
  EXPECT_FALSE(bridge()->SavedSplitForTabId(space_id_, rows[3].tab_id));
}

TEST_F(TangentSavedTabBridgeTest, SaveSplitRefusesABoundTabAndABadShape) {
  WaitForModelLoad();
  const base::Uuid saved_tab = NewUuid();
  ASSERT_TRUE(AddRow(saved_tab, "https://saved.test/"));
  const size_t before = FindSpaceFolder(space_id_)->children().size();
  // A tab already bound to a row never becomes a second row.
  EXPECT_FALSE(bridge()->CreateSavedSplit(
      space_id_, "Work",
      {SplitPane("https://a.test/", saved_tab),
       SplitPane("https://b.test/", NewUuid())},
      SavedSplitLayout::kSideBySide, 0.5, std::nullopt));
  const base::Uuid same = NewUuid();
  EXPECT_FALSE(bridge()->CreateSavedSplit(
      space_id_, "Work",
      {SplitPane("https://a.test/", same), SplitPane("https://b.test/", same)},
      SavedSplitLayout::kSideBySide, 0.5, std::nullopt));
  for (const double ratio : {0.0, 1.0, -1.0}) {
    EXPECT_FALSE(bridge()->CreateSavedSplit(
        space_id_, "Work",
        {SplitPane("https://a.test/", NewUuid()),
         SplitPane("https://b.test/", NewUuid())},
        SavedSplitLayout::kSideBySide, ratio, std::nullopt));
  }
  EXPECT_EQ(FindSpaceFolder(space_id_)->children().size(), before);
}

TEST_F(TangentSavedTabBridgeTest, SavedSplitValidatesEveryMemberAndItsOrder) {
  WaitForModelLoad();
  for (size_t count : {3u, 4u}) {
    std::vector<TangentSavedTabBridge::SavedSplitPane> panes;
    std::vector<base::Uuid> ids;
    for (size_t i = 0; i < count; ++i) {
      ids.push_back(NewUuid());
      panes.push_back(SplitPane("https://same.test/", ids.back()));
    }
    auto duplicate = panes;
    duplicate.back().tab_id = ids.front();
    EXPECT_FALSE(bridge()->CreateSavedSplit(space_id_, "Work", duplicate,
                                            SavedSplitLayout::kStacked, 0.5,
                                            std::nullopt));
    const auto folder = bridge()->CreateSavedSplit(space_id_, "Work", panes,
                                                   SavedSplitLayout::kStacked,
                                                   0.5, std::nullopt);
    ASSERT_TRUE(folder);
    auto split = bridge()->GetSavedSplit(space_id_, *folder);
    ASSERT_TRUE(split);
    EXPECT_EQ(split->TabIds(), ids);
    auto missing = ids;
    missing.pop_back();
    EXPECT_FALSE(bridge()->SetSavedSplitShape(
        space_id_, *folder, SavedSplitLayout::kStacked, 0.5, missing));
    std::ranges::reverse(ids);
    ASSERT_TRUE(bridge()->SetSavedSplitShape(
        space_id_, *folder, SavedSplitLayout::kSideBySide, 0.5, ids));
    split = bridge()->GetSavedSplit(space_id_, *folder);
    ASSERT_TRUE(split);
    EXPECT_EQ(split->TabIds(), ids);
    ASSERT_TRUE(bridge()->DissolveSavedSplit(space_id_, *folder));
    const auto rows = bridge()->RowsForSpace(space_id_);
    ASSERT_GE(rows.size(), count);
    for (size_t i = 0; i < count; ++i) {
      EXPECT_EQ(rows[rows.size() - count + i].tab_id, ids[i]);
    }
  }
}

TEST_F(TangentSavedTabBridgeTest,
       MalformedSplitFoldersProjectAsFoldersUntouched) {
  WaitForModelLoad();
  ASSERT_TRUE(AddRow(NewUuid(), "https://seed.test/"));
  const bookmarks::BookmarkNode* space_folder = FindSpaceFolder(space_id_);
  bookmarks::BookmarkNode::MetaInfoMap meta;
  meta[kSavedSplitLayoutKey] = "side_by_side";
  meta[kSavedSplitRatioKey] = "0.5";
  // One row (a sync merge lost the other), five rows, and two rows of
  // which one is a folder: all carry the entries, none is a split.
  const bookmarks::BookmarkNode* one = model()->AddFolder(
      space_folder, space_folder->children().size(), u"one", &meta);
  model()->AddURL(one, 0, u"a", GURL("https://one.test/"));
  const bookmarks::BookmarkNode* five = model()->AddFolder(
      space_folder, space_folder->children().size(), u"five", &meta);
  for (size_t i = 0; i < 5; ++i) {
    model()->AddURL(five, i, u"r", GURL("https://five.test/"));
  }
  const bookmarks::BookmarkNode* nested = model()->AddFolder(
      space_folder, space_folder->children().size(), u"nested", &meta);
  model()->AddURL(nested, 0, u"r", GURL("https://nested.test/"));
  model()->AddFolder(nested, 1, u"inner");
  // And an unknown layout name on an otherwise well-formed folder.
  bookmarks::BookmarkNode::MetaInfoMap odd;
  odd[kSavedSplitLayoutKey] = "diagonal";
  const bookmarks::BookmarkNode* unknown = model()->AddFolder(
      space_folder, space_folder->children().size(), u"odd", &odd);
  model()->AddURL(unknown, 0, u"r", GURL("https://odd1.test/"));
  model()->AddURL(unknown, 1, u"r", GURL("https://odd2.test/"));

  for (const TangentSavedTabBridge::Row& row :
       bridge()->RowsForSpace(space_id_)) {
    EXPECT_FALSE(row.split_layout) << base::UTF16ToUTF8(row.title);
  }
  for (const bookmarks::BookmarkNode* folder : {one, five, nested, unknown}) {
    EXPECT_FALSE(bridge()->GetSavedSplit(space_id_, folder->uuid()));
    // Nothing a split mutator does touches a malformed folder.
    EXPECT_FALSE(bridge()->DissolveSavedSplit(space_id_, folder->uuid()));
    EXPECT_FALSE(bridge()->RemoveSavedSplit(space_id_, folder->uuid()));
    EXPECT_FALSE(bridge()->ResetSavedSplitNameAndIcon(space_id_,
                                                      folder->uuid()));
    EXPECT_FALSE(bridge()->SetSavedSplitShape(
        space_id_, folder->uuid(), SavedSplitLayout::kStacked, 0.4,
        {NewUuid(), NewUuid()}));
  }
  EXPECT_EQ(one->children().size(), 1u);
  EXPECT_EQ(five->children().size(), 5u);
  EXPECT_EQ(nested->children().size(), 2u);
  EXPECT_EQ(one->GetTitle(), u"one");
  std::string layout;
  ASSERT_TRUE(five->GetMetaInfo(kSavedSplitLayoutKey, &layout));
  EXPECT_EQ(layout, "side_by_side");
}

TEST_F(TangentSavedTabBridgeTest, SavedSplitShapeFollowsTheLoadedSplit) {
  WaitForModelLoad();
  const base::Uuid left = NewUuid();
  const base::Uuid right = NewUuid();
  const std::optional<base::Uuid> folder_id = bridge()->CreateSavedSplit(
      space_id_, "Work",
      {SplitPane("https://left.test/", left),
       SplitPane("https://right.test/", right)},
      SavedSplitLayout::kSideBySide, 0.5, std::nullopt);
  ASSERT_TRUE(folder_id);
  // A swap reverses the rows; ratio and layout are written alongside.
  EXPECT_TRUE(bridge()->SetSavedSplitShape(
      space_id_, *folder_id, SavedSplitLayout::kStacked, 0.25, {right, left}));
  std::optional<TangentSavedTabBridge::SavedSplit> split =
      bridge()->GetSavedSplit(space_id_, *folder_id);
  ASSERT_TRUE(split);
  EXPECT_EQ(split->layout, SavedSplitLayout::kStacked);
  EXPECT_DOUBLE_EQ(split->ratio, 0.25);
  EXPECT_EQ(split->panes[0].tab_id, right);
  EXPECT_EQ(split->panes[1].tab_id, left);
  // Tabs that are not the split's are refused; nothing changes.
  EXPECT_FALSE(bridge()->SetSavedSplitShape(space_id_, *folder_id,
                                            SavedSplitLayout::kSideBySide, 0.5,
                                            {right, NewUuid()}));
  EXPECT_FALSE(bridge()->SetSavedSplitShape(
      space_id_, *folder_id, SavedSplitLayout::kSideBySide, 1.5, {right, left}));
  split = bridge()->GetSavedSplit(space_id_, *folder_id);
  EXPECT_EQ(split->layout, SavedSplitLayout::kStacked);
  EXPECT_DOUBLE_EQ(split->ratio, 0.25);
}

TEST_F(TangentSavedTabBridgeTest, SeparatingASavedSplitPromotesItsRowsInPlace) {
  WaitForModelLoad();
  const std::optional<base::Uuid> first = AddRow(NewUuid(), "https://1.test/");
  const base::Uuid left = NewUuid();
  const base::Uuid right = NewUuid();
  const std::optional<base::Uuid> folder_id = bridge()->CreateSavedSplit(
      space_id_, "Work",
      {SplitPane("https://left.test/", left),
       SplitPane("https://right.test/", right)},
      SavedSplitLayout::kSideBySide, 0.5, std::nullopt);
  ASSERT_TRUE(first && folder_id);
  ASSERT_TRUE(AddRow(NewUuid(), "https://3.test/"));
  EXPECT_TRUE(bridge()->DissolveSavedSplit(space_id_, *folder_id));
  const bookmarks::BookmarkNode* space_folder = FindSpaceFolder(space_id_);
  ASSERT_EQ(space_folder->children().size(), 4u);
  EXPECT_EQ(space_folder->children()[1]->url(), GURL("https://left.test/"));
  EXPECT_EQ(space_folder->children()[2]->url(), GURL("https://right.test/"));
  EXPECT_FALSE(bridge()->GetSavedSplit(space_id_, *folder_id));
  EXPECT_TRUE(bridge()->RowForTabId(space_id_, left));
}

TEST_F(TangentSavedTabBridgeTest, UnsavingASavedSplitRemovesTheFolderAndRows) {
  WaitForModelLoad();
  const base::Uuid left = NewUuid();
  const std::optional<base::Uuid> folder_id = bridge()->CreateSavedSplit(
      space_id_, "Work",
      {SplitPane("https://left.test/", left),
       SplitPane("https://right.test/", NewUuid())},
      SavedSplitLayout::kSideBySide, 0.5, std::nullopt);
  ASSERT_TRUE(folder_id);
  EXPECT_TRUE(bridge()->RemoveSavedSplit(space_id_, *folder_id));
  EXPECT_TRUE(FindSpaceFolder(space_id_)->children().empty());
  EXPECT_FALSE(bridge()->RowForTabId(space_id_, left));
}

TEST_F(TangentSavedTabBridgeTest, ATabDroppedOnASavedRowSplitsItInPlace) {
  WaitForModelLoad();
  const base::Uuid row_tab = NewUuid();
  ASSERT_TRUE(AddRow(NewUuid(), "https://before.test/"));
  const std::optional<base::Uuid> row = AddRow(row_tab, "https://row.test/");
  ASSERT_TRUE(AddRow(NewUuid(), "https://after.test/"));
  const base::Uuid joining = NewUuid();
  const std::optional<base::Uuid> folder_id = bridge()->CreateSavedSplitFromRow(
      space_id_, *row, SplitPane("https://joining.test/", joining),
      /*joining_pane=*/0, SavedSplitLayout::kSideBySide, 0.5);
  ASSERT_TRUE(folder_id);
  const bookmarks::BookmarkNode* space_folder = FindSpaceFolder(space_id_);
  ASSERT_EQ(space_folder->children().size(), 3u);
  EXPECT_EQ(space_folder->children()[1]->uuid(), *folder_id);
  const std::optional<TangentSavedTabBridge::SavedSplit> split =
      bridge()->GetSavedSplit(space_id_, *folder_id);
  ASSERT_TRUE(split);
  EXPECT_EQ(split->panes[0].tab_id, joining);
  EXPECT_EQ(split->panes[1].tab_id, row_tab);
  EXPECT_EQ(split->panes[1].saved_id, *row);
  // A tab already saved cannot join; the row stays where it was.
  EXPECT_FALSE(bridge()->CreateSavedSplitFromRow(
      space_id_, space_folder->children()[0]->uuid(),
      SplitPane("https://x.test/", row_tab), 1, SavedSplitLayout::kSideBySide,
      0.5));
  EXPECT_TRUE(space_folder->children()[0]->is_url());
}

// A saved split holds exactly its two rows: neither row moves out or is
// removed on its own, and nothing moves in; the split itself still moves.
TEST_F(TangentSavedTabBridgeTest, ASavedSplitsRowsMoveAndGoOnlyWithIt) {
  WaitForModelLoad();
  const std::optional<base::Uuid> loose = AddRow(NewUuid(), "https://loose.test/");
  const std::optional<base::Uuid> folder_id = bridge()->CreateSavedSplit(
      space_id_, "Work",
      {SplitPane("https://left.test/", NewUuid()),
       SplitPane("https://right.test/", NewUuid())},
      SavedSplitLayout::kSideBySide, 0.5, std::nullopt);
  ASSERT_TRUE(loose && folder_id);
  const std::optional<TangentSavedTabBridge::SavedSplit> split =
      bridge()->GetSavedSplit(space_id_, *folder_id);
  ASSERT_TRUE(split);
  const base::Uuid left_row = split->panes[0].saved_id;

  EXPECT_FALSE(bridge()->MoveRow(space_id_, left_row, std::nullopt,
                                 std::nullopt));
  EXPECT_FALSE(bridge()->MoveRow(space_id_, *loose, *folder_id, std::nullopt));
  EXPECT_FALSE(bridge()->RemoveRow(space_id_, left_row));
  ASSERT_TRUE(bridge()->GetSavedSplit(space_id_, *folder_id));
  EXPECT_EQ(bridge()->GetSavedSplit(space_id_, *folder_id)->panes[0].saved_id,
            left_row);

  // The split moves as one item.
  EXPECT_TRUE(bridge()->MoveRow(space_id_, *folder_id, std::nullopt,
                                TangentSavedTabBridge::InsertBefore(*loose)));
  const bookmarks::BookmarkNode* space_folder = FindSpaceFolder(space_id_);
  ASSERT_EQ(space_folder->children().size(), 2u);
  EXPECT_EQ(space_folder->children()[0]->uuid(), *folder_id);
  EXPECT_TRUE(bridge()->GetSavedSplit(space_id_, *folder_id));
}

TEST_F(TangentSavedTabBridgeTest, ResetNameAndIconClearsBothOnASavedSplit) {
  WaitForModelLoad();
  const std::optional<base::Uuid> folder_id = bridge()->CreateSavedSplit(
      space_id_, "Work",
      {SplitPane("https://left.test/", NewUuid()),
       SplitPane("https://right.test/", NewUuid())},
      SavedSplitLayout::kSideBySide, 0.5, std::nullopt);
  ASSERT_TRUE(folder_id);
  ASSERT_TRUE(bridge()->RenameNode(space_id_, *folder_id, u"Reading",
                                   /*expect_folder=*/true));
  ASSERT_TRUE(bridge()->SetNodeIcon(space_id_, *folder_id, "📚"));
  std::optional<TangentSavedTabBridge::SavedSplit> split =
      bridge()->GetSavedSplit(space_id_, *folder_id);
  EXPECT_EQ(split->title, u"Reading");
  EXPECT_EQ(split->icon, "📚");
  EXPECT_TRUE(bridge()->ResetSavedSplitNameAndIcon(space_id_, *folder_id));
  split = bridge()->GetSavedSplit(space_id_, *folder_id);
  ASSERT_TRUE(split);
  EXPECT_TRUE(split->title.empty());
  EXPECT_TRUE(split->icon.empty());
}

}  // namespace
}  // namespace tangent
