// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view.h"

#include <algorithm>
#include <string_view>

#include "base/auto_reset.h"
#include "base/check.h"
#include "base/command_line.h"
#include "base/containers/flat_map.h"
#include "base/containers/span.h"
#include "base/debug/stack_trace.h"
#include "base/files/file_util.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/logging.h"
#include "base/memory/ref_counted_memory.h"
#include "base/no_destructor.h"
#include "base/numerics/byte_conversions.h"
#include "base/observer_list.h"
#include "base/path_service.h"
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
#include "chrome/browser/extensions/extension_view_host.h"
#include "chrome/browser/extensions/extension_view_host_factory.h"
#include "chrome/browser/picture_in_picture/picture_in_picture_window_manager.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_attributes_entry.h"
#include "chrome/browser/profiles/profile_attributes_storage.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/profiles/profile_window.h"
#include "chrome/browser/reading_list/reading_list_model_factory.h"
#include "chrome/browser/tab_group_sync/tab_group_sync_service_factory.h"
#include "chrome/browser/tab_list/tab_list_interface.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_commands.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_features.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/extensions/extension_popup_types.h"
#include "chrome/browser/ui/tabs/split_tab_metrics.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model_observer.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "chrome/browser/ui/views/extensions/extension_popup.h"
#include "chrome/browser/ui/views/frame/contents_container_view.h"
#include "chrome/browser/ui/views/frame/multi_contents_view.h"
#include "chrome/browser/ui/views/frame/multi_contents_view_mini_toolbar.h"
#include "chrome/browser/ui/views/frame/top_container_view.h"
#include "chrome/browser/ui/views/page_info/page_info_bubble_specification.h"
#include "chrome/browser/ui/views/page_info/page_info_bubble_view.h"
#include "chrome/browser/ui/views/toolbar/toolbar_view.h"
#include "chrome/common/chrome_paths.h"
#include "chrome/common/webui_url_constants.h"
#include "components/dom_distiller/core/url_utils.h"
#include "components/omnibox/browser/autocomplete_classifier.h"
#include "components/omnibox/browser/autocomplete_match.h"
#include "components/reading_list/core/reading_list_entry.h"
#include "components/reading_list/core/reading_list_model.h"
#include "components/saved_tab_groups/internal/saved_tab_group_model.h"
#include "components/saved_tab_groups/internal/tab_group_sync_service_impl.h"
#include "components/saved_tab_groups/public/saved_tab_group.h"
#include "components/saved_tab_groups/public/tab_group_sync_service.h"
#include "components/sessions/content/session_tab_helper.h"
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
#include "content/public/browser/reload_type.h"
#include "content/public/browser/render_widget_host_view.h"
#include "content/public/browser/web_contents.h"
#include "content/public/common/page_zoom.h"
#include "content/public/common/url_constants.h"
#include "extensions/browser/disable_reason.h"
#include "extensions/browser/extension_action.h"
#include "extensions/browser/extension_action_manager.h"
#include "extensions/browser/extension_registrar.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/buildflags/buildflags.h"
#include "extensions/common/extension.h"
#include "extensions/common/extension_set.h"
#include "tangent/browser/boosts/boost_registry.h"
#include "tangent/browser/boosts/boost_tab_helper.h"
#include "tangent/browser/extensions/extension_api_adapter.h"
#include "tangent/browser/notes/notes_registry.h"
#include "tangent/browser/reading_list/reading_list_bridge.h"
#include "tangent/browser/session/tangent_session_restore.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/spaces/space_tab_registry.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_features.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/tangent_switches.h"
#include "tangent/browser/ui/tangent_event_names.h"
#include "tangent/browser/ui/views/tangent_account_controller.h"
#include "tangent/browser/ui/views/tangent_browser_view_layout.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_downloads_controller.h"
#include "tangent/browser/ui/views/tangent_favicon_controller.h"
#include "tangent/browser/ui/views/tangent_history_controller.h"
#include "tangent/browser/ui/views/tangent_palette_autocomplete_controller.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "third_party/skia/include/core/SkColor.h"
#include "ui/base/clipboard/scoped_clipboard_writer.h"
#include "ui/base/cursor/cursor.h"
#include "ui/base/metadata/metadata_impl_macros.h"
#include "ui/base/mojom/menu_source_type.mojom.h"
#include "ui/base/page_transition_types.h"
#include "ui/base/window_open_disposition.h"
#include "ui/compositor/compositor.h"
#include "ui/compositor/layer.h"
#include "ui/display/screen.h"
#include "ui/events/event.h"
#include "ui/gfx/geometry/insets.h"
#include "ui/gfx/image/image.h"
#include "ui/menus/simple_menu_model.h"
#include "ui/native_theme/native_theme.h"
#include "ui/views/background.h"
#include "ui/views/bubble/bubble_anchor.h"
#include "ui/views/bubble/bubble_border.h"
#include "ui/views/controls/menu/menu_runner.h"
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

// Tabs are identified over FFI by real stable UUIDs attached to WebContents.
// SessionIDs remain a runtime lookup accelerator only.
std::array<uint8_t, 16> TabUuidFromSessionId(int32_t session_id) {
  content::WebContents* contents = TangentTabId::FindBySessionId(session_id);
  return contents ? TangentTabId::ToBytes(TangentTabId::GetOrCreate(contents))
                  : std::array<uint8_t, 16>{};
}

std::string TabUuidStringFromSessionId(int32_t session_id) {
  content::WebContents* contents = TangentTabId::FindBySessionId(session_id);
  return contents ? TangentTabId::GetOrCreate(contents).AsLowercaseString()
                  : std::string();
}

// Resolves a stable UUID to its current ephemeral SessionID. Every caller uses
// the result within the same UI task; durable state never stores this value.
int32_t SessionIdFromTabUuidString(const std::string& uuid_string) {
  const base::Uuid uuid = ParseTabUuid(uuid_string);
  if (!uuid.is_valid()) {
    return -1;
  }
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->IsDeleteScheduled()) {
      continue;
    }
    TabStripModel* model = window->GetTabStripModel();
    for (int index = 0; index < model->count(); ++index) {
      content::WebContents* contents = model->GetWebContentsAt(index);
      const base::Uuid* candidate = TangentTabId::Get(contents);
      if (candidate && *candidate == uuid) {
        return sessions::SessionTabHelper::IdForTab(contents).id();
      }
    }
  }
  return -1;
}

std::map<int32_t, std::u16string>& TabCustomTitles() {
  static base::NoDestructor<std::map<int32_t, std::u16string>> titles;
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

// A live tab located in a specific window's TabStripModel (short-lived).
struct LiveTabLoc {
  raw_ptr<TabStripModel> model = nullptr;
  int index = -1;
  raw_ptr<Browser> browser = nullptr;
};

// Locate the live tab with `session_id` in any TYPE_NORMAL window of `profile`.
// Returns an empty location when no live WebContents matches — e.g. an
// unloaded saved-tab placeholder whose materialization was closed.
LiveTabLoc FindLiveTab(Profile* profile, int32_t session_id) {
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->IsDeleteScheduled() || window->GetProfile() != profile) {
      continue;
    }
    TabStripModel* model = window->GetTabStripModel();
    for (int i = 0; i < model->count(); i++) {
      content::WebContents* contents = model->GetWebContentsAt(i);
      if (contents && !contents->IsBeingDestroyed() &&
          sessions::SessionTabHelper::IdForTab(contents).id() == session_id) {
        return {model, i, window->GetBrowserForMigrationOnly()};
      }
    }
  }
  return {};
}

Browser* FindMountedPresenter(const std::string& viewport_id,
                              Profile* profile,
                              const std::string& space_id) {
  if (viewport_id.empty() || !profile || space_id.empty()) {
    return nullptr;
  }
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (!window || window->IsDeleteScheduled() ||
        window->GetProfile() != profile) {
      continue;
    }
    const InternalBrowserInfo* info =
        GetInternalBrowserInfo(window->GetSessionID().id());
    if (!info || info->role != InternalBrowserRole::kPresenter ||
        info->viewport_id != viewport_id ||
        info->mounted_space_id != space_id) {
      continue;
    }
    Browser* presenter = window->GetBrowserForMigrationOnly();
    if (presenter && !presenter->IsAttemptingToCloseBrowser()) {
      return presenter;
    }
  }
  return nullptr;
}

void ResolvePresenterSpaceTabs(
    base::WeakPtr<Profile> profile,
    const std::string& space_id,
    TangentPresenterManager::ResolveResultCallback callback) {
  if (!profile || space_id.empty()) {
    std::move(callback).Run(false, {});
    return;
  }

  SpaceTabRegistry::ReconcileProfile(profile.get());
  const std::vector<ResolvedTab> resolved =
      SpaceTabRegistry::ForSpace(space_id)->ResolveAll(profile.get());
  std::vector<PresenterSpaceTab> tabs;
  tabs.reserve(resolved.size());
  bool selected = false;
  for (const ResolvedTab& tab : resolved) {
    if (!tab.window || !tab.contents || tab.window->IsDeleteScheduled()) {
      std::move(callback).Run(false, {});
      return;
    }
    const bool owner_selected =
        !selected &&
        tab.window->GetTabStripModel()->GetActiveWebContents() == tab.contents;
    selected |= owner_selected;
    tabs.push_back(PresenterSpaceTab{
        tab.window->GetWeakPtr(), tab.contents->GetWeakPtr(), owner_selected});
  }
  std::move(callback).Run(true, std::move(tabs));
}

void OnPresenterInternalBrowserCreated(Browser* browser,
                                       InternalBrowserRole role,
                                       const std::string& viewport_id) {
  CHECK(browser);
  CHECK_NE(role, InternalBrowserRole::kNone);
  DCHECK_EQ(GetInternalBrowserRole(browser->session_id().id()), role);
  const InternalBrowserInfo* info =
      GetInternalBrowserInfo(browser->session_id().id());
  DCHECK(info);
  DCHECK_EQ(info->viewport_id, viewport_id);

  // AddedToWidget already suppresses GPUI and every presentable-window
  // feature from creation-time role identity. The compatibility parking path
  // still invokes its idempotent teardown because older wired Chromium trees
  // may have constructed the bridge before role-aware AddedToWidget landed.
  if (role == InternalBrowserRole::kParking) {
    if (auto* view = views::AsViewClass<TangentBrowserView>(
            BrowserView::GetBrowserViewForBrowser(browser))) {
      view->MarkHeadlessHomeBrowser();
    }
    // Profiles restore lazily into their parking owner before the mount
    // resolver snapshots logical space membership. This is essential for a
    // foreign profile whose first use in this process is a space switch.
    RestoreTangentProfileInto(browser);
  }
}

base::OnceClosure PauseSavedGroupObservation(Profile* profile) {
  tab_groups::TabGroupSyncService* service =
      profile ? tab_groups::TabGroupSyncServiceFactory::GetForProfile(profile)
              : nullptr;
  if (!service) {
    return base::OnceClosure();
  }
  std::unique_ptr<tab_groups::ScopedLocalObservationPauser> pauser =
      service->CreateScopedLocalObserverPauser();
  return base::BindOnce(
      [](std::unique_ptr<tab_groups::ScopedLocalObservationPauser>) {},
      std::move(pauser));
}

void InstallPresenterIntegration() {
  static bool installed = false;
  if (installed) {
    return;
  }
  installed = true;
  TangentPresenterManager* manager = TangentPresenterManager::GetInstance();
  manager->SetOrderedSpaceTabsResolver(
      base::BindRepeating(&ResolvePresenterSpaceTabs));
  manager->SetBrowserCreatedCallback(
      base::BindRepeating(&OnPresenterInternalBrowserCreated));
  manager->SetTabMoveObservationPauser(
      base::BindRepeating(&PauseSavedGroupObservation));
}

