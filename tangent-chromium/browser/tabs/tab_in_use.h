// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TABS_TAB_IN_USE_H_
#define TANGENT_BROWSER_TABS_TAB_IN_USE_H_

#include "base/containers/flat_set.h"

class Profile;

namespace content {
class WebContents;
}

namespace tangent {

// The one answer to "may this tab go away while nobody looks at it?", for
// archiving it and for letting it sleep (docs/tab-model.md). Both read it when
// they are about to act and keep nothing.

// Whether a tab that wasn't in front is still doing something for the person,
// or ending its page could lose something they entered.
bool IsTabInUse(content::WebContents* contents);

// The pages of `profile` whose downloads are running.
base::flat_set<content::WebContents*> DownloadingPages(Profile* profile);

}  // namespace tangent

#endif  // TANGENT_BROWSER_TABS_TAB_IN_USE_H_
