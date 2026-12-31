// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tabs/split_link_routing.h"

#include <memory>

#include "base/time/time.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/navigation_throttle.h"
#include "content/public/browser/navigation_throttle_registry.h"
#include "content/public/browser/page_navigator.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_user_data.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "third_party/blink/public/common/input/web_input_event.h"
#include "third_party/blink/public/common/input/web_mouse_event.h"
#include "ui/base/window_open_disposition.h"

namespace tangent {

namespace {

// How long an Option+Shift mouse-down stands for the click it began: the
// link's new-window open follows the mouse-up at once, so this only has to
// outlast one renderer round trip.
constexpr base::TimeDelta kClickWindow = base::Seconds(3);

// A pane's link facts: the last mouse-down's Option+Shift, and the
// "Open Links in Other Pane" toggle.
class SplitLinkFacts : public content::WebContentsUserData<SplitLinkFacts> {
 public:
  ~SplitLinkFacts() override = default;

  std::optional<base::TimeTicks> option_shift_down;
  std::optional<base::TimeTicks> shift_down;
  bool links_in_other_pane = false;

 private:
  friend class content::WebContentsUserData<SplitLinkFacts>;
  explicit SplitLinkFacts(content::WebContents* contents)
      : content::WebContentsUserData<SplitLinkFacts>(*contents) {}
  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

WEB_CONTENTS_USER_DATA_KEY_IMPL(SplitLinkFacts);

// Takes a recorded modified click: true at most once per click, and only
// while the open it began can still be on its way.
bool TakeRecordedClick(std::optional<base::TimeTicks>* recorded) {
  if (!recorded || !*recorded) {
    return false;
  }
  const bool fresh = base::TimeTicks::Now() - **recorded <= kClickWindow;
  recorded->reset();
  return fresh;
}

bool TakeOptionShiftClick(content::WebContents* contents) {
  SplitLinkFacts* facts =
      contents ? SplitLinkFacts::FromWebContents(contents) : nullptr;
  return facts && TakeRecordedClick(&facts->option_shift_down);
}

bool IsSplitPane(content::WebContents* contents) {
  tabs::TabInterface* tab =
      contents ? tabs::TabInterface::MaybeGetFromContents(contents) : nullptr;
  return tab && tab->IsSplit();
}

class SplitLinkThrottle final : public content::NavigationThrottle {
 public:
  explicit SplitLinkThrottle(content::NavigationThrottleRegistry& registry)
      : content::NavigationThrottle(registry) {}

  ThrottleCheckResult WillStartRequest() override {
    content::NavigationHandle* handle = navigation_handle();
    content::WebContents* contents = handle->GetWebContents();
    if (!handle->IsInPrimaryMainFrame() || !handle->IsRendererInitiated() ||
        !handle->WasInitiatedByLinkClick() ||
        !handle->StartedWithTransientActivation() ||
        handle->IsFormSubmission() || !OpensLinksInOtherPane(contents) ||
        !IsSplitPane(contents)) {
      return PROCEED;
    }
    return TangentBrowserView::OpenLinkInSplitFrom(contents, handle->GetURL())
               ? CANCEL_AND_IGNORE
               : PROCEED;
  }

  const char* GetNameForLogging() override {
    return "TangentSplitLinkThrottle";
  }
};

}  // namespace

void RecordSplitLinkClick(content::WebContents* contents,
                          const blink::WebInputEvent& event) {
  if (!contents ||
      event.GetType() != blink::WebInputEvent::Type::kMouseDown) {
    return;
  }
  const int modifiers = event.GetModifiers();
  const bool shift = modifiers & blink::WebInputEvent::kShiftKey;
  const bool plain_modifiers =
      !(modifiers & blink::WebInputEvent::kMetaKey) &&
      !(modifiers & blink::WebInputEvent::kControlKey);
  const bool option_shift =
      shift && plain_modifiers && (modifiers & blink::WebInputEvent::kAltKey);
  const bool shift_only =
      shift && plain_modifiers && !(modifiers & blink::WebInputEvent::kAltKey);
  SplitLinkFacts* facts = SplitLinkFacts::FromWebContents(contents);
  if (!option_shift && !shift_only) {
    if (facts) {
      facts->option_shift_down.reset();
      facts->shift_down.reset();
    }
    return;
  }
  SplitLinkFacts::CreateForWebContents(contents);
  SplitLinkFacts* recorded = SplitLinkFacts::FromWebContents(contents);
  const base::TimeTicks now = base::TimeTicks::Now();
  recorded->option_shift_down =
      option_shift ? std::make_optional(now) : std::nullopt;
  recorded->shift_down = shift_only ? std::make_optional(now) : std::nullopt;
}

bool TakeShiftClick(content::WebContents* contents) {
  SplitLinkFacts* facts =
      contents ? SplitLinkFacts::FromWebContents(contents) : nullptr;
  return facts && TakeRecordedClick(&facts->shift_down);
}

bool MaybeOpenLinkInSplit(content::WebContents* source,
                          const content::OpenURLParams& params) {
  if (!source || !params.url.is_valid()) {
    return false;
  }
  const bool links_in_other =
      OpensLinksInOtherPane(source) && IsSplitPane(source) &&
      (params.disposition == ui::mojom::WindowOpenDisposition::kNewForegroundTab ||
       params.disposition == ui::mojom::WindowOpenDisposition::kNewBackgroundTab);
  const bool split_open =
      links_in_other ||
      params.disposition == ui::mojom::WindowOpenDisposition::kNewSplitView ||
      (params.disposition == ui::mojom::WindowOpenDisposition::kNewWindow &&
       TakeOptionShiftClick(source));
  return split_open &&
         TangentBrowserView::OpenLinkInSplitFrom(source, params.url);
}

bool MaybeOpenContextMenuLinkInSplit(content::WebContents* source,
                                     const GURL& url) {
  return source && url.is_valid() &&
         TangentBrowserView::OpenLinkInSplitFrom(source, url);
}

void SetOpensLinksInOtherPane(content::WebContents* pane, bool on) {
  if (!pane) {
    return;
  }
  SplitLinkFacts::CreateForWebContents(pane);
  SplitLinkFacts::FromWebContents(pane)->links_in_other_pane = on;
}

bool OpensLinksInOtherPane(content::WebContents* pane) {
  const SplitLinkFacts* facts =
      pane ? SplitLinkFacts::FromWebContents(pane) : nullptr;
  return facts && facts->links_in_other_pane;
}

void MaybeAddSplitLinkThrottle(content::NavigationThrottleRegistry& registry) {
  registry.AddThrottle(std::make_unique<SplitLinkThrottle>(registry));
}

}  // namespace tangent