// Resolves every DISTINCT space-backing profile_key to its Profile — one
// ProfileManager lookup per key per sync (docs/cross-profile-spaces.md rule 9:
// the sync fan-outs serialize every space whose profile is LOADED, so the
// swipe's cross-profile neighbor columns render real rows mid-drag). Lookup
// only, never loads (rules 2/3: profiles are resolved fresh at use time, and
// an unloaded profile renders identity-only until something else loads it) —
// keys whose profile is not loaded map to nullptr; callers skip those spaces.
std::map<std::string, Profile*> LoadedSpaceProfiles() {
  std::map<std::string, Profile*> profiles;
  ProfileManager* pm = g_browser_process->profile_manager();
  base::FilePath user_data_dir;
  if (!pm || !base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
    return profiles;
  }
  for (const Space& space : SpaceRegistry::GetInstance()->spaces()) {
    auto [it, inserted] = profiles.try_emplace(space.profile_key, nullptr);
    if (inserted) {
      it->second =
          pm->GetProfileByPath(user_data_dir.Append(space.profile_key));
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

GURL TangentNavigationUrl(const std::string& input) {
  constexpr std::string_view kTangent = "tangent://";
  if (base::StartsWith(input, kTangent, base::CompareCase::INSENSITIVE_ASCII)) {
    return GURL(std::string("chrome://") + input.substr(kTangent.size()));
  }
  return GURL();
}

// Space context-menu command ids. Profile-submenu entries use
// kSpaceMenuProfileBase + n and are resolved via menu_profile_targets_.
enum SpaceMenuCommand {
  kSpaceMenuRename = 1,
  kSpaceMenuChangeIcon,
  kSpaceMenuChangeProfile,
  kSpaceMenuDelete,
  kSpaceMenuProfileBase = 100,
  kTabMenuRename = 600,
  kTabMenuCopyLink,
  kTabMenuArchive,
  kTabMenuClose,
  kTabMenuRemoveFavorite,
  kExtensionMenuDisable = 700,
  kExtensionMenuManage,
};

}  // namespace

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

BEGIN_METADATA(TangentBrowserView)
END_METADATA

TangentBrowserView::TangentBrowserView(Browser* browser)
    : BrowserView(browser),
      headless_home_browser_(
          IsInternalBrowserWindowId(browser->session_id().id())) {
  VLOG(1) << "TangentBrowserView: creating (extends BrowserView)";
}

TangentBrowserView::~TangentBrowserView() {
  frame_timer_.Stop();
  if (transplant_controller_) {
    transplant_controller_->Detach();
  }
  if (!viewport_id_.empty()) {
    const DisplayContext context =
        DisplayContextRegistry::GetInstance()->ForViewport(browser());
    base::WeakPtr<Profile> profile = context.profile
                                         ? context.profile->GetWeakPtr()
                                         : base::WeakPtr<Profile>();
    TangentPresenterManager::GetInstance()->UnmountViewport(
        viewport_id_,
        base::BindOnce(
            [](base::WeakPtr<Profile> profile,
               PresenterTransactionResult result) {
              if (profile &&
                  result.status == PresenterTransactionStatus::kUnmounted) {
                TangentExtensionApi::Unmount(result.viewport_id, profile.get());
              }
            },
            std::move(profile)));
    DisplayContextRegistry::GetInstance()->UnregisterViewport(browser());
  }
  // The ScopedObservation members (saved-tab service, toolbar actions model,
  // zoom controller) and the per-feature controllers' observations remove
  // themselves when the members are destroyed after this body runs.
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
  extension_popup_anchor_ = nullptr;
}

void TangentBrowserView::Layout(PassKey key) {
  TRACE_EVENT0("ui", "TangentBrowserView::Layout");
  // Bypass BrowserView's layout, which assumes its toolbar/tabstrip geometry;
  // our TangentBrowserViewLayout positions everything instead.
  LayoutSuperclass<views::View>(this);
}

void TangentBrowserView::AddedToWidget() {
  BrowserView::AddedToWidget();

  // Presenter/parking Browsers need a realized BrowserView and ContentsWebView
  // but never own GPUI chrome, feature controllers, or a physical viewport.
  // Their creation-time role was registered before this window was built, so
  // suppressing the bridge here also removes the old create-then-destroy race.
  if (headless_home_browser_) {
    return;
  }

  viewport_id_ =
      DisplayContextRegistry::GetInstance()->RegisterViewport(browser());
  InstallPresenterIntegration();

  // Hidden Chrome UI views must not capture keyboard focus; GPUI (via
  // forwarded events) and the web contents own input.
  if (toolbar()) {
    toolbar()->SetFocusBehavior(FocusBehavior::NEVER);
  }
  if (top_container()) {
    top_container()->SetFocusBehavior(FocusBehavior::NEVER);
  }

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

  extension_popup_anchor_ = AddChildView(std::make_unique<views::View>());
  extension_popup_anchor_->SetCanProcessEventsWithinSubtree(false);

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

  InitGpuiBridge();
  // Authoritative restore targets the profile's parking owner. The visible
  // Browser is a viewport shell and must never transiently own the entire
  // restored profile before the selected logical space is mounted.
  Browser* parking =
      TangentPresenterManager::GetInstance()->GetOrCreateParkingBrowser(
          browser()->profile());
  if (parking) {
    RestoreTangentProfileInto(parking);
  }
  MountDisplayedSpace(browser()->profile(), ActiveSpaceIdString());
  InvalidateLayout();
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
  // While the GPUI palette is open it owns the keyboard.
  if (gpui_handle_ && gpui_wants_keys_) {
    if (ForwardKeyEventGpuiMac(gpui_handle_, *event)) {
      event->SetHandled();
      return;
    }
  }
#endif
  BrowserView::OnKeyEvent(event);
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
  RefreshDisplayContext();
#if BUILDFLAG(IS_MAC)
  if (gpui_handle_) {
    WindowSetActiveGpuiMac(gpui_handle_, active);
    SyncTabsToGpui();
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

void TangentBrowserView::OnTabStripModelChanged(
    TabStripModel* tab_strip_model,
    const TabStripModelChange& change,
    const TabStripSelectionChange& selection) {
  BrowserView::OnTabStripModelChanged(tab_strip_model, change, selection);
#if BUILDFLAG(IS_MAC)
  // A routed stock Chromium command executes against the hidden Browser that
  // OWNS the displayed foreign tab. If that command changes the model's active
  // tab (restore/duplicate/move/select/open-as-tab, including future command
  // ids), make every visible host of that home follow the new active contents.
  // This observer is the other half of generic command routing: no shortcut
  // needs its own transplant fix.
  if (headless_home_browser_ && selection.active_tab_changed()) {
    // Defer out of TabStripModel's mutation. Move-to-window removes then
    // inserts, so synchronously detaching here can observe a WebContents with
    // no owner between those phases. One task later ownership and the final
    // active selection are stable (and bursts coalesce into harmless no-ops).
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(
            [](base::WeakPtr<TangentBrowserView> home_view) {
              if (!home_view || !home_view->headless_home_browser_) {
                return;
              }
              Browser* home = home_view->browser();
              content::WebContents* next =
                  home->tab_strip_model()->GetActiveWebContents();
              for (BrowserWindowInterface* window :
                   GetAllBrowserWindowInterfaces()) {
                if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
                    window->IsDeleteScheduled()) {
                  continue;
                }
                Browser* candidate_browser =
                    window->GetBrowserForMigrationOnly();
                BrowserView* candidate_browser_view =
                    candidate_browser ? BrowserView::GetBrowserViewForBrowser(
                                            candidate_browser)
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
                const DisplayContext display =
                    DisplayContextRegistry::GetInstance()->ForViewport(
                        candidate_browser);
                const bool already_attached =
                    candidate->transplant_controller_->home_browser() == home;
                if (!already_attached && display.owner_browser.get() != home) {
                  continue;
                }
                std::optional<Space> displayed_space =
                    SpaceRegistry::GetInstance()->FindSpace(
                        candidate->ActiveSpaceIdString());
                if (!displayed_space) {
                  continue;
                }
                if (next && !next->IsBeingDestroyed() &&
                    !SpaceTabRegistry::IsInfrastructure(next)) {
                  candidate->transplant_controller_->Attach(
                      next, home, displayed_space->id);
                } else if (candidate->transplant_controller_
                               ->has_transplant()) {
                  candidate->transplant_controller_->Detach();
                  candidate->OnTransplantLost();
                }
                candidate->RebindExtensionActionsToDisplayedProfile();
                candidate->SyncTabsToGpui();
              }
            },
            weak_factory_.GetWeakPtr()));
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
  if (change.type() == TabStripModelChange::kRemoved) {
    if (const TabStripModelChange::Remove* remove = change.GetRemove()) {
      for (const TabStripModelChange::RemovedTab& removed : remove->contents) {
        if (removed.session_id.has_value() &&
            TabRemoveReasonUtils::WillDeleteTab(removed.remove_reason)) {
          TabCustomTitles().erase(removed.session_id->id());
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
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE,
      base::BindOnce(
          [](base::WeakPtr<TangentBrowserView> view) {
            if (!view) {
              return;
            }
            // Inherited chrome://newtab tabs (session restore)
            // can never finish loading on a regular profile —
            // land them on about:blank before anything keys off
            // them.
            view->SanitizeInheritedNewTabs();
            // Headless homes: the blank infrastructure
            // placeholder is only scaffolding for the NSView —
            // retire it once a real tab exists.
            view->CloseHomePlaceholderIfRedundant();
            SpaceTabRegistry::ReconcileProfile(view->browser()->profile());
            // Post-Reconcile the space partition reflects the
            // close/insert; this pass is authoritative (the
            // synchronous pre-Reconcile call in the observer may
            // have seen the closing tab as still live).
            view->UpdateSpaceEmptyState();
            SyncTabsToAllWindows();
            // Saved rows carry their own materialized-tab active
            // flag. Refresh it on selection changes too; otherwise
            // the last active saved row remains highlighted after a
            // Today tab becomes active.
            SyncSavedTabsToAllWindows();
            // Extension action badge/title/popup state is per active
            // tab; re-push this window's actions on any strip change
            // (which includes active-tab selection).
            view->SyncExtensionActionsToGpui();
          },
          weak_factory_.GetWeakPtr()));
}

bool TangentBrowserView::HandleBrowserCommand(int command_id) {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    // AppKit may originate a key equivalent through an internal owner Browser.
    // DisplayContextRegistry is the sole owner -> viewport routing seam; do
    // not rediscover presentation by scanning windows or comparing active
    // tabs, which becomes ambiguous with multiple viewports/presenters.
    if (headless_home_browser_) {
      DisplayContext context =
          DisplayContextRegistry::GetInstance()->ForOwner(browser());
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
    case IDC_NEW_TAB:
      WindowOpenPaletteGpuiMac(gpui_handle_, /*mode=*/1);
      return true;
    case IDC_FOCUS_LOCATION:
      WindowOpenPaletteGpuiMac(gpui_handle_, /*mode=*/0);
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
      // Cmd+1..8: select the Nth tab as GPUI lays them out (pinned favorites
      // grid first, then the regular list), NOT this window's raw model order
      // — the two diverge once the shared pool spans multiple windows.
      SelectVisibleTabAtIndex(command_id - IDC_SELECT_TAB_0);
      return true;
    case IDC_SELECT_LAST_TAB:
      // Cmd+9: the last tab in GPUI's display order.
      SelectVisibleTabAtIndex(-1);
      return true;
    case IDC_CLOSE_TAB:
      // Cmd+W on a persistent tab (saved row materialization or pinned
      // favorite) UNLOADS it — the live WebContents closes but the saved row
      // survives, now unloaded — instead of removing the favorite. ALL other
      // Tangent tabs also close through HandleTabClosed: stock CloseTab
      // resolves browser()'s own active tab, which is the hidden native-profile
      // tab while a foreign-profile transplant is displayed. Falling through
      // here would close a tab of an inactive space and could empty or close
      // the visible Browser window. Never let the stock route run.
      if (MaybeUnloadPersistentTabOnClose()) {
        return true;
      }
      if (content::WebContents* active = EffectiveActiveWebContents()) {
        HandleTabClosed(TabUuidStringFromSessionId(
            sessions::SessionTabHelper::IdForTab(active).id()));
      }
      return true;
    case IDC_BOOKMARK_THIS_TAB:
      if (content::WebContents* active = EffectiveActiveWebContents()) {
        HandleTabSaveRequested(
            TabUuidStringFromSessionId(
                sessions::SessionTabHelper::IdForTab(active).id()),
            /*index=*/std::nullopt);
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
  // clicks). AppKit-level capture is only needed while a native web view
  // could swallow events over the content region: the palette overlay and
  // sidebar-resize drags. Ghost mode has no web view; it rides the views
  // tree via the ghost_active_ checks in OnMouseEvent/OnMouseMoved. (Empty
  // state always has the palette open, so gpui_wants_keys_ already covers it.)
  SetGpuiMouseInterceptMac(gpui_handle_, gpui_wants_keys_ ||
                                             sidebar_resizing_ ||
                                             gpui_transient_ui_open_);
#endif
}

void TangentBrowserView::SetGpuiContentBounds(const gfx::Rect& bounds,
                                              int corner_radius) {
  gpui_content_bounds_ = bounds;
#if BUILDFLAG(IS_MAC)
  SetTrafficLightsHiddenGpuiMac(gpui_handle_, bounds.x() == 0);
  // Publish the sidebar-resize handle zone (12px straddling the island's
  // left edge, spanning the island's height) so the GPUI host view claims
  // presses on BOTH sides of the edge — island-side presses otherwise fall
  // through to the web view and the drag can never start. Cleared while the
  // sidebar is collapsed/fullscreen (island at x=0).
  gfx::Rect resize_zone;
  if (bounds.x() > 0) {
    resize_zone = gfx::Rect(bounds.x() - 6, bounds.y(), 12, bounds.height());
  }
  SetSidebarResizeZoneGpuiMac(gpui_handle_, resize_zone);
#endif
  if (tangent_layout_) {
    tangent_layout_->SetContentBounds(bounds);
    tangent_layout_->SetContentCornerRadius(corner_radius);
  }
  InvalidateLayout();
}

views::View* TangentBrowserView::transplant_content_host() {
  return transplant_controller_ ? transplant_controller_->content_host_view()
                                : nullptr;
}

content::WebContents* TangentBrowserView::EffectiveActiveWebContents() {
  if (transplant_controller_ && transplant_controller_->has_transplant()) {
    return transplant_controller_->transplanted_contents();
  }
  const DisplayContext context =
      DisplayContextRegistry::GetInstance()->ForViewport(browser());
  if (!context.viewport_id.empty()) {
    return context.contents;
  }
  return GetActiveWebContents();
}

Browser* TangentBrowserView::EffectiveCommandBrowser() {
  const DisplayContext context =
      DisplayContextRegistry::GetInstance()->ForViewport(browser());
  if (context.owner_browser && !context.owner_browser->IsDeleteScheduled() &&
      !context.owner_browser->IsAttemptingToCloseBrowser()) {
    return context.owner_browser;
  }
  if (!context.viewport_id.empty()) {
    return nullptr;
  }
#if BUILDFLAG(IS_MAC)
  if (transplant_controller_ && transplant_controller_->has_transplant()) {
    Browser* home = transplant_controller_->home_browser();
    if (home && !home->IsDeleteScheduled() &&
        !home->IsAttemptingToCloseBrowser()) {
      return home;
    }
  }
#endif
  return browser();
}

Profile* TangentBrowserView::DisplayedProfile() {
  const std::optional<Space> space =
      SpaceRegistry::GetInstance()->FindSpace(ActiveSpaceIdString());
  Profile* profile = ActiveSpaceProfile();
  if (!space || !profile ||
      profile->GetBaseName().AsUTF8Unsafe() != space->profile_key) {
    return nullptr;
  }
  return profile;
}

void TangentBrowserView::RefreshDisplayContext() {
  if (viewport_id_.empty() || headless_home_browser_) {
    return;
  }

  const std::string space_id = ActiveSpaceIdString();
  std::optional<Space> space =
      SpaceRegistry::GetInstance()->FindSpace(space_id);
  const std::string profile_key =
      space ? space->profile_key
            : browser()->profile()->GetBaseName().AsUTF8Unsafe();
  Profile* profile = DisplayedProfile();
  if (profile && profile->GetBaseName().AsUTF8Unsafe() != profile_key) {
    profile = nullptr;  // Foreign profile is not loaded yet.
  }

  content::WebContents* contents = nullptr;
  Browser* owner = FindMountedPresenter(viewport_id_, profile, space_id);
  if (!owner && profile == browser()->profile()) {
    owner = browser();
  }
  if (!empty_state_ && !ghost_active_) {
    if (transplant_controller_ && transplant_controller_->has_transplant()) {
      contents = transplant_controller_->transplanted_contents();
      owner = transplant_controller_->home_browser();
    } else if (owner && owner != browser()) {
      contents = owner->tab_strip_model()->GetActiveWebContents();
    } else if (profile == browser()->profile()) {
      content::WebContents* candidate =
          browser()->tab_strip_model()->GetActiveWebContents();
      if (candidate) {
        const int32_t candidate_id =
            sessions::SessionTabHelper::IdForTab(candidate).id();
        const std::vector<ResolvedTab> tabs =
            SpaceTabRegistry::ForSpace(space_id)->ResolveAll(profile);
        if (std::ranges::any_of(tabs, [&](const ResolvedTab& tab) {
              return tab.session_id == candidate_id;
            })) {
          contents = candidate;
        }
      }
    }
  }

  DisplayContextRegistry::GetInstance()->UpdateViewport(
      browser(), space_id, profile_key, profile, contents, owner,
      GetWidget() && GetWidget()->IsActive());
}

void TangentBrowserView::OnTransplantLost() {
  // Called mid WebContents/Browser teardown: defer one task so the strip and
  // views settle first (same discipline as OnTabStripModelChanged's deferred
  // reconcile).
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE,
      base::BindOnce(
          [](base::WeakPtr<TangentBrowserView> self) {
            if (!self) {
              return;
            }
            std::optional<Space> space =
                SpaceRegistry::GetInstance()->FindSpace(
                    self->ActiveSpaceIdString());
            Profile* space_profile = self->ActiveSpaceProfile();
            // Still displaying a cross-profile space: re-transplant the
            // space profile's surviving active tab when a LIVE (not
            // closing) browser of that profile still has one. Never creates
            // a Browser or shows a window — a dead home simply means the
            // space settles into its empty state.
            if (space && space_profile != self->browser()->profile() &&
                self->transplant_controller_ &&
                !self->transplant_controller_->has_transplant()) {
              for (BrowserWindowInterface* window :
                   GetAllBrowserWindowInterfaces()) {
                if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
                    window->IsDeleteScheduled() ||
                    window->GetProfile() != space_profile) {
                  continue;
                }
                Browser* home = window->GetBrowserForMigrationOnly();
                if (!home || home->IsAttemptingToCloseBrowser()) {
                  continue;
                }
                // Transplant sources are exclusively tagged headless homes
                // (rule 8): never steal a visible foreign window's active
                // tab. The infrastructure placeholder is scaffolding, not
                // content — settle into the empty state instead of showing
                // a blank transplant.
                auto* home_view = views::AsViewClass<TangentBrowserView>(
                    BrowserView::GetBrowserViewForBrowser(home));
                if (!home_view || !home_view->is_headless_home_browser()) {
                  continue;
                }
                content::WebContents* next =
                    window->GetTabStripModel()->GetActiveWebContents();
                if (next && !SpaceTabRegistry::IsInfrastructure(next)) {
                  self->transplant_controller_->Attach(next, home, space->id);
                  break;
                }
              }
            }
            self->UpdateSpaceEmptyState();
            self->SyncSpacesToGpui();
            self->SyncTabsToGpui();
          },
          weak_factory_.GetWeakPtr()));
}

// ---- Headless home browsers (docs/cross-profile-spaces.md rule 5) ---------
// The hidden per-profile home Browser must never be ordered into the window
// server or become key: under a tiling WM (AeroSpace) every listed window is
// managed, so an "off-screen" window is tiled straight back on-screen and
// focused. Rather than chase every Chromium entry point that can show or
// activate a BrowserWindow after creation (Navigate's ScopedBrowserShower,
// Browser::ActivateContents on renderer window.focus(), AppController's
// ActivateBrowser on app reactivation, tab restore), the window object itself
// refuses. VLOG(1) records who tried, with a stack for the live trace.

void TangentBrowserView::MarkHeadlessHomeBrowser() {
  DCHECK(headless_home_browser_);
  // Identity was published from Browser's constructor, before extension
  // controller registration. A post-Create registration here used to leave a
  // synchronous windows.onCreated/popup-dispatch race.
  DCHECK_EQ(GetInternalBrowserRole(browser()->session_id().id()),
            InternalBrowserRole::kParking);
  // Creation-time role detection prevents AddedToWidget from creating a GPUI
  // bridge for infrastructure Browsers. Keep the teardown idempotent during
  // migration so older already-created instances remain safe.
  frame_timer_.Stop();
#if !defined(OFFICIAL_BUILD)
  test_input_timer_.Stop();
#endif
#if BUILDFLAG(IS_MAC)
  if (gpui_handle_) {
    DestroyGpuiBridgeMac(gpui_handle_);
    gpui_handle_ = 0;
  }
#endif
  // The bridge-dependent feature controllers and observations exist only to
  // push GPUI state; without a bridge they are dead weight (observers,
  // favicon lookups, download-history warming). Drop them in reverse
  // creation order; the Sync* callers all null-check them.
  palette_controller_.reset();
  history_controller_.reset();
  downloads_controller_.reset();
  account_controller_.reset();
  reading_list_bridge_.reset();
  favicon_controller_.reset();
  saved_tab_service_observation_.Reset();
  toolbar_actions_model_observation_.Reset();
  zoom_controller_observation_.Reset();
}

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
  if (empty_state_) {
    // Empty-state space: the model-active WebContents belongs to another
    // space and is detached from the view. Capturing it would paint that
    // space's page under the glass overlay (user bug: opening the site menu
    // on an empty space "switched" the island to the other space's tab).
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
  std::optional<base::Value> parsed =
      base::JSONReader::Read(event_json, base::JSON_PARSE_RFC);
  if (!parsed || !parsed->is_dict()) {
    LOG(WARNING) << "TangentBrowserView: unparseable GPUI event: "
                 << event_json;
    return;
  }
  const base::DictValue& event = parsed->GetDict();
  const std::string* type = event.FindString("type");
  if (!type) {
    return;
  }

  using EventHandler = void (TangentBrowserView::*)(const base::DictValue&);
  using EventHandlerMap = base::flat_map<std::string_view, EventHandler>;
  // Built once; the sorted flat_map makes each dispatch a binary search.
  // Keys are the generated events:: constants (tangent_event_names.h), one
  // per Rust HostEvent variant, so a rename on either side fails to compile
  // here instead of silently dropping events.
  static const base::NoDestructor<EventHandlerMap> handlers(EventHandlerMap({
      {events::kPaletteOpened, &TangentBrowserView::OnEventPaletteOpened},
      {events::kPaletteClosed, &TangentBrowserView::OnEventPaletteClosed},
      {events::kPaletteQuery, &TangentBrowserView::OnEventPaletteQuery},
      {events::kPaletteSuggestionChosen,
       &TangentBrowserView::OnEventPaletteSuggestionChosen},
      {events::kTabSelected, &TangentBrowserView::OnEventTabSelected},
      {events::kSpaceSelected, &TangentBrowserView::OnEventSpaceSelected},
      {events::kTabClosed, &TangentBrowserView::OnEventTabClosed},
      {events::kTabArchived, &TangentBrowserView::OnEventTabArchived},
      {events::kTabReopenArchived,
       &TangentBrowserView::OnEventTabReopenArchived},
      {events::kTabBringBack, &TangentBrowserView::OnEventTabBringBack},
      {events::kSpaceCreateRequested,
       &TangentBrowserView::OnEventSpaceCreateRequested},
      {events::kSpaceRenameRequested,
       &TangentBrowserView::OnEventSpaceRenameRequested},
      {events::kSpaceMenuRequested,
       &TangentBrowserView::OnEventSpaceMenuRequested},
      {events::kTabSaveRequested, &TangentBrowserView::OnEventTabSaveRequested},
      {events::kSavedTabActivated,
       &TangentBrowserView::OnEventSavedTabActivated},
      {events::kSavedTabUnloaded, &TangentBrowserView::OnEventSavedTabUnloaded},
      {events::kSavedTabRemoved, &TangentBrowserView::OnEventSavedTabRemoved},
      {events::kReadingListAdd, &TangentBrowserView::OnEventReadingListAdd},
      {events::kReadingListOpen, &TangentBrowserView::OnEventReadingListOpen},
      {events::kReadingListRemove,
       &TangentBrowserView::OnEventReadingListRemove},
      {events::kReadingListMarkRead,
       &TangentBrowserView::OnEventReadingListMarkRead},
      {events::kSpaceThemeChanged,
       &TangentBrowserView::HandleSpaceThemeChanged},
      {events::kSpaceRenamed, &TangentBrowserView::OnEventSpaceRenamed},
      {events::kTabRenameRequested,
       &TangentBrowserView::OnEventTabRenameRequested},
      {events::kTabRenamed, &TangentBrowserView::OnEventTabRenamed},
      {events::kRenameEnded, &TangentBrowserView::OnEventRenameEnded},
      {events::kSpaceIconChanged, &TangentBrowserView::OnEventSpaceIconChanged},
      {events::kSidebarResizeStarted,
       &TangentBrowserView::OnEventSidebarResizeStarted},
      {events::kSidebarResizeEnded,
       &TangentBrowserView::OnEventSidebarResizeEnded},
      {events::kTransientUiOpened,
       &TangentBrowserView::OnEventTransientUiOpened},
      {events::kTransientUiClosed,
       &TangentBrowserView::OnEventTransientUiClosed},
      {events::kSiteMenuGlass, &TangentBrowserView::OnEventSiteMenuGlass},
      {events::kNavigate, &TangentBrowserView::OnEventNavigate},
      {events::kNavBack, &TangentBrowserView::OnEventNavBack},
      {events::kNavForward, &TangentBrowserView::OnEventNavForward},
      {events::kNavReload, &TangentBrowserView::OnEventNavReload},
      {events::kZoomReset, &TangentBrowserView::OnEventZoomReset},
      {events::kReaderToggle, &TangentBrowserView::OnEventReaderToggle},
      {events::kHaptic, &TangentBrowserView::OnEventHaptic},
      {events::kTabReordered, &TangentBrowserView::OnEventTabReordered},
      {events::kTabPinToggled, &TangentBrowserView::OnEventTabPinToggled},
      {events::kTabContextRequested,
       &TangentBrowserView::OnEventTabContextRequested},
      {events::kTabMuteToggled, &TangentBrowserView::OnEventTabMuteToggled},
      {events::kSplitCreate, &TangentBrowserView::OnEventSplitCreate},
      {events::kSplitClose, &TangentBrowserView::OnEventSplitClose},
      {events::kGeneralCommand, &TangentBrowserView::OnEventGeneralCommand},
      {events::kExtensionsManage, &TangentBrowserView::OnEventExtensionsManage},
      {events::kSiteSettingsRequested,
       &TangentBrowserView::OnEventSiteSettingsRequested},
      {events::kExtensionActionClicked,
       &TangentBrowserView::HandleExtensionActionClicked},
      {events::kExtensionContextRequested,
       &TangentBrowserView::OnEventExtensionContextRequested},
      {events::kBoostEditorRequested,
       &TangentBrowserView::HandleBoostEditorRequested},
      {events::kBoostSaved, &TangentBrowserView::HandleBoostSaved},
      {events::kBoostToggled, &TangentBrowserView::HandleBoostToggled},
      {events::kBoostDeleted, &TangentBrowserView::HandleBoostDeleted},
      {events::kNoteCreate, &TangentBrowserView::OnEventNoteCreate},
      {events::kNoteOpen, &TangentBrowserView::OnEventNoteOpen},
      {events::kNoteFocusRequested,
       &TangentBrowserView::OnEventNoteFocusRequested},
      {events::kNoteSave, &TangentBrowserView::OnEventNoteSave},
      {events::kNoteDelete, &TangentBrowserView::OnEventNoteDelete},
      {events::kAccountSignin, &TangentBrowserView::OnEventAccountSignin},
      {events::kAccountSettings, &TangentBrowserView::OnEventAccountSettings},
      {events::kHistoryOpened, &TangentBrowserView::OnEventHistoryOpened},
      {events::kHistoryClosed, &TangentBrowserView::OnEventHistoryClosed},
      {events::kHistoryQuery, &TangentBrowserView::OnEventHistoryQuery},
      {events::kHistoryOpen, &TangentBrowserView::OnEventHistoryOpen},
      {events::kHistoryDelete, &TangentBrowserView::OnEventHistoryDelete},
      {events::kDownloadsOpened, &TangentBrowserView::OnEventDownloadsOpened},
      {events::kDownloadsClosed, &TangentBrowserView::OnEventDownloadsClosed},
      {events::kDownloadsQuery, &TangentBrowserView::OnEventDownloadsQuery},
      {events::kDownloadsOpen, &TangentBrowserView::OnEventDownloadsOpen},
      {events::kDownloadsRemove, &TangentBrowserView::OnEventDownloadsRemove},
      {events::kPipToggle, &TangentBrowserView::OnEventPipToggle},
  }));

  auto it = handlers->find(*type);
  if (it == handlers->end()) {
    VLOG(1) << "TangentBrowserView: unhandled GPUI event: " << event_json;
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
  if (const std::string* tab_id = event.FindString("tab_id")) {
    HandleTabSelected(*tab_id);
  }
}

void TangentBrowserView::OnEventSpaceSelected(const base::DictValue& event) {
  if (const std::string* space_id = event.FindString("space_id")) {
    HandleSpaceSelected(*space_id);
  }
}

void TangentBrowserView::OnEventTabClosed(const base::DictValue& event) {
  if (const std::string* tab_id = event.FindString("tab_id")) {
    HandleTabClosed(*tab_id);
  }
}

void TangentBrowserView::OnEventTabArchived(const base::DictValue& event) {
  // {"type":"tab_archived","tab_id":"<uuid>"} — snapshot + close (recoverable).
  if (const std::string* tab_id = event.FindString("tab_id")) {
    HandleTabArchived(*tab_id);
  }
}

void TangentBrowserView::OnEventTabReopenArchived(
    const base::DictValue& event) {
  // {"type":"tab_reopen_archived","index":N} — re-open the Nth archived tab.
  if (std::optional<int> index = event.FindInt("index")) {
    if (*index >= 0) {
      HandleReopenArchived(static_cast<size_t>(*index));
    }
  }
}

void TangentBrowserView::OnEventTabBringBack(const base::DictValue& event) {
  if (const std::string* tab_id = event.FindString("tab_id")) {
    // Same move machinery: finds the tab in the window that took it and
    // moves it back here (which also clears the ghost via the model
    // observer).
    HandleTabSelected(*tab_id);
  }
}

void TangentBrowserView::OnEventSpaceCreateRequested(const base::DictValue&) {
  HandleCreateSpace();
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
  if (const std::string* tab_id = event.FindString("tab_id")) {
    HandleTabSaveRequested(*tab_id, event.FindInt("index"));
  }
}

void TangentBrowserView::OnEventSavedTabActivated(
    const base::DictValue& event) {
  const std::string* saved_id = event.FindString("saved_id");
  const std::string* url = event.FindString("url");
  if (saved_id) {
    HandleSavedTabActivated(*saved_id, url ? *url : std::string());
  }
}

void TangentBrowserView::OnEventSavedTabUnloaded(const base::DictValue& event) {
  if (const std::string* saved_id = event.FindString("saved_id")) {
    HandleSavedTabUnloaded(*saved_id);
  }
}

void TangentBrowserView::OnEventSavedTabRemoved(const base::DictValue& event) {
  if (const std::string* saved_id = event.FindString("saved_id")) {
    HandleSavedTabRemoved(*saved_id);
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
  if (!space_id) {
    return;
  }
  std::vector<std::string> color_strings;
  if (colors) {
    for (const base::Value& color : *colors) {
      if (color.is_string()) {
        color_strings.push_back(color.GetString());
      }
    }
  }
  SpaceRegistry::GetInstance()->SetSpaceTheme(
      *space_id, color_strings, grain.value_or(0.0), appearance.value_or(0));
  SyncSpacesToAllWindows();
}

void TangentBrowserView::OnEventSpaceRenamed(const base::DictValue& event) {
  const std::string* space_id = event.FindString("space_id");
  const std::string* name = event.FindString("name");
  if (space_id && name) {
    SpaceRegistry::GetInstance()->RenameSpace(*space_id, *name);
    SyncSpacesToAllWindows();
  }
}

void TangentBrowserView::OnEventTabRenameRequested(
    const base::DictValue& event) {
  // GPUI tab context-menu "Rename" click: open the inline editor seeded with
  // this tab's current effective title. Mirrors kSpaceMenuRename's focus
  // handoff. GPUI replies with {"type":"tab_renamed", tab_id, name} on commit
  // and {"type":"rename_ended"} on commit/cancel/blur (rename_ended is shared
  // with space rename).
  if (const std::string* tab_id = event.FindString("tab_id")) {
    if (SessionIdFromTabUuidString(*tab_id) != -1) {
      BeginTabRenameGpuiMac(gpui_handle_, *tab_id);
      GrabKeyboardForGpui();
    }
  }
}

void TangentBrowserView::OnEventTabRenamed(const base::DictValue& event) {
  // Commit: store the override keyed by session id (or erase it when the name
  // is empty, so clearing the field restores the real page title), then fan
  // the change out to every window showing this shared tab.
  const std::string* tab_id = event.FindString("tab_id");
  const std::string* name = event.FindString("name");
  if (tab_id && name) {
    int32_t session_id = SessionIdFromTabUuidString(*tab_id);
    if (session_id != -1) {
      if (name->empty()) {
        TabCustomTitles().erase(session_id);
      } else {
        TabCustomTitles()[session_id] = base::UTF8ToUTF16(*name);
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
    SpaceRegistry::GetInstance()->SetSpaceIcon(*space_id, *value);
    SyncSpacesToAllWindows();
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
  // Stream the active tab's composited frames into GPUI while the glass
  // panel is up: GPUI paints them under the panel so its backdrop blur
  // samples real page pixels (they are otherwise invisible to its
  // renderer — the web view composites behind the GPUI Metal layer).
  if (visible) {
    StartContentFrameCapture();
  } else {
    StopContentFrameCapture();
  }
#endif
}

void TangentBrowserView::OnEventNavigate(const base::DictValue& event) {
  const std::string* target = event.FindString("target");
  const std::string* input = event.FindString("input");
  if (target && input) {
    HandleNavigate(*target, *input);
  }
}

// The nav-action family (back/forward/reload/stop/zoom-reset) acts on the
// EFFECTIVE active tab: while a cross-profile transplant is displayed, the
// chrome::*(browser()) helpers would resolve browser()'s OWN active tab — a
// home-profile tab the user is not looking at — leaving the GPUI reload/nav
// buttons dead on foreign spaces (the sync side already read the effective
// contents; the ACTIONS did not). Same-profile spaces keep the stock helpers
// (they carry extras like DevTools reload interception).

void TangentBrowserView::OnEventNavBack(const base::DictValue&) {
  if (transplant_controller_ && transplant_controller_->has_transplant()) {
    content::WebContents* contents = EffectiveActiveWebContents();
    if (contents && contents->GetController().CanGoBack()) {
      contents->GetController().GoBack();
      SyncTabsToGpui();
    }
    return;
  }
  if (chrome::CanGoBack(browser())) {
    chrome::GoBack(browser(), WindowOpenDisposition::CURRENT_TAB);
  }
}

void TangentBrowserView::OnEventNavForward(const base::DictValue&) {
  if (transplant_controller_ && transplant_controller_->has_transplant()) {
    content::WebContents* contents = EffectiveActiveWebContents();
    if (contents && contents->GetController().CanGoForward()) {
      contents->GetController().GoForward();
      SyncTabsToGpui();
    }
    return;
  }
  if (chrome::CanGoForward(browser())) {
    chrome::GoForward(browser(), WindowOpenDisposition::CURRENT_TAB);
  }
}

void TangentBrowserView::OnEventNavReload(const base::DictValue&) {
  content::WebContents* active = EffectiveActiveWebContents();
  if (transplant_controller_ && transplant_controller_->has_transplant()) {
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
    return;
  }
  if (active && active->IsLoading()) {
    chrome::Stop(browser());
  } else {
    chrome::Reload(browser(), WindowOpenDisposition::CURRENT_TAB);
  }
}

void TangentBrowserView::OnEventZoomReset(const base::DictValue&) {
  // Click on the GPUI per-site zoom indicator resets the active tab to 100%
  // (Cmd+0 equivalent). Chromium persists the reset per-host via HostZoomMap.
  if (transplant_controller_ && transplant_controller_->has_transplant()) {
    if (content::WebContents* contents = EffectiveActiveWebContents()) {
      zoom::PageZoom::Zoom(contents, content::PAGE_ZOOM_RESET);
    }
    return;
  }
  chrome::Zoom(browser(), content::PAGE_ZOOM_RESET);
}

void TangentBrowserView::OnEventReaderToggle(const base::DictValue&) {
  HandleReaderToggle();
}

void TangentBrowserView::HandleReaderToggle() {
  // Reader mode: distill the active tab into the chrome-distiller:// reading
  // view, or exit back to the article. Operates on the EFFECTIVE active
  // contents so a transplanted cross-profile tab toggles correctly (mirror
  // nav_back/nav_forward, but those key off browser(); reader must not).
  content::WebContents* wc = EffectiveActiveWebContents();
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
  const std::string* tab_id = event.FindString("tab_id");
  std::optional<int> to_index = event.FindInt("to_index");
  if (tab_id && to_index) {
    HandleTabReordered(*tab_id, *to_index);
  }
}

void TangentBrowserView::OnEventTabPinToggled(const base::DictValue& event) {
  if (const std::string* tab_id = event.FindString("tab_id")) {
    HandleTabPinToggled(*tab_id);
  }
}

void TangentBrowserView::OnEventTabContextRequested(
    const base::DictValue& event) {
  if (const std::string* tab_id = event.FindString("tab_id")) {
    // Deferred: native menus pump a nested run loop (see
    // OnEventSpaceMenuRequested).
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&TangentBrowserView::ShowTabContextMenu,
                                  weak_factory_.GetWeakPtr(), *tab_id,
                                  event.FindBool("favorite").value_or(false)));
  }
}

void TangentBrowserView::OnEventTabMuteToggled(const base::DictValue& event) {
  if (const std::string* tab_id = event.FindString("tab_id")) {
    HandleTabMuteToggled(*tab_id);
  }
}

void TangentBrowserView::OnEventSplitCreate(const base::DictValue& event) {
  // Split the ACTIVE tab with `other` (a tab uuid the sidebar already uses).
  if (const std::string* other = event.FindString("other")) {
    HandleSplitCreate(*other);
  }
}

void TangentBrowserView::OnEventSplitClose(const base::DictValue&) {
  HandleSplitClose();
}

void TangentBrowserView::OnEventGeneralCommand(const base::DictValue& event) {
  if (const std::string* command = event.FindString("command")) {
    if (*command == "copy_url") {
      chrome::ExecuteCommand(browser(), IDC_COPY_URL);
    } else if (*command == "find") {
      chrome::ExecuteCommand(browser(), IDC_FIND);
    } else if (*command == "print") {
      chrome::ExecuteCommand(browser(), IDC_PRINT);
    }
  }
}

void TangentBrowserView::OnEventExtensionsManage(const base::DictValue&) {
  HandleNavigate("new_tab", "chrome://extensions");
}

void TangentBrowserView::OnEventSiteSettingsRequested(const base::DictValue&) {
  HandleSiteSettingsRequested();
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

void TangentBrowserView::HandleBoostEditorRequested(const base::DictValue&) {
  // GPUI 'Boost this site': open the CSS editor seeded with the active
  // origin's current boost (empty css / enabled=true when none exists).
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    return;
  }
  content::WebContents* wc = EffectiveActiveWebContents();
  if (!wc) {
    return;
  }
  std::string origin =
      url::Origin::Create(wc->GetLastCommittedURL()).Serialize();
  if (origin.empty() || origin == "null") {
    return;
  }
  std::string css;
  bool enabled = true;
  if (const Boost* boost = BoostRegistry::GetInstance()->FindByOrigin(origin)) {
    css = boost->css;
    enabled = boost->enabled;
  }
  OpenBoostEditorGpuiMac(gpui_handle_, origin, css, enabled);
  // Route keys + intercept island mouse to GPUI so the CSS field is typable
  // and the panel's buttons are clickable (mirrors palette_opened; GPUI emits
  // rename_ended on close to release).
  GrabKeyboardForGpui();
#endif
}

void TangentBrowserView::HandleBoostSaved(const base::DictValue& event) {
  // {"type":"boost_saved","origin":..,"css":..,"enabled":..} — persist and
  // re-inject the active tab so the edit shows without a reload. (Phase 1 is
  // CSS-only; js is left empty.)
  const std::string* origin = event.FindString("origin");
  const std::string* css = event.FindString("css");
  std::optional<bool> enabled = event.FindBool("enabled");
  if (!origin) {
    return;
  }
  BoostRegistry::GetInstance()->SetBoost(*origin, css ? *css : std::string(),
                                         std::string(), enabled.value_or(true));
  if (content::WebContents* wc = EffectiveActiveWebContents()) {
    if (BoostTabHelper* helper = BoostTabHelper::FromWebContents(wc)) {
      helper->ReinjectActive();
    } else {
      wc->GetController().Reload(content::ReloadType::NORMAL,
                                 /*check_for_repost=*/false);
    }
  }
  PushBoostsToGpui();
}

void TangentBrowserView::HandleBoostToggled(const base::DictValue& event) {
  // {"type":"boost_toggled","origin":..,"enabled":..} — flip enabled. Enabling
  // re-injects live; disabling reloads (the injected <style> persists in the
  // DOM until the document is torn down).
  const std::string* origin = event.FindString("origin");
  std::optional<bool> enabled = event.FindBool("enabled");
  if (!origin || !enabled) {
    return;
  }
  BoostRegistry::GetInstance()->SetEnabled(*origin, *enabled);
  if (content::WebContents* wc = EffectiveActiveWebContents()) {
    BoostTabHelper* helper =
        *enabled ? BoostTabHelper::FromWebContents(wc) : nullptr;
    if (helper) {
      helper->ReinjectActive();
    } else {
      wc->GetController().Reload(content::ReloadType::NORMAL,
                                 /*check_for_repost=*/false);
    }
  }
}

void TangentBrowserView::HandleBoostDeleted(const base::DictValue& event) {
  // {"type":"boost_deleted","origin":..} — drop the boost entirely (Boosts
  // library "remove"). Reload the active tab when its origin matches so the
  // injected <style> is gone without a manual refresh, then re-push the list.
  const std::string* origin = event.FindString("origin");
  if (!origin) {
    return;
  }
  BoostRegistry::GetInstance()->RemoveBoost(*origin);
  if (content::WebContents* wc = EffectiveActiveWebContents()) {
    if (url::Origin::Create(wc->GetLastCommittedURL()).Serialize() == *origin) {
      wc->GetController().Reload(content::ReloadType::NORMAL,
                                 /*check_for_repost=*/false);
    }
  }
  PushBoostsToGpui();
}

void TangentBrowserView::OnEventNoteCreate(const base::DictValue&) {
  // Fresh empty note in the active space; SyncNotesToGpui + open the new note.
  HandleNoteCreate();
}

void TangentBrowserView::OnEventNoteOpen(const base::DictValue&) {
  // Notification only.
}

void TangentBrowserView::OnEventNoteFocusRequested(const base::DictValue&) {
  // GPUI opened a note panel locally (row click) and needs keys + island
  // mouse routed to it — the boost/create key-grab, without opening a panel.
#if BUILDFLAG(IS_MAC)
  if (gpui_handle_) {
    GrabKeyboardForGpui();
  }
#endif
}

void TangentBrowserView::OnEventNoteSave(const base::DictValue& event) {
  const std::string* id = event.FindString("id");
  const std::string* title = event.FindString("title");
  const std::string* body = event.FindString("body");
  if (id) {
    HandleNoteSave(*id, title ? *title : std::string(),
                   body ? *body : std::string());
  }
}

void TangentBrowserView::OnEventNoteDelete(const base::DictValue& event) {
  if (const std::string* id = event.FindString("id")) {
    HandleNoteDelete(*id);
  }
}

void TangentBrowserView::OnEventAccountSignin(const base::DictValue&) {
  // Signed-out chip click, or the "sync paused — sign in again" row: open a
  // real Chrome sign-in / re-auth surface for this window's profile. The
  // eventual account push flips the chip (no optimistic state here).
  if (account_controller_) {
    account_controller_->HandleAccountSignin();
  }
}

void TangentBrowserView::OnEventAccountSettings(const base::DictValue&) {
  // "Account settings" row / sync-error row: open chrome://settings/people in
  // a new tab of this window's profile.
  if (account_controller_) {
    account_controller_->HandleAccountSettings();
  }
}

void TangentBrowserView::OnEventHistoryOpened(const base::DictValue&) {
  // History browse panel opened: grab keys + island mouse (mirror
  // note_focus_requested), then run the initial empty-query fetch.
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
  // active web contents, never a note.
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
  // history_opened / note_focus_requested), then push the full list.
#if BUILDFLAG(IS_MAC)
  if (gpui_handle_) {
    GrabKeyboardForGpui();
  }
#endif
  if (downloads_controller_) {
    downloads_controller_->HandleDownloadsQuery(std::string());
  }
  // The library surface also hosts the Boosts panel; push its list on open.
  PushBoostsToGpui();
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

void TangentBrowserView::OnEventPipToggle(const base::DictValue&) {
  // Palette "Picture in Picture": pop the active tab's playing video into
  // the native PiP window, or dismiss an open one. MediaSession's manual
  // enter path needs no JS gesture (the media-controls button's own route,
  // media_session_impl.cc:1299) and works with the native chrome
  // suppressed — VideoOverlayWindowViews is its own top-level Widget.
  HandlePipToggle();
}

void TangentBrowserView::SelectVisibleTabAtIndex(int visible_index) {
  // Resolve through the registry's order, which IS what GPUI renders: it does
  // `tabs.iter().partition(|t| t.is_pinned)` to fill the favorites grid before
  // the regular list. Partition the registry entries the same way so Cmd+N hits
  // the Nth tab the user actually sees, not the Nth entry of any raw model.
  // Reconcile first so newly opened/closed tabs are accounted for.
  SpaceTabRegistry* registry =
      SpaceTabRegistry::ForSpace(ActiveSpaceIdString());
  SpaceTabRegistry::ReconcileProfile(ActiveSpaceProfile());
  std::vector<int32_t> pinned;
  std::vector<int32_t> regular;
  for (const SpaceTabEntry& entry : registry->entries()) {
    // Saved-tab placeholders render as loaded saved rows, not in the Today
    // list — exclude them from the Cmd+1..9 order. (No entry carries a
    // saved_guid this lane, but keep the partition honest.)
    if (entry.saved_guid.is_valid()) {
      continue;
    }
    if (entry.pinned) {
      pinned.push_back(entry.session_id);
    } else {
      regular.push_back(entry.session_id);
    }
  }
  size_t total = pinned.size() + regular.size();
  if (total == 0) {
    return;
  }
  size_t index =
      visible_index < 0 ? total - 1 : static_cast<size_t>(visible_index);
  if (index >= total) {
    return;
  }
  int32_t session_id =
      index < pinned.size() ? pinned[index] : regular[index - pinned.size()];
  HandleTabSelected(TabUuidStringFromSessionId(session_id));
}

void TangentBrowserView::HandleTabSelected(const std::string& tab_id) {
  int32_t session_id = SessionIdFromTabUuidString(tab_id);
  if (session_id < 0 || browser()->IsDeleteScheduled() ||
      browser()->IsAttemptingToCloseBrowser()) {
    return;
  }

  // Once this viewport is presenter-backed, selection is a logical-space
  // operation for every profile (including the viewport Browser's own
  // profile). Activate the requested live tab at its current owner so the
  // ordered resolver carries that preference, then remount atomically. This
  // handles tabs in parking, this presenter, or another visible donor without
  // a case-by-case MoveTabsToExistingWindow path.
  const DisplayContext display =
      DisplayContextRegistry::GetInstance()->ForViewport(browser());
  if (display.owner_browser &&
      GetInternalBrowserRole(display.owner_browser->session_id().id()) ==
          InternalBrowserRole::kPresenter) {
    Profile* profile = ActiveSpaceProfile();
    LiveTabLoc live = FindLiveTab(profile, session_id);
    if (!live.model || !live.browser || live.index < 0) {
      return;
    }
    live.model->ActivateTabAt(live.index);
    MountDisplayedSpace(profile, ActiveSpaceIdString(), session_id);
    return;
  }

  // Foreign space shown (cross-profile transplant): normally the selected tab
  // lives in the foreign profile's hidden home browser, so activate it in that
  // model and transplant its native view here. If a previous explicit handoff
  // moved it into a visible native-profile window, move it back to the hidden
  // home first. Tab ORDER remains owned by the registry either way.
  Profile* space_profile = ActiveSpaceProfile();
  if (space_profile != browser()->profile()) {
    std::array<uint8_t, 16> space_bytes{};
    if (std::optional<Space> space =
            SpaceRegistry::GetInstance()->FindSpace(ActiveSpaceIdString())) {
      space_bytes = space->id;
    }
    LiveTabLoc live = FindLiveTab(space_profile, session_id);
    if (!live.model || !live.browser) {
      return;
    }
    auto* owner = views::AsViewClass<TangentBrowserView>(
        BrowserView::GetBrowserViewForBrowser(live.browser));
    if (!owner || live.browser->IsAttemptingToCloseBrowser()) {
      return;
    }
    content::WebContents* contents = live.model->GetWebContentsAt(live.index);
    if (!contents) {
      return;
    }
    if (owner->is_headless_home_browser()) {
      // A second external-profile window may currently host this same native
      // view. Release that presentation before attaching it here; this is the
      // back-half of a "move here" round trip.
      DetachOtherTransplantForHandoff(contents);
      live.model->ActivateTabAt(live.index);
      if (transplant_controller_) {
        transplant_controller_->Attach(contents, live.browser, space_bytes);
      }
      SyncSpacesToGpui();
      SyncTabsToGpui();
      return;
    }

    // Explicit "move here" is different from a passive space switch: the tab
    // is visible in a native window of its profile, so first move its TabModel
    // into that profile's tagged headless home, then transplant it here. This
    // makes the action reversible; the old rule simply refused the return
    // trip when the tab no longer lived in the headless home.
    std::optional<Space> selected_space =
        SpaceRegistry::GetInstance()->FindSpace(ActiveSpaceIdString());
    if (!selected_space || !transplant_controller_) {
      return;
    }
    const std::string expected_space_id = ActiveSpaceIdString();
    transplant_controller_->EnsureHiddenBrowser(
        selected_space->profile_key,
        base::BindOnce(
            [](base::WeakPtr<TangentBrowserView> self,
               std::string expected_space_id, int32_t session_id,
               std::array<uint8_t, 16> space_bytes, Browser* home) {
              if (!self || expected_space_id != self->ActiveSpaceIdString() ||
                  !self->transplant_controller_ || !home ||
                  home->IsDeleteScheduled() ||
                  home->IsAttemptingToCloseBrowser()) {
                return;
              }
              auto* home_view = views::AsViewClass<TangentBrowserView>(
                  BrowserView::GetBrowserViewForBrowser(home));
              if (!home_view || !home_view->is_headless_home_browser()) {
                return;
              }
              // Popups/window.open from the returned transplant must continue
              // to reconcile into the external space the user brought it back
              // to, not whichever space this reusable home last represented.
              home_view->AdoptDisplayedSpace(expected_space_id);
              LiveTabLoc current = FindLiveTab(home->profile(), session_id);
              if (!current.model || !current.browser || current.index < 0 ||
                  current.browser->IsDeleteScheduled() ||
                  current.browser->IsAttemptingToCloseBrowser()) {
                return;
              }
              content::WebContents* contents =
                  current.model->GetWebContentsAt(current.index);
              if (!contents || contents->IsBeingDestroyed()) {
                return;
              }

              self->DetachOtherTransplantForHandoff(contents);
              if (current.browser != home) {
                auto* donor = views::AsViewClass<TangentBrowserView>(
                    BrowserView::GetBrowserViewForBrowser(current.browser));
                if (!donor) {
                  return;
                }
                if (current.index == current.model->active_index()) {
                  donor->EnterGhostMode(
                      TabUuidStringFromSessionId(session_id),
                      base::UTF16ToUTF8(contents->GetTitle()));
                }
                base::AutoReset<bool> handoff_guard(
                    &donor->tab_handoff_in_progress_, true);
                chrome::MoveTabsToExistingWindow(current.browser, home,
                                                 {current.index});
              }

              TabStripModel* home_model = home->tab_strip_model();
              const int home_index =
                  home_model->GetIndexOfWebContents(contents);
              if (home_index == TabStripModel::kNoTab) {
                return;
              }
              home_model->ActivateTabAt(home_index);
              self->transplant_controller_->Attach(contents, home, space_bytes);
              self->UpdateSpaceEmptyState();
              self->SyncSpacesToGpui();
              self->SyncTabsToGpui();
              self->RebindExtensionActionsToDisplayedProfile();
            },
            weak_factory_.GetWeakPtr(), expected_space_id, session_id,
            space_bytes));
    return;
  }

  TabStripModel* own_model = browser()->tab_strip_model();
  for (int i = 0; i < own_model->count(); i++) {
    content::WebContents* contents = own_model->GetWebContentsAt(i);
    if (contents &&
        sessions::SessionTabHelper::IdForTab(contents).id() == session_id) {
      DetachOtherTransplantForHandoff(contents);
      own_model->ActivateTabAt(i);
      return;
    }
  }

  for (BrowserWindowInterface* other : GetAllBrowserWindowInterfaces()) {
    if (other->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        other->IsDeleteScheduled() ||
        other->GetProfile() != browser()->profile() ||
        other->GetBrowserForMigrationOnly() == browser()) {
      continue;
    }
    Browser* donor_browser = other->GetBrowserForMigrationOnly();
    if (!donor_browser || donor_browser->IsAttemptingToCloseBrowser()) {
      continue;
    }
    TabStripModel* other_model = other->GetTabStripModel();
    for (int i = 0; i < other_model->count(); i++) {
      content::WebContents* contents = other_model->GetWebContentsAt(i);
      if (!contents ||
          sessions::SessionTabHelper::IdForTab(contents).id() != session_id) {
        continue;
      }
      // Taking the donor's ACTIVE tab: the donor stays open as a ghost viewport
      // ("open in another window" + bring-back) rather than auto-activating a
      // random neighbor. Last-tab is a subset of active-tab, so the empty-donor
      // ghost is preserved. The tab keeps its session id across Detach/Append,
      // so its registry slot never moves — order is owned by the registry, not
      // by which window hosts the tab.
      if (i == other_model->active_index()) {
        BrowserView* donor_view =
            BrowserView::GetBrowserViewForBrowser(donor_browser);
        if (auto* donor = views::AsViewClass<TangentBrowserView>(donor_view)) {
          donor->EnterGhostMode(tab_id,
                                base::UTF16ToUTF8(contents->GetTitle()));
        }
      }
      // If the donor is a headless profile home, this WebContents can still be
      // presented by another visible window. NativeViewHost ownership must be
      // released before its TabModel changes Browser ownership.
      DetachOtherTransplantForHandoff(contents);
      auto* donor = views::AsViewClass<TangentBrowserView>(
          BrowserView::GetBrowserViewForBrowser(donor_browser));
      if (!donor) {
        return;
      }
      // Use Chromium's complete existing-window transfer (split/group/pinned
      // metadata included), with a structural keep-open spanning the exact
      // detach/insert interval. This prevents the donor from becoming
      // pending-delete during observer fan-out and then being reused on a
      // rapid return move.
      base::AutoReset<bool> handoff_guard(&donor->tab_handoff_in_progress_,
                                          true);
      chrome::MoveTabsToExistingWindow(donor_browser, browser(), {i});
      return;
    }
  }
}

void TangentBrowserView::DetachOtherTransplantForHandoff(
    content::WebContents* contents) {
  if (!contents) {
    return;
  }
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->IsDeleteScheduled()) {
      continue;
    }
    Browser* candidate_browser = window->GetBrowserForMigrationOnly();
    if (!candidate_browser || candidate_browser->IsAttemptingToCloseBrowser()) {
      continue;
    }
    auto* candidate = views::AsViewClass<TangentBrowserView>(
        BrowserView::GetBrowserViewForBrowser(candidate_browser));
    if (!candidate || candidate == this || !candidate->transplant_controller_ ||
        candidate->transplant_controller_->transplanted_contents() !=
            contents) {
      continue;
    }
    candidate->transplant_controller_->Detach();
    candidate->OnTransplantLost();
    return;
  }
}

void TangentBrowserView::HandleNavigate(const std::string& target,
                                        const std::string& input) {
  // Classify like the omnibox: URLs navigate, everything else searches with
  // the default engine.
  GURL url = TangentNavigationUrl(input);
  if (!url.is_valid()) {
    if (AutocompleteClassifier* classifier =
            AutocompleteClassifierFactory::GetForProfile(
                ActiveSpaceProfile())) {
      AutocompleteMatch match;
      classifier->Classify(base::UTF8ToUTF16(input), /*prefer_keyword=*/false,
                           /*allow_exact_keyword_match=*/false,
                           metrics::OmniboxEventProto::OTHER, &match, nullptr);
      url = match.destination_url;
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
  const bool has_transplant =
      transplant_controller_ && transplant_controller_->has_transplant();

  // A FOREIGN space is displayed with NO live transplant (its Landing — the
  // empty state — or the gap before an attach): the navigate must land in
  // the SPACE's profile, not this window's. Opening in the host profile here
  // was the "palette searches from space N land in space 1" bug — the tab
  // materialized in the host strip and Reconcile filed it into a host-
  // profile space. Route through the space profile's headless home instead:
  // ensure/create is async-tolerant (may load the profile from disk), and
  // the callback carries the rule-11 stale-guard — a navigate for a space
  // this window no longer displays must no-op. Any `target` takes this path:
  // with no transplant there is no foreign "current tab" to load into, so a
  // new tab in the foreign home is the only correct materialization.
  std::optional<Space> space =
      SpaceRegistry::GetInstance()->FindSpace(ActiveSpaceIdString());
  if (!has_transplant && space &&
      space->profile_key !=
          browser()->profile()->GetBaseName().AsUTF8Unsafe() &&
      transplant_controller_) {
    std::array<uint8_t, 16> space_bytes = space->id;
    transplant_controller_->EnsureHiddenBrowser(
        space->profile_key,
        base::BindOnce(
            [](base::WeakPtr<TangentBrowserView> self,
               std::array<uint8_t, 16> space_bytes, GURL url, Browser* home) {
              if (!self || !self->transplant_controller_ || !home) {
                return;
              }
              const std::string space_id =
                  SpaceRegistry::IdToString(space_bytes);
              // Stale-switch guard (rule 11): the user may have switched
              // away while the profile loaded.
              if (space_id != self->ActiveSpaceIdString()) {
                return;
              }
              // The home adopts the displayed space FIRST so the reconcile
              // files the new tab into the space shown here — the exact
              // attribution the wrong-profile bug broke.
              if (auto* home_view = views::AsViewClass<TangentBrowserView>(
                      BrowserView::GetBrowserViewForBrowser(home))) {
                home_view->AdoptDisplayedSpace(space_id);
              }
              chrome::AddTabAt(home, url, /*index=*/-1, /*foreground=*/true);
              SpaceTabRegistry::ReconcileProfile(home->profile());
              if (content::WebContents* contents =
                      home->tab_strip_model()->GetActiveWebContents()) {
                self->MountDisplayedSpace(
                    home->profile(), space_id,
                    sessions::SessionTabHelper::IdForTab(contents).id());
              }
              self->UpdateSpaceEmptyState();
              self->SyncSpacesToGpui();
              self->SyncTabsToGpui();
              self->RebindExtensionActionsToDisplayedProfile();
            },
            weak_factory_.GetWeakPtr(), space_bytes, url));
    return;
  }

  if (target == "new_tab") {
    if (has_transplant) {
      // A foreign space is shown: open the new tab in its home (foreign-
      // profile) Browser and re-transplant it, so the URL lands in the correct
      // profile rather than this window's.
      transplant_controller_->OpenInNewTab(url);
      SyncTabsToGpui();
      return;
    }
    const DisplayContext display =
        DisplayContextRegistry::GetInstance()->ForViewport(browser());
    Browser* owner =
        display.owner_browser ? display.owner_browser.get() : browser();
    chrome::AddTabAt(owner, url, /*index=*/-1, /*foreground=*/true);
    return;
  }

  if (has_transplant) {
    // Current-tab navigation targets the transplanted foreign contents.
    transplant_controller_->LoadInCurrent(url);
    SyncTabsToGpui();
    return;
  }
  const DisplayContext display =
      DisplayContextRegistry::GetInstance()->ForViewport(browser());
  Browser* owner =
      display.owner_browser ? display.owner_browser.get() : browser();
  if (owner->tab_strip_model()->GetActiveWebContents()) {
    owner->OpenGURL(url, WindowOpenDisposition::CURRENT_TAB);
  } else {
    chrome::AddTabAt(owner, url, /*index=*/-1, /*foreground=*/true);
  }
}

void TangentBrowserView::EnterGhostMode(const std::string& tab_uuid,
                                        const std::string& title) {
#if BUILDFLAG(IS_MAC)
  // Without a live GPUI bridge there is no ghost UI and no bring-back button;
  // keeping the empty window open would strand an invisible zombie that
  // ShouldKeepEmptyWindowOpen never lets close. Let the donor close normally.
  if (!gpui_handle_) {
    return;
  }
  ghost_active_ = true;
  WindowSetGhostGpuiMac(gpui_handle_, tab_uuid, title);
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

gfx::Rect TangentBrowserView::GetFindBarBoundingBox() const {
  // gpui_content_bounds_ is in this view's local coordinates (it is used
  // verbatim as the contents_container bounds); FindBarOwner expects the box in
  // the owner widget's coordinates, so convert. If GPUI has not reported bounds
  // yet, fall back to the base implementation.
  if (gpui_content_bounds_.IsEmpty()) {
    return BrowserView::GetFindBarBoundingBox();
  }
  gfx::Rect box = gpui_content_bounds_;
  // Float the pill slightly inside the island's rounded top-right corner rather
  // than flush against the edge.
  constexpr int kFindBarTopInset = 8;
  constexpr int kFindBarRightInset = 12;
  box.Inset(gfx::Insets::TLBR(kFindBarTopInset, 0, 0, kFindBarRightInset));
  return ConvertRectToWidget(box);
}

void TangentBrowserView::OnTabChangedAt(tabs::TabInterface* tab,
                                        int index,
                                        TabChangeType change_type) {
  BrowserView::OnTabChangedAt(tab, index, change_type);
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

void TangentBrowserView::HandleTabClosed(const std::string& tab_id) {
  int32_t session_id = SessionIdFromTabUuidString(tab_id);
  if (session_id < 0) {
    return;
  }
  // Close through the OWNING model: the foreign profile's hidden home browser
  // when a cross-profile space is shown, else this window's own profile.
  Profile* space_profile = ActiveSpaceProfile();
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->GetProfile() != space_profile) {
      continue;
    }
    TabStripModel* model = window->GetTabStripModel();
    for (int i = 0; i < model->count(); i++) {
      content::WebContents* contents = model->GetWebContentsAt(i);
      if (!contents ||
          sessions::SessionTabHelper::IdForTab(contents).id() != session_id) {
        continue;
      }
      // Closing the currently transplanted tab: detach its NSView back to its
      // home window BEFORE destroying it, so the transplant host never dangles.
      // Then re-transplant the home's newly-activated tab (or leave detached
      // when the space empties).
      Browser* home = window->GetBrowserForMigrationOnly();
      bool closing_transplant =
          transplant_controller_ &&
          transplant_controller_->transplanted_contents() == contents;
      std::array<uint8_t, 16> space_bytes{};
      if (closing_transplant) {
        space_bytes = transplant_controller_->space_id();
        transplant_controller_->Detach();
      }
      model->CloseWebContentsAt(i,
                                TabCloseTypes::CLOSE_USER_GESTURE |
                                    TabCloseTypes::CLOSE_CREATE_HISTORICAL_TAB);
      if (closing_transplant) {
        if (content::WebContents* next = model->GetActiveWebContents();
            next && transplant_controller_) {
          transplant_controller_->Attach(next, home, space_bytes);
        }
        SyncSpacesToGpui();
        SyncTabsToGpui();
      }
      return;
    }
  }
}

void TangentBrowserView::HandleTabArchived(const std::string& tab_id) {
  int32_t session_id = SessionIdFromTabUuidString(tab_id);
  if (session_id < 0) {
    return;
  }
  Profile* space_profile = ActiveSpaceProfile();
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->GetProfile() != space_profile) {
      continue;
    }
    TabStripModel* model = window->GetTabStripModel();
    for (int i = 0; i < model->count(); i++) {
      content::WebContents* contents = model->GetWebContentsAt(i);
      if (!contents ||
          sessions::SessionTabHelper::IdForTab(contents).id() != session_id) {
        continue;
      }
      ArchivedTab archived;
      archived.url = contents->GetVisibleURL().spec();
      archived.title = base::UTF16ToUTF8(contents->GetTitle());
      if (archived.title.empty() || archived.title == "about:blank") {
        std::string host(contents->GetVisibleURL().host());
        archived.title = host.empty() ? "Untitled" : host;
      }
      if (content::NavigationEntry* entry =
              contents->GetController().GetVisibleEntry()) {
        const content::FaviconStatus& favicon = entry->GetFavicon();
        if (favicon.valid && !favicon.image.IsEmpty()) {
          scoped_refptr<base::RefCountedMemory> png =
              favicon.image.As1xPNGBytes();
          if (png && png->size() > 0) {
            archived.favicon_png =
                std::vector<uint8_t>(png->begin(), png->end());
          }
        }
      }
      SpaceTabRegistry::ForSpace(ActiveSpaceIdString())
          ->Archive(std::move(archived));

      // Close through the owning model, transplant-aware (mirrors
      // HandleTabClosed).
      Browser* home = window->GetBrowserForMigrationOnly();
      bool closing_transplant =
          transplant_controller_ &&
          transplant_controller_->transplanted_contents() == contents;
      std::array<uint8_t, 16> space_bytes{};
      if (closing_transplant) {
        space_bytes = transplant_controller_->space_id();
        transplant_controller_->Detach();
      }
      model->CloseWebContentsAt(i,
                                TabCloseTypes::CLOSE_USER_GESTURE |
                                    TabCloseTypes::CLOSE_CREATE_HISTORICAL_TAB);
      if (closing_transplant) {
        if (content::WebContents* next = model->GetActiveWebContents();
            next && transplant_controller_) {
          transplant_controller_->Attach(next, home, space_bytes);
        }
        SyncSpacesToGpui();
      }
      SyncTabsToAllWindows();
      SyncArchivedTabsToGpui();
      return;
    }
  }
}

void TangentBrowserView::HandleReopenArchived(size_t index) {
  SpaceTabRegistry* registry =
      SpaceTabRegistry::ForSpace(ActiveSpaceIdString());
  if (index >= registry->archived().size()) {
    return;
  }
  GURL url(registry->archived()[index].url);
  registry->RemoveArchived(index);
  if (url.is_valid()) {
    // Reopen into the active space's window (same-profile: browser() is that
    // profile; cross-profile reopen is a Phase-2 edge case). ReconcileProfile
    // adopts the new tab into the active space (no saved_guid => plain Today).
    chrome::AddTabAt(browser(), url, /*index=*/-1, /*foreground=*/true);
    SpaceTabRegistry::ReconcileProfile(ActiveSpaceProfile());
  }
  SyncTabsToAllWindows();
  SyncArchivedTabsToGpui();
}

void TangentBrowserView::SyncArchivedTabsToGpui() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    return;
  }
  SpaceTabRegistry* registry =
      SpaceTabRegistry::ForSpace(ActiveSpaceIdString());
  std::vector<GpuiArchivedTabInfo> archived;
  for (const ArchivedTab& tab : registry->archived()) {
    GpuiArchivedTabInfo info;
    info.title = tab.title;
    info.url = tab.url;
    info.favicon_png = tab.favicon_png;
    archived.push_back(std::move(info));
  }
  SetArchivedTabsGpuiMac(gpui_handle_, archived);
#endif
}

void TangentBrowserView::HandleTabPinToggled(const std::string& tab_id) {
  int32_t session_id = SessionIdFromTabUuidString(tab_id);
  if (session_id < 0) {
    return;
  }
  // Toggle Chrome's pin state on whichever window of the ACTIVE SPACE's profile
  // owns the tab (the foreign hidden home browser when a cross-profile space is
  // shown). SetTabPinned moves the tab into the pinned run at the strip front;
  // the resulting OnTabPinnedStateChanged (and, when it moves,
  // OnTabStripModelChanged) re-syncs GPUI, which flips the tab between the
  // regular list and the favicon grid.
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->GetProfile() != ActiveSpaceProfile()) {
      continue;
    }
    TabStripModel* model = window->GetTabStripModel();
    for (int i = 0; i < model->count(); i++) {
      content::WebContents* contents = model->GetWebContentsAt(i);
      if (contents &&
          sessions::SessionTabHelper::IdForTab(contents).id() == session_id) {
        bool now_pinned = !model->IsTabPinned(i);
        model->SetTabPinned(i, now_pinned);
        // Mirror into the registry immediately. Reconcile also refreshes pin
        // flags, but keeping the source of truth in step avoids a transient
        // where the pushed partition disagrees with the model.
        SpaceTabRegistry::ForSpace(ActiveSpaceIdString())
            ->SetPinned(session_id, now_pinned);
        return;
      }
    }
  }
}

void TangentBrowserView::HandleTabMuteToggled(const std::string& tab_id) {
  int32_t session_id = SessionIdFromTabUuidString(tab_id);
  if (session_id < 0) {
    return;
  }
  // Same shared-pool walk as HandleTabPinToggled: mute/unmute whichever window
  // of the ACTIVE SPACE's profile owns the tab (the foreign hidden home browser
  // when a cross-profile space is shown), then re-sync so the icon flips
  // immediately (SetAudioMuted also fires INVALIDATE_TYPE_AUDIO, but syncing
  // here avoids waiting on the async ScheduleUIUpdate coalescer).
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->GetProfile() != ActiveSpaceProfile()) {
      continue;
    }
    TabStripModel* model = window->GetTabStripModel();
    for (int i = 0; i < model->count(); i++) {
      content::WebContents* contents = model->GetWebContentsAt(i);
      if (contents &&
          sessions::SessionTabHelper::IdForTab(contents).id() == session_id) {
        contents->SetAudioMuted(!contents->IsAudioMuted());
        SyncTabsToAllWindows();
        return;
      }
    }
  }
}

void TangentBrowserView::HandleTabReordered(const std::string& tab_id,
                                            int to_index) {
  int32_t session_id = SessionIdFromTabUuidString(tab_id);
  if (session_id < 0 || to_index < 0) {
    return;
  }
  // ORDER lives ONLY in the registry now. `to_index` is the tab's final index
  // in the flat list pushed to GPUI (== registry order; GPUI re-partitions
  // pinned-first for display but emits union/flat indices). Reposition the
  // entry and re-push; NO TabStripModel move happens, so cross-window ownership
  // and per-model order stay irrelevant to what the user sees.
  SpaceTabRegistry::ForSpace(ActiveSpaceIdString())
      ->MoveToIndex(session_id, static_cast<size_t>(to_index));
  SyncTabsToAllWindows();
}

void TangentBrowserView::HandleSplitCreate(const std::string& other_tab_id) {
  int32_t other_session = SessionIdFromTabUuidString(other_tab_id);
  if (other_session < 0) {
    return;
  }
  Browser* owner = EffectiveCommandBrowser();
  if (!owner || owner->profile() != ActiveSpaceProfile()) {
    return;
  }
  TabStripModel* own_model = owner->tab_strip_model();
  content::WebContents* active = own_model->GetActiveWebContents();
  if (!active) {
    return;
  }
  int32_t active_session = sessions::SessionTabHelper::IdForTab(active).id();
  if (active_session == other_session) {
    return;  // Cannot split a tab with itself.
  }
  // The anchor (active tab) must not already be in a split (AddToNewSplit
  // CHECKs it).
  if (own_model->GetSplitForTab(own_model->active_index()).has_value()) {
    return;
  }

  int other_index = -1;
  for (int i = 0; i < own_model->count(); i++) {
    content::WebContents* c = own_model->GetWebContentsAt(i);
    if (c && sessions::SessionTabHelper::IdForTab(c).id() == other_session) {
      other_index = i;
      break;
    }
  }
  if (other_index < 0) {
    bool moved = false;
    for (BrowserWindowInterface* other : GetAllBrowserWindowInterfaces()) {
      if (other->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
          other->GetProfile() != owner->profile() ||
          other->GetBrowserForMigrationOnly() == owner) {
        continue;
      }
      TabStripModel* other_model = other->GetTabStripModel();
      for (int i = 0; i < other_model->count(); i++) {
        content::WebContents* c = other_model->GetWebContentsAt(i);
        if (!c ||
            sessions::SessionTabHelper::IdForTab(c).id() != other_session) {
          continue;
        }
        if (i == other_model->active_index()) {
          BrowserView* donor_view = BrowserView::GetBrowserViewForBrowser(
              other->GetBrowserForMigrationOnly());
          if (auto* donor =
                  views::AsViewClass<TangentBrowserView>(donor_view)) {
            donor->EnterGhostMode(other_tab_id,
                                  base::UTF16ToUTF8(c->GetTitle()));
          }
        }
        std::unique_ptr<tabs::TabModel> detached =
            other_model->DetachTabAtForInsertion(i);
        own_model->AppendTab(std::move(detached), /*foreground=*/false);
        moved = true;
        break;
      }
      if (moved) {
        break;
      }
    }
    // Re-locate after the move (now at the end of our model).
    for (int i = 0; i < own_model->count(); i++) {
      content::WebContents* c = own_model->GetWebContentsAt(i);
      if (c && sessions::SessionTabHelper::IdForTab(c).id() == other_session) {
        other_index = i;
        break;
      }
    }
  }
  if (other_index < 0) {
    return;  // `other` not found in any same-profile window.
  }
  int active_index = own_model->active_index();
  if (active_index < 0 || active_index == other_index ||
      own_model->GetSplitForTab(other_index).has_value()) {
    return;
  }

  // Native split: AddToNewSplit creates a SplitTabId from the active tab +
  // {other_index}, reorders them contiguous, and drives MultiContentsView via
  // the stock OnSplitTabChanged -> ShowSplitView path (already at the island).
  own_model->AddToNewSplit({other_index},
                           split_tabs::SplitTabVisualData(
                               split_tabs::SplitTabLayout::kSideBySide, 0.5),
                           split_tabs::SplitTabCreatedSource::kTabContextMenu);

  // Record the display / session grouping (no-op if the OnSplitTabChanged
  // observer already added it during AddToNewSplit). Primary = anchor (active).
  SpaceTabRegistry::ForSpace(ActiveSpaceIdString())
      ->AddSplit(active_session, other_session);
  SyncTabsToAllWindows();
}

void TangentBrowserView::HandleSplitClose() {
  Browser* owner = EffectiveCommandBrowser();
  if (!owner || owner->profile() != ActiveSpaceProfile()) {
    return;
  }
  TabStripModel* own_model = owner->tab_strip_model();
  int active_index = own_model->active_index();
  if (active_index < 0) {
    return;
  }
  std::optional<split_tabs::SplitTabId> split =
      own_model->GetSplitForTab(active_index);
  if (!split.has_value()) {
    return;
  }
  int32_t active_session = -1;
  if (content::WebContents* active = own_model->GetActiveWebContents()) {
    active_session = sessions::SessionTabHelper::IdForTab(active).id();
  }
  // Explicit unsplit: RemoveSplit dissolves the SplitTabId and KEEPS both tabs
  // (preserving group/pin). Fires OnSplitTabChanged(kRemoved), which also
  // prunes the registry SpaceSplit for its members.
  own_model->RemoveSplit(*split);
  if (active_session >= 0) {
    SpaceTabRegistry::ForSpace(ActiveSpaceIdString())
        ->RemoveSplit(active_session);
  }
  SyncTabsToAllWindows();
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
  BrowserView::OnSplitTabChanged(change);

  SpaceTabRegistry* registry =
      SpaceTabRegistry::ForSpace(ActiveSpaceIdString());
  if (change.type == SplitTabChange::Type::kRemoved) {
    if (const SplitTabChange::RemovedChange* removed =
            change.GetRemovedChange()) {
      for (const auto& tab_pair : removed->tabs()) {
        if (content::WebContents* c = tab_pair.first->GetContents()) {
          registry->RemoveSplit(sessions::SessionTabHelper::IdForTab(c).id());
        }
      }
    }
  } else if (change.model->ContainsSplit(change.split_id)) {
    // Added / visuals / contents: mirror the live ratio + active pane into the
    // registry SpaceSplit (GetSplitData CHECKs the split exists, hence the
    // ContainsSplit guard above).
    if (split_tabs::SplitTabData* data =
            change.model->GetSplitData(change.split_id)) {
      std::vector<tabs::TabInterface*> tabs = data->ListTabs();
      if (tabs.size() == 2 && tabs[0]->GetContents() &&
          tabs[1]->GetContents()) {
        int32_t s0 =
            sessions::SessionTabHelper::IdForTab(tabs[0]->GetContents()).id();
        int32_t s1 =
            sessions::SessionTabHelper::IdForTab(tabs[1]->GetContents()).id();
        registry->SetSplitRatio(s0, data->visual_data()->split_ratio());
        int32_t active_session = -1;
        if (content::WebContents* active =
                change.model->GetActiveWebContents()) {
          active_session = sessions::SessionTabHelper::IdForTab(active).id();
        }
        registry->SetSplitActive(s0, active_session == s1 ? 1 : 0);
      }
    }
  }

  SuppressNativeSplitChrome();

  // Refresh registry order + re-push the sidebar grouping. Deferred one task
  // like OnTabStripModelChanged: this observer can fire mid tab-strip mutation
  // (AddToNewSplit reorders), where the synchronous serialize is unsafe.
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE,
      base::BindOnce(
          [](base::WeakPtr<TangentBrowserView> view) {
            if (!view) {
              return;
            }
            SpaceTabRegistry::ReconcileProfile(view->browser()->profile());
            SyncTabsToAllWindows();
            // Extension action badge/title/popup state is per active
            // tab; re-push this window's actions on any strip change
            // (which includes active-tab selection).
            view->SyncExtensionActionsToGpui();
          },
          weak_factory_.GetWeakPtr()));
}

void TangentBrowserView::HandleCreateSpace() {
  // Space != profile (user model): '+' creates a new space in the CURRENT
  // profile — profiles are only the isolation layer, and a fresh one is a
  // separate, deliberate action (space menu). The new space starts empty
  // (its tab partition has no entries) and becomes this window's active
  // space immediately — no profile creation, no window choreography.
  size_t space_number = SpaceRegistry::GetInstance()->spaces().size() + 1;
  std::string space_name = "Space " + base::NumberToString(space_number);
  SpaceRegistry::GetInstance()->AddSpace(
      space_name, "\xF0\x9F\x8C\x90",  // 🌐
      browser()->profile()->GetBaseName().AsUTF8Unsafe(),
      /*set_active=*/true);
  std::string new_space_id = SpaceRegistry::IdToString(
      SpaceRegistry::GetInstance()->active_space_id());
  // Route through the normal switch path so a freshly-created (always empty)
  // space shows its Landing surface — same as switching to one via the rail —
  // instead of leaving the previous space's page painting in the island.
  HandleSpaceSelected(new_space_id);
  // The other windows still need to learn the new space exists.
  SyncSpacesToAllWindows();
}

// static
void TangentBrowserView::SyncSpacesToAllWindows() {
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->IsDeleteScheduled()) {
      continue;
    }
    BrowserView* view = BrowserView::GetBrowserViewForBrowser(
        window->GetBrowserForMigrationOnly());
    if (auto* tangent_view = views::AsViewClass<TangentBrowserView>(view)) {
      tangent_view->SyncSpacesToGpui();
    }
  }
}

