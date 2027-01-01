// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/ublock_bridge.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <limits>
#include <memory>
#include <set>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_util.h"
#include "base/time/time.h"
#include "base/unguessable_token.h"
#include "chrome/browser/extensions/extension_util.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_keyed_service_factory.h"
#include "content/public/browser/browser_thread.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/render_process_host.h"
#include "extensions/browser/api/messaging/channel_endpoint.h"
#include "extensions/browser/api/messaging/message_port.h"
#include "extensions/browser/api/messaging/message_service.h"
#include "extensions/browser/disable_reason.h"
#include "extensions/browser/extension_host.h"
#include "extensions/browser/extension_registrar.h"
#include "extensions/browser/extension_util.h"
#include "extensions/common/api/messaging/message.h"
#include "extensions/common/api/messaging/messaging_endpoint.h"
#include "extensions/common/api/messaging/port_context.h"
#include "extensions/common/extension.h"
#include "extensions/common/mojom/message_port.mojom-shared.h"
#include "net/base/network_change_notifier.h"
#include "tangent/browser/extensions/bundled_extensions.h"
#include "url/gurl.h"

namespace tangent {

namespace {

constexpr int kMaxConnectRetries = 12;
constexpr base::TimeDelta kUpdatePollInterval = base::Seconds(1);
// uBO ends an update by itself: each download stops after 30 seconds without
// progress. This is for one that never does.
constexpr base::TimeDelta kUpdateLimit = base::Minutes(10);
// How long a list may still arrive after uBO has called the update ended.
constexpr base::TimeDelta kLateListLimit = base::Seconds(5);
// uBO marks a list as written before it has stored and compiled it, which takes
// seconds for the largest (30 MB), and fetches its lists at most 5 seconds
// apart. Filters built sooner can still have the copy from before.
constexpr base::TimeDelta kListsStored = base::Seconds(10);
// While Settings shows the lists, how often it asks about those still due, and
// for how long after the last one arrived.
constexpr base::TimeDelta kWatchInterval = base::Seconds(5);
constexpr base::TimeDelta kWatchLimit = base::Minutes(2);

bool ParseBoolString(std::string_view value) {
  return value == "true" || value == "1";
}

base::Time TimeFromJs(std::optional<double> ms) {
  return ms && *ms > 0 ? base::Time::FromMillisecondsSinceUnixEpoch(*ms)
                       : base::Time();
}

double SecondsForSettings(base::Time time) {
  return time.is_null() ? 0 : std::floor(time.InSecondsFSinceUnixEpoch());
}

std::string_view OutcomeName(UBlockUpdateOutcome outcome) {
  switch (outcome) {
    case UBlockUpdateOutcome::kNone:
      return "";
    case UBlockUpdateOutcome::kUpdated:
      return "updated";
    case UBlockUpdateOutcome::kCurrent:
      return "current";
    case UBlockUpdateOutcome::kFailed:
      return "failed";
  }
}

int GroupOrder(std::string_view group) {
  if (group == "default") {
    return 0;
  }
  if (group == "ads") {
    return 1;
  }
  if (group == "privacy") {
    return 2;
  }
  if (group == "malware") {
    return 3;
  }
  if (group == "multipurpose") {
    return 4;
  }
  if (group == "annoyances" || group == "cookies" || group == "social") {
    return 5;
  }
  if (group == "regions") {
    return 6;
  }
  if (group == "custom") {
    return 7;
  }
  return 8;
}

class UBlockBridgeFactory : public ProfileKeyedServiceFactory {
 public:
  static UBlockBridgeFactory* GetInstance() {
    static base::NoDestructor<UBlockBridgeFactory> instance;
    return instance.get();
  }

  static UBlockBridge* GetForProfile(Profile* profile) {
    if (!profile) {
      return nullptr;
    }
    return static_cast<UBlockBridge*>(
        GetInstance()->GetServiceForBrowserContext(profile, true));
  }

 private:
  friend class base::NoDestructor<UBlockBridgeFactory>;

  UBlockBridgeFactory()
      : ProfileKeyedServiceFactory(
            "TangentUBlockBridge",
            ProfileSelections::Builder()
                .WithRegular(ProfileSelection::kRedirectedToOriginal)
                .WithGuest(ProfileSelection::kNone)
                .WithSystem(ProfileSelection::kNone)
                .Build()) {}
  ~UBlockBridgeFactory() override = default;

