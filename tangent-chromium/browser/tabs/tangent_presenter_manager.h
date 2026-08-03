// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TABS_TANGENT_PRESENTER_MANAGER_H_
#define TANGENT_BROWSER_TABS_TANGENT_PRESENTER_MANAGER_H_

#include <cstdint>
#include <map>
#include <optional>
#include <string>
#include <vector>

#include "base/callback_list.h"
#include "base/functional/callback.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/no_destructor.h"
#include "base/sequence_checker.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/workspace/workspace_state.h"

class Browser;
class BrowserWindowInterface;
class Profile;

namespace tangent {

// THE "is this Browser still commandable" predicate. One definition, because
// four independent copies of it drifted: a host that is delete-scheduled or
// already running its close sequence must never be handed to a caller that is
// about to mutate its TabStripModel or reparent its contents.
//
// DisplayContextRegistry deliberately does NOT use this: a viewport shell must
// stay resolvable while it is closing, because unregistering it is exactly the
// transaction that needs it. That is a different predicate, not a weaker copy
// of this one.
bool IsLiveBrowser(Browser* browser);
Browser* ResolveLiveBrowser(
    const base::WeakPtr<BrowserWindowInterface>& browser);

// Physical registry of Tangent's permanent internal host Browsers: exactly one
// hidden `InternalBrowserRole::kSpace` Browser per logical space, at most one
// hidden `InternalBrowserRole::kFavoritesHost` Browser per profile owning that
// profile's LIVE favorite instances, and one session-omitted
// `InternalBrowserRole::kPeek` Browser per Opening/Live Peek. Peek does NOT get
// a second registry: handle allocation, weak-Browser resolution, close
// subscription, and retirement are one mechanism, so a Peek handle can never
// collide with a space handle and a Peek host can never be resolved through the
// space accessor. A host's TabStripModel is the sole live authority for its
// tabs; viewports only present them. The favorites host's active tab FOLLOWS
// FOCUS: the coordinator activates the focused viewport's displayed favorite in
// it so stock tab/page commands route correctly. The alignment is
// activation-event-scoped, and the active index is a follower — never a source
// of truth or a displayed-tab resolution input.
//
// This class is deliberately NOT a workspace authority. It owns Browser
// creation (with creation-time role identity in CreateParams, before
// BrowserWindowFeatures/extension controllers initialize) and an incidental
// HostHandle -> weak Browser registry. It cannot answer which host a space
// has: that fact is read only from WorkspaceState::SpaceRecord::host and then
// resolved here by handle. All orchestration — profile loading, host binding,
// presentation, commit — lives in
// TangentWorkspaceService / WorkspaceCoordinator, which drives this registry
// through the SpaceHostBackend adapter. All methods are UI-sequence only.
//
// Rename to a host-registry name is deferred to a later cleanup phase.
class TangentPresenterManager {
 public:
  struct RegisteredSpaceHost {
    workspace::HostHandle handle{0};
    raw_ptr<Browser> browser = nullptr;
  };

  struct RegisteredPeekHost {
    workspace::PeekHostHandle handle{0};
    raw_ptr<Browser> browser = nullptr;
  };

  // The complete creation-time binding of one live kPeek Browser. This is a
  // PRODUCTION type, not a testing seam: the renderer navigation gateway must
  // recover the exact anchor/generation a physical host was created with before
  // it can build a command target, and the system-wide invariant checker must
  // enumerate both directions of the ownership chain (docs/peek.md, "Why a
  // Parked Peek is not a leak").
  struct PeekHostBinding {
    workspace::PeekHostHandle handle{0};
    workspace::ProfileScopedAnchor anchor;
    uint64_t generation = 0;
    raw_ptr<Browser> browser = nullptr;
  };

  // Default creation sets the internal role and space id in CreateParams
  // before Browser::Create. The injectable factory exists for browser tests;
  // production must preserve the same creation-time role contract.
  using BrowserFactory = base::RepeatingCallback<Browser*(Profile*,
                                                          InternalBrowserRole,
                                                          const std::string&)>;

  static TangentPresenterManager* GetInstance();

  TangentPresenterManager(const TangentPresenterManager&) = delete;
  TangentPresenterManager& operator=(const TangentPresenterManager&) = delete;

  // Creates and registers a new permanent host with kSpace identity present
  // before Browser::Create. This is a factory, not a get-or-create lookup:
  // callers must first derive any existing binding from WorkspaceState.
  std::optional<RegisteredSpaceHost> CreateSpaceBrowser(
      const std::string& space_id,
      Profile* profile);

  // Registers a kSpace host restored by Chromium session restore (creation-
  // time role identity already verified through CreateParams/the headless
  // registry). Catalog and duplicate-binding validation are the workspace
  // service/coordinator's job (AdoptRestoredSpaceHost); this is only physical
  // registration and returns the handle the coordinator must bind or retire.
  std::optional<RegisteredSpaceHost> AdoptRestoredHost(
      const std::string& space_id,
      Browser* browser);
  // Registers the visible OTR viewport Browser as its own ephemeral space
  // host. Retirement only drops this incidental handle; the native window is
  // already closing and must never be recursively closed here.
  std::optional<RegisteredSpaceHost> RegisterEphemeralViewportHost(
      Browser* browser);

