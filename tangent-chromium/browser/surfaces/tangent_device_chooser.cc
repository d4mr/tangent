// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_device_chooser.h"

#include <algorithm>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/memory/weak_ptr.h"
#include "base/strings/utf_string_conversions.h"
#include "components/permissions/chooser_controller.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "extensions/buildflags/buildflags.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "ui/base/l10n/l10n_util.h"
#include "ui/display/types/display_constants.h"

#if BUILDFLAG(ENABLE_EXTENSIONS)
#include "extensions/browser/app_window/app_window_registry.h"
#endif

namespace tangent::surfaces {

namespace {

using Adapter = DeviceChooserFacts::Adapter;

// Self-owned, like the stock bubble it replaces: it owns the controller and
// lives until the user answers, the requester closes it, or its tab goes
// away. Every end runs exactly one of the controller's Select / Cancel /
// Close, as the stock dialog does.
class TangentDeviceChooser : public SurfaceClient,
                             public permissions::ChooserController::View,
                             public content::WebContentsObserver {
 public:
  TangentDeviceChooser(content::WebContents* contents,
                       std::unique_ptr<permissions::ChooserController> controller,
                       base::ScopedClosureRunner fullscreen_block)
      : content::WebContentsObserver(contents),
        controller_(std::move(controller)),
        fullscreen_block_(std::move(fullscreen_block)) {
    RekeyAll();
    controller_->set_view(this);
    surface_ = TangentTabSurfaces::Register(contents, this, BuildFacts());
  }

  TangentDeviceChooser(const TangentDeviceChooser&) = delete;
  TangentDeviceChooser& operator=(const TangentDeviceChooser&) = delete;

  base::OnceClosure MakeCloseClosure() {
    return base::BindOnce(&TangentDeviceChooser::Finish,
                          weak_factory_.GetWeakPtr(), End::kClose,
                          std::vector<size_t>());
  }

  // SurfaceClient:
  bool OnSurfaceAction(const SurfaceAnswer& answer) override {
    switch (answer.action) {
      case SurfaceAction::kChoose: {
        // As stock, choosing stays open while a scan runs; only the adapter
        // state and a display-only list close it.
        if (controller_->TableViewAlwaysDisabled() ||
            adapter() != Adapter::kReady) {
          return false;
        }
        const std::optional<std::vector<size_t>> indices =
            IndicesOf(answer.choices);
        if (!indices ||
            (indices->size() > 1 && !controller_->AllowMultipleSelection())) {
          return false;  // A vanished option, or a forged multi-choice.
        }
        Finish(End::kSelect, *indices);
        return true;
      }
      case SurfaceAction::kAllow:
        // Only a chooser whose OK needs no selection (the Web Bluetooth
        // scanning prompt) answers without choosing.
        if (!controller_->BothButtonsAlwaysEnabled()) {
          return false;
        }
        Finish(End::kSelect, {});
        return true;
      case SurfaceAction::kDeny:
        Finish(End::kCancel, {});
        return true;
      case SurfaceAction::kDismiss:
        Finish(End::kClose, {});
        return true;
      case SurfaceAction::kRescan:
        if (!controller_->ShouldShowReScanButton() || refreshing_ ||
            adapter() != Adapter::kReady) {
          return false;
        }
        controller_->RefreshOptions();
        return true;
      case SurfaceAction::kOpenSettings:
        // Offered only where the stock view shows the link (the message ids
        // behind it are NOTREACHED elsewhere).
        switch (adapter()) {
          case Adapter::kOff:
            if (!controller_->ShouldShowAdapterOffView()) {
              return false;
            }
            controller_->OpenAdapterOffHelpUrl();
            return true;
          case Adapter::kUnauthorized:
            if (!controller_->ShouldShowAdapterUnauthorizedView()) {
              return false;
            }
            controller_->OpenPermissionPreferences();
            return true;
          case Adapter::kReady:
            return false;
        }
        return false;
      case SurfaceAction::kAllowOnce:
      case SurfaceAction::kSignIn:
      case SurfaceAction::kFollowLink:
      case SurfaceAction::kFind:
      case SurfaceAction::kFindNext:
      case SurfaceAction::kFindPrevious:
      case SurfaceAction::kOpen:
      case SurfaceAction::kClose:
      case SurfaceAction::kDone:
        return false;
    }
    return false;
  }

  // permissions::ChooserController::View:
  void OnOptionsInitialized() override {
    initialized_ = true;
    RekeyAll();
    Publish();
  }
  void OnOptionAdded(size_t index) override {
    if (index > keys_.size()) {
      RekeyAll();  // Out of step with the controller: never trust old keys.
    } else {
      keys_.insert(keys_.begin() + index, next_key_++);
    }
    Publish();
  }
  void OnOptionRemoved(size_t index) override {
    if (index >= keys_.size()) {
      RekeyAll();
    } else {
      keys_.erase(keys_.begin() + index);
    }
    Publish();
  }
  void OnOptionUpdated(size_t index) override { Publish(); }
  void OnAdapterEnabledChanged(bool enabled) override {
    adapter_enabled_ = enabled;
    Publish();
  }
  void OnAdapterAuthorizationChanged(bool authorized) override {
    adapter_authorized_ = authorized;
    Publish();
  }
  void OnRefreshStateChanged(bool refreshing) override {
    // Web Bluetooth never reports OnOptionsInitialized; its scan state is
    // the whole story.
    initialized_ = true;
    refreshing_ = refreshing;
    Publish();
  }

  // content::WebContentsObserver:
  void WebContentsDestroyed() override {
    // Unregister before the contents (and its TangentTabSurfaces) go.
    surface_ = ScopedSurface();
    Finish(End::kClose, {});
  }

 private:
  enum class End { kSelect, kCancel, kClose };

  // Only Finish() deletes a chooser, and it has already detached and moved
  // out the controller.
  ~TangentDeviceChooser() override = default;

  // Display only ("looking" rather than "none found"); never gates a choice.
  bool searching() const { return !initialized_ || refreshing_; }

  // Stock precedence: no OS permission hides everything else.
  Adapter adapter() const {
    if (!adapter_authorized_) {
      return Adapter::kUnauthorized;
    }
    return adapter_enabled_ ? Adapter::kReady : Adapter::kOff;
  }

  // Every option gets a fresh key; a choice naming an old one is rejected.
  void RekeyAll() {
    keys_.clear();
    for (size_t i = 0; i < controller_->NumOptions(); ++i) {
      keys_.push_back(next_key_++);
    }
  }

  std::optional<std::vector<size_t>> IndicesOf(
      const std::vector<uint64_t>& choices) const {
    if (keys_.size() != controller_->NumOptions()) {
      return std::nullopt;
    }
    if (choices.empty()) {
      return std::nullopt;  // Choosing nothing is not an answer.
    }
    std::vector<size_t> indices;
    for (uint64_t key : choices) {
      const auto it = std::ranges::find(keys_, key);
      if (it == keys_.end()) {
        return std::nullopt;
      }
      const size_t index = static_cast<size_t>(it - keys_.begin());
      if (std::ranges::find(indices, index) != indices.end()) {
        return std::nullopt;  // Duplicate key: malformed.
      }
      indices.push_back(index);
    }
    return indices;
  }

  DeviceChooserFacts BuildFacts() const {
    DeviceChooserFacts facts;
    facts.title = base::UTF16ToUTF8(controller_->GetTitle());
    if (keys_.size() == controller_->NumOptions()) {
      const bool signal = controller_->ShouldShowIconBeforeText();
      for (size_t i = 0; i < keys_.size(); ++i) {
        DeviceChooserFacts::Option option;
        option.key = keys_[i];
        option.label = base::UTF16ToUTF8(controller_->GetOption(i));
        option.connected = controller_->IsConnected(i);
        option.paired = controller_->IsPaired(i);
        option.signal_level =
            signal ? controller_->GetSignalStrengthLevel(i) : -1;
        facts.options.push_back(std::move(option));
      }
    }
    facts.no_options_text = base::UTF16ToUTF8(controller_->GetNoOptionsText());
    facts.ok_label = base::UTF16ToUTF8(controller_->GetOkButtonLabel());
    facts.cancel_label = base::UTF16ToUTF8(controller_->GetCancelButtonLabel());
    facts.multiple = controller_->AllowMultipleSelection();
    facts.choosable = !controller_->TableViewAlwaysDisabled();
    facts.ok_without_choice = controller_->BothButtonsAlwaysEnabled();
    facts.rescan_available = controller_->ShouldShowReScanButton();
    facts.searching = searching();
    facts.adapter = adapter();
    // The stock view words the message around its link; the card shows the
    // same sentence and puts the link's text on a button.
    if (facts.adapter == Adapter::kOff && controller_->ShouldShowAdapterOffView()) {
      const std::u16string link = l10n_util::GetStringUTF16(
          controller_->GetTurnAdapterOnLinkTextMessageId());
      facts.adapter_message = base::UTF16ToUTF8(l10n_util::GetStringFUTF16(
          controller_->GetAdapterOffMessageId(), link));
      facts.adapter_link_label = base::UTF16ToUTF8(link);
    } else if (facts.adapter == Adapter::kUnauthorized &&
               controller_->ShouldShowAdapterUnauthorizedView()) {
      const std::u16string link = l10n_util::GetStringUTF16(
          controller_->GetAuthorizeBluetoothLinkTextMessageId());
      facts.adapter_message = base::UTF16ToUTF8(l10n_util::GetStringFUTF16(
          controller_->GetBluetoothUnauthorizedMessageId(), link));
      facts.adapter_link_label = base::UTF16ToUTF8(link);
    }
    return facts;
  }

  void Publish() {
    if (surface_.is_registered()) {
      surface_.Update(BuildFacts());
    }
  }

  void Finish(End end, std::vector<size_t> indices) {
    // The controller's answer can call back into the requester, which may
    // run the close closure or destroy the tab: nothing may reach `this`
    // once the answer starts.
    weak_factory_.InvalidateWeakPtrs();
    controller_->set_view(nullptr);
    surface_ = ScopedSurface();
    std::unique_ptr<permissions::ChooserController> controller =
        std::move(controller_);
    base::ScopedClosureRunner fullscreen_block = std::move(fullscreen_block_);
    Observe(nullptr);
    delete this;
    switch (end) {
      case End::kSelect:
        controller->Select(indices);
        break;
      case End::kCancel:
        controller->Cancel();
        break;
      case End::kClose:
        controller->Close();
        break;
    }
  }

  ScopedSurface surface_;
  std::unique_ptr<permissions::ChooserController> controller_;
  base::ScopedClosureRunner fullscreen_block_;
  // keys_[i] is the stable key of controller option i.
  std::vector<uint64_t> keys_;
  uint64_t next_key_ = 1;
  bool initialized_ = false;
  bool refreshing_ = false;
  bool adapter_enabled_ = true;
  bool adapter_authorized_ = true;
  base::WeakPtrFactory<TangentDeviceChooser> weak_factory_{this};
};

}  // namespace

base::OnceClosure ShowDeviceChooser(
    StockDeviceChooser stock,
    content::RenderFrameHost* owner,
    std::unique_ptr<permissions::ChooserController> controller) {
  content::WebContents* contents =
      content::WebContents::FromRenderFrameHost(owner);
  if (!contents) {
    return base::DoNothing();
  }
#if BUILDFLAG(ENABLE_EXTENSIONS)
  if (extensions::AppWindowRegistry::Get(owner->GetBrowserContext())
          ->GetAppWindowForWebContents(contents)) {
    return std::move(stock).Run(owner, std::move(controller));
  }
#endif
  // As stock: a chooser never shows over a fullscreen page, which could
  // otherwise imitate it.
  std::optional<base::ScopedClosureRunner> fullscreen_block =
      contents->ForSecurityDropFullscreen(display::kInvalidDisplayId);
  if (!fullscreen_block) {
    return base::DoNothing();
  }
  auto* chooser = new TangentDeviceChooser(contents, std::move(controller),
                                           std::move(*fullscreen_block));
  return chooser->MakeCloseClosure();
}

}  // namespace tangent::surfaces
