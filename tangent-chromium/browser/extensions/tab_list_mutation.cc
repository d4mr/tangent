// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/tab_list_mutation.h"

#include "base/notreached.h"

namespace tangent {
namespace {

constexpr std::string_view kNoInsertion =
    "Tabs enter a Tangent space only through Tangent's move gateway; nothing "
    "was inserted.";
constexpr std::string_view kNoDetach =
    "Tangent tabs cannot be detached from their space; nothing was changed.";
constexpr std::string_view kDisplayedDiscard =
    "Tangent is displaying this tab, so it cannot be discarded.";
constexpr std::string_view kNoMultiSelection =
    "Tangent spaces have no multi-tab selection; no tab was highlighted.";
constexpr std::string_view kNoGroups =
    "Tangent spaces do not have tab groups; nothing was changed.";
constexpr std::string_view kNoSplits =
    "Tangent splits are opened and closed from the Tangent window; nothing "
    "was changed.";
constexpr std::string_view kFavorite =
    "Tangent favorites can only be activated, closed or discarded by "
    "extensions; the favorite was not modified.";
constexpr std::string_view kPeek =
    "This tab is a Tangent Peek preview; extensions cannot change it.";

constexpr TabListVerdict Delegated() {
  return {TabListDisposition::kDelegate, {}};
}
constexpr TabListVerdict Translated() {
  return {TabListDisposition::kTranslate, {}};
}
constexpr TabListVerdict Refused(ExtensionRefusalKind kind,
                                 std::string_view reason) {
  return {TabListDisposition::kRefuse, reason, kind};
}

TabListVerdict ClassifyForSpaceHost(TabListMutation mutation,
                                    bool tab_is_displayed) {
  switch (mutation) {
    case TabListMutation::kOpenBackgroundTab:
    case TabListMutation::kSetOpenerForTab:
    case TabListMutation::kMoveTab:
    case TabListMutation::kCloseTab:
    case TabListMutation::kPinTab:
    case TabListMutation::kUnpinTab:
      return Delegated();
    case TabListMutation::kDiscardTab:
      return tab_is_displayed ? Refused(ExtensionRefusalKind::kDisplayedDiscard,
                                        kDisplayedDiscard)
                              : Delegated();
    case TabListMutation::kActivateTab:
    case TabListMutation::kOpenForegroundTab:
    case TabListMutation::kDuplicateTab:
    case TabListMutation::kHighlightActiveOnly:
    case TabListMutation::kMoveTabToWindow:
      return Translated();
    case TabListMutation::kInsertWebContents:
      return Refused(ExtensionRefusalKind::kInsertion, kNoInsertion);
    case TabListMutation::kDetachWebContents:
      return Refused(ExtensionRefusalKind::kInsertion, kNoDetach);
    case TabListMutation::kHighlightMany:
      return Refused(ExtensionRefusalKind::kMultiSelection, kNoMultiSelection);
    case TabListMutation::kCreateTabGroup:
    case TabListMutation::kSetTabGroupVisualData:
    case TabListMutation::kAddTabsToGroup:
    case TabListMutation::kUngroup:
    case TabListMutation::kMoveGroupTo:
    case TabListMutation::kMoveTabGroupToWindow:
      return Refused(ExtensionRefusalKind::kGroups, kNoGroups);
    case TabListMutation::kCreateSplit:
    case TabListMutation::kUnsplit:
      return Refused(ExtensionRefusalKind::kSplit, kNoSplits);
  }
  NOTREACHED();
}

TabListVerdict ClassifyForFavoritesHost(TabListMutation mutation,
                                        bool tab_is_displayed) {
  switch (mutation) {
    case TabListMutation::kCloseTab:
      return Delegated();
    case TabListMutation::kDiscardTab:
      return tab_is_displayed ? Refused(ExtensionRefusalKind::kDisplayedDiscard,
                                        kDisplayedDiscard)
                              : Delegated();
    case TabListMutation::kActivateTab:
    case TabListMutation::kHighlightActiveOnly:
      return Translated();
    case TabListMutation::kOpenBackgroundTab:
    case TabListMutation::kOpenForegroundTab:
    case TabListMutation::kSetOpenerForTab:
    case TabListMutation::kInsertWebContents:
    case TabListMutation::kDuplicateTab:
    case TabListMutation::kHighlightMany:
    case TabListMutation::kMoveTab:
    case TabListMutation::kDetachWebContents:
    case TabListMutation::kPinTab:
    case TabListMutation::kUnpinTab:
    case TabListMutation::kCreateTabGroup:
    case TabListMutation::kSetTabGroupVisualData:
    case TabListMutation::kAddTabsToGroup:
    case TabListMutation::kUngroup:
    case TabListMutation::kMoveGroupTo:
    case TabListMutation::kMoveTabGroupToWindow:
    case TabListMutation::kCreateSplit:
    case TabListMutation::kUnsplit:
    case TabListMutation::kMoveTabToWindow:
      return Refused(ExtensionRefusalKind::kFavoriteOrPeek, kFavorite);
  }
  NOTREACHED();
}

}  // namespace

TabListVerdict ClassifyTabListMutation(TabListOwner owner,
                                       TabListMutation mutation,
                                       bool tab_is_displayed) {
  switch (owner) {
    case TabListOwner::kSpaceHost:
      return ClassifyForSpaceHost(mutation, tab_is_displayed);
    case TabListOwner::kFavoritesHost:
      return ClassifyForFavoritesHost(mutation, tab_is_displayed);
    case TabListOwner::kPeekHost:
      // A Peek's lifecycle belongs to the workspace Peek transaction; every
      // physical edit would race it.
      return Refused(ExtensionRefusalKind::kFavoriteOrPeek, kPeek);
  }
  NOTREACHED();
}

}  // namespace tangent
