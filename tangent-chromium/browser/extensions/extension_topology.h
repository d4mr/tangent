// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_EXTENSIONS_EXTENSION_TOPOLOGY_H_
#define TANGENT_BROWSER_EXTENSIONS_EXTENSION_TOPOLOGY_H_

#include <cstddef>
#include <compare>
#include <cstdint>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <vector>

#include "base/functional/callback.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/scoped_multi_source_observation.h"
#include "base/sequence_checker.h"
#include "base/types/strong_alias.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile_observer.h"

class Profile;

namespace base {
template <typename T>
class NoDestructor;
}

namespace content {
class WebContents;
}

namespace tangent {

// Extension-facing IDs are process-lifetime identities. They deliberately do
// not reuse the physical Browser/TabStripModel SessionIDs of internal space
// hosts. Persistent workspace identity remains TangentTabUuid/SpaceUuid.
using LogicalWindowId = base::StrongAlias<class LogicalWindowIdTag, int32_t>;
using ExtensionTabId = base::StrongAlias<class ExtensionTabIdTag, int32_t>;
using TangentTabUuid = base::StrongAlias<class TangentTabUuidTag, base::Uuid>;
using SpaceUuid = base::StrongAlias<class SpaceUuidTag, base::Uuid>;

// The logical extension window IS the space (docs/tab-model.md,
// docs/extension-model.md): one logical window per space, under the space's
// profile, whose tabs/order/active project from the space host's TabStripModel.
// `focused` is true iff any viewport committed to the space is OS-focused; at
// most one logical window is focused process-wide.
struct LogicalWindowSnapshot {
  LogicalWindowId id{0};
  SpaceUuid space_id{base::Uuid()};
  base::WeakPtr<Profile> profile;
  bool focused = false;
  std::vector<ExtensionTabId> tabs;
  std::optional<ExtensionTabId> active_tab;
};

// A tab has exactly one windowId — its space — which changes only on an
// explicit cross-space move. Focus never moves tabs between logical windows.
struct LogicalTabSnapshot {
  TangentTabUuid tangent_tab_id{base::Uuid()};
  ExtensionTabId extension_tab_id{0};
  LogicalWindowId window_id{0};
  SpaceUuid space_id{base::Uuid()};
  base::WeakPtr<Profile> profile;
  base::WeakPtr<content::WebContents> contents;
  size_t index = 0;
  bool active = false;
  bool highlighted = false;
  bool pinned = false;
  bool is_favorite = false;
  std::optional<int32_t> group_id;
  std::optional<int32_t> split_id;
  std::optional<ExtensionTabId> opener_tab_id;
};

enum class LogicalTabChange {
  kHighlighted,
  kPinned,
  kGroup,
  kSplit,
  kOpener,
};

enum class LogicalWindowChange {
  kFocused,
};

struct ExtensionTopologyEvent {
  enum class Kind {
    kWindowCreated,
    kWindowRemoved,
    kWindowPresentationChanged,
    kTabCreated,
    kTabRemoved,
    kTabDetached,
    kTabAttached,
    kTabMoved,
    kTabActivated,
    kTabUpdated,
  };

  Kind kind = Kind::kTabUpdated;
  std::optional<LogicalWindowSnapshot> window;
  std::optional<LogicalTabSnapshot> tab;
  std::optional<LogicalWindowId> previous_window_id;
  std::optional<size_t> previous_index;
  bool window_closing = false;
  std::vector<LogicalWindowChange> window_changes;
  std::vector<LogicalTabChange> tab_changes;
};

// Process-wide, UI-sequence READ-ONLY projection plus stable extension-integer
// ID index over the workspace authorities (docs/tab-model.md;
// docs/extension-model.md). Window = Space: one TabStripModel ↔ one logical
// window; there is no per-viewport window and no rehoming rule.
//
// Stored state is exactly:
//   - the extension-integer-ID index ((profile key, TangentTabId UUID) <->
//     extension tab id, keyed also by WebContents), and per-space logical
//     window ids;
//   - an emit-diff cache of the last EMITTED projection, used only to compute
//     event batches.
//
// Logical membership, order, selection, pinning, groups, splits, and openers
// are never stored here. Every query derives them on demand through the
// installed ProjectionSource: space -> live space host (TangentWorkspaceService)
// -> host TabStripModel. There is no mutation API; mutating extension calls
// command the authoritative host model and the committed-host observer
// re-derives and diffs.
class ExtensionTopology : public ProfileObserver {
 public:
  using EventBatch = std::vector<ExtensionTopologyEvent>;
  using EventSink = base::RepeatingCallback<void(EventBatch)>;

