// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_WORKSPACE_WINDOWLESS_OPEN_H_
#define TANGENT_BROWSER_WORKSPACE_WINDOWLESS_OPEN_H_

#include <string>

#include "base/files/file_path.h"
#include "base/memory/weak_ptr.h"
#include "ui/base/window_open_disposition.h"

class BrowserWindowInterface;
class Profile;
struct NavigateParams;

namespace content {
class NavigationHandle;
class WebContents;
}  // namespace content

namespace tangent {

// A regular viewport shell: it presents its committed space and holds no
// tabs. An Incognito viewport is its own space's host and is not one.
bool IsViewportShell(const BrowserWindowInterface* browser);

// A Browser stock code must never pick by profile for tab work: a space host
// (hidden, so a tab put there is never seen) or a viewport shell. The stock
// window finders skip both while they search by Browser profile.
bool IsNeverATabTarget(const BrowserWindowInterface* browser);

// One macOS URL delivery has no originating profile. Capture the committed
// destination before profile policy/handler checks, retaining only identities
// across a possible profile load. Empty means use the startup profile.
struct ExternalLinkTarget {
  static ExternalLinkTarget MostRecent();
  BrowserWindowInterface* ResolveWindow(Profile* profile) const;

  base::FilePath profile_directory;
  std::string viewport_id;
  std::string space_id;
};

// The window stock code gets when it asks for `profile`'s window
// (FindTabbedBrowser, GetLastActiveNormalBrowserWithProfile): the most
// recently focused window that SHOWS `profile`, matched by its committed
// space's profile, never by the window's own Browser profile. With
// `include_related`, a window showing a profile with the same original
// profile also matches. Null when no window shows it. A shell returned here
// anchors UI; any tab opened in it goes through RouteWindowlessOpen.
BrowserWindowInterface* WindowShowingProfile(Profile* profile,
                                             bool include_related);

// The contents that window displays, for stock code that reads "the active
// tab" of `profile`'s window. Null when no window shows `profile` or it
// displays nothing.
content::WebContents* DisplayedContentsForProfile(Profile* profile);

// If `fallback` is a hidden internal host browser (space or favorites host),
// returns the visible viewport window currently displaying `contents` (or
// showing `fallback`'s profile). Otherwise returns `fallback`.
BrowserWindowInterface* VisibleWindowForContents(
    content::WebContents* contents,
    BrowserWindowInterface* fallback);

// Whether Navigate() must hand `params` to RouteWindowlessOpen: a tab
// disposition whose Browser stock code would choose by profile, because the
// open names no Browser, names a viewport shell, or names one that cannot
// hold tabs (`window_can_open_tabs`, stock's own test). An open that names a
// space host (a page link in one of its tabs) is not one. A background
// link from a favorite also needs routing to its presenting window's space.
bool IsWindowlessTabOpen(const NavigateParams& params,
                         bool window_can_open_tabs);

// THE gateway for a tab open whose window stock code would choose by profile
// (docs/tab-model.md "Opens that name no window"). Navigate() hands it every
// open IsWindowlessTabOpen admits; nothing else may insert a tab for such an
// open.
//
// A favorite's background link requires its exact presenting window and
// leaves the selection alone. Other opens use the space of a named shell
// or the most recently focused window showing `params->initiating_profile`.
// The gateway prepares the space's host if needed, inserts in the background
// and presents foreground requests through the workspace's tab selection.
// With no such window, a new window opens on the profile's last-used space;
// the open lands in that space's host now and the window displays it once
// the space commits. A new Incognito window is its own space's host and takes
// the open directly.
//
// Returns the navigation stock Navigate() started, with
// `params->navigated_or_inserted_contents` set, whenever the space's host is
// live or is prepared on this task (a loaded profile whose session restore
// has run). Null, with no contents, when the host is prepared on a later task
// and the open continues there.
base::WeakPtr<content::NavigationHandle> RouteWindowlessOpen(
    NavigateParams* params);

// Whether this is a pop-up window (window.open with features) of a page that
// lives in a Tangent tab: a tab of a space, a favorite, a Peek or an Incognito
// window. Stock would give it a Browser window of its own. A page elsewhere
// (a real pop-up window, DevTools, an extension's own window) is not one.
bool IsPagePopup(content::WebContents* source,
                 WindowOpenDisposition disposition);

// THE gateway for a pop-up IsPagePopup admits: a tab in its opener's window,
// beside its opener. Navigate() hands it every such pop-up: window.open, one
// allowed from the blocked pop-up chip, and an identity provider's sign-in
// window.
//
// The contents in `params` are adopted, never loaded again, so the page's
// link to its pop-up (opener, name, post data) is Chromium's own. They enter
// the opener's own host right behind it, in the background; a favorite's or a
// Peek's go to the space its window shows. Then the coordinator shows them,
// as a pane or as a tab, or leaves them in the background when no window
// shows the opener. `params->disposition` is kNewPopup again on return, for
// callers that still ask about it.
base::WeakPtr<content::NavigationHandle> OpenPagePopup(NavigateParams* params);

}  // namespace tangent

#endif  // TANGENT_BROWSER_WORKSPACE_WINDOWLESS_OPEN_H_
