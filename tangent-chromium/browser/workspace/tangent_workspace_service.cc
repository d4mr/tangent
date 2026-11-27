// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdlib>
#include <map>
#include <optional>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "base/check.h"
#include "base/check_is_test.h"
#include "base/feature_list.h"
#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/logging.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/path_service.h"
#include "base/scoped_observation.h"
#include "base/strings/string_number_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "base/uuid.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/lifetime/browser_shutdown.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/resource_coordinator/tab_helper.h"
#include "chrome/browser/resource_coordinator/tab_lifecycle_unit_external.h"
#include "chrome/browser/profiles/profile_attributes_entry.h"
#include "chrome/browser/profiles/profile_attributes_storage.h"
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
#include "chrome/browser/ui/startup/startup_tab.h"
#include "chrome/browser/ui/tabs/split_tab_metrics.h"
#include "chrome/browser/ui/tabs/tab_enums.h"
#include "chrome/browser/ui/tabs/tab_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/common/chrome_constants.h"
#include "chrome/common/chrome_paths.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/render_process_host.h"
#include "content/public/common/content_features.h"
#include "components/sessions/content/content_serialized_navigation_builder.h"
#include "components/sessions/core/serialized_navigation_entry.h"
#include "components/sessions/core/serialized_user_agent_override.h"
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
#include "third_party/blink/public/mojom/frame/sudden_termination_disabler_type.mojom.h"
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
#include "tangent/browser/workspace/profile_restore_gate.h"
#include "tangent_gpui.h"
#include "ui/base/models/list_selection_model.h"
#include "ui/base/page_transition_types.h"
#include "ui/views/view_utils.h"
#include "url/gurl.h"
#include "ui/views/widget/widget.h"

namespace tangent {

CatalogInitializationPlan
PlanCatalogInitialization(SpaceRegistry::LoadedCatalog loaded,
                          const std::string &default_profile_key) {
  CatalogInitializationPlan plan;
  plan.load_outcome = loaded.outcome;
  switch (loaded.outcome) {
  case SpaceRegistry::LoadOutcome::kAbsent: {
    const std::string effective_default_profile = default_profile_key.empty()
                                                      ? chrome::kInitialProfile
                                                      : default_profile_key;
    const std::optional<workspace::DurableProfileKey> durable_profile =
        workspace::DurableProfileKey::CreateExact(effective_default_profile);
    if (!durable_profile) {
      plan.load_outcome = SpaceRegistry::LoadOutcome::kAuthorityUnestablished;
      return plan;
    }
    const std::string id = base::Uuid::GenerateRandomV4().AsLowercaseString();
    plan.seeds.push_back(workspace::SpaceSeed{
        workspace::SpaceId(id), durable_profile->runtime_key(), "Personal",
        "\xF0\x9F\x8F\xA0", // 🏠
        /*theme_colors=*/{}, /*theme_grain=*/0.0, /*theme_appearance=*/0,
        /*theme_translucency=*/TANGENT_DEFAULT_TRANSLUCENCY});
    plan.startup_active_space_id = id;
    return plan;
  }
  case SpaceRegistry::LoadOutcome::kLoaded:
    plan.seeds.reserve(loaded.spaces.size());
    for (const Space &space : loaded.spaces) {
      plan.seeds.push_back(workspace::SpaceSeed{
          workspace::SpaceId(SpaceRegistry::IdToString(space.id)),
          space.profile_key.runtime_key(), space.name, space.icon,
          space.theme_colors, space.theme_grain, space.theme_appearance,
          space.theme_translucency});
    }
    plan.startup_active_space_id = std::move(loaded.startup_active_space_id);
    break;
  case SpaceRegistry::LoadOutcome::kAuthorityUnestablished:
    return plan;
  }
  // A future outcome must choose an explicit policy above. It may never fall
  // through into the valid-empty path and establish a new authority by
  // accident, even in builds where switch warnings are non-fatal.
  CHECK(plan.load_outcome == SpaceRegistry::LoadOutcome::kLoaded);

  if (plan.seeds.empty()) {
    // A valid empty catalog has no startup selection. It remains initialized
    // and empty until an explicit, durably committed create transaction.
    plan.startup_active_space_id.clear();
    return plan;
  }
  const auto has_id = [&](const std::string &id) {
    return std::ranges::any_of(plan.seeds,
                               [&](const workspace::SpaceSeed &seed) {
                                 return seed.id.value() == id;
                               });
  };
  if (!has_id(plan.startup_active_space_id)) {
    const std::string effective_default_profile = default_profile_key.empty()
                                                      ? chrome::kInitialProfile
                                                      : default_profile_key;
    auto same_profile =
        std::ranges::find_if(plan.seeds, [&](const workspace::SpaceSeed &seed) {
          return seed.profile_key.value() == effective_default_profile;
        });
    plan.startup_active_space_id =
        (same_profile != plan.seeds.end() ? same_profile : plan.seeds.begin())
            ->id.value();
  }
  return plan;
}

namespace {

using workspace::DisplayedPresentation;
using workspace::DisplayedSplit;
using workspace::DisplayedTab;
using workspace::ExtensionTabMoveResolution;
using workspace::FavoriteHostSelectionReceipt;
using workspace::FavoriteLiveMoveReceipt;
using workspace::FavoriteLiveResolution;
using workspace::FavoriteRowResolution;
using workspace::HostHandle;
using workspace::HostPreparationResult;
using workspace::NativePresentationVerification;
using workspace::PreparedHost;
using workspace::PresentationReplaceResult;
using workspace::ProfileKey;
using workspace::SavedRowPlacement;
using workspace::SavedRowSpaceMoveReceipt;
using workspace::SavedSpaceLiveMoveReceipt;
using workspace::SavedSpaceLiveResolution;
using workspace::SavedTarget;
using workspace::SpaceId;
using workspace::SpaceRecord;
using workspace::SpaceSeed;
using workspace::SplitSide;
using workspace::Status;
using workspace::TabId;
using workspace::TabTarget;
using workspace::ViewportId;
using workspace::ViewportRecord;
using workspace::WorkspaceSnapshot;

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
// runtime key: an Incognito space's is "<base>#otr@<ptr>", never the base
// name, so a base-name compare refused every Incognito host.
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

struct HostTabMoveAttempt {
  workspace::HostTabMoveReceipt receipt;
  bool movement_verified = false;
};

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

// A loaded profile is usable by the workspace once its saved-tab authority
// is Ready. A profile rebind copies the space's folder between two bridges in
// one task, and a profile created by the profile sheet is rebound to the
// moment it exists, while its BookmarkModel is still loading. A Ready bridge
// completes synchronously; teardown before Ready fails the load.
class SavedTabsReadyWaiter : public TangentSavedTabBridge::Observer {
public:
  static void Run(Profile *profile, workspace::ProfileLoader::Callback callback) {
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    if (!bridge || bridge->ready()) {
      std::move(callback).Run(bridge != nullptr);
      return;
    }
    // Owns itself until the bridge becomes Ready or is destroyed.
    new SavedTabsReadyWaiter(bridge, std::move(callback));
  }

  void OnTangentSavedTabsChanged(TangentSavedTabBridge *bridge) override {
    if (bridge->ready()) {
      Finish(true);
    }
  }
  void OnTangentSavedTabsDestroyed(TangentSavedTabBridge *) override {
    Finish(false);
  }

private:
  SavedTabsReadyWaiter(TangentSavedTabBridge *bridge,
                       workspace::ProfileLoader::Callback callback)
      : callback_(std::move(callback)) {
    observation_.Observe(bridge);
  }

  void Finish(bool ready) {
    observation_.Reset();
    workspace::ProfileLoader::Callback callback = std::move(callback_);
    delete this;
    std::move(callback).Run(ready);
  }

  workspace::ProfileLoader::Callback callback_;
  base::ScopedObservation<TangentSavedTabBridge, TangentSavedTabBridge::Observer>
      observation_{this};
};

// ProfileLoader over ProfileManager. The already-loaded fast path completes
// synchronously (R7: a same-profile selection must not gain a task hop).
class ProductionProfileLoader : public workspace::ProfileLoader {
public:
  bool Exists(const ProfileKey &profile_key) const override {
    ProfileManager *manager =
        g_browser_process ? g_browser_process->profile_manager() : nullptr;
    base::FilePath user_data_dir;
    const std::optional<workspace::DurableProfileKey> durable_profile =
        workspace::DurableProfileKey::CreateExact(profile_key.value());
    if (!manager || !durable_profile ||
        !base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
      return false;
    }
    ProfileAttributesEntry *entry =
        manager->GetProfileAttributesStorage().GetProfileAttributesWithPath(
            user_data_dir.Append(durable_profile->basename().path()));
    return entry && !entry->IsOmitted() && !entry->IsSigninRequired();
  }

  void Load(const ProfileKey &profile_key, Callback callback) override {
    ProfileManager *manager =
        g_browser_process ? g_browser_process->profile_manager() : nullptr;
    base::FilePath user_data_dir;
    const std::optional<workspace::DurableProfileKey> durable_profile =
        workspace::DurableProfileKey::CreateExact(profile_key.value());
    if (!manager || !durable_profile ||
        !base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
      std::move(callback).Run(false);
      return;
    }
    const base::FilePath path =
        user_data_dir.Append(durable_profile->basename().path());
    if (Profile *loaded = manager->GetProfileByPath(path)) {
      SavedTabsReadyWaiter::Run(loaded, std::move(callback));
      return;
    }
    // Loads from disk, never creates. With DestroyProfileOnBrowserClose this
    // is the normal path for a profile whose last window closed. No Browser
    // window is created, shown, or focused here: host
    // materialization is PrepareSpace's job, after the load completes and is
    // generation-checked by the coordinator.
    manager->LoadProfileByPath(path, /*incognito=*/false,
                               base::BindOnce(
                                   [](Callback callback, Profile *profile) {
                                     if (!profile) {
                                       std::move(callback).Run(false);
                                       return;
                                     }
                                     SavedTabsReadyWaiter::Run(
                                         profile, std::move(callback));
                                   },
                                   std::move(callback)));
  }
};

// SpaceHostBackend over the permanent-host registry. Host binding is the
// coordinator's job (R8) — this only materializes/retires physical hosts.
//
// Per-profile lazy restore: before a profile's first host materialization,
// its persisted regular session is replayed once through stock Chromium
// SessionRestore. Tagged kSpace windows come back hidden and are adopted/
// validated through AdoptRestoredSpaceHost (wired at the session_restore.cc
// hand-over seam); a profile restored at startup (or with nothing persisted)
// is a no-op.
class ProductionSpaceHostBackend : public workspace::SpaceHostBackend {
public:
  void PrepareSpace(const SpaceId &space_id, const ProfileKey &profile_key,
                    Callback callback) override {
    PrepareSpaceImpl(space_id, profile_key, /*allow_candidate_rebind=*/false,
                     std::move(callback));
  }

  void PrepareSpaceForRebind(const SpaceId &space_id,
                             const ProfileKey &profile_key,
                             Callback callback) override {
    PrepareSpaceImpl(space_id, profile_key, /*allow_candidate_rebind=*/true,
                     std::move(callback));
  }

private:
  void PrepareSpaceImpl(const SpaceId &space_id, const ProfileKey &profile_key,
                        bool allow_candidate_rebind, Callback callback) {
    // Re-resolve the Profile by key: it may have been destroyed between the
    // load completion and this queue slot.
    Profile *profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      std::move(callback).Run(HostPreparationResult{false, std::nullopt});
      return;
    }
    const bool known_attempt = restore_gate_.has_profile(profile_key);
    if (!known_attempt && profile->restored_last_session() &&
        !SessionRestore::IsRestoring(profile)) {
      restore_gate_.MarkCompleted(profile_key);
      FinishPrepare(space_id, profile_key, allow_candidate_rebind,
                    std::move(callback));
      return;
    }
    if (restore_gate_.state(profile_key) ==
        workspace::ProfileRestoreGate::State::kCompleted) {
      FinishPrepare(space_id, profile_key, allow_candidate_rebind,
                    std::move(callback));
      return;
    }

    const auto disposition = restore_gate_.Request(
        profile_key,
        base::BindOnce(&ProductionSpaceHostBackend::OnRestoreReady,
                       weak_factory_.GetWeakPtr(), space_id, profile_key,
                       allow_candidate_rebind, std::move(callback)));
    if (disposition ==
            workspace::ProfileRestoreGate::RequestDisposition::kQueued ||
        SessionRestore::IsRestoring(profile)) {
      return;
    }

    // Restore pumps a nested run loop, so unwind any GPUI dispatch first.
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&ProductionSpaceHostBackend::StartRestore,
                                  weak_factory_.GetWeakPtr(), profile_key));
  }

public:
  void OnProfileRestoreComplete(const ProfileKey &profile_key,
                                bool success) override {
    VLOG(1) << "tangent-diag: restore complete " << profile_key.value()
            << " success=" << success;
    Profile *profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      // The profile went away under the restore; nothing can be prepared in
      // it, and its next load restores afresh.
      OnProfileRestoreAbandoned(profile_key);
      return;
    }
    const bool backend_started_restore =
        backend_started_restores_.erase(profile_key) > 0;
    if (!success) {
      // Final either way: the restorer already offered every window it could
      // read, and replaying the same file would only materialize those hosts
      // a second time. The unreadable remainder is lost, as it is for
      // stock Chromium.
      LOG(ERROR) << "tangent-diag: session restore for profile "
                 << profile_key.value()
                 << " hit a read error; continuing with what it restored";
    }
    if (backend_started_restore) {
      CloseStaleVisibleWindows(profile);
    }
    std::vector<workspace::ProfileRestoreGate::Callback> waiters =
        restore_gate_.Complete(profile_key);
    // Post each waiter separately. The first callback can create and bind a
    // host through the coordinator before the next queued prepare resolves
    // the same space, so a restore burst cannot materialize duplicates.
    for (auto &waiter : waiters) {
      base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE, base::BindOnce(std::move(waiter), true));
    }
  }

  void OnProfileRestoreAbandoned(const ProfileKey &profile_key) override {
    VLOG(1) << "tangent-diag: restore abandoned " << profile_key.value();
    backend_started_restores_.erase(profile_key);
    std::vector<workspace::ProfileRestoreGate::Callback> waiters =
        restore_gate_.Abandon(profile_key);
    if (waiters.empty()) {
      // Not in flight: this restorer's exit follows its own completion.
      return;
    }
    if (Profile *profile = LoadedProfileForKey(profile_key.value())) {
      // SessionRestore sets this at attempt start. The attempt processed no
      // window, so the next prepare must replay the session.
      profile->set_restored_last_session(false);
    }
    for (auto &waiter : waiters) {
      base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE, base::BindOnce(std::move(waiter), false));
    }
  }

  bool IsProfileRestoreCompleteForTesting(
      const ProfileKey &profile_key) const override {
    return restore_gate_.state(profile_key) ==
           workspace::ProfileRestoreGate::State::kCompleted;
  }

  void RetireHost(HostHandle host) override {
    TangentPresenterManager::GetInstance()->RetireHost(host);
  }

  // A rebind moves the space's tabs (docs/tab-model.md, "Profile binding and
  // lifetime"). A WebContents cannot change BrowserContext, so each tab is
  // re-created in the candidate host from its navigation history with the
  // same TangentTabId (equal ids in different profiles are valid). Cookies,
  // logins and page state stay with the old profile. Both orders and splits
  // are read back from the two TabStripModels for the receipt.
  std::optional<workspace::RebindTabCarryReceipt>
  CarryTabsForRebind(HostHandle source_host, HostHandle target_host) override {
    TangentPresenterManager *manager = TangentPresenterManager::GetInstance();
    Browser *source = manager->ResolveHostBrowser(source_host);
    Browser *target = manager->ResolveHostBrowser(target_host);
    if (!source || !target || source == target ||
        !HostTabIds(target).empty()) {
      return std::nullopt;
    }
    TabStripModel *source_model = source->tab_strip_model();
    TabStripModel *target_model = target->tab_strip_model();
    bool drop_one_tab =
        std::exchange(g_fail_next_rebind_tab_carry_for_testing, false);
    for (int index = 0; index < source_model->count(); ++index) {
      content::WebContents *contents = source_model->GetWebContentsAt(index);
      const base::Uuid *tab_uuid = TangentTabId::Get(contents);
      if (!IsPresentableContents(contents) || !tab_uuid) {
        continue;
      }
      if (std::exchange(drop_one_tab, false)) {
        continue;
      }
      std::vector<sessions::SerializedNavigationEntry> navigations;
      content::NavigationController &controller = contents->GetController();
      for (int entry = 0; entry < controller.GetEntryCount(); ++entry) {
        navigations.push_back(
            sessions::ContentSerializedNavigationBuilder::FromNavigationEntry(
                entry, controller.GetEntryAtIndex(entry)));
      }
      int selected = controller.GetLastCommittedEntryIndex();
      if (navigations.empty()) {
        // A tab that has not committed its first navigation still has a
        // visible destination; carry that as a one-entry history.
        sessions::SerializedNavigationEntry only;
        only.set_index(0);
        only.set_virtual_url(contents->GetVisibleURL());
        only.set_original_request_url(contents->GetVisibleURL());
        only.set_title(contents->GetTitle());
        only.set_transition_type(ui::PAGE_TRANSITION_AUTO_TOPLEVEL);
        navigations.push_back(std::move(only));
        selected = 0;
      }
      std::map<std::string, std::string> extra_data;
      TangentTabId::PopulateExtraData(contents, &extra_data);
      chrome::AddRestoredTab(
          target, navigations, target_model->count(),
          std::clamp(selected, 0, static_cast<int>(navigations.size()) - 1),
          /*extension_app_id=*/std::string(), /*group=*/std::nullopt,
          /*select=*/false, /*pin=*/false, contents->GetLastActiveTimeTicks(),
          contents->GetLastActiveTime(), /*storage_namespace=*/nullptr,
          sessions::SerializedUserAgentOverride(), extra_data,
          /*from_session_restore=*/false, /*is_active_browser=*/false);
    }
    // Splits follow the tabs: each source split is re-formed from the same
    // two tab ids in the target model.
    for (const std::vector<TabId> &split : HostSplits(source)) {
      content::WebContents *first = ResolveTabInHost(target, split.front());
      content::WebContents *second = ResolveTabInHost(target, split.back());
      if (split.size() != 2 || !first || !second) {
        continue;
      }
      const std::optional<split_tabs::SplitTabId> source_split =
          source_model->GetSplitForTab(source_model->GetIndexOfWebContents(
              ResolveTabInHost(source, split.front())));
      split_tabs::SplitTabData *source_data =
          source_split ? source_model->GetSplitData(*source_split) : nullptr;
      target_model->ActivateTabAt(target_model->GetIndexOfWebContents(first));
      target_model->AddToNewSplit(
          {target_model->GetIndexOfWebContents(second)},
          source_data ? *source_data->visual_data()
                      : split_tabs::SplitTabVisualData(),
          split_tabs::SplitTabCreatedSource::kDuplicateSplit);
    }
    if (const base::Uuid *active_uuid =
            source_model->GetActiveWebContents()
                ? TangentTabId::Get(source_model->GetActiveWebContents())
                : nullptr) {
      if (content::WebContents *active = TangentTabId::FindInModel(
              target_model, *active_uuid)) {
        target_model->ActivateTabAt(target_model->GetIndexOfWebContents(active));
      }
    }
    workspace::RebindTabCarryReceipt receipt{source_host, target_host};
    receipt.source_tabs = HostTabIds(source);
    receipt.carried_tabs = HostTabIds(target);
    receipt.source_splits = HostSplits(source);
    receipt.carried_splits = HostSplits(target);
    return receipt;
  }

  // Host activation follows focus: the coordinator issues this only for the FOCUSED viewport's
  // displayed tab. Chromium behaviors keyed on the host's active tab
  // (foreground insertion, close-selects-neighbor, command targets) then
  // track the window the user is in. No-op when the tab is already active or
  // unresolvable — activation is a follower, never a source of truth.
  void ActivateTab(HostHandle host, const TabId &tab_id) override {
    Browser *browser =
        TangentPresenterManager::GetInstance()->ResolveHostBrowser(host);
    content::WebContents *contents = ResolveTabInHost(browser, tab_id);
    if (!contents) {
      return;
    }
    TabStripModel *model = browser->tab_strip_model();
    const int index = model->GetIndexOfWebContents(contents);
    if (index != TabStripModel::kNoTab && index != model->active_index()) {
      // Activation in a hidden host is side-effect-free at the view layer:
      // the steal-prevention seam
      // suppresses the hidden BrowserView's contents bind, and
      // the claims-aware hider owns visibility for unclaimed tabs. The
      // Browser-side activation machinery (command state, exclusive access)
      // still runs — that is the point of activation-follows-focus.
      VLOG(1) << "tangent-diag: host ActivateTab tab=" << tab_id.value()
              << " contents=" << contents;
      model->ActivateTabAt(index);
    }
  }

  // Favorites-host active-follows-focus: the focused
  // viewport's displayed FAVORITE activates in its owning host — the
  // profile's favorites host, which has no HostHandle (per-profile,
  // presenter-managed, never bound into WorkspaceState), so it resolves
  // through the viewport's committed profile. Same follower discipline as
  // ActivateTab: no-op when the tab is already active or unresolvable, and
  // the active index is never a resolution input.
  void ActivateFavorite(const ViewportId &viewport_id,
                        const TabId &tab_id) override {
    Browser *browser =
        TangentWorkspaceService::GetInstance()->FavoritesHostBrowser(
            viewport_id.value());
    content::WebContents *contents = ResolveTabInHost(browser, tab_id);
    if (!contents) {
      return;
    }
    TabStripModel *model = browser->tab_strip_model();
    const int index = model->GetIndexOfWebContents(contents);
    if (index != TabStripModel::kNoTab && index != model->active_index()) {
      // Like space hosts, activation in the hidden favorites host is
      // view-layer side-effect-free (the steal-prevention seam suppresses
      // the hidden BrowserView's contents bind); the Browser-side
      // activation machinery still runs, which is the point.
      VLOG(1) << "tangent-diag: favorites host ActivateFavorite tab="
              << tab_id.value() << " contents=" << contents;
      model->ActivateTabAt(index);
    }
  }

