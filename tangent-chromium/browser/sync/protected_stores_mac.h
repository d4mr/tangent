// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_SYNC_PROTECTED_STORES_MAC_H_
#define TANGENT_BROWSER_SYNC_PROTECTED_STORES_MAC_H_

#import <Foundation/Foundation.h>
#include <algorithm>
#include <functional>
#include <map>
#include <set>
#include <tuple>
#include "base/barrier_callback.h"
#include "base/feature_list.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/strings/string_util.h"
#include "base/strings/sys_string_conversions.h"
#include "base/uuid.h"
#include "chrome/browser/content_settings/host_content_settings_map_factory.h"
#include "chrome/browser/password_manager/factories/profile_password_store_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "components/autofill/core/browser/data_manager/payments/payments_data_manager.h"
#include "components/autofill/core/browser/data_model/payments/credit_card.h"
#include "components/autofill/core/browser/data_model/payments/iban.h"
#include "components/content_settings/core/browser/host_content_settings_map.h"
#include "components/keyed_service/core/service_access_type.h"
#include "components/password_manager/core/browser/password_store/password_store_change.h"
#include "components/password_manager/core/browser/password_store/password_store_consumer.h"
#include "components/password_manager/core/browser/password_store/password_store_interface.h"
#include "components/password_manager/core/browser/password_store/stored_credential.h"
#include "components/password_manager/core/common/password_manager_pref_names.h"
#include "components/prefs/pref_service.h"
#include "content/public/browser/storage_partition.h"
#include "mojo/public/cpp/bindings/receiver.h"
#include "mojo/public/cpp/bindings/remote.h"
#include "net/base/features.h"
#include "net/base/registry_controlled_domains/registry_controlled_domain.h"
#include "net/cookies/canonical_cookie.h"
#include "net/cookies/cookie_change_dispatcher.h"
#include "net/cookies/cookie_options.h"
#include "net/device_bound_sessions/session_key.h"
#include "services/network/public/mojom/cookie_manager.mojom.h"
#include "services/network/public/mojom/device_bound_sessions.mojom.h"
#include "services/network/public/mojom/network_context.mojom.h"
#include "url/origin.h"

namespace {
using base::SysNSStringToUTF8;
using base::SysUTF8ToNSString;

// `array` alone is a view of the set, which goes on changing while the sync
// thread reads the snapshot.
NSArray* Copy(NSOrderedSet* set) {
  return [set.array copy] ?: @[];
}

bool LocalPaymentId(NSString* key) {
  return key && base::Uuid::ParseLowercase(SysNSStringToUTF8(key)).is_valid();
}
}  // namespace

#include "tangent/browser/sync/protected_cookies_mac.inc"
#include "tangent/browser/sync/protected_models_mac.inc"

#endif  // TANGENT_BROWSER_SYNC_PROTECTED_STORES_MAC_H_
