// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/update/tangent_updater_mac.h"

#import <AppKit/AppKit.h>

#include "base/functional/bind.h"
#include "base/test/task_environment.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::updater {
id SetUpdaterForTesting(Class updater_class, NSString* running = nil);
}

@protocol TestUpdateDriver <NSObject, NSMenuItemValidation>
- (void)installMenuIn:(NSMenu*)menu;
- (void)tangentToggleAutoDownload:(id)sender;
- (void)showUpdateFoundWithAppcastItem:(id)item
                                 state:(id)state
                                 reply:(void (^)(NSInteger))reply;
- (void)showDownloadDidReceiveExpectedContentLength:(uint64_t)length;
- (void)showDownloadDidReceiveDataOfLength:(uint64_t)length;
- (void)showDownloadDidStartExtractingUpdate;
- (void)showUpdaterError:(NSError*)error acknowledgement:(void (^)(void))ack;
- (void)showReadyToInstallAndRelaunch:(void (^)(NSInteger))reply;
- (void)showInstallingUpdateWithApplicationTerminated:(BOOL)terminated
                          retryTerminatingApplication:(void (^)(void))retry;
- (void)showUserInitiatedUpdateCheckWithCancellation:(void (^)(void))cancel;
- (void)showUpdateNotFoundWithError:(NSError*)error
                    acknowledgement:(void (^)(void))acknowledge;
- (void)tangentToggleAutoCheck:(id)sender;
- (NSString*)statusText;
- (void)dismissUpdateInstallation;
- (void)showUpdateInFocus;
- (void)tangentUpdateAction:(id)sender;
@end

@interface TestSparkle : NSObject
@property(nonatomic, weak) id<TestUpdateDriver> driver;
@property(nonatomic, copy) NSDictionary* httpHeaders;
@property(nonatomic) BOOL canCheckForUpdates;
@property(nonatomic) BOOL automaticallyDownloadsUpdates;
@property(nonatomic) BOOL automaticallyChecksForUpdates;
@property(nonatomic) NSInteger checks;
@property(nonatomic) BOOL showingUpdate;
@property(nonatomic) NSInteger stage;
@property(nonatomic) BOOL userInitiated;
@property(nonatomic, copy) NSString* versionString;
@property(nonatomic, copy) NSString* displayVersionString;
@property(nonatomic) NSInteger installs;
@property(nonatomic) NSInteger dismissals;
@property(nonatomic) NSInteger retries;
@end

namespace {
TestSparkle* sparkle;
}

@implementation TestSparkle
@synthesize driver = _driver;
@synthesize httpHeaders = _httpHeaders;
@synthesize canCheckForUpdates = _canCheckForUpdates;
@synthesize automaticallyDownloadsUpdates = _automaticallyDownloadsUpdates;
@synthesize automaticallyChecksForUpdates = _automaticallyChecksForUpdates;
@synthesize checks = _checks;
@synthesize showingUpdate = _showingUpdate;
@synthesize stage = _stage;
@synthesize userInitiated = _userInitiated;
@synthesize versionString = _versionString;
@synthesize displayVersionString = _displayVersionString;
@synthesize installs = _installs;
@synthesize dismissals = _dismissals;
@synthesize retries = _retries;

- (instancetype)initWithHostBundle:(NSBundle*)host
                 applicationBundle:(NSBundle*)application
                        userDriver:(id)driver
                          delegate:(id)delegate {
  if ((self = [super init])) {
    sparkle = self;
    _driver = driver;
    _automaticallyChecksForUpdates = YES;
    _automaticallyDownloadsUpdates = YES;
    _versionString = @"123";
    _displayVersionString = @"1.2";
  }
  return self;
}

- (BOOL)startUpdater:(NSError**)error {
  return YES;
}

- (void)checkForUpdates {
  ++_checks;
  // SPUUpdater.checkForUpdates only focuses an already visible offer.
  if (_showingUpdate) {
    if ([_driver respondsToSelector:@selector(showUpdateInFocus)]) {
      [_driver showUpdateInFocus];
    }
    return;
  }
  // With the earlier session dismissed and scheduling finished, a manual
  // check can instead resume the installer.
  _userInitiated = YES;
  _stage = 2;
  [_driver showUpdateFoundWithAppcastItem:self
                                    state:self
                                    reply:^(NSInteger choice) {
                                      [self recordChoice:choice];
                                    }];
}

