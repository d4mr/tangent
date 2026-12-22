// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_WORKSPACE_WORKSPACE_COORDINATOR_H_
#define TANGENT_BROWSER_WORKSPACE_WORKSPACE_COORDINATOR_H_

#include <array>
#include <cstdint>
#include <deque>
#include <map>
#include <optional>
#include <string>
#include <utility>
#include <variant>
#include <vector>

#include "base/functional/callback.h"
#include "base/functional/function_ref.h"
#include "base/memory/raw_ref.h"
#include "base/memory/weak_ptr.h"
#include "tangent/browser/tabs/peek_trigger.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "ui/gfx/geometry/rect.h"

namespace tangent {
class ProfileDeletionWindows;
}

namespace tangent::workspace {

struct PreparedHost {
  SpaceId space_id;
  ProfileKey profile_key;
  HostHandle handle;
};

struct HostPreparationResult {
  bool success = false;
  // Empty spaces may intentionally remain hostless until their first live tab.
  std::optional<PreparedHost> host;
};

// A profile rebind moves the space (docs/tab-model.md, "Profile binding and
// lifetime"): every tab of the old host is re-created from its navigation
// history in the candidate host with the same TabId. Both orders are read
// back from the two host models after the copy; the coordinator commits only
// when they agree, tab for tab and split for split.
struct RebindTabCarryReceipt {
  HostHandle source_host;
  HostHandle target_host;
  std::vector<TabId> source_tabs;
  std::vector<TabId> carried_tabs;
  std::vector<std::vector<TabId>> source_splits;
  std::vector<std::vector<TabId>> carried_splits;
};

// The space's saved folder copied into the rebound profile's BookmarkModel
// with the same node UUIDs. Node counts are read back from both models. The
// source folder is removed only after the catalog commit, by the preflighted
// RemoveSpaceFolder; until then this copy is the only effect to undo.
struct SpaceFolderCopyReceipt {
  SpaceId space_id;
  ProfileKey source_profile_key;
  ProfileKey target_profile_key;
  size_t source_nodes = 0;
  size_t copied_nodes = 0;
  std::string folder_uuid = {};
};

// Browser-free result of resolving the BookmarkModel row and enforcing live
// identity across its two permitted host classes. `live_is_favorite` is set
// only when exactly one live instance exists; simultaneous matches fail the
// resolution rather than choosing a winner.
struct FavoriteRowResolution {
  bool success = false;
  bool is_favorite = false;
  bool has_live_instance = false;
  std::optional<bool> live_is_favorite;
};

struct FavoriteTargetPreparation {
  bool success = false;
  // Demotion may lazily create a space host that is not yet bound in
  // WorkspaceState. The coordinator validates it before effects and binds it
  // only in the final commit. Promotion's per-profile favorites host has no
  // WorkspaceState handle.
  std::optional<PreparedHost> space_host;
};

struct FavoriteHostSelectionReceipt {
  std::vector<size_t> selected_indices;
  std::optional<size_t> active_index;
  std::optional<size_t> anchor_index;

  friend bool operator==(const FavoriteHostSelectionReceipt &,
                         const FavoriteHostSelectionReceipt &) = default;
};

// Physical checked-effect receipt shared by every sanctioned same-profile
// Browser-to-Browser tab move. Browser session ids are the process-scoped host
// identities; domain receipts below add only their logical space/favourite
// context. The one production mover and its one rollback own all
// detach/insert and selection replay mechanics.
struct HostTabMoveReceipt {
  ProfileKey profile_key;
  TabId tab_id;
  int source_browser_session_id = -1;
  int target_browser_session_id = -1;
  size_t source_index = 0;
  size_t target_index = 0;
  FavoriteHostSelectionReceipt source_selection;
  FavoriteHostSelectionReceipt target_selection;

  friend bool operator==(const HostTabMoveReceipt &,
                         const HostTabMoveReceipt &) = default;
};

// Exact receipt for rollback of the sanctioned favorite host move. Indices and
// both models' complete selection states are captured before the detach and
// replayed verbatim; rollback never issues the opposite command.
struct FavoriteLiveMoveReceipt {
  SpaceId space_id;
  ProfileKey profile_key;
  TabId tab_id;
  bool moved_to_favorite = false;
  // Exact destination incarnation when demotion prepared a previously
  // hostless space. It is not yet a committed WorkspaceState binding while
  // effects/rollback run.
  std::optional<HostHandle> prepared_space_host;
  HostTabMoveReceipt host_move;

  friend bool operator==(const FavoriteLiveMoveReceipt &,
                         const FavoriteLiveMoveReceipt &) = default;
};

// Checked receipt for a live saved-tab move between two same-profile space
// hosts. External reconciliation uses it after BookmarkModel moved first;
// Tangent-authored moves pair it with a durable-row receipt in one transaction.
struct SavedSpaceLiveMoveReceipt {
  SpaceId source_space_id;
  SpaceId target_space_id;
  ProfileKey profile_key;
  TabId tab_id;
  std::optional<HostTabMoveReceipt> host_move = std::nullopt;
};

struct SavedSpaceLiveResolution {
  bool success = false;
  bool has_live_instance = false;
  bool live_in_target = false;
};

struct ExtensionTabMoveResolution {
  bool success = false;
  // Empty means the live tab is not saved. A value names the source-space
  // BookmarkModel row that must move in the same transaction as the live tab.
  std::optional<std::string> saved_id;
};

// The sibling belongs to the destination profile and space. Saved drops
// name a direct bookmark child, open drops name a live tab. Null appends.
struct OverviewPlacement {
  ProfileKey profile;
  std::optional<std::string> before;
};

struct SelectionTabMoveResolution {
  TabId tab_id;
  std::optional<std::string> saved_id;
  bool live = false;
  std::optional<size_t> insertion;
  std::optional<std::string> before_saved;
};

// A synchronous cross-profile move holds the original detached tab until
// the replacement presentation commits. Undo puts it back at its old index.
struct ProfileTabMoveReceipt {
  base::OnceCallback<bool()> undo;
  base::OnceCallback<bool()> remove_original_row;
};

struct SavedRowSpaceMoveReceipt {
  SpaceId source_space_id;
  SpaceId target_space_id;
  ProfileKey profile_key;
  TabId tab_id;
  std::string saved_id;
  std::string source_parent_id;
  std::string target_parent_id;
  size_t source_index = 0;
  size_t target_index = 0;
  bool target_folder_created = false;
};

struct FavoriteLiveResolution {
  bool success = false;
  bool has_live_instance = false;
  bool live_is_favorite = false;
};

class ProfileLoader {
public:
  using Callback = base::OnceCallback<void(bool)>;

  virtual ~ProfileLoader() = default;
  virtual bool Exists(const ProfileKey &profile_key) const = 0;
  virtual void Load(const ProfileKey &profile_key, Callback callback) = 0;
};

class SpaceHostBackend {
public:
  using Callback = base::OnceCallback<void(HostPreparationResult)>;

  virtual ~SpaceHostBackend() = default;
  virtual void PrepareSpace(const SpaceId &space_id,
                            const ProfileKey &profile_key,
                            Callback callback) = 0;
  // Candidate-host preparation for a profile rebind. The old catalog binding
  // and host deliberately remain committed until every affected viewport has
  // a checked new presentation receipt, so production must not require the
  // candidate profile to be published yet.
  virtual void PrepareSpaceForRebind(const SpaceId &space_id,
                                     const ProfileKey &profile_key,
                                     Callback callback);
  // Re-creates every tab of `source_host` in the empty candidate
  // `target_host` (same TabIds, order and splits; navigation history only,
  // so cookies and logins stay with the old profile). Returns nullopt when
  // either host is unresolvable or the target is not empty. A receipt whose
  // orders disagree is a failed carry; retiring the candidate undoes it.
  virtual std::optional<RebindTabCarryReceipt>
  CarryTabsForRebind(HostHandle source_host, HostHandle target_host) = 0;
  // Chromium SessionRestore processed the profile's windows. Final: a read
  // error is logged, never replayed.
  virtual void OnProfileRestoreComplete(const ProfileKey &profile_key,
                                        bool success) = 0;
  // The restorer exited before processing any window. Waiting prepares fail
  // and the next prepare restores afresh.
  virtual void OnProfileRestoreAbandoned(const ProfileKey &profile_key) = 0;
  // Read-only browser-test receipt for the production restore gate. Fakes may
  // retain the default false result when they do not model profile restore.
  virtual bool
  IsProfileRestoreCompleteForTesting(const ProfileKey &profile_key) const;
  virtual void RetireHost(HostHandle host) = 0;
  // Activates `tab_id` in `host`'s model. Host activation is a Chromium
  // mechanism that FOLLOWS the focused viewport: the coordinator issues this
  // only for the focused viewport's displayed tab, so Chromium behaviors keyed
  // on the active tab track the window the user is in. Must be a no-op when the
  // tab is already active or cannot be resolved.
  virtual void ActivateTab(HostHandle host, const TabId &tab_id) = 0;
  // Activates `tab_id` in the FAVORITES host backing `viewport_id`'s committed
  // space's profile. The favorites host has no HostHandle — it is per-profile,
  // presenter-managed, never bound into WorkspaceState — so the backend
  // resolves it from the viewport's committed profile. The alignment is
  // activation-event-scoped and the active index remains a follower, never a
  // resolution input. Must be a no-op when the tab is already active or cannot
  // be resolved.
  virtual void ActivateFavorite(const ViewportId &viewport_id,
                                const TabId &tab_id) = 0;
};

// Narrow checked-effect seam for favorite membership transactions. The
// coordinator deliberately knows nothing about BookmarkModel, Browser,
// TabStripModel, or WebContents. Implementations resolve those authorities
// transiently for each call and retain no favorite facts here.
class FavoriteBackend {
public:
  virtual ~FavoriteBackend() = default;

  virtual FavoriteRowResolution ResolveRowAndLiveInstance(
      const SpaceId &space_id, const ProfileKey &profile_key,
      const std::string &saved_id, const TabId &tab_id) = 0;
  // Creates (when needed) and validates the destination host for a live
  // instance. `favorite` names the destination kind.
  virtual FavoriteTargetPreparation
  PrepareTargetHost(const SpaceId &space_id, const ProfileKey &profile_key,
                    bool favorite) = 0;

