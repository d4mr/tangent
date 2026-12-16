// Copyright 2026 The Tangent Authors
#import "tangent/browser/sync/tangent_account_mac.h"

#import <AppKit/AppKit.h>
#import <Security/Security.h>

#include <cmath>
#include <set>
#include "base/strings/string_util.h"
#include "chrome/browser/password_manager/factories/profile_password_store_factory.h"
#include "components/autofill/core/browser/data_manager/payments/payments_data_manager.h"
#include "components/autofill/core/browser/data_model/payments/credit_card.h"
#include "components/autofill/core/browser/data_model/payments/iban.h"
#include "components/password_manager/core/browser/password_store/password_store_change.h"
#include "components/password_manager/core/browser/password_store/password_store_consumer.h"
#include "components/password_manager/core/browser/password_store/password_store_interface.h"
#include "components/password_manager/core/browser/password_store/stored_credential.h"
#include "components/password_manager/core/common/password_manager_pref_names.h"
#include "content/public/browser/storage_partition.h"
#include "mojo/public/cpp/bindings/receiver.h"
#include "net/base/registry_controlled_domains/registry_controlled_domain.h"
#include "net/cookies/canonical_cookie.h"
#include "net/cookies/cookie_change_dispatcher.h"
#include "net/cookies/cookie_options.h"
#include "net/device_bound_sessions/session_key.h"
#include "services/network/public/mojom/cookie_manager.mojom.h"
#include "services/network/public/mojom/device_bound_sessions.mojom.h"

#include "base/auto_reset.h"
#include "base/callback_list.h"
#include "base/check_is_test.h"
#include "base/command_line.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/strings/sys_string_conversions.h"
#include "base/supports_user_data.h"
#include "base/task/bind_post_task.h"
#include "base/task/cancelable_task_tracker.h"
#include "base/uuid.h"
#include "chrome/browser/autofill/personal_data_manager_factory.h"
#include "chrome/browser/bookmarks/bookmark_model_factory.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/content_settings/host_content_settings_map_factory.h"
#include "chrome/browser/history/history_service_factory.h"
#include "chrome/browser/profiles/keep_alive/profile_keep_alive_types.h"
#include "chrome/browser/profiles/keep_alive/scoped_profile_keep_alive.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/search_engines/template_url_service_factory.h"
#include "chrome/browser/spellchecker/spellcheck_custom_dictionary.h"
#include "chrome/browser/spellchecker/spellcheck_factory.h"
#include "chrome/browser/spellchecker/spellcheck_service.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "chrome/browser/webdata_services/web_data_service_factory.h"
#include "components/autofill/core/browser/data_manager/addresses/address_data_manager.h"
#include "components/autofill/core/browser/data_manager/personal_data_manager.h"
#include "components/autofill/core/browser/data_model/addresses/autofill_profile.h"
#include "components/autofill/core/browser/webdata/autocomplete/autocomplete_table.h"
#include "components/autofill/core/browser/webdata/autofill_webdata_backend.h"
#include "components/autofill/core/browser/webdata/autofill_webdata_service.h"
#include "components/autofill/core/browser/webdata/autofill_webdata_service_observer.h"
#include "components/bookmarks/common/bookmark_metrics.h"
#include "components/content_settings/core/browser/host_content_settings_map.h"
#include "components/history/core/browser/history_service.h"
#include "components/history/core/browser/history_service_observer.h"
#include "components/keyed_service/core/service_access_type.h"
#include "components/prefs/pref_service.h"
#include "components/search_engines/template_url.h"
#include "components/search_engines/template_url_service.h"
#include "components/search_engines/template_url_service_observer.h"
#include "components/sync/base/command_line_switches.h"
#include "components/sync/service/sync_prefs.h"
#include "components/webdata/common/web_database.h"
#include "content/public/browser/host_zoom_map.h"
#include "content/public/browser/web_contents.h"
#include "extensions/browser/api/storage/storage_area_namespace.h"
#include "extensions/browser/api/storage/storage_frontend.h"
#include "extensions/browser/disable_reason.h"
#include "extensions/browser/extension_prefs.h"
#include "extensions/browser/extension_registrar.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/browser/extension_system.h"
#include "extensions/browser/management_policy.h"
#include "extensions/common/extension.h"
#include "extensions/common/permissions/permissions_data.h"
#include "net/base/network_change_notifier.h"
#include "sql/transaction.h"
#include "tangent/browser/profile_directory.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#include "tangent/browser/ui/views/tangent_settings_controller.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "third_party/blink/public/common/page/page_zoom.h"
#include "url/origin.h"

