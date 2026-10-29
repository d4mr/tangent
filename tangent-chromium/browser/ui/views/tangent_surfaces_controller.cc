// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_surfaces_controller.h"

#include <algorithm>
#include <optional>
#include <variant>

#include "base/check.h"
#include "base/logging.h"
#include "build/build_config.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"

#if BUILDFLAG(IS_MAC)
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#endif

namespace tangent {

namespace {

#if BUILDFLAG(IS_MAC)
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
  row.origin = facts.extension_name;
  row.title = facts.title;
  row.primary_label = facts.accept_label;
  row.secondary_label = facts.abort_label;
  for (const surfaces::ExtensionInstallFacts::Permission& permission :
       facts.permissions) {
    row.items.push_back({.kind = kGpuiSurfaceItemExtensionPermission,
                         .text = permission.message});
    for (const std::string& detail : permission.details) {
      row.items.push_back({.kind = kGpuiSurfaceItemExtensionPermissionDetail,
                           .text = detail});
    }
  }
  row.icon_png = facts.icon_png;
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
  row.items.push_back(
      {.kind = kGpuiSurfaceItemChooserEmptyText, .text = facts.no_options_text});
  if (!facts.adapter_message.empty()) {
    row.items.push_back({.kind = kGpuiSurfaceItemChooserAdapterMessage,
                         .text = facts.adapter_message});
  }
  if (!facts.adapter_link_label.empty()) {
    row.items.push_back({.kind = kGpuiSurfaceItemChooserAdapterLink,
                         .text = facts.adapter_link_label});
  }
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
  row.items.push_back(
      {.kind = kGpuiSurfaceItemDownloadSummary, .text = facts.summary});
  if (!facts.detail.empty()) {
    row.items.push_back(
        {.kind = kGpuiSurfaceItemDownloadDetail, .text = facts.detail});
  }
  for (const auto& action : facts.actions) {
    row.items.push_back(
        {.kind = kGpuiSurfaceItemDownloadAction,
         .flags = action.prominent ? kGpuiSurfaceItemProminent : 0u,
         .key = action.key,
         .text = action.label});
  }
  row.flags = facts.scanning ? kGpuiSurfaceDownloadScanning : 0u;
}

void Project(const surfaces::InfoBarFacts& facts, GpuiSurfaceInfo& row) {
  row.kind = GpuiSurfaceKind::kInfoBar;
  row.title = facts.title;
  row.primary_label = facts.ok_label;
  row.secondary_label = facts.cancel_label;
  row.items.push_back(
      {.kind = kGpuiSurfaceItemInfoBarMessage, .text = facts.message});
  if (!facts.link_text.empty()) {
    row.items.push_back(
        {.kind = kGpuiSurfaceItemInfoBarLink, .text = facts.link_text});
  }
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

void Project(const surfaces::PasswordSaveFacts& facts, GpuiSurfaceInfo& row) {
  row.kind = GpuiSurfaceKind::kPasswordSave;
  row.title = facts.title;
  row.origin = facts.origin;
  row.secondary_origin = facts.federation;
  if (!facts.username.empty()) {
    row.items.push_back(
        {.kind = kGpuiSurfaceItemPasswordUsername, .text = facts.username});
  }
  for (const auto& action : facts.actions) {
    row.items.push_back(
        {.kind = kGpuiSurfaceItemPasswordAction,
         .flags = action.prominent ? kGpuiSurfaceItemProminent : 0u,
         .key = action.key,
         .text = action.label});
  }
}

void Project(const surfaces::SadTabFacts& facts, GpuiSurfaceInfo& row) {
  row.kind = GpuiSurfaceKind::kSadTab;
  row.title = facts.title;
  row.primary_label = facts.button_label;
  row.items.push_back(
      {.kind = kGpuiSurfaceItemSadTabMessage, .text = facts.message});
  for (const std::string& line : facts.sub_messages) {
    row.items.push_back(
        {.kind = kGpuiSurfaceItemSadTabSubMessage, .text = line});
  }
  row.items.push_back(
      {.kind = kGpuiSurfaceItemSadTabErrorCode, .text = facts.error_code});
  row.items.push_back(
      {.kind = kGpuiSurfaceItemSadTabLink, .text = facts.link_text});
}

void Project(const surfaces::ContentChipFacts& facts, GpuiSurfaceInfo& row) {
  row.kind = GpuiSurfaceKind::kContentChip;
  row.items.push_back(
      {.kind = kGpuiSurfaceItemChipTooltip, .text = facts.tooltip});
  row.flags = facts.blocked ? kGpuiSurfaceChipBlocked : 0u;
  if (!facts.open) {
    return;
  }
  row.title = facts.title;
  row.primary_label = facts.allow_label;
  row.secondary_label = facts.block_label;
  if (!facts.message.empty()) {
    row.items.push_back(
        {.kind = kGpuiSurfaceItemChipMessage, .text = facts.message});
  }
  for (const auto& entry : facts.entries) {
    row.items.push_back({.kind = kGpuiSurfaceItemChipEntry,
                         .key = entry.key,
                         .text = entry.title});
  }
  if (!facts.manage_label.empty()) {
    row.items.push_back(
        {.kind = kGpuiSurfaceItemChipManage, .text = facts.manage_label});
  }
  if (!facts.done_label.empty()) {
    row.items.push_back(
        {.kind = kGpuiSurfaceItemChipDone, .text = facts.done_label});
  }
  row.flags |= kGpuiSurfaceChipOpen |
               (facts.allowed ? kGpuiSurfaceChipAllowed : 0u) |
               (facts.allow_selected ? kGpuiSurfaceChipAllowSelected : 0u) |
               (facts.modifiable ? kGpuiSurfaceChipModifiable : 0u);
}
#endif  // BUILDFLAG(IS_MAC)

std::optional<surfaces::SurfaceAction> SurfaceActionFromWire(
    std::string_view wire) {
  if (wire == "allow") {
    return surfaces::SurfaceAction::kAllow;
  }
  if (wire == "allow_once") {
    return surfaces::SurfaceAction::kAllowOnce;
  }
  if (wire == "deny") {
    return surfaces::SurfaceAction::kDeny;
  }
  if (wire == "dismiss") {
    return surfaces::SurfaceAction::kDismiss;
  }
  if (wire == "choose") {
    return surfaces::SurfaceAction::kChoose;
  }
  if (wire == "rescan") {
    return surfaces::SurfaceAction::kRescan;
  }
  if (wire == "open_settings") {
    return surfaces::SurfaceAction::kOpenSettings;
  }
  if (wire == "sign_in") {
    return surfaces::SurfaceAction::kSignIn;
  }
  if (wire == "follow_link") {
    return surfaces::SurfaceAction::kFollowLink;
  }
  if (wire == "find") {
    return surfaces::SurfaceAction::kFind;
  }
  if (wire == "find_next") {
    return surfaces::SurfaceAction::kFindNext;
  }
  if (wire == "find_previous") {
    return surfaces::SurfaceAction::kFindPrevious;
  }
  if (wire == "open") {
    return surfaces::SurfaceAction::kOpen;
  }
  if (wire == "close") {
    return surfaces::SurfaceAction::kClose;
  }
  if (wire == "done") {
    return surfaces::SurfaceAction::kDone;
  }
  return std::nullopt;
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
    projected.push_back({split->at(0), Pane::kLeading});
    projected.push_back({split->at(1), Pane::kTrailing});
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
  for (const Projected& projected : ProjectedContents()) {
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
        case Pane::kPeek:
          row.pane = kGpuiSurfacePanePeek;
          break;
      }
      std::visit([&row](const auto& facts) { Project(facts, row); },
                 surface.facts);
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
  if (std::ranges::any_of(ProjectedContents(),
                          [contents](const Projected& projected) {
                            return projected.contents == contents;
                          })) {
    Refresh();
  }
}

}  // namespace tangent