  // Transaction-internal projection barrier. While held, BookmarkModel
  // observer fan-out and hidden-host tab-strip reconciliation coalesce; it
  // is not an authority and stores no product state.
  virtual bool BeginProjectionSuppression(const ProfileKey &profile_key) = 0;
  virtual void EndProjectionSuppression(const ProfileKey &profile_key) = 0;

  // Checked live move returns the exact prior state needed for rollback.
  virtual std::optional<FavoriteLiveMoveReceipt> MoveLiveInstance(
      const SpaceId &space_id, const ProfileKey &profile_key,
      const TabId &tab_id, bool favorite, bool activate_target,
      std::optional<HostHandle> prepared_space_host = std::nullopt) = 0;
  virtual bool UndoLiveInstanceMove(const FavoriteLiveMoveReceipt &receipt) = 0;
  // If exact rollback cannot replay because a synchronous foreign observer
  // invalidated its receipt, converge live host kind to the still authoritative
  // BookmarkModel membership. This is explicit forward recovery, not an
  // inverse-command rollback.
  virtual bool RecoverLiveInstanceToDurableState(
      const SpaceId &space_id, const ProfileKey &profile_key,
      const TabId &tab_id, bool durable_favorite,
      std::optional<HostHandle> prepared_space_host = std::nullopt) = 0;

  // Durable BookmarkModel commit points.
  virtual bool MoveBookmarkRow(
      const SpaceId &space_id, const ProfileKey &profile_key,
      const std::string &saved_id, bool favorite,
      std::optional<SavedRowPlacement> placement = std::nullopt) = 0;
  virtual bool RemoveBookmarkRow(const SpaceId &space_id,
                                 const ProfileKey &profile_key,
                                 const std::string &saved_id) = 0;

  // External BookmarkModel space→space moves are serialized by the
  // coordinator. Defaults fail closed for fakes that do not model this path.
  virtual SavedSpaceLiveResolution ResolveSavedSpaceLiveInstance(
      const SpaceId &source_space_id, const SpaceId &target_space_id,
      const ProfileKey &profile_key, const TabId &tab_id);
  virtual std::optional<SavedSpaceLiveMoveReceipt>
  MoveSavedLiveInstanceBetweenSpaces(const SpaceId &source_space_id,
                                     const SpaceId &target_space_id,
                                     const ProfileKey &profile_key,
                                     const TabId &tab_id,
                                     std::optional<size_t> target_index);
  virtual ExtensionTabMoveResolution
  ResolveExtensionTabMove(const SpaceId &source_space_id,
                          const SpaceId &target_space_id,
                          const ProfileKey &profile_key, const TabId &tab_id);
  virtual std::optional<SavedRowSpaceMoveReceipt> MoveSavedRowBetweenSpaces(
      const SpaceId &source_space_id, const SpaceId &target_space_id,
      const ProfileKey &profile_key, const TabId &tab_id,
      const std::string &saved_id, std::optional<size_t> target_index);
  virtual std::optional<SelectionTabMoveResolution> ResolveSelectionTabMove(
      const SpaceId& source,
      const SpaceId& destination,
      const ProfileKey& profile,
      const SidebarTabTarget& row,
      const std::optional<std::string>& before);
  virtual std::optional<ProfileTabMoveReceipt> ReopenInProfile(
      const SpaceRecord& source, const SpaceRecord& destination,
      const SelectionTabMoveResolution& tab);
  virtual bool UndoSavedSpaceLiveMove(const SavedSpaceLiveMoveReceipt& receipt);
  virtual bool UndoSavedRowMove(const SavedRowSpaceMoveReceipt &receipt);
  // External BookmarkModel deletion has already removed the row, so this
  // identity-only lookup verifies the remaining live authority without
  // trying to resolve a now-absent durable row.
  virtual FavoriteLiveResolution
  ResolveFavoriteLiveInstance(const ProfileKey &profile_key,
                              const TabId &tab_id);

  // Failure-to-UI contract: force the authoritative saved-row projection so
  // an optimistic GPUI toggle snaps back.
  virtual void SyncSavedTabs(const ProfileKey &profile_key) = 0;
  // Space deletion owns the space's saved folder (docs/tab-model.md, invariant
  // 10). The preflight answers in the same task as the removal, so a successful
  // preflight makes the removal infallible: the bridge is Ready and the tagged
  // folder is absent or unique.
  virtual bool CanRemoveSpaceFolder(const SpaceId &space_id,
                                    const ProfileKey &profile_key) = 0;
  virtual std::string SpaceFolderUuid(const SpaceId &, const ProfileKey &);
  virtual bool RemoveSpaceFolder(const SpaceId &space_id,
                                 const ProfileKey &profile_key) = 0;
  // Profile rebind moves the space's saved folder. The preflight answers in
  // the same task as the copy. Saving it must verify the destination write
  // and that neither bridge changed in the meantime.
  virtual bool CanMoveSpaceFolder(const SpaceId &space_id,
                                  const ProfileKey &source_profile_key,
                                  const ProfileKey &target_profile_key) = 0;
  virtual std::optional<SpaceFolderCopyReceipt>
  CopySpaceFolderToProfile(const SpaceId &space_id,
                           const ProfileKey &source_profile_key,
                           const ProfileKey &target_profile_key) = 0;
  // With a missing source no new copy is made. Clear the bases of the old
  // target folder before this binding can expose it.
  virtual void SaveSpaceFolderCopy(
      const SpaceId& id,
      const std::optional<ProfileKey>& source,
      const ProfileKey& target,
      base::OnceCallback<void(bool, bool)> done) = 0;
  // Removes the copy from the target profile; the source is untouched.
  virtual bool UndoSpaceFolderCopy(const SpaceFolderCopyReceipt &receipt) = 0;
};

// Result of a presentation replace. `displayed_tab` reports the tab the
// backend actually attached (nullopt = Landing/empty island) — including
// WHICH host kind it resolved in (`is_favorite`) — so the coordinator can
// record it in the same commit. This seam — rather than
// HostPreparationResult — carries the resolution because refreshes and tab
// selections also need it, and only Replace observes the live models at
// attach time.
//
// When the resolved tab IsSplit in the committed space host, the backend
// attaches BOTH split tabs (host visual order) and reports `displayed_split`
// instead — `displayed_tab` stays unset then; the resolved tab becomes the
// split's active pane. Exactly one of the two fields is set for a non-Landing
// result. Splits are space-host-only: a tab resolved in the favorites host
// never reports a split.
struct PresentationReplaceResult {
  bool success = false;
  // Meaningful on failure: false means the native effect could not restore
  // the presentation it detached, so the coordinator must fail closed to
  // Landing instead of preserving divergent logical claims.
  bool previous_restored = true;
  std::optional<DisplayedTab> displayed_tab;
  std::optional<DisplayedSplit> displayed_split;
  // Tabs the effect itself opened in the host (a saved split's unloaded
  // rows, a link opened into a pane). The coordinator's undo of a refused
  // success closes exactly these; nothing else is inferred.
  std::vector<TabId> opened_tabs;
  // True when the effect formed a new host-model split rather than showing
  // one that already existed (a saved split whose rows were live but apart).
  bool formed_split = false;
  // The two original model indices, in pane order, and the pre-split
  // selection. Only populated by the explicit two-tab create effect.
  std::optional<std::array<int, 2>> split_original_indices;
  FavoriteHostSelectionReceipt split_original_selection;
  // Original position of a live tab inserted into an existing split.
  std::optional<int> inserted_from;
};

struct RebindViewportReceipt {
  ViewportId viewport_id;
  // True when the viewport ends on Landing: the carried host had no tab it
  // could take, or the rebind failed closed. `native_verified` separately
  // proves the native effect landed.
  bool landing_presented = false;
  bool native_verified = false;

  friend bool operator==(const RebindViewportReceipt &,
                         const RebindViewportReceipt &) = default;
};

enum class RebindOutcome {
  kNotCommitted,
  kCommitted,
  kCommittedWithDegradation,
};

struct RebindSpaceProfileResult {
  // `status` is kOk for both committed outcomes. Callers branch on `outcome`,
  // never reinterpret a committed degradation as retryable failure.
  Status status = Status::kInvalidArgument;
  RebindOutcome outcome = RebindOutcome::kNotCommitted;
  bool profile_binding_committed = false;
  std::vector<RebindViewportReceipt> affected_viewports;
};

// The native effect of moving a displayed tab between content engines
// (TangentContentEngine). The coordinator stays browser-free: it serializes the
// switch and commits the unchanged presentation only on kApplied.
enum class ContentEngineEffectResult {
  kApplied,
  // Nothing changed: the previous native presentation is intact.
  kRolledBack,
  // The pane could not be put back, so the viewport fails closed to Landing.
  kLost,
};
using ContentEngineEffect =
    base::OnceCallback<ContentEngineEffectResult()>;

// Which side of the anchor (the viewport's displayed single tab) a joining tab
// takes in a split it forms. Pane 0 is the left pane.
enum class SplitSide : uint8_t {
  kLeft,
  kRight,
};

// The host model's split layout. The coordinator never stores it: TabStripModel
// owns it and the backend reads it back as the receipt of a layout change.
enum class SplitLayout : uint8_t {
  kSideBySide,
  kStacked,
};

// A saved split to present. The rows are the BookmarkModel's facts, read by the
// caller from TangentSavedTabBridge in the same task; a pane whose `tab_id` is
// not live is materialized from `url`.
struct SavedSplitPresentation {
  struct Pane {
    TabId tab_id;
    std::string url;
  };
  bool IsValid() const;

  std::vector<Pane> panes;
  SplitLayout layout = SplitLayout::kSideBySide;
  double ratio = 0.5;
  int active_pane = 0;
};

class PresentationBackend {
public:
  virtual ~PresentationBackend() = default;

  // Checked detach of another viewport's current native presentation. Used
  // only by SelectTab claim transfer, before the winner's checked Replace.
  // Returns false without changing logical state when the viewport cannot be
  // resolved. Production resolves the loser's view/transplant fresh.
  virtual bool Detach(const ViewportId &viewport_id) = 0;

