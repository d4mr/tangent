// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

#include "base/auto_reset.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/protected_media_test.h"
#include "base/environment.h"
#include "base/no_destructor.h"
#include "base/strings/stringprintf.h"
#include "base/task/bind_post_task.h"
#include "base/strings/sys_string_conversions.h"
#include "components/viz/common/frame_sinks/copy_output_result.h"
#include "content/public/browser/render_widget_host_view.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"

namespace tangent::presentation_test {

// peek.md "Command routing": page commands prefer the viewport's attached Peek.
// Each family below runs through the window's one command entry (the key path,
// or the palette's browser_command event), first with a Peek attached over a
// displayed favourite, then with that Peek dismissed. The anchor and the Peek
// are on different hosts so per-host zoom tells them apart.
class TangentPeekPageCommandTest : public TangentPeekNavigationBrowserTest {
protected:
  void RunFromPalette(int command) {
    base::DictValue palette;
    palette.Set("type", "browser_command");
    palette.Set("command", command);
    view_->OnGpuiEvent(EventJson(std::move(palette)));
  }

  static bool FindActive(content::WebContents *contents) {
    find_in_page::FindTabHelper *helper =
        find_in_page::FindTabHelper::FromWebContents(contents);
    return helper && helper->find_ui_active();
  }

  // The last surfaces push to this window's GPUI.
  void RecordSurfacePushes() {
    SetSurfacesPushCallbackForTesting(base::BindLambdaForTesting(
        [this](uintptr_t handle, const std::vector<GpuiSurfaceInfo> &rows) {
          if (handle != view_->gpui_handle()) {
            return;
          }
          pushed_surfaces_.clear();
          for (const GpuiSurfaceInfo &row : rows) {
            pushed_surfaces_.push_back({row.id, row.pane, row.kind});
          }
        }));
  }

  struct PushedSurface {
    uint64_t id = 0;
    uint32_t pane = 0;
    GpuiSurfaceKind kind = GpuiSurfaceKind::kPermission;
  };

  // The find surface this window shows over its Peek, or 0.
  uint64_t PeekFindPushed() const {
    for (const PushedSurface &row : pushed_surfaces_) {
      if (row.pane == kGpuiSurfacePanePeek && row.kind == GpuiSurfaceKind::kFind) {
        return row.id;
      }
    }
    return 0;
  }

  static const surfaces::FindFacts *FindOn(content::WebContents *contents,
                                           uint64_t id,
                                           std::vector<surfaces::Surface> &live) {
    live = surfaces::TangentTabSurfaces::SurfacesOf(contents);
    for (const surfaces::Surface &surface : live) {
      if (surface.id.value() == id) {
        return std::get_if<surfaces::FindFacts>(&surface.facts);
      }
    }
    return nullptr;
  }

  // Runs Find from a key or the palette with a Peek attached, then with it
  // dismissed. With a Peek attached the window shows the Peek's own find bar
  // over the Peek (its Peek pane), the bar's query searches the Peek's page,
  // and the page under the Peek keeps no find.
  void ExpectFindFollowsTheAttachedPeek(bool from_palette) {
    const auto run = [&] {
      if (from_palette) {
        RunFromPalette(IDC_FIND);
      } else {
        chrome::ExecuteCommand(browser(), IDC_FIND);
      }
    };
    surfaces::SurfaceAudit::EnsureStarted();
    RecordSurfacePushes();
    AttachedPeek peek;
    ASSERT_NO_FATAL_FAILURE(AttachPeek(&peek));
    const std::map<std::string, int> unowned_before =
        surfaces::SurfaceAudit::UnownedCountsForTesting();

    run();
    ASSERT_TRUE(base::test::RunUntil([&] { return PeekFindPushed() != 0; }))
        << "the window must show a find bar over the attached Peek";
    const uint64_t find_id = PeekFindPushed();
    std::vector<surfaces::Surface> live;
    EXPECT_NE(FindOn(peek.peek, find_id, live), nullptr)
        << "the bar over the Peek is the Peek page's own find";
    EXPECT_TRUE(FindActive(peek.peek));
    EXPECT_FALSE(FindActive(peek.anchor))
        << "Find must leave the page under the Peek alone";

    // Typing in the bar searches the Peek's page: the GPUI answer reaches the
    // Peek's find, and Chromium's count comes back as its facts.
    base::DictValue typed;
    typed.Set("type", "surface_action");
    typed.Set("id", base::NumberToString(find_id));
    typed.Set("action", "find");
    typed.Set("query", "only in the peek");
    view_->OnGpuiEvent(EventJson(std::move(typed)));
    EXPECT_TRUE(base::test::RunUntil([&] {
      const surfaces::FindFacts *facts = FindOn(peek.peek, find_id, live);
      return facts && facts->final_update && facts->match_count == 1;
    })) << "the Peek bar's query must find in the Peek's page";
    base::RunLoop().RunUntilIdle();
    EXPECT_TRUE(FindActive(peek.peek)) << "nothing may end a shown find bar";
    EXPECT_EQ(surfaces::SurfaceAudit::UnownedCountsForTesting(),
              unowned_before)
        << "a find bar over a Peek is displayable";

    ASSERT_NO_FATAL_FAILURE(DismissPeek(peek));
    EXPECT_TRUE(base::test::RunUntil([&] { return PeekFindPushed() == 0; }))
        << "a dismissed Peek takes its find bar with it";
    run();
    EXPECT_TRUE(base::test::RunUntil([&] { return FindActive(peek.anchor); }))
        << "with no Peek, Find opens on the displayed page";
    ExpectSystemInvariants();
  }

