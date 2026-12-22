// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/workspace/production_backends.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdlib>
#include <map>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/check.h"
#include "base/check_is_test.h"
#include "base/logging.h"
#include "base/memory/raw_ptr.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/resource_coordinator/tab_lifecycle_unit_external.h"
#include "chrome/browser/sessions/session_restore.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabrestore.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/desktop_browser_window_capabilities.h"
#include "chrome/browser/ui/tabs/split_tab_metrics.h"
#include "chrome/browser/ui/tabs/tab_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "content/public/browser/render_process_host.h"
#include "components/sessions/content/content_serialized_navigation_builder.h"
#include "components/sessions/core/serialized_navigation_entry.h"
#include "components/sessions/core/serialized_user_agent_override.h"
#include "components/split_tabs/split_tab_id.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "net/http/http_response_headers.h"
#include "tangent/browser/extensions/extension_api_adapter.h"
#include "tangent/browser/extensions/extension_topology.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/session/tangent_window_tag_controller.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/peek_navigation.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_layout.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/ui/views/tangent_peek_presentation.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"
#include "ui/base/page_transition_types.h"
#include "url/gurl.h"

namespace tangent::production {
namespace {
// PresentationBackend over the viewport's TransplantController. The native
// attach never focuses (docs/tab-model.md, "Operations"); Focus runs
// post-commit. Resolves the viewport's displayed tab by TangentTabId uuid — the
// coordinator stays browser-free and this backend reports the tab it actually
// attached. Tab-id lookup spans the committed space host AND the profile's
// favorites host: a favorite instance attaches from the favorites host with
// is_favorite reported back; only the space host participates in the
// host-active / nearest-by-index fallbacks (the favorites host's active tab is
// a focus follower — never a resolution input).
class ProductionPresentationBackend : public workspace::PresentationBackend {
public:
  void FailNextReplaceForTesting() override {
    CHECK_IS_TEST();
    fail_next_replace_for_testing_ = true;
  }

  void FailNextReplaceAndDetachForTesting() override {
    CHECK_IS_TEST();
    fail_next_replace_for_testing_ = true;
    fail_next_detach_for_testing_ = true;
  }

  void BeginModelMutationSuppression() override {
    ExtensionTopology::GetInstance()->BeginEmitSuppression();
  }

  void EndModelMutationSuppression() override {
    ExtensionTopology::GetInstance()->EndEmitSuppression();
  }

  bool Detach(const ViewportId &viewport_id) override {
    if (std::exchange(fail_next_detach_for_testing_, false)) {
      return false;
    }
    TangentBrowserView *view = ResolveViewportView(viewport_id.value());
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    if (!transplant) {
      return false;
    }
    return transplant->Detach();
  }

  PresentationReplaceResult
  Replace(const ViewportId &viewport_id, std::optional<HostHandle> old_host,
          std::optional<HostHandle> target_host, const ProfileKey &profile_key,
          std::optional<TabId> target_tab, bool require_target,
          const std::vector<TabId> &excluded_tabs) override {
    if (std::exchange(fail_next_replace_for_testing_, false)) {
      return {};
    }
    TangentBrowserView *view = ResolveViewportView(viewport_id.value());
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    if (!transplant) {
      LOG(ERROR) << "tangent-diag: presentation replace viewport="
                 << viewport_id.value() << " has "
                 << (view ? "no transplant controller" : "no live window");
      return {};
    }
    Browser *target =
        target_host
            ? TangentPresenterManager::GetInstance()->ResolveHostBrowser(
                  *target_host)
            : nullptr;
    // Lookup only, never creates: a favorites host exists once the profile's
    // first favorite materialized. A hostless committed space (no space host
    // yet) can still attach a favorite, which is why resolution does not
    // require `target`.
    Browser *favorites_host =
        TangentPresenterManager::GetInstance()
            ->GetFavoritesBrowserForProfileKey(profile_key.value());
    content::WebContents *contents = nullptr;
    bool resolved_favorite = false;
    Browser *attach_home = nullptr;
    const auto excluded = [&excluded_tabs](content::WebContents *candidate) {
      const base::Uuid *uuid = TangentTabId::Get(candidate);
      return uuid && std::ranges::contains(excluded_tabs,
                                           TabId(uuid->AsLowercaseString()));
    };
    // Resolves a requested tab id across the two structurally legal hosts. Ids
    // are unique across these two hosts within `profile_key`, so the ordinary
    // committed host lookup needs no exceptional outranking rule. Excluded
    // (claimed-elsewhere) instances are already filtered to that same profile
    // namespace and resolve to null.
    const auto resolve_by_id = [&](const TabId &tab) -> content::WebContents * {
      if (content::WebContents *in_host = ResolveTabInHost(target, tab)) {
        if (excluded(in_host)) {
          return nullptr;
        }
        resolved_favorite = false;
        attach_home = target;
        return in_host;
      }
      if (content::WebContents *in_favorites =
              ResolveTabInHost(favorites_host, tab)) {
        if (excluded(in_favorites)) {
          return nullptr;
        }
        resolved_favorite = true;
        attach_home = favorites_host;
        return in_favorites;
      }
      return nullptr;
    };
    if (require_target) {
      // SelectTab: exactly this tab or nothing. The coordinator already
      // rejected other-viewport claims; a vanished/excluded tab fails
      // closed with no native side effects.
      CHECK(target_tab.has_value());
      contents = resolve_by_id(*target_tab);
    } else {
      // Displayed-tab resolution chain: remembered/previous displayed tab
      // (either host), space-host active, nearest-by-index unclaimed.
      // Claimed-elsewhere tabs are skipped (a native contents view has one
      // parent).
      if (target_tab) {
        contents = resolve_by_id(*target_tab);
      }
      if (!contents && target) {
        TabStripModel *model = target->tab_strip_model();
        content::WebContents *active = model->GetActiveWebContents();
        if (IsPresentableContents(active) && !excluded(active)) {
          contents = active;
        }
        if (!contents) {
          const int active_index =
              model->active_index() == TabStripModel::kNoTab
                  ? 0
                  : model->active_index();
          int best_distance = -1;
          for (int index = 0; index < model->count(); ++index) {
            content::WebContents *candidate = model->GetWebContentsAt(index);
            if (!IsPresentableContents(candidate) || excluded(candidate)) {
              continue;
            }
            const int distance = std::abs(index - active_index);
            if (best_distance < 0 || distance < best_distance) {
              best_distance = distance;
              contents = candidate;
            }
          }
        }
        if (contents) {
          resolved_favorite = false;
          attach_home = target;
        }
      }
    }
    VLOG(1) << "tangent-diag: presentation replace viewport="
            << viewport_id.value() << " requested_tab="
            << (target_tab ? target_tab->value() : std::string("none"))
            << " require_target=" << require_target
            << " resolved_contents=" << contents
            << " resolved_favorite=" << resolved_favorite
            << " target_session=" << (target ? target->GetSessionID().id() : -1)
            << " host_tabs="
            << (target ? target->tab_strip_model()->count() : -1)
            << " host_active="
            << (target ? target->tab_strip_model()->GetActiveWebContents()
                       : nullptr)
            << " fallback_used="
            << (contents && target_tab &&
                contents != ResolveTabInHost(target, *target_tab) &&
                contents != ResolveTabInHost(favorites_host, *target_tab));
    if (!contents) {
      if (require_target) {
        // Discriminator: a SelectTab that fails here after a discard means
        // the requested TangentTabId no longer resolves in either host
        // (identity lost across a contents-replace).
        VLOG(1) << "tangent-diag: presentation replace FAILED-CLOSED "
                   "(required tab unresolvable) viewport="
                << viewport_id.value();
        return {};
      }
      // Detach-only: an empty (or hostless / fully claimed-elsewhere) space
      // presents Landing — the GPUI empty state owns the island.
      PresentationReplaceResult landing;
      landing.success = transplant->Detach();
      landing.previous_restored = landing.success;
      return landing;
    }
    // Split resolution: when the resolved tab IsSplit in the committed SPACE
    // host, present BOTH split tabs in host visual order with the resolved tab
    // as active pane. Space-host-only by construction: a favorites-host
    // instance never resolves a split (splits never form around a displayed
    // favorite), and the split FACT (membership, visual data) stays the host
    // TabStripModel's — this only projects it.
    if (!resolved_favorite && target && attach_home == target) {
      TabStripModel *model = target->tab_strip_model();
      const int index = model->GetIndexOfWebContents(contents);
      const std::optional<split_tabs::SplitTabId> split_id =
          index == TabStripModel::kNoTab ? std::nullopt
                                         : model->GetSplitForTab(index);
      split_tabs::SplitTabData *split_data =
          split_id ? model->GetSplitData(*split_id) : nullptr;
      const std::vector<tabs::TabInterface *> split_members =
          split_data ? split_data->ListTabs()
                     : std::vector<tabs::TabInterface *>();
      if (split_members.size() >= 2 && split_members.size() <= workspace::kMaxSplitPanes) {
        std::vector<TransplantPane> panes;
        DisplayedSplit shown{TabId(split_id->ToString()), {}, -1};
        for (auto* member : split_members) {
          auto* page = member->GetContents();
          if (!IsPresentableContents(page) || excluded(page)) {
            return {};
          }
          if (page == contents) {
            shown.active_pane = static_cast<int>(panes.size());
          }
          panes.push_back({page, target});
          shown.panes.push_back({TabId(TangentTabId::GetOrCreate(page).AsLowercaseString()), false});
        }
        PresentationReplaceResult result;
        if (shown.active_pane < 0 || !transplant->ReplaceAttachedSplit(
                panes, shown.active_pane, split_data->visual_data()->split_ratio(),
                &result.previous_restored)) {
          return result;
        }
        result.success = true;
        result.displayed_split = std::move(shown);
        return result;
      }
      if (split_id) {
        // The split exists but its other pane is unpresentable or displayed
        // by another viewport (no steal — display exclusivity spans every
        // pane). Fail safe to a Single of the resolved tab; the next refresh
        // re-resolves once the claim clears.
        VLOG(1) << "tangent-diag: split " << split_id->ToString()
                << " not presentable as two panes (other pane claimed or "
                   "gone); presenting the resolved tab as Single";
      }
    }
    bool previous_restored = true;
    if (!transplant->ReplaceAttached(contents, attach_home,
                                     &previous_restored)) {
      LOG(ERROR) << "tangent-diag: presentation replace viewport="
                 << viewport_id.value() << " could not attach contents="
                 << contents;
      PresentationReplaceResult failed;
      failed.previous_restored = previous_restored;
      return failed;
    }
    // `contents` was resolved by uuid or taken from a host model whose
    // replacement seam (TangentTabId::AboutToBeDiscarded, the first discard
    // hook) runs before any deferred refresh reaches here, so GetOrCreate can
    // only mint an id for a genuinely fresh tab.
    PresentationReplaceResult single_result;
    single_result.success = true;
    single_result.displayed_tab = workspace::DisplayedTab{
        TabId(TangentTabId::GetOrCreate(contents).AsLowercaseString()),
        resolved_favorite};
    return single_result;
  }