std::string TangentBrowserView::ActiveSpaceIdString() {
  if (!active_space_id_.empty()) {
    return active_space_id_;
  }
  // Derive the default: the registry-active space when it belongs to this
  // window's profile, else the profile's first space. Cached once derived.
  SpaceRegistry* registry = SpaceRegistry::GetInstance();
  std::string profile_key = browser()->profile()->GetBaseName().AsUTF8Unsafe();
  std::optional<Space> active = registry->FindSpace(
      SpaceRegistry::IdToString(registry->active_space_id()));
  if (active && active->profile_key == profile_key) {
    active_space_id_ = SpaceRegistry::IdToString(active->id);
    return active_space_id_;
  }
  for (const Space& space : registry->spaces()) {
    if (space.profile_key == profile_key) {
      active_space_id_ = SpaceRegistry::IdToString(space.id);
      return active_space_id_;
    }
  }
  return std::string();
}

Profile* TangentBrowserView::ActiveSpaceProfile() {
  std::optional<Space> space =
      SpaceRegistry::GetInstance()->FindSpace(ActiveSpaceIdString());
  if (space) {
    std::string own_key = browser()->profile()->GetBaseName().AsUTF8Unsafe();
    if (space->profile_key != own_key) {
      ProfileManager* manager = g_browser_process->profile_manager();
      base::FilePath user_data_dir;
      if (manager &&
          base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
        if (Profile* loaded = manager->GetProfileByPath(
                user_data_dir.Append(space->profile_key))) {
          return loaded;
        }
      }
    }
  }
  return browser()->profile();
}

