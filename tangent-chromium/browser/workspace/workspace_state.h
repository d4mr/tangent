// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_WORKSPACE_WORKSPACE_STATE_H_
#define TANGENT_BROWSER_WORKSPACE_WORKSPACE_STATE_H_

#include <array>
#include <compare>
#include <cstdint>
#include <map>
#include <optional>
#include <string>
#include <variant>
#include <vector>

#include "base/types/strong_alias.h"
#include "tangent/browser/workspace/profile_key.h"

namespace tangent::workspace {

using SpaceId = base::StrongAlias<class SpaceIdTag, std::string>;
using ViewportId = base::StrongAlias<class ViewportIdTag, std::string>;
// Compatibility spelling for runtime state. Durable catalog DTOs use the
// distinct DurableProfileKey and must convert explicitly at hydration.
using ProfileKey = RuntimeProfileKey;
using HostHandle = base::StrongAlias<class HostHandleTag, uint64_t>;
using PeekHostHandle = base::StrongAlias<class PeekHostHandleTag, uint64_t>;
// Durable Tangent tab identity (lowercase TangentTabId uuid string). The
// state never resolves it against a live model; only presentation backends
// do.
using TabId = base::StrongAlias<class TabIdTag, std::string>;
using SavedId = base::StrongAlias<class SavedIdTag, std::string>;

// Immutable command target for a Chromium-owned live tab. The UUID is scoped
// by the exact runtime profile identity from the projection; command routing
// never reconstructs that profile from a viewport's current space.
struct TabTarget {
  ProfileKey profile_key;
  TabId tab_id;

  friend bool operator==(const TabTarget&, const TabTarget&) = default;
  friend auto operator<=>(const TabTarget&, const TabTarget&) = default;
};

// Immutable command target for a BookmarkModel row or folder. `space_id`
// pins the catalog binding that supplied the projection; a rebind or switch
// makes resolution fail instead of following ambient window state.
struct SavedTarget {
  ProfileKey profile_key;
  SpaceId space_id;
  SavedId saved_id;

  friend bool operator==(const SavedTarget&, const SavedTarget&) = default;
  friend auto operator<=>(const SavedTarget&, const SavedTarget&) = default;
};

// Where a durable row lands in a space tree: the folder it moves into (empty =
// the space root) and the sibling it lands in front of (nullopt = append). Both
// are identities, resolved by the bridge when the move runs. An index composed
// against the window's projection meant whatever row sat there at execution,
// which an intent held behind a profile rebind or an extension's bookmark write
// had already changed.
struct SavedRowPlacement {
  std::string folder_id;
  std::optional<std::string> before_saved_id;

  friend bool operator==(const SavedRowPlacement&,
                         const SavedRowPlacement&) = default;
};

// Each selected sidebar row carries its complete authority identity.
using SidebarTabTarget = std::variant<TabTarget, SavedTarget>;

// Peek identity is profile-scoped because favourite identity is
// profile-scoped. Space and viewport are deliberately absent: placement is
// derived from the ordinary display claims below.
struct ProfileScopedAnchor {
  ProfileKey profile_key;
  TabId anchor_tab_id;

  friend bool operator==(const ProfileScopedAnchor&,
                         const ProfileScopedAnchor&) = default;
  friend auto operator<=>(const ProfileScopedAnchor&,
                          const ProfileScopedAnchor&) = default;
};

enum class PeekPhase {
  kOpening,
  kLive,
};

// Every command and asynchronous completion carries this complete target.
// A source viewport is a UI-command fact, not part of logical Peek identity,
// so it is supplied separately by reducers which require it.
struct PeekTarget {
  ProfileKey profile_key;
  TabId anchor_tab_id;
  uint64_t generation = 0;
  TabId peek_tab_id;

  friend bool operator==(const PeekTarget&, const PeekTarget&) = default;
};

struct PeekRecord {
  ProfileScopedAnchor anchor;
  PeekPhase phase = PeekPhase::kOpening;
  uint64_t generation = 0;
  SavedId anchor_saved_id;
  TabId peek_tab_id;
  PeekHostHandle peek_host_incarnation{0};

