// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_WORKSPACE_TANGENT_WORKSPACE_SERVICE_H_
#define TANGENT_BROWSER_WORKSPACE_TANGENT_WORKSPACE_SERVICE_H_

#include <array>
#include <cstddef>
#include <cstdint>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "base/no_destructor.h"
#include "base/sequence_checker.h"
#include "components/sessions/core/session_id.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/ui/tangent_commands.h"
#include "tangent/browser/workspace/workspace_coordinator.h"
#include "tangent/browser/workspace/workspace_state.h"

class Browser;
class BrowserWindowInterface;
class GURL;
class Profile;

namespace bookmarks {
class BookmarkNode;
}

namespace content {
class WebContents;
}

namespace tangent {

namespace webkit {
enum class PageEngine : uint8_t;
}  // namespace webkit

class TangentSavedTabBridge;

namespace production {
class ProjectionSink;
}  // namespace production

// Pure startup policy at the persistence/coordinator boundary. The load fact
// remains explicit so an empty valid catalog can never collapse into first run
// and an unestablished authority can never acquire fabricated seed rows.
struct CatalogInitializationPlan {
  SpaceRegistry::LoadOutcome load_outcome =
      SpaceRegistry::LoadOutcome::kAuthorityUnestablished;
  std::vector<workspace::SpaceSeed> seeds;
  std::string startup_active_space_id;
};

CatalogInitializationPlan
PlanCatalogInitialization(SpaceRegistry::LoadedCatalog loaded,
                          const std::string &default_profile_key);

// Restore-time adoption of a Chromium-restored hidden kSpace host
// (docs/tab-model.md, "Persistence and restore"). Validates the host's
// creation-time {SpaceId, profile} identity against the workspace-service
// catalog and registers it with TangentPresenterManager; a deleted, rebound,
// duplicate, or malformed record is discarded deterministically (the host
// Browser is closed via a posted task, VLOG'd). Called from the session-restore
// hand-over seam (MaybeAdoptRestoredSpaceHost).
void AdoptRestoredSpaceHost(const std::string &space_id, Browser *browser);

// Restore-time adoption of a Chromium-restored hidden kFavoritesHost Browser.
// Validation is per-profile: the creation- time role must be kFavoritesHost and
// the profile must exist as a regular (non-OTR) profile;
// TangentPresenterManager rejects duplicates. Invalid or duplicate candidates
// are closed deterministically like space hosts.
void AdoptRestoredFavoritesHost(Browser *browser);

// Chromium SessionRestore completion, after all restored windows reached the
// adoption hand-over. Final: opens the production per-profile prepare gate.
void CompleteTangentSessionRestore(Profile *profile, bool success);
// Every SessionRestoreImpl exit. A no-op after its completion; before it, the
// in-flight attempt is abandoned so waiting prepares fail instead of hanging.
void AbandonTangentSessionRestore(Profile *profile);

// The single production workspace authority. Owns the WorkspaceCoordinator plus
// the production adapters:
//
//   ProfileLoader        -> ProfileManager (synchronous already-loaded fast
//                           path; async LoadProfileByPath otherwise);
//   SpaceHostBackend     -> TangentPresenterManager host creation/retirement
//                           (the coordinator owns host binding);
//   FavoriteBackend      -> favorite rows and live moves between hosts;
//   PeekBackend          -> provisional page and promotion lifecycle;
//   PresentationBackend  -> TransplantController checked no-focus replace
//                           with reported best-effort rollback;
//   WorkspaceProjectionSink -> per-viewport committed-change diffing driving
//                           the ordered extension/GPUI projection fan-out.
//
// The coordinator's WorkspaceState is the ONLY runtime authority for the
// space catalog, profile binding, host binding, and per-viewport pending
// generation + committed space. SpaceRegistry remains persistence-DTO I/O;
// no view, registry, or projection may keep an independently committed copy.
// All methods are UI-sequence only.
class TangentWorkspaceService {
public:
  enum class CatalogInitializationState {
    kNotStarted,
    kPending,
    kInitialized,
    kAuthorityUnestablished,
  };

  // One synchronous, read-only routing decision for a tab-context command.
  // The target is resolved only in the requesting viewport's committed space
  // host and that space profile's favorites host. Callers must not retain
  // these pointers across tasks.
  struct ResolvedTabTarget {
    raw_ptr<Browser> host = nullptr;
    raw_ptr<content::WebContents> contents = nullptr;
    std::optional<workspace::SpaceId> space_id;
    bool is_favorite = false;

