// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// The WebKit/FairPlay tab surface, against a real workspace viewport, a real
// WKWebView and a local HTTPS server. No streaming service and no credentials
// are involved: FairPlay is proven by asking WebKit for the key system, which
// is what a player does first.
//
// WebKit is reached as production reaches it, through dlopen and the runtime.
// This target must not link WebKit.framework
// (scripts/check-webkit-not-linked.sh).

#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>

#include <map>
#include <memory>
#include <optional>
#include <string>

#include "base/functional/bind.h"
#include "base/memory/raw_ptr.h"
#include "base/run_loop.h"
#include "base/strings/sys_string_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "base/test/bind.h"
#include "base/test/run_until.h"
#include "base/test/test_future.h"
#include "base/uuid.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_avatar_icon_util.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "components/prefs/pref_service.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "content/public/common/referrer.h"
#include "content/public/test/test_navigation_observer.h"
#include "tangent/browser/test/protected_media_test.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "net/test/embedded_test_server/embedded_test_server.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/webkit/tangent_content_engine_core.h"
#include "tangent/browser/webkit/tangent_webkit_data_stores.h"
#include "tangent/browser/webkit/tangent_webkit_surface.h"
#include "tangent/browser/workspace/tangent_discard_protection.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "third_party/skia/include/core/SkColor.h"
#include "ui/base/page_transition_types.h"
#include "ui/views/view_utils.h"
#include "url/gurl.h"

// What these tests ask of WebKit objects, without importing its headers.
@protocol TangentTestWKWebView <NSObject>
- (void)evaluateJavaScript:(NSString*)script
         completionHandler:(void (^)(id, NSError*))completionHandler;
- (id)loadRequest:(NSURLRequest*)request;
@end

@protocol TangentTestWKDataStore <NSObject>
- (NSUUID*)identifier;
- (BOOL)isPersistent;
@end

namespace tangent {
namespace {

using webkit::TangentWebKitSurface;

NSView* FindWebView(NSView* container) {
  Class web_view = NSClassFromString(@"WKWebView");
  for (NSView* child in container.subviews) {
    if ([child isKindOfClass:web_view]) {
      return child;
    }
  }
  return nil;
}

class TangentWebKitTabTest : public TangentBrowserTestBase {
 protected:
  void SetUpOnMainThread() override {
    TangentBrowserTestBase::SetUpOnMainThread();
    TangentWebKitSurface::SetAlertsSuppressedForTesting(true);
    TangentWebKitSurface::SetTrustLoopbackCertsForTesting(true);
    view_ = views::AsViewClass<TangentBrowserView>(
        BrowserView::GetBrowserViewForBrowser(browser()));
    ASSERT_NE(view_, nullptr);
    view_->InitializeWorkspaceViewportForTesting();
    ASSERT_NE(view_->transplant_controller(), nullptr);
    service_ = TangentWorkspaceService::GetInstance();
    profile_key_ = ProfileRuntimeKey(browser()->GetProfile());
    service_->EnsureCatalogInitialized(profile_key_);

    https_ = std::make_unique<net::EmbeddedTestServer>(
        net::EmbeddedTestServer::TYPE_HTTPS);
    https_->ServeFilesFromSourceDirectory("chrome/test/data");
    ASSERT_TRUE(https_->Start());
  }

  void TearDownOnMainThread() override {
    TangentWebKitSurface::SetTrustLoopbackCertsForTesting(false);
    TangentWebKitSurface::SetAlertsSuppressedForTesting(false);
    TangentBrowserTestBase::TearDownOnMainThread();
  }

  GURL PageUrl(const std::string& path = "/title1.html") {
    return https_->GetURL("127.0.0.1", path);
  }