#include "tangent/browser/sync/tangent_account_sheet_mac.inc"

namespace {
bool Text(id value) {
  return [value isKindOfClass:NSString.class] && [value length] > 0;
}

bool UUID(id value) {
  return Text(value) &&
         base::Uuid::ParseLowercase(base::SysNSStringToUTF8(value)).is_valid();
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
// No path from LabRequestForTesting or the ordinary request API reaches it.
NSDictionary* ProtectedRequest(NSDictionary* request,
                               NSDictionary* owner,
                               NSDictionary* __strong* effects) {
  if (!owner)
    return Request(request);
  NSData* input = [NSJSONSerialization dataWithJSONObject:request
                                                  options:0
                                                    error:nil];
  NSData* models = [NSJSONSerialization dataWithJSONObject:owner
                                                   options:0
                                                     error:nil];
  NSMutableData* output = [NSMutableData data];
  NSMutableData* writes = [NSMutableData data];
  auto collect = [](void* context, const uint8_t* bytes, size_t count) {
    [(__bridge NSMutableData*)context appendBytes:bytes length:count];
  };
  if (input && models) {
    tangent::gpui_bridge_internal::g_api.sync_models(
        static_cast<const uint8_t*>(input.bytes), input.length,
        static_cast<const uint8_t*>(models.bytes), models.length,
        (__bridge void*)output, collect, (__bridge void*)writes, collect);
  }
  id result = output.length ? [NSJSONSerialization JSONObjectWithData:output
                                                              options:0
                                                                error:nil]
                            : nil;
  id pending = writes.length ? [NSJSONSerialization JSONObjectWithData:writes
                                                               options:0
                                                                 error:nil]
                             : nil;
  [writes resetBytesInRange:NSMakeRange(0, writes.length)];
  if (effects && [pending isKindOfClass:NSDictionary.class])
    *effects = pending;
  return [result isKindOfClass:NSDictionary.class]
             ? result
             : @{@"error" : @"Couldn’t sync protected data."};
}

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
      (record[@"session"] &&
       (![record[@"session"] isKindOfClass:NSDictionary.class] ||
        ![record[@"session"][@"account"] isEqual:record[@"account"]] ||
        !Text(record[@"email"]))))
    return nil;
  return record;
}
}  // namespace

#include "tangent/browser/sync/bookmarks_mac.inc"
#include "tangent/browser/sync/history_mac.inc"

#include "tangent/browser/sync/addresses_mac.inc"
#include "tangent/browser/sync/form_history_mac.inc"
#include "tangent/browser/sync/site_settings_mac.inc"

#include "tangent/browser/sync/extras_mac.inc"

// The snapshot consumes the profile adapters above.
#include "tangent/browser/sync/browser_models_mac.inc"
#include "tangent/browser/sync/protected_cookies_mac.inc"
#include "tangent/browser/sync/protected_models_mac.inc"

