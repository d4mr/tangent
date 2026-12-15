// Copyright 2026 The Tangent Authors.
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view.h"

#import <AppKit/AppKit.h>

#include <algorithm>
#include <memory>
#include <string>
#include <utility>

#include "base/functional/bind.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/strings/utf_string_conversions.h"
#include "base/values.h"
#include "chrome/common/chrome_isolated_world_ids.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/weak_document_ptr.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "ui/views/widget/widget.h"

namespace tangent {
namespace {

// Runs only in the dedicated isolated world, never in a site's JS context.
// Keep a bounded snapshot of text nodes. Neither markup nor editable content
// goes to the translator. A second invocation restores surviving originals.
constexpr char16_t kCollect[] = uR"JS((() => {
  if (globalThis.tangentOriginal) {
    globalThis.tangentOriginal();
    delete globalThis.tangentOriginal;
    return true;
  }
  if (!document.body || document.designMode === "on") return [];
  const excluded = 'script,style,noscript,code,pre,textarea,input,select,svg,math,' +
      '[translate="no"],.notranslate,[hidden],[inert],[aria-hidden="true"]';
  const canEdit = node => node?.isConnected && node.ownerDocument === document &&
      document.designMode !== 'on' && node.parentElement &&
      !node.parentElement.isContentEditable && !node.parentElement.closest(excluded);
  const entries = [];
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  let length = 0;
  for (let i = 0; i < 20000 && entries.length < 1500; ++i) {
    const node = walker.nextNode();
    if (!node) break;
    const el = node.parentElement;
    if (node.length > 5000 || !node.data.trim() || !canEdit(node) ||
        !el.checkVisibility({visibilityProperty: true, opacityProperty: true})) continue;
    if (length + node.length > 100000) break;
    length += node.length;
    entries.push([new WeakRef(node), node.data]);
  }
  if (entries.length) {
    globalThis.tangentApply = values => {
      delete globalThis.tangentApply;
      if (!values || values.length !== entries.length) return false;
      const changes = [];
      for (let i = 0; i < entries.length; i++) {
        const [ref, original] = entries[i], node = ref.deref();
        if (!canEdit(node) || node.data !== original) continue;
        const value = original.replace(/\S[\s\S]*\S|\S/, () => values[i]);
        changes.push([ref, original, value]);
        node.data = value;
      }
      if (changes.length) globalThis.tangentOriginal = () => {
        for (const [ref, original, value] of changes) {
          const node = ref.deref();
          if (canEdit(node) && node.data === value)
            node.data = original;
        }
      };
      return changes.length > 0;
    };
  }
  return entries.map(([, text]) => text.trim());
})())JS";

using Window = base::WeakPtr<TangentBrowserView>;

content::RenderFrameHost* CurrentPage(Window window,
                                      content::WeakDocumentPtr document) {
  auto* frame = document.AsRenderFrameHostIfValid();
  auto* page = window ? window->EffectivePageWebContents() : nullptr;
  return frame && frame->IsActive() && page &&
                 page->GetPrimaryMainFrame() == frame &&
                 !TangentContentEngine::IsCarrier(page)
             ? frame
             : nullptr;
}

void Explain(NSWindow* parent, NSString* message) {
  if (parent && !parent.attachedSheet) {
    NSAlert* alert = [[NSAlert alloc] init];
    alert.messageText = @"Translate Page";
    alert.informativeText = message;
    [alert beginSheetModalForWindow:parent completionHandler:nil];
  }
}

// JSON only crosses the bridge. Never interpolate a page string as code.
using Reply = base::OnceCallback<void(const char*)>;

void Apply(Window window, content::WeakDocumentPtr document, size_t count,
           const char* result) {
  auto* frame = CurrentPage(window, document);
  if (!frame) {
    return;
  }
  std::string argument = "null";
  if (result) {
    auto list = base::JSONReader::ReadList(result, base::JSON_PARSE_RFC);
    if (list && list->size() == count &&
        std::ranges::all_of(*list, [](const auto& s) { return s.is_string(); })) {
      argument = base::WriteJson(*list).value_or("null");
    }
  }
  frame->ExecuteJavaScriptInIsolatedWorld(
      u"globalThis.tangentApply?.(" + base::UTF8ToUTF16(argument) + u")",
      base::BindOnce([](Window window, content::WeakDocumentPtr document,
                        bool cancelled, base::Value applied) {
        if (!cancelled && (!applied.is_bool() || !applied.GetBool()) &&
            CurrentPage(window, document) && window->GetWidget()) {
          Explain(window->GetWidget()->GetNativeWindow().GetNativeNSWindow(),
                  @"The page changed. Try translating it again.");
        }
      }, window, document, !result),
      ISOLATED_WORLD_ID_TRANSLATE);
}

void ShowSheet(Window window, content::WeakDocumentPtr document,
               base::Value snapshot) {
  if (!CurrentPage(window, document) || snapshot.is_bool() || !window->GetWidget()) {
    return;
  }
  NSWindow* parent = window->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  const auto* list = snapshot.GetIfList();
  auto json = base::WriteJson(snapshot);
  if (!list || list->empty() || list->size() > 1500 || !json ||
      json->size() > 650000) {
    Explain(parent, @"There’s no readable page text to translate.");
    return;
  }
  if (!parent || parent.attachedSheet) {
    return;
  }
  auto reply = std::make_unique<Reply>(
      base::BindOnce(&Apply, window, document, list->size()));
  gpui_bridge_internal::g_api.translate_page(
      (__bridge void*)parent, json->c_str(), reply.release(),
      [](void* context, const char* result) {
        std::unique_ptr<Reply> reply(static_cast<Reply*>(context));
        std::move(*reply).Run(result);
      });
}

}  // namespace

void TangentBrowserView::OnEventTranslatePage(const base::DictValue&) {
  if (!GetWidget() || !gpui_bridge_internal::GpuiBridgeReady()) {
    return;
  }
  NSWindow* parent = GetWidget()->GetNativeWindow().GetNativeNSWindow();
  if (!parent || parent.attachedSheet) {
    return;
  }
  if (@available(macOS 15, *)) {
    auto* page = EffectivePageWebContents();
    if (!page || TangentContentEngine::IsCarrier(page) ||
        !page->GetLastCommittedURL().SchemeIsHTTPOrHTTPS() ||
        !page->GetPrimaryMainFrame()->IsRenderFrameLive()) {
      Explain(parent, @"Open a web page in a Chromium tab to translate it.");
      return;
    }
    auto* frame = page->GetPrimaryMainFrame();
    frame->ExecuteJavaScriptInIsolatedWorld(
        kCollect, base::BindOnce(&ShowSheet, weak_factory_.GetWeakPtr(),
                                 frame->GetWeakDocumentPtr()),
        ISOLATED_WORLD_ID_TRANSLATE);
  } else {
    Explain(parent, @"On-device translation requires macOS 15 or later.");
  }
}

}  // namespace tangent
