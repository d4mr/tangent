// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_INTERNAL_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_INTERNAL_H_

// Every TangentBrowserView translation unit includes this header, so the
// include list the one .cc carried lives here once.
#include "tangent/browser/tangent_browser_for_interface.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <map>
#include <memory>
#include <optional>
#include <set>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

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
#include "base/observer_list.h"
#include "base/path_service.h"
#include "base/scoped_multi_source_observation.h"
#include "base/scoped_observation.h"
#include "base/uuid.h"
#include "base/values.h"
#include "base/memory/raw_ptr.h"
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
#include "chrome/browser/extensions/extension_action_runner.h"
#include "chrome/browser/extensions/extension_tab_util.h"
#include "chrome/browser/extensions/extension_uninstall_dialog.h"
#include "chrome/browser/extensions/extension_view_host.h"
#include "chrome/browser/extensions/extension_view_host_factory.h"
#include "chrome/browser/picture_in_picture/picture_in_picture_window_manager.h"
#include "chrome/browser/devtools/devtools_window.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_attributes_entry.h"
#include "chrome/browser/profiles/profile_attributes_storage.h"
#include "chrome/browser/profiles/profile_avatar_icon_util.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/profiles/profile_attributes_storage_observer.h"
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
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model_observer.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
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
#include "components/input/native_web_keyboard_event.h"
#include "components/omnibox/browser/autocomplete_classifier.h"
#include "components/omnibox/browser/autocomplete_match.h"
#include "components/prefs/pref_service.h"
#include "components/prefs/scoped_user_pref_update.h"
#include "components/reading_list/core/reading_list_entry.h"
#include "components/reading_list/core/reading_list_model.h"
#include "components/sessions/core/serialized_navigation_entry.h"
#include "components/sessions/core/serialized_user_agent_override.h"
#include "components/split_tabs/split_tab_id.h"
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
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "content/public/common/page_zoom.h"
#include "extensions/browser/extension_action.h"
#include "extensions/browser/extension_action_manager.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/common/extension.h"
#include "extensions/common/extension_set.h"
#include "extensions/common/manifest_handlers/options_page_info.h"
#include "mojo/public/cpp/bindings/receiver.h"
#include "services/media_session/public/mojom/media_session.mojom.h"
#include "tangent/browser/extensions/extension_api_adapter.h"
#include "tangent/browser/extensions/extension_refusal.h"
#include "tangent/browser/reading_list/reading_list_bridge.h"
#include "tangent/browser/session/tangent_tab_restore_scope.h"
#include "tangent/browser/session/tangent_window_tag_controller.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/peek_navigation.h"
#include "tangent/browser/tabs/split_link_routing.h"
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
#include "tangent/browser/ui/views/tangent_stock_surfaces.h"
#include "tangent/browser/ui/views/tangent_devtools_dock_coordinator.h"
#include "tangent/browser/ui/views/tangent_devtools_dock_presenter.h"
#include "tangent/browser/ui/views/tangent_downloads_controller.h"
#include "tangent/browser/ui/views/tangent_keyboard_panes.h"
#include "tangent/browser/ui/views/tangent_site_controls.h"
#include "tangent/browser/ui/views/tangent_surfaces_controller.h"
#include "tangent/browser/surfaces/tangent_find_bar.h"
#include "tangent/browser/surfaces/tangent_window_confirm.h"
#include "tangent/browser/surfaces/tangent_surface_audit.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/webkit/tangent_webkit_data_stores.h"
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

#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_content_frame_capturer.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "ui/gfx/native_ui_types.h"
#include "url/gurl.h"

class Browser;
class Profile;
class ProfileAttributesEntry;
class TangentFaviconController;

namespace content {
class WebContents;
}  // namespace content

namespace extensions {
class Extension;
}  // namespace extensions

namespace input {
struct NativeWebKeyboardEvent;
}  // namespace input

