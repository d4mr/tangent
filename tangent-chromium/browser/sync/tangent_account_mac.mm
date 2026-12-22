// Copyright 2026 The Tangent Authors
#import "tangent/browser/sync/tangent_account_mac.h"

#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>
#import <Security/Security.h>

#include <algorithm>
#include <functional>
#include <map>
#include <set>
#include <utility>
#include <vector>

#include "base/callback_list.h"
#include "base/command_line.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/process/process.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/sys_string_conversions.h"
#include "base/task/bind_post_task.h"
#include "base/task/thread_pool.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/device_reauth/chrome_device_authenticator_factory.h"
#include "chrome/browser/first_run/upgrade_util.h"
#include "chrome/browser/lifetime/browser_shutdown.h"
#include "chrome/browser/lifetime/termination_notification.h"
#include "chrome/browser/profiles/delete_profile_helper.h"
#include "chrome/browser/profiles/keep_alive/profile_keep_alive_types.h"
#include "chrome/browser/profiles/keep_alive/scoped_profile_keep_alive.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_attributes_entry.h"
#include "chrome/browser/profiles/profile_attributes_storage.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/profiles/profile_metrics.h"
#include "chrome/browser/sessions/session_restore.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/webdata_services/web_data_service_factory.h"
#include "chrome/common/chrome_switches.h"
#include "components/autofill/core/browser/webdata/autofill_webdata_service.h"
#include "components/autofill/core/common/autofill_prefs.h"
#include "components/device_reauth/device_authenticator.h"
#include "components/keyed_service/core/service_access_type.h"
#include "components/prefs/pref_change_registrar.h"
#include "components/prefs/pref_service.h"
#include "components/sync/base/command_line_switches.h"
#include "components/sync/base/pref_names.h"
#include "components/sync/service/sync_prefs.h"
#include "content/public/browser/web_contents.h"
#include "net/base/network_change_notifier.h"
#include "tangent/browser/profile_directory.h"
#include "tangent/browser/archive/tab_archive.h"
#include "tangent/browser/sync/account_requests_mac.h"
#include "tangent/browser/sync/archive_reporter.h"
#include "tangent/browser/sync/data_removal_mac.h"
#include "tangent/browser/sync/history_recorder.h"
#include "tangent/browser/sync/payment_recorder.h"
#include "tangent/browser/sync/preference_recorder.h"
#include "tangent/browser/sync/profile_recorder.h"
#include "tangent/browser/sync/space_recorder.h"
#include "tangent/browser/sync/store_sync.h"
#include "tangent/browser/sync/tab_reporter.h"
#include "chrome/browser/content_settings/host_content_settings_map_factory.h"
#include "components/content_settings/core/browser/content_settings_observer.h"
#include "components/content_settings/core/browser/host_content_settings_map.h"
#include "content/public/browser/storage_partition.h"
#include "net/base/registry_controlled_domains/registry_controlled_domain.h"
#include "tangent/browser/sync/cookie_recorder.h"
#include "tangent/browser/sync/observed_channel.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#include "tangent/browser/ui/views/tangent_welcome_panel_mac.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "url/origin.h"

#include "tangent/browser/sync/tangent_account_sheet_mac.inc"

extern "C" const void* tangent_sync_api() {
  return tangent::gpui_bridge_internal::g_api.sync_api();
}

namespace tangent::observed {
extern "C" const Api* tangent_observed_api() {
  return static_cast<const Api*>(gpui_bridge_internal::g_api.observed_api());
}
}  // namespace tangent::observed

namespace {
using base::SysNSStringToUTF8;
using base::SysUTF8ToNSString;

bool Text(id value) {
  return [value isKindOfClass:NSString.class] && [value length] > 0;
}

// Run Security.framework operations off the UI thread, including verification.
OSStatus Read(NSDictionary* key, NSData** result) {
  NSMutableDictionary* query = [key mutableCopy];
  query[(__bridge id)kSecReturnData] = @YES;
  CFTypeRef data = nullptr;
  OSStatus status = SecItemCopyMatching((__bridge CFDictionaryRef)query, &data);
  *result = CFBridgingRelease(data);
  return status;
}

bool Store(NSDictionary* key, NSDictionary* record) {
  NSData* bytes = [NSJSONSerialization dataWithJSONObject:record
                                                  options:0
                                                    error:nil];
  if (!bytes)
    return false;
  NSDictionary* changes = @{(__bridge id)kSecValueData : bytes};
  OSStatus status = SecItemUpdate((__bridge CFDictionaryRef)key,
                                  (__bridge CFDictionaryRef)changes);
  if (status == errSecItemNotFound) {
    NSMutableDictionary* item = [key mutableCopy];
    [item addEntriesFromDictionary:changes];
    item[(__bridge id)kSecAttrAccessible] =
        (__bridge id)kSecAttrAccessibleWhenUnlockedThisDeviceOnly;
    status = SecItemAdd((__bridge CFDictionaryRef)item, nullptr);
  }
  NSData* receipt = nil;
  return status == errSecSuccess && Read(key, &receipt) == errSecSuccess &&
         [bytes isEqualToData:receipt];
}

bool Forget(NSDictionary* key) {
  SecItemDelete((__bridge CFDictionaryRef)key);
  NSData* left = nil;
  return Read(key, &left) == errSecItemNotFound;
}

// How the person knows this Mac, for the list of devices and the emails.
NSString* ComputerName() {
  return NSHost.currentHost.localizedName ?: @"";
}

}  // namespace

namespace tangent::account {
NSString* AccountSite(std::string_view host) {
  const auto site = net::registry_controlled_domains::GetDomainAndRegistry(
      host, net::registry_controlled_domains::INCLUDE_PRIVATE_REGISTRIES);
  return site.empty() ? nil : base::SysUTF8ToNSString(site);
}

NSArray* ParseExceptions(NSString* sites) {
  NSMutableOrderedSet* result = [NSMutableOrderedSet orderedSet];
  for (NSString* raw in [sites componentsSeparatedByString:@","]) {
    NSString* item = [raw
        stringByTrimmingCharactersInSet:NSCharacterSet
                                            .whitespaceAndNewlineCharacterSet];
    if (!item.length)
      continue;
    GURL url("https://" + base::SysNSStringToUTF8(item));
    if (!url.is_valid() || url.has_username() || url.has_password() ||
        url.has_port() || url.has_query() || url.has_ref() || url.path() != "/")
      return nil;
    auto* site = AccountSite(url.host());
    if (!site)
      return nil;
    [result addObject:site];
  }
  return result.array;
}

NSDictionary* Request(NSDictionary* input) {
  NSData* data = [NSJSONSerialization dataWithJSONObject:input
                                                 options:0
                                                   error:nil];
  NSMutableData* output = [NSMutableData data];
  if (data) {
    tangent::gpui_bridge_internal::g_api.sync_request(
        static_cast<const uint8_t*>(data.bytes), data.length,
        (__bridge void*)output,
        [](void* context, const uint8_t* bytes, size_t count) {
          [(__bridge NSMutableData*)context appendBytes:bytes length:count];
        });
  }
  id result = output.length ? [NSJSONSerialization JSONObjectWithData:output
                                                              options:0
                                                                error:nil]
                            : nil;
  return [result isKindOfClass:NSDictionary.class]
             ? result
             : @{@"error" : @"Tangent couldn’t reach the sync engine."};
}

// Only the authenticated coordinator can supply this second, private buffer.
// No path from the ordinary request API reaches it.
NSDictionary* StartAccount(NSDictionary* request, NSDictionary* owner) {
  NSData* input = [NSJSONSerialization dataWithJSONObject:request
                                                  options:0
                                                    error:nil];
  NSData* choices = [NSJSONSerialization dataWithJSONObject:owner
                                                   options:0
                                                     error:nil];
  NSMutableData* output = [NSMutableData data];
  auto collect = [](void* context, const uint8_t* bytes, size_t count) {
    [(__bridge NSMutableData*)context appendBytes:bytes length:count];
  };
  if (input && choices) {
    tangent::gpui_bridge_internal::g_api.start_account(
        static_cast<const uint8_t*>(input.bytes), input.length,
        static_cast<const uint8_t*>(choices.bytes), choices.length,
        (__bridge void*)output, collect);
  }
  id result = output.length ? [NSJSONSerialization JSONObjectWithData:output
                                                              options:0
                                                                error:nil]
                            : nil;
  return [result isKindOfClass:NSDictionary.class]
             ? result
             : @{@"error" : @"Couldn’t sync protected data."};
}

}  // namespace tangent::account

