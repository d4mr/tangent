// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view.h"

#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/update/tangent_updater_mac.h"

#include "chrome/browser/lifetime/browser_shutdown.h"
#include "chrome/browser/ui/view_ids.h"
#include "chrome/common/webui_url_constants.h"
#include "content/public/common/content_switches.h"
#include "tangent/browser/import/tangent_onboarding_service.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/sidebar_width.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_context_menus.h"
#include "tangent/browser/ui/views/tangent_extensions_controller.h"
#include "tangent/browser/ui/views/tangent_frame_clock.h"
#include "tangent/browser/ui/views/tangent_frame_monitor.h"
#include "tangent/browser/ui/views/tangent_media_controller.h"
#include "tangent/browser/ui/views/tangent_peek_presentation.h"
#include "tangent/browser/ui/views/tangent_saved_tabs_controller.h"
#include "tangent/browser/ui/views/tangent_secant_text_input_mac.h"
#include "tangent/browser/ui/views/tangent_saved_data_controller.h"
#include "tangent/browser/ui/views/tangent_settings_controller.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"
#include "tangent/browser/ui/views/tangent_test_input.h"
#include "tangent/browser/ui/views/tangent_welcome_panel_mac.h"
#include "ui/base/ime/input_method.h"
#include "ui/views/view_utils.h"

namespace tangent {

using browser_view_internal::DevToolsCommandForKeyEvent;
using browser_view_internal::IsUnmodifiedEscapeKeyEvent;
using browser_view_internal::GlobalProfileProjectionObserver;
using browser_view_internal::IsSessionRestoredViewport;
using browser_view_internal::PeekCommandTargetIn;
using browser_view_internal::PreferredRestoredViewport;
using browser_view_internal::RestoredViewportViews;
using browser_view_internal::TabTargetForContents;
using browser_view_internal::kSavedFolderMenuDeleteWithContents;
using browser_view_internal::kSavedFolderMenuSetIcon;
using browser_view_internal::kSavedMenuRename;
using browser_view_internal::kTabMenuClose;
using browser_view_internal::kTabMenuCopyLink;

namespace {

// Only a surviving regular window can own the introduction. Destruction
// releases an interrupted run without writing either Local State preference.
base::WeakPtr<TangentBrowserView>& OnboardingWindow() {
  static base::NoDestructor<base::WeakPtr<TangentBrowserView>> owner;
  return *owner;
}

}  // namespace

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
  context_menus_ = std::make_unique<TangentContextMenus>(*this);
  saved_tabs_ = std::make_unique<TangentSavedTabsController>(*this);
  extensions_ = std::make_unique<TangentExtensionsController>(*this);
  peek_presentation_ = std::make_unique<TangentPeekPresentation>(*this);
  tabs_projection_ = std::make_unique<TangentTabsProjection>(*this);
  GlobalProfileProjectionObserver().EnsureObserving();
  UiThreadWatch::InstallIfEnabled();
}

