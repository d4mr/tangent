// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_media_controller.h"

#include <algorithm>

#include "chrome/browser/picture_in_picture/picture_in_picture_window_manager.h"
#include "services/media_session/public/cpp/media_position.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"

namespace tangent {

using browser_view_internal::LiveFaviconPng;
using browser_view_internal::ParseTabUuid;

class TangentMediaController::SessionObserver
    : public content::WebContentsObserver,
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
    muted_while_active_ = false;
    receiver_.reset();
    Observe(nullptr);
    controller_->Recompute();
  }
  void PrimaryPageChanged(content::Page&) override {
    if (muted_while_active_) {
      muted_while_active_ = false;
      available_ = false;
      playing_ = false;
      controller_->Recompute();
    }
  }
  void DidUpdateAudioMutingState(bool muted) override {
    if (muted) {
      if (available_ || playing_) {
        muted_while_active_ = true;
        if (recency_ == 0) {
          recency_ = ++controller_->next_recency_;
        }
      }
    } else {
      muted_while_active_ = false;
    }
    controller_->Recompute();
  }

  void MediaSessionInfoChanged(
      media_session::mojom::MediaSessionInfoPtr info) override {
    const bool was_playing = playing_;
    const bool session_active =
        info && info->is_controllable &&
        info->state !=
            media_session::mojom::MediaSessionInfo::SessionState::kInactive;
    if (session_active) {
      available_ = true;
      playing_ = info->playback_state ==
                 media_session::mojom::MediaPlaybackState::kPlaying;
      muted_while_active_ = false;
      if (playing_ && (!was_playing || recency_ == 0)) {
        recency_ = ++controller_->next_recency_;
      }
    } else if (web_contents() && web_contents()->IsAudioMuted() &&
               (available_ || playing_ || muted_while_active_)) {
      // Chromium removes the player from MediaSession while a tab is muted so
      // it does not claim OS audio focus. Keep the sidebar mini-player alive
      // while the tab stays muted so the user can always see and unmute it.
      muted_while_active_ = true;
      available_ = true;
      if (recency_ == 0) {
        recency_ = ++controller_->next_recency_;
      }
    } else {
      available_ = false;
      playing_ = false;
      muted_while_active_ = false;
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
      const std::optional<media_session::MediaPosition>& position) override {
    position_ = position;
    controller_->Recompute();
  }

  bool available() const { return available_ && recency_ > 0; }
  void ClearMutedHold() {
    muted_while_active_ = false;
    available_ = false;
    playing_ = false;
    controller_->Recompute();
  }
  bool playing() const { return playing_; }
  bool can_previous() const { return can_previous_; }
  bool can_next() const { return can_next_; }
  uint64_t recency() const { return recency_; }
  const std::string& profile_key() const { return profile_key_; }
  const std::string& tab_id() const { return tab_id_; }
  const std::optional<media_session::MediaPosition>& position() const {
    return position_;
  }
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
    return LiveFaviconPng(controller_->owner_->favicon_controller_.get(),
                          web_contents(), /*dark_background=*/true);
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
  bool muted_while_active_ = false;
  bool can_previous_ = false;
  bool can_next_ = false;
  std::optional<media_session::MediaPosition> position_;
  uint64_t recency_ = 0;
  uint64_t artwork_request_ = 0;
  base::WeakPtrFactory<SessionObserver> weak_factory_{this};
};

TangentMediaController::TangentMediaController(TangentBrowserView* owner)
    : owner_(owner) {}

TangentMediaController::~TangentMediaController() = default;

void TangentMediaController::Recompute() {
  SessionObserver* latest = nullptr;
  for (const auto& [contents, observer] : observers_) {
    if (observer->available() &&
        (!latest || (observer->playing() && !latest->playing()) ||
         (observer->playing() == latest->playing() &&
          observer->recency() > latest->recency()))) {
      latest = observer.get();
    }
  }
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
  uint64_t duration_ms = 0;
  uint64_t position_ms = 0;
  double playback_rate = 0.0;
  if (const auto& pos = latest->position(); pos.has_value()) {
    const base::TimeDelta dur = pos->duration();
    if (!dur.is_max() && dur > base::TimeDelta()) {
      duration_ms = static_cast<uint64_t>(dur.InMilliseconds());
      const int64_t cur = std::clamp<int64_t>(
          pos->GetPosition().InMilliseconds(), 0, dur.InMilliseconds());
      position_ms = static_cast<uint64_t>(cur);
      playback_rate = std::max(0.0, pos->playback_rate());
    }
  }
  WindowSetMediaPositionGpuiMac(owner_->gpui_handle_, duration_ms, position_ms,
                                playback_rate);
}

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
    if (control == "stop") {
      observer->ClearMutedHold();
      if (session) {
        session->Stop(content::MediaSession::SuspendType::kUI);
      }
      return;
    }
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
    } else if (control == "pip") {
      PictureInPictureWindowManager* pip_manager =
          PictureInPictureWindowManager::GetInstance();
      if (pip_manager && pip_manager->GetWebContents() == contents) {
        pip_manager->ExitPictureInPicture();
      } else {
        session->EnterPictureInPicture();
      }
    }
    return;
  }
}

void TangentMediaController::SeekTo(const std::string& profile_key,
                                    const std::string& tab_id,
                                    base::TimeDelta seek_time) {
  for (const auto& [contents, observer] : observers_) {
    if (observer->profile_key() != profile_key ||
        observer->tab_id() != tab_id) {
      continue;
    }
    if (content::MediaSession* session = observer->session()) {
      session->SeekTo(std::max(base::TimeDelta(), seek_time));
    }
    return;
  }
}

}  // namespace tangent