namespace {
using tangent::account::AccountSite;
using tangent::account::ParseExceptions;
using tangent::account::StartAccount;
using tangent::account::Request;

// Only the serial account queue reads or writes this secret. The lab never
// reads a real Keychain item or persists a token.
NSDictionary* ReadAccount(NSDictionary* key) {
  if (!key)
    return @{};
  NSData* bytes = nil;
  OSStatus status = Read(key, &bytes);
  if (status == errSecItemNotFound)
    return @{};
  if (status != errSecSuccess || !bytes.length)
    return nil;
  id record = [NSJSONSerialization JSONObjectWithData:bytes
                                              options:0
                                                error:nil];
  if (![record isKindOfClass:NSDictionary.class] ||
      ![record[@"device"] isKindOfClass:NSDictionary.class] ||
      !Text(record[@"account"]) ||
      (record[@"historyMembership"] && !Text(record[@"historyMembership"])) ||
      (record[@"session"] &&
       (![record[@"session"] isKindOfClass:NSDictionary.class] ||
        ![record[@"session"][@"account"] isEqual:record[@"account"]] ||
        !Text(record[@"email"]))))
    return nil;
  NSDictionary* choices = record[@"protected"];
  if (choices) {
    if (![choices isKindOfClass:NSDictionary.class] ||
        ![choices[@"cookies"] isKindOfClass:NSNumber.class] ||
        ![choices[@"except"] isKindOfClass:NSArray.class])
      return nil;
    for (id site in choices[@"except"]) {
      if (!Text(site) || ![AccountSite(base::SysNSStringToUTF8(site)) isEqual:site])
        return nil;
    }
  }
  return record;
}

using tangent::ProfileRecorder;
using tangent::SpaceRecorder;
using tangent::TangentWorkspaceService;
using tangent::browser_view_internal::VisibleProfiles;

ProfileManager* Manager() {
  return g_browser_process && !g_browser_process->IsShuttingDown()
             ? g_browser_process->profile_manager()
             : nullptr;
}

struct ProfileStores : content_settings::Observer {
  PrefChangeRegistrar policy;
  using Key = std::pair<syncer::DataType, uint32_t>;
  std::map<Key, tangent::StoreSync> models;

  tangent::StoreSync& Add(syncer::DataType type,
                          const char* name,
                          const tangent::StoreSync::Report& report,
                          uint32_t store = 0) {
    return models.try_emplace(Key{type, store}, type, name, report).first->second;
  }

  std::unique_ptr<tangent::CookieRecorder> cookies;
  std::unique_ptr<tangent::ArchiveReporter> archived;
  bool archive_error = false;
  base::ScopedObservation<HostContentSettingsMap, content_settings::Observer>
      settings{this};
  std::vector<std::string> paused;
  bool cookie_error = false;

  void OnContentSettingChanged(const ContentSettingsPattern&,
                               const ContentSettingsPattern&,
                               ContentSettingsTypeSet types) override {
    if (cookies && types.Contains(ContentSettingsType::COOKIES))
      cookies->PolicyChanged();
  }

  void ObserveCookies(Profile* profile,
                      const tangent::SyncPort& port,
                      NSSet* excluded,
                      tangent::StoreSync::Report report) {
    auto* map = HostContentSettingsMapFactory::GetForProfile(profile);
    settings.Observe(map);
    cookies = std::make_unique<tangent::CookieRecorder>(
        port, profile->GetPath().BaseName().value(),
        base::BindRepeating([](Profile* owner) {
          return owner->GetDefaultStoragePartition()->GetNetworkContext();
        }, base::Unretained(profile)),
        base::BindRepeating(^(const GURL& url) {
          if (!url.is_valid() || !url.SchemeIsHTTPOrHTTPS())
            return false;
          NSString* site = AccountSite(url.host());
          return site && ![excluded containsObject:site] &&
                 ![excluded containsObject:SysUTF8ToNSString(url.host())] &&
                 map->GetContentSetting(url, url, ContentSettingsType::COOKIES) ==
                     CONTENT_SETTING_ALLOW;
        }),
        base::BindRepeating(&ProfileStores::CookiesSettled,
                            base::Unretained(this), report));
  }

  void ObserveArchive(Profile* profile,
                      const tangent::SyncPort& port,
                      tangent::StoreSync::Report report) {
    auto* archive = tangent::TabArchive::GetForProfile(profile);
    if (!archive)
      return;
    archived = std::make_unique<tangent::ArchiveReporter>(
        port, profile->GetPath().BaseName().value(), *archive,
        base::BindRepeating([](const std::string& space) {
          return TangentWorkspaceService::GetInstance()->FindSpace(space).has_value();
        }),
        base::BindRepeating([](bool* error, tangent::StoreSync::Report report) {
          *error = true;
          report.Run();
        }, base::Unretained(&archive_error), std::move(report)));
  }

  void CookiesSettled(tangent::StoreSync::Report report, base::DictValue reply) {
    const auto* sites = reply.FindList("paused");
    if (!sites) {
      cookie_error = true;
    } else {
      std::vector<std::string> next;
      for (const auto& pair : *sites)
        next.push_back(pair.GetList()[1].GetString());
      if (paused == next)
        return;
      paused = std::move(next);
    }
    report.Run();
  }
};

// Load regular profiles one at a time without creating a browser or a tab.
// Release the pin before Chromium retires a profile or its manager.
class SyncProfiles : public ProfileManagerObserver {
 public:
  using Port = std::shared_ptr<tangent::SyncPort>;

  Port port() const { return port_; }

  void Initialize(base::RepeatingClosure ready, base::RepeatingCallback<bool()> signed_in) {
    if (observation_.IsObserving())
      return;
    ready_ = std::move(ready);
    signed_in_ = std::move(signed_in);
    auto* manager = Manager();
    observation_.Observe(manager);
    profile_host_ = ProfileRecorder::BrowserHost(
        *manager, base::BindRepeating([](const std::string& id,
                                        base::RepeatingCallback<bool()> authorize) {
          auto* manager = Manager();
          if (manager && authorize.Run())
            manager->GetDeleteProfileHelper().MaybeScheduleProfileForDeletion(
                manager->user_data_dir().AppendASCII(id), base::DoNothing(),
                ProfileMetrics::DELETE_PROFILE_USER_MANAGER, std::move(authorize));
        }));
    profiles_ = std::make_unique<ProfileRecorder>(
        *g_browser_process->local_state(), manager->GetProfileAttributesStorage(),
        *profile_host_, base::BindRepeating(&SyncProfiles::Settled, base::Unretained(this)),
        base::BindRepeating([](SyncProfiles* self) -> const tangent::SyncPort* {
          return self->port_.get();
        }, base::Unretained(this)));
    profiles_->SetSignedIn(signed_in_);
    tangent::SpaceRegistry::GetInstance()->SetProfileRecorder(profiles_->AsWeakPtr());
    HostsChanged();
  }

  void Activate(Port port,
                NSDictionary* choices,
                NSString* cache_guid,
                NSString* membership,
                tangent::StoreSync::Report report) {
    excluded_ = [choices[@"cookies"] boolValue]
                    ? [NSSet setWithArray:choices[@"except"]]
                    : nil;
    port_ = std::move(port);
    report_ = std::move(report);
    cache_guid_ = SysNSStringToUTF8(cache_guid);
    membership_ = SysNSStringToUTF8(membership);
    auto start = [&](auto& recorder, const char* name) {
      const auto store = recorder->kStore;
      tangent::SyncChannel::Profiles present;
      if (store == ProfileRecorder::kStore)
        present = base::BindRepeating(&SyncProfiles::StoreProfiles,
                                      base::Unretained(this));
      catalogs_.try_emplace(store, syncer::PREFERENCES, name, report_)
          .first->second.StartCatalog(*recorder, port_, cache_guid_, store,
                                      std::move(present));
    };
    start(profiles_, "Profiles");
    start(spaces_, "Spaces");
    for (const auto& [path, pin] : pins_)
      Attach(pin->profile());
    HostsChanged();
  }