  // The complete resource target this record names. Every caller that needs
  // one derives it here rather than re-listing the four fields in order --
  // that hand-construction appeared a dozen times and is exactly the shape
  // where a transposed anchor/peek id compiles and validates wrongly.
  PeekTarget target() const;

  friend bool operator==(const PeekRecord&, const PeekRecord&) = default;
};

inline PeekTarget PeekRecord::target() const {
  return PeekTarget{anchor.profile_key, anchor.anchor_tab_id, generation,
                    peek_tab_id};
}

struct PeekPlacement {
  ViewportId viewport_id;

  friend bool operator==(const PeekPlacement&, const PeekPlacement&) = default;
};

// Receipt state for the viewport's native presentation effect. kUnverified is
// an explicit fail-closed recovery state: logical claims are released, but a
// retired host must remain alive until a later checked presentation proves
// the old native attachment is gone.
enum class NativePresentationVerification {
  kVerified,
  kUnverified,
};

enum class Status {
  kOk,
  kInvalidArgument,
  kAlreadyExists,
  kNotFound,
  kProfileMismatch,
  kHostConflict,
  kClaimedByOtherViewport,
  kSpaceBusy,
  kStaleRequest,
  kInvalidStage,
  kProfileLoadFailed,
  kHostPreparationFailed,
  kPresentationFailed,
  kPersistenceFailed,
};

enum class SelectionStage {
  kLoadingProfile,
  kEnsuringHost,
  kReadyToAttach,
};

struct SelectionToken {
  ViewportId viewport_id;
  SpaceId target_space_id;
  uint64_t generation = 0;

  friend bool operator==(const SelectionToken&,
                         const SelectionToken&) = default;
};

struct PendingSelection {
  SelectionToken token;
  SelectionStage stage = SelectionStage::kLoadingProfile;

  friend bool operator==(const PendingSelection&,
                         const PendingSelection&) = default;
};

enum class SpaceLifetime {
  kDurable,
  kEphemeral,
};

struct SpaceRecord {
  SpaceId id;
  ProfileKey profile_key;
  std::string name;
  std::string icon;
  std::vector<std::string> theme_colors;
  double theme_grain = 0.0;
  int theme_appearance = 0;
  double theme_translucency = 0.0;
  std::optional<HostHandle> host;
  // Ephemeral spaces are owned by exactly one viewport. They are runtime
  // authority records, never persistence DTOs, and disappear atomically with
  // their owner.
  SpaceLifetime lifetime = SpaceLifetime::kDurable;
  std::optional<ViewportId> ephemeral_owner;

  friend bool operator==(const SpaceRecord&, const SpaceRecord&) = default;
};

// Persistence/bootstrap DTO for one catalog row. Host bindings are runtime
// effects and therefore never hydrate from disk.
struct SpaceSeed {
  SpaceId id;
  ProfileKey profile_key;
  std::string name;
  std::string icon;
  std::vector<std::string> theme_colors;
  double theme_grain = 0.0;
  int theme_appearance = 0;
  double theme_translucency = 0.0;

  friend bool operator==(const SpaceSeed&, const SpaceSeed&) = default;
};

// What a viewport presents. Tab ids are unique across hosts WITHIN the
// committed space's profile; the profile namespace is derived from that
// commitment rather than duplicated here. `is_favorite` records WHICH host kind
// the backend resolved it in (the favorites host or the committed space host).
// The state never resolves either — the flag exists so activation gating,
// refresh preference, and projections stay checkable without a live model: a
// favorite display does NOT require the tab to be in the committed space's
// host, and the space host's active tab must never follow it.
struct DisplayedTab {
  TabId tab_id;
  bool is_favorite = false;

  friend bool operator==(const DisplayedTab&, const DisplayedTab&) = default;
};

// A split presentation.
// The split FACT (which tabs are split, visual data) remains the host
// TabStripModel's; this record carries only the identity needed to project
// and claim it. All panes hold display claims — display exclusivity spans
// every pane Chromium considers visible together.
inline constexpr int kMaxSplitPanes = 4;

inline constexpr bool IsValidSplitPaneCount(size_t count) {
  return count >= 2 && count <= kMaxSplitPanes;
}

struct DisplayedSplit {
  // Opaque host-model split identity.
  TabId split_id;
  // Pane order = host visual order.
  std::vector<DisplayedTab> panes;
  // Index into panes.
  int active_pane = 0;