  PresentationReplaceResult CreateSplit(
      const ViewportId& viewport_id,
      HostHandle host,
      const ProfileKey& profile_key,
      const TabId& anchor,
      const TabId& other,
      std::optional<SplitSide> side,
      const std::vector<TabId>& excluded) override {
    return CreateSplitForTabs(viewport_id, host, profile_key, anchor, other,
                              side, excluded, /*allow_background_anchor=*/false,
                              /*place_at_target=*/false);
  }

  PresentationReplaceResult CreateSplitAtTarget(
      const ViewportId& viewport_id,
      HostHandle host,
      const ProfileKey& profile_key,
      const TabId& anchor,
      const TabId& other,
      std::optional<SplitSide> side,
      const std::vector<TabId>& excluded) override {
    return CreateSplitForTabs(viewport_id, host, profile_key, anchor, other,
                              side, excluded, /*allow_background_anchor=*/false,
                              /*place_at_target=*/true);
  }

  PresentationReplaceResult CreateSplitActivatingTarget(
      const ViewportId& viewport_id,
      HostHandle host,
      const ProfileKey& profile_key,
      const TabId& anchor,
      const TabId& other,
      std::optional<SplitSide> side,
      const std::vector<TabId>& excluded) override {
    return CreateSplitForTabs(viewport_id, host, profile_key, anchor, other,
                              side, excluded, /*allow_background_anchor=*/false,
                              /*place_at_target=*/false,
                              /*joining_active=*/true);
  }

  bool HasRoomForAnotherPane(
      const ViewportId& viewport_id,
      HostHandle host,
      const ProfileKey& profile_key,
      const workspace::DisplayedPresentation& shown) override {
    TangentBrowserView* view = ResolveViewportView(viewport_id.value());
    const TangentBrowserViewLayout* layout =
        view ? view->GetTangentLayout() : nullptr;
    if (!layout) {
      return false;
    }
    const auto* displayed_split = std::get_if<DisplayedSplit>(&shown);
    if (!displayed_split) {
      return layout->HasRoomForPanes(2, /*stacked=*/false);
    }
    Browser* browser = ResolveHostOwnedBy(host, profile_key);
    const auto split = browser ? ResolveModelSplit(browser, *displayed_split, {})
                               : std::nullopt;
    return split && layout->HasRoomForPanes(
                        static_cast<int>(split->panes.size()) + 1,
                        split->visual.split_layout() ==
                            split_tabs::SplitTabLayout::kStacked);
  }

  bool IsTabLive(const ProfileKey& profile_key, const TabId& tab_id) override {
    const base::Uuid id = base::Uuid::ParseLowercase(tab_id.value());
    content::WebContents* contents =
        id.is_valid() ? TangentTabId::FindLive(profile_key.value(), id)
                      : nullptr;
    return IsPresentableContents(contents) &&
           tabs::TabInterface::MaybeGetFromContents(contents);
  }

  PresentationReplaceResult CreateSplitWithTabs(
      const ViewportId& viewport_id,
      HostHandle host,
      const ProfileKey& profile_key,
      const TabId& anchor,
      const TabId& other,
      std::optional<SplitSide> side,
      const std::vector<TabId>& excluded) override {
    return CreateSplitForTabs(viewport_id, host, profile_key, anchor, other,
                              side, excluded, /*allow_background_anchor=*/true,
                              /*place_at_target=*/false);
  }

  PresentationReplaceResult CreateSplitForTabs(
      const ViewportId& viewport_id,
      HostHandle host,
      const ProfileKey& profile_key,
      const TabId& anchor,
      const TabId& other,
      std::optional<SplitSide> side,
      const std::vector<TabId>& excluded,
      bool allow_background_anchor,
      bool place_at_target = false,
      bool joining_active = false) {
    Browser* browser = ResolveHostOwnedBy(host, profile_key);
    if (!browser || std::ranges::contains(excluded, anchor) ||
        std::ranges::contains(excluded, other)) {
      return {};
    }
    return FormSplit(viewport_id, browser, ResolveTabInHost(browser, anchor),
                     anchor, ResolveTabInHost(browser, other), other, side,
                     joining_active,
                     split_tabs::SplitTabCreatedSource::kTabContextMenu,
                     allow_background_anchor, place_at_target);
  }

