// Copyright 2026 The Tangent Authors
// Native account presentation, shared by the account coordinator and the
// offscreen interaction tests. No network, browser state or Keychain access.
#import <AppKit/AppKit.h>

@protocol TangentAccountActions <NSObject>
// One request to the account, as in sync/browser/src/account.rs. The reply comes
// on the main thread, and only while the same window is open.
- (void)perform:(NSDictionary*)request
          reply:(void (^)(NSDictionary* result))reply;
- (void)recover:(NSString*)email
         proofs:(NSDictionary*)proofs
       password:(NSString*)password;
- (void)enableSync:(NSString*)email
              code:(NSString*)code
          password:(NSString*)secret;
- (void)login:(NSString*)email
     password:(NSString*)password
         code:(NSString*)code;
- (void)resolveDeletions:(NSString*)token undo:(BOOL)undo;
- (void)updateCookies:(BOOL)enabled except:(NSString*)sites;
- (void)signOut;
- (void)signOutAndRemoveData;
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
  Close = 11,
  Remove = 14
};
constexpr int kPartRows = 17;

// What the person calls a kind of data.
NSString* AccountKind(NSString* kind) {
  static NSDictionary* names = @{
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
  return names[kind] ?: kind;
}

// `time` is in ms, or null.
NSString* AccountDate(id time) {
  if (![time isKindOfClass:NSNumber.class])
    return nil;
  NSDate* date =
      [NSDate dateWithTimeIntervalSince1970:[time doubleValue] / 1000];
  return [NSDateFormatter localizedStringFromDate:date
                                        dateStyle:NSDateFormatterLongStyle
                                        timeStyle:NSDateFormatterShortStyle];
}

NSString* AccountError(NSDictionary* result) {
  NSString* until = AccountDate(result[@"until"]);
  return until ? [NSString stringWithFormat:@"%@ Try again after %@.",
                                            result[@"error"], until]
               : result[@"error"];
}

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
  image.size = NSMakeSize(kSheetWidth, kPanelHeight + kPartRows * kRowHeight);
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
// Text only, for what isn't the main way on.
@property(nonatomic) BOOL link;
@end

@implementation TangentAccountButton {
  BOOL _hover;
}
@synthesize link = _link;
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
  BOOL link = self.link;
  BOOL remove = self.action == @selector(confirmRemoval:);
  BOOL destructive = self.action == @selector(signOut:) ||
                     self.action == @selector(reviewRemoval:) ||
                     self.action == @selector(erase:) ||
                     self.action == @selector(confirmErase:) ||
                     self.action == @selector(eraseByEmail:) ||
                     self.action == @selector(deleteEverywhere:);
  AccountPart part = close         ? AccountPart::Close
                     : link        ? AccountPart::Back
                     : remove      ? AccountPart::Remove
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
  if (remove)
    ink = NSColor.whiteColor;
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

// The panel owns only the draft. The coordinator owns the session, the one
// in-flight activation and the checked Keychain write.
@interface TangentAccountSheet : NSPanel <NSTextFieldDelegate>
- (instancetype)initWithActions:(id<TangentAccountActions>)actions
                            lab:(BOOL)lab;
@property(nonatomic, readonly) BOOL showingStatus;
@property(nonatomic, copy) NSDictionary* deletions;
@property(nonatomic) BOOL cookies;
@property(nonatomic, copy) NSArray<NSString*>* excludedSites;
- (void)showDevices:(NSArray*)devices;
- (void)showEmail;
- (void)showRemoval;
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
  // What `perform` gets at the end of a few pages, with what was typed so far.
  NSMutableDictionary* _draft;
  // Changes with every page, so that a late reply can't fill another one.
  NSUInteger _page;
  NSArray* _devices;
  NSButton* _forgot;
  NSButton* _others;
  NSPopUpButton* _choice;
  NSDatePicker* _moment;
  NSMutableArray<NSButton*>* _kinds;
  NSMutableArray<NSTextField*>* _fields;
  NSTextField* _first;
  NSTextField* _confirm;
  NSTextField* _error;
  NSButton* _primary;
  NSButton* _closeButton;
  NSButton* _back;
  // Changes that haven't been sent, when signing out. Nil: nobody knows.
  NSNumber* _unsent;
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
  ++_page;
  [self makeFirstResponder:nil];
  for (NSTextField* field in _fields)
    field.stringValue = @"";
  _code = nil;
  _password = nil;
  _preview = nil;
  _draft = nil;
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

- (NSButton*)link:(NSString*)title action:(SEL)action {
  TangentAccountButton* button = (TangentAccountButton*)[self
      button:title
      action:action
        rect:NSMakeRect(kInset, _y, kColumn, 30)];
  button.link = YES;
  _y += 30;
  return button;
}

// One of a list of choices.
- (void)option:(NSString*)title action:(SEL)action {
  [self button:title action:action rect:NSMakeRect(kInset, _y, kColumn, 40)];
  _y += 50;
}

- (NSButton*)check:(NSString*)title on:(BOOL)on action:(SEL)action {
  NSButton* check = [NSButton checkboxWithTitle:title
                                         target:self
                                         action:action];
  check.state = on ? NSControlStateValueOn : NSControlStateValueOff;
  check.frame = NSMakeRect(kInset, _y, kColumn, 24);
  [self.contentView addSubview:check];
  _y += 28;
  return check;
}

- (void)start:(NSString*)title detail:(NSString*)detail {
  ++_page;
  [self makeFirstResponder:nil];
  for (NSTextField* field in _fields)
    field.stringValue = @"";
  _fields = [NSMutableArray array];
  _committing = NO;
  _showingStatus = NO;
  self.defaultButtonCell = nil;
  self.initialFirstResponder = nil;
  self.contentView.subviews = @[];
  _first = _confirm = _error = nil;
  _back = _forgot = _others = nil;
  _choice = nil;
  _moment = nil;
  _kinds = nil;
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
  [_fields addObject:field];
  _y += 42;
  return field;
}

- (void)updateFocus {
  for (NSTextField* field in _fields) {
    TangentAccountWell* box = (TangentAccountWell*)field.superview;
    box.focused = field.currentEditor != nil;
    box.needsDisplay = YES;
  }
}

- (void)controlTextDidChange:(NSNotification*)notification {
  _error.stringValue = @"";
}

// The field editor handles Tab, paste and system input methods. Return goes to
// the next field, and after the last one it advances the form.
- (BOOL)control:(NSControl*)control
               textView:(NSTextView*)editor
    doCommandBySelector:(SEL)command {
  if (command == @selector(cancelOperation:)) {
    [self cancelOperation:control];
    return YES;
  }
  if (command != @selector(insertNewline:))
    return NO;
  if (control != _fields.lastObject && [_fields containsObject:(id)control])
    [self makeFirstResponder:_fields[[_fields indexOfObject:(id)control] + 1]];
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
    NSInteger step = action == @selector(send:)                     ? 1
                     : action == @selector(login:)                  ? 2
                     : action == @selector(next:) && !_password     ? 2
                     : action == @selector(next:) ||
                             action == @selector(enable:)           ? 3
                                                                    : 0;
    NSString* label =
        _recovering ? @"Reset"
        : step      ? [NSString stringWithFormat:@"%ld of 3", (long)step]
                    : @"";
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
    _back = [self link:back action:@selector(goBack:)];
  }
  [self setContentSize:NSMakeSize(kSheetWidth, _y + (back ? 17 : 28))];
  self.initialFirstResponder = _first ?: (NSView*)_primary;
  [self recalculateKeyViewLoop];
  [self makeFirstResponder:self.initialFirstResponder];
}

