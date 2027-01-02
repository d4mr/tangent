// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

#include <algorithm>

#include "base/memory/raw_ptr_exclusion.h"
#include "base/strings/strcat.h"
#include "base/strings/stringprintf.h"
#include "base/strings/sys_string_conversions.h"
#include "base/task/current_thread.h"
#include "base/task/sequenced_task_runner.h"
#include "base/task/task_observer.h"
#include "base/timer/timer.h"
#include "content/public/browser/render_widget_host.h"
#include "tangent/browser/tabs/peek_navigation.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/ui/views/tangent_frame_clock.h"
#include "third_party/blink/public/common/input/web_mouse_event.h"
#include "ui/gfx/geometry/point_conversions.h"

namespace tangent::presentation_test {

// Building the spare holds the UI thread for several frames, so it waits for
// the windows to rest: before, it was built 0.7 s after a Peek whatever moved.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SparePeekHostWaitsWhileAWindowMoves) {
  Profile* profile = browser()->GetProfile();
  TangentPresenterManager* manager = TangentPresenterManager::GetInstance();
  if (manager->SparePeekHostFor(profile)) {
    manager->DropSparePeekHost(ProfileRuntimeKey(profile));
  }
  ASSERT_EQ(manager->SparePeekHostFor(profile), nullptr);