TangentBrowserView::~TangentBrowserView() {
  frame_monitor_.reset();
  // GPUI's wake holds the clock's context: clear it first. Once this returns
  // no wake is running.
  if (frame_clock_) {
    SetFrameWakeGpuiMac(gpui_handle_, nullptr, nullptr);
  }
  frame_clock_.reset();
  // Cancel every pending weak callback (selection/refresh completions,
  // deferred syncs) before the workspace service retires this viewport:
  // UnregisterViewport fails a pending selection synchronously, and its
  // completion must not run projections on a half-destroyed view.
  weak_factory_.InvalidateWeakPtrs();
  notice_subscription_ = {};
  onboarding_import_.Reset();
  extensions_->ClosePopup();
  displayed_loading_observer_.reset();
  window_page_security_observer_.reset();
  peek_page_security_observer_.reset();
  // The presenter detaches both panes as it goes, before the transplant and
  // child tree are retired.
  devtools_dock_presenter_.reset();
  if (!viewport_id().empty()) {
    // Retire this viewport's logical extension window deterministically: the
    // removal events derive from the last emitted projection, so this does
    // not depend on mid-teardown derivability.
    TangentExtensionApi::UnmountViewport(viewport_id());
    // The workspace gateway goes first while the ordinary panes and Peek
    // presenters still exist. It captures and verifies every overlay park
    // receipt before the view can destroy the native parents.
    TangentWorkspaceService::GetInstance()->UnregisterViewport(viewport_id());
    DisplayContextRegistry::GetInstance()->UnregisterViewport(
        base::PassKey<TangentBrowserView>(), BrowserForInterface(browser()));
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
  if (secant_text_input_) {
    // The widget may already be gone; then so is its input method.
    if (GetWidget()) {
      if (ui::InputMethod* input_method = GetInputMethod()) {
        input_method->DetachTextInputClient(secant_text_input_.get());
      }
    }
    secant_text_input_.reset();
  }
  if (gpui_handle_) {
    saved_data_controller_.reset();
    DestroyGpuiBridgeMac(gpui_handle_);
    gpui_handle_ = 0;
  }
  // ~BrowserView (runs next) destroys the layout via SetLayoutManager(nullptr)
  // and the child views via RemoveAllChildViews(). Drop our raw_ptr aliases now
  // so they do not dangle across those frees (dangling-raw_ptr detector).
  tangent_layout_ = nullptr;
  gpui_host_ = nullptr;
  chrome_pane_ = nullptr;
  page_pane_ = nullptr;
  peek_scrim_ = nullptr;
}

void TangentBrowserView::Layout(PassKey key) {
  TRACE_EVENT0("ui", "TangentBrowserView::Layout");
  // Bypass BrowserView's layout, which assumes its toolbar/tabstrip geometry;
  // our TangentBrowserViewLayout positions everything instead.
  LayoutSuperclass<views::View>(this);
  if (headless_home_browser_) {
    return;
  }
  // Post-layout is the single point where the captured pane's bounds are
  // settled: a capture that could not start against an unsized page starts now,
  // and a live one re-pins its buffer so a window/sidebar resize while an
  // overlay popup is open cannot letterbox the page.
  SyncContentFrameCapture();
  for (CapturedSurface& surface : captured_surfaces_) {
    if (surface.capturer) {
      surface.capturer->UpdateCaptureSize();
    }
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
  CHECK(!headless_home_browser_);
  CHECK(viewport_id().empty());
  CHECK(GetWidget());
  InitializeWorkspaceViewport(/*allow_missing_gpui_for_testing=*/true);
}

void TangentBrowserView::CopyTabContextLinkForTesting(
    workspace::TabTarget target) {
  context_menus_->ExecuteTabCommand(std::move(target), kTabMenuCopyLink);
}

void TangentBrowserView::CloseTabContextTargetForTesting(
    workspace::TabTarget target) {
  context_menus_->ExecuteTabCommand(std::move(target), kTabMenuClose);
}

std::u16string TangentBrowserView::CustomTabTitleForTesting(
    workspace::TabTarget target) {
  return TangentTabId::CustomTitle(TangentTabId::FindLive(
      target.profile_key.value(),
      base::Uuid::ParseLowercase(target.tab_id.value())));
}

void TangentBrowserView::HandleSavedTabActivatedForTesting(
    workspace::SavedTarget target) {
  saved_tabs_->Activate(std::move(target));
}

void TangentBrowserView::BeginSavedRenameForTesting(
    workspace::SavedTarget target) {
  context_menus_->ExecuteSavedCommand(std::move(target), kSavedMenuRename);
}

void TangentBrowserView::DeleteSavedFolderWithContentsForTesting(
    workspace::SavedTarget target) {
  context_menus_->ExecuteSavedCommand(std::move(target), kSavedFolderMenuDeleteWithContents);
}

void TangentBrowserView::BeginSavedFolderIconPickerForTesting(
    workspace::SavedTarget target) {
  context_menus_->ExecuteSavedCommand(std::move(target), kSavedFolderMenuSetIcon);
}

void TangentBrowserView::InitializeWorkspaceViewport(
    bool allow_missing_gpui_for_testing) {
  // Prepare only removable host views before asking the foreign GPUI bridge
  // to create its window. Registration, layout, and transparency commit only
  // after that effect returns a live handle.
  gpui_host_ = AddChildViewAt(
      std::make_unique<TangentGpuiKeyHost>(base::BindRepeating(
          &TangentBrowserView::SetSecantTextInputFocused,
          base::Unretained(this))),
      0);
  // Only a live keyboard claim makes this placeholder focusable. Otherwise
  // Views can restore it over the page when the window becomes key again.
  gpui_host_->SetFocusBehavior(FocusBehavior::NEVER);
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
          &TangentBrowserView::FocusDisplayedPage, base::Unretained(this)),
          base::BindRepeating(&TangentBrowserView::OnPagePaneBlurred,
                              base::Unretained(this))));

  const bool gpui_created = InitGpuiBridge();
  if (!gpui_created && !allow_missing_gpui_for_testing) {
    LOG(ERROR) << "tangent-diag: GPUI viewport initialization failed; "
                  "rolling back to stock BrowserView";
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
  chrome_pane_->SetAccessible(
      AttachGpuiAccessibilityMac(gpui_handle_, GetNativeViewAccessible()));
  // F6 and Shift+F6 cycle panes, as on every other desktop platform;
  // Chromium's macOS table has only Cmd+Opt+Down and Cmd+Opt+Up.
  if (views::FocusManager* focus_manager = GetFocusManager()) {
    for (const int modifiers : {ui::EF_NONE, ui::EF_SHIFT_DOWN}) {
      focus_manager->RegisterAccelerator(
          ui::Accelerator(ui::VKEY_F6, modifiers),
          ui::AcceleratorManager::kNormalPriority, this);
    }
  }

  DisplayContextRegistry::GetInstance()->RegisterViewport(
      base::PassKey<TangentBrowserView>(), BrowserForInterface(browser()),
      registration_);
  TangentWorkspaceService::GetInstance()->RegisterViewport(viewport_id());

  // Hidden Chrome UI views must not capture keyboard focus; GPUI (via
  // forwarded events) and the web contents own input.
  if (toolbar()) {
    toolbar()->SetFocusBehavior(FocusBehavior::NEVER);
    // FocusBehavior isn't inherited. Chromium can store the stock omnibox
    // as the initial target even when the user only clicked the page.
    if (auto* omnibox = toolbar()->GetViewByID(VIEW_ID_OMNIBOX)) {
      if (omnibox->HasFocus()) {
        GetFocusManager()->SetFocusedView(nullptr);
      }
      omnibox->SetFocusBehavior(FocusBehavior::NEVER);
    }
  }
  if (top_container()) {
    top_container()->SetFocusBehavior(FocusBehavior::NEVER);
  }

  auto layout = std::make_unique<TangentBrowserViewLayout>(this);
  tangent_layout_ = layout.get();
  SetLayoutManager(std::move(layout));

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
      !gpui_handle_ || viewport_id().empty() || !transplant_controller_) {
    return;
  }
  // A window whose close has begun makes no startup decisions: its reduction
  // would close the live shells and its selection would present into a window
  // that is going away (a lazily restored viewport, closed as stale, would cull
  // the live shell and leave no window).
  if (GetWidget() && GetWidget()->IsClosed()) {
    return;
  }

  if (browser()->GetProfile()->IsOffTheRecord()) {
    startup_initialization_finished_ = true;
    TangentWorkspaceService::GetInstance()->OpenEphemeralViewport(
        viewport_id(), BrowserForInterface(browser()),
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
              view->tabs_projection().SyncTabs();
              view->tabs_projection().SyncPeeks();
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
  VLOG(1) << "Tangent: FinishStartupInitialization viewport=" << viewport_id()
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
    LOG(WARNING) << "Tangent: startup reduction culls viewport="
                 << viewport_id() << " creation_source="
                 << static_cast<int>(creation_source)
                 << " (preferred viewport=" << preferred->viewport_id()
                 << " restored_with_space=" << any_restored_with_space
                 << " survives)";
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
  tabs_projection_->SyncTabs();
  tabs_projection_->SyncPeeks();
  tabs_projection_->SyncSavedTabs();
  UpdateSpaceEmptyState();
  SurfaceCatalogAuthorityFailureIfNeeded();

  // Startup rides the same selection pipeline as a user click, but through
  // the YIELDING entry: the window's own restored session SpaceId when it
  // still names a durable space, else the persisted catalog default, read
  // ONCE here; it fills an untouched viewport only and never stomps a
  // selection the user already made. From the first commit on, the workspace
  // service's presentation map is the only runtime authority.
  if (ActiveSpaceIdString().empty()) {
    const std::string startup_default_space_id = StartupDefaultSpaceId();
    if (!startup_default_space_id.empty()) {
      HandleSpaceSelected(startup_default_space_id, /*startup_default=*/true);
    }
  }
  const auto& command_line = *base::CommandLine::ForCurrentProcess();
  if (startup_created_window && !OnboardingWindow() &&
      !command_line.HasSwitch(::switches::kTestType) &&
      !TangentWorkspaceService::GetInstance()->catalog_authority_unestablished() &&
      ShouldPresentOnboarding(g_browser_process->local_state(), command_line)) {
    OnboardingWindow() = weak_factory_.GetWeakPtr();
    if (!StartOnboardingGpuiMac(gpui_handle_)) {
      OnboardingWindow().reset();
    }
  }
  InvalidateLayout();
}

bool IsOnboardingWindow(const BrowserWindowInterface* window) {
  // Any window whose chrome is in the panel: first run, replay, or an import
  // opened from Settings.
  auto* view = views::AsViewClass<TangentBrowserView>(
      window ? BrowserView::GetBrowserViewForBrowser(window) : nullptr);
  return view && HasWelcomePanel(view->gpui_handle());
}

bool TangentBrowserView::OwnsFirstRun() const {
  return OnboardingWindow().get() == this;
}

void TangentBrowserView::OnEventOnboardingPresented(
    const base::DictValue& event) {
  SetWelcomePanelGpuiMac(gpui_handle_, true,
                         event.FindBool("import_only").value_or(false));
}

void TangentBrowserView::OnEventOnboardingFinished(
    const base::DictValue& event) {
  const std::optional<bool> skipped = event.FindBool("skipped");
  onboarding_import_.Reset();
  SetWelcomePanelGpuiMac(gpui_handle_, false);
  if (event.FindBool("import_only").value_or(false)) {
    // Says nothing about first setup. What a stopped import brought shows.
    SyncSavedTabsToAllWindows();
    return;
  }
  // Developer replay uses the same visual treatment without writing prefs.
  if (!skipped || !OwnsFirstRun()) {
    return;
  }
  if (!*skipped && settings_controller_) {
    if (const auto* search = event.FindDict("search")) {
      const auto* id = search->FindString("engine");
      const auto suggest = search->FindBool("suggest");
      if (id && suggest) {
        settings_controller_->FinishSearchSetup(*id, *suggest);
      }
    }
  }
  MarkOnboardingCompleted(g_browser_process->local_state(), *skipped);
  OnboardingWindow().reset();
}

void TangentBrowserView::SurfaceCatalogAuthorityFailureIfNeeded() {
  if (!startup_initialization_finished_ ||
      !TangentWorkspaceService::GetInstance()
           ->catalog_authority_unestablished()) {
    return;
  }
  CatalogUnavailableGpuiMac(gpui_handle_, SpaceRegistry::GetInstance()->older_schema());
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
       gpui_captures_page_pointer_ || type == ui::EventType::kMouseExited ||
       // Peek chrome (scrim, bar, margin controls) is GPUI paint INSIDE the
       // island; without this term those events stop at the content-bounds
       // guard below and every Peek control is dead.
       peek_presentation_->ChromeClaimsPoint(event->location()) ||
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
  BrowserView::OnMouseEvent(event);
}

void TangentBrowserView::OnMouseMoved(const ui::MouseEvent& event) {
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
  BrowserView::OnMouseMoved(event);
}

void TangentBrowserView::OnMouseCaptureLost() {
  if (gpui_mouse_captured_ && gpui_handle_) {
    gpui_mouse_captured_ = false;
    const gfx::Point offscreen(-1, -1);
    ui::MouseEvent released(ui::EventType::kMouseReleased, offscreen, offscreen,
                            base::TimeTicks::Now(), ui::EF_LEFT_MOUSE_BUTTON,
                            ui::EF_LEFT_MOUSE_BUTTON);
    ForwardMouseEventGpuiMac(gpui_handle_, released);
  }
  if (gpui_pointer_in_frame_ && gpui_handle_) {
    gpui_pointer_in_frame_ = false;
    const gfx::Point offscreen(-1, -1);
    ui::MouseEvent exited(ui::EventType::kMouseExited, offscreen, offscreen,
                          base::TimeTicks::Now(), 0, 0);
    ForwardMouseEventGpuiMac(gpui_handle_, exited);
  }
  BrowserView::OnMouseCaptureLost();
}

void TangentBrowserView::PrepareForNativeContextMenu() {
  // OnMouseCaptureLost is a notification, not a release. Only the widget
  // can remove Cocoa's event monitor. NSMenu can eat the matching mouse-up,
  // leaving every move and the next click routed away from the page.
  gpui_mouse_captured_ = false;
  gpui_pointer_in_frame_ = false;
  if (views::Widget* widget = GetWidget()) {
    widget->ReleaseCapture();
  }
}

void TangentBrowserView::OnNativeContextMenuClosed(bool command_executed) {
  // End the old press outside any control. The menu may have consumed the
  // up, and its dismissal must never activate the row or replay a click.
  if (gpui_handle_) {
    const gfx::Point offscreen(-1, -1);
    ui::MouseEvent released(ui::EventType::kMouseReleased, offscreen, offscreen,
                            base::TimeTicks::Now(), ui::EF_LEFT_MOUSE_BUTTON,
                            ui::EF_LEFT_MOUSE_BUTTON);
    ForwardMouseEventGpuiMac(gpui_handle_, released);
    ui::MouseEvent exited(ui::EventType::kMouseExited, offscreen, offscreen,
                          base::TimeTicks::Now(), 0, 0);
    ForwardMouseEventGpuiMac(gpui_handle_, exited);
  }
  // Clicking the sidebar/chrome to open a context menu made BridgedContentView
  // first responder. When the menu is dismissed without running a command that
  // claims chrome keyboard focus, hand focus straight back to the active page
  // so no extra click is needed to interact with the tab.
  if (!command_executed && !gpui_wants_keys_) {
    if (page_pane_) {
      page_pane_->RequestFocus();
    } else {
      FocusDisplayedPage();
    }
  }
}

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
//                    A real one never gets here (GpuiWheelFromEvent).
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
                 ? kGpuiScrollKindWheelPoints
                 : kGpuiScrollKindEnded;
    case ui::EventMomentumPhase::NONE:
    case ui::EventMomentumPhase::INERTIAL_UPDATE:  // handled above
      break;
  }
  return kGpuiScrollKindUpdate;
}

}  // namespace

