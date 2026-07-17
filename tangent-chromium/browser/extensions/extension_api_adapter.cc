// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/extension_api_adapter.h"

#include <algorithm>
#include <optional>
#include <set>
#include <tuple>
#include <utility>

#include "base/functional/bind.h"
#include "base/uuid.h"
#include "chrome/browser/extensions/browser_extension_window_controller.h"
#include "chrome/browser/extensions/extension_tab_util.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/tab_list/tab_list_interface.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/common/extensions/api/tabs.h"
#include "chrome/common/extensions/api/windows.h"
#include "components/sessions/content/session_tab_helper.h"
#include "components/sessions/core/session_id.h"
#include "components/split_tabs/split_tab_id.h"
#include "components/tab_groups/tab_group_id.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/web_contents.h"
#include "extensions/browser/event_router.h"
#include "extensions/common/constants.h"
#include "tangent/browser/extensions/extension_topology.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "ui/base/base_window.h"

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
               base::ListValue args) {
  extensions::EventRouter* router = extensions::EventRouter::Get(profile);
  if (!router) {
    return;
  }
  auto event = std::make_unique<extensions::Event>(histogram, name,
                                                   std::move(args), profile);
  event->user_gesture = extensions::EventRouter::UserGestureState::kNotEnabled;
  router->BroadcastEvent(std::move(event));
}

