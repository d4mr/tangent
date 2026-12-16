// Copyright 2026 The Tangent Authors
// Also compiled by the offscreen panel test. Rows contain display metadata
// only. A single authenticated value may appear in the separate detail label.
#import <AppKit/AppKit.h>

@protocol TangentSavedDataSource <NSObject>
- (BOOL)isCurrent;
- (void)cancel;
- (void)unlock:(void (^)(BOOL))reply;
- (void)load:(NSInteger)category reply:(void (^)(NSArray*))reply;
- (void)showLogin:(int)identifier reply:(void (^)(NSString*))reply;
- (void)manage:(NSInteger)category;
@end

@interface TangentSavedCanvas : NSView
@end
@implementation TangentSavedCanvas
- (BOOL)isFlipped { return YES; }
@end

namespace {
NSTextField* SavedLabel(NSView* parent, NSRect frame, CGFloat size,
                        NSFontWeight weight, NSColor* color) {
  NSTextField* text = [NSTextField labelWithString:@""];
  text.frame = frame;
  text.font = [NSFont systemFontOfSize:size weight:weight];
  text.textColor = color;
  text.lineBreakMode = NSLineBreakByTruncatingTail;
  [parent addSubview:text];
  return text;
}

NSImage* SavedSymbol(NSString* symbol, CGFloat size) {
  return [[NSImage imageWithSystemSymbolName:symbol accessibilityDescription:nil]
      imageWithSymbolConfiguration:[NSImageSymbolConfiguration
          configurationWithPointSize:size weight:NSFontWeightMedium]];
}
}  // namespace

@interface TangentSavedDataSheet : NSPanel <NSTableViewDataSource,
                                             NSTableViewDelegate,
                                             NSSearchFieldDelegate>
- (instancetype)initWithSource:(id<TangentSavedDataSource>)source;
- (void)openCategory:(NSInteger)category;
- (void)invalidate;
@end

@implementation TangentSavedDataSheet {
  id<TangentSavedDataSource> _source;
  NSSegmentedControl* _categories;
  NSSearchField* _search;
  NSTableView* _list;
  NSScrollView* _scroll;
  NSButton* _unlock;
  NSButton* _manage;
  NSButton* _action;
  NSTextField* _titleLabel;
  NSTextField* _summary;
  NSTextField* _empty;
  NSTextField* _hint;
  NSTextField* _secret;
  NSImageView* _symbol;
  NSArray* _rows;
  NSArray* _visible;
  NSUInteger _generation;
  BOOL _locked;
  BOOL _pending;
  NSTimer* _lockTimer;
  NSTimer* _hideTimer;
}