  // Success leaves a tab of `target_host`, a favorite instance of
  // `profile_key`'s favorites host, or Landing attached. Failure attempts to
  // restore the previous attachment and reports whether that best-effort
  // rollback succeeded in PresentationReplaceResult::previous_restored.
  //
  // Displayed-tab resolution (the backend resolves contents by TangentTabId
  // uuid; the coordinator stays browser-free). Tab-id lookup spans the
  // committed space host AND `profile_key`'s per-profile favorites host; a tab
  // resolved in the favorites host is reported with displayed_tab->is_favorite
  // = true. `excluded_tabs` is already scoped to `profile_key`; equal UUIDs
  // from other profiles never enter this bare-id adapter boundary.
  //   - `require_target` true: attach exactly `target_tab`; fail without
  //     side effects when it resolves in neither host or is listed in
  //     `excluded_tabs`.
  //   - `require_target` false: attach the first eligible of
  //       1. `target_tab` (the viewport's remembered/previous displayed
  //          tab — space-host or favorites-host instance),
  //       2. the space host's active tab,
  //       3. the nearest-by-index space-host tab to its active index,
  //     skipping tabs in `excluded_tabs` (displayed by other viewports) and
  //     ineligible contents; when none remains (empty host / all claimed),
  //     detach to Landing and succeed with displayed_tab = nullopt. The
  //     favorites host never participates in the 2./3. fallbacks — its active
  //     tab is a focus FOLLOWER, never a resolution input.
  virtual PresentationReplaceResult
  Replace(const ViewportId &viewport_id, std::optional<HostHandle> old_host,
          std::optional<HostHandle> target_host, const ProfileKey &profile_key,
          std::optional<TabId> target_tab, bool require_target,
          const std::vector<TabId> &excluded_tabs) = 0;
  // Exact host-model split transactions. Implementations validate both ids in
  // `host`, attach and verify the requested native presentation first, then
  // commit AddToNewSplit/RemoveSplit and report the exact result.
  //
  // `other_side`, when set, is the side of `displayed_tab` that `other_tab`
  // takes: the backend moves `other_tab` next to the anchor on that side
  // before the model commit, and attaches the panes in that order first.
  // Unset keeps tab order (the tab higher in the list is pane 0).
  virtual PresentationReplaceResult
  CreateSplit(const ViewportId &viewport_id, HostHandle host,
              const ProfileKey &profile_key, const TabId &displayed_tab,
              const TabId &other_tab, std::optional<SplitSide> other_side,
              const std::vector<TabId> &excluded_tabs) = 0;
  // Same as CreateSplit, but places the formed split at `other_tab`'s position
  // in the strip instead of pulling `other_tab` to `displayed_tab`'s old slot
  // (used when dragging a tab onto another tab in the sidebar).
  virtual PresentationReplaceResult CreateSplitAtTarget(
      const ViewportId& viewport_id,
      HostHandle host,
      const ProfileKey& profile_key,
      const TabId& displayed_tab,
      const TabId& other_tab,
      std::optional<SplitSide> other_side,
      const std::vector<TabId>& excluded_tabs);
  virtual PresentationReplaceResult CreateSplitWithTabs(
      const ViewportId& viewport_id,
      HostHandle host,
      const ProfileKey& profile_key,
      const TabId& anchor,
      const TabId& other,
      std::optional<SplitSide> side,
      const std::vector<TabId>& excluded);
  // Same as CreateSplit, with `other_tab`'s pane active: a pop-up takes the
  // focus beside the page that opened it.
  virtual PresentationReplaceResult CreateSplitActivatingTarget(
      const ViewportId& viewport_id,
      HostHandle host,
      const ProfileKey& profile_key,
      const TabId& displayed_tab,
      const TabId& other_tab,
      std::optional<SplitSide> other_side,
      const std::vector<TabId>& excluded_tabs);
  // Whether the viewport's page area can hold one more pane beside `shown` at
  // the least size a pane may have. A read of the window, never an effect.
  virtual bool HasRoomForAnotherPane(const ViewportId& viewport_id,
                                     HostHandle host,
                                     const ProfileKey& profile_key,
                                     const DisplayedPresentation& shown);
  // Whether the tab is still in one of `profile_key`'s hosts.
  virtual bool IsTabLive(const ProfileKey& profile_key, const TabId& tab_id);
  // Replays the split pair's pre-effect model order and selection.
  virtual bool UndoCreatedSplit(HostHandle host,
                                const ProfileKey& profile_key,
                                const PresentationReplaceResult& result);
  virtual PresentationReplaceResult
  CloseSplit(const ViewportId &viewport_id, HostHandle host,
             const ProfileKey &profile_key,
             const DisplayedSplit &displayed_split,
             const std::vector<TabId> &excluded_tabs) = 0;
  // The displayed split's ratio (pane 0's share). Validates that
  // `displayed_split` is exactly the host split the viewport shows, adopts
  // the ratio in the native presenter (no re-attach), commits
  // UpdateSplitRatio and reads the model ratio back. False leaves the old
  // ratio standing in both the presenter and the model.
  virtual bool SetSplitRatio(const ViewportId &viewport_id, HostHandle host,
                             const ProfileKey &profile_key,
                             const DisplayedSplit &displayed_split,
                             double ratio) = 0;
  // Exchanges the panes of the displayed split. Sizes follow the tabs: the
  // ratio becomes 1 - ratio. The presenter re-attaches in the new order
  // first (checked), then the model commits ReverseTabsInSplit and
  // UpdateSplitRatio and its order and ratio read back. Success reports the
  // swapped DisplayedSplit (same split id, the same tab still active).
  virtual PresentationReplaceResult
  SwapSplit(const ViewportId &viewport_id, HostHandle host,
            const ProfileKey &profile_key,
            const DisplayedSplit &displayed_split,
            const std::vector<TabId> &excluded_tabs) = 0;
  // Opens `url` (already resolved from typed text; a valid spec) in a new tab
  // of `host` next to `anchor_tab` on `side`, and forms a split of the two
  // with the new tab's pane active, or the anchor's when `opened_active` is
  // false. On any failure the new tab is closed and
  // the single presentation of `anchor_tab` stands (read back).
  virtual PresentationReplaceResult
  OpenUrlInSplit(const ViewportId &viewport_id, HostHandle host,
                 const ProfileKey &profile_key, const TabId &anchor_tab,
                 const std::string &url, SplitSide side, bool opened_active,
                 const std::vector<TabId> &excluded_tabs) = 0;
  // The receipt-driven undo of a successful OpenUrlInSplit whose result the
  // authority refused: dissolves `created` back to the single `anchor_tab`
  // and closes the tab it opened. True only when the single presentation of
  // `anchor_tab` reads back and the opened tab is gone.
  virtual bool UndoOpenUrlInSplit(const ViewportId &viewport_id,
                                  HostHandle host,
                                  const ProfileKey &profile_key,
                                  const DisplayedSplit &created,
                                  const TabId &anchor_tab,
                                  const std::vector<TabId> &excluded_tabs) = 0;
  // Split View.
  //
  // The displayed split's layout. Validates `displayed_split` exactly as
  // SetSplitRatio does, commits UpdateSplitLayout and reads the model layout
  // back; the presenter re-lays its panes from the re-pushed facts. False
  // leaves the old layout standing.
  virtual bool SetSplitLayout(const ViewportId &viewport_id, HostHandle host,
                              const ProfileKey &profile_key,
                              const DisplayedSplit &displayed_split,
                              SplitLayout layout) = 0;
  // Edge drops extend the named host split. The undo consumes the exact
  // original presentation and the incoming tab's original strip position.
  virtual PresentationReplaceResult InsertSplitPane(
      const ViewportId&, HostHandle, const ProfileKey&, const DisplayedSplit&,
      int, const TabId&, const std::vector<TabId>&);
  virtual bool UndoInsertSplitPane(
      const ViewportId&, HostHandle, const ProfileKey&, const DisplayedSplit&,
      const PresentationReplaceResult&);

  // Puts `replacement` in place of pane `pane` of the displayed split. The
  // replaced tab stays open in the host (UpdateTabInSplit kSwap: it takes
  // the replacement's old index). Specify the exact desired focus so an
  // inverse swap can return to any original pane, including a third or fourth.
  // The presenter verifies attachment before committing to the model.
  virtual PresentationReplaceResult
  ReplaceSplitPane(const ViewportId &viewport_id, HostHandle host,
                   const ProfileKey &profile_key,
                   const DisplayedSplit &displayed_split, int pane,
                   const TabId &replacement, int active_pane,
                   const std::vector<TabId> &excluded_tabs) = 0;
  // Opens `url` in a new background tab of `host` and puts it in place of
  // pane `pane` as ReplaceSplitPane does, the other pane staying active.
  // The new tab is reported in `opened_tabs`; on failure it is closed and
  // the old pair stands (read back).
  virtual PresentationReplaceResult
  OpenUrlReplacingPane(const ViewportId &viewport_id, HostHandle host,
                       const ProfileKey &profile_key,
                       const DisplayedSplit &displayed_split, int pane,
                       const std::string &url,
                       const std::vector<TabId> &excluded_tabs) = 0;
  // Presents a saved split: materializes each pane whose tab is not live
  // (restored with its saved TangentTabId), forms the host split with the
  // saved layout and ratio unless all tabs already form one, and
  // attaches it. Reports the tabs it opened and whether it formed the
  // split. On failure every tab it opened is closed, any split it formed is
  // gone, and the previous presentation is restored (read back).
  virtual PresentationReplaceResult
  PresentSavedSplit(const ViewportId &viewport_id, HostHandle host,
                    const ProfileKey &profile_key,
                    const SavedSplitPresentation &saved,
                    const std::vector<TabId> &excluded_tabs) = 0;
  // Receipt-driven cleanup of an effect the authority refused, run after
  // the previous presentation was replayed: removes the split it formed
  // (when `formed_split`) and closes `opened_tabs`. True only when every
  // opened tab is gone and no formed split remains.
  virtual bool UnwindSplitEffect(HostHandle host, const ProfileKey &profile_key,
                                 const DisplayedSplit &split,
                                 const std::vector<TabId> &opened_tabs,
                                 bool formed_split) = 0;
  // Suppresses Tangent's derived extension projection while the exact split
  // native effect and model commit complete.
  virtual void BeginModelMutationSuppression();
  virtual void EndModelMutationSuppression();
  // Production-boundary failure injection: split creation needs to fail the
  // checked Replace after its host-model effect without arming an unrelated
  // Detach failure for the next transaction.
  virtual void FailNextReplaceForTesting();
  virtual void FailNextReplaceAndDetachForTesting();
  virtual void Focus(const ViewportId &viewport_id) = 0;
};

struct PeekOpenIntent {
  ViewportId source_viewport_id;
  ProfileKey profile_key;
  SavedId anchor_saved_id;
  TabId anchor_tab_id;
  PeekTriggerEvidence trigger;
  // Where the click that opened this Peek landed, in SCREEN coordinates: the
  // clicked link element's rect when known, else the click point as a zero-size
  // rect. Screen space is the only frame the input event and every viewport
  // agree on; the presenting view converts to its own window coordinates when
  // it projects. Empty when no click was recorded, in which case GPUI grows the
  // Peek from its own settled rect. An effect input for PeekBackend::Create,
  // which keeps it on the Peek's own contents; it never enters WorkspaceState.
  std::optional<gfx::Rect> origin_in_screen;
};

struct PeekCommandTarget {
  ViewportId source_viewport_id;
  ProfileKey profile_key;
  TabId anchor_tab_id;
  uint64_t generation = 0;
  TabId peek_tab_id;