  TangentFrameClock clock(
      base::BindRepeating([] { return display::kInvalidDisplayId; }),
      base::BindRepeating([] {
        return TangentFrameClock::TickResult{.wants_next_vsync = true};
      }));
  clock.Start();
  clock.RequestFrame();
  ASSERT_TRUE(TangentFrameClock::AnyRunning());
  manager->ScheduleSparePeekHost(profile);
  base::RunLoop moving;
  base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE, moving.QuitClosure(), base::Seconds(2));
  moving.Run();
  EXPECT_EQ(manager->SparePeekHostFor(profile), nullptr)
      << "built while a window was drawing";

  clock.Stop();
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return manager->SparePeekHostFor(profile) != nullptr; }));
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SparePeekHostIsAdoptedExactlyOnceThenBuiltFresh) {
  Profile *profile = browser()->GetProfile();
  ASSERT_NE(profile, nullptr);
  TangentPresenterManager *manager = TangentPresenterManager::GetInstance();

  // Arming is idempotent and produces a complete, UNBOUND kPeek host: one blank
  // tab, no registry entry, no binding. The invariant checker accepts exactly
  // that shape.
  Browser *spare = manager->ArmSparePeekHost(profile);
  ASSERT_NE(spare, nullptr);
  EXPECT_EQ(manager->SparePeekHostFor(profile), spare);
  EXPECT_EQ(manager->ArmSparePeekHost(profile), spare)
      << "a second arm must not build a second spare";
  const InternalBrowserInfo *unbound =
      GetInternalBrowserInfo(spare->GetSessionID().id());
  ASSERT_NE(unbound, nullptr);
  EXPECT_EQ(unbound->role, InternalBrowserRole::kPeek);
  EXPECT_FALSE(unbound->peek_bound());
  EXPECT_EQ(spare->tab_strip_model()->count(), 1);
  EXPECT_EQ(manager->PeekHostFor(spare), std::nullopt)
      << "a spare is nobody's Peek host";
  ExpectSystemInvariants();

  // The first creation adopts the spare: same Browser, bound through the
  // registry's one-way gateway, slot emptied, tab resolvable.
  const workspace::ProfileScopedAnchor anchor{
      workspace::ProfileKey(ProfileRuntimeKey(profile)),
      workspace::TabId(base::Uuid::GenerateRandomV4().AsLowercaseString())};
  const std::optional<TangentPresenterManager::RegisteredPeekHost> first =
      manager->CreatePeekBrowser(profile, anchor, /*generation=*/41);
  ASSERT_TRUE(first);
  EXPECT_EQ(first->browser, spare) << "the click must adopt the spare";
  const InternalBrowserInfo *bound =
      GetInternalBrowserInfo(spare->GetSessionID().id());
  ASSERT_NE(bound, nullptr);
  EXPECT_EQ(bound->peek_anchor_tab_id, anchor.anchor_tab_id.value());
  EXPECT_EQ(bound->peek_generation, 41u);
  EXPECT_EQ(manager->SparePeekHostFor(profile), nullptr)
      << "an adopted spare leaves the slot empty";
  EXPECT_NE(TangentTabId::FindInModel(spare->tab_strip_model(),
                                      first->peek_tab_id),
            nullptr);
  EXPECT_EQ(spare->tab_strip_model()->count(), 1);
  const std::optional<TangentPresenterManager::PeekHostBinding> binding =
      manager->PeekHostFor(spare);
  ASSERT_TRUE(binding);
  EXPECT_EQ(binding->handle, first->handle);
  EXPECT_EQ(binding->anchor, anchor);
  EXPECT_EQ(binding->generation, 41u);

  // No spare in the slot: the next host is built on the spot and is never
  // the adopted one.
  const workspace::ProfileScopedAnchor other{
      workspace::ProfileKey(ProfileRuntimeKey(profile)),
      workspace::TabId(base::Uuid::GenerateRandomV4().AsLowercaseString())};
  const std::optional<TangentPresenterManager::RegisteredPeekHost> second =
      manager->CreatePeekBrowser(profile, other, /*generation=*/42);
  ASSERT_TRUE(second);
  EXPECT_NE(second->browser, first->browser);
  const InternalBrowserInfo *fresh =
      GetInternalBrowserInfo(second->browser->GetSessionID().id());
  ASSERT_NE(fresh, nullptr);
  EXPECT_EQ(fresh->peek_generation, 42u);
  EXPECT_EQ(second->browser->tab_strip_model()->count(), 1);

  // A spare that dies externally leaves the slot empty, so nothing can adopt
  // a dead host; DropSparePeekHost closes a live one on purpose.
  //
  // Building `second` scheduled the next spare kSpareArmDelay out. Let that
  // arm land first: otherwise it fires while the close below is in flight
  // (a close takes ~0.5 s, longer under parallel test load) and refills the
  // slot, which is correct product behaviour but not what this checks.
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return manager->SparePeekHostFor(profile) != nullptr; }));
  Browser *doomed = manager->ArmSparePeekHost(profile);
  ASSERT_NE(doomed, nullptr);
  ASSERT_EQ(manager->SparePeekHostFor(profile), doomed);
  doomed->GetWindow()->Close();
  ui_test_utils::WaitForBrowserToClose(doomed);
  EXPECT_EQ(manager->SparePeekHostFor(profile), nullptr);
  Browser *dropped = manager->ArmSparePeekHost(profile);
  ASSERT_NE(dropped, nullptr);
  manager->DropSparePeekHost(ProfileRuntimeKey(profile));
  EXPECT_EQ(manager->SparePeekHostFor(profile), nullptr);
  ui_test_utils::WaitForBrowserToClose(dropped);

  manager->RetirePeekHost(first->handle);
  manager->RetirePeekHost(second->handle);
  base::RunLoop().RunUntilIdle();
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPeekNavigationBrowserTest,
                       FavoriteMenuReplacesPinnedUrlAndKeepsTheLiveTab) {
  const auto space = base::Uuid::GenerateRandomV4();
  const auto space_id = space.AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_TRUE(host);
  const GURL original = embedded_test_server()->GetURL("anchor.test", "/anchor");
  const GURL current = embedded_test_server()->GetURL("anchor.test", "/current");
  const auto tab = AddTab(host, true, original);
  auto *contents = host->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(content::WaitForLoadStop(contents));
  SelectSpace(space_id);
  SelectTab(tab);
  auto *bridge = TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  const auto saved = bridge->AddRow(space, "Test space", original, u"Favorite",
                                    std::nullopt, base::Uuid::ParseLowercase(tab));
  ASSERT_TRUE(saved);
  const auto target = SavedTarget(space_id, saved->AsLowercaseString());
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(target, tab, true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  SelectTab(tab);
  ASSERT_TRUE(content::NavigateToURL(contents, current));

  TangentContextMenus menus(*view_);
  auto menu = menus.BuildSavedTabMenu(target);
  ASSERT_TRUE(menu);
  std::vector<std::u16string> labels;
  ui::MenuModel *edit = nullptr;
  for (size_t i = 0; i < menu->GetItemCount(); ++i) {
    if (menu->GetTypeAt(i) == ui::MenuModel::TYPE_SEPARATOR) {
      continue;
    }
    labels.push_back(menu->GetLabelAt(i));
    if (labels.back() == u"Edit Pinned Page") {
      edit = menu->GetSubmenuModelAt(i);
    }
  }
  EXPECT_THAT(labels, testing::ElementsAre(
      u"Copy Link", u"Share", u"Change Icon…", u"Rename…", u"Mute",
      u"Customize Page…", u"Edit Pinned Page", u"Add Split View",
      u"Duplicate", u"Move to", u"Close Tab", u"Remove Favorite"));
  ASSERT_TRUE(edit);
  ASSERT_GE(edit->GetItemCount(), 2u);
  EXPECT_EQ(edit->GetLabelAt(0), u"Replace Pinned URL with Current");
  EXPECT_EQ(edit->GetLabelAt(1), u"Edit…");
  ASSERT_TRUE(edit->IsEnabledAt(0));
  edit->ActivatedAt(0);
  const auto updated = bridge->RowForSavedId(space, *saved);
  ASSERT_TRUE(updated);
  EXPECT_TRUE(updated->is_favorite);
  EXPECT_EQ(updated->url, current);
  EXPECT_EQ(updated->tab_id.AsLowercaseString(), tab);
  EXPECT_EQ(service_->DisplayedContents(view_->viewport_id()), contents);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentPeekNavigationBrowserTest,
    RendererCrossSiteClickOpensLivePeekWithoutNavigatingFavoriteAndDismisses) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  const GURL anchor_url =
      embedded_test_server()->GetURL("anchor.test", "/anchor");
  const std::string anchor_tab =
      AddTab(space_host, /*foreground=*/true, anchor_url);
  content::WebContents *anchor_contents = TangentTabId::FindInModel(
      space_host->tab_strip_model(), base::Uuid::ParseLowercase(anchor_tab));
  ASSERT_NE(anchor_contents, nullptr);
  ASSERT_TRUE(content::NavigateToURL(anchor_contents, anchor_url));
  SelectSpace(space_id);
  SelectTab(anchor_tab);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid anchor_uuid = base::Uuid::ParseLowercase(anchor_tab);
  const base::Uuid saved_id =
      bridge
          ->AddRow(space_uuid, "Trigger space", anchor_url, u"Trigger anchor",
                   std::nullopt, anchor_uuid)
          .value();
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id.AsLowercaseString()),
                        anchor_tab, /*favorite=*/true,
                        favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  SelectTab(anchor_tab);
  ASSERT_EQ(anchor_contents->GetLastCommittedURL(), anchor_url);
  const int original_count = space_host->tab_strip_model()->count();
  for (bool blank : {false, true}) {
    const GURL destination_url = embedded_test_server()->GetURL(
        blank ? "anchor.test" : "destination.test", "/peek");
    ASSERT_TRUE(content::ExecJs(
        anchor_contents,
        content::JsReplace("var link = document.getElementById('peek-link');"
                           "link.target = $1; link.href = $2;",
                           blank ? "_blank" : "_self", destination_url)));

    // The click must land on a laid-out, hittable element. Without this wait the
    // test is order-dependent: after a heavy preceding test the synthesized click
    // can fire before first layout, hit nothing, and produce no navigation at all
    // -- the trigger is then never classified and the RunUntil below times out
    // looking like a product failure.
    ASSERT_TRUE(base::test::RunUntil([&] {
      return content::EvalJs(anchor_contents,
                             "(() => { const r = document.getElementById("
                             "'peek-link').getBoundingClientRect();"
                             " return r.width > 0 && r.height > 0; })()")
          .ExtractBool();
    }));
    content::SimulateMouseClickOrTapElementWithId(anchor_contents, "peek-link");
    ASSERT_TRUE(base::test::RunUntil([&] {
      const workspace::WorkspaceSnapshot snapshot = service_->CatalogSnapshot();
      return snapshot.peeks.size() == 1u &&
             snapshot.peeks.front().phase == workspace::PeekPhase::kLive;
    }));

    const workspace::PeekRecord live = service_->CatalogSnapshot().peeks.front();
    EXPECT_EQ(anchor_contents->GetLastCommittedURL(), anchor_url)
        << "the intercepted renderer click must not mutate the favourite";
    Browser *peek_host =
        TangentPresenterManager::GetInstance()->ResolvePeekHost(live.peek_host_incarnation);
    ASSERT_NE(peek_host, nullptr);
    ASSERT_EQ(GetInternalBrowserRole(peek_host->GetSessionID().id()),
              InternalBrowserRole::kPeek);
    content::WebContents *peek_contents = TangentTabId::FindInModel(
        peek_host->tab_strip_model(),
        base::Uuid::ParseLowercase(live.peek_tab_id.value()));
    ASSERT_NE(peek_contents, nullptr);
    EXPECT_EQ(peek_contents->GetLastCommittedURL(), destination_url);

    const std::optional<workspace::PeekPlacement> placement =
        service_->state().PlacementForPeek(live.anchor);
    ASSERT_TRUE(placement);
    base::test::TestFuture<workspace::PeekCommandOutcome> dismissed;
    service_->DismissPeek(
        workspace::PeekCommandTarget{
            placement->viewport_id, live.anchor.profile_key,
            live.anchor.anchor_tab_id, live.generation, live.peek_tab_id},
        dismissed.GetCallback());
    ASSERT_EQ(dismissed.Get(), workspace::PeekCommandOutcome::kCommitted);
    EXPECT_TRUE(service_->CatalogSnapshot().peeks.empty());
    EXPECT_EQ(TangentPresenterManager::GetInstance()->ResolvePeekHost(
                  live.peek_host_incarnation),
              nullptr);
    EXPECT_EQ(space_host->tab_strip_model()->count(), original_count);
    EXPECT_EQ(service_->DisplayedContents(view_->viewport_id()), anchor_contents);
    ExpectSystemInvariants();
  }

  // Give another window of this profile the most recent focus. A lookup by
  // profile would put the background tab in that window's space.
  const auto other_space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *other_host = AddBoundSpace(other_space);
  ASSERT_TRUE(other_host);
  auto *other = AddViewport();
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(other->viewport_id(), other_space, selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  base::test::TestFuture<Status> focused;
  service_->SetFocusedViewport(other->viewport_id(), focused.GetCallback());
  ASSERT_EQ(focused.Get(), Status::kOk);
  const int other_count = other_host->tab_strip_model()->count();

  // Command-click goes through Chromium's OpenURLFromTab even for _blank.
  // The favorite's physical host must never receive the new tab.
  auto *model = space_host->tab_strip_model();
  for (bool blank : {false, true}) {
    const GURL background = embedded_test_server()->GetURL(
        blank ? "anchor.test" : "destination.test", blank ? "/blank" : "/bg");
    ASSERT_TRUE(content::ExecJs(
        anchor_contents,
        content::JsReplace("link.target = $1; link.href = $2;",
                           blank ? "_blank" : "_self", background)));
    const int before = model->count();
    auto *active = model->GetActiveWebContents();
    content::TestNavigationObserver opened(background);
    opened.StartWatchingNewWebContents();
    content::SimulateMouseClickAt(
        anchor_contents, blink::WebInputEvent::kMetaKey,
        blink::WebMouseEvent::Button::kLeft,
        gfx::ToRoundedPoint(content::GetCenterCoordinatesOfElementWithId(
            anchor_contents, "peek-link")));
    opened.Wait();
    ASSERT_TRUE(opened.last_navigation_succeeded());
    EXPECT_EQ(other_host->tab_strip_model()->count(), other_count);
    ASSERT_EQ(model->count(), before + 1);
    EXPECT_EQ(model->GetWebContentsAt(before)->GetLastCommittedURL(), background);
    if (active) {
      EXPECT_EQ(model->GetActiveWebContents(), active);
    }
    EXPECT_TRUE(service_->CatalogSnapshot().peeks.empty());
    EXPECT_EQ(anchor_contents->GetLastCommittedURL(), anchor_url);
    EXPECT_EQ(service_->DisplayedContents(view_->viewport_id()), anchor_contents);
    ExpectSystemInvariants();
  }

  const workspace::ViewportId id(view_->viewport_id());
  const GURL foreground = embedded_test_server()->GetURL("anchor.test", "/fg");
  service_->OpenFavoriteFallthroughTab(id, foreground, true);
  ASSERT_EQ(model->count(), original_count + 3);
  EXPECT_EQ(service_->DisplayedContents(view_->viewport_id()),
            model->GetWebContentsAt(original_count + 2));
  ExpectSystemInvariants();
}

// Both panes of a split are displayed, including the one that is not the
// host's active tab; a tab in the same host that no pane shows is not.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DiscardProtectionCoversEverySplitPane) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string first_tab = AddTab(host, /*foreground=*/true);
  const std::string second_tab = AddTab(host, /*foreground=*/false);
  const std::string idle_tab = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(first_tab);

  base::test::TestFuture<TabSelectionOutcome> split_result;
  service_->CreateSplit(view_->viewport_id(), TabTarget(second_tab),
                        split_result.GetCallback());
  ASSERT_EQ(split_result.Get(), TabSelectionOutcome::kSelected);

  const auto contents_of = [&](const std::string &tab) {
    return TangentTabId::FindInModel(host->tab_strip_model(),
                                     base::Uuid::ParseLowercase(tab));
  };
  EXPECT_TRUE(service_->IsTabDisplayedInAnyViewport(contents_of(first_tab)));
  EXPECT_TRUE(service_->IsTabDisplayedInAnyViewport(contents_of(second_tab)));
  EXPECT_FALSE(service_->IsTabDisplayedInAnyViewport(contents_of(idle_tab)));
  EXPECT_EQ(DiscardProtectionFor(contents_of(second_tab)),
            DiscardProtection::kDisplayed);
  EXPECT_EQ(DiscardProtectionFor(contents_of(idle_tab)),
            DiscardProtection::kUndisplayedHostTab);
  ExpectSystemInvariants();
}

