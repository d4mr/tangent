// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_EXTENSIONS_TANGENT_TAB_LIST_GATEWAY_H_
#define TANGENT_BROWSER_EXTENSIONS_TANGENT_TAB_LIST_GATEWAY_H_

#include <memory>
#include <optional>
#include <set>
#include <string_view>
#include <vector>

#include "base/memory/raw_ref.h"
#include "base/observer_list.h"
#include "chrome/browser/tab_list/tab_list_interface.h"
#include "chrome/browser/tab_list/tab_list_interface_observer.h"
#include "chrome/browser/ui/tabs/tab_list_bridge.h"
#include "tangent/browser/extensions/tab_list_mutation.h"
#include "ui/base/unowned_user_data/scoped_unowned_user_data.h"
#include "ui/base/unowned_user_data/unowned_user_data_host.h"

class BrowserWindowInterface;
class TabStripModel;

namespace tangent {

// Which kind of Tangent logical host `browser` is. `browser` must be a Tangent
// logical Browser (tangent::IsTangentLogicalBrowser).
TabListOwner TabListOwnerOf(const BrowserWindowInterface& browser);

// The TabListInterface of every Tangent logical Browser (space, favorites,
// sealed-Incognito viewport and Peek hosts), installed by
// BrowserWindowFeatures in place of the stock TabListBridge's registration.
// TabListInterface::From() is where extension code (and any other Chromium
// caller) resolves a Browser's tab list, so every mutation of a hidden host
// passes through ClassifyTabListMutation here, whichever API reached it.
//
// Reads answer from the physical model through a private stock TabListBridge
// that is never registered on the Browser. Observers are re-dispatched with
// this gateway as the tab list, so a callback that mutates through its
// `tab_list` argument cannot reach the bridge.
class TangentTabListGateway final : public TabListInterface,
                                    public TabListInterfaceObserver {
 public:
  TangentTabListGateway(BrowserWindowInterface& browser,
                        TabStripModel& tab_strip_model,
                        ui::UnownedUserDataHost& unowned_data_host);
  TangentTabListGateway(const TangentTabListGateway&) = delete;
  TangentTabListGateway& operator=(const TangentTabListGateway&) = delete;
  ~TangentTabListGateway() override;

  // Records `refusal` as the error of the extension function whose Run() is
  // on the stack and reports it as `kind` (ReportExtensionRefusal). With no
  // function running (a Chromium feature mutating a hidden host outside any
  // extension call) the refusal is logged; nothing was mutated either way.
  static void Refuse(ExtensionRefusalKind kind, std::string_view refusal);
  // TabListBridge's cross-window moves downcast the destination's tab list
  // to TabListBridge; a Tangent destination is refused before that cast.
  static void RefuseForeignInsertion();

  // TabListInterface:
  void AddTabListInterfaceObserver(TabListInterfaceObserver* observer) override;
  void RemoveTabListInterfaceObserver(
      TabListInterfaceObserver* observer) override;
  int GetTabCount() const override;
  int GetActiveIndex() const override;
  tabs::TabInterface* GetActiveTab() override;
  void ActivateTab(tabs::TabHandle tab) override;
  tabs::TabInterface* OpenTab(const GURL& url,
                              int index,
                              bool foreground) override;
  void SetOpenerForTab(tabs::TabHandle target, tabs::TabHandle opener) override;
  tabs::TabInterface* GetOpenerForTab(tabs::TabHandle target) override;
  tabs::TabInterface* InsertWebContentsAt(
      int index,
      std::unique_ptr<content::WebContents> web_contents,
      bool should_pin,
      std::optional<tab_groups::TabGroupId> group) override;
  content::WebContents* DiscardTab(tabs::TabHandle tab) override;
  tabs::TabInterface* DuplicateTab(tabs::TabHandle tab) override;
  tabs::TabInterface* GetTab(int index) override;
  int GetIndexOfTab(tabs::TabHandle tab) override;
  void HighlightTabs(tabs::TabHandle tab_to_activate,
                     const std::set<tabs::TabHandle>& tabs) override;
  std::vector<tabs::TabInterface*> GetHighlightedTabs() override;
  void MoveTab(tabs::TabHandle tab, int index) override;
  void CloseTab(tabs::TabHandle tab) override;
  std::unique_ptr<content::WebContents> DetachWebContents(
      tabs::TabHandle tab) override;
  std::vector<tabs::TabInterface*> GetAllTabs() override;
  void PinTab(tabs::TabHandle tab) override;
  void UnpinTab(tabs::TabHandle tab) override;
  bool ContainsTabGroup(tab_groups::TabGroupId group_id) override;
  std::vector<tab_groups::TabGroupId> ListTabGroups() override;
  std::set<split_tabs::SplitTabId> ListSplits() override;
  std::optional<tab_groups::TabGroupVisualData> GetTabGroupVisualData(
      tab_groups::TabGroupId group_id) override;
  std::optional<split_tabs::SplitTabVisualData> GetSplitTabVisualData(
      split_tabs::SplitTabId split_id) override;
  gfx::Range GetTabGroupTabIndices(tab_groups::TabGroupId group_id) override;
  std::optional<tab_groups::TabGroupId> CreateTabGroup(
      const std::vector<tabs::TabHandle>& tabs) override;
  std::optional<split_tabs::SplitTabId> CreateSplit(
      const std::vector<tabs::TabHandle>& tabs,
      const split_tabs::SplitTabVisualData& visual_data) override;
  void SetTabGroupVisualData(
      tab_groups::TabGroupId group_id,
      const tab_groups::TabGroupVisualData& visual_data) override;
  std::optional<tab_groups::TabGroupId> AddTabsToGroup(
      std::optional<tab_groups::TabGroupId> group_id,
      const std::set<tabs::TabHandle>& tabs) override;
  void Ungroup(const std::set<tabs::TabHandle>& tabs) override;
  void Unsplit(split_tabs::SplitTabId split_id) override;
  void MoveGroupTo(tab_groups::TabGroupId group_id, int index) override;
  void MoveTabToWindow(tabs::TabHandle tab,
                       SessionID destination_window_id,
                       int destination_index) override;
  bool MoveTabGroupToWindow(tab_groups::TabGroupId group_id,
                            SessionID destination_window_id,
                            int destination_index) override;
  bool IsThisTabListEditable() override;
  bool IsClosingAllTabs() override;

  // TabListInterfaceObserver (the private bridge's events, re-dispatched):
  void OnTabAdded(TabListInterface& tab_list,
                  tabs::TabInterface* tab,
                  int index) override;
  void OnActiveTabChanged(TabListInterface& tab_list,
                          tabs::TabInterface* tab) override;
  void OnTabRemoved(TabListInterface& tab_list,
                    tabs::TabInterface* tab,
                    TabRemovedReason removed_reason) override;
  void OnTabMoved(TabListInterface& tab_list,
                  tabs::TabInterface* tab,
                  int from_index,
                  int to_index) override;
  void OnHighlightedTabsChanged(
      TabListInterface& tab_list,
      const std::set<tabs::TabInterface*>& highlighted_tabs) override;
  void OnWebContentsReplaced(TabListInterface& tab_list,
                             tabs::TabInterface* tab,
                             content::WebContents* old_contents,
                             content::WebContents* new_contents) override;
  void OnAllTabsAreClosing(TabListInterface& tab_list) override;
  void OnTabListActiveChanged(TabListInterface& tab_list,
                              bool is_active) override;

 private:
  // Classifies `mutation` for `tab` (null for list-wide mutations). Records
  // the refusal when the verdict is kRefuse.
  TabListDisposition Classify(TabListMutation mutation,
                              tabs::TabInterface* tab);
  bool IsDisplayed(tabs::TabInterface* tab) const;
  // The translated activation: the workspace selection gateway for a
  // committed space, the host model alone for a background one.
  bool ActivateThroughWorkspace(tabs::TabInterface* tab);
  // Translated foreground insertion: `inserted` is already in the model in
  // the background; present it, or close it again so a failed call leaves
  // the complete previous state.
  tabs::TabInterface* PresentOrRollBack(tabs::TabInterface* inserted);

  const TabListOwner owner_;
  const raw_ref<BrowserWindowInterface> browser_;
  const raw_ref<TabStripModel> tab_strip_;

  // The stock bridge registers itself on this private host, never on the
  // Browser's, so TabListInterface::From() cannot return it. Declared before
  // `physical_` so it outlives the bridge's registration.
  ui::UnownedUserDataHost physical_host_;
  TabListBridge physical_;

  base::ObserverList<TabListInterfaceObserver> observers_;
  ui::ScopedUnownedUserData<TabListInterface> scoped_data_holder_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_EXTENSIONS_TANGENT_TAB_LIST_GATEWAY_H_