  friend bool operator==(const DisplayedSplit&,
                         const DisplayedSplit&) = default;
};

// What a viewport presents: a single tab, a split, or (as
// std::nullopt at the ViewportRecord field) Landing. "Active in another
// window" is not a presentation: it is derived from claims and memory by
// WorkspaceState::RemoteActiveTab, so it cannot outlive the claim it names.
using DisplayedPresentation = std::variant<DisplayedTab, DisplayedSplit>;

struct ViewportRecord {
  ViewportId id;
  // Set at registration from the owning Browser's OTR domain. This seals the
  // short interval before the viewport's one ephemeral space is committed,
  // so persistence never infers lifetime from a row that may not exist yet.
  bool sealed_ephemeral = false;
  std::optional<SpaceId> committed_space_id;
  // What this viewport presents: a per-viewport product fact, distinct from the
  // host TabStripModel's single active tab (which follows the FOCUSED viewport,
  // and only for non-favorite displays). std::nullopt = Landing. Valid only
  // while committed_space_id is set; every pane tab is displayed by at most one
  // viewport (a native contents view has one parent).
  std::optional<DisplayedPresentation> displayed;
  // Intent only. While showing favourites, remember the single ordinary
  // tab this viewport left in this space. Never a claim or a restore target.
  std::optional<TabId> peek_split_partner;
  void SetPresentation(std::optional<DisplayedPresentation> next);
  // Per-(viewport, space) last-displayed memory: what this viewport last
  // presented for each space, written on every displayed-tab change and
  // consulted at space-commit resolution BEFORE the host-active fallback, so
  // returning to a space shows what the user last viewed THERE. Values are
  // remembered intent, not claims: the backend re-validates
  // existence/unclaimed-ness at commit time. Keys always reference catalog
  // spaces (purged with the space).
  std::map<SpaceId, DisplayedTab> last_displayed_by_space;
  std::optional<PendingSelection> pending;
  bool focused = false;
  // Monotonic activation rank retained when app deactivation clears
  // `focused`. This is the WorkspaceState-owned "most recently focused"
  // product fact used by physical-proxy/current-window routing.
  uint64_t last_focus_rank = 0;
  NativePresentationVerification native_presentation_verification =
      NativePresentationVerification::kVerified;

  // The ACTIVE displayed tab: a Single's tab, or a Split's active pane.
  // Null at Landing. This is what host activation, refresh preference, and
  // memory semantics key on.
  const DisplayedTab* active_displayed_tab() const;
  // Every CLAIMED displayed tab: 1 entry for Single, 2 to 4 for Split, empty at
  // Landing.
  // EVERY claim derivation must iterate ALL panes — display exclusivity
  // spans every pane Chromium considers visible together.
  std::vector<const DisplayedTab*> all_displayed_tabs() const;

  friend bool operator==(const ViewportRecord&,
                         const ViewportRecord&) = default;
};

struct WorkspaceSnapshot {
  uint64_t revision = 0;
  std::vector<SpaceRecord> spaces;
  std::vector<ViewportRecord> viewports;
  std::vector<PeekRecord> peeks;
  // Derived at snapshot time from claims and memory, never stored: every
  // Landing viewport whose remembered tab for its committed space is now
  // displayed by another viewport (the bring-it-here overlay).
  std::map<ViewportId, DisplayedTab> remote_active;

  friend bool operator==(const WorkspaceSnapshot&,
                         const WorkspaceSnapshot&) = default;
};

// Exact JSON content accepted by the catalog persistence boundary. Runtime
// SpaceRecord/ViewportRecord fields cannot enter this type: a durable row is
// the existing bootstrap DTO, and viewport presentation reduces to the one
// active-space hint that actually reaches disk.
struct DurableCatalogContents {
  std::vector<SpaceSeed> spaces;
  std::optional<SpaceId> startup_active_space_id;