void TangentBrowserView::OnScrollEvent(ui::ScrollEvent* event) {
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
       gpui_transient_ui_open_ || gpui_captures_page_pointer_ ||
       !gpui_content_bounds_.Contains(event->location()))) {
    const GpuiWheel scroll = GpuiWheelFromEvent(*event).value_or(
        GpuiWheel{GpuiScrollKindForEvent(*event), event->x_offset(),
                  event->y_offset()});
    const bool consumed = ForwardScrollEventGpuiMac(
        gpui_handle_, scroll.kind, event->location().x(),
        event->location().y(), scroll.dx, scroll.dy, event->flags());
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
  BrowserView::OnScrollEvent(event);
}

ui::Cursor TangentBrowserView::GetCursor(const ui::MouseEvent& event) {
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
  const gfx::PointF loc_f(event.location());
  bool occluded_by_overlay =
      gpui_captures_page_pointer_ || gpui_transient_ui_open_ ||
      (overlay_glass_visible_ && overlay_glass_rect_.Contains(loc_f));
  if (!occluded_by_overlay) {
    for (const gfx::RectF& claim : input_claims_) {
      if (claim.Contains(loc_f)) {
        occluded_by_overlay = true;
        break;
      }
    }
  }
  if (sidebar_resizing_ ||
      (!occluded_by_overlay && handle_x > 0 && dx <= 6 &&
       event.location().y() >= gpui_content_bounds_.y() &&
       event.location().y() <= gpui_content_bounds_.bottom())) {
    return ui::Cursor(ui::mojom::CursorType::kColumnResize);
  }
  // The docked DevTools dividers, hovered (unless a palette or menu floats
  // over them) or mid-drag. Over the island the views tree mostly asks a
  // pane's NativeViewHost instead of this view, so the host NSView's cursor
  // rects and drag hold (SetDevToolsDividersGpuiMac) carry the cursor there;
  // this answers wherever RootView does ask here.
  std::optional<bool> divider_column = DevToolsDividerDragGpuiMac(gpui_handle_);
  if (!divider_column && tangent_layout_ && !gpui_captures_page_pointer_ &&
      !gpui_transient_ui_open_) {
    if (const std::optional<GpuiDevToolsDivider> divider =
            tangent_layout_->DividerAt(event.location())) {
      divider_column = divider->column;
    }
  }
  if (divider_column) {
    return ui::Cursor(*divider_column ? ui::mojom::CursorType::kColumnResize
                                      : ui::mojom::CursorType::kRowResize);
  }
  // Ask the laid-out control at this point. Tracking moves reach Secant
  // independently of the cursor query. Leave page cursors to the renderer.
  if ((occluded_by_overlay || !gpui_content_bounds_.Contains(event.location())) &&
      PointsAtControlGpuiMac(gpui_handle_, event.location())) {
    return ui::Cursor(ui::mojom::CursorType::kHand);
  }
  return BrowserView::GetCursor(event);
}

