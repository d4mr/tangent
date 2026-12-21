// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/renderer/blink/tangent_selector_token_observer.h"

#include <algorithm>
#include <cstdint>

#include "base/check.h"
#include "third_party/blink/public/platform/task_type.h"
#include "third_party/blink/renderer/bindings/core/v8/to_v8_traits.h"
#include "third_party/blink/renderer/core/dom/document.h"
#include "third_party/blink/renderer/core/dom/element.h"
#include "third_party/blink/renderer/core/dom/element_traversal.h"
#include "third_party/blink/renderer/core/dom/space_split_string.h"
#include "third_party/blink/renderer/core/frame/local_dom_window.h"
#include "third_party/blink/renderer/core/html/html_element.h"
#include "third_party/blink/renderer/core/html_names.h"
#include "third_party/blink/renderer/platform/bindings/script_state.h"
#include "third_party/blink/renderer/platform/bindings/v8_binding.h"
#include "third_party/blink/renderer/platform/heap/persistent.h"
#include "third_party/blink/renderer/platform/weborigin/security_origin.h"
#include "third_party/blink/renderer/platform/wtf/functional.h"
#include "third_party/blink/renderer/platform/wtf/threading.h"
#include "v8/include/v8-container.h"
#include "v8/include/v8-exception.h"
#include "v8/include/v8-function.h"
#include "v8/include/v8-microtask-queue.h"
#include "v8/include/v8-object.h"
#include "v8/include/v8-primitive.h"

