// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/profile_directory.h"
#include "tangent/browser/sync/tangent_account_mac.h"
#include "tangent/browser/ui/views/tangent_archive_controller.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/update/tangent_updater_mac.h"

#include "base/functional/callback_helpers.h"
#include "base/json/json_writer.h"
#include "base/task/bind_post_task.h"
#include "chrome/browser/profiles/delete_profile_helper.h"
#include "chrome/browser/profiles/profile_avatar_icon_util.h"
#include "chrome/browser/profiles/profile_metrics.h"
#include "chrome/browser/profiles/profiles_state.h"
#include "components/viz/common/frame_timing_details.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_context_menus.h"
#include "tangent/browser/ui/views/tangent_extensions_controller.h"
#include "tangent/browser/ui/views/tangent_history_controller.h"
#include "tangent/browser/ui/views/tangent_media_controller.h"
#include "tangent/browser/ui/views/tangent_peek_presentation.h"
#include "tangent/browser/ui/views/tangent_saved_data_controller.h"
#include "tangent/browser/ui/views/tangent_saved_tabs_controller.h"
#include "tangent/browser/ui/views/tangent_settings_controller.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"
#include "ui/compositor/compositor.h"

namespace tangent {

using browser_view_internal::DevToolsDockSideIndex;
using browser_view_internal::FindGeneration;
using browser_view_internal::FindLoadedSpaceProfile;
using browser_view_internal::InsertAnchor;
using browser_view_internal::LoadedSpaceProfiles;
using browser_view_internal::ParseInsertAnchor;
using browser_view_internal::ParsePeekCommandTarget;
using browser_view_internal::ParseSavedTarget;
using browser_view_internal::ParseTabTarget;
using browser_view_internal::SavedInsertBefore;
using browser_view_internal::VisibleProfiles;
using browser_view_internal::kDevToolsDockSides;

namespace {

std::vector<TangentContextMenus::TabMenuTarget> ParseSidebarTargets(
    const std::string& space_id,
    const base::ListValue& rows) {
  std::vector<TangentContextMenus::TabMenuTarget> targets;
  for (const base::Value& value : rows) {
    const base::DictValue* row = value.GetIfDict();
    const std::string* kind = row ? row->FindString("kind") : nullptr;
    if (!kind) {
      return {};
    }
    if (*kind == "live") {
      auto target = ParseTabTarget(*row);
      if (!target) {
        return {};
      }
      targets.emplace_back(std::move(*target));
    } else if (*kind == "saved") {
      auto target = ParseSavedTarget(*row);
      if (!target || target->space_id.value() != space_id) {
        return {};
      }
      targets.emplace_back(std::move(*target));
    } else {
      return {};
    }
  }
  return targets;
}

std::optional<workspace::SavedId> FavoriteAnchor(const InsertAnchor& anchor) {
  if (!anchor.before) {
    return std::nullopt;
  }
  return workspace::SavedId(anchor.before->AsLowercaseString());
}

base::RepeatingCallback<void(std::string_view)>& GpuiEventObserver() {
  static base::NoDestructor<base::RepeatingCallback<void(std::string_view)>>
      observer;
  return *observer;
}

// A split event's `side`: absent is nullopt; anything but "left"/"right" is
// malformed (`*malformed` set).
std::optional<workspace::SplitSide> ParseSplitSide(const base::DictValue& event,
                                                   bool* malformed) {
  const base::Value* value = event.Find("side");
  if (!value) {
    return std::nullopt;
  }
  const std::string* side = value->GetIfString();
  if (side && *side == "left") {
    return workspace::SplitSide::kLeft;
  }
  if (side && *side == "right") {
    return workspace::SplitSide::kRight;
  }
  *malformed = true;
  return std::nullopt;
}

}  // namespace

// static
void TangentBrowserView::SetGpuiEventObserverForTesting(
    base::RepeatingCallback<void(std::string_view type)> observer) {
  GpuiEventObserver() = std::move(observer);
}

void TangentBrowserView::DispatchGpuiEvent(std::string_view type,
                                           const base::DictValue& event) {
  using EventHandler = void (TangentBrowserView::*)(const base::DictValue&);
  using EventHandlerMap = base::flat_map<std::string_view, EventHandler>;
  // Built once; the sorted flat_map makes each dispatch a binary search.
  // Keys are the generated events:: constants (tangent_event_names.h), one
  // per Rust HostEvent variant, so a rename on either side fails to compile
  // here instead of silently dropping events.
  static const base::NoDestructor<EventHandlerMap> handlers(EventHandlerMap({
#define TANGENT_GPUI_EVENT_HANDLER(event, method) \
  {events::event, &TangentBrowserView::method},
#include "tangent/browser/ui/views/tangent_gpui_event_handlers.inc"
#undef TANGENT_GPUI_EVENT_HANDLER
  }));

  auto it = handlers->find(type);
  if (it == handlers->end()) {
    LOG(ERROR) << "TangentBrowserView: generated GPUI event lacks handler: "
               << type;
    return;
  }
  if (GpuiEventObserver()) {
    GpuiEventObserver().Run(type);
  }
  (this->*it->second)(event);
}

// GPUI owns the keyboard claim: one per-window fact derived from every surface
// that takes typing. Surface open/close events never grab or release keys, so
// one closing cannot release keys another holds.
void TangentBrowserView::OnEventKeyboardClaimChanged(
    const base::DictValue& event) {
  const std::optional<bool> claimed = event.FindBool("claimed");
  if (!claimed) {
    return;
  }
  // Claimed: steal keyboard focus from the web contents, because key events
  // only reach the views tree (and OnKeyEvent's GPUI forwarding) while a
  // views view is focused. A docked field leaves the page interactive.
  // Older bridges omit keyboard_only and retain modal behavior.
  gpui_wants_keys_ = *claimed;
  gpui_captures_page_pointer_ =
      *claimed && !event.FindBool("keyboard_only").value_or(false);
  if (gpui_host_) {
    // AppKit can give the page first responder while Views still remembers
    // the last text host. On reactivation RestoreFocusedView() would give it
    // the keyboard back. Drop live focus before disabling the stop so Views
    // doesn't advance to a different control.
    if (!*claimed && gpui_host_->HasFocus()) {
      GetFocusManager()->SetFocusedView(nullptr);
    }
    gpui_host_->SetFocusBehavior(*claimed ? FocusBehavior::ALWAYS
                                         : FocusBehavior::NEVER);
  }
  if (*claimed && gpui_host_) {
    // A WKWebView is a real first responder that views focus doesn't move.
    if (TangentContentEngine::IsCarrier(EffectivePageWebContents()) &&
        GetWidget()) {
      GetWidget()->ClearNativeFocus();
    }
    gpui_host_->RequestFocus();
  }
  UpdateGpuiMouseIntercept();
  if (!*claimed) {
    FocusDisplayedPage();
  }
}

void TangentBrowserView::OnEventPaletteClosed(const base::DictValue&) {
  if (palette_controller_) {
    palette_controller_->StopPaletteAutocomplete();
  }
}

void TangentBrowserView::OnEventChromeFocusReleased(const base::DictValue&) {
  // Escape inside the chrome: the page takes the keyboard through its stop,
  // so the views record names the page, not the chrome.
  if (page_pane_) {
    page_pane_->RequestFocus();
  }
}

void TangentBrowserView::OnEventPaletteQuery(const base::DictValue& event) {
  // GPUI pushes the current palette input on every keystroke; run the
  // omnibox autocomplete stack and stream suggestions back.
  const std::string* input = event.FindString("input");
  const std::optional<double> generation = event.FindDouble("generation");
  if (input && generation && *generation >= 0 && palette_controller_) {
    palette_controller_->HandlePaletteQuery(
        *input, static_cast<uint64_t>(*generation));
  }
}

void TangentBrowserView::OnEventPaletteSuggestionChosen(
    const base::DictValue& event) {
  // The user picked an autocomplete row: navigate to its exact destination
  // URL (no re-classification). Optional "target" mirrors navigate:
  // "new_tab" opens a tab, anything else loads in the current tab.
  const std::string* url = event.FindString("url");
  if (url && palette_controller_) {
    const std::string* target = event.FindString("target");
    palette_controller_->HandlePaletteSuggestionChosen(
        target ? *target : std::string("current"), *url);
  }
}

void TangentBrowserView::OnEventTabSelected(const base::DictValue& event) {
  if (std::optional<workspace::TabTarget> target = ParseTabTarget(event)) {
    HandleTabSelected(std::move(*target));
  }
}

void TangentBrowserView::OnEventSpacesOverviewOpened(const base::DictValue&) {
  auto* service = TangentWorkspaceService::GetInstance();
  const auto* viewport =
      service->state().FindViewport(workspace::ViewportId(viewport_id()));
  if (!viewport || viewport->sealed_ephemeral) {
    return;
  }
  // Binding publishes the catalog and tab/saved projections to every window.
  // Joining an existing preparation does not select or present its space.
  for (const auto& space : service->CatalogSnapshot().spaces) {
    if (!space.host && !space.ephemeral_owner) {
      service->EnsureSpaceHost(space.id.value(), base::DoNothing());
    }
  }
}

void TangentBrowserView::OnEventTabMovedToSpace(const base::DictValue& event) {
  const auto* source = event.FindString("source_space_id");
  const auto* destination = event.FindString("space_id");
  const auto* profile = event.FindString("destination_profile");
  const auto* row = event.FindDict("row");
  const auto anchor = ParseInsertAnchor(event, "before");
  if (!source || !destination || !profile || !row || !anchor) {
    return;
  }
  base::ListValue rows;
  rows.Append(row->Clone());
  auto targets = ParseSidebarTargets(*source, rows);
  if (targets.size() == 1) {
    TangentWorkspaceService::GetInstance()->MoveTabSelection(
        viewport_id(), *source, *destination, std::move(targets),
        workspace::OverviewPlacement{
            workspace::ProfileKey(*profile),
            anchor->before ? std::make_optional(anchor->before->AsLowercaseString())
                           : std::nullopt});
  }
}

void TangentBrowserView::OnEventSpaceSelected(const base::DictValue& event) {
  if (const std::string* space_id = event.FindString("space_id")) {
    HandleSpaceSelected(*space_id);
  }
}

void TangentBrowserView::OnEventTabClosed(const base::DictValue& event) {
  if (std::optional<workspace::TabTarget> target = ParseTabTarget(event)) {
    HandleTabClosed(std::move(*target));
  }
}

void TangentBrowserView::OnEventSpaceCreateSubmitted(
    const base::DictValue& event) {
  const std::optional<uint64_t> generation =
      FindGeneration(event, "generation");
  const std::string* raw_name = event.FindString("name");
  const std::string* icon = event.FindString("icon");
  const std::string* profile_key = event.FindString("profile_key");
  const base::ListValue* colors = event.FindList("colors");
  const std::optional<double> grain = event.FindDouble("grain");
  const std::optional<int> appearance = event.FindInt("appearance");
  const std::optional<double> translucency = event.FindDouble("translucency");
  const bool name_utf8_valid = raw_name && base::IsStringUTF8(*raw_name);
  const std::string name =
      name_utf8_valid ? base::UTF16ToUTF8(base::TrimWhitespace(
                            base::UTF8ToUTF16(*raw_name), base::TRIM_ALL))
                      : std::string();

  // This only parses. Whether a name, icon or theme is valid is the workspace
  // state's one rule (WorkspaceState::IsValidNewSpace); the coordinator refuses
  // an invalid seed and the error reaches the draft through the callback below.
  std::vector<std::string> color_strings;
  bool colors_parsed = colors != nullptr;
  if (colors_parsed) {
    color_strings.reserve(colors->size());
    for (const base::Value& color : *colors) {
      if (!color.is_string()) {
        colors_parsed = false;
        break;
      }
      color_strings.push_back(color.GetString());
    }
  }
  ProfileManager* profile_manager = g_browser_process->profile_manager();
  const bool profile_visible =
      profile_key &&
      std::ranges::any_of(
          VisibleProfiles(profile_manager), [&](ProfileAttributesEntry* entry) {
            return entry->GetPath().BaseName().AsUTF8Unsafe() == *profile_key;
          });
  const bool valid = generation && space_draft_generation_ == generation &&
                     !profile_creation_sheet_open_ && !viewport_id().empty() &&
                     name_utf8_valid && icon && profile_visible &&
                     colors_parsed && grain && appearance && translucency;
  if (!valid) {
    if (generation) {
      const std::string error =
          "Couldn’t create this Space. Check the details and try again.";
      WindowSetSpaceDraftResultGpuiMac(gpui_handle_, *generation, &error);
    }
    return;
  }

  const uint64_t client_generation = *generation;
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  TangentWorkspaceService::GetInstance()->CreateSpaceForViewport(
      viewport_id(), client_generation, space_id, *profile_key, name, *icon,
      std::move(color_strings), *grain, *appearance, *translucency,
      base::BindOnce(
          [](base::WeakPtr<TangentBrowserView> view, uint64_t generation,
             workspace::CreateSpaceOutcome outcome) {
            if (!view) {
              return;
            }
            if (outcome == workspace::CreateSpaceOutcome::kCommitted) {
              WindowSetSpaceDraftResultGpuiMac(view->gpui_handle_, generation,
                                               nullptr);
              return;
            }
            // Each branch names a DIFFERENT thing the user can do. Collapsing
            // the catalog-unreadable case into the disk-access wording sent a
            // real alpha report chasing file permissions when the actual
            // cause was a durable schema change; the copy has to be
            // reportable, not merely apologetic.
            const std::string error =
                outcome == workspace::CreateSpaceOutcome::kProfileLoadFailed
                    ? "That profile couldn’t be loaded. Try another profile."
                : outcome == workspace::CreateSpaceOutcome::kCatalogUnreadable
                    ? "Tangent couldn’t read your saved Spaces, so it won’t "
                      "overwrite them. Nothing you do here will fix it — "
                      "please report this and quote "
                      "TANGENT-CATALOG-UNREADABLE."
                : outcome == workspace::CreateSpaceOutcome::kPersistenceFailed
                    ? "That Space couldn’t be saved — the write was refused. "
                      "Check free space and disk access, then try again."
                    : "Couldn’t create this Space. Please try again.";
            WindowSetSpaceDraftResultGpuiMac(view->gpui_handle_, generation,
                                             &error);
          },
          weak_factory_.GetWeakPtr(), client_generation));
}

void TangentBrowserView::OnEventSpaceCreateCancelled(
    const base::DictValue& event) {
  if (const std::optional<uint64_t> generation =
          FindGeneration(event, "generation");
      generation && !viewport_id().empty()) {
    TangentWorkspaceService::GetInstance()->CancelCreateSpaceForViewport(
        viewport_id(), *generation);
  }
}

void TangentBrowserView::OnEventSpaceDraftOpened(const base::DictValue& event) {
  const std::optional<uint64_t> generation =
      FindGeneration(event, "generation");
  if (!generation) {
    return;
  }
  space_draft_generation_ = generation;
  // Draft mode is GPUI-owned ephemeral UI. Apply only its native visibility
  // effect: keep the committed presentation and claims intact while removing
  // its WebContents from paint and exposing the Landing backdrop.
  UpdateSpaceEmptyState();
}

void TangentBrowserView::OnEventSpaceDraftClosed(const base::DictValue&) {
  space_draft_generation_.reset();
  // Re-project the unchanged committed surface and make its pane hosts
  // paintable again. This does not enter the workspace mutation gateway.
  UpdateSpaceEmptyState();
}

void TangentBrowserView::OnEventProfileCreationSheetOpened(
    const base::DictValue&) {
  profile_creation_sheet_open_ = true;
}

void TangentBrowserView::OnEventProfileCreationSheetClosed(
    const base::DictValue&) {
  profile_creation_sheet_open_ = false;
  active_profile_creation_generation_.reset();
  profile_sheet_rebind_space_id_.reset();
}

void TangentBrowserView::OpenRebindProfileCreationForTesting(
    const std::string& space_id) {
  CHECK_IS_TEST();
  profile_sheet_rebind_space_id_ = space_id;
  base::DictValue event;
  OnEventProfileCreationSheetOpened(event);
}

void TangentBrowserView::OnEventProfileCreateRequested(
    const base::DictValue& event) {
  const std::optional<uint64_t> generation =
      FindGeneration(event, "generation");
  const std::optional<uint64_t> draft_generation =
      FindGeneration(event, "draft_generation");
  const std::string* rebind_space_id = event.FindString("rebind_space_id");
  const std::string* raw_name = event.FindString("name");
  const bool name_utf8_valid = raw_name && base::IsStringUTF8(*raw_name);
  // TrimWhitespace returns a VIEW into its argument; materialize a string
  // from it (the temporary UTF16 conversion dies at the end of the
  // statement).
  const std::u16string name =
      name_utf8_valid ? std::u16string(base::TrimWhitespace(
                            base::UTF8ToUTF16(*raw_name), base::TRIM_ALL))
                      : std::u16string();
  const bool target_is_draft = draft_generation && !rebind_space_id;
  const bool target_is_rebind =
      !draft_generation && rebind_space_id && !rebind_space_id->empty() &&
      profile_sheet_rebind_space_id_ == *rebind_space_id;
  if (!profile_creation_sheet_open_ || !generation || name.empty() ||
      name.size() > 256 || target_is_draft == target_is_rebind ||
      active_profile_creation_generation_) {
    if (generation) {
      const std::string error =
          "Couldn’t create that profile. Please try again.";
      WindowSetProfileCreationResultGpuiMac(gpui_handle_, *generation, nullptr,
                                            nullptr, &error);
    }
    return;
  }

  const uint64_t sheet_generation = *generation;
  active_profile_creation_generation_ = sheet_generation;
  if (target_is_draft) {
    if (space_draft_generation_ != draft_generation) {
      FailProfileCreation(sheet_generation,
                          "This Space draft is no longer available.");
      return;
    }
    BeginProfileCreation(
        name, DraftProfileCreationContext{weak_factory_.GetWeakPtr(),
                                          sheet_generation, *draft_generation});
    return;
  }

  const std::optional<workspace::SpaceRecord> space =
      TangentWorkspaceService::GetInstance()->FindSpace(*rebind_space_id);
  if (!space || viewport_id().empty()) {
    FailProfileCreation(sheet_generation, "That Space is no longer available.");
    return;
  }
  BeginProfileCreation(name, RebindProfileCreationContext{
                                 weak_factory_.GetWeakPtr(), sheet_generation,
                                 *rebind_space_id, viewport_id()});
}

void TangentBrowserView::OnEventProfileCreate(const base::DictValue& event) {
  const std::string* raw_name = event.FindString("name");
  if (!raw_name || !base::IsStringUTF8(*raw_name) ||
      !profiles::IsProfileCreationAllowed()) {
    return;
  }
  const std::u16string name(
      base::TrimWhitespace(base::UTF8ToUTF16(*raw_name), base::TRIM_ALL));
  if (name.empty() || name.size() > 256) {
    return;
  }
  ProfileManager::CreateMultiProfileAsync(
      name, profiles::GetPlaceholderAvatarIndex(), /*is_hidden=*/false,
      base::DoNothing());
}

void TangentBrowserView::OnEventProfileRename(const base::DictValue& event) {
  const std::string* profile_key = event.FindString("profile_key");
  const std::string* raw_name = event.FindString("name");
  if (!profile_key || profile_key->empty() || !raw_name ||
      !base::IsStringUTF8(*raw_name)) {
    return;
  }
  RenameProfile(g_browser_process->profile_manager(), *profile_key, *raw_name);
}

void RenameProfile(ProfileManager* manager, const std::string& profile_key,
                   const std::string& raw_name) {
  const std::u16string name(
      base::TrimWhitespace(base::UTF8ToUTF16(raw_name), base::TRIM_ALL));
  if (name.empty() || name.size() > 256) {
    return;
  }
  if (!manager) {
    return;
  }
  for (ProfileAttributesEntry* entry : VisibleProfiles(manager)) {
    if (entry->GetPath().BaseName().AsUTF8Unsafe() == profile_key) {
      entry->SetLocalProfileName(name, /*is_default_name=*/false);
      return;
    }
  }
}

void TangentBrowserView::OnEventProfileDelete(const base::DictValue& event) {
  const std::string* profile_key = event.FindString("profile_key");
  if (!profile_key || profile_key->empty()) {
    return;
  }
  ProfileManager* manager = g_browser_process->profile_manager();
  if (!manager) {
    return;
  }
  // Keep at least one visible profile.
  const std::vector<ProfileAttributesEntry*> profiles = VisibleProfiles(manager);
  if (profiles.size() <= 1) {
    return;
  }
  ProfileAttributesEntry* target = nullptr;
  for (ProfileAttributesEntry* entry : profiles) {
    if (entry->GetPath().BaseName().AsUTF8Unsafe() == *profile_key) {
      target = entry;
      break;
    }
  }
  if (!target) {
    return;
  }
  // Require spaces to be moved off the profile before deletion from Settings.
  const auto catalog = TangentWorkspaceService::GetInstance()->CatalogSnapshot();
  for (const workspace::SpaceRecord& space : catalog.spaces) {
    if (!space.ephemeral_owner && space.profile_key.value() == *profile_key) {
      return;
    }
  }
  manager->GetDeleteProfileHelper().MaybeScheduleProfileForDeletion(
      target->GetPath(), base::DoNothing(),
      ProfileMetrics::DELETE_PROFILE_USER_MANAGER);
}

void TangentBrowserView::OnEventSpaceProfileSet(const base::DictValue& event) {
  const std::string* space_id = event.FindString("space_id");
  const std::string* profile_key = event.FindString("profile_key");
  if (!space_id || space_id->empty() || !profile_key || profile_key->empty()) {
    return;
  }
  TangentWorkspaceService::GetInstance()->RebindSpaceProfile(*space_id,
                                                             *profile_key);
}

void TangentBrowserView::OnEventSpaceMenuRequested(
    const base::DictValue& event) {
  if (const std::string* space_id = event.FindString("space_id")) {
    // Native menus pump a NESTED run loop. OnGpuiEvent runs inside a GPUI
    // dispatch that still holds the AppCell borrow; a nested loop drains
    // the main queue and lets GPUI foreground tasks re-borrow → abort.
    // Post so the dispatch unwinds before the menu's loop starts (same for
    // the other menu events).
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&TangentContextMenus::ShowSpaceContextMenu,
                                  context_menus_->GetWeakPtr(), *space_id));
  }
}

