// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

#include "chrome/browser/ui/startup/startup_browser_creator.h"
#include "tangent/browser/profile_directory.h"
#include "tangent/browser/session/tangent_window_tag_controller.h"
#include "tangent/browser/ui/views/tangent_history_controller.h"
#include "tangent/browser/workspace/profile_key.h"

namespace tangent::presentation_test {

namespace {

TangentBrowserView* ProfileWindow(BrowserWindowInterface* window) {
  if (!window || window->IsDeleteScheduled()) {
    return nullptr;
  }
  auto* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(BrowserForInterface(window)));
  if (view && view->viewport_id().empty()) {
    view->InitializeWorkspaceViewportForTesting();
  }
  return view;
}

NSRect WindowFrame(TangentBrowserView* view) {
  return view->GetWidget()->GetNativeWindow().GetNativeNSWindow().frame;
}

bool WindowShown(TangentBrowserView* view) {
  NSWindow* window = view->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  return window.visible && window.alphaValue == 1;
}

// A cold profile load can run any number of previously scheduled refreshes.
// Inject only after the final candidate exists, before the synchronous replay.
class FailShellReplay : public BrowserCollectionObserver {
 public:
  explicit FailShellReplay(int candidates) : remaining_(candidates) {
    observation_.Observe(GlobalBrowserCollection::GetInstance());
  }

  void OnBrowserCreated(BrowserWindowInterface* shell) override {
    if (shell->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        IsInternalBrowser(shell)) {
      return;
    }
    if (--remaining_ == 0) {
      observation_.Reset();
      TangentWorkspaceService::GetInstance()->FailNextReplaceForTesting();
    }
  }

  bool armed() const { return remaining_ == 0; }

