// Copyright 2026 The Tangent Authors
// Native account presentation, shared by the account coordinator and the
// offscreen interaction tests. No network, browser state or Keychain access.
#import <AppKit/AppKit.h>

@protocol TangentAccountActions <NSObject>
- (void)sendCode:(NSString*)email recovery:(BOOL)recovery;
- (void)recover:(NSString*)email
           code:(NSString*)code
            key:(NSString*)key
       password:(NSString*)password;
- (void)enableSync:(NSString*)email
              code:(NSString*)code
          password:(NSString*)secret;
- (void)login:(NSString*)email
     password:(NSString*)password
         code:(NSString*)code;
- (void)devicesRemovingOthersWithPassword:(NSString*)password;
- (void)resolveDeletions:(NSString*)token undo:(BOOL)undo;
- (void)updateCookies:(BOOL)enabled except:(NSString*)sites;
- (void)signOut;
@end

namespace {
constexpr CGFloat kSheetWidth = 444;
constexpr CGFloat kInset = 30;
constexpr CGFloat kColumn = kSheetWidth - 2 * kInset;

// The shared Secant controls are exported at 2x by secant_account.rs.
// No credential or user-visible string is part of this artwork.
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wc23-extensions"
constexpr unsigned char kAccountLight[] = {
#embed "account-light.png"
};
constexpr unsigned char kAccountDark[] = {
#embed "account-dark.png"
};
#pragma clang diagnostic pop

constexpr CGFloat kPanelHeight = 212;
constexpr CGFloat kRowHeight = 52;
enum class AccountPart {
  Field = 0,
  Focus = 1,
  Primary = 2,
  Danger = 5,
  Back = 8,
  Close = 11
};

bool AccountDark(NSAppearance* appearance) {
  return [[appearance bestMatchFromAppearancesWithNames:@[
    NSAppearanceNameAqua, NSAppearanceNameDarkAqua
  ]] isEqual:NSAppearanceNameDarkAqua];
}

NSColor* AccountColor(unsigned light, unsigned dark) {
  return [NSColor colorWithName:nil
                dynamicProvider:^NSColor*(NSAppearance* appearance) {
                  unsigned rgb = AccountDark(appearance) ? dark : light;
                  return [NSColor colorWithSRGBRed:((rgb >> 16) & 255) / 255.
                                             green:((rgb >> 8) & 255) / 255.
                                              blue:(rgb & 255) / 255.
                                             alpha:1];
                }];
}

NSImage* LoadAccountArt(const unsigned char* bytes, NSUInteger length) {
  NSImage* image =
      [[NSImage alloc] initWithData:[NSData dataWithBytes:bytes length:length]];
  image.size = NSMakeSize(kSheetWidth, kPanelHeight + 14 * kRowHeight);
  return image;
}

NSImage* AccountArt(NSView* view) {
  if (AccountDark(view.effectiveAppearance)) {
    static NSImage* dark = LoadAccountArt(kAccountDark, sizeof(kAccountDark));
    return dark;
  }
  static NSImage* light = LoadAccountArt(kAccountLight, sizeof(kAccountLight));
  return light;
}

// Artwork coordinates start at the top. NSImage source rects start at the
// bottom.
void DrawAccountArt(NSView* view,
                    CGFloat top,
                    CGFloat height,
                    NSRect target,
                    CGFloat opacity = 1) {
  NSImage* image = AccountArt(view);
  NSRect source =
      NSMakeRect((kSheetWidth - NSWidth(target)) / 2,
                 image.size.height - top - height, NSWidth(target), height);
  [image drawInRect:target
            fromRect:source
           operation:NSCompositingOperationSourceOver
            fraction:opacity
      respectFlipped:YES
               hints:nil];
}

void DrawControl(NSView* view,
                 AccountPart part,
                 int state,
                 CGFloat opacity = 1) {
  CGFloat height = NSHeight(view.bounds);
  CGFloat top = kPanelHeight + (static_cast<int>(part) + state) * kRowHeight;
  DrawAccountArt(view, top + (kRowHeight - height) / 2, height, view.bounds,
                 opacity);
}
}  // namespace

