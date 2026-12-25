// Copyright 2026 The Tangent Authors
// Run scripts/test-account-sheet.sh [optional PNG directory]. This uses the
// product panel offscreen, with no Chromium, Keychain or service connection.
#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>

#import "../tangent-chromium/browser/sync/tangent_account_sheet_mac.inc"

#include <cassert>
#include <initializer_list>

@interface TestAccountActions : NSObject <TangentAccountActions>
@property(nonatomic, copy) NSDictionary* request;
@property(nonatomic, copy) void (^reply)(NSDictionary*);
@property(nonatomic, copy) NSDictionary* proofs;
@property(nonatomic) int sends;
@property(nonatomic) int enables;
@property(nonatomic) int stops;
@property(nonatomic) int saves;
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
  self.saves++;
}
- (void)signOut {
  self.stops++;
}
- (void)signOutAndRemoveData {
  self.removals++;
}
@end

// Whether anybody could see it. The panel of this test is never on a screen.
@interface TestSheet : TangentAccountSheet
@property(nonatomic) BOOL covered;
@end

@implementation TestSheet
- (NSWindowOcclusionState)occlusionState {
  return self.covered ? 0 : NSWindowOcclusionStateVisible;
}
@end

// The pages the gallery at tangent://surfaces draws, from the real sheet: the
// kind, the place and the words of everything on them.
static NSMutableArray<NSDictionary*>* pages;

static NSArray* Ink(NSColor* color) {
  NSMutableArray* both = [NSMutableArray array];
  for (NSString* name in @[ NSAppearanceNameAqua, NSAppearanceNameDarkAqua ]) {
    [[NSAppearance appearanceNamed:name] performAsCurrentDrawingAppearance:^{
      NSColor* c = [color colorUsingColorSpace:NSColorSpace.sRGBColorSpace];
      const CGFloat parts[] = {c.redComponent, c.greenComponent,
                               c.blueComponent, c.alphaComponent};
      unsigned rgba = 0;
      for (CGFloat part : parts)
        rgba = rgba << 8 | static_cast<unsigned>(lround(part * 255));
      [both addObject:@(rgba)];
    }];
  }
  return both;
}

static void Describe(NSView* view, NSView* on, NSMutableArray* parts) {
  if (view.hidden)
    return;
  NSRect at = [view convertRect:view.bounds toView:on];
  NSMutableDictionary* part = [@{
    @"at" : @[ @(NSMinX(at)), @(NSMinY(at)), @(NSWidth(at)), @(NSHeight(at)) ]
  } mutableCopy];
  if ([view isKindOfClass:TangentAccountButton.class]) {
    TangentAccountButton* button = (TangentAccountButton*)view;
    part[@"words"] = button.title;
    part[@"enabled"] = @(button.enabled);
    if (button.discloses) {
      part[@"kind"] = @"tabs";
      part[@"on"] = @(button.accessibilityExpanded);
    } else if (button.bare) {
      part[@"kind"] = @"eye";
      part[@"words"] = button.accessibilityLabel;
      part[@"icon"] = @(static_cast<int>(button.icon));
    } else if (button.row) {
      part[@"kind"] = @"row";
      part[@"icon"] = @(static_cast<int>(button.icon));
      part[@"leaves"] = @(button.leaves);
      part[@"leads_on"] = @(button.leadsOn);
    } else if (button.aside) {
      part[@"kind"] = @"aside";
    } else {
      part[@"kind"] = @"button";
      part[@"art"] = @(static_cast<int>(button.part));
    }
  } else if ([view isKindOfClass:NSButton.class]) {
    NSButton* button = (NSButton*)view;
    part[@"words"] = button.title;
    part[@"kind"] = @"check";
    part[@"size"] = @(button.font.pointSize);
    part[@"on"] = @(button.state == NSControlStateValueOn);
  } else if ([view isKindOfClass:TangentAccountWell.class]) {
    NSTextField* field = view.subviews.firstObject;
    part[@"kind"] = @"field";
    part[@"words"] = field.placeholderAttributedString.string;
    part[@"on"] = @(((TangentAccountWell*)view).focused);
    part[@"typed"] =
        [field isKindOfClass:NSSecureTextField.class]
            ? [@"" stringByPaddingToLength:field.stringValue.length
                                withString:@"•"
                           startingAtIndex:0]
            : field.stringValue;
    part[@"centred"] = @(field.alignment == NSTextAlignmentCenter);
    part[@"right"] = @(NSWidth(at) - NSMaxX(field.frame) + 2);
  } else if ([view isKindOfClass:NSTextField.class]) {
    NSTextField* label = (NSTextField*)view;
    NSDictionary* traits =
        [label.font.fontDescriptor objectForKey:NSFontTraitsAttribute];
    double weight = [traits[NSFontWeightTrait] doubleValue];
    part[@"kind"] = @"text";
    part[@"words"] = label.stringValue;
    part[@"size"] = @(label.font.pointSize);
    part[@"weight"] = weight >= .3 ? @600 : weight > .1 ? @500 : @400;
    part[@"ink"] = Ink(label.textColor);
    part[@"line"] =
        @(ceil([[NSLayoutManager new] defaultLineHeightForFont:label.font]));
    part[@"lines"] = @(label.maximumNumberOfLines);
    part[@"mono"] = @(label.font.fixedPitch);
    part[@"right"] = @(label.alignment == NSTextAlignmentRight);
  } else if ([view isKindOfClass:NSDatePicker.class]) {
    NSDateFormatter* format = [NSDateFormatter new];
    format.dateFormat = @"M/d/yyyy,   h:mm a";
    part[@"kind"] = @"date";
    part[@"words"] = [format stringFromDate:((NSDatePicker*)view).dateValue];
  } else if ([view isKindOfClass:NSImageView.class]) {
    part[@"kind"] = @"warning";
  } else if ([view isKindOfClass:TangentAccountIcon.class]) {
    part[@"kind"] = @"icon";
    part[@"icon"] = @(static_cast<int>(((TangentAccountIcon*)view).icon));
  } else if ([view isKindOfClass:TangentAccountLaptop.class]) {
    part[@"kind"] = @"laptop";
  } else if ([view isKindOfClass:TangentAccountCard.class]) {
    NSView* rows = ((NSScrollView*)view.subviews.firstObject).documentView;
    NSMutableArray* inside = [NSMutableArray array];
    for (NSView* child in rows.subviews)
      Describe(child, rows, inside);
    part[@"kind"] = @"card";
    part[@"parts"] = inside;
    part[@"rules"] = [rows valueForKey:@"rules"] ?: @[];
    part[@"content"] = @(NSHeight(rows.frame));
  } else {
    // The gallery can't draw this. Teach it, here and in secant_catalog.rs.
    assert([view isKindOfClass:TangentAccountCanvas.class]);
    return;
  }
  [parts addObject:part];
  if ([view isKindOfClass:TangentAccountWell.class] && view.subviews.count > 1)
    Describe(view.subviews[1], on, parts);
}

