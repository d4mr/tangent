// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/workspace/production_backends.h"

#include <algorithm>
#include <cstdlib>
#include <map>
#include <optional>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/memory/weak_ptr.h"
#include "base/path_service.h"
#include "base/scoped_observation.h"
#include "base/strings/string_number_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "base/uuid.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/lifetime/browser_shutdown.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/resource_coordinator/tab_lifecycle_unit_external.h"
#include "chrome/browser/profiles/profile_attributes_entry.h"
#include "chrome/browser/profiles/profile_attributes_storage.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/sessions/session_restore.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabrestore.h"
#include "chrome/browser/ui/browser_init_state.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/browser_window/public/desktop_browser_window_capabilities.h"
#include "chrome/browser/ui/startup/startup_tab.h"
#include "chrome/browser/ui/tabs/split_tab_metrics.h"
#include "chrome/browser/ui/tabs/tab_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/common/chrome_paths.h"
#include "components/sessions/content/content_serialized_navigation_builder.h"
#include "components/sessions/core/serialized_navigation_entry.h"
#include "components/sessions/core/serialized_user_agent_override.h"
#include "components/split_tabs/split_tab_id.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "tangent/browser/extensions/extension_api_adapter.h"
#include "tangent/browser/extensions/extension_topology.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/session/tangent_window_tag_controller.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/peek_navigation.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"
#include "tangent/browser/workspace/profile_restore_gate.h"
#include "ui/base/page_transition_types.h"

namespace tangent::production {
namespace {
// A loaded profile is usable by the workspace once its saved-tab authority
// is Ready. A profile rebind copies the space's folder between two bridges in
// one task, and a profile created by the profile sheet is rebound to the
// moment it exists, while its BookmarkModel is still loading. A Ready bridge
// completes synchronously; teardown before Ready fails the load.
class SavedTabsReadyWaiter : public TangentSavedTabBridge::Observer {
public:
  static void Run(Profile *profile, workspace::ProfileLoader::Callback callback) {
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    if (!bridge || bridge->ready()) {
      std::move(callback).Run(bridge != nullptr);
      return;
    }
    // Owns itself until the bridge becomes Ready or is destroyed.
    new SavedTabsReadyWaiter(bridge, std::move(callback));
  }

  void OnTangentSavedTabsChanged(TangentSavedTabBridge *bridge) override {
    if (bridge->ready()) {
      Finish(true);
    }
  }
  void OnTangentSavedTabsDestroyed(TangentSavedTabBridge *) override {
    Finish(false);
  }

private:
  SavedTabsReadyWaiter(TangentSavedTabBridge *bridge,
                       workspace::ProfileLoader::Callback callback)
      : callback_(std::move(callback)) {
    observation_.Observe(bridge);
  }

  void Finish(bool ready) {
    observation_.Reset();
    workspace::ProfileLoader::Callback callback = std::move(callback_);
    delete this;
    std::move(callback).Run(ready);
  }

  workspace::ProfileLoader::Callback callback_;
  base::ScopedObservation<TangentSavedTabBridge, TangentSavedTabBridge::Observer>
      observation_{this};
};

// ProfileLoader over ProfileManager. The already-loaded fast path completes
// synchronously (a same-profile selection must not gain a task hop).
class ProductionProfileLoader : public workspace::ProfileLoader {
public:
  bool Exists(const ProfileKey &profile_key) const override {
    ProfileManager *manager =
        g_browser_process ? g_browser_process->profile_manager() : nullptr;
    base::FilePath user_data_dir;
    const std::optional<workspace::DurableProfileKey> durable_profile =
        workspace::DurableProfileKey::CreateExact(profile_key.value());
    if (!manager || !durable_profile ||
        !base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
      return false;
    }
    ProfileAttributesEntry *entry =
        manager->GetProfileAttributesStorage().GetProfileAttributesWithPath(
            user_data_dir.Append(durable_profile->basename().path()));
    return entry && !entry->IsOmitted() && !entry->IsSigninRequired();
  }

