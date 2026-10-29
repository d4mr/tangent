// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/sheet_test_util.h"

#import <AppKit/AppKit.h>

#include "base/strings/sys_string_conversions.h"

namespace tangent::sheet_test {

namespace {

NSWindow* AttachedSheet() {
  for (NSWindow* window in NSApp.windows) {
    if (window.attachedSheet) {
      return window.attachedSheet;
    }
  }
  return nil;
}

// Every view of `kind` under `view`, depth first.
void Collect(NSView* view, Class kind, NSMutableArray* found) {
  if ([view isKindOfClass:kind]) {
    [found addObject:view];
  }
  for (NSView* child in view.subviews) {
    Collect(child, kind, found);
  }
}

}  // namespace

std::optional<std::string> SheetText() {
  NSWindow* sheet = AttachedSheet();
  if (!sheet) {
    return std::nullopt;
  }
  NSMutableArray* fields = [NSMutableArray array];
  Collect(sheet.contentView, [NSTextField class], fields);
  std::string text;
  for (NSTextField* field in fields) {
    if (field.editable || field.stringValue.length == 0) {
      continue;
    }
    text += base::SysNSStringToUTF8(field.stringValue) + "\n";
  }
  return text;
}

bool PressSheetButton(std::string_view title) {
  NSWindow* sheet = AttachedSheet();
  if (!sheet) {
    return false;
  }
  NSMutableArray* buttons = [NSMutableArray array];
  Collect(sheet.contentView, [NSButton class], buttons);
  NSString* wanted = base::SysUTF8ToNSString(std::string(title));
  for (NSButton* button in buttons) {
    if ([button.title isEqualToString:wanted]) {
      [button performClick:nil];
      return true;
    }
  }
  return false;
}

bool HasSheet(gfx::NativeWindow window) {
  return window.GetNativeNSWindow().attachedSheet != nil;
}

}  // namespace tangent::sheet_test
