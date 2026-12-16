// Copyright 2026 The Tangent Authors
// Run scripts/test-account-sheet.sh [optional PNG directory]. This uses the
// product panel offscreen, with no Chromium, Keychain or service connection.
#import "../tangent-chromium/browser/sync/tangent_account_sheet_mac.inc"

#include <cassert>

@interface TestAccountActions : NSObject <TangentAccountActions>
@property(nonatomic) int sends;
@property(nonatomic) int enables;
@property(nonatomic) int stops;
@property(nonatomic) int approvals;
@property(nonatomic) int restorations;
@end

@implementation TestAccountActions
- (void)sendCode:(NSString*)email recovery:(BOOL)recovery {
  assert([email isEqual:@"demo@example.test"]);
  self.sends++;
}
- (void)enableSync:(NSString*)email
              code:(NSString*)code
          password:(NSString*)secret {
  assert([email isEqual:@"demo@example.test"]);
  assert([code isEqual:@"012345"]);
  assert([secret isEqual:@"sample password only"]);
  self.enables++;
}
- (void)login:(NSString*)email
     password:(NSString*)password
         code:(NSString*)code {
  assert([email isEqual:@"demo@example.test"]);
  assert([password isEqual:@"sample password only"]);
  assert(!code || [code isEqual:@"012345"]);
  self.enables++;
}
- (void)recover:(NSString*)email code:(NSString*)code key:(NSString*)key password:(NSString*)password {
  assert([key isEqual:@"synthetic recovery key"]);
  [self enableSync:email code:code password:password];
}
- (void)devicesRemovingOthersWithPassword:(NSString*)password {
  assert(!password || [password isEqual:@"test secret"]);
}
- (void)resolveDeletions:(NSString*)token undo:(BOOL)undo {
  assert([token isEqual:@"sample-review"]);
  if (undo)
    self.restorations++;
  else
    self.approvals++;
}
- (void)updateCookies:(BOOL)enabled except:(NSString*)sites {
  assert(!enabled && [sites isEqual:@"example.test"]);
}
- (void)signOut {
  self.stops++;
}
@end

static void Capture(TangentAccountSheet* panel,
                    NSString* directory,
                    NSString* name) {
  NSView* view = panel.contentView;
  [view layoutSubtreeIfNeeded];
  NSRect bounds = view.bounds;
  for (NSView* child in view.subviews) {
    assert(NSContainsRect(bounds, child.frame));
  }
  NSImageRep* art = AccountArt(view).representations.firstObject;
  assert(art.pixelsWide == kSheetWidth * 2);
  assert(art.pixelsHigh == (kPanelHeight + 14 * kRowHeight) * 2);
  if (!directory)
    return;
  NSString* mode = AccountDark(view.effectiveAppearance) ? @"dark" : @"light";
  NSString* file = [NSString stringWithFormat:@"%@-%@.png", mode, name];
  NSBitmapImageRep* bitmap =
      [[NSBitmapImageRep alloc] initWithBitmapDataPlanes:nullptr
                                              pixelsWide:NSWidth(bounds) * 2
                                              pixelsHigh:NSHeight(bounds) * 2
                                           bitsPerSample:8
                                         samplesPerPixel:4
                                                hasAlpha:YES
                                                isPlanar:NO
                                          colorSpaceName:NSDeviceRGBColorSpace
                                             bytesPerRow:0
                                            bitsPerPixel:0];
  bitmap.size = bounds.size;
  [view cacheDisplayInRect:bounds toBitmapImageRep:bitmap];
  NSData* png = [bitmap representationUsingType:NSBitmapImageFileTypePNG
                                     properties:@{}];
  assert([png writeToFile:[directory stringByAppendingPathComponent:file]
               atomically:YES]);
}