void TangentBrowserView::AdoptDisplayedSpace(const std::string& space_id) {
  // Caching this on the (hidden) home browser makes ReconcileProfile's
  // WindowSpaceResolver return the DISPLAYED foreign space for this window, so
  // newly discovered tabs (window.open/popups on the transplanted contents) are
  // assigned to that space's partition instead of the profile's first space.
  active_space_id_ = space_id;
}

void TangentBrowserView::MountDisplayedSpace(Profile* profile,
                                             const std::string& space_id,
                                             int32_t preferred_session_id) {
  if (!profile || space_id.empty() || viewport_id_.empty() ||
      headless_home_browser_ || !transplant_controller_) {
    return;
  }

  // The selected native view must be returned to its current owner before a
  // transaction moves that owning TabModel into parking. Holding an attached
  // view across detach/insert is the old single-WebContents ownership race.
  transplant_controller_->Detach();
  TangentPresenterManager::GetInstance()->MountSpace(
      viewport_id_, profile, space_id,
      base::BindOnce(&TangentBrowserView::OnPresenterMountCompleted,
                     weak_factory_.GetWeakPtr(), preferred_session_id));
}

void TangentBrowserView::OnPresenterMountCompleted(
    int32_t preferred_session_id,
    PresenterTransactionResult result) {
  if (result.status != PresenterTransactionStatus::kMounted ||
      result.viewport_id != viewport_id_ ||
      result.space_id != ActiveSpaceIdString() || !transplant_controller_) {
    return;
  }

  BrowserWindowInterface* presenter_window = result.presenter.get();
  Browser* presenter = presenter_window
                           ? presenter_window->GetBrowserForMigrationOnly()
                           : nullptr;
  if (!presenter || presenter->IsDeleteScheduled() ||
      presenter->IsAttemptingToCloseBrowser() ||
      GetInternalBrowserRole(presenter->session_id().id()) !=
          InternalBrowserRole::kPresenter) {
    return;
  }
  const InternalBrowserInfo* presenter_info =
      GetInternalBrowserInfo(presenter->session_id().id());
  if (!presenter_info || presenter_info->viewport_id != viewport_id_ ||
      presenter_info->mounted_space_id != result.space_id) {
    return;
  }

  TabStripModel* model = presenter->tab_strip_model();
  content::WebContents* selected = result.selected_contents.get();
  if (preferred_session_id >= 0) {
    for (int index = 0; index < model->count(); ++index) {
      content::WebContents* candidate = model->GetWebContentsAt(index);
      if (candidate && sessions::SessionTabHelper::IdForTab(candidate).id() ==
                           preferred_session_id) {
        model->ActivateTabAt(index);
        selected = candidate;
        break;
      }
    }
  }
  if (!selected) {
    selected = model->GetActiveWebContents();
  }

  if (selected) {
    const std::optional<Space> space =
        SpaceRegistry::GetInstance()->FindSpace(result.space_id);
    if (!space) {
      return;
    }
    transplant_controller_->Attach(selected, presenter, space->id);
  }

  const DisplayContext previous =
      DisplayContextRegistry::GetInstance()->ForViewport(browser());
  if (previous.profile && previous.profile != presenter->profile()) {
    TangentExtensionApi::Unmount(viewport_id_, previous.profile);
  }
  std::vector<content::WebContents*> ordered_contents;
  ordered_contents.reserve(model->count());
  for (int index = 0; index < model->count(); ++index) {
    ordered_contents.push_back(model->GetWebContentsAt(index));
  }
  TangentExtensionApi::Present(viewport_id_, presenter->profile(),
                               result.space_id, ordered_contents, selected,
                               GetWidget() && GetWidget()->IsActive());

  // DisplayContext is published by SyncTabsToGpui only after the ownership
  // transaction and NativeViewHost attachment agree. Commands can therefore
  // never resolve to an internal presenter that is not the displayed owner.
  UpdateSpaceEmptyState();
  SyncSpacesToGpui();
  SyncTabsToGpui();
  SyncSavedTabsToGpui();
  RebindExtensionActionsToDisplayedProfile();
}