// Sends `request`. The page waits for the answer, and shows it if it's an
// error. `then` gets any other.
- (void)ask:(NSDictionary*)request then:(void (^)(NSDictionary*))then {
  NSUInteger page = _page;
  NSString* title = _primary.title;
  NSMutableArray<NSControl*>* controls = [_fields mutableCopy];
  for (NSView* view in self.contentView.subviews) {
    if ([view isKindOfClass:NSControl.class] &&
        ((NSControl*)view).enabled && view != _closeButton)
      [controls addObject:(NSControl*)view];
  }
  for (NSControl* control in controls)
    control.enabled = NO;
  _error.stringValue = @"";
  // Encrypting everything again can take minutes.
  BOOL long_one = [request[@"op"] isEqual:@"new-key"];
  _primary.title = long_one ? @"Encrypting everything…" : @"One moment…";
  // These answer with a key that's shown only once.
  if (long_one || [request[@"op"] isEqual:@"new-recovery-key"]) {
    _committing = YES;
    _closeButton.enabled = NO;
  }
  __weak TangentAccountSheet* weak = self;
  [_actions perform:request
              reply:^(NSDictionary* result) {
                TangentAccountSheet* sheet = weak;
                if (!sheet || sheet->_page != page)
                  return;
                for (NSControl* control in controls)
                  control.enabled = YES;
                sheet->_committing = NO;
                sheet->_closeButton.enabled = YES;
                sheet->_primary.title = title;
                if (!result[@"error"])
                  then(result);
                else if (sheet->_error)
                  [sheet showError:AccountError(result)];
                else
                  [sheet showMessage:sheet.title
                              detail:AccountError(result)
                        allowSignOut:NO];
              }];
}

- (void)cookieSwitch {
  [self check:@"Sync cookies to stay signed in"
           on:self.cookies
       action:@selector(toggleCookies:)];
  _y += 6;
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
  _y += 4;
  _forgot = [self link:@"Forgot password?" action:@selector(forgot:)];
  [self link:@"Sign out devices, or start over"
      action:@selector(withoutPassword:)];
  [self finish:@"Sign in" action:@selector(login:) back:@"Back"];
}

