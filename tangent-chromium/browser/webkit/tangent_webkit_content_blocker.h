// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_WEBKIT_TANGENT_WEBKIT_CONTENT_BLOCKER_H_
#define TANGENT_BROWSER_WEBKIT_TANGENT_WEBKIT_CONTENT_BLOCKER_H_

#ifdef __OBJC__
@class NSObject;
#endif

namespace tangent::webkit {

#ifdef __OBJC__
// Attaches or removes Tangent's lightweight WKContentRuleList on the supplied
// WKUserContentController instance. Compiles and caches the rule list once per
// process via WKContentRuleListStore.
void ApplyWebKitContentBlocker(id user_content_controller, bool enabled);
#endif

}  // namespace tangent::webkit

#endif  // TANGENT_BROWSER_WEBKIT_TANGENT_WEBKIT_CONTENT_BLOCKER_H_