void TangentBrowserView::OnEventTabSaveRequested(const base::DictValue& event) {
  std::optional<workspace::TabTarget> target = ParseTabTarget(event);
  const std::optional<InsertAnchor> anchor =
      ParseInsertAnchor(event, "before_saved_id");
  std::optional<base::Uuid> folder_id;
  if (const std::string* raw = event.FindString("folder_id");
      raw && !raw->empty()) {
    const base::Uuid parsed = base::Uuid::ParseLowercase(*raw);
    if (parsed.is_valid()) {
      folder_id = parsed;
    }
  }
  if (target && anchor) {
    saved_tabs_->SaveTab(std::move(*target), SavedInsertBefore(*anchor),
                         std::move(folder_id));
  }
}

void TangentBrowserView::OnEventSavedTabActivated(
    const base::DictValue& event) {
  if (std::optional<workspace::SavedTarget> target = ParseSavedTarget(event)) {
    saved_tabs_->Activate(std::move(*target));
  }
}

void TangentBrowserView::OnEventSavedTabUnloaded(const base::DictValue& event) {
  if (std::optional<workspace::SavedTarget> target = ParseSavedTarget(event)) {
    saved_tabs_->Unload(std::move(*target));
  }
}

void TangentBrowserView::OnEventSavedTabRemoved(const base::DictValue& event) {
  std::optional<workspace::SavedTarget> parsed = ParseSavedTarget(event);
  if (!parsed) {
    return;
  }
  workspace::SavedTarget& target = *parsed;
  saved_tabs_->Remove(std::move(target));
}

