// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_account_controller.h"

#include <optional>
#include <string>
#include <string_view>
#include <vector>

#include "base/memory/ref_counted_memory.h"
#include "build/build_config.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/signin/identity_manager_factory.h"
#include "chrome/browser/signin/signin_ui_util.h"
#include "chrome/browser/sync/sync_service_factory.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "components/signin/public/base/consent_level.h"
#include "components/signin/public/identity_manager/account_info.h"
#include "components/signin/public/identity_manager/primary_account_change_event.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "ui/gfx/image/image.h"
#include "url/gurl.h"

#if BUILDFLAG(IS_MAC)
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#endif

namespace tangent {

TangentAccountController::TangentAccountController(TangentBrowserView* view)
    : view_(view) {
  RebindProfile(view_->DisplayedProfile());
  SyncAccountToGpui();
}

void TangentAccountController::RebindProfile(Profile* profile) {
  const std::string profile_key =
      profile ? profile->GetBaseName().AsUTF8Unsafe() : std::string();
  if (profile_key_ == profile_key &&
      (identity_manager_observation_.IsObserving() &&
       sync_service_observation_.IsObserving())) {
    return;
  }
  identity_manager_observation_.Reset();
  sync_service_observation_.Reset();
  profile_key_ = profile_key;
  if (!profile) {
    return;
  }
  if (signin::IdentityManager* identity_manager =
          IdentityManagerFactory::GetForProfile(profile)) {
    identity_manager_observation_.Observe(identity_manager);
  }
  if (syncer::SyncService* sync_service =
          SyncServiceFactory::GetForProfile(profile)) {
    sync_service_observation_.Observe(sync_service);
  }
}

TangentAccountController::~TangentAccountController() = default;

void TangentAccountController::SyncAccountToGpui() {
#if BUILDFLAG(IS_MAC)
  if (!view_->gpui_handle()) {
    return;
  }
  Profile* profile = view_->DisplayedProfile();
  signin::IdentityManager* identity_manager =
      profile ? IdentityManagerFactory::GetForProfile(profile) : nullptr;

  bool signed_in = false;
  std::string email;
  std::string name;
  std::vector<uint8_t> avatar_png;
  if (identity_manager &&
      identity_manager->HasPrimaryAccount(signin::ConsentLevel::kSignin)) {
    signed_in = true;
    // FindExtendedAccountInfo carries name + avatar (GetPrimaryAccountInfo
    // alone is only the CoreAccountInfo id/email).
    AccountInfo info = identity_manager->FindExtendedAccountInfo(
        identity_manager->GetPrimaryAccountInfo(signin::ConsentLevel::kSignin));
    email = std::string(info.GetEmail());
    if (std::optional<std::string_view> full_name = info.GetFullName()) {
      name = std::string(*full_name);
    }
    // Avatar may be empty until it is fetched async; GPUI falls back to a
    // monogram, and OnExtendedAccountInfoUpdated re-pushes when it arrives.
    if (std::optional<gfx::Image> image = info.GetAvatarImage();
        image && !image->IsEmpty()) {
      if (scoped_refptr<base::RefCountedMemory> png = image->As1xPNGBytes();
          png && png->size() > 0) {
        avatar_png.assign(png->begin(), png->end());
      }
    }
  }

  // Coarse sync state for the FFI: 0=off 1=on 2=paused 3=error. Only meaningful
  // when signed in; signed-out stays Off.
  uint8_t sync_state = 0;
  if (signed_in) {
    if (syncer::SyncService* sync_service =
            SyncServiceFactory::GetForProfile(profile)) {
      // An actionable error wins over transport: kSignInNeedsUpdate is the
      // re-auth "paused" case; anything else needs settings attention (error).
      switch (sync_service->GetUserActionableError()) {
        case syncer::SyncService::UserActionableError::kNone:
          break;
        case syncer::SyncService::UserActionableError::kSignInNeedsUpdate:
          sync_state = 2;  // Paused.
          break;
        default:
          sync_state = 3;  // Error.
          break;
      }
      if (sync_state == 0) {
        switch (sync_service->GetTransportState()) {
          case syncer::SyncService::TransportState::PAUSED:
            sync_state = 2;  // Paused.
            break;
          case syncer::SyncService::TransportState::DISABLED:
            sync_state = 0;  // Off (sync-the-feature not enabled).
            break;
          default:
            // ACTIVE / START_DEFERRED / INITIALIZING /
            // PENDING_DESIRED_CONFIGURATION / CONFIGURING all read as a
            // healthy, silent "on" for the coarse chip.
            sync_state = 1;
            break;
        }
      }
    }
  }

  SetAccountGpuiMac(view_->gpui_handle(), signed_in, email, name, avatar_png,
                    sync_state);
#endif
}

void TangentAccountController::HandleAccountSignin() {
  Profile* profile = view_->DisplayedProfile();
  if (!profile) {
    return;
  }
  signin::IdentityManager* identity_manager =
      IdentityManagerFactory::GetForProfile(profile);
  constexpr signin_metrics::AccessPoint kAccessPoint =
      signin_metrics::AccessPoint::kAvatarBubbleSignIn;
  // Signed-in-but-broken (auth error / sync paused): re-auth the existing
  // primary account. Otherwise (signed out): the fresh Google sign-in page.
  if (identity_manager &&
      identity_manager->HasPrimaryAccount(signin::ConsentLevel::kSignin)) {
    signin_ui_util::ShowReauthForPrimaryAccountWithAuthError(profile,
                                                             kAccessPoint);
  } else {
    signin_ui_util::SignInFromSingleAccountPromo(profile, CoreAccountInfo(),
                                                 kAccessPoint);
  }
}

void TangentAccountController::HandleAccountSettings() {
  if (Browser* owner = view_->EffectiveCommandBrowser()) {
    chrome::AddTabAt(owner, GURL("chrome://settings/people"), /*index=*/-1,
                     /*foreground=*/true);
  }
}

void TangentAccountController::OnPrimaryAccountChanged(
    const signin::PrimaryAccountChangeEvent& event_details) {
  SyncAccountToGpui();
}

void TangentAccountController::OnExtendedAccountInfoUpdated(
    const AccountInfo& info) {
  SyncAccountToGpui();
}

void TangentAccountController::OnRefreshTokensLoaded() {
  SyncAccountToGpui();
}

void TangentAccountController::OnIdentityManagerShutdown(
    signin::IdentityManager* identity_manager) {
  identity_manager_observation_.Reset();
}

void TangentAccountController::OnStateChanged(syncer::SyncService* sync) {
  SyncAccountToGpui();
}

void TangentAccountController::OnSyncShutdown(syncer::SyncService* sync) {
  sync_service_observation_.Reset();
}

}  // namespace tangent
