// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/workspace/production_backends.h"

#include <algorithm>
#include <cstdlib>
#include <optional>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "base/feature_list.h"
#include "base/files/file_path.h"
#include "base/functional/callback_helpers.h"
#include "base/logging.h"
#include "base/path_service.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "base/uuid.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/resource_coordinator/tab_helper.h"
#include "chrome/browser/resource_coordinator/tab_lifecycle_unit_external.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/sessions/session_restore.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabrestore.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/browser_init_state.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/browser_window/public/desktop_browser_window_capabilities.h"
#include "chrome/browser/ui/tabs/split_tab_metrics.h"
#include "chrome/browser/ui/tabs/tab_enums.h"
#include "chrome/browser/ui/tabs/tab_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/common/chrome_paths.h"
#include "content/public/browser/render_process_host.h"
#include "content/public/common/content_features.h"
#include "components/split_tabs/split_tab_id.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/navigation_controller.h"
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
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/ui/views/tangent_peek_presentation.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"
#include "ui/base/models/list_selection_model.h"
#include "ui/views/view_utils.h"
#include "url/gurl.h"

namespace tangent::production {

split_tabs::SplitTabId SplitParticipants::Commit(
    TabStripModel& model,
    split_tabs::SplitTabVisualData visual,
    split_tabs::SplitTabCreatedSource source) const {
  const int first = model.GetIndexOfWebContents(&first_.get());
  const int second = model.GetIndexOfWebContents(&second_.get());
  CHECK_NE(first, TabStripModel::kNoTab);
  CHECK_NE(second, TabStripModel::kNoTab);
  CHECK_NE(first, second);
  return model.AddToNewSplit({first, second}, visual, source);
}

// Lookup only — never loads (profiles are re-resolved fresh at use time and
// never retained across tasks; docs/tab-model.md "Profile binding and
// lifetime").
Profile *LoadedProfileForKey(const std::string &profile_key) {
  ProfileManager *manager =
      g_browser_process ? g_browser_process->profile_manager() : nullptr;
  base::FilePath user_data_dir;
  const std::optional<workspace::DurableProfileKey> durable_profile =
      workspace::DurableProfileKey::CreateExact(profile_key);
  if (!manager || !durable_profile ||
      !base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
    return nullptr;
  }
  return manager->GetProfileByPath(
      user_data_dir.Append(durable_profile->basename().path()));
}

TangentBrowserView *ResolveViewportView(const std::string &viewport_id) {
  Browser *viewport_browser =
      DisplayContextRegistry::GetInstance()->ViewportBrowserById(viewport_id);
  if (!viewport_browser) {
    return nullptr;
  }
  BrowserView *view = BrowserView::GetBrowserViewForBrowser(viewport_browser);
  return view ? views::AsViewClass<TangentBrowserView>(view) : nullptr;
}

// A contents a viewport may display: alive.
bool IsPresentableContents(content::WebContents *contents) {
  return contents && !contents->IsBeingDestroyed();
}

// Resolves a TabId (lowercase TangentTabId uuid) inside the authoritative
// host model. Identity resolution deliberately cannot scan BrowserList.
content::WebContents *ResolveTabInHost(Browser *host, const TabId &tab_id) {
  if (!host) {
    return nullptr;
  }
  content::WebContents *contents = TangentTabId::FindInModel(
      host->tab_strip_model(), base::Uuid::ParseLowercase(tab_id.value()));
  return IsPresentableContents(contents) ? contents : nullptr;
}

// The host behind `handle` when its profile owns `profile_key`. The key is a
// runtime key: an Incognito space's is "<base>#otr@<ptr>", never the base name,
// so a base-name compare refused every Incognito host.
Browser *ResolveHostOwnedBy(HostHandle handle, const ProfileKey &profile_key) {
  Browser *browser =
      TangentPresenterManager::GetInstance()->ResolveHostBrowser(handle);
  return browser && ProfileOwnsRuntimeKey(browser->GetProfile(),
                                          profile_key.value())
             ? browser
             : nullptr;
}

// The host model's presentable tabs, by TabId, in model order.
std::vector<TabId> HostTabIds(Browser *host) {
  std::vector<TabId> tabs;
  TabStripModel *model = host->tab_strip_model();
  for (int index = 0; index < model->count(); ++index) {
    content::WebContents *contents = model->GetWebContentsAt(index);
    const base::Uuid *tab_uuid = TangentTabId::Get(contents);
    if (IsPresentableContents(contents) && tab_uuid) {
      tabs.push_back(TabId(tab_uuid->AsLowercaseString()));
    }
  }
  return tabs;
}

// The host model's splits, each as its tabs' ids in visual order, in the
// model order of their first tab.
std::vector<std::vector<TabId>> HostSplits(Browser *host) {
  std::vector<std::vector<TabId>> splits;
  TabStripModel *model = host->tab_strip_model();
  std::set<split_tabs::SplitTabId> seen;
  for (int index = 0; index < model->count(); ++index) {
    const std::optional<split_tabs::SplitTabId> split =
        model->GetSplitForTab(index);
    if (!split || !seen.insert(*split).second) {
      continue;
    }
    std::vector<TabId> members;
    for (tabs::TabInterface *tab : model->GetSplitData(*split)->ListTabs()) {
      const base::Uuid *tab_uuid = TangentTabId::Get(tab->GetContents());
      members.push_back(TabId(tab_uuid ? tab_uuid->AsLowercaseString() : ""));
    }
    splits.push_back(std::move(members));
  }
  return splits;
}

void SyncSavedTabsToViewportViews() {
  for (BrowserWindowInterface *window : GetAllBrowserWindowInterfaces()) {
    if (!window || window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->IsDeleteScheduled()) {
      continue;
    }
    Browser *browser = tangent::BrowserForInterface(window);
    BrowserView *browser_view =
        browser ? BrowserView::GetBrowserViewForBrowser(browser) : nullptr;
    if (auto *view = views::AsViewClass<TangentBrowserView>(browser_view)) {
      view->tabs_projection().SyncSavedTabs();
    }
  }
}

FavoriteHostSelectionReceipt CaptureSelection(TabStripModel *model) {
  const ui::ListSelectionModel &selection =
      model->selection_model().GetListSelectionModel();
  return FavoriteHostSelectionReceipt{
      std::vector<size_t>(selection.selected_indices().begin(),
                          selection.selected_indices().end()),
      selection.active(), selection.anchor()};
}

bool RestoreSelection(TabStripModel *model,
                      const ui::ListSelectionModel &receipt) {
  if (!receipt.active()) {
    return receipt.empty() && !receipt.anchor() &&
           model->selection_model().GetListSelectionModel() == receipt;
  }
  if (!receipt.anchor() || receipt.empty() ||
      *receipt.active() >= static_cast<size_t>(model->count()) ||
      std::ranges::any_of(receipt.selected_indices(),
                          [model](size_t index) {
                            return index >= static_cast<size_t>(model->count());
                          }) ||
      *receipt.anchor() >= static_cast<size_t>(model->count()) ||
      !receipt.IsSelected(*receipt.active()) ||
      !receipt.IsSelected(*receipt.anchor())) {
    return false;
  }
  model->SetSelectionFromModel(receipt);
  return model->selection_model().GetListSelectionModel() == receipt;
}

bool RestoreSelection(TabStripModel *model,
                      const FavoriteHostSelectionReceipt &receipt) {
  if (std::ranges::any_of(receipt.selected_indices,
                          [model](size_t index) {
                            return index >= static_cast<size_t>(model->count());
                          }) ||
      (receipt.active_index &&
       *receipt.active_index >= static_cast<size_t>(model->count())) ||
      (receipt.anchor_index &&
       *receipt.anchor_index >= static_cast<size_t>(model->count()))) {
    return false;
  }
  ui::ListSelectionModel selection;
  for (size_t index : receipt.selected_indices) {
    selection.AddIndexToSelection(index);
  }
  selection.set_active(receipt.active_index);
  selection.set_anchor(receipt.anchor_index);
  return RestoreSelection(model, selection) &&
         CaptureSelection(model) == receipt;
}

bool g_fail_next_host_tab_move_after_insert_for_testing = false;
bool g_fail_next_rebind_tab_carry_for_testing = false;

bool UndoTabModelBetweenHosts(Browser *original_source,
                              Browser *original_target,
                              const workspace::HostTabMoveReceipt &receipt) {
  if (!original_source || !original_target ||
      original_source == original_target ||
      original_source->GetProfile() != original_target->GetProfile() ||
      original_source->GetSessionID().id() !=
          receipt.source_browser_session_id ||
      original_target->GetSessionID().id() !=
          receipt.target_browser_session_id ||
      ProfileRuntimeKey(original_source->GetProfile()) !=
          receipt.profile_key.value()) {
    return false;
  }
  TabStripModel *source_model = original_source->tab_strip_model();
  TabStripModel *target_model = original_target->tab_strip_model();
  content::WebContents *contents =
      ResolveTabInHost(original_target, receipt.tab_id);
  if (contents) {
    const int current_target_index =
        target_model->GetIndexOfWebContents(contents);
    if (current_target_index == TabStripModel::kNoTab ||
        current_target_index != static_cast<int>(receipt.target_index) ||
        receipt.source_index > static_cast<size_t>(source_model->count()) ||
        ResolveTabInHost(original_source, receipt.tab_id)) {
      return false;
    }
    std::unique_ptr<tabs::TabModel> tab =
        target_model->DetachTabAtForInsertion(current_target_index);
    if (!tab) {
      return false;
    }
    source_model->InsertDetachedTabAt(static_cast<int>(receipt.source_index),
                                      std::move(tab), AddTabTypes::ADD_NONE);
  } else {
    contents = ResolveTabInHost(original_source, receipt.tab_id);
    if (!contents ||
        target_model->GetIndexOfWebContents(contents) !=
            TabStripModel::kNoTab ||
        source_model->GetIndexOfWebContents(contents) !=
            static_cast<int>(receipt.source_index)) {
      return false;
    }
  }
  const bool membership_restored =
      source_model->GetIndexOfWebContents(contents) ==
          static_cast<int>(receipt.source_index) &&
      ResolveTabInHost(original_source, receipt.tab_id) == contents &&
      !ResolveTabInHost(original_target, receipt.tab_id);
  const bool source_selection_restored =
      RestoreSelection(source_model, receipt.source_selection);
  const bool target_selection_restored =
      RestoreSelection(target_model, receipt.target_selection);
  return membership_restored && source_selection_restored &&
         target_selection_restored;
}

std::optional<HostTabMoveAttempt> MoveTabModelBetweenHosts(
    Browser *source, Browser *target, const ProfileKey &profile_key,
    const TabId &tab_id, std::optional<size_t> requested_target_index,
    bool activate_target, bool require_target_selection_unchanged) {
  if (!source || !target || source == target ||
      source->GetProfile() != target->GetProfile() ||
      ProfileRuntimeKey(source->GetProfile()) != profile_key.value()) {
    return std::nullopt;
  }
  TabStripModel *source_model = source->tab_strip_model();
  TabStripModel *target_model = target->tab_strip_model();
  content::WebContents *contents = ResolveTabInHost(source, tab_id);
  if (!contents || ResolveTabInHost(target, tab_id)) {
    return std::nullopt;
  }
  const int source_index = source_model->GetIndexOfWebContents(contents);
  if (source_index == TabStripModel::kNoTab) {
    return std::nullopt;
  }
  const size_t insertion_index =
      std::min(requested_target_index.value_or(target_model->count()),
               static_cast<size_t>(target_model->count()));
  // An EMPTY target has no prior selection to preserve: a TabStripModel cannot
  // hold one tab with nothing selected, so the first insert unavoidably selects
  // it. Callers asking for "target selection unchanged" mean "do not disturb
  // the tabs already there" -- with none there, the requirement is vacuous.
  // Enforcing it regardless made promoting a Peek into a space whose only tab
  // had become a favorite (so its host is empty) fail verification and roll
  // back forever.
  const bool target_was_empty = target_model->count() == 0;
  HostTabMoveAttempt attempt{workspace::HostTabMoveReceipt{
      profile_key, tab_id, source->GetSessionID().id(),
      target->GetSessionID().id(), static_cast<size_t>(source_index),
      insertion_index, CaptureSelection(source_model),
      CaptureSelection(target_model)}};
  std::unique_ptr<tabs::TabModel> tab =
      source_model->DetachTabAtForInsertion(source_index);
  if (!tab) {
    return attempt;
  }
  target_model->InsertDetachedTabAt(static_cast<int>(insertion_index),
                                    std::move(tab), AddTabTypes::ADD_NONE);
  if (std::exchange(g_fail_next_host_tab_move_after_insert_for_testing,
                    false)) {
    return attempt;
  }
  const int target_index = target_model->GetIndexOfWebContents(contents);
  if (target_index != TabStripModel::kNoTab) {
    attempt.receipt.target_index = static_cast<size_t>(target_index);
  }
  if (activate_target && target_index != TabStripModel::kNoTab) {
    target_model->ActivateTabAt(target_index);
  }
  attempt.movement_verified =
      target_index != TabStripModel::kNoTab &&
      ResolveTabInHost(target, tab_id) == contents &&
      !ResolveTabInHost(source, tab_id) &&
      (!activate_target || target_model->GetActiveWebContents() == contents) &&
      (!require_target_selection_unchanged || target_was_empty ||
       CaptureSelection(target_model) == attempt.receipt.target_selection);
  return attempt;
}

bool DiscardTabFromHost(Browser *host, const TabId &tab_id) {
  content::WebContents *contents = ResolveTabInHost(host, tab_id);
  if (!contents) {
    return true;
  }
  TabStripModel *model = host->tab_strip_model();
  const int index = model->GetIndexOfWebContents(contents);
  if (index == TabStripModel::kNoTab) {
    return !ResolveTabInHost(host, tab_id);
  }
  std::unique_ptr<tabs::TabModel> discarded =
      model->DetachTabAtForInsertion(index);
  discarded.reset();
  return !ResolveTabInHost(host, tab_id);
}

std::optional<FavoriteLiveMoveReceipt> MoveTabModelBetweenFavoriteHosts(
    Browser *source, Browser *target, const SpaceId &space_id,
    const ProfileKey &profile_key, const TabId &tab_id, bool favorite,
    bool activate_target, std::optional<HostHandle> prepared_space_host) {
  std::optional<HostTabMoveAttempt> attempt = MoveTabModelBetweenHosts(
      source, target, profile_key, tab_id, std::nullopt, activate_target,
      /*require_target_selection_unchanged=*/false);
  if (!attempt) {
    return std::nullopt;
  }
  if (!attempt->movement_verified) {
    if (!UndoTabModelBetweenHosts(source, target, attempt->receipt)) {
      LOG(ERROR) << "tangent-diag: favorite live-move rollback failed tab="
                 << tab_id.value();
    }
    return std::nullopt;
  }
  return FavoriteLiveMoveReceipt{space_id, profile_key, tab_id, favorite,
                                 prepared_space_host, attempt->receipt};
}

std::optional<SavedSpaceLiveMoveReceipt> MoveTabModelBetweenSpaceHosts(
    Browser *source, Browser *target, const SpaceId &source_space_id,
    const SpaceId &target_space_id, const ProfileKey &profile_key,
    const TabId &tab_id, std::optional<size_t> requested_target_index) {
  std::optional<HostTabMoveAttempt> attempt = MoveTabModelBetweenHosts(
      source, target, profile_key, tab_id, requested_target_index,
      /*activate_target=*/false,
      /*require_target_selection_unchanged=*/false);
  if (!attempt) {
    return std::nullopt;
  }
  if (!attempt->movement_verified) {
    if (!UndoTabModelBetweenHosts(source, target, attempt->receipt)) {
      LOG(ERROR) << "tangent-diag: saved space live-move rollback failed tab="
                 << tab_id.value();
    }
    return std::nullopt;
  }
  return SavedSpaceLiveMoveReceipt{source_space_id, target_space_id,
                                   profile_key, tab_id,
                                   std::move(attempt->receipt)};
}

// The native half of TangentWorkspaceService::SwitchContentEngine, run inside
// the coordinator's presentation transaction. Everything is re-resolved from
// identity, because the request may have waited behind other operations.
workspace::ContentEngineEffectResult RunContentEngineEffect(
    const std::string &viewport_id, const std::string &profile_key,
    const base::Uuid &tab_uuid, webkit::PageEngine engine) {
  using Result = workspace::ContentEngineEffectResult;
  content::WebContents *contents = TangentTabId::FindLive(profile_key, tab_uuid);
  TangentContentEngine *tab_engine =
      contents ? TangentContentEngine::FromWebContents(contents) : nullptr;
  TangentBrowserView *view = ResolveViewportView(viewport_id);
  TransplantController *transplant =
      view ? view->transplant_controller() : nullptr;
  Browser *owner = TransplantController::OwningBrowserOf(contents);
  if (!tab_engine || !transplant || !owner ||
      owner->tab_strip_model()->GetIndexOfWebContents(contents) ==
          TabStripModel::kNoTab) {
    return Result::kRolledBack;
  }
  // Puts the pane back on what the engine presented before the effect.
  const auto roll_back = [&](bool presenting) {
    tab_engine->SetPresenting(presenting);
    return transplant->SyncPaneNativeView(contents) ? Result::kRolledBack
                                                    : Result::kLost;
  };

  if (engine == webkit::PageEngine::kChromium) {
    if (tab_engine->state() != TangentContentEngine::State::kWebKit) {
      return Result::kRolledBack;
    }
    const GURL url = tab_engine->PrepareExit();
    tab_engine->SetPresenting(false);
    if (!transplant->SyncPaneNativeView(contents)) {
      return roll_back(/*presenting=*/true);
    }
    tab_engine->FinishExit(url);
    return Result::kApplied;
  }

  if (tab_engine->state() != TangentContentEngine::State::kWebKitPreparing) {
    return Result::kRolledBack;
  }
  // The surface goes into the pane first and is read back: until this holds,
  // the Chromium page is still there to fall back to.
  tab_engine->SetPresenting(true);
  if (!transplant->SyncPaneNativeView(contents)) {
    return roll_back(/*presenting=*/false);
  }

  // From here the tab's renderer is discarded so the tab keeps its identity
  // and navigation history without holding a live Chromium renderer process.
  if (base::FeatureList::IsEnabled(features::kWebContentsDiscard)) {
    // Chromium 156 discards renderers in place on the same WebContents
    // (TabLifecycleUnit::FinishDiscardAndPreserveWebContents). Fast-shut down
    // the renderer process when unshared so the carrier holds zero live
    // Chromium renderer behind WebKit.
    tab_engine->CommitInPlace();
    contents->UpdateWebContentsVisibility(content::Visibility::HIDDEN);
    if (content::RenderFrameHost* rfh = contents->GetPrimaryMainFrame()) {
      if (content::RenderProcessHost* rph = rfh->GetProcess()) {
        rph->FastShutdownIfPossible(1, /*skip_unload_handlers=*/true);
      }
    }
    contents->Discard(base::DoNothing());
    tab_engine->ProjectAfterTransfer();
    owner->tab_strip_model()->UpdateWebContentsState(contents,
                                                     TabChangeType::kAll);
    return transplant->CompleteCarrierAttach(contents) ? Result::kApplied
                                                       : Result::kLost;
  }

  // Legacy replacement discard path when kWebContentsDiscard is disabled.
  content::WebContents::CreateParams params(
      Profile::FromBrowserContext(contents->GetBrowserContext()));
  params.initially_hidden =
      contents->GetVisibility() == content::Visibility::HIDDEN;
  params.desired_renderer_state =
      content::WebContents::CreateParams::kNoRendererProcess;
  params.last_active_time = contents->GetLastActiveTime();
  params.last_active_time_ticks = contents->GetLastActiveTimeTicks();
  std::unique_ptr<content::WebContents> owned_carrier =
      content::WebContents::Create(params);
  content::WebContents *carrier = owned_carrier.get();
  resource_coordinator::ResourceCoordinatorTabHelper::CreateForWebContents(
      carrier);
  // Deliberately not SetWasDiscarded: nothing should try to reload a carrier.
  tab_engine->TransferToCarrier(carrier);
  contents->AboutToBeDiscarded(carrier);
  carrier->GetController().CopyStateFrom(&contents->GetController(),
                                         /*needs_reload=*/false);
  carrier->SetAudioMuted(contents->IsAudioMuted());
  std::unique_ptr<content::WebContents> old_contents =
      owner->tab_strip_model()->DiscardWebContents(contents,
                                                   std::move(owned_carrier));
  old_contents.reset();
  TangentContentEngine::FromWebContents(carrier)->ProjectAfterTransfer();
  owner->tab_strip_model()->UpdateWebContentsState(carrier, TabChangeType::kAll);
  // The old page is gone, so a failed read-back has nothing left to replay.
  return transplant->CompleteCarrierAttach(carrier) ? Result::kApplied
                                                    : Result::kLost;
}


}  // namespace tangent::production