- (instancetype)initWithSource:(id<TangentSavedDataSource>)source {
  self = [super initWithContentRect:NSMakeRect(0, 0, 554, 494)
                          styleMask:NSWindowStyleMaskBorderless
                            backing:NSBackingStoreBuffered defer:NO];
  if (!self)
    return nil;
  _source = source;
  self.releasedWhenClosed = NO;
  self.hidesOnDeactivate = NO;
  self.title = @"Passwords & Autofill";
  self.contentView = [[TangentSavedCanvas alloc] initWithFrame:self.contentView.bounds];
  NSView* root = self.contentView;
  _symbol = [[NSImageView alloc] initWithFrame:NSMakeRect(26, 25, 35, 35)];
  _symbol.contentTintColor = NSColor.controlAccentColor;
  [root addSubview:_symbol];
  _titleLabel = SavedLabel(root, NSMakeRect(72, 19, 390, 29), 21,
                           NSFontWeightSemibold, NSColor.labelColor);
  _summary = SavedLabel(root, NSMakeRect(73, 48, 422, 19), 12,
                        NSFontWeightRegular, NSColor.secondaryLabelColor);
  _categories = [NSSegmentedControl segmentedControlWithLabels:
      @[@"Passwords", @"Addresses", @"Payment Methods"]
      trackingMode:NSSegmentSwitchTrackingSelectOne target:self action:@selector(change:)];
  _categories.frame = NSMakeRect(23, 79, 508, 29);
  _categories.segmentDistribution = NSSegmentDistributionFillEqually;
  [root addSubview:_categories];

  _search = [[NSSearchField alloc] initWithFrame:NSMakeRect(26, 120, 502, 26)];
  _search.delegate = self;
  _search.maximumRecents = 0;
  _search.sendsSearchStringImmediately = YES;
  [root addSubview:_search];
  _scroll = [[NSScrollView alloc] initWithFrame:NSMakeRect(26, 157, 502, 222)];
  _scroll.hasVerticalScroller = YES;
  _scroll.wantsLayer = YES;
  _scroll.layer.cornerRadius = 12;
  _scroll.layer.masksToBounds = YES;
  _list = [[NSTableView alloc] initWithFrame:_scroll.bounds];
  NSTableColumn* column = [[NSTableColumn alloc] initWithIdentifier:@"entry"];
  column.width = 495;
  [_list addTableColumn:column];
  _list.headerView = nil;
  _list.rowHeight = 52;
  _list.style = NSTableViewStyleInset;
  _list.dataSource = self;
  _list.delegate = self;
  _list.allowsMultipleSelection = NO;
  _scroll.documentView = _list;
  [root addSubview:_scroll];

  _empty = SavedLabel(root, NSMakeRect(30, 201, 494, 24), 16,
                      NSFontWeightSemibold, NSColor.labelColor);
  _hint = SavedLabel(root, NSMakeRect(27, 231, 500, 21), 13,
                     NSFontWeightRegular, NSColor.secondaryLabelColor);
  _hint.alignment = _empty.alignment = NSTextAlignmentCenter;
  _unlock = [NSButton buttonWithTitle:@"Unlock Passwords" target:self action:@selector(unlock:)];
  _unlock.frame = NSMakeRect(181, 265, 192, 36);
  _unlock.image = SavedSymbol(@"lock.open", 13);
  _unlock.imagePosition = NSImageLeading;
  _unlock.controlSize = NSControlSizeLarge;
  [root addSubview:_unlock];

  _secret = SavedLabel(root, NSMakeRect(28, 392, 336, 24), 13,
                       NSFontWeightMedium, NSColor.labelColor);
  _secret.font = [NSFont monospacedSystemFontOfSize:13 weight:NSFontWeightMedium];
  _secret.selectable = NO;
  _action = [NSButton buttonWithTitle:@"Show Password" target:self action:@selector(reveal:)];
  _action.frame = NSMakeRect(373, 385, 158, 32);
  [root addSubview:_action];
  NSBox* rule = [[NSBox alloc] initWithFrame:NSMakeRect(0, 425, 554, 1)];
  rule.boxType = NSBoxSeparator;
  [root addSubview:rule];
  _manage = [NSButton buttonWithTitle:@"" target:self action:@selector(manage:)];
  _manage.frame = NSMakeRect(22, 442, 223, 32);
  [root addSubview:_manage];
  NSButton* done = [NSButton buttonWithTitle:@"Done" target:self action:@selector(cancelOperation:)];
  done.frame = NSMakeRect(426, 442, 105, 32);
  done.keyEquivalent = @"\e";
  [root addSubview:done];
  NSNotificationCenter* center = NSNotificationCenter.defaultCenter;
  [center addObserver:self selector:@selector(resign:) name:NSApplicationDidResignActiveNotification object:nil];
  [center addObserver:self selector:@selector(resign:) name:NSWindowDidResignKeyNotification object:self];
  for (NSNotificationName event in @[ NSWorkspaceWillSleepNotification,
                                       NSWorkspaceScreensDidSleepNotification,
                                       NSWorkspaceSessionDidResignActiveNotification ]) {
    [NSWorkspace.sharedWorkspace.notificationCenter addObserver:self
        selector:@selector(lock:) name:event object:nil];
  }
  return self;
}

- (BOOL)canBecomeKeyWindow { return YES; }

- (void)conceal {
  [_hideTimer invalidate];
  _hideTimer = nil;
  _secret.stringValue = @"";
  _action.title = @"Show Password";
}

- (void)clear {
  ++_generation;
  [_lockTimer invalidate];
  _lockTimer = nil;
  [self conceal];
  _pending = NO;
  [_source cancel];
  _rows = _visible = @[];
  [_list deselectAll:nil];
  [_list reloadData];
  _search.stringValue = @"";
  _secret.stringValue = @"";
}

- (void)invalidate {
  [self clear];
  _source = nil;
  [NSNotificationCenter.defaultCenter removeObserver:self];
  [NSWorkspace.sharedWorkspace.notificationCenter removeObserver:self];
}

- (void)cancelOperation:(id)sender {
  [self invalidate];
  [self.sheetParent endSheet:self];
}