 private:
  int remaining_;
  base::ScopedObservation<GlobalBrowserCollection, BrowserCollectionObserver>
      observation_{this};
};

void DeleteProfileAt(const base::FilePath& path) {
  g_browser_process->profile_manager()
      ->GetDeleteProfileHelper()
      .MaybeScheduleProfileForDeletion(
          path, base::DoNothing(), ProfileMetrics::DELETE_PROFILE_USER_MANAGER);
}

}  // namespace

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DeleteEmptyProfileKeepsItsWindowAndLeavesAnotherAlone) {
  Profile* doomed = CreateProfile(u"Empty shell owner");
  ASSERT_TRUE(doomed);
  const auto path = doomed->GetPath();
  const auto other_space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* other_host = AddBoundSpace(other_space);
  Browser* host = AddBoundSpace(space);
  ASSERT_TRUE(other_host && host);
  const auto other_tab = AddTab(other_host, true);
  SelectSpace(other_space);
  auto* other_page = other_host->tab_strip_model()->GetActiveWebContents();
  auto* moving = ProfileWindow(CreateBrowser(doomed));
  ASSERT_TRUE(moving);
  const auto id = moving->viewport_id();
  const auto tab = AddTab(host, true);
  const auto background = AddTab(host, false);
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(id, space, selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  ASSERT_EQ(service_->DisplayedTabId(id), tab);
  auto* page = host->tab_strip_model()->GetActiveWebContents();
  auto* second = host->tab_strip_model()->GetWebContentsAt(1);
  auto* contexts = DisplayContextRegistry::GetInstance();
  ASSERT_EQ(
      contexts->ForViewport(BrowserForInterface(moving->browser())).contents,
      page);
  for (const auto& row : service_->CatalogSnapshot().spaces) {
    ASSERT_NE(row.profile_key.value(), path.BaseName().value());
  }
  const auto frame = WindowFrame(moving);
  const auto other_frame = WindowFrame(view_);
  const auto other_id = view_->viewport_id();
  DeleteProfileAt(path);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return IsProfileDirectoryMarkedForDeletion(path); }));
  base::RunLoop().RunUntilIdle();

  EXPECT_EQ(contexts->ViewportBrowserById(other_id), browser());
  EXPECT_TRUE(NSEqualRects(WindowFrame(view_), other_frame));
  EXPECT_EQ(service_->CommittedSpaceId(other_id), other_space);
  EXPECT_EQ(service_->DisplayedTabId(other_id), other_tab);
  EXPECT_EQ(contexts->ForViewport(BrowserForInterface(browser())).contents,
            other_page);
  EXPECT_EQ(other_host->tab_strip_model()->GetActiveWebContents(), other_page);
  EXPECT_EQ(other_host->tab_strip_model()->count(), 1);

  Browser* replacement = contexts->ViewportBrowserById(id);
  ASSERT_TRUE(replacement) << "deleting a tabless profile closed its window";
  EXPECT_EQ(replacement->GetProfile(), browser()->GetProfile());
  auto* after = ProfileWindow(replacement);
  ASSERT_TRUE(after);
  ASSERT_TRUE(base::test::RunUntil([&] { return WindowShown(after); }));
  EXPECT_TRUE(NSEqualRects(WindowFrame(after), frame));
  EXPECT_EQ(service_->CommittedSpaceId(id), space);
  EXPECT_EQ(service_->DisplayedTabId(id), tab);
  EXPECT_EQ(contexts->ForViewport(replacement).contents, page);
  EXPECT_EQ(service_->SpaceHostBrowser(space), host);
  ASSERT_EQ(host->tab_strip_model()->count(), 2);
  EXPECT_EQ(host->tab_strip_model()->GetActiveWebContents(), page);
  EXPECT_EQ(host->tab_strip_model()->GetWebContentsAt(0), page);
  EXPECT_EQ(host->tab_strip_model()->GetWebContentsAt(1), second);
  EXPECT_EQ(TangentTabId::GetOrCreate(second).AsLowercaseString(), background);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DeleteProfileKeepsFormSelectionAndPlayingVideo) {
  ASSERT_TRUE(embedded_test_server()->Start());
  auto* doomed = CreateProfile(u"Shell only");
  ASSERT_TRUE(doomed);
  const auto path = doomed->GetPath();
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const auto tab =
      AddTab(host, true, embedded_test_server()->GetURL("/empty.html"));
  auto* moving = ProfileWindow(CreateBrowser(doomed));
  ASSERT_TRUE(moving);
  const auto id = moving->viewport_id();
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(id, space, selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  auto* page = service_->DisplayedContents(id);
  ASSERT_TRUE(page && content::WaitForLoadStop(page));
  auto* widget = moving->GetWidget();
  auto bounds = widget->GetWindowBoundsInScreen();
  bounds.Inset(46);
  widget->SetBounds(bounds);
  widget->Activate();
  ASSERT_TRUE(base::test::RunUntil([&] { return widget->IsActive(); }));
  ASSERT_TRUE(content::ExecJs(page, R"JS(
    window.draft = document.body.appendChild(document.createElement('input'));
    draft.focus();
    document.execCommand('insertText', false, 'unsent text');
    draft.setSelectionRange(1, 6);
    window.player = document.body.appendChild(document.createElement('video'));
    player.loop = player.muted = true;
    player.src = '/media/bigbuck.webm';
    player.play().then(() => true);
  )JS"));
  ASSERT_EQ(true, content::EvalJs(page, R"JS(
    document.activeElement === draft && draft.value === 'unsent text' &&
    draft.selectionStart === 1 && draft.selectionEnd === 6 && !player.paused
  )JS"));
  const auto frame = WindowFrame(moving);
  DeleteProfileAt(path);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return IsProfileDirectoryMarkedForDeletion(path); }));
  auto* replacement =
      DisplayContextRegistry::GetInstance()->ViewportBrowserById(id);
  ASSERT_TRUE(replacement);
  auto* after = ProfileWindow(replacement);
  ASSERT_TRUE(after);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return WindowShown(after) && after->GetWidget()->IsActive(); }));
  EXPECT_TRUE(NSEqualRects(WindowFrame(after), frame));
  EXPECT_EQ(service_->DisplayedTabId(id), tab);
  ASSERT_EQ(service_->DisplayedContents(id), page);
  EXPECT_EQ(true, content::EvalJs(page, R"JS(
    document.activeElement === draft && draft.value === 'unsent text' &&
    draft.selectionStart === 1 && draft.selectionEnd === 6 && !player.paused
  )JS"));
  EXPECT_EQ(true, content::EvalJs(page, R"JS(
    new Promise(resolve => {
      const before = player.currentTime;
      player.addEventListener('timeupdate', () =>
        resolve(!player.paused && player.currentTime !== before), {once: true});
    })
  )JS"));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DeleteProfileRefusesToBreakFullscreen) {
  auto* doomed = CreateProfile(u"Fullscreen shell");
  ASSERT_TRUE(doomed);
  const auto path = doomed->GetPath();
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const auto tab = AddTab(host, true, GURL("data:text/html,<body>Player"));
  auto* moving = ProfileWindow(CreateBrowser(doomed));
  ASSERT_TRUE(moving);
  const auto id = moving->viewport_id();
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(id, space, selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  auto* page = service_->DisplayedContents(id);
  ASSERT_TRUE(page && content::WaitForLoadStop(page));
  auto* controller =
      ExclusiveAccessManager::From(moving->browser())->fullscreen_controller();
  surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting hint(
      "SubtleNotificationView");
  ASSERT_TRUE(content::ExecJs(page, "document.body.requestFullscreen()"));
  base::test::TestFuture<void> entered;
  controller->RunOrDeferUntilTransitionIsComplete(entered.GetCallback());
  ASSERT_TRUE(entered.Wait());
  ASSERT_TRUE(page->IsFullscreen());
  const auto frame = WindowFrame(moving);
  std::optional<ProfileDeletionRefusal> refusal;
  SetProfileDeletionRefusedPushCallbackForTesting(base::BindLambdaForTesting(
      [&](const std::string& key, ProfileDeletionRefusal why) {
        if (key == path.BaseName().value()) {
          refusal = why;
        }
      }));
  DeleteProfileAt(path);
  const bool settled = base::test::RunUntil([&] {
    return refusal.has_value() || IsProfileDirectoryMarkedForDeletion(path);
  });
  SetProfileDeletionRefusedPushCallbackForTesting({});
  ASSERT_TRUE(settled);
  ASSERT_EQ(refusal, ProfileDeletionRefusal::kWindowCouldNotMove);
  EXPECT_FALSE(IsProfileDirectoryMarkedForDeletion(path));
  EXPECT_EQ(service_->DisplayedTabId(id), tab);
  EXPECT_EQ(service_->DisplayedContents(id), page);
  EXPECT_TRUE(NSEqualRects(WindowFrame(moving), frame));
  EXPECT_TRUE(moving->IsFullscreen());
  EXPECT_TRUE(page->IsFullscreen());
  EXPECT_EQ(controller->exclusive_access_tab(), page);
  ASSERT_TRUE(content::ExecJs(page, "document.exitFullscreen()"));
  base::test::TestFuture<void> exited;
  controller->RunOrDeferUntilTransitionIsComplete(exited.GetCallback());
  ASSERT_TRUE(exited.Wait());
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DeleteProfileRollsBackWindowsBeforeMovingSpaces) {
  auto* doomed = CreateProfile(u"Keep");
  ASSERT_TRUE(doomed);
  const auto path = doomed->GetPath();
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpaceForProfile(space, doomed);
  ASSERT_TRUE(host);
  const auto tab = AddTab(host, true);
  auto* page = host->tab_strip_model()->GetActiveWebContents();
  auto* first = ProfileWindow(CreateBrowser(doomed));
  auto* second = ProfileWindow(CreateBrowser(doomed));
  ASSERT_TRUE(first && second);
  const auto first_id = first->viewport_id();
  const auto second_id = second->viewport_id();
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(second_id, space, selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  ASSERT_EQ(service_->DisplayedTabId(second_id), tab);
  const auto first_frame = WindowFrame(first);
  const auto second_frame = WindowFrame(second);
  const auto first_space = service_->CommittedSpaceId(first_id);
  auto* contexts = DisplayContextRegistry::GetInstance();
  const size_t windows = contexts->All().size();
  std::optional<ProfileDeletionRefusal> refusal;
  SetProfileDeletionRefusedPushCallbackForTesting(base::BindLambdaForTesting(
      [&](const std::string& key, ProfileDeletionRefusal why) {
        if (key == path.BaseName().value()) {
          refusal = why;
        }
      }));
  FailShellReplay fail(/*candidates=*/2);
  DeleteProfileAt(path);
  const bool settled = base::test::RunUntil([&] {
    return refusal.has_value() || IsProfileDirectoryMarkedForDeletion(path);
  });
  SetProfileDeletionRefusedPushCallbackForTesting({});
  ASSERT_TRUE(settled);
  ASSERT_TRUE(fail.armed());
  ASSERT_TRUE(refusal.has_value());
  EXPECT_EQ(refusal, ProfileDeletionRefusal::kWindowCouldNotMove);
  base::RunLoop().RunUntilIdle();
  EXPECT_FALSE(IsProfileDirectoryMarkedForDeletion(path));
  EXPECT_EQ(contexts->All().size(), windows);
  ASSERT_EQ(contexts->ViewportBrowserById(first_id), first->browser());
  ASSERT_EQ(contexts->ViewportBrowserById(second_id), second->browser());
  EXPECT_TRUE(NSEqualRects(first_frame, WindowFrame(first)));
  EXPECT_TRUE(NSEqualRects(second_frame, WindowFrame(second)));
  EXPECT_EQ(service_->CommittedSpaceId(first_id), first_space);
  EXPECT_EQ(service_->CommittedSpaceId(second_id), space);
  EXPECT_EQ(service_->DisplayedTabId(second_id), tab);
  EXPECT_EQ(service_->SpaceHostBrowser(space), host);
  EXPECT_EQ(service_->FindSpace(space)->profile_key.value(),
            path.BaseName().value());
  EXPECT_EQ(
      contexts->ForViewport(BrowserForInterface(second->browser())).contents,
      page);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DeleteProfileLastFailedBatchLeavesNoReplacement) {
  auto* manager = g_browser_process->profile_manager();
  ASSERT_EQ(manager->GetNumberOfProfiles(), 1u);
  const auto path = browser()->GetProfile()->GetPath();
  const auto id = view_->viewport_id();
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const auto tab = AddTab(host, true);
  SelectSpace(space);
  auto* page = host->tab_strip_model()->GetActiveWebContents();
  const auto frame = WindowFrame(view_);
  std::optional<ProfileDeletionRefusal> refusal;
  SetProfileDeletionRefusedPushCallbackForTesting(base::BindLambdaForTesting(
      [&](const std::string& key, ProfileDeletionRefusal why) {
        if (key == path.BaseName().value()) {
          refusal = why;
        }
      }));
  FailShellReplay fail(/*candidates=*/1);
  DeleteProfileAt(path);
  const bool settled = base::test::RunUntil([&] {
    return refusal.has_value() || IsProfileDirectoryMarkedForDeletion(path);
  });
  SetProfileDeletionRefusedPushCallbackForTesting({});
  ASSERT_TRUE(settled);
  ASSERT_TRUE(fail.armed());
  ASSERT_TRUE(refusal.has_value());
  EXPECT_EQ(refusal, ProfileDeletionRefusal::kWindowCouldNotMove);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return manager->GetNumberOfProfiles() == 1u; }));
  EXPECT_EQ(manager->GetLastUsedProfileDir(), path);
  EXPECT_FALSE(IsProfileDirectoryMarkedForDeletion(path));
  auto* contexts = DisplayContextRegistry::GetInstance();
  ASSERT_EQ(contexts->ViewportBrowserById(id), browser());
  EXPECT_TRUE(NSEqualRects(frame, WindowFrame(view_)));
  EXPECT_EQ(service_->CommittedSpaceId(id), space);
  EXPECT_EQ(service_->DisplayedTabId(id), tab);
  EXPECT_EQ(service_->SpaceHostBrowser(space), host);
  EXPECT_EQ(contexts->ForViewport(BrowserForInterface(browser())).contents,
            page);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DeleteProfileHonorsCloseAndRefusesCompetingDeletion) {
  auto* doomed = CreateProfile(u"Remove");
  ASSERT_TRUE(doomed);
  const auto path = doomed->GetPath();
  auto* closing = ProfileWindow(CreateBrowser(doomed));
  auto* moving = ProfileWindow(CreateBrowser(doomed));
  ASSERT_TRUE(closing && moving);
  const auto gone = closing->viewport_id();
  const auto kept = moving->viewport_id();
  const auto survivor = browser()->GetProfile()->GetPath();
  const auto here = service_->InitialSpaceId();
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(kept, here, selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  std::vector<std::string> refused;
  SetProfileDeletionRefusedPushCallbackForTesting(base::BindLambdaForTesting(
      [&](const std::string& key, ProfileDeletionRefusal reason) {
        EXPECT_EQ(reason, ProfileDeletionRefusal::kDeletionInProgress);
        refused.push_back(key);
      }));
  DeleteProfileAt(path);
  DeleteProfileAt(path);
  DeleteProfileAt(survivor);
  closing->GetWidget()->Close();
  const bool removed = base::test::RunUntil(
      [&] { return IsProfileDirectoryMarkedForDeletion(path); });
  SetProfileDeletionRefusedPushCallbackForTesting({});
  ASSERT_TRUE(removed);
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(refused, std::vector<std::string>{profile_key_});
  EXPECT_FALSE(IsProfileDirectoryMarkedForDeletion(survivor));
  auto* contexts = DisplayContextRegistry::GetInstance();
  EXPECT_FALSE(contexts->ViewportBrowserById(gone));
  EXPECT_EQ(contexts->All().size(), 2u);
  auto* replacement = contexts->ViewportBrowserById(kept);
  ASSERT_TRUE(replacement);
  EXPECT_EQ(replacement->GetProfile(), browser()->GetProfile());
  EXPECT_EQ(service_->CommittedSpaceId(kept), here);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       PRE_DeleteProfileRestoresBothWindowsOnColdSurvivor) {
  auto* manager = g_browser_process->profile_manager();
  const auto doomed = browser()->GetProfile()->GetPath();
  const auto cold = manager->GenerateNextProfileDirectoryPath();
  ProfileAttributesInitParams params;
  params.profile_path = cold;
  params.profile_name = u"Cold";
  params.icon_index = profiles::GetPlaceholderAvatarIndex();
  manager->GetProfileAttributesStorage().AddProfile(std::move(params));
  const auto one = base::Uuid::GenerateRandomV4().AsLowercaseString();
  const auto two = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* a = AddBoundSpace(one);
  auto* b = AddBoundSpace(two);
  ASSERT_TRUE(a && b);
  const auto tab_a = AddTab(a, true, GURL("data:text/html,alpha"));
  const auto tab_b = AddTab(b, true, GURL("data:text/html,beta"));
  ASSERT_TRUE(
      content::WaitForLoadStop(a->tab_strip_model()->GetActiveWebContents()));
  ASSERT_TRUE(
      content::WaitForLoadStop(b->tab_strip_model()->GetActiveWebContents()));
  SelectSpace(one);
  auto* other = AddViewport();
  const auto id_a = view_->viewport_id();
  const auto id_b = other->viewport_id();
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(id_b, two, selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  const auto frame_a = WindowFrame(view_);
  const auto frame_b = WindowFrame(other);
  ASSERT_FALSE(manager->GetProfileByPath(cold));
  const auto root = manager->user_data_dir();
  ASSERT_TRUE(base::WriteFile(root.AppendASCII("expected-owner"),
                              cold.BaseName().value()));
  ASSERT_TRUE(base::WriteFile(root.AppendASCII("shown-a"), one));
  ASSERT_TRUE(base::WriteFile(root.AppendASCII("shown-b"), two));
  view_ = nullptr;
  SetBrowser(nullptr);
  DeleteProfileAt(doomed);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return IsProfileDirectoryMarkedForDeletion(doomed); }));
  auto* contexts = DisplayContextRegistry::GetInstance();
  auto* new_a = contexts->ViewportBrowserById(id_a);
  auto* new_b = contexts->ViewportBrowserById(id_b);
  ASSERT_TRUE(new_a && new_b && new_a != new_b);
  SetBrowser(new_a);
  view_ = ProfileWindow(new_a);
  EXPECT_EQ(new_a->GetProfile()->GetPath(), cold);
  EXPECT_EQ(new_b->GetProfile()->GetPath(), cold);
  auto* other_after = ProfileWindow(new_b);
  ASSERT_TRUE(view_ && other_after);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return WindowShown(view_) && WindowShown(other_after); }));
  EXPECT_TRUE(NSEqualRects(frame_a, WindowFrame(view_)));
  EXPECT_TRUE(NSEqualRects(frame_b, WindowFrame(other_after)));
  EXPECT_EQ(ViewportSessionSpace(new_a), one);
  EXPECT_EQ(ViewportSessionSpace(new_b), two);
  EXPECT_EQ(service_->DisplayedTabId(id_a), tab_a);
  EXPECT_EQ(service_->DisplayedTabId(id_b), tab_b);
  EXPECT_TRUE(contexts->ForViewport(new_a).contents);
  EXPECT_TRUE(contexts->ForViewport(new_b).contents);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DeleteProfileRestoresBothWindowsOnColdSurvivor) {
  auto* manager = g_browser_process->profile_manager();
  const auto root = manager->user_data_dir();
  const auto owner = ReadOptionalFile(root.AppendASCII("expected-owner"));
  const auto one = ReadOptionalFile(root.AppendASCII("shown-a"));
  const auto two = ReadOptionalFile(root.AppendASCII("shown-b"));
  ASSERT_TRUE(owner && one && two);
  ASSERT_EQ(profile_key_, *owner);
  ASSERT_EQ(manager->GetNumberOfProfiles(), 1u);
  std::set<std::string> restored;
  for (auto* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        IsInternalBrowser(window) || IsCloseCommitted(window)) {
      continue;
    }
    EXPECT_EQ(window->GetProfile()->GetBaseName().value(), *owner);
    const auto tag = service_->RestoredViewportSpace(window->GetSessionID());
    ASSERT_TRUE(tag);
    restored.insert(*tag);
    ASSERT_TRUE(ProfileWindow(window));
  }
  EXPECT_EQ(restored, (std::set<std::string>{*one, *two}));
  ASSERT_TRUE(base::test::RunUntil([&] {
    auto windows = DisplayContextRegistry::GetInstance()->All();
    return windows.size() == 2u &&
           std::ranges::all_of(windows, [&](const auto& context) {
             return context.contents &&
                    context.space_id ==
                        service_
                            ->RestoredViewportSpace(
                                context.viewport_browser->GetSessionID())
                            .value_or("");
           });
  }));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       FirstRunPersonalUsesHouseIcon) {
  const auto catalog = service_->CatalogSnapshot();
  ASSERT_EQ(catalog.spaces.size(), 1u);
  EXPECT_EQ(catalog.spaces.front().name, "Personal");
  EXPECT_EQ(catalog.spaces.front().icon, "phosphor:house");
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       PermanentProfileKinds) {
  auto* manager = g_browser_process->profile_manager();
  auto* regular = browser()->GetProfile();
  auto* otr = regular->GetPrimaryOTRProfile(/*create_if_needed=*/true);
  ASSERT_TRUE(otr && otr->IsIncognitoProfile());
  EXPECT_EQ(otr->GetPath(), regular->GetPath());
  EXPECT_TRUE(ProfileRuntimeKey(otr).starts_with(profile_key_ + "#otr@"));
  EXPECT_FALSE(
      workspace::DurableProfileKey::CreateExact(ProfileRuntimeKey(otr)));
  for (const auto& path : {ProfileManager::GetGuestProfilePath(),
                           ProfileManager::GetSystemProfilePath()}) {
    ASSERT_TRUE(profiles::IsValidProfileDirectoryName(path.BaseName()));
    EXPECT_FALSE(
        workspace::DurableProfileKey::CreateExact(path.BaseName().value()));
    base::test::TestFuture<Profile*> loaded;
    manager->CreateProfileAsync(path, loaded.GetCallback());
    ASSERT_TRUE(loaded.Get());
    EXPECT_EQ(loaded.Get()->GetPath(), path);
    EXPECT_TRUE(loaded.Get()->IsOffTheRecord());
    EXPECT_EQ(loaded.Get()->IsGuestSession(),
              path == ProfileManager::GetGuestProfilePath());
    EXPECT_EQ(loaded.Get()->IsSystemProfile(),
              path == ProfileManager::GetSystemProfilePath());
  }
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       PRE_PermanentProfileById) {
  auto* manager = g_browser_process->profile_manager();
  auto& storage = manager->GetProfileAttributesStorage();
  const auto before = storage.GetNumberOfProfiles();
  const auto root = manager->user_data_dir();
  const auto id = base::Uuid::GenerateRandomV4().AsLowercaseString();
  const auto path = root.AppendASCII(id);
  base::test::TestFuture<ProfileResult> created, joined, exists;
  CreateProfileWithId(u"Work", id, created.GetCallback());
  CreateProfileWithId(u"Concurrent retry", id, joined.GetCallback());
  ASSERT_TRUE(created.Get().has_value());
  EXPECT_EQ(joined.Get(), created.Get());
  EXPECT_EQ(created.Get().value()->GetPath(), path);
  ASSERT_TRUE(base::WriteFile(path.AppendASCII("witness"), "preserved"));
  CreateProfileWithId(u"No rename", id, exists.GetCallback());
  EXPECT_EQ(exists.Get(), created.Get());
  ASSERT_TRUE(storage.GetProfileAttributesWithPath(path));
  EXPECT_EQ(storage.GetProfileAttributesWithPath(path)->GetLocalProfileName(),
            u"Work");
  EXPECT_EQ(ReadOptionalFile(path.AppendASCII("witness")), "preserved");
  EXPECT_EQ(storage.GetNumberOfProfiles(), before + 1);

  // Interrupted after directory creation, before registration.
  const auto orphan = manager->GenerateNextProfileDirectoryPath();
  ASSERT_TRUE(base::CreateDirectory(orphan));
  ASSERT_TRUE(base::WriteFile(orphan.AppendASCII("witness"), "preserved"));
  // Interrupted after registration, before any directory could be written.
  const auto registered = manager->GenerateNextProfileDirectoryPath();
  ProfileAttributesInitParams params;
  params.profile_path = registered;
  params.profile_name = u"Registered";
  params.icon_index = profiles::GetPlaceholderAvatarIndex();
  storage.AddProfile(std::move(params));
  ASSERT_TRUE(base::WriteFile(root.AppendASCII("supplied-id"), id));
  ASSERT_TRUE(base::WriteFile(root.AppendASCII("directory-only"),
                              orphan.BaseName().value()));
  ASSERT_TRUE(base::WriteFile(root.AppendASCII("registered-only"),
                              registered.BaseName().value()));
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest, PermanentProfileById) {
  auto* manager = g_browser_process->profile_manager();
  auto& storage = manager->GetProfileAttributesStorage();
  const auto root = manager->user_data_dir();
  const auto supplied = ReadOptionalFile(root.AppendASCII("supplied-id"));
  const auto directory = ReadOptionalFile(root.AppendASCII("directory-only"));
  const auto entry = ReadOptionalFile(root.AppendASCII("registered-only"));
  ASSERT_TRUE(supplied && directory && entry);
  const auto path = root.AppendASCII(*supplied);
  const auto orphan = root.AppendASCII(*directory);
  const auto registered = root.AppendASCII(*entry);
  base::test::TestFuture<ProfileResult> retried;
  CreateProfileWithId(u"Restart retry", *supplied, retried.GetCallback());
  ASSERT_TRUE(retried.Get().has_value());
  EXPECT_EQ(retried.Get().value()->GetPath(), path);
  EXPECT_EQ(ReadOptionalFile(path.AppendASCII("witness")), "preserved");
  ASSERT_TRUE(storage.GetProfileAttributesWithPath(path));
  EXPECT_EQ(storage.GetProfileAttributesWithPath(path)->GetLocalProfileName(),
            u"Work");

  base::test::TestFuture<ProfileResult> resumed;
  CreateProfileWithId(u"Resumed", orphan.BaseName().value(),
                      resumed.GetCallback());
  ASSERT_TRUE(resumed.Get().has_value());
  EXPECT_EQ(resumed.Get().value()->GetPath(), orphan);
  EXPECT_EQ(ReadOptionalFile(orphan.AppendASCII("witness")), "preserved");

  base::test::TestFuture<ProfileResult> recovered;
  CreateProfileWithId(u"Other", registered.BaseName().value(),
                      recovered.GetCallback());
  ASSERT_TRUE(recovered.Get().has_value());
  EXPECT_EQ(recovered.Get().value()->GetPath(), registered);
  ASSERT_TRUE(storage.GetProfileAttributesWithPath(registered));
  EXPECT_EQ(
      storage.GetProfileAttributesWithPath(registered)->GetLocalProfileName(),
      u"Registered");

  const auto pending = manager->GenerateNextProfileDirectoryPath();
  MarkProfileDirectoryForDeletion(pending);
  base::test::TestFuture<ProfileResult> refused;
  CreateProfileWithId(u"Deleted", pending.BaseName().value(),
                      refused.GetCallback());
  ASSERT_FALSE(refused.Get().has_value());
  EXPECT_EQ(refused.Get().error(), ProfileError::kDeletionPending);
  EXPECT_FALSE(base::PathExists(pending));
  EXPECT_FALSE(storage.GetProfileAttributesWithPath(pending));
  for (const char* invalid : {"Default", "Profile 1", "System Profile",
                              "AAAAAAAA-1111-4111-8111-111111111111", "../x"}) {
    base::test::TestFuture<ProfileResult> rejected;
    CreateProfileWithId(u"Invalid", invalid, rejected.GetCallback());
    ASSERT_FALSE(rejected.Get().has_value());
    EXPECT_EQ(rejected.Get().error(), ProfileError::kInvalidInput);
  }
  EXPECT_EQ(storage.GetNumberOfProfiles(), 4u);
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       PRE_PermanentProfileDeleteFirst) {
  auto* manager = g_browser_process->profile_manager();
  const auto doomed = browser()->GetProfile()->GetPath();
  auto expected = manager->GetNextExpectedProfileDirectoryPath();
  auto* second = CreateProfile(u"Second");
  ASSERT_TRUE(second);
  EXPECT_EQ(second->GetPath(), expected);
  auto* third = CreateProfile(u"Third");
  ASSERT_TRUE(third);
  // A plain launch must bypass Chromium's inert picker, even when the
  // preference is on. The initial ID remains fixed as the last-used ID moves.
  auto* local_state = g_browser_process->local_state();
  local_state->SetBoolean(prefs::kBrowserShowProfilePickerOnStartup, true);
  profiles::SetLastUsedProfile(second->GetBaseName());
  const auto startup = GetStartupProfilePath(
      base::FilePath(), base::CommandLine(base::CommandLine::NO_PROGRAM),
      /*ignore_profile_picker=*/false);
  EXPECT_EQ(startup.mode, StartupProfileMode::kBrowserWindow);
  EXPECT_EQ(startup.path, second->GetPath());
  EXPECT_EQ(InitialProfileDirectory(), doomed.BaseName());
  const auto root = manager->user_data_dir();
  ASSERT_TRUE(base::WriteFile(root.AppendASCII("retired-id"), profile_key_));
  for (Profile* profile : {second, third}) {
    const auto id = base::Uuid::GenerateRandomV4().AsLowercaseString();
    const auto key = profile->GetBaseName().value();
    base::test::TestFuture<Status> result;
    service_->CreateDetachedSpace(id, key, "Survivor", "phosphor:planet",
                                  result.GetCallback());
    ASSERT_EQ(result.Get(), Status::kOk);
    ASSERT_TRUE(
        base::WriteFile(profile->GetPath().AppendASCII("own-space"), id));
  }
  // Keep a real surviving viewport while Chromium closes the original.
  SetBrowser(CreateBrowser(second));
  view_ = nullptr;
  manager->GetDeleteProfileHelper().MaybeScheduleProfileForDeletion(
      doomed, base::DoNothing(), ProfileMetrics::DELETE_PROFILE_USER_MANAGER);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return IsProfileDirectoryMarkedForDeletion(doomed); }));
  for (const auto& space : service_->CatalogSnapshot().spaces) {
    EXPECT_NE(space.profile_key.value(), profile_key_);
  }
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       PermanentProfileDeleteFirst) {
  auto* manager = g_browser_process->profile_manager();
  const auto retired =
      ReadOptionalFile(manager->user_data_dir().AppendASCII("retired-id"));
  ASSERT_TRUE(retired);
  auto entries =
      manager->GetProfileAttributesStorage().GetAllProfilesAttributes();
  ASSERT_EQ(entries.size(), 2u);
  for (auto* entry : entries) {
    const auto id = ReadOptionalFile(entry->GetPath().AppendASCII("own-space"));
    ASSERT_TRUE(id);
    const auto space = service_->FindSpace(*id);
    ASSERT_TRUE(space);
    EXPECT_EQ(space->profile_key.value(), entry->GetPath().BaseName().value());
    EXPECT_NE(space->profile_key.value(), *retired);
  }
  auto* replacement = CreateProfile(u"Fourth");
  ASSERT_TRUE(replacement);
  EXPECT_NE(replacement->GetBaseName().value(), *retired);
  EXPECT_TRUE(IsProfileId(replacement->GetBaseName()));
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       PermanentProfileDeleteLast) {
  auto* manager = g_browser_process->profile_manager();
  ASSERT_EQ(manager->GetNumberOfProfiles(), 1u);
  const auto doomed = browser()->GetProfile()->GetPath();
  const auto before = service_->CatalogSnapshot();
  ASSERT_FALSE(before.spaces.empty());
  const auto space_id = before.spaces.front().id.value();
  SelectSpace(space_id);
  const auto id = view_->viewport_id();
  const auto frame = WindowFrame(view_);
  // The fixture holds physical pointers. Reacquire them by the original
  // logical viewport ID after Chromium retires the old Browser.
  view_ = nullptr;
  SetBrowser(nullptr);
  manager->GetDeleteProfileHelper().MaybeScheduleProfileForDeletion(
      doomed, base::DoNothing(), ProfileMetrics::DELETE_PROFILE_USER_MANAGER);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return IsProfileDirectoryMarkedForDeletion(doomed); }));
  const auto replacement = manager->GetLastUsedProfileDir();
  EXPECT_NE(replacement, doomed);
  EXPECT_TRUE(IsProfileId(replacement.BaseName()));
  ASSERT_TRUE(manager->GetProfileByPath(replacement));
  auto* shell = DisplayContextRegistry::GetInstance()->ViewportBrowserById(id);
  ASSERT_TRUE(shell);
  SetBrowser(shell);
  view_ = ProfileWindow(shell);
  ASSERT_TRUE(view_ && view_->GetWidget()->IsVisible());
  EXPECT_EQ(shell->GetProfile()->GetPath(), replacement);
  EXPECT_EQ(service_->CommittedSpaceId(id), space_id);
  EXPECT_EQ(ViewportSessionSpace(shell), space_id);
  EXPECT_TRUE(NSEqualRects(frame, WindowFrame(view_)));
  for (const auto& prior : before.spaces) {
    const auto space = service_->FindSpace(prior.id.value());
    ASSERT_TRUE(space);
    EXPECT_EQ(space->profile_key.value(), replacement.BaseName().value());
  }
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       OverviewMovesPinnedAndOpenTabsByProfile) {
  ASSERT_TRUE(embedded_test_server()->Start());
  const auto src = base::Uuid::GenerateRandomV4();
  const auto dst = base::Uuid::GenerateRandomV4();
  const auto here = src.AsLowercaseString();
  const auto there = dst.AsLowercaseString();
  auto* source = AddBoundSpace(here);
  auto* profile = CreateProfile(u"Drop destination");
  ASSERT_TRUE(source && profile);
  const auto key = profile->GetBaseName().AsUTF8Unsafe();
  base::test::TestFuture<Status> created;
  service_->CreateDetachedSpace(there, key, "Empty", "phosphor:planet",
                                created.GetCallback());
  ASSERT_EQ(created.Get(), Status::kOk);
  auto* old_bridge = TangentSavedTabBridge::GetForProfile(source->GetProfile());
  auto* new_bridge = TangentSavedTabBridge::GetForProfile(profile);
  ASSERT_TRUE(old_bridge && new_bridge);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return old_bridge->ready() && new_bridge->ready();
  }));

  const auto url = embedded_test_server()->GetURL("/title1.html");
  const auto tab = AddTab(source, true, embedded_test_server()->GetURL("/title2.html"));
  auto* page = source->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(content::WaitForLoadStop(page));
  ASSERT_TRUE(content::NavigateToURL(page, url));
  ASSERT_TRUE(content::ExecJs(page, "sessionStorage.setItem('private', 'old')"));
  const auto other = AddTab(source, false);
  SelectSpace(here);
  SelectTab(tab);
  const auto pinned = old_bridge->AddRow(src, "Source", url, u"Pinned",
      std::nullopt, base::Uuid::GenerateRandomV4());
  ASSERT_TRUE(pinned);

  auto drop = [&](std::string kind, base::DictValue target,
                  std::string destination_profile) {
    base::DictValue event;
    event.Set("type", "tab_moved_to_space");
    event.Set("source_space_id", here);
    event.Set("space_id", there);
    event.Set("destination_profile", destination_profile);
    event.Set("before", base::Value());
    base::DictValue row;
    row.Set("kind", kind);
    row.Set("target", std::move(target));
    event.Set("row", std::move(row));
    view_->OnGpuiEvent(EventJson(std::move(event)));
  };
  drop("live", TabTargetJson(tab), profile_key_);
  EXPECT_EQ(service_->Resolve(TabTarget(tab)).contents, page);
  EXPECT_FALSE(service_->SpaceHostBrowser(there));

  drop("live", TabTargetJson(tab), key);
  ASSERT_TRUE(base::test::RunUntil([&] {
    auto* host = service_->SpaceHostBrowser(there);
    return host && host->tab_strip_model()->count() == 1 &&
           !service_->Resolve(TabTarget(tab));
  }));
  auto* target = service_->SpaceHostBrowser(there);
  auto* reopened = target->tab_strip_model()->GetWebContentsAt(0);
  ASSERT_TRUE(content::WaitForLoadStop(reopened));
  EXPECT_EQ(reopened->GetBrowserContext(), profile);
  EXPECT_EQ(reopened->GetLastCommittedURL(), url);
  EXPECT_FALSE(reopened->GetController().CanGoBack());
  EXPECT_EQ(true, content::EvalJs(reopened, "sessionStorage.getItem('private') === null"));
  EXPECT_EQ(service_->Resolve(TabTarget(other)).host, source);
  EXPECT_EQ(service_->CommittedSpaceId(view_->viewport_id()), here);

  drop("saved", SavedTargetJson(here, pinned->AsLowercaseString()), key);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return !old_bridge->RowForSavedId(src, *pinned) &&
           new_bridge->RowsForSpace(dst).size() == 1;
  }));
  EXPECT_EQ(new_bridge->RowsForSpace(dst).front().url, url);
  EXPECT_EQ(target->tab_strip_model()->count(), 1);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       OverviewPreparesBackgroundSpaceAndHonorsSibling) {
  const auto source = base::Uuid::GenerateRandomV4().AsLowercaseString();
  const auto destination = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpace(source);
  ASSERT_TRUE(host);
  const auto current = AddTab(host, true);
  const auto moved = AddTab(host, false);
  SelectSpace(source);
  SelectTab(current);
  base::test::TestFuture<Status> created;
  service_->CreateDetachedSpace(destination, profile_key_, "Background",
                                "phosphor:planet", created.GetCallback());
  ASSERT_EQ(created.Get(), Status::kOk);
  ASSERT_FALSE(service_->SpaceHostBrowser(destination));
  view_->OnGpuiEvent(R"({"type":"spaces_overview_opened"})");
  ASSERT_TRUE(base::test::RunUntil([&] {
    return service_->SpaceHostBrowser(destination) != nullptr;
  }));
  auto* background = service_->SpaceHostBrowser(destination);
  const auto sibling = AddTab(background, true);
  auto* model = background->tab_strip_model();
  auto* active = model->GetActiveWebContents();
  auto drop = [&](const std::string& before) {
    base::DictValue event;
    event.Set("type", "tab_moved_to_space");
    event.Set("source_space_id", source);
    event.Set("space_id", destination);
    event.Set("destination_profile", profile_key_);
    event.Set("before", before);
    base::DictValue row;
    row.Set("kind", "live");
    row.Set("target", TabTargetJson(moved));
    event.Set("row", std::move(row));
    view_->OnGpuiEvent(EventJson(std::move(event)));
  };
  drop(current);  // A real UUID, but in the wrong space.
  EXPECT_EQ(service_->Resolve(TabTarget(moved)).host, host);
  EXPECT_EQ(model->count(), 1);
  drop(sibling);
  ASSERT_TRUE(base::test::RunUntil([&] { return model->count() == 2; }));
  EXPECT_EQ(model->GetWebContentsAt(0), service_->Resolve(TabTarget(moved)).contents);
  EXPECT_EQ(model->GetWebContentsAt(1), active);
  EXPECT_EQ(model->GetActiveWebContents(), active);
  EXPECT_EQ(service_->CommittedSpaceId(view_->viewport_id()), source);
  EXPECT_EQ(host->tab_strip_model()->GetActiveWebContents(),
            service_->Resolve(TabTarget(current)).contents);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       OverviewMovesSingleDisplayedTabToEmptySpace) {
  const auto source = base::Uuid::GenerateRandomV4().AsLowercaseString();
  const auto destination = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpace(source);
  ASSERT_TRUE(host);
  const auto tab = AddTab(host, true);
  const auto sibling = AddTab(host, false);
  SelectSpace(source);
  SelectTab(tab);
  auto* original = service_->Resolve(TabTarget(tab)).contents.get();
  base::test::TestFuture<Status> created;
  service_->CreateDetachedSpace(destination, profile_key_, "Empty",
                                "phosphor:planet", created.GetCallback());
  ASSERT_EQ(created.Get(), Status::kOk);
  service_->MoveTabSelection(view_->viewport_id(), source, destination,
                             {TabTarget(tab)}, workspace::OverviewPlacement{
                                 workspace::ProfileKey(profile_key_), std::nullopt});
  ASSERT_TRUE(base::test::RunUntil([&] {
    return service_->Resolve(TabTarget(tab)).space_id == workspace::SpaceId(destination);
  }));
  EXPECT_EQ(service_->Resolve(TabTarget(tab)).contents, original);
  EXPECT_EQ(service_->Resolve(TabTarget(sibling)).host, host);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       BackHistoryChoosesExactEntryAndRejectsStaleMenu) {
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const GURL first("data:text/html,<title>First</title>");
  const auto tab = AddTab(host, true, first);
  auto* page = host->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(content::WaitForLoadStop(page));
  ASSERT_TRUE(content::NavigateToURL(page, GURL("data:text/html,second")));
  ASSERT_TRUE(content::NavigateToURL(page, GURL("data:text/html,third")));
  const auto other = AddTab(host, false);
  SelectSpace(space);
  SelectTab(tab);
  TangentHistoryController history(view_);
  const auto rows = history.NavigationEntries(page, 1, true, false);
  ASSERT_EQ(rows.size(), 2u);
  const auto& earlier = rows[1].GetDict();
  ASSERT_TRUE(earlier.FindString("title"));
  EXPECT_EQ(*earlier.FindString("title"), "First");
  const auto id = earlier.FindInt("id");
  ASSERT_TRUE(id);
  auto send = [&](int request, std::optional<int> choice, bool forward = false) {
    base::DictValue event;
    event.Set("type", "nav_history");
    event.Set("forward", forward);
    event.Set("target", TabTargetJson(tab));
    event.Set("request", request);
    if (choice) {
      event.Set("entry_id", *choice);
    }
    view_->OnGpuiEvent(EventJson(std::move(event)));
  };
  send(1, std::nullopt);
  SelectTab(other);
  send(1, id);
  EXPECT_EQ(page->GetController().GetLastCommittedEntryIndex(), 2);
  EXPECT_FALSE(page->GetController().GetPendingEntry());
  SelectTab(tab);
  send(2, std::nullopt);
  send(1, id);
  EXPECT_FALSE(page->GetController().GetPendingEntry());
  send(2, id);
  ASSERT_TRUE(base::test::RunUntil([&] { return page->GetLastCommittedURL() == first; }));
  EXPECT_EQ(page->GetController().GetLastCommittedEntryIndex(), 0);
  const auto forward = history.NavigationEntries(page, 3, true, true);
  ASSERT_EQ(forward.size(), 2u);
  EXPECT_EQ(forward[0].GetDict().FindInt("id"), rows[0].GetDict().FindInt("id"));
  const auto last = forward[1].GetDict().FindInt("id");
  ASSERT_TRUE(last);
  send(3, std::nullopt, true);
  send(3, id, true);  // The current entry was never offered.
  EXPECT_FALSE(page->GetController().GetPendingEntry());
  send(4, std::nullopt, true);
  send(4, last, true);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return page->GetController().GetLastCommittedEntryIndex() == 2;
  }));
  EXPECT_EQ(page->GetLastCommittedURL(), GURL("data:text/html,third"));
  EXPECT_TRUE(service_->Resolve(TabTarget(other)));
  ExpectSystemInvariants();
}


IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    DraftSubmissionCommitsExactSeedAndSelectsInOneProductionRevision) {
  const size_t before_count = service_->CatalogSnapshot().spaces.size();
  view_->OnGpuiEvent(DraftOpenedEvent(41));
  base::ListValue colors;
  colors.Append("#123456");
  colors.Append("#abcdef");
  base::DictValue submit;
  submit.Set("type", "space_create_submitted");
  submit.Set("generation", 41);
  submit.Set("name", "  Production Exact  ");
  submit.Set("icon", "phosphor:briefcase");
  submit.Set("profile_key", profile_key_);
  submit.Set("colors", std::move(colors));
  submit.Set("grain", 0.25);
  submit.Set("appearance", 1);
  submit.Set("translucency", 0.4);
  view_->OnGpuiEvent(EventJson(std::move(submit)));

  ASSERT_TRUE(base::test::RunUntil([&] {
    return service_->CatalogSnapshot().spaces.size() == before_count + 1;
  }));
  const workspace::WorkspaceSnapshot snapshot = service_->CatalogSnapshot();
  auto created = std::ranges::find_if(snapshot.spaces,
                                      [](const workspace::SpaceRecord &space) {
                                        return space.name == "Production Exact";
                                      });
  ASSERT_NE(created, snapshot.spaces.end());
  EXPECT_EQ(created->profile_key.value(), profile_key_);
  EXPECT_EQ(created->icon, "phosphor:briefcase");
  EXPECT_EQ(created->theme_colors,
            (std::vector<std::string>{"#123456", "#abcdef"}));
  EXPECT_EQ(created->theme_grain, 0.25);
  EXPECT_EQ(created->theme_appearance, 1);
  EXPECT_EQ(created->theme_translucency, 0.4);
  EXPECT_EQ(service_->CommittedSpaceId(view_->viewport_id()),
            created->id.value());
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DraftDiscardThenSwitchPublishesNoCatalogMutation) {
  const workspace::WorkspaceSnapshot before = service_->CatalogSnapshot();
  ASSERT_FALSE(before.spaces.empty());
  view_->OnGpuiEvent(DraftOpenedEvent(51));
  view_->OnGpuiEvent(TypedEvent("space_draft_closed"));
  base::DictValue selection;
  selection.Set("type", "space_selected");
  selection.Set("space_id", before.spaces.front().id.value());
  view_->OnGpuiEvent(EventJson(std::move(selection)));
  base::RunLoop().RunUntilIdle();

  const workspace::WorkspaceSnapshot after = service_->CatalogSnapshot();
  // Compare CATALOG CONTENT, not whole records: selecting a space
  // legitimately binds its host (SpaceRecord::host nullopt -> handle), which
  // is a runtime presentation fact, not a catalog mutation. A discarded
  // draft must add/rename/retheme nothing.
  const auto catalog_content = [](const workspace::WorkspaceSnapshot &snap) {
    std::vector<std::tuple<std::string, std::string, std::string, std::string,
                           std::vector<std::string>, int>>
        rows;
    for (const workspace::SpaceRecord &space : snap.spaces) {
      rows.emplace_back(space.id.value(), space.profile_key.value(), space.name,
                        space.icon, space.theme_colors, space.theme_appearance);
    }
    return rows;
  };
  EXPECT_EQ(catalog_content(after), catalog_content(before));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    RebindRepresentsEveryShowingViewportBeforeReturningSuccess) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *old_host = AddBoundSpace(space_id);
  ASSERT_NE(old_host, nullptr);
  SelectSpace(space_id);
  ExpectLanding(space_id, old_host);

  Browser *second_browser =
      BrowserForInterface(CreateBrowser(browser()->GetProfile()));
  ASSERT_NE(second_browser, nullptr);
  auto *second_view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(second_browser));
  ASSERT_NE(second_view, nullptr);
  if (second_view->viewport_id().empty()) {
    second_view->InitializeWorkspaceViewportForTesting();
  }
  base::test::TestFuture<SelectionOutcome> second_selected;
  service_->SelectSpace(second_view->viewport_id(), space_id,
                        second_selected.GetCallback());
  ASSERT_EQ(second_selected.Get(), SelectionOutcome::kCommitted);
  ASSERT_EQ(second_view->transplant_controller()->pane_count(), 0u);

  base::test::TestFuture<Profile *> profile_created;
  ProfileManager::CreateMultiProfileAsync(
      u"Rebind Receipts", profiles::GetPlaceholderAvatarIndex(),
      /*is_hidden=*/false, profile_created.GetCallback());
  Profile *new_profile = profile_created.Get();
  ASSERT_NE(new_profile, nullptr);
  const std::string new_profile_key = new_profile->GetBaseName().AsUTF8Unsafe();
  const std::string old_profile_key =
      browser()->GetProfile()->GetBaseName().AsUTF8Unsafe();
  for (TangentBrowserView *viewport : {view_.get(), second_view}) {
    ASSERT_EQ(viewport->BoundProfileKeyForTesting(), old_profile_key);
  }

  base::test::TestFuture<RebindSpaceProfileResult> rebound;
  service_->RebindSpaceProfile(space_id, new_profile_key,
                               rebound.GetCallback());
  const RebindSpaceProfileResult result = rebound.Get();
  ASSERT_EQ(result.status, Status::kOk);
  ASSERT_EQ(result.outcome, RebindOutcome::kCommitted);
  ASSERT_TRUE(result.profile_binding_committed);
  // The committed space kept its id and changed its profile, so every window
  // showing it re-binds its per-profile services to the new profile.
  for (TangentBrowserView *viewport : {view_.get(), second_view}) {
    EXPECT_EQ(viewport->BoundProfileKeyForTesting(), new_profile_key);
  }
  ASSERT_EQ(result.affected_viewports.size(), 2u);
  const std::set<ViewportId> affected = {
      result.affected_viewports[0].viewport_id,
      result.affected_viewports[1].viewport_id};
  EXPECT_EQ(affected,
            (std::set<ViewportId>{ViewportId(view_->viewport_id()),
                                  ViewportId(second_view->viewport_id())}));
  EXPECT_TRUE(
      std::ranges::all_of(result.affected_viewports, [](const auto &receipt) {
        return receipt.landing_presented && receipt.native_verified;
      }));

  Browser *new_host = service_->SpaceHostBrowser(space_id);
  ASSERT_NE(new_host, nullptr);
  EXPECT_NE(new_host, old_host);
  EXPECT_EQ(new_host->GetProfile(), new_profile);
  for (TangentBrowserView *viewport : {view_.get(), second_view}) {
    const ViewportRecord *record =
        service_->state().FindViewport(ViewportId(viewport->viewport_id()));
    ASSERT_NE(record, nullptr);
    EXPECT_EQ(record->committed_space_id, SpaceId(space_id));
    EXPECT_FALSE(record->displayed);
    EXPECT_EQ(viewport->transplant_controller()->pane_count(), 0u);
  }
  ExpectSystemInvariants();
}