void TangentBrowserView::OnEventSavedTabFavoriteChanged(
    const base::DictValue& event) {
  std::optional<workspace::SavedTarget> target = ParseSavedTarget(event);
  const std::optional<bool> favorite = event.FindBool("favorite");
  const auto anchor = ParseInsertAnchor(event, "before_saved_id");
  if (target && favorite && anchor && (*favorite || !anchor->before)) {
    saved_tabs_->SetFavorite(std::move(*target), *favorite,
                             FavoriteAnchor(*anchor));
  }
}

void TangentBrowserView::OnEventFavoriteReordered(
    const base::DictValue& event) {
  std::optional<workspace::SavedTarget> target = ParseSavedTarget(event);
  const std::optional<InsertAnchor> anchor =
      ParseInsertAnchor(event, "before_saved_id");
  if (!target || !anchor) {
    return;
  }
  const std::optional<TangentSavedTabBridge::InsertBefore> before =
      SavedInsertBefore(*anchor);
  const auto resolved =
      TangentWorkspaceService::GetInstance()->Resolve(*target);
  if (!resolved) {
    return;
  }
  const base::Uuid guid = base::Uuid::ParseLowercase(target->saved_id.value());
  // One observed, synced move within the Favorites folder; child order is
  // the sole favorites order, so the re-push closes the loop.
  if (resolved.bridge->ReorderFavorite(guid, before)) {
    SyncSavedTabsToAllWindows();
  }
}

void TangentBrowserView::OnEventFavoriteDemoted(const base::DictValue& event) {
  // Cmd-click on a loaded favourite tile. The bridge owns the durable half
  // (mint the row's next `tangent.tab_uuid`) and then enters the SAME
  // workspace demotion transaction a hostile external row deletion enters --
  // it is the same transition, so it must not grow a second implementation.
  const std::optional<workspace::TabTarget> target = ParseTabTarget(event);
  if (!target) {
    return;
  }
  // Resolve the profile by the TARGET's own key, exactly as the sibling
  // saved-tab handlers do: a window can display a space (and its favourite
  // tiles) belonging to another loaded profile, and validating against
  // browser()->profile() silently dropped every cross-profile demotion.
  Profile* profile =
      FindLoadedSpaceProfile(LoadedSpaceProfiles(browser()->GetProfile()),
                             target->profile_key.value());
  if (!profile) {
    VLOG(1) << "tangent-diag: favourite demotion dropped, profile not loaded";
    return;
  }
  TangentSavedTabBridge* bridge =
      TangentSavedTabBridge::GetForProfile(profile);
  if (!bridge || !bridge->ready()) {
    VLOG(1) << "tangent-diag: favourite demotion dropped, bridge not ready";
    return;
  }
  if (!bridge->DemoteFavoriteInstance(
          base::Uuid::ParseLowercase(target->tab_id.value()))) {
    VLOG(1) << "tangent-diag: favourite demotion rejected by the bridge";
  }
}

void TangentBrowserView::OnEventSavedFolderContextRequested(
    const base::DictValue& event) {
  if (std::optional<workspace::SavedTarget> target = ParseSavedTarget(event)) {
    // Native menus pump a nested run loop. Keep the same explicit PostTask
    // barrier as every other GPUI-originated native menu.
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(&TangentContextMenus::ShowSavedFolderContextMenu,
                       context_menus_->GetWeakPtr(), std::move(*target)));
  }
}

void TangentBrowserView::OnEventSavedTabContextRequested(
    const base::DictValue& event) {
  if (std::optional<workspace::SavedTarget> target = ParseSavedTarget(event)) {
    // Native menus pump a nested run loop. Keep the same explicit PostTask
    // barrier as every other GPUI-originated native menu.
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(&TangentContextMenus::ShowSavedTabContextMenu,
                       context_menus_->GetWeakPtr(), std::move(*target)));
  }
}

void TangentBrowserView::OnEventSavedFolderIconChanged(
    const base::DictValue& event) {
  std::optional<workspace::SavedTarget> target = ParseSavedTarget(event);
  const std::string* value = event.FindString("value");
  if (value && target && target->space_id.value() == ActiveSpaceIdString()) {
    const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(*target);
    const base::Uuid space_id =
        base::Uuid::ParseLowercase(target->space_id.value());
    const base::Uuid folder_id =
        base::Uuid::ParseLowercase(target->saved_id.value());
    if (resolved.bridge && resolved.node && space_id.is_valid() &&
        folder_id.is_valid()) {
      if (resolved.bridge->SetNodeIcon(space_id, folder_id, *value)) {
        SyncSavedTabsToAllWindows();
      }
    }
  }
}

void TangentBrowserView::OnEventSavedFolderDeleteConfirmed(
    const base::DictValue& event) {
  std::optional<workspace::SavedTarget> target = ParseSavedTarget(event);
  if (!target) {
    return;
  }
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(*target);
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(target->space_id.value());
  const base::Uuid folder_id =
      base::Uuid::ParseLowercase(target->saved_id.value());
  if (resolved.bridge && resolved.node && resolved.node->is_folder() &&
      space_id.is_valid() && folder_id.is_valid()) {
    resolved.bridge->DeleteFolderWithContents(space_id, folder_id);
  }
}

