// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

#include "base/strings/sys_string_conversions.h"
#include "base/test/scoped_feature_list.h"
#include "components/javascript_dialogs/app_modal_dialog_queue.h"
#include "components/tabs/public/split_tab_data.h"
#include "content/public/browser/render_process_host.h"
#include "content/public/browser/web_contents_observer.h"
#include "content/public/test/no_renderer_crashes_assertion.h"
#include "tangent/browser/test/chrome_control_test.h"

namespace tangent::presentation_test {

class SplitChangeRecorder : public TabStripModelObserver {
public:
  explicit SplitChangeRecorder(
      TabStripModel *model,
      base::RepeatingClosure on_split_change = base::RepeatingClosure())
      : model_(model), on_split_change_(std::move(on_split_change)) {
    model_->AddObserver(this);
  }

  ~SplitChangeRecorder() override { model_->RemoveObserver(this); }

  void OnSplitTabChanged(const SplitTabChange &change) override {
    changes_.push_back(change.type);
    if (on_split_change_) {
      on_split_change_.Run();
    }
  }

  void OnTabStripModelChanged(
      TabStripModel * /*tab_strip_model*/,
      const TabStripModelChange & /*change*/,
      const TabStripSelectionChange & /*selection*/) override {
    ++model_change_count_;
  }

  const std::vector<SplitTabChange::Type> &changes() const { return changes_; }
  size_t model_change_count() const { return model_change_count_; }

private:
  raw_ptr<TabStripModel> model_;
  base::RepeatingClosure on_split_change_;
  std::vector<SplitTabChange::Type> changes_;
  size_t model_change_count_ = 0;
};

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SplitEdgeDropsKeepFourLivePanes) {
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const auto a = AddTab(host, true);
  const auto b = AddTab(host, false);
  const auto c = AddTab(host, false);
  const auto d = AddTab(host, false);
  const auto e = AddTab(host, false);
  SelectSpace(space);
  SelectTab(a);
  view_->HandleSplitCreateForTesting(TabTarget(b));
  base::RunLoop().RunUntilIdle();
  ASSERT_TRUE(ExpectSplit(space, a, b, a, host));

  auto drop = [&](const auto& target, const auto& incoming, const char* side) {
    base::DictValue event;
    event.Set("type", "split_replace_pane");
    event.Set("target", TabTargetJson(target));
    event.Set("replacement", TabTargetJson(incoming));
    if (side) {
      event.Set("side", side);
    }
    view_->OnGpuiEvent(EventJson(std::move(event)));
    base::RunLoop().RunUntilIdle();
  };
  auto check = [&](const std::vector<std::string>& ids, int active) {
    ASSERT_TRUE(Record() && Record()->displayed);
    const auto* split = std::get_if<DisplayedSplit>(&*Record()->displayed);
    ASSERT_TRUE(split);
    ASSERT_EQ(split->panes.size(), ids.size());
    EXPECT_EQ(split->active_pane, active);
    auto* native = view_->transplant_controller();
    ASSERT_EQ(native->pane_count(), ids.size());
    for (size_t i = 0; i < ids.size(); ++i) {
      EXPECT_EQ(split->panes[i].tab_id, TabId(ids[i]));
      EXPECT_EQ(service_->state().DisplayingViewport(ProfileKey(profile_key_), TabId(ids[i])), Record());
      EXPECT_TRUE(native->pane_is_attached(i));
      EXPECT_EQ(native->pane_contents(i), TangentTabId::FindInModel(
          host->tab_strip_model(), base::Uuid::ParseLowercase(ids[i])));
    }
    ExpectAttachmentAgreement(host);
    ExpectSystemInvariants();
  };
  auto* model = host->tab_strip_model();
  const auto id = model->GetSplitForTab(model->active_index());
  ASSERT_TRUE(id);
  auto collection = model->GetSplitData(*id)->GetCollectionHandle();
  SplitChangeRecorder changes(model);
  view_->transplant_controller()->FailNextAttachmentReadBackForTesting();
  drop(b, c, "left");
  EXPECT_TRUE(changes.changes().empty());
  check({a, b}, 0);
  drop(b, c, "left");
  check({a, c, b}, 1);
  drop(b, d, "right");
  check({a, c, b, d}, 3);
  EXPECT_FALSE(TangentBrowserView::OpenLinkInSplitFrom(
      model->GetActiveWebContents(), GURL("https://example.test/")));
  ASSERT_EQ(changes.changes().size(), 2u);
  for (const auto change : changes.changes()) {
    EXPECT_EQ(change, SplitTabChange::Type::kContentsChanged);
  }
  ASSERT_TRUE(model->ContainsSplit(*id));
  EXPECT_EQ(model->GetSplitData(*id)->GetCollectionHandle(), collection);
  drop(a, e, "left");
  EXPECT_EQ(changes.changes().size(), 2u);
  check({a, c, b, d}, 3);
  drop(d, e, nullptr);
  check({a, c, b, e}, 3);
  EXPECT_FALSE(service_->state().DisplayingViewport(ProfileKey(profile_key_), TabId(d)));
  SelectTab(d);
  ExpectSingle(space, d, host);
  SelectTab(c);
  check({a, c, b, e}, 1);
  drop(a, d, nullptr);
  check({d, c, b, e}, 0);
  SelectTab(c);
  check({d, c, b, e}, 1);
  ASSERT_TRUE(service_->CloseTab(TabTarget(e)));
  base::RunLoop().RunUntilIdle();
  check({d, c, b}, 1);
  ASSERT_TRUE(service_->CloseTab(TabTarget(c)));
  base::RunLoop().RunUntilIdle();
  check({d, b}, 0);
  SelectTab(b);
  base::DictValue separate;
  separate.Set("type", "split_close");
  separate.Set("target", TabTargetJson(b));
  view_->OnGpuiEvent(EventJson(std::move(separate)));
  base::RunLoop().RunUntilIdle();
  ExpectSingle(space, b, host);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       PaneDropChecksItsPartnerAndMovesOneTab) {
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const auto a = AddTab(host, true);
  const auto b = AddTab(host, false);
  const auto c = AddTab(host, false);
  SelectSpace(space);
  SelectTab(a);
  view_->HandleSplitCreateForTesting(TabTarget(b));
  base::RunLoop().RunUntilIdle();
  ASSERT_TRUE(ExpectSplit(space, a, b, a, host));

  auto drop = [&](const std::string &peer, bool swap) {
    base::DictValue event;
    event.Set("type", "split_pane_dropped");
    event.Set("target", TabTargetJson(b));
    event.Set("partner_id", peer);
    event.Set("swap", swap);
    event.Set("before_tab_id", base::Value());
    view_->OnGpuiEvent(EventJson(std::move(event)));
    base::RunLoop().RunUntilIdle();
  };
  drop(c, false);  // A stale partner cannot break a new pair.
  ASSERT_TRUE(ExpectSplit(space, a, b, a, host));
  drop(a, true);
  const auto *swapped = ExpectSplit(space, b, a, a, host);
  ASSERT_TRUE(swapped);
  EXPECT_EQ(swapped->panes[0].tab_id, TabId(b));

  // Background edits must leave the displayed tab alone.
  SelectTab(c);
  drop(a, true);
  ExpectSingle(space, c, host);
  auto *model = host->tab_strip_model();
  const auto index = [&](const std::string &id) {
    return model->GetIndexOfWebContents(TangentTabId::FindInModel(
        model, base::Uuid::ParseLowercase(id)));
  };
  ASSERT_TRUE(model->ContainsIndex(index(a)));
  ASSERT_LT(index(a), index(b));
  ASSERT_TRUE(model->GetSplitForTab(index(b)));
  drop(a, false);
  ExpectSingle(space, c, host);
  ASSERT_LT(index(a), index(c));
  ASSERT_LT(index(c), index(b));
  EXPECT_FALSE(model->GetSplitForTab(index(a)));
  EXPECT_FALSE(model->GetSplitForTab(index(b)));

  SelectTab(a);
  view_->HandleSplitCreateForTesting(TabTarget(b));
  base::RunLoop().RunUntilIdle();
  ASSERT_TRUE(ExpectSplit(space, a, b, a, host));
  drop(a, false);
  ExpectSingle(space, a, host);
  ASSERT_LT(index(c), index(b));
  EXPECT_FALSE(model->GetSplitForTab(index(b)));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ProductionCoordinatorKeepsStateClaimsAndAttachmentInAgreement) {
  const std::string first_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string empty_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *first_host = AddBoundSpace(first_space);
  Browser *empty_host = AddBoundSpace(empty_space);
  ASSERT_NE(first_host, nullptr);
  ASSERT_NE(empty_host, nullptr);

  const std::string first_tab = AddTab(first_host, /*foreground=*/true);
  const std::string second_tab = AddTab(first_host, /*foreground=*/false);

  // Space commit plus an explicit coordinator tab selection: Single.
  SelectSpace(first_space);
  SelectTab(first_tab);
  ExpectSingle(first_space, first_tab, first_host);

  // Create the host-model split through the production UI command. The
  // hidden-host observer schedules the real coordinator refresh, which must
  // claim and attach both panes.
  view_->HandleSplitCreateForTesting(TabTarget(second_tab));
  base::RunLoop().RunUntilIdle();
  ASSERT_NE(
      ExpectSplit(first_space, first_tab, second_tab, first_tab, first_host),
      nullptr);
  content::WebContents *first_contents = TangentTabId::FindInModel(
      first_host->tab_strip_model(), base::Uuid::ParseLowercase(first_tab));
  content::WebContents *second_contents = TangentTabId::FindInModel(
      first_host->tab_strip_model(), base::Uuid::ParseLowercase(second_tab));
  ASSERT_NE(first_contents, nullptr);
  ASSERT_NE(second_contents, nullptr);
  EXPECT_EQ(DisplayContextRegistry::GetInstance()
                ->ForContents(first_contents)
                .viewport_browser,
            browser());
  EXPECT_EQ(DisplayContextRegistry::GetInstance()
                ->ForContents(second_contents)
                .viewport_browser,
            browser());

  // Leave logical Split untouched but collapse the native effect to its active
  // Single. The missing second pane must make complete AttachmentAgrees fail
  // closed; refreshing restores the full Split.
  content::WebContents *active =
      service_->DisplayedContents(view_->viewport_id());
  ASSERT_NE(active, nullptr);
  ASSERT_TRUE(
      view_->transplant_controller()->ReplaceAttached(active, first_host));
  ASSERT_EQ(view_->transplant_controller()->pane_count(), 1u);
  DisplayContext disagreed = DisplayContextRegistry::GetInstance()->ForViewport(
      BrowserForInterface(browser()));
  EXPECT_EQ(disagreed.owner_browser, nullptr);
  EXPECT_FALSE(DisplayContextRegistry::GetInstance()->IsCommitted(disagreed));
  Refresh();
  ASSERT_NE(
      ExpectSplit(first_space, first_tab, second_tab, first_tab, first_host),
      nullptr);

  // Selecting the other pane keeps the whole split and changes only its
  // active pane in logical and native presentation.
  SelectTab(second_tab);
  ASSERT_NE(
      ExpectSplit(first_space, first_tab, second_tab, second_tab, first_host),
      nullptr);

  // Dissolve through the production command/observer path: Single and only
  // the selected pane remains claimed.
  view_->HandleSplitCloseForTesting(TabTarget(second_tab));
  base::RunLoop().RunUntilIdle();
  ExpectSingle(first_space, second_tab, first_host);
  EXPECT_EQ(service_->state().DisplayingViewport(ProfileKey(profile_key_),
                                                 TabId(first_tab)),
            nullptr);

  // Cross-space selection to an empty permanent host proves Landing agrees
  // only with zero native panes and releases every old-space claim.
  SelectSpace(empty_space);
  ExpectLanding(empty_space, empty_host);
  EXPECT_EQ(service_->state().DisplayingViewport(ProfileKey(profile_key_),
                                                 TabId(first_tab)),
            nullptr);
  EXPECT_EQ(service_->state().DisplayingViewport(ProfileKey(profile_key_),
                                                 TabId(second_tab)),
            nullptr);

  // Returning uses per-(viewport, space) memory and restores the prior
  // Single through the same production transaction.
  SelectSpace(first_space);
  ExpectSingle(first_space, second_tab, first_host);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    FavoriteContextCommandsResolveOwningHostFromNonDisplayingViewport) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  const GURL favorite_url("https://favorite-context.example/");
  const std::string favorite_tab =
      AddTab(space_host, /*foreground=*/true, favorite_url);
  const std::string other_tab = AddTab(space_host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(favorite_tab);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid favorite_uuid = base::Uuid::ParseLowercase(favorite_tab);
  const base::Uuid saved_id =
      bridge
          ->AddRow(space_uuid, "Test space", favorite_url,
                   u"Favorite context target", std::nullopt, favorite_uuid)
          .value();
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id.AsLowercaseString()),
                        favorite_tab,
                        /*favorite=*/true, favorited.GetCallback());
  (void)favorited.Get();

  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());

  // Transfer the favorite's display claim to a second viewport, then leave
  // this first viewport showing the ordinary space-host tab. The context
  // commands below are deliberately raised from the NON-displaying viewport.
  TangentBrowserView *displaying_view = AddViewport();
  base::test::TestFuture<SelectionOutcome> second_space_selected;
  service_->SelectSpace(displaying_view->viewport_id(), space_id,
                        second_space_selected.GetCallback());
  (void)second_space_selected.Get();
  base::test::TestFuture<TabSelectionOutcome> favorite_selected;
  service_->SelectTab(displaying_view->viewport_id(), TabTarget(favorite_tab),
                      favorite_selected.GetCallback());
  (void)favorite_selected.Get();
  SelectTab(other_tab);
  EXPECT_EQ(service_->DisplayingViewportId(profile_key_, favorite_tab),
            displaying_view->viewport_id());

  base::DictValue renamed;
  renamed.Set("type", "tab_renamed");
  renamed.Set("target", TabTargetJson(favorite_tab));
  renamed.Set("name", "Renamed favorite");
  view_->OnGpuiEvent(EventJson(std::move(renamed)));
  EXPECT_EQ(view_->CustomTabTitleForTesting(TabTarget(favorite_tab)),
            u"Renamed favorite");

  {
    ui::ScopedClipboardWriter writer(ui::ClipboardBuffer::kCopyPaste);
    writer.WriteText(u"context-copy-sentinel");
  }
  view_->CopyTabContextLinkForTesting(TabTarget(favorite_tab));
  const std::u16string copied = ui::clipboard_test_util::ReadText(
      ui::Clipboard::GetForCurrentThread(), ui::ClipboardBuffer::kCopyPaste,
      /*data_dst=*/nullptr);

  view_->CloseTabContextTargetForTesting(TabTarget(favorite_tab));
  base::RunLoop().RunUntilIdle();

  EXPECT_EQ(copied, u"https://favorite-context.example/");
  EXPECT_EQ(TangentTabId::FindInModel(favorites_host->tab_strip_model(),
                                      favorite_uuid),
            nullptr);
  const std::optional<TangentSavedTabBridge::Row> row_after_close =
      bridge->RowForSavedId(space_uuid, saved_id);
  EXPECT_TRUE(row_after_close && row_after_close->is_favorite);
}