- (void)forgot:(id)sender {
  [self ask:@{@"op" : @"code", @"for" : @"recover", @"email" : _email}
       then:^(NSDictionary*) {
         self->_recovering = YES;
         [self showCode:nil];
       }];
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
  _code = nil;
  _draft = nil;
  _preview = _lab ? [preview copy] : nil;
  NSString* detail =
      [NSString stringWithFormat:
                    @"We sent a code to %@. Enter it within the time shown in "
                    @"the email.",
                    _email];
  // The other ways of section 6.2 that don't need the person's email.
  if (_recovering)
    detail = [detail
        stringByAppendingString:
            @"\n\nCan’t open it? If someone changed your password this week, "
            @"enter the old one instead. If this Mac was signed in before, "
            @"leave this empty."];
  [self start:_preview ? @"Enter the test code" : @"Check your email"
       detail:_preview ? [@"Local test code  " stringByAppendingString:_preview]
                       : detail];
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
    if (self.deletions)
      [self option:@"Review deletions…" action:@selector(reviewDeletions:)];
    [self option:@"Passwords, payments and cookies…"
          action:@selector(manageCookies:)];
    [self option:@"Devices and open tabs" action:@selector(devices:)];
    [self option:@"Bring back earlier data…" action:@selector(past:)];
    [self option:@"Password and account…" action:@selector(account:)];
    [self option:@"Sign out of this Mac" action:@selector(signOut:)];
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
  NSMutableString* text = [NSMutableString string];
  for (NSDictionary* count in self.deletions[@"counts"]) {
    NSString* kind = count[@"kind"];
    [text appendFormat:@"%@\n%@ to delete · %@ left\n\n", AccountKind(kind),
                       count[@"deleting"], count[@"left"]];
  }
  [self showList:text];
  [self option:@"Bring them back" action:@selector(restoreDeletions:)];
  [self option:@"Delete on all devices" action:@selector(deleteEverywhere:)];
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
  [self ask:@{@"op" : @"devices"}
       then:^(NSDictionary* result) {
         [self showDevices:result[@"devices"]];
       }];
}

- (void)showDevices:(NSArray*)devices {
  _devices = devices;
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
  if (devices.count > 1)
    [self option:@"Sign out another device…" action:@selector(confirmOthers:)];
  [self finish:@"Done" action:@selector(done:) back:nil];
}

- (void)confirmOthers:(id)sender {
  [self start:@"Sign out another device"
       detail:
           @"It stops syncing and keeps the data it has. To keep whoever has it "
           @"from signing in again, also change your password."];
  _choice = [[NSPopUpButton alloc]
      initWithFrame:NSMakeRect(kInset - 2, _y, kColumn + 4, 28)
          pullsDown:NO];
  _choice.accessibilityLabel = @"Device";
  for (NSDictionary* device in _devices) {
    if ([device[@"current"] boolValue])
      continue;
    // Two devices can have the same name, so no addItemWithTitle: here.
    NSMenuItem* item = [[NSMenuItem alloc] initWithTitle:device[@"name"]
                                                  action:nil
                                           keyEquivalent:@""];
    item.representedObject = device[@"id"];
    [_choice.menu addItem:item];
  }
  if (_devices.count > 2) {
    NSMenuItem* all = [[NSMenuItem alloc] initWithTitle:@"All other devices"
                                                 action:nil
                                          keyEquivalent:@""];
    all.representedObject = @"others";
    [_choice.menu addItem:all];
  }
  [self.contentView addSubview:_choice];
  _y += 42;
  _first = [self field:@"Password" placeholder:@"Account password" secure:YES];
  [self finish:@"Sign out" action:@selector(removeOthers:) back:@"Cancel"];
  _back.action = @selector(devices:);
}

- (void)removeOthers:(id)sender {
  if (!_first.stringValue.length)
    return;
  [self ask:@{
    @"op" : @"sign-out",
    @"devices" : _choice.selectedItem.representedObject,
    @"password" : _first.stringValue
  }
       then:^(NSDictionary*) {
         [self devices:nil];
       }];
}

// ---- The account ----

- (void)account:(id)sender {
  [self showMessage:@"Your account"
             detail:@"Checking your account…"
       allowSignOut:NO];
  [self ask:@{@"op" : @"account"}
       then:^(NSDictionary* info) {
         [self showAccount:info];
       }];
}

