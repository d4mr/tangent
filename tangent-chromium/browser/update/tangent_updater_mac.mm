// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Tangent's Sparkle 2 bridge (docs/releases.md).
//
// Authorities:
//   * feed URL, public EdDSA key, verification policy: the signed outer
//     Info.plist (stamped once by tangent-chromium/packaging/stage-sparkle.py);
//   * automatic check / download preferences, last check date, staged update:
//     Sparkle's own SPUUpdater (its user defaults and installer);
//   * the install ID: this app's user defaults (kInstallId), written only by
//     InstallId() below;
//   * the visible phase: TangentUpdaterController, the one user driver.
// The menu is a projection computed from those on every validation.
//
// Sparkle is NEVER a load command. The browser process alone dlopens it from
// the outer app's Frameworks directory and reaches every class by name, as
// tangent_webkit_loader.mm does for WebKit. scripts/check-webkit-not-linked.sh
// and stage-sparkle.py verify keep it that way.

#include "tangent/browser/update/tangent_updater_mac.h"

#import <AppKit/AppKit.h>
#include <dlfcn.h>
#import <objc/runtime.h>

#include <string>
#include <utility>

#include "base/command_line.h"
#include "base/check_is_test.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/strings/sys_string_conversions.h"
#include "tangent/browser/tangent_switches.h"
#include "tangent/browser/update/tangent_update_policy.h"

@class TangentUpdaterController;

namespace tu = tangent::updater;

namespace {
char g_checkAvailabilityContext;
NSString* const kStagedNotice = @"TangentStagedUpdateNotice";
NSString* const kDismissedBuild = @"TangentDismissedUpdateBuild";
NSString* const kInstallId = @"TangentInstallID";

// The one place that reads or makes the install ID. Each channel has its own
// bundle identifier and so its own defaults and its own ID.
NSString* InstallId(NSUserDefaults* defaults) {
  NSString* stored = [defaults stringForKey:kInstallId];
  if (stored && tangent::updater::IsInstallId(base::SysNSStringToUTF8(stored))) {
    return stored;
  }
  // NSUUID makes random (version 4) UUIDs.
  NSString* made = NSUUID.UUID.UUIDString.lowercaseString;
  [defaults setObject:made forKey:kInstallId];
  return made;
}

auto& NoticeObservers() {
  static base::NoDestructor<base::RepeatingCallbackList<void(const tu::Notice&)>>
      observers;
  return *observers;
}

TangentUpdaterController* g_controller = nil;
tu::Notice CurrentNotice();

void PublishNotice() {
  const auto notice = CurrentNotice();
  NoticeObservers().Notify(notice);
}
}  // namespace

// Sparkle 2.11.0 API, declared locally so no Sparkle symbol is linked.
@protocol TangentSPUUpdater <NSObject>
- (instancetype)initWithHostBundle:(NSBundle*)hostBundle
                 applicationBundle:(NSBundle*)applicationBundle
                        userDriver:(id)userDriver
                          delegate:(id)delegate;
- (BOOL)startUpdater:(NSError**)error;
- (void)checkForUpdates;
@property(nonatomic, readonly) BOOL canCheckForUpdates;
@property(nonatomic) BOOL automaticallyChecksForUpdates;
@property(nonatomic) BOOL automaticallyDownloadsUpdates;
@property(nonatomic, readonly) NSDate* lastUpdateCheckDate;
@property(nonatomic, copy) NSDictionary<NSString*, NSString*>* httpHeaders;
@end

@protocol TangentSUAppcastItem <NSObject>
@property(nonatomic, readonly) NSString* displayVersionString;
@property(nonatomic, readonly) NSString* versionString;
@end

@protocol TangentSPUUserUpdateState <NSObject>
@property(nonatomic, readonly) NSInteger stage;
@property(nonatomic, readonly) BOOL userInitiated;
@end

@protocol TangentSUUpdatePermissionResponse <NSObject>
- (instancetype)initWithAutomaticUpdateChecks:(BOOL)automaticUpdateChecks
                            sendSystemProfile:(BOOL)sendSystemProfile;
@end