  friend bool operator==(const DurableCatalogContents&,
                         const DurableCatalogContents&) = default;
};

// Intent supplied by the reducer, never inferred from adjacent projections.
// A nonzero request identifies one pending delivery across async host work.
struct CatalogEdit {
  enum Kind { kSeed, kCreate, kUpdate, kMove, kRebind, kRemove, kInstall };
  Kind kind;
  SpaceId id;
  uint64_t request = 0;
  // A durable copy or explicit deletion authorizes retiring this exact folder.
  std::string retired_profile = {};
  std::string retired_folder = {};
};

struct DurableCatalogSnapshot {
  // Publication metadata used only for persistence receipts/retry ordering.
  // It is deliberately outside DurableCatalogContents equality.
  uint64_t source_revision = 0;
  DurableCatalogContents contents;
};

// Projects exact persisted content. When no viewport is focused, the previous
// valid startup hint is retained; if it no longer names a durable row, the
// first durable space is the deterministic fallback used by the loader.
DurableCatalogSnapshot ProjectDurableCatalogSnapshot(
    const WorkspaceSnapshot& snapshot,
    std::optional<SpaceId> previous_startup_active_space_id = std::nullopt);

struct BeginSelectionResult {
  Status status = Status::kInvalidArgument;
  std::optional<SelectionToken> token;
};

// Pure, browser-free authority for Tangent's space catalog, permanent host
// bindings, and per-viewport presentation selection. It deliberately contains
// no live tab collection, Profile, Browser, WebContents, NSView, extension, or
// GPUI object. See docs/tab-model.md.
class WorkspaceState {
 public:
  WorkspaceState();
  ~WorkspaceState();

  // One-shot startup hydration. The input order is the catalog/rail order;
  // validation completes before any row is installed, and success bumps the
  // revision exactly once even for an empty catalog.
  Status InitializeCatalog(std::vector<SpaceSeed> seeds);
  // `profile_exists` is an effect receipt from the profile adapter. A
  // nonempty directory key alone is never sufficient external validation.
  Status AddSpaceForTesting(SpaceSeed seed, bool profile_exists);
  // Convenience overload retained for browser-free tests and callers that do
  // not care about presentation metadata.
  Status AddSpaceForTesting(SpaceId space_id, ProfileKey profile_key);
  // A catalog row no viewport selects: an agent client's space. Validated like
  // CreateSpaceForViewport's seed; the host binds later, through
  // EnsureSpaceHost.
  Status CreateDetachedSpace(SpaceSeed seed, bool profile_exists);
  // Install a durable row on a candidate. A profile change must have already
  // gone through the host and saved-folder rebind transaction.
  Status InstallSpace(SpaceSeed seed, std::optional<SpaceId> before);
  // Final commit for the create-space coordinator operation. The catalog row
  // and viewport Landing commitment enter one revision or neither enters.
  Status CreateSpaceForViewport(SpaceSeed seed,
                                bool profile_exists,
                                const ViewportId& viewport_id,
                                std::optional<HostHandle> host);
  Status ValidateCreateSpaceForViewport(
      const SpaceSeed& seed,
      bool profile_exists,
      const ViewportId& viewport_id,
      std::optional<HostHandle> host) const;
  // Creates the sealed one-space world for an off-the-record viewport. This
  // is deliberately a separate gateway from durable catalog creation: no
  // SpaceSeed or persistence candidate is involved.
  Status CreateEphemeralSpaceForViewport(
      SpaceId space_id,
      ProfileKey profile_key,
      const ViewportId& viewport_id,
      HostHandle host,
      std::optional<DisplayedPresentation> displayed = std::nullopt);
  // Atomic catalog/presentation removal. `unverified_viewports` is the exact
  // checked-effect receipt set from the coordinator; those viewports commit
  // fail-closed Landing without falsely verifying native attachment.
  Status RemoveSpace(
      const SpaceId& space_id,
      const std::vector<ViewportId>& unverified_viewports = {});
  // Dry-run validation for the rebind transaction. The coordinator calls
  // this before releasing native presentations or retiring the old host.
  Status ValidateRebindSpaceProfile(const SpaceId& space_id,
                                    const ProfileKey& profile_key) const;
  // Atomic rebind commit used after the coordinator has obtained one checked
  // Landing presentation receipt for EVERY viewport that was showing or
  // targeting the Space. `affected_viewports` must be that complete exact set;
  // validation finishes before profile/host/presentation facts change.
  Status CommitRebindSpaceProfile(
      const SpaceId& space_id,
      ProfileKey profile_key,
      std::optional<HostHandle> host,
      const std::vector<ViewportId>& affected_viewports,
      const std::vector<ViewportId>& unverified_viewports);
  Status ValidateCommitRebindSpaceProfile(
      const SpaceId& space_id,
      const ProfileKey& profile_key,
      std::optional<HostHandle> host,
      const std::vector<ViewportId>& affected_viewports,
      const std::vector<ViewportId>& unverified_viewports = {}) const;
  Status RenameSpace(const SpaceId& space_id, std::string name);
  Status SetSpaceIcon(const SpaceId& space_id, std::string icon);

