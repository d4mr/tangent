// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_SAVED_DATA_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_SAVED_DATA_CONTROLLER_H_

#include <memory>
#include <string>
#include <string_view>
#include <vector>

#include "base/functional/callback.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/timer/timer.h"
#include "base/values.h"
#include "chrome/browser/extensions/api/passwords_private/passwords_private_delegate.h"

class Profile;
namespace device_reauth {
class DeviceAuthenticator;
}

namespace tangent {
class TangentBrowserView;

// Per viewport. The platform adapter only delivers the presentation to Secant.
class TangentSavedDataController {
 public:
  using Push = base::RepeatingCallback<void(const std::string&,
                                            const std::vector<uint8_t>&)>;
  TangentSavedDataController(TangentBrowserView* view, Push push);
  ~TangentSavedDataController();
  void Open(std::string_view category);
  void Action(std::string_view request);
  void ProfileChanged(Profile* profile);
  void Deactivate();
  std::string_view status_for_testing() const { return status_; }
  const std::string& token_for_testing() const { return token_; }

 private:
  void Reset();
  void Publish(std::string_view status);
  bool Current() const;
  void Authenticate();
  void Unlocked(bool ok);
  void Logins(const extensions::PasswordsPrivateDelegate::UiEntries& entries);
  void Show(size_t index);
  void Revealed(size_t index, std::optional<std::u16string> value);
  void Hide();
  void Lock();
  void LoadAutofill();
  void SaveAddress(std::string_view payload);
  void CheckAddressSaved(std::string guid,
                         base::DictValue expected,
                         base::TimeTicks deadline);

  const raw_ptr<TangentBrowserView> view_;
  Push push_;
  base::WeakPtr<Profile> profile_;
  std::string category_;
  std::string token_;
  std::string status_;
  base::ListValue rows_;
  std::vector<int> ids_;
  std::vector<std::string> address_ids_;
  std::unique_ptr<device_reauth::DeviceAuthenticator> auth_;
  scoped_refptr<extensions::PasswordsPrivateDelegate> logins_;
  base::OneShotTimer lock_;
  base::OneShotTimer hide_;
  base::WeakPtrFactory<TangentSavedDataController> weak_{this};
};
}  // namespace tangent
#endif