@interface TangentUpdaterController : NSObject <NSMenuItemValidation>
- (instancetype)initWithUpdaterClass:(Class)updaterClass
                       runningBuild:(NSString*)running
                           defaults:(NSUserDefaults*)defaults;
- (BOOL)start;
- (tu::Notice)notice;
- (void)performNoticeAction:(const std::string&)action
                   forBuild:(const std::string&)build;
@end

@implementation TangentUpdaterController {
  id<TangentSPUUpdater> _updater;
  Class _updaterClass;
  tu::Phase _phase;
  // One live Sparkle action for _release, either Install or retry quit.
  // Consume it before publishing so a second window cannot invoke it twice.
  void (^_restartAction)(void);
  NSString* _lastResult;
  NSDictionary* _release;
  NSString* _runningBuild;
  NSUserDefaults* _defaults;
  uint64_t _expectedLength;
  uint64_t _receivedLength;
  NSMenuItem* _actionItem;
  NSMenuItem* _statusItem;
  NSMenuItem* _settingsItem;
  NSMenuItem* _autoCheckItem;
  NSMenuItem* _autoDownloadItem;
  NSMenuItem* _separatorItem;
}

- (instancetype)initWithUpdaterClass:(Class)updaterClass
                       runningBuild:(NSString*)running
                           defaults:(NSUserDefaults*)defaults {
  if ((self = [super init])) {
    _updaterClass = updaterClass;
    _phase = tu::Phase::kIdle;
    _lastResult = @"Not checked yet";
    _runningBuild = [running copy];
    _defaults = defaults;
  }
  return self;
}

- (BOOL)start {
  // Sparkle validates that the driver/delegate conform to its protocols in
  // debug builds; adopt them by name now that the framework is loaded.
  if (Protocol* driver = objc_getProtocol("SPUUserDriver")) {
    class_addProtocol([self class], driver);
  }
  if (Protocol* delegate = objc_getProtocol("SPUUpdaterDelegate")) {
    class_addProtocol([self class], delegate);
  }
  NSBundle* bundle = [NSBundle mainBundle];
  _updater = [(id<TangentSPUUpdater>)[_updaterClass alloc]
      initWithHostBundle:bundle
       applicationBundle:bundle
              userDriver:self
                delegate:self];
  // Lets the update service count copies without looking at addresses.
  _updater.httpHeaders = @{@(tu::kInstallIdHeader) : InstallId(_defaults)};
  NSError* error = nil;
  if (!_updater || ![_updater startUpdater:&error]) {
    LOG(ERROR) << "tangent: Sparkle updater did not start: "
               << base::SysNSStringToUTF8(error.localizedDescription ?: @"?");
    _updater = nil;
    return NO;
  }
  // The scheduled session may still be closing when the offer arrives.
  // Use Sparkle's availability notification, never a guessed delay.
  [(NSObject*)_updater addObserver:self
                        forKeyPath:@"canCheckForUpdates"
                           options:0
                           context:&g_checkAvailabilityContext];
  [self installMenuIn:NSApp.mainMenu.itemArray.firstObject.submenu];
  return YES;
}

- (void)dealloc {
  [(NSObject*)_updater removeObserver:self
                           forKeyPath:@"canCheckForUpdates"
                              context:&g_checkAvailabilityContext];
}

- (void)observeValueForKeyPath:(NSString*)keyPath
                      ofObject:(id)object
                        change:(NSDictionary*)change
                       context:(void*)context {
  if (context == &g_checkAvailabilityContext) {
    if (self == g_controller) {
      PublishNotice();
    }
    return;
  }
  [super observeValueForKeyPath:keyPath
                       ofObject:object
                         change:change
                        context:context];
}

#pragma mark - Phase (the one visible state)

// A check can temporarily cover a completion. Only the staged record and
// the running bundle identify the completion a window can acknowledge.
- (NSDictionary*)installedNotice {
  NSDictionary* staged = [_defaults dictionaryForKey:kStagedNotice];
  if ([staged[@"build"] isKindOfClass:NSString.class] &&
      [staged[@"version"] isKindOfClass:NSString.class] &&
      tu::InstalledStagedBuild(base::SysNSStringToUTF8(_runningBuild ?: @""),
                               base::SysNSStringToUTF8(staged[@"build"]))) {
    return staged;
  }
  return nil;
}

