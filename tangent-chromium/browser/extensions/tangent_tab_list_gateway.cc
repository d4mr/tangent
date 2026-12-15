// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/tangent_tab_list_gateway.h"

#include <string>
#include <utility>

#include "base/logging.h"
#include "base/notreached.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/tabs/tab_enums.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model_delegate.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/web_contents.h"
#include "extensions/browser/extension_function.h"
#include "tangent/browser/extensions/extension_api_adapter.h"
#include "tangent/browser/extensions/extension_refusal.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "ui/gfx/range/range.h"

namespace tangent {
namespace {

constexpr std::string_view kUnresolved =
    "Tangent could not resolve the tab's logical space; nothing was changed.";
constexpr std::string_view kMoveTarget =
    "The target window is not a Tangent space this tab can move to; nothing "
    "was changed.";


}  // namespace

TabListOwner TabListOwnerOf(const BrowserWindowInterface& browser) {
  switch (GetInternalBrowserRole(browser.GetSessionID().id())) {
    case InternalBrowserRole::kSpace:
    case InternalBrowserRole::kEphemeralViewport:
      return TabListOwner::kSpaceHost;
    case InternalBrowserRole::kFavoritesHost:
      return TabListOwner::kFavoritesHost;
    case InternalBrowserRole::kPeek:
      return TabListOwner::kPeekHost;
    case InternalBrowserRole::kNone:
      break;
  }
  // BrowserWindowFeatures installs the gateway only for Tangent logical
  // Browsers, whose role is registered in Browser's constructor.
  NOTREACHED();
}

TangentTabListGateway::TangentTabListGateway(
    BrowserWindowInterface& browser,
    TabStripModel& tab_strip_model,
    ui::UnownedUserDataHost& unowned_data_host)
    : owner_(TabListOwnerOf(browser)),
      browser_(browser),
      tab_strip_(tab_strip_model),
      physical_(tab_strip_model, physical_host_),
      scoped_data_holder_(unowned_data_host, *this) {
  physical_.AddTabListInterfaceObserver(this);
}

TangentTabListGateway::~TangentTabListGateway() {
  physical_.RemoveTabListInterfaceObserver(this);
  for (TabListInterfaceObserver& observer : observers_) {
    observer.OnTabListDestroyed(*this);
  }
}

// static
void TangentTabListGateway::RefuseForeignInsertion() {
  const TabListVerdict verdict = ClassifyTabListMutation(
      TabListOwner::kSpaceHost, TabListMutation::kInsertWebContents,
      /*tab_is_displayed=*/false);
  Refuse(verdict.refusal_kind, verdict.refusal);
}

// static
void TangentTabListGateway::Refuse(ExtensionRefusalKind kind,
                                   std::string_view refusal) {
  ExtensionFunction* function =
      ExtensionFunction::RecordEmbedderRefusal(std::string(refusal));
  if (!function) {
    LOG(ERROR) << "Tangent refused a hidden-host tab mutation outside any "
                  "extension function: "
               << refusal;
    return;
  }
  ReportExtensionRefusal(*function, kind);
}

TabListDisposition TangentTabListGateway::Classify(TabListMutation mutation,
                                                   tabs::TabInterface* tab) {
  const TabListVerdict verdict =
      ClassifyTabListMutation(owner_, mutation, tab && IsDisplayed(tab));
  if (verdict.disposition == TabListDisposition::kRefuse) {
    Refuse(verdict.refusal_kind, verdict.refusal);
  }
  return verdict.disposition;
}

bool TangentTabListGateway::IsDisplayed(tabs::TabInterface* tab) const {
  content::WebContents* contents = tab->GetContents();
  const base::Uuid* tab_id = contents ? TangentTabId::Get(contents) : nullptr;
  Profile* profile = tab_strip_->profile();
  return tab_id && profile &&
         !TangentWorkspaceService::GetInstance()
              ->DisplayingViewportId(ProfileRuntimeKey(profile),
                                     tab_id->AsLowercaseString())
              .empty();
}

bool TangentTabListGateway::ActivateThroughWorkspace(tabs::TabInterface* tab) {
  content::WebContents* contents = tab ? tab->GetContents() : nullptr;
  std::string error;
  const std::optional<bool> activated = TangentExtensionApi::ActivateLogicalTab(
      contents, tab_strip_->profile(), /*include_incognito=*/true, &error);
  if (activated.value_or(false)) {
    return true;
  }
  Refuse(ExtensionRefusalKind::kUnresolved,
         activated && !error.empty() ? std::string_view(error) : kUnresolved);
  return false;
}

tabs::TabInterface* TangentTabListGateway::PresentOrRollBack(
    tabs::TabInterface* inserted) {
  if (!inserted) {
    return nullptr;
  }
  // ActivateThroughWorkspace may fail only before it commits a presentation,
  // so removing the inserted tab restores the exact previous model. The
  // caller holds a topology barrier across insert and rollback, so a failed
  // call emits no extension events at all.
  if (ActivateThroughWorkspace(inserted)) {
    return inserted;
  }
  const int index = tab_strip_->GetIndexOfTab(inserted);
  if (index != TabStripModel::kNoTab) {
    tab_strip_->DetachAndDeleteWebContentsAt(index);
  }
  return nullptr;
}

void TangentTabListGateway::AddTabListInterfaceObserver(
    TabListInterfaceObserver* observer) {
  observers_.AddObserver(observer);
}

void TangentTabListGateway::RemoveTabListInterfaceObserver(
    TabListInterfaceObserver* observer) {
  observers_.RemoveObserver(observer);
}

int TangentTabListGateway::GetTabCount() const {
  return physical_.GetTabCount();
}

int TangentTabListGateway::GetActiveIndex() const {
  return physical_.GetActiveIndex();
}

tabs::TabInterface* TangentTabListGateway::GetActiveTab() {
  return physical_.GetActiveTab();
}

void TangentTabListGateway::ActivateTab(tabs::TabHandle tab) {
  switch (Classify(TabListMutation::kActivateTab, tab.Get())) {
    case TabListDisposition::kTranslate:
      ActivateThroughWorkspace(tab.Get());
      return;
    case TabListDisposition::kDelegate:
    case TabListDisposition::kRefuse:
      return;
  }
}

tabs::TabInterface* TangentTabListGateway::OpenTab(const GURL& url,
                                                   int index,
                                                   bool foreground) {
  const TabListMutation mutation = foreground
                                       ? TabListMutation::kOpenForegroundTab
                                       : TabListMutation::kOpenBackgroundTab;
  switch (Classify(mutation, nullptr)) {
    case TabListDisposition::kDelegate:
      return physical_.OpenTab(url, index, /*foreground=*/false);
    case TabListDisposition::kTranslate: {
      const ExtensionTopologyMutationBarrier barrier;
      return PresentOrRollBack(
          physical_.OpenTab(url, index, /*foreground=*/false));
    }
    case TabListDisposition::kRefuse:
      return nullptr;
  }
  NOTREACHED();
}

void TangentTabListGateway::SetOpenerForTab(tabs::TabHandle target,
                                            tabs::TabHandle opener) {
  if (Classify(TabListMutation::kSetOpenerForTab, target.Get()) ==
      TabListDisposition::kDelegate) {
    physical_.SetOpenerForTab(target, opener);
  }
}

tabs::TabInterface* TangentTabListGateway::GetOpenerForTab(
    tabs::TabHandle target) {
  return physical_.GetOpenerForTab(target);
}

tabs::TabInterface* TangentTabListGateway::InsertWebContentsAt(
    int index,
    std::unique_ptr<content::WebContents> web_contents,
    bool should_pin,
    std::optional<tab_groups::TabGroupId> group) {
  if (Classify(TabListMutation::kInsertWebContents, nullptr) ==
      TabListDisposition::kDelegate) {
    return physical_.InsertWebContentsAt(index, std::move(web_contents),
                                         should_pin, group);
  }
  return nullptr;
}

content::WebContents* TangentTabListGateway::DiscardTab(tabs::TabHandle tab) {
  if (Classify(TabListMutation::kDiscardTab, tab.Get()) ==
      TabListDisposition::kDelegate) {
    return physical_.DiscardTab(tab);
  }
  return nullptr;
}

tabs::TabInterface* TangentTabListGateway::DuplicateTab(tabs::TabHandle tab) {
  if (Classify(TabListMutation::kDuplicateTab, tab.Get()) !=
      TabListDisposition::kTranslate) {
    return nullptr;
  }
  // chrome::DuplicateTabAt inserts with ADD_ACTIVE, which would move the
  // host's active tab under a viewport that still displays the original.
  // Insert the clone in the background, then present it through the
  // workspace like any other activation.
  const int index = tab_strip_->GetIndexOfTab(tab.Get());
  if (index == TabStripModel::kNoTab ||
      !tab_strip_->delegate()->CanDuplicateContentsAt(index)) {
    return nullptr;
  }
  const bool pinned = tab_strip_->IsTabPinned(index);
  const ExtensionTopologyMutationBarrier barrier;
  const int inserted = tab_strip_->InsertWebContentsAt(
      index + 1, tab.Get()->GetContents()->Clone(),
      AddTabTypes::ADD_INHERIT_OPENER |
          (pinned ? AddTabTypes::ADD_PINNED : AddTabTypes::ADD_NONE));
  return PresentOrRollBack(tab_strip_->GetTabAtIndex(inserted));
}

tabs::TabInterface* TangentTabListGateway::GetTab(int index) {
  return physical_.GetTab(index);
}

int TangentTabListGateway::GetIndexOfTab(tabs::TabHandle tab) {
  return physical_.GetIndexOfTab(tab);
}

void TangentTabListGateway::HighlightTabs(
    tabs::TabHandle tab_to_activate,
    const std::set<tabs::TabHandle>& tabs) {
  const bool active_only =
      tabs.size() == 1 && tabs.contains(tab_to_activate);
  if (Classify(active_only ? TabListMutation::kHighlightActiveOnly
                           : TabListMutation::kHighlightMany,
               tab_to_activate.Get()) == TabListDisposition::kTranslate) {
    ActivateThroughWorkspace(tab_to_activate.Get());
  }
}

void TangentTabListGateway::MoveTab(tabs::TabHandle tab, int index) {
  if (Classify(TabListMutation::kMoveTab, tab.Get()) ==
      TabListDisposition::kDelegate) {
    physical_.MoveTab(tab, index);
  }
}

void TangentTabListGateway::CloseTab(tabs::TabHandle tab) {
  if (Classify(TabListMutation::kCloseTab, tab.Get()) ==
      TabListDisposition::kDelegate) {
    physical_.CloseTab(tab);
  }
}

std::unique_ptr<content::WebContents> TangentTabListGateway::DetachWebContents(
    tabs::TabHandle tab) {
  if (Classify(TabListMutation::kDetachWebContents, tab.Get()) ==
      TabListDisposition::kDelegate) {
    return physical_.DetachWebContents(tab);
  }
  return nullptr;
}

std::vector<tabs::TabInterface*> TangentTabListGateway::GetHighlightedTabs() {
  return physical_.GetHighlightedTabs();
}

std::vector<tabs::TabInterface*> TangentTabListGateway::GetAllTabs() {
  return physical_.GetAllTabs();
}

void TangentTabListGateway::PinTab(tabs::TabHandle tab) {
  if (Classify(TabListMutation::kPinTab, tab.Get()) ==
      TabListDisposition::kDelegate) {
    physical_.PinTab(tab);
  }
}

void TangentTabListGateway::UnpinTab(tabs::TabHandle tab) {
  if (Classify(TabListMutation::kUnpinTab, tab.Get()) ==
      TabListDisposition::kDelegate) {
    physical_.UnpinTab(tab);
  }
}

bool TangentTabListGateway::ContainsTabGroup(tab_groups::TabGroupId group_id) {
  return physical_.ContainsTabGroup(group_id);
}

std::vector<tab_groups::TabGroupId> TangentTabListGateway::ListTabGroups() {
  return physical_.ListTabGroups();
}

std::optional<split_tabs::SplitTabVisualData>
TangentTabListGateway::GetSplitTabVisualData(split_tabs::SplitTabId split_id) {
  return physical_.GetSplitTabVisualData(split_id);
}

std::set<split_tabs::SplitTabId> TangentTabListGateway::ListSplits() {
  return physical_.ListSplits();
}

std::optional<tab_groups::TabGroupVisualData>
TangentTabListGateway::GetTabGroupVisualData(tab_groups::TabGroupId group_id) {
  return physical_.GetTabGroupVisualData(group_id);
}

gfx::Range TangentTabListGateway::GetTabGroupTabIndices(
    tab_groups::TabGroupId group_id) {
  return physical_.GetTabGroupTabIndices(group_id);
}

std::optional<tab_groups::TabGroupId> TangentTabListGateway::CreateTabGroup(
    const std::vector<tabs::TabHandle>& tabs) {
  if (Classify(TabListMutation::kCreateTabGroup, nullptr) ==
      TabListDisposition::kDelegate) {
    return physical_.CreateTabGroup(tabs);
  }
  return std::nullopt;
}

std::optional<split_tabs::SplitTabId> TangentTabListGateway::CreateSplit(
    const std::vector<tabs::TabHandle>& tabs,
    const split_tabs::SplitTabVisualData& visual_data) {
  if (Classify(TabListMutation::kCreateSplit, nullptr) ==
      TabListDisposition::kDelegate) {
    return physical_.CreateSplit(tabs, visual_data);
  }
  return std::nullopt;
}

void TangentTabListGateway::SetTabGroupVisualData(
    tab_groups::TabGroupId group_id,
    const tab_groups::TabGroupVisualData& visual_data) {
  if (Classify(TabListMutation::kSetTabGroupVisualData, nullptr) ==
      TabListDisposition::kDelegate) {
    physical_.SetTabGroupVisualData(group_id, visual_data);
  }
}

std::optional<tab_groups::TabGroupId> TangentTabListGateway::AddTabsToGroup(
    std::optional<tab_groups::TabGroupId> group_id,
    const std::set<tabs::TabHandle>& tabs) {
  if (Classify(TabListMutation::kAddTabsToGroup, nullptr) ==
      TabListDisposition::kDelegate) {
    return physical_.AddTabsToGroup(group_id, tabs);
  }
  return std::nullopt;
}

void TangentTabListGateway::Ungroup(const std::set<tabs::TabHandle>& tabs) {
  if (Classify(TabListMutation::kUngroup, nullptr) ==
      TabListDisposition::kDelegate) {
    physical_.Ungroup(tabs);
  }
}

void TangentTabListGateway::Unsplit(split_tabs::SplitTabId split_id) {
  if (Classify(TabListMutation::kUnsplit, nullptr) ==
      TabListDisposition::kDelegate) {
    physical_.Unsplit(split_id);
  }
}

void TangentTabListGateway::MoveGroupTo(tab_groups::TabGroupId group_id,
                                        int index) {
  if (Classify(TabListMutation::kMoveGroupTo, nullptr) ==
      TabListDisposition::kDelegate) {
    physical_.MoveGroupTo(group_id, index);
  }
}

void TangentTabListGateway::MoveTabToWindow(tabs::TabHandle tab,
                                            SessionID destination_window_id,
                                            int destination_index) {
  if (Classify(TabListMutation::kMoveTabToWindow, tab.Get()) !=
      TabListDisposition::kTranslate) {
    return;
  }
  // Cross-space membership is a workspace transaction: the coordinator moves
  // only unclaimed tabs between same-profile space hosts and rolls back on
  // failure. Any other destination has no Tangent meaning.
  const InternalBrowserInfo* source =
      GetInternalBrowserInfo(browser_->GetSessionID().id());
  const InternalBrowserInfo* target =
      GetInternalBrowserInfo(destination_window_id.id());
  content::WebContents* contents = tab.Get() ? tab.Get()->GetContents() : nullptr;
  const base::Uuid* tab_id = contents ? TangentTabId::Get(contents) : nullptr;
  if (!source || source->role != InternalBrowserRole::kSpace || !target ||
      target->role != InternalBrowserRole::kSpace || !tab_id) {
    Refuse(ExtensionRefusalKind::kMove, kMoveTarget);
    return;
  }
  const ExtensionTopologyMutationBarrier barrier;
  const std::optional<workspace::ExternalSavedRowMoveOutcome> outcome =
      TangentWorkspaceService::GetInstance()
          ->TryMoveTabBetweenSpacesSynchronously(
              source->space_id, target->space_id, tab_id->AsLowercaseString(),
              destination_index < 0
                  ? std::nullopt
                  : std::make_optional(
                        static_cast<size_t>(destination_index)));
  if (outcome != workspace::ExternalSavedRowMoveOutcome::kCommitted) {
    Refuse(ExtensionRefusalKind::kMove,
           outcome == workspace::ExternalSavedRowMoveOutcome::kClaimedByViewport
               ? std::string_view("A displayed Tangent tab cannot be moved; "
                                  "nothing was changed.")
               : std::string_view("Tangent could not move the tab; nothing "
                                  "was changed."));
  }
}

bool TangentTabListGateway::MoveTabGroupToWindow(
    tab_groups::TabGroupId group_id,
    SessionID destination_window_id,
    int destination_index) {
  if (Classify(TabListMutation::kMoveTabGroupToWindow, nullptr) ==
      TabListDisposition::kDelegate) {
    return physical_.MoveTabGroupToWindow(group_id, destination_window_id,
                                          destination_index);
  }
  return false;
}

bool TangentTabListGateway::IsThisTabListEditable() {
  return physical_.IsThisTabListEditable();
}

bool TangentTabListGateway::IsClosingAllTabs() {
  return physical_.IsClosingAllTabs();
}

void TangentTabListGateway::OnTabAdded(TabListInterface& tab_list,
                                       tabs::TabInterface* tab,
                                       int index) {
  for (TabListInterfaceObserver& observer : observers_) {
    observer.OnTabAdded(*this, tab, index);
  }
}

void TangentTabListGateway::OnActiveTabChanged(TabListInterface& tab_list,
                                               tabs::TabInterface* tab) {
  for (TabListInterfaceObserver& observer : observers_) {
    observer.OnActiveTabChanged(*this, tab);
  }
}

void TangentTabListGateway::OnTabRemoved(TabListInterface& tab_list,
                                         tabs::TabInterface* tab,
                                         TabRemovedReason removed_reason) {
  for (TabListInterfaceObserver& observer : observers_) {
    observer.OnTabRemoved(*this, tab, removed_reason);
  }
}

void TangentTabListGateway::OnTabMoved(TabListInterface& tab_list,
                                       tabs::TabInterface* tab,
                                       int from_index,
                                       int to_index) {
  for (TabListInterfaceObserver& observer : observers_) {
    observer.OnTabMoved(*this, tab, from_index, to_index);
  }
}

void TangentTabListGateway::OnHighlightedTabsChanged(
    TabListInterface& tab_list,
    const std::set<tabs::TabInterface*>& highlighted_tabs) {
  for (TabListInterfaceObserver& observer : observers_) {
    observer.OnHighlightedTabsChanged(*this, highlighted_tabs);
  }
}

void TangentTabListGateway::OnWebContentsReplaced(
    TabListInterface& tab_list,
    tabs::TabInterface* tab,
    content::WebContents* old_contents,
    content::WebContents* new_contents) {
  for (TabListInterfaceObserver& observer : observers_) {
    observer.OnWebContentsReplaced(*this, tab, old_contents, new_contents);
  }
}

void TangentTabListGateway::OnAllTabsAreClosing(TabListInterface& tab_list) {
  for (TabListInterfaceObserver& observer : observers_) {
    observer.OnAllTabsAreClosing(*this);
  }
}

void TangentTabListGateway::OnTabListActiveChanged(TabListInterface& tab_list,
                                                   bool is_active) {
  for (TabListInterfaceObserver& observer : observers_) {
    observer.OnTabListActiveChanged(*this, is_active);
  }
}

}  // namespace tangent