// A rebind moves the space. The tab is re-created in the new profile's host
// with its id and history, and the saved folder moves with the same node ids.
// The new profile is rebound to the moment it exists, as the profile sheet
// does, before its BookmarkModel has loaded.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       RebindMovesTheSpacesTabsAndSavedFolder) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  Browser *old_host = AddBoundSpace(space_id);
  ASSERT_NE(old_host, nullptr);
  const std::string tab_id =
      AddTab(old_host, /*foreground=*/true, GURL("data:text/html,first"));
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  content::WebContents *old_contents =
      TangentTabId::FindInModel(old_host->tab_strip_model(), tab_uuid);
  ASSERT_NE(old_contents, nullptr);
  ASSERT_TRUE(content::WaitForLoadStop(old_contents));
  ASSERT_TRUE(
      content::NavigateToURL(old_contents, GURL("data:text/html,second")));
  ASSERT_EQ(old_contents->GetController().GetEntryCount(), 2);

  TangentSavedTabBridge *old_bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(old_bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil([&] { return old_bridge->ready(); }));
  const std::optional<base::Uuid> saved =
      old_bridge->AddRow(space_uuid, "Test space", GURL("data:text/html,second"),
                         u"Saved", std::nullopt, tab_uuid);
  ASSERT_TRUE(saved);
  SelectSpace(space_id);

  base::test::TestFuture<Profile *> profile_created;
  ProfileManager::CreateMultiProfileAsync(
      u"Rebind Move", profiles::GetPlaceholderAvatarIndex(),
      /*is_hidden=*/false, profile_created.GetCallback());
  Profile *new_profile = profile_created.Get();
  ASSERT_NE(new_profile, nullptr);

  base::test::TestFuture<RebindSpaceProfileResult> rebound;
  service_->RebindSpaceProfile(space_id,
                               new_profile->GetBaseName().AsUTF8Unsafe(),
                               rebound.GetCallback());
  const RebindSpaceProfileResult result = rebound.Get();
  ASSERT_EQ(result.status, Status::kOk);
  ASSERT_EQ(result.outcome, RebindOutcome::kCommitted);

  Browser *new_host = service_->SpaceHostBrowser(space_id);
  ASSERT_NE(new_host, nullptr);
  ASSERT_EQ(new_host->GetProfile(), new_profile);
  content::WebContents *carried =
      TangentTabId::FindInModel(new_host->tab_strip_model(), tab_uuid);
  ASSERT_NE(carried, nullptr);
  EXPECT_EQ(carried->GetBrowserContext(), new_profile);
  ASSERT_EQ(carried->GetController().GetEntryCount(), 2);
  EXPECT_EQ(carried->GetController().GetEntryAtIndex(0)->GetURL(),
            GURL("data:text/html,first"));
  EXPECT_EQ(carried->GetController().GetEntryAtIndex(1)->GetURL(),
            GURL("data:text/html,second"));

  TangentSavedTabBridge *new_bridge =
      TangentSavedTabBridge::GetForProfile(new_profile);
  ASSERT_NE(new_bridge, nullptr);
  const std::optional<TangentSavedTabBridge::Row> row =
      new_bridge->RowForSavedId(space_uuid, *saved);
  ASSERT_TRUE(row);
  EXPECT_EQ(row->tab_id, tab_uuid);
  EXPECT_FALSE(old_bridge->RowForSavedId(space_uuid, *saved));
  EXPECT_FALSE(old_bridge->SpaceFolderUuid(space_uuid));
  ExpectSystemInvariants();
}

