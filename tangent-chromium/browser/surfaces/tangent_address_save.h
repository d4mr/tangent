// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_ADDRESS_SAVE_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_ADDRESS_SAVE_H_

#include <memory>

namespace autofill {
class AutofillBubbleBase;
class SaveAddressBubbleController;
class UpdateAddressBubbleController;
}  // namespace autofill

namespace content {
class WebContents;
}

namespace tangent::surfaces {

autofill::AutofillBubbleBase* ShowAddressCard(
    content::WebContents* contents,
    std::unique_ptr<autofill::SaveAddressBubbleController> controller);
autofill::AutofillBubbleBase* ShowAddressCard(
    content::WebContents* contents,
    std::unique_ptr<autofill::UpdateAddressBubbleController> controller);

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_ADDRESS_SAVE_H_
