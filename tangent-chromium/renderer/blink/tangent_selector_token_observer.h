// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_RENDERER_BLINK_TANGENT_SELECTOR_TOKEN_OBSERVER_H_
#define TANGENT_RENDERER_BLINK_TANGENT_SELECTOR_TOKEN_OBSERVER_H_

#include <cstddef>

#include "third_party/blink/renderer/core/core_export.h"
#include "third_party/blink/renderer/core/execution_context/execution_context_lifecycle_observer.h"
#include "third_party/blink/renderer/platform/bindings/trace_wrapper_v8_reference.h"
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

// Native Blink DOM selector-token observer exposed exclusively to Tangent's
// bundled uBlock Origin isolated world. Tracks newly inserted elements and
// id/class mutations directly inside Blink so uBO's cosmetic surveyor can
// avoid expensive JavaScript MutationObserver / querySelectorAll walks.
class CORE_EXPORT TangentSelectorTokenObserver final
    : public GarbageCollected<TangentSelectorTokenObserver>,
      public Supplement<Document>,
      public ExecutionContextLifecycleObserver {
 public:
  static const char kSupplementName[];

  // Installs window.__tangentObserveSelectorTokens in `script_state` if and
  // only if `origin` matches Tangent's bundled uBlock Origin extension origin.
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
  static void ObserveCallback(const v8::FunctionCallbackInfo<v8::Value>& info);

  bool IsActive() const {
    return script_state_ && !callback_.IsEmpty() && !stopped_;
  }

  void Start(ScriptState* script_state, v8::Local<v8::Function> callback);
  void Stop();
  void ScanExistingDocument();
  void CollectElement(const Element& element);
  void CollectIdValue(const AtomicString& value);
  void CollectClassValue(const AtomicString& value);
  void EnqueueId(const AtomicString& token);
  void EnqueueClass(const AtomicString& token);
  void EnforceCacheBudget();
  void ScheduleDelivery();
  void Deliver();

  Member<ScriptState> script_state_;
  TraceWrapperV8Reference<v8::Function> callback_;
  HashSet<AtomicString> seen_ids_;
  HashSet<AtomicString> seen_classes_;
  HashSet<AtomicString> seen_class_attrs_;
  Deque<AtomicString> pending_ids_;
  Deque<AtomicString> pending_classes_;
  size_t seen_bytes_ = 0;
  bool delivery_scheduled_ = false;
  bool stopped_ = false;
};

}  // namespace blink

#endif  // TANGENT_RENDERER_BLINK_TANGENT_SELECTOR_TOKEN_OBSERVER_H_
