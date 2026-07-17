// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_EXTENSIONS_EXTENSION_TOPOLOGY_H_
#define TANGENT_BROWSER_EXTENSIONS_EXTENSION_TOPOLOGY_H_

#include <cstddef>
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
// hosts. Persistent workspace identity remains TangentTabUuid/ViewportId.
using LogicalWindowId = base::StrongAlias<class LogicalWindowIdTag, int32_t>;
using ExtensionTabId = base::StrongAlias<class ExtensionTabIdTag, int32_t>;
using ViewportId = base::StrongAlias<class ViewportIdTag, base::Uuid>;
using TangentTabUuid = base::StrongAlias<class TangentTabUuidTag, base::Uuid>;
using SpaceUuid = base::StrongAlias<class SpaceUuidTag, base::Uuid>;

struct LogicalWindowSnapshot {
  LogicalWindowId id{0};
  ViewportId viewport_id{base::Uuid()};
  base::WeakPtr<Profile> profile;
  bool mounted = false;
  bool focused = false;
  std::vector<ExtensionTabId> tabs;
  std::optional<ExtensionTabId> active_tab;
};

struct LogicalTabSnapshot {
  TangentTabUuid tangent_tab_id{base::Uuid()};
  ExtensionTabId extension_tab_id{0};
  LogicalWindowId window_id{0};
  ViewportId viewport_id{base::Uuid()};
  SpaceUuid space_id{base::Uuid()};
  base::WeakPtr<Profile> profile;
  base::WeakPtr<content::WebContents> contents;
  size_t index = 0;
  bool active = false;
  bool highlighted = false;
  bool pinned = false;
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
  kMounted,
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
// ID index over the workspace authorities.
//
// Stored state is exactly:
//   - the extension-integer-ID index (TangentTabId UUID <-> extension tab id,
//     keyed also by WebContents), and per-viewport logical window ids;
//   - an emit-diff cache of the last EMITTED projection, used only to compute
//     event batches.
//
// Logical membership, order, selection, pinning, groups, splits, and openers
// are never stored here. Every query derives them on demand through the
// installed ProjectionSource: viewport -> committed space
// (TangentWorkspaceService) -> host TabStripModel. There is no mutation API;
// mutating extension calls command the authoritative host model and the
// committed-host observer re-derives and diffs.
class ExtensionTopology : public ProfileObserver {
 public:
  using EventBatch = std::vector<ExtensionTopologyEvent>;
  using EventSink = base::RepeatingCallback<void(EventBatch)>;

  // Per-tab facts read straight off the committed space host's TabStripModel
  // by the projection source. Transient call input; never stored.
  struct DerivedTabFacts {
    raw_ptr<content::WebContents> contents = nullptr;
    bool pinned = false;
    bool highlighted = false;
    std::optional<int32_t> group_id;
    std::optional<int32_t> split_id;
    raw_ptr<content::WebContents> opener_contents = nullptr;
  };

  // One viewport's derived logical window: its committed space under that
  // space's profile. Absent when the viewport has no committed, live host.
  struct DerivedWindowState {
    DerivedWindowState();
    DerivedWindowState(const DerivedWindowState&);
    DerivedWindowState& operator=(const DerivedWindowState&);
    ~DerivedWindowState();

    SpaceUuid space_id{base::Uuid()};
    raw_ptr<Profile> profile = nullptr;
    bool focused = false;
    std::optional<size_t> active_index;
    std::vector<DerivedTabFacts> tabs;
  };

  // Pull seam to the workspace authorities. Production (installed by
  // TangentExtensionApi) resolves viewport -> committed space via
  // TangentWorkspaceService and reads the host TabStripModel; tests install a
  // deterministic fake. The topology never retains what this returns beyond
  // the emit-diff cache below.
  class ProjectionSource {
   public:
    virtual ~ProjectionSource() = default;
    virtual std::vector<ViewportId> Viewports() = 0;
    virtual std::optional<DerivedWindowState> Derive(
        const ViewportId& viewport_id) = 0;
  };

  static ExtensionTopology* GetInstance();

