// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SAFE_BROWSING_TANGENT_SB_CONFIG_H_
#define TANGENT_BROWSER_SAFE_BROWSING_TANGENT_SB_CONFIG_H_

#include <string>

namespace base {
class CommandLine;
}

namespace tangent::safe_browsing {

// Tangent's Safe Browsing server (release/safe-worker). It passes the browser's
// requests on to Google with its own key, so Google never sees who asks.
//
// Empty means this build has no server, and without one there is no Safe
// Browsing: no setting, no list, no request, whatever a profile says.
inline constexpr char kServerUrl[] = "";

// Tangent checks sites against the public lists and reports nothing back. The
// services that would describe a page, a download, a password or a certificate
// to Google all ask this first.
inline constexpr bool kReportsToGoogle = false;

// Another server's base URL, for testing. Must be https; anything else, also
// nothing at all, turns Safe Browsing off. Requests go to <value>/v5/...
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

// Without the switch, `kServerUrl`. A malformed or non-https switch is logged
// and treated as no server.
SbConfig ParseSbConfig(const base::CommandLine& command_line);

// Safe Browsing works only through a server: a Google key alone never turns
// it on.
bool IsConfigured(const SbConfig& config);

// The key a request may carry; empty means send no key parameter. Never
// Chromium's "dummytoken" placeholder.
std::string ApiKeyForRequest(const SbConfig& config,
                             const std::string& google_api_key,
                             bool has_google_api_key);

// The same, for this process's command line.
bool IsConfigured();
std::string ApiKeyForRequest();
// The proxy's versioned URL prefixes; null when there is no proxy.
const char* ProxyV4UrlPrefix();
const char* ProxyV5UrlPrefix();
std::string V5UrlPrefix(const SbConfig& config);

}  // namespace tangent::safe_browsing

#endif  // TANGENT_BROWSER_SAFE_BROWSING_TANGENT_SB_CONFIG_H_
