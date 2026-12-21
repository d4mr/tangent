// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/webkit/tangent_content_engine.h"

#include <memory>
#include <utility>

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/location.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "chrome/app/chrome_command_ids.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/sessions/session_service.h"
#include "chrome/browser/sessions/session_service_factory.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "components/favicon/content/content_favicon_driver.h"
#include "components/prefs/pref_service.h"
#include "components/prefs/scoped_user_pref_update.h"
#include "components/security_state/core/security_state.h"
#include "components/sessions/content/session_tab_helper.h"
#include "components/tabs/public/tab_interface.h"
#include "components/url_formatter/elide_url.h"
#include "content/public/browser/invalidate_type.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/browser_context.h"
#include "content/public/browser/favicon_status.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/navigation_throttle.h"
#include "content/public/browser/navigation_throttle_registry.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/render_process_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/common/isolated_world_ids.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/webkit/tangent_webkit_loader.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "ui/base/page_transition_types.h"
#include "url/origin.h"

namespace tangent {

namespace {

constexpr base::TimeDelta kCommitTimeout = base::Seconds(15);
constexpr base::TimeDelta kChromiumStorageExtractTimeout =
    base::Milliseconds(200);
constexpr int32_t kStorageHandoffIsolatedWorldId =
    content::ISOLATED_WORLD_ID_CONTENT_END + 8;

using Surface = webkit::TangentWebKitSurface;

const TangentContentEngine* ConstEngineOf(
    const content::WebContents* contents) {
  return contents ? TangentContentEngine::FromWebContents(contents) : nullptr;
}

const Surface::PageFacts* FactsOf(content::WebContents* contents) {
  TangentContentEngine* engine = TangentContentEngine::ForCarrier(contents);
  Surface* surface = engine ? engine->surface() : nullptr;
  return surface ? &surface->facts() : nullptr;
}

bool IsInPeekHost(content::WebContents* contents) {
  tabs::TabInterface* tab = tabs::TabInterface::MaybeGetFromContents(contents);
  BrowserWindowInterface* window =
      tab ? tab->GetBrowserWindowInterface() : nullptr;
  return window && GetInternalBrowserRole(window->GetSessionID().id()) ==
                       InternalBrowserRole::kPeek;
}

void Alert(content::WebContents* contents,
           const std::string& title,
           const std::string& message) {
  webkit::ShowWebKitAlert(contents ? TangentContentEngine::PresentedNativeView(
                                         contents)
                                   : gfx::NativeView(),
                          title, message);
}

class CarrierNavigationThrottle : public content::NavigationThrottle {
 public:
  using content::NavigationThrottle::NavigationThrottle;

