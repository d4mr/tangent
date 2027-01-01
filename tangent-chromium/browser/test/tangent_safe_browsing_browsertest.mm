// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Safe Browsing from end to end, against a made-up server and made-up sites:
// the browser fetches its lists, opens a listed site, shows Tangent's warning,
// and a real pointer or keyboard answers it.

#include <map>
#include <memory>
#include <string>
#include <string_view>
#include <vector>

#include "base/base64url.h"
#include "base/numerics/byte_conversions.h"
#include "base/strings/strcat.h"
#include "base/synchronization/lock.h"
#include "base/test/metrics/histogram_tester.h"
#include "base/timer/elapsed_timer.h"
#include "components/safe_browsing/core/browser/db/sb_protocol_manager_util.h"
#include "components/safe_browsing/core/common/proto/safebrowsingv5.pb.h"
#include "components/safe_browsing/core/common/safe_browsing_prefs.h"
#include "components/safe_browsing/core/common/safebrowsing_switches.h"
#include "crypto/hash.h"
#include "net/base/url_util.h"
#include "tangent/browser/safe_browsing/tangent_sb_config.h"
#include "tangent/browser/safe_browsing/tangent_warning_page.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/workspace_presentation_test.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#include "tangent/browser/ui/views/tangent_gpui_host_views_mac.h"

namespace tangent::presentation_test {
namespace {

using control_test::ChromeControl;
using control_test::Find;
using control_test::Frames;

// One made-up site for each list that Google publishes.
constexpr char kDeceptive[] = "tricky.test";
constexpr char kMalware[] = "harmful.test";
constexpr char kUnwanted[] = "bundled.test";
// By number: names mean something only once the fixture is set up, and this is
// its first page.
constexpr char kSafe[] = "127.0.0.1";

NSString* const kSwitch = @"Warn About Dangerous Sites";

std::string HashOf(std::string_view host) {
  return ::safe_browsing::SBProtocolManagerUtil::GetFullHash(
      GURL(base::StrCat({"http://", host, "/"})));
}

// What Tangent's relay answers (release/safe-worker), and Google behind it.
class FakeSafeBrowsing {
 public:
  enum class Mode {
    kUp,
    // The relay answers, Google doesn't: "nothing known", valid for a moment.
    kGoogleDown,
    kError,
    // Takes the question and never answers.
    kSilent,
  };

  FakeSafeBrowsing() {
    server_.RegisterRequestHandler(base::BindRepeating(
        &FakeSafeBrowsing::Handle, base::Unretained(this)));
  }

  ~FakeSafeBrowsing() {
    ::safe_browsing::SetSbV5UrlPrefixForTesting(nullptr);
  }

  // Before the browser starts, so that nothing ever asks a real server.
  void Listen() {
    ASSERT_TRUE(server_.InitializeAndListen());
    prefix_ = server_.GetURL("/v5").spec();
    ::safe_browsing::SetSbV5UrlPrefixForTesting(prefix_.c_str());
  }
  void Start() { server_.StartAcceptingConnections(); }

  void set_mode(Mode mode) {
    base::AutoLock hold(lock_);
    mode_ = mode;
  }
  int Searches() {
    base::AutoLock hold(lock_);
    return searches_;
  }
  // Of any kind, lists too.
  int Requests() {
    base::AutoLock hold(lock_);
    return requests_;
  }

 private:
  using Response = std::unique_ptr<net::test_server::HttpResponse>;

  // On the server's own thread.
  Response Handle(const net::test_server::HttpRequest& request) {
    {
      base::AutoLock hold(lock_);
      ++requests_;
    }
    // Nothing about the person or the page: no cookie, no referrer, and
    // nothing in the address but the question.
    EXPECT_FALSE(request.headers.contains("Cookie"));
    EXPECT_FALSE(request.headers.contains("Referer"));
    const GURL url = request.GetURL();
    std::string encoded, question, type;
    EXPECT_TRUE(net::GetValueForKeyInQuery(url, "$req", &encoded));
    EXPECT_TRUE(net::GetValueForKeyInQuery(url, "$ct", &type));
    EXPECT_EQ(type, "application/x-protobuf");
    EXPECT_FALSE(net::GetValueForKeyInQuery(url, "key", &type));
    EXPECT_TRUE(base::Base64UrlDecode(
        encoded, base::Base64UrlDecodePolicy::IGNORE_PADDING, &question));

    std::string answer;
    Mode mode;
    const bool search = url.path() == "/v5/hashes:search";
    {
      base::AutoLock hold(lock_);
      mode = mode_;
      searches_ += search;
    }
    if (mode == Mode::kSilent) {
      return std::make_unique<net::test_server::HungResponse>();
    }
    if (search) {
      answer = Search(question, mode);
    } else {
      EXPECT_EQ(url.path(), "/v5/hashLists:batchGet");
      answer = Lists(question);
    }
    auto response = std::make_unique<net::test_server::BasicHttpResponse>();
    if (mode == Mode::kError) {
      response->set_code(net::HTTP_SERVICE_UNAVAILABLE);
      return response;
    }
    response->set_content_type("application/x-protobuf");
    response->set_content(answer);
    return response;
  }

