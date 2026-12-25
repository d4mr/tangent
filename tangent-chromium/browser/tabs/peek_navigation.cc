// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tabs/peek_navigation.h"

#include "tangent/browser/tabs/split_link_routing.h"

#include <memory>
#include <optional>
#include <utility>

#include "base/logging.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/navigation_throttle.h"
#include "content/public/browser/navigation_throttle_registry.h"
#include "content/public/browser/render_frame_host.h"
#include <cmath>

#include "base/memory/weak_ptr.h"
#include "base/strings/stringprintf.h"
#include "base/strings/utf_string_conversions.h"
#include "base/time/time.h"
#include "base/values.h"
#include "components/viz/common/frame_sinks/copy_output_result.h"
#include "content/public/browser/host_zoom_map.h"
#include "content/public/browser/render_widget_host_view.h"
#include "content/public/common/isolated_world_ids.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "third_party/blink/public/common/page/page_zoom.h"
#include "ui/gfx/codec/png_codec.h"
#include "ui/gfx/geometry/rect_conversions.h"
#include "ui/gfx/geometry/rect_f.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_user_data.h"
#include "third_party/blink/public/common/input/web_input_event.h"
#include "third_party/blink/public/common/input/web_mouse_event.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/tabs/peek_trigger.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "ui/base/page_transition_types.h"

