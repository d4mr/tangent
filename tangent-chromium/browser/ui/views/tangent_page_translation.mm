// Copyright 2026 The Tangent Authors.
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view.h"

#import <AppKit/AppKit.h>

#include <algorithm>
#include <memory>
#include <optional>
#include <string>
#include <utility>

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/strings/utf_string_conversions.h"
#include "base/uuid.h"
#include "base/values.h"
#include "chrome/common/chrome_isolated_world_ids.h"
#include "content/public/browser/document_user_data.h"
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
// goes to the translator. Reopening reads the originals without changing DOM.
constexpr char16_t kCollect[] = uR"JS((() => {
  if (!document.body || document.designMode === "on") return null;
  const excluded = 'script,style,noscript,code,pre,textarea,input,select,svg,math,' +
      '[translate="no"],.notranslate,[hidden],[inert],[aria-hidden="true"]';
  const canEdit = node => node?.isConnected && node.ownerDocument === document &&
      document.designMode !== 'on' && node.parentElement &&
      !node.parentElement.isContentEditable && !node.parentElement.closest(excluded);
  // A replacement is always translated from the first snapshot. A page
  // edit invalidates just that entry, even when it happens during a request.
  const previous = globalThis.tangentTranslation;
  const entries = previous ? previous.filter(([ref, , shown]) => {
    const node = ref.deref();
    return canEdit(node) && node.data === shown;
  }) : [];
  if (!previous) {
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
      entries.push([new WeakRef(node), node.data, node.data]);
    }
  }
  if (!entries.length) {
    delete globalThis.tangentTranslation;
    return [];
  }
  globalThis.tangentApply = values => {
    delete globalThis.tangentApply;
    if (!values || (values.length && values.length !== entries.length)) return false;
    const changes = [];
    for (let i = 0; i < entries.length; i++) {
      const [ref, original, shown] = entries[i], node = ref.deref();
      if (!canEdit(node) || node.data !== shown) continue;
      const value = values.length
          ? original.replace(/\S[\s\S]*\S|\S/, () => values[i]) : original;
      node.data = value;
      if (values.length) changes.push([ref, original, value]);
    }
    if (changes.length) globalThis.tangentTranslation = changes;
    else delete globalThis.tangentTranslation;
    return changes.length > 0;
  };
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

void Explain(uintptr_t handle, const char* message) {
  auto json = base::WriteJson(base::DictValue().Set("error", message));
  if (json) {
    gpui_bridge_internal::g_api.translate_page(reinterpret_cast<void*>(handle),
                                               nullptr, json->c_str(), nullptr,
                                               [](void*, const char*) {});
  }
}

// Document-scoped, including back/forward cache. The renderer keeps the
// original nodes. Only a verified write publishes a new pair and action.
class Translation : public content::DocumentUserData<Translation> {
 public:
  const std::string id = base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::DictValue pair;
  std::string receipt;
  bool busy = false;

 private:
  explicit Translation(content::RenderFrameHost* frame)
      : DocumentUserData(frame) {}
  friend content::DocumentUserData<Translation>;
  DOCUMENT_USER_DATA_KEY_DECL();
};

DOCUMENT_USER_DATA_KEY_IMPL(Translation);

// One operation from collection to the renderer's reply. A dropped callback
// releases the document too. No two panels can replace each other's snapshot.
struct Request {
  Window window;
  content::WeakDocumentPtr document;
  base::OnceClosure publish;

  ~Request() {
    if (auto* frame = document.AsRenderFrameHostIfValid()) {
      Translation::GetForCurrentDocument(frame)->busy = false;
    }
  }
};

void Applied(std::unique_ptr<Request> request,
             base::DictValue pair,
             base::Value result) {
  auto* frame = request->document.AsRenderFrameHostIfValid();
  if (!frame) {
    return;
  }
  auto* state = Translation::GetForCurrentDocument(frame);
  if (!result.is_bool()) {
    if (CurrentPage(request->window, request->document)) {
      Explain(request->window->gpui_handle(), "The page changed. Try again.");
    }
    return;
  }
  const bool failed = !pair.empty() && !result.GetBool();
  state->pair = result.GetBool() ? std::move(pair) : base::DictValue();
  state->receipt = state->pair.empty()
                       ? std::string()
                       : base::Uuid::GenerateRandomV4().AsLowercaseString();
  std::move(request->publish).Run();
  if (failed && CurrentPage(request->window, request->document) &&
      request->window->GetWidget()) {
    Explain(request->window->gpui_handle(),
            "The page changed. Try translating it again.");
  }
}

