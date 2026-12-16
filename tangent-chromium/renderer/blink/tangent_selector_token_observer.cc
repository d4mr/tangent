// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/renderer/blink/tangent_selector_token_observer.h"

#include <algorithm>

#include "third_party/blink/public/platform/task_type.h"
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
constexpr char kObserveBindingName[] = "__tangentObserveSelectorTokens";

// Hard memory and per-batch delivery caps so infinite-DOM pages stay bounded.
constexpr size_t kMaxSeenBytes = 4 * 1024 * 1024;
constexpr size_t kMaxSeenEntries = 65536;
constexpr size_t kMaxPendingTokensPerKind = 16384;
constexpr size_t kMaxDeliverBatchPerKind = 2048;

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
  v8::Local<v8::Function> fn;
  if (!v8::Function::New(context, &TangentSelectorTokenObserver::ObserveCallback)
           .ToLocal(&fn)) {
    return;
  }

  v8::Local<v8::Object> global = context->Global();
  v8::PropertyAttribute attrs = static_cast<v8::PropertyAttribute>(
      v8::ReadOnly | v8::DontEnum | v8::DontDelete);
  std::ignore = global->DefineOwnProperty(
      context, V8AtomicString(isolate, kObserveBindingName), fn, attrs);
}

// static
TangentSelectorTokenObserver* TangentSelectorTokenObserver::ActiveFor(
    Element& element) {
  if (!element.isConnected()) {
    return nullptr;
  }
  Document& doc = element.GetDocument();
  auto* observer = Supplement<Document>::From<TangentSelectorTokenObserver>(doc);
  if (!observer || !observer->IsActive()) {
    return nullptr;
  }
  return observer;
}

// static
void TangentSelectorTokenObserver::DidInsertElement(Element& element) {
  auto* observer = ActiveFor(element);
  if (!observer) {
    return;
  }
  observer->CollectElement(element);
}

// static
void TangentSelectorTokenObserver::DidChangeId(Element& element,
                                               const AtomicString& new_value) {
  auto* observer = ActiveFor(element);
  if (!observer || ShouldIgnoreElement(element)) {
    return;
  }
  observer->CollectIdValue(new_value);
}

// static
void TangentSelectorTokenObserver::DidChangeClass(
    Element& element,
    const AtomicString& new_value) {
  auto* observer = ActiveFor(element);
  if (!observer || ShouldIgnoreElement(element)) {
    return;
  }
  observer->CollectClassValue(new_value);
}

// static
void TangentSelectorTokenObserver::ObserveCallback(
    const v8::FunctionCallbackInfo<v8::Value>& info) {
  v8::Isolate* isolate = info.GetIsolate();
  v8::Local<v8::Context> context = isolate->GetCurrentContext();
  ScriptState* script_state = ScriptState::From(isolate, context);
  if (!script_state || !script_state->World().IsIsolatedWorld()) {
    return;
  }
  ExecutionContext* execution_context = ExecutionContext::From(script_state);
  auto* window = DynamicTo<LocalDOMWindow>(execution_context);
  if (!window) {
    return;
  }
  Document* document = window->document();
  if (!document) {
    return;
  }

  auto* observer =
      Supplement<Document>::From<TangentSelectorTokenObserver>(*document);
  if (info.Length() < 1 || !info[0]->IsFunction()) {
    if (observer) {
      observer->Stop();
    }
    return;
  }

  if (!observer) {
    observer = MakeGarbageCollected<TangentSelectorTokenObserver>(*document);
    ProvideTo(*document, observer);
  }
  observer->Start(script_state, info[0].As<v8::Function>());
}

TangentSelectorTokenObserver::TangentSelectorTokenObserver(Document& document)
    : Supplement<Document>(document),
      ExecutionContextLifecycleObserver(document.GetExecutionContext()) {}

TangentSelectorTokenObserver::~TangentSelectorTokenObserver() = default;

void TangentSelectorTokenObserver::Trace(Visitor* visitor) const {
  visitor->Trace(script_state_);
  visitor->Trace(callback_);
  Supplement<Document>::Trace(visitor);
  ExecutionContextLifecycleObserver::Trace(visitor);
}

void TangentSelectorTokenObserver::ContextDestroyed() {
  Stop();
}

void TangentSelectorTokenObserver::Start(ScriptState* script_state,
                                         v8::Local<v8::Function> callback) {
  Stop();
  if (!script_state || !script_state->ContextIsValid()) {
    return;
  }
  stopped_ = false;
  script_state_ = script_state;
  callback_.Reset(script_state->GetIsolate(), callback);
  ScanExistingDocument();
}

void TangentSelectorTokenObserver::Stop() {
  stopped_ = true;
  delivery_scheduled_ = false;
  script_state_.Clear();
  callback_.Reset();
  pending_ids_.clear();
  pending_classes_.clear();
  seen_ids_.clear();
  seen_classes_.clear();
  seen_class_attrs_.clear();
  seen_bytes_ = 0;
}