private:
  void StartRestore(const ProfileKey &profile_key) {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      OnProfileRestoreAbandoned(profile_key);
      return;
    }
    // Another restore may have started after PrepareSpace posted this task.
    // Join it and let the shared completion seam drain this gate.
    if (SessionRestore::IsRestoring(profile)) {
      return;
    }
    // Quit never prepares a host: the space stays hostless, its restore
    // abandoned.
    if (browser_shutdown::IsTryingToQuit() ||
        browser_shutdown::HasShutdownStarted()) {
      VLOG(1) << "tangent-diag: restore abandoned, quitting "
              << profile_key.value();
      OnProfileRestoreAbandoned(profile_key);
      return;
    }
    VLOG(1) << "tangent-diag: restore start " << profile_key.value()
            << " restored_last_session=" << profile->restored_last_session();
    if (!profile->restored_last_session()) {
      backend_started_restores_.insert(profile_key);
      // Asynchronous: the gate opens through the completion seam or the
      // restorer's exit. A synchronous restore nested a run loop here, and a
      // quit that ran inside it shut the session service down under the read,
      // so the restore never returned and quit hung.
      SessionRestore::RestoreSession(profile, /*browser=*/nullptr,
                                     SessionRestore::RESTORE_BROWSER,
                                     StartupTabs());
    }
    // A restore that returned without starting a restorer had no session to
    // replay (or it was already replayed). A restore still running reports
    // through the seam or its restorer's exit.
    if (restore_gate_.state(profile_key) ==
            workspace::ProfileRestoreGate::State::kInFlight &&
        !SessionRestore::IsRestoring(profile)) {
      VLOG(1) << "tangent-diag: restore returned without completion seam "
              << profile_key.value();
      OnProfileRestoreComplete(profile_key, false);
    }
  }

  void OnRestoreReady(const SpaceId &space_id, const ProfileKey &profile_key,
                      bool allow_candidate_rebind, Callback callback,
                      bool success) {
    if (!success) {
      std::move(callback).Run(HostPreparationResult{false, std::nullopt});
      return;
    }
    FinishPrepare(space_id, profile_key, allow_candidate_rebind,
                  std::move(callback));
  }

  // A lazily restored profile owns only hidden space hosts: Tangent has
  // exactly one visible viewport shell (the primary profile's). A non-space
  // window in a secondary profile's session is stale shell state persisted
  // while that profile was primary — disposable by design. Close it instead of letting a second visible window appear mid-run.
  void CloseStaleVisibleWindows(Profile *profile) {
    for (BrowserWindowInterface *window : GetAllBrowserWindowInterfaces()) {
      if (!window || window->GetProfile() != profile ||
          window->IsDeleteScheduled() || IsInternalBrowser(window)) {
        continue;
      }
      Browser *browser = tangent::BrowserForInterface(window);
      if (!browser || !browser->GetWindow()) {
        continue;
      }
      // ONLY restore-materialized windows are stale shell state. The replay
      // can run for a profile that already owns the live viewport driving
      // this very selection (first selection on a profile with no restored
      // session — e.g. a fresh profile, or the browser-test harness), and
      // an unfiltered sweep closed that live viewport mid-selection
      //. A live shell is never CreationSource::kSessionRestore.
      if (BrowserInitState::From(browser)->creation_source() !=
          BrowserInitState::CreationSource::kSessionRestore) {
        continue;
      }
      VLOG(1) << "Closing stale restored visible window of lazily restored "
                 "profile "
              << profile->GetBaseName().AsUTF8Unsafe();
      browser->GetWindow()->Close();
    }
  }

  void FinishPrepare(const SpaceId &space_id, const ProfileKey &profile_key,
                     bool allow_candidate_rebind, Callback callback) {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      std::move(callback).Run(HostPreparationResult{false, std::nullopt});
      return;
    }
    TangentPresenterManager *hosts = TangentPresenterManager::GetInstance();
    TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();
    const std::optional<SpaceRecord> space =
        service->FindSpace(space_id.value());
    if (!space ||
        (!allow_candidate_rebind && space->profile_key != profile_key)) {
      std::move(callback).Run(HostPreparationResult{false, std::nullopt});
      return;
    }
    Browser *bound_host =
        space->host ? hosts->ResolveHostBrowser(*space->host) : nullptr;
    VLOG(1) << "tangent-diag: host prepare space=" << space_id.value()
            << " bound="
            << (space->host ? base::NumberToString(space->host->value())
                            : std::string("none"))
            << " resolved=" << bound_host << " profile_match="
            << (bound_host && bound_host->GetProfile() == profile);
    if (space->profile_key == profile_key && space->host) {
      Browser *host = bound_host;
      if (!host || host->GetProfile() != profile ||
          GetInternalBrowserRole(host->GetSessionID().id()) !=
              InternalBrowserRole::kSpace) {
        std::move(callback).Run(HostPreparationResult{false, std::nullopt});
        return;
      }
      std::move(callback).Run(HostPreparationResult{
          true, PreparedHost{space_id, profile_key, *space->host}});
      return;
    }
    std::optional<TangentPresenterManager::RegisteredSpaceHost> created =
        hosts->CreateSpaceBrowser(space_id.value(), profile);
    if (!created) {
      std::move(callback).Run(HostPreparationResult{false, std::nullopt});
      return;
    }
    std::move(callback).Run(HostPreparationResult{
        true, PreparedHost{space_id, profile_key, created->handle}});
  }

  workspace::ProfileRestoreGate restore_gate_;
  std::set<ProfileKey> backend_started_restores_;

  base::WeakPtrFactory<ProductionSpaceHostBackend> weak_factory_{this};
};

// Production FavoriteBackend. All Browser/BookmarkModel knowledge is
// confined here; the coordinator sees only checked booleans and value ids.
// The one host holding `tab_id` live in `profile` (a space host or the
// profile's favorites host), from the workspace resolver.
Browser *LiveHostOf(Profile *profile, const TabId &tab_id) {
  return TangentWorkspaceService::GetInstance()
      ->Resolve(workspace::TabTarget{ProfileKey(ProfileRuntimeKey(profile)),
                                     tab_id})
      .host;
}

class ProductionFavoriteBackend : public workspace::FavoriteBackend {
public:
  FavoriteRowResolution ResolveRowAndLiveInstance(
      const SpaceId &space_id, const ProfileKey &profile_key,
      const std::string &saved_id, const TabId &tab_id) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id.value());
    const base::Uuid saved_uuid = base::Uuid::ParseLowercase(saved_id);
    const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id.value());
    if (!profile || !bridge || !bridge->ready() || !space_uuid.is_valid() ||
        !saved_uuid.is_valid() || !tab_uuid.is_valid()) {
      return {};
    }
    std::optional<TangentSavedTabBridge::Row> row =
        bridge->RowForSavedIdForMutation(space_uuid, saved_uuid);
    if (!row || row->is_folder || row->tab_id != tab_uuid) {
      return {};
    }

    // Identity cardinality is checked across both host classes before any
    // transaction decides whether the durable row is already at its desired
    // membership. This is what translates an externally moved bookmark row:
    // the row may already say Favorite while its one live instance still
    // resides in the space host.
    Browser *space_host =
        TangentWorkspaceService::GetInstance()->SpaceHostBrowser(
            space_id.value());
    Browser *favorites_host =
        TangentPresenterManager::GetInstance()->GetFavoritesBrowser(profile);
    content::WebContents *in_space = ResolveTabInHost(space_host, tab_id);
    content::WebContents *in_favorites =
        ResolveTabInHost(favorites_host, tab_id);
    return {true, row->is_favorite, in_space || in_favorites,
            in_space || in_favorites
                ? std::make_optional(in_favorites != nullptr)
                : std::nullopt};
  }

  workspace::FavoriteTargetPreparation
  PrepareTargetHost(const SpaceId &space_id, const ProfileKey &profile_key,
                    bool favorite) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      return {};
    }
    TangentPresenterManager *hosts = TangentPresenterManager::GetInstance();
    Browser *target =
        favorite ? hosts->GetOrCreateFavoritesBrowser(profile)
                 : TangentWorkspaceService::GetInstance()->SpaceHostBrowser(
                       space_id.value());
    std::optional<TangentPresenterManager::RegisteredSpaceHost> created;
    if (!favorite && !target) {
      const std::optional<SpaceRecord> space =
          TangentWorkspaceService::GetInstance()->FindSpace(space_id.value());
      // A coordinator binding that currently fails physical resolution stays
      // failed closed until its teardown notification unbinds it. Never
      // create a second host behind an existing binding.
      if (!space || space->profile_key != profile_key || space->host) {
        return {};
      }
      created = hosts->CreateSpaceBrowser(space_id.value(), profile);
      target = created ? created->browser : nullptr;
    }
    if (!target || target->GetProfile() != profile) {
      return {};
    }
    const InternalBrowserRole expected =
        favorite ? InternalBrowserRole::kFavoritesHost
                 : InternalBrowserRole::kSpace;
    if (GetInternalBrowserRole(target->GetSessionID().id()) != expected) {
      return {};
    }
    if (favorite) {
      return {true, std::nullopt};
    }
    const std::optional<SpaceRecord> space =
        TangentWorkspaceService::GetInstance()->FindSpace(space_id.value());
    const std::optional<HostHandle> handle =
        created ? std::make_optional(created->handle)
                : (space ? space->host : std::nullopt);
    if (!handle) {
      return {};
    }
    return {true, PreparedHost{space_id, profile_key, *handle}};
  }

  bool BeginProjectionSuppression(const ProfileKey &profile_key) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    if (!bridge || !bridge->BeginFavoriteTransactionProjectionSuppression()) {
      return false;
    }
    ExtensionTopology::GetInstance()->BeginEmitSuppression();
    return true;
  }

  void EndProjectionSuppression(const ProfileKey &profile_key) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    CHECK(bridge);
    bridge->EndFavoriteTransactionProjectionSuppression();
    // End extension suppression last: ending the Saved/GPUI barrier may
    // synchronously fan out observers. Their EmitDiffs calls remain dirty-only
    // until this outer barrier derives the completed transaction once.
    ExtensionTopology::GetInstance()->EndEmitSuppression();
  }

  std::optional<FavoriteLiveMoveReceipt>
  MoveLiveInstance(const SpaceId &space_id, const ProfileKey &profile_key,
                   const TabId &tab_id, bool favorite, bool activate_target,
                   std::optional<HostHandle> prepared_space_host) override {
    return Move(space_id, profile_key, tab_id, favorite, activate_target,
                prepared_space_host);
  }

  bool UndoLiveInstanceMove(const FavoriteLiveMoveReceipt &receipt) override {
    Profile *profile = LoadedProfileForKey(receipt.profile_key.value());
    if (!profile) {
      return false;
    }
    Browser *space_host =
        receipt.prepared_space_host
            ? TangentPresenterManager::GetInstance()->ResolveHostBrowser(
                  *receipt.prepared_space_host)
            : TangentWorkspaceService::GetInstance()->SpaceHostBrowser(
                  receipt.space_id.value());
    Browser *favorites_host =
        TangentPresenterManager::GetInstance()->GetFavoritesBrowser(profile);
    Browser *original_source =
        receipt.moved_to_favorite ? space_host : favorites_host;
    Browser *original_target =
        receipt.moved_to_favorite ? favorites_host : space_host;
    return UndoTabModelBetweenHosts(original_source, original_target,
                                    receipt.host_move);
  }

  bool RecoverLiveInstanceToDurableState(
      const SpaceId &space_id, const ProfileKey &profile_key,
      const TabId &tab_id, bool durable_favorite,
      std::optional<HostHandle> prepared_space_host) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    Browser *space_host =
        prepared_space_host
            ? TangentPresenterManager::GetInstance()->ResolveHostBrowser(
                  *prepared_space_host)
            : TangentWorkspaceService::GetInstance()->SpaceHostBrowser(
                  space_id.value());
    if (!profile && space_host) {
      profile = space_host->GetProfile();
    }
    Browser *favorites_host =
        profile ? TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
                      profile)
                : nullptr;
    if (!space_host || !favorites_host || !profile ||
        space_host->GetProfile() != profile ||
        favorites_host->GetProfile() != profile) {
      // Target retirement during a foreign observer callback makes exact
      // restoration impossible. Unload any surviving wrong-host instance;
      // the BookmarkModel row remains the complete durable recovery state.
      return DiscardTabFromHost(space_host, tab_id) &&
             DiscardTabFromHost(favorites_host, tab_id);
    }
    Browser *durable_host = durable_favorite ? favorites_host : space_host;
    Browser *wrong_host = durable_favorite ? space_host : favorites_host;
    content::WebContents *durable_contents =
        ResolveTabInHost(durable_host, tab_id);
    content::WebContents *wrong_contents = ResolveTabInHost(wrong_host, tab_id);
    if (durable_contents && wrong_contents) {
      return DiscardTabFromHost(wrong_host, tab_id);
    }
    if (durable_contents || !wrong_contents) {
      // Missing from both hosts is the valid unloaded-row state.
      return true;
    }
    const std::optional<FavoriteLiveMoveReceipt> recovered =
        MoveTabModelBetweenFavoriteHosts(
            wrong_host, durable_host, space_id, profile_key, tab_id,
            durable_favorite, /*activate_target=*/false, prepared_space_host);
    if (recovered && ResolveTabInHost(durable_host, tab_id) == wrong_contents &&
        !ResolveTabInHost(wrong_host, tab_id)) {
      return true;
    }
    // Identity/index churn can invalidate the exact receipt a second time.
    // Fail closed to the unloaded saved-row state instead of publishing
    // contradictory host kind.
    return DiscardTabFromHost(durable_host, tab_id) &&
           DiscardTabFromHost(wrong_host, tab_id);
  }

  bool MoveBookmarkRow(const SpaceId &space_id, const ProfileKey &profile_key,
                       const std::string &saved_id, bool favorite,
                       std::optional<SavedRowPlacement> placement) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id.value());
    const base::Uuid saved_uuid = base::Uuid::ParseLowercase(saved_id);
    if (!bridge || !space_uuid.is_valid() || !saved_uuid.is_valid()) {
      return false;
    }
    const std::optional<SpaceRecord> space =
        TangentWorkspaceService::GetInstance()->FindSpace(space_id.value());
    bool moved = false;
    if (placement && !favorite) {
      std::optional<base::Uuid> folder_uuid;
      if (!placement->folder_id.empty()) {
        base::Uuid parsed = base::Uuid::ParseLowercase(placement->folder_id);
        if (!parsed.is_valid()) {
          return false;
        }
        folder_uuid = parsed;
      }
      std::optional<TangentSavedTabBridge::InsertBefore> before;
      if (placement->before_saved_id) {
        base::Uuid parsed =
            base::Uuid::ParseLowercase(*placement->before_saved_id);
        if (!parsed.is_valid()) {
          return false;
        }
        before = TangentSavedTabBridge::InsertBefore(parsed);
      }
      moved = bridge->MoveFavoriteToFolder(space_uuid, saved_uuid, folder_uuid,
                                           before);
    } else {
      moved =
          bridge->SetFavorite(space_uuid, space ? space->name : std::string(),
                              saved_uuid, favorite);
    }
    // The bridge verifies its own effect against the model and replays it
    // when a synchronous observer disturbed it; `moved` is that receipt.
    return moved;
  }

  bool RemoveBookmarkRow(const SpaceId &space_id, const ProfileKey &profile_key,
                         const std::string &saved_id) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id.value());
    const base::Uuid saved_uuid = base::Uuid::ParseLowercase(saved_id);
    return bridge && space_uuid.is_valid() && saved_uuid.is_valid() &&
           bridge->RemoveRow(space_uuid, saved_uuid);
  }

  bool CanRemoveSpaceFolder(const SpaceId &space_id,
                            const ProfileKey &profile_key) override {
    TangentSavedTabBridge *bridge = TangentSavedTabBridge::GetForProfile(
        LoadedProfileForKey(profile_key.value()));
    return bridge &&
           bridge->CanRemoveSpaceFolder(
               base::Uuid::ParseLowercase(space_id.value()));
  }

  bool RemoveSpaceFolder(const SpaceId &space_id,
                         const ProfileKey &profile_key) override {
    TangentSavedTabBridge *bridge = TangentSavedTabBridge::GetForProfile(
        LoadedProfileForKey(profile_key.value()));
    return bridge && bridge->RemoveSpaceFolder(
                         base::Uuid::ParseLowercase(space_id.value()));
  }

  bool CanMoveSpaceFolder(const SpaceId &space_id,
                          const ProfileKey &source_profile_key,
                          const ProfileKey &target_profile_key) override {
    TangentSavedTabBridge *source = TangentSavedTabBridge::GetForProfile(
        LoadedProfileForKey(source_profile_key.value()));
    TangentSavedTabBridge *target = TangentSavedTabBridge::GetForProfile(
        LoadedProfileForKey(target_profile_key.value()));
    return source && target &&
           source->CanCopySpaceFolderTo(
               *target, base::Uuid::ParseLowercase(space_id.value()));
  }

  std::optional<workspace::SpaceFolderCopyReceipt>
  CopySpaceFolderToProfile(const SpaceId &space_id,
                           const ProfileKey &source_profile_key,
                           const ProfileKey &target_profile_key) override {
    TangentSavedTabBridge *source = TangentSavedTabBridge::GetForProfile(
        LoadedProfileForKey(source_profile_key.value()));
    TangentSavedTabBridge *target = TangentSavedTabBridge::GetForProfile(
        LoadedProfileForKey(target_profile_key.value()));
    if (!source || !target) {
      return std::nullopt;
    }
    const std::optional<TangentSavedTabBridge::SpaceFolderCopyCounts> counts =
        source->CopySpaceFolderTo(
            *target, base::Uuid::ParseLowercase(space_id.value()));
    if (!counts) {
      return std::nullopt;
    }
    return workspace::SpaceFolderCopyReceipt{
        space_id, source_profile_key, target_profile_key,
        counts->source_nodes, counts->copied_nodes};
  }

  bool UndoSpaceFolderCopy(
      const workspace::SpaceFolderCopyReceipt &receipt) override {
    return RemoveSpaceFolder(receipt.space_id, receipt.target_profile_key);
  }

  SavedSpaceLiveResolution ResolveSavedSpaceLiveInstance(
      const SpaceId &source_space_id, const SpaceId &target_space_id,
      const ProfileKey &profile_key, const TabId &tab_id) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();
    Browser *source = service->SpaceHostBrowser(source_space_id.value());
    Browser *target = service->SpaceHostBrowser(target_space_id.value());
    if (!profile || !source || !target || source == target ||
        source->GetProfile() != profile || target->GetProfile() != profile) {
      return {};
    }
    Browser *live_host = LiveHostOf(profile, tab_id);
    if (live_host && live_host != source && live_host != target) {
      return {};
    }
    return {true, live_host != nullptr, live_host == target};
  }

  FavoriteLiveResolution
  ResolveFavoriteLiveInstance(const ProfileKey &profile_key,
                              const TabId &tab_id) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      return {};
    }
    Browser *live_host = LiveHostOf(profile, tab_id);
    return {true, live_host != nullptr,
            live_host &&
                live_host == TangentPresenterManager::GetInstance()
                                 ->GetFavoritesBrowser(profile)};
  }

  std::optional<SavedSpaceLiveMoveReceipt> MoveSavedLiveInstanceBetweenSpaces(
      const SpaceId &source_space_id, const SpaceId &target_space_id,
      const ProfileKey &profile_key, const TabId &tab_id,
      std::optional<size_t> target_index) override {
    TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();
    return MoveTabModelBetweenSpaceHosts(
        service->SpaceHostBrowser(source_space_id.value()),
        service->SpaceHostBrowser(target_space_id.value()), source_space_id,
        target_space_id, profile_key, tab_id, target_index);
  }

  ExtensionTabMoveResolution ResolveExtensionTabMove(
      const SpaceId &source_space_id, const SpaceId &target_space_id,
      const ProfileKey &profile_key, const TabId &tab_id) override {
    const SavedSpaceLiveResolution live = ResolveSavedSpaceLiveInstance(
        source_space_id, target_space_id, profile_key, tab_id);
    if (!live.success || !live.has_live_instance || live.live_in_target) {
      return {};
    }
    Profile *profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      return {};
    }
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id.value());
    if (!bridge || !tab_uuid.is_valid()) {
      return {};
    }

    std::optional<std::string> saved_id;
    size_t matches = 0;
    for (const SpaceRecord &space :
         TangentWorkspaceService::GetInstance()->state().Snapshot().spaces) {
      if (space.profile_key != profile_key) {
        continue;
      }
      const base::Uuid space_uuid =
          base::Uuid::ParseLowercase(space.id.value());
      for (const TangentSavedTabBridge::Row &row :
           bridge->RowsForSpace(space_uuid)) {
        if (!row.is_folder && row.tab_id == tab_uuid) {
          ++matches;
          if (space.id == source_space_id) {
            saved_id = row.saved_id.AsLowercaseString();
          }
        }
      }
    }
    for (const TangentSavedTabBridge::Row &row : bridge->FavoriteRows()) {
      if (row.tab_id == tab_uuid) {
        ++matches;
      }
    }
    if (matches > 1 || (matches == 1 && !saved_id)) {
      return {};
    }
    return {true, std::move(saved_id)};
  }

  std::optional<SavedRowSpaceMoveReceipt>
  MoveSavedRowBetweenSpaces(const SpaceId &source_space_id,
                            const SpaceId &target_space_id,
                            const ProfileKey &profile_key, const TabId &tab_id,
                            const std::string &saved_id,
                            std::optional<size_t> target_index) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      return std::nullopt;
    }
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    const std::optional<SpaceRecord> target =
        TangentWorkspaceService::GetInstance()->FindSpace(
            target_space_id.value());
    const base::Uuid source_uuid =
        base::Uuid::ParseLowercase(source_space_id.value());
    const base::Uuid target_uuid =
        base::Uuid::ParseLowercase(target_space_id.value());
    const base::Uuid saved_uuid = base::Uuid::ParseLowercase(saved_id);
    if (!bridge || !target || target->profile_key != profile_key ||
        !source_uuid.is_valid() || !target_uuid.is_valid() ||
        !saved_uuid.is_valid()) {
      return std::nullopt;
    }
    const std::optional<TangentSavedTabBridge::SpaceMoveReceipt> receipt =
        bridge->MoveRowBetweenSpaces(source_uuid, target_uuid, target->name,
                                     saved_uuid, target_index);
    if (!receipt) {
      return std::nullopt;
    }
    return SavedRowSpaceMoveReceipt{
        source_space_id,
        target_space_id,
        profile_key,
        tab_id,
        saved_id,
        receipt->source_parent_id.AsLowercaseString(),
        receipt->target_parent_id.AsLowercaseString(),
        receipt->source_index,
        receipt->target_index,
        receipt->target_folder_created};
  }

  std::optional<workspace::SelectionTabMoveResolution> ResolveSelectionTabMove(
      const SpaceId& source,
      const SpaceId& destination,
      const ProfileKey& profile,
      const workspace::SidebarTabTarget& row) override {
    auto* service = TangentWorkspaceService::GetInstance();
    std::optional<std::string> saved_id;
    TabId tab_id;
    if (const auto* saved = std::get_if<workspace::SavedTarget>(&row)) {
      if (saved->space_id != source || saved->profile_key != profile) {
        return std::nullopt;
      }
      const auto resolved = service->Resolve(*saved);
      const auto space_uuid = base::Uuid::ParseLowercase(source.value());
      const auto saved_uuid =
          base::Uuid::ParseLowercase(saved->saved_id.value());
      const auto saved_row =
          resolved ? resolved.bridge->RowForSavedId(space_uuid, saved_uuid)
                   : std::nullopt;
      if (!saved_row || saved_row->is_favorite || saved_row->is_folder ||
          !saved_row->tab_id.is_valid() ||
          resolved.bridge->SavedSplitForTabId(space_uuid, saved_row->tab_id)) {
        return std::nullopt;
      }
      saved_id = saved->saved_id.value();
      tab_id = TabId(saved_row->tab_id.AsLowercaseString());
    } else {
      const auto& live = std::get<workspace::TabTarget>(row);
      if (live.profile_key != profile) {
        return std::nullopt;
      }
      tab_id = live.tab_id;
    }

    const auto live =
        ResolveSavedSpaceLiveInstance(source, destination, profile, tab_id);
    if (!live.success || live.live_in_target ||
        (!saved_id && !live.has_live_instance)) {
      return std::nullopt;
    }
    if (live.has_live_instance) {
      const auto resolved =
          ResolveExtensionTabMove(source, destination, profile, tab_id);
      Browser* host = service->SpaceHostBrowser(source.value());
      TabStripModel* model = host->tab_strip_model();
      const int index =
          model->GetIndexOfWebContents(ResolveTabInHost(host, tab_id));
      if (!resolved.success || resolved.saved_id != saved_id ||
          index == TabStripModel::kNoTab || model->GetSplitForTab(index)) {
        return std::nullopt;
      }
    }
    return workspace::SelectionTabMoveResolution{tab_id, std::move(saved_id),
                                                 live.has_live_instance};
  }

  bool UndoSavedSpaceLiveMove(
      const SavedSpaceLiveMoveReceipt& receipt) override {
    auto* service = TangentWorkspaceService::GetInstance();
    return receipt.host_move &&
           UndoTabModelBetweenHosts(
               service->SpaceHostBrowser(receipt.source_space_id.value()),
               service->SpaceHostBrowser(receipt.target_space_id.value()),
               *receipt.host_move);
  }

  bool UndoSavedRowMove(const SavedRowSpaceMoveReceipt &receipt) override {
    Profile *profile = LoadedProfileForKey(receipt.profile_key.value());
    if (!profile) {
      return false;
    }
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    const base::Uuid saved_id = base::Uuid::ParseLowercase(receipt.saved_id);
    const base::Uuid source_parent_id =
        base::Uuid::ParseLowercase(receipt.source_parent_id);
    const base::Uuid target_parent_id =
        base::Uuid::ParseLowercase(receipt.target_parent_id);
    if (!bridge || !saved_id.is_valid() || !source_parent_id.is_valid() ||
        !target_parent_id.is_valid()) {
      return false;
    }
    return bridge->UndoRowBetweenSpaces(TangentSavedTabBridge::SpaceMoveReceipt{
        saved_id, source_parent_id, target_parent_id, receipt.source_index,
        receipt.target_index, receipt.target_folder_created});
  }

  void SyncSavedTabs(const ProfileKey &profile_key) override {
    SyncSavedTabsToViewportViews();
  }