- (void)recordChoice:(NSInteger)choice {
  if (choice == 1) {
    ++_installs;
  } else {
    EXPECT_EQ(2, choice);  // Dismiss, never Skip.
    ++_dismissals;
  }
}

- (void)showStagedUpdate {
  // After an automatic download SPUScheduledUpdateDriver resumes the
  // installer. SPUUIBasedUpdateDriver reports Installing, userInitiated=NO.
  _stage = 2;
  _userInitiated = NO;
  [_driver showUpdateFoundWithAppcastItem:self
                                    state:self
                                    reply:^(NSInteger choice) {
                                      [self recordChoice:choice];
                                    }];
  // SPUScheduledUpdateDriver.uiDriverDidShowUpdate enables focus, even
  // before Sparkle consumes the reply on the next main queue turn.
  _showingUpdate = YES;
  _canCheckForUpdates =
      [_driver respondsToSelector:@selector(showUpdateInFocus)];
}

// Complete Sparkle's asynchronous Dismiss and schedule-next-check probe.
// A pending choice, by contrast, keeps the scheduled session open.
- (void)finishDismissalIfNeeded {
  if (_dismissals) {
    [_driver dismissUpdateInstallation];
    _showingUpdate = NO;
    _canCheckForUpdates = YES;
  }
}
@end

namespace tangent::updater {
namespace {

class TangentUpdaterTest : public testing::Test {
 protected:
  void SetUp() override {
    ASSERT_TRUE(SetUpdaterForTesting(TestSparkle.class));
    subscription_ = ObserveNotice(base::BindRepeating(
        [](Notice* output, const Notice& notice) { *output = notice; },
        base::Unretained(&notice_)));
  }

  void TearDown() override {
    SetUpdaterForTesting(Nil);
    sparkle = nil;
    for (NSString* key in
         @[ @"TangentStagedUpdateNotice", @"TangentDismissedUpdateBuild",
            @"TangentInstallID" ]) {
      [NSUserDefaults.standardUserDefaults removeObjectForKey:key];
    }
  }

  void Press(std::string build, std::string action) {
    ActOnNotice(build, action);
    tasks_.RunUntilIdle();
  }