- (void)showAccount:(NSDictionary*)info {
  _email = info[@"email"];
  NSMutableString* detail = [_email mutableCopy];
  NSDictionary* request = info[@"request"];
  BOOL pending = [request isKindOfClass:NSDictionary.class];
  if (pending) {
    NSString* what =
        [request[@"what"] isEqual:@"email"]
            ? [NSString stringWithFormat:@"Your email address changes to %@",
                                         request[@"email"]]
            : @"Your recovery key changes";
    [detail appendFormat:@"\n\n%@ on %@.", what,
                         AccountDate(request[@"until"])];
  }
  NSString* erased = AccountDate(info[@"eraseAt"]);
  if (erased)
    [detail appendFormat:@"\n\nYour account will be erased on %@.", erased];
  [self start:@"Your account" detail:detail];
  if (pending || erased)
    [self option:erased ? @"Keep my account" : @"Cancel this change"
          action:@selector(keep:)];
  [self option:@"Change password…" action:@selector(changePassword:)];
  [self option:@"Change email address…" action:@selector(changeEmail:)];
  [self option:@"New recovery key…" action:@selector(newRecoveryKey:)];
  [self option:@"New encryption key…" action:@selector(newKey:)];
  [self option:@"Erase account…" action:@selector(erase:)];
  [self finish:@"Done" action:@selector(done:) back:nil];
}

- (void)keep:(id)sender {
  [self ask:@{@"op" : @"keep"}
       then:^(NSDictionary*) {
         [self account:nil];
       }];
}

// The last two fields of a page are a new password, typed twice.
- (NSString*)newPassword {
  NSString* password = _fields[_fields.count - 2].stringValue;
  NSString* again = _fields.lastObject.stringValue;
  if (password.length < 15 || password.length > 1024) {
    [self showError:@"Use between 15 and 1,024 characters."];
    return nil;
  }
  if (![password isEqual:again]) {
    [self showError:@"The passwords don’t match. Try again."];
    [self makeFirstResponder:_fields.lastObject];
    return nil;
  }
  return [password copy];
}

- (void)newPasswordFields {
  _y += 13;
  [self field:@"New password" placeholder:@"At least 15 characters" secure:YES];
  _y += 13;
  [self field:@"Confirm new password" placeholder:@"Enter it again" secure:YES];
  _y += 14;
}

- (void)changePassword:(id)sender {
  [self start:@"Change password" detail:_email];
  _first = [self field:@"Current password"
           placeholder:@"Account password"
                secure:YES];
  [self newPasswordFields];
  _others = [self check:@"Sign out my other devices" on:NO action:nil];
  _forgot = [self link:@"Forgot password?" action:@selector(resetHere:)];
  [self finish:@"Change password" action:@selector(savePassword:) back:@"Back"];
  _back.action = @selector(account:);
}

- (void)savePassword:(id)sender {
  NSString* password = [self newPassword];
  if (!password)
    return;
  [self ask:@{
    @"op" : @"change-password",
    @"password" : _first.stringValue,
    @"new" : password,
    @"others" : @(_others.state == NSControlStateValueOn)
  }
       then:^(NSDictionary*) {
         [self showMessage:@"Password changed"
                    detail:@"Use the new one the next time you sign in."
              allowSignOut:NO];
       }];
}

// A signed-in device is one of the two proofs, so a code or the recovery key
// is enough.
- (void)resetHere:(id)sender {
  [self continueWith:@{@"op" : @"recover"} code:@"recover"];
}

- (void)changeEmail:(id)sender {
  [self start:@"Change email address" detail:_email];
  _first = [self field:@"New email address"
           placeholder:@"you@example.com"
                secure:NO];
  _y += 13;
  [self field:@"Password" placeholder:@"Account password" secure:YES];
  [self finish:@"Continue" action:@selector(sendNewAddress:) back:@"Back"];
  _back.action = @selector(account:);
}

- (void)sendNewAddress:(id)sender {
  NSString* address = [self readAddress];
  if (!address)
    return;
  NSDictionary* draft = @{
    @"op" : @"change-email",
    @"new" : address,
    @"password" : _fields.lastObject.stringValue
  };
  [self ask:@{@"op" : @"code", @"for" : @"new-address", @"email" : address}
       then:^(NSDictionary*) {
         [self continueWith:draft code:@"account"];
       }];
}

- (void)newRecoveryKey:(id)sender {
  [self start:@"New recovery key"
       detail:
           @"For when you lost the one you have, or someone may have seen it. "
           @"The old key stops working."];
  _first = [self field:@"Password" placeholder:@"Account password" secure:YES];
  [self finish:@"Continue" action:@selector(sendForKey:) back:@"Back"];
  _back.action = @selector(account:);
}

- (void)sendForKey:(id)sender {
  if (_first.stringValue.length)
    [self continueWith:@{
      @"op" : @"new-recovery-key",
      @"password" : _first.stringValue
    }
                  code:@"account"];
}

- (void)newKey:(id)sender {
  [self start:@"New encryption key"
       detail:
           @"Only needed if someone may have copied the data on one of your "
           @"devices. Everything is encrypted again, and your other devices "
           @"are signed out."];
  _first = [self field:@"Current password"
           placeholder:@"Account password"
                secure:YES];
  [self newPasswordFields];
  [self finish:@"Continue" action:@selector(sendForNewKey:) back:@"Back"];
  _back.action = @selector(account:);
}