  bool SetSplitRatio(const ViewportId &viewport_id, HostHandle host,
                     const ProfileKey &profile_key,
                     const DisplayedSplit &displayed_split,
                     double ratio) override {
    Browser *browser = ResolveHostOwnedBy(host, profile_key);
    const std::optional<ModelSplit> split =
        browser ? ResolveModelSplit(browser, displayed_split, {})
                : std::nullopt;
    TransplantController *transplant = ShownSplitTransplant(viewport_id, split);
    if (!split || split->panes.size() != 2 || !transplant || !std::isfinite(ratio) || ratio <= 0.0 ||
        ratio >= 1.0 || std::exchange(fail_next_replace_for_testing_, false)) {
      return false;
    }
    split_tabs::SplitTabData *data = split->model->GetSplitData(split->id);
    const double old_ratio = data->visual_data()->split_ratio();
    const std::vector<TransplantPane> panes{
        TransplantPane{split->panes[0].contents.get(), browser},
        TransplantPane{split->panes[1].contents.get(), browser}};
    // The attached split re-requested: the presenter adopts the ratio with
    // no re-attach and re-reads both panes.
    if (!transplant->ReplaceAttachedSplit(panes, displayed_split.active_pane,
                                          ratio)) {
      return false;
    }
    split->model->UpdateSplitRatio(split->id, ratio);
    data = split->model->GetSplitData(split->id);
    if (data && data->visual_data()->split_ratio() == ratio) {
      return true;
    }
    // The model did not take it: the old ratio stands in both.
    LOG(ERROR) << "tangent-diag: split ratio " << ratio
               << " did not read back for split " << split->id.ToString();
    if (data) {
      split->model->UpdateSplitRatio(split->id, old_ratio);
    }
    transplant->ReplaceAttachedSplit(panes, displayed_split.active_pane,
                                     old_ratio);
    return false;
  }

  PresentationReplaceResult
  SwapSplit(const ViewportId &viewport_id, HostHandle host,
            const ProfileKey &profile_key,
            const DisplayedSplit &displayed_split,
            const std::vector<TabId> &excluded_tabs) override {
    Browser *browser = ResolveHostOwnedBy(host, profile_key);
    const std::optional<ModelSplit> split =
        browser ? ResolveModelSplit(browser, displayed_split, excluded_tabs)
                : std::nullopt;
    TransplantController *transplant = ShownSplitTransplant(viewport_id, split);
    if (!split || split->panes.size() != 2 || !transplant ||
        std::exchange(fail_next_replace_for_testing_, false)) {
      return {};
    }
    TabStripModel *model = split->model.get();
    const double ratio =
        model->GetSplitData(split->id)->visual_data()->split_ratio();
    const double swapped_ratio = 1.0 - ratio;
    const int swapped_active = 1 - displayed_split.active_pane;
    // Native first: the presenter re-attaches in the new order and reads
    // both panes back; on failure it has already restored the old order.
    bool previous_restored = true;
    if (!transplant->ReplaceAttachedSplit(
            {TransplantPane{split->panes[1].contents.get(), browser},
             TransplantPane{split->panes[0].contents.get(), browser}},
            swapped_active, swapped_ratio, &previous_restored)) {
      PresentationReplaceResult failed;
      failed.previous_restored = previous_restored;
      return failed;
    }
    // Sizes follow the tabs: the order reverses and pane 0's share becomes
    // the old pane 1's.
    model->ReverseTabsInSplit(split->id);
    model->UpdateSplitRatio(split->id, swapped_ratio);
    auto *data = model->ContainsSplit(split->id)
                     ? model->GetSplitData(split->id)
                     : nullptr;
    const std::vector<tabs::TabInterface *> order =
        data ? data->ListTabs() : std::vector<tabs::TabInterface *>();
    if (order.size() != 2 || order[0]->GetContents() != split->panes[1].contents ||
        order[1]->GetContents() != split->panes[0].contents ||
        data->visual_data()->split_ratio() != swapped_ratio) {
      // The model did not reverse: put the old order back in both and
      // report the failure with what the read-back shows.
      LOG(ERROR) << "tangent-diag: split swap did not read back for split "
                 << split->id.ToString();
      if (order.size() == 2 && order[0]->GetContents() == split->panes[1].contents) {
        model->ReverseTabsInSplit(split->id);
      }
      if (data) {
        model->UpdateSplitRatio(split->id, ratio);
      }
      PresentationReplaceResult failed;
      failed.previous_restored = transplant->ReplaceAttachedSplit(
          {TransplantPane{split->panes[0].contents.get(), browser},
           TransplantPane{split->panes[1].contents.get(), browser}},
          displayed_split.active_pane, ratio);
      return failed;
    }
    PresentationReplaceResult result;
    result.success = true;
    result.displayed_split = DisplayedSplit{
        displayed_split.split_id,
        {displayed_split.panes[1], displayed_split.panes[0]},
        swapped_active};
    return result;
  }

  PresentationReplaceResult
  OpenUrlInSplit(const ViewportId &viewport_id, HostHandle host,
                 const ProfileKey &profile_key, const TabId &anchor_tab,
                 const std::string &url, SplitSide side, bool opened_active,
                 const std::vector<TabId> &excluded_tabs) override {
    Browser *browser = ResolveHostOwnedBy(host, profile_key);
    const GURL gurl(url);
    content::WebContents *anchor =
        browser ? ResolveTabInHost(browser, anchor_tab) : nullptr;
    TabStripModel *model = browser ? browser->tab_strip_model() : nullptr;
    const int anchor_index =
        model ? model->GetIndexOfWebContents(anchor) : TabStripModel::kNoTab;
    TangentBrowserView *view = ResolveViewportView(viewport_id.value());
    // Every refusal is decided before the tab opens, so it has no effect.
    if (!anchor || !gurl.is_valid() || anchor_index == TabStripModel::kNoTab ||
        model->GetSplitForTab(anchor_index) ||
        std::ranges::contains(excluded_tabs, anchor_tab) || !view ||
        !view->transplant_controller() ||
        view->transplant_controller()->transplanted_contents() != anchor) {
      return {};
    }
    // Prepare: the new tab, in the background, already on its side of the
    // anchor so the split forms with no move.
    content::WebContents *opened = chrome::AddAndReturnTabAt(
        browser, gurl,
        side == SplitSide::kLeft ? anchor_index : anchor_index + 1,
        /*foreground=*/false);
    if (!opened) {
      return {};
    }
    const TabId opened_tab(TangentTabId::GetOrCreate(opened).AsLowercaseString());
    PresentationReplaceResult formed =
        Profile::FromBrowserContext(opened->GetBrowserContext()) ==
                browser->GetProfile()
            ? FormSplit(viewport_id, browser, anchor, anchor_tab, opened,
                        opened_tab, side, opened_active,
                        split_tabs::SplitTabCreatedSource::kNewTabButton)
            : PresentationReplaceResult{};
    if (!formed.success && !CloseOpenedTab(browser, opened_tab)) {
      LOG(ERROR) << "tangent-diag: split-open-url could not close the tab it "
                    "opened after the split failed to form";
    }
    return formed;
  }

