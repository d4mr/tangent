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

  // Atomically replaces the viewport's displayed context. `profile` may be
  // null while a foreign profile loads; profile_key remains authoritative.
  // `owner_browser` may also be null in that gap. A null owner is meaningful:
  // tab/page commands must not fall through to the viewport shell's profile.
  void UpdateViewport(Browser* viewport_browser,
                      const std::string& space_id,
                      const std::string& profile_key,
                      Profile* profile,
                      content::WebContents* contents,
                      Browser* owner_browser,
                      bool focused);

  DisplayContext ForViewport(Browser* viewport_browser);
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
    std::string space_id;
    std::string profile_key;
    base::WeakPtr<BrowserWindowInterface> viewport;
    base::WeakPtr<BrowserWindowInterface> owner;
    base::WeakPtr<content::WebContents> contents;
    bool focused = false;
  };

  DisplayContextRegistry();
  ~DisplayContextRegistry();

  DisplayContext Resolve(const Entry& entry) const;
  void PruneStaleEntries();

  std::vector<Entry> entries_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_TABS_DISPLAY_CONTEXT_H_
