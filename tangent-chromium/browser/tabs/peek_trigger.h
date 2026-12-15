// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TABS_PEEK_TRIGGER_H_
#define TANGENT_BROWSER_TABS_PEEK_TRIGGER_H_

#include <optional>
#include <string>

#include "ui/base/window_open_disposition.h"
#include "url/gurl.h"

namespace tangent {

std::optional<std::string> PeekSiteKey(const GURL &url);

enum class PeekTriggerDecision {
  kPreserveNormalNavigation,
  kNavigateFavoriteWithRedirectGuard,
  kOpenPeek,
};

// Immutable evidence captured at Chromium's navigation gateway. No field is
// later resolved from an active Browser/profile/space.
struct PeekTriggerEvidence {
  GURL favorite_row_url;
  GURL source_last_committed_url;
  GURL destination_url;
  WindowOpenDisposition disposition = ui::mojom::WindowOpenDisposition::kUnknown;
  bool source_is_primary_main_frame = false;
  bool source_is_exact_displayed_favorite = false;
  bool anchor_has_live_peek = false;
  bool renderer_initiated = false;
  bool initiated_by_link_click = false;
  bool has_transient_user_activation = false;
  bool from_context_menu = false;
  bool is_form_submission = false;
  bool declarative_target_blank = false;
  bool script_created_popup = false;
  bool has_input_modifiers = false;
};

PeekTriggerDecision ClassifyPeekTrigger(const PeekTriggerEvidence &evidence);

enum class PeekResponseDecision {
  kCommitLive,
  kRetireOpeningForDownload,
  kRetireOpeningForNoContent,
};

PeekResponseDecision ClassifyPeekResponse(bool is_download,
                                          std::optional<int> response_code);

} // namespace tangent

#endif // TANGENT_BROWSER_TABS_PEEK_TRIGGER_H_