// "Open in Split View" offers exactly what the gateway would accept.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SplitMenuEligibilityMatchesTheGateway) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string first_tab = AddTab(host, /*foreground=*/true);
  const std::string second_tab = AddTab(host, /*foreground=*/false);
  const std::string third_tab = AddTab(host, /*foreground=*/false);
  const std::string other_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *other_host = AddBoundSpace(other_space_id);
  ASSERT_NE(other_host, nullptr);
  const std::string other_space_tab = AddTab(other_host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(first_tab);

  const std::string viewport = view_->viewport_id();
  EXPECT_TRUE(service_->CanCreateSplit(viewport, TabTarget(second_tab)));
  // The tab on screen cannot split with itself, and a tab of another space
  // cannot join this one.
  EXPECT_FALSE(service_->CanCreateSplit(viewport, TabTarget(first_tab)));
  EXPECT_FALSE(service_->CanCreateSplit(viewport, TabTarget(other_space_tab)));

  base::test::TestFuture<TabSelectionOutcome> split_result;
  service_->CreateSplit(viewport, TabTarget(second_tab),
                        split_result.GetCallback());
  ASSERT_EQ(split_result.Get(), TabSelectionOutcome::kSelected);
  // Already split: nothing more can join.
  EXPECT_FALSE(service_->CanCreateSplit(viewport, TabTarget(third_tab)));
  ExpectSystemInvariants();
}

class TangentWorkspaceReplacementDiscardTest
    : public TangentWorkspacePresentationTest {
 public:
  TangentWorkspaceReplacementDiscardTest() {
    scoped_feature_list_.InitAndDisableFeature(features::kWebContentsDiscard);
  }

 private:
  base::test::ScopedFeatureList scoped_feature_list_;
};

// A discard of the Peek's page replaces its contents and must not read as the
// resource being lost: the logical Peek survives with its identity.
IN_PROC_BROWSER_TEST_F(TangentWorkspaceReplacementDiscardTest,
                       PeekSurvivesDiscardOfItsContents) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  const GURL anchor_url("http://anchor.example/");
  const std::string anchor_tab =
      AddTab(space_host, /*foreground=*/true, anchor_url);
  content::WebContents *anchor_contents = TangentTabId::FindInModel(
      space_host->tab_strip_model(), base::Uuid::ParseLowercase(anchor_tab));
  ASSERT_NE(anchor_contents, nullptr);
  content::NavigateToURLBlockUntilNavigationsComplete(anchor_contents,
                                                      anchor_url, 1);
  SelectSpace(space_id);
  SelectTab(anchor_tab);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  const base::Uuid saved_id =
      bridge
          ->AddRow(base::Uuid::ParseLowercase(space_id), "Test space",
                   anchor_url, u"Peek anchor", std::nullopt,
                   base::Uuid::ParseLowercase(anchor_tab))
          .value();
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id.AsLowercaseString()),
                        anchor_tab, /*favorite=*/true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  SelectTab(anchor_tab);

  workspace::PeekOpenIntent intent;
  intent.source_viewport_id = workspace::ViewportId(view_->viewport_id());
  intent.profile_key = workspace::ProfileKey(profile_key_);
  intent.anchor_saved_id = workspace::SavedId(saved_id.AsLowercaseString());
  intent.anchor_tab_id = workspace::TabId(anchor_tab);
  intent.trigger.favorite_row_url = anchor_url;
  intent.trigger.source_last_committed_url =
      anchor_contents->GetLastCommittedURL();
  intent.trigger.destination_url = GURL("http://offsite.example/");
  intent.trigger.disposition = ui::mojom::WindowOpenDisposition::kCurrentTab;
  intent.trigger.source_is_primary_main_frame = true;
  intent.trigger.source_is_exact_displayed_favorite = true;
  intent.trigger.renderer_initiated = true;
  intent.trigger.initiated_by_link_click = true;
  intent.trigger.has_transient_user_activation = true;
  base::test::TestFuture<workspace::PeekOpenOutcome> opened;
  service_->OpenPeek(std::move(intent), opened.GetCallback());
  ASSERT_EQ(opened.Get(), workspace::PeekOpenOutcome::kOpened);
  const workspace::PeekRecord opening =
      service_->CatalogSnapshot().peeks.front();
  service_->CompletePeekOpening(opening.target(),
                                PeekResponseDecision::kCommitLive);
  Browser *peek_host = TangentPresenterManager::GetInstance()->ResolvePeekHost(
      opening.peek_host_incarnation);
  ASSERT_NE(peek_host, nullptr);
  const base::Uuid peek_uuid =
      base::Uuid::ParseLowercase(opening.peek_tab_id.value());
  content::WebContents *peek_contents =
      TangentTabId::FindInModel(peek_host->tab_strip_model(), peek_uuid);
  ASSERT_NE(peek_contents, nullptr);
  EXPECT_TRUE(service_->IsTabDisplayedInAnyViewport(peek_contents));
  EXPECT_EQ(DiscardProtectionFor(peek_contents), DiscardProtection::kDisplayed);

  // Chromium's FinishDiscard, in its order.
  std::unique_ptr<content::WebContents> replacement =
      content::WebContents::Create(
          content::WebContents::CreateParams(browser()->GetProfile()));
  content::WebContents *replacement_ptr = replacement.get();
  peek_contents->AboutToBeDiscarded(replacement_ptr);
  replacement_ptr->GetController().CopyStateFrom(&peek_contents->GetController(),
                                                 /*needs_reload=*/false);
  replacement_ptr->SetWasDiscarded(true);
  std::unique_ptr<content::WebContents> old_contents =
      peek_host->tab_strip_model()->DiscardWebContents(peek_contents,
                                                       std::move(replacement));
  old_contents.reset();
  base::RunLoop().RunUntilIdle();

  const workspace::PeekRecord *live =
      service_->state().FindPeek(opening.target());
  ASSERT_NE(live, nullptr);
  EXPECT_EQ(live->phase, workspace::PeekPhase::kLive);
  EXPECT_EQ(TangentTabId::FindInModel(peek_host->tab_strip_model(), peek_uuid),
            replacement_ptr);
  ExpectSystemInvariants();
}

