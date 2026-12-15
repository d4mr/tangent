// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/web_store_presentation.h"

#include "base/functional/callback_helpers.h"
#include "chrome/common/chrome_isolated_world_ids.h"
#include "content/public/browser/page.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "content/public/browser/web_contents_user_data.h"
#include "url/gurl.h"
#include "url/origin.h"

namespace tangent {
namespace {

// Only change the Store's presentation. The original control, enabled state,
// event handlers, webstorePrivate calls and browser prompts stay intact.
// The Store renders part of its UI after load and reuses the document across
// listings. Its install action and Chrome promotion have separate markers.
constexpr char16_t kStorePresentation[] = uR"JS(
(() => {
  if (location.origin !== 'https://chromewebstore.google.com' || self !== top ||
      document.tangentStorePresentation) return;
  document.tangentStorePresentation = true;

  // Match the Install Chrome promotion specifically. Compatibility, policy
  // and security notices use the same banner layout with different actions.
  // The outer slot adds its own margins. Collapse it only for a lone promo.
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(`
    .gSrP5d:has(> .xX710b:only-child [jslog^="276336;"]),
    .gSrP5d:has(> [data-tangent-chrome-promo]:only-child),
    .xX710b.XtdnDc:has([jslog^="276336;"]),
    iframe[name="callout"][src^="https://ogs.google."][src*="/widget/callout"],
    [data-tangent-chrome-promo] { display: none !important; }
  `);
  document.adoptedStyleSheets.push(sheet);

  const installLabel = 'Add to Tangent';
  const install = '[jscontroller="ri2s0b"] button, button[jsname="wQO0od"], ' +
                  'button[jslog="177592"]';
  function refresh() {
    for (const button of document.querySelectorAll(install)) {
      const label = button.querySelector('[jsname="V67aGc"]') || button;
      for (const node of label.childNodes) {
        if (node.nodeType === Node.TEXT_NODE &&
            node.data.trim() === 'Add to Chrome') {
          node.data = installLabel;
        }
      }
      for (const attr of ['aria-label', 'title']) {
        if (button.getAttribute(attr) === 'Add to Chrome')
          button.setAttribute(attr, installLabel);
      }
    }
    for (const banner of document.querySelectorAll('.xX710b')) {
      const message = banner.querySelector('.UWpb5')?.textContent.trim();
      banner.toggleAttribute('data-tangent-chrome-promo',
          message === 'Switch to Chrome to install extensions and themes');
    }
    for (const dialog of document.querySelectorAll('[role="dialog"], dialog')) {
      const text = dialog.textContent;
      dialog.toggleAttribute('data-tangent-chrome-promo',
          text.includes('Switch to Chrome?') && text.includes('Get Chrome'));
    }
  }
  new MutationObserver(refresh).observe(document, {
    childList: true, characterData: true, subtree: true,
    attributeFilter: ['aria-label', 'title', 'jsname', 'jslog']
  });
  refresh();
})();
)JS";

class WebStorePresentation final
    : public content::WebContentsUserData<WebStorePresentation>,
      public content::WebContentsObserver {
 public:
  ~WebStorePresentation() override = default;

 private:
  friend class content::WebContentsUserData<WebStorePresentation>;

  explicit WebStorePresentation(content::WebContents* contents)
      : content::WebContentsUserData<WebStorePresentation>(*contents),
        content::WebContentsObserver(contents) {}

  void PrimaryPageChanged(content::Page& page) override {
    content::RenderFrameHost& frame = page.GetMainDocument();
    const GURL& url = frame.GetLastCommittedURL();
    if (!url.SchemeIs("https") || url.host() != "chromewebstore.google.com" ||
        !frame.GetLastCommittedOrigin().IsSameOriginWith(
            GURL("https://chromewebstore.google.com/"))) {
      return;
    }
    frame.ExecuteJavaScriptInIsolatedWorld(kStorePresentation,
                                           base::NullCallback(),
                                           ISOLATED_WORLD_ID_CHROME_INTERNAL);
  }

  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

WEB_CONTENTS_USER_DATA_KEY_IMPL(WebStorePresentation);

}  // namespace

void WatchWebStorePresentation(content::WebContents* contents) {
  WebStorePresentation::CreateForWebContents(contents);
}

}  // namespace tangent
