// Copyright 2026 The Tangent Authors
#import "tangent/browser/sync/tangent_account_mac.h"

#import <AppKit/AppKit.h>
#import <Security/Security.h>

#include "base/command_line.h"
#include "base/functional/bind.h"
#include "base/strings/sys_string_conversions.h"
#include "base/uuid.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/sync/sync_service_factory.h"
#include "components/prefs/pref_service.h"
#include "components/sync/base/command_line_switches.h"
#include "components/sync/service/sync_prefs.h"
#include "components/sync/service/sync_user_settings.h"

#include "tangent/browser/sync/tangent_account_sheet_mac.inc"

namespace {
constexpr char kPartition[] = "tangent.sync.partition";
using Reply = void (^)(NSInteger, NSDictionary*);

bool Text(id value) {
  return [value isKindOfClass:NSString.class] && [value length] > 0;
}

bool UUID(id value) {
  return Text(value) &&
         base::Uuid::ParseLowercase(base::SysNSStringToUTF8(value)).is_valid();
}

bool ValidGrant(NSDictionary* grant) {
  NSString* token = grant[@"token"];
  return Text(grant[@"account"]) && UUID(grant[@"id"]) && Text(token) &&
         token.length == 64 &&
         [token rangeOfCharacterFromSet:
                    [NSCharacterSet
                        characterSetWithCharactersInString:@"0123456789abcdef"]
                        .invertedSet]
                 .location == NSNotFound;
}

Profile* Primary() {
  ProfileManager* manager =
      g_browser_process ? g_browser_process->profile_manager() : nullptr;
  if (!manager || g_browser_process->IsShuttingDown())
    return nullptr;
  return manager->GetProfileByPath(
      manager->user_data_dir().Append(ProfileManager::GetInitialProfileDir()));
}

bool Allowed(Profile* profile) {
  const auto* cmd = base::CommandLine::ForCurrentProcess();
  return profile && profile->IsRegularProfile() && !profile->IsOffTheRecord() &&
         !cmd->HasSwitch(syncer::kDisableSync) &&
         !cmd->HasSwitch(syncer::kSyncServiceURL) &&
         !syncer::SyncPrefs(profile->GetPrefs()).IsSyncClientDisabledByPolicy();
}

// The device grant is never copied to preferences, Rust, or the web session.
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

}  // namespace

// One coordinator for all windows. Only the atomic bearer accessor is used
// from the sync sequence. A signed-out engine is never rebound to a new user.
@interface TangentAccount
    : NSObject <NSURLSessionTaskDelegate, TangentAccountActions>
@property(nonatomic, strong) TangentAccountSheet* sheet;
@property(nonatomic, copy) NSString* origin;
@property(nonatomic, copy) NSDictionary* key;
@property(nonatomic, copy) NSDictionary* grant;
@property(atomic, copy) NSString* bearer;
@property(nonatomic, strong) NSURLSession* session;
@property(nonatomic, strong) NSTimer* timer;
@property(nonatomic) BOOL busy;
@property(nonatomic) BOOL stopped;
@property(nonatomic) BOOL lab;
- (void)restore;
- (void)present;
@end

@implementation TangentAccount
@synthesize sheet = _sheet;
@synthesize origin = _origin;
@synthesize key = _key;
@synthesize grant = _grant;
@synthesize bearer = _bearer;
@synthesize session = _session;
@synthesize timer = _timer;
@synthesize busy = _busy;
@synthesize stopped = _stopped;
@synthesize lab = _lab;

- (void)URLSession:(NSURLSession*)session
                          task:(NSURLSessionTask*)task
    willPerformHTTPRedirection:(NSHTTPURLResponse*)response
                    newRequest:(NSURLRequest*)request
             completionHandler:(void (^)(NSURLRequest*))handler {
  handler(nil);
}

- (void)request:(NSString*)method
           path:(NSString*)path
           body:(NSDictionary*)body
          token:(NSString*)token
          reply:(Reply)reply {
  NSURL* url = [NSURL URLWithString:[self.origin stringByAppendingString:path]];
  NSMutableURLRequest* request = [NSMutableURLRequest requestWithURL:url];
  request.HTTPMethod = method;
  request.timeoutInterval = 20;
  request.HTTPShouldHandleCookies = NO;
  [request setValue:@"browser" forHTTPHeaderField:@"X-Tangent-Client"];
  if (token)
    [request setValue:[@"Bearer " stringByAppendingString:token]
        forHTTPHeaderField:@"Authorization"];
  if (body) {
    [request setValue:@"application/json" forHTTPHeaderField:@"Content-Type"];
    request.HTTPBody = [NSJSONSerialization dataWithJSONObject:body
                                                       options:0
                                                         error:nil];
  }
  [[self.session
      dataTaskWithRequest:request
        completionHandler:^(NSData* data, NSURLResponse* response,
                            NSError* error) {
          NSInteger status =
              error ? 0 : ((NSHTTPURLResponse*)response).statusCode;
          id value = data.length && data.length <= 65536
                         ? [NSJSONSerialization JSONObjectWithData:data
                                                           options:0
                                                             error:nil]
                         : nil;
          reply(status, [value isKindOfClass:NSDictionary.class] ? value : nil);
        }] resume];
}

