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
// A request is scoped to a document, with no element or player identity.
// Even a playing video in that document cannot settle the refusal. Allow
// transient documents to navigate away, then keep one notice until the user
// answers or the primary page changes. Dismissal is per top-level site in
// this tab, until the user reloads that site. A remembered site switches
// immediately on refusal.
inline constexpr base::TimeDelta kProtectedMediaNoticeDelay = base::Seconds(4);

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

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_PROTECTED_MEDIA_H_