void TangentBrowserView::OnEventConfirmAnswered(const base::DictValue& event) {
  // {"type":"confirm_answered","id":<u32>,"confirmed":bool,"checked":bool,
  //  "text":"<a prompt's field>"?}. Whoever asked acts on it, in whichever
  // window it asked. The text is the user's and is never logged.
  const std::optional<int> id = event.FindInt("id");
  const std::optional<bool> confirmed = event.FindBool("confirmed");
  const std::optional<bool> checked = event.FindBool("checked");
  const std::string* text = event.FindString("text");
  if (!id || *id <= 0 || !confirmed || !checked) {
    VLOG(1) << "confirm_answered: malformed event dropped";
    return;
  }
  surfaces::WindowConfirmation::Answered(static_cast<uint32_t>(*id),
                                         *confirmed, *checked,
                                         text ? *text : std::string());
}

void TangentBrowserView::OnEventSavedFolderToggled(
    const base::DictValue& event) {
  const auto target = ParseSavedTarget(event);
  if (!target || target->space_id.value() != ActiveSpaceIdString())
    return;
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(*target);
  if (resolved) {
    resolved.bridge->ChangeFolderDisclosure(
        base::Uuid::ParseLowercase(target->space_id.value()),
        base::Uuid::ParseLowercase(target->saved_id.value()),
        TangentSavedTabBridge::Disclosure::kToggle);
  }
}

void TangentBrowserView::OnEventSavedFolderRenamed(
    const base::DictValue& event) {
  std::optional<workspace::SavedTarget> target = ParseSavedTarget(event);
  const std::string* name = event.FindString("name");
  if (target && name) {
    saved_tabs_->Rename(std::move(*target), *name, /*expect_folder=*/true);
  }
}

void TangentBrowserView::OnEventSavedTabRenamed(
    const base::DictValue& event) {
  std::optional<workspace::SavedTarget> target = ParseSavedTarget(event);
  const std::string* name = event.FindString("name");
  if (target && name) {
    saved_tabs_->Rename(std::move(*target), *name, /*expect_folder=*/false);
  }
}

void TangentBrowserView::OnEventSavedTabMovedToFolder(
    const base::DictValue& event) {
  std::optional<workspace::SavedTarget> target = ParseSavedTarget(event);
  const std::string* folder_id = event.FindString("folder_id");
  const std::optional<InsertAnchor> anchor =
      ParseInsertAnchor(event, "before_saved_id");
  if (target && folder_id && anchor) {
    saved_tabs_->MoveToFolder(std::move(*target), *folder_id,
                              SavedInsertBefore(*anchor));
  }
}

ReadingListModel* TangentBrowserView::DisplayedReadingListModel() {
  Profile* profile = DisplayedProfile();
  if (!profile || !profile->IsRegularProfile()) {
    return nullptr;
  }
  ReadingListModel* model =
      ReadingListModelFactory::GetForBrowserContext(profile);
  return model && model->loaded() ? model : nullptr;
}

void TangentBrowserView::OnEventReadingListAdd(const base::DictValue&) {
  // Save the window's active tab (its own profile) to the reading list.
  content::WebContents* contents = EffectiveActiveWebContents();
  if (!contents) {
    return;
  }
  ReadingListModel* model = DisplayedReadingListModel();
  if (!model) {
    return;
  }
  GURL url = contents->GetVisibleURL();
  if (!url.is_valid() || !model->IsUrlSupported(url)) {
    return;
  }
  // The write fires ReadingListDidApplyChanges, which the per-window
  // ReadingListBridge turns into a re-push. The add may also be asynchronous,
  // so the observer is the only correct refresh signal (no manual sync here).
  model->AddOrReplaceEntry(url, base::UTF16ToUTF8(contents->GetTitle()),
                           reading_list::ADDED_VIA_CURRENT_APP,
                           /*estimated_read_time=*/std::nullopt,
                           /*creation_time=*/std::nullopt);
}

void TangentBrowserView::OnEventReadingListOpen(const base::DictValue& event) {
  const std::string* url = event.FindString("url");
  if (url && GURL(*url).is_valid()) {
    OpenGpuiUrl("new_tab", GURL(*url));
  }
}

void TangentBrowserView::OnEventReadingListRemove(
    const base::DictValue& event) {
  const std::string* url = event.FindString("url");
  if (!url || !GURL(*url).is_valid()) {
    return;
  }
  if (ReadingListModel* model = DisplayedReadingListModel()) {
    model->RemoveEntryByURL(GURL(*url), FROM_HERE);
  }
}

void TangentBrowserView::OnEventReadingListMarkRead(
    const base::DictValue& event) {
  const std::string* url = event.FindString("url");
  std::optional<bool> read = event.FindBool("read");
  if (!url || !read || !GURL(*url).is_valid()) {
    return;
  }
  if (ReadingListModel* model = DisplayedReadingListModel()) {
    model->SetReadStatusIfExists(GURL(*url), *read);
  }
}

void TangentBrowserView::HandleSpaceThemeChanged(const base::DictValue& event) {
  const std::string* space_id = event.FindString("space_id");
  const base::ListValue* colors = event.FindList("colors");
  std::optional<double> grain = event.FindDouble("grain");
  std::optional<int> appearance = event.FindInt("appearance");
  std::optional<double> translucency = event.FindDouble("translucency");
  // Parse only; WorkspaceState::IsValidSpaceTheme judges the values. The
  // sidebar always sends at least one color; an empty list is a malformed
  // event, not a theme.
  if (!space_id || !colors || colors->empty() || !grain || !appearance ||
      !translucency) {
    return;
  }
  std::vector<std::string> color_strings;
  color_strings.reserve(colors->size());
  for (const base::Value& color : *colors) {
    if (!color.is_string()) {
      return;
    }
    color_strings.push_back(color.GetString());
  }
  TangentWorkspaceService::GetInstance()->SetSpaceTheme(
      *space_id, std::move(color_strings), *grain, *appearance, *translucency);
}

void TangentBrowserView::OnEventSpaceRenamed(const base::DictValue& event) {
  const std::string* space_id = event.FindString("space_id");
  const std::string* name = event.FindString("name");
  if (space_id && name) {
    TangentWorkspaceService::GetInstance()->RenameSpace(*space_id, *name);
  }
}

void TangentBrowserView::OnEventSpaceReordered(const base::DictValue& event) {
  const std::string* space_id = event.FindString("space_id");
  const std::optional<InsertAnchor> anchor =
      ParseInsertAnchor(event, "before_space_id");
  if (!space_id || !anchor) {
    return;
  }
  TangentWorkspaceService::GetInstance()->ReorderSpaceBefore(
      *space_id, anchor->before ? std::optional<std::string>(
                                      anchor->before->AsLowercaseString())
                                : std::nullopt);
}

void TangentBrowserView::OnEventTabRenamed(const base::DictValue& event) {
  // Commit against the exact committed host and stable tab UUID. An empty
  // name clears it, so the live page title shows again.
  std::optional<workspace::TabTarget> command = ParseTabTarget(event);
  const std::string* name = event.FindString("name");
  if (command && name) {
    const auto target = TangentWorkspaceService::GetInstance()->Resolve(*command);
    if (target && TangentTabId::SetCustomTitle(target.contents, *name)) {
      if (target.space_id)
        account::TabRenamed(target.space_id->value());
      SyncTabsToAllWindows();
    }
  }
}

void TangentBrowserView::OnEventSpaceIconChanged(const base::DictValue& event) {
  const std::string* space_id = event.FindString("space_id");
  const std::string* value = event.FindString("value");
  if (space_id && value) {
    TangentWorkspaceService::GetInstance()->SetSpaceIcon(*space_id, *value);
  }
}

void TangentBrowserView::OnEventSidebarResizeStarted(const base::DictValue&) {
  sidebar_resizing_ = true;
  ++sidebar_resize_epoch_;
  sidebar_resize_commit_in_flight_ = false;
  sidebar_resize_live_timer_.Stop();
  sidebar_resize_anchor_x_.reset();
  UpdateGpuiMouseIntercept();
}

void TangentBrowserView::MaybeScheduleLiveSidebarResize() {
  if (!sidebar_resizing_ || sidebar_resize_commit_in_flight_ ||
      sidebar_resize_live_timer_.IsRunning() || !tangent_layout_) {
    return;
  }
  if (gpui_content_bounds_.IsEmpty()) {
    return;
  }
  // Best-effort live reflow paced to display cadence (~60Hz max) with single-
  // in-flight backpressure: avoids piling up Blink reflows while never shifting
  // the compositor layer against a stale anchor (which caused a 1–2 frame
  // forward-then-snap-back bounce on every step).
  constexpr base::TimeDelta kMinInterval = base::Milliseconds(16);
  const base::TimeDelta elapsed =
      base::TimeTicks::Now() - sidebar_resize_last_commit_time_;
  const base::TimeDelta delay =
      elapsed >= kMinInterval ? base::TimeDelta() : (kMinInterval - elapsed);
  sidebar_resize_live_timer_.Start(
      FROM_HERE, delay,
      base::BindOnce(&TangentBrowserView::RunLiveSidebarResizeStep,
                     base::Unretained(this)));
}

void TangentBrowserView::RunLiveSidebarResizeStep() {
  if (!sidebar_resizing_ || sidebar_resize_commit_in_flight_ ||
      !tangent_layout_ || gpui_content_bounds_.IsEmpty()) {
    return;
  }
  sidebar_resize_commit_in_flight_ = true;
  sidebar_resize_last_commit_time_ = base::TimeTicks::Now();
  const int committed_x = gpui_content_bounds_.x();
  const uint64_t epoch = sidebar_resize_epoch_;

  // Lightweight pane-only placement (skips full BrowserView layout, recursive
  // child zeroing, and AppKit cursor-rect invalidation).
  tangent_layout_->PlacePanes();

  if (views::Widget* widget = GetWidget()) {
    if (ui::Compositor* compositor = widget->GetCompositor()) {
      compositor->RequestSuccessfulPresentationTimeForNextFrame(base::BindOnce(
          [](base::WeakPtr<TangentBrowserView> self, uint64_t expected_epoch,
             int presented_x, const viz::FrameTimingDetails&) {
            if (!self || self->sidebar_resize_epoch_ != expected_epoch) {
              return;
            }
            self->sidebar_resize_commit_in_flight_ = false;
            if (!self->sidebar_resizing_) {
              return;
            }
            if (self->gpui_content_bounds_.x() != presented_x) {
              self->MaybeScheduleLiveSidebarResize();
            }
          },
          weak_factory_.GetWeakPtr(), epoch, committed_x));
      return;
    }
  }
  sidebar_resize_commit_in_flight_ = false;
}

