// Copyright 2026 The Tangent Authors
#include "tangent/browser/import/primary_password_sheet.h"

#import <AppKit/AppKit.h>

#include <utility>

#include "base/memory/weak_ptr.h"
#include "base/strings/strcat.h"
#include "base/strings/sys_string_conversions.h"

namespace tangent::onboarding {
namespace {
class Sheet : public PrimaryPasswordSheet {
 public:
  Sheet(NSWindow* parent,
        const std::string& browser,
        const std::string& profile,
        bool wrong,
        Answer answer)
      : parent_(parent), answer_(std::move(answer)) {
    alert_ = [[NSAlert alloc] init];
    alert_.messageText = base::SysUTF8ToNSString(
        wrong ? "That isn’t the Primary Password"
              : base::StrCat({"Enter your ", browser, " Primary Password"}));
    alert_.informativeText = base::SysUTF8ToNSString(base::StrCat(
        {browser, " protects the passwords in “", profile,
         "” with it. Tangent uses it once and doesn’t keep it."}));
    [alert_ addButtonWithTitle:@"Unlock"];
    // Escape presses the button called Cancel, and this one instead.
    [alert_ addButtonWithTitle:@"Skip Passwords"].keyEquivalent = @"\e";
    field_ = [[NSSecureTextField alloc]
        initWithFrame:NSMakeRect(0, 0, 230, 24)];
    field_.placeholderString = @"Primary Password";
    field_.accessibilityLabel = @"Primary Password";
    alert_.accessoryView = field_;
    [alert_ layout];
    alert_.window.initialFirstResponder = field_;
    auto weak = weak_.GetWeakPtr();
    [alert_ beginSheetModalForWindow:parent
                   completionHandler:^(NSModalResponse response) {
                     if (weak)
                       weak->Done(response == NSAlertFirstButtonReturn);
                   }];
  }
  ~Sheet() override {
    weak_.InvalidateWeakPtrs();
    field_.stringValue = @"";
    if (alert_.window.sheetParent)
      [parent_ endSheet:alert_.window];
  }

 private:
  void Done(bool unlock) {
    std::optional<SecretBytes> typed;
    if (unlock) {
      std::string text = base::SysNSStringToUTF8(field_.stringValue);
      typed.emplace(std::string_view(text));
      WipeString(text);
    }
    field_.stringValue = @"";
    // The owner may delete this in its answer.
    std::move(answer_).Run(std::move(typed));
  }

  NSWindow* __weak parent_;
  NSAlert* __strong alert_;
  NSSecureTextField* __strong field_;
  Answer answer_;
  base::WeakPtrFactory<Sheet> weak_{this};
};
}  // namespace

// static
std::unique_ptr<PrimaryPasswordSheet> PrimaryPasswordSheet::Show(
    gfx::NativeWindow parent,
    const std::string& browser,
    const std::string& profile,
    bool wrong,
    Answer answer) {
  return std::make_unique<Sheet>(parent.GetNativeNSWindow(), browser, profile,
                                 wrong, std::move(answer));
}
}  // namespace tangent::onboarding