static NSBitmapImageRep* Bitmap(NSSize size) {
  NSBitmapImageRep* bitmap =
      [[NSBitmapImageRep alloc] initWithBitmapDataPlanes:nullptr
                                              pixelsWide:size.width * 2
                                              pixelsHigh:size.height * 2
                                           bitsPerSample:8
                                         samplesPerPixel:4
                                                hasAlpha:YES
                                                isPlanar:NO
                                          colorSpaceName:NSDeviceRGBColorSpace
                                             bytesPerRow:0
                                            bitsPerPixel:0];
  return bitmap;
}

static NSBitmapImageRep* Shot(NSView* view) {
  NSBitmapImageRep* bitmap = Bitmap(view.bounds.size);
  bitmap.size = view.bounds.size;
  [view cacheDisplayInRect:view.bounds toBitmapImageRep:bitmap];
  return bitmap;
}

// AppKit paints its ring around this mask. Compare it with the opaque face
// in the real artwork, ignoring the shadow and the title's font metrics.
static void CheckFocusMask(NSButton* button) {
  NSBitmapImageRep* face = Shot(button);
  NSBitmapImageRep* mask = Bitmap(button.bounds.size);
  [NSGraphicsContext saveGraphicsState];
  NSGraphicsContext.currentContext =
      [NSGraphicsContext graphicsContextWithBitmapImageRep:mask];
  CGContextRef context = NSGraphicsContext.currentContext.CGContext;
  CGContextScaleCTM(context, 2, 2);
  CGContextClearRect(context, button.bounds);
  [NSColor.blackColor set];
  [button drawFocusRingMask];
  [NSGraphicsContext restoreGraphicsState];

  NSRect plate = NSInsetRect(button.bounds, 4, 4);
  assert(NSWidth(plate) == 384 && NSHeight(plate) == 44);
  if (!NSEqualRects(button.focusRingMaskBounds, plate))
    NSLog(@"%@: focus mask %@, button face %@", button.title,
          NSStringFromRect(button.focusRingMaskBounds), NSStringFromRect(plate));
  assert(NSEqualRects(button.focusRingMaskBounds, plate));
  // At 2x the edge is eight pixels in. Compare both axes and the radius
  // along each corner's diagonal, allowing one antialiased pixel.
  for (int right : {0, 1}) {
    for (int bottom : {0, 1}) {
      auto edge = [&](NSBitmapImageRep* image, bool across, bool down) {
        for (int i = 0; i < 40; ++i) {
          int x = across ? i : image.pixelsWide / 2;
          int y = down ? i : image.pixelsHigh / 2;
          if (right)
            x = image.pixelsWide - 1 - x;
          if (bottom)
            y = image.pixelsHigh - 1 - y;
          if ([image colorAtX:x y:y].alphaComponent >= .5)
            return i;
        }
        return -1;
      };
      assert(edge(mask, true, false) == 8 && edge(mask, false, true) == 8);
      assert(edge(face, true, false) == 8 && edge(face, false, true) == 8);
      assert(edge(face, true, true) > 8);
      assert(abs(edge(mask, true, true) - edge(face, true, true)) <= 1);
    }
  }
}

static NSEvent* Pointer(NSEventType type) {
  return [NSEvent enterExitEventWithType:type
                                location:NSZeroPoint
                           modifierFlags:0
                               timestamp:0
                            windowNumber:0
                                 context:nil
                             eventNumber:0
                          trackingNumber:0
                                userData:nullptr];
}