  bool UndoOpenUrlInSplit(const ViewportId &viewport_id, HostHandle host,
                          const ProfileKey &profile_key,
                          const DisplayedSplit &created,
                          const TabId &anchor_tab,
                          const std::vector<TabId> &excluded_tabs) override {
    Browser *browser = ResolveHostOwnedBy(host, profile_key);
    const int anchor_pane = created.panes[0].tab_id == anchor_tab   ? 0
                            : created.panes[1].tab_id == anchor_tab ? 1
                                                                    : -1;
    if (!browser || anchor_pane < 0) {
      return false;
    }
    // Dissolve to the anchor, whichever pane the opened tab made active.
    DisplayedSplit to_anchor = created;
    to_anchor.active_pane = anchor_pane;
    const PresentationReplaceResult single =
        CloseSplit(viewport_id, host, profile_key, to_anchor, excluded_tabs);
    const bool closed =
        CloseOpenedTab(browser, created.panes[1 - anchor_pane].tab_id);
    return single.success && single.displayed_tab &&
           single.displayed_tab->tab_id == anchor_tab && closed;
  }
  PresentationReplaceResult
  CloseSplit(const ViewportId &viewport_id, HostHandle host,
             const ProfileKey &profile_key,
             const DisplayedSplit &displayed_split,
             const std::vector<TabId> &excluded_tabs) override {
    Browser *browser = ResolveHostOwnedBy(host, profile_key);
    const auto split = browser ? ResolveModelSplit(browser, displayed_split, excluded_tabs) : std::nullopt;
    if (!split) {
      return {};
    }
    auto* model = split->model.get();
    auto* active = split->panes[displayed_split.active_pane].contents.get();
    TangentBrowserView *view = ResolveViewportView(viewport_id.value());
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    if (!transplant || std::exchange(fail_next_replace_for_testing_, false)) {
      return {};
    }
    // ReplaceAttached succeeds only on a read-back receipt showing the
    // Single; on failure it has already restored (and read back) the split.
    bool previous_restored = true;
    if (!transplant->ReplaceAttached(active, browser, &previous_restored)) {
      PresentationReplaceResult failed;
      failed.previous_restored = previous_restored;
      return failed;
    }

    // Native Single is observable and checked before the authoritative split
    // membership changes, so a failed close has no model state to restore.
    model->RemoveSplit(split->id);
    if (model->ContainsSplit(split->id)) {
      PresentationReplaceResult failed;
      failed.previous_restored = transplant->ReplaceAttachedSplit(
          split->panes, displayed_split.active_pane, transplant->split_ratio());
      return failed;
    }

    PresentationReplaceResult result;
    result.success = true;
    result.displayed_tab = displayed_split.panes[displayed_split.active_pane];
    return result;
  }

  // Resolve the complete host order, including every display exclusion.
  struct ModelSplit {
    raw_ptr<TabStripModel> model;
    split_tabs::SplitTabId id;
    std::vector<TransplantPane> panes;
    split_tabs::SplitTabVisualData visual;
  };
  std::optional<ModelSplit>
  ResolveModelSplit(Browser *browser, const DisplayedSplit &shown,
                    const std::vector<TabId> &excluded_tabs) {
    if (shown.panes.size() < 2 || shown.panes.size() > workspace::kMaxSplitPanes ||
        static_cast<size_t>(shown.active_pane) >= shown.panes.size()) {
      return std::nullopt;
    }
    auto* model = browser->tab_strip_model();
    std::vector<TransplantPane> panes;
    for (const auto& pane : shown.panes) {
      auto* page = ResolveTabInHost(browser, pane.tab_id);
      if (!page || std::ranges::contains(excluded_tabs, pane.tab_id)) {
        return std::nullopt;
      }
      panes.push_back({page, browser});
    }
    const auto id = model->GetSplitForTab(model->GetIndexOfWebContents(panes.front().contents));
    const auto* data = id ? model->GetSplitData(*id) : nullptr;
    if (!data || id->ToString() != shown.split_id.value() ||
        !std::ranges::equal(data->ListTabs(), panes, [](auto* tab, const auto& pane) {
          return tab->GetContents() == pane.contents;
        })) {
      return std::nullopt;
    }
    return ModelSplit{model, *id, std::move(panes), *data->visual_data()};
  }

  TransplantController *
  ShownSplitTransplant(const ViewportId &viewport_id,
                       const std::optional<ModelSplit> &split) {
    TangentBrowserView *view = ResolveViewportView(viewport_id.value());
    auto* transplant = view ? view->transplant_controller() : nullptr;
    if (!split || !transplant || transplant->pane_count() != split->panes.size()) {
      return nullptr;
    }
    for (size_t i = 0; i < split->panes.size(); ++i) {
      if (transplant->pane_contents(i) != split->panes[i].contents ||
          !transplant->pane_is_attached(i)) {
        return nullptr;
      }
    }
    return transplant;
  }