namespace {
struct ProfileStores {
  std::unique_ptr<AccountPasswords> passwords;
  std::unique_ptr<AccountPayments> payments;
  std::unique_ptr<AccountCookies> cookies;
};

// Load regular profiles one at a time without creating a browser or a tab.
// Release the pin before Chromium retires a profile or its manager.
class SyncProfiles : public ProfileManagerObserver {
 public:
  bool Ready() {
    auto* manager = Manager();
    if (!manager || loading_)
      return false;
    if (!observation_.IsObserving())
      observation_.Observe(manager);
    for (auto* entry : VisibleProfiles(manager)) {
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
      if (!pins_.contains(path))
        Pin(profile);
    }
    return true;
  }
  // Called only after Snapshot has admitted the entire set of profiles.
  NSDictionary* ReadStores(NSDictionary* record) {
    if (!record[@"protected"])
      return nil;
    NSMutableDictionary* models = [NSMutableDictionary dictionary];
    for (auto* entry : VisibleProfiles(Manager())) {
      auto path = entry->GetPath();
      auto* profile = Manager()->GetProfileByPath(path);
      if (!profile || !pins_.contains(path) || !profile->IsRegularProfile() ||
          profile->IsOffTheRecord() || tangent::ProfileDeletionPending(path))
        continue;
      auto& owner = stores_[path];
      NSMutableDictionary* model = [NSMutableDictionary dictionary];
      if (PasswordPolicy(profile)) {
        if (!owner.passwords)
          owner.passwords = std::make_unique<AccountPasswords>(profile);
        owner.passwords->Read(model);
      } else
        owner.passwords.reset();
      auto* data =
          autofill::PersonalDataManagerFactory::GetForBrowserContext(profile);
      if (data && data->IsDataLoaded() &&
          data->payments_data_manager().IsAutofillPaymentMethodsEnabled()) {
        if (!owner.payments)
          owner.payments =
              std::make_unique<AccountPayments>(data->payments_data_manager());
        owner.payments->Read(model);
      } else
        owner.payments.reset();
      if ([record[@"protected"][@"cookies"] boolValue]) {
        if (!owner.cookies)
          owner.cookies =
              std::make_unique<AccountCookies>(record[@"protected"][@"except"]);
        owner.cookies->Read(profile, model);
      }
      models[SysUTF8ToNSString(path.BaseName().value())] = model;
    }
    return @{@"account" : record[@"account"], @"models" : models};
  }
  void ApplyStores(NSDictionary* before, NSDictionary* effects) {
    if (!before || !Manager())
      return;
    for (auto* entry : VisibleProfiles(Manager())) {
      auto path = entry->GetPath();
      NSString* id = SysUTF8ToNSString(path.BaseName().value());
      NSDictionary* model = before[@"models"][id];
      auto* profile = Manager()->GetProfileByPath(path);
      auto it = stores_.find(path);
      if (!model || !profile || it == stores_.end() ||
          !profile->IsRegularProfile() || profile->IsOffTheRecord() ||
          tangent::ProfileDeletionPending(path) ||
          syncer::SyncPrefs(profile->GetPrefs()).IsSyncClientDisabledByPolicy())
        continue;
      auto& owner = it->second;
      if (owner.passwords && PasswordPolicy(profile))
        owner.passwords->Apply(model, effects[id]);
      if (owner.payments)
        owner.payments->Apply(model, effects[id]);
      if (owner.cookies)
        owner.cookies->Apply(profile, model, effects[id]);
    }
  }
  void ClearStores() { stores_.clear(); }
  void Clear() {
    ClearStores();
    weak_factory_.InvalidateWeakPtrs();
    loading_ = false;
    observation_.Reset();
    pins_.clear();
  }
  void OnProfileMarkedForPermanentDeletion(Profile* profile) override {
    if (profile->IsRegularProfile() && !profile->IsOffTheRecord())
      [removedProfiles
          addObject:SysUTF8ToNSString(profile->GetPath().BaseName().value())];
    stores_.erase(profile->GetPath());
    pins_.erase(profile->GetPath());
  }
  void OnProfileManagerDestroying() override { Clear(); }