void TangentBrowserView::SetSecantTextInputFocused(bool focused) {
  if (!secant_text_input_) {
    return;
  }
  ui::InputMethod* input_method = GetInputMethod();
  if (!input_method) {
    return;
  }
  if (focused) {
    input_method->SetFocusedTextInputClient(secant_text_input_.get());
  } else {
    input_method->DetachTextInputClient(secant_text_input_.get());
  }
}

void TangentBrowserView::OnKeyEvent(ui::KeyEvent* event) {
  // While a GPUI text surface (modal palette or Landing's inline new-tab
  // field) is focused it owns the keyboard; so does the chrome while its
  // pane holds views focus, and a page Tangent draws while the page's does.
  if (gpui_handle_ &&
      (gpui_wants_keys_ || (chrome_pane_ && chrome_pane_->HasFocus()) ||
       (page_pane_ && page_pane_->HasFocus() &&
        page_pane_->holds_drawn_page()))) {
    const std::optional<bool> edited =
        secant_text_input_ ? secant_text_input_->SendScheduledCommand()
                           : std::nullopt;
    if (edited ? *edited : ForwardKeyEventGpuiMac(gpui_handle_, *event)) {
      event->SetHandled();
      return;
    }
  }
  // Unmodified Escape while a Peek is attached (and no chrome overlay or HTML5
  // fullscreen claimed it) dismisses the Peek.
  if (event->type() == ui::EventType::kKeyPressed &&
      event->key_code() == ui::VKEY_ESCAPE &&
      (event->flags() & (ui::EF_SHIFT_DOWN | ui::EF_CONTROL_DOWN |
                         ui::EF_ALT_DOWN | ui::EF_COMMAND_DOWN)) == 0 &&
      !gpui_wants_keys_) {
    if (const std::optional<AttachedPeek> peek = AttachedPeekPage()) {
      if (!(peek->contents && peek->contents->IsFullscreen())) {
        TangentWorkspaceService::GetInstance()->DismissPeek(
            PeekCommandTargetIn(viewport_id(), peek->target));
        event->SetHandled();
        return;
      }
    }
  }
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
  // An unmodified Escape that the peeked page did not capture dismisses the
  // attached Peek (unless the page is in HTML5 fullscreen, where Escape exits
  // fullscreen first, or a chrome overlay holds keyboard focus).
  if (IsUnmodifiedEscapeKeyEvent(event)) {
    TangentBrowserView* viewport =
        ShowingPeekHost(BrowserForInterface(browser()));
    if (!viewport) {
      viewport = TangentCommandTarget();
    }
    if (viewport && !viewport->gpui_wants_keys_) {
      if (const std::optional<AttachedPeek> peek = viewport->AttachedPeekPage()) {
        if (!(peek->contents && peek->contents->IsFullscreen())) {
          TangentWorkspaceService::GetInstance()->DismissPeek(
              PeekCommandTargetIn(viewport->viewport_id(), peek->target));
          return true;
        }
      }
    }
  }
  return BrowserView::HandleKeyboardEvent(event);
}