  static std::string Lists(const std::string& question) {
    static constexpr std::pair<std::string_view, std::string_view> kListed[] = {
        {"se-4b", kDeceptive}, {"mw-4b", kMalware}, {"uws-4b", kUnwanted}};
    ::safe_browsing::V5::BatchGetHashListsRequest asked;
    EXPECT_TRUE(asked.ParseFromString(question));
    ::safe_browsing::V5::BatchGetHashListsResponse answer;
    for (const std::string& name : asked.names()) {
      auto* list = answer.add_hash_lists();
      list->set_name(name);
      list->mutable_minimum_wait_duration()->set_seconds(24 * 60 * 60);
      for (const auto& [listed, host] : kListed) {
        if (name != listed) {
          continue;
        }
        const std::string start = HashOf(host).substr(0, 4);
        list->set_version("1");
        list->mutable_minimum_wait_duration()->set_seconds(1800);
        list->mutable_additions_four_bytes()->set_first_value(
            base::U32FromBigEndian(base::as_byte_span(start).first<4>()));
        const auto sum = crypto::hash::Sha256(base::as_byte_span(start));
        list->set_sha256_checksum(std::string(sum.begin(), sum.end()));
      }
    }
    return answer.SerializeAsString();
  }

  static std::string Search(const std::string& question, Mode mode) {
    using ::safe_browsing::V5::ThreatType;
    static constexpr std::pair<std::string_view, ThreatType> kKnown[] = {
        {kDeceptive, ThreatType::SOCIAL_ENGINEERING},
        {kMalware, ThreatType::MALWARE},
        {kUnwanted, ThreatType::UNWANTED_SOFTWARE}};
    ::safe_browsing::V5::SearchHashesRequest asked;
    EXPECT_TRUE(asked.ParseFromString(question));
    ::safe_browsing::V5::SearchHashesResponse answer;
    answer.mutable_cache_duration()->set_seconds(mode == Mode::kUp ? 300 : 2);
    for (const std::string& start : asked.hash_prefixes()) {
      EXPECT_EQ(start.size(), 4u);
      for (const auto& [host, threat] : kKnown) {
        if (mode == Mode::kUp && HashOf(host).starts_with(start)) {
          auto* match = answer.add_full_hashes();
          match->set_full_hash(HashOf(host));
          match->add_full_hash_details()->set_threat_type(threat);
        }
      }
    }
    return answer.SerializeAsString();
  }

  net::EmbeddedTestServer server_;
  std::string prefix_;
  base::Lock lock_;
  Mode mode_ GUARDED_BY(lock_) = Mode::kUp;
  int searches_ GUARDED_BY(lock_) = 0;
  int requests_ GUARDED_BY(lock_) = 0;
};

using Mode = FakeSafeBrowsing::Mode;

class TangentSafeBrowsingTest : public TangentWorkspacePresentationTest {
 protected:
  void SetUp() override {
    ASSERT_NO_FATAL_FAILURE(service_answers_.Listen());
    TangentWorkspacePresentationTest::SetUp();
  }

  void SetUpCommandLine(base::CommandLine* command) override {
    TangentWorkspacePresentationTest::SetUpCommandLine(command);
    // The first lists come after 10 to 20 seconds and not after minutes.
    command->AppendSwitch(
        ::safe_browsing::switches::kSbFastInitialListsUpdate);
    // Only that there is one counts: the made-up server answers in its place.
    command->AppendSwitchASCII(safe_browsing::kProxyUrlSwitch, ServerUrl());
  }

