//! Credential scrubbing for everything the endpoint sends a client.
//!
//! Three layers, applied in order:
//!
//! 1. **Event classes.** Every event of the pinned protocol is named here.
//!    An event the table does not name is dropped.
//! 2. **Field allowlists.** An event or command result that can carry a
//!    credential is rebuilt from an allowlist of its fields. A field the
//!    policy does not name is dropped, so a field a Chromium roll adds never
//!    leaks before someone classifies it. Header maps keep every header but
//!    replace credential-class values with `[credential]`.
//! 3. **Exact values.** Values scrubbed in step 2 are remembered and
//!    replaced wherever they reappear in any later event string (a cookie
//!    echoed in a URL, a bearer token in a WebSocket frame).
//!
//! Tests derive coverage from the protocol itself: every field a policy
//! keeps is proved, by type, to reach nothing credential-shaped, and a canary
//! planted in every credential-shaped field of every policy must not survive.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::OnceLock;

use serde_json::{Map, Value};

pub const REDACTED: &str = "[credential]";

/// Values shorter than this are not remembered: short strings collide with
/// ordinary page text, and they are not the bearer secrets this layer is for.
pub const MIN_REMEMBERED_LEN: usize = 8;

/// The remembered set is bounded. The oldest value is forgotten
/// first; header-level scrubbing (layer 2) is unaffected by the cap.
pub const MAX_REMEMBERED: usize = 512;

#[derive(Clone, Copy, Debug)]
pub enum Field {
    /// Proved by `kept_fields_reach_no_credential_shape` to carry nothing
    /// credential-shaped.
    Keep,
    /// Reaches a credential-shaped name, but was read and judged safe.
    Reviewed(&'static str),
    Drop,
    /// A `Network.Headers` map: `{name: value}`.
    Headers,
    /// An array of `{name, value}` header entries.
    HeaderEntries,
    /// An object, or an array of them, with its own policy in [`TYPES`].
    Typed(&'static str),
}

pub type Fields = &'static [(&'static str, Field)];

