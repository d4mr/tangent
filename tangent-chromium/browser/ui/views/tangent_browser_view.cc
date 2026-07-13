// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view.h"

#include <algorithm>

#include "base/containers/span.h"
#include "base/functional/bind.h"
#include "base/observer_list.h"
#include "base/no_destructor.h"
#include "base/numerics/byte_conversions.h"
#include "base/files/file_util.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_split.h"
#include "base/task/single_thread_task_runner.h"
#include "base/json/json_reader.h"
#include "base/logging.h"
#include "base/path_service.h"
#include "base/strings/string_util.h"
#include "base/strings/utf_string_conversions.h"
#include "base/trace_event/trace_event.h"
#include "chrome/app/chrome_command_ids.h"
#include "chrome/browser/autocomplete/autocomplete_classifier_factory.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/dom_distiller/tab_utils.h"
#include "chrome/browser/download/download_core_service.h"
#include "chrome/browser/download/download_core_service_factory.h"
#include "chrome/browser/picture_in_picture/picture_in_picture_window_manager.h"
#include "content/public/browser/media_session.h"
#include "chrome/browser/signin/identity_manager_factory.h"
#include "chrome/browser/signin/signin_ui_util.h"
#include "chrome/browser/sync/sync_service_factory.h"
#include "components/dom_distiller/core/url_utils.h"
#include "components/signin/public/base/consent_level.h"
#include "components/signin/public/identity_manager/account_info.h"
#include "components/signin/public/identity_manager/identity_manager.h"
#include "components/signin/public/identity_manager/primary_account_change_event.h"
#include "components/sync/service/sync_service.h"
#include "base/memory/ref_counted_memory.h"
#include "ui/gfx/image/image.h"
#include "base/functional/callback_helpers.h"
#include "chrome/browser/platform_util.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_attributes_entry.h"
#include "chrome/browser/profiles/profile_attributes_storage.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/profiles/profile_window.h"
#include "chrome/browser/tab_group_sync/tab_group_sync_service_factory.h"
#include "chrome/browser/ui/browser.h"
#include "components/saved_tab_groups/internal/saved_tab_group_model.h"
#include "components/saved_tab_groups/internal/tab_group_sync_service_impl.h"
#include "components/saved_tab_groups/public/saved_tab_group.h"
#include "components/saved_tab_groups/public/tab_group_sync_service.h"
#include "components/tab_groups/tab_group_color.h"
#include "ui/base/mojom/menu_source_type.mojom.h"
#include "ui/display/screen.h"
#include "ui/menus/simple_menu_model.h"
#include "ui/views/controls/menu/menu_runner.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/common/chrome_paths.h"
#include "chrome/browser/ui/browser_commands.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "components/omnibox/browser/autocomplete_classifier.h"
#include "components/omnibox/browser/autocomplete_match.h"
#include "chrome/browser/autocomplete/chrome_autocomplete_provider_client.h"
#include "chrome/browser/autocomplete/chrome_autocomplete_scheme_classifier.h"
#include "components/omnibox/browser/autocomplete_controller.h"
#include "components/omnibox/browser/autocomplete_controller_config.h"
#include "components/omnibox/browser/autocomplete_enums.h"
#include "components/omnibox/browser/autocomplete_input.h"
#include "components/omnibox/browser/autocomplete_match_type.h"
#include "components/omnibox/browser/autocomplete_result.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model_observer.h"
#include "chrome/browser/ui/tabs/split_tab_metrics.h"
#include "chrome/browser/ui/views/frame/contents_container_view.h"
#include "chrome/browser/ui/views/frame/multi_contents_view.h"
#include "chrome/browser/ui/views/frame/multi_contents_view_mini_toolbar.h"
#include "components/split_tabs/split_tab_id.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "components/tabs/public/tab_interface.h"
#include "components/zoom/zoom_controller.h"
#include "chrome/browser/ui/views/frame/top_container_view.h"
#include "chrome/browser/ui/views/page_info/page_info_bubble_specification.h"
#include "chrome/browser/ui/views/page_info/page_info_bubble_view.h"
#include "chrome/browser/ui/views/toolbar/toolbar_view.h"
#include "chrome/browser/extensions/extension_action_runner.h"
#include "chrome/browser/extensions/extension_view_host.h"
#include "chrome/browser/extensions/extension_view_host_factory.h"
#include "chrome/browser/ui/extensions/extension_popup_types.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "chrome/browser/ui/views/extensions/extension_popup.h"
#include "extensions/browser/extension_action.h"
#include "extensions/browser/extension_action_manager.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/buildflags/buildflags.h"
#include "extensions/common/extension.h"
#include "extensions/common/extension_set.h"
#include "ui/views/bubble/bubble_anchor.h"
#include "ui/views/bubble/bubble_border.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "base/memory/ref_counted_memory.h"
#include "components/sessions/content/session_tab_helper.h"
#include "content/public/browser/favicon_status.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/browser/reload_type.h"
#include "content/public/browser/render_widget_host_view.h"
#include "content/public/browser/web_contents.h"
#include "content/public/common/page_zoom.h"
#include "url/origin.h"
#include "ui/gfx/geometry/insets.h"
#include "ui/gfx/image/image.h"
#include "ui/views/view_utils.h"
#include "components/url_formatter/url_fixer.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/boosts/boost_registry.h"
#include "tangent/browser/boosts/boost_tab_helper.h"
#include "tangent/browser/notes/notes_registry.h"
#include "base/time/time.h"
#include "chrome/browser/history/history_service_factory.h"
#include "chrome/browser/reading_list/reading_list_model_factory.h"
#include "components/history/core/browser/history_service.h"
#include "components/history/core/browser/history_types.h"
#include "components/keyed_service/core/service_access_type.h"
#include "components/reading_list/core/reading_list_entry.h"
#include "components/reading_list/core/reading_list_model.h"
#include "tangent/browser/reading_list/reading_list_bridge.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/spaces/space_tab_registry.h"
#include "tangent/browser/tangent_features.h"
#include "tangent/browser/ui/views/tangent_browser_view_layout.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "ui/base/cursor/cursor.h"
#include "ui/base/metadata/metadata_impl_macros.h"
#include "ui/base/window_open_disposition.h"
#include "ui/compositor/compositor.h"
#include "ui/compositor/layer.h"
#include "ui/events/event.h"
#include "ui/views/view.h"
#include "ui/views/window/non_client_view.h"

#if BUILDFLAG(IS_MAC)
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#endif

namespace tangent {

namespace {

// Tabs are identified over FFI by 16-byte UUIDs. Chrome tabs have int32
// SessionIDs; embed them in a tagged UUID so both directions are cheap.
std::array<uint8_t, 16> TabUuidFromSessionId(int32_t session_id) {
  std::array<uint8_t, 16> uuid{};
  uuid[0] = 't';
  uuid[1] = 'a';
  uuid[2] = 'b';
  base::span(uuid).subspan<8, 4>().copy_from(
      base::U32ToLittleEndian(static_cast<uint32_t>(session_id)));
  return uuid;
}

// Formats a session id as the tagged-UUID hex string that
// SessionIdFromTabUuidString round-trips (32 hex chars, "746162" prefix, the
// id bytes little-endian at offset 8). Lets command-layer shortcuts reuse the
// GPUI tab-selection/save paths, which take a UUID string. HexEncode yields
// upper-case, but the tag "746162" is all digits and HexStringToSpan accepts
// either case, so the round-trip holds.
std::string TabUuidStringFromSessionId(int32_t session_id) {
  return base::HexEncode(TabUuidFromSessionId(session_id));
}

// Parses "74616200-0000-0000-<hex of session id bytes>" back to a session id.
// Returns -1 when the UUID string is not one of ours.
int32_t SessionIdFromTabUuidString(const std::string& uuid_string) {
  std::string hex;
  hex.reserve(32);
  for (char c : uuid_string) {
    if (c != '-') {
      hex.push_back(c);
    }
  }
  if (hex.size() != 32 || hex.compare(0, 6, "746162") != 0) {
    return -1;
  }
  std::array<uint8_t, 4> id_bytes{};
  if (!base::HexStringToSpan(std::string_view(hex).substr(16, 8), id_bytes)) {
    return -1;
  }
  return static_cast<int32_t>(base::U32FromLittleEndian(id_bytes));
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
};

// Locate the live tab with `session_id` in any TYPE_NORMAL window of `profile`.
// Returns {nullptr, -1} when no live WebContents matches — e.g. an unloaded
// saved-tab placeholder whose materialization was closed.
LiveTabLoc FindLiveTab(Profile* profile, int32_t session_id) {
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->GetProfile() != profile) {
      continue;
    }
    TabStripModel* model = window->GetTabStripModel();
    for (int i = 0; i < model->count(); i++) {
      content::WebContents* contents = model->GetWebContentsAt(i);
      if (contents && !contents->IsBeingDestroyed() &&
          sessions::SessionTabHelper::IdForTab(contents).id() == session_id) {
        return {model, i};
      }
    }
  }
  return {};
}

// Space context-menu command ids. Profile-submenu entries use
// kSpaceMenuProfileBase + n and are resolved via menu_profile_targets_.
enum SpaceMenuCommand {
  kSpaceMenuRename = 1,
  kSpaceMenuChangeIcon,
  kSpaceMenuChangeProfile,
  kSpaceMenuDelete,
  kSpaceMenuProfileBase = 100,
  kGeneralMenuCopyUrl = 900,
  kGeneralMenuFind,
  kGeneralMenuPrint,
  kGeneralMenuPageInfo,
};

std::string DownloadKindLabel(const std::string& mime_type,
                              const base::FilePath& path) {
  if (mime_type == "application/zip" ||
      mime_type == "application/x-zip-compressed") {
    return "Zip Archive";
  }
  if (mime_type == "application/x-apple-diskimage") {
    return "Disk Image";
  }
  if (mime_type == "application/pdf") {
    return "PDF";
  }
  if (base::StartsWith(mime_type, "image/")) {
    return "Image";
  }
  if (base::StartsWith(mime_type, "audio/")) {
    return "Audio";
  }
  if (base::StartsWith(mime_type, "video/")) {
    return "Video";
  }
  if (base::StartsWith(mime_type, "text/")) {
    return "Text";
  }
  // Fallback: uppercase the final extension (".dmg" -> "DMG"). GetTargetFilePath
  // still carries the extension even when the mime type is generic/empty.
  std::string ext = path.FinalExtension();
  if (!ext.empty() && ext[0] == '.') {
    ext.erase(0, 1);
  }
  if (ext.empty()) {
    return "File";
  }
  return base::ToUpperASCII(ext);
}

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
    : BrowserView(browser) {
  LOG(INFO) << "TangentBrowserView: creating (extends BrowserView)";
}

TangentBrowserView::~TangentBrowserView() {
  frame_timer_.Stop();
  if (observed_saved_tab_service_) {
    observed_saved_tab_service_->RemoveObserver(this);
    observed_saved_tab_service_ = nullptr;
  }
  if (observed_download_) {
    observed_download_->RemoveObserver(this);
    observed_download_ = nullptr;
  }
  if (observed_download_manager_) {
    observed_download_manager_->RemoveObserver(this);
    observed_download_manager_ = nullptr;
  }
#if BUILDFLAG(ENABLE_EXTENSIONS)
  if (observed_toolbar_actions_model_) {
    observed_toolbar_actions_model_->RemoveObserver(this);
    observed_toolbar_actions_model_ = nullptr;
  }
#endif
#if BUILDFLAG(IS_MAC)
  if (gpui_handle_) {
    DestroyGpuiBridgeMac(gpui_handle_);
    gpui_handle_ = 0;
  }
#endif
  if (observed_zoom_controller_) {
    observed_zoom_controller_->RemoveObserver(this);
    observed_zoom_controller_ = nullptr;
  }
  // ~BrowserView (runs next) destroys the layout via SetLayoutManager(nullptr)
  // and the child views via RemoveAllChildViews(). Drop our raw_ptr aliases now
  // so they do not dangle across those frees (dangling-raw_ptr detector).
  tangent_layout_ = nullptr;
  gpui_host_ = nullptr;
}

void TangentBrowserView::Layout(PassKey key) {
  TRACE_EVENT0("ui", "TangentBrowserView::Layout");
  // Bypass BrowserView's layout, which assumes its toolbar/tabstrip geometry;
  // our TangentBrowserViewLayout positions everything instead.
  LayoutSuperclass<views::View>(this);
}