  // A space icon is either `phosphor:<name>` or a bare emoji selection. Any
  // other namespace is an unsupported durable shape.
  //
  // This is the ONE definition of that rule. WorkspaceState owns the icon
  // fact, so the rule lives with the fact and the durable parser in
  // spaces/space_registry.cc calls this rather than keeping its own copy.
  // Enforcing it only while persisting produced kPersistenceFailed for a
  // value the in-memory authority had already accepted -- effect before
  // validation, and a bad icon blocking every later catalog write.
  static bool IsCanonicalSpaceIcon(std::string_view icon);
  static constexpr size_t kMaxSpaceIconBytes = 1024;

  // The same holds for a space's name and theme, and for what a new space must
  // carry. The create gesture, the coordinator, every state mutation and the
  // durable parser call these; four copies had drifted. A rename had no length
  // limit while the parser refused names over 1 KiB, and create never checked
  // the icon namespace: either committed and persisted bytes that made the
  // whole catalog unreadable on the next launch. The name limit is the parser's
  // long-standing 1 KiB, so no catalog that reads today stops reading.
  static constexpr size_t kMaxSpaceNameBytes = 1024;
  static constexpr size_t kMaxThemeColors = 3;
  static bool IsValidSpaceName(std::string_view name);
  // `#rrggbb`, lower-case hex.
  static bool IsCanonicalThemeColor(std::string_view color);
  static bool IsValidSpaceTheme(const std::vector<std::string>& colors,
                                double grain,
                                int appearance,
                                double translucency);
  // A new durable space: ids, a valid name, a non-empty canonical icon and a
  // valid theme with at least one color.
  static bool IsValidNewSpace(const SpaceSeed& seed);
  Status SetSpaceTheme(const SpaceId& space_id,
                       std::vector<std::string> colors,
                       double grain,
                       int appearance,
                       double translucency);
  Status ReorderSpace(const SpaceId& space_id, size_t to_index);
  // Moves a durable space in front of the durable space `before`, or behind
  // every durable space when it is null. The anchor is an identity, resolved
  // here: one that has vanished refuses the move (kNotFound) rather than
  // landing the space somewhere the user never pointed.
  Status ReorderSpaceBefore(const SpaceId& space_id,
                            const std::optional<SpaceId>& before);
  // The anchor that moves `space_id` one place along the durable spaces;
  // nullopt when it is already at that end (or is not a durable space).
  struct SpaceMoveAnchor {
    std::optional<SpaceId> before;
  };
  std::optional<SpaceMoveAnchor> SpaceMoveLeftAnchor(
      const SpaceId& space_id) const;
  std::optional<SpaceMoveAnchor> SpaceMoveRightAnchor(
      const SpaceId& space_id) const;

  Status BindHost(const SpaceId& space_id,
                  const ProfileKey& profile_key,
                  HostHandle host);
  // A host may disappear while its space remains committed. Consumers derive
  // that the space is temporarily hostless and fail tab/page routing closed.
  // `expected_host` makes delayed close notifications incarnation-safe.
  Status UnbindHost(const SpaceId& space_id, HostHandle expected_host);