#[derive(Clone, Copy, Debug)]
pub enum EventClass {
    /// Carries nothing credential-shaped (proved by the coverage test).
    Pass,
    Reviewed(&'static str),
    /// Never forwarded. The reason is for readers of this table.
    Drop(&'static str),
    Policy(Fields),
}

use EventClass::{Drop as D, Pass, Policy, Reviewed as Rev};
use Field::{Drop as X, HeaderEntries, Headers, Keep as K, Reviewed as R, Typed};

const CUSTOM_PREVIEW: &str =
    "customPreview.header is the page's own formatter JSON: script-visible, not a credential";
const REFUSED_DOMAIN: &str = "its domain's commands are refused, so the event is never expected";
const VIRTUAL_WEBAUTHN: &str = "virtual authenticator credentials are created by the client itself";

macro_rules! events {
    ($( $domain:literal => $class:expr => [ $($ev:ident),* $(,)? ] ; )*) => {
        &[ $( $( (concat!($domain, ".", stringify!($ev)), $class), )* )* ]
    };
}

const RESPONSE: Fields = &[
    ("url", K),
    ("status", K),
    ("statusText", K),
    ("headers", Headers),
    ("headersText", X),
    ("mimeType", K),
    ("charset", K),
    ("requestHeaders", Headers),
    ("requestHeadersText", X),
    ("connectionReused", K),
    ("connectionId", K),
    ("remoteIPAddress", K),
    ("remotePort", K),
    ("fromDiskCache", K),
    ("fromServiceWorker", K),
    ("fromPrefetchCache", K),
    ("fromEarlyHints", K),
    ("serviceWorkerRouterInfo", K),
    ("encodedDataLength", K),
    (
        "timing",
        R("ResourceTiming's *HeadersStart/End are timestamps"),
    ),
    ("serviceWorkerResponseSource", K),
    ("responseTime", K),
    ("cacheStorageCacheName", K),
    ("protocol", K),
    ("alternateProtocolUsage", K),
    ("securityState", K),
    ("securityDetails", K),
];

/// Object types with their own allowlist, referenced by [`Field::Typed`].
pub static TYPES: &[(&str, Fields)] = &[
    (
        "Network.Request",
        &[
            ("url", K),
            ("urlFragment", K),
            ("method", K),
            ("headers", Headers),
            ("postData", K),
            ("hasPostData", K),
            ("postDataEntries", K),
            ("mixedContentType", K),
            ("initialPriority", K),
            ("referrerPolicy", K),
            ("isLinkPreload", K),
            (
                "trustTokenParams",
                R("an operation type, refresh policy and issuer origins; no token"),
            ),
            ("isSameSite", K),
            ("isAdRelated", K),
            ("adProvenance", K),
        ],
    ),
    ("Network.Response", RESPONSE),
    ("Network.WebSocketRequest", &[("headers", Headers)]),
    (
        "Network.WebSocketResponse",
        &[
            ("status", K),
            ("statusText", K),
            ("headers", Headers),
            ("headersText", X),
            ("requestHeaders", Headers),
            ("requestHeadersText", X),
        ],
    ),
    (
        "Network.SignedExchangeInfo",
        &[
            ("outerResponse", Typed("Network.Response")),
            ("hasExtraInfo", K),
            ("header", Typed("Network.SignedExchangeHeader")),
            ("securityDetails", K),
            ("errors", K),
        ],
    ),
    (
        "Network.SignedExchangeHeader",
        &[
            ("requestUrl", K),
            ("responseCode", K),
            ("responseHeaders", Headers),
            ("signatures", K),
            (
                "headerIntegrity",
                R("a digest of the exchange's headers, not their values"),
            ),
        ],
    ),
    (
        "Network.LoadNetworkResourcePageResult",
        &[
            ("success", K),
            ("netError", K),
            ("netErrorName", K),
            ("httpStatusCode", K),
            ("stream", K),
            ("headers", Headers),
        ],
    ),
    (
        "CacheStorage.DataEntry",
        &[
            ("requestURL", K),
            ("requestMethod", K),
            ("requestHeaders", HeaderEntries),
            ("responseTime", K),
            ("responseStatus", K),
            ("responseStatusText", K),
            ("responseType", K),
            ("responseHeaders", HeaderEntries),
        ],
    ),
    (
        "Audits.InspectorIssue",
        &[
            ("code", K),
            ("details", Typed("Audits.InspectorIssueDetails")),
            ("issueId", K),
        ],
    ),
    (
        "Audits.InspectorIssueDetails",
        &[
            ("cookieIssueDetails", Typed("Audits.CookieIssueDetails")),
            ("mixedContentIssueDetails", K),
            ("blockedByResponseIssueDetails", K),
            ("heavyAdIssueDetails", K),
            ("contentSecurityPolicyIssueDetails", K),
            ("sharedArrayBufferIssueDetails", K),
            ("corsIssueDetails", K),
            ("quirksModeIssueDetails", K),
            ("partitioningBlobURLIssueDetails", K),
            ("navigatorUserAgentIssueDetails", K),
            ("genericIssueDetails", K),
            ("deprecationIssueDetails", K),
            ("clientHintIssueDetails", K),
            ("federatedAuthRequestIssueDetails", K),
            ("bounceTrackingIssueDetails", K),
            (
                "cookieDeprecationMetadataIssueDetails",
                R("allowed sites, opt-out percentage and an operation; no cookie value"),
            ),
            ("stylesheetLoadingIssueDetails", K),
            ("propertyRuleIssueDetails", K),
            ("federatedAuthUserInfoRequestIssueDetails", K),
            ("sharedDictionaryIssueDetails", K),
            ("elementAccessibilityIssueDetails", K),
            ("sriMessageSignatureIssueDetails", K),
            ("unencodedDigestIssueDetails", K),
            ("connectionAllowlistIssueDetails", K),
            ("userReidentificationIssueDetails", K),
            ("permissionElementIssueDetails", K),
            ("performanceIssueDetails", K),
            ("selectivePermissionsInterventionIssueDetails", K),
            ("emailVerificationRequestIssueDetails", K),
            ("lazyLoadImageIssueDetails", K),
            ("webInstallIssueDetails", K),
            ("viewportFitCoverMissingSafeAreaInsetTopIssueDetails", K),
        ],
    ),
    (
        "Audits.CookieIssueDetails",
        &[
            (
                "cookie",
                R("AffectedCookie is a name, path and domain; no value"),
            ),
            ("rawCookieLine", X),
            ("cookieWarningReasons", R("an enum of warning reasons")),
            ("cookieExclusionReasons", R("an enum of exclusion reasons")),
            ("operation", R("an enum: SetCookie or ReadCookie")),
            ("siteForCookies", R("a site URL")),
            ("cookieUrl", R("the request URL the cookie was for")),
            ("request", K),
            (
                "insight",
                R("an insight type enum and the public table URL it cites"),
            ),
        ],
    ),
    (
        "Preload.PrerenderMismatchedHeaders",
        &[
            ("headerName", R("a header name, not its value")),
            ("initialValue", X),
            ("activationValue", X),
        ],
    ),
];

/// Command results that can carry a credential. Every other `Page`-class
/// result passes whole (the coverage test proves which those are).
pub static RESULTS: &[(&str, EventClass)] = &[
    (
        "Network.loadNetworkResource",
        Policy(&[("resource", Typed("Network.LoadNetworkResourcePageResult"))]),
    ),
    (
        "CacheStorage.requestEntries",
        Policy(&[
            ("cacheDataEntries", Typed("CacheStorage.DataEntry")),
            ("returnCount", K),
        ]),
    ),
    (
        "Page.getOriginTrials",
        Rev("origin trial tokens are public: the site ships them in its HTML"),
    ),
    (
        "Storage.getTrustTokens",
        Rev("issuer origins and token counts; no token"),
    ),
    ("Storage.clearTrustTokens", Rev("a boolean")),
    ("WebAuthn.getCredential", Rev(VIRTUAL_WEBAUTHN)),
    ("WebAuthn.getCredentials", Rev(VIRTUAL_WEBAUTHN)),
    ("Animation.resolveAnimation", Rev(CUSTOM_PREVIEW)),
    ("DOM.resolveNode", Rev(CUSTOM_PREVIEW)),
    ("DOMDebugger.getEventListeners", Rev(CUSTOM_PREVIEW)),
    ("DOMSnapshot.getSnapshot", Rev(CUSTOM_PREVIEW)),
    ("Debugger.evaluateOnCallFrame", Rev(CUSTOM_PREVIEW)),
    ("Debugger.getScopeChain", Rev(CUSTOM_PREVIEW)),
    ("Debugger.restartFrame", Rev(CUSTOM_PREVIEW)),
    ("Debugger.setScriptSource", Rev(CUSTOM_PREVIEW)),
    ("HeapProfiler.getObjectByHeapObjectId", Rev(CUSTOM_PREVIEW)),
    ("IndexedDB.requestData", Rev(CUSTOM_PREVIEW)),
    ("Runtime.awaitPromise", Rev(CUSTOM_PREVIEW)),
    ("Runtime.callFunctionOn", Rev(CUSTOM_PREVIEW)),
    ("Runtime.compileScript", Rev(CUSTOM_PREVIEW)),
    ("Runtime.evaluate", Rev(CUSTOM_PREVIEW)),
    ("Runtime.getExceptionDetails", Rev(CUSTOM_PREVIEW)),
    ("Runtime.getProperties", Rev(CUSTOM_PREVIEW)),
    ("Runtime.queryObjects", Rev(CUSTOM_PREVIEW)),
    ("Runtime.runScript", Rev(CUSTOM_PREVIEW)),
];

/// Every event of the pinned protocol, by name.
#[rustfmt::skip]
pub static EVENTS: &[(&str, EventClass)] = events! {
    "Accessibility" => Pass => [loadComplete, nodesUpdated];
    "Animation" => Pass => [animationCanceled, animationCreated, animationStarted, animationUpdated];
    "Audits" => Policy(&[("issue", Typed("Audits.InspectorIssue"))]) => [issueAdded];
    "Autofill" => Pass => [addressFormFilled];
    "BackgroundService" => Pass => [backgroundServiceEventReceived, recordingStateChanged];
    "BluetoothEmulation" => Pass => [characteristicOperationReceived, descriptorOperationReceived,
        gattOperationReceived];
    "Browser" => D(REFUSED_DOMAIN) => [downloadProgress, downloadWillBegin];
    "CSS" => Pass => [computedStyleUpdated, fontsUpdated, mediaQueryResultChanged, styleSheetChanged,
        styleSheetRemoved];
    "CSS" => Rev("CSSStyleSheetHeader describes a stylesheet, not an HTTP header") => [styleSheetAdded];
    "Cast" => D(REFUSED_DOMAIN) => [issueUpdated, sinksUpdated];
    "Console" => Pass => [messageAdded];
    "DOM" => Pass => [adRelatedStateUpdated, adoptedStyleSheetsModified,
        affectedByStartingStylesFlagUpdated, attributeModified, attributeRemoved,
        characterDataModified, childNodeCountUpdated, childNodeInserted, childNodeRemoved,
        distributedNodesUpdated, documentUpdated, inlineStyleInvalidated, pseudoElementAdded,
        pseudoElementRemoved, scrollableFlagUpdated, setChildNodes, shadowRootPopped,
        shadowRootPushed, topLayerElementsUpdated];
    "DOMStorage" => Pass => [domStorageItemAdded, domStorageItemRemoved, domStorageItemUpdated,
        domStorageItemsCleared];
    "Debugger" => Pass => [breakpointResolved, resumed, scriptFailedToParse, scriptParsed];
    "Debugger" => Rev(CUSTOM_PREVIEW) => [paused];
    "DeviceAccess" => Pass => [deviceRequestPrompted];
    "Emulation" => Pass => [screenOrientationLockChanged, virtualTimeBudgetExpired];
    "FedCm" => Pass => [dialogClosed, dialogShown];
    "Fetch" => D(REFUSED_DOMAIN) => [authRequired, requestPaused];
    "HeapProfiler" => Pass => [addHeapSnapshotChunk, heapStatsUpdate, lastSeenObjectId,
        reportHeapSnapshotProgress, resetProfiles];
    "Input" => Pass => [dragIntercepted];
    "Inspector" => Pass => [detached, targetCrashed, targetReloadedAfterCrash, workerScriptLoaded];
    "LayerTree" => Pass => [layerPainted, layerTreeDidChange];
    "Log" => Rev(CUSTOM_PREVIEW) => [entryAdded];
    "Media" => Pass => [playerCreated, playerErrorsRaised, playerEventsAdded, playerMessagesLogged,
        playerPropertiesChanged];
    "Network" => Pass => [dataReceived, directTCPSocketAborted, directTCPSocketChunkReceived,
        directTCPSocketChunkSent, directTCPSocketClosed, directTCPSocketCreated,
        directTCPSocketOpened, directUDPSocketAborted, directUDPSocketChunkReceived,
        directUDPSocketChunkSent, directUDPSocketClosed, directUDPSocketCreated,
        directUDPSocketJoinedMulticastGroup, directUDPSocketLeftMulticastGroup,
        directUDPSocketOpened, eventSourceMessageReceived, loadingFailed, loadingFinished,
        policyUpdated, reportingApiEndpointsChangedForOrigin, reportingApiReportAdded,
        reportingApiReportUpdated, requestServedFromCache, resourceChangedPriority,
        webSocketClosed, webSocketCreated, webSocketFrameError, webSocketFrameReceived,
        webSocketFrameSent, webTransportClosed, webTransportConnectionEstablished,
        webTransportCreated];
    "Network" => D("device-bound sessions are credentials; enabling them is refused") =>
        [deviceBoundSessionEventOccurred, deviceBoundSessionsAdded];
    "Network" => Rev("a status, an operation type, origins and a count; no token") =>
        [trustTokenOperationDone];
    "Network" => Policy(&[
        ("requestId", K), ("loaderId", K), ("documentURL", K),
        ("request", Typed("Network.Request")), ("timestamp", K), ("wallTime", K),
        ("initiator", K), ("redirectHasExtraInfo", K),
        ("redirectResponse", Typed("Network.Response")), ("type", K), ("frameId", K),
        ("hasUserGesture", K), ("renderBlockingBehavior", K),
    ]) => [requestWillBeSent];
    "Network" => Policy(&[
        ("requestId", K), ("associatedCookies", X), ("headers", Headers), ("connectTiming", K),
        ("deviceBoundSessionUsages", X), ("clientSecurityState", K),
        ("siteHasCookieInOtherPartition", R("a boolean")), ("appliedNetworkConditionsId", K),
    ]) => [requestWillBeSentExtraInfo];
    "Network" => Policy(&[
        ("requestId", K), ("loaderId", K), ("timestamp", K), ("type", K),
        ("response", Typed("Network.Response")), ("hasExtraInfo", K), ("frameId", K),
    ]) => [responseReceived];
    "Network" => Policy(&[("requestId", K), ("headers", Headers)]) => [responseReceivedEarlyHints];
    "Network" => Policy(&[
        ("requestId", K), ("blockedCookies", X), ("headers", Headers),
        ("resourceIPAddressSpace", K), ("statusCode", K), ("headersText", X),
        ("cookiePartitionKey", R("a top-level site and an ancestor-chain bit")),
        ("cookiePartitionKeyOpaque", R("a boolean")), ("exemptedCookies", X),
    ]) => [responseReceivedExtraInfo];
    "Network" => Policy(&[("requestId", K), ("info", Typed("Network.SignedExchangeInfo"))]) =>
        [signedExchangeReceived];
    "Network" => Policy(&[
        ("requestId", K), ("timestamp", K), ("response", Typed("Network.WebSocketResponse")),
    ]) => [webSocketHandshakeResponseReceived];
    "Network" => Policy(&[
        ("requestId", K), ("timestamp", K), ("wallTime", K),
        ("request", Typed("Network.WebSocketRequest")),
    ]) => [webSocketWillSendHandshakeRequest];
    "Overlay" => Pass => [inspectModeCanceled, inspectNodeRequested, inspectPanelShowRequested,
        inspectedElementWindowRestored, nodeHighlightRequested, screenshotRequested];
    "Page" => Pass => [backForwardCacheNotUsed, compilationCacheProduced, documentOpened,
        domContentEventFired, downloadProgress, downloadWillBegin, fileChooserOpened,
        frameAttached, frameClearedScheduledNavigation, frameDetached, frameNavigated,
        frameRequestedNavigation, frameResized, frameScheduledNavigation, frameStartedLoading,
        frameStartedNavigating, frameStoppedLoading, frameSubtreeWillBeDetached,
        interstitialHidden, interstitialShown, javascriptDialogClosed, javascriptDialogOpening,
        lifecycleEvent, loadEventFired, navigatedWithinDocument, screencastFrame,
        screencastVisibilityChanged, windowOpen];
    "Performance" => Pass => [metrics];
    "PerformanceTimeline" => Pass => [timelineEventAdded];
    "Preload" => Pass => [prefetchStatusUpdated, preloadEnabledStateUpdated,
        preloadingAttemptSourcesUpdated, ruleSetRemoved, ruleSetUpdated];
    "Preload" => Policy(&[
        ("key", K), ("pipelineId", K), ("status", K), ("effectiveAction", K),
        ("prerenderStatus", K), ("disallowedMojoInterface", K),
        ("mismatchedHeaders", Typed("Preload.PrerenderMismatchedHeaders")),
    ]) => [prerenderStatusUpdated];
    "Profiler" => Pass => [consoleProfileFinished, consoleProfileStarted,
        preciseCoverageDeltaUpdate];
    "Runtime" => Pass => [bindingCalled, exceptionRevoked, executionContextCreated,
        executionContextDestroyed, executionContextsCleared];
    "Runtime" => Rev(CUSTOM_PREVIEW) => [consoleAPICalled, exceptionThrown, inspectRequested];
    "Security" => Pass => [certificateError, securityStateChanged, visibleSecurityStateChanged];
    "ServiceWorker" => Pass => [workerErrorReported, workerRegistrationUpdated,
        workerVersionUpdated];
    "SmartCardEmulation" => Pass => [beginTransactionRequested, cancelRequested, connectRequested,
        controlRequested, disconnectRequested, endTransactionRequested,
        establishContextRequested, getAttribRequested, getStatusChangeRequested,
        listReadersRequested, releaseContextRequested, setAttribRequested, statusRequested,
        transmitRequested];
    "Storage" => Pass => [cacheStorageContentUpdated, cacheStorageListUpdated,
        indexedDBContentUpdated, indexedDBListUpdated, storageBucketCreatedOrUpdated,
        storageBucketDeleted];
    "Storage" => D("private state tokens are credentials; their commands are refused") =>
        [privateVerificationTokensUpdated];
    "Target" => Pass => [attachedToTarget, detachedFromTarget, targetCrashed, targetCreated,
        targetDestroyed, targetInfoChanged];
    "Target" => D("non-flat sessions are refused") => [receivedMessageFromTarget];
    "Tethering" => D(REFUSED_DOMAIN) => [accepted];
    "Tracing" => D(REFUSED_DOMAIN) => [bufferUsage, dataCollected, tracingComplete];
    "WebAudio" => Pass => [audioListenerCreated, audioListenerWillBeDestroyed, audioNodeCreated,
        audioNodeWillBeDestroyed, audioParamCreated, audioParamWillBeDestroyed, contextChanged,
        contextCreated, contextWillBeDestroyed, nodeParamConnected, nodeParamDisconnected,
        nodesConnected, nodesDisconnected];
    "WebAuthn" => Rev(VIRTUAL_WEBAUTHN) => [credentialAdded, credentialAsserted, credentialDeleted,
        credentialUpdated];
    "WebMCP" => Pass => [toolInvoked, toolsAdded, toolsRemoved];
    "WebMCP" => Rev(CUSTOM_PREVIEW) => [toolResponded];
};

fn index(table: &'static [(&'static str, EventClass)]) -> HashMap<&'static str, EventClass> {
    table.iter().copied().collect()
}

