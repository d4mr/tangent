// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_SIDEBAR_WIDTH_H_
#define TANGENT_BROWSER_UI_SIDEBAR_WIDTH_H_

#include <optional>

class PrefRegistrySimple;

namespace tangent {

// The width somebody last dragged a sidebar to, for the windows opened from
// then on, also after a restart. An open window has a width of its own, which
// only a drag in that window changes. It belongs to this Mac and doesn't sync,
// because the right width depends on the screen.
void RegisterSidebarWidthPref(PrefRegistrySimple& registry);
void RememberSidebarWidth(double width);
// None until somebody drags one: the default stays the UI's own.
std::optional<double> RememberedSidebarWidth();

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_SIDEBAR_WIDTH_H_
