// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SAFE_BROWSING_TANGENT_SB_CONFIG_H_
#define TANGENT_BROWSER_SAFE_BROWSING_TANGENT_SB_CONFIG_H_

#include <string>
#include <string_view>

namespace base {
class CommandLine;
}

namespace tangent::safe_browsing {

// The base URL of Tangent's Safe Browsing proxy. Must be https. Requests go to <value>/v4/... and <value>/v5/...
inline constexpr char kProxyUrlSwitch[] = "tangent-sb-proxy-url";
// Lets a real Google API key travel to the proxy. Off by default: the proxy
// holds its own credential.
inline constexpr char kSendGoogleApiKeySwitch[] =
    "tangent-sb-send-google-api-key";

struct SbConfig {
  // Validated, with no trailing slash. Empty when there is no proxy.
  std::string proxy_url_prefix;
  bool send_google_api_key = false;
};

// A malformed or non-https proxy URL is logged and treated as no proxy.
SbConfig ParseSbConfig(const base::CommandLine& command_line);

// Safe Browsing works only through the proxy: Google's own API terms are
// non-commercial, so a Google key alone never turns it on.
bool IsConfigured(const SbConfig& config);

// The key a request may carry; empty means send no key parameter. Never
// Chromium's "dummytoken" placeholder.
std::string ApiKeyForRequest(const SbConfig& config,
                             const std::string& google_api_key,
                             bool has_google_api_key);

// The same, for this process's command line (or user-configured Local State
// proxy URL when no command-line proxy switch was passed).
bool IsConfigured();
std::string ApiKeyForRequest();
// The proxy's versioned URL prefixes; null when there is no proxy.
const char* ProxyV4UrlPrefix();
const char* ProxyV5UrlPrefix();

// Sets an optional user-configured HTTPS Safe Browsing proxy URL from Local
// State. Ignored when --tangent-sb-proxy-url is set on the command line.
// Malformed or non-HTTPS URLs clear the pref-backed proxy.
void SetPrefProxyUrl(std::string_view raw_url);

}  // namespace tangent::safe_browsing

#endif  // TANGENT_BROWSER_SAFE_BROWSING_TANGENT_SB_CONFIG_H_