  std::unique_ptr<KeyedService> BuildServiceInstanceForBrowserContext(
      content::BrowserContext* context) const override {
    return std::make_unique<UBlockBridge>(Profile::FromBrowserContext(context));
  }
};

}  // namespace

void EnsureUBlockBridgeFactoryBuilt() {
  UBlockBridgeFactory::GetInstance();
}

UBlockFilterList::UBlockFilterList() = default;
UBlockFilterList::UBlockFilterList(const UBlockFilterList&) = default;
UBlockFilterList& UBlockFilterList::operator=(const UBlockFilterList&) =
    default;
UBlockFilterList::UBlockFilterList(UBlockFilterList&&) = default;
UBlockFilterList& UBlockFilterList::operator=(UBlockFilterList&&) = default;
UBlockFilterList::~UBlockFilterList() = default;

UBlockSnapshot::UBlockSnapshot() : extension_id(kUBlockOriginExtensionId) {}
UBlockSnapshot::UBlockSnapshot(const UBlockSnapshot&) = default;
UBlockSnapshot& UBlockSnapshot::operator=(const UBlockSnapshot&) = default;
UBlockSnapshot::UBlockSnapshot(UBlockSnapshot&&) = default;
UBlockSnapshot& UBlockSnapshot::operator=(UBlockSnapshot&&) = default;
UBlockSnapshot::~UBlockSnapshot() = default;

bool IsAllowedUBlockUserSetting(std::string_view name) {
  static constexpr std::array<std::string_view, 24> kAllowed = {
      "advancedUserEnabled",
      "autoUpdate",
      "cloudStorageEnabled",
      "cnameUncloakEnabled",
      "collapseBlocked",
      "colorBlindFriendly",
      "contextMenuEnabled",
      "hyperlinkAuditingDisabled",
      "ignoreGenericCosmeticFilters",
      "largeMediaSize",
      "noCosmeticFiltering",
      "noCSPReports",
      "noLargeMedia",
      "noRemoteFonts",
      "noScripting",
      "parseAllABPHideFilters",
      "prefetchingDisabled",
      "showIconBadge",
      "suspendUntilListsAreLoaded",
      "tooltipsDisabled",
      "uiAccentCustom",
      "uiAccentCustom0",
      "uiTheme",
      "webrtcIPAddressHidden",
  };
  return std::ranges::contains(kAllowed, name);
}

void ParseUBlockUserSettings(const base::DictValue& dict,
                             UBlockSnapshot* snapshot) {
  if (!snapshot) {
    return;
  }
  auto read_bool = [&](const char* key, bool* out) {
    if (std::optional<bool> v = dict.FindBool(key)) {
      *out = *v;
    }
  };
  read_bool("collapseBlocked", &snapshot->collapse_blocked);
  read_bool("showIconBadge", &snapshot->show_icon_badge);
  read_bool("contextMenuEnabled", &snapshot->context_menu_enabled);
  read_bool("cloudStorageEnabled", &snapshot->cloud_storage_enabled);
  read_bool("uiAccentCustom", &snapshot->ui_accent_custom);
  read_bool("colorBlindFriendly", &snapshot->color_blind_friendly);
  read_bool("tooltipsDisabled", &snapshot->tooltips_disabled);
  read_bool("advancedUserEnabled", &snapshot->advanced_user_enabled);
  read_bool("prefetchingDisabled", &snapshot->prefetching_disabled);
  read_bool("hyperlinkAuditingDisabled",
            &snapshot->hyperlink_auditing_disabled);
  read_bool("webrtcIPAddressHidden", &snapshot->webrtc_ip_address_hidden);
  read_bool("canLeakLocalIPAddresses", &snapshot->can_leak_local_ip_addresses);
  read_bool("noCSPReports", &snapshot->no_csp_reports);
  read_bool("noCosmeticFiltering", &snapshot->no_cosmetic_filtering);
  read_bool("noLargeMedia", &snapshot->no_large_media);
  read_bool("noRemoteFonts", &snapshot->no_remote_fonts);
  read_bool("noScripting", &snapshot->no_scripting);
  read_bool("autoUpdate", &snapshot->auto_update);
  read_bool("suspendUntilListsAreLoaded",
            &snapshot->suspend_until_lists_are_loaded);
  read_bool("parseAllABPHideFilters", &snapshot->parse_cosmetic_filters);
  read_bool("ignoreGenericCosmeticFilters",
            &snapshot->ignore_generic_cosmetic_filters);

  if (std::optional<bool> cname = dict.FindBool("cnameUncloakEnabled")) {
    snapshot->cname_uncloak_supported = true;
    snapshot->cname_uncloak_enabled = *cname;
  } else {
    snapshot->cname_uncloak_supported = false;
  }

  if (const std::string* theme = dict.FindString("uiTheme")) {
    if (*theme == "auto" || *theme == "light" || *theme == "dark") {
      snapshot->ui_theme = *theme;
    }
  }
  if (const std::string* accent = dict.FindString("uiAccentCustom0");
      accent && !accent->empty()) {
    snapshot->ui_accent_custom0 = *accent;
  }
  if (std::optional<int> size = dict.FindInt("largeMediaSize")) {
    snapshot->large_media_size = std::clamp(*size, 0, 1000000);
  }
}

void ParseUBlockLists(const base::DictValue& dict, UBlockSnapshot* snapshot) {
  if (!snapshot) {
    return;
  }
  if (std::optional<bool> v = dict.FindBool("autoUpdate")) {
    snapshot->auto_update = *v;
  }
  if (std::optional<bool> v = dict.FindBool("suspendUntilListsAreLoaded")) {
    snapshot->suspend_until_lists_are_loaded = *v;
  }
  if (std::optional<bool> v = dict.FindBool("parseCosmeticFilters")) {
    snapshot->parse_cosmetic_filters = *v;
  }
  if (std::optional<bool> v = dict.FindBool("ignoreGenericCosmeticFilters")) {
    snapshot->ignore_generic_cosmetic_filters = *v;
  }
  if (std::optional<bool> v = dict.FindBool("isUpdating")) {
    snapshot->is_updating = *v;
  }
  if (std::optional<int> v = dict.FindInt("netFilterCount")) {
    snapshot->net_filter_count = std::max(0, *v);
  }
  if (std::optional<int> v = dict.FindInt("cosmeticFilterCount")) {
    snapshot->cosmetic_filter_count = std::max(0, *v);
  }

  const base::DictValue* available = dict.FindDict("available");
  if (!available) {
    return;
  }

  const base::DictValue* cache = dict.FindDict("cache");

  std::vector<UBlockFilterList> parsed;
  for (const auto [key, value] : *available) {
    const base::DictValue* entry = value.GetIfDict();
    if (!entry) {
      continue;
    }
    const std::string* content = entry->FindString("content");
    if (!content || *content != "filters") {
      continue;
    }
    // Track uBO's synthetic "user-filters" entry so toggling built-in lists
    // never drops the user's custom filters selection.
    if (key == "user-filters") {
      snapshot->user_filters_enabled = !entry->FindBool("off").value_or(false);
      continue;
    }
    UBlockFilterList list;
    list.key = key;
    const std::string* title = entry->FindString("title");
    list.title = (title && !title->empty()) ? *title : key;
    const std::string* group = entry->FindString("group");
    list.group = (group && !group->empty()) ? *group : "custom";
    list.is_custom = list.group == "custom";
    if (const std::string* support = entry->FindString("supportURL")) {
      list.support_url = *support;
    }
    list.enabled = !entry->FindBool("off").value_or(false);
    list.entry_count = std::max(0, entry->FindInt("entryCount").value_or(0));
    list.entry_used_count =
        std::max(0, entry->FindInt("entryUsedCount").value_or(0));
    if (const base::DictValue* copy = cache ? cache->FindDict(key) : nullptr) {
      list.written = TimeFromJs(copy->FindDouble("writeTime"));
      list.obsolete = copy->FindBool("obsolete").value_or(false);
      if (const base::DictValue* error = copy->FindDict("error")) {
        list.download_failed = TimeFromJs(error->FindDouble("time"));
      }
    }
    parsed.push_back(std::move(list));
  }

  std::sort(parsed.begin(), parsed.end(),
            [](const UBlockFilterList& a, const UBlockFilterList& b) {
              const int ga = GroupOrder(a.group);
              const int gb = GroupOrder(b.group);
              if (ga != gb) {
                return ga < gb;
              }
              return base::CompareCaseInsensitiveASCII(a.title, b.title) < 0;
            });
  snapshot->filter_lists = std::move(parsed);
}

void ParseUBlockWhitelist(const base::DictValue& dict,
                          UBlockSnapshot* snapshot) {
  if (!snapshot) {
    return;
  }
  const base::ListValue* list = dict.FindList("whitelist");
  if (!list) {
    return;
  }
  std::vector<std::string> lines;
  for (const base::Value& entry : *list) {
    if (!entry.is_string()) {
      continue;
    }
    std::string trimmed(
        base::TrimWhitespaceASCII(entry.GetString(), base::TRIM_ALL));
    if (!trimmed.empty()) {
      lines.push_back(std::move(trimmed));
    }
  }
  snapshot->trusted_sites = std::move(lines);
}

void ParseUBlockLocalData(const base::DictValue& dict,
                          UBlockSnapshot* snapshot) {
  if (!snapshot) {
    return;
  }
  if (std::optional<double> bytes = dict.FindDouble("storageUsed")) {
    snapshot->storage_used_bytes =
        static_cast<int64_t>(std::max(0.0, *bytes));
  }
  if (std::optional<bool> v = dict.FindBool("cloudStorageSupported")) {
    snapshot->cloud_storage_supported = *v;
  }
  if (std::optional<bool> v = dict.FindBool("privacySettingsSupported")) {
    snapshot->privacy_settings_supported = *v;
  }
}

base::Time NewestListWrite(const UBlockSnapshot& snapshot) {
  base::Time newest;
  for (const UBlockFilterList& list : snapshot.filter_lists) {
    if (list.enabled) {
      newest = std::max(newest, list.written);
    }
  }
  return newest;
}

std::set<std::string> DueLists(const UBlockSnapshot& snapshot) {
  std::set<std::string> due;
  for (const UBlockFilterList& list : snapshot.filter_lists) {
    if (list.enabled && list.obsolete) {
      due.insert(list.key);
    }
  }
  return due;
}

UBlockUpdateOutcome OutcomeOfListUpdate(const UBlockSnapshot& snapshot,
                                        base::Time started,
                                        const std::set<std::string>& due,
                                        bool offline) {
  for (const UBlockFilterList& list : snapshot.filter_lists) {
    // uBO fetches every list that is due, so one that still is failed.
    if (list.enabled &&
        ((!list.download_failed.is_null() && list.download_failed >= started) ||
         (list.obsolete && due.contains(list.key)))) {
      return UBlockUpdateOutcome::kFailed;
    }
  }
  if (NewestListWrite(snapshot) >= started) {
    return UBlockUpdateOutcome::kUpdated;
  }
  return offline ? UBlockUpdateOutcome::kFailed : UBlockUpdateOutcome::kCurrent;
}

std::optional<UBlockUpdateOutcome> SettledOutcomeOfListUpdate(
    const UBlockSnapshot& snapshot,
    base::Time started,
    const std::set<std::string>& due,
    bool offline,
    base::TimeDelta since_end,
    base::Time loaded) {
  const UBlockUpdateOutcome outcome =
      OutcomeOfListUpdate(snapshot, started, due, offline);
  if (outcome == UBlockUpdateOutcome::kUpdated &&
      FiltersMissAList(snapshot, loaded)) {
    return std::nullopt;
  }
  if (outcome != UBlockUpdateOutcome::kFailed || offline ||
      since_end >= kLateListLimit) {
    return outcome;
  }
  // An error uBO recorded is final. Without one the list is only late.
  for (const UBlockFilterList& list : snapshot.filter_lists) {
    if (list.enabled && !list.download_failed.is_null() &&
        list.download_failed >= started) {
      return outcome;
    }
  }
  return std::nullopt;
}

bool FiltersMissAList(const UBlockSnapshot& snapshot, base::Time loaded) {
  return NewestListWrite(snapshot) > loaded;
}

bool ListsAreStored(const UBlockSnapshot& snapshot, base::Time now) {
  const base::Time newest = NewestListWrite(snapshot);
  return newest > now || now - newest >= kListsStored;
}

base::Time ListsBuiltAt(const UBlockSnapshot& snapshot, base::Time now) {
  const base::Time newest = NewestListWrite(snapshot);
  return newest > now ? newest : now - kListsStored;
}

base::DictValue SerializeUBlockSnapshot(const UBlockSnapshot& s) {
  base::DictValue out;
  out.Set("installed", s.installed);
  out.Set("enabled", s.enabled);
  out.Set("ready", s.ready);
  out.Set("bundled_available", s.bundled_available);
  out.Set("extension_id", s.extension_id);
  out.Set("version", s.version);
  out.Set("incognito_enabled", s.incognito_enabled);
  out.Set("pinned_to_toolbar", s.pinned_to_toolbar);

  out.Set("collapse_blocked", s.collapse_blocked);
  out.Set("show_icon_badge", s.show_icon_badge);
  out.Set("context_menu_enabled", s.context_menu_enabled);
  out.Set("cloud_storage_enabled", s.cloud_storage_enabled);
  out.Set("cloud_storage_supported", s.cloud_storage_supported);
  out.Set("ui_theme", s.ui_theme);
  out.Set("ui_accent_custom", s.ui_accent_custom);
  out.Set("ui_accent_custom0", s.ui_accent_custom0);
  out.Set("color_blind_friendly", s.color_blind_friendly);
  out.Set("tooltips_disabled", s.tooltips_disabled);
  out.Set("advanced_user_enabled", s.advanced_user_enabled);

  out.Set("privacy_settings_supported", s.privacy_settings_supported);
  out.Set("prefetching_disabled", s.prefetching_disabled);
  out.Set("hyperlink_auditing_disabled", s.hyperlink_auditing_disabled);
  out.Set("webrtc_ip_address_hidden", s.webrtc_ip_address_hidden);
  out.Set("can_leak_local_ip_addresses", s.can_leak_local_ip_addresses);
  out.Set("no_csp_reports", s.no_csp_reports);
  out.Set("cname_uncloak_supported", s.cname_uncloak_supported);
  out.Set("cname_uncloak_enabled", s.cname_uncloak_enabled);

  out.Set("no_cosmetic_filtering", s.no_cosmetic_filtering);
  out.Set("no_large_media", s.no_large_media);
  out.Set("large_media_size", s.large_media_size);
  out.Set("no_remote_fonts", s.no_remote_fonts);
  out.Set("no_scripting", s.no_scripting);

  out.Set("auto_update", s.auto_update);
  out.Set("suspend_until_lists_are_loaded", s.suspend_until_lists_are_loaded);
  out.Set("parse_cosmetic_filters", s.parse_cosmetic_filters);
  out.Set("ignore_generic_cosmetic_filters", s.ignore_generic_cosmetic_filters);
  out.Set("is_updating", s.is_updating);
  out.Set("update_outcome", OutcomeName(s.update_outcome));
  out.Set("update_finished", SecondsForSettings(s.update_finished));
  out.Set("lists_updated", SecondsForSettings(NewestListWrite(s)));
  out.Set("net_filter_count", s.net_filter_count);
  out.Set("cosmetic_filter_count", s.cosmetic_filter_count);
  out.Set("storage_used_bytes",
          static_cast<int>(std::clamp<int64_t>(
              s.storage_used_bytes, 0, std::numeric_limits<int>::max())));

  base::ListValue lists;
  for (const UBlockFilterList& item : s.filter_lists) {
    base::DictValue row;
    row.Set("key", item.key);
    row.Set("title", item.title);
    row.Set("group", item.group);
    row.Set("support_url", item.support_url);
    row.Set("enabled", item.enabled);
    row.Set("is_custom", item.is_custom);
    row.Set("entry_count", item.entry_count);
    row.Set("entry_used_count", item.entry_used_count);
    lists.Append(std::move(row));
  }
  out.Set("filter_lists", std::move(lists));

  base::ListValue trusted;
  for (const std::string& site : s.trusted_sites) {
    trusted.Append(site);
  }
  out.Set("trusted_sites", std::move(trusted));
  return out;
}

std::vector<std::string> BuildUpdatedFilterListSelection(
    const std::vector<UBlockFilterList>& lists,
    bool user_filters_enabled,
    std::string_view target_key,
    bool enable) {
  std::vector<std::string> selected;
  if (user_filters_enabled) {
    selected.emplace_back("user-filters");
  }
  bool seen_target = false;
  for (const UBlockFilterList& list : lists) {
    const bool is_target = (list.key == target_key);
    if (is_target) {
      seen_target = true;
      if (enable) {
        selected.push_back(list.key);
      }
    } else if (list.enabled) {
      selected.push_back(list.key);
    }
  }
  if (enable && !seen_target && !target_key.empty()) {
    selected.emplace_back(target_key);
  }
  return selected;
}

std::vector<std::string> BuildUpdatedWhitelist(
    const std::vector<std::string>& current,
    std::string_view directive,
    bool add) {
  std::string cleaned(base::TrimWhitespaceASCII(directive, base::TRIM_ALL));
  std::vector<std::string> next = current;
  if (cleaned.empty()) {
    return next;
  }
  if (add) {
    if (!std::ranges::contains(next, cleaned)) {
      next.push_back(std::move(cleaned));
    }
  } else {
    std::erase(next, cleaned);
  }
  return next;
}

class UBlockBridge::BridgePort : public extensions::MessagePort {
 public:
  BridgePort(base::WeakPtr<UBlockBridge> bridge,
             uint64_t generation,
             const extensions::PortId& port_id)
      : extensions::MessagePort(
            base::WeakPtr<extensions::MessagePort::ChannelDelegate>(),
            port_id),
        bridge_(std::move(bridge)),
        generation_(generation) {}

