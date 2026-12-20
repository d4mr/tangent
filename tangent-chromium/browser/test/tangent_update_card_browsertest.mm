// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

#include <dlfcn.h>

#include "base/task/single_thread_task_runner.h"
#include "tangent/browser/ui/views/tangent_keyboard_panes.h"
#include "tangent/browser/update/tangent_updater_mac.h"
#include "ui/base/ime/input_method.h"
#include "ui/views/focus/focus_manager.h"

namespace tangent::updater {
id SetUpdaterForTesting(Class updater_class,
                        NSString* running,
                        NSUserDefaults* defaults);
}

@interface CardSparkle : NSObject
@property(nonatomic, copy) NSDictionary* httpHeaders;
@property(nonatomic) BOOL automaticallyChecksForUpdates;
@property(nonatomic) BOOL automaticallyDownloadsUpdates;
@property(nonatomic) BOOL canCheckForUpdates;
@end

@implementation CardSparkle
@synthesize httpHeaders = _httpHeaders;
@synthesize automaticallyChecksForUpdates = _automaticallyChecksForUpdates;
@synthesize automaticallyDownloadsUpdates = _automaticallyDownloadsUpdates;
@synthesize canCheckForUpdates = _canCheckForUpdates;
- (instancetype)initWithHostBundle:(NSBundle*)host
                 applicationBundle:(NSBundle*)application
                        userDriver:(id)driver
                          delegate:(id)delegate {
  if ((self = [super init])) {
    _canCheckForUpdates = YES;
    _automaticallyChecksForUpdates = YES;
  }
  return self;
}
- (BOOL)startUpdater:(NSError**)error {
  return YES;
}
@end

namespace tangent::presentation_test {
namespace {
NSString* const kDismiss = @"Dismiss update notice";
NSString* const kNotes = @"Tangent updated. Release notes";
NSString* const kStaged = @"TangentStagedUpdateNotice";
const char kUrl[] = "https://tangent.place/release-notes/";

id Find(id node, NSString* label, int depth = 0) {
  if (depth > 64 || ![node respondsToSelector:@selector(accessibilityRole)] ||
      ![node respondsToSelector:@selector(accessibilityChildren)]) {
    return nil;
  }
  if ([[node accessibilityLabel] isEqual:label] ||
      [[node accessibilityTitle] isEqual:label]) {
    return node;
  }
  for (id child in [node accessibilityChildren]) {
    if (id match = Find(child, label, depth + 1)) {
      return match;
    }
  }
  return nil;
}

// Keep pumping AppKit and the compositor between every input edge.
void Frames(int ms = 200) {
  base::RunLoop loop;
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE, loop.QuitClosure(), base::Milliseconds(ms));
  loop.Run();
}

class TangentUpdateCardTest : public TangentWorkspacePresentationTest {
 protected:
  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    host_resolver()->AddRule("*", "127.0.0.1");
    const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
    host_ = AddBoundSpace(space);
    ASSERT_TRUE(host_);
    auto tab =
        AddTab(host_, true, GURL("data:text/html,<title>Welcome</title>"));
    SelectSpace(space);
    SelectTab(tab);
    window_ = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    // Like the owned-surfaces test, permit the first click while our
    // offscreen application is inactive. Never move the hardware cursor.
    level_ = window_.level;
    window_.level = NSFloatingWindowLevel;
    [window_ orderFront:nil];
    auto dir = browser()->GetProfile()->GetPath().DirName().BaseName();
    suite_ = [@"tangent_browser_tests.update."
        stringByAppendingString:base::SysUTF8ToNSString(dir.AsUTF8Unsafe())];
    defaults_ = [[NSUserDefaults alloc] initWithSuiteName:suite_];
    ASSERT_TRUE(defaults_);
  }

  void TearDownOnMainThread() override {
    updater::SetUpdaterForTesting(Nil, nil, nil);
    if (!persist_ || HasFailure()) {
      [defaults_ removePersistentDomainForName:suite_];
    }
    [defaults_ synchronize];
    window_.level = level_;
    host_ = nullptr;
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }

  void Start(bool relaunch = false) {
    if (!relaunch) {
      [defaults_ removePersistentDomainForName:suite_];
      [defaults_ setObject:@"first launch" forKey:@"marker"];
      [defaults_ setObject:@{@"build" : @"123", @"version" : @"1.2"}
                    forKey:kStaged];
    } else {
      ASSERT_TRUE([[defaults_ stringForKey:@"marker"] isEqual:@"first launch"]);
    }
    ASSERT_TRUE(
        updater::SetUpdaterForTesting(CardSparkle.class, @"123", defaults_));
    ASSERT_TRUE(base::test::RunUntil([&] {
      return Find(window_, relaunch ? @"Address" : kDismiss) != nil;
    }));
    Frames(400);
  }

  void Save(NSString* state) {
    NSString* prefix =
        NSProcessInfo.processInfo.environment[@"TANGENT_UPDATE_CAPTURE"];
    if (!prefix || !state) {
      return;
    }
    using Capture = CGImageRef (*)(CGRect, CGWindowListOption, CGWindowID,
                                   CGWindowImageOption);
    auto capture = reinterpret_cast<Capture>(
        dlsym(RTLD_DEFAULT, "CGWindowListCreateImage"));
    ASSERT_TRUE(capture);
    CGImageRef image =
        capture(CGRectNull, kCGWindowListOptionIncludingWindow,
                window_.windowNumber, kCGWindowImageBoundsIgnoreFraming);
    ASSERT_TRUE(image);
    NSBitmapImageRep* rep = [[NSBitmapImageRep alloc] initWithCGImage:image];
    CGImageRelease(image);
    NSString* path = [NSString stringWithFormat:@"%@-%@.png", prefix, state];
    EXPECT_TRUE([[rep representationUsingType:NSBitmapImageFileTypePNG
                                   properties:@{}] writeToFile:path
                                                    atomically:YES]);
  }

  void Click(NSString* label, NSString* shot) {
    id control = Find(window_, label);
    ASSERT_TRUE(control) << base::SysNSStringToUTF8(label);
    NSRect rect = [control accessibilityFrame];
    ASSERT_FALSE(NSIsEmptyRect(rect));
    NSPoint screen = NSMakePoint(NSMidX(rect), NSMidY(rect));
    if ([label isEqual:kNotes]) {
      // Aim at the words in the lower line of the two-line link.
      screen = NSMakePoint(NSMinX(rect) + 76, NSMinY(rect) + 17);
    }
    ASSERT_TRUE(NSPointInRect(screen, rect));
    NSPoint point = [window_ convertPointFromScreen:screen];
    NSView* hit = [window_.contentView
        hitTest:[window_.contentView.superview convertPoint:point
                                                   fromView:nil]];
    ASSERT_TRUE(hit);
    LOG(INFO) << base::SysNSStringToUTF8(
        [NSString stringWithFormat:@"%@ %@, window point %@ hit %@", label,
                                   NSStringFromRect(rect),
                                   NSStringFromPoint(point), hit.className]);
    auto event = [&](NSEventType type) {
      return [NSEvent mouseEventWithType:type
                                location:point
                           modifierFlags:0
                               timestamp:NSProcessInfo.processInfo.systemUptime
                            windowNumber:window_.windowNumber
                                 context:nil
                             eventNumber:1
                              clickCount:type == NSEventTypeMouseMoved ? 0 : 1
                                pressure:1];
    };
    [hit mouseMoved:event(NSEventTypeMouseMoved)];
    Frames();
    EXPECT_TRUE([NSCursor.currentCursor isEqual:NSCursor.pointingHandCursor])
        << base::SysNSStringToUTF8(label) << " cursor "
        << base::SysNSStringToUTF8(NSCursor.currentCursor.description);
    Save([shot stringByAppendingString:@"-hover"]);
    [NSApp sendEvent:event(NSEventTypeLeftMouseDown)];
    Frames();
    Save([shot stringByAppendingString:@"-pressed"]);
    [NSApp sendEvent:event(NSEventTypeLeftMouseUp)];
    Frames(400);
  }