@interface TangentAccountCanvas : NSView
@end

@implementation TangentAccountCanvas
- (BOOL)isFlipped {
  return YES;
}
- (void)drawRect:(NSRect)dirty {
  // Keep the sky and both pairs of squircle corners at native size.
  CGFloat middle = NSHeight(self.bounds) - 150 - 42;
  DrawAccountArt(self, 0, 150, NSMakeRect(0, 0, kSheetWidth, 150));
  DrawAccountArt(self, 150, kPanelHeight - 150 - 42,
                 NSMakeRect(0, 150, kSheetWidth, middle));
  DrawAccountArt(self, kPanelHeight - 42, 42,
                 NSMakeRect(0, 150 + middle, kSheetWidth, 42));
  [@"Tangent" drawAtPoint:NSMakePoint(kInset + 29, 24)
           withAttributes:@{
             NSFontAttributeName :
                 [NSFont systemFontOfSize:18 weight:NSFontWeightSemibold],
             NSForegroundColorAttributeName : NSColor.whiteColor,
             NSKernAttributeName : @(-.55)
           }];
}
@end

@interface TangentAccountWell : NSView
@property(nonatomic) BOOL focused;
@end

@implementation TangentAccountWell
@synthesize focused = _focused;
- (void)drawRect:(NSRect)dirty {
  DrawControl(self, self.focused ? AccountPart::Focus : AccountPart::Field, 0);
}
- (void)mouseDown:(NSEvent*)event {
  [self.window makeFirstResponder:self.subviews.firstObject];
}
@end

@interface TangentAccountButton : NSButton
@end

@implementation TangentAccountButton {
  BOOL _hover;
}
- (instancetype)initWithFrame:(NSRect)frame {
  self = [super initWithFrame:frame];
  if (self) {
    [self addTrackingArea:[[NSTrackingArea alloc]
                              initWithRect:NSZeroRect
                                   options:NSTrackingMouseEnteredAndExited |
                                           NSTrackingActiveInKeyWindow |
                                           NSTrackingInVisibleRect
                                     owner:self
                                  userInfo:nil]];
  }
  return self;
}
- (void)mouseEntered:(NSEvent*)event {
  _hover = YES;
  self.needsDisplay = YES;
}
- (void)mouseExited:(NSEvent*)event {
  _hover = NO;
  self.needsDisplay = YES;
}
- (void)drawRect:(NSRect)dirty {
  BOOL close = self.action == @selector(cancelOperation:);
  BOOL link =
      self.action == @selector(goBack:) || self.action == @selector(forgot:);
  BOOL destructive = self.action == @selector(signOut:) ||
                     self.action == @selector(confirmSignOut:) ||
                     self.action == @selector(deleteEverywhere:);
  AccountPart part = close         ? AccountPart::Close
                     : link        ? AccountPart::Back
                     : destructive ? AccountPart::Danger
                                   : AccountPart::Primary;
  BOOL pressed = self.enabled && self.cell.isHighlighted;
  DrawControl(self, part, pressed ? 2 : (self.enabled && _hover ? 1 : 0),
              self.enabled ? 1 : .6);
  if (close)
    return;
  NSColor* ink = AccountColor(0xffffff, 0x1a1b23);
  if (link)
    ink = AccountColor(0x484eac, 0xb8beff);
  if (destructive)
    ink = AccountColor(0xb12a37, 0xffaaaa);
  if (!self.enabled)
    ink = [ink colorWithAlphaComponent:.75];
  NSDictionary* attrs = @{
    NSFontAttributeName : [NSFont
        systemFontOfSize:link ? 13 : 14
                  weight:link ? NSFontWeightMedium : NSFontWeightSemibold],
    NSForegroundColorAttributeName : ink
  };
  NSSize size = [self.title sizeWithAttributes:attrs];
  [self.title drawAtPoint:NSMakePoint(
                              round((NSWidth(self.bounds) - size.width) / 2),
                              round((NSHeight(self.bounds) - size.height) / 2))
           withAttributes:attrs];
}
@end