static void Exercise(NSString* directory, BOOL lab) {
  TestAccountActions* host = [TestAccountActions new];
  TangentAccountSheet* panel =
      [[TangentAccountSheet alloc] initWithActions:host lab:lab];
  panel.appearance = NSApp.appearance;
  [panel becomeKeyWindow];
  [panel showEmail];
  auto field = ^NSTextField*(NSString* key) {
    return [panel valueForKey:key];
  };
  auto press = ^(NSString* key) {
    NSButton* button = [panel valueForKey:key];
    assert(button.enabled);
    [button sendAction:button.action to:button.target];
  };
  assert(
      [field(@"first").stringValue isEqual:lab ? @"demo@example.test" : @""]);
  Capture(panel, directory, lab ? @"lab" : @"email");
  TangentAccountWell* well = (TangentAccountWell*)field(@"first").superview;
  assert(well.focused);
  if (!lab) {
    TangentAccountButton* close = [panel valueForKey:@"closeButton"];
    assert([close.keyEquivalent isEqual:@"\e"]);
    auto tracking = ^NSEvent*(NSEventType type) {
      return [NSEvent enterExitEventWithType:type
                                    location:NSZeroPoint
                               modifierFlags:0
                                   timestamp:0
                                windowNumber:panel.windowNumber
                                     context:nil
                                 eventNumber:0
                              trackingNumber:0
                                    userData:nullptr];
    };
    [close mouseEntered:tracking(NSEventTypeMouseEntered)];
    Capture(panel, directory, @"hover");
    [close highlight:YES];
    Capture(panel, directory, @"pressed");
    [close highlight:NO];
    [close mouseExited:tracking(NSEventTypeMouseExited)];
  }
  field(@"first").stringValue = @"invalid";
  press(@"primary");
  assert(!host.sends && field(@"error").stringValue.length);
  field(@"first").stringValue = @" demo@example.test ";
  press(@"primary");
  assert(host.sends == 1 && !panel.defaultButtonCell.enabled);
  [panel showError:@"Wait a minute before requesting another code."];
  assert(field(@"first").enabled &&
         [field(@"first").stringValue containsString:@"demo@"]);
  press(@"primary");
  [panel showCode:@"012345"];
  assert([field(@"first") isKindOfClass:NSSecureTextField.class]);
  assert(([panel valueForKey:@"preview"] != nil) == lab);
  Capture(panel, directory, lab ? @"labcode" : @"code");
  press(@"back");
  assert([field(@"first").stringValue isEqual:@"demo@example.test"]);
  press(@"primary");
  [panel showCode:@"012345"];
  field(@"first").stringValue = @"12345a";
  press(@"primary");
  assert(field(@"error").stringValue.length && !host.enables);
  field(@"first").stringValue = @"012345";
  press(@"primary");
  assert([field(@"first") isKindOfClass:NSSecureTextField.class]);
  assert([field(@"confirm") isKindOfClass:NSSecureTextField.class]);
  Capture(panel, directory, @"password");
  field(@"first").stringValue = @"short";
  press(@"primary");
  assert(!host.enables && field(@"error").stringValue.length);
  assert([panel control:field(@"first")
                 textView:(NSTextView*)field(@"first").currentEditor
      doCommandBySelector:@selector(insertNewline:)]);
  assert(field(@"confirm").currentEditor);
  assert(!((TangentAccountWell*)field(@"first").superview).focused);
  assert(((TangentAccountWell*)field(@"confirm").superview).focused);
  field(@"first").stringValue = @"sample password only";
  field(@"confirm").stringValue = @"a different test value";
  press(@"primary");
  assert(!host.enables && field(@"error").stringValue.length);
  Capture(panel, directory, @"mismatch");
  NSTextField* old = field(@"first");
  press(@"back");
  assert(!old.stringValue.length && ![panel valueForKey:@"code"]);
  field(@"first").stringValue = @"012345";
  press(@"primary");
  field(@"first").stringValue = @"sample password only";
  field(@"confirm").stringValue = @"sample password only";
  press(@"primary");
  assert(host.enables == 1 && !field(@"first").stringValue.length &&
         !field(@"confirm").stringValue.length);
  assert(!panel.defaultButtonCell.enabled && ![panel valueForKey:@"code"]);
  [panel cancelOperation:nil];
  assert(!panel.defaultButtonCell.enabled);
  [panel showCode:nil];
  [panel
      showError:@"Code incorrect or expired. Try again or request a new one."];
  assert(panel.defaultButtonCell.enabled &&
         [panel.defaultButtonCell.title isEqual:@"Continue"]);
  Capture(panel, directory, @"expired");
  [panel showEmail];
  field(@"first").stringValue = @"demo@example.test";
  press(@"back");
  press(@"forgot");
  [panel showCode:nil];
  field(@"first").stringValue = @"012345";
  press(@"primary");
  Capture(panel, directory, @"recovery");
  field(@"first").stringValue = @"synthetic recovery key";
  press(@"primary");
  field(@"first").stringValue = field(@"confirm").stringValue = @"sample password only";
  press(@"primary");
  assert(host.enables == 2 && ![panel valueForKey:@"keyDraft"]);
  [panel showMessage:@"You’re signed in"
              detail:@"Tangent is connecting your profiles."
        allowSignOut:NO];
  Capture(panel, directory, @"success");
  auto status = ^(NSString* name, NSString* title, NSString* detail) {
    [panel showMessage:title
                detail:detail
          allowSignOut:YES];
    Capture(panel, directory, name);
  };
  panel.deletions = @{
    @"token" : @"sample-review",
    @"counts" : @[
      @{@"kind" : @"item", @"deleting" : @7, @"left" : @2},
      @{@"kind" : @"space", @"deleting" : @2, @"left" : @0}
    ]
  };
  status(@"pending", @"Tangent Sync", @"Uploads paused.");
  [panel reviewDeletions:nil];
  Capture(panel, directory, @"deletions");
  assert(!panel.showingStatus);
  press(@"primary");
  assert(!host.approvals && !host.restorations);
  NSDictionary* pending = panel.deletions;
  [panel reviewDeletions:nil];
  [panel restoreDeletions:nil];
  [panel deleteEverywhere:nil];
  assert(host.restorations == 1 && !host.approvals);
  panel.deletions = pending;
  [panel reviewDeletions:nil];
  [panel deleteEverywhere:nil];
  [panel deleteEverywhere:nil];
  assert(host.approvals == 1);
  panel.excludedSites = @[ @"example.test" ];
  [panel manageCookies:nil];
  NSButton* box = nil;
  for (NSView* view in panel.contentView.subviews) {
    if ([view isKindOfClass:NSButton.class] &&
        [((NSButton*)view).title isEqual:@"Sync cookies to stay signed in"])
      box = (NSButton*)view;
  }
  assert(box && box.state == NSControlStateValueOn);
  [box performClick:nil];
  assert(!panel.cookies);
  press(@"primary");
  [panel showDevices:@[
    @{@"name" : @"Laptop",
      @"current" : @YES},
    @{
      @"name" : @"Home",
      @"tabs" : @[ @{
        @"space" : @"Travel",
        @"title" : @"Trip",
        @"url" : @"https://example.com/"
      } ]
    }
  ]];
  Capture(panel, directory, @"devices");
  [panel confirmOthers:nil];
  field(@"first").stringValue = @"test secret";
  press(@"primary");
  assert(![panel valueForKey:@"first"]);
  status(@"connecting", @"Connecting to sync…",
         @"Tangent is connecting your profiles.");
  status(@"locked", @"Your data is locked",
         @"Unlock Keychain and restart Tangent.");
  status(@"paused", @"Sync is paused",
         @"Check your account and browser policy.");
  status(@"active", @"Sync is active",
         @"Your profiles are syncing on this Mac.");
  press(@"primary");
  assert(!host.stops);
  assert(panel.showingStatus);
  [panel signOut:nil];
  assert(!panel.showingStatus);
  Capture(panel, directory, @"signout");
  assert(!host.stops);
  [panel confirmSignOut:nil];
  assert(host.stops == 1);
  [panel showMessage:@"Tangent Sync"
              detail:@"Signed out. Local data stays on this Mac. Restart "
                     @"Tangent before signing in again."
        allowSignOut:NO];
  Capture(panel, directory, @"signedout");
  [panel showEmail];
  [panel showCode:nil];
  field(@"first").stringValue = @"012345";
  press(@"primary");
  field(@"first").stringValue = @"never submit this draft";
  assert([panel control:field(@"first")
                 textView:(NSTextView*)field(@"first").currentEditor
      doCommandBySelector:@selector(cancelOperation:)]);
  assert(![panel valueForKey:@"code"] && !field(@"first").stringValue.length);
  assert(host.enables == 2);
  [panel showEmail];
  press(@"back");
  field(@"first").stringValue = @"sample password only";
  press(@"primary");
  assert(host.enables == 3);
  [panel showCode:nil];
  field(@"first").stringValue = @"012345";
  press(@"primary");
  assert(host.enables == 4 && ![panel valueForKey:@"password"]);
  [panel resignKeyWindow];
}

int main(int argc, char** argv) {
  @autoreleasepool {
    [NSApplication sharedApplication];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
    for (NSString* appearance in
         @[ NSAppearanceNameAqua, NSAppearanceNameDarkAqua ]) {
      NSApp.appearance = [NSAppearance appearanceNamed:appearance];
      [NSApp.appearance performAsCurrentDrawingAppearance:^{
        Exercise(argc > 1 ? @(argv[1]) : nil, NO);
        Exercise(argc > 1 ? @(argv[1]) : nil, YES);
      }];
    }
  }
}