void TangentBrowserView::OnEventSidebarResizeEnded(const base::DictValue&) {
  sidebar_resizing_ = false;
  sidebar_resize_live_timer_.Stop();
  sidebar_resize_commit_in_flight_ = false;
  sidebar_resize_anchor_x_.reset();
  ++sidebar_resize_epoch_;
  if (gpui_handle_) {
    gfx::Rect resize_zone;
    if (gpui_content_bounds_.x() > 8) {
      resize_zone = gfx::Rect(gpui_content_bounds_.x() - 6,
                              gpui_content_bounds_.y(), 12,
                              gpui_content_bounds_.height());
    }
    SetSidebarResizeZoneGpuiMac(gpui_handle_, resize_zone);
    SetIslandClipGpuiMac(gpui_handle_, gpui_content_bounds_,
                         gpui_corner_radius_);
  }
  peek_presentation_->UpdateInputClaim();
  UpdateGpuiMouseIntercept();
  InvalidateLayout();
}

// The user finished changing this window's split: persist it as the
// profile's (the projection RestoreDevToolsDockToGpui reads back).
void TangentBrowserView::OnEventDevtoolsDockCommitted(
    const base::DictValue& event) {
  const std::string* side = event.FindString("side");
  const std::optional<double> width = event.FindDouble("width");
  const std::optional<double> height = event.FindDouble("height");
  if (!side || !DevToolsDockSideIndex(*side) || !width || !height) {
    LOG(ERROR) << "tangent-diag: malformed devtools_dock_committed";
    return;
  }
  ScopedDictPrefUpdate update(
      browser()->GetProfile()->GetOriginalProfile()->GetPrefs(),
      kDevToolsDockPref);
  update->Set("side", *side);
  update->Set("width", *width);
  update->Set("height", *height);
  // Every frontend this window presents follows the side: docked or
  // undocked, and the dock state it shows.
  TangentDevToolsDockCoordinator::GetInstance()->RequestRefresh();
}

std::optional<std::string_view> TangentBrowserView::devtools_dock_side()
    const {
  const uint32_t index = DevToolsDockSideGpuiMac(gpui_handle_);
  if (index >= kDevToolsDockSides.size()) {
    return std::nullopt;
  }
  return kDevToolsDockSides[index];
}

void TangentBrowserView::ChooseDevToolsDockSide(std::string_view side) {
  if (const std::optional<uint32_t> index = DevToolsDockSideIndex(side)) {
    ChooseDevToolsDockSideGpuiMac(gpui_handle_, *index);
  }
}

void TangentBrowserView::RestoreDevToolsDockToGpui() {
  const base::DictValue& saved =
      browser()->GetProfile()->GetOriginalProfile()->GetPrefs()->GetDict(
          kDevToolsDockPref);
  const std::string* side = saved.FindString("side");
  const std::optional<uint32_t> index =
      side ? DevToolsDockSideIndex(*side) : std::nullopt;
  const std::optional<double> width = saved.FindDouble("width");
  const std::optional<double> height = saved.FindDouble("height");
  if (!index || !width || !height) {
    return;  // Nothing saved yet: GPUI's default split stands.
  }
  RestoreDevToolsDockGpuiMac(gpui_handle_, *index, static_cast<float>(*width),
                             static_cast<float>(*height));
}

void TangentBrowserView::OnEventDevtoolsDockMenu(
    const base::DictValue& event) {
  const std::optional<int> pane = event.FindInt("pane");
  const std::string* side = event.FindString("side");
  if (!pane || (*pane != 0 && *pane != 1) || !side) {
    return;
  }
  // A native menu pumps a nested run loop: post past the GPUI dispatch
  // (OnEventSpaceMenuRequested).
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(&TangentContextMenus::ShowDevToolsDockMenu,
                                context_menus_->GetWeakPtr(), *pane, *side));
}

void TangentBrowserView::OnEventTransientUiOpened(const base::DictValue&) {
  gpui_transient_ui_open_ = true;
  UpdateGpuiMouseIntercept();
}

void TangentBrowserView::OnEventTransientUiClosed(const base::DictValue&) {
  gpui_transient_ui_open_ = false;
  UpdateGpuiMouseIntercept();
  // The site menu's PageInfo session ends with the menu; PageInfo's "UI
  // closing" raises Chromium's reload infobar when a change needs one.
  site_controls_.reset();
}

void TangentBrowserView::OnEventSiteControlsOpened(
    const base::DictValue& event) {
  const std::optional<uint64_t> generation =
      FindGeneration(event, "generation");
  if (!generation) {
    LOG(ERROR) << "site_controls_opened: missing generation";
    return;
  }
  site_controls_.reset();
  // The page the menu's commands route to: an attached Peek first.
  content::WebContents* contents = EffectivePageWebContents();
  if (!contents || contents->IsBeingDestroyed()) {
    return;
  }
  site_controls_ = std::make_unique<TangentSiteControls>(
      contents, *generation,
      base::BindRepeating(&TangentBrowserView::PushSiteControls,
                          weak_factory_.GetWeakPtr()),
      base::BindOnce(&TangentBrowserView::OnSiteControlsStale,
                     weak_factory_.GetWeakPtr(), *generation));
}

void TangentBrowserView::PushSiteControls(const GpuiSiteControls& controls) {
  SetSiteControlsGpuiMac(gpui_handle_, controls);
}

void TangentBrowserView::OnSiteControlsStale(uint64_t generation) {
  if (!site_controls_ || site_controls_->generation() != generation) {
    return;
  }
  // The session ends here, and GPUI hears that fact; it closes the menu if
  // that opening is still up.
  site_controls_.reset();
  EndSiteControlsGpuiMac(gpui_handle_);
}

void TangentBrowserView::EndSiteControlsSession() {
  const bool had_session = site_controls_ != nullptr;
  site_controls_.reset();
  if (gpui_handle_ && (had_session || gpui_transient_ui_open_)) {
    EndSiteControlsGpuiMac(gpui_handle_);
  }
}

void TangentBrowserView::OnEventSiteControl(const base::DictValue& event) {
  const std::optional<uint64_t> generation =
      FindGeneration(event, "generation");
  const base::DictValue* control = event.FindDict("control");
  const std::string* kind = control ? control->FindString("kind") : nullptr;
  if (!kind) {
    LOG(ERROR) << "site_control: malformed control";
    return;
  }
  if (!site_controls_ || generation != site_controls_->generation()) {
    // An answer for a menu that is gone, or for another opening.
    LOG(ERROR) << "site_control: no session for this opening";
    return;
  }
  if (*kind == "permission") {
    const std::optional<int> row = control->FindInt("row");
    if (row && *row >= 0) {
      site_controls_->TogglePermission(static_cast<size_t>(*row));
    }
  } else if (*kind == "third_party_cookies") {
    if (const std::optional<bool> blocked = control->FindBool("blocked")) {
      site_controls_->SetThirdPartyCookiesBlocked(*blocked);
    }
  } else if (*kind == "site_settings") {
    OpenGpuiUrl("new_tab", site_controls_->SiteSettingsUrl());
  } else {
    LOG(ERROR) << "site_control: unknown kind \"" << *kind << "\"";
  }
}

void TangentBrowserView::OnEventSiteMenuGlass(const base::DictValue& event) {
  const bool visible = event.FindBool("visible").value_or(false);
  const gfx::RectF rect(
      event.FindDouble("x").value_or(0.0), event.FindDouble("y").value_or(0.0),
      event.FindDouble("w").value_or(0.0), event.FindDouble("h").value_or(0.0));
  const double corner_radius = event.FindDouble("corner_radius").value_or(0.0);

  // HYBRID backdrop: AppKit's glass cannot sample Chromium's remote-CAContext
  // web content, so an overlay over a page would show the page sharp through
  // its tint. Captured page frames streamed into the overlay supply the
  // in-window page blur. They paint only over the web-content region, so the
  // panel keeps supplying glass wherever the overlay stays transparent (sidebar
  // slack, desktop show-through). The frame is cleared on hide only: clearing it
  // while visible would flash the sharp page before the first capture arrives.
  // This event also fires on every GEOMETRY change (the palette sends its rect
  // again as its row count grows or shrinks); the capture projection leaves a
  // running capture of the same page alone.
  overlay_glass_visible_ = visible;
  overlay_glass_rect_ = visible ? rect : gfx::RectF();
  SyncContentFrameCapture();
  WindowSetOverlayGlassGpuiMac(gpui_handle_, visible, rect, corner_radius);
}

void TangentBrowserView::OnEventThemeBackdrop(const base::DictValue& event) {
  const double translucency = event.FindDouble("translucency").value_or(0.0);
  const double light_weight = event.FindDouble("light_weight").value_or(0.0);
  theme_backdrop_driven_by_rust_ = true;
  WindowSetThemeBackdropLiveGpuiMac(gpui_handle_, translucency, light_weight);
}

void TangentBrowserView::OnEventNavigate(const base::DictValue& event) {
  const std::string* target = event.FindString("target");
  const std::string* input = event.FindString("input");
  if (target && input) {
    HandleNavigate(*target, *input);
  }
}

void TangentBrowserView::OnEventSearchClipboardImage(
    const base::DictValue& event) {
  const std::string* target = event.FindString("target");
  HandleSearchClipboardImage(target ? *target : std::string("new_tab"));
}

// The nav-action family acts directly on the committed display contents.
// Every logical space is presenter-backed, including spaces sharing the
// viewport shell's profile; a missing transplant is a disabled/pending state,
// never permission to run a chrome::* helper against browser().