- (tu::Notice)notice {
  NSDictionary* installed =
      (_phase == tu::Phase::kIdle || _phase == tu::Phase::kUpToDate)
          ? [self installedNotice]
          : nil;
  const bool downloading = _phase == tu::Phase::kDownloading;
  const bool offer = _phase == tu::Phase::kAvailable || downloading ||
                     _phase == tu::Phase::kPreparing ||
                     tu::HasStagedSession(_phase) ||
                     _phase == tu::Phase::kRestartFailed;
  NSDictionary* item = installed ?: (offer ? _release : nil);
  NSString* dismissed = [_defaults stringForKey:kDismissedBuild];
  return {installed ? "installed" : tu::PhaseName(_phase),
          base::SysNSStringToUTF8(item[@"build"] ?: @""),
          base::SysNSStringToUTF8(item[@"version"] ?: @""),
          static_cast<bool>(_updater.automaticallyChecksForUpdates),
          static_cast<bool>(_updater.automaticallyDownloadsUpdates),
          item && ![item[@"build"] isEqualToString:dismissed],
          downloading ? tu::DownloadPercent(_receivedLength, _expectedLength)
                      : -1,
          static_cast<bool>(_updater.canCheckForUpdates)};
}

- (void)performNoticeAction:(const std::string&)action
                   forBuild:(const std::string&)build {
  if (action == "acknowledge") {
    NSDictionary* installed = [self installedNotice];
    const auto target = base::SysNSStringToUTF8(installed[@"build"] ?: @"");
    if (tu::MatchesNoticeAction("installed", target, build, action)) {
      [_defaults removeObjectForKey:kStagedNotice];
      PublishNotice();
    }
    return;
  }
  const auto current = [self notice];
  if (!tu::MatchesNoticeAction(current.phase, current.build, build, action)) {
    return;
  }
  if (action == "enable-downloads" || action == "disable-downloads") {
    if (current.automatic_downloads != (action == "enable-downloads")) {
      [self tangentToggleAutoDownload:nil];
    }
  } else if (action == "dismiss") {
    [_defaults setObject:_release[@"build"] forKey:kDismissedBuild];
    PublishNotice();
  } else {
    // The same validation and Sparkle session as the application menu.
    [self tangentUpdateAction:nil];
  }
}

- (void)setPhase:(tu::Phase)phase result:(NSString*)result {
  _phase = phase;
  if (!tu::OffersRestart(phase) && phase != tu::Phase::kWaitingForQuit) {
    _restartAction = nil;
  }
  if (tu::OffersRestart(phase) && _release) {
    // Remember the staged target. The next launch must match it exactly.
    [_defaults setObject:_release forKey:kStagedNotice];
  }
  if (result) {
    _lastResult = [result copy];
  }
  [self refreshMenu];
  PublishNotice();
}

#pragma mark - Menu projection

- (void)installMenuIn:(NSMenu*)appMenu {
  if (!appMenu || _actionItem) {
    return;
  }
  NSInteger aboutIndex = -1;
  for (NSInteger i = 0; i < appMenu.numberOfItems; ++i) {
    if ([appMenu itemAtIndex:i].action ==
        @selector(orderFrontStandardAboutPanel:)) {
      aboutIndex = i;
      break;
    }
  }
  NSInteger index = aboutIndex >= 0 ? aboutIndex + 1 : 0;

  _actionItem = [[NSMenuItem alloc] initWithTitle:@"Check for Updates…"
                                           action:@selector(tangentUpdateAction:)
                                    keyEquivalent:@""];
  _actionItem.target = self;
  _statusItem = [[NSMenuItem alloc] initWithTitle:@""
                                           action:nil
                                    keyEquivalent:@""];
  _statusItem.enabled = NO;
  _autoCheckItem =
      [[NSMenuItem alloc] initWithTitle:@"Automatically Check for Updates"
                                 action:@selector(tangentToggleAutoCheck:)
                          keyEquivalent:@""];
  _autoCheckItem.target = self;
  _autoDownloadItem =
      [[NSMenuItem alloc] initWithTitle:@"Automatically Download Updates"
                                 action:@selector(tangentToggleAutoDownload:)
                          keyEquivalent:@""];
  _autoDownloadItem.target = self;
  NSMenu* settings = [[NSMenu alloc] initWithTitle:@"Update Settings"];
  [settings addItem:_autoCheckItem];
  [settings addItem:_autoDownloadItem];
  _settingsItem = [[NSMenuItem alloc] initWithTitle:@"Update Settings"
                                             action:nil
                                      keyEquivalent:@""];
  _settingsItem.submenu = settings;
  _separatorItem = [NSMenuItem separatorItem];

  [appMenu insertItem:_actionItem atIndex:index];
  [appMenu insertItem:_statusItem atIndex:index + 1];
  [appMenu insertItem:_settingsItem atIndex:index + 2];
  [appMenu insertItem:_separatorItem atIndex:index + 3];
  [self refreshMenu];
}

