// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_WORKSPACE_WINDOWLESS_OPEN_H_
#define TANGENT_BROWSER_WORKSPACE_WINDOWLESS_OPEN_H_

#include <cstdint>
#include <string>

#include "base/memory/weak_ptr.h"
#include "url/gurl.h"

class BrowserWindowInterface;
class Profile;
struct NavigateParams;

namespace content {
class NavigationHandle;
class WebContents;
}  // namespace content

namespace tangent {

// Why Tangent refused an open. The values are the wire
// (`TANGENT_OPEN_REFUSED_*` in tangent_gpui.h); GPUI owns the wording.
enum class OpenRefusal : uint8_t {
  // No window shows the opening profile. Whether such an open switches the
  // focused window to that profile's last space or opens a new window on it
  // is a product ruling not yet made; until then the open is refused.
  kNoWindowShowsProfile = 1,
};

// One refused open, as GPUI receives it.
struct OpenRefusalFact {
  OpenRefusal reason = OpenRefusal::kNoWindowShowsProfile;
  std::string profile_key;
  GURL url;
};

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
// window that shows `params->initiating_profile`: inserted in the background into that space's host, prepared
// first when the space has none, then presented in that window through the
// workspace's tab-selection gateway. With no such window the open is
// refused (OpenRefusal::kNoWindowShowsProfile): nothing is inserted, no
// window is created, and the refusal reaches GPUI on a later task.
//
// Returns the navigation stock Navigate() started, or null when the open was
// refused or continues after its space's host is prepared (then
// `params->navigated_or_inserted_contents` is null too).
base::WeakPtr<content::NavigationHandle> RouteWindowlessOpen(
    NavigateParams* params);

}  // namespace tangent

#endif  // TANGENT_BROWSER_WORKSPACE_WINDOWLESS_OPEN_H_
