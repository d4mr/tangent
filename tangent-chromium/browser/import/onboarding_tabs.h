// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_IMPORT_ONBOARDING_TABS_H_
#define TANGENT_BROWSER_IMPORT_ONBOARDING_TABS_H_

namespace tangent::onboarding {
struct Preview;
struct Source;

// Run on a blocking single-thread runner. Append saved links only. Never
// restore a live WebContents, navigation history, form or session state.
Preview ReadBrowserPreview(const Source& source);
}  // namespace tangent::onboarding

#endif  // TANGENT_BROWSER_IMPORT_ONBOARDING_TABS_H_
