// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TABS_DISPLAY_CONTEXT_H_
#define TANGENT_BROWSER_TABS_DISPLAY_CONTEXT_H_

#include <cstdint>
#include <string>
#include <utility>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/no_destructor.h"
#include "base/types/pass_key.h"

class Browser;
class BrowserWindowInterface;
class Profile;

namespace content {
class WebContents;
}

namespace tabs {
class TabInterface;
}

namespace tangent {

class ProfileDeletionWindows;
class TangentBrowserView;

// One identity per physical endpoint. The view owns the lifetime, the
// registry alone writes the ID, and all callers read the very same string.
// Keep it alive through view teardown, including workspace unregistration.
class ViewportRegistration {
 public:
  ViewportRegistration();
  ~ViewportRegistration();
  ViewportRegistration(const ViewportRegistration&) = delete;
  ViewportRegistration& operator=(const ViewportRegistration&) = delete;
  const std::string& id() const { return id_; }

 private:
  friend class DisplayContextRegistry;
  std::string id_;
  base::WeakPtrFactory<ViewportRegistration> weak_factory_{this};
};

// Immutable, task-scoped answer to "what is this physical Tangent window
// displaying?" Browser ownership is deliberately separate from presentation:
// `owner_browser` may be a hidden presenter while `viewport_browser` owns the
// visible NSWindow. Callers must not retain the raw pointers across tasks.
struct DisplayContext {
  std::string viewport_id;
  std::string space_id;
  std::string profile_key;
  raw_ptr<Browser> viewport_browser = nullptr;
  // The committed SPACE host: space-scoped semantics (space membership,
  // empty state, new-tab target) key off it. Null is valid only for a
  // hostless committed space; a displayed favorite then resolves entirely
  // through `contents_host`.
  raw_ptr<Browser> owner_browser = nullptr;
  // The Browser whose TabStripModel physically holds the displayed contents:
  // the committed space host normally, the profile's FAVORITES host when the
  // displayed tab is a favorite. Generic tab/page commands route here; null
  // when nothing is displayed or the context is not committed.
  raw_ptr<Browser> contents_host = nullptr;
  raw_ptr<Profile> profile = nullptr;
  raw_ptr<content::WebContents> contents = nullptr;
  bool focused = false;
  uint64_t last_focus_rank = 0;
};

// UI-thread registry for physical viewport identity, and a PURE derived lookup
// over the workspace authority. It is the single context seam used by browser
// commands, profile-scoped services, UI anchors, and ExtensionTopology. The
// registry stores ONLY {viewport_id, weak Browser}: commitment, owner, profile,
// displayed contents, and attachment agreement are re-derived from
// TangentWorkspaceService (plus the read-only checked-effect query of the
// viewport's transplant state) on every query — there is no published
// presentation copy here, and no query mutates any state (entry pruning is
// registration hygiene, not presentation state).
class DisplayContextRegistry {
 public:
  static DisplayContextRegistry* GetInstance();

  // Only a physical view can register its endpoint or retire it.
  void RegisterViewport(base::PassKey<TangentBrowserView>,
                        Browser* viewport_browser,
                        ViewportRegistration& registration);
  void UnregisterViewport(base::PassKey<TangentBrowserView>,
                          Browser* viewport_browser);

  // The sole reassignment of existing IDs. The same permutation undoes
  // the batch. Only the deletion adapter can supply the passkey.
  bool ExchangeViewportShells(
      base::PassKey<ProfileDeletionWindows>,
      const std::vector<
          std::pair<BrowserWindowInterface*, BrowserWindowInterface*>>& shells);

  // Resolves the live viewport Browser registered under `viewport_id`, or
  // null. Pure lookup; used by the workspace service's production adapters
  // to reach a viewport's view/controllers from workspace identity.
  Browser* ViewportBrowserById(const std::string& viewport_id);
  // Whether `browser` is a registered viewport window. Pure lookup.
  bool IsViewport(const BrowserWindowInterface* browser) const;
  // Whether `contents` is in a viewport's native window, as a pane, a Peek or
  // docked tools, committed or not.
  bool IsInViewportWindow(content::WebContents* contents) const;

  DisplayContext ForViewport(Browser* viewport_browser);
  // Returns the viewport context only when logical space, presenter metadata,
  // profile, displayed WebContents, native attachment, and registry
  // membership all agree. On disagreement it preserves viewport/space
  // identity but clears the owner, contents host, profile, and contents so
  // every consumer fails closed in the same way.
  DisplayContext CommittedForViewport(Browser* viewport_browser,
                                      const std::string& expected_space_id);
  bool IsCommitted(const DisplayContext& context);
  // Resolves a contents displayed by a viewport, including either verified
  // pane of a committed split. The returned context's `contents` is the
  // requested pane (not necessarily the split's active pane).
  DisplayContext ForContents(content::WebContents* contents);
  // Resolves the viewport context presenting `owner_browser` — as its
  // committed space host, or as its physical contents host (the profile's
  // favorites host during a favorite display). When multiple viewports
  // present it, resolves the focused or most recently focused viewport first.
  // This preserves the originating user context after generic command routing
  // has crossed into the presented Browser (the redirect seam re-enters the
  // routing gate on the target's own command controller, so the favorites
  // host must resolve here or every command routed to it would fail closed).
  DisplayContext ForOwner(Browser* owner_browser);
  std::vector<DisplayContext> All();
  // Current focus first, then historical activation rank descending; stable
  // registration order is only the tie-break for never-focused viewports.
  std::vector<DisplayContext> AllByFocusRecency();

 private:
  friend class base::NoDestructor<DisplayContextRegistry>;

  struct Entry {
    base::WeakPtr<ViewportRegistration> registration;
    base::WeakPtr<BrowserWindowInterface> viewport;
  };

  DisplayContextRegistry();
  ~DisplayContextRegistry();

  DisplayContext Resolve(const Entry& entry) const;
  void PruneStaleEntries();

  std::vector<Entry> entries_;
};

// The one presentation helper for UI anchoring: the viewport window that
// presents `tab` now (either pane of a split), or, when no viewport presents
// it, the tab's owning host (`OwningWindowForTab`, which is
// `tab->GetBrowserWindowInterface()`). Only UI anchoring may use this;
// commands, profile state, tab features and lifecycle use the owner. Null only
// for a null tab or a tab no Browser holds.
BrowserWindowInterface* PresentationWindowForTab(tabs::TabInterface* tab);

}  // namespace tangent

#endif  // TANGENT_BROWSER_TABS_DISPLAY_CONTEXT_H_