pub fn event_class(method: &str) -> Option<EventClass> {
    static INDEX: OnceLock<HashMap<&'static str, EventClass>> = OnceLock::new();
    INDEX.get_or_init(|| index(EVENTS)).get(method).copied()
}

pub fn result_class(method: &str) -> Option<EventClass> {
    static INDEX: OnceLock<HashMap<&'static str, EventClass>> = OnceLock::new();
    INDEX.get_or_init(|| index(RESULTS)).get(method).copied()
}

pub fn type_policy(name: &str) -> Option<Fields> {
    static INDEX: OnceLock<HashMap<&'static str, Fields>> = OnceLock::new();
    INDEX
        .get_or_init(|| TYPES.iter().copied().collect())
        .get(name)
        .copied()
}

/// Header names whose values are credentials. Matched case-insensitively,
/// as whole names or as substrings, so `X-Custom-Auth-Token` is caught too.
const CREDENTIAL_HEADER_NAMES: &[&str] = &[
    "cookie",
    "authorization",
    "authentication",
    "proxy-authorization",
];
const CREDENTIAL_HEADER_PARTS: &[&str] = &[
    "auth",
    "token",
    "cookie",
    "session",
    "secret",
    "api-key",
    "apikey",
    "api_key",
    "csrf",
    "xsrf",
    "password",
    "credential",
    "signature",
];