  void TearDownOnMainThread() override {
    SetSurfacesPushCallbackForTesting({});
    SetZoomPushCallbackForTesting({});
    TangentPeekNavigationBrowserTest::TearDownOnMainThread();
  }

  std::vector<PushedSurface> pushed_surfaces_;
};

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       FairPlayFollowsPinnedTabAndFavoriteAcrossWindows) {
  ASSERT_TRUE(embedded_https_test_server().Start());
  const auto url = embedded_https_test_server().GetURL("/title2.html");
  const auto space = base::Uuid::GenerateRandomV4();
  const auto space_id = space.AsLowercaseString();
  Browser* host = AddBoundSpace(space_id);
  ASSERT_TRUE(host);
  auto tab = AddTab(host, true, url);
  SelectSpace(space_id);
  SelectTab(tab);
  auto* page = view_->EffectiveActiveWebContents();
  ASSERT_TRUE(page && content::WaitForLoadStop(page));
  auto* bridge = TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_TRUE(bridge);
  auto saved = bridge->AddRow(space, "Test", url, u"Player", std::nullopt,
                              base::Uuid::ParseLowercase(tab));
  ASSERT_TRUE(saved);
  auto sibling = AddTab(host, false);
  auto* second = AddViewport();
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(second->viewport_id(), space_id, selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  base::test::TestFuture<TabSelectionOutcome> other;
  service_->SelectTab(second->viewport_id(), TabTarget(sibling), other.GetCallback());
  ASSERT_EQ(other.Get(), TabSelectionOutcome::kSelected);
  SelectTab(tab);
  auto* untouched = second->EffectiveActiveWebContents();
  ASSERT_TRUE(untouched && untouched != page);
  NSWindow* first_window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  NSWindow* second_window = second->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  NSString* title = @"This video needs Apple FairPlay";
  ASSERT_NO_FATAL_FAILURE(media_test::Refuse(page->GetPrimaryMainFrame()));
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return control_test::Find(first_window, title) != nil; }));
  EXPECT_FALSE(control_test::Find(second_window, title));
  ASSERT_TRUE(media_test::Notice(page));
  auto id = media_test::Notice(page)->id;
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorite;
  service_->SetFavorite(SavedTarget(space_id, saved->AsLowercaseString()), tab,
                        true, favorite.GetCallback());
  ASSERT_EQ(favorite.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  SelectTab(tab);
  EXPECT_EQ(second->EffectiveActiveWebContents(), untouched);
  EXPECT_FALSE(media_test::Notice(untouched));
  base::test::TestFuture<TabSelectionOutcome> moved;
  service_->SelectTab(second->viewport_id(), TabTarget(tab), moved.GetCallback());
  ASSERT_EQ(moved.Get(), TabSelectionOutcome::kSelected);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return control_test::Find(second_window, title) &&
           !control_test::Find(first_window, title);
  }));
  ASSERT_EQ(second->EffectiveActiveWebContents(), page);
  ASSERT_TRUE(media_test::Notice(page));
  EXPECT_EQ(id, media_test::Notice(page)->id);
  EXPECT_FALSE(media_test::Notice(untouched));
}

IN_PROC_BROWSER_TEST_F(TangentPeekPageCommandTest,
                       DeleteProfileKeepsFavoriteAndLivePeekInWindow) {
  auto* doomed = CreateProfile(u"Shell only");
  ASSERT_TRUE(doomed);
  const auto path = doomed->GetPath();
  auto* survivor = view_.get();
  auto* shell = BrowserForInterface(CreateBrowser(doomed));
  view_ = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(shell));
  ASSERT_TRUE(view_);
  view_->InitializeWorkspaceViewportForTesting();
  const auto id = view_->viewport_id();
  AttachedPeek shown;
  ASSERT_NO_FATAL_FAILURE(AttachPeek(&shown));
  auto* favorites = service_->FavoritesHostBrowser(id);
  ASSERT_TRUE(favorites);
  const auto space = service_->CommittedSpaceId(id);
  view_ = survivor;
  g_browser_process->profile_manager()->GetDeleteProfileHelper()
      .MaybeScheduleProfileForDeletion(
          path, base::DoNothing(), ProfileMetrics::DELETE_PROFILE_USER_MANAGER);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return IsProfileDirectoryMarkedForDeletion(path); }));
  auto* moved = DisplayContextRegistry::GetInstance()->ViewportBrowserById(id);
  ASSERT_TRUE(moved);
  EXPECT_EQ(moved->GetProfile(), browser()->GetProfile());
  EXPECT_EQ(service_->CommittedSpaceId(id), space);
  EXPECT_EQ(service_->FavoritesHostBrowser(id), favorites);
  EXPECT_EQ(service_->DisplayedContents(id), shown.anchor);
  view_ = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(moved));
  auto* presenter = view_->transplant_controller()->peek_presenter();
  ASSERT_TRUE(presenter && presenter->is_attached());
  EXPECT_EQ(presenter->target().contents, shown.peek);
  EXPECT_TRUE(presenter->VerifyAttached().verified());
  DismissPeek(shown);
  view_ = survivor;
  ExpectSystemInvariants();
}