  void SetUpOnMainThread() override {
    if (ServerThere()) {
      service_answers_.Start();
    }
    embedded_test_server()->RegisterRequestHandler(
        base::BindRepeating(&TangentSafeBrowsingTest::Site));
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    host_resolver()->AddRule("*", "127.0.0.1");
    if (!embedded_test_server()->Started()) {
      ASSERT_TRUE(embedded_test_server()->Start());
    }
    const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
    host_ = AddBoundSpace(space);
    ASSERT_TRUE(host_);
    const auto tab = AddTab(host_, true, At(kSafe));
    SelectSpace(space);
    SelectTab(tab);
    page_ = view_->EffectiveActiveWebContents();
    ASSERT_TRUE(content::WaitForLoadStop(page_));
    window_ = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    BringForward(window_);
    ASSERT_TRUE(
        base::test::RunUntil([&] { return Find(window_, @"Address") != nil; }));
    if (ServerThere()) {
      ASSERT_NO_FATAL_FAILURE(WaitForLists());
    }
  }

  void TearDownOnMainThread() override {
    page_ = nullptr;
    host_ = nullptr;
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }

  // A page in a window behind others ignores the pointer.
  static void BringForward(NSWindow* window) {
    window.level = NSFloatingWindowLevel;
    [window orderFront:nil];
    [window makeKeyWindow];
  }

  virtual bool ServerThere() const { return true; }
  virtual std::string ServerUrl() const { return "https://safe.test"; }

  // Until each published list is on the disk and in use.
  void WaitForLists() {
    for (int i = 0; i < 200 && ListsApplied() < 3; ++i) {
      Frames(150);
    }
    ASSERT_EQ(ListsApplied(), 3);
    Frames(300);
  }

  static std::unique_ptr<net::test_server::HttpResponse> Site(
      const net::test_server::HttpRequest& request) {
    const GURL url = request.GetURL();
    if (!url.path().starts_with("/site")) {
      return nullptr;
    }
    std::string frame;
    net::GetValueForKeyInQuery(url, "frame", &frame);
    auto response = std::make_unique<net::test_server::BasicHttpResponse>();
    response->set_content_type("text/html");
    response->set_content(base::StrCat(
        {"<!doctype html><title>Made-up site</title><h1 id=site>A made-up "
         "site</h1>",
         frame.empty() ? "" : base::StrCat({"<iframe src='", frame, "'>"})}));
    return response;
  }

  GURL At(std::string_view host, std::string_view path = "/site") {
    return embedded_test_server()->GetURL(host, path);
  }

  static bool Js(content::WebContents* page, std::string_view script) {
    return content::EvalJs(page, script, content::EXECUTE_SCRIPT_NO_USER_GESTURE)
        .ExtractBool();
  }
  static bool Warned(content::WebContents* page) {
    return Js(page, "!!document.querySelector('main[role=alertdialog]')");
  }
  static bool Opened(content::WebContents* page) {
    return Js(page, "!!document.getElementById('site')");
  }
  static std::string Text(content::WebContents* page, std::string_view id) {
    return content::EvalJs(
               page, content::JsReplace(
                         "document.getElementById($1).innerText", id))
        .ExtractString();
  }

  // A warning is no successful navigation, so only the end of loading counts.
  void Go(content::WebContents* page, const GURL& url) {
    page->GetController().LoadURL(url, content::Referrer(),
                                  ui::PAGE_TRANSITION_TYPED, std::string());
    content::WaitForLoadStop(page);
    ASSERT_EQ(page->GetVisibleURL(), url);
  }

  // Until the page has drawn its first picture: Chromium drops the pointer and
  // keys before that, and a busy Mac takes seconds to get there.
  void Drawn(content::WebContents* page) {
    ASSERT_TRUE(base::test::RunUntil([&] {
      return Js(page, "performance.getEntriesByType('paint').length>0");
    }));
    content::SimulateEndOfPaintHoldingOnPrimaryMainFrame(page);
    ASSERT_TRUE(Js(page, "true"));
    Frames(300);
  }

  // The browser asks twice for a page on the list of deceptive sites: its ad
  // filter reads that list too, at the same moment (CheckUrlForSubresourceFilter
  // in sb_local_database_manager.cc). The other two lists are asked about once.
  void ExpectAsked(int before, std::string_view host) {
    const int asked = service_answers_.Searches() - before;
    EXPECT_GE(asked, 1) << host;
    EXPECT_LE(asked, host == kDeceptive ? 2 : 1) << host;
  }

