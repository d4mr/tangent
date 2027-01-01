// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#import <Foundation/Foundation.h>

#include <string>

#include "base/test/run_until.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/sync/prefs/chrome_syncable_prefs_database.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/common/pref_names.h"
#include "chrome/test/base/ui_test_utils.h"
#include "components/content_settings/core/browser/cookie_settings.h"
#include "components/content_settings/core/common/pref_names.h"
#include "components/embedder_support/pref_names.h"
#include "components/pref_registry/pref_registry_syncable.h"
#include "components/prefs/pref_registry.h"
#include "components/prefs/pref_service.h"
#include "components/privacy_sandbox/privacy_sandbox_prefs.h"
#include "components/universal_optout/prefs.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "net/dns/mock_host_resolver.h"
#include "net/test/embedded_test_server/embedded_test_server.h"
#include "net/test/embedded_test_server/http_request.h"
#include "net/test/embedded_test_server/http_response.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "tangent/browser/webkit/tangent_webkit_content_blocker.h"
#include "tangent/browser/webkit/tangent_webkit_loader.h"
#include "tangent/common/tangent_privacy_prefs.h"
#include "third_party/blink/public/common/peerconnection/webrtc_ip_handling_policy.h"

// Keeps what a WebKit page would block by.
@interface TangentRuleListRecorder : NSObject
@property(nonatomic, readonly) NSMutableArray* lists;
- (void)addContentRuleList:(id)list;
- (void)removeAllContentRuleLists;
@end

@implementation TangentRuleListRecorder
@synthesize lists = _lists;
- (instancetype)init {
  if ((self = [super init])) {
    _lists = [NSMutableArray array];
  }
  return self;
}
- (void)addContentRuleList:(id)list {
  [_lists addObject:list];
}
- (void)removeAllContentRuleLists {
  [_lists removeAllObjects];
}
@end

namespace tangent {
namespace {

class TangentPrivacyBrowserTest : public TangentBrowserTestBase {
 protected:
  void SetUpOnMainThread() override {
    TangentBrowserTestBase::SetUpOnMainThread();
    host_resolver()->AddRule("*", "127.0.0.1");
    embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
        [](const net::test_server::HttpRequest& request)
            -> std::unique_ptr<net::test_server::HttpResponse> {
          if (request.GetURL().path() != "/page") {
            return nullptr;
          }
          auto response =
              std::make_unique<net::test_server::BasicHttpResponse>();
          response->set_code(net::HTTP_OK);
          response->set_content_type("text/html; charset=utf-8");
          response->set_content("<!doctype html><html><body>ok</body></html>");
          return response;
        }));
    ASSERT_TRUE(embedded_test_server()->Start());
  }
};

// Chromium ends the browser when a preference changes that is registered as
// syncable and isn't in its list.
IN_PROC_BROWSER_TEST_F(TangentPrivacyBrowserTest,
                       EverySyncablePreferenceIsInChromiumsList) {
  PrefRegistry* registry =
      browser()->GetProfile()->GetPrefs()->DeprecatedGetPrefRegistry();
  const ChromeSyncablePrefsDatabase database;
  size_t syncable = 0;
  for (const auto& [path, value] : *registry) {
    if (registry->GetRegistrationFlags(path) &
        (user_prefs::PrefRegistrySyncable::SYNCABLE_PREF |
         user_prefs::PrefRegistrySyncable::SYNCABLE_PRIORITY_PREF)) {
      ++syncable;
      EXPECT_TRUE(database.IsPreferenceSyncable(path)) << path;
    }
  }
  EXPECT_GT(syncable, 50u);
}

