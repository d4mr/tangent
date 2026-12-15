// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/tangent_extension_functions.h"

#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/containers/fixed_flat_map.h"
#include "base/memory/raw_ref.h"
#include "chrome/browser/extensions/api/tabs/tabs_constants.h"
#include "chrome/browser/extensions/api/tabs/windows_util.h"
#include "chrome/browser/extensions/chrome_extension_function_details.h"
#include "chrome/browser/extensions/extension_tab_util.h"
#include "chrome/browser/extensions/window_controller.h"
#include "chrome/browser/extensions/window_controller_list.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/common/extensions/api/tabs.h"
#include "chrome/common/extensions/api/windows.h"
#include "content/public/browser/web_contents.h"
#include "extensions/browser/extension_function.h"
#include "extensions/common/constants.h"
#include "tangent/browser/extensions/extension_api_adapter.h"
#include "tangent/browser/extensions/extension_topology.h"
#include "tangent/browser/extensions/tab_list_mutation.h"

namespace tangent {
namespace {

using extensions::ChromeExtensionFunctionDetails;
using extensions::ExtensionTabUtil;
using extensions::WindowController;
using extensions::WindowControllerList;
namespace tabs = extensions::api::tabs;
namespace windows = extensions::api::windows;

using Answer = ExtensionFunctionPreRun;

// Everything a handler may read or write for one call.
struct Call {
  const raw_ref<ExtensionFunction> function;
  const raw_ref<const base::ListValue> args;
  const raw_ref<base::ListValue> results;
  const raw_ref<std::string> error;
  const raw_ref<base::ScopedClosureRunner> scope;

