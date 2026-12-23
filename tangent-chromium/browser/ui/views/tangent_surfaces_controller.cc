// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_surfaces_controller.h"

#include <algorithm>
#include <optional>
#include <variant>

#include "base/check.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/task/sequenced_task_runner.h"
#include "build/build_config.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"

#if BUILDFLAG(IS_MAC)
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#endif

namespace tangent {

namespace {

#if BUILDFLAG(IS_MAC)
void AddText(GpuiSurfaceInfo& row, uint32_t kind, const std::string& text) {
  row.items.push_back({.kind = kind, .text = text});
}

// Chromium's optional lines: "" means it has none.
void AddTextIfAny(GpuiSurfaceInfo& row,
                  uint32_t kind,
                  const std::string& text) {
  if (!text.empty()) {
    AddText(row, kind, text);
  }
}

void AddButtons(GpuiSurfaceInfo& row,
                uint32_t kind,
                const std::vector<surfaces::SurfaceButton>& buttons) {
  for (const surfaces::SurfaceButton& button : buttons) {
    row.items.push_back(
        {.kind = kind,
         .flags = button.prominent ? kGpuiSurfaceItemProminent : 0u,
         .key = button.key,
         .text = button.label});
  }
}

// One projection per fact kind onto the generic FFI row (tangent_gpui.h
// documents how each kind reads the row).
void Project(const surfaces::PermissionPromptFacts& facts,
             GpuiSurfaceInfo& row) {
  row.kind = GpuiSurfaceKind::kPermission;
  row.origin = facts.origin;
  row.secondary_origin = facts.embedding_origin;
  for (const surfaces::PermissionRequestFacts& request : facts.requests) {
    row.items.push_back({.kind = static_cast<uint32_t>(request.kind),
                         .text = request.chromium_name});
  }
  row.flags =
      (facts.allow_once_available ? kGpuiSurfacePermissionAllowOnce : 0u) |
      (facts.quiet ? kGpuiSurfacePermissionQuiet : 0u);
}

void Project(const surfaces::ExtensionInstallFacts& facts,
             GpuiSurfaceInfo& row) {
  row.kind = GpuiSurfaceKind::kExtensionInstall;
  using Phase = surfaces::ExtensionInstallFacts::Phase;
  switch (facts.phase) {
    case Phase::kPrompt:
      break;
    case Phase::kInstalling:
      row.flags = kGpuiSurfaceExtensionInstalling;
      break;
    case Phase::kInstalled:
      row.flags = kGpuiSurfaceExtensionInstalled;
      break;
    case Phase::kFailed:
      row.flags = kGpuiSurfaceExtensionFailed;
      break;
  }
  row.origin = facts.extension_name;
  row.title = facts.title;
  row.primary_label = facts.accept_label;
  row.secondary_label = facts.abort_label;
  for (const surfaces::ExtensionInstallFacts::Permission& permission :
       facts.permissions) {
    AddText(row, kGpuiSurfaceItemExtensionPermission, permission.message);
    for (const std::string& detail : permission.details) {
      AddText(row, kGpuiSurfaceItemExtensionPermissionDetail, detail);
    }
  }
  row.icon_png = facts.icon_png;
}

void Project(const surfaces::FedCmFacts& facts, GpuiSurfaceInfo& row) {
  row.kind = GpuiSurfaceKind::kFedCm;
  row.flags = static_cast<uint32_t>(facts.state) |
              (facts.context << kGpuiSurfaceSignInContextShift);
  row.origin = facts.site;
  row.secondary_origin = facts.embedder;
  row.icon_png = facts.site_icon_png;
  row.items.push_back({.kind = kGpuiSurfaceItemSignInProvider,
                       .text = facts.provider,
                       .png = facts.provider_icon_png});
  for (const auto& account : facts.accounts) {
    row.items.push_back(
        {.kind = kGpuiSurfaceItemSignInAccount,
         .flags = account.last_used ? kGpuiSurfaceItemLastUsed : 0u,
         .key = account.key,
         .text = account.name,
         .png = account.picture_png});
    AddTextIfAny(row, kGpuiSurfaceItemSignInAddress, account.address);
    AddTextIfAny(row, kGpuiSurfaceItemSignInAt, account.provider);
  }
  for (uint32_t field : facts.shares) {
    row.items.push_back(
        {.kind = kGpuiSurfaceItemSignInShares, .flags = field});
  }
  const auto answer = [&row](uint32_t kind, uint64_t key,
                             const std::string& text = {}) {
    if (key) {
      row.items.push_back({.kind = kind, .key = key, .text = text});
    }
  };
  answer(kGpuiSurfaceItemSignInPrivacy, facts.privacy_key);
  answer(kGpuiSurfaceItemSignInTerms, facts.terms_key);
  answer(kGpuiSurfaceItemSignInContinue, facts.continue_key, facts.first_name);
  for (const auto& login : facts.logins) {
    answer(kGpuiSurfaceItemSignInLogin, login.key, login.provider);
  }
  for (const auto& other : facts.others) {
    answer(kGpuiSurfaceItemSignInOther, other.key, other.provider);
  }
  answer(kGpuiSurfaceItemSignInDetails, facts.details_key);
}

void Project(const surfaces::DeviceChooserFacts& facts, GpuiSurfaceInfo& row) {
  using Adapter = surfaces::DeviceChooserFacts::Adapter;
  row.kind = GpuiSurfaceKind::kDeviceChooser;
  row.title = facts.title;
  row.primary_label = facts.ok_label;
  row.secondary_label = facts.cancel_label;
  for (const surfaces::DeviceChooserFacts::Option& option : facts.options) {
    uint32_t flags = (option.connected ? kGpuiSurfaceItemConnected : 0u) |
                     (option.paired ? kGpuiSurfaceItemPaired : 0u);
    if (option.signal_level >= 0 && option.signal_level <= 4) {
      flags |= static_cast<uint32_t>(option.signal_level + 1)
               << kGpuiSurfaceItemSignalShift;
    }
    row.items.push_back({.kind = kGpuiSurfaceItemChooserOption,
                         .flags = flags,
                         .key = option.key,
                         .text = option.label});
  }
  AddText(row, kGpuiSurfaceItemChooserEmptyText, facts.no_options_text);
  AddTextIfAny(row, kGpuiSurfaceItemChooserAdapterMessage,
               facts.adapter_message);
  AddTextIfAny(row, kGpuiSurfaceItemChooserAdapterLink,
               facts.adapter_link_label);
  row.flags =
      (facts.multiple ? kGpuiSurfaceChooserMultiple : 0u) |
      (facts.choosable ? kGpuiSurfaceChooserChoosable : 0u) |
      (facts.ok_without_choice ? kGpuiSurfaceChooserOkWithoutChoice : 0u) |
      (facts.rescan_available ? kGpuiSurfaceChooserRescan : 0u) |
      (facts.searching ? kGpuiSurfaceChooserSearching : 0u) |
      (facts.adapter == Adapter::kOff ? kGpuiSurfaceChooserAdapterOff : 0u) |
      (facts.adapter == Adapter::kUnauthorized
           ? kGpuiSurfaceChooserAdapterUnauthorized
           : 0u);
}

void Project(const surfaces::HttpAuthFacts& facts, GpuiSurfaceInfo& row) {
  row.kind = GpuiSurfaceKind::kHttpAuth;
  row.origin = facts.origin;
  if (facts.saved_key != 0) {
    row.items.push_back({.kind = kGpuiSurfaceItemAuthSavedCredential,
                         .key = facts.saved_key,
                         .text = facts.saved_username});
  }
  row.flags = (facts.proxy ? kGpuiSurfaceAuthProxy : 0u) |
              (facts.not_private ? kGpuiSurfaceAuthNotPrivate : 0u);
}

void Project(const surfaces::DownloadWarningFacts& facts,
             GpuiSurfaceInfo& row) {
  row.kind = GpuiSurfaceKind::kDownloadWarning;
  row.title = facts.file_name;
  AddText(row, kGpuiSurfaceItemDownloadSummary, facts.summary);
  AddTextIfAny(row, kGpuiSurfaceItemDownloadDetail, facts.detail);
  AddButtons(row, kGpuiSurfaceItemDownloadAction, facts.actions);
}

void Project(const surfaces::InfoBarFacts& facts, GpuiSurfaceInfo& row) {
  row.kind = GpuiSurfaceKind::kInfoBar;
  row.title = facts.title;
  row.primary_label = facts.ok_label;
  row.secondary_label = facts.cancel_label;
  AddText(row, kGpuiSurfaceItemInfoBarMessage, facts.message);
  AddTextIfAny(row, kGpuiSurfaceItemInfoBarLink, facts.link_text);
  row.flags = facts.closeable ? kGpuiSurfaceInfoBarCloseable : 0u;
}

void Project(const surfaces::FindFacts& facts, GpuiSurfaceInfo& row) {
  row.kind = GpuiSurfaceKind::kFind;
  row.items.push_back({.kind = kGpuiSurfaceItemFindText,
                       .key = facts.text_serial,
                       .text = facts.text});
  row.items.push_back(
      {.kind = kGpuiSurfaceItemFindFocus, .key = facts.focus_serial});
  if (facts.match_count >= 0 && facts.active_ordinal >= 0) {
    row.items.push_back({.kind = kGpuiSurfaceItemFindMatches,
                         .key = static_cast<uint64_t>(facts.match_count)});
    row.items.push_back({.kind = kGpuiSurfaceItemFindActive,
                         .key = static_cast<uint64_t>(facts.active_ordinal)});
  }
  row.flags = facts.final_update ? kGpuiSurfaceFindFinal : 0u;
}

void Project(const surfaces::AddressSaveFacts& facts, GpuiSurfaceInfo& row) {
  row.kind = GpuiSurfaceKind::kAddressSave;
  row.title = facts.address;
  row.primary_label = facts.phone;
  row.secondary_label = facts.email;
  row.flags = (facts.update ? TANGENT_SURFACE_FLAG_ADDRESS_UPDATE : 0u) |
              (facts.account ? TANGENT_SURFACE_FLAG_ADDRESS_ACCOUNT : 0u) |
              (facts.migration ? TANGENT_SURFACE_FLAG_ADDRESS_MIGRATION : 0u);
  for (const auto& previous : facts.previous) {
    AddText(row, 0, previous);
  }
}

void Project(const surfaces::PasswordSaveFacts& facts, GpuiSurfaceInfo& row) {
  row.kind = GpuiSurfaceKind::kPasswordSave;
  row.title = facts.title;
  row.origin = facts.origin;
  row.secondary_origin = facts.federation;
  AddTextIfAny(row, kGpuiSurfaceItemPasswordUsername, facts.username);
  AddButtons(row, kGpuiSurfaceItemPasswordAction, facts.actions);
}

void Project(const surfaces::SadTabFacts& facts, GpuiSurfaceInfo& row) {
  row.kind = GpuiSurfaceKind::kSadTab;
  row.title = facts.title;
  row.primary_label = facts.button_label;
  AddText(row, kGpuiSurfaceItemSadTabMessage, facts.message);
  for (const std::string& line : facts.sub_messages) {
    AddText(row, kGpuiSurfaceItemSadTabSubMessage, line);
  }
  AddText(row, kGpuiSurfaceItemSadTabErrorCode, facts.error_code);
  AddText(row, kGpuiSurfaceItemSadTabLink, facts.link_text);
}

void Project(const surfaces::ContentChipFacts& facts, GpuiSurfaceInfo& row) {
  row.kind = GpuiSurfaceKind::kContentChip;
  AddText(row, kGpuiSurfaceItemChipTooltip, facts.tooltip);
  if (!facts.open) {
    return;
  }
  row.title = facts.title;
  row.primary_label = facts.allow_label;
  row.secondary_label = facts.block_label;
  AddTextIfAny(row, kGpuiSurfaceItemChipMessage, facts.message);
  for (const auto& entry : facts.entries) {
    row.items.push_back({.kind = kGpuiSurfaceItemChipEntry,
                         .key = entry.key,
                         .text = entry.title});
  }
  AddTextIfAny(row, kGpuiSurfaceItemChipManage, facts.manage_label);
  AddTextIfAny(row, kGpuiSurfaceItemChipDone, facts.done_label);
  row.flags = kGpuiSurfaceChipOpen |
              (facts.allow_selected ? kGpuiSurfaceChipAllowSelected : 0u) |
              (facts.modifiable ? kGpuiSurfaceChipModifiable : 0u);
}
#endif  // BUILDFLAG(IS_MAC)

struct WireAction {
  std::string_view wire;
  surfaces::SurfaceAction action;
};
constexpr WireAction kWireActions[] = {
  {"allow", surfaces::SurfaceAction::kAllow},
  {"allow_once", surfaces::SurfaceAction::kAllowOnce},
  {"deny", surfaces::SurfaceAction::kDeny},
  {"dismiss", surfaces::SurfaceAction::kDismiss},
  {"choose", surfaces::SurfaceAction::kChoose},
  {"rescan", surfaces::SurfaceAction::kRescan},
  {"open_settings", surfaces::SurfaceAction::kOpenSettings},
  {"sign_in", surfaces::SurfaceAction::kSignIn},
  {"follow_link", surfaces::SurfaceAction::kFollowLink},
  {"find", surfaces::SurfaceAction::kFind},
  {"find_next", surfaces::SurfaceAction::kFindNext},
  {"find_previous", surfaces::SurfaceAction::kFindPrevious},
  {"open", surfaces::SurfaceAction::kOpen},
  {"close", surfaces::SurfaceAction::kClose},
  {"done", surfaces::SurfaceAction::kDone},
};

std::optional<surfaces::SurfaceAction> SurfaceActionFromWire(
    std::string_view wire) {
  const auto* it = std::ranges::find(kWireActions, wire, &WireAction::wire);
  if (it == std::ranges::end(kWireActions)) {
    return std::nullopt;
  }
  return it->action;
}

}  // namespace

TangentSurfacesController::TangentSurfacesController(TangentBrowserView* view)
    : view_(view) {
  CHECK(view_);
  surfaces::TangentTabSurfaces::AddObserver(this);
}

TangentSurfacesController::~TangentSurfacesController() {
  surfaces::TangentTabSurfaces::RemoveObserver(this);
}

std::vector<TangentSurfacesController::Projected>
TangentSurfacesController::ProjectedContents() const {
  std::vector<Projected> projected;
  if (view_->viewport_id().empty()) {
    return projected;
  }
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  if (const auto split = service->DisplayedSplitContents(view_->viewport_id())) {
    constexpr std::array slots = {Pane::kLeading, Pane::kTrailing, Pane::kThird, Pane::kFourth};
    for (size_t i = 0; i < split->size(); ++i) {
      projected.push_back({split->at(i), slots.at(i)});
    }
  } else if (content::WebContents* single =
                 service->DisplayedContents(view_->viewport_id())) {
    projected.push_back({single, Pane::kLeading});
  }
  if (const std::optional<TangentBrowserView::AttachedPeek> peek =
          view_->AttachedPeekPage()) {
    projected.push_back({peek->contents, Pane::kPeek});
  }
  return projected;
}

// static
std::vector<surfaces::Surface> TangentSurfacesController::ShownSurfaces(
    const Projected& projected) {
  std::vector<surfaces::Surface> shown =
      surfaces::TangentTabSurfaces::SurfacesOf(projected.contents);
  if (projected.pane == Pane::kPeek) {
    std::erase_if(shown, [](const surfaces::Surface& surface) {
      return !surfaces::RendersOverPeek(surface.facts);
    });
  }
  return shown;
}

void TangentSurfacesController::Refresh() {
#if BUILDFLAG(IS_MAC)
  if (!view_->gpui_handle()) {
    return;
  }
  std::vector<GpuiSurfaceInfo> rows;
  last_projected_contents_.clear();
  for (const Projected& projected : ProjectedContents()) {
    last_projected_contents_.push_back(projected.contents->GetWeakPtr());
    for (const surfaces::Surface& surface : ShownSurfaces(projected)) {
      GpuiSurfaceInfo row;
      row.id = surface.id.value();
      switch (projected.pane) {
        case Pane::kLeading:
          row.pane = kGpuiSurfacePaneLeading;
          break;
        case Pane::kTrailing:
          row.pane = kGpuiSurfacePaneTrailing;
          break;
        case Pane::kThird:
          row.pane = TANGENT_SURFACE_PANE_THIRD;
          break;
        case Pane::kFourth:
          row.pane = TANGENT_SURFACE_PANE_FOURTH;
          break;
        case Pane::kPeek:
          row.pane = kGpuiSurfacePanePeek;
          break;
      }
      std::visit([&row](const auto& facts) { Project(facts, row); },
                 surface.facts);
      if (row.kind == GpuiSurfaceKind::kFedCm) {
        // The page's own icon, as its tab shows it. Not for a frame of
        // another site, whose name the card carries.
        if (row.secondary_origin.empty()) {
          const auto space = TangentWorkspaceService::GetInstance()->FindSpace(
              view_->ActiveSpaceIdString());
          auto icon = browser_view_internal::LiveFaviconPng(
              view_->favicon_controller(), projected.contents,
              !space || space->theme_appearance == 0);
          if (!icon.empty()) {
            row.icon_png = std::move(icon);
          }
        }
        // Never re-enter the controller during registration or an FFI push.
        // Both the presenter and the sheet can change before this runs.
        base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
            FROM_HERE, base::BindOnce(
                [](base::WeakPtr<TangentSurfacesController> self,
                   base::WeakPtr<content::WebContents> page,
                   surfaces::SurfaceId id) {
                  if (self && page &&
                      DisplayContextRegistry::GetInstance()
                              ->ForContents(page.get()).viewport_id ==
                          self->view_->viewport_id() &&
                      !self->view_->viewport_id().empty()) {
                    surfaces::TangentTabSurfaces::Projected(page.get(), id);
                  }
                },
                weak_factory_.GetWeakPtr(), projected.contents->GetWeakPtr(),
                surface.id));
      }
      rows.push_back(std::move(row));
    }
  }
  SetSurfacesGpuiMac(view_->gpui_handle(), rows);
#endif
}