 private:
  void Pin(Profile* profile) {
    if (profile->IsRegularProfile() && !profile->IsOffTheRecord() &&
        !tangent::ProfileDeletionPending(profile->GetPath())) {
      if (auto pin = ScopedProfileKeepAlive::TryAcquire(
              profile, ProfileKeepAliveOrigin::kAppWindow))
        pins_[profile->GetPath()] = std::move(pin);
    }
  }
  void Loaded(base::FilePath path, Profile* profile) {
    loading_ = false;
    if (Manager() && profile && profile->GetPath() == path)
      Pin(profile);
  }
  bool loading_ = false;
  std::map<base::FilePath, std::unique_ptr<ScopedProfileKeepAlive>> pins_;
  std::map<base::FilePath, ProfileStores> stores_;
  base::ScopedObservation<ProfileManager, ProfileManagerObserver> observation_{
      this};
  base::WeakPtrFactory<SyncProfiles> weak_factory_{this};
};

enum class Phase {
  kRestoring,
  kIdle,
  kSigningIn,
  kRunning,
  kStopping,
  kPaused
};
}  // namespace

@interface TangentAccount : NSObject <TangentAccountActions>
@property(nonatomic, strong) TangentAccountSheet* sheet;
@property(nonatomic) BOOL lab;
- (void)restore:(NSString*)directory;
- (void)presentIn:(NSWindow*)parent unavailable:(NSString*)reason;
- (void)wake:(NSNotification*)event;
@end

namespace {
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
  dispatch_queue_t _queue;
  NSString* _directory;
  NSDictionary* _key;
  NSDictionary* _record;
  NSString* _status;
  NSDictionary* _deletions;
  NSString* _recovery;
  Phase _phase;
  BOOL _started;
  NSTimer* _timer;
  NSUInteger _generation;
  SyncProfiles _profiles;
  std::unique_ptr<AccountNetworkObserver> _network;
}
@synthesize sheet = _sheet;
@synthesize lab = _lab;

// Capture the parent once. A reply must never follow the key window to
// another browser or populate a subsequently opened draft.
- (void)presentIn:(NSWindow*)parent unavailable:(NSString*)reason {
  if (!parent || parent.attachedSheet || parent.sheetParent || self.sheet)
    return;
  TangentAccountSheet* sheet =
      [[TangentAccountSheet alloc] initWithActions:self lab:self.lab];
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
  [NSNotificationCenter.defaultCenter addObserver:self
                                         selector:@selector(parentClosing:)
                                             name:NSWindowWillCloseNotification
                                           object:parent];
  __weak NSWindow* owner = parent;
  [parent beginSheet:sheet
      completionHandler:^(NSModalResponse) {
        [NSNotificationCenter.defaultCenter
            removeObserver:self
                      name:NSWindowWillCloseNotification
                    object:owner];
        [sheet clearDraft];
        if (self.sheet == sheet)
          self.sheet = nil;
      }];
}

- (void)parentClosing:(NSNotification*)notification {
  NSWindow* parent = notification.object;
  TangentAccountSheet* sheet = self.sheet;
  if (sheet && sheet.sheetParent == parent) {
    [sheet clearDraft];
    [parent endSheet:sheet];
  }
}

- (void)showStatus {
  if (_recovery) {
    [self.sheet
         showMessage:@"Save your recovery key"
              detail:[NSString
                         stringWithFormat:
                             @"Keep this key somewhere safe. It can help you "
                             @"regain access to your account.\n\n%@\n\n%@",
                             _recovery, _status]
        allowSignOut:NO];
    if (self.sheet)
      _recovery = nil;
  } else if (_phase == Phase::kIdle) {
    [self.sheet showEmail];
  } else {
    self.sheet.deletions = _deletions;
    [self.sheet showMessage:@"Tangent Sync"
                     detail:_status ?: @"Connecting…"
               allowSignOut:_record[@"session"] && _phase != Phase::kStopping];
  }
}

