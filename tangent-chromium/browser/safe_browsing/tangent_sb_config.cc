// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/safe_browsing/tangent_sb_config.h"

#include <atomic>
#include <deque>
#include <string_view>
#include <utility>

#include "base/command_line.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/strings/strcat.h"
#include "base/strings/string_util.h"
#include "base/synchronization/lock.h"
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
  explicit ProcessConfig(SbConfig parsed) : cli_config(std::move(parsed)) {
    if (IsConfigured(cli_config)) {
      cli_v4_prefix = base::StrCat({cli_config.proxy_url_prefix, "/v4"});
      cli_v5_prefix = base::StrCat({cli_config.proxy_url_prefix, "/v5"});
    }
  }

  const SbConfig cli_config;
  std::string cli_v4_prefix;
  std::string cli_v5_prefix;

  // Lifetime-stable storage for user-configured pref proxy URLs so returned
  // `const char*` pointers never dangle across live Settings edits.
  base::Lock pref_lock;
  std::deque<std::string> interned_strings;
  std::atomic<const char*> pref_v4_prefix{nullptr};
  std::atomic<const char*> pref_v5_prefix{nullptr};
};

ProcessConfig& GetProcessConfig() {
  static base::NoDestructor<ProcessConfig> process_config(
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
  config.proxy_url_prefix =
      ValidateProxyPrefix(command_line.GetSwitchValueASCII(kProxyUrlSwitch));
  if (config.proxy_url_prefix.empty()) {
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

void SetPrefProxyUrl(std::string_view raw_url) {
  ProcessConfig& process = GetProcessConfig();
  if (IsConfigured(process.cli_config)) {
    return;
  }
  const std::string clean = ValidateProxyPrefix(raw_url);
  base::AutoLock lock(process.pref_lock);
  if (clean.empty()) {
    process.pref_v4_prefix.store(nullptr, std::memory_order_release);
    process.pref_v5_prefix.store(nullptr, std::memory_order_release);
    return;
  }
  process.interned_strings.push_back(base::StrCat({clean, "/v4"}));
  const char* v4 = process.interned_strings.back().c_str();
  process.interned_strings.push_back(base::StrCat({clean, "/v5"}));
  const char* v5 = process.interned_strings.back().c_str();
  process.pref_v4_prefix.store(v4, std::memory_order_release);
  process.pref_v5_prefix.store(v5, std::memory_order_release);
}

bool IsConfigured() {
  return ProxyV4UrlPrefix() != nullptr;
}

std::string ApiKeyForRequest() {
  return ApiKeyForRequest(GetProcessConfig().cli_config,
                          google_apis::GetAPIKey(),
                          google_apis::HasAPIKeyConfigured());
}

const char* ProxyV4UrlPrefix() {
  const ProcessConfig& process = GetProcessConfig();
  if (IsConfigured(process.cli_config)) {
    return process.cli_v4_prefix.c_str();
  }
  return process.pref_v4_prefix.load(std::memory_order_acquire);
}

const char* ProxyV5UrlPrefix() {
  const ProcessConfig& process = GetProcessConfig();
  if (IsConfigured(process.cli_config)) {
    return process.cli_v5_prefix.c_str();
  }
  return process.pref_v5_prefix.load(std::memory_order_acquire);
}

}  // namespace tangent::safe_browsing
