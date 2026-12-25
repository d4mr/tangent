// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/extension_api_adapter.h"

#include <algorithm>
#include <optional>
#include <set>
#include <utility>
#include <vector>

#include "base/check.h"
#include "base/functional/bind.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/ref_counted.h"
#include "base/no_destructor.h"
#include "base/task/sequenced_task_runner.h"
#include "base/uuid.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/extensions/browser_extension_window_controller.h"
#include "chrome/browser/extensions/extension_tab_util.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/tab_list/tab_list_interface.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model_observer.h"
#include "chrome/common/extensions/api/tabs.h"
#include "chrome/common/extensions/api/windows.h"
#include "components/sessions/core/session_id.h"
#include "components/split_tabs/split_tab_id.h"
#include "components/tab_groups/tab_group_id.h"
#include "components/tabs/public/tab_interface.h"
#include "components/sessions/content/session_tab_helper.h"
#include "content/public/browser/web_contents.h"
#include "extensions/browser/event_router.h"
#include "extensions/browser/extension_function.h"
#include "extensions/common/constants.h"
#include "extensions/common/event_args.h"
#include "tangent/browser/extensions/extension_refusal.h"
#include "tangent/browser/extensions/extension_topology.h"
#include "tangent/browser/extensions/space_proxy_metadata_cache.h"
#include "tangent/browser/extensions/tangent_extension_functions.h"
#include "tangent/browser/extensions/tangent_tab_list_gateway.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "ui/base/base_window.h"
#include "ui/gfx/geometry/rect.h"