private:
  std::optional<FavoriteLiveMoveReceipt>
  Move(const SpaceId &space_id, const ProfileKey &profile_key,
       const TabId &tab_id, bool favorite, bool activate_target,
       std::optional<HostHandle> prepared_space_host) {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      return std::nullopt;
    }
    Browser *space_host =
        prepared_space_host
            ? TangentPresenterManager::GetInstance()->ResolveHostBrowser(
                  *prepared_space_host)
            : TangentWorkspaceService::GetInstance()->SpaceHostBrowser(
                  space_id.value());
    Browser *favorites_host =
        TangentPresenterManager::GetInstance()->GetFavoritesBrowser(profile);
    Browser *source = favorite ? space_host : favorites_host;
    Browser *target = favorite ? favorites_host : space_host;
    return MoveTabModelBetweenFavoriteHosts(
        source, target, space_id, profile_key, tab_id, favorite,
        activate_target, prepared_space_host);
  }
};

// PresentationBackend over the viewport's TransplantController. The native
// attach never focuses; Focus runs post-commit.
// Resolves the viewport's displayed tab by TangentTabId uuid
// — the coordinator stays browser-free and this
// backend reports the tab it actually attached. Tab-id lookup spans the
// committed space host AND the profile's favorites host: a favorite instance attaches from the favorites host
// with is_favorite reported back; only the space host participates in the
// host-active / nearest-by-index fallbacks.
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
    // Resolves a requested tab id across the two structurally legal hosts.
    // Phase 4.3 deleted the favorites-host-first shadow preference together
    // with every duplicate path: ids are unique across these two hosts within
    // `profile_key`, so the ordinary committed host lookup needs no
    // exceptional outranking rule. Excluded (claimed-elsewhere) instances are
    // already filtered to that same profile namespace and resolve to null.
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
    // Split resolution (Phase 3.5, splits-in-foundation): when the resolved
    // tab IsSplit in the committed SPACE host, present BOTH split tabs in
    // host visual order with the resolved tab as active pane. Space-host-only
    // by construction: a favorites-host instance never resolves a split
    // (splits never form around a displayed favorite), and the split FACT
    // (membership, visual data) stays the host TabStripModel's — this only
    // projects it.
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
      content::WebContents *first =
          split_members.size() == 2 ? split_members[0]->GetContents() : nullptr;
      content::WebContents *second =
          split_members.size() == 2 ? split_members[1]->GetContents() : nullptr;
      content::WebContents *other = first == contents ? second : first;
      if (first && second && (first == contents || second == contents) &&
          IsPresentableContents(other) && !excluded(other)) {
        bool previous_restored = true;
        if (!transplant->ReplaceAttachedSplit(
                {TransplantPane{first, target}, TransplantPane{second, target}},
                /*active_pane=*/contents == first ? 0 : 1,
                split_data->visual_data()->split_ratio(), &previous_restored)) {
          // Both-or-nothing: the transplant restored the previous
          // presentation whole; fail the replace.
          LOG(ERROR) << "tangent-diag: presentation replace viewport="
                     << viewport_id.value() << " could not attach split "
                     << split_id->ToString();
          PresentationReplaceResult failed;
          failed.previous_restored = previous_restored;
          return failed;
        }
        PresentationReplaceResult split_result;
        split_result.success = true;
        split_result.displayed_split = DisplayedSplit{
            TabId(split_id->ToString()),
            {DisplayedTab{
                 TabId(TangentTabId::GetOrCreate(first).AsLowercaseString()),
                 /*is_favorite=*/false},
             DisplayedTab{
                 TabId(TangentTabId::GetOrCreate(second).AsLowercaseString()),
                 /*is_favorite=*/false}},
            /*active_pane=*/contents == first ? 0 : 1};
        return split_result;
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
                              side, excluded, false);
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
                              side, excluded, true);
  }

  PresentationReplaceResult CreateSplitForTabs(
      const ViewportId& viewport_id,
      HostHandle host,
      const ProfileKey& profile_key,
      const TabId& anchor,
      const TabId& other,
      std::optional<SplitSide> side,
      const std::vector<TabId>& excluded,
      bool allow_background_anchor) {
    Browser* browser = ResolveHostOwnedBy(host, profile_key);
    if (!browser || std::ranges::contains(excluded, anchor) ||
        std::ranges::contains(excluded, other)) {
      return {};
    }
    return FormSplit(viewport_id, browser, ResolveTabInHost(browser, anchor),
                     anchor, ResolveTabInHost(browser, other), other, side,
                     /*joining_active=*/false,
                     split_tabs::SplitTabCreatedSource::kTabContextMenu,
                     allow_background_anchor);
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
    if (!split || !transplant || !std::isfinite(ratio) || ratio <= 0.0 ||
        ratio >= 1.0 || std::exchange(fail_next_replace_for_testing_, false)) {
      return false;
    }
    split_tabs::SplitTabData *data = split->model->GetSplitData(split->id);
    const double old_ratio = data->visual_data()->split_ratio();
    const std::array<TransplantPane, 2> panes{
        TransplantPane{split->first.get(), browser},
        TransplantPane{split->second.get(), browser}};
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
    if (!split || !transplant ||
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
            {TransplantPane{split->second.get(), browser},
             TransplantPane{split->first.get(), browser}},
            swapped_active, swapped_ratio, &previous_restored)) {
      PresentationReplaceResult failed;
      failed.previous_restored = previous_restored;
      return failed;
    }
    // Sizes follow the tabs: the order reverses and pane 0's share becomes
    // the old pane 1's.
    model->ReverseTabsInSplit(split->id);
    model->UpdateSplitRatio(split->id, swapped_ratio);
    split_tabs::SplitTabData *data = model->GetSplitData(split->id);
    const std::vector<tabs::TabInterface *> order =
        data ? data->ListTabs() : std::vector<tabs::TabInterface *>();
    if (order.size() != 2 || order[0]->GetContents() != split->second ||
        order[1]->GetContents() != split->first ||
        data->visual_data()->split_ratio() != swapped_ratio) {
      // The model did not reverse: put the old order back in both and
      // report the failure with what the read-back shows.
      LOG(ERROR) << "tangent-diag: split swap did not read back for split "
                 << split->id.ToString();
      if (order.size() == 2 && order[0]->GetContents() == split->second) {
        model->ReverseTabsInSplit(split->id);
      }
      if (data) {
        model->UpdateSplitRatio(split->id, ratio);
      }
      PresentationReplaceResult failed;
      failed.previous_restored = transplant->ReplaceAttachedSplit(
          {TransplantPane{split->first.get(), browser},
           TransplantPane{split->second.get(), browser}},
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
                 const std::string &url, SplitSide side,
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
        model->active_index() != anchor_index ||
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
                        opened_tab, side, /*joining_active=*/true,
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
    if (!browser ||
        (displayed_split.active_pane != 0 &&
         displayed_split.active_pane != 1)) {
      return {};
    }
    TabStripModel *model = browser->tab_strip_model();
    content::WebContents *first =
        ResolveTabInHost(browser, displayed_split.panes[0].tab_id);
    content::WebContents *second =
        ResolveTabInHost(browser, displayed_split.panes[1].tab_id);
    content::WebContents *active =
        displayed_split.active_pane == 0 ? first : second;
    const int active_index = model->GetIndexOfWebContents(active);
    const std::optional<split_tabs::SplitTabId> split_id =
        active_index == TabStripModel::kNoTab
            ? std::nullopt
            : model->GetSplitForTab(active_index);
    split_tabs::SplitTabData *split_data =
        split_id ? model->GetSplitData(*split_id) : nullptr;
    if (!split_id || split_id->ToString() != displayed_split.split_id.value() ||
        !split_data || !first || !second || first == second ||
        std::ranges::contains(excluded_tabs, displayed_split.panes[0].tab_id) ||
        std::ranges::contains(excluded_tabs, displayed_split.panes[1].tab_id)) {
      return {};
    }
    const std::vector<tabs::TabInterface *> split_tabs = split_data->ListTabs();
    if (split_tabs.size() != 2 || split_tabs[0]->GetContents() != first ||
        split_tabs[1]->GetContents() != second) {
      return {};
    }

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
    model->RemoveSplit(*split_id);
    CHECK(!model->ContainsSplit(*split_id));
    CHECK(!model->GetSplitForTab(model->GetIndexOfWebContents(first)));
    CHECK(!model->GetSplitForTab(model->GetIndexOfWebContents(second)));

    PresentationReplaceResult result;
    result.success = true;
    result.displayed_tab = displayed_split.panes[displayed_split.active_pane];
    return result;
  }

  // The host model's split for `displayed_split`, validated: the split the
  // record names, its two tabs in the recorded order, neither excluded.
  struct ModelSplit {
    raw_ptr<TabStripModel> model;
    split_tabs::SplitTabId id;
    raw_ptr<content::WebContents> first;
    raw_ptr<content::WebContents> second;
  };
  std::optional<ModelSplit>
  ResolveModelSplit(Browser *browser, const DisplayedSplit &displayed_split,
                    const std::vector<TabId> &excluded_tabs) {
    if (displayed_split.active_pane != 0 && displayed_split.active_pane != 1) {
      return std::nullopt;
    }
    TabStripModel *model = browser->tab_strip_model();
    content::WebContents *first =
        ResolveTabInHost(browser, displayed_split.panes[0].tab_id);
    content::WebContents *second =
        ResolveTabInHost(browser, displayed_split.panes[1].tab_id);
    const int first_index = model->GetIndexOfWebContents(first);
    const std::optional<split_tabs::SplitTabId> split_id =
        first_index == TabStripModel::kNoTab
            ? std::nullopt
            : model->GetSplitForTab(first_index);
    split_tabs::SplitTabData *data =
        split_id ? model->GetSplitData(*split_id) : nullptr;
    if (!data || !first || !second || first == second ||
        split_id->ToString() != displayed_split.split_id.value() ||
        std::ranges::contains(excluded_tabs, displayed_split.panes[0].tab_id) ||
        std::ranges::contains(excluded_tabs, displayed_split.panes[1].tab_id)) {
      return std::nullopt;
    }
    const std::vector<tabs::TabInterface *> tabs = data->ListTabs();
    if (tabs.size() != 2 || tabs[0]->GetContents() != first ||
        tabs[1]->GetContents() != second) {
      return std::nullopt;
    }
    return ModelSplit{model, *split_id, first, second};
  }

  // The viewport's presenter, only while it shows exactly `split`'s panes in
  // its order: a ratio or swap acts on what is shown, never on a stale
  // record.
  TransplantController *
  ShownSplitTransplant(const ViewportId &viewport_id,
                       const std::optional<ModelSplit> &split) {
    TangentBrowserView *view = ResolveViewportView(viewport_id.value());
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    if (!split || !transplant || transplant->pane_contents(0) != split->first ||
        transplant->pane_contents(1) != split->second) {
      return nullptr;
    }
    return transplant;
  }

  // The one split-forming effect, shared by create and open-URL. `anchor` is
  // the model's active tab, shown Single; `joining` takes `side` of it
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
                                      bool allow_background_anchor = false) {
    TabStripModel *model = browser->tab_strip_model();
    const int anchor_index = model->GetIndexOfWebContents(anchor);
    const int joining_index = model->GetIndexOfWebContents(joining);
    if (!anchor || !joining || anchor == joining ||
        anchor_index == TabStripModel::kNoTab ||
        joining_index == TabStripModel::kNoTab ||
        (!allow_background_anchor && model->active_index() != anchor_index) ||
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
    const bool needs_move = joining_left != (joining_index < anchor_index);
    // A move across the pinned boundary would not land beside the anchor,
    // so a side that needs one there is refused rather than approximated.
    if (needs_move &&
        model->IsTabPinned(anchor_index) != model->IsTabPinned(joining_index)) {
      return {};
    }

    TangentBrowserView *view = ResolveViewportView(viewport_id.value());
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    if (!transplant || std::exchange(fail_next_replace_for_testing_, false)) {
      return {};
    }

    // AddToNewSplit keeps the two tabs' relative order, so the requested
    // order is the visual order once `joining` sits on its side. Verify the
    // fallible native effect in that order before the split fact exists.
    const std::array<TransplantPane, 2> panes =
        joining_left ? std::array{TransplantPane{joining, browser},
                                  TransplantPane{anchor, browser}}
                     : std::array{TransplantPane{anchor, browser},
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

    int joining_at = joining_index;
    if (needs_move) {
      // Removing `joining` and inserting it at the anchor's index lands it
      // immediately before the anchor (it was after) or after it (it was
      // before). The selection follows the contents, so the anchor stays
      // active.
      joining_at = model->MoveWebContentsAt(joining_index, anchor_index,
                                            /*select_after_move=*/false);
      const int anchor_now = model->GetIndexOfWebContents(anchor);
      if (joining_at != anchor_now + (joining_left ? -1 : 1) ||
          model->active_index() != anchor_now) {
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

    // The model commit is now infallible under the coordinator's synchronous
    // FIFO dispatch. Keeping it after native verification also confines
    // RecordSplitTabCreated/LogSplitViewCreatedUKM to successful creates.
    const split_tabs::SplitTabId split_id = model->AddToNewSplit(
        allow_background_anchor ? std::vector<int>{anchor_index, joining_at}
                                : std::vector<int>{joining_at},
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
          std::array{std::min(anchor_index, joining_index),
                     std::max(anchor_index, joining_index)};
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

  PresentationReplaceResult
  ReplaceSplitPane(const ViewportId &viewport_id, HostHandle host,
                   const ProfileKey &profile_key,
                   const DisplayedSplit &displayed_split, int pane,
                   const TabId &replacement, bool replacement_active,
                   const std::vector<TabId> &excluded_tabs) override {
    Browser *browser = ResolveHostOwnedBy(host, profile_key);
    const std::optional<ModelSplit> split =
        browser && (pane == 0 || pane == 1)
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
    content::WebContents *replaced =
        pane == 0 ? split->first.get() : split->second.get();
    content::WebContents *kept =
        pane == 0 ? split->second.get() : split->first.get();
    const int incoming_index = model->GetIndexOfWebContents(incoming);
    const int replaced_index = model->GetIndexOfWebContents(replaced);
    // UpdateTabInSplit carries pinned state across the swap; a pane and a
    // replacement on different sides of the pinned boundary would change
    // one of them, so that is refused rather than approximated.
    if (incoming_index == TabStripModel::kNoTab ||
        model->GetSplitForTab(incoming_index) ||
        model->IsTabPinned(incoming_index) !=
            model->IsTabPinned(replaced_index) ||
        std::exchange(fail_next_replace_for_testing_, false)) {
      return {};
    }
    const double ratio =
        model->GetSplitData(split->id)->visual_data()->split_ratio();
    const int active_pane = replacement_active ? pane : 1 - pane;
    std::array<TransplantPane, 2> panes{TransplantPane{split->first, browser},
                                        TransplantPane{split->second, browser}};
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
    const int restore_active = model->active_index();
    model->ActivateTabAt(replacement_active ? replaced_index
                                            : model->GetIndexOfWebContents(kept));
    model->UpdateTabInSplit(model->GetTabAtIndex(replaced_index),
                            incoming_index, TabStripModel::SplitUpdateType::kSwap);
    split_tabs::SplitTabData *data = model->GetSplitData(split->id);
    const std::vector<tabs::TabInterface *> order =
        data ? data->ListTabs() : std::vector<tabs::TabInterface *>();
    content::WebContents *active_contents = model->GetActiveWebContents();
    if (order.size() != 2 || order[0]->GetContents() != panes[0].contents ||
        order[1]->GetContents() != panes[1].contents ||
        active_contents != panes[active_pane].contents ||
        model->GetIndexOfWebContents(replaced) == TabStripModel::kNoTab) {
      LOG(ERROR) << "tangent-diag: split replace-pane did not read back for "
                    "split "
                 << split->id.ToString();
      // Swap back when the model did take it; then the old pair natively.
      if (data && order.size() == 2 &&
          (order[0]->GetContents() == incoming ||
           order[1]->GetContents() == incoming)) {
        model->UpdateTabInSplit(
            order[0]->GetContents() == incoming ? order[0] : order[1],
            model->GetIndexOfWebContents(replaced),
            TabStripModel::SplitUpdateType::kSwap);
      }
      if (model->ContainsIndex(restore_active)) {
        model->ActivateTabAt(restore_active);
      }
      PresentationReplaceResult failed;
      failed.previous_restored = transplant->ReplaceAttachedSplit(
          {TransplantPane{split->first, browser},
           TransplantPane{split->second, browser}},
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
        browser && (pane == 0 || pane == 1)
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
        std::max(model->GetIndexOfWebContents(split->first),
                 model->GetIndexOfWebContents(split->second)) +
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
                               pane, opened_tab, /*replacement_active=*/false,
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
    if (!browser || !transplant ||
        (saved.active_pane != 0 && saved.active_pane != 1) ||
        std::ranges::contains(excluded_tabs, saved.panes[0].tab_id) ||
        std::ranges::contains(excluded_tabs, saved.panes[1].tab_id)) {
      return {};
    }
    TabStripModel *model = browser->tab_strip_model();
    std::array<content::WebContents *, 2> contents{
        ResolveTabInHost(browser, saved.panes[0].tab_id),
        ResolveTabInHost(browser, saved.panes[1].tab_id)};
    // A row live anywhere else in the profile (another space, the favorites
    // host) is never born twice: refused before anything opens.
    for (int i = 0; i < 2; ++i) {
      const GURL url(saved.panes[i].url);
      if (!contents[i] &&
          (!url.is_valid() ||
           TangentTabId::FindLive(
               profile_key.value(),
               base::Uuid::ParseLowercase(saved.panes[i].tab_id.value())))) {
        return {};
      }
    }
    const auto split_of =
        [&](content::WebContents *candidate)
        -> std::optional<split_tabs::SplitTabId> {
      const int index = candidate ? model->GetIndexOfWebContents(candidate)
                                  : TabStripModel::kNoTab;
      return index == TabStripModel::kNoTab ? std::nullopt
                                            : model->GetSplitForTab(index);
    };
    const std::optional<split_tabs::SplitTabId> split0 = split_of(contents[0]);
    const std::optional<split_tabs::SplitTabId> split1 = split_of(contents[1]);
    if (contents[0] && contents[1] && split0 && split0 == split1) {
      // Already formed (both rows loaded): show it, in its model order.
      return Replace(viewport_id, host, host, profile_key,
                     saved.panes[saved.active_pane].tab_id,
                     /*require_target=*/true, excluded_tabs);
    }
    // A row already in some other split would have to leave it; refused.
    if (split0 || split1 || std::exchange(fail_next_replace_for_testing_, false)) {
      return {};
    }
    if (contents[0] && contents[1] &&
        model->IsTabPinned(model->GetIndexOfWebContents(contents[0])) !=
            model->IsTabPinned(model->GetIndexOfWebContents(contents[1]))) {
      return {};
    }

    // Prepare: load the missing rows in the background, each placed so the
    // pair is adjacent in pane order and AddToNewSplit moves nothing.
    std::vector<TabId> opened;
    const auto unwind = [&](PresentationReplaceResult failed) {
      for (const TabId &tab : opened) {
        if (!CloseOpenedTab(browser, tab)) {
          LOG(ERROR) << "tangent-diag: saved-split could not close a row it "
                        "loaded";
          failed.previous_restored = false;
        }
      }
      return failed;
    };
    for (int i = 0; i < 2; ++i) {
      if (contents[i]) {
        continue;
      }
      content::WebContents *other = contents[1 - i];
      const int other_index =
          other ? model->GetIndexOfWebContents(other) : TabStripModel::kNoTab;
      const int index = other_index == TabStripModel::kNoTab
                            ? model->count()
                            : (i == 0 ? other_index : other_index + 1);
      contents[i] = MaterializeSavedRow(browser, saved.panes[i].tab_id,
                                        GURL(saved.panes[i].url), index);
      if (!contents[i]) {
        return unwind({});
      }
      opened.push_back(saved.panes[i].tab_id);
    }
    // Two live rows that sit apart: pane 1 moves next to pane 0 (and back on
    // failure).
    const int moved_from = model->GetIndexOfWebContents(contents[1]);
    bool moved = false;
    {
      const int first_index = model->GetIndexOfWebContents(contents[0]);
      if (moved_from != first_index + 1) {
        model->MoveWebContentsAt(
            moved_from, moved_from < first_index ? first_index : first_index + 1,
            /*select_after_move=*/false);
        moved = true;
      }
    }
    const int index0 = model->GetIndexOfWebContents(contents[0]);
    const int index1 = model->GetIndexOfWebContents(contents[1]);
    const auto put_back = [&]() {
      if (moved) {
        model->MoveWebContentsAt(model->GetIndexOfWebContents(contents[1]),
                                 moved_from, /*select_after_move=*/false);
      }
    };
    if (index1 != index0 + 1) {
      put_back();
      return unwind({});
    }
    // Native first: both panes attach in pane order and read back.
    const std::array<TransplantPane, 2> panes{
        TransplantPane{contents[0], browser},
        TransplantPane{contents[1], browser}};
    bool previous_restored = true;
    if (!transplant->ReplaceAttachedSplit(panes, saved.active_pane,
                                          saved.ratio, &previous_restored)) {
      put_back();
      PresentationReplaceResult failed;
      failed.previous_restored = previous_restored;
      return unwind(failed);
    }
    // The model commit: the active pane becomes the host's active tab, the
    // split forms with the saved shape, and the whole of it reads back.
    model->ActivateTabAt(saved.active_pane == 0 ? index0 : index1);
    const split_tabs::SplitTabId split_id = model->AddToNewSplit(
        {index0, index1},
        split_tabs::SplitTabVisualData(ModelLayout(saved.layout), saved.ratio),
        split_tabs::SplitTabCreatedSource::kTabContextMenu);
    split_tabs::SplitTabData *data = model->GetSplitData(split_id);
    const std::vector<tabs::TabInterface *> order =
        data ? data->ListTabs() : std::vector<tabs::TabInterface *>();
    if (order.size() != 2 || order[0]->GetContents() != contents[0] ||
        order[1]->GetContents() != contents[1] ||
        data->visual_data()->split_ratio() != saved.ratio ||
        data->visual_data()->split_layout() != ModelLayout(saved.layout)) {
      LOG(ERROR) << "tangent-diag: saved split did not read back as formed";
      if (data) {
        model->RemoveSplit(split_id);
      }
      put_back();
      PresentationReplaceResult failed;
      failed.previous_restored = false;
      return unwind(failed);
    }
    PresentationReplaceResult result;
    result.success = true;
    result.formed_split = true;
    result.opened_tabs = opened;
    result.displayed_split = DisplayedSplit{
        TabId(split_id.ToString()),
        {DisplayedTab{saved.panes[0].tab_id, /*is_favorite=*/false},
         DisplayedTab{saved.panes[1].tab_id, /*is_favorite=*/false}},
        saved.active_pane};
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
    TangentBrowserView *view = ResolveViewportView(viewport_id.value());
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    if (transplant && transplant->transplanted_contents()) {
      TangentContentEngine::FocusPresentedSurface(
          transplant->transplanted_contents());
    }
  }

private:
  bool fail_next_replace_for_testing_ = false;
  bool fail_next_detach_for_testing_ = false;
};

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

struct PeekPromotionEndpoints {
  raw_ptr<Browser> source;
  raw_ptr<Browser> destination;
  raw_ptr<Profile> profile;
  raw_ptr<content::WebContents> contents;
};

std::optional<PeekPromotionEndpoints>
ResolvePeekPromotionEndpoints(const workspace::PeekPromotionRequest &request,
                              const workspace::PeekRecord &record) {
  const workspace::PeekTarget target = request.target.resource_target();
  if (target != record.target() ||
      request.target.profile_key != record.anchor.profile_key) {
    return std::nullopt;
  }
  Browser *source =
      TangentPresenterManager::GetInstance()->ResolvePeekHost(record.peek_host_incarnation);
  Browser *destination =
      TangentPresenterManager::GetInstance()->ResolveHostBrowser(
          request.destination_host);
  Profile *profile = LoadedProfileForKey(request.target.profile_key.value());
  content::WebContents *contents = ResolveTabInHost(source, target.peek_tab_id);
  const InternalBrowserInfo *source_info =
      source ? GetInternalBrowserInfo(source->GetSessionID().id()) : nullptr;
  const InternalBrowserInfo *destination_info =
      destination ? GetInternalBrowserInfo(destination->GetSessionID().id())
                  : nullptr;
  if (!profile || !source || !destination || source == destination ||
      source->GetProfile() != profile || destination->GetProfile() != profile ||
      !source_info || source_info->role != InternalBrowserRole::kPeek ||
      !destination_info ||
      destination_info->role != InternalBrowserRole::kSpace || !contents ||
      source->tab_strip_model()->count() != 1 ||
      source->tab_strip_model()->GetIndexOfWebContents(contents) != 0 ||
      ResolveTabInHost(destination, target.peek_tab_id)) {
    return std::nullopt;
  }
  return PeekPromotionEndpoints{source, destination, profile, contents};
}

bool IsUniqueProvisionalPeekIdentity(
    const workspace::PeekPromotionRequest &request,
    const workspace::PeekTarget &target,
    const PeekPromotionEndpoints &endpoints, TangentWorkspaceService *service) {
  size_t live_matches = 1;
  for (const auto &[space_id, host] : service->LiveSpaceHosts()) {
    if (host != endpoints.destination &&
        host->GetProfile() == endpoints.profile &&
        ResolveTabInHost(host, target.peek_tab_id)) {
      ++live_matches;
    }
  }
  Browser *favorites =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          endpoints.profile);
  if (ResolveTabInHost(favorites, target.peek_tab_id)) {
    ++live_matches;
  }
  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(endpoints.profile);
  if (!bridge || !bridge->ready()) {
    return false;
  }
  size_t durable_matches = 0;
  for (const workspace::SpaceRecord &space :
       service->state().Snapshot().spaces) {
    const base::Uuid space_id = base::Uuid::ParseLowercase(space.id.value());
    if (!space_id.is_valid() ||
        space.profile_key != request.target.profile_key) {
      continue;
    }
    for (const TangentSavedTabBridge::Row &row :
         bridge->RowsForSpace(space_id)) {
      durable_matches +=
          row.tab_id.AsLowercaseString() == target.peek_tab_id.value();
    }
  }
  for (const TangentSavedTabBridge::Row &row : bridge->FavoriteRows()) {
    durable_matches +=
        row.tab_id.AsLowercaseString() == target.peek_tab_id.value();
  }
  return live_matches == 1 && durable_matches == 0;
}

std::vector<workspace::PeekPlacementEffect>
PromotionParkEffects(TangentWorkspaceService *service,
                     const workspace::ViewportId &source_viewport_id) {
  std::vector<workspace::PeekPlacementEffect> effects;
  for (const workspace::PeekRecord &peek : service->state().Snapshot().peeks) {
    if (peek.phase != workspace::PeekPhase::kLive) {
      continue;
    }
    const std::optional<workspace::PeekPlacement> placement =
        service->state().PlacementForPeek(peek.anchor);
    if (!placement || placement->viewport_id != source_viewport_id) {
      continue;
    }
    effects.push_back(workspace::PeekPlacementEffect{
        peek.target(),
        placement, std::nullopt});
  }
  return effects;
}

// Physical Peek adapter. Logical existence and placement remain exclusively
// in WorkspaceState; every operation below resolves the complete immutable
// target supplied by the coordinator.
class ProductionPeekBackend : public workspace::PeekBackend {
public:
  ProductionPeekBackend() = default;
  ~ProductionPeekBackend() override = default;

  bool ValidateAnchor(const workspace::PeekOpenIntent &intent) override {
    Profile *profile = LoadedProfileForKey(intent.profile_key.value());
    TangentSavedTabBridge *bridge =
        profile ? TangentSavedTabBridge::GetForProfile(profile) : nullptr;
    const base::Uuid saved_id =
        base::Uuid::ParseLowercase(intent.anchor_saved_id.value());
    const base::Uuid anchor_id =
        base::Uuid::ParseLowercase(intent.anchor_tab_id.value());
    if (!profile || !bridge || !bridge->ready() || !saved_id.is_valid() ||
        !anchor_id.is_valid()) {
      return false;
    }
    size_t exact_rows = 0;
    for (const TangentSavedTabBridge::Row &row : bridge->FavoriteRows()) {
      exact_rows += row.saved_id == saved_id && row.tab_id == anchor_id;
    }
    Browser *favorites =
        TangentWorkspaceService::GetInstance()->FavoritesHostBrowser(
            intent.source_viewport_id.value());
    content::WebContents *anchor =
        ResolveTabInHost(favorites, intent.anchor_tab_id);
    const workspace::PeekPlacement expected{intent.source_viewport_id};
    const std::optional<workspace::PeekPlacement> placement =
        TangentWorkspaceService::GetInstance()->state().PlacementForPeek(
            workspace::ProfileScopedAnchor{intent.profile_key,
                                           intent.anchor_tab_id});
    return exact_rows == 1 && anchor && placement == expected &&
           anchor->GetLastCommittedURL() ==
               intent.trigger.source_last_committed_url;
  }

  std::optional<workspace::PeekCreationReceipt>
  Create(const workspace::PeekOpenIntent &intent,
         uint64_t generation) override {
    Profile *profile = LoadedProfileForKey(intent.profile_key.value());
    const workspace::ProfileScopedAnchor anchor{intent.profile_key,
                                                intent.anchor_tab_id};
    const base::TimeTicks create_started = base::TimeTicks::Now();
    std::optional<TangentPresenterManager::RegisteredPeekHost> created =
        TangentPresenterManager::GetInstance()->CreatePeekBrowser(profile, anchor,
                                                    generation);
    if (!created) {
      return std::nullopt;
    }
    VLOG(1) << "tangent-diag: peek host ready in "
            << (base::TimeTicks::Now() - create_started).InMillisecondsF()
            << "ms (generation " << generation << ")";
    // The registry built the complete host; the backend only verifies the tab resolves.
    const base::Uuid peek_uuid = created->peek_tab_id;
    content::WebContents *inserted = TangentTabId::FindInModel(
        created->browser->tab_strip_model(), peek_uuid);
    if (!inserted || created->browser->tab_strip_model()->count() != 1) {
      TangentPresenterManager::GetInstance()->RetirePeekHost(created->handle);
      return std::nullopt;
    }
    SetPeekGrowthOrigin(inserted, intent.origin_in_screen);
    SetPeekAutoDiscardable(inserted, false);
    workspace::PeekCreationReceipt receipt{
        anchor, generation, intent.anchor_saved_id,
        workspace::TabId(peek_uuid.AsLowercaseString()), created->handle};
    observers_.emplace(created->handle, std::make_unique<ContentsObserver>(
                                            inserted, receipt.target()));
    return receipt;
  }

  bool BeginNavigation(const workspace::PeekCreationReceipt &receipt,
                       const GURL &destination) override {
    Browser *host = TangentPresenterManager::GetInstance()->ResolvePeekHost(receipt.host);
    content::WebContents *contents =
        ResolveTabInHost(host, receipt.peek_tab_id);
    if (!contents || !destination.is_valid()) {
      return false;
    }
    content::NavigationController::LoadURLParams params(destination);
    params.transition_type = ui::PAGE_TRANSITION_LINK;
    const base::TimeTicks load_started = base::TimeTicks::Now();
    contents->GetController().LoadURLWithParams(params);
    const base::TimeTicks loaded = base::TimeTicks::Now();
    // Early visibility: a HIDDEN contents
    // loads in a background-priority renderer that submits no frames, which
    // made every first paint start cold at attach. Visible-but-unattached is
    // legal during Opening;
    // PlaceExact re-hides on a Parked completion.
    contents->UpdateWebContentsVisibility(content::Visibility::VISIBLE);
    VLOG(1) << "tangent-diag: peek navigation began: LoadURL "
            << (loaded - load_started).InMillisecondsF() << "ms, visible "
            << (base::TimeTicks::Now() - loaded).InMillisecondsF() << "ms";
    return true;
  }

  bool ValidateOpening(const workspace::PeekRecord &record) override {
    Profile *profile = LoadedProfileForKey(record.anchor.profile_key.value());
    TangentSavedTabBridge *bridge =
        profile ? TangentSavedTabBridge::GetForProfile(profile) : nullptr;
    Browser *host =
        TangentPresenterManager::GetInstance()->ResolvePeekHost(record.peek_host_incarnation);
    const InternalBrowserInfo *role =
        host ? GetInternalBrowserInfo(host->GetSessionID().id()) : nullptr;
    const base::Uuid anchor_id =
        base::Uuid::ParseLowercase(record.anchor.anchor_tab_id.value());
    const base::Uuid saved_id =
        base::Uuid::ParseLowercase(record.anchor_saved_id.value());
    if (!profile || !bridge || !bridge->ready() || !host || !role ||
        role->role != InternalBrowserRole::kPeek ||
        role->peek_anchor_tab_id != record.anchor.anchor_tab_id.value() ||
        role->peek_generation != record.generation || !anchor_id.is_valid() ||
        !saved_id.is_valid() || host->GetProfile() != profile ||
        host->tab_strip_model()->count() != 1 ||
        !ResolveTabInHost(host, record.peek_tab_id)) {
      return false;
    }
    size_t exact_rows = 0;
    for (const TangentSavedTabBridge::Row &row : bridge->FavoriteRows()) {
      exact_rows += row.saved_id == saved_id && row.tab_id == anchor_id;
    }
    return exact_rows == 1;
  }

  bool Navigate(const workspace::PeekNavigationRequest &request) override {
    const workspace::PeekTarget target = request.target.resource_target();
    Browser *peek_host = nullptr;
    size_t host_matches = 0;
    for (const auto &entry :
         TangentPresenterManager::GetInstance()->PeekHostBindings()) {
      if (entry.anchor.profile_key == target.profile_key &&
          entry.anchor.anchor_tab_id == target.anchor_tab_id &&
          entry.generation == target.generation) {
        peek_host = entry.browser;
        ++host_matches;
      }
    }
    content::WebContents *peek_contents =
        host_matches == 1 ? ResolveTabInHost(peek_host, target.peek_tab_id)
                          : nullptr;
    Profile *profile = LoadedProfileForKey(target.profile_key.value());
    if (!peek_contents || !profile || peek_host->GetProfile() != profile ||
        peek_host->tab_strip_model()->count() != 1 ||
        !request.destination.is_valid()) {
      return false;
    }
    if (!request.route_to_committed_space) {
      content::NavigationController::LoadURLParams params(request.destination);
      params.transition_type = ui::PAGE_TRANSITION_LINK;
      peek_contents->GetController().LoadURLWithParams(params);
      return true;
    }
    if (!request.destination_host ||
        request.destination_space_id.value().empty()) {
      return false;
    }
    Browser *destination =
        TangentPresenterManager::GetInstance()->ResolveHostBrowser(
            *request.destination_host);
    const InternalBrowserInfo *role =
        destination ? GetInternalBrowserInfo(destination->GetSessionID().id())
                    : nullptr;
    if (!destination || destination->GetProfile() != profile || !role ||
        role->role != InternalBrowserRole::kSpace ||
        role->space_id != request.destination_space_id.value()) {
      return false;
    }
    return OpenTabInSpaceHost(*request.destination_host,
                              request.target.profile_key, request.destination,
                              request.foreground);
  }

  bool OpenTabInSpaceHost(const workspace::HostHandle &host_handle,
                          const workspace::ProfileKey &profile_key,
                          const GURL &destination, bool foreground) override {
    Profile *profile = LoadedProfileForKey(profile_key.value());
    Browser *destination_browser =
        TangentPresenterManager::GetInstance()->ResolveHostBrowser(host_handle);
    const InternalBrowserInfo *role =
        destination_browser
            ? GetInternalBrowserInfo(destination_browser->GetSessionID().id())
            : nullptr;
    if (!profile || !destination_browser ||
        destination_browser->GetProfile() != profile || !role ||
        role->role != InternalBrowserRole::kSpace || !destination.is_valid()) {
      return false;
    }
    std::unique_ptr<content::WebContents> contents =
        content::WebContents::Create(
            content::WebContents::CreateParams(profile));
    content::WebContents *inserted = contents.get();
    const base::Uuid tab_id = TangentTabId::GetOrCreate(inserted);
    content::NavigationController::LoadURLParams params(destination);
    params.transition_type = ui::PAGE_TRANSITION_LINK;
    inserted->GetController().LoadURLWithParams(params);
    TabStripModel *model = destination_browser->tab_strip_model();
    const int old_count = model->count();
    model->AppendWebContents(std::move(contents), foreground);
    return model->count() == old_count + 1 &&
           TangentTabId::FindInModel(model, tab_id) == inserted;
  }

  GURL PeekRecoveryURL(const workspace::PeekRecord &record) override {
    Browser *host = TangentPresenterManager::GetInstance()->ResolvePeekHost(
        record.peek_host_incarnation);
    content::WebContents *contents =
        host ? ResolveTabInHost(host, record.peek_tab_id) : nullptr;
    return contents ? contents->GetVisibleURL() : GURL();
  }

  void Retire(const workspace::PeekCreationReceipt &receipt) override {
    RetireExact(receipt.host, receipt.peek_tab_id);
  }

  bool Retire(const workspace::PeekRecord &record) override {
    return RetireExact(record.peek_host_incarnation, record.peek_tab_id);
  }

  std::optional<std::vector<workspace::PeekPlacementEffectReceipt>>
  ApplyPlacements(
      const std::vector<workspace::PeekPlacementEffect> &effects) override {
    std::vector<workspace::PeekPlacementEffectReceipt> receipts;
    receipts.reserve(effects.size());
    for (const auto &effect : effects) {
      if (!ValidateOldPlacement(effect.target, effect.old_placement)) {
        LOG(ERROR) << "tangent: peek placement effect refused -- old "
                      "placement unverified for generation "
                   << effect.target.generation;
        return std::nullopt;
      }
      workspace::PeekPlacementEffectReceipt receipt;
      receipt.effect = effect;
      receipt.old_verified = true;
      if (effect.old_placement) {
        PeekOverlayPresenter *presenter = PresenterFor(*effect.old_placement);
        if (!presenter || !presenter->is_attached()) {
          return std::nullopt;
        }
        receipt.old_bounds = presenter->bounds();
        receipt.old_corner_radius = presenter->corner_radius();
      }
      receipts.push_back(std::move(receipt));
    }
    for (const auto &effect : effects) {
      if (!PlaceExact(effect.target, std::nullopt)) {
        RestorePlacements(receipts);
        return std::nullopt;
      }
    }
    for (const auto &effect : effects) {
      if (!PlaceExact(effect.target, effect.new_placement)) {
        RestorePlacements(receipts);
        return std::nullopt;
      }
    }
    for (auto &receipt : receipts) {
      receipt.new_verified = true;
      if (receipt.effect.new_placement) {
        PeekOverlayPresenter *presenter =
            PresenterFor(*receipt.effect.new_placement);
        if (!presenter || !presenter->is_attached()) {
          RestorePlacements(receipts);
          return std::nullopt;
        }
      }
    }
    return receipts;
  }

  bool RestorePlacements(
      const std::vector<workspace::PeekPlacementEffectReceipt> &receipts)
      override {
    bool restored = true;
    for (const auto &receipt : receipts) {
      restored = PlaceExact(receipt.effect.target, std::nullopt) && restored;
    }
    for (const auto &receipt : receipts) {
      restored = PlaceExact(receipt.effect.target, receipt.effect.old_placement,
                            receipt.old_bounds, receipt.old_corner_radius) &&
                 restored;
    }
    return restored;
  }

  std::optional<workspace::PeekPromotionReceipt>
  Promote(const workspace::PeekPromotionRequest &request,
          const workspace::PeekRecord &record) override {
    const workspace::PeekTarget target = request.target.resource_target();
    const std::optional<PeekPromotionEndpoints> endpoints =
        ResolvePeekPromotionEndpoints(request, record);
    if (!endpoints) {
      return std::nullopt;
    }
    Browser *source = endpoints->source;
    Browser *destination = endpoints->destination;
    content::WebContents *contents = endpoints->contents;
    TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();

    // A provisional Peek id must be unique across every live host class and
    // must have no durable row before it can cross into the ordinary model.
    if (!IsUniqueProvisionalPeekIdentity(request, target, *endpoints,
                                         service)) {
      return std::nullopt;
    }

    workspace::PeekPromotionReceipt receipt;
    receipt.target = target;
    receipt.source_viewport_id = request.target.source_viewport_id;
    receipt.destination_space_id = request.destination_space_id;
    receipt.profile_key = request.target.profile_key;
    receipt.source_host = record.peek_host_incarnation;
    receipt.destination_host = request.destination_host;
    receipt.destination_host_was_prepared =
        request.destination_host_was_prepared;
    receipt.prior_presentation = request.prior_presentation;

    std::vector<workspace::PeekPlacementEffect> park_effects =
        PromotionParkEffects(service, request.target.source_viewport_id);
    std::optional<std::vector<workspace::PeekPlacementEffectReceipt>> parked =
        ApplyPlacements(park_effects);
    if (!parked || parked->size() != park_effects.size() ||
        std::ranges::any_of(*parked, [](const auto &item) {
          return !item.old_verified || !item.new_verified;
        })) {
      return std::nullopt;
    }
    receipt.parked_overlays = std::move(*parked);
    receipt.overlays_parked_verified = true;

    std::optional<HostTabMoveAttempt> movement = MoveTabModelBetweenHosts(
        source, destination, request.target.profile_key, target.peek_tab_id,
        static_cast<size_t>(destination->tab_strip_model()->count()),
        /*activate_target=*/false,
        /*require_target_selection_unchanged=*/true);
    if (!movement) {
      RestorePromotionOverlays(receipt);
      return std::nullopt;
    }
    receipt.host_move = movement->receipt;
    receipt.movement_verified = movement->movement_verified;
    if (receipt.movement_verified) {
      // An ordinary tab again: Memory Saver may reclaim it. Undo re-arms this
      // in RestorePromotionMovement.
      SetPeekAutoDiscardable(contents, true);
    }
    if (!receipt.movement_verified) {
      const bool movement_restored =
          UndoTabModelBetweenHosts(source, destination, movement->receipt);
      const bool overlays_restored = RestorePromotionOverlays(receipt);
      if (movement_restored && overlays_restored) {
        return std::nullopt;
      }
      return receipt;
    }

    TangentBrowserView *view =
        ResolveViewportView(request.target.source_viewport_id.value());
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    bool previous_restored = true;
    receipt.native_verified = transplant &&
                              transplant->ReplaceAttached(contents, destination,
                                                          &previous_restored) &&
                              !transplant->peek_presenter()->is_attached();
    return receipt;
  }

  bool UndoPromotion(const workspace::PeekPromotionReceipt &receipt) override {
    Browser *source =
        TangentPresenterManager::GetInstance()->ResolvePeekHost(receipt.source_host);
    Browser *destination =
        TangentPresenterManager::GetInstance()->ResolveHostBrowser(
            receipt.destination_host);
    TangentBrowserView *view =
        ResolveViewportView(receipt.source_viewport_id.value());
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    if (!source || !destination || !transplant) {
      return false;
    }
    return workspace::RunPeekPromotionRollbackStages(
        base::BindOnce(&ProductionPeekBackend::RestoreOrdinaryPresentation,
                       std::cref(receipt), destination, transplant),
        base::BindOnce(&ProductionPeekBackend::RestorePromotionMovement,
                       std::cref(receipt), source, destination),
        base::BindOnce(&ProductionPeekBackend::RestorePromotionOverlays,
                       base::Unretained(this), std::cref(receipt)));
  }

  workspace::PeekPromotionRecovery
  RecoverPromotion(const workspace::PeekPromotionReceipt &receipt) override {
    Browser *source =
        TangentPresenterManager::GetInstance()->ResolvePeekHost(receipt.source_host);
    Browser *destination =
        TangentPresenterManager::GetInstance()->ResolveHostBrowser(
            receipt.destination_host);
    content::WebContents *in_source =
        ResolveTabInHost(source, receipt.target.peek_tab_id);
    content::WebContents *in_destination =
        ResolveTabInHost(destination, receipt.target.peek_tab_id);
    if (in_source && in_destination) {
      return workspace::PeekPromotionRecovery::kFailed;
    }
    if (in_source) {
      SetPeekAutoDiscardable(in_source, false);
      return PlaceExact(receipt.target, std::nullopt)
                 ? workspace::PeekPromotionRecovery::kPeekParked
                 : workspace::PeekPromotionRecovery::kFailed;
    }
    if (in_destination) {
      TangentBrowserView *view =
          ResolveViewportView(receipt.source_viewport_id.value());
      TransplantController *transplant =
          view ? view->transplant_controller() : nullptr;
      bool previous_restored = true;
      if (transplant &&
          transplant->ReplaceAttached(in_destination, destination,
                                      &previous_restored) &&
          !transplant->peek_presenter()->is_attached()) {
        return workspace::PeekPromotionRecovery::kPromoted;
      }
      return workspace::PeekPromotionRecovery::kFailed;
    }
    return workspace::PeekPromotionRecovery::kCleared;
  }

  void
  RetirePromotedHost(const workspace::PeekPromotionReceipt &receipt) override {
    auto observer = observers_.find(receipt.source_host);
    if (observer != observers_.end()) {
      observer->second->Stop();
      observers_.erase(observer);
    }
    Browser *source =
        TangentPresenterManager::GetInstance()->ResolvePeekHost(receipt.source_host);
    CHECK(source);
    CHECK_EQ(source->tab_strip_model()->count(), 0);
    TangentPresenterManager::GetInstance()->RetirePeekHost(receipt.source_host);
  }

private:
  bool
  RestorePromotionOverlays(const workspace::PeekPromotionReceipt &receipt) {
    return RestorePlacements(receipt.parked_overlays);
  }

  static bool
  RestorePromotionMovement(const workspace::PeekPromotionReceipt &receipt,
                           Browser *source, Browser *destination) {
    if (!receipt.host_move ||
        !UndoTabModelBetweenHosts(source, destination, *receipt.host_move)) {
      return false;
    }
    SetPeekAutoDiscardable(ResolveTabInHost(source, receipt.target.peek_tab_id),
                           false);
    return true;
  }

  static bool
  RestoreOrdinaryPresentation(const workspace::PeekPromotionReceipt &receipt,
                              Browser *destination,
                              TransplantController *transplant) {
    if (!destination || !transplant ||
        transplant->peek_presenter()->is_attached()) {
      return false;
    }
    if (!receipt.prior_presentation) {
      return transplant->Detach();
    }
    if (const auto *single = std::get_if<workspace::DisplayedTab>(
            &*receipt.prior_presentation)) {
      if (!single->is_favorite) {
        return false;
      }
      Browser *home =
          TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
              destination->GetProfile());
      content::WebContents *contents = ResolveTabInHost(home, single->tab_id);
      bool previous_restored = true;
      return contents &&
             transplant->ReplaceAttached(contents, home, &previous_restored);
    }
    return false;
  }

  class ContentsObserver : public content::WebContentsObserver {
  public:
    ContentsObserver(content::WebContents *contents,
                     workspace::PeekTarget target)
        : content::WebContentsObserver(contents), target_(std::move(target)) {
      // An Opening whose navigation is cancelled before commit never posts a
      // completion; without a deadline it leaked a hidden kPeek Browser and a
      // permanent loading badge. The reducer's kOpening phase
      // guard makes a late deadline a no-op for a Peek that went Live.
      base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
          FROM_HERE,
          base::BindOnce(
              [](workspace::PeekTarget target) {
                TangentWorkspaceService::GetInstance()->CompletePeekOpening(
                    std::move(target),
                    PeekResponseDecision::kRetireOpeningForNoContent);
              },
              target_),
          base::Seconds(30));
    }

    void Stop() { Observe(nullptr); }

    void DidFinishNavigation(content::NavigationHandle *handle) override {
      if (!handle || !handle->IsInPrimaryMainFrame()) {
        return;
      }
      std::optional<int> response_code;
      if (handle->GetResponseHeaders()) {
        response_code = handle->GetResponseHeaders()->response_code();
      }
      const PeekResponseDecision decision =
          ClassifyPeekResponse(handle->IsDownload(), response_code);
      if (decision == PeekResponseDecision::kCommitLive &&
          !handle->HasCommitted()) {
        return;
      }
      PostCompletion(decision);
    }

    void DidStartLoading() override { ScheduleProjection(); }
    void DidStopLoading() override { ScheduleProjection(); }
    void TitleWasSet(content::NavigationEntry *) override {
      ScheduleProjection();
    }
    void DidUpdateFaviconURL(
        content::RenderFrameHost *,
        const std::vector<blink::mojom::FaviconURLPtr> &,
        blink::mojom::FaviconUpdateReason) override {
      ScheduleProjection();
    }
    void OnAudioStateChanged(bool) override { ScheduleProjection(); }
    void DidUpdateAudioMutingState(bool) override { ScheduleProjection(); }

    // A discard replaces the page under a Peek that stays logically alive, so
    // follow the replacement: only a real destruction loses the resource. An
    // in-place discard names this same contents.
    void AboutToBeDiscarded(content::WebContents *new_contents) override {
      if (new_contents && new_contents != web_contents()) {
        Observe(new_contents);
      }
    }

    void WebContentsDestroyed() override {
      Observe(nullptr);
      workspace::PeekTarget target = target_;
      base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE,
          base::BindOnce(
              [](workspace::PeekTarget target) {
                TangentWorkspaceService::GetInstance()->OnPeekResourceLost(
                    std::move(target));
              },
              std::move(target)));
    }

  private:
    void ScheduleProjection() {
      // The callback carries no projection state. The deferred fan-out
      // re-resolves this observer's immutable generation through
      // WorkspaceState and ignores it after dismissal/promotion.
      TangentBrowserView::SyncPeekProjectionsToAllWindows();
    }

    void PostCompletion(PeekResponseDecision decision) {
      workspace::PeekTarget target = target_;
      base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE,
          base::BindOnce(
              [](workspace::PeekTarget target, PeekResponseDecision decision) {
                TangentWorkspaceService::GetInstance()->CompletePeekOpening(
                    std::move(target), decision);
              },
              std::move(target), decision));
    }

    workspace::PeekTarget target_;
  };

  // A Peek is a transient preview the user is looking at or just parked;
  // Memory Saver must not reclaim it. Null-safe: a tab can lack a lifecycle
  // unit in a test without the full tab helpers.
  static void SetPeekAutoDiscardable(content::WebContents *contents,
                                     bool auto_discardable) {
    if (auto *unit =
            contents ? resource_coordinator::TabLifecycleUnitExternal::
                           FromWebContents(contents)
                     : nullptr) {
      unit->SetAutoDiscardable(auto_discardable);
    }
  }

  static PeekOverlayPresenter *
  PresenterFor(const workspace::PeekPlacement &placement) {
    TangentBrowserView *view =
        ResolveViewportView(placement.viewport_id.value());
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    return transplant ? transplant->peek_presenter() : nullptr;
  }

  static PeekAttachmentTarget
  AttachmentTarget(const workspace::PeekTarget &target, Browser *home,
                   content::WebContents *contents) {
    PeekAttachmentTarget attachment;
    attachment.generation = target.generation;
    attachment.anchor_tab_id = TangentTabId::ToBytes(
        base::Uuid::ParseLowercase(target.anchor_tab_id.value()));
    attachment.peek_tab_id = TangentTabId::ToBytes(
        base::Uuid::ParseLowercase(target.peek_tab_id.value()));
    attachment.home = home;
    attachment.contents = contents;
    return attachment;
  }

  static bool SameTarget(const PeekAttachmentTarget &left,
                         const PeekAttachmentTarget &right) {
    return left.generation == right.generation &&
           left.anchor_tab_id == right.anchor_tab_id &&
           left.peek_tab_id == right.peek_tab_id &&
           left.contents == right.contents && left.home == right.home;
  }

  bool ResolveResource(const workspace::PeekTarget &target, Browser **host,
                       content::WebContents **contents) const {
    const workspace::PeekRecord *record =
        TangentWorkspaceService::GetInstance()->state().FindPeek(target);
    *host = record ? TangentPresenterManager::GetInstance()->ResolvePeekHost(
                         record->peek_host_incarnation)
                   : nullptr;
    *contents = *host ? ResolveTabInHost(*host, target.peek_tab_id) : nullptr;
    return record && *host && *contents;
  }

  static bool PresenterHoldsTargetSomewhere(
      const workspace::PeekTarget &target) {
    const std::array<uint8_t, 16> anchor_bytes = TangentTabId::ToBytes(
        base::Uuid::ParseLowercase(target.anchor_tab_id.value()));
    const std::array<uint8_t, 16> peek_bytes = TangentTabId::ToBytes(
        base::Uuid::ParseLowercase(target.peek_tab_id.value()));
    for (BrowserWindowInterface *window : GetAllBrowserWindowInterfaces()) {
      Browser *browser =
          window ? tangent::BrowserForInterface(window) : nullptr;
      BrowserView *browser_view =
          browser ? BrowserView::GetBrowserViewForBrowser(browser) : nullptr;
      TangentBrowserView *view =
          browser_view ? views::AsViewClass<TangentBrowserView>(browser_view)
                       : nullptr;
      TransplantController *transplant =
          view ? view->transplant_controller() : nullptr;
      PeekOverlayPresenter *presenter =
          transplant ? transplant->peek_presenter() : nullptr;
      if (!presenter || !presenter->is_attached()) {
        continue;
      }
      const PeekAttachmentTarget &attached = presenter->target();
      if (attached.generation == target.generation &&
          attached.anchor_tab_id == anchor_bytes &&
          attached.peek_tab_id == peek_bytes) {
        return true;
      }
    }
    return false;
  }

  bool ValidateOldPlacement(
      const workspace::PeekTarget &target,
      const std::optional<workspace::PeekPlacement> &placement) const {
    Browser *host = nullptr;
    content::WebContents *contents = nullptr;
    if (!ResolveResource(target, &host, &contents)) {
      return false;
    }
    if (!placement) {
      // The fact being validated is attachment absence, and its authority is
      // the presenters, not visibility: an Opening contents runs VISIBLE for
      // renderer priority, and even a hidden one always has a
      // top-level window (the kPeek host's own), so neither visibility nor
      // window-parentage can prove the negative.
      return !PresenterHoldsTargetSomewhere(target);
    }
    TangentBrowserView *view =
        ResolveViewportView(placement->viewport_id.value());
    PeekOverlayPresenter *presenter =
        view && view->transplant_controller()
            ? view->transplant_controller()->peek_presenter()
            : nullptr;
    const PeekAttachmentTarget expected =
        AttachmentTarget(target, host, contents);
    return presenter && presenter->is_attached() &&
           SameTarget(presenter->target(), expected) &&
           presenter
               ->SetBounds(expected, presenter->bounds(),
                           presenter->corner_radius())
               .verified();
  }

  bool PlaceExact(const workspace::PeekTarget &target,
                  const std::optional<workspace::PeekPlacement> &placement,
                  std::optional<gfx::Rect> forced_bounds = std::nullopt,
                  int forced_corner_radius = 0) {
    Browser *host = nullptr;
    content::WebContents *contents = nullptr;
    if (!ResolveResource(target, &host, &contents)) {
      return false;
    }
    // First remove this exact target from any former viewport. The immutable
    // target comparison prevents touching a replacement generation.
    for (BrowserWindowInterface *window : GetAllBrowserWindowInterfaces()) {
      Browser *browser =
          window ? tangent::BrowserForInterface(window) : nullptr;
      BrowserView *browser_view =
          browser ? BrowserView::GetBrowserViewForBrowser(browser) : nullptr;
      TangentBrowserView *view =
          browser_view ? views::AsViewClass<TangentBrowserView>(browser_view)
                       : nullptr;
      TransplantController *transplant =
          view ? view->transplant_controller() : nullptr;
      if (transplant) {
        PeekOverlayPresenter *presenter = transplant->peek_presenter();
        if (!presenter || !presenter->is_attached()) {
          continue;
        }
        const PeekAttachmentTarget &attached = presenter->target();
        if (attached.generation == target.generation &&
            attached.anchor_tab_id ==
                TangentTabId::ToBytes(
                    base::Uuid::ParseLowercase(target.anchor_tab_id.value())) &&
            attached.peek_tab_id ==
                TangentTabId::ToBytes(
                    base::Uuid::ParseLowercase(target.peek_tab_id.value()))) {
          const PeekAttachmentReceipt parked = presenter->Park(attached);
          if (!parked.verified()) {
            LOG(ERROR) << "tangent: peek park unverified for generation "
                       << attached.generation
                       << " parent_verified=" << parked.parent_verified
                       << " visibility_verified="
                       << parked.visibility_verified;
            return false;
          }
        }
      }
    }
    if (!placement) {
      // Parked is HIDDEN by invariant. Opening ran the contents
      // visible for renderer priority (early visibility), so a Parked
      // completion APPLIES the hidden state rather than merely verifying it.
      contents->UpdateWebContentsVisibility(content::Visibility::HIDDEN);
      return contents->GetVisibility() == content::Visibility::HIDDEN;
    }
    TangentBrowserView *view =
        ResolveViewportView(placement->viewport_id.value());
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    if (!view || !transplant || !view->GetWidget()) {
      return false;
    }
    view->GetWidget()->LayoutRootViewIfNecessary();
    const std::optional<TangentPeekPresentation::GeometryReceipt> geometry =
        forced_bounds ? std::nullopt : view->peek_presentation().bounds();
    PeekOverlayPresenter *presenter = transplant->peek_presenter();
    if ((!forced_bounds && !geometry) || !presenter) {
      return false;
    }
    const gfx::Rect bounds = forced_bounds ? *forced_bounds : geometry->bounds;
    const int corner_radius =
        forced_bounds ? forced_corner_radius : geometry->corner_radius;
    PeekAttachmentReceipt receipt = presenter->Attach(
        AttachmentTarget(target, host, contents), bounds, corner_radius);
    if (!receipt.attached) {
      return false;
    }
    // NativeViewHost positions the NSView during layout, which Attach only
    // schedules; force it and re-take the receipt so frame verification
    // reads the settled frame (the old check compared the presenter's claim
    // to itself and could not fail).
    view->GetWidget()->LayoutRootViewIfNecessary();
    receipt = presenter->VerifyAttached();
    return receipt.attached && receipt.verified() && receipt.bounds == bounds;
  }

  bool RetireExact(workspace::PeekHostHandle handle,
                   const workspace::TabId &tab_id) {
    auto observer = observers_.find(handle);
    if (observer != observers_.end()) {
      observer->second->Stop();
      observers_.erase(observer);
    }
    Browser *host = TangentPresenterManager::GetInstance()->ResolvePeekHost(handle);
    bool retired = true;
    if (host) {
      retired = DiscardTabFromHost(host, tab_id) &&
                host->tab_strip_model()->count() == 0;
    }
    TangentPresenterManager::GetInstance()->RetirePeekHost(handle);
    return retired && !TangentPresenterManager::GetInstance()->ResolvePeekHost(handle);
  }

  std::map<workspace::PeekHostHandle, std::unique_ptr<ContentsObserver>>
      observers_;
};

// WorkspaceProjectionSink: diffs committed presentation per viewport and runs
// the ordered projection fan-out (R4): Present (derived extension diff) ->
// UpdateSpaceEmptyState -> SyncSpaces -> SyncTabs -> SyncSaved ->
// RebindExtensionActionsToDisplayedProfile.
class ProductionProjectionSink : public workspace::WorkspaceProjectionSink {
public:
  ProductionProjectionSink() = default;

  // The one startup-space fact: the space a new window opens on, and
  // the space persisted for the next launch. The focused durable viewport's
  // space; with none focused (every window closed, or only an Incognito
  // window), the last such space. Sealed viewports and ephemeral spaces never
  // reach it.
  std::optional<SpaceId>
  StartupSpaceId(const WorkspaceSnapshot &snapshot) const {
    return workspace::ProjectDurableCatalogSnapshot(
               snapshot,
               last_durable_snapshot_.contents.startup_active_space_id)
        .contents.startup_active_space_id;
  }

  // A profile's last-used space, where a window opens for a page no window
  // shows (docs/tab-model.md "Opens that name no window"): the durable space
  // of that profile the most recently focused viewport committed this run;
  // else the startup space when it is that profile's; else its first space.
  std::optional<SpaceId> LastUsedSpaceId(const WorkspaceSnapshot &snapshot,
                                         const ProfileKey &profile_key) const {
    const auto durable_of_profile = [&](const SpaceId &space_id) {
      const auto it =
          std::ranges::find(snapshot.spaces, space_id, &SpaceRecord::id);
      return it != snapshot.spaces.end() && it->profile_key == profile_key &&
             it->lifetime == workspace::SpaceLifetime::kDurable;
    };
    const auto remembered = last_space_by_profile_.find(profile_key);
    if (remembered != last_space_by_profile_.end() &&
        durable_of_profile(remembered->second)) {
      return remembered->second;
    }
    const std::optional<SpaceId> startup = StartupSpaceId(snapshot);
    if (startup && durable_of_profile(*startup)) {
      return startup;
    }
    for (const SpaceRecord &space : snapshot.spaces) {
      if (durable_of_profile(space.id)) {
        return space.id;
      }
    }
    return std::nullopt;
  }

  // Catalog initialization's validated hint, before the first publication.
  void SeedStartupSpaceId(std::optional<SpaceId> space_id) {
    last_durable_snapshot_.contents.startup_active_space_id =
        std::move(space_id);
  }

  workspace::CatalogPersistOutcome
  PersistCatalogMutation(const WorkspaceSnapshot &snapshot) override {
    const workspace::DurableCatalogSnapshot durable =
        workspace::ProjectDurableCatalogSnapshot(
            snapshot, last_durable_snapshot_.contents.startup_active_space_id);
    std::string error;
    SpaceRegistry *registry = SpaceRegistry::GetInstance();
    if (registry->PersistSnapshotNow(durable, &error)) {
      return workspace::CatalogPersistOutcome::kCommitted;
    }
    LOG(ERROR) << "tangent-diag: rejecting workspace catalog transaction: "
               << error;
    return registry->durable_authority_unestablished()
               ? workspace::CatalogPersistOutcome::kAuthorityUnestablished
               : workspace::CatalogPersistOutcome::kWriteFailed;
  }

  void Publish(const WorkspaceSnapshot &snapshot) override {
    // Viewports in focus order, so the most recently focused commitment of
    // a profile's space is the one remembered.
    std::vector<const ViewportRecord *> by_focus;
    for (const ViewportRecord &viewport : snapshot.viewports) {
      by_focus.push_back(&viewport);
    }
    std::ranges::sort(by_focus, {}, [](const ViewportRecord *viewport) {
      return viewport->last_focus_rank;
    });
    for (const ViewportRecord *viewport : by_focus) {
      const auto space =
          viewport->committed_space_id
              ? std::ranges::find(snapshot.spaces,
                                  *viewport->committed_space_id,
                                  &SpaceRecord::id)
              : snapshot.spaces.end();
      if (space != snapshot.spaces.end() &&
          space->lifetime == workspace::SpaceLifetime::kDurable) {
        last_space_by_profile_[space->profile_key] = space->id;
      }
    }
    // Persistence and profile keep-alives are write-behind projections of the
    // coordinator publication. SpaceRegistry is never read back at runtime.
    const workspace::DurableCatalogSnapshot durable =
        workspace::ProjectDurableCatalogSnapshot(
            snapshot, last_durable_snapshot_.contents.startup_active_space_id);
    if (durable.contents != last_durable_snapshot_.contents) {
      SpaceRegistry::GetInstance()->ProjectSnapshot(durable);
      last_durable_snapshot_ = durable;
    }
    const bool catalog_changed = snapshot.spaces != last_snapshot_.spaces;
    const bool peeks_changed = snapshot.peeks != last_snapshot_.peeks;
    if (peeks_changed) {
      // One committed revision feeds both disposable Peek surfaces. The
      // overlay list is independently qualified per viewport; saved rows get
      // their already-pushed has_peek/loading/favicon facts profile-wide.
      // Immediate, not coalesced: the publication barrier requires that no
      // committed revision is observable with a stale badge. It is still the ONE window-walk every projection uses.
      TangentBrowserView::SyncPeekProjectionsToAllWindowsNow();
    }
    for (const ViewportRecord &viewport : snapshot.viewports) {
      const ViewportRecord *previous =
          FindViewport(last_snapshot_, viewport.id);
      const std::optional<SpaceId> old_committed =
          previous ? previous->committed_space_id : std::nullopt;
      // Change detection compares the whole DisplayedPresentation variant:
      // any pane/active-pane movement of a split re-projects, same as a
      // single-tab change.
      const std::optional<DisplayedPresentation> old_displayed =
          previous ? previous->displayed : std::nullopt;
      const NativePresentationVerification old_native_verification =
          previous ? previous->native_presentation_verification
                   : NativePresentationVerification::kVerified;
      const auto remote_of = [&viewport](const WorkspaceSnapshot &from)
          -> std::optional<DisplayedTab> {
        const auto it = from.remote_active.find(viewport.id);
        return it == from.remote_active.end() ? std::nullopt
                                              : std::make_optional(it->second);
      };
      // The viewport's profile is derived from its committed space. A rebind
      // keeps the space and changes its profile, which must re-run the
      // profile-bound projections exactly as a space switch does: otherwise
      // the window's downloads, history, palette, keybindings, reading list
      // and extension actions stay bound to a profile the catalog may no
      // longer keep alive.
      const auto committed_profile_of = [&viewport](
                                            const WorkspaceSnapshot &from)
          -> std::optional<workspace::ProfileKey> {
        if (!viewport.committed_space_id) {
          return std::nullopt;
        }
        const auto it =
            std::ranges::find(from.spaces, *viewport.committed_space_id,
                              &SpaceRecord::id);
        return it == from.spaces.end() ? std::nullopt
                                       : std::make_optional(it->profile_key);
      };
      if (old_committed != viewport.committed_space_id ||
          committed_profile_of(last_snapshot_) !=
              committed_profile_of(snapshot)) {
        ProjectCommittedChange(viewport);
      } else if (old_displayed != viewport.displayed ||
                 remote_of(last_snapshot_) != remote_of(snapshot)) {
        // Displayed-tab-only revision (multi-window same-space): the
        // committed space is unchanged, but WHAT this viewport presents
        // moved. Re-run the per-viewport projections that depend on the
        // displayed tab: empty state, display context, GPUI active row/URL strip (both
        // inside SyncTabsToGpui, which also re-runs the extension Present
        // diff for window.active), and saved-row active highlight.
        if (TangentBrowserView *view =
                ResolveViewportView(viewport.id.value())) {
          view->SyncRemoteActiveOverlay();
          view->UpdateSpaceEmptyState();
          view->tabs_projection().SyncTabs();
          view->tabs_projection().SyncSavedTabs();
        }
      } else if (old_native_verification !=
                 viewport.native_presentation_verification) {
        if (TangentBrowserView *view =
                ResolveViewportView(viewport.id.value())) {
          view->UpdateSpaceEmptyState();
        }
      } else if (!previous || previous->pending != viewport.pending) {
        // Pending-only revision: GPUI may render the loading target's
        // identity, nothing else changes — no extension churn.
        if (TangentBrowserView *view =
                ResolveViewportView(viewport.id.value())) {
          view->SyncSpaceWindowStateToGpui();
        }
      }
    }
    if (catalog_changed) {
      // Catalog identity/order/profile/theme changes affect every rail and
      // every cross-space tab/saved slice, not only a committed viewport.
      TangentBrowserView::SyncGlobalSpacesToGpui();
      for (BrowserWindowInterface *window : GetAllBrowserWindowInterfaces()) {
        if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
            window->IsDeleteScheduled()) {
          continue;
        }
        BrowserView *browser_view = BrowserView::GetBrowserViewForBrowser(
            tangent::BrowserForInterface(window));
        if (auto *view = views::AsViewClass<TangentBrowserView>(browser_view)) {
          view->SyncSpaceWindowStateToGpui();
          view->tabs_projection().SyncTabs();
          view->tabs_projection().SyncSavedTabs();
        }
      }
    }
    last_snapshot_ = snapshot;
  }

private:
  static const ViewportRecord *FindViewport(const WorkspaceSnapshot &snapshot,
                                            const ViewportId &viewport_id) {
    for (const ViewportRecord &viewport : snapshot.viewports) {
      if (viewport.id == viewport_id) {
        return &viewport;
      }
    }
    return nullptr;
  }

  void ProjectCommittedChange(const ViewportRecord &viewport) {
    TangentBrowserView *view = ResolveViewportView(viewport.id.value());
    if (!view) {
      // The viewport closed (or never realized a view). Its own teardown
      // path unmounts extension topology; nothing to project here.
      return;
    }

    // The presentation-commit seam for the extension projection: Present
    // derives the viewport's logical window from the committed authority
    // (workspace service -> host TabStripModel) and emits one diff batch —
    // including the removal/creation pair when the committed profile changed.
    TangentExtensionApi::Present(viewport.id.value());

    // No DisplayContext publication step: the registry derives commitment
    // and attachment agreement from this same authority on every query
    // (authority-restoration plan 3.1), so command routing and the syncs
    // below observe the committed presentation by construction.
    view->SyncRemoteActiveOverlay();
    view->UpdateSpaceEmptyState();
    view->SyncSpaceWindowStateToGpui();
    view->tabs_projection().SyncTabs();
    view->tabs_projection().SyncSavedTabs();
    view->RebindExtensionActionsToDisplayedProfile();

    // The window's session SpaceId follows its committed space: the
    // one writer, at the one seam that observes the commit. An ephemeral
    // space is not durable and is recorded as none.
    std::string session_space;
    if (viewport.committed_space_id) {
      const std::optional<SpaceRecord> space =
          TangentWorkspaceService::GetInstance()->FindSpace(
              viewport.committed_space_id->value());
      if (space && !space->ephemeral_owner) {
        session_space = space->id.value();
      }
    }
    RecordViewportSessionSpace(BrowserForInterface(view->browser()),
                               session_space);
  }

  WorkspaceSnapshot last_snapshot_;
  workspace::DurableCatalogSnapshot last_durable_snapshot_;
  std::map<ProfileKey, SpaceId> last_space_by_profile_;
};

// Deterministic discard for an invalid/duplicate restored internal host, off
// the restore machinery's stack.
void CloseDiscardedRestoredHost(Browser *browser) {
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(
                     [](base::WeakPtr<BrowserWindowInterface> window) {
                       BrowserWindowInterface *live = window.get();
                       if (!live || live->IsDeleteScheduled()) {
                         return;
                       }
                       Browser *browser = tangent::BrowserForInterface(live);
                       if (browser && browser->GetWindow()) {
                         browser->GetWindow()->Close();
                       }
                     },
                     browser->GetWeakPtr()));
}


