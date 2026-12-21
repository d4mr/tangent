// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_RENDERER_BLINK_TANGENT_SELECTOR_TOKEN_OBSERVER_H_
#define TANGENT_RENDERER_BLINK_TANGENT_SELECTOR_TOKEN_OBSERVER_H_

#include <cstddef>

#include "third_party/blink/renderer/core/core_export.h"
#include "third_party/blink/renderer/core/execution_context/execution_context_lifecycle_observer.h"
#include "third_party/blink/renderer/platform/bindings/trace_wrapper_v8_reference.h"
#include "third_party/blink/renderer/platform/heap/collection_support/heap_deque.h"
#include "third_party/blink/renderer/platform/heap/garbage_collected.h"
#include "third_party/blink/renderer/platform/heap/member.h"
#include "third_party/blink/renderer/platform/supplementable.h"
#include "third_party/blink/renderer/platform/wtf/deque.h"
#include "third_party/blink/renderer/platform/wtf/hash_set.h"
#include "third_party/blink/renderer/platform/wtf/text/atomic_string.h"
#include "third_party/blink/renderer/platform/wtf/text/atomic_string_hash.h"
#include "v8/include/v8-forward.h"

namespace blink {

class Document;
class Element;
class ScriptState;
class SecurityOrigin;

// Native Blink DOM selector-token and iframe-insertion observer exposed
// exclusively to Tangent's bundled uBlock Origin isolated world. Tracks newly
// inserted elements, id/class mutations, and inserted iframes directly inside
// Blink so uBO's cosmetic surveyor and iframe collapser avoid expensive
// JavaScript MutationObserver / querySelectorAll walks on unrelated DOM churn.
class CORE_EXPORT TangentSelectorTokenObserver final
    : public GarbageCollected<TangentSelectorTokenObserver>,
      public Supplement<Document>,
      public ExecutionContextLifecycleObserver {
 public:
  static const char kSupplementName[];

  // Installs window.__tangentObserveSelectorTokens and
  // window.__tangentObserveInsertedIframes in `script_state` if and only if
  // `origin` matches Tangent's bundled uBlock Origin extension origin.
  static void InstallIfAllowed(ScriptState* script_state,
                               const SecurityOrigin* origin);

  static void DidInsertElement(Element& element);
  static void DidChangeId(Element& element, const AtomicString& new_value);
  static void DidChangeClass(Element& element, const AtomicString& new_value);

  explicit TangentSelectorTokenObserver(Document& document);
  ~TangentSelectorTokenObserver() override;

  void Trace(Visitor* visitor) const override;
  void ContextDestroyed() override;

 private:
  static TangentSelectorTokenObserver* ActiveFor(Element& element);
  static void ObserveSelectorCallback(
      const v8::FunctionCallbackInfo<v8::Value>& info);
  static void ObserveIframeCallback(
      const v8::FunctionCallbackInfo<v8::Value>& info);

  bool IsSelectorActive() const {
    return selector_script_state_ && !selector_callback_.IsEmpty() &&
           !selector_stopped_;
  }
  bool IsIframeActive() const {
    return iframe_script_state_ && !iframe_callback_.IsEmpty() &&
           !iframe_stopped_;
  }
  bool IsAnyActive() const { return IsSelectorActive() || IsIframeActive(); }

  void UpdateActiveRegistration();
  void StartSelector(ScriptState* script_state,
                     v8::Local<v8::Function> callback);
  void StopSelector();
  void StartIframe(ScriptState* script_state,
                   v8::Local<v8::Function> callback);
  void StopIframe();
  void StopAll();
  void ScanExistingDocument();
  void CollectElement(const Element& element);
  void CollectElementClasses(const Element& element);
  void CollectIdValue(const AtomicString& value);
  void CollectClassChange(const Element& element, const AtomicString& value);
  void EnqueueId(const AtomicString& token);
  void EnqueueClass(const AtomicString& token);
  void EnqueueIframe(Element& element);
  bool ExceedsCacheBudget() const;
  void ScheduleDelivery();
  void Deliver();

  Member<ScriptState> selector_script_state_;
  TraceWrapperV8Reference<v8::Function> selector_callback_;
  Member<ScriptState> iframe_script_state_;
  TraceWrapperV8Reference<v8::Function> iframe_callback_;
  HashSet<AtomicString> seen_ids_;
  HashSet<AtomicString> seen_classes_;
  HashSet<AtomicString> seen_class_attrs_;
  AtomicString last_seen_id_;
  AtomicString last_seen_class_attr_;
  Deque<AtomicString> pending_ids_;
  Deque<AtomicString> pending_classes_;
  HeapDeque<Member<Element>> pending_iframes_;
  size_t scanned_elements_ = 0;
  size_t seen_bytes_ = 0;
  bool delivery_scheduled_ = false;
  bool selector_stopped_ = true;
  bool iframe_stopped_ = true;
  bool counted_active_ = false;
};

}  // namespace blink

#endif  // TANGENT_RENDERER_BLINK_TANGENT_SELECTOR_TOKEN_OBSERVER_H_