pub fn is_credential_header(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    CREDENTIAL_HEADER_NAMES.contains(&lower.as_str())
        || CREDENTIAL_HEADER_PARTS
            .iter()
            .any(|part| lower.contains(part))
}

/// The scrubber for one endpoint. It remembers scrubbed values so they can
/// be found again anywhere else they appear.
#[derive(Default)]
pub struct Scrubber {
    remembered: HashSet<String>,
    order: VecDeque<String>,
}

impl Scrubber {
    pub fn new() -> Self {
        Self::default()
    }

    /// Scrub one event. `None` means the event is not forwarded.
    pub fn event(&mut self, method: &str, params: Value) -> Option<Value> {
        let mut params = match event_class(method)? {
            EventClass::Drop(_) => return None,
            EventClass::Pass | EventClass::Reviewed(_) => params,
            EventClass::Policy(fields) => self.apply(fields, params),
        };
        self.replace_remembered(&mut params);
        Some(params)
    }

    /// Scrub one command result. Results without a policy pass whole.
    pub fn result(&mut self, method: &str, result: Value) -> Value {
        let mut result = match result_class(method) {
            Some(EventClass::Policy(fields)) => self.apply(fields, result),
            Some(EventClass::Drop(_)) => Value::Object(Map::new()),
            _ => result,
        };
        self.replace_remembered(&mut result);
        result
    }

    pub fn remembered_len(&self) -> usize {
        self.remembered.len()
    }