// The service constructs exactly a ProductionProjectionSink (see its
// constructor), so this cast is total.
ProductionProjectionSink &
AsProductionSink(workspace::WorkspaceProjectionSink &sink) {
  return static_cast<ProductionProjectionSink &>(sink);
}

} // namespace

void AdoptRestoredSpaceHost(const std::string &space_id, Browser *browser) {
  if (!browser) {
    return;
  }
  Profile *profile = browser->GetProfile();
  const InternalBrowserInfo *info =
      GetInternalBrowserInfo(browser->GetSessionID().id());
  bool valid = !space_id.empty() && profile && !profile->IsOffTheRecord() &&
               info && info->role == InternalBrowserRole::kSpace &&
               info->space_id == space_id;
  if (valid) {
    TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();
    service->EnsureCatalogInitialized(profile->GetBaseName().AsUTF8Unsafe());
    if (service->catalog_authority_unestablished()) {
      // No authority exists to judge the record, so it is neither adopted nor
      // discarded. Discarding it would close the space's tabs and remove the
      // host from the session, and repairing the catalog file would then
      // bring the spaces back empty. Kept hidden and unadopted, the host
      // stays in this run's session and is judged by the next launch.
      LOG(WARNING) << "tangent-diag: keeping restored space host " << space_id
                   << " unjudged: the catalog authority is unestablished";
      return;
    }
    // Catalog check: the restored host's {SpaceId, profile} must match the
    // account-global catalog binding. A deleted, rebound, duplicate, or
    // malformed record fails here.
    const std::optional<SpaceRecord> space = service->FindSpace(space_id);
    valid = space.has_value() &&
            space->profile_key.value() == profile->GetBaseName().AsUTF8Unsafe();
  }
  if (valid) {
    TangentPresenterManager *hosts = TangentPresenterManager::GetInstance();
    std::optional<TangentPresenterManager::RegisteredSpaceHost> adopted =
        hosts->AdoptRestoredHost(space_id, browser);
    if (adopted) {
      TangentWorkspaceService::GetInstance()->BindHost(
          space_id, profile->GetBaseName().AsUTF8Unsafe(), adopted->handle,
          base::BindOnce(
              [](std::string space_id, HostHandle handle, Status status) {
                if (status == Status::kOk) {
                  VLOG(1) << "Adopted restored space host for space "
                          << space_id;
                  return;
                }
                VLOG(1) << "Discarding restored space host after binding "
                           "rejection for space "
                        << space_id;
                TangentPresenterManager::GetInstance()->RetireHost(handle);
              },
              space_id, adopted->handle));
      return;
    }
  }
  VLOG(1) << "Discarding restored space host (catalog mismatch, duplicate, or "
             "malformed record) for space "
          << space_id;
  CloseDiscardedRestoredHost(browser);
}