- (void)resign:(NSNotification*)note {
  [self conceal];
  if (!_pending)
    [self lock:note];
}

- (void)lock:(id)sender {
  if (_source && _categories.selectedSegment == 0)
    [self openCategory:0];
}

- (void)change:(id)sender {
  [self openCategory:_categories.selectedSegment];
}

- (void)openCategory:(NSInteger)category {
  [self clear];
  _categories.selectedSegment = category;
  _locked = category == 0;
  _titleLabel.stringValue = @[@"Saved Passwords", @"Saved Addresses", @"Payment Methods"][category];
  _symbol.image = SavedSymbol(@[@"key.fill", @"person.text.rectangle", @"creditcard"][category], 25);
  _manage.title = @[@"Manage Passwords…", @"Edit Addresses…", @"Edit Payment Methods…"][category];
  _manage.enabled = !_locked;
  _search.placeholderString = @[@"Search sites or usernames", @"Search names or addresses",
                                @"Search cards or bank accounts"][category];
  _search.accessibilityLabel = _search.placeholderString;
  _list.accessibilityLabel = _titleLabel.stringValue;
  _search.hidden = _scroll.hidden = _action.hidden = YES;
  _empty.hidden = _hint.hidden = NO;
  _unlock.hidden = !_locked;
  _unlock.enabled = YES;
  _hint.stringValue = @"";
  _summary.stringValue = @"In the current profile";
  if (_locked) {
    _empty.stringValue = @"Your passwords are locked";
    _hint.stringValue = @"Use Touch ID or your Mac login password to continue.";
    [self makeFirstResponder:_unlock];
  } else {
    [self loadRows];
  }
}

- (void)unlock:(id)sender {
  if (!_locked || _pending || ![_source isCurrent])
    return;
  _pending = YES;
  _unlock.enabled = NO;
  NSUInteger generation = ++_generation;
  __weak TangentSavedDataSheet* weak = self;
  [_source unlock:^(BOOL success) {
    TangentSavedDataSheet* sheet = weak;
    if (!sheet || generation != sheet->_generation)
      return;
    sheet->_pending = NO;
    if (!success || ![sheet->_source isCurrent]) {
      [sheet openCategory:0];
      sheet->_hint.stringValue = @"Couldn’t verify your identity. Your passwords are still locked.";
      return;
    }
    sheet->_locked = NO;
    sheet->_unlock.hidden = YES;
    sheet->_manage.enabled = YES;
    sheet->_lockTimer = [NSTimer scheduledTimerWithTimeInterval:60 target:sheet
        selector:@selector(lock:) userInfo:nil repeats:NO];
    [sheet loadRows];
  }];
}

- (void)loadRows {
  _empty.stringValue = @"Loading…";
  _hint.stringValue = @"";
  NSUInteger generation = ++_generation;
  __weak TangentSavedDataSheet* weak = self;
  [_source load:_categories.selectedSegment reply:^(NSArray* rows) {
    TangentSavedDataSheet* sheet = weak;
    if (!sheet || generation != sheet->_generation || ![sheet->_source isCurrent])
      return;
    if (!rows) {
      sheet->_empty.stringValue = @"Saved data unavailable";
      sheet->_hint.stringValue = @"Reopen the panel after this profile finishes loading.";
      return;
    }
    sheet->_rows = [rows sortedArrayUsingComparator:^NSComparisonResult(NSDictionary* a, NSDictionary* b) {
      return [a[@"title"] localizedStandardCompare:b[@"title"]];
    }];
    sheet->_search.hidden = !rows.count;
    [sheet filter];
    if (rows.count)
      [sheet makeFirstResponder:sheet->_search];
  }];
}

- (void)controlTextDidChange:(NSNotification*)note {
  [self filter];
}