  Status RegisterViewport(ViewportId viewport_id,
                          bool sealed_ephemeral = false);
  // Removes the viewport and, in the same revision, its owned ephemeral
  // space. The returned host lets the coordinator retire only the incidental
  // physical registry entry after the authority commit.
  Status UnregisterViewport(const ViewportId& viewport_id,
                            std::optional<HostHandle>* retired_ephemeral_host =
                                nullptr);
  Status SetFocusedViewport(const ViewportId& viewport_id);
  // Clears focus only when `expected_viewport_id` is still the focused
  // viewport. A delayed deactivation from an older OS activation therefore
  // cannot clear a newer holder.
  Status ClearFocusedViewport(const ViewportId& expected_viewport_id);

  // The Single/Landing setter: sets (or clears) the viewport's displayed
  // presentation to a single tab (wrapped into DisplayedPresentation) or to
  // Landing. Validated: the viewport must be registered, a non-null tab
  // requires a committed space, and a tab displayed by another viewport —
  // counting ALL panes of every other viewport — is rejected with
  // kClaimedByOtherViewport (that status means the tab is claimed; spaces are
  // never exclusively claimed). Setting the current value is an Ok no-op
  // without a revision bump. A successful non-null set also records the value
  // in the viewport's per-space last-displayed memory for the committed space;
  // a clear erases that space's memory entry (the presentation fell back to
  // Landing, so there is nothing to return to).
  Status SetDisplayedTab(const ViewportId& viewport_id,
                         std::optional<DisplayedTab> displayed);


  // Unified validate-then-mutate entry for checked native replacement
  // results. Accepts Landing (null), Single, or Split. Validation of the complete
  // value and every foreign claim finishes before any record is changed.
  Status SetDisplayedPresentation(
      const ViewportId& viewport_id,
      std::optional<DisplayedPresentation> presentation);

  // Native rollback degradation: clear the viewport's attachment/claims to
  // Landing while preserving per-space remembered intent for a later retry.
  Status DegradePresentationToLanding(
      const ViewportId& viewport_id,
      bool native_verified = false);

  // Atomically transfers an existing claim from `loser_viewport_id` to
  // `winner_viewport_id`. `winner_presentation` is the checked backend's
  // resolved Single/Split result and must contain `selected_tab`; when the
  // loser displays a Split it must be that same whole split. The winner gets
  // the claim(s), the loser becomes verified Landing, both records change in
  // one revision, and the loser's per-space memory is untouched — which is
  // exactly what RemoteActiveTab derives the loser's overlay from.
  Status TransferDisplayedPresentation(
      const ViewportId& winner_viewport_id,
      const ViewportId& loser_viewport_id,
      const DisplayedTab& selected_tab,
      DisplayedPresentation winner_presentation);

  // The viewport's remembered last-displayed tab for `space_id`, or null.
  // Remembered intent only — consumers must re-validate against the live
  // backend before presenting it.
  const DisplayedTab* LastDisplayedForSpace(const ViewportId& viewport_id,
                                            const SpaceId& space_id) const;

  BeginSelectionResult BeginSelection(const ViewportId& viewport_id,
                                      const SpaceId& target_space_id);
  Status AdvanceSelection(const SelectionToken& token,
                          SelectionStage next_stage);
  // Commits the selected space AND the checked backend's complete
  // presentation in one revision. Token/stage, presentation integrity, and
  // claim availability are all validated before mutation; rejection leaves
  // the full state byte-for-value unchanged.
  Status CommitSelectionWithPresentation(
      const SelectionToken& token,
      std::optional<DisplayedPresentation> presentation);
  Status FailSelection(const SelectionToken& token);

  const SpaceRecord* FindSpace(const SpaceId& space_id) const;
  const ViewportRecord* FindViewport(const ViewportId& viewport_id) const;
  const SpaceRecord* CommittedSpace(const ViewportId& viewport_id) const;

