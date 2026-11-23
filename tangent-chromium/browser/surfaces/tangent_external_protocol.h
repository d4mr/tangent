// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_EXTERNAL_PROTOCOL_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_EXTERNAL_PROTOCOL_H_

#include <optional>
#include <string>

#include "content/public/browser/weak_document_ptr.h"

class GURL;

namespace content {
class WebContents;
}

namespace url {
class Origin;
}

namespace tangent::surfaces {

// ExternalProtocolHandler::RunExternalProtocolDialog, Tangent's way
// (slack://, zoommtg://, vscode://). ExternalProtocolHandler has already made
// every decision about whether to ask; this publishes the question as a card
// of the tab, in Chromium's own words, and runs what the stock dialog's buttons
// run: LaunchUrlWithoutSecurityCheck, and SetBlockState for "always allow".
//
// A tab holds one prompt. A newer request replaces it, as a new surface, so
// its buttons re-arm and a page cannot swap the target under a click already
// in flight. Like the stock dialog, it closes unanswered on a navigation to
// another site.
//
// Returns false, showing nothing, for contents that are not a tab (a Chrome
// App window): the caller then shows the stock dialog.
bool ShowExternalProtocolPrompt(
    const GURL& url,
    content::WebContents* contents,
    const std::optional<url::Origin>& initiating_origin,
    content::WeakDocumentPtr initiator_document,
    const std::u16string& program_name);

// The prompt without the tab check: a unit test's contents is in no tab strip.
void ShowExternalProtocolPromptForTesting(
    const GURL& url,
    content::WebContents* contents,
    const std::optional<url::Origin>& initiating_origin,
    const std::u16string& program_name);

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_EXTERNAL_PROTOCOL_H_
