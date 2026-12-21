// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_IMPORT_PRIMARY_PASSWORD_SHEET_H_
#define TANGENT_BROWSER_IMPORT_PRIMARY_PASSWORD_SHEET_H_

#include <memory>
#include <optional>
#include <string>

#include "base/functional/callback.h"
#include "tangent/browser/import/secret_bytes.h"
#include "ui/gfx/native_ui_types.h"

namespace tangent::onboarding {

// Firefox and Zen can protect saved passwords with one of the person's own.
// It is typed into a native secure field and goes to the reader only. It
// never crosses the bridge to the view, where everything else is drawn.
// Destroying this closes the sheet without an answer.
class PrimaryPasswordSheet {
 public:
  // nullopt when the person skips the passwords. Runs at most once.
  using Answer = base::OnceCallback<void(std::optional<SecretBytes>)>;

  static std::unique_ptr<PrimaryPasswordSheet> Show(gfx::NativeWindow parent,
                                                    const std::string& browser,
                                                    const std::string& profile,
                                                    bool wrong,
                                                    Answer answer);
  virtual ~PrimaryPasswordSheet() = default;
};

}  // namespace tangent::onboarding

#endif  // TANGENT_BROWSER_IMPORT_PRIMARY_PASSWORD_SHEET_H_
