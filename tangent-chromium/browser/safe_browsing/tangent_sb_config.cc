// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/safe_browsing/tangent_sb_config.h"

#include <string>
#include <string_view>
#include <utility>

#include "base/command_line.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/strings/strcat.h"
#include "base/strings/string_util.h"
#include "google_apis/google_api_keys.h"
#include "url/gurl.h"
#include "url/url_constants.h"

namespace tangent::safe_browsing {

namespace {

std::string ValidateProxyPrefix(std::string_view raw) {
  const std::string trimmed(base::TrimWhitespaceASCII(raw, base::TRIM_ALL));
  if (trimmed.empty()) {
    return std::string();
  }
  const GURL url(trimmed);
  if (!url.is_valid() || !url.SchemeIs(url::kHttpsScheme) || url.has_query() ||
      url.has_ref() || url.has_username() || url.has_password()) {
    return std::string();
  }
  return std::string(base::TrimString(url.spec(), "/", base::TRIM_TRAILING));
}

struct ProcessConfig {
  explicit ProcessConfig(SbConfig parsed) : config(std::move(parsed)) {
    if (IsConfigured(config)) {
      v4_prefix = base::StrCat({config.proxy_url_prefix, "/v4"});
      v5_prefix = V5UrlPrefix(config);
    }
  }

  const SbConfig config;
  std::string v4_prefix;
  std::string v5_prefix;
};

const ProcessConfig& GetProcessConfig() {
  static const base::NoDestructor<ProcessConfig> process_config(
      ParseSbConfig(*base::CommandLine::ForCurrentProcess()));
  return *process_config;
}

}  // namespace

SbConfig ParseSbConfig(const base::CommandLine& command_line) {
  SbConfig config;
  config.send_google_api_key = command_line.HasSwitch(kSendGoogleApiKeySwitch);
  if (!command_line.HasSwitch(kProxyUrlSwitch)) {
    config.proxy_url_prefix = kServerUrl;
    return config;
  }
  config.proxy_url_prefix =
      ValidateProxyPrefix(command_line.GetSwitchValueASCII(kProxyUrlSwitch));
  if (config.proxy_url_prefix.empty() &&
      !command_line.GetSwitchValueASCII(kProxyUrlSwitch).empty()) {
    LOG(ERROR) << "Ignoring --" << kProxyUrlSwitch
               << ": it must be a plain https URL. Safe Browsing stays off.";
  }
  return config;
}

bool IsConfigured(const SbConfig& config) {
  return !config.proxy_url_prefix.empty();
}

std::string ApiKeyForRequest(const SbConfig& config,
                             const std::string& google_api_key,
                             bool has_google_api_key) {
  return IsConfigured(config) && config.send_google_api_key &&
                 has_google_api_key
             ? google_api_key
             : std::string();
}

bool IsConfigured() {
  return IsConfigured(GetProcessConfig().config);
}

std::string ApiKeyForRequest() {
  return ApiKeyForRequest(GetProcessConfig().config, google_apis::GetAPIKey(),
                          google_apis::HasAPIKeyConfigured());
}

const char* ProxyV4UrlPrefix() {
  return IsConfigured() ? GetProcessConfig().v4_prefix.c_str() : nullptr;
}

std::string V5UrlPrefix(const SbConfig& config) {
  return IsConfigured(config) ? base::StrCat({config.proxy_url_prefix, "/v5"})
                              : std::string();
}

const char* ProxyV5UrlPrefix() {
  return IsConfigured() ? GetProcessConfig().v5_prefix.c_str() : nullptr;
}

}  // namespace tangent::safe_browsing
