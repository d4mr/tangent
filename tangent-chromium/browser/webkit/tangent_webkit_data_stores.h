// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_WEBKIT_TANGENT_WEBKIT_DATA_STORES_H_
#define TANGENT_BROWSER_WEBKIT_TANGENT_WEBKIT_DATA_STORES_H_

#include "base/functional/callback.h"

#ifdef __OBJC__
@class NSObject;
#endif

class Profile;

namespace tangent::webkit {

// Installs the profile-deletion watch and retries any store whose removal did
// not finish before the last quit. Idempotent. WebKit is only loaded here when
// such a store exists, so a launch with no WebKit history never touches it.
void StartWebKitDataStores();

#ifdef __OBJC__
// The WKWebsiteDataStore for `profile`, or nil when it has none to give (the
// profile's store is being deleted, or WebKit is unavailable).
//
// A regular profile maps to one persisted random identifier in Local State.
// The row is written to disk BEFORE WebKit creates the store it names, so a
// crash between the two can never leave a store no row accounts for. Every
// off-the-record profile gets one ephemeral store of its own, held by the
// profile and gone with it.
using DataStoreCallback = base::OnceCallback<void(NSObject*)>;
void AcquireWebKitDataStore(Profile* profile, DataStoreCallback callback);
#endif

}  // namespace tangent::webkit

#endif  // TANGENT_BROWSER_WEBKIT_TANGENT_WEBKIT_DATA_STORES_H_