namespace tangent {

// TangentBrowserView's nested helpers. They are defined here, not in one
// .cc, because several of the view's translation units use them.

// Positions web-modal dialogs and native sheets against the GPUI content
// bounds. BrowserView's implementation static_casts the layout manager to
// BrowserViewLayout, which our custom layout is not.
class TangentBrowserView::ModalDialogHost
    : public web_modal::WebContentsModalDialogHost {
 public:
  explicit ModalDialogHost(TangentBrowserView* view);
  ~ModalDialogHost() override;

  gfx::NativeView GetHostView() const override;
  gfx::Point GetDialogPosition(const gfx::Size& size) override;
  gfx::Size GetMaximumDialogSize() override;
  void AddObserver(web_modal::ModalDialogHostObserver* observer) override;
  void RemoveObserver(web_modal::ModalDialogHostObserver* observer) override;

 private:
  raw_ptr<TangentBrowserView> view_;
  base::ObserverList<web_modal::ModalDialogHostObserver> observers_;
};

class TangentBrowserView::DisplayedLoadingObserver
    : public content::WebContentsObserver {
 public:
  explicit DisplayedLoadingObserver(TangentBrowserView* view);
  ~DisplayedLoadingObserver() override;

  void ObserveDisplayedContents(content::WebContents* contents);

  // content::WebContentsObserver:
  void DidGetUserInteraction(const blink::WebInputEvent& event) override;
  void DidStartNavigation(
      content::NavigationHandle* navigation_handle) override;
  void DidStartLoading() override;
  void DidStopLoading() override;
  void DidToggleFullscreenModeForTab(bool entered_fullscreen,
                                     bool will_cause_resize) override;
  void WebContentsDestroyed() override;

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
  PageSecurityObserver();
  ~PageSecurityObserver() override;

  void Watch(content::WebContents* contents);

  // content::WebContentsObserver:
  void DidChangeVisibleSecurityState() override;
  void DidFirstVisuallyNonEmptyPaint() override;
  void OnBackgroundColorChanged() override;
  void DidChangeThemeColor() override;
  void WebContentsDestroyed() override;
};

}  // namespace tangent

// Helpers shared by the TangentBrowserView translation units
// (tangent_browser_view*.cc). Nothing outside them includes this header.
// Process-wide state here (custom tab titles, the projection fan-out gate,
// the saved-tab and profile projection observers) is defined once, in
// tangent_browser_view_internal.cc.
namespace tangent::browser_view_internal {

base::Uuid ParseTabUuid(std::string value);

std::optional<workspace::TabTarget> ParseTabTarget(
    const base::DictValue& event);

std::optional<workspace::SavedTarget> ParseSavedTarget(
    const base::DictValue& event);

// An insertion anchor on the wire: the UUID of the sibling the moved item lands
// in front of, or an explicit null for an append. A missing or malformed field
// refuses the command; defaulting it to an append would land the item somewhere
// the user never pointed.
struct InsertAnchor {
  std::optional<base::Uuid> before;
};

std::optional<InsertAnchor> ParseInsertAnchor(const base::DictValue& event,
                                              std::string_view key);

std::optional<TangentSavedTabBridge::InsertBefore> SavedInsertBefore(
    const InsertAnchor& anchor);

// The command naming `peek` as shown in `viewport_id`.
workspace::PeekCommandTarget PeekCommandTargetIn(
    const std::string& viewport_id,
    const workspace::PeekTarget& peek);

content::WebContents* ResolveTabInHost(Browser* host,
                                       const workspace::TabId& tab_id);

workspace::TabTarget TabTargetForContents(content::WebContents* contents);

workspace::SavedTarget SavedTargetForRow(
    Profile* profile,
    const base::Uuid& space_id,
    const TangentSavedTabBridge::Row& row);

// Which host holds a saved row's live instance, asked of the one workspace
// resolver immediately before every saved-row materialization.
TangentWorkspaceService::ResolvedTabTarget FindProfileLiveTab(
    Profile* profile,
    const base::Uuid& tab_id);

// 16 UUID bytes from a lowercase UUID string. Zeroed on malformed input.
std::array<uint8_t, 16> UuidBytesFromString(const std::string& uuid_string);

// "#rrggbb" as 0xRRGGBBAA (opaque alpha); 0 on malformed input.
uint32_t PackRgbaHex(const std::string& hex_color);

DisplayContext CommittedDisplayContext(Browser* viewport,
                                       const std::string& viewport_id,
                                       const std::string& space_id);

std::vector<TangentBrowserView*> RestoredViewportViews(Profile* profile);

// A shell restored from a session record that carried its own SpaceId.
bool IsSessionRestoredViewport(const TangentBrowserView* view);

TangentBrowserView* PreferredRestoredViewport(
    const std::vector<TangentBrowserView*>& views);

// Every distinct space-backing profile_key mapped to its loaded Profile, or
// to null when it is not loaded. Lookup only; never loads.
std::map<std::string, Profile*> LoadedSpaceProfiles(Profile* viewport_profile);

// The loaded Profile backing `profile_key`, or null (unloaded / unknown key).
Profile* FindLoadedSpaceProfile(
    const std::map<std::string, Profile*>& space_profiles,
    const std::string& profile_key);

// Runs the per-window projections now, in every live window.
void RunAllWindowProjectionFanout(bool sync_tabs,
                                  bool sync_saved,
                                  bool sync_peeks);

// One end-of-task process gate for the per-window Chromium projections.
void ScheduleAllWindowProjectionFanout(bool tabs_dirty,
                                       bool saved_dirty,
                                       bool peeks_dirty = false);

// Structural projection source: the returned bridge map and the observed set
// are reconciled from the same loaded durable profile walk.
class SavedProjectionSources final : public TangentSavedTabBridge::Observer {
 public:
  struct Source {
    raw_ptr<Profile> profile;
    raw_ptr<TangentSavedTabBridge> bridge;
  };
  using SourceMap = std::map<std::string, Source>;