  // A real space showing one tab at `url` in the test's viewport.
  content::WebContents* ShowTab(const GURL& url) {
    const std::string space_id =
        base::Uuid::GenerateRandomV4().AsLowercaseString();
    base::test::TestFuture<workspace::Status> added;
    service_->AddSpaceForTesting(space_id, profile_key_, "WebKit", "",
                                 /*theme_colors=*/{}, /*theme_grain=*/0.0,
                                 /*theme_appearance=*/0,
                                 /*theme_translucency=*/0.0,
                                 added.GetCallback());
    EXPECT_EQ(added.Get(), workspace::Status::kOk);
    std::optional<TangentPresenterManager::RegisteredSpaceHost> registered =
        TangentPresenterManager::GetInstance()->CreateSpaceBrowser(
            space_id, browser()->GetProfile());
    EXPECT_TRUE(registered);
    if (!registered) {
      return nullptr;
    }
    host_ = registered->browser.get();
    chrome::AddTabAt(host_, url, -1, /*foreground=*/true);
    content::WebContents* contents =
        host_->tab_strip_model()->GetActiveWebContents();
    EXPECT_TRUE(content::WaitForLoadStop(contents));
    base::test::TestFuture<workspace::Status> bound;
    service_->BindHost(space_id, profile_key_, registered->handle,
                       bound.GetCallback());
    EXPECT_EQ(bound.Get(), workspace::Status::kOk);
    base::test::TestFuture<workspace::SelectionOutcome> selected;
    service_->SelectSpace(view_->viewport_id(), space_id,
                          selected.GetCallback());
    EXPECT_EQ(selected.Get(), workspace::SelectionOutcome::kCommitted);
    EXPECT_TRUE(service_->IsTabDisplayedInAnyViewport(contents));
    return contents;
  }

  // Moves `contents` to WebKit and returns its carrier, or null.
  content::WebContents* EnterWebKit(content::WebContents* contents) {
    const base::Uuid* id = TangentTabId::Get(contents);
    EXPECT_NE(id, nullptr);
    if (!id) {
      return nullptr;
    }
    const base::Uuid uuid = *id;
    if (!TangentContentEngine::RequestWebKit(contents)) {
      ADD_FAILURE() << "WebKit refused the tab";
      return nullptr;
    }
    content::WebContents* carrier = nullptr;
    EXPECT_TRUE(base::test::RunUntil([&] {
      carrier = TangentTabId::FindLive(profile_key_, uuid);
      return carrier && TangentContentEngine::IsCarrier(carrier);
    }));
    return carrier && TangentContentEngine::IsCarrier(carrier) ? carrier
                                                               : nullptr;
  }

  TangentWebKitSurface* SurfaceOf(content::WebContents* carrier) {
    TangentContentEngine* engine = TangentContentEngine::ForCarrier(carrier);
    return engine ? engine->surface() : nullptr;
  }

  NSView* ContainerOf(content::WebContents* carrier) {
    TangentWebKitSurface* surface = SurfaceOf(carrier);
    return surface ? surface->native_view().GetNativeNSView() : nil;
  }

  id<TangentTestWKWebView> WebViewOf(content::WebContents* carrier) {
    return (id<TangentTestWKWebView>)FindWebView(ContainerOf(carrier));
  }

  bool WaitForFinishedLoad(content::WebContents* carrier, const GURL& url) {
    TangentWebKitSurface* surface = SurfaceOf(carrier);
    return surface && base::test::RunUntil([&] {
             return surface->facts().url == url && !surface->facts().loading;
           });
  }

  // Runs `script` in the page; it reports by setting document.title.
  std::u16string TitleAfter(content::WebContents* carrier,
                            const std::string& script) {
    TangentWebKitSurface* surface = SurfaceOf(carrier);
    if (!surface) {
      return std::u16string();
    }
    const std::u16string before = surface->facts().title;
    [WebViewOf(carrier) evaluateJavaScript:base::SysUTF8ToNSString(script)
                         completionHandler:^(id, NSError*){
                         }];
    EXPECT_TRUE(base::test::RunUntil(
        [&] { return surface->facts().title != before; }));
    return surface->facts().title;
  }

  NSObject* StoreFor(Profile* profile) {
    base::RunLoop loop;
    NSObject* __strong out = nil;
    webkit::AcquireWebKitDataStore(
        profile, base::BindLambdaForTesting([&](NSObject* store) {
          out = store;
          loop.Quit();
        }));
    loop.Run();
    return out;
  }

  Profile* CreateProfile(const std::u16string& name) {
    base::test::TestFuture<Profile*> created;
    ProfileManager::CreateMultiProfileAsync(
        name, profiles::GetPlaceholderAvatarIndex(),
        /*is_hidden=*/false, created.GetCallback());
    return created.Get();
  }