- (NSString*)statusText {
  NSDictionary* info = [NSBundle mainBundle].infoDictionary;
  NSString* channel = info[@"TangentUpdateChannel"];
  NSString* version = info[@"CFBundleShortVersionString"];
  NSMutableString* title = [@"Tangent" mutableCopy];
  if (version.length) {
    [title appendFormat:@" %@", version];
  }
  if (channel.length) {
    [title appendFormat:@" · %@", channel.capitalizedString];
  }
  NSString* detail = _lastResult;
  if (_phase == tu::Phase::kDownloading && _expectedLength > 0) {
    detail = [NSString stringWithFormat:@"Downloading %d%%",
        tu::DownloadPercent(_receivedLength, _expectedLength)];
  }
  [title appendFormat:@" · %@", detail];
  return title;
}

- (void)refreshMenu {
  if (!_actionItem) {
    return;
  }
  if (_phase == tu::Phase::kWaitingForQuit) {
    _actionItem.title = @"Retry Quit to Update";
  } else if (_phase == tu::Phase::kAvailable) {
    _actionItem.title = @"Download Update";
  } else {
    _actionItem.title = tu::HasStagedSession(_phase) ? @"Restart to Update"
                                                       : @"Check for Updates…";
  }
  _statusItem.title = [self statusText];
}

- (BOOL)validateMenuItem:(NSMenuItem*)item {
  if (item == _actionItem) {
    [self refreshMenu];
    return _restartAction || tu::OffersCheck(_phase, _updater.canCheckForUpdates);
  }
  if (item == _autoCheckItem) {
    item.state = _updater.automaticallyChecksForUpdates
                     ? NSControlStateValueOn
                     : NSControlStateValueOff;
    return YES;
  }
  if (item == _autoDownloadItem) {
    const auto notice = [self notice];
    item.state = notice.automatic_checks && notice.automatic_downloads
                     ? NSControlStateValueOn
                     : NSControlStateValueOff;
    return notice.automatic_checks;
  }
  return YES;
}

- (void)tangentUpdateAction:(id)sender {
  if (_restartAction) {
    void (^action)(void) = _restartAction;
    if (_phase == tu::Phase::kWaitingForQuit) {
      // AppInstaller retries the quit event without another stage 2 callback.
      [self setPhase:tu::Phase::kQuitRequested
              result:@"Quit requested again. Quit Tangent to finish updating."];
    } else {
      [self setPhase:tu::Phase::kRestarting result:@"Restarting to update"];
    }
    action();
    return;
  }
  [self checkForUpdateIfAllowed];
}

- (void)checkForUpdateIfAllowed {
  if (tu::OffersCheck(_phase, _updater.canCheckForUpdates)) {
    if (_phase == tu::Phase::kAvailable) {
      // A download resumes the offer by rechecking its appcast. Keep the
      // same target visible while Sparkle obtains the content length.
      _receivedLength = _expectedLength = 0;
      [self setPhase:tu::Phase::kDownloading result:@"Starting download…"];
    }
    [_updater checkForUpdates];
  }
}

- (void)tangentToggleAutoCheck:(id)sender {
  _updater.automaticallyChecksForUpdates = !_updater.automaticallyChecksForUpdates;
  PublishNotice();
}

