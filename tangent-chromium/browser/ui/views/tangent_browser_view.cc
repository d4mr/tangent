// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"

#include <algorithm>
#include <cmath>
#include <limits>
#include <set>
#include <string_view>
#include <utility>

#include "base/auto_reset.h"
#include "base/check.h"
#include "base/check_is_test.h"
#include "base/command_line.h"
#include "base/containers/flat_map.h"
#include "base/containers/span.h"
#include "base/debug/stack_trace.h"
#include "base/files/file_util.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/json/json_writer.h"
#include "base/logging.h"
#include "base/memory/ref_counted_memory.h"
#include "base/no_destructor.h"
#include "base/numerics/byte_conversions.h"
#include "base/numerics/safe_conversions.h"
#include "base/observer_list.h"
#include "base/path_service.h"
#include "base/scoped_multi_source_observation.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_split.h"
#include "base/strings/string_util.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/single_thread_task_runner.h"
#include "base/time/time.h"
#include "base/trace_event/trace_event.h"
#include "chrome/app/chrome_command_ids.h"
#include "chrome/browser/autocomplete/autocomplete_classifier_factory.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/dom_distiller/tab_utils.h"
#include "chrome/browser/extensions/extension_action_runner.h"
#include "chrome/browser/extensions/extension_tab_util.h"
#include "chrome/browser/extensions/extension_uninstall_dialog.h"
#include "chrome/browser/extensions/extension_view_host.h"
#include "chrome/browser/extensions/extension_view_host_factory.h"
#include "chrome/browser/picture_in_picture/picture_in_picture_window_manager.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_attributes_entry.h"
#include "chrome/browser/profiles/profile_attributes_storage.h"
#include "chrome/browser/profiles/profile_avatar_icon_util.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/profiles/profile_attributes_storage_observer.h"
#include "chrome/browser/profiles/profile_window.h"
#include "chrome/browser/profiles/profile_manager_observer.h"
#include "chrome/browser/profiles/profiles_state.h"
#include "chrome/browser/reading_list/reading_list_model_factory.h"
#include "chrome/browser/ssl/chrome_security_state_util.h"
#include "chrome/browser/tab_list/tab_list_interface.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_commands.h"
#include "chrome/browser/ui/browser_init_state.h"
#include "chrome/browser/ui/browser_tabrestore.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_features.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/browser_window/public/desktop_browser_window_capabilities.h"
#include "chrome/browser/ui/chrome_pages.h"
#include "chrome/browser/ui/extensions/extension_popup_types.h"
#include "chrome/browser/ui/simple_message_box.h"
#include "chrome/browser/ui/tabs/split_tab_metrics.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model_observer.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "chrome/browser/ui/views/extensions/extension_popup.h"
#include "chrome/browser/ui/views/frame/contents_container_view.h"
#include "chrome/browser/ui/views/frame/contents_web_view.h"
#include "chrome/browser/ui/views/frame/multi_contents_view.h"
#include "chrome/browser/ui/views/frame/multi_contents_view_mini_toolbar.h"
#include "chrome/browser/ui/views/frame/top_container_view.h"
#include "chrome/browser/ui/views/page_info/page_info_bubble_specification.h"
#include "chrome/browser/ui/views/page_info/page_info_bubble_view.h"
#include "chrome/browser/ui/views/toolbar/toolbar_view.h"
#include "chrome/common/chrome_constants.h"
#include "chrome/common/chrome_paths.h"
#include "chrome/common/webui_url_constants.h"
#include "components/dom_distiller/core/url_utils.h"
#include "components/input/native_web_keyboard_event.h"
#include "components/omnibox/browser/autocomplete_classifier.h"
#include "components/omnibox/browser/autocomplete_match.h"
#include "components/reading_list/core/reading_list_entry.h"
#include "components/reading_list/core/reading_list_model.h"
#include "components/sessions/content/session_tab_helper.h"
#include "components/sessions/core/serialized_navigation_entry.h"
#include "components/sessions/core/serialized_user_agent_override.h"
#include "components/split_tabs/split_tab_id.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tab_groups/tab_group_color.h"
#include "components/tabs/public/split_tab_data.h"
#include "components/tabs/public/tab_interface.h"
#include "components/url_formatter/url_fixer.h"
#include "components/zoom/page_zoom.h"
#include "components/zoom/zoom_controller.h"
#include "content/public/browser/favicon_status.h"
#include "content/public/browser/media_session.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/reload_type.h"
#include "content/public/browser/render_widget_host_view.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "content/public/common/page_zoom.h"
#include "content/public/common/url_constants.h"
#include "extensions/browser/extension_action.h"
#include "extensions/browser/extension_action_manager.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/buildflags/buildflags.h"
#include "extensions/common/extension.h"
#include "extensions/common/extension_set.h"
#include "extensions/common/manifest_handlers/options_page_info.h"
#include "mojo/public/cpp/bindings/receiver.h"
#include "services/media_session/public/mojom/media_session.mojom.h"
#include "tangent/browser/extensions/extension_api_adapter.h"
#include "tangent/browser/reading_list/reading_list_bridge.h"
#include "tangent/browser/session/tangent_tab_restore_scope.h"
#include "tangent/browser/session/tangent_window_tag_controller.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/peek_navigation.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/tangent_switches.h"
#include "tangent/browser/test/tangent_invariants.h"
#include "tangent/browser/ui/tangent_commands.h"
#include "tangent/browser/ui/tangent_event_names.h"
#include "tangent/browser/ui/tangent_ui_thread_watch.h"
#include "tangent/browser/ui/views/space_selection_request_receipt.h"
#include "tangent/browser/ui/views/tangent_browser_view_layout.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_devtools_dock_coordinator.h"
#include "tangent/browser/ui/views/tangent_devtools_dock_presenter.h"
#include "tangent/browser/ui/views/tangent_downloads_controller.h"
#include "tangent/browser/ui/views/tangent_keyboard_panes.h"
#include "tangent/browser/ui/views/tangent_surfaces_controller.h"
#include "tangent/browser/surfaces/tangent_find_bar.h"
#include "tangent/browser/surfaces/tangent_surface_audit.h"
#include "tangent/browser/ui/views/tangent_favicon_controller.h"
#include "tangent/browser/ui/views/tangent_gpui_event_router.h"
#include "tangent/browser/ui/views/tangent_history_controller.h"
#include "tangent/browser/ui/views/tangent_image_ingest.h"
#include "tangent/browser/ui/views/tangent_palette_autocomplete_controller.h"
#include "tangent/browser/ui/views/tangent_peek_scrim_view.h"
#include "tangent/browser/ui/views/tangent_profile_scoped_key.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "third_party/blink/public/common/input/web_input_event.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "third_party/skia/include/core/SkColor.h"
#include "ui/base/accelerators/accelerator.h"
#include "ui/base/accelerators/accelerator_manager.h"
#include "ui/base/clipboard/scoped_clipboard_writer.h"
#include "ui/base/cursor/cursor.h"
#include "ui/base/hit_test.h"
#include "ui/base/metadata/metadata_impl_macros.h"
#include "ui/base/mojom/menu_source_type.mojom.h"
#include "ui/base/page_transition_types.h"
#include "ui/base/window_open_disposition.h"
#include "ui/compositor/compositor.h"
#include "ui/compositor/layer.h"
#include "ui/content_accelerators/accelerator_util.h"
#include "ui/display/screen.h"
#include "ui/events/event.h"
#include "ui/events/event_constants.h"
#include "ui/events/keycodes/keyboard_codes.h"
#include "ui/gfx/geometry/insets.h"
#include "ui/gfx/geometry/rect_f.h"
#include "ui/gfx/image/image.h"
#include "ui/menus/simple_menu_model.h"
#include "ui/native_theme/native_theme.h"
#include "ui/views/background.h"
#include "ui/views/bubble/bubble_anchor.h"
#include "ui/views/bubble/bubble_border.h"
#include "ui/views/controls/menu/menu_runner.h"
#include "ui/views/focus/focus_manager.h"
#include "ui/views/view.h"
#include "ui/views/view_utils.h"
#include "ui/views/window/non_client_view.h"
#include "url/origin.h"
#include "url/url_constants.h"

#if BUILDFLAG(IS_MAC)
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_content_frame_capturer.h"
#endif

namespace tangent {

namespace {

base::Uuid ParseTabUuid(std::string value) {
  value.erase(std::remove(value.begin(), value.end(), '-'), value.end());
  if (value.size() != 32) {
    return base::Uuid();
  }
  value.insert(20, "-");
  value.insert(16, "-");
  value.insert(12, "-");
  value.insert(8, "-");
  return base::Uuid::ParseCaseInsensitive(value);
}

std::optional<workspace::TabTarget> ParseTabTarget(
    const base::DictValue& event) {
  const base::DictValue* target = event.FindDict("target");
  const std::string* profile_key =
      target ? target->FindString("profile_key") : nullptr;
  const std::string* tab_id = target ? target->FindString("tab_id") : nullptr;
  if (!profile_key || !tab_id) {
    return std::nullopt;
  }
  return workspace::TabTarget{workspace::ProfileKey(*profile_key),
                              workspace::TabId(*tab_id)};
}

std::optional<workspace::SavedTarget> ParseSavedTarget(
    const base::DictValue& event) {
  const base::DictValue* target = event.FindDict("target");
  const std::string* profile_key =
      target ? target->FindString("profile_key") : nullptr;
  const std::string* space_id =
      target ? target->FindString("space_id") : nullptr;
  const std::string* saved_id =
      target ? target->FindString("saved_id") : nullptr;
  if (!profile_key || !space_id || !saved_id) {
    return std::nullopt;
  }
  return workspace::SavedTarget{
      workspace::ProfileKey(*profile_key), workspace::SpaceId(*space_id),
      workspace::SavedId(*saved_id)};
}

// An insertion anchor on the wire: the UUID of the sibling the moved
// item lands in front of, or an explicit null for an append. A missing or
// malformed field refuses the command; defaulting it to an append would land
// the item somewhere the user never pointed.
struct InsertAnchor {
  std::optional<base::Uuid> before;
};

std::optional<InsertAnchor> ParseInsertAnchor(const base::DictValue& event,
                                              std::string_view key) {
  const base::Value* value = event.Find(key);
  if (!value) {
    return std::nullopt;
  }
  if (value->is_none()) {
    return InsertAnchor{};
  }
  const std::string* text = value->GetIfString();
  const base::Uuid uuid =
      text ? base::Uuid::ParseLowercase(*text) : base::Uuid();
  if (!uuid.is_valid()) {
    return std::nullopt;
  }
  return InsertAnchor{uuid};
}

std::optional<TangentSavedTabBridge::InsertBefore> SavedInsertBefore(
    const InsertAnchor& anchor) {
  if (!anchor.before) {
    return std::nullopt;
  }
  return TangentSavedTabBridge::InsertBefore(*anchor.before);
}

// Thin local alias over the shared resolver (tangent_tab_id.h): identity
// resolves only inside an already-chosen authoritative model. The workspace
// presentation backend uses the shared helper directly.
content::WebContents* FindTabByUuidInModel(TabStripModel* model,
                                           const base::Uuid& uuid) {
  return TangentTabId::FindInModel(model, uuid);
}

content::WebContents* ResolveTabInHost(Browser* host,
                                       const workspace::TabId& tab_id) {
  if (!host) {
    return nullptr;
  }
  content::WebContents* contents = TangentTabId::FindInModel(
      host->tab_strip_model(), base::Uuid::ParseLowercase(tab_id.value()));
  return contents && !contents->IsBeingDestroyed() ? contents : nullptr;
}

workspace::TabTarget TabTargetForContents(content::WebContents* contents) {
  Profile* profile = contents ? Profile::FromBrowserContext(
                                    contents->GetBrowserContext())
                              : nullptr;
  return workspace::TabTarget{
      workspace::ProfileKey(profile ? ProfileRuntimeKey(profile)
                                    : std::string()),
      workspace::TabId(contents ? TangentTabId::GetOrCreate(contents)
                                      .AsLowercaseString()
                                : std::string())};
}

workspace::SavedTarget SavedTargetForRow(
    Profile* profile,
    const base::Uuid& space_id,
    const TangentSavedTabBridge::Row& row) {
  return workspace::SavedTarget{
      workspace::ProfileKey(profile ? ProfileRuntimeKey(profile)
                                    : std::string()),
      workspace::SpaceId(space_id.AsLowercaseString()),
      workspace::SavedId(row.saved_id.AsLowercaseString())};
}

// Which host holds a saved row's live instance, asked of the one workspace
// resolver immediately before every saved-row materialization. Identity is
// unique per profile by construction, so there is no conflict case.
TangentWorkspaceService::ResolvedTabTarget FindProfileLiveTab(
    Profile* profile,
    const base::Uuid& tab_id) {
  if (!profile || !tab_id.is_valid()) {
    return {};
  }
  return TangentWorkspaceService::GetInstance()->Resolve(workspace::TabTarget{
      workspace::ProfileKey(ProfileRuntimeKey(profile)),
      workspace::TabId(tab_id.AsLowercaseString())});
}

std::map<std::string, std::u16string>& TabCustomTitles() {
  static base::NoDestructor<std::map<std::string, std::u16string>> titles;
  return *titles;
}

// 16 UUID bytes from a lowercase UUID string (saved-tab guids). Zeroed on
// malformed input.
std::array<uint8_t, 16> UuidBytesFromString(const std::string& uuid_string) {
  std::string hex;
  hex.reserve(32);
  for (char c : uuid_string) {
    if (c != '-') {
      hex.push_back(c);
    }
  }
  std::array<uint8_t, 16> bytes{};
  if (hex.size() == 32) {
    base::HexStringToSpan(hex, bytes);
  }
  return bytes;
}

// Pack a "#rrggbb" hex color into 0xRRGGBBAA (opaque alpha). 0 on malformed
// input, which the Rust side treats as "unset".
uint32_t PackRgbaHex(const std::string& hex_color) {
  std::string hex = hex_color;
  if (!hex.empty() && hex.front() == '#') {
    hex.erase(hex.begin());
  }
  if (hex.size() != 6) {
    return 0;
  }
  std::array<uint8_t, 3> rgb{};
  if (!base::HexStringToSpan(hex, rgb)) {
    return 0;
  }
  return (static_cast<uint32_t>(rgb[0]) << 24) |
         (static_cast<uint32_t>(rgb[1]) << 16) |
         (static_cast<uint32_t>(rgb[2]) << 8) | 0xFFu;
}

DisplayContext CommittedDisplayContext(Browser* viewport,
                                       const std::string& viewport_id,
                                       const std::string& space_id) {
  DisplayContext context =
      DisplayContextRegistry::GetInstance()->CommittedForViewport(viewport,
                                                                  space_id);
  if (context.viewport_id != viewport_id) {
    context.owner_browser = nullptr;
    context.contents_host = nullptr;
    context.profile = nullptr;
    context.contents = nullptr;
  }
  return context;
}

std::vector<TangentBrowserView*> RestoredViewportViews(Profile* profile) {
  std::vector<TangentBrowserView*> viewport_views;
  if (!profile) {
    return viewport_views;
  }
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (!window || window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->IsDeleteScheduled() || window->GetProfile() != profile ||
        GetInternalBrowserRole(window->GetSessionID().id()) !=
            InternalBrowserRole::kNone) {
      continue;
    }
    Browser* browser = tangent::BrowserForInterface(window);
    BrowserView* browser_view =
        browser ? BrowserView::GetBrowserViewForBrowser(browser) : nullptr;
    auto* tangent_view =
        browser_view ? views::AsViewClass<TangentBrowserView>(browser_view)
                     : nullptr;
    if (tangent_view && tangent_view->has_gpui_bridge()) {
      viewport_views.push_back(tangent_view);
    }
  }
  return viewport_views;
}

// A shell restored from a session record that carried its own SpaceId
//. Restored shells survive startup together; only untagged shells are
// reduced around them.
bool IsSessionRestoredViewport(const TangentBrowserView* view) {
  return TangentWorkspaceService::GetInstance()
      ->RestoredViewportSpace(view->browser()->GetSessionID())
      .has_value();
}

TangentBrowserView* PreferredRestoredViewport(
    const std::vector<TangentBrowserView*>& views) {
  return views.empty()
             ? nullptr
             : *std::ranges::max_element(
                   views, [](TangentBrowserView* lhs, TangentBrowserView* rhs) {
                     const int lhs_tabs =
                         lhs->browser()->GetTabStripModel()->count();
                     const int rhs_tabs =
                         rhs->browser()->GetTabStripModel()->count();
                     if (lhs_tabs != rhs_tabs) {
                       return lhs_tabs < rhs_tabs;
                     }
                     const bool lhs_active =
                         lhs->GetWidget() && lhs->GetWidget()->IsActive();
                     const bool rhs_active =
                         rhs->GetWidget() && rhs->GetWidget()->IsActive();
                     if (lhs_active != rhs_active) {
                       return !lhs_active;
                     }
                     return lhs->browser()->GetSessionID().id() <
                            rhs->browser()->GetSessionID().id();
                   });
}

// Resolves every DISTINCT space-backing profile_key to its Profile — one
// ProfileManager lookup per key per sync (docs/tab-model.md, "Profile binding
// and lifetime" — never retain a raw Profile* across tasks; re-resolve per use:
// the sync fan-outs serialize every space whose profile is LOADED, so the
// swipe's cross-profile neighbor columns render real rows mid-drag). Lookup
// only, never loads (rules 2/3: profiles are resolved fresh at use time, and
// an unloaded profile renders identity-only until something else loads it) —
// keys whose profile is not loaded map to nullptr; callers skip those spaces.
std::map<std::string, Profile*> LoadedSpaceProfiles(
    Profile* viewport_profile) {
  std::map<std::string, Profile*> profiles;
  ProfileManager* pm = g_browser_process->profile_manager();
  base::FilePath user_data_dir;
  if (!pm || !base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
    return profiles;
  }
  // A SEALED (off-the-record) viewport sees only the profile domain it owns.
  //
  // This function answers "which profiles may this viewport project", and it
  // used to answer it identically for every viewport: every loaded durable
  // profile, whoever was asking. So an Incognito window's SyncTabsToGpui
  // walked the regular profiles' space hosts and pushed their titles, URLs and
  // favicon BYTES into the sealed window's Rust state. Nothing rendered them
  // -- the sidebar filters by space -- but they were in the sealed window's
  // memory, which is the violation regardless of who reads it. The incognito
  // boundary already discards durable surfaces; it never discarded `tabs`,
  // because those were not supposed to arrive.
  //
  // Ephemeral keys were already gated this way. Durable ones now are too,
  // which is the whole difference.
  const bool sealed = viewport_profile && viewport_profile->IsOffTheRecord();
  for (const workspace::SpaceRecord& space :
       TangentWorkspaceService::GetInstance()->CatalogSnapshot().spaces) {
    auto [it, inserted] =
        profiles.try_emplace(space.profile_key.value(), nullptr);
    if (inserted) {
      if (sealed) {
        it->second =
            ProfileOwnsRuntimeKey(viewport_profile, space.profile_key.value())
                ? viewport_profile
                : nullptr;
      } else if (space.lifetime == workspace::SpaceLifetime::kEphemeral) {
        // An ephemeral profile is never path-addressable and must never be
        // discovered process-wide. Only its owning viewport may resolve it.
      it->second =
          ProfileOwnsRuntimeKey(viewport_profile, space.profile_key.value())
              ? viewport_profile
              : nullptr;
      } else {
        const std::optional<workspace::DurableProfileKey> durable_profile =
            workspace::DurableProfileKey::CreateExact(
                space.profile_key.value());
        it->second = durable_profile
                         ? pm->GetProfileByPath(user_data_dir.Append(
                               durable_profile->basename().path()))
                         : nullptr;
      }
    }
  }
  return profiles;
}

// The loaded Profile backing `profile_key`, or null (unloaded / unknown key).
Profile* FindLoadedSpaceProfile(
    const std::map<std::string, Profile*>& space_profiles,
    const std::string& profile_key) {
  auto it = space_profiles.find(profile_key);
  return it != space_profiles.end() ? it->second : nullptr;
}

struct WindowProjectionFanoutState {
  bool scheduled = false;
  bool tabs_dirty = false;
  bool saved_dirty = false;
  bool peeks_dirty = false;
};

WindowProjectionFanoutState& GlobalWindowProjectionFanoutState() {
  static WindowProjectionFanoutState state;
  return state;
}

void RunAllWindowProjectionFanout(bool sync_tabs,
                                  bool sync_saved,
                                  bool sync_peeks) {
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->IsDeleteScheduled()) {
      continue;
    }
    BrowserView* view = BrowserView::GetBrowserViewForBrowser(
        tangent::BrowserForInterface(window));
    auto* tangent_view = views::AsViewClass<TangentBrowserView>(view);
    if (!tangent_view) {
      continue;
    }
    if (sync_tabs) {
      tangent_view->SyncTabsToGpui();
    }
    // Peek placement is derived from the ordinary display map, so a tab pass
    // always implies a Peek pass; a Peek page fact implies only this one.
    if (sync_tabs || sync_peeks) {
      tangent_view->SyncPeeksToGpui();
    }
    if (sync_saved) {
      tangent_view->SyncSavedTabsToGpui();
    }
  }
}

// One end-of-task process gate for the two per-window Chromium projections.
// A tab transaction can dirty both inputs and a BookmarkModel burst can fire
// many observer callbacks; either way each live window is visited once.
void ScheduleAllWindowProjectionFanout(bool tabs_dirty,
                                       bool saved_dirty,
                                       bool peeks_dirty = false) {
  WindowProjectionFanoutState& state = GlobalWindowProjectionFanoutState();
  state.tabs_dirty |= tabs_dirty;
  state.saved_dirty |= saved_dirty;
  state.peeks_dirty |= peeks_dirty;
  if (state.scheduled) {
    return;
  }
  state.scheduled = true;
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce([] {
        WindowProjectionFanoutState& pending =
            GlobalWindowProjectionFanoutState();
        const bool sync_tabs = std::exchange(pending.tabs_dirty, false);
        const bool sync_saved = std::exchange(pending.saved_dirty, false);
        const bool sync_peeks = std::exchange(pending.peeks_dirty, false);
        pending.scheduled = false;
        RunAllWindowProjectionFanout(sync_tabs, sync_saved, sync_peeks);
      }));
}

// Structural projection source: the returned bridge map and the observed set
// are reconciled from the same loaded durable profile walk. Callers cannot add
// a serialized profile without also subscribing to its BookmarkModel bridge.
class SavedProjectionSources final : public TangentSavedTabBridge::Observer {
 public:
  struct Source {
    raw_ptr<Profile> profile;
    raw_ptr<TangentSavedTabBridge> bridge;
  };
  using SourceMap = std::map<std::string, Source>;

  SourceMap Resolve() {
    SourceMap sources;
    std::set<TangentSavedTabBridge*> desired;
    ProfileManager* manager =
        g_browser_process ? g_browser_process->profile_manager() : nullptr;
    base::FilePath user_data_dir;
    if (manager &&
        base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
      for (const workspace::SpaceRecord& space :
           TangentWorkspaceService::GetInstance()->CatalogSnapshot().spaces) {
        if (space.lifetime != workspace::SpaceLifetime::kDurable ||
            sources.contains(space.profile_key.value())) {
          continue;
        }
        const std::optional<workspace::DurableProfileKey> durable_profile =
            workspace::DurableProfileKey::CreateExact(
                space.profile_key.value());
        Profile* profile =
            durable_profile
                ? manager->GetProfileByPath(user_data_dir.Append(
                      durable_profile->basename().path()))
                : nullptr;
        TangentSavedTabBridge* bridge =
            TangentSavedTabBridge::GetForProfile(profile);
        if (!profile || !bridge) {
          continue;
        }
        sources.emplace(space.profile_key.value(), Source{profile, bridge});
        desired.insert(bridge);
      }
    }

    std::set<TangentSavedTabBridge*> observed;
    for (const auto& bridge : observations_.sources()) {
      observed.insert(bridge.get());
    }
    for (TangentSavedTabBridge* bridge : observed) {
      if (desired.contains(bridge)) {
        continue;
      }
      observations_.RemoveObservation(bridge);
    }
    for (TangentSavedTabBridge* bridge : desired) {
      if (!observations_.IsObservingSource(bridge)) {
        observations_.AddObservation(bridge);
      }
    }
    return sources;
  }

  void OnTangentSavedTabsChanged(TangentSavedTabBridge* bridge) override {
    CHECK(observations_.IsObservingSource(bridge));
    ScheduleAllWindowProjectionFanout(/*tabs_dirty=*/false,
                                      /*saved_dirty=*/true);
  }

  void OnTangentSavedTabsDestroyed(TangentSavedTabBridge* bridge) override {
    CHECK(observations_.IsObservingSource(bridge));
    observations_.RemoveObservation(bridge);
    ScheduleAllWindowProjectionFanout(/*tabs_dirty=*/false,
                                      /*saved_dirty=*/true);
  }

 private:
  base::ScopedMultiSourceObservation<TangentSavedTabBridge,
                                     TangentSavedTabBridge::Observer>
      observations_{this};
};

SavedProjectionSources& GlobalSavedProjectionSources() {
  static base::NoDestructor<SavedProjectionSources> sources;
  return *sources;
}

// Product-facing alias for Chromium's internal pages. Registering a second URL
// scheme throughout content/omnibox would be invasive and would break existing
// WebUI security checks; translate only at Tangent's chrome boundary instead.
std::string TangentDisplayUrl(const GURL& url) {
  const std::string spec = url.spec();
  constexpr std::string_view kChrome = "chrome://";
  if (base::StartsWith(spec, kChrome, base::CompareCase::INSENSITIVE_ASCII)) {
    return std::string("tangent://") + spec.substr(kChrome.size());
  }
  return spec;
}

// security_state::SecurityLevel of `contents`' visible entry: the same entry
// GetVisibleURL() names, so a level pushed beside TangentDisplayUrl(
// GetVisibleURL()) describes that URL. A raw fact; GPUI owns the marker.
uint8_t VisibleSecurityLevel(content::WebContents* contents) {
  return static_cast<uint8_t>(
      contents ? chrome_security_state::GetSecurityLevel(contents)
               : security_state::NONE);
}

GURL TangentNavigationUrl(const std::string& input) {
  constexpr std::string_view kTangent = "tangent://";
  if (base::StartsWith(input, kTangent, base::CompareCase::INSENSITIVE_ASCII)) {
    return GURL(std::string("chrome://") + input.substr(kTangent.size()));
  }
  return GURL();
}

// The stock DevTools shortcuts need one owner-side interception after the
// renderer declines them. A transplanted WebContents still delegates raw key
// handling to its hidden owning BrowserView, while its native view and active
// accelerator target live in the visible viewport. AppKit menu accelerators
// do not have this split, which is why Cmd+Option+I already worked while raw
// F12 did not.
std::optional<int> DevToolsCommandForKeyEvent(
    const input::NativeWebKeyboardEvent& event) {
  if (event.GetType() != blink::WebInputEvent::Type::kRawKeyDown) {
    return std::nullopt;
  }
  const ui::Accelerator accelerator =
      ui::GetAcceleratorFromNativeWebKeyboardEvent(event);
  if (accelerator.key_code() == ui::VKEY_F12 &&
      accelerator.modifiers() == ui::EF_NONE) {
    return IDC_DEV_TOOLS_TOGGLE;
  }
#if BUILDFLAG(IS_MAC)
  if (accelerator.key_code() == ui::VKEY_I &&
      accelerator.modifiers() == (ui::EF_COMMAND_DOWN | ui::EF_ALT_DOWN)) {
    return IDC_DEV_TOOLS;
  }
#endif
  return std::nullopt;
}

// Self-owned helper matching Chromium's stock extension context-menu
// uninstall lifetime, but with Tangent's explicit profile and viewport parent.
class TangentExtensionUninstallHelper
    : public extensions::ExtensionUninstallDialog::Delegate {
 public:
  static void Begin(Profile* profile,
                    gfx::NativeWindow parent,
                    const extensions::Extension* extension) {
    auto* helper = new TangentExtensionUninstallHelper();
    helper->dialog_ =
        extensions::ExtensionUninstallDialog::Create(profile, parent, helper);
    helper->dialog_->ConfirmUninstall(
        extension, extensions::UNINSTALL_REASON_USER_INITIATED,
        extensions::UNINSTALL_SOURCE_TOOLBAR_CONTEXT_MENU);
  }

 private:
  void OnExtensionUninstallDialogClosed(bool did_start_uninstall,
                                        const std::u16string& error) override {
    delete this;
  }

  std::unique_ptr<extensions::ExtensionUninstallDialog> dialog_;
};

// Space context-menu command ids. Profile-submenu entries use
// kSpaceMenuProfileBase + n and are resolved via menu_profile_targets_.
enum SpaceMenuCommand {
  kSpaceMenuRename = 1,
  kSpaceMenuChangeIcon,
  kSpaceMenuAppearance,
  kSpaceMenuChangeProfile,
  kSpaceMenuNewFolder,
  kSpaceMenuDelete,
  kSavedMenuRename = 500,
  kSavedFolderMenuSetIcon,
  kSavedFolderMenuDelete,
  kSavedFolderMenuDeleteWithContents,
  kSpaceMenuNewProfile = 99,
  kSpaceMenuProfileBase = 100,
  kTabMenuRename = 600,
  kTabMenuCopyLink,
  kTabMenuClose,
  kTabMenuRemoveFavorite,
  kExtensionMenuTogglePin = 700,
  kExtensionMenuOptions,
  kExtensionMenuManage,
  kExtensionMenuRemove,
};

std::vector<ProfileAttributesEntry*> VisibleProfiles(ProfileManager* manager) {
  if (!manager) {
    return {};
  }
  std::vector<ProfileAttributesEntry*> profiles =
      manager->GetProfileAttributesStorage()
          .GetAllProfilesAttributesSortedForDisplay();
  std::erase_if(profiles, [](ProfileAttributesEntry* entry) {
    return !entry || entry->IsOmitted() || entry->IsSigninRequired();
  });
  return profiles;
}

std::string ValidatedDefaultProfileKey(ProfileManager* manager) {
  const std::vector<ProfileAttributesEntry*> profiles =
      VisibleProfiles(manager);
  if (profiles.empty()) {
    return std::string();
  }
  const base::FilePath last_used = manager->GetLastUsedProfileDir();
  auto found =
      std::ranges::find_if(profiles, [&](ProfileAttributesEntry* entry) {
        // ProfileManager implementations expose either the profile directory
        // key or its full user-data path here. Validate both shapes against a
        // visible regular storage entry; never trust the pref alone.
        return entry->GetPath() == last_used ||
               entry->GetPath().BaseName() == last_used;
      });
  auto initial =
      std::ranges::find_if(profiles, [](ProfileAttributesEntry* entry) {
        return entry->GetPath().BaseName().AsUTF8Unsafe() ==
               chrome::kInitialProfile;
      });
  ProfileAttributesEntry* selected =
      found != profiles.end()
          ? *found
          : (initial != profiles.end() ? *initial : profiles.front());
  return selected->GetPath().BaseName().AsUTF8Unsafe();
}

// ProfileAttributesStorage is a process authority and BROWSER.profiles is a
// process projection. Observing it from every TangentBrowserView made one
// storage mutation enter the same global setter once per visible and headless
// window. This process observer is the sole freshness gateway.
class ProfileProjectionObserver : public ProfileAttributesStorageObserver,
                                  public ProfileManagerObserver {
 public:
  void EnsureObserving() {
    if (storage_observation_.IsObserving() || !g_browser_process ||
        !g_browser_process->profile_manager()) {
      return;
    }
    ProfileManager* manager = g_browser_process->profile_manager();
    manager_observation_.Observe(manager);
    storage_observation_.Observe(&manager->GetProfileAttributesStorage());
  }

  uint64_t revision() const { return revision_; }

  void OnProfileAdded(Profile*) override { Refresh(); }
  void OnProfileAdded(const base::FilePath&) override { Refresh(); }
  void OnProfileWasRemoved(const base::FilePath&,
                           const std::u16string&) override {
    Refresh();
  }
  void OnProfileNameChanged(const base::FilePath&,
                            const std::u16string&) override {
    Refresh();
  }
  void OnProfileSigninRequiredChanged(const base::FilePath&) override {
    Refresh();
  }
  void OnProfileIsOmittedChanged(const base::FilePath&) override { Refresh(); }
  void OnProfileManagerDestroying() override {
    storage_observation_.Reset();
    manager_observation_.Reset();
  }

 private:
  void Refresh() {
    TangentBrowserView::SyncProfilesToGpui();
    ScheduleAllWindowProjectionFanout(/*tabs_dirty=*/false,
                                      /*saved_dirty=*/true);
    ++revision_;
  }

  base::ScopedObservation<ProfileAttributesStorage,
                          ProfileAttributesStorageObserver>
      storage_observation_{this};
  base::ScopedObservation<ProfileManager, ProfileManagerObserver>
      manager_observation_{this};
  uint64_t revision_ = 0;
};

ProfileProjectionObserver& GlobalProfileProjectionObserver() {
  static base::NoDestructor<ProfileProjectionObserver> observer;
  return *observer;
}

std::optional<uint64_t> FindGeneration(const base::DictValue& event,
                                       std::string_view key) {
  if (std::optional<int> value = event.FindInt(key); value && *value > 0) {
    return static_cast<uint64_t>(*value);
  }
  const std::optional<double> value = event.FindDouble(key);
  if (!value || !std::isfinite(*value) || *value < 1.0 ||
      *value > 9'007'199'254'740'991.0 || std::floor(*value) != *value) {
    return std::nullopt;
  }
  return static_cast<uint64_t>(*value);
}

std::optional<workspace::PeekCommandTarget> ParsePeekCommandTarget(
    const base::DictValue& event,
    const std::string& source_viewport_id) {
  const std::optional<uint64_t> generation =
      FindGeneration(event, "generation");
  const std::string* profile_key = event.FindString("profile_key");
  const std::string* anchor_tab_id = event.FindString("anchor_tab_id");
  const std::string* peek_tab_id = event.FindString("peek_tab_id");
  const base::Uuid anchor =
      anchor_tab_id ? base::Uuid::ParseLowercase(*anchor_tab_id) : base::Uuid();
  const base::Uuid peek =
      peek_tab_id ? base::Uuid::ParseLowercase(*peek_tab_id) : base::Uuid();
  if (source_viewport_id.empty() || !generation || !profile_key ||
      profile_key->empty() || !anchor.is_valid() || !peek.is_valid() ||
      anchor == peek) {
    return std::nullopt;
  }
  return workspace::PeekCommandTarget{
      workspace::ViewportId(source_viewport_id),
      workspace::ProfileKey(*profile_key),
      workspace::TabId(anchor.AsLowercaseString()),
      *generation,
      workspace::TabId(peek.AsLowercaseString())};
}

void SetProfileCreationResultGpui(uintptr_t handle,
                                  uint64_t generation,
                                  const std::string* profile_key,
                                  const std::string* profile_name,
                                  const std::string* error) {
#if BUILDFLAG(IS_MAC)
  WindowSetProfileCreationResultGpuiMac(handle, generation, profile_key,
                                        profile_name, error);
#else
  static_cast<void>(handle);
  static_cast<void>(generation);
  static_cast<void>(profile_key);
  static_cast<void>(profile_name);
  static_cast<void>(error);
#endif
}

void OpenProfileCreationGpui(uintptr_t handle, const std::string& space_id) {
#if BUILDFLAG(IS_MAC)
  WindowOpenProfileCreationGpuiMac(handle, space_id);
#else
  static_cast<void>(handle);
  static_cast<void>(space_id);
#endif
}

}  // namespace

// Per-visible-window read-only projection of Chromium MediaSession state.
// Each tracked WebContents remains owned by its permanent kSpace or
// kFavoritesHost TabStripModel; this controller stores observers and a
// recency counter only, never a second tab catalog/order.
class TangentMediaController {
 public:
  explicit TangentMediaController(TangentBrowserView* owner) : owner_(owner) {}
  TangentMediaController(const TangentMediaController&) = delete;
  TangentMediaController& operator=(const TangentMediaController&) = delete;
  ~TangentMediaController() = default;

  void RefreshTabs();
  void Control(const std::string& profile_key,
               const std::string& tab_id,
               const std::string& control);

 private:
  class SessionObserver : public content::WebContentsObserver,
                          public media_session::mojom::MediaSessionObserver {
   public:
    SessionObserver(TangentMediaController* controller,
                    content::WebContents* contents)
        : content::WebContentsObserver(contents), controller_(controller) {
      tab_id_ = TangentTabId::GetOrCreate(contents).AsLowercaseString();
      profile_key_ = ProfileRuntimeKey(
          Profile::FromBrowserContext(contents->GetBrowserContext()));
      title_ = base::UTF16ToUTF8(contents->GetTitle());
      if (content::MediaSession* session =
              content::MediaSession::GetIfExists(contents)) {
        Bind(session);
      }
    }
    ~SessionObserver() override = default;

    void MediaSessionCreated(content::MediaSession* session) override {
      Bind(session);
    }
    void TitleWasSet(content::NavigationEntry*) override {
      if (web_contents()) {
        title_ = base::UTF16ToUTF8(web_contents()->GetTitle());
        controller_->Recompute();
      }
    }
    void WebContentsDestroyed() override {
      available_ = false;
      playing_ = false;
      receiver_.reset();
      Observe(nullptr);
      controller_->Recompute();
    }

    void MediaSessionInfoChanged(
        media_session::mojom::MediaSessionInfoPtr info) override {
      const bool was_playing = playing_;
      available_ =
          info && info->is_controllable &&
          info->state !=
              media_session::mojom::MediaSessionInfo::SessionState::kInactive;
      playing_ =
          available_ && info->playback_state ==
                            media_session::mojom::MediaPlaybackState::kPlaying;
      if (playing_ && (!was_playing || recency_ == 0)) {
        recency_ = ++controller_->next_recency_;
      }
      controller_->Recompute();
    }
    void MediaSessionMetadataChanged(
        const std::optional<media_session::MediaMetadata>& metadata) override {
      metadata_title_ = metadata ? base::UTF16ToUTF8(metadata->title) : "";
      controller_->Recompute();
    }
    void MediaSessionActionsChanged(
        const std::vector<media_session::mojom::MediaSessionAction>& actions)
        override {
      can_previous_ =
          std::ranges::find(
              actions,
              media_session::mojom::MediaSessionAction::kPreviousTrack) !=
          actions.end();
      can_next_ =
          std::ranges::find(
              actions, media_session::mojom::MediaSessionAction::kNextTrack) !=
          actions.end();
      controller_->Recompute();
    }
    void MediaSessionImagesChanged(
        const base::flat_map<media_session::mojom::MediaSessionImageType,
                             std::vector<media_session::MediaImage>>& images)
        override {
      const uint64_t request = ++artwork_request_;
      auto it =
          images.find(media_session::mojom::MediaSessionImageType::kArtwork);
      content::MediaSession* session =
          web_contents() ? content::MediaSession::GetIfExists(web_contents())
                         : nullptr;
      if (!session || it == images.end() || it->second.empty()) {
        artwork_png_.clear();
        controller_->Recompute();
        return;
      }
      session->GetMediaImageBitmap(
          it->second.front(), 0, 96,
          base::BindOnce(&SessionObserver::OnArtwork,
                         weak_factory_.GetWeakPtr(), request));
    }
    void MediaSessionPositionChanged(
        const std::optional<media_session::MediaPosition>&) override {}

    bool available() const { return available_ && recency_ > 0; }
    bool playing() const { return playing_; }
    bool can_previous() const { return can_previous_; }
    bool can_next() const { return can_next_; }
    uint64_t recency() const { return recency_; }
    const std::string& profile_key() const { return profile_key_; }
    const std::string& tab_id() const { return tab_id_; }
    std::string display_title() const {
      return metadata_title_.empty() ? title_ : metadata_title_;
    }
    content::MediaSession* session() const {
      return web_contents() ? content::MediaSession::GetIfExists(web_contents())
                            : nullptr;
    }
    std::vector<uint8_t> artwork_or_favicon() const {
      if (!artwork_png_.empty()) {
        return artwork_png_;
      }
      if (!web_contents()) {
        return {};
      }
      content::NavigationEntry* entry =
          web_contents()->GetController().GetVisibleEntry();
      if (!entry || !entry->GetFavicon().valid ||
          entry->GetFavicon().image.IsEmpty()) {
        return {};
      }
      scoped_refptr<base::RefCountedMemory> png =
          entry->GetFavicon().image.As1xPNGBytes();
      return png ? std::vector<uint8_t>(png->begin(), png->end())
                 : std::vector<uint8_t>();
    }

   private:
    void Bind(content::MediaSession* session) {
      receiver_.reset();
      session->AddObserver(receiver_.BindNewPipeAndPassRemote());
    }
    void OnArtwork(uint64_t request, const SkBitmap& bitmap) {
      if (request != artwork_request_) {
        return;
      }
      // The shared hostile-input seam rejects empty/pixel-less, non-N32, and
      // oversized bitmaps before gfx/Skia encoding can reach a CHECK.
      artwork_png_ =
          EncodeBitmapForIngest(bitmap, ImageIngestKind::kMediaArtwork);
      controller_->Recompute();
    }

    raw_ptr<TangentMediaController> controller_;
    mojo::Receiver<media_session::mojom::MediaSessionObserver> receiver_{this};
    std::string profile_key_;
    std::string tab_id_;
    std::string title_;
    std::string metadata_title_;
    std::vector<uint8_t> artwork_png_;
    bool available_ = false;
    bool playing_ = false;
    bool can_previous_ = false;
    bool can_next_ = false;
    uint64_t recency_ = 0;
    uint64_t artwork_request_ = 0;
    base::WeakPtrFactory<SessionObserver> weak_factory_{this};
  };

  void Recompute() {
    SessionObserver* latest = nullptr;
    for (const auto& [contents, observer] : observers_) {
      if (observer->available() &&
          (!latest || (observer->playing() && !latest->playing()) ||
           (observer->playing() == latest->playing() &&
            observer->recency() > latest->recency()))) {
        latest = observer.get();
      }
    }
#if BUILDFLAG(IS_MAC)
    if (!owner_->gpui_handle_) {
      return;
    }
    if (!latest) {
      WindowSetMediaGpuiMac(owner_->gpui_handle_, nullptr, "", "", false, false,
                            false, {});
      return;
    }
    const base::Uuid uuid = ParseTabUuid(latest->tab_id());
    if (!uuid.is_valid()) {
      return;
    }
    const std::array<uint8_t, 16> bytes = TangentTabId::ToBytes(uuid);
    WindowSetMediaGpuiMac(owner_->gpui_handle_, &bytes, latest->profile_key(),
                          latest->display_title(), latest->playing(),
                          latest->can_previous(), latest->can_next(),
                          latest->artwork_or_favicon());
#endif
  }

  raw_ptr<TangentBrowserView> owner_;
  std::map<raw_ptr<content::WebContents>, std::unique_ptr<SessionObserver>>
      observers_;
  uint64_t next_recency_ = 0;
};

void TangentMediaController::RefreshTabs() {
  std::set<content::WebContents*> live;
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    const InternalBrowserRole role =
        GetInternalBrowserRole(window->GetSessionID().id());
    if (role != InternalBrowserRole::kSpace &&
        role != InternalBrowserRole::kFavoritesHost) {
      continue;
    }
    Browser* browser = tangent::BrowserForInterface(window);
    TabStripModel* model = browser ? browser->tab_strip_model() : nullptr;
    if (!model) {
      continue;
    }
    for (int index = 0; index < model->count(); ++index) {
      content::WebContents* contents = model->GetWebContentsAt(index);
      if (!contents || contents->IsBeingDestroyed()) {
        continue;
      }
      live.insert(contents);
      if (!observers_.contains(contents)) {
        observers_.emplace(contents,
                           std::make_unique<SessionObserver>(this, contents));
      }
    }
  }
  std::erase_if(observers_, [&live](const auto& item) {
    return !live.contains(item.first.get());
  });
  Recompute();
}

void TangentMediaController::Control(const std::string& profile_key,
                                     const std::string& tab_id,
                                     const std::string& control) {
  for (const auto& [contents, observer] : observers_) {
    if (observer->profile_key() != profile_key ||
        observer->tab_id() != tab_id) {
      continue;
    }
    content::MediaSession* session = observer->session();
    if (!session) {
      return;
    }
    if (control == "play") {
      session->Resume(content::MediaSession::SuspendType::kUI);
    } else if (control == "pause") {
      session->Suspend(content::MediaSession::SuspendType::kUI);
    } else if (control == "previous" && observer->can_previous()) {
      session->PreviousTrack();
    } else if (control == "next" && observer->can_next()) {
      session->NextTrack();
    }
    return;
  }
}

// Positions web-modal dialogs and native sheets against the GPUI content
// bounds. BrowserView's implementation static_casts the layout manager to
// BrowserViewLayout, which our custom layout is not.
class TangentBrowserView::ModalDialogHost
    : public web_modal::WebContentsModalDialogHost {
 public:
  explicit ModalDialogHost(TangentBrowserView* view) : view_(view) {}
  ~ModalDialogHost() override {
    for (web_modal::ModalDialogHostObserver& observer : observers_) {
      observer.OnHostDestroying();
    }
  }

  gfx::NativeView GetHostView() const override {
    return view_->GetWidget()->GetNativeView();
  }
  gfx::Point GetDialogPosition(const gfx::Size& size) override {
    const gfx::Rect& content = view_->GetGpuiContentBounds();
    int x = content.x() + std::max(0, (content.width() - size.width()) / 2);
    return gfx::Point(x, content.y());
  }
  gfx::Size GetMaximumDialogSize() override {
    return view_->GetGpuiContentBounds().size();
  }
  void AddObserver(web_modal::ModalDialogHostObserver* observer) override {
    observers_.AddObserver(observer);
  }
  void RemoveObserver(web_modal::ModalDialogHostObserver* observer) override {
    observers_.RemoveObserver(observer);
  }

 private:
  raw_ptr<TangentBrowserView> view_;
  base::ObserverList<web_modal::ModalDialogHostObserver> observers_;
};

class TangentBrowserView::DisplayedLoadingObserver
    : public content::WebContentsObserver {
 public:
  explicit DisplayedLoadingObserver(TangentBrowserView* view) : view_(view) {}

  void ObserveDisplayedContents(content::WebContents* contents) {
    Observe(contents);
  }

  // Where a Peek grows from.
  //
  // A Peek opens out of the link the user clicked, so the browser has to know
  // where the click landed -- and the navigation gateway cannot answer that: a
  // throttle sees a URL and a disposition, never a cursor. This is the one
  // callback in the browser process that carries the position, and it is
  // already attached to exactly the contents a Peek can be anchored to.
  void DidGetUserInteraction(const blink::WebInputEvent& event) override {
    RecordPeekClickOrigin(web_contents(), event);
  }

  // Reload classification is reported FROM HERE, because this is the only
  // callback that knows it.
  //
  // It used to be latched here into a bool and read back in DidStartLoading,
  // which silently never fired: content orders these the other way round.
  // `FrameTreeNode::TakeNavigationRequest` calls `DidStartLoading` at the
  // moment the NavigationRequest is stored, and `DidStartNavigation` is only
  // dispatched later, from `NavigationRequest::StartNavigation`. So the latch
  // was always read before it was written, every reload arrived tagged
  // is_reload=false, and the reload glyph sat as a plain stop-X for the whole
  // load instead of taking its turn.
  //
  // No cross-callback state survives this: whichever order content chooses in
  // some future revision, the reload epoch is emitted exactly once, by the
  // callback holding the fact.
  void DidStartNavigation(
      content::NavigationHandle* navigation_handle) override {
    if (!navigation_handle->IsInPrimaryMainFrame() ||
        navigation_handle->GetReloadType() == content::ReloadType::NONE) {
      return;
    }
    view_->OnDisplayedLoadingChanged(/*loading=*/true, /*is_reload=*/true);
  }

  void DidStartLoading() override {
    view_->OnDisplayedLoadingChanged(/*loading=*/true, /*is_reload=*/false);
  }

  void DidStopLoading() override {
    view_->OnDisplayedLoadingChanged(false, false);
  }

  void WebContentsDestroyed() override {
    ObserveDisplayedContents(nullptr);
    view_->OnDisplayedLoadingChanged(false, false);
  }

 private:
  raw_ptr<TangentBrowserView> view_;
};

// A page's security level can change with no navigation (a secure page that
// later runs insecure content), and content reports that only to observers
// of that one WebContents. The bar names two pages, the window's own and the
// Peek's, so each has an observer, re-pointed by the projection that pushes
// it. It reports nothing itself: a change re-runs the coalesced projection,
// which reads the level fresh beside the URL.
class TangentBrowserView::PageSecurityObserver
    : public content::WebContentsObserver {
 public:
  void Watch(content::WebContents* contents) {
    if (web_contents() != contents) {
      Observe(contents);
    }
  }

  void DidChangeVisibleSecurityState() override {
    ScheduleAllWindowProjectionFanout(/*tabs_dirty=*/true,
                                      /*saved_dirty=*/false,
                                      /*peeks_dirty=*/true);
  }

  void WebContentsDestroyed() override { Observe(nullptr); }
};

BEGIN_METADATA(TangentBrowserView)
END_METADATA

TangentBrowserView::TangentBrowserView(BrowserWindowInterface* browser)
    : BrowserView(browser),
      headless_home_browser_(
          IsInternalBrowserWindowId(browser->GetSessionID().id())) {
  // BrowserView's constructor has already registered this object as the sole
  // Tangent projection observer of `browser`'s own TabStripModel. That is true
  // for kSpace and kFavoritesHost too: the macOS window factory gives every
  // non-Guest normal Browser a TangentBrowserView, and AddedToWidget calls the
  // base implementation before returning early for an internal host. Keep
  // cross-host observation out of visible viewports; one host event enters the
  // coalesced process fan-out through its owning view exactly once.
  VLOG(1) << "TangentBrowserView: creating (extends BrowserView)";
  GlobalProfileProjectionObserver().EnsureObserving();
  UiThreadWatch::InstallIfEnabled();
}

TangentBrowserView::~TangentBrowserView() {
  frame_timer_.Stop();
#if BUILDFLAG(IS_MAC)
  vsync_callback_.reset();
  display_link_.reset();
#endif
  // Cancel every pending weak callback (selection/refresh completions,
  // deferred syncs) before the workspace service retires this viewport:
  // UnregisterViewport fails a pending selection synchronously, and its
  // completion must not run projections on a half-destroyed view.
  weak_factory_.InvalidateWeakPtrs();
  displayed_loading_observer_.reset();
  window_page_security_observer_.reset();
  peek_page_security_observer_.reset();
  if (devtools_dock_presenter_) {
    TangentDevToolsDockCoordinator::GetInstance()->DetachViewport(this);
    devtools_dock_presenter_.reset();
  }
  if (!viewport_id_.empty()) {
    // Retire this viewport's logical extension window deterministically: the
    // removal events derive from the last emitted projection, so this does
    // not depend on mid-teardown derivability.
    TangentExtensionApi::UnmountViewport(viewport_id_);
    // The workspace gateway goes first while the ordinary panes and Peek
    // presenters still exist. It captures and verifies every overlay park
    // receipt before the view can destroy the native parents.
    TangentWorkspaceService::GetInstance()->UnregisterViewport(viewport_id_);
    DisplayContextRegistry::GetInstance()->UnregisterViewport(
        BrowserForInterface(browser()));
  }
  TangentWorkspaceService::GetInstance()->ForgetRestoredViewportSpace(
      browser()->GetSessionID());
  ForgetViewportSessionSpace(browser()->GetSessionID());
  if (transplant_controller_) {
    transplant_controller_->Detach();
  }
  // The remaining per-window ScopedObservation members (toolbar actions and
  // zoom) and the per-feature controllers' observations remove themselves
  // when the members are destroyed after this body runs. Saved projection
  // sources are process-owned and follow bridge lifetime independently.
#if BUILDFLAG(IS_MAC)
  if (gpui_handle_) {
    DestroyGpuiBridgeMac(gpui_handle_);
    gpui_handle_ = 0;
  }
#endif
  // ~BrowserView (runs next) destroys the layout via SetLayoutManager(nullptr)
  // and the child views via RemoveAllChildViews(). Drop our raw_ptr aliases now
  // so they do not dangle across those frees (dangling-raw_ptr detector).
  tangent_layout_ = nullptr;
  gpui_host_ = nullptr;
  chrome_pane_ = nullptr;
  page_pane_ = nullptr;
  extension_popup_anchor_ = nullptr;
  peek_scrim_ = nullptr;
}

void TangentBrowserView::Layout(PassKey key) {
  TRACE_EVENT0("ui", "TangentBrowserView::Layout");
  // Bypass BrowserView's layout, which assumes its toolbar/tabstrip geometry;
  // our TangentBrowserViewLayout positions everything instead.
  LayoutSuperclass<views::View>(this);
  // Post-layout is the single point where the captured pane's bounds are
  // settled; re-pin the live capture buffer so a window/sidebar resize while
  // an overlay popup is open cannot letterbox the page.
  if (content_frame_capturer_ && content_frame_capturer_->IsCapturing()) {
    content_frame_capturer_->UpdateCaptureSize(EffectiveActiveWebContents());
  }
}

void TangentBrowserView::AddedToWidget() {
  const base::TimeTicks added_started = base::TimeTicks::Now();
  BrowserView::AddedToWidget();
  VLOG(1) << "tangent-diag: BrowserView::AddedToWidget took "
          << (base::TimeTicks::Now() - added_started).InMillisecondsF()
          << "ms (headless_home=" << headless_home_browser_ << ")";

  // Tangent's chrome bring-up (GPUI boot below, and the posted
  // FinishStartupInitialization) creates additional service-owned Browsers via
  // Browser::Create (space hosts / presenters). Chromium's ownership model
  // makes that ILLEGAL in a unit-test process: browser unittests construct
  // caller-owned Browsers via Browser::DeprecatedCreateOwnedForTesting, and
  // BrowserManagerService CHECK-fails if a service-owned Browser is ever added
  // while caller-owned ones exist (the two registration worlds are mutually
  // exclusive; see BrowserManagerService::AddBrowser /
  // AddBrowserForTesting). Chromium exposes no per-Browser "created for
  // testing" marker — both creation paths produce byte-identical Browsers and
  // the registration difference is private service state — so gate on the
  // process-wide test marker that guards DeprecatedCreateOwnedForTesting
  // itself: base::test::AllowCheckIsTestForTesting() is called by every test
  // suite and must never be called in production, which makes this branch a
  // guaranteed production no-op. Real windows always take the bring-up path.
  if (base::internal::get_is_test_impl()) {
    // Assert (via the canonical macro) that this early-out is truly test-only.
    CHECK_IS_TEST();
    return;
  }

  // Internal space-host Browsers need a realized BrowserView and
  // ContentsWebView but never own GPUI chrome, feature controllers, or a
  // physical viewport.
  // Their creation-time role was registered before this window was built, so
  // suppressing the bridge here also removes the old create-then-destroy race.
  if (headless_home_browser_) {
    return;
  }

  InitializeWorkspaceViewport();
}

void TangentBrowserView::InitializeWorkspaceViewportForTesting() {
  CHECK_IS_TEST();
  CHECK(base::internal::get_is_test_impl());
  CHECK(!headless_home_browser_);
  CHECK(viewport_id_.empty());
  CHECK(GetWidget());
  InitializeWorkspaceViewport(/*allow_missing_gpui_for_testing=*/true);
}

void TangentBrowserView::CopyTabContextLinkForTesting(
    workspace::TabTarget target) {
  menu_target_tab_ = std::move(target);
  ExecuteCommand(kTabMenuCopyLink, /*event_flags=*/0);
}

void TangentBrowserView::CloseTabContextTargetForTesting(
    workspace::TabTarget target) {
  menu_target_tab_ = std::move(target);
  ExecuteCommand(kTabMenuClose, /*event_flags=*/0);
}

std::u16string TangentBrowserView::CustomTabTitleForTesting(
    workspace::TabTarget target) {
  const auto it = TabCustomTitles().find(ProfileScopedProjectionKey(
      target.profile_key.value(), target.tab_id.value()));
  return it == TabCustomTitles().end() ? std::u16string() : it->second;
}

void TangentBrowserView::BeginSavedFolderRenameForTesting(
    workspace::SavedTarget target) {
  menu_target_saved_ = std::move(target);
  ExecuteCommand(kSavedMenuRename, /*event_flags=*/0);
}

void TangentBrowserView::BeginSavedTabRenameForTesting(
    workspace::SavedTarget target) {
  menu_target_saved_ = std::move(target);
  ExecuteCommand(kSavedMenuRename, /*event_flags=*/0);
}

void TangentBrowserView::BeginSavedFolderIconPickerForTesting(
    workspace::SavedTarget target) {
  menu_target_saved_ = std::move(target);
  ExecuteCommand(kSavedFolderMenuSetIcon, /*event_flags=*/0);
}

void TangentBrowserView::InitializeWorkspaceViewport(
    bool allow_missing_gpui_for_testing) {
  // Prepare only removable host views before asking the foreign GPUI bridge
  // to create its window. Registration, layout, and transparency commit only
  // after that effect returns a live handle.
  gpui_host_ = AddChildViewAt(std::make_unique<views::View>(), 0);
  // While the palette is open, focus moves here so key events route through
  // the views tree (and OnKeyEvent forwards them to GPUI) instead of going
  // straight to the renderer as first responder.
  gpui_host_->SetFocusBehavior(FocusBehavior::ALWAYS);
  // Keep gpui_host_ out of mouse hit-testing: it spans the whole window, so
  // GetEventHandlerForPoint targets it for every mouse move over the frame
  // regions — and RootView delivers kMouseMoved by direct OnMouseMoved() call
  // on the target with NO parent bubbling, so this view's overrides would never
  // see moves and GPUI hover would never update. With hit-testing off, moves
  // and clicks over the frame target this view directly (clicks bubble here
  // either way). Keyboard focus behavior is unaffected by this flag.
  gpui_host_->SetCanProcessEventsWithinSubtree(false);

  // Right after gpui_host_, so the chrome comes first among this view's
  // accessibility children.
  chrome_pane_ = AddChildViewAt(
      std::make_unique<TangentChromePane>(base::BindRepeating(
          &TangentBrowserView::OnChromeKeyboard, base::Unretained(this))),
      1);
  page_pane_ = AddChildView(
      std::make_unique<TangentPagePane>(base::BindRepeating(
          &TangentBrowserView::FocusDisplayedPage, base::Unretained(this))));

  extension_popup_anchor_ = AddChildView(std::make_unique<views::View>());
  extension_popup_anchor_->SetCanProcessEventsWithinSubtree(false);

  const bool gpui_created = InitGpuiBridge();
  if (!gpui_created && !allow_missing_gpui_for_testing) {
    LOG(ERROR) << "tangent-diag: GPUI viewport initialization failed; "
                  "rolling back to stock BrowserView";
    RemoveChildViewT(extension_popup_anchor_.get());
    extension_popup_anchor_ = nullptr;
    RemoveChildViewT(page_pane_.get());
    page_pane_ = nullptr;
    RemoveChildViewT(chrome_pane_.get());
    chrome_pane_ = nullptr;
    RemoveChildViewT(gpui_host_.get());
    gpui_host_ = nullptr;
    return;
  }
  if (!gpui_created) {
    CHECK_IS_TEST();
  }
#if BUILDFLAG(IS_MAC)
  chrome_pane_->SetAccessible(
      AttachGpuiAccessibilityMac(gpui_handle_, GetNativeViewAccessible()));
#endif
  // F6 and Shift+F6 cycle panes, as on every other desktop platform;
  // Chromium's macOS table has only Cmd+Opt+Down and Cmd+Opt+Up.
  if (views::FocusManager* focus_manager = GetFocusManager()) {
    for (const int modifiers : {ui::EF_NONE, ui::EF_SHIFT_DOWN}) {
      focus_manager->RegisterAccelerator(
          ui::Accelerator(ui::VKEY_F6, modifiers),
          ui::AcceleratorManager::kNormalPriority, this);
    }
  }

  viewport_id_ =
      DisplayContextRegistry::GetInstance()->RegisterViewport(
          BrowserForInterface(browser()));
  TangentWorkspaceService::GetInstance()->RegisterViewport(viewport_id_);

  // Hidden Chrome UI views must not capture keyboard focus; GPUI (via
  // forwarded events) and the web contents own input.
  if (toolbar()) {
    toolbar()->SetFocusBehavior(FocusBehavior::NEVER);
  }
  if (top_container()) {
    top_container()->SetFocusBehavior(FocusBehavior::NEVER);
  }

  InstallCustomLayoutManager();

  // The GPUI NSView sits BELOW Chrome's compositor NSView, so everything the
  // compositor paints outside the web-content rect must be transparent for the
  // frame to show through. Browser windows init opaque; flip the pieces that
  // WindowOpacity::kTranslucent would have set (the NSWindow itself is made
  // non-opaque in InitGpuiBridgeMac).
  if (ui::Compositor* compositor = GetWidget()->GetCompositor()) {
    compositor->SetBackgroundColor(SK_ColorTRANSPARENT);
  }
  if (ui::Layer* root_layer = GetWidget()->GetLayer()) {
    root_layer->SetFillsBoundsOpaquely(false);
  }
  SetBackground(nullptr);
  if (views::View* root_view = GetWidget()->GetRootView()) {
    root_view->SetBackground(nullptr);
  }
  if (views::NonClientView* non_client_view = GetWidget()->non_client_view()) {
    non_client_view->SetBackground(nullptr);
    if (views::View* frame_view = non_client_view->frame_view()) {
      frame_view->SetBackground(nullptr);
    }
  }

  // Default content bounds until GPUI reports real ones.
  gfx::Rect window_bounds = GetWidget()->GetWindowBoundsInScreen();
  constexpr int kSidebarWidth = 200;
  constexpr int kUrlBarHeight = 28;
  constexpr int kEdgePadding = 6;
  gpui_content_bounds_ =
      gfx::Rect(kSidebarWidth, kUrlBarHeight,
                window_bounds.width() - kSidebarWidth - kEdgePadding,
                window_bounds.height() - kUrlBarHeight - kEdgePadding);

  // Create the view-transplant controller (adds its NativeViewHost as a child
  // of this view; the layout positions it at the island rect).
  transplant_controller_ = std::make_unique<TransplantController>(this);
  // Created after the ordinary pane hosts so its native WebContents is above
  // the anchor pane, and before GPUI/devtools overlay surfaces.
  // Dock endpoints are created after the transplant hosts so their sibling
  // order can mirror Chromium's inspected/devtools container stacking.
  devtools_dock_presenter_ =
      std::make_unique<TangentDevToolsDockPresenter>(this);
  // The native Peek scrim: a solid-colour layer above the island content
  // (anchor page, panes, dock). Created after every island content endpoint
  // exists; EnsureIslandLayerOrder keeps it ordered above them from here on.
  // The Peek PAGE is not in this tree at all: it is a native layer above the
  // GPUI overlay (PeekNativeLayer, peek.md).
  peek_scrim_ = AddChildView(std::make_unique<TangentPeekScrimView>());
  EnsureIslandLayerOrder();

  // BrowserView::AddedToWidget runs before BrowserWindowFeatures finishes
  // InitPostWindowConstruction and before StartupBrowserCreator completes its
  // synchronous restore. Creating internal Browsers or rebinding extension
  // accelerators here re-enters a half-built BrowserActions tree; resolving a
  // space here also observes the pre-restore empty TabStrip. Finish on the next
  // UI task, after both Chromium phases have committed.
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE,
      base::BindOnce(&TangentBrowserView::FinishStartupInitialization,
                     weak_factory_.GetWeakPtr()));
}

void TangentBrowserView::FinishStartupInitialization() {
  if (startup_initialization_finished_ || headless_home_browser_ ||
      !gpui_handle_ || viewport_id_.empty() || !transplant_controller_) {
    return;
  }

  if (browser()->GetProfile()->IsOffTheRecord()) {
    startup_initialization_finished_ = true;
    TangentWorkspaceService::GetInstance()->OpenEphemeralViewport(
        viewport_id_, BrowserForInterface(browser()),
        base::BindOnce(
            [](base::WeakPtr<TangentBrowserView> view,
               workspace::Status status) {
              if (!view) {
                return;
              }
              if (status != workspace::Status::kOk) {
                LOG(ERROR) << "failed to seal incognito viewport: "
                           << static_cast<int>(status);
                if (!view->browser()->IsDeleteScheduled()) {
                  view->browser()->GetWindow()->Close();
                }
                return;
              }
              view->RebindExtensionActionsToDisplayedProfile();
              view->SyncSpaceWindowStateToGpui();
              view->SyncTabsToGpui();
              view->SyncPeeksToGpui();
              view->UpdateSpaceEmptyState();
              view->InvalidateLayout();
            },
            weak_factory_.GetWeakPtr()));
    return;
  }

  // The one-visible-viewport reduction below is a STARTUP policy: it collapses
  // the shells that Chromium's startup/session-restore machinery materializes
  // into exactly one visible viewport. It must never run for a window the user
  // creates at runtime (Cmd+N / File > New Window / dock reopen / tab
  // drag-out): those arrive with CreationSource::kUnknown, and running the
  // reduction here made every Cmd+N window hide-then-close itself one task
  // after Show() because the pre-existing viewport won PreferredRestored-
  // Viewport — "New Window does nothing". Startup-created windows keep the full
  // reduction: restored shells self-cull against the winner, and the winner
  // closes any stragglers.
  using CreationSource = BrowserInitState::CreationSource;
  const CreationSource creation_source =
      BrowserInitState::From(browser())->creation_source();
  const bool startup_created_window =
      creation_source == CreationSource::kSessionRestore ||
      creation_source == CreationSource::kStartupCreator ||
      creation_source == CreationSource::kLastAndUrlsStartupPref;
  VLOG(1) << "Tangent: FinishStartupInitialization viewport=" << viewport_id_
          << " creation_source=" << static_cast<int>(creation_source)
          << " startup_created=" << startup_created_window;

  // Relaunch restores every window, each on its own space (docs/tab-model.md,
  // "Persistence and restore"). A shell restored from a tagged session record
  // always survives, and an untagged shell survives only when no tagged shell
  // was restored and it wins the one-visible-viewport rule.
  std::vector<TangentBrowserView*> restored_views =
      RestoredViewportViews(browser()->GetProfile());
  const bool this_restored_with_space = IsSessionRestoredViewport(this);
  const bool any_restored_with_space =
      std::ranges::any_of(restored_views, &IsSessionRestoredViewport);
  TangentBrowserView* preferred = nullptr;
  if (startup_created_window && !this_restored_with_space) {
    preferred = any_restored_with_space
                    ? *std::ranges::find_if(restored_views,
                                            &IsSessionRestoredViewport)
                    : PreferredRestoredViewport(restored_views);
  }
  if (preferred && preferred != this) {
    VLOG(1) << "Tangent: startup reduction culls viewport=" << viewport_id_
            << " (preferred viewport survives)";
    // Never expose a shell that cannot win the one-visible-viewport startup
    // reduction. Do not rely on the preferred view to discover this loser:
    // Chromium can restore another window after the winner's posted startup
    // task has already enumerated the process. Hide immediately, then close
    // this native window ourselves. Old persisted shell state is disposable:
    // the authoritative restore reconstructs tabs directly in permanent space
    // hosts, never in viewport shells.
    if (GetWidget()) {
      GetWidget()->Hide();
    }
    startup_initialization_finished_ = true;
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(
                       [](base::WeakPtr<TangentBrowserView> view) {
                         if (!view || view->headless_home_browser_ ||
                             view->browser()->IsDeleteScheduled()) {
                           return;
                         }
                         view->browser()->GetWindow()->Close();
                       },
                       weak_factory_.GetWeakPtr()));
    return;
  }

  // Chromium session restore has already materialized this profile's hidden
  // space hosts (tagged windows, adopted through AdoptRestoredSpaceHost)
  // before this posted task runs; nothing to restore here.

  // Reduce every other untagged restored shell around the survivors.
  // Shell-owned tabs are legacy state and are not preserved. Runtime windows
  // (kUnknown) reduce nothing — a user's Cmd+N must never close the window it
  // was invoked from.
  if (startup_created_window) {
    for (TangentBrowserView* restored_view : restored_views) {
      BrowserWindowInterface* restored_browser = restored_view->browser();
      if (restored_view != this && restored_browser &&
          !IsSessionRestoredViewport(restored_view) &&
          !restored_browser->IsDeleteScheduled()) {
        restored_browser->GetWindow()->Close();
      }
    }
  }

  startup_initialization_finished_ = true;

  // Profile-bound BrowserWindowFeatures are now initialized, so the first
  // rebind is safe. The workspace projection sink performs another
  // idempotent rebind after the first selection commits.
  RebindExtensionActionsToDisplayedProfile();

  SyncGlobalSpacesToGpui();
  SyncSpaceWindowStateToGpui();
  SyncProfilesToGpui();
  SyncTabsToGpui();
  SyncPeeksToGpui();
  SyncSavedTabsToGpui();
  UpdateSpaceEmptyState();
  SurfaceCatalogAuthorityFailureIfNeeded();

  // Startup rides the same selection pipeline as a user click, but through
  // the YIELDING entry: the window's own restored session SpaceId when it
  // still names a durable space, else the persisted catalog default, read
  // ONCE here; it fills an untouched viewport only and never stomps a
  // selection the user already made. From the first commit on, the workspace
  // service's presentation map is the only runtime authority.
  const std::string startup_default_space_id = StartupDefaultSpaceId();
  if (!startup_default_space_id.empty()) {
    HandleSpaceSelected(startup_default_space_id, /*startup_default=*/true);
  }
  InvalidateLayout();
}

void TangentBrowserView::SurfaceCatalogAuthorityFailureIfNeeded() {
  if (catalog_authority_failure_surfaced_ || !GetWidget() ||
      !TangentWorkspaceService::GetInstance()
           ->catalog_authority_unestablished()) {
    return;
  }
  catalog_authority_failure_surfaced_ = true;
  chrome::ShowWarningMessageBoxAsync(
      GetWidget()->GetNativeWindow(), u"Saved Spaces are unavailable",
      u"Tangent couldn’t establish the saved Spaces catalog. It has not "
      u"changed TangentSpaces.json and will not create or save Spaces in "
      u"this session.\n\nQuit Tangent. To preserve the catalog for diagnosis, "
      u"report TANGENT-CATALOG-UNREADABLE. To start over, delete "
      u"TangentSpaces.json before relaunching.");
}

std::string TangentBrowserView::StartupDefaultSpaceId() {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const std::optional<std::string> restored =
      service->RestoredViewportSpace(browser()->GetSessionID());
  if (restored && !restored->empty()) {
    const std::optional<workspace::SpaceRecord> space =
        service->FindSpace(*restored);
    if (space && !space->ephemeral_owner) {
      return *restored;
    }
  }
  return service->InitialSpaceId();
}

void TangentBrowserView::OnMouseEvent(ui::MouseEvent* event) {
#if BUILDFLAG(IS_MAC)
  // Events that reach TangentBrowserView itself (not a child view) are over
  // the GPUI frame regions — sidebar, URL bar, edges — because the content
  // area is covered by contents_container children and Chrome's own UI views
  // are hidden. Forward them to GPUI. Content-region events are also
  // forwarded when GPUI owns that region: ghost mode (the bring-back button)
  // and sidebar-resize drags (the pointer crosses web content mid-drag).
  // kMouseExited is always forwarded so GPUI clears hover state when the
  // pointer moves from the frame into the content island.
  const ui::EventType type = event->type();
  // A MouseWheelEvent whose timestamp matches the last GPUI-forwarded (but
  // unconsumed) ui::ScrollEvent is Widget's unhandled-kScroll fallback
  // replaying the SAME physical scroll — OnScrollEvent already delivered it
  // with its gesture phase; forwarding again would double every delta. Skip
  // the GPUI branch, keep the BrowserView routing below.
  const bool gpui_scroll_replay =
      type == ui::EventType::kMousewheel && !event->time_stamp().is_null() &&
      event->time_stamp() == gpui_forwarded_scroll_time_;
  if (gpui_handle_ && !gpui_scroll_replay &&
      (gpui_mouse_captured_ || ghost_active_ || sidebar_resizing_ ||
       gpui_transient_ui_open_ ||
       // Palette open: the GPUI overlay owns the WHOLE window (it floats
       // clickable rows — favorites/saved/commands/archived — over the island),
       // so forward island-region events too. Real clicks already route here
       // via the AppKit mouse-intercept; this also lets the synthetic test
       // harness (which calls OnMouseEvent directly, bypassing AppKit) reach
       // those rows.
       gpui_wants_keys_ || type == ui::EventType::kMouseExited ||
       // Peek chrome (scrim, bar, margin controls) is GPUI paint INSIDE the
       // island; without this term those events stop at the content-bounds
       // guard below and every Peek control is dead.
       PeekChromeClaimsPoint(event->location()) ||
       !gpui_content_bounds_.Contains(event->location()))) {
    const bool consumed = ForwardMouseEventGpuiMac(gpui_handle_, *event);
    if (type == ui::EventType::kMousePressed) {
      // Capture: RootView only routes the release to the view that HANDLED
      // the press (mouse_pressed_handler_), so the press must be marked
      // handled unconditionally — Chrome's own UI under the frame regions is
      // hidden, nothing else wants it. From here until the release, every
      // event forwards to GPUI regardless of location so drags track across
      // the web-content island and drops always fire.
      gpui_mouse_captured_ = true;
      event->SetHandled();
      return;
    }
    if (type == ui::EventType::kMouseReleased) {
      gpui_mouse_captured_ = false;
      event->SetHandled();
      return;
    }
    if (consumed) {
      event->SetHandled();
      return;
    }
    gpui_pointer_in_frame_ = true;
  } else if (type == ui::EventType::kMouseMoved && gpui_pointer_in_frame_ &&
             gpui_handle_) {
    // The pointer crossed from the GPUI frame INTO the content island. Real
    // hardware gets an AppKit tracking-area exit for this; a synthetic move
    // (test harness) does not — GPUI hover state (downloads sheet, row
    // hovers) would starve open forever. Synthesize the exited transition.
    gpui_pointer_in_frame_ = false;
    ui::MouseEvent exited(ui::EventType::kMouseExited, event->location(),
                          event->location(), base::TimeTicks::Now(), 0, 0);
    ForwardMouseEventGpuiMac(gpui_handle_, exited);
  }
#endif
  BrowserView::OnMouseEvent(event);
}

void TangentBrowserView::OnMouseMoved(const ui::MouseEvent& event) {
#if BUILDFLAG(IS_MAC)
  // RootView calls OnMouseMoved directly on the deepest view at the cursor
  // (ui/views/widget/root_view.cc, HandleMouseEnteredOrMoved — no bubbling):
  // with gpui_host_ excluded from hit-testing, this view IS that target over
  // the frame regions, so GPUI hover gets mouse moves here.
  if (gpui_handle_ &&
      (ghost_active_ || sidebar_resizing_ || gpui_transient_ui_open_ ||
       !gpui_content_bounds_.Contains(event.location()))) {
    ForwardMouseEventGpuiMac(gpui_handle_, event);
    return;
  }
#endif
  BrowserView::OnMouseMoved(event);
}

#if BUILDFLAG(IS_MAC)
namespace {

// FFI scroll kind (kGpuiScrollKind*, tangent_browser_view_mac.h) for a
// ui::ScrollEvent. A system momentum (fling) tick is momentum regardless of
// any phase; otherwise the explicit scroll phase decides.
//
// macOS wrinkle: ui::ScrollEvent never populates scroll_event_phase_ from
// native events (ui/events/event.cc, the ScrollEvent(PlatformEvent) TODO) —
// the gesture phase arrives FOLDED into momentum_phase instead
// (ui/events/cocoa/events_mac.mm, GetScrollOffsets):
//   MAY_BEGIN        fingers down (NSEventPhaseBegan / MayBegin)
//   NONE             fingers-down update (NSEventPhaseChanged)
//   INERTIAL_UPDATE  momentum tick
//   END              gesture OR momentum-stream end (zero offsets) — but
//                    ALSO a phaseless standalone mouse-wheel tick, which
//                    carries its scroll delta; the offsets disambiguate.
// The kNone arm below decodes that folding; the scroll_event_phase() arms
// cover any future path that populates the real phase.
uint32_t GpuiScrollKindForEvent(const ui::ScrollEvent& event) {
  if (event.momentum_phase() == ui::EventMomentumPhase::INERTIAL_UPDATE) {
    return kGpuiScrollKindMomentum;
  }
  switch (event.scroll_event_phase()) {
    case ui::ScrollEventPhase::kBegan:
      return kGpuiScrollKindBegan;
    case ui::ScrollEventPhase::kUpdate:
      return kGpuiScrollKindUpdate;
    case ui::ScrollEventPhase::kEnd:
      return kGpuiScrollKindEnded;
    case ui::ScrollEventPhase::kNone:
      break;
  }
  switch (event.momentum_phase()) {
    case ui::EventMomentumPhase::BEGAN:
    case ui::EventMomentumPhase::MAY_BEGIN:
      return kGpuiScrollKindBegan;
    case ui::EventMomentumPhase::END:
    case ui::EventMomentumPhase::BLOCKED:
      return (event.x_offset() != 0.f || event.y_offset() != 0.f)
                 ? kGpuiScrollKindUpdate
                 : kGpuiScrollKindEnded;
    case ui::EventMomentumPhase::NONE:
    case ui::EventMomentumPhase::INERTIAL_UPDATE:  // handled above
      break;
  }
  return kGpuiScrollKindUpdate;
}

}  // namespace
#endif

void TangentBrowserView::OnScrollEvent(ui::ScrollEvent* event) {
#if BUILDFLAG(IS_MAC)
  // Trackpad scrolls arrive here as ui::ScrollEvent (kScroll) carrying the
  // NSEvent gesture/momentum phase. Nothing in the views tree handled them
  // before, so Widget's fallback converted every one to a phaseless
  // MouseWheelEvent (dropping began/ended/momentum) that OnMouseEvent
  // forwarded as a plain kind-3 scroll — GPUI could not tell fingers-down
  // updates from momentum ticks from gesture ends. Forward from HERE with
  // the phase encoded in the FFI mouse-kind. Same region/flag gate as
  // OnMouseEvent's forwarding condition.
  if (gpui_handle_ && event->type() == ui::EventType::kScroll &&
      (gpui_mouse_captured_ || ghost_active_ || sidebar_resizing_ ||
       gpui_transient_ui_open_ || gpui_wants_keys_ ||
       !gpui_content_bounds_.Contains(event->location()))) {
    const bool consumed = ForwardScrollEventGpuiMac(
        gpui_handle_, GpuiScrollKindForEvent(*event), event->location().x(),
        event->location().y(), event->x_offset(), event->y_offset(),
        event->flags());
    if (consumed) {
      // Stop Widget::OnScrollEvent's unhandled-kScroll → MouseWheelEvent
      // fallback from re-delivering this scroll as a phaseless kind-3.
      event->SetHandled();
      return;
    }
    // Not consumed: fall through so the event keeps its normal routing
    // (over-content scrolls must still reach the renderer), but remember its
    // timestamp so OnMouseEvent skips the GPUI re-forward when the Widget
    // fallback replays this same scroll as a MouseWheelEvent.
    gpui_forwarded_scroll_time_ = event->time_stamp();
  }
#endif
  BrowserView::OnScrollEvent(event);
}

ui::Cursor TangentBrowserView::GetCursor(const ui::MouseEvent& event) {
#if BUILDFLAG(IS_MAC)
  // RootView re-asserts the views-side cursor after every mouse move, which
  // stomps whatever GPUI set natively; answer for the sidebar-resize handle
  // (±6px around the content island's left edge, below the URL bar) and
  // while a drag is live so the cursor holds over web content. The island
  // side of the zone never reaches the views tree, so the host NSView's
  // cursor rect (SetSidebarResizeZoneGpuiMac) answers there; this covers the
  // chrome side and the live-drag hold.
  const int handle_x = gpui_content_bounds_.x();
  int dx = event.location().x() - handle_x;
  if (dx < 0) {
    dx = -dx;
  }
  if (sidebar_resizing_ || (handle_x > 0 && dx <= 6 &&
                            event.location().y() >= gpui_content_bounds_.y())) {
    return ui::Cursor(ui::mojom::CursorType::kColumnResize);
  }
#endif
  return BrowserView::GetCursor(event);
}

void TangentBrowserView::OnKeyEvent(ui::KeyEvent* event) {
#if BUILDFLAG(IS_MAC)
  // While a GPUI text surface (modal palette or Landing's inline new-tab
  // field) is focused it owns the keyboard; so does the chrome while its
  // pane holds views focus.
  if (gpui_handle_ &&
      (gpui_wants_keys_ || (chrome_pane_ && chrome_pane_->HasFocus()))) {
    if (ForwardKeyEventGpuiMac(gpui_handle_, *event)) {
      event->SetHandled();
      return;
    }
  }
#endif
  BrowserView::OnKeyEvent(event);
}

bool TangentBrowserView::HandleKeyboardEvent(
    const input::NativeWebKeyboardEvent& event) {
  if (const std::optional<int> command = DevToolsCommandForKeyEvent(event)) {
    // Stock PreHandleKeyboardEvent has already identified this as a
    // non-reserved browser shortcut and allowed the renderer its normal chance
    // to consume it. Enter the normal command funnel here, before the base
    // implementation asks the hidden owner's FocusManager to redispatch into
    // a native view that Tangent has transplanted into the visible viewport.
    if (chrome::ExecuteCommand(browser(), *command, event.TimeStamp())) {
      return true;
    }
  }
  return BrowserView::HandleKeyboardEvent(event);
}

void TangentBrowserView::OnBoundsChanged(const gfx::Rect& previous_bounds) {
#if BUILDFLAG(IS_MAC)
  // Refresh the GPUI-reported content bounds BEFORE the base class processes
  // the size change. BrowserView::OnBoundsChanged runs a layout pass, and if
  // gpui_content_bounds_ is still the pre-resize rect the content island (and
  // the whitelist sweep) lay out at the OLD geometry for a composited frame:
  // on shrink the web view juts past the new sidebar edge (its own text is the
  // stray "k" fragment at the mid-left window edge); on grow it fails to fill.
  // tangent_gpui_window_resized calls report_content_bounds synchronously, so
  // gpui_content_bounds_ is current by the time the base class lays out.
  if (gpui_handle_) {
    ResizeGpuiBridgeMac(gpui_handle_, GetWidget(), width(), height());
  }
#endif
  BrowserView::OnBoundsChanged(previous_bounds);
}

void TangentBrowserView::OnWidgetActivationChanged(views::Widget* widget,
                                                   bool active) {
  BrowserView::OnWidgetActivationChanged(widget, active);
  if (!viewport_id_.empty() && !headless_home_browser_) {
    if (active) {
      TangentWorkspaceService::GetInstance()->SetFocusedViewport(viewport_id_);
    } else {
      TangentWorkspaceService::GetInstance()->ClearFocusedViewport(
          viewport_id_);
    }
  }
#if BUILDFLAG(IS_MAC)
  if (gpui_handle_) {
    WindowSetActiveGpuiMac(gpui_handle_, active);
    if (startup_initialization_finished_) {
      SyncTabsToGpui();
      SyncPeeksToGpui();
    }
  }
#endif
}

void TangentBrowserView::OnThemeChanged() {
  BrowserView::OnThemeChanged();
#if BUILDFLAG(IS_MAC)
  if (gpui_handle_) {
    WindowSetAppearanceGpuiMac(
        gpui_handle_, GetNativeTheme()->preferred_color_scheme() ==
                          ui::NativeTheme::PreferredColorScheme::kDark);
  }
#endif
}

bool TangentBrowserView::ShouldBindActiveContentsToBrowserView() {
  // A sealed incognito window presents its own host strip through the same
  // checked transplant gateway as every logical space. BrowserView must not
  // independently parent the active WebContents into a second native view.
  return !headless_home_browser_ &&
         !browser()->GetProfile()->IsOffTheRecord();
}

void TangentBrowserView::OnActiveContentsBindSuppressed(
    content::WebContents* new_contents) {
  HideIfUndisplayedInternalContents(new_contents);
}

void TangentBrowserView::HideIfUndisplayedInternalContents(
    content::WebContents* contents) {
  if (!headless_home_browser_ || !contents || contents->IsBeingDestroyed()) {
    return;
  }
  // Mint-free identity resolution: a fresh or mid-replacement contents has
  // no uuid, so no display claim can reference it — hide unconditionally
  // (the eventual re-attach asserts VISIBLE; discard runtime check covers
  // the transient).
  if (const base::Uuid* tab_id = TangentTabId::Get(contents)) {
    const std::string displaying =
        TangentWorkspaceService::GetInstance()->DisplayingViewportId(
            browser()->GetProfile()->GetBaseName().AsUTF8Unsafe(),
            tab_id->AsLowercaseString());
    if (!displaying.empty()) {
      // Claimed: a viewport presents this contents (coordinator
      // focus-following activates exactly such tabs — the commit records
      // the claim BEFORE activation, so this read observes it). The
      // viewport transplant owns VISIBLE; do not touch visibility.
      return;
    }
  }
  // WasHidden(), NOT UpdateWebContentsVisibility(HIDDEN): the latter DROPS
  // hide requests before a contents has been VISIBLE "for real"
  // (WebContentsImpl::did_first_set_visible_ gate) — and a foreground-created
  // contents reports VISIBLE from construction without ever being shown.
  // Session restore works around the same gate the same way
  // (session_restore.cc, occlusion-state fixup).
  contents->WasHidden();
}

void TangentBrowserView::OnTabStripModelChanged(
    TabStripModel* tab_strip_model,
    const TabStripModelChange& change,
    const TabStripSelectionChange& selection) {
  if (change.type() == TabStripModelChange::kReplaced) {
    // Tab discard (TabLifecycleUnit::FinishDiscard — kWebContentsDiscard is
    // disabled by default on desktop at M156) DESTROYS the old WebContents
    // and swaps in a freshly created one. TangentTabId is WebContentsUserData
    // on the old contents, so without migration every durable reference —
    // the saved/favorites rows' tangent.tab_uuid binding, the workspace
    // coordinator's displayed_tab_id, SelectTab resolution — permanently
    // dangles after a discard. Migrate the identity onto the replacement
    // BEFORE the base class (and before OnTabChangedAt's synchronous
    // SyncTabsToAllWindows, which would otherwise stamp a brand-new uuid via
    // GetOrCreate). The old contents is still alive during this notification
    // (its deleter runs after DiscardWebContents returns).
    if (const TabStripModelChange::Replace* replace = change.GetReplace()) {
      const bool migrated =
          TangentTabId::Migrate(replace->old_contents, replace->new_contents);
      const base::Uuid* migrated_id =
          migrated ? TangentTabId::Get(replace->new_contents) : nullptr;
      VLOG(1) << "tangent-diag: kReplaced old=" << replace->old_contents
              << " new=" << replace->new_contents << " uuid="
              << (migrated_id ? migrated_id->AsLowercaseString()
                              : std::string("none"))
              << " migrated=" << migrated << " was_discarded="
              << (replace->new_contents &&
                  replace->new_contents->WasDiscarded())
              << " index=" << replace->index << " host_active="
              << (replace->index == tab_strip_model->active_index());
      if (!migrated) {
        // No identity on the old contents: nothing durable referenced it, so
        // nothing dangles — but it is unusual enough to keep visible.
        LOG(WARNING) << "Tangent: contents-replace with no TangentTabId to "
                        "migrate";
      }
    }
  }
  BrowserView::OnTabStripModelChanged(tab_strip_model, change, selection);
  if (!headless_home_browser_ && !startup_initialization_finished_) {
    // Stock restore inserts tabs while the viewport is still a physical shell.
    // Persisting or presenting those intermediate inserts is precisely the
    // topology corruption the startup reducer eliminates.
    return;
  }
#if BUILDFLAG(IS_MAC)
  // Deliberate visibility at the insert birth point: restored hidden hosts'
  // selected tabs are created un-hidden (browser_tabrestore.cc initially_hidden
  // = !select) and foreground inserts arrive VISIBLE — with the bind suppressed
  // nothing else ever hides them. Claims-aware like the activation hook: a live
  // displayed favorite re-inserted during its host move keeps its VISIBLE
  // claim.
  if (headless_home_browser_ &&
      change.type() == TabStripModelChange::kInserted) {
    for (const auto& inserted : change.GetInsert()->contents) {
      HideIfUndisplayedInternalContents(inserted.contents);
    }
  }
  // A routed Chromium command executes against the permanent hidden Browser
  // that owns the displayed space. Once its selection settles, reconcile each
  // viewport committed to that exact host from the host model itself. This is
  // the other half of generic command routing: individual shortcuts do not
  // carry their own attachment/empty-state/selection choreography.
  if (headless_home_browser_ &&
      (selection.active_tab_changed() ||
       change.type() == TabStripModelChange::kReplaced) &&
      !TangentSavedTabBridge::IsFavoriteTransactionProjectionSuppressed()) {
    // kReplaced (tab discard) is included: a discard of a model-INACTIVE tab
    // fires no selection change, yet a viewport may be displaying exactly
    // that tab — its transplant seam holds the destroyed old contents until
    // WebContentsDestroyed fires, and the refresh here re-resolves the
    // (migrated, see above) TangentTabId onto the replacement contents.
    ScheduleHostViewportPresentationReconcile();
  }
#endif
  if (ghost_active_ && !tab_strip_model->empty()) {
    ClearGhostMode();
  }
#if BUILDFLAG(IS_MAC)
  // A glass overlay open across a tab switch must blur the NEW page.
  if (selection.active_tab_changed() && content_frame_capturer_ &&
      content_frame_capturer_->IsCapturing()) {
    StartContentFrameCapture();
  }
#endif
  if (selection.active_tab_changed() && selection.old_contents &&
      selection.new_contents) {
    PictureInPictureWindowManager* pip_manager =
        PictureInPictureWindowManager::GetInstance();
    if (pip_manager->GetWebContents() == selection.new_contents) {
      // Returning to the PiP'd tab: the inline player takes over again.
      pip_manager->ExitPictureInPicture();
    } else if (!selection.old_contents->IsBeingDestroyed() &&
               selection.old_contents->IsCurrentlyAudible() &&
               !pip_manager->GetWebContents()) {
      content::MediaSession::Get(selection.old_contents)
          ->EnterPictureInPicture();
    }
  }
  // Drop custom-title overrides for tabs that are genuinely closing. A tab
  // detaching for an explicit transfer reports kInsertedIntoOtherTabStrip (not
  // WillDeleteTab), so its stable-UUID rename survives the move.
  if (change.type() == TabStripModelChange::kRemoved) {
    if (const TabStripModelChange::Remove* remove = change.GetRemove()) {
      for (const TabStripModelChange::RemovedTab& removed : remove->contents) {
        if (removed.contents &&
            TabRemoveReasonUtils::WillDeleteTab(removed.remove_reason)) {
          if (const base::Uuid* tab_id = TangentTabId::Get(removed.contents)) {
            TabCustomTitles().erase(ProfileScopedProjectionKey(
                ProfileRuntimeKey(browser()->GetProfile()),
                tab_id->AsLowercaseString()));
          }
        }
      }
    }
  }
#if BUILDFLAG(IS_MAC)
  // No-NTP empty state, SPACE-aware (see UpdateSpaceEmptyState): the shared
  // strip holding other spaces' tabs must not mask this space going empty
  // (closing a space's last tab would paint the model's cross-space
  // auto-activation), and an insert into ANOTHER space must not retire this
  // space's empty state. This synchronous call runs pre-Reconcile (the closing
  // tab may still resolve, delaying the transition by one task); the deferred
  // post-Reconcile call below is authoritative.
  UpdateSpaceEmptyState();
#endif
  // The structural change (insert/remove/move/replace) may have added or
  // retired tabs: reconcile the registry so its order reflects reality before
  // any window serializes it. Then fan out — every window of this profile
  // shows the shared pool and pushes its own per-window copy to GPUI.
  //
  // DEFERRED one task: this observer fires from
  // SendDetachWebContentsNotifications with the strip mid-mutation — a
  // renderer-initiated close (the NTP's own window.close()) would crash inside
  // a synchronous serialize. One task later the model is consistent; multiple
  // changes in a burst coalesce harmlessly.
  ScheduleTabStripProjectionSync();
}

void TangentBrowserView::ScheduleTabStripProjectionSync() {
  if (tab_strip_projection_sync_pending_) {
    return;
  }
  tab_strip_projection_sync_pending_ = true;
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(&TangentBrowserView::RunTabStripProjectionSync,
                                weak_factory_.GetWeakPtr()));
}

void TangentBrowserView::RunTabStripProjectionSync() {
  tab_strip_projection_sync_pending_ = false;
  UpdateSpaceEmptyState();
  SyncTabsToAllWindows();
  SyncSavedTabsToAllWindows();
  SyncExtensionActionsToGpui();
}

bool TangentBrowserView::HandleBrowserCommand(int command_id) {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    // AppKit may originate a key equivalent through an internal owner Browser.
    // DisplayContextRegistry is the sole owner -> viewport routing seam; do
    // not rediscover presentation by scanning windows or comparing active
    // tabs, which becomes ambiguous with multiple viewports/presenters.
    if (headless_home_browser_) {
      DisplayContext context = DisplayContextRegistry::GetInstance()->ForOwner(
          BrowserForInterface(browser()));
      BrowserView* viewport_view = context.viewport_browser
                                       ? BrowserView::GetBrowserViewForBrowser(
                                             context.viewport_browser.get())
                                       : nullptr;
      auto* candidate =
          viewport_view ? views::AsViewClass<TangentBrowserView>(viewport_view)
                        : nullptr;
      if (candidate && candidate != this && candidate->gpui_handle_) {
        VLOG(1) << "Tangent: redirecting browser command " << command_id
                << " from internal owner to visible viewport";
        return candidate->HandleBrowserCommand(command_id);
      }
    }
    return false;
  }
  switch (command_id) {
    case IDC_RESTORE_TAB: {
      // Space-scoped reopen. TabRestoreService recency is per-profile and
      // spans every space host, so the stock global pick would reopen another
      // space's tab into this space. Restore the committed space's own most
      // recent closed entry (a tab, split or group) through the restore
      // gateway, and never fall through to the global pick — an empty
      // scoped list means the command does nothing here.
      RestoreMostRecentClosedEntryForSpace(viewport_id_);
      return true;
    }
    case IDC_NEW_TAB:
      WindowOpenPaletteGpuiMac(gpui_handle_, /*mode=*/1);
      return true;
    case IDC_FOCUS_LOCATION:
      WindowOpenPaletteGpuiMac(gpui_handle_, /*mode=*/0);
      return true;
    case IDC_FOCUS_INACTIVE_POPUP_FOR_ACCESSIBILITY:
      // Cmd+Opt+Shift+A: the keyboard path to a prompt card. The stock
      // command would focus a stock bubble on a hidden host.
      WindowFocusSurfacesGpuiMac(gpui_handle_);
      return true;
    case IDC_SAVE_PAGE:
      WindowToggleSidebarGpuiMac(gpui_handle_);
      return true;
    case IDC_SELECT_TAB_0:
    case IDC_SELECT_TAB_1:
    case IDC_SELECT_TAB_2:
    case IDC_SELECT_TAB_3:
    case IDC_SELECT_TAB_4:
    case IDC_SELECT_TAB_5:
    case IDC_SELECT_TAB_6:
    case IDC_SELECT_TAB_7:
      // Cmd+1..8: the Nth tab as the sidebar lays it out. The order is a
      // GPUI fact (favourites grid, then Today), so only the ordinal crosses;
      // GPUI answers with the selection event a click would send.
      WindowSelectVisibleTabGpuiMac(gpui_handle_,
                                    command_id - IDC_SELECT_TAB_0);
      return true;
    case IDC_SELECT_LAST_TAB:
      // Cmd+9: the last tab in the sidebar's order.
      WindowSelectVisibleTabGpuiMac(gpui_handle_, -1);
      return true;
    case IDC_OPEN_FILE:
      // Cmd+O while a Peek is attached promotes it to a real tab (the same
      // command the Peek's margin control emits); the stock open-file dialog
      // keeps the shortcut when no Peek is up.
      if (std::optional<workspace::PeekCommandTarget> peek =
              AttachedPeekCommandTarget()) {
        TangentWorkspaceService::GetInstance()->PromotePeek(std::move(*peek));
        return true;
      }
      return false;
    case IDC_CLOSE_TAB:
      // Cmd+W on a persistent tab (saved row materialization or pinned
      // favorite) UNLOADS it — the live WebContents closes but the saved row
      // survives, now unloaded — instead of removing the favorite. ALL other
      // Tangent tabs also close through HandleTabClosed: stock CloseTab
      // resolves browser()'s own active tab, which is the hidden native-profile
      // tab while a foreign-profile transplant is displayed. Falling through
      // here would close a tab of an inactive space and could empty or close
      // the visible Browser window. Never let the stock route run.
      if (std::optional<workspace::PeekCommandTarget> peek =
              AttachedPeekCommandTarget()) {
        TangentWorkspaceService::GetInstance()->DismissPeek(std::move(*peek));
        return true;
      }
      if (MaybeUnloadPersistentTabOnClose()) {
        return true;
      }
      if (content::WebContents* active = EffectiveActiveWebContents()) {
        HandleTabClosed(TabTargetForContents(active));
      }
      return true;
    case IDC_BOOKMARK_THIS_TAB:
      if (content::WebContents* active = EffectiveActiveWebContents()) {
        HandleTabSaveRequested(TabTargetForContents(active),
                               /*before=*/std::nullopt);
      }
      return true;
    default:
      return false;
  }
#else
  return false;
#endif
}

void TangentBrowserView::SetFocusToLocationBar(bool is_user_initiated) {
#if BUILDFLAG(IS_MAC)
  if (gpui_handle_ && is_user_initiated) {
    WindowOpenPaletteGpuiMac(gpui_handle_, /*mode=*/0);  // navigate
    return;
  }
#endif
  BrowserView::SetFocusToLocationBar(is_user_initiated);
}

views::View* TangentBrowserView::chrome_pane() {
  return chrome_pane_;
}

void TangentBrowserView::GetAccessiblePanes(std::vector<views::View*>* panes) {
  // Pane cycling moves the keyboard between this window's regions: the GPUI
  // chrome, the displayed page, the devtools dock. BrowserView's own panes
  // are Chrome's toolbar, tab strip, bookmark bar, infobars and side panel,
  // which the layout zeroes (GPUI draws that UI; the chrome's stop reaches
  // it); a zero-sized focusable one would take the keyboard out of sight.
  // A GPUI surface holding the keyboard (palette, rename, a sheet) is modal,
  // so there is nothing to cycle to until it closes.
  if (gpui_wants_keys_) {
    return;
  }
  if (chrome_pane_) {
    panes->push_back(chrome_pane_);
  }
  if (page_pane_ && EffectiveActiveWebContents()) {
    panes->push_back(page_pane_);
  }
  if (devtools_dock_presenter_) {
    devtools_dock_presenter_->AppendAccessiblePanes(panes);
  }
}

bool TangentBrowserView::AcceleratorPressed(
    const ui::Accelerator& accelerator) {
  if (accelerator.key_code() == ui::VKEY_F6 &&
      (accelerator.modifiers() & ~ui::EF_SHIFT_DOWN) == 0) {
    return chrome::ExecuteCommand(browser(), accelerator.IsShiftDown()
                                                 ? IDC_FOCUS_PREVIOUS_PANE
                                                 : IDC_FOCUS_NEXT_PANE);
  }
  return BrowserView::AcceleratorPressed(accelerator);
}

void TangentBrowserView::InstallCustomLayoutManager() {
  auto layout = std::make_unique<TangentBrowserViewLayout>(this);
  tangent_layout_ = layout.get();
  SetLayoutManager(std::move(layout));
}

void TangentBrowserView::UpdateGpuiMouseIntercept() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    return;
  }
  // Single recompute point: every reason to intercept ORs in here, so no
  // feature's "off" path can clobber another's intercept (the old direct
  // SetGpuiMouseInterceptMac(false) in palette_closed used to kill ghost
  // clicks). AppKit-level capture is only needed while a native web view could
  // swallow events over the content region: a focused GPUI text surface,
  // transient overlay, or sidebar-resize drag. Ghost/empty mode has no web
  // view and otherwise rides the views tree without claiming the whole island.
  SetGpuiMouseInterceptMac(gpui_handle_, gpui_wants_keys_ ||
                                             sidebar_resizing_ ||
                                             gpui_transient_ui_open_);
#endif
}

void TangentBrowserView::SetGpuiContentBounds(const gfx::Rect& bounds,
                                              int corner_radius) {
  gpui_content_bounds_ = bounds;
#if BUILDFLAG(IS_MAC)
  // Hide the traffic lights whenever no sidebar column exists to host them:
  // x == 0 is HTML5 fullscreen; x <= 8 covers the Cmd+S-collapsed and
  // auto-hidden sidebar, both of which reserve exactly the 8px frame edge
  // (tangent-ui WindowState::effective_sidebar_width). The report is ALWAYS
  // the flush island (sandwich compositing stage 1): the Peek recede is a
  // layer transform (TangentBrowserViewLayout::SetContentRecede), never a
  // different rect, so the threshold is exactly the frame edge again. The
  // former `+ 9` existed only for the snapped receded report (x = 17 with a
  // collapsed sidebar) and also re-introduced ledger A4's phantom
  // sidebar-resize zone — the resize-zone rule below reads the same flush
  // x, so a Peek can no longer publish an island-side handle that is not
  // there. The GPUI chrome moves the expand affordance inline into the top
  // bar's nav cluster while collapsed (top_bar.rs "sidebar-expand").
  SetTrafficLightsHiddenGpuiMac(gpui_handle_, bounds.x() <= 8);
  // Publish the sidebar-resize handle zone (12px straddling the island's
  // left edge, spanning the island's height) so the GPUI host view claims
  // presses on BOTH sides of the edge — island-side presses otherwise fall
  // through to the web view and the drag can never start. Cleared while the
  // sidebar is collapsed or auto-hidden (both reserve exactly the 8px frame
  // edge — no island-side handle to reach) and in fullscreen (x=0).
  gfx::Rect resize_zone;
  if (bounds.x() > 8) {
    resize_zone = gfx::Rect(bounds.x() - 6, bounds.y(), 12, bounds.height());
  }
  SetSidebarResizeZoneGpuiMac(gpui_handle_, resize_zone);
#endif
  if (tangent_layout_) {
    tangent_layout_->SetContentBounds(bounds);
    tangent_layout_->SetContentCornerRadius(corner_radius);
  }
  UpdatePeekInputClaim();
  InvalidateLayout();
}

void TangentBrowserView::SetGpuiPeekPresentation(float recede,
                                                 SkColor scrim,
                                                 const gfx::Rect& presented,
                                                 float snapshot_alpha,
                                                 SkColor plate) {
  gpui_peek_presentation_ =
      PeekPresentationReceipt{recede, scrim, presented, snapshot_alpha, plate};
  // Apply, never interpret: GPUI owns
  // the clocks and reports per tick; each fact lands on exactly one native
  // layer effect. No relayout and no WebContents resize on this path — the
  // recede is a layer transform, the scrim a solid-colour layer, the
  // presented rect a scale-to-fill transform on the Peek page layer, the
  // snapshot alpha its snapshot layer's opacity, and the plate its
  // background colour. The layout re-applies all
  // of it whenever bounds settle (TangentBrowserViewLayout::Layout).
  if (tangent_layout_) {
    tangent_layout_->SetContentRecede(recede);
  }
  if (peek_scrim_) {
    peek_scrim_->SetScrimColor(scrim);
  }
  if (transplant_controller_) {
    if (PeekOverlayPresenter* presenter =
            transplant_controller_->peek_presenter()) {
      presenter->SetPresentation(presented, snapshot_alpha, plate);
    }
  }
}

void TangentBrowserView::SetGpuiPeekBounds(const gfx::Rect& bounds,
                                           int corner_radius) {
  if (bounds.IsEmpty()) {
    return;
  }
  gpui_peek_geometry_ = PeekGeometryReceipt{bounds, corner_radius};
  // The receipt is the live authority for where the Peek's page shows; a
  // store-only receipt froze the native view at attach-time geometry, so a
  // window resize or sidebar change moved GPUI's card and scrim hole while
  // the page stayed put.
  if (transplant_controller_) {
    PeekOverlayPresenter* presenter = transplant_controller_->peek_presenter();
    if (presenter && presenter->is_attached() &&
        (presenter->bounds() != bounds ||
         presenter->corner_radius() != corner_radius)) {
      presenter->SetBounds(presenter->target(), bounds, corner_radius);
      InvalidateLayout();
    }
  }
  UpdatePeekInputClaim();
}

bool TangentBrowserView::PeekChromeClaimsPoint(const gfx::Point& point) const {
  PeekOverlayPresenter* presenter =
      transplant_controller_ ? transplant_controller_->peek_presenter()
                             : nullptr;
  if (!presenter || !presenter->is_attached()) {
    return false;
  }
  return gpui_content_bounds_.Contains(point) &&
         !presenter->bounds().Contains(point);
}

void TangentBrowserView::UpdatePeekInputClaim() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    return;
  }
  // The claim is the whole island: the scrim, the Peek bar and the margin
  // controls are GPUI paint over it. The Peek PAGE needs no hole — its
  // native layer sits above the overlay and AppKit hit-tests it first

  gfx::Rect outer;
  PeekOverlayPresenter* presenter =
      transplant_controller_ ? transplant_controller_->peek_presenter()
                             : nullptr;
  if (presenter && presenter->is_attached()) {
    outer = gpui_content_bounds_;
  }
  SetPeekInputClaimGpuiMac(gpui_handle_, outer);
#endif
}

void TangentBrowserView::EnsureIslandLayerOrder() {
  // Two strata inside this view's child list, bottom to top:
  //   island content (contents_container, pane hosts, dock web views and
  //   dock scrims — their RELATIVE order is the dock presenter's business,
  //   ApplyRequiredZOrder, and is preserved untouched here)
  //   < the native Peek scrim.
  // The Peek PAGE is not a child here: it is a native layer above the GPUI
  // overlay. Only the scrim moves, and
  // only when it is not already directly above the island's top
  // (ReorderChildView is a no-op then, so a settled tree costs nothing and
  // never re-invalidates layout).
  std::optional<size_t> top;
  auto consider = [this, &top](views::View* view) {
    if (!view || view->parent() != this) {
      return;
    }
    const std::optional<size_t> index = GetIndexOf(view);
    if (index && (!top || *index > *top)) {
      top = index;
    }
  };
  consider(contents_container());
  if (transplant_controller_) {
    consider(transplant_controller_->pane_host_view(0));
    consider(transplant_controller_->pane_host_view(1));
  }
  if (devtools_dock_presenter_) {
    for (views::View* child : children()) {
      if (child != peek_scrim_.get() &&
          devtools_dock_presenter_->IsManagedView(child)) {
        consider(child);
      }
    }
  }
  if (!top || !peek_scrim_ || peek_scrim_->parent() != this) {
    return;
  }
  const std::optional<size_t> current = GetIndexOf(peek_scrim_);
  if (!current) {
    return;
  }
  // Moving a child from below the anchor shifts the anchor down by one, so
  // the target is the anchor's index itself; from above, it is anchor + 1.
  ReorderChildView(peek_scrim_, *current < *top ? *top : *top + 1);
}

content::WebContents* TangentBrowserView::EffectiveActiveWebContents() {
  const DisplayContext context = CommittedDisplayContext(
      BrowserForInterface(browser()), viewport_id_, ActiveSpaceIdString());
  if (!context.viewport_id.empty()) {
    return context.contents;
  }
  return GetActiveWebContents();
}

std::optional<workspace::PeekCommandTarget>
TangentBrowserView::AttachedPeekCommandTarget() const {
  TransplantController* transplant = transplant_controller_.get();
  PeekOverlayPresenter* presenter =
      transplant ? transplant->peek_presenter() : nullptr;
  if (presenter && presenter->is_attached()) {
    const PeekAttachmentTarget& attached = presenter->target();
    content::WebContents* contents = attached.contents;
    Browser* host = attached.home;
    Profile* profile =
        contents ? Profile::FromBrowserContext(contents->GetBrowserContext())
                 : nullptr;
    const std::string profile_key = ProfileRuntimeKey(profile);
    const base::Uuid anchor_id = TangentTabId::FromBytes(attached.anchor_tab_id);
    const base::Uuid peek_id = TangentTabId::FromBytes(attached.peek_tab_id);
    const workspace::PeekTarget target{
        workspace::ProfileKey(profile_key),
        workspace::TabId(anchor_id.AsLowercaseString()), attached.generation,
        workspace::TabId(peek_id.AsLowercaseString())};
    const workspace::PeekRecord* record =
        TangentWorkspaceService::GetInstance()->state().FindPeek(target);
    const std::optional<workspace::PeekPlacement> placement =
        record ? TangentWorkspaceService::GetInstance()->state().PlacementForPeek(
                     record->anchor)
               : std::nullopt;
    if (record && placement && placement->viewport_id.value() == viewport_id_ &&
        TangentPresenterManager::GetInstance()->ResolvePeekHost(
            record->peek_host_incarnation) == host &&
        contents && !contents->IsBeingDestroyed() &&
        ResolveTabInHost(host, record->peek_tab_id) == contents) {
      return workspace::PeekCommandTarget{
          workspace::ViewportId(viewport_id_), target.profile_key,
          target.anchor_tab_id, target.generation, target.peek_tab_id};
    }
  }
  return std::nullopt;
}

content::WebContents* TangentBrowserView::EffectivePageWebContents() {
  if (const std::optional<workspace::PeekCommandTarget> target =
          AttachedPeekCommandTarget()) {
    const workspace::PeekRecord* record =
        TangentWorkspaceService::GetInstance()->state().FindPeek(
            target->resource_target());
    Browser* host = record ? TangentPresenterManager::GetInstance()->ResolvePeekHost(
                                 record->peek_host_incarnation)
                           : nullptr;
    if (content::WebContents* contents =
            record ? ResolveTabInHost(host, record->peek_tab_id) : nullptr) {
      return contents;
    }
  }
  return EffectiveActiveWebContents();
}

Browser* TangentBrowserView::EffectivePageCommandBrowser() {
  content::WebContents* contents = EffectivePageWebContents();
  if (transplant_controller_) {
    PeekOverlayPresenter* presenter =
        transplant_controller_->peek_presenter();
    if (presenter && presenter->is_attached() &&
        presenter->attached_contents() == contents) {
      Browser* host = presenter->target().home;
      if (host && !host->IsDeleteScheduled() &&
          !host->capabilities()->IsAttemptingToCloseBrowser()) {
        return host;
      }
      return nullptr;
    }
  }
  return EffectiveCommandBrowser();
}

Browser* TangentBrowserView::EffectiveCommandBrowser() {
  const DisplayContext context = CommittedDisplayContext(
      BrowserForInterface(browser()), viewport_id_, ActiveSpaceIdString());
  // Tab/page commands act on the Browser whose TabStripModel physically
  // holds the displayed contents (authority-restoration plan 3.2): the
  // committed space host normally, the profile's FAVORITES host for a
  // displayed favorite — the space host's active tab is stale by
  // construction while a favorite is displayed.
  if (context.contents_host && !context.contents_host->IsDeleteScheduled() &&
      !context.contents_host->capabilities()->IsAttemptingToCloseBrowser()) {
    return context.contents_host;
  }
  if (context.owner_browser && !context.owner_browser->IsDeleteScheduled() &&
      !context.owner_browser->capabilities()->IsAttemptingToCloseBrowser() &&
      !TangentWorkspaceService::GetInstance()->DisplayedTabIsFavorite(
          viewport_id_)) {
    // Landing/empty committed space: the space host still fields the
    // command. A favorite display never falls back to the space host.
    return context.owner_browser;
  }
  if (!context.viewport_id.empty()) {
    // A registered viewport with no committed/agreeing presentation fails
    // closed: tab/page commands must never fall back to the shell profile.
    return nullptr;
  }
  return BrowserForInterface(browser());
}

Profile* TangentBrowserView::DisplayedProfile() {
  const std::optional<workspace::SpaceRecord> space =
      TangentWorkspaceService::GetInstance()->FindSpace(ActiveSpaceIdString());
  Profile* profile = ActiveSpaceProfile();
  if (!space || !profile ||
      !ProfileOwnsRuntimeKey(profile, space->profile_key.value())) {
    return nullptr;
  }
  return profile;
}

void TangentBrowserView::ReconcileCommittedPresentationFromHost() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_ || !transplant_controller_ || viewport_id_.empty()) {
    return;
  }
  // The coordinator queue serializes this against in-flight selections; a
  // pending selection reports kSkippedPendingSelection and its own commit
  // performs the correct attachment.
  TangentWorkspaceService::GetInstance()->RefreshPresentation(
      viewport_id_, base::BindOnce(&TangentBrowserView::OnPresentationRefreshed,
                                   weak_factory_.GetWeakPtr()));
#endif
}

void TangentBrowserView::OnPresentationRefreshed(
    workspace::RefreshOutcome outcome) {
  if (browser()->IsDeleteScheduled() ||
      browser()->capabilities()->IsAttemptingToCloseBrowser() ||
      !TangentWorkspaceService::GetInstance()->state().FindViewport(
          workspace::ViewportId(viewport_id_))) {
    return;
  }
  if (outcome == workspace::RefreshOutcome::kSkippedPendingSelection) {
    return;
  }
  if (outcome == workspace::RefreshOutcome::kPresentationFailed) {
    LOG(ERROR) << "Tangent: presentation refresh failed for viewport "
               << viewport_id_;
  }
  // A refresh that changed the displayed presentation already published it;
  // one that only re-asserted the native attachment changed no logical state
  // and published nothing. Either way, re-run this viewport's projections
  // against the (possibly re-attached) committed presentation. The display
  // context needs no push: it derives commitment and attachment agreement on
  // every query (plan 3.1).
  UpdateSpaceEmptyState();
  RebindExtensionActionsToDisplayedProfile();
  SyncTabsToGpui();
  SyncPeeksToGpui();
  SyncSavedTabsToGpui();
}

void TangentBrowserView::ScheduleHostViewportPresentationReconcile() {
#if BUILDFLAG(IS_MAC)
  if (!headless_home_browser_) {
    return;
  }
  // Defer out of the host model's mutation. Move-to-window removes then
  // inserts, so synchronously detaching here can observe a WebContents with
  // no owner between those phases; AddToNewSplit reorders tabs mid-callback.
  // One task later ownership and the final active selection are stable (and
  // bursts coalesce into harmless no-ops).
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE,
      base::BindOnce(
          [](base::WeakPtr<TangentBrowserView> home_view) {
            if (!home_view || !home_view->headless_home_browser_) {
              return;
            }
            Browser* home = BrowserForInterface(home_view->browser());
            for (const DisplayContext& viewport :
                 DisplayContextRegistry::GetInstance()->All()) {
              Browser* candidate_browser = viewport.viewport_browser;
              BrowserView* candidate_browser_view =
                  candidate_browser
                      ? BrowserView::GetBrowserViewForBrowser(candidate_browser)
                      : nullptr;
              auto* candidate = candidate_browser_view
                                    ? views::AsViewClass<TangentBrowserView>(
                                          candidate_browser_view)
                                    : nullptr;
              if (!candidate || candidate == home_view.get() ||
                  !candidate->gpui_handle_ ||
                  !candidate->transplant_controller_) {
                continue;
              }
              // Refresh only viewports whose COMMITTED presentation is this
              // exact host — or, when this host is a per-profile FAVORITES
              // host, viewports whose
              // DISPLAYED favorite instance lives in it (a favorite
              // display never routes through the committed host). The
              // service's refresh op skips viewports with a pending
              // selection (the commit attaches the right contents).
              TangentWorkspaceService* service =
                  TangentWorkspaceService::GetInstance();
              bool affects_candidate = service->CommittedSpaceBrowser(
                                           candidate->viewport_id_) == home;
              if (!affects_candidate &&
                  GetInternalBrowserRole(home->GetSessionID().id()) ==
                      InternalBrowserRole::kFavoritesHost &&
                  service->DisplayedTabIsFavorite(candidate->viewport_id_)) {
                content::WebContents* displayed =
                    service->DisplayedContents(candidate->viewport_id_);
                affects_candidate =
                    displayed && home->tab_strip_model()->GetIndexOfWebContents(
                                     displayed) != TabStripModel::kNoTab;
              }
              if (!affects_candidate) {
                continue;
              }
              candidate->ReconcileCommittedPresentationFromHost();
            }
          },
          weak_factory_.GetWeakPtr()));
#endif
}

void TangentBrowserView::OnTransplantLost() {
  // Called mid WebContents/Browser teardown: defer one task so the strip and
  // views settle first (same discipline as OnTabStripModelChanged's deferred
  // reconcile). Recovery is a plain committed-presentation refresh: the
  // backend re-derives the host's current active contents, or detaches into
  // Landing when none survives.
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(
                     [](base::WeakPtr<TangentBrowserView> self) {
                       if (!self) {
                         return;
                       }
                       self->ReconcileCommittedPresentationFromHost();
                       self->SyncSpaceWindowStateToGpui();
                     },
                     weak_factory_.GetWeakPtr()));
}

// ---- Internal space-host browsers (tab-model.md: non-presentable) ---------
// A hidden space-host Browser must never be ordered into the window server
// or become key: under a tiling WM (AeroSpace) every listed window is
// managed, so an "off-screen" window is tiled straight back on-screen and
// focused. Rather than chase every Chromium entry point that can show or
// activate a BrowserWindow after creation (Navigate's ScopedBrowserShower,
// Browser::ActivateContents on renderer window.focus(), AppController's
// ActivateBrowser on app reactivation, tab restore), the window object itself
// refuses. VLOG(1) records who tried, with a stack for the live trace.

void TangentBrowserView::Show() {
  if (headless_home_browser_) {
    VLOG(1) << "tangent: suppressed Show() on headless home browser\n"
            << base::debug::StackTrace();
    return;
  }
  BrowserView::Show();
}

void TangentBrowserView::ShowInactive() {
  if (headless_home_browser_) {
    VLOG(1) << "tangent: suppressed ShowInactive() on headless home browser\n"
            << base::debug::StackTrace();
    return;
  }
  BrowserView::ShowInactive();
}

void TangentBrowserView::Activate() {
  if (headless_home_browser_) {
    VLOG(1) << "tangent: suppressed Activate() on headless home browser\n"
            << base::debug::StackTrace();
    return;
  }
  BrowserView::Activate();
}

bool TangentBrowserView::CanActivate() const {
  // Belt-and-braces below the Show/Activate no-ops: WidgetDelegate
  // activatability feeds NativeWidgetMacNSWindow's canBecomeKeyWindow, so
  // even a widget-level Show could never hand this window key status.
  if (headless_home_browser_) {
    return false;
  }
  return BrowserView::CanActivate();
}

#if BUILDFLAG(IS_MAC)
void TangentBrowserView::StartContentFrameCapture() {
  if (!gpui_handle_) {
    return;
  }
  if (empty_state_ || space_draft_generation_) {
    // Landing and draft mode both own a page-free island. Capturing the model
    // active or temporarily hidden committed WebContents would paint that
    // page back under a glass overlay.
    // Clear any stale frame; the blur samples the empty-state frost instead.
    StopContentFrameCapture();
    WindowSetContentFrameGpuiMac(gpui_handle_, nullptr);
    return;
  }
  if (!content_frame_capturer_) {
    // Mojo delivery may be queued while teardown begins. A weak receiver makes
    // the callback's lifetime explicit instead of relying on member destruction
    // order to justify an Unretained view pointer.
    content_frame_capturer_ = std::make_unique<TangentContentFrameCapturer>(
        base::BindRepeating(&TangentBrowserView::OnContentFrameCaptured,
                            weak_factory_.GetWeakPtr()));
  }
  content_frame_capturer_->Start(EffectiveActiveWebContents());
}

void TangentBrowserView::StopContentFrameCapture() {
  if (content_frame_capturer_) {
    content_frame_capturer_->Stop();
  }
}

void TangentBrowserView::OnContentFrameCaptured(IOSurfaceRef io_surface) {
  if (space_draft_generation_) {
    WindowSetContentFrameGpuiMac(gpui_handle_, nullptr);
    return;
  }
  WindowSetContentFrameGpuiMac(gpui_handle_, io_surface);
}
#endif

void TangentBrowserView::GrabKeyboardForGpui() {
  // Steal keyboard focus from the web contents: key events only reach the
  // views tree (and OnKeyEvent's GPUI forwarding) when a views view is
  // focused, not while the renderer is first responder. Island mouse events
  // are intercepted too so the GPUI surface's controls stay clickable.
  gpui_wants_keys_ = true;
  if (gpui_host_) {
    gpui_host_->RequestFocus();
  }
  UpdateGpuiMouseIntercept();
}

void TangentBrowserView::OnChromeKeyboard(bool held) {
#if BUILDFLAG(IS_MAC)
  WindowSetChromeKeyboardGpuiMac(gpui_handle_, held);
#endif
}

void TangentBrowserView::FocusDisplayedPage() {
  if (content::WebContents* active_contents = EffectiveActiveWebContents()) {
    active_contents->Focus();
  }
}

void TangentBrowserView::ReleaseKeyboardFromGpui() {
  // The GPUI surface closed (commit/cancel/blur): return key routing + focus
  // to the active web contents.
  gpui_wants_keys_ = false;
  UpdateGpuiMouseIntercept();
  if (content::WebContents* active_contents = EffectiveActiveWebContents()) {
    active_contents->Focus();
  }
}

void TangentBrowserView::OnGpuiEvent(const std::string& event_json) {
  const GpuiEventRouteResult result = ParseAndRouteGpuiEvent(event_json, this);
  if (result != GpuiEventRouteResult::kDispatched) {
    VLOG(1) << "TangentBrowserView: rejected GPUI event result="
            << static_cast<int>(result) << " bytes=" << event_json.size();
  }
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
  (this->*it->second)(event);
}

void TangentBrowserView::OnEventPaletteOpened(const base::DictValue&) {
  GrabKeyboardForGpui();
}

void TangentBrowserView::OnEventPaletteClosed(const base::DictValue&) {
  if (palette_controller_) {
    palette_controller_->StopPaletteAutocomplete();
  }
  ReleaseKeyboardFromGpui();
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
  if (input && palette_controller_) {
    palette_controller_->HandlePaletteQuery(*input);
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

  // This only parses. Whether a name, icon or theme is valid is the
  // workspace state's one rule; the
  // coordinator refuses an invalid seed and the error reaches the draft
  // through the callback below.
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
                     !profile_creation_sheet_open_ && !viewport_id_.empty() &&
                     name_utf8_valid && icon && profile_visible &&
                     colors_parsed && grain && appearance && translucency;
  if (!valid) {
#if BUILDFLAG(IS_MAC)
    if (generation) {
      const std::string error =
          "Couldn’t create this Space. Check the details and try again.";
      WindowSetSpaceDraftResultGpuiMac(gpui_handle_, *generation, &error);
    }
#endif
    return;
  }

  const uint64_t client_generation = *generation;
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  TangentWorkspaceService::GetInstance()->CreateSpaceForViewport(
      viewport_id_, client_generation, space_id, *profile_key, name, *icon,
      std::move(color_strings), *grain, *appearance, *translucency,
      base::BindOnce(
          [](base::WeakPtr<TangentBrowserView> view, uint64_t generation,
             workspace::CreateSpaceOutcome outcome) {
            if (!view) {
              return;
            }
#if BUILDFLAG(IS_MAC)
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
#endif
          },
          weak_factory_.GetWeakPtr(), client_generation));
}

void TangentBrowserView::OnEventSpaceCreateCancelled(
    const base::DictValue& event) {
  if (const std::optional<uint64_t> generation =
          FindGeneration(event, "generation");
      generation && !viewport_id_.empty()) {
    TangentWorkspaceService::GetInstance()->CancelCreateSpaceForViewport(
        viewport_id_, *generation);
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
  GrabKeyboardForGpui();
}

void TangentBrowserView::OnEventSpaceDraftClosed(const base::DictValue&) {
  space_draft_generation_.reset();
  // Re-project the unchanged committed surface and make its pane hosts
  // paintable again. This does not enter the workspace mutation gateway.
  UpdateSpaceEmptyState();
  ReleaseKeyboardFromGpui();
}

void TangentBrowserView::OnEventProfileCreationSheetOpened(
    const base::DictValue&) {
  profile_creation_sheet_open_ = true;
  GrabKeyboardForGpui();
}

void TangentBrowserView::OnEventProfileCreationSheetClosed(
    const base::DictValue&) {
  profile_creation_sheet_open_ = false;
  active_profile_creation_generation_.reset();
  profile_sheet_rebind_space_id_.reset();
  if (space_draft_generation_) {
    GrabKeyboardForGpui();
  } else {
    ReleaseKeyboardFromGpui();
  }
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
      SetProfileCreationResultGpui(gpui_handle_, *generation, nullptr, nullptr,
                                   &error);
    }
    return;
  }

  const uint64_t sheet_generation = *generation;
  active_profile_creation_generation_ = sheet_generation;
  if (target_is_draft) {
    if (space_draft_generation_ != draft_generation) {
      active_profile_creation_generation_.reset();
      const std::string error = "This Space draft is no longer available.";
      SetProfileCreationResultGpui(gpui_handle_, sheet_generation, nullptr,
                                   nullptr, &error);
      return;
    }
    BeginProfileCreation(
        name, DraftProfileCreationContext{weak_factory_.GetWeakPtr(),
                                          sheet_generation, *draft_generation});
    return;
  }

  const std::optional<workspace::SpaceRecord> space =
      TangentWorkspaceService::GetInstance()->FindSpace(*rebind_space_id);
  if (!space || viewport_id_.empty()) {
    active_profile_creation_generation_.reset();
    const std::string error = "That Space is no longer available.";
    SetProfileCreationResultGpui(gpui_handle_, sheet_generation, nullptr,
                                 nullptr, &error);
    return;
  }
  BeginProfileCreation(name, RebindProfileCreationContext{
                                 weak_factory_.GetWeakPtr(), sheet_generation,
                                 *rebind_space_id, viewport_id_});
}

void TangentBrowserView::OnEventSpaceRenameRequested(
    const base::DictValue& event) {
  if (const std::string* space_id = event.FindString("space_id")) {
    BeginSpaceRenameGpuiMac(gpui_handle_, *space_id);
    GrabKeyboardForGpui();
  }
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
        FROM_HERE, base::BindOnce(&TangentBrowserView::ShowSpaceContextMenu,
                                  weak_factory_.GetWeakPtr(), *space_id));
  }
}

void TangentBrowserView::OnEventTabSaveRequested(const base::DictValue& event) {
  std::optional<workspace::TabTarget> target = ParseTabTarget(event);
  const std::optional<InsertAnchor> anchor =
      ParseInsertAnchor(event, "before_saved_id");
  if (target && anchor) {
    HandleTabSaveRequested(std::move(*target), SavedInsertBefore(*anchor));
  }
}

void TangentBrowserView::OnEventSavedTabActivated(
    const base::DictValue& event) {
  if (std::optional<workspace::SavedTarget> target = ParseSavedTarget(event)) {
    HandleSavedTabActivated(std::move(*target));
  }
}

void TangentBrowserView::OnEventSavedTabUnloaded(const base::DictValue& event) {
  if (std::optional<workspace::SavedTarget> target = ParseSavedTarget(event)) {
    HandleSavedTabUnloaded(std::move(*target));
  }
}

void TangentBrowserView::OnEventSavedTabRemoved(const base::DictValue& event) {
  if (std::optional<workspace::SavedTarget> target = ParseSavedTarget(event)) {
    HandleSavedTabRemoved(std::move(*target));
  }
}

void TangentBrowserView::OnEventSavedTabFavoriteChanged(
    const base::DictValue& event) {
  std::optional<workspace::SavedTarget> target = ParseSavedTarget(event);
  const std::optional<bool> favorite = event.FindBool("favorite");
  if (target && favorite.has_value()) {
    HandleSavedTabFavoriteChanged(std::move(*target), *favorite);
  }
}

void TangentBrowserView::OnEventFavoriteReordered(
    const base::DictValue& event) {
  std::optional<workspace::SavedTarget> target = ParseSavedTarget(event);
  const std::optional<InsertAnchor> anchor =
      ParseInsertAnchor(event, "before_saved_id");
  if (target && anchor) {
    HandleFavoriteReordered(std::move(*target), SavedInsertBefore(*anchor));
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

void TangentBrowserView::OnEventSavedFolderCreate(
    const base::DictValue& event) {
  const std::string* profile_key = event.FindString("profile_key");
  const std::string* space_id = event.FindString("space_id");
  if (profile_key && space_id) {
    HandleSavedFolderCreate(workspace::ProfileKey(*profile_key), *space_id);
  }
}

void TangentBrowserView::OnEventSavedFolderContextRequested(
    const base::DictValue& event) {
  if (std::optional<workspace::SavedTarget> target = ParseSavedTarget(event)) {
    // Native menus pump a nested run loop. Keep the same explicit PostTask
    // barrier as every other GPUI-originated native menu.
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(&TangentBrowserView::ShowSavedFolderContextMenu,
                       weak_factory_.GetWeakPtr(), std::move(*target)));
  }
}

void TangentBrowserView::OnEventSavedTabContextRequested(
    const base::DictValue& event) {
  if (std::optional<workspace::SavedTarget> target = ParseSavedTarget(event)) {
    // Native menus pump a nested run loop. Keep the same explicit PostTask
    // barrier as every other GPUI-originated native menu.
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(&TangentBrowserView::ShowSavedTabContextMenu,
                       weak_factory_.GetWeakPtr(), std::move(*target)));
  }
}

void TangentBrowserView::OnEventSavedFolderIconChanged(
    const base::DictValue& event) {
  std::optional<workspace::SavedTarget> target = ParseSavedTarget(event);
  const std::string* value = event.FindString("value");
  if (value && target) {
    const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(*target);
    const base::Uuid space_id =
        base::Uuid::ParseLowercase(target->space_id.value());
    const base::Uuid folder_id =
        base::Uuid::ParseLowercase(target->saved_id.value());
    if (resolved.bridge && resolved.node && space_id.is_valid() &&
        folder_id.is_valid()) {
      resolved.bridge->SetFolderIcon(space_id, folder_id, *value);
    }
  }
}

void TangentBrowserView::OnEventSavedFolderRenamed(
    const base::DictValue& event) {
  std::optional<workspace::SavedTarget> target = ParseSavedTarget(event);
  const std::string* name = event.FindString("name");
  if (target && name) {
    HandleSavedRenamed(std::move(*target), *name, /*expect_folder=*/true);
  }
}

void TangentBrowserView::OnEventSavedTabRenamed(
    const base::DictValue& event) {
  std::optional<workspace::SavedTarget> target = ParseSavedTarget(event);
  const std::string* name = event.FindString("name");
  if (target && name) {
    HandleSavedRenamed(std::move(*target), *name, /*expect_folder=*/false);
  }
}

void TangentBrowserView::OnEventSavedTabMovedToFolder(
    const base::DictValue& event) {
  std::optional<workspace::SavedTarget> target = ParseSavedTarget(event);
  const std::string* folder_id = event.FindString("folder_id");
  const std::optional<InsertAnchor> anchor =
      ParseInsertAnchor(event, "before_saved_id");
  if (target && folder_id && anchor) {
    HandleSavedTabMovedToFolder(std::move(*target), *folder_id,
                                SavedInsertBefore(*anchor));
  }
}

void TangentBrowserView::OnEventReadingListAdd(const base::DictValue&) {
  // Save the window's active tab (its own profile) to the reading list.
  HandleReadingListAdd();
}

void TangentBrowserView::OnEventReadingListOpen(const base::DictValue& event) {
  if (const std::string* url = event.FindString("url")) {
    HandleReadingListOpen(*url);
  }
}

void TangentBrowserView::OnEventReadingListRemove(
    const base::DictValue& event) {
  if (const std::string* url = event.FindString("url")) {
    HandleReadingListRemove(*url);
  }
}

void TangentBrowserView::OnEventReadingListMarkRead(
    const base::DictValue& event) {
  const std::string* url = event.FindString("url");
  std::optional<bool> read = event.FindBool("read");
  if (url && read) {
    HandleReadingListMarkRead(*url, *read);
  }
}

void TangentBrowserView::HandleSpaceThemeChanged(const base::DictValue& event) {
  const std::string* space_id = event.FindString("space_id");
  const base::ListValue* colors = event.FindList("colors");
  std::optional<double> grain = event.FindDouble("grain");
  std::optional<int> appearance = event.FindInt("appearance");
  std::optional<double> translucency = event.FindDouble("translucency");
  // Parse only; WorkspaceState::IsValidSpaceTheme judges the values.
  // The sidebar always sends at least one color; an empty list is a
  // malformed event, not a theme.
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

void TangentBrowserView::OnEventTabRenameRequested(
    const base::DictValue& event) {
  // GPUI tab context-menu "Rename" click: open the inline editor seeded with
  // this tab's current effective title. Mirrors kSpaceMenuRename's focus
  // handoff. GPUI replies with {"type":"tab_renamed", tab_id, name} on commit
  // and {"type":"rename_ended"} on commit/cancel/blur (rename_ended is shared
  // with space rename).
  if (std::optional<workspace::TabTarget> command = ParseTabTarget(event)) {
    const auto target = TangentWorkspaceService::GetInstance()->Resolve(*command);
    if (target) {
      BeginTabRenameGpuiMac(
          gpui_handle_, command->tab_id.value(), command->profile_key.value());
      GrabKeyboardForGpui();
    }
  }
}

void TangentBrowserView::OnEventTabRenamed(const base::DictValue& event) {
  // Commit against the exact committed host and stable tab UUID (or erase it
  // when empty so the live page title is shown again).
  std::optional<workspace::TabTarget> command = ParseTabTarget(event);
  const std::string* name = event.FindString("name");
  if (command && name) {
    const base::Uuid uuid = ParseTabUuid(command->tab_id.value());
    const auto target = TangentWorkspaceService::GetInstance()->Resolve(*command);
    if (target) {
      const std::string key = ProfileScopedProjectionKey(
          command->profile_key.value(), uuid.AsLowercaseString());
      if (name->empty()) {
        TabCustomTitles().erase(key);
      } else {
        TabCustomTitles()[key] = base::UTF8ToUTF16(*name);
      }
      SyncTabsToAllWindows();
    }
  }
}

void TangentBrowserView::OnEventRenameEnded(const base::DictValue&) {
  // The inline rename editor closed (commit/cancel/blur); there is no palette
  // autocomplete to stop here.
  ReleaseKeyboardFromGpui();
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
  UpdateGpuiMouseIntercept();
}

void TangentBrowserView::OnEventSidebarResizeEnded(const base::DictValue&) {
  sidebar_resizing_ = false;
  UpdateGpuiMouseIntercept();
}

void TangentBrowserView::OnEventTransientUiOpened(const base::DictValue&) {
  gpui_transient_ui_open_ = true;
  UpdateGpuiMouseIntercept();
}

void TangentBrowserView::OnEventTransientUiClosed(const base::DictValue&) {
  gpui_transient_ui_open_ = false;
  UpdateGpuiMouseIntercept();
}

void TangentBrowserView::OnEventSiteMenuGlass(const base::DictValue& event) {
#if BUILDFLAG(IS_MAC)
  const bool visible = event.FindBool("visible").value_or(false);
  const gfx::RectF rect(
      event.FindDouble("x").value_or(0.0), event.FindDouble("y").value_or(0.0),
      event.FindDouble("w").value_or(0.0), event.FindDouble("h").value_or(0.0));
  const double corner_radius = event.FindDouble("corner_radius").value_or(0.0);

  // HYBRID backdrop: the AppKit panel cannot sample
  // Chromium's remote-CAContext web content, so overlays over a page showed
  // the page SHARP through their tint. Captured page frames streamed into
  // GPUI supply the in-window page blur (the shader path predating the
  // panel); they paint only over the web-content region, so the panel keeps
  // supplying glass everywhere the GPUI layer stays transparent (sidebar
  // slack, desktop show-through). Frame clear on hide only — clearing while
  // visible would flash the sharp page before the first capture arrives.
  // START ONLY ON THE VISIBILITY TRANSITION. This event also fires on every
  // GEOMETRY change (the palette re-pushes its rect as its row count grows or
  // shrinks), and TangentContentFrameCapturer::Start() calls Stop() and
  // builds a NEW video capturer — so restarting here dropped the captured
  // page frame until the new capturer delivered, which read as the palette
  // flickering off and back on every time its entry count changed
  //. Geometry updates must leave a running capture alone; the
  // active-tab-change path re-targets it separately.
  if (visible) {
    if (!content_frame_capturer_ || !content_frame_capturer_->IsCapturing()) {
      StartContentFrameCapture();
    }
  } else {
    StopContentFrameCapture();
    WindowSetContentFrameGpuiMac(gpui_handle_, nullptr);
  }
  WindowSetOverlayGlassGpuiMac(gpui_handle_, visible, rect, corner_radius);
#endif
}

void TangentBrowserView::OnEventNavigate(const base::DictValue& event) {
  const std::string* target = event.FindString("target");
  const std::string* input = event.FindString("input");
  if (target && input) {
    HandleNavigate(*target, *input);
  }
}

// The nav-action family acts directly on the committed display contents.
// Every logical space is presenter-backed, including spaces sharing the
// viewport shell's profile; a missing transplant is a disabled/pending state,
// never permission to run a chrome::* helper against browser().

void TangentBrowserView::OnEventNavBack(const base::DictValue&) {
  content::WebContents* contents = EffectivePageWebContents();
  if (contents && contents->GetController().CanGoBack()) {
    contents->GetController().GoBack();
    SyncTabsToGpui();
  }
}

void TangentBrowserView::OnEventNavForward(const base::DictValue&) {
  content::WebContents* contents = EffectivePageWebContents();
  if (contents && contents->GetController().CanGoForward()) {
    contents->GetController().GoForward();
    SyncTabsToGpui();
  }
}

void TangentBrowserView::OnEventNavReload(const base::DictValue&) {
  content::WebContents* active = EffectivePageWebContents();
  if (!active) {
    return;
  }
  if (active->IsLoading()) {
    active->Stop();
  } else {
    active->GetController().Reload(content::ReloadType::NORMAL,
                                   /*check_for_repost=*/true);
  }
  SyncTabsToGpui();
}

void TangentBrowserView::OnEventPeekDismissed(
    const base::DictValue& event) {
  if (std::optional<workspace::PeekCommandTarget> target =
          ParsePeekCommandTarget(event, viewport_id_)) {
    TangentWorkspaceService::GetInstance()->DismissPeek(std::move(*target));
  }
}

void TangentBrowserView::OnEventPeekPromoted(
    const base::DictValue& event) {
  if (std::optional<workspace::PeekCommandTarget> target =
          ParsePeekCommandTarget(event, viewport_id_)) {
    TangentWorkspaceService::GetInstance()->PromotePeek(std::move(*target));
  }
}

content::NavigationController* TangentBrowserView::AttachedPeekController(
    const base::DictValue& event) {
  const std::optional<workspace::PeekCommandTarget> command =
      ParsePeekCommandTarget(event, viewport_id_);
  const std::optional<workspace::PeekCommandTarget> attached =
      AttachedPeekCommandTarget();
  if (!command || !attached ||
      command->resource_target() != attached->resource_target()) {
    return nullptr;
  }
  TransplantController* transplant = transplant_controller_.get();
  PeekOverlayPresenter* presenter =
      transplant ? transplant->peek_presenter() : nullptr;
  if (!presenter || !presenter->is_attached()) {
    return nullptr;
  }
  content::WebContents* contents = presenter->target().contents;
  return contents ? &contents->GetController() : nullptr;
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

void TangentBrowserView::OnEventZoomReset(const base::DictValue&) {
  // Click on the GPUI per-site zoom indicator resets the active tab to 100%
  // (Cmd+0 equivalent). Chromium persists the reset per-host via HostZoomMap.
  if (content::WebContents* contents = EffectivePageWebContents()) {
    zoom::PageZoom::Zoom(contents, content::PAGE_ZOOM_RESET);
  }
}

void TangentBrowserView::OnEventReaderToggle(const base::DictValue&) {
  HandleReaderToggle();
}

void TangentBrowserView::HandleReaderToggle() {
  // Reader mode: distill the active tab into the chrome-distiller:// reading
  // view, or exit back to the article. Operates on the EFFECTIVE active
  // contents so a transplanted cross-profile tab toggles correctly (mirror
  // nav_back/nav_forward, but those key off browser(); reader must not).
  content::WebContents* wc = EffectivePageWebContents();
  if (!wc) {
    return;
  }
  if (dom_distiller::url_utils::IsDistilledPage(wc->GetVisibleURL())) {
    // Exit: prefer Back (the enter was a normal navigation, so the article
    // is the prior entry); otherwise reconstruct + load the original URL.
    content::NavigationController& controller = wc->GetController();
    if (controller.CanGoBack()) {
      controller.GoBack();
    } else {
      GURL original = dom_distiller::url_utils::GetOriginalUrlFromDistillerUrl(
          wc->GetVisibleURL());
      if (original.is_valid()) {
        controller.LoadURLWithParams(
            content::NavigationController::LoadURLParams(original));
      }
    }
  } else {
    // Enter: distill, navigating to the viewer only on success so a
    // non-distillable page never lands on an empty reader view.
    DistillCurrentPageAndViewIfSuccessful(wc, base::DoNothing());
  }
  // Button state re-syncs here immediately and again when the resulting
  // navigation commits (model observer path).
  SyncTabsToGpui();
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
  if (target && favorite) {
    HandleTabFavoriteSet(std::move(*target), *favorite);
  }
}

void TangentBrowserView::OnEventTabContextRequested(
    const base::DictValue& event) {
  if (std::optional<workspace::TabTarget> target = ParseTabTarget(event)) {
    // Deferred: native menus pump a nested run loop (see
    // OnEventSpaceMenuRequested).
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&TangentBrowserView::ShowTabContextMenu,
                                  weak_factory_.GetWeakPtr(),
                                  std::move(*target)));
  }
}

void TangentBrowserView::OnEventTabMuteToggled(const base::DictValue& event) {
  if (std::optional<workspace::TabTarget> target = ParseTabTarget(event)) {
    HandleTabMuteToggled(std::move(*target));
  }
}

void TangentBrowserView::OnEventSplitCreate(const base::DictValue& event) {
  if (std::optional<workspace::TabTarget> target = ParseTabTarget(event)) {
    HandleSplitCreate(std::move(*target));
  }
}

void TangentBrowserView::OnEventSplitClose(const base::DictValue& event) {
  if (std::optional<workspace::TabTarget> target = ParseTabTarget(event)) {
    HandleSplitClose(std::move(*target));
  }
}

void TangentBrowserView::OnEventGeneralCommand(const base::DictValue& event) {
  if (const std::string* command = event.FindString("command")) {
    if (*command == "copy_url") {
      if (content::WebContents* contents = EffectivePageWebContents()) {
        ui::ScopedClipboardWriter writer(ui::ClipboardBuffer::kCopyPaste);
        writer.WriteText(
            base::UTF8ToUTF16(TangentDisplayUrl(contents->GetVisibleURL())));
      }
    } else if (*command == "find") {
      if (Browser* owner = EffectivePageCommandBrowser()) {
        chrome::ExecuteCommand(owner, IDC_FIND);
      }
    } else if (*command == "devtools") {
      if (Browser* owner = EffectivePageCommandBrowser()) {
        // Use Chromium's regular command funnel, identical to Cmd+Option+I.
        // BrowserForUnhandledCommand keeps this on the displayed tab's
        // physical owner (space or favorites host); the DevTools controller
        // forces that internal owner into an independent undocked window.
        chrome::ExecuteCommand(owner, IDC_DEV_TOOLS);
      }
    } else if (*command == "print") {
      if (Browser* owner = EffectivePageCommandBrowser()) {
        chrome::ExecuteCommand(owner, IDC_PRINT);
      }
    }
  }
}

void TangentBrowserView::OnEventExtensionsManage(const base::DictValue&) {
  HandleNavigate("new_tab", "chrome://extensions");
}

void TangentBrowserView::OnEventSiteSettingsRequested(
    const base::DictValue& event) {
  HandleSiteSettingsRequested(event);
}

void TangentBrowserView::OnEventExtensionContextRequested(
    const base::DictValue& event) {
  if (const std::string* id = event.FindString("id")) {
    // Deferred: native menus pump a nested run loop (see
    // OnEventSpaceMenuRequested).
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&TangentBrowserView::ShowExtensionContextMenu,
                                  weak_factory_.GetWeakPtr(), *id));
  }
}

void TangentBrowserView::OnEventExtensionPinToggled(
    const base::DictValue& event) {
#if BUILDFLAG(ENABLE_EXTENSIONS)
  const std::string* id = event.FindString("id");
  Profile* profile = DisplayedProfile();
  ToolbarActionsModel* model =
      profile ? ToolbarActionsModel::Get(profile) : nullptr;
  if (!id || !model || !model->HasAction(*id) ||
      model->IsActionForcePinned(*id)) {
    return;
  }
  model->SetActionVisibility(*id, !model->IsActionPinned(*id));
#endif
}

void TangentBrowserView::OnEventHistoryOpened(const base::DictValue&) {
  // History browse panel opened: grab keys + island mouse, then run the
  // initial empty-query fetch.
#if BUILDFLAG(IS_MAC)
  if (gpui_handle_) {
    GrabKeyboardForGpui();
  }
#endif
  if (history_controller_) {
    history_controller_->HandleHistoryQuery(std::string());
  }
}

void TangentBrowserView::OnEventHistoryClosed(const base::DictValue&) {
  // Panel closed: cancel any in-flight HistoryService query (the
  // StopPaletteAutocomplete precedent) and release keys. Focus returns to the
  // active web contents.
  if (history_controller_) {
    history_controller_->CancelPendingQuery();
  }
  ReleaseKeyboardFromGpui();
}

void TangentBrowserView::OnEventHistoryQuery(const base::DictValue& event) {
  const std::string* text = event.FindString("text");
  if (text && history_controller_) {
    history_controller_->HandleHistoryQuery(*text);
  }
}

void TangentBrowserView::OnEventHistoryOpen(const base::DictValue& event) {
  const std::string* url = event.FindString("url");
  if (url && history_controller_) {
    history_controller_->HandleHistoryOpen(*url);
  }
}

void TangentBrowserView::OnEventHistoryDelete(const base::DictValue& event) {
  const std::string* url = event.FindString("url");
  if (url && history_controller_) {
    history_controller_->HandleHistoryDelete(*url);
  }
}

void TangentBrowserView::OnEventDownloadsOpened(const base::DictValue&) {
  // Downloads library panel opened: grab keys + island mouse (mirror
  // history_opened), then push the full list.
#if BUILDFLAG(IS_MAC)
  if (gpui_handle_) {
    GrabKeyboardForGpui();
  }
#endif
  if (downloads_controller_) {
    downloads_controller_->HandleDownloadsQuery(std::string());
  }
}

void TangentBrowserView::OnEventDownloadsClosed(const base::DictValue&) {
  // Panel closed: release keys (mirror history_closed). GetAllDownloads is
  // synchronous, so there is no in-flight query to cancel.
  ReleaseKeyboardFromGpui();
}

void TangentBrowserView::OnEventDownloadsQuery(const base::DictValue& event) {
  const std::string* query = event.FindString("query");
  if (query && downloads_controller_) {
    downloads_controller_->HandleDownloadsQuery(*query);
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

void TangentBrowserView::OnEventWindowDragZones(const base::DictValue& event) {
  // GPUI derives the window-drag dead zones from real chrome layout every
  // paint and pushes them (deduped) only on change. The zones feed the VIEWS
  // hit test, not the host NSView: BridgedContentView::hitTest consults the
  // views layer FIRST and returns itself for the whole chrome region without
  // ever descending to its NSView subviews — an NSView-side claim is dead
  // code there (proven at runtime: zones present on the view, hitTest never
  // consulted). Returning HTCAPTION from NonClientHitTest instead makes
  // BridgedContentView report kDraggableBackground and return nil, handing
  // the press to AppKit as a NATIVE window drag, with the double-click
  // titlebar action handled upstream in NativeWidgetMacNSWindow::sendEvent —
  // the exact mechanism PWA `app-region: drag` regions use. Rects arrive in
  // top-down logical points, which is already this full-window BrowserView's
  // coordinate space. An empty or missing list clears every zone
  // (fullscreen, overlays open, layout mid-animation).
  window_drag_zones_.clear();
  if (const base::ListValue* list = event.FindList("zones")) {
    window_drag_zones_.reserve(list->size());
    for (const base::Value& value : *list) {
      const base::DictValue* zone = value.GetIfDict();
      if (!zone) {
        continue;
      }
      std::optional<double> x = zone->FindDouble("x");
      std::optional<double> y = zone->FindDouble("y");
      std::optional<double> w = zone->FindDouble("w");
      std::optional<double> h = zone->FindDouble("h");
      if (!x || !y || !w || !h) {
        continue;
      }
      window_drag_zones_.emplace_back(*x, *y, *w, *h);
    }
  }
  if (VLOG_IS_ON(1)) {
    std::string all;
    for (const gfx::RectF& zone : window_drag_zones_) {
      all += zone.ToString() + " | ";
    }
    VLOG(1) << "window_drag_zones applied count=" << window_drag_zones_.size()
            << " [" << all << "]";
  }
}

void TangentBrowserView::OnEventSurfaceAction(const base::DictValue& event) {
  // {"type":"surface_action","id":"<u64 decimal>","action":"allow"|...,
  //  "choices":["<u64 decimal>",...]?,
  //  "credentials":{"username":"...","password":"..."}?, "query":"..."?}.
  // Ids and keys travel as strings so they round-trip exactly; anything
  // malformed is hostile input and dropped. Credentials and find queries are
  // never logged.
  const std::string* id_text = event.FindString("id");
  const std::string* action = event.FindString("action");
  uint64_t id = 0;
  if (!id_text || !action || !base::StringToUint64(*id_text, &id) ||
      !surfaces_controller_) {
    VLOG(1) << "surface_action: malformed event dropped";
    return;
  }
  std::vector<uint64_t> choices;
  if (const base::Value* raw = event.Find("choices")) {
    const base::ListValue* list = raw->GetIfList();
    if (!list) {
      VLOG(1) << "surface_action: malformed choices dropped";
      return;
    }
    for (const base::Value& entry : *list) {
      uint64_t key = 0;
      if (!entry.is_string() || !base::StringToUint64(entry.GetString(), &key)) {
        VLOG(1) << "surface_action: malformed choice dropped";
        return;
      }
      choices.push_back(key);
    }
  }
  std::optional<surfaces::Credentials> credentials;
  if (const base::Value* raw = event.Find("credentials")) {
    const base::DictValue* dict = raw->GetIfDict();
    const std::string* username = dict ? dict->FindString("username") : nullptr;
    const std::string* password = dict ? dict->FindString("password") : nullptr;
    if (!username || !password) {
      VLOG(1) << "surface_action: malformed credentials dropped";
      return;
    }
    credentials = surfaces::Credentials{base::UTF8ToUTF16(*username),
                                        base::UTF8ToUTF16(*password)};
  }
  std::optional<surfaces::FindQuery> query;
  if (const base::Value* raw = event.Find("query")) {
    if (!raw->is_string()) {
      VLOG(1) << "surface_action: malformed query dropped";
      return;
    }
    query = surfaces::FindQuery{base::UTF8ToUTF16(raw->GetString())};
  }
  surfaces_controller_->HandleSurfaceAction(id, *action, std::move(choices),
                                            std::move(credentials),
                                            std::move(query));
}

void TangentBrowserView::OnEventInputClaims(const base::DictValue& event) {
  // {"type":"input_claims","zones":[{x,y,w,h},...]} in top-down logical
  // points over the whole window — the host NSView's hit-test space. Unlike
  // window drag zones (a views-layer HTCAPTION answer), these must be claimed
  // in the NSView hitTest: over the island the web-content NSView would
  // otherwise take the press before the views tree is consulted.
#if BUILDFLAG(IS_MAC)
  std::vector<gfx::RectF> claims;
  if (const base::ListValue* list = event.FindList("zones")) {
    claims.reserve(list->size());
    for (const base::Value& value : *list) {
      const base::DictValue* zone = value.GetIfDict();
      if (!zone) {
        continue;
      }
      std::optional<double> x = zone->FindDouble("x");
      std::optional<double> y = zone->FindDouble("y");
      std::optional<double> w = zone->FindDouble("w");
      std::optional<double> h = zone->FindDouble("h");
      if (!x || !y || !w || !h || *w <= 0 || *h <= 0) {
        continue;
      }
      claims.emplace_back(*x, *y, *w, *h);
    }
  }
  if (gpui_handle_) {
    SetInputClaimsGpuiMac(gpui_handle_, claims);
  }
#endif
}

int TangentBrowserView::NonClientHitTest(const gfx::Point& point) {
  // `point` arrives in BrowserView coordinates (top-down DIP) — the same
  // space GPUI's zone rects are expressed in (the GPUI layer fills this
  // view). Interactive-element precedence is guaranteed upstream of here:
  // GPUI computes the zones as the COMPLEMENT of interactive chrome and
  // pushes them empty whenever any overlay, gesture, or animation is live.
  for (const gfx::RectF& zone : window_drag_zones_) {
    if (zone.Contains(gfx::PointF(point))) {
      return HTCAPTION;
    }
  }
  return BrowserView::NonClientHitTest(point);
}

void TangentBrowserView::OnEventPipToggle(const base::DictValue&) {
  // Palette "Picture in Picture": pop the active tab's playing video into
  // the native PiP window, or dismiss an open one. MediaSession's manual
  // enter path needs no JS gesture (the media-controls button's own route,
  // media_session_impl.cc:1299) and works with the native chrome
  // suppressed — VideoOverlayWindowViews is its own top-level Widget.
  HandlePipToggle();
}

void TangentBrowserView::OnEventMediaControl(const base::DictValue& event) {
  std::optional<workspace::TabTarget> target = ParseTabTarget(event);
  const std::string* control = event.FindString("control");
  if (target && control && media_controller_ &&
      TangentWorkspaceService::GetInstance()->Resolve(*target)) {
    media_controller_->Control(target->profile_key.value(),
                               target->tab_id.value(), *control);
  }
}

void TangentBrowserView::OnEventMediaTabSelected(const base::DictValue& event) {
  std::optional<workspace::TabTarget> target = ParseTabTarget(event);
  if (!target || viewport_id_.empty()) {
    return;
  }

  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const auto resolved = service->Resolve(*target);
  if (!resolved) {
    return;
  }
  std::string target_space;
  if (resolved.space_id) {
    target_space = resolved.space_id->value();
  }

  // Favorite instances live in a per-profile favorites host rather than a
  // space host. Prefer the current space when it has that profile, otherwise
  // the first catalog space bound to it; the final tab selection still goes
  // through HandleTabSelected/workspace authority.
  if (target_space.empty()) {
    const workspace::WorkspaceSnapshot snapshot = service->CatalogSnapshot();
    if (resolved.is_favorite) {
      const std::optional<workspace::SpaceRecord> current =
          service->FindSpace(ActiveSpaceIdString());
      if (current && current->profile_key == target->profile_key) {
        target_space = current->id.value();
      } else {
        for (const workspace::SpaceRecord& space : snapshot.spaces) {
          if (space.profile_key == target->profile_key) {
            target_space = space.id.value();
            break;
          }
        }
      }
    }
  }

  if (target_space.empty() || target_space == ActiveSpaceIdString()) {
    HandleTabSelected(std::move(*target));
    return;
  }
  service->SelectSpace(
      viewport_id_, target_space,
      base::BindOnce(
          [](base::WeakPtr<TangentBrowserView> view,
             workspace::TabTarget target,
             workspace::SelectionOutcome outcome) {
            if (view && outcome == workspace::SelectionOutcome::kCommitted) {
              view->HandleTabSelected(std::move(target));
            }
          },
          weak_factory_.GetWeakPtr(), std::move(*target)));
}

void TangentBrowserView::HandleTabSelected(workspace::TabTarget target) {
  const base::Uuid tab_uuid = ParseTabUuid(target.tab_id.value());
  if (!tab_uuid.is_valid() || viewport_id_.empty() ||
      browser()->IsDeleteScheduled() ||
      browser()->capabilities()->IsAttemptingToCloseBrowser()) {
    return;
  }

  // One entry point: the workspace service's SelectTab op. The coordinator serializes the checked
  // native attach, records this viewport's displayed tab, and — when this
  // viewport is focused — activates the tab in the host model (host
  // activation follows focus). Never a direct host ActivateTabAt or native
  // re-parent here.
  TangentWorkspaceService::GetInstance()->SelectTab(
      viewport_id_, std::move(target),
      base::BindOnce(&TangentBrowserView::OnTabSelectionFinished,
                     weak_factory_.GetWeakPtr(), tab_uuid.AsLowercaseString()));
}

void TangentBrowserView::OnTabSelectionFinished(
    const std::string& tab_id,
    workspace::TabSelectionOutcome outcome) {
  switch (outcome) {
    case workspace::TabSelectionOutcome::kSelected:
      // The projection sink already ran the displayed-tab fan-out.
      return;
    case workspace::TabSelectionOutcome::kClaimedByOtherViewport: {
      // The transfer reducer consumes claimed selections. Retain the enum
      // value as a defensive outcome, but never turn a claim race into a
      // focus-the-other-window policy again.
      LOG(ERROR) << "Tangent: transfer unexpectedly left tab claimed "
                 << tab_id;
      return;
    }
    case workspace::TabSelectionOutcome::kInvalidRequest:
    case workspace::TabSelectionOutcome::kPresentationFailed:
      // Fail closed: the previous displayed tab (logical and native) is
      // unchanged.
      VLOG(1) << "Tangent: tab selection failed for " << tab_id
              << " outcome=" << static_cast<int>(outcome);
      return;
  }
}

void TangentBrowserView::HandleNavigate(const std::string& target,
                                        const std::string& input) {
  // Classify like the omnibox: URLs navigate, everything else searches with
  // the default engine.
  GURL url = TangentNavigationUrl(input);
  if (!url.is_valid()) {
    Profile* profile = DisplayedProfile();
    if (profile) {
      AutocompleteClassifier* classifier =
          AutocompleteClassifierFactory::GetForProfile(profile);
      if (classifier) {
        AutocompleteMatch match;
        classifier->Classify(base::UTF8ToUTF16(input), /*prefer_keyword=*/false,
                             /*allow_exact_keyword_match=*/false,
                             metrics::OmniboxEventProto::OTHER, &match,
                             nullptr);
        url = match.destination_url;
      }
    }
  }
  if (!url.is_valid()) {
    url = url_formatter::FixupURL(input, std::string());
  }
  if (!url.is_valid()) {
    return;
  }
  OpenGpuiUrl(target, url);
}

void TangentBrowserView::OpenGpuiUrl(const std::string& target,
                                     const GURL& url) {
  const std::string space_id = ActiveSpaceIdString();
  const std::optional<workspace::SpaceRecord> space =
      TangentWorkspaceService::GetInstance()->FindSpace(space_id);
  if (!space) {
    return;
  }

  const bool has_transplant =
      transplant_controller_ && transplant_controller_->has_transplant();
  const DisplayContext display = CommittedDisplayContext(
      BrowserForInterface(browser()), viewport_id_, space_id);
  Browser* owner = display.owner_browser;
  if (has_transplant &&
      transplant_controller_->transplanted_contents() !=
          TangentWorkspaceService::GetInstance()->DisplayedContents(
              viewport_id_)) {
    // The attachment disagrees with the recorded displayed tab (stale/
    // pending) — never route a URL into it. Phase 2 note: this replaces the
    // cached-home comparison, which also wrongly nulled `owner` for a
    // displayed FAVORITE (home == favorites host != owner), sending
    // URL opens to a new tab instead of navigating the favorite.
    owner = nullptr;
  }
  if (owner && (owner->IsDeleteScheduled() ||
                owner->capabilities()->IsAttemptingToCloseBrowser() ||
                !ProfileOwnsRuntimeKey(owner->GetProfile(),
                                       space->profile_key.value()))) {
    owner = nullptr;
  }

  if (target != "new_tab" && owner &&
      owner->tab_strip_model()->GetActiveWebContents()) {
    if (has_transplant) {
      transplant_controller_->LoadInCurrent(url);
    } else {
      owner->OpenGURL(url, WindowOpenDisposition::CURRENT_TAB);
    }
    return;
  }

  // New tabs require the committed permanent space host. Missing ownership is
  // an invariant failure; never guess a shell or parking Browser.
  if (owner) {
    MaterializeGpuiUrlInSpace(owner, space_id, url, base::Uuid());
    return;
  }
  LOG(ERROR) << "Cannot materialize URL: committed space has no host "
             << space_id;
}

void TangentBrowserView::MaterializeGpuiUrlInSpace(
    Browser* owner,
    const std::string& space_id,
    const GURL& url,
    const base::Uuid& saved_guid) {
  const std::optional<workspace::SpaceRecord> space =
      TangentWorkspaceService::GetInstance()->FindSpace(space_id);
  if (!owner || !space || !url.is_valid() || owner->IsDeleteScheduled() ||
      owner->capabilities()->IsAttemptingToCloseBrowser() ||
      !ProfileOwnsRuntimeKey(owner->GetProfile(), space->profile_key.value())) {
    LOG(ERROR) << "Rejected new-tab materialization with mismatched space "
               << space_id;
    return;
  }

  // Snapshot the durable binding before AddTabAt. It owns identity while the
  // tab is unloaded; rematerialization must restore that UUID, not allocate a
  // new identity and rewrite a live-tab registry. Favorite rows never
  // materialize here: the row resolve below reroutes them into the
  // per-profile FAVORITES host.
  base::Uuid tab_uuid;
  if (saved_guid.is_valid()) {
    TangentSavedTabBridge* bridge =
        TangentSavedTabBridge::GetForProfile(owner->GetProfile());
    const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
    std::optional<TangentSavedTabBridge::Row> row =
        bridge ? bridge->RowForSavedId(space_uuid, saved_guid) : std::nullopt;
    if (!row || !row->tab_id.is_valid()) {
      LOG(ERROR) << "Cannot materialize Saved row without durable identity";
      return;
    }
    if (row->is_favorite) {
      // Birth invariant: a favorite row
      // must never materialize into a space host. Upstream routing already
      // branches favorites into MaterializeOrActivateFavorite; enforcing it
      // here makes a space-host favorite birth impossible for any caller.
      VLOG(1) << "Tangent: favorite row " << saved_guid
              << " reached space materialization; rerouting to the "
                 "FAVORITES host";
      MaterializeOrActivateFavorite(*row, owner->GetProfile());
      return;
    }
    tab_uuid = row->tab_id;
    const TangentWorkspaceService::ResolvedTabTarget live =
        FindProfileLiveTab(owner->GetProfile(), tab_uuid);
    if (live) {
      if (!live.is_favorite && live.host == owner) {
        HandleTabSelected(TabTargetForContents(live.contents));
        return;
      }
      if (live.is_favorite) {
        TangentWorkspaceService::GetInstance()->SetFavorite(
            SavedTargetForRow(owner->GetProfile(), space_uuid, *row),
            tab_uuid.AsLowercaseString(), /*favorite=*/false,
            base::BindOnce(
                [](base::WeakPtr<TangentBrowserView> view,
                   workspace::TabTarget resolved_tab,
                   workspace::FavoriteMutationOutcome outcome) {
                  if (view &&
                      outcome ==
                          workspace::FavoriteMutationOutcome::kCommitted) {
                    view->HandleTabSelected(std::move(resolved_tab));
                  }
                },
                weak_factory_.GetWeakPtr(), TabTargetForContents(live.contents)));
        return;
      }
      LOG(ERROR) << "tangent-diag: saved row " << saved_guid
                 << " is live in a different space; refusing duplicate birth";
      return;
    }
  }

  content::WebContents* contents = nullptr;
  if (saved_guid.is_valid()) {
    sessions::SerializedNavigationEntry navigation;
    navigation.set_index(0);
    navigation.set_virtual_url(url);
    navigation.set_transition_type(ui::PAGE_TRANSITION_AUTO_BOOKMARK);
    navigation.set_is_restored(true);
    std::vector<sessions::SerializedNavigationEntry> navigations;
    navigations.push_back(std::move(navigation));
    std::map<std::string, std::string> extra_data;
    extra_data.emplace(std::string(TangentTabId::kExtraDataKey),
                       tab_uuid.AsLowercaseString());
    // Favorites no longer pin: favorite membership/order is the Favorites
    // folder walk, and the host's native pinned prefix is decoupled from it.
    contents = chrome::AddRestoredTab(
        owner, navigations, owner->tab_strip_model()->count(),
        /*selected_navigation=*/0, /*extension_app_id=*/std::string(),
        /*group=*/std::nullopt, /*select=*/true,
        /*pin=*/false, base::TimeTicks(), base::Time(),
        /*session_storage_namespace=*/nullptr,
        sessions::SerializedUserAgentOverride(), extra_data,
        /*from_session_restore=*/false,
        /*is_active_browser=*/std::nullopt);
  } else {
    chrome::AddTabAt(owner, url, /*index=*/-1, /*foreground=*/true);
    contents = owner->tab_strip_model()->GetActiveWebContents();
  }
  if (!contents || Profile::FromBrowserContext(contents->GetBrowserContext()) !=
                       owner->GetProfile()) {
    LOG(ERROR) << "New tab has no profile-consistent WebContents for space "
               << space_id;
    return;
  }

  if (saved_guid.is_valid()) {
    const base::Uuid* restored_id = TangentTabId::Get(contents);
    if (!restored_id || *restored_id != tab_uuid) {
      owner->tab_strip_model()->CloseWebContentsAt(
          owner->tab_strip_model()->GetIndexOfWebContents(contents),
          TabCloseTypes::CLOSE_NONE);
      LOG(ERROR) << "Failed to restore Saved tab stable identity";
      return;
    }
    // No unloaded-favorite bit to clear: folder membership already encodes
    // favorite state, and it is unchanged by materialization.
  } else {
    TangentTabId::GetOrCreate(contents);
  }
  // Present the created tab through an EXPLICIT selection, never the
  // refresh: a focused viewport displaying a FAVORITE deliberately keeps
  // the favorite across refreshes (the reducer carve-out), so a
  // refresh-presented creation never appears while a favorite is displayed
  //. A user-initiated creation IS the doctrine's
  // "explicit selection" that legitimately leaves the favorite

  if (TangentTabId::Get(contents)) {
    HandleTabSelected(TabTargetForContents(contents));
  } else {
    ReconcileCommittedPresentationFromHost();
  }
  SyncTabsToAllWindows();
  SyncSavedTabsToAllWindows();
}

void TangentBrowserView::EnterGhostMode(
    const std::string& profile_key,
    const std::string& tab_uuid,
    const std::string& title,
    const std::vector<uint8_t>& favicon_png) {
#if BUILDFLAG(IS_MAC)
  // Without a live GPUI bridge there is no ghost UI and no bring-back button;
  // keeping the empty window open would strand an invisible zombie that
  // ShouldKeepEmptyWindowOpen never lets close. Let the donor close normally.
  if (!gpui_handle_) {
    return;
  }
  ghost_active_ = true;
  WindowSetRemoteActiveGpuiMac(gpui_handle_, profile_key, tab_uuid, title,
                               favicon_png);
  // The ghost's bring-back button lives in the (otherwise empty) content
  // region. Its input rides the views tree, NOT AppKit interception: with
  // the tab detached there is no web-content NSView to swallow events, and
  // OnMouseEvent/OnMouseMoved forward content-region events while
  // ghost_active_. Drop contents_container out of hit-testing so moves
  // (which never bubble off children) target this view directly — that is
  // what makes the button's hover state work too.
  if (contents_container()) {
    contents_container()->SetCanProcessEventsWithinSubtree(false);
  }
  UpdateGpuiMouseIntercept();
#endif
}

void TangentBrowserView::SyncRemoteActiveOverlay() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_ || viewport_id_.empty()) {
    return;
  }
  TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();
  const workspace::ViewportRecord *viewport =
      service->state().FindViewport(workspace::ViewportId(viewport_id_));
  const workspace::DisplayedTab *remote =
      service->state().RemoteActiveTab(workspace::ViewportId(viewport_id_));
  if (!remote) {
    ClearGhostMode();
    return;
  }

  const std::optional<workspace::SpaceRecord> committed_space =
      service->FindSpace(viewport->committed_space_id->value());
  if (!committed_space) {
    ClearGhostMode();
    return;
  }

  Browser *owner = remote->is_favorite
                       ? service->FavoritesHostBrowser(viewport_id_)
                       : service->CommittedSpaceBrowser(viewport_id_);
  content::WebContents *contents =
      owner ? TangentTabId::FindInModel(
                  owner->tab_strip_model(),
                  base::Uuid::ParseLowercase(remote->tab_id.value()))
            : nullptr;
  std::string title =
      contents ? base::UTF16ToUTF8(contents->GetTitle()) : std::string();
  if (title.empty()) {
    title = "This tab";
  }
  std::vector<uint8_t> favicon_png;
  if (contents && favicon_controller_) {
    const std::optional<workspace::SpaceRecord> space =
        service->FindSpace(ActiveSpaceIdString());
    const bool dark_background = !space || space->theme_appearance == 0;
    favicon_png = favicon_controller_->HiResFaviconPngFor(
        Profile::FromBrowserContext(contents->GetBrowserContext()),
        contents->GetLastCommittedURL(), contents, dark_background);
    if (favicon_png.empty()) {
      if (content::NavigationEntry *entry =
              contents->GetController().GetVisibleEntry()) {
        const content::FaviconStatus &favicon = entry->GetFavicon();
        if (favicon.valid && !favicon.image.IsEmpty()) {
          favicon_png = FaviconPngForAppearance(favicon.image, dark_background);
        }
      }
    }
  }
  EnterGhostMode(committed_space->profile_key.value(), remote->tab_id.value(),
                 title, favicon_png);
#endif
}

void TangentBrowserView::ClearGhostMode() {
#if BUILDFLAG(IS_MAC)
  if (!ghost_active_) {
    return;
  }
  ghost_active_ = false;
  WindowClearGhostGpuiMac(gpui_handle_);
  if (contents_container()) {
    contents_container()->SetCanProcessEventsWithinSubtree(true);
  }
  UpdateGpuiMouseIntercept();
#endif
}

web_modal::WebContentsModalDialogHost*
TangentBrowserView::GetWebContentsModalDialogHost() {
  if (!modal_dialog_host_) {
    modal_dialog_host_ = std::make_unique<ModalDialogHost>(this);
  }
  return modal_dialog_host_.get();
}

std::unique_ptr<FindBar> TangentBrowserView::CreateFindBar() {
  return std::make_unique<surfaces::TangentFindBar>();
}

void TangentBrowserView::OnTabChangedAt(tabs::TabInterface* tab,
                                        TabChangeType change_type) {
  BrowserView::OnTabChangedAt(tab, change_type);
  // Intentionally includes headless space/favorites-host views. Their
  // BrowserView-owned strip subscription is the sole freshness gateway for
  // title, favicon, loading, and other per-tab changes. The process-wide
  // coalescer below bounds bursts without adding a second strip observer.
  SyncTabsToAllWindows();
}

void TangentBrowserView::OnTabPinnedStateChanged(tabs::TabInterface* tab,
                                                 int index) {
  BrowserView::OnTabPinnedStateChanged(tab, index);
  // Repopulate the pinned favicon grid the instant a tab's pin state flips,
  // even when pinning does not move it (which would not fire
  // OnTabStripModelChanged).
  SyncTabsToAllWindows();
}

void TangentBrowserView::HandleTabClosed(workspace::TabTarget command) {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const auto target = service->Resolve(command);
  if (!target) {
    return;
  }
  TabStripModel* model = target.host->tab_strip_model();
  const int index = model->GetIndexOfWebContents(target.contents);
  if (index == TabStripModel::kNoTab) {
    return;
  }
  // Detach before destruction. The host's deferred TabStripModel observer is
  // responsible for the single authoritative reconciliation onto the next
  // active tab or Landing; close commands do not duplicate that state machine.
  model->CloseWebContentsAt(index,
                            TabCloseTypes::CLOSE_USER_GESTURE |
                                TabCloseTypes::CLOSE_CREATE_HISTORICAL_TAB);
}

void TangentBrowserView::HandleTabFavoriteSet(workspace::TabTarget command,
                                              bool favorite) {
  const auto target = TangentWorkspaceService::GetInstance()->Resolve(command);
  if (!target || target.host->tab_strip_model()->GetIndexOfWebContents(
                     target.contents) == TabStripModel::kNoTab) {
    return;
  }
  // A favorite is a row in the profile's Favorites folder; SetFavorite MOVES
  // the tab's durable row between that folder and a space's folder. The
  // gesture states the result it wants: a toggle read the state back
  // here, so a drag meant to demote could promote. The host model's pinned
  // prefix is not a favorite fact and is never read.
  Profile* profile = target.host->GetProfile();
  TangentSavedTabBridge* bridge =
      profile ? TangentSavedTabBridge::GetForProfile(profile) : nullptr;
  // A favorite has no space of its own: it demotes into the space this
  // window shows. A space tab promotes from its own space.
  const std::string space_string =
      target.is_favorite
          ? TangentWorkspaceService::GetInstance()->CommittedSpaceId(
                viewport_id_)
          : (target.space_id ? target.space_id->value() : std::string());
  const base::Uuid space_id = base::Uuid::ParseLowercase(space_string);
  if (!bridge || !bridge->ready() || !space_id.is_valid()) {
    return;
  }
  const base::Uuid tab_uuid = TangentTabId::GetOrCreate(target.contents);
  std::optional<TangentSavedTabBridge::Row> row =
      bridge->RowForTabId(space_id, tab_uuid);
  const bool minted = !row && favorite;
  if (minted) {
    // No durable row yet: record one in the space's folder first
    // (HandleTabSaveRequested stamps the tab's UUID onto the new row), then
    // promote it below.
    HandleTabSaveRequested(command, /*before=*/std::nullopt);
    row = bridge->RowForTabId(space_id, tab_uuid);
  }
  if (!row || row->is_favorite == favorite) {
    return;
  }
  workspace::SavedTarget saved = SavedTargetForRow(profile, space_id, *row);
  TangentWorkspaceService::FavoriteMutationCallback compensation;
  if (minted) {
    // TM-15. That row exists only for this pin. A pin that does not commit
    // removes it again through the saved-row gateway; without this, a
    // failed favourite left the tab saved, which the user never asked for.
    compensation = base::BindOnce(
        [](workspace::SavedTarget minted_row, std::string tab_id,
           workspace::FavoriteMutationOutcome outcome) {
          if (outcome == workspace::FavoriteMutationOutcome::kCommitted) {
            return;
          }
          TangentWorkspaceService::GetInstance()->RemoveSavedRow(
              std::move(minted_row), tab_id,
              base::BindOnce([](workspace::FavoriteMutationOutcome removed) {
                if (removed != workspace::FavoriteMutationOutcome::kCommitted) {
                  LOG(ERROR) << "tangent-diag: the row minted for a failed "
                                "pin could not be removed";
                }
              }));
        },
        saved, tab_uuid.AsLowercaseString());
  }
  TangentWorkspaceService::GetInstance()->SetFavorite(
      std::move(saved), tab_uuid.AsLowercaseString(), favorite,
      std::move(compensation));
}

void TangentBrowserView::HandleTabMuteToggled(workspace::TabTarget command) {
  const auto target = TangentWorkspaceService::GetInstance()->Resolve(command);
  if (!target) {
    return;
  }
  target.contents->SetAudioMuted(!target.contents->IsAudioMuted());
  SyncTabsToAllWindows();
}

void TangentBrowserView::HandleTabReordered(
    workspace::TabTarget command,
    std::optional<workspace::TabId> before) {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const auto target = service->Resolve(command);
  TabStripModel* model = target ? target.host->tab_strip_model() : nullptr;
  content::WebContents* contents = target ? target.contents.get() : nullptr;
  const int from_index =
      model ? model->GetIndexOfWebContents(contents) : TabStripModel::kNoTab;
  if (!model || from_index == TabStripModel::kNoTab) {
    return;
  }
  // TM-12. The anchor is resolved here, against the model the move mutates.
  // The old raw index was computed against this window's projection and
  // meant whatever tab sat there by now; an anchor that has closed or left
  // this host refuses instead.
  int to_index = model->count() - 1;
  if (before) {
    const auto anchor = service->Resolve(
        workspace::TabTarget{command.profile_key, std::move(*before)});
    const int anchor_index =
        anchor && anchor.host == target.host
            ? model->GetIndexOfWebContents(anchor.contents.get())
            : TabStripModel::kNoTab;
    if (anchor_index == TabStripModel::kNoTab) {
      return;
    }
    // MoveWebContentsAt takes the FINAL index: in front of an anchor that
    // sits after the tab is one lower once the tab leaves its slot.
    to_index = anchor_index > from_index ? anchor_index - 1 : anchor_index;
  }
  if (to_index != from_index) {
    model->MoveWebContentsAt(from_index, to_index,
                             /*select_after_move=*/false);
  }
  SyncTabsToAllWindows();
}

void TangentBrowserView::HandleSplitCreate(workspace::TabTarget target) {
  TangentWorkspaceService::GetInstance()->CreateSplit(viewport_id_,
                                                      std::move(target));
}

void TangentBrowserView::HandleSplitClose(workspace::TabTarget target) {
  TangentWorkspaceService::GetInstance()->CloseSplit(viewport_id_,
                                                     std::move(target));
}

void TangentBrowserView::SuppressNativeSplitChrome() {
  MultiContentsView* mcv = multi_contents_view();
  if (!mcv) {
    return;
  }
  // Hide Chrome's per-pane URL chips so GPUI owns the split look. The layout
  // preserves each mini-toolbar's own GetVisible(), so this sticks until the
  // next UpdateContentsBorderAndOverlay (theme/active change) re-shows them —
  // which is why it is re-applied on every OnSplitTabChanged.
  for (ContentsContainerView* container : mcv->contents_container_views()) {
    if (MultiContentsViewMiniToolbar* mini = container->mini_toolbar()) {
      mini->SetVisible(false);
    }
  }
}

void TangentBrowserView::OnSplitTabChanged(const SplitTabChange& change) {
  // Drive the stock views path first (ShowSplitView / UpdateSplitVisualData /
  // CloseSplitView) so MultiContentsView lays the two panes out at the island.
  // For a HIDDEN host this is neutered at the source
  // (ShouldBindActiveContentsToBrowserView guards all four split-state
  // functions): a hidden host's MultiContentsView never enters split state.
  BrowserView::OnSplitTabChanged(change);

  SuppressNativeSplitChrome();

  // Split-fact transition on a hidden host (Phase 3.5): creating or
  // dissolving a split changes what the two-pane presenter must show WITHOUT
  // any active-tab movement (AddToNewSplit/RemoveSplit keep the active tab),
  // so the strip-observer reconcile above never fires for it. Reconcile the
  // committed viewports so the deferred RefreshPresentation resolves the
  // Split (or collapses back to Single) through the presentation seam.
  ScheduleHostViewportPresentationReconcile();

  // Re-push the host-derived sidebar grouping through the same per-window
  // posted gate as strip changes. AddToNewSplit can emit a burst while
  // reordering; only the settled model is serialized once.
  ScheduleTabStripProjectionSync();
}

void TangentBrowserView::BeginProfileCreation(std::u16string name,
                                              ProfileCreationContext context) {
  TangentBrowserView* view =
      std::visit([](const auto& value) { return value.window.get(); }, context);
  if (!view) {
    return;
  }
  const uint64_t generation = std::visit(
      [](const auto& value) { return value.sheet_generation; }, context);
  if (name.empty() || !profiles::IsProfileCreationAllowed()) {
    view->active_profile_creation_generation_.reset();
    const std::string error = name.empty()
                                  ? "Enter a profile name."
                                  : "Profile creation is disabled by policy.";
    SetProfileCreationResultGpui(view->gpui_handle_, generation, nullptr,
                                 nullptr, &error);
    return;
  }
  ProfileManager::CreateMultiProfileAsync(
      name, profiles::GetPlaceholderAvatarIndex(), /*is_hidden=*/false,
      base::BindOnce(&TangentBrowserView::OnProfileCreated,
                     std::move(context)));
}

// static
void TangentBrowserView::OnProfileCreated(ProfileCreationContext context,
                                          Profile* profile) {
  TangentBrowserView* view =
      std::visit([](const auto& value) { return value.window.get(); }, context);
  const uint64_t generation = std::visit(
      [](const auto& value) { return value.sheet_generation; }, context);
  if (!view || view->active_profile_creation_generation_ !=
                   std::optional<uint64_t>(generation)) {
    // There is no Chromium cancellation. A successfully initialized profile
    // remains real, but a closed/replaced sheet generation receives no effect.
    return;
  }
  if (!profile) {
    view->active_profile_creation_generation_.reset();
    const std::string error = "Couldn’t create that profile. Please try again.";
    SetProfileCreationResultGpui(view->gpui_handle_, generation, nullptr,
                                 nullptr, &error);
    return;
  }

  ProfileManager* manager = g_browser_process->profile_manager();
  ProfileAttributesEntry* entry =
      manager
          ? manager->GetProfileAttributesStorage().GetProfileAttributesWithPath(
                profile->GetPath())
          : nullptr;
  if (!entry || entry->IsOmitted() || entry->IsSigninRequired()) {
    view->active_profile_creation_generation_.reset();
    const std::string error = "The new profile isn’t available.";
    SetProfileCreationResultGpui(view->gpui_handle_, generation, nullptr,
                                 nullptr, &error);
    return;
  }
  const std::string profile_key = profile->GetPath().BaseName().AsUTF8Unsafe();
  const std::string profile_name = base::UTF16ToUTF8(entry->GetName());
  if (const auto* draft = std::get_if<DraftProfileCreationContext>(&context)) {
    if (view->space_draft_generation_ != draft->draft_generation) {
      view->active_profile_creation_generation_.reset();
      return;
    }
    SetProfileCreationResultGpui(view->gpui_handle_, draft->sheet_generation,
                                 &profile_key, &profile_name, nullptr);
    return;
  }

  const auto& rebind = std::get<RebindProfileCreationContext>(context);
  if (view->viewport_id_ != rebind.viewport_id ||
      view->profile_sheet_rebind_space_id_ != rebind.space_id) {
    view->active_profile_creation_generation_.reset();
    return;
  }
  TangentWorkspaceService::GetInstance()->RebindSpaceProfile(
      rebind.space_id, profile_key,
      base::BindOnce(
          [](base::WeakPtr<TangentBrowserView> view, uint64_t generation,
             std::string space_id, std::string viewport_id,
             std::string profile_key, std::string /*profile_name*/,
             workspace::RebindSpaceProfileResult result) {
            if (!view || view->viewport_id_ != viewport_id ||
                view->active_profile_creation_generation_ !=
                    std::optional<uint64_t>(generation) ||
                view->profile_sheet_rebind_space_id_ != space_id) {
              return;
            }
            if (result.outcome == workspace::RebindOutcome::kNotCommitted ||
                !result.profile_binding_committed) {
              view->active_profile_creation_generation_.reset();
              const std::string error =
                  "The profile was created, but the Space couldn’t be moved.";
              SetProfileCreationResultGpui(view->gpui_handle_, generation,
                                           nullptr, nullptr, &error);
              return;
            }
            const std::string notice =
                "Space moved. One or more windows fell back to Landing; "
                "their tabs are safe.";
            const std::string* rebind_notice =
                result.outcome ==
                        workspace::RebindOutcome::kCommittedWithDegradation
                    ? &notice
                    : nullptr;
            SetProfileCreationResultGpui(view->gpui_handle_, generation,
                                         &profile_key, rebind_notice, nullptr);
          },
          view->weak_factory_.GetWeakPtr(), rebind.sheet_generation,
          rebind.space_id, rebind.viewport_id, profile_key, profile_name));
}

std::string TangentBrowserView::ActiveSpaceIdString() {
  // Pure read of the workspace service's committed presentation. Empty until
  // the first selection commits (callers fail closed); the persisted catalog
  // default is consulted exactly once, in StartupDefaultSpaceId.
  if (viewport_id_.empty()) {
    return std::string();
  }
  return TangentWorkspaceService::GetInstance()->CommittedSpaceId(viewport_id_);
}

std::string TangentBrowserView::DisplayedSpaceIdString() {
  if (viewport_id_.empty()) {
    return std::string();
  }
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const std::string pending = service->PendingTargetSpaceId(viewport_id_);
  return pending.empty() ? service->CommittedSpaceId(viewport_id_) : pending;
}

Profile* TangentBrowserView::ActiveSpaceProfile() {
  std::optional<workspace::SpaceRecord> space =
      TangentWorkspaceService::GetInstance()->FindSpace(ActiveSpaceIdString());
  if (!space) {
    return nullptr;
  }
  std::string own_key = ProfileRuntimeKey(browser()->GetProfile());
  if (space->profile_key.value() == own_key) {
    return browser()->GetProfile();
  }
  ProfileManager* manager = g_browser_process->profile_manager();
  base::FilePath user_data_dir;
  if (manager &&
      base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
    const std::optional<workspace::DurableProfileKey> durable_profile =
        workspace::DurableProfileKey::CreateExact(space->profile_key.value());
    if (Profile* loaded = durable_profile
                              ? manager->GetProfileByPath(user_data_dir.Append(
                                    durable_profile->basename().path()))
                              : nullptr) {
      return loaded;
    }
  }
  // An unloaded foreign profile is an explicit null-owner state. Returning
  // the viewport shell profile here poisons reconciliation, autocomplete,
  // saved tabs, and extension commands with the wrong isolation context.
  return nullptr;
}

void TangentBrowserView::HandleSpaceSelected(const std::string& space_id,
                                             bool startup_default) {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const std::optional<workspace::SpaceRecord> space =
      service->FindSpace(space_id);
  const SpaceSelectionRequestPreflight preflight{
      .viewport_valid = !viewport_id_.empty() && !headless_home_browser_ &&
                        transplant_controller_,
      .target_exists = space.has_value(),
      .identical_target_pending =
          !viewport_id_.empty() &&
          service->PendingTargetSpaceId(viewport_id_) == space_id,
  };
  // The FTUX closes its editable command before this event arrives and keeps
  // an inert exit snapshot while it waits. Every preflight rejection must
  // therefore complete the command explicitly; returning without either this
  // receipt or a coordinator callback strands the snapshot forever.
  if (EmitRejectedSpaceSelectionPreflightReceipt(
          preflight, base::BindRepeating(
                         &TangentBrowserView::EmitSpaceSelectionRequestReceipt,
                         weak_factory_.GetWeakPtr(), space_id))) {
    return;
  }
  // Everything else — profile load, host preparation, checked no-focus
  // attach, commit, focus, and the projection fan-out — runs inside the
  // workspace service's serialized selection. The previous committed space
  // remains presented (logically and natively) until the new attachment
  // succeeds; the pending-identity paint is the projection sink's
  // SyncSpaceWindowStateToGpui on the pending revision.
  //
  // The startup default rides the same pipeline through the YIELDING entry:
  // it fills an untouched viewport but must never stomp a selection the
  // user already made or has in flight.
  auto callback = base::BindOnce(&TangentBrowserView::OnSpaceSelectionFinished,
                                 weak_factory_.GetWeakPtr(), space_id);
  if (startup_default) {
    service->SelectStartupSpace(viewport_id_, space_id, std::move(callback));
  } else {
    service->SelectSpace(viewport_id_, space_id, std::move(callback));
  }
}

void TangentBrowserView::OnSpaceSelectionFinished(
    const std::string& space_id,
    workspace::SelectionOutcome outcome) {
  SpaceSelectionRequestOutcome receipt;
  switch (outcome) {
    case workspace::SelectionOutcome::kCommitted:
      receipt = SpaceSelectionRequestOutcome::kCommitted;
      break;
    case workspace::SelectionOutcome::kSuperseded:
      receipt = SpaceSelectionRequestOutcome::kSuperseded;
      break;
    case workspace::SelectionOutcome::kInvalidRequest:
      receipt = SpaceSelectionRequestOutcome::kRejectedInvalidRequest;
      break;
    case workspace::SelectionOutcome::kProfileLoadFailed:
      receipt = SpaceSelectionRequestOutcome::kRejectedProfileLoadFailed;
      break;
    case workspace::SelectionOutcome::kHostPreparationFailed:
      receipt = SpaceSelectionRequestOutcome::kRejectedHostPreparationFailed;
      break;
    case workspace::SelectionOutcome::kHostIdentityMismatch:
      receipt = SpaceSelectionRequestOutcome::kRejectedHostIdentityMismatch;
      break;
    case workspace::SelectionOutcome::kPresentationFailed:
      receipt = SpaceSelectionRequestOutcome::kRejectedPresentationFailed;
      break;
  }
  // Deliver the terminal command fact before failure recovery republishes the
  // unchanged committed space. Rust can then restore the draft to Editing;
  // the same-space projection observes a live command and cannot accidentally
  // drain its retained snapshot instead.
  EmitSpaceSelectionRequestReceipt(space_id, receipt);

  switch (outcome) {
    case workspace::SelectionOutcome::kCommitted:
      // The projection sink already persisted the focused committed space and
      // ran the coherent fan-out before this callback.
      return;
    case workspace::SelectionOutcome::kSuperseded:
      VLOG(1) << "Tangent: space selection superseded for " << space_id;
      return;
    case workspace::SelectionOutcome::kInvalidRequest:
    case workspace::SelectionOutcome::kProfileLoadFailed:
    case workspace::SelectionOutcome::kHostPreparationFailed:
    case workspace::SelectionOutcome::kHostIdentityMismatch:
    case workspace::SelectionOutcome::kPresentationFailed:
      // The committed presentation (logical and native) is unchanged; the
      // sink's pending-cleared sync already reverted the identity paint.
      // Converge the remaining per-viewport projections on it.
      LOG(ERROR) << "Tangent: space selection failed for " << space_id
                 << " outcome=" << static_cast<int>(outcome);
      UpdateSpaceEmptyState();
      SyncSpaceWindowStateToGpui();
      SyncTabsToGpui();
      RebindExtensionActionsToDisplayedProfile();
      return;
  }
}

void TangentBrowserView::EmitSpaceSelectionRequestReceipt(
    const std::string& space_id,
    SpaceSelectionRequestOutcome outcome) {
#if BUILDFLAG(IS_MAC)
  WindowSetSpaceSelectionRequestResultGpuiMac(gpui_handle_, space_id, outcome);
#endif
}

void TangentBrowserView::UpdateSpaceEmptyState() {
#if BUILDFLAG(IS_MAC)
  // Presentation commits and refreshes only report the new authority facts.
  // The dock coordinator consumes them on a posted UI task, after any GPUI
  // dispatch and workspace transaction has unwound.
  TangentDevToolsDockCoordinator::GetInstance()->RequestRefresh();
  if (!gpui_handle_) {
    return;
  }

  // A Space draft is an ephemeral GPUI mode, not a workspace presentation.
  // Hide (but do not detach) the committed native panes so its claims,
  // attachment receipt, and WorkspaceState remain unchanged. Mirroring
  // Landing's transparent ContentsWebView/backdrop treatment prevents the
  // previous page from painting while preserving desktop showthrough.
  const bool draft_open = space_draft_generation_.has_value();
  if (transplant_controller_) {
    for (int pane = 0; pane < 2; ++pane) {
      if (views::View* host = transplant_controller_->pane_host_view(pane)) {
        host->SetVisible(!draft_open);
      }
    }
  }
  if (draft_open) {
    if (ContentsWebView* contents_web =
            multi_contents_view()->GetActiveContentsView()) {
      contents_web->SetBackgroundVisible(false);
      contents_web->SetWebContents(nullptr);
    }
    StopContentFrameCapture();
    WindowSetContentFrameGpuiMac(gpui_handle_, nullptr);
    WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/true);
    return;
  }

  // RemoteActive already owns an empty native island. Restore its non-Landing
  // GPUI projection after a draft without asking the workspace coordinator to
  // change or re-attach anything.
  if (ghost_active_) {
    if (ContentsWebView* contents_web =
            multi_contents_view()->GetActiveContentsView()) {
      contents_web->SetBackgroundVisible(false);
      contents_web->SetWebContents(nullptr);
    }
    WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/false);
    return;
  }

  // A projection of committed facts only. Landing and RemoteActive commit
  // after the presentation backend's verified detach (or as an unverified
  // presentation, projected below as content); this method never changes
  // the native attachment, which has one writer.
  const CommittedSurface surface = ProjectCommittedSurface();
  if ((surface == CommittedSurface::kLanding ||
       surface == CommittedSurface::kRemoteActive) &&
      transplant_controller_ && transplant_controller_->has_transplant()) {
    // The committed Landing/RemoteActive was verified detached; native panes
    // here mean another writer attached them. Loud, never repaired here.
    LOG(DFATAL) << "tangent: native panes attached under a committed "
                   "pane-less surface viewport="
                << viewport_id_;
  }
  if (surface == CommittedSurface::kLanding) {
    empty_state_ = true;
    if (ContentsWebView* contents_web =
            multi_contents_view()->GetActiveContentsView()) {
      contents_web->SetBackgroundVisible(false);
      contents_web->SetWebContents(nullptr);
    }
    {
      base::Time::Exploded exploded;
      base::Time::Now().LocalExplode(&exploded);
      SetLocalHourGpuiMac(gpui_handle_, static_cast<uint8_t>(exploded.hour));
    }
    WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/true);
    return;
  }

  // RemoteActive owns no native pane. Its GPUI overlay sits on the same
  // transparent island as Landing, but it is not the Landing presentation.
  if (surface == CommittedSurface::kRemoteActive) {
    empty_state_ = false;
    if (ContentsWebView* contents_web =
            multi_contents_view()->GetActiveContentsView()) {
      contents_web->SetBackgroundVisible(false);
      contents_web->SetWebContents(nullptr);
    }
    WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/false);
    return;
  }

  // Content and an unverified content effect keep the opaque safety layer
  // behind the island. The latter is a degraded receipt failure that the
  // serialized refresh path will resolve or fail closed; it is never derived
  // from some other viewport's host occupancy.
  if (ContentsWebView* contents_web =
            multi_contents_view()->GetActiveContentsView()) {
    contents_web->SetBackgroundVisible(true);
    contents_web->SetWebContents(nullptr);
  }
  WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/false);
  empty_state_ = false;
#endif
}

TangentBrowserView::CommittedSurface
TangentBrowserView::ProjectCommittedSurfaceForTesting() const {
  CHECK_IS_TEST();
  return ProjectCommittedSurface();
}

TangentBrowserView::CommittedSurface
TangentBrowserView::ProjectCommittedSurface() const {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const workspace::ViewportRecord* viewport =
      service->state().FindViewport(workspace::ViewportId(viewport_id_));
  if (viewport && viewport->native_presentation_verification ==
                      workspace::NativePresentationVerification::kUnverified) {
    return CommittedSurface::kAttachmentUnverified;
  }
  if (!viewport || !viewport->committed_space_id) {
    return CommittedSurface::kLanding;
  }
  if (!viewport->displayed) {
    return service->state().RemoteActiveTab(viewport->id)
               ? CommittedSurface::kRemoteActive
               : CommittedSurface::kLanding;
  }
  if (!transplant_controller_) {
    return CommittedSurface::kAttachmentUnverified;
  }
  if (std::holds_alternative<workspace::DisplayedTab>(*viewport->displayed)) {
    content::WebContents* expected = service->DisplayedContents(viewport_id_);
    return expected && transplant_controller_->pane_count() == 1 &&
                   transplant_controller_->pane_contents(0) == expected &&
                   transplant_controller_->pane_is_attached(0)
               ? CommittedSurface::kContent
               : CommittedSurface::kAttachmentUnverified;
  }
  const std::optional<std::array<content::WebContents*, 2>> expected =
      service->DisplayedSplitContents(viewport_id_);
  if (!expected) {
    return CommittedSurface::kAttachmentUnverified;
  }
  return transplant_controller_->pane_count() == 2 &&
                 transplant_controller_->pane_contents(0) == (*expected)[0] &&
                 transplant_controller_->pane_contents(1) == (*expected)[1] &&
                 transplant_controller_->pane_is_attached(0) &&
                 transplant_controller_->pane_is_attached(1)
             ? CommittedSurface::kContent
             : CommittedSurface::kAttachmentUnverified;
}

void TangentBrowserView::SyncGlobalSpacesToGpui() {
#if BUILDFLAG(IS_MAC)
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const workspace::WorkspaceSnapshot snapshot = service->CatalogSnapshot();
  std::vector<GpuiSpaceInfo> spaces;
  spaces.reserve(snapshot.spaces.size());
  for (const workspace::SpaceRecord& space : snapshot.spaces) {
    if (space.lifetime == workspace::SpaceLifetime::kEphemeral) {
      continue;
    }
    GpuiSpaceInfo info;
    info.id = UuidBytesFromString(space.id.value());
    info.name = space.name;
    info.icon = space.icon;
    info.profile_id = space.profile_key.value();
    for (size_t i = 0; i < info.seed_colors.size(); i++) {
      info.seed_colors[i] = i < space.theme_colors.size()
                                ? PackRgbaHex(space.theme_colors[i])
                                : 0;
    }
    info.grain = static_cast<float>(space.theme_grain);
    info.appearance = static_cast<uint8_t>(space.theme_appearance);
    info.translucency = static_cast<float>(space.theme_translucency);
    spaces.push_back(std::move(info));
  }
  SetSpacesGpuiMac(spaces);
  VLOG(1) << "Tangent GPUI global spaces push: " << spaces.size();
#endif
}

void TangentBrowserView::SyncSpaceWindowStateToGpui() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    return;
  }
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  // Active space is per-window: this viewport's PENDING selection target
  // while one is in flight (identity-only "loading" rendering — while a
  // profile loads, the viewport renders the target space's identity only;
  // docs/tab-model.md, "Profile binding and lifetime"), else its committed
  // space. Never the process-global persisted startup default.
  std::optional<workspace::SpaceRecord> displayed_space =
      service->FindSpace(DisplayedSpaceIdString());
  if (displayed_space) {
    const std::array<uint8_t, 16> id =
        UuidBytesFromString(displayed_space->id.value());
    // The seal is the window's creation-time identity: GPUI created this
    // window sealed iff its profile is off the record, and only such a
    // window is committed to its ephemeral space. It is one-way, so a sync
    // before the space commits sends nothing rather than an unseal.
    if (browser()->GetProfile()->IsOffTheRecord() &&
        displayed_space->lifetime == workspace::SpaceLifetime::kEphemeral) {
      WindowSealToSpaceGpuiMac(gpui_handle_, id.data());
    }
    SetActiveSpaceGpuiMac(gpui_handle_, id.data());
    WindowSetThemeTranslucencyGpuiMac(gpui_handle_,
                                      displayed_space->theme_translucency);
  } else {
    SetActiveSpaceGpuiMac(gpui_handle_, nullptr);
    WindowSetThemeTranslucencyGpuiMac(gpui_handle_, 0.0);
  }
#endif
}

void TangentBrowserView::SyncProfilesToGpui() {
#if BUILDFLAG(IS_MAC)
  ProfileManager* profile_manager =
      g_browser_process ? g_browser_process->profile_manager() : nullptr;
  std::vector<GpuiProfileInfo> gpui_profiles;
  for (ProfileAttributesEntry* entry : VisibleProfiles(profile_manager)) {
    gpui_profiles.push_back({entry->GetPath().BaseName().AsUTF8Unsafe(),
                             base::UTF16ToUTF8(entry->GetName())});
  }
  SetProfilesGpuiMac(gpui_profiles,
                     ValidatedDefaultProfileKey(profile_manager));
#endif
}

void TangentBrowserView::ReportProfileDeletionRefused(
    const std::string& profile_key,
    ProfileDeletionRefusal reason) {
#if BUILDFLAG(IS_MAC)
  ProfileDeletionRefusedGpuiMac(profile_key, reason);
#endif
}

uint64_t TangentBrowserView::profile_projection_revision_for_testing() {
  return GlobalProfileProjectionObserver().revision();
}

std::vector<std::string> TangentBrowserView::VisibleProfileKeysForTesting()
    const {
  std::vector<std::string> keys;
  for (ProfileAttributesEntry* entry :
       VisibleProfiles(g_browser_process->profile_manager())) {
    keys.push_back(entry->GetPath().BaseName().AsUTF8Unsafe());
  }
  return keys;
}

void TangentBrowserView::InvokeDraftProfileCreationCallbackForTesting(
    uint64_t sheet_generation,
    uint64_t draft_generation,
    Profile* profile,
    bool close_before_callback) {
  space_draft_generation_ = draft_generation;
  active_profile_creation_generation_ = sheet_generation;
  ProfileCreationContext context = DraftProfileCreationContext{
      weak_factory_.GetWeakPtr(), sheet_generation, draft_generation};
  if (close_before_callback) {
    OnEventProfileCreationSheetClosed(base::DictValue());
  }
  OnProfileCreated(std::move(context), profile);
}

// static
void TangentBrowserView::SyncTabsToAllWindows() {
  // COALESCED. One user-visible mutation is many observer events -- strip
  // change, per-tab title/favicon/loading changes, navigation start, the
  // favicon controller's resync -- and each of them used to drive a complete
  // pass over every window, serializing every tab plus favicon bytes plus the
  // extension presentation. Measured: adding ONE tab with three windows open
  // cost 46 full projections.
  //
  // The projection is a pure function of committed state, so N requests within
  // one task are indistinguishable from one. Collapse them: mark dirty, run
  // once at the end of the current task. Callers keep calling this whenever
  // they touch anything -- that is what makes the projection correct -- and
  // stop paying per call.
  ScheduleAllWindowProjectionFanout(/*tabs_dirty=*/true,
                                    /*saved_dirty=*/false);
}

// static
void TangentBrowserView::SyncTabsToAllWindowsNow() {
  RunAllWindowProjectionFanout(/*sync_tabs=*/true, /*sync_saved=*/false,
                               /*sync_peeks=*/false);
}

// static
void TangentBrowserView::SyncSavedTabsToAllWindows() {
  ScheduleAllWindowProjectionFanout(/*tabs_dirty=*/false,
                                    /*saved_dirty=*/true);
}

// static
void TangentBrowserView::SyncPeekProjectionsToAllWindows() {
  ScheduleAllWindowProjectionFanout(/*tabs_dirty=*/false,
                                    /*saved_dirty=*/true,
                                    /*peeks_dirty=*/true);
}

// static
void TangentBrowserView::SyncPeekProjectionsToAllWindowsNow() {
  RunAllWindowProjectionFanout(/*sync_tabs=*/false, /*sync_saved=*/true,
                               /*sync_peeks=*/true);
}

void TangentBrowserView::SyncTabsToGpui() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    return;
  }
  if (media_controller_) {
    media_controller_->RefreshTabs();
  }

  // Re-run the extension projection seam: Present derives from the committed
  // authority and diffs against the last emitted projection, so this is a
  // cheap no-op when nothing changed (it also carries window-focus diffs,
  // since activation changes route through SyncTabsToGpui).
  if (!viewport_id_.empty()) {
    TangentExtensionApi::Present(viewport_id_);
  }

  // Owned surfaces follow the displayed tabs: the same coherent sync that
  // moves the presentation re-derives which prompts this window shows.
  if (surfaces_controller_) {
    surfaces_controller_->Refresh();
  }

  // Live order, selection, and pinned state come directly from each permanent
  // space host's TabStripModel. There is no reconciliation pass and no second
  // live tab vector. Unloaded spaces contribute identity only until their host
  // is prepared.
  const std::map<std::string, Profile*> space_profiles =
      LoadedSpaceProfiles(browser()->GetProfile());
  std::vector<GpuiTabInfo> tabs;
  std::map<split_tabs::SplitTabId, uint32_t> split_group_ids;
  uint32_t next_split_group_id = 1;
  std::array<uint8_t, 16> active_tab_uuid{};
  std::string active_tab_profile_key;
  bool have_active = false;
  const std::optional<workspace::SpaceRecord> active_space =
      TangentWorkspaceService::GetInstance()->FindSpace(ActiveSpaceIdString());
  const bool dark_favicon_background =
      !active_space || active_space->theme_appearance == 0;
  // What this window displays: THIS viewport's displayed tab (multi-window
  // same-space — several windows can project the same host with different
  // active rows), resolved through the committed display context; the shell
  // model's active tab only for an unregistered/headless view.
  content::WebContents* effective_active = EffectiveActiveWebContents();
  // One serializer for every live tab this window can render, whichever host
  // owns it. `space_id_bytes` is all-zero for the profile's FAVORITES host:
  // those instances belong to no space, and Rust's per-space filter drops them
  // from every Today list by construction while still counting them as LIVE
  // when it derives whether a favourite row is loaded.
  auto append_tab = [&](TabStripModel* model, int model_index,
                        const std::array<uint8_t, 16>& space_id_bytes,
                        const std::string& profile_key) {
    content::WebContents* contents = model->GetWebContentsAt(model_index);
    if (!contents || contents->IsBeingDestroyed()) {
      return;
    }
    const base::Uuid tab_uuid = TangentTabId::GetOrCreate(contents);
    GpuiTabInfo tab;
    tab.id = TangentTabId::ToBytes(tab_uuid);
    // Choice (a), authority ledger: a live tab's profile is a primitive fact
    // owned by its Chromium TabModel/Profile and is one half of its scoped
    // identity. WorkspaceState separately owns space -> profile binding. Even
    // though that binding agrees for a space-host tab, using it to reconstruct
    // the tab fact would infer across authorities and is not total for the
    // profile's FAVORITES host (whose space_id is nil). Push the primitive
    // profile fact and make it Rust's sole path to a live tab's profile.
    const std::string owning_profile_key = ProfileRuntimeKey(
        Profile::FromBrowserContext(contents->GetBrowserContext()));
    CHECK(!owning_profile_key.empty())
        << "live tab projection requires an initialized profile runtime key";
    CHECK_EQ(owning_profile_key, profile_key)
        << "tab projection profile must match its Chromium owner";
    tab.profile_key = owning_profile_key;
    // The owning space: GPUI filters its renders to the active space and
    // feeds the swipe's neighbor columns from the other tags.
    tab.space_id = space_id_bytes;
    const std::map<std::string, std::u16string>& custom_titles =
        TabCustomTitles();
    auto custom_it = custom_titles.find(
        ProfileScopedProjectionKey(profile_key, tab_uuid.AsLowercaseString()));
    if (custom_it != custom_titles.end() && !custom_it->second.empty()) {
      tab.title = base::UTF16ToUTF8(custom_it->second);
    } else {
      tab.title = base::UTF16ToUTF8(contents->GetTitle());
      if (tab.title.empty() || tab.title == "about:blank") {
        std::string host(contents->GetVisibleURL().host());
        tab.title = host.empty() ? "Untitled" : host;
      }
    }
    tab.url = TangentDisplayUrl(contents->GetVisibleURL());
    if (tab.url == "about:blank") {
      tab.url.clear();
    }
    tab.is_pinned = model->IsTabPinned(model_index);
    // Split grouping is projected directly from Chromium's TabInterface.
    // FFI needs only a per-snapshot non-zero grouping key, not a durable id.
    if (std::optional<split_tabs::SplitTabId> split =
            model->GetTabAtIndex(model_index)->GetSplit()) {
      auto [group, inserted] =
          split_group_ids.try_emplace(*split, next_split_group_id);
      tab.split_group = group->second;
      if (inserted) {
        ++next_split_group_id;
      }
    }
    // Reader mode: reflect whether this tab's visible URL is a distiller
    // view, so the GPUI reader toggle can light up for the active tab.
    tab.is_reader =
        dom_distiller::url_utils::IsDistilledPage(contents->GetVisibleURL());
    tab.is_loading = contents->IsLoading();
    // Audio: speaker icon (audible) / slashed speaker (muted). Audibility
    // changes fire content::INVALIDATE_TYPE_AUDIO, which Browser maps to
    // NotifyTabUIChanged(kAll) -> OnTabChangedAt -> SyncTabsToAllWindows,
    // so no extra observer is needed here.
    tab.is_audible = contents->IsCurrentlyAudible();
    tab.is_muted = contents->IsAudioMuted();
    // Favicon bitmap (Design B: bytes over FFI, since the embedded GPUI app
    // has no HttpClient to fetch favicon URLs). Prefer the favicon
    // controller's hi-res icon (largest local-DB bitmap, else the page's
    // own declared touch/manifest-sized icon); the lookup is async and
    // cached per host, so the NavigationEntry's 16-DIP pick stays the
    // fallback and a tab never renders iconless while the first lookup
    // runs.
    if (favicon_controller_) {
      tab.favicon_png = favicon_controller_->HiResFaviconPngFor(
          Profile::FromBrowserContext(contents->GetBrowserContext()),
          contents->GetLastCommittedURL(), contents, dark_favicon_background);
    }
    if (tab.favicon_png.empty()) {
      if (content::NavigationEntry* entry =
              contents->GetController().GetVisibleEntry()) {
        const content::FaviconStatus& favicon = entry->GetFavicon();
        if (favicon.valid && !favicon.image.IsEmpty()) {
          tab.favicon_png =
              FaviconPngForAppearance(favicon.image, dark_favicon_background);
        }
      }
    }
    // ACTIVE is per-window: the row backing what this window DISPLAYS —
    // its viewport's displayed tab, which for an unfocused window sharing
    // a space is intentionally NOT the host model's active tab. A tab
    // lives in exactly one model, so pointer equality is exact.
    if (contents == effective_active) {
      active_tab_uuid = tab.id;
      active_tab_profile_key = profile_key;
      have_active = true;
    }
    tabs.push_back(std::move(tab));
  };

  for (const workspace::SpaceRecord& space :
       TangentWorkspaceService::GetInstance()->CatalogSnapshot().spaces) {
    Profile* space_profile =
        FindLoadedSpaceProfile(space_profiles, space.profile_key.value());
    if (!space_profile) {
      continue;
    }
    const std::string space_id = space.id.value();
    Browser* space_host =
        TangentWorkspaceService::GetInstance()->SpaceHostBrowser(space_id);
    if (!space_host) {
      continue;
    }
    TabStripModel* space_model = space_host->tab_strip_model();
    std::vector<std::string> live_tab_ids;
    live_tab_ids.reserve(space_model->count());
    for (int index = 0; index < space_model->count(); ++index) {
      content::WebContents* contents = space_model->GetWebContentsAt(index);
      if (!contents || contents->IsBeingDestroyed()) {
        continue;
      }
      live_tab_ids.push_back(
          TangentTabId::GetOrCreate(contents).AsLowercaseString());
    }
    // Identity validity is C++'s own business and stays here: a host model
    // that lists the same TangentTabId twice is a corrupt authority, not a
    // rendering question. What used to follow -- filtering this list down to
    // the Today SECTION by joining it against the space's saved rows -- has
    // moved to Rust. That rule ("a live tab with a durable row renders only
    // under Saved") is product logic with no Chromium content, and computing
    // it here meant shipping a conclusion instead of a fact. See
    // GpuiSavedTabInfo::tab_id.
    CHECK_EQ(std::set<std::string>(live_tab_ids.begin(), live_tab_ids.end())
                 .size(),
             live_tab_ids.size())
        << "duplicate TangentTabId in space host " << space_id;
    for (int model_index = 0; model_index < space_model->count();
         ++model_index) {
      append_tab(space_model, model_index,
                 UuidBytesFromString(space.id.value()),
                 space.profile_key.value());
    }
  }

  // The profile FAVORITES hosts. A favourite's live instance never sits in a
  // space host, so without this pass Rust
  // would have no way to tell a loaded favourite from an unloaded one -- which
  // is exactly the `is_loaded` bit C++ used to compute and ship. Tagged with
  // the nil space id: no space's Today list can contain them.
  for (const auto& [profile_key, space_profile] : space_profiles) {
    if (!space_profile) {
      continue;
    }
    // Lookup only -- projecting must never create a host.
    Browser* favorites_host =
        TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
            space_profile);
    if (!favorites_host) {
      continue;
    }
    TabStripModel* favorites_model = favorites_host->tab_strip_model();
    for (int index = 0; index < favorites_model->count(); ++index) {
      append_tab(favorites_model, index, std::array<uint8_t, 16>{},
                 profile_key);
    }
  }

  SetTabsGpuiMac(gpui_handle_, tabs);
  VLOG(1) << "Tangent GPUI tabs push: " << tabs.size()
          << " space_profiles=" << space_profiles.size()
          << " active_space=" << ActiveSpaceIdString();
  if (!have_active && effective_active) {
    // The displayed tab can be a saved materialization — excluded from the
    // Today push by design — so no resolved row matched. Push its uuid
    // anyway: GPUI has no Today row with that id, so the stale highlight
    // clears and the saved row alone reads active (user bug: saved click
    // left the LAST Today row lit).
    active_tab_uuid =
        TangentTabId::ToBytes(TangentTabId::GetOrCreate(effective_active));
    active_tab_profile_key = ProfileRuntimeKey(Profile::FromBrowserContext(
        effective_active->GetBrowserContext()));
    have_active = true;
  }
  if (have_active) {
    WindowSetActiveTabGpuiMac(gpui_handle_, active_tab_uuid.data(),
                              active_tab_profile_key);
  } else {
    // Selection is a nullable projection of the committed host, not sticky UI
    // state. Clearing here prevents a closed saved materialization from
    // leaving a phantom active row while Landing is shown.
    WindowSetActiveTabGpuiMac(gpui_handle_, nullptr, std::string());
  }
  // The bar projects only a committed content surface. Landing, RemoteActive
  // and an unverified attachment show no page of this window's, so a window
  // that lost its tab to another window clears the URL, nav state and colour
  // instead of keeping the lost tab's. empty_state_ was false for
  // RemoteActive, and with no effective contents nothing was pushed at all.
  content::WebContents* active =
      ProjectCommittedSurface() == CommittedSurface::kContent
          ? EffectiveActiveWebContents()
          : nullptr;
  if (active && active->IsBeingDestroyed()) {
    active = nullptr;
  }
  if (window_page_security_observer_) {
    window_page_security_observer_->Watch(active);
  }
  if (!active) {
    WindowSetPageGpuiMac(gpui_handle_, std::string(), security_state::NONE);
    SetNavStateGpuiMac(gpui_handle_, false, false);
    WindowSetUrlBarColorGpuiMac(gpui_handle_, 0);
  } else {
    // The WINDOW bar projects the window's own page (the anchor while a Peek
    // is open) -- URL, nav state, strip colour. The Peek has its own bar
    // EffectivePageWebContents (attached Peek first) is the COMMAND routing
    // resolution, never this projection: projecting it here dressed the
    // window bar in the Peek's colour and URL.
    //
    WindowSetPageGpuiMac(gpui_handle_,
                         TangentDisplayUrl(active->GetVisibleURL()),
                         VisibleSecurityLevel(active));
    // Nav state from the effective contents' own NavigationController: the
    // transplanted foreign tab when a cross-profile space is shown, else this
    // window's active tab. Using the controller (not
    // chrome::CanGoBack(browser()), which keys off THIS window's Browser) stays
    // correct for a transplanted tab. The null guard preserves the original
    // SEGV protection during InitGpuiBridge (no active tab yet -> skipped).
    SetNavStateGpuiMac(gpui_handle_, active->GetController().CanGoBack(),
                       active->GetController().CanGoForward());
    WindowSetUrlBarColorGpuiMac(gpui_handle_,
                                ResolveStripColor(active, &url_strip_color_hold_));
  }
  // Per-site zoom indicator: (re)bind the active tab's ZoomController and push
  // its current percent so the URL strip shows a pill when zoom != 100%.
  SyncDisplayedLoadingToGpui();
  SyncZoomToGpui();
#endif
}

// static
uint32_t TangentBrowserView::ResolveStripColor(content::WebContents* contents,
                                               StripColorHold* hold) {
  if (!contents || contents->IsBeingDestroyed()) {
    return 0;
  }
  // The PAGE's colour: the committed document's own
  // CSS background as the renderer reports it, else its theme-color. Never
  // the RenderWidgetHostView's background — that is the HOST's default (the
  // owning BrowserView's ContentsWebView theme colour) until the renderer
  // reports one, which for a Peek is the hidden kPeek host's theme, not the
  // page. And never before a document has committed: the initial empty
  // document has no colour of its own.
  std::optional<SkColor> tc;
  if (!contents->GetLastCommittedURL().is_empty()) {
    std::optional<SkColor> bg = contents->GetBackgroundColor();
    if (bg.has_value() && SkColorGetA(*bg) == 0xFF) {
      tc = bg;
    }
    if (!tc.has_value()) {
      tc = contents->GetThemeColor();
    }
  }
  const base::Uuid tab_id = TangentTabId::GetOrCreate(contents);
  if (tc.has_value()) {
    SkColor c = *tc;
    // Force opaque: theme-color may carry alpha (YouTube declares
    // rgba(255,255,255,0.98)); the strip is a solid surface.
    const uint32_t packed = (static_cast<uint32_t>(SkColorGetR(c)) << 24) |
                            (static_cast<uint32_t>(SkColorGetG(c)) << 16) |
                            (static_cast<uint32_t>(SkColorGetB(c)) << 8) |
                            0xFFu;
    if (hold) {
      hold->tab_id = tab_id;
      hold->packed = packed;
    }
    return packed;
  }
  if (hold && tab_id.is_valid() && tab_id == hold->tab_id) {
    return hold->packed;
  }
  return 0;
}

void TangentBrowserView::SyncPeeksToGpui() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_ || viewport_id_.empty()) {
    return;
  }
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  std::optional<GpuiPeekInfo> projected;
  content::WebContents* projected_contents = nullptr;
  for (const workspace::PeekRecord& record :
       service->CatalogSnapshot().peeks) {
    const std::optional<workspace::PeekPlacement> placement =
        service->state().PlacementForPeek(record.anchor);
    if (!placement || placement->viewport_id.value() != viewport_id_) {
      continue;
    }
    Browser* host = TangentPresenterManager::GetInstance()->ResolvePeekHost(
        record.peek_host_incarnation);
    content::WebContents* contents =
        ResolveTabInHost(host, record.peek_tab_id);
    if (!contents) {
      continue;
    }
    const std::array<uint8_t, 16> anchor_bytes = TangentTabId::ToBytes(
        base::Uuid::ParseLowercase(record.anchor.anchor_tab_id.value()));
    const std::array<uint8_t, 16> peek_bytes = TangentTabId::ToBytes(
        base::Uuid::ParseLowercase(record.peek_tab_id.value()));
    if (record.phase == workspace::PeekPhase::kLive) {
      // A Live Peek is projected only against a verified attachment: the
      // presenter must hold exactly this record's contents.
      PeekOverlayPresenter* presenter =
          transplant_controller_ ? transplant_controller_->peek_presenter()
                                 : nullptr;
      const PeekAttachmentTarget* attached =
          presenter && presenter->is_attached() ? &presenter->target()
                                                : nullptr;
      if (!attached || attached->home != host ||
          attached->contents != contents ||
          attached->generation != record.generation ||
          attached->anchor_tab_id != anchor_bytes ||
          attached->peek_tab_id != peek_bytes) {
        continue;
      }
    }
    // An OPENING Peek projects with no attachment to verify — that is the
    // point: the card, its recede, and its growth
    // animation all start on the click, and GPUI paints a placeholder over
    // the page area until the attachment lands and flips the phase.
    GpuiPeekInfo info;
    info.is_opening = record.phase == workspace::PeekPhase::kOpening;
    info.generation = record.generation;
    info.anchor_tab_id = anchor_bytes;
    info.peek_tab_id = peek_bytes;
    info.profile_key = record.anchor.profile_key.value();
    info.title = base::UTF16ToUTF8(contents->GetTitle());
    info.url = TangentDisplayUrl(contents->GetVisibleURL());
    info.security_level = VisibleSecurityLevel(contents);
    if (info.title.empty()) {
      info.title = info.url;
    }
    info.is_loading = contents->IsLoading();
    info.is_audible = contents->IsCurrentlyAudible();
    info.is_muted = contents->IsAudioMuted();
    // The Peek's OWN history, so its bar is the frame's real URL bar rather
    // than a lookalike that only knows how to show a URL.
    info.can_go_back = contents->GetController().CanGoBack();
    info.can_go_forward = contents->GetController().CanGoForward();
    // The Peek bar is the Peek page's cap, exactly as the window bar is the
    // displayed page's: same derivation, its own hold.
    info.strip_color_rgba = ResolveStripColor(contents, &peek_strip_color_hold_);
    // Screen -> this window's coordinates. The record stores screen space
    // because that is the only frame the input event and every viewport agree
    // on; a Peek that parks and reattaches in a different window must grow
    // from the same physical place, not the same offset.
    const std::optional<gfx::Rect> origin_in_screen =
        PeekGrowthOriginFor(contents);
    if (origin_in_screen && GetWidget()) {
      const gfx::Point window_origin =
          GetWidget()->GetWindowBoundsInScreen().origin();
      info.origin = gfx::Rect(origin_in_screen->x() - window_origin.x(),
                              origin_in_screen->y() - window_origin.y(),
                              origin_in_screen->width(),
                              origin_in_screen->height());
      // The link's own pixels for the card's first frame,
      // held on the ANCHOR contents by the click that opened this Peek. A
      // Peek anchors on a FAVORITE, and favorites live in the profile's
      // favorites host (favorites-host spec), never in this window's own
      // strip -- the open intent resolved the anchor the same way.
      content::WebContents* anchor_contents = ResolveTabInHost(
          service->FavoritesHostBrowser(viewport_id_),
          record.anchor.anchor_tab_id);
      const std::vector<uint8_t>* png =
          anchor_contents ? PeekClickSnapshotFor(anchor_contents,
                                                 *origin_in_screen)
                          : nullptr;
      if (png) {
        info.origin_snapshot_png = *png;
      } else if (record.phase == workspace::PeekPhase::kOpening) {
        VLOG(1) << "tangent-diag: peek link snapshot absent for generation "
                << record.generation << " (anchor "
                << (anchor_contents ? "resolved" : "unresolved")
                << ", origin " << origin_in_screen->ToString() << ")";
      }
    }
    // The snapshot reaches the Peek page LAYER too: GPUI
    // paints it only while the Peek is still Opening (nothing native exists
    // yet); from the attach on, the layer's own copy fades at GPUI's
    // reported alpha over GPUI's reported plate.
    // Pushed unconditionally: the presenter stores per-Peek facts whether or
    // not it is attached yet, and resets them on detach.
    if (PeekOverlayPresenter* layer_presenter =
            transplant_controller_ ? transplant_controller_->peek_presenter()
                                   : nullptr) {
      layer_presenter->SetSnapshot(info.origin_snapshot_png);
    }
    const std::optional<workspace::SpaceRecord> space =
        service->FindSpace(ActiveSpaceIdString());
    const bool dark_background = !space || space->theme_appearance == 0;
    if (favicon_controller_) {
      info.favicon_png = favicon_controller_->HiResFaviconPngFor(
          Profile::FromBrowserContext(contents->GetBrowserContext()),
          contents->GetLastCommittedURL(), contents, dark_background);
    }
    if (info.favicon_png.empty()) {
      if (content::NavigationEntry* entry =
              contents->GetController().GetVisibleEntry()) {
        const content::FaviconStatus& favicon = entry->GetFavicon();
        if (favicon.valid && !favicon.image.IsEmpty()) {
          info.favicon_png =
              FaviconPngForAppearance(favicon.image, dark_background);
        }
      }
    }
    CHECK(!projected.has_value());
    projected = std::move(info);
    projected_contents = contents;
  }
  if (peek_page_security_observer_) {
    peek_page_security_observer_->Watch(projected_contents);
  }
  gpui_peek_projection_.reset();
  if (projected) {
    gpui_peek_projection_ = PeekProjectionReceipt{
        projected->generation, projected->anchor_tab_id,
        projected->peek_tab_id, projected->profile_key};
  }
  SetPeekGpuiMac(gpui_handle_, projected);
#endif
}

void TangentBrowserView::SyncDisplayedLoadingToGpui() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_ || !displayed_loading_observer_) {
    return;
  }
  // Use the product's per-viewport presentation authority directly. A
  // displayed favorite is resolved in the favorites host; no Today-row or
  // space-host active-tab fallback is involved.
  content::WebContents* displayed = viewport_id_.empty()
                                        ? GetActiveWebContents()
                                        : EffectivePageWebContents();
  if (displayed && displayed->IsBeingDestroyed()) {
    displayed = nullptr;
  }
  if (displayed_loading_observer_->web_contents() == displayed) {
    return;
  }
  displayed_loading_observer_->ObserveDisplayedContents(displayed);
  OnDisplayedLoadingChanged(displayed && displayed->IsLoading(), false);
#endif
}

void TangentBrowserView::OnDisplayedLoadingChanged(bool loading,
                                                   bool is_reload) {
#if BUILDFLAG(IS_MAC)
  last_loading_ = loading;
  if (loading && is_reload) {
    ++displayed_reload_starts_;
  }
  WindowSetDisplayedLoadingGpuiMac(gpui_handle_, loading, is_reload);
  // The sidebar row's spinner reads TabInfo::is_loading, which is only
  // recomputed by a tab sync. Sync is driven by OnTabChangedAt, and that fires
  // for THIS view's own Browser -- but Tangent's tabs live in space-host
  // Browsers, which nothing here observes. So the per-row loading state never
  // refreshed and the favicon never twirled, even though the URL-bar signal
  // above was arriving correctly the whole time.
  //
  // DisplayedContentsObserver is already watching exactly the contents whose
  // load state just changed, so this is the one place that knows. Background
  // tabs in a host still cannot twirl; that needs an observer on the host
  // model, which is a larger change than restoring the affordance you lost.
  SyncTabsToAllWindows();
#endif
}

void TangentBrowserView::SyncZoomToGpui() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    return;
  }
  // Chromium persists per-host zoom via HostZoomMap; reflect the EFFECTIVE
  // active tab's current percent (the transplanted foreign tab when a
  // cross-profile space is shown, else this window's active tab — mirrors the
  // URL/nav-state push above). Re-point the zoom observer to that tab's
  // ZoomController so OnZoomChanged re-pushes on Cmd+= / Cmd+- / Cmd+0, which
  // fire NO tab-strip change.
  content::WebContents* active = EffectivePageWebContents();
  zoom::ZoomController* controller =
      active ? zoom::ZoomController::FromWebContents(active) : nullptr;
  if (controller != zoom_controller_observation_.GetSource()) {
    zoom_controller_observation_.Reset();
    if (controller) {
      zoom_controller_observation_.Observe(controller);
    }
  }
  SetZoomGpuiMac(gpui_handle_, controller ? controller->GetZoomPercent() : 100);
#endif
}

void TangentBrowserView::OnZoomChanged(
    const zoom::ZoomController::ZoomChangedEventData& data) {
  // The active tab's zoom changed (Cmd+= / Cmd+- / Cmd+0, or a per-host change
  // from another tab of the same site). Re-push the current percent.
  SyncZoomToGpui();
}

void TangentBrowserView::OnZoomControllerDestroyed(
    zoom::ZoomController* zoom_controller) {
  // The observed controller is being torn down (its tab is closing). Reset the
  // observation before the object frees (ObserverList tolerates removal during
  // this notification, and FromWebContents() already returns null).
  if (zoom_controller_observation_.IsObservingSource(zoom_controller)) {
    zoom_controller_observation_.Reset();
  }
}

void TangentBrowserView::SyncExtensionActionsToGpui() {
#if BUILDFLAG(IS_MAC) && BUILDFLAG(ENABLE_EXTENSIONS)
  if (!gpui_handle_) {
    return;
  }
  // Stage 0: the action strip shows the
  // DISPLAYED SPACE profile's extensions — on a transplanted cross-profile
  // space that is the foreign profile (its uBlock icon/badge/popup), NOT the
  // window's home profile. ActiveSpaceProfile falls back to the window's own
  // profile while the foreign profile is unloaded (identity-only, rule 3)
  // and for same-profile spaces — identical behavior to before there.
  Profile* profile = DisplayedProfile();
  ToolbarActionsModel* model =
      profile ? ToolbarActionsModel::Get(profile) : nullptr;
  if (!model) {
    SetExtensionActionsGpuiMac(gpui_handle_, {});
    return;
  }
  extensions::ExtensionActionManager* action_manager =
      extensions::ExtensionActionManager::Get(profile);
  extensions::ExtensionRegistry* registry =
      extensions::ExtensionRegistry::Get(profile);
  if (!action_manager || !registry) {
    SetExtensionActionsGpuiMac(gpui_handle_, {});
    return;
  }
  // Per-tab action state (title/badge/popup/icon) keys off the one
  // extension-visible identity gateway. Tangent tabs use their logical tab
  // id; non-Tangent tabs retain Chromium's SessionID fallback.
  int tab_id = extensions::ExtensionAction::kDefaultTabId;
  if (content::WebContents* active = EffectiveActiveWebContents()) {
    if (Profile::FromBrowserContext(active->GetBrowserContext()) == profile) {
      tab_id = extensions::ExtensionTabUtil::GetTabId(active);
    }
  }

  std::vector<GpuiExtensionActionInfo> actions;
  // Preserve Chromium's explicit pinned order, then append every unpinned
  // action in the model's stable id order for the complete extensions menu.
  std::vector<ToolbarActionsModel::ActionId> ordered_ids(
      model->pinned_action_ids().begin(), model->pinned_action_ids().end());
  for (const ToolbarActionsModel::ActionId& action_id : model->action_ids()) {
    if (!model->IsActionPinned(action_id)) {
      ordered_ids.push_back(action_id);
    }
  }
  for (const ToolbarActionsModel::ActionId& action_id : ordered_ids) {
    const extensions::Extension* extension =
        registry->enabled_extensions().GetByID(action_id);
    if (!extension) {
      continue;
    }
    extensions::ExtensionAction* action =
        action_manager->GetExtensionAction(*extension);
    if (!action) {
      continue;
    }
    GpuiExtensionActionInfo info;
    info.id = action_id;
    info.title = action->GetTitle(tab_id);
    if (info.title.empty()) {
      info.title = base::UTF16ToUTF8(model->GetExtensionName(action_id));
    }
    info.badge = action->GetDisplayBadgeText(tab_id);
    info.has_popup = action->HasPopup(tab_id);
    info.pinned = model->IsActionPinned(action_id);
    // Icon precedence mirrors ExtensionActionIconFactory::GetIcon: an
    // explicitly set per-tab icon, then a declarative icon, then the manifest
    // default (which falls back to the puzzle placeholder). GetDefaultIconImage
    // is safe to call — GetExtensionAction sets the default IconImage whenever
    // the action has a default_icon (extension_action_manager.cc:112-117), and
    // it returns the placeholder otherwise. During async IconImage decode the
    // first push may carry the fallback; the OnToolbarActionUpdated re-push
    // then delivers the real bitmap. Encoded as 1x PNG like the favicon path.
    gfx::Image icon = action->GetExplicitlySetIcon(tab_id);
    if (icon.IsEmpty()) {
      icon = action->GetDeclarativeIcon(tab_id);
    }
    if (icon.IsEmpty()) {
      icon = action->GetDefaultIconImage();
    }
    if (!icon.IsEmpty()) {
      scoped_refptr<base::RefCountedMemory> png = icon.As1xPNGBytes();
      if (png && png->size() > 0) {
        info.icon_png = std::vector<uint8_t>(png->begin(), png->end());
      }
    }
    actions.push_back(std::move(info));
  }

  SetExtensionActionsGpuiMac(gpui_handle_, actions);
#endif
}

void TangentBrowserView::RebindExtensionActionsToDisplayedProfile() {
  if (!gpui_handle_) {
    return;
  }
  Profile* profile = DisplayedProfile();

  // This method is the profile-bound feature seam for a viewport. A space
  // switch does not recreate the visible Browser, so every per-profile service
  // observation must follow the displayed context explicitly.
  if (downloads_controller_) {
    downloads_controller_->RebindProfile(profile);
  }
  if (history_controller_) {
    history_controller_->RebindProfile(profile);
  }
  if (palette_controller_) {
    palette_controller_->RebindProfile(profile);
  }

  // The registry is owned by this physical viewport and takes its fallback
  // tab list from it, never from the transient displayed presenter (retaining
  // a presenter's TabListInterface would make space switching a
  // use-after-free boundary). DisplayContext still resolves the actual
  // displayed tab before the stable viewport fallback is considered.
  browser()->GetFeatures().RebindExtensionKeybindingRegistry(profile);

  // The app-level menus (History › Recently Closed) follow the main
  // window's displayed profile; windowDidBecomeMain covers a window change,
  // this covers a space switch inside the main window.
  if (GetWidget() && GetWidget()->IsActive()) {
    FollowDisplayedProfileForAppMenus(profile);
  }

  const std::string profile_key =
      profile ? ProfileRuntimeKey(profile) : std::string();
  if (reading_list_profile_key_ != profile_key ||
      (profile && profile->IsRegularProfile() && !reading_list_bridge_)) {
    reading_list_bridge_.reset();
    reading_list_profile_key_ = profile_key;
    if (profile && profile->IsRegularProfile()) {
      reading_list_bridge_ = std::make_unique<ReadingListBridge>(
          profile,
          base::BindRepeating(&TangentBrowserView::SyncReadingListToGpui,
                              weak_factory_.GetWeakPtr()));
    }
  }
  SyncReadingListToGpui();

#if BUILDFLAG(IS_MAC) && BUILDFLAG(ENABLE_EXTENSIONS)
  // Follow the displayed space's profile so badge/install/unload updates keep
  // flowing from the profile whose actions are shown (Stage 0). Same-profile
  // spaces resolve to the window's own profile — the observation simply stays
  // put. ScopedObservation: Reset before observing a different source.
  ToolbarActionsModel* model =
      profile ? ToolbarActionsModel::Get(profile) : nullptr;
  if (!model || !toolbar_actions_model_observation_.IsObservingSource(model)) {
    toolbar_actions_model_observation_.Reset();
    if (model) {
      toolbar_actions_model_observation_.Observe(model);
    }
  }
  SyncExtensionActionsToGpui();
#endif
}

// ToolbarActionsModel::Observer — every change re-pushes the whole action strip
// (the set is tiny; a full re-push is simpler than diffing).
void TangentBrowserView::OnToolbarActionAdded(
    const ToolbarActionsModel::ActionId& id) {
  SyncExtensionActionsToGpui();
}
void TangentBrowserView::OnToolbarActionRemoved(
    const ToolbarActionsModel::ActionId& id) {
  SyncExtensionActionsToGpui();
}
void TangentBrowserView::OnToolbarActionUpdated(
    const ToolbarActionsModel::ActionId& id) {
  SyncExtensionActionsToGpui();
}
void TangentBrowserView::OnToolbarModelInitialized() {
  SyncExtensionActionsToGpui();
}
void TangentBrowserView::OnToolbarPinnedActionsChanged() {
  SyncExtensionActionsToGpui();
}
void TangentBrowserView::OnToolbarActionsModelShutdown() {
  toolbar_actions_model_observation_.Reset();
}

void TangentBrowserView::SyncSavedTabsToGpui() {
#if BUILDFLAG(IS_MAC)
  // Phase-4 SetFavorite barrier: a workspace snapshot publication and the
  // BookmarkModel observer may both reach this method during the serialized
  // transaction. Coalesce both until the bridge releases the barrier, when
  // its one pending invalidation pushes the completed state.
  if (TangentSavedTabBridge::IsFavoriteTransactionProjectionSuppressed()) {
    return;
  }
  if (!gpui_handle_) {
    return;
  }
  // Saved rows live in each space profile's BookmarkModel: one hidden
  // Tangent root per profile with one folder per space, plus one
  // profile-wide Favorites folder. Serialize every space whose profile is
  // loaded (rule 9: the swipe's cross-profile neighbor columns render from
  // already-pushed rows); the sidebar filters to the active space. Unloaded
  // profiles are skipped — identity-only fallback.
  //
  // Two walks per space:
  //  1. the profile's Favorites folder in child order — THE favorite order.
  //     Favorites are profile-level and shared across that profile's spaces,
  //     so each space's slice re-emits them tagged with that space id (the
  //     wire stays space-keyed; membership/order authority stays the single
  //     folder walk). Their LIVE instance exists only in the profile's
  //     FAVORITES host, which SyncTabsToGpui pushes under the nil space id;
  //     whether such a row is loaded or active is derived in Rust from that
  //     list rather than resolved here.
  //  2. the committed space's folder depth-first and FLAT, folder rows
  //     included (`is_folder` + `depth` carry the tree given the push
  //     order). These rows are never favorites — the
  //     folders are disjoint by construction.
  SavedProjectionSources::SourceMap saved_sources;
  if (!browser()->GetProfile()->IsOffTheRecord()) {
    saved_sources = GlobalSavedProjectionSources().Resolve();
  }
  std::vector<GpuiSavedTabInfo> saved;
  for (const workspace::SpaceRecord& space :
       TangentWorkspaceService::GetInstance()->CatalogSnapshot().spaces) {
    auto source = saved_sources.find(space.profile_key.value());
    if (source == saved_sources.end()) {
      continue;
    }
    Profile* space_profile = source->second.profile;
    TangentSavedTabBridge* bridge = source->second.bridge;
    const base::Uuid space_uuid = base::Uuid::ParseLowercase(space.id.value());
    if (!bridge || !bridge->ready() || !space_uuid.is_valid()) {
      continue;
    }
    std::vector<TangentSavedTabBridge::Row> rows = bridge->FavoriteRows();
    std::vector<TangentSavedTabBridge::Row> space_rows =
        bridge->RowsForSpace(space_uuid);
    rows.insert(rows.end(), std::make_move_iterator(space_rows.begin()),
                std::make_move_iterator(space_rows.end()));
    if (rows.empty()) {
      continue;
    }
    // Saved-row choice (a), made separately from live tabs: profile is a
    // primitive fact of the row's owning BookmarkModel domain. `space_id ->
    // profile` is WorkspaceState's separate binding, and the global space push
    // is not atomic with this per-window BookmarkModel push. Reconstructing a
    // row key through that projection can reinterpret OLD saved rows under a
    // NEW profile during rebind. Rule 19 only forbids conclusions derivable
    // from values crossing the same boundary; these values do not. Push the
    // primitive owner fact here and make it Rust's sole path to row profile.
    const std::string owning_profile_key = ProfileRuntimeKey(space_profile);
    CHECK(!owning_profile_key.empty())
        << "saved projection requires an initialized profile runtime key";
    CHECK_EQ(owning_profile_key, space.profile_key.value())
        << "saved projection profile must match its BookmarkModel owner";
    //
    // No host model is read here anymore. Whether a row's bound tab is LIVE,
    // and whether it is the tab this window DISPLAYS, are both derived in Rust
    // from the pushed tab list and the pushed active id -- the same two facts
    // that already cross the wire for every other purpose. Deriving them here
    // meant this function had to re-run whenever a TabStripModel changed AND
    // SyncTabsToGpui had to re-run whenever a BookmarkModel changed. Neither
    // obligation was expressible at a call site, so both were violated.
    uint32_t favorite_count = 0;
    for (const TangentSavedTabBridge::Row& row : rows) {
      GpuiSavedTabInfo info;
      info.profile_key = owning_profile_key;
      info.id = UuidBytesFromString(row.saved_id.AsLowercaseString());
      info.space_id = UuidBytesFromString(space.id.value());
      info.title = base::UTF16ToUTF8(row.title);
      // Folder projection: the space walk emits folder rows depth-first
      // (a folder immediately precedes its subtree), so the flat order plus
      // `depth` is the whole tree on the wire.
      info.is_folder = row.is_folder;
      info.depth = static_cast<uint8_t>(std::clamp(row.depth, 0, 255));
      info.icon = row.icon;
      if (row.is_folder) {
        // Folder rows carry no URL, favicon, favorite bit, or
        // materialization binding.
        saved.push_back(std::move(info));
        continue;
      }
      info.url = row.url.spec();
      // Same hi-res preference as the Today tabs: the controller's cached
      // per-host icon (no live WebContents for a saved row, so only the
      // FaviconService stage runs on a cache miss).
      if (favicon_controller_) {
        info.favicon_png = favicon_controller_->HiResFaviconPngFor(
            space_profile, row.url, /*contents=*/nullptr,
            space.theme_appearance == 0);
      }
      // Favorite rule: membership in the Favorites folder — nothing else.
      // THE favorites order: one ordinal per favorite, assigned by the
      // single Favorites folder walk. GPUI renders favorites from these
      // rows sorted by this ordinal alone — there is no live-pinned list.
      info.is_favorite = row.is_favorite;
      if (info.is_favorite) {
        info.favorite_index = favorite_count++;
        if (row.tab_id.is_valid()) {
          const workspace::ProfileScopedAnchor anchor{
              workspace::ProfileKey(owning_profile_key),
              workspace::TabId(row.tab_id.AsLowercaseString())};
          const workspace::PeekRecord* peek =
              TangentWorkspaceService::GetInstance()->state().FindPeek(anchor);
          if (peek) {
            // Pushed row fact: Rust receives this on every copy of the anchor
            // tile and never joins a separate Peek list against favorites.
            info.has_peek = true;
            Browser* peek_host = TangentPresenterManager::GetInstance()->ResolvePeekHost(
                peek->peek_host_incarnation);
            content::WebContents* peek_contents =
                peek_host ? TangentTabId::FindInModel(
                                peek_host->tab_strip_model(),
                                base::Uuid::ParseLowercase(
                                    peek->peek_tab_id.value()))
                          : nullptr;
            if (peek_contents && peek_contents->IsBeingDestroyed()) {
              peek_contents = nullptr;
            }
            info.peek_is_loading =
                peek->phase == workspace::PeekPhase::kOpening ||
                (peek_contents && peek_contents->IsLoading());
            if (peek_contents) {
              content::NavigationEntry* entry =
                  peek_contents->GetController().GetLastCommittedEntry();
              if (entry && entry->GetFavicon().valid) {
                info.peek_favicon_png = FaviconPngForAppearance(
                    entry->GetFavicon().image,
                    /*dark_background=*/space.theme_appearance == 0);
              }
            }
          }
        }
      }
      // THE fact this row contributes about live state: which durable tab
      // identity it binds, if any. Resolving that identity against a host
      // model -- the old is_loaded/is_active -- is Rust's job now.
      if (row.tab_id.is_valid()) {
        info.tab_id = UuidBytesFromString(row.tab_id.AsLowercaseString());
      }
      saved.push_back(std::move(info));
    }
  }
  SetSavedTabsGpuiMac(gpui_handle_, saved);
#endif
}

void TangentBrowserView::HandleSavedTabActivated(
    workspace::SavedTarget target) {
  MaterializeOrActivateSavedTab(std::move(target));
}

void TangentBrowserView::MaterializeOrActivateSavedTab(
    workspace::SavedTarget target) {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const auto resolved = service->Resolve(target);
  if (!resolved || ActiveSpaceIdString() != target.space_id.value()) {
    return;
  }
  const base::Uuid guid = base::Uuid::ParseLowercase(target.saved_id.value());
  const base::Uuid space_id = base::Uuid::ParseLowercase(target.space_id.value());
  std::optional<TangentSavedTabBridge::Row> row =
      resolved.bridge->RowForSavedId(space_id, guid);
  if (!row || !row->tab_id.is_valid()) {
    return;
  }
  if (row->is_favorite) {
    // Favorites are per-profile shared live instances backed by the
    // profile's FAVORITES host — never by
    // the committed space's host, so cross-space activation cannot leak any
    // space host's active tab.
    MaterializeOrActivateFavorite(*row, resolved.profile);
    return;
  }
  const base::Uuid tab_id = row->tab_id;
  // The row's own space host, named by the command target. The
  // ActiveSpaceIdString() comparison above only authorizes the command; it
  // is never where the tab is looked up or born.
  Browser* host = service->SpaceHostBrowser(target.space_id.value());
  if (host && FindTabByUuidInModel(host->tab_strip_model(), tab_id)) {
    HandleTabSelected(workspace::TabTarget{target.profile_key,
                                           workspace::TabId(
                                               tab_id.AsLowercaseString())});
    return;
  }
  // The saved row (already resolved above for the durable tab id) is the sole
  // URL authority for materialization.
  const GURL url = row->url;
  if (!url.is_valid()) {
    return;
  }
  // Materialization writes the saved GUID into the explicit space entry before
  // mounting, so it can never flash in Today or be attributed by a shell
  // Browser's active space. It goes straight to the target's host: the
  // address-bar router (OpenGpuiUrl) re-derived the space from the window
  // and dropped the birth whenever the transplant disagreed with the
  // displayed tab.
  if (!host) {
    LOG(ERROR) << "Cannot materialize saved row: its space has no host "
               << target.space_id.value();
    return;
  }
  MaterializeGpuiUrlInSpace(host, target.space_id.value(), url, guid);
}

void TangentBrowserView::MaterializeOrActivateFavorite(
    const TangentSavedTabBridge::Row& row,
    Profile* profile) {
  const base::Uuid tab_id = row.tab_id;
  const TangentWorkspaceService::ResolvedTabTarget live =
      FindProfileLiveTab(profile, tab_id);
  if (live) {
    if (live.is_favorite) {
      HandleTabSelected(TabTargetForContents(live.contents));
      return;
    }
    const base::Uuid source_space = base::Uuid::ParseLowercase(
        live.space_id ? live.space_id->value() : std::string());
    if (!source_space.is_valid()) {
      return;
    }
    TangentWorkspaceService::GetInstance()->SetFavorite(
        SavedTargetForRow(profile, source_space, row),
        tab_id.AsLowercaseString(), /*favorite=*/true,
        base::BindOnce(
            [](base::WeakPtr<TangentBrowserView> view,
               workspace::TabTarget resolved_tab,
               workspace::FavoriteMutationOutcome outcome) {
              if (view &&
                  outcome == workspace::FavoriteMutationOutcome::kCommitted) {
                view->HandleTabSelected(std::move(resolved_tab));
                view->SyncTabsToAllWindows();
                view->SyncSavedTabsToAllWindows();
              }
            },
            weak_factory_.GetWeakPtr(), TabTargetForContents(live.contents)));
    return;
  }
  TangentPresenterManager* hosts = TangentPresenterManager::GetInstance();
  // Lazy per-profile favorites host, created with kFavoritesHost identity in
  // CreateParams on the profile's first favorite materialization.
  Browser* favorites_host = hosts->GetOrCreateFavoritesBrowser(profile);
  if (!favorites_host) {
    LOG(ERROR) << "Tangent: cannot create favorites host for favorite "
               << row.saved_id;
    return;
  }
  TabStripModel* favorites_model = favorites_host->tab_strip_model();
  // Row-scoped resolution (Phase 4.3): a favorite materialization resolves
  // ONLY in the favorites host. Pre-user space-host adoption and duplicate
  // reaping were deleted outright; no migration path remains.
  content::WebContents* instance =
      FindTabByUuidInModel(favorites_model, tab_id);
  if (!instance) {
    // Not live anywhere: materialize into the FAVORITES host from the row's
    // durable identity + URL (the row is the sole URL authority). Mirrors
    // MaterializeGpuiUrlInSpace's restored-tab path, minus space
    // attribution.
    if (!row.url.is_valid()) {
      return;
    }
    VLOG(1) << "Tangent: materializing favorite " << tab_id
            << " fresh in the FAVORITES host (not live anywhere)";
    sessions::SerializedNavigationEntry navigation;
    navigation.set_index(0);
    navigation.set_virtual_url(row.url);
    navigation.set_transition_type(ui::PAGE_TRANSITION_AUTO_BOOKMARK);
    navigation.set_is_restored(true);
    std::vector<sessions::SerializedNavigationEntry> navigations;
    navigations.push_back(std::move(navigation));
    std::map<std::string, std::string> extra_data;
    extra_data.emplace(std::string(TangentTabId::kExtraDataKey),
                       tab_id.AsLowercaseString());
    instance = chrome::AddRestoredTab(
        favorites_host, navigations, favorites_model->count(),
        /*selected_navigation=*/0, /*extension_app_id=*/std::string(),
        /*group=*/std::nullopt, /*select=*/true,
        /*pin=*/false, base::TimeTicks(), base::Time(),
        /*session_storage_namespace=*/nullptr,
        sessions::SerializedUserAgentOverride(), extra_data,
        /*from_session_restore=*/false,
        /*is_active_browser=*/std::nullopt);
    const base::Uuid* restored_id =
        instance ? TangentTabId::Get(instance) : nullptr;
    if (!restored_id || *restored_id != tab_id) {
      if (instance) {
        favorites_model->CloseWebContentsAt(
            favorites_model->GetIndexOfWebContents(instance),
            TabCloseTypes::CLOSE_NONE);
      }
      LOG(ERROR) << "Tangent: failed to restore favorite stable identity";
      return;
    }
  }
  // Present the shared instance through the workspace SelectTab op: checked
  // native attach from the favorites host, displayed-tab commit, NO
  // ActivateTabAt on any space host — a focused viewport's favorite display
  // activates in the FAVORITES host instead.
  HandleTabSelected(TabTargetForContents(instance));
  SyncTabsToAllWindows();
  SyncSavedTabsToAllWindows();
}

void TangentBrowserView::HandleSavedTabUnloaded(
    workspace::SavedTarget target) {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const auto resolved = service->Resolve(target);
  if (!resolved) {
    return;
  }
  Profile* profile = resolved.profile;
  TangentSavedTabBridge* bridge = resolved.bridge;
  const base::Uuid guid = base::Uuid::ParseLowercase(target.saved_id.value());
  const base::Uuid space_id = base::Uuid::ParseLowercase(target.space_id.value());
  std::optional<TangentSavedTabBridge::Row> row =
      bridge ? bridge->RowForSavedId(space_id, guid) : std::nullopt;
  if (!row || !row->tab_id.is_valid()) {
    return;
  }
  const base::Uuid tab_id = row->tab_id;
  if (row->is_favorite) {
    // A favorite's live instance lives in the profile's FAVORITES host
    //; unload closes it there. The
    // displayed-tab record (if this or another viewport presents it)
    // resolves to nothing after the removal and the deferred refresh falls
    // back per the resolution chain. Favorite resolution is favorites-host
    // only; there is no space-host fallback.
    Browser* favorites_host =
        TangentPresenterManager::GetInstance()->GetFavoritesBrowser(profile);
    TabStripModel* favorites_model =
        favorites_host ? favorites_host->tab_strip_model() : nullptr;
    content::WebContents* instance =
        favorites_model ? FindTabByUuidInModel(favorites_model, tab_id)
                        : nullptr;
    const int index = favorites_model
                          ? favorites_model->GetIndexOfWebContents(instance)
                          : TabStripModel::kNoTab;
    if (instance && index != TabStripModel::kNoTab) {
      favorites_model->CloseWebContentsAt(
          index, TabCloseTypes::CLOSE_USER_GESTURE |
                     TabCloseTypes::CLOSE_CREATE_HISTORICAL_TAB);
      return;
    }
    return;
  }
  Browser* host = nullptr;
  const auto hosts = service->LiveSpaceHosts();
  for (const auto& [host_space_id, candidate] : hosts) {
    if (host_space_id == target.space_id.value()) {
      host = candidate;
      break;
    }
  }
  content::WebContents* contents =
      host ? FindTabByUuidInModel(host->tab_strip_model(), tab_id) : nullptr;
  if (!host || !contents ||
      host->tab_strip_model()->GetIndexOfWebContents(contents) ==
          TabStripModel::kNoTab) {
    return;
  }
  // The unload is the TabStripModel removal itself: the row persists in its
  // folder either way, and "unloaded" is just the absence of a live tab with
  // its identity, so there is no unload state to record. A canceled
  // beforeunload leaves the tab, and therefore the projection, as it was.
  // (A write-only pending-unload map stood here; nothing ever read it.)
  HandleTabClosed(workspace::TabTarget{
      target.profile_key, workspace::TabId(tab_id.AsLowercaseString())});
}

void TangentBrowserView::HandleSavedTabFavoriteChanged(
    workspace::SavedTarget target,
    bool favorite) {
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  if (!resolved) {
    return;
  }
  const base::Uuid guid = base::Uuid::ParseLowercase(target.saved_id.value());
  const base::Uuid space_id = base::Uuid::ParseLowercase(target.space_id.value());
  // Thin UI adapter: resolve the durable tab binding, then enqueue the one
  // coordinator transaction. All host movement, durable commit, display
  // re-record, publication, and failure snap-back live behind that op.
  const std::optional<TangentSavedTabBridge::Row> row =
      resolved.bridge->RowForSavedId(space_id, guid);
  if (!row || row->is_folder || !row->tab_id.is_valid()) {
    return;
  }
  TangentWorkspaceService::GetInstance()->SetFavorite(
      std::move(target), row->tab_id.AsLowercaseString(), favorite);
}

void TangentBrowserView::HandleFavoriteReordered(
    workspace::SavedTarget target,
    std::optional<TangentSavedTabBridge::InsertBefore> before) {
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  if (!resolved) {
    return;
  }
  const base::Uuid guid = base::Uuid::ParseLowercase(target.saved_id.value());
  // One observed, synced move within the Favorites folder; child order is
  // the sole favorites order, so the re-push closes the loop.
  if (resolved.bridge->ReorderFavorite(guid, before)) {
    SyncSavedTabsToAllWindows();
  }
}

void TangentBrowserView::HandleSavedFolderCreate(
    workspace::ProfileKey profile_key,
    const std::string& space_id) {
  // The space menu can target any space in the rail, not just the displayed
  // one — resolve the space's own (loaded) profile, as the saved sync does.
  const std::optional<workspace::SpaceRecord> space =
      TangentWorkspaceService::GetInstance()->FindSpace(space_id);
  if (!space || space->profile_key != profile_key) {
    return;
  }
  Profile* profile =
      FindLoadedSpaceProfile(LoadedSpaceProfiles(browser()->GetProfile()),
                             space->profile_key.value());
  TangentSavedTabBridge* bridge = TangentSavedTabBridge::GetForProfile(profile);
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  if (!bridge || !bridge->ready() || !space_uuid.is_valid()) {
    return;
  }
  const std::optional<base::Uuid> folder_id =
      bridge->CreateFolder(space_uuid, space->name, u"New Folder");
  if (!folder_id) {
    return;
  }
  // Push the new folder row to every window FIRST so the rename editor's
  // seed (the row title) exists in this window's projection, then open the
  // inline rename for it — only when the folder is in THIS window's
  // displayed space (the editor renders in that space's column).
  SyncSavedTabsToAllWindows();
  if (gpui_handle_ && space_id == ActiveSpaceIdString()) {
    BeginSavedFolderRenameGpuiMac(gpui_handle_, folder_id->AsLowercaseString(),
                                  ProfileRuntimeKey(profile), space_id);
    GrabKeyboardForGpui();
  }
}

void TangentBrowserView::HandleSavedRenamed(workspace::SavedTarget target,
                                            const std::string& name,
                                            bool expect_folder) {
  // An editor belongs to the presented space that opened it. A switch cancels
  // that authority to commit; this comparison is only an authorization check.
  // Object lookup still uses the complete command target below, never ambient
  // DisplayedProfile() state.
  if (target.space_id.value() != ActiveSpaceIdString()) {
    return;
  }
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  if (!resolved || name.empty() ||
      resolved.node->is_folder() != expect_folder ||
      (!expect_folder && !resolved.node->is_url())) {
    return;
  }
  const base::Uuid guid = base::Uuid::ParseLowercase(target.saved_id.value());
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(target.space_id.value());
  if (resolved.bridge->RenameNode(space_id, guid, base::UTF8ToUTF16(name),
                                  expect_folder)) {
    SyncSavedTabsToAllWindows();
  }
}

void TangentBrowserView::HandleSavedTabMovedToFolder(
    workspace::SavedTarget target,
    const std::string& folder_id,
    std::optional<TangentSavedTabBridge::InsertBefore> before) {
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  if (!resolved) {
    return;
  }
  TangentSavedTabBridge* bridge = resolved.bridge;
  const base::Uuid guid = base::Uuid::ParseLowercase(target.saved_id.value());
  const base::Uuid space_id = base::Uuid::ParseLowercase(target.space_id.value());
  // Empty folder_id targets the space folder root; the bridge fails closed
  // on anything outside the space tree (favorites move via SetFavorite).
  std::optional<base::Uuid> folder;
  if (!folder_id.empty()) {
    const base::Uuid parsed = base::Uuid::ParseLowercase(folder_id);
    if (!parsed.is_valid()) {
      return;
    }
    folder = parsed;
  }
  const std::optional<TangentSavedTabBridge::Row> row =
      bridge->RowForSavedId(space_id, guid);
  if (row && row->is_favorite && !row->is_folder && row->tab_id.is_valid()) {
    // One durable intent crosses the UI boundary. The coordinator holds it
    // behind any profile rebind, moves the live instance with an exact receipt,
    // then moves the BookmarkModel row directly into this placement. The
    // placement stays identities until that commit resolves it.
    TangentWorkspaceService::GetInstance()->MoveFavoriteToFolder(
        std::move(target), row->tab_id.AsLowercaseString(),
        workspace::SavedRowPlacement{
            folder_id,
            before ? std::make_optional(before->value().AsLowercaseString())
                   : std::nullopt});
    return;
  }
  if (bridge->MoveRow(space_id, guid, folder, before)) {
    SyncSavedTabsToAllWindows();
  }
}

bool TangentBrowserView::MaybeUnloadPersistentTabOnClose() {
  // Cmd+W routing (see HandleBrowserCommand):
  //   saved/favorite materialization -> unload (the row survives, unbound,
  //                                     in its folder)
  //   plain tab                      -> false (HandleBrowserCommand closes
  //                                     it through the transplant-aware
  //                                     HandleTabClosed path)
  // The old pinned-favorite fallback is gone with the unloaded-favorite
  // bit: a favorite always IS a row in the profile's Favorites folder, so
  // RowForTabId (which searches that folder too) already routes it here.
  content::WebContents* active = EffectiveActiveWebContents();
  if (!active) {
    return false;
  }
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  Browser* host = service->CommittedSpaceBrowser(viewport_id_);
  TabStripModel* model = host ? host->tab_strip_model() : nullptr;
  int active_index =
      model ? model->GetIndexOfWebContents(active) : TabStripModel::kNoTab;
  if (active_index == TabStripModel::kNoTab &&
      service->DisplayedTabIsFavorite(viewport_id_)) {
    // A displayed FAVORITE lives in the profile's favorites host
    //; Cmd+W on it unloads the row like
    // any persistent tab.
    Browser* favorites_host = service->FavoritesHostBrowser(viewport_id_);
    model = favorites_host ? favorites_host->tab_strip_model() : nullptr;
    active_index =
        model ? model->GetIndexOfWebContents(active) : TabStripModel::kNoTab;
  }
  if (active_index == TabStripModel::kNoTab) {
    return false;
  }
  const base::Uuid tab_uuid = TangentTabId::GetOrCreate(active);
  Profile* profile = DisplayedProfile();
  TangentSavedTabBridge* bridge = TangentSavedTabBridge::GetForProfile(profile);
  const base::Uuid space_id = base::Uuid::ParseLowercase(ActiveSpaceIdString());
  std::optional<TangentSavedTabBridge::Row> saved =
      bridge ? bridge->RowForTabId(space_id, tab_uuid) : std::nullopt;
  if (!saved) {
    return false;
  }
  // Saved materialization: close the contents, keep the row (unloaded).
  HandleSavedTabUnloaded(SavedTargetForRow(profile, space_id, *saved));
  return true;
}

void TangentBrowserView::SyncReadingListToGpui() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    return;
  }
  // The reading list is a per-profile synced list (Chromium's
  // ReadingListModel); this viewport follows the displayed profile. Push
  // newest-first so GPUI renders the most-recently-added entry at the top.
  std::vector<GpuiReadingListEntryInfo> entries;
  Profile* profile = DisplayedProfile();
  ReadingListModel* model =
      profile ? ReadingListModelFactory::GetForBrowserContext(profile)
              : nullptr;
  if (model && model->loaded()) {
    for (const GURL& url : model->GetKeys()) {
      scoped_refptr<const ReadingListEntry> entry = model->GetEntryByURL(url);
      if (!entry) {
        continue;
      }
      GpuiReadingListEntryInfo info;
      info.url = entry->URL().spec();
      info.title = entry->Title();
      info.is_read = entry->IsRead();
      // CreationTime() is microseconds since the Unix epoch.
      info.added_time_unix_sec =
          entry->CreationTime() / base::Time::kMicrosecondsPerSecond;
      entries.push_back(std::move(info));
    }
    std::sort(entries.begin(), entries.end(),
              [](const GpuiReadingListEntryInfo& a,
                 const GpuiReadingListEntryInfo& b) {
                return a.added_time_unix_sec > b.added_time_unix_sec;
              });
  }
  SetReadingListGpuiMac(gpui_handle_, entries);
#endif
}

void TangentBrowserView::HandleReadingListAdd() {
  content::WebContents* contents = EffectiveActiveWebContents();
  if (!contents) {
    return;
  }
  Profile* profile = DisplayedProfile();
  if (!profile || !profile->IsRegularProfile()) {
    return;
  }
  ReadingListModel* model =
      ReadingListModelFactory::GetForBrowserContext(profile);
  if (!model || !model->loaded()) {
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

void TangentBrowserView::HandleReadingListOpen(const std::string& url_string) {
  GURL url(url_string);
  if (!url.is_valid()) {
    return;
  }
  OpenGpuiUrl("new_tab", url);
}

void TangentBrowserView::HandleReadingListRemove(
    const std::string& url_string) {
  GURL url(url_string);
  if (!url.is_valid()) {
    return;
  }
  Profile* profile = DisplayedProfile();
  if (!profile || !profile->IsRegularProfile()) {
    return;
  }
  ReadingListModel* model =
      ReadingListModelFactory::GetForBrowserContext(profile);
  if (!model || !model->loaded()) {
    return;
  }
  model->RemoveEntryByURL(url, FROM_HERE);
}

void TangentBrowserView::HandleReadingListMarkRead(
    const std::string& url_string,
    bool read) {
  GURL url(url_string);
  if (!url.is_valid()) {
    return;
  }
  Profile* profile = DisplayedProfile();
  if (!profile || !profile->IsRegularProfile()) {
    return;
  }
  ReadingListModel* model =
      ReadingListModelFactory::GetForBrowserContext(profile);
  if (!model || !model->loaded()) {
    return;
  }
  model->SetReadStatusIfExists(url, read);
}

void TangentBrowserView::ShowSpaceContextMenu(const std::string& space_id) {
  const std::optional<workspace::SpaceRecord> space =
      TangentWorkspaceService::GetInstance()->FindSpace(space_id);
  if (!space) {
    return;
  }
  menu_target_space_id_ = space_id;
  menu_target_space_profile_key_ = space->profile_key;
  menu_profile_targets_.clear();

  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(kSpaceMenuRename, u"Rename");
  model->AddItem(kSpaceMenuChangeIcon, u"Change Icon…");
  model->AddItem(kSpaceMenuAppearance, u"Appearance…");

  auto profile_submenu = std::make_unique<ui::SimpleMenuModel>(this);
  if (ProfileManager* pm = g_browser_process->profile_manager()) {
    int cmd = kSpaceMenuProfileBase;
    for (ProfileAttributesEntry* entry : VisibleProfiles(pm)) {
      menu_profile_targets_[cmd] = entry->GetPath().BaseName().AsUTF8Unsafe();
      profile_submenu->AddItem(cmd, entry->GetName());
      ++cmd;
    }
    if (!menu_profile_targets_.empty()) {
      profile_submenu->AddSeparator(ui::NORMAL_SEPARATOR);
    }
    profile_submenu->AddItem(kSpaceMenuNewProfile, u"New Profile…");
  }
  space_profile_menu_model_ = std::move(profile_submenu);
  model->AddSubMenu(kSpaceMenuChangeProfile, u"Change Profile",
                    space_profile_menu_model_.get());

  // Saved-tab folders: this menu is the saved section's context menu (the
  // space header's three-dots AND its right-click), so folder creation lives
  // here.
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kSpaceMenuNewFolder, u"New Folder");

  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kSpaceMenuDelete, u"Delete Space");
  space_menu_model_ = std::move(model);

  space_menu_runner_ = std::make_unique<views::MenuRunner>(
      space_menu_model_.get(), views::MenuRunner::CONTEXT_MENU);
  gfx::Point cursor = display::Screen::Get()->GetCursorScreenPoint();
  space_menu_runner_->RunMenuAt(GetWidget(), /*button_controller=*/nullptr,
                                gfx::Rect(cursor, gfx::Size()),
                                views::MenuAnchorPosition::kTopLeft,
                                ui::mojom::MenuSourceType::kMouse);
}

void TangentBrowserView::ShowExtensionContextMenu(
    const std::string& extension_id) {
#if BUILDFLAG(ENABLE_EXTENSIONS)
  Profile* profile = DisplayedProfile();
  extensions::ExtensionRegistry* registry =
      profile ? extensions::ExtensionRegistry::Get(profile) : nullptr;
  const extensions::Extension* extension =
      registry ? registry->enabled_extensions().GetByID(extension_id) : nullptr;
  ToolbarActionsModel* toolbar_model =
      profile ? ToolbarActionsModel::Get(profile) : nullptr;
  if (!extension || !toolbar_model || !toolbar_model->HasAction(extension_id)) {
    return;
  }

  menu_target_extension_id_ = extension_id;
  menu_target_extension_profile_ = profile->GetWeakPtr();
  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(
      kExtensionMenuTogglePin,
      toolbar_model->IsActionPinned(extension_id) ? u"Unpin" : u"Pin");
  if (extensions::OptionsPageInfo::HasOptionsPage(extension)) {
    model->AddItem(kExtensionMenuOptions, u"Options");
  }
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kExtensionMenuManage, u"Manage extension");
  model->AddItem(kExtensionMenuRemove, u"Remove…");
  space_menu_model_ = std::move(model);
  space_menu_runner_ = std::make_unique<views::MenuRunner>(
      space_menu_model_.get(), views::MenuRunner::CONTEXT_MENU);
  gfx::Point cursor = display::Screen::Get()->GetCursorScreenPoint();
  space_menu_runner_->RunMenuAt(GetWidget(), /*button_controller=*/nullptr,
                                gfx::Rect(cursor, gfx::Size()),
                                views::MenuAnchorPosition::kTopLeft,
                                ui::mojom::MenuSourceType::kMouse);
#endif
}

void TangentBrowserView::ShowSavedFolderContextMenu(
    workspace::SavedTarget target) {
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(target.space_id.value());
  const base::Uuid folder_uuid =
      base::Uuid::ParseLowercase(target.saved_id.value());
  const std::optional<TangentSavedTabBridge::FolderInfo> info =
      resolved && space_id.is_valid() && folder_uuid.is_valid()
          ? resolved.bridge->GetFolderInfo(space_id, folder_uuid)
          : std::nullopt;
  if (!info) {
    return;
  }

  menu_target_saved_ = std::move(target);
  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(kSavedMenuRename, u"Rename");
  model->AddItem(kSavedFolderMenuSetIcon, u"Set icon");
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kSavedFolderMenuDelete, u"Delete folder");
  std::u16string destructive = u"Delete folder and ";
  destructive.append(base::NumberToString16(info->descendant_count));
  destructive.append(u" items…");
  model->AddItem(kSavedFolderMenuDeleteWithContents, destructive);
  space_menu_model_ = std::move(model);
  space_menu_runner_ = std::make_unique<views::MenuRunner>(
      space_menu_model_.get(), views::MenuRunner::CONTEXT_MENU);
  const gfx::Point cursor = display::Screen::Get()->GetCursorScreenPoint();
  space_menu_runner_->RunMenuAt(GetWidget(), /*button_controller=*/nullptr,
                                gfx::Rect(cursor, gfx::Size()),
                                views::MenuAnchorPosition::kTopLeft,
                                ui::mojom::MenuSourceType::kMouse);
}

void TangentBrowserView::ShowSavedTabContextMenu(
    workspace::SavedTarget target) {
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  if (!resolved || !resolved.node->is_url()) {
    return;
  }

  menu_target_saved_ = std::move(target);
  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(kSavedMenuRename, u"Rename");
  space_menu_model_ = std::move(model);
  space_menu_runner_ = std::make_unique<views::MenuRunner>(
      space_menu_model_.get(), views::MenuRunner::CONTEXT_MENU);
  const gfx::Point cursor = display::Screen::Get()->GetCursorScreenPoint();
  space_menu_runner_->RunMenuAt(GetWidget(), /*button_controller=*/nullptr,
                                gfx::Rect(cursor, gfx::Size()),
                                views::MenuAnchorPosition::kTopLeft,
                                ui::mojom::MenuSourceType::kMouse);
}

void TangentBrowserView::ShowTabContextMenu(workspace::TabTarget command) {
  const auto target = TangentWorkspaceService::GetInstance()->Resolve(command);
  if (!target) {
    return;
  }
  menu_target_tab_ = std::move(command);
  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(kTabMenuRename, u"Rename…");
  model->AddItem(kTabMenuCopyLink, u"Copy Link");
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kTabMenuClose, u"Close Tab");
  if (target.is_favorite) {
    model->AddSeparator(ui::NORMAL_SEPARATOR);
    model->AddItem(kTabMenuRemoveFavorite, u"Remove Favorite");
  }
  space_menu_model_ = std::move(model);
  space_menu_runner_ = std::make_unique<views::MenuRunner>(
      space_menu_model_.get(), views::MenuRunner::CONTEXT_MENU);
  gfx::Point cursor = display::Screen::Get()->GetCursorScreenPoint();
  space_menu_runner_->RunMenuAt(GetWidget(), /*button_controller=*/nullptr,
                                gfx::Rect(cursor, gfx::Size()),
                                views::MenuAnchorPosition::kTopLeft,
                                ui::mojom::MenuSourceType::kMouse);
}

bool TangentBrowserView::IsCommandIdChecked(int command_id) const {
  return false;
}

bool TangentBrowserView::IsCommandIdEnabled(int command_id) const {
#if BUILDFLAG(ENABLE_EXTENSIONS)
  if (command_id == kExtensionMenuTogglePin) {
    Profile* profile = menu_target_extension_profile_.get();
    ToolbarActionsModel* model =
        profile ? ToolbarActionsModel::Get(profile) : nullptr;
    return model && model->HasAction(menu_target_extension_id_) &&
           !model->IsActionForcePinned(menu_target_extension_id_);
  }
#endif
  return true;
}

void TangentBrowserView::ExecuteCommand(int command_id, int event_flags) {
  const auto resolve_menu_tab = [this]() {
    if (!menu_target_tab_) {
      return TangentWorkspaceService::ResolvedTabTarget();
    }
    return TangentWorkspaceService::GetInstance()->Resolve(*menu_target_tab_);
  };
  switch (command_id) {
    case kExtensionMenuTogglePin: {
#if BUILDFLAG(ENABLE_EXTENSIONS)
      Profile* profile = menu_target_extension_profile_.get();
      ToolbarActionsModel* model =
          profile ? ToolbarActionsModel::Get(profile) : nullptr;
      if (model && model->HasAction(menu_target_extension_id_) &&
          !model->IsActionForcePinned(menu_target_extension_id_)) {
        model->SetActionVisibility(
            menu_target_extension_id_,
            !model->IsActionPinned(menu_target_extension_id_));
      }
#endif
      return;
    }
    case kExtensionMenuOptions: {
#if BUILDFLAG(ENABLE_EXTENSIONS)
      Profile* profile = menu_target_extension_profile_.get();
      extensions::ExtensionRegistry* registry =
          profile ? extensions::ExtensionRegistry::Get(profile) : nullptr;
      const extensions::Extension* extension =
          registry ? registry->enabled_extensions().GetByID(
                         menu_target_extension_id_)
                   : nullptr;
      content::WebContents* contents = EffectiveActiveWebContents();
      if (extension && contents && contents->GetBrowserContext() == profile &&
          extensions::OptionsPageInfo::HasOptionsPage(extension)) {
        extensions::ExtensionTabUtil::OpenOptionsPageFromWebContents(extension,
                                                                     contents);
      }
#endif
      return;
    }
    case kExtensionMenuManage: {
#if BUILDFLAG(ENABLE_EXTENSIONS)
      Profile* profile = menu_target_extension_profile_.get();
      Browser* owner = EffectiveCommandBrowser();
      if (profile && owner && owner->GetProfile() == profile) {
        chrome::ShowExtensions(owner, menu_target_extension_id_);
      }
#endif
      return;
    }
    case kExtensionMenuRemove: {
#if BUILDFLAG(ENABLE_EXTENSIONS)
      Profile* profile = menu_target_extension_profile_.get();
      extensions::ExtensionRegistry* registry =
          profile ? extensions::ExtensionRegistry::Get(profile) : nullptr;
      const extensions::Extension* extension =
          registry ? registry->enabled_extensions().GetByID(
                         menu_target_extension_id_)
                   : nullptr;
      if (profile && extension && GetWidget()) {
        TangentExtensionUninstallHelper::Begin(
            profile, GetWidget()->GetNativeWindow(), extension);
      }
#endif
      return;
    }
    case kSavedMenuRename: {
      if (!menu_target_saved_ ||
          menu_target_saved_->space_id.value() != ActiveSpaceIdString()) {
        return;
      }
      const auto resolved =
          TangentWorkspaceService::GetInstance()->Resolve(*menu_target_saved_);
      if (!resolved) {
        return;
      }
      if (resolved.node->is_folder()) {
        BeginSavedFolderRenameGpuiMac(
            gpui_handle_, menu_target_saved_->saved_id.value(),
            menu_target_saved_->profile_key.value(),
            menu_target_saved_->space_id.value());
      } else if (resolved.node->is_url()) {
        BeginSavedTabRenameGpuiMac(
            gpui_handle_, menu_target_saved_->saved_id.value(),
            menu_target_saved_->profile_key.value(),
            menu_target_saved_->space_id.value());
      } else {
        return;
      }
      GrabKeyboardForGpui();
      return;
    }
    case kSavedFolderMenuSetIcon:
      if (!menu_target_saved_ ||
          !TangentWorkspaceService::GetInstance()->Resolve(
              *menu_target_saved_)) {
        return;
      }
      BeginSavedFolderIconPickerGpuiMac(
          gpui_handle_, menu_target_saved_->saved_id.value(),
          menu_target_saved_->profile_key.value(),
          menu_target_saved_->space_id.value());
      GrabKeyboardForGpui();
      return;
    case kSavedFolderMenuDelete: {
      if (!menu_target_saved_) {
        return;
      }
      const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(
          *menu_target_saved_);
      const base::Uuid space_id =
          base::Uuid::ParseLowercase(menu_target_saved_->space_id.value());
      const base::Uuid folder_id =
          base::Uuid::ParseLowercase(menu_target_saved_->saved_id.value());
      if (resolved && space_id.is_valid() && folder_id.is_valid()) {
        resolved.bridge->DeleteFolderPromotingChildren(space_id, folder_id);
      }
      return;
    }
    case kSavedFolderMenuDeleteWithContents: {
      if (!menu_target_saved_) {
        return;
      }
      const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(
          *menu_target_saved_);
      const base::Uuid space_id =
          base::Uuid::ParseLowercase(menu_target_saved_->space_id.value());
      const base::Uuid folder_id =
          base::Uuid::ParseLowercase(menu_target_saved_->saved_id.value());
      const std::optional<TangentSavedTabBridge::FolderInfo> info =
          resolved && space_id.is_valid() && folder_id.is_valid()
              ? resolved.bridge->GetFolderInfo(space_id, folder_id)
              : std::nullopt;
      if (!info || !GetWidget()) {
        return;
      }
      std::u16string message = u"Delete “";
      message.append(info->title);
      message.append(u"” and all ");
      message.append(base::NumberToString16(info->descendant_count));
      message.append(u" items inside it?");
      chrome::ShowQuestionMessageBoxAsync(
          GetWidget()->GetNativeWindow(), u"Delete folder and contents?",
          message,
          base::BindOnce(
              [](workspace::SavedTarget target,
                 chrome::MessageBoxResult result) {
                if (result != chrome::MESSAGE_BOX_RESULT_YES) {
                  return;
                }
                const auto resolved =
                    TangentWorkspaceService::GetInstance()->Resolve(target);
                const base::Uuid space_id =
                    base::Uuid::ParseLowercase(target.space_id.value());
                const base::Uuid folder_id =
                    base::Uuid::ParseLowercase(target.saved_id.value());
                if (resolved && space_id.is_valid() && folder_id.is_valid()) {
                  resolved.bridge->DeleteFolderWithContents(space_id,
                                                            folder_id);
                }
              },
              *menu_target_saved_));
      return;
    }
    case kTabMenuRename: {
      const auto target = resolve_menu_tab();
      if (target) {
        BeginTabRenameGpuiMac(
            gpui_handle_, menu_target_tab_->tab_id.value(),
            menu_target_tab_->profile_key.value());
        GrabKeyboardForGpui();
      }
      return;
    }
    case kTabMenuCopyLink: {
      const auto target = resolve_menu_tab();
      if (target) {
        ui::ScopedClipboardWriter writer(ui::ClipboardBuffer::kCopyPaste);
        writer.WriteText(base::UTF8ToUTF16(
            TangentDisplayUrl(target.contents->GetVisibleURL())));
      }
      return;
    }
    case kTabMenuClose:
      if (resolve_menu_tab()) {
        HandleTabClosed(*menu_target_tab_);
      }
      return;
    case kTabMenuRemoveFavorite: {
      const auto target = resolve_menu_tab();
      if (target && target.is_favorite) {
        HandleTabFavoriteSet(*menu_target_tab_, /*favorite=*/false);
      }
      return;
    }
    case kSpaceMenuRename:
      // Start the GPUI inline rename editor for this space. GPUI replies with
      // {"type":"space_renamed", space_id, name} on commit and
      // {"type":"rename_ended"} on commit/cancel/blur.
      BeginSpaceRenameGpuiMac(gpui_handle_, menu_target_space_id_);
      GrabKeyboardForGpui();
      return;
    case kSpaceMenuChangeIcon:
      BeginSpaceIconPickerGpuiMac(gpui_handle_, menu_target_space_id_);
      GrabKeyboardForGpui();
      return;
    case kSpaceMenuAppearance:
      OpenThemePickerGpuiMac(gpui_handle_, menu_target_space_id_);
      return;
    case kSpaceMenuNewProfile:
      profile_sheet_rebind_space_id_ = menu_target_space_id_;
      OpenProfileCreationGpui(gpui_handle_, menu_target_space_id_);
      return;
    case kSpaceMenuNewFolder:
      HandleSavedFolderCreate(menu_target_space_profile_key_,
                              menu_target_space_id_);
      return;
    case kSpaceMenuDelete: {
      // One serialized runtime transaction retires the host, clears affected
      // presentations, publishes/persists the catalog, then selects the first
      // remaining rail row as the fallback.
      TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
      service->RemoveSpace(
          menu_target_space_id_,
          base::BindOnce(
              [](base::WeakPtr<TangentBrowserView> view,
                 workspace::Status status) {
                if (!view || status != workspace::Status::kOk) {
                  return;
                }
                const workspace::WorkspaceSnapshot snapshot =
                    TangentWorkspaceService::GetInstance()->CatalogSnapshot();
                if (!snapshot.spaces.empty()) {
                  view->HandleSpaceSelected(snapshot.spaces.front().id.value());
                }
              },
              weak_factory_.GetWeakPtr()));
      return;
    }
    case kSpaceMenuChangeProfile:
      return;  // Parent of the submenu; no direct action.
    default: {
      auto it = menu_profile_targets_.find(command_id);
      if (it != menu_profile_targets_.end()) {
        // The transaction re-presents every viewport showing or targeting the
        // Space before it reports success; callers never choreograph a
        // one-window follow-up selection.
        TangentWorkspaceService::GetInstance()->RebindSpaceProfile(
            menu_target_space_id_, it->second);
      }
      return;
    }
  }
}

void TangentBrowserView::HandleTabSaveRequested(
    workspace::TabTarget target,
    std::optional<TangentSavedTabBridge::InsertBefore> before) {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const auto resolved = service->Resolve(target);
  if (!resolved || !resolved.space_id || resolved.is_favorite) {
    return;
  }
  const std::string space_id = resolved.space_id->value();
  Profile* profile = resolved.host->GetProfile();
  std::optional<workspace::SpaceRecord> space =
      service->FindSpace(space_id);
  content::WebContents* contents = resolved.contents;
  if (!space || space->profile_key != target.profile_key || !profile ||
      !contents) {
    return;
  }
  TangentSavedTabBridge* bridge = TangentSavedTabBridge::GetForProfile(profile);
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  if (!bridge || !bridge->ready() || !space_uuid.is_valid()) {
    return;
  }
  std::u16string title = contents->GetTitle();
  if (title.empty() || title == u"about:blank" || title == u"New Tab") {
    const std::string url_host(contents->GetVisibleURL().host());
    title = base::UTF8ToUTF16(url_host.empty() ? "Untitled" : url_host);
  }
  const GURL url = contents->GetVisibleURL();
  // `before` names a row of the space folder itself; the bridge resolves it
  // against the model now and refuses an anchor that is gone.
  if (!bridge->AddRow(space_uuid, space->name, url, title, before,
                      TangentTabId::GetOrCreate(contents))) {
    LOG(ERROR) << "Saved row add rejected by authoritative bridge";
    return;
  }
  SyncTabsToAllWindows();
  SyncSavedTabsToAllWindows();
}

void TangentBrowserView::HandleSiteSettingsRequested(
    const base::DictValue& event) {
  // Two senders, one surface:
  //  - the site menu's Page Info tile, {"type":"site_settings_requested"}:
  //    the page the viewport's commands route to (an attached Peek first),
  //    hung under the site-menu button.
  //  - the window bar's security marker adds "page":"window" and
  //    "anchor":{x,y,w,h} (window-local logical px, the basis of
  //    gpui_content_bounds_). The marker describes the page THAT bar names,
  //    the window's own even under a Peek, so it resolves the page exactly as
  //    SyncTabsToGpui does and hangs under the marker.
  const std::string* page = event.FindString("page");
  if (page && *page != "window") {
    LOG(ERROR) << "site_settings_requested: unknown page \"" << *page << "\"";
    return;
  }
  content::WebContents* contents =
      !page ? EffectivePageWebContents()
      : ProjectCommittedSurface() == CommittedSurface::kContent
          ? EffectiveActiveWebContents()
          : nullptr;
  if (!contents || contents->IsBeingDestroyed()) {
    return;
  }
  GURL url = contents->GetLastCommittedURL();
  if (!url.is_valid() || url.is_empty()) {
    return;
  }
  // Screen coords via this view's own screen bounds (it spans the window).
  // Without a sender anchor, hang under the site-settings button: the top
  // bar's right cluster sits just above the content island's top-right
  // corner.
  gfx::Rect screen = GetBoundsInScreen();
  gfx::Rect anchor(screen.x() + gpui_content_bounds_.right() - 44,
                   screen.y() + std::max(0, gpui_content_bounds_.y() - 34), 28,
                   28);
  if (const base::DictValue* rect = event.FindDict("anchor")) {
    anchor = gfx::Rect(
        screen.x() + static_cast<int>(rect->FindDouble("x").value_or(0)),
        screen.y() + static_cast<int>(rect->FindDouble("y").value_or(0)),
        std::max(0, static_cast<int>(rect->FindDouble("w").value_or(0))),
        std::max(0, static_cast<int>(rect->FindDouble("h").value_or(0))));
  }
  std::unique_ptr<PageInfoBubbleSpecification> specification =
      PageInfoBubbleSpecification::Builder(
          views::BubbleAnchor(), GetWidget()->GetNativeWindow(), contents, url)
          .AddAnchorRect(anchor)
          .Build();
  views::BubbleDialogDelegateView* bubble =
      PageInfoBubbleView::CreatePageInfoBubble(std::move(specification));
  bubble->GetWidget()->Show();
}

void TangentBrowserView::HandleExtensionActionClicked(
    const base::DictValue& event) {
  // {"type":"extension_action_clicked","id":"<action id>","x":..,"y":..,
  //  "w":..,"h":..} — x/y/w/h are the clicked GPUI action button's
  // window-local LOGICAL-px rect (same basis as gpui_content_bounds_), used
  // to anchor the popup directly under the button. A repeat click on the same
  // id toggles the popup shut.
  const std::string* id = event.FindString("id");
  if (!id) {
    return;
  }
  const std::string& action_id = *id;
  gfx::Rect button_rect(static_cast<int>(event.FindDouble("x").value_or(0)),
                        static_cast<int>(event.FindDouble("y").value_or(0)),
                        static_cast<int>(event.FindDouble("w").value_or(0)),
                        static_cast<int>(event.FindDouble("h").value_or(0)));
#if BUILDFLAG(ENABLE_EXTENSIONS)
#if BUILDFLAG(IS_MAC)
  auto finish_without_popup = [this]() {
    if (gpui_handle_) {
      WindowCloseTransientUiGpuiMac(gpui_handle_);
    }
  };
#endif
#if BUILDFLAG(IS_MAC)
  // Click-to-toggle: a second click on the action whose popup is already open
  // closes it instead of re-running the action (the popup will not self-close
  // under synthetic input — set_close_on_deactivate(false)).
  if (extension_popup_tracker_.view() &&
      extension_popup_action_id_ == action_id) {
    CloseExtensionPopup();
    return;
  }
#endif
  // Stage 0: the click resolves against the
  // DISPLAYED space's profile and the EFFECTIVE (transplanted) tab — the
  // action strip lists that profile's extensions, so the click must run
  // there too: RunAction fires in the extension's own profile and the
  // activeTab grant lands on the tab the user is LOOKING at. Same-profile
  // spaces resolve to this window's own profile/active tab (unchanged).
  Profile* profile = DisplayedProfile();
  if (!profile) {
    return;
  }
  extensions::ExtensionRegistry* registry =
      extensions::ExtensionRegistry::Get(profile);
  const extensions::Extension* extension =
      registry ? registry->enabled_extensions().GetByID(action_id) : nullptr;
  if (!extension) {
#if BUILDFLAG(IS_MAC)
    finish_without_popup();
#endif
    return;
  }
  // `action_browser` hosts the popup's ExtensionViewHost (its profile must
  // be the extension's profile: for a transplanted space that is the hidden
  // home Browser, never this window — a popup document rendered in the
  // wrong profile would see the wrong cookies/storage).
  const DisplayContext display = CommittedDisplayContext(
      BrowserForInterface(browser()), viewport_id_, ActiveSpaceIdString());
  Browser* action_browser = display.owner_browser;
  content::WebContents* web_contents = display.contents;
  if (display.profile != profile || !action_browser || !web_contents) {
    // An empty or uncommitted space has no tab to grant. Never fall back to
    // the viewport shell or a stale transplant.
    VLOG(1) << "Tangent: extension action click ignored — displayed space "
               "has no committed active tab";
#if BUILDFLAG(IS_MAC)
    finish_without_popup();
#endif
    return;
  }
  extensions::ExtensionActionRunner* runner =
      extensions::ExtensionActionRunner::GetForWebContents(web_contents);
  if (!runner) {
#if BUILDFLAG(IS_MAC)
    finish_without_popup();
#endif
    return;
  }
  // RunAction fires action.onClicked / runs blocked actions AND returns whether
  // a popup should open (extension_action_runner.h:74).
  extensions::ExtensionAction::ShowAction show_action =
      runner->RunAction(extension, /*grant_tab_permissions=*/true);

  extensions::ExtensionActionManager* action_manager =
      extensions::ExtensionActionManager::Get(profile);
  extensions::ExtensionAction* action =
      action_manager ? action_manager->GetExtensionAction(*extension) : nullptr;
  int tab_id = extensions::ExtensionTabUtil::GetTabId(web_contents);
  const bool wants_popup =
      show_action == extensions::ExtensionAction::ShowAction::kShowPopup ||
      (action && action->HasPopup(tab_id));
  if (!wants_popup || !action) {
    // No-popup action: RunAction already delivered every side effect.
#if BUILDFLAG(IS_MAC)
    finish_without_popup();
#endif
    return;
  }
  GURL popup_url = action->GetPopupUrl(tab_id);
  if (!popup_url.is_valid()) {
#if BUILDFLAG(IS_MAC)
    finish_without_popup();
#endif
    return;
  }
  // Host + popup are created against `action_browser` so the popup document
  // runs in the extension's own profile; the ANCHOR stays in this visible
  // window (BubbleAnchor supplies the parent widget), so a foreign profile's
  // popup still drops down from the GPUI button the user clicked.
  std::unique_ptr<extensions::ExtensionViewHost> host =
      extensions::ExtensionViewHostFactory::CreatePopupHost(
          *extension, popup_url, action_browser);
  if (!host || !extension_popup_anchor_) {
#if BUILDFLAG(IS_MAC)
    finish_without_popup();
#endif
    return;
  }
  // ExtensionPopup waits for its document to load before showing. Give it the
  // final button-sized anchor up front so its first size/position calculation
  // is correct; the former whole-window anchor + post-show reparent produced a
  // visible delay and could clip the auto-sized extension document.
  extension_popup_anchor_->SetBoundsRect(button_rect);
  extension_popup_started_ = base::TimeTicks::Now();
  ExtensionPopup::ShowPopup(
      action_browser, std::move(host),
      views::BubbleAnchor(extension_popup_anchor_),
      views::BubbleBorder::TOP_RIGHT, PopupShowAction::kShow,
      base::BindOnce(&TangentBrowserView::OnExtensionPopupShown,
                     weak_factory_.GetWeakPtr()));
  if (ExtensionPopup* popup = ExtensionPopup::last_popup_for_testing()) {
    // Track for toggle / Escape close. ViewTracker auto-nulls on destruction.
    extension_popup_tracker_.SetView(popup);
    extension_popup_action_id_ = action_id;
  }
#endif
}

void TangentBrowserView::OnExtensionPopupShown(
    extensions::ExtensionHost* popup_host) {
#if BUILDFLAG(ENABLE_EXTENSIONS) && BUILDFLAG(IS_MAC)
  const base::TimeDelta elapsed =
      extension_popup_started_.is_null()
          ? base::TimeDelta()
          : base::TimeTicks::Now() - extension_popup_started_;
  VLOG(1) << "Tangent extension popup " << (popup_host ? "shown" : "cancelled")
          << " after " << elapsed.InMilliseconds() << " ms";
  extension_popup_started_ = base::TimeTicks();
  if (gpui_handle_) {
    WindowCloseTransientUiGpuiMac(gpui_handle_);
  }
#endif
}

void TangentBrowserView::CloseExtensionPopup() {
#if BUILDFLAG(ENABLE_EXTENSIONS) && BUILDFLAG(IS_MAC)
  if (views::View* popup = extension_popup_tracker_.view()) {
    if (views::Widget* widget = popup->GetWidget()) {
      widget->CloseWithReason(views::Widget::ClosedReason::kEscKeyPressed);
    }
  }
  extension_popup_tracker_.SetView(nullptr);
  extension_popup_action_id_.clear();
#endif
}

void TangentBrowserView::ResyncAfterSpaceSwitch(int sidebar_width) {
#if BUILDFLAG(IS_MAC)
  // Defer one task: called synchronously from the space-switch callback the
  // view still reports its PRE-handoff size, so GPUI reflowed the island for
  // the old frame (web content bled past the island's right edge — the
  // "weird width" bug). After the SetBounds/Activate effects unwind,
  // width()/height() are the real post-handoff size.
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE,
      base::BindOnce(
          [](base::WeakPtr<TangentBrowserView> view, int sidebar_width) {
            if (!view || !view->gpui_handle_) {
              return;
            }
            if (sidebar_width > 0) {
              SetSidebarWidthGpuiMac(view->gpui_handle_, sidebar_width);
            }
            ResizeGpuiBridgeMac(view->gpui_handle_, view->GetWidget(),
                                view->width(), view->height());
            view->SyncTabsToGpui();
            view->SyncPeeksToGpui();
            view->SyncSavedTabsToGpui();
            view->SyncSpaceWindowStateToGpui();
            view->InvalidateLayout();
          },
          weak_factory_.GetWeakPtr(), sidebar_width));
#endif
}

void TangentBrowserView::HandleSavedTabRemoved(
    workspace::SavedTarget target) {
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  if (!resolved) {
    return;
  }
  const base::Uuid saved_guid =
      base::Uuid::ParseLowercase(target.saved_id.value());
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(target.space_id.value());
  const std::optional<TangentSavedTabBridge::Row> row =
      resolved.bridge->RowForSavedId(space_id, saved_guid);
  if (!row || row->is_folder || !row->tab_id.is_valid()) {
    return;
  }
  // Favorite rows use demote-then-remove inside the serialized coordinator
  // transaction. Ordinary rows use the same durable-removal path without a
  // live move, so deletion cannot race a favorite toggle.
  TangentWorkspaceService::GetInstance()->RemoveSavedRow(
      std::move(target), row->tab_id.AsLowercaseString());
}

#if BUILDFLAG(IS_MAC)
void TangentBrowserView::StartFrameClock() {
  const int64_t display_id =
      GetWidget() ? display::Screen::Get()
                        ->GetDisplayNearestWindow(GetWidget()->GetNativeWindow())
                        .id()
                  : display::kInvalidDisplayId;
  if (display_id != display::kInvalidDisplayId &&
      display_id == display_link_display_id_ && vsync_callback_) {
    return;
  }
  vsync_callback_.reset();
  display_link_.reset();
  display_link_display_id_ = display_id;
  const char* clock_override = getenv("TANGENT_FRAME_CLOCK");
  const bool force_timer =
      clock_override && std::string_view(clock_override) == "timer";
  if (display_id != display::kInvalidDisplayId && !force_timer) {
    display_link_ = ui::DisplayLinkMac::GetForDisplay(display_id);
  }
  if (display_link_) {
    // The callback is delivered on THIS thread (VSyncCallbackMac posts from
    // the display-link thread to the registering sequence), once per vsync
    // of the window's own display, for as long as the callback object lives.
    vsync_callback_ = display_link_->RegisterCallback(base::BindRepeating(
        [](base::WeakPtr<TangentBrowserView> self, ui::VSyncParamsMac params) {
          if (self) {
            self->OnVSync(params);
          }
        },
        weak_factory_.GetWeakPtr()));
  }
  if (vsync_callback_) {
    frame_timer_.Stop();
    VLOG(1) << "TangentBrowserView: frame clock = display link, display "
            << display_id << " interval "
            << display_link_->GetRefreshInterval().InMicroseconds() << "us";
  } else if (!frame_timer_.IsRunning()) {
    LOG(WARNING) << "TangentBrowserView: no display link for display "
                 << display_id << "; frame clock = 120Hz timer";
    frame_timer_.Start(FROM_HERE, base::Hertz(120), this,
                       &TangentBrowserView::OnFrameTick);
  }
}
#endif

#if BUILDFLAG(IS_MAC)
void TangentBrowserView::OnVSync(ui::VSyncParamsMac params) {
  const base::TimeTicks now = base::TimeTicks::Now();
  base::TimeDelta interval = params.callback_times_valid
                                 ? params.callback_interval
                                 : (display_link_ ? display_link_->GetRefreshInterval()
                                                  : base::Hertz(120));
  if (interval <= base::TimeDelta()) {
    interval = base::Hertz(120);
  }
  // One frame per backlog (see last_vsync_frame_).
  if (!last_vsync_frame_.is_null() && now - last_vsync_frame_ < interval / 2) {
    return;
  }
  last_vsync_frame_ = now;
  OnFrameTick();
}
#endif

void TangentBrowserView::OnFrameTick() {
#if BUILDFLAG(IS_MAC)
  // Internal space-host browsers never create a bridge or start the frame
  // clock; belt-and-braces so a stray tick can never drive GPUI for one.
  if (headless_home_browser_) {
    return;
  }
  // Follow the window's display: re-resolve it about once a second (cheap;
  // a display change mid-animation costs at most that long of the old
  // cadence) and re-arm the clock when it moved.
  if (++ticks_since_display_check_ >= 120) {
    ticks_since_display_check_ = 0;
    StartFrameClock();
  }
  if (gpui_handle_) {
    // HTML5 fullscreen: drive GPUI's chrome-hide off the EFFECTIVE active
    // tab's fullscreen state (own tab, or the transplanted foreign tab).
    // Polling here (a cheap bool) avoids intercepting the Browser fullscreen
    // delegate / FullscreenController state machine.
    content::WebContents* active = EffectivePageWebContents();
    bool fs = active && active->IsFullscreen();
    if (fs != last_fullscreen_) {
      last_fullscreen_ = fs;
      WindowSetFullscreenGpuiMac(gpui_handle_, fs);
    }
    // DidStart/DidStop on the displayed-contents observer preserves fast load
    // edges. Keep a cheap sample as a lifecycle-safe fallback, but project the
    // scalar directly instead of reserializing every space-host tab row.
    content::WebContents* loading_contents =
        displayed_loading_observer_
            ? displayed_loading_observer_->web_contents()
            : nullptr;
    bool loading = loading_contents && loading_contents->IsLoading();
    if (loading != last_loading_) {
      OnDisplayedLoadingChanged(loading, false);
    }
    if (!FrameTickGpuiMac(gpui_handle_)) {
      // The GPUI window is dead (a draw panicked and gpui dropped it).
      // Stop burning ticks on it; the log carries the Rust backtrace.
      LOG(ERROR) << "TangentBrowserView: GPUI window reported dead; "
                    "stopping frame clock";
      frame_timer_.Stop();
      vsync_callback_.reset();
      display_link_.reset();
    }
    // ONE commit per tick: everything this tick wrote into
    // Core Animation's implicit transaction — the Peek page layer's geometry
    // and plate, the island recede transform (from GPUI's presentation
    // report during the render above) AND the overlay's Metal drawable (its
    // CAMetalLayer presents with the transaction) — goes to the render
    // server now, together, instead of whenever the run loop next idles.
    FlushCoreAnimationGpuiMac();
  }
#endif
}

#if !defined(OFFICIAL_BUILD)
void TangentBrowserView::PollTestInput() {
  // Command file: one op per line, coordinates in view-local (= window)
  // logical px. Core ops include "down x y" / "drag x y" / "up x y" /
  // "move x y", plus aimed semantic probes documented below.
  // Only the ACTIVE (key) window consumes the file, so scripts target the
  // frontmost window. The file is truncated after reading. Exception: an open
  // extension popup makes ITS widget key — keep consuming so scripts can
  // toggle/close the popup instead of wedging until a human clicks.
  const bool extension_popup_open = extension_popup_tracker_.view() != nullptr;
  if (!GetWidget() || (!GetWidget()->IsActive() && !extension_popup_open)) {
    return;
  }
  std::string commands;
  base::FilePath path("/tmp/tangent-test-input.txt");
  if (!base::ReadFileToString(path, &commands) || commands.empty()) {
    return;
  }
  base::WriteFile(path, "");
  for (const std::string& line : base::SplitString(
           commands, "\n", base::TRIM_WHITESPACE, base::SPLIT_WANT_NONEMPTY)) {
    std::vector<std::string> parts = base::SplitString(
        line, " ", base::TRIM_WHITESPACE, base::SPLIT_WANT_NONEMPTY);
    if (parts.empty()) {
      continue;
    }
    // Host-event injection: "event <json>" — the rest of the line is a raw
    // HostEvent JSON object fed straight into OnGpuiEvent, the SAME entry
    // every chrome→host message takes. This is the fuzzer's main lever:
    // space_selected / space_profile_changed / tab_closed / navigate /
    // saved_tab_* sequences exercise the full host state machine with no UI
    // driving. Unknown types fall off the dispatch table harmlessly.
    if (parts[0] == "event") {
      size_t json_start = line.find(' ');
      if (json_start != std::string::npos) {
        OnGpuiEvent(line.substr(json_start + 1));
      }
      continue;
    }
    // Aimed Phase-7 semantic probes. These deliberately call the same thin
    // handlers as GPUI's HostEvents, but accept durable ids obtained from the
    // dump below so seeded scripts can replay the exact transition.
    if (parts[0] == "favorite-toggle" && parts.size() == 5) {
      workspace::SavedTarget target{
          workspace::ProfileKey(parts[1]), workspace::SpaceId(parts[2]),
          workspace::SavedId(parts[3])};
      if (parts[4] == "1" || parts[4] == "true") {
        HandleSavedTabFavoriteChanged(std::move(target), true);
      } else if (parts[4] == "0" || parts[4] == "false") {
        HandleSavedTabFavoriteChanged(std::move(target), false);
      }
      continue;
    }
    if (parts[0] == "split-create" && parts.size() == 3) {
      HandleSplitCreate(workspace::TabTarget{workspace::ProfileKey(parts[1]),
                                             workspace::TabId(parts[2])});
      continue;
    }
    if (parts[0] == "split-dissolve" && parts.size() == 3) {
      HandleSplitClose(workspace::TabTarget{workspace::ProfileKey(parts[1]),
                                            workspace::TabId(parts[2])});
      continue;
    }
    if (parts[0] == "invariants") {
      const TangentInvariantResult checked = TangentInvariants::Check();
      if (!checked.ok()) {
        for (const std::string& error : checked.errors) {
          LOG(ERROR) << "tangent-diag: invariant failure: " << error;
        }
      }
      continue;
    }
    // State snapshot: "dump" — writes the world the fuzzer needs for aimed
    // events (real space/tab uuids, profile keys, window counts, empty
    // state) to /tmp/tangent-test-state.json. Read-only; no UI driving.
    if (parts[0] == "dump") {
      base::DictValue root;
      root.Set("active_space", ActiveSpaceIdString());
      root.Set("empty_state", empty_state_);
      base::ListValue spaces_list;
      ProfileManager* profile_manager = g_browser_process->profile_manager();
      base::FilePath user_data_dir;
      base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir);
      TangentWorkspaceService* workspace_service =
          TangentWorkspaceService::GetInstance();
      const workspace::WorkspaceSnapshot workspace_snapshot =
          workspace_service->CatalogSnapshot();
      for (const workspace::SpaceRecord& space : workspace_snapshot.spaces) {
        base::DictValue space_dict;
        const std::string space_id = space.id.value();
        space_dict.Set("id", space_id);
        space_dict.Set("profile_key", space.profile_key.value());
        const std::optional<workspace::DurableProfileKey> durable_profile =
            workspace::DurableProfileKey::CreateExact(
                space.profile_key.value());
        Profile* space_profile =
            profile_manager && durable_profile
                ? profile_manager->GetProfileByPath(user_data_dir.Append(
                      durable_profile->basename().path()))
                : nullptr;
        Browser* space_host =
            space_profile
                ? TangentWorkspaceService::GetInstance()->SpaceHostBrowser(
                      space_id)
                : nullptr;
        TabStripModel* space_model =
            space_host ? space_host->tab_strip_model() : nullptr;
        Browser* favorites_host =
            space_profile
                ? TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
                      space_profile)
                : nullptr;
        TabStripModel* favorites_model =
            favorites_host ? favorites_host->tab_strip_model() : nullptr;
        base::ListValue tab_list;
        base::ListValue tab_details;
        for (int index = 0; space_model && index < space_model->count();
             ++index) {
          content::WebContents* contents = space_model->GetWebContentsAt(index);
          if (contents && !contents->IsBeingDestroyed()) {
            const std::string tab_id =
                TangentTabId::GetOrCreate(contents).AsLowercaseString();
            tab_list.Append(tab_id);
            base::DictValue detail;
            detail.Set("id", tab_id);
            const std::optional<split_tabs::SplitTabId> split_id =
                space_model->GetSplitForTab(index);
            detail.Set("split_id",
                       split_id ? split_id->ToString() : std::string());
            detail.Set("claimed_viewport",
                       workspace_service->DisplayingViewportId(
                           space.profile_key.value(), tab_id));
            tab_details.Append(std::move(detail));
          }
        }
        content::WebContents* active_contents =
            space_model ? space_model->GetActiveWebContents() : nullptr;
        space_dict.Set(
            "active_tab",
            active_contents
                ? TangentTabId::GetOrCreate(active_contents).AsLowercaseString()
                : std::string());
        space_dict.Set("profile_loaded", space_profile != nullptr);
        space_dict.Set("tabs", std::move(tab_list));
        space_dict.Set("tab_details", std::move(tab_details));
        base::ListValue saved_list;
        TangentSavedTabBridge* saved_bridge =
            TangentSavedTabBridge::GetForProfile(space_profile);
        if (saved_bridge) {
          // Space rows plus the profile's shared favorites, mirroring the
          // GPUI projection's two walks.
          std::vector<TangentSavedTabBridge::Row> saved_rows =
              saved_bridge->FavoriteRows();
          std::vector<TangentSavedTabBridge::Row> space_rows =
              saved_bridge->RowsForSpace(base::Uuid::ParseLowercase(space_id));
          saved_rows.insert(saved_rows.end(),
                            std::make_move_iterator(space_rows.begin()),
                            std::make_move_iterator(space_rows.end()));
          for (const TangentSavedTabBridge::Row& saved_row : saved_rows) {
            base::DictValue saved_dict;
            saved_dict.Set("saved_id", saved_row.saved_id.AsLowercaseString());
            saved_dict.Set("title", base::UTF16ToUTF8(saved_row.title));
            saved_dict.Set("url", saved_row.url.spec());
            saved_dict.Set("favorite", saved_row.is_favorite);
            saved_dict.Set("folder_membership",
                           saved_row.is_favorite ? "favorites" : "space");
            saved_dict.Set("is_folder", saved_row.is_folder);
            saved_dict.Set("tab_id", saved_row.tab_id.is_valid()
                                         ? saved_row.tab_id.AsLowercaseString()
                                         : std::string());
            content::WebContents* space_instance =
                saved_row.tab_id.is_valid()
                    ? FindTabByUuidInModel(space_model, saved_row.tab_id)
                    : nullptr;
            content::WebContents* favorite_instance =
                saved_row.tab_id.is_valid()
                    ? FindTabByUuidInModel(favorites_model, saved_row.tab_id)
                    : nullptr;
            const char* instance_host =
                space_instance && favorite_instance
                    ? "conflict"
                    : (space_instance
                           ? "space"
                           : (favorite_instance ? "favorites" : "none"));
            content::WebContents* materialization =
                space_instance ? space_instance : favorite_instance;
            TabStripModel* instance_model =
                space_instance
                    ? space_model
                    : (favorite_instance ? favorites_model : nullptr);
            saved_dict.Set("instance_host", instance_host);
            saved_dict.Set("loaded", materialization != nullptr);
            saved_dict.Set(
                "active",
                materialization && instance_model &&
                    materialization == instance_model->GetActiveWebContents());
            saved_list.Append(std::move(saved_dict));
          }
        }
        space_dict.Set("saved_tabs", std::move(saved_list));
        spaces_list.Append(std::move(space_dict));
      }
      root.Set("spaces", std::move(spaces_list));
      base::ListValue viewports_list;
      for (const workspace::ViewportRecord& viewport :
           workspace_snapshot.viewports) {
        const workspace::SpaceRecord* committed_space =
            viewport.committed_space_id ? workspace_service->state().FindSpace(
                                              *viewport.committed_space_id)
                                        : nullptr;
        base::DictValue viewport_dict;
        viewport_dict.Set("id", viewport.id.value());
        viewport_dict.Set("focused", viewport.focused);
        viewport_dict.Set("committed_space",
                          viewport.committed_space_id
                              ? viewport.committed_space_id->value()
                              : std::string());
        base::ListValue displayed_tabs;
        for (const workspace::DisplayedTab* displayed :
             viewport.all_displayed_tabs()) {
          base::DictValue tab_dict;
          tab_dict.Set("id", displayed->tab_id.value());
          tab_dict.Set("favorite", displayed->is_favorite);
          tab_dict.Set("claimed_viewport",
                       committed_space
                           ? workspace_service->DisplayingViewportId(
                                 committed_space->profile_key.value(),
                                 displayed->tab_id.value())
                           : std::string());
          displayed_tabs.Append(std::move(tab_dict));
        }
        std::string presentation = "landing";
        if (viewport.displayed) {
          if (std::holds_alternative<workspace::DisplayedSplit>(
                  *viewport.displayed)) {
            presentation = "split";
            const workspace::DisplayedSplit& split =
                std::get<workspace::DisplayedSplit>(*viewport.displayed);
            viewport_dict.Set("split_id", split.split_id.value());
            viewport_dict.Set("active_pane", split.active_pane);
          } else {
            presentation = "single";
          }
        } else if (workspace_service->state().RemoteActiveTab(viewport.id)) {
          presentation = "remote";
        }
        viewport_dict.Set("presentation", presentation);
        viewport_dict.Set("displayed_tabs", std::move(displayed_tabs));
        viewports_list.Append(std::move(viewport_dict));
      }
      root.Set("viewports", std::move(viewports_list));
      int browsers = 0;
      int visible = 0;
      for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
        ++browsers;
        BrowserView* view = BrowserView::GetBrowserViewForBrowser(
            tangent::BrowserForInterface(window));
        if (view && view->GetWidget() && view->GetWidget()->IsVisible()) {
          ++visible;
        }
      }
      root.Set("browser_count", browsers);
      root.Set("visible_browser_count", visible);
      root.Set("invariants", TangentInvariants::Check().ToValue());
      std::string json;
      base::JSONWriter::Write(root, &json);
      base::WriteFile(base::FilePath("/tmp/tangent-test-state.json"), json);
      continue;
    }
    // Keyboard: "key <name>" — a full keypress (2 parts, NO x/y) routed through
    // the SAME entry real keys take: OnKeyEvent -> ForwardKeyEventGpuiMac, so
    // the GPUI palette / inline-rename see it identically. GPUI acts on KeyDown
    // (dispatch_input -> on_key_down), so one kKeyPressed IS a full press; no
    // release is needed. <name> is a single printable char ("a", "A", "1",
    // "space") or a named key (enter/escape/backspace/tab/delete/up/down/
    // left/right). Optional "mod+..." prefixes add cmd/ctrl/alt/shift.
    if (parts[0] == "key") {
      if (parts.size() < 2) {
        continue;
      }
      int key_flags = 0;
      std::string name = parts[1];
      // Strip modifier prefixes like "cmd+", "ctrl+", "alt+", "shift+".
      for (size_t plus = name.find('+'); plus != std::string::npos;
           plus = name.find('+')) {
        std::string mod = name.substr(0, plus);
        name = name.substr(plus + 1);
        if (mod == "cmd" || mod == "meta" || mod == "super") {
          key_flags |= ui::EF_COMMAND_DOWN;
        } else if (mod == "ctrl" || mod == "control") {
          key_flags |= ui::EF_CONTROL_DOWN;
        } else if (mod == "alt" || mod == "option") {
          key_flags |= ui::EF_ALT_DOWN;
        } else if (mod == "shift") {
          key_flags |= ui::EF_SHIFT_DOWN;
        }
      }
      ui::KeyboardCode key_code = ui::VKEY_UNKNOWN;
      char16_t character = 0;
      if (name == "enter" || name == "return") {
        key_code = ui::VKEY_RETURN;
      } else if (name == "escape" || name == "esc") {
        key_code = ui::VKEY_ESCAPE;
      } else if (name == "backspace") {
        key_code = ui::VKEY_BACK;
      } else if (name == "delete") {
        key_code = ui::VKEY_DELETE;
      } else if (name == "tab") {
        key_code = ui::VKEY_TAB;
      } else if (name == "up") {
        key_code = ui::VKEY_UP;
      } else if (name == "down") {
        key_code = ui::VKEY_DOWN;
      } else if (name == "left") {
        key_code = ui::VKEY_LEFT;
      } else if (name == "right") {
        key_code = ui::VKEY_RIGHT;
      } else if (name == "space") {
        key_code = ui::VKEY_SPACE;
        character = u' ';
      } else if (name.size() == 1) {
        char c = name[0];
        if (c >= 'a' && c <= 'z') {
          key_code = static_cast<ui::KeyboardCode>(ui::VKEY_A + (c - 'a'));
          character = static_cast<char16_t>(c);
        } else if (c >= 'A' && c <= 'Z') {
          key_code = static_cast<ui::KeyboardCode>(ui::VKEY_A + (c - 'A'));
          character = static_cast<char16_t>(c);
          key_flags |= ui::EF_SHIFT_DOWN;
        } else if (c >= '0' && c <= '9') {
          key_code = static_cast<ui::KeyboardCode>(ui::VKEY_0 + (c - '0'));
          character = static_cast<char16_t>(c);
        } else {
          continue;
        }
      } else {
        continue;
      }
      // Legacy KeyboardCode ctor (ui/events/event.h:824, impl event.cc:833)
      // derives code_ via UsLayoutKeyboardCodeToDomCode(key_code), so no
      // DomCode literal is needed here (event.h only forward-declares DomCode).
      // set_character() (event.h:874) carries the DomKey the GPUI side reads as
      // keystroke.key_char / that GpuiKeyName lowercases into keystroke.key.
      ui::KeyEvent key_event(ui::EventType::kKeyPressed, key_code, key_flags,
                             base::TimeTicks::Now());
      if (character) {
        key_event.set_character(character);
      }
      OnKeyEvent(&key_event);
      continue;
    }
    if (parts.size() < 3) {
      continue;
    }
    int x = 0;
    int y = 0;
    if (!base::StringToInt(parts[1], &x) || !base::StringToInt(parts[2], &y)) {
      continue;
    }
    // "scroll x y dx dy": a synthetic trackpad wheel tick (drives the
    // two-finger space swipe headlessly). MouseWheelEvent is-a MouseEvent,
    // so the normal routing (incl. GPUI forwarding) applies.
    if (parts[0] == "scroll") {
      if (parts.size() < 5) {
        continue;
      }
      int delta_x = 0;
      int delta_y = 0;
      if (!base::StringToInt(parts[3], &delta_x) ||
          !base::StringToInt(parts[4], &delta_y)) {
        continue;
      }
      gfx::Point wheel_point(x, y);
      ui::MouseWheelEvent wheel(gfx::Vector2d(delta_x, delta_y), wheel_point,
                                wheel_point, base::TimeTicks::Now(), 0, 0);
      OnMouseEvent(&wheel);
      continue;
    }
    ui::EventType type;
    int flags = ui::EF_LEFT_MOUSE_BUTTON;
    int changed = ui::EF_LEFT_MOUSE_BUTTON;
    if (parts[0] == "down") {
      type = ui::EventType::kMousePressed;
    } else if (parts[0] == "up") {
      type = ui::EventType::kMouseReleased;
    } else if (parts[0] == "rdown") {
      type = ui::EventType::kMousePressed;
      flags = ui::EF_RIGHT_MOUSE_BUTTON;
      changed = ui::EF_RIGHT_MOUSE_BUTTON;
    } else if (parts[0] == "rup") {
      type = ui::EventType::kMouseReleased;
      flags = ui::EF_RIGHT_MOUSE_BUTTON;
      changed = ui::EF_RIGHT_MOUSE_BUTTON;
    } else if (parts[0] == "drag") {
      type = ui::EventType::kMouseDragged;
      changed = 0;
    } else if (parts[0] == "move") {
      type = ui::EventType::kMouseMoved;
      flags = 0;
      changed = 0;
    } else {
      continue;
    }
    gfx::Point point(x, y);
    ui::MouseEvent event(type, point, point, base::TimeTicks::Now(), flags,
                         changed);
    OnMouseEvent(&event);
  }
}
#endif

void TangentBrowserView::HandlePipToggle() {
  PictureInPictureWindowManager* pip_manager =
      PictureInPictureWindowManager::GetInstance();
  if (pip_manager->GetWebContents()) {
    // A PiP window is up (video or document): toggle means dismiss.
    pip_manager->ExitPictureInPicture();
    return;
  }
  content::WebContents* active_contents = EffectivePageWebContents();
  if (!active_contents) {
    return;
  }
  // Requires exactly one active player on the session; a no-op otherwise
  // (the renderer round-trip decides asynchronously).
  content::MediaSession::Get(active_contents)->EnterPictureInPicture();
}

bool TangentBrowserView::InitGpuiBridge() {
#if BUILDFLAG(IS_MAC)
  // Internal space-host browsers never run a GPUI instance; the role is
  // creation-time identity, so AddedToWidget never reaches this init for
  // them. Belt-and-braces guard.
  if (headless_home_browser_) {
    return false;
  }
  gpui_handle_ = InitGpuiBridgeMac(this, gpui_host_);
  if (gpui_handle_) {
#if !defined(OFFICIAL_BUILD)
    if (base::CommandLine::ForCurrentProcess()->HasSwitch(
            switches::kTangentTestInput)) {
      test_input_timer_.Start(FROM_HERE, base::Milliseconds(50), this,
                              &TangentBrowserView::PollTestInput);
      VLOG(1) << "TangentBrowserView: test-input harness active";
    }
#endif
    // Vsync-phase ticks from the display link (timer fallback); GPUI
    // internally skips frames with no dirty state.
    StartFrameClock();
    displayed_loading_observer_ =
        std::make_unique<DisplayedLoadingObserver>(this);
    window_page_security_observer_ = std::make_unique<PageSecurityObserver>();
    peek_page_security_observer_ = std::make_unique<PageSecurityObserver>();
    // Hi-res favicons (controller shape, like the feature controllers below,
    // but created before the first pushes so the initial tab/saved syncs
    // already schedule their per-host lookups; landed icons re-push).
    favicon_controller_ = std::make_unique<TangentFaviconController>(this);
    media_controller_ = std::make_unique<TangentMediaController>(this);
    SyncGlobalSpacesToGpui();
    SyncSpaceWindowStateToGpui();
    // Tab/saved serialization and the presenter-only empty-state reduction
    // begin in FinishStartupInitialization. Running them here would reconcile
    // Chromium's transient restore ownership and persist the wrong workspace.
    // Saved groups may still be loading from the sync DataTypeStore;
    // OnInitialized re-pushes them (AddObserver replays it immediately when
    // the service already finished loading).
    // Saved-tab and reading-list observations are installed together with all
    // other profile-bound services by FinishStartupInitialization. That work
    // must not run from AddedToWidget: BrowserWindowFeatures (including the
    // extension accelerator registry) is still under construction here. The
    // viewport Browser's profile is not necessarily displayed.
    // Per-feature controllers (the ReadingListBridge shape: owned here, each
    // holding a raw_ptr back-reference). The downloads controller observes the
    // DownloadManager and warms DownloadHistory. History / palette controllers
    // are passive until their GPUI events arrive.
    downloads_controller_ = std::make_unique<TangentDownloadsController>(this);
    surfaces_controller_ = std::make_unique<TangentSurfacesController>(this);
    // Process-wide, idempotent: classify every widget Chromium shows from the
    // first Tangent window on.
    surfaces::SurfaceAudit::EnsureStarted();
    history_controller_ = std::make_unique<TangentHistoryController>(this);
    palette_controller_ =
        std::make_unique<TangentPaletteAutocompleteController>(this);
    VLOG(1) << "TangentBrowserView: GPUI bridge initialized";
    return true;
  } else {
    LOG(ERROR) << "TangentBrowserView: GPUI bridge init failed";
    return false;
  }
#else
  LOG(WARNING) << "TangentBrowserView: GPUI not implemented for this platform";
  return false;
#endif
}

}  // namespace tangent
