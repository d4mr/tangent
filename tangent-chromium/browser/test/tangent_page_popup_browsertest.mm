// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Pop-up windows of pages: a made-up site opens a made-up identity provider the
// way sign-in buttons do, and a real pointer presses the buttons on both pages.

#include <map>
#include <memory>

#include "base/environment.h"
#include "base/strings/strcat.h"
#include "base/synchronization/lock.h"
#include "content/public/browser/download_manager.h"
#include "content/public/browser/render_widget_host_view.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "tangent/browser/sync/tab_reporter.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/workspace_presentation_test.h"
#include "tangent/browser/workspace/profile_key.h"

namespace tangent::presentation_test {
namespace {

using control_test::ChromeControl;
using control_test::Frames;
using surfaces::TangentTabSurfaces;

constexpr char kFeatures[] = "popup,width=420,height=520";

// Counts Browser windows of any kind but Tangent's hidden hosts.
class WindowCounter : public BrowserCollectionObserver {
 public:
  WindowCounter() { seen_.Observe(GlobalBrowserCollection::GetInstance()); }
  void OnBrowserCreated(BrowserWindowInterface* window) override {
    opened_ += !IsInternalBrowser(window);
  }
  int opened() const { return opened_; }

 private:
  int opened_ = 0;
  base::ScopedObservation<GlobalBrowserCollection, BrowserCollectionObserver>
      seen_{this};
};

// What the window shows in the first task after a tab enters `model`: the
// earliest a frame could be drawn with it.
class FirstLook : public TabStripModelObserver {
 public:
  FirstLook(TabStripModel* model, base::RepeatingCallback<size_t()> panes)
      : panes_(std::move(panes)) {
    model->AddObserver(this);
  }
  void OnTabStripModelChanged(TabStripModel* model,
                              const TabStripModelChange& change,
                              const TabStripSelectionChange&) override {
    if (change.type() == TabStripModelChange::kInserted) {
      base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE, base::BindOnce(
                         [](base::WeakPtr<FirstLook> self) {
                           if (self && !self->seen_) {
                             self->seen_ = self->panes_.Run();
                           }
                         },
                         weak_.GetWeakPtr()));
    }
  }
  std::optional<size_t> seen() const { return seen_; }