// The macOS app menus (History › Recently Closed) act for the profile whose
// space the main window shows. They never follow the viewport shell's own
// profile.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       AppMenusFollowTheDisplayedSpacesProfile) {
  const std::string primary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(primary_space_id), nullptr);
  Profile *secondary_profile = CreateProfile(u"App Menu Profile");
  ASSERT_NE(secondary_profile, nullptr);
  const std::string secondary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpaceForProfile(secondary_space_id, secondary_profile),
            nullptr);

  SelectSpace(primary_space_id);
  EXPECT_EQ(AppMenuProfileForWindow(browser()), browser()->GetProfile());
  SelectSpace(secondary_space_id);
  EXPECT_EQ(AppMenuProfileForWindow(browser()), secondary_profile);
}

// Cmd+W on a Tangent viewport is Close Tab although the viewport's own strip
// holds no tabs. AppController -windowHasBrowserTabs: asks this first, by
// native window; no window resolves to no viewport.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       CloseTabAcceleratorFollowsTheViewportWindow) {
  EXPECT_TRUE(
      ShouldUseCloseTabAccelerator(browser()->GetWindow()->GetNativeWindow()));
  EXPECT_FALSE(ShouldUseCloseTabAccelerator(gfx::NativeWindow()));
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DeferredTabRenameNeverFollowsTheViewportAcrossProfiles) {
  const std::string primary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *primary_host = AddBoundSpace(primary_space_id);
  ASSERT_NE(primary_host, nullptr);
  Profile *secondary_profile = CreateProfile(u"Deferred Tab Collision");
  ASSERT_NE(secondary_profile, nullptr);
  const std::string secondary_profile_key =
      secondary_profile->GetBaseName().AsUTF8Unsafe();
  const std::string secondary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *secondary_host =
      AddBoundSpaceForProfile(secondary_space_id, secondary_profile);
  ASSERT_NE(secondary_host, nullptr);

  // Equal UUIDs are valid across profiles. Put one in each live authority so
  // an ambient-profile lookup would mutate the wrong object after the switch.
  const base::Uuid shared_tab_id = base::Uuid::GenerateRandomV4();
  AddTabWithId(primary_host, shared_tab_id);
  AddTabWithId(secondary_host, shared_tab_id);
  const std::string tab_id = shared_tab_id.AsLowercaseString();
  const workspace::TabTarget primary_tab{workspace::ProfileKey(profile_key_),
                                         workspace::TabId(tab_id)};
  const workspace::TabTarget secondary_tab{
      workspace::ProfileKey(secondary_profile_key), workspace::TabId(tab_id)};

  // The commit names A's tab exactly. Moving the viewport to B must not
  // reconstruct it from B's equal UUID.
  SelectSpace(primary_space_id);
  SelectSpace(secondary_space_id);
  base::DictValue tab_renamed;
  tab_renamed.Set("type", "tab_renamed");
  tab_renamed.Set("target", TabTargetJson(tab_id));
  tab_renamed.Set("name", "Primary retained title");
  view_->OnGpuiEvent(EventJson(std::move(tab_renamed)));
  EXPECT_EQ(view_->CustomTabTitleForTesting(primary_tab),
            u"Primary retained title");
  EXPECT_TRUE(view_->CustomTabTitleForTesting(secondary_tab).empty());
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SavedFolderToggleReachesBothWindows) {
  const auto space = base::Uuid::GenerateRandomV4();
  const auto id = space.AsLowercaseString();
  ASSERT_NE(AddBoundSpace(id), nullptr);
  SelectSpace(id);
  auto *other = AddViewport();
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(other->viewport_id(), id, selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  auto *bridge = TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  const auto folder = bridge->CreateFolder(space, "Test", u"Disclosure target");
  ASSERT_TRUE(folder);
  ASSERT_TRUE(bridge->CreateFolder(space, "Test", u"Disclosure neighbour"));
  base::RunLoop().RunUntilIdle();

  std::map<uintptr_t, bool> seen;
  SetSavedTabsPushCallbackForTesting(base::BindRepeating(
      [](std::map<uintptr_t, bool> *seen, uintptr_t handle,
         const std::vector<GpuiSavedTabInfo> &rows) {
        for (const auto &row : rows) {
          if (row.title == "Disclosure target")
            (*seen)[handle] = row.folder_open;
          if (row.title == "Disclosure neighbour")
            EXPECT_FALSE(row.folder_open);
        }
      }, &seen));
  for (bool open : {true, false}) {
    seen.clear();
    base::DictValue event;
    event.Set("type", "saved_folder_toggled");
    event.Set("target", SavedTargetJson(id, folder->AsLowercaseString()));
    view_->OnGpuiEvent(EventJson(std::move(event)));
    base::RunLoop().RunUntilIdle();
    for (auto *window : {view_.get(), other}) {
      EXPECT_TRUE(seen.contains(window->gpui_handle()));
      EXPECT_EQ(seen[window->gpui_handle()], open);
    }
  }
  SetSavedTabsPushCallbackForTesting({});
}

// An open saved tab three folders deep stays on screen as its folders and the
// whole section are closed with real presses, and it still takes them. With
// TANGENT_OPEN_IN_CLOSED_PICTURES each state is written there as PNG.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       OpenSavedTabShowsInClosedFolders) {
  const auto space = base::Uuid::GenerateRandomV4();
  const std::string space_id = space.AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string deep = AddTab(
      host, true, GURL("data:text/html,<title>Moodboard</title>Moodboard"));
  const std::string today = AddTab(
      host, true, GURL("data:text/html,<title>Weather</title>Weather"));
  SelectSpace(space_id);
  SelectTab(today);
  auto *bridge = TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_TRUE(base::test::RunUntil([&] { return bridge->ready(); }));
  const auto outer = bridge->CreateFolder(space, "Test", u"Research");
  ASSERT_TRUE(outer);
  const auto middle = bridge->CreateNestedFolder(space, *outer, u"Client work");
  ASSERT_TRUE(middle);
  const auto inner = bridge->CreateNestedFolder(space, *middle, u"Harbour");
  ASSERT_TRUE(inner);
  const auto row = [&](const std::u16string &title,
                       std::optional<base::Uuid> folder, const std::string &tab) {
    const auto saved = bridge->AddRow(
        space, "Test", GURL("https://saved.example/"), title, std::nullopt,
        tab.empty() ? base::Uuid::GenerateRandomV4()
                    : base::Uuid::ParseLowercase(tab));
    ASSERT_TRUE(saved);
    if (folder) {
      ASSERT_TRUE(bridge->MoveRow(space, *saved, folder, std::nullopt));
    }
  };
  row(u"Reading notes", *outer, "");
  row(u"Brief", *inner, "");
  row(u"Mood", *inner, deep);
  row(u"Train times", std::nullopt, "");
  auto *other = AddViewport();
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(other->viewport_id(), space_id, selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);

  NSWindow *window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  NSWindow *second = other->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  window.level = NSFloatingWindowLevel;
  [window orderFront:nil];
  [window makeKeyWindow];
  control_test::ChromeControl controls(
      view_, NSProcessInfo.processInfo
                 .environment[@"TANGENT_OPEN_IN_CLOSED_PICTURES"]);
  control_test::Frames(500);
  // The names on screen, of those this test makes, top to bottom.
  const auto shown = [](NSWindow *in) {
    std::vector<std::pair<double, std::string>> found;
    for (NSString *label in @[
           @"Research", @"Reading notes", @"Client work", @"Harbour", @"Brief",
           @"Mood", @"Train times"
         ]) {
      if (id item = control_test::Find(in, label))
        found.emplace_back(-NSMidY([item accessibilityFrame]),
                           base::SysNSStringToUTF8(label));
    }
    std::ranges::sort(found);
    std::vector<std::string> names;
    for (auto &[y, name] : found)
      names.push_back(name);
    return names;
  };
  const auto shows = [&](NSWindow *in, std::vector<std::string> names) {
    const bool found =
        base::test::RunUntil([&] { return shown(in) == names; });
    EXPECT_EQ(shown(in), names);
    return found;
  };
  const auto middle_of = [&](NSString *label) {
    const NSRect r = [control_test::Find(window, label) accessibilityFrame];
    return NSMakePoint(NSMidX(r), NSMidY(r));
  };
  const auto press = [&](NSPoint at) {
    controls.Drag(at, at, 1, [](int) {});
    control_test::Frames(500);
  };
  const std::vector<std::string> kept = {"Research", "Client work", "Harbour",
                                         "Mood", "Train times"};
  const std::vector<std::string> all = {"Research",    "Client work", "Harbour",
                                        "Brief",       "Mood",
                                        "Reading notes", "Train times"};

  // Every folder starts closed.
  ASSERT_TRUE(shows(window, kept));
  for (const auto &folder : {*outer, *middle, *inner})
    EXPECT_FALSE(bridge->IsFolderOpen(folder));
  controls.Save(@"folder-closed");

  // Pointed at, a closed folder has its card around the tab it shows, as an
  // open one does, and around nothing below it.
  const auto card_around_mood = [&](NSString *label, NSString *shot) {
    const NSRect mood = [control_test::Find(window, @"Mood") accessibilityFrame];
    const NSRect under =
        [control_test::Find(window, @"Train times") accessibilityFrame];
    const NSRect frame = window.frame;
    const auto light_at = [&](NSBitmapImageRep *rep, NSPoint at) {
      const double scale = rep.pixelsWide / NSWidth(frame);
      std::array<NSUInteger, 5> c{};
      [rep getPixel:c.data()
                atX:(at.x - NSMinX(frame)) * scale
                  y:(NSMaxY(frame) - at.y) * scale];
      return int(c[0] + c[1] + c[2]);
    };
    // In the gaps between rows, where only the card paints.
    const NSPoint within = NSMakePoint(NSMidX(mood), NSMaxY(mood) + 1);
    const NSPoint below = NSMakePoint(NSMidX(under), NSMinY(under) - 1.5);
    // Away from the rows, in the same sidebar: a test's pointer leaves no view.
    controls.Move(NSMakePoint(NSMidX(mood), NSMinY(frame) + 150), 400);
    NSBitmapImageRep *rest = controls.Save(nil);
    controls.Move(middle_of(label), 400);
    NSBitmapImageRep *over = controls.Save(shot);
    EXPECT_GE(std::abs(light_at(over, within) - light_at(rest, within)), 9)
        << base::SysNSStringToUTF8(label);
    EXPECT_LE(std::abs(light_at(over, below) - light_at(rest, below)), 6)
        << base::SysNSStringToUTF8(label);
  };
  card_around_mood(@"Research", @"folder-closed-hover");
  card_around_mood(@"Harbour", @"inner-folder-closed-hover");
  card_around_mood(@"Mood", @"tab-in-closed-hover");

  // The innermost folder's press opens it and the two around it.
  press(middle_of(@"Harbour"));
  ASSERT_TRUE(shows(window, all));
  for (const auto &folder : {*outer, *middle, *inner})
    EXPECT_TRUE(bridge->IsFolderOpen(folder));
  controls.Save(@"folder-open");

  // The outer one's closes it, and it stays closed as the tab is shown.
  press(middle_of(@"Research"));
  ASSERT_TRUE(shows(window, kept));
  EXPECT_FALSE(bridge->IsFolderOpen(*outer));
  EXPECT_TRUE(bridge->IsFolderOpen(*inner));
  press(middle_of(@"Mood"));
  EXPECT_TRUE(base::test::RunUntil([&] {
    auto *page = view_->EffectiveActiveWebContents();
    return page && page->GetTitle() == u"Moodboard";
  }));
  EXPECT_FALSE(bridge->IsFolderOpen(*outer));
  ASSERT_TRUE(shows(window, kept));
  controls.Save(@"tab-active");

  // The section's header, right above its first row. The other window keeps
  // its own section open.
  const NSRect first =
      [control_test::Find(window, @"Research") accessibilityFrame];
  const NSPoint header =
      NSMakePoint(NSMinX(first) + 60, NSMaxY(first) + NSHeight(first) / 2 + 4);
  press(header);
  ASSERT_TRUE(shows(window, {"Research", "Client work", "Harbour", "Mood"}));
  EXPECT_TRUE(shows(second, kept));
  controls.Save(@"section-closed");
  service_->SetSpaceTheme(space_id, {"#b2bef5"}, 0, /*appearance=*/1, 0,
                          base::DoNothing());
  control_test::Frames(700);
  controls.Save(@"section-closed-light");

  // Closed from its own button, the tab leaves with the folders to it.
  controls.Move(middle_of(@"Mood"));
  id unload = control_test::Await(window, @"Unload Mood");
  ASSERT_TRUE(unload);
  const NSRect r = [unload accessibilityFrame];
  press(NSMakePoint(NSMidX(r), NSMidY(r)));
  EXPECT_TRUE(shows(window, {}));
  EXPECT_TRUE(shows(second, {"Research", "Train times"}));
  press(header);
  EXPECT_TRUE(shows(window, {"Research", "Train times"}));
}

