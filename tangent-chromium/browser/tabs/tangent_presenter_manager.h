// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TABS_TANGENT_PRESENTER_MANAGER_H_
#define TANGENT_BROWSER_TABS_TANGENT_PRESENTER_MANAGER_H_

#include <cstdint>
#include <map>
#include <string>
#include <vector>

#include "base/functional/callback.h"
#include "base/memory/weak_ptr.h"
#include "base/no_destructor.h"
#include "base/sequence_checker.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/workspace/workspace_state.h"

class Browser;
class BrowserWindowInterface;
class Profile;

namespace content {
class WebContents;
}

namespace tangent {

// One live tab in the workspace reducer's authoritative order. The resolver
// supplies both current physical ownership and weak contents identity; the
// manager never guesses either from an active Browser or a visible view.
struct PresenterSpaceTab {
  base::WeakPtr<BrowserWindowInterface> owner;
  base::WeakPtr<content::WebContents> contents;
  bool selected = false;
};

enum class PresenterTransactionStatus {
  kMounted,
  kUnmounted,
  kCancelled,
  kInvalidRequest,
  kProfileDestroyed,
  kBrowserCreationFailed,
  kResolutionFailed,
  // A logical space has one physical presenter. A second viewport must not
  // steal its TabModels while the first viewport still publishes them.
  kSpacePresentedElsewhere,
  kInvariantViolation,
};

struct PresenterTransactionResult {
  PresenterTransactionStatus status =
      PresenterTransactionStatus::kInvalidRequest;
  uint64_t generation = 0;
  std::string viewport_id;
  std::string space_id;
  base::WeakPtr<BrowserWindowInterface> presenter;
  base::WeakPtr<content::WebContents> selected_contents;
};

// Owns the physical storage topology beneath Tangent's logical tab model:
// exactly one permanent internal Browser per logical space. A space Browser's
// TabStripModel is the sole live authority for that space's tabs. Viewports
// only claim and present a space Browser; switching never moves its tabs.
//
// The parking Browser exists only as a bounded legacy-import staging area. It
// is not used after tabs have been adopted by their permanent space hosts.
// All methods are UI-sequence only.
//
// A mount is deliberately two-phase. The caller-provided resolver may load a
// profile or materialize restored tabs asynchronously. Every request receives
// a monotonically increasing viewport generation; a late resolver completion
// cannot overwrite a newer mount. The commit moves owning tabs::TabModel
// objects (including complete group/split collections) rather than recreating
// WebContents, preserving TabFeatures and Chromium lifecycle state.
class TangentPresenterManager {
 public:
  using ResolveResultCallback =
      base::OnceCallback<void(bool, std::vector<PresenterSpaceTab>)>;
  using OrderedSpaceTabsResolver = base::RepeatingCallback<
      void(base::WeakPtr<Profile>, const std::string&, ResolveResultCallback)>;
  using TransactionCallback =
      base::OnceCallback<void(PresenterTransactionResult)>;

  // Default creation sets the internal role and viewport id in CreateParams
  // before Browser::Create. The injectable factory exists for browser tests;
  // production must preserve the same creation-time role contract.
  using BrowserFactory = base::RepeatingCallback<Browser*(Profile*,
                                                          InternalBrowserRole,
                                                          const std::string&,
                                                          const std::string&)>;

  // Called immediately after creation so the platform/view layer can make the
  // internal window permanently non-presentable. This avoids a dependency on
  // TangentBrowserView while keeping headless policy explicit.
  using BrowserCreatedCallback =
      base::RepeatingCallback<void(Browser*,
                                   InternalBrowserRole,
                                   const std::string&,
                                   const std::string&)>;

  // Begins any profile-scoped observation pause needed around a physical tab
  // move and returns its end closure. The saved-tab-group adapter uses this to
  // retain ScopedLocalObservationPauser across detach + every insert without
  // coupling the tabs layer to TabGroupSyncService.
  using TabMoveObservationPauser =
      base::RepeatingCallback<base::OnceClosure(Profile*)>;

  static TangentPresenterManager* GetInstance();

  TangentPresenterManager(const TangentPresenterManager&) = delete;
  TangentPresenterManager& operator=(const TangentPresenterManager&) = delete;

  void SetOrderedSpaceTabsResolver(OrderedSpaceTabsResolver resolver);
  void SetBrowserCreatedCallback(BrowserCreatedCallback callback);
  void SetTabMoveObservationPauser(TabMoveObservationPauser pauser);

  uint64_t MountSpace(const std::string& viewport_id,
                      Profile* profile,
                      const std::string& space_id,
                      TransactionCallback callback = {});
  uint64_t UnmountViewport(const std::string& viewport_id,
                           TransactionCallback callback = {});

