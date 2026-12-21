// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_protected_media.h"

#include <array>
#include <cstddef>
#include <set>
#include <string>
#include <string_view>
#include <utility>

#include "base/functional/bind.h"
#include "base/memory/self_deleting.h"
#include "base/strings/strcat.h"
#include "base/strings/string_util.h"
#include "base/strings/utf_string_conversions.h"
#include "base/timer/timer.h"
#include "components/tabs/public/tab_interface.h"
#include "components/url_formatter/elide_url.h"
#include "content/public/browser/document_service.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/page.h"
#include "content/public/browser/reload_type.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "content/public/browser/web_contents_user_data.h"
#include "tangent/browser/surfaces/protected_media.mojom.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/webkit/tangent_webkit_surface.h"
#include "url/origin.h"

namespace tangent::surfaces {

namespace {

constexpr size_t kMaxKeySystemBytes = 64;
// Bounds what one tab remembers; past it a dismissed origin can ask again.
constexpr size_t kMaxDismissedOrigins = 32;
constexpr std::array<std::string_view, 3> kProtectedKeySystems = {
    "com.widevine.alpha",
    "com.microsoft.playready",
    "com.apple.fps",
};

class ProtectedMediaNotice
    : public content::WebContentsUserData<ProtectedMediaNotice>,
      public content::WebContentsObserver,
      public SurfaceClient {
 public:
  ProtectedMediaNotice(const ProtectedMediaNotice&) = delete;
  ProtectedMediaNotice& operator=(const ProtectedMediaNotice&) = delete;
  ~ProtectedMediaNotice() override = default;

  void OnRefused(const url::Origin& origin) {
    if (phase_ != Phase::kWatching) {
      return;
    }
    if (dismissed_.contains(origin)) {
      phase_ = Phase::kSettled;
      return;
    }
    // The user already chose WebKit for this site.
    if (TangentContentEngine::IsOriginRemembered(&GetWebContents()) &&
        TangentContentEngine::RequestWebKit(&GetWebContents())) {
      phase_ = Phase::kSettled;
      return;
    }
    phase_ = Phase::kPending;
    origin_ = origin;
    delay_.Start(FROM_HERE, kProtectedMediaNoticeDelay,
                 base::BindOnce(&ProtectedMediaNotice::ShowCard,
                                base::Unretained(this)));
  }

  // content::WebContentsObserver:
  void PrimaryPageChanged(content::Page&) override { Reset(Phase::kWatching); }
  // Someone who closed the notice and still has no video reloads. A page that
  // reloads itself has asked nothing, so its closed notice stays closed.
  void DidFinishNavigation(content::NavigationHandle* navigation) override {
    if (navigation->IsInPrimaryMainFrame() && navigation->HasCommitted() &&
        !navigation->IsSameDocument() && !navigation->IsRendererInitiated() &&
        navigation->GetReloadType() != content::ReloadType::NONE) {
      dismissed_.erase(
          GetWebContents().GetPrimaryMainFrame()->GetLastCommittedOrigin());
    }
  }

  // SurfaceClient: play it in WebKit, always do so for this site, or close.
  bool OnSurfaceAction(const SurfaceAnswer& answer) override {
    if (phase_ != Phase::kShown) {
      return false;
    }
    switch (answer.action) {
      case SurfaceAction::kDismiss:
        if (dismissed_.size() < kMaxDismissedOrigins) {
          dismissed_.insert(origin_);
        }
        Reset(Phase::kSettled);
        return true;
      case SurfaceAction::kFollowLink:
        if (!offers_remember_) {
          return false;
        }
        // A refused write changes nothing, and this page still plays.
        TangentContentEngine::SetOriginRemembered(&GetWebContents(), true);
        [[fallthrough]];
      case SurfaceAction::kAllow:
        return PlayWithWebKit();
      default:
        return false;
    }
  }

 private:
  friend class content::WebContentsUserData<ProtectedMediaNotice>;

  // One page's progress; a new primary page starts again at kWatching.
  enum class Phase { kWatching, kPending, kShown, kSettled };

  explicit ProtectedMediaNotice(content::WebContents* contents)
      : content::WebContentsUserData<ProtectedMediaNotice>(*contents),
        content::WebContentsObserver(contents) {}

  void ShowCard() {
    phase_ = Phase::kShown;
    InfoBarFacts facts;
    facts.title = "This video needs Apple FairPlay";
    can_play_ = TangentContentEngine::CanOfferWebKit(&GetWebContents());
    offers_remember_ =
        can_play_ && TangentContentEngine::CanRememberOrigin(&GetWebContents());
    if (can_play_) {
      facts.message =
          "Tangent can play it here using Apple's WebKit. You'll sign in once "
          "for this profile, and Chrome extensions won't run in this tab.";
      facts.ok_label = "Play with WebKit";
      if (offers_remember_) {
        facts.link_text = base::StrCat(
            {"Always use WebKit for ",
             base::UTF16ToUTF8(url_formatter::FormatOriginForSecurityDisplay(
                 origin_, url_formatter::SchemeDisplay::OMIT_CRYPTOGRAPHIC))});
      }
    } else {
      // A Peek can render this explanation in its chrome above the page.
      facts.allow_in_peek = true;
      facts.message =
          "Tangent can play it using Apple's WebKit once it's open as a "
          "secure page in its own tab.";
    }
    facts.closeable = true;
    surface_ = TangentTabSurfaces::Register(&GetWebContents(), this,
                                            std::move(facts));
  }

  bool PlayWithWebKit() {
    if (!can_play_) {
      return false;
    }
    Reset(Phase::kSettled);
    if (!TangentContentEngine::RequestWebKit(&GetWebContents())) {
      webkit::ShowWebKitAlert(GetWebContents().GetNativeView(),
                              "Couldn't play with WebKit",
                              "Open this tab in a window and try again.");
    }
    return true;
  }

  void Reset(Phase phase) {
    delay_.Stop();
    surface_ = ScopedSurface();
    phase_ = phase;
  }

  Phase phase_ = Phase::kWatching;
  url::Origin origin_;
  // What the card on screen offered; its answers are checked against it.
  bool can_play_ = false;
  bool offers_remember_ = false;
  std::set<url::Origin> dismissed_;
  base::OneShotTimer delay_;
  ScopedSurface surface_;

  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

WEB_CONTENTS_USER_DATA_KEY_IMPL(ProtectedMediaNotice);

// Lives as long as its document's pipe, which is one message.
class ProtectedMediaReporter final
    : public content::DocumentService<mojom::ProtectedMediaReporter> {
 public:
  ProtectedMediaReporter(
      content::RenderFrameHost& frame,
      mojo::PendingReceiver<mojom::ProtectedMediaReporter> receiver,
      base::SelfDeletingPassKey key)
      : DocumentService(frame, std::move(receiver), key) {}

  void KeySystemRefused(const std::string& key_system) override {
    content::RenderFrameHost& frame = render_frame_host();
    content::WebContents* contents =
        content::WebContents::FromRenderFrameHost(&frame);
    // A prerendered or cached page is not what the user is looking at, and a
    // contents that is not a tab has no window to draw the card.
    if (!frame.IsActive() || !frame.GetPage().IsPrimary() ||
        !tabs::TabInterface::MaybeGetFromContents(contents)) {
      return;
    }
    ReportKeySystemRefused(contents, origin(), key_system);
  }

 private:
  ~ProtectedMediaReporter() override = default;
};

void BindReporter(
    content::RenderFrameHost* frame,
    mojo::PendingReceiver<mojom::ProtectedMediaReporter> receiver) {
  // Owns itself: DocumentService deletes it with the document or the pipe.
  base::MakeSelfDeleting<ProtectedMediaReporter>(*frame, std::move(receiver));
}

}  // namespace

void AddProtectedMediaBinder(
    mojo::BinderMapWithContext<content::RenderFrameHost*>* map) {
  map->Add<mojom::ProtectedMediaReporter>(&BindReporter);
}

bool IsProtectedKeySystem(std::string_view key_system) {
  if (key_system.size() > kMaxKeySystemBytes) {
    return false;
  }
  for (std::string_view family : kProtectedKeySystems) {
    if (key_system == family ||
        base::StartsWith(key_system, base::StrCat({family, "."}))) {
      return true;
    }
  }
  return false;
}

void ReportKeySystemRefused(content::WebContents* contents,
                            const url::Origin& origin,
                            std::string_view key_system) {
  if (!contents || origin.opaque() || !IsProtectedKeySystem(key_system)) {
    return;
  }
  // The embedded document reports its refusal. The site being switched,
  // remembered or dismissed is the top-level document in this tab.
  const auto& site = contents->GetPrimaryMainFrame()->GetLastCommittedOrigin();
  if (site.opaque()) {
    return;
  }
  ProtectedMediaNotice::CreateForWebContents(contents);
  ProtectedMediaNotice::FromWebContents(contents)->OnRefused(site);
}

}  // namespace tangent::surfaces
