// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_settings_controller.h"

#import <AppKit/AppKit.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <memory>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/apple/foundation_util.h"
#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_util.h"
#include "base/strings/sys_string_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "base/values.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/download/download_prefs.h"
#include "chrome/browser/net/secure_dns_config.h"
#include "chrome/browser/net/stub_resolver_config_reader.h"
#include "chrome/browser/net/system_network_context_manager.h"
#include "chrome/browser/prefs/session_startup_pref.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/search_engines/template_url_prepopulate_data_resolver_factory.h"
#include "chrome/browser/search_engines/template_url_service_factory.h"
#include "chrome/browser/shell_integration.h"
#include "chrome/browser/ui/zoom/chrome_zoom_level_prefs.h"
#include "chrome/common/pref_names.h"
#include "components/autofill/core/common/autofill_prefs.h"
#include "components/content_settings/core/browser/cookie_settings.h"
#include "components/content_settings/core/common/pref_names.h"
#include "components/password_manager/core/common/password_manager_pref_names.h"
#include "components/performance_manager/public/user_tuning/prefs.h"
#include "components/prefs/pref_service.h"
#include "components/privacy_sandbox/privacy_sandbox_prefs.h"
#include "components/safe_browsing/core/common/safe_browsing_prefs.h"
#include "components/search_engines/template_url.h"
#include "components/search_engines/template_url_data.h"
#include "components/search_engines/template_url_prepopulate_data_resolver.h"
#include "components/search_engines/template_url_service.h"
#include "components/universal_optout/prefs.h"
#include "content/public/browser/host_zoom_map.h"
#include "tangent/browser/archive/tab_archiver.h"
#include "tangent/browser/crash/tangent_crash_reports.h"
#include "tangent/browser/privacy/tangent_privacy_prefs.h"
#include "tangent/browser/safe_browsing/tangent_sb_config.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_palette_autocomplete_controller.h"
#include "tangent/browser/webkit/tangent_content_engine_core.h"
#include "tangent/common/tangent_fingerprint_runtime.h"
#include "tangent/common/tangent_privacy_prefs.h"
#include "third_party/blink/public/common/page/page_zoom.h"
#include "third_party/blink/public/common/peerconnection/webrtc_ip_handling_policy.h"
#include "ui/views/widget/widget.h"
#include "url/gurl.h"