// A split's tile in a closed folder has a disclosure of its own; an ordinary
// folder there is only revealed.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SavedSplitTogglesInClosedFolder) {
  const auto space = base::Uuid::GenerateRandomV4();
  ASSERT_NE(AddBoundSpace(space.AsLowercaseString()), nullptr);
  auto *bridge = TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_TRUE(base::test::RunUntil([&] { return bridge->ready(); }));
  using Disclosure = TangentSavedTabBridge::Disclosure;
  const auto outer = bridge->CreateFolder(space, "Test", u"Outer");
  ASSERT_TRUE(outer);
  const auto nested = bridge->CreateNestedFolder(space, *outer, u"Nested");
  ASSERT_TRUE(nested);
  std::vector<TangentSavedTabBridge::SavedSplitPane> panes(2);
  for (auto &pane : panes) {
    pane.url = GURL("https://pane.example/");
    pane.title = u"Pane";
    pane.tab_id = base::Uuid::GenerateRandomV4();
  }
  const auto split = bridge->CreateSavedSplit(
      space, "Test", panes, SavedSplitLayout::kSideBySide, 0.5, std::nullopt);
  ASSERT_TRUE(split);
  ASSERT_TRUE(bridge->MoveRow(space, *split, *outer, std::nullopt));
  for (bool open : {true, false}) {
    EXPECT_TRUE(bridge->ChangeFolderDisclosure(space, *split, Disclosure::kToggle));
    EXPECT_EQ(bridge->IsFolderOpen(*split), open);
    EXPECT_FALSE(bridge->IsFolderOpen(*outer));
  }
  EXPECT_FALSE(bridge->ChangeFolderDisclosure(space, *nested, Disclosure::kToggle));
  EXPECT_TRUE(bridge->ChangeFolderDisclosure(space, *nested, Disclosure::kReveal));
  EXPECT_TRUE(bridge->IsFolderOpen(*outer) && bridge->IsFolderOpen(*nested));
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SavedTabRenameCommitsExactBookmarkRow) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(space_id), nullptr);
  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil([&] { return bridge->ready(); }));
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const std::optional<base::Uuid> untouched_id = bridge->AddRow(
      space_uuid, "Test space", GURL("https://rename-untouched.example/"),
      u"Untouched row", std::nullopt, base::Uuid::GenerateRandomV4());
  const std::optional<base::Uuid> renamed_id = bridge->AddRow(
      space_uuid, "Test space", GURL("https://rename-exact.example/"),
      u"Original row", std::nullopt, base::Uuid::GenerateRandomV4());
  ASSERT_TRUE(untouched_id);
  ASSERT_TRUE(renamed_id);

  SelectSpace(space_id);
  const workspace::SavedTarget target =
      SavedTarget(space_id, renamed_id->AsLowercaseString());
  view_->BeginSavedRenameForTesting(target);
  bool saw_renamed_projection = false;
  SetSavedTabsPushCallbackForTesting(base::BindRepeating(
      [](const std::string &expected_profile, bool *saw,
         uintptr_t, const std::vector<GpuiSavedTabInfo> &rows) {
        *saw |= std::ranges::any_of(rows, [&](const auto &row) {
          return row.profile_key == expected_profile &&
                 row.url == "https://rename-exact.example/" &&
                 row.title == "Exact renamed row";
        });
      },
      profile_key_, &saw_renamed_projection));
  base::DictValue renamed;
  renamed.Set("type", "saved_tab_renamed");
  renamed.Set("target",
              SavedTargetJson(space_id, renamed_id->AsLowercaseString()));
  renamed.Set("name", "Exact renamed row");
  view_->OnGpuiEvent(EventJson(std::move(renamed)));
  base::RunLoop().RunUntilIdle();
  SetSavedTabsPushCallbackForTesting({});

  const auto exact = bridge->RowForSavedId(space_uuid, *renamed_id);
  const auto untouched = bridge->RowForSavedId(space_uuid, *untouched_id);
  ASSERT_TRUE(exact);
  ASSERT_TRUE(untouched);
  EXPECT_EQ(exact->title, u"Exact renamed row");
  EXPECT_EQ(untouched->title, u"Untouched row");
  EXPECT_TRUE(saw_renamed_projection)
      << "the BookmarkModel rename must refresh the coalesced saved payload";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    SavedTabRenameAfterCrossProfileSwitchMutatesNeitherEqualUuid) {
  const std::string primary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(primary_space_id), nullptr);
  Profile *secondary_profile = CreateProfile(u"Saved Rename Collision");
  ASSERT_NE(secondary_profile, nullptr);
  const std::string secondary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpaceForProfile(secondary_space_id, secondary_profile),
            nullptr);

  TangentSavedTabBridge *primary_bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  TangentSavedTabBridge *secondary_bridge =
      TangentSavedTabBridge::GetForProfile(secondary_profile);
  ASSERT_NE(primary_bridge, nullptr);
  ASSERT_NE(secondary_bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return primary_bridge->ready() && secondary_bridge->ready(); }));
  const base::Uuid primary_space = base::Uuid::ParseLowercase(primary_space_id);
  const base::Uuid secondary_space =
      base::Uuid::ParseLowercase(secondary_space_id);
  const base::Uuid shared_saved_id = base::Uuid::GenerateRandomV4();
  ASSERT_NE(AddSavedRowWithId(primary_bridge, browser()->GetProfile(),
                              primary_space, shared_saved_id,
                              u"Primary original row",
                              GURL("https://primary-rename.example/")),
            nullptr);
  ASSERT_NE(AddSavedRowWithId(secondary_bridge, secondary_profile,
                              secondary_space, shared_saved_id,
                              u"Secondary original row",
                              GURL("https://secondary-rename.example/")),
            nullptr);

  SelectSpace(primary_space_id);
  const workspace::SavedTarget captured =
      SavedTarget(primary_space_id, shared_saved_id.AsLowercaseString());
  view_->BeginSavedRenameForTesting(captured);
  SelectSpace(secondary_space_id);

  base::DictValue renamed;
  renamed.Set("type", "saved_tab_renamed");
  renamed.Set("target", SavedTargetJson(primary_space_id,
                                        shared_saved_id.AsLowercaseString()));
  renamed.Set("name", "Must mutate neither row");
  view_->OnGpuiEvent(EventJson(std::move(renamed)));

  const auto primary =
      primary_bridge->RowForSavedId(primary_space, shared_saved_id);
  const auto secondary =
      secondary_bridge->RowForSavedId(secondary_space, shared_saved_id);
  ASSERT_TRUE(primary);
  ASSERT_TRUE(secondary);
  EXPECT_EQ(primary->title, u"Primary original row");
  EXPECT_EQ(secondary->title, u"Secondary original row")
      << "a rejected saved rename must not write the equal-UUID row in the "
         "displayed profile";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SavedTabRenameDeletedTargetFailsHarmlessly) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(space_id), nullptr);
  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil([&] { return bridge->ready(); }));
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const std::optional<base::Uuid> deleted_id = bridge->AddRow(
      space_uuid, "Test space", GURL("https://deleted-rename.example/"),
      u"Deleted row", std::nullopt, base::Uuid::GenerateRandomV4());
  const std::optional<base::Uuid> survivor_id = bridge->AddRow(
      space_uuid, "Test space", GURL("https://survivor-rename.example/"),
      u"Survivor row", std::nullopt, base::Uuid::GenerateRandomV4());
  ASSERT_TRUE(deleted_id);
  ASSERT_TRUE(survivor_id);

  SelectSpace(space_id);
  view_->BeginSavedRenameForTesting(
      SavedTarget(space_id, deleted_id->AsLowercaseString()));
  ASSERT_TRUE(bridge->RemoveRow(space_uuid, *deleted_id));
  base::DictValue renamed;
  renamed.Set("type", "saved_tab_renamed");
  renamed.Set("target",
              SavedTargetJson(space_id, deleted_id->AsLowercaseString()));
  renamed.Set("name", "Deleted target");
  view_->OnGpuiEvent(EventJson(std::move(renamed)));

  EXPECT_FALSE(bridge->RowForSavedId(space_uuid, *deleted_id));
  const auto survivor = bridge->RowForSavedId(space_uuid, *survivor_id);
  ASSERT_TRUE(survivor);
  EXPECT_EQ(survivor->title, u"Survivor row");
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    DeferredFolderRenameRejectsReboundSpaceWithoutMutatingEitherProfile) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(space_id), nullptr);
  Profile *secondary_profile = CreateProfile(u"Deferred Folder Rebind");
  ASSERT_NE(secondary_profile, nullptr);
  const std::string secondary_profile_key =
      secondary_profile->GetBaseName().AsUTF8Unsafe();

  TangentSavedTabBridge *primary_bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  TangentSavedTabBridge *secondary_bridge =
      TangentSavedTabBridge::GetForProfile(secondary_profile);
  ASSERT_NE(primary_bridge, nullptr);
  ASSERT_NE(secondary_bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return primary_bridge->ready() && secondary_bridge->ready(); }));
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  // The rebind moves the space's folder into the secondary profile under the
  // same node ids, so the captured folder id resolves there after the rebind.
  // The captured target still names the primary profile.
  const std::optional<base::Uuid> folder_id = primary_bridge->CreateFolder(
      space_uuid, "Primary", u"Primary original folder");
  ASSERT_TRUE(folder_id);
  const workspace::SavedTarget captured{
      workspace::ProfileKey(profile_key_), workspace::SpaceId(space_id),
      workspace::SavedId(folder_id->AsLowercaseString())};

  SelectSpace(space_id);
  view_->BeginSavedRenameForTesting(captured);
  base::test::TestFuture<RebindSpaceProfileResult> rebound;
  service_->RebindSpaceProfile(space_id, secondary_profile_key,
                               rebound.GetCallback());
  ASSERT_EQ(rebound.Get().outcome, RebindOutcome::kCommitted);

  base::DictValue renamed;
  renamed.Set("type", "saved_folder_renamed");
  renamed.Set("target",
              SavedTargetJson(space_id, folder_id->AsLowercaseString()));
  renamed.Set("name", "Must mutate neither folder");
  view_->OnGpuiEvent(EventJson(std::move(renamed)));

  EXPECT_FALSE(primary_bridge->GetFolderInfo(space_uuid, *folder_id))
      << "the folder moved with its space";
  const auto moved = secondary_bridge->GetFolderInfo(space_uuid, *folder_id);
  ASSERT_TRUE(moved);
  EXPECT_EQ(moved->title, u"Primary original folder")
      << "a rename captured against the old profile must not follow the "
         "folder into the new one";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    DeferredFolderIconRejectsDeletedOrMovedTargetWithoutMutatingEither) {
  const std::string primary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(primary_space_id), nullptr);
  Profile *secondary_profile = CreateProfile(u"Deferred Icon Collision");
  ASSERT_NE(secondary_profile, nullptr);
  const std::string secondary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpaceForProfile(secondary_space_id, secondary_profile),
            nullptr);

  TangentSavedTabBridge *primary_bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  TangentSavedTabBridge *secondary_bridge =
      TangentSavedTabBridge::GetForProfile(secondary_profile);
  ASSERT_NE(primary_bridge, nullptr);
  ASSERT_NE(secondary_bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return primary_bridge->ready() && secondary_bridge->ready(); }));
  const base::Uuid primary_space = base::Uuid::ParseLowercase(primary_space_id);
  const base::Uuid secondary_space =
      base::Uuid::ParseLowercase(secondary_space_id);
  const std::optional<base::Uuid> folder_id =
      primary_bridge->CreateFolder(primary_space, "Primary", u"Picker target");
  ASSERT_TRUE(folder_id);
  ASSERT_NE(AddFolderWithId(secondary_bridge, secondary_profile,
                            secondary_space, *folder_id,
                            u"Accidental equal UUID"),
            nullptr);
  const workspace::SavedTarget captured{
      workspace::ProfileKey(profile_key_), workspace::SpaceId(primary_space_id),
      workspace::SavedId(folder_id->AsLowercaseString())};

  SelectSpace(primary_space_id);
  view_->BeginSavedFolderIconPickerForTesting(captured);
  ASSERT_TRUE(
      primary_bridge->DeleteFolderPromotingChildren(primary_space, *folder_id));
  SelectSpace(secondary_space_id);
  base::DictValue icon_changed;
  icon_changed.Set("type", "saved_folder_icon_changed");
  icon_changed.Set("target", SavedTargetJson(primary_space_id,
                                             folder_id->AsLowercaseString()));
  icon_changed.Set("value", "phosphor:folder-open");
  view_->OnGpuiEvent(EventJson(std::move(icon_changed)));

  EXPECT_FALSE(primary_bridge->GetFolderInfo(primary_space, *folder_id));
  const auto accidental =
      secondary_bridge->GetFolderInfo(secondary_space, *folder_id);
  ASSERT_TRUE(accidental);
  EXPECT_TRUE(accidental->icon.empty())
      << "a rejected stale picker target must not mutate the equal UUID";

  // Strongest partial resolver left after the deleted/equal-UUID case:
  // profile + UUID is correct, but the captured space parent is ignored.
  // Move a second picker target to another space in the SAME BookmarkModel;
  // the old command must not follow it there.
  const std::optional<base::Uuid> moved_folder_id =
      primary_bridge->CreateFolder(primary_space, "Primary", u"Moved target");
  ASSERT_TRUE(moved_folder_id);
  bookmarks::BookmarkModel *primary_model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  ASSERT_NE(primary_model, nullptr);
  const bookmarks::BookmarkNode *moved_folder = primary_model->GetNodeByUuid(
      *moved_folder_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(moved_folder, nullptr);
  const workspace::SavedTarget moved_capture{
      workspace::ProfileKey(profile_key_), workspace::SpaceId(primary_space_id),
      workspace::SavedId(moved_folder_id->AsLowercaseString())};
  view_->BeginSavedFolderIconPickerForTesting(moved_capture);
  primary_model->Move(moved_folder, primary_model->bookmark_bar_node(),
                      primary_model->bookmark_bar_node()->children().size());
  base::RunLoop().RunUntilIdle();
  ASSERT_EQ(moved_folder->parent(), primary_model->bookmark_bar_node());

  base::DictValue moved_icon_changed;
  moved_icon_changed.Set("type", "saved_folder_icon_changed");
  moved_icon_changed.Set(
      "target",
      SavedTargetJson(primary_space_id, moved_folder_id->AsLowercaseString()));
  moved_icon_changed.Set("value", "phosphor:folder-notch");
  view_->OnGpuiEvent(EventJson(std::move(moved_icon_changed)));

  EXPECT_FALSE(primary_bridge->GetFolderInfo(primary_space, *moved_folder_id));
  std::string moved_icon;
  EXPECT_FALSE(moved_folder->GetMetaInfo("tangent.icon", &moved_icon))
      << "a rejected stale picker target must not follow a same-profile UUID "
         "outside its captured space";
  ExpectSystemInvariants();
}

