// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/tabs/tab_targets.h"

#include <algorithm>
#include <utility>

#include "base/strings/stringprintf.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/search_engines/template_url_service_factory.h"
#include "chrome/browser/ui/navigator/browser_navigator.h"
#include "chrome/browser/ui/navigator/browser_navigator_params.h"
#include "chrome/browser/ui/chrome_pages.h"
#include "chrome/common/webui_url_constants.h"
#include "components/search_engines/search_engine_type.h"
#include "components/search_engines/template_url.h"
#include "components/search_engines/template_url_service.h"
#include "components/tabs/public/split_tab_data.h"
#include "net/http/http_request_headers.h"
#include "services/network/public/cpp/resource_request_body.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_media_controller.h"
#include "tangent/browser/ui/views/tangent_saved_data_controller.h"
#include "tangent/browser/ui/views/tangent_saved_tabs_controller.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"

namespace tangent {

using browser_view_internal::CommittedDisplayContext;
using browser_view_internal::FindProfileLiveTab;
using browser_view_internal::GlobalProfileProjectionObserver;
using browser_view_internal::PackRgbaHex;
using browser_view_internal::ParseTabTarget;
using browser_view_internal::ParseTabUuid;
using browser_view_internal::SavedTargetForRow;
using browser_view_internal::ScheduleAllWindowProjectionFanout;
using browser_view_internal::TabTargetForContents;
using browser_view_internal::TangentNavigationUrl;
using browser_view_internal::UuidBytesFromString;
using browser_view_internal::ValidatedDefaultProfileKey;
using browser_view_internal::VisibleProfiles;

namespace {

class NavigationTarget {
 public:
  static NavigationTarget Resolve(Browser* viewport,
                                  const std::string& viewport_id,
                                  const workspace::SpaceRecord& space,
                                  const std::string& target);
  Browser* owner() const { return owner_; }
  content::WebContents* current() const { return current_; }

 private:
  NavigationTarget(Browser* owner, content::WebContents* current)
      : owner_(owner), current_(current) {}
  raw_ptr<Browser> owner_;
  raw_ptr<content::WebContents> current_;
};

NavigationTarget NavigationTarget::Resolve(Browser* viewport,
                                         const std::string& viewport_id,
                                         const workspace::SpaceRecord& space,
                                         const std::string& target) {
  const DisplayContext display =
      CommittedDisplayContext(viewport, viewport_id, space.id.value());
  // A space can be nonempty while every tab is shown in another window.
  // Only this viewport's verified page can be a current-tab destination.
  content::WebContents* current =
      target == "new_tab" ? nullptr : display.contents.get();
  Browser* owner = current ? display.contents_host.get()
                           : display.owner_browser.get();
  if (!owner || owner->IsDeleteScheduled() ||
      owner->capabilities()->IsAttemptingToCloseBrowser() ||
      !ProfileOwnsRuntimeKey(owner->GetProfile(), space.profile_key.value())) {
    return {nullptr, nullptr};
  }
  return {owner, current};
}

// A null handle means create a pair. No result means the gesture must
// continue through normal navigation, without intercepting the request.
std::optional<tabs::TabHandle> SplitLinkPeer(tabs::TabInterface& tab) {
  const auto split = tab.GetSplit();
  if (!split) {
    return tabs::TabHandle::Null();
  }
  auto* home = PhysicalTabOwner::ForTab(tab).window();
  TabStripModel* model = home ? home->GetTabStripModel() : nullptr;
  if (!model || !model->ContainsSplit(*split)) {
    return std::nullopt;
  }
  const auto panes = model->GetSplitData(*split)->ListTabs();
  if (panes.size() != 2 || (panes[0] != &tab && panes[1] != &tab)) {
    return std::nullopt;
  }
  return panes[panes[0] == &tab ? 1 : 0]->GetHandle();
}

}  // namespace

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
  input_claims_ = claims;
  if (gpui_handle_) {
    SetInputClaimsGpuiMac(gpui_handle_, claims);
  }
}