- (void)restore:(NSString*)directory {
  _directory = directory;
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
      record = Request(@{@"op" : @"device"});
    dispatch_async(dispatch_get_main_queue(), ^{
      self->_record = record;
      if (!record[@"device"]) {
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

- (void)sendCode:(NSString*)email recovery:(BOOL)recovery {
  TangentAccountSheet* sheet = self.sheet;
  dispatch_async(_queue, ^{
    NSDictionary* result = Request(
        @{@"op" : recovery ? @"recovery-code" : @"code", @"email" : email});
    dispatch_async(dispatch_get_main_queue(), ^{
      if (sheet != self.sheet)
        return;
      if (result[@"error"])
        [sheet showError:result[@"error"]];
      else
        [sheet showCode:nil];
    });
  });
}

- (void)authenticate:(NSString*)operation
               email:(NSString*)email
            password:(NSString*)password
                code:(NSString*)code
                 key:(NSString*)key {
  if (_phase != Phase::kIdle)
    return;
  _phase = Phase::kSigningIn;
  _status = @"Signing in…";
  TangentAccountSheet* sheet = self.sheet;
  NSDictionary* previous = _record;
  NSDictionary* choices =
      @{@"cookies" : @(sheet.cookies), @"except" : sheet.excludedSites ?: @[]};
  dispatch_async(_queue, ^{
    NSDictionary* result = Request(@{
      @"op" : operation,
      @"key" : key ?: NSNull.null,
      @"email" : email,
      @"password" : password,
      @"code" : code ?: NSNull.null,
      @"device" : previous[@"device"]
    });
    NSDictionary* session = result[@"session"];
    NSString* error = result[@"error"];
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
      else if (self.sheet == sheet) {
        [sheet showEmail];
        [sheet showError:error];
      } else {
        [self showStatus];
      }
    });
  });
}

- (void)recover:(NSString*)email
           code:(NSString*)code
            key:(NSString*)key
       password:(NSString*)password {
  [self authenticate:@"recover"
               email:email
            password:password
                code:code
                 key:key];
}

- (void)enableSync:(NSString*)email
              code:(NSString*)code
          password:(NSString*)password {
  [self authenticate:@"create" email:email password:password code:code key:nil];
}

- (void)login:(NSString*)email
     password:(NSString*)password
         code:(NSString*)code {
  [self authenticate:@"login" email:email password:password code:code key:nil];
}

- (void)wake:(NSNotification*)event {
  if (_phase != Phase::kRunning || !_started)
    return;
  dispatch_async(_queue, ^{
    Request(@{@"op" : @"wake"});
  });
}

- (void)start {
  _network = std::make_unique<AccountNetworkObserver>(self);
  [NSWorkspace.sharedWorkspace.notificationCenter
      addObserver:self
         selector:@selector(wake:)
             name:NSWorkspaceDidWakeNotification
           object:nil];
  removedSpaces = [NSMutableOrderedSet orderedSet];
  removedProfiles = [NSMutableOrderedSet orderedSet];
  _phase = Phase::kRunning;
  _status = @"Connecting…";
  [self showStatus];
  [self tick];
}

// Don't start the Live thread (including its persisted outbox) until
// every participating profile has loaded and passed the policy check.
- (void)connect {
  NSDictionary* request = @{
    @"op" : @"start",
    @"directory" : _directory,
    @"session" : _record[@"session"]
  };
  NSDictionary* choices = _record[@"protected"];
  NSDictionary* owner = choices ? @{
    @"account" : _record[@"account"],
    @"cookies" : choices[@"cookies"],
    @"except" : choices[@"except"]
  }
                                : nil;
  NSUInteger generation = ++_generation;
  dispatch_async(_queue, ^{
    NSDictionary* result = ProtectedRequest(request, owner, nullptr);
    dispatch_async(dispatch_get_main_queue(), ^{
      if (generation != self->_generation)
        return;
      self->_started = !result[@"error"];
      if (!self->_started) {
        self->_phase = Phase::kPaused;
        [self updateStatus:result[@"error"]];
      }
      [self tick];
    });
  });
}

- (void)updateStatus:(NSString*)status {
  if ([_status isEqual:status])
    return;
  _status = status;
  // Do not replace the recovery key or an in-progress confirmation.
  if (self.sheet.showingStatus)
    [self showStatus];
}

- (void)schedule {
  if (_phase == Phase::kRunning)
    _timer = [NSTimer scheduledTimerWithTimeInterval:1
                                              target:self
                                            selector:@selector(timerFired:)
                                            userInfo:nil
                                             repeats:NO];
}
- (void)timerFired:(NSTimer*)timer {
  if (_timer == timer)
    [self tick];
}
- (void)tick {
  if (_phase != Phase::kRunning)
    return;
  NSDictionary* facts = _profiles.Ready() ? Snapshot() : nil;
  if (!facts) {
    if (_started) {
      _started = NO;
      _profiles.ClearStores();
      dispatch_async(_queue, ^{
        Request(@{@"op" : @"stop"});
      });
    }
    _deletions = nil;
    [self updateStatus:@"Waiting for eligible profiles."];
    [self schedule];
    return;
  }
  if (!_started) {
    [self connect];
    return;
  }
  NSUInteger generation = _generation;
  NSDictionary* owner = _profiles.ReadStores(_record);
  dispatch_async(_queue, ^{
    NSDictionary* effects = nil;
    NSDictionary* result = ProtectedRequest(facts, owner, &effects);
    dispatch_async(dispatch_get_main_queue(), ^{
      if (generation != self->_generation)
        return;
      NSDictionary* review = [result[@"review"] firstObject];
      NSString* message = result[@"error"] ?: result[@"status"];
      if (review) {
        NSString* guidance = [review[@"part"] isEqual:@"space"]
                                 ? @"Review its tabs and remove the space from "
                                   @"the sidebar to continue."
                                 : @"Move its spaces, then remove the profile "
                                   @"in Settings to continue.";
        message = [NSString
            stringWithFormat:@"“%@” was removed on another device. %@",
                             review[@"title"], guidance];
      } else if ([result[@"deferred"] boolValue]) {
        message = @"Some changes couldn’t be applied. Local data was kept.";
      }
      NSDictionary* pending = result[@"deletions"];
      if (pending != self->_deletions && ![pending isEqual:self->_deletions]) {
        self->_deletions = pending;
        self->_status = nil;
      }
      [self updateStatus:message];
      self->_profiles.ApplyStores(owner, effects);
      Apply(facts, result);
      [self schedule];
    });
  });
}

- (void)devicesRemovingOthersWithPassword:(NSString*)password {
  NSDictionary* record = _record;
  TangentAccountSheet* sheet = self.sheet;
  if (!_started || !record[@"session"]) {
    [sheet showMessage:@"Devices"
                detail:@"Connect to sync to check your devices."
          allowSignOut:NO];
    return;
  }
  NSUInteger generation = _generation;
  dispatch_async(_queue, ^{
    NSDictionary* result = Request(@{
      @"op" : password ? @"revoke-others" : @"devices",
      @"password" : password ?: NSNull.null,
      @"email" : record[@"email"],
      @"session" : record[@"session"]
    });
    dispatch_async(dispatch_get_main_queue(), ^{
      if (generation != self->_generation || sheet != self.sheet)
        return;
      if (result[@"error"])
        [sheet showMessage:@"Devices" detail:result[@"error"] allowSignOut:NO];
      else
        [sheet showDevices:result[@"devices"]];
    });
  });
}

- (void)updateCookies:(BOOL)enabled except:(NSString*)sites {
  NSArray* exclusions = ParseExceptions(sites);
  if (!exclusions) {
    [self.sheet showError:@"Enter domains separated by commas."];
    return;
  }
  if (!_record[@"session"] || _phase == Phase::kStopping)
    return;
  NSMutableDictionary* next = [_record mutableCopy];
  next[@"protected"] = @{@"cookies" : @(enabled), @"except" : exclusions};
  NSUInteger generation = ++_generation;
  [_timer invalidate];
  _profiles.ClearStores();
  _phase = Phase::kPaused;
  _started = NO;
  _deletions = nil;
  [self.sheet showMessage:@"Tangent Sync"
                   detail:@"Saving sync choices…"
             allowSignOut:NO];
  dispatch_async(_queue, ^{
    Request(@{@"op" : @"stop"});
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
      [self tick];
    });
  });
}