  void ExpectWarning(content::WebContents* page,
                     std::string_view heading,
                     std::string_view host) {
    ASSERT_TRUE(Warned(page));
    ASSERT_NO_FATAL_FAILURE(Drawn(page));
    EXPECT_FALSE(Opened(page));
    EXPECT_EQ(Text(page, "heading"), heading);
    EXPECT_NE(Text(page, "message").find(host), std::string::npos);
    // The credit and the notice Google asks for, on every warning.
    const std::string footer =
        content::EvalJs(page, "document.querySelector('footer').innerText")
            .ExtractString();
    EXPECT_NE(footer.find("Advisory provided by Google"), std::string::npos);
    EXPECT_NE(footer.find("may be mistaken"), std::string::npos);
    const std::string all =
        content::EvalJs(page, "document.body.innerText").ExtractString();
    EXPECT_EQ(all.find("Chrom"), std::string::npos);
    EXPECT_FALSE(Js(page, "getComputedStyle(document.getElementById("
                          "'details')).display!=='none'"));
  }

  static security_state::SecurityLevel Level(content::WebContents* page) {
    return chrome_security_state::GetSecurityLevel(page);
  }

  // A pointer press on the element, through the window's own events.
  void Press(content::WebContents* page, const std::string& id) {
    SCOPED_TRACE(id);
    ASSERT_NO_FATAL_FAILURE(Drawn(page));
    const gfx::Point at = gfx::ToRoundedPoint(
        content::GetCenterCoordinatesOfElementWithId(page, id));
    NSView* pane = page->GetContentNativeView().GetNativeNSView();
    NSWindow* window = pane.window;
    ASSERT_TRUE(window);
    const NSRect frame = [pane convertRect:pane.bounds toView:nil];
    const NSPoint point =
        NSMakePoint(NSMinX(frame) + at.x(), NSMaxY(frame) - at.y());
    ASSERT_TRUE(NSPointInRect(point, frame)) << "scrolled out of sight";
    NSView* hit = [window.contentView
        hitTest:[window.contentView.superview convertPoint:point fromView:nil]];
    ASSERT_TRUE([hit isDescendantOf:pane]);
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

  void Shot(NSString* name) {
    ChromeControl(view_, NSProcessInfo.processInfo
                             .environment[@"TANGENT_SAFE_BROWSING_CAPTURE"])
        .Save(name);
  }

  void OpenPrivacy() {
    ASSERT_TRUE(view_->HandleBrowserCommand(IDC_OPTIONS));
    Frames(700);
    ASSERT_NO_FATAL_FAILURE(ChromeControl(view_, nil).Click(
        {.label = @"Privacy", .shot = @"section"}));
    Frames(400);
  }

  // Scrolls down the settings until `label` is well in view: macOS is only told
  // about rows that are. Says whether the switch came by on the way.
  void ScrollDownTo(NSString* label, bool& switch_seen) {
    auto* host = gpui_bridge_internal::HostViewFor(view_->gpui_handle());
    const NSRect frame = window_.frame;
    // Over the page, not over the list of sections.
    const NSPoint at = [window_
        convertPointFromScreen:NSMakePoint(NSMaxX(frame) - NSWidth(frame) / 4,
                                           NSMidY(frame))];
    const CGFloat top = NSMaxY(NSScreen.screens.firstObject.frame);
    for (int i = 0; i < 150; ++i) {
      switch_seen |= Find(window_, kSwitch) != nil;
      id row = Find(window_, label);
      if (row && NSMinY([row accessibilityFrame]) > NSMinY(frame) + 60) {
        Frames(400);
        return;
      }
      CGEventRef wheel = CGEventCreateScrollWheelEvent(
          nullptr, kCGScrollEventUnitPixel, 1, -30);
      CGEventSetLocation(wheel, CGPointMake(at.x, top - at.y));
      [host scrollWheel:[NSEvent eventWithCGEvent:wheel]];
      CFRelease(wheel);
      Frames(60);
    }
    FAIL() << "The row never came into view";
  }

  // Details, then "open it anyway", then the site itself.
  void OpenAnyway(content::WebContents* page) {
    ASSERT_NO_FATAL_FAILURE(Press(page, "details-button"));
    ASSERT_TRUE(Js(page, "!document.getElementById('details').hidden"));
    ASSERT_NO_FATAL_FAILURE(Press(page, "proceed"));
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return !page->IsLoading() && Opened(page); }));
  }

