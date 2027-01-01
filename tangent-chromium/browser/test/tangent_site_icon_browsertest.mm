// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// A site says "something is unread" by changing its icon. The sidebar shows
// the icon each page asks for at that moment, and keeps it still: also with
// two tabs of one site that ask for different icons, and also if the site has
// a larger home-screen icon that doesn't show the news.

#include <atomic>

#include "base/strings/strcat.h"
#include "base/strings/string_util.h"
#include "chrome/browser/favicon/favicon_service_factory.h"
#include "components/favicon/core/favicon_service.h"
#include "content/public/browser/favicon_status.h"
#include "content/public/browser/navigation_entry.h"
#include "net/test/embedded_test_server/controllable_http_response.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/workspace_presentation_test.h"
#include "tangent/browser/ui/views/tangent_favicon_controller.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "ui/gfx/codec/png_codec.h"

namespace tangent::presentation_test {
namespace {

using control_test::Cut;
using control_test::Find;
using control_test::Frames;

// What a drawn icon consists of, in pixels. The site's icons are blue, their
// dot is red and the home-screen icon is green.
struct Drawn {
  int blue = 0;
  int red = 0;
  int green = 0;
};

class TangentSiteIconTest : public TangentWorkspacePresentationTest {
 protected:
  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    held_ = std::make_unique<net::test_server::ControllableHttpResponse>(
        embedded_test_server(), "/held");
    embedded_test_server()->RegisterRequestHandler(
        base::BindRepeating(&TangentSiteIconTest::Serve));
    ASSERT_TRUE(embedded_test_server()->Start());
  }

  // /chat/<icon>/<title>, /icon/<name><edge>.png, /slow/<icon>/<title>: a page
  // that isn't done until the test answers /held, and /late/<icon>/<title>: one
  // that is, but then adds a frame that isn't, and /bare/none/<title>: one that
  // names no icon and doesn't allow the usual one.
  static std::unique_ptr<net::test_server::HttpResponse> Serve(
      const net::test_server::HttpRequest& request) {
    const auto parts =
        base::SplitString(request.relative_url, "/", base::KEEP_WHITESPACE,
                          base::SPLIT_WANT_NONEMPTY);
    if (parts.size() < 2 || (parts[0] != "chat" && parts[0] != "slow" &&
                             parts[0] != "late" && parts[0] != "bare" &&
                             parts[0] != "icon"))
      return nullptr;
    auto response = std::make_unique<net::test_server::BasicHttpResponse>();
    if (parts[0] == "bare") {
      response->set_content_type("text/html");
      response->AddCustomHeader("Content-Security-Policy", "img-src 'none'");
      response->set_content(
          base::StrCat({"<!doctype html><title>", parts[2], "</title>"}));
      return response;
    }
    if (parts[0] != "icon") {
      response->set_content_type("text/html");
      response->set_content(base::StrCat(
          {"<!doctype html><title>", parts[2], "</title>",
           "<link rel=apple-touch-icon href=/icon/home180.png>",
           "<link rel=icon id=icon href=/icon/", parts[1], ".png>",
           parts[0] == "slow" ? "<img src=/held>" : "",
           parts[0] == "late"
               ? "<body onload=\"document.body.appendChild("
                 "document.createElement('iframe')).src = '/held'\">"
               : ""}));
      return response;
    }
    if ((parts[1] == "home180.png" && ++home_asks_ == cut_home_ask_) ||
        (parts[1] == "plain16.png" && ++small_asks_ == cut_small_ask_)) {
      // The connection closes without an answer.
      return std::make_unique<net::test_server::RawHttpResponse>("", "");
    }
    int edge = 0;
    base::StringToInt(
        parts[1].substr(parts[1].find_first_of("0123456789"),
                        parts[1].find('.') -
                            parts[1].find_first_of("0123456789")),
        &edge);
    SkBitmap bitmap;
    bitmap.allocN32Pixels(edge, edge);
    bitmap.eraseColor(parts[1].starts_with("home")
                          ? SkColorSetRGB(20, 160, 60)
                          : SkColorSetRGB(30, 80, 230));
    if (parts[1].starts_with("dot")) {
      bitmap.erase(SkColorSetRGB(235, 20, 20),
                   SkIRect::MakeLTRB(edge / 2, 0, edge, edge / 2));
    }
    const auto png = gfx::PNGCodec::EncodeBGRASkBitmap(bitmap, false);
    response->set_content_type("image/png");
    response->set_content(std::string(png->begin(), png->end()));
    return response;
  }

