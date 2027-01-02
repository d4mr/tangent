// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_EXTENSIONS_UBLOCK_BRIDGE_H_
#define TANGENT_BROWSER_EXTENSIONS_UBLOCK_BRIDGE_H_

#include <cstdint>
#include <map>
#include <memory>
#include <optional>
#include <set>
#include <string>
#include <string_view>
#include <vector>

#include "base/functional/callback.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/observer_list.h"
#include "base/observer_list_types.h"
#include "base/scoped_observation.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "base/values.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "components/keyed_service/core/keyed_service.h"
#include "extensions/browser/extension_host.h"
#include "extensions/browser/extension_host_observer.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/browser/extension_registry_observer.h"
#include "extensions/browser/process_manager.h"
#include "extensions/browser/process_manager_observer.h"
#include "extensions/common/api/messaging/port_id.h"

class Profile;

namespace tangent {

struct UBlockFilterList {
  UBlockFilterList();
  UBlockFilterList(const UBlockFilterList&);
  UBlockFilterList& operator=(const UBlockFilterList&);
  UBlockFilterList(UBlockFilterList&&);
  UBlockFilterList& operator=(UBlockFilterList&&);
  ~UBlockFilterList();

  std::string key;
  std::string title;
  std::string group;
  std::string support_url;
  bool enabled = false;
  bool is_custom = false;
  int entry_count = 0;
  int entry_used_count = 0;
  // From uBO's cache metadata: when its copy was last written, whether that
  // copy is past its own update date, and when a download last failed. Null
  // times: never.
  base::Time written;
  bool obsolete = false;
  base::Time download_failed;
};

// How an update of the filter lists ended, as far as uBO's own answers prove.
enum class UBlockUpdateOutcome {
  kNone,
  // At least one list in use was written, none failed to download, and uBO's
  // filters are built from the newest copy of every one.
  kUpdated,
  // Nothing was written and nothing failed: uBO had no list to fetch.
  kCurrent,
  // A list in use failed to download, or uBO stopped answering.
  kFailed,
};

// Disposable projection of uBlock Origin's live authoritative state for one
// Profile. Chromium owns installation/enable/incognito/toolbar-pin state;
// uBlock Origin itself owns every adblock setting, filter list, and trusted
// site directive.
struct UBlockSnapshot {
  UBlockSnapshot();
  UBlockSnapshot(const UBlockSnapshot&);
  UBlockSnapshot& operator=(const UBlockSnapshot&);
  UBlockSnapshot(UBlockSnapshot&&);
  UBlockSnapshot& operator=(UBlockSnapshot&&);
  ~UBlockSnapshot();

  // Extension lifecycle & browser integration (Chromium authorities).
  bool installed = false;
  bool enabled = false;
  bool ready = false;
  bool bundled_available = false;
  std::string extension_id;
  std::string version;
  bool incognito_enabled = false;
  bool pinned_to_toolbar = false;

  // General & interface settings (uBO userSettings).
  bool collapse_blocked = true;
  bool show_icon_badge = true;
  bool context_menu_enabled = true;
  bool cloud_storage_enabled = false;
  bool cloud_storage_supported = false;
  std::string ui_theme = "auto";
  bool ui_accent_custom = false;
  std::string ui_accent_custom0 = "#aca0f7";
  bool color_blind_friendly = false;
  bool tooltips_disabled = false;
  bool advanced_user_enabled = false;

  // Privacy settings (uBO userSettings / browserSettings).
  bool privacy_settings_supported = true;
  bool prefetching_disabled = false;
  bool hyperlink_auditing_disabled = true;
  bool webrtc_ip_address_hidden = false;
  bool can_leak_local_ip_addresses = false;
  bool no_csp_reports = false;
  bool cname_uncloak_supported = false;
  bool cname_uncloak_enabled = true;

  // Default per-site behavior (uBO permanent/session switches & userSettings).
  bool no_cosmetic_filtering = false;
  bool no_large_media = false;
  int large_media_size = 50;
  bool no_remote_fonts = false;
  bool no_scripting = false;

  // Filter list engine state & lists (uBO getLists / getLocalData).
  bool auto_update = true;
  bool suspend_until_lists_are_loaded = true;
  bool parse_cosmetic_filters = true;
  bool ignore_generic_cosmetic_filters = false;
  bool is_updating = false;
  UBlockUpdateOutcome update_outcome = UBlockUpdateOutcome::kNone;
  base::Time update_finished;
  int net_filter_count = 0;
  int cosmetic_filter_count = 0;
  int64_t storage_used_bytes = 0;
  bool user_filters_enabled = true;
  std::vector<UBlockFilterList> filter_lists;