void TangentSurfacesController::HandleSurfaceAction(
    uint64_t surface_id,
    std::string_view action,
    std::vector<uint64_t> choices,
    std::optional<surfaces::Credentials> credentials,
    std::optional<surfaces::FindQuery> query) {
  const std::optional<surfaces::SurfaceAction> parsed =
      SurfaceActionFromWire(action);
  if (!parsed) {
    VLOG(1) << "tangent-surfaces: unknown action '" << action << "'";
    return;
  }
  if ((*parsed == surfaces::SurfaceAction::kChoose) == choices.empty()) {
    VLOG(1) << "tangent-surfaces: '" << action << "' with "
            << choices.size() << " choices dropped";
    return;
  }
  if ((*parsed == surfaces::SurfaceAction::kSignIn) != credentials.has_value()) {
    VLOG(1) << "tangent-surfaces: '" << action << "' with"
            << (credentials ? "" : "out") << " credentials dropped";
    return;
  }
  if ((*parsed == surfaces::SurfaceAction::kFind) != query.has_value()) {
    VLOG(1) << "tangent-surfaces: '" << action << "' with"
            << (query ? "" : "out") << " a query dropped";
    return;
  }
  const surfaces::SurfaceAnswer answer =
      credentials ? surfaces::SurfaceAnswer(std::move(*credentials))
      : query     ? surfaces::SurfaceAnswer(std::move(*query))
                  : surfaces::SurfaceAnswer(*parsed, std::move(choices));
  const surfaces::SurfaceId id(surface_id);
  for (const Projected& projected : ProjectedContents()) {
    const bool owns = std::ranges::any_of(
        ShownSurfaces(projected),
        [&id](const surfaces::Surface& s) { return s.id == id; });
    if (owns) {
      if (!surfaces::TangentTabSurfaces::Dispatch(projected.contents, id,
                                                  answer)) {
        VLOG(1) << "tangent-surfaces: surface " << surface_id
                << " rejected action '" << action << "'";
      }
      return;
    }
  }
  VLOG(1) << "tangent-surfaces: action for surface " << surface_id
          << " not shown in this window";
}

void TangentSurfacesController::OnTabSurfacesChanged(
    content::WebContents* contents) {
  // A contents this window last pushed has died. Refresh after the
  // destruction unwinds rather than re-entering the projection from inside a
  // WebContents destructor; one pending task covers any burst.
  if (std::ranges::any_of(
          last_projected_contents_,
          [](const base::WeakPtr<content::WebContents>& last) {
            return !last;
          })) {
    if (!refresh_pending_) {
      refresh_pending_ = true;
      base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE, base::BindOnce(
                         [](base::WeakPtr<TangentSurfacesController> self) {
                           if (self) {
                             self->refresh_pending_ = false;
                             self->Refresh();
                           }
                         },
                         weak_factory_.GetWeakPtr()));
    }
    return;
  }
  if (std::ranges::any_of(ProjectedContents(),
                          [contents](const Projected& projected) {
                            return projected.contents == contents;
                          })) {
    Refresh();
  }
}

}  // namespace tangent
