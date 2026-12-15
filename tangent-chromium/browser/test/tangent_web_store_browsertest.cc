// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include <memory>
#include <optional>

#include "base/functional/bind.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/test/base/ui_test_utils.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "content/public/test/url_loader_interceptor.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "url/gurl.h"

namespace tangent {
namespace {

// A local response at the real origin exercises the production tab helper
// without contacting Google or installing an extension.
constexpr char kListing[] = R"HTML(
<!doctype html><html><body>
<div jscontroller="ri2s0b">
  <button id="install" aria-label="Add to Chrome" disabled>
    <span id="icon"></span><span jsname="V67aGc">Add to Chrome</span>
  </button>
</div>
<div class="gSrP5d" id="slot" style="margin:24px auto 48px">
  <div class="xX710b XtdnDc" id="promo">
    <div class="UWpb5">Switch to Chrome to install extensions and themes</div>
    <button jslog="276336; metadata:example">Install Chrome</button>
  </div>
</div>
<div class="xX710b XtdnDc" id="policy">
  <div class="UWpb5">Blocked by your administrator</div>
</div>
<div id="review">Add to Chrome</div>
<script>
  const original = document.querySelector('#install');
  let clicks = 0;
  original.addEventListener('click', () => ++clicks);
</script>
</body></html>
)HTML";

class TangentWebStoreTest : public TangentBrowserTestBase {
 protected:
  void SetUpOnMainThread() override {
    TangentBrowserTestBase::SetUpOnMainThread();
    interceptor_ = std::make_unique<content::URLLoaderInterceptor>(
        base::BindRepeating([](content::URLLoaderInterceptor::RequestParams* p) {
          const GURL& url = p->url_request.url;
          if (url.path() != "/detail/test" && url.host() != "ogs.google.com") {
            return false;
          }
          // Supplying the URL makes the interceptor populate parsed headers,
          // which Chromium requires for the Web Store's framing policy.
          content::URLLoaderInterceptor::WriteResponse(
              "HTTP/1.1 200 OK\nContent-Type: text/html; charset=utf-8\n\n",
              url.host() == "ogs.google.com" ? "Widget" : kListing,
              p->client.get(), std::nullopt, url);
          return true;
        }));
  }

  void TearDownOnMainThread() override {
    interceptor_.reset();
    TangentBrowserTestBase::TearDownOnMainThread();
  }

  content::WebContents* contents() {
    return browser()->tab_strip_model()->GetActiveWebContents();
  }

 private:
  std::unique_ptr<content::URLLoaderInterceptor> interceptor_;
};

IN_PROC_BROWSER_TEST_F(TangentWebStoreTest, PreservesInstallControlAndWarnings) {
  ASSERT_TRUE(ui_test_utils::NavigateToURL(
      browser(), GURL("https://chromewebstore.google.com/detail/test")));
  EXPECT_EQ("Add to Tangent",
            content::EvalJs(contents(), "original.innerText.trim()"));
  EXPECT_EQ("Add to Tangent", content::EvalJs(contents(), "original.ariaLabel"));
  EXPECT_EQ(true, content::EvalJs(contents(), R"JS(
    original.disabled && original === document.querySelector('#install') &&
    original.contains(document.querySelector('#icon')) &&
    !document.querySelector('#promo').checkVisibility() &&
    document.querySelector('#slot').getClientRects().length === 0 &&
    document.querySelector('#policy').checkVisibility() &&
    document.querySelector('#review').innerText === 'Add to Chrome'
  )JS"));

  // The Store hydrates its server-rendered button, and can later replace
  // the label again as it navigates between listings.
  ASSERT_TRUE(content::ExecJs(contents(), R"JS(
    original.disabled = false;
    original.click();
    original.lastElementChild.textContent = 'Remove from Chrome';
    const popup = document.createElement('iframe');
    popup.name = 'callout';
    popup.src = 'https://ogs.google.com/widget/callout?prid=1';
    const account = document.createElement('iframe');
    account.src = 'https://ogs.google.com/widget/account';
    document.body.append(popup, account);
  )JS"));
  EXPECT_EQ(1, content::EvalJs(contents(), "clicks"));
  EXPECT_EQ("Remove from Chrome",
            content::EvalJs(contents(), "original.innerText.trim()"));
  EXPECT_EQ(true, content::EvalJs(contents(), R"JS(
    !document.querySelector('iframe[name="callout"]').checkVisibility() &&
    document.querySelector('iframe[src$="/account"]').checkVisibility()
  )JS"));
  ASSERT_TRUE(content::ExecJs(contents(), R"JS(
    history.pushState({}, '', '/detail/another');
    original.lastElementChild.textContent = 'Add to Chrome';
    original.ariaLabel = 'Add to Chrome';
    const promotion = document.createElement('div');
    promotion.role = 'dialog';
    promotion.textContent = 'Switch to Chrome? Get Chrome';
    document.body.append(promotion);
  )JS"));
  EXPECT_EQ(true, content::EvalJs(contents(), R"JS(
    original.innerText.trim() === 'Add to Tangent' && !original.disabled &&
    original.ariaLabel === 'Add to Tangent' &&
    !document.querySelector('[role="dialog"]').checkVisibility()
  )JS"));
}

IN_PROC_BROWSER_TEST_F(TangentWebStoreTest, CollapsesOnlyTheSwitchBanner) {
  ASSERT_TRUE(ui_test_utils::NavigateToURL(
      browser(), GURL("https://chromewebstore.google.com/detail/test")));
  // Recreate the message after load, without the Store's tracking ID.
  ASSERT_TRUE(content::ExecJs(contents(), R"JS(
    const slotElement = document.querySelector('#slot');
    const banner = document.createElement('div');
    banner.className = 'xX710b XtdnDc';
    const message = document.createElement('div');
    message.className = 'UWpb5';
    message.textContent = 'Switch to Chrome to install extensions and themes';
    banner.append(message);
    slotElement.replaceChildren(banner);
  )JS"));
  EXPECT_EQ(0, content::EvalJs(
      contents(), "document.querySelector('#slot').getClientRects().length"));
  // The same position can be reused for a real compatibility warning.
  ASSERT_TRUE(content::ExecJs(contents(), R"JS(
    document.querySelector('#slot .UWpb5').textContent =
        'This item is not compatible with your current Chrome version';
  )JS"));
  EXPECT_EQ(true, content::EvalJs(
      contents(), "document.querySelector('#slot .xX710b').checkVisibility()"));
}

IN_PROC_BROWSER_TEST_F(TangentWebStoreTest, LeavesOtherOriginsUnchanged) {
  for (const char* url : {"https://chromewebstore.google.com.example.test/detail/test",
                          "https://chromewebstore.google.com:8443/detail/test"}) {
    ASSERT_TRUE(ui_test_utils::NavigateToURL(browser(), GURL(url)));
    EXPECT_EQ("Add to Chrome",
              content::EvalJs(contents(), "original.innerText.trim()"));
    EXPECT_EQ(true, content::EvalJs(contents(),
        "document.querySelector('#promo').checkVisibility()"));
  }
}

}  // namespace
}  // namespace tangent