  NSArray<NSString*>* CookieNotices() const {
    NSMutableArray* lines = [NSMutableArray array];
    NSUInteger count = 0;
    for (const auto& [path, owner] : stores_) {
      if (owner.paused.empty() || !Manager())
        continue;
      auto* entry = Manager()->GetProfileAttributesStorage()
                        .GetProfileAttributesWithPath(path);
      if (!entry)
        continue;
      for (const auto& site : owner.paused) {
        if (++count <= 3)
          [lines addObject:[NSString stringWithFormat:
              @"In %@, %@ isn't shared any more because it kept signing you out.",
              base::SysUTF16ToNSString(entry->GetName()), SysUTF8ToNSString(site)]];
      }
    }
    if (count > 3)
      [lines addObject:[NSString stringWithFormat:@"and %lu more", count - 3]];
    return lines;
  }

  // Observer lifetimes follow committed host bindings, including hidden spaces.
  void HostsChanged(const std::string& restored = {}) {
    auto* workspace = TangentWorkspaceService::GetInstance();
    if (!spaces_ && profiles_ && workspace->catalog_initialized()) {
      space_host_ = SpaceRecorder::BrowserHost(
          base::BindRepeating(&SyncProfiles::LoadedForSync, base::Unretained(this)),
          *profiles_);
      spaces_ = std::make_unique<SpaceRecorder>(*tangent::SpaceRegistry::GetInstance(),
                                                *space_host_);
      spaces_->SetSignedIn(signed_in_);
      ready_.Run();
    }
    if (!port_)
      return;
    decltype(tabs_) live;
    for (const auto& [id, host] : workspace->LiveSpaceHosts()) {
      auto space = workspace->FindSpace(id);
      auto* profile = host->GetProfile();
      if (!space ||
          space->lifetime != tangent::workspace::SpaceLifetime::kDurable ||
          !stores_.contains(profile->GetPath()) || profile->IsOffTheRecord() ||
          profile->GetPath().BaseName().value() != space->profile_key.value())
        continue;
      auto* strip = host->tab_strip_model();
      auto& observer = tabs_[id];
      if (!observer || !observer->Observes(strip)) {
        observer = std::make_unique<tangent::TabReporter>(
            *strip, id,
            base::BindRepeating(&SyncProfiles::PublishTabs,
                                tab_callbacks_.GetWeakPtr(), id));
      }
      if (restored == space->profile_key.value() ||
          !SessionRestore::IsRestoring(profile))
        observer->Loaded();
      live.emplace(id, std::move(observer));
    }
    tabs_ = std::move(live);
    ++catalog_revision_;
    report_.Run();
  }

  void TabsChanged(const std::string& id) {
    if (auto it = tabs_.find(id); it != tabs_.end())
      it->second->Changed();
  }

  void StoresChanged() {
    if (!port_)
      return;
    if (catalogs_.at(ProfileRecorder::kStore).Seen())
      profiles_->Resume();
    if (!catalogs_.at(SpaceRecorder::kStore).Seen())
      return;
    spaces_->Resume();
    if (!spaces_->IsMoving())
      CatalogCommitted();
  }

  void CatalogCommitted() {
    if (catalog_revision_ != committed_revision_) {
      committed_revision_ = catalog_revision_;
      PublishTabs({}, base::DictValue().Set("catalog", true));
    }
    for (const auto& space : std::exchange(waiting_, {}))
      TabsChanged(space);
  }

  NSString* StoreError() const {
    if (tab_error_)
      return @"Open tabs couldn’t sync.";
    using Result = tangent::StoreSync::Result;
    NSString* retry = nil;
    for (const auto& [store, model] : catalogs_) {
      if (model.result() == Result::kFailed)
        return [NSString stringWithFormat:@"%@ stopped syncing.", SysUTF8ToNSString(model.name())];
      if (model.result() == Result::kRetry)
        retry = SysUTF8ToNSString(model.name());
    }
    for (const auto& [path, owner] : stores_) {
      if (owner.cookie_error)
        return @"Cookies stopped syncing in one profile.";
      if (owner.archive_error)
        return @"Archived tabs couldn’t sync in one profile.";
      for (const auto& [type, model] : owner.models) {
        if (model.result() == Result::kFailed)
          return [NSString stringWithFormat:@"%@ stopped syncing in one profile. Your local data is safe.",
                                            SysUTF8ToNSString(model.name())];
        if (model.result() == Result::kRetry)
          retry = SysUTF8ToNSString(model.name());
      }
    }
    return retry ? [NSString stringWithFormat:@"%@ couldn’t sync. Tangent will try again.", retry]
                 : nil;
  }

  bool Ready() {
    auto* manager = Manager();
    if (!manager || loading_ || !spaces_ ||
        g_browser_process->local_state()->ReadOnly())
      return false;
    auto visible = VisibleProfiles(manager);
    if (visible.empty())
      return false;
    for (auto* entry : visible) {
      const auto path = entry->GetPath();
      auto* profile = manager->GetProfileByPath(path);
      if (!profile) {
        loading_ = true;
        manager->LoadProfileByPath(
            path, false,
            base::BindOnce(&SyncProfiles::Loaded, weak_factory_.GetWeakPtr(),
                           path));
        return false;
      }
      Pin(profile);
      if (!pins_.contains(path) ||
          !profile_host_->Allowed(path.BaseName().value()))
        return false;
    }
    return true;
  }
  bool LoadedForSync(const std::string& id) const {
    if (!port_ || !Manager())
      return false;
    const auto path = Manager()->user_data_dir().AppendASCII(id);
    return stores_.contains(path) && profile_host_->Allowed(id) &&
           !SessionRestore::IsRestoring(pins_.at(path)->profile());
  }

  bool Settled(const std::string& id) const {
    if (!LoadedForSync(id) || !catalogs_.at(SpaceRecorder::kStore).Seen() ||
        spaces_->IsMoving() || spaces_->References(id))
      return false;
    const auto& owner = stores_.at(Manager()->user_data_dir().AppendASCII(id));
    return std::ranges::all_of(owner.models, [](const auto& entry) {
      return entry.second.Seen();
    });
  }

  void SignOut() {
    if (spaces_)
      spaces_->SignOut();
    if (profiles_)
      profiles_->SignOut();
  }

  void SignedIn(Profile* profile, const GURL& url) {
    auto it = stores_.find(profile->GetPath());
    if (it != stores_.end() && it->second.cookies)
      it->second.cookies->Used(url);
  }
  void ClearStores(bool quitting = false) {
    tab_callbacks_.InvalidateWeakPtrs();
    tabs_.clear();
    waiting_.clear();
    tab_error_ = false;
    excluded_ = nil;
    for (auto& [path, owner] : stores_) {
      owner.settings.Reset();
      owner.cookies.reset();
      owner.archived.reset();
    }
    if (port_)
      tangent::tangent_sync_stop(port_.get(), quitting);
    stores_.clear();
    catalogs_.clear();
    if (spaces_)
      spaces_->Pause();
    if (profiles_)
      profiles_->Pause();
    port_.reset();
    cache_guid_.clear();
    membership_.clear();
    report_.Reset();
  }
  void Clear() {
    ClearStores();
    weak_factory_.InvalidateWeakPtrs();
    loading_ = false;
    policies_.clear();
    pins_.clear();
  }
  void OnProfileAdded(Profile* profile) override {
    if (!Manager() || !port_ || !profile->IsRegularProfile() || profile->IsOffTheRecord())
      return;
    for (auto* entry : VisibleProfiles(Manager())) {
      if (entry->GetPath() == profile->GetPath()) {
        Pin(profile);
        return;
      }
    }
  }
  void OnProfileMarkedForPermanentDeletion(Profile* profile) override {
    profiles_->OnProfileMarkedForPermanentDeletion(profile);
    policies_.erase(profile->GetPath());
    stores_.erase(profile->GetPath());
    HostsChanged();
    pins_.erase(profile->GetPath());
    ready_.Run();
  }
  void OnProfileManagerDestroying() override {
    Clear();
    spaces_.reset();
    space_host_.reset();
    profiles_.reset();
    profile_host_.reset();
    observation_.Reset();
  }

