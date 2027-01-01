//! Per-method classification of every CDP command.
//!
//! The table names every command of the pinned protocol one by one; there is
//! no per-domain default. A command the table does not name is refused, so a
//! Chromium roll that adds one fails closed at runtime and fails
//! `every_protocol_command_is_classified` until someone decides what it is.

use std::collections::HashMap;
use std::sync::OnceLock;

/// Who a command was sent to: the client's root connection, or a page
/// session it attached (a tab, or one of the tab's child targets).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Browser,
    Page,
}

/// Browser-level commands Tangent answers itself, against the workspace
/// authority. `targets.rs` executes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetOp {
    GetTargets,
    GetTargetInfo,
    SetDiscoverTargets,
    SetAutoAttach,
    AttachToTarget,
    DetachFromTarget,
    CreateTarget,
    CloseTarget,
    PageClose,
    GetBrowserContexts,
    GetVersion,
    GetWindowForTarget,
}

/// Single-valued page state the endpoint keeps a floor under: it is
/// shared by every session on the tab, so one client could otherwise turn
/// off what every other client relies on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VirtualOp {
    SetFocusEmulation,
    SetDeviceMetrics,
    ClearDeviceMetrics,
}

/// Commands that name local files. Each path must sit under the client's
/// upload directory, `<user-data>/Tangent/agent/uploads/<client>/`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadOp {
    /// `DOM.setFileInputFiles {files: [path]}`.
    FileInput,
    /// `Input.dispatchDragEvent {data: {files: [path]}}`.
    DragFiles,
}

/// Why a command is refused. Each reason is an explicit error the client
/// sees, never a silent success.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Unclassified,
    NeedsPageSession,
    ActivatesHiddenHost,
    BrowserLifetime,
    SharedRenderer,
    WindowGeometry,
    BrowserContexts,
    BrowserTarget,
    BrowserSettings,
    Interception,
    Credential,
    Extensions,
    Apps,
    Cast,
    Headless,
    CertificateErrors,
    ProfileWide,
    Deprecated,
    NotYetSupported,
    NonFlatSession,
    UploadOutsideDirectory,
    HoldCapReached,
    HiddenOrWindowTarget,
    TargetNotGranted,
    UnknownSession,
}

impl Refusal {
    pub fn message(self) -> &'static str {
        match self {
            Self::Unclassified => {
                "Tangent: this command is not classified for agent clients, so it is refused"
            }
            Self::NeedsPageSession => {
                "Tangent: attach to a page target first; the browser session only answers Target and Browser.getVersion"
            }
            Self::ActivatesHiddenHost => {
                "Tangent: agents never move the user's view. Agent tabs run in the background as if visible; use Page.captureScreenshot to see one"
            }
            Self::BrowserLifetime => "Tangent: agents cannot close or crash the browser",
            Self::SharedRenderer => {
                "Tangent: a renderer may host the user's own tabs, so agents cannot crash it"
            }
            Self::WindowGeometry => {
                "Tangent: agent tabs have no window; size them with Emulation.setDeviceMetricsOverride"
            }
            Self::BrowserContexts => {
                "Tangent: profiles belong to the user; a pairing grants exactly one"
            }
            Self::BrowserTarget => "Tangent: browser-wide commands are not available to agents",
            Self::BrowserSettings => {
                "Tangent: permissions, downloads and privacy settings belong to the user"
            }
            Self::Interception => {
                "Tangent: request interception exposes raw credentials; read traffic through Network events, whose credential fields are scrubbed"
            }
            Self::Credential => {
                "Tangent: agents never read or write the cookie jar or other stored credentials"
            }
            Self::Extensions => "Tangent: extensions are managed by the user",
            Self::Apps => "Tangent: installing or launching apps is the user's decision",
            Self::Cast => "Tangent: casting is not available to agents",
            Self::Headless => "Tangent: this command only exists in headless Chromium",
            Self::CertificateErrors => "Tangent: agents cannot override certificate errors",
            Self::ProfileWide => {
                "Tangent: this clears state for the whole profile, not the agent's tabs"
            }
            Self::Deprecated => "Tangent: deprecated; use Emulation.setDeviceMetricsOverride",
            Self::NotYetSupported => "Tangent: not supported by the agent endpoint yet",
            Self::NonFlatSession => {
                "Tangent: only flat sessions are supported; send with a sessionId instead"
            }
            Self::UploadOutsideDirectory => {
                "Tangent: files must be inside this client's upload directory"
            }
            Self::HoldCapReached => {
                "Tangent: this client already holds the maximum number of live background tabs; detach one first"
            }
            Self::HiddenOrWindowTarget => {
                "Tangent: agent targets are ordinary tabs in the agent's space; hidden and new-window targets are refused"
            }
            Self::TargetNotGranted => {
                "Tangent: no such target in the profile this client is paired with"
            }
            Self::UnknownSession => "Tangent: no such session",
        }
    }
}