  base::test::TaskEnvironment tasks_{
      base::test::TaskEnvironment::MainThreadType::UI};
  Notice notice_;
  base::CallbackListSubscription subscription_;
};

TEST_F(TangentUpdaterTest, InstalledCloseClearsBothWindowsAndNextLaunch) {
  [sparkle showStagedUpdate];
  ASSERT_TRUE(SetUpdaterForTesting(TestSparkle.class, @"123"));
  Notice other;
  auto window = ObserveNotice(base::BindRepeating(
      [](Notice* output, const Notice& notice) { *output = notice; },
      base::Unretained(&other)));
  ASSERT_EQ("installed", other.phase);
  ASSERT_TRUE(other.sidebar_visible);
  Press("122", "acknowledge");
  EXPECT_TRUE(other.sidebar_visible);
  Press("123", "acknowledge");
  EXPECT_FALSE(other.sidebar_visible);
  EXPECT_FALSE(notice_.sidebar_visible);
  EXPECT_EQ("idle", notice_.phase);
  EXPECT_EQ(0, sparkle.checks);
  EXPECT_EQ(0, sparkle.installs);
  ASSERT_TRUE(SetUpdaterForTesting(TestSparkle.class, @"123"));
  auto late = ObserveNotice(base::BindRepeating(
      [](const Notice& notice) { EXPECT_FALSE(notice.sidebar_visible); }));
}

TEST_F(TangentUpdaterTest, CheckStartingBeforeQueuedCloseCannotResurrectInstalled) {
  [sparkle showStagedUpdate];
  ASSERT_TRUE(SetUpdaterForTesting(TestSparkle.class, @"123"));
  Notice other;
  auto window = ObserveNotice(base::BindRepeating(
      [](Notice* output, const Notice& notice) { *output = notice; },
      base::Unretained(&other)));
  ASSERT_EQ("installed", other.phase);
  ActOnNotice(other.build, "acknowledge");
  [sparkle.driver showUserInitiatedUpdateCheckWithCancellation:^{}];
  tasks_.RunUntilIdle();
  EXPECT_EQ("checking", other.phase);
  [sparkle.driver showUpdateNotFoundWithError:nil acknowledgement:^{}];
  EXPECT_EQ("up-to-date", notice_.phase);
  EXPECT_FALSE(other.sidebar_visible);
  EXPECT_FALSE(notice_.sidebar_visible);
  EXPECT_EQ(0, sparkle.installs);
}

TEST_F(TangentUpdaterTest, DismissedBuildStaysHiddenAcrossLaunchAndInstall) {
  [sparkle showStagedUpdate];
  Press("123", "dismiss");
  ASSERT_FALSE(notice_.sidebar_visible);
  ASSERT_TRUE(SetUpdaterForTesting(TestSparkle.class));
  [sparkle showStagedUpdate];
  EXPECT_FALSE(notice_.sidebar_visible);
  EXPECT_EQ("ready-on-quit", notice_.phase);
  ASSERT_TRUE(SetUpdaterForTesting(TestSparkle.class, @"123"));
  auto window = ObserveNotice(base::BindRepeating([](const Notice& notice) {
    EXPECT_EQ(notice.build == "124", notice.sidebar_visible);
  }));
  sparkle.versionString = @"124";
  [sparkle showStagedUpdate];
  EXPECT_TRUE(notice_.sidebar_visible);
  EXPECT_EQ(0, sparkle.installs);
}

TEST_F(TangentUpdaterTest, MenuDoesNotExposeBuildOrClaimInactiveDownloads) {
  sparkle.versionString = @"202612200655";
  [sparkle showStagedUpdate];
  EXPECT_FALSE([[sparkle.driver statusText] containsString:sparkle.versionString]);
  NSMenu* menu = [[NSMenu alloc] initWithTitle:@"Test"];
  [sparkle.driver installMenuIn:menu];
  NSMenuItem* downloads = [[menu itemAtIndex:2].submenu itemAtIndex:1];
  ASSERT_TRUE([sparkle.driver validateMenuItem:downloads]);
  EXPECT_EQ(NSControlStateValueOn, downloads.state);
  [sparkle.driver tangentToggleAutoCheck:nil];
  EXPECT_FALSE(notice_.automatic_checks);
  EXPECT_FALSE([sparkle.driver validateMenuItem:downloads]);
  EXPECT_EQ(NSControlStateValueOff, downloads.state);
  [sparkle.driver tangentToggleAutoDownload:nil];
  Press("202612200655", "disable-downloads");
  EXPECT_TRUE(sparkle.automaticallyDownloadsUpdates);
  [sparkle.driver tangentToggleAutoCheck:nil];
  EXPECT_TRUE([sparkle.driver validateMenuItem:downloads]);
  EXPECT_EQ(NSControlStateValueOn, downloads.state);
  EXPECT_TRUE(sparkle.automaticallyDownloadsUpdates);
}

TEST_F(TangentUpdaterTest, OldAcknowledgementCannotEraseANewerInstaller) {
  [sparkle showStagedUpdate];
  ASSERT_TRUE(SetUpdaterForTesting(TestSparkle.class, @"123"));
  ActOnNotice("123", "acknowledge");
  sparkle.versionString = @"124";
  [sparkle showStagedUpdate];
  tasks_.RunUntilIdle();
  EXPECT_EQ("ready-on-quit", notice_.phase);
  EXPECT_EQ("124", notice_.build);
  EXPECT_EQ(0, sparkle.installs);
  ASSERT_TRUE(SetUpdaterForTesting(TestSparkle.class, @"124"));
  auto window = ObserveNotice(base::BindRepeating([](const Notice& notice) {
    EXPECT_EQ("installed", notice.phase);
    EXPECT_EQ("124", notice.build);
    EXPECT_TRUE(notice.sidebar_visible);
  }));
}

TEST_F(TangentUpdaterTest, MenuAndWindowsFollowCheckAvailabilityAndRestart) {
  NSMenu* menu = [[NSMenu alloc] initWithTitle:@"Test"];
  [sparkle.driver installMenuIn:menu];
  NSMenuItem* action = [menu itemAtIndex:0];
  NSMenuItem* status = [menu itemAtIndex:1];
  ASSERT_FALSE([sparkle.driver validateMenuItem:action]);
  EXPECT_FALSE(status.enabled);
  sparkle.displayVersionString = sparkle.versionString;
  [sparkle.driver showUpdateFoundWithAppcastItem:sparkle
                                          state:sparkle
                                          reply:^(NSInteger choice) {
                                            [sparkle recordChoice:choice];
                                          }];
  EXPECT_EQ("available", notice_.phase);
  EXPECT_TRUE(notice_.version.empty());
  EXPECT_TRUE([action.title isEqualToString:@"Download Update"]);
  EXPECT_FALSE(notice_.can_check);
  Press("123", "download");
  EXPECT_EQ(0, sparkle.checks);
  sparkle.canCheckForUpdates = YES;
  EXPECT_TRUE(notice_.can_check);
  EXPECT_TRUE([sparkle.driver validateMenuItem:action]);
  Press("123", "disable-downloads");
  EXPECT_FALSE(notice_.automatic_downloads);
  Press("123", "enable-downloads");
  EXPECT_TRUE(notice_.automatic_downloads);
  [sparkle.driver tangentUpdateAction:action];
  EXPECT_EQ(1, sparkle.checks);
  ASSERT_EQ("ready-on-quit", notice_.phase);
  EXPECT_TRUE([action.title isEqualToString:@"Restart to Update"]);
  sparkle.canCheckForUpdates = NO;
  EXPECT_FALSE(notice_.can_check);
  EXPECT_TRUE([sparkle.driver validateMenuItem:action]);
  [sparkle.driver tangentUpdateAction:action];
  EXPECT_EQ(1, sparkle.installs);
  EXPECT_FALSE([sparkle.driver validateMenuItem:action]);
  [sparkle.driver showInstallingUpdateWithApplicationTerminated:NO
                                    retryTerminatingApplication:^{
                                      sparkle.retries += 1;
                                    }];
  EXPECT_TRUE([action.title isEqualToString:@"Retry Quit to Update"]);
  EXPECT_TRUE([sparkle.driver validateMenuItem:action]);
  [sparkle.driver tangentUpdateAction:action];
  EXPECT_EQ(1, sparkle.retries);
  EXPECT_FALSE([sparkle.driver validateMenuItem:action]);
}

TEST_F(TangentUpdaterTest, TransferDismissalKeepsProgressAndInstallerInAbout) {
  sparkle.userInitiated = YES;
  [sparkle.driver showUpdateFoundWithAppcastItem:sparkle
                                          state:sparkle
                                          reply:^(NSInteger choice) {
                                            EXPECT_EQ(1, choice);
                                          }];
  EXPECT_EQ(-1, notice_.percent);
  Press("123", "dismiss");
  [sparkle.driver showDownloadDidReceiveExpectedContentLength:200];
  [sparkle.driver showDownloadDidReceiveDataOfLength:94];
  EXPECT_EQ(47, notice_.percent);
  EXPECT_TRUE([[sparkle.driver statusText] containsString:@"47%"]);
  EXPECT_FALSE(notice_.sidebar_visible);
  [sparkle.driver showDownloadDidStartExtractingUpdate];
  EXPECT_EQ("preparing", notice_.phase);
  EXPECT_FALSE(notice_.sidebar_visible);
  [sparkle.driver showReadyToInstallAndRelaunch:^(NSInteger choice) {
    [sparkle recordChoice:choice];
  }];
  EXPECT_EQ("ready-on-quit", notice_.phase);
  EXPECT_FALSE(notice_.sidebar_visible);
  Press("123", "restart");
  EXPECT_EQ(1, sparkle.installs);
  NSError* failure = [NSError errorWithDomain:@"Fake" code:456
                                    userInfo:@{NSLocalizedDescriptionKey :
                                                   @"Chromium 456"}];
  [sparkle.driver showUpdaterError:failure acknowledgement:^{}];
  EXPECT_EQ("restart-failed", notice_.phase);
  EXPECT_FALSE(notice_.sidebar_visible);
  EXPECT_FALSE([[sparkle.driver statusText] containsString:@"456"]);
  EXPECT_FALSE([[sparkle.driver statusText] containsString:@"Chromium"]);
}

TEST_F(TangentUpdaterTest, ScheduledOfferIsNotANewCheck) {
  [sparkle showStagedUpdate];
  ASSERT_EQ("ready-on-quit", notice_.phase);
  ASSERT_EQ("123", notice_.build);
  Press("122", "restart");
  Press("123", "download");
  EXPECT_EQ(0, sparkle.installs);
  EXPECT_EQ(0, sparkle.checks);
  Press("123", "restart");
  EXPECT_EQ(1, sparkle.installs);
  EXPECT_EQ(0, sparkle.checks);
  EXPECT_EQ(0, sparkle.dismissals);
  EXPECT_EQ("restarting", notice_.phase);
  EXPECT_TRUE(notice_.sidebar_visible);
  EXPECT_EQ("123", notice_.build);
  Press("123", "restart");
  EXPECT_EQ(1, sparkle.installs);
}

TEST_F(TangentUpdaterTest, ReadyReplyWorksWhileChecksAreDisabled) {
  sparkle.userInitiated = YES;
  sparkle.stage = 0;
  // The initial Install reply starts the manual download.
  [sparkle.driver showUpdateFoundWithAppcastItem:sparkle
                                          state:sparkle
                                          reply:^(NSInteger choice) {
                                            EXPECT_EQ(1, choice);
                                          }];
  [sparkle.driver showReadyToInstallAndRelaunch:^(NSInteger choice) {
    [sparkle recordChoice:choice];
  }];
  ASSERT_EQ("ready-on-quit", notice_.phase);
  ASSERT_FALSE(sparkle.canCheckForUpdates);
  Press("123", "restart");
  EXPECT_EQ(1, sparkle.installs);
  EXPECT_EQ(0, sparkle.checks);
  EXPECT_EQ("restarting", notice_.phase);
}

TEST_F(TangentUpdaterTest, StillRunningIsNotAnotherReadyOffer) {
  [sparkle showStagedUpdate];
  [sparkle finishDismissalIfNeeded];
  [sparkle.driver tangentUpdateAction:nil];  // App menu.
  EXPECT_EQ(1, sparkle.installs);
  // AppInstaller sends stage 2 before the quit event. Cancellation can
  // leave the browser running indefinitely without another callback.
  [sparkle.driver showInstallingUpdateWithApplicationTerminated:NO
                                    retryTerminatingApplication:^{
                                      sparkle.retries += 1;
                                    }];
  EXPECT_EQ("waiting-for-quit", notice_.phase);
  EXPECT_TRUE(notice_.sidebar_visible);
  EXPECT_EQ("123", notice_.build);
  Press("123", "restart");  // A second window's old press.
  EXPECT_EQ(0, sparkle.retries);
  Press("123", "retry-quit");
  EXPECT_EQ(1, sparkle.retries);
  EXPECT_EQ("quit-requested", notice_.phase);
  Press("123", "retry-quit");
  EXPECT_EQ(1, sparkle.retries);
  EXPECT_EQ(0, sparkle.checks);
  EXPECT_EQ(1, sparkle.installs);
}

TEST_F(TangentUpdaterTest, SidebarDismissalKeepsTheSameOfferInAbout) {
  sparkle.versionString = @"202612200655";
  [sparkle showStagedUpdate];
  Press("202612200655", "dismiss");
  EXPECT_FALSE(notice_.sidebar_visible);
  EXPECT_EQ(0, sparkle.dismissals);
  EXPECT_EQ(0, sparkle.installs);
  Press("202612200655", "restart");
  EXPECT_EQ(1, sparkle.installs);
  EXPECT_EQ("restarting", notice_.phase);
  EXPECT_FALSE(notice_.sidebar_visible);
  [sparkle.driver showInstallingUpdateWithApplicationTerminated:YES
                                    retryTerminatingApplication:^{
                                      ADD_FAILURE() << "Already terminated";
                                    }];
  Press("202612200655", "retry-quit");
  EXPECT_EQ(0, sparkle.checks);
  EXPECT_EQ(1, sparkle.installs);
}

TEST_F(TangentUpdaterTest, SessionEndRetiresTheReply) {
  [sparkle showStagedUpdate];
  [sparkle.driver dismissUpdateInstallation];
  EXPECT_EQ("restart-failed", notice_.phase);
  EXPECT_TRUE(notice_.sidebar_visible);
  Press("123", "restart");
  EXPECT_EQ(0, sparkle.installs);
  EXPECT_EQ(0, sparkle.checks);
  sparkle.versionString = @"124";
  [sparkle showStagedUpdate];
  Press("123", "restart");
  EXPECT_EQ(0, sparkle.installs);
  Press("124", "restart");
  EXPECT_EQ(1, sparkle.installs);
}

}  // namespace
}  // namespace tangent::updater