namespace blink {

namespace {

// Must stay aligned with extension_misc::kTangentUBlockOriginExtensionId.
constexpr char kUBlockOriginExtensionId[] = "fkgkibajhfbepljeaefdnfnegdcjomkh";
constexpr char kObserveSelectorBindingName[] = "__tangentObserveSelectorTokens";
constexpr char kObserveIframeBindingName[] = "__tangentObserveInsertedIframes";

// Matches upstream uBlock Origin domSurveyor's maxSurveyNodes (65536) plus
// hard memory/batch caps so infinite-DOM pages stay bounded without clearing
// and endlessly re-delivering seen sets.
constexpr size_t kMaxSurveyNodes = 65536;
constexpr size_t kMaxSeenBytes = 4 * 1024 * 1024;
constexpr size_t kMaxSeenEntries = 65536;
constexpr size_t kMaxPendingTokensPerKind = 16384;
constexpr size_t kMaxPendingIframes = 4096;
constexpr size_t kMaxDeliverBatchPerKind = 2048;

// Main-thread-only fast-path state. DOM Document/Element mutations only occur
// on the Blink main thread. `g_cached_observer` is always cleared before an
// observer deactivates or is destroyed, so neither cached pointer can dangle.
uint32_t g_active_observer_count = 0;
const Document* g_cached_doc = nullptr;
TangentSelectorTokenObserver* g_cached_observer = nullptr;

void ClearCacheIfMatches(const TangentSelectorTokenObserver* observer) {
  if (g_cached_observer == observer) {
    g_cached_doc = nullptr;
    g_cached_observer = nullptr;
  }
}

bool ShouldIgnoreElement(const Element& element) {
  const Document& doc = element.GetDocument();
  if (&element == doc.documentElement() || &element == doc.body()) {
    // uBO surveys <html> and <body> separately in safe-only mode.
    return true;
  }
  const AtomicString& tag = element.localName();
  return tag == html_names::kBrTag.LocalName() ||
         tag == html_names::kHeadTag.LocalName() ||
         tag == html_names::kLinkTag.LocalName() ||
         tag == html_names::kMetaTag.LocalName() ||
         tag == html_names::kScriptTag.LocalName() ||
         tag == html_names::kStyleTag.LocalName();
}

size_t ApproxStringBytes(const AtomicString& s) {
  return s.Is8Bit() ? s.length() : s.length() * 2;
}

bool ResolveDocumentForCallback(
    const v8::FunctionCallbackInfo<v8::Value>& info,
    ScriptState** out_script_state,
    Document** out_document) {
  v8::Isolate* isolate = info.GetIsolate();
  v8::Local<v8::Context> context = isolate->GetCurrentContext();
  ScriptState* script_state = ScriptState::From(isolate, context);
  if (!script_state || !script_state->World().IsIsolatedWorld()) {
    return false;
  }
  ExecutionContext* execution_context = ExecutionContext::From(script_state);
  auto* window = DynamicTo<LocalDOMWindow>(execution_context);
  if (!window) {
    return false;
  }
  Document* document = window->document();
  if (!document) {
    return false;
  }
  *out_script_state = script_state;
  *out_document = document;
  return true;
}

}  // namespace

// static
const char TangentSelectorTokenObserver::kSupplementName[] =
    "TangentSelectorTokenObserver";

// static
void TangentSelectorTokenObserver::InstallIfAllowed(
    ScriptState* script_state,
    const SecurityOrigin* origin) {
  if (!script_state || !origin) {
    return;
  }
  if (!script_state->World().IsIsolatedWorld()) {
    return;
  }
  if (origin->Protocol() != "chrome-extension" ||
      origin->Host() != kUBlockOriginExtensionId) {
    return;
  }
  if (!script_state->ContextIsValid()) {
    return;
  }

  ScriptState::Scope scope(script_state);
  v8::Isolate* isolate = script_state->GetIsolate();
  v8::Local<v8::Context> context = script_state->GetContext();
  v8::Local<v8::Object> global = context->Global();
  v8::PropertyAttribute attrs = static_cast<v8::PropertyAttribute>(
      v8::ReadOnly | v8::DontEnum | v8::DontDelete);

  v8::Local<v8::Function> selector_fn;
  if (v8::Function::New(
          context, &TangentSelectorTokenObserver::ObserveSelectorCallback)
          .ToLocal(&selector_fn)) {
    std::ignore = global->DefineOwnProperty(
        context, V8AtomicString(isolate, kObserveSelectorBindingName),
        selector_fn, attrs);
  }

  v8::Local<v8::Function> iframe_fn;
  if (v8::Function::New(context,
                        &TangentSelectorTokenObserver::ObserveIframeCallback)
          .ToLocal(&iframe_fn)) {
    std::ignore = global->DefineOwnProperty(
        context, V8AtomicString(isolate, kObserveIframeBindingName), iframe_fn,
        attrs);
  }
}

// static
TangentSelectorTokenObserver* TangentSelectorTokenObserver::ActiveFor(
    Element& element) {
  DCHECK(IsMainThread());
  if (g_active_observer_count == 0 || !element.isConnected()) {
    return nullptr;
  }
  Document& doc = element.GetDocument();
  if (&doc == g_cached_doc) {
    return g_cached_observer;
  }
  auto* observer = Supplement<Document>::From<TangentSelectorTokenObserver>(doc);
  if (!observer || !observer->IsAnyActive()) {
    return nullptr;
  }
  g_cached_doc = &doc;
  g_cached_observer = observer;
  return observer;
}

// static
void TangentSelectorTokenObserver::DidInsertElement(Element& element) {
  auto* observer = ActiveFor(element);
  if (!observer) {
    return;
  }
  if (observer->IsSelectorActive()) {
    observer->CollectElement(element);
  }
  if (observer->IsIframeActive() &&
      element.HasTagName(html_names::kIFrameTag)) {
    observer->EnqueueIframe(element);
  }
}

// static
void TangentSelectorTokenObserver::DidChangeId(Element& element,
                                               const AtomicString& new_value) {
  auto* observer = ActiveFor(element);
  if (!observer || !observer->IsSelectorActive() ||
      ShouldIgnoreElement(element)) {
    return;
  }
  observer->CollectIdValue(new_value);
}

// static
void TangentSelectorTokenObserver::DidChangeClass(
    Element& element,
    const AtomicString& new_value) {
  auto* observer = ActiveFor(element);
  if (!observer || !observer->IsSelectorActive() ||
      ShouldIgnoreElement(element)) {
    return;
  }
  observer->CollectClassChange(element, new_value);
}

// static
void TangentSelectorTokenObserver::ObserveSelectorCallback(
    const v8::FunctionCallbackInfo<v8::Value>& info) {
  ScriptState* script_state = nullptr;
  Document* document = nullptr;
  if (!ResolveDocumentForCallback(info, &script_state, &document)) {
    return;
  }

  auto* observer =
      Supplement<Document>::From<TangentSelectorTokenObserver>(*document);
  if (info.Length() < 1 || !info[0]->IsFunction()) {
    if (observer) {
      observer->StopSelector();
    }
    return;
  }

  if (!observer) {
    observer = MakeGarbageCollected<TangentSelectorTokenObserver>(*document);
    ProvideTo(*document, observer);
  }
  observer->StartSelector(script_state, info[0].As<v8::Function>());
}

// static
void TangentSelectorTokenObserver::ObserveIframeCallback(
    const v8::FunctionCallbackInfo<v8::Value>& info) {
  ScriptState* script_state = nullptr;
  Document* document = nullptr;
  if (!ResolveDocumentForCallback(info, &script_state, &document)) {
    return;
  }

  auto* observer =
      Supplement<Document>::From<TangentSelectorTokenObserver>(*document);
  if (info.Length() < 1 || !info[0]->IsFunction()) {
    if (observer) {
      observer->StopIframe();
    }
    return;
  }

  if (!observer) {
    observer = MakeGarbageCollected<TangentSelectorTokenObserver>(*document);
    ProvideTo(*document, observer);
  }
  observer->StartIframe(script_state, info[0].As<v8::Function>());
}

TangentSelectorTokenObserver::TangentSelectorTokenObserver(Document& document)
    : Supplement<Document>(document),
      ExecutionContextLifecycleObserver(document.GetExecutionContext()) {}

TangentSelectorTokenObserver::~TangentSelectorTokenObserver() {
  if (counted_active_) {
    --g_active_observer_count;
    counted_active_ = false;
  }
  ClearCacheIfMatches(this);
}

void TangentSelectorTokenObserver::Trace(Visitor* visitor) const {
  visitor->Trace(selector_script_state_);
  visitor->Trace(selector_callback_);
  visitor->Trace(iframe_script_state_);
  visitor->Trace(iframe_callback_);
  visitor->Trace(pending_iframes_);
  Supplement<Document>::Trace(visitor);
  ExecutionContextLifecycleObserver::Trace(visitor);
}

void TangentSelectorTokenObserver::ContextDestroyed() {
  StopAll();
}

void TangentSelectorTokenObserver::UpdateActiveRegistration() {
  DCHECK(IsMainThread());
  const bool active = IsAnyActive();
  if (active && !counted_active_) {
    ++g_active_observer_count;
    counted_active_ = true;
  } else if (!active && counted_active_) {
    --g_active_observer_count;
    counted_active_ = false;
    ClearCacheIfMatches(this);
  }
  if (!active) {
    delivery_scheduled_ = false;
  }
}

void TangentSelectorTokenObserver::StartSelector(
    ScriptState* script_state,
    v8::Local<v8::Function> callback) {
  StopSelector();
  if (!script_state || !script_state->ContextIsValid()) {
    return;
  }
  selector_stopped_ = false;
  selector_script_state_ = script_state;
  selector_callback_.Reset(script_state->GetIsolate(), callback);
  UpdateActiveRegistration();
  ScanExistingDocument();
}

void TangentSelectorTokenObserver::StopSelector() {
  selector_stopped_ = true;
  selector_script_state_.Clear();
  selector_callback_.Reset();
  pending_ids_.clear();
  pending_classes_.clear();
  seen_ids_.clear();
  seen_classes_.clear();
  seen_class_attrs_.clear();
  last_seen_id_ = g_null_atom;
  last_seen_class_attr_ = g_null_atom;
  scanned_elements_ = 0;
  seen_bytes_ = 0;
  UpdateActiveRegistration();
}

void TangentSelectorTokenObserver::StartIframe(
    ScriptState* script_state,
    v8::Local<v8::Function> callback) {
  StopIframe();
  if (!script_state || !script_state->ContextIsValid()) {
    return;
  }
  iframe_stopped_ = false;
  iframe_script_state_ = script_state;
  iframe_callback_.Reset(script_state->GetIsolate(), callback);
  UpdateActiveRegistration();
}

void TangentSelectorTokenObserver::StopIframe() {
  iframe_stopped_ = true;
  iframe_script_state_.Clear();
  iframe_callback_.Reset();
  pending_iframes_.clear();
  UpdateActiveRegistration();
}

void TangentSelectorTokenObserver::StopAll() {
  StopSelector();
  StopIframe();
}

void TangentSelectorTokenObserver::ScanExistingDocument() {
  Document* doc = GetSupplementable();
  if (!doc) {
    return;
  }
  for (Element& element : ElementTraversal::DescendantsOf(*doc)) {
    if (!IsSelectorActive()) {
      break;
    }
    CollectElement(element);
  }
}

void TangentSelectorTokenObserver::CollectElement(const Element& element) {
  if (ShouldIgnoreElement(element)) {
    return;
  }
  if (++scanned_elements_ > kMaxSurveyNodes) {
    StopSelector();
    return;
  }
  const AtomicString& id = element.GetIdAttribute();
  if (!id.empty()) {
    CollectIdValue(id);
  }
  if (element.HasClass() && IsSelectorActive()) {
    CollectElementClasses(element);
  }
}

void TangentSelectorTokenObserver::CollectElementClasses(
    const Element& element) {
  const AtomicString& class_attr = element.GetClassAttribute();
  if (!class_attr.empty()) {
    if (class_attr == last_seen_class_attr_) {
      return;
    }
    if (!seen_class_attrs_.insert(class_attr).is_new_entry) {
      last_seen_class_attr_ = class_attr;
      return;
    }
    seen_bytes_ += ApproxStringBytes(class_attr);
    last_seen_class_attr_ = class_attr;
    if (ExceedsCacheBudget()) {
      StopSelector();
      return;
    }
  }
  const SpaceSplitString& classes = element.ClassNames();
  const wtf_size_t count = classes.size();
  for (wtf_size_t i = 0; i < count; ++i) {
    EnqueueClass(classes[i]);
    if (!IsSelectorActive()) {
      return;
    }
  }
}

void TangentSelectorTokenObserver::CollectIdValue(const AtomicString& value) {
  if (value.empty() || value == last_seen_id_) {
    return;
  }
  const wtf_size_t len = value.length();
  if (value.Is8Bit()) {
    const auto first = value[0];
    const auto last = value[len - 1];
    if (first > ' ' && first < 0x7F && last > ' ' && last < 0x7F) {
      last_seen_id_ = value;
      EnqueueId(value);
      return;
    }
  }
  String trimmed = value.GetString().StripWhiteSpace();
  last_seen_id_ = value;
  if (trimmed.empty()) {
    return;
  }
  EnqueueId(AtomicString(trimmed));
}

void TangentSelectorTokenObserver::CollectClassChange(
    const Element& element,
    const AtomicString& value) {
  if (value.empty() || value == last_seen_class_attr_) {
    return;
  }
  if (!seen_class_attrs_.insert(value).is_new_entry) {
    last_seen_class_attr_ = value;
    return;
  }
  seen_bytes_ += ApproxStringBytes(value);
  last_seen_class_attr_ = value;
  if (ExceedsCacheBudget()) {
    StopSelector();
    return;
  }

  // Element::AttributeChanged parses element.ClassNames() right before calling
  // DidChangeClass; reuse it directly to avoid re-splitting. Fall back to
  // SpaceSplitString(value) for SVG animated className.baseVal mutations.
  if (element.HasClass() && element.GetClassAttribute() == value) {
    const SpaceSplitString& classes = element.ClassNames();
    const wtf_size_t count = classes.size();
    for (wtf_size_t i = 0; i < count; ++i) {
      EnqueueClass(classes[i]);
      if (!IsSelectorActive()) {
        return;
      }
    }
    return;
  }

  const SpaceSplitString classes(value);
  const wtf_size_t count = classes.size();
  for (wtf_size_t i = 0; i < count; ++i) {
    EnqueueClass(classes[i]);
    if (!IsSelectorActive()) {
      return;
    }
  }
}

void TangentSelectorTokenObserver::EnqueueId(const AtomicString& token) {
  if (token.empty() || pending_ids_.size() >= kMaxPendingTokensPerKind) {
    return;
  }
  if (!seen_ids_.insert(token).is_new_entry) {
    return;
  }
  seen_bytes_ += ApproxStringBytes(token);
  if (ExceedsCacheBudget()) {
    StopSelector();
    return;
  }
  pending_ids_.push_back(token);
  ScheduleDelivery();
}

void TangentSelectorTokenObserver::EnqueueClass(const AtomicString& token) {
  if (token.empty() || pending_classes_.size() >= kMaxPendingTokensPerKind) {
    return;
  }
  if (!seen_classes_.insert(token).is_new_entry) {
    return;
  }
  seen_bytes_ += ApproxStringBytes(token);
  if (ExceedsCacheBudget()) {
    StopSelector();
    return;
  }
  pending_classes_.push_back(token);
  ScheduleDelivery();
}

void TangentSelectorTokenObserver::EnqueueIframe(Element& element) {
  if (pending_iframes_.size() >= kMaxPendingIframes) {
    return;
  }
  pending_iframes_.push_back(&element);
  ScheduleDelivery();
}

bool TangentSelectorTokenObserver::ExceedsCacheBudget() const {
  return seen_bytes_ > kMaxSeenBytes ||
         seen_ids_.size() + seen_classes_.size() + seen_class_attrs_.size() >
             kMaxSeenEntries;
}

void TangentSelectorTokenObserver::ScheduleDelivery() {
  if (delivery_scheduled_ || !IsAnyActive()) {
    return;
  }
  Document* doc = GetSupplementable();
  if (!doc) {
    return;
  }
  delivery_scheduled_ = true;
  doc->GetTaskRunner(TaskType::kInternalDefault)
      ->PostTask(FROM_HERE,
                 BindOnce(&TangentSelectorTokenObserver::Deliver,
                          WrapWeakPersistent(this)));
}

void TangentSelectorTokenObserver::Deliver() {
  delivery_scheduled_ = false;
  if (!IsAnyActive()) {
    return;
  }

  if (IsSelectorActive() &&
      (!pending_ids_.empty() || !pending_classes_.empty())) {
    if (!selector_script_state_->ContextIsValid()) {
      StopSelector();
    } else {
      ScriptState::Scope scope(selector_script_state_);
      v8::Isolate* isolate = selector_script_state_->GetIsolate();
      v8::Local<v8::Context> context = selector_script_state_->GetContext();
      v8::Local<v8::Function> fn = selector_callback_.Get(isolate);
      if (fn.IsEmpty()) {
        StopSelector();
      } else {
        const size_t id_count =
            std::min<size_t>(pending_ids_.size(), kMaxDeliverBatchPerKind);
        const size_t class_count =
            std::min<size_t>(pending_classes_.size(), kMaxDeliverBatchPerKind);

        v8::Local<v8::Array> ids =
            v8::Array::New(isolate, static_cast<int>(id_count));
        for (size_t i = 0; i < id_count; ++i) {
          AtomicString token = pending_ids_.TakeFirst();
          std::ignore = ids->CreateDataProperty(
              context, static_cast<uint32_t>(i), V8String(isolate, token));
        }

        v8::Local<v8::Array> classes =
            v8::Array::New(isolate, static_cast<int>(class_count));
        for (size_t i = 0; i < class_count; ++i) {
          AtomicString token = pending_classes_.TakeFirst();
          std::ignore = classes->CreateDataProperty(
              context, static_cast<uint32_t>(i), V8String(isolate, token));
        }

        v8::TryCatch try_catch(isolate);
        v8::MicrotasksScope microtasks(context,
                                       v8::MicrotasksScope::kRunMicrotasks);
        v8::Local<v8::Value> argv[2] = {ids, classes};
        v8::Local<v8::Value> result;
        if (!fn->Call(context, v8::Undefined(isolate), 2, argv)
                 .ToLocal(&result) ||
            try_catch.HasCaught() ||
            (result->IsBoolean() && !result.As<v8::Boolean>()->Value())) {
          StopSelector();
        }
      }
    }
  }

  if (IsIframeActive() && !pending_iframes_.empty()) {
    if (!iframe_script_state_->ContextIsValid()) {
      StopIframe();
    } else {
      ScriptState::Scope scope(iframe_script_state_);
      v8::Isolate* isolate = iframe_script_state_->GetIsolate();
      v8::Local<v8::Context> context = iframe_script_state_->GetContext();
      v8::Local<v8::Function> fn = iframe_callback_.Get(isolate);
      if (fn.IsEmpty()) {
        StopIframe();
      } else {
        const size_t batch =
            std::min<size_t>(pending_iframes_.size(), kMaxDeliverBatchPerKind);
        v8::Local<v8::Array> iframes = v8::Array::New(isolate);
        uint32_t out_index = 0;
        for (size_t i = 0; i < batch; ++i) {
          Element* iframe = pending_iframes_.TakeFirst();
          if (!iframe || !iframe->isConnected()) {
            continue;
          }
          v8::Local<v8::Value> v8_el =
              ToV8Traits<Element>::ToV8(iframe_script_state_, iframe);
          std::ignore = iframes->CreateDataProperty(context, out_index++, v8_el);
        }
        if (out_index > 0) {
          v8::TryCatch try_catch(isolate);
          v8::MicrotasksScope microtasks(context,
                                         v8::MicrotasksScope::kRunMicrotasks);
          v8::Local<v8::Value> argv[1] = {iframes};
          v8::Local<v8::Value> result;
          if (!fn->Call(context, v8::Undefined(isolate), 1, argv)
                   .ToLocal(&result) ||
              try_catch.HasCaught() ||
              (result->IsBoolean() && !result.As<v8::Boolean>()->Value())) {
            StopIframe();
          }
        }
      }
    }
  }

  const bool has_more_selectors =
      IsSelectorActive() && (!pending_ids_.empty() || !pending_classes_.empty());
  const bool has_more_iframes =
      IsIframeActive() && !pending_iframes_.empty();
  if (has_more_selectors || has_more_iframes) {
    ScheduleDelivery();
  }
}

}  // namespace blink