// The panel owns only the draft. The coordinator owns the one in-flight
// activation, including the grant and the checked Keychain write.
@interface TangentAccountSheet : NSPanel <NSTextFieldDelegate>
- (instancetype)initWithActions:(id<TangentAccountActions>)actions
                            lab:(BOOL)lab;
@property(nonatomic, readonly) BOOL showingStatus;
@property(nonatomic, copy) NSDictionary* deletions;
@property(nonatomic) BOOL cookies;
@property(nonatomic, copy) NSArray<NSString*>* excludedSites;
- (void)showDevices:(NSArray*)devices;
- (void)showEmail;
- (void)showCode:(NSString*)preview;
- (void)showError:(NSString*)error;
- (void)showMessage:(NSString*)title
             detail:(NSString*)detail
       allowSignOut:(BOOL)allow;
- (void)clearDraft;
@end

@implementation TangentAccountSheet {
  __weak id<TangentAccountActions> _actions;
  BOOL _lab;
  BOOL _committing;
  BOOL _showingStatus;
  CGFloat _y;
  NSString* _email;
  NSString* _code;
  NSString* _password;
  NSString* _preview;
  BOOL _recovering;
  NSString* _keyDraft;
  NSButton* _forgot;
  NSTextField* _first;
  NSTextField* _confirm;
  NSTextField* _error;
  NSButton* _primary;
  NSButton* _closeButton;
  NSButton* _back;
}

- (instancetype)initWithActions:(id<TangentAccountActions>)actions
                            lab:(BOOL)lab {
  self = [super initWithContentRect:NSMakeRect(0, 0, kSheetWidth, 420)
                          styleMask:NSWindowStyleMaskBorderless
                            backing:NSBackingStoreBuffered
                              defer:NO];
  if (self) {
    _actions = actions;
    _lab = lab;
    _cookies = YES;
    _email = lab ? @"demo@example.test" : @"";
    self.releasedWhenClosed = NO;
    self.hidesOnDeactivate = NO;
    self.opaque = NO;
    self.backgroundColor = NSColor.clearColor;
    self.hasShadow = YES;
    self.contentView =
        [[TangentAccountCanvas alloc] initWithFrame:self.contentView.bounds];
  }
  return self;
}
- (BOOL)showingStatus {
  return _showingStatus;
}
- (BOOL)canBecomeKeyWindow {
  return YES;
}

- (void)clearDraft {
  [self makeFirstResponder:nil];
  _first.stringValue = @"";
  _confirm.stringValue = @"";
  _code = nil;
  _password = nil;
  _preview = nil;
  _keyDraft = nil;
  _recovering = NO;
}

- (void)cancelOperation:(id)sender {
  if (_committing)
    return;
  [self clearDraft];
  [self.sheetParent endSheet:self];
}

- (NSTextField*)text:(NSString*)text
                size:(CGFloat)size
              weight:(CGFloat)weight
               muted:(BOOL)muted {
  NSTextField* label = [NSTextField wrappingLabelWithString:text];
  label.font = [NSFont systemFontOfSize:size weight:weight];
  label.textColor =
      muted ? AccountColor(0x595b6c, 0xbfc1ce) : NSColor.labelColor;
  label.preferredMaxLayoutWidth = kColumn;
  label.lineBreakMode = NSLineBreakByWordWrapping;
  [label setFrameSize:NSMakeSize(kColumn, 1000)];
  CGFloat height = ceil([label sizeThatFits:label.frame.size].height);
  label.frame = NSMakeRect(kInset - 2, _y, kColumn, height);
  [self.contentView addSubview:label];
  _y += height;
  return label;
}

- (NSButton*)button:(NSString*)title action:(SEL)action rect:(NSRect)rect {
  NSButton* button = [[TangentAccountButton alloc] initWithFrame:rect];
  button.bordered = NO;
  button.title = title;
  button.target = self;
  button.action = action;
  [self.contentView addSubview:button];
  return button;
}

