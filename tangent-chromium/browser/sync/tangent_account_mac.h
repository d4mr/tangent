// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_SYNC_TANGENT_ACCOUNT_MAC_H_
#define TANGENT_BROWSER_SYNC_TANGENT_ACCOUNT_MAC_H_

#include <cstdint>
#include <string>

#include "ui/gfx/native_ui_types.h"

#ifdef __OBJC__
@class NSDictionary;
#endif

class GURL;

namespace content {
class WebContents;
}

namespace tangent::account {
#ifdef __OBJC__
NSDictionary* SnapshotForTesting();
void ApplyForTesting(NSDictionary* before, NSDictionary* result);
#endif

// Browser UI sequence. Called once after the native UI handshake.
void Start(uint8_t service);
void Present(gfx::NativeWindow owner);
void SpaceHostsChanged(const std::string& restored_profile = {});
void TabRenamed(const std::string& space);
void SpaceRemoved(const std::string& id);
// Chromium noticed that the person signed in to a site, with a password typed
// into `form`, a passkey or through another account.
void SignedInTo(content::WebContents* page, const GURL& form);
}  // namespace tangent::account
#endif
