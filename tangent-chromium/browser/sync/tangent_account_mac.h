// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_SYNC_TANGENT_ACCOUNT_MAC_H_
#define TANGENT_BROWSER_SYNC_TANGENT_ACCOUNT_MAC_H_

#include <cstdint>
#include <string>

#include "base/callback_list.h"
#include "ui/gfx/native_ui_types.h"

class GURL;

namespace content {
class WebContents;
}

namespace tangent::account {
// Browser UI sequence. Called once after the native UI handshake.
void Start(uint8_t service);
void Present(gfx::NativeWindow owner, bool onboarding = false);
// UI sequence only. Observing a sheet never starts an account or a request.
bool CanOfferSignIn();
base::CallbackListSubscription ObserveAccountSheet(base::RepeatingClosure changed);
void SpaceHostsChanged(const std::string& restored_profile = {});
void TabRenamed(const std::string& space);
// Chromium noticed that the person signed in to a site, with a password typed
// into `form`, a passkey or through another account.
void SignedInTo(content::WebContents* page, const GURL& form);
}  // namespace tangent::account
#endif