- (void)start:(NSString*)title detail:(NSString*)detail {
  [self makeFirstResponder:nil];
  _first.stringValue = @"";
  _confirm.stringValue = @"";
  _committing = NO;
  _showingStatus = NO;
  self.defaultButtonCell = nil;
  self.initialFirstResponder = nil;
  self.contentView.subviews = @[];
  _first = _confirm = _error = nil;
  _back = _forgot = nil;
  self.title = title;
  _closeButton = [self button:@"Close"
                       action:@selector(cancelOperation:)
                         rect:NSMakeRect(kSheetWidth - 50, 19, 30, 30)];
  _closeButton.keyEquivalent = @"\e";
  _y = 104;
  [self text:title size:25 weight:NSFontWeightSemibold muted:NO];
  _y += 7;
  [self text:detail size:14 weight:NSFontWeightRegular muted:YES];
  _y += 21;
}

- (NSTextField*)field:(NSString*)name
          placeholder:(NSString*)placeholder
               secure:(BOOL)secure {
  [self text:name size:13 weight:NSFontWeightMedium muted:NO];
  _y += 7;
  TangentAccountWell* box = [[TangentAccountWell alloc]
      initWithFrame:NSMakeRect(kInset, _y, kColumn, 42)];
  [self.contentView addSubview:box];
  NSTextField* field = secure ? [NSSecureTextField new] : [NSTextField new];
  field.bordered = NO;
  field.drawsBackground = NO;
  field.focusRingType = NSFocusRingTypeNone;
  field.placeholderString = placeholder;
  field.accessibilityLabel = name;
  field.font = [NSFont systemFontOfSize:15];
  field.delegate = self;
  field.cell.scrollable = YES;
  field.cell.wraps = NO;
  field.frame = NSMakeRect(11, 10, kColumn - 24, 20);
  [box addSubview:field];
  _y += 42;
  return field;
}

- (void)updateFocus {
  for (NSTextField* field in _confirm ? @[ _first, _confirm ]
                                      : (_first ? @[ _first ] : @[])) {
    TangentAccountWell* box = (TangentAccountWell*)field.superview;
    box.focused = field.currentEditor != nil;
    box.needsDisplay = YES;
  }
}

- (void)controlTextDidChange:(NSNotification*)notification {
  _error.stringValue = @"";
}

// The field editor handles Tab, paste and system input methods. Return
// advances the form, except in the first of the two passphrase fields.
- (BOOL)control:(NSControl*)control
               textView:(NSTextView*)editor
    doCommandBySelector:(SEL)command {
  if (command == @selector(cancelOperation:)) {
    [self cancelOperation:control];
    return YES;
  }
  if (command != @selector(insertNewline:))
    return NO;
  if (_confirm && control == _first)
    [self makeFirstResponder:_confirm];
  else if (_primary.enabled)
    [_primary performClick:control];
  return YES;
}

- (BOOL)makeFirstResponder:(NSResponder*)responder {
  BOOL changed = [super makeFirstResponder:responder];
  [self updateFocus];
  return changed;
}

- (void)finish:(NSString*)title action:(SEL)action back:(NSString*)back {
  if (_first) {
    NSInteger step = action == @selector(send:)
                         ? 1
                         : (action == @selector(login:) ||
                                    (action == @selector(next:) && !_password)
                                ? 2
                                : 3);
    NSString* label = (action == @selector(removeOthers:) ||
                       action == @selector(saveCookies:))
                          ? @""
                      : _recovering
                          ? @"Reset"
                          : [NSString stringWithFormat:@"%ld of 3", (long)step];
    NSTextField* progress = [NSTextField labelWithString:label];
    progress.font = [NSFont systemFontOfSize:12 weight:NSFontWeightSemibold];
    progress.alignment = NSTextAlignmentRight;
    progress.textColor = NSColor.whiteColor;
    progress.frame = NSMakeRect(kSheetWidth - 119, 26, 59, 18);
    [self.contentView addSubview:progress];
    _y += 5;
    _error = [self text:@"" size:12 weight:NSFontWeightMedium muted:NO];
    _error.frame = NSMakeRect(kInset - 2, NSMinY(_error.frame), kColumn, 18);
    _error.textColor = AccountColor(0xb12a37, 0xffabab);
    _y = NSMaxY(_error.frame) + 3;
  }
  _primary = [self button:title
                   action:action
                     rect:NSMakeRect(kInset - 4, _y - 4, kColumn + 8, 52)];
  _primary.keyEquivalent = @"\r";
  self.defaultButtonCell = _primary.cell;
  _y += 44;
  if (back) {
    _y += 8;
    _back = [self button:back
                  action:@selector(goBack:)
                    rect:NSMakeRect(kInset, _y, kColumn, 30)];
    _y += 30;
  }
  [self setContentSize:NSMakeSize(kSheetWidth, _y + (back ? 17 : 28))];
  self.initialFirstResponder = _first ?: (NSView*)_primary;
  [self recalculateKeyViewLoop];
  [self makeFirstResponder:self.initialFirstResponder];
}