// The badge's favicon and loading facts come from the Peek WebContents, which
// no ordinary projection trigger watches: the Peek host has no view, and the
// anchor row's own BookmarkModel/WorkspaceState authorities do not change when
// the preview loads or gets an icon. Without a Peek contents observer the
// badge silently keeps whatever it was pushed with. This asserts the refresh
// happens with NO manual SyncSavedTabsToGpui and no workspace commit.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       PeekPageFactChangeRefreshesBadgesWithNoManualSync) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  const GURL anchor_url("http://anchor.example/");
  const std::string anchor_tab =
      AddTab(space_host, /*foreground=*/true, anchor_url);
  content::WebContents *anchor_contents = TangentTabId::FindInModel(
      space_host->tab_strip_model(), base::Uuid::ParseLowercase(anchor_tab));
  ASSERT_NE(anchor_contents, nullptr);
  // This fixture has no test server, so the load fails DNS and commits an
  // error page -- AT the requested URL. That is what the trigger's SiteKey
  // needs; NavigateToURL reports the error page as failure, so it must not
  // gate the commit.
  content::NavigateToURLBlockUntilNavigationsComplete(anchor_contents,
                                                      anchor_url, 1);
  ASSERT_EQ(anchor_contents->GetLastCommittedURL(), anchor_url);
  SelectSpace(space_id);
  SelectTab(anchor_tab);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid anchor_uuid = base::Uuid::ParseLowercase(anchor_tab);
  const base::Uuid saved_id =
      bridge
          ->AddRow(space_uuid, "Test space", anchor_url, u"Peek anchor",
                   std::nullopt, anchor_uuid)
          .value();
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id.AsLowercaseString()),
                        anchor_tab, /*favorite=*/true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  SelectTab(anchor_tab);

  workspace::PeekOpenIntent intent;
  intent.source_viewport_id = workspace::ViewportId(view_->viewport_id());
  intent.profile_key = workspace::ProfileKey(profile_key_);
  intent.anchor_saved_id = workspace::SavedId(saved_id.AsLowercaseString());
  intent.anchor_tab_id = workspace::TabId(anchor_tab);
  intent.trigger.favorite_row_url = anchor_url;
  intent.trigger.source_last_committed_url =
      anchor_contents->GetLastCommittedURL();
  intent.trigger.destination_url = GURL("http://offsite.example/");
  intent.trigger.disposition = ui::mojom::WindowOpenDisposition::kCurrentTab;
  intent.trigger.source_is_primary_main_frame = true;
  intent.trigger.source_is_exact_displayed_favorite = true;
  intent.trigger.renderer_initiated = true;
  intent.trigger.initiated_by_link_click = true;
  intent.trigger.has_transient_user_activation = true;
  base::test::TestFuture<workspace::PeekOpenOutcome> opened;
  service_->OpenPeek(std::move(intent), opened.GetCallback());
  ASSERT_EQ(opened.Get(), workspace::PeekOpenOutcome::kOpened);

  const workspace::WorkspaceSnapshot snapshot = service_->CatalogSnapshot();
  ASSERT_EQ(snapshot.peeks.size(), 1u);
  const workspace::PeekRecord opening = snapshot.peeks.front();
  service_->CompletePeekOpening(opening.target(),
                                PeekResponseDecision::kCommitLive);
  const workspace::PeekRecord *live = service_->state().FindPeek(
      opening.target());
  ASSERT_NE(live, nullptr);
  ASSERT_EQ(live->phase, workspace::PeekPhase::kLive);
  Browser *peek_host = TangentPresenterManager::GetInstance()->ResolvePeekHost(
      opening.peek_host_incarnation);
  ASSERT_NE(peek_host, nullptr);
  content::WebContents *peek_contents = TangentTabId::FindInModel(
      peek_host->tab_strip_model(),
      base::Uuid::ParseLowercase(opening.peek_tab_id.value()));
  ASSERT_NE(peek_contents, nullptr);

  // Quiesce so the only thing that can dirty the row projection afterwards is
  // the Peek page change below.
  base::RunLoop().RunUntilIdle();
  int pushes = 0;
  int badged_rows = 0;
  SetSavedTabsPushCallbackForTesting(base::BindRepeating(
      [](int *pushes, int *badged, uintptr_t, const std::vector<GpuiSavedTabInfo> &rows) {
        ++*pushes;
        for (const GpuiSavedTabInfo &row : rows) {
          *badged += row.has_peek ? 1 : 0;
        }
      },
      &pushes, &badged_rows));
  const int baseline = pushes;

  ASSERT_TRUE(content::NavigateToURL(peek_contents, GURL("about:blank#peek")));
  const bool refreshed =
      base::test::RunUntil([&] { return pushes > baseline; });
  SetSavedTabsPushCallbackForTesting({});

  EXPECT_TRUE(refreshed)
      << "a Peek page-fact change must dirty the anchor's row projection; "
         "nothing else can, because the kPeek host has no view";
  EXPECT_GT(badged_rows, 0) << "the refreshed rows must still carry the badge";
  EXPECT_EQ(anchor_contents->GetLastCommittedURL(), anchor_url)
      << "navigating inside the Peek must never move the favourite";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    PeekOpeningIsBadgedButTopologyHiddenAndPromotionCommitsOrdinaryTab) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  // The row URL is the trigger-classification fact; the anchor's committed
  // page only has to exist. This fixture has no test server, so it must not
  // be an unresolvable host -- ValidateAnchor compares the live committed URL
  // against the intent's immutable evidence.
  const GURL anchor_url("http://anchor.example/");
  const std::string anchor_tab =
      AddTab(space_host, /*foreground=*/true, anchor_url);
  content::WebContents *anchor_contents = TangentTabId::FindInModel(
      space_host->tab_strip_model(), base::Uuid::ParseLowercase(anchor_tab));
  ASSERT_NE(anchor_contents, nullptr);
  // This fixture has no test server, so the load fails DNS and commits an
  // error page -- AT the requested URL. That is what the trigger's SiteKey
  // needs; NavigateToURL reports the error page as failure, so it must not
  // gate the commit.
  content::NavigateToURLBlockUntilNavigationsComplete(anchor_contents,
                                                      anchor_url, 1);
  ASSERT_EQ(anchor_contents->GetLastCommittedURL(), anchor_url);
  SelectSpace(space_id);
  SelectTab(anchor_tab);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid anchor_uuid = base::Uuid::ParseLowercase(anchor_tab);
  const base::Uuid saved_id =
      bridge
          ->AddRow(space_uuid, "Test space", anchor_url, u"Peek anchor",
                   std::nullopt, anchor_uuid)
          .value();
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id.AsLowercaseString()),
                        anchor_tab, /*favorite=*/true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  SelectTab(anchor_tab);

  size_t tabs_before = std::numeric_limits<size_t>::max();
  SetTabsPushCallbackForTesting(base::BindRepeating(
      [](size_t *count, size_t pushed) { *count = pushed; }, &tabs_before));
  view_->tabs_projection().SyncTabs();
  SetTabsPushCallbackForTesting({});
  ASSERT_NE(tabs_before, std::numeric_limits<size_t>::max());

  workspace::PeekOpenIntent intent;
  intent.source_viewport_id = workspace::ViewportId(view_->viewport_id());
  intent.profile_key = workspace::ProfileKey(profile_key_);
  intent.anchor_saved_id = workspace::SavedId(saved_id.AsLowercaseString());
  intent.anchor_tab_id = workspace::TabId(anchor_tab);
  intent.trigger.favorite_row_url = anchor_url;
  intent.trigger.source_last_committed_url =
      anchor_contents->GetLastCommittedURL();
  intent.trigger.destination_url = GURL("http://offsite.example/");
  intent.trigger.disposition = ui::mojom::WindowOpenDisposition::kCurrentTab;
  intent.trigger.source_is_primary_main_frame = true;
  intent.trigger.source_is_exact_displayed_favorite = true;
  intent.trigger.renderer_initiated = true;
  intent.trigger.initiated_by_link_click = true;
  intent.trigger.has_transient_user_activation = true;
  base::test::TestFuture<workspace::PeekOpenOutcome> opened;
  service_->OpenPeek(std::move(intent), opened.GetCallback());
  ASSERT_EQ(opened.Get(), workspace::PeekOpenOutcome::kOpened);

  const workspace::WorkspaceSnapshot opened_snapshot =
      service_->CatalogSnapshot();
  ASSERT_EQ(opened_snapshot.peeks.size(), 1u);
  const workspace::PeekRecord opening = opened_snapshot.peeks.front();
  Browser *peek_host =
      TangentPresenterManager::GetInstance()->ResolvePeekHost(opening.peek_host_incarnation);
  ASSERT_NE(peek_host, nullptr);
  ASSERT_EQ(GetInternalBrowserRole(peek_host->GetSessionID().id()),
            InternalBrowserRole::kPeek);
  ASSERT_EQ(peek_host->tab_strip_model()->count(), 1);
  content::WebContents *peek_contents = TangentTabId::FindInModel(
      peek_host->tab_strip_model(),
      base::Uuid::ParseLowercase(opening.peek_tab_id.value()));
  ASSERT_NE(peek_contents, nullptr);

  size_t tabs_during_opening = std::numeric_limits<size_t>::max();
  SetTabsPushCallbackForTesting(
      base::BindRepeating([](size_t *count, size_t pushed) { *count = pushed; },
                          &tabs_during_opening));
  view_->tabs_projection().SyncTabs();
  SetTabsPushCallbackForTesting({});
  EXPECT_EQ(tabs_during_opening, tabs_before)
      << "the kPeek tab must not enter generic TabInfo";
  EXPECT_EQ(TangentExtensionApi::LogicalTabId(peek_contents), -1);
  EXPECT_EQ(TangentExtensionApi::LogicalWindowId(peek_contents), -1);

  bool saw_badged_anchor = false;
  bool saw_null_badge_png = false;
  SetSavedTabsPushCallbackForTesting(base::BindRepeating(
      [](bool *saw_badge, bool *saw_null_png,
         uintptr_t, const std::vector<GpuiSavedTabInfo> &rows) {
        for (const GpuiSavedTabInfo &row : rows) {
          if (row.has_peek) {
            *saw_badge = true;
            *saw_null_png |= row.peek_favicon_png.empty();
          }
        }
      },
      &saw_badged_anchor, &saw_null_badge_png));
  view_->tabs_projection().SyncSavedTabs();
  SetSavedTabsPushCallbackForTesting({});
  EXPECT_TRUE(saw_badged_anchor);
  EXPECT_TRUE(saw_null_badge_png)
      << "has_peek=true without favicon bytes is a pushed state";

  service_->CompletePeekOpening(opening.target(),
                                PeekResponseDecision::kCommitLive);
  const workspace::PeekRecord *live =
      service_->state().FindPeek(opening.target());
  ASSERT_NE(live, nullptr);
  ASSERT_EQ(live->phase, workspace::PeekPhase::kLive);
  const std::optional<workspace::PeekPlacement> placement =
      service_->state().PlacementForPeek(live->anchor);
  ASSERT_TRUE(placement);

  base::test::TestFuture<workspace::PeekCommandOutcome> promoted;
  service_->PromotePeek(
      workspace::PeekCommandTarget{
          placement->viewport_id, live->anchor.profile_key,
          live->anchor.anchor_tab_id, live->generation, live->peek_tab_id},
      promoted.GetCallback());
  ASSERT_EQ(promoted.Get(), workspace::PeekCommandOutcome::kCommitted);
  EXPECT_EQ(service_->state().FindPeek(opening.target()), nullptr);
  EXPECT_NE(TangentTabId::FindInModel(
                space_host->tab_strip_model(),
                base::Uuid::ParseLowercase(opening.peek_tab_id.value())),
            nullptr);
  ASSERT_TRUE(Record()->active_displayed_tab());
  EXPECT_EQ(Record()->active_displayed_tab()->tab_id, opening.peek_tab_id);
  EXPECT_FALSE(Record()->active_displayed_tab()->is_favorite);
  EXPECT_TRUE(bridge->RowForSavedId(space_uuid, saved_id)->is_favorite);
  base::RunLoop().RunUntilIdle();
  ExpectSystemInvariants();
}