void TangentBrowserView::AddedToWidget() {
  BrowserView::AddedToWidget();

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
  if (gpui_handle_ &&
      (gpui_mouse_captured_ || ghost_active_ || sidebar_resizing_ ||
       // Palette open: the GPUI overlay owns the WHOLE window (it floats
       // clickable rows — favorites/saved/commands/archived — over the island),
       // so forward island-region events too. Real clicks already route here
       // via the AppKit mouse-intercept; this also lets the synthetic test
       // harness (which calls OnMouseEvent directly, bypassing AppKit) reach
       // those rows.
       gpui_wants_keys_ ||
       type == ui::EventType::kMouseExited ||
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
      (ghost_active_ || sidebar_resizing_ ||
       !gpui_content_bounds_.Contains(event.location()))) {
    ForwardMouseEventGpuiMac(gpui_handle_, event);
    return;
  }
#endif
  BrowserView::OnMouseMoved(event);
}

ui::Cursor TangentBrowserView::GetCursor(const ui::MouseEvent& event) {
#if BUILDFLAG(IS_MAC)
  // RootView re-asserts the views-side cursor after every mouse move, which
  // stomps whatever GPUI set natively; answer for the sidebar-resize handle
  // (±3px around the content island's left edge, below the URL bar), and
  // while a drag is live so the cursor holds over web content.
  const int handle_x = gpui_content_bounds_.x();
  int dx = event.location().x() - handle_x;
  if (dx < 0) {
    dx = -dx;
  }
  if (sidebar_resizing_ ||
      (handle_x > 0 && dx <= 3 &&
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

void TangentBrowserView::OnTabStripModelChanged(
    TabStripModel* tab_strip_model,
    const TabStripModelChange& change,
    const TabStripSelectionChange& selection) {
  BrowserView::OnTabStripModelChanged(tab_strip_model, change, selection);
  if (ghost_active_ && !tab_strip_model->empty()) {
    ClearGhostMode();
  }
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
  // No-NTP empty state: closing the last tab keeps this window open (see
  // tangent::ShouldKeepEmptyWindowOpen); mark it empty and offer the New-tab
  // palette instead of spawning an NTP. A non-empty strip clears the flag.
  // Ghost mode owns its own empty surface, so leave it alone.
  if (gpui_handle_ && kTangentNewTabPageDisabled) {
    if (tab_strip_model->empty()) {
      if (!ghost_active_) {
        empty_state_ = true;
        // The empty island has no web content, but the active ContentsWebView
        // still paints an OPAQUE solid-color background layer that fills the
        // transparent GPUI content hole and blocks the desktop showthrough.
        // Make it transparent so GPUI's frost composites over the see-through
        // window (SetBackgroundVisible(false) sets the layer color to
        // SK_ColorTRANSPARENT, which also clears fills_bounds_opaquely).
        if (ContentsWebView* contents_web = contents_web_view()) {
          contents_web->SetBackgroundVisible(false);
        }
        {
          // Time-aware empty-state greeting: push the local hour so GPUI shows
          // morning/afternoon/evening/late-night.
          base::Time::Exploded exploded;
          base::Time::Now().LocalExplode(&exploded);
          SetLocalHourGpuiMac(gpui_handle_,
                              static_cast<uint8_t>(exploded.hour));
        }
        WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/true);
        WindowOpenPaletteGpuiMac(gpui_handle_, /*mode=*/1);  // NewTab
      }
    } else {
      WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/false);
      // The empty-state palette is non-dismissable (it IS the page); once a
      // real tab exists again (palette submit, saved-tab open, favorite
      // click), retire it so the page is immediately usable. Gated on the
      // transition so ordinary palette use is never force-closed by
      // background tab inserts.
      if (empty_state_) {
        empty_state_ = false;
        // Restore the opaque content backdrop now that a real tab exists.
        if (ContentsWebView* contents_web = contents_web_view()) {
          contents_web->SetBackgroundVisible(true);
        }
        WindowClosePaletteGpuiMac(gpui_handle_);
      }
    }
  }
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
      FROM_HERE, base::BindOnce(
                     [](base::WeakPtr<TangentBrowserView> view) {
                       if (!view) {
                         return;
                       }
                       SpaceTabRegistry::ReconcileProfile(
                           view->browser()->profile());
                       SyncTabsToAllWindows();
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
    case IDC_BOOKMARK_THIS_TAB:
      if (content::WebContents* active = GetActiveWebContents()) {
        HandleTabSaveRequested(TabUuidStringFromSessionId(
                                   sessions::SessionTabHelper::IdForTab(active)
                                       .id()),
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
  SetGpuiMouseInterceptMac(gpui_handle_,
                           gpui_wants_keys_ || sidebar_resizing_);
#endif
}

void TangentBrowserView::SetGpuiContentBounds(const gfx::Rect& bounds,
                                              int corner_radius) {
  gpui_content_bounds_ = bounds;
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
  return GetActiveWebContents();
}

void TangentBrowserView::OnGpuiEvent(const std::string& event_json) {
  std::optional<base::Value> parsed = base::JSONReader::Read(event_json, base::JSON_PARSE_RFC);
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

  if (*type == "palette_opened") {
    gpui_wants_keys_ = true;
    // Steal keyboard focus from the web contents: key events only reach the
    // views tree (and OnKeyEvent's GPUI forwarding) when a views view is
    // focused, not while the renderer is first responder.
    if (gpui_host_) {
      gpui_host_->RequestFocus();
    }
    UpdateGpuiMouseIntercept();
  } else if (*type == "palette_closed") {
    gpui_wants_keys_ = false;
    StopPaletteAutocomplete();
    UpdateGpuiMouseIntercept();
    if (content::WebContents* active_contents =
            browser()->tab_strip_model()->GetActiveWebContents()) {
      active_contents->Focus();
    }
  } else if (*type == "palette_query") {
    // GPUI pushes the current palette input on every keystroke; run the
    // omnibox autocomplete stack and stream suggestions back.
    if (const std::string* input = event.FindString("input")) {
      HandlePaletteQuery(*input);
    }
  } else if (*type == "palette_suggestion_chosen") {
    // The user picked an autocomplete row: navigate to its exact destination
    // URL (no re-classification). Optional "target" mirrors navigate:
    // "new_tab" opens a tab, anything else loads in the current tab.
    if (const std::string* url = event.FindString("url")) {
      const std::string* target = event.FindString("target");
      HandlePaletteSuggestionChosen(target ? *target : std::string("current"),
                                    *url);
    }
  } else if (*type == "tab_selected") {
    if (const std::string* tab_id = event.FindString("tab_id")) {
      HandleTabSelected(*tab_id);
    }
  } else if (*type == "space_selected") {
    if (const std::string* space_id = event.FindString("space_id")) {
      HandleSpaceSelected(*space_id);
    }
  } else if (*type == "tab_closed") {
    if (const std::string* tab_id = event.FindString("tab_id")) {
      HandleTabClosed(*tab_id);
    }
  } else if (*type == "tab_archived") {
    // {"type":"tab_archived","tab_id":"<uuid>"} — snapshot + close (recoverable).
    if (const std::string* tab_id = event.FindString("tab_id")) {
      HandleTabArchived(*tab_id);
    }
  } else if (*type == "tab_reopen_archived") {
    // {"type":"tab_reopen_archived","index":N} — re-open the Nth archived tab.
    if (std::optional<int> index = event.FindInt("index")) {
      if (*index >= 0) {
        HandleReopenArchived(static_cast<size_t>(*index));
      }
    }
  } else if (*type == "tab_bring_back") {
    if (const std::string* tab_id = event.FindString("tab_id")) {
      // Same move machinery: finds the tab in the window that took it and
      // moves it back here (which also clears the ghost via the model
      // observer).
      HandleTabSelected(*tab_id);
    }
  } else if (*type == "space_create_requested") {
    HandleCreateSpace();
  } else if (*type == "space_menu_requested") {
    if (const std::string* space_id = event.FindString("space_id")) {
      ShowSpaceContextMenu(*space_id);
    }
  } else if (*type == "tab_save_requested") {
    if (const std::string* tab_id = event.FindString("tab_id")) {
      HandleTabSaveRequested(*tab_id, event.FindInt("index"));
    }
  } else if (*type == "saved_tab_open") {
    if (const std::string* url = event.FindString("url")) {
      HandleSavedTabOpen(*url);
    }
  } else if (*type == "saved_tab_activated") {
    const std::string* saved_id = event.FindString("saved_id");
    const std::string* url = event.FindString("url");
    if (saved_id) {
      HandleSavedTabActivated(*saved_id, url ? *url : std::string());
    }
  } else if (*type == "saved_tab_unloaded") {
    if (const std::string* saved_id = event.FindString("saved_id")) {
      HandleSavedTabUnloaded(*saved_id);
    }
  } else if (*type == "saved_tab_removed") {
    if (const std::string* saved_id = event.FindString("saved_id")) {
      HandleSavedTabRemoved(*saved_id);
    }
  } else if (*type == "reading_list_add") {
    // Save the window's active tab (its own profile) to the reading list.
    HandleReadingListAdd();
  } else if (*type == "reading_list_open") {
    if (const std::string* url = event.FindString("url")) {
      HandleReadingListOpen(*url);
    }
  } else if (*type == "reading_list_remove") {
    if (const std::string* url = event.FindString("url")) {
      HandleReadingListRemove(*url);
    }
  } else if (*type == "reading_list_mark_read") {
    const std::string* url = event.FindString("url");
    std::optional<bool> read = event.FindBool("read");
    if (url && read) {
      HandleReadingListMarkRead(*url, *read);
    }
  } else if (*type == "space_theme_changed") {
    const std::string* space_id = event.FindString("space_id");
    const base::ListValue* colors = event.FindList("colors");
    std::optional<double> grain = event.FindDouble("grain");
    std::optional<int> appearance = event.FindInt("appearance");
    if (space_id) {
      std::vector<std::string> color_strings;
      if (colors) {
        for (const base::Value& color : *colors) {
          if (color.is_string()) {
            color_strings.push_back(color.GetString());
          }
        }
      }
      SpaceRegistry::GetInstance()->SetSpaceTheme(
          *space_id, color_strings, grain.value_or(0.0),
          appearance.value_or(0));
      SyncSpacesToAllWindows();
    }
  } else if (*type == "space_renamed") {
    const std::string* space_id = event.FindString("space_id");
    const std::string* name = event.FindString("name");
    if (space_id && name) {
      SpaceRegistry::GetInstance()->RenameSpace(*space_id, *name);
      SyncSpacesToAllWindows();
    }
  } else if (*type == "tab_rename_requested") {
    // GPUI tab context-menu "Rename" click: open the inline editor seeded with
    // this tab's current effective title. Mirrors kSpaceMenuRename's focus
    // handoff. GPUI replies with {"type":"tab_renamed", tab_id, name} on commit
    // and {"type":"rename_ended"} on commit/cancel/blur (rename_ended is shared
    // with space rename — handled below).
    if (const std::string* tab_id = event.FindString("tab_id")) {
      if (SessionIdFromTabUuidString(*tab_id) != -1) {
        BeginTabRenameGpuiMac(gpui_handle_, *tab_id);
        // Steal keyboard focus so the user can type the new name: key events
        // only reach OnKeyEvent's GPUI forwarding while a views view is focused.
        gpui_wants_keys_ = true;
        if (gpui_host_) {
          gpui_host_->RequestFocus();
        }
        UpdateGpuiMouseIntercept();
      }
    }
  } else if (*type == "tab_renamed") {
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
  } else if (*type == "rename_ended") {
    // Mirror palette_closed's focus handoff (there is no palette autocomplete
    // to stop here): the inline rename editor closed (commit/cancel/blur), so
    // return key routing + focus to the active web contents.
    gpui_wants_keys_ = false;
    UpdateGpuiMouseIntercept();
    if (content::WebContents* active_contents =
            browser()->tab_strip_model()->GetActiveWebContents()) {
      active_contents->Focus();
    }
  } else if (*type == "space_icon_changed") {
    const std::string* space_id = event.FindString("space_id");
    const std::string* value = event.FindString("value");
    if (space_id && value) {
      SpaceRegistry::GetInstance()->SetSpaceIcon(*space_id, *value);
      SyncSpacesToAllWindows();
    }
  } else if (*type == "space_reordered") {
    const std::string* space_id = event.FindString("space_id");
    std::optional<int> new_index = event.FindInt("index");
    if (space_id && new_index) {
      SpaceRegistry::GetInstance()->MoveSpace(
          *space_id, static_cast<size_t>(std::max(0, *new_index)));
      SyncSpacesToAllWindows();
    }
  } else if (*type == "sidebar_resize_started") {
    sidebar_resizing_ = true;
    UpdateGpuiMouseIntercept();
  } else if (*type == "sidebar_resize_ended") {
    sidebar_resizing_ = false;
    UpdateGpuiMouseIntercept();
  } else if (*type == "navigate") {
    const std::string* target = event.FindString("target");
    const std::string* input = event.FindString("input");
    if (target && input) {
      HandleNavigate(*target, *input);
    }
  } else if (*type == "nav_back") {
    if (chrome::CanGoBack(browser())) {
      chrome::GoBack(browser(), WindowOpenDisposition::CURRENT_TAB);
    }
  } else if (*type == "nav_forward") {
    if (chrome::CanGoForward(browser())) {
      chrome::GoForward(browser(), WindowOpenDisposition::CURRENT_TAB);
    }
  } else if (*type == "nav_reload") {
    chrome::Reload(browser(), WindowOpenDisposition::CURRENT_TAB);
  } else if (*type == "zoom_reset") {
    // Click on the GPUI per-site zoom indicator resets the active tab to 100%
    // (Cmd+0 equivalent). Chromium persists the reset per-host via HostZoomMap.
    chrome::Zoom(browser(), content::PAGE_ZOOM_RESET);
  } else if (*type == "reader_toggle") {
    // Reader mode: distill the active tab into the chrome-distiller:// reading
    // view, or exit back to the article. Operates on the EFFECTIVE active
    // contents so a transplanted cross-profile tab toggles correctly (mirror
    // nav_back/nav_forward, but those key off browser(); reader must not).
    if (content::WebContents* wc = EffectiveActiveWebContents()) {
      if (dom_distiller::url_utils::IsDistilledPage(wc->GetVisibleURL())) {
        // Exit: prefer Back (the enter was a normal navigation, so the article
        // is the prior entry); otherwise reconstruct + load the original URL.
        content::NavigationController& controller = wc->GetController();
        if (controller.CanGoBack()) {
          controller.GoBack();
        } else {
          GURL original =
              dom_distiller::url_utils::GetOriginalUrlFromDistillerUrl(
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
  } else if (*type == "haptic") {
    if (const std::string* pattern = event.FindString("pattern")) {
      PerformHapticGpuiMac(*pattern);
    }
  } else if (*type == "tab_reordered") {
    const std::string* tab_id = event.FindString("tab_id");
    std::optional<int> to_index = event.FindInt("to_index");
    if (tab_id && to_index) {
      HandleTabReordered(*tab_id, *to_index);
    }
  } else if (*type == "tab_pin_toggled") {
    if (const std::string* tab_id = event.FindString("tab_id")) {
      HandleTabPinToggled(*tab_id);
    }
  } else if (*type == "tab_mute_toggled") {
    if (const std::string* tab_id = event.FindString("tab_id")) {
      HandleTabMuteToggled(*tab_id);
    }
  } else if (*type == "split_create") {
    // Split the ACTIVE tab with `other` (a tab uuid the sidebar already uses).
    if (const std::string* other = event.FindString("other")) {
      HandleSplitCreate(*other);
    }
  } else if (*type == "split_resize") {
    // GPUI owns the divider handle; it reports the new start-pane ratio (0..1).
    if (std::optional<double> ratio = event.FindDouble("ratio")) {
      HandleSplitResize(*ratio);
    }
  } else if (*type == "split_close") {
    HandleSplitClose();
  } else if (*type == "site_menu_requested") {
    ShowGeneralMenu();
  } else if (*type == "site_settings_requested") {
    HandleSiteSettingsRequested();
  } else if (*type == "extension_action_clicked") {
    // {"type":"extension_action_clicked","id":"<action id>","x":..,"y":..,
    //  "w":..,"h":..} — x/y/w/h are the clicked button's window-local
    // LOGICAL-px rect (same basis as gpui_content_bounds_); forwarded so the
    // popup anchors directly under the button. A repeat click on the same id
    // toggles the popup shut (see HandleExtensionActionClicked).
    if (const std::string* id = event.FindString("id")) {
      gfx::Rect button_rect(
          static_cast<int>(event.FindDouble("x").value_or(0)),
          static_cast<int>(event.FindDouble("y").value_or(0)),
          static_cast<int>(event.FindDouble("w").value_or(0)),
          static_cast<int>(event.FindDouble("h").value_or(0)));
      HandleExtensionActionClicked(*id, button_rect);
    }
  } else if (*type == "extension_popup_close") {
    // GPUI forwards Escape (and outside-clicks on the action strip) as this
    // event. The popup has set_close_on_deactivate(false) and only self-closes
    // on cross-widget activation, which synthetic input never triggers, so we
    // close it here — mirrors palette_closed / rename_ended / history_closed.
    CloseExtensionPopup();
  } else if (*type == "download_clicked") {
    HandleDownloadClicked();
  } else if (*type == "boost_editor_requested") {
    // GPUI 'Boost this site': open the CSS editor seeded with the active
    // origin's current boost (empty css / enabled=true when none exists).
#if BUILDFLAG(IS_MAC)
    if (gpui_handle_) {
      if (content::WebContents* wc = EffectiveActiveWebContents()) {
        std::string origin =
            url::Origin::Create(wc->GetLastCommittedURL()).Serialize();
        if (!origin.empty() && origin != "null") {
          std::string css;
          bool enabled = true;
          if (const Boost* boost =
                  BoostRegistry::GetInstance()->FindByOrigin(origin)) {
            css = boost->css;
            enabled = boost->enabled;
          }
          OpenBoostEditorGpuiMac(gpui_handle_, origin, css, enabled);
          // Route keys + intercept island mouse to GPUI so the CSS field is
          // typable and the panel's buttons are clickable (mirrors
          // palette_opened; GPUI emits rename_ended on close to release).
          gpui_wants_keys_ = true;
          if (gpui_host_) {
            gpui_host_->RequestFocus();
          }
          UpdateGpuiMouseIntercept();
        }
      }
    }
#endif
  } else if (*type == "boost_saved") {
    // {"type":"boost_saved","origin":..,"css":..,"enabled":..} — persist and
    // re-inject the active tab so the edit shows without a reload. (Phase 1 is
    // CSS-only; js is left empty.)
    const std::string* origin = event.FindString("origin");
    const std::string* css = event.FindString("css");
    std::optional<bool> enabled = event.FindBool("enabled");
    if (origin) {
      BoostRegistry::GetInstance()->SetBoost(
          *origin, css ? *css : std::string(), std::string(),
          enabled.value_or(true));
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
  } else if (*type == "boost_toggled") {
    // {"type":"boost_toggled","origin":..,"enabled":..} — flip enabled. Enabling
    // re-injects live; disabling reloads (the injected <style> persists in the
    // DOM until the document is torn down).
    const std::string* origin = event.FindString("origin");
    std::optional<bool> enabled = event.FindBool("enabled");
    if (origin && enabled) {
      BoostRegistry::GetInstance()->SetEnabled(*origin, *enabled);
      if (content::WebContents* wc = EffectiveActiveWebContents()) {
        if (*enabled) {
          if (BoostTabHelper* helper = BoostTabHelper::FromWebContents(wc)) {
            helper->ReinjectActive();
          } else {
            wc->GetController().Reload(content::ReloadType::NORMAL,
                                       /*check_for_repost=*/false);
          }
        } else {
          wc->GetController().Reload(content::ReloadType::NORMAL,
                                     /*check_for_repost=*/false);
        }
      }
    }
  } else if (*type == "boost_deleted") {
    // {"type":"boost_deleted","origin":..} — drop the boost entirely (Boosts
    // library "remove"). Reload the active tab when its origin matches so the
    // injected <style> is gone without a manual refresh, then re-push the list.
    if (const std::string* origin = event.FindString("origin")) {
      BoostRegistry::GetInstance()->RemoveBoost(*origin);
      if (content::WebContents* wc = EffectiveActiveWebContents()) {
        if (url::Origin::Create(wc->GetLastCommittedURL()).Serialize() ==
            *origin) {
          wc->GetController().Reload(content::ReloadType::NORMAL,
                                     /*check_for_repost=*/false);
        }
      }
      PushBoostsToGpui();
    }
  } else if (*type == "note_create") {
    // Fresh empty note in the active space; SyncNotesToGpui + open the new note.
    HandleNoteCreate();
  } else if (*type == "note_open") {
    // Notification only (GPUI recency bookkeeping); no host response needed.
  } else if (*type == "note_focus_requested") {
    // GPUI opened a note panel locally (row click) and needs keys + island
    // mouse routed to it — the boost/create key-grab, without opening a panel.
#if BUILDFLAG(IS_MAC)
    if (gpui_handle_) {
      gpui_wants_keys_ = true;
      if (gpui_host_) {
        gpui_host_->RequestFocus();
      }
      UpdateGpuiMouseIntercept();
    }
#endif
  } else if (*type == "note_save") {
    const std::string* id = event.FindString("id");
    const std::string* title = event.FindString("title");
    const std::string* body = event.FindString("body");
    if (id) {
      HandleNoteSave(*id, title ? *title : std::string(),
                     body ? *body : std::string());
    }
  } else if (*type == "note_delete") {
    const std::string* id = event.FindString("id");
    if (id) {
      HandleNoteDelete(*id);
    }
  } else if (*type == "account_signin") {
    // Signed-out chip click, or the "sync paused — sign in again" row: open a
    // real Chrome sign-in / re-auth surface for this window's profile. The
    // eventual account push flips the chip (no optimistic state here).
    HandleAccountSignin();
  } else if (*type == "account_settings") {
    // "Account settings" row / sync-error row: open chrome://settings/people in
    // a new tab of this window's profile.
    HandleAccountSettings();
  } else if (*type == "history_opened") {
    // History browse panel opened: grab keys + island mouse (mirror
    // note_focus_requested), then run the initial empty-query fetch.
#if BUILDFLAG(IS_MAC)
    if (gpui_handle_) {
      gpui_wants_keys_ = true;
      if (gpui_host_) {
        gpui_host_->RequestFocus();
      }
      UpdateGpuiMouseIntercept();
    }
#endif
    HandleHistoryQuery(std::string());
  } else if (*type == "history_closed") {
    // Panel closed: release keys (mirror rename_ended / palette_closed) and
    // cancel any in-flight HistoryService query (the StopPaletteAutocomplete
    // precedent). Focus returns to the active web contents, never a note.
    gpui_wants_keys_ = false;
    history_task_tracker_.TryCancelAll();
    UpdateGpuiMouseIntercept();
    if (content::WebContents* active_contents =
            browser()->tab_strip_model()->GetActiveWebContents()) {
      active_contents->Focus();
    }
  } else if (*type == "history_query") {
    if (const std::string* text = event.FindString("text")) {
      HandleHistoryQuery(*text);
    }
  } else if (*type == "history_open") {
    if (const std::string* url = event.FindString("url")) {
      HandleHistoryOpen(*url);
    }
  } else if (*type == "history_delete") {
    if (const std::string* url = event.FindString("url")) {
      HandleHistoryDelete(*url);
    }
  } else if (*type == "downloads_opened") {
    // Downloads library panel opened: grab keys + island mouse (mirror
    // history_opened / note_focus_requested), then push the full list.
#if BUILDFLAG(IS_MAC)
    if (gpui_handle_) {
      gpui_wants_keys_ = true;
      if (gpui_host_) {
        gpui_host_->RequestFocus();
      }
      UpdateGpuiMouseIntercept();
    }
#endif
    HandleDownloadsQuery(std::string());
    // The library surface also hosts the Boosts panel; push its list on open.
    PushBoostsToGpui();
  } else if (*type == "downloads_closed") {
    // Panel closed: release keys (mirror history_closed). GetAllDownloads is
    // synchronous, so there is no in-flight query to cancel. Focus returns to
    // the active web contents.
    gpui_wants_keys_ = false;
    UpdateGpuiMouseIntercept();
    if (content::WebContents* active_contents =
            browser()->tab_strip_model()->GetActiveWebContents()) {
      active_contents->Focus();
    }
  } else if (*type == "downloads_query") {
    if (const std::string* query = event.FindString("query")) {
      HandleDownloadsQuery(*query);
    }
  } else if (*type == "downloads_open") {
    if (std::optional<int> id = event.FindInt("id")) {
      HandleDownloadsOpen(static_cast<uint32_t>(*id));
    }
  } else if (*type == "downloads_remove") {
    if (std::optional<int> id = event.FindInt("id")) {
      HandleDownloadsRemove(static_cast<uint32_t>(*id));
    }
  } else if (*type == "pip_toggle") {
    // Palette "Picture in Picture": pop the active tab's playing video into
    // the native PiP window, or dismiss an open one. MediaSession's manual
    // enter path needs no JS gesture (the media-controls button's own route,
    // media_session_impl.cc:1299) and works with the native chrome
    // suppressed — VideoOverlayWindowViews is its own top-level Widget.
    HandlePipToggle();
  } else {
    LOG(INFO) << "TangentBrowserView: unhandled GPUI event: " << event_json;
  }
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
  size_t index = visible_index < 0 ? total - 1
                                   : static_cast<size_t>(visible_index);
  if (index >= total) {
    return;
  }
  int32_t session_id =
      index < pinned.size() ? pinned[index] : regular[index - pinned.size()];
  HandleTabSelected(TabUuidStringFromSessionId(session_id));
}

void TangentBrowserView::HandleTabSelected(const std::string& tab_id) {
  int32_t session_id = SessionIdFromTabUuidString(tab_id);
  if (session_id < 0) {
    return;
  }

  // Foreign space shown (cross-profile transplant): the selected tab lives in
  // the foreign profile's hidden home browser. Cross-profile Detach/Append is
  // rejected by TabStripModel, so instead activate the tab in ITS OWN model and
  // transplant that contents into this visible window (replacing the current
  // transplant). No move happens; tab ORDER stays owned by the registry.
  Profile* space_profile = ActiveSpaceProfile();
  if (space_profile != browser()->profile()) {
    std::array<uint8_t, 16> space_bytes{};
    if (std::optional<Space> space =
            SpaceRegistry::GetInstance()->FindSpace(ActiveSpaceIdString())) {
      space_bytes = space->id;
    }
    for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
      if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
          window->GetProfile() != space_profile) {
        continue;
      }
      TabStripModel* model = window->GetTabStripModel();
      for (int i = 0; i < model->count(); i++) {
        content::WebContents* contents = model->GetWebContentsAt(i);
        if (!contents || sessions::SessionTabHelper::IdForTab(contents).id() !=
                             session_id) {
          continue;
        }
        model->ActivateTabAt(i);
        if (transplant_controller_) {
          transplant_controller_->Attach(
              contents, window->GetBrowserForMigrationOnly(), space_bytes);
        }
        SyncSpacesToGpui();
        SyncTabsToGpui();
        return;
      }
    }
    return;
  }

  TabStripModel* own_model = browser()->tab_strip_model();
  for (int i = 0; i < own_model->count(); i++) {
    content::WebContents* contents = own_model->GetWebContentsAt(i);
    if (contents && sessions::SessionTabHelper::IdForTab(contents).id() ==
                        session_id) {
      own_model->ActivateTabAt(i);
      return;
    }
  }

  for (BrowserWindowInterface* other : GetAllBrowserWindowInterfaces()) {
    if (other->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        other->GetProfile() != browser()->profile() ||
        other->GetBrowserForMigrationOnly() == browser()) {
      continue;
    }
    TabStripModel* other_model = other->GetTabStripModel();
    for (int i = 0; i < other_model->count(); i++) {
      content::WebContents* contents = other_model->GetWebContentsAt(i);
      if (!contents || sessions::SessionTabHelper::IdForTab(contents).id() !=
                           session_id) {
        continue;
      }
      // Taking the donor's ACTIVE tab: the donor stays open as a ghost viewport
      // ("open in another window" + bring-back) rather than auto-activating a
      // random neighbor. Last-tab is a subset of active-tab, so the empty-donor
      // ghost is preserved. The tab keeps its session id across Detach/Append,
      // so its registry slot never moves — order is owned by the registry, not
      // by which window hosts the tab.
      if (i == other_model->active_index()) {
        BrowserView* donor_view = BrowserView::GetBrowserViewForBrowser(
            other->GetBrowserForMigrationOnly());
        if (auto* donor =
                views::AsViewClass<TangentBrowserView>(donor_view)) {
          donor->EnterGhostMode(
              tab_id, base::UTF16ToUTF8(contents->GetTitle()));
        }
      }
      std::unique_ptr<tabs::TabModel> detached =
          other_model->DetachTabAtForInsertion(i);
      own_model->AppendTab(std::move(detached), /*foreground=*/true);
      return;
    }
  }
}

void TangentBrowserView::HandleNavigate(const std::string& target,
                                        const std::string& input) {
  // Classify like the omnibox: URLs navigate, everything else searches with
  // the default engine.
  GURL url;
  if (AutocompleteClassifier* classifier =
          AutocompleteClassifierFactory::GetForProfile(browser()->profile())) {
    AutocompleteMatch match;
    classifier->Classify(base::UTF8ToUTF16(input), /*prefer_keyword=*/false,
                         /*allow_exact_keyword_match=*/false,
                         metrics::OmniboxEventProto::OTHER, &match, nullptr);
    url = match.destination_url;
  }
  if (!url.is_valid()) {
    url = url_formatter::FixupURL(input, std::string());
  }
  if (!url.is_valid()) {
    return;
  }

  if (target == "new_tab") {
    if (transplant_controller_ && transplant_controller_->has_transplant()) {
      // A foreign space is shown: open the new tab in its home (foreign-
      // profile) Browser and re-transplant it, so the URL lands in the correct
      // profile rather than this window's.
      transplant_controller_->OpenInNewTab(url);
      SyncTabsToGpui();
      return;
    }
    chrome::AddTabAt(browser(), url, /*index=*/-1, /*foreground=*/true);
    return;
  }

  if (transplant_controller_ && transplant_controller_->has_transplant()) {
    // Current-tab navigation targets the transplanted foreign contents.
    transplant_controller_->LoadInCurrent(url);
    SyncTabsToGpui();
    return;
  }
  browser()->OpenGURL(url, WindowOpenDisposition::CURRENT_TAB);
}

void TangentBrowserView::HandlePaletteQuery(const std::string& input) {
  Profile* profile = browser()->profile();
  if (!profile) {
    return;
  }
  // Empty input: no query to run. Tangent's palette shows its own open-tab
  // matches while empty, so just stop + clear any prior suggestions.
  if (input.empty()) {
    StopPaletteAutocomplete();
    return;
  }

  // Lazily build the omnibox stack for this window's profile (same
  // construction the profile-keyed AutocompleteClassifier uses). Owned +
  // observed: OnResultChanged pushes results as they land.
  if (!palette_autocomplete_controller_) {
    palette_autocomplete_controller_ = std::make_unique<AutocompleteController>(
        std::make_unique<ChromeAutocompleteProviderClient>(profile),
        AutocompleteControllerConfig{
            .provider_types =
                AutocompleteClassifier::DefaultOmniboxProviders()});
    palette_autocomplete_controller_->AddObserver(this);
  }

  AutocompleteInput autocomplete_input(
      base::UTF8ToUTF16(input), metrics::OmniboxEventProto::OTHER,
      ChromeAutocompleteSchemeClassifier(profile));
  // The palette is a fresh surface, not inline-editing a URL field: never
  // inline-autocomplete the typed text.
  autocomplete_input.set_prevent_inline_autocomplete(true);
  autocomplete_input.set_focus_type(
      metrics::OmniboxFocusType::INTERACTION_DEFAULT);
  // Give providers the page context (used by some scoring / dedup paths).
  if (content::WebContents* contents = EffectiveActiveWebContents()) {
    const GURL& current = contents->GetLastCommittedURL();
    if (current.is_valid()) {
      autocomplete_input.set_current_url(current);
      autocomplete_input.set_current_title(contents->GetTitle());
    }
  }
  // Start() calls OnResultChanged synchronously at least once (history/URL/
  // what-you-typed), then again as async search suggestions arrive.
  palette_autocomplete_controller_->Start(autocomplete_input);
}

void TangentBrowserView::OnResultChanged(AutocompleteController* controller,
                                         bool default_match_changed) {
  PushPaletteSuggestions();
}

void TangentBrowserView::PushPaletteSuggestions() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_ || !palette_autocomplete_controller_) {
    return;
  }
  std::vector<GpuiPaletteSuggestion> suggestions;
  for (const AutocompleteMatch& match :
       palette_autocomplete_controller_->result()) {
    if (suggestions.size() >= 6) {
      break;
    }
    if (!match.destination_url.is_valid()) {
      continue;
    }
    GpuiPaletteSuggestion suggestion;
    uint8_t kind;
    switch (match.type) {
      case AutocompleteMatchType::HISTORY_URL:
      case AutocompleteMatchType::HISTORY_TITLE:
      case AutocompleteMatchType::HISTORY_BODY:
      case AutocompleteMatchType::HISTORY_KEYWORD:
      case AutocompleteMatchType::HISTORY_CLUSTER:
      case AutocompleteMatchType::HISTORY_EMBEDDINGS:
        kind = 2;  // history
        break;
      default:
        kind = AutocompleteMatch::IsSearchType(match.type) ? 1 : 0;
        break;
    }
    suggestion.kind = kind;
    // Title: search rows show the query text (contents); url/history rows show
    // the page title (description) when present, else the URL text (contents).
    const std::u16string& title =
        (kind != 1 && !match.description.empty()) ? match.description
                                                  : match.contents;
    suggestion.title = base::UTF16ToUTF8(title);
    suggestion.url = match.destination_url.spec();
    suggestions.push_back(std::move(suggestion));
  }
  SetPaletteSuggestionsGpuiMac(gpui_handle_, suggestions);
#endif
}

void TangentBrowserView::HandlePaletteSuggestionChosen(
    const std::string& target,
    const std::string& url) {
  GURL destination(url);
  if (!destination.is_valid()) {
    destination = url_formatter::FixupURL(url, std::string());
  }
  if (!destination.is_valid()) {
    return;
  }
  StopPaletteAutocomplete();

  if (target == "new_tab") {
    if (transplant_controller_ && transplant_controller_->has_transplant()) {
      transplant_controller_->OpenInNewTab(destination);
      SyncTabsToGpui();
      return;
    }
    chrome::AddTabAt(browser(), destination, /*index=*/-1, /*foreground=*/true);
    return;
  }

  if (transplant_controller_ && transplant_controller_->has_transplant()) {
    transplant_controller_->LoadInCurrent(destination);
    SyncTabsToGpui();
    return;
  }
  browser()->OpenGURL(destination, WindowOpenDisposition::CURRENT_TAB);
}

void TangentBrowserView::StopPaletteAutocomplete() {
  if (palette_autocomplete_controller_) {
    // kClobbered: stop all providers AND clear results (the palette is gone).
    palette_autocomplete_controller_->Stop(AutocompleteStopReason::kClobbered);
  }
#if BUILDFLAG(IS_MAC)
  if (gpui_handle_) {
    SetPaletteSuggestionsGpuiMac(gpui_handle_, {});
  }
#endif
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
      if (!contents || sessions::SessionTabHelper::IdForTab(contents).id() !=
                           session_id) {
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
      model->CloseWebContentsAt(
          i, TabCloseTypes::CLOSE_USER_GESTURE |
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
      if (!contents || sessions::SessionTabHelper::IdForTab(contents).id() !=
                           session_id) {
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
            archived.favicon_png.assign(png->data(), png->data() + png->size());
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
      model->CloseWebContentsAt(
          i, TabCloseTypes::CLOSE_USER_GESTURE |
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
      if (contents && sessions::SessionTabHelper::IdForTab(contents).id() ==
                          session_id) {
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
      if (contents && sessions::SessionTabHelper::IdForTab(contents).id() ==
                          session_id) {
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
  // Phase 1: same profile + same window only. A cross-profile space is shown
  // via transplant (its tabs live in a foreign hidden browser) and cannot share
  // one TabStripModel — ignore; cross-profile split is Phase 2.
  if (ActiveSpaceProfile() != browser()->profile()) {
    LOG(INFO) << "TangentBrowserView: split_create ignored (cross-profile)";
    return;
  }
  TabStripModel* own_model = browser()->tab_strip_model();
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
          other->GetProfile() != browser()->profile() ||
          other->GetBrowserForMigrationOnly() == browser()) {
        continue;
      }
      TabStripModel* other_model = other->GetTabStripModel();
      for (int i = 0; i < other_model->count(); i++) {
        content::WebContents* c = other_model->GetWebContentsAt(i);
        if (!c || sessions::SessionTabHelper::IdForTab(c).id() !=
                      other_session) {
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
  own_model->AddToNewSplit(
      {other_index},
      split_tabs::SplitTabVisualData(split_tabs::SplitTabLayout::kSideBySide,
                                     0.5),
      split_tabs::SplitTabCreatedSource::kTabContextMenu);

  // Record the display / session grouping (no-op if the OnSplitTabChanged
  // observer already added it during AddToNewSplit). Primary = anchor (active).
  SpaceTabRegistry::ForSpace(ActiveSpaceIdString())
      ->AddSplit(active_session, other_session);
  SyncTabsToAllWindows();
}

void TangentBrowserView::HandleSplitResize(double ratio) {
  TabStripModel* own_model = browser()->tab_strip_model();
  int active_index = own_model->active_index();
  if (active_index < 0) {
    return;
  }
  std::optional<split_tabs::SplitTabId> split =
      own_model->GetSplitForTab(active_index);
  if (!split.has_value()) {
    return;
  }
  if (ratio < 0.0) {
    ratio = 0.0;
  } else if (ratio > 1.0) {
    ratio = 1.0;
  }
  // Model is the single source of truth: UpdateSplitRatio flows back through
  // OnSplitTabChanged(kVisualsChanged) -> UpdateSplitVisualData and re-lays out
  // the native panes (native snap-to-0.5 + min-size clamp apply on the drag).
  own_model->UpdateSplitRatio(*split, ratio);
  if (content::WebContents* active = own_model->GetActiveWebContents()) {
    SpaceTabRegistry::ForSpace(ActiveSpaceIdString())
        ->SetSplitRatio(sessions::SessionTabHelper::IdForTab(active).id(),
                        ratio);
  }
}

void TangentBrowserView::HandleSplitClose() {
  TabStripModel* own_model = browser()->tab_strip_model();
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
  // (preserving group/pin). Fires OnSplitTabChanged(kRemoved), which also prunes
  // the registry SpaceSplit for its members.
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
      FROM_HERE, base::BindOnce(
                     [](base::WeakPtr<TangentBrowserView> view) {
                       if (!view) {
                         return;
                       }
                       SpaceTabRegistry::ReconcileProfile(
                           view->browser()->profile());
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
  std::string new_space_id =
      SpaceRegistry::IdToString(SpaceRegistry::GetInstance()->active_space_id());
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
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL) {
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
      if (manager && base::PathService::Get(chrome::DIR_USER_DATA,
                                            &user_data_dir)) {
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

void TangentBrowserView::HandleSpaceSelected(const std::string& space_id) {
  SpaceRegistry* registry = SpaceRegistry::GetInstance();
  std::optional<Space> space = registry->FindSpace(space_id);
  if (!space) {
    return;
  }
  registry->SetActiveSpace(space_id);
  // Space != profile: this window now SHOWS this space (its tab partition,
  // theme, saved rows), whatever profile backs it.
  active_space_id_ = space_id;

  std::string current_profile_key =
      browser()->profile()->GetBaseName().AsUTF8Unsafe();
  if (space->profile_key != current_profile_key) {
    // Cross-profile space switch (Phase 1 view-transplant): ensure the target
    // profile has a hidden Browser, then reparent its active tab's NSView into
    // THIS window's content island. The visible NSWindow never moves, hides, or
    // swaps — no SetBounds/Activate/Hide choreography. Each foreign tab keeps
    // living in a Browser of its own profile, so every per-profile invariant
    // (SessionService, chrome.tabs, storage) stays correct for free.
    std::array<uint8_t, 16> space_bytes = space->id;
    if (transplant_controller_) {
      transplant_controller_->EnsureHiddenBrowser(
          space->profile_key,
          base::BindOnce(
              [](base::WeakPtr<TangentBrowserView> self,
                 std::array<uint8_t, 16> space_bytes, Browser* home) {
                if (!self || !self->transplant_controller_ || !home) {
                  return;
                }
                content::WebContents* contents =
                    home->tab_strip_model()->GetActiveWebContents();
                if (!contents) {
                  return;
                }
                self->transplant_controller_->Attach(contents, home,
                                                      space_bytes);
                // The hidden home browser adopts the space being displayed so
                // any tab it spawns (window.open/popups from the transplanted
                // contents) is assigned to the foreign space shown here, not the
                // profile's first (or a stale cached) space.
                if (auto* home_view = views::AsViewClass<TangentBrowserView>(
                        BrowserView::GetBrowserViewForBrowser(home))) {
                  home_view->AdoptDisplayedSpace(
                      SpaceRegistry::IdToString(space_bytes));
                }
                // Reflect the transplanted content: re-theme the sidebar to the
                // foreign space and route the URL bar through the effective
                // (transplanted) contents.
                self->SyncSpacesToGpui();
                self->SyncTabsToGpui();
              },
              weak_factory_.GetWeakPtr(), space_bytes));
    }
    SyncSpacesToGpui();
    return;
  }

  // Same-profile switch stays in this window. If a foreign tab was
  // transplanted, restore it to its home hidden window and reveal this
  // window's own content.
  if (transplant_controller_ && transplant_controller_->has_transplant()) {
    transplant_controller_->Detach();
  }
#if BUILDFLAG(IS_MAC)
  if (gpui_handle_ && kTangentNewTabPageDisabled && !ghost_active_) {
    const bool space_has_tabs =
        !SpaceTabRegistry::ForSpace(space_id)
             ->ResolveAll(browser()->profile())
             .empty();
    if (!space_has_tabs) {
      empty_state_ = true;
      if (ContentsWebView* contents_web = contents_web_view()) {
        contents_web->SetBackgroundVisible(false);
        // The strip is non-empty, so BrowserView never nulled the active
        // WebContents; drop it explicitly so the stale page stops painting.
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
      WindowOpenPaletteGpuiMac(gpui_handle_, /*mode=*/1);  // NewTab
    } else {
      WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/false);
      if (empty_state_) {
        empty_state_ = false;
        if (ContentsWebView* contents_web = contents_web_view()) {
          // Restore the opaque content backdrop and re-attach the shared
          // model's active tab (symmetric with the detach above; the transplant
          // Detach only restores a FOREIGN home window, not this one's view).
          contents_web->SetBackgroundVisible(true);
          contents_web->SetWebContents(
              browser()->tab_strip_model()->GetActiveWebContents());
        }
        WindowClosePaletteGpuiMac(gpui_handle_);
      }
    }
  }
#endif
  SyncSavedTabsToGpui();
  SyncTabsToGpui();
  SyncSpacesToGpui();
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
  // Active space is per-window: the registry's active space when it belongs
  // to this window's profile, else this profile's first space (a window
  // never displays another profile's space).
  std::string profile_key = browser()->profile()->GetBaseName().AsUTF8Unsafe();
  std::optional<Space> registry_active = registry->FindSpace(
      SpaceRegistry::IdToString(registry->active_space_id()));
  const Space* window_space = nullptr;
  if (registry_active && registry_active->profile_key == profile_key) {
    window_space = &*registry_active;
  } else {
    for (const Space& space : registry->spaces()) {
      if (space.profile_key == profile_key) {
        window_space = &space;
        break;
      }
    }
  }
  if (transplant_controller_ && transplant_controller_->has_transplant()) {
    // A foreign-profile tab is transplanted into this window: theme the sidebar
    // to that foreign space (its profile != this window's profile, so the
    // window_space fallback above picks the wrong space).
    SetActiveSpaceGpuiMac(gpui_handle_,
                          transplant_controller_->space_id().data());
  } else if (window_space) {
    SetActiveSpaceGpuiMac(gpui_handle_, window_space->id.data());
  }
  // Notes are per-displayed-space; refresh them on every space push (init +
  // every space switch / transplant) so switching spaces swaps the note list.
  SyncNotesToGpui();
#endif
}

// static
void TangentBrowserView::SyncTabsToAllWindows() {
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL) {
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
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL) {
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

  TabStripModel* own_model = browser()->tab_strip_model();
  SpaceTabRegistry* registry =
      SpaceTabRegistry::ForSpace(ActiveSpaceIdString());
  SpaceTabRegistry::ReconcileProfile(ActiveSpaceProfile());
  std::vector<GpuiTabInfo> tabs;
  std::array<uint8_t, 16> active_tab_uuid{};
  bool have_active = false;

  for (const ResolvedTab& resolved :
       registry->ResolveAll(ActiveSpaceProfile())) {
    content::WebContents* contents = resolved.contents;
    if (!contents || contents->IsBeingDestroyed()) {
      continue;
    }
    BoostTabHelper::CreateForWebContents(contents);
    GpuiTabInfo tab;
    tab.id = TabUuidFromSessionId(resolved.session_id);
    const std::map<int32_t, std::u16string>& custom_titles = TabCustomTitles();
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
    tab.url = contents->GetVisibleURL().spec();
    if (tab.url == "about:blank") {
      tab.url.clear();
    }
    // Pinned state comes from the registry entry (kept current by Reconcile),
    // so the display order and the pinned partition never disagree.
    tab.is_pinned = resolved.pinned;
    // Split grouping: same non-zero id on both panes of a split (0 = not split).
    tab.split_group = registry->SplitGroupForSession(resolved.session_id);
    // Reader mode: reflect whether this tab's visible URL is a distiller view,
    // so the GPUI reader toggle can light up for the active tab.
    tab.is_reader =
        dom_distiller::url_utils::IsDistilledPage(contents->GetVisibleURL());
    tab.is_loading = contents->IsLoading();
    // Audio: speaker icon (audible) / slashed speaker (muted). Audibility
    // changes fire content::INVALIDATE_TYPE_AUDIO, which Browser maps to
    // NotifyTabUIChanged(kAll) -> OnTabChangedAt -> SyncTabsToAllWindows,
    // so no extra observer is needed here.
    tab.is_audible = contents->IsCurrentlyAudible();
    tab.is_muted = contents->IsAudioMuted();
    // Favicon bitmap for the visible entry (Design B: bytes over FFI, since
    // the embedded GPUI app has no HttpClient to fetch favicon URLs).
    if (content::NavigationEntry* entry =
            contents->GetController().GetVisibleEntry()) {
      const content::FaviconStatus& favicon = entry->GetFavicon();
      if (favicon.valid && !favicon.image.IsEmpty()) {
        scoped_refptr<base::RefCountedMemory> png =
            favicon.image.As1xPNGBytes();
        if (png && png->size() > 0) {
          tab.favicon_png.assign(png->data(), png->data() + png->size());
        }
      }
    }
    // ACTIVE is per-window: this window's own model + its active index.
    if (resolved.window->GetTabStripModel() == own_model &&
        resolved.model_index == own_model->active_index()) {
      active_tab_uuid = tab.id;
      have_active = true;
    }
    tabs.push_back(std::move(tab));
  }

  SetTabsGpuiMac(gpui_handle_, tabs);
  if (!have_active) {
    // The model-active tab can be a saved materialization — excluded from the
    // Today push by design — so no resolved row matched the active index.
    // Push its uuid anyway: GPUI has no Today row with that id, so the stale
    // highlight clears and the saved row alone reads active (user bug: saved
    // click left the LAST Today row lit).
    if (content::WebContents* model_active =
            browser()->tab_strip_model()->GetActiveWebContents()) {
      active_tab_uuid = TabUuidFromSessionId(
          sessions::SessionTabHelper::IdForTab(model_active).id());
      have_active = true;
    }
  }
  if (have_active) {
    WindowSetActiveTabGpuiMac(gpui_handle_, active_tab_uuid.data());
  }
  if (content::WebContents* active = EffectiveActiveWebContents()) {
    WindowSetUrlTextGpuiMac(gpui_handle_, active->GetVisibleURL().spec());
    // Nav state from the effective contents' own NavigationController: the
    // transplanted foreign tab when a cross-profile space is shown, else this
    // window's active tab. Using the controller (not chrome::CanGoBack(browser()),
    // which keys off THIS window's Browser) stays correct for a transplanted
    // tab. The null guard preserves the original SEGV protection during
    // InitGpuiBridge (no active tab yet -> skipped).
    SetNavStateGpuiMac(gpui_handle_, active->GetController().CanGoBack(),
                       active->GetController().CanGoForward());
    std::optional<SkColor> tc = active->GetThemeColor();
    if (!tc.has_value()) {
      if (content::RenderWidgetHostView* rwhv =
              active->GetRenderWidgetHostView()) {
        std::optional<SkColor> bg = rwhv->GetBackgroundColor();
        if (bg.has_value() && SkColorGetA(*bg) == 0xFF) {
          tc = bg;
        }
      }
    }
    uint32_t packed = 0;
    if (tc.has_value()) {
      SkColor c = *tc;
      packed = (static_cast<uint32_t>(SkColorGetR(c)) << 24) |
               (static_cast<uint32_t>(SkColorGetG(c)) << 16) |
               (static_cast<uint32_t>(SkColorGetB(c)) << 8) | 0xFFu;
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
  if (controller != observed_zoom_controller_) {
    if (observed_zoom_controller_) {
      observed_zoom_controller_->RemoveObserver(this);
    }
    observed_zoom_controller_ = controller;
    if (observed_zoom_controller_) {
      observed_zoom_controller_->AddObserver(this);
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
  // The observed controller is being torn down (its tab is closing). Drop our
  // raw_ptr before the object frees — the ObserverList removes us automatically,
  // so no RemoveObserver call here (and FromWebContents() already returns null).
  if (observed_zoom_controller_ == zoom_controller) {
    observed_zoom_controller_ = nullptr;
  }
}

void TangentBrowserView::SyncExtensionActionsToGpui() {
#if BUILDFLAG(IS_MAC) && BUILDFLAG(ENABLE_EXTENSIONS)
  if (!gpui_handle_) {
    return;
  }
  Profile* profile = browser()->profile();
  ToolbarActionsModel* model = ToolbarActionsModel::Get(profile);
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
  // Per-tab action state (title/badge/popup/icon) keys off the active tab's
  // session id — the same TabID ExtensionAction uses. kDefaultTabId when there
  // is no active tab (e.g. the empty state), which resolves to the global
  // defaults.
  int tab_id = extensions::ExtensionAction::kDefaultTabId;
  if (content::WebContents* active =
          browser()->tab_strip_model()->GetActiveWebContents()) {
    tab_id = sessions::SessionTabHelper::IdForTab(active).id();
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
        info.icon_png.assign(png->data(), png->data() + png->size());
      }
    }
    actions.push_back(std::move(info));
  }

  SetExtensionActionsGpuiMac(gpui_handle_, actions);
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
  if (observed_toolbar_actions_model_) {
    observed_toolbar_actions_model_->RemoveObserver(this);
    observed_toolbar_actions_model_ = nullptr;
  }
}

void TangentBrowserView::SyncSavedTabsToGpui() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    return;
  }
  // Refresh registry materialization mappings against live tabs before reading
  // is_loaded/is_active below (prunes dead non-saved entries, keeps saved
  // placeholders).
  // Key everything to the DISPLAYED space's profile so foreign spaces (shown
  // via transplant) get their saved rows too.
  Profile* space_profile = ActiveSpaceProfile();
  SpaceTabRegistry::ReconcileProfile(space_profile);
  // Saved tabs live in each space's SavedTabGroup, in that space's profile.
  // Push every space of that profile (the sidebar filters to the active one).
  tab_groups::TabGroupSyncService* service =
      tab_groups::TabGroupSyncServiceFactory::GetForProfile(space_profile);
  std::vector<GpuiSavedTabInfo> saved;
  if (service) {
    std::string profile_key = space_profile->GetBaseName().AsUTF8Unsafe();
    for (const Space& space : SpaceRegistry::GetInstance()->spaces()) {
      if (space.profile_key != profile_key || space.saved_group_guid.empty()) {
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
        if (tab.favicon().has_value() && !tab.favicon()->IsEmpty()) {
          scoped_refptr<base::RefCountedMemory> png = tab.favicon()->As1xPNGBytes();
          if (png && png->size() > 0) {
            info.favicon_png.assign(png->data(), png->data() + png->size());
          }
        }
        // Load/active lifecycle: "loaded" when this space's registry has a live
        // materialization of the saved guid; "active" when that materialization
        // is THIS window's current active tab.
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
            // Active when the materialization is what this window displays:
            // its own active tab, or (foreign space) its owning model's
            // active tab shown via transplant.
            info.is_active = loc.index == loc.model->active_index() &&
                             (loc.model == browser()->tab_strip_model() ||
                              space_profile != browser()->profile());
          }
        }
        saved.push_back(std::move(info));
      }
    }
  }
  SetSavedTabsGpuiMac(gpui_handle_, saved);
#endif
}

void TangentBrowserView::HandleSavedTabOpen(const std::string& url_string) {
  GURL url(url_string);
  if (!url.is_valid()) {
    return;
  }
  // Legacy event (carries only a URL): resolve it to the active space's saved
  // guid so it shares the materialize/activate lifecycle, then route through
  // the shared helper. If no saved tab matches the URL the guid stays invalid
  // and the helper just opens the URL (no materialization stamp).
  std::string saved_guid;
  tab_groups::TabGroupSyncService* service =
      tab_groups::TabGroupSyncServiceFactory::GetForProfile(browser()->profile());
  std::optional<Space> space =
      SpaceRegistry::GetInstance()->FindSpace(ActiveSpaceIdString());
  if (service && space && !space->saved_group_guid.empty()) {
    std::optional<tab_groups::SavedTabGroup> group =
        service->GetGroup(base::Uuid::ParseLowercase(space->saved_group_guid));
    if (group) {
      for (const tab_groups::SavedTabGroupTab& tab : group->saved_tabs()) {
        if (tab.url() == url) {
          saved_guid = tab.saved_tab_guid().AsLowercaseString();
          break;
        }
      }
    }
  }
  MaterializeOrActivateSavedTab(saved_guid, url_string);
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
  chrome::AddTabAt(browser(), url, /*index=*/-1, /*foreground=*/true);
  content::WebContents* opened =
      browser()->tab_strip_model()->GetActiveWebContents();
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
  // Close the live materialization through its owning model. Do NOT Remove the
  // registry entry: ReconcileProfile keeps entries with a valid saved_guid even
  // when no live tab backs them, so the saved row survives as an UNLOADED row.
  LiveTabLoc loc = FindLiveTab(ActiveSpaceProfile(), session_id);
  if (loc.model) {
    loc.model->CloseWebContentsAt(
        loc.index, TabCloseTypes::CLOSE_USER_GESTURE |
                       TabCloseTypes::CLOSE_CREATE_HISTORICAL_TAB);
  }
  SyncTabsToAllWindows();
  SyncSavedTabsToAllWindows();
}

void TangentBrowserView::SyncReadingListToGpui() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    return;
  }
  // The reading list is a per-profile synced list (Chromium's ReadingListModel);
  // this window shows its own profile's list. Push newest-first so GPUI renders
  // the most-recently-added entry at the top.
  std::vector<GpuiReadingListEntryInfo> entries;
  ReadingListModel* model =
      ReadingListModelFactory::GetForBrowserContext(browser()->profile());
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
  content::WebContents* contents =
      browser()->tab_strip_model()->GetActiveWebContents();
  if (!contents) {
    return;
  }
  ReadingListModel* model =
      ReadingListModelFactory::GetForBrowserContext(browser()->profile());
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
  chrome::AddTabAt(browser(), url, /*index=*/-1, /*foreground=*/true);
}

void TangentBrowserView::HandleReadingListRemove(
    const std::string& url_string) {
  GURL url(url_string);
  if (!url.is_valid()) {
    return;
  }
  ReadingListModel* model =
      ReadingListModelFactory::GetForBrowserContext(browser()->profile());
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
  ReadingListModel* model =
      ReadingListModelFactory::GetForBrowserContext(browser()->profile());
  if (!model || !model->loaded()) {
    return;
  }
  model->SetReadStatusIfExists(url, read);
}

void TangentBrowserView::HandleHistoryQuery(const std::string& text) {
  Profile* profile = browser()->profile();
  if (!profile) {
    return;
  }
  history::HistoryService* history = HistoryServiceFactory::GetForProfile(
      profile, ServiceAccessType::EXPLICIT_ACCESS);
  if (!history) {
    return;
  }
  // Retain the query so a subsequent history_delete can re-run it to reconcile
  // the panel (the reading-list unsave discipline: mutate, then re-push truth).
  history_query_text_ = base::UTF8ToUTF16(text);

  history::QueryOptions options;
  // Cap the push (empty text = most recent visits, newest first by default).
  options.max_count = 100;
  // chrome://history's rule: one entry per (url, day), keeping the latest
  // visit — so GPUI's `id("hist-{days_ago}-{url}")` stays unique per bucket.
  options.duplicate_policy = history::QueryOptions::REMOVE_DUPLICATES_PER_DAY;

  // This browse query is independent of the palette autocomplete stack; cancel
  // only the prior browse query (both this and the next post to the same
  // sequenced history backend runner, so a delete-then-query pair is ordered).
  history_task_tracker_.TryCancelAll();
  history->QueryHistory(
      history_query_text_, options,
      base::BindOnce(&TangentBrowserView::OnHistoryQueryComplete,
                     weak_factory_.GetWeakPtr()),
      &history_task_tracker_);
}

void TangentBrowserView::OnHistoryQueryComplete(history::QueryResults results) {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    return;
  }
  std::vector<GpuiHistoryEntryInfo> entries;
  entries.reserve(results.size());
  for (const history::URLResult& result : results) {
    GpuiHistoryEntryInfo info;
    info.url = result.url().spec();
    info.title = base::UTF16ToUTF8(result.title());
    // GURL::host() returns std::string_view in 150 — construct explicitly.
    info.host = std::string(result.url().host());
    info.visit_time_unix_sec = result.visit_time().ToTimeT();
    entries.push_back(std::move(info));
  }
  // Local-time scalars for GPUI's TODAY/YESTERDAY/weekday bucketing (host owns
  // all timezone logic — the greeting_for_hour precedent). Midnight is the
  // unix instant of local midnight today; today_ymd packs the civil date.
  base::Time now = base::Time::Now();
  int64_t local_midnight_unix_sec = now.LocalMidnight().ToTimeT();
  base::Time::Exploded exploded;
  now.LocalExplode(&exploded);
  int32_t today_ymd = static_cast<int32_t>(
      exploded.year * 10000 + exploded.month * 100 + exploded.day_of_month);
  SetHistoryGpuiMac(gpui_handle_, entries, local_midnight_unix_sec, today_ymd);
#endif
}

void TangentBrowserView::HandleHistoryOpen(const std::string& url_string) {
  GURL url(url_string);
  if (!url.is_valid()) {
    return;
  }
  chrome::AddTabAt(browser(), url, /*index=*/-1, /*foreground=*/true);
}

void TangentBrowserView::HandleHistoryDelete(const std::string& url_string) {
  GURL url(url_string);
  if (!url.is_valid()) {
    return;
  }
  Profile* profile = browser()->profile();
  if (!profile) {
    return;
  }
  history::HistoryService* history = HistoryServiceFactory::GetForProfile(
      profile, ServiceAccessType::EXPLICIT_ACCESS);
  if (!history) {
    return;
  }
  // v1: remove all visits of this URL ("I never visited this"); per-visit
  // surgery is deferred. DeleteURLs posts to the history backend's sequenced
  // runner before the re-query below (same runner, FIFO), so the refreshed
  // result set no longer contains this URL.
  history->DeleteURLs({url});
  HandleHistoryQuery(base::UTF16ToUTF8(history_query_text_));
}

void TangentBrowserView::HandleDownloadsQuery(const std::string& query) {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    return;
  }
  Profile* profile = browser()->profile();
  if (!profile) {
    return;
  }
  content::DownloadManager* manager = profile->GetDownloadManager();
  if (!manager) {
    return;
  }
  // Retain the query so a subsequent downloads_remove can re-run it to reconcile
  // the panel (the history-delete discipline: mutate, then re-push truth).
  downloads_query_text_ = query;
  std::string needle = base::ToLowerASCII(query);

  content::DownloadManager::DownloadVector downloads;
  manager->GetAllDownloads(&downloads);

  std::vector<GpuiDownloadRowInfo> rows;
  rows.reserve(downloads.size());
  for (download::DownloadItem* item : downloads) {
    // Skip still-in-progress / interrupted temp entries with no real file yet;
    // the library lists downloads the user can act on. (COMPLETE is the common
    // case; IN_PROGRESS rows still show — they have a filename to report.)
    std::string filename = item->GetFileNameToReportUser().AsUTF8Unsafe();
    // Origin host: prefer the referring tab URL (the page the download came
    // from — "from figma.com"); fall back to the direct download URL's host.
    std::string host = std::string(item->GetTabUrl().host());
    if (host.empty()) {
      host = std::string(item->GetURL().host());
    }
    if (!needle.empty() &&
        base::ToLowerASCII(filename).find(needle) == std::string::npos &&
        base::ToLowerASCII(host).find(needle) == std::string::npos) {
      continue;
    }
    GpuiDownloadRowInfo info;
    info.filename = std::move(filename);
    info.kind =
        DownloadKindLabel(item->GetMimeType(), item->GetTargetFilePath());
    info.host = std::move(host);
    // Open target: the finished on-disk path (GetTargetFilePath is stable once
    // the download completes; GetFullPath goes empty post-completion).
    info.path = item->GetTargetFilePath().AsUTF8Unsafe();
    // Received time = when the download started (the row's date bucket). Empty
    // (e.g. never-started) rows sort to the end via ToTimeT()==0.
    info.time_unix_sec = item->GetStartTime().is_null()
                             ? 0
                             : item->GetStartTime().ToTimeT();
    info.id = item->GetId();
    rows.push_back(std::move(info));
  }
  std::sort(rows.begin(), rows.end(),
            [](const GpuiDownloadRowInfo& a, const GpuiDownloadRowInfo& b) {
              return a.time_unix_sec > b.time_unix_sec;
            });
  // Cap the push (parity with History's max_count). ~200 is plenty for a
  // library view; older rows are reachable via chrome://downloads.
  constexpr size_t kMaxDownloadRows = 200;
  if (rows.size() > kMaxDownloadRows) {
    rows.resize(kMaxDownloadRows);
  }
  SetDownloadsListGpuiMac(gpui_handle_, rows);
#endif
}

void TangentBrowserView::HandleDownloadsOpen(uint32_t id) {
  Profile* profile = browser()->profile();
  if (!profile) {
    return;
  }
  content::DownloadManager* manager = profile->GetDownloadManager();
  if (!manager) {
    return;
  }
  download::DownloadItem* item = manager->GetDownload(id);
  if (!item) {
    return;
  }
  // Complete: open the file in its default app; otherwise reveal it in Finder
  // (mirrors HandleDownloadClicked, the pill's click behavior).
  if (item->GetState() == download::DownloadItem::COMPLETE) {
    platform_util::OpenItem(profile, item->GetTargetFilePath(),
                            platform_util::OPEN_FILE,
                            platform_util::OpenOperationCallback());
  } else {
    const base::FilePath& path = item->GetFullPath();
    platform_util::ShowItemInFolder(
        profile, path.empty() ? item->GetTargetFilePath() : path);
  }
}

void TangentBrowserView::HandleDownloadsRemove(uint32_t id) {
  Profile* profile = browser()->profile();
  if (!profile) {
    return;
  }
  content::DownloadManager* manager = profile->GetDownloadManager();
  if (!manager) {
    return;
  }
  download::DownloadItem* item = manager->GetDownload(id);
  if (!item) {
    return;
  }
  item->Remove();
  HandleDownloadsQuery(downloads_query_text_);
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
  std::vector<GpuiNoteInfo> infos;
  for (const Note& note :
       NotesRegistry::GetInstance()->NotesForSpace(ActiveSpaceIdString())) {
    GpuiNoteInfo info;
    info.id = note.id;
    info.title = note.title;
    info.body = note.body;
    info.updated_time_unix_sec = note.updated_time;
    infos.push_back(std::move(info));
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
  gpui_wants_keys_ = true;
  if (gpui_host_) {
    gpui_host_->RequestFocus();
  }
  UpdateGpuiMouseIntercept();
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

void TangentBrowserView::ShowGeneralMenu() {
  auto model = std::make_unique<ui::SimpleMenuModel>(this);
  model->AddItem(kGeneralMenuCopyUrl, u"Copy URL");
  model->AddItem(kGeneralMenuFind, u"Find in Page…");
  model->AddItem(kGeneralMenuPrint, u"Print…");
  model->AddSeparator(ui::NORMAL_SEPARATOR);
  model->AddItem(kGeneralMenuPageInfo, u"Page Info…");
  space_menu_model_ = std::move(model);

  space_menu_runner_ = std::make_unique<views::MenuRunner>(
      space_menu_model_.get(), views::MenuRunner::CONTEXT_MENU);
  // Anchor under the strip's right end (where the chevron lives).
  gfx::Rect island = GetGpuiContentBounds();
  gfx::Point anchor(island.right() - 8, island.y() + 4);
  views::View::ConvertPointToScreen(this, &anchor);
  space_menu_runner_->RunMenuAt(GetWidget(), /*button_controller=*/nullptr,
                                gfx::Rect(anchor, gfx::Size()),
                                views::MenuAnchorPosition::kTopRight,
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
    case kGeneralMenuCopyUrl:
      chrome::ExecuteCommand(browser(), IDC_COPY_URL);
      return;
    case kGeneralMenuFind:
      chrome::ExecuteCommand(browser(), IDC_FIND);
      return;
    case kGeneralMenuPrint:
      chrome::ExecuteCommand(browser(), IDC_PRINT);
      return;
    case kGeneralMenuPageInfo:
      HandleSiteSettingsRequested();
      return;
    case kSpaceMenuRename:
      // Start the GPUI inline rename editor for this space. GPUI replies with
      // {"type":"space_renamed", space_id, name} on commit and
      // {"type":"rename_ended"} on commit/cancel/blur.
      BeginSpaceRenameGpuiMac(gpui_handle_, menu_target_space_id_);
      // Steal keyboard focus so the user can type the new name (mirrors the
      // palette_opened handler): key events only reach OnKeyEvent's GPUI
      // forwarding while a views view is focused.
      gpui_wants_keys_ = true;
      if (gpui_host_) {
        gpui_host_->RequestFocus();
      }
      UpdateGpuiMouseIntercept();
      return;
    case kSpaceMenuChangeIcon:
      // TODO(tangent): WindowBeginSpaceIconGpuiMac(gpui_handle_,
      //                menu_target_space_id_);
      LOG(INFO) << "TangentBrowserView: change-icon requested for space "
                << menu_target_space_id_;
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

void TangentBrowserView::EnsureSavedGroupForSpace(
    Profile* profile,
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
  std::string active_space =
      SpaceRegistry::IdToString(registry->active_space_id());
  std::optional<Space> space = registry->FindSpace(active_space);
  if (!space) {
    return;
  }
  if (space->saved_group_guid.empty()) {
    EnsureSavedGroupForSpace(browser()->profile(), active_space);
    space = registry->FindSpace(active_space);
    if (!space || space->saved_group_guid.empty()) {
      return;
    }
  }
  tab_groups::TabGroupSyncService* service =
      tab_groups::TabGroupSyncServiceFactory::GetForProfile(
          browser()->profile());
  if (!service) {
    return;
  }
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->GetProfile() != browser()->profile()) {
      continue;
    }
    TabStripModel* model = window->GetTabStripModel();
    for (int i = 0; i < model->count(); i++) {
      content::WebContents* contents = model->GetWebContentsAt(i);
      if (!contents || sessions::SessionTabHelper::IdForTab(contents).id() !=
                           session_id) {
        continue;
      }
      base::Uuid group_guid = base::Uuid::ParseLowercase(space->saved_group_guid);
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
      std::optional<tab_groups::SavedTabGroup> group = service->GetGroup(group_guid);
      int group_count =
          group ? static_cast<int>(group->saved_tabs().size()) : 0;
      if (index && *index >= 0 && *index < group_count) {
        // Positional insert: the public API only appends by URL, so build the
        // tab (with a pre-generated guid we keep) and add it through the model.
        saved_tab_guid = base::Uuid::GenerateRandomV4();
        tab_groups::SavedTabGroupModel* group_model =
            static_cast<tab_groups::TabGroupSyncServiceImpl*>(service)->GetModel();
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
      // immediately its own materialization and leaves Today (loaded saved row).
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
  content::WebContents* contents = GetActiveWebContents();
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
      PageInfoBubbleSpecification::Builder(views::BubbleAnchor(),
                                           GetWidget()->GetNativeWindow(),
                                           contents, url)
          .AddAnchorRect(anchor)
          .Build();
  views::BubbleDialogDelegateView* bubble =
      PageInfoBubbleView::CreatePageInfoBubble(std::move(specification));
  bubble->GetWidget()->Show();
}

void TangentBrowserView::HandleExtensionActionClicked(
    const std::string& action_id,
    const gfx::Rect& button_rect) {
#if BUILDFLAG(ENABLE_EXTENSIONS)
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
  Profile* profile = browser()->profile();
  extensions::ExtensionRegistry* registry =
      extensions::ExtensionRegistry::Get(profile);
  const extensions::Extension* extension =
      registry ? registry->enabled_extensions().GetByID(action_id) : nullptr;
  if (!extension) {
    return;
  }
  // Extensions run against THIS window's own profile/active tab (not the
  // effective/transplanted foreign-profile tab).
  content::WebContents* web_contents =
      browser()->tab_strip_model()->GetActiveWebContents();
  if (!web_contents) {
    return;
  }
  extensions::ExtensionActionRunner* runner =
      extensions::ExtensionActionRunner::GetForWebContents(web_contents);
  if (!runner) {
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
    return;
  }
  GURL popup_url = action->GetPopupUrl(tab_id);
  if (!popup_url.is_valid()) {
    return;
  }
  std::unique_ptr<extensions::ExtensionViewHost> host =
      extensions::ExtensionViewHostFactory::CreatePopupHost(*extension,
                                                            popup_url, browser());
  if (!host || !gpui_host_) {
    return;
  }
  // ShowPopup takes a views::BubbleAnchor (variant of View*/TrackedElement*,
  // no rect form — bubble_anchor.h) and returns void, so we can't hand it the
  // button rect directly. Instead: create the popup anchored to the full-window
  // host (satisfies the ctor's CHECK(anchor_widget()), extension_popup.cc:295),
  // then grab the just-constructed popup and swap it onto a fixed anchor RECT.
  ExtensionPopup::ShowPopup(browser(), std::move(host),
                            views::BubbleAnchor(gpui_host_),
                            views::BubbleBorder::TOP_RIGHT,
                            PopupShowAction::kShow, base::DoNothing());
  if (ExtensionPopup* popup = ExtensionPopup::last_popup_for_testing()) {
    // Convert the button's window-local logical-px rect to screen coords: this
    // view spans the window, so its screen origin is the window content origin
    // (same basis HandleSiteSettingsRequested uses).
    gfx::Rect view_screen = GetBoundsInScreen();
    gfx::Rect anchor(view_screen.x() + button_rect.x(),
                     view_screen.y() + button_rect.y(), button_rect.width(),
                     button_rect.height());
    // An anchor VIEW overrides any rect in GetAnchorRect()
    // (bubble_dialog_delegate_view.cc:818), so drop the full-window view first
    // (this also nulls anchor_widget_), then restore this window as the anchor
    // widget, then set the rect. Order matters: SetAnchorWidget() early-returns
    // when the widget is unchanged, and the popup was built anchored to a child
    // of this same window — clearing the view first forces it to take effect.
    popup->SetAnchorView(nullptr);
    popup->SetAnchorWidget(GetWidget());
    popup->SetAnchorRect(anchor);
    // Track for toggle / Escape close. ViewTracker auto-nulls on destruction.
    extension_popup_tracker_.SetView(popup);
    extension_popup_action_id_ = action_id;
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
  tab_groups::TabGroupSyncService* service =
      tab_groups::TabGroupSyncServiceFactory::GetForProfile(
          browser()->profile());
  if (!service) {
    return;
  }
  // The public TabGroupSyncService only removes tabs by LocalTabGroupID, and
  // Tangent's saved groups are never open locally ("listed, not loaded").
  // The desktop factory always builds TabGroupSyncServiceImpl, whose model
  // removes by sync guid.
  tab_groups::SavedTabGroupModel* model =
      static_cast<tab_groups::TabGroupSyncServiceImpl*>(service)->GetModel();
  std::string profile_key = browser()->profile()->GetBaseName().AsUTF8Unsafe();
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
    model->RemoveTabFromGroupLocally(group_guid, tab_guid);
    // Removing the last tab deletes the whole group; drop the dangling guid
    // so the next save recreates a fresh group via EnsureSavedGroupForSpace.
    if (!service->GetGroup(group_guid)) {
      registry->SetSpaceSavedGroup(SpaceRegistry::IdToString(space.id),
                                   std::string());
    }
    SyncSavedTabsToAllWindows();
    return;
  }
}

void TangentBrowserView::OnFrameTick() {
#if BUILDFLAG(IS_MAC)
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
    FrameTickGpuiMac(gpui_handle_);
  }
#endif
}

void TangentBrowserView::PollTestInput() {
  // Command file: one op per line, coordinates in view-local (= window)
  // logical px. Ops: "down x y" / "drag x y" / "up x y" / "move x y".
  // Only the ACTIVE (key) window consumes the file, so scripts target the
  // frontmost window. The file is truncated after reading. Exception: an open
  // extension popup makes ITS widget key — keep consuming so scripts can
  // toggle/close the popup instead of wedging until a human clicks.
  const bool extension_popup_open =
      extension_popup_tracker_.view() != nullptr;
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

void TangentBrowserView::OnInitialized() {
  // The saved-tab store finished loading; the group for the active space may
  // not have existed at InitGpuiBridge time, and the initial push was empty.
  EnsureSavedGroupForSpace(
      browser()->profile(),
      SpaceRegistry::IdToString(SpaceRegistry::GetInstance()->active_space_id()));
  SyncSavedTabsToGpui();
}

void TangentBrowserView::OnWillBeDestroyed() {
  if (observed_saved_tab_service_) {
    observed_saved_tab_service_->RemoveObserver(this);
    observed_saved_tab_service_ = nullptr;
  }
}

void TangentBrowserView::OnDownloadCreated(content::DownloadManager* manager,
                                           download::DownloadItem* item) {
  // Only adopt genuinely new, in-progress downloads. OnDownloadCreated also
  // fires while the history DB replays finished downloads on startup; those
  // are already COMPLETE/CANCELLED and must not hijack the indicator.
  if (item && item->GetState() == download::DownloadItem::IN_PROGRESS) {
    AdoptDownload(item);
  }
  // Any creation — live download OR a history-replay item — changes the
  // downloads list; keep the hover preview + Library current.
  ScheduleDownloadsListRefresh();
}

void TangentBrowserView::AdoptDownload(download::DownloadItem* item) {
  if (observed_download_ == item) {
    return;
  }
  if (observed_download_) {
    observed_download_->RemoveObserver(this);
  }
  observed_download_ = item;
  if (observed_download_) {
    observed_download_->AddObserver(this);
  }
  PushDownloadToGpui(observed_download_);
}

void TangentBrowserView::OnDownloadUpdated(download::DownloadItem* item) {
  if (item != observed_download_) {
    return;
  }
  PushDownloadToGpui(item);
  // IsDone() covers COMPLETE / CANCELLED / INTERRUPTED. Keep observing so a
  // click can still open/reveal it; a delayed task hides the pill after 15s.
  if (item->IsDone()) {
    ScheduleDownloadAutoHide(item->GetId());
    ScheduleDownloadsListRefresh();
  }
}

void TangentBrowserView::OnDownloadRemoved(download::DownloadItem* item) {
  if (item != observed_download_) {
    return;
  }
  observed_download_->RemoveObserver(this);
  observed_download_ = nullptr;
  PushDownloadNone();
}

void TangentBrowserView::OnDownloadDestroyed(download::DownloadItem* item) {
  if (item != observed_download_) {
    return;
  }
  // The item is mid-destruction; drop the alias without RemoveObserver.
  observed_download_ = nullptr;
  PushDownloadNone();
}

void TangentBrowserView::ManagerGoingDown(content::DownloadManager* manager) {
  if (observed_download_) {
    observed_download_->RemoveObserver(this);
    observed_download_ = nullptr;
  }
  if (observed_download_manager_ == manager) {
    observed_download_manager_->RemoveObserver(this);
    observed_download_manager_ = nullptr;
  }
}

void TangentBrowserView::ScheduleDownloadsListRefresh() {
#if BUILDFLAG(IS_MAC)
  if (downloads_refresh_pending_) {
    return;
  }
  downloads_refresh_pending_ = true;
  // 400ms collapses the history-replay burst (one OnDownloadCreated per
  // stored item at startup) into a single enumeration + push.
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE,
      base::BindOnce(&TangentBrowserView::RefreshDownloadsList,
                     weak_factory_.GetWeakPtr()),
      base::Milliseconds(400));
#endif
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

void TangentBrowserView::RefreshDownloadsList() {
  downloads_refresh_pending_ = false;
#if BUILDFLAG(IS_MAC)
  HandleDownloadsQuery(downloads_query_text_);
#endif
}

void TangentBrowserView::ScheduleDownloadAutoHide(uint32_t download_id) {
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE,
      base::BindOnce(&TangentBrowserView::ClearDownloadIfCurrent,
                     weak_factory_.GetWeakPtr(), download_id),
      base::Seconds(15));
}

void TangentBrowserView::ClearDownloadIfCurrent(uint32_t download_id) {
  // A newer download may have taken over within the 15s window; only clear if
  // the tracked item is still the one that finished.
  if (observed_download_ && observed_download_->GetId() != download_id) {
    return;
  }
  if (observed_download_) {
    observed_download_->RemoveObserver(this);
    observed_download_ = nullptr;
  }
  PushDownloadNone();
}

void TangentBrowserView::HandleDownloadClicked() {
  if (!observed_download_) {
    return;
  }
  if (observed_download_->GetState() == download::DownloadItem::COMPLETE) {
    platform_util::OpenItem(browser()->profile(),
                            observed_download_->GetTargetFilePath(),
                            platform_util::OPEN_FILE,
                            platform_util::OpenOperationCallback());
  } else {
    // In progress (or interrupted): reveal the partial file in Finder. The
    // full (temp/.crdownload) path is the on-disk one; fall back to the target
    // path if it is not yet known.
    const base::FilePath& path = observed_download_->GetFullPath();
    platform_util::ShowItemInFolder(
        browser()->profile(),
        path.empty() ? observed_download_->GetTargetFilePath() : path);
  }
}

void TangentBrowserView::PushDownloadToGpui(download::DownloadItem* item) {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_ || !item) {
    return;
  }
  std::string filename = item->GetFileNameToReportUser().AsUTF8Unsafe();
  float progress;
  uint8_t state;
  switch (item->GetState()) {
    case download::DownloadItem::COMPLETE:
      progress = 1.0f;
      state = 1;
      break;
    case download::DownloadItem::CANCELLED:
    case download::DownloadItem::INTERRUPTED:
      progress = 0.0f;
      state = 2;
      break;
    case download::DownloadItem::IN_PROGRESS:
    default: {
      int percent = item->PercentComplete();  // -1 when total size unknown
      progress = percent < 0 ? -1.0f : static_cast<float>(percent) / 100.0f;
      state = 0;
      break;
    }
  }
  WindowSetDownloadGpuiMac(gpui_handle_, filename, progress, state);
#endif
}

void TangentBrowserView::PushDownloadNone() {
#if BUILDFLAG(IS_MAC)
  if (gpui_handle_) {
    WindowSetDownloadGpuiMac(gpui_handle_, std::string(), -1.0f, /*state=*/3);
  }
#endif
}

void TangentBrowserView::SyncAccountToGpui() {
#if BUILDFLAG(IS_MAC)
  if (!gpui_handle_) {
    return;
  }
  Profile* profile = browser()->profile();
  signin::IdentityManager* identity_manager =
      profile ? IdentityManagerFactory::GetForProfile(profile) : nullptr;

  bool signed_in = false;
  std::string email;
  std::string name;
  std::vector<uint8_t> avatar_png;
  if (identity_manager &&
      identity_manager->HasPrimaryAccount(signin::ConsentLevel::kSignin)) {
    signed_in = true;
    // FindExtendedAccountInfo carries name + avatar (GetPrimaryAccountInfo
    // alone is only the CoreAccountInfo id/email).
    AccountInfo info = identity_manager->FindExtendedAccountInfo(
        identity_manager->GetPrimaryAccountInfo(signin::ConsentLevel::kSignin));
    email = std::string(info.GetEmail());
    if (std::optional<std::string_view> full_name = info.GetFullName()) {
      name = std::string(*full_name);
    }
    // Avatar may be empty until it is fetched async; GPUI falls back to a
    // monogram, and OnExtendedAccountInfoUpdated re-pushes when it arrives.
    if (std::optional<gfx::Image> image = info.GetAvatarImage();
        image && !image->IsEmpty()) {
      if (scoped_refptr<base::RefCountedMemory> png = image->As1xPNGBytes();
          png && png->size() > 0) {
        avatar_png.assign(png->data(), png->data() + png->size());
      }
    }
  }

  // Coarse sync state for the FFI: 0=off 1=on 2=paused 3=error. Only meaningful
  // when signed in; signed-out stays Off.
  uint8_t sync_state = 0;
  if (signed_in) {
    if (syncer::SyncService* sync_service =
            SyncServiceFactory::GetForProfile(profile)) {
      // An actionable error wins over transport: kSignInNeedsUpdate is the
      // re-auth "paused" case; anything else needs settings attention (error).
      switch (sync_service->GetUserActionableError()) {
        case syncer::SyncService::UserActionableError::kNone:
          break;
        case syncer::SyncService::UserActionableError::kSignInNeedsUpdate:
          sync_state = 2;  // Paused.
          break;
        default:
          sync_state = 3;  // Error.
          break;
      }
      if (sync_state == 0) {
        switch (sync_service->GetTransportState()) {
          case syncer::SyncService::TransportState::PAUSED:
            sync_state = 2;  // Paused.
            break;
          case syncer::SyncService::TransportState::DISABLED:
            sync_state = 0;  // Off (sync-the-feature not enabled).
            break;
          default:
            // ACTIVE / START_DEFERRED / INITIALIZING /
            // PENDING_DESIRED_CONFIGURATION / CONFIGURING all read as a
            // healthy, silent "on" for the coarse chip.
            sync_state = 1;
            break;
        }
      }
    }
  }

  SetAccountGpuiMac(gpui_handle_, signed_in, email, name, avatar_png,
                    sync_state);
#endif
}

void TangentBrowserView::HandleAccountSignin() {
  Profile* profile = browser()->profile();
  if (!profile) {
    return;
  }
  signin::IdentityManager* identity_manager =
      IdentityManagerFactory::GetForProfile(profile);
  constexpr signin_metrics::AccessPoint kAccessPoint =
      signin_metrics::AccessPoint::kAvatarBubbleSignIn;
  // Signed-in-but-broken (auth error / sync paused): re-auth the existing
  // primary account. Otherwise (signed out): the fresh Google sign-in page.
  if (identity_manager &&
      identity_manager->HasPrimaryAccount(signin::ConsentLevel::kSignin)) {
    signin_ui_util::ShowReauthForPrimaryAccountWithAuthError(profile,
                                                             kAccessPoint);
  } else {
    signin_ui_util::SignInFromSingleAccountPromo(profile, CoreAccountInfo(),
                                                 kAccessPoint);
  }
}

void TangentBrowserView::HandleAccountSettings() {
  chrome::AddTabAt(browser(), GURL("chrome://settings/people"), /*index=*/-1,
                   /*foreground=*/true);
}

void TangentBrowserView::OnPrimaryAccountChanged(
    const signin::PrimaryAccountChangeEvent& event_details) {
  SyncAccountToGpui();
}

void TangentBrowserView::OnExtendedAccountInfoUpdated(const AccountInfo& info) {
  SyncAccountToGpui();
}

void TangentBrowserView::OnRefreshTokensLoaded() {
  SyncAccountToGpui();
}

void TangentBrowserView::OnIdentityManagerShutdown(
    signin::IdentityManager* identity_manager) {
  identity_manager_observation_.Reset();
}

void TangentBrowserView::OnStateChanged(syncer::SyncService* sync) {
  SyncAccountToGpui();
}

void TangentBrowserView::OnSyncShutdown(syncer::SyncService* sync) {
  sync_service_observation_.Reset();
}

void TangentBrowserView::InitGpuiBridge() {
#if BUILDFLAG(IS_MAC)
  gpui_handle_ = InitGpuiBridgeMac(this, gpui_host_);
  if (gpui_handle_) {
    if (getenv("TANGENT_TEST_INPUT")) {
      test_input_timer_.Start(FROM_HERE, base::Milliseconds(50), this,
                              &TangentBrowserView::PollTestInput);
      LOG(INFO) << "TangentBrowserView: test-input harness active";
    }
    // ~120Hz tick; GPUI internally skips frames with no dirty state.
    frame_timer_.Start(FROM_HERE, base::Hertz(120), this,
                       &TangentBrowserView::OnFrameTick);
    SpaceRegistry* registry = SpaceRegistry::GetInstance();
    registry->EnsureDefaultSpace(browser()->profile());
    // ReconcileProfile asks which space each window shows to assign brand-new
    // tabs to the right partition.
    SpaceTabRegistry::SetWindowSpaceResolver(
        [](BrowserWindowInterface* window) -> std::string {
          BrowserView* view = BrowserView::GetBrowserViewForBrowser(
              window->GetBrowserForMigrationOnly());
          if (auto* tangent_view = views::AsViewClass<TangentBrowserView>(view)) {
            return tangent_view->ActiveSpaceIdString();
          }
          return std::string();
        });
    // Back the active space (if it belongs to this window's profile) with a
    // SavedTabGroup so "saved tabs" persist + sync.
    EnsureSavedGroupForSpace(
        browser()->profile(),
        SpaceRegistry::IdToString(registry->active_space_id()));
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
    if (tab_groups::TabGroupSyncService* service =
            tab_groups::TabGroupSyncServiceFactory::GetForProfile(
                browser()->profile())) {
      observed_saved_tab_service_ = service;
      service->AddObserver(this);
    }
    reading_list_bridge_ = std::make_unique<ReadingListBridge>(
        browser()->profile(),
        base::BindRepeating(&TangentBrowserView::SyncReadingListToGpui,
                            weak_factory_.GetWeakPtr()));
    // Account / sign-in (per-profile): observe this profile's IdentityManager
    // (primary-account + extended-info changes) and SyncService (transport /
    // actionable-error changes) and re-push the account chip on any change,
    // then push the current state once. The ScopedObservations remove the
    // observers on window teardown; OnIdentityManagerShutdown / OnSyncShutdown
    // cover the reverse order.
    if (signin::IdentityManager* identity_manager =
            IdentityManagerFactory::GetForProfile(browser()->profile())) {
      identity_manager_observation_.Observe(identity_manager);
    }
    if (syncer::SyncService* sync_service =
            SyncServiceFactory::GetForProfile(browser()->profile())) {
      sync_service_observation_.Observe(sync_service);
    }
    SyncAccountToGpui();
    // Download indicator: observe this profile's DownloadManager for new
    // downloads. Adoption is gated on IN_PROGRESS in OnDownloadCreated so
    // history replay on startup does not resurrect old completed downloads.
    if (content::DownloadManager* download_manager =
            browser()->profile()->GetDownloadManager()) {
      observed_download_manager_ = download_manager;
      download_manager->AddObserver(this);
    }
    // Warm the persisted download history NOW: GetAllDownloads (the Downloads
    // library panel's source) only sees items DownloadHistory has replayed
    // into the manager, and that replay is lazy — stock Chrome triggers it via
    // chrome://downloads, which Tangent never opens. Without this poke,
    // past-session downloads silently never appear in the panel.
    if (DownloadCoreService* download_core_service =
            DownloadCoreServiceFactory::GetForBrowserContext(
                browser()->profile())) {
      download_core_service->GetDownloadHistory();
    }
#if BUILDFLAG(ENABLE_EXTENSIONS)
    // Extension toolbar actions: observe the per-profile ToolbarActionsModel so
    // the GPUI strip tracks installs/unloads and badge/icon updates, then push
    // the current set.
    if (ToolbarActionsModel* toolbar_model =
            ToolbarActionsModel::Get(browser()->profile())) {
      observed_toolbar_actions_model_ = toolbar_model;
      toolbar_model->AddObserver(this);
    }
    SyncExtensionActionsToGpui();
#endif
    LOG(INFO) << "TangentBrowserView: GPUI bridge initialized";
  } else {
    LOG(ERROR) << "TangentBrowserView: GPUI bridge init failed; running with "
                  "stock (hidden) chrome UI";
  }
#else
  LOG(WARNING) << "TangentBrowserView: GPUI not implemented for this platform";
#endif
}

}  // namespace tangent