  ~BridgePort() override = default;

  bool IsValidPort() override { return static_cast<bool>(bridge_); }

  void DispatchOnMessage(extensions::Message message) override {
    if (bridge_ &&
        message.format() == extensions::mojom::SerializationFormat::kJson) {
      bridge_->OnPortMessage(generation_, message.data());
    }
  }

  void DispatchOnDisconnect(const std::string& error_message) override {
    if (bridge_) {
      bridge_->OnPortDisconnected(generation_, error_message);
    }
  }

 private:
  base::WeakPtr<UBlockBridge> bridge_;
  uint64_t generation_;
};

// static
UBlockBridge* UBlockBridge::GetForProfile(Profile* profile) {
  return UBlockBridgeFactory::GetForProfile(profile);
}

UBlockBridge::UBlockBridge(Profile* profile)
    : profile_(profile), filters_loaded_(base::Time::Now()) {
  DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
  if (auto* registry = extensions::ExtensionRegistry::Get(profile_)) {
    registry_observation_.Observe(registry);
  }
  if (auto* pm = extensions::ProcessManager::Get(profile_)) {
    process_manager_observation_.Observe(pm);
  }
  if (auto* toolbar = ToolbarActionsModel::Get(profile_)) {
    toolbar_observation_.Observe(toolbar);
  }
  Refresh();
}

UBlockBridge::~UBlockBridge() = default;

void UBlockBridge::Shutdown() {
  retry_timer_.Stop();
  ClosePort();
  registry_observation_.Reset();
  process_manager_observation_.Reset();
  loading_host_observation_.Reset();
  toolbar_observation_.Reset();
  profile_ = nullptr;
}

void UBlockBridge::AddObserver(Observer* observer) {
  observers_.AddObserver(observer);
}

void UBlockBridge::RemoveObserver(Observer* observer) {
  observers_.RemoveObserver(observer);
}

void UBlockBridge::Refresh() {
  if (!profile_) {
    return;
  }
  SyncChromiumState();
  if (snapshot_.enabled) {
    EnsureConnectedAndFetch();
  } else {
    ClosePort();
    NotifyObservers();
  }
}

void UBlockBridge::SyncChromiumState() {
  if (!profile_) {
    return;
  }
  if (!bundled_available_checked_) {
    bundled_available_checked_ = true;
    if (auto entry =
            FindBundledUBlockOriginInDir(ResolveBundledExtensionsDir())) {
      bundled_available_ = true;
      bundled_version_ = entry->version;
    }
  }
  snapshot_.bundled_available = bundled_available_;
  snapshot_.extension_id = kUBlockOriginExtensionId;

  extensions::ExtensionRegistry* registry =
      extensions::ExtensionRegistry::Get(profile_);
  const extensions::Extension* enabled_ext =
      registry
          ? registry->enabled_extensions().GetByID(kUBlockOriginExtensionId)
          : nullptr;
  const extensions::Extension* disabled_ext =
      registry
          ? registry->disabled_extensions().GetByID(kUBlockOriginExtensionId)
          : nullptr;
  const extensions::Extension* ext = enabled_ext ? enabled_ext : disabled_ext;

  snapshot_.installed = ext != nullptr;
  snapshot_.enabled = enabled_ext != nullptr;
  snapshot_.version = ext ? ext->VersionString() : bundled_version_;
  snapshot_.incognito_enabled =
      ext && extensions::util::IsIncognitoEnabled(kUBlockOriginExtensionId,
                                                   profile_);

  ToolbarActionsModel* toolbar = ToolbarActionsModel::Get(profile_);
  snapshot_.pinned_to_toolbar =
      enabled_ext && toolbar &&
      toolbar->IsActionPinned(kUBlockOriginExtensionId);

  if (enabled_ext) {
    ApplyInitialUBlockOriginDefaultsIfNeeded(profile_);
    if (state_ == ConnectionState::kNotInstalled ||
        state_ == ConnectionState::kDisabled) {
      state_ = ConnectionState::kStarting;
    }
  } else if (disabled_ext) {
    state_ = ConnectionState::kDisabled;
    snapshot_.ready = false;
  } else {
    state_ = ConnectionState::kNotInstalled;
    snapshot_.ready = false;
  }
}

void UBlockBridge::EnsureConnectedAndFetch() {
  if (!profile_ || !snapshot_.enabled) {
    return;
  }
  if (port_open_) {
    FetchAllState();
    return;
  }

  extensions::ProcessManager* pm = extensions::ProcessManager::Get(profile_);
  extensions::ExtensionHost* bg =
      pm ? pm->GetBackgroundHostForExtension(kUBlockOriginExtensionId)
         : nullptr;
  if (!bg || !bg->main_frame_host() || !bg->render_process_host() ||
      !bg->has_loaded_once()) {
    // However long that takes: a busy Mac can need many seconds. Without a
    // page yet, OnBackgroundHostCreated comes back here.
    loading_host_observation_.Reset();
    if (bg) {
      loading_host_observation_.Observe(bg);
    }
    state_ = ConnectionState::kStarting;
    snapshot_.ready = false;
    NotifyObservers();
    return;
  }
  loading_host_observation_.Reset();

  extensions::MessageService* message_service =
      extensions::MessageService::Get(profile_);
  if (!message_service) {
    return;
  }

  ++generation_;
  port_id_ = extensions::PortId(base::UnguessableToken::Create(),
                                /*port_number=*/1,
                                /*is_opener=*/true,
                                extensions::mojom::SerializationFormat::kJson);
  extensions::ChannelEndpoint source(
      profile_, bg->render_process_host()->GetID(),
      extensions::PortContext::ForFrame(bg->main_frame_host()->GetRoutingID()));
  auto opener_port = std::make_unique<BridgePort>(weak_factory_.GetWeakPtr(),
                                                  generation_, port_id_);

  port_open_ = true;
  state_ = ConnectionState::kStarting;
  message_service->OpenChannelToExtension(
      source, port_id_,
      extensions::MessagingEndpoint::ForExtension(kUBlockOriginExtensionId),
      std::move(opener_port), kUBlockOriginExtensionId,
      GURL(std::string("chrome-extension://") + kUBlockOriginExtensionId +
           "/settings.html"),
      extensions::mojom::ChannelType::kConnect,
      "tangent-settings-" + base::NumberToString(generation_));

  FetchAllState();
}

void UBlockBridge::ClosePort() {
  retry_timer_.Stop();
  watch_timer_.Stop();
  ForgetListUpdate();
  update_ended_.reset();
  pending_requests_.clear();
  reloading_filters_ = false;
  if (port_open_ && profile_) {
    if (auto* message_service = extensions::MessageService::Get(profile_)) {
      message_service->CloseChannel(port_id_, "");
    }
  }
  port_open_ = false;
  ++generation_;
  snapshot_.ready = false;
}

void UBlockBridge::ScheduleRetryConnect() {
  if (connect_retries_ >= kMaxConnectRetries || retry_timer_.IsRunning()) {
    return;
  }
  ++connect_retries_;
  retry_timer_.Start(
      FROM_HERE, base::Milliseconds(350),
      base::BindOnce(&UBlockBridge::Refresh, weak_factory_.GetWeakPtr()));
}

void UBlockBridge::SendRequest(const std::string& channel,
                               base::DictValue msg,
                               ResponseCallback callback) {
  if (!profile_ || !port_open_) {
    return;
  }
  extensions::MessageService* message_service =
      extensions::MessageService::Get(profile_);
  if (!message_service) {
    return;
  }
  const int msg_id = ++next_msg_id_;
  base::DictValue envelope;
  envelope.Set("channel", channel);
  envelope.Set("msgId", msg_id);
  envelope.Set("msg", std::move(msg));

  std::string payload;
  if (!base::JSONWriter::Write(envelope, &payload)) {
    return;
  }
  if (callback) {
    pending_requests_[msg_id] = std::move(callback);
  }
  message_service->PostMessage(
      port_id_,
      extensions::Message(std::move(payload), /*user_gesture=*/false,
                          /*from_privileged_context=*/true));
}

void UBlockBridge::FetchAllState() {
  if (!port_open_) {
    return;
  }

  base::DictValue user_settings_req;
  user_settings_req.Set("what", "userSettings");
  SendRequest(
      "dashboard", std::move(user_settings_req),
      base::BindOnce(
          [](base::WeakPtr<UBlockBridge> self, const base::Value& resp) {
            if (!self || !resp.is_dict()) {
              return;
            }
            ParseUBlockUserSettings(resp.GetDict(), &self->snapshot_);
            self->state_ = ConnectionState::kConnected;
            self->snapshot_.ready = true;
            self->connect_retries_ = 0;
            self->NotifyObservers();
          },
          weak_factory_.GetWeakPtr()));

  base::DictValue local_data_req;
  local_data_req.Set("what", "getLocalData");
  SendRequest(
      "dashboard", std::move(local_data_req),
      base::BindOnce(
          [](base::WeakPtr<UBlockBridge> self, const base::Value& resp) {
            if (!self || !resp.is_dict()) {
              return;
            }
            ParseUBlockLocalData(resp.GetDict(), &self->snapshot_);
            self->NotifyObservers();
          },
          weak_factory_.GetWeakPtr()));

  FetchLists(ListsRequest::kState);

  base::DictValue whitelist_req;
  whitelist_req.Set("what", "getWhitelist");
  SendRequest(
      "dashboard", std::move(whitelist_req),
      base::BindOnce(
          [](base::WeakPtr<UBlockBridge> self, const base::Value& resp) {
            if (!self || !resp.is_dict()) {
              return;
            }
            ParseUBlockWhitelist(resp.GetDict(), &self->snapshot_);
            self->NotifyObservers();
          },
          weak_factory_.GetWeakPtr()));
}

void UBlockBridge::OnPortMessage(uint64_t generation,
                                 const std::string& raw_json) {
  if (generation != generation_) {
    return;
  }
  std::optional<base::DictValue> parsed =
      base::JSONReader::ReadDict(raw_json, base::JSON_PARSE_RFC);
  if (!parsed) {
    return;
  }
  std::optional<int> msg_id = parsed->FindInt("msgId");
  if (!msg_id) {
    return;
  }
  auto it = pending_requests_.find(*msg_id);
  if (it == pending_requests_.end()) {
    return;
  }
  ResponseCallback cb = std::move(it->second);
  pending_requests_.erase(it);
  const base::Value* msg = parsed->Find("msg");
  if (cb) {
    if (msg) {
      std::move(cb).Run(*msg);
    } else {
      std::move(cb).Run(base::Value());
    }
  }
}

void UBlockBridge::OnPortDisconnected(uint64_t generation,
                                      const std::string& error) {
  if (generation != generation_) {
    return;
  }
  VLOG(1) << "Tangent UBlockBridge port disconnected: " << error;
  port_open_ = false;
  FailListUpdate();
  watch_timer_.Stop();
  update_ended_.reset();
  pending_requests_.clear();
  reloading_filters_ = false;
  snapshot_.ready = false;
  SyncChromiumState();
  if (snapshot_.enabled) {
    state_ = ConnectionState::kStarting;
    ScheduleRetryConnect();
  }
  NotifyObservers();
}

// static
base::TimeDelta& UBlockBridge::UpdateAnswerLimitForTesting() {
  static base::TimeDelta limit = base::Seconds(30);
  return limit;
}

void UBlockBridge::BeginListUpdate() {
  update_started_ = base::Time::Now();
  update_due_.reset();
  update_ended_.reset();
  update_acknowledged_ = false;
  snapshot_.is_updating = true;
  snapshot_.update_outcome = UBlockUpdateOutcome::kNone;
  update_limit_timer_.Start(FROM_HERE, kUpdateLimit, this,
                            &UBlockBridge::FailListUpdate);
}

void UBlockBridge::ForgetListUpdate() {
  update_poll_timer_.Stop();
  update_answer_timer_.Stop();
  update_limit_timer_.Stop();
  update_started_.reset();
  snapshot_.is_updating = false;
}

void UBlockBridge::FinishListUpdate(UBlockUpdateOutcome outcome) {
  ForgetListUpdate();
  snapshot_.update_outcome = outcome;
  snapshot_.update_finished = base::Time::Now();
  // The lists it did fetch may not be in the filters yet.
  WatchListsLater();
}

void UBlockBridge::FailListUpdate() {
  if (!update_started_) {
    return;
  }
  FinishListUpdate(UBlockUpdateOutcome::kFailed);
  NotifyObservers();
}

void UBlockBridge::ScheduleUpdatePoll() {
  update_poll_timer_.Start(FROM_HERE, kUpdatePollInterval, this,
                           &UBlockBridge::PollListUpdate);
}

void UBlockBridge::PollListUpdate() {
  update_answer_timer_.Start(FROM_HERE, UpdateAnswerLimitForTesting(), this,
                             &UBlockBridge::FailListUpdate);
  FetchLists(ListsRequest::kPoll);
}

void UBlockBridge::WatchLists() {
  watch_until_ = base::TimeTicks::Now() + kWatchLimit;
  Refresh();
}

void UBlockBridge::WatchListsLater() {
  watch_timer_.Start(FROM_HERE, kWatchInterval,
                     base::BindOnce(&UBlockBridge::FetchLists,
                                    base::Unretained(this),
                                    ListsRequest::kState));
}

void UBlockBridge::ReloadFilters() {
  reloading_filters_ = true;
  const base::Time built = ListsBuiltAt(snapshot_, base::Time::Now());
  base::DictValue request;
  request.Set("what", "reloadAllFilters");
  SendRequest("dashboard", std::move(request),
              base::BindOnce(
                  [](base::WeakPtr<UBlockBridge> self, base::Time built,
                     const base::Value&) {
                    if (!self) {
                      return;
                    }
                    self->reloading_filters_ = false;
                    self->filters_loaded_ = built;
                    if (self->update_started_ && self->update_acknowledged_) {
                      self->PollListUpdate();
                    } else {
                      self->FetchAllState();
                    }
                  },
                  weak_factory_.GetWeakPtr(), built));
}

void UBlockBridge::FetchLists(ListsRequest why) {
  base::DictValue request;
  request.Set("what", "getLists");
  SendRequest("dashboard", std::move(request),
              base::BindOnce(&UBlockBridge::OnLists,
                             weak_factory_.GetWeakPtr(), why));
}

void UBlockBridge::OnLists(ListsRequest why, const base::Value& response) {
  if (!response.is_dict()) {
    return;
  }
  const int net_filters = snapshot_.net_filter_count;
  const int cosmetic_filters = snapshot_.cosmetic_filter_count;
  const base::Time newest_list = NewestListWrite(snapshot_);
  // The parser takes uBO's own word for whether it is updating. While an
  // update is followed only a poll's answer decides that.
  ParseUBlockLists(response.GetDict(), &snapshot_);
  const bool ubo_updating = snapshot_.is_updating;
  const bool missing = FiltersMissAList(snapshot_, filters_loaded_);
  if (missing && !ubo_updating && !reloading_filters_ &&
      ListsAreStored(snapshot_, base::Time::Now())) {
    ReloadFilters();
  }
  // Until then uBO may be half through building them, or about to.
  if (net_filters > 0 && (missing || reloading_filters_ || ubo_updating)) {
    snapshot_.net_filter_count = net_filters;
    snapshot_.cosmetic_filter_count = cosmetic_filters;
  }
  state_ = ConnectionState::kConnected;
  snapshot_.ready = true;
  connect_retries_ = 0;

  if (update_started_ && why == ListsRequest::kPoll && update_acknowledged_) {
    update_answer_timer_.Stop();
    std::optional<UBlockUpdateOutcome> outcome;
    if (ubo_updating) {
      update_ended_.reset();
    } else {
      const base::TimeTicks now = base::TimeTicks::Now();
      if (!update_ended_) {
        update_ended_ = now;
      }
      outcome = SettledOutcomeOfListUpdate(
          snapshot_, *update_started_,
          update_due_.value_or(std::set<std::string>()),
          net::NetworkChangeNotifier::IsOffline(), now - *update_ended_,
          filters_loaded_);
    }
    if (outcome) {
      FinishListUpdate(*outcome);
    } else {
      snapshot_.is_updating = true;
      if (reloading_filters_) {
        // Its answer polls. Until then uBO counts filters half built.
        update_answer_timer_.Start(FROM_HERE, UpdateAnswerLimitForTesting(),
                                   this, &UBlockBridge::FailListUpdate);
      } else {
        ScheduleUpdatePoll();
      }
    }
  } else if (update_started_) {
    snapshot_.is_updating = true;
    if (!update_due_) {
      update_due_ = DueLists(snapshot_);
    }
  } else if (ubo_updating) {
    // Begun on uBO's own dashboard.
    BeginListUpdate();
    update_due_ = DueLists(snapshot_);
    update_acknowledged_ = true;
    ScheduleUpdatePoll();
  } else if (snapshot_.update_outcome == UBlockUpdateOutcome::kFailed &&
             NewestListWrite(snapshot_) > snapshot_.update_finished) {
    // uBO's own schedule has fetched lists since.
    snapshot_.update_outcome = UBlockUpdateOutcome::kNone;
  }

  const base::TimeTicks ticks = base::TimeTicks::Now();
  if (watch_until_ > ticks && NewestListWrite(snapshot_) > newest_list) {
    watch_until_ = ticks + kWatchLimit;
  }
  // An update and a reload ask again by themselves.
  if (!update_started_ && !reloading_filters_ &&
      (missing || (watch_until_ > ticks && !DueLists(snapshot_).empty()))) {
    WatchListsLater();
  }
  NotifyObservers();
}

void UBlockBridge::NotifyObservers() {
  for (Observer& observer : observers_) {
    observer.OnUBlockSnapshotChanged();
  }
}

bool UBlockBridge::HandleSettingAction(const std::string& key,
                                       const std::string& value) {
  if (!profile_ || !base::StartsWith(key, "adblock_")) {
    return false;
  }

  if (key == "adblock_refresh") {
    WatchLists();
    return true;
  }

  if (key == "adblock_enabled") {
    if (auto* registrar = extensions::ExtensionRegistrar::Get(profile_)) {
      if (ParseBoolString(value)) {
        registrar->EnableExtension(kUBlockOriginExtensionId);
      } else {
        registrar->DisableExtension(
            kUBlockOriginExtensionId,
            {extensions::disable_reason::DISABLE_USER_ACTION});
      }
    }
    Refresh();
    return true;
  }

  if (key == "adblock_incognito") {
    if (snapshot_.installed) {
      extensions::util::SetIsIncognitoEnabled(kUBlockOriginExtensionId,
                                              profile_, ParseBoolString(value));
    }
    Refresh();
    return true;
  }

  if (key == "adblock_pinned") {
    if (ToolbarActionsModel* toolbar = ToolbarActionsModel::Get(profile_);
        toolbar && toolbar->HasAction(kUBlockOriginExtensionId) &&
        !toolbar->IsActionForcePinned(kUBlockOriginExtensionId)) {
      const bool pin = ParseBoolString(value);
      if (toolbar->IsActionPinned(kUBlockOriginExtensionId) != pin) {
        toolbar->SetActionVisibility(kUBlockOriginExtensionId, pin);
      }
    }
    SyncChromiumState();
    NotifyObservers();
    return true;
  }

  if (!snapshot_.enabled) {
    return true;
  }
  if (!port_open_) {
    EnsureConnectedAndFetch();
    if (!port_open_) {
      return true;
    }
  }

  if (key == "adblock_user_setting") {
    std::optional<base::DictValue> parsed =
        base::JSONReader::ReadDict(value, base::JSON_PARSE_RFC);
    if (!parsed) {
      return true;
    }
    const std::string* name = parsed->FindString("name");
    const base::Value* setting_val = parsed->Find("value");
    if (!name || !setting_val || !IsAllowedUBlockUserSetting(*name)) {
      return true;
    }
    const std::string setting_name = *name;
    base::DictValue req;
    req.Set("what", "userSettings");
    req.Set("name", setting_name);
    req.Set("value", setting_val->Clone());
    const bool needs_reload = (setting_name == "parseAllABPHideFilters" ||
                               setting_name == "ignoreGenericCosmeticFilters");
    SendRequest(
        "dashboard", std::move(req),
        base::BindOnce(
            [](base::WeakPtr<UBlockBridge> self, bool reload,
               const base::Value&) {
              if (!self) {
                return;
              }
              if (reload) {
                self->ReloadFilters();
              } else {
                self->FetchAllState();
              }
            },
            weak_factory_.GetWeakPtr(), needs_reload));
    return true;
  }

  if (key == "adblock_toggle_filter_list") {
    std::optional<base::DictValue> parsed =
        base::JSONReader::ReadDict(value, base::JSON_PARSE_RFC);
    if (!parsed) {
      return true;
    }
    const std::string* list_key = parsed->FindString("key");
    std::optional<bool> enable = parsed->FindBool("enabled");
    if (!list_key || !enable.has_value()) {
      return true;
    }
    base::ListValue to_select;
    for (const std::string& selected_key : BuildUpdatedFilterListSelection(
             snapshot_.filter_lists, snapshot_.user_filters_enabled, *list_key,
             *enable)) {
      to_select.Append(selected_key);
    }
    base::DictValue req;
    req.Set("what", "applyFilterListSelection");
    req.Set("toSelect", std::move(to_select));
    SendRequest(
        "dashboard", std::move(req),
        base::BindOnce(
            [](base::WeakPtr<UBlockBridge> self, const base::Value&) {
              if (self) {
                self->ReloadFilters();
              }
            },
            weak_factory_.GetWeakPtr()));
    return true;
  }

  if (key == "adblock_import_filter_list") {
    std::string raw(base::TrimWhitespaceASCII(value, base::TRIM_ALL));
    GURL url(raw);
    if (!url.is_valid() || !url.SchemeIsHTTPOrHTTPS()) {
      return true;
    }
    base::DictValue req;
    req.Set("what", "applyFilterListSelection");
    req.Set("toImport", url.spec());
    SendRequest(
        "dashboard", std::move(req),
        base::BindOnce(
            [](base::WeakPtr<UBlockBridge> self, const base::Value&) {
              if (self) {
                self->ReloadFilters();
              }
            },
            weak_factory_.GetWeakPtr()));
    return true;
  }

  if (key == "adblock_remove_filter_list") {
    if (value.empty()) {
      return true;
    }
    base::ListValue to_remove;
    to_remove.Append(value);
    base::DictValue req;
    req.Set("what", "applyFilterListSelection");
    req.Set("toRemove", std::move(to_remove));
    SendRequest(
        "dashboard", std::move(req),
        base::BindOnce(
            [](base::WeakPtr<UBlockBridge> self, const base::Value&) {
              if (self) {
                self->ReloadFilters();
              }
            },
            weak_factory_.GetWeakPtr()));
    return true;
  }

  if (key == "adblock_update_lists") {
    if (update_started_) {
      return true;
    }
    BeginListUpdate();
    if (!port_open_) {
      FailListUpdate();
      return true;
    }
    update_answer_timer_.Start(FROM_HERE, UpdateAnswerLimitForTesting(), this,
                               &UBlockBridge::FailListUpdate);
    // Asked first, uBO says what is due before it fetches any of it.
    FetchLists(ListsRequest::kState);
    base::DictValue req;
    req.Set("what", "updateNow");
    SendRequest("dashboard", std::move(req),
                base::BindOnce(
                    [](base::WeakPtr<UBlockBridge> self, const base::Value&) {
                      if (self && self->update_started_) {
                        self->update_acknowledged_ = true;
                        self->update_answer_timer_.Stop();
                        self->ScheduleUpdatePoll();
                      }
                    },
                    weak_factory_.GetWeakPtr()));
    NotifyObservers();
    return true;
  }

  if (key == "adblock_add_trusted_site" ||
      key == "adblock_remove_trusted_site") {
    const bool add = (key == "adblock_add_trusted_site");
    std::vector<std::string> next =
        BuildUpdatedWhitelist(snapshot_.trusted_sites, value, add);
    base::DictValue req;
    req.Set("what", "setWhitelist");
    req.Set("whitelist", base::JoinString(next, "\n"));
    SendRequest(
        "dashboard", std::move(req),
        base::BindOnce(
            [](base::WeakPtr<UBlockBridge> self, const base::Value&) {
              if (self) {
                self->FetchAllState();
              }
            },
            weak_factory_.GetWeakPtr()));
    return true;
  }

  if (key == "adblock_reset_settings") {
    base::DictValue req;
    req.Set("what", "resetUserData");
    SendRequest("dashboard", std::move(req), ResponseCallback());
    return true;
  }

  return false;
}

void UBlockBridge::OnExtensionLoaded(content::BrowserContext*,
                                     const extensions::Extension* extension) {
  if (extension && extension->id() == kUBlockOriginExtensionId) {
    connect_retries_ = 0;
    Refresh();
  }
}

void UBlockBridge::OnExtensionUnloaded(content::BrowserContext*,
                                       const extensions::Extension* extension,
                                       extensions::UnloadedExtensionReason) {
  if (extension && extension->id() == kUBlockOriginExtensionId) {
    ClosePort();
    SyncChromiumState();
    NotifyObservers();
  }
}

void UBlockBridge::OnExtensionReady(content::BrowserContext*,
                                    const extensions::Extension* extension) {
  if (extension && extension->id() == kUBlockOriginExtensionId) {
    connect_retries_ = 0;
    Refresh();
  }
}

void UBlockBridge::OnExtensionInstalled(content::BrowserContext*,
                                        const extensions::Extension* extension,
                                        bool) {
  if (extension && extension->id() == kUBlockOriginExtensionId) {
    connect_retries_ = 0;
    Refresh();
  }
}

void UBlockBridge::OnExtensionUninstalled(
    content::BrowserContext*,
    const extensions::Extension* extension,
    extensions::UninstallReason) {
  if (extension && extension->id() == kUBlockOriginExtensionId) {
    ClosePort();
    SyncChromiumState();
    NotifyObservers();
  }
}

void UBlockBridge::OnBackgroundHostCreated(extensions::ExtensionHost* host) {
  if (host && host->extension_id() == kUBlockOriginExtensionId) {
    connect_retries_ = 0;
    retry_timer_.Start(
        FROM_HERE, base::Milliseconds(250),
        base::BindOnce(&UBlockBridge::Refresh, weak_factory_.GetWeakPtr()));
  }
}

void UBlockBridge::OnBackgroundHostClose(
    const extensions::ExtensionId& extension_id) {
  if (extension_id == kUBlockOriginExtensionId) {
    FailListUpdate();
    ClosePort();
    SyncChromiumState();
    NotifyObservers();
  }
}

void UBlockBridge::OnExtensionHostDestroyed(extensions::ExtensionHost*) {
  loading_host_observation_.Reset();
}

void UBlockBridge::OnExtensionHostDidStopFirstLoad(
    const extensions::ExtensionHost*) {
  // Not from inside the host's own notification.
  retry_timer_.Start(
      FROM_HERE, base::TimeDelta(),
      base::BindOnce(&UBlockBridge::Refresh, weak_factory_.GetWeakPtr()));
}

void UBlockBridge::OnToolbarActionAdded(
    const ToolbarActionsModel::ActionId& id) {
  if (id == kUBlockOriginExtensionId) {
    SyncChromiumState();
    NotifyObservers();
  }
}

void UBlockBridge::OnToolbarActionRemoved(
    const ToolbarActionsModel::ActionId& id) {
  if (id == kUBlockOriginExtensionId) {
    SyncChromiumState();
    NotifyObservers();
  }
}

void UBlockBridge::OnToolbarActionUpdated(
    const ToolbarActionsModel::ActionId&) {}

void UBlockBridge::OnToolbarModelInitialized() {
  SyncChromiumState();
  NotifyObservers();
}

void UBlockBridge::OnToolbarPinnedActionsChanged() {
  SyncChromiumState();
  NotifyObservers();
}

void UBlockBridge::OnToolbarActionsModelShutdown() {
  toolbar_observation_.Reset();
}

}  // namespace tangent
