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
// The brand is the only text in this artwork.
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
  Remove = 14,
  Card = 17,
  Chip = 18,
  Laptop = 21,
  Icons = 22
};
constexpr int kPartRows = 25;
// A card's small button. The artwork has it at this size only.
constexpr CGFloat kChipWidth = 76;
constexpr CGFloat kChipHeight = 30;
constexpr CGFloat kCardInset = 14;
constexpr CGFloat kCardLimit = 330;
constexpr CGFloat kChoiceHeight = 46;

// The full-width Secant buttons include room for the shadow on each side.
constexpr CGFloat kButtonHeight = 44;
constexpr CGFloat kButtonMargin = (kRowHeight - kButtonHeight) / 2;

NSRect AccountButtonFrame(CGFloat y) {
  return NSInsetRect(NSMakeRect(kInset, y, kColumn, kButtonHeight),
                     -kButtonMargin, -kButtonMargin);
}

// Small pictures in the artwork, in this order, twelve in a row.
enum class AccountIcon {
  Key,
  Laptop,
  History,
  UserRound,
  SignOut,
  Lock,
  Mail,
  Recovery,
  KeyRenew,
  Trash,
  Undo,
  Swap,
  Bookmark,
  Space,
  Home,
  Contact,
  Puzzle,
  Words,
  Shield,
  Cog,
  Sliders,
  CreditCard,
  Bank,
  Search,
  Eye,
  EyeOff
};
constexpr int kIconsInRow = 12;
constexpr CGFloat kIconCell = 36;
constexpr CGFloat kIconSize = 18;
// Where a row's words start, after its icon.
constexpr CGFloat kWords = kCardInset + kIconSize + 12;

AccountIcon AccountKindIcon(NSString* kind) {
  static NSDictionary* icons = @{
    @"item" : @(static_cast<int>(AccountIcon::Bookmark)),
    @"profile" : @(static_cast<int>(AccountIcon::UserRound)),
    @"space" : @(static_cast<int>(AccountIcon::Space)),
    @"address" : @(static_cast<int>(AccountIcon::Home)),
    @"form" : @(static_cast<int>(AccountIcon::Contact)),
    @"extension" : @(static_cast<int>(AccountIcon::Puzzle)),
    @"extension-data" : @(static_cast<int>(AccountIcon::Puzzle)),
    @"word" : @(static_cast<int>(AccountIcon::Words)),
    @"permission" : @(static_cast<int>(AccountIcon::Shield)),
    @"setting" : @(static_cast<int>(AccountIcon::Cog)),
    @"site-setting" : @(static_cast<int>(AccountIcon::Sliders)),
    @"password" : @(static_cast<int>(AccountIcon::Key)),
    @"card" : @(static_cast<int>(AccountIcon::CreditCard)),
    @"iban" : @(static_cast<int>(AccountIcon::Bank)),
    @"search" : @(static_cast<int>(AccountIcon::Search))
  };
  NSNumber* icon = icons[kind];
  return icon ? static_cast<AccountIcon>(icon.intValue) : AccountIcon::Cog;
}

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
    @"iban" : @"IBANs",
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
                    CGFloat opacity = 1,
                    NSCompositingOperation operation =
                        NSCompositingOperationSourceOver) {
  NSImage* image = AccountArt(view);
  NSRect source =
      NSMakeRect((kSheetWidth - NSWidth(target)) / 2,
                 image.size.height - top - height, NSWidth(target), height);
  [image drawInRect:target
            fromRect:source
           operation:operation
            fraction:opacity
      respectFlipped:YES
               hints:nil];
}

void DrawAccountIcon(NSView* view,
                     AccountIcon icon,
                     NSPoint origin,
                     CGFloat opacity) {
  NSImage* image = AccountArt(view);
  int index = static_cast<int>(icon);
  CGFloat row = static_cast<int>(AccountPart::Icons) + index / kIconsInRow;
  CGFloat x = (kSheetWidth - kIconsInRow * kIconCell) / 2 +
              (index % kIconsInRow + .5) * kIconCell - kIconSize / 2;
  CGFloat top =
      kPanelHeight + (row + .5) * kRowHeight - kIconSize / 2 + kIconSize;
  [image drawInRect:NSMakeRect(origin.x, origin.y, kIconSize, kIconSize)
            fromRect:NSMakeRect(x, image.size.height - top, kIconSize,
                                kIconSize)
           operation:NSCompositingOperationSourceOver
            fraction:opacity
      respectFlipped:YES
               hints:nil];
}

void DrawControl(NSView* view,
                 AccountPart part,
                 int state,
                 CGFloat opacity = 1,
                 NSCompositingOperation operation =
                     NSCompositingOperationSourceOver) {
  CGFloat height = NSHeight(view.bounds);
  CGFloat top = kPanelHeight + (static_cast<int>(part) + state) * kRowHeight;
  DrawAccountArt(view, top + (kRowHeight - height) / 2, height, view.bounds,
                 opacity, operation);
}

void DrawChevron(CGFloat x, CGFloat middle, BOOL down, CGFloat size,
                 NSColor* ink) {
  NSBezierPath* chevron = [NSBezierPath bezierPath];
  if (down) {
    [chevron moveToPoint:NSMakePoint(x - size / 2, middle - size / 2)];
    [chevron lineToPoint:NSMakePoint(x + size / 2, middle + size / 2)];
    [chevron lineToPoint:NSMakePoint(x + size * 1.5, middle - size / 2)];
  } else {
    [chevron moveToPoint:NSMakePoint(x, middle - size)];
    [chevron lineToPoint:NSMakePoint(x + size, middle)];
    [chevron lineToPoint:NSMakePoint(x, middle + size)];
  }
  chevron.lineWidth = 1.6;
  chevron.lineCapStyle = NSLineCapStyleRound;
  chevron.lineJoinStyle = NSLineJoinStyleRound;
  [ink set];
  [chevron stroke];
}

// Goes to `target` without passing it, as Secant's springs do. `period` is
// about how long it takes.
struct AccountSpring {
  CGFloat value = 0;
  CGFloat speed = 0;
  bool Step(CGFloat target, CGFloat period, CGFloat seconds) {
    const CGFloat rate = 2 * M_PI / period, off = value - target;
    const CGFloat pull = speed + rate * off, left = exp(-rate * seconds);
    value = target + (off + pull * seconds) * left;
    speed = (speed - rate * pull * seconds) * left;
    if (fabs(value - target) < .002 && fabs(speed) < .05) {
      *this = {target};
      return false;
    }
    return true;
  }
};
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
}
@end

// As wide as the column. Only the plain middle stretches.
@interface TangentAccountCard : NSView
@end

@implementation TangentAccountCard
- (BOOL)isFlipped {
  return YES;
}
- (void)drawRect:(NSRect)dirty {
  constexpr CGFloat kEnd = 22;
  CGFloat top = kPanelHeight + static_cast<int>(AccountPart::Card) * kRowHeight;
  CGFloat middle = NSHeight(self.bounds) - 2 * kEnd;
  DrawAccountArt(self, top, kEnd, NSMakeRect(0, 0, kColumn, kEnd));
  DrawAccountArt(self, top + kEnd, kRowHeight - 2 * kEnd,
                 NSMakeRect(0, kEnd, kColumn, middle));
  DrawAccountArt(self, top + kRowHeight - kEnd, kEnd,
                 NSMakeRect(0, kEnd + middle, kColumn, kEnd));
}
@end

@interface TangentAccountLaptop : NSView
@end

@implementation TangentAccountLaptop
- (void)drawRect:(NSRect)dirty {
  DrawControl(self, AccountPart::Laptop, 0);
}
@end

@interface TangentAccountIcon : NSView
@property(nonatomic) AccountIcon icon;
@end

@implementation TangentAccountIcon
@synthesize icon = _icon;
- (BOOL)isFlipped {
  return YES;
}
- (void)drawRect:(NSRect)dirty {
  DrawAccountIcon(self, _icon, NSZeroPoint, 1);
}
@end

// The rows of a card, which scroll when there are many.
@interface TangentAccountRows : NSView
// Starts a row at the bottom, under a line, and answers where that is.
- (CGFloat)next;
@end