// Deleting a profile moves its spaces like a profile change does: Chromium
// closes every window of the profile, space hosts included, before any observer
// hears of the deletion, so the move has to happen first.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DeletingAProfileMovesItsSpacesOpenTabs) {
  Profile *doomed = CreateProfile(u"Doomed");
  ASSERT_NE(doomed, nullptr);
  const std::string doomed_key = doomed->GetBaseName().AsUTF8Unsafe();
  const base::FilePath doomed_path = doomed->GetPath();
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *old_host = AddBoundSpaceForProfile(space_id, doomed);
  ASSERT_NE(old_host, nullptr);
  const std::string tab_id =
      AddTab(old_host, /*foreground=*/true, GURL("data:text/html,first"));
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  content::WebContents *old_contents =
      TangentTabId::FindInModel(old_host->tab_strip_model(), tab_uuid);
  ASSERT_NE(old_contents, nullptr);
  ASSERT_TRUE(content::WaitForLoadStop(old_contents));
  ASSERT_TRUE(
      content::NavigateToURL(old_contents, GURL("data:text/html,second")));
  SelectSpace(space_id);

  // Wait on the deletion itself, not its callback: deleting a profile that
  // is not the last used one never runs the ProfileLoadedCallback (Chromium
  // 156 DeleteProfileHelper::EnsureActiveProfileExistsBeforeDeletion).
  g_browser_process->profile_manager()
      ->GetDeleteProfileHelper()
      .MaybeScheduleProfileForDeletion(
          doomed_path, base::DoNothing(),
          ProfileMetrics::DELETE_PROFILE_USER_MANAGER);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return IsProfileDirectoryMarkedForDeletion(doomed_path); }));

  const std::optional<workspace::SpaceRecord> space =
      service_->FindSpace(space_id);
  ASSERT_TRUE(space);
  EXPECT_NE(space->profile_key.value(), doomed_key);
  Browser *new_host = service_->SpaceHostBrowser(space_id);
  ASSERT_NE(new_host, nullptr);
  EXPECT_NE(new_host->GetProfile(), doomed);
  content::WebContents *carried =
      TangentTabId::FindInModel(new_host->tab_strip_model(), tab_uuid);
  ASSERT_NE(carried, nullptr);
  ASSERT_EQ(carried->GetController().GetEntryCount(), 2);
  EXPECT_EQ(carried->GetController().GetEntryAtIndex(1)->GetURL(),
            GURL("data:text/html,second"));
  EXPECT_TRUE(IsProfileDirectoryMarkedForDeletion(doomed_path));
  ExpectSystemInvariants();
}

