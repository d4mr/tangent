// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// What a page may have loaded before anyone clicks: documents of its own site,
// and nothing else.

#include <memory>
#include <string>
#include <string_view>
#include <vector>

#include "base/functional/bind.h"
#include "base/synchronization/lock.h"
#include "base/test/run_until.h"
#include "chrome/browser/extensions/component_loader.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "content/public/test/test_navigation_observer.h"
#include "extensions/browser/background_script_executor.h"
#include "net/dns/mock_host_resolver.h"
#include "net/test/embedded_test_server/embedded_test_server.h"
#include "net/test/embedded_test_server/http_request.h"
#include "net/test/embedded_test_server/http_response.h"
#include "tangent/browser/extensions/ublock_bridge.h"
#include "tangent/browser/privacy/page_prefetch.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "tangent/common/ublock_constants.h"

namespace tangent {
namespace {

// Chromium only prefetches from origins it trusts, and "localhost" is one
// without a certificate. These two are different sites.
constexpr char kSite[] = "site.localhost";
constexpr char kOther[] = "other.localhost";

class TangentPagePrefetchTest : public TangentBrowserTestBase {
 protected:
  struct Request {
    std::string host;
    std::string path;
    std::string purpose;
    std::string gpc;
  };

  void SetUpOnMainThread() override {
    TangentBrowserTestBase::SetUpOnMainThread();
    if (privacy::IsLowPowerModeOn()) {
      GTEST_SKIP() << "Low Power Mode turns prefetching off.";
    }
    host_resolver()->AddRule("*", "127.0.0.1");
    embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
        &TangentPagePrefetchTest::Answer, base::Unretained(this)));
    ASSERT_TRUE(embedded_test_server()->Start());
  }

  std::unique_ptr<net::test_server::HttpResponse> Answer(
      const net::test_server::HttpRequest& request) {
    const auto header = [&](const char* name) {
      const auto it = request.headers.find(name);
      return it == request.headers.end() ? std::string() : it->second;
    };
    const std::string host = header("Host");
    {
      base::AutoLock hold(lock_);
      requests_.push_back({host.substr(0, host.find(':')),
                           request.relative_url, header("Sec-Purpose"),
                           header("Sec-GPC")});
    }
    auto response = std::make_unique<net::test_server::BasicHttpResponse>();
    response->set_content_type("text/html");
    if (request.relative_url == "/away") {
      response->set_code(net::HTTP_FOUND);
      response->AddCustomHeader("Location", Url(kOther, "/landed").spec());
    } else if (request.relative_url == "/third.js") {
      response->set_content_type("text/javascript");
    } else {
      response->set_content("<!doctype html><title>" + request.relative_url +
                            "</title><script src='" +
                            Url(kOther, "/third.js").spec() + "'></script>");
    }
    return response;
  }

  GURL Url(const char* host, std::string_view path) {
    return embedded_test_server()->GetURL(host, std::string(path));
  }

  std::vector<Request> RequestsFor(std::string_view path) {
    base::AutoLock hold(lock_);
    std::vector<Request> found;
    for (const Request& request : requests_) {
      if (request.path == path) {
        found.push_back(request);
      }
    }
    return found;
  }

  void Forget() {
    base::AutoLock hold(lock_);
    requests_.clear();
  }

  content::WebContents* contents() {
    return browser()->tab_strip_model()->GetActiveWebContents();
  }

  // The page asks for `url` in the way of a speculation rule.
  static void Ask(content::WebContents* page,
                  std::string_view action,
                  const GURL& url) {
    ASSERT_TRUE(content::ExecJs(page, content::JsReplace(R"js(
      const rules = document.createElement('script');
      rules.type = 'speculationrules';
      rules.textContent = JSON.stringify(
          {[$1]: [{urls: [$2], eagerness: 'immediate'}]});
      document.head.append(rules);
      0;
    )js",
                                                         action, url)));
  }

  static void Click(content::WebContents* page, const GURL& url) {
    content::TestNavigationObserver done(page);
    ASSERT_TRUE(content::ExecJs(page, content::JsReplace(R"js(
      const link = document.createElement('a');
      link.href = $1;
      document.body.append(link);
      link.click();
    )js",
                                                         url)));
    done.Wait();
    EXPECT_EQ(url, page->GetLastCommittedURL());
  }

  void WaitForRequest(std::string_view path) {
    ASSERT_TRUE(base::test::RunUntil(
        [&]() { return !RequestsFor(path).empty(); }))
        << path;
  }

 private:
  base::Lock lock_;
  std::vector<Request> requests_;
};

IN_PROC_BROWSER_TEST_F(TangentPagePrefetchTest, OnlyThePagesOwnSite) {
  ASSERT_TRUE(content::NavigateToURL(contents(), Url(kSite, "/start")));
  Ask(contents(), "prefetch", Url(kOther, "/elsewhere"));
  Ask(contents(), "prefetch", Url(kSite, "/tracked?fbclid=1"));
  Ask(contents(), "prefetch", Url(kSite, "/away"));
  WaitForRequest("/away");
  Ask(contents(), "prefetch", Url(kSite, "/next"));
  WaitForRequest("/next");

  EXPECT_TRUE(RequestsFor("/elsewhere").empty());
  EXPECT_TRUE(RequestsFor("/tracked?fbclid=1").empty());
  EXPECT_TRUE(RequestsFor("/landed").empty());

  const Request early = RequestsFor("/next").front();
  EXPECT_TRUE(early.purpose.starts_with("prefetch")) << early.purpose;
  EXPECT_EQ("1", early.gpc);

  // The click uses it.
  Click(contents(), Url(kSite, "/next"));
  EXPECT_EQ(1u, RequestsFor("/next").size());
}

