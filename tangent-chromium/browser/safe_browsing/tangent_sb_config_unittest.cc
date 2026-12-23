// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/safe_browsing/tangent_sb_config.h"

#include <string>

#include "base/command_line.h"
#include "components/safe_browsing/core/browser/db/sb_protocol_config.h"
#include "components/safe_browsing/core/browser/db/sb_protocol_manager_util.h"
#include "components/safe_browsing/core/browser/db/v5_search_hashes_util.h"
#include "net/http/http_request_headers.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "url/gurl.h"

namespace tangent::safe_browsing {
namespace {

constexpr char kPlaceholderKey[] = "dummytoken";

base::CommandLine CommandLineWithProxy(const std::string& value) {
  base::CommandLine command_line(base::CommandLine::NO_PROGRAM);
  command_line.AppendSwitchASCII(kProxyUrlSwitch, value);
  return command_line;
}

// This build has no server. The change that builds an address in changes this
// test too.
TEST(TangentSbConfigTest, NoServerIsBuiltInYet) {
  EXPECT_FALSE(IsConfigured(
      ParseSbConfig(base::CommandLine(base::CommandLine::NO_PROGRAM))));
  EXPECT_FALSE(IsConfigured());
  EXPECT_EQ(ProxyV5UrlPrefix(), nullptr);
}

TEST(TangentSbConfigTest, ProxyPrefixIsNormalized) {
  const SbConfig config =
      ParseSbConfig(CommandLineWithProxy("https://sb.example.test/base/"));
  EXPECT_EQ(config.proxy_url_prefix, "https://sb.example.test/base");
  EXPECT_EQ(V5UrlPrefix(config), "https://sb.example.test/base/v5");
  EXPECT_TRUE(IsConfigured(config));
}

TEST(TangentSbConfigTest, UnsafeProxyUrlsAreRefused) {
  for (const char* url :
       {"", "http://sb.example.test", "not a url", "https://sb.example.test/?a=1",
        "https://sb.example.test/#ref", "https://user:pw@sb.example.test/"}) {
    SCOPED_TRACE(url);
    EXPECT_FALSE(IsConfigured(ParseSbConfig(CommandLineWithProxy(url))));
  }
}

TEST(TangentSbConfigTest, AGoogleKeyAloneNeverEnablesSafeBrowsing) {
  base::CommandLine command_line = CommandLineWithProxy("");
  command_line.AppendSwitch(kSendGoogleApiKeySwitch);
  const SbConfig config = ParseSbConfig(command_line);
  EXPECT_FALSE(IsConfigured(config));
  EXPECT_EQ(ApiKeyForRequest(config, "real-key", true), "");
}

TEST(TangentSbConfigTest, ProxyRoutesWithoutTheClientKeyByDefault) {
  const SbConfig config =
      ParseSbConfig(CommandLineWithProxy("https://sb.example.test"));
  EXPECT_EQ(ApiKeyForRequest(config, "real-key", true), "");
}

TEST(TangentSbConfigTest, KeyTravelsOnlyWhenAskedAndReal) {
  base::CommandLine command_line =
      CommandLineWithProxy("https://sb.example.test");
  command_line.AppendSwitch(kSendGoogleApiKeySwitch);
  const SbConfig config = ParseSbConfig(command_line);
  EXPECT_EQ(ApiKeyForRequest(config, "real-key", true), "real-key");
  EXPECT_EQ(ApiKeyForRequest(config, kPlaceholderKey, false), "");
}

// This process has no switch, as a stock Tangent has none. The update builder
// is covered by its own suite, whose expectations go through ApiKeyForRequest.
TEST(TangentSbConfigTest, ProtocolConfigCarriesNoPlaceholderKey) {
  EXPECT_EQ(ApiKeyForRequest(), "");
  const ::safe_browsing::SBProtocolConfig config =
      ::safe_browsing::GetSBProtocolConfig("chromium", false);
  EXPECT_TRUE(config.key_param.empty());
  GURL request_url;
  net::HttpRequestHeaders headers;
  ::safe_browsing::SBProtocolManagerUtil::GetRequestUrlAndHeaders(
      "request", "method", config, &request_url, &headers);
  EXPECT_EQ(request_url.spec().find(kPlaceholderKey), std::string::npos);
  EXPECT_EQ(request_url.spec().find("key="), std::string::npos);
}

TEST(TangentSbConfigTest, SearchesCarryNoKey) {
  ::safe_browsing::V5::SearchHashesRequest request;
  request.add_hash_prefixes("aaaa");
  const std::string url =
      ::safe_browsing::v5_search_hashes_util::GetResourceUrl(&request);
  EXPECT_EQ(url.find(kPlaceholderKey), std::string::npos);
  EXPECT_EQ(url.find("key="), std::string::npos);
}

}  // namespace
}  // namespace tangent::safe_browsing