  void SetEventSink(EventSink sink);
  void SetProjectionSource(ProjectionSource* source);

  // Derives every viewport's projection from the source, diffs it against the
  // last emitted projection, overwrites the emit-diff cache wholesale, and
  // emits one logical event batch. Called from the presentation-commit seam
  // and from the committed-host TabStripModel observer.
  void EmitDiffs();

  // Deterministic retirement for a closing viewport: emits removal events for
  // whatever was last emitted for it (independent of derivability mid-
  // teardown) and drops its logical window id.
  void RetireViewport(const ViewportId& viewport_id);

  // Queries — derived on demand. They may lazily allocate stable IDs into the
  // index for newly observed tabs/windows but never emit events and never
  // store derived facts.
  std::optional<LogicalWindowSnapshot> WindowById(LogicalWindowId window_id);
  std::optional<LogicalWindowSnapshot> WindowForViewportAndProfile(
      const ViewportId& viewport_id,
      Profile* profile);
  std::vector<LogicalWindowSnapshot> WindowsForProfile(Profile* profile);
  std::optional<LogicalTabSnapshot> TabByUuid(const TangentTabUuid& tab_id);
  std::optional<LogicalTabSnapshot> TabByExtensionId(ExtensionTabId tab_id);
  std::optional<LogicalTabSnapshot> TabForContents(
      content::WebContents* contents);
  std::vector<LogicalTabSnapshot> TabsForWindow(LogicalWindowId window_id);

  void ResetForTesting();

 private:
  friend class base::NoDestructor<ExtensionTopology>;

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
    // The profile the id was allocated for. A viewport committing a space of
    // a different profile gets a fresh logical window id, so no profile's
    // event stream ever observes one id spanning two profiles.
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

  // Derives one viewport's projection through the source and maps it through
  // the ID index (allocating ids for newly observed windows/tabs).
  std::optional<EmittedProjectionCache> ProjectViewport(
      const ViewportId& viewport_id);
  TabIndexRecord& EnsureTabIndexed(const TangentTabUuid& tab_id,
                                   content::WebContents* contents,
                                   Profile* profile);
  void EraseTabIndexEntry(const TangentTabUuid& tab_id);

  EventBatch DiffProjections(
      const std::map<LogicalWindowId, EmittedProjectionCache>& previous,
      const std::map<LogicalWindowId, EmittedProjectionCache>& current);
  static void AppendRetirementEvents(const EmittedProjectionCache& projection,
                                     EventBatch& batch);
  void FlushBatch(EventBatch batch);

  void ReconcileLifetimeObservers();
  void OnTabWebContentsDestroyed(TangentTabUuid tab_id);
  void RemoveFinishedTabLifetimeObserver(TangentTabUuid tab_id);

  // ProfileObserver:
  void OnProfileWillBeDestroyed(Profile* profile) override;

  raw_ptr<ProjectionSource> source_ = nullptr;
  EventSink event_sink_;

  // The extension-integer-ID index.
  std::map<TangentTabUuid, TabIndexRecord> tab_index_;
  std::map<ExtensionTabId, TangentTabUuid> tab_by_extension_id_;
  std::map<uintptr_t, TangentTabUuid> tab_by_contents_;
  std::map<ViewportId, WindowIndexRecord> window_index_;

  // See EmittedProjectionCache: diff input only, never an authority.
  std::map<LogicalWindowId, EmittedProjectionCache> emit_diff_cache_;

  // Lifetime is observation, not periodic cleanup: WebContents destruction
  // retires an index entry synchronously, and a scoped profile observation
  // retires a profile's ids and cached windows before its keyed services
  // shut down.
  std::map<TangentTabUuid, std::unique_ptr<TabLifetimeObserver>>
      tab_lifetime_observers_;
  base::ScopedMultiSourceObservation<Profile, ProfileObserver>
      profile_observations_{this};

  SEQUENCE_CHECKER(sequence_checker_);
  base::WeakPtrFactory<ExtensionTopology> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_EXTENSIONS_EXTENSION_TOPOLOGY_H_
