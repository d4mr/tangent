// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SPACES_SPACE_TAB_REGISTRY_H_
#define TANGENT_BROWSER_SPACES_SPACE_TAB_REGISTRY_H_

#include <cstdint>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "base/uuid.h"

class BrowserWindowInterface;
class Profile;

namespace content {
class WebContents;
}  // namespace content

namespace tangent {

// One tab in a space's ordered list. `session_id` is the SessionTabHelper id —
// stable across cross-window moves, so an entry's slot survives ownership
// changes (Detach/Append). `pinned` mirrors the TabStripModel pin state
// (refreshed by Reconcile). A valid `saved_guid` marks an entry as the
// materialization of a saved tab; such entries render as loaded saved rows and
// are excluded from the Today serialization + the Cmd+1..9 partition. Stamped
// by HandleTabSaveRequested / MaterializeOrActivateSavedTab; also what routes
// Cmd+W on a persistent tab to the unload path instead of a close.
struct SpaceTabEntry {
  // Durable identity. `session_id` is only the current process binding and may
  // be zero while this record is restored headlessly at startup.
  base::Uuid tab_id;
  int32_t session_id = 0;
  bool pinned = false;
  base::Uuid saved_guid;
};

// A fifth tab lifecycle state: ARCHIVED. A value snapshot of a closed-but-
// recoverable tab (url / title / favicon). Unlike SpaceTabEntry it has NO live
// WebContents and NO session id: it lives in a free-floating per-space list
// that Reconcile never touches (archived tabs are dead by definition, so there
// is nothing to sweep). Session-scoped — lost on restart — and capped to the
// newest N per space so a deleted space cannot leak favicon bytes unbounded.
struct ArchivedTab {
  std::string url;
  std::string title;
  std::vector<uint8_t> favicon_png;  // snapshot; may be empty
};

// One side-by-side split occupying two registry entries. The pane identities
// are durable Tangent tab UUIDs. Runtime SessionTabHelper ids are deliberately
// excluded: they are regenerated after restart and therefore cannot identify
// a persisted collection. `ratio` mirrors SplitTabVisualData::split_ratio();
// active = which pane owns the URL bar (0 = primary, 1 = secondary).
struct SpaceSplit {
  base::Uuid primary;
  base::Uuid secondary;
  double ratio = 0.5;
  uint8_t active = 0;
};

// An entry resolved to its live host: the window + model index that currently
// owns the WebContents. Order matches the registry's entry order.
struct ResolvedTab {
  base::Uuid tab_id;
  int32_t session_id = 0;
  bool pinned = false;
  raw_ptr<BrowserWindowInterface> window = nullptr;
  int model_index = -1;
  raw_ptr<content::WebContents> contents = nullptr;
};

// The single source of truth for the ORDER of ONE SPACE's tabs. Keyed per
// space (user model: a profile is only the isolation layer; one profile can
// back many spaces, and those spaces PARTITION the profile's tabs).
// TabStripModel order is irrelevant to display; only this registry decides
// what the GPUI sidebar shows and in what order.
//
// Invariants:
//   - ORDER lives only here. Ownership moves NEVER touch order.
//   - New tabs are assigned to their hosting window's ACTIVE space
//     (ReconcileProfile discovers them). Reorder drops call MoveToIndex.
class SpaceTabRegistry {
 public:
  // Lazily creates + owns one registry per space id (process-lifetime).
  static SpaceTabRegistry* ForSpace(const std::string& space_id);

  // How ReconcileProfile asks which space a window is showing (installed by
  // TangentBrowserView at startup; avoids a spaces/ -> ui/views dependency).
  using WindowSpaceResolver = std::string (*)(BrowserWindowInterface*);
  static void SetWindowSpaceResolver(WindowSpaceResolver resolver);

  // Reconcile every space registry of `profile` against reality in one
  // sweep: prune dead ids (keeping saved-tab placeholders), refresh pinned
  // flags, and assign newly discovered live tabs to their hosting window's
  // active space. Called from SyncTabsToGpui and the tab-strip observers.
  static void ReconcileProfile(Profile* profile);

  // Infrastructure tab marker. A hidden home browser is created with one
  // blank placeholder tab that exists only so the widget/NSView realizes;
  // it is Tangent plumbing, not user state, and must never be swept into a
  // space partition (it used to appear as a ghost row in the displayed
  // foreign space). The marker is WebContents user data (owned + destroyed
  // by the contents), set where the placeholder is created
  // (TransplantController::ResolveOrCreateHiddenBrowser); SweepLiveTabs
  // skips marked contents so neither ReconcileProfile nor ResolveAll ever
  // sees them.
  static void MarkInfrastructure(content::WebContents* contents);
  static bool IsInfrastructure(content::WebContents* contents);

