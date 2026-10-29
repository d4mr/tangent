// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_PALETTE_AUTOCOMPLETE_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_PALETTE_AUTOCOMPLETE_CONTROLLER_H_

#include <memory>
#include <string>

#include "base/memory/raw_ptr.h"
#include "base/scoped_observation.h"
#include "components/omnibox/browser/autocomplete_controller.h"

class Profile;

namespace tangent {

class TangentBrowserView;

// Command-palette omnibox autocomplete for one Tangent window, split off
// TangentBrowserView (the ReadingListBridge shape: owned unique_ptr, raw_ptr
// back-reference). GPUI emits `palette_query` on each keystroke;
// HandlePaletteQuery runs an AutocompleteController (lazily created for the
// window's profile) and, via OnResultChanged, pushes suggestion rows back
// through the FFI. `palette_suggestion_chosen` navigates to a picked row's
// exact URL. StopPaletteAutocomplete stops the controller and clears the pushed
// suggestions when the palette closes.
class TangentPaletteAutocompleteController
    : public AutocompleteController::Observer {
 public:
  explicit TangentPaletteAutocompleteController(TangentBrowserView* view);
  TangentPaletteAutocompleteController(
      const TangentPaletteAutocompleteController&) = delete;
  TangentPaletteAutocompleteController& operator=(
      const TangentPaletteAutocompleteController&) = delete;
  ~TangentPaletteAutocompleteController() override;

  // `generation` names the query; every push answering it echoes it.
  void HandlePaletteQuery(const std::string& input, uint64_t generation);
  void HandlePaletteSuggestionChosen(const std::string& target,
                                     const std::string& url);
  void StopPaletteAutocomplete();
  void RebindProfile(Profile* profile);

  // AutocompleteController::Observer: fires synchronously during Start()
  // (history/URL/what-you-typed matches) and again as async search
  // suggestions arrive; each fire re-pushes the current top matches to GPUI.
  void OnResultChanged(AutocompleteController* controller,
                       bool default_match_changed) override;

 private:
  // Marshal the controller's current top matches (<=6) to GPUI.
  void PushPaletteSuggestions();

  raw_ptr<TangentBrowserView> view_;

  // The displayed profile that constructed `controller_`. A viewport may switch
  // profiles without being recreated; profile-scoped autocomplete state must be
  // rebuilt at that boundary.
  std::string profile_key_;

  // The generation of the palette_query being answered.
  uint64_t query_generation_ = 0;

  // Omnibox autocomplete stack backing the command palette (lazily created on
  // the first `palette_query`; observation teardown is scoped and precedes
  // controller destruction by member order.
  // Stop()ed when the palette closes; destroyed with this controller.
  std::unique_ptr<AutocompleteController> controller_;
  base::ScopedObservation<AutocompleteController,
                          AutocompleteController::Observer>
      controller_observation_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_PALETTE_AUTOCOMPLETE_CONTROLLER_H_