void TangentSelectorTokenObserver::ScanExistingDocument() {
  Document* doc = GetSupplementable();
  if (!doc) {
    return;
  }
  for (Element& element : ElementTraversal::DescendantsOf(*doc)) {
    CollectElement(element);
  }
}

void TangentSelectorTokenObserver::CollectElement(const Element& element) {
  if (ShouldIgnoreElement(element)) {
    return;
  }
  const AtomicString& id = element.GetIdAttribute();
  if (!id.empty()) {
    CollectIdValue(id);
  }
  if (element.HasClass()) {
    const SpaceSplitString& classes = element.ClassNames();
    const wtf_size_t count = classes.size();
    for (wtf_size_t i = 0; i < count; ++i) {
      EnqueueClass(classes[i]);
    }
  }
}

void TangentSelectorTokenObserver::CollectIdValue(const AtomicString& value) {
  if (value.empty()) {
    return;
  }
  String trimmed = value.GetString().StripWhiteSpace();
  if (trimmed.empty()) {
    return;
  }
  EnqueueId(AtomicString(trimmed));
}

void TangentSelectorTokenObserver::CollectClassValue(
    const AtomicString& value) {
  if (value.empty()) {
    return;
  }
  EnforceCacheBudget();
  if (!seen_class_attrs_.insert(value).is_new_entry) {
    return;
  }
  seen_bytes_ += ApproxStringBytes(value);

  const SpaceSplitString classes(value);
  const wtf_size_t count = classes.size();
  for (wtf_size_t i = 0; i < count; ++i) {
    EnqueueClass(classes[i]);
  }
}

void TangentSelectorTokenObserver::EnqueueId(const AtomicString& token) {
  if (token.empty() || pending_ids_.size() >= kMaxPendingTokensPerKind) {
    return;
  }
  EnforceCacheBudget();
  if (!seen_ids_.insert(token).is_new_entry) {
    return;
  }
  seen_bytes_ += ApproxStringBytes(token);
  pending_ids_.push_back(token);
  ScheduleDelivery();
}

void TangentSelectorTokenObserver::EnqueueClass(const AtomicString& token) {
  if (token.empty() || pending_classes_.size() >= kMaxPendingTokensPerKind) {
    return;
  }
  EnforceCacheBudget();
  if (!seen_classes_.insert(token).is_new_entry) {
    return;
  }
  seen_bytes_ += ApproxStringBytes(token);
  pending_classes_.push_back(token);
  ScheduleDelivery();
}

void TangentSelectorTokenObserver::EnforceCacheBudget() {
  if (seen_bytes_ <= kMaxSeenBytes &&
      seen_ids_.size() + seen_classes_.size() + seen_class_attrs_.size() <=
          kMaxSeenEntries) {
    return;
  }
  seen_ids_.clear();
  seen_classes_.clear();
  seen_class_attrs_.clear();
  seen_bytes_ = 0;
}

void TangentSelectorTokenObserver::ScheduleDelivery() {
  if (delivery_scheduled_ || !IsActive()) {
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
  if (!IsActive()) {
    return;
  }
  if (pending_ids_.empty() && pending_classes_.empty()) {
    return;
  }
  if (!script_state_->ContextIsValid()) {
    Stop();
    return;
  }

  ScriptState::Scope scope(script_state_);
  v8::Isolate* isolate = script_state_->GetIsolate();
  v8::Local<v8::Context> context = script_state_->GetContext();
  v8::Local<v8::Function> fn = callback_.Get(isolate);
  if (fn.IsEmpty()) {
    Stop();
    return;
  }

  const size_t id_count =
      std::min<size_t>(pending_ids_.size(), kMaxDeliverBatchPerKind);
  const size_t class_count =
      std::min<size_t>(pending_classes_.size(), kMaxDeliverBatchPerKind);

  v8::Local<v8::Array> ids = v8::Array::New(isolate, static_cast<int>(id_count));
  for (size_t i = 0; i < id_count; ++i) {
    AtomicString token = pending_ids_.TakeFirst();
    std::ignore =
        ids->CreateDataProperty(context, static_cast<uint32_t>(i),
                                V8String(isolate, token));
  }

  v8::Local<v8::Array> classes =
      v8::Array::New(isolate, static_cast<int>(class_count));
  for (size_t i = 0; i < class_count; ++i) {
    AtomicString token = pending_classes_.TakeFirst();
    std::ignore =
        classes->CreateDataProperty(context, static_cast<uint32_t>(i),
                                    V8String(isolate, token));
  }

  v8::TryCatch try_catch(isolate);
  v8::MicrotasksScope microtasks(context,
                                 v8::MicrotasksScope::kRunMicrotasks);
  v8::Local<v8::Value> argv[2] = {ids, classes};
  v8::Local<v8::Value> result;
  if (!fn->Call(context, v8::Undefined(isolate), 2, argv).ToLocal(&result) ||
      try_catch.HasCaught() ||
      (result->IsBoolean() && !result.As<v8::Boolean>()->Value())) {
    Stop();
    return;
  }

  if (IsActive() && (!pending_ids_.empty() || !pending_classes_.empty())) {
    ScheduleDelivery();
  }
}

}  // namespace blink