// Capture the parent once. A reply must never follow the key window to
// another browser or populate a subsequently opened draft.
- (void)openSheet:(void (^)(void))prepare {
  NSWindow* parent = NSApp.keyWindow ?: NSApp.mainWindow;
  if (!parent || parent.attachedSheet || parent.sheetParent || self.sheet)
    return;
  TangentAccountSheet* sheet =
      [[TangentAccountSheet alloc] initWithActions:self lab:self.lab];
  self.sheet = sheet;
  prepare();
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

- (void)notice:(NSString*)message {
  self.busy = NO;
  [self.sheet showMessage:@"Tangent Sync" detail:message allowSignOut:NO];
}

- (void)backgroundNotice:(NSString*)message {
  self.busy = NO;
  [self openSheet:^{
    [self notice:message];
  }];
}

- (void)signOut {
  if (self.grant)
    [self stop];
}

- (void)revoke:(NSDictionary*)grant done:(void (^)(BOOL))done {
  [self request:@"DELETE"
           path:[@"/v1/account/devices/" stringByAppendingString:grant[@"id"]]
           body:nil
          token:grant[@"token"]
          reply:^(NSInteger status, NSDictionary* result) {
            done(status == 401 || status == 404 ||
                 (status == 200 && [result[@"revoked"] isEqual:grant[@"id"]]));
          }];
}

- (void)stop {
  NSDictionary* old = self.grant;
  BOOL background = !self.sheet;
  self.bearer = nil;
  self.grant = nil;
  self.stopped = YES;
  self.busy = YES;
  [self.timer invalidate];
  self.timer = nil;
  NSDictionary* key = self.key;
  dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
    if (key)
      SecItemDelete((__bridge CFDictionaryRef)key);
    NSData* data = nil;
    bool removed = !key || Read(key, &data) == errSecItemNotFound;
    dispatch_async(dispatch_get_main_queue(), ^{
      [self revoke:old
              done:^(BOOL revoked) {
                void (^notify)(NSString*) = ^(NSString* message) {
                  if (background)
                    [self backgroundNotice:message];
                  else
                    [self notice:message];
                };
                if (!removed) {
                  notify(@"Sync stopped. Keychain removal failed. Remove "
                         @"the Tangent Sync item before restarting.");
                } else if (!revoked) {
                  notify(@"Sync stopped locally. Use Manage Tangent "
                         @"Devices to revoke this session online.");
                } else {
                  notify(@"Signed out. Local data stays on this Mac. "
                         @"Restart Tangent before signing in again.");
                }
              }];
    });
  });
}

- (void)refresh {
  NSDictionary* grant = self.grant;
  if (!grant || self.busy)
    return;
  Profile* profile = Primary();
  if (!Allowed(profile)) {
    self.bearer = nil;
    return;
  }
  [self request:@"POST"
           path:@"/v1/account/renew"
           body:nil
          token:grant[@"token"]
          reply:^(NSInteger status, NSDictionary* result) {
            if (grant != self.grant)
              return;
            if (status == 401) {
              [self stop];
              return;
            }
            if (status == 200 &&
                [result[@"expires"] isKindOfClass:NSNumber.class] &&
                [result[@"expires"] doubleValue] >
                    NSDate.date.timeIntervalSince1970 &&
                Allowed(Primary())) {
              self.bearer = grant[@"token"];
            }
          }];
}

- (void)activate:(NSDictionary*)record interactive:(BOOL)interactive {
  Profile* profile = Primary();
  if (!Allowed(profile) || SyncServiceFactory::HasSyncService(profile)) {
    NSString* message = @"Sync is unavailable for this profile. Check policy "
                        @"and restart Tangent.";
    if (interactive)
      [self notice:message];
    else
      [self backgroundNotice:message];
    return;
  }
  self.grant = record;
  self.bearer = record[@"token"];
  syncer::SyncService* service = SyncServiceFactory::GetForProfile(profile);
  if (!service) {
    self.bearer = nil;
    self.grant = nil;
    NSString* message = @"Couldn’t start sync. Restart Tangent to try again.";
    if (interactive)
      [self notice:message];
    else
      [self backgroundNotice:message];
    return;
  }
  self.busy = NO;
  self.timer = [NSTimer scheduledTimerWithTimeInterval:3600
                                               repeats:YES
                                                 block:^(NSTimer*) {
                                                   [self refresh];
                                                 }];
  [self refresh];
  if (interactive) {
    [self.sheet
         showMessage:@"You’re signed in"
              detail:@"Tangent is connecting your main profile. Open Tangent "
                     @"Account to check sync or unlock your data."
        allowSignOut:NO];
  }
}