- (void)sendForNewKey:(id)sender {
  NSString* password = [self newPassword];
  if (password)
    [self continueWith:@{
      @"op" : @"new-key",
      @"password" : _first.stringValue,
      @"new" : password
    }
                  code:@"account"];
}

// Sends a code to the account's address, then asks for that or the recovery key.
- (void)continueWith:(NSDictionary*)draft code:(NSString*)purpose {
  [self ask:@{@"op" : @"code", @"for" : purpose, @"email" : _email}
       then:^(NSDictionary*) {
         [self showProof:draft];
       }];
}

- (void)showProof:(NSDictionary*)draft {
  NSString* op = draft[@"op"];
  BOOL reset = [op isEqual:@"recover"];
  // Without this proof, these two happen after 7 days.
  BOOL canWait =
      [op isEqual:@"change-email"] || [op isEqual:@"new-recovery-key"];
  [self start:@"Check your email"
       detail:[NSString
                  stringWithFormat:
                      @"Enter the code we sent to %@, or your recovery key.%@",
                      _email,
                      canWait ? @" If you have neither, leave it empty. The "
                                @"change then takes 7 days."
                              : @""]];
  _draft = [draft mutableCopy];
  _recovering = reset;
  _first = [self field:@"Code or recovery key" placeholder:@"" secure:YES];
  if ([op isEqual:@"change-email"]) {
    _y += 13;
    [self field:[@"Code sent to " stringByAppendingString:draft[@"new"]]
        placeholder:@"6 digits"
             secure:YES];
  }
  [self finish:@"Continue" action:@selector(sendProof:) back:@"Cancel"];
  _back.action = @selector(account:);
}

- (void)sendProof:(id)sender {
  NSMutableDictionary* draft = _draft;
  NSString* op = draft[@"op"];
  draft[@"proof"] = _first.stringValue;
  if ([op isEqual:@"recover"]) {
    if (_first.stringValue.length)
      [self showPassword];
    return;
  }
  if (_fields.count > 1)
    draft[@"newCode"] = _fields.lastObject.stringValue;
  [self ask:draft
       then:^(NSDictionary* result) {
         NSString* until = AccountDate(result[@"until"]);
         NSString* key = result[@"recovery"];
         if (key) {
           [self showMessage:@"Save your new recovery key"
                      detail:[NSString
                                 stringWithFormat:
                                     @"Keep this key somewhere safe. %@\n\n%@",
                                     until
                                         ? [NSString
                                               stringWithFormat:
                                                   @"It works from %@. Keep "
                                                   @"the old one until then.",
                                                   until]
                                         : @"The old one no longer works.",
                                     key]
                allowSignOut:NO];
           return;
         }
         NSString* address = draft[@"new"];
         [self showMessage:@"Change email address"
                    detail:until
                               ? [NSString
                                     stringWithFormat:
                                         @"Your address changes to %@ on %@. "
                                         @"You can cancel this on any device "
                                         @"that’s signed in.",
                                         address, until]
                               : [NSString stringWithFormat:
                                               @"Your address is now %@.",
                                               address]
              allowSignOut:NO];
       }];
}

- (void)erase:(id)sender {
  [self start:@"Erase account?"
       detail:
           @"Your account and the copy of your data in it are erased after 7 "
           @"days. Until then you can change your mind here. Your devices keep "
           @"the data they have."];
  _first = [self field:@"Password" placeholder:@"Account password" secure:YES];
  [self finish:@"Erase account" action:@selector(confirmErase:) back:@"Cancel"];
  _back.action = @selector(account:);
}

- (void)confirmErase:(id)sender {
  if (_first.stringValue.length)
    [self ask:@{@"op" : @"erase", @"password" : _first.stringValue}
         then:^(NSDictionary*) {
           [self account:nil];
         }];
}

// ---- Without the password or a signed-in device ----

- (void)withoutPassword:(id)sender {
  [self ask:@{@"op" : @"code", @"for" : @"account", @"email" : _email}
       then:^(NSDictionary*) {
         [self start:@"Check your email"
              detail:[NSString
                         stringWithFormat:
                             @"Enter the code we sent to %@. You can sign out "
                             @"all your devices, or erase the account to start "
                             @"over with the same address.\n\nErasing takes 7 "
                             @"days. Signing in stops it.",
                             self->_email]];
         self->_first = [self field:@"Code"
                        placeholder:@"6 digits"
                             secure:YES];
         self->_y += 14;
         [self option:@"Erase account" action:@selector(eraseByEmail:)];
         [self finish:@"Sign out all devices"
               action:@selector(signOutByEmail:)
                 back:@"Back"];
       }];
}