 private:
  tangent::SyncChannel::Batch StoreProfiles() const {
    if (!Manager())
      return {};
    auto& storage = Manager()->GetProfileAttributesStorage();
    for (const auto& [path, stores] : stores_) {
      if (!storage.GetProfileAttributesWithPath(path))
        return {};
    }
    return profiles_->StoreProfiles();
  }

  void Attach(Profile* profile) {
    auto& stores = stores_[profile->GetPath()];
    if (excluded_)
      stores.ObserveCookies(profile, *port_, excluded_, report_);
    stores.ObserveArchive(profile, *port_, report_);
    stores.policy.Init(profile->GetPrefs());
    stores.policy.Add(autofill::prefs::kAutofillProfileEnabled,
                      base::BindRepeating(&SyncProfiles::Autofill,
                                          weak_factory_.GetWeakPtr(), profile));
    stores.policy.Add(autofill::prefs::kAutofillCreditCardEnabled,
                      base::BindRepeating(&SyncProfiles::Payments,
                                          weak_factory_.GetWeakPtr(), profile));
    stores.Add(syncer::BOOKMARKS, "Bookmarks and saved tabs", report_)
        .StartBookmarks(profile, port_, cache_guid_, *spaces_);
    stores.Add(syncer::PASSWORDS, "Passwords", report_)
        .StartPasswords(profile, *port_, cache_guid_);
    Payments(profile);
    Autofill(profile);
    for (auto store : {tangent::PreferenceRecorder::kPreferences,
                       tangent::PreferenceRecorder::kSecure}) {
      const char* name = store == tangent::PreferenceRecorder::kSecure
                             ? "Protected settings"
                             : "Settings";
      stores.Add(syncer::PREFERENCES, name, report_, store)
          .StartPreferences(profile, port_, cache_guid_, membership_, store);
    }
    auto service = [&](syncer::DataType type, const char* name) {
      stores.Add(type, name, report_).StartService(profile, port_, cache_guid_);
    };
    service(syncer::EXTENSION_SETTINGS, "Extension data");
    service(syncer::EXTENSIONS, "Extensions");
    service(syncer::DICTIONARY, "Dictionary");
    service(syncer::SEARCH_ENGINES, "Search engines");
    auto& visits = stores.Add(syncer::HISTORY, "History", report_);
    stores.Add(syncer::PREFERENCES, "History removals", report_,
               history::HistoryRecorder::kDeletionStore)
        .StartHistory(profile, port_, cache_guid_, membership_, visits);
  }
  void Payments(Profile* profile) {
    auto& stores = stores_.at(profile->GetPath());
    constexpr auto number = tangent::PaymentRecorder::kStore;
    const ProfileStores::Key key{syncer::PREFERENCES, number};
    if (!tangent::StoreSync::PaymentsAllowed(*profile->GetPrefs())) {
      // Stop delivery but keep the marker. A fresh join would treat a stale
      // local card and an edit received during the pause as separate cards.
      stores.models.erase(key);
      report_.Run();
    } else if (!stores.models.contains(key)) {
      stores.Add(syncer::PREFERENCES, "Payment cards and IBANs", report_, number)
          .StartPayments(profile, port_, cache_guid_);
    }
  }
  void Autofill(Profile* profile) {
    auto& stores = stores_.at(profile->GetPath());
    auto& models = stores.models;
    if (!tangent::StoreSync::AutofillAllowed(*profile->GetPrefs())) {
      for (auto type : {syncer::AUTOFILL, syncer::AUTOFILL_PROFILE}) {
        auto it = models.find({type, 0});
        if (it != models.end()) {
          it->second.Disable();
          models.erase(it);
        }
      }
      report_.Run();
      return;
    }
    if (models.contains({syncer::AUTOFILL, 0}))
      return;
    auto service = WebDataServiceFactory::GetAutofillWebDataForProfile(
        profile, ServiceAccessType::IMPLICIT_ACCESS);
    auto start = [&](syncer::DataType type, const char* name) {
      auto& model = stores.Add(type, name, report_);
      model.StartWebData(profile, *port_, cache_guid_, service);
    };
    start(syncer::AUTOFILL, "Form entries");
    start(syncer::AUTOFILL_PROFILE, "Addresses");
  }
  void Pin(Profile* profile) {
    if (pins_.contains(profile->GetPath()))
      return;
    if (profile->IsRegularProfile() && !profile->IsOffTheRecord() &&
        !tangent::ProfileDeletionPending(profile->GetPath())) {
      if (auto pin = ScopedProfileKeepAlive::TryAcquire(
              profile, ProfileKeepAliveOrigin::kAppWindow)) {
        pins_[profile->GetPath()] = std::move(pin);
        auto& policy = policies_[profile->GetPath()];
        policy.Init(profile->GetPrefs());
        policy.Add(syncer::prefs::internal::kSyncManaged, ready_);
        if (port_) {
          if (syncer::SyncPrefs(profile->GetPrefs()).IsSyncClientDisabledByPolicy())
            ready_.Run();
          else {
            Attach(profile);
            HostsChanged();
          }
        }
      }
    }
  }
  void Loaded(base::FilePath path, Profile* profile) {
    loading_ = false;
    if (Manager() && profile && profile->GetPath() == path) {
      Pin(profile);
      ready_.Run();
    }
  }
  void PublishTabs(const std::string& space, base::DictValue report) {
    if (!space.empty() && spaces_->PendingDeletion(space))
      report_.Run();
    auto result = base::BindRepeating(&SyncProfiles::TabsPublished,
                                      tab_callbacks_.GetWeakPtr(), space);
    if (!tangent::TabReporter::Submit(*port_, std::move(report), result))
      TabsPublished(space, base::DictValue().Set("error", true));
  }

  void TabsPublished(const std::string& space, base::DictValue reply) {
    if (reply.contains("error")) {
      tab_error_ = true;
      report_.Run();
    } else if (reply.FindBool("waiting").value_or(false)) {
      waiting_.insert(space);
    }
  }

  std::map<std::string, std::unique_ptr<tangent::TabReporter>> tabs_;
  std::set<std::string> waiting_;
  uint64_t catalog_revision_ = 0;
  uint64_t committed_revision_ = 0;
  bool tab_error_ = false;
  NSSet* excluded_ = nil;
  Port port_;
  std::string cache_guid_;
  std::string membership_;
  base::RepeatingClosure ready_;
  base::RepeatingCallback<bool()> signed_in_;
  std::unique_ptr<ProfileRecorder::Host> profile_host_;
  std::unique_ptr<ProfileRecorder> profiles_;
  std::unique_ptr<SpaceRecorder::Host> space_host_;
  std::unique_ptr<SpaceRecorder> spaces_;
  std::map<uint32_t, tangent::StoreSync> catalogs_;
  std::map<base::FilePath, PrefChangeRegistrar> policies_;
  tangent::StoreSync::Report report_;
  bool loading_ = false;
  std::map<base::FilePath, std::unique_ptr<ScopedProfileKeepAlive>> pins_;
  std::map<base::FilePath, ProfileStores> stores_;
  base::ScopedObservation<ProfileManager, ProfileManagerObserver> observation_{
      this};
  base::WeakPtrFactory<SyncProfiles> tab_callbacks_{this};
  base::WeakPtrFactory<SyncProfiles> weak_factory_{this};
};

enum class Phase {
  kRestoring,
  kIdle,
  kSigningIn,
  kRunning,
  kStopping,
  kRemoving,
  kPaused
};

// Only the person, on this Mac, can choose to remove the data.
enum class Leaving { kSignedOutElsewhere, kKeepData, kRemoveData };

// Ends this process at once, because nothing may be added any more. Anything
// that would hold a normal exit up, like a page that asks to stay, is about to
// be removed. The next start removes it, and it does so too if this one can't
// start it.
[[noreturn]] void RestartToRemoveData() {
  base::CommandLine command = upgrade_util::GetRelaunchCommandLine(
      *base::CommandLine::ForCurrentProcess(),
      browser_shutdown::RestartMode::kRestartLastSession);
  command.RemoveSwitch(switches::kProfileDirectory);  // it's going away
  if (!upgrade_util::RelaunchChromeBrowser(command))
    LOG(ERROR) << "tangent: couldn't restart to remove the data";
  base::Process::TerminateCurrentProcessImmediately(EXIT_SUCCESS);
}
}  // namespace