  ThrottleCheckResult WillStartRequest() override {
    return TangentContentEngine::IsCarrier(navigation_handle()->GetWebContents())
               ? CANCEL_AND_IGNORE
               : PROCEED;
  }
  const char* GetNameForLogging() override {
    return "TangentCarrierNavigationThrottle";
  }
};

}  // namespace

TangentContentEngine::TangentContentEngine(content::WebContents* contents)
    : content::WebContentsUserData<TangentContentEngine>(*contents),
      content::WebContentsObserver(contents) {}

TangentContentEngine::~TangentContentEngine() = default;

// static
bool TangentContentEngine::IsCarrier(const content::WebContents* contents) {
  const TangentContentEngine* engine = ConstEngineOf(contents);
  return engine && engine->state_ == State::kWebKit;
}

// static
TangentContentEngine* TangentContentEngine::ForCarrier(
    content::WebContents* contents) {
  return IsCarrier(contents) ? FromWebContents(contents) : nullptr;
}

// static
webkit::PageEngine TangentContentEngine::EngineOf(
    const content::WebContents* contents) {
  return IsCarrier(contents) ? webkit::PageEngine::kWebKit
                             : webkit::PageEngine::kChromium;
}

// static
gfx::NativeView TangentContentEngine::PresentedNativeView(
    content::WebContents* contents) {
  if (!contents) {
    return gfx::NativeView();
  }
  TangentContentEngine* engine = FromWebContents(contents);
  if (!engine || !engine->presenting_) {
    return contents->GetNativeView();
  }
  engine->EnsureRestoredSurface();
  return engine->surface_ ? engine->surface_->native_view()
                          : contents->GetNativeView();
}

// static
bool TangentContentEngine::IsLoading(content::WebContents* contents) {
  if (!IsCarrier(contents)) {
    return contents && contents->ShouldShowLoadingUI();
  }
  const Surface::PageFacts* facts = FactsOf(contents);
  return facts && facts->loading;
}

// static
bool TangentContentEngine::CanGoBack(content::WebContents* contents) {
  if (!IsCarrier(contents)) {
    return contents && contents->GetController().CanGoBack();
  }
  const Surface::PageFacts* facts = FactsOf(contents);
  return facts && facts->can_go_back;
}

// static
bool TangentContentEngine::CanGoForward(content::WebContents* contents) {
  if (!IsCarrier(contents)) {
    return contents && contents->GetController().CanGoForward();
  }
  const Surface::PageFacts* facts = FactsOf(contents);
  return facts && facts->can_go_forward;
}

// static
bool TangentContentEngine::IsAudible(content::WebContents* contents) {
  if (!IsCarrier(contents)) {
    return contents && contents->IsCurrentlyAudible();
  }
  // WebKit reports playback, not sound: a silent video shows the speaker too.
  const Surface::PageFacts* facts = FactsOf(contents);
  return facts && facts->playing;
}

// static
bool TangentContentEngine::IsFullscreen(content::WebContents* contents) {
  if (!IsCarrier(contents)) {
    return contents && contents->IsFullscreen();
  }
  const Surface::PageFacts* facts = FactsOf(contents);
  return facts && facts->fullscreen;
}

// static
std::optional<uint8_t> TangentContentEngine::CarrierSecurityLevel(
    content::WebContents* contents) {
  if (!IsCarrier(contents)) {
    return std::nullopt;
  }
  const Surface::PageFacts* facts = FactsOf(contents);
  return static_cast<uint8_t>(facts && facts->secure ? security_state::SECURE
                                                     : security_state::NONE);
}

// static
std::optional<SkColor> TangentContentEngine::CarrierStripColor(
    content::WebContents* contents) {
  const Surface::PageFacts* facts = FactsOf(contents);
  return facts ? facts->strip_color : std::nullopt;
}

// static
bool TangentContentEngine::CanOfferWebKit(content::WebContents* contents) {
  return contents && !contents->IsBeingDestroyed() && !IsCarrier(contents) &&
         webkit::IsValidWebKitUrl(contents->GetLastCommittedURL()) &&
         !IsInPeekHost(contents);
}

// static
bool TangentContentEngine::CanRememberOrigin(content::WebContents* contents) {
  return contents && !contents->GetBrowserContext()->IsOffTheRecord() &&
         !IsInPeekHost(contents);
}

// static
bool TangentContentEngine::IsOriginRemembered(content::WebContents* contents) {
  if (!CanRememberOrigin(contents)) {
    return false;
  }
  PrefService* prefs =
      Profile::FromBrowserContext(contents->GetBrowserContext())->GetPrefs();
  if (!prefs->FindPreference(webkit::kWebKitOriginsPref)) {
    return false;
  }
  const TangentContentEngine* engine = ForCarrier(contents);
  return webkit::IsOriginRemembered(
      prefs->GetList(webkit::kWebKitOriginsPref),
      engine ? engine->CurrentUrl() : contents->GetLastCommittedURL());
}

// static
bool TangentContentEngine::SetOriginRemembered(content::WebContents* contents,
                                               bool remember) {
  if (!CanRememberOrigin(contents)) {
    return false;
  }
  PrefService* prefs =
      Profile::FromBrowserContext(contents->GetBrowserContext())->GetPrefs();
  if (!prefs->FindPreference(webkit::kWebKitOriginsPref)) {
    return false;
  }
  TangentContentEngine* engine = ForCarrier(contents);
  const GURL url =
      engine ? engine->CurrentUrl() : contents->GetLastCommittedURL();
  // Decided on a copy: a refused write must not even notify the pref.
  base::ListValue candidate =
      prefs->GetList(webkit::kWebKitOriginsPref).Clone();
  const webkit::RememberResult result =
      webkit::SetOriginRemembered(candidate, url, remember);
  if (result == webkit::RememberResult::kRejected) {
    return false;
  }
  if (result == webkit::RememberResult::kChanged) {
    prefs->SetList(webkit::kWebKitOriginsPref, std::move(candidate));
  }
  if (engine) {
    engine->facts_changed_.Notify();
  }
  return true;
}

// static
bool TangentContentEngine::RequestWebKit(content::WebContents* contents) {
  // Identity first: a contents outside Tangent's tab model has no display
  // claim to ask the workspace about, and WebKit is not loaded for it.
  if (!CanOfferWebKit(contents) || !TangentTabId::Get(contents) ||
      !TangentWorkspaceService::GetInstance()->IsTabDisplayedInAnyViewport(
          contents) ||
      !webkit::EnsureWebKitLoaded()) {
    return false;
  }
  CreateForWebContents(contents);
  TangentContentEngine* engine = FromWebContents(contents);
  if (engine->state_ != State::kChromium) {
    return false;
  }
  engine->BeginEnter(contents->GetLastCommittedURL());
  return true;
}

void TangentContentEngine::BeginEnter(const GURL& url) {
  state_ = State::kWebKitPreparing;
  surface_ = std::make_unique<Surface>(
      Profile::FromBrowserContext(web_contents()->GetBrowserContext()), this);
  commit_timeout_.Start(
      FROM_HERE, kCommitTimeout,
      base::BindOnce(&TangentContentEngine::AbortEnter, base::Unretained(this),
                     std::string("WebKit took too long to open this page.")));

  content::RenderFrameHost* rfh = web_contents()->GetPrimaryMainFrame();
  if (rfh && rfh->IsRenderFrameLive() &&
      rfh->GetLastCommittedOrigin() == url::Origin::Create(url)) {
    auto started = std::make_shared<bool>(false);
    auto finish = base::BindRepeating(
        [](base::WeakPtr<TangentContentEngine> weak,
           std::shared_ptr<bool> started_flag, GURL target_url,
           std::optional<Surface::StorageHandoff> handoff) {
          if (*started_flag) {
            return;
          }
          *started_flag = true;
          if (weak) {
            weak->StartSurfaceWithHandoff(target_url, std::move(handoff));
          }
        },
        weak_factory_.GetWeakPtr(), started, url);
    base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
        FROM_HERE, base::BindOnce(finish, std::nullopt),
        kChromiumStorageExtractTimeout);
    rfh->ExecuteJavaScriptInIsolatedWorld(
        base::UTF8ToUTF16(Surface::BuildStorageExtractScript()),
        base::BindOnce(
            [](base::RepeatingCallback<void(
                   std::optional<Surface::StorageHandoff>)> cb,
               base::Value result) {
              std::optional<Surface::StorageHandoff> handoff;
              if (result.is_string()) {
                handoff = Surface::ParseStorageHandoffJson(result.GetString());
              }
              cb.Run(std::move(handoff));
            },
            finish),
        kStorageHandoffIsolatedWorldId);
    return;
  }