/// What the table says about one command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Content-only: forwarded to the attached tab's agent host.
    Page,
    Target(TargetOp),
    Virtual(VirtualOp),
    Upload(UploadOp),
    Refused(Refusal),
}

/// What the endpoint does with one command in one scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disposition {
    Forward,
    Target(TargetOp),
    Virtual(VirtualOp),
    Upload(UploadOp),
    Refuse(Refusal),
}

pub fn class_of(method: &str) -> Option<Class> {
    static INDEX: OnceLock<HashMap<&'static str, Class>> = OnceLock::new();
    INDEX
        .get_or_init(|| COMMANDS.iter().copied().collect())
        .get(method)
        .copied()
}

pub fn classify(method: &str, scope: Scope) -> Disposition {
    let Some(class) = class_of(method) else {
        return Disposition::Refuse(Refusal::Unclassified);
    };
    match (class, scope) {
        // A page session's own auto-attach is how a client reaches the tab's
        // iframes and workers; Chromium scopes it to that tab.
        (Class::Target(TargetOp::SetAutoAttach), Scope::Page) => Disposition::Forward,
        (Class::Target(op), _) => Disposition::Target(op),
        (Class::Refused(reason), _) => Disposition::Refuse(reason),
        (_, Scope::Browser) => Disposition::Refuse(Refusal::NeedsPageSession),
        (Class::Page, Scope::Page) => Disposition::Forward,
        (Class::Virtual(op), Scope::Page) => Disposition::Virtual(op),
        (Class::Upload(op), Scope::Page) => Disposition::Upload(op),
    }
}

use Class::{Page as P, Refused as R, Target as T, Upload as U, Virtual as V};
use Refusal::*;

macro_rules! commands {
    ($( $domain:literal => $class:expr => [ $($cmd:ident),* $(,)? ] ; )*) => {
        &[ $( $( (concat!($domain, ".", stringify!($cmd)), $class), )* )* ]
    };
}