namespace tangent {
namespace {

struct QualifiedAnchor {
  workspace::PeekOpenIntent intent;
};

std::optional<workspace::ViewportId>
DisplayedFavoriteViewport(content::WebContents *source);
bool HasPeek(content::WebContents *anchor);

} // namespace

PeekPressWork &PeekPressWorkForTesting() {
  static PeekPressWork work;
  return work;
}

// Where the last click landed inside one WebContents, in screen coordinates,
// and what it landed ON.
//
// A Peek grows out of the LINK the user clicked (peek.md: the origin is the
// link element, not the cursor). The navigation gateway cannot answer where
// that was: a throttle sees a URL and a disposition, never an element or a
// cursor. This observer records the facts the browser process can measure
// around the mouse-down that precedes the navigation:
//
//  1. the mouse-down POINT (synchronously, from the input event);
//  2. the clicked anchor element's RECT -- asked of the page in an isolated
//     world (`elementFromPoint(...).closest('a[href]')`), which is the
//     renderer's own measurement, not a size invented here; the point stays
//     a zero-size rect until/unless the answer arrives;
//  3. a SNAPSHOT of that rect's pixels (`RenderWidgetHostView::
//     CopyFromSurface`, PNG) -- the link itself, which GPUI paints as the
//     card's first frame.
//
// Only a displayed favourite can open a Peek, so 2 and 3 wait until the pressed
// page is one. Any other press costs no more than the point.
//
// Each mouse-down starts a new serial; a late answer for an older click is
// dropped. Screen coordinates because that is the only frame the input event
// and every viewport agree on. The presenting view converts to its own window
// space.
class PeekClickOrigin
    : public content::WebContentsUserData<PeekClickOrigin> {
public:
  ~PeekClickOrigin() override = default;

  static void RecordMouseDown(content::WebContents *contents,
                              const blink::WebMouseEvent &mouse) {
    if (!contents) {
      return;
    }
    CreateForWebContents(contents);
    FromWebContents(contents)->OnMouseDown(mouse);
  }

  static void MeasureIfFavorite(content::WebContents *contents) {
    if (PeekClickOrigin *origin =
            contents ? FromWebContents(contents) : nullptr) {
      origin->MeasureLink();
    }
  }

  static std::optional<gfx::Rect> For(content::WebContents *contents) {
    PeekClickOrigin *origin =
        contents ? FromWebContents(contents) : nullptr;
    return origin ? origin->last_click_in_screen_ : std::nullopt;
  }

  static const std::vector<uint8_t> *
  SnapshotFor(content::WebContents *contents, const gfx::Rect &origin) {
    PeekClickOrigin *click =
        contents ? FromWebContents(contents) : nullptr;
    if (!click || click->snapshot_png_.empty() ||
        click->snapshot_rect_in_screen_ != origin) {
      return nullptr;
    }
    return &click->snapshot_png_;
  }

private:
  friend class content::WebContentsUserData<PeekClickOrigin>;
  explicit PeekClickOrigin(content::WebContents *contents)
      : content::WebContentsUserData<PeekClickOrigin>(*contents),
        contents_(contents) {}

  void OnMouseDown(const blink::WebMouseEvent &mouse) {
    ++serial_;
    // The held snapshot is NOT cleared here: it is keyed by its rect, so a
    // Peek still Opening from the previous click keeps its first-frame pixels
    // through the next mouse-down (a dismiss click, a double click) instead
    // of losing them mid-fade. A new snapshot replaces it when one lands.
    const gfx::Point screen_point = gfx::ToRoundedPoint(mouse.PositionInScreen());
    last_click_in_screen_ = gfx::Rect(screen_point, gfx::Size());
    unmeasured_press_ = mouse.PositionInWidget();
    MeasureLink();
  }

  void MeasureLink() {
    if (!unmeasured_press_ || !DisplayedFavoriteViewport(contents_)) {
      return;
    }
    const gfx::PointF in_widget = *std::exchange(unmeasured_press_, std::nullopt);
    content::RenderFrameHost *frame = contents_->GetPrimaryMainFrame();
    content::RenderWidgetHostView *view =
        contents_->GetRenderWidgetHostView();
    if (!frame || !view || !frame->IsRenderFrameLive()) {
      return;
    }
    // The event position is in the widget's DIP space; the page answers in
    // CSS px of the main frame's viewport. DIP = CSS * zoom factor.
    const double zoom = blink::ZoomLevelToZoomFactor(
        content::HostZoomMap::GetZoomLevel(contents_));
    if (!(zoom > 0.0)) {
      return;
    }
    const double css_x = in_widget.x() / zoom;
    const double css_y = in_widget.y() / zoom;
    const std::u16string script = base::UTF8ToUTF16(base::StringPrintf(
        "(function(x,y){var e=document.elementFromPoint(x,y);"
        "var a=e&&e.closest?e.closest('a[href],area[href]'):null;"
        "if(!a)return null;var r=a.getBoundingClientRect();"
        "if(!(r.width>0&&r.height>0))return null;"
        "return [r.left,r.top,r.width,r.height];})(%f,%f)",
        css_x, css_y));
    ++PeekPressWorkForTesting().hit_tests;
    frame->ExecuteJavaScriptInIsolatedWorld(
        script,
        base::BindOnce(&PeekClickOrigin::OnAnchorRect,
                       weak_factory_.GetWeakPtr(), serial_, zoom),
        kIsolatedWorldId);
  }

  void OnAnchorRect(uint64_t serial, double zoom, base::Value result) {
    if (serial != serial_ || !result.is_list() ||
        result.GetList().size() != 4) {
      return;
    }
    const auto &list = result.GetList();
    for (const base::Value &v : list) {
      if (!v.is_double() && !v.is_int()) {
        return;
      }
    }
    content::RenderWidgetHostView *view =
        contents_ ? contents_->GetRenderWidgetHostView() : nullptr;
    if (!view) {
      return;
    }
    // CSS px -> DIP (widget space) -> screen.
    const gfx::RectF css(list[0].GetDouble(), list[1].GetDouble(),
                         list[2].GetDouble(), list[3].GetDouble());
    gfx::RectF dip = css;
    dip.Scale(static_cast<float>(zoom));
    const gfx::Rect view_bounds = view->GetViewBounds();
    // Clamp to the view: an anchor that runs off-screen snapshots what is
    // visible, and the Peek grows from the visible part.
    gfx::Rect in_view = gfx::ToEnclosingRect(dip);
    in_view.Intersect(gfx::Rect(view_bounds.size()));
    if (in_view.IsEmpty()) {
      return;
    }
    gfx::Rect in_screen = in_view;
    in_screen.Offset(view_bounds.OffsetFromOrigin());
    last_click_in_screen_ = in_screen;
    // The snapshot at device pixels so the first frame is crisp when GPUI
    // scales it into the card's minimum width.
    const float dsf = std::max(1.0f, view->GetDeviceScaleFactor());
    const gfx::Size output(static_cast<int>(std::lround(in_view.width() * dsf)),
                           static_cast<int>(std::lround(in_view.height() * dsf)));
    ++PeekPressWorkForTesting().copies;
    view->CopyFromSurface(
        in_view, output, base::Milliseconds(120),
        base::BindOnce(&PeekClickOrigin::OnSnapshot, weak_factory_.GetWeakPtr(),
                       serial, in_screen));
  }

  void OnSnapshot(uint64_t serial, gfx::Rect in_screen,
                  const content::CopyFromSurfaceResult &result) {
    if (serial != serial_) {
      return;
    }
    if (!result.has_value() || result->bitmap.drawsNothing()) {
      VLOG(1) << "tangent-diag: peek link snapshot copy failed for "
              << in_screen.ToString();
      return;
    }
    std::optional<std::vector<uint8_t>> png =
        gfx::PNGCodec::FastEncodeBGRASkBitmap(result->bitmap,
                                              /*discard_transparency=*/true);
    if (!png || png->empty()) {
      return;
    }
    snapshot_png_ = std::move(*png);
    snapshot_rect_in_screen_ = in_screen;
    ++PeekPressWorkForTesting().pictures;
    // The Peek may already be Opening for this click: re-project so the
    // first card frame can use the link's pixels. One that opens later is
    // projected with them when it commits.
    if (HasPeek(contents_)) {
      ++PeekPressWorkForTesting().refreshes;
      TangentBrowserView::SyncPeekProjectionsToAllWindows();
    }
  }

  // Isolated world for the one read-only hit-test; content scripts' worlds
  // start at ISOLATED_WORLD_ID_CONTENT_END, this sits above them.
  static constexpr int32_t kIsolatedWorldId =
      content::ISOLATED_WORLD_ID_CONTENT_END + 7;

  raw_ptr<content::WebContents> contents_;
  uint64_t serial_ = 0;
  std::optional<gfx::Rect> last_click_in_screen_;
  // The last press, until its link has been asked for.
  std::optional<gfx::PointF> unmeasured_press_;
  std::vector<uint8_t> snapshot_png_;
  gfx::Rect snapshot_rect_in_screen_;
  base::WeakPtrFactory<PeekClickOrigin> weak_factory_{this};
  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

WEB_CONTENTS_USER_DATA_KEY_IMPL(PeekClickOrigin);

void RecordPeekClickOrigin(content::WebContents *contents,
                           const blink::WebInputEvent &event) {
  if (event.GetType() != blink::WebInputEvent::Type::kMouseDown) {
    return;
  }
  const blink::WebMouseEvent &mouse =
      static_cast<const blink::WebMouseEvent &>(event);
  PeekClickOrigin::RecordMouseDown(contents, mouse);
}

void MeasurePeekClickIfFavorite(content::WebContents *contents) {
  PeekClickOrigin::MeasureIfFavorite(contents);
}

const std::vector<uint8_t> *
PeekClickSnapshotFor(content::WebContents *contents,
                     const gfx::Rect &origin_in_screen) {
  return PeekClickOrigin::SnapshotFor(contents, origin_in_screen);
}

namespace {

class PeekGrowthOrigin
    : public content::WebContentsUserData<PeekGrowthOrigin> {
public:
  ~PeekGrowthOrigin() override = default;
  const gfx::Rect &origin_in_screen() const { return origin_in_screen_; }

private:
  friend class content::WebContentsUserData<PeekGrowthOrigin>;
  PeekGrowthOrigin(content::WebContents *contents, gfx::Rect origin_in_screen)
      : content::WebContentsUserData<PeekGrowthOrigin>(*contents),
        origin_in_screen_(origin_in_screen) {}

  const gfx::Rect origin_in_screen_;
  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

WEB_CONTENTS_USER_DATA_KEY_IMPL(PeekGrowthOrigin);

} // namespace

void SetPeekGrowthOrigin(content::WebContents *peek_contents,
                         std::optional<gfx::Rect> origin_in_screen) {
  if (!peek_contents) {
    return;
  }
  peek_contents->RemoveUserData(PeekGrowthOrigin::UserDataKey());
  if (origin_in_screen) {
    PeekGrowthOrigin::CreateForWebContents(peek_contents, *origin_in_screen);
  }
}

std::optional<gfx::Rect> PeekGrowthOriginFor(
    content::WebContents *peek_contents) {
  const PeekGrowthOrigin *origin =
      peek_contents ? PeekGrowthOrigin::FromWebContents(peek_contents)
                    : nullptr;
  return origin ? std::make_optional(origin->origin_in_screen())
                : std::nullopt;
}

namespace {

bool HandleNavigationFromPeek(content::WebContents *source,
                              const GURL &destination,
                              WindowOpenDisposition disposition,
                              bool has_transient_user_activation,
                              bool is_form_submission,
                              bool was_initiated_by_link_click) {
  tabs::TabInterface *tab =
      source ? tabs::TabInterface::MaybeGetFromContents(source) : nullptr;
  BrowserWindowInterface *owner =
      tab ? tab->GetBrowserWindowInterface() : nullptr;
  Browser *browser = owner ? tangent::BrowserForInterface(owner) : nullptr;
  const InternalBrowserInfo *role =
      browser ? GetInternalBrowserInfo(browser->GetSessionID().id()) : nullptr;
  if (!role || role->role != InternalBrowserRole::kPeek) {
    return false;
  }

  // A kPeek host is structurally forbidden from accepting a second tab. Once
  // its renderer asks Chromium to create one, this gateway consumes the
  // request, so the URL must land even when the Peek's binding has gone stale
  // (dismissed, retiring, still opening). A stale request names no viewport;
  // the coordinator opens it in a window on the Peek's profile, preferring the
  // one showing its anchor.
  const auto land_without_peek =
      [&](workspace::ProfileKey profile_key, workspace::TabId anchor_tab_id) {
        if (!destination.is_valid() || profile_key.value().empty()) {
          VLOG(1) << "tangent-diag: navigation from a stale peek has nowhere "
                     "to land";
          return;
        }
        workspace::PeekNavigationRequest request;
        request.target.profile_key = std::move(profile_key);
        request.target.anchor_tab_id = std::move(anchor_tab_id);
        request.destination = destination;
        request.foreground =
            disposition != ui::mojom::WindowOpenDisposition::kNewBackgroundTab;
        TangentWorkspaceService::GetInstance()->NavigatePeek(
            std::move(request));
      };
  const std::optional<TangentPresenterManager::PeekHostBinding> binding =
      TangentPresenterManager::GetInstance()->PeekHostFor(browser);
  if (!binding || !source || source->IsBeingDestroyed()) {
    land_without_peek(
        workspace::ProfileKey(ProfileRuntimeKey(browser->GetProfile())),
        binding ? binding->anchor.anchor_tab_id : workspace::TabId());
    return true;
  }
  TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();
  const workspace::PeekRecord *record =
      service->state().FindPeek(binding->anchor);
  const std::optional<workspace::PeekPlacement> placement =
      record ? service->state().PlacementForPeek(record->anchor) : std::nullopt;
  const base::Uuid *peek_id = TangentTabId::Get(source);
  if (!record || record->phase != workspace::PeekPhase::kLive || !placement ||
      record->generation != binding->generation ||
      record->peek_host_incarnation != binding->handle || !peek_id ||
      !peek_id->is_valid() ||
      record->peek_tab_id.value() != peek_id->AsLowercaseString()) {
    land_without_peek(binding->anchor.profile_key,
                      binding->anchor.anchor_tab_id);
    return true;
  }
  const workspace::ViewportRecord *viewport =
      service->state().FindViewport(placement->viewport_id);
  const workspace::SpaceRecord *space =
      viewport ? service->state().CommittedSpace(placement->viewport_id)
               : nullptr;
  const bool ordinary_primary_target_blank =
      disposition == ui::mojom::WindowOpenDisposition::kNewForegroundTab &&
      was_initiated_by_link_click && has_transient_user_activation &&
      !is_form_submission;
  workspace::PeekNavigationRequest request;
  request.target = workspace::PeekCommandTarget{
      placement->viewport_id, record->anchor.profile_key,
      record->anchor.anchor_tab_id, record->generation, record->peek_tab_id};
  request.destination = destination;
  request.route_to_committed_space = !ordinary_primary_target_blank;
  request.foreground = disposition != ui::mojom::WindowOpenDisposition::kNewBackgroundTab;
  // The coordinator resolves (or lazily prepares) the space's host itself;
  // shipping a host snapshot here only recreated the hostless drop.
  if (request.route_to_committed_space && space) {
    request.destination_space_id = space->id;
  }
  // Consumed here and enqueued; the coordinator guarantees the URL lands
  // (in the Peek, in the space, or as a fallthrough tab), however busy it is.
  service->NavigatePeek(std::move(request));
  return true;
}

std::optional<QualifiedAnchor>
QualifyAnchor(content::WebContents *source, const GURL &destination,
              WindowOpenDisposition disposition, bool primary_main_frame,
              bool renderer_initiated, bool initiated_by_link_click,
              bool transient_activation, bool from_context_menu,
              bool is_form_submission, bool declarative_target_blank,
              PeekTriggerDecision required_decision) {
  if (!source || source->IsBeingDestroyed()) {
    return std::nullopt;
  }
  Profile *profile = Profile::FromBrowserContext(source->GetBrowserContext());
  const base::Uuid *anchor_uuid = TangentTabId::Get(source);
  tabs::TabInterface *tab = tabs::TabInterface::MaybeGetFromContents(source);
  BrowserWindowInterface *owner =
      tab ? tab->GetBrowserWindowInterface() : nullptr;
  Browser *host = owner ? tangent::BrowserForInterface(owner) : nullptr;
  const InternalBrowserInfo *host_info =
      host ? GetInternalBrowserInfo(host->GetSessionID().id()) : nullptr;
  if (!profile || !profile->IsRegularProfile() || !anchor_uuid ||
      !anchor_uuid->is_valid() || !host || !host_info ||
      host_info->role != InternalBrowserRole::kFavoritesHost) {
    return std::nullopt;
  }
  const workspace::ProfileKey profile_key(ProfileRuntimeKey(profile));
  const workspace::TabId anchor_tab_id(anchor_uuid->AsLowercaseString());
  TangentSavedTabBridge *bridge = TangentSavedTabBridge::GetForProfile(profile);
  if (!bridge || !bridge->ready()) {
    return std::nullopt;
  }
  std::optional<TangentSavedTabBridge::Row> exact_row;
  for (const TangentSavedTabBridge::Row &row : bridge->FavoriteRows()) {
    if (row.tab_id != *anchor_uuid) {
      continue;
    }
    if (exact_row) {
      return std::nullopt;
    }
    exact_row = row;
  }
  if (!exact_row || !exact_row->saved_id.is_valid()) {
    return std::nullopt;
  }
  TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();
  const workspace::ProfileScopedAnchor anchor{profile_key, anchor_tab_id};
  const std::optional<workspace::PeekPlacement> placement =
      service->state().PlacementForPeek(anchor);
  if (!placement ||
      service->DisplayedContents(placement->viewport_id.value()) != source) {
    return std::nullopt;
  }

  PeekTriggerEvidence evidence;
  evidence.favorite_row_url = exact_row->url;
  evidence.source_last_committed_url = source->GetLastCommittedURL();
  evidence.destination_url = destination;
  evidence.disposition = disposition;
  evidence.source_is_primary_main_frame = primary_main_frame;
  evidence.source_is_exact_displayed_favorite = true;
  const workspace::PeekRecord *existing = service->state().FindPeek(anchor);
  evidence.anchor_has_live_peek =
      existing && existing->phase == workspace::PeekPhase::kLive;
  evidence.renderer_initiated = renderer_initiated;
  evidence.initiated_by_link_click = initiated_by_link_click;
  evidence.has_transient_user_activation = transient_activation;
  evidence.from_context_menu = from_context_menu;
  evidence.is_form_submission = is_form_submission;
  evidence.declarative_target_blank = declarative_target_blank;
  evidence.script_created_popup =
      declarative_target_blank && !initiated_by_link_click;
  if (ClassifyPeekTrigger(evidence) != required_decision) {
    return std::nullopt;
  }
  return QualifiedAnchor{workspace::PeekOpenIntent{
      placement->viewport_id, profile_key,
      workspace::SavedId(exact_row->saved_id.AsLowercaseString()),
      anchor_tab_id, std::move(evidence),
      PeekClickOrigin::For(source)}};
}

class PeekNavigationThrottle final : public content::NavigationThrottle {
public:
  explicit PeekNavigationThrottle(content::NavigationThrottleRegistry &registry)
      : content::NavigationThrottle(registry) {}

  ThrottleCheckResult WillStartRequest() override {
    content::NavigationHandle *handle = navigation_handle();
    if (!handle || !handle->IsInPrimaryMainFrame()) {
      return PROCEED;
    }
    const GURL original_destination = handle->GetURL();
    std::optional<QualifiedAnchor> qualified = QualifyAnchor(
        handle->GetWebContents(), original_destination,
        ui::mojom::WindowOpenDisposition::kCurrentTab,
        /*primary_main_frame=*/true, handle->IsRendererInitiated(),
        handle->WasInitiatedByLinkClick(),
        handle->StartedWithTransientActivation(),
        handle->WasStartedFromContextMenu(), handle->IsFormSubmission(),
        /*declarative_target_blank=*/false, PeekTriggerDecision::kOpenPeek);
    if (qualified) {
      if (TangentWorkspaceService::GetInstance()->TryOpenPeekNow(
              std::move(qualified->intent))) {
        return CANCEL_AND_IGNORE;
      }
      // Busy coordinator: the navigation proceeds normally in the favourite
      // itself — visible, but it moves the favourite off its row's site and
      // disables the trigger until it returns. Loud so the drop is traceable.
      VLOG(1) << "tangent-diag: peek trigger declined (coordinator busy); "
                 "navigation proceeds in the favourite";
    }

    // Same-site renderer link clicks install an immutable redirect guard.
    std::optional<QualifiedAnchor> same_site = BuildRedirectGuard(handle);
    if (same_site) {
      redirect_guard_ = std::move(same_site->intent);
    }
    return PROCEED;
  }

  ThrottleCheckResult WillRedirectRequest() override {
    if (!redirect_guard_) {
      return PROCEED;
    }
    workspace::PeekOpenIntent redirected = *redirect_guard_;
    redirected.trigger.destination_url = navigation_handle()->GetURL();
    if (ClassifyPeekTrigger(redirected.trigger) !=
        PeekTriggerDecision::kOpenPeek) {
      return PROCEED;
    }
    if (TangentWorkspaceService::GetInstance()->TryOpenPeekNow(
            std::move(redirected))) {
      redirect_guard_.reset();
      return CANCEL_AND_IGNORE;
    }
    return PROCEED;
  }

  const char *GetNameForLogging() override {
    return "TangentPeekNavigationThrottle";
  }

private:
  std::optional<QualifiedAnchor>
  BuildRedirectGuard(content::NavigationHandle *handle) {
    return QualifyAnchor(
        handle->GetWebContents(), handle->GetURL(),
        ui::mojom::WindowOpenDisposition::kCurrentTab,
        /*primary_main_frame=*/true, handle->IsRendererInitiated(),
        handle->WasInitiatedByLinkClick(),
        handle->StartedWithTransientActivation(),
        handle->WasStartedFromContextMenu(), handle->IsFormSubmission(),
        /*declarative_target_blank=*/false,
        PeekTriggerDecision::kNavigateFavoriteWithRedirectGuard);
  }

  std::optional<workspace::PeekOpenIntent> redirect_guard_;
};

} // namespace

void MaybeAddPeekNavigationThrottle(
    content::NavigationThrottleRegistry &registry) {
  registry.AddThrottle(std::make_unique<PeekNavigationThrottle>(registry));
  // The one navigation-throttle hook Tangent has: a WebKit carrier's page
  // lives in WebKit, so nothing may navigate its renderer-less contents.
  MaybeAddCarrierNavigationThrottle(registry);
  // A split pane's "Open Links in Other Pane" (split_link_routing.h).
  MaybeAddSplitLinkThrottle(registry);
}

namespace {

// The viewport currently displaying `source` as its favourite, when `source`
// is a favourites-host tab. Structural only — no trigger classification —
// so it answers for every navigation the trigger declines.
std::optional<workspace::ViewportId>
DisplayedFavoriteViewport(content::WebContents *source) {
  if (!source || source->IsBeingDestroyed()) {
    return std::nullopt;
  }
  const base::Uuid *anchor_uuid = TangentTabId::Get(source);
  tabs::TabInterface *tab = tabs::TabInterface::MaybeGetFromContents(source);
  BrowserWindowInterface *owner =
      tab ? tab->GetBrowserWindowInterface() : nullptr;
  Browser *host = owner ? tangent::BrowserForInterface(owner) : nullptr;
  const InternalBrowserInfo *host_info =
      host ? GetInternalBrowserInfo(host->GetSessionID().id()) : nullptr;
  Profile *profile = Profile::FromBrowserContext(source->GetBrowserContext());
  if (!profile || !profile->IsRegularProfile() || !anchor_uuid ||
      !anchor_uuid->is_valid() || !host_info ||
      host_info->role != InternalBrowserRole::kFavoritesHost) {
    return std::nullopt;
  }
  TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();
  const workspace::ProfileScopedAnchor anchor{
      workspace::ProfileKey(ProfileRuntimeKey(profile)),
      workspace::TabId(anchor_uuid->AsLowercaseString())};
  const std::optional<workspace::PeekPlacement> placement =
      service->state().PlacementForPeek(anchor);
  if (!placement ||
      service->DisplayedContents(placement->viewport_id.value()) != source) {
    return std::nullopt;
  }
  return placement->viewport_id;
}

// Whether the favourite `anchor` has a Peek, Opening or Live.
bool HasPeek(content::WebContents *anchor) {
  const base::Uuid *anchor_uuid = TangentTabId::Get(anchor);
  Profile *profile = Profile::FromBrowserContext(anchor->GetBrowserContext());
  return anchor_uuid && profile &&
         TangentWorkspaceService::GetInstance()->state().FindPeek(
             workspace::ProfileScopedAnchor{
                 workspace::ProfileKey(ProfileRuntimeKey(profile)),
                 workspace::TabId(anchor_uuid->AsLowercaseString())});
}

} // namespace

bool MaybeOpenPeekForNewWindow(content::RenderFrameHost *opener,
                               const GURL &destination,
                               WindowOpenDisposition disposition,
                               bool has_transient_user_activation,
                               bool is_form_submission,
                               bool was_initiated_by_link_click) {
  // A pop-up window (window.open with features) is never a link click. Its
  // opener needs the real contents Chromium creates: OpenPagePopup
  // (windowless_open.h) puts them into the space this window shows.
  if (disposition == ui::mojom::WindowOpenDisposition::kNewPopup) {
    return false;
  }
  content::WebContents *source =
      opener ? content::WebContents::FromRenderFrameHost(opener) : nullptr;
  if (HandleNavigationFromPeek(
          source, destination, disposition, has_transient_user_activation,
          is_form_submission, was_initiated_by_link_click)) {
    return true;
  }
  std::optional<QualifiedAnchor> qualified =
      QualifyAnchor(source, destination, disposition,
                    opener && opener->IsInPrimaryMainFrame(),
                    /*renderer_initiated=*/true, was_initiated_by_link_click,
                    has_transient_user_activation, /*from_context_menu=*/false,
                    is_form_submission, /*declarative_target_blank=*/true,
                    PeekTriggerDecision::kOpenPeek);
  if (qualified && TangentWorkspaceService::GetInstance()->TryOpenPeekNow(
                       std::move(qualified->intent))) {
    return true;
  }
  // Non-trigger (or busy-declined) new-window navigation from a displayed
  // favourite. Letting Chromium proceed "normally" creates the tab inside the
  // headless favourites host, where it is hidden and the click vanishes: route
  // it into the viewport's committed space instead.
  if (const std::optional<workspace::ViewportId> viewport =
          DisplayedFavoriteViewport(source)) {
    if (destination.is_valid()) {
      VLOG(1) << "tangent-diag: favourites new-window fallthrough routed to "
                 "committed space";
      TangentWorkspaceService::GetInstance()->OpenFavoriteFallthroughTab(
          *viewport, destination,
          disposition != ui::mojom::WindowOpenDisposition::kNewBackgroundTab);
      return true;
    }
  }
  return false;
}

} // namespace tangent
