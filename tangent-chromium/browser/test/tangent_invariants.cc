// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tangent_browser_for_interface.h"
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
#include "chrome/browser/devtools/devtools_window.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/exclusive_access/exclusive_access_manager.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/browser/ui/web_modal/browser_window_modal_dialog_delegate.h"
#include "chrome/common/chrome_paths.h"
#include "components/web_modal/web_contents_modal_dialog_host.h"
#include "components/web_modal/web_contents_modal_dialog_manager.h"
#include "content/public/browser/visibility.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_layout.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_devtools_dock_presenter.h"
#include "tangent/browser/ui/views/tangent_peek_presentation.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "ui/views/controls/webview/webview.h"
#include "ui/views/view_utils.h"
#include "ui/views/widget/widget.h"

namespace tangent {
namespace {

using workspace::DisplayedTab;
using workspace::NativePresentationVerification;
using workspace::SpaceRecord;
using workspace::TabId;
using workspace::ViewportRecord;

struct LiveInstance {
  raw_ptr<content::WebContents> contents = nullptr;
  raw_ptr<Browser> host = nullptr;
  std::string space_id;
  bool favorite = false;
};

void AddError(TangentInvariantResult *result, std::string error) {
  result->errors.push_back(std::move(error));
}

std::string IdOf(content::WebContents *contents) {
  const base::Uuid *id = contents ? TangentTabId::Get(contents) : nullptr;
  return id && id->is_valid() ? id->AsLowercaseString() : std::string();
}

content::WebContents *Resolve(Browser *host, const TabId &tab_id) {
  const base::Uuid id = base::Uuid::ParseLowercase(tab_id.value());
  return host && id.is_valid()
             ? TangentTabId::FindInModel(host->tab_strip_model(), id)
             : nullptr;
}

TangentBrowserView *ViewForViewport(const std::string &viewport_id) {
  Browser *browser =
      DisplayContextRegistry::GetInstance()->ViewportBrowserById(viewport_id);
  BrowserView *view =
      browser ? BrowserView::GetBrowserViewForBrowser(browser) : nullptr;
  return view ? views::AsViewClass<TangentBrowserView>(view) : nullptr;
}

} // namespace

base::DictValue TangentInvariantResult::ToValue() const {
  base::DictValue value;
  value.Set("ok", ok());
  base::ListValue error_values;
  for (const std::string &error : errors) {
    error_values.Append(error);
  }
  value.Set("errors", std::move(error_values));
  return value;
}

// static
TangentInvariantResult TangentInvariants::Check() {
  TangentInvariantResult result;
  TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();
  const workspace::WorkspaceSnapshot snapshot = service->CatalogSnapshot();
  // The authority's own invariants first: the live checks below compare it with
  // Chromium, which only means something when it is self-consistent.
  if (std::string error; !service->state().CheckInvariants(&error)) {
    AddError(&result, "WorkspaceState invariant: " + error);
  }

  std::map<std::string, const SpaceRecord *> spaces;
  for (const SpaceRecord &space : snapshot.spaces) {
    spaces.emplace(space.id.value(), &space);
  }

  std::map<std::string, Profile *> profiles;
  ProfileManager *profile_manager =
      g_browser_process ? g_browser_process->profile_manager() : nullptr;
  base::FilePath user_data_dir;
  if (profile_manager &&
      base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
    for (const SpaceRecord &space : snapshot.spaces) {
      profiles.try_emplace(
          space.profile_key.value(),
          profile_manager->GetProfileByPath(
              user_data_dir.Append(space.profile_key.value())));
    }
  }

  std::map<Profile *, std::vector<LiveInstance>> live_by_profile;
  for (const auto &[space_id, host] : service->LiveSpaceHosts()) {
    if (!host) {
      continue;
    }
    profiles[host->GetProfile()->GetBaseName().AsUTF8Unsafe()] =
        host->GetProfile();
    for (int index = 0; index < host->tab_strip_model()->count(); ++index) {
      content::WebContents *contents =
          host->tab_strip_model()->GetWebContentsAt(index);
      const std::string id = IdOf(contents);
      if (id.empty()) {
        AddError(&result, "live space-host tab lacks TangentTabId");
        continue;
      }
      live_by_profile[host->GetProfile()].push_back(
          LiveInstance{contents, host, space_id, false});
    }
  }

  std::set<Profile *> favorite_profiles;
  for (const auto &[profile_key, profile] : profiles) {
    if (!profile || !favorite_profiles.insert(profile).second) {
      continue;
    }
    Browser *favorites =
        TangentPresenterManager::GetInstance()->GetFavoritesBrowser(profile);
    for (int index = 0;
         favorites && index < favorites->tab_strip_model()->count(); ++index) {
      content::WebContents *contents =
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

  for (const ViewportRecord &viewport : snapshot.viewports) {
    if (viewport.native_presentation_verification ==
        NativePresentationVerification::kUnverified) {
      AddError(&result, base::StrCat({"viewport ", viewport.id.value(),
                                      " native presentation is unverified"}));
    }
    const SpaceRecord *committed = nullptr;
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

    if (viewport.displayed) {
      if (!committed) {
        AddError(&result, "display claim exists without committed space");
      } else {
        Profile *profile = profiles[committed->profile_key.value()];
        Browser *space_host = service->SpaceHostBrowser(committed->id.value());
        Browser *favorites_host =
            profile
                ? TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
                      profile)
                : nullptr;
        for (const DisplayedTab *displayed : viewport.all_displayed_tabs()) {
          Browser *claimed_host =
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

    TangentBrowserView *view = ViewForViewport(viewport.id.value());
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    const size_t pane_count = transplant ? transplant->pane_count() : 0;
    if (!viewport.displayed) {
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
    // Check both routes even when no dialog is open. Chromium can install
    // the owning Browser's delegate independently of native attachment.
    for (int i = 0; i < 2; ++i) {
      auto *page = transplant->pane_contents(i);
      if (!page) {
        continue;
      }
      auto *manager =
          web_modal::WebContentsModalDialogManager::FromWebContents(page);
      auto *owner = TransplantController::OwningBrowserOf(page);
      auto *delegate = owner ? BrowserWindowModalDialogDelegate::From(owner)
                             : nullptr;
      auto *pane = transplant->StockDialogHostFor(page);
      if (!pane || !view->GetWidget() ||
          pane->GetHostView() != view->GetWidget()->GetNativeView() ||
          !delegate || delegate->GetWebContentsModalDialogHost(page) != pane ||
          !manager || !manager->delegate() ||
          manager->delegate()->GetWebContentsModalDialogHost(page) != pane) {
        AddError(&result, base::StrCat({"viewport ", viewport.id.value(),
                                       " modal host disagrees with pane ",
                                       base::NumberToString(i)}));
      }
    }
    if (const auto *single = std::get_if<DisplayedTab>(&*viewport.displayed)) {
      content::WebContents *expected =
          service->DisplayedContents(viewport.id.value());
      if (pane_count != 1 || transplant->pane_contents(0) != expected ||
          !transplant->pane_is_attached(0)) {
        AddError(&result,
                 base::StrCat({"viewport ", viewport.id.value(),
                               " single attachment disagrees with display ",
                               single->tab_id.value()}));
      }
    } else {
      const std::optional<std::array<content::WebContents *, 2>> expected =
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

  std::set<Profile *> checked_favorites;
  std::map<Profile *, std::map<std::string, size_t>> favorite_row_counts;
  for (const SpaceRecord &space : snapshot.spaces) {
    Profile *profile = profiles[space.profile_key.value()];
    if (!profile) {
      continue;
    }
    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    if (!bridge || !bridge->ready()) {
      continue;
    }
    std::vector<TangentSavedTabBridge::Row> rows =
        bridge->RowsForSpace(base::Uuid::ParseLowercase(space.id.value()));
    if (checked_favorites.insert(profile).second) {
      std::vector<TangentSavedTabBridge::Row> favorites =
          bridge->FavoriteRows();
      for (const TangentSavedTabBridge::Row &favorite : favorites) {
        if (!favorite.is_folder && favorite.tab_id.is_valid()) {
          ++favorite_row_counts[profile][favorite.tab_id.AsLowercaseString()];
        }
      }
      rows.insert(rows.end(), favorites.begin(), favorites.end());
    }
    for (const TangentSavedTabBridge::Row &row : rows) {
      if (row.is_folder || !row.tab_id.is_valid()) {
        continue;
      }
      const std::string id = row.tab_id.AsLowercaseString();
      for (const LiveInstance &instance : live_by_profile[profile]) {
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
  for (const auto &[profile, instances] : live_by_profile) {
    for (const LiveInstance &instance : instances) {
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

  // Peek is a separate bidirectional physical invariant. Keep this beside,
  // and not inside, the unchanged favorites-host exact-row invariant above:
  // a parked Peek still has no native projection, but its host/tab/anchor
  // ownership chain must remain complete in both directions.
  const std::vector<TangentPresenterManager::PeekHostBinding> peek_hosts =
      TangentPresenterManager::GetInstance()->PeekHostBindings();
  std::vector<Browser *> live_role_peek_hosts;
  for (BrowserWindowInterface *window : GetAllBrowserWindowInterfaces()) {
    Browser *browser = window && !window->IsDeleteScheduled()
                           ? tangent::BrowserForInterface(window)
                           : nullptr;
    const InternalBrowserInfo *role =
        browser ? GetInternalBrowserInfo(browser->GetSessionID().id())
                : nullptr;
    // A hidden host must stay hidden even during a native fullscreen
    // transition. Its active tab can be attached to a different window.
    if (browser && IsInternalBrowser(browser)) {
      auto *frame = BrowserView::GetBrowserViewForBrowser(browser);
      auto *manager = ExclusiveAccessManager::From(browser);
      if ((frame && frame->GetWidget() && frame->GetWidget()->IsVisible()) ||
          (manager && manager->fullscreen_controller()
                          ->IsWindowFullscreenForTabOrPending())) {
        AddError(&result, base::StrCat({"internal host ",
            base::NumberToString(browser->GetSessionID().id()),
            " is visible or owns tab fullscreen"}));
      }
    }
    if (role && role->role == InternalBrowserRole::kPeek) {
      live_role_peek_hosts.push_back(browser);
      profiles[browser->GetProfile()->GetBaseName().AsUTF8Unsafe()] =
          browser->GetProfile();
    }
  }
  std::map<std::string, std::map<std::string, size_t>> peek_id_counts;
  for (const workspace::PeekRecord &peek : snapshot.peeks) {
    const std::string profile_key = peek.anchor.profile_key.value();
    Profile *profile = profiles[profile_key];
    Browser *host =
        TangentPresenterManager::GetInstance()->ResolvePeekHost(peek.peek_host_incarnation);
    const size_t registry_matches = std::ranges::count_if(
        peek_hosts, [&](const TangentPresenterManager::PeekHostBinding &entry) {
          return entry.handle == peek.peek_host_incarnation &&
                 entry.anchor == peek.anchor &&
                 entry.generation == peek.generation;
        });
    if (registry_matches != 1u || !profile || !host ||
        host->GetProfile() != profile) {
      AddError(&result, base::StrCat({"Peek ", peek.peek_tab_id.value(),
                                      " host ownership chain is incomplete"}));
      continue;
    }
    const InternalBrowserInfo *role =
        GetInternalBrowserInfo(host->GetSessionID().id());
    if (!role || role->role != InternalBrowserRole::kPeek ||
        role->peek_anchor_tab_id != peek.anchor.anchor_tab_id.value() ||
        role->peek_generation != peek.generation ||
        host->tab_strip_model()->count() != 1) {
      AddError(&result, base::StrCat({"Peek ", peek.peek_tab_id.value(),
                                      " host role/cardinality disagrees"}));
    }
    content::WebContents *contents = Resolve(host, peek.peek_tab_id);
    if (!contents || IdOf(contents) != peek.peek_tab_id.value()) {
      AddError(&result, base::StrCat({"Peek ", peek.peek_tab_id.value(),
                                      " exact tab does not resolve"}));
    }
    if (peek.peek_tab_id == peek.anchor.anchor_tab_id) {
      AddError(&result, base::StrCat({"Peek ", peek.peek_tab_id.value(),
                                      " reuses its anchor identity"}));
    }
    ++peek_id_counts[profile_key][peek.peek_tab_id.value()];

    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(profile);
    size_t anchor_rows = 0;
    size_t peek_rows = 0;
    if (bridge && bridge->ready()) {
      for (const TangentSavedTabBridge::Row &row : bridge->FavoriteRows()) {
        anchor_rows +=
            row.saved_id.AsLowercaseString() == peek.anchor_saved_id.value() &&
            row.tab_id.AsLowercaseString() == peek.anchor.anchor_tab_id.value();
        peek_rows += row.tab_id.AsLowercaseString() == peek.peek_tab_id.value();
      }
      for (const SpaceRecord &space : snapshot.spaces) {
        if (space.profile_key.value() != profile_key) {
          continue;
        }
        for (const TangentSavedTabBridge::Row &row : bridge->RowsForSpace(
                 base::Uuid::ParseLowercase(space.id.value()))) {
          peek_rows +=
              row.tab_id.AsLowercaseString() == peek.peek_tab_id.value();
        }
      }
    }
    if (anchor_rows != 1u || peek_rows != 0u) {
      AddError(&result,
               base::StrCat({"Peek ", peek.peek_tab_id.value(), " has ",
                             base::NumberToString(anchor_rows),
                             " exact anchor rows and ",
                             base::NumberToString(peek_rows),
                             " durable Peek rows"}));
    }
    const size_t ordinary_instances = std::ranges::count_if(
        live_by_profile[profile], [&](const LiveInstance &instance) {
          return IdOf(instance.contents) == peek.peek_tab_id.value();
        });
    if (ordinary_instances != 0u) {
      AddError(&result, base::StrCat({"Peek ", peek.peek_tab_id.value(),
                                      " leaked into an ordinary host"}));
    }

    const std::optional<workspace::PeekPlacement> placement =
        service->state().PlacementForPeek(peek.anchor);
    size_t attachments = 0;
    size_t projections = 0;
    bool exact_placement = true;
    for (const ViewportRecord &viewport : snapshot.viewports) {
      TangentBrowserView *view = ViewForViewport(viewport.id.value());
      TransplantController *transplant =
          view ? view->transplant_controller() : nullptr;
      if (transplant) {
        PeekOverlayPresenter *presenter = transplant->peek_presenter();
        if (!presenter || !presenter->is_attached()) {
          presenter = nullptr;
        }
        if (presenter) {
          const PeekAttachmentTarget &attached = presenter->target();
          if (attached.generation == peek.generation &&
              attached.anchor_tab_id ==
                  TangentTabId::ToBytes(base::Uuid::ParseLowercase(
                      peek.anchor.anchor_tab_id.value())) &&
              attached.peek_tab_id ==
                  TangentTabId::ToBytes(
                      base::Uuid::ParseLowercase(peek.peek_tab_id.value()))) {
            ++attachments;
            const std::optional<TangentPeekPresentation::GeometryReceipt>
                geometry = view->peek_presentation().bounds();
            exact_placement &=
                placement && placement->viewport_id == viewport.id &&
                attached.home == host && attached.contents == contents &&
                geometry && presenter->bounds() == geometry->bounds &&
                presenter->corner_radius() == geometry->corner_radius;
          }
        }
      }
      if (viewport.displayed) {
        if (const auto *split =
                std::get_if<workspace::DisplayedSplit>(&*viewport.displayed)) {
          exact_placement &= std::ranges::none_of(
              split->panes, [&](const workspace::DisplayedTab &pane) {
                return pane.is_favorite ||
                       pane.tab_id == peek.anchor.anchor_tab_id;
              });
        }
      }
      if (!view) {
        continue;
      }
      if (const std::optional<TangentTabsProjection::PeekProjectionReceipt>&
              projected = view->tabs_projection().peek_projection();
          projected) {
        if (projected->generation == peek.generation &&
            projected->anchor_tab_id ==
                TangentTabId::ToBytes(base::Uuid::ParseLowercase(
                    peek.anchor.anchor_tab_id.value())) &&
            projected->peek_tab_id ==
                TangentTabId::ToBytes(
                    base::Uuid::ParseLowercase(peek.peek_tab_id.value()))) {
          ++projections;
          exact_placement &= placement &&
                             placement->viewport_id == viewport.id &&
                             projected->profile_key == profile_key;
        }
      }
    }
    const size_t expected_visible =
        peek.phase == workspace::PeekPhase::kLive && placement ? 1u : 0u;
    // The hidden requirement binds Live-Parked only: an OPENING contents runs
    // visible-but-unattached so its renderer loads at foreground priority;
    // attachment-absence above is what Opening must prove.
    const bool must_be_hidden =
        peek.phase == workspace::PeekPhase::kLive && !placement;
    if (attachments != expected_visible || projections != expected_visible ||
        !exact_placement ||
        (must_be_hidden && contents &&
         contents->GetVisibility() != content::Visibility::HIDDEN)) {
      AddError(
          &result,
          base::StrCat({"Peek ", peek.peek_tab_id.value(), " has ",
                        base::NumberToString(attachments), " attachments and ",
                        base::NumberToString(projections),
                        " projections; expected ",
                        base::NumberToString(expected_visible)}));
    }
  }
  for (Browser *role_host : live_role_peek_hosts) {
    const InternalBrowserInfo *role =
        GetInternalBrowserInfo(role_host->GetSessionID().id());
    const size_t registry_entries =
        std::ranges::count_if(peek_hosts, [role_host](const auto &entry) {
          return entry.browser == role_host;
        });
    if (role && !role->peek_bound()) {
      // An UNBOUND kPeek Browser is legal in exactly one shape: its profile's
      // armed spare — one blank tab, no registry entry, no logical record.
      // Anything else is a leaked or half-built host.
      const bool is_spare =
          TangentPresenterManager::GetInstance()->SparePeekHostFor(
              role_host->GetProfile()) == role_host;
      if (!is_spare || registry_entries != 0u ||
          role_host->tab_strip_model()->count() != 1) {
        AddError(
            &result,
            base::StrCat(
                {"unbound kPeek Browser session ",
                 base::NumberToString(role_host->GetSessionID().id()),
                 is_spare ? " (the spare)" : " (not a spare)", " has ",
                 base::NumberToString(registry_entries),
                 " registry entries and ",
                 base::NumberToString(role_host->tab_strip_model()->count()),
                 " tabs"}));
      }
      continue;
    }
    const size_t logical_records = std::ranges::count_if(
        snapshot.peeks, [&](const workspace::PeekRecord &peek) {
          return role &&
                 peek.anchor.anchor_tab_id.value() ==
                     role->peek_anchor_tab_id &&
                 peek.generation == role->peek_generation &&
                 TangentPresenterManager::GetInstance()->ResolvePeekHost(
                     peek.peek_host_incarnation) == role_host;
        });
    if (registry_entries == 0u && logical_records == 0u &&
        TangentPresenterManager::GetInstance()->IsPeekHostClosePending(
            role_host)) {
      // Retired: logically gone everywhere, physical close scheduled
      // (deferred past the dismissal's recede-back). The only legal shape
      // for a bound kPeek Browser with no entry.
      continue;
    }
    if (registry_entries != 1u || logical_records != 1u) {
      AddError(
          &result,
          base::StrCat(
              {"live kPeek Browser session ",
               base::NumberToString(role_host->GetSessionID().id()), " has ",
               base::NumberToString(registry_entries), " registry entries and ",
               base::NumberToString(logical_records), " logical records"}));
    }
  }
  for (const TangentPresenterManager::PeekHostBinding &entry : peek_hosts) {
    const size_t records = std::ranges::count_if(
        snapshot.peeks, [&](const workspace::PeekRecord &peek) {
          return peek.peek_host_incarnation == entry.handle &&
                 peek.anchor == entry.anchor &&
                 peek.generation == entry.generation;
        });
    if (records != 1u) {
      AddError(&result,
               base::StrCat({"orphaned parked Peek host handle ",
                             base::NumberToString(entry.handle.value())}));
    }
  }
  // Island recede presentation (sandwich compositing stage 1): the reported
  // island is always flush and the Peek recede is a layer transform. At the
  // two settled edges the transform must be exactly what the last reported
  // recede implies: a viewport with a Live attached Peek whose last receipt
  // is recede 1.0 carries the receded transform on EVERY island content
  // layer; a viewport with no attached Peek and a last receipt of 0.0 (or no
  // receipt) carries identity. Mid-animation values are GPUI's clock and are
  // not judged here.
  for (const ViewportRecord &viewport : snapshot.viewports) {
    TangentBrowserView *view = ViewForViewport(viewport.id.value());
    TangentBrowserViewLayout *layout = view ? view->GetTangentLayout() : nullptr;
    if (!layout) {
      continue;
    }
    TransplantController *transplant = view->transplant_controller();
    PeekOverlayPresenter *presenter =
        transplant ? transplant->peek_presenter() : nullptr;
    const bool attached = presenter && presenter->is_attached();
    const std::optional<TangentPeekPresentation::PresentationReceipt>&
        presentation = view->peek_presentation().presentation();
    const float recede = presentation ? presentation->recede : 0.0f;
    std::optional<float> expected_recede;
    if (attached && recede == 1.0f) {
      expected_recede = 1.0f;
    } else if (!attached && recede == 0.0f) {
      expected_recede = 0.0f;
    }
    if (!expected_recede) {
      continue;
    }
    std::string mismatch;
    if (!layout->VerifyContentRecede(*expected_recede, &mismatch)) {
      AddError(&result,
               base::StrCat({"viewport ", viewport.id.value(),
                             " island recede transform mismatch at recede=",
                             base::NumberToString(*expected_recede), ": ",
                             mismatch}));
    }
  }

  for (const auto &[profile_key, counts] : peek_id_counts) {
    Profile *profile = profiles[profile_key];
    for (const auto &[id, peek_count] : counts) {
      const size_t ordinary_count =
          profile
              ? std::ranges::count_if(live_by_profile[profile],
                                      [&](const LiveInstance &instance) {
                                        return IdOf(instance.contents) == id;
                                      })
              : 0u;
      if (peek_count + ordinary_count != 1u) {
        AddError(
            &result,
            base::StrCat({"profile ", profile_key, " TangentTabId ", id,
                          " has global live cardinality ",
                          base::NumberToString(peek_count + ordinary_count)}));
      }
    }
  }

  return result;
}

// static
TangentInvariantResult TangentDevToolsDockInvariants::Check() {
  TangentInvariantResult result;
  for (const DisplayContext &context :
       DisplayContextRegistry::GetInstance()->All()) {
    TangentBrowserView *view = context.viewport_id.empty()
                                   ? nullptr
                                   : ViewForViewport(context.viewport_id);
    TangentDevToolsDockPresenter *presenter =
        view ? view->devtools_dock_presenter() : nullptr;
    TransplantController *transplant =
        view ? view->transplant_controller() : nullptr;
    if (!presenter) {
      continue;
    }
    for (int pane = 0; pane < 2; ++pane) {
      content::WebContents *frontend = presenter->BoundFrontendContents(pane);
      content::WebContents *toolbox = presenter->BoundToolboxContents(pane);
      for (const auto &[contents, endpoint] :
           {std::pair(frontend, presenter->web_view(pane)),
            std::pair(toolbox, presenter->toolbox_view(pane))}) {
        if (!contents && endpoint && endpoint->GetVisible()) {
          AddError(&result,
                   base::StrCat({"viewport ", context.viewport_id,
                                 " empty dock endpoint remains visible pane=",
                                 base::NumberToString(pane)}));
        }
      }
      if (!frontend && !toolbox) {
        continue;
      }
      content::WebContents *inspected = presenter->BoundInspectedContents(pane);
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
      DevToolsWindow *window =
          DevToolsWindow::GetInstanceForInspectedWebContents(inspected);
      if (!window ||
          (frontend && DevToolsWindow::GetInTabWebContents(
                           inspected, /*out_strategy=*/nullptr) != frontend) ||
          (toolbox && window->tangent_toolbox() != toolbox)) {
        AddError(&result, base::StrCat({"viewport ", context.viewport_id,
                                        " dock frontend has no matching live "
                                        "DevToolsWindow pane=",
                                        base::NumberToString(pane)}));
        continue;
      }
      // The frontend's dock state is the window's side, never its own.
      if (window->IsDocked() != (view->devtools_dock_side() != "undocked")) {
        AddError(&result, base::StrCat({"viewport ", context.viewport_id,
                                        " docked state differs from the "
                                        "window's dock side pane=",
                                        base::NumberToString(pane)}));
      }
    }
  }
  return result;
}

} // namespace tangent