  Browser* GetOrCreateParkingBrowser(Profile* profile);
  Browser* GetOrCreateSpaceBrowser(const std::string& space_id,
                                   Profile* profile);
  Browser* GetSpaceBrowser(const std::string& space_id,
                           Profile* profile) const;

  // Runtime queries are resolved from the same browser-free WorkspaceState
  // exercised by the deterministic and fuzz tests. Callers must not infer a
  // committed presentation from BrowserList order or a copied UI context.
  Browser* GetCommittedSpaceBrowser(const std::string& viewport_id) const;
  std::string GetCommittedSpaceId(const std::string& viewport_id) const;
  bool IsCommittedPresentation(const std::string& viewport_id,
                               const std::string& space_id,
                               Browser* space_browser) const;

  // Moves every restored/live TabModel out of a physical viewport shell and
  // into the profile parking Browser. Startup uses this after logical
  // placement has been reconciled and before mounting the selected space, so
  // visible Browser models never remain a second source of tab ownership.
  bool ParkViewportTabs(Browser* viewport_browser);

  Browser* GetParkingBrowserForTesting(Profile* profile) const;
  std::string MountedSpaceForTesting(const std::string& viewport_id,
                                     Profile* profile) const;
  uint64_t GenerationForTesting(const std::string& viewport_id) const;
  void SetBrowserFactoryForTesting(BrowserFactory factory);

 private:
  friend class base::NoDestructor<TangentPresenterManager>;

  struct BrowserEntry {
    base::WeakPtr<Profile> profile;
    base::WeakPtr<BrowserWindowInterface> browser;
  };

  struct PresenterEntry : BrowserEntry {
    std::string space_id;
    workspace::HostHandle host_handle{0};
    bool adopted_legacy_tabs = false;
  };

  struct MountRequest {
    std::string viewport_id;
    std::string space_id;
    std::string profile_key;
    base::WeakPtr<Profile> profile;
    uint64_t generation = 0;
    TransactionCallback callback;
  };

  struct UnmountRequest {
    std::string viewport_id;
    uint64_t generation = 0;
    TransactionCallback callback;
  };

  TangentPresenterManager();
  ~TangentPresenterManager();

  static Browser* CreateInternalBrowser(Profile* profile,
                                        InternalBrowserRole role,
                                        const std::string& viewport_id,
                                        const std::string& space_id);
  static std::string ProfileKey(Profile* profile);
  static workspace::ProfileKey WorkspaceProfileKey(Profile* profile);

  bool IsCurrent(const std::string& viewport_id, uint64_t generation) const;
  bool EnsureWorkspaceIdentity(const std::string& viewport_id,
                               const std::string& space_id,
                               Profile* profile);
  workspace::SelectionToken SelectionTokenFor(
      const MountRequest& request) const;
  workspace::HostHandle NextHostHandle();
  void CheckWorkspaceInvariants() const;
  void StartMount(MountRequest request);
  void OnSpaceTabsResolved(MountRequest request,
                           bool success,
                           std::vector<PresenterSpaceTab> resolved_tabs);
  void StartUnmount(UnmountRequest request);

  PresenterTransactionResult CommitMount(
      const MountRequest& request,
      std::vector<PresenterSpaceTab> resolved_tabs);
  PresenterTransactionResult CommitUnmount(const UnmountRequest& request);
  PresenterTransactionResult ResultFor(PresenterTransactionStatus status,
                                       const std::string& viewport_id,
                                       const std::string& space_id,
                                       uint64_t generation) const;
  void RunCallback(TransactionCallback callback,
                   PresenterTransactionResult result);

  Browser* ResolveBrowser(
      const base::WeakPtr<BrowserWindowInterface>& browser) const;
  const PresenterEntry* FindSpaceEntry(const std::string& space_id,
                                       Profile* profile) const;
  bool MoveAllTabs(Browser* source, Browser* target);
  bool MoveTabsAtIndices(Browser* source,
                         Browser* target,
                         std::vector<int> indices);
  void PruneStaleEntries();

  OrderedSpaceTabsResolver resolver_;
  BrowserFactory browser_factory_;
  BrowserCreatedCallback browser_created_callback_;
  TabMoveObservationPauser tab_move_observation_pauser_;
  workspace::WorkspaceState workspace_state_;
  std::map<std::string, BrowserEntry> parking_browsers_;
  std::map<std::string, PresenterEntry> presenters_;
  uint64_t next_host_handle_ = 0;
  bool transaction_in_progress_ = false;

  SEQUENCE_CHECKER(sequence_checker_);
  base::WeakPtrFactory<TangentPresenterManager> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_TABS_TANGENT_PRESENTER_MANAGER_H_
