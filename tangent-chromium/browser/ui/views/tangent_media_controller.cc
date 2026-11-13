// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_media_controller.h"

#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"

namespace tangent {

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
    receiver_.reset();
    Observe(nullptr);
    controller_->Recompute();
  }

  void MediaSessionInfoChanged(
      media_session::mojom::MediaSessionInfoPtr info) override {
    const bool was_playing = playing_;
    available_ =
        info && info->is_controllable &&
        info->state !=
            media_session::mojom::MediaSessionInfo::SessionState::kInactive;
    playing_ =
        available_ && info->playback_state ==
                          media_session::mojom::MediaPlaybackState::kPlaying;
    if (playing_ && (!was_playing || recency_ == 0)) {
      recency_ = ++controller_->next_recency_;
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
      const std::optional<media_session::MediaPosition>&) override {}

  bool available() const { return available_ && recency_ > 0; }
  bool playing() const { return playing_; }
  bool can_previous() const { return can_previous_; }
  bool can_next() const { return can_next_; }
  uint64_t recency() const { return recency_; }
  const std::string& profile_key() const { return profile_key_; }
  const std::string& tab_id() const { return tab_id_; }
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
    content::NavigationEntry* entry =
        web_contents()->GetController().GetVisibleEntry();
    if (!entry || !entry->GetFavicon().valid ||
        entry->GetFavicon().image.IsEmpty()) {
      return {};
    }
    scoped_refptr<base::RefCountedMemory> png =
        entry->GetFavicon().image.As1xPNGBytes();
    return png ? std::vector<uint8_t>(png->begin(), png->end())
               : std::vector<uint8_t>();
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
  bool can_previous_ = false;
  bool can_next_ = false;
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
    }
    return;
  }
}

}  // namespace tangent
