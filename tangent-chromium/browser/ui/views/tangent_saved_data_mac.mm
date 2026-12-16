// Copyright 2026 The Tangent Authors
#include "tangent/browser/ui/views/tangent_saved_data_mac.h"

#import <AppKit/AppKit.h>

#include "base/functional/bind.h"
#include "base/strings/sys_string_conversions.h"
#include "base/time/time.h"
#include "chrome/browser/autofill/personal_data_manager_factory.h"
#include "chrome/browser/device_reauth/chrome_device_authenticator_factory.h"
#include "chrome/browser/extensions/api/passwords_private/passwords_private_delegate.h"
#include "chrome/browser/extensions/api/passwords_private/passwords_private_delegate_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "components/autofill/core/browser/data_manager/addresses/address_data_manager.h"
#include "components/autofill/core/browser/data_manager/payments/payments_data_manager.h"
#include "components/autofill/core/browser/data_manager/personal_data_manager.h"
#include "components/autofill/core/browser/data_model/addresses/autofill_profile.h"
#include "components/autofill/core/browser/data_model/payments/credit_card.h"
#include "components/autofill/core/browser/data_model/payments/iban.h"
#include "components/device_reauth/device_authenticator.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "ui/views/widget/widget.h"
#include "url/gurl.h"

#include "tangent/browser/ui/views/tangent_saved_data_sheet_mac.inc"

namespace {
using LoginManager = extensions::PasswordsPrivateDelegate;
using Owner = base::WeakPtr<tangent::TangentBrowserView>;
using base::SysUTF16ToNSString;
using base::SysUTF8ToNSString;

NSString* AddressLine(const autofill::AutofillProfile& entry,
                      std::initializer_list<autofill::FieldType> fields) {
  NSMutableArray* parts = [NSMutableArray array];
  for (auto field : fields) {
    NSString* item = SysUTF16ToNSString(entry.GetRawInfo(field));
    if (item.length)
      [parts addObject:[item stringByReplacingOccurrencesOfString:@"\n"
                                                      withString:@", "]];
  }
  return [parts componentsJoinedByString:@", "];
}

NSArray* AutofillRows(Profile* profile, NSInteger category) {
  auto* data = autofill::PersonalDataManagerFactory::GetForBrowserContext(profile);
  if (!data || !data->IsDataLoaded())
    return nil;
  NSMutableArray* rows = [NSMutableArray array];
  if (category == 1) {
    auto& book = data->address_data_manager();
    if (book.IsAwaitingPendingAddressChanges())
      return nil;
    for (const auto* entry : book.GetProfilesByRecordType(
             autofill::AutofillProfile::RecordType::kLocalOrSyncable)) {
      NSString* name = AddressLine(*entry, {autofill::NAME_FULL, autofill::COMPANY_NAME});
      NSString* street = AddressLine(*entry, {
          autofill::ADDRESS_HOME_STREET_ADDRESS, autofill::ADDRESS_HOME_CITY,
          autofill::ADDRESS_HOME_STATE, autofill::ADDRESS_HOME_ZIP,
          autofill::ADDRESS_HOME_COUNTRY});
      NSString* contact = AddressLine(*entry, {autofill::EMAIL_ADDRESS,
                                               autofill::PHONE_HOME_WHOLE_NUMBER});
      [rows addObject:@{@"title" : name.length ? name : @"Saved contact",
                        @"detail" : street.length ? street : contact,
                        @"extra" : contact, @"symbol" : @"mappin.and.ellipse"}];
    }
  } else if (category == 2) {
    auto& payments = data->payments_data_manager();
    for (const auto* card : payments.GetLocalCreditCards()) {
      [rows addObject:@{
        @"title" : SysUTF16ToNSString(card->NetworkAndLastFourDigits()),
        @"detail" : SysUTF16ToNSString(card->AbbreviatedExpirationDateForDisplay(true)),
        @"symbol" : @"creditcard"
      }];
    }
    for (const auto* account : payments.GetLocalIbans()) {
      [rows addObject:@{
        @"title" : SysUTF16ToNSString(account->GetIdentifierStringForAutofillDisplay(true)),
        @"detail" : @"Bank account · IBAN", @"symbol" : @"building.columns"
      }];
    }
  }
  return rows;
}
}  // namespace

@interface TangentProfileData : NSObject <TangentSavedDataSource>
- (instancetype)initWithOwner:(Owner)owner profile:(Profile*)profile;
@property(nonatomic, weak) TangentSavedDataSheet* panel;
@end

@implementation TangentProfileData {
  Owner _owner;
  base::WeakPtr<Profile> _profile;
  std::unique_ptr<device_reauth::DeviceAuthenticator> _auth;
  scoped_refptr<LoginManager> _logins;
  BOOL _unlocked;
}

