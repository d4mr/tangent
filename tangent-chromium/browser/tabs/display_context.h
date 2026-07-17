// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TABS_DISPLAY_CONTEXT_H_
#define TANGENT_BROWSER_TABS_DISPLAY_CONTEXT_H_

#include <string>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/no_destructor.h"

class Browser;
class BrowserWindowInterface;
class Profile;

namespace content {
class WebContents;
}

namespace tangent {

// Immutable, task-scoped answer to "what is this physical Tangent window
// displaying?" Browser ownership is deliberately separate from presentation:
// `owner_browser` may be a hidden presenter while `viewport_browser` owns the
// visible NSWindow. Callers must not retain the raw pointers across tasks.
struct DisplayContext {
  std::string viewport_id;
  std::string space_id;
  std::string profile_key;
  raw_ptr<Browser> viewport_browser = nullptr;
  raw_ptr<Browser> owner_browser = nullptr;
  raw_ptr<Profile> profile = nullptr;
  raw_ptr<content::WebContents> contents = nullptr;
  bool focused = false;
};

// UI-thread registry for physical viewport presentation. It is the single
// context seam used by browser commands, profile-scoped services, UI anchors,
// and ExtensionTopology. The registry stores weak Browser/WebContents handles;
// every query re-resolves live objects and drops stale entries.
class DisplayContextRegistry {
 public:
  static DisplayContextRegistry* GetInstance();

  // Registers a user-visible Browser as a viewport and returns its stable
  // process-lifetime UUID. Re-registering the same Browser is idempotent.
  std::string RegisterViewport(Browser* viewport_browser);
  void UnregisterViewport(Browser* viewport_browser);

  // Resolves the live viewport Browser registered under `viewport_id`, or
  // null. Pure lookup; used by the workspace service's production adapters
  // to reach a viewport's view/controllers from workspace identity.
  Browser* ViewportBrowserById(const std::string& viewport_id);

  // Publishes only that the native attachment for `space_id` has committed.
  // Passing an empty id clears publication during a selection gap. Owner,
  // profile, active contents, and focus are never copied here: Resolve derives
  // them from WorkspaceState, the permanent host TabStripModel, and the live
  // viewport on every query.
  void UpdateViewport(Browser* viewport_browser, const std::string& space_id);

  DisplayContext ForViewport(Browser* viewport_browser);
  // Returns the viewport context only when logical space, presenter metadata,
  // profile, active WebContents, and registry membership all agree. On
  // disagreement it preserves viewport/space identity but clears the owner,
  // profile, and contents so every consumer fails closed in the same way.
  DisplayContext CommittedForViewport(Browser* viewport_browser,
                                      const std::string& expected_space_id);
  bool IsCommitted(const DisplayContext& context);
  DisplayContext ForContents(content::WebContents* contents);
  // When a legacy/shared owner is presented by multiple viewports, resolves
  // the focused viewport first. This preserves the originating user context
  // after generic command routing has crossed into the owner Browser.
  DisplayContext ForOwner(Browser* owner_browser);
  std::vector<DisplayContext> ForProfile(Profile* profile);
  std::vector<DisplayContext> All();

 private:
  friend class base::NoDestructor<DisplayContextRegistry>;

  struct Entry {
    std::string viewport_id;
    std::string published_space_id;
    base::WeakPtr<BrowserWindowInterface> viewport;
  };

  DisplayContextRegistry();
  ~DisplayContextRegistry();

  DisplayContext Resolve(const Entry& entry) const;
  void PruneStaleEntries();

  std::vector<Entry> entries_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_TABS_DISPLAY_CONTEXT_H_