namespace tangent {

namespace {

// The pinned Chromium catalogue owns both search and suggestion templates,
// including regional variants. Keep only presentation order and identity here.
struct CuratedEngine {
  const char* slug;
  const char* name;
  const char* keyword;
  int prepopulate_id;
};

constexpr CuratedEngine kCuratedEngines[] = {
    {"google", "Google", "google.com", 1},
    {"duckduckgo", "DuckDuckGo", "duckduckgo.com", 92},
    {"kagi", "Kagi", "kagi.com", 115},
    {"perplexity", "Perplexity", "perplexity.ai", 117},
    {"brave", "Brave Search", "search.brave.com", 109},
    {"bing", "Bing", "bing.com", 3},
    {"ecosia", "Ecosia", "ecosia.org", 101},
    {"startpage", "Startpage", "startpage.com", 113},
    {"qwant", "Qwant", "qwant.com", 94},
    {"yahoo", "Yahoo", "yahoo.com", 2},
};

std::string EngineHost(const TemplateURL& engine, TemplateURLService& service) {
  const GURL url = engine.GenerateSearchURL(service.search_terms_data());
  std::string host(url.host());
  if (host.starts_with("www.")) {
    host.erase(0, 4);
  }
  return host;
}

const CuratedEngine* CuratedFor(const TemplateURL& engine,
                                TemplateURLService& service) {
  for (const auto& option : kCuratedEngines) {
    // Check identity before parsing URLs like {google:baseURL}search?... .
    if (engine.prepopulate_id() == option.prepopulate_id) {
      return &option;
    }
    // Older Tangent builds created plain templates for missing providers.
    // Leave distinct custom keywords on the same domain editable.
    if (engine.prepopulate_id() == 0 &&
        engine.keyword() == base::UTF8ToUTF16(option.keyword) &&
        EngineHost(engine, service) == option.keyword &&
        engine.short_name() == base::UTF8ToUTF16(option.name)) {
      return &option;
    }
  }
  return nullptr;
}

std::string CuratedIdFor(const char* slug) {
  return std::string("curated:") + slug;
}

std::string CustomIdFor(TemplateURLID id) {
  return "turl:" + base::NumberToString(id.value());
}

std::string EngineId(const TemplateURL& engine, TemplateURLService& service) {
  const auto* option = CuratedFor(engine, service);
  return option ? CuratedIdFor(option->slug) : CustomIdFor(engine.id());
}

bool SelectEngine(Profile* profile, const std::string& id) {
  auto* service = TemplateURLServiceFactory::GetForProfile(profile);
  if (!service || !service->loaded()) {
    return false;
  }
  const auto* current = service->GetDefaultSearchProvider();
  if (current && EngineId(*current, *service) == id &&
      (current->prepopulate_id() || !current->suggestions_url().empty() ||
       !id.starts_with("curated:"))) {
    return true;
  }
  auto select = [&](TemplateURL* engine) {
    if (!engine || !service->CanMakeDefault(engine)) {
      return false;
    }
    service->SetUserSelectedDefaultSearchProvider(engine);
    const auto* actual = service->GetDefaultSearchProvider();
    return actual && EngineId(*actual, *service) == id;
  };
  for (TemplateURL* engine : service->GetTemplateURLs()) {
    if (engine && (engine->prepopulate_id() || id.starts_with("turl:")) &&
        EngineId(*engine, *service) == id) {
      return select(engine);
    }
  }
  for (const auto& option : kCuratedEngines) {
    if (id == CuratedIdFor(option.slug)) {
      auto* resolver =
          TemplateURLPrepopulateData::ResolverFactory::GetForProfile(profile);
      auto data = resolver ? resolver->GetEngineFromFullList(option.prepopulate_id)
                           : nullptr;
      if (!data) {
        return false;
      }
      // As on Chromium's choice screen, the service adopts the selected
      // template. Don't separately insert a second, user-created engine.
      TemplateURL candidate(*data);
      return select(&candidate);
    }
  }
  return false;
}

bool ParseBoolValue(const std::string& value) {
  return value == "true" || value == "1";
}

}  // namespace

std::string TangentSettingsController::SyncedSearchProvider(Profile* profile) {
  auto* service = TemplateURLServiceFactory::GetForProfile(profile);
  if (!service || !service->loaded() ||
      !service->CanDefaultSearchProviderBeModifiedByUser())
    return {};
  const auto* current = service->GetDefaultSearchProvider();
  if (!current || current->CreatedByPolicy() ||
      current->type() != TemplateURL::NORMAL)
    return {};
  const auto* option = CuratedFor(*current, *service);
  return option ? option->keyword : std::string();
}

bool TangentSettingsController::SelectSyncedSearchProvider(
    Profile* profile,
    const std::string& domain) {
  if (SyncedSearchProvider(profile).empty())
    return false;
  for (const auto& option : kCuratedEngines) {
    if (domain == option.keyword)
      return SelectEngine(profile, CuratedIdFor(option.slug));
  }
  return false;
}

void TangentSettingsController::SetDefaultZoom(Profile* profile, int percent) {
  percent = std::clamp(percent, 50, 200);
  const double level =
      blink::ZoomFactorToZoomLevel(static_cast<double>(percent) / 100.0);
  if (ChromeZoomLevelPrefs* zoom_prefs = profile->GetZoomLevelPrefs()) {
    zoom_prefs->SetDefaultZoomLevelPref(level);
  } else if (content::HostZoomMap* zoom_map =
                 content::HostZoomMap::GetDefaultForBrowserContext(profile)) {
    zoom_map->SetDefaultZoomLevel(level);
  }
}

TangentSettingsController::TangentSettingsController(TangentBrowserView* view)
    : view_(view) {
  if (PrefService* local_state =
          g_browser_process ? g_browser_process->local_state() : nullptr) {
    browser_registrar_.Init(local_state);
    for (const char* key : {kArchiveAfterHours, prefs::kDnsOverHttpsMode,
                            prefs::kDnsOverHttpsTemplates}) {
      browser_registrar_.Add(
          key, base::BindRepeating(&TangentSettingsController::SyncSettings,
                                   base::Unretained(this)));
    }
  }
  crash_reports_ = crash::ObserveNotice(base::BindRepeating(
      &TangentSettingsController::SyncSettings, base::Unretained(this)));
}

TangentSettingsController::~TangentSettingsController() = default;

Profile* TangentSettingsController::SettingsProfile() {
  if (profile_) {
    return profile_;
  }
  Profile* const displayed = view_->DisplayedProfile();
  return displayed ? displayed->GetOriginalProfile() : nullptr;
}

void TangentSettingsController::RebindProfile(Profile* profile) {
  if (profile) {
    profile = profile->GetOriginalProfile();
  }
  if (profile_ != profile) {
    engines_.Reset();
    ublock_observation_.Reset();
    search_signature_.clear();
    pref_registrar_.RemoveAll();
    profile_ = profile;
    if (profile_) {
      if (PrefService* prefs = profile_->GetPrefs()) {
        pref_registrar_.Init(prefs);
        for (const char* key :
             {webkit::kWebKitOriginsPref, prefs::kSearchSuggestEnabled,
              prefs::kHttpsOnlyModeEnabled, prefs::kHttpsFirstBalancedMode,
              prefs::kCookieControlsMode, prefs::kSafeBrowsingEnabled,
              prefs::kEnableDoNotTrack, prefs::kWebRTCIPHandlingPolicy,
              universal_optout::prefs::kUniversalOptOutEnabled,
              prefs::kPrivacySandboxM1TopicsEnabled,
              prefs::kPrivacySandboxM1FledgeEnabled,
              prefs::kPrivacySandboxM1AdMeasurementEnabled,
              privacy::kFingerprintingProtectionPref,
              privacy::kStripTrackingParamsPref,
              privacy::kWebKitContentBlockingPref}) {
          if (prefs->FindPreference(key)) {
            pref_registrar_.Add(
                key, base::BindRepeating(&TangentSettingsController::SyncSettings,
                                         weak_factory_.GetWeakPtr()));
          }
        }
      }
      if (auto* service = TemplateURLServiceFactory::GetForProfile(profile)) {
        engines_.Observe(service);
        service->Load();
      }
      if (UBlockBridge* ublock = UBlockBridge::GetForProfile(profile_)) {
        ublock_observation_.Observe(ublock);
        ublock->Refresh();
      }
    }
  }
  SyncSettings();
}

void TangentSettingsController::OnTemplateURLServiceChanged() {
  SyncSettings();
}

void TangentSettingsController::OnTemplateURLServiceShuttingDown() {
  engines_.Reset();
  ublock_observation_.Reset();
  pref_registrar_.RemoveAll();
  profile_ = nullptr;
}

void TangentSettingsController::OnUBlockSnapshotChanged() {
  SyncSettings();
}

void TangentSettingsController::SyncSettings() {
  if (!view_ || !view_->gpui_handle()) {
    return;
  }
  Profile* profile = SettingsProfile();
  if (!profile) {
    return;
  }
  PrefService* prefs = profile->GetPrefs();
  PrefService* local_state =
      g_browser_process ? g_browser_process->local_state() : nullptr;

  base::DictValue root;
  root.Set("profile_key", profile->GetBaseName().AsUTF8Unsafe());

  // --- Search engines (TemplateURLService) ---
  base::ListValue engines_list;
  auto* service = TemplateURLServiceFactory::GetForProfile(profile);
  const TemplateURL* current = service ? service->GetDefaultSearchProvider() : nullptr;
  const std::string default_id = current ? EngineId(*current, *service) : "";
  const bool suggest = prefs && prefs->GetBoolean(prefs::kSearchSuggestEnabled);
  // A delayed omnibox timer must not send the previous query after an
  // opt-out, an engine change or an extension taking over the default.
  const std::string signature = default_id + "\n" +
      (current ? current->suggestions_url() : "") + (suggest ? "1" : "0");
  if (signature != search_signature_) {
    search_signature_ = signature;
    if (view_->palette_controller_) {
      view_->palette_controller_->StopPaletteAutocomplete();
    }
  }

  for (const auto& option : kCuratedEngines) {
    const std::string id = CuratedIdFor(option.slug);
    base::DictValue row;
    row.Set("id", id);
    row.Set("name", option.name);
    row.Set("keyword", option.keyword);
    row.Set("url_hint", option.keyword);
    row.Set("is_default", id == default_id);
    row.Set("is_custom", false);
    engines_list.Append(std::move(row));
  }
  if (service && service->loaded()) {
    for (const TemplateURL* engine : service->GetTemplateURLs()) {
      if (!engine || CuratedFor(*engine, *service) ||
          !engine->SupportsReplacement(service->search_terms_data())) {
        continue;
      }
      const bool user_created = engine->prepopulate_id() == 0 &&
                                !engine->safe_for_autoreplace() &&
                                engine->type() == TemplateURL::NORMAL;
      if (engine != current && !user_created) {
        continue;
      }
      base::DictValue row;
      row.Set("id", CustomIdFor(engine->id()));
      row.Set("name", base::UTF16ToUTF8(engine->short_name()));
      row.Set("keyword", base::UTF16ToUTF8(engine->keyword()));
      row.Set("url_hint", EngineHost(*engine, *service));
      row.Set("is_default", engine == current);
      row.Set("is_custom", user_created);
      engines_list.Append(std::move(row));
    }
  }
  root.Set("search_engines", std::move(engines_list));
  root.Set("default_search_engine_id", default_id);
  root.Set("search_suggest_enabled", suggest);
  root.Set("search_suggest_available", current &&
      current->GenerateSuggestionURL(service->search_terms_data()).SchemeIs("https"));

  // --- Default browser & startup ---
  root.Set("is_default_browser",
           shell_integration::GetDefaultBrowser() ==
               shell_integration::IS_DEFAULT);
  const SessionStartupPref startup =
      SessionStartupPref::GetStartupPref(profile);
  root.Set("startup_mode",
           startup.type == SessionStartupPref::LAST ? "restore" : "landing");

  // --- Downloads ---
  if (DownloadPrefs* download_prefs =
          DownloadPrefs::FromBrowserContext(profile)) {
    root.Set("download_dir", download_prefs->DownloadPath().AsUTF8Unsafe());
  } else if (prefs) {
    root.Set("download_dir",
             prefs->GetFilePath(prefs::kDownloadDefaultDirectory).AsUTF8Unsafe());
  } else {
    root.Set("download_dir", "");
  }
  root.Set("prompt_for_download",
           prefs ? prefs->GetBoolean(prefs::kPromptForDownload) : false);

  // --- Default page zoom & system performance ---
  int default_zoom_percent = 100;
  if (content::HostZoomMap* zoom_map =
          content::HostZoomMap::GetDefaultForBrowserContext(profile)) {
    default_zoom_percent = static_cast<int>(
        std::lround(blink::ZoomLevelToZoomFactor(zoom_map->GetDefaultZoomLevel()) *
                    100.0));
  }
  root.Set("default_zoom_percent", std::clamp(default_zoom_percent, 50, 200));

  bool memory_saver = false;
  bool hw_accel = true;
  if (local_state) {
    const int ms_state = local_state->GetInteger(
        performance_manager::user_tuning::prefs::kMemorySaverModeState);
    memory_saver =
        ms_state !=
        static_cast<int>(
            performance_manager::user_tuning::prefs::MemorySaverModeState::
                kDisabled);
    hw_accel =
        local_state->GetBoolean(prefs::kHardwareAccelerationModeEnabled);
    root.Set("archive_after_hours",
             std::max(0, local_state->GetInteger(kArchiveAfterHours)));
  }
  root.Set("memory_saver_enabled", memory_saver);
  root.Set("hardware_acceleration", hw_accel);

  // --- Always Open in WebKit origins (per profile) ---
  base::ListValue webkit_origins;
  if (prefs && prefs->FindPreference(webkit::kWebKitOriginsPref)) {
    for (const base::Value& entry : prefs->GetList(webkit::kWebKitOriginsPref)) {
      if (entry.is_string() && !entry.GetString().empty()) {
        webkit_origins.Append(entry.GetString());
      }
    }
  }
  root.Set("webkit_origins", std::move(webkit_origins));

  // --- Privacy, cookies, DNS, proxies & autofill ---
  root.Set("https_only_mode",
           prefs ? (prefs->GetBoolean(prefs::kHttpsOnlyModeEnabled) ||
                    prefs->GetBoolean(prefs::kHttpsFirstBalancedMode))
                 : true);
  // Named only where there is a server to ask: without one there is no switch.
  // An extension or a policy may hold the setting; then nobody can press it.
  if (prefs && safe_browsing::IsConfigured()) {
    root.Set("safe_browsing", ::safe_browsing::IsSafeBrowsingEnabled(*prefs));
    root.Set("safe_browsing_locked", !prefs->IsUserModifiablePreference(
                                         prefs::kSafeBrowsingEnabled));
  }
  root.Set("do_not_track",
           prefs ? prefs->GetBoolean(prefs::kEnableDoNotTrack) : false);
  root.Set("global_privacy_control",
           prefs ? prefs->GetBoolean(
                       universal_optout::prefs::kUniversalOptOutEnabled)
                 : true);
  root.Set("fingerprinting_protection",
           prefs && prefs->FindPreference(privacy::kFingerprintingProtectionPref)
               ? prefs->GetBoolean(privacy::kFingerprintingProtectionPref)
               : true);
  root.Set("strip_tracking_params",
           prefs && prefs->FindPreference(privacy::kStripTrackingParamsPref)
               ? prefs->GetBoolean(privacy::kStripTrackingParamsPref)
               : true);
  root.Set("webkit_content_blocking",
           prefs && prefs->FindPreference(privacy::kWebKitContentBlockingPref)
               ? prefs->GetBoolean(privacy::kWebKitContentBlockingPref)
               : true);
  const bool privacy_sandbox_any_enabled =
      prefs &&
      (prefs->GetBoolean(prefs::kPrivacySandboxM1TopicsEnabled) ||
       prefs->GetBoolean(prefs::kPrivacySandboxM1FledgeEnabled) ||
       prefs->GetBoolean(prefs::kPrivacySandboxM1AdMeasurementEnabled));
  root.Set("block_privacy_sandbox", !privacy_sandbox_any_enabled);
  const std::string webrtc_policy =
      prefs ? prefs->GetString(prefs::kWebRTCIPHandlingPolicy) : std::string();
  root.Set("webrtc_prevent_local_ip_leak",
           webrtc_policy == blink::kWebRTCIPHandlingDefaultPublicInterfaceOnly ||
               webrtc_policy == blink::kWebRTCIPHandlingDisableNonProxiedUdp);
  const int cookie_mode =
      prefs ? prefs->GetInteger(prefs::kCookieControlsMode) : 0;
  root.Set("block_third_party_cookies",
           cookie_mode ==
               static_cast<int>(
                   content_settings::CookieControlsMode::kBlockThirdParty));

  // Secure DNS: what Chromium uses, which isn't what is stored when this Mac
  // is managed or has parental controls.
  SecureDnsConfig dns =
      SystemNetworkContextManager::GetStubResolverConfigReader()
          ->GetSecureDnsConfiguration(
              /*force_check_parental_controls_for_automatic_mode=*/false);
  root.Set("dns_over_https_mode", SecureDnsConfig::ModeToString(dns.mode()));
  root.Set("dns_over_https_templates",
           dns.mode() == net::SecureDnsMode::kSecure
               ? dns.doh_servers().ToString()
               : std::string());
  root.Set("dns_over_https_locked",
           dns.management_mode() !=
                   SecureDnsConfig::ManagementMode::kNoOverride ||
               (local_state &&
                local_state->IsManagedPreference(prefs::kDnsOverHttpsMode)));
  root.Set("dns_over_https_refused", refused_dns_servers_);

  // Optional user-configured HTTPS privacy proxies (Local State)
  root.Set("component_updater_proxy_url",
           local_state && local_state->FindPreference(
                              privacy::kComponentUpdaterProxyUrlPref)
               ? local_state->GetString(privacy::kComponentUpdaterProxyUrlPref)
               : std::string());
  root.Set("extension_update_proxy_url",
           local_state && local_state->FindPreference(
                              privacy::kExtensionUpdateProxyUrlPref)
               ? local_state->GetString(privacy::kExtensionUpdateProxyUrlPref)
               : std::string());

  root.Set("offer_save_passwords",
           prefs ? prefs->GetBoolean(
                       password_manager::prefs::kCredentialsEnableService)
                 : true);
  root.Set("autofill_addresses",
           prefs ? prefs->GetBoolean(autofill::prefs::kAutofillProfileEnabled)
                 : true);
  root.Set("autofill_payments",
           prefs ? prefs->GetBoolean(autofill::prefs::kAutofillCreditCardEnabled)
                 : true);

  // --- Crash reports, for every profile alike ---
  if (const crash::Notice& crashes = crash::CurrentNotice();
      crashes.available) {
    root.Set("crash_reports",
             base::DictValue()
                 .Set("always_send", crashes.always_send)
                 .Set("unanswered", crashes.unanswered)
                 .Set("answer_failed", crashes.answer_failed)
                 .Set("setting_failed", crashes.setting_failed));
  }

  // --- Bundled uBlock Origin ad blocker ---
  if (UBlockBridge* ublock = UBlockBridge::GetForProfile(profile)) {
    root.Set("adblock", SerializeUBlockSnapshot(ublock->snapshot()));
  }

  std::string json;
  if (base::JSONWriter::Write(root, &json)) {
    SetBrowserSettingsJsonGpuiMac(view_->gpui_handle(), json);
  }
}

void TangentSettingsController::FinishSearchSetup(const std::string& id,
                                                   bool suggest) {
  Profile* displayed = view_->DisplayedProfile();
  Profile* profile = displayed ? displayed->GetOriginalProfile() : nullptr;
  if (!profile || profile != profile_ || !id.starts_with("curated:")) {
    return;
  }
  // Never enable suggestions on a fallback when the intended engine could
  // not be made default (e.g. a managed profile).
  if (SelectEngine(profile, id)) {
    profile->GetPrefs()->SetBoolean(prefs::kSearchSuggestEnabled, suggest);
  }
}

void TangentSettingsController::HandleSettingAction(const std::string& key,
                                                    const std::string& value) {
  if (key == "crash_answer") {
    crash::CrashAnswer answer;
    if (crash::AnswerFromString(value, answer)) {
      crash::Answer(answer);
    }
    return;
  }
  if (key == "send_crash_reports") {
    crash::SetAlwaysSend(ParseBoolValue(value));
    return;
  }

  Profile* profile = SettingsProfile();
  if (!profile) {
    return;
  }
  PrefService* prefs = profile->GetPrefs();
  PrefService* local_state =
      g_browser_process ? g_browser_process->local_state() : nullptr;

  if (key == "adblock_refresh") {
    if (UBlockBridge* ublock = UBlockBridge::GetForProfile(profile)) {
      ublock->Refresh();
    }
    return;
  }
  if (base::StartsWith(key, "adblock_")) {
    if (UBlockBridge* ublock = UBlockBridge::GetForProfile(profile)) {
      ublock->HandleSettingAction(key, value);
    }
    return;
  }

  if (key == "default_search_engine") {
    SelectEngine(profile, value);
  } else if (key == "add_search_engine") {
    if (TemplateURLService* service =
            TemplateURLServiceFactory::GetForProfile(profile)) {
      if (std::optional<base::DictValue> parsed =
              base::JSONReader::ReadDict(value, base::JSON_PARSE_RFC)) {
        const std::string* name = parsed->FindString("name");
        const std::string* keyword = parsed->FindString("keyword");
        const std::string* url = parsed->FindString("url");
        if (name && url) {
          std::string clean_name =
              std::string(base::TrimWhitespaceASCII(*name, base::TRIM_ALL));
          std::string clean_url =
              std::string(base::TrimWhitespaceASCII(*url, base::TRIM_ALL));
          base::ReplaceSubstringsAfterOffset(&clean_url, 0, "%s",
                                             "{searchTerms}");
          std::string clean_kw =
              keyword ? std::string(
                            base::TrimWhitespaceASCII(*keyword, base::TRIM_ALL))
                      : std::string();
          if (clean_kw.empty()) {
            clean_kw = base::ToLowerASCII(clean_name);
          }
          std::string sample = clean_url;
          base::ReplaceSubstringsAfterOffset(&sample, 0, "{searchTerms}",
                                             "test");
          GURL parsed_url(sample);
          if (!clean_name.empty() && parsed_url.is_valid() &&
              parsed_url.SchemeIsHTTPOrHTTPS() &&
              clean_url.find("{searchTerms}") != std::string::npos) {
            TemplateURLData data;
            data.SetShortName(base::UTF8ToUTF16(clean_name));
            data.SetKeyword(base::UTF8ToUTF16(clean_kw));
            data.SetURL(clean_url);
            data.safe_for_autoreplace = false;
            data.is_active = TemplateURLData::ActiveStatus::kTrue;
            if (TemplateURL* added =
                    service->Add(std::make_unique<TemplateURL>(data))) {
              service->SetUserSelectedDefaultSearchProvider(added);
            }
          }
        }
      }
    }
  } else if (key == "remove_search_engine") {
    if (TemplateURLService* service =
            TemplateURLServiceFactory::GetForProfile(profile);
        service && base::StartsWith(value, "turl:")) {
      int64_t raw_id = 0;
      if (base::StringToInt64(value.substr(5), &raw_id)) {
        const TemplateURLID id(raw_id);
        const TemplateURL* def = service->GetDefaultSearchProvider();
        for (TemplateURL* turl : service->GetTemplateURLs()) {
          if (turl && turl->id() == id && (!def || def->id() != id)) {
            service->Remove(turl);
            break;
          }
        }
      }
    }
  } else if (key == "search_suggest_enabled" && prefs) {
    prefs->SetBoolean(prefs::kSearchSuggestEnabled, ParseBoolValue(value));
  } else if (key == "set_default_browser") {
    if (shell_integration::CanSetAsDefaultBrowser()) {
      shell_integration::SetAsDefaultBrowser();
    }
  } else if (key == "startup_mode") {
    SessionStartupPref pref(value == "landing" ? SessionStartupPref::DEFAULT
                                               : SessionStartupPref::LAST);
    SessionStartupPref::SetStartupPref(profile, pref);
  } else if (key == "choose_download_dir") {
    ChooseDownloadDirectory();
    return;
  } else if (key == "prompt_for_download" && prefs) {
    prefs->SetBoolean(prefs::kPromptForDownload, ParseBoolValue(value));
  } else if (key == "default_zoom_percent") {
    int percent = 100;
    if (base::StringToInt(value, &percent)) {
      SetDefaultZoom(profile, percent);
    }
  } else if (key == "memory_saver_enabled" && local_state) {
    using State =
        performance_manager::user_tuning::prefs::MemorySaverModeState;
    local_state->SetInteger(
        performance_manager::user_tuning::prefs::kMemorySaverModeState,
        static_cast<int>(ParseBoolValue(value) ? State::kEnabled
                                               : State::kDisabled));
  } else if (key == "archive_after_hours" && local_state) {
    // The offered choices, in hours; 0 is Never.
    constexpr auto kChoices = std::to_array<int>({0, 12, 24, 7 * 24, 30 * 24});
    int hours = 0;
    if (base::StringToInt(value, &hours) &&
        std::ranges::contains(kChoices, hours)) {
      local_state->SetInteger(kArchiveAfterHours, hours);
    }
  } else if (key == "hardware_acceleration" && local_state) {
    local_state->SetBoolean(prefs::kHardwareAccelerationModeEnabled,
                            ParseBoolValue(value));
  } else if ((key == "add_webkit_origin" || key == "remove_webkit_origin") &&
             prefs && prefs->FindPreference(webkit::kWebKitOriginsPref)) {
    std::string raw(base::TrimWhitespaceASCII(value, base::TRIM_ALL));
    if (!raw.empty()) {
      if (raw.find("://") == std::string::npos) {
        raw = "https://" + raw;
      }
      const GURL parsed_url(raw);
      base::ListValue candidate =
          prefs->GetList(webkit::kWebKitOriginsPref).Clone();
      const bool remember = (key == "add_webkit_origin");
      if (webkit::SetOriginRemembered(candidate, parsed_url, remember) ==
          webkit::RememberResult::kChanged) {
        prefs->SetList(webkit::kWebKitOriginsPref, std::move(candidate));
      }
    }
  } else if (key == "https_only_mode" && prefs) {
    const bool enabled = ParseBoolValue(value);
    prefs->SetBoolean(prefs::kHttpsFirstBalancedMode, enabled);
    if (!enabled) {
      prefs->SetBoolean(prefs::kHttpsOnlyModeEnabled, false);
    }
  } else if (key == "safe_browsing" && prefs &&
             safe_browsing::IsConfigured()) {
    ::safe_browsing::SetSafeBrowsingState(
        prefs, ParseBoolValue(value)
                   ? ::safe_browsing::SafeBrowsingState::STANDARD_PROTECTION
                   : ::safe_browsing::SafeBrowsingState::NO_SAFE_BROWSING);
  } else if (key == "do_not_track" && prefs) {
    prefs->SetBoolean(prefs::kEnableDoNotTrack, ParseBoolValue(value));
  } else if (key == "global_privacy_control" && prefs) {
    prefs->SetBoolean(universal_optout::prefs::kUniversalOptOutEnabled,
                      ParseBoolValue(value));
  } else if (key == "fingerprinting_protection" && prefs &&
             prefs->FindPreference(privacy::kFingerprintingProtectionPref)) {
    prefs->SetBoolean(privacy::kFingerprintingProtectionPref,
                      ParseBoolValue(value));
  } else if (key == "strip_tracking_params" && prefs &&
             prefs->FindPreference(privacy::kStripTrackingParamsPref)) {
    prefs->SetBoolean(privacy::kStripTrackingParamsPref, ParseBoolValue(value));
  } else if (key == "webkit_content_blocking" && prefs &&
             prefs->FindPreference(privacy::kWebKitContentBlockingPref)) {
    prefs->SetBoolean(privacy::kWebKitContentBlockingPref,
                      ParseBoolValue(value));
  } else if (key == "block_privacy_sandbox" && prefs) {
    const bool allow = !ParseBoolValue(value);
    prefs->SetBoolean(prefs::kPrivacySandboxM1TopicsEnabled, allow);
    prefs->SetBoolean(prefs::kPrivacySandboxM1FledgeEnabled, allow);
    prefs->SetBoolean(prefs::kPrivacySandboxM1AdMeasurementEnabled, allow);
  } else if (key == "webrtc_prevent_local_ip_leak" && prefs) {
    prefs->SetString(
        prefs::kWebRTCIPHandlingPolicy,
        ParseBoolValue(value)
            ? blink::kWebRTCIPHandlingDefaultPublicInterfaceOnly
            : blink::kWebRTCIPHandlingDefault);
  } else if (key == "block_third_party_cookies" && prefs) {
    prefs->SetInteger(
        prefs::kCookieControlsMode,
        static_cast<int>(
            ParseBoolValue(value)
                ? content_settings::CookieControlsMode::kBlockThirdParty
                : content_settings::CookieControlsMode::kIncognitoOnly));
  } else if (key == "dns_over_https_mode" && local_state &&
             local_state->FindPreference(prefs::kDnsOverHttpsMode)) {
    // "secure" comes with its server, below.
    if (value == SecureDnsConfig::kModeOff ||
        value == SecureDnsConfig::kModeAutomatic) {
      refused_dns_servers_.clear();
      privacy::UseSecureDnsWithoutServers(
          *local_state, value == SecureDnsConfig::kModeAutomatic);
    }
  } else if (key == "dns_over_https_templates" && local_state &&
             local_state->FindPreference(prefs::kDnsOverHttpsTemplates)) {
    const std::string trimmed(base::TrimWhitespaceASCII(value, base::TRIM_ALL));
    refused_dns_servers_.clear();
    if (trimmed.empty()) {
      privacy::UseSecureDnsWithoutServers(*local_state, /*automatic=*/true);
    } else if (!privacy::UseSecureDnsServers(*local_state, trimmed)) {
      refused_dns_servers_ = trimmed;
    }
  } else if (key == "component_updater_proxy_url" && local_state &&
             local_state->FindPreference(
                 privacy::kComponentUpdaterProxyUrlPref)) {
    const std::string clean = privacy::SanitizeHttpsProxyUrl(value);
    local_state->SetString(privacy::kComponentUpdaterProxyUrlPref, clean);
  } else if (key == "extension_update_proxy_url" && local_state &&
             local_state->FindPreference(
                 privacy::kExtensionUpdateProxyUrlPref)) {
    const std::string clean = privacy::SanitizeHttpsProxyUrl(value);
    local_state->SetString(privacy::kExtensionUpdateProxyUrlPref, clean);
    privacy::ApplyLocalStateProxyPrefs(local_state);
  } else if (key == "offer_save_passwords" && prefs) {
    prefs->SetBoolean(password_manager::prefs::kCredentialsEnableService,
                      ParseBoolValue(value));
  } else if (key == "autofill_addresses" && prefs) {
    prefs->SetBoolean(autofill::prefs::kAutofillProfileEnabled,
                      ParseBoolValue(value));
  } else if (key == "autofill_payments" && prefs) {
    prefs->SetBoolean(autofill::prefs::kAutofillCreditCardEnabled,
                      ParseBoolValue(value));
  }

  SyncSettings();
}

void TangentSettingsController::ChooseDownloadDirectory() {
  Profile* profile = SettingsProfile();
  if (!profile || !view_ || !view_->GetWidget()) {
    return;
  }
  NSWindow* parent =
      view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  NSOpenPanel* panel = [NSOpenPanel openPanel];
  panel.canChooseFiles = NO;
  panel.canChooseDirectories = YES;
  panel.allowsMultipleSelection = NO;
  panel.canCreateDirectories = YES;
  panel.prompt = @"Choose";
  panel.message = @"Select default folder for downloads";
  if (DownloadPrefs* dp = DownloadPrefs::FromBrowserContext(profile)) {
    NSString* current = base::SysUTF8ToNSString(dp->DownloadPath().AsUTF8Unsafe());
    if (current.length > 0) {
      panel.directoryURL = [NSURL fileURLWithPath:current isDirectory:YES];
    }
  }
  base::WeakPtr<TangentSettingsController> weak_self =
      weak_factory_.GetWeakPtr();
  void (^done)(NSModalResponse) = ^(NSModalResponse result) {
    if (!weak_self || result != NSModalResponseOK) {
      return;
    }
    NSURL* chosen = panel.URL;
    if (!chosen || !chosen.isFileURL) {
      return;
    }
    const base::FilePath path = base::apple::NSURLToFilePath(chosen);
    if (path.empty()) {
      return;
    }
    Profile* active_profile = weak_self->SettingsProfile();
    if (!active_profile) {
      return;
    }
    if (DownloadPrefs* dp = DownloadPrefs::FromBrowserContext(active_profile)) {
      dp->SetDownloadPath(path);
    } else if (PrefService* p = active_profile->GetPrefs()) {
      p->SetFilePath(prefs::kDownloadDefaultDirectory, path);
    }
    weak_self->SyncSettings();
  };
  if (parent) {
    [panel beginSheetModalForWindow:parent completionHandler:done];
  } else {
    done([panel runModal]);
  }
}

}  // namespace tangent