- (void)cookieSwitch {
  NSButton* check =
      [NSButton checkboxWithTitle:@"Sync cookies to stay signed in"
                           target:self
                           action:@selector(toggleCookies:)];
  check.state = self.cookies ? NSControlStateValueOn : NSControlStateValueOff;
  check.frame = NSMakeRect(kInset, _y, kColumn, 24);
  [self.contentView addSubview:check];
  _y += 34;
}

- (void)toggleCookies:(NSButton*)button {
  self.cookies = button.state == NSControlStateValueOn;
}

- (void)manageCookies:(id)sender {
  [self start:@"Passwords, payments and cookies"
       detail:
           @"Save to sync passwords and payment methods across your regular "
           @"profiles. Security codes stay on this Mac. Exclude sites to keep "
           @"their sign-ins separate on this device."];
  [self cookieSwitch];
  _first = [self field:@"Excluded sites, separated by commas"
           placeholder:@"example.com, example.org"
                secure:NO];
  _first.stringValue =
      [self.excludedSites componentsJoinedByString:@", "] ?: @"";
  [self finish:@"Save" action:@selector(saveCookies:) back:nil];
}

- (void)saveCookies:(id)sender {
  _primary.enabled = NO;
  [_actions updateCookies:self.cookies except:_first.stringValue];
}

- (void)showEmail {
  [self clearDraft];
  [self start:@"Tangent Sync"
       detail:
           @"Sync all regular profiles, including spaces, bookmarks, tabs, "
           @"90 days of history, passwords, addresses, payment methods, "
           @"contact suggestions, search "
           @"shortcuts, dictionary, "
           @"site permissions "
           @"and extension settings. Private windows stay out of sync."];
  _first =
      [self field:@"Email address" placeholder:@"you@example.com" secure:NO];
  if (@available(macOS 14.0, *))
    _first.contentType = NSTextContentTypeEmailAddress;
  _first.stringValue = _email;
  _y += 12;
  [self cookieSwitch];
  [self text:_lab
                 ? @"Local test only. Use a disposable profile and sample data."
                 : @"Your data is encrypted on this Mac. Keychain saves your "
                   @"session."
        size:13
      weight:NSFontWeightRegular
       muted:YES];
  [self finish:@"Create account"
        action:@selector(send:)
          back:@"Sign in instead"];
  _back.action = @selector(existing:);
}

- (void)existing:(id)sender {
  if (![self readEmail])
    return;
  [self start:@"Sign in" detail:_email];
  _first = [self field:@"Password" placeholder:@"Account password" secure:YES];
  _forgot = [self button:@"Forgot password?"
                  action:@selector(forgot:)
                    rect:NSMakeRect(kInset, _y + 4, kColumn, 30)];
  _y += 36;
  [self finish:@"Sign in" action:@selector(login:) back:@"Back"];
}

- (void)forgot:(id)sender {
  [self clearDraft];
  _recovering = YES;
  _primary.enabled = _back.enabled = _forgot.enabled = NO;
  _primary.title = @"Sending…";
  [_actions sendCode:_email recovery:YES];
}