  SavedProjectionSources();
  ~SavedProjectionSources() override;

  SourceMap Resolve();

  void OnTangentSavedTabsChanged(TangentSavedTabBridge* bridge) override;
  void OnTangentSavedTabsDestroyed(TangentSavedTabBridge* bridge) override;

 private:
  base::ScopedMultiSourceObservation<TangentSavedTabBridge,
                                     TangentSavedTabBridge::Observer>
      observations_{this};
};

SavedProjectionSources& GlobalSavedProjectionSources();

// Product-facing alias for Chromium's internal pages (chrome:// shown as
// tangent://).
std::string TangentDisplayUrl(const GURL& url);

// security_state::SecurityLevel of `contents`' visible entry.
uint8_t VisibleSecurityLevel(content::WebContents* contents);

GURL TangentNavigationUrl(const std::string& input);

// The stock DevTools shortcut a raw key event names, if any.
std::optional<int> DevToolsCommandForKeyEvent(
    const input::NativeWebKeyboardEvent& event);

// True when a web keyboard event is an unmodified Escape key-down that the
// page did not consume.
bool IsUnmodifiedEscapeKeyEvent(const input::NativeWebKeyboardEvent& event);

// Self-owned helper matching Chromium's stock extension context-menu
// uninstall lifetime, but with Tangent's explicit profile and viewport parent.
class TangentExtensionUninstallHelper
    : public extensions::ExtensionUninstallDialog::Delegate {
 public:
  static void Begin(Profile* profile,
                    gfx::NativeWindow parent,
                    const extensions::Extension* extension);

 private:
  TangentExtensionUninstallHelper();
  ~TangentExtensionUninstallHelper() override;

  void OnExtensionUninstallDialogClosed(bool did_start_uninstall,
                                        const std::u16string& error) override;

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
  kSpaceMenuMoveLeft,
  kSpaceMenuMoveRight,
  kSpaceMenuShare,
  kSpaceMenuExport,
  kSpaceMenuManageSpaces,
  kSpaceMenuNewProfile = 99,
  kSpaceMenuProfileBase = 100,
  kSpaceMenuExportBase = 200,
  kSavedMenuRename = 500,
  kSavedFolderMenuSetIcon,
  kSavedFolderMenuDelete,
  kSavedFolderMenuDeleteWithContents,
  kSavedMenuCopyLink,
  kSavedMenuShare,
  kSavedMenuToggleMute,
  kSavedMenuEditPinned,
  kSavedMenuEditUrl,
  kSavedMenuResetUrl,
  kSavedMenuUpdateUrlToCurrent,
  kSavedMenuAddToFavorites,
  kSavedMenuOpenInSplit,
  kSavedMenuDuplicate,
  kSavedMenuMove,
  kSavedMenuUnload,
  kSavedMenuRemove,
  kSavedMenuRemoveFavorite,
  kSavedFolderMenuShare,
  kSavedFolderMenuNewNestedFolder,
  kSavedFolderMenuTurnIntoSpace,
  kSavedFolderMenuCopyAllLinks,
  kSavedFolderMenuDuplicate,
  kSavedFolderMenuMove,
  kSavedMenuCustomize,
  kSavedMenuShareMail,
  kSavedMenuShareMessages,
  kSavedMenuShareAirDrop,
  kTabMenuRename = 600,
  kTabMenuCopyLink,
  kTabMenuClose,
  kTabMenuRemoveFavorite,
  kTabMenuOpenInSplit,
  kTabMenuShare,
  kTabMenuToggleMute,
  kTabMenuDuplicate,
  kTabMenuMove,
  kTabMenuArchiveBelow,
  kExtensionMenuTogglePin = 700,
  kExtensionMenuOptions,
  kExtensionMenuManage,
  kExtensionMenuRemove,
  kDevToolsMenuDockRight = 800,
  kDevToolsMenuDockBottom,
  kDevToolsMenuDockLeft,
  kDevToolsMenuUndock,
  kDevToolsMenuClose,
  // The split's own menu, then one submenu per pane: kSplitMenuPaneBase + pane
  // * kSplitMenuPaneStride + item.
  kSplitMenuSeparate = 900,
  kSplitMenuSwap,
  kSplitMenuResetRatio,
  kSplitMenuCloseBoth,
  kSplitMenuPane0,
  kSplitMenuPane1,
  kSplitMenuPane2,
  kSplitMenuPane3,
  // Layout, Saved, and Copy Both Links; the saved-only items, and the unloaded
  // saved split's Open and Remove.
  kSplitMenuLayout,
  kSplitMenuSave,
  kSplitMenuUnsave,
  kSplitMenuRename,
  kSplitMenuChangeIcon,
  kSplitMenuResetNameIcon,
  kSplitMenuCopyBothLinks,
  kSplitMenuOpen,
  kSplitMenuRemove,
  kSplitMenuPaneBase = 920,
  kSingleMoveSpaceBase = 2000,
};

// A split pane submenu's items, offsets within its stride.
inline constexpr int kSplitMenuPaneStride = 8;
enum SplitPaneMenuItem : int {
  kSplitPaneSeparate = 0,
  kSplitPaneCopyLink,
  kSplitPaneRename,
  kSplitPaneClose,
  // The pane's "Open Links in Other Pane" check item.
  kSplitPaneLinksInOtherPane,
};
static_assert(kSplitMenuRemove < kSplitMenuPaneBase);
static_assert(kSplitPaneLinksInOtherPane < kSplitMenuPaneStride);

// The docked DevTools split's side on the wire (tangent-ui DockSide, snake
// case) and over the FFI (its discriminant). A pure re-typing.
inline constexpr std::array<std::string_view, 4> kDevToolsDockSides = {
    "right", "bottom", "left", "undocked"};
std::optional<uint32_t> DevToolsDockSideIndex(std::string_view side);

std::vector<ProfileAttributesEntry*> VisibleProfiles(ProfileManager* manager);

std::string ValidatedDefaultProfileKey(ProfileManager* manager);

// ProfileAttributesStorage is a process authority and BROWSER.profiles is a
// process projection. This process observer is the sole freshness gateway.
class ProfileProjectionObserver : public ProfileAttributesStorageObserver,
                                  public ProfileManagerObserver {
 public:
  ProfileProjectionObserver();
  ~ProfileProjectionObserver() override;

  void EnsureObserving();

  uint64_t revision() const { return revision_; }

  void OnProfileAdded(Profile*) override;
  void OnProfileAdded(const base::FilePath&) override;
  void OnProfileWasRemoved(const base::FilePath&,
                           const std::u16string&) override;
  void OnProfileNameChanged(const base::FilePath&,
                            const std::u16string&) override;
  void OnProfileSigninRequiredChanged(const base::FilePath&) override;
  void OnProfileIsOmittedChanged(const base::FilePath&) override;
  void OnProfileManagerDestroying() override;

 private:
  void Refresh();

  base::ScopedObservation<ProfileAttributesStorage,
                          ProfileAttributesStorageObserver>
      storage_observation_{this};
  base::ScopedObservation<ProfileManager, ProfileManagerObserver>
      manager_observation_{this};
  uint64_t revision_ = 0;
};

ProfileProjectionObserver& GlobalProfileProjectionObserver();

std::optional<uint64_t> FindGeneration(const base::DictValue& event,
                                       std::string_view key);

std::optional<workspace::PeekCommandTarget> ParsePeekCommandTarget(
    const base::DictValue& event,
    const std::string& source_viewport_id);

// A live tab's icon: the favicon controller's hi-res icon, else the visible
// entry's 16-DIP pick.
std::vector<uint8_t> LiveFaviconPng(TangentFaviconController* controller,
                                    content::WebContents* contents,
                                    bool dark_background);

}  // namespace tangent::browser_view_internal

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_INTERNAL_H_