  // The split anchor is the requesting viewport's attached Single or an
  // explicitly supplied tab. The host can be active in a different window.
  // The joining tab takes the requested side of the anchor
  // (nullopt keeps tab order) and its pane is active when `joining_active`.
  // Native first: both panes attach in the requested order and read back;
  // then the model moves `joining` next to the anchor if the order needs it
  // and commits AddToNewSplit. A failure before the model commit leaves the
  // model untouched and the Single restored by the presenter.
  PresentationReplaceResult FormSplit(const ViewportId& viewport_id,
                                      Browser* browser,
                                      content::WebContents* anchor,
                                      const TabId& anchor_tab,
                                      content::WebContents* joining,
                                      const TabId& joining_tab,
                                      std::optional<SplitSide> side,
                                      bool joining_active,
                                      split_tabs::SplitTabCreatedSource source,
                                      bool allow_background_anchor = false,
                                      bool place_at_target = false) {
    TabStripModel *model = browser->tab_strip_model();
    const int anchor_index = model->GetIndexOfWebContents(anchor);
    const int joining_index = model->GetIndexOfWebContents(joining);
    if (!anchor || !joining || anchor == joining ||
        anchor_index == TabStripModel::kNoTab ||
        joining_index == TabStripModel::kNoTab ||
        model->GetSplitForTab(anchor_index) ||
        model->GetSplitForTab(joining_index)) {
      return {};
    }
    if (allow_background_anchor &&
        (model->IsTabPinned(anchor_index) !=
             model->IsTabPinned(joining_index) ||
         model->GetTabGroupForTab(anchor_index) !=
             model->GetTabGroupForTab(joining_index))) {
      return {};
    }
    const auto selection = allow_background_anchor
                               ? std::make_optional(CaptureSelection(model))
                               : std::nullopt;
    const bool joining_left =
        side ? *side == SplitSide::kLeft : joining_index < anchor_index;
    const int anchor_target_index =
        joining_left ? (anchor_index < joining_index ? joining_index
                                                     : joining_index + 1)
                     : (anchor_index < joining_index ? joining_index - 1
                                                     : joining_index);
    const bool needs_move = place_at_target
                                ? (anchor_target_index != anchor_index)
                                : (joining_left != (joining_index < anchor_index));
    // A move across the pinned boundary would not land beside the anchor,
    // so a side that needs one there is refused rather than approximated.
    if (needs_move &&
        model->IsTabPinned(anchor_index) != model->IsTabPinned(joining_index)) {
      return {};
    }

    TangentBrowserView *view = ResolveViewportView(viewport_id.value());
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    if (!transplant ||
        (!allow_background_anchor &&
         transplant->transplanted_contents() != anchor) ||
        std::exchange(fail_next_replace_for_testing_, false)) {
      return {};
    }

    // AddToNewSplit keeps the two tabs' relative order, so the requested
    // order is the visual order once `joining` sits on its side. Verify the
    // fallible native effect in that order before the split fact exists.
    const std::vector<TransplantPane> panes =
        joining_left ? std::vector{TransplantPane{joining, browser},
                                  TransplantPane{anchor, browser}}
                     : std::vector{TransplantPane{anchor, browser},
                                  TransplantPane{joining, browser}};
    const int joining_pane = joining_left ? 0 : 1;
    const int active_pane = joining_active ? joining_pane : 1 - joining_pane;
    constexpr double kInitialSplitRatio = 0.5;
    bool previous_restored = true;
    // ReplaceAttachedSplit succeeds only on a read-back receipt showing both
    // panes; on failure it has already restored (and read back) the Single.
    if (!transplant->ReplaceAttachedSplit(
            panes, active_pane, kInitialSplitRatio, &previous_restored)) {
      PresentationReplaceResult failed;
      failed.previous_restored = previous_restored;
      return failed;
    }

    content::WebContents* const selected = model->GetActiveWebContents();
    int joining_at = joining_index;
    if (needs_move) {
      if (place_at_target) {
        // Move the dragged (`anchor`) tab beside the drop target (`joining`)
        // so the formed split stays at the target's exact position in the
        // sidebar instead of teleporting the target to the dragged tab's old
        // slot.
        const int anchor_now = model->MoveWebContentsAt(
            anchor_index, anchor_target_index, /*select_after_move=*/false);
        joining_at = model->GetIndexOfWebContents(joining);
        if (joining_at != anchor_now + (joining_left ? -1 : 1) ||
            model->GetActiveWebContents() != selected) {
          LOG(ERROR) << "tangent-diag: split target-place move did not land "
                        "beside the target; restoring the single tab";
          model->MoveWebContentsAt(anchor_now, anchor_index,
                                   /*select_after_move=*/false);
          PresentationReplaceResult failed;
          failed.previous_restored =
              transplant->ReplaceAttached(anchor, browser) &&
              model->GetIndexOfWebContents(anchor) == anchor_index;
          return failed;
        }
      } else {
        // Removing `joining` and inserting it at the anchor's index lands it
        // immediately before the anchor (it was after) or after it (it was
        // before). The selection follows its contents across the move.
        joining_at = model->MoveWebContentsAt(joining_index, anchor_index,
                                              /*select_after_move=*/false);
        const int anchor_now = model->GetIndexOfWebContents(anchor);
        if (joining_at != anchor_now + (joining_left ? -1 : 1) ||
            model->GetActiveWebContents() != selected) {
          LOG(ERROR) << "tangent-diag: split side move did not land beside the "
                        "anchor; restoring the single tab";
          model->MoveWebContentsAt(joining_at, joining_index,
                                   /*select_after_move=*/false);
          PresentationReplaceResult failed;
          failed.previous_restored =
              transplant->ReplaceAttached(anchor, browser) &&
              model->GetIndexOfWebContents(joining) == joining_index;
          return failed;
        }
      }
    }

    // The model commit is now infallible under the coordinator's synchronous
    // FIFO dispatch. Keeping it after native verification also confines
    // RecordSplitTabCreated/LogSplitViewCreatedUKM to successful creates.
    // Chromium's one-index overload silently pairs with active_index().
    // Resolve both indices after the move, even for a displayed anchor.
    const split_tabs::SplitTabId split_id = SplitParticipants(*anchor, *joining).Commit(
        *model,
        split_tabs::SplitTabVisualData(split_tabs::SplitTabLayout::kSideBySide,
                                       kInitialSplitRatio),
        source);
    split_tabs::SplitTabData *committed = model->GetSplitData(split_id);
    CHECK(committed);
    const std::vector<tabs::TabInterface *> committed_tabs =
        committed->ListTabs();
    CHECK_EQ(committed_tabs.size(), 2u);
    CHECK_EQ(committed_tabs[0]->GetContents(), panes[0].contents);
    CHECK_EQ(committed_tabs[1]->GetContents(), panes[1].contents);
    CHECK(model->GetSplitForTab(
              model->GetIndexOfWebContents(panes[0].contents)) == split_id);
    CHECK(model->GetSplitForTab(
              model->GetIndexOfWebContents(panes[1].contents)) == split_id);

    const auto displayed_for = [&](content::WebContents *contents) {
      return DisplayedTab{contents == anchor ? anchor_tab : joining_tab,
                          /*is_favorite=*/false};
    };
    PresentationReplaceResult result;
    result.success = true;
    result.displayed_split = DisplayedSplit{
        TabId(split_id.ToString()),
        {displayed_for(panes[0].contents), displayed_for(panes[1].contents)},
        active_pane};
    if (selection) {
      result.split_original_indices =
          joining_left ? std::array{joining_index, anchor_index}
                       : std::array{anchor_index, joining_index};
      result.split_original_selection = *selection;
    }
    return result;
  }

  static split_tabs::SplitTabLayout ModelLayout(workspace::SplitLayout layout) {
    return layout == workspace::SplitLayout::kStacked
               ? split_tabs::SplitTabLayout::kStacked
               : split_tabs::SplitTabLayout::kSideBySide;
  }

  bool SetSplitLayout(const ViewportId &viewport_id, HostHandle host,
                      const ProfileKey &profile_key,
                      const DisplayedSplit &displayed_split,
                      workspace::SplitLayout layout) override {
    Browser *browser = ResolveHostOwnedBy(host, profile_key);
    const std::optional<ModelSplit> split =
        browser ? ResolveModelSplit(browser, displayed_split, {})
                : std::nullopt;
    TransplantController *transplant = ShownSplitTransplant(viewport_id, split);
    if (!split || !transplant ||
        std::exchange(fail_next_replace_for_testing_, false)) {
      return false;
    }
    split_tabs::SplitTabData *data = split->model->GetSplitData(split->id);
    const split_tabs::SplitTabLayout old_layout =
        data->visual_data()->split_layout();
    const split_tabs::SplitTabLayout new_layout = ModelLayout(layout);
    // The presenter holds no layout: the view re-pushes pane facts read from
    // this model fact and GPUI's page layout re-places both panes. The model
    // read-back is the receipt.
    split->model->UpdateSplitLayout(split->id, new_layout, std::nullopt);
    data = split->model->GetSplitData(split->id);
    if (data && data->visual_data()->split_layout() == new_layout) {
      return true;
    }
    LOG(ERROR) << "tangent-diag: split layout did not read back for split "
               << split->id.ToString();
    if (data) {
      split->model->UpdateSplitLayout(split->id, old_layout, std::nullopt);
    }
    return false;
  }

  // Keep the collection alive, including during rollback. A successful call
  // must prove both strip position and the complete ordered membership.
  bool MoveSplitMember(const ModelSplit& split, content::WebContents* incoming,
                       int destination, TabStripModel::SplitMembership membership,
                       const std::vector<TransplantPane>& expected) {
    auto* model = split.model.get();
    const int from = model->GetIndexOfWebContents(incoming);
    if (!model->ContainsIndex(from) || !model->ContainsSplit(split.id)) {
      return false;
    }
    const bool joining = membership == TabStripModel::SplitMembership::kJoin;
    // A refused join has no model effect. Verify the old state below.
    if (joining || model->GetSplitForTab(from) == split.id) {
      if (!model->MoveTabForSplit(split.id, model->GetTabAtIndex(from)->GetHandle(),
                                  destination, membership)) {
        return false;
      }
    }
    if (!model->ContainsSplit(split.id) ||
        model->GetIndexOfWebContents(incoming) != destination ||
        (!joining && model->GetSplitForTab(destination))) {
      return false;
    }
    auto* data = model->GetSplitData(split.id);
    return data->visual_data()->split_layout() == split.visual.split_layout() &&
           data->visual_data()->split_ratio() == split.visual.split_ratio() &&
           std::ranges::equal(data->ListTabs(), expected,
                              [](auto* tab, const auto& pane) {
                                return tab->GetContents() == pane.contents;
                              });
  }