- (void)signOutByEmail:(id)sender {
  if (_first.stringValue.length)
    [self ask:@{
      @"op" : @"sign-out",
      @"devices" : @"all",
      @"email" : _email,
      @"proof" : _first.stringValue
    }
         then:^(NSDictionary*) {
           [self showMessage:@"Signed out"
                      detail:@"All your devices are signed out. They keep the "
                             @"data they have."
                allowSignOut:NO];
         }];
}

- (void)eraseByEmail:(id)sender {
  if (_first.stringValue.length)
    [self ask:@{
      @"op" : @"erase",
      @"email" : _email,
      @"proof" : _first.stringValue
    }
         then:^(NSDictionary* result) {
           [self showMessage:@"Erase account"
                      detail:[NSString
                                 stringWithFormat:
                                     @"Your account will be erased on %@, and "
                                     @"your devices are signed out. Sign in "
                                     @"before then to keep it.",
                                     AccountDate(result[@"until"])]
                allowSignOut:NO];
         }];
}

// ---- Earlier data ----

- (void)past:(id)sender {
  [self showMessage:@"Bring back earlier data"
             detail:@"Downloading the last 30 days…"
       allowSignOut:NO];
  [self ask:@{@"op" : @"history"}
       then:^(NSDictionary* result) {
         [self showPast:result];
       }];
}

- (void)showPast:(NSDictionary*)result {
  [self start:@"Bring back earlier data"
       detail:
           @"Pick a moment before something went missing or was changed. You "
           @"then choose what to bring back. Nothing is deleted."];
  _moment =
      [[NSDatePicker alloc] initWithFrame:NSMakeRect(kInset, _y, kColumn, 28)];
  _moment.datePickerStyle = NSDatePickerStyleTextFieldAndStepper;
  _moment.datePickerElements =
      NSDatePickerElementFlagYearMonthDay | NSDatePickerElementFlagHourMinute;
  _moment.accessibilityLabel = @"Moment";
  NSDate* since = [NSDate
      dateWithTimeIntervalSince1970:[result[@"since"] doubleValue] / 1000];
  _moment.minDate = since;
  _moment.maxDate = NSDate.date;
  _moment.dateValue =
      [since laterDate:[NSDate dateWithTimeIntervalSinceNow:-3600]];
  [self.contentView addSubview:_moment];
  _y += 44;
  [self option:@"Changes replaced by another device"
        action:@selector(replaced:)];
  [self finish:@"Show what changed" action:@selector(compare:) back:@"Cancel"];
  _back.action = @selector(done:);
}

- (void)compare:(id)sender {
  long long moment = _moment.dateValue.timeIntervalSince1970 * 1000;
  [self ask:@{@"op" : @"compare", @"moment" : @(moment)}
       then:^(NSDictionary* result) {
         [self showFound:result[@"kinds"]];
       }];
}

- (void)replaced:(id)sender {
  [self ask:@{@"op" : @"replaced"}
       then:^(NSDictionary* result) {
         [self showFound:result[@"kinds"]];
       }];
}

- (void)showFound:(NSArray*)kinds {
  if (!kinds.count) {
    [self showMessage:@"Bring back earlier data"
               detail:@"There’s nothing to bring back."
         allowSignOut:NO];
    return;
  }
  [self start:@"What to bring back"
       detail:@"What was deleted comes back, and what was changed goes back to "
              @"how it was."];
  NSMutableArray* boxes = [NSMutableArray array];
  NSMutableString* names = [NSMutableString string];
  for (NSDictionary* kind in kinds) {
    NSString* title = AccountKind(kind[@"kind"]);
    NSButton* box = [self
         check:[NSString stringWithFormat:@"%@ (%@)", title, kind[@"count"]]
            on:NO
        action:nil];
    box.identifier = kind[@"kind"];
    [boxes addObject:box];
    [names appendFormat:@"%@\n", title];
    for (NSString* name in kind[@"names"]) {
      if (name.length)
        [names appendFormat:@"  %@\n", name];
    }
  }
  _kinds = boxes;
  _y += 8;
  [self showList:names];
  [self finish:@"Bring back" action:@selector(putBack:) back:@"Cancel"];
  _back.action = @selector(done:);
}

- (void)putBack:(id)sender {
  NSMutableArray* chosen = [NSMutableArray array];
  for (NSButton* box in _kinds) {
    if (box.state == NSControlStateValueOn)
      [chosen addObject:box.identifier];
  }
  if (!chosen.count)
    return;
  [self ask:@{@"op" : @"put-back", @"kinds" : chosen}
       then:^(NSDictionary*) {
         [self showMessage:@"Bring back earlier data"
                    detail:@"Done. It also appears on your other devices."
              allowSignOut:NO];
       }];
}

- (void)done:(id)sender {
  [self cancelOperation:sender];
}

- (void)goBack:(id)sender {
  if ([_draft[@"op"] isEqual:@"recover"])
    [self account:sender];
  else if (_confirm)
    [self showCode:_preview];
  else
    [self showEmail];
}