    explicit operator bool() const { return host && contents; }
  };

  struct ResolvedSavedTarget {
    raw_ptr<Profile> profile = nullptr;
    raw_ptr<TangentSavedTabBridge> bridge = nullptr;
    raw_ptr<const bookmarks::BookmarkNode> node = nullptr;

    explicit operator bool() const { return profile && bridge && node; }
  };

  using SelectionCallback = workspace::WorkspaceCoordinator::SelectionCallback;
  using CreateSpaceCallback =
      workspace::WorkspaceCoordinator::CreateSpaceCallback;
  using TabSelectionCallback =
      workspace::WorkspaceCoordinator::TabSelectionCallback;
  using RefreshCallback = workspace::WorkspaceCoordinator::RefreshCallback;
  using FavoriteMutationCallback =
      workspace::WorkspaceCoordinator::FavoriteMutationCallback;
  using ExternalSavedRowMoveCallback =
      workspace::WorkspaceCoordinator::ExternalSavedRowMoveCallback;
  using OutsideFavoriteWriteCallback =
      workspace::WorkspaceCoordinator::OutsideFavoriteWriteCallback;
  using RebindCallback = workspace::WorkspaceCoordinator::RebindCallback;
  using StatusCallback = workspace::WorkspaceCoordinator::StatusCallback;
  // The tab the gateway created, or nullopt when it could not.
  using OpenTabCallback =
      base::OnceCallback<void(std::optional<workspace::TabTarget>)>;

  static TangentWorkspaceService *GetInstance();

  TangentWorkspaceService(const TangentWorkspaceService &) = delete;
  TangentWorkspaceService &operator=(const TangentWorkspaceService &) = delete;

  // Catalog transactions. Rebinding is one checked multi-viewport transition;
  // committed degradation is explicit when any native receipt is unverified.
  void EnsureCatalogInitialized(const std::string &default_profile_key);
  bool catalog_initialized() const {
    return catalog_initialization_state_ == CatalogInitializationState::kInitialized;
  }
  bool catalog_authority_unestablished() const {
    return catalog_initialization_state_ ==
           CatalogInitializationState::kAuthorityUnestablished;
  }
  void OnProfileRestoreComplete(const std::string &profile_key, bool success);
  void OnProfileRestoreAbandoned(const std::string &profile_key);
  bool IsProfileRestoreCompleteForTesting(const std::string &profile_key) const;
  void FailNextReplaceForTesting();
  void FailNextOpenTabForTesting() { fail_next_open_tab_for_testing_ = true; }
  void FailNextReplaceAndDetachForTesting();
  void FailNextHostTabMoveAfterInsertForTesting();
  // The next rebind's tab carry leaves one tab behind, so the coordinator's
  // read-back rejects it and the space keeps its old binding.
  void FailNextRebindTabCarryForTesting();
  void AddSpaceForTesting(const std::string &space_id, const std::string &profile_key,
                const std::string &name, const std::string &icon,
                std::vector<std::string> theme_colors = {},
                double theme_grain = 0.0, int theme_appearance = 0,
                double theme_translucency = 0.0, StatusCallback callback = {});
  void CreateSpaceForViewport(const std::string &viewport_id,
                              uint64_t generation, const std::string &space_id,
                              const std::string &profile_key,
                              const std::string &name, const std::string &icon,
                              std::vector<std::string> theme_colors,
                              double theme_grain, int theme_appearance,
                              double theme_translucency,
                              CreateSpaceCallback callback = {});
  void CancelCreateSpaceForViewport(const std::string &viewport_id,
                                    uint64_t generation);
  void RemoveSpace(const std::string& space_id,
                   StatusCallback callback = {},
                   uint64_t delivery = 0);
  void InstallSpace(workspace::SpaceSeed seed,
                    std::optional<workspace::SpaceId> before,
                    uint64_t delivery,
                    StatusCallback callback);
  void RebindSpaceProfile(const std::string& space_id,
                          const std::string& profile_key,
                          RebindCallback callback = {},
                          uint64_t delivery = 0);
  void RenameSpace(const std::string &space_id, const std::string &name,
                   StatusCallback callback = {});
  void SetSpaceIcon(const std::string &space_id, const std::string &icon,
                    StatusCallback callback = {});
  void SetSpaceTheme(const std::string &space_id,
                     std::vector<std::string> colors, double grain,
                     int appearance, double translucency,
                     StatusCallback callback = {});
  void ReorderSpace(const std::string &space_id, size_t to_index,
                    StatusCallback callback = {});
  void ReorderSpaceBefore(const std::string &space_id,
                          std::optional<std::string> before_space_id,
                          StatusCallback callback = {});
  // Where "Move Left"/"Move Right" would land, read from the live order.
  std::optional<workspace::WorkspaceState::SpaceMoveAnchor> SpaceMoveLeftAnchor(
      const std::string &space_id) const;
  std::optional<workspace::WorkspaceState::SpaceMoveAnchor>
  SpaceMoveRightAnchor(const std::string &space_id) const;