  // Trusted sites (uBO getWhitelist).
  std::vector<std::string> trusted_sites;
};

// Pure helpers (unit-tested without a BrowserContext).
bool IsAllowedUBlockUserSetting(std::string_view name);
void ParseUBlockUserSettings(const base::DictValue& dict,
                             UBlockSnapshot* snapshot);
void ParseUBlockLists(const base::DictValue& dict, UBlockSnapshot* snapshot);
void ParseUBlockWhitelist(const base::DictValue& dict,
                          UBlockSnapshot* snapshot);
void ParseUBlockLocalData(const base::DictValue& dict,
                          UBlockSnapshot* snapshot);
// The newest copy among the lists in use; null when uBO has downloaded none.
base::Time NewestListWrite(const UBlockSnapshot& snapshot);
// The lists in use that wait for a download.
std::set<std::string> DueLists(const UBlockSnapshot& snapshot);
// What `snapshot`, uBO's first answer after an update that began at `started`
// with `due` lists waiting, proves about it. uBO records a failure only when a
// server answered with one: a list it could not reach at all is just still
// due. It doesn't report a small patch it could not fetch either, so with no
// network at all (`offline`) nothing counts as current.
UBlockUpdateOutcome OutcomeOfListUpdate(const UBlockSnapshot& snapshot,
                                        base::Time started,
                                        const std::set<std::string>& due,
                                        bool offline);
// The same once it can be told, or nothing while a list may still be on its
// way: uBO can call an update ended (`since_end` ago) with one still loading,
// which then is due with no error and arrives a second later. Nor is it told
// while the filters, built at `loaded`, miss a list.
std::optional<UBlockUpdateOutcome> SettledOutcomeOfListUpdate(
    const UBlockSnapshot& snapshot,
    base::Time started,
    const std::set<std::string>& due,
    bool offline,
    base::TimeDelta since_end,
    base::Time loaded);
// Whether a list in use is newer than uBO's filters, which have every list
// written until `loaded`. What uBO builds by itself doesn't count: it does so as
// an update ends, and takes the copy from before of a list it is still storing.
bool FiltersMissAList(const UBlockSnapshot& snapshot, base::Time loaded);
// Whether uBO has had the time to store every list it has written. A time still
// to come is from before the clock was set back.
bool ListsAreStored(const UBlockSnapshot& snapshot, base::Time now);
// Until when lists are in the filters uBO is asked to build `now`: later ones
// may not be stored yet.
base::Time ListsBuiltAt(const UBlockSnapshot& snapshot, base::Time now);
base::DictValue SerializeUBlockSnapshot(const UBlockSnapshot& snapshot);
std::vector<std::string> BuildUpdatedFilterListSelection(
    const std::vector<UBlockFilterList>& lists,
    bool user_filters_enabled,
    std::string_view target_key,
    bool enable);
std::vector<std::string> BuildUpdatedWhitelist(
    const std::vector<std::string>& current,
    std::string_view directive,
    bool add);

// Per-profile native bridge connecting Tangent Settings to the bundled
// uBlock Origin MV2 extension over Chromium's Extension Messaging service
// (`extensions::MessageService`).
class UBlockBridge : public KeyedService,
                     public extensions::ExtensionRegistryObserver,
                     public extensions::ProcessManagerObserver,
                     public extensions::ExtensionHostObserver,
                     public ToolbarActionsModel::Observer {
 public:
  class Observer : public base::CheckedObserver {
   public:
    virtual void OnUBlockSnapshotChanged() = 0;
  };

  enum class ConnectionState {
    kNotInstalled,
    kDisabled,
    kStarting,
    kConnected,
  };

  static UBlockBridge* GetForProfile(Profile* profile);

  explicit UBlockBridge(Profile* profile);
  UBlockBridge(const UBlockBridge&) = delete;
  UBlockBridge& operator=(const UBlockBridge&) = delete;
  ~UBlockBridge() override;

  void AddObserver(Observer* observer);
  void RemoveObserver(Observer* observer);

  // Current projected snapshot for `profile_`.
  const UBlockSnapshot& snapshot() const { return snapshot_; }
  ConnectionState state() const { return state_; }

  // Refresh Chromium-owned state and (when enabled) re-query uBlock Origin.
  void Refresh();

  // Executes one `adblock_*` setting action from Tangent Settings.
  // Returns true if the key was handled.
  bool HandleSettingAction(const std::string& key, const std::string& value);

  // How long uBO may take over one answer during a list update.
  static base::TimeDelta& UpdateAnswerLimitForTesting();

  // KeyedService:
  void Shutdown() override;

 private:
  class BridgePort;

  using ResponseCallback = base::OnceCallback<void(const base::Value&)>;

  void SyncChromiumState();
  void EnsureConnectedAndFetch();
  void ClosePort();
  void ScheduleRetryConnect();
  void FetchAllState();
  void SendRequest(const std::string& channel,
                   base::DictValue msg,
                   ResponseCallback callback);
  void OnPortMessage(uint64_t generation, const std::string& raw_json);
  void OnPortDisconnected(uint64_t generation, const std::string& error);
  // One list update, from the press (or from first seeing uBO at it) to its
  // outcome. `update_started_` is set exactly while one is followed.
  void BeginListUpdate();
  void FinishListUpdate(UBlockUpdateOutcome outcome);
  void ForgetListUpdate();
  void FailListUpdate();
  void ScheduleUpdatePoll();
  void PollListUpdate();
  // Why uBO is asked for its lists.
  enum class ListsRequest {
    kState,
    // From PollListUpdate, the only one whose answer can end an update; any
    // other may have been asked before it began.
    kPoll,
  };
  void FetchLists(ListsRequest why);
  void OnLists(ListsRequest why, const base::Value& response);
  // Settings shows the lists: keeps asking while uBO fetches them by itself,
  // which it does without a word.
  void WatchLists();
  void WatchListsLater();
  // Has uBO build its filters again from the lists it has.
  void ReloadFilters();
  void NotifyObservers();

  // extensions::ExtensionRegistryObserver:
  void OnExtensionLoaded(content::BrowserContext* browser_context,
                         const extensions::Extension* extension) override;
  void OnExtensionUnloaded(content::BrowserContext* browser_context,
                           const extensions::Extension* extension,
                           extensions::UnloadedExtensionReason reason) override;
  void OnExtensionReady(content::BrowserContext* browser_context,
                        const extensions::Extension* extension) override;
  void OnExtensionInstalled(content::BrowserContext* browser_context,
                            const extensions::Extension* extension,
                            bool is_update) override;
  void OnExtensionUninstalled(content::BrowserContext* browser_context,
                              const extensions::Extension* extension,
                              extensions::UninstallReason reason) override;

  // extensions::ProcessManagerObserver:
  void OnBackgroundHostCreated(extensions::ExtensionHost* host) override;
  void OnBackgroundHostClose(const extensions::ExtensionId& extension_id) override;

  // extensions::ExtensionHostObserver:
  void OnExtensionHostDestroyed(extensions::ExtensionHost* host) override;
  void OnExtensionHostDidStopFirstLoad(
      const extensions::ExtensionHost* host) override;

  // ToolbarActionsModel::Observer:
  void OnToolbarActionAdded(const ToolbarActionsModel::ActionId& id) override;
  void OnToolbarActionRemoved(const ToolbarActionsModel::ActionId& id) override;
  void OnToolbarActionUpdated(const ToolbarActionsModel::ActionId& id) override;
  void OnToolbarModelInitialized() override;
  void OnToolbarPinnedActionsChanged() override;
  void OnToolbarActionsModelShutdown() override;

  raw_ptr<Profile> profile_;
  ConnectionState state_ = ConnectionState::kNotInstalled;
  UBlockSnapshot snapshot_;
  bool bundled_available_checked_ = false;
  bool bundled_available_ = false;
  std::string bundled_version_;

  // Native MessagePort state (invalidated on every reconnect or shutdown).
  uint64_t generation_ = 0;
  bool port_open_ = false;
  extensions::PortId port_id_;
  int next_msg_id_ = 0;
  std::map<int, ResponseCallback> pending_requests_;
  int connect_retries_ = 0;
  std::optional<base::Time> update_started_;
  // The lists that waited for a download as it began; unknown until uBO says.
  std::optional<std::set<std::string>> update_due_;
  // When uBO first said that the update has ended.
  std::optional<base::TimeTicks> update_ended_;
  // uBO has answered the request to update, so it is at it by now.
  bool update_acknowledged_ = false;
  base::OneShotTimer retry_timer_;
  base::OneShotTimer update_poll_timer_;
  base::OneShotTimer update_answer_timer_;
  base::OneShotTimer update_limit_timer_;
  // Each list written until then is in uBO's filters: ListsBuiltAt when it was
  // last asked to build them, or when it started.
  base::Time filters_loaded_;
  bool reloading_filters_ = false;
  base::TimeTicks watch_until_;
  base::OneShotTimer watch_timer_;

  base::ScopedObservation<extensions::ExtensionRegistry,
                          extensions::ExtensionRegistryObserver>
      registry_observation_{this};
  base::ScopedObservation<extensions::ProcessManager,
                          extensions::ProcessManagerObserver>
      process_manager_observation_{this};
  // uBO's background page while it loads for the first time.
  base::ScopedObservation<extensions::ExtensionHost,
                          extensions::ExtensionHostObserver>
      loading_host_observation_{this};
  base::ScopedObservation<ToolbarActionsModel, ToolbarActionsModel::Observer>
      toolbar_observation_{this};

  base::ObserverList<Observer> observers_;
  base::WeakPtrFactory<UBlockBridge> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_EXTENSIONS_UBLOCK_BRIDGE_H_