// Every button answers the pointer, goes down at once and comes back by
// itself. One that can't be used does nothing.
static void Feel(NSView* view) {
  for (NSView* child in view.subviews)
    Feel(child);
  if (![view isKindOfClass:TangentAccountButton.class] || view.hidden)
    return;
  TangentAccountButton* button = (TangentAccountButton*)view;
  auto look = ^NSData*() {
    return Shot(button).TIFFRepresentation;
  };
  NSData* rest = look();
  [button mouseEntered:Pointer(NSEventTypeMouseEntered)];
  NSData* hover = look();
  [button highlight:YES];
  NSData* down = look();
  assert([hover isEqual:rest] != button.enabled);
  assert([down isEqual:hover] != button.enabled);
  [button highlight:NO];
  assert([look() isEqual:hover]);
  [button highlight:YES];
  assert([look() isEqual:down]);
  [button highlight:NO];
  int frames = 0;
  while ([button step:1. / 60])
    ++frames;
  assert(button.enabled ? frames > 5 && frames < 30 : !frames);
  assert([look() isEqual:hover]);
  [button mouseExited:Pointer(NSEventTypeMouseExited)];
  assert([look() isEqual:rest]);
}

static void Capture(TangentAccountSheet* panel,
                    NSString* directory,
                    NSString* name) {
  NSView* view = panel.contentView;
  [view layoutSubtreeIfNeeded];
  NSRect bounds = view.bounds;
  for (NSView* child in view.subviews) {
    assert(child.hidden || NSContainsRect(bounds, child.frame));
  }
  NSView* main = panel.defaultButtonCell.controlView;
  if ([name isEqual:@"firstkey"] || [name isEqual:@"email"] ||
      [name isEqual:@"password"] || [name isEqual:@"code"] ||
      [name isEqual:@"signin"])
    CheckFocusMask((NSButton*)main);
  // Nothing above the main button leaves a hole.
  CGFloat above = 0;
  for (NSView* child in view.subviews) {
    if (!child.hidden && NSMinY(child.frame) < NSMinY(main.frame))
      above = MAX(above, NSMaxY(child.frame));
  }
  assert(NSMinY(main.frame) + 4 - above <= 24);
  if (![[pages valueForKey:@"name"] containsObject:name]) {
    NSMutableArray* parts = [NSMutableArray array];
    for (NSView* child in view.subviews)
      Describe(child, view, parts);
    if (![name isEqual:@"hover"] && ![name isEqual:@"pressed"])
      Feel(view);
    [pages addObject:@{
      @"name" : name,
      @"title" : panel.title,
      @"height" : @(NSHeight(bounds)),
      @"parts" : parts
    }];
  }
  NSImageRep* art = AccountArt(view).representations.firstObject;
  assert(art.pixelsWide == kSheetWidth * 2);
  assert(art.pixelsHigh == (kPanelHeight + kPartRows * kRowHeight) * 2);
  if (!directory)
    return;
  NSString* mode = AccountDark(view.effectiveAppearance) ? @"dark" : @"light";
  NSString* file = [NSString stringWithFormat:@"%@-%@.png", mode, name];
  NSData* png = [Shot(view) representationUsingType:NSBitmapImageFileTypePNG
                                     properties:@{}];
  assert([png writeToFile:[directory stringByAppendingPathComponent:file]
               atomically:YES]);
}

static NSProgressIndicator* Spinner(NSButton* button) {
  for (NSView* child in button.subviews) {
    if ([child isKindOfClass:NSProgressIndicator.class])
      return (NSProgressIndicator*)child;
  }
  return nil;
}

// The coordinator completes authentication by presenting the next page.
// Keep that presentation back until we've tried a second click and edits.
static void CheckCreation(BOOL success) {
  TestAccountActions* host = [TestAccountActions new];
  TangentAccountSheet* panel =
      [[TangentAccountSheet alloc] initWithActions:host lab:YES];
  panel.appearance = NSApp.appearance;
  [panel becomeKeyWindow];
  [panel showCode:nil];
  NSTextField* code = [panel valueForKey:@"first"];
  code.stringValue = @" 012-345 ";
  NSButton* proceed = [panel valueForKey:@"primary"];
  [proceed performClick:nil];
  NSButton* submit = [panel valueForKey:@"primary"];
  assert([submit.title isEqual:@"Turn on sync"] && !Spinner(submit));
  NSTextField* first = [panel valueForKey:@"first"];
  NSTextField* confirm = [panel valueForKey:@"confirm"];
  first.stringValue = confirm.stringValue = @"sample password only";
  [panel makeFirstResponder:confirm];
  assert(confirm.currentEditor);
  [submit performClick:nil];
  assert(host.enables == 1 && !submit.enabled);
  NSProgressIndicator* spinner = Spinner(submit);
  assert(spinner && spinner.window == panel &&
         !spinner.hiddenOrHasHiddenAncestor);
  assert(spinner.indeterminate && !spinner.displayedWhenStopped &&
         spinner.style == NSProgressIndicatorStyleSpinning);
  assert(!NSIsEmptyRect(spinner.frame) &&
         NSContainsRect(submit.bounds, spinner.frame));
  [submit performClick:nil];
  assert(host.enables == 1 && Spinner(submit) == spinner);
  for (NSTextField* field in @[ first, confirm ]) {
    assert(!field.enabled && !field.currentEditor);
    [field selectText:nil];
    assert(!field.currentEditor && !field.stringValue.length);
  }

  if (success) {
    [panel showRecoveryKey:@"synthetic recovery key"
                     title:@"Save your recovery key"
                    detail:@"Keep it safe."
                      note:nil];
    assert([panel.defaultButtonCell.title isEqual:@"Done"]);
  } else {
    assert([panel retryAuthentication:@"Try again."]);
    NSTextField* error = [panel valueForKey:@"error"];
    assert(!error.hidden && [error.stringValue isEqual:@"Try again."]);
    assert(first.enabled && first.currentEditor && confirm.enabled);
    assert([submit.title isEqual:@"Turn on sync"]);
    assert(![panel retryAuthentication:@"Stale refusal."]);
    assert([[panel valueForKey:@"code"] isEqual:@"012345"]);
  }
  NSButton* next = [panel valueForKey:@"primary"];
  assert(!spinner.superview && next.enabled && !Spinner(next));
  [panel cancelOperation:nil];
  assert(![panel valueForKey:@"code"]);
  [panel resignKeyWindow];
}