// A Today reorder names the tab it lands in front of and the host resolves it
// in its own model when the event runs. A raw model index would land the drop
// on another tab whenever an extension inserted one in between, or a neighbour
// closed.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       TabReorderResolvesItsAnchorWhenItRuns) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string a = AddTab(host, /*foreground=*/true);
  const std::string b = AddTab(host, /*foreground=*/false);
  const std::string c = AddTab(host, /*foreground=*/false);
  const std::string d = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);

  TabStripModel *model = host->tab_strip_model();
  std::set<std::string> ours = {a, b, c, d};
  const auto order = [&]() {
    std::vector<std::string> ids;
    for (int i = 0; i < model->count(); ++i) {
      const std::string id =
          TangentTabId::GetOrCreate(model->GetWebContentsAt(i))
              .AsLowercaseString();
      if (ours.contains(id)) {
        ids.push_back(id);
      }
    }
    return ids;
  };
  const auto reorder = [&](const std::string &tab, base::Value before) {
    base::DictValue event;
    event.Set("type", "tab_reordered");
    event.Set("target", TabTargetJson(tab));
    event.Set("before_tab_id", std::move(before));
    view_->OnGpuiEvent(EventJson(std::move(event)));
  };

  // Forward: a in front of d.
  reorder(a, base::Value(d));
  EXPECT_EQ(order(), (std::vector<std::string>{b, c, a, d}));

  // Another writer inserts a tab at the front before the next drop runs. The
  // drop asked for "d in front of b", and that is where d lands.
  const std::string e = AddTab(host, /*foreground=*/false);
  model->MoveWebContentsAt(model->count() - 1, 0, /*select_after_move=*/false);
  ours.insert(e);
  reorder(d, base::Value(b));
  EXPECT_EQ(order(), (std::vector<std::string>{e, d, b, c, a}));

  // The anchor closes before the drop runs: refused, nothing moves.
  const int c_index = model->GetIndexOfWebContents(TangentTabId::FindInModel(
      model, base::Uuid::ParseLowercase(c)));
  ASSERT_NE(c_index, TabStripModel::kNoTab);
  model->CloseWebContentsAt(c_index, CLOSE_NONE);
  ours.erase(c);
  reorder(a, base::Value(c));
  EXPECT_EQ(order(), (std::vector<std::string>{e, d, b, a}));

  // A missing anchor field is malformed, not an append.
  base::DictValue missing;
  missing.Set("type", "tab_reordered");
  missing.Set("target", TabTargetJson(e));
  view_->OnGpuiEvent(EventJson(std::move(missing)));
  EXPECT_EQ(order(), (std::vector<std::string>{e, d, b, a}));

  // An explicit null appends.
  reorder(e, base::Value());
  EXPECT_EQ(order(), (std::vector<std::string>{d, b, a, e}));
  ExpectSystemInvariants();
}

// A Peek whose favourite is left is parked, not dismissed: nothing of it
// moves on the way out or back, whatever took its place, and its favourite's
// tile keeps saying it is there. Only a dismissal lets it go with a motion.
class TangentPeekParkingTest : public TangentPeekNavigationBrowserTest {
 protected:
  // One state of the window on screen, from the first it was in.
  struct Moment {
    // Only compared: a page may be gone by the time they are.
    RAW_PTR_EXCLUSION content::WebContents* displayed = nullptr;
    RAW_PTR_EXCLUSION content::WebContents* peek = nullptr;
    float recede = 0;
    gfx::Rect presented;
    double ms = 0;
    bool operator==(const Moment& other) const {
      return displayed == other.displayed && peek == other.peek &&
             recede == other.recede && presented == other.presented;
    }
  };

  // Every state `view` goes through while `act` runs and for 400 ms after,
  // longer than any motion of a Peek. The receipt changes on a frame, and
  // this looks more often than any display draws.
  std::vector<Moment> Watch(TangentBrowserView* view,
                            base::FunctionRef<void()> act) {
    std::vector<Moment> moments;
    const base::TimeTicks start = base::TimeTicks::Now();
    const auto look = [&] {
      Moment now;
      now.displayed = service_->DisplayedContents(view->viewport_id());
      auto* presenter = view->transplant_controller()->peek_presenter();
      if (presenter && presenter->is_attached()) {
        now.peek = presenter->target().contents;
      }
      if (const auto& shown = view->peek_presentation().presentation()) {
        now.recede = shown->recede;
        now.presented = shown->presented;
      }
      now.ms = (base::TimeTicks::Now() - start).InMillisecondsF();
      if (moments.empty() || !(moments.back() == now)) {
        moments.push_back(now);
      }
    };
    look();
    base::RepeatingTimer timer;
    timer.Start(FROM_HERE, base::Milliseconds(1),
                base::BindLambdaForTesting(look));
    act();
    control_test::Frames(400);
    timer.Stop();
    return moments;
  }

  static std::string Say(const std::vector<Moment>& moments) {
    std::string said;
    for (const Moment& at : moments) {
      base::StrAppend(&said, {base::StringPrintf(
          "\n%7.1f ms page %p peek %p recede %.3f at ", at.ms,
          at.displayed, at.peek, at.recede),
          at.presented.ToString()});
    }
    return said;
  }

  static bool Moved(const std::vector<Moment>& moments) {
    return std::ranges::any_of(moments, [](const Moment& at) {
      return at.recede > 0 && at.recede < 1;
    });
  }

  // The Peek was there, then all at once it wasn't: no island on its way
  // back, no card shrinking, and never the next page still set back.
  void ExpectParked(const std::vector<Moment>& moments) {
    EXPECT_FALSE(Moved(moments)) << Say(moments);
    ASSERT_FALSE(moments.empty());
    EXPECT_EQ(moments.front().recede, 1) << Say(moments);
    EXPECT_EQ(moments.back().recede, 0) << Say(moments);
    EXPECT_FALSE(moments.back().peek) << Say(moments);
    for (const Moment& at : moments) {
      if (at.peek) {
        EXPECT_EQ(at.presented, moments.front().presented) << Say(moments);
      }
    }
    for (size_t i = 0; i < moments.size(); ++i) {
      if (moments[i].displayed != anchor_ && moments[i].recede != 0) {
        // The page is swapped in one task, the island follows with the frame
        // that task asks for.
        const double until =
            i + 1 < moments.size() ? moments[i + 1].ms : moments[i].ms + 400;
        EXPECT_LT(until - moments[i].ms, 34) << Say(moments);
      }
    }
  }

  // It is back as it was left.
  void ExpectSettled(const std::vector<Moment>& moments,
                     const gfx::Rect& presented) {
    EXPECT_FALSE(Moved(moments)) << Say(moments);
    ASSERT_FALSE(moments.empty());
    EXPECT_EQ(moments.back().recede, 1) << Say(moments);
    EXPECT_EQ(moments.back().peek, peek_) << Say(moments);
    for (const Moment& at : moments) {
      if (at.peek && at.recede == 1) {
        EXPECT_EQ(at.presented, presented) << Say(moments);
      }
    }
  }

  std::string AddFavorite(Browser* host, const std::string& space,
                          const GURL& url, const std::u16string& name) {
    const std::string tab = AddTab(host, true, url);
    EXPECT_TRUE(content::WaitForLoadStop(ContentsOf(host, tab)));
    SelectTab(tab);
    auto* bridge = TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
    const auto saved =
        bridge->AddRow(base::Uuid::ParseLowercase(space), "Test space", url,
                       name, std::nullopt, base::Uuid::ParseLowercase(tab));
    EXPECT_TRUE(saved);
    base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
    service_->SetFavorite(SavedTarget(space, saved->AsLowercaseString()), tab,
                          true, favorited.GetCallback());
    EXPECT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
    SelectTab(tab);
    return tab;
  }

  static content::WebContents* ContentsOf(Browser* host,
                                          const std::string& tab) {
    return TangentTabId::FindInModel(host->tab_strip_model(),
                                     base::Uuid::ParseLowercase(tab));
  }

  NSWindow* WindowOf(TangentBrowserView* view) {
    return view->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  }

  NSPoint Centre(TangentBrowserView* view, NSString* label) {
    id control = control_test::Await(WindowOf(view), label);
    EXPECT_TRUE(control) << base::SysNSStringToUTF8(label);
    const NSRect rect = [control accessibilityFrame];
    return NSMakePoint(NSMidX(rect), NSMidY(rect));
  }

  // A real press on it, down and up where it stands.
  void Press(TangentBrowserView* view, NSString* label) {
    const NSPoint at = Centre(view, label);
    control_test::ChromeControl(view, nil).Drag(at, at, 0, [](int) {});
  }