// Only a validated string list crosses into the isolated world. An empty
// list explicitly requests restoration. Cancellation never writes any text.
void Apply(std::unique_ptr<Request> request, size_t count, const char* result) {
  auto* frame = CurrentPage(request->window, request->document);
  if (!frame) {
    return;
  }
  auto reply = result ? base::JSONReader::ReadDict(result, base::JSON_PARSE_RFC)
                      : std::nullopt;
  auto* values = reply ? reply->FindList("values") : nullptr;
  auto* pair = reply ? reply->FindDict("pair") : nullptr;
  const bool restore = reply && reply->FindBool("restore").value_or(false);
  if (restore && !Translation::GetForCurrentDocument(frame)->pair.empty()) {
    frame->ExecuteJavaScriptInIsolatedWorld(
        u"globalThis.tangentApply?.([])",
        base::BindOnce(&Applied, std::move(request), base::DictValue()),
        ISOLATED_WORLD_ID_TRANSLATE);
    return;
  }
  if (!values || values->size() != count || !pair ||
      !pair->FindString("source") || !pair->FindString("target") ||
      !std::ranges::all_of(*values,
                           [](const auto& s) { return s.is_string(); })) {
    frame->ExecuteJavaScriptInIsolatedWorld(u"delete globalThis.tangentApply",
                                            base::NullCallback(),
                                            ISOLATED_WORLD_ID_TRANSLATE);
    return;
  }
  auto argument = base::WriteJson(*values);
  if (!argument) {
    return;
  }
  frame->ExecuteJavaScriptInIsolatedWorld(
      u"globalThis.tangentApply?.(" + base::UTF8ToUTF16(*argument) + u")",
      base::BindOnce(&Applied, std::move(request), pair->Clone()),
      ISOLATED_WORLD_ID_TRANSLATE);
}

void PresentTranslation(std::unique_ptr<Request> request,
                        base::DictValue input,
                        base::Value snapshot) {
  auto* frame = CurrentPage(request->window, request->document);
  if (!frame || !request->window->GetWidget()) {
    return;
  }
  NSWindow* parent =
      request->window->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  if (!parent || parent.attachedSheet) {
    return;
  }
  const uintptr_t handle = request->window->gpui_handle();
  const auto* list = snapshot.GetIfList();
  if (!list || list->empty() || list->size() > 1500) {
    if (list && list->empty() &&
        !Translation::GetForCurrentDocument(frame)->pair.empty()) {
      Applied(std::move(request), base::DictValue(), base::Value(false));
    }
    Explain(handle, "There’s no readable page text to translate.");
    return;
  }
  const size_t count = list->size();
  input.Set("strings", std::move(snapshot));
  auto json = base::WriteJson(input);
  if (!json || json->size() > 650000) {
    Explain(handle, "There’s too much text to translate this page.");
    return;
  }
  using Reply = base::OnceCallback<void(const char*)>;
  auto reply = std::make_unique<Reply>(
      base::BindOnce(&Apply, std::move(request), count));
  gpui_bridge_internal::g_api.translate_page(
      reinterpret_cast<void*>(handle), (__bridge void*)parent, json->c_str(),
      reply.release(), [](void* context, const char* result) {
        std::unique_ptr<Reply> reply(static_cast<Reply*>(context));
        std::move(*reply).Run(result);
      });
}

}  // namespace

void SetTranslationGpuiMac(uintptr_t handle,
                           content::WebContents* page,
                           bool on_peek) {
  auto* state =
      page && !page->IsBeingDestroyed()
          ? Translation::GetForCurrentDocument(page->GetPrimaryMainFrame())
          : nullptr;
  gpui_bridge_internal::CallWindow(
      handle, &gpui_bridge_internal::TangentGpuiApi::window_set_translation,
      state ? state->id.c_str() : "", state ? state->receipt.c_str() : "",
      on_peek);
}

void TangentBrowserView::OnEventTranslatePage(const base::DictValue& event) {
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
      Explain(gpui_handle_,
              "Open a web page in a Chromium tab to translate it.");
      return;
    }
    auto* frame = page->GetPrimaryMainFrame();
    auto* state = Translation::GetOrCreateForCurrentDocument(frame);
    const auto* receipt = event.FindString("receipt");
    if (state->busy || (receipt && *receipt != state->receipt)) {
      return;
    }
    base::DictValue input;
    if (!state->pair.empty()) {
      input.Set("pair", state->pair.Clone());
    }
    input.Set("document", state->id);
    input.Set("refresh", event.FindBool("refresh").value_or(false));
    input.Set("peek", AttachedPeekPage().has_value());
    state->busy = true;
    auto request = std::make_unique<Request>();
    request->window = weak_factory_.GetWeakPtr();
    request->document = frame->GetWeakDocumentPtr();
    request->publish =
        base::BindOnce(&TangentBrowserView::SyncTabsToAllWindows);
    frame->ExecuteJavaScriptInIsolatedWorld(
        kCollect,
        base::BindOnce(&PresentTranslation, std::move(request),
                       std::move(input)),
        ISOLATED_WORLD_ID_TRANSLATE);
  } else {
    Explain(gpui_handle_, "On-device translation requires macOS 15 or later.");
  }
}

}  // namespace tangent