void AdoptRestoredFavoritesHost(Browser *browser) {
  if (!browser) {
    return;
  }
  // Favorites host: per-profile validation only — the creation-time role must
  // be kFavoritesHost (stamped from session extra data into CreateParams before
  // Browser::Create) and the profile must be a live regular profile. There is
  // no catalog record to check: the host's identity IS its profile, and the
  // profile's session store is already per-profile.
  Profile *profile = browser->GetProfile();
  const InternalBrowserInfo *info =
      GetInternalBrowserInfo(browser->GetSessionID().id());
  const bool valid = profile && !profile->IsOffTheRecord() && info &&
                     info->role == InternalBrowserRole::kFavoritesHost;
  if (valid &&
      TangentPresenterManager::GetInstance()->AdoptRestoredFavoritesHost(
          browser)) {
    VLOG(1) << "Adopted restored favorites host for profile "
            << profile->GetBaseName().AsUTF8Unsafe();
    return;
  }
  VLOG(1) << "Discarding restored favorites host (role mismatch, OTR, or "
             "duplicate record)";
  CloseDiscardedRestoredHost(browser);
}

void CompleteTangentSessionRestore(Profile *profile, bool success) {
  if (!profile || profile->IsOffTheRecord()) {
    return;
  }
  TangentWorkspaceService::GetInstance()->OnProfileRestoreComplete(
      profile->GetBaseName().AsUTF8Unsafe(), success);
}