void TangentBrowserView::OnBoundsChanged(const gfx::Rect& previous_bounds) {
  // Refresh the GPUI-reported content bounds BEFORE the base class processes
  // the size change. BrowserView::OnBoundsChanged runs a layout pass, and if
  // gpui_content_bounds_ is still the pre-resize rect the content island (and
  // the whitelist sweep) lay out at the OLD geometry for a composited frame:
  // on shrink the web view juts past the new sidebar edge (its own text is the
  // stray "k" fragment at the mid-left window edge); on grow it fails to fill.
  // tangent_gpui_window_resized calls report_page_layout synchronously, so
  // gpui_content_bounds_ is current by the time the base class lays out.
  if (gpui_handle_) {
    ResizeGpuiBridgeMac(gpui_handle_, GetWidget(), width(), height());
  }
  BrowserView::OnBoundsChanged(previous_bounds);
}

void TangentBrowserView::OnWidgetActivationChanged(views::Widget* widget,
                                                   bool active) {
  BrowserView::OnWidgetActivationChanged(widget, active);
  if (widget == GetWidget() && saved_data_controller_)
    saved_data_controller_->ActivationChanged(active);
  if (!viewport_id().empty() && !headless_home_browser_) {
    if (active) {
      TangentWorkspaceService::GetInstance()->SetFocusedViewport(viewport_id());
    } else {
      TangentWorkspaceService::GetInstance()->ClearFocusedViewport(
          viewport_id());
    }
  }
  if (gpui_handle_) {
    WindowSetActiveGpuiMac(gpui_handle_, active);
    if (startup_initialization_finished_) {
      tabs_projection_->SyncTabs();
      tabs_projection_->SyncPeeks();
    }
  }
  if (active && widget == GetWidget() && !viewport_id().empty() &&
      !headless_home_browser_ && !gpui_wants_keys_) {
    // Views restores its controls before notifying activation observers.
    // Preserve an explicit keyboard target (F6, DevTools, an infobar).
    auto* focus = GetFocusManager();
    auto* target = focus ? focus->GetFocusedView() : nullptr;
    if (!target || target == page_pane_.get()) {
      RestoreDisplayedPageFocus();
    }
  }
}

