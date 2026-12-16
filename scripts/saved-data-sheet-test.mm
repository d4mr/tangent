// Copyright 2026 The Tangent Authors
#import "../tangent-chromium/browser/ui/views/tangent_saved_data_sheet_mac.inc"

#include <cassert>

@interface SavedFixtures : NSObject <TangentSavedDataSource>
@property(nonatomic) BOOL current;
@property(nonatomic) int loads;
@property(nonatomic) int reveals;
@property(nonatomic) int edits;
@property(nonatomic, copy) void (^authenticate)(BOOL);
@property(nonatomic, copy) void (^respond)(NSString*);
@end

@implementation SavedFixtures
- (BOOL)isCurrent { return self.current; }
- (void)cancel {}
- (void)unlock:(void (^)(BOOL))reply { self.authenticate = reply; }
- (void)load:(NSInteger)category reply:(void (^)(NSArray*))reply {
  ++self.loads;
  if (category == 0) {
    reply(@[
      @{@"identifier": @8, @"title": @"example.org",
        @"detail": @"example@example.org", @"symbol": @"key"},
      @{@"identifier": @9, @"title": @"example.test",
        @"detail": @"another user", @"symbol": @"key"}
    ]);
  } else if (category == 1) {
    reply(@[@{@"title": @"Example Person", @"detail": @"42 Sample Street",
              @"extra": @"example@example.org", @"symbol": @"mappin.and.ellipse"}]);
  } else {
    reply(@[@{@"title": @"Card •••• 1234", @"detail": @"Expires 09/30",
              @"symbol": @"creditcard"}]);
  }
}
- (void)showLogin:(int)identifier reply:(void (^)(NSString*))reply {
  assert(identifier == 8);
  ++self.reveals;
  self.respond = reply;
}
- (void)manage:(NSInteger)category { ++self.edits; }
@end

static void Test(NSAppearanceName name, NSString* output) {
  SavedFixtures* data = [SavedFixtures new];
  data.current = YES;
  TangentSavedDataSheet* panel = [[TangentSavedDataSheet alloc] initWithSource:data];
  panel.appearance = [NSAppearance appearanceNamed:name];
  auto capture = ^(NSString* state) {
    NSView* root = panel.contentView;
    [root layoutSubtreeIfNeeded];
    for (NSView* child in root.subviews)
      assert(NSContainsRect(root.bounds, child.frame));
    if (!output)
      return;
    NSString* path = [output stringByAppendingPathComponent:
        [NSString stringWithFormat:@"%@-%@.png", name, state]];
    auto* bitmap = [root bitmapImageRepForCachingDisplayInRect:root.bounds];
    [root cacheDisplayInRect:root.bounds toBitmapImageRep:bitmap];
    assert([[bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}]
        writeToFile:path atomically:YES]);
  };
  NSTableView* list = [panel valueForKey:@"list"];
  NSTextField* secret = [panel valueForKey:@"secret"];
  NSSearchField* search = [panel valueForKey:@"search"];
  auto select = ^(NSUInteger index) {
    [list selectRowIndexes:[NSIndexSet indexSetWithIndex:index] byExtendingSelection:NO];
  };
  [panel openCategory:0];
  capture(@"locked");
  [panel reveal:nil];
  [panel manage:nil];
  assert(!data.loads && !data.reveals && !data.edits);
  [panel unlock:nil];
  data.authenticate(NO);
  assert(!data.loads);
  [panel unlock:nil];
  [panel openCategory:1];
  data.authenticate(YES);
  assert(data.loads == 1 && list.numberOfRows == 1);
  select(0);
  capture(@"addresses");
  [panel openCategory:2];
  capture(@"payments");
  [panel openCategory:0];
  [panel unlock:nil];
  data.authenticate(YES);
  assert(list.numberOfRows == 2);
  select(0);
  capture(@"logins");
  [panel reveal:nil];
  select(1);
  data.respond(@"synthetic");
  assert(![secret.stringValue isEqual:@"synthetic"]);
  select(0);
  [panel reveal:nil];
  data.respond(@"synthetic");
  assert([secret.stringValue isEqual:@"synthetic"]);
  [[panel valueForKey:@"hideTimer"] fire];
  assert(![secret.stringValue isEqual:@"synthetic"]);
  search.stringValue = @"another";
  [panel filter];
  assert(list.numberOfRows == 1);
  search.stringValue = @"no results";
  [panel filter];
  assert(!list.numberOfRows);
  [panel lock:nil];
  assert(!list.numberOfRows && !secret.stringValue.length && !search.stringValue.length);
  [panel unlock:nil];
  data.authenticate(YES);
  select(0);
  [panel reveal:nil];
  data.current = NO;
  data.respond(@"synthetic");
  assert(!list.numberOfRows && !secret.stringValue.length);
  data.current = YES;
  [panel unlock:nil];
  data.authenticate(YES);
  select(0);
  [panel reveal:nil];
  [panel invalidate];
  data.respond(@"synthetic");
  assert(!secret.stringValue.length && !list.numberOfRows && !panel.visible);
}

int main(int argc, char** argv) {
  @autoreleasepool {
    [NSApplication sharedApplication];
    for (NSAppearanceName name in @[ NSAppearanceNameAqua, NSAppearanceNameDarkAqua ])
      Test(name, argc > 1 ? @(argv[1]) : nil);
    puts("PASS: saved data sheet, lock, cancellation, stale replies and timed concealment");
  }
}