  FakeSafeBrowsing service_answers_;
  base::HistogramTester histograms_;
  raw_ptr<Browser> host_ = nullptr;
  raw_ptr<content::WebContents> page_ = nullptr;
  NSWindow* window_ = nil;

 private:
  int ListsApplied() {
    int count = 0;
    for (const auto& bucket : histograms_.GetAllSamples(
             "SafeBrowsing.V5ProcessFullUpdate.ApplyUpdate.Result")) {
      count += bucket.count;
    }
    return count;
  }
};

IN_PROC_BROWSER_TEST_F(TangentSafeBrowsingTest, EachKindWarnsAndGoesBack) {
  // Nobody is asked about a page that is on no list.
  EXPECT_TRUE(Opened(page_));
  EXPECT_EQ(service_answers_.Searches(), 0);

  const struct {
    const char* host;
    const char* heading;
  } kKinds[] = {{kDeceptive, "This site may be deceptive"},
                {kMalware, "This site may harm your Mac"},
                {kUnwanted, "This site may offer harmful programs"}};
  for (const auto& kind : kKinds) {
    SCOPED_TRACE(kind.host);
    const int before = service_answers_.Searches();
    ASSERT_NO_FATAL_FAILURE(Go(page_, At(kind.host)));
    ASSERT_NO_FATAL_FAILURE(ExpectWarning(page_, kind.heading, kind.host));
    ExpectAsked(before, kind.host);
    EXPECT_EQ(Level(page_), security_state::DANGEROUS);
    Shot(base::SysUTF8ToNSString(kind.host));

    ASSERT_NO_FATAL_FAILURE(Press(page_, "primary"));
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return !page_->IsLoading() && Opened(page_); }));
    EXPECT_EQ(page_->GetVisibleURL(), At(kSafe));
    EXPECT_NE(Level(page_), security_state::DANGEROUS);
  }
}

IN_PROC_BROWSER_TEST_F(TangentSafeBrowsingTest, OpenAnywayIsForThatSiteAndTab) {
  ASSERT_NO_FATAL_FAILURE(Go(page_, At(kDeceptive)));
  ASSERT_TRUE(Warned(page_));
  ASSERT_NO_FATAL_FAILURE(OpenAnyway(page_));
  EXPECT_EQ(page_->GetVisibleURL(), At(kDeceptive));
  // The address keeps saying it.
  EXPECT_EQ(Level(page_), security_state::DANGEROUS);
  ASSERT_NO_FATAL_FAILURE(Drawn(page_));
  Shot(@"opened-anyway");

  // Another page of it: no second question. Another listed site: a warning.
  ASSERT_NO_FATAL_FAILURE(Go(page_, At(kDeceptive, "/site/next")));
  EXPECT_TRUE(Opened(page_));
  ASSERT_NO_FATAL_FAILURE(Go(page_, At(kMalware)));
  EXPECT_TRUE(Warned(page_));

  // Another tab knows nothing of it.
  const std::string other = AddTab(host_, false, At(kSafe));
  content::WebContents* second = TangentTabId::FindInModel(
      host_->tab_strip_model(), base::Uuid::ParseLowercase(other));
  ASSERT_TRUE(content::WaitForLoadStop(second));
  SelectTab(other);
  ASSERT_NO_FATAL_FAILURE(Go(second, At(kDeceptive)));
  EXPECT_TRUE(Warned(second));
  EXPECT_TRUE(Warned(page_));
}

// Chromium asks about the page only, not about what it shows in a frame
// (BrowserURLLoaderThrottle::WillStartRequest). If that changes, the warning
// needs words for a safe page with a listed frame: today it has none.
IN_PROC_BROWSER_TEST_F(TangentSafeBrowsingTest, OnlyThePageItselfIsChecked) {
  ASSERT_NO_FATAL_FAILURE(Go(
      page_, At(kSafe, base::StrCat({"/site?frame=", At(kMalware).spec()}))));
  EXPECT_TRUE(Opened(page_));
  content::RenderFrameHost* frame = content::ChildFrameAt(page_, 0);
  ASSERT_TRUE(frame);
  EXPECT_EQ(frame->GetLastCommittedURL(), At(kMalware));
  EXPECT_FALSE(frame->IsErrorDocument());
  EXPECT_EQ(service_answers_.Searches(), 0);
}

