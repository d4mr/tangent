// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TABS_TAB_TARGETS_H_
#define TANGENT_BROWSER_TABS_TAB_TARGETS_H_

#include "base/memory/raw_ptr.h"

class BrowserWindowInterface;
namespace content {
class WebContents;
}
namespace tabs {
class TabInterface;
}

namespace tangent {

// Task-scoped capabilities. A physical owner can supply a model, never a
// presentation target. A hidden page has no attached presentation target.
class PhysicalTabOwner {
 public:
  static PhysicalTabOwner ForTab(tabs::TabInterface& tab);
  BrowserWindowInterface* window() const { return window_; }

 private:
  explicit PhysicalTabOwner(BrowserWindowInterface* window) : window_(window) {}
  raw_ptr<BrowserWindowInterface> window_;
};

class PresentationTarget {
 public:
  static PresentationTarget ForPage(content::WebContents* page);
  BrowserWindowInterface* window() const { return window_; }

 private:
  explicit PresentationTarget(BrowserWindowInterface* window) : window_(window) {}
  raw_ptr<BrowserWindowInterface> window_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_TABS_TAB_TARGETS_H_