namespace tangent {
namespace {

using extensions::BrowserExtensionWindowController;
using extensions::ExtensionTabUtil;
using extensions::WindowController;

bool WillDispatchTabValue(
    base::WeakPtr<content::WebContents> weak_contents,
    bool created,
    std::set<std::string> changed_properties,
    content::BrowserContext* browser_context,
    extensions::mojom::ContextType target_context,
    const extensions::Extension* extension,
    const base::DictValue* listener_filter,
    std::optional<base::ListValue>& event_args_out,
    extensions::mojom::EventFilteringInfoPtr& event_filtering_info_out,
    bool* dispatch_separate_event_out) {
  content::WebContents* contents = weak_contents.get();
  if (!contents) {
    return false;
  }
  ExtensionTabUtil::ScrubTabBehavior scrub =
      ExtensionTabUtil::GetScrubTabBehavior(extension, target_context,
                                            contents);
  extensions::api::tabs::Tab tab =
      ExtensionTabUtil::CreateTabObject(contents, scrub, extension);
  event_args_out.emplace();
  if (created) {
    event_args_out->Append(tab.ToValue());
    return true;
  }
  base::DictValue tab_value = tab.ToValue();
  base::DictValue changes;
  for (const std::string& property : changed_properties) {
    if (const base::Value* value = tab_value.Find(property)) {
      changes.Set(property, value->Clone());
    }
  }
  event_args_out->Append(tab.id.value_or(-1));
  event_args_out->Append(std::move(changes));
  event_args_out->Append(std::move(tab_value));
  return true;
}

void Broadcast(Profile* profile,
               extensions::events::HistogramValue histogram,
               const std::string& name,
               base::ListValue args,
               extensions::Event::WillDispatchCallback will_dispatch = {}) {
  extensions::EventRouter* router = extensions::EventRouter::Get(profile);
  if (!router) {
    return;
  }
  auto event = std::make_unique<extensions::Event>(
      histogram, name, base::MakeRefCounted<extensions::EventArgs>(std::move(args)),
      profile);
  event->user_gesture = extensions::EventRouter::UserGestureState::kNotEnabled;
  event->will_dispatch_callback = std::move(will_dispatch);
  router->BroadcastEvent(std::move(event));
}

void BroadcastTabValue(Profile* profile,
                       extensions::events::HistogramValue histogram,
                       const std::string& name,
                       content::WebContents* contents,
                       bool created,
                       std::set<std::string> changed_properties = {}) {
  if (contents) {
    Broadcast(profile, histogram, name, base::ListValue(),
              base::BindRepeating(&WillDispatchTabValue, contents->GetWeakPtr(),
                                  created, std::move(changed_properties)));
  }
}

void DispatchTopologyEvents(ExtensionTopology::EventBatch batch) {
  for (const ExtensionTopologyEvent& event : batch) {
    Profile* profile = event.tab      ? event.tab->profile.get()
                       : event.window ? event.window->profile.get()
                                      : nullptr;
    if (!profile) {
      continue;
    }
    base::ListValue args;
    switch (event.kind) {
      case ExtensionTopologyEvent::Kind::kWindowCreated:
        args.Append(TangentExtensionApi::CreateWindowValue(
            event.window->id.value(), nullptr,
            WindowController::kDontPopulateTabs,
            extensions::mojom::ContextType::kUnspecified));
        Broadcast(profile, extensions::events::WINDOWS_ON_CREATED,
                  extensions::api::windows::OnCreated::kEventName,
                  std::move(args));
        break;
      case ExtensionTopologyEvent::Kind::kWindowRemoved:
        args.Append(event.window->id.value());
        Broadcast(profile, extensions::events::WINDOWS_ON_REMOVED,
                  extensions::api::windows::OnRemoved::kEventName,
                  std::move(args));
        break;
      case ExtensionTopologyEvent::Kind::kWindowPresentationChanged:
        if (std::ranges::find(event.window_changes,
                              LogicalWindowChange::kFocused) !=
            event.window_changes.end()) {
          args.Append(event.window->focused ? event.window->id.value()
                                            : extension_misc::kUnknownWindowId);
          Broadcast(profile, extensions::events::WINDOWS_ON_FOCUS_CHANGED,
                    extensions::api::windows::OnFocusChanged::kEventName,
                    std::move(args));
        }
        break;
      case ExtensionTopologyEvent::Kind::kTabCreated:
        BroadcastTabValue(profile, extensions::events::TABS_ON_CREATED,
                          extensions::api::tabs::OnCreated::kEventName,
                          event.tab->contents.get(), /*created=*/true);
        break;
      case ExtensionTopologyEvent::Kind::kTabRemoved: {
        args.Append(event.tab->extension_tab_id.value());
        base::DictValue remove_info;
        remove_info.Set("windowId", event.tab->window_id.value());
        remove_info.Set("isWindowClosing", event.window_closing);
        args.Append(std::move(remove_info));
        Broadcast(profile, extensions::events::TABS_ON_REMOVED,
                  extensions::api::tabs::OnRemoved::kEventName,
                  std::move(args));
        break;
      }
      case ExtensionTopologyEvent::Kind::kTabDetached: {
        args.Append(event.tab->extension_tab_id.value());
        base::DictValue detach_info;
        detach_info.Set("oldWindowId", event.previous_window_id->value());
        detach_info.Set("oldPosition", static_cast<int>(*event.previous_index));
        args.Append(std::move(detach_info));
        Broadcast(profile, extensions::events::TABS_ON_DETACHED,
                  extensions::api::tabs::OnDetached::kEventName,
                  std::move(args));
        break;
      }
      case ExtensionTopologyEvent::Kind::kTabAttached: {
        args.Append(event.tab->extension_tab_id.value());
        base::DictValue attach_info;
        attach_info.Set("newWindowId", event.tab->window_id.value());
        attach_info.Set("newPosition", static_cast<int>(event.tab->index));
        args.Append(std::move(attach_info));
        Broadcast(profile, extensions::events::TABS_ON_ATTACHED,
                  extensions::api::tabs::OnAttached::kEventName,
                  std::move(args));
        break;
      }
      case ExtensionTopologyEvent::Kind::kTabMoved: {
        args.Append(event.tab->extension_tab_id.value());
        base::DictValue move_info;
        move_info.Set("windowId", event.tab->window_id.value());
        move_info.Set("fromIndex", static_cast<int>(*event.previous_index));
        move_info.Set("toIndex", static_cast<int>(event.tab->index));
        args.Append(std::move(move_info));
        Broadcast(profile, extensions::events::TABS_ON_MOVED,
                  extensions::api::tabs::OnMoved::kEventName, std::move(args));
        break;
      }
      case ExtensionTopologyEvent::Kind::kTabActivated: {
        base::DictValue active_info;
        active_info.Set("windowId", event.tab->window_id.value());
        active_info.Set("tabId", event.tab->extension_tab_id.value());
        args.Append(std::move(active_info));
        Broadcast(profile, extensions::events::TABS_ON_ACTIVATED,
                  extensions::api::tabs::OnActivated::kEventName,
                  std::move(args));
        break;
      }
      case ExtensionTopologyEvent::Kind::kTabUpdated: {
        if (std::ranges::find(event.tab_changes,
                              LogicalTabChange::kHighlighted) !=
            event.tab_changes.end()) {
          extensions::api::tabs::OnHighlighted::HighlightInfo info;
          info.window_id = event.tab->window_id.value();
          for (const LogicalTabSnapshot& tab :
               ExtensionTopology::GetInstance()->TabsForWindow(
                   event.tab->window_id)) {
            if (tab.highlighted) {
              info.tab_ids.push_back(tab.extension_tab_id.value());
            }
          }
          Broadcast(profile, extensions::events::TABS_ON_HIGHLIGHTED,
                    extensions::api::tabs::OnHighlighted::kEventName,
                    extensions::api::tabs::OnHighlighted::Create(info));
        }
        constexpr std::pair<LogicalTabChange, const char*> kProperties[] = {
            {LogicalTabChange::kPinned, "pinned"},
            {LogicalTabChange::kGroup, "groupId"},
            {LogicalTabChange::kSplit, "splitViewId"},
            {LogicalTabChange::kOpener, "openerTabId"}};
        std::set<std::string> changed;
        for (const auto& [change, property] : kProperties) {
          if (std::ranges::find(event.tab_changes, change) !=
              event.tab_changes.end()) {
            changed.insert(property);
          }
        }
        if (!changed.empty()) {
          BroadcastTabValue(profile, extensions::events::TABS_ON_UPDATED,
                            extensions::api::tabs::OnUpdated::kEventName,
                            event.tab->contents.get(), /*created=*/false,
                            std::move(changed));
        }
        break;
      }
    }
  }
}

bool IsViewportId(const std::string& value) {
  return base::Uuid::ParseLowercase(value).is_valid();
}

std::optional<SpaceUuid> ParseSpaceId(const std::string& value) {
  base::Uuid uuid = base::Uuid::ParseLowercase(value);
  return uuid.is_valid() ? std::make_optional(SpaceUuid(uuid)) : std::nullopt;
}

std::optional<int32_t> GroupId(tabs::TabInterface* tab) {
  if (!tab || !tab->GetGroup()) {
    return std::nullopt;
  }
  return ExtensionTabUtil::GetGroupId(*tab->GetGroup());
}

std::optional<int32_t> SplitId(tabs::TabInterface* tab) {
  if (!tab || !tab->GetSplit()) {
    return std::nullopt;
  }
  return ExtensionTabUtil::GetSplitId(*tab->GetSplit());
}

// Viewports currently tearing down (~TangentBrowserView calls UnmountViewport
// BEFORE its DisplayContext entry and workspace record unwind). Excluded from
// every committed-viewport derivation so the unmount emit already projects
// the world without the closing viewport.
std::set<std::string>& UnmountingViewports() {
  static base::NoDestructor<std::set<std::string>> viewports;
  return *viewports;
}

bool IsUnmountingViewport(const std::string& viewport_id) {
  return UnmountingViewports().contains(viewport_id);
}

// The space's live host, or null. Space windows derive from
// TangentWorkspaceService::LiveSpaceHosts() — the same enumeration the
// projection source uses, so lookup and enumeration cannot disagree.
Browser* LiveSpaceHostById(const std::string& space_id) {
  for (const auto& [id, host] :
       TangentWorkspaceService::GetInstance()->LiveSpaceHosts()) {
    if (id == space_id) {
      return host;
    }
  }
  return nullptr;
}

Profile* LoadedProfileForKey(const std::string& profile_key);

// The viewports committed to `space_id`, workspace-focused first, then most
// recently focused. WorkspaceState is the only focus writer/read source;
// DisplayContext focus/rank are projections, never direct IsActive() reads.
// This is the physical-proxy order and the tiebreak for the appended displayed
// favorite.
std::vector<DisplayContext> CommittedContextsForSpace(
    const std::string& space_id) {
  TangentWorkspaceService* workspace = TangentWorkspaceService::GetInstance();
  std::vector<DisplayContext> result;
  if (space_id.empty()) {
    return result;
  }
  for (const DisplayContext& context :
       DisplayContextRegistry::GetInstance()->AllByFocusRecency()) {
    if (IsUnmountingViewport(context.viewport_id)) {
      continue;
    }
    if (workspace->CommittedSpaceId(context.viewport_id) != space_id) {
      continue;
    }
    result.push_back(context);
  }
  return result;
}

// The production ProjectionSource (window = Space): every catalog space is one
// logical window under the space's profile, including an empty row whose first
// host has not been materialized. Nothing here is stored; every call re-derives
// from the authorities.
class ProductionProjectionSource final
    : public ExtensionTopology::ProjectionSource {
 public:
  std::vector<SpaceUuid> Spaces() override {
    std::vector<SpaceUuid> result;
    for (const workspace::SpaceRecord& record :
         TangentWorkspaceService::GetInstance()->CatalogSnapshot().spaces) {
      if (std::optional<SpaceUuid> space = ParseSpaceId(record.id.value())) {
        result.push_back(*space);
      }
    }
    return result;
  }

  std::optional<ExtensionTopology::DerivedWindowState> Derive(
      const SpaceUuid& space_id) override {
    const std::string space = space_id.value().AsLowercaseString();
    TangentWorkspaceService* workspace = TangentWorkspaceService::GetInstance();
    const std::optional<workspace::SpaceRecord> record =
        workspace->FindSpace(space);
    if (!record) {
      return std::nullopt;
    }
    // LiveSpaceHosts is poison-checked. A hostless catalog row still derives
    // an empty logical window from its bound profile.
    Browser* host = LiveSpaceHostById(space);
    Profile* profile = host ? host->GetProfile()
                            : LoadedProfileForKey(record->profile_key.value());
    if (!profile) {
      return std::nullopt;
    }

    ExtensionTopology::DerivedWindowState state;
    state.profile = profile;
    // The committed viewports, focused-most first. `focused` = true iff any
    // viewport committed to the space is workspace-focused; at most one
    // logical window is focused process-wide (viewport commitment and
    // workspace focus are each single-valued).
    const std::vector<DisplayContext> committed =
        CommittedContextsForSpace(space);
    state.focused = !committed.empty() && committed.front().focused;

    if (host) {
      TabStripModel* model = host->tab_strip_model();
      // window.active is the HOST's active tab (window = Space): activation
      // follows the focused viewport, and two viewports committed to one space
      // share ONE logical window with ONE active tab. There is no per-viewport
      // active override.
      const int active_index = model->active_index();
      if (active_index != TabStripModel::kNoTab) {
        state.active_index = static_cast<size_t>(active_index);
      }
      state.tabs.reserve(static_cast<size_t>(model->count()) + 1);
      for (int i = 0; i < model->count(); ++i) {
        ExtensionTopology::DerivedTabFacts facts;
        facts.contents = model->GetWebContentsAt(i);
        tabs::TabInterface* tab = model->GetTabAtIndex(i);
        facts.pinned = model->IsTabPinned(i);
        facts.highlighted = model->IsTabSelected(i);
        facts.group_id = GroupId(tab);
        facts.split_id = SplitId(tab);
        if (tabs::TabInterface* opener = model->GetOpenerOfTabAt(i)) {
          facts.opener_contents = opener->GetContents();
        }
        state.tabs.push_back(std::move(facts));
      }
    }
    // Displayed FAVORITE instance (docs/extension-model.md): while any viewport
    // committed to this space displays a favorite, the space's logical window
    // is the host's tabs PLUS that one instance — appended LAST, active = it.
    // With several committed viewports the focused-most one displaying a
    // favorite wins (claim exclusivity means a given instance is displayed by
    // at most one viewport anyway). The favorites host itself is never a
    // physical or logical extension window and its undisplayed tabs are not
    // projected anywhere.
    for (const DisplayContext& context : committed) {
      if (!workspace->DisplayedTabIsFavorite(context.viewport_id)) {
        continue;
      }
      const std::string displayed_tab_id =
          workspace->DisplayedTabId(context.viewport_id);
      Browser* favorites_host =
          workspace->FavoritesHostBrowser(context.viewport_id);
      TabStripModel* favorites_model = IsLiveBrowser(favorites_host)
                                           ? favorites_host->tab_strip_model()
                                           : nullptr;
      content::WebContents* instance =
          favorites_model ? TangentTabId::FindInModel(
                                favorites_model,
                                base::Uuid::ParseLowercase(displayed_tab_id))
                          : nullptr;
      if (!instance) {
        continue;
      }
      const int favorites_index =
          favorites_model->GetIndexOfWebContents(instance);
      ExtensionTopology::DerivedTabFacts facts;
      facts.contents = instance;
      facts.is_favorite = true;
      if (favorites_index != TabStripModel::kNoTab) {
        if (tabs::TabInterface* opener =
                favorites_model->GetOpenerOfTabAt(favorites_index)) {
          facts.opener_contents = opener->GetContents();
        }
      }
      state.active_index = state.tabs.size();
      state.tabs.push_back(std::move(facts));
      break;
    }
    return state;
  }

  std::optional<SpaceUuid> HostSpaceOf(
      content::WebContents* contents) override {
    tabs::TabInterface* tab =
        tabs::TabInterface::MaybeGetFromContents(contents);
    BrowserWindowInterface* owner =
        tab ? tab->GetBrowserWindowInterface() : nullptr;
    const InternalBrowserInfo* info =
        owner ? GetInternalBrowserInfo(owner->GetSessionID().id()) : nullptr;
    if (!info || info->role != InternalBrowserRole::kSpace) {
      return std::nullopt;
    }
    // Only the catalog knows a space's live host: a closing or replaced one
    // keeps its role. A tab names its next host before it is in the strip.
    Browser* host = TangentWorkspaceService::GetInstance()->SpaceHostBrowser(
        info->space_id);
    if (host != tangent::BrowserForInterface(owner) ||
        host->tab_strip_model()->GetIndexOfWebContents(contents) ==
            TabStripModel::kNoTab) {
      return std::nullopt;
    }
    return ParseSpaceId(info->space_id);
  }
};

// Observes every live space host's TabStripModel and turns each committed
// authoritative mutation into one derived-projection diff batch. The
// observed set is reconciled at the presentation-commit seam
// (TangentExtensionApi::Present / UnmountViewport).
class CommittedHostObserver final : public TabStripModelObserver {
 public:
  static CommittedHostObserver* GetInstance() {
    static base::NoDestructor<CommittedHostObserver> observer;
    return observer.get();
  }