 private:
  base::RepeatingCallback<size_t()> panes_;
  std::optional<size_t> seen_;
  base::WeakPtrFactory<FirstLook> weak_{this};
};

class TangentPagePopupTest : public TangentWorkspacePresentationTest {
 protected:
  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    host_resolver()->AddRule("*", "127.0.0.1");
    embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
        &TangentPagePopupTest::Serve, base::Unretained(this)));
    ASSERT_TRUE(embedded_test_server()->Start());
    window_ = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    Resize(1280);
    window_.level = NSFloatingWindowLevel;
    [window_ orderFront:nil];
    [window_ makeKeyWindow];
  }

  std::unique_ptr<net::test_server::HttpResponse> Serve(
      const net::test_server::HttpRequest& request) {
    {
      base::AutoLock lock(lock_);
      ++requests_[request.relative_url];
      if (request.method == net::test_server::METHOD_POST) {
        posted_ = request.content;
      }
    }
    auto response = std::make_unique<net::test_server::BasicHttpResponse>();
    if (request.relative_url == "/start") {
      response->set_code(net::HTTP_FOUND);
      response->AddCustomHeader(
          "Location",
          embedded_test_server()->GetURL("login.test", "/allow").spec());
      return response;
    }
    response->set_content_type("text/html");
    if (request.relative_url == "/file") {
      response->set_content_type("application/octet-stream");
      response->AddCustomHeader("Content-Disposition",
                                "attachment; filename=receipt.bin");
      response->set_content("A test fixture.");
      return response;
    }
    const bool allow = request.relative_url == "/allow";
    response->set_content(base::StrCat(
        {"<!doctype html><meta name=color-scheme content='light dark'><title>",
         allow ? "Sign in" : "Shop", "</title><style>body{font:16px system-ui;",
         "margin:48px}button{font:inherit;padding:14px 22px}</style><h1>",
         allow ? "Made-up identity provider" : "Made-up shop",
         "</h1><button id=go>", allow ? "Allow" : "Sign in", "</button><script>",
         "var got='',keys='',opened=null;",
         "addEventListener('message',e=>{got+=e.data});",
         "addEventListener('keydown',e=>{keys+=e.key});",
         allow ? "go.onclick=()=>{opener.postMessage('token','*');close()}"
               : "go.onclick=()=>{opened=window.open(where,name_,features)}",
         "</script>"}));
    return response;
  }

  int Requests(const std::string& path) {
    base::AutoLock lock(lock_);
    return requests_[path];
  }

  void Resize(int width) {
    [window_ setFrame:NSMakeRect(NSMinX(window_.frame), NSMinY(window_.frame),
                                 width, 860)
              display:YES];
    Frames(400);
  }

  // A space with `count` tabs of the shop, the first one shown.
  void Open(int count = 1) {
    space_ = base::Uuid::GenerateRandomV4().AsLowercaseString();
    host_ = AddBoundSpace(space_);
    ASSERT_TRUE(host_);
    for (int i = 0; i < count; ++i) {
      shops_.push_back(AddShop(host_));
    }
    SelectSpace(space_);
    SelectTab(shops_[0]);
    Focus(view_);
    Frames(300);
  }

  std::string AddShop(Browser* host) {
    const std::string id =
        AddTab(host, /*foreground=*/false,
               embedded_test_server()->GetURL("shop.test", "/shop"));
    content::WebContents* page = Page(host, id);
    EXPECT_TRUE(content::WaitForLoadStop(page));
    Aim(page);
    return id;
  }

  // What the shop's button opens.
  void Aim(content::WebContents* page,
           const std::string& name = "signin",
           const std::string& features = kFeatures,
           const std::string& path = "/start") {
    ASSERT_TRUE(content::ExecJs(
        page,
        content::JsReplace("var where=$1,name_=$2,features=$3;",
                           embedded_test_server()->GetURL("shop.test", path),
                           name, features),
        content::EXECUTE_SCRIPT_NO_USER_GESTURE));
  }

  // Leads `page` to the made-up provider at an address that counts as secure.
  void LoadLocal(content::WebContents* page) {
    content::TestNavigationObserver loaded(page);
    content::ExecuteScriptAsync(
        page, content::JsReplace("location=$1", embedded_test_server()->GetURL(
                                                    "127.0.0.1", "/allow")));
    loaded.Wait();
  }

  void Focus(TangentBrowserView* view) {
    base::test::TestFuture<Status> focused;
    service_->SetFocusedViewport(view->viewport_id(), focused.GetCallback());
    ASSERT_EQ(focused.Get(), Status::kOk);
  }

  static content::WebContents* Page(Browser* host, const std::string& id) {
    return TangentTabId::FindInModel(host->tab_strip_model(),
                                     base::Uuid::ParseLowercase(id));
  }
  static std::string Id(content::WebContents* page) {
    return TangentTabId::GetOrCreate(page).AsLowercaseString();
  }

  // A pointer press on the page's button, through the window's own events.
  void Press(content::WebContents* page) {
    ASSERT_TRUE(content::WaitForLoadStop(page));
    ASSERT_TRUE(base::test::RunUntil([&] {
      return page->GetVisibility() == content::Visibility::VISIBLE &&
             content::EvalJs(page, "go.getBoundingClientRect().width>0",
                             content::EXECUTE_SCRIPT_NO_USER_GESTURE)
                 .ExtractBool();
    }));
    Frames(300);
    // A page hears no pointer before its first frame is on screen.
    base::test::TestFuture<bool> painted;
    page->GetPrimaryMainFrame()->InsertVisualStateCallback(
        painted.GetCallback());
    ASSERT_TRUE(painted.Get());
    const gfx::Point at = gfx::ToRoundedPoint(
        content::GetCenterCoordinatesOfElementWithId(page, "go"));
    NSView* pane = page->GetContentNativeView().GetNativeNSView();
    NSWindow* window = pane.window;
    ASSERT_TRUE(window);
    const NSRect frame = [pane convertRect:pane.bounds toView:nil];
    const NSPoint point =
        NSMakePoint(NSMinX(frame) + at.x(), NSMaxY(frame) - at.y());
    NSView* hit = [window.contentView
        hitTest:[window.contentView.superview convertPoint:point fromView:nil]];
    ASSERT_TRUE([hit isDescendantOf:pane])
        << base::SysNSStringToUTF8([hit description]) << " covers the button at "
        << base::SysNSStringToUTF8(NSStringFromPoint(point)) << " of "
        << base::SysNSStringToUTF8(NSStringFromRect(frame));
    PressAt(window, point);
  }

  static void PressAt(NSWindow* window, NSPoint point) {
    for (NSEventType type : {NSEventTypeMouseMoved, NSEventTypeLeftMouseDown,
                             NSEventTypeLeftMouseUp}) {
      [NSApp sendEvent:
                 [NSEvent
                     mouseEventWithType:type
                               location:point
                          modifierFlags:0
                              timestamp:NSProcessInfo.processInfo.systemUptime
                           windowNumber:window.windowNumber
                                context:nil
                            eventNumber:1
                             clickCount:type == NSEventTypeMouseMoved ? 0 : 1
                               pressure:1]];
      Frames(60);
    }
  }

  // Presses `page`'s button and returns the tab it opened in `host`.
  content::WebContents* PressForPopup(content::WebContents* page,
                                      Browser* host) {
    std::set<content::WebContents*> before;
    TabStripModel* model = host->tab_strip_model();
    for (int i = 0; i < model->count(); ++i) {
      before.insert(model->GetWebContentsAt(i));
    }
    Press(page);
    return NewTab(host, before);
  }

  static content::WebContents* NewTab(
      Browser* host,
      const std::set<content::WebContents*>& before) {
    content::WebContents* popup = nullptr;
    TabStripModel* model = host->tab_strip_model();
    EXPECT_TRUE(base::test::RunUntil([&] {
      for (int i = 0; i < model->count(); ++i) {
        if (!before.contains(model->GetWebContentsAt(i))) {
          popup = model->GetWebContentsAt(i);
        }
      }
      return popup != nullptr;
    })) << "the pop-up is no tab of its opener's space";
    if (popup) {
      EXPECT_TRUE(content::WaitForLoadStop(popup));
    }
    return popup;
  }

  static std::string Js(content::WebContents* page, const char* expression) {
    return content::EvalJs(page, expression,
                           content::EXECUTE_SCRIPT_NO_USER_GESTURE)
        .ExtractString();
  }

  std::vector<content::WebContents*> Panes(TangentBrowserView* view) {
    std::vector<content::WebContents*> panes;
    TransplantController* shown = view->transplant_controller();
    for (size_t i = 0; i < shown->pane_count(); ++i) {
      panes.push_back(shown->pane_contents(i));
    }
    return panes;
  }

  void WaitForPanes(std::vector<content::WebContents*> panes,
                    TangentBrowserView* view = nullptr) {
    view = view ? view : view_.get();
    EXPECT_TRUE(base::test::RunUntil([&] { return Panes(view) == panes; }));
  }

  // The keyboard belongs to `page`: it is AppKit's first responder and it
  // hears a key the window is sent.
  void ExpectKeyboardOn(content::WebContents* page) {
    NSView* pane = page->GetContentNativeView().GetNativeNSView();
    NSWindow* window = pane.window;
    EXPECT_TRUE(base::test::RunUntil([&] {
      NSResponder* first = window.firstResponder;
      return [first isKindOfClass:NSView.class] &&
             [(NSView*)first isDescendantOf:pane];
    })) << base::SysNSStringToUTF8([window.firstResponder description]);
    ASSERT_TRUE(content::ExecJs(page, "keys=''",
                                content::EXECUTE_SCRIPT_NO_USER_GESTURE));
    for (NSEventType type : {NSEventTypeKeyDown, NSEventTypeKeyUp}) {
      [window sendEvent:[NSEvent
                                       keyEventWithType:type
                                               location:NSZeroPoint
                                          modifierFlags:0
                                              timestamp:NSProcessInfo
                                                            .processInfo
                                                            .systemUptime
                                           windowNumber:window.windowNumber
                                                context:nil
                                             characters:@"k"
                            charactersIgnoringModifiers:@"k"
                                              isARepeat:NO
                                                keyCode:40]];
    }
    EXPECT_TRUE(base::test::RunUntil([&] { return Js(page, "keys") == "k"; }));
  }

  // The favorite the shop becomes, shown.
  content::WebContents* MakeFavorite(const std::string& tab) {
    TangentSavedTabBridge* bridge =
        TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
    const base::Uuid row =
        bridge
            ->AddRow(base::Uuid::ParseLowercase(space_), "Test space",
                     embedded_test_server()->GetURL("shop.test", "/shop"),
                     u"Shop", std::nullopt, base::Uuid::ParseLowercase(tab))
            .value();
    base::test::TestFuture<workspace::FavoriteMutationOutcome> done;
    service_->SetFavorite(SavedTarget(space_, row.AsLowercaseString()), tab,
                          /*favorite=*/true, done.GetCallback());
    EXPECT_EQ(done.Get(), workspace::FavoriteMutationOutcome::kCommitted);
    SelectTab(tab);
    return service_->DisplayedContents(view_->viewport_id());
  }

  // Saves a picture of the window when a folder for pictures is named.
  void Picture(NSString* name) {
    const auto dir =
        base::Environment::Create()->GetVar("TANGENT_POPUP_PICTURES");
    if (dir) {
      Frames(700);
      EXPECT_TRUE(ChromeControl(view_, base::SysUTF8ToNSString(*dir + "/popup"))
                      .Save(name));
    }
  }

  // Every "Close Tab" button in the bars over the panes, left to right.
  static void CloseButtons(id node, NSMutableArray* found, int depth = 0) {
    if (depth > 40 || ![node respondsToSelector:@selector(accessibilityLabel)]) {
      return;
    }
    if ([[node accessibilityLabel] isEqual:@"Close Tab"] ||
        [[node accessibilityTitle] isEqual:@"Close Tab"]) {
      [found addObject:node];
    }
    for (id child in [node accessibilityChildren]) {
      CloseButtons(child, found, depth + 1);
    }
  }

  base::Lock lock_;
  std::map<std::string, int> requests_;
  std::string posted_;
  std::string space_;
  std::vector<std::string> shops_;
  raw_ptr<Browser> host_ = nullptr;
  NSWindow* window_ = nil;
};

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, SignInOpensBesideThePage) {
  ASSERT_NO_FATAL_FAILURE(Open(3));
  content::WebContents* shop = Page(host_, shops_[0]);
  WindowCounter windows;
  FirstLook look(host_->tab_strip_model(), base::BindLambdaForTesting([&] {
                   return view_->transplant_controller()->pane_count();
                 }));
  const NSRect frame = window_.frame;
  Picture(@"dark-before");

  content::WebContents* popup = PressForPopup(shop, host_);
  ASSERT_TRUE(popup);
  EXPECT_EQ(look.seen(), 2u) << "it was shown before it was a pane";
  const DisplayedSplit* split =
      ExpectSplit(space_, shops_[0], Id(popup), Id(popup), host_);
  ASSERT_TRUE(split);
  EXPECT_EQ(split->panes[1].tab_id, TabId(Id(popup)));
  EXPECT_GE(popup->GetContainerBounds().x(),
            shop->GetContainerBounds().right());
  EXPECT_EQ(shop->GetVisibility(), content::Visibility::VISIBLE);
  // The page's own contents went through the redirect once, and it still
  // knows its opener.
  EXPECT_EQ(popup->GetLastCommittedURL().host(), "login.test");
  EXPECT_EQ(Requests("/start"), 1);
  EXPECT_EQ(Requests("/allow"), 1);
  EXPECT_EQ(Js(popup, "String(!!opener)+window.name"), "truesignin");
  EXPECT_EQ(Js(shop, "String(opened.closed)"), "false");
  EXPECT_EQ(host_->tab_strip_model()->GetIndexOfWebContents(popup), 1);
  ExpectKeyboardOn(popup);
  Picture(@"dark-split");
  service_->SetSpaceTheme(space_, {}, 0.0, /*appearance=*/1, 0.0);
  Picture(@"light-split");

  Press(popup);
  WaitForPanes({shop});
  EXPECT_TRUE(base::test::RunUntil([&] { return Js(shop, "got") == "token"; }));
  EXPECT_EQ(Js(shop, "String(opened.closed)"), "true");
  ExpectSingle(space_, shops_[0], host_);
  EXPECT_EQ(host_->tab_strip_model()->GetActiveWebContents(), shop);
  ExpectKeyboardOn(shop);
  Picture(@"light-after");
  EXPECT_EQ(windows.opened(), 0);
  EXPECT_TRUE(NSEqualRects(window_.frame, frame));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, ClosesWithItsButtonAndCommandW) {
  ASSERT_NO_FATAL_FAILURE(Open(3));
  content::WebContents* shop = Page(host_, shops_[0]);
  for (bool button : {true, false}) {
    SCOPED_TRACE(button ? "button" : "Command-W");
    content::WebContents* popup = PressForPopup(shop, host_);
    ASSERT_TRUE(popup);
    WaitForPanes({shop, popup});
    Frames(500);
    if (button) {
      NSMutableArray* found = [NSMutableArray array];
      CloseButtons(window_, found);
      NSRect at = NSZeroRect;
      for (id close in found) {
        const NSRect rect = [close accessibilityFrame];
        // Both panes have one; the pop-up's is the last to the right.
        if (NSMinX(rect) > NSMinX(at)) {
          at = rect;
        }
      }
      ASSERT_FALSE(NSIsEmptyRect(at));
      PressAt(window_, [window_ convertPointFromScreen:NSMakePoint(
                                                           NSMidX(at),
                                                           NSMidY(at))]);
    } else {
      control_test::CommandW(window_);
    }
    WaitForPanes({shop});
    ExpectSingle(space_, shops_[0], host_);
    EXPECT_EQ(host_->tab_strip_model()->count(), 3);
    EXPECT_EQ(Js(shop, "String(opened.closed)"), "true");
    ExpectKeyboardOn(shop);
  }
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, JoinsASplitOfTwoWhileThereIsRoom) {
  ASSERT_NO_FATAL_FAILURE(Open(3));
  content::WebContents* shop = Page(host_, shops_[0]);
  content::WebContents* other = Page(host_, shops_[1]);
  base::test::TestFuture<TabSelectionOutcome> paired;
  service_->CreateSplit(view_->viewport_id(), TabTarget(shops_[1]),
                        paired.GetCallback(), workspace::SplitSide::kRight);
  ASSERT_EQ(paired.Get(), TabSelectionOutcome::kSelected);
  Frames(400);
  content::WebContents* popup = PressForPopup(shop, host_);
  ASSERT_TRUE(popup);
  WaitForPanes({shop, popup, other});
  EXPECT_EQ(host_->tab_strip_model()->GetActiveWebContents(), popup);

  // A fourth pane would be under the least width here, so the pop-up's own
  // pop-up is a tab in front, right behind the split.
  Aim(other, "second");
  content::WebContents* fourth = PressForPopup(other, host_);
  ASSERT_TRUE(fourth);
  WaitForPanes({fourth});
  EXPECT_EQ(host_->tab_strip_model()->GetIndexOfWebContents(fourth), 3);
  Press(fourth);
  WaitForPanes({shop, popup, other});
  EXPECT_EQ(host_->tab_strip_model()->GetActiveWebContents(), other);
  EXPECT_EQ(Js(other, "got"), "token");

  Press(popup);
  WaitForPanes({shop, other});
  EXPECT_EQ(host_->tab_strip_model()->GetActiveWebContents(), shop);
  EXPECT_EQ(Js(shop, "got"), "token");
  ExpectKeyboardOn(shop);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, OfAFavoriteIsATabInFront) {
  ASSERT_NO_FATAL_FAILURE(Open(3));
  content::WebContents* shop = MakeFavorite(shops_[0]);
  ASSERT_TRUE(shop);
  Frames(300);
  WindowCounter windows;
  content::WebContents* popup = PressForPopup(shop, host_);
  ASSERT_TRUE(popup);
  WaitForPanes({popup});
  ExpectSingle(space_, Id(popup), host_);
  Press(popup);
  WaitForPanes({shop});
  EXPECT_TRUE(service_->DisplayedTabIsFavorite(view_->viewport_id()));
  EXPECT_EQ(Js(shop, "got"), "token");
  EXPECT_EQ(Requests("/start"), 1);
  EXPECT_EQ(windows.opened(), 0);
  ExpectKeyboardOn(shop);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, OfAPeekLeadsBackToThePeek) {
  AttachedPeek shown;
  ASSERT_NO_FATAL_FAILURE(AttachPeek(&shown));
  // Beside the sidebar, where the window would lay it.
  view_->peek_presentation().SetBounds(gfx::Rect(320, 80, 700, 600),
                                       /*corner_radius=*/12);
  Focus(view_);
  Browser* host = service_->CommittedSpaceBrowser(view_->viewport_id());
  Aim(shown.peek);
  content::WebContents* popup = PressForPopup(shown.peek, host);
  ASSERT_TRUE(popup);
  WaitForPanes({popup});
  Press(popup);
  WaitForPanes({shown.anchor});
  EXPECT_TRUE(base::test::RunUntil([&] {
    PeekOverlayPresenter* peek =
        view_->transplant_controller()->peek_presenter();
    return peek->is_attached() && peek->target().contents == shown.peek;
  }));
  EXPECT_EQ(Js(shown.peek, "got"), "token");
  EXPECT_EQ(Requests("/start"), 1);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, InANarrowWindowIsATabInFront) {
  ASSERT_NO_FATAL_FAILURE(Open(3));
  Resize(800);
  content::WebContents* shop = Page(host_, shops_[0]);
  content::WebContents* popup = PressForPopup(shop, host_);
  ASSERT_TRUE(popup);
  WaitForPanes({popup});
  ExpectSingle(space_, Id(popup), host_);
  EXPECT_EQ(host_->tab_strip_model()->GetIndexOfWebContents(popup), 1);
  Press(popup);
  WaitForPanes({shop});
  EXPECT_EQ(host_->tab_strip_model()->GetActiveWebContents(), shop);
  EXPECT_EQ(Js(shop, "got"), "token");
  ExpectKeyboardOn(shop);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, OutlivesItsOpener) {
  ASSERT_NO_FATAL_FAILURE(Open(2));
  content::WebContents* shop = Page(host_, shops_[0]);
  content::WebContents* popup = PressForPopup(shop, host_);
  ASSERT_TRUE(popup);
  WaitForPanes({shop, popup});
  ASSERT_TRUE(service_->CloseTab(TabTarget(shops_[0])));
  WaitForPanes({popup});
  ExpectSingle(space_, Id(popup), host_);
  EXPECT_EQ(popup->GetLastCommittedURL().host(), "login.test");
  control_test::CommandW(window_);
  WaitForPanes({Page(host_, shops_[1])});
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, NeverPullsThePersonBack) {
  ASSERT_NO_FATAL_FAILURE(Open(3));
  content::WebContents* shop = Page(host_, shops_[0]);
  content::WebContents* popup = PressForPopup(shop, host_);
  ASSERT_TRUE(popup);
  WaitForPanes({shop, popup});
  // In another tab of the space.
  SelectTab(shops_[2]);
  ASSERT_TRUE(content::ExecJs(popup, "setTimeout(()=>go.onclick(),0)"));
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return host_->tab_strip_model()->count() == 3; }));
  Frames(300);
  ExpectSingle(space_, shops_[2], host_);

  // In another space.
  SelectTab(shops_[0]);
  popup = PressForPopup(shop, host_);
  ASSERT_TRUE(popup);
  WaitForPanes({shop, popup});
  const auto other_space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* other_host = AddBoundSpace(other_space);
  ASSERT_TRUE(other_host);
  const std::string other = AddShop(other_host);
  SelectSpace(other_space);
  SelectTab(other);
  ASSERT_TRUE(content::ExecJs(popup, "setTimeout(()=>go.onclick(),0)"));
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return host_->tab_strip_model()->count() == 3; }));
  Frames(300);
  ExpectSingle(other_space, other, other_host);
  SelectSpace(space_);
  WaitForPanes({shop});
  EXPECT_EQ(Js(shop, "got"), "tokentoken");

  // Opened by a page the person already left: it waits behind it.
  SelectTab(shops_[2]);
  ASSERT_TRUE(content::ExecJs(shop, "go.onclick()"));
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return host_->tab_strip_model()->count() == 4; }));
  Frames(300);
  ExpectSingle(space_, shops_[2], host_);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, StaysInItsOpenersWindow) {
  ASSERT_NO_FATAL_FAILURE(Open(3));
  content::WebContents* shop = Page(host_, shops_[0]);
  // Another window shows the same space and has the focus.
  TangentBrowserView* second = AddViewport();
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(second->viewport_id(), space_, selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  base::test::TestFuture<TabSelectionOutcome> shown;
  service_->SelectTab(second->viewport_id(), TabTarget(shops_[2]),
                      shown.GetCallback());
  ASSERT_EQ(shown.Get(), TabSelectionOutcome::kSelected);
  Focus(second);
  content::WebContents* others = Page(host_, shops_[2]);
  WindowCounter windows;

  std::set<content::WebContents*> before;
  for (int i = 0; i < 3; ++i) {
    before.insert(host_->tab_strip_model()->GetWebContentsAt(i));
  }
  ASSERT_TRUE(content::ExecJs(shop, "go.onclick()"));
  content::WebContents* popup = NewTab(host_, before);
  ASSERT_TRUE(popup);
  WaitForPanes({shop, popup});
  EXPECT_EQ(Panes(second), std::vector{others});
  ASSERT_TRUE(content::ExecJs(popup, "setTimeout(()=>go.onclick(),0)"));
  WaitForPanes({shop});
  EXPECT_EQ(Panes(second), std::vector{others});
  EXPECT_EQ(Js(shop, "got"), "token");
  EXPECT_EQ(windows.opened(), 0);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, StaysPrivate) {
  Browser* secret =
      BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
  auto* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(secret));
  ASSERT_TRUE(view);
  view->InitializeWorkspaceViewportForTesting();
  base::RunLoop().RunUntilIdle();
  const std::string tab = AddShop(secret);
  base::test::TestFuture<TabSelectionOutcome> selected;
  service_->SelectTab(
      view->viewport_id(),
      workspace::TabTarget{ProfileKey(ProfileRuntimeKey(secret->GetProfile())),
                           TabId(tab)},
      selected.GetCallback());
  ASSERT_EQ(selected.Get(), TabSelectionOutcome::kSelected);
  Focus(view);
  NSWindow* window = view->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  [window setFrame:NSMakeRect(NSMinX(window.frame), NSMinY(window.frame), 1280,
                              860)
           display:YES];
  window_.level = NSNormalWindowLevel;
  window.level = NSFloatingWindowLevel;
  [window orderFront:nil];
  [window makeKeyWindow];
  Frames(500);
  WindowCounter windows;
  content::WebContents* shop = Page(secret, tab);
  content::WebContents* popup = PressForPopup(shop, secret);
  ASSERT_TRUE(popup);
  WaitForPanes({shop, popup}, view);
  EXPECT_EQ(popup->GetBrowserContext(), secret->GetProfile());
  Press(popup);
  WaitForPanes({shop}, view);
  EXPECT_EQ(Js(shop, "got"), "token");
  EXPECT_EQ(windows.opened(), 0);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, AllowedFromTheChipOpensTheSameWay) {
  ASSERT_NO_FATAL_FAILURE(Open(2));
  content::WebContents* shop = Page(host_, shops_[0]);
  WindowCounter windows;
  ASSERT_TRUE(content::ExecJs(shop, "go.onclick()",
                              content::EXECUTE_SCRIPT_NO_USER_GESTURE));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return TangentTabSurfaces::SurfacesOf(shop).size() == 1;
  }));
  EXPECT_EQ(host_->tab_strip_model()->count(), 2) << "the pop-up is blocked";
  const surfaces::SurfaceId chip =
      TangentTabSurfaces::SurfacesOf(shop)[0].id;
  ASSERT_TRUE(TangentTabSurfaces::Dispatch(
      shop, chip, surfaces::SurfaceAnswer(surfaces::SurfaceAction::kOpen)));
  const auto live = TangentTabSurfaces::SurfacesOf(shop);
  const auto* facts = std::get_if<surfaces::ContentChipFacts>(&live[0].facts);
  ASSERT_TRUE(facts);
  ASSERT_EQ(facts->entries.size(), 1u);
  const std::set<content::WebContents*> before{shop, Page(host_, shops_[1])};
  ASSERT_TRUE(TangentTabSurfaces::Dispatch(
      shop, chip,
      surfaces::SurfaceAnswer(surfaces::SurfaceAction::kChoose,
                              {facts->entries[0].key})));
  content::WebContents* popup = NewTab(host_, before);
  ASSERT_TRUE(popup);
  WaitForPanes({shop, popup});
  EXPECT_EQ(popup->GetLastCommittedURL().host(), "login.test");
  control_test::CommandW(window_);
  WaitForPanes({shop});
  EXPECT_EQ(windows.opened(), 0);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, OneNameIsOnePopup) {
  ASSERT_NO_FATAL_FAILURE(Open(2));
  content::WebContents* shop = Page(host_, shops_[0]);
  content::WebContents* popup = PressForPopup(shop, host_);
  ASSERT_TRUE(popup);
  WaitForPanes({shop, popup});
  Aim(shop, "signin", kFeatures, "/shop?again");
  Press(shop);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return popup->GetLastCommittedURL().query() == "again";
  }));
  EXPECT_EQ(host_->tab_strip_model()->count(), 3);
  EXPECT_EQ(Panes(view_), (std::vector{shop, popup}));

  // A form posted into it arrives there, once.
  ASSERT_TRUE(content::ExecJs(shop, R"(
    const f = document.createElement('form');
    f.method = 'post'; f.action = '/shop?posted'; f.target = 'signin';
    f.innerHTML = '<input name=state value=42>';
    document.body.append(f); f.submit();)"));
  EXPECT_TRUE(base::test::RunUntil([&] {
    return popup->GetLastCommittedURL().query() == "posted";
  }));
  EXPECT_EQ(Requests("/shop?posted"), 1);
  {
    base::AutoLock lock(lock_);
    EXPECT_EQ(posted_, "state=42");
  }
  EXPECT_EQ(host_->tab_strip_model()->count(), 3);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, WithoutAnOpenerItHasNone) {
  ASSERT_NO_FATAL_FAILURE(Open(2));
  content::WebContents* shop = Page(host_, shops_[0]);
  Aim(shop, "", "noopener,popup,width=420,height=520", "/shop?quiet");
  content::WebContents* popup = PressForPopup(shop, host_);
  ASSERT_TRUE(popup);
  WaitForPanes({shop, popup});
  EXPECT_EQ(Js(popup, "String(opener)"), "null");
  EXPECT_EQ(Js(shop, "String(opened)"), "null");
  EXPECT_EQ(Requests("/shop?quiet"), 1);
  control_test::CommandW(window_);
  WaitForPanes({shop});

  // Without features it stays what it was: a tab in front.
  Aim(shop, "", "", "/shop?plain");
  content::WebContents* plain = PressForPopup(shop, host_);
  ASSERT_TRUE(plain);
  WaitForPanes({plain});
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, OfAFullscreenPageEndsFullscreen) {
  ASSERT_NO_FATAL_FAILURE(Open(2));
  content::WebContents* shop = Page(host_, shops_[0]);
  auto* fullscreen = ExclusiveAccessManager::From(view_->browser())
                         ->fullscreen_controller();
  surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting exit_hint(
      "SubtleNotificationView");
  ASSERT_TRUE(content::ExecJs(shop, "document.body.requestFullscreen()"));
  base::test::TestFuture<void> entered;
  fullscreen->RunOrDeferUntilTransitionIsComplete(entered.GetCallback());
  ASSERT_TRUE(entered.Wait());
  ASSERT_TRUE(shop->IsFullscreen());
  content::WebContents* popup = PressForPopup(shop, host_);
  ASSERT_TRUE(popup);
  base::test::TestFuture<void> left;
  fullscreen->RunOrDeferUntilTransitionIsComplete(left.GetCallback());
  ASSERT_TRUE(left.Wait());
  WaitForPanes({shop, popup});
  EXPECT_FALSE(shop->IsFullscreen());
  EXPECT_FALSE(view_->IsFullscreen());
  Press(popup);
  WaitForPanes({shop});
  EXPECT_EQ(Js(shop, "got"), "token");
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, CannotMoveOrResizeTheWindow) {
  ASSERT_NO_FATAL_FAILURE(Open(2));
  content::WebContents* shop = Page(host_, shops_[0]);
  const NSRect frame = window_.frame;
  // On the opener's own site, so the opener may ask for a move as well.
  Aim(shop, "own", kFeatures, "/shop?own");
  content::WebContents* popup = PressForPopup(shop, host_);
  ASSERT_TRUE(popup);
  WaitForPanes({shop, popup});
  const gfx::Rect pane = popup->GetContainerBounds();
  ASSERT_TRUE(content::ExecJs(popup, "moveTo(5,5);resizeTo(200,200);focus()"));
  ASSERT_TRUE(content::ExecJs(shop, "opened.moveTo(9,9);opened.focus()"));
  Frames(500);
  EXPECT_TRUE(NSEqualRects(window_.frame, frame));
  EXPECT_EQ(popup->GetContainerBounds(), pane);
  EXPECT_EQ(Panes(view_), (std::vector{shop, popup}));

  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, AsksOnItsOwnPane) {
  ASSERT_NO_FATAL_FAILURE(Open(2));
  content::WebContents* shop = Page(host_, shops_[0]);
  content::WebContents* popup = PressForPopup(shop, host_);
  ASSERT_TRUE(popup);
  WaitForPanes({shop, popup});
  LoadLocal(popup);
  content::ExecuteScriptAsync(
      popup, "document.title=confirm('Continue?')?'yes':'no'");
  ASSERT_TRUE(base::test::RunUntil([&] {
    return window_.attachedSheet &&
           ViewSays(window_.attachedSheet.contentView, @"Continue?");
  }));
  content::TitleWatcher answered(popup, u"no");
  NSButton* cancel = ButtonTitled(window_.attachedSheet.contentView, @"Cancel");
  ASSERT_TRUE(cancel);
  [cancel performClick:nil];
  EXPECT_EQ(answered.WaitAndGetTitle(), u"no");
  ASSERT_TRUE(base::test::RunUntil([&] { return !window_.attachedSheet; }));

  content::ExecuteScriptAsync(popup, "navigator.requestMIDIAccess({sysex:true})");
  ASSERT_TRUE(base::test::RunUntil([&] {
    return TangentTabSurfaces::SurfacesOf(popup).size() == 1;
  }));
  EXPECT_TRUE(std::holds_alternative<surfaces::PermissionPromptFacts>(
      TangentTabSurfaces::SurfacesOf(popup)[0].facts));
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(shop).empty());
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(
      popup, TangentTabSurfaces::SurfacesOf(popup)[0].id,
      surfaces::SurfaceAction::kDismiss));
  EXPECT_EQ(Panes(view_), (std::vector{shop, popup}));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, ItsDownloadOutlivesIt) {
  ASSERT_NO_FATAL_FAILURE(Open(2));
  content::WebContents* shop = Page(host_, shops_[0]);
  content::WebContents* popup = PressForPopup(shop, host_);
  ASSERT_TRUE(popup);
  WaitForPanes({shop, popup});
  content::DownloadManager* manager =
      browser()->GetProfile()->GetDownloadManager();
  const auto downloads = [&] {
    content::DownloadManager::DownloadVector items;
    manager->GetAllDownloads(&items);
    return items;
  };
  // Chromium holds back the files of an insecure site.
  LoadLocal(popup);
  ASSERT_TRUE(content::ExecJs(popup, "location='/file'"));
  ASSERT_TRUE(base::test::RunUntil([&] { return !downloads().empty(); }));
  content::ExecuteScriptAsync(popup, "close()");
  WaitForPanes({shop});
  EXPECT_TRUE(base::test::RunUntil([&] {
    const auto items = downloads();
    return items.size() == 1 &&
           items[0]->GetState() == download::DownloadItem::COMPLETE;
  }));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPagePopupTest, IsNoOpenTabForOtherMacs) {
  ASSERT_NO_FATAL_FAILURE(Open(2));
  std::string report;
  TabReporter reporter(
      *host_->tab_strip_model(), space_,
      base::BindLambdaForTesting(
          [&](base::DictValue value) { report = EventJson(std::move(value)); }));
  reporter.Loaded();
  EXPECT_TRUE(base::test::RunUntil([&] { return !report.empty(); }));
  content::WebContents* shop = Page(host_, shops_[0]);
  report.clear();
  content::WebContents* popup = PressForPopup(shop, host_);
  ASSERT_TRUE(popup);
  WaitForPanes({shop, popup});
  Frames(300);
  EXPECT_NE(report.find("shop.test"), std::string::npos);
  EXPECT_EQ(report.find("login.test"), std::string::npos);
  EXPECT_EQ(report.find("side-by-side"), std::string::npos);
}

}  // namespace
}  // namespace tangent::presentation_test
