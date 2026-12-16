// Copyright 2026 The Tangent Authors
// Run scripts/test-account-sheet.sh [optional PNG directory]. This uses the
// product panel offscreen, with no Chromium, Keychain or service connection.
#import "../tangent-chromium/browser/sync/tangent_account_sheet_mac.inc"

#include <cassert>

@interface TestAccountActions : NSObject <TangentAccountActions>
@property(nonatomic, copy) NSDictionary* request;
@property(nonatomic, copy) void (^reply)(NSDictionary*);
@property(nonatomic, copy) NSDictionary* proofs;
@property(nonatomic) int sends;
@property(nonatomic) int enables;
@property(nonatomic) int stops;
@property(nonatomic) int removals;
@property(nonatomic) int approvals;
@property(nonatomic) int restorations;
@end

@implementation TestAccountActions
- (void)perform:(NSDictionary*)request
          reply:(void (^)(NSDictionary* result))reply {
  self.request = request;
  self.reply = reply;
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
- (void)recover:(NSString*)email
         proofs:(NSDictionary*)proofs
       password:(NSString*)password {
  assert([proofs[@"key"] isEqual:@"synthetic recovery key"]);
  self.proofs = proofs;
  [self enableSync:email code:@"012345" password:password];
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
- (void)signOutAndRemoveData {
  self.removals++;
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
  assert(art.pixelsHigh == (kPanelHeight + kPartRows * kRowHeight) * 2);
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
  assert([host.request isEqual:(@{
    @"op" : @"code",
    @"for" : @"sign-up",
    @"email" : @"demo@example.test"
  })]);
  host.reply(@{@"error" : @"Wait a minute before requesting another code."});
  assert(field(@"first").enabled && field(@"error").stringValue.length &&
         [field(@"first").stringValue containsString:@"demo@"]);
  press(@"primary");
  host.reply(@{});
  assert([panel.title isEqual:@"Check your email"]);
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
  assert([host.request[@"for"] isEqual:@"recover"]);
  host.reply(@{});
  Capture(panel, directory, @"recoverycode");
  field(@"first").stringValue = @"012345";
  press(@"primary");
  Capture(panel, directory, @"recovery");
  field(@"first").stringValue = @"synthetic recovery key";
  press(@"primary");
  field(@"first").stringValue = field(@"confirm").stringValue = @"sample password only";
  press(@"primary");
  assert(host.enables == 2 && ![panel valueForKey:@"draft"]);
  assert([host.proofs[@"code"] isEqual:@"012345"]);
  // Without email, the old password or a device that was signed in will do.
  for (NSString* typed in @[ @"", @"an earlier password" ]) {
    [panel showEmail];
    field(@"first").stringValue = @"demo@example.test";
    press(@"back");
    press(@"forgot");
    host.reply(@{});
    field(@"first").stringValue = typed;
    press(@"primary");
    field(@"first").stringValue = @"synthetic recovery key";
    press(@"primary");
    field(@"first").stringValue = field(@"confirm").stringValue =
        @"sample password only";
    press(@"primary");
    assert(!host.proofs[@"code"]);
    assert([host.proofs[@"previous"] ?: @"" isEqual:typed]);
  }
  host.enables = 2;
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
      @"id" : @"home-id",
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
  Capture(panel, directory, @"signoutother");
  field(@"first").stringValue = @"test secret";
  press(@"primary");
  assert([host.request isEqual:(@{
    @"op" : @"sign-out",
    @"devices" : @"home-id",
    @"password" : @"test secret"
  })]);
  host.reply(@{});
  assert([host.request isEqual:@{@"op" : @"devices"}]);
  host.reply(@{@"devices" : @[]});

  // The account
  auto option = ^(NSString* title) {
    for (NSView* view in panel.contentView.subviews) {
      NSButton* button = (NSButton*)view;
      if ([view isKindOfClass:NSButton.class] && [button.title isEqual:title]) {
        assert(button.enabled);
        [button sendAction:button.action to:button.target];
        return;
      }
    }
    assert(false);
  };
  auto type = ^(NSArray<NSString*>* texts) {
    NSArray<NSTextField*>* fields = [panel valueForKey:@"fields"];
    assert(fields.count == texts.count);
    for (NSUInteger i = 0; i < texts.count; i++)
      fields[i].stringValue = texts[i];
  };
  auto account = ^(NSDictionary* info) {
    [panel account:nil];
    assert([host.request isEqual:@{@"op" : @"account"}]);
    host.reply(info);
  };
  NSDictionary* quiet = @{
    @"email" : @"demo@example.test",
    @"request" : NSNull.null,
    @"eraseAt" : NSNull.null
  };
  NSNumber* later = @1767225600000;
  NSString* strong = @"a new sample password";
  account(@{
    @"email" : @"demo@example.test",
    @"request" : @{
      @"what" : @"email",
      @"until" : later,
      @"email" : @"new@example.test"
    },
    @"eraseAt" : NSNull.null
  });
  Capture(panel, directory, @"accountpending");
  option(@"Cancel this change");
  assert([host.request isEqual:@{@"op" : @"keep"}]);
  account(quiet);
  Capture(panel, directory, @"account");

  option(@"Change password…");
  Capture(panel, directory, @"changepassword");
  type(@[ @"test secret", strong, @"something else entirely" ]);
  int sent = host.sends;
  press(@"primary");
  assert(host.sends == sent && field(@"error").stringValue.length);
  type(@[ @"test secret", strong, strong ]);
  press(@"primary");
  assert([host.request isEqual:(@{
    @"op" : @"change-password",
    @"password" : @"test secret",
    @"new" : strong,
    @"others" : @NO
  })]);
  host.reply(@{@"error" : @"Check the password or code and try again."});
  Capture(panel, directory, @"wrongpassword");
  press(@"primary");
  host.reply(@{});
  assert([panel.title isEqual:@"Password changed"]);

  // Forgotten, but this device is signed in
  account(quiet);
  option(@"Change password…");
  option(@"Forgot password?");
  assert([host.request[@"for"] isEqual:@"recover"]);
  host.reply(@{});
  type(@[ @"012345" ]);
  press(@"primary");
  type(@[ strong, strong ]);
  press(@"primary");
  assert([host.request isEqual:(@{
    @"op" : @"recover",
    @"proof" : @"012345",
    @"new" : strong
  })]);
  host.reply(@{@"session" : @{}});
  assert([panel.title isEqual:@"Password reset"]);

  account(quiet);
  option(@"Change email address…");
  type(@[ @"new@example.test", @"test secret" ]);
  press(@"primary");
  assert([host.request isEqual:(@{
    @"op" : @"code",
    @"for" : @"new-address",
    @"email" : @"new@example.test"
  })]);
  host.reply(@{});
  assert([host.request isEqual:(@{
    @"op" : @"code",
    @"for" : @"account",
    @"email" : @"demo@example.test"
  })]);
  host.reply(@{});
  Capture(panel, directory, @"proof");
  type(@[ @"", @"543210" ]);
  press(@"primary");
  assert([host.request isEqual:(@{
    @"op" : @"change-email",
    @"new" : @"new@example.test",
    @"password" : @"test secret",
    @"proof" : @"",
    @"newCode" : @"543210"
  })]);
  host.reply(@{@"until" : later});
  Capture(panel, directory, @"waits");

  account(quiet);
  option(@"New recovery key…");
  type(@[ @"test secret" ]);
  press(@"primary");
  host.reply(@{});
  type(@[ @"synthetic recovery key" ]);
  press(@"primary");
  assert([host.request[@"op"] isEqual:@"new-recovery-key"]);
  // The key is shown only once, so the window has to stay.
  [panel cancelOperation:nil];
  host.reply(@{
    @"recovery" : @"AAAA-BBBB-CCCC-DDDD-EEEE-FFFF-GGGG-HHHH-JJJJ",
    @"until" : NSNull.null
  });
  assert([panel.title isEqual:@"Save your new recovery key"]);
  Capture(panel, directory, @"newkey");

  account(quiet);
  option(@"New encryption key…");
  type(@[ @"test secret", strong, strong ]);
  press(@"primary");
  host.reply(@{});
  type(@[ @"012345" ]);
  press(@"primary");
  assert([host.request isEqual:(@{
    @"op" : @"new-key",
    @"password" : @"test secret",
    @"new" : strong,
    @"proof" : @"012345"
  })]);
  host.reply(@{
    @"error" : @"For your safety, this can’t be done yet.",
    @"until" : later
  });
  assert([field(@"error").stringValue containsString:@"Try again after"]);
  Capture(panel, directory, @"mustwait");

  account(quiet);
  option(@"Erase account…");
  Capture(panel, directory, @"erase");
  type(@[ @"test secret" ]);
  press(@"primary");
  assert([host.request isEqual:(@{
    @"op" : @"erase",
    @"password" : @"test secret"
  })]);
  // A reply for a page that's gone changes nothing.
  void (^late)(NSDictionary*) = host.reply;
  [panel showEmail];
  late(@{});
  assert([panel.title isEqual:@"Tangent Sync"]);

  // Without the password or a device
  field(@"first").stringValue = @"demo@example.test";
  press(@"back");
  Capture(panel, directory, @"signin");
  option(@"Sign out devices, or start over");
  host.reply(@{});
  Capture(panel, directory, @"withoutpassword");
  type(@[ @"012345" ]);
  press(@"primary");
  assert([host.request isEqual:(@{
    @"op" : @"sign-out",
    @"devices" : @"all",
    @"email" : @"demo@example.test",
    @"proof" : @"012345"
  })]);
  host.reply(@{@"error" : @"Check the password or code and try again."});
  option(@"Erase account");
  assert([host.request[@"op"] isEqual:@"erase"]);
  host.reply(@{@"until" : later});

  // Earlier data
  [panel past:nil];
  host.reply(@{@"since" : @(([NSDate date].timeIntervalSince1970 - 86400) * 1000)});
  Capture(panel, directory, @"past");
  press(@"primary");
  long long moment = [host.request[@"moment"] longLongValue] / 1000;
  assert(llabs(moment - (long long)NSDate.date.timeIntervalSince1970 + 3600) < 90);
  host.reply(@{
    @"kinds" : @[
      @{
        @"kind" : @"item",
        @"count" : @3,
        @"names" : @[ @"Recipes", @"Trip to Goa" ]
      },
      @{@"kind" : @"password", @"count" : @1, @"names" : @[ @"example.test" ]}
    ]
  });
  Capture(panel, directory, @"found");
  sent = host.sends;
  press(@"primary");
  assert(host.sends == sent);
  option(@"Bookmarks, folders and saved tabs (3)");
  [[panel valueForKey:@"kinds"][0] setState:NSControlStateValueOn];
  press(@"primary");
  assert([host.request isEqual:(@{
    @"op" : @"put-back",
    @"kinds" : @[ @"item" ]
  })]);
  host.reply(@{});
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
  // Signing out: first what hasn't been sent, then keep or remove.
  auto says = ^(NSString* words) {
    for (NSView* view in panel.contentView.subviews) {
      if ([view isKindOfClass:NSTextField.class] &&
          [((NSTextField*)view).stringValue containsString:words])
        return true;
    }
    return false;
  };
  auto leave = ^(NSDictionary* unsent) {
    status(@"active", @"Sync is active", @"Connected");
    option(@"Sign out of this Mac");
    assert(!panel.showingStatus);
    assert([host.request isEqual:@{@"op" : @"unsent"}]);
    host.reply(unsent);
  };
  struct {
    NSDictionary* reply;
    NSString* name;
    NSString* first;
    NSString* second;
  } cases[] = {
      {@{@"count" : @0}, @"", nil, nil},
      {@{@"count" : @1}, @"one", @"One change hasn’t been sent yet",
       @"One change hasn’t been sent yet. It’s lost too."},
      {@{@"count" : @3}, @"unsent", @"3 changes haven’t been sent yet",
       @"3 changes haven’t been sent yet. They’re lost too."},
      {@{@"error" : @"Offline."}, @"unknown",
       @"can’t check whether all changes have been sent",
       @"can’t check whether there are any"}};
  for (const auto& one : cases) {
    leave(one.reply);
    Capture(panel, directory, [@"signout" stringByAppendingString:one.name]);
    assert(one.first ? says(one.first) : !says(@"sent"));
    // Return keeps the data. Escape and Cancel change nothing.
    assert([panel.defaultButtonCell.title isEqual:@"Keep data on this Mac"]);
    option(@"Remove data from this Mac…");
    Capture(panel, directory, [@"remove" stringByAppendingString:one.name]);
    assert(says(@"You can’t undo this.") && says(@"lost for good"));
    assert(one.second ? says(one.second) : !says(@"sent yet"));
    assert([panel.defaultButtonCell.title isEqual:@"Cancel"]);
    press(@"primary");
    assert(!host.stops && !host.removals);
  }
  // Closed while it was still checking.
  status(@"active", @"Sync is active", @"Connected");
  option(@"Sign out of this Mac");
  void (^checked)(NSDictionary*) = host.reply;
  [panel showEmail];
  checked(@{@"count" : @0});
  assert([panel.title isEqual:@"Tangent Sync"]);
  leave(@{@"count" : @0});
  option(@"Keep data on this Mac");
  assert(host.stops == 1 && !host.removals);
  leave(@{@"count" : @0});
  option(@"Remove data from this Mac…");
  option(@"Permanently remove everything");
  assert(host.stops == 1 && host.removals == 1);
  Capture(panel, directory, @"removing");
  // It stays until the coordinator has an answer.
  assert(!panel.defaultButtonCell.enabled);
  [panel cancelOperation:nil];
  assert(says(@"restarts and erases everything"));
  status(@"notremoved", @"Tangent Sync",
         @"Couldn’t sign out, so nothing was removed from this Mac. Sync is "
         @"paused until you try again or restart Tangent.\n\nOffline.");
  option(@"Sign out of this Mac");
  [panel showMessage:@"Tangent Sync"
              detail:@"Signed out. Your local data stays on this Mac."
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
  field(@"first").stringValue = @"demo@example.test";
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