IN_PROC_BROWSER_TEST_F(TangentSafeBrowsingTest, TheKeyboardReachesEverything) {
  ASSERT_NO_FATAL_FAILURE(Go(page_, At(kDeceptive)));
  ASSERT_TRUE(Warned(page_));
  ASSERT_NO_FATAL_FAILURE(Drawn(page_));
  page_->Focus();
  auto key = [&](ui::DomKey dom, ui::DomCode code, ui::KeyboardCode vkey) {
    content::SimulateKeyPress(page_, dom, code, vkey, false, false, false,
                              false);
    Frames(150);
  };
  auto tab_to = [&](std::string_view id) {
    for (int i = 0; i < 8; ++i) {
      if (Js(page_, content::JsReplace("document.activeElement.id===$1", id))) {
        return true;
      }
      key(ui::DomKey::TAB, ui::DomCode::TAB, ui::VKEY_TAB);
    }
    return false;
  };
  for (const char* id : {"learn", "primary", "details-button"}) {
    EXPECT_TRUE(tab_to(id)) << id;
    // The ring is there for the keyboard.
    EXPECT_TRUE(Js(page_, "document.activeElement.matches(':focus-visible') &&"
                          "getComputedStyle(document.activeElement)"
                          ".outlineStyle!=='none'"))
        << id;
  }
  key(ui::DomKey::FromCharacter(' '), ui::DomCode::SPACE, ui::VKEY_SPACE);
  EXPECT_TRUE(Js(page_, "!document.getElementById('details').hidden"));
  Shot(@"keyboard");
  EXPECT_TRUE(tab_to("proceed"));
  EXPECT_TRUE(tab_to("credit"));
  EXPECT_TRUE(tab_to("primary"));
  key(ui::DomKey::ENTER, ui::DomCode::ENTER, ui::VKEY_RETURN);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return !page_->IsLoading() && Opened(page_); }));
  EXPECT_EQ(page_->GetVisibleURL(), At(kSafe));
}

IN_PROC_BROWSER_TEST_F(TangentSafeBrowsingTest, TheLinksOpenATab) {
  const struct {
    const char* id;
    GURL url;
  } kLinks[] = {
      {"learn", safe_browsing::LearnMoreUrl(
                    safe_browsing::WarningKind::kDeceptive)},
      {"credit", safe_browsing::GoogleSafeBrowsing().credit_url}};
  const auto warned = TangentTabId::GetOrCreate(page_).AsLowercaseString();
  for (const auto& link : kLinks) {
    SCOPED_TRACE(link.id);
    SelectTab(warned);
    ASSERT_NO_FATAL_FAILURE(Go(page_, At(kDeceptive)));
    ASSERT_TRUE(Warned(page_));
    const int tabs = host_->tab_strip_model()->count();
    ASSERT_NO_FATAL_FAILURE(Press(page_, link.id));
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return host_->tab_strip_model()->count() == tabs + 1; }));
    ASSERT_TRUE(base::test::RunUntil([&] {
      return view_->EffectiveActiveWebContents() != page_.get();
    }));
    EXPECT_EQ(view_->EffectiveActiveWebContents()->GetVisibleURL(), link.url);
    EXPECT_TRUE(Warned(page_));
  }
}

IN_PROC_BROWSER_TEST_F(TangentSafeBrowsingTest, FitsANarrowWindow) {
  ASSERT_NO_FATAL_FAILURE(Go(page_, At(kDeceptive)));
  ASSERT_TRUE(Warned(page_));
  // The smallest a person can make it (TangentBrowserViewLayout::GetMinimumSize);
  // setFrame would go below that.
  const int before = content::EvalJs(page_, "innerWidth").ExtractInt();
  [window_ setFrame:NSMakeRect(NSMinX(window_.frame), NSMinY(window_.frame),
                               600, 400)
            display:YES];
  ASSERT_TRUE(base::test::RunUntil([&] {
    return content::EvalJs(page_, "innerWidth").ExtractInt() < before;
  }));
  Frames(500);
  ASSERT_NO_FATAL_FAILURE(Press(page_, "details-button"));
  EXPECT_TRUE(Js(page_, "document.scrollingElement.scrollWidth<=innerWidth"));
  Shot(@"narrow");
}