  raw_ptr<TangentBrowserView, DanglingUntriaged> view_ = nullptr;
  raw_ptr<TangentWorkspaceService, DanglingUntriaged> service_ = nullptr;
  raw_ptr<Browser, DanglingUntriaged> host_ = nullptr;
  std::string profile_key_;
  std::unique_ptr<net::EmbeddedTestServer> https_;
};

// Refusal belongs to a document. A second player can start before, during
// or after the delay, without ever obtaining the refused key system.
class TangentProtectedMediaBrowserTest : public TangentWebKitTabTest,
                                         public content::WebContentsObserver {
 protected:
  void SetUpOnMainThread() override {
    TangentWebKitTabTest::SetUpOnMainThread();
    Observe(ShowTab(PageUrl("/empty.html")));
    ASSERT_TRUE(web_contents());
  }

  void MediaStartedPlaying(const MediaPlayerInfo& info,
                           const content::MediaPlayerId&) override {
    started_ = info;
  }

  void LoadSibling(bool video) {
    ASSERT_EQ(true, content::EvalJs(web_contents(), content::JsReplace(R"JS(
      window.sibling = document.body.appendChild(
          document.createElement($1 ? 'video' : 'audio'));
      sibling.loop = true;
      sibling.muted = $1;
      sibling.volume = 0.00001;
      sibling.preload = 'auto';
      new Promise(done => {
        sibling.oncanplaythrough = () => done(true);
        sibling.src =
            $1 ? '/media/bigbuck.webm' : '/media/pink_noise_140ms.wav';
      })
    )JS",
                                                                       video)));
  }

  void StartSibling(bool video) {
    if (!content::EvalJs(web_contents(), "!!window.sibling").ExtractBool()) {
      ASSERT_NO_FATAL_FAILURE(LoadSibling(video));
    }
    started_.reset();
    ASSERT_EQ(true, content::EvalJs(web_contents(),
                                    "sibling.play().then(() => true)"));
    ASSERT_TRUE(base::test::RunUntil([&] { return started_.has_value(); }));
    EXPECT_EQ(started_->has_video, video);
    if (!video)
      EXPECT_TRUE(started_->has_audio);
    EXPECT_EQ(video, content::EvalJs(web_contents(), "sibling.muted"));
  }

  void Refuse() { media_test::Refuse(web_contents()->GetPrimaryMainFrame()); }

  void ExpectNotice() {
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return media_test::Notice(web_contents()).has_value(); }));
  }

  void ExpectSameNotice(uint64_t id) {
    auto notice = media_test::Notice(web_contents());
    ASSERT_TRUE(notice) << "unrelated playback withdrew the registered card";
    EXPECT_EQ(id, notice->id.value());
  }

  std::optional<MediaPlayerInfo> started_;
};

IN_PROC_BROWSER_TEST_F(TangentProtectedMediaBrowserTest,
                       MutedPreviewAfterCard) {
  Refuse();
  ASSERT_NO_FATAL_FAILURE(ExpectNotice());
  const auto id = media_test::Notice(web_contents())->id.value();
  ASSERT_NO_FATAL_FAILURE(StartSibling(true));
  ExpectSameNotice(id);
  EXPECT_EQ(true, content::EvalJs(web_contents(), "!sibling.paused"));
}

IN_PROC_BROWSER_TEST_F(TangentProtectedMediaBrowserTest, AudioAfterCard) {
  Refuse();
  ASSERT_NO_FATAL_FAILURE(ExpectNotice());
  const auto id = media_test::Notice(web_contents())->id.value();
  ASSERT_NO_FATAL_FAILURE(StartSibling(false));
  ExpectSameNotice(id);
  EXPECT_EQ(true, content::EvalJs(web_contents(), "!sibling.paused"));
}

IN_PROC_BROWSER_TEST_F(TangentProtectedMediaBrowserTest, PreviewDuringDelay) {
  // Loaded first: on a busy Mac that alone can outlast the delay.
  ASSERT_NO_FATAL_FAILURE(LoadSibling(true));
  Refuse();
  ASSERT_NO_FATAL_FAILURE(StartSibling(true));
  EXPECT_FALSE(media_test::Notice(web_contents()));
  ExpectNotice();
  EXPECT_EQ(true, content::EvalJs(web_contents(), "!sibling.paused"));
}

