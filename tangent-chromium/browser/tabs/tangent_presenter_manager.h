// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TABS_TANGENT_PRESENTER_MANAGER_H_
#define TANGENT_BROWSER_TABS_TANGENT_PRESENTER_MANAGER_H_

#include <cstdint>
#include <map>
#include <string>

#include "base/functional/callback.h"
#include "base/memory/weak_ptr.h"
#include "base/no_destructor.h"
#include "base/sequence_checker.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/workspace/workspace_state.h"

class Browser;
class BrowserWindowInterface;
class Profile;

namespace tangent {

// Physical registry of Tangent's permanent internal space-host Browsers:
// exactly one hidden `InternalBrowserRole::kSpace` Browser per logical space
//. A space host's TabStripModel is the sole live
// authority for that space's tabs; viewports only present it.
//
// This class is deliberately NOT a workspace authority. It owns Browser
// creation (with creation-time role identity in CreateParams, before
// BrowserWindowFeatures/extension controllers initialize) and the
// space -> {host Browser, HostHandle} map. All orchestration — profile
// loading, host binding, presentation, commit — lives in
// TangentWorkspaceService / WorkspaceCoordinator, which drives this registry
// through the SpaceHostBackend adapter. All methods are UI-sequence only.
//
// Rename to a host-registry name is deferred to a later cleanup phase.
class TangentPresenterManager {
 public:
  // Default creation sets the internal role and space id in CreateParams
  // before Browser::Create. The injectable factory exists for browser tests;
  // production must preserve the same creation-time role contract.
  using BrowserFactory = base::RepeatingCallback<Browser*(Profile*,
                                                          InternalBrowserRole,
                                                          const std::string&,
                                                          const std::string&)>;

  static TangentPresenterManager* GetInstance();

  TangentPresenterManager(const TangentPresenterManager&) = delete;
  TangentPresenterManager& operator=(const TangentPresenterManager&) = delete;

  // Returns the space's live permanent host, creating it (kSpace CreateParams
  // identity before Browser::Create, role verification after) when absent.
  // Fails (nullptr) when a live host already exists under a different
  // profile: profile rebinds must retire the old host first through the
  // workspace service transaction.
  Browser* GetOrCreateSpaceBrowser(const std::string& space_id,
                                   Profile* profile);
  Browser* GetSpaceBrowser(const std::string& space_id,
                           Profile* profile) const;

  // Registers a kSpace host restored by Chromium session restore (creation-
  // time role identity already verified through CreateParams/the headless
  // registry). Fails (false) when the space already has a live host — the
  // caller owns discarding the duplicate. Catalog validation is the workspace
  // service's job (AdoptRestoredSpaceHost); this is only the physical
  // registration.
  bool AdoptRestoredHost(const std::string& space_id, Browser* browser);

  // The space's host handle. Handles are allocated once per space id and are
  // stable across host re-creation, so WorkspaceState's host binding stays
  // consistent if a host Browser is ever replaced. Returns HostHandle(0)
  // when the space has no live host.
  workspace::HostHandle HostHandleForSpace(const std::string& space_id) const;
  Browser* ResolveHostBrowser(workspace::HostHandle handle) const;

  // Drops the registry entry for `handle` and closes its host Browser through
  // the normal Browser close path. Logical unbinding is the coordinator's
  // job; this is only the physical effect.
  void RetireHost(workspace::HostHandle handle);

  void SetBrowserFactoryForTesting(BrowserFactory factory);

 private:
  friend class base::NoDestructor<TangentPresenterManager>;

  struct HostEntry {
    base::WeakPtr<Profile> profile;
    base::WeakPtr<BrowserWindowInterface> browser;
    workspace::HostHandle handle{0};
  };

  TangentPresenterManager();
  ~TangentPresenterManager();

  static Browser* CreateInternalBrowser(Profile* profile,
                                        InternalBrowserRole role,
                                        const std::string& viewport_id,
                                        const std::string& space_id);

  Browser* ResolveBrowser(
      const base::WeakPtr<BrowserWindowInterface>& browser) const;
  workspace::HostHandle StableHandleForSpace(const std::string& space_id);
  void PruneStaleEntries();

  BrowserFactory browser_factory_;
  std::map<std::string, HostEntry> hosts_;
  // space_id -> its once-allocated handle (stable across host re-creation).
  std::map<std::string, workspace::HostHandle> stable_handles_;
  uint64_t next_host_handle_ = 0;

  SEQUENCE_CHECKER(sequence_checker_);
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_TABS_TANGENT_PRESENTER_MANAGER_H_