  void Reconcile() {
    std::set<raw_ptr<TabStripModel>> desired;
    TangentWorkspaceService* workspace = TangentWorkspaceService::GetInstance();
    // EVERY live space host (window = Space): inactive spaces are real
    // logical windows, so their model mutations (e.g. a background-space
    // tabs.create) must drive projection diffs too.
    for (const auto& [space_id, host] : workspace->LiveSpaceHosts()) {
      desired.insert(host->tab_strip_model());
    }
    for (const DisplayContext& context :
         DisplayContextRegistry::GetInstance()->All()) {
      if (IsUnmountingViewport(context.viewport_id)) {
        continue;
      }
      // The committed profiles' FAVORITES hosts: a space's logical window
      // appends the displayed favorite instance, so that instance's strip
      // mutations must also drive projection diffs.
      Browser* favorites_host =
          workspace->FavoritesHostBrowser(context.viewport_id);
      if (IsLiveBrowser(favorites_host)) {
        desired.insert(favorites_host->tab_strip_model());
      }
    }
    for (auto it = observed_.begin(); it != observed_.end();) {
      if (!desired.contains(*it)) {
        (*it)->RemoveObserver(this);
        it = observed_.erase(it);
      } else {
        ++it;
      }
    }
    for (TabStripModel* model : desired) {
      if (observed_.insert(model).second) {
        model->AddObserver(this);
      }
    }
  }

  // TabStripModelObserver:
  void OnTabStripModelChanged(
      TabStripModel* tab_strip_model,
      const TabStripModelChange& change,
      const TabStripSelectionChange& selection) override {
    ExtensionTopology::GetInstance()->EmitDiffs();
  }
  void OnTabPinnedStateChanged(tabs::TabHandle tab) override {
    ExtensionTopology::GetInstance()->EmitDiffs();
  }
  void TabGroupedStateChanged(TabStripModel* tab_strip_model,
                              std::optional<tab_groups::TabGroupId> old_group,
                              std::optional<tab_groups::TabGroupId> new_group,
                              tabs::TabHandle tab) override {
    ExtensionTopology::GetInstance()->EmitDiffs();
  }
  void OnSplitTabChanged(const SplitTabChange& change) override {
    ExtensionTopology::GetInstance()->EmitDiffs();
  }
  void OnTabStripModelDestroyed(TabStripModel* tab_strip_model) override {
    // The host's tabs were already closed (and diffed) before its model
    // destruction; only drop the observation here. Deriving mid-Browser-
    // teardown is deliberately avoided.
    observed_.erase(tab_strip_model);
  }

 private:
  friend class base::NoDestructor<CommittedHostObserver>;
  CommittedHostObserver() = default;