    fn apply(&mut self, fields: Fields, value: Value) -> Value {
        let Value::Object(object) = value else {
            // Not the shape the protocol promises: forward nothing of it.
            return Value::Object(Map::new());
        };
        let mut out = Map::new();
        for (key, value) in object {
            let Some((_, field)) = fields.iter().find(|(name, _)| *name == key) else {
                continue;
            };
            if let Some(value) = self.field(*field, value) {
                out.insert(key, value);
            }
        }
        Value::Object(out)
    }

    fn field(&mut self, field: Field, value: Value) -> Option<Value> {
        match field {
            Field::Keep | Field::Reviewed(_) => Some(value),
            Field::Drop => None,
            Field::Headers => Some(self.headers(value)),
            Field::HeaderEntries => Some(self.header_entries(value)),
            Field::Typed(name) => {
                let fields = type_policy(name).expect("Typed names a policy in TYPES");
                Some(match value {
                    Value::Array(items) => Value::Array(
                        items
                            .into_iter()
                            .map(|item| self.apply(fields, item))
                            .collect(),
                    ),
                    other => self.apply(fields, other),
                })
            }
        }
    }

    fn headers(&mut self, value: Value) -> Value {
        let Value::Object(map) = value else {
            return Value::Object(Map::new());
        };
        let mut out = Map::new();
        for (name, value) in map {
            if is_credential_header(&name) {
                self.remember_header(&name, &value);
                out.insert(name, Value::String(REDACTED.into()));
            } else {
                out.insert(name, value);
            }
        }
        Value::Object(out)
    }