/// Every command of the pinned protocol, by name. Sorted by domain; the
/// order carries no meaning.
#[rustfmt::skip]
pub static COMMANDS: &[(&str, Class)] = commands! {
    "Accessibility" => P => [disable, enable, getAXNodeAndAncestors, getChildAXNodes, getFullAXTree,
        getPartialAXTree, getRootAXNode, queryAXTree];
    "Ads" => P => [getAdMetrics, getAdScripts];
    "Animation" => P => [disable, enable, getCurrentTime, getPlaybackRate, releaseAnimations,
        resolveAnimation, seekAnimations, setPaused, setPlaybackRate, setTiming];
    "Audits" => P => [checkFormsIssues, disable, enable, getEncodedResponse];
    "Autofill" => P => [disable, enable, setAddresses, trigger];
    "BackgroundService" => P => [clearEvents, setRecording, startObserving, stopObserving];
    "BluetoothEmulation" => P => [addCharacteristic, addDescriptor, addService, disable, enable,
        removeCharacteristic, removeDescriptor, removeService, setSimulatedCentralState,
        simulateAdvertisement, simulateCharacteristicOperationResponse,
        simulateDescriptorOperationResponse, simulateGATTDisconnection, simulateGATTMtuChange,
        simulateGATTOperationResponse, simulatePreconnectedPeripheral];
    "Browser" => T(TargetOp::GetVersion) => [getVersion];
    "Browser" => T(TargetOp::GetWindowForTarget) => [getWindowForTarget];
    "Browser" => R(BrowserLifetime) => [close, crash, crashGpuProcess];
    "Browser" => R(WindowGeometry) => [getWindowBounds, setWindowBounds, setContentsSize];
    "Browser" => R(BrowserSettings) => [grantPermissions, resetPermissions, setPermission,
        setDownloadBehavior, cancelDownload, getGlobalPrivacyControl, setGlobalPrivacyControl];
    "Browser" => R(BrowserTarget) => [addMockCamera, executeBrowserCommand,
        getBrowserCommandLine, getHistogram, getHistograms, setDockTile];
    "CSS" => P => [addRule, collectClassNames, createStyleSheet, disable, enable,
        forcePositionTryOption, forcePseudoState, forceStartingStyle, getAnimatedStylesForNode,
        getBackgroundColors, getComputedStyleForNode,
        getEnvironmentVariables, getInlineStylesForNode, getLayersForNode, getLocationForSelector,
        getLonghandProperties, getMatchedStylesForNode, getMediaQueries, getPlatformFontsForNode,
        getStyleSheetText, resolveValues, setContainerQueryConditionText, setContainerQueryText,
        setEffectivePropertyValueForNode, setKeyframeKey, setLocalFontsEnabled, setMediaText,
        setNavigationText, setPropertyRulePropertyName, setRuleSelector, setScopeText,
        setStyleSheetText, setStyleTexts, setSupportsText, startRuleUsageTracking,
        stopRuleUsageTracking, takeComputedStyleUpdates, takeCoverageDelta,
        trackComputedStyleUpdates, trackComputedStyleUpdatesForNode];
    "CacheStorage" => P => [deleteCache, deleteEntry, requestCacheNames, requestCachedResponse,
        requestEntries];
    "Cast" => R(Cast) => [disable, enable, setSinkToUse, startDesktopMirroring, startTabMirroring,
        stopCasting];
    "Console" => P => [clearMessages, disable, enable];
    "CrashReportContext" => P => [getEntries];
    "DOM" => P => [clearTextMarkers, collectClassNamesFromSubtree, copyTo, describeNode, disable,
        discardSearchResults, enable, focus, forceShowInterest, forceShowPopover, getAnchorElement,
        getAttributes, getBoxModel, getContainerForNode, getContentQuads, getDetachedDomNodes,
        getDocument, getElementByRelation, getFileInfo, getFlattenedDocument, getFrameOwner,
        getImplicitAnchorCandidates, getNodeForLocation, getNodeStackTraces,
        getNodesForSubtreeByStyle, getOuterHTML, getQueryingDescendantsForContainer,
        getRelayoutBoundary, getSearchResults, getTopLayerElements, hideHighlight, highlightNode,
        highlightRect, markUndoableState, moveTo, performSearch, pushNodeByPathToFrontend,
        pushNodesByBackendIdsToFrontend, querySelector, querySelectorAll, redo, removeAttribute,
        removeNode, requestChildNodes, requestNode, resolveNode, scrollIntoViewIfNeeded,
        setAttributeValue, setAttributesAsText, setInspectedNode, setNodeName,
        setNodeStackTracesEnabled, setNodeValue, setOuterHTML, setTextMarker, undo];
    "DOM" => U(UploadOp::FileInput) => [setFileInputFiles];
    "DOMDebugger" => P => [getEventListeners, removeDOMBreakpoint, removeEventListenerBreakpoint,
        removeInstrumentationBreakpoint, removeXHRBreakpoint, setBreakOnCSPViolation,
        setDOMBreakpoint, setEventListenerBreakpoint, setInstrumentationBreakpoint,
        setXHRBreakpoint];
    "DOMSnapshot" => P => [captureSnapshot, disable, enable, getSnapshot];
    "DOMStorage" => P => [clear, disable, enable, getDOMStorageItems, removeDOMStorageItem,
        setDOMStorageItem];
    "Debugger" => P => [continueToLocation, disable, disassembleWasmModule, enable,
        evaluateOnCallFrame, getPossibleBreakpoints, getScopeChain, getScriptSource, getStackTrace,
        getWasmBytecode, nextWasmDisassemblyChunk, pause, pauseOnAsyncCall, removeBreakpoint,
        restartFrame, resume, searchInContent, setAsyncCallStackDepth,
        setBlackboxExecutionContexts, setBlackboxPatterns, setBlackboxedRanges, setBreakpoint,
        setBreakpointByUrl, setBreakpointOnFunctionCall, setBreakpointsActive,
        setInstrumentationBreakpoint, setPauseOnExceptions, setReturnValue, setScriptSource,
        setSkipAllPauses, setVariableValue, stepInto, stepOut, stepOver];
    "DeviceAccess" => P => [cancelPrompt, disable, enable, selectPrompt];
    "DeviceOrientation" => P => [clearDeviceOrientationOverride, setDeviceOrientationOverride];
    "DigitalCredentials" => P => [setVirtualWalletBehavior];
    "Emulation" => P => [addScreen, canEmulate, clearDevicePostureOverride,
        clearDisplayFeaturesOverride, clearGeolocationOverride, clearIdleOverride,
        getOverriddenSensorInformation, getScreenInfos, removeScreen, resetPageScaleFactor,
        setAutoDarkModeOverride, setAutomationOverride, setCPUPerformanceOverride,
        setCPUThrottlingRate, setDataSaverOverride, setDefaultBackgroundColorOverride,
        setDevicePostureOverride, setDisabledImageTypes, setDisplayFeaturesOverride,
        setDocumentCookieDisabled, setEmitTouchEventsForMouse, setEmulatedMedia,
        setEmulatedOSTextScale, setEmulatedVisionDeficiency, setGeolocationOverride,
        setHardwareConcurrencyOverride, setIdleOverride, setLocaleOverride, setNavigatorOverrides,
        setPageScaleFactor, setPressureSourceOverrideEnabled, setPressureStateOverride,
        setPrimaryScreen, setSafeAreaInsetsOverride, setScriptExecutionDisabled,
        setScrollbarsHidden, setSensorOverrideEnabled, setSensorOverrideReadings,
        setSmallViewportHeightDifferenceOverride, setTimezoneOverride, setTouchEmulationEnabled,
        setUserAgentOverride, setVirtualTimePolicy, updateScreen];
    "Emulation" => V(VirtualOp::SetFocusEmulation) => [setFocusEmulationEnabled];
    "Emulation" => V(VirtualOp::SetDeviceMetrics) => [setDeviceMetricsOverride];
    "Emulation" => V(VirtualOp::ClearDeviceMetrics) => [clearDeviceMetricsOverride];
    "Emulation" => R(Deprecated) => [setVisibleSize];
    "EventBreakpoints" => P => [disable, removeInstrumentationBreakpoint,
        setInstrumentationBreakpoint];
    "Extensions" => R(Extensions) => [clearStorageItems, getExtensions, getStorageItems,
        loadUnpacked, removeStorageItems, setStorageItems, triggerAction, uninstall];
    "FedCm" => P => [clickDialogButton, disable, dismissDialog, enable, openUrl, resetCooldown,
        selectAccount];
    "Fetch" => R(Interception) => [continueRequest, continueResponse, continueWithAuth, disable,
        enable, failRequest, fulfillRequest, getResponseBody, takeResponseBodyAsStream];
    "FileSystem" => P => [getDirectory];
    "FindInPage" => P => [findFirst, findNext, findPrev, stop];
    "HeadlessExperimental" => R(Headless) => [beginFrame, disable, enable];
    "HeapProfiler" => P => [addInspectedHeapObject, collectGarbage, disable, enable,
        getHeapObjectId, getObjectByHeapObjectId, getSamplingProfile, startSampling,
        startTrackingHeapObjects, stopSampling, stopTrackingHeapObjects, takeHeapSnapshot];
    "IO" => P => [close, read, resolveBlob];
    "IndexedDB" => P => [clearObjectStore, deleteDatabase, deleteObjectStoreEntries, disable,
        enable, getMetadata, requestData, requestDatabase, requestDatabaseNames];
    "Input" => P => [cancelDragging, dispatchKeyEvent, dispatchMouseEvent, dispatchTouchEvent,
        emulateTouchFromMouseEvent, imeSetComposition, insertText, setIgnoreInputEvents,
        setInterceptDrags, synthesizePinchGesture, synthesizeScrollGesture,
        synthesizeTapGesture];
    "Input" => U(UploadOp::DragFiles) => [dispatchDragEvent];
    "Inspector" => P => [disable, enable];
    "LayerTree" => P => [compositingReasons, disable, enable, loadSnapshot, makeSnapshot,
        profileSnapshot, releaseSnapshot, replaySnapshot, snapshotCommandLog];
    "Log" => P => [clear, disable, enable, startViolationsReport, stopViolationsReport];
    "Media" => P => [disable, enable];
    "Memory" => P => [forciblyPurgeJavaScriptMemory, getAllTimeSamplingProfile, getDOMCounters,
        getDOMCountersForLeakDetection, getSamplingProfile, prepareForLeakDetection,
        startSampling, stopSampling];
    "Memory" => R(BrowserTarget) => [getBrowserSamplingProfile, setPressureNotificationsSuppressed,
        simulatePressureNotification];
    "Network" => P => [canClearBrowserCache, canClearBrowserCookies, canEmulateNetworkConditions,
        configureDurableMessages, disable, emulateNetworkConditions,
        emulateNetworkConditionsByRule, enable, enableReportingApi, fetchSchemefulSite,
        getCertificate, getRequestPostData, getResponseBody, getSecurityIsolationStatus,
        loadNetworkResource, overrideNetworkState, replayXHR, searchInResponseBody,
        setAttachDebugStack, setBlockedURLs, setBypassServiceWorker, setCacheDisabled,
        setExtraHTTPHeaders, setUserAgentOverride, streamResourceContent];
    "Network" => R(Credential) => [clearBrowserCookies, deleteCookies, deleteDeviceBoundSession,
        enableDeviceBoundSessions, getAllCookies, getCookies, setCookie, setCookies];
    "Network" => R(BrowserSettings) => [setCookieControls];
    "Network" => R(ProfileWide) => [clearBrowserCache];
    "Overlay" => P => [disable, enable, getGridHighlightObjectsForTest, getHighlightObjectForTest,
        getSourceOrderHighlightObjectForTest, hideHighlight, highlightFrame, highlightNode,
        highlightQuad, highlightRect, highlightSourceOrder, setInspectMode,
        setPausedInDebuggerMessage, setShowAdHighlights, setShowContainerQueryOverlays,
        setShowDebugBorders, setShowDisplayCutout, setShowFPSCounter, setShowFlexOverlays,
        setShowGridOverlays, setShowHinge, setShowHitTestBorders, setShowInspectedElementAnchor,
        setShowIsolatedElements, setShowLayoutShiftRegions, setShowPaintRects,
        setShowScrollBottleneckRects, setShowScrollSnapOverlays, setShowViewportSizeOnResize,
        setShowWebVitals, setShowWindowControlsOverlay];
    "PWA" => P => [getOsAppState];
    "PWA" => R(Apps) => [changeAppUserSettings, install, launch, launchFilesInApp,
        openCurrentPageInApp, uninstall];
    "Page" => P => [addCompilationCache, addScriptToEvaluateOnLoad,
        addScriptToEvaluateOnNewDocument, captureScreenshot, captureSnapshot,
        clearCompilationCache, clearDeviceOrientationOverride, clearGeolocationOverride,
        createIsolatedWorld, disable, enable, generateTestReport, getAdScriptAncestry,
        getAnnotatedPageContent, getAppId, getAppManifest, getFrameTree, getInstallabilityErrors,
        getLayoutMetrics, getManifestIcons, getNavigationHistory, getOriginTrials,
        getPermissionsPolicyState, getResourceContent, getResourceTree, getSiblingSubApps,
        getSpellCheckCustomDictionary, getSubApps, handleJavaScriptDialog, navigate,
        navigateToHistoryEntry, printToPDF,
        produceCompilationCache, reload, removeScriptToEvaluateOnLoad,
        removeScriptToEvaluateOnNewDocument, resetNavigationHistory, screencastFrameAck,
        searchInResource, setAdBlockingEnabled, setBypassCSP, setDeviceOrientationOverride,
        setDocumentContent, setFontFamilies, setFontSizes, setGeolocationOverride,
        setInputVisualization, setInterceptFileChooserDialog, setLifecycleEventsEnabled,
        setPrerenderingAllowed,
        setRPHRegistrationMode, setSPCTransactionMode, setTouchEmulationEnabled,
        setWebLifecycleState, startScreenRecording, startScreencast, stopLoading,
        stopScreenRecording, stopScreencast, waitForDebugger];
    "Page" => T(TargetOp::PageClose) => [close];
    "Page" => V(VirtualOp::SetDeviceMetrics) => [setDeviceMetricsOverride];
    "Page" => V(VirtualOp::ClearDeviceMetrics) => [clearDeviceMetricsOverride];
    "Page" => R(ActivatesHiddenHost) => [bringToFront];
    "Page" => R(SharedRenderer) => [crash];
    "Page" => R(Credential) => [deleteCookie];
    "Page" => R(BrowserSettings) => [setDownloadBehavior];
    "Performance" => P => [disable, enable, getMetrics, setTimeDomain];
    "PerformanceTimeline" => P => [enable];
    "Preload" => P => [disable, enable];
    "Profiler" => P => [disable, enable, getBestEffortCoverage, setSamplingInterval, start,
        startPreciseCoverage, stop, stopPreciseCoverage, takePreciseCoverage];
    "Runtime" => P => [addBinding, awaitPromise, callFunctionOn, compileScript, disable,
        discardConsoleEntries, enable, evaluate, getExceptionDetails, getHeapUsage, getIsolateId,
        getProperties, globalLexicalScopeNames, queryObjects, releaseObject, releaseObjectGroup,
        removeBinding, runIfWaitingForDebugger, runScript, setAsyncCallStackDepth,
        setCustomObjectFormatterEnabled, setMaxCallStackSizeToCapture, terminateExecution];
    "Schema" => P => [getDomains];
    "Security" => P => [disable, enable];
    "Security" => R(CertificateErrors) => [handleCertificateError, setIgnoreCertificateErrors,
        setOverrideCertificateErrors];
    "ServiceWorker" => P => [deliverPushMessage, disable, dispatchPeriodicSyncEvent,
        dispatchSyncEvent, enable, setForceUpdateOnPageLoad, skipWaiting, startWorker,
        stopAllWorkers, stopWorker, unregister, updateRegistration];
    "SmartCardEmulation" => P => [disable, enable, reportBeginTransactionResult,
        reportConnectResult, reportDataResult, reportError, reportEstablishContextResult,
        reportGetStatusChangeResult, reportListReadersResult, reportPlainResult,
        reportReleaseContextResult, reportStatusResult];
    "Storage" => P => [clearDataForOrigin, clearDataForStorageKey, clearTrustTokens,
        deleteStorageBucket, getStorageKey, getStorageKeyForFrame, getTrustTokens,
        getUsageAndQuota, overrideQuotaForOrigin, setStorageBucketTracking,
        trackCacheStorageForOrigin, trackCacheStorageForStorageKey, trackIndexedDBForOrigin,
        trackIndexedDBForStorageKey, untrackCacheStorageForOrigin,
        untrackCacheStorageForStorageKey, untrackIndexedDBForOrigin,
        untrackIndexedDBForStorageKey];
    "Storage" => R(Credential) => [clearCookies, getCookies, setCookies,
        clearPrivateVerificationTokens, deletePrivateVerificationToken,
        getPrivateVerificationTokens, getPrivateVerificationTokensIssuerConfigs,
        setPrivateVerificationTokensTracking];
    "Storage" => R(ProfileWide) => [runBounceTrackingMitigations];
    "SystemInfo" => R(BrowserTarget) => [getFeatureState, getInfo, getProcessInfo];
    "Target" => T(TargetOp::GetTargets) => [getTargets];
    "Target" => T(TargetOp::GetTargetInfo) => [getTargetInfo];
    "Target" => T(TargetOp::SetDiscoverTargets) => [setDiscoverTargets];
    "Target" => T(TargetOp::SetAutoAttach) => [setAutoAttach];
    "Target" => T(TargetOp::AttachToTarget) => [attachToTarget];
    "Target" => T(TargetOp::DetachFromTarget) => [detachFromTarget];
    "Target" => T(TargetOp::CreateTarget) => [createTarget];
    "Target" => T(TargetOp::CloseTarget) => [closeTarget];
    "Target" => T(TargetOp::GetBrowserContexts) => [getBrowserContexts];
    "Target" => R(ActivatesHiddenHost) => [activateTarget];
    "Target" => R(BrowserContexts) => [createBrowserContext, disposeBrowserContext];
    "Target" => R(BrowserTarget) => [attachToBrowserTarget, exposeDevToolsProtocol,
        getDevToolsTarget, openDevTools, setRemoteLocations];
    "Target" => R(NotYetSupported) => [autoAttachRelated, loadTarget];
    "Target" => R(NonFlatSession) => [sendMessageToTarget];
    "Tethering" => R(BrowserTarget) => [bind, unbind];
    "Tracing" => R(BrowserTarget) => [clone, end, flush, getCategories, getTrackEventDescriptor,
        recordClockSyncMarker, requestMemoryDump, start];
    "WebAudio" => P => [disable, enable, getRealtimeData];
    "WebAuthn" => P => [addCredential, addVirtualAuthenticator, clearCredentials, disable, enable,
        getCredential, getCredentials, removeCredential, removeVirtualAuthenticator,
        setAutomaticPresenceSimulation, setCredentialProperties, setResponseOverrideBits,
        setUserVerified];
    "WebMCP" => P => [cancelInvocation, disable, enable, invokeTool];
};

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::agent::protocol::Protocol;

    #[test]
    fn every_protocol_command_is_classified() {
        let protocol = Protocol::load();
        let unclassified: Vec<String> = protocol
            .commands()
            .map(|(name, _, _)| name)
            .filter(|name| class_of(name).is_none())
            .collect();
        assert!(
            unclassified.is_empty(),
            "classify these commands in agent/classify.rs: {unclassified:?}"
        );
    }

    #[test]
    fn table_names_only_real_commands_once() {
        let protocol = Protocol::load();
        let real: BTreeSet<String> = protocol.commands().map(|(name, _, _)| name).collect();
        let mut seen = BTreeSet::new();
        for (name, _) in COMMANDS {
            assert!(seen.insert(*name), "{name} is classified twice");
            assert!(real.contains(*name), "{name} is not in the pinned protocol");
        }
    }

    #[test]
    fn unknown_methods_fail_closed() {
        for method in [
            "",
            "Nope.nothing",
            "Runtime.evaluateX",
            "runtime.evaluate",
            "Runtime.",
        ] {
            for scope in [Scope::Browser, Scope::Page] {
                assert_eq!(
                    classify(method, scope),
                    Disposition::Refuse(Refusal::Unclassified),
                    "{method}"
                );
            }
        }
    }

    #[test]
    fn activation_is_refused_explicitly() {
        for method in ["Page.bringToFront", "Target.activateTarget"] {
            for scope in [Scope::Browser, Scope::Page] {
                assert_eq!(
                    classify(method, scope),
                    Disposition::Refuse(Refusal::ActivatesHiddenHost)
                );
            }
        }
    }

    #[test]
    fn credential_methods_are_refused() {
        for method in [
            "Network.getCookies",
            "Network.getAllCookies",
            "Network.setCookie",
            "Network.setCookies",
            "Network.clearBrowserCookies",
            "Storage.getCookies",
            "Storage.setCookies",
            "Page.deleteCookie",
        ] {
            assert_eq!(
                classify(method, Scope::Page),
                Disposition::Refuse(Refusal::Credential),
                "{method}"
            );
        }
        for method in ["Fetch.enable", "Fetch.continueRequest"] {
            assert_eq!(
                classify(method, Scope::Page),
                Disposition::Refuse(Refusal::Interception)
            );
        }
    }

    #[test]
    fn page_commands_need_a_page_session() {
        assert_eq!(
            classify("Runtime.evaluate", Scope::Browser),
            Disposition::Refuse(Refusal::NeedsPageSession)
        );
        assert_eq!(
            classify("Runtime.evaluate", Scope::Page),
            Disposition::Forward
        );
        assert_eq!(
            classify("DOM.setFileInputFiles", Scope::Page),
            Disposition::Upload(UploadOp::FileInput)
        );
        assert_eq!(
            classify("Emulation.setFocusEmulationEnabled", Scope::Page),
            Disposition::Virtual(VirtualOp::SetFocusEmulation)
        );
    }

    #[test]
    fn auto_attach_is_ours_at_browser_level_and_the_tabs_at_page_level() {
        assert_eq!(
            classify("Target.setAutoAttach", Scope::Browser),
            Disposition::Target(TargetOp::SetAutoAttach)
        );
        assert_eq!(
            classify("Target.setAutoAttach", Scope::Page),
            Disposition::Forward
        );
        assert_eq!(
            classify("Page.close", Scope::Page),
            Disposition::Target(TargetOp::PageClose)
        );
    }
}