- (void)resolveDeletions:(NSString*)token undo:(BOOL)undo {
  TangentAccountSheet* sheet = self.sheet;
  if (!_started || ![_deletions[@"token"] isEqual:token] || !Snapshot()) {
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
  if (!_record[@"session"] || _phase == Phase::kStopping)
    return;
  ++_generation;
  _phase = Phase::kStopping;
  _network.reset();
  [NSWorkspace.sharedWorkspace.notificationCenter
      removeObserver:self
                name:NSWorkspaceDidWakeNotification
              object:nil];
  _deletions = nil;
  [_timer invalidate];
  _profiles.Clear();
  removedSpaces = removedProfiles = nil;
  NSDictionary* record = _record;
  dispatch_async(_queue, ^{
    Request(@{@"op" : @"stop"});
    NSDictionary* result = Request(@{
      @"op" : @"revoke",
      @"session" : record[@"session"],
      @"email" : record[@"email"]
    });
    NSMutableDictionary* remaining =
        [@{@"device" : record[@"device"], @"account" : record[@"account"]}
            mutableCopy];
    if (record[@"protected"])
      remaining[@"protected"] = record[@"protected"];
    NSString* error = result[@"error"];
    if (!error && self->_key && !Store(self->_key, remaining))
      error = @"Couldn’t clear the session from Keychain. Retry sign-out.";
    dispatch_async(dispatch_get_main_queue(), ^{
      self->_phase = Phase::kPaused;
      if (!error)
        self->_record = remaining;
      self->_status = error
                          ?: @"Signed out. Your local data stays on this Mac. "
                             @"Restart Tangent to sign in again.";
      [self showStatus];
    });
  });
}
@end

namespace tangent::account {
namespace {
TangentAccount* coordinator;
}

NSDictionary* LabRequestForTesting(NSDictionary* input) {
  CHECK_IS_TEST();
#if !defined(OFFICIAL_BUILD)
  if (!coordinator &&
      base::CommandLine::ForCurrentProcess()->HasSwitch("tangent-sync-lab") &&
      tangent::gpui_bridge_internal::g_api.account_service() == 2) {
    static dispatch_queue_t requests =
        dispatch_queue_create("tangent.test.sync", DISPATCH_QUEUE_SERIAL);
    __block NSDictionary* result = nil;
    dispatch_sync(requests, ^{
      result = Request(input);
    });
    return result;
  }
#endif
  return nil;
}

NSDictionary* SnapshotForTesting() {
  CHECK_IS_TEST();
  return Snapshot();
}

void ApplyForTesting(NSDictionary* before, NSDictionary* result) {
  CHECK_IS_TEST();
  Apply(before, result);
}

void Start(uint8_t service) {
  const auto* cmd = base::CommandLine::ForCurrentProcess();
  if (coordinator || !Manager() || cmd->HasSwitch(syncer::kDisableSync) ||
      cmd->HasSwitch(syncer::kSyncServiceURL))
    return;
  bool lab = false;
#if !defined(OFFICIAL_BUILD)
  lab = service == 2 && cmd->HasSwitch("tangent-sync-lab") &&
        !cmd->GetSwitchValuePath("user-data-dir").empty();
#endif
  if (service != 1 && !lab)
    return;
  coordinator = [TangentAccount new];
  coordinator.lab = lab;
  [coordinator restore:SysUTF8ToNSString(Manager()->user_data_dir().value())];
}

void SpaceRemoved(const std::string& id) {
  [removedSpaces addObject:SysUTF8ToNSString(id)];
}

void Present(gfx::NativeWindow owner) {
  NSWindow* parent = owner.GetNativeNSWindow();
  if (coordinator) {
    [coordinator presentIn:parent unavailable:nil];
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
  [[TangentAccount new] presentIn:parent unavailable:reason];
}
}  // namespace tangent::account