// Drive the production command and renderer, substituting only the system
// translator so the test needs neither installed models nor a download.
IN_PROC_BROWSER_TEST_F(TangentPeekPageCommandTest,
                       TranslateReopensOnThePeekAndUsesOriginalText) {
  if (@available(macOS 15, *)) {
  } else {
    GTEST_SKIP() << "Apple Translation requires macOS 15";
  }
  AttachedPeek peek;
  ASSERT_NO_FATAL_FAILURE(AttachPeek(&peek));
  ASSERT_TRUE(
      content::ExecJs(peek.anchor, "document.body.textContent = 'anchor'"));
  ASSERT_TRUE(content::ExecJs(peek.peek, R"JS(
    document.body.innerHTML =
        '<p> Hola </p><span>mundo</span><code>code</code><input value="private">';
  )JS"));

  // The shared panel must take Escape before the attached Peek does.
  // Cancellation releases the document so the next command can run.
  auto& api = gpui_bridge_internal::g_api;
  view_->OnGpuiEvent(TypedEvent("translate_page"));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return api.window_handle_key(reinterpret_cast<void*>(view_->gpui_handle()),
                                 true, "tab-selection-escape", nullptr, 0,
                                 false);
  }));
  EXPECT_EQ(
      " Hola ",
      content::EvalJs(peek.peek, "document.querySelector('p').textContent"));

  static base::NoDestructor<std::string> receipt;
  receipt->clear();
  base::AutoReset<decltype(api.window_set_translation)> capture(
      &api.window_set_translation,
      +[](void*, const char*, const char* id, bool on_peek) {
        if (on_peek) {
          *receipt = id;
        }
      });
  base::AutoReset<decltype(api.translate_page)> translate(
      &api.translate_page,
      +[](void* window, void*, const char* input, void* context,
          void (*done)(void*, const char*)) {
        EXPECT_NE(window, nullptr);
        const std::string json(input);
        EXPECT_NE(json.find(R"("peek":true)"), std::string::npos);
        EXPECT_NE(json.find(R"("Hola")"), std::string::npos);
        EXPECT_EQ(json.find("anchor"), std::string::npos);
        EXPECT_EQ(json.find("Hello"), std::string::npos);
        EXPECT_EQ(json.find("private"), std::string::npos);
        EXPECT_EQ(json.find("code"), std::string::npos);
        if (json.find(R"("pair")") == std::string::npos) {
          done(
              context,
              R"({"pair":{"source":"es","target":"en"},"values":["Hello","world"]})");
        } else if (json.find(R"("en")") != std::string::npos) {
          done(
              context,
              R"({"pair":{"source":"es","target":"fr"},"values":["Bonjour","monde"]})");
        } else {
          EXPECT_NE(json.find(R"("fr")"), std::string::npos);
          done(context, R"({"restore":true})");
        }
      });

  view_->OnGpuiEvent(TypedEvent("translate_page"));
  ASSERT_TRUE(base::test::RunUntil([] { return !receipt->empty(); }));
  EXPECT_EQ(
      " Hello ",
      content::EvalJs(peek.peek, "document.querySelector('p').textContent"));
  const std::string first = *receipt;
  const auto click = [&](const std::string& id) {
    view_->OnGpuiEvent(EventJson(
        base::DictValue().Set("type", "translate_page").Set("receipt", id)));
  };
  click(first);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return !receipt->empty() && *receipt != first; }));
  EXPECT_EQ(
      " Bonjour ",
      content::EvalJs(peek.peek, "document.querySelector('p').textContent"));
  ASSERT_TRUE(content::ExecJs(
      peek.peek, "document.querySelector('span').firstChild.data = 'edited'"));
  click(*receipt);
  ASSERT_TRUE(base::test::RunUntil([] { return receipt->empty(); }));
  EXPECT_EQ(" Hola editedcode",
            content::EvalJs(peek.peek, "document.body.textContent"));
  EXPECT_EQ("anchor",
            content::EvalJs(peek.anchor, "document.body.textContent"));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPeekPageCommandTest,
                       OpenInSplitShowsThePageThePeekCameFrom) {
  using control_test::Frames;
  NSWindow* window =
      view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  [window setFrame:NSMakeRect(NSMinX(window.frame), NSMinY(window.frame), 1280,
                              800)
           display:YES];
  const std::string output =
      base::Environment::Create()->GetVar("TANGENT_COMMAND_CAPTURE")
          .value_or("");
  control_test::ChromeControl controls(
      view_, output.empty() ? nil : base::SysUTF8ToNSString(output));
  AttachedPeek peek;
  std::string prior;
  ASSERT_NO_FATAL_FAILURE(AttachPeek(&peek, &prior));
  const std::string space = service_->CommittedSpaceId(view_->viewport_id());
  Browser* host = service_->CommittedSpaceBrowser(view_->viewport_id());
  ASSERT_TRUE(host);
  const GURL came_from = peek.anchor->GetLastCommittedURL();
  const std::string favorite = peek.target.anchor_tab_id.value();
  const std::string peeked = peek.target.peek_tab_id.value();
  // A red stripe down each page's right edge shows how wide it was drawn.
  // Still loading while it is dragged, as a page with a slow image is.
  const auto stripes = [](content::WebContents* page) {
    ASSERT_TRUE(content::ExecJs(page, R"(
      document.body.style.cssText = 'margin:0;height:100vh;overflow:hidden;' +
          'box-sizing:border-box;background:#cde;border-right:24px solid #c22';
      const wait = new Image(); wait.src = '/hung'; document.body.append(wait);
      )", content::EXECUTE_SCRIPT_NO_RESOLVE_PROMISES));
  };
  Frames(1200);
  controls.Save(@"peek");
  controls.Click({.label = @"Open Peek in Split", .shot = @"split-control",
                  .feedback = control_test::Feedback::kCircle});
  ASSERT_TRUE(base::test::RunUntil([&] {
    return Record()->displayed &&
           std::holds_alternative<DisplayedSplit>(*Record()->displayed);
  }));
  const auto* split = std::get_if<DisplayedSplit>(&*Record()->displayed);
  const std::string beside = split->panes[0].tab_id.value();
  ASSERT_TRUE(ExpectSplit(space, beside, peeked, peeked, host));
  EXPECT_NE(beside, prior);
  EXPECT_NE(beside, favorite);
  content::WebContents* left = service_->Resolve(TabTarget(beside)).contents;
  ASSERT_TRUE(content::WaitForLoadStop(left));
  EXPECT_EQ(left->GetLastCommittedURL(), came_from);
  const auto kept = service_->Resolve(TabTarget(favorite));
  ASSERT_TRUE(kept);
  EXPECT_TRUE(kept.is_favorite);
  EXPECT_EQ(kept.contents, peek.anchor);
  ExpectSystemInvariants();

  // Both pages follow the divider at every step of a real drag: the view, the
  // page's own width, and what the page drew.
  content::WebContents* right = peek.peek;
  const auto drawn = [](content::WebContents* page) -> std::string {
    base::test::TestFuture<content::CopyFromSurfaceResult> copied;
    page->GetRenderWidgetHostView()->CopyFromSurface(
        gfx::Rect(), gfx::Size(), base::Seconds(2),
        base::BindPostTaskToCurrentDefault(
            copied.GetCallback<const content::CopyFromSurfaceResult&>()));
    const auto& result = copied.Get();
    if (!result.has_value())
      return base::StringPrintf("no copy %d", int(result.error()));
    const SkBitmap& bitmap = result->bitmap;
    int stripe = 0;
    for (int x = 0; x < bitmap.width(); ++x) {
      const SkColor c = bitmap.getColor(x, bitmap.height() / 2);
      stripe += SkColorGetR(c) > 180 && SkColorGetG(c) < 80;
    }
    return base::StringPrintf("%dx%d stripe %d", bitmap.width(),
                              bitmap.height(), stripe);
  };
  const auto state = [&](content::WebContents* page) {
    return base::StringPrintf(
        "[%s frames %d drawn %s]",
        content::EvalJs(page, "document.visibilityState",
                        content::EXECUTE_SCRIPT_NO_RESOLVE_PROMISES)
            .ExtractString(),
        content::EvalJs(page, R"(new Promise(done => {
              let n = 0; const tick = () => { ++n; requestAnimationFrame(tick); };
              requestAnimationFrame(tick); setTimeout(() => done(n), 200); }))")
            .ExtractInt(),
        drawn(page));
  };
  const auto drag = [&](NSString* shot) {
    stripes(left);
    stripes(right);
    Frames(600);
    LOG(INFO) << "divider " << base::SysNSStringToUTF8(shot) << " before "
              << state(left) << state(right);
    controls.Save([shot stringByAppendingString:@"-rest"]);
    for (int way : {-1, 1}) {
      id divider = control_test::Find(window, @"Resize split");
      ASSERT_TRUE(divider);
      const NSRect grip = [divider accessibilityFrame];
      const NSPoint from = NSMakePoint(NSMidX(grip), NSMidY(grip));
      const int begin = left->GetContainerBounds().width();
      controls.Drag(from, NSMakePoint(from.x + way * 150, from.y), 6,
                    [&](int i) {
        Frames(50);
        const auto width = [](content::WebContents* page) {
          return content::EvalJs(page, "innerWidth",
                                 content::EXECUTE_SCRIPT_NO_RESOLVE_PROMISES)
              .ExtractInt();
        };
        LOG(INFO) << "divider " << base::SysNSStringToUTF8(shot) << " step "
                  << way * i << " views "
                  << left->GetContainerBounds().width() << "+"
                  << right->GetContainerBounds().width() << " pages "
                  << width(left) << "+" << width(right) << " drawn "
                  << drawn(left) << " + " << drawn(right);
        if (i == 3)
          controls.Save([shot stringByAppendingFormat:@"-%d", way]);
      });
      Frames(300);
      EXPECT_NE(left->GetContainerBounds().width(), begin);
      LOG(INFO) << "divider " << base::SysNSStringToUTF8(shot) << " after "
                << way << " " << state(left) << state(right);
      controls.Save([shot stringByAppendingFormat:@"-done%d", way]);
    }
  };
  drag(@"from-peek");

  // The same two addresses as an ordinary split.
  const std::string one = AddTab(host, true, came_from);
  SelectTab(one);
  const std::string two = AddTab(host, false, right->GetLastCommittedURL());
  base::test::TestFuture<TabSelectionOutcome> paired;
  service_->CreateSplit(view_->viewport_id(), TabTarget(two),
                        paired.GetCallback());
  ASSERT_EQ(paired.Get(), TabSelectionOutcome::kSelected);
  left = service_->Resolve(TabTarget(one)).contents;
  right = service_->Resolve(TabTarget(two)).contents;
  ASSERT_TRUE(content::WaitForLoadStop(left));
  ASSERT_TRUE(content::WaitForLoadStop(right));
  drag(@"ordinary");
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPeekPageCommandTest,
                       OpenInSplitLeavesTheOtherWindowsTab) {
  AttachedPeek peek;
  std::string prior;
  ASSERT_NO_FATAL_FAILURE(AttachPeek(&peek, &prior));
  const std::string space = service_->CommittedSpaceId(view_->viewport_id());
  Browser *host = service_->CommittedSpaceBrowser(view_->viewport_id());
  ASSERT_TRUE(host);
  // A foreground open in the first window would dismiss the Peek. Let a
  // real second window activate its own tab in the shared host instead.
  const std::string other = AddTab(host, false);
  auto *second = AddViewport();
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(second->viewport_id(), space, selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  base::test::TestFuture<TabSelectionOutcome> activated;
  service_->SelectTab(second->viewport_id(), TabTarget(other),
                      activated.GetCallback());
  ASSERT_EQ(activated.Get(), TabSelectionOutcome::kSelected);
  base::test::TestFuture<Status> focused;
  service_->SetFocusedViewport(second->viewport_id(), focused.GetCallback());
  ASSERT_EQ(focused.Get(), Status::kOk);
  ASSERT_EQ(host->tab_strip_model()->GetActiveWebContents(),
            service_->Resolve(TabTarget(other)).contents);
  ASSERT_EQ(service_->DisplayedContents(view_->viewport_id()), peek.anchor);
  base::test::TestFuture<workspace::PeekCommandOutcome> result;
  service_->PromotePeekToSplit(peek.target, result.GetCallback());
  ASSERT_EQ(result.Get(), workspace::PeekCommandOutcome::kCommitted);
  const std::string promoted = peek.target.peek_tab_id.value();
  const auto* split = Record()->displayed
                          ? std::get_if<DisplayedSplit>(&*Record()->displayed)
                          : nullptr;
  ASSERT_TRUE(split);
  const std::string beside = split->panes[0].tab_id.value();
  ASSERT_TRUE(ExpectSplit(space, beside, promoted, promoted, host));
  EXPECT_NE(beside, prior);
  EXPECT_NE(beside, other);
  EXPECT_EQ(service_->DisplayedContents(second->viewport_id()),
            service_->Resolve(TabTarget(other)).contents);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPeekPageCommandTest, CmdFFindsInTheAttachedPeek) {
  ExpectFindFollowsTheAttachedPeek(/*from_palette=*/false);
}

IN_PROC_BROWSER_TEST_F(TangentPeekPageCommandTest,
                       PaletteFindFindsInTheAttachedPeek) {
  ExpectFindFollowsTheAttachedPeek(/*from_palette=*/true);
}

IN_PROC_BROWSER_TEST_F(TangentPeekPageCommandTest,
                       CmdRReloadsTheAttachedPeek) {
  AttachedPeek peek;
  ASSERT_NO_FATAL_FAILURE(AttachPeek(&peek));
  int anchor_navigations = 0;
  int peek_navigations = 0;
  content::DidFinishNavigationObserver anchor_observer(
      peek.anchor.get(),
      base::BindLambdaForTesting(
          [&](content::NavigationHandle *) { ++anchor_navigations; }));
  content::DidFinishNavigationObserver peek_observer(
      peek.peek.get(),
      base::BindLambdaForTesting(
          [&](content::NavigationHandle *) { ++peek_navigations; }));
  chrome::ExecuteCommand(browser(), IDC_RELOAD);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return peek_navigations == 1 && !peek.peek->IsLoading();
  })) << "Cmd+R must reload the attached Peek's page";
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(anchor_navigations, 0)
      << "Cmd+R must leave the page under the Peek alone";

  ASSERT_NO_FATAL_FAILURE(DismissPeek(peek));
  chrome::ExecuteCommand(browser(), IDC_RELOAD);
  EXPECT_TRUE(base::test::RunUntil([&] { return anchor_navigations == 1; }))
      << "with no Peek, Cmd+R reloads the displayed page";
  ExpectSystemInvariants();
}

