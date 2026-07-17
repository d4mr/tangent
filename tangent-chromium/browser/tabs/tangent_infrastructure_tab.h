// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TABS_TANGENT_INFRASTRUCTURE_TAB_H_
#define TANGENT_BROWSER_TABS_TANGENT_INFRASTRUCTURE_TAB_H_

namespace content {
class WebContents;
}

namespace tangent {

// Infrastructure tab marker. A WebContents created purely as Tangent plumbing — never user
// state — is marked so presentation, projection, and command routing skip
// it. The marker is WebContents user data (owned and destroyed by the
// contents), so it can never outlive the tab. Null-safe.
void MarkInfrastructureTab(content::WebContents* contents);
bool IsInfrastructureTab(content::WebContents* contents);

}  // namespace tangent

#endif  // TANGENT_BROWSER_TABS_TANGENT_INFRASTRUCTURE_TAB_H_