  void Load(const ProfileKey &profile_key, Callback callback) override {
    ProfileManager *manager =
        g_browser_process ? g_browser_process->profile_manager() : nullptr;
    base::FilePath user_data_dir;
    const std::optional<workspace::DurableProfileKey> durable_profile =
        workspace::DurableProfileKey::CreateExact(profile_key.value());
    if (!manager || !durable_profile ||
        !base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
      std::move(callback).Run(false);
      return;
    }
    const base::FilePath path =
        user_data_dir.Append(durable_profile->basename().path());
    if (Profile *loaded = manager->GetProfileByPath(path)) {
      SavedTabsReadyWaiter::Run(loaded, std::move(callback));
      return;
    }
    // Loads from disk, never creates. With DestroyProfileOnBrowserClose this is
    // the normal path for a profile whose last window closed. No Browser window
    // is created, shown, or focused here: host materialization is
    // PrepareSpace's job, after the load completes and is generation-checked by
    // the coordinator.
    manager->LoadProfileByPath(path, /*incognito=*/false,
                               base::BindOnce(
                                   [](Callback callback, Profile *profile) {
                                     if (!profile) {
                                       std::move(callback).Run(false);
                                       return;
                                     }
                                     SavedTabsReadyWaiter::Run(
                                         profile, std::move(callback));
                                   },
                                   std::move(callback)));
  }
};

// SpaceHostBackend over the permanent-host registry. Host binding is the
// coordinator's job — this only materializes/retires physical hosts.
//
// Per-profile lazy restore: before a profile's first host materialization,
// its persisted regular session is replayed once through stock Chromium
// SessionRestore. Tagged kSpace windows come back hidden and are adopted/
// validated through AdoptRestoredSpaceHost (wired at the session_restore.cc
// hand-over seam); a profile restored at startup (or with nothing persisted)
// is a no-op.
class ProductionSpaceHostBackend : public workspace::SpaceHostBackend {
public:
  void PrepareSpace(const SpaceId &space_id, const ProfileKey &profile_key,
                    Callback callback) override {
    PrepareSpaceImpl(space_id, profile_key, /*allow_candidate_rebind=*/false,
                     std::move(callback));
  }

  void PrepareSpaceForRebind(const SpaceId &space_id,
                             const ProfileKey &profile_key,
                             Callback callback) override {
    PrepareSpaceImpl(space_id, profile_key, /*allow_candidate_rebind=*/true,
                     std::move(callback));
  }

private:
  void PrepareSpaceImpl(const SpaceId &space_id, const ProfileKey &profile_key,
                        bool allow_candidate_rebind, Callback callback) {
    // Re-resolve the Profile by key: it may have been destroyed between the
    // load completion and this queue slot.
    Profile *profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      std::move(callback).Run(HostPreparationResult{false, std::nullopt});
      return;
    }
    const bool known_attempt = restore_gate_.has_profile(profile_key);
    if (!known_attempt && profile->restored_last_session() &&
        !SessionRestore::IsRestoring(profile)) {
      restore_gate_.MarkCompleted(profile_key);
      FinishPrepare(space_id, profile_key, allow_candidate_rebind,
                    std::move(callback));
      return;
    }
    if (restore_gate_.state(profile_key) ==
        workspace::ProfileRestoreGate::State::kCompleted) {
      FinishPrepare(space_id, profile_key, allow_candidate_rebind,
                    std::move(callback));
      return;
    }

    const auto disposition = restore_gate_.Request(
        profile_key,
        base::BindOnce(&ProductionSpaceHostBackend::OnRestoreReady,
                       weak_factory_.GetWeakPtr(), space_id, profile_key,
                       allow_candidate_rebind, std::move(callback)));
    if (disposition ==
            workspace::ProfileRestoreGate::RequestDisposition::kQueued ||
        SessionRestore::IsRestoring(profile)) {
      return;
    }

    // Restore pumps a nested run loop, so unwind any GPUI dispatch first.
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&ProductionSpaceHostBackend::StartRestore,
                                  weak_factory_.GetWeakPtr(), profile_key));
  }