  StartSurfaceWithHandoff(url, std::nullopt);
}

void TangentContentEngine::StartSurfaceWithHandoff(
    const GURL& url,
    std::optional<Surface::StorageHandoff> handoff) {
  if (state_ != State::kWebKitPreparing || !surface_) {
    return;
  }
  surface_->Start(url, std::move(handoff));
}

void TangentContentEngine::CommitEnter() {
  if (state_ != State::kWebKitPreparing) {
    return;
  }
  // Posted by OnSurfaceCommitted, so no WebKit callback is on the stack when
  // the gateway destroys this tab's old contents, and this object with it.
  TangentWorkspaceService::GetInstance()->SwitchContentEngine(
      web_contents(), webkit::PageEngine::kWebKit,
      base::BindOnce(
          [](base::WeakPtr<content::WebContents> contents, bool switched) {
            TangentContentEngine* engine =
                contents ? FromWebContents(contents.get()) : nullptr;
            if (!switched && engine &&
                engine->state_ == State::kWebKitPreparing) {
              engine->AbortEnter("Tangent couldn't show this page in WebKit.");
            }
          },
          web_contents()->GetWeakPtr()));
}

void TangentContentEngine::AbortEnter(const std::string& reason) {
  if (state_ != State::kWebKitPreparing) {
    return;
  }
  LOG(ERROR) << "tangent: WebKit tab entry failed: " << reason;
  commit_timeout_.Stop();
  state_ = State::kChromium;
  presenting_ = false;
  surface_.reset();
  Alert(web_contents(), "Couldn't play with WebKit", reason);
}