  std::set<raw_ptr<TabStripModel>> observed_;
};

void EnsureEventBridgeInstalled() {
  static bool installed = false;
  if (installed) {
    return;
  }
  installed = true;
  // Functions a test creates directly never pass through the registration
  // that installs the seam in production.
  InstallTangentExtensionFunctions();
  static base::NoDestructor<ProductionProjectionSource> source;
  ExtensionTopology* topology = ExtensionTopology::GetInstance();
  topology->SetProjectionSource(source.get());
  topology->SetEventSink(base::BindRepeating(&DispatchTopologyEvents));
}

bool ProfileMatches(Profile* requested,
                    Profile* candidate,
                    bool include_incognito) {
  if (!requested || !candidate) {
    return false;
  }
  if (requested == candidate) {
    return true;
  }
  return include_incognito && requested->IsSameOrParent(candidate);
}

Profile* LoadedProfileForKey(const std::string& profile_key) {
  ProfileManager* manager =
      g_browser_process ? g_browser_process->profile_manager() : nullptr;
  if (!manager) {
    return nullptr;
  }
  for (Profile* profile : manager->GetLoadedProfiles()) {
    if (ProfileOwnsRuntimeKey(profile, profile_key)) {
      return profile;
    }
    if (profile && profile->HasPrimaryOTRProfile()) {
      Profile* otr = profile->GetPrimaryOTRProfile(/*create_if_needed=*/false);
      if (ProfileOwnsRuntimeKey(otr, profile_key)) {
        return otr;
      }
    }
  }
  return nullptr;
}

WindowController* ControllerForContents(content::WebContents* contents,
                                        int* physical_index) {
  if (!contents) {
    return nullptr;
  }
  tabs::TabInterface* tab = tabs::TabInterface::MaybeGetFromContents(contents);
  BrowserWindowInterface* browser =
      tab ? tab->GetBrowserWindowInterface() : nullptr;
  TabListInterface* tab_list =
      browser ? TabListInterface::From(browser) : nullptr;
  if (!tab || !browser || !tab_list || browser->IsDeleteScheduled()) {
    return nullptr;
  }
  if (physical_index) {
    *physical_index = tab_list->GetIndexOfTab(tab->GetHandle());
    if (*physical_index < 0) {
      return nullptr;
    }
  }
  return BrowserExtensionWindowController::From(browser);
}

// The model of the live space host holding `contents`, when that host is
// space `space_id`'s; null otherwise.
TabStripModel* SpaceHostModelOf(content::WebContents* contents,
                                const std::string& space_id) {
  tabs::TabInterface* tab = tabs::TabInterface::MaybeGetFromContents(contents);
  BrowserWindowInterface* owner =
      tab ? tab->GetBrowserWindowInterface() : nullptr;
  Browser* browser = owner ? tangent::BrowserForInterface(owner) : nullptr;
  const InternalBrowserInfo* info =
      owner ? GetInternalBrowserInfo(owner->GetSessionID().id()) : nullptr;
  if (!browser || owner->IsDeleteScheduled() || !info ||
      info->role != InternalBrowserRole::kSpace || info->space_id != space_id) {
    return nullptr;
  }
  return browser->tab_strip_model();
}

// windows.getCurrent/getLastFocused (window = Space): the workspace-focused
// viewport whose COMMITTED SPACE matches the requesting profile answers with
// that space's logical window. A profile whose spaces are all background
// (no committed viewport) has no current window and falls through to the
// stock path — its space windows remain enumerable via getAll.
std::optional<LogicalWindowSnapshot> CurrentWindowSnapshot(
    Profile* profile,
    bool include_incognito) {
  EnsureEventBridgeInstalled();
  ExtensionTopology* topology = ExtensionTopology::GetInstance();
  TangentWorkspaceService* workspace = TangentWorkspaceService::GetInstance();
  std::vector<DisplayContext> contexts =
      DisplayContextRegistry::GetInstance()->AllByFocusRecency();
  for (const DisplayContext& context : contexts) {
    if (IsUnmountingViewport(context.viewport_id)) {
      continue;
    }
    const bool profile_matches =
        context.profile
            ? ProfileMatches(profile, context.profile, include_incognito)
            : profile &&
                  ProfileOwnsRuntimeKey(profile, context.profile_key);
    if (!profile_matches) {
      continue;
    }
    std::optional<SpaceUuid> space =
        ParseSpaceId(workspace->CommittedSpaceId(context.viewport_id));
    if (!space) {
      continue;
    }
    Profile* logical_profile =
        context.profile ? context.profile.get() : profile;
    if (auto window =
            topology->WindowForSpaceAndProfile(*space, logical_profile)) {
      return window;
    }
  }
  return std::nullopt;
}

// Logical window `window_id`, when `profile` may see it.
std::optional<LogicalWindowSnapshot> VisibleWindow(Profile* profile,
                                                   int window_id,
                                                   bool include_incognito) {
  std::optional<LogicalWindowSnapshot> window =
      ExtensionTopology::GetInstance()->WindowById(LogicalWindowId(window_id));
  if (window &&
      !ProfileMatches(profile, window->profile.get(), include_incognito)) {
    return std::nullopt;
  }
  return window;
}

// The mutation executor for a space logical window is the space's live host
// (one TabStripModel <-> one logical window): tabs.create({windowId}) creates
// in that space's host — committed by a viewport or not — window-scoped tab
// operations command that model, and cross-window tabs.move is the explicit
// host-to-host TabModel move (the stock path resolves both windows through
// here; cross-profile fails in windows_util's profile check). Hostless space
// windows fail closed. windows_util's type-filter rule (CanOperateOnWindow):
// kNoWindowFilter, the filter of every call that names no windowTypes, admits
// every type. MatchesFilter alone would refuse it, and with it windows.get(id)
// for a background space and every current-window read that names no
// windowTypes.
bool PassesTypeFilter(const WindowController& controller,
                      WindowController::TypeFilter filter) {
  return filter == WindowController::kNoWindowFilter ||
         controller.MatchesFilter(filter);
}

WindowController* ControllerForWindow(const LogicalWindowSnapshot& window) {
  Browser* host =
      LiveSpaceHostById(window.space_id.value().AsLowercaseString());
  if (!host || host->GetProfile() != window.profile.get()) {
    return nullptr;
  }
  return BrowserExtensionWindowController::From(host);
}

// The PHYSICAL PROXY: window bounds/state answer through the workspace-focused
// viewport committed to the space. Null when no viewport commits the space —
// the caller then reports the cached last-proxy bounds with focused=false
// (never the hidden host's geometry, and never another space's viewport).
WindowController* ProxyControllerForWindow(
    const LogicalWindowSnapshot& window) {
  for (const DisplayContext& context :
       CommittedContextsForSpace(window.space_id.value().AsLowercaseString())) {
    if (context.viewport_browser) {
      return BrowserExtensionWindowController::From(context.viewport_browser);
    }
  }
  return nullptr;
}

// True, filling `error`, when `verdict` refuses.
bool IsRefused(const TabListVerdict& verdict, std::string* error) {
  if (verdict.disposition == TabListDisposition::kRefuse && error) {
    *error = std::string(verdict.refusal);
  }
  return verdict.disposition == TabListDisposition::kRefuse;
}

SpaceProxyMetadataCache& ProxyMetadataCache() {
  static base::NoDestructor<SpaceProxyMetadataCache> cache;
  return *cache;
}

// Records `space_key`'s last proxy metadata, bounded by the catalog.
void RecordProxyMetadata(const std::string& space_key,
                         ProxyMetadata metadata) {
  std::set<std::string> live;
  for (const workspace::SpaceRecord& record :
       TangentWorkspaceService::GetInstance()->CatalogSnapshot().spaces) {
    live.insert(record.id.value());
  }
  ProxyMetadataCache().Record(space_key, std::move(metadata), live);
}

}  // namespace

ExtensionTopologyMutationBarrier::ExtensionTopologyMutationBarrier() {
  ExtensionTopology::GetInstance()->BeginEmitSuppression();
}

ExtensionTopologyMutationBarrier::~ExtensionTopologyMutationBarrier() {
  ExtensionTopology::GetInstance()->EndEmitSuppression();
}

// static
bool TangentExtensionApi::Present(const std::string& viewport_id) {
  if (!IsViewportId(viewport_id)) {
    return false;
  }
  EnsureEventBridgeInstalled();
  CommittedHostObserver::GetInstance()->Reconcile();
  ExtensionTopology::GetInstance()->EmitDiffs();
  return true;
}

// static
void TangentExtensionApi::UnmountViewport(const std::string& viewport_id) {
  if (!IsViewportId(viewport_id)) {
    return;
  }
  EnsureEventBridgeInstalled();
  // Window = Space: a closing viewport retires NO logical window — the space
  // and its host outlive every viewport. This runs from ~TangentBrowserView
  // BEFORE the viewport's DisplayContext entry and workspace record unwind, so
  // the world is re-derived with the closing viewport EXCLUDED: its focus
  // contribution and any favorite it displayed drop out in one batch, and the
  // space window survives (focused=false if this was its last OS-focused
  // viewport).
  UnmountingViewports().insert(viewport_id);
  CommittedHostObserver::GetInstance()->Reconcile();
  ExtensionTopology::GetInstance()->EmitDiffs();
  UnmountingViewports().erase(viewport_id);
}

// static
bool TangentExtensionApi::ResolveTab(int tab_id,
                                     content::BrowserContext* browser_context,
                                     bool include_incognito,
                                     WindowController** out_window,
                                     content::WebContents** out_contents,
                                     int* out_physical_index) {
  if (!browser_context) {
    return false;
  }
  EnsureEventBridgeInstalled();
  content::WebContents* contents =
      ExtensionTopology::GetInstance()->ContentsForTab(ExtensionTabId(tab_id));
  Profile* requested = Profile::FromBrowserContext(browser_context);
  if (!contents ||
      !ProfileMatches(
          requested, Profile::FromBrowserContext(contents->GetBrowserContext()),
          include_incognito)) {
    return false;
  }
  int physical_index = -1;
  WindowController* controller =
      ControllerForContents(contents, &physical_index);
  if (!controller) {
    return false;
  }
  if (out_window) {
    *out_window = controller;
  }
  if (out_contents) {
    *out_contents = contents;
  }
  if (out_physical_index) {
    *out_physical_index = physical_index;
  }
  return true;
}

// static
bool TangentExtensionApi::ShouldRejectTopologyMutation(
    int tab_id,
    content::BrowserContext* browser_context,
    bool include_incognito,
    TabListMutation mutation,
    std::string* error) {
  if (!browser_context) {
    return false;
  }
  EnsureEventBridgeInstalled();
  const std::optional<LogicalTabSnapshot> tab =
      ExtensionTopology::GetInstance()->TabByExtensionId(
          ExtensionTabId(tab_id));
  Profile* requested = Profile::FromBrowserContext(browser_context);
  if (!tab ||
      !ProfileMatches(requested, tab->profile.get(), include_incognito)) {
    return false;
  }
  const bool displayed =
      tab->profile &&
      !TangentWorkspaceService::GetInstance()
           ->DisplayingViewportId(
               ProfileRuntimeKey(tab->profile.get()),
               tab->tangent_tab_id.value().AsLowercaseString())
           .empty();
  return IsRejectedTopologyMutation(*tab, mutation, displayed, error);
}

// static
bool TangentExtensionApi::IsRejectedTopologyMutation(
    const LogicalTabSnapshot& tab,
    TabListMutation mutation,
    bool tab_is_displayed,
    std::string* error) {
  // A logical tab's physical owner is its space host, or the profile's
  // favorites host for the appended displayed favorite.
  return IsRefused(
      ClassifyTabListMutation(tab.is_favorite ? TabListOwner::kFavoritesHost
                                              : TabListOwner::kSpaceHost,
                              mutation, tab_is_displayed),
      error);
}

// static
bool TangentExtensionApi::ShouldRejectTabCreation(
    const BrowserWindowInterface& host,
    bool split,
    std::string* error) {
  return IsRefused(ClassifyTabListMutation(
                       TabListOwnerOf(host),
                       split ? TabListMutation::kCreateSplit
                             : TabListMutation::kOpenBackgroundTab,
                       /*tab_is_displayed=*/false),
                   error);
}

// static
bool TangentExtensionApi::PresentCreatedTab(content::WebContents* contents,
                                            std::string* error) {
  Profile* profile =
      contents ? Profile::FromBrowserContext(contents->GetBrowserContext())
               : nullptr;
  std::string activation_error;
  const std::optional<bool> presented = ActivateLogicalTab(
      contents, profile, /*include_incognito=*/true, &activation_error);
  if (presented && *presented) {
    return true;
  }
  if (error) {
    *error = presented && !activation_error.empty()
                 ? activation_error
                 : "Tangent could not resolve the new tab's space; no tab "
                   "was created.";
  }
  return false;
}

// static
std::optional<bool> TangentExtensionApi::MoveWithinLogicalWindow(
    int tab_id,
    content::BrowserContext* browser_context,
    bool include_incognito,
    const std::optional<int>& requested_window_id,
    int requested_index) {
  if (!browser_context) {
    return std::nullopt;
  }
  EnsureEventBridgeInstalled();
  ExtensionTopology* topology = ExtensionTopology::GetInstance();
  auto tab = topology->TabByExtensionId(ExtensionTabId(tab_id));
  if (!tab) {
    return std::nullopt;
  }
  Profile* requested = Profile::FromBrowserContext(browser_context);
  if (!ProfileMatches(requested, tab->profile.get(), include_incognito) ||
      !tab->contents) {
    return false;
  }

  tangent::LogicalWindowId destination = tab->window_id;
  if (requested_window_id) {
    const std::optional<LogicalWindowSnapshot> requested_window =
        *requested_window_id == extension_misc::kCurrentWindowId
            ? CurrentWindowSnapshot(requested, include_incognito)
            : VisibleWindow(requested, *requested_window_id,
                            include_incognito);
    if (!requested_window) {
      // The source id is already recognized as Tangent. An unavailable
      // logical destination is therefore an explicit failure, never license
      // for stock tabs.move to detach it into a physical viewport tabstrip.
      return false;
    }
    destination = requested_window->id;
  }
  if (destination != tab->window_id) {
    const std::optional<LogicalWindowSnapshot> target_window =
        VisibleWindow(requested, destination.value(), include_incognito);
    if (!target_window) {
      return false;
    }
    const std::optional<size_t> target_index =
        requested_index < 0
            ? std::nullopt
            : std::make_optional(static_cast<size_t>(requested_index));
    const std::optional<workspace::ExternalSavedRowMoveOutcome> outcome =
        TangentWorkspaceService::GetInstance()
            ->TryMoveTabBetweenSpacesSynchronously(
                tab->space_id.value().AsLowercaseString(),
                target_window->space_id.value().AsLowercaseString(),
                tab->tangent_tab_id.value().AsLowercaseString(), target_index);
    // A recognized logical tab never falls through to stock detach/insert.
    // Busy, claimed, invalid, or failed coordinator transitions return an
    // explicit API failure with the complete old state still authoritative.
    return outcome &&
           *outcome == workspace::ExternalSavedRowMoveOutcome::kCommitted;
  }

  // Command the authoritative host model only. The committed-host observer
  // derives the projection diff and emits the logical move event; there is
  // no trailing projection write.
  TabStripModel* model = SpaceHostModelOf(
      tab->contents.get(), tab->space_id.value().AsLowercaseString());
  const int from_index = model
                             ? model->GetIndexOfWebContents(tab->contents.get())
                             : TabStripModel::kNoTab;
  if (from_index == TabStripModel::kNoTab || model->empty()) {
    return false;
  }
  // A displayed favorite is a logical suffix, not a physical host member.
  // "index: -1" therefore lands immediately before that immutable suffix.
  const size_t target_index =
      requested_index < 0 ? static_cast<size_t>(model->count() - 1)
                          : std::min(static_cast<size_t>(requested_index),
                                     static_cast<size_t>(model->count() - 1));
  if (target_index == static_cast<size_t>(from_index)) {
    return true;
  }
  if (target_index >= static_cast<size_t>(model->count())) {
    return false;
  }
  return TangentWorkspaceService::GetInstance()->ReorderTab(
             workspace::TabTarget{
                 workspace::ProfileKey(ProfileRuntimeKey(tab->profile.get())),
                 workspace::TabId(
                     tab->tangent_tab_id.value().AsLowercaseString())},
             static_cast<int>(target_index)) == static_cast<int>(target_index);
}

// static
std::optional<bool> TangentExtensionApi::PreflightLogicalTabMoves(
    const std::vector<int>& tab_ids,
    content::BrowserContext* browser_context,
    bool include_incognito,
    const std::optional<int>& requested_window_id,
    std::string* error) {
  if (!browser_context || tab_ids.empty()) {
    return std::nullopt;
  }
  EnsureEventBridgeInstalled();
  ExtensionTopology* topology = ExtensionTopology::GetInstance();
  Profile* requested = Profile::FromBrowserContext(browser_context);
  std::vector<std::optional<LogicalTabSnapshot>> tabs;
  tabs.reserve(tab_ids.size());
  bool has_logical_tab = false;
  for (int tab_id : tab_ids) {
    tabs.push_back(topology->TabByExtensionId(ExtensionTabId(tab_id)));
    has_logical_tab |= tabs.back().has_value();
  }
  if (!has_logical_tab) {
    return std::nullopt;
  }
  for (const std::optional<LogicalTabSnapshot>& tab : tabs) {
    if (!tab || !tab->contents ||
        !ProfileMatches(requested, tab->profile.get(), include_incognito)) {
      if (error) {
        *error = "A Tangent tabs.move array contains an invalid tab.";
      }
      return false;
    }
    if (tab->is_favorite) {
      if (error) {
        *error =
            "Tangent favorite tabs do not support tabs.move; no tabs were "
            "modified.";
      }
      return false;
    }
    const std::optional<workspace::SpaceRecord> source_space =
        TangentWorkspaceService::GetInstance()->FindSpace(
            tab->space_id.value().AsLowercaseString());
    if (!source_space ||
        !TangentWorkspaceService::GetInstance()
             ->DisplayingViewportId(
                 source_space->profile_key.value(),
                 tab->tangent_tab_id.value().AsLowercaseString())
             .empty()) {
      if (error) {
        *error =
            "A displayed Tangent tab cannot be moved; no tabs were modified.";
      }
      return false;
    }
  }
  if (requested_window_id &&
      *requested_window_id != extension_misc::kCurrentWindowId) {
    if (!VisibleWindow(requested, *requested_window_id, include_incognito)) {
      if (error) {
        *error = "The target Tangent space is unavailable.";
      }
      return false;
    }
  }
  return true;
}

// static
std::optional<bool> TangentExtensionApi::ActivateLogicalTab(
    content::WebContents* contents,
    Profile* requested_profile,
    bool include_incognito,
    std::string* error) {
  if (!contents || !requested_profile) {
    return std::nullopt;
  }
  EnsureEventBridgeInstalled();
  const std::optional<LogicalTabSnapshot> tab =
      ExtensionTopology::GetInstance()->TabForContents(contents);
  if (!tab) {
    return std::nullopt;
  }
  if (!ProfileMatches(requested_profile, tab->profile.get(),
                      include_incognito)) {
    if (error) {
      *error = "The tab does not belong to the requesting profile.";
    }
    return false;
  }

  ExtensionTopologyMutationBarrier mutation_barrier;
  const std::string space_id = tab->space_id.value().AsLowercaseString();
  const std::vector<DisplayContext> committed =
      CommittedContextsForSpace(space_id);
  if (!committed.empty()) {
    const std::optional<workspace::TabSelectionOutcome> outcome =
        TangentWorkspaceService::GetInstance()->TrySelectTabSynchronously(
            committed.front().viewport_id,
            workspace::TabTarget{
                workspace::ProfileKey(ProfileRuntimeKey(tab->profile.get())),
                workspace::TabId(
                    tab->tangent_tab_id.value().AsLowercaseString())});
    if (outcome == workspace::TabSelectionOutcome::kSelected) {
      return true;
    }
    if (error) {
      *error = outcome ? "Tangent could not present the activated tab."
                       : "Tangent is busy changing this space.";
    }
    return false;
  }

  // An inactive space with no committed viewport has no native presentation
  // effect to transact, so its hidden host takes the activation directly,
  // through the workspace's gateway for exactly this case.
  TabStripModel* model = SpaceHostModelOf(contents, space_id);
  if (!model ||
      model->GetIndexOfWebContents(contents) == TabStripModel::kNoTab) {
    if (error) {
      *error = "Tangent could not resolve the tab's logical space.";
    }
    return false;
  }
  if (!TangentWorkspaceService::GetInstance()->ActivateTabInUnpresentedSpace(
          workspace::TabTarget{
              workspace::ProfileKey(ProfileRuntimeKey(tab->profile.get())),
              workspace::TabId(
                  tab->tangent_tab_id.value().AsLowercaseString())})) {
    if (error) {
      *error = "Tangent could not activate the tab.";
    }
    return false;
  }
  return true;
}

// static
WindowController* TangentExtensionApi::ResolveWindow(Profile* profile,
                                                     int window_id,
                                                     bool include_incognito) {
  EnsureEventBridgeInstalled();
  auto window = VisibleWindow(profile, window_id, include_incognito);
  return window ? ControllerForWindow(*window) : nullptr;
}

// static
WindowController* TangentExtensionApi::ResolveCurrentWindow(
    Profile* profile,
    bool include_incognito) {
  auto window = CurrentWindowSnapshot(profile, include_incognito);
  return window ? ControllerForWindow(*window) : nullptr;
}

// static
std::optional<bool> TangentExtensionApi::ResolveWindowForFunction(
    const ExtensionFunction& function,
    int window_id,
    WindowController::TypeFilter filter,
    WindowController** out_controller) {
  DCHECK(out_controller);
  *out_controller = nullptr;
  Profile* profile = Profile::FromBrowserContext(function.browser_context());
  const bool include_incognito = function.include_incognito_information();
  if (window_id == extension_misc::kCurrentWindowId) {
    if (CurrentLogicalWindowId(profile, include_incognito) < 0) {
      return std::nullopt;
    }
    WindowController* controller =
        ResolveCurrentWindow(profile, include_incognito);
    if (!controller || !PassesTypeFilter(*controller, filter)) {
      return false;
    }
    *out_controller = controller;
    return true;
  }
  WindowController* controller =
      ResolveWindow(profile, window_id, include_incognito);
  if (!controller || !PassesTypeFilter(*controller, filter)) {
    return std::nullopt;
  }
  *out_controller = controller;
  return true;
}

// static
int TangentExtensionApi::CurrentLogicalWindowId(Profile* profile,
                                                bool include_incognito) {
  auto window = CurrentWindowSnapshot(profile, include_incognito);
  return window ? window->id.value() : -1;
}

// static
bool TangentExtensionApi::MaterializeLogicalWindow(
    Profile* profile,
    int window_id,
    bool include_incognito,
    base::OnceCallback<void(bool)> callback) {
  EnsureEventBridgeInstalled();
  const std::optional<LogicalWindowSnapshot> window =
      VisibleWindow(profile, window_id, include_incognito);
  if (!window || ControllerForWindow(*window)) {
    return false;
  }
  const std::string space_id = window->space_id.value().AsLowercaseString();
  const std::string profile_key = ProfileRuntimeKey(window->profile.get());
  TangentWorkspaceService::GetInstance()->EnsureSpaceHost(
      space_id,
      base::BindOnce(
          [](std::string space_id, std::string profile_key,
             base::OnceCallback<void(bool)> callback,
             workspace::Status status) {
            Browser* host = status == workspace::Status::kOk
                                ? LiveSpaceHostById(space_id)
                                : nullptr;
            // The coordinator runs this inside its reducer, where a
            // synchronous transaction (activating the new tab) is refused
            // as busy. The caller re-resolves the window when it runs.
            base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
                FROM_HERE,
                base::BindOnce(std::move(callback),
                               host && ProfileOwnsRuntimeKey(host->GetProfile(),
                                                             profile_key)));
          },
          space_id, std::move(profile_key), std::move(callback)));
  return true;
}