public:
  void OnProfileRestoreComplete(const ProfileKey &profile_key,
                                bool success) override {
    VLOG(1) << "tangent-diag: restore complete " << profile_key.value()
            << " success=" << success;
    Profile *profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      // The profile went away under the restore; nothing can be prepared in
      // it, and its next load restores afresh.
      OnProfileRestoreAbandoned(profile_key);
      return;
    }
    const bool backend_started_restore =
        backend_started_restores_.erase(profile_key) > 0;
    if (!success) {
      // Final either way: the restorer already offered every window it could
      // read, and replaying the same file would only materialize those hosts a
      // second time. The unreadable remainder is lost, as it is for stock
      // Chromium.
      LOG(ERROR) << "tangent-diag: session restore for profile "
                 << profile_key.value()
                 << " hit a read error; continuing with what it restored";
    }
    if (backend_started_restore) {
      CloseStaleVisibleWindows(profile);
    }
    std::vector<workspace::ProfileRestoreGate::Callback> waiters =
        restore_gate_.Complete(profile_key);
    // Post each waiter separately. The first callback can create and bind a
    // host through the coordinator before the next queued prepare resolves
    // the same space, so a restore burst cannot materialize duplicates.
    for (auto &waiter : waiters) {
      base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE, base::BindOnce(std::move(waiter), true));
    }
  }

  void OnProfileRestoreAbandoned(const ProfileKey &profile_key) override {
    VLOG(1) << "tangent-diag: restore abandoned " << profile_key.value();
    backend_started_restores_.erase(profile_key);
    std::vector<workspace::ProfileRestoreGate::Callback> waiters =
        restore_gate_.Abandon(profile_key);
    if (waiters.empty()) {
      // Not in flight: this restorer's exit follows its own completion.
      return;
    }
    if (Profile *profile = LoadedProfileForKey(profile_key.value())) {
      // SessionRestore sets this at attempt start. The attempt processed no
      // window, so the next prepare must replay the session.
      profile->set_restored_last_session(false);
    }
    for (auto &waiter : waiters) {
      base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE, base::BindOnce(std::move(waiter), false));
    }
  }

  bool IsProfileRestoreCompleteForTesting(
      const ProfileKey &profile_key) const override {
    return restore_gate_.state(profile_key) ==
           workspace::ProfileRestoreGate::State::kCompleted;
  }

  void RetireHost(HostHandle host) override {
    TangentPresenterManager::GetInstance()->RetireHost(host);
  }

  // A rebind moves the space's tabs (docs/tab-model.md, "Profile binding and
  // lifetime"). A WebContents cannot change BrowserContext, so each tab is
  // re-created in the candidate host from its navigation history with the
  // same TangentTabId (equal ids in different profiles are valid). Cookies,
  // logins and page state stay with the old profile. Both orders and splits
  // are read back from the two TabStripModels for the receipt.
  std::optional<workspace::RebindTabCarryReceipt>
  CarryTabsForRebind(HostHandle source_host, HostHandle target_host) override {
    TangentPresenterManager *manager = TangentPresenterManager::GetInstance();
    Browser *source = manager->ResolveHostBrowser(source_host);
    Browser *target = manager->ResolveHostBrowser(target_host);
    if (!source || !target || source == target ||
        !HostTabIds(target).empty()) {
      return std::nullopt;
    }
    TabStripModel *source_model = source->tab_strip_model();
    TabStripModel *target_model = target->tab_strip_model();
    bool drop_one_tab =
        std::exchange(g_fail_next_rebind_tab_carry_for_testing, false);
    for (int index = 0; index < source_model->count(); ++index) {
      content::WebContents *contents = source_model->GetWebContentsAt(index);
      const base::Uuid *tab_uuid = TangentTabId::Get(contents);
      if (!IsPresentableContents(contents) || !tab_uuid) {
        continue;
      }
      if (std::exchange(drop_one_tab, false)) {
        continue;
      }
      std::vector<sessions::SerializedNavigationEntry> navigations;
      content::NavigationController &controller = contents->GetController();
      for (int entry = 0; entry < controller.GetEntryCount(); ++entry) {
        navigations.push_back(
            sessions::ContentSerializedNavigationBuilder::FromNavigationEntry(
                entry, controller.GetEntryAtIndex(entry)));
      }
      int selected = controller.GetLastCommittedEntryIndex();
      if (navigations.empty()) {
        // A tab that has not committed its first navigation still has a
        // visible destination; carry that as a one-entry history.
        sessions::SerializedNavigationEntry only;
        only.set_index(0);
        only.set_virtual_url(contents->GetVisibleURL());
        only.set_original_request_url(contents->GetVisibleURL());
        only.set_title(contents->GetTitle());
        only.set_transition_type(ui::PAGE_TRANSITION_AUTO_TOPLEVEL);
        navigations.push_back(std::move(only));
        selected = 0;
      }
      std::map<std::string, std::string> extra_data;
      TangentTabId::PopulateExtraData(contents, &extra_data);
      chrome::AddRestoredTab(
          target, navigations, target_model->count(),
          std::clamp(selected, 0, static_cast<int>(navigations.size()) - 1),
          /*extension_app_id=*/std::string(), /*group=*/std::nullopt,
          /*select=*/false, /*pin=*/false, contents->GetLastActiveTimeTicks(),
          contents->GetLastActiveTime(), /*storage_namespace=*/nullptr,
          sessions::SerializedUserAgentOverride(), extra_data,
          /*from_session_restore=*/false, /*is_active_browser=*/false);
    }
    // Splits follow the tabs: each source split is re-formed from the same
    // ordered tab ids in the target model.
    for (const std::vector<TabId> &split : HostSplits(source)) {
      if (split.size() < 2 || split.size() > workspace::kMaxSplitPanes) {
        continue;
      }
      content::WebContents *first = ResolveTabInHost(target, split.front());
      content::WebContents *second = ResolveTabInHost(target, split.back());
      if (!first || !second) {
        continue;
      }
      const std::optional<split_tabs::SplitTabId> source_split =
          source_model->GetSplitForTab(source_model->GetIndexOfWebContents(
              ResolveTabInHost(source, split.front())));
      split_tabs::SplitTabData *source_data =
          source_split ? source_model->GetSplitData(*source_split) : nullptr;
      if (split.size() > 2) {
        std::vector<int> indices;
        for (const auto& id : split) {
          auto* contents = ResolveTabInHost(target, id);
          if (!contents) {
            break;
          }
          const int index = target_model->GetIndexOfWebContents(contents);
          if (!target_model->ContainsIndex(index) ||
              (!indices.empty() && index != indices.back() + 1)) {
            break;
          }
          indices.push_back(index);
        }
        if (source_data && indices.size() == split.size()) {
          target_model->RestoreSplit(split_tabs::SplitTabId::GenerateNew(),
                                     indices, *source_data->visual_data());
        }
        continue;
      }
      SplitParticipants(*first, *second).Commit(
          *target_model,
          source_data ? *source_data->visual_data()
                      : split_tabs::SplitTabVisualData(),
          split_tabs::SplitTabCreatedSource::kDuplicateSplit);
    }
    if (const base::Uuid *active_uuid =
            source_model->GetActiveWebContents()
                ? TangentTabId::Get(source_model->GetActiveWebContents())
                : nullptr) {
      if (content::WebContents *active = TangentTabId::FindInModel(
              target_model, *active_uuid)) {
        target_model->ActivateTabAt(target_model->GetIndexOfWebContents(active));
      }
    }
    workspace::RebindTabCarryReceipt receipt{source_host, target_host};
    receipt.source_tabs = HostTabIds(source);
    receipt.carried_tabs = HostTabIds(target);
    receipt.source_splits = HostSplits(source);
    receipt.carried_splits = HostSplits(target);
    return receipt;
  }

  // Host activation follows focus: the coordinator issues this only for the
  // FOCUSED viewport's displayed tab. Chromium behaviors keyed on the host's
  // active tab (foreground insertion, close-selects-neighbor, command targets)
  // then track the window the user is in. No-op when the tab is already active
  // or unresolvable — activation is a follower, never a source of truth.
  void ActivateTab(HostHandle host, const TabId &tab_id) override {
    Browser *browser =
        TangentPresenterManager::GetInstance()->ResolveHostBrowser(host);
    content::WebContents *contents = ResolveTabInHost(browser, tab_id);
    if (!contents) {
      return;
    }
    TabStripModel *model = browser->tab_strip_model();
    const int index = model->GetIndexOfWebContents(contents);
    if (index != TabStripModel::kNoTab && index != model->active_index()) {
      // Activation in a hidden host is side-effect-free at the view layer: the
      // steal-prevention seam (ShouldBindActiveContentsToBrowserView)
      // suppresses the hidden BrowserView's contents bind, and the claims-aware
      // hider owns visibility for unclaimed tabs. The Browser-side activation
      // machinery (command state, exclusive access) still runs — that is the
      // point of activation-follows-focus.
      VLOG(1) << "tangent-diag: host ActivateTab tab=" << tab_id.value()
              << " contents=" << contents;
      model->ActivateTabAt(index);
    }
  }

  // Favorites-host active-follows-focus: the focused viewport's displayed
  // FAVORITE activates in its owning host — the profile's favorites host, which
  // has no HostHandle (per-profile, presenter-managed, never bound into
  // WorkspaceState), so it resolves through the viewport's committed profile.
  // Same follower discipline as ActivateTab: no-op when the tab is already
  // active or unresolvable, and the active index is never a resolution input.
  void ActivateFavorite(const ViewportId &viewport_id,
                        const TabId &tab_id) override {
    Browser *browser =
        TangentWorkspaceService::GetInstance()->FavoritesHostBrowser(
            viewport_id.value());
    content::WebContents *contents = ResolveTabInHost(browser, tab_id);
    if (!contents) {
      return;
    }
    TabStripModel *model = browser->tab_strip_model();
    const int index = model->GetIndexOfWebContents(contents);
    if (index != TabStripModel::kNoTab && index != model->active_index()) {
      // Like space hosts, activation in the hidden favorites host is
      // view-layer side-effect-free (the steal-prevention seam suppresses
      // the hidden BrowserView's contents bind); the Browser-side
      // activation machinery still runs, which is the point.
      VLOG(1) << "tangent-diag: favorites host ActivateFavorite tab="
              << tab_id.value() << " contents=" << contents;
      model->ActivateTabAt(index);
    }
  }

