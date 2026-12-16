// Copyright 2026 The Tangent Authors
#import "tangent/browser/sync/tangent_account_mac.h"
#import <AppKit/AppKit.h>

namespace tangent::account {
void Start(uint8_t) {}
void Present() {
  NSAlert* alert = [NSAlert new];
  alert.messageText = @"This build has no active account service.";
  if (NSApp.keyWindow)
    [alert beginSheetModalForWindow:NSApp.keyWindow completionHandler:nil];
}
}  // namespace tangent::account