// "Delete folder and N items…" asks first, in Tangent's own alert: a native
// sheet in GPUI's words, never a Views dialog. Only its Delete deletes.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DeletingAFolderWithContentsAsksInTangentsAlert) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(space_id), nullptr);
  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil([&] { return bridge->ready(); }));
  const base::Uuid space = base::Uuid::ParseLowercase(space_id);
  const std::optional<base::Uuid> folder_id =
      bridge->CreateFolder(space, "Test space", u"Recipes");
  ASSERT_TRUE(folder_id);
  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  const bookmarks::BookmarkNode *folder = model->GetNodeByUuid(
      *folder_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(folder, nullptr);
  model->AddURL(folder, 0, u"Soup", GURL("https://soup.example/"));
  model->AddURL(folder, 1, u"Bread", GURL("https://bread.example/"));
  SelectSpace(space_id);
  const workspace::SavedTarget target{
      workspace::ProfileKey(profile_key_), workspace::SpaceId(space_id),
      workspace::SavedId(folder_id->AsLowercaseString())};

  NSWindow *window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  const auto alert_sheet = [&]() -> NSWindow * {
    NSWindow *sheet = window.attachedSheet;
    return sheet && ViewSays(sheet.contentView,
                             @"Delete “Recipes” and the 2 items inside it?")
               ? sheet
               : nil;
  };
  const auto press = [&](NSString *title) {
    NSButton *button = ButtonTitled(alert_sheet().contentView, title);
    ASSERT_NE(button, nil) << base::SysNSStringToUTF8(title);
    [button performClick:nil];
  };

  view_->DeleteSavedFolderWithContentsForTesting(target);
  ASSERT_TRUE(base::test::RunUntil([&] { return alert_sheet() != nil; }))
      << "the menu choice never reached the window as Tangent's alert";
  EXPECT_EQ(
      views::Widget::GetWidgetForNativeWindow(gfx::NativeWindow(alert_sheet())),
      nullptr)
      << "the confirmation is a Views dialog, not a native one";
  press(@"Cancel");
  ASSERT_TRUE(base::test::RunUntil([&] { return !window.attachedSheet; }));
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(bridge->GetFolderInfo(space, *folder_id))
      << "Cancel deleted the folder";

  view_->DeleteSavedFolderWithContentsForTesting(target);
  ASSERT_TRUE(base::test::RunUntil([&] { return alert_sheet() != nil; }));
  press(@"Delete");
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return !bridge->GetFolderInfo(space, *folder_id); }))
      << "Delete did not delete the folder";
  EXPECT_FALSE(window.attachedSheet);
  ExpectSystemInvariants();
}