  // How much of the peeked page's red icon the favourite's tile shows, in
  // points: the badge is the only red thing in the sidebar.
  double Badge(TangentBrowserView* view, NSString* shot) {
    NSWindow* window = WindowOf(view);
    id tile = control_test::Await(window, @"Peek anchor");
    EXPECT_TRUE(tile);
    const char* folder = getenv("TANGENT_PEEK_SHOTS");
    NSString* prefix =
        folder ? [@(folder) stringByAppendingPathComponent:@"peek"] : nil;
    NSBitmapImageRep* picture =
        control_test::ChromeControl(view, prefix).Save(prefix ? shot : nil);
    NSBitmapImageRep* cut =
        control_test::Cut(picture, window, [tile accessibilityFrame]);
    EXPECT_TRUE(cut);
    if (!cut) {
      return 0;
    }
    const double scale = picture.pixelsWide / NSWidth(window.frame);
    int red = 0;
    for (NSInteger y = 0; y < cut.pixelsHigh; ++y) {
      for (NSInteger x = 0; x < cut.pixelsWide; ++x) {
        // By color, not by component: a picture can store its alpha first.
        NSColor* ink = [[cut colorAtX:x y:y]
            colorUsingColorSpace:NSColorSpace.sRGBColorSpace];
        red += ink.redComponent > 0.7 && ink.greenComponent < 0.3 &&
               ink.blueComponent < 0.3;
      }
    }
    return red / (scale * scale);
  }

  raw_ptr<content::WebContents> anchor_ = nullptr;
  raw_ptr<content::WebContents> peek_ = nullptr;

  void TearDownOnMainThread() override {
    anchor_ = nullptr;
    peek_ = nullptr;
    TangentPeekNavigationBrowserTest::TearDownOnMainThread();
  }
};