void BroadcastTabValue(Profile* profile,
                       extensions::events::HistogramValue histogram,
                       const std::string& name,
                       content::WebContents* contents,
                       bool created,
                       std::set<std::string> changed_properties = {}) {
  extensions::EventRouter* router = extensions::EventRouter::Get(profile);
  if (!router || !contents) {
    return;
  }
  auto event = std::make_unique<extensions::Event>(histogram, name,
                                                   base::ListValue(), profile);
  event->user_gesture = extensions::EventRouter::UserGestureState::kNotEnabled;
  event->will_dispatch_callback =
      base::BindRepeating(&WillDispatchTabValue, contents->GetWeakPtr(),
                          created, std::move(changed_properties));
  router->BroadcastEvent(std::move(event));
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
        std::set<std::string> changed;
        if (std::ranges::find(event.tab_changes, LogicalTabChange::kPinned) !=
            event.tab_changes.end()) {
          changed.insert("pinned");
        }
        if (std::ranges::find(event.tab_changes, LogicalTabChange::kGroup) !=
            event.tab_changes.end()) {
          changed.insert("groupId");
        }
        if (std::ranges::find(event.tab_changes, LogicalTabChange::kSplit) !=
            event.tab_changes.end()) {
          changed.insert("splitViewId");
        }
        if (std::ranges::find(event.tab_changes, LogicalTabChange::kOpener) !=
            event.tab_changes.end()) {
          changed.insert("openerTabId");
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

void EnsureEventBridgeInstalled() {
  static bool installed = false;
  if (installed) {
    return;
  }
  installed = true;
  ExtensionTopology::GetInstance()->SetEventSink(
      base::BindRepeating(&DispatchTopologyEvents));
}

std::optional<ViewportId> ParseViewportId(const std::string& value) {
  base::Uuid uuid = base::Uuid::ParseLowercase(value);
  return uuid.is_valid() ? std::make_optional(ViewportId(uuid)) : std::nullopt;
}

std::optional<SpaceUuid> ParseSpaceId(const std::string& value) {
  base::Uuid uuid = base::Uuid::ParseLowercase(value);
  return uuid.is_valid() ? std::make_optional(SpaceUuid(uuid)) : std::nullopt;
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

std::optional<LogicalWindowSnapshot> CurrentWindowSnapshot(
    Profile* profile,
    bool include_incognito) {
  ExtensionTopology* topology = ExtensionTopology::GetInstance();
  EnsureEventBridgeInstalled();
  std::vector<DisplayContext> contexts =
      DisplayContextRegistry::GetInstance()->All();
  std::ranges::stable_sort(
      contexts, [](const DisplayContext& left, const DisplayContext& right) {
        return left.focused && !right.focused;
      });
  for (const DisplayContext& context : contexts) {
    const bool profile_matches =
        context.profile
            ? ProfileMatches(profile, context.profile, include_incognito)
            : profile &&
                  context.profile_key == profile->GetBaseName().AsUTF8Unsafe();
    if (!profile_matches) {
      continue;
    }
    std::optional<ViewportId> viewport = ParseViewportId(context.viewport_id);
    if (!viewport) {
      continue;
    }
    Profile* logical_profile =
        context.profile ? context.profile.get() : profile;
    if (auto window =
            topology->WindowForViewportAndProfile(*viewport, logical_profile)) {
      return window;
    }
  }
  return std::nullopt;
}

WindowController* ControllerForWindow(const LogicalWindowSnapshot& window) {
  const std::string viewport = window.viewport_id.value().AsLowercaseString();
  for (const DisplayContext& context :
       DisplayContextRegistry::GetInstance()->All()) {
    if (context.viewport_id != viewport ||
        context.profile != window.profile.get()) {
      continue;
    }
    Browser* owner = context.owner_browser;
    if (owner && DisplayContextRegistry::GetInstance()->IsCommitted(context)) {
      return BrowserExtensionWindowController::From(owner);
    }
  }
  // Ownerless logical windows fail closed. Picking an arbitrary physical tab
  // owner conflates geometry/window operations with logical tab mutation and
  // can create or update tabs in another space's presenter.
  return nullptr;
}

WindowController* ViewportControllerForWindow(
    const LogicalWindowSnapshot& window) {
  const std::string viewport = window.viewport_id.value().AsLowercaseString();
  for (const DisplayContext& context :
       DisplayContextRegistry::GetInstance()->All()) {
    if (context.viewport_id == viewport && context.viewport_browser) {
      return BrowserExtensionWindowController::From(context.viewport_browser);
    }
  }
  return ControllerForWindow(window);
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

}  // namespace

// static
bool TangentExtensionApi::Present(
    const std::string& viewport_id,
    Profile* profile,
    const std::string& space_id,
    const std::vector<content::WebContents*>& ordered_tabs,
    content::WebContents* selected_tab,
    bool focused) {
  std::optional<ViewportId> viewport = ParseViewportId(viewport_id);
  std::optional<SpaceUuid> space = ParseSpaceId(space_id);
  if (!viewport || !space || !profile) {
    return false;
  }

  EnsureEventBridgeInstalled();
  ExtensionTopology* topology = ExtensionTopology::GetInstance();
  auto transaction = topology->BeginTransaction();
  ExtensionTopology::WindowResult window_result =
      topology->RegisterWindow(*viewport, profile);
  if (!window_result.has_value()) {
    return false;
  }
  const tangent::LogicalWindowId window_id = *window_result;

  std::set<TangentTabUuid> desired_ids;
  for (content::WebContents* contents : ordered_tabs) {
    if (!contents ||
        Profile::FromBrowserContext(contents->GetBrowserContext()) != profile) {
      return false;
    }
    desired_ids.insert(TangentTabUuid(TangentTabId::GetOrCreate(contents)));
  }

  // Missing members of this mounted space are genuine logical removals. Tabs
  // in other spaces remain in the logical window while physically parked.
  for (const LogicalTabSnapshot& existing :
       topology->TabsForWindow(window_id)) {
    if (existing.space_id == *space &&
        !desired_ids.contains(existing.tangent_tab_id)) {
      if (!topology
               ->RemoveTab(existing.tangent_tab_id,
                           /*window_closing=*/false)
               .has_value()) {
        return false;
      }
    }
  }

  size_t insertion_index = topology->TabsForWindow(window_id).size();
  for (const LogicalTabSnapshot& existing :
       topology->TabsForWindow(window_id)) {
    if (existing.space_id == *space) {
      insertion_index = existing.index;
      break;
    }
  }

  for (size_t i = 0; i < ordered_tabs.size(); ++i) {
    content::WebContents* contents = ordered_tabs[i];
    TangentTabUuid tab_id(TangentTabId::GetOrCreate(contents));
    tabs::TabInterface* physical_tab =
        tabs::TabInterface::MaybeGetFromContents(contents);
    if (!physical_tab) {
      return false;
    }

    std::optional<LogicalTabSnapshot> logical = topology->TabByUuid(tab_id);
    if (!logical) {
      LogicalTabRegistration registration;
      registration.tangent_tab_id = tab_id;
      registration.extension_tab_id =
          ExtensionTabId(SessionID::NewUnique().id());
      registration.window_id = window_id;
      registration.space_id = *space;
      registration.profile = profile;
      registration.contents = contents;
      registration.index = insertion_index + i;
      registration.make_active = contents == selected_tab;
      registration.highlighted = contents == selected_tab;
      registration.pinned = physical_tab->IsPinned();
      registration.group_id = GroupId(physical_tab);
      registration.split_id = SplitId(physical_tab);
      if (!topology->RegisterTab(registration).has_value()) {
        return false;
      }
    } else if (logical->window_id != window_id || logical->space_id != *space ||
               logical->index != insertion_index + i) {
      if (!topology->MoveTab(tab_id, window_id, insertion_index + i, *space)
               .has_value()) {
        return false;
      }
    }

    if (!topology->SetTabPinned(tab_id, physical_tab->IsPinned()).has_value() ||
        !topology->SetTabGroup(tab_id, GroupId(physical_tab)).has_value() ||
        !topology->SetTabSplit(tab_id, SplitId(physical_tab)).has_value()) {
      return false;
    }
  }

  if (selected_tab) {
    const base::Uuid* selected_id = TangentTabId::Get(selected_tab);
    if (!selected_id ||
        !topology->SetActiveTab(window_id, TangentTabUuid(*selected_id))
             .has_value()) {
      return false;
    }
  }
  if (selected_tab) {
    for (const LogicalTabSnapshot& logical :
         topology->TabsForWindow(window_id)) {
      if (!topology
               ->SetTabHighlighted(logical.tangent_tab_id,
                                   logical.contents.get() == selected_tab)
               .has_value()) {
        return false;
      }
    }
  }
  if (!topology->SetWindowPresentation(window_id, /*mounted=*/true, focused)
           .has_value()) {
    return false;
  }
  return transaction.Commit().has_value();
}

// static
void TangentExtensionApi::Unmount(const std::string& viewport_id,
                                  Profile* profile) {
  std::optional<ViewportId> viewport = ParseViewportId(viewport_id);
  if (!viewport || !profile) {
    return;
  }
  ExtensionTopology* topology = ExtensionTopology::GetInstance();
  if (auto window = topology->WindowForViewportAndProfile(*viewport, profile)) {
    std::ignore = topology->SetWindowPresentation(window->id, /*mounted=*/false,
                                                  /*focused=*/false);
  }
}

// static
void TangentExtensionApi::UnmountViewport(const std::string& viewport_id) {
  std::optional<ViewportId> viewport = ParseViewportId(viewport_id);
  if (!viewport) {
    return;
  }
  ExtensionTopology* topology = ExtensionTopology::GetInstance();
  for (const LogicalWindowSnapshot& window :
       topology->WindowsForViewport(*viewport)) {
    std::ignore = topology->SetWindowPresentation(window.id, /*mounted=*/false,
                                                  /*focused=*/false);
  }
}

// static
void TangentExtensionApi::Remove(content::WebContents* contents,
                                 bool window_closing) {
  if (!contents) {
    return;
  }
  ExtensionTopology* topology = ExtensionTopology::GetInstance();
  if (auto tab = topology->TabForContents(contents)) {
    std::ignore = topology->RemoveTab(tab->tangent_tab_id, window_closing);
  }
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
  auto tab = ExtensionTopology::GetInstance()->TabByExtensionId(
      ExtensionTabId(tab_id));
  Profile* requested = Profile::FromBrowserContext(browser_context);
  if (!tab ||
      !ProfileMatches(requested, tab->profile.get(), include_incognito)) {
    return false;
  }
  content::WebContents* contents = tab->contents.get();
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
std::optional<bool> TangentExtensionApi::MoveWithinLogicalWindow(
    int tab_id,
    content::BrowserContext* browser_context,
    bool include_incognito,
    int requested_index) {
  if (!browser_context) {
    return std::nullopt;
  }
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

  std::vector<LogicalTabSnapshot> window_tabs =
      topology->TabsForWindow(tab->window_id);
  if (window_tabs.empty()) {
    return false;
  }
  const size_t target_index =
      requested_index < 0 ? window_tabs.size() - 1
                          : std::min(static_cast<size_t>(requested_index),
                                     window_tabs.size() - 1);
  if (target_index == tab->index) {
    return true;
  }

  tabs::TabInterface* physical_tab =
      tabs::TabInterface::MaybeGetFromContents(tab->contents.get());
  BrowserWindowInterface* owner =
      physical_tab ? physical_tab->GetBrowserWindowInterface() : nullptr;
  Browser* owner_browser =
      owner ? owner->GetBrowserForMigrationOnly() : nullptr;
  if (!owner_browser || owner->IsDeleteScheduled()) {
    return false;
  }
  const InternalBrowserInfo* owner_info =
      GetInternalBrowserInfo(owner->GetSessionID().id());
  if (!owner_info || owner_info->role != InternalBrowserRole::kSpace ||
      owner_info->space_id != tab->space_id.value().AsLowercaseString()) {
    return false;
  }
  TabStripModel* model = owner_browser->tab_strip_model();
  const int from_index = model->GetIndexOfWebContents(tab->contents.get());
  if (from_index == TabStripModel::kNoTab ||
      target_index >= static_cast<size_t>(model->count()) ||
      model->MoveWebContentsAt(from_index, static_cast<int>(target_index),
                               /*select_after_move=*/false) !=
          static_cast<int>(target_index)) {
    return false;
  }

  // Update the read-only extension projection after Chromium's authoritative
  // model move succeeds. Observer-driven Present() will converge this too;
  // the transaction makes the API response immediately coherent.
  auto transaction = topology->BeginTransaction();
  if (!topology
           ->MoveTab(tab->tangent_tab_id, tab->window_id, target_index,
                     tab->space_id)
           .has_value()) {
    return false;
  }
  return transaction.Commit().has_value();
}

// static
WindowController* TangentExtensionApi::ResolveWindow(Profile* profile,
                                                     int window_id,
                                                     bool include_incognito) {
  auto window = ExtensionTopology::GetInstance()->WindowById(
      tangent::LogicalWindowId(window_id));
  if (!window ||
      !ProfileMatches(profile, window->profile.get(), include_incognito)) {
    return nullptr;
  }
  return ControllerForWindow(*window);
}

// static
WindowController* TangentExtensionApi::ResolveCurrentWindow(
    Profile* profile,
    bool include_incognito) {
  auto window = CurrentWindowSnapshot(profile, include_incognito);
  return window ? ControllerForWindow(*window) : nullptr;
}

// static
bool TangentExtensionApi::HasCurrentWindow(Profile* profile,
                                           bool include_incognito) {
  return CurrentWindowSnapshot(profile, include_incognito).has_value();
}

// static
int TangentExtensionApi::LogicalTabId(content::WebContents* contents) {
  auto tab = ExtensionTopology::GetInstance()->TabForContents(contents);
  return tab ? tab->extension_tab_id.value() : -1;
}

// static
int TangentExtensionApi::LogicalWindowId(content::WebContents* contents) {
  auto tab = ExtensionTopology::GetInstance()->TabForContents(contents);
  return tab ? tab->window_id.value() : -1;
}

// static
int TangentExtensionApi::LogicalWindowId(WindowController* controller) {
  if (!controller) {
    return -1;
  }
  BrowserWindowInterface* browser = controller->GetBrowserWindowInterface();
  if (browser) {
    const InternalBrowserInfo* info =
        GetInternalBrowserInfo(browser->GetSessionID().id());
    if (info && info->role == InternalBrowserRole::kSpace) {
      DisplayContext context = DisplayContextRegistry::GetInstance()->ForOwner(
          browser->GetBrowserForMigrationOnly());
      std::optional<ViewportId> viewport = ParseViewportId(context.viewport_id);
      if (viewport) {
        if (auto window =
                ExtensionTopology::GetInstance()->WindowForViewportAndProfile(
                    *viewport, browser->GetProfile())) {
          return window->id.value();
        }
      }
    }
    DisplayContext context = DisplayContextRegistry::GetInstance()->ForViewport(
        browser->GetBrowserForMigrationOnly());
    std::optional<ViewportId> viewport = ParseViewportId(context.viewport_id);
    if (viewport && context.profile) {
      if (auto window =
              ExtensionTopology::GetInstance()->WindowForViewportAndProfile(
                  *viewport, context.profile)) {
        return window->id.value();
      }
    }
  }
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
  auto logical = ExtensionTopology::GetInstance()->WindowById(
      tangent::LogicalWindowId(logical_window_id));
  if (!logical) {
    return base::DictValue();
  }

  base::DictValue value;
  if (WindowController* controller = ViewportControllerForWindow(*logical)) {
    ui::BaseWindow* window = controller->window();
    value.Set("alwaysOnTop",
              window->GetZOrderLevel() == ui::ZOrderLevel::kFloatingWindow);
    const gfx::Rect bounds = window->IsMinimized() ? window->GetRestoredBounds()
                                                   : window->GetBounds();
    value.Set("left", bounds.x());
    value.Set("top", bounds.y());
    value.Set("width", bounds.width());
    value.Set("height", bounds.height());
    value.Set("state", window->IsMinimized()    ? "minimized"
                       : window->IsFullscreen() ? "fullscreen"
                       : window->IsMaximized()  ? "maximized"
                                                : "normal");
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
  base::ListValue result;
  if (!profile) {
    return result;
  }
  for (const LogicalWindowSnapshot& window :
       ExtensionTopology::GetInstance()->WindowsForProfile(profile)) {
    result.Append(CreateWindowValue(window.id.value(), extension, populate_tabs,
                                    context));
  }
  if (include_incognito && profile->HasPrimaryOTRProfile()) {
    Profile* otr = profile->GetPrimaryOTRProfile(/*create_if_needed=*/false);
    if (otr) {
      for (const LogicalWindowSnapshot& window :
           ExtensionTopology::GetInstance()->WindowsForProfile(otr)) {
        result.Append(CreateWindowValue(window.id.value(), extension,
                                        populate_tabs, context));
      }
    }
  }
  return result;
}

}  // namespace tangent