// A page's alert(), confirm() and prompt() are native sheets on the window that
// shows its tab, in Chromium's words, and each button tells the page what the
// user chose. The sheet taking key from the window does not switch the user
// away from the tab.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       JavaScriptDialogsAreNativeSheetsThatAnswerThePage) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  AddTab(host, /*foreground=*/true, GURL("data:text/html,<p>page</p>"));
  content::WebContents *contents =
      host->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(content::WaitForLoadStop(contents));
  SelectSpace(space_id);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return GetLastActiveBrowserWindowInterfaceWithAnyProfile() == browser();
  })) << "the viewport showing the tab must be the last active browser";

  NSWindow *window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  const auto sheet_saying = [&](NSString *text) -> NSWindow * {
    NSWindow *sheet = window.attachedSheet;
    return sheet && ViewSays(sheet.contentView, text) ? sheet : nil;
  };
  const auto ask = [&](const std::string &script, NSString *text) {
    content::ExecuteScriptAsync(contents, script);
    ASSERT_TRUE(base::test::RunUntil([&] { return sheet_saying(text); }))
        << "the page's dialog never reached the window as a sheet";
    EXPECT_EQ(views::Widget::GetWidgetForNativeWindow(
                  gfx::NativeWindow(sheet_saying(text))),
              nullptr)
        << "the dialog is a Views dialog, not a native one";
  };
  const auto answer = [&](NSString *text, NSString *button_title,
                          const std::u16string &title) {
    content::TitleWatcher watcher(contents, title);
    NSButton *button = ButtonTitled(sheet_saying(text).contentView,
                                    button_title);
    ASSERT_NE(button, nil) << base::SysNSStringToUTF8(button_title);
    [button performClick:nil];
    EXPECT_EQ(watcher.WaitAndGetTitle(), title);
    ASSERT_TRUE(base::test::RunUntil([&] { return !window.attachedSheet; }));
  };

  ask("document.title = String(confirm('Sure?'))", @"Sure?");
  // The sheet holds key; Chromium hears the window go inactive and asks
  // whether the tab is still foremost. It is: the dialog stays.
  [sheet_saying(@"Sure?") makeKeyWindow];
  javascript_dialogs::TabModalDialogManager::FromWebContents(contents)
      ->BrowserActiveStateChanged();
  base::RunLoop().RunUntilIdle();
  ASSERT_TRUE(sheet_saying(@"Sure?"))
      << "the sheet taking key cancelled the confirm";
  answer(@"Sure?", @"Cancel", u"false");

  ask("document.title = String(confirm('Really?'))", @"Really?");
  answer(@"Really?", @"OK", u"true");

  ask("document.title = 'got ' + prompt('Name?', 'Ada')", @"Name?");
  NSTextField *field = EditableField(sheet_saying(@"Name?").contentView);
  ASSERT_NE(field, nil) << "a prompt has a field";
  EXPECT_NSEQ(field.stringValue, @"Ada");
  field.stringValue = @"Love\"lace";
  answer(@"Name?", @"OK", u"got Love\"lace");

  ask("document.title = 'got ' + prompt('Again?')", @"Again?");
  answer(@"Again?", @"Cancel", u"got null");

  ask("alert('Hello'); document.title = 'read'", @"Hello");
  EXPECT_EQ(ButtonTitled(sheet_saying(@"Hello").contentView, @"Cancel"), nil)
      << "an alert has nothing to cancel";
  EXPECT_EQ(EditableField(sheet_saying(@"Hello").contentView), nil);
  answer(@"Hello", @"OK", u"read");
  ExpectSystemInvariants();
}

// Closing a tab whose page shows an alert() takes the dialog and its sheet with
// it. The dialog closes as the tab is deleted, before its contents go, as the
// stock dialog's window does: TabModalDialogManager logs the dismissal against
// contents that must still be there. A hidden tab's confirm is closed earlier
// (HandleTabSwitchAway), but an alert is only answered there and stays, so
// closing its tab must not reach that log through destroyed contents (DevTools'
// Target.closeTarget takes this path).
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ClosingATabEndsItsJavaScriptDialogSheet) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  AddTab(host, /*foreground=*/true, GURL("data:text/html,<p>page</p>"));
  content::WebContents *contents =
      host->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(content::WaitForLoadStop(contents));
  SelectSpace(space_id);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return GetLastActiveBrowserWindowInterfaceWithAnyProfile() == browser();
  }));
  NSWindow *window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  content::ExecuteScriptAsync(contents, "alert('Leaving?')");
  ASSERT_TRUE(base::test::RunUntil([&] {
    return window.attachedSheet &&
           ViewSays(window.attachedSheet.contentView, @"Leaving?");
  })) << "the page's dialog never reached the window as a sheet";

  content::WebContentsDestroyedWatcher destroyed(contents);
  contents->ClosePage();
  destroyed.Wait();
  ASSERT_TRUE(base::test::RunUntil([&] { return !window.attachedSheet; }))
      << "the closed tab's dialog left its sheet behind";
  ExpectSystemInvariants();
}

// Chromium cancels a page's dialogs itself when its renderer goes or another
// page commits, and forbids destroying the page meanwhile (a CHECK since
// 160.0.8195.45).
class TangentPageCrashTest : public TangentWorkspacePresentationTest {
protected:
  TangentPageCrashTest() {
    // Off on a Mac by default. It marks a hidden page for a reload when it's
    // shown, the one way to get that mark without Tangent's own reload.
    features_.InitFromCommandLine("ReloadHiddenTabsWithCrashedSubframes", "");
  }

  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    host_resolver()->AddRule("*", "127.0.0.1");
    ASSERT_TRUE(embedded_test_server()->Start());
  }

  void TearDownOnMainThread() override {
    page_ = nullptr;
    host_ = nullptr;
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }

  void ShowPage() {
    const std::string space_id =
        base::Uuid::GenerateRandomV4().AsLowercaseString();
    host_ = AddBoundSpace(space_id);
    ASSERT_NE(host_, nullptr);
    AddTab(host_, /*foreground=*/true,
           embedded_test_server()->GetURL("a.test", "/title1.html"));
    page_ = host_->tab_strip_model()->GetActiveWebContents();
    ASSERT_TRUE(content::WaitForLoadStop(page_));
    SelectSpace(space_id);
    ASSERT_TRUE(base::test::RunUntil([&] {
      return GetLastActiveBrowserWindowInterfaceWithAnyProfile() == browser();
    }));
  }

  // The page waits for the answer to confirm('Sure?'), and a second question
  // is queued behind its sheet.
  void AskTwice() {
    content::ExecuteScriptAsync(page_.get(), "confirm('Sure?')");
    ASSERT_TRUE(base::test::RunUntil([&] { return SheetSays(@"Sure?"); }));
    surfaces::WindowConfirmation::AskOnce(
        view_, {GpuiConfirm::kReloadForExtensions, {"Vault"}},
        base::BindLambdaForTesting(
            [this](bool confirmed, bool, const std::string &) {
              second_answer_ = confirmed;
            }));
    ASSERT_TRUE(SheetSays(@"Sure?")) << "the second question has to wait";
  }

  NSWindow *Sheet() {
    return view_->GetWidget()
        ->GetNativeWindow()
        .GetNativeNSWindow()
        .attachedSheet;
  }
  bool SheetSays(NSString *text) {
    return Sheet() && ViewSays(Sheet().contentView, text);
  }

  // The page's sheet made room for the second question, which still answers.
  void PressReloadOnTheSecondSheet() {
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return SheetSays(@"Reload this page?"); }));
    EXPECT_FALSE(second_answer_);
    NSButton *reload = ButtonTitled(Sheet().contentView, @"Reload");
    ASSERT_NE(reload, nil);
    [reload performClick:nil];
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return second_answer_.has_value() && !Sheet(); }));
    EXPECT_TRUE(*second_answer_);
  }

  void ExpectCrashedTabStays() {
    EXPECT_NE(host_->tab_strip_model()->GetIndexOfWebContents(page_),
              TabStripModel::kNoTab);
    EXPECT_TRUE(page_->IsCrashed());
    const auto cards = surfaces::TangentTabSurfaces::SurfacesOf(page_);
    ASSERT_EQ(cards.size(), 1u);
    EXPECT_TRUE(std::holds_alternative<surfaces::SadTabFacts>(cards[0].facts));
    ExpectSystemInvariants();
  }

  // Presses a control with the pointer, once it's drawn. `inside` names what
  // it belongs to, when another control has the same label.
  void Press(NSString *label, NSString *inside = nil) {
    NSWindow *window =
        view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    const auto find = [&]() -> id {
      return control_test::Find(
          inside ? control_test::Find(window, inside) : window, label);
    };
    [window orderFront:nil];
    ASSERT_TRUE(base::test::RunUntil([&] {
      const id control = find();
      return control && !NSIsEmptyRect([control accessibilityFrame]);
    }));
    control_test::Frames(500);
    const NSRect frame = [find() accessibilityFrame];
    const NSPoint middle = NSMakePoint(NSMidX(frame), NSMidY(frame));
    control_test::ChromeControl(view_, nil)
        .Drag(middle, middle, /*steps=*/0, [](int) {});
  }

  // Shows a hidden tab by its row in the sidebar, or beside the shown one.
  void Show(const std::string &tab_id, NSString *title, bool in_split) {
    if (in_split) {
      view_->HandleSplitCreateForTesting(TabTarget(tab_id));
    } else {
      Press(title);
    }
    ASSERT_TRUE(base::test::RunUntil([&] {
      return service_->IsTabDisplayedInAnyViewport(
          service_->Resolve(TabTarget(tab_id)).contents);
    }));
    EXPECT_EQ(view_->transplant_controller()->pane_count(), in_split ? 2u : 1u);
  }

  base::test::ScopedFeatureList features_;
  raw_ptr<Browser> host_ = nullptr;
  raw_ptr<content::WebContents> page_ = nullptr;
  std::optional<bool> second_answer_;
};

IN_PROC_BROWSER_TEST_F(TangentPageCrashTest, ACrashEndsAPagesDialogSheet) {
  ShowPage();
  AskTwice();
  content::CrashTab(page_);
  PressReloadOnTheSecondSheet();
  ExpectCrashedTabStays();
}

IN_PROC_BROWSER_TEST_F(TangentPageCrashTest,
                       ANavigationEndsAPagesDialogSheet) {
  ShowPage();
  AskTwice();
  const GURL next = embedded_test_server()->GetURL("b.test", "/title2.html");
  ASSERT_TRUE(content::NavigateToURL(page_, next));
  PressReloadOnTheSecondSheet();
  EXPECT_EQ(page_->GetLastCommittedURL(), next);
  EXPECT_EQ(host_->tab_strip_model()->GetActiveWebContents(), page_);
  ExpectSystemInvariants();
}

// The page asks whether to leave it on a reload, and goes while it asks.
IN_PROC_BROWSER_TEST_F(TangentPageCrashTest, ACrashEndsAPagesLeaveQuestion) {
  ShowPage();
  ASSERT_TRUE(content::ExecJs(
      page_, "onbeforeunload = event => event.preventDefault()"));
  ASSERT_TRUE(
      base::test::RunUntil([&] { return page_->NeedToFireBeforeUnload(); }));
  content::PrepContentsForBeforeUnloadTest(page_);
  chrome::ExecuteCommand(browser(), IDC_RELOAD);
  auto *const question = ui_test_utils::WaitForAppModalDialog();
  ASSERT_TRUE(question && question->is_before_unload_dialog());

  content::CrashTab(page_);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return !javascript_dialogs::AppModalDialogQueue::GetInstance()
                ->HasActiveDialog() &&
           !Sheet();
  }));
  ExpectCrashedTabStays();
}

// Finished loads of a tab's own page.
class PageLoads : public content::WebContentsObserver {
public:
  explicit PageLoads(content::WebContents *page)
      : content::WebContentsObserver(page) {}
  int count() const { return count_; }

private:
  void DidFinishNavigation(content::NavigationHandle *navigation) override {
    count_ += navigation->IsInPrimaryMainFrame();
  }
  int count_ = 0;
};