IN_PROC_BROWSER_TEST_F(TangentSafeBrowsingTest, IncognitoWarnsToo) {
  auto* secret =
      BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
  auto* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(secret));
  ASSERT_TRUE(view);
  view->InitializeWorkspaceViewportForTesting();
  base::RunLoop().RunUntilIdle();
  const auto tab = AddTab(secret, true, At(kSafe));
  base::test::TestFuture<TabSelectionOutcome> selected;
  service_->SelectTab(
      view->viewport_id(),
      workspace::TabTarget{
          ProfileKey(ProfileRuntimeKey(secret->GetProfile())), TabId(tab)},
      selected.GetCallback());
  ASSERT_EQ(selected.Get(), TabSelectionOutcome::kSelected);
  content::WebContents* page = view->EffectiveActiveWebContents();
  ASSERT_TRUE(page->GetBrowserContext()->IsOffTheRecord());
  ASSERT_TRUE(content::WaitForLoadStop(page));
  BringForward(view->GetWidget()->GetNativeWindow().GetNativeNSWindow());

  ASSERT_NO_FATAL_FAILURE(Go(page, At(kDeceptive)));
  ASSERT_NO_FATAL_FAILURE(
      ExpectWarning(page, "This site may be deceptive", kDeceptive));
  ASSERT_NO_FATAL_FAILURE(OpenAnyway(page));

  // The normal window asks and warns for itself.
  const int searches = service_answers_.Searches();
  ASSERT_NO_FATAL_FAILURE(Go(page_, At(kDeceptive)));
  EXPECT_TRUE(Warned(page_));
  ExpectAsked(searches, kDeceptive);
}

IN_PROC_BROWSER_TEST_F(TangentSafeBrowsingTest, TheSwitchTurnsItOff) {
  PrefService* prefs = host_->GetProfile()->GetPrefs();
  ASSERT_TRUE(::safe_browsing::IsSafeBrowsingEnabled(*prefs));
  ASSERT_NO_FATAL_FAILURE(OpenPrivacy());
  ChromeControl controls(view_, nil);
  bool seen = false;
  ASSERT_NO_FATAL_FAILURE(ScrollDownTo(kSwitch, seen));
  Shot(@"settings");
  // Off by pointer, on again by keyboard: a focus ring left from the keyboard
  // would dim with the hovered switch and count as paint beside it.
  ASSERT_NO_FATAL_FAILURE(controls.Click({.label = kSwitch, .shot = @"off"}));
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return !::safe_browsing::IsSafeBrowsingEnabled(*prefs); }));
  Frames(500);
  ASSERT_NO_FATAL_FAILURE(Go(page_, At(kDeceptive)));
  EXPECT_TRUE(Opened(page_));
  EXPECT_EQ(service_answers_.Searches(), 0);

  // The tab list and every section can come before the row, so it takes several
  // rounds, and the page moves with the focus.
  bool reached = false;
  for (int i = 0; i < 6 && !reached; ++i) {
    ASSERT_NO_FATAL_FAILURE(ScrollDownTo(kSwitch, seen));
    reached = controls.TabTo(kSwitch, @"switch");
  }
  ASSERT_TRUE(reached);
  controls.Key(ui::VKEY_SPACE);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return ::safe_browsing::IsSafeBrowsingEnabled(*prefs); }));
  Frames(500);
  ASSERT_NO_FATAL_FAILURE(Go(page_, At(kMalware)));
  EXPECT_TRUE(Warned(page_));
}

IN_PROC_BROWSER_TEST_F(TangentSafeBrowsingTest, AnOutageIsOverSoon) {
  service_answers_.set_mode(Mode::kGoogleDown);
  ASSERT_NO_FATAL_FAILURE(Go(page_, At(kDeceptive)));
  EXPECT_TRUE(Opened(page_));
  ExpectAsked(0, kDeceptive);

  service_answers_.set_mode(Mode::kUp);
  Frames(2500);
  ASSERT_NO_FATAL_FAILURE(Go(page_, At(kDeceptive, "/site/next")));
  EXPECT_TRUE(Warned(page_));
}

IN_PROC_BROWSER_TEST_F(TangentSafeBrowsingTest, AnErrorOpensThePage) {
  service_answers_.set_mode(Mode::kError);
  ASSERT_NO_FATAL_FAILURE(Go(page_, At(kDeceptive)));
  EXPECT_TRUE(Opened(page_));
}

// For how many milliseconds the check held a page that was ready to open. The
// whole way to the page takes seconds on a busy Mac by itself.
constexpr char kHeld[] = "SafeBrowsing.BrowserThrottle.TotalDelay2.FromNetwork";

