// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/preference_recorder.h"

#include <algorithm>
#include <cmath>
#include <utility>

#include "base/base64.h"
#include "base/containers/fixed_flat_set.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/no_destructor.h"
#include "base/strings/string_split.h"
#include "chrome/browser/extensions/sync/extension_sync_service.h"
#include "chrome/browser/prefs/chrome_pref_service_factory.h"
#include "chrome/browser/sync/prefs/chrome_syncable_prefs_database.h"
#include "chrome/browser/ui/zoom/chrome_zoom_level_prefs.h"
#include "chrome/common/pref_names.h"
#include "components/content_settings/core/browser/content_settings_utils.h"
#include "components/content_settings/core/browser/host_content_settings_map.h"
#include "components/content_settings/core/browser/permission_settings_registry.h"
#include "components/prefs/pref_registry_simple.h"
#include "components/prefs/pref_service.h"
#include "components/prefs/scoped_user_pref_update.h"
#include "components/sync/base/client_tag_hash.h"
#include "components/sync/base/deletion_origin.h"
#include "components/sync/model/client_tag_based_data_type_processor.h"
#include "components/sync/model/metadata_batch.h"
#include "components/sync/model/mutable_data_batch.h"
#include "components/sync/model/sync_metadata_store.h"
#include "components/sync/model/sync_metadata_store_change_list.h"
#include "components/sync/protocol/entity_metadata.pb.h"
#include "components/translate/core/browser/translate_pref_names.h"
#include "components/translate/core/browser/translate_prefs.h"
#include "services/preferences/public/mojom/preferences.mojom.h"
#include "tangent/browser/webkit/tangent_content_engine_core.h"
#include "tangent/common/tangent_privacy_prefs.h"
#include "third_party/blink/public/common/page/page_zoom.h"
#include "url/gurl.h"

namespace tangent {
namespace {

using content_settings::PermissionSettingsRegistry;
using translate::prefs::kPrefNeverPromptSitesWithTime;
using webkit::kWebKitOriginsPref;

constexpr char kDefault[] =
    "x";  // ChromeZoomLevelPrefs encodes the empty relative path.
constexpr char kDefaultSearch[] = "default_search_provider.guid";
constexpr char kZoom[] = "setting\nzoom";
constexpr char kState[] = "state";
constexpr char kEntities[] = "entities";
constexpr char kExtensions[] = "extensions.settings";
constexpr char kSites[] = "extension-sites\n";
constexpr char kKept[] = "kept";

bool Protected(std::string_view path) {
  using Level = prefs::mojom::TrackedPreferenceMetadata::EnforcementLevel;
  static const base::NoDestructor<std::set<std::string, std::less<>>> paths([] {
    std::set<std::string, std::less<>> result;
    for (const auto& item : chrome_prefs::GetProfileTrackingConfiguration()) {
      if (item->enforcement_level > Level::NO_ENFORCEMENT)
        result.insert(item->name);
    }
    return result;
  }());
  return paths->contains(path);
}

bool Host(std::string_view host) {
  if (host.empty() ||
      host.find_first_of("/\\\n\r?#@") != std::string_view::npos)
    return false;
  GURL url("https://" + std::string(host));
  return url.is_valid() && url.GetHost() == host;
}

bool Portable(const ContentSettingsPattern& pattern) {
  return pattern.IsValid() && pattern.GetScheme() != "file" &&
         pattern.ToString().find('\n') == std::string::npos;
}

std::optional<int> Percent(double level) {
  double percent = blink::ZoomLevelToZoomFactor(level) * 100;
  if (!std::isfinite(percent) || percent < 24.5 || percent >= 500.5)
    return std::nullopt;
  return static_cast<int>(std::lround(percent));
}

std::unique_ptr<syncer::EntityData> Entity(const std::string& name,
                                           const std::string& json) {
  auto data = std::make_unique<syncer::EntityData>();
  data->name = name;
  auto* pref = data->specifics.mutable_preference();
  pref->set_name(name);
  pref->set_value(json);
  return data;
}

template <typename Message>
bool Decode(const base::Value* value, Message& message) {
  std::string bytes;
  return value && value->is_string() &&
         base::Base64Decode(value->GetString(), &bytes) && !bytes.empty() &&
         message.ParseFromString(bytes);
}

// All transfers in one processor call target one mutable preference.
class Metadata final : public syncer::SyncMetadataStore {
 public:
  explicit Metadata(base::DictValue& dict) : dict_(dict) {}
  bool UpdateEntityMetadata(syncer::DataType,
                            const std::string& key,
                            const sync_pb::EntityMetadata& data) override {
    dict_->EnsureDict(kEntities)->Set(
        key, base::Base64Encode(data.SerializeAsString()));
    return true;
  }
  bool ClearEntityMetadata(syncer::DataType, const std::string& key) override {
    dict_->EnsureDict(kEntities)->Remove(key);
    return true;
  }
  bool UpdateDataTypeState(syncer::DataType,
                           const sync_pb::DataTypeState& state) override {
    dict_->Set(kState, base::Base64Encode(state.SerializeAsString()));
    return true;
  }
  bool ClearDataTypeState(syncer::DataType) override {
    dict_->Remove(kState);
    return true;
  }