  GURL Chat(const std::string& icon, const std::string& title) {
    return embedded_test_server()->GetURL(
        "127.0.0.1", base::StrCat({"/chat/", icon, "/", title}));
  }

  // A tab in front, `one` as a row under the divider, `two` as a Favorite.
  void Open(const std::string& icon) {
    const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
    auto* host = AddBoundSpace(space);
    ASSERT_TRUE(host);
    const auto front =
        AddTab(host, true, GURL("data:text/html,<title>Front</title>"));
    const auto one = AddTab(host, false, Chat(icon, "ChatOne"));
    const auto two = AddTab(host, false, Chat(icon, "ChatTwo"));
    SelectSpace(space);
    SelectTab(front);
    one_ = service_->Resolve(TabTarget(one)).contents;
    two_ = service_->Resolve(TabTarget(two)).contents;
    ASSERT_TRUE(one_ && two_);
    ASSERT_TRUE(content::WaitForLoadStop(one_));
    ASSERT_TRUE(content::WaitForLoadStop(two_));
    auto* bridge =
        TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
    const auto saved = bridge->AddRow(
        base::Uuid::ParseLowercase(space), "Test space",
        Chat(icon, "ChatTwo"), u"ChatTwo", std::nullopt,
        base::Uuid::ParseLowercase(two));
    ASSERT_TRUE(saved);
    base::test::TestFuture<workspace::FavoriteMutationOutcome> done;
    service_->SetFavorite(SavedTarget(space, saved->AsLowercaseString()), two,
                          true, done.GetCallback());
    ASSERT_EQ(done.Get(), workspace::FavoriteMutationOutcome::kCommitted);
    two_ = service_->Resolve(TabTarget(two)).contents;
    ASSERT_TRUE(two_);

    window_ = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    window_.level = NSFloatingWindowLevel;
    [window_ orderFront:nil];
    [window_ makeKeyWindow];
    Frames(1500);
  }

  // The history knows `page` with its small icon.
  void Remember(const GURL& page) {
    SkBitmap blue;
    blue.allocN32Pixels(16, 16);
    blue.eraseColor(SkColorSetRGB(30, 80, 230));
    FaviconServiceFactory::GetForProfile(browser()->GetProfile(),
                                         ServiceAccessType::EXPLICIT_ACCESS)
        ->SetFavicons({page},
                      embedded_test_server()->GetURL("127.0.0.1",
                                                     "/icon/plain16.png"),
                      favicon_base::IconType::kFavicon,
                      gfx::Image::CreateFrom1xBitmap(blue));
  }

  // Only `page` as a row, with the tab in front of it.
  void OpenOne(const GURL& page) {
    const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
    auto* host = AddBoundSpace(space);
    ASSERT_TRUE(host);
    const auto front =
        AddTab(host, true, GURL("data:text/html,<title>Front</title>"));
    const auto one = AddTab(host, false, page);
    SelectSpace(space);
    SelectTab(front);
    one_ = service_->Resolve(TabTarget(one)).contents;
    ASSERT_TRUE(one_);
    window_ = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    window_.level = NSFloatingWindowLevel;
    [window_ orderFront:nil];
    [window_ makeKeyWindow];
  }

  void Ask(content::WebContents* page, const std::string& icon) {
    ASSERT_TRUE(content::ExecJs(
        page, content::JsReplace("document.getElementById('icon').href = $1",
                                 base::StrCat({"/icon/", icon, ".png"}))));
  }

  Drawn See(NSString* title, NSString* shot = nil) {
    return SeeAt(Place(title), shot);
  }

  NSRect Place(NSString* title) {
    EXPECT_TRUE(control_test::Appears(window_.contentView, title))
        << base::SysNSStringToUTF8(title);
    return [Find(window_.contentView, title) accessibilityFrame];
  }

  Drawn SeeAt(NSRect row, NSString* shot = nil) {
    Drawn drawn;
    control_test::ChromeControl control(view_, Prefix());
    NSBitmapImageRep* part = Cut(control.Save(shot), window_, row);
    for (int y = 0; y < part.pixelsHigh; ++y) {
      for (int x = 0; x < part.pixelsWide; ++x) {
        NSColor* color = [[part colorAtX:x y:y]
            colorUsingColorSpace:NSColorSpace.sRGBColorSpace];
        const double r = color.redComponent, g = color.greenComponent,
                     b = color.blueComponent;
        drawn.red += r > 0.7 && g < 0.35 && b < 0.35;
        drawn.blue += b > 0.7 && r < 0.4 && g < 0.5;
        drawn.green += g > 0.5 && r < 0.35 && b < 0.4;
      }
    }
    return drawn;
  }