  // Per-tab facts read straight off the space host's TabStripModel by the
  // projection source. Transient call input; never stored.
  struct DerivedTabFacts {
    raw_ptr<content::WebContents> contents = nullptr;
    bool pinned = false;
    bool highlighted = false;
    bool is_favorite = false;
    std::optional<int32_t> group_id;
    std::optional<int32_t> split_id;
    raw_ptr<content::WebContents> opener_contents = nullptr;
  };

  // One SPACE's derived logical window under that space's profile. Absent
  // when the space has no live host. `tabs`/`active_index` are the host
  // model's order and active tab, except that a displayed FAVORITE instance
  // is appended LAST with active_index = it (the production source resolves
  // it from the focused-most committed viewport displaying one). `focused`
  // is true iff any viewport committed to the space is OS-focused.
  struct DerivedWindowState {
    DerivedWindowState();
    DerivedWindowState(const DerivedWindowState&);
    DerivedWindowState& operator=(const DerivedWindowState&);
    ~DerivedWindowState();

    raw_ptr<Profile> profile = nullptr;
    bool focused = false;
    std::optional<size_t> active_index;
    std::vector<DerivedTabFacts> tabs;
  };

  // Pull seam to the workspace authorities. Production (installed by
  // TangentExtensionApi) enumerates the live space hosts via
  // TangentWorkspaceService and reads each host TabStripModel; tests install
  // a deterministic fake. The topology never retains what this returns
  // beyond the emit-diff cache below.
  class ProjectionSource {
   public:
    virtual ~ProjectionSource() = default;
    virtual std::vector<SpaceUuid> Spaces() = 0;
    virtual std::optional<DerivedWindowState> Derive(
        const SpaceUuid& space_id) = 0;
    // The space whose live host holds `contents` in its tab strip now, so
    // that Derive of this space lists it. Nullopt means unknown, never "in no
    // space": the caller searches every space.
    virtual std::optional<SpaceUuid> HostSpaceOf(
        content::WebContents* contents);
  };

  static ExtensionTopology* GetInstance();

  void SetEventSink(EventSink sink);
  void SetProjectionSource(ProjectionSource* source);

  // Derives every live space's projection from the source, diffs it against
  // the last emitted projection, overwrites the emit-diff cache wholesale,
  // and emits one logical event batch. Called from the presentation-commit
  // seam and from the committed-host TabStripModel observer. A space that
  // stopped enumerating (host retired) has its window removal emitted here;
  // viewport unmount does NOT retire a window — the space and its host
  // outlive any viewport.
  void EmitDiffs();

  // Nestable transaction barrier for projection effects. While suppressed,
  // EmitDiffs records only that the authoritative projection changed. The
  // outermost End re-derives once against the last-emitted cache, so
  // observers receive the transaction's net diff (and a fully rolled-back
  // transaction emits nothing).
  void BeginEmitSuppression();
  void EndEmitSuppression();

  // Queries — derived on demand. They may lazily allocate stable IDs into the
  // index for newly observed tabs/windows but never emit events and never
  // store derived facts.
  std::optional<LogicalWindowSnapshot> WindowById(LogicalWindowId window_id);
  std::optional<LogicalWindowSnapshot> WindowForSpaceAndProfile(
      const SpaceUuid& space_id,
      Profile* profile);
  // The ID of that window if it has one, without deriving the space. Only for
  // a caller that knows `space_id` has a live host under `profile`.
  std::optional<LogicalWindowId> IndexedWindowId(const SpaceUuid& space_id,
                                                 Profile* profile) const;
  std::vector<LogicalWindowSnapshot> WindowsForProfile(Profile* profile);
  std::optional<LogicalTabSnapshot> TabByUuid(Profile* profile,
                                              const TangentTabUuid& tab_id);
  std::optional<LogicalTabSnapshot> TabByExtensionId(ExtensionTabId tab_id);
  // Read only existing integer IDs for a caller-verified space member.
  struct IndexedIds {
    ExtensionTabId tab;
    LogicalWindowId window;
  };
  std::optional<IndexedIds> LookupIndexedIds(content::WebContents* contents,
                                             const SpaceUuid& space) const;
  std::optional<LogicalTabSnapshot> TabForContents(
      content::WebContents* contents);
  // The integer IDs of TabForContents, and the page of TabByExtensionId.
  // Extension code asks for these several times per loaded frame. For a tab in
  // a live space host they come from the index and derive no space.
  std::optional<IndexedIds> IdsForContents(content::WebContents* contents);
  content::WebContents* ContentsForTab(ExtensionTabId tab_id);
  std::vector<LogicalTabSnapshot> TabsForWindow(LogicalWindowId window_id);

 private:
  friend class base::NoDestructor<ExtensionTopology>;
  // Unit tests own a fresh topology per test instead of resetting the
  // process singleton; production has no reset path.
  friend class ExtensionTopologyTestAccess;