- (void)login:(id)sender {
  if (!_first.stringValue.length)
    return;
  _forgot.enabled = NO;
  _password = [_first.stringValue copy];
  _first.stringValue = @"";
  _committing = YES;
  _primary.enabled = _closeButton.enabled = _back.enabled = NO;
  _primary.title = @"Signing in…";
  [_actions login:_email password:_password code:nil];
}

- (void)showCode:(NSString*)preview {
  _code = _keyDraft = nil;
  _preview = _lab ? [preview copy] : nil;
  [self start:_preview ? @"Enter the test code" : @"Check your email"
       detail:_preview ? [@"Local test code  " stringByAppendingString:_preview]
                       : [NSString stringWithFormat:
                                       @"We sent a code to %@. Enter it within "
                                       @"the time shown in the email.",
                                       _email]];
  _first = [self field:@"Sign-in code" placeholder:@"6 digits" secure:YES];
  _first.contentType = NSTextContentTypeOneTimeCode;
  _first.alignment = NSTextAlignmentCenter;
  _first.font =
      [NSFont monospacedDigitSystemFontOfSize:16 weight:NSFontWeightMedium];
  [self finish:@"Continue"
        action:@selector(next:)
          back:@"Change email or resend"];
}

- (void)showPassword {
  [self
       start:_recovering ? @"Reset password" : @"Create a password"
      detail:
          _recovering
              ? @"Use at least 15 characters. Resetting signs out other "
                @"devices."
              : @"Use at least 15 characters. You’ll also get a recovery key."];
  _first =
      [self field:@"Password" placeholder:@"At least 15 characters" secure:YES];
  _y += 13;
  _confirm =
      [self field:@"Confirm password" placeholder:@"Enter it again" secure:YES];
  _y += 14;
  [self finish:_recovering ? @"Reset password" : @"Turn on sync"
        action:@selector(enable:)
          back:@"Back to code"];
}

- (void)showMessage:(NSString*)title
             detail:(NSString*)detail
       allowSignOut:(BOOL)allow {
  [self clearDraft];
  [self start:title detail:detail];
  _showingStatus = allow;
  if (allow) {
    if (self.deletions) {
      [self button:@"Review deletions…"
            action:@selector(reviewDeletions:)
              rect:NSMakeRect(kInset, _y, kColumn, 40)];
      _y += 50;
    }
    [self button:@"Passwords, payments and cookies…"
          action:@selector(manageCookies:)
            rect:NSMakeRect(kInset, _y, kColumn, 40)];
    _y += 50;
    [self button:@"Devices and open tabs"
          action:@selector(devices:)
            rect:NSMakeRect(kInset, _y, kColumn, 40)];
    _y += 50;
    [self button:@"Sign out of this Mac"
          action:@selector(signOut:)
            rect:NSMakeRect(kInset, _y, kColumn, 40)];
    _y += 50;
  }
  [self finish:@"Done" action:@selector(done:) back:nil];
}

- (void)showList:(NSString*)text {
  NSScrollView* scroll = [NSTextView scrollableTextView];
  scroll.frame = NSMakeRect(kInset, _y, kColumn, 160);
  scroll.drawsBackground = NO;
  NSTextView* list = (NSTextView*)scroll.documentView;
  list.editable = NO;
  list.drawsBackground = NO;
  list.font = [NSFont systemFontOfSize:13];
  list.string = text;
  list.textColor = AccountColor(0x26273c, 0xf1f1fd);
  [self.contentView addSubview:scroll];
  _y += 174;
}

