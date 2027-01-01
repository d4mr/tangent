// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/webkit/tangent_webkit_content_blocker.h"

#import <Foundation/Foundation.h>

#include <string>
#include <string_view>

#include "base/json/json_writer.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/strings/strcat.h"
#include "base/strings/string_util.h"
#include "base/strings/sys_string_conversions.h"
#include "base/values.h"

@protocol TangentWKContentRuleListStore <NSObject>
+ (id<TangentWKContentRuleListStore>)defaultStore;
- (void)compileContentRuleListForIdentifier:(NSString*)identifier
                     encodedContentRuleList:(NSString*)encodedContentRuleList
                          completionHandler:
                              (void (^)(id ruleList, NSError* error))handler;
@end

@protocol TangentWKContentRuleController <NSObject>
- (void)addContentRuleList:(id)contentRuleList;
- (void)removeAllContentRuleLists;
@end

namespace tangent::webkit {

namespace {

NSString* const kRuleListIdentifier = @"place.tangent.webkit.trackers.v1";

// Third-party ad and analytics trackers, each with every site below it. Only
// `third-party` loads are blocked, so first-party site functionality and
// authentication flows are never broken.
constexpr std::string_view kTrackerSites[] = {
    "doubleclick.net",
    "googlesyndication.com",
    "googleadservices.com",
    "adservice.google.com",
    "google-analytics.com",
    "googletagmanager.com",
    "googletagservices.com",
    "connect.facebook.net",
    "pixel.facebook.com",
    "an.facebook.com",
    "ads.linkedin.com",
    "snap.licdn.com",
    "analytics.tiktok.com",
    "ads.tiktok.com",
    "business-api.tiktok.com",
    "ads-twitter.com",
    "analytics.twitter.com",
    "bat.bing.com",
    "clarity.ms",
    "c.bing.com",
    "amazon-adsystem.com",
    "criteo.com",
    "criteo.net",
    "outbrain.com",
    "taboola.com",
    "adnxs.com",
    "rubiconproject.com",
    "pubmatic.com",
    "openx.net",
    "casalemedia.com",
    "indexww.com",
    "3lift.com",
    "sharethrough.com",
    "smartadserver.com",
    "advertising.com",
    "adsrvr.org",
    "bidswitch.net",
    "lijit.com",
    "spotxchange.com",
    "teads.tv",
    "yieldmo.com",
    "scorecardresearch.com",
    "quantserve.com",
    "demdex.net",
    "omtrdc.net",
    "2o7.net",
    "everesttech.net",
    "krxd.net",
    "bluekai.com",
    "exelator.com",
    "rlcdn.com",
    "tapad.com",
    "liveramp.com",
    "crwdcntrl.net",
    "agkn.com",
    "mathtag.com",
    "mookie1.com",
    "turn.com",
    "hotjar.com",
    "hotjar.io",
    "fullstory.com",
    "mouseflow.com",
    "crazyegg.com",
    "luckyorange.com",
    "inspectlet.com",
    "mixpanel.com",
    "mxpnl.com",
    "amplitude.com",
    "segment.io",
    "segment.com",
    "heapanalytics.com",
    "kissmetrics.com",
    "chartbeat.com",
    "chartbeat.net",
    "parsely.com",
    "newrelic.com",
    "nr-data.net",
    "braze.com",
    "branch.io",
    "app.link",
    "appsflyer.com",
    "adjust.com",
};

// One rule a site. WebKit's patterns have no `|`, and a single pattern that it
// can't read makes it refuse the whole list.
std::string BuildTrackerRulesJson() {
  base::ListValue rules;
  for (std::string_view site : kTrackerSites) {
    std::string pattern;
    base::ReplaceChars(site, ".", "\\.", &pattern);
    rules.Append(
        base::DictValue()
            .Set("trigger",
                 base::DictValue()
                     .Set("url-filter", base::StrCat({"^https?://([^/]+\\.)?",
                                                      pattern, "/"}))
                     .Set("load-type", base::ListValue().Append("third-party")))
            .Set("action", base::DictValue().Set("type", "block")));
  }
  return base::WriteJson(rules).value();
}

struct BlockerCache {
  id __strong compiled_list = nil;
  bool compile_in_flight = false;
  // Controllers waiting for the first async compilation to finish (weakly
  // referenced via NSHashTable so torn-down WebViews are dropped safely).
  NSHashTable* __strong pending_controllers = nil;
};

BlockerCache& GetCache() {
  static base::NoDestructor<BlockerCache> cache;
  return *cache;
}

}  // namespace

void ApplyWebKitContentBlocker(id user_content_controller, bool enabled) {
  if (!user_content_controller) {
    return;
  }
  id<TangentWKContentRuleController> controller = user_content_controller;
  if (![controller respondsToSelector:@selector(addContentRuleList:)] ||
      ![controller respondsToSelector:@selector(removeAllContentRuleLists)]) {
    return;
  }

  BlockerCache& cache = GetCache();
  if (!enabled) {
    if (cache.pending_controllers) {
      [cache.pending_controllers removeObject:controller];
    }
    [controller removeAllContentRuleLists];
    return;
  }

  if (cache.compiled_list) {
    [controller removeAllContentRuleLists];
    [controller addContentRuleList:cache.compiled_list];
    return;
  }

  if (!cache.pending_controllers) {
    cache.pending_controllers = [NSHashTable weakObjectsHashTable];
  }
  [cache.pending_controllers addObject:controller];

  if (cache.compile_in_flight) {
    return;
  }

  Class store_class = NSClassFromString(@"WKContentRuleListStore");
  if (!store_class || ![store_class respondsToSelector:@selector(defaultStore)]) {
    return;
  }
  id<TangentWKContentRuleListStore> store =
      [(Class<TangentWKContentRuleListStore>)store_class defaultStore];
  if (!store || ![store respondsToSelector:@selector(
                    compileContentRuleListForIdentifier:
                    encodedContentRuleList:
                    completionHandler:)]) {
    return;
  }

  cache.compile_in_flight = true;
  NSString* json = base::SysUTF8ToNSString(BuildTrackerRulesJson());
  [store compileContentRuleListForIdentifier:kRuleListIdentifier
                      encodedContentRuleList:json
                           completionHandler:^(id rule_list, NSError* error) {
                             BlockerCache& c = GetCache();
                             c.compile_in_flight = false;
                             if (error || !rule_list) {
                               LOG(WARNING)
                                   << "Tangent WebKit content rule list failed: "
                                   << (error ? base::SysNSStringToUTF8(
                                                   error.localizedDescription)
                                             : "null rule list");
                               if (c.pending_controllers) {
                                 [c.pending_controllers removeAllObjects];
                               }
                               return;
                             }
                             c.compiled_list = rule_list;
                             if (c.pending_controllers) {
                               for (id pending in [c.pending_controllers
                                        allObjects]) {
                                 id<TangentWKContentRuleController> target =
                                     pending;
                                 [target removeAllContentRuleLists];
                                 [target addContentRuleList:rule_list];
                               }
                               [c.pending_controllers removeAllObjects];
                             }
                           }];
}

}  // namespace tangent::webkit