- (void)restore {
  Profile* profile = Primary();
  if (!Allowed(profile) || self.lab ||
      profile->GetPrefs()->GetString(kPartition).empty())
    return;
  self.busy = YES;
  NSDictionary* key = self.key;
  dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
    NSData* data = nil;
    OSStatus status = Read(key, &data);
    id record = data ? [NSJSONSerialization JSONObjectWithData:data
                                                       options:0
                                                         error:nil]
                     : nil;
    dispatch_async(dispatch_get_main_queue(), ^{
      self.busy = NO;
      if (status == errSecItemNotFound)
        return;
      if (status != errSecSuccess ||
          ![record isKindOfClass:NSDictionary.class] || !ValidGrant(record) ||
          !Text(record[@"passphrase"]) || !UUID(record[@"profile"]) ||
          !Allowed(Primary()) ||
          Primary()->GetPrefs()->GetString(kPartition) !=
              base::SysNSStringToUTF8([self partition:record])) {
        [self backgroundNotice:
                  @"Couldn’t restore your sync session from Keychain. Sync "
                  @"is off."];
        return;
      }
      [self activate:record interactive:NO];
    });
  });
}

- (NSString*)partition:(NSDictionary*)record {
  return [NSString stringWithFormat:@"%@/%@/%@", self.origin,
                                    record[@"account"], record[@"profile"]];
}

- (void)claim:(NSDictionary*)login
         email:(NSString*)email
    passphrase:(NSString*)passphrase {
  [self
      request:@"PUT"
         path:@"/v1/profiles/default"
         body:nil
        token:login[@"token"]
        reply:^(NSInteger status, NSDictionary* result) {
          Profile* profile = Primary();
          if (status != 200 || !UUID(result[@"profile"]) || !Allowed(profile)) {
            [self
                revoke:login
                  done:^(BOOL) {
                    [self
                        notice:@"Couldn’t connect this profile. Sync is off."];
                  }];
            return;
          }
          NSMutableDictionary* record = [login mutableCopy];
          record[@"profile"] = result[@"profile"];
          record[@"email"] = email;
          record[@"passphrase"] = passphrase;
          PrefService* prefs = profile->GetPrefs();
          std::string partition =
              base::SysNSStringToUTF8([self partition:record]);
          if (!prefs->GetString(kPartition).empty() &&
              prefs->GetString(kPartition) != partition) {
            [self revoke:login
                    done:^(BOOL) {
                      [self notice:@"This browser profile belongs to another "
                                   @"sync account. Use the original account to "
                                   @"avoid mixing data."];
                    }];
            return;
          }
          prefs->SetString(kPartition, partition);
          NSDictionary* key = self.key;
          dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
            bool saved = !key || Store(key, record);
            dispatch_async(dispatch_get_main_queue(), ^{
              if (!saved) {
                [self revoke:login
                        done:^(BOOL) {
                          [self notice:@"Keychain couldn’t save the session. "
                                       @"Sync is off."];
                        }];
                return;
              }
              [self activate:record interactive:YES];
            });
          });
        }];
}

- (void)sendCode:(NSString*)email {
  TangentAccountSheet* sheet = self.sheet;
  [self
      request:@"POST"
         path:@"/v1/code"
         body:@{@"email" : email}
        token:nil
        reply:^(NSInteger status, NSDictionary* response) {
          if (self.sheet != sheet || !sheet.sheetParent)
            return;
          if (status != 202) {
            [sheet
                showError:status == 429
                              ? @"Wait a minute before requesting another code."
                              : @"Couldn’t send a code. Check your email and "
                                @"connection."];
            return;
          }
          [sheet showCode:self.lab && Text(response[@"preview"])
                              ? response[@"preview"]
                              : nil];
        }];
}

// Issue a grant only after explicit consent. Back and Cancel before this
// point leave no browser session on the service.
- (void)enableSync:(NSString*)email
              code:(NSString*)code
        passphrase:(NSString*)secret {
  if (self.busy || self.grant || !self.sheet)
    return;
  self.busy = YES;
  [self request:@"POST"
           path:@"/v1/login"
           body:@{@"email" : email, @"code" : code}
          token:nil
          reply:^(NSInteger status, NSDictionary* login) {
            if (status != 200 || !ValidGrant(login)) {
              self.busy = NO;
              [self.sheet showCode:nil];
              [self.sheet
                  showError:
                      status == 401
                          ? @"Code incorrect or expired. Try again or request "
                            @"a new one."
                          : @"Couldn’t verify the code. Request a new one."];
              return;
            }
            [self claim:login email:email passphrase:secret];
          }];
}