void TangentBrowserView::HandleSpaceSelected(const std::string& space_id) {
  SpaceRegistry* registry = SpaceRegistry::GetInstance();
  std::optional<Space> space = registry->FindSpace(space_id);
  if (!space) {
    return;
  }
  // Remember the departing space's active tab so switching back restores it.
  // A stale/foreign recording is harmless: restore validates the id against
  // the target space's resolved tabs before using it.
  const std::string previous_space_id = ActiveSpaceIdString();
  if (!previous_space_id.empty() && previous_space_id != space_id) {
    if (content::WebContents* active = EffectiveActiveWebContents()) {
      space_last_active_tab_[previous_space_id] =
          sessions::SessionTabHelper::IdForTab(active).id();
    }
  }
  registry->SetActiveSpace(space_id);
  // Space != profile: this window now SHOWS this space (its tab partition,
  // theme, saved rows), whatever profile backs it.
  active_space_id_ = space_id;

  std::string current_profile_key =
      browser()->profile()->GetBaseName().AsUTF8Unsafe();
  if (space->profile_key == current_profile_key) {
    const auto remembered = space_last_active_tab_.find(space_id);
    MountDisplayedSpace(
        browser()->profile(), space_id,
        remembered == space_last_active_tab_.end() ? -1 : remembered->second);
    return;
  }

  // Profile loading remains in the compatibility NativeViewHost controller;
  // it returns the profile's explicitly tagged parking Browser. The presenter
  // manager adopts that Browser, moves the complete ordered space into the
  // `(viewport, profile)` presenter, and only then attaches the selected
  // presenter's native view.
  if (transplant_controller_) {
    transplant_controller_->Detach();
    transplant_controller_->EnsureHiddenBrowser(
        space->profile_key,
        base::BindOnce(
            [](base::WeakPtr<TangentBrowserView> self,
               std::string expected_space_id, Browser* parking) {
              if (!self || !parking ||
                  expected_space_id != self->ActiveSpaceIdString()) {
                return;
              }
              const auto remembered =
                  self->space_last_active_tab_.find(expected_space_id);
              self->MountDisplayedSpace(
                  parking->profile(), expected_space_id,
                  remembered == self->space_last_active_tab_.end()
                      ? -1
                      : remembered->second);
            },
            weak_factory_.GetWeakPtr(), space_id));
  }
  UpdateSpaceEmptyState();
  SyncSpacesToGpui();
  SyncTabsToGpui();
  RebindExtensionActionsToDisplayedProfile();
}