- (void)tangentToggleAutoDownload:(id)sender {
  if (!_updater.automaticallyChecksForUpdates) {
    return;
  }
  _updater.automaticallyDownloadsUpdates = !_updater.automaticallyDownloadsUpdates;
  PublishNotice();
}

#pragma mark - SPUUserDriver

- (void)showUpdatePermissionRequest:(id)request
                              reply:(void (^)(id))reply {
  // Packaging sets SUEnableAutomaticChecks, so this is a fallback only.
  Class responseClass = NSClassFromString(@"SUUpdatePermissionResponse");
  reply([(id<TangentSUUpdatePermissionResponse>)[responseClass alloc]
      initWithAutomaticUpdateChecks:YES
                  sendSystemProfile:NO]);
}

- (void)showUserInitiatedUpdateCheckWithCancellation:(void (^)(void))cancellation {
  if (_phase != tu::Phase::kDownloading) {
    [self setPhase:tu::Phase::kChecking result:@"Checking…"];
  }
}

- (void)showUpdateFoundWithAppcastItem:(id<TangentSUAppcastItem>)item
                                 state:(id<TangentSPUUserUpdateState>)state
                                 reply:(void (^)(NSInteger))reply {
  NSString* build = [item.versionString copy] ?: @"";
  NSString* version = item.displayVersionString;
  // Sparkle can fall back to the build when the short version is absent.
  _release = @{
    @"build" : build,
    @"version" : [version isEqualToString:build] ? @"" : (version ?: @""),
  };
  tu::FoundStage stage = static_cast<tu::FoundStage>(state.stage);
  switch (tu::ActionForFoundUpdate(stage, state.userInitiated)) {
    case tu::FoundAction::kOfferRestart:
      [self offerRestartWithReply:reply];
      return;
    case tu::FoundAction::kDownload:
      _receivedLength = _expectedLength = 0;
      if (stage == tu::FoundStage::kDownloaded) {
        [self setPhase:tu::Phase::kPreparing result:@"Preparing update…"];
      } else {
        [self setPhase:tu::Phase::kDownloading result:@"Downloading update…"];
      }
      reply(static_cast<NSInteger>(tu::Choice::kInstall));
      return;
    case tu::FoundAction::kDismiss:
      [self setPhase:tu::Phase::kAvailable
              result:@"Update available"];
      reply(static_cast<NSInteger>(tu::Choice::kDismiss));
      return;
  }
}

- (void)offerRestartWithReply:(void (^)(NSInteger))reply {
  // Sparkle keeps the installer alive for normal quit while the user decides.
  // Dismissing here would discard the install reply. A fresh check may only
  // focus the existing session or be unavailable altogether.
  _restartAction = ^{
    reply(static_cast<NSInteger>(tu::Choice::kInstall));
  };
  [self setPhase:tu::Phase::kReadyOnQuit
          result:@"Update ready. Installs on quit."];
}

- (void)showUpdateReleaseNotesWithDownloadData:(id)downloadData {
}

- (void)showUpdateReleaseNotesFailedToDownloadWithError:(NSError*)error {
}

- (void)showUpdateNotFoundWithError:(NSError*)error
                    acknowledgement:(void (^)(void))acknowledgement {
  [self setPhase:tu::Phase::kUpToDate result:@"Up to date"];
  acknowledgement();
}

- (void)showUpdaterError:(NSError*)error
         acknowledgement:(void (^)(void))acknowledgement {
  LOG(WARNING) << "tangent: update failed: "
               << base::SysNSStringToUTF8(error.localizedDescription ?: @"?");
  const auto phase = tu::HasStagedSession(_phase) ? tu::Phase::kRestartFailed
                                                  : tu::Phase::kError;
  [self setPhase:phase
          result:phase == tu::Phase::kRestartFailed
                     ? @"Update interrupted. Check for updates again."
                     : @"Update failed. Try again."];
  acknowledgement();
}

- (void)showDownloadInitiatedWithCancellation:(void (^)(void))cancellation {
  _expectedLength = 0;
  _receivedLength = 0;
  [self setPhase:tu::Phase::kDownloading result:@"Downloading update…"];
}

