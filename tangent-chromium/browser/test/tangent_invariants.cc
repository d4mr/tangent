// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/tangent_invariants.h"

#include <array>
#include <map>
#include <optional>
#include <set>
#include <string>
#include <variant>
#include <vector>

#include "base/files/file_path.h"
#include "base/memory/raw_ptr.h"
#include "base/path_service.h"
#include "base/strings/strcat.h"
#include "base/strings/string_number_conversions.h"
#include "base/uuid.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/devtools/devtools_contents_resizing_strategy.h"
#include "chrome/browser/devtools/devtools_window.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/common/chrome_paths.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_devtools_dock_presenter.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "ui/views/controls/webview/webview.h"
#include "ui/views/view_utils.h"

namespace tangent {
namespace {

using workspace::DisplayedTab;
using workspace::NativePresentationVerification;
using workspace::RemoteActive;
using workspace::SpaceRecord;
using workspace::TabId;
using workspace::ViewportRecord;

struct LiveInstance {
  raw_ptr<content::WebContents> contents = nullptr;
  raw_ptr<Browser> host = nullptr;
  std::string space_id;
  bool favorite = false;
};

void AddError(TangentInvariantResult* result, std::string error) {
  result->errors.push_back(std::move(error));
}

std::string IdOf(content::WebContents* contents) {
  const base::Uuid* id = contents ? TangentTabId::Get(contents) : nullptr;
  return id && id->is_valid() ? id->AsLowercaseString() : std::string();
}

content::WebContents* Resolve(Browser* host, const TabId& tab_id) {
  const base::Uuid id = base::Uuid::ParseLowercase(tab_id.value());
  return host && id.is_valid()
             ? TangentTabId::FindInModel(host->tab_strip_model(), id)
             : nullptr;
}

TangentBrowserView* ViewForViewport(const std::string& viewport_id) {
  Browser* browser =
      DisplayContextRegistry::GetInstance()->ViewportBrowserById(viewport_id);
  BrowserView* view =
      browser ? BrowserView::GetBrowserViewForBrowser(browser) : nullptr;
  return view ? views::AsViewClass<TangentBrowserView>(view) : nullptr;
}

}  // namespace

base::DictValue TangentInvariantResult::ToValue() const {
  base::DictValue value;
  value.Set("ok", ok());
  base::ListValue error_values;
  for (const std::string& error : errors) {
    error_values.Append(error);
  }
  value.Set("errors", std::move(error_values));
  return value;
}

// static
TangentInvariantResult TangentInvariants::Check() {
  TangentInvariantResult result;
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const workspace::WorkspaceSnapshot snapshot = service->CatalogSnapshot();

  std::map<std::string, const SpaceRecord*> spaces;
  for (const SpaceRecord& space : snapshot.spaces) {
    spaces.emplace(space.id.value(), &space);
  }

  std::map<std::string, Profile*> profiles;
  ProfileManager* profile_manager =
      g_browser_process ? g_browser_process->profile_manager() : nullptr;
  base::FilePath user_data_dir;
  if (profile_manager &&
      base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
    for (const SpaceRecord& space : snapshot.spaces) {
      profiles.try_emplace(
          space.profile_key.value(),
          profile_manager->GetProfileByPath(
              user_data_dir.Append(space.profile_key.value())));
    }
  }

  std::map<Profile*, std::vector<LiveInstance>> live_by_profile;
  for (const auto& [space_id, host] : service->LiveSpaceHosts()) {
    if (!host) {
      continue;
    }
    profiles[host->profile()->GetBaseName().AsUTF8Unsafe()] = host->profile();
    for (int index = 0; index < host->tab_strip_model()->count(); ++index) {
      content::WebContents* contents =
          host->tab_strip_model()->GetWebContentsAt(index);
      const std::string id = IdOf(contents);
      if (id.empty()) {
        AddError(&result, "live space-host tab lacks TangentTabId");
        continue;
      }
      live_by_profile[host->profile()].push_back(
          LiveInstance{contents, host, space_id, false});
    }
  }

  std::set<Profile*> favorite_profiles;
  for (const auto& [profile_key, profile] : profiles) {
    if (!profile || !favorite_profiles.insert(profile).second) {
      continue;
    }
    Browser* favorites =
        TangentPresenterManager::GetInstance()->GetFavoritesBrowser(profile);
    for (int index = 0;
         favorites && index < favorites->tab_strip_model()->count(); ++index) {
      content::WebContents* contents =
          favorites->tab_strip_model()->GetWebContentsAt(index);
      const std::string id = IdOf(contents);
      if (id.empty()) {
        AddError(&result, "live favorites-host tab lacks TangentTabId");
        continue;
      }
      live_by_profile[profile].push_back(
          LiveInstance{contents, favorites, std::string(), true});
    }
  }

  for (const auto& [profile, instances] : live_by_profile) {
    std::map<std::string, size_t> cardinality;
    for (const LiveInstance& instance : instances) {
      ++cardinality[IdOf(instance.contents)];
    }
    for (const auto& [id, count] : cardinality) {
      if (count > 1) {
        AddError(&result,
                 base::StrCat({"duplicate live TangentTabId ", id,
                               " count=", base::NumberToString(count)}));
      }
    }
  }

  for (const ViewportRecord& viewport : snapshot.viewports) {
    if (viewport.native_presentation_verification ==
        NativePresentationVerification::kUnverified) {
      AddError(&result, base::StrCat({"viewport ", viewport.id.value(),
                                      " native presentation is unverified"}));
    }
    const SpaceRecord* committed = nullptr;
    if (viewport.committed_space_id) {
      auto it = spaces.find(viewport.committed_space_id->value());
      if (it == spaces.end()) {
        AddError(&result,
                 base::StrCat({"committed viewport references missing space ",
                               viewport.committed_space_id->value()}));
      } else {
        committed = it->second;
        if (committed->host &&
            !service->SpaceHostBrowser(committed->id.value())) {
          AddError(&result,
                   base::StrCat({"bound host does not resolve for space ",
                                 committed->id.value()}));
        }
      }
    }

    if (viewport.displayed &&
        !std::holds_alternative<RemoteActive>(*viewport.displayed)) {
      if (!committed) {
        AddError(&result, "display claim exists without committed space");
      } else {
        Profile* profile = profiles[committed->profile_key.value()];
        Browser* space_host = service->SpaceHostBrowser(committed->id.value());
        Browser* favorites_host =
            profile
                ? TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
                      profile)
                : nullptr;
        for (const DisplayedTab* displayed : viewport.all_displayed_tabs()) {
          Browser* claimed_host =
              displayed->is_favorite ? favorites_host : space_host;
          if (!Resolve(claimed_host, displayed->tab_id)) {
            AddError(&result,
                     base::StrCat({"viewport ", viewport.id.value(),
                                   " claim does not resolve in claimed host ",
                                   displayed->tab_id.value()}));
          }
        }
      }
    }

    TangentBrowserView* view = ViewForViewport(viewport.id.value());
    TransplantController* transplant =
        view ? view->transplant_controller() : nullptr;
    const size_t pane_count = transplant ? transplant->pane_count() : 0;
    if (!viewport.displayed ||
        (viewport.displayed &&
         std::holds_alternative<RemoteActive>(*viewport.displayed))) {
      if (pane_count != 0) {
        AddError(&result,
                 base::StrCat({"viewport ", viewport.id.value(),
                               " non-content presentation has panes"}));
      }
      continue;
    }
    if (!transplant) {
      AddError(&result,
               base::StrCat({"viewport ", viewport.id.value(),
                             " has display claim without transplant"}));
      continue;
    }
    if (const auto* single = std::get_if<DisplayedTab>(&*viewport.displayed)) {
      content::WebContents* expected =
          service->DisplayedContents(viewport.id.value());
      if (pane_count != 1 || transplant->pane_contents(0) != expected ||
          !transplant->pane_is_attached(0)) {
        AddError(&result,
                 base::StrCat({"viewport ", viewport.id.value(),
                               " single attachment disagrees with display ",
                               single->tab_id.value()}));
      }
    } else {
      const std::optional<std::array<content::WebContents*, 2>> expected =
          service->DisplayedSplitContents(viewport.id.value());
      if (!expected || pane_count != 2 ||
          transplant->pane_contents(0) != (*expected)[0] ||
          transplant->pane_contents(1) != (*expected)[1] ||
          !transplant->pane_is_attached(0) ||
          !transplant->pane_is_attached(1)) {
        AddError(&result,
                 base::StrCat({"viewport ", viewport.id.value(),
                               " split attachments disagree with display"}));
      }
    }
  }