content::WebContents* TangentBrowserView::NavTargetContents(
    const base::DictValue& event) {
  if (!event.Find("target")) {
    return EffectivePageWebContents();
  }
  const std::optional<workspace::TabTarget> target = ParseTabTarget(event);
  if (!target || !transplant_controller_) {
    return nullptr;
  }
  // Only a page this window presents: the target is a pane's identity,
  // resolved against what the presenter actually holds, never a lookup that
  // could reach a tab some other window shows.
  for (int pane = 0; pane < TransplantController::kMaxPanes; ++pane) {
    content::WebContents* contents = transplant_controller_->pane_contents(pane);
    const base::Uuid* uuid = contents ? TangentTabId::Get(contents) : nullptr;
    if (uuid && uuid->AsLowercaseString() == target->tab_id.value() &&
        ProfileRuntimeKey(Profile::FromBrowserContext(
            contents->GetBrowserContext())) == target->profile_key.value()) {
      return contents;
    }
  }
  return nullptr;
}

void TangentBrowserView::OnEventNavHistory(const base::DictValue& event) {
  const auto request = event.FindInt("request");
  if (!history_controller_ || !request || *request <= 0 ||
      !ParseTabTarget(event)) {
    return;
  }
  auto* page = NavTargetContents(event);
  if (event.Find("entry_id")) {
    if (auto id = event.FindInt("entry_id")) {
      history_controller_->ChooseNavigationEntry(page, *request, *id);
    }
    return;
  }
  const auto rows = history_controller_->NavigationEntries(
      page, *request, event.FindBool("dark").value_or(false),
      event.FindBool("forward").value_or(false));
  SetBackHistoryGpuiMac(gpui_handle_, *request,
                        base::WriteJson(rows).value_or("[]"));
}

void TangentBrowserView::OnEventNavBack(const base::DictValue& event) {
  content::WebContents* contents = NavTargetContents(event);
  if (TangentContentEngine::HandlePageCommand(contents, IDC_BACK)) {
    return;
  }
  if (contents && contents->GetController().CanGoBack()) {
    contents->GetController().GoBack();
    tabs_projection_->SyncTabs();
  }
}

void TangentBrowserView::OnEventNavForward(const base::DictValue& event) {
  content::WebContents* contents = NavTargetContents(event);
  if (TangentContentEngine::HandlePageCommand(contents, IDC_FORWARD)) {
    return;
  }
  if (contents && contents->GetController().CanGoForward()) {
    contents->GetController().GoForward();
    tabs_projection_->SyncTabs();
  }
}

void TangentBrowserView::OnEventNavReload(const base::DictValue& event) {
  // The bar sends the verb it shows: reload here, nav_stop for its stop X.
  // Re-deciding from IsLoading() turned a reload click that landed just
  // after a load began into a stop the button never showed.
  content::WebContents* active = NavTargetContents(event);
  if (!active || TangentContentEngine::HandlePageCommand(active, IDC_RELOAD)) {
    return;
  }
  active->GetController().Reload(content::ReloadType::NORMAL,
                                 /*check_for_repost=*/true);
  tabs_projection_->SyncTabs();
}

void TangentBrowserView::OnEventNavStop(const base::DictValue& event) {
  if (content::WebContents* active = NavTargetContents(event)) {
    if (TangentContentEngine::HandlePageCommand(active, IDC_STOP)) {
      return;
    }
    active->Stop();
    tabs_projection_->SyncTabs();
  }
}

void TangentBrowserView::OnEventPeekDismissed(
    const base::DictValue& event) {
  if (std::optional<workspace::PeekCommandTarget> target =
          ParsePeekCommandTarget(event, viewport_id())) {
    TangentWorkspaceService::GetInstance()->DismissPeek(std::move(*target));
  }
}

void TangentBrowserView::OnEventPeekPromoted(
    const base::DictValue& event) {
  if (std::optional<workspace::PeekCommandTarget> target =
          ParsePeekCommandTarget(event, viewport_id())) {
    TangentWorkspaceService::GetInstance()->PromotePeek(std::move(*target));
  }
}

void TangentBrowserView::OnEventPeekOpenedInSplit(
    const base::DictValue& event) {
  std::optional<workspace::PeekCommandTarget> target =
      ParsePeekCommandTarget(event, viewport_id());
  if (!target) {
    return;
  }
  TangentWorkspaceService::GetInstance()->PromotePeekToSplit(std::move(*target));
}

content::NavigationController* TangentBrowserView::AttachedPeekController(
    const base::DictValue& event) {
  const std::optional<workspace::PeekCommandTarget> command =
      ParsePeekCommandTarget(event, viewport_id());
  const std::optional<AttachedPeek> attached = AttachedPeekPage();
  if (!command || !attached ||
      command->resource_target() != attached->target) {
    return nullptr;
  }
  return &attached->contents->GetController();
}

void TangentBrowserView::OnEventPeekNavBack(const base::DictValue& event) {
  content::NavigationController* controller = AttachedPeekController(event);
  if (controller && controller->CanGoBack()) {
    controller->GoBack();
  }
}

void TangentBrowserView::OnEventPeekNavForward(const base::DictValue& event) {
  content::NavigationController* controller = AttachedPeekController(event);
  if (controller && controller->CanGoForward()) {
    controller->GoForward();
  }
}

void TangentBrowserView::OnEventPeekNavReload(const base::DictValue& event) {
  if (content::NavigationController* controller =
          AttachedPeekController(event)) {
    controller->Reload(content::ReloadType::NORMAL, /*check_for_repost=*/true);
  }
}

void TangentBrowserView::OnEventPeekNavStop(const base::DictValue& event) {
  // AttachedPeekController's identity check: a stale stop is dropped.
  if (AttachedPeekController(event)) {
    AttachedPeekPage()->contents->Stop();
  }
}

void TangentBrowserView::OnEventZoomReset(const base::DictValue&) {
  // Click on the GPUI per-site zoom indicator resets the active tab to 100%
  // (Cmd+0 equivalent). Chromium persists the reset per-host via HostZoomMap.
  if (content::WebContents* contents = EffectivePageWebContents()) {
    zoom::PageZoom::Zoom(contents, content::PAGE_ZOOM_RESET);
  }
}

void TangentBrowserView::OnEventHaptic(const base::DictValue& event) {
  if (const std::string* pattern = event.FindString("pattern")) {
    PerformHapticGpuiMac(*pattern);
  }
}

void TangentBrowserView::OnEventTabReordered(const base::DictValue& event) {
  std::optional<workspace::TabTarget> target = ParseTabTarget(event);
  const std::optional<InsertAnchor> anchor =
      ParseInsertAnchor(event, "before_tab_id");
  if (target && anchor) {
    HandleTabReordered(
        std::move(*target),
        anchor->before
            ? std::make_optional(
                  workspace::TabId(anchor->before->AsLowercaseString()))
            : std::nullopt);
  }
}

void TangentBrowserView::OnEventTabFavoriteSet(const base::DictValue& event) {
  std::optional<workspace::TabTarget> target = ParseTabTarget(event);
  const std::optional<bool> favorite = event.FindBool("favorite");
  const auto anchor = ParseInsertAnchor(event, "before_saved_id");
  if (target && favorite && anchor && (*favorite || !anchor->before)) {
    HandleTabFavoriteSet(std::move(*target), *favorite,
                         FavoriteAnchor(*anchor));
  }
}

void TangentBrowserView::OnEventTabContextRequested(
    const base::DictValue& event) {
  if (std::optional<workspace::TabTarget> target = ParseTabTarget(event)) {
    // Deferred: native menus pump a nested run loop (see
    // OnEventSpaceMenuRequested).
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&TangentContextMenus::ShowTabContextMenu,
                                  context_menus_->GetWeakPtr(),
                                  std::move(*target)));
  }
}

void TangentBrowserView::OnEventSidebarSplitRequested(
    const base::DictValue& event) {
  const auto* space = event.FindString("space_id");
  const auto* rows = event.FindList("targets");
  if (!space || !base::Uuid::ParseLowercase(*space).is_valid() || !rows ||
      rows->size() != 2) {
    return;
  }
  const auto targets = ParseSidebarTargets(*space, *rows);
  if (targets.size() == 2) {
    context_menus_->OpenSidebarSplit(*space, targets);
  }
}

void TangentBrowserView::OnEventMultiTabContextRequested(
    const base::DictValue& event) {
  const std::string* space_id = event.FindString("space_id");
  const base::ListValue* rows = event.FindList("targets");
  const base::ListValue* lower_rows = event.FindList("below");
  if (!space_id || !base::Uuid::ParseLowercase(*space_id).is_valid() || !rows ||
      rows->size() < 2 || !lower_rows) {
    return;
  }

  auto targets = ParseSidebarTargets(*space_id, *rows);
  if (targets.empty()) {
    return;
  }
  std::vector<workspace::TabTarget> below;
  for (const base::Value& value : *lower_rows) {
    const base::DictValue* row = value.GetIfDict();
    const std::string* kind = row ? row->FindString("kind") : nullptr;
    auto target = kind && *kind == "live" ? ParseTabTarget(*row) : std::nullopt;
    if (!target) {
      return;
    }
    below.push_back(std::move(*target));
  }
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(&TangentContextMenus::ShowMultiTabContextMenu,
                                context_menus_->GetWeakPtr(), *space_id,
                                std::move(targets), std::move(below)));
}

void TangentBrowserView::OnEventTabMuteToggled(const base::DictValue& event) {
  const std::optional<workspace::TabTarget> command = ParseTabTarget(event);
  if (!command) {
    return;
  }
  const auto target = TangentWorkspaceService::GetInstance()->Resolve(*command);
  if (!target) {
    return;
  }
  if (!TangentContentEngine::ToggleMuted(target.contents)) {
    target.contents->SetAudioMuted(!target.contents->IsAudioMuted());
  }
  SyncTabsToAllWindows();
}