int TangentBrowserView::NonClientHitTest(const gfx::Point& point) {
  // `point` arrives in BrowserView coordinates (top-down DIP) — the same
  // space GPUI's zone rects are expressed in. A whole-window input claim
  // outranks even the previous frame's drag zones. HTCAPTION would give
  // AppKit the press before the menu could see its outside click.
  if (gpui_transient_ui_open_ || gpui_captures_page_pointer_) {
    return HTCLIENT;
  }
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

void TangentBrowserView::OnEventMediaControl(const base::DictValue& event) {
  std::optional<workspace::TabTarget> target = ParseTabTarget(event);
  const std::string* control = event.FindString("control");
  if (target && control && media_controller_ &&
      TangentWorkspaceService::GetInstance()->Resolve(*target)) {
    media_controller_->Control(target->profile_key.value(),
                               target->tab_id.value(), *control);
  }
}

void TangentBrowserView::OnEventMediaSeek(const base::DictValue& event) {
  std::optional<workspace::TabTarget> target = ParseTabTarget(event);
  std::optional<double> position_ms = event.FindDouble("position_ms");
  if (target && position_ms && *position_ms >= 0.0 && media_controller_ &&
      TangentWorkspaceService::GetInstance()->Resolve(*target)) {
    media_controller_->SeekTo(
        target->profile_key.value(), target->tab_id.value(),
        base::Milliseconds(static_cast<int64_t>(*position_ms)));
  }
}

void TangentBrowserView::OnEventMediaTabSelected(const base::DictValue& event) {
  std::optional<workspace::TabTarget> target = ParseTabTarget(event);
  if (!target || viewport_id().empty()) {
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
      viewport_id(), target_space,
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
  if (!tab_uuid.is_valid() || viewport_id().empty() ||
      browser()->IsDeleteScheduled() ||
      browser()->capabilities()->IsAttemptingToCloseBrowser()) {
    return;
  }

  // One entry point: the workspace service's SelectTab op. The coordinator
  // serializes the checked native attach, records this viewport's displayed
  // tab, and — when this viewport is focused — activates the tab in the host
  // model (host activation follows focus). Never a direct host ActivateTabAt or
  // native re-parent here.
  TangentWorkspaceService::GetInstance()->SelectTab(
      viewport_id(), std::move(target),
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
  const GURL url = ResolveTypedInput(input);
  if (!url.is_valid()) {
    return;
  }
  OpenGpuiUrl(target, url);
}

void TangentBrowserView::HandleSearchClipboardImage(const std::string& target) {
  ClipboardImageData image;
  if (!ReadClipboardImageMac(&image) || image.bytes.empty()) {
    return;
  }

  Profile* profile = DisplayedProfile();
  if (!profile) {
    return;
  }
  TemplateURLService* service =
      TemplateURLServiceFactory::GetForProfile(profile);
  if (!service) {
    return;
  }

  const TemplateURL* provider = service->GetDefaultSearchProvider();
  if (!provider ||
      !provider->image_url_ref().IsValid(service->search_terms_data())) {
    // Configured default search engine has no image search endpoint: fall back
    // to Google (prepopulate_id == 1) or any configured engine that supports
    // search-by-image.
    provider = nullptr;
    for (const TemplateURL* candidate : service->GetTemplateURLs()) {
      if (!candidate ||
          !candidate->image_url_ref().IsValid(service->search_terms_data())) {
        continue;
      }
      if (candidate->prepopulate_id() == 1) {
        provider = candidate;
        break;
      }
      if (!provider) {
        provider = candidate;
      }
    }
  }
  if (!provider) {
    return;
  }

  TemplateURLRef::SearchTermsArgs search_args((std::u16string()));
  search_args.image_thumbnail_content.assign(image.bytes.begin(),
                                             image.bytes.end());
  search_args.image_thumbnail_content_type = image.content_type;
  search_args.image_original_size = image.original_size;
  if (provider->GetEngineType(service->search_terms_data()) ==
      SEARCH_ENGINE_GOOGLE) {
    search_args.processed_image_dimensions =
        base::NumberToString(image.downscaled_size.width()) + "," +
        base::NumberToString(image.downscaled_size.height());
  }

  TemplateURLRef::PostContent post_content;
  const GURL search_url(provider->image_url_ref().ReplaceSearchTerms(
      search_args, service->search_terms_data(), &post_content));
  if (!search_url.is_valid()) {
    return;
  }

  const std::string space_id = ActiveSpaceIdString();
  const std::optional<workspace::SpaceRecord> space =
      TangentWorkspaceService::GetInstance()->FindSpace(space_id);
  if (!space) {
    return;
  }

  const auto destination = NavigationTarget::Resolve(
      BrowserForInterface(browser()), viewport_id(), *space, target);
  Browser* owner = destination.owner();
  auto* current = destination.current();
  if (!owner) {
    LOG(ERROR) << "Cannot launch image search: committed space has no host "
               << space_id;
    return;
  }

  const std::string& content_type = post_content.first;
  const std::string& post_data = post_content.second;

  if (current) {
    content::NavigationController::LoadURLParams load_params(search_url);
    load_params.transition_type = ui::PAGE_TRANSITION_LINK;
    if (!post_data.empty()) {
      load_params.load_type =
          content::NavigationController::LOAD_TYPE_HTTP_POST;
      load_params.post_data =
          network::ResourceRequestBody::CreateFromCopyOfBytes(
              base::as_byte_span(post_data));
      load_params.extra_headers = base::StringPrintf(
          "%s: %s\r\n", net::HttpRequestHeaders::kContentType,
          content_type.c_str());
    }
    current->GetController().LoadURLWithParams(load_params);
    return;
  }

  NavigateParams params(owner, search_url, ui::PAGE_TRANSITION_LINK);
  params.disposition = ui::mojom::WindowOpenDisposition::kNewForegroundTab;
  params.tabstrip_index = -1;
  params.tabstrip_add_types = AddTabTypes::ADD_ACTIVE;
  if (!post_data.empty()) {
    params.post_data = network::ResourceRequestBody::CreateFromCopyOfBytes(
        base::as_byte_span(post_data));
    params.extra_headers = base::StringPrintf(
        "%s: %s\r\n", net::HttpRequestHeaders::kContentType,
        content_type.c_str());
  }
  Navigate(&params);
  content::WebContents* contents = params.navigated_or_inserted_contents;
  if (!contents ||
      Profile::FromBrowserContext(contents->GetBrowserContext()) !=
          owner->GetProfile()) {
    LOG(ERROR) << "Image search tab has no profile-consistent WebContents for "
                  "space "
               << space_id;
    return;
  }
  TangentTabId::GetOrCreate(contents);
  if (TangentTabId::Get(contents)) {
    HandleTabSelected(TabTargetForContents(contents));
  } else {
    ReconcileCommittedPresentationFromHost();
  }
  SyncTabsToAllWindows();
  SyncSavedTabsToAllWindows();
}

GURL TangentBrowserView::ResolveTypedInput(const std::string& input) {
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
  return url;
}

void TangentBrowserView::OpenGpuiUrl(const std::string& target,
                                     const GURL& url) {
  // Saved passwords, addresses and cards are the regular profile's: an
  // Incognito window has no page for them. Chromium sends its own such pages
  // to a regular window, but knows them by their chrome:// address.
  Profile* const displayed = DisplayedProfile();
  if (displayed && displayed->IsOffTheRecord() &&
      SavedDataPage::Find(url.spec())) {
    NavigateParams params(displayed->GetOriginalProfile(), url,
                          ui::PAGE_TRANSITION_AUTO_TOPLEVEL);
    params.disposition = ui::mojom::WindowOpenDisposition::kNewForegroundTab;
    params.window_action = NavigateParams::WindowAction::kShowWindow;
    Navigate(&params);
    return;
  }

  const std::string space_id = ActiveSpaceIdString();
  if (space_id.empty()) {
    // The window shows before its first space is loaded. Cmd+comma pressed
    // then opens Settings once there is a space to open it in; a second press
    // asks for the same thing.
    if (std::pair request(target, url);
        !std::ranges::contains(urls_waiting_for_space_, request)) {
      urls_waiting_for_space_.push_back(std::move(request));
    }
    return;
  }
  const std::optional<workspace::SpaceRecord> space =
      TangentWorkspaceService::GetInstance()->FindSpace(space_id);
  if (!space) {
    return;
  }

  const auto destination = NavigationTarget::Resolve(
      BrowserForInterface(browser()), viewport_id(), *space, target);
  Browser* owner = destination.owner();
  auto* current = destination.current();

  if (current) {
    if (owner && transplant_controller_) {
      transplant_controller_->LoadInCurrent(url);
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

void TangentBrowserView::OpenUrlsWaitingForSpace() {
  if (urls_waiting_for_space_.empty()) {
    return;
  }
  // Not from inside the publication that brought the space.
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(
                     [](base::WeakPtr<TangentBrowserView> view) {
                       if (!view) {
                         return;
                       }
                       for (const auto& [target, url] :
                            std::exchange(view->urls_waiting_for_space_, {})) {
                         // The chrome shows Settings where it's already open,
                         // and could not know that then.
                         content::WebContents* open =
                             target == "new_tab" ? view->DrawnPageInSpace(url)
                                                 : nullptr;
                         if (open) {
                           view->HandleTabSelected(TabTargetForContents(open));
                         } else {
                           view->OpenGpuiUrl(target, url);
                         }
                       }
                     },
                     weak_factory_.GetWeakPtr()));
}

content::WebContents* TangentBrowserView::DrawnPageInSpace(const GURL& url) {
  Browser* const host =
      CommittedDisplayContext(BrowserForInterface(browser()), viewport_id(),
                              ActiveSpaceIdString())
          .owner_browser;
  TabStripModel* const tabs = host ? host->tab_strip_model() : nullptr;
  for (int i = 0; tabs && i < tabs->count(); ++i) {
    content::WebContents* const page = tabs->GetWebContentsAt(i);
    if (page->GetVisibleURL() == url && IsSecantOwnedPage(page) &&
        TangentTabId::Get(page)) {
      return page;
    }
  }
  return nullptr;
}

// An Incognito window can't show Settings pages; the navigation goes to a
// regular window of the same profile, as from Tangent's Settings.
void TangentBrowserView::ShowIncognitoClearBrowsingDataDialog() {
  OpenGpuiUrl("new_tab",
              chrome::GetSettingsUrl(chrome::kClearBrowserDataSubPage));
}

void TangentBrowserView::ShowIncognitoHistoryDisclaimerDialog() {
  HandleBrowserCommand(IDC_SHOW_HISTORY);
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

  // Snapshot the durable binding before tab creation. It owns identity while
  // the tab is unloaded; rematerialization must restore that UUID, not allocate
  // a new identity and rewrite a live-tab registry. Favorite rows never
  // materialize here: the row resolve below reroutes them into the per-profile
  // FAVORITES host.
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
      // Birth invariant: a favorite row must never materialize into a space
      // host. Upstream routing already branches favorites into
      // MaterializeOrActivateFavorite; enforcing it here makes a space-host
      // favorite birth impossible for any caller.
      VLOG(1) << "Tangent: favorite row " << saved_guid
              << " reached space materialization; rerouting to the "
                 "FAVORITES host";
      saved_tabs_->MaterializeOrActivateFavorite(*row, owner->GetProfile());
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
    // Favorites do not pin: favorite membership/order is the Favorites folder
    // walk, and the host's native pinned prefix is decoupled from it.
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
    contents = chrome::AddAndReturnTabAt(owner, url, /*index=*/-1,
                                         /*foreground=*/true);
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
  // Present the created tab through an EXPLICIT selection, never the refresh: a
  // focused viewport displaying a FAVORITE deliberately keeps the favorite
  // across refreshes (the reducer carve-out), so a refresh-presented creation
  // would never appear while a favorite is displayed (Cmd+T and a URL would
  // seem to open nothing). A user-initiated creation is the explicit selection
  // that legitimately leaves the favorite.
  if (TangentTabId::Get(contents)) {
    HandleTabSelected(TabTargetForContents(contents));
  } else {
    ReconcileCommittedPresentationFromHost();
  }
  SyncTabsToAllWindows();
  SyncSavedTabsToAllWindows();
}

web_modal::WebContentsModalDialogHost*
TangentBrowserView::GetWebContentsModalDialogHost() {
  if (!modal_dialog_host_) {
    modal_dialog_host_ = std::make_unique<ModalDialogHost>(this);
  }
  return modal_dialog_host_.get();
}

web_modal::WebContentsModalDialogHost*
TangentBrowserView::GetWebContentsModalDialogHostFor(
    content::WebContents* web_contents) {
  const bool internal = IsInternalBrowser(browser());
  TangentBrowserView* presenter = this;
  if (internal) {
    // Browser::SetAsDelegate can install the owner's delegate on insertion.
    // Web-modal dialogs reparent to this host *after* Widget::Init and use
    // it again on sheet changes, while the page is ignoring input.
    auto target = PresentationTarget::ForPage(web_contents);
    presenter = target.window() ? ForBrowser(target.window()) : nullptr;
  }
  auto* transplant = presenter ? presenter->transplant_controller() : nullptr;
  if (transplant) {
    if (auto* pane_host = transplant->StockDialogHostFor(web_contents)) {
      return pane_host;
    }
  }
  return internal ? BrowserView::GetWebContentsModalDialogHostFor(web_contents)
                  : GetWebContentsModalDialogHost();
}

std::unique_ptr<FindBar> TangentBrowserView::CreateFindBar() {
  return std::make_unique<surfaces::TangentFindBar>();
}

void TangentBrowserView::ConfirmBrowserCloseWithPendingDownloads(
    int download_count,
    DownloadCloseType dialog_type,
    base::OnceCallback<void(bool)> callback) {
  surfaces::WindowConfirmation::AskOnce(
      surfaces::WindowConfirmation::WindowToAskIn(GetNativeWindow()),
      {GpuiConfirm::kCloseWithDownloads,
       {},
       static_cast<uint32_t>(download_count)},
      base::BindOnce(
          [](base::OnceCallback<void(bool)> close, bool confirmed, bool,
             const std::string&) {
            std::move(close).Run(confirmed);
          },
          std::move(callback)));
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

void TangentBrowserView::OnTabPinnedStateChanged(tabs::TabHandle tab) {
  BrowserView::OnTabPinnedStateChanged(tab);
  // Repopulate the pinned favicon grid the instant a tab's pin state flips,
  // even when pinning does not move it (which would not fire
  // OnTabStripModelChanged).
  SyncTabsToAllWindows();
}

void TangentBrowserView::HandleTabClosed(workspace::TabTarget command) {
  // A saved split is loaded or unloaded whole: closing any pane unloads the
  // group. Its rows stay.
  const std::vector<workspace::TabTarget> panes =
      saved_tabs_->LoadedSavedSplitPanes(command);
  if (!panes.empty()) {
    TangentWorkspaceService::GetInstance()->CloseSplitTabs(viewport_id(), panes);
    return;
  }
  // A target that no longer resolves is a stale command: nothing to close.
  TangentWorkspaceService::GetInstance()->CloseTab(command);
}

void TangentBrowserView::HandleTabFavoriteSet(
    workspace::TabTarget command, bool favorite,
    std::optional<workspace::SavedId> before) {
  const auto target = TangentWorkspaceService::GetInstance()->Resolve(command);
  if (!target || target.host->tab_strip_model()->GetIndexOfWebContents(
                     target.contents) == TabStripModel::kNoTab) {
    return;
  }
  // A favorite is a row in the profile's Favorites folder; SetFavorite MOVES
  // the tab's durable row between that folder and a space's folder. The gesture
  // states the result it wants: a toggle read the state back here, so a drag
  // meant to demote could promote. The host model's pinned prefix is not a
  // favorite fact and is never read.
  Profile* profile = target.host->GetProfile();
  TangentSavedTabBridge* bridge =
      profile ? TangentSavedTabBridge::GetForProfile(profile) : nullptr;
  // A favorite has no space of its own: it demotes into the space this
  // window shows. A space tab promotes from its own space.
  const std::string space_string =
      target.is_favorite
          ? TangentWorkspaceService::GetInstance()->CommittedSpaceId(
                viewport_id())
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
    // (TangentSavedTabsController::SaveTab stamps the tab's UUID onto the new
    // row), then promote it below.
    saved_tabs_->SaveTab(command, /*before=*/std::nullopt);
    row = bridge->RowForTabId(space_id, tab_uuid);
  }
  if (!row || row->is_favorite == favorite) {
    return;
  }
  workspace::SavedTarget saved = SavedTargetForRow(profile, space_id, *row);
  TangentWorkspaceService::FavoriteMutationCallback compensation;
  if (minted) {
    // That row exists only for this pin. A pin that does not commit removes it
    // again through the saved-row gateway; without this, a failed favourite
    // left the tab saved, which the user never asked for.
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
      std::move(compensation), std::move(before));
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
  // The anchor is resolved here, against the model the move mutates. An anchor
  // that has closed or left this host refuses instead.
  const std::optional<split_tabs::SplitTabId> moving_split =
      model->GetSplitForTab(from_index);
  int move_start = from_index;
  int move_len = 1;
  if (moving_split.has_value()) {
    if (const split_tabs::SplitTabData* split_data =
            model->GetSplitData(*moving_split)) {
      const gfx::Range range = split_data->GetIndexRange();
      move_start = static_cast<int>(range.start());
      move_len = std::max(1, static_cast<int>(range.length()));
    }
  }
  int to_index = std::max(0, model->count() - move_len);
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
    if (anchor_index >= move_start && anchor_index < move_start + move_len) {
      return;
    }
    // ReorderTab takes the FINAL start index: in front of an anchor that sits
    // after the moving tab/split is `move_len` lower once the moving item
    // leaves its slot.
    to_index =
        anchor_index > move_start ? anchor_index - move_len : anchor_index;
  }
  if (to_index != move_start && !service->ReorderTab(command, to_index)) {
    // The old order stands, and the projection below shows it.
    VLOG(1) << "Tangent: tab reorder refused";
  }
  SyncTabsToAllWindows();
}

void TangentBrowserView::HandleSplitCreate(
    workspace::TabTarget target,
    std::optional<workspace::SplitSide> side,
    bool place_at_target) {
  TangentWorkspaceService::GetInstance()->CreateSplit(
      viewport_id(), std::move(target), {}, side, place_at_target);
}

void TangentBrowserView::HandleSplitRatioCommitted(workspace::TabTarget target,
                                                   double ratio) {
  // GPUI holds the dragged ratio until pane facts arrive. A committed ratio
  // arrives through the presenter's relayout; a refused one changes no fact,
  // so the standing facts are pushed again either way and the in-flight
  // value is dropped.
  workspace::TabTarget pane = target;
  TangentWorkspaceService::GetInstance()->SetSplitRatio(
      viewport_id(), std::move(target), ratio,
      base::BindOnce(&TangentBrowserView::OnSplitShapeAnswered,
                     weak_factory_.GetWeakPtr(), std::move(pane)));
}

void TangentBrowserView::HandleSplitSwap(workspace::TabTarget target) {
  workspace::TabTarget pane = target;
  TangentWorkspaceService::GetInstance()->SwapSplit(
      viewport_id(), std::move(target),
      base::BindOnce(&TangentBrowserView::OnSplitShapeAnswered,
                     weak_factory_.GetWeakPtr(), std::move(pane)));
}

void TangentBrowserView::HandleSplitSetLayout(workspace::TabTarget target,
                                              workspace::SplitLayout layout) {
  workspace::TabTarget pane = target;
  TangentWorkspaceService::GetInstance()->SetSplitLayout(
      viewport_id(), std::move(target), layout,
      base::BindOnce(&TangentBrowserView::OnSplitShapeAnswered,
                     weak_factory_.GetWeakPtr(), std::move(pane)));
}

void TangentBrowserView::OnSplitShapeAnswered(
    workspace::TabTarget pane,
    workspace::TabSelectionOutcome outcome) {
  if (outcome == workspace::TabSelectionOutcome::kSelected) {
    saved_tabs_->PersistSplitShape(pane);
  } else {
    VLOG(1) << "Tangent: split shape change refused ("
            << static_cast<int>(outcome) << ")";
  }
  if (tangent_layout_) {
    tangent_layout_->RepushPaneFacts();
  }
}

void TangentBrowserView::HandleSplitReplacePane(
    workspace::TabTarget target,
    workspace::TabTarget replacement,
    std::optional<workspace::SplitSide> side) {
  // The dropped tab becomes the active pane: it is what the user reached
  // for. A saved split's pane is never replaced: its rows are its panes.
  if (saved_tabs_->SavedSplitFolderOf(target)) {
    VLOG(1) << "Tangent: a saved split's pane is not replaced";
    return;
  }
  TangentWorkspaceService::GetInstance()->ReplaceSplitPane(
      viewport_id(), std::move(target), std::move(replacement),
      /*replacement_active=*/true,
      base::BindOnce(
          [](base::WeakPtr<TangentBrowserView> view,
             workspace::TabSelectionOutcome outcome) {
            if (outcome != workspace::TabSelectionOutcome::kSelected) {
              VLOG(1) << "Tangent: split pane replace refused ("
                      << static_cast<int>(outcome) << ")";
            }
            if (view) {
              view->SyncTabsToAllWindows();
            }
          },
          weak_factory_.GetWeakPtr()), side);
}

// static
bool TangentBrowserView::OpenLinkInSplitFrom(content::WebContents* source,
                                             const GURL& url) {
  const base::Uuid* tab_id = source ? TangentTabId::Get(source) : nullptr;
  Profile* profile =
      source ? Profile::FromBrowserContext(source->GetBrowserContext())
             : nullptr;
  if (!tab_id || !tab_id->is_valid() || !profile || !url.is_valid()) {
    return false;
  }
  auto* tab = tabs::TabInterface::MaybeGetFromContents(source);
  const auto peer = tab ? SplitLinkPeer(*tab) : std::nullopt;
  if (!peer) {
    return false;
  }
  workspace::TabTarget target{workspace::ProfileKey(ProfileRuntimeKey(profile)),
                              workspace::TabId(tab_id->AsLowercaseString())};
  const std::string viewport =
      TangentWorkspaceService::GetInstance()->DisplayingViewportId(
          target.profile_key.value(), target.tab_id.value());
  if (viewport.empty()) {
    return false;
  }
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    TangentBrowserView* view = window ? ForBrowser(window) : nullptr;
    if (view && view->has_gpui_bridge() && view->viewport_id() == viewport) {
      base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE, base::BindOnce(&TangentBrowserView::HandleOpenLinkInSplit,
                                    view->weak_factory_.GetWeakPtr(),
                                    std::move(target), tab->GetHandle(), *peer, url));
      return true;
    }
  }
  return false;
}

void TangentBrowserView::HandleOpenLinkInSplit(workspace::TabTarget source,
                                               tabs::TabHandle origin,
                                               tabs::TabHandle peer,
                                               const GURL& url) {
  auto* service = TangentWorkspaceService::GetInstance();
  const auto live = service->Resolve(source);
  auto* tab = origin.Get();
  if (!live || !tab || tab->GetContents() != live.contents ||
      service->DisplayingViewportId(source.profile_key.value(),
                                    source.tab_id.value()) != viewport_id() ||
      SplitLinkPeer(*tab) != peer) {
    return;
  }
  if (auto* partner = peer.Get()) {
    auto* other = partner->GetContents();
    if (other && !TangentContentEngine::RouteLoad(other, url)) {
      other->GetController().LoadURL(url, content::Referrer(),
                                     ui::PAGE_TRANSITION_LINK, std::string());
    }
    return;
  }
  service->OpenUrlInSplit(viewport_id(), std::move(source), url,
                          workspace::SplitSide::kRight);
}

void TangentBrowserView::HandleSplitOpenUrl(workspace::TabTarget anchor,
                                            const std::string& input,
                                            workspace::SplitSide side) {
  const GURL url = ResolveTypedInput(input);
  if (!url.is_valid()) {
    VLOG(1) << "Tangent: split_open_url input resolves to no URL";
    return;
  }
  TangentWorkspaceService::GetInstance()->OpenUrlInSplit(
      viewport_id(), std::move(anchor), url, side);
}

void TangentBrowserView::HandleSplitClose(workspace::TabTarget target) {
  // Separating a saved split separates its folder too (all rows stay, as
  // sibling saved rows), so a saved split never sits loaded but unsplit.
  // The folder is gone before SeparateSplit closes the live split here.
  if (const std::optional<workspace::SavedTarget> folder =
          saved_tabs_->SavedSplitFolderOf(target)) {
    saved_tabs_->SeparateSplit(*folder, std::move(target));
    return;
  }
  TangentWorkspaceService::GetInstance()->CloseSplit(viewport_id(),
                                                     std::move(target));
}

void TangentBrowserView::OnSplitTabChanged(const SplitTabChange& change) {
  // Drive the stock views path first (ShowSplitView / UpdateSplitVisualData /
  // CloseSplitView) so MultiContentsView lays the two panes out at the island.
  // For a HIDDEN host this is neutered at the source
  // (ShouldBindActiveContentsToBrowserView guards all four split-state
  // functions): a hidden host's MultiContentsView never enters split state.
  BrowserView::OnSplitTabChanged(change);

  // Hide Chrome's per-pane URL chips so GPUI owns the split look. The layout
  // preserves each mini-toolbar's own GetVisible(), so this sticks until the
  // next UpdateContentsBorderAndOverlay (theme/active change) re-shows them —
  // which is why it is re-applied on every OnSplitTabChanged.
  if (MultiContentsView* mcv = multi_contents_view()) {
    for (ContentsContainerView* container : mcv->contents_container_views()) {
      if (MultiContentsViewMiniToolbar* mini = container->mini_toolbar()) {
        mini->SetVisible(false);
      }
    }
  }

  // Split-fact transition on a hidden host: creating or dissolving a split
  // changes what the two-pane presenter must show WITHOUT any active-tab
  // movement (AddToNewSplit/RemoveSplit keep the active tab), so the
  // strip-observer reconcile above never fires for it. Reconcile the committed
  // viewports so the deferred RefreshPresentation resolves the Split (or
  // collapses back to Single) through the presentation seam.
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
    view->FailProfileCreation(
        generation, name.empty() ? "Enter a profile name."
                                 : "Profile creation is disabled by policy.");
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
    view->FailProfileCreation(
        generation, "Couldn’t create that profile. Please try again.");
    return;
  }

  ProfileManager* manager = g_browser_process->profile_manager();
  ProfileAttributesEntry* entry =
      manager
          ? manager->GetProfileAttributesStorage().GetProfileAttributesWithPath(
                profile->GetPath())
          : nullptr;
  if (!entry || entry->IsOmitted() || entry->IsSigninRequired()) {
    view->FailProfileCreation(generation, "The new profile isn’t available.");
    return;
  }
  const std::string profile_key = profile->GetPath().BaseName().AsUTF8Unsafe();
  const std::string profile_name = base::UTF16ToUTF8(entry->GetName());
  if (const auto* draft = std::get_if<DraftProfileCreationContext>(&context)) {
    if (view->space_draft_generation_ != draft->draft_generation) {
      view->active_profile_creation_generation_.reset();
      return;
    }
    WindowSetProfileCreationResultGpuiMac(view->gpui_handle_,
                                          draft->sheet_generation, &profile_key,
                                          &profile_name, nullptr);
    return;
  }

  const auto& rebind = std::get<RebindProfileCreationContext>(context);
  if (view->viewport_id() != rebind.viewport_id ||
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
            if (!view || view->viewport_id() != viewport_id ||
                view->active_profile_creation_generation_ !=
                    std::optional<uint64_t>(generation) ||
                view->profile_sheet_rebind_space_id_ != space_id) {
              return;
            }
            if (result.outcome == workspace::RebindOutcome::kNotCommitted ||
                !result.profile_binding_committed) {
              view->FailProfileCreation(
                  generation,
                  "The profile was created, but the Space couldn’t be moved.");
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
            WindowSetProfileCreationResultGpuiMac(view->gpui_handle_,
                                                  generation, &profile_key,
                                                  rebind_notice, nullptr);
          },
          view->weak_factory_.GetWeakPtr(), rebind.sheet_generation,
          rebind.space_id, rebind.viewport_id, profile_key, profile_name));
}