IN_PROC_BROWSER_TEST_F(TangentPrivacyBrowserTest,
                       SensiblePrivacyDefaultsAndToggleableProtections) {
  Profile* profile = browser()->GetProfile();
  PrefService* prefs = profile->GetPrefs();
  ASSERT_TRUE(prefs);

  // 1. Verify all sensible privacy defaults are enabled out of the box.
  EXPECT_TRUE(prefs->GetBoolean(prefs::kHttpsFirstBalancedMode));
  EXPECT_FALSE(prefs->GetBoolean(prefs::kHttpsOnlyModeEnabled));
  EXPECT_EQ(prefs->GetInteger(prefs::kCookieControlsMode),
            static_cast<int>(
                content_settings::CookieControlsMode::kBlockThirdParty));
  EXPECT_TRUE(
      prefs->GetBoolean(universal_optout::prefs::kUniversalOptOutEnabled));
  EXPECT_EQ(prefs->GetString(prefs::kWebRTCIPHandlingPolicy),
            blink::kWebRTCIPHandlingDefaultPublicInterfaceOnly);
  EXPECT_FALSE(
      prefs->GetBoolean(embedder_support::kAlternateErrorPagesEnabled));
  EXPECT_FALSE(prefs->GetBoolean(prefs::kPrivacySandboxM1TopicsEnabled));
  EXPECT_FALSE(prefs->GetBoolean(prefs::kPrivacySandboxM1FledgeEnabled));
  EXPECT_FALSE(prefs->GetBoolean(prefs::kPrivacySandboxM1AdMeasurementEnabled));
  EXPECT_TRUE(prefs->GetBoolean(privacy::kFingerprintingProtectionPref));
  EXPECT_TRUE(prefs->GetBoolean(privacy::kStripTrackingParamsPref));
  EXPECT_TRUE(prefs->GetBoolean(privacy::kWebKitContentBlockingPref));

  // Balanced HTTPS-First automatically exempts loopback and non-unique .test
  // hosts, so local embedded_test_server navigations work without turning it off.

  content::WebContents* wc =
      browser()->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(wc);

  // 2. Global Privacy Control: Sec-GPC: 1 header + navigator.globalPrivacyControl.
  const GURL gpc_url = embedded_test_server()->GetURL("/echoheader?Sec-GPC");
  ASSERT_TRUE(ui_test_utils::NavigateToURL(browser(), gpc_url));
  EXPECT_EQ(content::EvalJs(wc, "document.body.innerText.trim()"), "1");
  EXPECT_EQ(content::EvalJs(wc, "navigator.globalPrivacyControl"), true);

  // Toggling GPC off immediately disables both header and JS API.
  prefs->SetBoolean(universal_optout::prefs::kUniversalOptOutEnabled, false);
  ASSERT_TRUE(ui_test_utils::NavigateToURL(browser(), gpc_url));
  EXPECT_EQ(content::EvalJs(wc, "document.body.innerText.trim()"), "None");
  EXPECT_EQ(content::EvalJs(wc, "navigator.globalPrivacyControl"), false);
  prefs->SetBoolean(universal_optout::prefs::kUniversalOptOutEnabled, true);

  // 3. Tracking query parameter stripping on navigation + opt-out toggle.
  const GURL dirty_url = embedded_test_server()->GetURL(
      "/page?keep=yes&utm_source=ads&fbclid=xyz123");
  ASSERT_TRUE(ui_test_utils::NavigateToURL(browser(), dirty_url));
  ASSERT_TRUE(base::test::RunUntil([&]() {
    return wc->GetLastCommittedURL().query() == "keep=yes";
  }));

  prefs->SetBoolean(privacy::kStripTrackingParamsPref, false);
  ASSERT_TRUE(ui_test_utils::NavigateToURL(browser(), dirty_url));
  EXPECT_EQ(wc->GetLastCommittedURL().query(),
            "keep=yes&utm_source=ads&fbclid=xyz123");
  prefs->SetBoolean(privacy::kStripTrackingParamsPref, true);

  // 4. Per-origin deterministic Blink fingerprinting protection + live toggle.
  const GURL alpha_url =
      embedded_test_server()->GetURL("alpha.test", "/page");
  const GURL beta_url =
      embedded_test_server()->GetURL("beta.test", "/page");
  constexpr char kCanvasHashJs[] = R"js(
    (() => {
      const c = document.createElement('canvas');
      c.width = 64; c.height = 32;
      const ctx = c.getContext('2d');
      ctx.fillStyle = '#336699';
      ctx.fillRect(0, 0, 64, 32);
      ctx.fillStyle = '#ffffff';
      ctx.font = '14px sans-serif';
      ctx.fillText('TangentFP', 4, 20);
      return c.toDataURL();
    })()
  )js";

  ASSERT_TRUE(ui_test_utils::NavigateToURL(browser(), alpha_url));
  const std::string alpha_1 = content::EvalJs(wc, kCanvasHashJs).ExtractString();
  const std::string alpha_2 = content::EvalJs(wc, kCanvasHashJs).ExtractString();
  EXPECT_EQ(alpha_1, alpha_2);
  const int cores_shielded =
      content::EvalJs(wc, "navigator.hardwareConcurrency").ExtractInt();
  EXPECT_TRUE(cores_shielded == 4 || cores_shielded == 8);

  ASSERT_TRUE(ui_test_utils::NavigateToURL(browser(), beta_url));
  const std::string beta_1 = content::EvalJs(wc, kCanvasHashJs).ExtractString();
  EXPECT_NE(alpha_1, beta_1);

  // Turning fingerprinting protection off makes alpha and beta identical.
  prefs->SetBoolean(privacy::kFingerprintingProtectionPref, false);
  ASSERT_TRUE(ui_test_utils::NavigateToURL(browser(), alpha_url));
  const std::string alpha_unshielded =
      content::EvalJs(wc, kCanvasHashJs).ExtractString();
  ASSERT_TRUE(ui_test_utils::NavigateToURL(browser(), beta_url));
  const std::string beta_unshielded =
      content::EvalJs(wc, kCanvasHashJs).ExtractString();
  EXPECT_EQ(alpha_unshielded, beta_unshielded);
  EXPECT_NE(alpha_1, alpha_unshielded);
}

// WebKit refuses a whole list for one pattern it can't read, so only WebKit
// can say whether the list is good.
IN_PROC_BROWSER_TEST_F(TangentPrivacyBrowserTest, WebKitTakesTheTrackerRules) {
  ASSERT_TRUE(webkit::EnsureWebKitLoaded());
  TangentRuleListRecorder* page = [[TangentRuleListRecorder alloc] init];
  webkit::ApplyWebKitContentBlocker(page, true);
  ASSERT_TRUE(base::test::RunUntil([&] { return page.lists.count == 1; }));
  EXPECT_TRUE([page.lists.firstObject
      isKindOfClass:NSClassFromString(@"WKContentRuleList")]);
  // The next page has them at once, and the switch in Settings takes them off.
  TangentRuleListRecorder* next = [[TangentRuleListRecorder alloc] init];
  webkit::ApplyWebKitContentBlocker(next, true);
  EXPECT_EQ(next.lists.count, 1u);
  webkit::ApplyWebKitContentBlocker(next, false);
  EXPECT_EQ(next.lists.count, 0u);
}

}  // namespace
}  // namespace tangent