  PeekTarget resource_target() const {
    return PeekTarget{profile_key, anchor_tab_id, generation, peek_tab_id};
  }
};

struct PeekNavigationRequest {
  PeekCommandTarget target;
  GURL destination;
  bool route_to_committed_space = false;
  SpaceId destination_space_id;
  std::optional<HostHandle> destination_host;
  bool foreground = true;
};

struct PeekCreationReceipt {
  ProfileScopedAnchor anchor;
  uint64_t generation = 0;
  SavedId anchor_saved_id;
  TabId peek_tab_id;
  PeekHostHandle host;

  PeekTarget target() const {
    return PeekTarget{anchor.profile_key, anchor.anchor_tab_id, generation,
                      peek_tab_id};
  }
};

struct PeekPlacementEffect {
  PeekTarget target;
  std::optional<PeekPlacement> old_placement;
  std::optional<PeekPlacement> new_placement;
};

struct PeekPlacementEffectReceipt {
  PeekPlacementEffect effect;
  // Exact presenter geometry captured before either side of the transaction
  // moves. Rollback replays these facts; it never asks the current GPUI
  // projection to reconstruct a rectangle from a state being rolled back.
  std::optional<gfx::Rect> old_bounds;
  int old_corner_radius = 0;
  bool old_verified = false;
  bool new_verified = false;
};

struct PeekPromotionRequest {
  PeekCommandTarget target;
  SpaceId destination_space_id;
  HostHandle destination_host;
  bool destination_host_was_prepared = false;
  std::optional<DisplayedPresentation> prior_presentation;
};

struct PeekPromotionReceipt {
  PeekTarget target;
  ViewportId source_viewport_id;
  SpaceId destination_space_id;
  ProfileKey profile_key;
  PeekHostHandle source_host;
  HostHandle destination_host;
  bool destination_host_was_prepared = false;
  std::optional<HostTabMoveReceipt> host_move;
  std::optional<DisplayedPresentation> prior_presentation;
  std::vector<PeekPlacementEffectReceipt> parked_overlays;
  bool overlays_parked_verified = false;
  bool movement_verified = false;
  bool native_verified = false;
};

enum class PeekPromotionRecovery {
  kPeekParked,
  kPromoted,
  kCleared,
  kFailed,
};

// The promotion inverse is a dependency chain, not a bag of cleanup callbacks.
// Keeping the sequencing primitive shared by production and tests makes it
// impossible to report success after a later prerequisite failed.
bool RunPeekPromotionRollbackStages(
    base::OnceCallback<bool()> restore_ordinary,
    base::OnceCallback<bool()> restore_movement_and_selections,
    base::OnceCallback<bool()> restore_overlays);

// Browser-free checked-effect seam. Implementations resolve only the exact
// handles/ids supplied here and retain no logical Peek state.
class PeekBackend {
public:
  virtual ~PeekBackend() = default;

  virtual bool ValidateAnchor(const PeekOpenIntent &intent);
  virtual std::optional<PeekCreationReceipt>
  Create(const PeekOpenIntent &intent, uint64_t generation);
  virtual bool BeginNavigation(const PeekCreationReceipt &receipt,
                               const GURL &destination);
  virtual bool ValidateOpening(const PeekRecord &record);
  virtual void Retire(const PeekCreationReceipt &receipt);
  virtual bool Retire(const PeekRecord &record);
  virtual bool Navigate(const PeekNavigationRequest &request);
  // Opens `destination` as a real tab in the identified space host. Shared by
  // in-Peek routed navigation and the favourites-host fallthrough (a
  // non-trigger new-window navigation must land somewhere visible, never in
  // the headless favourites host).
  virtual std::optional<TabId> OpenTabInSpaceHost(const HostHandle &host,
                                  const ProfileKey &profile_key,
                                  const GURL &destination, bool foreground);
  // The URL a failed Opening/Live Peek was carrying, for rerouting the
  // consumed original navigation instead of discarding the user's click.
  virtual GURL PeekRecoveryURL(const PeekRecord &record);

  // Applies all placement differences as one checked native transaction.
  // Failure must leave/replay the complete old placement before returning.
  virtual std::optional<std::vector<PeekPlacementEffectReceipt>>
  ApplyPlacements(const std::vector<PeekPlacementEffect> &effects);
  virtual bool
  RestorePlacements(const std::vector<PeekPlacementEffectReceipt> &receipts);

  // Moves the exact tab and performs the composite ordinary+overlay native
  // effect. Failure returns nullopt only after exact internal rollback.
  virtual std::optional<PeekPromotionReceipt>
  Promote(const PeekPromotionRequest &request, const PeekRecord &record);
  virtual bool UndoPromotion(const PeekPromotionReceipt &receipt);
  virtual PeekPromotionRecovery
  RecoverPromotion(const PeekPromotionReceipt &receipt);
  virtual void RetirePromotedHost(const PeekPromotionReceipt &receipt);
};

// Why a catalog write did not commit. A plain bool collapsed two failures
// that need different words in front of a user: the disk genuinely refused
// the bytes, versus we could not establish what the catalog already said and
// declined to overwrite it. The second is what happens after a durable schema
// change, and reporting it as a disk problem sends people to the wrong
// diagnosis -- it cost me a wrong first guess on a real alpha report.
enum class CatalogOrigin {
  kLoaded,
  kMinted,
};

enum class CatalogPersistOutcome {
  kCommitted,
  // The write itself failed: no storage path, IO error, verification
  // mismatch. Retrying or freeing disk space is the right advice.
  kWriteFailed,
  // Startup could not parse the existing catalog, so every replacement is
  // blocked to keep a bad read from destroying real spaces. Nothing the user
  // does to the disk helps; this is a bug report.
  kAuthorityUnestablished,
};

class WorkspaceProjectionSink {
public:
  virtual ~WorkspaceProjectionSink() = default;
  // Checked durable gateway for catalog-changing transactions. Production
  // persists the candidate snapshot before the coordinator acknowledges or
  // publishes it; tests may reject the receipt to exercise exact rollback.
  virtual CatalogPersistOutcome PersistCatalogMutation(
      const WorkspaceSnapshot& snapshot,
      const CatalogEdit& edit);
  virtual void Publish(const WorkspaceSnapshot &snapshot) = 0;
};

enum class SelectionOutcome {
  kCommitted,
  kSuperseded,
  kInvalidRequest,
  kProfileLoadFailed,
  kHostPreparationFailed,
  kHostIdentityMismatch,
  kPresentationFailed,
};

enum class CreateSpaceOutcome {
  kCommitted,
  kInvalidRequest,
  kProfileLoadFailed,
  kPresentationFailed,
  kPersistenceFailed,
  // Distinct from kPersistenceFailed: the catalog on disk could not be parsed
  // at startup, so writes are refused to protect it. A user cannot fix this,
  // and the UI must say so rather than blaming the disk.
  kCatalogUnreadable,
  kCancelled,
};

enum class TabSelectionOutcome {
  kSelected,
  kInvalidRequest,
  kClaimedByOtherViewport,
  kPresentationFailed,
};

enum class PeekOpenOutcome {
  kOpened,
  kPreservedNormalNavigation,
  kInvalidRequest,
  kCreationFailed,
  kNavigationFailed,
};

enum class PeekCommandOutcome {
  kCommitted,
  kInvalidRequest,
  kNativeEffectFailed,
  kPromotionFailed,
  // PromotePeekToSplit: the Peek became a tab, but the split could not form.
  kPromotedWithoutSplit,
};

enum class RefreshOutcome {
  kRefreshed,
  // A selection is in flight for this viewport; its commit will attach the
  // correct contents, so the refresh is intentionally dropped.
  kSkippedPendingSelection,
  // There is neither a committed presentation to reassert nor an unverified
  // removed-space detach receipt to recover.
  kNoCommittedSpace,
  kInvalidRequest,
  kPresentationFailed,
};

enum class FavoriteMutationOutcome {
  kCommitted,
  kInvalidRequest,
  kTargetPreparationFailed,
  kProjectionSuppressionFailed,
  kLiveMoveFailed,
  kDurableMutationFailed,
  kRollbackFailed,
};

// An outside writer (sync, an extension, the bookmark manager) already changed
// a favorite row in the BookmarkModel. The BookmarkModel is the authority, so
// that write is never undone; live state follows it.
struct OutsideFavoriteWrite {
  TabId tab_id;
  // The row's membership after the write. A removed row is not a favorite.
  bool favorite = false;
  // The row's space when it left the favorites, if it landed in one.
  std::optional<SpaceId> space_id;
};

enum class OutsideFavoriteWriteOutcome {
  // Every live instance followed its row through the checked transaction.
  kFollowed,
  // At least one instance could not follow. It was recovered forward to its
  // row (moved, or unloaded when no host can take it), and any viewport
  // showing it fell to Landing.
  kRecoveredForward,
};

enum class ExternalSavedRowMoveOutcome {
  kCommitted,
  kInvalidRequest,
  kClaimedByViewport,
  kProjectionSuppressionFailed,
  kLiveMoveFailed,
  kDurableMutationFailed,
  kRollbackFailed,
};

// Serialized orchestration shell around WorkspaceState. Backend completions,
// projection callbacks, and result callbacks may synchronously re-enter; all
// such work joins `queue_` and runs only after the current transition reaches a
// complete commit/failure boundary.
class WorkspaceCoordinator {
public:
  using StatusCallback = base::OnceCallback<void(Status)>;
  using SelectionCallback = base::OnceCallback<void(SelectionOutcome)>;
  using CreateSpaceCallback = base::OnceCallback<void(CreateSpaceOutcome)>;
  using TabSelectionCallback = base::OnceCallback<void(TabSelectionOutcome)>;
  using EnsureSpaceHostCallback = base::OnceCallback<void(Status)>;
  using RefreshCallback = base::OnceCallback<void(RefreshOutcome)>;
  using FavoriteMutationCallback =
      base::OnceCallback<void(FavoriteMutationOutcome)>;
  using ExternalSavedRowMoveCallback =
      base::OnceCallback<void(ExternalSavedRowMoveOutcome)>;
  using OutsideFavoriteWriteCallback =
      base::OnceCallback<void(OutsideFavoriteWriteOutcome)>;
  using RebindCallback = base::OnceCallback<void(RebindSpaceProfileResult)>;
  using PeekOpenCallback = base::OnceCallback<void(PeekOpenOutcome)>;
  using PeekCommandCallback = base::OnceCallback<void(PeekCommandOutcome)>;