// A stock infobar raised for the attached Peek's tab (a kind with its own view,
// not a GPUI card) shows over the top of the Peek PAGE, in Tangent's strip
// window above the Peek layer, and leaves with the attachment. The Peek page is
// a native layer above the GPUI overlay, so a strip in the views hierarchy
// would sit under it.
IN_PROC_BROWSER_TEST_F(TangentPeekPageCommandTest,
                       StockInfoBarsShowOverTheAttachedPeekPage) {
  AttachedPeek peek;
  ASSERT_NO_FATAL_FAILURE(AttachPeek(&peek));
  PeekOverlayPresenter *const presenter =
      view_->transplant_controller()->peek_presenter();
  ASSERT_NE(presenter, nullptr);
  ASSERT_TRUE(presenter->is_attached());
  PeekStockInfoBars *const bars = presenter->stock_infobars_for_testing();
  ASSERT_NE(bars, nullptr);

  testing::NiceMock<MockTabSharingUI> sharing_ui;
  infobars::InfoBar *const infobar = TabSharingInfoBarDelegate::Create(
      infobars::ContentInfoBarManager::FromWebContents(peek.peek),
      /*old_infobar=*/nullptr, content::GlobalRenderFrameHostId(),
      content::GlobalRenderFrameHostId(), u"Shared tab", u"Capturer",
      peek.peek, TabSharingInfoBarDelegate::TabRole::kCapturedTab,
      TabSharingInfoBarDelegate::ButtonState::NOT_SHOWN,
      /*captured_surface_control_active=*/false, &sharing_ui,
      TabSharingInfoBarDelegate::TabShareType::CAPTURE);
  ASSERT_NE(infobar, nullptr);
  auto *const infobar_view = static_cast<InfoBarView *>(infobar);
  ASSERT_NE(bars->widget_for_testing(), nullptr)
      << "an infobar on the attached Peek's tab needs the Peek's strip";
  views::Widget *const strip_widget = bars->widget_for_testing();
  EXPECT_EQ(infobar_view->parent(), bars->strip_for_testing())
      << "the Peek's infobar is in the Peek's strip, not a pane's";
  EXPECT_EQ(strip_widget->parent(), view_->GetWidget())
      << "the strip's window is a child of the presenting viewport";
  EXPECT_TRUE(base::test::RunUntil([&] {
    return strip_widget->IsVisible() && infobar_view->IsDrawn() &&
           infobar_view->height() > 0;
  })) << "the Peek's infobar must show, non-empty: window visible="
         << strip_widget->IsVisible()
         << " bounds=" << strip_widget->GetWindowBoundsInScreen().ToString()
         << " strip=" << bars->strip_for_testing()->bounds().ToString()
         << " bar drawn=" << infobar_view->IsDrawn()
         << " height=" << infobar_view->height()
         << " computed=" << infobar->computed_height()
         << " target=" << infobar->target_height() << " animating="
         << std::as_const(*infobar).animation().is_animating() << " at "
         << std::as_const(*infobar).animation().GetCurrentValue();

  gfx::Rect page = presenter->bounds();
  views::View::ConvertRectToScreen(view_->GetWidget()->GetRootView(), &page);
  const gfx::Rect strip_bounds = strip_widget->GetWindowBoundsInScreen();
  EXPECT_EQ(strip_bounds.origin(), page.origin())
      << "the strip hangs from the top of the Peek page: "
      << strip_bounds.ToString() << " vs page " << page.ToString();
  EXPECT_EQ(strip_bounds.width(), page.width());
  EXPECT_GT(strip_bounds.height(), 0);
  EXPECT_LE(strip_bounds.height(), page.height());

  infobars::ContentInfoBarManager::FromWebContents(peek.peek)
      ->RemoveAllInfoBars(/*animate=*/false);
  EXPECT_TRUE(
      base::test::RunUntil([&] { return !strip_widget->IsVisible(); }))
      << "an empty Peek strip hides";

  ASSERT_NO_FATAL_FAILURE(DismissPeek(peek));
  EXPECT_FALSE(bars->widget_for_testing() &&
               bars->widget_for_testing()->IsVisible());
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPeekPageCommandTest, ZoomZoomsTheAttachedPeek) {
  // Every browser test runs with strict surfaces, so Chromium's own zoom
  // bubble raising anywhere fails this test: the indicator is Tangent's.
  std::optional<std::pair<int, bool>> zoom_pushed;
  SetZoomPushCallbackForTesting(base::BindLambdaForTesting(
      [&](uintptr_t handle, int percent, bool on_peek) {
        if (handle == view_->gpui_handle()) {
          zoom_pushed = {percent, on_peek};
        }
      }));
  AttachedPeek peek;
  ASSERT_NO_FATAL_FAILURE(AttachPeek(&peek));
  const double anchor_level = content::HostZoomMap::GetZoomLevel(peek.anchor);
  const double peek_level = content::HostZoomMap::GetZoomLevel(peek.peek);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return zoom_pushed == std::pair<int, bool>(100, true);
  })) << "an attached Peek's zoom is the Peek's indicator";

  chrome::ExecuteCommand(browser(), IDC_ZOOM_PLUS);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return content::HostZoomMap::GetZoomLevel(peek.peek) > peek_level;
  })) << "Zoom In must zoom the attached Peek's page";
  EXPECT_TRUE(base::test::RunUntil([&] {
    return zoom_pushed && zoom_pushed->first > 100 && zoom_pushed->second;
  })) << "the zoomed Peek must show its zoom indicator over the Peek";
  RunFromPalette(IDC_ZOOM_NORMAL);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return content::HostZoomMap::GetZoomLevel(peek.peek) == peek_level;
  })) << "palette Actual Size must reset the attached Peek's page";
  EXPECT_TRUE(base::test::RunUntil([&] {
    return zoom_pushed == std::pair<int, bool>(100, true);
  })) << "a reset Peek shows no zoom indicator";
  EXPECT_EQ(content::HostZoomMap::GetZoomLevel(peek.anchor), anchor_level)
      << "zoom must leave the page under the Peek alone";

  ASSERT_NO_FATAL_FAILURE(DismissPeek(peek));
  EXPECT_TRUE(base::test::RunUntil([&] {
    return zoom_pushed && !zoom_pushed->second;
  })) << "a dismissed Peek hands the indicator back to the window's page";
  chrome::ExecuteCommand(browser(), IDC_ZOOM_PLUS);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return content::HostZoomMap::GetZoomLevel(peek.anchor) > anchor_level;
  })) << "with no Peek, Zoom In zooms the displayed page";
  EXPECT_TRUE(base::test::RunUntil([&] {
    return zoom_pushed && zoom_pushed->first > 100 && !zoom_pushed->second;
  })) << "the window's page shows its own zoom indicator";
  ExpectSystemInvariants();
}