- (instancetype)initWithOwner:(Owner)owner profile:(Profile*)profile {
  self = [super init];
  if (self) {
    _owner = owner;
    _profile = profile->GetWeakPtr();
  }
  return self;
}

- (BOOL)isCurrent {
  return _owner && _profile && _owner->DisplayedProfile() == _profile.get() &&
         _owner->GetWidget() && NSApp.active && self.panel.sheetParent &&
         self.panel.sheetParent == _owner->GetWidget()->GetNativeWindow().GetNativeNSWindow();
}

- (void)cancel {
  _unlocked = NO;
  if (_auth)
    _auth->Cancel();
  _auth.reset();
  _logins.reset();
}

- (void)unlock:(void (^)(BOOL))reply {
  if (![self isCurrent]) {
    reply(NO);
    return;
  }
  // Require fresh device authentication on every unlock, independently of
  // any previous unlock in a different window or Chromium's password page.
  _auth = ChromeDeviceAuthenticatorFactory::GetForProfile(
      _profile.get(), device_reauth::DeviceAuthParams(
          base::TimeDelta(), device_reauth::DeviceAuthSource::kPasswordManager));
  if (!_auth || !_auth->CanAuthenticateWithBiometricOrScreenLock()) {
    reply(NO);
    return;
  }
  __weak TangentProfileData* weak = self;
  _auth->AuthenticateWithMessage(u"Unlock saved passwords in Tangent",
      base::BindOnce(^(bool ok) {
        TangentProfileData* source = weak;
        if (!source || !ok || ![source isCurrent]) {
          reply(NO);
          return;
        }
        source->_unlocked = YES;
        reply(YES);
      }));
}

- (void)load:(NSInteger)category reply:(void (^)(NSArray*))reply {
  if (![self isCurrent]) {
    reply(nil);
    return;
  }
  if (category != 0) {
    reply(AutofillRows(_profile.get(), category));
    return;
  }
  if (!_unlocked) {
    reply(nil);
    return;
  }
  _logins = extensions::PasswordsPrivateDelegateFactory::GetForBrowserContext(
      _profile.get(), true);
  if (!_logins) {
    reply(nil);
    return;
  }
  _logins->GetSavedPasswordsList(base::BindOnce(^(const LoginManager::UiEntries& entries) {
    NSMutableArray* rows = [NSMutableArray array];
    for (const auto& item : entries) {
      if (item.is_passkey || item.federation_text || item.affiliated_domains.empty())
        continue;
      [rows addObject:@{
        @"title" : SysUTF8ToNSString(item.affiliated_domains.front().name),
        @"detail" : item.username.empty() ? @"No username" : SysUTF8ToNSString(item.username),
        @"identifier" : @(item.id), @"symbol" : @"key"
      }];
    }
    reply(rows);
  }));
}

- (void)showLogin:(int)identifier reply:(void (^)(NSString*))reply {
  if (!_unlocked || !_logins || ![self isCurrent]) {
    reply(nil);
    return;
  }
  // Keep Chromium's per-item reauthentication and identifier checks. Never
  // put the result into the row model, clipboard, a host event or a web view.
  auto manager = _logins;
  manager->RequestPlaintextPassword(
      identifier, extensions::api::passwords_private::PlaintextReason::kView,
      base::BindOnce(^(std::optional<std::u16string> result) {
        reply(result ? SysUTF16ToNSString(*result) : nil);
      }));
}

- (void)manage:(NSInteger)category {
  if (!_profile || !_owner || _owner->DisplayedProfile() != _profile.get())
    return;
  constexpr const char* pages[] = {"chrome://password-manager/passwords",
                                   "chrome://settings/contactInfo",
                                   "chrome://settings/payments"};
  if (category >= 0 && category < 3)
    _owner->OpenGpuiUrl("new_tab", GURL(pages[category]));
}
@end

namespace tangent {
void PresentSavedData(base::WeakPtr<TangentBrowserView> owner,
                      std::string_view category) {
  if (!owner || !owner->GetWidget())
    return;
  Profile* profile = owner->DisplayedProfile();
  NSWindow* parent = owner->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  if (!profile || !profile->IsRegularProfile() || profile->IsOffTheRecord() ||
      !parent || parent.attachedSheet || parent.sheetParent)
    return;
  NSInteger index = category == "passwords" ? 0 : category == "addresses" ? 1 :
                    category == "payments" ? 2 : -1;
  if (index < 0)
    return;
  auto* source = [[TangentProfileData alloc] initWithOwner:owner profile:profile];
  auto* sheet = [[TangentSavedDataSheet alloc] initWithSource:source];
  source.panel = sheet;
  [parent beginSheet:sheet completionHandler:^(NSModalResponse) {
    [sheet invalidate];
  }];
  [sheet openCategory:index];
}
}  // namespace tangent