// Keep the question shown here fixed until the person answers or closes it.
// A later question, even with identical counts, needs a separate decision.
- (void)reviewDeletions:(id)sender {
  [self start:@"Delete on all devices?"
       detail:
           @"These changes were made on this Mac. Uploads will stay "
           @"paused if you decide later."];
  NSDictionary* labels = @{
    @"item" : @"Bookmarks, folders and saved tabs",
    @"profile" : @"Profiles",
    @"space" : @"Spaces",
    @"address" : @"Addresses",
    @"form" : @"Contact suggestions",
    @"extension" : @"Extensions",
    @"extension-data" : @"Extension data",
    @"word" : @"Dictionary words",
    @"permission" : @"Site permissions",
    @"setting" : @"Settings",
    @"site-setting" : @"Site settings",
    @"password" : @"Saved passwords",
    @"card" : @"Payment cards",
    @"iban" : @"Bank accounts",
    @"search" : @"Search shortcuts"
  };
  NSMutableString* text = [NSMutableString string];
  for (NSDictionary* count in self.deletions[@"counts"]) {
    NSString* kind = count[@"kind"];
    [text appendFormat:@"%@\n%@ to delete · %@ left\n\n", labels[kind] ?: kind,
                       count[@"deleting"], count[@"left"]];
  }
  [self showList:text];
  [self button:@"Bring them back"
        action:@selector(restoreDeletions:)
          rect:NSMakeRect(kInset, _y, kColumn, 40)];
  _y += 50;
  [self button:@"Delete on all devices"
        action:@selector(deleteEverywhere:)
          rect:NSMakeRect(kInset, _y, kColumn, 40)];
  _y += 50;
  [self finish:@"Decide later" action:@selector(done:) back:nil];
}

- (void)deleteEverywhere:(id)sender {
  [self resolveDeletions:NO];
}

- (void)restoreDeletions:(id)sender {
  [self resolveDeletions:YES];
}

- (void)resolveDeletions:(BOOL)undo {
  NSString* token = self.deletions[@"token"];
  if (!token)
    return;
  self.deletions = nil;
  [self showMessage:@"Tangent Sync"
             detail:@"Checking for newer changes…"
       allowSignOut:NO];
  [_actions resolveDeletions:token undo:undo];
}

- (void)devices:(id)sender {
  [self showMessage:@"Devices"
             detail:@"Checking signed-in devices…"
       allowSignOut:NO];
  [_actions devicesRemovingOthersWithPassword:nil];
}

- (void)showDevices:(NSArray*)devices {
  [self start:@"Devices" detail:@"Signed-in devices and their open tabs"];
  NSMutableString* text = [NSMutableString string];
  for (NSDictionary* device in devices) {
    [text appendFormat:@"%@%@\n", device[@"name"],
                       [device[@"current"] boolValue] ? @" (this Mac)" : @""];
    for (NSDictionary* tab in device[@"tabs"])
      [text appendFormat:@"  %@  ·  %@\n  %@\n", tab[@"space"], tab[@"title"],
                         tab[@"url"]];
    [text appendString:@"\n"];
  }
  [self showList:text];
  if (devices.count > 1) {
    [self button:@"Sign out other devices…"
          action:@selector(confirmOthers:)
            rect:NSMakeRect(kInset, _y, kColumn, 40)];
    _y += 50;
  }
  [self finish:@"Done" action:@selector(done:) back:nil];
}

- (void)confirmOthers:(id)sender {
  [self start:@"Sign out other devices?"
       detail:
           @"Enter your password to keep only this Mac signed in. Local data "
           @"on other devices will remain."];
  _first = [self field:@"Password" placeholder:@"Account password" secure:YES];
  [self finish:@"Sign out other devices"
        action:@selector(removeOthers:)
          back:@"Cancel"];
  _back.action = @selector(devices:);
}

- (void)removeOthers:(id)sender {
  NSString* secret = [_first.stringValue copy];
  if (!secret.length)
    return;
  [self showMessage:@"Devices"
             detail:@"Signing out other devices…"
       allowSignOut:NO];
  [_actions devicesRemovingOthersWithPassword:secret];
}

- (void)done:(id)sender {
  [self cancelOperation:sender];
}

- (void)goBack:(id)sender {
  if (_confirm)
    [self showCode:_preview];
  else
    [self showEmail];
}

- (void)showError:(NSString*)message {
  if (_recovering && _forgot) {
    _recovering = NO;
    _primary.enabled = _back.enabled = _forgot.enabled = YES;
    _primary.title = @"Sign in";
  }
  if (_primary.action == @selector(send:)) {
    _primary.enabled = YES;
    _primary.title = @"Create account";
    _back.enabled = YES;
    _first.enabled = YES;
  }
  if (_primary.action == @selector(saveCookies:))
    _primary.enabled = YES;
  _error.stringValue = message;
  [self makeFirstResponder:_first];
  NSAccessibilityPostNotification(_error,
                                  NSAccessibilityValueChangedNotification);
}