  static NSString* Prefix() {
    const char* path = getenv("TANGENT_SITE_ICON_SHOTS");
    return path ? base::SysUTF8ToNSString(path) : nil;
  }

  testing::AssertionResult Becomes(
      NSString* title,
      base::FunctionRef<bool(const Drawn&)> right) {
    Drawn drawn;
    for (int i = 0; i < 100; ++i) {
      if (Find(window_.contentView, title)) {
        drawn = See(title);
        if (right(drawn))
          return testing::AssertionSuccess();
      }
      Frames(50);
    }
    return testing::AssertionFailure()
           << "it has " << drawn.blue << " blue, " << drawn.red << " red and "
           << drawn.green << " green pixels";
  }

  int Pushes() { return view_->favicon_controller()->pushes_for_testing(); }

  // Which request for an icon gets no answer, counted from 1.
  static inline std::atomic<int> home_asks_ = 0, small_asks_ = 0;
  static inline std::atomic<int> cut_home_ask_ = 0, cut_small_ask_ = 0;

  std::unique_ptr<net::test_server::ControllableHttpResponse> held_;
  raw_ptr<content::WebContents, DanglingUntriaged> one_ = nullptr;
  raw_ptr<content::WebContents, DanglingUntriaged> two_ = nullptr;
  NSWindow* __strong window_ = nil;
};

bool Dotted(const Drawn& icon) {
  return icon.red > 60 && icon.blue > 200 && !icon.green;
}
bool Plain(const Drawn& icon) {
  return !icon.red && icon.blue > 400 && !icon.green;
}
bool Home(const Drawn& icon) {
  return !icon.red && !icon.blue && icon.green > 400;
}

IN_PROC_BROWSER_TEST_F(TangentSiteIconTest, TheDotShowsAndStaysStill) {
  Open("plain32");
  EXPECT_TRUE(Becomes(@"ChatOne", Plain));
  EXPECT_TRUE(Becomes(@"ChatTwo", Plain));

  // One of the two has news. Only it shows them, and neither changes again.
  Ask(two_, "dot32");
  EXPECT_TRUE(Becomes(@"ChatTwo", Dotted));
  Frames(500);
  const int before = Pushes();
  for (int i = 0; i < 25; ++i) {
    EXPECT_TRUE(Dotted(See(@"ChatTwo"))) << i;
    EXPECT_TRUE(Plain(See(@"ChatOne"))) << i;
    // Whatever else redraws the list may not bring the other icon back.
    one_->NotifyNavigationStateChanged(content::INVALIDATE_TYPE_TITLE);
    Frames(40);
  }
  EXPECT_EQ(Pushes(), before);
  See(@"ChatTwo", @"favorite-dot");

  Ask(one_, "dot32");
  EXPECT_TRUE(Becomes(@"ChatOne", Dotted));
  See(@"ChatOne", @"both-dots");

  // Read: the dot goes, in the tab that was read.
  Ask(two_, "plain32");
  EXPECT_TRUE(Becomes(@"ChatTwo", Plain));
  EXPECT_TRUE(Dotted(See(@"ChatOne")));
}

IN_PROC_BROWSER_TEST_F(TangentSiteIconTest, TheDotStaysWhileTheSiteLoadsAPage) {
  Open("plain32");
  Ask(one_, "dot32");
  ASSERT_TRUE(Becomes(@"ChatOne", Dotted));
  // The row has no name while the next page hasn't said its title.
  const NSRect row = Place(@"ChatOne");
  content::NavigationController::LoadURLParams next(Chat("dot32", "ChatOne"));
  next.transition_type = ui::PAGE_TRANSITION_TYPED;
  one_->GetController().LoadURLWithParams(next);
  for (int i = 0; i < 25; ++i) {
    // The row can show a spinner in the icon's place, never the other icon.
    const Drawn icon = SeeAt(row);
    EXPECT_FALSE(icon.green || (icon.blue && !icon.red)) << i;
    Frames(20);
  }
  EXPECT_TRUE(content::WaitForLoadStop(one_));
  EXPECT_TRUE(Becomes(@"ChatOne", Dotted));
}

// 16px would be blurred, so the home-screen icon stands in, until the site
// has something to say.
IN_PROC_BROWSER_TEST_F(TangentSiteIconTest, ASmallIconGivesWayOnlyWithoutNews) {
  Open("plain16");
  EXPECT_TRUE(Becomes(@"ChatOne", Home));
  EXPECT_TRUE(Becomes(@"ChatTwo", Home));
  Ask(two_, "dot16");
  EXPECT_TRUE(Becomes(@"ChatTwo", Dotted));
  EXPECT_TRUE(Home(See(@"ChatOne")));
  Ask(two_, "plain16");
  EXPECT_TRUE(Becomes(@"ChatTwo", Home));
}

// A page that goes away, a closed tab or a lost connection ends a request
// without an answer. That says nothing about the icon.
IN_PROC_BROWSER_TEST_F(TangentSiteIconTest, AHomeIconThatWasCutOffStillComes) {
  cut_home_ask_ = 1;
  ASSERT_NO_FATAL_FAILURE(OpenOne(Chat("plain16", "ChatOne")));
  ASSERT_TRUE(content::WaitForLoadStop(one_));
  EXPECT_TRUE(Becomes(@"ChatOne", Home));
  EXPECT_EQ(home_asks_, 2);
}

IN_PROC_BROWSER_TEST_F(TangentSiteIconTest, AnIconCutOffWhileMeasuredStillGivesWay) {
  // The first request is Chromium's, for the icon itself.
  cut_small_ask_ = 2;
  ASSERT_NO_FATAL_FAILURE(OpenOne(Chat("plain16", "ChatOne")));
  ASSERT_TRUE(content::WaitForLoadStop(one_));
  EXPECT_TRUE(Becomes(@"ChatOne", Home));
  EXPECT_EQ(small_asks_, 3);
}

// A page that was open before has its icon at once, from the history. It
// names its larger ones only when it is done loading.
IN_PROC_BROWSER_TEST_F(TangentSiteIconTest, AKnownPageStillGetsItsHomeIcon) {
  const GURL page = embedded_test_server()->GetURL("127.0.0.1",
                                                   "/slow/plain16/ChatOne");
  Remember(page);
  ASSERT_NO_FATAL_FAILURE(OpenOne(page));
  held_->WaitForRequest();
  ASSERT_TRUE(base::test::RunUntil([&] {
    auto* entry = one_->GetController().GetLastCommittedEntry();
    return entry && entry->GetFavicon().valid && small_asks_ > 0;
  }));
  Frames(1000);
  EXPECT_EQ(home_asks_, 0);
  held_->Send("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
  held_->Done();
  ASSERT_TRUE(content::WaitForLoadStop(one_));
  EXPECT_TRUE(Becomes(@"ChatOne", Home));
}

// A page names its icons after it says that it is loaded. Whoever asks in
// between must not take that for an answer.
IN_PROC_BROWSER_TEST_F(TangentSiteIconTest, AnIconNamedLateStillShows) {
  const GURL page = embedded_test_server()->GetURL("127.0.0.1",
                                                   "/late/plain16/ChatOne");
  Remember(page);
  ASSERT_NO_FATAL_FAILURE(OpenOne(page));
  held_->WaitForRequest();
  ASSERT_TRUE(base::test::RunUntil([&] {
    return one_->IsDocumentOnLoadCompletedInPrimaryMainFrame();
  }));
  ASSERT_TRUE(one_->GetFaviconURLs().empty());
  // Anything that draws the list again looks for the icon.
  one_->NotifyNavigationStateChanged(content::INVALIDATE_TYPE_TITLE);
  Frames(300);
  EXPECT_EQ(home_asks_, 0);
  held_->Send("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
  held_->Done();
  ASSERT_TRUE(content::WaitForLoadStop(one_));
  EXPECT_TRUE(Becomes(@"ChatOne", Home));
}

// A page that never names one is left alone.
IN_PROC_BROWSER_TEST_F(TangentSiteIconTest, APageWithoutIconsIsNotAskedForOne) {
  ASSERT_NO_FATAL_FAILURE(OpenOne(
      embedded_test_server()->GetURL("127.0.0.1", "/bare/none/ChatOne")));
  ASSERT_TRUE(content::WaitForLoadStop(one_));
  Frames(500);
  ASSERT_TRUE(one_->GetFaviconURLs().empty());
  const int before = Pushes();
  one_->NotifyNavigationStateChanged(content::INVALIDATE_TYPE_TITLE);
  Frames(3000);
  EXPECT_EQ(Pushes(), before);
}

}  // namespace
}  // namespace tangent::presentation_test