  // Window-free gateways. They name no viewport and never select, present or
  // focus anything: agent work happens in spaces nobody may be looking at, and
  // must not move the user's view.
  //
  // A catalog row no viewport selects, persisted like any catalog edit.
  void CreateDetachedSpace(const std::string &space_id,
                           const std::string &profile_key,
                           const std::string &name, const std::string &icon,
                           StatusCallback callback = {});
  // Prepares the space's host if it has none, then adds one background tab
  // to it. The host's active tab and every viewport stay as they were.
  void OpenTabInSpace(const std::string &space_id, const GURL &url,
                      OpenTabCallback callback);
  // The user-close path for one tab, resolved by identity: the same close a
  // gesture takes, so saved rows and history stay consistent. False when
  // the target does not resolve to a workspace tab. Recently Closed keeps it
  // unless `reopenable` is false: the archive has that tab then.
  bool CloseTab(const workspace::TabTarget &target,
                bool reopenable = true);
  // Close an exact ordered split as a single recently closed entry.
  bool CloseSplitTabs(const std::string &viewport_id,
                      const std::vector<workspace::TabTarget> &panes);
  // The one write path for a tab's order inside its own host (a sidebar drag,
  // tabs.move within a window). `final_index` is where the tab should end up.
  // Returns where the model put it, which a pinned boundary can constrain.
  // Nullopt, with nothing moved, when the tab does not resolve, the index is
  // out of range, or a transition is running over this host.
  std::optional<int> ReorderTab(const workspace::TabTarget &target,
                                int final_index);
  // Restores freshly reopened tab(s) (from TabRestoreService) back to their
  // recorded `target_index` inside their space host, keeping pinned bounds,
  // split contiguity, and tab groups intact. Refuses if a transition is
  // running over the host.
  void RestoreTabPositionsInHost(
      const std::string &space_id,
      Browser *host,
      const std::vector<content::WebContents *> &contents,
      int target_index);
  // The one write path for the active tab of a space no viewport has
  // committed: its hidden host is then the only authority for it. A committed
  // space's active tab follows its focused viewport through SelectTab, so
  // this refuses one. True when the tab is the host's active tab afterwards.
  bool ActivateTabInUnpresentedSpace(const workspace::TabTarget &target);

  // Internal physical-host lifecycle seams. The presenter creates/registers
  // Browsers, but only these serialized coordinator operations may change
  // SpaceRecord::host.
  void BindHost(const std::string &space_id, const std::string &profile_key,
                workspace::HostHandle host, StatusCallback callback = {});
  void UnbindHost(const std::string &space_id,
                  workspace::HostHandle expected_host,
                  StatusCallback callback = {});
  void EnsureSpaceHost(const std::string &space_id, StatusCallback callback);

  // Viewport lifecycle.
  void RegisterViewport(const std::string &viewport_id,
                        StatusCallback callback = {});
  // Opens the one runtime-only space owned by an incognito viewport. The
  // Browser itself is its tab host; the callback reports only after native
  // attachment is verified and WorkspaceState commits.
  void OpenEphemeralViewport(const std::string &viewport_id,
                             Browser *viewport_browser,
                             StatusCallback callback = {});
  void UnregisterViewport(const std::string &viewport_id,
                          StatusCallback callback = {});
  void SetFocusedViewport(const std::string &viewport_id,
                          StatusCallback callback = {});
  void ClearFocusedViewport(const std::string &expected_viewport_id,
                            StatusCallback callback = {});

  // The one space-selection entry point. The one-shot catalog hydration has
  // already completed; selection runs only against coordinator state: load
  // profile -> prepare host -> checked native attach -> commit -> focus ->
  // project.
  void SelectSpace(const std::string &viewport_id, const std::string &space_id,
                   SelectionCallback callback = {});

  // Startup-default selection: fills an untouched viewport only, yielding
  // (kSuperseded, no state change) when a selection already committed or is
  // in flight. See WorkspaceCoordinator::SelectStartupSpace.
  void SelectStartupSpace(const std::string &viewport_id,
                          const std::string &space_id,
                          SelectionCallback callback = {});