// A tab with a frame whose renderer went while the tab was hidden is loaded
// again when it's shown: once, whether Chromium starts that at once or in a
// later task (since 160.0.8195.45).
IN_PROC_BROWSER_TEST_F(TangentPageCrashTest,
                       AHiddenPageWithACrashedFrameLoadsOnceWhenShown) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string front = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);

  for (const bool in_split : {false, true}) {
    SCOPED_TRACE(in_split ? "in a split" : "alone");
    SelectTab(front);
    const std::string hidden =
        AddTab(host, /*foreground=*/false,
               embedded_test_server()->GetURL("a.test", "/iframe.html"));
    content::WebContents *page = service_->Resolve(TabTarget(hidden)).contents;
    ASSERT_NE(page, nullptr);
    ASSERT_TRUE(content::WaitForLoadStop(page));
    ASSERT_TRUE(content::NavigateIframeToURL(
        page, "test", embedded_test_server()->GetURL("b.test", "/title1.html")));
    ASSERT_EQ(page->GetVisibility(), content::Visibility::HIDDEN);

    content::RenderProcessHost *process =
        content::ChildFrameAt(page->GetPrimaryMainFrame(), 0)->GetProcess();
    ASSERT_NE(process, page->GetPrimaryMainFrame()->GetProcess());
    {
      content::ScopedAllowRendererCrashes allow(process);
      content::RenderProcessHostWatcher gone(
          process, content::RenderProcessHostWatcher::WATCH_FOR_PROCESS_EXIT);
      ASSERT_TRUE(process->Shutdown(0));
      gone.Wait();
    }
    ASSERT_TRUE(page->GetController().NeedsReload());

    PageLoads loads(page);
    Show(hidden, @"iframe test", in_split);
    ASSERT_TRUE(base::test::RunUntil([&] { return loads.count() > 0; }));
    ASSERT_TRUE(content::WaitForLoadStop(page));
    base::RunLoop().RunUntilIdle();
    EXPECT_EQ(loads.count(), 1);
    EXPECT_FALSE(page->GetController().NeedsReload());
    EXPECT_TRUE(content::ChildFrameAt(page->GetPrimaryMainFrame(), 0)
                    ->IsRenderFrameLive());
    EXPECT_TRUE(surfaces::TangentTabSurfaces::SurfacesOf(page).empty());
  }
  ExpectSystemInvariants();
}

// A page that crashed while its tab was hidden keeps its card when it's shown,
// and the card's Reload loads it once.
IN_PROC_BROWSER_TEST_F(TangentPageCrashTest,
                       AHiddenPageThatCrashedLoadsOnceFromItsCard) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string front = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);

  for (const bool in_split : {false, true}) {
    SCOPED_TRACE(in_split ? "in a split" : "alone");
    SelectTab(front);
    const std::string hidden =
        AddTab(host, /*foreground=*/false,
               embedded_test_server()->GetURL("a.test", "/title2.html"));
    content::WebContents *page = service_->Resolve(TabTarget(hidden)).contents;
    ASSERT_NE(page, nullptr);
    ASSERT_TRUE(content::WaitForLoadStop(page));
    ASSERT_EQ(page->GetVisibility(), content::Visibility::HIDDEN);
    content::CrashTab(page);

    PageLoads loads(page);
    Show(hidden, @"Title Of Awesomeness", in_split);
    base::RunLoop().RunUntilIdle();
    EXPECT_EQ(loads.count(), 0);
    const auto cards = surfaces::TangentTabSurfaces::SurfacesOf(page);
    ASSERT_EQ(cards.size(), 1u);
    const auto *card = std::get_if<surfaces::SadTabFacts>(&cards[0].facts);
    ASSERT_NE(card, nullptr);
    // The toolbar also has a Reload.
    Press(base::SysUTF8ToNSString(card->button_label),
          base::SysUTF8ToNSString(card->message));
    ASSERT_TRUE(base::test::RunUntil([&] { return loads.count() > 0; }));
    ASSERT_TRUE(content::WaitForLoadStop(page));
    base::RunLoop().RunUntilIdle();
    EXPECT_EQ(loads.count(), 1);
    EXPECT_FALSE(page->IsCrashed());
    EXPECT_TRUE(surfaces::TangentTabSurfaces::SurfacesOf(page).empty());
  }
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SplitCreateRejectsPaneClaimedBySecondViewport) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string first_tab = AddTab(host, /*foreground=*/true);
  const std::string second_tab = AddTab(host, /*foreground=*/false);

  SelectSpace(space_id);
  SelectTab(first_tab);
  ExpectSingle(space_id, first_tab, host);

  Browser *second_browser =
      BrowserForInterface(CreateBrowser(browser()->GetProfile()));
  ASSERT_NE(second_browser, nullptr);
  BrowserView *second_browser_view =
      BrowserView::GetBrowserViewForBrowser(second_browser);
  auto *second_view =
      second_browser_view
          ? views::AsViewClass<TangentBrowserView>(second_browser_view)
          : nullptr;
  ASSERT_NE(second_view, nullptr);
  if (second_view->viewport_id().empty()) {
    second_view->InitializeWorkspaceViewportForTesting();
  }
  ASSERT_FALSE(second_view->viewport_id().empty());

  base::test::TestFuture<SelectionOutcome> second_selected;
  service_->SelectSpace(second_view->viewport_id(), space_id,
                        second_selected.GetCallback());
  ASSERT_EQ(second_selected.Get(), SelectionOutcome::kCommitted);
  const ViewportRecord *second_record =
      service_->state().FindViewport(ViewportId(second_view->viewport_id()));
  ASSERT_NE(second_record, nullptr);
  ASSERT_TRUE(second_record->displayed);
  const DisplayedTab *second_single =
      std::get_if<DisplayedTab>(&*second_record->displayed);
  ASSERT_NE(second_single, nullptr);
  ASSERT_EQ(second_single->tab_id, TabId(second_tab));

  // Both pages share one host. Only the exact presenter may ask for a
  // page, and a background sibling must never borrow the focused window.
  const std::string hidden = AddTab(host, false);
  const auto prompt_window = [&](const std::string &id) {
    return surfaces::WindowConfirmation::WindowForPage(
        service_->Resolve(TabTarget(id)).contents);
  };
  EXPECT_EQ(prompt_window(first_tab), view_);
  EXPECT_EQ(prompt_window(second_tab), second_view);
  EXPECT_EQ(prompt_window(hidden), nullptr);

  base::test::TestFuture<TabSelectionOutcome> split_result;
  service_->CreateSplit(view_->viewport_id(), TabTarget(second_tab),
                        split_result.GetCallback());
  EXPECT_EQ(split_result.Get(), TabSelectionOutcome::kClaimedByOtherViewport);
  const int first_index = host->tab_strip_model()->GetIndexOfWebContents(
      service_->DisplayedContents(view_->viewport_id()));
  ASSERT_NE(first_index, TabStripModel::kNoTab);
  EXPECT_FALSE(
      host->tab_strip_model()->GetSplitForTab(first_index).has_value());
  ExpectSingle(space_id, first_tab, host);
  EXPECT_EQ(service_->state()
                .DisplayingViewport(ProfileKey(profile_key_), TabId(second_tab))
                ->id,
            ViewportId(second_view->viewport_id()));

  // The same ownership check applies at the edge of a larger split.
  view_->HandleSplitCreateForTesting(TabTarget(hidden));
  base::RunLoop().RunUntilIdle();
  ASSERT_TRUE(ExpectSplit(space_id, first_tab, hidden, first_tab, host));
  const auto third = AddTab(host, false);
  const auto insert = [&](const std::string &incoming) {
    base::test::TestFuture<TabSelectionOutcome> result;
    service_->ReplaceSplitPane(view_->viewport_id(), TabTarget(hidden),
                               TabTarget(incoming), /*replacement_active=*/true,
                               result.GetCallback(), workspace::SplitSide::kRight);
    return result.Get();
  };
  ASSERT_EQ(insert(third), TabSelectionOutcome::kSelected);
  ASSERT_EQ(view_->transplant_controller()->pane_count(), 3u);
  EXPECT_EQ(insert(second_tab), TabSelectionOutcome::kClaimedByOtherViewport);
  EXPECT_EQ(view_->transplant_controller()->pane_count(), 3u);
  EXPECT_EQ(prompt_window(second_tab), second_view);
  EXPECT_EQ(prompt_window(third), view_);
  EXPECT_FALSE(service_->CloseSplitTabs(
      second_view->viewport_id(),
      {TabTarget(first_tab), TabTarget(hidden), TabTarget(third)}));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    FailedSplitCreateLeavesProductionSelectionAndOrderUntouched) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string displayed_tab = AddTab(host, /*foreground=*/true);
  AddTab(host, /*foreground=*/false);
  const std::string proposed_split_tab = AddTab(host, /*foreground=*/false);

  SelectSpace(space_id);
  SelectTab(displayed_tab);
  ExpectSingle(space_id, displayed_tab, host);

  TabStripModel *model = host->tab_strip_model();
  ASSERT_EQ(model->count(), 3);
  const std::vector<raw_ptr<content::WebContents>> order_receipt = {
      model->GetWebContentsAt(0), model->GetWebContentsAt(1),
      model->GetWebContentsAt(2)};
  ui::ListSelectionModel multi_selection;
  multi_selection.AddIndexToSelection(0);
  multi_selection.AddIndexToSelection(2);
  multi_selection.set_active(0u);
  multi_selection.set_anchor(2u);
  model->SetSelectionFromModel(multi_selection);
  const ui::ListSelectionModel selection_receipt =
      model->selection_model().GetListSelectionModel();
  ASSERT_EQ(selection_receipt, multi_selection);
  ASSERT_TRUE(selection_receipt.IsSelected(2));
  ASSERT_EQ(selection_receipt.active(), 0u);
  ASSERT_EQ(selection_receipt.anchor(), 2u);

  // The fallible native attach now precedes AddToNewSplit. Its injected
  // failure must leave every authoritative model fact untouched; there is no
  // split mutation or inverse command to reconstruct this receipt.
  service_->FailNextReplaceForTesting();
  base::test::TestFuture<TabSelectionOutcome> created;
  service_->CreateSplit(view_->viewport_id(), TabTarget(proposed_split_tab),
                        created.GetCallback());
  EXPECT_EQ(created.Get(), TabSelectionOutcome::kPresentationFailed);
  base::RunLoop().RunUntilIdle();

  const ui::ListSelectionModel &restored =
      model->selection_model().GetListSelectionModel();
  EXPECT_EQ(restored, selection_receipt)
      << "before: " << selection_receipt.ToString()
      << " after: " << restored.ToString();
  ASSERT_EQ(static_cast<size_t>(model->count()), order_receipt.size());
  for (int index = 0; index < model->count(); ++index) {
    EXPECT_FALSE(model->GetSplitForTab(index).has_value());
    EXPECT_EQ(model->GetWebContentsAt(index), order_receipt[index].get());
  }
  ExpectSingle(space_id, displayed_tab, host);
  ExpectSystemInvariants();
}

// A replace commits on what AppKit shows, not on the attach call's `true`. When
// the read-back does not show the requested tab, the previous presentation is
// restored and nothing commits.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SelectionTheIslandDoesNotShowCommitsNothing) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string shown_tab = AddTab(host, /*foreground=*/true);
  const std::string requested_tab = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(shown_tab);
  ExpectSingle(space_id, shown_tab, host);

  view_->transplant_controller()->FailNextAttachmentReadBackForTesting();
  base::test::TestFuture<TabSelectionOutcome> selected;
  service_->SelectTab(view_->viewport_id(), TabTarget(requested_tab),
                      selected.GetCallback());
  EXPECT_EQ(selected.Get(), TabSelectionOutcome::kPresentationFailed);

  ExpectSingle(space_id, shown_tab, host);
  EXPECT_EQ(view_->transplant_controller()->pane_contents(0),
            service_->DisplayedContents(view_->viewport_id()));
  EXPECT_TRUE(view_->transplant_controller()->pane_is_attached(0));
  ExpectSystemInvariants();
}