  SpaceTabRegistry();
  ~SpaceTabRegistry();
  SpaceTabRegistry(const SpaceTabRegistry&) = delete;
  SpaceTabRegistry& operator=(const SpaceTabRegistry&) = delete;

  const std::vector<SpaceTabEntry>& entries() const { return entries_; }
  const std::vector<SpaceSplit>& splits() const { return splits_; }
  const std::vector<ArchivedTab>& archived() const { return archived_; }

  // Mutations — the ONLY places order changes (plus ReconcileProfile's
  // prune/append).
  void MoveToIndex(int32_t session_id, size_t index);  // reorder drop
  void SetPinned(int32_t session_id, bool pinned);
  void SetSavedGuid(int32_t session_id, const base::Uuid& guid);
  // Removes an entry. ALSO dissolves any split that entry was part of (mirror
  // of how a removed tab is pruned).
  void Remove(int32_t session_id);

  // Removes a durable entry immediately before its WebContents is destroyed,
  // returning both the entry and its logical space index. This is the close
  // journal's atomic handoff: once it succeeds the tab exists in exactly one
  // logical collection (closed entries), even while TabStripModel is still
  // finishing its physical removal. No workspace notification is emitted;
  // the journal persists the combined mutation.
  std::optional<std::pair<SpaceTabEntry, size_t>> ExtractForClose(
      const base::Uuid& tab_id);

  // Reinstalls a journaled tab at its original logical position. Any
  // observer-driven provisional assignment of the same UUID is removed from
  // every other same-profile partition in the same task, before the target
  // insertion becomes visible. Runtime ownership and logical order remain
  // independent, so the physical model index is deliberately not accepted.
  static void RestoreEntry(const std::string& profile_key,
                           const std::string& target_space_id,
                           SpaceTabEntry entry,
                           size_t index);

  // Drops the whole live partition (entries + splits) of this space. Used by
  // the profile-deletion rebind (docs/cross-profile-spaces.md rule 4): the
  // session ids belonged to the deleted profile's tabs and are meaningless
  // under the space's new profile. Archived snapshots are value records
  // (url/title/favicon) and survive — reopening one simply loads the URL in
  // the space's new profile.
  void ResetPartition();

  // Installs a complete durable partition before reconciliation. Used only by
  // shadow/custom session restoration; ordinary UI mutations go through the
  // focused methods above. The replacement is atomic from observer/event
  // perspective and contains no runtime-identity inference.
  void ReplacePartitionForRestore(std::vector<SpaceTabEntry> entries,
                                  std::vector<SpaceSplit> splits,
                                  std::vector<ArchivedTab> archived);

  // Split View (Phase 1). A SpaceSplit is the display / session record of a
  // native MultiContentsView split. `any_member_session_id` may be either pane.
  void AddSplit(int32_t primary, int32_t secondary);  // no-op if either split
  void SetSplitRatio(int32_t any_member_session_id, double ratio);
  void SetSplitActive(int32_t any_member_session_id, uint8_t active);
  void RemoveSplit(int32_t any_member_session_id);
  // Stable non-zero group id per split (index_in_splits_ + 1); 0 if not in any
  // split. Stamped onto FFITabInfo.split_group so the sidebar draws the pair.
  uint32_t SplitGroupForSession(int32_t session_id) const;
  bool IsInSplit(int32_t session_id) const;

  // Stable-identity forms used by persistence, restoration, and the future
  // workspace reducer. Session-id methods above are compatibility adapters for
  // existing Chromium command call sites only.
  void AddSplitById(const base::Uuid& primary, const base::Uuid& secondary);
  void SetSplitRatioById(const base::Uuid& any_member, double ratio);
  void SetSplitActiveById(const base::Uuid& any_member, uint8_t active);
  void RemoveSplitById(const base::Uuid& any_member);
  uint32_t SplitGroupForTab(const base::Uuid& tab_id) const;
  bool IsTabInSplit(const base::Uuid& tab_id) const;

  void Archive(ArchivedTab tab);
  void RemoveArchived(size_t index);

  // Returns the session id of the entry that currently MATERIALIZES
  // `saved_guid` (the live tab a saved row is loaded into), or -1 when no entry
  // maps to it. Callers check liveness separately: an unloaded saved row keeps
  // its placeholder entry with a dead session id.
  int32_t SessionIdForSavedGuid(const base::Uuid& saved_guid) const;

  // Ordered resolution of every non-saved entry to its live host, shared by the
  // Today serialization and Cmd+1..9. Entries that do not map to a live tab are
  // skipped (defensive; Reconcile normally prunes them first).
  std::vector<ResolvedTab> ResolveAll(Profile* profile) const;

 private:
  const SpaceTabEntry* FindBySessionId(int32_t session_id) const;

  std::vector<SpaceTabEntry> entries_;
  std::vector<SpaceSplit> splits_;
  std::vector<ArchivedTab> archived_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_SPACES_SPACE_TAB_REGISTRY_H_
