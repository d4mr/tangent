// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_PROTECTED_MEDIA_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_PROTECTED_MEDIA_H_

#include <string_view>

#include "base/time/time.h"
#include "mojo/public/cpp/bindings/binder_map.h"

namespace content {
class RenderFrameHost;
class WebContents;
}

namespace url {
class Origin;
}

namespace tangent::surfaces {

// Tangent ships without a DRM module of its own, so a page that needs one gets
// a card offering to play it in this tab through Apple's WebKit and FairPlay
// (TangentContentEngine), rather than a blank player.
//
// A refused key system alone proves little: many players probe for DRM and
// then play clear media. So the card waits kProtectedMediaPlaybackGrace after
// the refusal and shows only if nothing in the tab started playing, and it goes
// away if something starts later. It shows at most once per page, and not
// again on an origin the user dismissed it for in this tab. An origin the user
// chose to always open in WebKit skips the card and switches on the refusal.
inline constexpr base::TimeDelta kProtectedMediaPlaybackGrace =
    base::Seconds(4);

// Registers the renderer's report (protected_media.mojom) for a frame.
void AddProtectedMediaBinder(
    mojo::BinderMapWithContext<content::RenderFrameHost*>* map);

// Whether `key_system` names a commercial DRM system. Clear Key is not one,
// and neither is any string a page made up.
bool IsProtectedKeySystem(std::string_view key_system);

// A document of `contents` at `origin` was refused `key_system`.
void ReportKeySystemRefused(content::WebContents* contents,
                            const url::Origin& origin,
                            std::string_view key_system);

// What MediaStartedPlaying does: a harness WebContents has no media players.
void SimulatePlaybackStartedForTesting(content::WebContents* contents);

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_PROTECTED_MEDIA_H_
