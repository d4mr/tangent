// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_SETTINGS_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_SETTINGS_CONTROLLER_H_

#include <string>

#include "base/callback_list.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/scoped_observation.h"
#include "components/search_engines/template_url_service_observer.h"
#include "components/prefs/pref_change_registrar.h"
#include "tangent/browser/extensions/ublock_bridge.h"

class Profile;
class TemplateURLService;

namespace tangent {

class TangentBrowserView;

// Profile-bound bridge powering Tangent's native Secant `tangent://settings`
// page: reads and mutates Chromium's real TemplateURLService, PrefService,
// DownloadPrefs, HostZoomMap, SessionStartupPref, and macOS default-browser
// state, pushing one JSON snapshot to GPUI/Secant on profile bind and after
// every change.
class TangentSettingsController : public TemplateURLServiceObserver,
                                  public UBlockBridge::Observer {
 public:
  explicit TangentSettingsController(TangentBrowserView* view);
  TangentSettingsController(const TangentSettingsController&) = delete;
  TangentSettingsController& operator=(const TangentSettingsController&) = delete;
  ~TangentSettingsController() override;

  // Rebind to the displayed space's profile (called on startup and space
  // switch) and push a fresh snapshot to GPUI/Secant.
  void RebindProfile(Profile* profile);

  // Push the current settings snapshot for the bound profile to GPUI/Secant.
  void SyncSettings();

  // The same profile services handle explicit Settings actions and sync.
  // A device-local TemplateURLID must never leave this profile.
  static std::string SyncedSearchProvider(Profile* profile);
  static bool SelectSyncedSearchProvider(Profile* profile,
                                         const std::string& domain);
  static void SetDefaultZoom(Profile* profile, int percent);

  void FinishSearchSetup(const std::string& id, bool suggest);

  // Execute one settings mutation from Secant (`browser_setting_action` event).
  void HandleSettingAction(const std::string& key, const std::string& value);

 private:
  void OnTemplateURLServiceChanged() override;
  void OnTemplateURLServiceShuttingDown() override;
  void OnUBlockSnapshotChanged() override;
  void ChooseDownloadDirectory();
  // The profile whose settings this window shows and changes: an Incognito
  // window's are the regular profile's, or a change would be gone with it.
  Profile* SettingsProfile();

  raw_ptr<TangentBrowserView> view_;
  raw_ptr<Profile> profile_ = nullptr;
  base::ScopedObservation<TemplateURLService, TemplateURLServiceObserver>
      engines_{this};
  base::ScopedObservation<UBlockBridge, UBlockBridge::Observer>
      ublock_observation_{this};
  std::string search_signature_;
  // What was last typed here as a DNS server and isn't one.
  std::string refused_dns_servers_;
  PrefChangeRegistrar pref_registrar_;
  // Browser-wide settings, so every window shows the same choice.
  PrefChangeRegistrar browser_registrar_;
  base::CallbackListSubscription crash_reports_;
  base::WeakPtrFactory<TangentSettingsController> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_SETTINGS_CONTROLLER_H_
