// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/safe_browsing/tangent_sb_config.h"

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

struct ProcessConfig {
  explicit ProcessConfig(SbConfig parsed) : config(std::move(parsed)) {
    if (IsConfigured(config)) {
      v4_prefix = base::StrCat({config.proxy_url_prefix, "/v4"});
      v5_prefix = base::StrCat({config.proxy_url_prefix, "/v5"});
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
    return config;
  }
  const GURL url(command_line.GetSwitchValueASCII(kProxyUrlSwitch));
  if (!url.is_valid() || !url.SchemeIs(url::kHttpsScheme) || url.has_query() ||
      url.has_ref() || url.has_username() || url.has_password()) {
    LOG(ERROR) << "Ignoring --" << kProxyUrlSwitch
               << ": it must be a plain https URL. Safe Browsing stays off.";
    return config;
  }
  config.proxy_url_prefix = std::string(
      base::TrimString(url.spec(), "/", base::TRIM_TRAILING));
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
  const ProcessConfig& process = GetProcessConfig();
  return IsConfigured(process.config) ? process.v4_prefix.c_str() : nullptr;
}

const char* ProxyV5UrlPrefix() {
  const ProcessConfig& process = GetProcessConfig();
  return IsConfigured(process.config) ? process.v5_prefix.c_str() : nullptr;
}

}  // namespace tangent::safe_browsing