// A space that cannot move cancels the deletion: the profile, the space's
// binding, host and open tab all survive, and the user is told.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DeletionCancelledByAFailedMoveKeepsTheProfileAndSaysSo) {
  Profile *doomed = CreateProfile(u"Kept");
  ASSERT_NE(doomed, nullptr);
  const std::string doomed_key = doomed->GetBaseName().AsUTF8Unsafe();
  const base::FilePath doomed_path = doomed->GetPath();
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *old_host = AddBoundSpaceForProfile(space_id, doomed);
  ASSERT_NE(old_host, nullptr);
  const std::string tab_id =
      AddTab(old_host, /*foreground=*/true, GURL("data:text/html,kept"));
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  SelectSpace(space_id);

  std::vector<std::pair<std::string, ProfileDeletionRefusal>> refusals;
  SetProfileDeletionRefusedPushCallbackForTesting(base::BindRepeating(
      [](std::vector<std::pair<std::string, ProfileDeletionRefusal>> *seen,
         const std::string &profile_key, ProfileDeletionRefusal reason) {
        seen->emplace_back(profile_key, reason);
      },
      &refusals));
  service_->FailNextRebindTabCarryForTesting();
  g_browser_process->profile_manager()
      ->GetDeleteProfileHelper()
      .MaybeScheduleProfileForDeletion(
          doomed_path, base::DoNothing(),
          ProfileMetrics::DELETE_PROFILE_USER_MANAGER);
  ASSERT_TRUE(base::test::RunUntil([&] { return !refusals.empty(); }));
  SetProfileDeletionRefusedPushCallbackForTesting({});

  ASSERT_EQ(refusals.size(), 1u);
  EXPECT_EQ(refusals[0].first, doomed_key);
  EXPECT_EQ(refusals[0].second, ProfileDeletionRefusal::kSpaceCouldNotMove);
  EXPECT_FALSE(IsProfileDirectoryMarkedForDeletion(doomed_path));
  EXPECT_EQ(g_browser_process->profile_manager()->GetProfileByPath(doomed_path),
            doomed);
  const std::optional<workspace::SpaceRecord> space =
      service_->FindSpace(space_id);
  ASSERT_TRUE(space);
  EXPECT_EQ(space->profile_key.value(), doomed_key);
  EXPECT_EQ(service_->SpaceHostBrowser(space_id), old_host);
  content::WebContents *kept =
      TangentTabId::FindInModel(old_host->tab_strip_model(), tab_uuid);
  ASSERT_NE(kept, nullptr);
  EXPECT_EQ(kept->GetBrowserContext(), doomed);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    RemoveSpaceUnverifiedDetachQuarantinesHostUntilCheckedRecovery) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *old_host = AddBoundSpace(space_id);
  ASSERT_NE(old_host, nullptr);
  const std::string tab_id = AddTab(old_host, /*foreground=*/true);
  SelectSpace(space_id);
  ExpectSingle(space_id, tab_id, old_host);
  base::WeakPtr<BrowserWindowInterface> old_host_lifetime =
      old_host->GetWeakPtr();

  service_->FailNextReplaceAndDetachForTesting();
  base::test::TestFuture<Status> removed;
  service_->RemoveSpace(space_id, removed.GetCallback());
  EXPECT_EQ(removed.Get(), Status::kOk);

  const ViewportRecord *degraded = Record();
  ASSERT_NE(degraded, nullptr);
  EXPECT_FALSE(degraded->committed_space_id);
  EXPECT_FALSE(degraded->displayed);
  EXPECT_EQ(degraded->native_presentation_verification,
            workspace::NativePresentationVerification::kUnverified);
  EXPECT_EQ(view_->transplant_controller()->pane_count(), 1u);
  EXPECT_TRUE(old_host_lifetime)
      << "the host must outlive its unverified native attachment";
  const TangentInvariantResult unverified = TangentInvariants::Check();
  EXPECT_FALSE(unverified.ok());
  EXPECT_TRUE(
      std::ranges::any_of(unverified.errors, [](const std::string &error) {
        return error.find("native presentation is unverified") !=
               std::string::npos;
      }));

  base::test::TestFuture<RefreshOutcome> refreshed;
  service_->RefreshPresentation(view_->viewport_id(), refreshed.GetCallback());
  EXPECT_EQ(refreshed.Get(), RefreshOutcome::kRefreshed);
  EXPECT_EQ(Record()->native_presentation_verification,
            workspace::NativePresentationVerification::kVerified);
  EXPECT_EQ(view_->transplant_controller()->pane_count(), 0u);
  ASSERT_TRUE(base::test::RunUntil(
      [&old_host_lifetime] { return !old_host_lifetime; }));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       CommittedRebindCannotSubmitASecondProfileCreation) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *old_host = AddBoundSpace(space_id);
  ASSERT_NE(old_host, nullptr);
  SelectSpace(space_id);
  ExpectLanding(space_id, old_host);

  ProfileAttributesStorage &storage =
      g_browser_process->profile_manager()->GetProfileAttributesStorage();
  const auto count_named = [&storage] {
    return std::ranges::count_if(
        storage.GetAllProfilesAttributesSortedForDisplay(),
        [](ProfileAttributesEntry *entry) {
          return entry->GetName() == u"Committed Rebind Once";
        });
  };
  ASSERT_EQ(count_named(), 0);

  view_->OpenRebindProfileCreationForTesting(space_id);
  base::DictValue request;
  request.Set("type", "profile_create_requested");
  request.Set("generation", 91);
  request.Set("name", "Committed Rebind Once");
  request.Set("rebind_space_id", space_id);
  view_->OnGpuiEvent(EventJson(request.Clone()));

  ASSERT_TRUE(base::test::RunUntil([&] {
    const std::optional<workspace::SpaceRecord> space =
        service_->FindSpace(space_id);
    return space && space->profile_key.value() != profile_key_;
  }));
  ASSERT_EQ(count_named(), 1);
  const std::string committed_profile =
      service_->FindSpace(space_id)->profile_key.value();

  // The committed callback remains terminal until the sheet-close event; an
  // immediate duplicate submit cannot create a second Chromium profile.
  request.Set("generation", 92);
  view_->OnGpuiEvent(EventJson(request.Clone()));
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(count_named(), 1);
  EXPECT_EQ(service_->FindSpace(space_id)->profile_key.value(),
            committed_profile);

  view_->OnGpuiEvent(TypedEvent("profile_creation_sheet_closed"));
  request.Set("generation", 93);
  view_->OnGpuiEvent(EventJson(std::move(request)));
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(count_named(), 1);
  EXPECT_EQ(service_->FindSpace(space_id)->profile_key.value(),
            committed_profile);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    RebindUnverifiedDetachIsReportedQuarantinedAndRecoverable) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *old_host = AddBoundSpace(space_id);
  ASSERT_NE(old_host, nullptr);
  SelectSpace(space_id);
  ExpectLanding(space_id, old_host);

  base::test::TestFuture<Profile *> profile_created;
  ProfileManager::CreateMultiProfileAsync(
      u"Rebind Unverified", profiles::GetPlaceholderAvatarIndex(),
      /*is_hidden=*/false, profile_created.GetCallback());
  Profile *new_profile = profile_created.Get();
  ASSERT_NE(new_profile, nullptr);

  service_->FailNextReplaceAndDetachForTesting();
  base::test::TestFuture<RebindSpaceProfileResult> rebound;
  service_->RebindSpaceProfile(space_id,
                               new_profile->GetBaseName().AsUTF8Unsafe(),
                               rebound.GetCallback());
  const RebindSpaceProfileResult result = rebound.Get();
  ASSERT_EQ(result.status, Status::kOk);
  ASSERT_EQ(result.outcome, RebindOutcome::kCommittedWithDegradation);
  ASSERT_TRUE(result.profile_binding_committed);
  ASSERT_EQ(result.affected_viewports.size(), 1u);
  EXPECT_TRUE(result.affected_viewports[0].landing_presented);
  EXPECT_FALSE(result.affected_viewports[0].native_verified);
  EXPECT_NE(BrowserView::GetBrowserViewForBrowser(old_host), nullptr);

  const ViewportRecord *degraded =
      service_->state().FindViewport(ViewportId(view_->viewport_id()));
  ASSERT_NE(degraded, nullptr);
  EXPECT_EQ(degraded->native_presentation_verification,
            workspace::NativePresentationVerification::kUnverified);
  const TangentInvariantResult unverified = TangentInvariants::Check();
  EXPECT_FALSE(unverified.ok());
  EXPECT_TRUE(
      std::ranges::any_of(unverified.errors, [](const std::string &error) {
        return error.find("native presentation is unverified") !=
               std::string::npos;
      }));

  base::test::TestFuture<RefreshOutcome> refreshed;
  service_->RefreshPresentation(view_->viewport_id(), refreshed.GetCallback());
  EXPECT_EQ(refreshed.Get(), RefreshOutcome::kRefreshed);
  EXPECT_EQ(service_->state()
                .FindViewport(ViewportId(view_->viewport_id()))
                ->native_presentation_verification,
            workspace::NativePresentationVerification::kVerified);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    RealProfileCreationStoresTrimmedNameOpensNoBrowserAndFiltersOmitted) {
  auto browser_count = [] {
    size_t count = 0;
    for (BrowserWindowInterface *ignored : GetAllBrowserWindowInterfaces()) {
      static_cast<void>(ignored);
      ++count;
    }
    return count;
  };
  ProfileManager *manager = g_browser_process->profile_manager();
  ASSERT_NE(manager, nullptr);
  ProfileAttributesStorage &storage = manager->GetProfileAttributesStorage();
  // Drain fixture startup so an unrelated deferred Tangent host cannot race
  // the Browser-count receipt below.
  base::RunLoop().RunUntilIdle();
  const size_t before_browsers = browser_count();
  const uint64_t projection_before =
      view_->profile_projection_revision_for_testing();

  view_->OnGpuiEvent(DraftOpenedEvent(17));
  view_->OnGpuiEvent(TypedEvent("profile_creation_sheet_opened"));
  const size_t catalog_before_nested_submit =
      service_->CatalogSnapshot().spaces.size();
  base::ListValue blocked_colors;
  blocked_colors.Append("#123456");
  base::DictValue blocked_submit;
  blocked_submit.Set("type", "space_create_submitted");
  blocked_submit.Set("generation", 17);
  blocked_submit.Set("name", "Must not commit underneath");
  blocked_submit.Set("icon", "phosphor:house");
  blocked_submit.Set("profile_key", profile_key_);
  blocked_submit.Set("colors", std::move(blocked_colors));
  blocked_submit.Set("grain", 0.0);
  blocked_submit.Set("appearance", 0);
  blocked_submit.Set("translucency", 0.0);
  view_->OnGpuiEvent(EventJson(std::move(blocked_submit)));
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(service_->CatalogSnapshot().spaces.size(),
            catalog_before_nested_submit);
  EXPECT_FALSE(view_->ProfileCreationCallbackActiveForTesting());

  base::DictValue profile_request;
  profile_request.Set("type", "profile_create_requested");
  profile_request.Set("generation", 73);
  profile_request.Set("name", "  Tangent Profile Exact  ");
  profile_request.Set("draft_generation", 17);
  view_->OnGpuiEvent(EventJson(std::move(profile_request)));

  ProfileAttributesEntry *created = nullptr;
  ASSERT_TRUE(base::test::RunUntil([&] {
    for (ProfileAttributesEntry *entry :
         storage.GetAllProfilesAttributesSortedForDisplay()) {
      if (entry->GetName() == u"Tangent Profile Exact") {
        created = entry;
        return true;
      }
    }
    return false;
  }));
  ASSERT_NE(created, nullptr);
  EXPECT_GT(view_->profile_projection_revision_for_testing(),
            projection_before);
  EXPECT_EQ(browser_count(), before_browsers);
  const std::string created_key = created->GetPath().BaseName().AsUTF8Unsafe();
  EXPECT_TRUE(std::ranges::contains(view_->VisibleProfileKeysForTesting(),
                                    created_key));

  created->SetIsOmitted(true);
  EXPECT_FALSE(std::ranges::contains(view_->VisibleProfileKeysForTesting(),
                                     created_key));
  created->SetIsOmitted(false);

  // Chromium reports creation failure only as a null callback result.
  view_->InvokeDraftProfileCreationCallbackForTesting(
      /*sheet_generation=*/81, /*draft_generation=*/17, nullptr,
      /*close_before_callback=*/false);
  EXPECT_FALSE(view_->ProfileCreationCallbackActiveForTesting());
  // Closing after submit invalidates the callback generation. A late success
  // may leave its real profile intact but cannot target the abandoned draft.
  view_->InvokeDraftProfileCreationCallbackForTesting(
      /*sheet_generation=*/82, /*draft_generation=*/17,
      manager->GetProfileByPath(created->GetPath()),
      /*close_before_callback=*/true);
  EXPECT_FALSE(view_->ProfileCreationCallbackActiveForTesting());

  view_->OnGpuiEvent(TypedEvent("profile_creation_sheet_closed"));
  view_->OnGpuiEvent(TypedEvent("space_draft_closed"));

  // Projection freshness belongs to ProfileAttributesStorage observation, not
  // to the command callback that happened to create the first profile. Add a
  // late storage entry after every FTUX generation is closed and require an
  // independent projection receipt. Extra visible windows and internal hosts
  // must not multiply this process-global push.
  ASSERT_NE(AddViewport(), nullptr);
  ASSERT_NE(AddViewport(), nullptr);
  base::RunLoop().RunUntilIdle();
  const uint64_t late_projection_before =
      view_->profile_projection_revision_for_testing();
  size_t profile_pushes = 0;
  size_t space_pushes = 0;
  SetProfilesPushCallbackForTesting(base::BindRepeating(
      [](size_t *count, size_t) { ++*count; }, &profile_pushes));
  SetSpacesPushCallbackForTesting(base::BindRepeating(
      [](size_t *count, size_t) { ++*count; }, &space_pushes));
  const base::FilePath late_path =
      manager->GenerateNextProfileDirectoryPath();
  ProfileAttributesInitParams late;
  late.profile_path = late_path;
  late.profile_name = u"Late Projection";
  storage.AddProfile(std::move(late));
  SetProfilesPushCallbackForTesting({});
  SetSpacesPushCallbackForTesting({});
  EXPECT_EQ(profile_pushes, 1u)
      << "one ProfileAttributesStorage mutation has one process projection";
  EXPECT_EQ(space_pushes, 0u)
      << "spaces carry profile keys, never copied profile-name conclusions";
  ASSERT_TRUE(base::test::RunUntil([&] {
    return view_->profile_projection_revision_for_testing() >
           late_projection_before;
  }));
  EXPECT_TRUE(std::ranges::contains(view_->VisibleProfileKeysForTesting(),
                                    late_path.BaseName().AsUTF8Unsafe()));
  storage.RemoveProfile(late_path);
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ProfileCreationPolicyDenialCreatesNothing) {
  ProfileAttributesStorage &storage =
      g_browser_process->profile_manager()->GetProfileAttributesStorage();
  const size_t before =
      storage.GetAllProfilesAttributesSortedForDisplay().size();
  PrefService *local_state = g_browser_process->local_state();
  const bool previous =
      local_state->GetBoolean(prefs::kBrowserAddPersonEnabled);
  local_state->SetBoolean(prefs::kBrowserAddPersonEnabled, false);

  view_->OnGpuiEvent(DraftOpenedEvent(19));
  view_->OnGpuiEvent(TypedEvent("profile_creation_sheet_opened"));
  base::DictValue denied_request;
  denied_request.Set("type", "profile_create_requested");
  denied_request.Set("generation", 91);
  denied_request.Set("name", "Denied Profile");
  denied_request.Set("draft_generation", 19);
  view_->OnGpuiEvent(EventJson(std::move(denied_request)));
  base::RunLoop().RunUntilIdle();

  EXPECT_EQ(storage.GetAllProfilesAttributesSortedForDisplay().size(), before);
  local_state->SetBoolean(prefs::kBrowserAddPersonEnabled, previous);
  view_->OnGpuiEvent(TypedEvent("profile_creation_sheet_closed"));
  view_->OnGpuiEvent(TypedEvent("space_draft_closed"));
}

