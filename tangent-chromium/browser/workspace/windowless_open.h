// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_WORKSPACE_WINDOWLESS_OPEN_H_
#define TANGENT_BROWSER_WORKSPACE_WINDOWLESS_OPEN_H_

#include "base/memory/weak_ptr.h"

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
// space host (a page link in one of its tabs) is not one.
bool IsWindowlessTabOpen(const NavigateParams& params,
                         bool window_can_open_tabs);

// THE gateway for a tab open whose window stock code would choose by profile
// (docs/tab-model.md "Opens that name no window"). Navigate() hands it every
// open IsWindowlessTabOpen admits; nothing else may insert a tab for such an
// open.
//
// The open lands in the space a named shell shows (a window acts for the
// profile it shows), else in the space shown by the most recently focused
// window that shows `params->initiating_profile`: inserted in the background
// into that space's host, prepared first when the space has none, then
// presented in that window through the workspace's tab-selection gateway.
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

}  // namespace tangent

#endif  // TANGENT_BROWSER_WORKSPACE_WINDOWLESS_OPEN_H_