void TangentContentEngine::CommitInPlace() {
  commit_timeout_.Stop();
  if (const content::NavigationEntry* entry =
          web_contents()->GetController().GetLastCommittedEntry()) {
    entry_receipt_ =
        EntryReceipt{entry->GetVirtualURL(), std::u16string(entry->GetTitle())};
  }
  state_ = State::kWebKit;
  presenting_ = true;
}

void TangentContentEngine::TransferToCarrier(content::WebContents* carrier) {
  CreateForWebContents(carrier);
  TangentContentEngine* to = FromWebContents(carrier);
  commit_timeout_.Stop();
  if (const content::NavigationEntry* entry =
          web_contents()->GetController().GetLastCommittedEntry()) {
    to->entry_receipt_ =
        EntryReceipt{entry->GetVirtualURL(), std::u16string(entry->GetTitle())};
  }
  to->state_ = State::kWebKit;
  to->presenting_ = true;
  to->surface_ = std::move(surface_);
  to->surface_->set_delegate(to);
  state_ = State::kChromium;
  presenting_ = false;
}

void TangentContentEngine::ProjectAfterTransfer() {
  if (!surface_) {
    return;
  }
  // The tab's mute carries over; what WebKit actually applied is what shows.
  surface_->SetMuted(web_contents()->IsAudioMuted());
  web_contents()->SetAudioMuted(surface_->facts().muted);
  surface_->OnWebViewFactsChanged();
  ProjectPageFacts();
  PersistSession();
}

// static
bool TangentContentEngine::RequestChromium(content::WebContents* contents,
                                           std::optional<GURL> target) {
  TangentContentEngine* engine = ForCarrier(contents);
  if (!engine) {
    return false;
  }
  engine->exit_target_ = std::move(target);
  if (engine->surface_ && engine->surface_->facts().fullscreen) {
    // The page can't leave its pane until WebKit's fullscreen window gives it
    // back; OnSurfaceFactsChanged resumes the exit.
    engine->exit_pending_ = true;
    engine->surface_->RequestExitFullscreen();
    return true;
  }
  engine->BeginExit();
  return true;
}

void TangentContentEngine::BeginExit() {
  exit_pending_ = false;
  if (exit_handoff_in_flight_) {
    return;
  }
  if (surface_) {
    exit_handoff_in_flight_ = true;
    const GURL exit_url = exit_target_.value_or(CurrentUrl());
    surface_->ExportSessionToChromium(
        exit_url, base::BindOnce(&TangentContentEngine::OnExitHandoffComplete,
                                 weak_factory_.GetWeakPtr()));
    return;
  }
  OnExitHandoffComplete(std::nullopt);
}

void TangentContentEngine::OnExitHandoffComplete(
    std::optional<Surface::StorageHandoff> handoff) {
  exit_handoff_in_flight_ = false;
  if (state_ != State::kWebKit) {
    return;
  }
  pending_chromium_storage_ = std::move(handoff);
  TangentWorkspaceService::GetInstance()->SwitchContentEngine(
      web_contents(), webkit::PageEngine::kChromium,
      base::BindOnce(&TangentContentEngine::OnExitFinished,
                     weak_factory_.GetWeakPtr()));
}