  // Per-viewport tab selection: checked native attach of the tab to this
  // viewport's island, recorded as the viewport's displayed tab. A tab
  // displayed by another viewport transfers to this one and leaves the loser at
  // Landing, where the derived bring-it-here overlay names it. When the
  // viewport is focused, the host model activates the tab.
  void SelectTab(const std::string &viewport_id, workspace::TabTarget target,
                 TabSelectionCallback callback = {});
  std::optional<workspace::TabSelectionOutcome>
  TrySelectTabSynchronously(const std::string &viewport_id,
                            workspace::TabTarget target);
  // `side`, when set, is the side of the shown tab that `target` takes.
  void CreateSplit(const std::string &viewport_id, workspace::TabTarget target,
                   TabSelectionCallback callback = {},
                   std::optional<workspace::SplitSide> side = std::nullopt,
                   bool place_at_target = false);
  // Shows a page's pop-up beside the page that opened it (WorkspaceCoordinator
  // decides split or tab). Called by windowless_open.cc's OpenPagePopup only.
  void PresentPagePopup(const std::string &viewport_id,
                        workspace::TabTarget opener, workspace::TabId popup,
                        bool may_split, TabSelectionCallback callback = {});
  void CloseSplit(const std::string &viewport_id, workspace::TabTarget target,
                  TabSelectionCallback callback = {});
  // Sidebar pane drag. Validate both members against the current model.
  // Presented pairs require the coordinator's presentation transaction.
  void EditSplitPair(const std::string &viewport_id, workspace::TabTarget pane,
                     workspace::TabTarget peer, bool swap,
                     TabSelectionCallback callback);
  // Split View transactions; each is refused unless the viewport shows a split
  // with `target` as a pane.
  void SetSplitRatio(const std::string &viewport_id,
                     workspace::TabTarget target, double ratio,
                     TabSelectionCallback callback = {});
  void SwapSplit(const std::string &viewport_id, workspace::TabTarget target,
                 TabSelectionCallback callback = {});
  // Opens `url` in a new tab as the `side` pane of a split with `anchor`,
  // the viewport's shown single tab, in one transaction.
  void OpenUrlInSplit(const std::string &viewport_id,
                      workspace::TabTarget anchor, const GURL &url,
                      workspace::SplitSide side,
                      TabSelectionCallback callback = {});
  // Split View transactions.
  void SetSplitLayout(const std::string &viewport_id,
                      workspace::TabTarget target, workspace::SplitLayout layout,
                      TabSelectionCallback callback = {});
  void ReplaceSplitPane(const std::string &viewport_id,
                        workspace::TabTarget target,
                        workspace::TabTarget replacement,
                        bool replacement_active,
                        TabSelectionCallback callback = {},
                        std::optional<workspace::SplitSide> insert_side = std::nullopt);
  void OpenUrlReplacingOtherPane(const std::string &viewport_id,
                                 workspace::TabTarget source, const GURL &url,
                                 TabSelectionCallback callback = {});
  void PresentSavedSplit(const std::string &viewport_id,
                         workspace::ProfileKey profile_key,
                         workspace::SavedSplitPresentation saved,
                         TabSelectionCallback callback = {});
  // Whether `target` can join this viewport's single tab in a split: the
  // gateway's own rule, plus a live non-favorite tab of the committed space.
  bool CanCreateSplit(const std::string &viewport_id,
                      const workspace::TabTarget &target) const;

  bool CanCreateSplitWithTabs(const std::string& viewport_id,
                              const workspace::TabTarget& first,
                              const workspace::TabTarget& second) const;
  void CreateSplitWithTabs(const std::string& viewport_id,
                           workspace::TabTarget first,
                           workspace::TabTarget second);

  // Re-performs the committed presentation effect (e.g. after the committed
  // host's active tab changed, or a transplant was lost). Serialized with
  // selections; skipped while a selection is pending for the viewport.
  void RefreshPresentation(const std::string &viewport_id,
                           RefreshCallback callback = {});

  // The gateway for a tab's content engine (TangentContentEngine): moves the
  // displayed `contents` to `engine` inside a presentation transaction.
  // `done` reports whether the switch committed.
  void SwitchContentEngine(content::WebContents *contents,
                           webkit::PageEngine engine,
                           base::OnceCallback<void(bool)> done);
  // Re-projects a WebKit page's facts to the window showing it and the strip.
  void ProjectContentEngineFacts(content::WebContents *contents);
  // A WebKit page's new window: a normal tab in the viewport showing it.
  void OpenUrlFromContentEngine(content::WebContents *contents,
                                const GURL &url);