- (void)showDownloadDidReceiveExpectedContentLength:(uint64_t)length {
  if (_phase == tu::Phase::kDownloading && _expectedLength != length) {
    _expectedLength = length;
    [self refreshMenu];
    PublishNotice();
  }
}

- (void)showDownloadDidReceiveDataOfLength:(uint64_t)length {
  if (_phase != tu::Phase::kDownloading) {
    return;
  }
  const int previous = tu::DownloadPercent(_receivedLength, _expectedLength);
  _receivedLength += length;
  if (previous != tu::DownloadPercent(_receivedLength, _expectedLength)) {
    [self refreshMenu];
    PublishNotice();
  }
}

- (void)showDownloadDidStartExtractingUpdate {
  [self setPhase:tu::Phase::kPreparing result:@"Preparing update…"];
}

- (void)showExtractionReceivedProgress:(double)progress {
}

- (void)showReadyToInstallAndRelaunch:(void (^)(NSInteger))reply {
  [self offerRestartWithReply:reply];
}

- (void)showInstallingUpdateWithApplicationTerminated:(BOOL)terminated
                          retryTerminatingApplication:
                              (void (^)(void))retryTerminatingApplication {
  if (terminated) {
    [self setPhase:tu::Phase::kRestarting result:@"Installing update"];
    return;
  }
  // This callback precedes the quit event. A cancelled quit sends no
  // further callback, so keep instructions and an explicit retry visible.
  _restartAction = [retryTerminatingApplication copy];
  [self setPhase:tu::Phase::kWaitingForQuit
          result:@"Waiting for Tangent to quit. Retry if you cancelled."];
}

- (void)showUpdateInstalledAndRelaunched:(BOOL)relaunched
                         acknowledgement:(void (^)(void))acknowledgement {
  [self setPhase:tu::Phase::kIdle result:@"Updated"];
  acknowledgement();
}

- (void)dismissUpdateInstallation {
  if (tu::HasStagedSession(_phase)) {
    [self setPhase:tu::Phase::kRestartFailed
            result:@"Update interrupted. Check for updates again."];
    return;
  }
  if (_phase == tu::Phase::kChecking || _phase == tu::Phase::kDownloading ||
      _phase == tu::Phase::kPreparing) {
    // Idle has no running operation. Retiring the phase must also
    // retire the progress message used by the application menu.
    [self setPhase:tu::Phase::kIdle result:@"Update interrupted"];
  }
}

#pragma mark - SPUUpdaterDelegate

- (void)updater:(id)updater
    didFinishUpdateCycleForUpdateCheck:(NSInteger)updateCheck
                                 error:(NSError*)error {
  [self refreshMenu];
  PublishNotice();
}

@end

namespace {
tu::Notice CurrentNotice() {
  return g_controller ? [g_controller notice] : tu::Notice{};
}
}  // namespace