static void Exercise(NSString* directory, BOOL lab) {
  TestAccountActions* host = [TestAccountActions new];
  TestSheet* panel = [[TestSheet alloc] initWithActions:host lab:lab];
  panel.appearance = NSApp.appearance;
  [panel becomeKeyWindow];
  [panel showEmail];
  auto field = ^NSTextField*(NSString* key) {
    return [panel valueForKey:key];
  };
  // The button with this title, also inside a card.
  auto button = ^NSButton*(NSString* title) {
    NSMutableArray<NSView*>* views = [panel.contentView.subviews mutableCopy];
    for (NSUInteger i = 0; i < views.count; i++) {
      if ([views[i] isKindOfClass:NSButton.class] &&
          [((NSButton*)views[i]).title isEqual:title])
        return (NSButton*)views[i];
      [views addObjectsFromArray:views[i].subviews];
    }
    return nil;
  };
  auto option = ^(NSString* title) {
    NSButton* found = button(title);
    assert(found.enabled);
    [found sendAction:found.action to:found.target];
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
    [close mouseEntered:Pointer(NSEventTypeMouseEntered)];
    Capture(panel, directory, @"hover");
    [close highlight:YES];
    Capture(panel, directory, @"pressed");
    [close highlight:NO];
    [close mouseExited:Pointer(NSEventTypeMouseExited)];
  }
  // No room is kept free for an error. With one, the page grows by its height,
  // and the error is right under the field.
  CGFloat height = NSHeight(panel.contentView.frame);
  assert(field(@"error").hidden);
  field(@"first").stringValue = @"invalid";
  press(@"primary");
  assert(!host.sends && field(@"error").stringValue.length);
  NSRect said = field(@"error").frame;
  assert(!field(@"error").hidden && NSHeight(said) > 10);
  assert(NSMinY(said) - NSMaxY(well.frame) == 7);
  assert(NSHeight(panel.contentView.frame) == height + NSHeight(said) + 7);
  for (NSView* view in panel.contentView.subviews) {
    if (view != field(@"error") && ![view isKindOfClass:TangentAccountCanvas.class])
      assert(!NSIntersectsRect(view.frame, said));
  }
  Capture(panel, directory, @"invalid");
  // The same error again doesn't move anything.
  press(@"primary");
  assert(NSHeight(panel.contentView.frame) == height + NSHeight(said) + 7);
  field(@"first").stringValue = @" demo@example.test ";
  press(@"primary");
  assert(host.sends == 1 && !panel.defaultButtonCell.enabled);
  assert(Spinner([panel valueForKey:@"primary"]) && !field(@"first").enabled);
  assert([host.request isEqual:(@{
    @"op" : @"code",
    @"for" : @"sign-up",
    @"email" : @"demo@example.test"
  })]);
  host.reply(@{@"error" : @"Wait a minute before requesting another code."});
  assert(!Spinner([panel valueForKey:@"primary"]) &&
         panel.defaultButtonCell.enabled);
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
  field(@"first").stringValue = @"012 345";
  press(@"primary");
  assert([[panel valueForKey:@"code"] isEqual:@"012345"]);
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
  // Each field shows and hides what's in it. Nothing else changes.
  auto eye = ^TangentAccountButton*(NSString* key) {
    return field(key).superview.subviews[1];
  };
  auto reveal = ^(NSString* key) {
    NSTextField* old = field(key);
    NSString* typed = old.stringValue;
    BOOL secure = [old isKindOfClass:NSSecureTextField.class];
    TangentAccountWell* box = (TangentAccountWell*)old.superview;
    [panel makeFirstResponder:old];
    old.currentEditor.selectedRange = NSMakeRange(3, 4);
    [eye(key) performClick:nil];
    NSTextField* now = field(key);
    assert(now != old && !old.superview && !old.stringValue.length);
    assert(now.superview == box && [now.stringValue isEqual:typed]);
    assert([now isKindOfClass:NSSecureTextField.class] != secure);
    assert(NSEqualRects(now.frame, old.frame) && now.delegate == old.delegate);
    assert([now.accessibilityLabel isEqual:old.accessibilityLabel]);
    assert(now.currentEditor && box.focused);
    assert(NSEqualRanges(now.currentEditor.selectedRange, NSMakeRange(3, 4)));
    assert([eye(key).accessibilityLabel hasPrefix:secure ? @"Hide" : @"Show"]);
    assert([[panel valueForKey:@"fields"] containsObject:now]);
    assert(![[panel valueForKey:@"fields"] containsObject:old]);
  };
  reveal(@"first");
  assert(panel.initialFirstResponder == field(@"first"));
  assert([field(@"confirm") isKindOfClass:NSSecureTextField.class]);
  NSTextView* editor = (NSTextView*)field(@"first").currentEditor;
  assert(!editor.automaticQuoteSubstitutionEnabled &&
         !editor.automaticSpellingCorrectionEnabled &&
         !editor.automaticTextReplacementEnabled &&
         !editor.continuousSpellCheckingEnabled);
  reveal(@"first");
  reveal(@"confirm");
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
  // Every page starts with it hidden, and what's shown can be sent too.
  assert([field(@"confirm") isKindOfClass:NSSecureTextField.class]);
  reveal(@"first");
  Capture(panel, directory, @"shown");
  press(@"primary");
  assert(!eye(@"first").enabled && !eye(@"confirm").enabled);
  assert(!field(@"first").enabled);
  assert(host.enables == 1 && !field(@"first").stringValue.length &&
         !field(@"confirm").stringValue.length);
  assert(!panel.defaultButtonCell.enabled);
  [panel cancelOperation:nil];
  assert(!panel.defaultButtonCell.enabled);
  [panel showCode:nil];
  assert(![panel valueForKey:@"code"]);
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
  assert(Spinner([panel valueForKey:@"primary"]));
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
  // What the coordinator and the engine say, in their own words.
  auto status = ^(NSString* name, NSString* detail) {
    [panel showMessage:@"Tangent Sync" detail:detail allowSignOut:YES];
    Capture(panel, directory, name);
  };
  auto message = ^(NSString* name, NSString* title, NSString* detail) {
    [panel showMessage:title detail:detail allowSignOut:NO];
    Capture(panel, directory, name);
  };
  message(@"unavailable", @"Tangent Account",
          @"Sync isn’t configured in this build. Your profiles, spaces and "
          @"bookmarks stay on this Mac.");
  message(@"locked", @"Tangent Sync",
          @"Couldn’t read the session. Unlock Keychain and restart Tangent.");
  message(@"checking", @"Tangent Sync", @"Checking for newer changes…");
  message(@"confirmed", @"Tangent Sync",
          @"Confirmed. Sync will resume automatically.");
  message(@"restoring", @"Tangent Sync", @"Restoring the items on this Mac.");
  message(@"updated", @"Tangent Sync",
          @"The changes have been updated. Open Tangent Account again to "
          @"review them.");
  message(@"stale", @"Review needed",
          @"Sync changed while you were reviewing. Open Tangent Account again "
          @"to see the latest changes.");
  panel.deletions = @{
    @"token" : @"sample-review",
    @"counts" : @[
      @{@"kind" : @"item", @"deleting" : @7, @"left" : @2},
      @{@"kind" : @"space", @"deleting" : @2, @"left" : @0}
    ]
  };
  status(@"pending",
         @"Uploads paused. Review the changes before deleting data on other "
         @"devices.");
  // Deciding is the main thing to do here.
  assert([panel.defaultButtonCell.title isEqual:@"Review deletions"]);
  press(@"primary");
  Capture(panel, directory, @"deletions");
  assert(!panel.showingStatus);
  option(@"Decide later");
  assert(!host.approvals && !host.restorations);
  NSDictionary* pending = panel.deletions;
  [panel reviewDeletions:nil];
  // Return loses nothing.
  press(@"primary");
  [panel restoreDeletions:nil];
  [panel deleteEverywhere:nil];
  assert(host.restorations == 1 && !host.approvals);
  panel.deletions = pending;
  [panel reviewDeletions:nil];
  option(@"Delete on all devices");
  [panel deleteEverywhere:nil];
  assert(host.approvals == 1 && host.restorations == 1);
  panel.excludedSites = @[ @"example.test" ];
  [panel manageCookies:nil];
  assert([panel.title isEqual:@"Cookies"]);
  Capture(panel, directory, @"choices");
  NSButton* box = nil;
  int choices = 0;
  for (NSView* view in panel.contentView.subviews) {
    if (![view isKindOfClass:NSButton.class])
      continue;
    NSButton* button = (NSButton*)view;
    if ([[(id)button.cell accessibilityRole] isEqual:NSAccessibilityCheckBoxRole]) {
      ++choices;
      box = button;
    }
  }
  assert(choices == 1);
  assert([box.title isEqual:@"Sync cookies to stay signed in"]);
  assert([box.accessibilityTitle isEqual:box.title]);
  assert(box.state == NSControlStateValueOn);
  [box performClick:nil];
  assert(!panel.cookies);
  press(@"primary");
  assert(host.saves == 1);
  // Devices. The button inside a card, by its title and device.
  auto inside = ^NSButton*(NSString* title, NSString* device) {
    for (NSView* card in panel.contentView.subviews) {
      if (![card isKindOfClass:TangentAccountCard.class])
        continue;
      NSScrollView* scroll = card.subviews.firstObject;
      for (NSView* view in scroll.documentView.subviews) {
        assert(NSContainsRect(scroll.documentView.bounds, view.frame));
        if ([view isKindOfClass:NSButton.class] &&
            [((NSButton*)view).title isEqual:title] &&
            (!device || [view.identifier isEqual:device]))
          return (NSButton*)view;
      }
    }
    return nil;
  };
  auto tap = ^(NSButton* button) {
    assert(button.enabled);
    [button sendAction:button.action to:button.target];
  };
  // What the cards say, from the top.
  auto cards = ^NSString*() {
    NSMutableString* all = [NSMutableString string];
    for (NSView* card in panel.contentView.subviews) {
      if (![card isKindOfClass:TangentAccountCard.class])
        continue;
      NSScrollView* scroll = card.subviews.firstObject;
      for (NSView* view in scroll.documentView.subviews) {
        if ([view isKindOfClass:NSTextField.class])
          [all appendFormat:@"%@|", ((NSTextField*)view).stringValue];
      }
    }
    return all;
  };
  // 12 December 2026, at noon UTC.
  NSNumber* since = @1797076800000;
  NSDictionary* home = @{
    @"id" : @"home-id",
    @"name" : @"Home",
    @"current" : @NO,
    @"since" : since,
    @"tabs" : @[
      @{
        @"space" : @"Travel",
        @"title" : @"Trip",
        @"url" : @"https://example.com/"
      },
      @{
        @"space" : @"Reading",
        @"title" : @"",
        @"url" : @"https://example.org/an/address/that/is/much/longer/than/its/line"
      }
    ]
  };
  NSDictionary* laptop = @{
    @"id" : @"laptop-id",
    @"name" : @"Laptop",
    @"current" : @YES,
    @"since" : since,
    @"tabs" : @[]
  };
  [panel showDevices:@[ home, laptop ]];
  // This Mac is first. Tabs are folded away, and nobody else's are missing.
  assert([cards() isEqual:@"Laptop|First signed in Dec 12, 2026|This Mac|"
                          @"Home|First signed in Dec 12, 2026|"]);
  assert(!inside(@"1 open tab", nil) && inside(@"2 open tabs", @"home-id"));
  Capture(panel, directory, @"devices");
  tap(inside(@"2 open tabs", @"home-id"));
  assert([cards() hasSuffix:@"Trip|Travel · example.com/|"
                            @"example.org/an/address/that/is/much/longer/than/"
                            @"its/line|Reading|"]);
  NSButton* shown = inside(@"2 open tabs", @"home-id");
  assert(shown.accessibilityExpanded && panel.firstResponder == shown);
  Capture(panel, directory, @"devicetabs");
  tap(shown);
  assert(![cards() containsString:@"Trip"]);
  // Two devices can have the same name. The button knows which one it's for.
  NSMutableDictionary* twin = [home mutableCopy];
  twin[@"id"] = @"twin-id";
  auto out = ^(NSString* devices) {
    field(@"first").stringValue = @"test secret";
    press(@"primary");
    assert([host.request isEqual:(@{
      @"op" : @"sign-out",
      @"devices" : devices,
      @"password" : @"test secret"
    })]);
    host.reply(@{});
    assert([host.request isEqual:@{@"op" : @"devices"}]);
  };
  for (NSString* one in @[ @"home-id", @"twin-id" ]) {
    [panel showDevices:@[ laptop, home, twin ]];
    tap(inside(@"Sign out", one));
    assert([panel.title isEqual:@"Sign out this device?"]);
    assert([cards() isEqual:@"Home|First signed in Dec 12, 2026|"]);
    Capture(panel, directory, @"signoutother");
    int asked = host.sends;
    press(@"primary");
    assert(host.sends == asked);
    out(one);
  }
  // More than fit on the screen, which scroll.
  NSMutableArray* many = [NSMutableArray arrayWithObject:laptop];
  for (int i = 0; i < 12; i++) {
    NSMutableDictionary* device = [home mutableCopy];
    device[@"id"] = [NSString stringWithFormat:@"id-%d", i];
    device[@"name"] = i ? @"Home" : @"The laptop with the very long name that "
                                    @"its owner never thought about";
    [many addObject:device];
  }
  [panel showDevices:many];
  Capture(panel, directory, @"devicesmany");
  tap(inside(@"2 open tabs", @"id-11"));
  assert(inside(@"2 open tabs", @"id-11").accessibilityExpanded);
  for (NSView* view in panel.contentView.subviews) {
    if ([view isKindOfClass:NSButton.class] &&
        [((NSButton*)view).title isEqual:@"Sign out all other devices…"]) {
      tap((NSButton*)view);
      break;
    }
  }
  assert([panel.title isEqual:@"Sign out all other devices?"] &&
         !cards().length);
  Capture(panel, directory, @"signoutothers");
  out(@"others");
  // This Mac has its own questions.
  [panel showDevices:@[ laptop ]];
  Capture(panel, directory, @"devicesone");
  tap(inside(@"Sign out", @"laptop-id"));
  assert([panel.title isEqual:@"Sign out of this Mac?"]);
  assert([host.request isEqual:@{@"op" : @"unsent"}]);
  [panel showDevices:@[]];
  // The three pages that something has to be loaded for.
  auto asked = ^(int count, NSTimeInterval seconds) {
    NSDate* end = [NSDate dateWithTimeIntervalSinceNow:seconds];
    while (host.sends < count && end.timeIntervalSinceNow > 0)
      [NSRunLoop.mainRunLoop
             runMode:NSDefaultRunLoopMode
          beforeDate:[NSDate dateWithTimeIntervalSinceNow:.01]];
    return host.sends == count;
  };
  NSDictionary* away = @{@"error" : @"The server is away.", @"again" : @0.05};
  auto uncovered = ^{
    [NSNotificationCenter.defaultCenter
        postNotificationName:NSWindowDidChangeOcclusionStateNotification
                      object:panel];
  };
  auto displays = ^(NSNotificationName what) {
    NSWorkspace* workspace = NSWorkspace.sharedWorkspace;
    [workspace.notificationCenter postNotificationName:what object:workspace];
  };
  auto loads = ^(NSString* title, NSString* op, NSDictionary* good,
                 void (^open)(void)) {
    NSDictionary* request = @{@"op" : op};
    // While it loads one can only close it.
    open();
    int count = host.sends;
    assert([panel.title isEqual:title] && [host.request isEqual:request]);
    assert(!panel.defaultButtonCell.enabled &&
           Spinner([panel valueForKey:@"primary"]));
    assert(((NSButton*)[panel valueForKey:@"closeButton"]).enabled);
    host.reply(away);
    assert([panel.title isEqual:title] && panel.defaultButtonCell.enabled &&
           [panel.defaultButtonCell.title isEqual:@"Done"]);
    assert(host.sends == count);
    // It asks again by itself. The same answer leaves the page as it is.
    NSArray* before = panel.contentView.subviews;
    for (int i = 0; i < 3; i++) {
      assert(asked(++count, 5) && [host.request isEqual:request]);
      host.reply(away);
      assert([panel.contentView.subviews isEqual:before]);
    }
    // Not while nobody can see it, however long that is, but right after.
    panel.covered = YES;
    assert(!asked(count + 1, .4));
    uncovered();  // some other change
    assert(host.sends == count);
    panel.covered = NO;
    uncovered();
    assert(host.sends == ++count);
    uncovered();
    assert(host.sends == count);
    host.reply(away);
    displays(NSWorkspaceScreensDidSleepNotification);
    assert(!asked(count + 1, .4));
    uncovered();
    assert(host.sends == count);
    displays(NSWorkspaceScreensDidWakeNotification);
    assert(host.sends == ++count);
    // Another answer shows, and what was asked for replaces it.
    host.reply(@{@"error" : @"Sync isn’t running.", @"again" : @0.05});
    assert(![panel.contentView.subviews isEqual:before]);
    assert(asked(++count, 5));
    host.reply(good);
    assert(![panel.defaultButtonCell.title isEqual:@"One moment…"] &&
           !asked(count + 1, .3));
    // A sign-out stays on the page, and isn't asked about again.
    open();
    ++count;
    host.reply(@{@"error" : @"This device was signed out."});
    before = panel.contentView.subviews;
    BOOL said = NO;
    for (NSView* view in before)
      said |= [view isKindOfClass:NSTextField.class] &&
              [((NSTextField*)view).stringValue
                  isEqual:@"This device was signed out."];
    assert(said && panel.defaultButtonCell.enabled);
    assert(!asked(count + 1, .3));
    uncovered();
    displays(NSWorkspaceScreensDidWakeNotification);
    assert(host.sends == count &&
           [panel.contentView.subviews isEqual:before]);
    // Nothing is sent after the page is gone: before it was time to ask,
    // while it was covered, or while it waited for the answer.
    open();
    ++count;
    host.reply(away);
    [panel cancelOperation:nil];
    assert(!asked(count + 1, .3));
    open();
    ++count;
    host.reply(away);
    panel.covered = YES;
    assert(!asked(count + 1, .3));
    [panel cancelOperation:nil];
    panel.covered = NO;
    uncovered();
    assert(host.sends == count);
    open();
    ++count;
    void (^answer)(NSDictionary*) = host.reply;
    [panel showEmail];
    answer(good);
    answer(away);
    assert([panel valueForKey:@"first"] && !asked(count + 1, .3));
  };
  loads(@"Devices", @"devices", @{@"devices" : @[ home, laptop ]}, ^{
    [panel devices:nil];
  });
  loads(@"Your account", @"account", @{
    @"email" : @"demo@example.test",
    @"request" : NSNull.null,
    @"eraseAt" : NSNull.null
  }, ^{
    [panel account:nil];
  });
  loads(@"Bring back earlier data", @"history", @{@"since" : since}, ^{
    [panel past:nil];
  });

  // The account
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

  // The way back is there at once, without asking the server again, and
  // leaves nothing of what was typed.
  __block int sent = host.sends;
  auto back = ^(int count) {
    sent += count;
    press(@"back");
    assert(host.sends == sent && [panel.title isEqual:@"Your account"]);
    assert(panel.defaultButtonCell.enabled &&
           [panel.defaultButtonCell.title isEqual:@"Done"]);
    for (NSString* title in @[
           @"Change password", @"Change email address", @"New recovery key",
           @"New encryption key", @"Erase account"
         ])
      assert(button(title).enabled);
    assert(![panel valueForKey:@"draft"] &&
           ![[panel valueForKey:@"recovering"] boolValue]);
  };
  for (NSString* title in @[
         @"Change password", @"Change email address", @"New recovery key",
         @"New encryption key", @"Erase account"
       ]) {
    option(title);
    back(0);
  }
  option(@"Change password");
  option(@"Forgot password?");
  host.reply(@{});
  back(1);
  option(@"Change password");
  option(@"Forgot password?");
  host.reply(@{});
  type(@[ @"012345" ]);
  press(@"primary");
  back(1);
  option(@"Change email address");
  type(@[ @"new@example.test", @"test secret" ]);
  press(@"primary");
  host.reply(@{});
  host.reply(@{});
  back(2);
  option(@"New recovery key");
  type(@[ @"test secret" ]);
  press(@"primary");
  host.reply(@{});
  back(1);
  option(@"New encryption key");
  type(@[ @"test secret", strong, strong ]);
  press(@"primary");
  host.reply(@{});
  back(1);
  // It asks when the answer may be wrong by now: after a change that seemed to
  // fail, after a minute, after a failed load and once the sheet was closed.
  auto asks = ^{
    press(@"back");
    sent = host.sends;
    assert([host.request isEqual:@{@"op" : @"account"}]);
    assert(!panel.defaultButtonCell.enabled && !button(@"Change password"));
    host.reply(quiet);
  };
  option(@"Erase account");
  type(@[ @"test secret" ]);
  press(@"primary");
  host.reply(@{@"error" : @"The server is unavailable. Try again later."});
  asks();
  option(@"Erase account");
  [panel setValue:[NSDate dateWithTimeIntervalSinceNow:-61]
           forKey:@"accountAt"];
  asks();
  account(@{@"error" : @"This device was signed out."});
  [panel changePassword:nil];
  asks();
  [panel cancelOperation:nil];
  [panel changePassword:nil];
  asks();
  option(@"Erase account");
  type(@[ @"test secret" ]);
  press(@"primary");
  host.reply(@{});
  assert([host.request isEqual:@{@"op" : @"account"}]);
  host.reply(quiet);

  option(@"Change password");
  Capture(panel, directory, @"changepassword");
  type(@[ @"test secret", strong, @"something else entirely" ]);
  sent = host.sends;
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
  option(@"Change password");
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
  option(@"Change email address");
  Capture(panel, directory, @"changeemail");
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
  option(@"New recovery key");
  Capture(panel, directory, @"newrecoverykey");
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
  NSString* key = @"AAAA-BBBB-CCCC-DDDD-EEEE-FFFF-GGGG-HHHH-JJJJ";
  assert([field(@"key").stringValue isEqual:key] && field(@"key").selectable);
  Capture(panel, directory, @"newkey");
  // Never the person's own clipboard.
  assert(panel.pasteboard == NSPasteboard.generalPasteboard);
  panel.pasteboard = [NSPasteboard pasteboardWithUniqueName];
  tap(inside(@"Copy", nil));
  assert([[panel.pasteboard stringForType:NSPasteboardTypeString] isEqual:key]);
  assert([panel.pasteboard.types containsObject:@"org.nspasteboard.ConcealedType"]);
  assert(inside(@"Copied", nil));
  [panel.pasteboard releaseGlobally];
  panel.pasteboard = NSPasteboard.generalPasteboard;
  press(@"primary");
  NSString* trouble = @"Couldn’t save the session in Keychain. Unlock it, then "
                      @"sign out and in again.";
  for (NSString* note in @[ @"", trouble ]) {
    [panel showRecoveryKey:key
                     title:@"Save your recovery key"
                    detail:@"Keep this key somewhere safe. It can help you regain "
                           @"access to your account."
                      note:note];
    Capture(panel, directory, note.length ? @"firstkeytrouble" : @"firstkey");
  }
  [panel showEmail];
  assert(!field(@"key"));

  account(quiet);
  option(@"New encryption key");
  Capture(panel, directory, @"newencryptionkey");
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
  option(@"Erase account");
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
  // The same moment in every picture, then back to an hour ago.
  NSDatePicker* picker = [panel valueForKey:@"moment"];
  NSDate* hour = picker.dateValue;
  picker.minDate = nil;
  picker.dateValue =
      [NSDate dateWithTimeIntervalSince1970:since.doubleValue / 1000];
  Capture(panel, directory, @"past");
  picker.dateValue = hour;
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
  status(@"connecting", @"Connecting…");
  status(@"offline", @"Offline. Sync will retry automatically.");
  status(@"kept", @"Bookmarks stopped syncing in one profile. Your local data is safe.");
  status(@"update", @"Update Tangent to resume syncing.");
  status(@"remote", @"Signed out remotely. Sign in again.");
  status(@"full", @"The account is full.");
  status(@"attention", @"Sync needs attention.");
  status(@"active", @"Connected");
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
    status(@"active", @"Connected");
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
  status(@"active", @"Connected");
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
  status(@"notremoved",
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
  assert(Spinner([panel valueForKey:@"primary"]));
  assert(!button(@"Sign out devices, or start over").enabled);
  [panel showCode:nil];
  assert(!Spinner([panel valueForKey:@"primary"]));
  field(@"first").stringValue = @"012345";
  press(@"primary");
  assert(host.enables == 4 && !field(@"first").stringValue.length);
  assert(Spinner([panel valueForKey:@"primary"]) && !field(@"first").enabled);
  assert([panel retryAuthentication:@"Try again."]);
  assert([panel.title isEqual:@"Check your email"]);
  assert(field(@"first").enabled && field(@"first").currentEditor);
  assert(![panel valueForKey:@"code"]);
  assert([[panel valueForKey:@"password"] isEqual:@"sample password only"]);
  [panel cancelOperation:nil];
  assert(![panel valueForKey:@"password"]);
  [panel resignKeyWindow];
}

// account-sheet-test PAGES [PICTURES]
int main(int argc, char** argv) {
  @autoreleasepool {
    assert(argc > 1);
    // The rest are defaults, such as -AppleLocale.
    NSString* pictures =
        argc > 2 && argv[2][0] != '-' ? @(argv[2]) : nil;
    pages = [NSMutableArray array];
    [NSApplication sharedApplication];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
    for (NSString* appearance in
         @[ NSAppearanceNameAqua, NSAppearanceNameDarkAqua ]) {
      NSApp.appearance = [NSAppearance appearanceNamed:appearance];
      [NSApp.appearance performAsCurrentDrawingAppearance:^{
        CheckCreation(NO);
        CheckCreation(YES);
        Exercise(pictures, NO);
        Exercise(pictures, YES);
      }];
    }
    NSData* json = [NSJSONSerialization
        dataWithJSONObject:pages
                   options:NSJSONWritingPrettyPrinted |
                           NSJSONWritingSortedKeys |
                           NSJSONWritingWithoutEscapingSlashes
                     error:nil];
    assert([json writeToFile:@(argv[1]) atomically:YES]);
  }
}