// A prerendered page would run, and load what it embeds from other sites.
IN_PROC_BROWSER_TEST_F(TangentPagePrefetchTest,
                       APrerenderRuleOnlyFetchesTheDocument) {
  ASSERT_TRUE(content::NavigateToURL(contents(), Url(kSite, "/start")));
  WaitForRequest("/third.js");
  Forget();
  Ask(contents(), "prerender", Url(kSite, "/next"));
  WaitForRequest("/next");
  Ask(contents(), "prefetch", Url(kSite, "/later"));
  WaitForRequest("/later");
  EXPECT_TRUE(RequestsFor("/third.js").empty());

  Click(contents(), Url(kSite, "/next"));
  WaitForRequest("/third.js");
  EXPECT_EQ(1u, RequestsFor("/next").size());
}

IN_PROC_BROWSER_TEST_F(TangentPagePrefetchTest, NotInIncognito) {
  Browser* incognito =
      BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
  content::WebContents* page =
      incognito->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(page);
  ASSERT_TRUE(content::NavigateToURL(page, Url(kSite, "/start")));
  Ask(page, "prefetch", Url(kSite, "/next"));
  Click(page, Url(kSite, "/next"));
  ASSERT_EQ(1u, RequestsFor("/next").size());
  EXPECT_EQ("", RequestsFor("/next").front().purpose);
}

class TangentPagePrefetchBlockerTest : public TangentPagePrefetchTest {
 protected:
  void SetUp() override {
    extensions::ComponentLoader::EnableBackgroundExtensionsForTesting();
    TangentPagePrefetchTest::SetUp();
  }

  UBlockBridge* ReadyBridge() {
    UBlockBridge* bridge = UBlockBridge::GetForProfile(browser()->GetProfile());
    bridge->Refresh();
    EXPECT_TRUE(base::test::RunUntil([&]() {
      return bridge->snapshot().ready &&
             !bridge->snapshot().filter_lists.empty();
    }));
    return bridge;
  }
};

// The switch in Settings is the one that decides.
IN_PROC_BROWSER_TEST_F(TangentPagePrefetchBlockerTest, TheSwitchTurnsItOff) {
  UBlockBridge* bridge = ReadyBridge();
  EXPECT_FALSE(bridge->snapshot().prefetching_disabled);
  ASSERT_TRUE(bridge->HandleSettingAction(
      "adblock_user_setting", R"({"name":"prefetchingDisabled","value":true})"));
  ASSERT_TRUE(base::test::RunUntil(
      [&]() { return bridge->snapshot().prefetching_disabled; }));

  ASSERT_TRUE(content::NavigateToURL(contents(), Url(kSite, "/start")));
  Ask(contents(), "prefetch", Url(kSite, "/next"));
  Click(contents(), Url(kSite, "/next"));
  ASSERT_EQ(1u, RequestsFor("/next").size());
  EXPECT_EQ("", RequestsFor("/next").front().purpose);

  ASSERT_TRUE(bridge->HandleSettingAction(
      "adblock_user_setting",
      R"({"name":"prefetchingDisabled","value":false})"));
  ASSERT_TRUE(base::test::RunUntil(
      [&]() { return !bridge->snapshot().prefetching_disabled; }));
  Ask(contents(), "prefetch", Url(kSite, "/again"));
  WaitForRequest("/again");
}

// uBlock Origin replaces a tab whose document it refuses with its warning. The
// open page didn't go anywhere.
IN_PROC_BROWSER_TEST_F(TangentPagePrefetchBlockerTest,
                       ARefusedPrefetchLeavesThePageAlone) {
  ReadyBridge();
  const base::Value done = extensions::BackgroundScriptExecutor::ExecuteScript(
      browser()->GetProfile(), kTangentUBlockOriginExtensionId,
      R"js((async () => {
        const µb = (await import('/js/background.js')).default;
        await µb.saveUserFilters('||site.localhost^*/refused^$document');
        if (µb.selectedFilterLists.includes('user-filters') === false) {
          µb.selectedFilterLists.push('user-filters');
        }
        await µb.loadFilterLists();
        chrome.test.sendScriptResult(true);
      })())js",
      extensions::BackgroundScriptExecutor::ResultCapture::kSendScriptResult);
  ASSERT_EQ(base::Value(true), done);

  const GURL start = Url(kSite, "/start");
  ASSERT_TRUE(content::NavigateToURL(contents(), start));
  Ask(contents(), "prefetch", Url(kSite, "/x/refused"));
  Ask(contents(), "prefetch", Url(kSite, "/next"));
  WaitForRequest("/next");
  // A round trip through uBlock Origin, after its answers above.
  extensions::BackgroundScriptExecutor::ExecuteScript(
      browser()->GetProfile(), kTangentUBlockOriginExtensionId,
      "chrome.tabs.query({}, () => chrome.test.sendScriptResult(true))",
      extensions::BackgroundScriptExecutor::ResultCapture::kSendScriptResult);
  EXPECT_TRUE(RequestsFor("/x/refused").empty());
  EXPECT_EQ(start, contents()->GetVisibleURL());
  EXPECT_EQ(start, contents()->GetLastCommittedURL());
}

}  // namespace
}  // namespace tangent
