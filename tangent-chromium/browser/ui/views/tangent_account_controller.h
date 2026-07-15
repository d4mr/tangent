// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_ACCOUNT_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_ACCOUNT_CONTROLLER_H_

#include <string>

#include "base/memory/raw_ptr.h"
#include "base/scoped_observation.h"
#include "components/signin/public/identity_manager/identity_manager.h"
#include "components/sync/service/sync_service.h"
#include "components/sync/service/sync_service_observer.h"

class Profile;

namespace tangent {

class TangentBrowserView;

// Google-account chip state for one Tangent window, split off
// TangentBrowserView (the ReadingListBridge shape: owned unique_ptr, raw_ptr
// back-reference). Observes the window profile's IdentityManager
// (primary-account + extended-info changes) and SyncService (transport /
// actionable-error changes) and re-pushes the account chip (signed-in
// identity, avatar, coarse sync state) to GPUI on any change; the constructor
// pushes the current state once. The KeyedServices outlive the window; the
// ScopedObservations remove the observers on window teardown, and
// OnIdentityManagerShutdown / OnSyncShutdown cover the reverse order.
class TangentAccountController : public signin::IdentityManager::Observer,
                                 public syncer::SyncServiceObserver {
 public:
  explicit TangentAccountController(TangentBrowserView* view);
  TangentAccountController(const TangentAccountController&) = delete;
  TangentAccountController& operator=(const TangentAccountController&) = delete;
  ~TangentAccountController() override;

  // Push the profile's account state (signed-in identity, avatar, coarse sync
  // state) to GPUI.
  void SyncAccountToGpui();

  // Rebinds profile-keyed observations when the viewport changes spaces.
  void RebindProfile(Profile* profile);

  // account_signin / account_settings GPUI event handlers (account chip).
  void HandleAccountSignin();
  void HandleAccountSettings();

  // signin::IdentityManager::Observer: the signed-in account or its extended
  // info (name/avatar, fetched async) changed — re-push the account chip.
  // OnIdentityManagerShutdown drops the observation (reverse teardown order).
  void OnPrimaryAccountChanged(
      const signin::PrimaryAccountChangeEvent& event_details) override;
  void OnExtendedAccountInfoUpdated(const AccountInfo& info) override;
  void OnRefreshTokensLoaded() override;
  void OnIdentityManagerShutdown(
      signin::IdentityManager* identity_manager) override;

  // syncer::SyncServiceObserver: transport state / actionable error changed —
  // re-push (the chip's sync tell). OnSyncShutdown drops the observation.
  void OnStateChanged(syncer::SyncService* sync) override;
  void OnSyncShutdown(syncer::SyncService* sync) override;

 private:
  raw_ptr<TangentBrowserView> view_;
  std::string profile_key_;

  base::ScopedObservation<signin::IdentityManager,
                          signin::IdentityManager::Observer>
      identity_manager_observation_{this};
  base::ScopedObservation<syncer::SyncService, syncer::SyncServiceObserver>
      sync_service_observation_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_ACCOUNT_CONTROLLER_H_