void TangentBrowserView::UpdateSpaceEmptyState() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_ || !kTangentNewTabPageDisabled || ghost_active_) {
    return;
  }

  std::optional<Space> space =
      SpaceRegistry::GetInstance()->FindSpace(ActiveSpaceIdString());
  const bool foreign =
      space &&
      space->profile_key != browser()->profile()->GetBaseName().AsUTF8Unsafe();
  const bool has_transplant =
      transplant_controller_ && transplant_controller_->has_transplant();

  if (foreign || has_transplant) {
    // Transplant-aware branch (docs/cross-profile-spaces.md rules 3 + 10):
    // the displayed space belongs to a FOREIGN profile (or a transplant is
    // still attached mid-switch). Its emptiness is decided by the foreign
    // space's own partition resolved against the foreign profile — resolved
    // FRESH through ProfileManager (rule 2: no Profile* held across tasks).
    // An unloaded profile renders identity + empty content (rule 3), so it
    // counts as empty here; the EnsureHiddenBrowser callback re-runs this
    // method once the profile has loaded and tabs can actually resolve.
    Profile* space_profile = nullptr;
    if (space) {
      ProfileManager* pm = g_browser_process->profile_manager();
      base::FilePath user_data_dir;
      if (pm && base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
        space_profile =
            pm->GetProfileByPath(user_data_dir.Append(space->profile_key));
      }
    }
    bool foreign_space_has_tabs = false;
    if (space && space_profile) {
      SpaceTabRegistry::ReconcileProfile(space_profile);
      foreign_space_has_tabs =
          !SpaceTabRegistry::ForSpace(SpaceRegistry::IdToString(space->id))
               ->ResolveAll(space_profile)
               .empty();
    }
    if (!foreign_space_has_tabs) {
      const bool entering = !empty_state_;
      empty_state_ = true;
      // ISLAND DECISION (empty foreign space): a live transplant owns the
      // island — its NativeViewHost paints the foreign NSView OVER this
      // window's ContentsWebView, so the Landing could never show through
      // it. Detach it first (Detach re-binds the NSView into the hidden
      // home's own ContentsWebView, keeping the ViewsHostable bookkeeping
      // consistent — see TransplantController::Detach), and only THEN apply
      // the same transparent-island entry the same-profile path uses: with
      // no transplant attached, the island belongs to this window's own
      // ContentsWebView again, and detaching whatever the shared model
      // considers active keeps a cross-space page from painting under the
      // frost.
      if (has_transplant) {
        transplant_controller_->Detach();
      }
      if (ContentsWebView* contents_web = contents_web_view()) {
        contents_web->SetBackgroundVisible(false);
        contents_web->SetWebContents(nullptr);
      }
      {
        base::Time::Exploded exploded;
        base::Time::Now().LocalExplode(&exploded);
        SetLocalHourGpuiMac(gpui_handle_, static_cast<uint8_t>(exploded.hour));
      }
      WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/true);
      if (entering) {
        WindowOpenPaletteGpuiMac(gpui_handle_, /*mode=*/1);  // NewTab
      }
    } else {
      WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/false);
      if (empty_state_) {
        empty_state_ = false;
        WindowClosePaletteGpuiMac(gpui_handle_);
      }
      // ISLAND DECISION (non-empty foreign space): NEVER touch
      // contents_web_view() here. The transplant owns the island — attached
      // already, or arriving in the EnsureHiddenBrowser callback one task
      // later — and re-attaching this window's own model-active tab would
      // paint the HOST profile's page in the foreign space's island whenever
      // the transplant is momentarily absent. The own-island re-attach
      // happens on the next same-profile pass below, gated on the island
      // actually being detached rather than on the empty_state_ transition
      // (a foreign empty state may have detached the island while
      // empty_state_ was already cleared here).
    }
    return;
  }

  const bool space_has_tabs = !SpaceTabRegistry::ForSpace(ActiveSpaceIdString())
                                   ->ResolveAll(ActiveSpaceProfile())
                                   .empty();
  if (!space_has_tabs) {
    const bool entering = !empty_state_;
    empty_state_ = true;
    if (ContentsWebView* contents_web = contents_web_view()) {
      contents_web->SetBackgroundVisible(false);
      // Drop whatever the model considers active (possibly a cross-space
      // auto-activation after a close) so the stale page stops painting.
      // Idempotent: re-detaching a detached view is a no-op.
      contents_web->SetWebContents(nullptr);
    }
    {
      // Time-aware greeting: push the local hour so GPUI shows
      // morning/afternoon/evening/late-night.
      base::Time::Exploded exploded;
      base::Time::Now().LocalExplode(&exploded);
      SetLocalHourGpuiMac(gpui_handle_, static_cast<uint8_t>(exploded.hour));
    }
    WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/true);
    if (entering) {
      WindowOpenPaletteGpuiMac(gpui_handle_, /*mode=*/1);  // NewTab
      // The empty push must also reset the URL/nav/color mirrors (the model
      // may still hold a cross-space active tab); both callers sync after
      // this method, and SyncTabsToGpui's empty_state_ guard does the reset.
    }
  } else {
    WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/false);
    if (ContentsWebView* contents_web = contents_web_view()) {
      // Opacity is a presentation invariant, independent of attachment.
      // Chromium can attach a newly-created WebContents before this state
      // reconciliation runs. If background restoration is conditional on an
      // empty attachment, the content island remains transparent until the
      // renderer submits its first frame and the desktop shows through as a
      // rectangular cutout. Always restore the opaque backing first.
      contents_web->SetBackgroundVisible(true);

      // Re-attach the shared model's active tab whenever the island is
      // actually detached (symmetric with the detach above; BrowserView won't
      // re-attach when the active index never moved). Gating only the
      // attachment covers BOTH detach sources: this space's own empty entry,
      // AND a FOREIGN space's empty entry (the transplant-aware branch above
      // detaches the island but deliberately never re-attaches — the
      // transplant owned the island there, so the re-attach must happen on
      // this same-profile pass).
      if (!contents_web->web_contents()) {
        contents_web->SetWebContents(
            browser()->tab_strip_model()->GetActiveWebContents());
      }
    }
    // The empty-state palette is non-dismissable (it IS the page); once the
    // SPACE has a real tab again, retire it so the page is immediately
    // usable. Gated on the transition so ordinary palette use is never
    // force-closed — and space-aware, so a background insert into ANOTHER
    // space can't kick this space out of its legitimate empty state.
    if (empty_state_) {
      empty_state_ = false;
      WindowClosePaletteGpuiMac(gpui_handle_);
    }
  }
#endif
}

void TangentBrowserView::SanitizeInheritedNewTabs() {
  if (!kTangentNewTabPageDisabled) {
    return;
  }
  // chrome://newtab is a legitimate WebUI for incognito/guest windows
  // (NewTabUIConfig serves exactly those profile types); the poisoned case is
  // a REGULAR profile, where the URL has no WebUI and the load can never
  // complete.
  Profile* profile = browser()->profile();
  if (profile->IsOffTheRecord() || profile->IsGuestSession()) {
    return;
  }
  TabStripModel* model = browser()->tab_strip_model();
  for (int i = 0; i < model->count(); ++i) {
    content::WebContents* contents = model->GetWebContentsAt(i);
    if (!contents) {
      continue;
    }
    // Match on the REAL (pending-or-committed) URL, never the virtual one: a
    // healthy NTP commits chrome://new-tab-page UNDER the virtual
    // chrome://newtab (BrowserURLHandler rewrite) and must be left alone.
    // Only a restored entry whose real URL stayed chrome://newtab — restore
    // bypasses the rewrite, and an empty saved PageState resurrects the
    // virtual URL as the real one — is unloadable. Checking the pending
    // entry first also makes this idempotent: once the about:blank load
    // below is pending, the tab no longer matches.
    content::NavigationController& controller = contents->GetController();
    content::NavigationEntry* pending = controller.GetPendingEntry();
    const GURL url =
        pending ? pending->GetURL() : contents->GetLastCommittedURL();
    if (!url.SchemeIs(content::kChromeUIScheme) ||
        url.host() != chrome::kChromeUINewTabHost) {
      continue;
    }
    VLOG(1) << "Tangent: landing inherited chrome://newtab tab on about:blank"
               " (no NTP exists under kTangentNewTabPageDisabled)";
    content::NavigationController::LoadURLParams params{
        GURL(url::kAboutBlankURL)};
    params.transition_type = ui::PAGE_TRANSITION_AUTO_TOPLEVEL;
    params.should_replace_current_entry = true;
    controller.LoadURLWithParams(params);
  }
}

void TangentBrowserView::CloseHomePlaceholderIfRedundant() {
  // The hidden home's blank placeholder tab exists only so the widget (and
  // the active tab's NSView) realizes at creation
  // (TransplantController::ResolveOrCreateHiddenBrowser). Once the home owns
  // a REAL tab the placeholder is dead weight: it is excluded from every
  // space partition (SpaceTabRegistry::MarkInfrastructure), so nothing can
  // ever display it — close it. Runs from the deferred strip-change task, so
  // the model is consistent; closing fires another (harmlessly idempotent)
  // pass. The last real tab closing does NOT resurrect a placeholder: an
  // empty headless home stays resident via ShouldKeepEmptyWindowOpen and the
  // next AddTabAt realizes its own NSView.
  if (!headless_home_browser_) {
    return;
  }
  TabStripModel* model = browser()->tab_strip_model();
  bool has_real_tab = false;
  for (int i = 0; i < model->count(); ++i) {
    content::WebContents* contents = model->GetWebContentsAt(i);
    if (contents && !SpaceTabRegistry::IsInfrastructure(contents)) {
      has_real_tab = true;
      break;
    }
  }
  if (!has_real_tab) {
    return;
  }
  for (int i = model->count() - 1; i >= 0; --i) {
    content::WebContents* contents = model->GetWebContentsAt(i);
    if (contents && SpaceTabRegistry::IsInfrastructure(contents)) {
      VLOG(1) << "Tangent: closing hidden home's placeholder tab (a real tab "
                 "exists)";
      model->CloseWebContentsAt(i, TabCloseTypes::CLOSE_NONE);
    }
  }
}

void TangentBrowserView::SyncSpacesToGpui() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    return;
  }
  SpaceRegistry* registry = SpaceRegistry::GetInstance();

  std::vector<GpuiSpaceInfo> spaces;
  spaces.reserve(registry->spaces().size());
  for (const Space& space : registry->spaces()) {
    GpuiSpaceInfo info;
    info.id = space.id;
    info.name = space.name;
    info.icon = space.icon;
    info.profile_id = space.profile_key;
    info.profile_name = space.profile_key;
    for (size_t i = 0; i < info.seed_colors.size(); i++) {
      info.seed_colors[i] = i < space.theme_colors.size()
                                ? PackRgbaHex(space.theme_colors[i])
                                : 0;
    }
    info.grain = static_cast<float>(space.theme_grain);
    info.appearance = static_cast<uint8_t>(space.theme_appearance);
    if (ProfileManager* pm = g_browser_process->profile_manager()) {
      base::FilePath user_data_dir;
      if (base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
        ProfileAttributesEntry* entry =
            pm->GetProfileAttributesStorage().GetProfileAttributesWithPath(
                user_data_dir.Append(space.profile_key));
        if (entry) {
          info.profile_name = base::UTF16ToUTF8(entry->GetName());
        }
      }
    }
    spaces.push_back(std::move(info));
  }
  SetSpacesGpuiMac(spaces);
  VLOG(1) << "Tangent GPUI spaces push: " << spaces.size()
          << " cached_active=" << ActiveSpaceIdString();
  // Active space is per-window. SyncSpacesToAllWindows is called after any
  // window changes the process-global registry selection, so using that global
  // value here would silently repaint EVERY window as the last-selected space
  // while SyncTabsToGpui still serialized each window's cached space. That
  // split-brain state produces a space rail with the wrong/empty tab column.
  // ActiveSpaceIdString is the window-local source of truth (and provides the
  // same-profile startup fallback when this window has not selected one yet).
  std::optional<Space> displayed_space =
      registry->FindSpace(ActiveSpaceIdString());
  if (transplant_controller_ && transplant_controller_->has_transplant()) {
    // A foreign-profile tab is transplanted into this window: theme the sidebar
    // to that foreign space.
    SetActiveSpaceGpuiMac(gpui_handle_,
                          transplant_controller_->space_id().data());
  } else if (displayed_space) {
    // The window-local displayed space, WHATEVER profile backs it: a foreign
    // space can be displayed with no live transplant — an EMPTY foreign
    // space showing its Landing, or the gap before EnsureHiddenBrowser's
    // attach — and its identity (name/icon/theme) must still own the chrome
    // (docs/cross-profile-spaces.md rule 3). Same-profile windows land here
    // too; ActiveSpaceIdString is the window-local source of truth.
    SetActiveSpaceGpuiMac(gpui_handle_, displayed_space->id.data());
  } else {
    // The cached space was deleted (or none was ever derived): fall back to
    // this window's profile's first space.
    std::string profile_key =
        browser()->profile()->GetBaseName().AsUTF8Unsafe();
    for (const Space& space : registry->spaces()) {
      if (space.profile_key == profile_key) {
        SetActiveSpaceGpuiMac(gpui_handle_, space.id.data());
        break;
      }
    }
  }
  // Notes are per-displayed-space; refresh them on every space push (init +
  // every space switch / transplant) so switching spaces swaps the note list.
  SyncNotesToGpui();
#endif
}

// static
void TangentBrowserView::SyncTabsToAllWindows() {
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    // Skip windows scheduled for deletion: their views/models are mid-teardown
    // and a GPUI push for a dying window is meaningless anyway (this fan-out
    // often runs from a task DEFERRED one hop past a strip mutation, where a
    // closing window may still be enumerable).
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->IsDeleteScheduled()) {
      continue;
    }
    BrowserView* view = BrowserView::GetBrowserViewForBrowser(
        window->GetBrowserForMigrationOnly());
    if (auto* tangent_view = views::AsViewClass<TangentBrowserView>(view)) {
      tangent_view->SyncTabsToGpui();
    }
  }
}

// static
void TangentBrowserView::SyncSavedTabsToAllWindows() {
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->IsDeleteScheduled()) {
      continue;
    }
    BrowserView* view = BrowserView::GetBrowserViewForBrowser(
        window->GetBrowserForMigrationOnly());
    if (auto* tangent_view = views::AsViewClass<TangentBrowserView>(view)) {
      tangent_view->SyncSavedTabsToGpui();
    }
  }
}