- (void)present {
  if (!self.busy)
    [self openSheet:^{
      [self populateSheet];
    }];
}

- (void)populateSheet {
  if (self.stopped) {
    [self notice:@"Sync stopped. Restart Tangent to sign in again."];
    return;
  }
  Profile* profile = Primary();
  if (!self.grant) {
    if (!Allowed(profile))
      [self notice:@"Sync is unavailable in this configuration."];
    else
      [self.sheet showEmail];
    return;
  }
  syncer::SyncService* service =
      profile ? SyncServiceFactory::GetForProfile(profile) : nullptr;
  NSString* title = @"Connecting to sync…";
  NSString* detail = @"Tangent is connecting your main profile.";
  if (!Allowed(profile) || !service || service->HasUnrecoverableError() ||
      !self.bearer) {
    title = @"Sync is paused";
    detail = @"Check your account and browser policy.";
  } else if (service->GetUserSettings()->IsPassphraseRequired()) {
    title = @"Your data is locked";
    detail = @"Sign out and try again with the original sync passphrase.";
  } else if (service->GetTransportState() ==
                 syncer::SyncService::TransportState::ACTIVE &&
             !service->GetLastSyncedTimeForDebugging().is_null()) {
    title = @"Sync is active";
    detail = @"Your main profile is syncing on this Mac.";
  }
  [self.sheet
       showMessage:title
            detail:[NSString
                       stringWithFormat:
                           @"%@\n\n%@ Open Manage Tangent Devices from the "
                           @"command palette to review other sessions.",
                           self.grant[@"email"], detail]
      allowSignOut:YES];
}
@end

namespace tangent::account {
namespace {
TangentAccount* coordinator;
}

void Start(uint8_t service) {
  if (coordinator || !Primary())
    return;
  NSString* origin = nil;
  if (service == 1)
    origin = @"https://account.tangent.place";
#if !defined(OFFICIAL_BUILD)
  const auto* command = base::CommandLine::ForCurrentProcess();
  if (service == 2 && command->HasSwitch("tangent-sync-lab") &&
      !command->GetSwitchValuePath("user-data-dir").empty()) {
    origin = @"http://127.0.0.1:53613";
  }
#endif
  if (!origin)
    return;
  coordinator = [[TangentAccount alloc] init];
  coordinator.origin = origin;
  coordinator.lab = service == 2;
  if (!coordinator.lab) {
    coordinator.key = @{
      (__bridge id)kSecClass : (__bridge id)kSecClassGenericPassword,
      (__bridge id)kSecAttrService : @"Tangent Sync",
      (__bridge id)
      kSecAttrAccount : base::SysUTF8ToNSString(Primary()->GetPath().value()),
      (__bridge id)kSecAttrSynchronizable : @NO,
    };
  }
  NSURLSessionConfiguration* config =
      NSURLSessionConfiguration.ephemeralSessionConfiguration;
  config.HTTPCookieStorage = nil;
  config.URLCredentialStorage = nil;
  config.URLCache = nil;
  coordinator.session =
      [NSURLSession sessionWithConfiguration:config
                                    delegate:coordinator
                               delegateQueue:NSOperationQueue.mainQueue];
  [coordinator restore];
}

void Present() {
  if (coordinator)
    [coordinator present];
  else {
    TangentAccount* inactive = [TangentAccount new];
    [inactive backgroundNotice:@"This build has no active account service."];
  }
}

bool Admitted(Profile* profile) {
  return coordinator.grant && profile && profile == Primary() &&
         Allowed(profile) &&
         profile->GetPrefs()->GetString(kPartition) ==
             base::SysNSStringToUTF8([coordinator partition:coordinator.grant]);
}

bool Configure(Profile* profile, syncer::SyncServiceImpl::InitParams& params) {
  if (!Admitted(profile))
    return false;
  NSDictionary* record = coordinator.grant;
  params.tangent_url =
      GURL(base::SysNSStringToUTF8(coordinator.origin) + "/v1/profiles/" +
           base::SysNSStringToUTF8(record[@"profile"]));
  params.tangent_passphrase = base::SysNSStringToUTF8(record[@"passphrase"]);
  params.tangent_token = base::BindRepeating([] {
    NSString* token = coordinator.bearer;
    return token ? base::SysNSStringToUTF8(token) : std::string();
  });
  return true;
}
}  // namespace tangent::account