  void SetFavorite(workspace::SavedTarget target, const std::string &tab_id,
                   bool favorite, FavoriteMutationCallback callback = {},
                   std::optional<workspace::SavedId> before = std::nullopt);
  void MoveFavoriteToFolder(workspace::SavedTarget target,
                            const std::string &tab_id,
                            workspace::SavedRowPlacement placement,
                            FavoriteMutationCallback callback = {});
  void RemoveSavedRow(workspace::SavedTarget target, const std::string &tab_id,
                      FavoriteMutationCallback callback = {});
  void ReconcileExternalSavedRowMove(
      const std::string &source_space_id, const std::string &target_space_id,
      const std::string &tab_id, ExternalSavedRowMoveCallback callback = {});
  void MoveTabSelection(const std::string& viewport_id,
                        const std::string& source_space_id,
                        const std::string& destination_space_id,
                        std::vector<workspace::SidebarTabTarget> rows,
                        std::optional<workspace::OverviewPlacement> overview =
                            std::nullopt);
  std::optional<workspace::ExternalSavedRowMoveOutcome>
  TryMoveTabBetweenSpacesSynchronously(const std::string &source_space_id,
                                       const std::string &target_space_id,
                                       const std::string &tab_id,
                                       std::optional<size_t> target_index);
  void DemoteFavoriteInstance(const std::string &profile_key,
                                        const std::string &tab_id,
                                        FavoriteMutationCallback callback = {});
  void
  DemoteFavoriteInstances(const std::string &profile_key,
                                    std::vector<std::string> tab_ids,
                                    FavoriteMutationCallback callback = {});
  void FollowOutsideFavoriteWrites(
      const std::string &profile_key,
      std::vector<workspace::OutsideFavoriteWrite> writes,
      OutsideFavoriteWriteCallback callback = {});

  // Read facades over the runtime authority. All fail closed (empty/null).
  std::optional<workspace::SpaceRecord>
  FindSpace(const std::string &space_id) const;
  workspace::WorkspaceSnapshot CatalogSnapshot() const;
  // Initial selection for a newly registered viewport: the startup-space fact
  // the catalog persists (the focused durable viewport's space, else the last
  // one). Empty without a durable space.
  std::string InitialSpaceId() const;
  // The space a new window opens on for a page of `profile_key` no window
  // shows: its last-used durable space. Empty when it has none.
  std::string LastUsedSpaceId(const std::string &profile_key) const;
  // The SpaceId a restored viewport shell's session record carried ("" for
  // none), handed over by the restore seam, read by the startup reduction and
  // the shell's startup selection, and forgotten when the shell goes away.
  // Session data, never a catalog fact.
  void RecordRestoredViewportSpace(SessionID shell_id, std::string space_id);
  std::optional<std::string> RestoredViewportSpace(SessionID shell_id) const;
  void ForgetRestoredViewportSpace(SessionID shell_id);

  bool HasQuitPresentationWindow() const;
  // Called only for an actual shutdown confirmation. A silent handler
  // never selects a space or tab. A failed presentation cancels the quit.
  void PresentHiddenTabForBeforeUnload(
      BrowserWindowInterface *host, content::WebContents *contents,
      base::OnceCallback<void(bool)> ready);
  std::string CommittedSpaceId(const std::string &viewport_id) const;
  std::string PendingTargetSpaceId(const std::string &viewport_id) const;
  Browser *CommittedSpaceBrowser(const std::string &viewport_id) const;
  Browser *SpaceHostBrowser(const std::string &space_id) const;
  ResolvedTabTarget Resolve(const workspace::TabTarget &target) const;
  ResolvedSavedTarget Resolve(const workspace::SavedTarget &target) const;