  std::set<Profile*> checked_favorites;
  std::map<Profile*, std::map<std::string, size_t>> favorite_row_counts;
  for (const SpaceRecord& space : snapshot.spaces) {
    Profile* profile = profiles[space.profile_key.value()];
    if (!profile) {
      continue;
    }
    TangentSavedTabBridge* bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    if (!bridge || !bridge->ready()) {
      continue;
    }
    std::vector<TangentSavedTabBridge::Row> rows =
        bridge->RowsForSpace(base::Uuid::ParseLowercase(space.id.value()));
    if (checked_favorites.insert(profile).second) {
      std::vector<TangentSavedTabBridge::Row> favorites =
          bridge->FavoriteRows();
      for (const TangentSavedTabBridge::Row& favorite : favorites) {
        if (!favorite.is_folder && favorite.tab_id.is_valid()) {
          ++favorite_row_counts[profile][favorite.tab_id.AsLowercaseString()];
        }
      }
      rows.insert(rows.end(), favorites.begin(), favorites.end());
    }
    for (const TangentSavedTabBridge::Row& row : rows) {
      if (row.is_folder || !row.tab_id.is_valid()) {
        continue;
      }
      const std::string id = row.tab_id.AsLowercaseString();
      for (const LiveInstance& instance : live_by_profile[profile]) {
        if (IdOf(instance.contents) != id) {
          continue;
        }
        const bool correct =
            row.is_favorite
                ? instance.favorite
                : (!instance.favorite && instance.space_id == space.id.value());
        if (!correct) {
          AddError(&result,
                   base::StrCat({"saved row ", row.saved_id.AsLowercaseString(),
                                 " live instance is in wrong host class"}));
        }
      }
    }
  }
  for (const auto& [profile, instances] : live_by_profile) {
    for (const LiveInstance& instance : instances) {
      if (!instance.favorite) {
        continue;
      }
      const std::string id = IdOf(instance.contents);
      const size_t row_count = favorite_row_counts[profile][id];
      if (row_count != 1u) {
        AddError(&result,
                 base::StrCat({"favorites-host tab ", id, " has ",
                               base::NumberToString(row_count),
                               " favorite rows; expected exactly one"}));
      }
    }
  }