void TangentBrowserView::OnEventPageEngineRequested(
    const base::DictValue& event) {
  const std::optional<workspace::TabTarget> command = ParseTabTarget(event);
  const std::optional<int> engine = event.FindInt("engine");
  if (!command || !engine) {
    LOG(ERROR) << "page_engine_requested: malformed event";
    return;
  }
  const auto target = TangentWorkspaceService::GetInstance()->Resolve(*command);
  if (!target) {
    return;
  }
  if (*engine == static_cast<int>(webkit::PageEngine::kChromium)) {
    TangentContentEngine::RequestChromium(target.contents);
  } else if (*engine == static_cast<int>(webkit::PageEngine::kWebKit)) {
    TangentContentEngine::RequestWebKit(target.contents);
  } else {
    LOG(ERROR) << "page_engine_requested: unknown engine " << *engine;
  }
}

void TangentBrowserView::OnEventWebkitOriginRemembered(
    const base::DictValue& event) {
  const std::optional<uint64_t> generation =
      FindGeneration(event, "generation");
  const std::optional<bool> remember = event.FindBool("remember");
  if (!generation || !remember) {
    LOG(ERROR) << "webkit_origin_remembered: malformed event";
    return;
  }
  if (!site_controls_ || *generation != site_controls_->generation()) {
    LOG(ERROR) << "webkit_origin_remembered: no session for this opening";
    return;
  }
  site_controls_->SetEngineRemembered(*remember);
}

void TangentBrowserView::OnEventSplitCreate(const base::DictValue& event) {
  bool malformed = false;
  const std::optional<workspace::SplitSide> side =
      ParseSplitSide(event, &malformed);
  std::optional<workspace::TabTarget> target = ParseTabTarget(event);
  if (!target || malformed) {
    LOG(ERROR) << "split_create: malformed event";
    return;
  }
  const bool place_at_target =
      event.FindBool("place_at_target").value_or(false);
  HandleSplitCreate(std::move(*target), side, place_at_target);
}

void TangentBrowserView::OnEventSplitRatioCommitted(
    const base::DictValue& event) {
  std::optional<workspace::TabTarget> target = ParseTabTarget(event);
  const std::optional<double> ratio = event.FindDouble("ratio");
  if (!target || !ratio) {
    LOG(ERROR) << "split_ratio_committed: malformed event";
    return;
  }
  HandleSplitRatioCommitted(std::move(*target), *ratio);
}

void TangentBrowserView::OnEventSplitPaneDropped(const base::DictValue& event) {
  const auto pane = ParseTabTarget(event);
  const auto* partner = event.FindString("partner_id");
  const auto swap = event.FindBool("swap");
  const auto anchor = ParseInsertAnchor(event, "before_tab_id");
  if (!pane || !partner || !base::Uuid::ParseLowercase(*partner).is_valid() ||
      !swap || !anchor || saved_tabs_->SavedSplitFolderOf(*pane)) {
    return;
  }
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const workspace::TabTarget peer{pane->profile_key, workspace::TabId(*partner)};
  std::optional<workspace::TabId> before;
  if (anchor->before) {
    before.emplace(anchor->before->AsLowercaseString());
    const auto dest = service->Resolve(
        workspace::TabTarget{pane->profile_key, *before});
    if (*swap || !dest || dest.host != service->CommittedSpaceBrowser(viewport_id()) ||
        *before == pane->tab_id) {
      return;
    }
  }
  // Reordering during coordinator dispatch is refused. Wait for the
  // presentation transaction to finish, then re-resolve both endpoints.
  service->EditSplitPair(
      viewport_id(), *pane, peer, *swap,
      base::BindPostTaskToCurrentDefault(base::BindOnce(
          [](base::WeakPtr<TangentBrowserView> view, workspace::TabTarget pane,
             bool swap, std::optional<workspace::TabId> before,
             workspace::TabSelectionOutcome outcome) {
            if (!view || outcome != workspace::TabSelectionOutcome::kSelected) {
              return;
            }
            if (!swap) {
              auto* service = TangentWorkspaceService::GetInstance();
              const auto tab = service->Resolve(pane);
              if (!tab || tab.host != service->CommittedSpaceBrowser(view->viewport_id())) {
                return;
              }
              TabStripModel* model = tab.host->tab_strip_model();
              const int index = model->GetIndexOfWebContents(tab.contents);
              if (model->ContainsIndex(index) && !model->GetSplitForTab(index)) {
                view->HandleTabReordered(pane, before);
              }
            }
            view->SyncTabsToAllWindows();
            if (view->tangent_layout_) {
              view->tangent_layout_->RepushPaneFacts();
            }
          },
          weak_factory_.GetWeakPtr(), *pane, *swap, before)));
}

void TangentBrowserView::OnEventSavedSplitPaneDropped(
    const base::DictValue& event) {
  const auto folder = ParseSavedTarget(event);
  const auto* pane = event.FindString("pane_id");
  const auto* peer = event.FindString("partner_id");
  const auto* dest = event.FindString("folder_id");
  const auto swap = event.FindBool("swap");
  const auto anchor = ParseInsertAnchor(event, "before_saved_id");
  if (!folder || !pane || !peer || !dest || !swap || !anchor ||
      (!dest->empty() && !base::Uuid::ParseLowercase(*dest).is_valid())) {
    return;
  }
  saved_tabs_->DropSplitPane(*folder, base::Uuid::ParseLowercase(*pane),
                             base::Uuid::ParseLowercase(*peer), *swap, *dest,
                             SavedInsertBefore(*anchor));
}

void TangentBrowserView::OnEventSplitSwap(const base::DictValue& event) {
  if (std::optional<workspace::TabTarget> target = ParseTabTarget(event)) {
    HandleSplitSwap(std::move(*target));
  }
}

void TangentBrowserView::OnEventSplitOpenUrl(const base::DictValue& event) {
  bool malformed = false;
  const std::optional<workspace::SplitSide> side =
      ParseSplitSide(event, &malformed);
  std::optional<workspace::TabTarget> target = ParseTabTarget(event);
  const std::string* input = event.FindString("input");
  if (!target || !input || !side || malformed) {
    LOG(ERROR) << "split_open_url: malformed event";
    return;
  }
  auto* service = TangentWorkspaceService::GetInstance();
  const auto live = service->Resolve(*target);
  if (!live || service->DisplayedTabId(viewport_id()) != target->tab_id.value()) {
    return;
  }
  const std::string space = ActiveSpaceIdString();
  auto* bridge = TangentSavedTabBridge::GetForProfile(live.host->GetProfile());
  const auto row = bridge ? bridge->RowForTabId(
      base::Uuid::ParseLowercase(space),
      base::Uuid::ParseLowercase(target->tab_id.value())) : std::nullopt;
  if (row) {
    // The palette always appends a typed partner on the right.
    if (*side == workspace::SplitSide::kRight) {
      context_menus_->OpenSavedPageSplit(
          {target->profile_key, workspace::SpaceId(space),
           workspace::SavedId(row->saved_id.AsLowercaseString())},
          *target, ResolveTypedInput(*input));
    }
    return;
  }
  HandleSplitOpenUrl(std::move(*target), *input, *side);
}

void TangentBrowserView::OnEventSplitPreview(const base::DictValue& event) {
  if (tangent_layout_) {
    tangent_layout_->SetSplitPreview(event.FindInt("offset").value_or(0));
  }
}

void TangentBrowserView::OnEventSplitSetLayout(const base::DictValue& event) {
  std::optional<workspace::TabTarget> target = ParseTabTarget(event);
  const std::string* layout = event.FindString("layout");
  if (!target || !layout ||
      (*layout != "side_by_side" && *layout != "stacked")) {
    LOG(ERROR) << "split_set_layout: malformed event";
    return;
  }
  HandleSplitSetLayout(std::move(*target),
                       *layout == "stacked"
                           ? workspace::SplitLayout::kStacked
                           : workspace::SplitLayout::kSideBySide);
}

void TangentBrowserView::OnEventSplitReplacePane(
    const base::DictValue& event) {
  std::optional<workspace::TabTarget> target = ParseTabTarget(event);
  const base::DictValue* replacement = event.FindDict("replacement");
  const std::string* profile_key =
      replacement ? replacement->FindString("profile_key") : nullptr;
  const std::string* tab_id =
      replacement ? replacement->FindString("tab_id") : nullptr;
  bool malformed = false;
  const auto side = ParseSplitSide(event, &malformed);
  if (malformed || !target || !profile_key || !tab_id) {
    LOG(ERROR) << "split_replace_pane: malformed event";
    return;
  }
  HandleSplitReplacePane(std::move(*target),
                         workspace::TabTarget{workspace::ProfileKey(*profile_key),
                                              workspace::TabId(*tab_id)}, side);
}

void TangentBrowserView::OnEventSplitSave(const base::DictValue& event) {
  std::optional<workspace::TabTarget> target = ParseTabTarget(event);
  const std::optional<InsertAnchor> anchor =
      ParseInsertAnchor(event, "before_saved_id");
  if (!target || !anchor) {
    LOG(ERROR) << "split_save: malformed event";
    return;
  }
  saved_tabs_->SaveSplit(std::move(*target), SavedInsertBefore(*anchor));
}

void TangentBrowserView::OnEventSavedSplitUnsaved(
    const base::DictValue& event) {
  if (std::optional<workspace::SavedTarget> target = ParseSavedTarget(event)) {
    saved_tabs_->UnsaveSplit(std::move(*target));
  }
}

void TangentBrowserView::OnEventSavedSplitCreated(
    const base::DictValue& event) {
  bool malformed = false;
  const std::optional<workspace::SplitSide> side =
      ParseSplitSide(event, &malformed);
  std::optional<workspace::SavedTarget> target = ParseSavedTarget(event);
  const base::DictValue* tab = event.FindDict("tab");
  const std::string* profile_key =
      tab ? tab->FindString("profile_key") : nullptr;
  const std::string* tab_id = tab ? tab->FindString("tab_id") : nullptr;
  if (!target || !side || malformed || !profile_key || !tab_id) {
    LOG(ERROR) << "saved_split_created: malformed event";
    return;
  }
  saved_tabs_->CreateSplitFromRow(
      std::move(*target),
      workspace::TabTarget{workspace::ProfileKey(*profile_key),
                           workspace::TabId(*tab_id)},
      *side);
}