// static
bool TangentExtensionApi::ShouldRejectWindowRemove(Profile* profile,
                                                   int window_id,
                                                   bool include_incognito,
                                                   std::string* error) {
  EnsureEventBridgeInstalled();
  if (!VisibleWindow(profile, window_id, include_incognito)) {
    return false;
  }
  // Every Tangent logical window IS a space window (window = Space), and
  // windows.remove on a space window is rejected: space lifecycle belongs to
  // Tangent's UI, never to an extension call. Per-tab tabs.remove still works.
  if (error) {
    *error =
        "Tangent spaces cannot be removed by extensions. Close tabs "
        "individually with tabs.remove instead.";
  }
  return true;
}

// static
bool TangentExtensionApi::ShouldRejectWindowCreate(
    const ExtensionFunction& function,
    bool popup,
    bool moves_tab,
    bool incognito,
    std::string* error) {
  Profile* profile = Profile::FromBrowserContext(function.browser_context());
  std::string_view refusal;
  ExtensionRefusalKind kind;
  if (!profile) {
    return false;
  } else if (incognito && !profile->IsOffTheRecord()) {
    refusal =
        "Tangent opens Incognito windows from the Tangent window; nothing was "
        "changed.";
    kind = ExtensionRefusalKind::kIncognitoWindow;
  } else if (!popup) {
    refusal =
        "Tangent windows are spaces, created from the Tangent window; nothing "
        "was changed.";
    kind = ExtensionRefusalKind::kNewWindow;
  } else if (moves_tab) {
    refusal =
        "Tangent tabs stay in their space; a popup window cannot take one; "
        "nothing was changed.";
    kind = ExtensionRefusalKind::kPopupTakesTab;
  } else {
    return false;
  }
  if (error) {
    *error = std::string(refusal);
  }
  ReportExtensionRefusal(function, kind);
  return true;
}