    fn header_entries(&mut self, value: Value) -> Value {
        let Value::Array(entries) = value else {
            return Value::Array(Vec::new());
        };
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            let Value::Object(mut entry) = entry else {
                continue;
            };
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if is_credential_header(&name) {
                if let Some(value) = entry.get("value") {
                    self.remember_header(&name, value);
                }
                entry.insert("value".into(), Value::String(REDACTED.into()));
            }
            out.push(Value::Object(entry));
        }
        Value::Array(out)
    }

    fn remember_header(&mut self, name: &str, value: &Value) {
        let Some(value) = value.as_str() else {
            return;
        };
        let lower = name.to_ascii_lowercase();
        // CDP joins repeated headers with '\n'.
        for line in value.split('\n') {
            if lower.contains("cookie") {
                let pairs: Vec<&str> = if lower.starts_with("set-cookie") {
                    line.split(';').take(1).collect()
                } else {
                    line.split(';').collect()
                };
                for pair in pairs {
                    if let Some((_, v)) = pair.split_once('=') {
                        self.remember(v.trim().trim_matches('"'));
                    }
                }
            } else if let Some((_, credential)) = line.trim().split_once(char::is_whitespace) {
                // `Bearer <token>`, `Basic <base64>`: remember the credential
                // part, and the whole value below.
                self.remember(credential.trim());
            }
            self.remember(line.trim());
        }
    }

    fn remember(&mut self, value: &str) {
        if value.len() < MIN_REMEMBERED_LEN || value == REDACTED {
            return;
        }
        if self.remembered.insert(value.to_string()) {
            self.order.push_back(value.to_string());
            while self.order.len() > MAX_REMEMBERED {
                if let Some(oldest) = self.order.pop_front() {
                    self.remembered.remove(&oldest);
                }
            }
        }
    }

    fn replace_remembered(&self, value: &mut Value) {
        if self.remembered.is_empty() {
            return;
        }
        match value {
            Value::String(s) => {
                // Longest first, so a whole `Bearer x` line is replaced
                // before its `x` part would split it.
                let mut hits: Vec<&String> = self
                    .remembered
                    .iter()
                    .filter(|r| s.contains(r.as_str()))
                    .collect();
                if hits.is_empty() {
                    return;
                }
                hits.sort_by_key(|r| std::cmp::Reverse(r.len()));
                let mut replaced = s.clone();
                for hit in hits {
                    replaced = replaced.replace(hit.as_str(), REDACTED);
                }
                *s = replaced;
            }
            Value::Array(items) => items.iter_mut().for_each(|v| self.replace_remembered(v)),
            Value::Object(map) => map.values_mut().for_each(|v| self.replace_remembered(v)),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashMap};

    use serde_json::json;

    use super::*;
    use crate::agent::classify::{self, Class};
    use crate::agent::protocol::{Field as PField, Protocol};

    const SHAPES: &[&str] = &[
        "cookie",
        "header",
        "authoriz",
        "authoris",
        "credential",
        "token",
        "password",
        "secret",
        "passkey",
    ];

    fn credential_shaped(name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        SHAPES.iter().any(|s| lower.contains(s))
    }

    /// The first credential-shaped name reachable from a field: its own
    /// name, its type's name, or any property reachable through its type.
    fn credential_path(protocol: &Protocol, domain: &str, field: &PField) -> Option<String> {
        if credential_shaped(&field.name) {
            return Some(field.name.clone());
        }
        let ty = protocol.field_type(domain, field)?;
        for reached in protocol.closure(&ty) {
            if credential_shaped(reached.split('.').nth(1).unwrap_or_default()) {
                return Some(format!("{}<{reached}>", field.name));
            }
            if let Some((d, props)) = protocol.properties(&reached) {
                let _ = d;
                if let Some(p) = props.iter().find(|p| credential_shaped(&p.name)) {
                    return Some(format!("{}<{reached}>.{}", field.name, p.name));
                }
            }
        }
        None
    }

    fn check_policy(
        protocol: &Protocol,
        owner: &str,
        domain: &str,
        real: &[PField],
        fields: Fields,
        problems: &mut Vec<String>,
    ) {
        let names: BTreeSet<&str> = fields.iter().map(|(n, _)| *n).collect();
        for field in real {
            if !names.contains(field.name.as_str()) {
                problems.push(format!("{owner}.{} is not in its allowlist", field.name));
            }
        }
        for (name, policy) in fields {
            let Some(field) = real.iter().find(|f| f.name == *name) else {
                problems.push(format!("{owner}.{name} is not a field of the protocol"));
                continue;
            };
            match policy {
                Field::Keep => {
                    if let Some(path) = credential_path(protocol, domain, field) {
                        problems.push(format!(
                            "{owner}.{name} is Keep but reaches {path}; scrub it or review it"
                        ));
                    }
                }
                Field::Typed(ty) => {
                    let actual = protocol.field_type(domain, field);
                    if actual.as_deref() != Some(*ty) {
                        problems.push(format!("{owner}.{name} is {actual:?}, not {ty}"));
                    }
                }
                Field::Headers => {
                    if protocol.field_type(domain, field).as_deref() != Some("Network.Headers") {
                        problems.push(format!("{owner}.{name} is not a Network.Headers"));
                    }
                }
                Field::Reviewed(_) | Field::Drop | Field::HeaderEntries => {}
            }
        }
    }

    #[test]
    fn every_protocol_event_is_classified_once() {
        let protocol = Protocol::load();
        let real: BTreeSet<String> = protocol.events().map(|(n, _, _)| n).collect();
        let mut seen = BTreeSet::new();
        for (name, _) in EVENTS {
            assert!(seen.insert(*name), "{name} is classified twice");
            assert!(real.contains(*name), "{name} is not in the pinned protocol");
        }
        let missing: Vec<_> = real.iter().filter(|n| !seen.contains(n.as_str())).collect();
        assert!(
            missing.is_empty(),
            "classify these events in agent/scrub.rs: {missing:?}"
        );
    }

    #[test]
    fn events_reaching_credential_shapes_are_not_passed_blindly() {
        let protocol = Protocol::load();
        let mut problems = Vec::new();
        for (name, event, domain) in protocol.events() {
            let reach: Vec<String> = event
                .params
                .iter()
                .filter_map(|p| credential_path(&protocol, domain, p))
                .collect();
            match event_class(&name) {
                Some(EventClass::Pass) if !reach.is_empty() => {
                    problems.push(format!("{name} is Pass but reaches {reach:?}"))
                }
                Some(EventClass::Policy(fields)) => check_policy(
                    &protocol,
                    &name,
                    domain,
                    &event.params,
                    fields,
                    &mut problems,
                ),
                _ => {}
            }
        }
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn forwarded_results_reaching_credential_shapes_have_a_policy() {
        let protocol = Protocol::load();
        let mut problems = Vec::new();
        let real: HashMap<String, _> = protocol.commands().map(|(n, c, d)| (n, (c, d))).collect();
        for (name, _) in RESULTS {
            if !real.contains_key(*name) {
                problems.push(format!("RESULTS names {name}, which is not a command"));
            }
        }
        for (name, command, domain) in protocol.commands() {
            if classify::class_of(&name) != Some(Class::Page) {
                continue;
            }
            let reach: Vec<String> = command
                .returns
                .iter()
                .filter_map(|p| credential_path(&protocol, domain, p))
                .collect();
            match result_class(&name) {
                None if !reach.is_empty() => {
                    problems.push(format!("{name}'s result reaches {reach:?} with no policy"))
                }
                Some(EventClass::Policy(fields)) => check_policy(
                    &protocol,
                    &name,
                    domain,
                    &command.returns,
                    fields,
                    &mut problems,
                ),
                _ => {}
            }
        }
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn type_policies_cover_their_types() {
        let protocol = Protocol::load();
        let mut problems = Vec::new();
        for (name, fields) in TYPES {
            let Some((domain, props)) = protocol.properties(name) else {
                problems.push(format!("{name} is not an object type of the protocol"));
                continue;
            };
            check_policy(&protocol, name, domain, props, fields, &mut problems);
        }
        assert!(problems.is_empty(), "{problems:#?}");
    }

    /// Build an instance of a type from the protocol, with a unique canary in
    /// every string leaf. Header maps get credential and ordinary headers.
    struct Planter<'a> {
        protocol: &'a Protocol,
        next: usize,
        /// Canaries that must not survive, with where they were planted.
        secret: Vec<(String, String)>,
    }

    impl Planter<'_> {
        fn canary(&mut self, path: &str, secret: bool) -> String {
            self.next += 1;
            let canary = format!("CANARY{:05}x{}", self.next, if secret { "S" } else { "o" });
            if secret {
                self.secret.push((canary.clone(), path.to_string()));
            }
            canary
        }

        fn fields(&mut self, domain: &str, fields: &[PField], path: &str, depth: usize) -> Value {
            let mut map = Map::new();
            for f in fields {
                let path = format!("{path}.{}", f.name);
                map.insert(f.name.clone(), self.value(domain, f, &path, depth));
            }
            Value::Object(map)
        }

        fn value(&mut self, domain: &str, f: &PField, path: &str, depth: usize) -> Value {
            let secret_name = matches!(
                f.name.as_str(),
                "headersText" | "requestHeadersText" | "rawCookieLine" | "cookieLine"
            );
            let ty = self.protocol.field_type(domain, f);
            if ty.as_deref() == Some("Network.Headers") {
                return json!({
                    "Cookie": format!("sid={}; theme=dark", self.canary(path, true)),
                    "Set-Cookie": format!("session={}; HttpOnly", self.canary(path, true)),
                    "Authorization": format!("Bearer {}", self.canary(path, true)),
                    "X-Csrf-Token": self.canary(path, true),
                    "Content-Type": "text/html",
                });
            }
            if ty.as_deref() == Some("CacheStorage.Header") {
                let entry = |name: &str, value: String| json!({"name": name, "value": value});
                let cookie = format!("sid={}", self.canary(path, true));
                let set_cookie = format!("session={}; HttpOnly", self.canary(path, true));
                let auth = format!("Bearer {}", self.canary(path, true));
                return json!([
                    entry("Cookie", cookie),
                    entry("set-cookie", set_cookie),
                    entry("Authorization", auth),
                    entry("Content-Type", "text/html".into()),
                ]);
            }
            let Some(ty) = ty else {
                let primitive = f.kind.as_deref().or(f.items.as_deref());
                let leaf = match primitive {
                    Some("string") | Some("binary") | None => {
                        let secret = secret_name || credential_shaped(&f.name);
                        Value::String(self.canary(path, secret && !secret_name_is_benign(&f.name)))
                    }
                    Some("boolean") => Value::Bool(true),
                    Some("integer") | Some("number") => json!(1),
                    _ => json!({}),
                };
                return if f.items.is_some() {
                    Value::Array(vec![leaf])
                } else {
                    leaf
                };
            };
            if depth > 6 {
                return Value::Null;
            }
            let (tdomain, t) = self.protocol.ty(&ty);
            let inner = match (&t.properties, t.kind.as_deref()) {
                (Some(props), _) => {
                    let props = props.clone();
                    let tdomain = tdomain.to_string();
                    self.fields(&tdomain, &props, path, depth + 1)
                }
                (None, Some("array")) => {
                    let item = PField {
                        name: f.name.clone(),
                        reference: None,
                        items: t.items.clone(),
                        kind: None,
                    };
                    let tdomain = tdomain.to_string();
                    self.value(&tdomain, &item, path, depth + 1)
                }
                (None, Some("string")) => {
                    let secret = secret_name || credential_shaped(&f.name);
                    Value::String(self.canary(path, secret && !secret_name_is_benign(&f.name)))
                }
                (None, Some("integer")) | (None, Some("number")) => json!(1),
                (None, Some("boolean")) => Value::Bool(true),
                _ => json!({}),
            };
            if f.items.is_some() {
                Value::Array(vec![inner])
            } else {
                inner
            }
        }
    }

    /// Credential-shaped names whose string values are not credentials (the
    /// coverage tests above force each of these through review).
    fn secret_name_is_benign(name: &str) -> bool {
        matches!(
            name,
            "headerName"
                | "headerIntegrity"
                | "cookieUrl"
                | "siteForCookies"
                | "cookieWarningReasons"
                | "cookieExclusionReasons"
                | "header"
        )
    }

    /// One canary per field, derived from the protocol: every credential
    /// field of every event policy gets a canary, and none may survive.
    #[test]
    fn no_planted_credential_survives_any_event_policy() {
        let protocol = Protocol::load();
        let mut leaks = Vec::new();
        let mut planted = 0;
        for (name, event, domain) in protocol.events() {
            let Some(EventClass::Policy(_)) = event_class(&name) else {
                continue;
            };
            let mut planter = Planter {
                protocol: &protocol,
                next: 0,
                secret: Vec::new(),
            };
            let params = planter.fields(domain, &event.params, &name, 0);
            planted += planter.secret.len();
            let out = Scrubber::new()
                .event(&name, params)
                .expect("policy events forward");
            let text = out.to_string();
            for (canary, path) in &planter.secret {
                if text.contains(canary) {
                    leaks.push(format!("{path}: {canary}"));
                }
            }
        }
        assert!(planted > 40, "the planter planted only {planted} canaries");
        assert!(leaks.is_empty(), "{leaks:#?}");
    }

    #[test]
    fn no_planted_credential_survives_any_result_policy() {
        let protocol = Protocol::load();
        let mut leaks = Vec::new();
        for (name, command, domain) in protocol.commands() {
            let Some(EventClass::Policy(_)) = result_class(&name) else {
                continue;
            };
            let mut planter = Planter {
                protocol: &protocol,
                next: 0,
                secret: Vec::new(),
            };
            let result = planter.fields(domain, &command.returns, &name, 0);
            assert!(!planter.secret.is_empty(), "{name} planted nothing");
            let text = Scrubber::new().result(&name, result).to_string();
            for (canary, path) in &planter.secret {
                if text.contains(canary) {
                    leaks.push(format!("{path}: {canary}"));
                }
            }
        }
        assert!(leaks.is_empty(), "{leaks:#?}");
    }

    // The fields that carry credentials in practice, one canary each, in the
    // shapes Chromium actually sends.

    fn assert_clean(out: &Value, canaries: &[&str]) {
        let text = out.to_string();
        for canary in canaries {
            assert!(!text.contains(canary), "{canary} leaked in {text}");
        }
    }

    #[test]
    fn canary_cookie_set_cookie_and_authorization_header_values() {
        let mut s = Scrubber::new();
        let out = s
            .event(
                "Network.requestWillBeSentExtraInfo",
                json!({
                    "requestId": "1",
                    "headers": {
                        "cookie": "sid=CANARY-cookie-value; lang=en",
                        "authorization": "Bearer CANARY-authorization",
                        "accept": "*/*"
                    },
                    "associatedCookies": [{"blockedReasons": [], "cookie": {
                        "name": "sid", "value": "CANARY-associated-cookie"}}],
                    "connectTiming": {"requestTime": 1.0}
                }),
            )
            .unwrap();
        assert_clean(
            &out,
            &[
                "CANARY-cookie-value",
                "CANARY-authorization",
                "CANARY-associated",
            ],
        );
        assert_eq!(out["headers"]["accept"], "*/*");
        assert_eq!(out["headers"]["cookie"], REDACTED);
        assert!(out.get("associatedCookies").is_none());

        let out = s
            .event(
                "Network.responseReceivedExtraInfo",
                json!({
                    "requestId": "1",
                    "headers": {"set-cookie": "sid=CANARY-set-cookie; HttpOnly; Secure"},
                    "headersText": "HTTP/1.1 200 OK\r\nset-cookie: sid=CANARY-headers-text\r\n",
                    "blockedCookies": [{"blockedReasons": ["SecureOnly"],
                        "cookieLine": "a=CANARY-cookie-line", "cookie": null}],
                    "exemptedCookies": [{"exemptionReason": "None",
                        "cookieLine": "b=CANARY-exempted-line", "cookie": {}}],
                    "statusCode": 200
                }),
            )
            .unwrap();
        assert_clean(
            &out,
            &[
                "CANARY-set-cookie",
                "CANARY-headers-text",
                "CANARY-cookie-line",
                "CANARY-exempted",
            ],
        );
        assert_eq!(out["statusCode"], 200);
    }

    #[test]
    fn canary_page_set_bearer_header_in_request_will_be_sent() {
        let out = Scrubber::new()
            .event(
                "Network.requestWillBeSent",
                json!({
                    "requestId": "7",
                    "documentURL": "https://app.test/",
                    "request": {
                        "url": "https://api.test/v1",
                        "method": "POST",
                        "headers": {"Authorization": "Bearer CANARY-page-bearer",
                                    "X-Custom-Auth-Token": "CANARY-custom-header"},
                        "initialPriority": "High",
                        "referrerPolicy": "no-referrer"
                    },
                    "redirectResponse": {
                        "url": "https://app.test/login", "status": 302,
                        "headers": {"Set-Cookie": "s=CANARY-redirect-set-cookie"},
                        "headersText": "CANARY-redirect-headers-text",
                        "requestHeaders": {"Cookie": "s=CANARY-redirect-request-cookie"},
                        "requestHeadersText": "CANARY-redirect-request-headers-text"
                    }
                }),
            )
            .unwrap();
        assert_clean(
            &out,
            &[
                "CANARY-page-bearer",
                "CANARY-custom-header",
                "CANARY-redirect-set-cookie",
                "CANARY-redirect-headers-text",
                "CANARY-redirect-request-cookie",
                "CANARY-redirect-request-headers-text",
            ],
        );
        assert_eq!(out["request"]["url"], "https://api.test/v1");
        assert_eq!(out["redirectResponse"]["status"], 302);
    }

    #[test]
    fn canary_websocket_handshake() {
        let mut s = Scrubber::new();
        let out = s
            .event(
                "Network.webSocketWillSendHandshakeRequest",
                json!({"requestId": "w", "timestamp": 1, "wallTime": 1,
                       "request": {"headers": {"Cookie": "ws=CANARY-ws-request-cookie"}}}),
            )
            .unwrap();
        assert_clean(&out, &["CANARY-ws-request-cookie"]);
        let out = s
            .event(
                "Network.webSocketHandshakeResponseReceived",
                json!({"requestId": "w", "timestamp": 1, "response": {
                    "status": 101, "statusText": "Switching Protocols",
                    "headers": {"Sec-WebSocket-Accept": "abc", "Set-Cookie": "x=CANARY-ws-set"},
                    "headersText": "CANARY-ws-headers-text",
                    "requestHeaders": {"Authorization": "Basic CANARY-ws-basic"},
                    "requestHeadersText": "CANARY-ws-request-headers-text"}}),
            )
            .unwrap();
        assert_clean(
            &out,
            &[
                "CANARY-ws-set",
                "CANARY-ws-headers-text",
                "CANARY-ws-basic",
                "CANARY-ws-request-h",
            ],
        );
        assert_eq!(out["response"]["headers"]["Sec-WebSocket-Accept"], "abc");
    }

    #[test]
    fn canary_raw_cookie_line_in_audit_issue() {
        let out = Scrubber::new()
            .event(
                "Audits.issueAdded",
                json!({"issue": {"code": "CookieIssue", "details": {"cookieIssueDetails": {
                    "cookie": {"name": "sid", "path": "/", "domain": "app.test"},
                    "rawCookieLine": "sid=CANARY-raw-cookie-line; SameSite=None",
                    "cookieWarningReasons": [], "cookieExclusionReasons": [],
                    "operation": "SetCookie"}}}}),
            )
            .unwrap();
        assert_clean(&out, &["CANARY-raw-cookie-line"]);
        assert_eq!(
            out["issue"]["details"]["cookieIssueDetails"]["cookie"]["name"],
            "sid"
        );
    }

    #[test]
    fn canary_load_network_resource_headers() {
        let out = Scrubber::new().result(
            "Network.loadNetworkResource",
            json!({"resource": {"success": true, "httpStatusCode": 200,
                "headers": {"set-cookie": "sid=CANARY-load-resource"}}}),
        );
        assert_clean(&out, &["CANARY-load-resource"]);
    }

    #[test]
    fn scrubbed_values_are_replaced_wherever_they_reappear() {
        let mut s = Scrubber::new();
        s.event(
            "Network.requestWillBeSentExtraInfo",
            json!({"requestId": "1", "headers": {
                "Cookie": "sid=CANARY-remembered-cookie; x=y",
                "Authorization": "Bearer CANARY-remembered-bearer"}}),
        )
        .unwrap();
        let echoed = s
            .event(
                "Network.webSocketFrameSent",
                json!({"requestId": "2", "timestamp": 1, "response": {"opcode": 1, "mask": true,
                    "payloadData": "{\"auth\":\"CANARY-remembered-bearer\",\"s\":\"CANARY-remembered-cookie\"}"}}),
            )
            .unwrap();
        assert_clean(
            &echoed,
            &["CANARY-remembered-bearer", "CANARY-remembered-cookie"],
        );
        let url = s
            .event(
                "Network.webSocketCreated",
                json!({"requestId": "3", "url": "wss://x.test/?sid=CANARY-remembered-cookie"}),
            )
            .unwrap();
        assert_eq!(url["url"], "wss://x.test/?sid=[credential]");
    }

    #[test]
    fn remembered_set_is_bounded_and_short_values_are_ignored() {
        let mut s = Scrubber::new();
        s.event(
            "Network.responseReceivedEarlyHints",
            json!({"requestId": "1", "headers": {"cookie": "a=short"}}),
        );
        assert_eq!(s.remembered_len(), 0);
        for i in 0..(MAX_REMEMBERED + 50) {
            s.event(
                "Network.responseReceivedEarlyHints",
                json!({"requestId": "1", "headers": {"x-token": format!("value-{i:08}")}}),
            );
        }
        assert_eq!(s.remembered_len(), MAX_REMEMBERED);
    }

    #[test]
    fn unknown_and_dropped_events_are_not_forwarded() {
        let mut s = Scrubber::new();
        assert!(s.event("Network.somethingNew", json!({"x": 1})).is_none());
        assert!(
            s.event("Fetch.requestPaused", json!({"request": {}}))
                .is_none()
        );
        assert!(
            s.event("Network.deviceBoundSessionsAdded", json!({"sessions": []}))
                .is_none()
        );
    }

    #[test]
    fn malformed_policy_input_forwards_nothing_of_it() {
        let mut s = Scrubber::new();
        let out = s
            .event(
                "Network.requestWillBeSent",
                json!({"request": "Cookie: a=CANARY-string-request"}),
            )
            .unwrap();
        assert_clean(&out, &["CANARY-string-request"]);
        let out = s
            .event(
                "Network.responseReceivedEarlyHints",
                json!({"headers": ["Cookie: CANARY-x"]}),
            )
            .unwrap();
        assert_clean(&out, &["CANARY-x"]);
    }

    #[test]
    fn credential_header_names() {
        for name in [
            "Cookie",
            "set-cookie",
            "Authorization",
            "Proxy-Authorization",
            "X-CSRF-Token",
            "x-api-key",
            "X-Goog-Api-Key",
            "x-amz-security-token",
            "X-Session-Id",
        ] {
            assert!(is_credential_header(name), "{name}");
        }
        for name in [
            "Content-Type",
            "Accept",
            "User-Agent",
            "Cache-Control",
            "Location",
        ] {
            assert!(!is_credential_header(name), "{name}");
        }
    }
}