void TangentBrowserView::SyncTabsToGpui() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    return;
  }

  RefreshDisplayContext();
  const DisplayContext display =
      DisplayContextRegistry::GetInstance()->ForViewport(browser());
  if (display.owner_browser &&
      GetInternalBrowserRole(display.owner_browser->session_id().id()) ==
          InternalBrowserRole::kPresenter) {
    const InternalBrowserInfo* presenter_info =
        GetInternalBrowserInfo(display.owner_browser->session_id().id());
    if (presenter_info && presenter_info->viewport_id == viewport_id_ &&
        presenter_info->mounted_space_id == ActiveSpaceIdString()) {
      std::vector<content::WebContents*> ordered_contents;
      const std::vector<ResolvedTab> resolved =
          SpaceTabRegistry::ForSpace(ActiveSpaceIdString())
              ->ResolveAll(display.owner_browser->profile());
      ordered_contents.reserve(resolved.size());
      for (const ResolvedTab& tab : resolved) {
        if (!tab.window || !tab.contents ||
            tab.window->GetBrowserForMigrationOnly() != display.owner_browser) {
          ordered_contents.clear();
          break;
        }
        ordered_contents.push_back(tab.contents);
      }
      if (ordered_contents.size() == resolved.size()) {
        TangentExtensionApi::Present(
            viewport_id_, display.owner_browser->profile(),
            ActiveSpaceIdString(), ordered_contents,
            display.owner_browser->tab_strip_model()->GetActiveWebContents(),
            GetWidget() && GetWidget()->IsActive());
      }
    }
  }

  const std::map<std::string, Profile*> space_profiles = LoadedSpaceProfiles();
  for (const auto& entry : space_profiles) {
    if (entry.second) {
      SpaceTabRegistry::ReconcileProfile(entry.second);
    }
  }
  std::vector<GpuiTabInfo> tabs;
  std::array<uint8_t, 16> active_tab_uuid{};
  bool have_active = false;
  const bool dark_favicon_background = SpaceRegistry::GetInstance()
                                           ->FindSpace(ActiveSpaceIdString())
                                           .value_or(Space())
                                           .theme_appearance == 0;
  // What this window displays: its own model's active tab, or the
  // transplanted foreign contents while a cross-profile space is shown.
  content::WebContents* effective_active = EffectiveActiveWebContents();

  for (const Space& space : SpaceRegistry::GetInstance()->spaces()) {
    Profile* space_profile =
        FindLoadedSpaceProfile(space_profiles, space.profile_key);
    if (!space_profile) {
      continue;
    }
    SpaceTabRegistry* registry =
        SpaceTabRegistry::ForSpace(SpaceRegistry::IdToString(space.id));
    for (const ResolvedTab& resolved : registry->ResolveAll(space_profile)) {
      content::WebContents* contents = resolved.contents;
      if (!contents || contents->IsBeingDestroyed()) {
        continue;
      }
      BoostTabHelper::CreateForWebContents(contents);
      GpuiTabInfo tab;
      tab.id = TabUuidFromSessionId(resolved.session_id);
      // The owning space: GPUI filters its renders to the active space and
      // feeds the swipe's neighbor columns from the other tags.
      tab.space_id = space.id;
      const std::map<int32_t, std::u16string>& custom_titles =
          TabCustomTitles();
      auto custom_it = custom_titles.find(resolved.session_id);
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
      // Pinned state comes from the registry entry (kept current by
      // Reconcile), so the display order and the pinned partition never
      // disagree.
      tab.is_pinned = resolved.pinned;
      // Split grouping: same non-zero id on both panes of a split (0 = not
      // split).
      tab.split_group = registry->SplitGroupForSession(resolved.session_id);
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
      // ACTIVE is per-window: the row backing what this window displays (its
      // own active tab, or the transplanted foreign contents). A tab lives
      // in exactly one model, so pointer equality is exact.
      if (resolved.contents == effective_active) {
        active_tab_uuid = tab.id;
        have_active = true;
      }
      tabs.push_back(std::move(tab));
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
    active_tab_uuid = TabUuidFromSessionId(
        sessions::SessionTabHelper::IdForTab(effective_active).id());
    have_active = true;
  }
  if (have_active) {
    WindowSetActiveTabGpuiMac(gpui_handle_, active_tab_uuid.data());
  }
  if (empty_state_) {
    // Empty-state space: the shared strip's active tab belongs to ANOTHER
    // space (detached from the view but still model-active). Pushing its
    // URL/nav/color here would dress this space's Landing in the previous
    // space's identity — reset all three instead.
    WindowSetUrlTextGpuiMac(gpui_handle_, std::string());
    SetNavStateGpuiMac(gpui_handle_, false, false);
    WindowSetUrlBarColorGpuiMac(gpui_handle_, 0);
  } else if (content::WebContents* active = EffectiveActiveWebContents();
             active && !active->IsBeingDestroyed()) {
    //
    WindowSetUrlTextGpuiMac(gpui_handle_,
                            TangentDisplayUrl(active->GetVisibleURL()));
    // Nav state from the effective contents' own NavigationController: the
    // transplanted foreign tab when a cross-profile space is shown, else this
    // window's active tab. Using the controller (not
    // chrome::CanGoBack(browser()), which keys off THIS window's Browser) stays
    // correct for a transplanted tab. The null guard preserves the original
    // SEGV protection during InitGpuiBridge (no active tab yet -> skipped).
    SetNavStateGpuiMac(gpui_handle_, active->GetController().CanGoBack(),
                       active->GetController().CanGoForward());
    std::optional<SkColor> tc;
    if (content::RenderWidgetHostView* rwhv =
            active->GetRenderWidgetHostView()) {
      std::optional<SkColor> bg = rwhv->GetBackgroundColor();
      if (bg.has_value() && SkColorGetA(*bg) == 0xFF) {
        tc = bg;
      }
    }
    if (!tc.has_value()) {
      tc = active->GetThemeColor();
    }
    const int32_t active_session_id =
        sessions::SessionTabHelper::IdForTab(active).id();
    uint32_t packed = 0;
    if (tc.has_value()) {
      SkColor c = *tc;
      // Force opaque: theme-color may carry alpha (YouTube declares
      // rgba(255,255,255,0.98)); the strip is a solid surface.
      packed = (static_cast<uint32_t>(SkColorGetR(c)) << 24) |
               (static_cast<uint32_t>(SkColorGetG(c)) << 16) |
               (static_cast<uint32_t>(SkColorGetB(c)) << 8) | 0xFFu;
      url_strip_color_session_id_ = active_session_id;
      url_strip_color_packed_ = packed;
    } else if (active_session_id == url_strip_color_session_id_) {
      packed = url_strip_color_packed_;
    }
    WindowSetUrlBarColorGpuiMac(gpui_handle_, packed);
  }
  // Per-site zoom indicator: (re)bind the active tab's ZoomController and push
  // its current percent so the URL strip shows a pill when zoom != 100%.
  SyncZoomToGpui();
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
  content::WebContents* active = EffectiveActiveWebContents();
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
  // Per-tab action state (title/badge/popup/icon) keys off the EFFECTIVE
  // active tab's session id (the transplanted foreign tab when one is shown)
  // — the same TabID ExtensionAction uses — but only when that tab actually
  // belongs to the displayed profile: mid-switch mismatches (and the empty
  // state) resolve to kDefaultTabId, the global defaults.
  int tab_id = extensions::ExtensionAction::kDefaultTabId;
  if (content::WebContents* active = EffectiveActiveWebContents()) {
    if (Profile::FromBrowserContext(active->GetBrowserContext()) == profile) {
      tab_id = sessions::SessionTabHelper::IdForTab(active).id();
    }
  }

  std::vector<GpuiExtensionActionInfo> actions;
  // action_ids() is a flat_set (sorted by id) — stable order is fine for Phase
  // 1; pinning/ordering is deferred.
  for (const ToolbarActionsModel::ActionId& action_id : model->action_ids()) {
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
  if (account_controller_) {
    account_controller_->RebindProfile(profile);
    account_controller_->SyncAccountToGpui();
  }
  if (downloads_controller_) {
    downloads_controller_->RebindProfile(profile);
  }
  if (history_controller_) {
    history_controller_->RebindProfile(profile);
  }
  if (palette_controller_) {
    palette_controller_->RebindProfile(profile);
  }

  // The registry is owned by this physical viewport, so its fallback tab list
  // must have the same lifetime. The displayed presenter is intentionally
  // transient; retaining its TabListInterface here would make space switching
  // a use-after-free boundary. DisplayContext still resolves the actual
  // displayed tab before the stable viewport fallback is considered.
  browser()->GetFeatures().RebindExtensionKeybindingRegistry(
      profile, TabListInterface::From(browser()));

  tab_groups::TabGroupSyncService* saved_tab_service =
      profile ? tab_groups::TabGroupSyncServiceFactory::GetForProfile(profile)
              : nullptr;
  if (!saved_tab_service ||
      !saved_tab_service_observation_.IsObservingSource(saved_tab_service)) {
    saved_tab_service_observation_.Reset();
    if (saved_tab_service) {
      saved_tab_service_observation_.Observe(saved_tab_service);
    }
  }

  const std::string profile_key =
      profile ? profile->GetBaseName().AsUTF8Unsafe() : std::string();
  if (reading_list_profile_key_ != profile_key ||
      (profile && !reading_list_bridge_)) {
    reading_list_bridge_.reset();
    reading_list_profile_key_ = profile_key;
    if (profile) {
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
  if (!gpui_handle_) {
    return;
  }
  // Refresh registry materialization mappings against live tabs before reading
  // is_loaded/is_active below (prunes dead non-saved entries, keeps saved
  // placeholders) — once per loaded space-backing profile.
  // Saved tabs live in each space's SavedTabGroup, in that space's OWN
  // profile's TabGroupSyncService. Serialize every space whose profile is
  // loaded (rule 9: the swipe's cross-profile neighbor columns render from
  // already-pushed rows); the sidebar filters to the active space. Unloaded
  // profiles are skipped — identity-only fallback.
  const std::map<std::string, Profile*> space_profiles = LoadedSpaceProfiles();
  for (const auto& entry : space_profiles) {
    if (entry.second) {
      SpaceTabRegistry::ReconcileProfile(entry.second);
    }
  }
  content::WebContents* effective_active = EffectiveActiveWebContents();
  std::vector<GpuiSavedTabInfo> saved;
  for (const Space& space : SpaceRegistry::GetInstance()->spaces()) {
    if (space.saved_group_guid.empty()) {
      continue;
    }
    Profile* space_profile =
        FindLoadedSpaceProfile(space_profiles, space.profile_key);
    if (!space_profile) {
      continue;
    }
    tab_groups::TabGroupSyncService* service =
        tab_groups::TabGroupSyncServiceFactory::GetForProfile(space_profile);
    if (!service) {
      continue;
    }
    std::optional<tab_groups::SavedTabGroup> group =
        service->GetGroup(base::Uuid::ParseLowercase(space.saved_group_guid));
    if (!group) {
      continue;
    }
    SpaceTabRegistry* space_registry =
        SpaceTabRegistry::ForSpace(SpaceRegistry::IdToString(space.id));
    for (const tab_groups::SavedTabGroupTab& tab : group->saved_tabs()) {
      GpuiSavedTabInfo info;
      base::Uuid tab_guid = tab.saved_tab_guid();
      info.id = UuidBytesFromString(tab_guid.AsLowercaseString());
      info.space_id = space.id;
      info.title = base::UTF16ToUTF8(tab.title());
      info.url = tab.url().spec();
      // Same hi-res preference as the Today tabs: the controller's cached
      // per-host icon first (no live WebContents for a saved row, so only
      // the FaviconService stage runs on a cache miss), then the synced
      // SavedTabGroupTab favicon.
      if (favicon_controller_) {
        info.favicon_png = favicon_controller_->HiResFaviconPngFor(
            space_profile, tab.url(), /*contents=*/nullptr,
            space.theme_appearance == 0);
      }
      if (info.favicon_png.empty() && tab.favicon().has_value() &&
          !tab.favicon()->IsEmpty()) {
        info.favicon_png = FaviconPngForAppearance(*tab.favicon(),
                                                   space.theme_appearance == 0);
      }
      // Load/active lifecycle: "loaded" when this space's registry has a live
      // materialization of the saved guid; "active" when that materialization
      // is what THIS window displays (its own active tab, or the transplanted
      // foreign contents).
      int32_t session_id = space_registry->SessionIdForSavedGuid(tab_guid);
      if (session_id < 0) {
        // Re-adopt across restarts: registry stamps are session-scoped, so
        // a restored live tab with this saved URL is an orphan duplicate in
        // Today. Claim the first unstamped URL match as the materialization
        // (it leaves Today on the next tab sync).
        for (const ResolvedTab& live_tab :
             space_registry->ResolveAll(space_profile)) {
          if (live_tab.contents &&
              live_tab.contents->GetVisibleURL() == tab.url()) {
            space_registry->SetSavedGuid(live_tab.session_id, tab_guid);
            session_id = live_tab.session_id;
            break;
          }
        }
      }
      if (session_id >= 0) {
        LiveTabLoc loc = FindLiveTab(space_profile, session_id);
        if (loc.model) {
          info.is_loaded = true;
          info.is_active =
              loc.index == loc.model->active_index() &&
              loc.model->GetWebContentsAt(loc.index) == effective_active;
        }
      }
      saved.push_back(std::move(info));
    }
  }
  SetSavedTabsGpuiMac(gpui_handle_, saved);
#endif
}

void TangentBrowserView::HandleSavedTabActivated(const std::string& saved_id,
                                                 const std::string& url) {
  MaterializeOrActivateSavedTab(saved_id, url);
}

void TangentBrowserView::MaterializeOrActivateSavedTab(
    const std::string& saved_guid,
    const std::string& url_string) {
  base::Uuid guid = base::Uuid::ParseLowercase(saved_guid);
  SpaceTabRegistry* registry =
      SpaceTabRegistry::ForSpace(ActiveSpaceIdString());
  SpaceTabRegistry::ReconcileProfile(ActiveSpaceProfile());
  int32_t session_id = registry->SessionIdForSavedGuid(guid);
  if (session_id >= 0) {
    if (FindLiveTab(ActiveSpaceProfile(), session_id).model) {
      HandleTabSelected(TabUuidStringFromSessionId(session_id));
      return;
    }
    // Stale placeholder (an unloaded saved row whose WebContents was closed):
    // drop the dead mapping so the fresh tab below becomes the sole
    // materialization.
    registry->Remove(session_id);
  }
  GURL url(url_string);
  if (!url.is_valid()) {
    return;
  }
  const DisplayContext display =
      DisplayContextRegistry::GetInstance()->ForViewport(browser());
  Browser* owner =
      display.owner_browser ? display.owner_browser.get() : browser();
  chrome::AddTabAt(owner, url, /*index=*/-1, /*foreground=*/true);
  content::WebContents* opened =
      owner->tab_strip_model()->GetActiveWebContents();
  if (!opened) {
    return;
  }
  int32_t new_session_id = sessions::SessionTabHelper::IdForTab(opened).id();
  // Reconcile so the new tab is a registry entry in this window's active space,
  // then stamp the guid onto it: it leaves Today (ResolveAll skips saved_guid
  // entries) and renders as a LOADED saved row.
  SpaceTabRegistry::ReconcileProfile(ActiveSpaceProfile());
  if (guid.is_valid()) {
    registry->SetSavedGuid(new_session_id, guid);
  }
  SyncTabsToAllWindows();
  SyncSavedTabsToAllWindows();
}

void TangentBrowserView::HandleSavedTabUnloaded(const std::string& saved_id) {
  base::Uuid guid = base::Uuid::ParseLowercase(saved_id);
  if (!guid.is_valid()) {
    return;
  }
  SpaceTabRegistry* registry =
      SpaceTabRegistry::ForSpace(ActiveSpaceIdString());
  SpaceTabRegistry::ReconcileProfile(ActiveSpaceProfile());
  int32_t session_id = registry->SessionIdForSavedGuid(guid);
  if (session_id < 0) {
    return;
  }
  // Close through the shared transplant-aware path. Do NOT remove the
  // registry entry: ReconcileProfile keeps entries with a valid saved_guid
  // even when no live tab backs them, so the saved row survives as UNLOADED.
  // Directly closing the foreign home model here used to destroy a displayed
  // transplanted WebContents before its NSView was detached.
  HandleTabClosed(TabUuidStringFromSessionId(session_id));
  SyncTabsToAllWindows();
  SyncSavedTabsToAllWindows();
}

bool TangentBrowserView::MaybeUnloadPersistentTabOnClose() {
  // Cmd+W routing (see HandleBrowserCommand):
  //   saved materialization -> unload (row survives, shows unloaded)
  //   pinned favorite       -> save into the space's group, then unload
  //   plain tab             -> false (HandleBrowserCommand closes it through
  //                            the transplant-aware HandleTabClosed path)
  content::WebContents* active = EffectiveActiveWebContents();
  if (!active) {
    return false;
  }
  const int32_t session_id = sessions::SessionTabHelper::IdForTab(active).id();
  if (session_id < 0) {
    return false;
  }
  // Refresh pinned flags + saved-guid mappings before reading them (a pin
  // toggle or save that raced the last reconcile must not close a favorite).
  SpaceTabRegistry::ReconcileProfile(ActiveSpaceProfile());
  SpaceTabRegistry* registry =
      SpaceTabRegistry::ForSpace(ActiveSpaceIdString());
  bool pinned = false;
  base::Uuid saved_guid;
  for (const SpaceTabEntry& entry : registry->entries()) {
    if (entry.session_id == session_id) {
      pinned = entry.pinned;
      saved_guid = entry.saved_guid;
      break;
    }
  }
  if (!pinned) {
    LiveTabLoc loc = FindLiveTab(ActiveSpaceProfile(), session_id);
    pinned = loc.model && loc.model->IsTabPinned(loc.index);
  }
  if (saved_guid.is_valid()) {
    // Saved materialization: close the contents, keep the row (unloaded).
    HandleSavedTabUnloaded(saved_guid.AsLowercaseString());
    return true;
  }
  if (!pinned) {
    return false;
  }
  // Pinned favorite without a saved row yet. Persistence lives in the space's
  // SavedTabGroup, so record the tab there first — HandleTabSaveRequested
  // stamps the new saved guid onto this registry entry — then unload through
  // the standard path. The favorite survives its WebContents as an unloaded
  // saved row (the favorites grid renders live pinned tabs only; an unloaded
  // pinned TILE is a GPUI-side follow-up).
  HandleTabSaveRequested(TabUuidStringFromSessionId(session_id),
                         /*index=*/std::nullopt);
  for (const SpaceTabEntry& entry : registry->entries()) {
    if (entry.session_id == session_id && entry.saved_guid.is_valid()) {
      HandleSavedTabUnloaded(entry.saved_guid.AsLowercaseString());
      return true;
    }
  }
  // The save could not record the tab (no saved group / sync service, or a
  // foreign-profile transplant HandleTabSaveRequested cannot reach). Keeping
  // the tab open is safer than silently discarding a favorite — report
  // handled so the default close cannot run.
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
  ReadingListModel* model =
      profile ? ReadingListModelFactory::GetForBrowserContext(profile)
              : nullptr;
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
  if (Browser* owner = EffectiveCommandBrowser()) {
    chrome::AddTabAt(owner, url, /*index=*/-1, /*foreground=*/true);
  }
}

void TangentBrowserView::HandleReadingListRemove(
    const std::string& url_string) {
  GURL url(url_string);
  if (!url.is_valid()) {
    return;
  }
  Profile* profile = DisplayedProfile();
  ReadingListModel* model =
      profile ? ReadingListModelFactory::GetForBrowserContext(profile)
              : nullptr;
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
  ReadingListModel* model =
      profile ? ReadingListModelFactory::GetForBrowserContext(profile)
              : nullptr;
  if (!model || !model->loaded()) {
    return;
  }
  model->SetReadStatusIfExists(url, read);
}

void TangentBrowserView::PushBoostsToGpui() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    return;
  }
  const std::vector<Boost>& boosts = BoostRegistry::GetInstance()->boosts();
  std::vector<GpuiBoostRowInfo> rows;
  rows.reserve(boosts.size());
  for (const Boost& boost : boosts) {
    GpuiBoostRowInfo row;
    row.origin = boost.origin;
    row.enabled = boost.enabled;
    std::string preview = boost.css;
    if (size_t nl = preview.find('\n'); nl != std::string::npos) {
      preview.resize(nl);
    }
    constexpr size_t kMaxCssPreview = 80;
    if (preview.size() > kMaxCssPreview) {
      preview.resize(kMaxCssPreview);
    }
    row.css_preview = std::move(preview);
    rows.push_back(std::move(row));
  }
  SetBoostsListGpuiMac(gpui_handle_, rows);
#endif
}

void TangentBrowserView::SyncNotesToGpui() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    return;
  }
  SpaceRegistry* space_registry = SpaceRegistry::GetInstance();
  const std::map<std::string, Profile*> space_profiles = LoadedSpaceProfiles();
  std::vector<GpuiNoteInfo> infos;
  for (const Space& space : space_registry->spaces()) {
    if (!FindLoadedSpaceProfile(space_profiles, space.profile_key)) {
      continue;
    }
    for (const Note& note : NotesRegistry::GetInstance()->NotesForSpace(
             SpaceRegistry::IdToString(space.id))) {
      GpuiNoteInfo info;
      info.id = note.id;
      info.title = note.title;
      info.body = note.body;
      info.updated_time_unix_sec = note.updated_time;
      info.space_id = note.space_id;
      infos.push_back(std::move(info));
    }
  }
  SetNotesGpuiMac(gpui_handle_, infos);
#endif
}

void TangentBrowserView::HandleNoteCreate() {
  std::string space_id = ActiveSpaceIdString();
  if (space_id.empty()) {
    return;
  }
  std::string new_id = NotesRegistry::GetInstance()->CreateNote(space_id);
  SyncNotesToGpui();
#if BUILDFLAG(IS_MAC)
  // Open the freshly created note so the panel lands on it, ready to type.
  OpenNoteGpuiMac(gpui_handle_, new_id);
  // Route keys + intercept island mouse to GPUI so the note field is typable
  // and the panel's controls are clickable (mirrors the boost editor; GPUI
  // emits rename_ended on close to release).
  GrabKeyboardForGpui();
#endif
}

void TangentBrowserView::HandleNoteSave(const std::string& id,
                                        const std::string& title,
                                        const std::string& body) {
  NotesRegistry::GetInstance()->UpdateNote(id, title, body);
  SyncNotesToGpui();
}

void TangentBrowserView::HandleNoteDelete(const std::string& id) {
  NotesRegistry::GetInstance()->DeleteNote(id);
  SyncNotesToGpui();
}

void TangentBrowserView::ShowSpaceContextMenu(const std::string& space_id) {
  menu_target_space_id_ = space_id;
  menu_profile_targets_.clear();

  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(kSpaceMenuRename, u"Rename");
  model->AddItem(kSpaceMenuChangeIcon, u"Change Icon…");

  auto profile_submenu = std::make_unique<ui::SimpleMenuModel>(this);
  if (ProfileManager* pm = g_browser_process->profile_manager()) {
    int cmd = kSpaceMenuProfileBase;
    for (ProfileAttributesEntry* entry :
         pm->GetProfileAttributesStorage().GetAllProfilesAttributes()) {
      menu_profile_targets_[cmd] = entry->GetPath().BaseName().AsUTF8Unsafe();
      profile_submenu->AddItem(cmd, entry->GetName());
      ++cmd;
    }
  }
  space_profile_menu_model_ = std::move(profile_submenu);
  model->AddSubMenu(kSpaceMenuChangeProfile, u"Change Profile",
                    space_profile_menu_model_.get());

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
  menu_target_extension_id_ = extension_id;
  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(kExtensionMenuDisable, u"Disable Extension");
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kExtensionMenuManage, u"Manage Extensions…");
  space_menu_model_ = std::move(model);
  space_menu_runner_ = std::make_unique<views::MenuRunner>(
      space_menu_model_.get(), views::MenuRunner::CONTEXT_MENU);
  gfx::Point cursor = display::Screen::Get()->GetCursorScreenPoint();
  space_menu_runner_->RunMenuAt(GetWidget(), /*button_controller=*/nullptr,
                                gfx::Rect(cursor, gfx::Size()),
                                views::MenuAnchorPosition::kTopLeft,
                                ui::mojom::MenuSourceType::kMouse);
}

void TangentBrowserView::ShowTabContextMenu(const std::string& tab_id,
                                            bool favorite) {
  menu_target_tab_id_ = tab_id;
  menu_target_tab_is_favorite_ = favorite;
  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(kTabMenuRename, u"Rename…");
  model->AddItem(kTabMenuCopyLink, u"Copy Link");
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kTabMenuArchive, u"Archive Tab");
  model->AddItem(kTabMenuClose, u"Close Tab");
  if (favorite) {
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
  return true;
}

void TangentBrowserView::ExecuteCommand(int command_id, int event_flags) {
  SpaceRegistry* registry = SpaceRegistry::GetInstance();
  switch (command_id) {
    case kExtensionMenuDisable: {
#if BUILDFLAG(ENABLE_EXTENSIONS)
      if (extensions::ExtensionRegistrar* registrar =
              extensions::ExtensionRegistrar::Get(ActiveSpaceProfile())) {
        registrar->DisableExtension(
            menu_target_extension_id_,
            {extensions::disable_reason::DISABLE_USER_ACTION});
      }
#endif
      return;
    }
    case kExtensionMenuManage:
      HandleNavigate("new_tab", "chrome://extensions");
      return;
    case kTabMenuRename:
      BeginTabRenameGpuiMac(gpui_handle_, menu_target_tab_id_);
      GrabKeyboardForGpui();
      return;
    case kTabMenuCopyLink: {
      const int32_t session_id =
          SessionIdFromTabUuidString(menu_target_tab_id_);
      if (session_id >= 0) {
        LiveTabLoc loc = FindLiveTab(ActiveSpaceProfile(), session_id);
        if (loc.model && loc.index >= 0) {
          if (content::WebContents* contents =
                  loc.model->GetWebContentsAt(loc.index)) {
            ui::ScopedClipboardWriter writer(ui::ClipboardBuffer::kCopyPaste);
            writer.WriteText(base::UTF8ToUTF16(
                TangentDisplayUrl(contents->GetVisibleURL())));
          }
        }
      }
      return;
    }
    case kTabMenuArchive:
      HandleTabArchived(menu_target_tab_id_);
      return;
    case kTabMenuClose:
      HandleTabClosed(menu_target_tab_id_);
      return;
    case kTabMenuRemoveFavorite:
      if (menu_target_tab_is_favorite_) {
        HandleTabPinToggled(menu_target_tab_id_);
      }
      return;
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
    case kSpaceMenuDelete: {
      std::string new_active = registry->RemoveSpace(menu_target_space_id_);
      if (!new_active.empty()) {
        // Switching handles window orchestration + rail refresh.
        HandleSpaceSelected(new_active);
      } else {
        SyncSpacesToAllWindows();
      }
      return;
    }
    case kSpaceMenuChangeProfile:
      return;  // Parent of the submenu; no direct action.
    default: {
      auto it = menu_profile_targets_.find(command_id);
      if (it != menu_profile_targets_.end()) {
        registry->SetSpaceProfile(menu_target_space_id_, it->second);
        // Re-orchestrate so the space now shows its new profile's window.
        HandleSpaceSelected(menu_target_space_id_);
      }
      return;
    }
  }
}