namespace tangent::updater {

namespace {

bool IsTestOrDevLaunch(const base::CommandLine& command_line) {
  // run-tangent.sh, snapshots and browser tests all pass at least one.
  static const char* const kDevSwitches[] = {
      "test-type",
      "user-data-dir",
      "use-mock-keychain",
      "remote-debugging-port",
      tangent::switches::kTangentDylib,
      tangent::switches::kTangentTestInput,
      tangent::switches::kTangentStrictSurfaces,
  };
  for (const char* name : kDevSwitches) {
    if (command_line.HasSwitch(name)) {
      return true;
    }
  }
  return false;
}

bool PlistBool(NSDictionary* info, NSString* key) {
  id value = info[key];
  return [value isKindOfClass:[NSNumber class]] && [value boolValue];
}

std::string PlistString(NSDictionary* info, NSString* key) {
  id value = info[key];
  return [value isKindOfClass:[NSString class]]
             ? base::SysNSStringToUTF8(value)
             : std::string();
}

NSString* FrameworkPath() {
  return [[NSBundle mainBundle].privateFrameworksPath
      stringByAppendingPathComponent:@"Sparkle.framework"];
}

void StartOnce() {
  const base::CommandLine& command_line =
      *base::CommandLine::ForCurrentProcess();
  NSDictionary* info = [NSBundle mainBundle].infoDictionary;
  NSBundle* framework = [NSBundle bundleWithPath:FrameworkPath()];

  LaunchFacts facts;
  facts.has_process_type = command_line.HasSwitch("type");
  facts.test_or_dev_launch = IsTestOrDevLaunch(command_line);
  facts.bundle_id = base::SysNSStringToUTF8([NSBundle mainBundle].bundleIdentifier ?: @"");
  facts.framework_present = framework != nil;
  facts.framework_version =
      PlistString(framework.infoDictionary, @"CFBundleShortVersionString");
  facts.feed_url = PlistString(info, @"SUFeedURL");
  facts.public_ed_key = PlistString(info, @"SUPublicEDKey");
  facts.verify_before_extraction =
      PlistBool(info, @"SUVerifyUpdateBeforeExtraction");
  facts.require_signed_feed = PlistBool(info, @"SURequireSignedFeed");
  facts.require_feed_bundle_id =
      PlistBool(info, @"SURequireFeedBundleIdentifier");

  Refusal refusal = EvaluateLaunch(facts);
  if (refusal != Refusal::kNone) {
    // An unopted package or dev build is the normal case: no log noise
    // unless the bundle was half configured.
    if (facts.framework_present || !facts.feed_url.empty()) {
      LOG(WARNING) << "tangent: updater disabled: " << RefusalName(refusal);
    }
    return;
  }

  NSString* binary = framework.executablePath;
  if (!binary || !dlopen(binary.fileSystemRepresentation,
                         RTLD_LAZY | RTLD_LOCAL)) {
    const char* reason = binary ? dlerror() : nullptr;
    LOG(ERROR) << "tangent: could not load Sparkle: "
               << (reason ? reason : "no executable");
    return;
  }
  Class updater_class = NSClassFromString(@"SPUUpdater");
  if (!updater_class || !NSClassFromString(@"SUUpdatePermissionResponse")) {
    LOG(ERROR) << "tangent: this Sparkle lacks SPUUpdater";
    return;
  }
  TangentUpdaterController* controller =
      [[TangentUpdaterController alloc]
          initWithUpdaterClass:updater_class
                  runningBuild:info[@"CFBundleVersion"]
                      defaults:NSUserDefaults.standardUserDefaults];
  if ([controller start]) {
    g_controller = controller;
    PublishNotice();
  }
}

}  // namespace

void StartBrowserUpdater() {
  static bool requested = false;
  if (requested) {
    return;
  }
  requested = true;
  // -initMenuState runs inside AppKit's launch sequence, before the main menu
  // is final.
  // The main queue drains only after AppKit's launch sequence returns, on
  // this same (browser main) thread, so the app menu is final by then.
  dispatch_async(dispatch_get_main_queue(), ^{
    StartOnce();
  });
}

base::CallbackListSubscription ObserveNotice(
    base::RepeatingCallback<void(const Notice&)> observer) {
  if (g_controller) {
    observer.Run([g_controller notice]);
  }
  return NoticeObservers().Add(std::move(observer));
}

void ActOnNotice(std::string build, std::string action) {
  // Return from the UI callback before potentially entering a quit loop.
  dispatch_async(dispatch_get_main_queue(), ^{
    [g_controller performNoticeAction:action forBuild:build];
  });
}

// Keep the real controller, observers and main-queue action gateway. Browser
// tests supply a private suite shared only by a PRE_ pair.
id SetUpdaterForTesting(Class updater_class, NSString* running,
                        NSUserDefaults* defaults) {
  CHECK_IS_TEST();
  g_controller = nil;
  if (updater_class) {
    auto* controller =
        [[TangentUpdaterController alloc] initWithUpdaterClass:updater_class
                                                 runningBuild:running
                                                     defaults:defaults];
    if ([controller start]) {
      g_controller = controller;
    }
  }
  PublishNotice();
  return g_controller;
}

#if defined(TANGENT_UPDATER_TEST)
id SetUpdaterForTesting(Class updater_class, NSString* running) {
  return SetUpdaterForTesting(updater_class, running,
                              NSUserDefaults.standardUserDefaults);
}
#endif

bool IsBrowserUpdaterActive() {
  return g_controller != nil;
}

}  // namespace tangent::updater