  WorkspaceCoordinator(ProfileLoader &profile_loader,
                       SpaceHostBackend &host_backend,
                       FavoriteBackend &favorite_backend,
                       PresentationBackend &presentation_backend,
                       PeekBackend &peek_backend,
                       WorkspaceProjectionSink &projection_sink);
  ~WorkspaceCoordinator();

  WorkspaceCoordinator(const WorkspaceCoordinator &) = delete;
  WorkspaceCoordinator &operator=(const WorkspaceCoordinator &) = delete;

  // One-shot catalog bootstrap. All rows install in one reducer transition
  // and therefore produce one publication, never partial startup catalogs.
  // A kMinted catalog (first run: nothing on disk) exists nowhere else, so it
  // is durably written before it commits; a failed write commits nothing and
  // answers kPersistenceFailed. A kLoaded catalog came from disk.
  void InitializeCatalog(std::vector<SpaceSeed> seeds, CatalogOrigin origin,
                         StatusCallback callback = {});
  // Test fixtures only: production creates spaces through InitializeCatalog
  // (startup) and CreateSpaceForViewport. The fixtures that still call this add
  // spaces after startup and bind hosts by hand; moving them to
  // CreateSpaceForViewport deletes this path.
  void AddSpaceForTesting(SpaceSeed seed, StatusCallback callback = {});
  void AddSpaceForTesting(SpaceId space_id, ProfileKey profile_key,
                StatusCallback callback = {});
  // A space no viewport selects, persisted like any catalog edit: an agent
  // client's space. Its host binds on first use.
  void CreateDetachedSpace(SpaceSeed seed, StatusCallback callback = {});
  // Atomic create+select: validate/load profile, prepare Landing, then commit
  // catalog row and viewport in one WorkspaceState revision.
  void CreateSpaceForViewport(ViewportId viewport_id,
                              uint64_t client_generation, SpaceSeed seed,
                              CreateSpaceCallback callback = {});
  void CancelCreateSpaceForViewport(ViewportId viewport_id,
                                    uint64_t client_generation);
  // Removal commits the catalog transition once with each affected
  // viewport's checked native receipt. Any unverified detach leaves explicit
  // fail-closed state and quarantines the host until checked recovery.
  void RemoveSpace(SpaceId space_id,
                   StatusCallback callback = {},
                   uint64_t request = 0);
  void InstallSpace(SpaceSeed seed,
                    std::optional<SpaceId> before,
                    uint64_t request,
                    StatusCallback callback);
  // Rebinding moves the space: its tabs are re-created in the new profile's
  // host and its saved folder is copied there before the one catalog commit,
  // which then removes the old folder and retires the old host. Any failure
  // before the commit leaves the space on the old profile intact. Rebinding
  // represents every affected viewport and commits the new binding
  // once. A native detach that cannot be verified produces
  // kCommittedWithDegradation and quarantines the old host; it never invites
  // the caller to create another profile and retry.
  void RebindSpaceProfile(SpaceId space_id,
                          ProfileKey profile_key,
                          RebindCallback callback = {},
                          uint64_t request = 0);
  void RenameSpace(SpaceId space_id, std::string name,
                   StatusCallback callback = {});
  void SetSpaceIcon(SpaceId space_id, std::string icon,
                    StatusCallback callback = {});
  void SetSpaceTheme(SpaceId space_id, std::vector<std::string> colors,
                     double grain, int appearance, double translucency,
                     StatusCallback callback = {});
  void ReorderSpace(SpaceId space_id, size_t to_index,
                    StatusCallback callback = {});
  void ReorderSpaceBefore(SpaceId space_id, std::optional<SpaceId> before,
                          StatusCallback callback = {});
  // Physical host lifecycle notifications enter through the same serialized
  // reducer queue as selection. Bind is used after checked creation/restore;
  // unbind is incarnation-safe via `expected_host`.
  void BindHost(SpaceId space_id, ProfileKey profile_key, HostHandle host,
                StatusCallback callback = {});
  void UnbindHost(SpaceId space_id, HostHandle expected_host,
                  StatusCallback callback = {});
  // Materializes and binds a host without changing any viewport commitment.
  // Concurrent requests for one host coalesce behind one profile/restore
  // transaction; extensions use this for the first tab in a hostless space.
  void EnsureSpaceHost(SpaceId space_id, EnsureSpaceHostCallback callback);
  void RegisterViewport(ViewportId viewport_id, StatusCallback callback = {},
                        bool sealed_ephemeral = false);
  // Sealed OTR creation gateway. The caller has registered the visible
  // Browser as a physical host; this operation validates the one-space
  // lifetime, performs and verifies the native attach, then commits one
  // runtime-only revision. It never calls PersistCatalogMutation.
  void OpenEphemeralViewport(ViewportId viewport_id, SpaceId space_id,
                             ProfileKey profile_key, HostHandle host,
                             std::optional<TabId> target_tab,
                             StatusCallback callback = {});
  void UnregisterViewport(ViewportId viewport_id, StatusCallback callback = {});
  void SetFocusedViewport(ViewportId viewport_id, StatusCallback callback = {});
  void ClearFocusedViewport(ViewportId expected_viewport_id,
                            StatusCallback callback = {});
  void SelectSpace(ViewportId viewport_id, SpaceId target_space_id,
                   SelectionCallback callback = {});
  // Startup-default variant: fills an UNTOUCHED viewport only. Yields with
  // kSuperseded (no state change) when the viewport already committed a space
  // or has a selection in flight — a persisted default must never stomp a real
  // selection (the deferred startup init can land after an explicit selection).
  void SelectStartupSpace(ViewportId viewport_id, SpaceId target_space_id,
                          SelectionCallback callback = {});
  // Per-viewport tab selection: attaches `tab_id` to the viewport's island
  // (checked native effect) and records it as the viewport's displayed tab. The
  // backend resolves the tab in the committed space host OR the profile's
  // favorites host. When another viewport displays it, selection transfers that
  // claim. When the selecting viewport is focused, the resolved tab
  // additionally activates in its OWNING host — the space host for a space-host
  // tab, the profile's favorites host for a favorite. A tab claimed by another
  // viewport transfers atomically: loser detach, checked winner attach, then
  // one state commit setting winner Single/Split and loser Landing (its overlay
  // is derived). A favorite display NEVER mutates any SPACE host's active tab.
  // Fails closed: on any failure the previous logical and native presentation
  // is restored and logical state is unchanged.
  void SelectTab(ViewportId viewport_id, TabTarget target,
                 TabSelectionCallback callback = {});
  // Synchronous facade for APIs whose response is the transaction receipt.
  // Returns nullopt without enqueueing when another reducer/rebind owns the
  // viewport; callers must fail closed rather than acknowledge deferred work.
  std::optional<TabSelectionOutcome>
  TrySelectTabSynchronously(ViewportId viewport_id, TabTarget target);
  // `side`, when set, is the side of the displayed tab that `target` takes.
  void CreateSplit(ViewportId viewport_id, TabTarget target,
                   TabSelectionCallback callback = {},
                   std::optional<SplitSide> side = std::nullopt,
                   bool place_at_target = false);
  void CreateSplitWithTabs(ViewportId viewport_id,
                           TabTarget first,
                           TabTarget second);
  // Shows `popup`, a pop-up window `opener`'s page made, which its creator put
  // into the opener's space in the background. While `viewport_id` shows the
  // opener, the pop-up becomes the active pane to its right, or the shown tab
  // where no pane may join (`may_split` false, a favorite, four panes, too
  // little room). When it doesn't show the opener, nothing is presented:
  // kInvalidRequest, and the pop-up stays a background tab. Every pop-up is
  // remembered with its opener, which takes the viewport back when the shown
  // pop-up closes.
  void PresentPagePopup(ViewportId viewport_id, TabTarget opener, TabId popup,
                        bool may_split, TabSelectionCallback callback = {});
  // Why CreateSplit would refuse this right now; nullopt when it would run.
  // The reducer and the "Open in Split View" menu item share this one rule.
  std::optional<TabSelectionOutcome> CreateSplitRefusal(
      const ViewportId& viewport_id,
      const TabTarget& target,
      const TabTarget* explicit_anchor = nullptr) const;
  void CloseSplit(ViewportId viewport_id, TabTarget target,
                  TabSelectionCallback callback = {});
  // Split View transactions. Each is serialized on the coordinator queue and
  // refused unless `viewport_id` settled on a Split that has `target` as a pane
  // (OpenUrlInSplit: on a Single of `anchor`), with both panes claimable by it.
  //
  // Set ratio: the presentation identity is unchanged, so nothing commits to
  // WorkspaceState; the backend's read-back is the receipt.
  void SetSplitRatio(ViewportId viewport_id, TabTarget target, double ratio,
                     TabSelectionCallback callback = {});
  // Swap sides: the panes exchange and the ratio becomes 1 - ratio.
  void SwapSplit(ViewportId viewport_id, TabTarget target,
                 TabSelectionCallback callback = {});
  // Opens `url` in a new tab as the `side` pane of a split with `anchor`.
  void OpenUrlInSplit(ViewportId viewport_id, TabTarget anchor,
                      std::string url, SplitSide side,
                      TabSelectionCallback callback = {});
  // Split View transactions, with the same refusal rules as the ones above.
  //
  // Set layout: like the ratio, a host-model fact with nothing to stage.
  void SetSplitLayout(ViewportId viewport_id, TabTarget target,
                      SplitLayout layout, TabSelectionCallback callback = {});
  // Replace pane: `target` names the pane being replaced; `replacement` is a
  // tab of the same host that no viewport shows. The replaced tab stays open.
  void ReplaceSplitPane(ViewportId viewport_id, TabTarget target,
                        TabTarget replacement, bool replacement_active,
                        TabSelectionCallback callback = {},
                        std::optional<SplitSide> insert_side = std::nullopt);
  // Link to split: `source` is a displayed pane, and `url` opens in a new tab
  // that replaces the OTHER pane; `source` stays active.
  void OpenUrlReplacingOtherPane(ViewportId viewport_id, TabTarget source,
                                 std::string url,
                                 TabSelectionCallback callback = {});
  // Saved split activation: one transaction loads all rows, forms the split
  // with the saved shape and shows it. Refused while another viewport shows any
  // pane.
  void PresentSavedSplit(ViewportId viewport_id, ProfileKey profile_key,
                         SavedSplitPresentation saved,
                         TabSelectionCallback callback = {});
  // Re-performs the committed presentation effect for `viewport_id` without
  // changing its space/tab commitment — used when the committed host's
  // derived presentation (e.g. its active contents) changed underneath the
  // viewport. A no-space viewport with an unverified removal receipt instead
  // retries the retained full detach and marks that receipt verified on
  // success. Serialized with selections on the same queue, so a refresh can
  // never interleave with an in-flight transition; it never focuses.
  void RefreshPresentation(ViewportId viewport_id,
                           RefreshCallback callback = {});
  // The one gateway that moves a tab between content engines. Serialized with
  // selections on the same queue. Refused unless `viewport_id` has settled
  // on a presentation containing `tab_id` with no Peek placed over it. The
  // presentation's identity does not change: the same tab stays displayed.
  void SwitchContentEngine(ViewportId viewport_id, TabId tab_id,
                           ContentEngineEffect effect,
                           RefreshCallback callback = {});
  // Serialized favorite membership transaction: resolve -> prepare target ->
  // suppress projections -> checked live move -> durable row move ->
  // displayed-host-kind re-record -> one final publish. Failure leaves both
  // authorities unchanged and re-syncs the saved-row projection.
  void SetFavorite(SavedTarget target, TabId tab_id, bool favorite,
                   FavoriteMutationCallback callback = {},
                   std::optional<SavedId> before = std::nullopt);
  // Favorite → saved folder is one serialized intent. It shares SetFavorite's
  // live-host receipt but commits the durable row directly at the requested
  // placement rather than emitting a second command.
  void MoveFavoriteToFolder(SavedTarget target, TabId tab_id,
                            SavedRowPlacement placement,
                            FavoriteMutationCallback callback = {});
  // Saved-row deletion uses the same discipline. A favorite live instance is
  // demoted to `space_id` first, then the row is removed.
  void RemoveSavedRow(SavedTarget target, TabId tab_id,
                      FavoriteMutationCallback callback = {});
  // Reconciles a BookmarkModel writer that already moved a saved row between
  // two space folders. Unclaimed live state follows through one checked move;
  // failure tells the bridge to replay the durable parent/index receipt.
  void
  ReconcileExternalSavedRowMove(SpaceId source_space_id,
                                SpaceId target_space_id, TabId tab_id,
                                ExternalSavedRowMoveCallback callback = {});
  // An overview drop can originate in a background space and names its
  // destination profile explicitly. Sidebar selections stay in one profile.
  void MoveTabSelection(ViewportId viewport_id,
                        SpaceId source,
                        SpaceId destination,
                        std::vector<SidebarTabTarget> rows,
                        std::optional<workspace::OverviewPlacement> overview);
  // Tangent-authored extension intent: move any bound BookmarkModel row first,
  // then the unclaimed live instance under one projection barrier. This is
  // deliberately separate from reconciliation, whose durable writer already
  // ran before the coordinator was called.
  std::optional<ExternalSavedRowMoveOutcome>
  TryMoveTabBetweenSpacesSynchronously(SpaceId source_space_id,
                                       SpaceId target_space_id, TabId tab_id,
                                       std::optional<size_t> target_index);
  // DEMOTION: a live favorite instance leaves the profile's favorites host and
  // becomes an ordinary tab in a same-profile space, keeping its WebContents,
  // history, scroll and form state. The durable row stays exactly where it is
  // and keeps its place in the favorites grid; what changes is its BINDING --
  // the bridge mints a fresh `tangent.tab_uuid` on the row, so the tile is no
  // longer bound to the tab that just left and clicking it opens a fresh
  // instance.
  //
  // The deliberate gesture (cmd-click a favorite tile, or a Peek's
  // open-in-split demoting its anchor). Tangent wrote the row's new binding,
  // so a rejection asks the bridge to undo that write. An outside writer's
  // change goes through FollowOutsideFavoriteWrites instead.
  void DemoteFavoriteInstance(ProfileKey profile_key, TabId tab_id,
                              FavoriteMutationCallback callback = {});
  // One transaction for many instances: all demote, or every checked move
  // replays its exact receipt before the callback rejects the durable write.
  void
  DemoteFavoriteInstances(ProfileKey profile_key,
                                    std::vector<TabId> tab_ids,
                                    FavoriteMutationCallback callback = {});
  // The one gateway for an outside writer's favorite change: removal, a move
  // into or out of the favorites, or a rewritten tab binding. Each live
  // instance follows its row in one checked transaction. Nothing here asks the
  // bridge to roll the bookmark back: an instance that cannot follow is
  // recovered forward to the row instead.
  void FollowOutsideFavoriteWrites(ProfileKey profile_key,
                                   std::vector<OutsideFavoriteWrite> writes,
                                   OutsideFavoriteWriteCallback callback = {});