IN_PROC_BROWSER_TEST_F(TangentSafeBrowsingTest, SilenceHoldsAPageForSeconds) {
  service_answers_.set_mode(Mode::kSilent);
  // Every other page doesn't even ask.
  ASSERT_NO_FATAL_FAILURE(Go(page_, At("other.test")));
  EXPECT_TRUE(Opened(page_));
  EXPECT_EQ(service_answers_.Searches(), 0);

  base::HistogramTester page;
  ASSERT_NO_FATAL_FAILURE(Go(page_, At(kDeceptive)));
  EXPECT_TRUE(Opened(page_));
  LOG(INFO) << "Held for " << page.GetTotalSum(kHeld) << " ms";
  EXPECT_GT(page.GetTotalSum(kHeld), 0);
  EXPECT_LT(page.GetTotalSum(kHeld), 8000);
}

// The first start without a server, or without the internet.
class TangentWithoutSafeBrowsingServerTest : public TangentSafeBrowsingTest {
 protected:
  bool ServerThere() const override { return false; }
};

IN_PROC_BROWSER_TEST_F(TangentWithoutSafeBrowsingServerTest,
                       EveryPageOpensAtOnce) {
  // A check that gets no answer gives up after five seconds.
  for (const char* host : {kDeceptive, kMalware, kSafe}) {
    base::HistogramTester page;
    ASSERT_NO_FATAL_FAILURE(Go(page_, At(host)));
    EXPECT_TRUE(Opened(page_));
    EXPECT_FALSE(page.GetAllSamples(kHeld).empty()) << host;
    EXPECT_LT(page.GetTotalSum(kHeld), 2500) << host;
  }
}

// A build that names no server, as every build does until the relay is live.
class TangentWithoutSafeBrowsingTest : public TangentSafeBrowsingTest {
 protected:
  void SetUpOnMainThread() override {
    TangentSafeBrowsingTest::SetUpOnMainThread();
    // It would answer if anything asked.
    service_answers_.Start();
  }
  bool ServerThere() const override { return false; }
  std::string ServerUrl() const override { return std::string(); }
};

IN_PROC_BROWSER_TEST_F(TangentWithoutSafeBrowsingTest, NothingAsksOrClaims) {
  PrefService* prefs = host_->GetProfile()->GetPrefs();
  EXPECT_FALSE(prefs->GetBoolean(prefs::kSafeBrowsingEnabled));
  // Not even for a profile that says it is on.
  prefs->SetBoolean(prefs::kSafeBrowsingEnabled, true);
  EXPECT_FALSE(::safe_browsing::IsSafeBrowsingEnabled(*prefs));
  // Longer than the 20 seconds within which the first lists are asked for.
  const base::ElapsedTimer waited;
  while (waited.Elapsed() < base::Seconds(25)) {
    for (const char* host : {kDeceptive, kMalware, kUnwanted}) {
      ASSERT_NO_FATAL_FAILURE(Go(page_, At(host)));
      ASSERT_TRUE(Opened(page_)) << host;
    }
    Frames(500);
  }
  EXPECT_EQ(service_answers_.Requests(), 0);

  ASSERT_NO_FATAL_FAILURE(OpenPrivacy());
  EXPECT_NE(Find(window_, @"Always Use HTTPS"), nil);
  // Past where the group would be.
  bool seen = false;
  ASSERT_NO_FATAL_FAILURE(ScrollDownTo(@"Clear Browsing Data", seen));
  EXPECT_FALSE(seen);
  Shot(@"settings-without");
  ChromeControl controls(view_, nil);
  controls.Key(ui::VKEY_ESCAPE);
  Frames(400);

  // The full settings page has a group for it, which stays hidden. A page
  // behind Settings draws nothing and may never make its groups.
  SelectTab(TangentTabId::GetOrCreate(page_).AsLowercaseString());
  ASSERT_NO_FATAL_FAILURE(Go(page_, GURL("chrome://settings/security")));
  constexpr char kGroup[] = R"((() => {
    const find = root => {
      for (const element of root.querySelectorAll('*')) {
        if (element.id === 'safeBrowsingSection') return element;
        const found = element.shadowRoot && find(element.shadowRoot);
        if (found) return found;
      }
      return null;
    };
    return find(document);
  })())";
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return Js(page_, base::StrCat({"!!", kGroup})); }));
  EXPECT_FALSE(
      Js(page_, base::StrCat({kGroup, ".checkVisibility()"})));
}

}  // namespace
}  // namespace tangent::presentation_test