// One startup-space fact, also for a window opened with nothing focused (the
// Dock). A focused Incognito window never offers its ephemeral SpaceId.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       StartupSpaceIsTheLastFocusedDurableSpace) {
  const std::string first = base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string second = base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(first), nullptr);
  ASSERT_NE(AddBoundSpace(second), nullptr);
  base::test::TestFuture<Status> focused;
  service_->SetFocusedViewport(view_->viewport_id(), focused.GetCallback());
  ASSERT_EQ(focused.Get(), Status::kOk);
  SelectSpace(first);
  EXPECT_EQ(service_->InitialSpaceId(), first);
  SelectSpace(second);
  EXPECT_EQ(service_->InitialSpaceId(), second);

  // Every window loses focus, as when the last window closes and the Dock
  // opens a new one: the last focused space stands.
  base::test::TestFuture<Status> cleared;
  service_->ClearFocusedViewport(view_->viewport_id(), cleared.GetCallback());
  ASSERT_EQ(cleared.Get(), Status::kOk);
  EXPECT_EQ(service_->InitialSpaceId(), second);

  Browser *incognito =
      BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
  ASSERT_NE(incognito, nullptr);
  auto *incognito_view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(incognito));
  ASSERT_NE(incognito_view, nullptr);
  incognito_view->InitializeWorkspaceViewportForTesting();
  base::RunLoop().RunUntilIdle();
  const std::string ephemeral =
      service_->CommittedSpaceId(incognito_view->viewport_id());
  ASSERT_FALSE(ephemeral.empty());
  base::test::TestFuture<Status> incognito_focused;
  service_->SetFocusedViewport(incognito_view->viewport_id(),
                               incognito_focused.GetCallback());
  ASSERT_EQ(incognito_focused.Get(), Status::kOk);
  EXPECT_EQ(service_->InitialSpaceId(), second);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       OnlyAnIncognitoWindowIsSealed) {
  std::vector<uintptr_t> sealed_handles;
  SetSealPushCallbackForTesting(base::BindRepeating(
      [](std::vector<uintptr_t> *handles, uintptr_t handle) {
        handles->push_back(handle);
      },
      &sealed_handles));

  // A durable window never seals, whatever it displays.
  view_->SyncSpaceWindowStateToGpui();
  EXPECT_TRUE(sealed_handles.empty());

  // GPUI creates an Incognito window sealed. A sync of space state before the
  // ephemeral space commits must not unseal it. The seal is one-way: the only
  // seal pushes name this window, after its space commits.
  Browser *incognito =
      BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
  ASSERT_NE(incognito, nullptr);
  auto *incognito_view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(incognito));
  ASSERT_NE(incognito_view, nullptr);
  incognito_view->InitializeWorkspaceViewportForTesting();
  base::RunLoop().RunUntilIdle();
  const std::string space_id =
      service_->CommittedSpaceId(incognito_view->viewport_id());
  ASSERT_FALSE(space_id.empty());
  sealed_handles.clear();
  incognito_view->SyncSpaceWindowStateToGpui();
  ASSERT_EQ(sealed_handles.size(), 1u);
  const uintptr_t incognito_handle = sealed_handles.front();
  EXPECT_NE(incognito_handle, 0u);

  sealed_handles.clear();
  view_->SyncSpaceWindowStateToGpui();
  EXPECT_TRUE(sealed_handles.empty());
  SetSealPushCallbackForTesting({});
  ExpectSystemInvariants();
}

// A window whose tab another window took shows RemoteActive. Its URL bar must
// not keep the lost tab's URL.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       AWindowThatLostItsTabClearsItsUrlBar) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab_id =
      AddTab(host, /*foreground=*/true, GURL("data:text/html,lost-tab"));
  content::WebContents *contents =
      host->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(content::WaitForLoadStop(contents));
  SelectSpace(space_id);
  SelectTab(tab_id);
  ExpectSingle(space_id, tab_id, host);

  std::vector<std::pair<uintptr_t, std::string>> pushes;
  SetPagePushCallbackForTesting(base::BindRepeating(
      [](std::vector<std::pair<uintptr_t, std::string>> *out, uintptr_t handle,
         const std::string &url,
         uint8_t /*security_level*/) { out->emplace_back(handle, url); },
      &pushes));
  view_->tabs_projection().SyncTabs();
  ASSERT_EQ(pushes.size(), 1u);
  const uintptr_t handle = pushes.front().first;
  ASSERT_FALSE(pushes.front().second.empty());

  TangentBrowserView *taker = AddViewport();
  base::test::TestFuture<SelectionOutcome> taker_space;
  service_->SelectSpace(taker->viewport_id(), space_id,
                        taker_space.GetCallback());
  ASSERT_EQ(taker_space.Get(), SelectionOutcome::kCommitted);
  base::test::TestFuture<TabSelectionOutcome> taken;
  service_->SelectTab(taker->viewport_id(), TabTarget(tab_id),
                      taken.GetCallback());
  ASSERT_EQ(taken.Get(), TabSelectionOutcome::kSelected);
  base::RunLoop().RunUntilIdle();
  ASSERT_EQ(view_->ProjectCommittedSurfaceForTesting(),
            TangentBrowserView::CommittedSurface::kRemoteActive);

  pushes.clear();
  view_->tabs_projection().SyncTabs();
  const auto own = std::ranges::find_if(
      pushes, [&](const auto &push) { return push.first == handle; });
  ASSERT_NE(own, pushes.end());
  EXPECT_EQ(own->second, std::string());

  SetPagePushCallbackForTesting({});

  // A current-tab command from the empty window must not navigate the
  // space host's active tab, which the other window now displays.
  const GURL original = contents->GetLastCommittedURL();
  const GURL destination("data:text/html,new-local-page");
  view_->OpenGpuiUrl("current", destination);
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(service_->DisplayedContents(taker->viewport_id()), contents);
  EXPECT_EQ(contents->GetVisibleURL(), original);
  auto *local = service_->DisplayedContents(view_->viewport_id());
  ASSERT_TRUE(local);
  ASSERT_NE(local, contents);
  ASSERT_TRUE(content::WaitForLoadStop(local));
  EXPECT_EQ(local->GetLastCommittedURL(), destination);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       QuitRunsSilentBeforeUnloadWithoutChangingTabs) {
  const std::string shown_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string hidden_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *shown_host = AddBoundSpace(shown_space);
  Browser *hidden_host = AddBoundSpace(hidden_space);
  ASSERT_TRUE(shown_host);
  ASSERT_TRUE(hidden_host);
  const auto shown_tab = AddTab(shown_host, true);
  AddTab(hidden_host, true,
         GURL("data:text/html,<script>addEventListener('beforeunload', () => {"
              "document.title = 'ran';});</script>hidden"));
  auto *contents = hidden_host->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(content::WaitForLoadStop(contents));
  content::PrepContentsForBeforeUnloadTest(contents);
  SelectSpace(shown_space);
  SelectTab(shown_tab);
  ExpectSingle(shown_space, shown_tab, shown_host);

  base::test::TestFuture<bool> confirmed;
  ASSERT_TRUE(UnloadController::From(hidden_host)->RunBeforeUnloadForShutdown(
      /*skip_beforeunload=*/false, confirmed.GetRepeatingCallback()));
  EXPECT_TRUE(confirmed.Get());
  EXPECT_EQ("ran", content::EvalJs(contents, "document.title"));
  ExpectSingle(shown_space, shown_tab, shown_host);
  ExpectSystemInvariants();
}