@interface TangentAccount : NSObject <TangentAccountActions>
@property(nonatomic, strong) TangentAccountSheet* sheet;
@property(nonatomic) BOOL lab;
- (BOOL)canOfferSignIn;
- (void)refreshStatus;
- (void)restore:(NSString*)directory;
- (void)presentIn:(NSWindow*)parent
      unavailable:(NSString*)reason
       onboarding:(BOOL)onboarding;
- (void)wake:(NSNotification*)event;
- (void)person:(Profile*)profile signedInTo:(const GURL&)url;
@end

namespace {
TangentAccount* coordinator;

base::RepeatingClosureList& SheetChanges() {
  static base::NoDestructor<base::RepeatingClosureList> changes;
  return *changes;
}

void StatusChanged() {
  dispatch_async(dispatch_get_main_queue(), ^{
    [coordinator refreshStatus];
  });
}

class AccountNetworkObserver final
    : public net::NetworkChangeNotifier::NetworkChangeObserver {
 public:
  explicit AccountNetworkObserver(TangentAccount* owner) : owner_(owner) {
    net::NetworkChangeNotifier::AddNetworkChangeObserver(this);
  }
  ~AccountNetworkObserver() override {
    net::NetworkChangeNotifier::RemoveNetworkChangeObserver(this);
  }
  void OnNetworkChanged(net::NetworkChangeNotifier::ConnectionType) override {
    [owner_ wake:nil];
  }

 private:
  __weak TangentAccount* owner_;
};
}  // namespace

@implementation TangentAccount {
  // Only while the code page has yielded its window. The original parent
  // can be the welcome panel, which is off screen until the person returns.
  NSWindow* _codeParent;
  __weak NSWindow* _mailWindow;
  dispatch_queue_t _queue;
  NSString* _directory;
  NSDictionary* _key;
  NSDictionary* _record;
  NSString* _status;
  NSDictionary* _deletions;
  NSString* _recovery;
  Phase _phase;
  BOOL _started;
  BOOL _connecting;
  NSUInteger _generation;
  SyncProfiles _profiles;
  base::CallbackListSubscription _termination;
  std::unique_ptr<AccountNetworkObserver> _network;
  std::unique_ptr<device_reauth::DeviceAuthenticator> _unlock;
}
@synthesize sheet = _sheet;
@synthesize lab = _lab;

- (BOOL)canOfferSignIn {
  return _phase == Phase::kIdle && !_record[@"session"] && !self.sheet;
}

// Capture the parent once. A reply must never follow the key window to
// another browser or populate a subsequently opened draft.
- (void)presentIn:(NSWindow*)parent
      unavailable:(NSString*)reason
       onboarding:(BOOL)onboarding {
  if (!parent || parent.attachedSheet || parent.sheetParent)
    return;
  if (self.sheet) {
    if (_codeParent && parent == _mailWindow) {
      NSWindow* previous = _codeParent;
      if (!tangent::SetCheckingMail(gfx::NativeWindow(previous), false))
        return;
      [NSNotificationCenter.defaultCenter removeObserver:self
          name:NSWindowWillCloseNotification object:parent];
      _codeParent = nil;
      _mailWindow = nil;
      [self attach:previous];
    }
    return;
  }
  TangentAccountSheet* sheet =
      [[TangentAccountSheet alloc] initWithActions:self lab:self.lab];
  sheet.onboarding = onboarding;
  self.sheet = sheet;
  if (_record[@"protected"]) {
    sheet.cookies = [_record[@"protected"][@"cookies"] boolValue];
    sheet.excludedSites = _record[@"protected"][@"except"];
  } else if (_record[@"session"]) {
    sheet.cookies = NO;
  }
  if (reason)
    [sheet showMessage:@"Tangent Account" detail:reason allowSignOut:NO];
  else
    [self showStatus];
  [self attach:parent];
}

- (void)releaseSheet {
  [self.sheet clearDraft];
  self.sheet = nil;
  _codeParent = nil;
  _mailWindow = nil;
  SheetChanges().Notify();
}

- (void)watchClose:(NSWindow*)window {
  [NSNotificationCenter.defaultCenter addObserver:self
                                         selector:@selector(parentClosing:)
                                             name:NSWindowWillCloseNotification
                                           object:window];
}

- (void)attach:(NSWindow*)parent {
  TangentAccountSheet* sheet = self.sheet;
  [self watchClose:parent];
  __weak NSWindow* owner = parent;
  [parent beginSheet:sheet
      completionHandler:^(NSModalResponse response) {
        if (self.sheet != sheet)
          return;
        NSWindow* previous = owner;
        [NSNotificationCenter.defaultCenter removeObserver:self
            name:NSWindowWillCloseNotification object:previous];
        if (response == NSModalResponseContinue && previous) {
          // Let AppKit finish removing the sheet and choosing its key
          // window before moving the chrome out of the welcome panel.
          [sheet orderOut:nil];
          dispatch_async(dispatch_get_main_queue(), ^{
            if (self.sheet != sheet)
              return;
            NSWindow* browser =
                tangent::SetCheckingMail(gfx::NativeWindow(previous), true)
                    .GetNativeNSWindow();
            if (!browser) {
              if (!previous.visible) {
                [self releaseSheet];
                return;
              }
              [self attach:previous];
              [sheet showError:@"Couldn’t open the browser. Try again."];
              return;
            }
            self->_codeParent = previous;
            self->_mailWindow = browser;
            [self watchClose:browser];
          });
          return;
        }
        [self releaseSheet];
      }];
}

// Shows in the last window what happens without anyone having asked just now.
- (void)presentItself {
  if (self.sheet)
    return;
  auto* view = tangent::surfaces::WindowConfirmation::WindowToAskIn(
      gfx::NativeWindow());
  NSWindow* window =
      view ? view->GetWidget()->GetNativeWindow().GetNativeNSWindow() : nil;
  if (window.visible)
    [self presentIn:window unavailable:nil onboarding:NO];
  if (!self.sheet)
    [self performSelector:_cmd withObject:nil afterDelay:1];
}

- (base::FilePath)folder {
  return base::FilePath(base::SysNSStringToUTF8(_directory));
}

- (void)parentClosing:(NSNotification*)notification {
  NSWindow* parent = notification.object;
  TangentAccountSheet* sheet = self.sheet;
  [NSNotificationCenter.defaultCenter removeObserver:self
      name:NSWindowWillCloseNotification object:parent];
  if (parent == _mailWindow || sheet.sheetParent == parent) {
    [self releaseSheet];
    if (sheet.sheetParent == parent)
      [parent endSheet:sheet];
  }
}

- (void)showStatus {
  SheetChanges().Notify();
  if (_recovery) {
    // This page doesn't follow the status. It only says what stopped sync.
    const bool stopped = _phase == Phase::kIdle || _phase == Phase::kPaused;
    [self.sheet showRecoveryKey:_recovery
                          title:@"Save your recovery key"
                         detail:@"Keep this key somewhere safe. It can help "
                                @"you regain access to your account."
                           note:stopped ? _status : nil];
    if (self.sheet)
      _recovery = nil;
  } else if (_phase == Phase::kRemoving) {
    [self.sheet showRemoval];
  } else if (_phase == Phase::kIdle) {
    [self.sheet showEmail];
    if (_status)
      [self.sheet showError:_status];
  } else {
    self.sheet.deletions = _deletions;
    self.sheet.cookieNotices = _profiles.CookieNotices();
    [self.sheet showMessage:@"Tangent Sync"
                     detail:_profiles.StoreError() ?: _status ?: @"Connecting…"
               allowSignOut:_record[@"session"] && _phase != Phase::kStopping];
  }
}