  // Per-viewport displayed tab (multi-window same-space). DisplayedTabId is the
  // recorded product fact (may be empty when unset). DisplayedContents resolves
  // it in the committed space host's model — or, for a favorite display, in the
  // profile's favorites host: a recorded-but-vanished tab fails closed
  // (nullptr, until the next refresh re-resolves), and a Landing viewport
  // presents nothing (never the host's active tab, which another viewport may
  // present). DisplayingViewportId returns the viewport currently displaying
  // the profile-scoped runtime identity (`profile_key`, `tab_id`), or empty.
  // Whether any viewport shows `contents`: every pane of every viewport's
  // displayed presentation, or the page of a logical Peek. The one question
  // Chromium's discard policy asks (tangent_discard_protection.h), because host
  // activity and renderer visibility each answer it wrongly for a hidden host:
  // a secondary split pane is not the host's active tab, and a background
  // space's active tab is not on screen.
  bool IsTabDisplayedInAnyViewport(content::WebContents *contents) const;
  std::string DisplayedTabId(const std::string &viewport_id) const;
  bool DisplayedTabIsFavorite(const std::string &viewport_id) const;
  content::WebContents *DisplayedContents(const std::string &viewport_id) const;
  // Resolves BOTH panes of a logically displayed Split in visual order.
  // Null when the viewport is not Split-shaped or either recorded pane no
  // longer resolves in its authoritative host.
  std::optional<std::vector<content::WebContents *>>
  DisplayedSplitContents(const std::string &viewport_id) const;
  std::string DisplayingViewportId(const std::string &profile_key,
                                   const std::string &tab_id) const;

  void
  OpenPeek(workspace::PeekOpenIntent intent,
           workspace::WorkspaceCoordinator::PeekOpenCallback callback = {});
  bool TryOpenPeekNow(workspace::PeekOpenIntent intent);
  void NavigatePeek(workspace::PeekNavigationRequest request);
  // Route a non-trigger new-window navigation from the favourites host into
  // the viewport's committed space as a real tab (enqueued, never dropped).
  void OpenFavoriteFallthroughTab(const workspace::ViewportId &viewport_id,
                                  const GURL &destination, bool foreground);
  void CompletePeekOpening(workspace::PeekTarget target,
                           PeekResponseDecision decision);
  void DismissPeek(
      workspace::PeekCommandTarget target,
      workspace::WorkspaceCoordinator::PeekCommandCallback callback = {});
  void PromotePeek(
      workspace::PeekCommandTarget target,
      workspace::WorkspaceCoordinator::PeekCommandCallback callback = {});
  void PromotePeekToSplit(
      workspace::PeekCommandTarget target,
      workspace::WorkspaceCoordinator::PeekCommandCallback callback = {});
  void OnPeekResourceLost(workspace::PeekTarget target);
  // Pre-destruction gateway (docs/peek.md, "Closing and lifetime"): every Peek
  // keyed to this profile is parked, erased, and its resources retired while
  // its Profile, hosts, and presenters are still alive.
  void RetirePeeksForProfile(const std::string &profile_key);

  // The per-profile favorites host backing the viewport's committed space's
  // profile, or null (no committed space / none materialized yet). Lookup
  // only — creation happens at favorite materialization.
  Browser *FavoritesHostBrowser(const std::string &viewport_id) const;

  // Every space with a LIVE, non-poisoned host Browser, as {space_id, host}
  // pairs (extension window = Space projection: one logical extension window
  // per live space host, committed by a viewport or not). Read-only enumeration
  // over the fully hydrated coordinator catalog. Raw pointers must not be
  // retained across tasks.
  std::vector<std::pair<std::string, Browser *>> LiveSpaceHosts() const;

  const workspace::WorkspaceState &state() const;

private:
  friend class ProfileDeletionWindows;
  friend class base::NoDestructor<TangentWorkspaceService>;

  TangentWorkspaceService();
  ~TangentWorkspaceService();

  std::unique_ptr<workspace::ProfileLoader> profile_loader_;
  std::unique_ptr<workspace::SpaceHostBackend> host_backend_;
  std::unique_ptr<workspace::FavoriteBackend> favorite_backend_;
  std::unique_ptr<workspace::PresentationBackend> presentation_backend_;
  std::unique_ptr<workspace::PeekBackend> peek_backend_;
  std::unique_ptr<production::ProjectionSink> projection_sink_;
  std::unique_ptr<workspace::WorkspaceCoordinator> coordinator_;
  CatalogInitializationState catalog_initialization_state_ =
      CatalogInitializationState::kNotStarted;
  // Restored viewport shells' session SpaceIds, keyed by the shell's
  // SessionID, for each shell's lifetime.
  std::map<SessionID::id_type, std::string> restored_viewport_spaces_;
  bool fail_next_open_tab_for_testing_ = false;
  SEQUENCE_CHECKER(sequence_checker_);
};

} // namespace tangent

#endif // TANGENT_BROWSER_WORKSPACE_TANGENT_WORKSPACE_SERVICE_H_