IN_PROC_BROWSER_TEST_F(TangentProtectedMediaBrowserTest,
                       PreviewAlreadyPlaying) {
  ASSERT_NO_FATAL_FAILURE(StartSibling(true));
  ASSERT_GT(web_contents()->GetCurrentlyPlayingVideoCount(), 0);
  Refuse();
  ExpectNotice();
  EXPECT_EQ(true, content::EvalJs(web_contents(), "!sibling.paused"));
}

IN_PROC_BROWSER_TEST_F(TangentProtectedMediaBrowserTest, RepeatedAndSamePage) {
  Refuse();
  Refuse();
  ASSERT_NO_FATAL_FAILURE(ExpectNotice());
  const auto id = media_test::Notice(web_contents())->id.value();
  ASSERT_TRUE(
      content::ExecJs(web_contents(), "history.pushState({}, '', '#next')"));
  Refuse();
  ExpectSameNotice(id);

  content::TestNavigationObserver reload(web_contents());
  web_contents()->GetController().Reload(content::ReloadType::NORMAL, false);
  reload.Wait();
  ASSERT_TRUE(reload.last_navigation_succeeded());
  EXPECT_FALSE(media_test::Notice(web_contents()));
  // The observer already exists on this second page. Even a short-lived
  // clear player before the first refusal must not settle that page.
  ASSERT_NO_FATAL_FAILURE(StartSibling(true));
  ASSERT_TRUE(content::ExecJs(web_contents(), "sibling.pause()"));
  Refuse();
  ExpectNotice();
}

IN_PROC_BROWSER_TEST_F(TangentProtectedMediaBrowserTest, EmbeddedPlayer) {
  net::EmbeddedTestServer child(net::EmbeddedTestServer::TYPE_HTTPS);
  child.ServeFilesFromSourceDirectory("chrome/test/data");
  ASSERT_TRUE(child.Start());
  ASSERT_TRUE(content::ExecJs(web_contents(),
                              content::JsReplace(R"JS(
    new Promise(resolve => {
      const f = document.createElement('iframe');
      f.allow = 'encrypted-media';
      f.onload = () => resolve(true);
      f.src = $1;
      document.body.appendChild(f);
    })
  )JS",
                                                 child.GetURL("/empty.html"))));
  auto* frame = content::ChildFrameAt(web_contents()->GetPrimaryMainFrame(), 0);
  ASSERT_TRUE(frame);
  ASSERT_NE(frame->GetLastCommittedOrigin(),
            web_contents()->GetPrimaryMainFrame()->GetLastCommittedOrigin());
  ASSERT_NO_FATAL_FAILURE(media_test::Refuse(frame));
  ASSERT_NO_FATAL_FAILURE(ExpectNotice());
  auto notice = media_test::Notice(web_contents());
  EXPECT_EQ("Always use WebKit for " + std::string(PageUrl().host()) + ":" +
                std::string(PageUrl().port()),
            std::get<surfaces::InfoBarFacts>(notice->facts).link_text);
  ASSERT_NO_FATAL_FAILURE(StartSibling(true));
  ExpectSameNotice(notice->id.value());
}