  PresentationReplaceResult InsertSplitPane(
      const ViewportId& viewport_id, HostHandle host, const ProfileKey& profile_key,
      const DisplayedSplit& original, int at, const TabId& joining,
      const std::vector<TabId>& excluded) override {
    auto* browser = ResolveHostOwnedBy(host, profile_key);
    auto split = browser ? ResolveModelSplit(browser, original, excluded) : std::nullopt;
    auto* transplant = ShownSplitTransplant(viewport_id, split);
    auto* incoming = browser ? ResolveTabInHost(browser, joining) : nullptr;
    if (!transplant || !IsPresentableContents(incoming) ||
        std::ranges::contains(excluded, joining) ||
        original.panes.size() >= workspace::kMaxSplitPanes ||
        static_cast<size_t>(at) > original.panes.size() ||
        std::exchange(fail_next_replace_for_testing_, false)) {
      return {};
    }
    auto* model = split->model.get();
    const int from = model->GetIndexOfWebContents(incoming);
    const int start = model->GetIndexOfWebContents(split->panes.front().contents);
    if (!model->ContainsIndex(from) || model->GetSplitForTab(from) ||
        model->IsTabPinned(from) != model->IsTabPinned(start) ||
        model->GetTabGroupForTab(from) != model->GetTabGroupForTab(start)) {
      return {};
    }
    auto panes = split->panes;
    panes.insert(panes.begin() + at, TransplantPane{incoming, browser});
    const double ratio = model->GetSplitData(split->id)->visual_data()->split_ratio();
    PresentationReplaceResult result;
    result.inserted_from = from;
    result.split_original_selection = CaptureSelection(model);
    if (!transplant->ReplaceAttachedSplit(panes, at, ratio, &result.previous_restored)) {
      return result;
    }
    const int destination = start - (from < start ? 1 : 0) + at;
    if (!MoveSplitMember(*split, incoming, destination,
                         TabStripModel::SplitMembership::kJoin, panes)) {
      result.previous_restored =
          MoveSplitMember(*split, incoming, from,
                          TabStripModel::SplitMembership::kLeave, split->panes) &&
          RestoreSelection(model, result.split_original_selection) &&
          transplant->ReplaceAttachedSplit(split->panes, original.active_pane, ratio);
      return result;
    }
    DisplayedSplit shown = original;
    shown.panes.insert(shown.panes.begin() + at, DisplayedTab{joining, false});
    shown.active_pane = at;
    result.displayed_split = std::move(shown);
    result.success = true;
    return result;
  }

  bool UndoInsertSplitPane(const ViewportId& viewport_id, HostHandle host,
                           const ProfileKey& profile_key, const DisplayedSplit& original,
                           const PresentationReplaceResult& result) override {
    auto* browser = ResolveHostOwnedBy(host, profile_key);
    if (!browser || !result.displayed_split || !result.inserted_from) {
      return false;
    }
    const auto& shown = *result.displayed_split;
    auto split = ResolveModelSplit(browser, shown, {});
    auto* transplant = ShownSplitTransplant(viewport_id, split);
    if (!transplant) {
      return false;
    }
    auto panes = split->panes;
    auto* incoming = panes[shown.active_pane].contents.get();
    panes.erase(panes.begin() + shown.active_pane);
    const double ratio = transplant->split_ratio();
    return MoveSplitMember(*split, incoming, *result.inserted_from,
                           TabStripModel::SplitMembership::kLeave, panes) &&
           ResolveModelSplit(browser, original, {}).has_value() &&
           RestoreSelection(split->model, result.split_original_selection) &&
           transplant->ReplaceAttachedSplit(panes, original.active_pane, ratio);
  }

  PresentationReplaceResult
  ReplaceSplitPane(const ViewportId &viewport_id, HostHandle host,
                   const ProfileKey &profile_key,
                   const DisplayedSplit &displayed_split, int pane,
                   const TabId &replacement, int active_pane,
                   const std::vector<TabId> &excluded_tabs) override {
    Browser *browser = ResolveHostOwnedBy(host, profile_key);
    const std::optional<ModelSplit> split =
        browser && static_cast<size_t>(pane) < displayed_split.panes.size() &&
                static_cast<size_t>(active_pane) < displayed_split.panes.size()
            ? ResolveModelSplit(browser, displayed_split, excluded_tabs)
            : std::nullopt;
    TransplantController *transplant = ShownSplitTransplant(viewport_id, split);
    content::WebContents *incoming =
        browser ? ResolveTabInHost(browser, replacement) : nullptr;
    if (!split || !transplant || !incoming ||
        std::ranges::contains(excluded_tabs, replacement)) {
      return {};
    }
    TabStripModel *model = split->model.get();
    auto* replaced = split->panes[pane].contents.get();
    const int incoming_index = model->GetIndexOfWebContents(incoming);
    const int replaced_index = model->GetIndexOfWebContents(replaced);
    // UpdateTabInSplit carries pinned state across the swap; a pane and a
    // replacement on different sides of the pinned boundary would change
    // one of them, so that is refused rather than approximated.
    if (incoming_index == TabStripModel::kNoTab ||
        model->GetSplitForTab(incoming_index) ||
        model->GetTabGroupForTab(incoming_index) !=
            model->GetTabGroupForTab(replaced_index) ||
        model->IsTabPinned(incoming_index) !=
            model->IsTabPinned(replaced_index) ||
        std::exchange(fail_next_replace_for_testing_, false)) {
      return {};
    }
    const double ratio =
        model->GetSplitData(split->id)->visual_data()->split_ratio();
    auto panes = split->panes;
    panes[pane] = TransplantPane{incoming, browser};
    // Native first: the new pair attaches and reads back; on failure the
    // presenter has already restored the old pair.
    bool previous_restored = true;
    if (!transplant->ReplaceAttachedSplit(panes, active_pane, ratio,
                                          &previous_restored)) {
      PresentationReplaceResult failed;
      failed.previous_restored = previous_restored;
      return failed;
    }
    // kSwap hands the replaced pane's activeness to the replacement, so the
    // pane that should end active is activated first (a pane flip inside
    // the split), then the replaced tab swaps out to the incoming index and
    // stays open.
    const auto replaced_handle = model->GetTabAtIndex(replaced_index)->GetHandle();
    const auto incoming_handle = model->GetTabAtIndex(incoming_index)->GetHandle();
    const int restore_active = model->active_index();
    model->ActivateTabAt(
        model->GetIndexOfWebContents(split->panes[active_pane].contents));
    model->UpdateTabInSplit(replaced_handle, incoming_handle,
                            TabStripModel::SplitUpdateType::kSwap);
    auto *data = model->ContainsSplit(split->id)
                     ? model->GetSplitData(split->id)
                     : nullptr;
    const std::vector<tabs::TabInterface *> order =
        data ? data->ListTabs() : std::vector<tabs::TabInterface *>();
    content::WebContents *active_contents = model->GetActiveWebContents();
    if (!std::ranges::equal(order, panes, [](auto* tab, const auto& item) {
          return tab->GetContents() == item.contents;
        }) ||
        active_contents != panes[active_pane].contents ||
        model->GetIndexOfWebContents(replaced) == TabStripModel::kNoTab) {
      LOG(ERROR) << "tangent-diag: split replace-pane did not read back for "
                    "split "
                 << split->id.ToString();
      // Swap back when the model did take it; then the old pair natively.
      if (data && order.size() == panes.size() && order[pane]->GetContents() == incoming) {
        model->UpdateTabInSplit(incoming_handle, replaced_handle,
                                TabStripModel::SplitUpdateType::kSwap);
      }
      if (model->ContainsIndex(restore_active)) {
        model->ActivateTabAt(restore_active);
      }
      PresentationReplaceResult failed;
      failed.previous_restored =
          ResolveModelSplit(browser, displayed_split, excluded_tabs).has_value() &&
          model->GetIndexOfWebContents(incoming) == incoming_index &&
          model->GetActiveWebContents() ==
              split->panes[displayed_split.active_pane].contents &&
          transplant->ReplaceAttachedSplit(split->panes,
                                            displayed_split.active_pane, ratio);
      return failed;
    }
    PresentationReplaceResult result;
    result.success = true;
    DisplayedSplit shown = displayed_split;
    shown.panes[pane] = DisplayedTab{replacement, /*is_favorite=*/false};
    shown.active_pane = active_pane;
    result.displayed_split = shown;
    return result;
  }