- (BOOL)readEmail {
  _email = [_first.stringValue
      stringByTrimmingCharactersInSet:NSCharacterSet
                                          .whitespaceAndNewlineCharacterSet];
  NSArray* parts = [_email componentsSeparatedByString:@"@"];
  if (parts.count != 2 || ![parts.firstObject length] ||
      ![parts.lastObject length] ||
      [_email rangeOfCharacterFromSet:NSCharacterSet
                                          .whitespaceAndNewlineCharacterSet]
              .location != NSNotFound) {
    [self showError:@"Enter a valid email address."];
    return NO;
  }
  return YES;
}

- (void)send:(id)sender {
  if (![self readEmail])
    return;
  _back.enabled = NO;
  _error.stringValue = @"";
  _first.enabled = NO;
  _primary.enabled = NO;
  _primary.title = @"Sending…";
  [_actions sendCode:_email recovery:NO];
}

- (void)next:(id)sender {
  NSString* code = [_first.stringValue
      stringByTrimmingCharactersInSet:NSCharacterSet
                                          .whitespaceAndNewlineCharacterSet];
  if (code.length != 6 ||
      [code
          rangeOfCharacterFromSet:
              [NSCharacterSet characterSetWithCharactersInString:@"0123456789"]
                  .invertedSet]
              .location != NSNotFound) {
    [self showError:@"Enter all six digits."];
    return;
  }
  _code = [code copy];
  if (_recovering) {
    [self start:@"Use your recovery key"
         detail:@"Enter the key you saved when you created your account."];
    _first =
        [self field:@"Recovery key" placeholder:@"Recovery key" secure:YES];
    [self finish:@"Continue" action:@selector(readKey:) back:@"Cancel reset"];
  } else if (_password) {
    NSString* password = _password;
    [self clearDraft];
    _committing = YES;
    _primary.enabled = _closeButton.enabled = _back.enabled = NO;
    _primary.title = @"Signing in…";
    [_actions login:_email password:password code:code];
  } else {
    [self showPassword];
  }
}

- (void)readKey:(id)sender {
  if (!_first.stringValue.length) {
    [self showError:@"Enter your recovery key."];
    return;
  }
  _keyDraft = [_first.stringValue copy];
  [self showPassword];
}

- (void)enable:(id)sender {
  NSString* secret = [_first.stringValue copy];
  if (secret.length < 15 || secret.length > 1024) {
    [self showError:@"Use between 15 and 1,024 characters."];
    return;
  }
  if (![secret isEqual:_confirm.stringValue]) {
    [self showError:@"The passwords don’t match. Try again."];
    [self makeFirstResponder:_confirm];
    return;
  }
  _committing = YES;
  _primary.enabled = _closeButton.enabled = _back.enabled = NO;
  _primary.title = @"Turning on sync…";
  NSString* code = _code;
  NSString* key = _keyDraft;
  [self clearDraft];
  _first.enabled = _confirm.enabled = NO;
  if (key)
    [_actions recover:_email code:code key:key password:secret];
  else
    [_actions enableSync:_email code:code password:secret];
}

- (void)signOut:(id)sender {
  [self start:@"Sign out of this Mac?"
       detail:
           @"Sync will stop. Your local data will stay on this Mac. Restart "
           @"Tangent before signing in again."];
  [self button:@"Sign out"
        action:@selector(confirmSignOut:)
          rect:NSMakeRect(kInset, _y, kColumn, 40)];
  _y += 50;
  [self finish:@"Cancel" action:@selector(done:) back:nil];
}

- (void)confirmSignOut:(id)sender {
  [self showMessage:@"Signing out…"
             detail:@"Your local data will stay on this Mac."
       allowSignOut:NO];
  _committing = YES;
  _primary.enabled = _closeButton.enabled = NO;
  _primary.title = @"Signing out…";
  [_actions signOut];
}
@end