// --- Lifecycle ---

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest,
                       EntersWebKitAndKeepsTheTabIdentity) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  const base::Uuid uuid = *TangentTabId::Get(contents);
  const int tabs = host_->tab_strip_model()->count();

  content::WebContents* carrier = EnterWebKit(contents);
  ASSERT_NE(carrier, nullptr);

  EXPECT_EQ(*TangentTabId::Get(carrier), uuid);
  EXPECT_EQ(host_->tab_strip_model()->count(), tabs);
  EXPECT_EQ(host_->tab_strip_model()->GetActiveWebContents(), carrier);
  EXPECT_EQ(TangentContentEngine::EngineOf(carrier),
            webkit::PageEngine::kWebKit);
  EXPECT_FALSE(carrier->GetPrimaryMainFrame()->IsRenderFrameLive())
      << "the carrier holds the tab, and no renderer";
  EXPECT_TRUE(service_->IsTabDisplayedInAnyViewport(carrier));
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, ChromiumStaysUntilWebKitCommits) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  gfx::NativeView chromium_view = contents->GetNativeView();
  ASSERT_TRUE(TangentContentEngine::RequestWebKit(contents));

  // Requested, not yet committed: the tab is still the Chromium page.
  EXPECT_FALSE(TangentContentEngine::IsCarrier(contents));
  EXPECT_EQ(TangentContentEngine::EngineOf(contents),
            webkit::PageEngine::kChromium);
  EXPECT_EQ(TangentContentEngine::PresentedNativeView(contents), chromium_view);
  EXPECT_TRUE(contents->GetPrimaryMainFrame()->IsRenderFrameLive());
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, FailedFirstLoadStaysInChromium) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  const GURL url = contents->GetLastCommittedURL();
  ASSERT_TRUE(TangentContentEngine::RequestWebKit(contents));
  auto* engine = TangentContentEngine::FromWebContents(contents);
  ASSERT_NE(engine, nullptr);
  // The server is gone, so WebKit's first navigation cannot commit.
  ASSERT_TRUE(https_->ShutdownAndWaitUntilComplete());

  EXPECT_TRUE(base::test::RunUntil([&] {
    return engine->state() == TangentContentEngine::State::kChromium;
  }));
  EXPECT_EQ(host_->tab_strip_model()->GetActiveWebContents(), contents);
  EXPECT_EQ(contents->GetLastCommittedURL(), url);
  EXPECT_TRUE(contents->GetPrimaryMainFrame()->IsRenderFrameLive());
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, SwitchBackLoadsThePageInChromium) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  const base::Uuid uuid = *TangentTabId::Get(contents);
  content::WebContents* carrier = EnterWebKit(contents);
  ASSERT_NE(carrier, nullptr);
  ASSERT_TRUE(WaitForFinishedLoad(carrier, PageUrl()));

  ASSERT_TRUE(TangentContentEngine::RequestChromium(carrier));
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return !TangentContentEngine::IsCarrier(carrier); }));
  EXPECT_TRUE(content::WaitForLoadStop(carrier));
  EXPECT_EQ(*TangentTabId::Get(carrier), uuid);
  EXPECT_EQ(carrier->GetLastCommittedURL(), PageUrl());
  EXPECT_TRUE(carrier->GetPrimaryMainFrame()->IsRenderFrameLive());
  EXPECT_EQ(TangentContentEngine::PresentedNativeView(carrier),
            carrier->GetNativeView());
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest,
                       SwitchBackFollowsWebKitNavigation) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  content::WebContents* carrier = EnterWebKit(contents);
  ASSERT_NE(carrier, nullptr);
  ASSERT_TRUE(WaitForFinishedLoad(carrier, PageUrl()));

  const GURL next = PageUrl("/title2.html");
  SurfaceOf(carrier)->Load(next);
  ASSERT_TRUE(WaitForFinishedLoad(carrier, next));

  ASSERT_TRUE(TangentContentEngine::RequestChromium(carrier));
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return !TangentContentEngine::IsCarrier(carrier); }));
  EXPECT_TRUE(content::WaitForLoadStop(carrier));
  EXPECT_EQ(carrier->GetLastCommittedURL(), next);
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, CarrierNavigationsAreCancelled) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  content::WebContents* carrier = EnterWebKit(contents);
  ASSERT_NE(carrier, nullptr);

  carrier->GetController().LoadURL(PageUrl("/title2.html"), content::Referrer(),
                                   ui::PAGE_TRANSITION_TYPED, std::string());
  EXPECT_TRUE(base::test::RunUntil([&] { return !carrier->IsLoading(); }));
  EXPECT_FALSE(carrier->GetPrimaryMainFrame()->IsRenderFrameLive())
      << "a carrier never gets a renderer";
  EXPECT_TRUE(TangentContentEngine::IsCarrier(carrier));
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, CarrierIsProtectedFromDiscard) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  EXPECT_EQ(DiscardProtectionFor(contents), DiscardProtection::kDisplayed);
  content::WebContents* carrier = EnterWebKit(contents);
  ASSERT_NE(carrier, nullptr);
  EXPECT_EQ(DiscardProtectionFor(carrier), DiscardProtection::kWebKitCarrier);
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, SessionRowRestoresAWebKitTab) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  content::WebContents* carrier = EnterWebKit(contents);
  ASSERT_NE(carrier, nullptr);
  ASSERT_TRUE(WaitForFinishedLoad(carrier, PageUrl()));

  std::map<std::string, std::string> row;
  TangentContentEngine::PopulateExtraData(carrier, &row);
  EXPECT_EQ(row[webkit::kContentEngineExtraDataKey], webkit::kWebKitEngineValue);
  EXPECT_EQ(row[webkit::kWebKitUrlExtraDataKey], PageUrl().spec());

  std::unique_ptr<content::WebContents> restored = content::WebContents::Create(
      content::WebContents::CreateParams(browser()->GetProfile()));
  TangentContentEngine::RestoreFromExtraData(restored.get(), row);
  EXPECT_TRUE(TangentContentEngine::IsCarrier(restored.get()));
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest,
                       MalformedSessionRestoresAsChromium) {
  for (const std::string& url :
       {std::string("http://insecure.test/"), std::string("not a url"),
        "https://long.test/" + std::string(webkit::kMaxWebKitUrlBytes, 'a')}) {
    std::map<std::string, std::string> row = {
        {webkit::kContentEngineExtraDataKey, webkit::kWebKitEngineValue},
        {webkit::kWebKitUrlExtraDataKey, url}};
    std::unique_ptr<content::WebContents> restored =
        content::WebContents::Create(
            content::WebContents::CreateParams(browser()->GetProfile()));
    TangentContentEngine::RestoreFromExtraData(restored.get(), row);
    EXPECT_FALSE(TangentContentEngine::IsCarrier(restored.get())) << url;
  }
}