// static
bool TangentExtensionApi::ShouldRejectWindowUpdate(Profile* profile,
                                                   int window_id,
                                                   bool include_incognito,
                                                   std::string* error) {
  EnsureEventBridgeInstalled();
  // The current window is always one `profile` may see.
  if (!(window_id == extension_misc::kCurrentWindowId
            ? CurrentWindowSnapshot(profile, include_incognito)
            : VisibleWindow(profile, window_id, include_incognito))) {
    return false;
  }
  if (error) {
    *error =
        "Tangent space windows do not support windows.update; no physical "
        "window was modified.";
  }
  return true;
}

// static
void TangentExtensionApi::ResolveRequestEventIds(content::WebContents* contents,
                                                 int* tab_id,
                                                 int* window_id) {
  // Navigation attribution can outlive a frame. Never attribute a request
  // to a different session now occupying its frame tree node.
  if (sessions::SessionTabHelper::IdForTab(contents).id() != *tab_id) {
    return;
  }
  EnsureEventBridgeInstalled();
  auto* topology = ExtensionTopology::GetInstance();
  auto* tab = tabs::TabInterface::MaybeGetFromContents(contents);
  auto* owner = tab ? tab->GetBrowserWindowInterface() : nullptr;
  const auto* info =
      owner ? GetInternalBrowserInfo(owner->GetSessionID().id()) : nullptr;
  // Avoid projecting every space on every subresource. A live space host
  // establishes membership. The index supplies only stable integers.
  if (info && info->role == InternalBrowserRole::kSpace &&
      !owner->IsDeleteScheduled()) {
    if (auto ids = topology->LookupIndexedIds(
            contents, SpaceUuid(base::Uuid::ParseLowercase(info->space_id)))) {
      *tab_id = ids->tab.value();
      *window_id = ids->window.value();
      return;
    }
  }
  if (auto logical = topology->TabForContents(contents)) {
    *tab_id = logical->extension_tab_id.value();
    *window_id = logical->window_id.value();
  }
}