void AbandonTangentSessionRestore(Profile *profile) {
  if (!profile || profile->IsOffTheRecord()) {
    return;
  }
  TangentWorkspaceService::GetInstance()->OnProfileRestoreAbandoned(
      profile->GetBaseName().AsUTF8Unsafe());
}

// static
TangentWorkspaceService *TangentWorkspaceService::GetInstance() {
  static base::NoDestructor<TangentWorkspaceService> service;
  return service.get();
}

TangentWorkspaceService::TangentWorkspaceService()
    : profile_loader_(std::make_unique<ProductionProfileLoader>()),
      host_backend_(std::make_unique<ProductionSpaceHostBackend>()),
      favorite_backend_(std::make_unique<ProductionFavoriteBackend>()),
      presentation_backend_(std::make_unique<ProductionPresentationBackend>()),
      peek_backend_(std::make_unique<ProductionPeekBackend>()),
      projection_sink_(std::make_unique<ProductionProjectionSink>()),
      coordinator_(std::make_unique<workspace::WorkspaceCoordinator>(
          *profile_loader_, *host_backend_, *favorite_backend_,
          *presentation_backend_, *peek_backend_, *projection_sink_)) {}

TangentWorkspaceService::~TangentWorkspaceService() = default;

void TangentWorkspaceService::OnProfileRestoreComplete(
    const std::string &profile_key, bool success) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  host_backend_->OnProfileRestoreComplete(ProfileKey(profile_key), success);
}

void TangentWorkspaceService::OnProfileRestoreAbandoned(
    const std::string &profile_key) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  host_backend_->OnProfileRestoreAbandoned(ProfileKey(profile_key));
}

bool TangentWorkspaceService::IsProfileRestoreCompleteForTesting(
    const std::string &profile_key) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return host_backend_->IsProfileRestoreCompleteForTesting(
      ProfileKey(profile_key));
}

void TangentWorkspaceService::FailNextReplaceForTesting() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  presentation_backend_->FailNextReplaceForTesting();
}

void TangentWorkspaceService::FailNextReplaceAndDetachForTesting() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  presentation_backend_->FailNextReplaceAndDetachForTesting();
}

void TangentWorkspaceService::FailNextHostTabMoveAfterInsertForTesting() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  CHECK_IS_TEST();
  g_fail_next_host_tab_move_after_insert_for_testing = true;
}

void TangentWorkspaceService::FailNextRebindTabCarryForTesting() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  CHECK_IS_TEST();
  g_fail_next_rebind_tab_carry_for_testing = true;
}

void TangentWorkspaceService::EnsureCatalogInitialized(
    const std::string &default_profile_key) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (catalog_initialization_state_ !=
      CatalogInitializationState::kNotStarted) {
    return;
  }
  catalog_initialization_state_ = CatalogInitializationState::kPending;

  SpaceRegistry *persistence = SpaceRegistry::GetInstance();
  CatalogInitializationPlan plan = PlanCatalogInitialization(
      persistence->TakeLoadedCatalogForHydration(), default_profile_key);
  if (plan.load_outcome ==
      SpaceRegistry::LoadOutcome::kAuthorityUnestablished) {
    catalog_initialization_state_ =
        CatalogInitializationState::kAuthorityUnestablished;
    LOG(ERROR) << "tangent-diag: workspace catalog authority could not be "
                  "established; leaving the workspace uninitialized and "
                  "surfacing TANGENT-CATALOG-UNREADABLE in every viewport";
    TangentBrowserView::SurfaceCatalogAuthorityFailureInEveryWindow();
    return;
  }
  // Seeded before the init transaction so a minted catalog's first write
  // already carries its startup space.
  AsProductionSink(*projection_sink_).SeedStartupSpaceId(
      plan.startup_active_space_id.empty()
          ? std::nullopt
          : std::make_optional(SpaceId(plan.startup_active_space_id)));
  const workspace::CatalogOrigin origin =
      plan.load_outcome == SpaceRegistry::LoadOutcome::kAbsent
          ? workspace::CatalogOrigin::kMinted
          : workspace::CatalogOrigin::kLoaded;
  coordinator_->InitializeCatalog(
      std::move(plan.seeds), origin,
      base::BindOnce(
          [](TangentWorkspaceService *service, Status status) {
            // A first-run catalog that could not be written committed
            // nothing. Running on an unsaved catalog would mint a different
            // Personal space next launch, so no authority is established.
            if (status == Status::kPersistenceFailed) {
              LOG(ERROR) << "tangent-diag: the first-run workspace catalog "
                            "could not be written; leaving the workspace "
                            "uninitialized";
              service->catalog_initialization_state_ =
                  CatalogInitializationState::kAuthorityUnestablished;
              TangentBrowserView::
                  SurfaceCatalogAuthorityFailureInEveryWindow();
              return;
            }
            // SpaceRegistry's complete validation and WorkspaceState's seed
            // validation are one contract. A disagreement is a programmer bug,
            // not an external-data recovery opportunity, and must never mint a
            // replacement catalog.
            CHECK_EQ(status, Status::kOk);
            service->catalog_initialization_state_ =
                CatalogInitializationState::kInitialized;
          },
          base::Unretained(this)));
}

void TangentWorkspaceService::AddSpaceForTesting(
    const std::string &space_id, const std::string &profile_key,
    const std::string &name, const std::string &icon,
    std::vector<std::string> theme_colors, double theme_grain,
    int theme_appearance, double theme_translucency, StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const std::optional<workspace::DurableProfileKey> durable_profile =
      workspace::DurableProfileKey::CreateExact(profile_key);
  if (!durable_profile) {
    if (callback) {
      std::move(callback).Run(Status::kInvalidArgument);
    }
    return;
  }
  coordinator_->AddSpaceForTesting(SpaceSeed{SpaceId(space_id),
                                   durable_profile->runtime_key(), name, icon,
                                   std::move(theme_colors), theme_grain,
                                   theme_appearance, theme_translucency},
                         std::move(callback));
}

void TangentWorkspaceService::CreateSpaceForViewport(
    const std::string &viewport_id, uint64_t generation,
    const std::string &space_id, const std::string &profile_key,
    const std::string &name, const std::string &icon,
    std::vector<std::string> theme_colors, double theme_grain,
    int theme_appearance, double theme_translucency,
    CreateSpaceCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const std::optional<workspace::DurableProfileKey> durable_profile =
      workspace::DurableProfileKey::CreateExact(profile_key);
  if (!durable_profile) {
    if (callback) {
      std::move(callback).Run(workspace::CreateSpaceOutcome::kInvalidRequest);
    }
    return;
  }
  coordinator_->CreateSpaceForViewport(
      ViewportId(viewport_id), generation,
      SpaceSeed{SpaceId(space_id), durable_profile->runtime_key(), name, icon,
                std::move(theme_colors), theme_grain, theme_appearance,
                theme_translucency},
      std::move(callback));
}