void TangentContentEngine::OnExitFinished(bool switched) {
  if (switched || state_ != State::kWebKit) {
    return;
  }
  if (!TangentWorkspaceService::GetInstance()->IsTabDisplayedInAnyViewport(
          web_contents())) {
    // No pane holds the surface, so there is nothing for the gateway to swap.
    FinishExit(PrepareExit());
    TangentWorkspaceService::GetInstance()->ProjectContentEngineFacts(
        web_contents());
    return;
  }
  Alert(web_contents(), "Couldn't switch back to Chromium",
        "This tab is still playing in WebKit. Try again in a moment.");
}

GURL TangentContentEngine::PrepareExit() {
  const GURL url = exit_target_.value_or(CurrentUrl());
  if (surface_) {
    surface_->StopMedia();
  }
  return url;
}

void TangentContentEngine::FinishExit(const GURL& url) {
  state_ = State::kChromium;
  presenting_ = false;
  exit_target_.reset();
  pending_url_ = GURL();
  content::NavigationController& controller = web_contents()->GetController();
  if (entry_receipt_) {
    if (content::NavigationEntry* entry = controller.GetLastCommittedEntry()) {
      entry->SetVirtualURL(entry_receipt_->virtual_url);
      entry->SetTitle(entry_receipt_->title);
    }
    entry_receipt_.reset();
  }
  surface_.reset();
  PersistSession();
  if (url.is_valid()) {
    content::NavigationController::LoadURLParams params(url);
    params.transition_type = ui::PAGE_TRANSITION_AUTO_TOPLEVEL;
    // WebKit's page replaces the entry that stood for it.
    params.should_replace_current_entry = controller.GetLastCommittedEntry();
    controller.LoadURLWithParams(params);
  }
  web_contents()->NotifyNavigationStateChanged(content::INVALIDATE_TYPE_ALL);
  facts_changed_.Notify();
}

void TangentContentEngine::EnsureRestoredSurface() {
  if (surface_ || state_ != State::kWebKit || !pending_url_.is_valid()) {
    return;
  }
  surface_ = std::make_unique<Surface>(
      Profile::FromBrowserContext(web_contents()->GetBrowserContext()), this);
  surface_->Start(pending_url_);
}

GURL TangentContentEngine::CurrentUrl() const {
  if (surface_ && surface_->facts().url.is_valid()) {
    return surface_->facts().url;
  }
  return pending_url_;
}

std::string TangentContentEngine::SiteForDisplay() const {
  const GURL url = CurrentUrl();
  return base::UTF16ToUTF8(url_formatter::FormatOriginForSecurityDisplay(
      url::Origin::Create(url),
      url_formatter::SchemeDisplay::OMIT_CRYPTOGRAPHIC));
}

// static
bool TangentContentEngine::HandlePageCommand(content::WebContents* contents,
                                             int command_id) {
  TangentContentEngine* engine = ForCarrier(contents);
  if (!engine) {
    return false;
  }
  Surface* surface = engine->surface_.get();
  const auto with_surface = [surface](auto action) {
    if (surface) {
      action(*surface);
    }
    return true;
  };
  switch (command_id) {
    case IDC_BACK:
      return with_surface([](Surface& s) { s.GoBack(); });
    case IDC_FORWARD:
      return with_surface([](Surface& s) { s.GoForward(); });
    case IDC_RELOAD:
      return with_surface([](Surface& s) { s.Reload(false); });
    case IDC_RELOAD_BYPASSING_CACHE:
    case IDC_RELOAD_CLEARING_CACHE:
      return with_surface([](Surface& s) { s.Reload(true); });
    case IDC_STOP:
      return with_surface([](Surface& s) { s.Stop(); });
    case IDC_ZOOM_PLUS:
      return with_surface([](Surface& s) { s.Zoom(1); });
    case IDC_ZOOM_MINUS:
      return with_surface([](Surface& s) { s.Zoom(-1); });
    case IDC_ZOOM_NORMAL:
      return with_surface([](Surface& s) { s.Zoom(0); });
    case IDC_PRINT:
    case IDC_BASIC_PRINT:
      return with_surface([](Surface& s) { s.Print(); });
    case IDC_FIND:
    case IDC_FIND_NEXT:
    case IDC_FIND_PREVIOUS:
    case IDC_VIEW_SOURCE:
    case IDC_SAVE_PAGE:
    case IDC_DEV_TOOLS:
    case IDC_DEV_TOOLS_CONSOLE:
    case IDC_DEV_TOOLS_DEVICES:
    case IDC_DEV_TOOLS_INSPECT:
    case IDC_DEV_TOOLS_TOGGLE:
      // These act on a Chromium renderer, which this tab doesn't have.
      Alert(contents, "This isn't available in a WebKit tab",
            "Switch this tab back to Chromium from the site menu to use it.");
      return true;
    default:
      return false;
  }
}