// --- Compositing, recede and focus ---

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, SurfaceIsHostedInThePane) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  content::WebContents* carrier = EnterWebKit(contents);
  ASSERT_NE(carrier, nullptr);

  NSView* container = ContainerOf(carrier);
  ASSERT_NE(container, nil);
  EXPECT_EQ(container.window,
            browser()->GetWindow()->GetNativeWindow().GetNativeNSWindow());
  EXPECT_FALSE(container.hidden);
  EXPECT_TRUE(view_->transplant_controller()->pane_is_attached(0));
  EXPECT_EQ(TangentContentEngine::PresentedNativeView(carrier).GetNativeNSView(),
            container);
  EXPECT_NE(FindWebView(container), nil);
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, CornersFollowTheIsland) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  content::WebContents* carrier = EnterWebKit(contents);
  ASSERT_NE(carrier, nullptr);

  TangentContentEngine::ApplyCorners(carrier, 12.f, /*bottom_left=*/true,
                                     /*bottom_right=*/false);
  CALayer* layer = ContainerOf(carrier).layer;
  EXPECT_EQ(layer.cornerRadius, 12.0);
  EXPECT_EQ(layer.maskedCorners, kCALayerMinXMinYCorner);
  EXPECT_TRUE(layer.masksToBounds);
  EXPECT_TRUE([layer.cornerCurve isEqualToString:kCACornerCurveCircular]);

  TangentContentEngine::ApplyCorners(carrier, 12.f, false, false);
  EXPECT_EQ(layer.cornerRadius, 0.0);
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, RecedeMovesTheSurface) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  content::WebContents* carrier = EnterWebKit(contents);
  ASSERT_NE(carrier, nullptr);
  NSView* container = ContainerOf(carrier);
  NSView* parent = container.superview;
  ASSERT_NE(parent, nil);

  [CATransaction begin];
  [CATransaction setDisableActions:YES];
  webkit::SetWebKitSurfacesRecede(parent, 0.98, 0.98, 6.0, 4.0,
                                  /*identity=*/false);
  [CATransaction commit];
  std::string mismatch;
  EXPECT_TRUE(webkit::VerifyWebKitSurfacesRecede(parent, 0.98, 0.98, 6.0, 4.0,
                                                 false, &mismatch))
      << mismatch;
  EXPECT_FALSE(CATransform3DIsIdentity(container.layer.transform));
  EXPECT_FALSE(webkit::VerifyWebKitSurfacesRecede(parent, 0.5, 0.5, 0.0, 0.0,
                                                  false, &mismatch))
      << "the read-back must be able to fail";

  [CATransaction begin];
  [CATransaction setDisableActions:YES];
  webkit::SetWebKitSurfacesRecede(parent, 1.0, 1.0, 0.0, 0.0,
                                  /*identity=*/true);
  [CATransaction commit];
  EXPECT_TRUE(CATransform3DIsIdentity(container.layer.transform));
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, PeekScrimIsTopmost) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  content::WebContents* carrier = EnterWebKit(contents);
  ASSERT_NE(carrier, nullptr);
  NSView* container = ContainerOf(carrier);
  // AppKit adds the layers of the page and the scrim at its next update.
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return container.layer.sublayers.count >= 2; }));
  // A scrim under the page would not dim it, so its place is the claim.
  CALayer* scrim = container.layer.sublayers.lastObject;
  ASSERT_NE(scrim, nil);
  EXPECT_NE(scrim, FindWebView(container).layer);

  TangentContentEngine::ApplyScrim(carrier, SkColorSetARGB(128, 0, 0, 0));
  EXPECT_NEAR(scrim.opacity, 128.0 / 255.0, 0.01);
  EXPECT_EQ(container.layer.sublayers.lastObject, scrim);
  TangentContentEngine::ApplyScrim(carrier, SK_ColorTRANSPARENT);
  EXPECT_EQ(scrim.opacity, 0.f);
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, KeyboardFocusFollowsTheSurface) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  content::WebContents* carrier = EnterWebKit(contents);
  ASSERT_NE(carrier, nullptr);
  TangentWebKitSurface* surface = SurfaceOf(carrier);
  ASSERT_NE(surface, nullptr);

  TangentContentEngine::FocusPresentedSurface(carrier);
  EXPECT_TRUE(surface->HasFocus());
  [ContainerOf(carrier).window makeFirstResponder:nil];
  EXPECT_FALSE(surface->HasFocus());
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest,
                       MuteWritesThePageMuteOrFailsHonestly) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  content::WebContents* carrier = EnterWebKit(contents);
  ASSERT_NE(carrier, nullptr);
  ASSERT_TRUE(WaitForFinishedLoad(carrier, PageUrl()));
  TangentWebKitSurface* surface = SurfaceOf(carrier);
  NSView* web_view = FindWebView(ContainerOf(carrier));

  if (![web_view respondsToSelector:NSSelectorFromString(@"_setPageMuted:")]) {
    EXPECT_FALSE(surface->SetMuted(true));
    EXPECT_FALSE(surface->facts().muted);
    return;
  }
  ASSERT_TRUE(TangentContentEngine::ToggleMuted(carrier));
  EXPECT_TRUE(surface->facts().muted);
  EXPECT_TRUE(carrier->IsAudioMuted());
  ASSERT_TRUE(TangentContentEngine::ToggleMuted(carrier));
  EXPECT_FALSE(surface->facts().muted);
  EXPECT_FALSE(carrier->IsAudioMuted());
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, TitleAndUrlProjectOntoTheCarrier) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  content::WebContents* carrier = EnterWebKit(contents);
  ASSERT_NE(carrier, nullptr);
  const GURL next = PageUrl("/title2.html");
  SurfaceOf(carrier)->Load(next);
  ASSERT_TRUE(WaitForFinishedLoad(carrier, next));

  EXPECT_TRUE(base::test::RunUntil([&] {
    content::NavigationEntry* entry =
        carrier->GetController().GetLastCommittedEntry();
    return entry && entry->GetVirtualURL() == next &&
           entry->GetTitle() == SurfaceOf(carrier)->facts().title;
  }));
}