void TangentBrowserView::OnThemeChanged() {
  BrowserView::OnThemeChanged();
  if (gpui_handle_) {
    WindowSetAppearanceGpuiMac(
        gpui_handle_, GetNativeTheme()->preferred_color_scheme() ==
                          ui::NativeTheme::PreferredColorScheme::kDark);
  }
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
    // dangles after a discard. TangentTabId itself migrates on Chromium's
    // first discard hook (AboutToBeDiscarded). This is the idempotent
    // fallback for a replacement that skipped that hook, and it still runs
    // BEFORE the base class (and before OnTabChangedAt's synchronous
    // SyncTabsToAllWindows). The old contents is still alive during this
    // notification (its deleter runs after DiscardWebContents returns).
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
  if (tab_strip_model->closing_all() || IsCloseCommitted(browser()) ||
      browser_shutdown::HasShutdownStarted()) {
    // Once a window or process close is committed and CloseAllTabs is draining
    // the strip, never re-attach surviving tabs into the viewport, pop PiP,
    // flash the empty Landing state, or re-push shrinking tab lists to Secant.
    return;
  }
  if (!headless_home_browser_ && !startup_initialization_finished_) {
    // Stock restore inserts tabs while the viewport is still a physical shell.
    // Persisting or presenting those intermediate inserts is precisely the
    // topology corruption the startup reducer eliminates.
    return;
  }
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
  // that owns the displayed space (in Incognito the window itself, whose links
  // land here too). Once its selection settles, reconcile each
  // viewport committed to that exact host from the host model itself. This is
  // the other half of generic command routing: individual shortcuts do not
  // carry their own attachment/empty-state/selection choreography.
  if (HostsSpaceTabs() &&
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
  if (ghost_active_ && !tab_strip_model->empty()) {
    ClearGhostMode();
  }
  // No-NTP empty state, SPACE-aware (see UpdateSpaceEmptyState): the shared
  // strip holding other spaces' tabs must not mask this space going empty
  // (closing a space's last tab would paint the model's cross-space
  // auto-activation), and an insert into ANOTHER space must not retire this
  // space's empty state. This synchronous call runs pre-Reconcile (the closing
  // tab may still resolve, delaying the transition by one task); the deferred
  // post-Reconcile call below is authoritative.
  UpdateSpaceEmptyState();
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
  if (browser()->tab_strip_model()->closing_all() ||
      IsCloseCommitted(browser()) || browser_shutdown::HasShutdownStarted()) {
    return;
  }
  UpdateSpaceEmptyState();
  SyncTabsToAllWindows();
  SyncSavedTabsToAllWindows();
  extensions_->SyncActions();
}

TangentBrowserView* TangentBrowserView::TangentCommandTarget() {
  if (gpui_handle_) {
    return this;
  }
  // AppKit may originate a key equivalent through an internal owner Browser.
  // DisplayContextRegistry is the sole owner -> viewport routing seam; do
  // not rediscover presentation by scanning windows or comparing active
  // tabs, which becomes ambiguous with multiple viewports/presenters.
  if (headless_home_browser_) {
    DisplayContext context = DisplayContextRegistry::GetInstance()->ForOwner(
        BrowserForInterface(browser()));
    TangentBrowserView* candidate = ForBrowser(context.viewport_browser.get());
    if (candidate && candidate != this && candidate->gpui_handle_) {
      return candidate;
    }
  }
  return nullptr;
}

bool TangentBrowserView::RunsTangentCommands() {
  return TangentCommandTarget() != nullptr;
}

bool TangentBrowserView::CommandActs(int command_id) {
  TangentBrowserView* const target = TangentCommandTarget();
  if (!target) {
    return true;
  }
  if (target != this) {
    return target->CommandActs(command_id);
  }
  switch (WindowCommandStateGpuiMac(gpui_handle_, command_id)) {
    case TANGENT_COMMAND_STATE_IDLE:
      return false;
    case TANGENT_COMMAND_STATE_ACTS:
      return true;
    default:
      break;
  }
  if (ShouldExecuteWithoutSelectedTab(command_id)) {
    return true;
  }
  if (command_id == IDC_HOME) {
    // Tangent has no New Tab page, which is Chromium's home until someone
    // sets another.
    Profile* const profile = DisplayedProfile();
    const GURL home = profile ? profile->GetHomePage() : GURL();
    if (!home.is_valid() || home == chrome::ChromeUINewTabURLAsGURL()) {
      return false;
    }
  }
  return CommandReachesPeek(command_id) ? EffectivePageWebContents() != nullptr
                                        : EffectiveActiveWebContents() != nullptr;
}

bool TangentBrowserView::HandleBrowserCommand(int command_id) {
  TangentBrowserView* const target = TangentCommandTarget();
  if (!target) {
    return false;
  }
  if (target != this) {
    VLOG(1) << "Tangent: redirecting browser command " << command_id
            << " from internal owner to visible viewport";
    return target->HandleBrowserCommand(command_id);
  }
  // A WebKit tab's page has no renderer for the stock verbs to reach.
  if (TangentContentEngine::HandlePageCommand(EffectivePageWebContents(),
                                              command_id)) {
    if (command_id == IDC_RELOAD || command_id == IDC_RELOAD_BYPASSING_CACHE ||
        command_id == IDC_RELOAD_CLEARING_CACHE) {
      OnDisplayedLoadingChanged(/*loading=*/true, /*is_reload=*/true);
    }
    return true;
  }
  // Rust's command table is the one list of Tangent commands. Every id it
  // claims (Cmd+S, Cmd+Y, Ctrl+Tab, Cmd/Ctrl+1..9, Cmd+T, Cmd+L, ...) runs
  // there; the cases below are host transactions on Chromium state.
  if (WindowRunCommandGpuiMac(gpui_handle_, command_id)) {
    return true;
  }
  switch (command_id) {
    case IDC_RESTORE_TAB: {
      // Space-scoped reopen. TabRestoreService recency is per-profile and
      // spans every space host, so the stock global pick would reopen another
      // space's tab into this space. Restore the committed space's own most
      // recent closed entry (a tab, split or group) through the restore
      // gateway, and never fall through to the global pick — an empty
      // scoped list means the command does nothing here.
      RestoreMostRecentClosedEntryForSpace(viewport_id());
      return true;
    }
    case IDC_OPEN_FILE:
      // Cmd+O while a Peek is attached promotes it to a real tab (the same
      // command the Peek's margin control emits); the stock open-file dialog
      // keeps the shortcut when no Peek is up.
      if (const std::optional<AttachedPeek> peek = AttachedPeekPage()) {
        TangentWorkspaceService::GetInstance()->PromotePeek(
            PeekCommandTargetIn(viewport_id(), peek->target));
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
      if (const std::optional<AttachedPeek> peek = AttachedPeekPage()) {
        TangentWorkspaceService::GetInstance()->DismissPeek(
            PeekCommandTargetIn(viewport_id(), peek->target));
        return true;
      }
      if (saved_tabs_->MaybeUnloadOnClose()) {
        return true;
      }
      if (content::WebContents* active = EffectiveActiveWebContents()) {
        HandleTabClosed(TabTargetForContents(active));
      }
      return true;
    case IDC_BOOKMARK_THIS_TAB:
      // Cmd+D saves the active tab into the current space's saved tabs
      // ("listed, not loaded"), never the native bookmark bubble (which our
      // layout would hide anyway).
      // A split shown saves as one saved split (Cmd+S is Toggle Sidebar, so
      // Cmd+D is the save key for both).
      if (content::WebContents* active = EffectiveActiveWebContents()) {
        if (!saved_tabs_->SaveSplit(TabTargetForContents(active),
                                    /*before=*/std::nullopt)) {
          saved_tabs_->SaveTab(TabTargetForContents(active),
                               /*before=*/std::nullopt);
        }
      }
      return true;
    default:
      return false;
  }
}

void TangentBrowserView::SetFocusToLocationBar(bool is_user_initiated) {
  if (gpui_handle_ && is_user_initiated) {
    WindowOpenPaletteGpuiMac(gpui_handle_, /*mode=*/0);  // navigate
    return;
  }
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
  // A pane's stock infobar strip, while it shows a bar, comes before the page,
  // as Chrome's infobar container does.
  if (transplant_controller_) {
    for (int pane = 0; pane < TransplantController::kMaxPanes; ++pane) {
      PaneStockSurfaces* const stock =
          transplant_controller_->stock_surfaces(pane);
      if (stock && stock->strip()->GetVisible()) {
        panes->push_back(stock->strip());
      }
    }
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

void TangentBrowserView::UpdateGpuiMouseIntercept() {
  if (!gpui_handle_) {
    return;
  }
  // Single recompute point: every reason to intercept ORs in here, so no
  // feature's "off" path can clobber another's intercept. AppKit-level capture
  // is only needed while a native web view could swallow events over the
  // content region: a modal GPUI surface, transient overlay, or sidebar-resize
  // drag. Ghost/empty mode has no web view and otherwise rides the views tree
  // without claiming the whole island.
  SetGpuiMouseInterceptMac(gpui_handle_, gpui_captures_page_pointer_ ||
                                             sidebar_resizing_ ||
                                             gpui_transient_ui_open_);
}

bool TangentBrowserView::InitGpuiBridge() {
  webkit::StartWebKitDataStores();
  gpui_handle_ = InitGpuiBridgeMac(this, gpui_host_);
  if (gpui_handle_) {
    // The menu bar's Tangent commands come from Rust's table; the first
    // window with a loaded bridge installs them, once per process.
    InstallCommandBindingsMac();
    notice_subscription_ = updater::ObserveNotice(
        base::BindRepeating(&SetUpdateNoticeGpuiMac, gpui_handle_));
    // Only a window whose chrome is the Secant overlay: GPUI's fields take
    // their text as keys, as they always have.
    if (TangentSecantTextInput::SupportedFor(gpui_handle_)) {
      secant_text_input_ =
          std::make_unique<TangentSecantTextInput>(gpui_handle_, gpui_host_);
    }
#if !defined(OFFICIAL_BUILD)
    const base::CommandLine& command_line =
        *base::CommandLine::ForCurrentProcess();
    if (command_line.HasSwitch(switches::kTangentTestInput)) {
      base::FilePath test_input_dir =
          command_line.GetSwitchValuePath(switches::kTangentTestInput);
      if (test_input_dir.empty()) {
        test_input_dir = base::FilePath("/tmp");
      }
      test_input_ = std::make_unique<TangentTestInput>(*this, test_input_dir);
      test_input_->Start();
      VLOG(1) << "TangentBrowserView: test-input harness active";
    }
#endif
    // Vsync-phase ticks from the display link (timer fallback), only while
    // GPUI reports demand.
    StartFrameClock();
    WindowSetAppearanceGpuiMac(
        gpui_handle_, GetNativeTheme()->preferred_color_scheme() ==
                          ui::NativeTheme::PreferredColorScheme::kDark);
    if (const std::optional<double> width = RememberedSidebarWidth()) {
      WindowSetSidebarWidthGpuiMac(gpui_handle_, *width);
    }
    RestoreDevToolsDockToGpui();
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
    settings_controller_ = std::make_unique<TangentSettingsController>(this);
    saved_data_controller_ = std::make_unique<TangentSavedDataController>(
        this, base::BindRepeating(&SetSavedDataGpuiMac, gpui_handle_));
    VLOG(1) << "TangentBrowserView: GPUI bridge initialized";
    return true;
  } else {
    LOG(ERROR) << "TangentBrowserView: GPUI bridge init failed";
    return false;
  }
}

}  // namespace tangent