@implementation TangentAccountRows {
  NSMutableArray<NSNumber*>* _rules;
}
- (CGFloat)next {
  CGFloat y = NSHeight(self.frame);
  _rules = _rules ?: [NSMutableArray array];
  if (y)
    [_rules addObject:@(y)];
  return y;
}
- (BOOL)isFlipped {
  return YES;
}
- (void)drawRect:(NSRect)dirty {
  [[AccountColor(0x252035, 0xffffff) colorWithAlphaComponent:.1] set];
  for (NSNumber* y in _rules)
    NSRectFillUsingOperation(NSMakeRect(kCardInset, y.doubleValue,
                                        kColumn - 2 * kCardInset, .5),
                             NSCompositingOperationSourceOver);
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

@protocol AccountPresentation <NSObject>
@property(nonatomic, readonly) BOOL enteringCode;
@property(nonatomic) BOOL onboarding;
@end

@interface TangentAccountControl : NSButton
@end

@implementation TangentAccountControl
- (BOOL)acceptsFirstResponder {
  if (![(id<AccountPresentation>)self.window enteringCode] &&
      ![(id<AccountPresentation>)self.window onboarding] &&
      ![NSApp isFullKeyboardAccessEnabled])
    return [super acceptsFirstResponder];
  return self.enabled && !self.hiddenOrHasHiddenAncestor;
}
- (BOOL)canBecomeKeyView {
  // A borderless button can accept first responder and still be skipped
  // by Tab. Only opt visible buttons into the keyboard navigation loop.
  if (![(id<AccountPresentation>)self.window enteringCode] &&
      ![(id<AccountPresentation>)self.window onboarding] &&
      ![NSApp isFullKeyboardAccessEnabled])
    return [super canBecomeKeyView];
  return self.window && self.acceptsFirstResponder;
}
@end

@interface TangentAccountButton : TangentAccountControl
// Text only, for what isn't the main way on.
@property(nonatomic) BOOL link;
// The same, at the end of a field's name.
@property(nonatomic) BOOL aside;
// An aside that shows or hides what is under it.
@property(nonatomic) BOOL discloses;
// A card's small button.
@property(nonatomic) BOOL chip;
// A whole row of a card, which leads on to another page.
@property(nonatomic) BOOL row;
// Only its icon, at the end of a field.
@property(nonatomic) BOOL bare;
@property(nonatomic) AccountIcon icon;
// What it's drawn as, when it's made of the artwork.
@property(nonatomic, readonly) AccountPart part;
// It takes something away.
@property(nonatomic, readonly) BOOL leaves;
// It shows another page, where a row has a chevron.
@property(nonatomic, readonly) BOOL leadsOn;
- (void)showProgress:(NSString*)title;
- (void)stopProgress;
// Moves the hover and the press on by this time. Answers whether there's more.
- (BOOL)step:(CGFloat)seconds;
@end

@implementation TangentAccountButton {
  NSProgressIndicator* _spinner;
  BOOL _hover;
  // How much of the hover and of the press shows, from 0 to 1.
  AccountSpring _lit;
  AccountSpring _down;
  CADisplayLink* _frames;
}
@synthesize link = _link;
@synthesize aside = _aside;
@synthesize discloses = _discloses;
@synthesize chip = _chip;
@synthesize row = _row;
@synthesize bare = _bare;
@synthesize icon = _icon;
- (instancetype)initWithFrame:(NSRect)frame {
  self = [super initWithFrame:frame];
  if (self) {
    [self addTrackingArea:[[NSTrackingArea alloc]
                              initWithRect:NSZeroRect
                                   options:NSTrackingMouseEnteredAndExited |
                                           NSTrackingCursorUpdate |
                                           NSTrackingActiveInKeyWindow |
                                           NSTrackingInVisibleRect
                                     owner:self
                                  userInfo:nil]];
  }
  return self;
}
- (void)cursorUpdate:(NSEvent*)event {
  if ([(id<AccountPresentation>)self.window enteringCode]) {
    [(self.enabled ? NSCursor.pointingHandCursor : NSCursor.arrowCursor) set];
  } else if ([(id<AccountPresentation>)self.window onboarding]) {
    NSCursor* cursor = self.enabled && (self.link || self.aside)
                           ? NSCursor.pointingHandCursor : NSCursor.arrowCursor;
    [cursor set];
  } else {
    [super cursorUpdate:event];
  }
}
- (void)mouseEntered:(NSEvent*)event {
  _hover = YES;
  [self move];
}
- (void)mouseExited:(NSEvent*)event {
  _hover = NO;
  [self move];
}
- (BOOL)step:(CGFloat)seconds {
  BOOL pressed = self.enabled && self.cell.isHighlighted;
  // It goes down at once, and comes back by itself.
  if (pressed)
    _down = {1};
  BOOL more = _lit.Step(self.enabled && _hover, .22, seconds);
  return (!pressed && _down.Step(0, .14, seconds)) || more;
}
- (void)move {
  self.needsDisplay = YES;
  if (_frames)
    return;
  if (!self.window.visible) {
    while ([self step:1]) {
    }
    return;
  }
  _frames = [self displayLinkWithTarget:self selector:@selector(frame:)];
  [_frames addToRunLoop:NSRunLoop.currentRunLoop forMode:NSRunLoopCommonModes];
}
- (void)frame:(CADisplayLink*)frames {
  self.needsDisplay = YES;
  if (![self step:frames.targetTimestamp - frames.timestamp])
    [self stopFrames];
}
- (void)stopFrames {
  [_frames invalidate];
  _frames = nil;
}
- (void)viewWillMoveToWindow:(NSWindow*)window {
  [super viewWillMoveToWindow:window];
  [self stopFrames];
  if (!window)
    [self stopProgress];
}
- (void)updateSpinnerAppearance {
  // The raised face is light on a dark sheet and dark on a light one.
  if (_spinner && self.part == AccountPart::Primary) {
    _spinner.appearance = [NSAppearance
        appearanceNamed:AccountDark(self.effectiveAppearance)
                            ? NSAppearanceNameAqua
                            : NSAppearanceNameDarkAqua];
  }
}
- (void)viewDidChangeEffectiveAppearance {
  [super viewDidChangeEffectiveAppearance];
  [self updateSpinnerAppearance];
}
- (void)showProgress:(NSString*)title {
  self.title = title;
  _spinner = [NSProgressIndicator new];
  _spinner.style = NSProgressIndicatorStyleSpinning;
  _spinner.indeterminate = YES;
  _spinner.displayedWhenStopped = NO;
  _spinner.controlSize = NSControlSizeSmall;
  [_spinner sizeToFit];
  [_spinner setFrameOrigin:NSMakePoint(
      kButtonMargin + 16,
      round(NSMidY(self.bounds) - NSHeight(_spinner.frame) / 2))];
  [self updateSpinnerAppearance];
  [self addSubview:_spinner];
  [_spinner startAnimation:nil];
}
- (void)stopProgress {
  [_spinner stopAnimation:nil];
  [_spinner removeFromSuperview];
  _spinner = nil;
}
- (BOOL)leaves {
  return self.action == @selector(signOut:) ||
         self.action == @selector(reviewRemoval:) ||
         self.action == @selector(erase:) ||
         self.action == @selector(confirmErase:) ||
         self.action == @selector(eraseByEmail:) ||
         self.action == @selector(deleteEverywhere:);
}
- (BOOL)leadsOn {
  return !self.leaves && self.action != @selector(keep:);
}
- (AccountPart)part {
  return self.action == @selector(cancelOperation:)  ? AccountPart::Close
         : self.chip                                 ? AccountPart::Chip
         : self.link                                 ? AccountPart::Back
         : self.action == @selector(confirmRemoval:) ? AccountPart::Remove
         : self.leaves                               ? AccountPart::Danger
                                                     : AccountPart::Primary;
}
- (NSRect)focusRingMaskBounds {
  if (self.row)
    return NSInsetRect(self.bounds, 5, 4);
  if (self.bare)
    return NSInsetRect(self.bounds, 3, 3);
  if (self.aside || self.link || self.chip || self.part == AccountPart::Close)
    return self.bounds;
  return NSInsetRect(self.bounds, kButtonMargin, kButtonMargin);
}
- (void)drawFocusRingMask {
  if (self.row || self.bare || self.aside) {
    [self wash];
    return;
  }
  // The borderless cell knows only the title. Match the exported push_button
  // instead, including Secant's squircle corners (1.6 radii along each edge).
  NSRect face = self.focusRingMaskBounds;
  CGFloat radius =
      self.part == AccountPart::Close ? 10 : round(NSHeight(face) * .29);
  CGFloat reach = MIN(radius * 1.6, NSHeight(face) / 2);
  // A cubic tangent to both edges, meeting x^4 + y^4 = 1 at its midpoint.
  CGFloat inset = reach * .091;
  CGFloat x = NSMinX(face), y = NSMinY(face);
  CGFloat right = NSMaxX(face), bottom = NSMaxY(face);
  NSBezierPath* path = [NSBezierPath bezierPath];
  [path moveToPoint:NSMakePoint(x + reach, y)];
  [path lineToPoint:NSMakePoint(right - reach, y)];
  [path curveToPoint:NSMakePoint(right, y + reach)
       controlPoint1:NSMakePoint(right - inset, y)
       controlPoint2:NSMakePoint(right, y + inset)];
  [path lineToPoint:NSMakePoint(right, bottom - reach)];
  [path curveToPoint:NSMakePoint(right - reach, bottom)
       controlPoint1:NSMakePoint(right, bottom - inset)
       controlPoint2:NSMakePoint(right - inset, bottom)];
  [path lineToPoint:NSMakePoint(x + reach, bottom)];
  [path curveToPoint:NSMakePoint(x, bottom - reach)
       controlPoint1:NSMakePoint(x + inset, bottom)
       controlPoint2:NSMakePoint(x, bottom - inset)];
  [path lineToPoint:NSMakePoint(x, y + reach)];
  [path curveToPoint:NSMakePoint(x + reach, y)
       controlPoint1:NSMakePoint(x, y + inset)
       controlPoint2:NSMakePoint(x + inset, y)];
  [path closePath];
  [path fill];
}
- (void)wash {
  CGFloat radius = self.row ? 11 : 9;
  [[NSBezierPath bezierPathWithRoundedRect:self.focusRingMaskBounds
                                   xRadius:radius
                                   yRadius:radius] fill];
}
// What lies behind a row or an icon while it's hovered or pressed.
- (void)drawWash {
  CGFloat alpha = .05 * _lit.value * (1 - _down.value) + .1 * _down.value;
  if (!alpha)
    return;
  [[AccountColor(0x252035, 0xffffff) colorWithAlphaComponent:alpha] set];
  [self wash];
}
- (void)drawAside {
  NSColor* ink = AccountColor(0x484eac, 0xb8beff);
  ink = [ink colorWithAlphaComponent:self.enabled ? 1 - .35 * _down.value : .5];
  NSMutableDictionary* attrs = [@{
    NSFontAttributeName : self.font,
    NSForegroundColorAttributeName : ink
  } mutableCopy];
  if (self.enabled && _hover)
    attrs[NSUnderlineStyleAttributeName] = @(NSUnderlineStyleSingle);
  [self.title drawAtPoint:NSMakePoint(4, 3) withAttributes:attrs];
  if (self.discloses)
    DrawChevron(NSMaxX(self.bounds) - 10, NSMidY(self.bounds) + .5,
                self.accessibilityExpanded, 3, ink);
}
- (void)drawRow {
  [self drawWash];
  CGFloat middle = NSMidY(self.bounds), alpha = self.enabled ? 1 : .5;
  DrawAccountIcon(self, _icon,
                  NSMakePoint(kCardInset, middle - kIconSize / 2), alpha);
  NSDictionary* attrs = @{
    NSFontAttributeName : [NSFont systemFontOfSize:14
                                            weight:NSFontWeightMedium],
    NSForegroundColorAttributeName :
        [self.leaves ? AccountColor(0xb12a37, 0xffaaaa)
                     : AccountColor(0x222330, 0xf7f7fa)
            colorWithAlphaComponent:alpha]
  };
  NSSize size = [self.title sizeWithAttributes:attrs];
  [self.title drawAtPoint:NSMakePoint(kWords, round(middle - size.height / 2))
           withAttributes:attrs];
  if (self.leadsOn)
    DrawChevron(NSMaxX(self.bounds) - kCardInset - 7, middle, NO, 4.5,
                [AccountColor(0x626370, 0xb1b2bf)
                    colorWithAlphaComponent:.8 * alpha]);
}
- (void)drawBare {
  [self drawWash];
  DrawAccountIcon(self, _icon,
                  NSMakePoint(NSMidX(self.bounds) - kIconSize / 2,
                              NSMidY(self.bounds) - kIconSize / 2),
                  !self.enabled ? .4 : .75 + .25 * _lit.value);
}
- (void)drawArt {
  AccountPart part = self.part;
  CGFloat alpha = self.enabled ? 1 : .6;
  const CGFloat states[] = {(1 - _lit.value) * (1 - _down.value),
                            _lit.value * (1 - _down.value), _down.value};
  // One state fades into another, and what's behind them never shows through.
  CGContextRef context = NSGraphicsContext.currentContext.CGContext;
  CGContextBeginTransparencyLayer(context, nullptr);
  for (int state = 0; state < 3; ++state) {
    if (states[state] > 0)
      DrawControl(self, part, state, states[state] * alpha,
                  NSCompositingOperationPlusLighter);
  }
  CGContextEndTransparencyLayer(context);
  if (part == AccountPart::Close)
    return;
  BOOL link = part == AccountPart::Back, chip = part == AccountPart::Chip;
  NSColor* ink = link   ? AccountColor(0x484eac, 0xb8beff)
                 : chip ? AccountColor(0x222330, 0xf7f7fa)
                 : part == AccountPart::Danger
                     ? AccountColor(0xb12a37, 0xffaaaa)
                 : part == AccountPart::Remove ? NSColor.whiteColor
                                               : AccountColor(0xffffff, 0x1a1b23);
  if (!self.enabled)
    ink = [ink colorWithAlphaComponent:.75];
  NSDictionary* attrs = @{
    NSFontAttributeName : [NSFont
        systemFontOfSize:chip ? 12.5 : link ? 13 : 14
                  weight:link ? NSFontWeightMedium : NSFontWeightSemibold],
    NSForegroundColorAttributeName : ink
  };
  NSSize size = [self.title sizeWithAttributes:attrs];
  [self.title drawAtPoint:NSMakePoint(
                              round((NSWidth(self.bounds) - size.width) / 2),
                              round((NSHeight(self.bounds) - size.height) / 2))
           withAttributes:attrs];
}
- (void)drawRect:(NSRect)dirty {
  // The cell shows the press, from the mouse or a key, by drawing again.
  BOOL pressed = self.enabled && self.cell.isHighlighted;
  if (pressed)
    [self step:0];
  else if (_down.value)
    [self move];
  [NSGraphicsContext saveGraphicsState];
  if (!NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion) {
    // The smaller it is, the more it gives.
    CGFloat width = NSWidth(self.bounds), give = width > 200 ? .015 : .05;
    NSAffineTransform* smaller = [NSAffineTransform transform];
    [smaller translateXBy:width / 2 yBy:NSHeight(self.bounds) / 2];
    [smaller scaleBy:1 - give * _down.value];
    [smaller translateXBy:-width / 2 yBy:-NSHeight(self.bounds) / 2];
    [smaller concat];
  }
  if (self.row)
    [self drawRow];
  else if (self.aside)
    [self drawAside];
  else if (self.bare)
    [self drawBare];
  else
    [self drawArt];
  [NSGraphicsContext restoreGraphicsState];
}
@end

@class TangentAccountSheet;
// Fills a page with the answer that it waited for.
typedef void (^AccountPage)(TangentAccountSheet* sheet, NSDictionary* result);

// The panel owns only the draft. The coordinator owns the session, the one
// in-flight activation and the checked Keychain write.
@interface TangentAccountSheet : NSPanel <NSTextFieldDelegate, AccountPresentation>
- (instancetype)initWithActions:(id<TangentAccountActions>)actions
                            lab:(BOOL)lab;
@property(nonatomic, readonly) BOOL showingStatus;
@property(nonatomic, copy) NSDictionary* deletions;
@property(nonatomic, copy) NSArray<NSString*>* cookieNotices;
@property(nonatomic) BOOL cookies;
@property(nonatomic, copy) NSArray<NSString*>* excludedSites;
// Where "Copy" puts the recovery key.
@property(nonatomic) NSPasteboard* pasteboard;
- (void)showDevices:(NSArray*)devices;
- (void)showEmail;
- (void)showRemoval;
- (void)showCode:(NSString*)preview;
- (void)showError:(NSString*)error;
- (BOOL)retryAuthentication:(NSString*)error;
- (void)showMessage:(NSString*)title
             detail:(NSString*)detail
       allowSignOut:(BOOL)allow;
// `note` is what else the person has to know, or nil.
- (void)showRecoveryKey:(NSString*)key
                  title:(NSString*)title
                 detail:(NSString*)detail
                   note:(NSString*)note;
- (void)clearDraft;
@end

@implementation TangentAccountSheet {
  __weak id<TangentAccountActions> _actions;
  BOOL _lab;
  BOOL _committing;
  NSArray<NSControl*>* _accountControls;
  NSString* _accountTitle;
  BOOL _showingStatus;
  CGFloat _y;
  NSString* _email;
  NSString* _code;
  NSString* _password;
  NSString* _preview;
  BOOL _recovering;
  // What `perform` gets at the end of a few pages, with what was typed so far.
  NSMutableDictionary* _draft;
  // What the account page shows, and since when, for the way back to it.
  NSDictionary* _account;
  NSDate* _accountAt;
  // Changes with every page, so that a late reply can't fill another one.
  NSUInteger _page;
  // What this page says instead of what it should show.
  NSString* _missing;
  // It's time to load the page again, but nobody can see it.
  void (^_due)(void);
  // The displays are off, as they are while this Mac sleeps.
  BOOL _asleep;
  NSArray* _devices;
  // The IDs of the devices whose tabs are shown.
  NSMutableSet<NSString*>* _open;
  // The device to sign out. Nil: all others.
  NSDictionary* _leaving;
  // Shown only once. The next page takes it away.
  NSTextField* _key;
  NSButton* _forgot;
  NSButton* _others;
  NSDatePicker* _moment;
  NSMutableArray<NSButton*>* _kinds;
  NSMutableArray<NSTextField*>* _fields;
  NSTextField* _first;
  NSTextField* _confirm;
  NSTextField* _error;
  TangentAccountButton* _primary;
  NSButton* _closeButton;
  NSButton* _back;
  // Changes that haven't been sent, when signing out. Nil: nobody knows.
  NSNumber* _unsent;
}
@synthesize onboarding = _onboarding;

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
    _pasteboard = NSPasteboard.generalPasteboard;
    _email = lab ? @"demo@example.test" : @"";
    self.releasedWhenClosed = NO;
    self.hidesOnDeactivate = NO;
    self.opaque = NO;
    self.backgroundColor = NSColor.clearColor;
    self.hasShadow = YES;
    self.contentView =
        [[TangentAccountCanvas alloc] initWithFrame:self.contentView.bounds];
    [NSNotificationCenter.defaultCenter
        addObserver:self
           selector:@selector(occlusionChanged:)
               name:NSWindowDidChangeOcclusionStateNotification
             object:self];
    NSNotificationCenter* workspace = NSWorkspace.sharedWorkspace.notificationCenter;
    [workspace addObserver:self
                  selector:@selector(displaysSlept:)
                      name:NSWorkspaceScreensDidSleepNotification
                    object:nil];
    [workspace addObserver:self
                  selector:@selector(displaysWoke:)
                      name:NSWorkspaceScreensDidWakeNotification
                    object:nil];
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
  _due = nil;
  _accountControls = nil;
  _accountTitle = nil;
  [self makeFirstResponder:nil];
  for (NSTextField* field in _fields)
    field.stringValue = @"";
  _code = nil;
  _password = nil;
  _preview = nil;
  _draft = nil;
  _account = nil;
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

- (TangentAccountButton*)button:(NSString*)title
                         action:(SEL)action
                           rect:(NSRect)rect {
  TangentAccountButton* button =
      [[TangentAccountButton alloc] initWithFrame:rect];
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

- (NSButton*)check:(NSString*)title on:(BOOL)on action:(SEL)action {
  NSButton* check;
  if (self.onboarding) {
    // A stock check box can accept focus but still be skipped by Tab.
    check = [[TangentAccountControl alloc] initWithFrame:NSZeroRect];
    [check setButtonType:NSButtonTypeSwitch];
    check.title = title;
    check.target = self;
    check.action = action;
  } else {
    check = [NSButton checkboxWithTitle:title target:self action:action];
  }
  check.state = on ? NSControlStateValueOn : NSControlStateValueOff;
  check.frame = NSMakeRect(kInset, _y, kColumn, 24);
  [self.contentView addSubview:check];
  _y += 28;
  return check;
}

- (void)start:(NSString*)title detail:(NSString*)detail {
  ++_page;
  _accountControls = nil;
  _accountTitle = nil;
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
  _key = nil;
  _missing = nil;
  _due = nil;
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

// A short way out at the end of the next field's name.
- (NSButton*)aside:(NSString*)title action:(SEL)action {
  TangentAccountButton* button =
      (TangentAccountButton*)[self button:title action:action rect:NSZeroRect];
  button.aside = YES;
  button.font = [NSFont systemFontOfSize:13 weight:NSFontWeightMedium];
  NSSize size =
      [title sizeWithAttributes:@{NSFontAttributeName : button.font}];
  CGFloat width = ceil(size.width) + 8;
  button.frame =
      NSMakeRect(kInset + kColumn - width + 4, _y - 3, width, 22);
  return button;
}

- (NSTextField*)emptyField:(BOOL)secure {
  NSTextField* field = secure ? [NSSecureTextField new] : [NSTextField new];
  field.bordered = NO;
  field.drawsBackground = NO;
  field.focusRingType = NSFocusRingTypeNone;
  field.delegate = self;
  field.cell.scrollable = YES;
  field.cell.wraps = NO;
  return field;
}

- (NSTextField*)field:(NSString*)name
          placeholder:(NSString*)placeholder
               secure:(BOOL)secure {
  [self text:name size:13 weight:NSFontWeightMedium muted:NO];
  _y += 7;
  TangentAccountWell* box = [[TangentAccountWell alloc]
      initWithFrame:NSMakeRect(kInset, _y, kColumn, 42)];
  [self.contentView addSubview:box];
  NSTextField* field = [self emptyField:secure];
  // Never as bright as what somebody typed.
  field.placeholderAttributedString = [[NSAttributedString alloc]
      initWithString:placeholder
          attributes:@{
            NSFontAttributeName : [NSFont systemFontOfSize:15],
            NSForegroundColorAttributeName : AccountColor(0x7d7f8e, 0x8a8c99)
          }];
  field.accessibilityLabel = name;
  field.font = [NSFont systemFontOfSize:15];
  field.frame = NSMakeRect(11, 10, kColumn - (secure ? 55 : 24), 20);
  [box addSubview:field];
  [_fields addObject:field];
  if (secure) {
    TangentAccountButton* eye = (TangentAccountButton*)[self
        button:@""
        action:@selector(reveal:)
          rect:NSMakeRect(kColumn - 39, 3, 36, 36)];
    eye.bare = YES;
    [box addSubview:eye];
    [self label:eye for:field];
  }
  _y += 42;
  return field;
}

- (void)label:(TangentAccountButton*)eye for:(NSTextField*)field {
  BOOL secure = [field isKindOfClass:NSSecureTextField.class];
  eye.icon = secure ? AccountIcon::Eye : AccountIcon::EyeOff;
  eye.needsDisplay = YES;
  eye.toolTip = secure ? @"Show" : @"Hide";
  // AppKit can expose the cell of this custom-drawn button. Give it the
  // same name as the view, including when the field editor is active.
  eye.title = [NSString stringWithFormat:@"%@ %@", eye.toolTip,
                                        field.accessibilityLabel.localizedLowercaseString];
  eye.accessibilityLabel = eye.title;
  eye.accessibilityElement = YES;
}

// Shows what was typed, or hides it again. AppKit has a class for each.
- (void)reveal:(TangentAccountButton*)eye {
  TangentAccountWell* box = (TangentAccountWell*)eye.superview;
  NSTextField* old = box.subviews.firstObject;
  if (!old.enabled)
    return;
  NSTextField* field =
      [self emptyField:![old isKindOfClass:NSSecureTextField.class]];
  NSRange typing = old.currentEditor
                       ? old.currentEditor.selectedRange
                       : NSMakeRange(old.stringValue.length, 0);
  field.placeholderAttributedString = old.placeholderAttributedString;
  field.accessibilityLabel = old.accessibilityLabel;
  field.font = old.font;
  field.alignment = old.alignment;
  field.contentType = old.contentType;
  field.frame = old.frame;
  field.stringValue = old.stringValue;
  [self makeFirstResponder:nil];
  [box replaceSubview:old with:field];
  old.stringValue = @"";
  _fields[[_fields indexOfObject:old]] = field;
  if (_first == old)
    self.initialFirstResponder = _first = field;
  if (_confirm == old)
    _confirm = field;
  [self label:eye for:field];
  [self recalculateKeyViewLoop];
  [self makeFirstResponder:field];
  field.currentEditor.selectedRange = typing;
}

- (void)updateFocus {
  for (NSTextField* field in _fields) {
    TangentAccountWell* box = (TangentAccountWell*)field.superview;
    box.focused = field.currentEditor != nil;
    box.needsDisplay = YES;
    // Nothing here is prose. What was typed is what counts.
    NSTextView* editor = (NSTextView*)field.currentEditor;
    editor.continuousSpellCheckingEnabled = NO;
    editor.grammarCheckingEnabled = NO;
    editor.automaticSpellingCorrectionEnabled = NO;
    editor.automaticTextCompletionEnabled = NO;
    editor.automaticTextReplacementEnabled = NO;
    editor.automaticQuoteSubstitutionEnabled = NO;
    editor.automaticDashSubstitutionEnabled = NO;
    editor.automaticLinkDetectionEnabled = NO;
    editor.automaticDataDetectionEnabled = NO;
    editor.inlinePredictionType = NSTextInputTraitTypeNo;
  }
}

- (void)controlTextDidChange:(NSNotification*)notification {
  // Its room stays until the next try, so that nothing moves while typing.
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
  [self finish:title action:action other:nil action:nil back:back];
}

// Every page has one main button. `other` is a second way on, under it.
- (void)finish:(NSString*)title
        action:(SEL)action
         other:(NSString*)other
        action:(SEL)another
          back:(NSString*)back {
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
    // Nothing is kept free for it. The page grows when there is an error.
    _error = [NSTextField wrappingLabelWithString:@""];
    _error.font = [NSFont systemFontOfSize:12 weight:NSFontWeightMedium];
    _error.textColor = AccountColor(0xb12a37, 0xffabab);
    _error.frame = NSMakeRect(
        kInset - 2, NSMaxY(_fields.lastObject.superview.frame) + 7, kColumn, 0);
    _error.hidden = YES;
    [self.contentView addSubview:_error];
    _y += 18;
  }
  _primary = [self button:title
                   action:action
                     rect:AccountButtonFrame(_y)];
  _primary.keyEquivalent = @"\r";
  self.defaultButtonCell = _primary.cell;
  _y += kButtonHeight;
  if (other) {
    _y += 10;
    [self button:other
          action:another
            rect:AccountButtonFrame(_y)];
    _y += kButtonHeight;
  }
  if (back) {
    _y += 8;
    _back = [self link:back action:@selector(goBack:)];
  }
  [self setContentSize:NSMakeSize(kSheetWidth, _y + (back ? 17 : 28))];
  self.initialFirstResponder = _first ?: (NSView*)_primary;
  [self recalculateKeyViewLoop];
  [self makeFirstResponder:self.initialFirstResponder];
}

// End editing before disabling the fields. Only the controls that were
// available on entry should come back if the reply keeps this page.
- (NSArray<NSControl*>*)waitWithTitle:(NSString*)title committing:(BOOL)commit {
  [self makeFirstResponder:nil];
  _committing = commit;
  _closeButton.enabled = !commit;
  NSMutableArray<NSControl*>* controls = [NSMutableArray array];
  for (NSTextField* field in _fields) {
    if (field.enabled)
      [controls addObject:field];
  }
  NSMutableArray<NSView*>* views = [self.contentView.subviews mutableCopy];
  for (NSUInteger i = 0; i < views.count; i++) {
    NSView* view = views[i];
    if ([view isKindOfClass:NSButton.class] ||
        [view isKindOfClass:NSDatePicker.class]) {
      if (((NSControl*)view).enabled && view != _closeButton)
        [controls addObject:(NSControl*)view];
    } else if (![view isKindOfClass:NSControl.class]) {
      [views addObjectsFromArray:view.subviews];
    }
  }
  for (NSControl* control in controls)
    control.enabled = NO;
  _error.stringValue = @"";
  [_primary showProgress:title];
  return controls;
}

- (void)resumeControls:(NSArray<NSControl*>*)controls title:(NSString*)title {
  for (NSControl* control in controls)
    control.enabled = YES;
  _committing = NO;
  _closeButton.enabled = YES;
  [_primary stopProgress];
  _primary.title = title;
}

// Sends `request`. The page waits for the answer, and shows it if it's an
// error. `then` gets any other.
- (void)ask:(NSDictionary*)request then:(void (^)(NSDictionary*))then {
  NSUInteger page = _page;
  NSString* title = _primary.title;
  // Encrypting everything again can take minutes.
  BOOL long_one = [request[@"op"] isEqual:@"new-key"];
  // These answer with a key that's shown only once.
  BOOL commit = long_one || [request[@"op"] isEqual:@"new-recovery-key"];
  // All but a code can change the account, even if the answer is an error.
  if (![request[@"op"] isEqual:@"code"])
    _account = nil;
  NSArray<NSControl*>* controls = [self
      waitWithTitle:long_one ? @"Encrypting everything…" : @"One moment…"
         committing:commit];
  __weak TangentAccountSheet* weak = self;
  [_actions perform:request
              reply:^(NSDictionary* result) {
                TangentAccountSheet* sheet = weak;
                if (!sheet || sheet->_page != page)
                  return;
                [sheet resumeControls:controls title:title];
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
  [self start:@"Cookies"
       detail:@"Exclude sites to keep their sign-ins separate on this Mac."];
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
           @"90 days of history, passwords, addresses, payment cards, IBANs, "
           @"contact suggestions, search shortcuts, dictionary, site permissions "
           @"and extension settings. Card security codes stay on this Mac. "
           @"Private windows stay out of sync."];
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
  _forgot = [self aside:@"Forgot password?" action:@selector(forgot:)];
  _first = [self field:@"Password" placeholder:@"Account password" secure:YES];
  [self finish:@"Sign in" action:@selector(login:) back:@"Back"];
  NSButton* other = [self link:@"Sign out devices, or start over"
                        action:@selector(withoutPassword:)];
  // The way back is last.
  NSRect last = other.frame;
  other.frame = _back.frame;
  _back.frame = last;
  [self setContentSize:NSMakeSize(kSheetWidth, _y + 17)];
  [self recalculateKeyViewLoop];
}

- (void)forgot:(id)sender {
  [self ask:@{@"op" : @"code", @"for" : @"recover", @"email" : _email}
       then:^(NSDictionary*) {
         self->_recovering = YES;
         [self showCode:nil];
       }];
}

// Only the welcome can leave authentication running. Other commits, such
// as replacing a recovery key, retain their non-dismissible progress page.
- (void)waitForAccount:(NSString*)title {
  _accountTitle = _primary.title;
  _accountControls = [self
      waitWithTitle:self.onboarding ? @"Signing in… You can close this window."
                                    : title
         committing:!self.onboarding];
  for (NSTextField* field in _fields)
    field.stringValue = @"";
}

// An idle account can still have a password or verification page open.
// Page changes and dismissal discard the saved controls.
- (BOOL)retryAuthentication:(NSString*)error {
  if (!_accountControls)
    return NO;
  [self resumeControls:_accountControls title:_accountTitle];
  _accountControls = nil;
  _accountTitle = nil;
  if (_primary.action == @selector(login:))
    _password = nil;
  if (_primary.action == @selector(next:))
    _code = nil;
  [self showError:error];
  return YES;
}

- (void)login:(id)sender {
  if (!_first.stringValue.length) {
    [self showError:@"Enter your password to sign in."];
    return;
  }
  _password = [_first.stringValue copy];
  [self waitForAccount:@"Signing in…"];
  [_actions login:_email password:_password code:nil];
}

- (BOOL)enteringCode {
  return _primary.action == @selector(next:);
}

- (void)browseForCode:(id)sender {
  if (!self.enteringCode || !_primary.enabled || !self.sheetParent)
    return;
  [self makeFirstResponder:nil];
  [self.sheetParent endSheet:self returnCode:NSModalResponseContinue];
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
  NSButton* browse = [self aside:@"Browse for code" action:@selector(browseForCode:)];
  _first = [self field:@"Sign-in code" placeholder:@"6 digits" secure:YES];
  // The wrapping field label spans the column. Keep the link above it
  // for AppKit hit testing, including after a field reveal.
  [self.contentView addSubview:browse positioned:NSWindowAbove relativeTo:nil];
  _first.contentType = NSTextContentTypeOneTimeCode;
  _first.alignment = NSTextAlignmentCenter;
  NSMutableAttributedString* digits =
      [_first.placeholderAttributedString mutableCopy];
  [digits setAlignment:NSTextAlignmentCenter
                 range:NSMakeRange(0, digits.length)];
  _first.placeholderAttributedString = digits;
  _first.frame = NSMakeRect(44, 10, kColumn - 88, 20);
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
    for (NSString* notice in self.cookieNotices)
      [self text:notice size:14 weight:NSFontWeightRegular muted:YES];
    TangentAccountRows* rows = [self rows];
    [self choice:@"Cookies"
            icon:AccountIcon::Key
          action:@selector(manageCookies:)
              in:rows];
    [self choice:@"Devices and open tabs"
            icon:AccountIcon::Laptop
          action:@selector(devices:)
              in:rows];
    [self choice:@"Bring back earlier data"
            icon:AccountIcon::History
          action:@selector(past:)
              in:rows];
    [self choice:@"Password and account"
            icon:AccountIcon::UserRound
          action:@selector(account:)
              in:rows];
    [self cardWith:rows];
    rows = [self rows];
    [self choice:@"Sign out of this Mac"
            icon:AccountIcon::SignOut
          action:@selector(signOut:)
              in:rows];
    [self cardWith:rows];
    _y += 6;
  }
  // Uploads wait for this decision, so it comes before everything else.
  if (allow && self.deletions) {
    [self finish:@"Review deletions"
          action:@selector(reviewDeletions:)
            back:@"Done"];
    _back.action = @selector(done:);
    return;
  }
  [self finish:@"Done" action:@selector(done:) back:nil];
}

// Text inside a card. `y` moves past it.
- (NSTextField*)text:(NSString*)text
                  in:(NSView*)parent
                   x:(CGFloat)x
                   y:(CGFloat*)y
               width:(CGFloat)width
                font:(NSFont*)font
               color:(NSColor*)color
               lines:(NSInteger)lines {
  NSTextField* label = [NSTextField wrappingLabelWithString:text];
  label.font = font;
  label.textColor = color;
  label.maximumNumberOfLines = lines;
  label.cell.truncatesLastVisibleLine = YES;
  if (lines == 1)
    label.lineBreakMode = NSLineBreakByTruncatingTail;
  CGFloat height = ceil([label sizeThatFits:NSMakeSize(width, 1000)].height);
  label.frame = NSMakeRect(x - 2, *y, width, height);
  [parent addSubview:label];
  *y += height;
  return label;
}

- (NSButton*)chip:(NSString*)title
           action:(SEL)action
               in:(NSView*)parent
                y:(CGFloat)y {
  TangentAccountButton* button = [[TangentAccountButton alloc]
      initWithFrame:NSMakeRect(kColumn - kCardInset - kChipWidth, y, kChipWidth,
                               kChipHeight)];
  button.bordered = NO;
  button.chip = YES;
  button.title = title;
  button.target = self;
  button.action = action;
  [parent addSubview:button];
  return button;
}

- (TangentAccountRows*)rows {
  return [[TangentAccountRows alloc]
      initWithFrame:NSMakeRect(0, 0, kColumn, 0)];
}

// A row that leads on.
- (void)choice:(NSString*)title
          icon:(AccountIcon)icon
        action:(SEL)action
            in:(TangentAccountRows*)rows {
  CGFloat y = [rows next];
  TangentAccountButton* button = [[TangentAccountButton alloc]
      initWithFrame:NSMakeRect(0, y, kColumn, kChoiceHeight)];
  button.bordered = NO;
  button.row = YES;
  button.icon = icon;
  button.title = title;
  button.target = self;
  button.action = action;
  [rows addSubview:button];
  [rows setFrameSize:NSMakeSize(kColumn, y + kChoiceHeight)];
}

- (void)icon:(AccountIcon)icon in:(NSView*)parent y:(CGFloat)y {
  TangentAccountIcon* view = [[TangentAccountIcon alloc]
      initWithFrame:NSMakeRect(kCardInset, y, kIconSize, kIconSize)];
  view.icon = icon;
  [parent addSubview:view];
}

// Puts `rows`, whose height is known, on a card. It scrolls past a limit.
- (NSScrollView*)cardWith:(NSView*)rows {
  CGFloat height = MIN(NSHeight(rows.frame), kCardLimit);
  TangentAccountCard* card = [[TangentAccountCard alloc]
      initWithFrame:NSMakeRect(kInset, _y, kColumn, height)];
  NSScrollView* scroll = [[NSScrollView alloc] initWithFrame:card.bounds];
  scroll.drawsBackground = NO;
  scroll.hasVerticalScroller = YES;
  scroll.autohidesScrollers = YES;
  scroll.scrollerStyle = NSScrollerStyleOverlay;
  scroll.documentView = rows;
  [card addSubview:scroll];
  [self.contentView addSubview:card];
  _y += height + 14;
  return scroll;
}

// Keep the question shown here fixed until the person answers or closes it.
// A later question, even with identical counts, needs a separate decision.
- (void)reviewDeletions:(id)sender {
  [self start:@"Delete on all devices?"
       detail:
           @"These changes were made on this Mac. Uploads will stay "
           @"paused if you decide later."];
  TangentAccountRows* rows = [self rows];
  for (NSDictionary* count in self.deletions[@"counts"]) {
    CGFloat top = [rows next], y = top + 11;
    [self icon:AccountKindIcon(count[@"kind"]) in:rows y:top + 20];
    [self text:AccountKind(count[@"kind"])
            in:rows
             x:kWords
             y:&y
         width:kColumn - kCardInset - kWords
          font:[NSFont systemFontOfSize:14 weight:NSFontWeightMedium]
         color:AccountColor(0x222330, 0xf7f7fa)
         lines:1];
    y += 1;
    [self text:[NSString stringWithFormat:@"%@ to delete · %@ left",
                                          count[@"deleting"], count[@"left"]]
            in:rows
             x:kWords
             y:&y
         width:kColumn - kCardInset - kWords
          font:[NSFont systemFontOfSize:12]
         color:AccountColor(0x626370, 0xb1b2bf)
         lines:1];
    [rows setFrameSize:NSMakeSize(kColumn, y + 11)];
  }
  [self cardWith:rows];
  _y += 6;
  // Return loses nothing.
  [self finish:@"Bring them back"
        action:@selector(restoreDeletions:)
         other:@"Delete on all devices"
        action:@selector(deleteEverywhere:)
          back:@"Decide later"];
  _back.action = @selector(done:);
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

// Opens a page that `request` fills. Until then it can only be closed.
- (void)open:(NSString*)title
      detail:(NSString*)detail
     request:(NSDictionary*)request
        then:(AccountPage)then {
  [self showMessage:title detail:detail allowSignOut:NO];
  [self waitWithTitle:@"One moment…" committing:NO];
  [self load:request then:then];
}

- (void)load:(NSDictionary*)request then:(AccountPage)then {
  NSUInteger page = _page;
  __weak TangentAccountSheet* weak = self;
  [_actions perform:request
              reply:^(NSDictionary* result) {
                TangentAccountSheet* sheet = weak;
                if (!sheet || sheet->_page != page)
                  return;
                if (!result[@"error"]) {
                  then(sheet, result);
                  return;
                }
                [sheet miss:AccountError(result)
                      after:result[@"again"]
                       load:^{
                         [weak load:request then:then];
                       }];
              }];
}

// Says why the page has nothing to show. If that can pass by itself, `load`
// runs after so many seconds. The page stays as it is until there's news, and
// nothing is sent once it's gone.
- (void)miss:(NSString*)error
       after:(NSNumber*)seconds
        load:(void (^)(void))load {
  if (![_missing isEqual:error]) {
    [self showMessage:self.title detail:error allowSignOut:NO];
    _missing = error;
  }
  if (!seconds)
    return;
  NSUInteger page = _page;
  __weak TangentAccountSheet* weak = self;
  dispatch_after(
      dispatch_walltime(nullptr, seconds.doubleValue * NSEC_PER_SEC),
      dispatch_get_main_queue(), ^{
        TangentAccountSheet* sheet = weak;
        if (!sheet || sheet->_page != page)
          return;
        sheet->_due = load;
        [sheet loadIfSeen];
      });
}

// While nobody can see the page it doesn't ask, and no timer runs. It does as
// soon as somebody can.
- (void)loadIfSeen {
  if (!_due || _asleep ||
      !(self.occlusionState & NSWindowOcclusionStateVisible))
    return;
  void (^load)(void) = _due;
  _due = nil;
  load();
}
- (void)occlusionChanged:(NSNotification*)event {
  [self loadIfSeen];
}
- (void)displaysSlept:(NSNotification*)event {
  _asleep = YES;
}
- (void)displaysWoke:(NSNotification*)event {
  _asleep = NO;
  [self loadIfSeen];
}

- (void)devices:(id)sender {
  [self open:@"Devices"
       detail:@"Checking signed-in devices…"
      request:@{@"op" : @"devices"}
         then:^(TangentAccountSheet* sheet, NSDictionary* result) {
           [sheet showDevices:result[@"devices"]];
         }];
}

- (void)showDevices:(NSArray*)devices {
  // This Mac is first.
  _devices = [devices
      sortedArrayUsingComparator:^NSComparisonResult(id one, id other) {
        return [@([other[@"current"] boolValue])
            compare:@([one[@"current"] boolValue])];
      }];
  _open = [NSMutableSet set];
  [self layOutDevices:NSZeroPoint];
}

- (void)layOutDevices:(NSPoint)offset {
  [self start:@"Devices" detail:@"Signed-in devices and their open tabs"];
  if (_devices.count) {
    NSScrollView* scroll = [self cardWith:[self rows:_devices buttons:YES]];
    [scroll.documentView scrollPoint:offset];
    [scroll flashScrollers];
  }
  if (_devices.count > 2) {
    _y -= 6;
    [self link:@"Sign out all other devices…"
        action:@selector(confirmOthers:)];
    _y += 10;
  } else {
    _y += 6;
  }
  [self finish:@"Done" action:@selector(done:) back:nil];
}

- (NSView*)rows:(NSArray*)devices buttons:(BOOL)buttons {
  constexpr CGFloat kText = kCardInset + 56 + 14;
  constexpr CGFloat kWide = kColumn - kCardInset - kText;
  NSColor* ink = AccountColor(0x222330, 0xf7f7fa);
  NSColor* muted = AccountColor(0x626370, 0xb1b2bf);
  TangentAccountRows* rows = [self rows];
  for (NSDictionary* device in devices) {
    CGFloat top = [rows next] + 14, y = top, width = kWide;
    BOOL here = [device[@"current"] boolValue];
    NSString* name = device[@"name"];
    [rows addSubview:[[TangentAccountLaptop alloc]
                         initWithFrame:NSMakeRect(kCardInset, top - 1, 56, 42)]];
    if (buttons) {
      NSButton* leave =
          [self chip:@"Sign out"
              action:here ? @selector(signOut:) : @selector(confirmDevice:)
                  in:rows
                   y:top + 4];
      leave.identifier = device[@"id"];
      leave.accessibilityLabel =
          here ? @"Sign out of this Mac"
               : [@"Sign out " stringByAppendingString:name];
      width -= kChipWidth + 10;
    }
    [self text:name
            in:rows
             x:kText
             y:&y
         width:width
          font:[NSFont systemFontOfSize:14 weight:NSFontWeightSemibold]
         color:ink
         lines:2];
    y += 2;
    NSDate* since = [NSDate dateWithTimeIntervalSince1970:[device[@"since"]
                                                              doubleValue] /
                                                          1000];
    NSString* date =
        [NSDateFormatter localizedStringFromDate:since
                                       dateStyle:NSDateFormatterMediumStyle
                                       timeStyle:NSDateFormatterNoStyle];
    [self text:[@"First signed in " stringByAppendingString:date]
            in:rows
             x:kText
             y:&y
         width:width
          font:[NSFont systemFontOfSize:12]
         color:muted
         lines:2];
    if (here) {
      y += 3;
      [self text:@"This Mac"
              in:rows
               x:kText
               y:&y
           width:width
            font:[NSFont systemFontOfSize:12 weight:NSFontWeightSemibold]
           color:AccountColor(0x12704b, 0x83dbb1)
           lines:1];
    }
    NSArray* tabs = device[@"tabs"];
    if (buttons && tabs.count) {
      y += 3;
      [self disclose:device in:rows x:kText y:&y];
      if ([_open containsObject:device[@"id"]]) {
        for (NSDictionary* tab in tabs) {
          y += 8;
          NSString* url = tab[@"url"];
          NSString* address = [url hasPrefix:@"https://"]
                                  ? [url substringFromIndex:8]
                                  : url;
          NSString* title = tab[@"title"];
          [self text:title.length ? title : address
                  in:rows
                   x:kText
                   y:&y
               width:kWide
                font:[NSFont systemFontOfSize:12.5 weight:NSFontWeightMedium]
               color:ink
               lines:1];
          y += 1;
          NSTextField* where = [self
               text:title.length
                        ? [NSString
                              stringWithFormat:@"%@ · %@", tab[@"space"], address]
                        : tab[@"space"]
                 in:rows
                  x:kText
                  y:&y
              width:kWide
               font:[NSFont systemFontOfSize:11.5]
              color:muted
              lines:1];
          where.toolTip = url;
        }
      }
    }
    [rows setFrameSize:NSMakeSize(kColumn, MAX(y, top + 40) + 14)];
  }
  return rows;
}

// Shows or hides the tabs of one device.
- (void)disclose:(NSDictionary*)device
              in:(NSView*)rows
               x:(CGFloat)x
               y:(CGFloat*)y {
  BOOL open = [_open containsObject:device[@"id"]];
  NSUInteger count = [device[@"tabs"] count];
  NSString* label =
      count == 1 ? @"1 open tab"
                 : [NSString stringWithFormat:@"%lu open tabs",
                                              (unsigned long)count];
  TangentAccountButton* button = (TangentAccountButton*)[self
      button:label
      action:@selector(toggleTabs:)
        rect:NSZeroRect];
  button.aside = button.discloses = YES;
  button.font = [NSFont systemFontOfSize:12 weight:NSFontWeightMedium];
  button.identifier = device[@"id"];
  button.accessibilityRole = NSAccessibilityDisclosureTriangleRole;
  button.accessibilityLabel =
      [NSString stringWithFormat:@"%@, %@", device[@"name"], label];
  button.accessibilityExpanded = open;
  CGFloat width =
      [label sizeWithAttributes:@{NSFontAttributeName : button.font}].width;
  // Its edges are out of sight, and it lines up with the words above.
  button.frame = NSMakeRect(x - 4, *y - 3, ceil(width) + 20, 21);
  [rows addSubview:button];
  *y += 15;
}

- (void)toggleTabs:(NSButton*)sender {
  NSString* device = sender.identifier;
  if ([_open containsObject:device])
    [_open removeObject:device];
  else
    [_open addObject:device];
  [self layOutDevices:sender.enclosingScrollView.documentVisibleRect.origin];
  // The same button on the new page keeps the keyboard focus.
  for (NSView* card in self.contentView.subviews) {
    if (![card isKindOfClass:TangentAccountCard.class])
      continue;
    NSScrollView* scroll = card.subviews.firstObject;
    for (NSView* view in scroll.documentView.subviews) {
      if ([view.identifier isEqual:device] &&
          ((NSButton*)view).action == @selector(toggleTabs:))
        [self makeFirstResponder:view];
    }
  }
}

- (void)confirmDevice:(NSButton*)sender {
  for (NSDictionary* device in _devices) {
    if ([device[@"id"] isEqual:sender.identifier])
      _leaving = device;
  }
  [self start:@"Sign out this device?"
       detail:
           @"It stops syncing and keeps the data it has. To keep whoever has it "
           @"from signing in again, also change your password."];
  [self cardWith:[self rows:@[ _leaving ] buttons:NO]];
  _y += 4;
  [self askToLeave];
}

- (void)confirmOthers:(id)sender {
  _leaving = nil;
  [self start:@"Sign out all other devices?"
       detail:
           @"They stop syncing and keep the data they have. To keep whoever has "
           @"one from signing in again, also change your password."];
  [self askToLeave];
}

- (void)askToLeave {
  _first = [self field:@"Password" placeholder:@"Account password" secure:YES];
  [self finish:@"Sign out" action:@selector(removeOthers:) back:@"Cancel"];
  _back.action = @selector(devices:);
}

- (void)removeOthers:(id)sender {
  if (!_first.stringValue.length)
    return;
  [self ask:@{
    @"op" : @"sign-out",
    @"devices" : _leaving ? _leaving[@"id"] : @"others",
    @"password" : _first.stringValue
  }
       then:^(NSDictionary*) {
         [self devices:nil];
       }];
}

// ---- The account ----

- (void)account:(id)sender {
  [self open:@"Your account"
       detail:@"Checking your account…"
      request:@{@"op" : @"account"}
         then:^(TangentAccountSheet* sheet, NSDictionary* info) {
           sheet->_account = info;
           sheet->_accountAt = NSDate.date;
           [sheet showAccount:info];
         }];
}

// Back from a page that changed nothing. Another device can change the account
// too, so after a minute this asks again.
- (void)backToAccount:(id)sender {
  NSDictionary* info = _account;
  if (!info || _accountAt.timeIntervalSinceNow < -60) {
    [self account:sender];
    return;
  }
  [self clearDraft];
  _account = info;
  [self showAccount:info];
}

- (void)showAccount:(NSDictionary*)info {
  _email = info[@"email"];
  NSMutableArray* notes = [NSMutableArray array];
  NSDictionary* request = info[@"request"];
  BOOL pending = [request isKindOfClass:NSDictionary.class];
  if (pending) {
    NSString* what =
        [request[@"what"] isEqual:@"email"]
            ? [NSString stringWithFormat:@"Your email address changes to %@",
                                         request[@"email"]]
            : @"Your recovery key changes";
    [notes addObject:[NSString stringWithFormat:@"%@ on %@.", what,
                                                AccountDate(
                                                    request[@"until"])]];
  }
  NSString* erased = AccountDate(info[@"eraseAt"]);
  if (erased)
    [notes addObject:[NSString
                         stringWithFormat:
                             @"Your account will be erased on %@.", erased]];
  [self start:@"Your account" detail:_email];
  if (notes.count) {
    TangentAccountRows* rows = [self rows];
    CGFloat y = [rows next] + 13;
    [self text:[notes componentsJoinedByString:@"\n\n"]
            in:rows
             x:kCardInset + 2
             y:&y
         width:kColumn - 2 * kCardInset
          font:[NSFont systemFontOfSize:13]
         color:AccountColor(0x222330, 0xf7f7fa)
         lines:0];
    [rows setFrameSize:NSMakeSize(kColumn, y + 13)];
    [self choice:erased ? @"Keep my account" : @"Cancel this change"
            icon:AccountIcon::Undo
          action:@selector(keep:)
              in:rows];
    [self cardWith:rows];
  }
  TangentAccountRows* rows = [self rows];
  [self choice:@"Change password"
          icon:AccountIcon::Lock
        action:@selector(changePassword:)
            in:rows];
  [self choice:@"Change email address"
          icon:AccountIcon::Mail
        action:@selector(changeEmail:)
            in:rows];
  [self choice:@"New recovery key"
          icon:AccountIcon::Recovery
        action:@selector(newRecoveryKey:)
            in:rows];
  [self choice:@"New encryption key"
          icon:AccountIcon::KeyRenew
        action:@selector(newKey:)
            in:rows];
  [self cardWith:rows];
  rows = [self rows];
  [self choice:@"Erase account"
          icon:AccountIcon::Trash
        action:@selector(erase:)
            in:rows];
  [self cardWith:rows];
  _y += 6;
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
}

- (void)changePassword:(id)sender {
  [self start:@"Change password" detail:_email];
  _forgot = [self aside:@"Forgot password?" action:@selector(resetHere:)];
  _first = [self field:@"Current password"
           placeholder:@"Account password"
                secure:YES];
  [self newPasswordFields];
  _y += 14;
  _others = [self check:@"Sign out my other devices" on:NO action:nil];
  [self finish:@"Change password" action:@selector(savePassword:) back:@"Back"];
  _back.action = @selector(backToAccount:);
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
  _back.action = @selector(backToAccount:);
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
  _back.action = @selector(backToAccount:);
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
  _back.action = @selector(backToAccount:);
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
  _back.action = @selector(backToAccount:);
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
           [self
               showRecoveryKey:key
                         title:@"Save your new recovery key"
                        detail:
                            [NSString
                                stringWithFormat:
                                    @"Keep this key somewhere safe. %@",
                                    until
                                        ? [NSString
                                              stringWithFormat:
                                                  @"It works from %@. Keep the "
                                                  @"old one until then.",
                                                  until]
                                        : @"The old one no longer works."]
                          note:nil];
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
  _back.action = @selector(backToAccount:);
}

- (void)confirmErase:(id)sender {
  if (_first.stringValue.length)
    [self ask:@{@"op" : @"erase", @"password" : _first.stringValue}
         then:^(NSDictionary*) {
           [self account:nil];
         }];
}

// ---- The recovery key ----

- (void)showRecoveryKey:(NSString*)key
                  title:(NSString*)title
                 detail:(NSString*)detail
                   note:(NSString*)note {
  [self clearDraft];
  [self start:title detail:detail];
  TangentAccountRows* rows = [self rows];
  CGFloat y = 16;
  _key = [self
       text:key
         in:rows
          x:kCardInset + 2
          y:&y
      width:kColumn - 2 * kCardInset - kChipWidth - 12
       font:[NSFont monospacedSystemFontOfSize:15 weight:NSFontWeightMedium]
      color:AccountColor(0x222330, 0xf7f7fa)
      lines:0];
  _key.accessibilityLabel = @"Recovery key";
  y += 16;
  [self chip:@"Copy"
      action:@selector(copyKey:)
          in:rows
           y:round((y - kChipHeight) / 2)];
  [rows setFrameSize:NSMakeSize(kColumn, y)];
  [self cardWith:rows];
  if (note.length) {
    [self text:note size:13 weight:NSFontWeightRegular muted:YES];
    _y += 18;
  }
  _y += 4;
  [self finish:@"Done" action:@selector(done:) back:nil];
}

// Only for this Mac, and marked so that clipboard managers don't keep it.
- (void)copyKey:(NSButton*)sender {
  NSPasteboard* board = self.pasteboard;
  [board prepareForNewContentsWithOptions:NSPasteboardContentsCurrentHostOnly];
  [board setString:_key.stringValue forType:NSPasteboardTypeString];
  [board setString:@"" forType:@"org.nspasteboard.ConcealedType"];
  sender.title = @"Copied";
  NSAccessibilityPostNotificationWithUserInfo(
      self, NSAccessibilityAnnouncementRequestedNotification, @{
        NSAccessibilityAnnouncementKey : sender.title,
        NSAccessibilityPriorityKey : @(NSAccessibilityPriorityHigh)
      });
  __weak NSButton* weak = sender;
  dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC),
                 dispatch_get_main_queue(), ^{
                   weak.title = @"Copy";
                 });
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
         [self finish:@"Sign out all devices"
               action:@selector(signOutByEmail:)
                other:@"Erase account"
               action:@selector(eraseByEmail:)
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
  [self open:@"Bring back earlier data"
       detail:@"Downloading the last 30 days…"
      request:@{@"op" : @"history"}
         then:^(TangentAccountSheet* sheet, NSDictionary* result) {
           [sheet showPast:result];
         }];
}

- (void)showPast:(NSDictionary*)result {
  [self start:@"Bring back earlier data"
       detail:
           @"Pick a moment before something went missing or was changed. You "
           @"then choose what to bring back. Nothing is deleted."];
  TangentAccountRows* rows = [self rows];
  CGFloat y = [rows next] + 15;
  [self text:@"Moment"
          in:rows
           x:kCardInset + 2
           y:&y
       width:100
        font:[NSFont systemFontOfSize:14 weight:NSFontWeightMedium]
       color:AccountColor(0x222330, 0xf7f7fa)
       lines:1];
  [rows setFrameSize:NSMakeSize(kColumn, y + 15)];
  _moment = [[NSDatePicker alloc] initWithFrame:NSZeroRect];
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
  _moment.font = [NSFont systemFontOfSize:14];
  _moment.bezeled = _moment.bordered = NO;
  _moment.drawsBackground = NO;
  [_moment sizeToFit];
  [_moment
      setFrameOrigin:NSMakePoint(kColumn - kCardInset - NSWidth(_moment.frame),
                                 round((NSHeight(rows.frame) -
                                        NSHeight(_moment.frame)) /
                                       2) -
                                     1)];
  [rows addSubview:_moment];
  [self cardWith:rows];
  rows = [self rows];
  [self choice:@"Changes replaced by another device"
          icon:AccountIcon::Swap
        action:@selector(replaced:)
            in:rows];
  [self cardWith:rows];
  _y += 6;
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
  constexpr CGFloat kBox = 22;
  NSMutableArray* boxes = [NSMutableArray array];
  TangentAccountRows* rows = [self rows];
  for (NSDictionary* kind in kinds) {
    CGFloat y = [rows next] + 12;
    NSButton* box = [NSButton
        checkboxWithTitle:[NSString stringWithFormat:@"%@ (%@)",
                                                     AccountKind(kind[@"kind"]),
                                                     kind[@"count"]]
                   target:self
                   action:nil];
    box.font = [NSFont systemFontOfSize:14 weight:NSFontWeightMedium];
    box.identifier = kind[@"kind"];
    box.frame = NSMakeRect(kCardInset, y, kColumn - 2 * kCardInset, 22);
    [rows addSubview:box];
    [boxes addObject:box];
    y += 22;
    NSMutableArray* names = [NSMutableArray array];
    for (NSString* name in kind[@"names"]) {
      if (name.length)
        [names addObject:name];
    }
    if (names.count) {
      y += 3;
      [self text:[names componentsJoinedByString:@"\n"]
              in:rows
               x:kCardInset + kBox
               y:&y
           width:kColumn - 2 * kCardInset - kBox
            font:[NSFont systemFontOfSize:12]
           color:AccountColor(0x626370, 0xb1b2bf)
           lines:0];
    }
    [rows setFrameSize:NSMakeSize(kColumn, y + 12)];
  }
  _kinds = boxes;
  [self cardWith:rows];
  _y += 6;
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
    [self backToAccount:sender];
  else if (_confirm)
    [self showCode:_preview];
  else
    [self showEmail];
}

- (void)showError:(NSString*)message {
  if (_primary.action == @selector(saveCookies:))
    _primary.enabled = YES;
  _error.stringValue = message;
  // What's below moves down, and back up when the message is shorter.
  NSRect frame = _error.frame;
  CGFloat height = ceil([_error sizeThatFits:NSMakeSize(kColumn, 1000)].height);
  CGFloat before = _error.hidden ? 0 : NSHeight(frame) + 7;
  CGFloat more = height + 7 - before;
  if (_error && more) {
    for (NSView* view in self.contentView.subviews) {
      if (view != _error && NSMinY(view.frame) >= NSMinY(frame) - 7)
        [view setFrameOrigin:NSMakePoint(NSMinX(view.frame),
                                         NSMinY(view.frame) + more)];
    }
    [_error setFrameSize:NSMakeSize(kColumn, height)];
    _error.hidden = NO;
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
  // Only normalize a six-digit code. Recovery can instead take a previous
  // password, which must go to the account exactly as entered.
  NSMutableCharacterSet* separators =
      [NSCharacterSet.whitespaceAndNewlineCharacterSet mutableCopy];
  [separators addCharactersInString:@"-‐‑–—"];
  NSString* digits = [[code componentsSeparatedByCharactersInSet:separators]
      componentsJoinedByString:@""];
  BOOL isCode =
      digits.length == 6 &&
      [digits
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
  _code = isCode ? digits : nil;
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
    [self waitForAccount:@"Signing in…"];
    [_actions login:_email password:_password code:_code];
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
  if (proofs) {
    [self hold:@"Resetting…"];
    [self clearDraft];
    [_actions recover:_email proofs:proofs password:secret];
  } else {
    [self waitForAccount:@"Turning on sync…"];
    [_actions enableSync:_email code:_code password:secret];
  }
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
  [self finish:@"Keep data on this Mac"
        action:@selector(confirmSignOut:)
         other:@"Remove data from this Mac…"
        action:@selector(reviewRemoval:)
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
          rect:AccountButtonFrame(_y)];
  _y += kButtonHeight + 10;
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
  [self waitWithTitle:title committing:YES];
}
@end
