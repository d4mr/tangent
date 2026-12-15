// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

namespace tangent::presentation_test {

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SavedAndFavoritePairsOpenWithoutMovingEitherSource) {
  for (bool favorite : {false, true}) {
    SCOPED_TRACE(favorite);
    const base::Uuid space = base::Uuid::GenerateRandomV4();
    const auto id = space.AsLowercaseString();
    Browser *host = AddBoundSpace(id);
    ASSERT_TRUE(host);
    const auto anchor = AddTab(host, true);
    SelectSpace(id);
    SelectTab(anchor);
    const GURL first("https://first.example/");
    const GURL second("https://second.example/");
    const auto loaded = AddTab(host, false, first);
    const auto unloaded = base::Uuid::GenerateRandomV4();
    auto *bridge = TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
    ASSERT_TRUE(bridge && bridge->ready());
    const auto a = bridge->AddRow(space, "Test", first, u"One", std::nullopt,
                                  base::Uuid::ParseLowercase(loaded));
    const auto b = bridge->AddRow(space, "Test", second, u"Two", std::nullopt,
                                  unloaded);
    ASSERT_TRUE(a && b);
    const auto left = SavedTarget(id, a->AsLowercaseString());
    const auto right = SavedTarget(id, b->AsLowercaseString());
    if (favorite) {
      base::test::TestFuture<workspace::FavoriteMutationOutcome> moved;
      service_->SetFavorite(left, loaded, true, moved.GetCallback());
      ASSERT_EQ(moved.Get(), workspace::FavoriteMutationOutcome::kCommitted);
      ASSERT_TRUE(bridge->SetFavorite(space, "Test", *b, true));
    }
    const auto original = service_->Resolve(TabTarget(loaded));
    ASSERT_TRUE(original);
    const int before = host->tab_strip_model()->count();
    TangentContextMenus menus(*view_);
    ASSERT_FALSE(menus.BuildMultiTabMenu(id, {left, left}, {}));
    auto menu = menus.BuildMultiTabMenu(id, {left, right}, {});
    ASSERT_TRUE(menu);
    size_t split = 0;
    while (split < menu->GetItemCount() &&
           menu->GetLabelAt(split) != u"Open in Split View") {
      ++split;
    }
    ASSERT_LT(split, menu->GetItemCount());
    ASSERT_TRUE(menu->IsEnabledAt(split));
    service_->FailNextReplaceForTesting();
    menu->ActivatedAt(split);
    base::RunLoop().RunUntilIdle();
    ExpectSingle(id, anchor, host);
    EXPECT_EQ(host->tab_strip_model()->count(), before);

    if (favorite) {
      base::ListValue rows;
      for (const auto& saved : {*a, *b}) {
        base::DictValue row;
        row.Set("kind", "saved");
        row.Set("target", SavedTargetJson(id, saved.AsLowercaseString()));
        rows.Append(std::move(row));
      }
      base::DictValue drop;
      drop.Set("type", "sidebar_split_requested");
      drop.Set("targets", std::move(rows));
      drop.Set("space_id", base::Uuid::GenerateRandomV4().AsLowercaseString());
      view_->OnGpuiEvent(EventJson(drop.Clone()));
      base::RunLoop().RunUntilIdle();
      EXPECT_EQ(host->tab_strip_model()->count(), before);
      drop.Set("space_id", id);
      view_->OnGpuiEvent(EventJson(std::move(drop)));
    } else {
      menu->ActivatedAt(split);
    }
    base::RunLoop().RunUntilIdle();
    ASSERT_TRUE(Record() && Record()->displayed);
    const auto *shown = std::get_if<DisplayedSplit>(&*Record()->displayed);
    ASSERT_TRUE(shown);
    const auto one = shown->panes[0].tab_id.value();
    const auto two = shown->panes[1].tab_id.value();
    ASSERT_TRUE(ExpectSplit(id, one, two, two, host));
    ASSERT_EQ(host->tab_strip_model()->count(), before + 2);
    const auto pane_a = service_->Resolve(TabTarget(one));
    const auto pane_b = service_->Resolve(TabTarget(two));
    ASSERT_TRUE(pane_a && pane_b);
    EXPECT_EQ(pane_a.contents->GetVisibleURL(), first);
    EXPECT_EQ(pane_b.contents->GetVisibleURL(), second);
    EXPECT_EQ(service_->Resolve(TabTarget(loaded)).contents, original.contents);
    EXPECT_EQ(service_->Resolve(TabTarget(loaded)).host, original.host);
    EXPECT_FALSE(service_->Resolve(TabTarget(unloaded.AsLowercaseString())));
    const auto row_a = bridge->RowForSavedId(space, *a);
    const auto row_b = bridge->RowForSavedId(space, *b);
    ASSERT_TRUE(row_a && row_b);
    EXPECT_EQ(row_a->is_favorite, favorite);
    EXPECT_EQ(row_b->is_favorite, favorite);
    EXPECT_EQ(row_a->tab_id.AsLowercaseString(), loaded);
    EXPECT_EQ(row_b->tab_id, unloaded);
    ExpectSystemInvariants();

    // A delayed command cannot open a pair after a source disappears.
    ASSERT_TRUE(bridge->RemoveRow(space, *b));
    menu->ActivatedAt(split);
    base::RunLoop().RunUntilIdle();
    EXPECT_EQ(host->tab_strip_model()->count(), before + 2);
    ASSERT_TRUE(ExpectSplit(id, one, two, two, host));

    // Typing a URL in “Split with…” on the loaded source follows the same
    // copy policy, even when that page is owned by the Favorites host.
    SelectTab(loaded);
    base::DictValue typed;
    typed.Set("type", "split_open_url");
    typed.Set("target", TabTargetJson(loaded));
    typed.Set("input", second.spec());
    typed.Set("side", "right");
    view_->OnGpuiEvent(EventJson(std::move(typed)));
    base::RunLoop().RunUntilIdle();
    ASSERT_TRUE(Record() && Record()->displayed);
    const auto *result = std::get_if<DisplayedSplit>(&*Record()->displayed);
    ASSERT_TRUE(result);
    EXPECT_EQ(host->tab_strip_model()->count(), before + 4);
    EXPECT_EQ(service_->Resolve(TabTarget(loaded)).contents, original.contents);
    EXPECT_EQ(service_->Resolve(TabTarget(loaded)).host, original.host);
    ExpectSystemInvariants();
  }
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       FavoriteDropsHonorTheChosenSibling) {
  const base::Uuid space = base::Uuid::GenerateRandomV4();
  const std::string space_id = space.AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const auto displayed = AddTab(host, true);
  const auto incoming = AddTab(host, false);
  SelectSpace(space_id);
  SelectTab(displayed);
  auto *bridge = TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_TRUE(bridge && bridge->ready());
  const auto anchor = bridge->AddRow(
      space, "Test", GURL("https://anchor.example/"), u"Anchor", std::nullopt,
      base::Uuid::GenerateRandomV4());
  const auto saved = bridge->AddRow(
      space, "Test", GURL("https://saved.example/"), u"Saved", std::nullopt,
      base::Uuid::GenerateRandomV4());
  ASSERT_TRUE(anchor && saved);
  ASSERT_TRUE(bridge->SetFavorite(space, "Test", *anchor, true));

  auto drop = [&](std::string type, base::DictValue target,
                  const base::Uuid &before) {
    base::DictValue event;
    event.Set("type", std::move(type));
    event.Set("target", std::move(target));
    event.Set("favorite", true);
    event.Set("before_saved_id", before.AsLowercaseString());
    view_->OnGpuiEvent(EventJson(std::move(event)));
    base::RunLoop().RunUntilIdle();
  };

  // A stale target must leave the Today tab in its host with no saved row.
  const auto tab = base::Uuid::ParseLowercase(incoming);
  drop("tab_favorite_set", TabTargetJson(incoming), *saved);
  EXPECT_FALSE(bridge->RowForTabId(space, tab));
  ASSERT_NE(TangentTabId::FindInModel(host->tab_strip_model(), tab), nullptr);
  ASSERT_EQ(1u, bridge->FavoriteRows().size());

  drop("tab_favorite_set", TabTargetJson(incoming), *anchor);
  const auto promoted = bridge->RowForTabId(space, tab);
  ASSERT_TRUE(promoted && promoted->is_favorite);
  drop("saved_tab_favorite_changed",
       SavedTargetJson(space_id, saved->AsLowercaseString()),
       promoted->saved_id);
  const auto rows = bridge->FavoriteRows();
  ASSERT_EQ(3u, rows.size());
  EXPECT_EQ(*saved, rows[0].saved_id);
  EXPECT_EQ(tab, rows[1].tab_id);
  EXPECT_EQ(*anchor, rows[2].saved_id);
  ExpectSingle(space_id, displayed, host);
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExternalBookmarkFavoriteMoveRehomesSingleLiveInstance) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab_id = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab_id);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  const std::optional<base::Uuid> saved_id =
      bridge->AddRow(space_uuid, "Test space", GURL("https://example.test/"),
                     u"Example", std::nullopt, tab_uuid);
  ASSERT_TRUE(saved_id);

  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  ASSERT_NE(model, nullptr);
  const bookmarks::BookmarkNode *root = nullptr;
  for (const auto &child : model->other_node()->children()) {
    std::string tagged;
    if (child->GetMetaInfo("tangent.root", &tagged) && tagged == "1") {
      root = child.get();
      break;
    }
  }
  ASSERT_NE(root, nullptr);
  bookmarks::BookmarkNode::MetaInfoMap favorite_meta;
  favorite_meta["tangent.favorites"] = "1";
  const bookmarks::BookmarkNode *favorites =
      model->AddFolder(root, 0, u"Favorites", &favorite_meta);
  ASSERT_NE(favorites, nullptr);
  const bookmarks::BookmarkNode *row = model->GetNodeByUuid(
      *saved_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(row, nullptr);

  // External writer: bypass Tangent's UI and move the synced BookmarkNode.
  model->Move(row, favorites, favorites->children().size());
  base::RunLoop().RunUntilIdle();

  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  EXPECT_EQ(TangentTabId::FindInModel(host->tab_strip_model(), tab_uuid),
            nullptr);
  EXPECT_NE(
      TangentTabId::FindInModel(favorites_host->tab_strip_model(), tab_uuid),
      nullptr);
  EXPECT_EQ(favorites_host->tab_strip_model()->count(), 1);
  const std::optional<TangentSavedTabBridge::Row> committed =
      bridge->RowForSavedId(space_uuid, *saved_id);
  ASSERT_TRUE(committed);
  EXPECT_TRUE(committed->is_favorite);
  ASSERT_TRUE(Record()->displayed);
  const DisplayedTab *displayed =
      std::get_if<DisplayedTab>(&*Record()->displayed);
  ASSERT_NE(displayed, nullptr);
  EXPECT_TRUE(displayed->is_favorite);
  content::WebContents *favorite_contents =
      TangentTabId::FindInModel(favorites_host->tab_strip_model(), tab_uuid);
  ASSERT_NE(favorite_contents, nullptr);
  const int extension_tab_id =
      TangentExtensionApi::LogicalTabId(favorite_contents);
  ASSERT_GT(extension_tab_id, 0);
  for (const TabListMutation mutation :
       {TabListMutation::kPinTab, TabListMutation::kDuplicateTab,
        TabListMutation::kMoveTab, TabListMutation::kAddTabsToGroup}) {
    std::string error;
    EXPECT_TRUE(TangentExtensionApi::ShouldRejectTopologyMutation(
        extension_tab_id, browser()->GetProfile(),
        /*include_incognito=*/false, mutation, &error));
    EXPECT_FALSE(error.empty());
  }
  // Highlighting only the favorite is its activation, which favorites allow.
  std::string highlight_error;
  EXPECT_FALSE(TangentExtensionApi::ShouldRejectTopologyMutation(
      extension_tab_id, browser()->GetProfile(),
      /*include_incognito=*/false, TabListMutation::kHighlightActiveOnly,
      &highlight_error));
  EXPECT_FALSE(favorites_host->tab_strip_model()->IsTabPinned(0));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    FavoriteHostMoveFailureRestoresExactModelsThroughGenericRollback) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *source = AddBoundSpace(space_id);
  ASSERT_NE(source, nullptr);
  SelectSpace(space_id);
  AddTab(source, /*foreground=*/false);
  const std::string moved_tab = AddTab(source, /*foreground=*/true);
  AddTab(source, /*foreground=*/false);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid moved_uuid = base::Uuid::ParseLowercase(moved_tab);
  const std::optional<base::Uuid> saved_id = bridge->AddRow(
      space_uuid, "Rollback", GURL("https://favorite-rollback.example/"),
      u"Favorite rollback", std::nullopt, moved_uuid);
  ASSERT_TRUE(saved_id);

  // The favourites host is created lazily on the profile's FIRST favourite
  // materialization. Prime it with an unrelated favourite so the rollback
  // under test has a real target model with a real selection to restore --
  // asking for the host before any favourite exists returns null.
  const std::string primer_tab = AddTab(source, /*foreground=*/false);
  const std::optional<base::Uuid> primer_saved_id = bridge->AddRow(
      space_uuid, "Primer", GURL("https://favorite-primer.example/"),
      u"Favorite primer", std::nullopt,
      base::Uuid::ParseLowercase(primer_tab));
  ASSERT_TRUE(primer_saved_id);
  base::test::TestFuture<workspace::FavoriteMutationOutcome> primed;
  service_->SetFavorite(
      SavedTarget(space_id, primer_saved_id->AsLowercaseString()), primer_tab,
      /*favorite=*/true, primed.GetCallback());
  ASSERT_EQ(primed.Get(), workspace::FavoriteMutationOutcome::kCommitted);

  Browser *target = TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
      browser()->GetProfile());
  ASSERT_NE(target, nullptr);
  ASSERT_EQ(target->tab_strip_model()->count(), 1);
  TabStripModel *source_model = source->tab_strip_model();
  TabStripModel *target_model = target->tab_strip_model();
  const int moved_index = source_model->GetIndexOfWebContents(
      TangentTabId::FindInModel(source_model, moved_uuid));
  ASSERT_NE(moved_index, TabStripModel::kNoTab);
  ASSERT_EQ(source_model->count(), 3);
  const std::vector<raw_ptr<content::WebContents>> source_order = {
      source_model->GetWebContentsAt(0), source_model->GetWebContentsAt(1),
      source_model->GetWebContentsAt(2)};
  ui::ListSelectionModel source_selection;
  source_selection.AddIndexToSelection(static_cast<size_t>(moved_index));
  source_selection.AddIndexToSelection(2u);
  source_selection.set_active(static_cast<size_t>(moved_index));
  source_selection.set_anchor(2u);
  source_model->SetSelectionFromModel(source_selection);
  const ui::ListSelectionModel target_selection =
      target_model->selection_model().GetListSelectionModel();

  service_->FailNextHostTabMoveAfterInsertForTesting();
  base::test::TestFuture<workspace::FavoriteMutationOutcome> result;
  service_->SetFavorite(SavedTarget(space_id, saved_id->AsLowercaseString()),
                        moved_tab,
                        /*favorite=*/true, result.GetCallback());
  EXPECT_EQ(result.Get(), workspace::FavoriteMutationOutcome::kLiveMoveFailed);

  EXPECT_EQ(source_model->selection_model().GetListSelectionModel(),
            source_selection);
  EXPECT_EQ(target_model->selection_model().GetListSelectionModel(),
            target_selection);
  ASSERT_EQ(source_model->count(), 3);
  for (int index = 0; index < source_model->count(); ++index) {
    EXPECT_EQ(source_model->GetWebContentsAt(index), source_order[index].get());
  }
  EXPECT_NE(TangentTabId::FindInModel(source_model, moved_uuid), nullptr);
  EXPECT_EQ(TangentTabId::FindInModel(target_model, moved_uuid), nullptr);
  const std::optional<TangentSavedTabBridge::Row> row =
      bridge->RowForSavedId(space_uuid, *saved_id);
  ASSERT_TRUE(row);
  EXPECT_FALSE(row->is_favorite);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ExternalFavoriteMoveToOrdinaryBookmarksDemotesLiveInstance) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab_id = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab_id);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  const std::optional<base::Uuid> saved_id = bridge->AddRow(
      space_uuid, "Test space", GURL("https://favorite-to-bar.example/"),
      u"Favorite to bar", std::nullopt, tab_uuid);
  ASSERT_TRUE(saved_id);
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id->AsLowercaseString()),
                        tab_id,
                        /*favorite=*/true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);

  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  const bookmarks::BookmarkNode *row = model->GetNodeByUuid(
      *saved_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(row, nullptr);

  model->Move(row, model->bookmark_bar_node(),
              model->bookmark_bar_node()->children().size());
  base::RunLoop().RunUntilIdle();

  EXPECT_EQ(row->parent(), model->bookmark_bar_node());
  EXPECT_EQ(
      TangentTabId::FindInModel(favorites_host->tab_strip_model(), tab_uuid),
      nullptr);
  EXPECT_NE(TangentTabId::FindInModel(host->tab_strip_model(), tab_uuid),
            nullptr);
  EXPECT_FALSE(bridge->RowForSavedId(space_uuid, *saved_id).has_value());
  ASSERT_TRUE(Record()->active_displayed_tab());
  EXPECT_FALSE(Record()->active_displayed_tab()->is_favorite);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ExternalFavoriteIdentityChangeAndRemovalDemoteOldLiveInstances) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string changed_tab = AddTab(host, /*foreground=*/true);
  const std::string removed_tab = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(changed_tab);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid changed_uuid = base::Uuid::ParseLowercase(changed_tab);
  const base::Uuid removed_uuid = base::Uuid::ParseLowercase(removed_tab);
  const std::optional<base::Uuid> changed_saved = bridge->AddRow(
      space_uuid, "Test space", GURL("https://identity-change.example/"),
      u"Identity change", std::nullopt, changed_uuid);
  const std::optional<base::Uuid> removed_saved = bridge->AddRow(
      space_uuid, "Test space", GURL("https://identity-removal.example/"),
      u"Identity removal", std::nullopt, removed_uuid);
  ASSERT_TRUE(changed_saved && removed_saved);
  for (const auto &[saved, tab] : {std::pair{*changed_saved, changed_tab},
                                   std::pair{*removed_saved, removed_tab}}) {
    base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
    service_->SetFavorite(SavedTarget(space_id, saved.AsLowercaseString()), tab,
                          /*favorite=*/true, favorited.GetCallback());
    ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  }

  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  const bookmarks::BookmarkNode *changed_row = model->GetNodeByUuid(
      *changed_saved,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  const bookmarks::BookmarkNode *removed_row = model->GetNodeByUuid(
      *removed_saved,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(changed_row, nullptr);
  ASSERT_NE(removed_row, nullptr);
  const base::Uuid replacement = base::Uuid::GenerateRandomV4();

  model->SetNodeMetaInfo(changed_row, "tangent.tab_uuid",
                         replacement.AsLowercaseString());
  model->DeleteNodeMetaInfo(removed_row, "tangent.tab_uuid");
  base::RunLoop().RunUntilIdle();

  EXPECT_EQ(TangentTabId::FindInModel(favorites_host->tab_strip_model(),
                                      changed_uuid),
            nullptr);
  EXPECT_EQ(TangentTabId::FindInModel(favorites_host->tab_strip_model(),
                                      removed_uuid),
            nullptr);
  EXPECT_NE(TangentTabId::FindInModel(host->tab_strip_model(), changed_uuid),
            nullptr);
  size_t removed_live_space_matches = 0;
  for (const auto &[candidate_space, candidate_host] :
       service_->LiveSpaceHosts()) {
    removed_live_space_matches +=
        TangentTabId::FindInModel(candidate_host->tab_strip_model(),
                                  removed_uuid)
            ? 1
            : 0;
  }
  EXPECT_EQ(removed_live_space_matches, 1u);
  const std::optional<TangentSavedTabBridge::Row> changed_projection =
      bridge->RowForSavedId(space_uuid, *changed_saved);
  const std::optional<TangentSavedTabBridge::Row> removed_projection =
      bridge->RowForSavedId(space_uuid, *removed_saved);
  ASSERT_TRUE(changed_projection);
  ASSERT_TRUE(removed_projection);
  EXPECT_EQ(changed_projection->tab_id, replacement);
  EXPECT_TRUE(removed_projection->tab_id.is_valid());
  EXPECT_NE(removed_projection->tab_id, removed_uuid);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExternalFavoriteDeletionDemotesLiveInstance) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab_id = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab_id);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  const std::optional<base::Uuid> saved_id = bridge->AddRow(
      space_uuid, "Test space", GURL("https://external-delete.example/"),
      u"External delete", std::nullopt, tab_uuid);
  ASSERT_TRUE(saved_id);

  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id->AsLowercaseString()),
                        tab_id,
                        /*favorite=*/true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  ASSERT_NE(
      TangentTabId::FindInModel(favorites_host->tab_strip_model(), tab_uuid),
      nullptr);

  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  ASSERT_NE(model, nullptr);
  const bookmarks::BookmarkNode *row = model->GetNodeByUuid(
      *saved_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(row, nullptr);
  model->Remove(row, bookmarks::metrics::BookmarkEditSource::kOther, FROM_HERE);

  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(
      TangentTabId::FindInModel(favorites_host->tab_strip_model(), tab_uuid),
      nullptr);
  EXPECT_NE(TangentTabId::FindInModel(host->tab_strip_model(), tab_uuid),
            nullptr);
  EXPECT_FALSE(bridge->RowForSavedId(space_uuid, *saved_id).has_value());
  ASSERT_TRUE(Record()->displayed);
  const DisplayedTab *displayed =
      std::get_if<DisplayedTab>(&*Record()->displayed);
  ASSERT_NE(displayed, nullptr);
  EXPECT_FALSE(displayed->is_favorite);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ExternalFavoritesFolderDeletionDemotesWholeLiveSubtreeAtomically) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string first_tab = AddTab(host, /*foreground=*/true);
  const std::string second_tab = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(first_tab);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid first_uuid = base::Uuid::ParseLowercase(first_tab);
  const base::Uuid second_uuid = base::Uuid::ParseLowercase(second_tab);
  const std::optional<base::Uuid> first_saved = bridge->AddRow(
      space_uuid, "Test space", GURL("https://subtree-first.example/"),
      u"Subtree first", std::nullopt, first_uuid);
  const std::optional<base::Uuid> second_saved = bridge->AddRow(
      space_uuid, "Test space", GURL("https://subtree-second.example/"),
      u"Subtree second", std::nullopt, second_uuid);
  ASSERT_TRUE(first_saved && second_saved);
  for (const auto &[saved, tab] : {std::pair{*first_saved, first_tab},
                                   std::pair{*second_saved, second_tab}}) {
    base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
    service_->SetFavorite(SavedTarget(space_id, saved.AsLowercaseString()), tab,
                          /*favorite=*/true, favorited.GetCallback());
    ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  }

  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  ASSERT_EQ(favorites_host->tab_strip_model()->count(), 2);
  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  ASSERT_NE(model, nullptr);
  const bookmarks::BookmarkNode *favorites_folder =
      model
          ->GetNodeByUuid(bridge->FavoriteRows().front().saved_id,
                          bookmarks::BookmarkModel::NodeTypeForUuidLookup::
                              kLocalOrSyncableNodes)
          ->parent();
  ASSERT_NE(favorites_folder, nullptr);
  ASSERT_TRUE(favorites_folder->is_folder());
  const bookmarks::BookmarkNode *deep = model->AddFolder(
      favorites_folder, favorites_folder->children().size(), u"deep");
  ASSERT_NE(deep, nullptr);
  for (int depth = 0; depth < 70; ++depth) {
    deep = model->AddFolder(deep, deep->children().size(), u"deeper");
    ASSERT_NE(deep, nullptr);
  }

  model->Remove(favorites_folder,
                bookmarks::metrics::BookmarkEditSource::kOther, FROM_HERE);
  base::RunLoop().RunUntilIdle();

  EXPECT_EQ(favorites_host->tab_strip_model()->count(), 0);
  size_t first_live_matches = 0;
  size_t second_live_matches = 0;
  for (const auto &[candidate_space, candidate_host] :
       service_->LiveSpaceHosts()) {
    first_live_matches +=
        TangentTabId::FindInModel(candidate_host->tab_strip_model(), first_uuid)
            ? 1
            : 0;
    second_live_matches += TangentTabId::FindInModel(
                               candidate_host->tab_strip_model(), second_uuid)
                               ? 1
                               : 0;
  }
  EXPECT_EQ(first_live_matches, 1u);
  EXPECT_EQ(second_live_matches, 1u);
  EXPECT_TRUE(bridge->FavoriteRows().empty());
  ASSERT_TRUE(Record()->active_displayed_tab());
  EXPECT_FALSE(Record()->active_displayed_tab()->is_favorite);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ExternalTangentRootDeletionDemotesLiveFavoritesBeforeProjection) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab_id = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab_id);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  const std::optional<base::Uuid> saved_id = bridge->AddRow(
      space_uuid, "Test space", GURL("https://root-delete.example/"),
      u"Root delete", std::nullopt, tab_uuid);
  ASSERT_TRUE(saved_id);
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id->AsLowercaseString()),
                        tab_id,
                        /*favorite=*/true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);

  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  const bookmarks::BookmarkNode *row = model->GetNodeByUuid(
      *saved_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(row, nullptr);
  const bookmarks::BookmarkNode *root = row->parent()->parent();
  ASSERT_NE(root, nullptr);
  std::string tagged;
  ASSERT_TRUE(root->GetMetaInfo("tangent.root", &tagged));
  ASSERT_EQ(tagged, "1");

  model->Remove(root, bookmarks::metrics::BookmarkEditSource::kOther,
                FROM_HERE);
  base::RunLoop().RunUntilIdle();

  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  EXPECT_EQ(
      TangentTabId::FindInModel(favorites_host->tab_strip_model(), tab_uuid),
      nullptr);
  EXPECT_NE(TangentTabId::FindInModel(host->tab_strip_model(), tab_uuid),
            nullptr);
  EXPECT_TRUE(bridge->FavoriteRows().empty());
  ASSERT_TRUE(Record()->active_displayed_tab());
  EXPECT_FALSE(Record()->active_displayed_tab()->is_favorite);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       InvariantRejectsRowlessFavoritesHostTab) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab_id = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab_id);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  const std::optional<base::Uuid> saved_id = bridge->AddRow(
      space_uuid, "Test space", GURL("https://rowless-invariant.example/"),
      u"Rowless invariant", std::nullopt, tab_uuid);
  ASSERT_TRUE(saved_id);
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id->AsLowercaseString()),
                        tab_id,
                        /*favorite=*/true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);

  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  const bookmarks::BookmarkNode *row = model->GetNodeByUuid(
      *saved_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(row, nullptr);
  const bookmarks::BookmarkNode *parent = row->parent();
  const size_t index = *parent->GetIndexOf(row);
  const std::u16string title = row->GetTitle();
  const GURL url = row->url();
  bookmarks::BookmarkNode::MetaInfoMap meta_info;
  if (const auto *stored = row->GetMetaInfoMap()) {
    meta_info = *stored;
  }

  // Bypass the external-writer reconciler deliberately to exercise the
  // system checker against the otherwise forbidden state.
  ASSERT_TRUE(bridge->BeginFavoriteTransactionProjectionSuppression());
  model->Remove(row, bookmarks::metrics::BookmarkEditSource::kOther, FROM_HERE);
  const TangentInvariantResult rowless = TangentInvariants::Check();
  EXPECT_FALSE(rowless.ok());

  ASSERT_NE(model->AddURL(parent, index, title, url, &meta_info, std::nullopt,
                          *saved_id, /*added_by_user=*/false),
            nullptr);
  bridge->EndFavoriteTransactionProjectionSuppression();
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExternalBookmarkSpaceMoveRehomesUnclaimedLiveInstance) {
  const std::string source_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string target_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *source_host = AddBoundSpace(source_space_id);
  Browser *target_host = AddBoundSpace(target_space_id);
  ASSERT_NE(source_host, nullptr);
  ASSERT_NE(target_host, nullptr);
  const std::string tab_id = AddTab(source_host, /*foreground=*/true);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid source_space_uuid =
      base::Uuid::ParseLowercase(source_space_id);
  const base::Uuid target_space_uuid =
      base::Uuid::ParseLowercase(target_space_id);
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  const std::optional<base::Uuid> saved_id = bridge->AddRow(
      source_space_uuid, "Source", GURL("https://space-move.example/"),
      u"Moved row", std::nullopt, tab_uuid);
  ASSERT_TRUE(saved_id);
  // Mint the target's durable space folder without materializing its seed.
  ASSERT_TRUE(bridge->AddRow(
      target_space_uuid, "Target", GURL("https://target-seed.example/"),
      u"Target seed", std::nullopt, base::Uuid::GenerateRandomV4()));

  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  ASSERT_NE(model, nullptr);
  const bookmarks::BookmarkNode *root = nullptr;
  for (const auto &child : model->other_node()->children()) {
    std::string tagged;
    if (child->GetMetaInfo("tangent.root", &tagged) && tagged == "1") {
      root = child.get();
      break;
    }
  }
  ASSERT_NE(root, nullptr);
  const bookmarks::BookmarkNode *target_folder = nullptr;
  for (const auto &child : root->children()) {
    std::string tagged_space;
    if (child->GetMetaInfo("tangent.space_uuid", &tagged_space) &&
        tagged_space == target_space_id) {
      target_folder = child.get();
      break;
    }
  }
  ASSERT_NE(target_folder, nullptr);
  const bookmarks::BookmarkNode *row = model->GetNodeByUuid(
      *saved_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(row, nullptr);

  model->Move(row, target_folder, target_folder->children().size());
  base::RunLoop().RunUntilIdle();

  EXPECT_EQ(TangentTabId::FindInModel(source_host->tab_strip_model(), tab_uuid),
            nullptr);
  EXPECT_NE(TangentTabId::FindInModel(target_host->tab_strip_model(), tab_uuid),
            nullptr);
  const std::optional<TangentSavedTabBridge::Row> committed =
      bridge->RowForSavedId(target_space_uuid, *saved_id);
  ASSERT_TRUE(committed);
  EXPECT_FALSE(committed->is_favorite);

  SelectSpace(target_space_id);
  view_->HandleSavedTabActivatedForTesting(
      SavedTarget(target_space_id, saved_id->AsLowercaseString()));
  base::RunLoop().RunUntilIdle();
  ASSERT_TRUE(Record()->displayed);
  const DisplayedTab *displayed =
      std::get_if<DisplayedTab>(&*Record()->displayed);
  ASSERT_NE(displayed, nullptr);
  EXPECT_EQ(displayed->tab_id, TabId(tab_id));
  EXPECT_FALSE(displayed->is_favorite);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    SpaceHostMoveFailureRestoresExactModelsThroughGenericRollback) {
  const std::string source_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string target_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *source = AddBoundSpace(source_space_id);
  Browser *target = AddBoundSpace(target_space_id);
  ASSERT_NE(source, nullptr);
  ASSERT_NE(target, nullptr);
  SelectSpace(source_space_id);
  AddTab(source, /*foreground=*/false);
  const std::string moved_tab = AddTab(source, /*foreground=*/true);
  AddTab(source, /*foreground=*/false);
  AddTab(target, /*foreground=*/true);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid source_space_uuid =
      base::Uuid::ParseLowercase(source_space_id);
  const base::Uuid target_space_uuid =
      base::Uuid::ParseLowercase(target_space_id);
  const base::Uuid moved_uuid = base::Uuid::ParseLowercase(moved_tab);
  const std::optional<base::Uuid> saved_id = bridge->AddRow(
      source_space_uuid, "Source", GURL("https://space-rollback.example/"),
      u"Space rollback", std::nullopt, moved_uuid);
  ASSERT_TRUE(saved_id);

  TabStripModel *source_model = source->tab_strip_model();
  TabStripModel *target_model = target->tab_strip_model();
  const int moved_index = source_model->GetIndexOfWebContents(
      TangentTabId::FindInModel(source_model, moved_uuid));
  ASSERT_NE(moved_index, TabStripModel::kNoTab);
  ASSERT_EQ(source_model->count(), 3);
  const std::vector<raw_ptr<content::WebContents>> source_order = {
      source_model->GetWebContentsAt(0), source_model->GetWebContentsAt(1),
      source_model->GetWebContentsAt(2)};
  const std::vector<raw_ptr<content::WebContents>> target_order = {
      target_model->GetWebContentsAt(0)};
  ui::ListSelectionModel source_selection;
  source_selection.AddIndexToSelection(static_cast<size_t>(moved_index));
  source_selection.AddIndexToSelection(2u);
  source_selection.set_active(static_cast<size_t>(moved_index));
  source_selection.set_anchor(2u);
  source_model->SetSelectionFromModel(source_selection);
  const ui::ListSelectionModel target_selection =
      target_model->selection_model().GetListSelectionModel();

  service_->FailNextHostTabMoveAfterInsertForTesting();
  const std::optional<workspace::ExternalSavedRowMoveOutcome> result =
      service_->TryMoveTabBetweenSpacesSynchronously(source_space_id,
                                                     target_space_id, moved_tab,
                                                     /*target_index=*/0u);
  ASSERT_TRUE(result);
  EXPECT_EQ(*result, workspace::ExternalSavedRowMoveOutcome::kLiveMoveFailed);

  EXPECT_EQ(source_model->selection_model().GetListSelectionModel(),
            source_selection);
  EXPECT_EQ(target_model->selection_model().GetListSelectionModel(),
            target_selection);
  ASSERT_EQ(source_model->count(), 3);
  for (int index = 0; index < source_model->count(); ++index) {
    EXPECT_EQ(source_model->GetWebContentsAt(index), source_order[index].get());
  }
  ASSERT_EQ(target_model->count(), 1);
  EXPECT_EQ(target_model->GetWebContentsAt(0), target_order[0].get());
  EXPECT_NE(TangentTabId::FindInModel(source_model, moved_uuid), nullptr);
  EXPECT_EQ(TangentTabId::FindInModel(target_model, moved_uuid), nullptr);
  EXPECT_TRUE(bridge->RowForSavedId(source_space_uuid, *saved_id));
  EXPECT_FALSE(bridge->RowForSavedId(target_space_uuid, *saved_id));
  ExpectSystemInvariants();
}

}  // namespace tangent::presentation_test