  // Runtime extension identity. The durable UUID remains profile-scoped, so
  // no process-global projection/index may use it without this namespace.
  struct ProfileScopedTabId {
    std::string profile_key;
    TangentTabUuid tab_id{base::Uuid()};

    friend bool operator==(const ProfileScopedTabId&,
                           const ProfileScopedTabId&) = default;
    friend auto operator<=>(const ProfileScopedTabId&,
                            const ProfileScopedTabId&) = default;
  };

  class TabLifetimeObserver;

  // ID-index records: durable identity only — no membership, order,
  // selection, or per-tab facts.
  struct TabIndexRecord {
    ExtensionTabId extension_tab_id{0};
    base::WeakPtr<content::WebContents> contents;
    uintptr_t contents_key = 0;
    base::WeakPtr<Profile> profile;
  };
  struct WindowIndexRecord {
    LogicalWindowId id{0};
    // The profile the id was allocated for. A space rebound to a different
    // profile gets a fresh logical window id, so no profile's event stream
    // ever observes one id spanning two profiles.
    base::WeakPtr<Profile> profile;
  };

  // EMIT-DIFF CACHE ONLY. The last projection emitted to the event sink,
  // kept solely to compute the next event diff. It is NOT an authority: no
  // mutation API writes it, and it is overwritten wholesale from derivation
  // on every emit (or erased by the retirement paths).
  struct EmittedProjectionCache {
    EmittedProjectionCache();
    EmittedProjectionCache(const EmittedProjectionCache&);
    EmittedProjectionCache& operator=(const EmittedProjectionCache&);
    ~EmittedProjectionCache();

    LogicalWindowSnapshot window;
    std::vector<LogicalTabSnapshot> tabs;
  };

  ExtensionTopology();
  ~ExtensionTopology() override;

  // Derives one space's projection through the source and maps it through
  // the ID index (allocating ids for newly observed windows/tabs).
  std::optional<EmittedProjectionCache> ProjectSpace(const SpaceUuid& space_id);
  std::optional<LogicalTabSnapshot> TabByKey(
      const ProfileScopedTabId& tab_id);
  TabIndexRecord& EnsureTabIndexed(const ProfileScopedTabId& tab_id,
                                   content::WebContents* contents,
                                   Profile* profile);
  void EraseTabIndexEntry(const ProfileScopedTabId& tab_id);

  EventBatch DiffProjections(
      const std::map<LogicalWindowId, EmittedProjectionCache>& previous,
      const std::map<LogicalWindowId, EmittedProjectionCache>& current);
  static void AppendRetirementEvents(const EmittedProjectionCache& projection,
                                     EventBatch& batch);
  void FlushBatch(EventBatch batch);

  void ReconcileLifetimeObservers();
  // The logical tab's contents is being replaced by a discard. Re-keys the
  // index and emits nothing.
  void OnTabContentsReplaced(const ProfileScopedTabId& tab_id,
                             content::WebContents* old_contents,
                             content::WebContents* new_contents);
  void OnTabWebContentsDestroyed(ProfileScopedTabId tab_id);
  void RemoveFinishedTabLifetimeObserver(ProfileScopedTabId tab_id);

  // ProfileObserver:
  void OnProfileWillBeDestroyed(Profile* profile) override;

  raw_ptr<ProjectionSource> source_ = nullptr;
  EventSink event_sink_;

  // The extension-integer-ID index.
  std::map<ProfileScopedTabId, TabIndexRecord> tab_index_;
  std::map<ExtensionTabId, ProfileScopedTabId> tab_by_extension_id_;
  std::map<uintptr_t, ProfileScopedTabId> tab_by_contents_;
  // Per-space logical window ids. Stable for the space host's lifetime; a
  // profile rebind (which retires and recreates the host) allocates fresh.
  std::map<SpaceUuid, WindowIndexRecord> window_index_;

  // See EmittedProjectionCache: diff input only, never an authority.
  std::map<LogicalWindowId, EmittedProjectionCache> emit_diff_cache_;
  size_t emit_suppression_depth_ = 0;
  bool emit_dirty_ = false;

  // Lifetime is observation, not periodic cleanup: WebContents destruction
  // retires an index entry synchronously, and a scoped profile observation
  // retires a profile's ids and cached windows before its keyed services
  // shut down.
  std::map<ProfileScopedTabId, std::unique_ptr<TabLifetimeObserver>>
      tab_lifetime_observers_;
  base::ScopedMultiSourceObservation<Profile, ProfileObserver>
      profile_observations_{this};

  SEQUENCE_CHECKER(sequence_checker_);
  base::WeakPtrFactory<ExtensionTopology> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_EXTENSIONS_EXTENSION_TOPOLOGY_H_
