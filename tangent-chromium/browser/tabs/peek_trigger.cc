// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tabs/peek_trigger.h"

#include "base/strings/string_util.h"
#include "net/base/registry_controlled_domains/registry_controlled_domain.h"

namespace tangent {

std::optional<std::string> PeekSiteKey(const GURL &url) {
  if (!url.is_valid() || !url.SchemeIsHTTPOrHTTPS() || url.host().empty()) {
    return std::nullopt;
  }
  std::string key = net::registry_controlled_domains::GetDomainAndRegistry(
      url, net::registry_controlled_domains::INCLUDE_PRIVATE_REGISTRIES);
  if (key.empty()) {
    key = url.host();
  }
  return base::ToLowerASCII(key);
}

PeekTriggerDecision ClassifyPeekTrigger(const PeekTriggerEvidence &evidence) {
  // A Shift+click on a link arrives as a new-window disposition; it asks
  // for the same Peek a plain click does. Only a link asking for a separate
  // context (`target=_blank`) previews links that stay on the same site.
  const bool supported_disposition =
      evidence.disposition == ui::mojom::WindowOpenDisposition::kCurrentTab ||
      evidence.disposition == ui::mojom::WindowOpenDisposition::kNewWindow ||
      (evidence.disposition == ui::mojom::WindowOpenDisposition::kNewForegroundTab &&
       evidence.declarative_target_blank && !evidence.script_created_popup);
  if (!evidence.source_is_primary_main_frame ||
      !evidence.source_is_exact_displayed_favorite ||
      evidence.anchor_has_live_peek || !evidence.renderer_initiated ||
      !evidence.initiated_by_link_click ||
      !evidence.has_transient_user_activation || evidence.from_context_menu ||
      evidence.is_form_submission || evidence.script_created_popup ||
      evidence.has_input_modifiers || !supported_disposition) {
    return PeekTriggerDecision::kPreserveNormalNavigation;
  }

  const std::optional<std::string> row_site =
      PeekSiteKey(evidence.favorite_row_url);
  const std::optional<std::string> source_site =
      PeekSiteKey(evidence.source_last_committed_url);
  const std::optional<std::string> destination_site =
      PeekSiteKey(evidence.destination_url);
  if (!row_site || !source_site || !destination_site) {
    return PeekTriggerDecision::kPreserveNormalNavigation;
  }
  // A hyperlink asking for a separate context -- target=_blank, or a
  // Shift+click, which Chromium delivers as a new window -- already expresses
  // the boundary. Keep even same-host links and redirect wrappers in Peek.
  // Only in-place navigation depends on the favorite's original site.
  if (evidence.disposition == ui::mojom::WindowOpenDisposition::kNewForegroundTab ||
      evidence.disposition == ui::mojom::WindowOpenDisposition::kNewWindow) {
    return PeekTriggerDecision::kOpenPeek;
  }
  if (*row_site != *source_site) {
    return PeekTriggerDecision::kPreserveNormalNavigation;
  }
  return *destination_site == *row_site
             ? PeekTriggerDecision::kNavigateFavoriteWithRedirectGuard
             : PeekTriggerDecision::kOpenPeek;
}

PeekResponseDecision ClassifyPeekResponse(bool is_download,
                                          std::optional<int> response_code) {
  if (is_download) {
    return PeekResponseDecision::kRetireOpeningForDownload;
  }
  if (response_code == 204 || response_code == 205) {
    return PeekResponseDecision::kRetireOpeningForNoContent;
  }
  return PeekResponseDecision::kCommitLive;
}

} // namespace tangent