// --- Profile isolation ---

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, ProfilesGetDistinctStores) {
  Profile* first = browser()->GetProfile();
  Profile* second = CreateProfile(u"WebKit Second");
  ASSERT_NE(second, nullptr);
  id<TangentTestWKDataStore> a = (id<TangentTestWKDataStore>)StoreFor(first);
  id<TangentTestWKDataStore> b = (id<TangentTestWKDataStore>)StoreFor(second);
  ASSERT_NE(a, nil);
  ASSERT_NE(b, nil);
  EXPECT_TRUE([a isPersistent]);
  EXPECT_TRUE([b isPersistent]);
  EXPECT_FALSE([[a identifier] isEqual:[b identifier]]);
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, StoreIdentifierIsDurable) {
  Profile* profile = browser()->GetProfile();
  id<TangentTestWKDataStore> store =
      (id<TangentTestWKDataStore>)StoreFor(profile);
  ASSERT_NE(store, nil);
  const std::optional<webkit::DataStoreRow> row = webkit::ReadDataStoreRow(
      g_browser_process->local_state()->GetDict(webkit::kWebKitDataStoresPref),
      profile->GetBaseName().AsUTF8Unsafe());
  ASSERT_TRUE(row);
  EXPECT_EQ(row->state, webkit::DataStoreState::kActive);
  EXPECT_EQ(base::SysNSStringToUTF8([store identifier].UUIDString.lowercaseString),
            row->id.AsLowercaseString());
  id<TangentTestWKDataStore> again =
      (id<TangentTestWKDataStore>)StoreFor(profile);
  EXPECT_TRUE([[store identifier] isEqual:[again identifier]]);
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, IncognitoSharesOneEphemeralStore) {
  Profile* incognito = browser()->GetProfile()->GetPrimaryOTRProfile(
      /*create_if_needed=*/true);
  id<TangentTestWKDataStore> first =
      (id<TangentTestWKDataStore>)StoreFor(incognito);
  id<TangentTestWKDataStore> second =
      (id<TangentTestWKDataStore>)StoreFor(incognito);
  ASSERT_NE(first, nil);
  EXPECT_FALSE([first isPersistent]);
  EXPECT_EQ(first, second);
  EXPECT_NE((NSObject*)first, StoreFor(browser()->GetProfile()));
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, IncognitoWritesNoStoreRow) {
  Profile* incognito = browser()->GetProfile()->GetPrimaryOTRProfile(
      /*create_if_needed=*/true);
  const base::DictValue before =
      g_browser_process->local_state()
          ->GetDict(webkit::kWebKitDataStoresPref)
          .Clone();
  ASSERT_NE(StoreFor(incognito), nil);
  EXPECT_EQ(
      g_browser_process->local_state()->GetDict(webkit::kWebKitDataStoresPref),
      before);
}