// static
bool TangentContentEngine::RouteLoad(content::WebContents* contents,
                                     const GURL& url) {
  TangentContentEngine* engine = ForCarrier(contents);
  if (!engine) {
    return false;
  }
  if (webkit::IsValidWebKitUrl(url) && engine->surface_) {
    engine->surface_->Load(url);
    return true;
  }
  return RequestChromium(contents, url);
}

// static
bool TangentContentEngine::ToggleMuted(content::WebContents* contents) {
  TangentContentEngine* engine = ForCarrier(contents);
  if (!engine) {
    return false;
  }
  if (!engine->surface_) {
    // A restored tab that hasn't been shown has no page to mute yet; the mute
    // is the carrier's and applies when the surface arrives.
    contents->SetAudioMuted(!contents->IsAudioMuted());
    return true;
  }
  const bool muted = !engine->surface_->facts().muted;
  if (!engine->surface_->SetMuted(muted)) {
    Alert(contents, "Couldn't mute this tab",
          "This version of macOS doesn't let Tangent mute a WebKit page.");
  }
  contents->SetAudioMuted(engine->surface_->facts().muted);
  return true;
}

// static
void TangentContentEngine::FocusPresentedSurface(
    content::WebContents* contents) {
  if (!contents) {
    return;
  }
  TangentContentEngine* engine = ForCarrier(contents);
  if (engine && engine->surface_) {
    engine->surface_->Focus();
    return;
  }
  if (!engine) {
    contents->Focus();
  }
}

// static
void TangentContentEngine::ApplyCorners(content::WebContents* contents,
                                        float radius,
                                        bool bottom_left,
                                        bool bottom_right,
                                        bool top_left,
                                        bool top_right) {
  TangentContentEngine* engine = ForCarrier(contents);
  if (engine && engine->surface_) {
    engine->surface_->SetCorners(radius, bottom_left, bottom_right, top_left,
                                 top_right);
  }
}

// static
void TangentContentEngine::ApplyScrim(content::WebContents* contents,
                                      SkColor color) {
  TangentContentEngine* engine = ForCarrier(contents);
  if (engine && engine->surface_) {
    engine->surface_->SetScrimColor(color);
  }
}

// static
void TangentContentEngine::PopulateExtraData(
    content::WebContents* contents,
    std::map<std::string, std::string>* extra_data) {
  const TangentContentEngine* engine = ForCarrier(contents);
  if (engine) {
    webkit::WriteWebKitSession(engine->CurrentUrl(), extra_data);
  } else {
    webkit::EraseWebKitSession(extra_data);
  }
}

// static
void TangentContentEngine::RestoreFromExtraData(
    content::WebContents* contents,
    const std::map<std::string, std::string>& extra_data) {
  const std::optional<GURL> url = webkit::ParseWebKitSession(extra_data);
  if (!url || !contents || !webkit::EnsureWebKitLoaded()) {
    return;
  }
  CreateForWebContents(contents);
  TangentContentEngine* engine = FromWebContents(contents);
  if (engine->state_ != State::kChromium) {
    return;
  }
  engine->state_ = State::kWebKit;
  engine->presenting_ = true;
  engine->pending_url_ = *url;
  engine->persisted_url_ = *url;
}

base::CallbackListSubscription TangentContentEngine::AddFactsChangedCallback(
    base::RepeatingClosure callback) {
  return facts_changed_.Add(std::move(callback));
}