  PresentationReplaceResult
  OpenUrlReplacingPane(const ViewportId &viewport_id, HostHandle host,
                       const ProfileKey &profile_key,
                       const DisplayedSplit &displayed_split, int pane,
                       const std::string &url,
                       const std::vector<TabId> &excluded_tabs) override {
    Browser *browser = ResolveHostOwnedBy(host, profile_key);
    const GURL gurl(url);
    const std::optional<ModelSplit> split =
        browser && displayed_split.panes.size() == 2 && (pane == 0 || pane == 1)
            ? ResolveModelSplit(browser, displayed_split, excluded_tabs)
            : std::nullopt;
    // Every refusal is decided before the tab opens, so it has no effect.
    if (!split || !gurl.is_valid() || !ShownSplitTransplant(viewport_id, split)) {
      return {};
    }
    TabStripModel *model = split->model.get();
    // The new tab opens in the background just past the split, so the
    // replaced tab lands there in Today.
    const int after_split =
        std::max(model->GetIndexOfWebContents(split->panes[0].contents),
                 model->GetIndexOfWebContents(split->panes[1].contents)) +
        1;
    content::WebContents *opened = chrome::AddAndReturnTabAt(
        browser, gurl, after_split, /*foreground=*/false);
    if (!opened) {
      return {};
    }
    const TabId opened_tab(TangentTabId::GetOrCreate(opened).AsLowercaseString());
    PresentationReplaceResult replaced =
        Profile::FromBrowserContext(opened->GetBrowserContext()) ==
                browser->GetProfile()
            ? ReplaceSplitPane(viewport_id, host, profile_key, displayed_split,
                               pane, opened_tab, /*active_pane=*/1 - pane,
                               excluded_tabs)
            : PresentationReplaceResult{};
    if (!replaced.success) {
      if (!CloseOpenedTab(browser, opened_tab)) {
        LOG(ERROR) << "tangent-diag: link-to-split could not close the tab "
                      "it opened after the replace failed";
      }
      return replaced;
    }
    replaced.opened_tabs = {opened_tab};
    return replaced;
  }

  // Restores a saved row as an unselected tab at `index` with its durable
  // TangentTabId, read back; nullptr (and nothing left open) otherwise.
  content::WebContents *MaterializeSavedRow(Browser *browser,
                                            const TabId &tab_id,
                                            const GURL &url, int index) {
    sessions::SerializedNavigationEntry navigation;
    navigation.set_index(0);
    navigation.set_virtual_url(url);
    navigation.set_transition_type(ui::PAGE_TRANSITION_AUTO_BOOKMARK);
    navigation.set_is_restored(true);
    std::vector<sessions::SerializedNavigationEntry> navigations;
    navigations.push_back(std::move(navigation));
    std::map<std::string, std::string> extra_data;
    extra_data.emplace(std::string(TangentTabId::kExtraDataKey),
                       tab_id.value());
    content::WebContents *contents = chrome::AddRestoredTab(
        browser, navigations, index, /*selected_navigation=*/0,
        /*extension_app_id=*/std::string(), /*group=*/std::nullopt,
        /*select=*/false, /*pin=*/false, base::TimeTicks(), base::Time(),
        /*session_storage_namespace=*/nullptr,
        sessions::SerializedUserAgentOverride(), extra_data,
        /*from_session_restore=*/false, /*is_active_browser=*/std::nullopt);
    const base::Uuid *restored = contents ? TangentTabId::Get(contents) : nullptr;
    if (restored && restored->AsLowercaseString() == tab_id.value() &&
        Profile::FromBrowserContext(contents->GetBrowserContext()) ==
            browser->GetProfile()) {
      return contents;
    }
    if (contents) {
      TabStripModel *model = browser->tab_strip_model();
      const int at = model->GetIndexOfWebContents(contents);
      if (at != TabStripModel::kNoTab) {
        model->DetachAndDeleteWebContentsAt(at);
      }
    }
    return nullptr;
  }