// static
int TangentExtensionApi::LogicalTabId(content::WebContents* contents) {
  EnsureEventBridgeInstalled();
  auto ids = ExtensionTopology::GetInstance()->IdsForContents(contents);
  return ids ? ids->tab.value() : -1;
}

// static
int TangentExtensionApi::LogicalWindowId(content::WebContents* contents) {
  EnsureEventBridgeInstalled();
  auto ids = ExtensionTopology::GetInstance()->IdsForContents(contents);
  return ids ? ids->window.value() : -1;
}

// static
content::WebContents* TangentExtensionApi::LogicalActiveContents(
    int window_id) {
  EnsureEventBridgeInstalled();
  ExtensionTopology* topology = ExtensionTopology::GetInstance();
  const std::optional<LogicalWindowSnapshot> window =
      topology->WindowById(tangent::LogicalWindowId(window_id));
  if (!window || !window->active_tab) {
    return nullptr;
  }
  const std::optional<LogicalTabSnapshot> tab =
      topology->TabByExtensionId(*window->active_tab);
  return tab ? tab->contents.get() : nullptr;
}

// static
int TangentExtensionApi::LogicalWindowId(WindowController* controller) {
  if (!controller) {
    return -1;
  }
  EnsureEventBridgeInstalled();
  BrowserWindowInterface* browser = controller->GetBrowserWindowInterface();
  if (browser) {
    const InternalBrowserInfo* info =
        GetInternalBrowserInfo(browser->GetSessionID().id());
    if (info && info->role == InternalBrowserRole::kSpace) {
      // A space host maps directly to its space's logical window (window =
      // Space) — no viewport indirection.
      if (std::optional<SpaceUuid> space = ParseSpaceId(info->space_id)) {
        // Asked for each frame that commits.
        if (TangentWorkspaceService::GetInstance()->SpaceHostBrowser(
                info->space_id) == tangent::BrowserForInterface(browser)) {
          if (auto id = ExtensionTopology::GetInstance()->IndexedWindowId(
                  *space, browser->GetProfile())) {
            return id->value();
          }
        }
        if (auto window =
                ExtensionTopology::GetInstance()->WindowForSpaceAndProfile(
                    *space, browser->GetProfile())) {
          return window->id.value();
        }
      }
    }
    // A visible viewport shell maps to its COMMITTED space's window.
    DisplayContext context = DisplayContextRegistry::GetInstance()->ForViewport(
        tangent::BrowserForInterface(browser));
    std::optional<SpaceUuid> space =
        ParseSpaceId(TangentWorkspaceService::GetInstance()->CommittedSpaceId(
            context.viewport_id));
    if (space && context.profile) {
      if (auto window =
              ExtensionTopology::GetInstance()->WindowForSpaceAndProfile(
                  *space, context.profile)) {
        return window->id.value();
      }
    }
  }
  // Per-tab fallback (covers the favorites host: a displayed favorite
  // instance projects into the space window of the viewport displaying it).
  for (int i = 0; i < controller->GetTabCount(); ++i) {
    if (int window_id = LogicalWindowId(controller->GetWebContentsAt(i));
        window_id >= 0) {
      return window_id;
    }
  }
  return -1;
}