  void OpenPeek(PeekOpenIntent intent, PeekOpenCallback callback = {});
  // Renderer navigation gateways must decide synchronously whether Chromium's
  // original navigation proceeds. Refuses (without enqueueing) while another
  // reducer/barrier owns the FIFO; otherwise enters the same OpenPeek reducer.
  bool TryOpenPeekNow(PeekOpenIntent intent);
  // A navigation out of a live Peek. The gateway has already consumed
  // Chromium's navigation (the Peek host may hold no second tab), so this needs
  // no synchronous answer: it is enqueued, scoped to the source viewport, and
  // never refused for a busy FIFO. The reducer lands the URL in the Peek, as a
  // tab in the committed space, or, when the Peek is gone or refuses the load,
  // as a fallthrough tab in the viewport's committed space.
  void NavigatePeek(PeekNavigationRequest request);
  // A non-trigger new-window navigation out of the favourites host: route it
  // into the viewport's committed space as a real tab. Enqueued, never
  // dropped — the original navigation was already consumed by the gateway,
  // so a busy coordinator must not lose the click.
  // Where a consumed Peek link opens when the Peek cannot take it.
  std::optional<ViewportId>
  PeekLinkLandingViewport(const PeekCommandTarget &target) const;
  void OpenFavoriteFallthroughTab(ViewportId viewport_id, GURL destination,
                                  bool foreground);
  void CompletePeekOpening(PeekTarget target, PeekResponseDecision decision);
  void DismissPeek(PeekCommandTarget target, PeekCommandCallback callback = {});
  void PromotePeek(PeekCommandTarget target, PeekCommandCallback callback = {});
  // Peek to split. The peeked page becomes the active trailing pane beside the
  // page it was opened from. That page is a favorite, which can never be a
  // pane, so `anchor_url`, its current page, opens in a tab of its own and the
  // favorite stays as it is. One reduction promotes the Peek and then forms the
  // split. A refused split after a committed promotion reports
  // kPromotedWithoutSplit; the promoted tab stands as a Single.
  void PromotePeekToSplit(PeekCommandTarget target, std::string anchor_url,
                          PeekCommandCallback callback = {});
  void OnPeekResourceLost(PeekTarget target);
  void RetirePeeksForProfile(ProfileKey profile_key);

  const WorkspaceState &state() const { return state_; }

  // Whether a host-local edit (reordering a tab, the active tab of a space no
  // viewport commits) may run now. A running transition holds index receipts
  // for its hosts, and a rebind carries this space's or profile's tabs, so an
  // edit under either would make those receipts lie.
  bool CanEditHostNow(const std::optional<SpaceId> &space_id,
                      const ProfileKey &profile_key) const;

private:
  friend class tangent::ProfileDeletionWindows;
  bool TryReplaceViewportShells(const std::vector<ViewportId>& ids,
                                base::FunctionRef<bool()> exchange,
                                base::FunctionRef<bool()> verify);