  PresentationReplaceResult
  PresentSavedSplit(const ViewportId &viewport_id, HostHandle host,
                    const ProfileKey &profile_key,
                    const workspace::SavedSplitPresentation &saved,
                    const std::vector<TabId> &excluded_tabs) override {
    Browser *browser = ResolveHostOwnedBy(host, profile_key);
    TangentBrowserView *view = ResolveViewportView(viewport_id.value());
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    if (!browser || !transplant || !saved.IsValid()) {
      return {};
    }
    TabStripModel *model = browser->tab_strip_model();
    std::vector<TransplantPane> panes;
    std::vector<DisplayedTab> displayed;
    std::optional<split_tabs::SplitTabId> existing;
    int first_live = TabStripModel::kNoTab;
    for (const auto &row : saved.panes) {
      const auto uuid = base::Uuid::ParseLowercase(row.tab_id.value());
      if (!uuid.is_valid() ||
          std::ranges::contains(excluded_tabs, row.tab_id)) {
        return {};
      }
      auto *contents = ResolveTabInHost(browser, row.tab_id);
      if (contents) {
        const int index = model->GetIndexOfWebContents(contents);
        if (!model->ContainsIndex(index)) {
          return {};
        }
        if (first_live == TabStripModel::kNoTab) {
          first_live = index;
        }
        if (model->IsTabPinned(index) != model->IsTabPinned(first_live) ||
            model->GetTabGroupForTab(index) !=
                model->GetTabGroupForTab(first_live)) {
          return {};
        }
        if (auto id = model->GetSplitForTab(index)) {
          existing = id;
        }
      } else if (!GURL(row.url).is_valid() ||
                 TangentTabId::FindLive(profile_key.value(), uuid)) {
        // Never materialize a second instance of a row live in another host.
        return {};
      }
      panes.push_back({contents, browser});
      displayed.push_back({row.tab_id, /*is_favorite=*/false});
    }
    const auto matches = [&](split_tabs::SplitTabData *data) {
      return data &&
             std::ranges::equal(data->ListTabs(), panes,
                                [](auto *tab, const auto &pane) {
                                  return tab->GetContents() == pane.contents;
                                });
    };
    if (existing) {
      // Refuse partial overlap, including a saved subset of a larger split.
      if (!matches(model->GetSplitData(*existing))) {
        return {};
      }
      return Replace(viewport_id, host, host, profile_key,
                     saved.panes[saved.active_pane].tab_id,
                     /*require_target=*/true, excluded_tabs);
    }
    if (std::exchange(fail_next_replace_for_testing_, false)) {
      return {};
    }
    // New rows are unpinned and ungrouped. Never cross either boundary.
    if (first_live != TabStripModel::kNoTab &&
        (model->IsTabPinned(first_live) ||
         model->GetTabGroupForTab(first_live)) &&
        std::ranges::any_of(panes,
                            [](const auto &pane) { return !pane.contents; })) {
      return {};
    }

    const auto selection = CaptureSelection(model);
    std::vector<TabId> opened;
    std::vector<std::pair<size_t, int>> moves;
    const auto unwind = [&](PresentationReplaceResult failed) {
      while (!moves.empty()) {
        const auto [pane, original] = moves.back();
        moves.pop_back();
        const int from = model->GetIndexOfWebContents(panes[pane].contents);
        if (!model->ContainsIndex(from) ||
            model->MoveWebContentsAt(from, original, false) != original) {
          failed.previous_restored = false;
        }
      }
      panes.clear();
      for (const TabId &tab : opened) {
        if (!CloseOpenedTab(browser, tab)) {
          failed.previous_restored = false;
        }
      }
      if (CaptureSelection(model) != selection &&
          !RestoreSelection(model, selection)) {
        failed.previous_restored = false;
      }
      return failed;
    };

    // Load before moving anything so the inverse moves use stable indices.
    for (size_t i = 0; i < panes.size(); ++i) {
      if (!panes[i].contents) {
        const auto &row = saved.panes[i];
        const int at = i == 0 && first_live != TabStripModel::kNoTab
                           ? first_live
                           : model->count();
        panes[i].contents =
            MaterializeSavedRow(browser, row.tab_id, GURL(row.url), at);
        if (!panes[i].contents) {
          return unwind({});
        }
        opened.push_back(row.tab_id);
      }
    }
    for (size_t i = 1; i < panes.size(); ++i) {
      const int prev = model->GetIndexOfWebContents(panes[i - 1].contents);
      const int from = model->GetIndexOfWebContents(panes[i].contents);
      if (!model->ContainsIndex(prev) || !model->ContainsIndex(from)) {
        return unwind({});
      }
      if (from != prev + 1) {
        moves.emplace_back(i, from);
        model->MoveWebContentsAt(from, from < prev ? prev : prev + 1, false);
      }
    }
    std::vector<int> indices;
    for (const auto &pane : panes) {
      const int index = model->GetIndexOfWebContents(pane.contents);
      if (!model->ContainsIndex(index) || model->GetSplitForTab(index) ||
          (!indices.empty() && index != indices.back() + 1)) {
        return unwind({});
      }
      indices.push_back(index);
    }
    PresentationReplaceResult result;
    if (!transplant->ReplaceAttachedSplit(panes, saved.active_pane, saved.ratio,
                                          &result.previous_restored)) {
      return unwind(result);
    }
    model->ActivateTabAt(indices[saved.active_pane]);
    const split_tabs::SplitTabVisualData visual(ModelLayout(saved.layout),
                                                saved.ratio);
    const auto split_id = split_tabs::SplitTabId::GenerateNew();
    model->RestoreSplit(split_id, indices, visual);
    auto *data = model->ContainsSplit(split_id) ? model->GetSplitData(split_id)
                                                : nullptr;
    if (!matches(data) ||
        model->GetActiveWebContents() != panes[saved.active_pane].contents ||
        data->visual_data()->split_ratio() != saved.ratio ||
        data->visual_data()->split_layout() != ModelLayout(saved.layout)) {
      LOG(ERROR) << "tangent-diag: saved split did not read back as formed";
      if (data) {
        model->RemoveSplit(split_id);
      }
      result.previous_restored = false;
      return unwind(result);
    }
    result.success = true;
    result.formed_split = true;
    result.opened_tabs = std::move(opened);
    result.displayed_split = DisplayedSplit{
        TabId(split_id.ToString()), std::move(displayed), saved.active_pane};
    return result;
  }

  bool UndoCreatedSplit(HostHandle host,
                        const ProfileKey& profile_key,
                        const PresentationReplaceResult& result) override {
    if (!result.displayed_split || !result.split_original_indices ||
        !UnwindSplitEffect(host, profile_key, *result.displayed_split, {},
                           true)) {
      return false;
    }
    Browser* browser = ResolveHostOwnedBy(host, profile_key);
    TabStripModel* model = browser->tab_strip_model();
    for (int pane = 0; pane < 2; ++pane) {
      const TabId& tab = result.displayed_split->panes[pane].tab_id;
      const int current =
          model->GetIndexOfWebContents(ResolveTabInHost(browser, tab));
      const int original = (*result.split_original_indices)[pane];
      if (current == TabStripModel::kNoTab ||
          (current != original &&
           model->MoveWebContentsAt(current, original, false) != original)) {
        return false;
      }
    }
    return RestoreSelection(model, result.split_original_selection);
  }

  bool UnwindSplitEffect(HostHandle host, const ProfileKey &profile_key,
                         const DisplayedSplit &split,
                         const std::vector<TabId> &opened_tabs,
                         bool formed_split) override {
    Browser *browser = ResolveHostOwnedBy(host, profile_key);
    if (!browser) {
      return false;
    }
    TabStripModel *model = browser->tab_strip_model();
    if (formed_split) {
      content::WebContents *pane =
          ResolveTabInHost(browser, split.panes[0].tab_id);
      const int index = model->GetIndexOfWebContents(pane);
      const std::optional<split_tabs::SplitTabId> split_id =
          index == TabStripModel::kNoTab ? std::nullopt
                                         : model->GetSplitForTab(index);
      if (split_id && split_id->ToString() == split.split_id.value()) {
        model->RemoveSplit(*split_id);
      }
      if (split_id && model->ContainsSplit(*split_id)) {
        return false;
      }
    }
    bool closed = true;
    for (const TabId &tab : opened_tabs) {
      closed &= CloseOpenedTab(browser, tab);
    }
    return closed;
  }

  // Closes a tab this backend opened for a split that did not form, and
  // reads back that it is gone from `browser`.
  bool CloseOpenedTab(Browser *browser, const TabId &tab_id) {
    TabStripModel *model = browser->tab_strip_model();
    content::WebContents *contents = ResolveTabInHost(browser, tab_id);
    const int index = model->GetIndexOfWebContents(contents);
    if (index == TabStripModel::kNoTab) {
      return !contents;
    }
    if (model->GetSplitForTab(index)) {
      return false;
    }
    model->DetachAndDeleteWebContentsAt(index);
    return !ResolveTabInHost(browser, tab_id);
  }

  void Focus(const ViewportId &viewport_id) override {
    if (TangentBrowserView *view = ResolveViewportView(viewport_id.value())) {
      view->FocusPresentedPage();
    }
  }

private:
  bool fail_next_replace_for_testing_ = false;
  bool fail_next_detach_for_testing_ = false;
};
}  // namespace

std::unique_ptr<workspace::PresentationBackend> MakePresentationBackend() {
  return std::make_unique<ProductionPresentationBackend>();
}

}  // namespace tangent::production
