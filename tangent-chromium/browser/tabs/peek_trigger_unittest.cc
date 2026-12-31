// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tabs/peek_trigger.h"

#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

PeekTriggerEvidence Eligible(std::string destination) {
  PeekTriggerEvidence evidence;
  evidence.favorite_row_url = GURL("https://app.example.com/favorite");
  evidence.source_last_committed_url = GURL("http://docs.example.com/current");
  evidence.destination_url = GURL(destination);
  evidence.disposition = ui::mojom::WindowOpenDisposition::kCurrentTab;
  evidence.source_is_primary_main_frame = true;
  evidence.source_is_exact_displayed_favorite = true;
  evidence.renderer_initiated = true;
  evidence.initiated_by_link_click = true;
  evidence.has_transient_user_activation = true;
  return evidence;
}

TEST(PeekTriggerTest, SiteKeyUsesPrivateRegistriesAndCanonicalHostFallback) {
  EXPECT_EQ(PeekSiteKey(GURL("https://a.example.com:8443/x?q=1#f")),
            "example.com");
  EXPECT_EQ(PeekSiteKey(GURL("http://foo.blogspot.com")), "foo.blogspot.com");
  EXPECT_EQ(PeekSiteKey(GURL("http://LOCALHOST:9000")), "localhost");
  EXPECT_EQ(PeekSiteKey(GURL("https://127.0.0.1/a")), "127.0.0.1");
  EXPECT_FALSE(PeekSiteKey(GURL("file:///tmp/example.com")));
}

TEST(PeekTriggerTest, CrossSiteOpensAndSameSiteInstallsRedirectGuard) {
  EXPECT_EQ(ClassifyPeekTrigger(Eligible("https://other.example.net/path")),
            PeekTriggerDecision::kOpenPeek);
  EXPECT_EQ(ClassifyPeekTrigger(Eligible("https://cdn.example.com/path")),
            PeekTriggerDecision::kNavigateFavoriteWithRedirectGuard);

  PeekTriggerEvidence target_blank = Eligible("https://example.net");
  target_blank.disposition = ui::mojom::WindowOpenDisposition::kNewForegroundTab;
  target_blank.declarative_target_blank = true;
  EXPECT_EQ(ClassifyPeekTrigger(target_blank), PeekTriggerDecision::kOpenPeek);
}

// A Shift+click on a link arrives as a new-window disposition. Like
// target=_blank it asks for a separate context, so it opens a Peek whatever
// the link's site.
TEST(PeekTriggerTest, ShiftClickOpensThePeekLikeAPlainClick) {
  PeekTriggerEvidence shift_click = Eligible("https://other.example.net/path");
  shift_click.disposition = ui::mojom::WindowOpenDisposition::kNewWindow;
  EXPECT_EQ(ClassifyPeekTrigger(shift_click), PeekTriggerDecision::kOpenPeek);

  shift_click.destination_url = GURL("https://cdn.example.com/path");
  EXPECT_EQ(ClassifyPeekTrigger(shift_click), PeekTriggerDecision::kOpenPeek);

  // Every other eligibility rule still applies to a Shift+click.
  PeekTriggerEvidence from_a_tab = Eligible("https://other.example.net/path");
  from_a_tab.disposition = ui::mojom::WindowOpenDisposition::kNewWindow;
  from_a_tab.source_is_exact_displayed_favorite = false;
  EXPECT_EQ(ClassifyPeekTrigger(from_a_tab),
            PeekTriggerDecision::kPreserveNormalNavigation);

  PeekTriggerEvidence context_menu = Eligible("https://other.example.net/path");
  context_menu.disposition = ui::mojom::WindowOpenDisposition::kNewWindow;
  context_menu.from_context_menu = true;
  EXPECT_EQ(ClassifyPeekTrigger(context_menu),
            PeekTriggerDecision::kPreserveNormalNavigation);
}