// static
void TangentExtensionApi::OverrideTab(content::WebContents* contents,
                                      extensions::api::tabs::Tab* tab) {
  if (!tab) {
    return;
  }
  EnsureEventBridgeInstalled();
  auto logical = ExtensionTopology::GetInstance()->TabForContents(contents);
  if (!logical) {
    return;
  }
  tab->id = logical->extension_tab_id.value();
  tab->window_id = logical->window_id.value();
  tab->index = static_cast<int>(logical->index);
  tab->active = logical->active;
  tab->selected = logical->active;
  tab->highlighted = logical->highlighted;
  tab->pinned = logical->pinned;
  tab->group_id = logical->group_id.value_or(-1);
  tab->split_view_id = logical->split_id.value_or(-1);
  tab->opener_tab_id = logical->opener_tab_id
                           ? std::make_optional(logical->opener_tab_id->value())
                           : std::nullopt;
}

// static
base::ListValue TangentExtensionApi::CreateTabList(
    int logical_window_id,
    const extensions::Extension* extension,
    extensions::mojom::ContextType context) {
  EnsureEventBridgeInstalled();
  base::ListValue result;
  for (const LogicalTabSnapshot& logical :
       ExtensionTopology::GetInstance()->TabsForWindow(
           tangent::LogicalWindowId(logical_window_id))) {
    content::WebContents* contents = logical.contents.get();
    if (!contents) {
      continue;
    }
    ExtensionTabUtil::ScrubTabBehavior scrub =
        ExtensionTabUtil::GetScrubTabBehavior(extension, context, contents);
    result.Append(ExtensionTabUtil::CreateTabObject(contents, scrub, extension)
                      .ToValue());
  }
  return result;
}

// static
base::DictValue TangentExtensionApi::CreateWindowValue(
    int logical_window_id,
    const extensions::Extension* extension,
    WindowController::PopulateTabBehavior populate_tabs,
    extensions::mojom::ContextType context) {
  EnsureEventBridgeInstalled();
  auto logical = ExtensionTopology::GetInstance()->WindowById(
      tangent::LogicalWindowId(logical_window_id));
  if (!logical) {
    return base::DictValue();
  }

  base::DictValue value;
  const std::string space_key = logical->space_id.value().AsLowercaseString();
  if (WindowController* controller = ProxyControllerForWindow(*logical)) {
    // Physical proxy: the focused-most viewport committed to the space.
    ui::BaseWindow* window = controller->window();
    ProxyMetadata metadata;
    metadata.always_on_top =
        window->GetZOrderLevel() == ui::ZOrderLevel::kFloatingWindow;
    metadata.bounds = window->IsMinimized() ? window->GetRestoredBounds()
                                            : window->GetBounds();
    metadata.state = window->IsMinimized()    ? "minimized"
                     : window->IsFullscreen() ? "fullscreen"
                     : window->IsMaximized()  ? "maximized"
                                              : "normal";
    RecordProxyMetadata(space_key, std::move(metadata));
  }
  // The cache answers for the proxy just recorded, and for a background space
  // with its last proxy's bounds and focused=false. A space never yet presented
  // reports no bounds, like an ownerless window.
  if (const ProxyMetadata* proxy = ProxyMetadataCache().Find(space_key)) {
    value.Set("alwaysOnTop", proxy->always_on_top);
    value.Set("left", proxy->bounds.x());
    value.Set("top", proxy->bounds.y());
    value.Set("width", proxy->bounds.width());
    value.Set("height", proxy->bounds.height());
    value.Set("state", proxy->state);
  }
  value.Set(extension_misc::kId, logical->id.value());
  value.Set("focused", logical->focused);
  value.Set("incognito",
            logical->profile && logical->profile->IsOffTheRecord());
  value.Set("type", "normal");
  if (populate_tabs == WindowController::kPopulateTabs) {
    value.Set(ExtensionTabUtil::kTabsKey,
              CreateTabList(logical_window_id, extension, context));
  }
  return value;
}

// static
base::ListValue TangentExtensionApi::CreateAllWindowValues(
    Profile* profile,
    bool include_incognito,
    const extensions::Extension* extension,
    WindowController::PopulateTabBehavior populate_tabs,
    extensions::mojom::ContextType context) {
  EnsureEventBridgeInstalled();
  base::ListValue result;
  if (!profile) {
    return result;
  }
  Profile* otr = include_incognito && profile->HasPrimaryOTRProfile()
                     ? profile->GetPrimaryOTRProfile(/*create_if_needed=*/false)
                     : nullptr;
  for (Profile* candidate : {profile, otr}) {
    for (const LogicalWindowSnapshot& window :
         ExtensionTopology::GetInstance()->WindowsForProfile(candidate)) {
      result.Append(CreateWindowValue(window.id.value(), extension,
                                      populate_tabs, context));
    }
  }
  return result;
}

}  // namespace tangent