void TangentBrowserView::OnEventSplitClose(const base::DictValue& event) {
  if (std::optional<workspace::TabTarget> target = ParseTabTarget(event)) {
    HandleSplitClose(std::move(*target));
  }
}

void TangentBrowserView::OnEventBrowserCommand(const base::DictValue& event) {
  // A Chromium command chosen from the palette or the general menu (Rust's
  // command table, Route::Browser). It enters Chromium's one command funnel
  // at this window's Browser, exactly where its menu item or key enters, so
  // the same seams route it: HandleBrowserCommand's host transactions (Cmd+W
  // on a Peek, the space-scoped reopen), then BrowserForUnhandledCommand's
  // choice of the Browser that runs it, then Chromium's enablement.
  const std::optional<int> command = event.FindInt("command");
  if (!command) {
    LOG(ERROR) << "browser_command: missing command";
    return;
  }
  if (IsTangentOwnCommand(*command)) {
    // Rust runs its own commands; one sent here would only bounce back.
    LOG(ERROR) << "browser_command: refusing Tangent command " << *command;
    return;
  }
  if (!chrome::ExecuteCommand(BrowserForInterface(browser()), *command)) {
    VLOG(1) << "browser_command: " << *command << " not executed";
  }
}

void TangentBrowserView::OnEventExtensionsManage(const base::DictValue&) {
  HandleNavigate("new_tab", "tangent://extensions");
}

void TangentBrowserView::OnEventExtensionContextRequested(
    const base::DictValue& event) {
  if (const std::string* id = event.FindString("id")) {
    // Deferred: native menus pump a nested run loop (see
    // OnEventSpaceMenuRequested).
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&TangentContextMenus::ShowExtensionContextMenu,
                                  context_menus_->GetWeakPtr(), *id));
  }
}

void TangentBrowserView::OnEventExtensionPinToggled(
    const base::DictValue& event) {
  extensions_->TogglePin(event);
}

void TangentBrowserView::OnEventExtensionSetEnabled(
    const base::DictValue& event) {
  extensions_->SetEnabled(event);
}

void TangentBrowserView::OnEventExtensionReload(const base::DictValue& event) {
  extensions_->Reload(event);
}

void TangentBrowserView::OnEventExtensionRemove(const base::DictValue& event) {
  extensions_->Remove(event);
}

void TangentBrowserView::OnEventExtensionsSetDeveloperMode(
    const base::DictValue& event) {
  extensions_->SetDeveloperMode(event);
}

void TangentBrowserView::OnEventExtensionsLoadUnpacked(
    const base::DictValue&) {
  extensions_->LoadUnpacked();
}

void TangentBrowserView::OnEventExtensionsUpdateAll(const base::DictValue&) {
  extensions_->UpdateAll();
}

void TangentBrowserView::OnEventExtensionActionClicked(
    const base::DictValue& event) {
  extensions_->RunAction(event);
}

void TangentBrowserView::OnEventExtensionPopupPlaced(
    const base::DictValue& event) {
  extensions_->PlacePopup(event);
}

void TangentBrowserView::OnEventExtensionPopupDismissed(
    const base::DictValue& event) {
  extensions_->DismissPopup(event);
}

void TangentBrowserView::OnEventExtensionSidePanelClosed(
    const base::DictValue&) {
  // Hiding a contextual panel also finishes a slide. Its document stays
  // with the owning tab until that tab closes or another panel replaces it.
  if (extensions_->has_side_panel()) {
    extensions_->CloseSidePanel();
  }
}

void TangentBrowserView::OnEventExtensionSidePanelResized(
    const base::DictValue& event) {
  if (const std::optional<double> width = event.FindDouble("width")) {
    extensions_->ResizeSidePanel(static_cast<float>(*width));
  }
}

void TangentBrowserView::OnEventHistoryClosed(const base::DictValue&) {
  // Panel closed: cancel any in-flight HistoryService query (the
  // StopPaletteAutocomplete precedent).
  if (history_controller_) {
    history_controller_->CancelPendingQuery();
  }
}

void TangentBrowserView::OnEventHistoryQuery(const base::DictValue& event) {
  const std::string* text = event.FindString("text");
  const std::optional<double> generation = event.FindDouble("generation");
  if (text && generation && *generation >= 0 && history_controller_) {
    const uint64_t query = static_cast<uint64_t>(*generation);
    if (event.FindBool("more").value_or(false)) {
      history_controller_->HandleHistoryLoadMore(query);
    } else {
      history_controller_->HandleHistoryQuery(*text, query);
    }
  }
}

void TangentBrowserView::OnEventHistoryOpen(const base::DictValue& event) {
  const std::string* url = event.FindString("url");
  if (url && history_controller_) {
    history_controller_->HandleHistoryOpen(*url);
  }
}

void TangentBrowserView::OnEventHistoryDelete(const base::DictValue& event) {
  const auto* urls = event.FindList("urls");
  const auto generation = event.FindInt("generation");
  if (urls && generation && *generation > 0 && history_controller_) {
    history_controller_->HandleHistoryDelete(*urls, *generation);
  }
}

void TangentBrowserView::OnEventUpdateNotice(const base::DictValue& event) {
  const auto* build = event.FindString("build");
  const auto* action = event.FindString("action");
  if (build && action) {
    updater::ActOnNotice(*build, *action);
  }
}

void TangentBrowserView::OnEventArchiveQuery(const base::DictValue& event) {
  const std::string* query = event.FindString("query");
  if (query && archive_controller_) {
    archive_controller_->Show(*query);
  }
}

void TangentBrowserView::OnEventArchiveShowMore(const base::DictValue&) {
  if (archive_controller_) {
    archive_controller_->ShowMore();
  }
}

void TangentBrowserView::OnEventArchiveOpen(const base::DictValue& event) {
  const std::string* id = event.FindString("id");
  if (id && archive_controller_) {
    archive_controller_->Open(*id);
  }
}

void TangentBrowserView::OnEventArchiveRemove(const base::DictValue& event) {
  const std::string* id = event.FindString("id");
  if (id && archive_controller_) {
    archive_controller_->Remove(*id);
  }
}

void TangentBrowserView::OnEventArchiveClear(const base::DictValue&) {
  if (archive_controller_) {
    archive_controller_->Clear();
  }
}

void TangentBrowserView::OnEventArchiveClosed(const base::DictValue&) {
  if (archive_controller_) {
    archive_controller_->Hide();
  }
}

void TangentBrowserView::OnEventDownloadsOpened(const base::DictValue&) {
  if (downloads_controller_) {
    downloads_controller_->HandleDownloadsOpened();
  }
}

void TangentBrowserView::OnEventDownloadsClosed(const base::DictValue&) {
  if (downloads_controller_) {
    downloads_controller_->HandleDownloadsClosed();
  }
}

void TangentBrowserView::OnEventDownloadsQuery(const base::DictValue& event) {
  const std::string* query = event.FindString("query");
  if (query && downloads_controller_) {
    downloads_controller_->HandleDownloadsQuery(*query);
  }
}

void TangentBrowserView::OnEventDownloadsContextRequested(
    const base::DictValue& event) {
  const auto id = event.FindInt("id");
  if (id && *id > 0 && downloads_controller_) {
    // Capture the item before yielding. File lookup also keeps the native
    // menu's nested run loop outside the Secant input callback.
    downloads_controller_->PrepareFileMenu(
        static_cast<uint32_t>(*id),
        base::BindOnce(&TangentContextMenus::ShowDownloadMenu,
                       context_menus_->GetWeakPtr()));
  }
}

void TangentBrowserView::OnEventDownloadsOpen(const base::DictValue& event) {
  std::optional<int> id = event.FindInt("id");
  if (id && downloads_controller_) {
    downloads_controller_->HandleDownloadsOpen(static_cast<uint32_t>(*id));
  }
}

void TangentBrowserView::OnEventDownloadsRemove(const base::DictValue& event) {
  std::optional<int> id = event.FindInt("id");
  if (id && downloads_controller_) {
    downloads_controller_->HandleDownloadsRemove(static_cast<uint32_t>(*id));
  }
}

void TangentBrowserView::OnEventDownloadsShowMore(const base::DictValue&) {
  if (downloads_controller_) {
    downloads_controller_->HandleDownloadsShowMore();
  }
}

void TangentBrowserView::OnEventDownloadsCommand(const base::DictValue& event) {
  std::optional<int> id = event.FindInt("id");
  const std::string* name = event.FindString("command");
  std::optional<TangentDownloadsController::Command> command =
      name ? TangentDownloadsController::ParseCommand(*name) : std::nullopt;
  if (!id || !command) {
    LOG(ERROR) << "TangentBrowserView: malformed downloads_command";
    return;
  }
  if (downloads_controller_) {
    downloads_controller_->HandleDownloadsCommand(static_cast<uint32_t>(*id),
                                                  *command);
  }
}

void TangentBrowserView::OnEventBrowserSettingAction(
    const base::DictValue& event) {
  const std::string* key = event.FindString("key");
  const std::string* value = event.FindString("value");
  if (key && (*key == "saved_data" || *key == "saved_data_action")) {
    if (!value || !saved_data_controller_)
      return;
    if (*key == "saved_data")
      saved_data_controller_->Navigate(*value);
    else
      saved_data_controller_->Action(*value);
    return;
  }
  if (key && *key == "tangent_account") {
    if (auto* widget = GetWidget())
      account::Present(widget->GetNativeWindow());
    return;
  }
  if (!key || !settings_controller_) {
    return;
  }
  settings_controller_->HandleSettingAction(*key, value ? *value : std::string());
}

}  // namespace tangent
