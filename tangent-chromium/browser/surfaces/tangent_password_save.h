// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_PASSWORD_SAVE_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_PASSWORD_SAVE_H_

#include "base/memory/weak_ptr.h"

class PasswordsModelDelegate;

namespace content {
class WebContents;
}

namespace tangent::surfaces {

// The password manager's save / update prompt as an owned surface of the tab.
// the Chromium patch calls these first in TabDialogsViews::ShowManagePasswordsBubble
// and HideManagePasswordsBubble, the one seam ManagePasswordsUIController
// shows and hides every password bubble through.
//
// ManagePasswordsUIController keeps every decision: when the prompt appears,
// what is pending, and what an answer does. Tangent builds the stock bubble's
// own SaveUpdateBubbleController and publishes its title, the site, the
// username and its buttons by Chromium's labels; choosing a button runs what
// the stock PasswordSaveUpdateView runs for it, and closing runs what closing
// the bubble does. The password itself never crosses to GPUI.
//
// Returns true when Chromium asks for a pending save or update, which Tangent
// now shows. Any other password bubble (manage, auto sign-in, move to
// account, ...) returns false and stays stock; a Tangent card for the tab is
// closed first, as the stock bubble closes the current one.
bool ShowPasswordSave(content::WebContents* contents, bool user_action);

// ShowPasswordSave with the delegate it would look up for `contents`
// (PasswordsModelDelegateFromWebContents); for unit tests.
bool ShowPasswordSaveForTesting(content::WebContents* contents,
                                base::WeakPtr<PasswordsModelDelegate> delegate,
                                bool user_action);

// Closes the tab's save / update card, if any (the stock bubble's close).
void HidePasswordSave(content::WebContents* contents);

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_PASSWORD_SAVE_H_