// The site menu's facts are Chromium's PageInfo for the page it opened on,
// pushed under the opening's generation; a toggle goes through PageInfo and
// the next push shows Chromium's new state; another opening's write and a
// write after close change nothing.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SiteMenuPushesPageInfoAndATogglePushesChromiumsNewState) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  SelectSpace(space_id);
  const std::string tab_id = AddTab(space_host, /*foreground=*/true);
  SelectTab(tab_id);
  base::RunLoop().RunUntilIdle();
  content::WebContents *displayed =
      TangentWorkspaceService::GetInstance()->DisplayedContents(
          view_->viewport_id());
  ASSERT_NE(displayed, nullptr);

  ASSERT_TRUE(embedded_test_server()->Start());
  const GURL url = embedded_test_server()->GetURL("/title1.html");
  ASSERT_TRUE(content::NavigateToURL(displayed, url));
  HostContentSettingsMap *settings =
      HostContentSettingsMapFactory::GetForProfile(
          Profile::FromBrowserContext(displayed->GetBrowserContext()));
  settings->SetContentSettingDefaultScope(
      url, url, ContentSettingsType::NOTIFICATIONS, CONTENT_SETTING_ALLOW);

  std::vector<GpuiSiteControls> pushes;
  SetSiteControlsPushCallbackForTesting(base::BindLambdaForTesting(
      [&](uintptr_t, const GpuiSiteControls &controls) {
        pushes.push_back(controls);
      }));
  const auto notifications_row =
      [](const GpuiSiteControls &controls) -> std::optional<size_t> {
    for (size_t row = 0; row < controls.permissions.size(); ++row) {
      if (controls.permissions[row].kind ==
          static_cast<uint32_t>(surfaces::PermissionKind::kNotifications)) {
        return row;
      }
    }
    return std::nullopt;
  };
  const auto control_event = [](uint64_t generation, base::DictValue control) {
    base::DictValue event;
    event.Set("type", "site_control");
    event.Set("generation", static_cast<double>(generation));
    event.Set("control", std::move(control));
    return EventJson(std::move(event));
  };
  const auto toggle = [](size_t row) {
    base::DictValue control;
    control.Set("kind", "permission");
    control.Set("row", static_cast<int>(row));
    return control;
  };

  base::DictValue opened;
  opened.Set("type", "site_controls_opened");
  opened.Set("generation", 7.0);
  view_->OnGpuiEvent(EventJson(std::move(opened)));
  ASSERT_TRUE(base::test::RunUntil([&] { return !pushes.empty(); }))
      << "opening the site menu must push the page's PageInfo facts";
  const GpuiSiteControls first = pushes.back();
  EXPECT_EQ(first.generation, 7u);
  EXPECT_FALSE(first.site.empty());
  const std::optional<size_t> row = notifications_row(first);
  ASSERT_TRUE(row) << "a user-set permission is one of PageInfo's rows";
  EXPECT_TRUE(first.permissions[*row].on);
  EXPECT_TRUE(first.permissions[*row].settable);

  // Another opening's write is refused: nothing changes.
  view_->OnGpuiEvent(control_event(6, toggle(*row)));
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(settings->GetContentSetting(url, url,
                                        ContentSettingsType::NOTIFICATIONS),
            CONTENT_SETTING_ALLOW);

  // This opening's toggle is Chromium's own transition, and the push after
  // it carries Chromium's new state.
  const size_t before = pushes.size();
  view_->OnGpuiEvent(control_event(7, toggle(*row)));
  ASSERT_TRUE(base::test::RunUntil([&] {
    if (pushes.size() <= before) {
      return false;
    }
    const std::optional<size_t> now = notifications_row(pushes.back());
    return now && !pushes.back().permissions[*now].on;
  })) << "the toggle's push must show the permission off";
  EXPECT_EQ(pushes.back().generation, 7u);
  EXPECT_EQ(settings->GetContentSetting(url, url,
                                        ContentSettingsType::NOTIFICATIONS),
            CONTENT_SETTING_BLOCK);

  // Closing the menu ends the session: a late write for it does nothing.
  view_->OnGpuiEvent(TypedEvent("transient_ui_closed"));
  base::RunLoop().RunUntilIdle();
  view_->OnGpuiEvent(control_event(7, toggle(*row)));
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(settings->GetContentSetting(url, url,
                                        ContentSettingsType::NOTIFICATIONS),
            CONTENT_SETTING_BLOCK);
  SetSiteControlsPushCallbackForTesting({});
  ExpectSystemInvariants();
}