  return result;
}

// static
TangentInvariantResult TangentDevToolsDockInvariants::Check() {
  TangentInvariantResult result;
  for (const DisplayContext& context :
       DisplayContextRegistry::GetInstance()->All()) {
    TangentBrowserView* view = context.viewport_id.empty()
                                   ? nullptr
                                   : ViewForViewport(context.viewport_id);
    TangentDevToolsDockPresenter* presenter =
        view ? view->devtools_dock_presenter() : nullptr;
    TransplantController* transplant =
        view ? view->transplant_controller() : nullptr;
    if (!presenter) {
      continue;
    }
    for (int pane = 0; pane < 2; ++pane) {
      content::WebContents* frontend = presenter->BoundFrontendContents(pane);
      if (!frontend) {
        views::WebView* endpoint = presenter->web_view_for_testing(pane);
        if (endpoint && endpoint->GetVisible()) {
          AddError(&result,
                   base::StrCat({"viewport ", context.viewport_id,
                                 " empty dock endpoint remains visible pane=",
                                 base::NumberToString(pane)}));
        }
        continue;
      }
      content::WebContents* inspected = presenter->BoundInspectedContents(pane);
      const DevToolsDockAttachmentReceipt receipt = presenter->VerifyPane(pane);
      if (!receipt.verified()) {
        AddError(&result, base::StrCat({"viewport ", context.viewport_id,
                                        " dock receipt failed pane=",
                                        base::NumberToString(pane)}));
      }
      if (!transplant || transplant->pane_contents(pane) != inspected) {
        AddError(&result, base::StrCat({"viewport ", context.viewport_id,
                                        " dock inspected pane mismatch pane=",
                                        base::NumberToString(pane)}));
        continue;
      }
      const DisplayContext presenting =
          DisplayContextRegistry::GetInstance()->ForContents(inspected);
      if (presenting.viewport_browser != context.viewport_browser ||
          presenting.contents != inspected) {
        AddError(
            &result,
            base::StrCat({"viewport ", context.viewport_id,
                          " dock inspected contents not displayed by pane=",
                          base::NumberToString(pane)}));
      }
      DevToolsWindow* window =
          DevToolsWindow::GetInstanceForInspectedWebContents(inspected);
      DevToolsContentsResizingStrategy strategy;
      if (!window || DevToolsWindow::GetInTabWebContents(
                         inspected, &strategy) != frontend) {
        AddError(&result, base::StrCat({"viewport ", context.viewport_id,
                                        " dock frontend has no matching live "
                                        "DevToolsWindow pane=",
                                        base::NumberToString(pane)}));
      }
    }
  }
  return result;
}

}  // namespace tangent