// The tab GPUI opens (Manage Extensions, Cmd+T with a URL) is the tab the
// viewport shows: the model's displayed tab and the attached native content
// both move to it.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       AManageExtensionsTabIsTheTabTheViewportShows) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string shown_tab = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(shown_tab);
  ExpectSingle(space_id, shown_tab, host);
  const int tabs_before = host->tab_strip_model()->count();

  view_->OnGpuiEvent(TypedEvent("extensions_manage"));

  ASSERT_EQ(host->tab_strip_model()->count(), tabs_before + 1);
  content::WebContents *opened = host->tab_strip_model()->GetWebContentsAt(
      host->tab_strip_model()->count() - 1);
  const base::Uuid *opened_id = TangentTabId::Get(opened);
  ASSERT_NE(opened_id, nullptr);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(view_->viewport_id()) == opened &&
           view_->transplant_controller()->pane_count() == 1u &&
           view_->transplant_controller()->pane_contents(0) == opened;
  })) << "the opened tab never became the shown tab";
  ExpectSingle(space_id, opened_id->AsLowercaseString(), host);
  EXPECT_TRUE(view_->transplant_controller()->pane_is_attached(0));
  ExpectSystemInvariants();
}

// A glass overlay open across a tab switch samples the page the viewport now
// shows. The capture follows the workspace's displayed contents, not the
// shell's tab strip (which holds no tabs in the host model), and the overlay's
// close ends it.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       GlassOverlayCaptureFollowsTheDisplayedTab) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string shown_tab = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(shown_tab);
  ExpectSingle(space_id, shown_tab, host);
  content::WebContents *shown =
      service_->DisplayedContents(view_->viewport_id());
  ASSERT_NE(shown, nullptr);
  ASSERT_TRUE(base::test::RunUntil([&] {
    content::RenderWidgetHostView *page = shown->GetRenderWidgetHostView();
    return page && !page->GetViewBounds().IsEmpty();
  })) << "the shown page was never laid out";

  view_->OnGpuiEvent(SiteMenuGlassEvent(/*visible=*/true));
  ASSERT_TRUE(shown->IsBeingVisiblyCaptured())
      << "the open glass never captured the shown page";

  const std::string opened_tab = AddTab(host, /*foreground=*/true);
  SelectTab(opened_tab);
  content::WebContents *opened = host->tab_strip_model()->GetWebContentsAt(
      host->tab_strip_model()->count() - 1);
  ASSERT_NE(opened, shown);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(view_->viewport_id()) == opened &&
           view_->transplant_controller()->pane_count() == 1u &&
           view_->transplant_controller()->pane_contents(0) == opened;
  })) << "the opened tab never became the shown tab";
  EXPECT_FALSE(shown->IsBeingVisiblyCaptured())
      << "the overlay still streams the page the viewport stopped showing";
  // The opened page may attach before its first layout; post-layout starts
  // its capture.
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return opened->IsBeingVisiblyCaptured(); }))
      << "the overlay never sampled the page the viewport shows";

  // Tangent draws Extensions itself, under the same glass: there is no page to
  // sample.
  view_->OnGpuiEvent(TypedEvent("extensions_manage"));
  content::WebContents *drawn = host->tab_strip_model()->GetWebContentsAt(
      host->tab_strip_model()->count() - 1);
  ASSERT_NE(drawn, opened);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(view_->viewport_id()) == drawn &&
           !opened->IsBeingVisiblyCaptured();
  })) << "the overlay still streams the page the viewport stopped showing";
  EXPECT_FALSE(drawn->IsBeingVisiblyCaptured());

  // And back to a web page, where closing it ends the capture.
  SelectTab(opened_tab);
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return opened->IsBeingVisiblyCaptured(); }));
  view_->OnGpuiEvent(SiteMenuGlassEvent(/*visible=*/false));
  EXPECT_FALSE(opened->IsBeingVisiblyCaptured());
  EXPECT_FALSE(shown->IsBeingVisiblyCaptured());
  ExpectSystemInvariants();
}

// The extension tile's "Manage extension" runs chrome::ShowExtensions on the
// hidden space host while the site menu stays open, and its singleton tab
// activates in the host model. The host-model reconcile moves what the focused
// viewport shows, and the capture must move with it. Any Chromium command that
// activates a host tab takes this path; the test activates one directly.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       GlassOverlayCaptureFollowsAHostCommandSwitch) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string shown_tab = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(shown_tab);
  ExpectSingle(space_id, shown_tab, host);
  content::WebContents *shown =
      service_->DisplayedContents(view_->viewport_id());
  ASSERT_NE(shown, nullptr);
  AddTab(host, /*foreground=*/false);
  TabStripModel *model = host->tab_strip_model();
  content::WebContents *other = model->GetWebContentsAt(model->count() - 1);
  ASSERT_NE(other, shown);
  ASSERT_TRUE(base::test::RunUntil([&] {
    content::RenderWidgetHostView *page = shown->GetRenderWidgetHostView();
    return page && !page->GetViewBounds().IsEmpty();
  })) << "the shown page was never laid out";

  view_->OnGpuiEvent(SiteMenuGlassEvent(/*visible=*/true));
  ASSERT_TRUE(shown->IsBeingVisiblyCaptured())
      << "the open glass never captured the shown page";

  // The user's window is focused: a focused viewport follows the host's
  // activation (RefreshPresentation), an unfocused one keeps its own tab.
  base::test::TestFuture<Status> focused;
  service_->SetFocusedViewport(view_->viewport_id(), focused.GetCallback());
  ASSERT_EQ(focused.Get(), Status::kOk);
  model->ActivateTabAt(model->GetIndexOfWebContents(other));
  content::WebContents *opened = nullptr;
  ASSERT_TRUE(base::test::RunUntil([&] {
    opened = service_->DisplayedContents(view_->viewport_id());
    return opened == other &&
           view_->transplant_controller()->pane_count() == 1u &&
           view_->transplant_controller()->pane_contents(0) == opened;
  })) << "the host activation never moved what the viewport shows; host "
         "active="
      << model->active_index() << " displayed_is_shown=" << (opened == shown);
  EXPECT_FALSE(shown->IsBeingVisiblyCaptured())
      << "the overlay still streams the page the viewport stopped showing";
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return opened->IsBeingVisiblyCaptured(); }))
      << "the overlay never sampled the page the viewport shows";

  view_->OnGpuiEvent(SiteMenuGlassEvent(/*visible=*/false));
  EXPECT_FALSE(opened->IsBeingVisiblyCaptured());
  EXPECT_FALSE(shown->IsBeingVisiblyCaptured());
  ExpectSystemInvariants();
}