  void ExpectNotes() {
    EXPECT_EQ(host_->tab_strip_model()->count(), 2);
    ASSERT_TRUE(view_->EffectiveActiveWebContents());
    EXPECT_EQ(view_->EffectiveActiveWebContents()->GetVisibleURL(), GURL(kUrl));
    EXPECT_TRUE(Find(window_, kDismiss));
    EXPECT_TRUE([defaults_ dictionaryForKey:kStaged]);
  }

  void Key(ui::KeyboardCode code) {
    ui::KeyEvent key(ui::EventType::kKeyPressed, code, ui::EF_NONE,
                     base::TimeTicks::Now());
    std::ignore = view_->GetWidget()->GetInputMethod()->DispatchKeyEvent(&key);
    Frames(60);
  }

  bool TabTo(NSString* label) {
    view_->GetFocusManager()->SetKeyboardAccessible(true);
    if (view_->GetFocusManager()->GetFocusedView() != view_->chrome_pane()) {
      if (!chrome::ExecuteCommand(browser(), IDC_FOCUS_NEXT_PANE)) {
        return false;
      }
      Frames();
    }
    for (int i = 0; i < 40; ++i) {
      if ([Find(window_, label) isAccessibilityFocused]) {
        return true;
      }
      Key(ui::VKEY_TAB);
    }
    return false;
  }

  void Keyboard(ui::KeyboardCode activation) {
    ASSERT_NO_FATAL_FAILURE(Start());
    ASSERT_TRUE(TabTo(kNotes));
    Key(activation);
    Frames();
    ExpectNotes();
    ASSERT_TRUE(TabTo(kDismiss));
    Key(activation);
    Frames();
    EXPECT_FALSE(Find(window_, kDismiss));
    EXPECT_FALSE([defaults_ dictionaryForKey:kStaged]);
  }

  NSWindow* window_ = nil;
  NSWindowLevel level_ = NSNormalWindowLevel;
  NSString* suite_ = nil;
  NSUserDefaults* defaults_ = nil;
  bool persist_ = false;
  raw_ptr<Browser> host_ = nullptr;
};

IN_PROC_BROWSER_TEST_F(TangentUpdateCardTest, PRE_Installed) {
  ASSERT_NO_FATAL_FAILURE(Start());
  auto* other = AddViewport();
  NSWindow* second = other->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  ASSERT_TRUE(
      base::test::RunUntil([&] { return Find(second, kDismiss) != nil; }));
  Frames();
  Save(@"rest");
  Click(kNotes, @"link");
  ExpectNotes();
  EXPECT_TRUE(Find(second, kDismiss));
  Click(kDismiss, @"close");
  Save(@"closed");
  EXPECT_FALSE(Find(window_, kDismiss));
  EXPECT_FALSE(Find(second, kDismiss));
  EXPECT_FALSE([defaults_ dictionaryForKey:kStaged]);
  persist_ = true;
}

IN_PROC_BROWSER_TEST_F(TangentUpdateCardTest, Installed) {
  ASSERT_NO_FATAL_FAILURE(Start(true));
  EXPECT_FALSE([defaults_ dictionaryForKey:kStaged]);
  EXPECT_FALSE(Find(window_, kDismiss));
}

IN_PROC_BROWSER_TEST_F(TangentUpdateCardTest, Return) {
  Keyboard(ui::VKEY_RETURN);
}

IN_PROC_BROWSER_TEST_F(TangentUpdateCardTest, Space) {
  Keyboard(ui::VKEY_SPACE);
}

IN_PROC_BROWSER_TEST_F(TangentUpdateCardTest, Escape) {
  ASSERT_NO_FATAL_FAILURE(Start());
  ASSERT_TRUE(TabTo(kNotes));
  Key(ui::VKEY_ESCAPE);
  Frames();
  EXPECT_FALSE(Find(window_, kDismiss));
  EXPECT_FALSE([defaults_ dictionaryForKey:kStaged]);
}
}  // namespace
}  // namespace tangent::presentation_test
