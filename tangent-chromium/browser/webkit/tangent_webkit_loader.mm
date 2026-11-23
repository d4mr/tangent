// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/webkit/tangent_webkit_loader.h"

#import <Foundation/Foundation.h>
#include <dlfcn.h>

#include "base/command_line.h"
#include "base/logging.h"
#include "base/mac/mac_util.h"
#include "content/public/common/content_switches.h"

namespace tangent::webkit {

namespace {

constexpr char kWebKitPath[] =
    "/System/Library/Frameworks/WebKit.framework/WebKit";

bool LoadOnce() {
  if (base::CommandLine::ForCurrentProcess()->HasSwitch(
          switches::kProcessType)) {
    LOG(ERROR) << "tangent: WebKit refused outside the browser process";
    return false;
  }
  if (base::mac::MacOSMajorVersion() < 14) {
    LOG(ERROR) << "tangent: WebKit tabs need macOS 14";
    return false;
  }
  if (!dlopen(kWebKitPath, RTLD_LAZY | RTLD_LOCAL)) {
    LOG(ERROR) << "tangent: could not load WebKit: " << dlerror();
    return false;
  }
  Class store = NSClassFromString(@"WKWebsiteDataStore");
  if (!NSClassFromString(@"WKWebView") ||
      !NSClassFromString(@"WKWebViewConfiguration") ||
      !NSClassFromString(@"WKUserScript") ||
      !NSClassFromString(@"WKContentWorld") ||
      ![store respondsToSelector:NSSelectorFromString(
                                     @"dataStoreForIdentifier:")] ||
      ![store respondsToSelector:NSSelectorFromString(
                                     @"removeDataStoreForIdentifier:"
                                     @"completionHandler:")]) {
    LOG(ERROR) << "tangent: this WebKit lacks the tab surface's classes";
    return false;
  }
  return true;
}

}  // namespace

bool EnsureWebKitLoaded() {
  static const bool loaded = LoadOnce();
  return loaded;
}

}  // namespace tangent::webkit
