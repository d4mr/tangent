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
namespace content {
class WebContents;
}
namespace device_reauth {
class DeviceAuthenticator;
}

namespace tangent {
class TangentBrowserView;

// Only exact carrier URLs can own a manager session. The display spelling
// never grants access to a profile or selects a password store.
struct SavedDataPage {
  std::string_view category;
  std::string_view url;
  std::string_view alias;
  std::string_view title;
  static const SavedDataPage* Find(std::string_view url);
};

inline constexpr SavedDataPage kSavedDataPages[] = {
    {"passwords", "about:blank#tangent-passwords", "tangent://passwords",
     "Saved Passwords"},
    {"addresses", "about:blank#tangent-addresses", "tangent://addresses",
     "Saved Addresses"},
    {"payments", "about:blank#tangent-payments", "tangent://payments",
     "Payment Methods"},
};

// Per viewport. The platform adapter only delivers the presentation to Secant.
class TangentSavedDataController {
 public:
  using Push = base::RepeatingCallback<void(const std::string&,
                                            const std::vector<uint8_t>&)>;
  TangentSavedDataController(TangentBrowserView* view, Push push);
  ~TangentSavedDataController();
  void Navigate(std::string_view category);
  void Sync(content::WebContents* active);
  void ActivationChanged(bool active);
  void Action(std::string_view request);
  void Deactivate();
  std::string_view status_for_testing() const { return status_; }
  const std::string& token_for_testing() const { return token_; }

 private:
  friend class SavedDataControllerTestPeer;
  void Open(content::WebContents* page, const SavedDataPage& route);
  void Reload();
  void Reset();
  bool SamePage() const;
  void DeferUntilActive(base::OnceClosure completion);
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
  base::WeakPtr<content::WebContents> page_;
  base::OnceClosure on_return_;
  base::OneShotTimer return_timeout_;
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