  Profile* profile() const {
    return Profile::FromBrowserContext(function->browser_context());
  }
  bool include_incognito() const {
    return function->include_incognito_information();
  }
  Answer Respond(base::Value value) {
    results->Append(std::move(value));
    return Answer::kRespond;
  }
  // The gateway's verdict for `mutation` on `tab_id`, given before the
  // function's first effect.
  bool Refuses(int tab_id, TabListMutation mutation) {
    return TangentExtensionApi::ShouldRejectTopologyMutation(
        tab_id, function->browser_context(), include_incognito(), mutation,
        &*error);
  }
};

template <typename Params>
WindowController::PopulateTabBehavior PopulateTabs(const Params& params) {
  return params.query_options && params.query_options->populate.value_or(false)
             ? WindowController::kPopulateTabs
             : WindowController::kDontPopulateTabs;
}

// The ids of a tabs.group / tabs.ungroup call, as stock reads them. Empty
// when stock validation will refuse the call anyway.
template <typename TabIds>
std::vector<int> TabIdsOf(const TabIds& tab_ids) {
  if (tab_ids.as_integers) {
    return *tab_ids.as_integers;
  }
  if (tab_ids.as_integer) {
    return {*tab_ids.as_integer};
  }
  return {};
}

// windows.getCurrent and windows.getLastFocused: the current logical window,
// which exists for a committed hostless space too, so it cannot be answered
// by a window controller.
template <typename Params>
Answer CurrentLogicalWindow(Call& call) {
  std::optional<Params> params = Params::Create(*call.args);
  if (!params) {
    return Answer::kRun;
  }
  const int window_id = TangentExtensionApi::CurrentLogicalWindowId(
      call.profile(), call.include_incognito());
  if (window_id < 0) {
    return Answer::kRun;
  }
  return call.Respond(base::Value(TangentExtensionApi::CreateWindowValue(
      window_id, call.function->extension(), PopulateTabs(*params),
      call.function->source_context_type())));
}

// windows.getAll: every logical window (hostless spaces included), then the
// stock app, DevTools and popup windows. A normal stock window of a profile
// that has logical windows is one of their hosts and is not listed again.
Answer AllWindows(Call& call) {
  std::optional<windows::GetAll::Params> params =
      windows::GetAll::Params::Create(*call.args);
  if (!params) {
    return Answer::kRun;
  }
  const WindowController::PopulateTabBehavior populate = PopulateTabs(*params);
  const auto& options = params->query_options;
  const WindowController::TypeFilter filter =
      options && options->window_types
          ? WindowController::GetFilterFromWindowTypes(*options->window_types)
          : WindowController::kNoWindowFilter;
  base::ListValue window_list = TangentExtensionApi::CreateAllWindowValues(
      call.profile(), call.include_incognito(), call.function->extension(),
      populate, call.function->source_context_type());
  for (WindowController* controller : *WindowControllerList::GetInstance()) {
    if (!controller->GetBrowserWindowInterface() ||
        !::windows_util::CanOperateOnWindow(&*call.function,
                                                      controller, filter)) {
      continue;
    }
    if (controller->GetWindowTypeText() == "normal" &&
        !ExtensionTopology::GetInstance()
             ->WindowsForProfile(controller->profile())
             .empty()) {
      continue;
    }
    window_list.Append(ExtensionTabUtil::CreateWindowValueForExtension(
        *controller->GetBrowserWindowInterface(), call.function->extension(),
        populate, call.function->source_context_type()));
  }
  return call.Respond(base::Value(std::move(window_list)));
}

// tabs.getSelected on a logical window: its logical active tab (the displayed
// favorite, else the host's active tab), never the hidden host's physical
// one. Stock answers every other window, and every error before that point.
Answer SelectedTab(Call& call) {
  std::optional<tabs::GetSelected::Params> params =
      tabs::GetSelected::Params::Create(*call.args);
  if (!params) {
    return Answer::kRun;
  }
  const int window_id =
      params->window_id.value_or(extension_misc::kCurrentWindowId);
  std::string ignored;
  WindowController* controller = ExtensionTabUtil::GetControllerFromWindowID(
      ChromeExtensionFunctionDetails(&*call.function), window_id, &ignored);
  if (!controller) {
    return Answer::kRun;
  }
  const int logical_window_id =
      window_id >= 0 ? window_id
                     : TangentExtensionApi::LogicalWindowId(controller);
  std::optional<LogicalWindowSnapshot> logical_window =
      ExtensionTopology::GetInstance()->WindowById(
          LogicalWindowId(logical_window_id));
  if (!logical_window) {
    return Answer::kRun;
  }
  // Stock's own refusals for this window come first, as they did.
  BrowserWindowInterface* browser = controller->GetBrowserWindowInterface();
  if (!browser || !ExtensionTabUtil::GetEditableTabList(*browser)) {
    return Answer::kRun;
  }
  std::optional<LogicalTabSnapshot> logical_tab =
      logical_window->active_tab
          ? ExtensionTopology::GetInstance()->TabByExtensionId(
                *logical_window->active_tab)
          : std::nullopt;
  if (!logical_tab || !logical_tab->contents) {
    *call.error = extensions::tabs_constants::kNoSelectedTabError;
    return Answer::kRespondWithError;
  }
  content::WebContents* contents = logical_tab->contents.get();
  const auto* extension = call.function->extension();
  const auto scrub = ExtensionTabUtil::GetScrubTabBehavior(
      extension, call.function->source_context_type(), contents);
  *call.results = tabs::Get::Results::Create(ExtensionTabUtil::CreateTabObject(
      contents, scrub, extension, nullptr, static_cast<int>(logical_tab->index)));
  return Answer::kRespond;
}

// windows.create: a normal window, a tab moved out of its space, or an
// Incognito window is refused before stock code changes anything.
Answer WindowCreate(Call& call) {
  if (!call.function->extension()) {
    return Answer::kRun;
  }
  std::optional<windows::Create::Params> params =
      windows::Create::Params::Create(*call.args);
  if (!params) {
    return Answer::kRun;
  }
  const auto& data = params->create_data;
  const bool popup = data && (data->type == windows::CreateType::kPopup ||
                              data->type == windows::CreateType::kPanel);
  const bool moves_tab = data && data->tab_id.has_value();
  const bool incognito = data && data->incognito.value_or(false);
  return TangentExtensionApi::ShouldRejectWindowCreate(
             *call.function, popup, moves_tab, incognito, &*call.error)
             ? Answer::kRespondWithError
             : Answer::kRun;
}

// windows.update: bounds/state/focus of a space window has no defined
// Tangent transition.
Answer WindowUpdate(Call& call) {
  if (!call.function->extension()) {
    return Answer::kRun;
  }
  std::optional<windows::Update::Params> params =
      windows::Update::Params::Create(*call.args);
  if (!params) {
    return Answer::kRun;
  }
  return TangentExtensionApi::ShouldRejectWindowUpdate(
             call.profile(), params->window_id, call.include_incognito(),
             &*call.error)
             ? Answer::kRespondWithError
             : Answer::kRun;
}

// windows.remove on a space window: space lifecycle belongs to Tangent's UI.
Answer WindowRemove(Call& call) {
  std::optional<windows::Remove::Params> params =
      windows::Remove::Params::Create(*call.args);
  if (!params) {
    return Answer::kRun;
  }
  return TangentExtensionApi::ShouldRejectWindowRemove(
             call.profile(), params->window_id, call.include_incognito(),
             &*call.error)
             ? Answer::kRespondWithError
             : Answer::kRun;
}

Answer TabDuplicate(Call& call) {
  std::optional<tabs::Duplicate::Params> params =
      tabs::Duplicate::Params::Create(*call.args);
  if (!params) {
    return Answer::kRun;
  }
  return call.Refuses(params->tab_id, TabListMutation::kDuplicateTab)
             ? Answer::kRespondWithError
             : Answer::kRun;
}

// tabs.update applies url, muted and pinned in sequence, so a refused pin or
// highlight is given before the first of them. With no tabId the tab is the
// current window's active tab, resolved as stock's ComputeDefaultTabId does;
// where that fails, stock reports why.
Answer TabUpdate(Call& call) {
  std::optional<tabs::Update::Params> params =
      tabs::Update::Params::Create(*call.args);
  if (!params) {
    return Answer::kRun;
  }
  const std::optional<bool>& pinned = params->update_properties.pinned;
  const bool highlighted = params->update_properties.highlighted.has_value();
  if (!pinned && !highlighted) {
    return Answer::kRun;
  }
  int tab_id = -1;
  if (params->tab_id) {
    tab_id = *params->tab_id;
  } else {
    const WindowController* controller =
        ChromeExtensionFunctionDetails(&*call.function)
            .GetCurrentWindowController();
    if (!controller ||
        !ExtensionTabUtil::IsTabStripEditable(*controller->profile())) {
      return Answer::kRun;
    }
    content::WebContents* contents = controller->GetActiveTab();
    if (!contents) {
      return Answer::kRun;
    }
    tab_id = ExtensionTabUtil::GetTabId(contents);
  }
  if (pinned && call.Refuses(tab_id, *pinned ? TabListMutation::kPinTab
                                             : TabListMutation::kUnpinTab)) {
    return Answer::kRespondWithError;
  }
  if (highlighted &&
      call.Refuses(tab_id, TabListMutation::kHighlightActiveOnly)) {
    return Answer::kRespondWithError;
  }
  return Answer::kRun;
}

// tabs.move: an array is preflighted whole, then each tab gets the gateway's
// verdict, all before the first move. The whole stock Run() then executes
// under one projection barrier, so a cross-window move's synchronous detach
// and insert reach extensions as one detach/attach batch, never
// remove/create.
Answer TabMove(Call& call) {
  std::optional<tabs::Move::Params> params =
      tabs::Move::Params::Create(*call.args);
  if (!params) {
    return Answer::kRun;
  }
  std::vector<int> tab_ids;
  if (params->tab_ids.as_integers) {
    tab_ids = *params->tab_ids.as_integers;
    if (std::optional<bool> preflight =
            TangentExtensionApi::PreflightLogicalTabMoves(
                tab_ids, call.function->browser_context(),
                call.include_incognito(), params->move_properties.window_id,
                &*call.error);
        preflight && !*preflight) {
      return Answer::kRespondWithError;
    }
  } else if (params->tab_ids.as_integer) {
    tab_ids.push_back(*params->tab_ids.as_integer);
  }
  for (int tab_id : tab_ids) {
    if (call.Refuses(tab_id, TabListMutation::kMoveTab)) {
      return Answer::kRespondWithError;
    }
  }
  auto barrier = std::make_unique<ExtensionTopologyMutationBarrier>();
  *call.scope = base::ScopedClosureRunner(
      base::DoNothingWithBoundArgs(std::move(barrier)));
  return Answer::kRun;
}

// tabs.group and tabs.ungroup: Tangent spaces have no tab groups. Every id is
// checked before the first tab moves or leaves a group.
template <typename Params, TabListMutation kMutation>
Answer TabGrouping(Call& call) {
  std::optional<Params> params = Params::Create(*call.args);
  if (!params) {
    return Answer::kRun;
  }
  std::vector<int> tab_ids;
  if constexpr (kMutation == TabListMutation::kAddTabsToGroup) {
    tab_ids = TabIdsOf(params->options.tab_ids);
  } else {
    tab_ids = TabIdsOf(params->tab_ids);
  }
  for (int tab_id : tab_ids) {
    if (call.Refuses(tab_id, kMutation)) {
      return Answer::kRespondWithError;
    }
  }
  return Answer::kRun;
}

using Handler = Answer (*)(Call&);

constexpr auto kHandlers = base::MakeFixedFlatMap<std::string_view, Handler>({
    {"windows.getCurrent", &CurrentLogicalWindow<windows::GetCurrent::Params>},
    {"windows.getLastFocused",
     &CurrentLogicalWindow<windows::GetLastFocused::Params>},
    {"windows.getAll", &AllWindows},
    {"windows.create", &WindowCreate},
    {"windows.update", &WindowUpdate},
    {"windows.remove", &WindowRemove},
    {"tabs.getSelected", &SelectedTab},
    {"tabs.duplicate", &TabDuplicate},
    {"tabs.update", &TabUpdate},
    {"tabs.move", &TabMove},
    {"tabs.group",
     &TabGrouping<tabs::Group::Params, TabListMutation::kAddTabsToGroup>},
    {"tabs.ungroup",
     &TabGrouping<tabs::Ungroup::Params, TabListMutation::kUngroup>},
});

}  // namespace

ExtensionFunctionPreRun RunTangentExtensionFunctionPreRun(
    ExtensionFunction& function,
    const base::ListValue& args,
    base::ListValue& results,
    std::string& error,
    base::ScopedClosureRunner& scope) {
  if (!function.name()) {
    return Answer::kRun;
  }
  const auto it = kHandlers.find(std::string_view(function.name()));
  if (it == kHandlers.end()) {
    return Answer::kRun;
  }
  Call call{raw_ref(function), raw_ref(args), raw_ref(results),
            raw_ref(error), raw_ref(scope)};
  return it->second(call);
}

void InstallTangentExtensionFunctions() {
  ExtensionFunctionPreRunHookSlot() = &RunTangentExtensionFunctionPreRun;
}

bool HandlesExtensionFunctionForTesting(std::string_view name) {
  return kHandlers.contains(name);
}

}  // namespace tangent