IN_PROC_BROWSER_TEST_F(TangentPeekParkingTest,
                       SwitchingParksThePeekStillAndItsTileKeepsTheBadge) {
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  const auto elsewhere = base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  ASSERT_TRUE(AddBoundSpace(elsewhere));
  SelectSpace(space);
  const std::string plain = AddTab(host, true,
      GURL("data:text/html,<title>Plain tab</title>"));
  const std::string beside = AddTab(host, false,
      GURL("data:text/html,<title>Beside</title>"));
  AddFavorite(host, space, embedded_test_server()->GetURL("other.test", "/x"),
              u"Other favourite");
  auto* other = service_->DisplayedContents(view_->viewport_id());
  const std::string anchor_tab = AddFavorite(
      host, space, embedded_test_server()->GetURL("anchor.test", "/anchor"),
      u"Peek anchor");
  anchor_ = service_->DisplayedContents(view_->viewport_id());
  ASSERT_TRUE(other && anchor_ && other != anchor_);

  NSWindow* window = WindowOf(view_);
  [window setFrame:NSMakeRect(NSMinX(window.frame), NSMinY(window.frame), 1280,
                              860)
           display:YES];
  window.level = NSFloatingWindowLevel;
  [window orderFront:nil];
  [window makeKeyWindow];
  control_test::Frames(500);
  EXPECT_LT(Badge(view_, @"none"), 1) << "no Peek yet";

  // A click on the link opens it, and that moves.
  ASSERT_TRUE(content::ExecJs(
      anchor_, content::JsReplace(
                   "document.getElementById('peek-link').href = $1;",
                   embedded_test_server()->GetURL("peek.test", "/peek"))));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return content::EvalJs(anchor_, "document.getElementById('peek-link')"
                                    ".getBoundingClientRect().width > 0")
        .ExtractBool();
  }));
  const auto opening = Watch(view_, [&] {
    content::SimulateMouseClickOrTapElementWithId(anchor_, "peek-link");
    ASSERT_TRUE(base::test::RunUntil([&] {
      const auto peeks = service_->CatalogSnapshot().peeks;
      return peeks.size() == 1u &&
             peeks.front().phase == workspace::PeekPhase::kLive;
    }));
  });
  EXPECT_TRUE(Moved(opening)) << "an opening moves" << Say(opening);
  peek_ = opening.back().peek;
  ASSERT_TRUE(peek_);
  ASSERT_TRUE(content::WaitForLoadStop(peek_));
  ASSERT_TRUE(content::ExecJs(peek_, R"(
      const canvas = document.createElement('canvas');
      canvas.width = canvas.height = 32;
      const ink = canvas.getContext('2d');
      ink.fillStyle = '#e01020';
      ink.fillRect(0, 0, 32, 32);
      const icon = document.createElement('link');
      icon.rel = 'icon';
      icon.href = canvas.toDataURL();
      document.head.append(icon);)"));
  EXPECT_TRUE(base::test::RunUntil([&] {
    control_test::Frames(50);
    return Badge(view_, nil) > 80;
  })) << "the peeked page's icon on its favourite's tile";
  Badge(view_, @"attached");
  control_test::Frames(400);
  const gfx::Rect settled = view_->peek_presentation().presentation()->presented;

  // The other favourite, and back.
  auto away = Watch(view_, [&] { Press(view_, @"Other favourite"); });
  EXPECT_EQ(away.back().displayed, other);
  ExpectParked(away);
  LOG(INFO) << "parked by the other favourite:" << Say(away);
  EXPECT_EQ(service_->CatalogSnapshot().peeks.size(), 1u);
  EXPECT_GT(Badge(view_, @"parked"), 80) << "parked, it is still there";
  auto back = Watch(view_, [&] { Press(view_, @"Peek anchor"); });
  EXPECT_EQ(back.back().displayed, anchor_);
  ExpectSettled(back, settled);
  LOG(INFO) << "and back:" << Say(back);
  EXPECT_GT(Badge(view_, @"back"), 80);

  // An ordinary tab.
  away = Watch(view_, [&] { Press(view_, @"Plain tab"); });
  EXPECT_EQ(away.back().displayed, ContentsOf(host, plain));
  ExpectParked(away);
  ExpectSettled(Watch(view_, [&] { Press(view_, @"Peek anchor"); }), settled);

  // A split.
  SelectTab(plain);
  base::test::TestFuture<TabSelectionOutcome> paired;
  service_->CreateSplit(view_->viewport_id(), TabTarget(beside),
                        paired.GetCallback());
  ASSERT_EQ(paired.Get(), TabSelectionOutcome::kSelected);
  ExpectSettled(Watch(view_, [&] { Press(view_, @"Peek anchor"); }), settled);
  ExpectParked(Watch(view_, [&] { SelectTab(plain); }));
  EXPECT_TRUE(view_->transplant_controller()->pane_contents(1));
  ExpectSettled(Watch(view_, [&] { SelectTab(anchor_tab); }), settled);

  // Another space.
  ExpectParked(Watch(view_, [&] { SelectSpace(elsewhere); }));
  ExpectSettled(Watch(view_, [&] {
    SelectSpace(space);
    SelectTab(anchor_tab);
  }), settled);

  // Another window takes the favourite: parked here, placed there. Its tile
  // wears the badge in both.
  auto* second = AddViewport();
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(second->viewport_id(), space, selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  control_test::Frames(500);
  EXPECT_GT(Badge(second, @"second-before"), 80);
  std::vector<Moment> there;
  const auto here = Watch(view_, [&] {
    there = Watch(second, [&] {
      base::test::TestFuture<TabSelectionOutcome> taken;
      service_->SelectTab(second->viewport_id(), TabTarget(anchor_tab),
                          taken.GetCallback());
      ASSERT_EQ(taken.Get(), TabSelectionOutcome::kSelected);
    });
  });
  ExpectParked(here);
  EXPECT_FALSE(Moved(there)) << Say(there);
  EXPECT_EQ(there.back().recede, 1) << Say(there);
  EXPECT_EQ(there.back().peek, peek_);
  LOG(INFO) << "in the window that took it:" << Say(there);
  EXPECT_GT(Badge(second, @"second"), 80);
  EXPECT_GT(Badge(view_, @"first"), 80);

  // A dismissal still lets it go with a motion, and takes the badge off
  // every window's tile.
  peek_ = nullptr;
  const auto closing = Watch(second, [&] { Press(second, @"Close Peek"); });
  EXPECT_TRUE(Moved(closing)) << "a dismissal moves" << Say(closing);
  EXPECT_EQ(closing.back().recede, 0) << Say(closing);
  EXPECT_EQ(closing.back().displayed, anchor_);
  EXPECT_TRUE(service_->CatalogSnapshot().peeks.empty());
  control_test::Frames(300);
  EXPECT_LT(Badge(second, @"second-closed"), 1);
  EXPECT_LT(Badge(view_, @"first-closed"), 1);
  ExpectSystemInvariants();
}

// What a mouse press costs. Only a displayed favourite can open a Peek, so
// only there is a pressed link looked up and its picture taken.
class TangentPeekPictureTest : public TangentPeekNavigationBrowserTest {
 protected:
  static constexpr gfx::Size kLink{300, 120};

  void SetUpOnMainThread() override {
    TangentPeekNavigationBrowserTest::SetUpOnMainThread();
    space_ = base::Uuid::GenerateRandomV4().AsLowercaseString();
    host_ = AddBoundSpace(space_);
    ASSERT_TRUE(host_);
    SelectSpace(space_);
    // Where GPUI would lay the Peek card; the native attach needs it.
    view_->peek_presentation().SetBounds(gfx::Rect(40, 40, 640, 480),
                                         /*corner_radius=*/12);
  }

  void TearDownOnMainThread() override {
    host_ = nullptr;
    TangentPeekNavigationBrowserTest::TearDownOnMainThread();
  }

  content::WebContents* Page(const std::string& tab) {
    return TangentTabId::FindLive(profile_key_,
                                  base::Uuid::ParseLowercase(tab));
  }

  // Shows a page with a link in its top left corner, plain text below it and
  // then a frame with a link of its own. No click follows a link while
  // `hold` is set.
  void ShowPage(std::string* tab, gfx::Size link = kLink) {
    *tab = AddTab(host_, true,
                  embedded_test_server()->GetURL("anchor.test", "/anchor"));
    content::WebContents* page = Page(*tab);
    ASSERT_TRUE(page);
    ASSERT_TRUE(content::WaitForLoadStop(page));
    SelectTab(*tab);
    ASSERT_TRUE(content::ExecJs(page, content::JsReplace(R"(
        new Promise(ready => {
          window.hold = true;
          window.presses = 0;
          const watch = target => {
            target.addEventListener('mousedown', () => ++presses, true);
            target.addEventListener(
                'click', e => { if (hold) e.preventDefault(); }, true);
          };
          watch(window);
          document.body.style.margin = 0;
          const link = document.getElementById('peek-link');
          link.style = `display: block; width: $1px; height: $2px;
              background: repeating-linear-gradient(
                  45deg, red, blue 7px, green 13px)`;
          const text = document.createElement('p');
          text.id = 'text';
          text.textContent = 'Plain text';
          const frame = document.createElement('iframe');
          frame.id = 'frame';
          frame.srcdoc =
              "<a href='http://frame.test/' style='position:fixed;inset:0'>";
          frame.onload = () => { watch(frame.contentWindow); ready(); };
          document.body.append(text, frame);
        }))", link.width(), link.height())));
    ASSERT_EQ(content::EvalJs(page, R"((() => {
        const box =
            document.getElementById('peek-link').getBoundingClientRect();
        const [x, y, width, height] =
            [box.x, box.y, box.width, box.height].map(Math.round);
        return `${x},${y} ${width}x${height}`; })())")
                  .ExtractString(),
              "0,0 " + link.ToString());
    PointLinkAt(page, "destination.test", "_self");
    Settle(page);
  }

  void PointLinkAt(content::WebContents* page, const std::string& site,
                   const std::string& target,
                   const std::string& path = "/peek") {
    ASSERT_TRUE(content::ExecJs(
        page, content::JsReplace(
                  "document.getElementById('peek-link').href = $1;"
                  "document.getElementById('peek-link').target = $2;",
                  embedded_test_server()->GetURL(site, path), target)));
  }

  // From here on the page takes input and its pixels can be copied.
  static void Settle(content::WebContents* page) {
    content::WaitForCopyableViewInWebContents(page);
    content::SimulateEndOfPaintHoldingOnPrimaryMainFrame(page);
  }

  void MakeFavorite(const std::string& tab) {
    const auto saved =
        TangentSavedTabBridge::GetForProfile(browser()->GetProfile())
            ->AddRow(base::Uuid::ParseLowercase(space_), "Test space",
                     Page(tab)->GetLastCommittedURL(), u"Favorite",
                     std::nullopt, base::Uuid::ParseLowercase(tab));
    ASSERT_TRUE(saved);
    base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
    service_->SetFavorite(SavedTarget(space_, saved->AsLowercaseString()), tab,
                          true, favorited.GetCallback());
    ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
    SelectTab(tab);
  }

  static void Send(content::WebContents* page, blink::WebInputEvent::Type type,
                   const gfx::PointF& at) {
    content::RenderWidgetHostView* view = page->GetRenderWidgetHostView();
    blink::WebMouseEvent event(type, 0, base::TimeTicks::Now());
    event.button = blink::WebMouseEvent::Button::kLeft;
    event.click_count = 1;
    event.SetPositionInWidget(at);
    event.SetPositionInScreen(at + view->GetViewBounds().OffsetFromOrigin());
    view->GetRenderWidgetHost()->ForwardMouseEvent(event);
  }

  // Presses the element and waits until the page has seen it. Returns where.
  gfx::PointF Press(content::WebContents* page, const std::string& id) {
    const int before = content::EvalJs(page, "presses").ExtractInt();
    const gfx::PointF at =
        content::GetCenterCoordinatesOfElementWithId(page, id);
    Send(page, blink::WebInputEvent::Type::kMouseDown, at);
    EXPECT_TRUE(base::test::RunUntil([&] {
      return content::EvalJs(page, "presses").ExtractInt() == before + 1;
    })) << id;
    return at;
  }

  void Click(content::WebContents* page, const std::string& id) {
    const gfx::PointF at = Press(page, id);
    Send(page, blink::WebInputEvent::Type::kMouseUp, at);
  }

  // What all presses since the last call cost, once nothing more can follow.
  void ExpectWork(int hit_tests, int pictures, int refreshes) {
    PeekPressWork& work = PeekPressWorkForTesting();
    EXPECT_TRUE(
        base::test::RunUntil([&] { return work.pictures >= pictures; }));
    control_test::Frames(300);
    EXPECT_EQ(work.hit_tests, hit_tests);
    EXPECT_EQ(work.copies, pictures);
    EXPECT_EQ(work.pictures, pictures);
    EXPECT_EQ(work.refreshes, refreshes);
    work = {};
  }

  void DismissOnlyPeek(content::WebContents* anchor) {
    const auto peeks = service_->CatalogSnapshot().peeks;
    ASSERT_EQ(peeks.size(), 1u);
    AttachedPeek peek;
    peek.anchor = anchor;
    peek.target = workspace::PeekCommandTarget{
        workspace::ViewportId(view_->viewport_id()),
        peeks[0].anchor.profile_key, peeks[0].anchor.anchor_tab_id,
        peeks[0].generation, peeks[0].peek_tab_id};
    DismissPeek(peek);
  }

  // The screen rectangle of the link, if its picture is held. The browser takes
  // whole pixels around the page's box, so a box of 120.00001 gives 121.
  static std::optional<gfx::Rect> PicturedLink(content::WebContents* page) {
    const gfx::Point origin =
        page->GetRenderWidgetHostView()->GetViewBounds().origin();
    for (const int right : {0, 1}) {
      for (const int bottom : {0, 1}) {
        const gfx::Rect link(origin, gfx::Size(kLink.width() + right,
                                               kLink.height() + bottom));
        if (PeekClickSnapshotFor(page, link)) {
          return link;
        }
      }
    }
    return std::nullopt;
  }

  std::string space_;
  raw_ptr<Browser> host_ = nullptr;
};

IN_PROC_BROWSER_TEST_F(TangentPeekPictureTest,
                       APressInAnOrdinaryTabLeavesThePageAlone) {
  std::string tab;
  ASSERT_NO_FATAL_FAILURE(ShowPage(&tab));
  PeekPressWorkForTesting() = {};
  for (const char* target : {"_self", "_blank"}) {
    PointLinkAt(Page(tab), "destination.test", target);
    Click(Page(tab), "peek-link");
  }
  Click(Page(tab), "text");
  Click(Page(tab), "frame");
  ExpectWork(/*hit_tests=*/0, /*pictures=*/0, /*refreshes=*/0);
}

// A link within the site can still open a Peek, through a redirect or a new
// tab, so it has its picture too. With no Peek to show it, no window is
// projected again.
IN_PROC_BROWSER_TEST_F(TangentPeekPictureTest,
                       APressInAFavoriteTakesThePictureOfItsLink) {
  std::string tab;
  ASSERT_NO_FATAL_FAILURE(ShowPage(&tab));
  ASSERT_NO_FATAL_FAILURE(MakeFavorite(tab));
  Settle(Page(tab));
  PeekPressWorkForTesting() = {};
  for (const char* site : {"destination.test", "anchor.test"}) {
    SCOPED_TRACE(site);
    PointLinkAt(Page(tab), site, "_self");
    Click(Page(tab), "peek-link");
    ExpectWork(/*hit_tests=*/1, /*pictures=*/1, /*refreshes=*/0);
    EXPECT_TRUE(PicturedLink(Page(tab)));
  }
  // Neither text nor a frame is a link of the page.
  Click(Page(tab), "text");
  Click(Page(tab), "frame");
  ExpectWork(/*hit_tests=*/2, /*pictures=*/0, /*refreshes=*/0);
  EXPECT_TRUE(service_->CatalogSnapshot().peeks.empty());
}

IN_PROC_BROWSER_TEST_F(TangentPeekPictureTest,
                       APeekGrowsFromThePictureOfItsLink) {
  std::string tab;
  ASSERT_NO_FATAL_FAILURE(ShowPage(&tab));
  ASSERT_NO_FATAL_FAILURE(MakeFavorite(tab));
  content::WebContents* page = Page(tab);
  Settle(page);
  PeekPressWorkForTesting() = {};
  for (const bool blank : {false, true}) {
    SCOPED_TRACE(blank ? "new tab, same site" : "same tab, other site");
    PointLinkAt(page, blank ? "anchor.test" : "destination.test",
                blank ? "_blank" : "_self");
    ASSERT_TRUE(content::ExecJs(page, "hold = false"));
    const gfx::PointF at = Press(page, "peek-link");
    ExpectWork(/*hit_tests=*/1, /*pictures=*/1, /*refreshes=*/0);
    Send(page, blink::WebInputEvent::Type::kMouseUp, at);
    PeekOverlayPresenter* presenter = nullptr;
    ASSERT_TRUE(base::test::RunUntil([&] {
      const auto peeks = service_->CatalogSnapshot().peeks;
      presenter = view_->transplant_controller()->peek_presenter();
      return peeks.size() == 1u &&
             peeks.front().phase == workspace::PeekPhase::kLive && presenter &&
             presenter->is_attached();
    }));
    content::WebContents* peek = presenter->target().contents;
    ASSERT_TRUE(content::WaitForLoadStop(peek));
    EXPECT_TRUE(PicturedLink(page));
    EXPECT_EQ(PeekGrowthOriginFor(peek), PicturedLink(page));

    // A link in the Peek's own page opens no second one.
    ASSERT_TRUE(content::ExecJs(peek, R"(
        window.presses = 0;
        addEventListener('mousedown', () => ++presses, true);
        addEventListener('click', e => e.preventDefault(), true);
        document.body.innerHTML = `<a id=inner href='http://other.test/'
            style='position:fixed;inset:0'>Inner</a>`;)"));
    Settle(peek);
    Click(peek, "inner");
    ExpectWork(/*hit_tests=*/0, /*pictures=*/0, /*refreshes=*/0);

    ASSERT_NO_FATAL_FAILURE(DismissOnlyPeek(page));
  }
  ExpectSystemInvariants();
}

// The page never answers, so the Peek stays Opening, and the window still
// observes the favourite under it.
IN_PROC_BROWSER_TEST_F(TangentPeekPictureTest,
                       APictureThatLandsWhileAPeekOpensIsProjected) {
  std::string tab;
  ASSERT_NO_FATAL_FAILURE(ShowPage(&tab));
  ASSERT_NO_FATAL_FAILURE(MakeFavorite(tab));
  content::WebContents* page = Page(tab);
  Settle(page);
  PointLinkAt(page, "destination.test", "_self", "/hung");
  ASSERT_TRUE(content::ExecJs(page, "hold = false"));
  Click(page, "peek-link");
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return service_->CatalogSnapshot().peeks.size() == 1u; }));
  ASSERT_TRUE(content::ExecJs(page, "hold = true"));
  control_test::Frames(300);
  PeekPressWorkForTesting() = {};
  Click(page, "peek-link");
  ExpectWork(/*hit_tests=*/1, /*pictures=*/1, /*refreshes=*/1);
  EXPECT_EQ(service_->CatalogSnapshot().peeks.front().phase,
            workspace::PeekPhase::kOpening);
  ASSERT_NO_FATAL_FAILURE(DismissOnlyPeek(page));
  ExpectSystemInvariants();
}

