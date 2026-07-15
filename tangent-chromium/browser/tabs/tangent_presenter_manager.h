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
// exactly one parking Browser per Profile and one presenter Browser per
// (viewport UUID, Profile). All methods are UI-sequence only.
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
  using BrowserFactory = base::RepeatingCallback<
      Browser*(Profile*, InternalBrowserRole, const std::string&)>;

  // Called immediately after creation so the platform/view layer can make the
  // internal window permanently non-presentable. This avoids a dependency on
  // TangentBrowserView while keeping headless policy explicit.
  using BrowserCreatedCallback = base::RepeatingCallback<
      void(Browser*, InternalBrowserRole, const std::string&)>;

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
  Browser* GetOrCreatePresenterBrowser(const std::string& viewport_id,
                                       Profile* profile);

  Browser* GetParkingBrowserForTesting(Profile* profile) const;
  Browser* GetPresenterBrowserForTesting(const std::string& viewport_id,
                                         Profile* profile) const;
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

  struct PresenterKey {
    std::string viewport_id;
    std::string profile_key;

    bool operator<(const PresenterKey& other) const;
  };

  struct PresenterEntry : BrowserEntry {
    PresenterKey key;
    std::string mounted_space_id;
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
                                        const std::string& viewport_id);
  static std::string ProfileKey(Profile* profile);

  uint64_t NextGeneration(const std::string& viewport_id);
  bool IsCurrent(const std::string& viewport_id, uint64_t generation) const;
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
  const PresenterEntry* FindPresenterEntry(const std::string& viewport_id,
                                           Profile* profile) const;
  bool MoveAllTabs(Browser* source, Browser* target);
  bool MoveTabsAtIndices(Browser* source,
                         Browser* target,
                         std::vector<int> indices);
  bool UnmountPresenter(PresenterEntry& presenter);
  void ClearEmptyPresenterMetadata();
  void PruneStaleEntries();

  OrderedSpaceTabsResolver resolver_;
  BrowserFactory browser_factory_;
  BrowserCreatedCallback browser_created_callback_;
  TabMoveObservationPauser tab_move_observation_pauser_;
  std::map<std::string, BrowserEntry> parking_browsers_;
  std::map<PresenterKey, PresenterEntry> presenters_;
  std::map<std::string, uint64_t> viewport_generations_;
  bool transaction_in_progress_ = false;

  SEQUENCE_CHECKER(sequence_checker_);
  base::WeakPtrFactory<TangentPresenterManager> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_TABS_TANGENT_PRESENTER_MANAGER_H_