private:
  void StartRestore(const ProfileKey &profile_key) {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      OnProfileRestoreAbandoned(profile_key);
      return;
    }
    // Another restore may have started after PrepareSpace posted this task.
    // Join it and let the shared completion seam drain this gate.
    if (SessionRestore::IsRestoring(profile)) {
      return;
    }
    // Quit never prepares a host: the space stays hostless, its restore
    // abandoned.
    if (browser_shutdown::IsTryingToQuit() ||
        browser_shutdown::HasShutdownStarted()) {
      VLOG(1) << "tangent-diag: restore abandoned, quitting "
              << profile_key.value();
      OnProfileRestoreAbandoned(profile_key);
      return;
    }
    VLOG(1) << "tangent-diag: restore start " << profile_key.value()
            << " restored_last_session=" << profile->restored_last_session();
    if (!profile->restored_last_session()) {
      backend_started_restores_.insert(profile_key);
      // Asynchronous: the gate opens through the completion seam or the
      // restorer's exit. A synchronous restore nested a run loop here, and a
      // quit that ran inside it shut the session service down under the read,
      // so the restore never returned and quit hung.
      SessionRestore::RestoreSession(profile, /*browser=*/nullptr,
                                     SessionRestore::RESTORE_BROWSER,
                                     StartupTabs());
    }
    // A restore that returned without starting a restorer had no session to
    // replay (or it was already replayed). A restore still running reports
    // through the seam or its restorer's exit.
    if (restore_gate_.state(profile_key) ==
            workspace::ProfileRestoreGate::State::kInFlight &&
        !SessionRestore::IsRestoring(profile)) {
      VLOG(1) << "tangent-diag: restore returned without completion seam "
              << profile_key.value();
      OnProfileRestoreComplete(profile_key, false);
    }
  }

  void OnRestoreReady(const SpaceId &space_id, const ProfileKey &profile_key,
                      bool allow_candidate_rebind, Callback callback,
                      bool success) {
    if (!success) {
      std::move(callback).Run(HostPreparationResult{false, std::nullopt});
      return;
    }
    FinishPrepare(space_id, profile_key, allow_candidate_rebind,
                  std::move(callback));
  }

  // A lazily restored profile owns only hidden space hosts: Tangent has exactly
  // one visible viewport shell (the primary profile's). A non-space window in a
  // secondary profile's session is stale shell state persisted while that
  // profile was primary — disposable by design. Close it instead of letting a
  // second visible window appear mid-run.
  void CloseStaleVisibleWindows(Profile *profile) {
    for (BrowserWindowInterface *window : GetAllBrowserWindowInterfaces()) {
      if (!window || window->GetProfile() != profile ||
          window->IsDeleteScheduled() || IsInternalBrowser(window)) {
        continue;
      }
      Browser *browser = tangent::BrowserForInterface(window);
      if (!browser || !browser->GetWindow()) {
        continue;
      }
      // ONLY restore-materialized windows are stale shell state. The replay can
      // run for a profile that already owns the live viewport driving this very
      // selection (first selection on a profile with no restored session — e.g.
      // a fresh profile, or the browser-test harness), and an unfiltered sweep
      // closed that live viewport mid-selection. A live shell is never
      // CreationSource::kSessionRestore.
      if (BrowserInitState::From(browser)->creation_source() !=
          BrowserInitState::CreationSource::kSessionRestore) {
        continue;
      }
      VLOG(1) << "Closing stale restored visible window of lazily restored "
                 "profile "
              << profile->GetBaseName().AsUTF8Unsafe();
      browser->GetWindow()->Close();
    }
  }

  void FinishPrepare(const SpaceId &space_id, const ProfileKey &profile_key,
                     bool allow_candidate_rebind, Callback callback) {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      std::move(callback).Run(HostPreparationResult{false, std::nullopt});
      return;
    }
    TangentPresenterManager *hosts = TangentPresenterManager::GetInstance();
    TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();
    const std::optional<SpaceRecord> space =
        service->FindSpace(space_id.value());
    if (!space ||
        (!allow_candidate_rebind && space->profile_key != profile_key)) {
      std::move(callback).Run(HostPreparationResult{false, std::nullopt});
      return;
    }
    Browser *bound_host =
        space->host ? hosts->ResolveHostBrowser(*space->host) : nullptr;
    VLOG(1) << "tangent-diag: host prepare space=" << space_id.value()
            << " bound="
            << (space->host ? base::NumberToString(space->host->value())
                            : std::string("none"))
            << " resolved=" << bound_host << " profile_match="
            << (bound_host && bound_host->GetProfile() == profile);
    if (space->profile_key == profile_key && space->host) {
      Browser *host = bound_host;
      if (!host || host->GetProfile() != profile ||
          GetInternalBrowserRole(host->GetSessionID().id()) !=
              InternalBrowserRole::kSpace) {
        std::move(callback).Run(HostPreparationResult{false, std::nullopt});
        return;
      }
      std::move(callback).Run(HostPreparationResult{
          true, PreparedHost{space_id, profile_key, *space->host}});
      return;
    }
    std::optional<TangentPresenterManager::RegisteredSpaceHost> created =
        hosts->CreateSpaceBrowser(space_id.value(), profile);
    if (!created) {
      std::move(callback).Run(HostPreparationResult{false, std::nullopt});
      return;
    }
    std::move(callback).Run(HostPreparationResult{
        true, PreparedHost{space_id, profile_key, created->handle}});
  }

  workspace::ProfileRestoreGate restore_gate_;
  std::set<ProfileKey> backend_started_restores_;

  base::WeakPtrFactory<ProductionSpaceHostBackend> weak_factory_{this};
};
}  // namespace

std::unique_ptr<workspace::ProfileLoader> MakeProfileLoader() {
  return std::make_unique<ProductionProfileLoader>();
}

std::unique_ptr<workspace::SpaceHostBackend> MakeSpaceHostBackend() {
  return std::make_unique<ProductionSpaceHostBackend>();
}

}  // namespace tangent::production