  // Returns the viewport displaying `tab_id` in `profile_key` — scanning ALL
  // panes of only that profile's committed viewports — or null. This derived
  // scan is the exclusive presentation claim (a profile-scoped tab renders in
  // at most one viewport); there is intentionally no reverse lease table. Equal
  // durable UUIDs in other profiles are distinct runtime identities. Spaces
  // themselves are NOT exclusively claimed: any number of viewports may commit
  // the same space.
  const ViewportRecord* DisplayingViewport(const ProfileKey& profile_key,
                                           const TabId& tab_id) const;
  // The other viewport `viewport_id` can take `tab_id` from by a claim
  // transfer: it displays the tab from a host `viewport_id` also presents from
  // (the same space's host, or the profile's favorites host). Null when no
  // viewport displays it, `viewport_id` itself does, or the claimant shows a
  // space tab of another space. The one predicate for both the transfer and the
  // overlay that offers it.
  const ViewportRecord* ClaimTransferSource(const ViewportId& viewport_id,
                                            const ProfileKey& profile_key,
                                            const TabId& tab_id) const;
  // "Active in another window": the tab a Landing viewport last displayed
  // for its committed space, while ClaimTransferSource names a viewport it
  // could be taken from. Derived on every read, so no reducer has to clear
  // it when the claimant moves on. Null otherwise.
  const DisplayedTab* RemoteActiveTab(const ViewportId& viewport_id) const;

  // Peek's sole logical mutation gateway. Physical host/native effects are
  // performed and verified by the coordinator before these reducers commit.
  Status InstallOpeningPeek(PeekRecord record);
  Status CommitPeekLive(const PeekTarget& target);
  Status ErasePeek(const PeekTarget& target);
  Status ErasePeeksForProfile(const ProfileKey& profile_key,
                              std::vector<PeekRecord>* erased = nullptr);
  Status CommitPromotedPeek(const ViewportId& source_viewport_id,
                            const PeekTarget& target,
                            std::optional<HostHandle> prepared_host =
                                std::nullopt);
  const PeekRecord* FindPeek(const ProfileScopedAnchor& anchor) const;
  const PeekRecord* FindPeek(const PeekTarget& target) const;
  // Whether `tab_id` is the page of a logical Peek in `profile_key`, in any
  // phase and whether placed or parked.
  bool IsPeekTab(const ProfileKey& profile_key, const TabId& tab_id) const;
  std::optional<PeekPlacement> PlacementForPeek(
      const ProfileScopedAnchor& anchor) const;
  // The Live Peek placed in `viewport_id`: the Peek keyed to the favourite
  // that viewport displays as a Single, when PlacementForPeek names this
  // viewport. Its inverse, from the viewport's side; null while Opening.
  const PeekRecord* LivePeekPlacedIn(const ViewportId& viewport_id) const;

  WorkspaceSnapshot Snapshot() const;
  bool CheckInvariants(std::string* error) const;

  uint64_t revision() const { return revision_; }

 private:
  // Transaction candidates are available only to the serialized coordinator;
  // consumers cannot fork a second mutable workspace authority.
  friend class WorkspaceCoordinator;
  WorkspaceState(const WorkspaceState&);
  WorkspaceState& operator=(const WorkspaceState&);
  WorkspaceState(WorkspaceState&&);
  WorkspaceState& operator=(WorkspaceState&&);

  bool TokenIsCurrent(const SelectionToken& token) const;
  Status ValidateDisplayedPresentation(
      const ViewportId& viewport_id,
      const std::optional<SpaceId>& committed_space_id,
      const std::optional<DisplayedPresentation>& presentation) const;
  void BumpRevision();

  std::map<SpaceId, SpaceRecord> spaces_;
  // Sole catalog-order authority. `spaces_` is keyed only for lookup; map
  // iteration order must never leak into a WorkspaceSnapshot.
  std::vector<SpaceId> space_order_;
  std::map<ViewportId, ViewportRecord> viewports_;
  std::map<ProfileScopedAnchor, PeekRecord> peeks_;
  std::map<HostHandle, SpaceId> space_by_host_;
  uint64_t next_generation_ = 0;
  uint64_t next_focus_rank_ = 0;
  uint64_t revision_ = 0;
  bool catalog_initialized_ = false;
};

}  // namespace tangent::workspace

#endif  // TANGENT_BROWSER_WORKSPACE_WORKSPACE_STATE_H_