- (void)restore:(NSString*)directory {
  _directory = directory;
  __weak TangentAccount* account = self;
  _profiles.Initialize(base::BindPostTaskToCurrentDefault(base::BindRepeating(^{
    [account eligibilityChanged];
  })), base::BindRepeating(^bool {
    TangentAccount* current = account;
    return current && current->_record[@"session"] != nil;
  }));
  _queue = dispatch_queue_create("place.tangent.sync", DISPATCH_QUEUE_SERIAL);
  if (!self.lab) {
    _key = @{
      (__bridge id)kSecClass : (__bridge id)kSecClassGenericPassword,
      (__bridge id)kSecAttrService : @"Tangent Sync Protocol v1",
      (__bridge id)kSecAttrAccount : directory,
      (__bridge id)kSecAttrSynchronizable : @NO,
    };
  }
  dispatch_async(_queue, ^{
    NSDictionary* record = ReadAccount(self->_key);
    if (record && !record[@"device"])
      record = Request(@{@"op" : @"device", @"name" : ComputerName()});
    const bool removing = tangent::data_removal::Read([self folder]) ==
                          tangent::data_removal::Request::kConfirmed;
    dispatch_async(dispatch_get_main_queue(), ^{
      self->_record = record;
      if (removing) {
        // Tangent ended before it had signed out.
        [self leave:Leaving::kRemoveData];
        [self presentItself];
      } else if (!record[@"device"]) {
        self->_phase = Phase::kPaused;
        self->_status =
            @"Couldn’t read the session. Unlock Keychain and restart Tangent.";
      } else if (record[@"session"]) {
        [self start];
        return;
      } else {
        self->_phase = Phase::kIdle;
      }
      [self showStatus];
    });
  });
}

// Section 6.1: before a signed-in device counts as a proof, the person has to
// show that it's theirs.
- (void)unlockFor:(NSDictionary*)request then:(void (^)(NSString* error))then {
  static NSSet* protectedOps = [NSSet
      setWithObjects:@"recover", @"change-password", @"change-email",
                     @"new-recovery-key", @"new-key", @"erase", @"sign-out",
                     nil];
  if (self.lab || !_record[@"session"] ||
      ![protectedOps containsObject:request[@"op"]]) {
    then(nil);
    return;
  }
  auto profiles = Manager() ? Manager()->GetLoadedProfiles()
                            : std::vector<Profile*>();
  _unlock = profiles.empty()
                ? nullptr
                : ChromeDeviceAuthenticatorFactory::GetForProfile(
                      profiles.front(),
                      device_reauth::DeviceAuthParams(
                          base::TimeDelta(),
                          device_reauth::DeviceAuthSource::kPasswordManager));
  if (!_unlock || !_unlock->CanAuthenticateWithBiometricOrScreenLock()) {
    then(@"Set a login password for this Mac first.");
    return;
  }
  _unlock->AuthenticateWithMessage(
      u"change your Tangent account", base::BindOnce(^(bool allowed) {
        then(allowed ? nil : @"Unlock this Mac to continue.");
      }));
}

- (void)perform:(NSDictionary*)request
          reply:(void (^)(NSDictionary*))reply {
  TangentAccountSheet* sheet = self.sheet;
  [self unlockFor:request
             then:^(NSString* error) {
               if (error)
                 reply(@{@"error" : error});
               else if (sheet == self.sheet)
                 [self send:request from:sheet reply:reply];
             }];
}

- (void)send:(NSDictionary*)request
        from:(TangentAccountSheet*)sheet
       reply:(void (^)(NSDictionary*))reply {
  auto port = _profiles.port();
  NSDictionary* record = _record;
  NSMutableDictionary* input = [request mutableCopy];
  if (record[@"session"]) {
    input[@"session"] = record[@"session"];
    input[@"email"] = request[@"email"] ?: record[@"email"];
  }
  NSUInteger generation = _generation;
  dispatch_async(_queue, ^{
    NSDictionary* result = Request(input);
    NSMutableDictionary* next = [record mutableCopy];
    // The address may have been changed on another device. And after a new
    // encryption key, only the new session can read the account.
    if (record[@"session"] && Text(result[@"email"]))
      next[@"email"] = result[@"email"];
    BOOL replaced =
        record[@"session"] && result[@"session"] &&
        ![result[@"session"] isEqual:record[@"session"]];
    if (replaced) {
      if (port)
        tangent::tangent_sync_stop(port.get());
      next[@"session"] = result[@"session"];
      Request(@{@"op" : @"stop", @"immediate" : @YES});
    }
    bool saved = [next isEqual:record] || !self->_key ||
                 Store(self->_key, next);
    dispatch_async(dispatch_get_main_queue(), ^{
      if (generation == self->_generation) {
        if (saved || replaced)
          self->_record = next;
        if (replaced) {
          [self disconnect];
          if (saved) {
            [self connect];
          } else {
            self->_phase = Phase::kPaused;
            self->_status = @"Couldn’t save the session in Keychain. Unlock it, "
                            @"then sign out and in again.";
          }
        }
      }
      if (sheet == self.sheet)
        reply(result);
      else  // shown the next time, because there's no other copy
        self->_recovery = result[@"recovery"] ?: self->_recovery;
    });
  });
}

- (void)authenticate:(NSString*)operation
               email:(NSString*)email
              proofs:(NSDictionary*)proofs {
  if (_phase != Phase::kIdle)
    return;
  _phase = Phase::kSigningIn;
  _status = @"Signing in…";
  TangentAccountSheet* sheet = self.sheet;
  NSDictionary* previous = _record;
  NSDictionary* choices =
      @{@"cookies" : @(sheet.cookies), @"except" : sheet.excludedSites ?: @[]};
  dispatch_async(_queue, ^{
    NSMutableDictionary* request = [proofs mutableCopy];
    request[@"op"] = operation;
    request[@"email"] = email;
    // Under the name this Mac has now.
    request[@"device"] = Request(@{
      @"op" : @"device",
      @"name" : ComputerName(),
      @"device" : previous[@"device"] ?: NSNull.null
    })[@"device"];
    NSDictionary* result = Request(request);
    NSDictionary* session = result[@"session"];
    NSString* error = AccountError(result);
    NSDictionary* next = nil;
    if (session) {
      if (previous[@"account"] &&
          ![previous[@"account"] isEqual:session[@"account"]]) {
        error = @"These profiles belong to another account. Use a separate "
                @"browser data directory.";
      } else {
        next = @{
          @"session" : session,
          @"protected" : choices,
          @"email" : email,
          @"account" : session[@"account"],
          @"historyMembership" : previous[@"historyMembership"] ?: session[@"account"],
          @"device" : session[@"device"]
        };
        if (self->_key && !Store(self->_key, next)) {
          next = nil;
          error = @"Couldn’t save the session in Keychain. Sync is off.";
        }
      }
      if (!next)
        Request(@{@"op" : @"revoke", @"session" : session, @"email" : email});
    }
    dispatch_async(dispatch_get_main_queue(), ^{
      self->_recovery = result[@"recovery"];
      if (next) {
        self->_record = next;
        [self start];
        return;
      }
      self->_phase = Phase::kIdle;
      self->_status = error;
      if (self->_recovery)
        [self showStatus];
      else if (self.sheet == sheet && [result[@"needsCode"] boolValue])
        [sheet showCode:nil];
      else if (self.sheet == sheet && error && [sheet retryAuthentication:error])
        self->_status = nil;
      else
        [self showStatus];
    });
  });
}

- (void)recover:(NSString*)email
         proofs:(NSDictionary*)proofs
       password:(NSString*)password {
  NSMutableDictionary* all = [proofs mutableCopy];
  all[@"new"] = password;
  [self authenticate:@"recover" email:email proofs:all];
}

- (void)enableSync:(NSString*)email
              code:(NSString*)code
          password:(NSString*)password {
  [self authenticate:@"create"
               email:email
              proofs:@{@"password" : password, @"code" : code}];
}

