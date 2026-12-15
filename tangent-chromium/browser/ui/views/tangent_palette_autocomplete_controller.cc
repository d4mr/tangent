// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_palette_autocomplete_controller.h"

#include <utility>
#include <vector>

#include "base/strings/utf_string_conversions.h"
#include "chrome/browser/autocomplete/chrome_autocomplete_provider_client.h"
#include "chrome/browser/autocomplete/chrome_autocomplete_scheme_classifier.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "components/omnibox/browser/autocomplete_provider.h"
#include "components/omnibox/browser/autocomplete_controller_config.h"
#include "components/omnibox/browser/autocomplete_enums.h"
#include "components/omnibox/browser/autocomplete_input.h"
#include "components/omnibox/browser/autocomplete_match.h"
#include "components/omnibox/browser/autocomplete_match_type.h"
#include "components/omnibox/browser/autocomplete_result.h"
#include "components/url_formatter/url_fixer.h"
#include "components/search_engines/template_url.h"
#include "components/search_engines/template_url_service.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "url/gurl.h"

#include "tangent/browser/ui/views/tangent_browser_view_mac.h"

namespace tangent {
namespace {

// The palette has only one network source. Chromium's SearchProvider keeps
// its private-input filters, debounce, profile consent and incognito checks.
// Don't warm pages or fetch third-party artwork for unsubmitted text.
class PaletteClient final : public ChromeAutocompleteProviderClient {
 public:
  using ChromeAutocompleteProviderClient::ChromeAutocompleteProviderClient;
  bool SearchSuggestEnabled() const override {
    const auto* service = GetTemplateURLService();
    const auto* engine = service ? service->GetDefaultSearchProvider() : nullptr;
    return ChromeAutocompleteProviderClient::SearchSuggestEnabled() &&
           !IsOffTheRecord() && engine &&
           engine->GenerateSuggestionURL(service->search_terms_data())
               .SchemeIs("https");
  }
  void PrefetchImage(const GURL&) override {}
  void StartServiceWorker(const GURL&) override {}
};

using Provider = AutocompleteProvider::Type;
constexpr int kPaletteProviders = static_cast<int>(
    Provider::kBookmark | Provider::kBuiltin | Provider::kHistoryQuick |
    Provider::kHistoryUrl | Provider::kSearch | Provider::kShortcuts |
    Provider::kHistoryFuzzy | Provider::kOpenTab | Provider::kCalculator);

}  // namespace

TangentPaletteAutocompleteController::TangentPaletteAutocompleteController(
    TangentBrowserView* view)
    : view_(view) {}

TangentPaletteAutocompleteController::~TangentPaletteAutocompleteController() =
    default;

void TangentPaletteAutocompleteController::RebindProfile(Profile* profile) {
  const std::string profile_key =
      profile ? profile->GetBaseName().AsUTF8Unsafe() : std::string();
  if (profile_key_ == profile_key) {
    return;
  }
  controller_observation_.Reset();
  controller_.reset();
  profile_key_ = profile_key;
  if (view_->gpui_handle()) {
    SetPaletteSuggestionsGpuiMac(view_->gpui_handle(), {}, query_generation_);
  }
}

void TangentPaletteAutocompleteController::HandlePaletteQuery(
    const std::string& input,
    uint64_t generation) {
  query_generation_ = generation;
  Profile* profile = view_->DisplayedProfile();
  if (!profile) {
    return;
  }
  RebindProfile(profile);
  // Empty input: no query to run. Tangent's palette shows its own open-tab
  // matches while empty, so just stop + clear any prior suggestions.
  if (input.empty()) {
    StopPaletteAutocomplete();
    return;
  }

  // Lazily build the omnibox stack for this window's profile (same
  // construction the profile-keyed AutocompleteClassifier uses). Owned +
  // observed: OnResultChanged pushes results as they land.
  if (!controller_) {
    controller_ = std::make_unique<AutocompleteController>(
        std::make_unique<PaletteClient>(profile),
        AutocompleteControllerConfig{.provider_types = kPaletteProviders});
    controller_observation_.Observe(controller_.get());
  }

  AutocompleteInput autocomplete_input(
      base::UTF8ToUTF16(input), metrics::OmniboxEventProto::OTHER,
      ChromeAutocompleteSchemeClassifier(profile));
  // The palette is a fresh surface, not inline-editing a URL field: never
  // inline-autocomplete the typed text.
  autocomplete_input.set_prevent_inline_autocomplete(true);
  autocomplete_input.set_focus_type(
      metrics::OmniboxFocusType::INTERACTION_DEFAULT);
  // A keyword prefix must not silently switch the suggestion recipient.
  // Leave the current page URL and title unset.
  autocomplete_input.set_allow_exact_keyword_match(false);
  // Start() calls OnResultChanged synchronously at least once (history/URL/
  // what-you-typed), then again as async search suggestions arrive.
  controller_->Start(autocomplete_input);
}

void TangentPaletteAutocompleteController::OnResultChanged(
    AutocompleteController* controller,
    bool default_match_changed) {
  Profile* profile = view_->DisplayedProfile();
  if (!profile || profile->GetBaseName().AsUTF8Unsafe() != profile_key_ ||
      !view_->gpui_handle() || !controller_) {
    return;
  }
  std::vector<GpuiPaletteSuggestion> suggestions;
  for (const AutocompleteMatch& match : controller_->result()) {
    if (suggestions.size() >= 6) {
      break;
    }
    if (!match.destination_url.is_valid()) {
      continue;
    }
    GpuiPaletteSuggestion suggestion;
    uint8_t kind;
    switch (match.type) {
      case AutocompleteMatch::Type::kHistoryUrl:
      case AutocompleteMatch::Type::kHistoryTitle:
      case AutocompleteMatch::Type::kHistoryBody:
      case AutocompleteMatch::Type::kHistoryKeyword:
      case AutocompleteMatch::Type::kHistoryCluster:
      case AutocompleteMatch::Type::kHistoryEmbeddings:
        kind = 2;  // history
        break;
      default:
        kind = AutocompleteMatch::IsSearchType(match.type) ? 1 : 0;
        break;
    }
    suggestion.kind = kind;
    // Title: search rows show the query text (contents); url/history rows show
    // the page title (description) when present, else the URL text (contents).
    const std::u16string& title = (kind != 1 && !match.description.empty())
                                      ? match.description
                                      : match.contents;
    suggestion.title = base::UTF16ToUTF8(title);
    suggestion.url = match.destination_url.spec();
    suggestions.push_back(std::move(suggestion));
  }
  SetPaletteSuggestionsGpuiMac(view_->gpui_handle(), suggestions,
                               query_generation_);
}

void TangentPaletteAutocompleteController::HandlePaletteSuggestionChosen(
    const std::string& target,
    const std::string& url) {
  GURL destination(url);
  if (!destination.is_valid()) {
    destination = url_formatter::FixupURL(url, std::string());
  }
  if (!destination.is_valid()) {
    return;
  }
  StopPaletteAutocomplete();
  // Transplant-aware open (new tab vs current) lives on the view, shared with
  // the navigate flow.
  view_->OpenGpuiUrl(target, destination);
}

void TangentPaletteAutocompleteController::StopPaletteAutocomplete() {
  if (controller_) {
    // kClobbered: stop all providers AND clear results (the palette is gone).
    controller_->Stop(AutocompleteStopReason::kClobbered);
  }
  if (view_->gpui_handle()) {
    SetPaletteSuggestionsGpuiMac(view_->gpui_handle(), {}, query_generation_);
  }
}

}  // namespace tangent