namespace {
base::RepeatingCallbackList<void(content::WebContents*)>&
SurfaceFocusedCallbacks() {
  static base::NoDestructor<
      base::RepeatingCallbackList<void(content::WebContents*)>>
      callbacks;
  return *callbacks;
}
}  // namespace

// static
base::CallbackListSubscription
TangentContentEngine::AddSurfaceFocusedCallback(
    base::RepeatingCallback<void(content::WebContents*)> callback) {
  return SurfaceFocusedCallbacks().Add(std::move(callback));
}

void TangentContentEngine::PrimaryPageChanged(content::Page& page) {
  // The page WebKit was opening is no longer the page on screen.
  if (state_ == State::kWebKitPreparing) {
    commit_timeout_.Stop();
    state_ = State::kChromium;
    presenting_ = false;
    surface_.reset();
  }
}

void TangentContentEngine::DidFinishNavigation(
    content::NavigationHandle* navigation_handle) {
  if (state_ == State::kChromium && pending_chromium_storage_ &&
      navigation_handle && navigation_handle->IsInPrimaryMainFrame() &&
      navigation_handle->HasCommitted()) {
    std::optional<Surface::StorageHandoff> handoff =
        std::move(pending_chromium_storage_);
    pending_chromium_storage_.reset();
    if (!navigation_handle->IsErrorPage() && !handoff->empty() &&
        url::Origin::Create(navigation_handle->GetURL()).Serialize() ==
            handoff->origin) {
      if (content::RenderFrameHost* rfh =
              navigation_handle->GetRenderFrameHost();
          rfh && rfh->IsRenderFrameLive()) {
        const std::string inject_js = Surface::BuildStorageInjectScript(*handoff);
        if (!inject_js.empty()) {
          rfh->ExecuteJavaScriptInIsolatedWorld(
              base::UTF8ToUTF16(inject_js), base::NullCallback(),
              kStorageHandoffIsolatedWorldId);
        }
      }
    }
    return;
  }
  if (state_ != State::kWebKit || !navigation_handle ||
      navigation_handle->HasCommitted()) {
    return;
  }
  // A cancelled LoadURL on a discarded carrier can reinitialize its primary
  // main frame renderer before CarrierNavigationThrottle cancels the request.
  // Tear that unshared renderer back down so the carrier stays renderer-less.
  if (content::RenderFrameHost* rfh = web_contents()->GetPrimaryMainFrame();
      rfh && rfh->IsRenderFrameLive()) {
    if (content::RenderProcessHost* rph = rfh->GetProcess()) {
      rph->FastShutdownIfPossible(1, /*skip_unload_handlers=*/true);
    }
  }
}

void TangentContentEngine::OnSurfaceCommitted() {
  if (state_ == State::kWebKit && surface_) {
    // A restored tab's page arrived: it takes the mute its carrier holds.
    if (web_contents()->IsAudioMuted()) {
      surface_->SetMuted(true);
      web_contents()->SetAudioMuted(surface_->facts().muted);
    }
    return;
  }
  if (state_ != State::kWebKitPreparing) {
    return;
  }
  commit_timeout_.Stop();
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(&TangentContentEngine::CommitEnter,
                                weak_factory_.GetWeakPtr()));
}

void TangentContentEngine::OnSurfaceFailed(const std::string& reason) {
  if (state_ == State::kWebKitPreparing) {
    // Posted: this runs inside a WebKit callback on the surface being reset.
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&TangentContentEngine::AbortEnter,
                                  weak_factory_.GetWeakPtr(), reason));
    return;
  }
  if (state_ != State::kWebKit) {
    return;
  }
  LOG(ERROR) << "tangent: WebKit surface failed: " << reason;
  exit_target_ = CurrentUrl();
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(&TangentContentEngine::BeginExit,
                                weak_factory_.GetWeakPtr()));
}

void TangentContentEngine::OnSurfaceFactsChanged() {
  if (state_ != State::kWebKit) {
    return;
  }
  ProjectPageFacts();
  if (exit_pending_ && surface_ && !surface_->facts().fullscreen) {
    exit_pending_ = false;
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&TangentContentEngine::BeginExit,
                                  weak_factory_.GetWeakPtr()));
  }
}