// A real confirmation brings the hidden tab into view before the native
// prompt opens. Staying cancels shutdown and leaves the tab available.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       QuitAsksAHiddenTabsBeforeUnloadInAWindow) {
  const std::string shown_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string hidden_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(shown_space), nullptr);
  Browser *hidden_host = AddBoundSpace(hidden_space);
  ASSERT_NE(hidden_host, nullptr);
  const std::string tab_id = AddTab(
      hidden_host, /*foreground=*/true,
      GURL("data:text/html,<script>addEventListener('beforeunload', e => {"
           "e.preventDefault(); e.returnValue = '';});</script>hidden"));
  content::WebContents *contents =
      hidden_host->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(content::WaitForLoadStop(contents));
  content::PrepContentsForBeforeUnloadTest(contents);
  SelectSpace(shown_space);
  ASSERT_EQ(service_->CommittedSpaceId(view_->viewport_id()), shown_space);

  // Outside quit, the hidden-host gate still holds.
  UnloadController *unload = UnloadController::From(hidden_host);
  EXPECT_FALSE(unload->TabsNeedBeforeUnloadFired());

  base::test::TestFuture<bool> confirmed;
  ASSERT_TRUE(unload->RunBeforeUnloadForShutdown(
      /*skip_beforeunload=*/false, confirmed.GetRepeatingCallback()));
  // beforeunload is always app-modal, the native alert on macOS
  // (TabModalDialogManager::RunBeforeUnloadDialog); the tab-modal manager
  // never shows it.
  javascript_dialogs::AppModalDialogController *dialog =
      ui_test_utils::WaitForAppModalDialog();
  ASSERT_NE(dialog, nullptr);
  EXPECT_TRUE(dialog->is_before_unload_dialog());

  // The prompt is attached to the window now showing its tab.
  EXPECT_EQ(service_->CommittedSpaceId(view_->viewport_id()), hidden_space);
  ExpectSingle(hidden_space, tab_id, hidden_host);

  dialog->view()->CancelAppModalDialog();
  EXPECT_FALSE(confirmed.Get());
  ExpectSystemInvariants();

  // Quitting again asks again, and leaving confirms the close. The handler
  // stays armed after a stay, so without this the harness's own quit would
  // ask it with nobody to answer.
  base::test::TestFuture<bool> left;
  ASSERT_TRUE(unload->RunBeforeUnloadForShutdown(
      /*skip_beforeunload=*/false, left.GetRepeatingCallback()));
  dialog = ui_test_utils::WaitForAppModalDialog();
  ASSERT_NE(dialog, nullptr);
  EXPECT_TRUE(dialog->is_before_unload_dialog());
  dialog->view()->AcceptAppModalDialog();
  EXPECT_TRUE(left.Get());
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       IncognitoViewportCreatesAndClosesASplit) {
  Browser *incognito =
      BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
  ASSERT_NE(incognito, nullptr);
  ASSERT_TRUE(incognito->GetProfile()->IsOffTheRecord());
  auto *incognito_view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(incognito));
  ASSERT_NE(incognito_view, nullptr);
  incognito_view->InitializeWorkspaceViewportForTesting();
  base::RunLoop().RunUntilIdle();
  const std::string viewport_id = incognito_view->viewport_id();
  const std::string space_id = service_->CommittedSpaceId(viewport_id);
  ASSERT_FALSE(space_id.empty());
  ASSERT_EQ(service_->SpaceHostBrowser(space_id), incognito);

  // An Incognito space's key is its runtime key, never the profile's base name,
  // so its splits work like any other's.
  const workspace::ProfileKey runtime_key(
      ProfileRuntimeKey(incognito->GetProfile()));
  ASSERT_NE(runtime_key.value(), profile_key_);
  const std::string first_tab = AddTab(incognito, /*foreground=*/true);
  const std::string second_tab = AddTab(incognito, /*foreground=*/false);
  base::test::TestFuture<TabSelectionOutcome> selected;
  service_->SelectTab(viewport_id,
                      workspace::TabTarget{runtime_key, TabId(first_tab)},
                      selected.GetCallback());
  ASSERT_EQ(selected.Get(), TabSelectionOutcome::kSelected);

  base::test::TestFuture<TabSelectionOutcome> split;
  service_->CreateSplit(viewport_id,
                        workspace::TabTarget{runtime_key, TabId(second_tab)},
                        split.GetCallback());
  ASSERT_EQ(split.Get(), TabSelectionOutcome::kSelected);
  TabStripModel *model = incognito->tab_strip_model();
  const int first_index = model->GetIndexOfWebContents(
      service_->DisplayedContents(viewport_id));
  ASSERT_NE(first_index, TabStripModel::kNoTab);
  const std::optional<split_tabs::SplitTabId> split_id =
      model->GetSplitForTab(first_index);
  ASSERT_TRUE(split_id.has_value());
  const ViewportRecord *record =
      service_->state().FindViewport(ViewportId(viewport_id));
  ASSERT_NE(record, nullptr);
  ASSERT_TRUE(record->displayed);
  ASSERT_NE(std::get_if<DisplayedSplit>(&*record->displayed), nullptr);

  base::test::TestFuture<TabSelectionOutcome> closed;
  service_->CloseSplit(viewport_id,
                       workspace::TabTarget{runtime_key, TabId(first_tab)},
                       closed.GetCallback());
  ASSERT_EQ(closed.Get(), TabSelectionOutcome::kSelected);
  for (int index = 0; index < model->count(); ++index) {
    EXPECT_FALSE(model->GetSplitForTab(index).has_value());
  }
  record = service_->state().FindViewport(ViewportId(viewport_id));
  ASSERT_NE(record, nullptr);
  ASSERT_TRUE(record->displayed);
  EXPECT_NE(std::get_if<DisplayedTab>(&*record->displayed), nullptr);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       IncognitoWindowUsesTangentChrome) {
  base::RunLoop().RunUntilIdle();
  size_t regular_tabs_before = std::numeric_limits<size_t>::max();
  SetTabsPushCallbackForTesting(
      base::BindRepeating([](size_t *count, size_t pushed) { *count = pushed; },
                          &regular_tabs_before));
  view_->tabs_projection().SyncTabs();
  SetTabsPushCallbackForTesting({});
  ASSERT_NE(regular_tabs_before, std::numeric_limits<size_t>::max());

  base::FilePath user_data_dir;
  ASSERT_TRUE(base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir));
  const base::FilePath spaces_path = user_data_dir.Append("TangentSpaces.json");
  const std::optional<std::string> spaces_before =
      ReadOptionalFile(spaces_path);
  bookmarks::BookmarkModel *durable_bookmarks =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  ASSERT_NE(durable_bookmarks, nullptr);
  ASSERT_TRUE(durable_bookmarks->loaded());
  const size_t bookmark_nodes_before =
      durable_bookmarks->GetTotalNumberOfUrlsAndFoldersIncludingManagedNodes();
  const size_t durable_space_count = service_->CatalogSnapshot().spaces.size();

  Browser *incognito =
      BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
  ASSERT_NE(incognito, nullptr);
  ASSERT_TRUE(incognito->GetProfile()->IsOffTheRecord());
  BrowserView *incognito_view =
      BrowserView::GetBrowserViewForBrowser(incognito);
  ASSERT_NE(incognito_view, nullptr);
  TangentBrowserView *tangent_incognito_view =
      views::AsViewClass<TangentBrowserView>(incognito_view);
  ASSERT_NE(tangent_incognito_view, nullptr);
  EXPECT_EQ(GetInternalBrowserRole(incognito->GetSessionID().id()),
            InternalBrowserRole::kEphemeralViewport);
  extensions::BrowserExtensionWindowController *physical_controller =
      extensions::BrowserExtensionWindowController::From(incognito);
  ASSERT_NE(physical_controller, nullptr);
  bool physical_controller_listed = false;
  for (extensions::WindowController *controller :
       *extensions::WindowControllerList::GetInstance()) {
    physical_controller_listed |= controller == physical_controller;
  }
  EXPECT_FALSE(physical_controller_listed);
  ASSERT_NE(incognito->tab_strip_model()->GetActiveWebContents(), nullptr);
  EXPECT_EQ(
      incognito->tab_strip_model()->GetActiveWebContents()->GetBrowserContext(),
      incognito->GetProfile());
  tangent_incognito_view->InitializeWorkspaceViewportForTesting();
  base::RunLoop().RunUntilIdle();
  size_t incognito_tabs = std::numeric_limits<size_t>::max();
  SetTabsPushCallbackForTesting(base::BindRepeating(
      [](size_t *count, size_t pushed) { *count = pushed; }, &incognito_tabs));
  tangent_incognito_view->tabs_projection().SyncTabs();
  SetTabsPushCallbackForTesting({});
  EXPECT_EQ(incognito_tabs,
            static_cast<size_t>(incognito->tab_strip_model()->count()));
  size_t regular_tabs_while_incognito = std::numeric_limits<size_t>::max();
  SetTabsPushCallbackForTesting(
      base::BindRepeating([](size_t *count, size_t pushed) { *count = pushed; },
                          &regular_tabs_while_incognito));
  view_->tabs_projection().SyncTabs();
  SetTabsPushCallbackForTesting({});
  EXPECT_EQ(regular_tabs_while_incognito, regular_tabs_before);

  const std::string viewport_id = tangent_incognito_view->viewport_id();
  const std::string space_id = service_->CommittedSpaceId(viewport_id);
  ASSERT_FALSE(space_id.empty());
  const std::optional<workspace::SpaceRecord> ephemeral =
      service_->FindSpace(space_id);
  ASSERT_TRUE(ephemeral);
  EXPECT_EQ(ephemeral->lifetime, workspace::SpaceLifetime::kEphemeral);
  EXPECT_EQ(ephemeral->ephemeral_owner, workspace::ViewportId(viewport_id));
  EXPECT_EQ(ephemeral->profile_key.value(),
            ProfileRuntimeKey(incognito->GetProfile()));
  EXPECT_NE(ephemeral->profile_key.value(), profile_key_);
  ASSERT_TRUE(ephemeral->host);
  EXPECT_EQ(TangentPresenterManager::GetInstance()->ResolveHostBrowser(
                *ephemeral->host),
            incognito);
  EXPECT_EQ(service_->CatalogSnapshot().spaces.size(), durable_space_count + 1);
  const base::Uuid uuid = base::Uuid::ParseLowercase(space_id);
  ASSERT_TRUE(uuid.is_valid());
  TangentSavedTabBridge *otr_saved_bridge =
      TangentSavedTabBridge::GetForProfile(incognito->GetProfile());
  EXPECT_EQ(otr_saved_bridge, nullptr);
  // Adversarial probe: if the OTR gateway is accidentally opened, exercise
  // the first durable mutation so the authority-count assertion below proves
  // the no-write claim rather than passing vacuously.
  if (otr_saved_bridge) {
    EXPECT_TRUE(otr_saved_bridge->AddRow(
        uuid, "Incognito", GURL("https://sealed-write.invalid/"), u"forbidden",
        std::nullopt, base::Uuid::GenerateRandomV4()));
  }
  EXPECT_EQ(SessionServiceFactory::GetForProfile(incognito->GetProfile()),
            nullptr);
  EXPECT_EQ(TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
                incognito->GetProfile()),
            nullptr);

  const std::optional<LogicalWindowSnapshot> incognito_logical =
      ExtensionTopology::GetInstance()->WindowForSpaceAndProfile(
          SpaceUuid(uuid), incognito->GetProfile());
  ASSERT_TRUE(incognito_logical);
  EXPECT_FALSE(ExtensionTopology::GetInstance()->WindowForSpaceAndProfile(
      SpaceUuid(uuid), browser()->GetProfile()));
  const std::string regular_space_id =
      service_->CommittedSpaceId(view_->viewport_id());
  const base::Uuid regular_uuid = base::Uuid::ParseLowercase(regular_space_id);
  ASSERT_TRUE(regular_uuid.is_valid());
  const std::optional<LogicalWindowSnapshot> regular_logical =
      ExtensionTopology::GetInstance()->WindowForSpaceAndProfile(
          SpaceUuid(regular_uuid), browser()->GetProfile());
  ASSERT_TRUE(regular_logical);

  const auto contains_window = [](const base::ListValue &windows, int id) {
    return std::ranges::any_of(windows, [id](const base::Value &value) {
      return value.is_dict() &&
             value.GetDict().FindInt(extension_misc::kId).value_or(-1) == id;
    });
  };
  const auto window_values = [](Profile *profile, bool include_incognito) {
    return TangentExtensionApi::CreateAllWindowValues(
        profile, include_incognito, /*extension=*/nullptr,
        extensions::WindowController::kDontPopulateTabs,
        extensions::mojom::ContextType::kUnspecified);
  };
  const base::ListValue regular_split =
      window_values(browser()->GetProfile(), /*include_incognito=*/false);
  const base::ListValue regular_spanning =
      window_values(browser()->GetProfile(), /*include_incognito=*/true);
  const base::ListValue otr_split =
      window_values(incognito->GetProfile(), /*include_incognito=*/false);
  EXPECT_FALSE(contains_window(regular_split, incognito_logical->id.value()));
  EXPECT_TRUE(contains_window(regular_spanning, incognito_logical->id.value()));
  EXPECT_TRUE(contains_window(otr_split, incognito_logical->id.value()));
  EXPECT_FALSE(contains_window(otr_split, regular_logical->id.value()));
  EXPECT_EQ(ReadOptionalFile(spaces_path), spaces_before);
  EXPECT_EQ(
      durable_bookmarks->GetTotalNumberOfUrlsAndFoldersIncludingManagedNodes(),
      bookmark_nodes_before);

  incognito->GetWindow()->Close();
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return service_->FindSpace(space_id) == std::nullopt; }));
  EXPECT_FALSE(
      ExtensionTopology::GetInstance()->WindowById(incognito_logical->id));
  EXPECT_EQ(service_->CatalogSnapshot().spaces.size(), durable_space_count);
  EXPECT_EQ(ReadOptionalFile(spaces_path), spaces_before);
  EXPECT_EQ(
      durable_bookmarks->GetTotalNumberOfUrlsAndFoldersIncludingManagedNodes(),
      bookmark_nodes_before);
}

}  // namespace tangent::presentation_test