// The press is made in an ordinary tab, its release in a favourite.
IN_PROC_BROWSER_TEST_F(TangentPeekPictureTest,
                       APageMadeAFavoriteDuringAPressGetsThePicture) {
  std::string tab;
  ASSERT_NO_FATAL_FAILURE(ShowPage(&tab));
  PeekPressWorkForTesting() = {};
  Press(Page(tab), "peek-link");
  ExpectWork(/*hit_tests=*/0, /*pictures=*/0, /*refreshes=*/0);
  ASSERT_NO_FATAL_FAILURE(MakeFavorite(tab));
  ExpectWork(/*hit_tests=*/1, /*pictures=*/1, /*refreshes=*/0);
  EXPECT_TRUE(PicturedLink(Page(tab)));

  // One press is measured once, however often the window is projected.
  view_->tabs_projection().SyncTabs();
  ExpectWork(/*hit_tests=*/0, /*pictures=*/0, /*refreshes=*/0);
}

// CPU time of the UI thread's tasks, without those that ran a nested loop.
class UiThreadWork : public base::TaskObserver {
 public:
  UiThreadWork() { base::CurrentThread::Get()->AddTaskObserver(this); }
  ~UiThreadWork() override {
    base::CurrentThread::Get()->RemoveTaskObserver(this);
  }

  double total_ms() const { return total_.InMillisecondsF(); }
  double longest_ms() const { return longest_.InMillisecondsF(); }

  void WillProcessTask(const base::PendingTask&, bool) override {
    if (!open_.empty()) {
      open_.back().nests = true;
    }
    open_.push_back({base::ThreadTicks::Now()});
  }
  void DidProcessTask(const base::PendingTask&) override {
    if (open_.empty()) {
      return;
    }
    const Task done = open_.back();
    open_.pop_back();
    if (!done.nests) {
      const base::TimeDelta spent = base::ThreadTicks::Now() - done.start;
      total_ += spent;
      longest_ = std::max(longest_, spent);
    }
  }

 private:
  struct Task {
    base::ThreadTicks start;
    bool nests = false;
  };
  std::vector<Task> open_;
  base::TimeDelta total_;
  base::TimeDelta longest_;
};

// What a press on a card-sized link costs the UI thread, in the log. The
// favourite still does what every page did before, except the refresh of all
// windows, which has a line of its own: before = favourite + refresh, after =
// ordinary tab.
IN_PROC_BROWSER_TEST_F(TangentPeekPictureTest, MANUAL_PressCost) {
  constexpr int kRounds = 15;
  NSWindow* window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  [window orderFront:nil];
  std::string ordinary, favorite;
  ASSERT_NO_FATAL_FAILURE(ShowPage(&ordinary, gfx::Size(600, 400)));
  ASSERT_NO_FATAL_FAILURE(ShowPage(&favorite, gfx::Size(600, 400)));
  ASSERT_NO_FATAL_FAILURE(MakeFavorite(favorite));

  const NSRect screen = window.screen.visibleFrame;
  for (const gfx::Size size : {gfx::Size(1200, 800), gfx::Size(1600, 1000)}) {
    [window setFrame:NSMakeRect(NSMinX(screen), NSMinY(screen),
                                std::min<double>(size.width(), NSWidth(screen)),
                                std::min<double>(size.height(),
                                                 NSHeight(screen)))
             display:YES];
    control_test::Frames(1000);
    struct Case {
      const char* name;
      std::string tab;
      const char* element;
      std::vector<double> total, longest;
    };
    Case cases[] = {{"idle", ordinary, nullptr},
                    {"ordinary tab, text", ordinary, "text"},
                    {"ordinary tab, card link", ordinary, "peek-link"},
                    {"favorite, card link", favorite, "peek-link"},
                    {"refresh of all windows", favorite, nullptr}};
    for (int round = 0; round < kRounds; ++round) {
      for (Case& each : cases) {
        SelectTab(each.tab);
        content::WebContents* page = Page(each.tab);
        Settle(page);
        const gfx::PointF at =
            each.element ? content::GetCenterCoordinatesOfElementWithId(
                               page, each.element)
                         : gfx::PointF();
        control_test::Frames(400);
        PeekPressWorkForTesting() = {};
        UiThreadWork work;
        base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
            FROM_HERE, base::BindLambdaForTesting([&] {
              if (each.element) {
                Send(page, blink::WebInputEvent::Type::kMouseDown, at);
                Send(page, blink::WebInputEvent::Type::kMouseUp, at);
              } else if (each.tab == favorite) {
                TangentBrowserView::SyncPeekProjectionsToAllWindows();
              }
            }));
        control_test::Frames(250);
        each.total.push_back(work.total_ms());
        each.longest.push_back(work.longest_ms());
        const bool pictured = each.element && each.tab == favorite;
        EXPECT_EQ(PeekPressWorkForTesting().pictures, pictured ? 1 : 0)
            << each.name;
      }
    }
    content::RenderWidgetHostView* view =
        Page(favorite)->GetRenderWidgetHostView();
    for (Case& each : cases) {
      std::ranges::sort(each.total);
      std::ranges::sort(each.longest);
      LOG(INFO) << base::StringPrintf(
          "PressCost window=%.0fx%.0f page=%s scale=%.0f case=\"%s\" "
          "ui_ms median=%.2f min=%.2f longest_task_ms median=%.2f",
          NSWidth(window.frame), NSHeight(window.frame),
          view->GetViewBounds().size().ToString().c_str(),
          view->GetDeviceScaleFactor(), each.name, each.total[kRounds / 2],
          each.total[0], each.longest[kRounds / 2]);
    }
  }
}

}  // namespace tangent::presentation_test