- (void)showError:(NSString*)message {
  if (_primary.action == @selector(saveCookies:))
    _primary.enabled = YES;
  _error.stringValue = message;
  // There's room for one line. What's below moves down for more.
  CGFloat bottom = NSMaxY(_error.frame);
  CGFloat more =
      ceil([_error sizeThatFits:NSMakeSize(kColumn, 1000)].height) -
      NSHeight(_error.frame);
  if (_error && more > 0) {
    for (NSView* view in self.contentView.subviews) {
      if (NSMinY(view.frame) >= bottom - 2)
        [view setFrameOrigin:NSMakePoint(NSMinX(view.frame),
                                         NSMinY(view.frame) + more)];
    }
    [_error setFrameSize:NSMakeSize(kColumn, NSHeight(_error.frame) + more)];
    NSSize size = self.contentView.frame.size;
    [self setContentSize:NSMakeSize(size.width, size.height + more)];
  }
  [self makeFirstResponder:_first];
  NSAccessibilityPostNotification(_error,
                                  NSAccessibilityValueChangedNotification);
}

// The address in the first field, if it can be one.
- (NSString*)readAddress {
  NSString* address = [_first.stringValue
      stringByTrimmingCharactersInSet:NSCharacterSet
                                          .whitespaceAndNewlineCharacterSet];
  NSArray* parts = [address componentsSeparatedByString:@"@"];
  if (parts.count != 2 || ![parts.firstObject length] ||
      ![parts.lastObject length] ||
      [address rangeOfCharacterFromSet:NSCharacterSet
                                           .whitespaceAndNewlineCharacterSet]
              .location != NSNotFound) {
    [self showError:@"Enter a valid email address."];
    return nil;
  }
  return address;
}

- (BOOL)readEmail {
  NSString* address = [self readAddress];
  if (address)
    _email = address;
  return address != nil;
}

- (void)send:(id)sender {
  if ([self readEmail])
    [self ask:@{@"op" : @"code", @"for" : @"sign-up", @"email" : _email}
         then:^(NSDictionary*) {
           [self showCode:nil];
         }];
}