 private:
  const raw_ref<base::DictValue> dict_;
};

}  // namespace

const char* PreferenceRecorder::MetadataPath(Store store) {
  return store == kSecure ? "tangent.secure_preference_sync"
                          : "tangent.preference_sync";
}

void PreferenceRecorder::RegisterPrefs(PrefRegistrySimple& registry) {
  registry.RegisterDictionaryPref(MetadataPath(kPreferences));
  registry.RegisterDictionaryPref(MetadataPath(kSecure));
}

bool PreferenceRecorder::IsSetting(std::string_view path) {
  static constexpr auto extra = base::MakeFixedFlatSet<std::string_view>(
      {kDefaultSearch, "extensions.pinned_extensions",
       "spellcheck.dictionaries", prefs::kCurrentThemeID,
       prefs::kAutogeneratedThemeColor, prefs::kBrowserColorScheme,
       prefs::kUserColor, prefs::kBrowserColorVariant,
       prefs::kGrayscaleThemeEnabled, prefs::kBrowserFollowsSystemThemeColors,
       privacy::kFingerprintingProtectionPref,
       privacy::kStripTrackingParamsPref,
       privacy::kWebKitContentBlockingPref});
  if (extra.contains(path))
    return true;
  static const base::NoDestructor<ChromeSyncablePrefsDatabase> database;
  if (!database->IsPreferenceSyncable(path))
    return false;
  // Other owners, device and account bookkeeping, and derived values (including
  // policy-forced languages) are not portable user choices.
  static constexpr auto excluded = base::MakeFixedFlatSet<std::string_view>(
      {"zoom",
       kPrefNeverPromptSitesWithTime,
       "intl.accept_languages",
       "autofill.has_seen_iban",
       "autofill.last_version_deduped",
       "autofill.ai_last_version_deduped",
       "autofill.name_and_email_profile_signature",
       "autofill.name_and_email_profile_not_selected_counter",
       "autofill.was_name_and_email_profile_used",
       "autofill.has_seen_bnpl",
       "autofill.home_metadata",
       "autofill.work_metadata",
       "autofill.amount_extraction_ai_terms_seen",
       "autofill.wallet_reminder_notice_shown",
       "autofill.gmail_otp_filling.enabled",
       "autofill.gmail_otp_filling.activation_dismissal_timestamp",
       "autofill.autofill_ai.private_inference_opt_in_status",
       "facilitated_payments.a2a_triggered_once",
       "browser.last_clear_browsing_data_time",
       "price_tracking.email_notifications_enabled",
       "profile.was_auto_sign_in_first_run_experience_shown",
       "safebrowsing.aesb_update_time_windows_epoch_micros",
       "safebrowsing.no_protection_disabled_timestamp",
       "safebrowsing.no_protection_reminder_last_shown",
       "safebrowsing.no_protection_reminder_count",
       "safebrowsing.pre_no_protection_state",
       "safebrowsing.no_protection_reminder_dismissed",
       "tabgroup.sync_enabled",
       "contextual_search.drive_consent_state",
       "hats.survey_metadata",
       "profile.managed.approved_extensions",
       "browser.allow_javascript_apple_events",
       "net.network_qualities",
       "https_first_mode_incognito_enabled",
       "performance_tuning.tab_discarding.exceptions_with_time",
       "settings.a11y.read_anything.omnibox_chip_ignored_count",
       "translate_force_trigger_on_english_count_for_backoff_1",
       "translate_accepted_count",
       "translate_auto_always_count",
       "translate_auto_never_count",
       "translate_denied_count_for_language"});
  return !excluded.contains(path) &&
         !path.starts_with("profile.content_settings.") &&
         !path.starts_with("profile.default_content_setting_values.") &&
         !path.starts_with("sync.") && !path.starts_with("cross_device.") &&
         !path.starts_with("custom_links_mobile.") &&
         !path.starts_with("promos.ios_") &&
         !(path.starts_with("toolbar.") && path.contains("migration"));
}

PreferenceRecorder::PreferenceRecorder(Store store,
                                       PrefService& service,
                                       HostContentSettingsMap& permissions,
                                       ChromeZoomLevelPrefs& defaults,
                                       content::HostZoomMap& zoom,
                                       translate::TranslatePrefs& translate,
                                       ExtensionSyncService* extensions)
    : DataTypeSyncBridge(
          std::make_unique<syncer::ClientTagBasedDataTypeProcessor>(
              syncer::PREFERENCES,
              base::DoNothing())),
      store_(store),
      prefs_(service),
      permissions_(permissions),
      defaults_(defaults),
      zoom_(zoom),
      translate_(translate),
      extensions_(extensions) {
  if (permissions.IsOffTheRecord() || service.ReadOnly()) {
    change_processor()->ReportError(
        {FROM_HERE, syncer::ModelError::Type::kPrefModelsNotAssociated});
    return;
  }
  registrar_.Init(&service);
  service.IteratePreferenceValues(base::BindRepeating(
      [](PreferenceRecorder* self, const std::string& path,
         const base::Value&) {
        if (IsSetting(path))
          self->Watch(path);
      },
      base::Unretained(this)));
  Watch(prefs::kPartitionDefaultZoomLevel);
  Watch(prefs::kPartitionPerHostZoomLevels);
  Watch(kPrefNeverPromptSitesWithTime);
  Watch(kWebKitOriginsPref);
  if (store == kSecure && extensions_) {
    Watch(kExtensions);
    sites_ready_ = extensions_->OnSitesReady(base::BindRepeating(
        &PreferenceRecorder::SitesReady, base::Unretained(this)));
  }
  for (auto* permission : *PermissionSettingsRegistry::GetInstance()) {
    const auto* info = permission->website_settings_info();
    for (const auto& path :
         {info->pref_name(), info->default_value_pref_name()}) {
      permissions_by_path_.emplace(path, info->type());
      Watch(path);
    }
  }
  auto batch = Load();
  if (!batch) {
    ScopedDictPrefUpdate metadata(service, MetadataPath(store_));
    metadata->Remove(kState);
    metadata->Remove(kEntities);
    batch = std::make_unique<syncer::MetadataBatch>();
  }
  change_processor()->ModelReadyToSync(std::move(batch));
  if (const auto* kept =
          service.GetDict(MetadataPath(store_)).FindDict(kKept)) {
    auto retry = kept->Clone();
    ScopedDictPrefUpdate metadata(service, MetadataPath(store_));
    for (auto [name, value] : retry) {
      if (value.is_string() && metadata->FindDict(kKept)->contains(name))
        Apply(name, &value.GetString(), metadata.Get());
    }
  }
}
PreferenceRecorder::~PreferenceRecorder() = default;

void PreferenceRecorder::Watch(const std::string& path) {
  if (Protected(path) != (store_ == kSecure) || !prefs_->FindPreference(path))
    return;
  rows_.emplace(path, Read(path));
  registrar_.Add(path, base::BindRepeating(&PreferenceRecorder::Changed,
                                           base::Unretained(this)));
}

PreferenceRecorder::Entries PreferenceRecorder::Read(
    const std::string& path) const {
  Entries rows;
  if (path == kExtensions) {
    for (auto [id, sites] : extensions_->GetExtensionSites())
      rows.emplace(kSites + std::string(id), std::move(sites));
    return rows;
  }
  const auto* user = prefs_->GetUserPrefValue(path);
  if (!user)
    return rows;
  // TemplateURLService also writes an empty user string when the selected
  // engine is removed. Both that and ClearPref mean no selection.
  if (path == kDefaultSearch && user->GetString().empty())
    return rows;
  if (path == prefs::kPartitionDefaultZoomLevel) {
    if (auto level = user->GetDict().FindDouble(kDefault)) {
      if (auto percent = Percent(*level))
        rows.emplace(kZoom, *percent);
    }
  } else if (path == prefs::kPartitionPerHostZoomLevels) {
    if (auto* hosts = user->GetDict().FindDict(kDefault)) {
      for (auto [host, value] : *hosts) {
        auto level = value.is_dict() ? value.GetDict().FindDouble("zoom_level")
                                     : value.GetIfDouble();
        if (level && Host(host)) {
          if (auto percent = Percent(*level))
            rows.emplace("site-setting\nzoom\n" + host, *percent);
        }
      }
    }
  } else if (path == kPrefNeverPromptSitesWithTime) {
    for (auto [host, value] : user->GetDict()) {
      if (Host(host))
        rows.emplace("site-setting\ntranslate\n" + host, "never");
    }
  } else if (path == kWebKitOriginsPref) {
    for (const auto& origin : user->GetList()) {
      if (!origin.is_string())
        continue;
      GURL url(origin.GetString());
      if (webkit::RememberableOrigin(url) == origin.GetString())
        rows.emplace("site-setting\nengine\n" + url.GetHost() +
                         (url.has_port() ? ":" + url.GetPort() : ""),
                     "webkit");
    }
  } else if (auto it = permissions_by_path_.find(path);
             it != permissions_by_path_.end()) {
    const auto* permission =
        PermissionSettingsRegistry::GetInstance()->Get(it->second);
    const auto* info = permission->website_settings_info();
    auto add = [&](const ContentSettingsPattern& a,
                   const ContentSettingsPattern& b, const base::Value& raw) {
      auto parsed = permission->delegate().FromValue(raw);
      if (!parsed || !permission->delegate().IsValid(*parsed) || !Portable(a) ||
          !Portable(b))
        return;
      // Geolocation with options is one decision with two independent
      // accuracies. Preserve Chromium's dictionary as a single state string.
      auto state = raw.is_dict()
                       ? base::WriteJson(raw)
                       : std::optional(content_settings::ContentSettingToString(
                             std::get<ContentSetting>(*parsed)));
      if (state)
        rows.emplace("permission\n" + info->name() + "\n" + a.ToString() +
                         "\n" + b.ToString(),
                     base::DictValue().Set("state", *state));
    };
    if (path == info->default_value_pref_name()) {
      add(ContentSettingsPattern::Wildcard(),
          ContentSettingsPattern::Wildcard(), *user);
    } else {
      for (auto [patterns, value] : user->GetDict()) {
        const auto* rule = value.GetIfDict();
        if (!rule || rule->contains("expiration") ||
            rule->contains("lifetime") ||
            rule->FindInt("model").value_or(0) != 0 ||
            rule->FindBool("decided_by_related_website_sets").value_or(false))
          continue;
        if (auto* setting = rule->Find("setting")) {
          auto [a, b] = content_settings::ParsePatternString(patterns);
          add(a, b, *setting);
        }
      }
    }
  } else {
    rows.emplace("setting\n" + path, user->Clone());
  }
  return rows;
}

std::string PreferenceRecorder::Path(const std::string& name) const {
  if (name == kZoom)
    return prefs::kPartitionDefaultZoomLevel;
  auto parts = base::SplitString(name, "\n", base::KEEP_WHITESPACE,
                                 base::SPLIT_WANT_ALL);
  if (parts.size() == 2 && parts[0] == "extension-sites")
    return kExtensions;
  if (parts.size() == 2 && parts[0] == "setting" && IsSetting(parts[1]))
    return parts[1];
  if (parts.size() == 3 && parts[0] == "site-setting") {
    if (parts[1] == "zoom")
      return prefs::kPartitionPerHostZoomLevels;
    if (parts[1] == "engine")
      return kWebKitOriginsPref;
    if (parts[1] == "translate")
      return kPrefNeverPromptSitesWithTime;
  }
  if (parts.size() == 4 && parts[0] == "permission") {
    auto* info =
        content_settings::WebsiteSettingsRegistry::GetInstance()->GetByName(
            parts[1]);
    if (info && PermissionSettingsRegistry::GetInstance()->Get(info->type()))
      return parts[2] == "*" && parts[3] == "*"
                 ? info->default_value_pref_name()
                 : info->pref_name();
  }
  return {};
}

const base::Value* PreferenceRecorder::Find(const std::string& name) const {
  auto source = rows_.find(Path(name));
  if (source == rows_.end())
    return nullptr;
  auto it = source->second.find(name);
  return it == source->second.end() ? nullptr : &it->second;
}

void PreferenceRecorder::Set(const std::string& name,
                             const base::Value* value) {
  const auto path = Path(name);
  // Never let an x-chromium name select an arbitrary registered preference.
  if (!rows_.contains(path))
    return;
  auto parts = base::SplitString(name, "\n", base::KEEP_WHITESPACE,
                                 base::SPLIT_WANT_ALL);
  if (path == kExtensions) {
    if (value && !value->is_list())
      return;
    base::ListValue empty;
    extensions_->SetExtensionSites(parts[1], value ? value->GetList() : empty);
    rows_[path] = Read(path);
    return;
  }
  if (name == kZoom || path == prefs::kPartitionPerHostZoomLevels) {
    if (value &&
        (!value->is_int() || value->GetInt() < 25 || value->GetInt() > 500))
      return;
    if (name == kZoom) {
      // Resetting first drives the live map to 100%, then removes just the
      // default partition's explicit choice. Both writes notify inline.
      if (!value)
        expected_.emplace(100);
      defaults_->SetDefaultZoomLevelPref(
          value ? blink::ZoomFactorToZoomLevel(value->GetInt() / 100.0) : 0.0);
      if (!value && !change_processor()->IsEntityUnsynced(name)) {
        expected_.reset();
        ScopedDictPrefUpdate update(*prefs_, path);
        update->Remove(kDefault);
      }
    } else if (Host(parts[2])) {
      const double level =
          value ? blink::ZoomFactorToZoomLevel(value->GetInt() / 100.0)
                : zoom_->GetDefaultZoomLevel();
      if (blink::ZoomValuesEqual(level, zoom_->GetDefaultZoomLevel()))
        expected_.reset();
      zoom_->SetZoomLevelForHost(parts[2], level);
    }
  } else if (path == kPrefNeverPromptSitesWithTime) {
    if (!Host(parts[2]))
      return;
    if (!value)
      translate_->RemoveSiteFromNeverPromptList(parts[2]);
    else if (*value == "never")
      translate_->AddSiteToNeverPromptList(parts[2]);
  } else if (path == kWebKitOriginsPref) {
    std::string origin = "https://" + parts[2];
    GURL url(origin);
    if (webkit::RememberableOrigin(url) != origin ||
        (value && *value != "webkit" && *value != "chromium"))
      return;
    const bool remember = value && *value == "webkit";
    if (!remember)
      expected_.reset();
    auto candidate = prefs_->GetUserPrefValue(path)
                         ? prefs_->GetUserPrefValue(path)->GetList().Clone()
                         : base::ListValue();
    if (webkit::SetOriginRemembered(candidate, url, remember) ==
        webkit::RememberResult::kChanged)
      prefs_->SetList(path, std::move(candidate));
  } else if (auto it = permissions_by_path_.find(path);
             it != permissions_by_path_.end()) {
    auto a = ContentSettingsPattern::FromString(parts[2]);
    auto b = ContentSettingsPattern::FromString(parts[3]);
    auto* info = PermissionSettingsRegistry::GetInstance()->Get(it->second);
    if (!Portable(a) || !Portable(b) || a.ToString() != parts[2] ||
        b.ToString() != parts[3] ||
        (parts[3] != "*" &&
         !info->website_settings_info()->SupportsSecondaryPattern()))
      return;
    std::optional<PermissionSetting> setting;
    if (value) {
      auto* state =
          value->is_dict() ? value->GetDict().FindString("state") : nullptr;
      if (!state)
        return;
      if (it->second == ContentSettingsType::GEOLOCATION_WITH_OPTIONS) {
        auto raw = base::JSONReader::Read(*state, base::JSON_PARSE_RFC);
        if (raw)
          setting = info->delegate().FromValue(*raw);
      } else {
        ContentSetting parsed;
        if (content_settings::ContentSettingFromString(*state, &parsed))
          setting = parsed;
      }
      if (!setting || !info->delegate().IsValid(*setting) ||
          (parts[2] == "*" && parts[3] == "*" &&
           !info->delegate().IsDefaultSettingValid(*setting)))
        return;
    }
    if (parts[2] == "*" && parts[3] == "*" && setting &&
        *setting == info->GetInitialDefaultSetting())
      expected_.reset();
    permissions_->SetPermissionSettingCustomScope(a, b, it->second, setting);
  } else if (!value) {
    prefs_->ClearPref(path);
  } else if (value->type() == prefs_->FindPreference(path)->GetType()) {
    prefs_->Set(path, *value);
  }
}

void PreferenceRecorder::SitesReady(const std::string& id) {
  const std::string name = kSites + id;
  const auto* kept = prefs_->GetDict(MetadataPath(store_)).FindDict(kKept);
  if (const auto* json = kept ? kept->FindString(name) : nullptr) {
    auto retry = *json;
    ScopedDictPrefUpdate metadata(*prefs_, MetadataPath(store_));
    Apply(name, &retry, metadata.Get());
  }
  Changed(kExtensions);
}

void PreferenceRecorder::Changed(const std::string& path) {
  auto& current = rows_.at(path);
  auto old = std::exchange(current, Read(path));
  auto changes = CreateMetadataChangeList();
  std::set<std::string> edited;
  auto record = [&](const std::string& name, const base::Value* value) {
    // Compare the actual postcondition, not the lifetime of a batch. A
    // reentrant setter for a different value is still a local change.
    // Replacing a list can revoke and then grant several permissions.
    // Each intermediate notification still reports edits to other IDs.
    if (path == kExtensions && name == applying_)
      return;
    if (name == applying_ && ((!value && !expected_) ||
                              (value && expected_ && *value == *expected_)))
      return;
    edited.insert(name);
    if (!change_processor()->IsTrackingMetadata() ||
        change_processor()->GetError())
      return;
    if (!value) {
      change_processor()->Delete(name, syncer::DeletionOrigin::Unspecified(),
                                 changes.get());
      return;
    }
    auto json = base::WriteJson(*value);
    if (!json) {
      change_processor()->ReportError(
          {FROM_HERE, syncer::ModelError::Type::kPrefFailedToDeserializeValue});
      return;
    }
    change_processor()->Put(name, Entity(name, *json), changes.get());
  };
  for (const auto& [name, value] : current) {
    auto it = old.find(name);
    if (it == old.end() || it->second != value)
      record(name, &value);
  }
  for (const auto& [name, value] : old) {
    if (!current.contains(name))
      record(name, nullptr);
  }
  if (edited.empty())
    return;
  ScopedDictPrefUpdate update(*prefs_, MetadataPath(store_));
  if (auto* kept = update->FindDict(kKept)) {
    for (const auto& name : edited)
      kept->Remove(name);
  }
  if (change_processor()->GetError()) {
    changes->DropAllChanges();
    update->Remove(kState);
    return;
  }
  Metadata metadata(update.Get());
  syncer::SyncMetadataStoreChangeList store(
      &metadata, syncer::PREFERENCES,
      base::BindRepeating(&syncer::DataTypeLocalChangeProcessor::ReportError,
                          change_processor()->GetWeakPtr()));
  changes->TransferChangesTo(&store);
}

void PreferenceRecorder::Apply(const std::string& name,
                               const std::string* json,
                               base::DictValue& metadata) {
  auto value =
      json ? base::JSONReader::Read(*json, base::JSON_PARSE_RFC) : std::nullopt;
  if (!json || value) {
    applying_ = name;
    expected_ = value ? std::make_optional(value->Clone()) : std::nullopt;
    Set(name, value ? &*value : nullptr);
    expected_.reset();
    applying_.clear();
  }
  auto* actual = Find(name);
  if (json && (!actual || !value || *actual != *value) &&
      !change_processor()->IsEntityUnsynced(name)) {
    metadata.EnsureDict(kKept)->Set(name, *json);
  } else if (auto* kept = metadata.FindDict(kKept)) {
    kept->Remove(name);
  }
}

std::unique_ptr<syncer::MetadataBatch> PreferenceRecorder::Load() const {
  auto batch = std::make_unique<syncer::MetadataBatch>();
  const auto& dict = prefs_->GetDict(MetadataPath(store_));
  sync_pb::DataTypeState state;
  if (!Decode(dict.Find(kState), state))
    return nullptr;
  batch->SetDataTypeState(state);
  const auto* kept = dict.FindDict(kKept);
  if (const auto* entities = dict.FindDict(kEntities)) {
    for (auto [name, value] : *entities) {
      auto data = std::make_unique<sync_pb::EntityMetadata>();
      if (!Decode(&value, *data) ||
          data->client_tag_hash() !=
              syncer::ClientTagHash::FromUnhashed(syncer::PREFERENCES, name)
                  .value() ||
          data->sequence_number() < data->acked_sequence_number())
        return nullptr;
      const bool present = Find(name) || (kept && kept->FindString(name));
      if (data->is_deleted() ? (present || data->sequence_number() ==
                                               data->acked_sequence_number())
                             : !present)
        return nullptr;
      batch->AddMetadata(name, std::move(data));
    }
  }
  return batch;
}

PreferenceRecorder::Error PreferenceRecorder::MergeFullSyncData(
    Changes changes,
    syncer::EntityChangeList incoming) {
  auto batch = GetAllDataForDebugging();
  if (!batch) {
    changes->DropAllChanges();
    return change_processor()->GetError();
  }
  while (batch->HasNext()) {
    auto [name, data] = batch->Next();
    change_processor()->Put(name, std::move(data), changes.get());
  }
  return ApplyIncrementalSyncChanges(std::move(changes), std::move(incoming));
}

PreferenceRecorder::Error PreferenceRecorder::ApplyIncrementalSyncChanges(
    Changes changes,
    syncer::EntityChangeList incoming) {
  ScopedDictPrefUpdate update(*prefs_, MetadataPath(store_));
  Metadata metadata(update.Get());
  syncer::SyncMetadataStoreChangeList store(
      &metadata, syncer::PREFERENCES,
      base::BindRepeating(&syncer::DataTypeLocalChangeProcessor::ReportError,
                          change_processor()->GetWeakPtr()));
  changes->TransferChangesTo(&store);
  // A per-host override equal to the current default is removed by
  // HostZoomMap. Install the batch's new default before evaluating any host.
  std::stable_partition(
      incoming.begin(), incoming.end(),
      [](const auto& change) { return change->storage_key() == kZoom; });
  for (const auto& change : incoming) {
    const auto& key = change->storage_key();
    if (!change_processor()->IsEntityUnsynced(key))
      Apply(key,
            change->type() == syncer::EntityChange::ACTION_DELETE
                ? nullptr
                : &change->data().specifics.preference().value(),
            update.Get());
  }
  return change_processor()->GetError();
}

std::unique_ptr<syncer::DataBatch> PreferenceRecorder::GetDataForCommit(
    StorageKeyList keys) {
  auto batch = std::make_unique<syncer::MutableDataBatch>();
  const auto* kept = prefs_->GetDict(MetadataPath(store_)).FindDict(kKept);
  for (const auto& name : keys) {
    if (const auto* json = kept ? kept->FindString(name) : nullptr) {
      batch->Put(name, Entity(name, *json));
      continue;
    }
    auto* value = Find(name);
    auto json = value ? base::WriteJson(*value) : std::nullopt;
    if (!json) {
      change_processor()->ReportError(
          {FROM_HERE, syncer::ModelError::Type::kPrefFailedToDeserializeValue});
      return nullptr;
    }
    batch->Put(name, Entity(name, *json));
  }
  return batch;
}

std::unique_ptr<syncer::DataBatch>
PreferenceRecorder::GetAllDataForDebugging() {
  StorageKeyList keys;
  for (const auto& [path, rows] : rows_) {
    for (const auto& [name, value] : rows)
      keys.push_back(name);
  }
  if (auto* kept = prefs_->GetDict(MetadataPath(store_)).FindDict(kKept)) {
    for (auto [name, value] : *kept) {
      if (!Find(name) && value.is_string())
        keys.push_back(name);
    }
  }
  return GetDataForCommit(std::move(keys));
}

std::string PreferenceRecorder::GetStorageKey(
    const syncer::EntityData& data) const {
  return data.specifics.preference().name();
}
std::string PreferenceRecorder::GetClientTag(
    const syncer::EntityData& data) const {
  return GetStorageKey(data);
}
bool PreferenceRecorder::IsEntityDataValid(
    const syncer::EntityData& data) const {
  return !GetStorageKey(data).empty() &&
         data.specifics.preference().has_value();
}
sync_pb::EntitySpecifics
PreferenceRecorder::TrimAllSupportedFieldsFromRemoteSpecifics(
    const sync_pb::EntitySpecifics&) const {
  return {};
}

}  // namespace tangent
