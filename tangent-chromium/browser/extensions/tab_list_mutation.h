// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_EXTENSIONS_TAB_LIST_MUTATION_H_
#define TANGENT_BROWSER_EXTENSIONS_TAB_LIST_MUTATION_H_

#include <string_view>

#include "tangent/browser/extensions/extension_refusal.h"

namespace tangent {

// Every mutation TabListInterface offers, one entry per pure virtual (two for
// OpenTab and HighlightTabs, whose argument changes the meaning).
// TangentTabListGateway implements TabListInterface directly rather than
// inheriting TabListBridge, so an upstream addition to the interface is a
// compile error until it gets an entry here and a classification.
enum class TabListMutation {
  kActivateTab,
  kOpenBackgroundTab,
  kOpenForegroundTab,
  kSetOpenerForTab,
  kInsertWebContents,
  kDiscardTab,
  kDuplicateTab,
  kHighlightActiveOnly,
  kHighlightMany,
  kMoveTab,
  kCloseTab,
  kDetachWebContents,
  kPinTab,
  kUnpinTab,
  kCreateTabGroup,
  kSetTabGroupVisualData,
  kAddTabsToGroup,
  kUngroup,
  kMoveGroupTo,
  kMoveTabGroupToWindow,
  kCreateSplit,
  kUnsplit,
  kMoveTabToWindow,
};

// What owns the TabStripModel behind a Tangent logical Browser. The sealed
// Incognito viewport's own model is its ephemeral space's host, so it is a
// space host here.
enum class TabListOwner {
  kSpaceHost,
  kFavoritesHost,
  kPeekHost,
};

enum class TabListDisposition {
  // The host TabStripModel is the authority for this fact (membership, order,
  // pin, opener, page lifecycle); commanding it is the one write path.
  kDelegate,
  // The fact belongs to a Tangent authority (presentation, cross-space
  // membership). The gateway enters TangentWorkspaceService.
  kTranslate,
  // No Tangent product semantics exist. Nothing is mutated and the running
  // extension function fails with `refusal`.
  kRefuse,
};

struct TabListVerdict {
  TabListDisposition disposition;
  // Set exactly when `disposition` is kRefuse.
  std::string_view refusal;
  // Which refusal, as the user may hear about it (ReportExtensionRefusal).
  // Meaningful exactly when `disposition` is kRefuse.
  ExtensionRefusalKind refusal_kind = ExtensionRefusalKind::kUnresolved;
};

// The one classification of a mutation reaching a Tangent logical Browser.
// Pure: it reads no global state. `tab_is_displayed` is true when a Tangent
// viewport currently displays the target tab.
TabListVerdict ClassifyTabListMutation(TabListOwner owner,
                                       TabListMutation mutation,
                                       bool tab_is_displayed);

}  // namespace tangent

#endif  // TANGENT_BROWSER_EXTENSIONS_TAB_LIST_MUTATION_H_