  void Enqueue(base::OnceClosure operation,
               std::optional<SpaceId> space_id = std::nullopt,
               std::optional<ViewportId> viewport_id = std::nullopt,
               bool serialize_rebind = false,
               std::optional<SpaceId> secondary_space_id = std::nullopt,
               std::optional<ProfileKey> profile_key = std::nullopt);
  void ReduceInitializeCatalog(std::vector<SpaceSeed> seeds,
                               CatalogOrigin origin,
                               StatusCallback callback);
  void ReduceAddSpaceForTesting(SpaceSeed seed, StatusCallback callback);
  void ReduceCreateDetachedSpace(SpaceSeed seed, StatusCallback callback);
  // The one catalog-metadata transaction: reduce on a candidate, persist the
  // candidate when it changed, then install and publish.
  void RunCatalogMutation(CatalogEdit edit,
                          base::OnceCallback<Status(WorkspaceState&)> reduce,
                          StatusCallback callback);
  void ReduceCreateSpaceForViewport(ViewportId viewport_id,
                                    uint64_t client_generation, SpaceSeed seed,
                                    CreateSpaceCallback callback);
  void ReduceCancelCreateSpaceForViewport(ViewportId viewport_id,
                                          uint64_t client_generation);
  void OnCreateProfileLoaded(uint64_t operation_generation, bool success);
  void ReduceRemoveSpace(SpaceId space_id,
                         StatusCallback callback,
                         uint64_t request);
  void OnRemoveSpaceProfileLoaded(SpaceId space_id,
                                  StatusCallback callback,
                                  bool profile_loaded,
                                  uint64_t request);
  void ReduceRebindSpaceProfile(SpaceId space_id,
                                ProfileKey profile_key,
                                RebindCallback callback,
                                uint64_t request);
  void OnRebindSourceProfileLoaded(uint64_t generation, bool success);
  void LoadRebindTargetProfile(uint64_t generation);
  void OnRebindProfileLoaded(uint64_t generation, bool success);
  void OnRebindHostPrepared(uint64_t generation, HostPreparationResult result);
  void OnRebindCopySaved(uint64_t generation, HostPreparationResult prepared,
                         std::optional<SpaceFolderCopyReceipt> folder_copy,
                         bool saved, bool unchanged);
  void FinishRebind(uint64_t generation, RebindSpaceProfileResult result);
  void ReduceRenameSpace(SpaceId space_id, std::string name,
                         StatusCallback callback);
  void ReduceSetSpaceIcon(SpaceId space_id, std::string icon,
                          StatusCallback callback);
  void ReduceSetSpaceTheme(SpaceId space_id, std::vector<std::string> colors,
                           double grain, int appearance, double translucency,
                           StatusCallback callback);
  void ReduceReorderSpaceBefore(SpaceId space_id,
                                std::optional<SpaceId> before,
                                StatusCallback callback);
  void ReduceReorderSpace(SpaceId space_id, size_t to_index,
                          StatusCallback callback);
  void ReduceBindHost(SpaceId space_id, ProfileKey profile_key, HostHandle host,
                      StatusCallback callback);
  void ReduceUnbindHost(SpaceId space_id, HostHandle expected_host,
                        StatusCallback callback);
  void ReduceEnsureSpaceHost(SpaceId space_id,
                             EnsureSpaceHostCallback callback);
  void OnEnsureSpaceHostProfileLoaded(SpaceId space_id, bool success);
  void OnEnsureSpaceHostPrepared(SpaceId space_id,
                                 HostPreparationResult result);
  void FinishEnsureSpaceHost(const SpaceId &space_id, Status status);
  // Checked removal effect while the old host is still resolvable. Returns
  // the same per-viewport Landing/native receipts used by profile rebind;
  // ReduceRemoveSpace owns the single logical commit and the subsequent
  // retire-or-quarantine decision.
  std::vector<RebindViewportReceipt>
  ReleaseSpacePresentations(const SpaceId &space_id);
  void ReduceRegisterViewport(ViewportId viewport_id, bool sealed_ephemeral,
                              StatusCallback callback);
  void ReduceOpenEphemeralViewport(ViewportId viewport_id, SpaceId space_id,
                                   ProfileKey profile_key, HostHandle host,
                                   std::optional<TabId> target_tab,
                                   StatusCallback callback);
  void ReduceUnregisterViewport(ViewportId viewport_id,
                                StatusCallback callback);
  void ReduceSetFocusedViewport(ViewportId viewport_id,
                                StatusCallback callback);
  void ReduceClearFocusedViewport(ViewportId expected_viewport_id,
                                  StatusCallback callback);
  void ReduceSelectStartupSpace(ViewportId viewport_id, SpaceId target_space_id,
                                SelectionCallback callback);
  void ReduceSelectSpace(ViewportId viewport_id, SpaceId target_space_id,
                         SelectionCallback callback);
  void ReduceSelectTab(ViewportId viewport_id, TabTarget target,
                       TabSelectionCallback callback);
  void ReduceCreateSplit(
      ViewportId viewport_id,
      TabTarget target,
      std::optional<SplitSide> side,
      TabSelectionCallback callback,
      std::optional<TabTarget> explicit_anchor = std::nullopt,
      bool place_at_target = false,
      bool target_active = false);
  void ReducePresentPagePopup(ViewportId viewport_id, TabTarget opener,
                              TabId popup, bool may_split,
                              TabSelectionCallback callback);
  // The live tab that takes the place of `tab`, a pop-up that closed: its
  // opener, or that one's when it was a pop-up that closed too. Null when
  // `tab` is live, was no pop-up, or no opener is left.
  std::optional<TabId> OpenerOfClosedPopup(const ProfileKey &profile_key,
                                           const TabId &tab) const;
  void ForgetUnusedPopupOpeners();
  void ReduceCloseSplit(ViewportId viewport_id, TabTarget target,
                        TabSelectionCallback callback);
  // The displayed split `target` is a pane of in `viewport_id`, or the
  // refusal: a settled Split of the viewport's committed space host whose
  // panes no other viewport claims.
  struct DisplayedSplitTarget {
    HostHandle host;
    ProfileKey profile_key;
    DisplayedSplit split;
  };
  std::variant<DisplayedSplitTarget, TabSelectionOutcome>
  ResolveDisplayedSplitTarget(const ViewportId &viewport_id,
                              const TabTarget &target) const;
  void ReduceSetSplitRatio(ViewportId viewport_id, TabTarget target,
                           double ratio, TabSelectionCallback callback);
  void ReduceSwapSplit(ViewportId viewport_id, TabTarget target,
                       TabSelectionCallback callback);
  void ReduceOpenUrlInSplit(ViewportId viewport_id, TabTarget anchor,
                            std::string url, SplitSide side,
                            bool opened_active,
                            TabSelectionCallback callback);
  void ReduceSetSplitLayout(ViewportId viewport_id, TabTarget target,
                            SplitLayout layout, TabSelectionCallback callback);
  void ReduceReplaceSplitPane(ViewportId viewport_id, TabTarget target,
                              TabTarget replacement, bool replacement_active,
                              TabSelectionCallback callback,
                              std::optional<SplitSide> insert_side);
  void ReduceOpenUrlReplacingOtherPane(ViewportId viewport_id,
                                       TabTarget source, std::string url,
                                       TabSelectionCallback callback);
  void ReducePresentSavedSplit(ViewportId viewport_id, ProfileKey profile_key,
                               SavedSplitPresentation saved,
                               TabSelectionCallback callback);
  void ReducePromotePeekToSplit(PeekCommandTarget target,
                                std::string anchor_url,
                                PeekCommandCallback callback);
  // The one split-dissolution effect: verifies the single-pane native
  // presentation, removes the host-model split, commits and publishes. False
  // leaves the viewport failed closed (a re-formed split would be a false
  // receipt). Shared by CloseSplit and the favorite transition that has to
  // move a split pane out of its host.
  bool CloseDisplayedSplit(const ViewportId &viewport_id, HostHandle host,
                           const ProfileKey &profile_key,
                           DisplayedSplit closing);
  void ReduceRefreshPresentation(ViewportId viewport_id,
                                 RefreshCallback callback);
  void ReduceSwitchContentEngine(ViewportId viewport_id, TabId tab_id,
                                 ContentEngineEffect effect,
                                 RefreshCallback callback);
  void ReduceSetFavorite(SavedTarget target, TabId tab_id, bool favorite,
                         std::optional<SavedRowPlacement> placement,
                         FavoriteMutationCallback callback);
  void ReduceRemoveSavedRow(SavedTarget target, TabId tab_id,
                            FavoriteMutationCallback callback);
  void
  ReduceReconcileExternalSavedRowMove(SpaceId source_space_id,
                                      SpaceId target_space_id, TabId tab_id,
                                      std::optional<size_t> target_index,
                                      ExternalSavedRowMoveCallback callback);
  void ReduceMoveTabSelection(ViewportId viewport_id,
                              SpaceId source,
                              SpaceId destination,
                              std::vector<SidebarTabTarget> rows,
                              std::optional<workspace::OverviewPlacement> overview);
  void ReduceMoveTabBetweenSpaces(SpaceId source_space_id,
                                  SpaceId target_space_id, TabId tab_id,
                                  std::optional<size_t> target_index,
                                  ExternalSavedRowMoveCallback callback);
  void
  ReduceDemoteFavoriteInstance(ProfileKey profile_key, TabId tab_id,
                                         FavoriteMutationCallback callback);
  void
  ReduceDemoteFavoriteInstances(ProfileKey profile_key,
                                          std::vector<TabId> tab_ids,
                                          FavoriteMutationCallback callback);
  void ReduceFollowOutsideFavoriteWrites(
      ProfileKey profile_key, std::vector<OutsideFavoriteWrite> writes,
      OutsideFavoriteWriteCallback callback);
  void ReduceOpenPeek(PeekOpenIntent intent, PeekOpenCallback callback);
  void ReduceNavigatePeek(PeekNavigationRequest request);
  void ReduceOpenFavoriteFallthroughTab(ViewportId viewport_id,
                                        SpaceId space_id, ProfileKey profile_key,
                                        std::optional<TabId> anchor,
                                        GURL destination, bool foreground);
  // Resolve the committed space's host, lazily preparing one for a hostless
  // space (same contract as promotion's step 7.1.2). Returns nullopt on any
  // preparation/validation failure, after retiring a half-prepared host.
  std::optional<HostHandle> ResolveOrPrepareSpaceHost(const SpaceRecord &space);