- (void)login:(NSString*)email
     password:(NSString*)password
         code:(NSString*)code {
  [self authenticate:@"login"
               email:email
              proofs:code ? @{@"password" : password, @"code" : code}
                          : @{@"password" : password}];
}

- (void)wake:(NSNotification*)event {
  if (_phase == Phase::kRunning && _started) {
    if (auto port = _profiles.port(); port && !tangent::WakeSyncPort(port.get()))
      [self updateStatus:@"Sync is unavailable."];
  }
}

- (void)person:(Profile*)profile signedInTo:(const GURL&)url {
  _profiles.SignedIn(profile, url);
}

- (void)disconnect {
  [self disconnectForQuit:NO];
}

- (void)disconnectForQuit:(BOOL)quitting {
  _profiles.ClearStores(quitting);
  ++_generation;
  _started = NO;
  _deletions = nil;
  _connecting = NO;
}

- (void)pause {
  [self disconnect];
  dispatch_async(_queue, ^{
    Request(@{@"op" : @"stop", @"immediate" : @YES});
  });
}

- (void)start {
  __weak TangentAccount* owner = self;
  _termination = browser_shutdown::AddAppTerminatingCallback(base::BindOnce(^{
    [owner quit];
  }));
  _network = std::make_unique<AccountNetworkObserver>(self);
  [NSWorkspace.sharedWorkspace.notificationCenter
      addObserver:self
         selector:@selector(wake:)
             name:NSWorkspaceDidWakeNotification
           object:nil];
  _phase = Phase::kRunning;
  _status = @"Connecting…";
  [self showStatus];
  [self connect];
}

- (void)quit {
  if (!_started || net::NetworkChangeNotifier::IsOffline()) {
    [self pause];
  } else {
    const auto deadline = dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC);
    [self disconnectForQuit:YES];
    dispatch_group_t stopped = dispatch_group_create();
    dispatch_group_async(stopped, _queue, ^{
      Request(@{@"op" : @"stop"});
    });
    // Account requests ahead of stop may themselves be waiting for a server.
    base::ThreadPool::PostTask(
        FROM_HERE, {base::MayBlock(), base::TaskShutdownBehavior::BLOCK_SHUTDOWN},
        base::BindOnce(^{
          dispatch_group_wait(stopped, deadline);
        }));
  }
  _phase = Phase::kPaused;
  _profiles.Clear();
}

// Don't start the Live thread (including its persisted outbox) until
// every participating profile has loaded and passed the policy check.
- (void)connect {
  if (_phase != Phase::kRunning || _connecting || _started)
    return;
  if (!_profiles.Ready()) {
    [self updateStatus:@"Waiting for eligible profiles."];
    return;
  }
  _connecting = YES;
  NSDictionary* request = @{
    @"op" : @"start",
    @"paused" : @YES,
    @"directory" : _directory,
    @"session" : _record[@"session"]
  };
  NSDictionary* choices = _record[@"protected"];
  NSDictionary* owner = @{
    @"account" : _record[@"account"],
    @"cookies" : choices[@"cookies"] ?: @NO,
    @"except" : choices[@"except"] ?: @[]
  };
  NSUInteger generation = ++_generation;
  dispatch_async(_queue, ^{
    NSDictionary* result = StartAccount(request, owner);
    SyncProfiles::Port port;
    if (!result[@"error"] && [result[@"cacheGuid"] length]) {
      port.reset(static_cast<tangent::SyncPort*>(
                     tangent::gpui_bridge_internal::g_api.sync_port(StatusChanged)),
                 tangent::DropSyncPort);
    }
    dispatch_async(dispatch_get_main_queue(), ^{
      if (generation != self->_generation)
        return;
      self->_connecting = NO;
      if (!port || !self->_profiles.Ready()) {
        [self pause];
        if (!port) {
          self->_phase = Phase::kPaused;
          [self updateStatus:result[@"error"] ?: @"Couldn’t start sync."];
        } else {
          [self updateStatus:@"Waiting for eligible profiles."];
        }
        return;
      }
      __weak TangentAccount* account = self;
      self->_profiles.Activate(
          port, owner, result[@"cacheGuid"],
          self->_record[@"historyMembership"] ?: self->_record[@"account"],
          base::BindPostTaskToCurrentDefault(base::BindRepeating(^{
            [account storeStatusChanged];
          })));
      if (!tangent::WakeSyncPort(port.get())) {
        [self pause];
        self->_phase = Phase::kPaused;
        [self updateStatus:@"Couldn’t start sync."];
        return;
      }
      self->_started = YES;
      [self refreshStatus];
    });
  });
}

- (void)eligibilityChanged {
  if (_phase != Phase::kRunning)
    return;
  if (_started && !_profiles.Ready())
    [self pause];
  [self connect];
}

- (void)hostsChanged:(const std::string&)profile {
  _profiles.HostsChanged(profile);
}

- (void)tabRenamed:(const std::string&)space {
  _profiles.TabsChanged(space);
}

- (void)storeStatusChanged {
  _profiles.StoresChanged();
  if (self.sheet.showingStatus)
    [self showStatus];
}

- (void)updateStatus:(NSString*)status {
  if ([_status isEqual:status])
    return;
  _status = status;
  // Do not replace the recovery key or an in-progress confirmation.
  if (self.sheet.showingStatus)
    [self showStatus];
}

- (void)refreshStatus {
  if (!_started)
    return;
  NSUInteger generation = _generation;
  dispatch_async(_queue, ^{
    NSDictionary* result = Request(@{@"op" : @"status"});
    dispatch_async(dispatch_get_main_queue(), ^{
      if (generation != self->_generation)
        return;
      if ([result[@"signedOut"] boolValue]) {
        [self leave:Leaving::kSignedOutElsewhere];
        return;
      }
      NSString* message = result[@"error"] ?: result[@"status"];
      NSDictionary* pending = result[@"deletions"];
      if (pending != self->_deletions && ![pending isEqual:self->_deletions]) {
        self->_deletions = pending;
        self->_status = nil;
      }
      [self updateStatus:message];
    });
  });
}

- (void)updateCookies:(BOOL)enabled except:(NSString*)sites {
  NSArray* exclusions = ParseExceptions(sites);
  if (!exclusions) {
    [self.sheet showError:@"Enter domains separated by commas."];
    return;
  }
  if (!_record[@"session"] || _phase == Phase::kStopping ||
      _phase == Phase::kRemoving)
    return;
  NSMutableDictionary* next = [_record mutableCopy];
  next[@"protected"] = @{@"cookies" : @(enabled), @"except" : exclusions};
  [self disconnect];
  NSUInteger generation = _generation;
  _phase = Phase::kPaused;
  [self.sheet showMessage:@"Tangent Sync"
                   detail:@"Saving sync choices…"
             allowSignOut:NO];
  dispatch_async(_queue, ^{
    Request(@{@"op" : @"stop", @"immediate" : @YES});
    bool saved = !self->_key || Store(self->_key, next);
    dispatch_async(dispatch_get_main_queue(), ^{
      if (generation != self->_generation)
        return;
      if (!saved) {
        self->_status =
            @"Sync paused. Unlock Keychain and save your choices again.";
        [self showStatus];
        return;
      }
      self->_record = next;
      self.sheet.cookies = enabled;
      self.sheet.excludedSites = exclusions;
      self->_phase = Phase::kRunning;
      self->_status = @"Connecting…";
      [self showStatus];
      [self connect];
    });
  });
}

- (void)resolveDeletions:(NSString*)token undo:(BOOL)undo {
  TangentAccountSheet* sheet = self.sheet;
  if (!_started || ![_deletions[@"token"] isEqual:token] ||
      !_profiles.Ready()) {
    [sheet showMessage:@"Review needed"
                detail:@"Sync changed while you were reviewing. Open Tangent "
                       @"Account again to see the latest changes."
          allowSignOut:NO];
    return;
  }
  NSUInteger generation = _generation;
  dispatch_async(_queue, ^{
    NSDictionary* reply = Request(@{
      @"op" : undo ? @"undo-deletes" : @"confirm-deletes",
      @"token" : token
    });
    dispatch_async(dispatch_get_main_queue(), ^{
      if (generation != self->_generation || sheet != self.sheet)
        return;
      [sheet
           showMessage:@"Tangent Sync"
                detail:
                    [reply[@"accepted"] boolValue]
                        ? (undo ? @"Restoring the items on this Mac."
                                : @"Confirmed. Sync will resume automatically.")
                        : @"The changes have been updated. Open Tangent "
                          @"Account again to review them."
          allowSignOut:NO];
    });
  });
}