void TangentContentEngine::OnSurfaceOpenUrl(const GURL& url) {
  TangentWorkspaceService::GetInstance()->OpenUrlFromContentEngine(
      web_contents(), url);
}

void TangentContentEngine::OnSurfaceCloseRequested() {
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(
                     [](base::WeakPtr<content::WebContents> contents) {
                       if (contents) {
                         contents->Close();
                       }
                     },
                     web_contents()->GetWeakPtr()));
}

void TangentContentEngine::OnSurfaceFocused() {
  if (state_ != State::kWebKit) {
    return;
  }
  SurfaceFocusedCallbacks().Notify(web_contents());
}

// One-way, onto the carrier's last entry: the WebKit page's URL and title are
// what every existing reader of the tab (strip, projection, session) shows.
void TangentContentEngine::ProjectPageFacts() {
  if (state_ != State::kWebKit || !surface_) {
    return;
  }
  const Surface::PageFacts& facts = surface_->facts();
  content::NavigationEntry* entry =
      web_contents()->GetController().GetLastCommittedEntry();
  unsigned invalidate = 0;
  if (entry) {
    if (facts.url.is_valid() && entry->GetVirtualURL() != facts.url) {
      if (entry->GetVirtualURL().host() != facts.url.host()) {
        // The carrier's favicon is the previous site's.
        entry->GetFavicon() = content::FaviconStatus();
        invalidate |= content::INVALIDATE_TYPE_TAB;
      }
      entry->SetVirtualURL(facts.url);
      invalidate |= content::INVALIDATE_TYPE_URL;
    }
    if (!facts.title.empty() && entry->GetTitle() != facts.title) {
      entry->SetTitle(facts.title);
      invalidate |= content::INVALIDATE_TYPE_TITLE;
    }
  }
  if (invalidate) {
    web_contents()->NotifyNavigationStateChanged(
        static_cast<content::InvalidateTypes>(invalidate));
  }
  if (invalidate & content::INVALIDATE_TYPE_URL) {
    PersistSession();
    facts_changed_.Notify();
  }
  ScheduleProjection();
}

void TangentContentEngine::ScheduleProjection() {
  if (std::exchange(projection_scheduled_, true)) {
    return;
  }
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(&TangentContentEngine::RunProjection,
                                weak_factory_.GetWeakPtr()));
}

void TangentContentEngine::RunProjection() {
  projection_scheduled_ = false;
  TangentWorkspaceService::GetInstance()->ProjectContentEngineFacts(
      web_contents());
}

void TangentContentEngine::PersistSession() {
  const GURL url = state_ == State::kWebKit ? CurrentUrl() : GURL();
  if (url == persisted_url_) {
    return;
  }
  persisted_url_ = url;
  SessionService* session = SessionServiceFactory::GetForProfileIfExisting(
      Profile::FromBrowserContext(web_contents()->GetBrowserContext()));
  const sessions::SessionTabHelper* tab =
      sessions::SessionTabHelper::FromWebContents(web_contents());
  if (!session || !tab) {
    return;
  }
  // The session log only appends, so "not WebKit" is an empty engine value,
  // which ParseWebKitSession reads as a normal tab.
  const bool admissible = webkit::IsValidWebKitUrl(url);
  session->AddTabExtraData(tab->window_id(), tab->session_id(),
                           webkit::kContentEngineExtraDataKey,
                           admissible ? webkit::kWebKitEngineValue : "");
  session->AddTabExtraData(tab->window_id(), tab->session_id(),
                           webkit::kWebKitUrlExtraDataKey,
                           admissible ? url.spec() : std::string());
}

void MaybeAddCarrierNavigationThrottle(
    content::NavigationThrottleRegistry& registry) {
  registry.AddThrottle(std::make_unique<CarrierNavigationThrottle>(registry));
}

WEB_CONTENTS_USER_DATA_KEY_IMPL(TangentContentEngine);

}  // namespace tangent