void TangentBrowserView::EnsureSavedGroupForSpace(Profile* profile,
                                                  const std::string& space_id) {
  SpaceRegistry* registry = SpaceRegistry::GetInstance();
  std::optional<Space> space = registry->FindSpace(space_id);
  if (!profile || !space || !space->saved_group_guid.empty()) {
    return;
  }
  // Only create the group in its own profile.
  if (space->profile_key != profile->GetBaseName().AsUTF8Unsafe()) {
    return;
  }
  tab_groups::TabGroupSyncService* service =
      tab_groups::TabGroupSyncServiceFactory::GetForProfile(profile);
  if (!service) {
    return;
  }
  tab_groups::SavedTabGroup group(base::UTF8ToUTF16(space->name),
                                  tab_groups::TabGroupColorId::kGrey,
                                  /*urls=*/{}, /*position=*/std::nullopt);
  base::Uuid guid = group.saved_guid();
  service->AddGroup(std::move(group));
  registry->SetSpaceSavedGroup(space_id, guid.AsLowercaseString());
}

void TangentBrowserView::HandleTabSaveRequested(const std::string& tab_id,
                                                std::optional<int> index) {
  int32_t session_id = SessionIdFromTabUuidString(tab_id);
  if (session_id < 0) {
    return;
  }
  SpaceRegistry* registry = SpaceRegistry::GetInstance();
  const std::string active_space = ActiveSpaceIdString();
  Profile* profile = DisplayedProfile();
  std::optional<Space> space = registry->FindSpace(active_space);
  if (!space || !profile) {
    return;
  }
  if (space->saved_group_guid.empty()) {
    EnsureSavedGroupForSpace(profile, active_space);
    space = registry->FindSpace(active_space);
    if (!space || space->saved_group_guid.empty()) {
      return;
    }
  }
  tab_groups::TabGroupSyncService* service =
      tab_groups::TabGroupSyncServiceFactory::GetForProfile(profile);
  if (!service) {
    return;
  }
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->GetProfile() != profile) {
      continue;
    }
    TabStripModel* model = window->GetTabStripModel();
    for (int i = 0; i < model->count(); i++) {
      content::WebContents* contents = model->GetWebContentsAt(i);
      if (!contents ||
          sessions::SessionTabHelper::IdForTab(contents).id() != session_id) {
        continue;
      }
      base::Uuid group_guid =
          base::Uuid::ParseLowercase(space->saved_group_guid);
      // Records the tab in the space's SavedTabGroup WITHOUT opening a second
      // real tab. Same title fallback as SyncTabsToGpui: saved rows must never
      // read "about:blank"/"New Tab".
      std::u16string title = contents->GetTitle();
      if (title.empty() || title == u"about:blank" || title == u"New Tab") {
        std::string host(contents->GetVisibleURL().host());
        title = base::UTF8ToUTF16(host.empty() ? "Untitled" : host);
      }
      GURL url = contents->GetVisibleURL();
      base::Uuid saved_tab_guid;
      std::optional<tab_groups::SavedTabGroup> group =
          service->GetGroup(group_guid);
      int group_count =
          group ? static_cast<int>(group->saved_tabs().size()) : 0;
      if (index && *index >= 0 && *index < group_count) {
        // Positional insert: the public API only appends by URL, so build the
        // tab (with a pre-generated guid we keep) and add it through the model.
        saved_tab_guid = base::Uuid::GenerateRandomV4();
        tab_groups::SavedTabGroupModel* group_model =
            static_cast<tab_groups::TabGroupSyncServiceImpl*>(service)
                ->GetModel();
        tab_groups::SavedTabGroupTab new_tab(
            url, title, group_guid, /*position=*/static_cast<size_t>(*index),
            /*saved_tab_guid=*/saved_tab_guid);
        group_model->AddTabToGroupLocally(group_guid, std::move(new_tab));
      } else {
        service->AddUrl(group_guid, title, url);
        // AddUrl appends and generates the guid internally; discover it as the
        // last saved tab whose URL matches (the one we just added).
        if (std::optional<tab_groups::SavedTabGroup> after =
                service->GetGroup(group_guid)) {
          for (const tab_groups::SavedTabGroupTab& t : after->saved_tabs()) {
            if (t.url() == url) {
              saved_tab_guid = t.saved_tab_guid();
            }
          }
        }
      }
      // Stamp the guid onto the LIVE tab's registry entry so the saved tab is
      // immediately its own materialization and leaves Today (loaded saved
      // row).
      if (saved_tab_guid.is_valid()) {
        SpaceTabRegistry::ForSpace(active_space)
            ->SetSavedGuid(session_id, saved_tab_guid);
      }
      SyncTabsToAllWindows();       // the saved tab leaves the Today list
      SyncSavedTabsToAllWindows();  // and appears as a loaded saved row
      return;
    }
  }
}

void TangentBrowserView::HandleSiteSettingsRequested() {
  content::WebContents* contents = EffectiveActiveWebContents();
  if (!contents) {
    return;
  }
  GURL url = contents->GetLastCommittedURL();
  if (!url.is_valid() || url.is_empty()) {
    return;
  }
  // Anchor under the site-settings button: the top bar's right cluster sits
  // just above the content island's top-right corner. Screen coords via this
  // view's own screen bounds (it spans the window).
  gfx::Rect screen = GetBoundsInScreen();
  gfx::Rect anchor(screen.x() + gpui_content_bounds_.right() - 44,
                   screen.y() + std::max(0, gpui_content_bounds_.y() - 34), 28,
                   28);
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
  Browser* action_browser = browser();
  content::WebContents* web_contents = nullptr;
  if (transplant_controller_ && transplant_controller_->has_transplant() &&
      transplant_controller_->home_browser() &&
      Profile::FromBrowserContext(
          transplant_controller_->transplanted_contents()
              ->GetBrowserContext()) == profile) {
    web_contents = transplant_controller_->transplanted_contents();
    action_browser = transplant_controller_->home_browser();
  } else {
    const DisplayContext display =
        DisplayContextRegistry::GetInstance()->ForViewport(browser());
    if (display.profile == profile && display.owner_browser) {
      action_browser = display.owner_browser;
      web_contents = display.contents;
    }
    if (!web_contents) {
      // An empty mounted space has a logical extension window but no active
      // tab to grant. Never fall back to the viewport shell's unrelated tab.
      VLOG(1) << "Tangent: extension action click ignored — displayed space "
                 "has no active tab";
#if BUILDFLAG(IS_MAC)
      finish_without_popup();
#endif
      return;
    }
  }
  if (!web_contents) {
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
  int tab_id = sessions::SessionTabHelper::IdForTab(web_contents).id();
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
            view->SyncSavedTabsToGpui();
            view->SyncSpacesToGpui();
            view->InvalidateLayout();
          },
          weak_factory_.GetWeakPtr(), sidebar_width));
#endif
}

void TangentBrowserView::HandleSavedTabRemoved(const std::string& saved_id) {
  base::Uuid tab_guid = base::Uuid::ParseLowercase(saved_id);
  if (!tab_guid.is_valid()) {
    return;
  }
  // Saved rows belong to the currently displayed space, which may have been
  // transplanted from a different profile into this window.
  Profile* space_profile = ActiveSpaceProfile();
  tab_groups::TabGroupSyncService* service =
      tab_groups::TabGroupSyncServiceFactory::GetForProfile(space_profile);
  if (!service) {
    return;
  }
  // The public TabGroupSyncService only removes tabs by LocalTabGroupID, and
  // Tangent's saved groups are never open locally ("listed, not loaded").
  // The desktop factory always builds TabGroupSyncServiceImpl, whose model
  // removes by sync guid.
  tab_groups::SavedTabGroupModel* model =
      static_cast<tab_groups::TabGroupSyncServiceImpl*>(service)->GetModel();
  std::string profile_key = space_profile->GetBaseName().AsUTF8Unsafe();
  SpaceRegistry* registry = SpaceRegistry::GetInstance();
  for (const Space& space : registry->spaces()) {
    if (space.profile_key != profile_key || space.saved_group_guid.empty()) {
      continue;
    }
    base::Uuid group_guid = base::Uuid::ParseLowercase(space.saved_group_guid);
    std::optional<tab_groups::SavedTabGroup> group =
        service->GetGroup(group_guid);
    if (!group || !group->ContainsTab(tab_guid)) {
      continue;
    }
    SpaceTabRegistry* tab_registry =
        SpaceTabRegistry::ForSpace(SpaceRegistry::IdToString(space.id));
    const int32_t session_id = tab_registry->SessionIdForSavedGuid(tab_guid);
    if (session_id >= 0) {
      // A loaded saved tab is still a real WebContents. Dragging it back out
      // of Saved must clear the materialization stamp so ResolveAll includes
      // it in Today. An unloaded placeholder has no WebContents to preserve,
      // so remove that registry-only entry altogether.
      if (FindLiveTab(space_profile, session_id).model) {
        tab_registry->SetSavedGuid(session_id, base::Uuid());
      } else {
        tab_registry->Remove(session_id);
      }
    }
    model->RemoveTabFromGroupLocally(group_guid, tab_guid);
    // Removing the last tab deletes the whole group; drop the dangling guid
    // so the next save recreates a fresh group via EnsureSavedGroupForSpace.
    if (!service->GetGroup(group_guid)) {
      registry->SetSpaceSavedGroup(SpaceRegistry::IdToString(space.id),
                                   std::string());
    }
    SyncTabsToAllWindows();
    SyncSavedTabsToAllWindows();
    return;
  }
}

void TangentBrowserView::OnFrameTick() {
#if BUILDFLAG(IS_MAC)
  // Belt-and-braces below the MarkHeadlessHomeBrowser teardown (which stops
  // frame_timer_): a headless home never drives GPUI frames.
  if (headless_home_browser_) {
    return;
  }
  if (gpui_handle_) {
    // HTML5 fullscreen: drive GPUI's chrome-hide off the EFFECTIVE active
    // tab's fullscreen state (own tab, or the transplanted foreign tab).
    // Polling here (a cheap bool) avoids intercepting the Browser fullscreen
    // delegate / FullscreenController state machine.
    content::WebContents* active = EffectiveActiveWebContents();
    bool fs = active && active->IsFullscreen();
    if (fs != last_fullscreen_) {
      last_fullscreen_ = fs;
      WindowSetFullscreenGpuiMac(gpui_handle_, fs);
    }
    // A tab-strip UI invalidation is not guaranteed at the exact loading edge
    // (and is especially unreliable for transplanted contents). Sample the
    // cheap WebContents flag on the cadence we already own and only serialize
    // tabs when it changes. Set the latch first because the fan-out can tick
    // another window synchronously.
    bool loading = active && active->IsLoading();
    if (loading != last_loading_) {
      last_loading_ = loading;
      SyncTabsToAllWindows();
    }
    if (!FrameTickGpuiMac(gpui_handle_)) {
      // The GPUI window is dead (a draw panicked and gpui dropped it).
      // Stop burning 120Hz ticks on it; the log carries the Rust backtrace.
      LOG(ERROR) << "TangentBrowserView: GPUI window reported dead; "
                    "stopping frame timer";
      frame_timer_.Stop();
    }
  }
#endif
}

#if !defined(OFFICIAL_BUILD)
void TangentBrowserView::PollTestInput() {
  // Command file: one op per line, coordinates in view-local (= window)
  // logical px. Ops: "down x y" / "drag x y" / "up x y" / "move x y".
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
    // State snapshot: "dump" — writes the world the fuzzer needs for aimed
    // events (real space/tab uuids, profile keys, window counts, empty
    // state) to /tmp/tangent-test-state.json. Read-only; no UI driving.
    if (parts[0] == "dump") {
      base::DictValue root;
      root.Set("active_space", ActiveSpaceIdString());
      root.Set("empty_state", empty_state_);
      base::ListValue spaces_list;
      SpaceRegistry* registry = SpaceRegistry::GetInstance();
      ProfileManager* profile_manager = g_browser_process->profile_manager();
      base::FilePath user_data_dir;
      base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir);
      for (const Space& space : registry->spaces()) {
        base::DictValue space_dict;
        const std::string space_id = SpaceRegistry::IdToString(space.id);
        space_dict.Set("id", space_id);
        space_dict.Set("profile_key", space.profile_key);
        base::ListValue tab_list;
        // Resolve against the SPACE's own profile (loaded profiles only —
        // unloaded resolves to an empty list, which is itself signal).
        Profile* space_profile =
            profile_manager ? profile_manager->GetProfileByPath(
                                  user_data_dir.Append(space.profile_key))
                            : nullptr;
        if (space_profile) {
          for (const ResolvedTab& resolved :
               SpaceTabRegistry::ForSpace(space_id)->ResolveAll(
                   space_profile)) {
            tab_list.Append(TabUuidStringFromSessionId(resolved.session_id));
          }
        }
        space_dict.Set("profile_loaded", space_profile != nullptr);
        space_dict.Set("tabs", std::move(tab_list));
        spaces_list.Append(std::move(space_dict));
      }
      root.Set("spaces", std::move(spaces_list));
      int browsers = 0;
      int visible = 0;
      for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
        ++browsers;
        BrowserView* view = BrowserView::GetBrowserViewForBrowser(
            window->GetBrowserForMigrationOnly());
        if (view && view->GetWidget() && view->GetWidget()->IsVisible()) {
          ++visible;
        }
      }
      root.Set("browser_count", browsers);
      root.Set("visible_browser_count", visible);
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

void TangentBrowserView::OnInitialized() {
  // The saved-tab store finished loading; the group for the active space may
  // not have existed at InitGpuiBridge time, and the initial push was empty.
  EnsureSavedGroupForSpace(ActiveSpaceProfile(), ActiveSpaceIdString());
  SyncSavedTabsToGpui();
}

void TangentBrowserView::OnWillBeDestroyed() {
  saved_tab_service_observation_.Reset();
}

void TangentBrowserView::HandlePipToggle() {
  PictureInPictureWindowManager* pip_manager =
      PictureInPictureWindowManager::GetInstance();
  if (pip_manager->GetWebContents()) {
    // A PiP window is up (video or document): toggle means dismiss.
    pip_manager->ExitPictureInPicture();
    return;
  }
  content::WebContents* active_contents = EffectiveActiveWebContents();
  if (!active_contents) {
    return;
  }
  // Requires exactly one active player on the session; a no-op otherwise
  // (the renderer round-trip decides asynchronously).
  content::MediaSession::Get(active_contents)->EnterPictureInPicture();
}

void TangentBrowserView::InitGpuiBridge() {
#if BUILDFLAG(IS_MAC)
  // Headless home browsers never run a GPUI instance. The normal creation
  // order marks headless only AFTER Browser::Create returns (AddedToWidget —
  // and therefore this init — fires during Create), so the usual path is the
  // teardown in MarkHeadlessHomeBrowser; this guard covers any init that runs
  // after the mark.
  if (headless_home_browser_) {
    return;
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
    // ~120Hz tick; GPUI internally skips frames with no dirty state.
    frame_timer_.Start(FROM_HERE, base::Hertz(120), this,
                       &TangentBrowserView::OnFrameTick);
    SpaceRegistry* registry = SpaceRegistry::GetInstance();
    registry->EnsureDefaultSpace(browser()->profile());
    // ReconcileProfile asks which space each window shows to assign brand-new
    // tabs to the right partition.
    SpaceTabRegistry::SetWindowSpaceResolver(
        [](BrowserWindowInterface* window) -> std::string {
          if (const InternalBrowserInfo* internal =
                  GetInternalBrowserInfo(window->GetSessionID().id())) {
            // Presenter-created tabs (window.open, restored tabs, generic
            // browser commands) belong to the logical space mounted in that
            // presenter. Never infer their inactive-space ownership from a
            // raw TabStripModel or the process-global active space.
            if (internal->role == InternalBrowserRole::kPresenter) {
              return internal->mounted_space_id;
            }
          }
          BrowserView* view = BrowserView::GetBrowserViewForBrowser(
              window->GetBrowserForMigrationOnly());
          if (auto* tangent_view =
                  views::AsViewClass<TangentBrowserView>(view)) {
            return tangent_view->ActiveSpaceIdString();
          }
          return std::string();
        });
    // The registry can mutate spaces OUTSIDE any GPUI event (today: the
    // profile-deletion rebind, cross-profile-spaces.md rule 4). Fan the
    // change out to every window — posted by the registry, so the world is
    // re-resolved after the deletion notification unwinds (rule 13).
    SpaceRegistry::SetChangedExternallyCallback([]() {
      for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
        if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
            window->IsDeleteScheduled()) {
          continue;
        }
        BrowserView* view = BrowserView::GetBrowserViewForBrowser(
            window->GetBrowserForMigrationOnly());
        if (auto* tangent_view = views::AsViewClass<TangentBrowserView>(view)) {
          // A window displaying a re-bound space settles into that space's
          // (reset, hence empty) partition under its NEW profile.
          tangent_view->UpdateSpaceEmptyState();
          tangent_view->RebindExtensionActionsToDisplayedProfile();
        }
      }
      SyncSpacesToAllWindows();
      SyncTabsToAllWindows();
      SyncSavedTabsToAllWindows();
    });
    // Back the active space (if it belongs to this window's profile) with a
    // SavedTabGroup so "saved tabs" persist + sync.
    EnsureSavedGroupForSpace(ActiveSpaceProfile(), ActiveSpaceIdString());
    // Hi-res favicons (controller shape, like the feature controllers below,
    // but created before the first pushes so the initial tab/saved syncs
    // already schedule their per-host lookups; landed icons re-push).
    favicon_controller_ = std::make_unique<TangentFaviconController>(this);
    SyncTabsToGpui();
    SyncSpacesToGpui();
    SyncSavedTabsToGpui();
    // Startup-empty window (e.g. session restore of an empty window) never
    // hits the OnTabStripModelChanged transition, so make the island
    // transparent here too when it boots with zero tabs.
    if (kTangentNewTabPageDisabled && browser()->tab_strip_model()->empty() &&
        !ghost_active_) {
      empty_state_ = true;
      if (ContentsWebView* contents_web = contents_web_view()) {
        contents_web->SetBackgroundVisible(false);
      }
      {
        base::Time::Exploded exploded;
        base::Time::Now().LocalExplode(&exploded);
        SetLocalHourGpuiMac(gpui_handle_, static_cast<uint8_t>(exploded.hour));
      }
      WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/true);
      WindowOpenPaletteGpuiMac(gpui_handle_, /*mode=*/1);
    }
    // Saved groups may still be loading from the sync DataTypeStore;
    // OnInitialized re-pushes them (AddObserver replays it immediately when
    // the service already finished loading).
    // Saved-tab and reading-list observations are installed together with all
    // other profile-bound services by RebindExtensionActionsToDisplayedProfile
    // below. The viewport Browser's profile is not necessarily displayed.
    // Per-feature controllers (the ReadingListBridge shape: owned here, each
    // holding a raw_ptr back-reference). The account controller observes the
    // profile's IdentityManager + SyncService and pushes the chip once at
    // construction; the downloads controller observes the DownloadManager and
    // warms DownloadHistory. History / palette controllers are passive until
    // their GPUI events arrive.
    account_controller_ = std::make_unique<TangentAccountController>(this);
    downloads_controller_ = std::make_unique<TangentDownloadsController>(this);
    history_controller_ = std::make_unique<TangentHistoryController>(this);
    palette_controller_ =
        std::make_unique<TangentPaletteAutocompleteController>(this);
#if BUILDFLAG(ENABLE_EXTENSIONS)
    // Extension toolbar actions: observe the DISPLAYED space profile's
    // ToolbarActionsModel (== this window's profile at init; re-bound on
    // space switch) so the GPUI strip tracks installs/unloads and badge/icon
    // updates, then push the current set.
    RebindExtensionActionsToDisplayedProfile();
#endif
    VLOG(1) << "TangentBrowserView: GPUI bridge initialized";
  } else {
    LOG(ERROR) << "TangentBrowserView: GPUI bridge init failed; running with "
                  "stock (hidden) chrome UI";
  }
#else
  LOG(WARNING) << "TangentBrowserView: GPUI not implemented for this platform";
#endif
}

}  // namespace tangent