// Creating a split commits the model split only on a read-back that shows both
// panes; a failed read-back restores the Single from its own receipt rather
// than re-running a forward command.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SplitTheIslandDoesNotShowIsNeverCreated) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string displayed_tab = AddTab(host, /*foreground=*/true);
  const std::string other_tab = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(displayed_tab);
  ExpectSingle(space_id, displayed_tab, host);

  view_->transplant_controller()->FailNextAttachmentReadBackForTesting();
  base::test::TestFuture<TabSelectionOutcome> created;
  service_->CreateSplit(view_->viewport_id(), TabTarget(other_tab),
                        created.GetCallback());
  EXPECT_EQ(created.Get(), TabSelectionOutcome::kPresentationFailed);

  TabStripModel *model = host->tab_strip_model();
  for (int index = 0; index < model->count(); ++index) {
    EXPECT_FALSE(model->GetSplitForTab(index).has_value());
  }
  ExpectSingle(space_id, displayed_tab, host);
  EXPECT_TRUE(view_->transplant_controller()->pane_is_attached(0));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    FailedSplitCreatePublishesNoNativeObserverOrSessionEvents) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string displayed_tab = AddTab(host, /*foreground=*/true);
  AddTab(host, /*foreground=*/false);
  const std::string proposed_split_tab = AddTab(host, /*foreground=*/false);

  SelectSpace(space_id);
  SelectTab(displayed_tab);
  ExpectSingle(space_id, displayed_tab, host);

  TabStripModel *model = host->tab_strip_model();
  SplitChangeRecorder native_observer(model);
  SessionService *session_service =
      SessionServiceFactory::GetForProfileIfExisting(browser()->GetProfile());
  ASSERT_NE(session_service, nullptr);
  sessions::CommandStorageManager *command_storage =
      SessionServiceTestHelper(session_service).command_storage_manager();
  command_storage->ClearPendingCommands();

  service_->FailNextReplaceForTesting();
  base::test::TestFuture<TabSelectionOutcome> created;
  service_->CreateSplit(view_->viewport_id(), TabTarget(proposed_split_tab),
                        created.GetCallback());
  EXPECT_EQ(created.Get(), TabSelectionOutcome::kPresentationFailed);

  EXPECT_TRUE(native_observer.changes().empty())
      << "a failed transaction escaped " << native_observer.changes().size()
      << " native split observer events";
  EXPECT_EQ(native_observer.model_change_count(), 0u)
      << "a failed transaction escaped native move/selection events";

  EXPECT_TRUE(command_storage->pending_commands().empty())
      << "failed split transaction commands reached SessionService";
  ExpectSingle(space_id, displayed_tab, host);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    SuccessfulSplitCreatePublishesEventsAfterVerifiedNativeEffect) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string displayed_tab = AddTab(host, /*foreground=*/true);
  const std::string proposed_split_tab = AddTab(host, /*foreground=*/false);

  SelectSpace(space_id);
  SelectTab(displayed_tab);
  TabStripModel *model = host->tab_strip_model();
  content::WebContents *displayed_contents = TangentTabId::FindInModel(
      model, base::Uuid::ParseLowercase(displayed_tab));
  content::WebContents *proposed_contents = TangentTabId::FindInModel(
      model, base::Uuid::ParseLowercase(proposed_split_tab));
  ASSERT_NE(displayed_contents, nullptr);
  ASSERT_NE(proposed_contents, nullptr);
  bool observer_saw_verified_native_effect = false;
  SplitChangeRecorder native_observer(
      model,
      base::BindRepeating(
          [](TangentBrowserView *view, TabStripModel *model,
             content::WebContents *displayed, content::WebContents *proposed,
             bool *saw_effect) {
            TransplantController *transplant = view->transplant_controller();
            const int displayed_index = model->GetIndexOfWebContents(displayed);
            const int proposed_index = model->GetIndexOfWebContents(proposed);
            if (displayed_index == TabStripModel::kNoTab ||
                proposed_index == TabStripModel::kNoTab) {
              return;
            }
            const auto displayed_split = model->GetSplitForTab(displayed_index);
            const auto proposed_split = model->GetSplitForTab(proposed_index);
            *saw_effect = transplant && transplant->is_split() &&
                          transplant->pane_is_attached(0) &&
                          transplant->pane_is_attached(1) && displayed_split &&
                          proposed_split && displayed_split == proposed_split;
          },
          view_.get(), model, displayed_contents, proposed_contents,
          &observer_saw_verified_native_effect));
  SessionService *session_service =
      SessionServiceFactory::GetForProfileIfExisting(browser()->GetProfile());
  ASSERT_NE(session_service, nullptr);
  sessions::CommandStorageManager *command_storage =
      SessionServiceTestHelper(session_service).command_storage_manager();
  command_storage->ClearPendingCommands();

  base::test::TestFuture<TabSelectionOutcome> created;
  service_->CreateSplit(view_->viewport_id(), TabTarget(proposed_split_tab),
                        created.GetCallback());
  EXPECT_EQ(created.Get(), TabSelectionOutcome::kSelected);

  ASSERT_EQ(native_observer.changes().size(), 1u);
  EXPECT_EQ(native_observer.changes()[0], SplitTabChange::Type::kAdded);
  EXPECT_TRUE(observer_saw_verified_native_effect);

  const auto split_membership_command =
      sessions::CreateSplitTabCommand(SessionID::NewUnique(), std::nullopt);
  const split_tabs::SplitTabId dummy_split_id =
      split_tabs::SplitTabId::GenerateNew();
  const split_tabs::SplitTabVisualData dummy_visual_data;
  const auto split_visuals_command = sessions::CreateSplitTabDataUpdateCommand(
      dummy_split_id, &dummy_visual_data);
  size_t persisted_split_commands = 0;
  for (const auto &command : command_storage->pending_commands()) {
    if (command->id() == split_membership_command->id() ||
        command->id() == split_visuals_command->id()) {
      ++persisted_split_commands;
    }
  }
  EXPECT_EQ(persisted_split_commands, 3u);
  EXPECT_NE(ExpectSplit(space_id, displayed_tab, proposed_split_tab,
                        displayed_tab, host),
            nullptr);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    FailedSplitCloseLeavesExtensionReachableSelectionUntouched) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string displayed_tab = AddTab(host, /*foreground=*/true);
  const std::string proposed_split_tab = AddTab(host, /*foreground=*/false);
  AddTab(host, /*foreground=*/false);

  SelectSpace(space_id);
  SelectTab(displayed_tab);
  base::test::TestFuture<TabSelectionOutcome> created;
  service_->CreateSplit(view_->viewport_id(), TabTarget(proposed_split_tab),
                        created.GetCallback());
  ASSERT_EQ(created.Get(), TabSelectionOutcome::kSelected);
  ASSERT_NE(ExpectSplit(space_id, displayed_tab, proposed_split_tab,
                        displayed_tab, host),
            nullptr);

  // Extensions cannot build a multi-selection on a host: the tab-list
  // gateway (tabs.highlight's mutation path) refuses it and changes nothing.
  TabStripModel *model = host->tab_strip_model();
  TabListInterface *tab_list = TabListInterface::From(host);
  ASSERT_NE(tab_list, nullptr);
  const int active_index = model->active_index();
  ASSERT_NE(active_index, TabStripModel::kNoTab);
  std::set<tabs::TabHandle> highlighted;
  for (tabs::TabInterface *tab : tab_list->GetAllTabs()) {
    highlighted.insert(tab->GetHandle());
  }
  const ui::ListSelectionModel before_refusal =
      model->selection_model().GetListSelectionModel();
  tab_list->HighlightTabs(model->GetTabAtIndex(active_index)->GetHandle(),
                          highlighted);
  ASSERT_EQ(model->selection_model().GetListSelectionModel(), before_refusal);

  // The rollback must still restore any host selection exactly, so build a
  // nontrivial one directly on the model.
  ui::ListSelectionModel multi_selection;
  for (int index = 0; index < model->count(); ++index) {
    multi_selection.AddIndexToSelection(static_cast<size_t>(index));
  }
  multi_selection.set_active(static_cast<size_t>(active_index));
  multi_selection.set_anchor(static_cast<size_t>(active_index));
  model->SetSelectionFromModel(multi_selection);
  const ui::ListSelectionModel selection_receipt =
      model->selection_model().GetListSelectionModel();
  ASSERT_EQ(selection_receipt.size(), 3u);
  ASSERT_EQ(selection_receipt.active(), static_cast<size_t>(active_index));
  ASSERT_EQ(selection_receipt.anchor(), static_cast<size_t>(active_index));

  service_->FailNextReplaceForTesting();
  base::test::TestFuture<TabSelectionOutcome> closed;
  service_->CloseSplit(view_->viewport_id(), TabTarget(displayed_tab),
                       closed.GetCallback());
  EXPECT_EQ(closed.Get(), TabSelectionOutcome::kPresentationFailed);

  const ui::ListSelectionModel &after =
      model->selection_model().GetListSelectionModel();
  EXPECT_EQ(after, selection_receipt)
      << "before: " << selection_receipt.ToString()
      << " after: " << after.ToString();
  EXPECT_NE(ExpectSplit(space_id, displayed_tab, proposed_split_tab,
                        displayed_tab, host),
            nullptr);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ClaimedOnlyHostTabLeavesSecondViewportOnLanding) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string only_tab = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(only_tab);

  Browser *second_browser =
      BrowserForInterface(CreateBrowser(browser()->GetProfile()));
  ASSERT_NE(second_browser, nullptr);
  BrowserView *second_browser_view =
      BrowserView::GetBrowserViewForBrowser(second_browser);
  auto *second_view =
      second_browser_view
          ? views::AsViewClass<TangentBrowserView>(second_browser_view)
          : nullptr;
  ASSERT_NE(second_view, nullptr);
  if (second_view->viewport_id().empty()) {
    second_view->InitializeWorkspaceViewportForTesting();
  }
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(second_view->viewport_id(), space_id,
                        selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);

  const ViewportRecord *second_record =
      service_->state().FindViewport(ViewportId(second_view->viewport_id()));
  ASSERT_NE(second_record, nullptr);
  EXPECT_FALSE(second_record->displayed);
  EXPECT_EQ(host->tab_strip_model()->count(), 1);
  EXPECT_EQ(second_view->transplant_controller()->pane_count(), 0u);
  EXPECT_EQ(second_view->ProjectCommittedSurfaceForTesting(),
            TangentBrowserView::CommittedSurface::kLanding);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ExtensionMoveCurrentWithoutCommittedSpaceNeverFallsThroughToStock) {
  const std::string foreground_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string background_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *foreground_host = AddBoundSpace(foreground_space);
  Browser *background_host = AddBoundSpace(background_space);
  ASSERT_NE(foreground_host, nullptr);
  ASSERT_NE(background_host, nullptr);
  const std::string background_tab =
      AddTab(background_host, /*foreground=*/true);
  SelectSpace(foreground_space);
  base::RunLoop().RunUntilIdle();

  // Removing only the committed foreground space leaves a visible Landing
  // viewport with no logical current window while the background space and
  // its authoritative host remain live.
  base::test::TestFuture<Status> removed;
  service_->RemoveSpace(foreground_space, removed.GetCallback());
  ASSERT_EQ(removed.Get(), Status::kOk);
  ASSERT_FALSE(Record()->committed_space_id);
  ASSERT_TRUE(TangentExtensionApi::Present(view_->viewport_id()));

  content::WebContents *background_contents =
      TangentTabId::FindInModel(background_host->tab_strip_model(),
                                base::Uuid::ParseLowercase(background_tab));
  ASSERT_NE(background_contents, nullptr);
  const int extension_tab_id =
      TangentExtensionApi::LogicalTabId(background_contents);
  ASSERT_GT(extension_tab_id, 0);

  scoped_refptr<extensions::TabsMoveFunction> move =
      NewExtensionFunction<extensions::TabsMoveFunction>();
  const std::string error =
      extensions::api_test_utils::RunFunctionAndReturnError(
          move.get(),
          base::StringPrintf("[%d,{\"windowId\":%d,\"index\":0}]",
                             extension_tab_id,
                             extension_misc::kCurrentWindowId),
          browser()->GetProfile());
  EXPECT_FALSE(error.empty());

  // A recognized logical id must produce an explicit Tangent failure. Falling
  // through lets stock code eject it into the Landing viewport's physical
  // TabStripModel, violating one-space/one-host ownership.
  EXPECT_EQ(
      TangentTabId::FindInModel(background_host->tab_strip_model(),
                                base::Uuid::ParseLowercase(background_tab)),
      background_contents);
  EXPECT_EQ(
      browser()->tab_strip_model()->GetIndexOfWebContents(background_contents),
      TabStripModel::kNoTab);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ExtensionCrossSpaceMoveUsesCoordinatorAndRejectsDisplayedTabAtomically) {
  const std::string source_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string target_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *source_host = AddBoundSpace(source_space);
  Browser *target_host = AddBoundSpace(target_space);
  ASSERT_NE(source_host, nullptr);
  ASSERT_NE(target_host, nullptr);
  const std::string active_tab = AddTab(source_host, /*foreground=*/true);
  const std::string displayed_tab = AddTab(source_host, /*foreground=*/false);
  const std::string target_tab = AddTab(target_host, /*foreground=*/true);
  SelectSpace(source_space);
  SelectTab(active_tab);

  Browser *second_browser =
      BrowserForInterface(CreateBrowser(browser()->GetProfile()));
  BrowserView *second_browser_view =
      BrowserView::GetBrowserViewForBrowser(second_browser);
  auto *second_view =
      second_browser_view
          ? views::AsViewClass<TangentBrowserView>(second_browser_view)
          : nullptr;
  ASSERT_NE(second_view, nullptr);
  if (second_view->viewport_id().empty()) {
    second_view->InitializeWorkspaceViewportForTesting();
  }
  base::test::TestFuture<SelectionOutcome> second_selected;
  service_->SelectSpace(second_view->viewport_id(), source_space,
                        second_selected.GetCallback());
  ASSERT_EQ(second_selected.Get(), SelectionOutcome::kCommitted);
  ASSERT_EQ(service_->state()
                .FindViewport(ViewportId(second_view->viewport_id()))
                ->active_displayed_tab()
                ->tab_id,
            TabId(displayed_tab));

  base::RunLoop().RunUntilIdle();
  content::WebContents *displayed_contents =
      TangentTabId::FindInModel(source_host->tab_strip_model(),
                                base::Uuid::ParseLowercase(displayed_tab));
  content::WebContents *target_contents = TangentTabId::FindInModel(
      target_host->tab_strip_model(), base::Uuid::ParseLowercase(target_tab));
  ASSERT_NE(displayed_contents, nullptr);
  ASSERT_NE(target_contents, nullptr);
  const int extension_tab_id =
      TangentExtensionApi::LogicalTabId(displayed_contents);
  const int target_window_id =
      TangentExtensionApi::LogicalWindowId(target_contents);
  ASSERT_GT(extension_tab_id, 0);
  ASSERT_GT(target_window_id, 0);

  const std::optional<bool> moved =
      TangentExtensionApi::MoveWithinLogicalWindow(
          extension_tab_id, browser()->GetProfile(),
          /*include_incognito=*/false, target_window_id,
          /*requested_index=*/-1);
  ASSERT_TRUE(moved.has_value());
  EXPECT_FALSE(*moved);

  // Rejection is a complete old-state outcome: no host move, no stale claim,
  // and no native reattachment occurs behind either viewport's authority.
  EXPECT_NE(
      TangentTabId::FindInModel(source_host->tab_strip_model(),
                                base::Uuid::ParseLowercase(displayed_tab)),
      nullptr);
  EXPECT_EQ(
      TangentTabId::FindInModel(target_host->tab_strip_model(),
                                base::Uuid::ParseLowercase(displayed_tab)),
      nullptr);
  ASSERT_EQ(service_->state()
                .FindViewport(ViewportId(second_view->viewport_id()))
                ->active_displayed_tab()
                ->tab_id,
            TabId(displayed_tab));
  ExpectSystemInvariants();
}

}  // namespace tangent::presentation_test