void TangentWorkspaceService::CancelCreateSpaceForViewport(
    const std::string &viewport_id, uint64_t generation) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->CancelCreateSpaceForViewport(ViewportId(viewport_id),
                                             generation);
}

void TangentWorkspaceService::RenameSpace(const std::string &space_id,
                                          const std::string &name,
                                          StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->RenameSpace(SpaceId(space_id), name, std::move(callback));
}

void TangentWorkspaceService::SetSpaceIcon(const std::string &space_id,
                                           const std::string &icon,
                                           StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->SetSpaceIcon(SpaceId(space_id), icon, std::move(callback));
}

void TangentWorkspaceService::SetSpaceTheme(const std::string &space_id,
                                            std::vector<std::string> colors,
                                            double grain, int appearance,
                                            double translucency,
                                            StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->SetSpaceTheme(SpaceId(space_id), std::move(colors), grain,
                              appearance, translucency, std::move(callback));
}

void TangentWorkspaceService::ReorderSpace(const std::string &space_id,
                                           size_t to_index,
                                           StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->ReorderSpace(SpaceId(space_id), to_index, std::move(callback));
}

void TangentWorkspaceService::ReorderSpaceBefore(
    const std::string &space_id,
    std::optional<std::string> before_space_id,
    StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  std::optional<SpaceId> before;
  if (before_space_id) {
    before = SpaceId(std::move(*before_space_id));
  }
  coordinator_->ReorderSpaceBefore(SpaceId(space_id), std::move(before),
                                   std::move(callback));
}

std::optional<workspace::WorkspaceState::SpaceMoveAnchor>
TangentWorkspaceService::SpaceMoveLeftAnchor(
    const std::string &space_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return coordinator_->state().SpaceMoveLeftAnchor(SpaceId(space_id));
}

std::optional<workspace::WorkspaceState::SpaceMoveAnchor>
TangentWorkspaceService::SpaceMoveRightAnchor(
    const std::string &space_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return coordinator_->state().SpaceMoveRightAnchor(SpaceId(space_id));
}

void TangentWorkspaceService::BindHost(const std::string &space_id,
                                       const std::string &profile_key,
                                       HostHandle host,
                                       StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->BindHost(SpaceId(space_id), ProfileKey(profile_key), host,
                         std::move(callback));
}

void TangentWorkspaceService::UnbindHost(const std::string &space_id,
                                         HostHandle expected_host,
                                         StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->UnbindHost(SpaceId(space_id), expected_host,
                           std::move(callback));
}

void TangentWorkspaceService::CreateDetachedSpace(
    const std::string &space_id, const std::string &profile_key,
    const std::string &name, const std::string &icon,
    StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const std::optional<workspace::DurableProfileKey> durable_profile =
      workspace::DurableProfileKey::CreateExact(profile_key);
  if (!durable_profile) {
    if (callback) {
      std::move(callback).Run(Status::kInvalidArgument);
    }
    return;
  }
  // The default space theme: one neutral seed, no grain, light appearance.
  coordinator_->CreateDetachedSpace(
      SpaceSeed{SpaceId(space_id), durable_profile->runtime_key(), name, icon,
                {"#8a8f98"}, 0.0, 0, 0.0},
      std::move(callback));
}

void TangentWorkspaceService::OpenTabInSpace(const std::string &space_id,
                                             const GURL &url,
                                             OpenTabCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!url.is_valid()) {
    std::move(callback).Run(std::nullopt);
    return;
  }
  coordinator_->EnsureSpaceHost(
      SpaceId(space_id),
      base::BindOnce(
          [](std::string space_id, GURL url, OpenTabCallback callback,
             Status status) {
            TangentWorkspaceService *service = GetInstance();
            const std::optional<SpaceRecord> space =
                service->FindSpace(space_id);
            Browser *host = status == Status::kOk
                                ? service->SpaceHostBrowser(space_id)
                                : nullptr;
            // The prepared host is a receipt: it must still be the space's,
            // alive, and in the space's profile when the tab is added.
            if (!space || !host || host->IsDeleteScheduled() ||
                host->capabilities()->IsAttemptingToCloseBrowser() ||
                ProfileRuntimeKey(host->GetProfile()) !=
                    space->profile_key.value()) {
              LOG(ERROR) << "Window-free open refused: space " << space_id
                         << " has no live host in its profile";
              std::move(callback).Run(std::nullopt);
              return;
            }
            content::WebContents *contents = chrome::AddAndReturnTabAt(
                host, url, /*index=*/-1, /*foreground=*/false);
            if (!contents ||
                Profile::FromBrowserContext(contents->GetBrowserContext()) !=
                    host->GetProfile()) {
              std::move(callback).Run(std::nullopt);
              return;
            }
            const base::Uuid &tab_id = TangentTabId::GetOrCreate(contents);
            std::move(callback).Run(
                TabTarget{space->profile_key, TabId(tab_id.AsLowercaseString())});
          },
          space_id, url, std::move(callback)));
}

bool TangentWorkspaceService::CloseTab(const TabTarget &command) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ResolvedTabTarget target = Resolve(command);
  if (!target) {
    return false;
  }
  TabStripModel *model = target.host->tab_strip_model();
  const int index = model->GetIndexOfWebContents(target.contents);
  if (index == TabStripModel::kNoTab) {
    return false;
  }
  // Detach before destruction: the host's deferred TabStripModel observer
  // owns reconciling any viewport that was displaying the tab onto the next
  // active tab or Landing.
  model->CloseWebContentsAt(index,
                            TabCloseTypes::CLOSE_USER_GESTURE |
                                TabCloseTypes::CLOSE_CREATE_HISTORICAL_TAB);
  return true;
}

std::optional<int> TangentWorkspaceService::ReorderTab(const TabTarget &command,
                                                       int final_index) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ResolvedTabTarget target = Resolve(command);
  if (!target ||
      !coordinator_->CanEditHostNow(target.space_id, command.profile_key)) {
    return std::nullopt;
  }
  TabStripModel *model = target.host->tab_strip_model();
  const int from_index = model->GetIndexOfWebContents(target.contents);
  if (from_index == TabStripModel::kNoTab || final_index < 0 ||
      final_index >= model->count()) {
    return std::nullopt;
  }
  if (final_index == from_index) {
    return from_index;
  }
  return model->MoveWebContentsAt(from_index, final_index,
                                  /*select_after_move=*/false);
}

bool TangentWorkspaceService::ActivateTabInUnpresentedSpace(
    const TabTarget &command) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ResolvedTabTarget target = Resolve(command);
  if (!target || !target.space_id ||
      !coordinator_->CanEditHostNow(target.space_id, command.profile_key)) {
    return false;
  }
  for (const ViewportRecord &viewport :
       coordinator_->state().Snapshot().viewports) {
    if (viewport.committed_space_id == target.space_id) {
      return false;
    }
  }
  TabStripModel *model = target.host->tab_strip_model();
  const int index = model->GetIndexOfWebContents(target.contents);
  if (index == TabStripModel::kNoTab) {
    return false;
  }
  model->ActivateTabAt(index);
  return model->active_index() == index;
}

void TangentWorkspaceService::EnsureSpaceHost(const std::string &space_id,
                                              StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->EnsureSpaceHost(SpaceId(space_id), std::move(callback));
}

void TangentWorkspaceService::RemoveSpace(const std::string &space_id,
                                          StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->RemoveSpace(SpaceId(space_id), std::move(callback));
}

void TangentWorkspaceService::RebindSpaceProfile(const std::string &space_id,
                                                 const std::string &profile_key,
                                                 RebindCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const std::optional<workspace::DurableProfileKey> durable_profile =
      workspace::DurableProfileKey::CreateExact(profile_key);
  if (!durable_profile) {
    if (callback) {
      std::move(callback).Run(workspace::RebindSpaceProfileResult{
          .status = Status::kInvalidArgument});
    }
    return;
  }
  coordinator_->RebindSpaceProfile(
      SpaceId(space_id), durable_profile->runtime_key(), std::move(callback));
}

void TangentWorkspaceService::RegisterViewport(const std::string &viewport_id,
                                               StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  Browser *viewport =
      DisplayContextRegistry::GetInstance()->ViewportBrowserById(viewport_id);
  const bool sealed_ephemeral =
      viewport && viewport->GetProfile() &&
      viewport->GetProfile()->IsIncognitoProfile() &&
      !viewport->GetProfile()->IsGuestSession() &&
      GetInternalBrowserRole(viewport->GetSessionID().id()) ==
          InternalBrowserRole::kEphemeralViewport;
  if (!sealed_ephemeral) {
    EnsureCatalogInitialized(
        viewport && viewport->GetProfile()
            ? viewport->GetProfile()->GetBaseName().AsUTF8Unsafe()
            : chrome::kInitialProfile);
  }
  coordinator_->RegisterViewport(ViewportId(viewport_id), std::move(callback),
                                 sealed_ephemeral);
}

void TangentWorkspaceService::OpenEphemeralViewport(
    const std::string &viewport_id, Browser *viewport_browser,
    StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (viewport_id.empty() || !viewport_browser ||
      !viewport_browser->GetProfile() ||
      !viewport_browser->GetProfile()->IsIncognitoProfile() ||
      viewport_browser->GetProfile()->IsGuestSession() ||
      GetInternalBrowserRole(viewport_browser->GetSessionID().id()) !=
          InternalBrowserRole::kEphemeralViewport) {
    if (callback) {
      std::move(callback).Run(Status::kInvalidArgument);
    }
    return;
  }
  std::optional<TangentPresenterManager::RegisteredSpaceHost> host =
      TangentPresenterManager::GetInstance()->RegisterEphemeralViewportHost(
          viewport_browser);
  if (!host) {
    if (callback) {
      std::move(callback).Run(Status::kHostPreparationFailed);
    }
    return;
  }
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  std::optional<TabId> target_tab;
  if (content::WebContents *contents =
          viewport_browser->tab_strip_model()->GetActiveWebContents()) {
    target_tab = TabId(TangentTabId::GetOrCreate(contents).AsLowercaseString());
  }
  coordinator_->OpenEphemeralViewport(
      ViewportId(viewport_id), SpaceId(space_id),
      ProfileKey(ProfileRuntimeKey(viewport_browser->GetProfile())),
      host->handle, std::move(target_tab),
      base::BindOnce(
          [](HostHandle host, StatusCallback callback, Status status) {
            if (status != Status::kOk) {
              TangentPresenterManager::GetInstance()->RetireHost(host);
            }
            if (callback) {
              std::move(callback).Run(status);
            }
          },
          host->handle, std::move(callback)));
}

void TangentWorkspaceService::UnregisterViewport(const std::string &viewport_id,
                                                 StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->UnregisterViewport(ViewportId(viewport_id),
                                   std::move(callback));
}

void TangentWorkspaceService::SetFocusedViewport(const std::string &viewport_id,
                                                 StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->SetFocusedViewport(ViewportId(viewport_id),
                                   std::move(callback));
}

void TangentWorkspaceService::ClearFocusedViewport(
    const std::string &expected_viewport_id, StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->ClearFocusedViewport(ViewportId(expected_viewport_id),
                                     std::move(callback));
}

void TangentWorkspaceService::SelectSpace(const std::string &viewport_id,
                                          const std::string &space_id,
                                          SelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!coordinator_->state().FindSpace(SpaceId(space_id))) {
    if (callback) {
      std::move(callback).Run(workspace::SelectionOutcome::kInvalidRequest);
    }
    return;
  }
  coordinator_->SelectSpace(ViewportId(viewport_id), SpaceId(space_id),
                            std::move(callback));
}

void TangentWorkspaceService::SelectStartupSpace(const std::string &viewport_id,
                                                 const std::string &space_id,
                                                 SelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!coordinator_->state().FindSpace(SpaceId(space_id))) {
    if (callback) {
      std::move(callback).Run(workspace::SelectionOutcome::kInvalidRequest);
    }
    return;
  }
  coordinator_->SelectStartupSpace(ViewportId(viewport_id), SpaceId(space_id),
                                   std::move(callback));
}

std::optional<SpaceRecord>
TangentWorkspaceService::FindSpace(const std::string &space_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const SpaceRecord *space = coordinator_->state().FindSpace(SpaceId(space_id));
  return space ? std::optional<SpaceRecord>(*space) : std::nullopt;
}

WorkspaceSnapshot TangentWorkspaceService::CatalogSnapshot() const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return coordinator_->state().Snapshot();
}

void TangentWorkspaceService::RecordRestoredViewportSpace(
    SessionID shell_id, std::string space_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  restored_viewport_spaces_.insert_or_assign(shell_id.id(),
                                             std::move(space_id));
}

std::optional<std::string> TangentWorkspaceService::RestoredViewportSpace(
    SessionID shell_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const auto it = restored_viewport_spaces_.find(shell_id.id());
  return it == restored_viewport_spaces_.end()
             ? std::nullopt
             : std::make_optional(it->second);
}

void TangentWorkspaceService::ForgetRestoredViewportSpace(SessionID shell_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  restored_viewport_spaces_.erase(shell_id.id());
}

std::string TangentWorkspaceService::InitialSpaceId() const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const std::optional<SpaceId> startup =
      AsProductionSink(*projection_sink_).StartupSpaceId(
          coordinator_->state().Snapshot());
  return startup ? startup->value() : std::string();
}

std::string
TangentWorkspaceService::LastUsedSpaceId(const std::string &profile_key) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const std::optional<SpaceId> space =
      AsProductionSink(*projection_sink_).LastUsedSpaceId(
          coordinator_->state().Snapshot(), ProfileKey(profile_key));
  return space ? space->value() : std::string();
}

void TangentWorkspaceService::SelectTab(const std::string &viewport_id,
                                        TabTarget target,
                                        TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->SelectTab(ViewportId(viewport_id), std::move(target),
                          std::move(callback));
}

namespace {

// Only a beforeunload handler can ask the user anything. Unload, pagehide and
// visibilitychange handlers make Chromium fire the close events too, but they
// run in the hidden host with no window and no question.
bool HasBeforeUnloadHandler(content::WebContents *contents) {
  bool found = false;
  contents->GetPrimaryMainFrame()->ForEachRenderFrameHost(
      [&found](content::RenderFrameHost *frame) {
        found = found ||
                (frame->IsRenderFrameLive() &&
                 frame->GetSuddenTerminationDisablerState(
                     blink::mojom::SuddenTerminationDisablerType::
                         kBeforeUnloadHandler));
      });
  return found;
}

// The window a quit move may use: a durable viewport's live, shown (or
// minimized) window.
TangentBrowserView *QuitPresentableView(const ViewportRecord &viewport) {
  if (viewport.sealed_ephemeral) {
    return nullptr;
  }
  TangentBrowserView *view = ResolveViewportView(viewport.id.value());
  if (!view || view->browser()->IsDeleteScheduled() || !view->GetWidget()) {
    return nullptr;
  }
  views::Widget *widget = view->GetWidget();
  return widget->IsVisible() || widget->IsMinimized() ? view : nullptr;
}

void FinishQuitPresentation(std::string viewport_id, base::OnceClosure resume,
                            workspace::TabSelectionOutcome outcome) {
  if (outcome == workspace::TabSelectionOutcome::kSelected) {
    if (TangentBrowserView *view = ResolveViewportView(viewport_id);
        view && view->GetWidget()) {
      view->GetWidget()->Activate();
    }
  } else {
    LOG(WARNING) << "tangent-diag: quit could not show a hidden tab for its "
                    "beforeunload in viewport "
                 << viewport_id << " (outcome " << static_cast<int>(outcome)
                 << ")";
  }
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(FROM_HERE,
                                                           std::move(resume));
}

void SelectQuitPresentationTab(std::string viewport_id, TabTarget target,
                               base::OnceClosure resume,
                               workspace::SelectionOutcome space_outcome) {
  if (space_outcome != workspace::SelectionOutcome::kCommitted) {
    FinishQuitPresentation(std::move(viewport_id), std::move(resume),
                           workspace::TabSelectionOutcome::kPresentationFailed);
    return;
  }
  const std::string id = viewport_id;
  TangentWorkspaceService::GetInstance()->SelectTab(
      id, std::move(target),
      base::BindOnce(&FinishQuitPresentation, std::move(viewport_id),
                     std::move(resume)));
}

}  // namespace

BeforeUnloadPresentation
TangentWorkspaceService::PresentHiddenTabForBeforeUnload(
    Browser *host, content::WebContents *contents, base::OnceClosure resume) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!host || !IsInternalBrowser(host)) {
    return BeforeUnloadPresentation::kDispatch;
  }
  const InternalBrowserInfo *info =
      GetInternalBrowserInfo(host->GetSessionID().id());
  const base::Uuid *tab_uuid = contents ? TangentTabId::Get(contents) : nullptr;
  const bool space_host = info && info->role == InternalBrowserRole::kSpace &&
                          !info->space_id.empty();
  const bool favorites_host =
      info && info->role == InternalBrowserRole::kFavoritesHost;
  if (!contents || !HasBeforeUnloadHandler(contents)) {
    // Nothing to ask: its close events run where it is.
    return BeforeUnloadPresentation::kDispatch;
  }
  if ((!space_host && !favorites_host) || !tab_uuid || !host->GetProfile()) {
    // A Peek host's tab has no window of its own to show it in.
    return BeforeUnloadPresentation::kSkip;
  }
  const TabTarget target{ProfileKey(ProfileRuntimeKey(host->GetProfile())),
                         TabId(tab_uuid->AsLowercaseString())};
  const WorkspaceSnapshot snapshot = coordinator_->state().Snapshot();

  if (const ViewportRecord *shown = coordinator_->state().DisplayingViewport(
          target.profile_key, target.tab_id)) {
    if (TangentBrowserView *view = QuitPresentableView(*shown)) {
      quit_presentations_attempted_.erase(target);
      if (view->GetWidget()->IsMinimized()) {
        view->GetWidget()->Activate();
      }
      return BeforeUnloadPresentation::kDispatch;
    }
  }
  if (quit_presentations_attempted_.erase(target)) {
    LOG(WARNING) << "tangent-diag: closing hidden tab "
                 << target.tab_id.value()
                 << " without its beforeunload: no window could show it";
    return BeforeUnloadPresentation::kSkip;
  }

  // The focused durable window, else the most recently focused one.
  const ViewportRecord *viewport = nullptr;
  for (const ViewportRecord &candidate : snapshot.viewports) {
    if (!QuitPresentableView(candidate)) {
      continue;
    }
    if (!viewport || candidate.focused ||
        (!viewport->focused &&
         candidate.last_focus_rank > viewport->last_focus_rank)) {
      viewport = &candidate;
    }
  }
  if (!viewport) {
    return BeforeUnloadPresentation::kSkip;
  }

  // The space the window must show first: the host's own space, or for a
  // favorite, the window's committed space when it is the favorite's
  // profile's, else any space of that profile. Only a space whose host is
  // already bound: quit never prepares a host (its lazy session restore
  // cannot finish once quitting has begun).
  std::optional<SpaceId> target_space;
  if (space_host) {
    target_space = SpaceId(info->space_id);
  } else {
    const auto profile_space = [&](const std::optional<SpaceId> &space_id) {
      const auto it = space_id ? std::ranges::find(snapshot.spaces, *space_id,
                                                   &SpaceRecord::id)
                               : snapshot.spaces.end();
      return it != snapshot.spaces.end() &&
             it->profile_key == target.profile_key && it->host;
    };
    if (profile_space(viewport->committed_space_id)) {
      target_space = viewport->committed_space_id;
    } else {
      const auto it = std::ranges::find_if(
          snapshot.spaces, [&](const SpaceRecord &space) {
            return space.profile_key == target.profile_key &&
                   !space.ephemeral_owner && space.host;
          });
      if (it == snapshot.spaces.end()) {
        return BeforeUnloadPresentation::kSkip;
      }
      target_space = it->id;
    }
  }

  quit_presentations_attempted_.insert(target);
  const std::string viewport_id = viewport->id.value();
  const bool needs_space = viewport->committed_space_id != target_space;
  // Off UnloadController's stack: the move commits through the same
  // selection gateways as a click.
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE,
      base::BindOnce(
          [](std::string viewport_id, std::string space_id, bool needs_space,
             TabTarget target, base::OnceClosure resume) {
            auto select_tab =
                base::BindOnce(&SelectQuitPresentationTab, viewport_id,
                               std::move(target), std::move(resume));
            if (!needs_space) {
              std::move(select_tab).Run(
                  workspace::SelectionOutcome::kCommitted);
              return;
            }
            TangentWorkspaceService::GetInstance()->SelectSpace(
                viewport_id, space_id, std::move(select_tab));
          },
          viewport_id, target_space->value(), needs_space, target,
          std::move(resume)));
  return BeforeUnloadPresentation::kDeferred;
}

std::optional<workspace::TabSelectionOutcome>
TangentWorkspaceService::TrySelectTabSynchronously(
    const std::string &viewport_id, TabTarget target) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return coordinator_->TrySelectTabSynchronously(ViewportId(viewport_id),
                                                 std::move(target));
}

void TangentWorkspaceService::CreateSplit(const std::string &viewport_id,
                                          TabTarget target,
                                          TabSelectionCallback callback,
                                          std::optional<SplitSide> side) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->CreateSplit(ViewportId(viewport_id), std::move(target),
                            std::move(callback), side);
}

void TangentWorkspaceService::SetSplitRatio(const std::string &viewport_id,
                                            TabTarget target, double ratio,
                                            TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->SetSplitRatio(ViewportId(viewport_id), std::move(target),
                              ratio, std::move(callback));
}

void TangentWorkspaceService::SwapSplit(const std::string &viewport_id,
                                        TabTarget target,
                                        TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->SwapSplit(ViewportId(viewport_id), std::move(target),
                          std::move(callback));
}