- (void)filter {
  NSString* query = _search.stringValue;
  _visible = [_rows filteredArrayUsingPredicate:[NSPredicate predicateWithBlock:
      ^BOOL(NSDictionary* entry, NSDictionary*) {
        return !query.length || [entry[@"title"] localizedStandardContainsString:query] ||
               [entry[@"detail"] localizedStandardContainsString:query];
      }]];
  [_list deselectAll:nil];
  [_list reloadData];
  _scroll.hidden = !_visible.count;
  _empty.hidden = _hint.hidden = _visible.count > 0;
  _empty.stringValue = query.length ? @"No matches" :
      @[@"No saved passwords", @"No saved addresses", @"No payment methods"][_categories.selectedSegment];
  _hint.stringValue = query.length ? @"Try a different search." :
      @[@"Save a login next time you sign in to a website.",
        @"Choose Edit Addresses to add a place or contact.",
        @"Choose Edit Payment Methods to add a card."][_categories.selectedSegment];
  _summary.stringValue = [NSString stringWithFormat:@"%lu saved in this profile%@",
      (unsigned long)_rows.count, _categories.selectedSegment == 0 ? @"  ·  Locks after one minute" : @""];
  [self selectionChanged];
}

- (NSInteger)numberOfRowsInTableView:(NSTableView*)tableView {
  return _visible.count;
}

- (NSView*)tableView:(NSTableView*)tableView
    viewForTableColumn:(NSTableColumn*)column row:(NSInteger)row {
  NSDictionary* entry = _visible[row];
  NSTableCellView* cell = [[NSTableCellView alloc] initWithFrame:NSMakeRect(0, 0, 454, 52)];
  NSImageView* icon = [[NSImageView alloc] initWithFrame:NSMakeRect(8, 9, 34, 34)];
  icon.image = SavedSymbol(entry[@"symbol"], 17);
  icon.contentTintColor = NSColor.controlAccentColor;
  icon.wantsLayer = YES;
  icon.layer.cornerRadius = 9;
  icon.layer.backgroundColor = [NSColor.controlAccentColor colorWithAlphaComponent:.10].CGColor;
  [cell addSubview:icon];
  cell.textField = SavedLabel(cell, NSMakeRect(53, 26, 393, 19), 13,
                              NSFontWeightSemibold, NSColor.labelColor);
  cell.textField.stringValue = entry[@"title"];
  NSTextField* detail = SavedLabel(cell, NSMakeRect(53, 7, 393, 18), 12,
                                  NSFontWeightRegular, NSColor.secondaryLabelColor);
  detail.stringValue = entry[@"detail"];
  cell.toolTip = entry[@"detail"];
  return cell;
}

- (void)tableViewSelectionDidChange:(NSNotification*)note {
  [self selectionChanged];
}

- (void)selectionChanged {
  [self conceal];
  BOOL selected = _list.selectedRow >= 0 && _list.selectedRow < (NSInteger)_visible.count;
  _action.hidden = _categories.selectedSegment != 0 || !_visible.count || _locked;
  _action.enabled = selected && !_pending;
  if (!_action.hidden)
    _secret.stringValue = selected ? @"••••••••••••" : @"Select a login";
  else if (selected)
    _secret.stringValue = _visible[_list.selectedRow][@"extra"] ?: @"";
}

- (void)reveal:(id)sender {
  if (_hideTimer) {
    [self selectionChanged];
    return;
  }
  NSInteger index = _list.selectedRow;
  if (_locked || _pending || _categories.selectedSegment != 0 ||
      index < 0 || index >= (NSInteger)_visible.count || ![_source isCurrent])
    return;
  NSDictionary* entry = _visible[index];
  if (!entry[@"identifier"])
    return;
  NSUInteger generation = _generation;
  _pending = YES;
  _action.enabled = NO;
  __weak TangentSavedDataSheet* weak = self;
  [_source showLogin:[entry[@"identifier"] intValue] reply:^(NSString* value) {
    TangentSavedDataSheet* sheet = weak;
    if (!sheet || generation != sheet->_generation)
      return;
    sheet->_pending = NO;
    [sheet selectionChanged];
    if (!value || ![sheet->_source isCurrent]) {
      [sheet lock:nil];
      return;
    }
    if (sheet->_list.selectedRow != index || index >= (NSInteger)sheet->_visible.count ||
        sheet->_visible[index] != entry)
      return;
    sheet->_secret.stringValue = value;
    sheet->_action.title = @"Hide Password";
    sheet->_hideTimer = [NSTimer scheduledTimerWithTimeInterval:15 repeats:NO
        block:^(NSTimer*) {
          [weak selectionChanged];
        }];
  }];
}

- (void)manage:(id)sender {
  if (_locked || _pending || ![_source isCurrent])
    return;
  id<TangentSavedDataSource> source = _source;
  NSInteger category = _categories.selectedSegment;
  [self cancelOperation:sender];
  [source manage:category];
}
@end