  // Per-profile favorites host. Lazy: the host Browser is created on the
  // profile's first favorite materialization, with kFavoritesHost creation-time
  // identity in CreateParams. Keyed by the profile directory basename (the same
  // ProfileKey the workspace uses).
  Browser* GetOrCreateFavoritesBrowser(Profile* profile);
  Browser* GetFavoritesBrowser(Profile* profile) const;
  // Handle-free lookup for presentation backends that only carry the
  // committed space's ProfileKey (the committed space may be hostless while
  // a favorite is displayed).
  Browser* GetFavoritesBrowserForProfileKey(
      const std::string& profile_key) const;

  // Registers a kFavoritesHost Browser restored hidden by Chromium session
  // restore. Fails (false) on role mismatch or when the profile already has
  // a live favorites host (duplicate restored record); the caller owns
  // discarding the duplicate.
  bool AdoptRestoredFavoritesHost(Browser* browser);

  // Resolves a coordinator-published handle to its physical Browser. Handles
  // are unique per Browser incarnation so a delayed close notification from
  // an old host cannot unbind its replacement.
  Browser* ResolveHostBrowser(workspace::HostHandle handle) const;

  // Drops the registry entry for `handle` and closes its host Browser through
  // the normal Browser close path. Logical unbinding is the coordinator's
  // job; this is only the physical effect.
  void RetireHost(workspace::HostHandle handle);

  // Peek hosts. Creation stamps role, anchor, and
  // generation into CreateParams before Browser::Create, exactly like a space
  // host, and always sets omit_from_session_restore. Like every other entry
  // here this is an incidental physical index: it cannot answer whether a Peek
  // exists (WorkspaceState::peeks does) or where it renders (the ordinary
  // display map does).
  std::optional<RegisteredPeekHost> CreatePeekBrowser(
      Profile* profile,
      const workspace::ProfileScopedAnchor& anchor,
      uint64_t generation);
  Browser* ResolvePeekHost(workspace::PeekHostHandle handle) const;
  std::optional<PeekHostBinding> PeekHostFor(Browser* browser) const;
  std::vector<PeekHostBinding> PeekHostBindings() const;
  void RetirePeekHost(workspace::PeekHostHandle handle);

  void SetBrowserFactoryForTesting(BrowserFactory factory);

 private:
  friend class base::NoDestructor<TangentPresenterManager>;

  // One entry shape for every registered internal host. The role decides
  // which accessor may resolve it and what the close notification carries.
  struct HostEntry {
    InternalBrowserRole role = InternalBrowserRole::kNone;
    base::WeakPtr<BrowserWindowInterface> browser;
    base::CallbackListSubscription close_subscription;
    bool close_on_retire = true;
    // kPeek only. Empty/zero for every other role.
    workspace::ProfileScopedAnchor peek_anchor;
    uint64_t peek_generation = 0;
  };

  struct FavoritesHostEntry {
    base::WeakPtr<Profile> profile;
    base::WeakPtr<BrowserWindowInterface> browser;
  };

  TangentPresenterManager();
  ~TangentPresenterManager();

  static Browser* CreateInternalBrowser(Profile* profile,
                                        InternalBrowserRole role,
                                        const std::string& space_id);

  std::optional<RegisteredSpaceHost> RegisterSpaceHost(
      const std::string& space_id,
      Browser* browser);
  void OnSpaceHostDidClose(const std::string& space_id,
                           workspace::HostHandle expected_handle,
                           BrowserWindowInterface* closed_browser);
  void OnPeekHostDidClose(workspace::PeekHostHandle expected_handle,
                          BrowserWindowInterface* closed_browser);
  void PruneStaleFavoritesEntries();
  // The one handle allocator. Space and Peek handles are distinct STRONG
  // TYPES over the same process-global integer space, so a Peek incarnation
  // can never alias a space incarnation even after a host is retired.
  uint64_t NextHandleValue();
  const HostEntry* FindEntry(uint64_t handle, InternalBrowserRole role) const;

  BrowserFactory browser_factory_;
  // Incidental physical registry only. Space identity is deliberately absent
  // from the key/value; the close callback captures it solely to submit the
  // incarnation-safe coordinator notification.
  std::map<uint64_t, HostEntry> hosts_;
  // profile_key (directory basename) -> the profile's favorites host. No
  // HostHandle: favorites hosts are never bound into WorkspaceState — they
  // are per-profile presentation infrastructure, resolved directly by the
  // production backends.
  std::map<std::string, FavoritesHostEntry> favorites_hosts_;
  uint64_t next_host_handle_ = 0;

  SEQUENCE_CHECKER(sequence_checker_);
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_TABS_TANGENT_PRESENTER_MANAGER_H_