void TangentWorkspaceService::OpenUrlInSplit(const std::string &viewport_id,
                                             TabTarget anchor, const GURL &url,
                                             SplitSide side,
                                             TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!url.is_valid()) {
    if (callback) {
      std::move(callback).Run(workspace::TabSelectionOutcome::kInvalidRequest);
    }
    return;
  }
  coordinator_->OpenUrlInSplit(ViewportId(viewport_id), std::move(anchor),
                               url.spec(), side, std::move(callback));
}

void TangentWorkspaceService::SetSplitLayout(const std::string &viewport_id,
                                             TabTarget target,
                                             workspace::SplitLayout layout,
                                             TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->SetSplitLayout(ViewportId(viewport_id), std::move(target),
                               layout, std::move(callback));
}

void TangentWorkspaceService::ReplaceSplitPane(const std::string &viewport_id,
                                               TabTarget target,
                                               TabTarget replacement,
                                               bool replacement_active,
                                               TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->ReplaceSplitPane(ViewportId(viewport_id), std::move(target),
                                 std::move(replacement), replacement_active,
                                 std::move(callback));
}

void TangentWorkspaceService::OpenUrlReplacingOtherPane(
    const std::string &viewport_id, TabTarget source, const GURL &url,
    TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!url.is_valid()) {
    if (callback) {
      std::move(callback).Run(workspace::TabSelectionOutcome::kInvalidRequest);
    }
    return;
  }
  coordinator_->OpenUrlReplacingOtherPane(ViewportId(viewport_id),
                                          std::move(source), url.spec(),
                                          std::move(callback));
}

void TangentWorkspaceService::PresentSavedSplit(
    const std::string &viewport_id, workspace::ProfileKey profile_key,
    workspace::SavedSplitPresentation saved, TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->PresentSavedSplit(ViewportId(viewport_id),
                                  std::move(profile_key), std::move(saved),
                                  std::move(callback));
}

void TangentWorkspaceService::CloseSplit(const std::string &viewport_id,
                                         TabTarget target,
                                         TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->CloseSplit(ViewportId(viewport_id), std::move(target),
                           std::move(callback));
}

bool TangentWorkspaceService::CanCreateSplit(
    const std::string &viewport_id, const TabTarget &target) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ViewportId id(viewport_id);
  if (coordinator_->CreateSplitRefusal(id, target)) {
    return false;
  }
  const ResolvedTabTarget resolved = Resolve(target);
  const SpaceRecord *space = coordinator_->state().CommittedSpace(id);
  return resolved && !resolved.is_favorite && space &&
         resolved.space_id == space->id;
}

bool TangentWorkspaceService::CanCreateSplitWithTabs(
    const std::string& viewport_id,
    const TabTarget& first,
    const TabTarget& second) const {
  const ViewportId id(viewport_id);
  if (coordinator_->CreateSplitRefusal(id, second, &first)) {
    return false;
  }
  const SpaceRecord* space = coordinator_->state().CommittedSpace(id);
  const auto a = Resolve(first);
  const auto b = Resolve(second);
  if (!space || !a || !b || a.host != b.host || a.is_favorite ||
      b.is_favorite || a.space_id != space->id || b.space_id != space->id) {
    return false;
  }
  TabStripModel* model = a.host->tab_strip_model();
  const int first_index = model->GetIndexOfWebContents(a.contents);
  const int second_index = model->GetIndexOfWebContents(b.contents);
  return first_index != TabStripModel::kNoTab &&
         second_index != TabStripModel::kNoTab &&
         !model->GetSplitForTab(first_index) &&
         !model->GetSplitForTab(second_index) &&
         model->IsTabPinned(first_index) == model->IsTabPinned(second_index) &&
         model->GetTabGroupForTab(first_index) ==
             model->GetTabGroupForTab(second_index);
}

void TangentWorkspaceService::CreateSplitWithTabs(
    const std::string& viewport_id,
    TabTarget first,
    TabTarget second) {
  if (CanCreateSplitWithTabs(viewport_id, first, second)) {
    coordinator_->CreateSplitWithTabs(ViewportId(viewport_id), std::move(first),
                                      std::move(second));
  }
}

void TangentWorkspaceService::SwitchContentEngine(
    content::WebContents *contents, webkit::PageEngine engine,
    base::OnceCallback<void(bool)> done) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const base::Uuid *uuid = contents ? TangentTabId::Get(contents) : nullptr;
  const std::string profile_key =
      contents ? ProfileRuntimeKey(Profile::FromBrowserContext(
                     contents->GetBrowserContext()))
               : std::string();
  const std::string viewport_id =
      uuid ? DisplayingViewportId(profile_key, uuid->AsLowercaseString())
           : std::string();
  if (viewport_id.empty()) {
    std::move(done).Run(false);
    return;
  }
  coordinator_->SwitchContentEngine(
      ViewportId(viewport_id), TabId(uuid->AsLowercaseString()),
      base::BindOnce(&RunContentEngineEffect, viewport_id, profile_key, *uuid,
                     engine),
      base::BindOnce(
          [](base::OnceCallback<void(bool)> done,
             workspace::RefreshOutcome outcome) {
            std::move(done).Run(outcome ==
                                workspace::RefreshOutcome::kRefreshed);
          },
          std::move(done)));
}

void TangentWorkspaceService::ProjectContentEngineFacts(
    content::WebContents *contents) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const base::Uuid *uuid = contents ? TangentTabId::Get(contents) : nullptr;
  if (uuid) {
    const std::string viewport_id = DisplayingViewportId(
        ProfileRuntimeKey(
            Profile::FromBrowserContext(contents->GetBrowserContext())),
        uuid->AsLowercaseString());
    if (TangentBrowserView *view = ResolveViewportView(viewport_id)) {
      view->OnContentEngineFactsChanged(contents);
    }
  }
  TangentBrowserView::SyncTabsAfterContentEngineChange();
}

void TangentWorkspaceService::OpenUrlFromContentEngine(
    content::WebContents *contents, const GURL &url) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const base::Uuid *uuid = contents ? TangentTabId::Get(contents) : nullptr;
  if (!uuid) {
    return;
  }
  const std::string viewport_id = DisplayingViewportId(
      ProfileRuntimeKey(
          Profile::FromBrowserContext(contents->GetBrowserContext())),
      uuid->AsLowercaseString());
  if (TangentBrowserView *view = ResolveViewportView(viewport_id)) {
    view->OpenContentEngineUrl(url);
  }
}

void TangentWorkspaceService::RefreshPresentation(
    const std::string &viewport_id, RefreshCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->RefreshPresentation(ViewportId(viewport_id),
                                    std::move(callback));
}

void TangentWorkspaceService::SetFavorite(SavedTarget target,
                                          const std::string &tab_id,
                                          bool favorite,
                                          FavoriteMutationCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->SetFavorite(std::move(target), TabId(tab_id), favorite,
                            std::move(callback));
}

void TangentWorkspaceService::MoveFavoriteToFolder(
    SavedTarget target, const std::string &tab_id,
    SavedRowPlacement placement, FavoriteMutationCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->MoveFavoriteToFolder(std::move(target), TabId(tab_id),
                                     std::move(placement), std::move(callback));
}

void TangentWorkspaceService::RemoveSavedRow(
    SavedTarget target, const std::string &tab_id,
    FavoriteMutationCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->RemoveSavedRow(std::move(target), TabId(tab_id),
                               std::move(callback));
}

void TangentWorkspaceService::ReconcileExternalSavedRowMove(
    const std::string &source_space_id, const std::string &target_space_id,
    const std::string &tab_id, ExternalSavedRowMoveCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->ReconcileExternalSavedRowMove(
      SpaceId(source_space_id), SpaceId(target_space_id), TabId(tab_id),
      std::move(callback));
}

void TangentWorkspaceService::MoveTabSelection(
    const std::string& viewport_id,
    const std::string& source_space_id,
    const std::string& destination_space_id,
    std::vector<workspace::SidebarTabTarget> rows) {
  const auto source = FindSpace(source_space_id);
  const auto destination = FindSpace(destination_space_id);
  if (!source || !destination || source->ephemeral_owner ||
      destination->ephemeral_owner ||
      source->profile_key != destination->profile_key ||
      CommittedSpaceId(viewport_id) != source_space_id) {
    return;
  }
  EnsureSpaceHost(
      destination_space_id,
      base::BindOnce(
          [](ViewportId viewport, SpaceId source, SpaceId destination,
             std::vector<workspace::SidebarTabTarget> rows, Status status) {
            if (status == Status::kOk) {
              GetInstance()->coordinator_->MoveTabSelection(
                  std::move(viewport), std::move(source),
                  std::move(destination), std::move(rows));
            }
          },
          ViewportId(viewport_id), SpaceId(source_space_id),
          SpaceId(destination_space_id), std::move(rows)));
}

std::optional<workspace::ExternalSavedRowMoveOutcome>
TangentWorkspaceService::TryMoveTabBetweenSpacesSynchronously(
    const std::string &source_space_id, const std::string &target_space_id,
    const std::string &tab_id, std::optional<size_t> target_index) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return coordinator_->TryMoveTabBetweenSpacesSynchronously(
      SpaceId(source_space_id), SpaceId(target_space_id), TabId(tab_id),
      target_index);
}

void TangentWorkspaceService::DemoteFavoriteInstance(
    const std::string &profile_key, const std::string &tab_id,
    FavoriteMutationCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->DemoteFavoriteInstance(
      ProfileKey(profile_key), TabId(tab_id), std::move(callback));
}

void TangentWorkspaceService::DemoteFavoriteInstances(
    const std::string &profile_key, std::vector<std::string> tab_ids,
    FavoriteMutationCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  std::vector<TabId> typed_tab_ids;
  typed_tab_ids.reserve(tab_ids.size());
  for (std::string &tab_id : tab_ids) {
    typed_tab_ids.emplace_back(std::move(tab_id));
  }
  coordinator_->DemoteFavoriteInstances(
      ProfileKey(profile_key), std::move(typed_tab_ids), std::move(callback));
}

void TangentWorkspaceService::FollowOutsideFavoriteWrites(
    const std::string &profile_key,
    std::vector<workspace::OutsideFavoriteWrite> writes,
    OutsideFavoriteWriteCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->FollowOutsideFavoriteWrites(
      ProfileKey(profile_key), std::move(writes), std::move(callback));
}

std::string TangentWorkspaceService::CommittedSpaceId(
    const std::string &viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const SpaceRecord *space =
      coordinator_->state().CommittedSpace(ViewportId(viewport_id));
  return space ? space->id.value() : std::string();
}

std::string TangentWorkspaceService::PendingTargetSpaceId(
    const std::string &viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ViewportRecord *viewport =
      coordinator_->state().FindViewport(ViewportId(viewport_id));
  return viewport && viewport->pending
             ? viewport->pending->token.target_space_id.value()
             : std::string();
}

Browser *TangentWorkspaceService::CommittedSpaceBrowser(
    const std::string &viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const SpaceRecord *space =
      coordinator_->state().CommittedSpace(ViewportId(viewport_id));
  if (!space || !space->host) {
    return nullptr;
  }
  return TangentPresenterManager::GetInstance()->ResolveHostBrowser(
      *space->host);
}

Browser *
TangentWorkspaceService::SpaceHostBrowser(const std::string &space_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const SpaceRecord *space = coordinator_->state().FindSpace(SpaceId(space_id));
  if (!space || !space->host) {
    return nullptr;
  }
  return TangentPresenterManager::GetInstance()->ResolveHostBrowser(
      *space->host);
}

TangentWorkspaceService::ResolvedTabTarget
TangentWorkspaceService::Resolve(const TabTarget &target) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const base::Uuid parsed = base::Uuid::ParseLowercase(target.tab_id.value());
  if (target.profile_key.value().empty() || !parsed.is_valid() ||
      parsed.AsLowercaseString() != target.tab_id.value()) {
    return {};
  }

  // Identity -> carrier through the profile-scoped registry, carrier -> host
  // through Chromium's TabModel; only the host's Tangent ROLE is checked here.
  content::WebContents *contents =
      TangentTabId::FindLive(target.profile_key.value(), parsed);
  tabs::TabInterface *tab =
      IsPresentableContents(contents)
          ? tabs::TabInterface::MaybeGetFromContents(contents)
          : nullptr;
  BrowserWindowInterface *window =
      tab ? tab->GetBrowserWindowInterface() : nullptr;
  Browser *host = window ? tangent::BrowserForInterface(window) : nullptr;
  // A tab lives until its host's close is committed: while beforeunload runs
  // (quit shows a hidden host's tab for it) a cancel keeps it.
  if (!host || IsCloseCommitted(host) ||
      ProfileRuntimeKey(host->GetProfile()) != target.profile_key.value()) {
    return {};
  }
  if (host == TangentPresenterManager::GetInstance()
                  ->GetFavoritesBrowserForProfileKey(
                      target.profile_key.value())) {
    return {.host = host, .contents = contents, .is_favorite = true};
  }
  for (const auto &[space_id, space_host] : LiveSpaceHosts()) {
    if (space_host == host) {
      return {.host = host,
              .contents = contents,
              .space_id = SpaceId(space_id),
              .is_favorite = false};
    }
  }
  // A Peek, popup, or app window: not a workspace host.
  return {};
}

TangentWorkspaceService::ResolvedSavedTarget
TangentWorkspaceService::Resolve(const SavedTarget &target) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(target.space_id.value());
  const base::Uuid saved_id =
      base::Uuid::ParseLowercase(target.saved_id.value());
  const SpaceRecord *space = coordinator_->state().FindSpace(target.space_id);
  if (target.profile_key.value().empty() || !space_id.is_valid() ||
      space_id.AsLowercaseString() != target.space_id.value() ||
      !saved_id.is_valid() ||
      saved_id.AsLowercaseString() != target.saved_id.value() || !space ||
      space->profile_key != target.profile_key) {
    return {};
  }
  Profile *profile = LoadedProfileForKey(target.profile_key.value());
  if (!profile || ProfileRuntimeKey(profile) != target.profile_key.value()) {
    return {};
  }
  TangentSavedTabBridge *bridge = TangentSavedTabBridge::GetForProfile(profile);
  const bookmarks::BookmarkNode *node =
      bridge && bridge->ready()
          ? bridge->ResolveNodeForCommand(space_id, saved_id)
          : nullptr;
  return node ? ResolvedSavedTarget{.profile = profile,
                                    .bridge = bridge,
                                    .node = node}
              : ResolvedSavedTarget{};
}

std::string
TangentWorkspaceService::DisplayedTabId(const std::string &viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ViewportRecord *viewport =
      coordinator_->state().FindViewport(ViewportId(viewport_id));
  // The ACTIVE displayed tab (a split's active pane — commands, dialogs, and
  // focus target the active pane).
  const DisplayedTab *displayed =
      viewport ? viewport->active_displayed_tab() : nullptr;
  return displayed ? displayed->tab_id.value() : std::string();
}

bool TangentWorkspaceService::DisplayedTabIsFavorite(
    const std::string &viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ViewportRecord *viewport =
      coordinator_->state().FindViewport(ViewportId(viewport_id));
  const DisplayedTab *displayed =
      viewport ? viewport->active_displayed_tab() : nullptr;
  return displayed && displayed->is_favorite;
}

Browser *TangentWorkspaceService::FavoritesHostBrowser(
    const std::string &viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const SpaceRecord *space =
      coordinator_->state().CommittedSpace(ViewportId(viewport_id));
  if (!space) {
    return nullptr;
  }
  return TangentPresenterManager::GetInstance()
      ->GetFavoritesBrowserForProfileKey(space->profile_key.value());
}

content::WebContents *TangentWorkspaceService::DisplayedContents(
    const std::string &viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ViewportRecord *viewport =
      coordinator_->state().FindViewport(ViewportId(viewport_id));
  if (!viewport) {
    return nullptr;
  }
  // Contents resolution keys on the ACTIVE displayed tab (a split's active pane
  // — commands, dialogs, and focus target the active pane).
  const DisplayedTab *displayed = viewport->active_displayed_tab();
  if (displayed && displayed->is_favorite) {
    // Favorite display: the instance lives in the profile's favorites host; the
    // committed space may legitimately be hostless. Fails closed like the
    // space-host path when the instance vanished (until the pending refresh
    // re-resolves).
    return ResolveTabInHost(FavoritesHostBrowser(viewport_id),
                            displayed->tab_id);
  }
  Browser *host = CommittedSpaceBrowser(viewport_id);
  if (!host) {
    return nullptr;
  }
  // Landing is a presentation fact (every presentable tab claimed, a
  // degraded attachment, or "active in another window"): the viewport
  // presents nothing. The host's active tab is never inferred for it -- under
  // a claim transfer that tab is the one ANOTHER viewport now presents.
  // A recorded-but-vanished displayed tab likewise fails closed until the
  // pending RefreshPresentation re-resolves it.
  return displayed ? ResolveTabInHost(host, displayed->tab_id) : nullptr;
}

std::optional<std::array<content::WebContents *, 2>>
TangentWorkspaceService::DisplayedSplitContents(
    const std::string &viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ViewportRecord *viewport =
      coordinator_->state().FindViewport(ViewportId(viewport_id));
  const DisplayedSplit *split =
      viewport && viewport->displayed
          ? std::get_if<DisplayedSplit>(&*viewport->displayed)
          : nullptr;
  if (!split) {
    return std::nullopt;
  }
  Browser *space_host = CommittedSpaceBrowser(viewport_id);
  Browser *favorites_host = FavoritesHostBrowser(viewport_id);
  std::array<content::WebContents *, 2> contents;
  for (size_t pane = 0; pane < contents.size(); ++pane) {
    const DisplayedTab &displayed = split->panes[pane];
    contents[pane] = ResolveTabInHost(
        displayed.is_favorite ? favorites_host : space_host, displayed.tab_id);
    if (!contents[pane]) {
      return std::nullopt;
    }
  }
  return contents;
}

bool TangentWorkspaceService::IsTabDisplayedInAnyViewport(
    content::WebContents *contents) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const base::Uuid *uuid = contents ? TangentTabId::Get(contents) : nullptr;
  if (!uuid) {
    return false;
  }
  const ProfileKey profile_key(ProfileRuntimeKey(
      Profile::FromBrowserContext(contents->GetBrowserContext())));
  const TabId tab_id(uuid->AsLowercaseString());
  const workspace::WorkspaceState &state = coordinator_->state();
  return state.DisplayingViewport(profile_key, tab_id) ||
         state.IsPeekTab(profile_key, tab_id);
}

std::string
TangentWorkspaceService::DisplayingViewportId(const std::string &profile_key,
                                              const std::string &tab_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ViewportRecord *viewport = coordinator_->state().DisplayingViewport(
      ProfileKey(profile_key), TabId(tab_id));
  return viewport ? viewport->id.value() : std::string();
}

void TangentWorkspaceService::OpenPeek(
    workspace::PeekOpenIntent intent,
    workspace::WorkspaceCoordinator::PeekOpenCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->OpenPeek(std::move(intent), std::move(callback));
}

bool TangentWorkspaceService::TryOpenPeekNow(workspace::PeekOpenIntent intent) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return coordinator_->TryOpenPeekNow(std::move(intent));
}

void TangentWorkspaceService::NavigatePeek(
    workspace::PeekNavigationRequest request) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->NavigatePeek(std::move(request));
}

void TangentWorkspaceService::OpenFavoriteFallthroughTab(
    const workspace::ViewportId &viewport_id, const GURL &destination,
    bool foreground) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->OpenFavoriteFallthroughTab(viewport_id, destination,
                                           foreground);
}

void TangentWorkspaceService::CompletePeekOpening(
    workspace::PeekTarget target, PeekResponseDecision decision) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->CompletePeekOpening(std::move(target), decision);
}

void TangentWorkspaceService::DismissPeek(
    workspace::PeekCommandTarget target,
    workspace::WorkspaceCoordinator::PeekCommandCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->DismissPeek(std::move(target), std::move(callback));
}

void TangentWorkspaceService::PromotePeek(
    workspace::PeekCommandTarget target,
    workspace::WorkspaceCoordinator::PeekCommandCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->PromotePeek(std::move(target), std::move(callback));
}

void TangentWorkspaceService::PromotePeekToSplit(
    workspace::PeekCommandTarget target, workspace::TabTarget partner,
    workspace::WorkspaceCoordinator::PeekCommandCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->PromotePeekToSplit(std::move(target), std::move(partner),
                                   std::move(callback));
}

void TangentWorkspaceService::OnPeekResourceLost(workspace::PeekTarget target) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->OnPeekResourceLost(std::move(target));
}

void TangentWorkspaceService::RetirePeeksForProfile(
    const std::string &profile_key) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (profile_key.empty()) {
    return;
  }
  coordinator_->RetirePeeksForProfile(workspace::ProfileKey(profile_key));
  // The profile's spare kPeek host is physical only (no record anywhere);
  // close it with the profile's Peeks.
  TangentPresenterManager::GetInstance()->DropSparePeekHost(profile_key);
}

const workspace::WorkspaceState &TangentWorkspaceService::state() const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return coordinator_->state();
}

std::vector<std::pair<std::string, Browser *>>
TangentWorkspaceService::LiveSpaceHosts() const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  std::vector<std::pair<std::string, Browser *>> result;
  TangentPresenterManager *hosts = TangentPresenterManager::GetInstance();
  // Live until the close is committed, as in Resolve.
  const auto is_live = [](Browser *host) {
    return host && !IsCloseCommitted(host);
  };
  // The fully hydrated runtime catalog. SpaceRecord::host is the only
  // binding fact; the presenter is consulted solely to resolve that handle.
  const WorkspaceSnapshot snapshot = coordinator_->state().Snapshot();
  for (const SpaceRecord &space : snapshot.spaces) {
    Browser *host =
        space.host ? hosts->ResolveHostBrowser(*space.host) : nullptr;
    if (is_live(host)) {
      result.emplace_back(space.id.value(), host);
    }
  }
  return result;
}

} // namespace tangent