- (void)next:(id)sender {
  NSString* code = [_first.stringValue
      stringByTrimmingCharactersInSet:NSCharacterSet
                                          .whitespaceAndNewlineCharacterSet];
  BOOL isCode =
      code.length == 6 &&
      [code
          rangeOfCharacterFromSet:
              [NSCharacterSet characterSetWithCharactersInString:@"0123456789"]
                  .invertedSet]
              .location == NSNotFound;
  // Instead of the code, the page also accepts the old password or nothing.
  BOOL other = _recovering && (!code.length || code.length >= 15);
  if (!isCode && !other) {
    [self showError:@"Enter all six digits."];
    return;
  }
  _code = isCode ? [code copy] : nil;
  if (_recovering) {
    _draft = [NSMutableDictionary dictionary];
    if (isCode)
      _draft[@"code"] = _code;
    else if (code.length)
      _draft[@"previous"] = [_first.stringValue copy];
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
  _draft[@"key"] = [_first.stringValue copy];
  [self showPassword];
}

- (void)enable:(id)sender {
  NSString* secret = [self newPassword];
  if (!secret)
    return;
  NSDictionary* proofs = _draft;
  if ([proofs[@"op"] isEqual:@"recover"]) {
    NSMutableDictionary* request = [proofs mutableCopy];
    request[@"new"] = secret;
    [self ask:request
         then:^(NSDictionary*) {
           [self showMessage:@"Password reset"
                      detail:@"Your other devices are signed out. Sign in there "
                             @"with the new password."
                allowSignOut:NO];
         }];
    return;
  }
  _committing = YES;
  _primary.enabled = _closeButton.enabled = _back.enabled = NO;
  _primary.title = proofs ? @"Resetting…" : @"Turning on sync…";
  NSString* code = _code;
  [self clearDraft];
  _first.enabled = _confirm.enabled = NO;
  if (proofs)
    [_actions recover:_email proofs:proofs password:secret];
  else
    [_actions enableSync:_email code:code password:secret];
}

- (void)signOut:(id)sender {
  [self showMessage:@"Sign out of this Mac?"
             detail:@"Checking for changes that haven’t been sent…"
       allowSignOut:NO];
  NSUInteger page = _page;
  __weak TangentAccountSheet* weak = self;
  [_actions perform:@{@"op" : @"unsent"}
              reply:^(NSDictionary* result) {
                TangentAccountSheet* sheet = weak;
                if (!sheet || sheet->_page != page)
                  return;
                id count = result[@"count"];
                sheet->_unsent =
                    [count isKindOfClass:NSNumber.class] ? count : nil;
                [sheet chooseSignOut];
              }];
}

- (void)chooseSignOut {
  NSString* detail = @"Sync stops on this Mac. Keep the data that’s here, or "
                     @"remove it. Your account and other devices keep theirs.";
  long long count = _unsent.longLongValue;
  if (!_unsent) {
    detail = [detail
        stringByAppendingString:
            @"\n\nTangent can’t check whether all changes have been sent. Your "
            @"other devices may not have the latest ones."];
  } else if (count) {
    detail = [detail
        stringByAppendingFormat:
            @"\n\n%@ sent yet, so your other devices don’t have %@. Stay "
            @"online for a moment to send %@ first.",
            count == 1 ? @"One change hasn’t been"
                       : [NSString stringWithFormat:@"%lld changes haven’t been",
                                                    count],
            count == 1 ? @"it" : @"them", count == 1 ? @"it" : @"them"];
  }
  [self start:@"Sign out of this Mac?" detail:detail];
  [self option:@"Remove data from this Mac…" action:@selector(reviewRemoval:)];
  [self finish:@"Keep data on this Mac"
        action:@selector(confirmSignOut:)
          back:@"Cancel"];
  _back.action = @selector(done:);
}

- (void)confirmSignOut:(id)sender {
  [self showMessage:@"Signing out…"
             detail:@"Your local data will stay on this Mac."
       allowSignOut:NO];
  [self hold:@"Signing out…"];
  [_actions signOut];
}

// Nothing here may look like an ordinary question: it can't be undone, and some
// of it is nowhere else. Return and Escape leave everything as it is.
- (void)reviewRemoval:(id)sender {
  [self start:@"Permanently remove everything?"
       detail:
           @"Every profile and space on this Mac is erased, with its passwords, "
           @"cookies, history, bookmarks, tabs, extensions and settings."];
  [self warn:@"You can’t undo this."];
  [self warn:@"Data that sync never sends is lost for good, such as what "
             @"extensions and websites store on this Mac, your downloads list, "
             @"history older than 90 days and cookies you left out of sync."];
  long long count = _unsent.longLongValue;
  if (!_unsent)
    [self warn:@"Changes that haven’t been sent are lost too. Tangent can’t "
               @"check whether there are any."];
  else if (count)
    [self warn:count == 1
                   ? @"One change hasn’t been sent yet. It’s lost too."
                   : [NSString stringWithFormat:@"%lld changes haven’t been "
                                                @"sent yet. They’re lost too.",
                                                count]];
  _y += 4;
  [self text:@"Your account, your other devices and the files in your Downloads "
             @"folder stay as they are. Tangent restarts as if it were new."
        size:13
      weight:NSFontWeightRegular
       muted:YES];
  _y += 18;
  // As large as the main button, which here keeps everything.
  [self button:@"Permanently remove everything"
        action:@selector(confirmRemoval:)
          rect:NSMakeRect(kInset - 4, _y - 4, kColumn + 8, 52)];
  _y += 54;
  [self finish:@"Cancel" action:@selector(done:) back:nil];
}

// A line that nobody should miss.
- (void)warn:(NSString*)text {
  constexpr CGFloat kIcon = 18, kIndent = 28;
  NSColor* red = AccountColor(0xb12a37, 0xffaaaa);
  NSImageView* icon = [NSImageView
      imageViewWithImage:[NSImage
                             imageWithSystemSymbolName:
                                 @"exclamationmark.triangle.fill"
                              accessibilityDescription:@"Warning"]];
  icon.symbolConfiguration =
      [NSImageSymbolConfiguration configurationWithPointSize:14
                                                      weight:NSFontWeightBold];
  icon.contentTintColor = red;
  icon.frame = NSMakeRect(kInset, _y, kIcon, kIcon);
  [self.contentView addSubview:icon];
  NSTextField* label = [self text:text
                             size:14
                           weight:NSFontWeightSemibold
                            muted:NO];
  label.textColor = red;
  CGFloat top = NSMinY(label.frame), width = kColumn - kIndent;
  label.preferredMaxLayoutWidth = width;
  CGFloat height = ceil([label sizeThatFits:NSMakeSize(width, 1000)].height);
  label.frame = NSMakeRect(kInset - 2 + kIndent, top, width, height);
  _y = top + MAX(height, kIcon) + 12;
}

- (void)confirmRemoval:(id)sender {
  [self showRemoval];
  [_actions signOutAndRemoveData];
}

- (void)showRemoval {
  [self showMessage:@"Removing data from this Mac…"
             detail:@"Tangent signs out first, and removes nothing if that "
                    @"fails. Then it restarts and erases everything. If it’s "
                    @"interrupted, it goes on the next time Tangent opens."
       allowSignOut:NO];
  [self hold:@"Removing…"];
}

// Keeps the page until the coordinator shows another one.
- (void)hold:(NSString*)title {
  _committing = YES;
  _primary.enabled = _closeButton.enabled = NO;
  _primary.title = title;
}
@end
