// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/safe_browsing/tangent_warning_page.h"

#include <string_view>

#include "base/strings/escape.h"
#include "base/strings/strcat.h"

namespace tangent::safe_browsing {

namespace {

// Every sentence says "may" or "is suspected": a list can be wrong.
struct Words {
  std::u16string_view heading;
  std::u16string_view heading_in_frame;
  // Follows the listed site's name.
  std::u16string_view claim;
  std::u16string_view learn_more;
  std::u16string_view explanation;
};

Words WordsFor(WarningKind kind) {
  switch (kind) {
    case WarningKind::kDeceptive:
      return {u"This site may be deceptive",
              u"This page may contain something deceptive",
              u"is suspected of tricking people into installing harmful "
              u"software or giving away personal details, such as passwords, "
              u"phone numbers or card numbers.",
              u"Learn more about deceptive sites",
              u"Deceptive sites often copy the look of a site you know. Check "
              u"the address letter by letter before you type anything."};
    case WarningKind::kMalware:
      return {u"This site may harm your Mac",
              u"This page may contain something harmful",
              u"may contain malicious code that could be downloaded to your "
              u"Mac without your consent.",
              u"Learn more about malware",
              u"A site you normally trust can be listed too, if someone has "
              u"tampered with it. It’s usually safe again once its owner has "
              u"cleaned it up."};
    case WarningKind::kUnwantedSoftware:
      return {u"This site may offer harmful programs",
              u"This page may offer harmful programs",
              u"is suspected of tricking people into installing programs that "
              u"get in the way of browsing, for example by changing your home "
              u"page or showing extra ads.",
              u"Learn more about unwanted software",
              u"Such programs are often bundled with something you do want, "
              u"and can be hard to remove."};
  }
}

std::u16string Bold(const std::u16string& words) {
  return base::StrCat({u"<b>", base::EscapeForHTML(words), u"</b>"});
}

}  // namespace

ListSource GoogleSafeBrowsing() {
  return {u"Advisory provided by Google",
          GURL("https://developers.google.com/safe-browsing/v4/advisory")};
}

GURL LearnMoreUrl(WarningKind kind) {
  switch (kind) {
    case WarningKind::kDeceptive:
      return GURL(
          "https://developers.google.com/search/docs/monitor-debug/security/"
          "social-engineering");
    case WarningKind::kMalware:
    case WarningKind::kUnwantedSoftware:
      return GURL(
          "https://developers.google.com/search/docs/monitor-debug/security/"
          "malware");
  }
}

base::DictValue WarningStrings(const WarningFacts& facts) {
  const Words words = WordsFor(facts.kind);
  const std::u16string listed = Bold(facts.listed_host);
  base::DictValue strings;
  strings.Set("tabTitle", words.heading);
  strings.Set("heading",
              facts.page_host ? words.heading_in_frame : words.heading);
  strings.Set("message",
              facts.page_host
                  ? base::StrCat({Bold(*facts.page_host),
                                  u" shows content from ", listed, u", which ",
                                  words.claim})
                  : base::StrCat({listed, u" ", words.claim}));
  strings.Set("learnMore", words.learn_more);
  strings.Set("primaryButton",
              facts.can_go_back ? u"Go back" : u"Leave this page");
  strings.Set("detailsButton", u"Details");
  strings.Set("explanation", words.explanation);
  strings.Set("proceedBefore",
              facts.page_host ? u"If you’re sure this page is safe, you can"
                              : u"If you’re sure this site is safe, you can");
  strings.Set("proceedLink", u"open it anyway");
  // Remembered per tab and site, until the tab closes or sleeps
  // (AllowlistUrlSet in base_ui_manager.cc).
  strings.Set("proceedAfter",
              u". For now, this tab won’t warn you about it again.");
  strings.Set("proceedHidden", facts.can_proceed ? "" : "hidden");
  strings.Set("credit", facts.source ? facts.source->credit : u"");
  strings.Set("creditHidden", facts.source ? "" : "hidden");
  strings.Set("caution",
              u"This warning may be mistaken: some safe sites are listed in "
              u"error, and some risky sites aren’t listed.");
  return strings;
}

}  // namespace tangent::safe_browsing