TEST(PeekTriggerTest, ForegroundBlankLinksPreviewAcrossAndWithinSites) {
  for (const char *destination : {"https://mail.google.com/another",
                                  "https://accounts.google.com/AccountChooser",
                                  "https://www.google.com/url?q=example",
                                  "https://example.org/article"}) {
    auto link = Eligible(destination);
    link.favorite_row_url = GURL("https://mail.google.com/");
    link.source_last_committed_url = GURL("https://mail.google.com/inbox");
    link.declarative_target_blank = true;
    link.disposition = ui::mojom::WindowOpenDisposition::kNewForegroundTab;
    EXPECT_EQ(ClassifyPeekTrigger(link), PeekTriggerDecision::kOpenPeek);
    link.disposition = ui::mojom::WindowOpenDisposition::kNewBackgroundTab;
    EXPECT_EQ(ClassifyPeekTrigger(link),
              PeekTriggerDecision::kPreserveNormalNavigation);
  }
  auto link = Eligible("https://site.test/article");
  link.source_last_committed_url = GURL("https://site.test/after-login");
  link.disposition = ui::mojom::WindowOpenDisposition::kNewForegroundTab;
  link.declarative_target_blank = true;
  EXPECT_EQ(ClassifyPeekTrigger(link), PeekTriggerDecision::kOpenPeek);
  link.script_created_popup = true;
  EXPECT_EQ(ClassifyPeekTrigger(link),
            PeekTriggerDecision::kPreserveNormalNavigation);
}

TEST(PeekTriggerTest, FullNonTriggerMatrixPreservesChromiumNavigation) {
  const auto expect_normal = [](PeekTriggerEvidence evidence) {
    EXPECT_EQ(ClassifyPeekTrigger(evidence),
              PeekTriggerDecision::kPreserveNormalNavigation);
  };

  PeekTriggerEvidence evidence = Eligible("https://example.net");
  evidence.source_is_primary_main_frame = false;
  expect_normal(evidence);
  evidence = Eligible("https://example.net");
  evidence.source_is_exact_displayed_favorite = false;
  expect_normal(evidence);
  evidence = Eligible("https://example.net");
  evidence.anchor_has_live_peek = true;
  expect_normal(evidence);
  evidence = Eligible("https://example.net");
  evidence.renderer_initiated = false;
  expect_normal(evidence);
  evidence = Eligible("https://example.net");
  evidence.initiated_by_link_click = false;
  expect_normal(evidence);
  evidence = Eligible("https://example.net");
  evidence.has_transient_user_activation = false;
  expect_normal(evidence);
  evidence = Eligible("https://example.net");
  evidence.from_context_menu = true;
  expect_normal(evidence);
  evidence = Eligible("https://example.net");
  evidence.is_form_submission = true;
  expect_normal(evidence);
  evidence = Eligible("https://example.net");
  evidence.script_created_popup = true;
  expect_normal(evidence);
  evidence = Eligible("https://example.net");
  evidence.has_input_modifiers = true;
  expect_normal(evidence);
  evidence = Eligible("https://example.net");
  evidence.disposition = ui::mojom::WindowOpenDisposition::kNewBackgroundTab;
  expect_normal(evidence);
  evidence = Eligible("data:text/plain,nope");
  expect_normal(evidence);
  evidence = Eligible("https://example.net");
  evidence.source_last_committed_url = GURL("https://example.org/drifted");
  expect_normal(evidence);
}

TEST(PeekTriggerTest, ResponseClassificationRejectsOnlyDownloadAndNoContent) {
  EXPECT_EQ(ClassifyPeekResponse(true, 200),
            PeekResponseDecision::kRetireOpeningForDownload);
  EXPECT_EQ(ClassifyPeekResponse(false, 204),
            PeekResponseDecision::kRetireOpeningForNoContent);
  EXPECT_EQ(ClassifyPeekResponse(false, 205),
            PeekResponseDecision::kRetireOpeningForNoContent);
  EXPECT_EQ(ClassifyPeekResponse(false, std::nullopt),
            PeekResponseDecision::kCommitLive);
  EXPECT_EQ(ClassifyPeekResponse(false, 500),
            PeekResponseDecision::kCommitLive);
}

} // namespace
} // namespace tangent
