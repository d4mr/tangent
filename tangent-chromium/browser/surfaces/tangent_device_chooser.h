// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_DEVICE_CHOOSER_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_DEVICE_CHOOSER_H_

#include <memory>

#include "base/functional/callback.h"

namespace content {
class RenderFrameHost;
}

namespace permissions {
class ChooserController;
}

namespace tangent::surfaces {

using StockDeviceChooser = base::OnceCallback<base::OnceClosure(
    content::RenderFrameHost*,
    std::unique_ptr<permissions::ChooserController>)>;

// chrome::ShowDeviceChooserDialog, Tangent's way (the Chromium patch routes the
// stock function here). Every WebUSB, Web Bluetooth, WebHID and Web Serial
// chooser is published as an owned surface on the requesting tab. The stock
// bubble resolves its window through the hidden host and bails when the tab
// is not that host's active tab, so in Tangent it often never appeared.
//
// `stock` is used only for Chrome App windows, which are not Tangent tabs.
// Returns the closure the requester runs to close the chooser early; it is
// safe to run after the chooser has already gone.
base::OnceClosure ShowDeviceChooser(
    StockDeviceChooser stock,
    content::RenderFrameHost* owner,
    std::unique_ptr<permissions::ChooserController> controller);

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_DEVICE_CHOOSER_H_