  // One favorite membership transaction. SetFavorite, RemoveSavedRow and
  // external-removal demotion differ only in their plans and their durable
  // effect; validation, staging, effects, rollback and the single publication
  // are shared.
  struct FavoriteLiveMovePlan {
    TabId tab_id;
    bool to_favorites = false;
    SpaceId target_space_id;
    bool activate_target = false;
    // The validated destination space host (absent for promotion).
    std::optional<PreparedHost> destination_host;
    // The host was prepared for a hostless space by this transaction: it is
    // bound in the commit, or retired on rejection.
    bool bind_destination_host = false;
  };
  struct FavoriteTransaction {
    ProfileKey profile_key;
    std::vector<FavoriteLiveMovePlan> moves;
    std::vector<PeekRecord> peeks_to_retire;
    // The BookmarkModel effect; null when an outside writer already made
    // the durable change and only live state follows.
    base::OnceCallback<bool()> durable_effect;
    // Durable favorite membership after a rejection, for forward recovery
    // when an exact live receipt can no longer be undone.
    bool recover_to_favorite = false;
    // An outside writer already committed the rows and nobody rolls them
    // back, so a failure recovers every planned instance forward to its
    // destination instead of replaying the exact receipts.
    bool follows_outside_writer = false;
  };
  // The ONE demotion target: the claimant viewport's committed space, else
  // `command_space_id`, else the focused same-profile space, else catalog
  // order.
  SpaceId DemotionTargetSpace(const ProfileKey &profile_key,
                              const TabId &tab_id,
                              std::optional<SpaceId> command_space_id) const;
  FavoriteMutationOutcome PlanFavoriteLiveMove(
      const ProfileKey &profile_key, const TabId &tab_id, bool to_favorites,
      const SpaceId &target_space_id, std::vector<FavoriteLiveMovePlan> *plans);
  FavoriteMutationOutcome RunFavoriteTransaction(
      FavoriteTransaction transaction);
  // A Peek whose original navigation was consumed (CANCEL_AND_IGNORE) is
  // about to be retired without ever showing: reroute its URL into the
  // claimant viewport's committed space so the click is not lost.
  // `placement` is where the Peek's anchor was shown when it was consumed: a
  // caller that commits first resolves it beforehand, since the commit may
  // have changed the anchor (an unfavorited anchor is no longer a placement).
  void RecoverConsumedPeekNavigation(const PeekRecord &record,
                                     std::optional<PeekPlacement> placement);
  void ReduceCompletePeekOpening(PeekTarget target,
                                 PeekResponseDecision decision);
  void ReduceDismissPeek(PeekCommandTarget target,
                         PeekCommandCallback callback);
  void ReducePromotePeek(PeekCommandTarget target,
                         PeekCommandCallback callback);
  bool RecoverFailedPeekPromotion(const PeekCommandTarget &command,
                                  const PeekTarget &target,
                                  const PeekRecord &record,
                                  const PeekPromotionReceipt &receipt);
  void ReducePeekResourceLost(PeekTarget target);
  void ReduceRetirePeeksForProfile(ProfileKey profile_key);
  void OnProfileLoaded(SelectionToken token, bool success);
  void OnHostPrepared(SelectionToken token, HostPreparationResult result);

  // The ONE single-viewport presentation transaction: park the viewport's Peek
  // overlays, run the checked native `effect`, stage its result on a candidate
  // (`stage`, default SetDisplayedPresentation), attach overlays for the
  // candidate, then commit, verify and activate. A rejected successful effect
  // is undone by `undo` (default: replay the prior presentation receipt);
  // whatever cannot be replayed degrades to Landing. Never CHECKs. The caller
  // publishes and reports.
  using StagePresentationCallback = base::OnceCallback<Status(
      WorkspaceState &, std::optional<DisplayedPresentation>)>;
  using UndoPresentationCallback =
      base::OnceCallback<bool(const PresentationReplaceResult &)>;
  bool RunPresentationTransaction(
      const ViewportId &viewport_id,
      base::OnceCallback<PresentationReplaceResult()> effect,
      StagePresentationCallback stage, UndoPresentationCallback undo,
      const char *reason, base::OnceCallback<bool()> before_commit = {});
  // Replays parked Peek receipts after a rejected transaction; a failed
  // replay degrades the viewports that held them (never a CHECK).
  void RestoreParkedPeeksOrDegrade(
      const std::vector<PeekPlacementEffectReceipt> &parked);
  // Replay the complete pre-effect presentation receipt. Landing requires a
  // verified empty native island; Single and Split require the exact prior
  // variant, never a new host-active fallback.
  bool RestorePresentationReceipt(
      const ViewportId &viewport_id, std::optional<HostHandle> old_host,
      const ProfileKey &profile_key,
      const std::optional<DisplayedPresentation> &receipt);
  std::optional<std::vector<PeekPlacementEffectReceipt>>
  ParkPeekOverlays(const std::vector<ViewportId> &viewports);
  std::optional<std::vector<PeekPlacementEffectReceipt>>
  AttachPeekOverlaysForCandidate(const WorkspaceState &candidate,
                                 const std::vector<ViewportId> &viewports);
  void DegradeViewportToLanding(const ViewportId &viewport_id,
                                const char *reason);
  void PublishIfChanged();
  void DrainQueue();
  // Profile-scoped hostile bookmark operations always carry their authority
  // scope into the rebind barrier. Keeping this as a distinct gateway makes
  // it impossible for a caller to enqueue one while forgetting the scope.
  void EnqueueProfileScoped(base::OnceClosure operation,
                            ProfileKey profile_key);
  bool IsBlockedByPendingRebind(
      const std::optional<SpaceId> &space_id,
      const std::optional<ViewportId> &viewport_id,
      const std::optional<SpaceId> &secondary_space_id = std::nullopt,
      const std::optional<ProfileKey> &profile_key = std::nullopt) const;
  void ResumeRebindScopedQueue();
  void MarkViewportNativeVerified(const ViewportId &viewport_id);
  void QuarantineHostUntilVerified(HostHandle host,
                                   const std::vector<ViewportId> &viewports);
  void FinishSelection(const SelectionToken &token, SelectionOutcome outcome);
  bool IsCurrent(const SelectionToken &token) const;
  std::optional<HostHandle>
  HostForCommittedViewport(const ViewportId &viewport_id) const;
  // Tabs displayed by `profile_key`'s viewports OTHER than `viewport_id` —
  // the exclusion set the presentation backend must skip during displayed-tab
  // resolution. Equal UUIDs in another profile are different runtime tabs.
  std::vector<TabId> TabsDisplayedByOtherViewports(
      const ViewportId &viewport_id, const ProfileKey &profile_key,
      std::optional<ViewportId> also_ignore = std::nullopt) const;
  // Host activation follows focus: activates `viewport_id`'s displayed tab in
  // its OWNING host when the viewport is focused — the committed space host for
  // a space-host display, the profile's favorites host for a favorite display
  // (favorites-host active-follows-focus; activation-event-scoped alignment). A
  // favorite still never activates in a SPACE host — that is exactly the
  // cross-space active-tab leak this design removes.
  void ActivateDisplayedTabIfFocused(const ViewportId &viewport_id);

  raw_ref<ProfileLoader> profile_loader_;
  raw_ref<SpaceHostBackend> host_backend_;
  raw_ref<FavoriteBackend> favorite_backend_;
  raw_ref<PresentationBackend> presentation_backend_;
  raw_ref<PeekBackend> peek_backend_;
  raw_ref<WorkspaceProjectionSink> projection_sink_;
  WorkspaceState state_;
  struct QueuedOperation {
    base::OnceClosure operation;
    std::optional<SpaceId> space_id;
    std::optional<ViewportId> viewport_id;
    // Rebinds share one async state machine and therefore serialize with one
    // another even when their spaces do not overlap.
    bool serialize_rebind = false;
    // Cross-space operations are scoped to BOTH authorities. A rebind barrier
    // on either endpoint holds the operation until the binding transaction
    // commits or rolls back.
    std::optional<SpaceId> secondary_space_id;
    // Operations that may select any same-profile space carry the profile
    // authority instead of guessing one SpaceId before serialized execution.
    std::optional<ProfileKey> profile_key;
  };
  std::deque<QueuedOperation> queue_;
  std::map<uint64_t, SelectionCallback> selection_callbacks_;
  // Which tab opened a pop-up, kept because Chromium forgets a tab's opener
  // with the tab. Written by ReducePresentPagePopup only. An entry outlives
  // its pop-up just as long as a viewport or another pop-up can lead to it.
  std::map<std::pair<ProfileKey, TabId>, TabId> popup_openers_;
  struct PendingCreate {
    uint64_t operation_generation = 0;
    uint64_t client_generation = 0;
    ViewportId viewport_id;
    SpaceSeed seed;
    CreateSpaceCallback callback;
  };
  std::map<uint64_t, PendingCreate> pending_creates_;
  struct PendingHostMaterialization {
    ProfileKey profile_key;
    std::vector<EnsureSpaceHostCallback> callbacks;
  };
  std::map<SpaceId, PendingHostMaterialization> pending_host_materializations_;
  struct PendingRebind {
    uint64_t delivery = 0;
    uint64_t generation = 0;
    SpaceId space_id;
    ProfileKey old_profile_key;
    ProfileKey new_profile_key;
    std::optional<HostHandle> old_host;
    int copy_attempts = 0;
    // False only when the old profile can neither load nor exists on disk.
    bool move_saved_folder = true;
    std::vector<ViewportId> affected_viewports;
    std::vector<SelectionToken> superseded_selections;
    RebindCallback callback;
  };
  std::optional<PendingRebind> pending_rebind_;
  struct QuarantinedHost {
    HostHandle host;
    std::vector<ViewportId> unverified_viewports;
  };
  std::vector<QuarantinedHost> quarantined_hosts_;
  std::deque<QueuedOperation> rebind_scoped_queue_;
  uint64_t next_rebind_generation_ = 0;
  uint64_t next_create_generation_ = 0;
  uint64_t next_peek_generation_ = 0;
  uint64_t last_published_revision_ = 0;
  bool dispatching_ = false;
  base::WeakPtrFactory<WorkspaceCoordinator> weak_factory_{this};
};

} // namespace tangent::workspace

#endif // TANGENT_BROWSER_WORKSPACE_WORKSPACE_COORDINATOR_H_