// --- Popups, identity and FairPlay ---

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, NewWindowOpensAsATab) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  content::WebContents* carrier = EnterWebKit(contents);
  ASSERT_NE(carrier, nullptr);
  const int tabs = host_->tab_strip_model()->count();

  SurfaceOf(carrier)->OnOpenUrl(PageUrl("/title2.html"));
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return host_->tab_strip_model()->count() == tabs + 1; }));
  EXPECT_TRUE(TangentContentEngine::IsCarrier(carrier))
      << "the opener stays a WebKit tab";
}

IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, UserAgentReportsSafari) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  content::WebContents* carrier = EnterWebKit(contents);
  ASSERT_NE(carrier, nullptr);
  ASSERT_TRUE(WaitForFinishedLoad(carrier, PageUrl()));

  const std::string agent = base::UTF16ToUTF8(
      TitleAfter(carrier, "document.title = navigator.userAgent;"));
  EXPECT_NE(agent.find("Version/"), std::string::npos) << agent;
  EXPECT_NE(agent.find("Safari/605.1.15"), std::string::npos) << agent;
}

// What a player asks first. A refusal here means FairPlay cannot work in this
// tab, whatever the page does next.
IN_PROC_BROWSER_TEST_F(TangentWebKitTabTest, FairPlayKeySystemIsAvailable) {
  content::WebContents* contents = ShowTab(PageUrl());
  ASSERT_NE(contents, nullptr);
  content::WebContents* carrier = EnterWebKit(contents);
  ASSERT_NE(carrier, nullptr);
  ASSERT_TRUE(WaitForFinishedLoad(carrier, PageUrl()));

  const std::u16string answer = TitleAfter(carrier, R"js(
      navigator.requestMediaKeySystemAccess('com.apple.fps', [{
        initDataTypes: ['cenc'],
        videoCapabilities: [{contentType: 'video/mp4; codecs="avc1.42E01E"'}],
      }]).then(access => { document.title = 'granted:' + access.keySystem; },
               error => { document.title = 'refused:' + error.name; });
      )js");
  EXPECT_EQ(answer, u"granted:com.apple.fps");
}

}  // namespace
}  // namespace tangent