- (void)signOut {
  [self leave:Leaving::kKeepData];
}

- (void)signOutAndRemoveData {
  [self leave:Leaving::kRemoveData];
}

// Ends where one can sign in again at once, or with a restart that removes the
// data. If another device or a new password signed this one out, there's no
// session left to revoke.
- (void)leave:(Leaving)how {
  namespace removal = tangent::data_removal;
  const bool remove = how == Leaving::kRemoveData;
  if (_phase == Phase::kStopping || _phase == Phase::kRemoving ||
      (!remove && !_record[@"session"]))
    return;
  [self disconnect];
  _phase = remove ? Phase::kRemoving : Phase::kStopping;
  _termination = {};
  _network.reset();
  [NSWorkspace.sharedWorkspace.notificationCenter
      removeObserver:self
                name:NSWorkspaceDidWakeNotification
              object:nil];
  _profiles.Clear();
  NSDictionary* record = _record;
  dispatch_async(_queue, ^{
    Request(@{@"op" : @"stop", @"immediate" : @YES});
    NSString* error = nil;
    if (remove && !record)
      error = @"Unlock Keychain first.";
    else if (remove &&
             !removal::Write([self folder], removal::Request::kConfirmed))
      error = @"Tangent can’t change its data folder, or other things are in "
              @"there.";
    else if (how == Leaving::kKeepData &&
             !removal::Write([self folder], removal::Request::kNone))
      // A request that couldn't be taken back earlier would still count.
      error = @"Tangent can’t change its data folder.";
    if (!error && how != Leaving::kSignedOutElsewhere && record[@"session"])
      error = Request(@{
        @"op" : @"revoke",
        @"session" : record[@"session"],
        @"email" : record[@"email"]
      })[@"error"];
    const bool signedOut = !error;
    // To this account, a Mac without data is a new device.
    NSMutableDictionary* remaining = nil;
    if (!remove) {
      remaining =
          [@{@"device" : record[@"device"], @"account" : record[@"account"]}
              mutableCopy];
      // A deliberate departure drops the membership. Every backend, even
      // one not loaded now, retires its old queue before the next join.
      remaining[@"historyMembership"] =
          how == Leaving::kKeepData
              ? NSUUID.UUID.UUIDString
              : (record[@"historyMembership"] ?: record[@"account"]);
      if (record[@"protected"])
        remaining[@"protected"] = record[@"protected"];
    }
    if (!error && self->_key &&
        !(remove ? Forget(self->_key) : Store(self->_key, remaining)))
      error = @"Couldn’t clear the session from Keychain. Retry sign-out.";
    if (remove && !error &&
        !removal::Write([self folder], removal::Request::kSignedOut))
      error = @"Tangent can’t change its data folder.";
    if (remove && error) {
      // Signed out, it can only go on. Before that, one confirmation is for one
      // attempt: it mustn't remove anything later, when the person has long
      // gone on.
      NSString* outcome =
          signedOut ? @"This Mac is signed out, but its data isn’t removed yet. "
                      @"Tangent goes on the next time it opens.\n\n"
          : removal::Write([self folder], removal::Request::kNone)
              ? @"Couldn’t sign out, so nothing was removed from this Mac. "
                @"Sync is paused until you try again or restart Tangent.\n\n"
              : @"Couldn’t sign out yet. The next time Tangent opens, it tries "
                @"again and then removes the data.\n\n";
      error = [outcome stringByAppendingString:error];
    } else if (remove) {
      RestartToRemoveData();
    }
    dispatch_async(dispatch_get_main_queue(), ^{
      NSString* status =
          how == Leaving::kKeepData
              ? @"Signed out. Your local data stays on this Mac."
              : @"This Mac was signed out. Your local data stays here.";
      self->_phase = error ? Phase::kPaused : Phase::kIdle;
      self->_status = error ?: status;
      if (!error) {
        self->_profiles.SignOut();
        self->_record = remaining;
      }
      if (!error && how == Leaving::kKeepData && Manager()) {
        for (auto* entry : VisibleProfiles(Manager())) {
          auto* profile = Manager()->GetProfileByPath(entry->GetPath());
          if (profile && profile->IsRegularProfile() && !profile->IsOffTheRecord()) {
            auto membership = SysNSStringToUTF8(remaining[@"historyMembership"]);
            tangent::StoreSync::LeaveHistory(profile, membership);
            tangent::StoreSync::LeavePreferences(profile, membership);
          }
        }
      }
      if (error || !self.sheet) {
        [self showStatus];
        if (remove)
          [self presentItself];  // nobody may think that it's all gone
        return;
      }
      [self.sheet showMessage:@"Tangent Sync" detail:status allowSignOut:NO];
      self->_status = nil;
    });
  });
}
@end

namespace tangent::account {
void Start(uint8_t service) {
  const auto* cmd = base::CommandLine::ForCurrentProcess();
  if (coordinator || !Manager())
    return;
  bool lab = false;
#if !defined(OFFICIAL_BUILD)
  lab = service == 2 && cmd->HasSwitch("tangent-sync-lab") &&
        !cmd->GetSwitchValuePath("user-data-dir").empty();
#endif
  if (cmd->HasSwitch(syncer::kDisableSync) ||
      cmd->HasSwitch(syncer::kSyncServiceURL) || (service != 1 && !lab)) {
    // A confirmed removal can't sign out here. It mustn't wait for a start that
    // can, because the person goes on with this data until then.
    base::ThreadPool::PostTask(
        FROM_HERE, {base::MayBlock()},
        base::BindOnce(
            [](base::FilePath folder) {
              if (data_removal::Read(folder) ==
                  data_removal::Request::kConfirmed)
                data_removal::Write(folder, data_removal::Request::kNone);
            },
            Manager()->user_data_dir()));
    return;
  }
  coordinator = [TangentAccount new];
  coordinator.lab = lab;
  [coordinator restore:SysUTF8ToNSString(Manager()->user_data_dir().value())];
}

void SpaceHostsChanged(const std::string& restored_profile) {
  [coordinator hostsChanged:restored_profile];
}

void TabRenamed(const std::string& space) {
  [coordinator tabRenamed:space];
}

void SignedInTo(content::WebContents* page, const GURL& form) {
  if (!coordinator || !page || page->GetBrowserContext()->IsOffTheRecord())
    return;
  auto* profile = Profile::FromBrowserContext(page->GetBrowserContext());
  // The page may have gone on to the site that the sign-in was for.
  [coordinator person:profile signedInTo:form];
  [coordinator person:profile signedInTo:page->GetLastCommittedURL()];
}

bool CanOfferSignIn() {
  return [coordinator canOfferSignIn];
}

base::CallbackListSubscription ObserveAccountSheet(base::RepeatingClosure changed) {
  return SheetChanges().Add(std::move(changed));
}

void Present(gfx::NativeWindow owner, bool onboarding) {
  NSWindow* parent = owner.GetNativeNSWindow();
  if (coordinator) {
    if (onboarding && !CanOfferSignIn())
      return;
    [coordinator presentIn:parent unavailable:nil onboarding:onboarding];
    return;
  }
  // Settings always has an account entry. A disabled service must not
  // collect credentials, access Keychain, or create a network client.
  const auto* command = base::CommandLine::ForCurrentProcess();
  NSString* reason =
      command->HasSwitch(syncer::kDisableSync) ||
              command->HasSwitch(syncer::kSyncServiceURL)
          ? @"Sync is disabled for this session. Your data stays on this Mac."
          : @"Sync isn’t configured in this build. Your profiles, spaces and "
            @"bookmarks stay on this Mac.";
  [[TangentAccount new] presentIn:parent unavailable:reason onboarding:onboarding];
}
}  // namespace tangent::account