void TangentBrowserView::FailProfileCreation(uint64_t generation,
                                             const std::string& error) {
  active_profile_creation_generation_.reset();
  WindowSetProfileCreationResultGpuiMac(gpui_handle_, generation, nullptr,
                                        nullptr, &error);
}

std::string TangentBrowserView::ActiveSpaceIdString() {
  // Pure read of the workspace service's committed presentation. Empty until
  // the first selection commits (callers fail closed); the persisted catalog
  // default is consulted exactly once, in StartupDefaultSpaceId.
  if (viewport_id().empty()) {
    return std::string();
  }
  return TangentWorkspaceService::GetInstance()->CommittedSpaceId(viewport_id());
}

Profile* TangentBrowserView::DisplayedProfile() {
  std::optional<workspace::SpaceRecord> space =
      TangentWorkspaceService::GetInstance()->FindSpace(ActiveSpaceIdString());
  if (!space) {
    return nullptr;
  }
  const std::string& key = space->profile_key.value();
  if (ProfileOwnsRuntimeKey(browser()->GetProfile(), key)) {
    return browser()->GetProfile();
  }
  ProfileManager* manager = g_browser_process->profile_manager();
  base::FilePath user_data_dir;
  if (manager &&
      base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
    const std::optional<workspace::DurableProfileKey> durable_profile =
        workspace::DurableProfileKey::CreateExact(key);
    Profile* loaded = durable_profile
                          ? manager->GetProfileByPath(user_data_dir.Append(
                                durable_profile->basename().path()))
                          : nullptr;
    if (ProfileOwnsRuntimeKey(loaded, key)) {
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
      .viewport_valid = !viewport_id().empty() && !headless_home_browser_ &&
                        transplant_controller_,
      .target_exists = space.has_value(),
      .identical_target_pending =
          !viewport_id().empty() &&
          service->PendingTargetSpaceId(viewport_id()) == space_id,
  };
  // The FTUX closes its editable command before this event arrives and keeps an
  // inert exit snapshot while it waits. Every preflight rejection must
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
  // The startup default rides the same pipeline through the YIELDING entry: it
  // fills an untouched viewport but must never stomp a selection the user
  // already made or has in flight.
  auto callback = base::BindOnce(&TangentBrowserView::OnSpaceSelectionFinished,
                                 weak_factory_.GetWeakPtr(), space_id);
  if (startup_default) {
    service->SelectStartupSpace(viewport_id(), space_id, std::move(callback));
  } else {
    service->SelectSpace(viewport_id(), space_id, std::move(callback));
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
  // unchanged committed space. Rust can then restore the draft to Editing; the
  // same-space projection observes a live command and cannot accidentally drain
  // its retained snapshot instead.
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
      tabs_projection_->SyncTabs();
      RebindExtensionActionsToDisplayedProfile();
      return;
  }
}

void TangentBrowserView::EmitSpaceSelectionRequestReceipt(
    const std::string& space_id,
    SpaceSelectionRequestOutcome outcome) {
  WindowSetSpaceSelectionRequestResultGpuiMac(gpui_handle_, space_id, outcome);
}

void TangentBrowserView::SyncGlobalSpacesToGpui() {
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
    info.host_bound = space.host.has_value();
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
}

void TangentBrowserView::SyncSpaceWindowStateToGpui() {
  if (!gpui_handle_) {
    return;
  }
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  // Active space is per-window: this viewport's PENDING selection target
  // while one is in flight (identity-only "loading" rendering — while a
  // profile loads, the viewport renders the target space's identity only;
  // docs/tab-model.md, "Profile binding and lifetime"), else its committed
  // space. Never the process-global persisted startup default.
  const std::string pending = viewport_id().empty()
                                  ? std::string()
                                  : service->PendingTargetSpaceId(viewport_id());
  std::optional<workspace::SpaceRecord> displayed_space =
      service->FindSpace(pending.empty() ? ActiveSpaceIdString() : pending);
  if (displayed_space) {
    const std::array<uint8_t, 16> id =
        UuidBytesFromString(displayed_space->id.value());
    // The seal is the window's creation-time identity: GPUI created this window
    // sealed iff its profile is off the record, and only such a window is
    // committed to its ephemeral space. It is one-way, so a sync before the
    // space commits sends nothing rather than an unseal.
    if (browser()->GetProfile()->IsOffTheRecord() &&
        displayed_space->lifetime == workspace::SpaceLifetime::kEphemeral) {
      WindowSealToSpaceGpuiMac(gpui_handle_, id.data());
    }
    SetActiveSpaceGpuiMac(gpui_handle_, id.data());
    if (!theme_backdrop_driven_by_rust_) {
      WindowSetThemeBackdropGpuiMac(
          gpui_handle_, displayed_space->theme_translucency,
          /*is_light=*/displayed_space->theme_appearance != 0);
    }
  } else {
    SetActiveSpaceGpuiMac(gpui_handle_, nullptr);
    if (!theme_backdrop_driven_by_rust_) {
      WindowSetThemeBackdropGpuiMac(gpui_handle_, 0.0, /*is_light=*/false);
    }
  }
}

void TangentBrowserView::SyncProfilesToGpui() {
  ProfileManager* profile_manager =
      g_browser_process ? g_browser_process->profile_manager() : nullptr;
  std::vector<GpuiProfileInfo> gpui_profiles;
  for (ProfileAttributesEntry* entry : VisibleProfiles(profile_manager)) {
    gpui_profiles.push_back({entry->GetPath().BaseName().AsUTF8Unsafe(),
                             base::UTF16ToUTF8(entry->GetName())});
  }
  SetProfilesGpuiMac(gpui_profiles,
                     ValidatedDefaultProfileKey(profile_manager));
}

void TangentBrowserView::ReportProfileDeletionRefused(
    const std::string& profile_key,
    ProfileDeletionRefusal reason) {
  ProfileDeletionRefusedGpuiMac(profile_key, reason);
}

void TangentBrowserView::SurfaceCatalogAuthorityFailureInEveryWindow() {
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (!window || window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->IsDeleteScheduled() ||
        GetInternalBrowserRole(window->GetSessionID().id()) !=
            InternalBrowserRole::kNone) {
      continue;
    }
    TangentBrowserView* tangent_view = TangentBrowserView::ForBrowser(window);
    if (tangent_view && tangent_view->has_gpui_bridge()) {
      tangent_view->SurfaceCatalogAuthorityFailureIfNeeded();
    }
  }
}

void TangentBrowserView::ReportExtensionRefusal(ExtensionRefusalFact fact) {
  ExtensionRefusedGpuiMac(fact);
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
  // favicon controller's resync -- and a pass for each would mean a complete
  // pass over every window, serializing every tab plus favicon bytes plus the
  // extension presentation.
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

}  // namespace tangent