// windows.get, windows.getCurrent and tabs.getAllInWindow carry no Tangent
// code of their own: each answers through the resolved controller's
// CreateWindowValueForExtension/CreateTabList, which the window-controller
// seam makes logical. A committed and a background space both answer with
// their logical window, never a hidden host's SessionID.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       WindowReadsAnswerLogicallyThroughTheControllerSeam) {
  const std::string current_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string background_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *current_host = AddBoundSpace(current_space);
  Browser *background_host = AddBoundSpace(background_space);
  ASSERT_NE(current_host, nullptr);
  ASSERT_NE(background_host, nullptr);
  const std::string current_tab = AddTab(current_host, /*foreground=*/true);
  AddTab(background_host, /*foreground=*/true);
  AddTab(background_host, /*foreground=*/false);
  SelectSpace(current_space);
  SelectTab(current_tab);
  ASSERT_TRUE(TangentExtensionApi::Present(view_->viewport_id()));
  Profile *profile = browser()->GetProfile();

  const int current_window = TangentExtensionApi::CurrentLogicalWindowId(
      profile, /*include_incognito=*/false);
  ASSERT_GE(current_window, 0);
  const int background_window = TangentExtensionApi::LogicalWindowId(
      background_host->tab_strip_model()->GetWebContentsAt(0));
  ASSERT_GE(background_window, 0);
  ASSERT_NE(background_window, current_window);
  const std::set<int> host_ids = {current_host->GetSessionID().id(),
                                  background_host->GetSessionID().id()};

  const auto tab_ids = [](const base::ListValue &tabs) {
    std::vector<int> ids;
    for (const base::Value &tab : tabs) {
      ids.push_back(tab.GetDict().FindInt("id").value_or(-1));
    }
    return ids;
  };
  const auto expect_window = [&](const std::optional<base::Value> &window,
                                 int window_id) {
    ASSERT_TRUE(window && window->is_dict());
    EXPECT_EQ(window->GetDict().FindInt("id"), window_id);
    const std::string *type = window->GetDict().FindString("type");
    ASSERT_NE(type, nullptr);
    EXPECT_EQ(*type, "normal");
    const base::ListValue *tabs = window->GetDict().FindList("tabs");
    ASSERT_NE(tabs, nullptr);
    EXPECT_EQ(tab_ids(*tabs),
              tab_ids(TangentExtensionApi::CreateTabList(
                  window_id, /*extension=*/nullptr,
                  extensions::mojom::ContextType::kPrivilegedExtension)));
    for (const base::Value &tab : *tabs) {
      EXPECT_EQ(tab.GetDict().FindInt("windowId"), window_id);
    }
  };

  for (const int window_id : {current_window, background_window}) {
    SCOPED_TRACE(window_id);
    expect_window(extensions::api_test_utils::RunFunctionAndReturnSingleResult(
                      NewExtensionFunction<extensions::WindowsGetFunction>(),
                      base::StringPrintf("[%d, {\"populate\": true}]",
                                         window_id),
                      profile),
                  window_id);
    std::optional<base::Value> tabs =
        extensions::api_test_utils::RunFunctionAndReturnSingleResult(
            NewExtensionFunction<extensions::TabsGetAllInWindowFunction>(),
            base::StringPrintf("[%d]", window_id), profile);
    ASSERT_TRUE(tabs && tabs->is_list());
    EXPECT_EQ(tab_ids(tabs->GetList()),
              tab_ids(TangentExtensionApi::CreateTabList(
                  window_id, /*extension=*/nullptr,
                  extensions::mojom::ContextType::kPrivilegedExtension)));
  }
  EXPECT_EQ(tab_ids(TangentExtensionApi::CreateTabList(
                        background_window, /*extension=*/nullptr,
                        extensions::mojom::ContextType::kPrivilegedExtension))
                .size(),
            2u);

  expect_window(extensions::api_test_utils::RunFunctionAndReturnSingleResult(
                    NewExtensionFunction<extensions::WindowsGetCurrentFunction>(),
                    "[{\"populate\": true}]", profile),
                current_window);
  std::optional<base::Value> current_tabs =
      extensions::api_test_utils::RunFunctionAndReturnSingleResult(
          NewExtensionFunction<extensions::TabsGetAllInWindowFunction>(),
          "[]", profile);
  ASSERT_TRUE(current_tabs && current_tabs->is_list());
  EXPECT_EQ(tab_ids(current_tabs->GetList()),
            tab_ids(TangentExtensionApi::CreateTabList(
                current_window, /*extension=*/nullptr,
                extensions::mojom::ContextType::kPrivilegedExtension)));

  // A hidden host's SessionID names no window.
  for (const int host_id : host_ids) {
    EXPECT_NE(extensions::api_test_utils::RunFunctionAndReturnError(
                  NewExtensionFunction<extensions::WindowsGetFunction>(),
                  base::StringPrintf("[%d]", host_id), profile)
                  .find("No window with id"),
              std::string::npos);
  }
  ExpectSystemInvariants();
}


IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ReorderTabMovesThroughTheGatewayAndRefusesBadIndexes) {
  const std::string space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space);
  ASSERT_NE(host, nullptr);
  const std::string first = AddTab(host, /*foreground=*/true);
  const std::string second = AddTab(host, /*foreground=*/false);
  const std::string third = AddTab(host, /*foreground=*/false);
  TabStripModel *model = host->tab_strip_model();
  const int first_index = model->GetIndexOfWebContents(
      service_->Resolve(TabTarget(first)).contents);
  const int last_index = model->count() - 1;
  content::WebContents *active = model->GetActiveWebContents();

  EXPECT_EQ(service_->ReorderTab(TabTarget(first), last_index), last_index);
  EXPECT_EQ(model->GetIndexOfWebContents(
                service_->Resolve(TabTarget(first)).contents),
            last_index);
  EXPECT_EQ(model->GetActiveWebContents(), active)
      << "a reorder does not change which tab is active";
  EXPECT_EQ(service_->ReorderTab(TabTarget(first), last_index), last_index)
      << "already there";

  EXPECT_EQ(service_->ReorderTab(TabTarget(second), -1), std::nullopt);
  EXPECT_EQ(service_->ReorderTab(TabTarget(second), model->count()),
            std::nullopt);
  const std::string missing =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  EXPECT_EQ(service_->ReorderTab(TabTarget(missing), first_index),
            std::nullopt);
  EXPECT_NE(model->GetIndexOfWebContents(
                service_->Resolve(TabTarget(third)).contents),
            TabStripModel::kNoTab);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ActivatingInAHiddenSpaceRefusesASpaceOnScreen) {
  const std::string shown_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string hidden_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *shown_host = AddBoundSpace(shown_space);
  Browser *hidden_host = AddBoundSpace(hidden_space);
  ASSERT_NE(shown_host, nullptr);
  ASSERT_NE(hidden_host, nullptr);
  const std::string shown_first = AddTab(shown_host, /*foreground=*/true);
  const std::string shown_second = AddTab(shown_host, /*foreground=*/false);
  AddTab(hidden_host, /*foreground=*/true);
  const std::string hidden_other = AddTab(hidden_host, /*foreground=*/false);
  SelectSpace(shown_space);
  SelectTab(shown_first);

  content::WebContents *hidden_contents =
      service_->Resolve(TabTarget(hidden_other)).contents;
  ASSERT_NE(hidden_host->tab_strip_model()->GetActiveWebContents(),
            hidden_contents);
  EXPECT_TRUE(service_->ActivateTabInUnpresentedSpace(TabTarget(hidden_other)));
  EXPECT_EQ(hidden_host->tab_strip_model()->GetActiveWebContents(),
            hidden_contents);

  content::WebContents *shown_active =
      shown_host->tab_strip_model()->GetActiveWebContents();
  EXPECT_FALSE(service_->ActivateTabInUnpresentedSpace(TabTarget(shown_second)))
      << "a viewport's selection owns what its committed space shows";
  EXPECT_EQ(shown_host->tab_strip_model()->GetActiveWebContents(),
            shown_active);

  const std::string missing =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  EXPECT_FALSE(service_->ActivateTabInUnpresentedSpace(TabTarget(missing)));
  ExpectSystemInvariants();
}

}  // namespace tangent::presentation_test
